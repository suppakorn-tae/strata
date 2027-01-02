//! Verify proposal apply, rollback, and replay against a file-backed Nephos copy.
use crate::{
    NephosProposal, NephosProposalError, NephosProposalRuntime, RaftEntryOwner, RaftLogEntry,
    RaftStore, RaftStoreState, StoreError,
};
use sqlx::{ConnectOptions, Connection, sqlite::SqliteConnectOptions};
use std::{future::pending, path::Path, process::Command, time::Duration};
use tokio::{sync::Notify, time::timeout};

use super::fixtures::{create_databases, insert_changeset};

#[tokio::test]
async fn store_state_reports_persisted_snapshot_positions() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    let mut nephos = create_databases(&raft_path, &nephos_path).await?;
    let mut raft = RaftStore::open(&raft_path).await?;
    sqlx::raw_sql(
        "UPDATE raft_vote SET term = 5, commit_index = 12, commit_term = 4 WHERE id = 1;
         UPDATE sm_applied SET last_index = 11, last_term = 4, membership_index = 7 WHERE id = 1;
         UPDATE raft_purged SET last_index = 7, last_term = 3 WHERE id = 1;
         INSERT INTO raft_snapshot (owner, last_index, last_term, path, size_bytes, sha256, taken_at)
         VALUES ('strata', 9, 4, 'strata-snapshot.db', 0, printf('%064d', 0), 0),
                ('nephos', 8, 3, 'nephos-snapshot.db', 0, printf('%064d', 0), 0);",
    )
    .execute(&mut raft.0)
    .await?;
    sqlx::query("UPDATE store_applied SET raft_index = 10, raft_term = 4 WHERE id = 1")
        .execute(&mut nephos)
        .await?;

    assert_eq!(
        raft.state_reader(&nephos_path).read().await?,
        RaftStoreState {
            commit_index: 12,
            nephos_applied_index: 10,
            strata_applied_index: 11,
            nephos_snapshot_index: 8,
            strata_snapshot_index: 9,
            purged_index: 7,
            term: 5,
        }
    );
    Ok(())
}

#[tokio::test]
async fn store_state_retries_when_nephos_applies_between_reads()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    create_databases(&raft_path, &nephos_path)
        .await?
        .close()
        .await?;
    let mut raft = RaftStore::open(&raft_path).await?;
    assert!(raft.save_vote(3, None).await?);
    let changeset = insert_changeset(1, b"proposal")?;
    let entry = RaftLogEntry {
        term: 3,
        index: 1,
        owner: RaftEntryOwner::Nephos,
        payload: &changeset,
    };
    let blank = RaftLogEntry {
        index: 2,
        owner: RaftEntryOwner::Blank,
        payload: b"",
        ..entry
    };
    let reader = raft.state_reader(&nephos_path);
    let mut attempts = 0;
    let state = reader
        .read_consistent(async || {
            attempts += 1;
            if attempts == 1 {
                assert!(raft.append_entries(0, 0, &[entry], 1).await?);
                raft.apply_committed_nephos(&nephos_path, entry, apply_changeset)
                    .await?;
                assert!(raft.append_entries(3, 1, &[blank], 2).await?);
            }
            Ok(())
        })
        .await?;
    assert_eq!(attempts, 2);
    assert_eq!((state.commit_index, state.nephos_applied_index), (2, 1));
    Ok(())
}

#[tokio::test]
async fn wait_applied_wakes_on_replay_after_first_missed_read()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    create_databases(&raft_path, &nephos_path)
        .await?
        .close()
        .await?;
    let mut raft = RaftStore::open(&raft_path).await?;
    let changeset = insert_changeset(1, b"proposal")?;
    let entry = RaftLogEntry {
        term: 3,
        index: 1,
        owner: RaftEntryOwner::Nephos,
        payload: &changeset,
    };
    assert!(raft.append_entries(0, 0, &[entry], 1).await?);
    raft.close().await?;

    let reader = crate::RaftStateReader::new(&raft_path, &nephos_path);
    let missed = Notify::new();
    let wait = reader.wait_for_apply(1, async || {
        // Start replay after the missed read and hold the fallback poll past the deadline.
        missed.notify_one();
        pending().await
    });
    let replay = async {
        missed.notified().await;
        RaftStore::open(&raft_path)
            .await?
            .recover_committed_nephos(&nephos_path, apply_changeset)
            .await
    };
    let (state, ()) = timeout(Duration::from_secs(5), async {
        tokio::try_join!(wait, replay)
    })
    .await??;
    assert_eq!((state.commit_index, state.nephos_applied_index), (1, 1));
    Ok(())
}

