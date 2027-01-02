//! Authenticate one-time join requests and grant compute membership.

use std::{
    collections::HashSet,
    net::IpAddr,
    path::{Path, PathBuf},
    time::SystemTime,
};

use prost_types::Timestamp;
use sha2::{Digest, Sha256};
use strata_store::{BootstrapJoin, JoinRedemption, JoinTokenBinding, RaftStore};
use stratad::{
    Clock, SystemClock,
    wire::{
        ClusterConfig, JoinRequest, JoinResponse, Member, NodeFacts,
        join_service_server::JoinService, member::Role,
    },
};
use tonic::{Request, Response, Status};
use uuid::Uuid;

use crate::join_token_service::{decode_token_binding, token_hash};

pub(crate) struct JoinCertificate {
    pub(crate) der: Vec<u8>,
    pub(crate) serial: String,
}

pub(crate) struct JoinCertificateProvider {
    pub(crate) ca_der: Vec<u8>,
    pub(crate) issue: fn(&str, &[u8]) -> Option<JoinCertificate>,
}

pub(crate) struct LocalJoinService<C> {
    pub(crate) raft_path: PathBuf,
    pub(crate) clock: C,
    pub(crate) certificates: Option<JoinCertificateProvider>,
}

impl LocalJoinService<SystemClock> {
    pub(crate) fn for_local_node(state_dir: &Path) -> Self {
        Self {
            raft_path: state_dir.join("raft.db"),
            clock: SystemClock,
            // S03-04 provisions the CA and exposes Join over the cluster transport.
            certificates: None,
        }
    }
}

#[tonic::async_trait]
impl<C: Clock + Send + Sync + 'static> JoinService for LocalJoinService<C> {
    async fn join(&self, request: Request<JoinRequest>) -> Result<Response<JoinResponse>, Status> {
        let JoinRequest {
            token,
            csr_der,
            facts,
        } = request.into_inner();
        let (vip_address, ca_prefix) = decode_token_binding(&token).ok_or_else(unauthenticated)?;
        if self
            .certificates
            .as_ref()
            .is_some_and(|provider| !Sha256::digest(&provider.ca_der).starts_with(&ca_prefix))
        {
            return Err(unauthenticated());
        }
        let facts = facts.ok_or_else(|| Status::invalid_argument("node facts are required"))?;
        let address = facts
            .address
            .parse::<IpAddr>()
            .map_err(|_| Status::invalid_argument("a management IP is required"))?
            .to_string();
        if facts.name.trim().is_empty()
            || facts.name.contains('\0')
            || facts.name.chars().count() > 63
            || !(1..=65535).contains(&facts.grpc_port)
        {
            return Err(Status::invalid_argument("invalid node name or gRPC port"));
        }
        let additional_disk_devices = facts
            .additional_disks
            .iter()
            .map(|disk| disk.device.clone())
            .collect::<Vec<_>>();
        let node_id = Uuid::now_v7().to_string();
        let mut store = RaftStore::open(&self.raft_path).await.map_err(|error| {
            eprintln!("stratad: open join store: {error}");
            Status::unavailable("local cluster store is unavailable")
        })?;
        let outcome = store
            .redeem_bootstrap_join_token(
                BootstrapJoin {
                    token_hash: &token_hash(&token),
                    vip_address,
                    binding: JoinTokenBinding {
                        node_name: &facts.name,
                        disk_device: &facts.disk_device,
                        additional_disk_devices: &additional_disk_devices,
                    },
                    node_id: &node_id,
                    address: &address,
                    grpc_port: facts.grpc_port,
                },
                || clock_ms(&self.clock),
                || {
                    validate_facts(&facts)?;
                    if csr_der.is_empty() {
                        return Err(Status::invalid_argument("a CSR is required"));
                    }
                    Ok(())
                },
                || {
                    let provider = self
                        .certificates
                        .as_ref()
                        .ok_or_else(|| Status::unavailable("cluster CA is unavailable"))?;
                    let certificate = (provider.issue)(&node_id, &csr_der)
                        .ok_or_else(|| Status::unavailable("join certificate issuance failed"))?;
                    Ok((certificate, &provider.ca_der))
                },
            )
            .await
            .map_err(|error| {
                eprintln!("stratad: redeem join token: {error}");
                Status::internal("join redemption failed")
            })?;

        use strata_store::JoinMemberRole;
        let (cluster, members, (certificate, ca_der)) = match outcome {
            JoinRedemption::Granted {
                cluster,
                members,
                certificate,
            } => (cluster, members, certificate),
            JoinRedemption::Unauthenticated => return Err(unauthenticated()),
            JoinRedemption::Unavailable => {
                return Err(Status::unavailable("cluster admission is unavailable"));
            }
            JoinRedemption::BindingMismatch => {
                return Err(Status::failed_precondition(
                    "node facts differ from token binding",
                ));
            }
            JoinRedemption::NameTaken => {
                return Err(Status::failed_precondition("node name is already taken"));
            }
            JoinRedemption::AddressTaken => {
                return Err(Status::failed_precondition("node address is already taken"));
            }
            JoinRedemption::Rejected(status) => return Err(status),
        };
        let members = members
            .into_iter()
            .map(|member| Member {
                node_id: member.node_id,
                name: member.name,
                address: member.address,
                grpc_port: member.grpc_port,
                role: match member.role {
                    JoinMemberRole::Voter => Role::Voter,
                    JoinMemberRole::Learner => Role::Learner,
                    JoinMemberRole::Compute => Role::Compute,
                }
                .into(),
                preferred: member.preferred,
                leader_rank: member.leader_rank,
                joined_at: Some(timestamp(member.joined_at_ms)),
                removed_at: member.removed_at_ms.map(timestamp),
            })
            .collect();
        Ok(Response::new(JoinResponse {
            node_id,
            cluster_id: cluster.cluster_id.clone(),
            cert_der: certificate.der,
            cert_serial: certificate.serial,
            ca_cert_der: ca_der.to_vec(),
            config: Some(ClusterConfig {
                cluster_id: cluster.cluster_id,
                name: cluster.name,
                vip_address: cluster.vip_address,
                vip_prefix_len: cluster.vip_prefix_len,
                voter_target: cluster.voter_target,
                promotion_wait_ms: cluster.promotion_wait_ms,
                lease_ms: cluster.lease_ms,
                election_timeout_ms: cluster.election_timeout_ms,
                drift_margin_ms: cluster.drift_margin_ms,
                underlay_mtu: cluster.underlay_mtu,
                updated_at: Some(timestamp(cluster.updated_at_ms)),
                nephos_vip: None,
            }),
            members,
        }))
    }
}

