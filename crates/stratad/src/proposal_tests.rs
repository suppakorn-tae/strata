//! Exercise the daemon's StoreService over an in-memory gRPC connection.

use super::{FileConfigSource, LocalStoreService, local_status, prepare_local_services};
use hyper_util::rt::TokioIo;
use std::{
    io,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};
use strata_store::{
    NephosApplyTransaction, NephosProposalError, NephosProposalRuntime, RaftEntryOwner,
    RaftLogEntry, RaftStore, StoreError, create_nephos_fixture,
};
use stratad::{
    FakeClock,
    wire::{GetStateRequest, ProposeRequest, ProposeResponse, StoreState, WaitAppliedRequest},
};
use tokio::{io::duplex, sync::Notify, task::JoinHandle, time::timeout};
use tokio_stream::StreamExt;
use tonic::{
    Code,
    client::Grpc,
    service::Routes,
    transport::{Channel, Endpoint, Server},
};
use tower::service_fn;

const TERM: u64 = 3;

struct TestRuntime {
    raft_path: PathBuf,
}

impl NephosProposalRuntime for TestRuntime {
    async fn check_leader(&self, term: u64) -> Result<(), NephosProposalError> {
        if term != TERM {
            return Err(NephosProposalError::NotLeader);
        }
        Ok(())
    }

    async fn commit(&self, term: u64, entry: RaftLogEntry<'_>) -> Result<(), NephosProposalError> {
        let mut raft = RaftStore::open(&self.raft_path).await?;
        // One of two test followers has persisted the entry.
        assert!(
            raft.advance_commit_by_majority(term, &[entry.index, 0])
                .await?
        );
        Ok(())
    }

    async fn apply(
        &self,
        transaction: &mut NephosApplyTransaction<'_>,
        changeset: &[u8],
    ) -> Result<(), StoreError> {
        transaction.apply_changeset(changeset).await
    }
}

#[tokio::test]
async fn served_proposal_commits_and_rejects_stale_base_without_writes()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let state_dir = dir.path();
    let changeset = create_nephos_fixture(state_dir).await?;
    let raft_path = state_dir.join("raft.db");
    let nephos_path = state_dir.join("nephos.db");
    let mut raft = RaftStore::open(&raft_path).await?;
    assert!(raft.save_vote(TERM, None).await?);
    raft.close().await?;
    let config_path = state_dir.join("strata.toml");
    std::fs::write(&config_path, format!("state_dir = {state_dir:?}\n"))?;

    let (_, node, proposals) =
        prepare_local_services(&config_path, &FileConfigSource, async |state_dir| {
            LocalStoreService::for_control_node(
                state_dir,
                TestRuntime {
                    raft_path: raft_path.clone(),
                },
                FakeClock::new(SystemTime::UNIX_EPOCH),
            )
            .await
        })
        .await?;

    // The startup integration test exercises the actual root-peer gate.
    let (channel, server) = store_channel(local_status::routes(node, proposals, Ok)).await?;
    let mut client = Grpc::new(channel);
    let mut propose = async |request| {
        client.ready().await.unwrap();
        client
            .unary(
                tonic::Request::new(request),
                "/strata.v1.StoreService/Propose".parse().unwrap(),
                tonic_prost::ProstCodec::<ProposeRequest, ProposeResponse>::default(),
            )
            .await
            .map(tonic::Response::into_inner)
    };

    let request = ProposeRequest {
        leader_term: TERM,
        base_applied_index: Some(0),
        changeset,
        request_id: "first".into(),
    };
    let raft_before = std::fs::read(&raft_path)?;
    let nephos_before = std::fs::read(&nephos_path)?;
    let wrong_term = propose(ProposeRequest {
        leader_term: TERM - 1,
        ..request.clone()
    })
    .await
    .unwrap_err();
    assert_eq!(wrong_term.code(), Code::FailedPrecondition);
    assert_eq!(std::fs::read(&raft_path)?, raft_before);
    assert_eq!(std::fs::read(&nephos_path)?, nephos_before);

    let committed = propose(request.clone()).await?;
    assert_eq!((committed.log_index, committed.term), (1, TERM));
    let raft_after = std::fs::read(&raft_path)?;
    let nephos_after = std::fs::read(&nephos_path)?;
    assert_ne!(raft_after, raft_before);
    assert_ne!(nephos_after, nephos_before);

    let stale = propose(ProposeRequest {
        request_id: "stale".into(),
        ..request.clone()
    })
    .await
    .unwrap_err();
    assert_eq!(stale.code(), Code::Aborted);
    assert_eq!(propose(request).await?, committed);
    assert_eq!(std::fs::read(&raft_path)?, raft_after);
    assert_eq!(std::fs::read(&nephos_path)?, nephos_after);

    server.abort();
    Ok(())
}

