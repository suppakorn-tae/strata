//! Create the bootstrap CA and issue certificates with server-assigned identities.

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, CertificateSigningRequestParams,
    DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose,
    PKCS_ED25519, SanType,
};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, pem::PemObject};
use strata_store::{BootstrapVoter, CaCertificate, NodeCertificate, RaftStore, StoreError};
use time::{Date, Month, OffsetDateTime};
use tonic::transport::Identity;
use uuid::Uuid;
use x509_parser::{certification_request::X509CertificationRequest, prelude::FromDer};
use zeroize::Zeroizing;

use crate::{
    join_token_service::lower_hex,
    key_seal::{self, KEY_VERSION, KeySealer, LocalSealer, SecretError},
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum PkiError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error("bootstrap key task failed: {0}")]
    Task(#[from] tokio::task::JoinError),
    #[error("certificate operation failed: {0}")]
    Certificate(#[from] rcgen::Error),
    #[error("invalid stored bootstrap certificate data")]
    InvalidRecord,
    #[error("invalid certificate signing request")]
    InvalidCsr,
    #[error("certificate validity is out of range")]
    Validity,
}

#[derive(Clone)]
pub(crate) struct ClusterPki {
    key_dir: PathBuf,
    sealer: Arc<dyn KeySealer>,
    ca_key: fn() -> Result<KeyPair, rcgen::Error>,
    voter_key: fn() -> Result<KeyPair, rcgen::Error>,
    #[cfg(test)]
    pub(crate) use_ca_expiry_for_leaves: bool,
}

impl ClusterPki {
    pub(crate) fn for_local_node(key_dir: &Path) -> Self {
        Self {
            key_dir: key_dir.to_owned(),
            sealer: Arc::new(LocalSealer::new(key_dir)),
            ca_key: new_key,
            voter_key: new_key,
            #[cfg(test)]
            use_ca_expiry_for_leaves: false,
        }
    }

    pub(crate) async fn ensure_ca(
        &self,
        store: &mut RaftStore,
        now_ms: i64,
    ) -> Result<Option<CaCertificate>, PkiError> {
        if let Some(ca) = store.bootstrap_ca().await? {
            return Ok(Some(ca));
        }
        let Some(voter) = store.bootstrap_voter().await? else {
            return Ok(None);
        };

        // The first voter key is published locally before SQLite makes its certificate
        // visible. A retry or a concurrent issuer uses that same key.
        let pki = self.clone();
        let voter_id = voter.node_id.clone();
        let (ca, first_certificate) = tokio::task::spawn_blocking(move || {
            key_seal::prepare_directory(&pki.key_dir)?;
            let (ca, signer) = pki.create_ca(&voter.cluster_id, now_ms)?;
            let key = pki.load_voter_key(true)?;
            let record = signer.node_record(&voter.node_id, now_ms)?;
            signer.voter_certificate(&voter, &record, &key)?;
            Ok::<_, PkiError>((ca, record))
        })
        .await??;
        Ok(store
            .install_bootstrap_ca(&voter_id, &ca, &first_certificate)
            .await?)
    }

    fn create_ca(
        &self,
        cluster_id: &str,
        now_ms: i64,
    ) -> Result<(CaCertificate, SigningCa), PkiError> {
        let not_before = datetime(now_ms)?;
        let not_after = add_months(not_before, 120)?;
        let key = (self.ca_key)()?;
        let mut params = CertificateParams::default();
        params.distinguished_name = name(&format!("Strata CA {cluster_id}"));
        params.not_before = not_before;
        params.not_after = not_after;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let cert = params.self_signed(&key)?;
        let cert_pem = cert.pem();
        let private = Zeroizing::new(key.serialize_der());
        let (sealed_key, nonce) = self.sealer.seal(cert_pem.as_bytes(), &private)?;
        let ca = CaCertificate {
            id: cluster_id.to_owned(),
            cert_pem,
            sealed_key,
            nonce,
            key_version: KEY_VERSION,
            not_before_ms: milliseconds(not_before),
            not_after_ms: milliseconds(not_after),
        };
        let signer = SigningCa::new(
            &ca,
            cert.der().clone(),
            Issuer::new(params, key),
            #[cfg(test)]
            self.use_ca_expiry_for_leaves,
        );
        Ok((ca, signer))
    }

    pub(crate) async fn server_identity(
        &self,
        store: &mut RaftStore,
        voter: BootstrapVoter,
        ca: CaCertificate,
    ) -> Result<(SigningCa, Identity), PkiError> {
        let record = store
            .bootstrap_node_certificate(&voter.node_id, &node_serial(&voter.node_id)?, &ca.id)
            .await?
            .ok_or(PkiError::InvalidRecord)?;
        let pki = self.clone();
        tokio::task::spawn_blocking(move || {
            let signer = pki.load_signer(&ca)?;
            let key = pki.load_voter_key(false)?;
            let cert = signer.voter_certificate(&voter, &record, &key)?;
            // The token carries the CA pin, so the TLS server must send the root too.
            let chain = cert.pem() + &ca.cert_pem;
            Ok((signer, Identity::from_pem(chain, key.serialize_pem())))
        })
        .await?
    }

    pub(crate) fn load_signer(&self, ca: &CaCertificate) -> Result<SigningCa, PkiError> {
        if ca.key_version != KEY_VERSION {
            return Err(PkiError::InvalidRecord);
        }
        let der = ca_der(ca)?;
        let plaintext = self
            .sealer
            .open(ca.cert_pem.as_bytes(), &ca.sealed_key, ca.nonce)?;
        let key = decode_key(&plaintext)?;
        let issuer = Issuer::from_ca_cert_der(&der, key)?;
        Ok(SigningCa::new(
            ca,
            der,
            issuer,
            #[cfg(test)]
            self.use_ca_expiry_for_leaves,
        ))
    }

    fn load_voter_key(&self, create: bool) -> Result<KeyPair, PkiError> {
        let path = self.key_dir.join("bootstrap-voter.key");
        let der = if create {
            key_seal::read_or_create(&path, || {
                (self.voter_key)()
                    .map(|key| Zeroizing::new(key.serialize_der()))
                    .map_err(|_| SecretError::Crypto)
            })?
        } else {
            key_seal::read(&path)?
        };
        decode_key(&der)
    }
}

pub(crate) struct SigningCa {
    pub(crate) id: String,
    pub(crate) der: CertificateDer<'static>,
    not_before_ms: i64,
    not_after_ms: i64,
    issuer: Issuer<'static, KeyPair>,
    #[cfg(test)]
    use_ca_expiry_for_leaves: bool,
}

impl SigningCa {
    fn new(
        ca: &CaCertificate,
        der: CertificateDer<'static>,
        issuer: Issuer<'static, KeyPair>,
        #[cfg(test)] use_ca_expiry_for_leaves: bool,
    ) -> Self {
        Self {
            id: ca.id.clone(),
            der,
            not_before_ms: ca.not_before_ms,
            not_after_ms: ca.not_after_ms,
            issuer,
            #[cfg(test)]
            use_ca_expiry_for_leaves,
        }
    }

    pub(crate) fn sign_csr(
        &self,
        node_id: &str,
        address: IpAddr,
        csr: &[u8],
        now_ms: i64,
    ) -> Result<(NodeCertificate, Certificate), PkiError> {
        let (rest, _) =
            X509CertificationRequest::from_der(csr).map_err(|_| PkiError::InvalidCsr)?;
        if !rest.is_empty() {
            return Err(PkiError::InvalidCsr);
        }
        let csr = CertificateSigningRequestParams::from_der(&csr.into())
            .map_err(|_| PkiError::InvalidCsr)?;
        let record = self.node_record(node_id, now_ms)?;
        // The request proves possession of the key. Strata controls every subject,
        // SAN and extension, including CA status and allowed key usages.
        let params = node_params(node_id, &record, vec![SanType::IpAddress(address)])?;
        let certificate = params.signed_by(&csr.public_key, &self.issuer)?;
        Ok((record, certificate))
    }

    fn node_record(&self, node_id: &str, now_ms: i64) -> Result<NodeCertificate, PkiError> {
        let not_before = datetime(now_ms)?;
        let not_after_ms = milliseconds(add_months(not_before, 2)?);
        #[cfg(test)]
        let not_after_ms = if self.use_ca_expiry_for_leaves {
            self.not_after_ms
        } else {
            not_after_ms
        };
        if now_ms < self.not_before_ms || not_after_ms > self.not_after_ms {
            return Err(PkiError::Validity);
        }
        Ok(NodeCertificate {
            serial: node_serial(node_id)?,
            ca_id: self.id.clone(),
            issued_at_ms: milliseconds(not_before),
            not_after_ms,
        })
    }

    fn voter_certificate(
        &self,
        voter: &BootstrapVoter,
        record: &NodeCertificate,
        key: &KeyPair,
    ) -> Result<Certificate, PkiError> {
        let mut addresses = vec![SanType::IpAddress(voter.vip_address.into())];
        if voter.address != IpAddr::V4(voter.vip_address) {
            addresses.push(SanType::IpAddress(voter.address));
        }
        let params = node_params(&voter.node_id, record, addresses)?;
        Ok(params.signed_by(key, &self.issuer)?)
    }
}

fn node_params(
    node_id: &str,
    record: &NodeCertificate,
    subject_alt_names: Vec<SanType>,
) -> Result<CertificateParams, PkiError> {
    let mut params = CertificateParams::default();
    params.distinguished_name = name(node_id);
    params.not_before = datetime(record.issued_at_ms)?;
    params.not_after = datetime(record.not_after_ms)?;
    params.serial_number = Some(node_uuid(node_id)?.as_bytes().to_vec().into());
    params.subject_alt_names = subject_alt_names;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ClientAuth,
        ExtendedKeyUsagePurpose::ServerAuth,
    ];
    params.use_authority_key_identifier_extension = true;
    Ok(params)
}

