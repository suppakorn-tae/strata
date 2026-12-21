//! Owned diagnostic records. Node and Raft databases have independent read views.
#[derive(Debug, PartialEq, Eq)]
pub struct NodeIdentity {
    pub node_id: String,
    pub name: String,
    pub cluster_id: String,
    pub management_mode: String,
    pub mode_index: i64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct NodeSnapshot {
    pub identity: Option<NodeIdentity>,
    pub live_workload_specs: i64,
    pub runtime_units: i64,
    pub vpcs: i64,
    pub volumes: i64,
    pub active_tasks: i64,
}

/// Local applied state. This cannot establish leadership or authorize a write.
#[derive(Debug, PartialEq, Eq)]
pub struct ClusterSnapshot {
    pub last_index: i64,
    pub last_term: i64,
    pub membership_index: i64,
    pub voters: i64,
    pub majority: i64,
}
