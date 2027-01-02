//! Serve Nephos proposals and local Raft progress on the Unix socket.

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use strata_store::{
    NephosProposal, NephosProposalError, NephosProposalRuntime, RaftStateReader, RaftStore,
    StoreError,
};
use tokio::{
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
const APPLIED_POLL_INTERVAL: Duration = Duration::from_millis(20);

#[derive(Default)]
pub struct LocalStoreService {
    reader: Option<RaftStateReader>,
    writer: Mutex<Option<Box<dyn ProposalWriter>>>,
}

impl LocalStoreService {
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

    /// Attach the control node's Raft coordinator and local database. The
    /// default service has no coordinator, as on a standalone daemon startup.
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

    async fn read_state(&self) -> Result<StoreState, Status> {
        let reader = self
            .reader
            .as_ref()
            .ok_or_else(|| Status::unavailable("local Nephos store is unavailable"))?;
        let state = reader.read().await.map_err(|error| {
            eprintln!("stratad: read local store state: {error}");
            Status::internal("local store state read failed")
        })?;
        Ok(StoreState {
            commit_index: state.commit_index,
            nephos_applied_index: state.nephos_applied_index,
            strata_applied_index: state.strata_applied_index,
            nephos_snapshot_index: state.nephos_snapshot_index,
            strata_snapshot_index: state.strata_snapshot_index,
            purged_index: state.purged_index,
            term: state.term,
        })
    }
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
        self.read_state().await.map(Response::new)
    }

    async fn wait_applied(
        &self,
        request: Request<WaitAppliedRequest>,
    ) -> Result<Response<StoreState>, Status> {
        let request = request.into_inner();
        let timed_out = || Status::deadline_exceeded("Nephos applied index did not catch up");
        let wait = async {
            loop {
                let state = self.read_state().await?;
                if state.nephos_applied_index >= request.min_index {
                    return Ok(Response::new(state));
                }
                // A zero budget allows one state check without waiting for progress.
                if request.timeout_ms == 0 {
                    return Err(timed_out());
                }
                // Replay and snapshot publication may use separate connections.
                sleep(APPLIED_POLL_INTERVAL).await;
            }
        };
        if request.timeout_ms == 0 {
            return wait.await;
        }
        timeout(Duration::from_millis(u64::from(request.timeout_ms)), wait)
            .await
            .map_err(|_| timed_out())?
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
}
