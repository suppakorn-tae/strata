//! Serve Nephos proposals and local Raft progress on the Unix socket.

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use strata_store::{
    NephosProposal, NephosProposalError, NephosProposalRuntime, RaftStateReader, RaftStore,
    RaftStoreState, StoreError,
};
use tokio::{fs, sync::Mutex, time::timeout};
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
        let timed_out = || Status::deadline_exceeded("Nephos applied index did not catch up");
        // A zero budget allows one state check without waiting for progress.
        if request.timeout_ms == 0 {
            let response = state_response(reader.read().await)?;
            return (response.get_ref().nephos_applied_index >= request.min_index)
                .then_some(response)
                .ok_or_else(timed_out);
        }
        let state = timeout(
            Duration::from_millis(u64::from(request.timeout_ms)),
            reader.wait_applied(request.min_index),
        )
        .await
        .map_err(|_| timed_out())?;
        state_response(state)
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
