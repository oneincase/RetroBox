//! 局域网安全准入原语：短期自签名 Ed25519 X.509 证书、私网地址校验、离线一次性邀请与 TLS Exporter SAS。
//!
//! 隔离原则（`v1.0 §5`）：
//! - 与存档配对（TCP 38471）彻底隔离，不共享邀请码、设备信任、凭据或主密钥；
//! - `Debug` / 日志输出强制脱敏，不泄露 `seat_token`、`room_id` 或完整终端地址；
//! - 拒绝任何公网路由地址或过期/篡改的离线邀请。

use rand::RngCore;
use retrobox_domain::netplay::sha256_bytes;
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

pub const DEFAULT_INVITE_TTL_SECS: u64 = 120;
const INVITE_PREFIX: &str = "rbnp1:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InviteError {
    InvalidFormat,
    InvalidChecksum,
    UnsupportedVersion,
    DisallowedAddress,
    Expired,
    InvalidFingerprint,
    CryptoInit(String),
}

impl fmt::Display for InviteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFormat => write!(f, "invalid offline invite format"),
            Self::InvalidChecksum => write!(f, "offline invite integrity check failed"),
            Self::UnsupportedVersion => write!(f, "unsupported offline invite version"),
            Self::DisallowedAddress => write!(f, "invite endpoint is not a LAN/loopback address"),
            Self::Expired => write!(f, "offline invite expired"),
            Self::InvalidFingerprint => write!(f, "invalid certificate fingerprint format"),
            Self::CryptoInit(msg) => write!(f, "room identity generation failed: {msg}"),
        }
    }
}

impl std::error::Error for InviteError {}

/// 判断 IP 是否仅属于本地回环、链路本地或私网段，过滤公网与未指定地址（`v1.0 §5`）。
pub fn is_allowed_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_unspecified()
                && !v4.is_multicast()
                && !v4.is_broadcast()
                && (v4.is_private() || v4.is_link_local() || v4.is_loopback())
        }
        IpAddr::V6(v6) => {
            !v6.is_unspecified()
                && !v6.is_multicast()
                && (v6.is_loopback()
                    || v6.is_unicast_link_local()
                    || ((v6.segments()[0] & 0xfe00) == 0xfc00))
        }
    }
}

/// 探测本机可用于局域网联机绑定的默认私有/链路本地 IPv4；仅作路由查询不发包。
pub fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:80").ok()?;
    if let IpAddr::V4(ip) = sock.local_addr().ok()?.ip() {
        if is_allowed_lan_ip(IpAddr::V4(ip)) {
            return Some(ip);
        }
    }
    None
}

pub fn format_fingerprint(fp: &[u8; 32]) -> String {
    let mut out = String::with_capacity(32 * 2 + 15);
    for (idx, chunk) in fp.chunks(2).enumerate() {
        if idx > 0 {
            out.push(':');
        }
        out.push_str(&format!("{:02X}{:02X}", chunk[0], chunk[1]));
    }
    out
}

pub fn parse_fingerprint(raw: &str) -> Result<[u8; 32], InviteError> {
    let clean: String = raw
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | ' ' | '\t' | '\n' | '\r'))
        .collect();
    if clean.len() != 64 {
        return Err(InviteError::InvalidFingerprint);
    }
    let bytes = hex_decode(&clean).map_err(|_| InviteError::InvalidFingerprint)?;
    bytes
        .try_into()
        .map_err(|_| InviteError::InvalidFingerprint)
}

/// 由双方 TLS Exporter 密钥材料与连接随机盐派生 6 位短校验码（SAS）。
pub fn derive_sas_code(
    tls_exporter_32: &[u8; 32],
    connection_nonce: &[u8; 16],
    client_pub_ephemeral: &[u8; 32],
    host_cert_fingerprint: &[u8; 32],
) -> u32 {
    let mut h = Sha256::new();
    h.update(b"retrobox-netplay-sas-v1");
    h.update(tls_exporter_32);
    h.update(connection_nonce);
    h.update(client_pub_ephemeral);
    h.update(host_cert_fingerprint);
    let digest: [u8; 32] = h.finalize().into();
    let val = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    val % 1_000_000
}

pub fn format_sas_code(sas: u32) -> String {
    format!("{sas:06}")
}

/// 每次建房生成的短期独立 Ed25519 证书身份（含自签名 X.509 v3 DER 证书、PKCS#8 私钥与 SHA-256 指纹）。
#[derive(Clone)]
pub struct RoomIdentity {
    pub cert_der: Vec<u8>,
    pub pkcs8_der: Vec<u8>,
    pub cert_fingerprint: [u8; 32],
}

