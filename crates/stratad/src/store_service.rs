//! Serve Nephos proposals and local Raft progress on the Unix socket.

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use strata_store::{
    NephosProposal, NephosProposalError, NephosProposalRuntime, RaftStateReader, RaftStore,
    RaftStoreState, StoreError,
};
use tokio::{
    fs,
    sync::Mutex,
    time::{sleep, timeout},
};
use tonic::{Request, Response, Status};

use crate::{
    Clock,
    wire::{
        GetStateRequest, ProposeRequest, ProposeResponse, StoreState, WaitAppliedRequest,
        store_service_server::StoreService,
    },
};

const PROPOSE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct LocalStoreService {
    reader: Option<RaftStateReader>,
    writer: Mutex<Option<Box<dyn ProposalWriter>>>,
}

impl LocalStoreService {
    /// Serve durable progress from the configured state directory when both stores exist.
    pub async fn for_local_node(state_dir: &Path) -> Result<Self, StoreError> {
        let raft_path = state_dir.join("raft.db");
        let nephos_path = state_dir.join("nephos.db");
        for (database, path) in [("raft", &raft_path), ("nephos", &nephos_path)] {
            if !fs::try_exists(path)
                .await
                .map_err(|source| StoreError::Open {
                    database,
                    path: path.clone(),
                    source: Box::new(source),
                })?
            {
                return Ok(Self::default());
            }
        }
        Ok(Self {
            reader: Some(RaftStateReader::new(&raft_path, &nephos_path)),
            ..Self::default()
        })
    }

    /// Assemble the service for a managed control node with a live coordinator.
    /// The caller supplies the coordinator and an existing Raft database.
    pub async fn for_control_node(
        state_dir: &Path,
        runtime: impl NephosProposalRuntime + Send + 'static,
        clock: impl Clock + Send + 'static,
    ) -> Result<Self, StoreError> {
        let raft = RaftStore::open(&state_dir.join("raft.db")).await?;
        Ok(Self::new(raft, state_dir.join("nephos.db"), runtime, clock))
    }

    /// Attach the control node's Raft coordinator and local database.
    pub fn new(
        raft: RaftStore,
        nephos_path: PathBuf,
        runtime: impl NephosProposalRuntime + Send + 'static,
        clock: impl Clock + Send + 'static,
    ) -> Self {
        Self {
            reader: Some(raft.state_reader(&nephos_path)),
            writer: Mutex::new(Some(Box::new(LocalWriter {
                raft,
                nephos_path,
                runtime,
                clock,
            }))),
        }
    }

    fn state_reader(&self) -> Result<&RaftStateReader, Status> {
        self.reader
            .as_ref()
            .ok_or_else(|| Status::unavailable("local Nephos store is unavailable"))
    }
}

fn state_response(
    state: Result<RaftStoreState, StoreError>,
) -> Result<Response<StoreState>, Status> {
    let state = state.map_err(|error| {
        eprintln!("stratad: read local store state: {error}");
        Status::internal("local store state read failed")
    })?;
    Ok(Response::new(StoreState {
        commit_index: state.commit_index,
        nephos_applied_index: state.nephos_applied_index,
        strata_applied_index: state.strata_applied_index,
        nephos_snapshot_index: state.nephos_snapshot_index,
        strata_snapshot_index: state.strata_snapshot_index,
        purged_index: state.purged_index,
        term: state.term,
    }))
}

fn wait_applied_response(
    state: Result<RaftStoreState, StoreError>,
    min_index: u64,
) -> Result<Response<StoreState>, Status> {
    let response = state_response(state)?;
    (response.get_ref().nephos_applied_index >= min_index)
        .then_some(response)
        .ok_or_else(|| Status::deadline_exceeded("Nephos applied index did not catch up"))
}

async fn wait_for_applied_state(
    reader: &RaftStateReader,
    min_index: u64,
    wait: impl Future<Output = Result<RaftStoreState, StoreError>>,
    deadline: impl Future<Output = ()>,
) -> Result<Response<StoreState>, Status> {
    let state = tokio::select! {
        biased;
        state = wait => state,
        // Progress can become durable between polls or during a cancelled read.
        // Check it once outside the expired timer before reporting a deadline.
        () = deadline => reader.read().await,
    };
    wait_applied_response(state, min_index)
}

#[tonic::async_trait]
impl StoreService for LocalStoreService {
    async fn propose(
        &self,
        request: Request<ProposeRequest>,
    ) -> Result<Response<ProposeResponse>, Status> {
        let request = request.into_inner();
        let base = request
            .base_applied_index
            .ok_or_else(|| Status::invalid_argument("base_applied_index is required"))?;

        // Keep concurrent calls ordered through commit and local apply.
        let result = timeout(PROPOSE_TIMEOUT, async {
            let mut writer = self.writer.lock().await;
            let writer = writer.as_mut().ok_or(NephosProposalError::NoQuorum)?;
            writer.propose(request, base).await
        })
        .await
        .map_err(|_| Status::deadline_exceeded("Nephos proposal timed out"))?;

        match result {
            Ok((log_index, term)) => Ok(Response::new(ProposeResponse { log_index, term })),
            Err(error @ NephosProposalError::NotLeader) => {
                Err(Status::failed_precondition(error.to_string()))
            }
            Err(error @ NephosProposalError::StaleBase) => Err(Status::aborted(error.to_string())),
            Err(
                error @ (NephosProposalError::NoQuorum
                | NephosProposalError::Pending
                | NephosProposalError::NotCommitted),
            ) => Err(Status::unavailable(error.to_string())),
            Err(NephosProposalError::Store(error)) => {
                eprintln!("stratad: propose Nephos changeset: {error}");
                Err(Status::internal("local Nephos proposal operation failed"))
            }
        }
    }

