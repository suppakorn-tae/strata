//! Serve enrollment and authenticated peer access on the first voter's VIP.

use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use strata_store::RaftStore;
use stratad::{
    Clock, SystemClock,
    wire::{join_service_server::JoinServiceServer, peer_service_server::PeerServiceServer},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpListener,
    process::Command,
};
use tokio_stream::{Stream, wrappers::TcpListenerStream};
use tonic::transport::{
    Certificate, Identity, Server, ServerTlsConfig,
    server::{Connected, Router},
};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    bootstrap_service::is_bootstrap_vip,
    cluster_pki::{ClusterPki, SigningCa},
    join_service::LocalJoinService,
    peer_tls::{BootstrapPeerService, PeerAuthenticator, attach_peer},
};

const RETRY_INTERVAL: Duration = Duration::from_secs(1);
type TransportError = Box<dyn std::error::Error + Send + Sync>;

pub(crate) struct BootstrapTransport {
    pub(crate) address: SocketAddr,
    raft_path: PathBuf,
    signer: Arc<SigningCa>,
    root: Certificate,
    cert_chain: String,
    private_key: Zeroizing<String>,
}

impl BootstrapTransport {
    pub(crate) async fn load(
        state_dir: &Path,
        pki: &ClusterPki,
        is_local: impl AsyncFn(Ipv4Addr) -> io::Result<bool>,
    ) -> Result<Option<Self>, TransportError> {
        let raft_path = state_dir.join("raft.db");
        if !tokio::fs::try_exists(&raft_path).await? {
            return Ok(None);
        }
        let mut store = RaftStore::open(&raft_path).await?;
        let Some(voter) = store.bootstrap_voter().await? else {
            return Ok(None);
        };
        if !is_bootstrap_vip(voter.vip_address) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid bootstrap VIP {}", voter.vip_address),
            )
            .into());
        }
        let Some(ca) = store.bootstrap_ca().await? else {
            return Ok(None);
        };
        if !is_local(voter.vip_address).await? {
            return Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                format!(
                    "bootstrap VIP {} is not assigned locally",
                    voter.vip_address
                ),
            )
            .into());
        }

        let address = SocketAddr::new(voter.vip_address.into(), voter.grpc_port);
        let root = Certificate::from_pem(&ca.cert_pem);
        let (signer, cert_chain, private_key) = pki.server_identity(&mut store, voter, ca).await?;
        Ok(Some(Self {
            address,
            raft_path,
            signer: Arc::new(signer),
            root,
            cert_chain,
            private_key,
        }))
    }

    pub(crate) fn routes<C: Clock + Send + Sync + 'static>(
        self,
        clock: impl Fn() -> C,
        new_node_id: fn() -> Uuid,
    ) -> Result<Router, TransportError> {
        self.routes_with(clock, new_node_id, |root, cert_chain, private_key| {
            // Enrollment starts without a client certificate. The same TLS endpoint
            // verifies any certificate offered, and peer RPCs require one.
            let tls = ServerTlsConfig::new()
                .identity(Identity::from_pem(cert_chain, private_key))
                .client_ca_root(root)
                .client_auth_optional(true)
                .timeout(Duration::from_secs(10));
            Ok(Server::builder().tls_config(tls)?)
        })
    }

    pub(crate) fn routes_with<C: Clock + Send + Sync + 'static>(
        self,
        clock: impl Fn() -> C,
        new_node_id: fn() -> Uuid,
        configure_server: impl FnOnce(Certificate, String, &str) -> Result<Server, TransportError>,
    ) -> Result<Router, TransportError> {
        let mut server = configure_server(self.root, self.cert_chain, &self.private_key)?;
        let peers = Arc::new(PeerAuthenticator::new(&self.signer)?);
        Ok(server
            .add_service(JoinServiceServer::with_interceptor(
                LocalJoinService {
                    raft_path: self.raft_path.clone(),
                    clock: clock(),
                    signer: self.signer,
                    peers: peers.clone(),
                    new_node_id,
                },
                attach_peer,
            ))
            .add_service(PeerServiceServer::with_interceptor(
                BootstrapPeerService {
                    raft_path: self.raft_path,
                    clock: clock(),
                    authenticator: peers,
                },
                attach_peer,
            )))
    }
}

