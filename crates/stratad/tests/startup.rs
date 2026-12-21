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