impl fmt::Debug for RoomIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoomIdentity")
            .field("cert_fingerprint", &format_fingerprint(&self.cert_fingerprint))
            .field("cert_bytes", &self.cert_der.len())
            .field("pkcs8_der", &"[REDACTED]")
            .finish()
    }
}

impl RoomIdentity {
    pub fn generate_ephemeral() -> Result<Self, InviteError> {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|e| InviteError::CryptoInit(format!("pkcs8 gen: {e:?}")))?;
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|e| InviteError::CryptoInit(format!("keypair parse: {e:?}")))?;

        let mut serial = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut serial);
        serial[0] = (serial[0] & 0x7F).max(1);

        let tbs = build_self_signed_ed25519_tbs(&serial, kp.public_key().as_ref());
        let sig = kp.sign(&tbs);
        let cert_der = build_signed_x509_der(&tbs, sig.as_ref());
        let cert_fingerprint = sha256_bytes(&cert_der);

        Ok(Self {
            cert_der,
            pkcs8_der: pkcs8.as_ref().to_vec(),
            cert_fingerprint,
        })
    }
}

/// 离线一次性邀请：支持 `rbnp1:...` 文本编解码与校验。
#[derive(Clone, PartialEq, Eq)]
pub struct OfflineInvite {
    pub protocol_major: u16,
    pub endpoint: SocketAddr,
    pub room_id: [u8; 16],
    pub host_cert_fingerprint: [u8; 32],
    pub seat_token: [u8; 16],
    pub expires_unix_s: u64,
}

impl fmt::Debug for OfflineInvite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfflineInvite")
            .field("protocol_major", &self.protocol_major)
            .field("endpoint_port", &self.endpoint.port())
            .field("room_id", &"[REDACTED]")
            .field("seat_token", &"[REDACTED]")
            .field("expires_unix_s", &self.expires_unix_s)
            .finish()
    }
}

impl OfflineInvite {
    pub fn validate(&self, now_unix_s: u64) -> Result<(), InviteError> {
        if self.protocol_major != crate::PROTOCOL_MAJOR {
            return Err(InviteError::UnsupportedVersion);
        }
        if !is_allowed_lan_ip(self.endpoint.ip()) || self.endpoint.port() == 0 {
            return Err(InviteError::DisallowedAddress);
        }
        if now_unix_s >= self.expires_unix_s {
            return Err(InviteError::Expired);
        }
        Ok(())
    }

    pub fn encode_compact(&self) -> Result<String, InviteError> {
        if !is_allowed_lan_ip(self.endpoint.ip()) || self.endpoint.port() == 0 {
            return Err(InviteError::DisallowedAddress);
        }
        let mut body = Vec::with_capacity(96);
        body.extend_from_slice(&self.protocol_major.to_be_bytes());
        match self.endpoint {
            SocketAddr::V4(v4) => {
                body.push(4);
                body.extend_from_slice(&v4.ip().octets());
                body.extend_from_slice(&v4.port().to_be_bytes());
            }
            SocketAddr::V6(v6) => {
                body.push(6);
                body.extend_from_slice(&v6.ip().octets());
                body.extend_from_slice(&v6.port().to_be_bytes());
            }
        }
        body.extend_from_slice(&self.room_id);
        body.extend_from_slice(&self.host_cert_fingerprint);
        body.extend_from_slice(&self.seat_token);
        body.extend_from_slice(&self.expires_unix_s.to_be_bytes());
        let tag = sha256_bytes(&body);
        body.extend_from_slice(&tag[..4]);
        Ok(format!("{INVITE_PREFIX}{}", hex_encode(&body)))
    }

