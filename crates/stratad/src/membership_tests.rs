//! Exercise local bootstrap RPC routing and VIP TLS over in-memory connections.

use std::{
    io,
    os::unix::fs::MetadataExt,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::{Duration, SystemTime},
};

use hyper_util::rt::TokioIo;
use prost::Message;
use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer};
use rustls::{
    CertificateError, ClientConfig, ConfigBuilder, RootCertStore, ServerConfig, WantsVerifier,
    crypto::CryptoProvider,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, UnixTime, pem::PemObject},
    server::WebPkiClientVerifier,
    time_provider::TimeProvider,
};
use sha2::{Digest, Sha256};
use strata_store::RaftStore;
use stratad::{
    FakeClock,
    join_transport::{decode_token_binding, encode_token},
    wire::{
        CheckPeerAccessRequest, CheckPeerAccessResponse, ClusterStatus, CreateJoinTokenRequest,
        CreateJoinTokenResponse, InitRequest, JoinRequest, JoinResponse, NodeFacts,
        bootstrap_service_server::BootstrapService, cluster_service_server::ClusterService,
    },
};
use time::macros::datetime;
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf};
use tokio_rustls::{TlsAcceptor, TlsConnector, client, server};
use tokio_stream::StreamExt;
use tonic::{
    Code, Request, Status,
    client::Grpc,
    service::Routes,
    transport::{
        Certificate, Channel, Endpoint, Server,
        server::{Connected, Router, TcpConnectInfo},
    },
};
use tower::service_fn;
use uuid::Uuid;

use crate::{
    bootstrap_service::LocalBootstrapService,
    bootstrap_transport::BootstrapTransport,
    cluster_pki::{
        ClusterPki, ca_der,
        fixtures::{csr, fixed_key},
    },
    join_service::clock_ms,
    join_token_service::{LocalJoinTokenService, lower_hex},
    local_status::membership_routes,
};

#[path = "pinned_ca.rs"]
mod pinned_ca;

use pinned_ca::PinnedCa;

const VIP: &str = "192.0.2.20";
const PORT: u16 = 7444;
const TOKEN_ID: Uuid = Uuid::from_u128(103);
const TOKEN_SECRET: [u8; 32] = [17; 32];
const JOIN_RPC: &str = "/strata.v1.JoinService/Join";
const PEER_RPC: &str = "/strata.v1.PeerService/CheckPeerAccess";

