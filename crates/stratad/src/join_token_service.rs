//! Issue expiring join tokens through the root-only local RPC.

use std::{
    collections::HashSet,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::SystemTime,
};

use prost_types::Timestamp;
use sha2::{Digest, Sha256};
use strata_store::{BootstrapJoinToken, JoinTokenBinding, JoinTokenIssue, RaftStore};
use stratad::{
    Clock, SystemClock,
    wire::{
        CreateJoinTokenRequest, CreateJoinTokenResponse, cluster_service_server::ClusterService,
    },
};
use tonic::{Request, Response, Status};
use uuid::Uuid;

const CA_PREFIX_BYTES: usize = 16;
#[cfg(test)]
const TOKEN_PAYLOAD_BYTES: usize = 4 + CA_PREFIX_BYTES + 16 + 32;
const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const MAX_TIMESTAMP_SECONDS: i64 = 253_402_300_799;

type TokenEntropy = (Uuid, [u8; 32]);

pub(crate) struct LocalJoinTokenService<C> {
    raft_path: PathBuf,
    clock: C,
    new_entropy: fn() -> Result<TokenEntropy, getrandom::Error>,
    ca_sha256: fn() -> Option<[u8; 32]>,
}

impl LocalJoinTokenService<SystemClock> {
    pub(crate) fn for_local_node(state_dir: &Path) -> Self {
        Self {
            raft_path: state_dir.join("raft.db"),
            clock: SystemClock,
            new_entropy: || {
                let mut secret = [0; 32];
                getrandom::fill(&mut secret)?;
                Ok((Uuid::now_v7(), secret))
            },
            // S03-04 supplies the actual fingerprint after the cluster CA exists.
            ca_sha256: || None,
        }
    }
}

#[tonic::async_trait]
impl<C: Clock + Send + Sync + 'static> ClusterService for LocalJoinTokenService<C> {
    async fn create_join_token(
        &self,
        request: Request<CreateJoinTokenRequest>,
    ) -> Result<Response<CreateJoinTokenResponse>, Status> {
        let request = request.into_inner();
        let created_at_ms = self
            .clock
            .now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
            .ok_or_else(|| Status::internal("local clock is out of range"))?;
        let expires_at_ms = validate(&request, created_at_ms)?;

        let ca_sha256 =
            (self.ca_sha256)().ok_or_else(|| Status::unavailable("cluster CA is unavailable"))?;
        let (uuid, secret) = (self.new_entropy)()
            .map_err(|_| Status::internal("could not generate join token entropy"))?;
        let id = uuid.to_string();
        let mut store = RaftStore::open(&self.raft_path).await.map_err(|error| {
            eprintln!("stratad: open join token store: {error}");
            Status::unavailable("local cluster store is unavailable")
        })?;
        let outcome = store
            .issue_bootstrap_join_token(
                BootstrapJoinToken {
                    id: &id,
                    created_at_ms,
                    expires_at_ms,
                    binding: JoinTokenBinding {
                        node_name: &request.node_name,
                        disk_device: &request.disk_device,
                        additional_disk_devices: &request.additional_disk_devices,
                    },
                },
                |vip_address| {
                    let token = encode_token(vip_address, &ca_sha256, uuid, &secret);
                    (token_hash(&token), token)
                },
            )
            .await
            .map_err(|error| {
                eprintln!("stratad: issue join token: {error}");
                Status::internal("join token issuance failed")
            })?;
        let (cluster_name, vip_address, token) = match outcome {
            JoinTokenIssue::Issued {
                cluster_name,
                vip_address,
                response,
            } => (cluster_name, vip_address, response),
            JoinTokenIssue::NotBootstrap => {
                return Err(Status::unavailable(
                    "local bootstrap issuance is unavailable",
                ));
            }
            JoinTokenIssue::NameTaken => {
                return Err(Status::failed_precondition("node name is already taken"));
            }
        };

        Ok(Response::new(CreateJoinTokenResponse {
            id,
            token,
            ca_sha256: lower_hex(&ca_sha256),
            expires_at: Some(Timestamp {
                seconds: expires_at_ms / 1_000,
                nanos: (expires_at_ms % 1_000) as i32 * 1_000_000,
            }),
            cluster_name,
            vip_address: vip_address.to_string(),
        }))
    }
}

