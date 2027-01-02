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
    time::{Instant, sleep_until, timeout, timeout_at},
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
const WAIT_APPLIED_FINAL_CHECK_LEAD: Duration = Duration::from_millis(5);
const WAIT_APPLIED_ZERO_CHECK_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Default)]
pub struct LocalStoreService {
    reader: Option<RaftStateReader>,
    writer: Mutex<Option<Box<dyn ProposalWriter>>>,
    #[cfg(test)]
    zero_check_timeout: Option<Duration>,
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
            #[cfg(test)]
            zero_check_timeout: None,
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

fn applied_deadline_exceeded() -> Status {
    Status::deadline_exceeded("Nephos applied index did not catch up")
}

async fn wait_for_applied_state(
    reader: &RaftStateReader,
    min_index: u64,
    wait: impl Future<Output = Result<RaftStoreState, StoreError>>,
    final_check_at: impl Future<Output = ()>,
    deadline: Instant,
) -> Result<Response<StoreState>, Status> {
    let final_check = async {
        final_check_at.await;
        if Instant::now() >= deadline {
            return None;
        }
        // A missed or failed extra check leaves the regular waiter active.
        reader
            .read()
            .await
            .ok()
            .filter(|state| state.nephos_applied_index >= min_index)
    };
    let state = timeout_at(deadline, async {
        tokio::select! {
            state = wait => state,
            Some(state) = final_check => Ok(state),
        }
    })
    .await
    .map_err(|_| applied_deadline_exceeded())?;

    // A read that wins the timer race may have observed a commit after the cutoff.
    if Instant::now() >= deadline {
        return Err(applied_deadline_exceeded());
    }
    state_response(state)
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
            let check_timeout = WAIT_APPLIED_ZERO_CHECK_TIMEOUT;
            #[cfg(test)]
            let check_timeout = self.zero_check_timeout.unwrap_or(check_timeout);
            let cutoff = Instant::now() + check_timeout;
            let state = timeout_at(cutoff, reader.read_if_applied(request.min_index))
                .await
                .map_err(|_| applied_deadline_exceeded())?;
            if Instant::now() >= cutoff {
                return Err(applied_deadline_exceeded());
            }
            let state = state.transpose().ok_or_else(applied_deadline_exceeded)?;
            return state_response(state);
        }
        let budget = Duration::from_millis(u64::from(request.timeout_ms));
        let deadline = Instant::now() + budget;
        let final_check_lead = WAIT_APPLIED_FINAL_CHECK_LEAD.min(budget / 2);
        // Give cross-process replay one more check before expiry, even during the poll sleep.
        wait_for_applied_state(
            reader,
            request.min_index,
            reader.wait_applied(request.min_index),
            sleep_until(deadline - final_check_lead),
            deadline,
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
    use std::{future::pending, sync::Arc};
    use strata_store::{RaftEntryOwner, RaftLogEntry, create_nephos_fixture};
    use tokio::{process::Command, sync::Notify};
    use tonic::Code;

    const REPLAY_DIR: &str = "STRATA_TEST_WAIT_APPLIED_REPLAY_DIR";
    const APPLY_INDEX: u64 = 1;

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

        let dir = committed_entry().await?;
        let service = LocalStoreService::for_local_node(dir.path()).await?;
        let reader = service.state_reader()?;
        let missed = Notify::new();
        let wait = reader.wait_applied_with_poll(APPLY_INDEX, async || {
            // Mark the first miss and keep the next periodic poll beyond the deadline.
            missed.notify_one();
            pending().await
        });
        let final_check_at = async {
            missed.notified().await;
            // Start the in-budget final check only after replay commits during the poll sleep.
            replay_in_child(dir.path()).await.unwrap();
        };
        let state = wait_for_applied_state(
            reader,
            APPLY_INDEX,
            wait,
            final_check_at,
            Instant::now() + Duration::from_secs(5),
        )
        .await?
        .into_inner();
        assert_eq!((state.commit_index, state.nephos_applied_index), (1, 1));
        Ok(())
    }

    #[tokio::test]
    async fn wait_applied_rejects_replay_after_deadline() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = committed_entry().await?;
        let service = LocalStoreService::for_local_node(dir.path()).await?;
        let reader = service.state_reader()?;
        let missed = Notify::new();
        let wait = reader.wait_applied_with_poll(APPLY_INDEX, async || {
            missed.notify_one();
            pending().await
        });
        tokio::pin!(wait);
        timeout(Duration::from_secs(5), async {
            tokio::select! {
                () = missed.notified() => {},
                state = &mut wait => panic!("replay has not started: {state:?}"),
            }
            let deadline = Instant::now();
            // Withhold handling of the expired deadline until replay has committed.
            replay_in_child(dir.path()).await?;
            assert_eq!(reader.read().await?.nephos_applied_index, APPLY_INDEX);
            let result =
                wait_for_applied_state(reader, APPLY_INDEX, wait, async {}, deadline).await;
            assert_eq!(result.unwrap_err().code(), Code::DeadlineExceeded);
            Ok::<_, Box<dyn std::error::Error>>(())
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn wait_applied_zero_budget_rejects_replay_during_check()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = committed_entry().await?;
        let mut service = LocalStoreService::for_local_node(dir.path()).await?;
        let captured = Arc::new(Notify::new());
        let resume = Arc::new(Notify::new());
        service.reader = Some(
            service
                .reader
                .take()
                .unwrap()
                .with_applied_snapshot_gate(captured.clone(), resume.clone()),
        );

        // Keep the RPC's contention timer beyond the test watchdog so it cannot
        // produce the expected status while the snapshot is paused for replay.
        let watchdog = Duration::from_secs(5);
        let check_timeout = watchdog * 2;
        service.zero_check_timeout = Some(check_timeout);
        let started = Instant::now();
        timeout(watchdog, async {
            let request = service.wait_applied(Request::new(WaitAppliedRequest {
                min_index: APPLY_INDEX,
                timeout_ms: 0,
            }));
            tokio::pin!(request);
            tokio::select! {
                () = captured.notified() => {},
                state = &mut request => panic!("applied snapshot was not captured: {state:?}"),
            }
            replay_in_child(dir.path()).await?;
            resume.notify_one();
            let status = request.await.unwrap_err();
            assert!(
                started.elapsed() < check_timeout,
                "contention timer expired"
            );
            assert_eq!(status.code(), Code::DeadlineExceeded);
            Ok::<_, std::io::Error>(())
        })
        .await??;
        Ok(())
    }

    async fn committed_entry() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let changeset = create_nephos_fixture(dir.path()).await?;
        let mut raft = RaftStore::open(&dir.path().join("raft.db")).await?;
        let entry = RaftLogEntry {
            term: 1,
            index: APPLY_INDEX,
            owner: RaftEntryOwner::Nephos,
            payload: &changeset,
        };
        assert!(raft.append_entries(0, 0, &[entry], entry.index).await?);
        raft.close().await?;
        Ok(dir)
    }

    async fn replay_in_child(path: &Path) -> std::io::Result<()> {
        let replay = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "store_service::tests::wait_applied_checks_durable_progress_at_deadline",
            ])
            .env(REPLAY_DIR, path)
            .kill_on_drop(true)
            .output()
            .await?;
        assert!(
            replay.status.success(),
            "{}",
            String::from_utf8_lossy(&replay.stdout)
        );
        Ok(())
    }
}