async fn apply_changeset(
    transaction: &mut super::NephosApplyTransaction<'_>,
    payload: &[u8],
) -> Result<(), crate::StoreError> {
    transaction.apply_changeset(payload).await
}

#[tokio::test]
async fn stale_nephos_proposal_does_not_write() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    let mut nephos_db = create_databases(&raft_path, &nephos_path).await?;
    let mut store = RaftStore::open(&raft_path).await?;
    assert!(store.save_vote(3, None).await?);
    let first_changeset = insert_changeset(1, b"first")?;
    let first = RaftLogEntry {
        term: 3,
        index: 1,
        owner: RaftEntryOwner::Nephos,
        payload: &first_changeset,
    };
    assert!(store.append_entries(0, 0, &[first], 1).await?);
    store
        .apply_committed_nephos(&nephos_path, first, apply_changeset)
        .await?;

    let error = store
        .append_nephos_proposal(
            &nephos_path,
            NephosProposal {
                leader_term: 3,
                base_applied_index: 0,
                changeset: b"stale",
                request_id: "stale",
                now_ms: 0,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(error, crate::NephosProposalError::StaleBase));

    let log: Vec<(u64, u64, Vec<u8>)> =
        sqlx::query_as("SELECT log_index, term, payload FROM raft_log ORDER BY log_index")
            .fetch_all(&mut store.0)
            .await?;
    assert_eq!(log, [(1, 3, first_changeset)]);
    let commit: u64 = sqlx::query_scalar("SELECT commit_index FROM raft_vote WHERE id = 1")
        .fetch_one(&mut store.0)
        .await?;
    assert_eq!(commit, 1);
    let applied: (u64, u64) =
        sqlx::query_as("SELECT raft_index, raft_term FROM store_applied WHERE id = 1")
            .fetch_one(&mut nephos_db)
            .await?;
    assert_eq!(applied, (1, 3));
    let changes: Vec<Vec<u8>> = sqlx::query_scalar("SELECT payload FROM applied_changes")
        .fetch_all(&mut nephos_db)
        .await?;
    assert_eq!(changes, [b"first".to_vec()]);
    Ok(())
}

struct TestRuntime<'a> {
    raft_path: &'a Path,
    match_indexes: &'a [u64],
}

impl NephosProposalRuntime for TestRuntime<'_> {
    async fn check_leader(&self, _: u64) -> Result<(), NephosProposalError> {
        Ok(())
    }

    async fn commit(
        &self,
        leader_term: u64,
        _: RaftLogEntry<'_>,
    ) -> Result<(), NephosProposalError> {
        let mut raft = RaftStore::open(self.raft_path).await?;
        raft.advance_commit_by_majority(leader_term, self.match_indexes)
            .await?;
        Ok(())
    }

    async fn apply(
        &self,
        transaction: &mut super::NephosApplyTransaction<'_>,
        payload: &[u8],
    ) -> Result<(), StoreError> {
        transaction.apply_changeset(payload).await
    }
}

#[tokio::test]
async fn proposal_reports_missing_nephos_as_database_error()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    create_databases(&raft_path, &nephos_path)
        .await?
        .close()
        .await?;
    let mut raft = RaftStore::open(&raft_path).await?;
    assert!(raft.save_vote(3, None).await?);
    let missing = dir.path().join("missing.db");
    let error = raft
        .propose_nephos(
            &missing,
            NephosProposal {
                leader_term: 3,
                base_applied_index: 0,
                changeset: b"",
                request_id: "",
                now_ms: 0,
            },
            &TestRuntime {
                raft_path: &raft_path,
                match_indexes: &[1, 0],
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        NephosProposalError::Store(StoreError::Database(_))
    ));
    assert!(!missing.exists());
    Ok(())
}