#[allow(clippy::result_large_err)]
fn validate(request: &CreateJoinTokenRequest, created_at_ms: i64) -> Result<i64, Status> {
    if request.node_name.trim().is_empty()
        || request.node_name.contains('\0')
        || request.node_name.chars().count() > 63
    {
        return Err(Status::invalid_argument(
            "node name must contain 1 to 63 characters",
        ));
    }
    let mut seen = HashSet::new();
    let devices = Some(&request.disk_device)
        .filter(|device| !device.is_empty())
        .into_iter()
        .chain(&request.additional_disk_devices);
    for device in devices {
        if device.trim().is_empty() || device.contains('\0') || !seen.insert(device) {
            return Err(Status::invalid_argument(
                "bound devices must be nonempty and distinct",
            ));
        }
    }

    created_at_ms
        .checked_add(i64::from(request.ttl_s) * 1_000)
        .filter(|expires| *expires > created_at_ms && *expires / 1_000 <= MAX_TIMESTAMP_SECONDS)
        .ok_or_else(|| Status::invalid_argument("ttl_s must be positive and keep expiry in range"))
}

pub(crate) fn token_hash(token: &str) -> String {
    lower_hex(&Sha256::digest(token.as_bytes()))
}

fn lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(2 * bytes.len());
    for &byte in bytes {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 15)]));
    }
    hex
}

fn encode_token(vip: Ipv4Addr, ca_sha256: &[u8; 32], id: Uuid, secret: &[u8; 32]) -> String {
    // Binary payload in wire order: IPv4 (4), CA hash prefix (16), UUID (16), secret (32).
    let payload = vip
        .octets()
        .into_iter()
        .chain(ca_sha256[..CA_PREFIX_BYTES].iter().copied())
        .chain(id.into_bytes())
        .chain(secret.iter().copied());
    let mut digits = Vec::<u16>::new();
    let mut token = String::from("njt_");
    for byte in payload {
        if digits.is_empty() && byte == 0 {
            // Preserve a leading zero byte so the payload round trips.
            token.push('0');
            continue;
        }
        let mut carry = u16::from(byte);
        for digit in &mut digits {
            carry += *digit * 256;
            *digit = carry % 62;
            carry /= 62;
        }
        while carry > 0 {
            digits.push(carry % 62);
            carry /= 62;
        }
    }
    token.extend(
        digits
            .into_iter()
            .rev()
            .map(|digit| char::from(BASE62[usize::from(digit)])),
    );
    token
}

#[cfg(test)]
pub(crate) fn decode_token_binding(token: &str) -> Option<(Ipv4Addr, [u8; CA_PREFIX_BYTES])> {
    let digits = token.strip_prefix("njt_")?;
    if digits.len() > 92 {
        return None;
    }
    let mut payload = [0u8; TOKEN_PAYLOAD_BYTES];
    for digit in digits.bytes() {
        let mut carry = BASE62.iter().position(|&byte| byte == digit)? as u16;
        for byte in payload.iter_mut().rev() {
            carry += u16::from(*byte) * 62;
            *byte = carry as u8;
            carry >>= 8;
        }
        if carry != 0 {
            return None;
        }
    }
    // The issuer encodes each leading zero byte as one zero digit.
    if digits.bytes().take_while(|&byte| byte == b'0').count()
        != payload.iter().take_while(|&&byte| byte == 0).count()
    {
        return None;
    }
    let vip = Ipv4Addr::from(<[u8; 4]>::try_from(&payload[..4]).ok()?);
    let ca_prefix = payload[4..4 + CA_PREFIX_BYTES].try_into().ok()?;
    Some((vip, ca_prefix))
}

#[cfg(test)]
mod test_certificates;

#[cfg(test)]
mod tests {
    use super::{
        test_certificates::{CA, CERT},
        *,
    };
    use crate::bootstrap_service::LocalBootstrapService;
    use std::time::Duration;
    use strata_store::{ClusterStore, JoinTokenValidation};
    use stratad::{
        FakeClock,
        wire::{InitRequest, NodeFacts, bootstrap_service_server::BootstrapService},
    };
    use tonic::Code;

