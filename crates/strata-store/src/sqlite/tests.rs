//! Exercise the adapter using shipped schemas and synthetic local data.
use super::*;
use sqlx::Connection;

#[tokio::test]
async fn reopening_raft_db_preserves_the_vote_for_a_term() -> Result<(), Box<dyn std::error::Error>>
{
    use crate::{RaftStore, RaftVote};
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("raft.db");
    let candidate_a = "00000000-0000-0000-0000-000000000001";
    let candidate_b = "00000000-0000-0000-0000-000000000002";
    let mut bootstrap = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .connect()
        .await?;
    sqlx::raw_sql(strata_contracts::CLUSTER_SCHEMA)
        .execute(&mut bootstrap)
        .await?;
    bootstrap.close().await?;

    let mut store = RaftStore::open(&path).await?;
    assert!(store.save_vote(4, None).await?);
    assert!(store.grant_vote(4, candidate_a).await?);
    store.close().await?;

    let mut store = RaftStore::open(&path).await?;
    assert_eq!(
        store.load_vote().await?,
        RaftVote {
            term: 4,
            voted_for: Some(candidate_a.to_owned())
        }
    );
    assert!(!store.save_vote(4, None).await?);
    assert!(!store.grant_vote(4, candidate_b).await?);
    assert!(!store.grant_vote(3, candidate_a).await?);
    assert!(store.grant_vote(4, candidate_a).await?);
    assert!(store.grant_vote(5, candidate_b).await?);
    store.close().await?;

    let mut store = RaftStore::open(&path).await?;
    assert_eq!(
        store.load_vote().await?,
        RaftVote {
            term: 5,
            voted_for: Some(candidate_b.to_owned())
        }
    );
    assert!(!store.grant_vote(5, candidate_a).await?);
    Ok(())
}

#[tokio::test]
async fn stale_log_loses_the_election() -> Result<(), Box<dyn std::error::Error>> {
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("raft.db");
    let candidate_a = "00000000-0000-0000-0000-000000000001";
    let candidate_b = "00000000-0000-0000-0000-000000000002";
    let mut bootstrap = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .connect()
        .await?;
    sqlx::raw_sql(strata_contracts::CLUSTER_SCHEMA)
        .execute(&mut bootstrap)
        .await?;
    sqlx::query(
        "INSERT INTO raft_log (log_index, term, owner, payload) VALUES (8, 3, 'blank', X'')",
    )
    .execute(&mut bootstrap)
    .await?;
    bootstrap.close().await?;

    let mut store = RaftStore::open(&path).await?;
    assert!(store.grant_vote(4, candidate_a).await?);
    assert!(!store.request_vote(5, candidate_a, 2, 9).await?);
    assert!(!store.request_vote(5, candidate_a, 3, 7).await?);
    assert_eq!(
        store.load_vote().await?,
        RaftVote {
            term: 5,
            voted_for: None,
        }
    );
    assert!(!store.request_vote(4, candidate_a, 3, 8).await?);
    assert!(store.request_vote(6, candidate_b, 4, 7).await?);
    store.close().await?;

    let mut store = RaftStore::open(&path).await?;
    assert_eq!(
        store.load_vote().await?,
        RaftVote {
            term: 6,
            voted_for: Some(candidate_b.to_owned()),
        }
    );
    assert!(!store.request_vote(6, candidate_a, 4, 7).await?);
    assert!(store.request_vote(6, candidate_b, 4, 7).await?);
    Ok(())
}