    pub fn decode_compact(raw: &str, now_unix_s: u64) -> Result<Self, InviteError> {
        let trimmed = raw.trim();
        let hex_part = trimmed
            .strip_prefix(INVITE_PREFIX)
            .ok_or(InviteError::InvalidFormat)?;
        let bytes = hex_decode(hex_part).map_err(|_| InviteError::InvalidFormat)?;
        if bytes.len() < 4 + 3 {
            return Err(InviteError::InvalidFormat);
        }
        let (body, checksum) = bytes.split_at(bytes.len() - 4);
        let expected = sha256_bytes(body);
        if checksum != &expected[..4] {
            return Err(InviteError::InvalidChecksum);
        }

        let mut cur = 0usize;
        fn read_slice<'a>(
            buf: &'a [u8],
            cur: &mut usize,
            n: usize,
        ) -> Result<&'a [u8], InviteError> {
            if *cur + n > buf.len() {
                return Err(InviteError::InvalidFormat);
            }
            let slice = &buf[*cur..*cur + n];
            *cur += n;
            Ok(slice)
        }

        let major = u16::from_be_bytes(read_slice(body, &mut cur, 2)?.try_into().unwrap());
        if major != crate::PROTOCOL_MAJOR {
            return Err(InviteError::UnsupportedVersion);
        }
        let family = read_slice(body, &mut cur, 1)?[0];
        let endpoint = match family {
            4 => {
                let oct: [u8; 4] = read_slice(body, &mut cur, 4)?.try_into().unwrap();
                let port = u16::from_be_bytes(read_slice(body, &mut cur, 2)?.try_into().unwrap());
                SocketAddr::from((oct, port))
            }
            6 => {
                let oct: [u8; 16] = read_slice(body, &mut cur, 16)?.try_into().unwrap();
                let port = u16::from_be_bytes(read_slice(body, &mut cur, 2)?.try_into().unwrap());
                SocketAddr::from((oct, port))
            }
            _ => return Err(InviteError::InvalidFormat),
        };
        let room_id: [u8; 16] = read_slice(body, &mut cur, 16)?.try_into().unwrap();
        let host_cert_fingerprint: [u8; 32] = read_slice(body, &mut cur, 32)?.try_into().unwrap();
        let seat_token: [u8; 16] = read_slice(body, &mut cur, 16)?.try_into().unwrap();
        let expires_unix_s = u64::from_be_bytes(read_slice(body, &mut cur, 8)?.try_into().unwrap());
        if cur != body.len() {
            return Err(InviteError::InvalidFormat);
        }

        let invite = Self {
            protocol_major: major,
            endpoint,
            room_id,
            host_cert_fingerprint,
            seat_token,
            expires_unix_s,
        };
        invite.validate(now_unix_s)?;
        Ok(invite)
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0F) as usize] as char);
    }
    s
}

