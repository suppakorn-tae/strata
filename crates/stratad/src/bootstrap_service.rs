//! Initialize the first voter through the root-only local RPC.

use std::{
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    time::SystemTime,
};

use strata_store::{BootstrapCluster, BootstrapOutcome, NodeStore, RaftStore, StoreError};
use stratad::{
    Clock, SystemClock,
    wire::{
        ClusterStatus, InitRequest, ManagementMode, Member, MemberStatus, NodeFacts,
        bootstrap_service_server::BootstrapService, member::Role,
    },
};
use tonic::{Request, Response, Status};
use uuid::Uuid;

pub(crate) struct LocalBootstrapService<C> {
    state_dir: PathBuf,
    clock: C,
    new_ids: fn() -> (Uuid, Uuid),
}

impl LocalBootstrapService<SystemClock> {
    pub(crate) fn for_local_node(state_dir: &Path) -> Self {
        Self {
            state_dir: state_dir.to_owned(),
            clock: SystemClock,
            new_ids: || (Uuid::now_v7(), Uuid::now_v7()),
        }
    }
}

#[cfg(test)]
impl LocalBootstrapService<stratad::FakeClock> {
    pub(crate) fn for_test(state_dir: &Path, clock: stratad::FakeClock) -> Self {
        Self {
            state_dir: state_dir.to_owned(),
            clock,
            new_ids: || (Uuid::from_u128(100), Uuid::from_u128(101)),
        }
    }
}

#[tonic::async_trait]
impl<C: Clock + Send + Sync + 'static> BootstrapService for LocalBootstrapService<C> {
    async fn init(&self, request: Request<InitRequest>) -> Result<Response<ClusterStatus>, Status> {
        let InitRequest {
            facts,
            cluster_name,
            vip_address,
            vip_prefix_len,
            ..
        } = request.into_inner();
        let facts = facts.ok_or_else(|| Status::invalid_argument("node facts are required"))?;
        validate(&cluster_name, &vip_address, vip_prefix_len, &facts)?;

        // A compute member has a local identity even when it has no Raft database.
        let mut node = NodeStore::open(&self.state_dir.join("node.db"))
            .await
            .map_err(store_status)?;
        if let Some(identity) = node.snapshot().await.map_err(store_status)?.identity {
            return Err(already_initialized(&identity.cluster_id));
        }

        let (cluster_id, node_id) = (self.new_ids)();
        let cluster_id = cluster_id.to_string();
        let node_id = node_id.to_string();
        let now = self.clock.now();
        let elapsed = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        let now_ms = i64::try_from(elapsed.as_millis())
            .map_err(|_| Status::internal("local clock is out of range"))?;
        let seed = BootstrapCluster {
            cluster_id: &cluster_id,
            cluster_name: &cluster_name,
            vip_address: &vip_address,
            vip_prefix_len,
            node_id: &node_id,
            node_name: &facts.name,
            node_address: &facts.address,
            grpc_port: facts.grpc_port,
            now_ms,
        };
        let (preferred, leader_rank) =
            match RaftStore::initialize_cluster(&self.state_dir.join("raft.db"), seed)
                .await
                .map_err(store_status)?
            {
                BootstrapOutcome::Initialized {
                    preferred,
                    leader_rank,
                } => (preferred, leader_rank),
                BootstrapOutcome::AlreadyInitialized { cluster_id } => {
                    return Err(already_initialized(&cluster_id));
                }
            };

        let as_of = prost_types::Timestamp::from(now);
        Ok(Response::new(ClusterStatus {
            cluster_id,
            quorum: true,
            voters: 1,
            voters_up: 1,
            majority: 1,
            members: vec![MemberStatus {
                member: Some(Member {
                    node_id,
                    name: facts.name,
                    address: facts.address,
                    grpc_port: facts.grpc_port,
                    role: Role::Voter.into(),
                    preferred,
                    leader_rank,
                    joined_at: Some(as_of),
                    ..Default::default()
                }),
                up: true,
                last_seen: Some(as_of),
                strata_version: facts.strata_version,
                api_minor: facts.api_minor,
                ..Default::default()
            }],
            vip_address,
            api_minor_min: facts.api_minor,
            as_of: Some(as_of),
            management_mode: ManagementMode::Standalone.into(),
            ..Default::default()
        }))
    }
}

