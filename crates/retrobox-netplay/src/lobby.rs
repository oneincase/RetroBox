//! Shared DNS-SD / mDNS room metadata serialization and parsing (`_retrobox._udp.local.`).
//!
//! Security & privacy invariants:
//! - Only advertises public LAN room discovery metadata (`v`, `free=1`, host nickname,
//!   display game title, platform badge, core label, and the ephemeral throwaway per-room
//!   TLS certificate fingerprint for 1-tap Path B dialing + 6-digit SAS mutual verification).
//! - Never advertises ROM SHA-256 digests, offline invite tokens, `room_id`, or filesystem paths.

use crate::invite::{format_fingerprint, is_allowed_lan_ip, parse_fingerprint};
use crate::PROTOCOL_MAJOR;
use std::net::SocketAddr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanRoomMeta {
    pub addr: SocketAddr,
    pub host_name: String,
    pub game_title: String,
    pub platform: String,
    pub core_label: String,
    pub cert_fp: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredLanRoom {
    pub room_id: String,
    pub endpoint: SocketAddr,
    pub host_name: String,
    pub game_title: String,
    pub platform: String,
    pub core_label: String,
    pub cert_fp_formatted: String,
    pub fp_short: String,
}

fn sanitize_txt(raw: &str, max_bytes: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned();
    if cleaned.len() <= max_bytes {
        return cleaned;
    }
    let mut end = max_bytes;
    while end > 0 && !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    cleaned[..end].to_owned()
}

fn hex_64(bytes: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

impl LanRoomMeta {
    /// Builds RFC 6763-compliant TXT `(key, value)` pairs (`key=value <= 255` UTF-8 bytes).
    pub fn txt_pairs(&self, instance_id: &str) -> Vec<(String, String)> {
        let host = {
            let s = sanitize_txt(&self.host_name, 32);
            if s.is_empty() { "Host".into() } else { s }
        };
        let game = {
            let s = sanitize_txt(&self.game_title, 56);
            if s.is_empty() { "LAN Match".into() } else { s }
        };
        let plat = {
            let s = sanitize_txt(&self.platform, 16);
            if s.is_empty() { "RetroBox".into() } else { s }
        };
        let core = sanitize_txt(&self.core_label, 32);
        vec![
            ("v".into(), PROTOCOL_MAJOR.to_string()),
            ("free".into(), "1".into()),
            ("id".into(), sanitize_txt(instance_id, 24)),
            ("host".into(), host),
            ("game".into(), game),
            ("plat".into(), plat),
            ("core".into(), core),
            ("fp".into(), hex_64(&self.cert_fp)),
        ]
    }
}

/// Parses a resolved mDNS TXT lookup into a validated [`DiscoveredLanRoom`].
pub fn parse_room_from_lookup<'a>(
    fullname: &str,
    endpoint: SocketAddr,
    mut prop: impl FnMut(&str) -> Option<&'a str>,
) -> Option<DiscoveredLanRoom> {
    if endpoint.port() == 0
        || !is_allowed_lan_ip(endpoint.ip())
        || matches!(endpoint.ip(), std::net::IpAddr::V6(v6) if v6.is_unicast_link_local())
    {
        return None;
    }
    let expected_ver = PROTOCOL_MAJOR.to_string();
    if prop("v") != Some(expected_ver.as_str()) || prop("free") != Some("1") {
        return None;
    }
    let room_id = prop("id")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fullname)
        .to_owned();
    let host_name = prop("host")
        .map(|s| sanitize_txt(s, 32))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Host".into());
    let game_title = prop("game")
        .map(|s| sanitize_txt(s, 56))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| endpoint.to_string());
    let platform = prop("plat")
        .map(|s| sanitize_txt(s, 16))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "LAN".into());
    let core_label = prop("core")
        .map(|s| sanitize_txt(s, 32))
        .unwrap_or_default();

    let (cert_fp_formatted, fp_short) = match prop("fp").and_then(|s| parse_fingerprint(s).ok()) {
        Some(fp) => {
            let formatted = format_fingerprint(&fp);
            let short = formatted.chars().take(9).collect();
            (formatted, short)
        }
        None => (String::new(), String::new()),
    };

    Some(DiscoveredLanRoom {
        room_id,
        endpoint,
        host_name,
        game_title,
        platform,
        core_label,
        cert_fp_formatted,
        fp_short,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn txt_roundtrip_preserves_unicode_and_ephemeral_fingerprint() {
        let fp = [0x5Au8; 32];
        let meta = LanRoomMeta {
            addr: "192.168.1.4:52345".parse().unwrap(),
            host_name: "Mac主\n机".into(),
            game_title: "超级魂斗罗 Super Contra (J) 超长名字测试验证多字节截断".into(),
            platform: "NES".into(),
            core_label: "FCEUmm".into(),
            cert_fp: fp,
        };
        let pairs = meta.txt_pairs("rb-1234abcd");
        for (k, v) in &pairs {
            assert!(k.len() + 1 + v.len() <= 255, "TXT record too long: {k}={v}");
        }
        let room = parse_room_from_lookup("rb-1234abcd._retrobox._udp.local.", meta.addr, |k| {
            pairs.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.as_str())
        })
        .expect("valid room");
        assert_eq!(room.host_name, "Mac主机");
        assert!(room.game_title.starts_with("超级魂斗罗"));
        assert_eq!(room.platform, "NES");
        assert_eq!(room.core_label, "FCEUmm");
        assert_eq!(room.cert_fp_formatted, format_fingerprint(&fp));
        assert_eq!(room.fp_short, "5A5A:5A5A");
    }

    #[test]
    fn parser_rejects_public_endpoint_and_wrong_version_or_closed_room() {
        let valid_pairs = [("v", "1"), ("free", "1"), ("host", "A")];
        assert!(parse_room_from_lookup("id", "192.0.2.5:5000".parse().unwrap(), |k| {
            valid_pairs.iter().find(|(pk, _)| *pk == k).map(|(_, v)| *v)
        }).is_none());
        let wrong_ver = [("v", "2"), ("free", "1")];
        assert!(parse_room_from_lookup("id", "192.168.1.4:5000".parse().unwrap(), |k| {
            wrong_ver.iter().find(|(pk, _)| *pk == k).map(|(_, v)| *v)
        }).is_none());
        let closed = [("v", "1"), ("free", "0")];
        assert!(parse_room_from_lookup("id", "192.168.1.4:5000".parse().unwrap(), |k| {
            closed.iter().find(|(pk, _)| *pk == k).map(|(_, v)| *v)
        }).is_none());
    }
}