    const NOW: u64 = 1_800_000_000;

    #[tokio::test]
    async fn concurrent_redemptions_grant_one_membership() {
        use crate::join_service::{JoinCertificate, JoinCertificateProvider, LocalJoinService};
        use stratad::wire::{JoinRequest, join_service_server::JoinService};
        use tokio::sync::Barrier;

        let dir = tempfile::tempdir().unwrap();
        LocalBootstrapService::for_local_node(dir.path())
            .init(Request::new(InitRequest {
                cluster_name: "first-cluster".into(),
                vip_address: "192.0.2.20".into(),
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
            .unwrap();
        let clock = || FakeClock::new(SystemTime::UNIX_EPOCH + Duration::from_secs(NOW));
        let mut issuer = LocalJoinTokenService {
            raft_path: dir.path().join("raft.db"),
            clock: clock(),
            ca_sha256: || Some(Sha256::digest(CA).into()),
            new_entropy: || Ok((Uuid::from_u128(1), [1; 32])),
        };
        let token = issuer
            .create_join_token(Request::new(CreateJoinTokenRequest {
                node_name: "joining-node".into(),
                ttl_s: 30,
                disk_device: "/dev/sdb".into(),
                additional_disk_devices: vec!["/dev/sdc".into(), "/dev/sdd".into()],
            }))
            .await
            .unwrap()
            .into_inner();
        let request = JoinRequest {
            token: token.token,
            csr_der: vec![1, 2, 3],
            facts: Some(NodeFacts {
                name: "joining-node".into(),
                address: "192.0.2.11".into(),
                grpc_port: 7444,
                cpu_threads: 4,
                ram_mib: 4096,
                disk_device: "/dev/sdb".into(),
                disk_bytes: 4096,
                additional_disks: ["/dev/sdc", "/dev/sdd"]
                    .into_iter()
                    .map(|device| stratad::wire::AdditionalDisk {
                        device: device.into(),
                        size_bytes: 4096,
                    })
                    .collect(),
                mtu_probe_ok: true,
                ..Default::default()
            }),
        };
        let mut service = LocalJoinService {
            raft_path: issuer.raft_path.clone(),
            clock: clock(),
            certificates: Some(JoinCertificateProvider {
                ca_der: CA.to_vec(),
                // Fail after staging both writes. The same token and name must remain usable.
                issue: |_, _| None,
            }),
        };
        assert_eq!(
            service
                .join(Request::new(request.clone()))
                .await
                .unwrap_err()
                .code(),
            Code::Unavailable
        );
        service.certificates.as_mut().unwrap().issue = |_, csr| {
            assert_eq!(csr, [1, 2, 3]);
            Some(JoinCertificate {
                der: CERT.to_vec(),
                serial: "02".into(),
            })
        };

        let mut raft = RaftStore::open(&issuer.raft_path).await.unwrap();
        let id = Uuid::from_u128(2);
        let foreign = encode_token(
            "192.0.2.21".parse().unwrap(),
            &Sha256::digest(CA).into(),
            id,
            &[2; 32],
        );
        let outcome = raft
            .issue_bootstrap_join_token(
                BootstrapJoinToken {
                    id: &id.to_string(),
                    created_at_ms: NOW as i64 * 1_000,
                    expires_at_ms: (NOW as i64 + 30) * 1_000,
                    binding: JoinTokenBinding {
                        node_name: "joining-node",
                        disk_device: "",
                        additional_disk_devices: &[],
                    },
                },
                |_| (token_hash(&foreign), ()),
            )
            .await
            .unwrap();
        assert!(matches!(outcome, JoinTokenIssue::Issued { .. }));
        for token in [
            foreign,
            encode_token(
                "192.0.2.20".parse().unwrap(),
                &Sha256::digest(CA).into(),
                id,
                &[3; 32],
            ),
        ] {
            let mut invalid = request.clone();
            invalid.token = token;
            assert_eq!(
                service
                    .join(Request::new(invalid))
                    .await
                    .unwrap_err()
                    .code(),
                Code::Unauthenticated
            );
        }

        service.clock.advance(Duration::from_secs(30));
        assert_eq!(
            service
                .join(Request::new(request.clone()))
                .await
                .unwrap_err()
                .code(),
            Code::Unauthenticated
        );
        service.clock = clock();
        for change in [
            (|facts: &mut NodeFacts| facts.mtu_probe_ok = false) as fn(&mut NodeFacts),
            |facts| facts.additional_disks.swap(0, 1),
            |facts| facts.name = "first-voter".into(),
            |facts| facts.disk_device = "/dev/disk/by-id/alias".into(),
        ] {
            let mut invalid = request.clone();
            change(invalid.facts.as_mut().unwrap());
            assert_eq!(
                service
                    .join(Request::new(invalid))
                    .await
                    .unwrap_err()
                    .code(),
                Code::FailedPrecondition
            );
        }

        let barrier = Barrier::new(2);
        let redeem = |request| async {
            barrier.wait().await;
            service.join(Request::new(request)).await
        };
        let (first, second) = tokio::join!(redeem(request.clone()), redeem(request.clone()));
        let (winner, loser) = match (first, second) {
            (Ok(winner), Err(loser)) | (Err(loser), Ok(winner)) => (winner.into_inner(), loser),
            outcomes => panic!("expected one successful redemption: {outcomes:?}"),
        };
        assert_eq!(loser.code(), Code::Unauthenticated);
        assert_eq!(winner.cert_der, CERT);
        assert_eq!(winner.cert_serial, "02");
        assert_eq!(winner.ca_cert_der, CA);
        let config = winner.config.unwrap();
        assert_eq!(config.cluster_id, winner.cluster_id);
        assert_eq!(config.vip_address, "192.0.2.20");
        assert_eq!(winner.members.len(), 2);
        assert!(
            winner
                .members
                .iter()
                .any(|member| member.node_id == winner.node_id
                    && member.role == stratad::wire::member::Role::Compute as i32)
        );

        // A fresh token can still be issued after compute admission, but Raft
        // activity disables the bootstrap write path.
        issuer.new_entropy = || Ok((Uuid::from_u128(4), [4; 32]));
        let token = issuer
            .create_join_token(Request::new(CreateJoinTokenRequest {
                node_name: "next-node".into(),
                ttl_s: 30,
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_inner()
            .token;
        let mut request = request;
        request.token = token;
        let facts = request.facts.as_mut().unwrap();
        facts.name = "next-node".into();
        facts.address = "192.0.2.12".into();
        facts.additional_disks[0].device = "/dev/sdb1".into();
        assert_eq!(
            service
                .join(Request::new(request.clone()))
                .await
                .unwrap_err()
                .code(),
            Code::FailedPrecondition
        );
        request.facts.as_mut().unwrap().additional_disks[0].device = "/dev/sdc".into();
        assert!(raft.save_vote(1, None).await.unwrap());
        assert_eq!(
            service
                .join(Request::new(request))
                .await
                .unwrap_err()
                .code(),
            Code::Unavailable
        );
    }

    #[tokio::test]
    async fn issues_expiring_interactive_and_ordered_bound_tokens() {
        let dir = tempfile::tempdir().unwrap();
        LocalBootstrapService::for_local_node(dir.path())
            .init(Request::new(InitRequest {
                cluster_name: "first-cluster".into(),
                vip_address: "192.0.2.20".into(),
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
            .unwrap();

        let mut service = LocalJoinTokenService {
            raft_path: dir.path().join("raft.db"),
            clock: FakeClock::new(SystemTime::UNIX_EPOCH + Duration::from_secs(NOW)),
            ca_sha256: || Some([0xab; 32]),
            new_entropy: || {
                Ok((
                    "01890abc-def0-7000-8000-000000000001".parse().unwrap(),
                    [1; 32],
                ))
            },
        };
        let request = CreateJoinTokenRequest {
            node_name: "joining-node".into(),
            ttl_s: 30,
            ..Default::default()
        };
        let interactive = service
            .create_join_token(Request::new(request.clone()))
            .await
            .expect("issue an interactive token for the initialized cluster")
            .into_inner();
        assert_eq!(
            interactive.token,
            "njt_3MzQB4RJgf4bMqxlBv76jmxQr9K7sUDLG0sm2X2HuF2p6rRbdN3VhRdq76DlqZ4v51qa0bhePeRBuuzhWOqGPzK1SQTZ"
        );

        let devices = vec!["/dev/sdz".to_owned(), "/dev/sda".to_owned()];
        service.new_entropy = || {
            Ok((
                "01890abc-def0-7000-8000-000000000002".parse().unwrap(),
                [2; 32],
            ))
        };
        let bound = service
            .create_join_token(Request::new(CreateJoinTokenRequest {
                disk_device: "/dev/sdy".into(),
                additional_disk_devices: devices.clone(),
                ..request.clone()
            }))
            .await
            .unwrap()
            .into_inner();
        for response in [&interactive, &bound] {
            assert_eq!(response.cluster_name, "first-cluster");
            assert_eq!(response.vip_address, "192.0.2.20");
            assert_eq!(response.ca_sha256, "ab".repeat(32));
            assert_eq!(
                response.expires_at,
                Some(Timestamp {
                    seconds: NOW as i64 + 30,
                    nanos: 0
                })
            );
            assert_eq!(response.id.len(), 36);
        }
        assert_ne!(interactive.token, bound.token);

        for (invalid, code) in [
            (
                CreateJoinTokenRequest {
                    ttl_s: 0,
                    ..request.clone()
                },
                Code::InvalidArgument,
            ),
            (
                CreateJoinTokenRequest {
                    additional_disk_devices: vec![String::new()],
                    ..request.clone()
                },
                Code::InvalidArgument,
            ),
            (
                CreateJoinTokenRequest {
                    node_name: "first-voter".into(),
                    ..request.clone()
                },
                Code::FailedPrecondition,
            ),
        ] {
            let error = service
                .create_join_token(Request::new(invalid))
                .await
                .unwrap_err();
            assert_eq!(error.code(), code);
        }

        let reversed = [devices[1].clone(), devices[0].clone()];
        let interactive_hash = token_hash(&interactive.token);
        let bound_hash = token_hash(&bound.token);
        let expires_at_ms = (NOW as i64 + 30) * 1_000;
        let mut store = ClusterStore::open(&service.raft_path).await.unwrap();
        use JoinTokenValidation::*;

        let mut check = async |hash: &str,
                               now_ms,
                               node_name: &str,
                               disk_device: &str,
                               additional_disk_devices: &[String]| {
            let binding = JoinTokenBinding {
                node_name,
                disk_device,
                additional_disk_devices,
            };
            store
                .validate_join_token(hash, now_ms, binding)
                .await
                .unwrap()
        };
        let active_at_ms = expires_at_ms - 1;
        let name = request.node_name.as_str();
        let primary = "/dev/sdy";
        assert_eq!(
            check(&interactive_hash, active_at_ms, name, "", &[]).await,
            ConfirmLocally
        );
        for (node_name, disk_device, extra, expected) in [
            (name, primary, devices.as_slice(), Bound),
            (name, primary, &reversed, BindingMismatch),
            (name, "/dev/sdx", &devices, BindingMismatch),
            ("another-node", primary, &devices, BindingMismatch),
            ("first-voter", primary, &devices, NameTaken),
        ] {
            assert_eq!(
                check(&bound_hash, active_at_ms, node_name, disk_device, extra).await,
                expected
            );
        }
        for (hash, now_ms) in [(&bound_hash, expires_at_ms), (&bound.token, active_at_ms)] {
            assert_eq!(
                check(hash, now_ms, name, primary, &devices).await,
                Unauthenticated
            );
        }

        let mut raft = RaftStore::open(&service.raft_path).await.unwrap();
        assert!(raft.save_vote(1, None).await.unwrap());
        let error = service
            .create_join_token(Request::new(request))
            .await
            .unwrap_err();
        assert_eq!(error.code(), Code::Unavailable);
        assert_eq!(error.message(), "local bootstrap issuance is unavailable");
    }
}
