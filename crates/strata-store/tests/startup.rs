//! Verify the public store boundary against real temporary files.
use strata_store::{ClusterStore, NodeSnapshot, NodeStore};

#[tokio::test]
async fn standalone_startup_never_creates_cluster_state() {
    let dir = tempfile::tempdir().unwrap();
    let node = dir.path().join("node.db");
    let raft = dir.path().join("raft.db");
    for _ in 0..2 {
        let mut store = NodeStore::open(&node).await.unwrap();
        assert_eq!(store.snapshot().await.unwrap(), NodeSnapshot::default());
        store.close().await.unwrap();
    }
    assert!(ClusterStore::open(&raft).await.is_err());
    assert!(!raft.exists());
}
