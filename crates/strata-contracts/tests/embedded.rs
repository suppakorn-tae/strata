//! Verify consumers receive the correct artifact through each public crate export.
use std::path::Path;
use strata_contracts::{CLUSTER_SCHEMA, NODE_SCHEMA, STRATA_DESCRIPTOR};

#[test]
fn embedded_contracts_match_their_source_artifacts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (path, embedded) in [
        ("contracts/strata.pb", STRATA_DESCRIPTOR),
        ("database/strata-cluster.sql", CLUSTER_SCHEMA.as_bytes()),
        ("database/strata-node.sql", NODE_SCHEMA.as_bytes()),
    ] {
        let artifact = std::fs::read(root.join(path)).expect("missing contract artifact");
        assert!(!artifact.is_empty(), "empty {path}");
        assert!(embedded == artifact, "wrong artifact exported for {path}");
    }
}
