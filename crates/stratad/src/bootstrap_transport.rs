//! Serve enrollment and authenticated peer access on the first voter's VIP.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use strata_store::RaftStore;
use stratad::{
    Clock, SystemClock,
    wire::{join_service_server::JoinServiceServer, peer_service_server::PeerServiceServer},
};
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::{Certificate, Identity, Server, ServerTlsConfig, server::Router};
use uuid::Uuid;

use crate::{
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
    identity: Identity,
}

impl BootstrapTransport {
    pub(crate) async fn load(
        state_dir: &Path,
        pki: &ClusterPki,
    ) -> Result<Option<Self>, TransportError> {
        let raft_path = state_dir.join("raft.db");
        if !tokio::fs::try_exists(&raft_path).await? {
            return Ok(None);
        }
        let mut store = RaftStore::open(&raft_path).await?;
        let Some(voter) = store.bootstrap_voter().await? else {
            return Ok(None);
        };
        let Some(ca) = store.bootstrap_ca().await? else {
            return Ok(None);
        };

        let address = SocketAddr::new(voter.vip_address.into(), voter.grpc_port);
        let root = Certificate::from_pem(&ca.cert_pem);
        let (signer, identity) = pki.server_identity(&mut store, voter, ca).await?;
        Ok(Some(Self {
            address,
            raft_path,
            signer: Arc::new(signer),
            root,
            identity,
        }))
    }

    pub(crate) fn routes<C: Clock + Send + Sync + 'static>(
        self,
        clock: impl Fn() -> C,
        new_node_id: fn() -> Uuid,
    ) -> Result<Router, TransportError> {
        // Enrollment starts without a client certificate. The same TLS endpoint
        // verifies any certificate offered, and peer RPCs require one.
        let tls = ServerTlsConfig::new()
            .identity(self.identity)
            .client_ca_root(self.root)
            .client_auth_optional(true)
            .timeout(Duration::from_secs(10));
        let mut server = Server::builder().tls_config(tls)?;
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

pub(crate) async fn serve(state_dir: &Path, pki: ClusterPki) {
    let mut last_error = None;
    loop {
        let result = async {
            let Some(transport) = BootstrapTransport::load(state_dir, &pki).await? else {
                return Ok(());
            };
            // The address is the configured VIP, which must already be local.
            // Never fall back to an unrestricted bind while the VIP is absent.
            let listener = TcpListener::bind(transport.address)
                .await
                .map_err(|error| {
                    std::io::Error::new(
                        error.kind(),
                        format!("bind {}: {error}", transport.address),
                    )
                })?;
            let mut store = RaftStore::open(&transport.raft_path).await?;
            let still_bootstrap = async {
                while store.bootstrap_voter().await?.is_some() {
                    tokio::time::sleep(RETRY_INTERVAL).await;
                }
                Ok::<_, strata_store::StoreError>(())
            };
            let server = transport
                .routes(|| SystemClock, Uuid::now_v7)?
                .serve_with_incoming(TcpListenerStream::new(listener));
            tokio::select! {
                result = server => result?,
                result = still_bootstrap => result?,
            }
            Ok::<_, TransportError>(())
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