    async fn get_state(&self, _: Request<GetStateRequest>) -> Result<Response<StoreState>, Status> {
        state_response(self.state_reader()?.read().await)
    }

    async fn wait_applied(
        &self,
        request: Request<WaitAppliedRequest>,
    ) -> Result<Response<StoreState>, Status> {
        let request = request.into_inner();
        let reader = self.state_reader()?;
        // A zero budget allows one state check without waiting for progress.
        if request.timeout_ms == 0 {
            return wait_applied_response(reader.read().await, request.min_index);
        }
        wait_for_applied_state(
            reader,
            request.min_index,
            reader.wait_applied(request.min_index),
            sleep(Duration::from_millis(u64::from(request.timeout_ms))),
        )
        .await
    }
}

#[tonic::async_trait]
trait ProposalWriter: Send {
    async fn propose(
        &mut self,
        request: ProposeRequest,
        base: u64,
    ) -> Result<(u64, u64), NephosProposalError>;
}

struct LocalWriter<R, C> {
    raft: RaftStore,
    nephos_path: PathBuf,
    runtime: R,
    clock: C,
}

#[tonic::async_trait]
impl<R, C> ProposalWriter for LocalWriter<R, C>
where
    R: NephosProposalRuntime + Send,
    C: Clock + Send,
{
    async fn propose(
        &mut self,
        request: ProposeRequest,
        base: u64,
    ) -> Result<(u64, u64), NephosProposalError> {
        let now = self
            .clock
            .now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        let proposal = NephosProposal {
            leader_term: request.leader_term,
            base_applied_index: base,
            changeset: &request.changeset,
            request_id: &request.request_id,
            now_ms: u64::try_from(now.as_millis()).unwrap_or(u64::MAX),
        };
        self.raft
            .propose_nephos(&self.nephos_path, proposal, &self.runtime)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::pending;
    use strata_store::{RaftEntryOwner, RaftLogEntry, create_nephos_fixture};
    use tokio::{process::Command, sync::Notify};
    use tonic::Code;

    #[tokio::test]
    async fn propose_distinguishes_missing_base_from_explicit_zero() {
        let service = LocalStoreService::default();
        let missing_base = service
            .propose(Request::new(ProposeRequest::default()))
            .await
            .unwrap_err();
        assert_eq!(missing_base.code(), Code::InvalidArgument);

        let explicit_zero = service
            .propose(Request::new(ProposeRequest {
                base_applied_index: Some(0),
                ..Default::default()
            }))
            .await
            .unwrap_err();
        assert_eq!(explicit_zero.code(), Code::Unavailable);
    }

    #[tokio::test]
    async fn wait_applied_checks_durable_progress_at_deadline()
    -> Result<(), Box<dyn std::error::Error>> {
        const REPLAY_DIR: &str = "STRATA_TEST_WAIT_APPLIED_REPLAY_DIR";
        if let Some(path) = std::env::var_os(REPLAY_DIR) {
            let path = PathBuf::from(path);
            RaftStore::open(&path.join("raft.db"))
                .await?
                .recover_committed_nephos(
                    &path.join("nephos.db"),
                    async |transaction, changeset| transaction.apply_changeset(changeset).await,
                )
                .await?;
            return Ok(());
        }

        let dir = tempfile::tempdir()?;
        let changeset = create_nephos_fixture(dir.path()).await?;
        let mut raft = RaftStore::open(&dir.path().join("raft.db")).await?;
        let entry = RaftLogEntry {
            term: 1,
            index: 1,
            owner: RaftEntryOwner::Nephos,
            payload: &changeset,
        };
        assert!(raft.append_entries(0, 0, &[entry], entry.index).await?);
        raft.close().await?;

        let service = LocalStoreService::for_local_node(dir.path()).await?;
        let reader = service.state_reader()?;
        let missed = Notify::new();
        let wait = reader.wait_applied_with_poll(entry.index, async || {
            // Mark the first miss and keep the next periodic poll beyond the deadline.
            missed.notify_one();
            pending().await
        });
        let test_binary = std::env::current_exe()?;
        let deadline = async {
            missed.notified().await;
            // Expire the budget after replay has committed without notifying this process.
            let replay = Command::new(test_binary)
                .args([
                    "--exact",
                    "store_service::tests::wait_applied_checks_durable_progress_at_deadline",
                ])
                .env(REPLAY_DIR, dir.path())
                .kill_on_drop(true)
                .output()
                .await
                .expect("run the replay test process");
            assert!(
                replay.status.success(),
                "{}",
                String::from_utf8_lossy(&replay.stdout)
            );
        };
        let state = timeout(
            Duration::from_secs(5),
            wait_for_applied_state(reader, entry.index, wait, deadline),
        )
        .await??
        .into_inner();
        assert_eq!((state.commit_index, state.nephos_applied_index), (1, 1));
        Ok(())
    }
}