fn init_request() -> InitRequest {
    InitRequest {
        cluster_name: "local-cluster".into(),
        vip_address: VIP.into(),
        vip_prefix_len: 24,
        facts: Some(NodeFacts {
            name: "first-voter".into(),
            address: "192.0.2.10".into(),
            grpc_port: PORT.into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn production_token_entropy_smoke() {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path();
    LocalBootstrapService::for_local_node(state_dir)
        .init(Request::new(init_request()))
        .await
        .unwrap();
    let issuer = LocalJoinTokenService::for_local_node(
        state_dir,
        ClusterPki::for_local_node(&state_dir.join("pki")),
    );
    let request = Request::new(CreateJoinTokenRequest {
        node_name: "joining-node".into(),
        ttl_s: 30,
        ..Default::default()
    });
    let response = issuer
        .create_join_token(request)
        .await
        .unwrap()
        .into_inner();
    assert_eq!(response.id.parse::<Uuid>().unwrap().get_version_num(), 7);
    assert!(response.token.starts_with("njt_"));
}

#[tokio::test]
async fn routed_token_rpc_pins_initialized_cluster_ca() {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path();
    let pki_dir = state_dir.join("pki");
    let pki = ClusterPki::for_local_node(&pki_dir);
    let now = SystemTime::UNIX_EPOCH
        + Duration::from_secs(datetime!(2022-01-01 0:00 UTC).unix_timestamp() as u64);
    let clock = || FakeClock::new(now);
    // Exercise the local RPC routes in memory with a stub root credential check.
    let local = membership_routes(
        Routes::default(),
        LocalBootstrapService::for_test(state_dir, clock()),
        LocalJoinTokenService::for_test(state_dir, pki.clone(), clock(), || {
            Ok((TOKEN_ID, TOKEN_SECRET))
        }),
        |request, _| Ok(request),
    );
    let (admin_client, admin_server) = tokio::io::duplex(16_384);
    let admin = connect(
        Server::builder().add_routes(local),
        admin_client,
        admin_server,
    )
    .await
    .unwrap();

    let init: ClusterStatus = rpc(
        admin.clone(),
        "/strata.v1.BootstrapService/Init",
        init_request(),
    )
    .await
    .unwrap();
    assert_eq!(init.voters, 1);

    let token: CreateJoinTokenResponse = rpc(
        admin.clone(),
        "/strata.v1.ClusterService/CreateJoinToken",
        CreateJoinTokenRequest {
            node_name: "joining-node".into(),
            ttl_s: 30,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let mut store = RaftStore::open(&state_dir.join("raft.db")).await.unwrap();
    let ca = store.bootstrap_ca().await.unwrap().unwrap();
    let der = ca_der(&ca).unwrap();
    let (_, root) = x509_parser::parse_x509_certificate(&der).unwrap();
    assert!(root.is_ca());
    root.verify_signature(None).unwrap();
    assert_eq!(ca.id, init.cluster_id);
    assert_eq!(ca.key_version, 1);
    assert_eq!(ca.nonce.len(), 12);
    assert!(ca.sealed_key.len() > 16);
    assert_eq!(
        ca.not_before_ms,
        root.validity().not_before.timestamp() * 1_000
    );
    assert_eq!(
        ca.not_after_ms,
        root.validity().not_after.timestamp() * 1_000
    );
    assert_eq!(
        root.validity().not_after.to_datetime().year(),
        root.validity().not_before.to_datetime().year() + 10,
    );
    assert_eq!(token.ca_sha256, lower_hex(&Sha256::digest(&der)));
    assert_eq!(
        token.token,
        encode_token(
            VIP.parse().unwrap(),
            &Sha256::digest(&der).into(),
            TOKEN_ID,
            &TOKEN_SECRET
        )
    );

    for file in ["bootstrap-ca.seal", "bootstrap-voter.key"] {
        assert_eq!(
            std::fs::metadata(pki_dir.join(file)).unwrap().mode() & 0o777,
            0o600
        );
    }
    let nonlocal = BootstrapTransport::load(state_dir, &pki, async |_| Ok(false))
        .await
        .err()
        .expect("refuse an unassigned VIP");
    assert_eq!(
        nonlocal.downcast_ref::<io::Error>().unwrap().kind(),
        io::ErrorKind::AddrNotAvailable
    );
    let server = async || {
        let transport = BootstrapTransport::load(state_dir, &pki, async |address| {
            Ok(address.to_string() == VIP)
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(transport.address, format!("{VIP}:{PORT}").parse().unwrap());
        let mut tls = None;
        let routes = transport
            .routes_with(
                clock,
                || Uuid::from_u128(110),
                |ca, chain, key| {
                    tls = Some(server_tls(ca, &chain, key));
                    Ok(Server::builder())
                },
            )
            .unwrap();
        (routes, tls.unwrap())
    };

    let key = fixed_key(61).unwrap();
    let join = JoinRequest {
        token: token.token.clone(),
        csr_der: csr(&key),
        facts: Some(NodeFacts {
            name: "joining-node".into(),
            address: "192.0.2.11".into(),
            grpc_port: PORT.into(),
            disk_device: "/dev/sdb".into(),
            disk_bytes: 4096,
            mtu_probe_ok: true,
            ..Default::default()
        }),
    };
    let admin_join = rpc::<_, JoinResponse>(admin, JOIN_RPC, join.clone())
        .await
        .unwrap_err();
    assert_eq!(admin_join.code(), Code::Unimplemented);

    let wrong_pin = encode_token(
        VIP.parse().unwrap(),
        &[31; 32],
        Uuid::from_u128(99),
        &[1; 32],
    );
    let (_, acceptor) = server().await;
    let (client, _) = handshake(acceptor, pinned_client_tls(&wrong_pin)).await;
    assert_unknown_issuer(client.unwrap_err());

    let (_, acceptor) = server().await;
    let (_, rejected) = handshake(
        acceptor,
        cluster_client_tls(&ca.cert_pem, foreign_identity()),
    )
    .await;
    assert_unknown_issuer(rejected.unwrap_err());

    let bootstrap = connect_tls(server().await, pinned_client_tls(&token.token)).await;
    assert_eq!(
        rpc::<_, CheckPeerAccessResponse>(
            bootstrap.clone(),
            PEER_RPC,
            CheckPeerAccessRequest::default()
        )
        .await
        .unwrap_err()
        .code(),
        Code::Unauthenticated
    );
    let bad_csr = JoinRequest {
        csr_der: vec![0],
        ..join.clone()
    };
    let error = rpc::<_, JoinResponse>(bootstrap.clone(), JOIN_RPC, bad_csr)
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
    assert_eq!(error.message(), "CSR is invalid or has no valid signature");
    // A signing failure must roll back both the membership and token writes.
    let joined: JoinResponse = rpc(bootstrap.clone(), JOIN_RPC, join.clone())
        .await
        .unwrap();
    assert_eq!(
        rpc::<_, JoinResponse>(bootstrap, JOIN_RPC, join)
            .await
            .unwrap_err()
            .code(),
        Code::Unauthenticated
    );
    assert_eq!(joined.members.len(), 2);
    assert_eq!(joined.ca_cert_der, der.as_ref());

    let identity = (
        vec![CertificateDer::from(joined.cert_der)],
        private_key(&key),
    );
    let peer = connect_tls(server().await, cluster_client_tls(&ca.cert_pem, identity)).await;
    let check = CheckPeerAccessRequest {
        peer_node_id: joined.node_id,
        peer_cert_serial: joined.cert_serial.clone(),
    };
    let granted: CheckPeerAccessResponse =
        rpc(peer.clone(), PEER_RPC, check.clone()).await.unwrap();
    assert_eq!(granted.checked_at.unwrap().term, 0);
    assert!(
        store
            .revoke_certificate_for_test(&joined.cert_serial, clock_ms(&clock()).unwrap())
            .await
            .unwrap()
    );
    assert_eq!(
        rpc::<_, CheckPeerAccessResponse>(peer, PEER_RPC, check)
            .await
            .unwrap_err()
            .code(),
        Code::Unauthenticated
    );
}

type ClientIdentity = (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>);

fn foreign_identity() -> ClientIdentity {
    let ca_key = fixed_key(42).unwrap();
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    let root = params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(params, ca_key);
    let key = fixed_key(43).unwrap();
    let mut params = CertificateParams::default();
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let leaf = params.signed_by(&key, &issuer).unwrap();
    (
        vec![leaf.der().clone(), root.der().clone()],
        private_key(&key),
    )
}

fn private_key(key: &rcgen::KeyPair) -> PrivateKeyDer<'static> {
    PrivatePkcs8KeyDer::from(key.serialize_der()).into()
}

#[derive(Debug)]
struct FixedTlsClock;

impl TimeProvider for FixedTlsClock {
    fn current_time(&self) -> Option<UnixTime> {
        // Inside the normal two-month leaf window that starts on January 1.
        Some(UnixTime::since_unix_epoch(Duration::from_secs(
            datetime!(2022-01-02 0:00 UTC).unix_timestamp() as u64,
        )))
    }
}

fn crypto_provider() -> Arc<CryptoProvider> {
    #[allow(deprecated)]
    Arc::new(rustls::crypto::ring::default_provider())
}

fn roots(pem: impl AsRef<[u8]>) -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(pem.as_ref()).unwrap())
        .unwrap();
    roots
}

fn server_tls(ca: Certificate, chain: &str, key: &str) -> TlsAcceptor {
    let provider = crypto_provider();
    let verifier = WebPkiClientVerifier::builder_with_provider(roots(ca).into(), provider.clone())
        .allow_unauthenticated()
        .build()
        .unwrap();
    let mut config = ServerConfig::builder_with_details(provider, Arc::new(FixedTlsClock))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            CertificateDer::pem_slice_iter(chain.as_bytes())
                .collect::<Result<_, _>>()
                .unwrap(),
            PrivateKeyDer::from_pem_slice(key.as_bytes()).unwrap(),
        )
        .unwrap();
    config.alpn_protocols.push(b"h2".to_vec());
    TlsAcceptor::from(Arc::new(config))
}

fn pinned_client_tls(token: &str) -> TlsConnector {
    let (vip, pin) = decode_token_binding(token).unwrap();
    assert_eq!(vip.to_string(), VIP);
    client_tls(
        client_config()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedCa::new(pin)))
            .with_no_client_auth(),
    )
}

fn cluster_client_tls(ca: &str, (certs, key): ClientIdentity) -> TlsConnector {
    client_tls(
        client_config()
            .with_root_certificates(roots(ca))
            .with_client_auth_cert(certs, key)
            .unwrap(),
    )
}

fn client_config() -> ConfigBuilder<ClientConfig, WantsVerifier> {
    ClientConfig::builder_with_details(crypto_provider(), Arc::new(FixedTlsClock))
        .with_safe_default_protocol_versions()
        .unwrap()
}

fn client_tls(mut config: ClientConfig) -> TlsConnector {
    config.alpn_protocols.push(b"h2".to_vec());
    TlsConnector::from(Arc::new(config))
}

async fn handshake(
    acceptor: TlsAcceptor,
    connector: TlsConnector,
) -> (
    io::Result<client::TlsStream<DuplexStream>>,
    io::Result<server::TlsStream<MemoryTcp>>,
) {
    let (client, server) = tokio::io::duplex(16_384);
    let name = VIP.try_into().unwrap();
    tokio::join!(
        connector.connect(name, client),
        acceptor.accept(MemoryTcp(server))
    )
}

fn assert_unknown_issuer(error: io::Error) {
    assert!(
        matches!(
            error
                .get_ref()
                .and_then(|source| source.downcast_ref::<rustls::Error>()),
            Some(rustls::Error::InvalidCertificate(
                CertificateError::UnknownIssuer
            ))
        ),
        "expected TLS to reject the certificate issuer, got {error:?}"
    );
}

async fn connect_tls(
    (routes, acceptor): (Router, TlsAcceptor),
    connector: TlsConnector,
) -> Channel {
    let (client, server) = handshake(acceptor, connector).await;
    let client = client.unwrap();
    assert_eq!(client.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
    // Tonic carries HTTP/2 over the already negotiated TLS streams.
    connect(routes, client, server.unwrap()).await.unwrap()
}

async fn rpc<I, O>(channel: Channel, method: &'static str, request: I) -> Result<O, Status>
where
    I: Message + Send + Sync + 'static,
    O: Message + Default + Send + Sync + 'static,
{
    let mut client = Grpc::new(channel);
    client
        .ready()
        .await
        .map_err(|error| Status::unavailable(error.to_string()))?;
    client
        .unary(
            Request::new(request),
            method.parse().unwrap(),
            tonic_prost::ProstCodec::<I, O>::default(),
        )
        .await
        .map(tonic::Response::into_inner)
}

async fn connect(
    router: Router,
    client: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    server: impl AsyncRead + AsyncWrite + Connected + Unpin + Send + 'static,
) -> Result<Channel, tonic::transport::Error> {
    let incoming = tokio_stream::once(Ok::<_, io::Error>(server)).chain(tokio_stream::pending());
    tokio::spawn(router.serve_with_incoming(incoming));
    let mut client = Some(client);
    Endpoint::from_static("http://localhost")
        .connect_with_connector(service_fn(move |_| {
            let stream = client.take().map(TokioIo::new);
            async { stream.ok_or_else(|| io::Error::other("test stream already used")) }
        }))
        .await
}

// Tonic exposes the negotiated TLS peer certificates for TcpConnectInfo.
#[derive(Debug)]
struct MemoryTcp(DuplexStream);

impl Connected for MemoryTcp {
    type ConnectInfo = TcpConnectInfo;

    fn connect_info(&self) -> Self::ConnectInfo {
        TcpConnectInfo {
            local_addr: None,
            remote_addr: None,
        }
    }
}

impl AsyncRead for MemoryTcp {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for MemoryTcp {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}
