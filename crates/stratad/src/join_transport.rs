//! Decode a bootstrap token and configure its pinned gRPC transport.

use std::{net::Ipv4Addr, sync::Arc, time::Duration};

use tonic::{
    Status,
    transport::{ClientTlsConfig, Endpoint},
};
use uuid::Uuid;

#[path = "pinned_ca.rs"]
mod pinned_ca;

use pinned_ca::{CA_PREFIX_BYTES, PinnedCa};
const TOKEN_PAYLOAD_BYTES: usize = 4 + CA_PREFIX_BYTES + 16 + 32;
const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Configure TLS to verify the token's CA and VIP before sending the Join request.
/// The port is the first voter's configured gRPC port.
#[allow(clippy::result_large_err)]
pub fn pinned_join_endpoint(token: &str, port: u16) -> Result<Endpoint, Status> {
    let (vip, ca_prefix) =
        decode_token_binding(token).ok_or_else(|| Status::unauthenticated("invalid join token"))?;
    let tls = ClientTlsConfig::new().timeout(Duration::from_secs(10));
    Endpoint::from_shared(format!("https://{vip}:{port}"))
        .and_then(|endpoint| {
            endpoint
                .connect_timeout(Duration::from_secs(10))
                .tls_config_with_verifier(tls, Arc::new(PinnedCa::new(ca_prefix)))
        })
        .map_err(|_| Status::unavailable("could not configure the join TLS endpoint"))
}

#[doc(hidden)]
pub fn encode_token(vip: Ipv4Addr, ca_sha256: &[u8; 32], id: Uuid, secret: &[u8; 32]) -> String {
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

#[doc(hidden)]
pub fn decode_token_binding(token: &str) -> Option<(Ipv4Addr, [u8; CA_PREFIX_BYTES])> {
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