#[tokio::test]
async fn proposal_retry_requires_commit_and_survives_a_leadership_change()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    let mut nephos = create_databases(&raft_path, &nephos_path).await?;
    let mut raft = RaftStore::open(&raft_path).await?;
    assert!(raft.save_vote(3, None).await?);
    let changeset = insert_changeset(1, b"changes")?;
    let request = |term, base, request_id, now_ms| NephosProposal {
        leader_term: term,
        base_applied_index: base,
        changeset: &changeset,
        request_id,
        now_ms,
    };
    let mut runtime = TestRuntime {
        raft_path: &raft_path,
        match_indexes: &[0, 0],
    };
    let pending = raft
        .propose_nephos(&nephos_path, request(3, 0, "first", 0), &runtime)
        .await;
    assert!(matches!(pending, Err(NephosProposalError::NotCommitted)));
    let applied_index = || sqlx::query_scalar::<_, u64>("SELECT raft_index FROM store_applied");
    assert_eq!(applied_index().fetch_one(&mut nephos).await?, 0);

    let next = raft
        .propose_nephos(&nephos_path, request(3, 0, "second", 1), &runtime)
        .await;
    assert!(matches!(next, Err(NephosProposalError::Pending)));
    runtime.match_indexes = &[1, 0];
    let committed = raft
        .propose_nephos(&nephos_path, request(3, 0, "first", 2), &runtime)
        .await?;
    assert_eq!(committed, (1, 3));
    assert_eq!(applied_index().fetch_one(&mut nephos).await?, 1);

    raft.close().await?;
    let mut raft = RaftStore::open(&raft_path).await?;
    assert!(raft.save_vote(4, None).await?);
    let fenced = raft
        .propose_nephos(&nephos_path, request(3, 0, "first", 3), &runtime)
        .await;
    assert!(matches!(fenced, Err(NephosProposalError::NotLeader)));
    let duplicate = raft
        .propose_nephos(&nephos_path, request(4, 0, "first", 3), &runtime)
        .await?;
    assert_eq!(duplicate, committed);
    let expired = raft
        .propose_nephos(&nephos_path, request(4, 0, "first", 600_001), &runtime)
        .await;
    assert!(matches!(expired, Err(NephosProposalError::StaleBase)));

    let count: u64 = sqlx::query_scalar("SELECT count(*) FROM raft_log")
        .fetch_one(&mut raft.0)
        .await?;
    assert_eq!(count, 1);
    let changes: Vec<Vec<u8>> = sqlx::query_scalar("SELECT payload FROM applied_changes")
        .fetch_all(&mut nephos)
        .await?;
    assert_eq!(changes, [b"changes".to_vec()]);
    Ok(())
}

#[tokio::test]
async fn committed_sqlite_proposal_applies_atomically_and_once()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    let mut nephos_db = create_databases(&raft_path, &nephos_path).await?;

    let mut store = RaftStore::open(&raft_path).await?;
    let changeset = insert_changeset(1, b"proposal")?;
    let entry = RaftLogEntry {
        term: 3,
        index: 2,
        owner: RaftEntryOwner::Nephos,
        payload: &changeset,
    };
    let blank = RaftLogEntry {
        index: 1,
        owner: RaftEntryOwner::Blank,
        payload: b"",
        ..entry
    };
    assert!(store.append_entries(0, 0, &[blank, entry], 1).await?);
    assert!(
        store
            .apply_committed_nephos(&nephos_path, entry, async |_, _| {
                panic!("uncommitted proposal reached the applier")
            })
            .await
            .is_err()
    );
    assert!(store.append_entries(3, 2, &[], 2).await?);

    let applied_position = || {
        sqlx::query_as::<_, (u64, u64)>(
            "SELECT raft_index, raft_term FROM store_applied WHERE id = 1",
        )
    };
    let changes = || sqlx::query_scalar::<_, Vec<u8>>("SELECT payload FROM applied_changes");

    sqlx::query("ALTER TABLE applied_changes RENAME TO renamed_changes")
        .execute(&mut nephos_db)
        .await?;
    let error = store
        .apply_committed_nephos(&nephos_path, entry, apply_changeset)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("incompatible with the local schema")
    );
    assert_eq!(applied_position().fetch_one(&mut nephos_db).await?, (0, 0));
    sqlx::query("ALTER TABLE renamed_changes RENAME TO applied_changes")
        .execute(&mut nephos_db)
        .await?;

    // Fail the watermark update after the applier has written its data.
    sqlx::raw_sql(
        "CREATE TRIGGER reject_watermark BEFORE UPDATE ON store_applied
         BEGIN SELECT RAISE(ABORT, 'injected watermark failure'); END;",
    )
    .execute(&mut nephos_db)
    .await?;
    let error = store
        .apply_committed_nephos(&nephos_path, entry, apply_changeset)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("injected watermark failure"));
    assert_eq!(applied_position().fetch_one(&mut nephos_db).await?, (0, 0));
    assert!(changes().fetch_all(&mut nephos_db).await?.is_empty());
    sqlx::query("DROP TRIGGER reject_watermark")
        .execute(&mut nephos_db)
        .await?;

    let applied = store
        .apply_committed_nephos(&nephos_path, entry, apply_changeset)
        .await?;
    assert_eq!(applied, (2, 3));
    store.close().await?;
    nephos_db.close().await?;

    let mut store = RaftStore::open(&raft_path).await?;
    let replayed = store
        .apply_committed_nephos(&nephos_path, entry, async |_, _| {
            panic!("already applied proposal reached the applier")
        })
        .await?;
    assert_eq!(replayed, applied);
    let mut nephos_db = SqliteConnectOptions::new()
        .filename(&nephos_path)
        .connect()
        .await?;
    assert_eq!(applied_position().fetch_one(&mut nephos_db).await?, applied);
    assert_eq!(changes().fetch_all(&mut nephos_db).await?, [b"proposal"]);
    Ok(())
}