fn hex_decode(s: &str) -> Result<Vec<u8>, ()> {
    if !s.len().is_multiple_of(2) {
        return Err(());
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let val = |c: u8| match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        _ => Err(()),
    };
    for pair in bytes.chunks_exact(2) {
        out.push((val(pair[0])? << 4) | val(pair[1])?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Minimal RFC 5280 / RFC 8410 Ed25519 DER certificate builder
// ---------------------------------------------------------------------------

fn der_tlv(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 6);
    out.push(tag);
    let len = payload.len();
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xFF {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

fn der_seq(children: &[&[u8]]) -> Vec<u8> {
    let mut inner = Vec::new();
    for c in children {
        inner.extend_from_slice(c);
    }
    der_tlv(0x30, &inner)
}

fn der_set(children: &[&[u8]]) -> Vec<u8> {
    let mut inner = Vec::new();
    for c in children {
        inner.extend_from_slice(c);
    }
    der_tlv(0x31, &inner)
}

fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
    let mut inner = Vec::with_capacity(bytes.len() + 1);
    inner.push(0x00);
    inner.extend_from_slice(bytes);
    der_tlv(0x03, &inner)
}

fn build_self_signed_ed25519_tbs(serial: &[u8; 16], pubkey: &[u8]) -> Vec<u8> {
    // Version [0] EXPLICIT INTEGER 2 (v3)
    let version = der_tlv(0xA0, &der_tlv(0x02, &[0x02]));
    let serial_der = der_tlv(0x02, serial);
    // Ed25519 AlgorithmIdentifier: OID 1.3.101.112 (no parameters per RFC 8410)
    let ed25519_oid = der_tlv(0x06, &[0x2B, 0x65, 0x70]);
    let alg_id = der_seq(&[&ed25519_oid]);
    // Name: CN = "RetroBox-LAN"
    let cn_oid = der_tlv(0x06, &[0x55, 0x04, 0x03]);
    let cn_val = der_tlv(0x0C, b"RetroBox-LAN");
    let atv = der_seq(&[&cn_oid, &cn_val]);
    let rdn = der_set(&[&atv]);
    let name = der_seq(&[&rdn]);
    // Validity: 2025-01-01 to 2035-01-01 (UTCTime)
    let not_before = der_tlv(0x17, b"250101000000Z");
    let not_after = der_tlv(0x17, b"350101000000Z");
    let validity = der_seq(&[&not_before, &not_after]);
    // SubjectPublicKeyInfo
    let pub_bits = der_bit_string(pubkey);
    let spki = der_seq(&[&alg_id, &pub_bits]);
    // Extensions: basicConstraints (CA:FALSE, critical), keyUsage (digitalSignature, critical), SAN dNSName="retrobox.lan"
    let ext_bc = der_seq(&[
        &der_tlv(0x06, &[0x55, 0x1D, 0x13]),
        &der_tlv(0x01, &[0xFF]),
        &der_tlv(0x04, &der_seq(&[])),
    ]);
    let ext_ku = der_seq(&[
        &der_tlv(0x06, &[0x55, 0x1D, 0x0F]),
        &der_tlv(0x01, &[0xFF]),
        &der_tlv(0x04, &der_tlv(0x03, &[0x07, 0x80])),
    ]);
    let san_dns = der_tlv(0x82, b"retrobox.lan");
    let san_seq = der_seq(&[&san_dns]);
    let ext_san = der_seq(&[
        &der_tlv(0x06, &[0x55, 0x1D, 0x11]),
        &der_tlv(0x04, &san_seq),
    ]);
    let exts = der_tlv(0xA3, &der_seq(&[&ext_bc, &ext_ku, &ext_san]));

    der_seq(&[
        &version,
        &serial_der,
        &alg_id,
        &name,
        &validity,
        &name,
        &spki,
        &exts,
    ])
}

fn build_signed_x509_der(tbs: &[u8], sig: &[u8]) -> Vec<u8> {
    let ed25519_oid = der_tlv(0x06, &[0x2B, 0x65, 0x70]);
    let alg_id = der_seq(&[&ed25519_oid]);
    let sig_bits = der_bit_string(sig);
    der_seq(&[tbs, &alg_id, &sig_bits])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_ip_filter_rejects_public_and_unspecified_addresses() {
        assert!(is_allowed_lan_ip("127.0.0.1".parse().unwrap()));
        assert!(is_allowed_lan_ip("192.168.1.42".parse().unwrap()));
        assert!(is_allowed_lan_ip("10.0.0.5".parse().unwrap()));
        assert!(is_allowed_lan_ip("169.254.12.3".parse().unwrap()));
        assert!(is_allowed_lan_ip("::1".parse().unwrap()));
        assert!(is_allowed_lan_ip("fe80::1".parse().unwrap()));
        assert!(is_allowed_lan_ip("fd12:3456:789a::1".parse().unwrap()));

        assert!(!is_allowed_lan_ip("0.0.0.0".parse().unwrap()));
        assert!(!is_allowed_lan_ip("8.8.8.8".parse().unwrap()));
        assert!(!is_allowed_lan_ip("224.0.0.251".parse().unwrap()));
        assert!(!is_allowed_lan_ip("2001:4860:4860::8888".parse().unwrap()));
    }

    #[test]
    fn offline_invite_roundtrip_redaction_and_rejection_work() {
        let id = RoomIdentity::generate_ephemeral().unwrap();
        let inv = OfflineInvite {
            protocol_major: 1,
            endpoint: "192.168.1.50:49152".parse().unwrap(),
            room_id: [0x11; 16],
            host_cert_fingerprint: id.cert_fingerprint,
            seat_token: [0x22; 16],
            expires_unix_s: 2_000,
        };
        let dbg = format!("{inv:?}");
        assert!(!dbg.contains("192.168.1.50"));
        assert!(!dbg.contains("2222"));

        let encoded = inv.encode_compact().unwrap();
        assert_eq!(OfflineInvite::decode_compact(&encoded, 1_999).unwrap(), inv);
        assert_eq!(
            OfflineInvite::decode_compact(&encoded, 2_000),
            Err(InviteError::Expired)
        );
        let mut tampered = encoded.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == '0' { '1' } else { '0' });
        assert_eq!(
            OfflineInvite::decode_compact(&tampered, 1_999),
            Err(InviteError::InvalidChecksum)
        );

        let formatted_fp = format_fingerprint(&id.cert_fingerprint);
        assert_eq!(parse_fingerprint(&formatted_fp).unwrap(), id.cert_fingerprint);
    }

    #[test]
    fn sas_code_is_deterministic_6_digits_and_sensitive_to_tls_exporter() {
        let a = derive_sas_code(&[1; 32], &[2; 16], &[3; 32], &[4; 32]);
        let b = derive_sas_code(&[1; 32], &[2; 16], &[3; 32], &[4; 32]);
        let c = derive_sas_code(&[9; 32], &[2; 16], &[3; 32], &[4; 32]);
        assert_eq!(a, b);
        assert!(a < 1_000_000);
        assert_ne!(a, c);
        assert_eq!(format_sas_code(a).len(), 6);
    }
}
