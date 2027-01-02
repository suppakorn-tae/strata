//! Check TLS client credentials against the bootstrap cluster and active membership.

use std::{path::PathBuf, sync::Arc, time::Duration};

use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, UnixTime},
    server::{WebPkiClientVerifier, danger::ClientCertVerifier},
};
use strata_store::{BootstrapPeerAccess, PeerCredential, RaftStore};
use stratad::{
    Clock,
    wire::{
        CheckPeerAccessRequest, CheckPeerAccessResponse, LogId, peer_service_server::PeerService,
    },
};
use tonic::{Request, Response, Status};
use uuid::Uuid;
use x509_parser::parse_x509_certificate;

use crate::{
    cluster_pki::{SigningCa, serial_hex},
    join_service::clock_ms,
};

#[derive(Clone)]
pub(crate) struct PeerCertificate(pub(crate) CertificateDer<'static>);

/// Only certificates whose holder proved possession of the private key in TLS are attached.
#[allow(clippy::result_large_err)]
pub(crate) fn attach_peer(mut request: Request<()>) -> Result<Request<()>, Status> {
    if let Some(leaf) = request
        .peer_certs()
        .as_deref()
        .and_then(|chain| chain.first())
    {
        request
            .extensions_mut()
            .insert(PeerCertificate(leaf.clone()));
    }
    Ok(request)
}

pub(crate) struct PeerAuthenticator {
    ca_id: String,
    verifier: Arc<dyn ClientCertVerifier>,
}

pub(crate) struct AuthenticatedPeer<'a> {
    ca_id: &'a str,
    node_id: String,
    serial: String,
}

impl AuthenticatedPeer<'_> {
    pub(crate) fn credential(&self) -> PeerCredential<'_> {
        PeerCredential {
            ca_id: self.ca_id,
            node_id: &self.node_id,
            serial: &self.serial,
        }
    }
}

impl PeerAuthenticator {
    pub(crate) fn new(ca: &SigningCa) -> Result<Self, rustls::Error> {
        let mut roots = RootCertStore::empty();
        roots.add(ca.der.clone())?;
        let verifier = WebPkiClientVerifier::builder(Arc::new(roots))
            .build()
            .map_err(|error| rustls::Error::General(error.to_string()))?;
        Ok(Self {
            ca_id: ca.id.clone(),
            verifier,
        })
    }

    #[allow(clippy::result_large_err)]
    pub(crate) fn verify(
        &self,
        certificate: &PeerCertificate,
        now_ms: i64,
    ) -> Result<AuthenticatedPeer<'_>, Status> {
        let now = u64::try_from(now_ms.div_euclid(1_000)).map_err(|_| unauthenticated())?;
        self.verifier
            .verify_client_cert(
                &certificate.0,
                &[],
                UnixTime::since_unix_epoch(Duration::from_secs(now)),
            )
            .map_err(|_| unauthenticated())?;
        let (rest, leaf) = parse_x509_certificate(&certificate.0).map_err(|_| unauthenticated())?;
        let mut names = leaf.subject().iter_common_name();
        let node_id = names
            .next()
            .and_then(|name| name.as_str().ok())
            .ok_or_else(unauthenticated)?;
        if !rest.is_empty() || names.next().is_some() || node_id.parse::<Uuid>().is_err() {
            return Err(unauthenticated());
        }
        Ok(AuthenticatedPeer {
            ca_id: &self.ca_id,
            node_id: node_id.to_owned(),
            serial: serial_hex(leaf.raw_serial()),
        })
    }
}

pub(crate) struct BootstrapPeerService<C> {
    pub(crate) raft_path: PathBuf,
    pub(crate) clock: C,
    pub(crate) authenticator: Arc<PeerAuthenticator>,
}

#[tonic::async_trait]
impl<C: Clock + Send + Sync + 'static> PeerService for BootstrapPeerService<C> {
    async fn check_peer_access(
        &self,
        request: Request<CheckPeerAccessRequest>,
    ) -> Result<Response<CheckPeerAccessResponse>, Status> {
        let now_ms = clock_ms(&self.clock)?;
        let certificate = request
            .extensions()
            .get::<PeerCertificate>()
            .ok_or_else(unauthenticated)?;
        let caller = self.authenticator.verify(certificate, now_ms)?;
        let target = request.get_ref();
        let result = async {
            RaftStore::open(&self.raft_path)
                .await?
                .check_bootstrap_peer_access(
                    caller.credential(),
                    PeerCredential {
                        ca_id: &self.authenticator.ca_id,
                        node_id: &target.peer_node_id,
                        serial: &target.peer_cert_serial,
                    },
                    now_ms,
                )
                .await
        }
        .await
        .map_err(|error| {
            eprintln!("stratad: check bootstrap peer access: {error}");
            Status::unavailable("local cluster store is unavailable")
        })?;
        match result {
            BootstrapPeerAccess::Granted { voter_id } => {
                Ok(Response::new(CheckPeerAccessResponse {
                    checked_at: Some(LogId {
                        leader_node_id: voter_id,
                        term: 0,
                        index: 0,
                    }),
                }))
            }
            BootstrapPeerAccess::Unauthenticated => Err(unauthenticated()),
            BootstrapPeerAccess::Unavailable => {
                Err(Status::unavailable("bootstrap quorum is unavailable"))
            }
        }
    }
}

fn unauthenticated() -> Status {
    Status::unauthenticated("peer certificate is missing, foreign, expired, or revoked")
}