#[tokio::test]
async fn crash_before_apply_replays_committed_proposals_once()
-> Result<(), Box<dyn std::error::Error>> {
    const CRASH_RAFT_PATH: &str = "STRATA_TEST_CRASH_BEFORE_APPLY_RAFT_PATH";
    const COMMITTED_EXIT: i32 = 17;
    if let Some(path) = std::env::var_os(CRASH_RAFT_PATH) {
        let raft_path = Path::new(&path);
        let mut store = RaftStore::open(raft_path).await?;
        assert!(store.save_vote(3, None).await?);
        store
            .append_nephos_proposal(
                &raft_path.with_file_name("nephos.db"),
                NephosProposal {
                    leader_term: 3,
                    base_applied_index: 0,
                    changeset: &insert_changeset(1, b"first")?,
                    request_id: "crash-before-apply",
                    now_ms: 50,
                },
            )
            .await?;
        assert!(store.advance_commit_by_majority(3, &[1, 0]).await?);
        let legacy_changeset = insert_changeset(2, b"second")?;
        let first = RaftLogEntry {
            term: 3,
            index: 3,
            owner: RaftEntryOwner::Nephos,
            payload: &legacy_changeset,
        };
        let entries = [
            RaftLogEntry {
                index: 2,
                owner: RaftEntryOwner::Blank,
                payload: b"",
                ..first
            },
            first,
            RaftLogEntry {
                index: 4,
                payload: b"uncommitted",
                ..first
            },
        ];
        assert!(store.append_entries(3, 1, &entries, 3).await?);
        // Exit before applying or running any Rust or SQLite connection cleanup.
        std::process::exit(COMMITTED_EXIT);
    }

    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    let mut nephos_db = create_databases(&raft_path, &nephos_path).await?;
    let status = Command::new(std::env::current_exe()?)
        .arg("crash_before_apply_replays_committed_proposals_once")
        .env(CRASH_RAFT_PATH, &raft_path)
        .status()?;
    assert_eq!(status.code(), Some(COMMITTED_EXIT));
    let mut proposal_calls = 0;

    let mut store = RaftStore::open(&raft_path).await?;
    store
        .recover_committed_nephos(&nephos_path, async |transaction, changeset| {
            proposal_calls += 1;
            transaction.apply_changeset(changeset).await
        })
        .await?;
    assert_eq!(proposal_calls, 2);
    store.close().await?;

    let mut store = RaftStore::open(&raft_path).await?;
    store
        .recover_committed_nephos(&nephos_path, async |_, _| {
            panic!("already applied or uncommitted proposal reached the applier")
        })
        .await?;

    let position: (u64, u64) =
        sqlx::query_as("SELECT raft_index, raft_term FROM store_applied WHERE id = 1")
            .fetch_one(&mut nephos_db)
            .await?;
    assert_eq!(position, (3, 3));
    let changes: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT payload FROM applied_changes ORDER BY rowid")
            .fetch_all(&mut nephos_db)
            .await?;
    assert_eq!(changes, [b"first".as_slice(), b"second".as_slice()]);
    Ok(())
}