#[allow(clippy::result_large_err)]
fn validate(
    cluster_name: &str,
    vip_address: &str,
    vip_prefix_len: u32,
    facts: &NodeFacts,
) -> Result<(), Status> {
    if cluster_name.trim().is_empty() {
        return Err(Status::invalid_argument("cluster name is required"));
    }
    if !vip_address.parse::<Ipv4Addr>().is_ok_and(is_bootstrap_vip)
        || !(1..=32).contains(&vip_prefix_len)
    {
        return Err(Status::invalid_argument(
            "VIP requires a non-loopback, specified IPv4 address and a prefix from 1 to 32",
        ));
    }
    if facts.name.trim().is_empty() || facts.name.contains('\0') || facts.name.chars().count() > 63
    {
        return Err(Status::invalid_argument(
            "node name must contain 1 to 63 characters",
        ));
    }
    if facts.address.parse::<IpAddr>().is_err() || !(1..=65535).contains(&facts.grpc_port) {
        return Err(Status::invalid_argument(
            "node facts require a management IP and a gRPC port from 1 to 65535",
        ));
    }
    Ok(())
}

pub(crate) fn is_bootstrap_vip(address: Ipv4Addr) -> bool {
    !address.is_unspecified() && !address.is_loopback()
}

fn already_initialized(cluster_id: &str) -> Status {
    Status::already_exists(format!("cluster {cluster_id} is already initialized"))
}

fn store_status(error: StoreError) -> Status {
    eprintln!("stratad: initialize cluster: {error}");
    Status::internal("local cluster initialization failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use strata_store::ClusterStore;
    use stratad::FakeClock;
    use tonic::Code;

    const CLUSTER_ID: &str = "01890abc-def0-7000-8000-000000000001";
    const VOTER_ID: &str = "01890abc-def0-7000-8000-000000000002";

    #[tokio::test]
    async fn init_rejects_wildcard_and_loopback_vips() {
        let dir = tempfile::tempdir().unwrap();
        let bootstrap =
            LocalBootstrapService::for_test(dir.path(), FakeClock::new(SystemTime::UNIX_EPOCH));
        for address in ["", "0.0.0.0", "::", "127.0.0.2", "::1"] {
            let error = bootstrap
                .init(Request::new(InitRequest {
                    cluster_name: "first-cluster".into(),
                    vip_address: address.into(),
                    vip_prefix_len: 24,
                    facts: Some(NodeFacts {
                        name: "first-voter".into(),
                        address: "192.0.2.10".into(),
                        grpc_port: 7444,
                        ..Default::default()
                    }),
                    ..Default::default()
                }))
                .await
                .unwrap_err();
            assert_eq!(error.code(), Code::InvalidArgument, "VIP {address:?}");
        }
        assert!(!dir.path().join("raft.db").exists());
    }

    #[tokio::test]
    async fn second_init_preserves_cluster_and_first_voter() {
        let dir = tempfile::tempdir().unwrap();
        let bootstrap = LocalBootstrapService {
            state_dir: dir.path().to_owned(),
            clock: FakeClock::new(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            new_ids: || (CLUSTER_ID.parse().unwrap(), VOTER_ID.parse().unwrap()),
        };
        let mut request = InitRequest {
            facts: Some(NodeFacts {
                name: "first-voter".into(),
                address: "192.0.2.10".into(),
                grpc_port: 7444,
                ..Default::default()
            }),
            cluster_name: "first-cluster".into(),
            vip_address: "192.0.2.20".into(),
            vip_prefix_len: 24,
            interface: "eth0".into(),
        };
        let status = bootstrap
            .init(Request::new(request.clone()))
            .await
            .expect("fresh node accepts Init")
            .into_inner();
        assert_eq!(status.cluster_id, CLUSTER_ID);
        assert_eq!(status.management_mode(), ManagementMode::Standalone);
        assert_eq!(status.voters, 1);
        let [member_status] = status.members.as_slice() else {
            panic!("expected exactly one member");
        };
        let voter = member_status.member.as_ref().unwrap();
        assert_eq!(voter.node_id, VOTER_ID);
        assert_eq!(voter.role(), Role::Voter);
        assert_eq!(voter.name, "first-voter");
        assert_eq!(voter.address, "192.0.2.10");
        assert_eq!(voter.grpc_port, 7444);

        // Use a new service and a different identity to catch replacement on retry.
        let bootstrap = LocalBootstrapService {
            new_ids: || {
                (
                    "01890abc-def0-7000-8000-000000000003".parse().unwrap(),
                    "01890abc-def0-7000-8000-000000000004".parse().unwrap(),
                )
            },
            ..bootstrap
        };
        request.cluster_name = "other-cluster".into();
        request.facts.as_mut().unwrap().name = "other-voter".into();
        let error = bootstrap.init(Request::new(request)).await.unwrap_err();
        assert_eq!(error.code(), Code::AlreadyExists);
        assert_eq!(
            error.message(),
            format!("cluster {CLUSTER_ID} is already initialized")
        );

        let voters = ClusterStore::open(&dir.path().join("raft.db"))
            .await
            .unwrap()
            .bootstrap_voter_ids()
            .await
            .unwrap();
        assert_eq!(voters, vec![(CLUSTER_ID.to_owned(), VOTER_ID.to_owned())]);
    }
}