#[tokio::test]
async fn served_store_state_and_wait_follow_committed_replay()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let changeset = create_nephos_fixture(dir.path()).await?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    let mut raft = RaftStore::open(&raft_path).await?;
    assert!(raft.save_vote(TERM, None).await?);
    let entry = RaftLogEntry {
        term: TERM,
        index: 1,
        owner: RaftEntryOwner::Nephos,
        payload: &changeset,
    };
    assert!(raft.append_entries(0, 0, &[entry], entry.index).await?);
    raft.close().await?;

    let service = LocalStoreService::for_control_node(
        dir.path(),
        TestRuntime {
            raft_path: raft_path.clone(),
        },
        FakeClock::new(SystemTime::UNIX_EPOCH),
    )
    .await?;
    let node = strata_store::NodeStore::open(&dir.path().join("node.db")).await?;
    let wait_started = Arc::new(Notify::new());
    let wait_received = Arc::clone(&wait_started);
    let routes = local_status::routes(node, service, move |request: tonic::Request<()>| {
        if request.metadata().contains_key("test-wait-for-replay") {
            wait_received.notify_one();
        }
        Ok(request)
    });
    let (channel, server) = store_channel(routes).await?;

    timeout(Duration::from_secs(5), async {
        let mut client = Grpc::new(channel.clone());
        client.ready().await.unwrap();
        let before = client
            .unary(
                tonic::Request::new(GetStateRequest {}),
                "/strata.v1.StoreService/GetState".parse().unwrap(),
                tonic_prost::ProstCodec::<GetStateRequest, StoreState>::default(),
            )
            .await?
            .into_inner();
        assert_eq!(
            before,
            StoreState {
                commit_index: 1,
                term: TERM,
                ..Default::default()
            }
        );

        for timeout_ms in [0, 30] {
            let request = tonic::Request::new(WaitAppliedRequest {
                min_index: 1,
                timeout_ms,
            });
            assert_eq!(
                wait_applied(channel.clone(), request)
                    .await
                    .unwrap_err()
                    .code(),
                Code::DeadlineExceeded
            );
        }

        let mut request = tonic::Request::new(WaitAppliedRequest {
            min_index: 1,
            timeout_ms: 2000,
        });
        request
            .metadata_mut()
            .insert("test-wait-for-replay", "1".parse().unwrap());
        let (state, replay) = tokio::join!(wait_applied(channel.clone(), request), async {
            wait_started.notified().await;
            RaftStore::open(&raft_path)
                .await?
                .recover_committed_nephos(&nephos_path, async |transaction, changeset| {
                    transaction.apply_changeset(changeset).await
                })
                .await
        });
        replay?;
        let after = StoreState {
            nephos_applied_index: 1,
            ..before
        };
        assert_eq!(state?, after);
        let request = tonic::Request::new(WaitAppliedRequest {
            min_index: 1,
            timeout_ms: 0,
        });
        assert_eq!(wait_applied(channel, request).await?, after);
        Ok::<_, Box<dyn std::error::Error>>(())
    })
    .await??;
    server.abort();
    Ok(())
}

async fn store_channel(
    routes: Routes,
) -> Result<(Channel, JoinHandle<Result<(), tonic::transport::Error>>), tonic::transport::Error> {
    let (client_socket, server_socket) = duplex(4096);
    let incoming =
        tokio_stream::once(Ok::<_, io::Error>(server_socket)).chain(tokio_stream::pending());
    let server = tokio::spawn(async move {
        Server::builder()
            .add_routes(routes)
            .serve_with_incoming(incoming)
            .await
    });
    let mut client_socket = Some(client_socket);
    let channel = Endpoint::from_static("http://localhost")
        .connect_with_connector(service_fn(move |_| {
            let stream = client_socket.take().map(TokioIo::new);
            async { stream.ok_or_else(|| io::Error::other("test socket already connected")) }
        }))
        .await?;
    Ok((channel, server))
}

async fn wait_applied(
    channel: Channel,
    request: tonic::Request<WaitAppliedRequest>,
) -> Result<StoreState, tonic::Status> {
    let mut client = Grpc::new(channel);
    client.ready().await.unwrap();
    client
        .unary(
            request,
            "/strata.v1.StoreService/WaitApplied".parse().unwrap(),
            tonic_prost::ProstCodec::<WaitAppliedRequest, StoreState>::default(),
        )
        .await
        .map(tonic::Response::into_inner)
}