pub(crate) fn ca_der(ca: &CaCertificate) -> Result<CertificateDer<'static>, PkiError> {
    CertificateDer::from_pem_slice(ca.cert_pem.as_bytes()).map_err(|_| PkiError::InvalidRecord)
}

fn node_uuid(node_id: &str) -> Result<Uuid, PkiError> {
    node_id.parse().map_err(|_| PkiError::InvalidRecord)
}

fn node_serial(node_id: &str) -> Result<String, PkiError> {
    Ok(serial_hex(node_uuid(node_id)?.as_bytes()))
}

pub(crate) fn serial_hex(bytes: &[u8]) -> String {
    let first_nonzero = bytes
        .iter()
        .position(|byte| *byte != 0)
        .unwrap_or(bytes.len());
    lower_hex(&bytes[first_nonzero..])
}

fn new_key() -> Result<KeyPair, rcgen::Error> {
    KeyPair::generate_for(&PKCS_ED25519)
}

fn decode_key(der: &[u8]) -> Result<KeyPair, PkiError> {
    Ok(KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(der),
        &PKCS_ED25519,
    )?)
}

fn name(common_name: &str) -> DistinguishedName {
    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, common_name);
    name
}

fn datetime(ms: i64) -> Result<OffsetDateTime, PkiError> {
    OffsetDateTime::from_unix_timestamp(ms.div_euclid(1_000)).map_err(|_| PkiError::Validity)
}