async fn is_locally_assigned(address: Ipv4Addr) -> io::Result<bool> {
    // An exact interface address match also works on hosts with ip_nonlocal_bind.
    let output = Command::new("ip")
        .args(["-4", "-o", "address", "show", "to"])
        .arg(format!("{address}/32"))
        .output()
        .await
        .map_err(|error| {
            let message = if error.kind() == io::ErrorKind::NotFound {
                format!("cannot verify local assignment of {address}: `ip` from iproute2 is required on PATH")
            } else {
                format!("run `ip` to list local addresses: {error}")
            };
            io::Error::new(error.kind(), message)
        })?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "list local addresses: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(!output.stdout.is_empty())
}

async fn serve_until_fenced<IO>(
    server: Router,
    incoming: impl Stream<Item = io::Result<IO>>,
    raft_path: &Path,
) -> Result<(), TransportError>
where
    IO: AsyncRead + AsyncWrite + Connected + Unpin + Send + 'static,
{
    let mut store = RaftStore::open(raft_path).await?;
    let mut fence_result = Ok(());
    server
        .serve_with_incoming_shutdown(incoming, async {
            fence_result = async {
                while store.bootstrap_voter().await?.is_some() {
                    tokio::time::sleep(RETRY_INTERVAL).await;
                }
                Ok::<_, strata_store::StoreError>(())
            }
            .await;
        })
        .await?;
    fence_result?;
    Ok(())
}

pub(crate) async fn serve(state_dir: &Path, pki: ClusterPki) {
    let mut last_error = None;
    loop {
        let result = async {
            let Some(transport) =
                BootstrapTransport::load(state_dir, &pki, is_locally_assigned).await?
            else {
                return Ok(());
            };
            let listener = TcpListener::bind(transport.address)
                .await
                .map_err(|error| {
                    std::io::Error::new(
                        error.kind(),
                        format!("bind {}: {error}", transport.address),
                    )
                })?;
            let raft_path = transport.raft_path.clone();
            let server = transport.routes(|| SystemClock, Uuid::now_v7)?;
            serve_until_fenced(server, TcpListenerStream::new(listener), &raft_path).await
        }
        .await;
        let error = result.err().map(|error| error.to_string());
        if error != last_error
            && let Some(message) = &error
        {
            eprintln!("stratad: bootstrap VIP: {message}");
        }
        last_error = error;
        tokio::time::sleep(RETRY_INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strata_store::BootstrapCluster;
    use tokio::{
        io::DuplexStream,
        sync::{mpsc, oneshot},
    };
    use tokio_stream::{StreamExt, wrappers::ReceiverStream};
    use tonic::service::Routes;

    async fn seed_raft(raft_path: &Path, vip_address: &str) {
        RaftStore::initialize_cluster(
            raft_path,
            BootstrapCluster {
                cluster_id: "01890abc-def0-7000-8000-000000000001",
                cluster_name: "first-cluster",
                vip_address,
                vip_prefix_len: 24,
                node_id: "01890abc-def0-7000-8000-000000000002",
                node_name: "first-voter",
                node_address: "192.0.2.10",
                grpc_port: 7444,
                now_ms: 1_700_000_000_000,
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn listener_load_rejects_legacy_wildcard_and_loopback_vips() {
        for address in ["", "0.0.0.0", "::", "127.0.0.2", "::1"] {
            let dir = tempfile::tempdir().unwrap();
            let state_dir = dir.path();
            seed_raft(&state_dir.join("raft.db"), address).await;
            let pki = ClusterPki::for_local_node(&state_dir.join("pki"));
            let result = BootstrapTransport::load(state_dir, &pki, async |_| {
                panic!("invalid VIP reached the local address check")
            })
            .await;
            assert!(result.is_err(), "VIP {address:?}");
        }
    }

    #[tokio::test]
    async fn closing_bootstrap_fence_drops_listener() {
        let dir = tempfile::tempdir().unwrap();
        let raft_path = dir.path().join("raft.db");
        seed_raft(&raft_path, "192.0.2.20").await;
        let mut raft = RaftStore::open(&raft_path).await.unwrap();
        let (started, accepting) = oneshot::channel();
        let (sender, receiver) = mpsc::channel::<io::Result<DuplexStream>>(1);
        let incoming = tokio_stream::once(started)
            .filter_map(|started| {
                started.send(()).unwrap();
                None
            })
            .chain(ReceiverStream::new(receiver));
        let server = Server::builder().add_routes(Routes::default());
        let close_fence = async {
            accepting.await.unwrap();
            assert!(!sender.is_closed());
            assert!(raft.save_vote(1, None).await.unwrap());
        };
        let (served, ()) = tokio::join!(
            serve_until_fenced(server, incoming, &raft_path),
            close_fence
        );
        served.unwrap();
        assert!(sender.is_closed());
    }
}
