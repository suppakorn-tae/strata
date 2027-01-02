//! Verify the bootstrap token's CA pin, certificate chain and VIP.

use std::sync::Arc;

use rustls::{
    CertificateError, DigitallySignedStruct, Error, RootCertStore, SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use sha2::{Digest, Sha256};

pub(super) const CA_PREFIX_BYTES: usize = 16;

#[derive(Debug)]
pub(super) struct PinnedCa {
    ca_prefix: [u8; CA_PREFIX_BYTES],
    algorithms: WebPkiSupportedAlgorithms,
}

impl PinnedCa {
    pub(super) fn new(ca_prefix: [u8; CA_PREFIX_BYTES]) -> Self {
        // This workspace selects the same ring provider for tonic and rustls.
        #[allow(deprecated)]
        let algorithms = rustls::crypto::ring::default_provider().signature_verification_algorithms;
        Self {
            ca_prefix,
            algorithms,
        }
    }
}

impl ServerCertVerifier for PinnedCa {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let (root, intermediates) = intermediates
            .split_last()
            .ok_or(Error::InvalidCertificate(CertificateError::UnknownIssuer))?;
        if !Sha256::digest(root).starts_with(&self.ca_prefix) {
            return Err(Error::InvalidCertificate(CertificateError::UnknownIssuer));
        }

        // WebPKI treats the pinned root as a trust anchor. Check its time window
        // explicitly, then let WebPKI verify the leaf, chain and IP SAN.
        let (_, certificate) = x509_parser::parse_x509_certificate(root)
            .map_err(|_| Error::InvalidCertificate(CertificateError::BadEncoding))?;
        let now_seconds = i64::try_from(now.as_secs())
            .map_err(|_| Error::InvalidCertificate(CertificateError::Expired))?;
        let validity = certificate.validity();
        if now_seconds < validity.not_before.timestamp() {
            return Err(Error::InvalidCertificate(CertificateError::NotValidYet));
        }
        if now_seconds >= validity.not_after.timestamp() {
            return Err(Error::InvalidCertificate(CertificateError::Expired));
        }
        let mut roots = RootCertStore::empty();
        roots.add(root.clone())?;
        WebPkiServerVerifier::builder(Arc::new(roots))
            .build()
            .map_err(|error| Error::General(error.to_string()))?
            .verify_server_cert(end_entity, intermediates, name, ocsp, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, certificate, signature, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