fn milliseconds(time: OffsetDateTime) -> i64 {
    time.unix_timestamp() * 1_000
}

fn add_months(date: OffsetDateTime, months: i32) -> Result<OffsetDateTime, PkiError> {
    let absolute = date.year() * 12 + i32::from(u8::from(date.month())) - 1 + months;
    let year = absolute.div_euclid(12);
    let month =
        Month::try_from((absolute.rem_euclid(12) + 1) as u8).map_err(|_| PkiError::Validity)?;
    let day = date.day().min(month.length(year));
    Ok(date
        .replace_date(Date::from_calendar_date(year, month, day).map_err(|_| PkiError::Validity)?))
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    struct FixedSealer;

    impl KeySealer for FixedSealer {
        fn seal(&self, aad: &[u8], key: &[u8]) -> Result<(Vec<u8>, [u8; 12]), SecretError> {
            let nonce = [13; 12];
            Ok((key_seal::seal(&[9; 32], aad, key, nonce)?, nonce))
        }

        fn open(
            &self,
            aad: &[u8],
            ciphertext: &[u8],
            nonce: [u8; 12],
        ) -> Result<Zeroizing<Vec<u8>>, SecretError> {
            key_seal::open(&[9; 32], aad, ciphertext, nonce)
        }
    }

    pub(crate) fn fixed_key(seed: u8) -> Result<KeyPair, rcgen::Error> {
        // PKCS#8 Ed25519 fixture containing a fixed 32-byte seed.
        let mut der = vec![
            0x30, 0x2e, 0x02, 0x01, 0, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
            0x20,
        ];
        der.extend([seed; 32]);
        KeyPair::from_pkcs8_der_and_sign_algo(&PrivatePkcs8KeyDer::from(der), &PKCS_ED25519)
    }

    pub(crate) fn fixed_pki(state_dir: &Path) -> ClusterPki {
        ClusterPki {
            key_dir: state_dir.to_owned(),
            sealer: Arc::new(FixedSealer),
            ca_key: || fixed_key(7),
            voter_key: || fixed_key(8),
            use_ca_expiry_for_leaves: false,
        }
    }

    pub(crate) fn csr(key: &KeyPair) -> Vec<u8> {
        let mut params = CertificateParams::new(vec!["unauthorized.example".into()]).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::CodeSigning];
        params.serialize_request(key).unwrap().der().to_vec()
    }
}
