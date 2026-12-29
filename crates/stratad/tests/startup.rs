//! Exercises the daemon's command-line startup boundary.

use std::fs;
use std::process::Command;

#[test]
fn help_prints_usage_and_exits_successfully() {
    let dir = tempfile::tempdir().expect("create temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_stratad"))
        .current_dir(dir.path())
        .arg("--config")
        .arg(dir.path().join("missing.toml"))
        .arg("--help")
        .output()
        .expect("run stratad --help");

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 help output");
    assert!(stdout.contains("Usage: stratad"), "{stdout}");
    assert!(stdout.contains("--config"), "{stdout}");
    assert_eq!(
        fs::read_dir(dir.path())
            .expect("list test directory")
            .count(),
        0
    );
}

#[test]
fn invalid_config_exits_before_initializing_node_db() {
    let dir = tempfile::tempdir().expect("create temporary directory");
    let config = dir.path().join("strata.toml");
    fs::write(&config, "state_dir = 'missing'\n").expect("write invalid config");

    let output = Command::new(env!("CARGO_BIN_EXE_stratad"))
        .current_dir(dir.path())
        .arg("--config")
        .arg(config)
        .output()
        .expect("run stratad with invalid config");

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 config error");
    assert!(
        stderr.contains("state_dir must be an absolute path"),
        "{stderr}"
    );
    assert_eq!(
        fs::read_dir(dir.path())
            .expect("list test directory")
            .count(),
        1
    );
}

#[test]
fn malformed_socket_and_pki_settings_exit_before_opening_node_db() {
    let cases = [
        (
            "socket_path = 'relative.sock'".to_owned(),
            "socket_path must be an absolute path",
        ),
        (
            format!("socket_path = '/{}'", "x".repeat(256)),
            "invalid Unix socket_path",
        ),
        (
            "pki_dir = 'relative'".to_owned(),
            "pki_dir must be an absolute path",
        ),
    ];
    for (setting, expected_error) in cases {
        let dir = tempfile::tempdir().expect("create temporary directory");
        let config = dir.path().join("strata.toml");
        let state_dir = dir.path().to_str().expect("UTF-8 temporary directory");
        fs::write(&config, format!("state_dir = {state_dir:?}\n{setting}\n"))
            .expect("write invalid config");

        let output = Command::new(env!("CARGO_BIN_EXE_stratad"))
            .current_dir(dir.path())
            .arg("--config")
            .arg(config)
            .output()
            .expect("run stratad with malformed settings");

        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stderr = String::from_utf8(output.stderr).expect("UTF-8 config error");
        assert!(stderr.contains(expected_error), "{stderr}");
        assert_eq!(
            fs::read_dir(dir.path())
                .expect("list test directory")
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn local_health_requires_a_successfully_initialized_store() {
    use std::io::ErrorKind;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use stratad::wire::{ProposeRequest, ProposeResponse};
    use tokio::{net::UnixStream, process::Command, time};
    use tonic::{Code, Request, client::Grpc, transport::Endpoint};

    #[derive(prost::Message)]
    struct NodeStatusReport {
        #[prost(string, tag = "8")]
        strata_version: String,
    }

    let deadline = Duration::from_secs(5);

    let dir = tempfile::tempdir().expect("create temporary directory");
    let config = dir.path().join("strata.toml");
    let state = dir.path().join("state");
    let socket = dir.path().join("strata.sock");
    fs::write(
        &config,
        format!("state_dir = {state:?}\nsocket_path = {socket:?}\n"),
    )
    .expect("write config");
    // A regular file in place of the state directory fails even for root.
    fs::write(&state, "blocked").expect("block state directory creation");
    let mut daemon = Command::new(env!("CARGO_BIN_EXE_stratad"));
    daemon
        .current_dir(dir.path())
        .arg("--config")
        .arg(&config)
        .kill_on_drop(true);
    let output = time::timeout(deadline, daemon.output())
        .await
        .expect("stratad exits promptly after store failure")
        .expect("run with the blocked state directory");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("node.db"));
    assert_eq!(
        UnixStream::connect(&socket).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    fs::remove_file(&state).expect("unblock state directory creation");

    let endpoint = Endpoint::from_shared(format!("unix:{}", socket.display())).unwrap();
    let (peer, _) = UnixStream::pair().unwrap();
    let is_root = peer.peer_cred().unwrap().uid() == 0;
    for _ in 0..2 {
        let mut child = daemon.spawn().expect("start stratad");
        let channel = time::timeout(deadline, async {
            loop {
                if let Ok(channel) = endpoint.connect().await {
                    break channel;
                }
                assert!(
                    child.try_wait().unwrap().is_none(),
                    "stratad exited during startup"
                );
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("successful startup must expose the local socket");

        let mut client = Grpc::new(channel);
        client.ready().await.unwrap();
        let report = time::timeout(
            deadline,
            client.unary(
                Request::new(()),
                "/strata.v1.NodeAdminService/GetNodeStatus".parse().unwrap(),
                tonic_prost::ProstCodec::<(), NodeStatusReport>::default(),
            ),
        )
        .await
        .expect("status RPC responds promptly");
        if is_root {
            assert_eq!(
                report.unwrap().into_inner().strata_version,
                env!("CARGO_PKG_VERSION")
            );
        } else {
            assert_eq!(report.unwrap_err().code(), Code::PermissionDenied);
        }
        for (base_applied_index, root_status) in
            [(None, Code::InvalidArgument), (Some(0), Code::Unavailable)]
        {
            client.ready().await.unwrap();
            let result = time::timeout(
                deadline,
                client.unary(
                    Request::new(ProposeRequest {
                        base_applied_index,
                        ..Default::default()
                    }),
                    "/strata.v1.StoreService/Propose".parse().unwrap(),
                    tonic_prost::ProstCodec::<ProposeRequest, ProposeResponse>::default(),
                ),
            )
            .await
            .expect("proposal RPC responds promptly");
            let expected = if is_root {
                root_status
            } else {
                Code::PermissionDenied
            };
            assert_eq!(result.unwrap_err().code(), expected);
        }
        assert!(state.join("node.db").is_file());
        assert_eq!(
            fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
            0o600
        );
        child.kill().await.expect("stop stratad abruptly");
        assert_eq!(
            UnixStream::connect(&socket).await.unwrap_err().kind(),
            ErrorKind::ConnectionRefused
        );
    }
}