#[tokio::test]
async fn raft_append_truncates_only_uncommitted_conflicts() -> Result<(), Box<dyn std::error::Error>>
{
    use crate::{RaftEntryOwner, RaftLogEntry, RaftStore};
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("raft.db");
    let options = SqliteConnectOptions::new().filename(&path);
    let mut fixture = options.clone().create_if_missing(true).connect().await?;
    sqlx::raw_sql(strata_contracts::CLUSTER_SCHEMA)
        .execute(&mut fixture)
        .await?;
    let mut store = RaftStore::open(&path).await?;
    let entry = |term, index, owner, payload| RaftLogEntry {
        term,
        index,
        owner,
        payload,
    };
    let committed = entry(1, 1, RaftEntryOwner::Strata, b"committed");
    let uncommitted = entry(1, 2, RaftEntryOwner::Nephos, b"uncommitted");
    let tail = entry(1, 3, RaftEntryOwner::Blank, b"");
    assert!(store.append(&[committed, uncommitted]).await?);

    // Leave the committed entry unapplied to exercise the durable commit watermark.
    sqlx::query("UPDATE raft_vote SET commit_index = 1, commit_term = 1 WHERE id = 1")
        .execute(&mut fixture)
        .await?;
    let read_log = || {
        sqlx::query_as::<_, (i64, i64, String, Vec<u8>)>(
            "SELECT log_index, term, owner, payload FROM raft_log ORDER BY log_index",
        )
    };
    let committed_row = (1, 1, "strata".to_owned(), b"committed".to_vec());
    let initial_log = vec![
        committed_row.clone(),
        (2, 1, "nephos".to_owned(), b"uncommitted".to_vec()),
        (3, 1, "blank".to_owned(), vec![]),
    ];
    assert!(store.append(&[uncommitted, tail]).await?);
    assert_eq!(read_log().fetch_all(&mut fixture).await?, initial_log);

    let replacement = entry(2, 2, RaftEntryOwner::Membership, b"replacement");
    let forbidden = entry(2, 1, RaftEntryOwner::Blank, b"");
    assert!(!store.append(&[forbidden, replacement]).await?);
    assert_eq!(read_log().fetch_all(&mut fixture).await?, initial_log);

    let invalid = entry(u64::MAX, 3, RaftEntryOwner::Blank, b"");
    assert!(store.append(&[replacement, invalid]).await.is_err());
    assert_eq!(read_log().fetch_all(&mut fixture).await?, initial_log);

    assert!(store.append(&[committed, replacement]).await?);
    store.close().await?;
    fixture.close().await?;

    let mut store = RaftStore::open(&path).await?;
    assert!(!store.append(&[forbidden]).await?);
    let mut reopened = options.connect().await?;
    assert_eq!(
        read_log().fetch_all(&mut reopened).await?,
        vec![
            committed_row,
            (2, 2, "membership".to_owned(), b"replacement".to_vec()),
        ],
    );
    Ok(())
}

#[tokio::test]
async fn raft_append_entries_requires_matching_prefix() -> Result<(), Box<dyn std::error::Error>> {
    use crate::{RaftEntryOwner, RaftLogEntry};
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("raft.db");
    let options = SqliteConnectOptions::new().filename(&path);
    let mut fixture = options.clone().create_if_missing(true).connect().await?;
    sqlx::raw_sql(strata_contracts::CLUSTER_SCHEMA)
        .execute(&mut fixture)
        .await?;
    sqlx::query("INSERT INTO raft_log VALUES (1, 1, 'blank', X''), (2, 2, 'blank', X'')")
        .execute(&mut fixture)
        .await?;
    sqlx::query("UPDATE raft_vote SET commit_index = 1, commit_term = 1 WHERE id = 1")
        .execute(&mut fixture)
        .await?;

    let mut store = RaftStore::open(&path).await?;
    assert!(
        store
            .grant_vote(4, "00000000-0000-0000-0000-000000000001")
            .await?
    );
    let vote = store.load_vote().await?;
    let entry = |term, index| RaftLogEntry {
        term,
        index,
        owner: RaftEntryOwner::Blank,
        payload: b"",
    };
    let read_log = || {
        sqlx::query_as::<_, (i64, i64, String, Vec<u8>)>(
            "SELECT log_index, term, owner, payload FROM raft_log ORDER BY log_index",
        )
    };
    let read_commit = || {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT commit_index, commit_term FROM raft_vote WHERE id = 1",
        )
    };
    let initial_log = read_log().fetch_all(&mut fixture).await?;

    for (term, index) in [(3, 2), (2, 3)] {
        assert!(
            !store
                .append_entries(term, index, &[entry(4, index + 1)], 8)
                .await?
        );
        assert_eq!(read_log().fetch_all(&mut fixture).await?, initial_log);
        assert_eq!(read_commit().fetch_one(&mut fixture).await?, (1, 1));
        assert_eq!(store.load_vote().await?, vote);
    }

    assert!(store.append_entries(2, 2, &[entry(4, 3)], 8).await?);
    assert_eq!(read_commit().fetch_one(&mut fixture).await?, (3, 4));
    assert!(store.append(&[entry(4, 4)]).await?);
    assert!(store.append_entries(4, 3, &[], 8).await?);
    assert!(store.append_entries(1, 1, &[], 1).await?);
    store.close().await?;
    fixture.close().await?;

    let mut reopened = options.connect().await?;
    let mut expected_log = initial_log;
    expected_log.push((3, 4, "blank".to_owned(), vec![]));
    expected_log.push((4, 4, "blank".to_owned(), vec![]));
    assert_eq!(read_log().fetch_all(&mut reopened).await?, expected_log);
    assert_eq!(read_commit().fetch_one(&mut reopened).await?, (3, 4));
    Ok(())
}