#[allow(clippy::result_large_err)]
fn clock_ms(clock: &impl Clock) -> Result<i64, Status> {
    clock
        .now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .ok_or_else(|| Status::internal("local clock is out of range"))
}

fn timestamp(ms: i64) -> Timestamp {
    Timestamp {
        seconds: ms.div_euclid(1_000),
        nanos: ms.rem_euclid(1_000) as i32 * 1_000_000,
    }
}

fn unauthenticated() -> Status {
    Status::unauthenticated("join token is unknown, used, expired, or foreign")
}

#[allow(clippy::result_large_err)]
fn validate_facts(facts: &NodeFacts) -> Result<(), Status> {
    if !facts.mtu_probe_ok {
        return Err(Status::failed_precondition("MTU probe failed"));
    }
    // Remote facts carry the confirmed selection, but cannot attest to mount or device topology.
    let mut devices = HashSet::new();
    let mut disks = HashSet::new();
    let mut partitioned_disks = HashSet::new();
    for (device, size) in std::iter::once((facts.disk_device.as_str(), facts.disk_bytes)).chain(
        facts
            .additional_disks
            .iter()
            .map(|disk| (disk.device.as_str(), disk.size_bytes)),
    ) {
        let (disk, partition) = kernel_disk(device).filter(|_| size > 0).ok_or_else(|| {
            Status::failed_precondition("join requires confirmed kernel disk devices")
        })?;
        if !devices.insert(device)
            || (partition && disks.contains(disk))
            || (!partition && partitioned_disks.contains(disk))
        {
            return Err(Status::failed_precondition("join disk devices overlap"));
        }
        if partition {
            partitioned_disks.insert(disk);
        } else {
            disks.insert(disk);
        }
    }
    Ok(())
}

// Accept direct kernel disk and partition names. Stacked devices and path aliases
// can hide overlaps and are outside the confirmed raw disk/partition selection.
fn kernel_disk(device: &str) -> Option<(&str, bool)> {
    let name = device.strip_prefix("/dev/")?;
    let is_number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let is_partition = |s: &str| is_number(s) && !s.starts_with('0');
    for prefix in ["sd", "vd", "xvd", "hd", "dasd"] {
        if let Some(suffix) = name.strip_prefix(prefix) {
            let disk_letters = suffix.bytes().take_while(u8::is_ascii_lowercase).count();
            let partition = &suffix[disk_letters..];
            if disk_letters > 0 && (partition.is_empty() || is_partition(partition)) {
                return Some((&name[..prefix.len() + disk_letters], !partition.is_empty()));
            }
        }
    }
    let (disk, partition) = match name.rsplit_once('p') {
        Some((disk, partition)) if is_partition(partition) => (disk, true),
        Some(_) => return None,
        None => (name, false),
    };
    if disk.strip_prefix("mmcblk").is_some_and(is_number)
        || disk
            .strip_prefix("nvme")
            .and_then(|suffix| suffix.split_once('n'))
            .is_some_and(|(controller, namespace)| is_number(controller) && is_partition(namespace))
    {
        return Some((disk, partition));
    }
    None
}
