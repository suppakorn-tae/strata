//! Exercise the daemon's StoreService over an in-memory gRPC connection.

use super::{FileConfigSource, LocalStoreService, local_status, prepare_local_services};
use hyper_util::rt::TokioIo;
use std::{io, path::PathBuf, time::SystemTime};
use strata_store::{
    NephosApplyTransaction, NephosProposalError, NephosProposalRuntime, RaftLogEntry, RaftStore,
    StoreError, create_nephos_fixture,
};
use stratad::{
    FakeClock,
    wire::{ProposeRequest, ProposeResponse},
};
use tokio::io::duplex;
use tokio_stream::StreamExt;
use tonic::{
    Code,
    client::Grpc,
    transport::{Endpoint, Server},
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

    let (client_socket, server_socket) = duplex(4096);
    let incoming =
        tokio_stream::once(Ok::<_, io::Error>(server_socket)).chain(tokio_stream::pending());
    let server = tokio::spawn(async move {
        Server::builder()
            // The startup integration test exercises the actual root-peer gate.
            .add_routes(local_status::routes(node, proposals, Ok))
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