#[tokio::test]
async fn raft_commit_advances_only_with_a_majority() -> Result<(), Box<dyn std::error::Error>> {
    use crate::{RaftEntryOwner, RaftLogEntry};
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("raft.db");
    let options = SqliteConnectOptions::new().filename(&path);
    let mut fixture = options.clone().create_if_missing(true).connect().await?;
    sqlx::raw_sql(strata_contracts::CLUSTER_SCHEMA)
        .execute(&mut fixture)
        .await?;
    let read_commit = || {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT commit_index, commit_term FROM raft_vote WHERE id = 1",
        )
    };
    let read_applied =
        || sqlx::query_scalar::<_, i64>("SELECT last_index FROM sm_applied WHERE id = 1");

    let mut store = RaftStore::open(&path).await?;
    assert!(
        store
            .grant_vote(2, "00000000-0000-0000-0000-000000000001")
            .await?
    );
    let entry = |term, index| RaftLogEntry {
        term,
        index,
        owner: RaftEntryOwner::Strata,
        payload: b"proposal",
    };
    assert!(
        store
            .append(&[entry(1, 1), entry(2, 2), entry(2, 3)])
            .await?
    );

    // Only the leader has the new proposals. A majority at index 1 is from an older term.
    assert!(!store.advance_commit_by_majority(2, &[0, 1]).await?);
    assert!(!store.advance_commit_by_majority(1, &[0, 1]).await?);
    assert_eq!(read_commit().fetch_one(&mut fixture).await?, (0, 0));
    assert_eq!(read_applied().fetch_one(&mut fixture).await?, 0);

    // One follower catches up to index 2. Index 3 is still present only on the leader.
    assert!(store.advance_commit_by_majority(2, &[2, 1]).await?);
    assert_eq!(read_commit().fetch_one(&mut fixture).await?, (2, 2));
    assert!(!store.advance_commit_by_majority(2, &[1, 0]).await?);
    assert_eq!(read_commit().fetch_one(&mut fixture).await?, (2, 2));
    assert_eq!(read_applied().fetch_one(&mut fixture).await?, 0);

    // An oversized match index is bounded by the leader's durable log tail.
    assert!(store.advance_commit_by_majority(2, &[u64::MAX, 1]).await?);
    store.close().await?;
    fixture.close().await?;
    let mut reopened = options.connect().await?;
    assert_eq!(read_commit().fetch_one(&mut reopened).await?, (3, 2));
    assert_eq!(read_applied().fetch_one(&mut reopened).await?, 0);
    Ok(())
}

#[tokio::test]
async fn reopening_node_db_preserves_enrolled_identity() {
    let dir = tempfile::tempdir().expect("create temporary directory");
    let path = dir.path().join("state/node.db");
    let mut db = NodeStore::open(&path).await.expect("initialize node.db");
    let node_id = "00000000-0000-0000-0000-000000000001";
    let cluster_id = "00000000-0000-0000-0000-000000000002";

    // Enrollment owns identity creation. Seed an enrolled node in this fixture.
    sqlx::query(
        "INSERT INTO node_identity (id, node_id, name, cluster_id, ca_sha256,
                                        cert_serial, cert_not_after, strata_version, joined_at)
             VALUES (1, ?, 'test-node', ?, ?, 'test-cert', 1000, '0.1.0', 0)",
    )
    .bind(node_id)
    .bind(cluster_id)
    .bind("0".repeat(64))
    .execute(&mut db.0)
    .await
    .expect("seed node identity");
    sqlx::query("UPDATE node_status_cursor SET last_seq = 42 WHERE id = 1")
        .execute(&mut db.0)
        .await
        .expect("seed durable status cursor");
    db.close().await.expect("close node.db");

    for _ in 0..2 {
        let mut db = NodeStore::open(&path).await.expect("reopen node.db");
        assert_eq!(
            db.snapshot().await.unwrap().identity,
            Some(crate::NodeIdentity {
                node_id: node_id.to_owned(),
                name: "test-node".to_owned(),
                cluster_id: cluster_id.to_owned(),
                management_mode: "standalone".to_owned(),
                mode_index: 0,
            })
        );
        let (identity_count, last_seq): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM node_identity), last_seq FROM node_status_cursor WHERE id = 1",
        )
        .fetch_one(&mut db.0)
        .await
        .expect("read persisted state");
        assert_eq!((identity_count, last_seq), (1, 42));
        db.close().await.expect("close reopened node.db");
    }
}

