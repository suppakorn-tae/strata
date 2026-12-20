//! Versioned strata contract inputs for builds and integration tests.

pub const STRATA_DESCRIPTOR: &[u8] = include_bytes!("../../../contracts/strata.pb");

pub const CLUSTER_SCHEMA: &str = include_str!("../../../database/strata-cluster.sql");

pub const NODE_SCHEMA: &str = include_str!("../../../database/strata-node.sql");