#[tokio::test]
async fn opening_legacy_node_db_migrates_tasks_once() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("node.db");
    let mut legacy = NodeStore::open(&path).await?;
    sqlx::raw_sql(include_str!("../../../../database/fixtures/node-v0.sql"))
        .execute(&mut legacy.0)
        .await?;
    sqlx::query(
        "INSERT INTO local_task(id,kind,state,order_seq)
         VALUES ('00000000-0000-0000-0000-000000000001','restore','running',1)",
    )
    .execute(&mut legacy.0)
    .await?;
    legacy.close().await?;

    let (first, second) = tokio::join!(NodeStore::open(&path), NodeStore::open(&path));
    for store in [first, second] {
        let mut store = store?;
        assert_eq!(store.snapshot().await?.active_tasks, 0);
        let task: (String, String, Option<i64>) =
            sqlx::query_as("SELECT state,error,reported_at FROM local_task")
                .fetch_one(&mut store.0)
                .await?;
        assert_eq!(task.0, "failed");
        assert!(task.1.starts_with("RECOVERY_INPUTS_MISSING"));
        assert_eq!(task.2, None);
        store.close().await?;
    }
    Ok(())
}

#[tokio::test]
async fn local_inventory_and_pool_samples() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let mut store = NodeStore::open(&dir.path().join("node.db")).await?;
    sqlx::raw_sql(include_str!("fixtures.sql"))
        .execute(&mut store.0)
        .await?;
    assert_eq!(
        store.snapshot().await?,
        crate::NodeSnapshot {
            identity: None,
            live_workload_specs: 1,
            runtime_units: 1,
            vpcs: 1,
            volumes: 1,
            active_tasks: 1,
        }
    );

    let pool = "00000000-0000-0000-0000-000000000001";
    let sample = |sampled_at_ms, used_bytes| PoolSample {
        size_bytes: 1024,
        used_bytes,
        meta_used_pct: 25.0,
        sampled_at_ms,
    };
    assert!(store.record_pool_sample(pool, sample(10, 512)).await?);
    assert!(!store.record_pool_sample(pool, sample(10, 128)).await?);
    assert!(!store.record_pool_sample(pool, sample(9, 128)).await?);
    assert!(!store.record_pool_sample("unknown", sample(11, 128)).await?);
    assert!(
        store
            .record_pool_sample(pool, sample(11, -1))
            .await
            .is_err()
    );
    let row: (i64, i64, i64, i64) =
        sqlx::query_as("SELECT used_bytes,sampled_at,warn_pct,block_pct FROM thin_pool")
            .fetch_one(&mut store.0)
            .await?;
    assert_eq!(row, (512, 10, 70, 85));
    store.close().await?;
    Ok(())
}

#[tokio::test]
async fn cluster_diagnostics_are_read_only() -> Result<(), Box<dyn std::error::Error>> {
    use sqlx::ConnectOptions;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("raft.db");
    let mut writer = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .connect()
        .await?;
    sqlx::raw_sql(strata_contracts::CLUSTER_SCHEMA)
        .execute(&mut writer)
        .await?;
    sqlx::raw_sql(
        "UPDATE sm_applied SET last_index=10,last_term=3,membership_index=7;
        INSERT INTO member(node_id,name,address,role,joined_at) VALUES
        ('00000000-0000-0000-0000-000000000001','one','192.0.2.1','voter',0),
        ('00000000-0000-0000-0000-000000000002','two','192.0.2.2','learner',0);",
    )
    .execute(&mut writer)
    .await?;
    writer.close().await?;
    let mut store = ClusterStore::open(&path).await?;
    assert_eq!(
        store.snapshot().await?,
        crate::ClusterSnapshot {
            last_index: 10,
            last_term: 3,
            membership_index: 7,
            voters: 1,
            majority: 1,
        }
    );
    assert!(
        sqlx::query("DELETE FROM sm_applied")
            .execute(&mut store.0)
            .await
            .is_err()
    );
    Ok(())
}
