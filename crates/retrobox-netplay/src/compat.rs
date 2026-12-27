//! LAN-B 会话兼容矩阵与规范会话指纹（SessionFingerprint）。
//!
//! 严格按 `v1.0 §4.1` 编码规则构建：
//! - 固定字节序与长度前缀规范哈希，绝不包含本地绝对路径；
//! - 显式区分 `Missing`（缺失）、`Empty`（空内容）与 `Present(sha256)`；
//! - 显式区分核心选项 `Default` / `Explicit` / `Unset`；
//! - 未知或 `L0` 平台/核心默认拒绝。

use retrobox_domain::netplay::{netplay_profile_for, sha256_bytes, NetplayCompatLevel};
use std::collections::BTreeMap;
use std::fmt::Write as _;

pub const FINGERPRINT_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldPresenceDigest {
    Missing,
    Empty,
    Present([u8; 32]),
}

impl FieldPresenceDigest {
    pub fn from_option_bytes(bytes: Option<&[u8]>) -> Self {
        match bytes {
            None => Self::Missing,
            Some([]) => Self::Empty,
            Some(b) => Self::Present(sha256_bytes(b)),
        }
    }

    pub fn summary_tag(&self) -> String {
        match self {
            Self::Missing => "missing".to_owned(),
            Self::Empty => "empty".to_owned(),
            Self::Present(hash) => {
                let mut s = String::from("sha256:");
                for b in &hash[..6] {
                    let _ = write!(&mut s, "{b:02x}");
                }
                s
            }
        }
    }

    pub fn encode_into(&self, out: &mut Vec<u8>) {
        match self {
            Self::Missing => out.push(0),
            Self::Empty => out.push(1),
            Self::Present(h) => {
                out.push(2);
                out.extend_from_slice(h);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionValueState {
    Unset,
    Default(String),
    Explicit(String),
}

impl OptionValueState {
    pub fn summary_tag(&self) -> String {
        match self {
            Self::Unset => "unset".to_owned(),
            Self::Default(v) => format!("default:{v}"),
            Self::Explicit(v) => format!("explicit:{v}"),
        }
    }

    pub fn encode_into(&self, out: &mut Vec<u8>) {
        match self {
            Self::Unset => out.push(0),
            Self::Default(v) => {
                out.push(1);
                encode_str(out, v);
            }
            Self::Explicit(v) => {
                out.push(2);
                encode_str(out, v);
            }
        }
    }
}

fn encode_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionFingerprint {
    pub schema_version: u16,
    pub protocol_major: u16,
    pub platform: String,
    pub core_id: String,
    pub core_version: String,
    pub single_file_content: bool,
    pub content_sha256: [u8; 32],
    pub content_size: u64,
    pub region: String,
    pub fps_milli: u32,
    pub max_players: u8,
    pub controller_types: [u32; 4],
    pub locked_options: BTreeMap<String, OptionValueState>,
    pub bios_digest: FieldPresenceDigest,
    pub init_sram_digest: FieldPresenceDigest,
}

impl SessionFingerprint {
    pub fn new_nes_fceumm(
        content_bytes: &[u8],
        core_version: impl Into<String>,
        region: impl Into<String>,
        fps_milli: u32,
        init_sram_digest: FieldPresenceDigest,
    ) -> Self {
        Self {
            schema_version: FINGERPRINT_SCHEMA_VERSION,
            protocol_major: 1,
            platform: "nes".to_owned(),
            core_id: "fceumm_libretro".to_owned(),
            core_version: core_version.into(),
            single_file_content: true,
            content_sha256: sha256_bytes(content_bytes),
            content_size: content_bytes.len() as u64,
            region: region.into(),
            fps_milli,
            max_players: 2,
            controller_types: [1, 1, 0, 0],
            locked_options: BTreeMap::new(),
            bios_digest: FieldPresenceDigest::Missing,
            init_sram_digest,
        }
    }

    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(256);
        out.extend_from_slice(&self.schema_version.to_be_bytes());
        out.extend_from_slice(&self.protocol_major.to_be_bytes());
        encode_str(&mut out, &self.platform);
        encode_str(&mut out, &self.core_id);
        encode_str(&mut out, &self.core_version);
        out.push(u8::from(self.single_file_content));
        out.extend_from_slice(&self.content_sha256);
        out.extend_from_slice(&self.content_size.to_be_bytes());
        encode_str(&mut out, &self.region);
        out.extend_from_slice(&self.fps_milli.to_be_bytes());
        out.push(self.max_players);
        for dev in self.controller_types {
            out.extend_from_slice(&dev.to_be_bytes());
        }
        out.extend_from_slice(&(self.locked_options.len() as u32).to_be_bytes());
        for (k, v) in &self.locked_options {
            encode_str(&mut out, k);
            v.encode_into(&mut out);
        }
        self.bios_digest.encode_into(&mut out);
        self.init_sram_digest.encode_into(&mut out);
        out
    }

    pub fn canonical_digest(&self) -> [u8; 32] {
        sha256_bytes(&self.canonical_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompatDiffField {
    pub field: String,
    pub host_value: String,
    pub guest_value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompatibilityReport {
    pub compatible: bool,
    pub matched_profile_id: String,
    pub diff_fields: Vec<CompatDiffField>,
}

fn short_hex(hash: &[u8; 32]) -> String {
    let mut s = String::with_capacity(12);
    for b in &hash[..6] {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// 核对房主与客人的 `SessionFingerprint`；禁止放行未验证组合、非单卡带内容或任何存在关键差异的会话。
pub fn compare_fingerprints(
    host: &SessionFingerprint,
    guest: &SessionFingerprint,
) -> CompatibilityReport {
    let mut diffs = Vec::new();
    let profile = netplay_profile_for(&host.platform);
    let matched_profile_id = match profile {
        Some(p) if p.level != NetplayCompatLevel::L0Disabled && p.core_stem == host.core_id => {
            format!("{}/{}", p.platform, p.core_stem)
        }
        _ => {
            diffs.push(CompatDiffField {
                field: "compat_profile".to_owned(),
                host_value: format!("{}/{}", host.platform, host.core_id),
                guest_value: format!("{}/{}", guest.platform, guest.core_id),
            });
            "unsupported".to_owned()
        }
    };

    if host.schema_version != guest.schema_version {
        diffs.push(CompatDiffField {
            field: "schema_version".to_owned(),
            host_value: host.schema_version.to_string(),
            guest_value: guest.schema_version.to_string(),
        });
    }
    if host.protocol_major != guest.protocol_major {
        diffs.push(CompatDiffField {
            field: "protocol_major".to_owned(),
            host_value: host.protocol_major.to_string(),
            guest_value: guest.protocol_major.to_string(),
        });
    }
    if !host.single_file_content || !guest.single_file_content {
        diffs.push(CompatDiffField {
            field: "single_file_content".to_owned(),
            host_value: host.single_file_content.to_string(),
            guest_value: guest.single_file_content.to_string(),
        });
    }
    if host.platform != guest.platform {
        diffs.push(CompatDiffField {
            field: "platform".to_owned(),
            host_value: host.platform.clone(),
            guest_value: guest.platform.clone(),
        });
    }
    if host.core_id != guest.core_id {
        diffs.push(CompatDiffField {
            field: "core_id".to_owned(),
            host_value: host.core_id.clone(),
            guest_value: guest.core_id.clone(),
        });
    }
    if host.core_version != guest.core_version {
        diffs.push(CompatDiffField {
            field: "core_version".to_owned(),
            host_value: host.core_version.clone(),
            guest_value: guest.core_version.clone(),
        });
    }
    if host.content_sha256 != guest.content_sha256 || host.content_size != guest.content_size {
        diffs.push(CompatDiffField {
            field: "content".to_owned(),
            host_value: format!("{} ({}B)", short_hex(&host.content_sha256), host.content_size),
            guest_value: format!(
                "{} ({}B)",
                short_hex(&guest.content_sha256),
                guest.content_size
            ),
        });
    }
    if host.region != guest.region {
        diffs.push(CompatDiffField {
            field: "region".to_owned(),
            host_value: host.region.clone(),
            guest_value: guest.region.clone(),
        });
    }
    if host.fps_milli != guest.fps_milli {
        diffs.push(CompatDiffField {
            field: "fps_milli".to_owned(),
            host_value: host.fps_milli.to_string(),
            guest_value: guest.fps_milli.to_string(),
        });
    }
    if host.max_players != guest.max_players {
        diffs.push(CompatDiffField {
            field: "max_players".to_owned(),
            host_value: host.max_players.to_string(),
            guest_value: guest.max_players.to_string(),
        });
    }
    if host.controller_types != guest.controller_types {
        diffs.push(CompatDiffField {
            field: "controller_types".to_owned(),
            host_value: format!("{:?}", host.controller_types),
            guest_value: format!("{:?}", guest.controller_types),
        });
    }
    if host.bios_digest != guest.bios_digest {
        diffs.push(CompatDiffField {
            field: "bios_digest".to_owned(),
            host_value: host.bios_digest.summary_tag(),
            guest_value: guest.bios_digest.summary_tag(),
        });
    }
    if host.init_sram_digest != guest.init_sram_digest {
        diffs.push(CompatDiffField {
            field: "init_sram_digest".to_owned(),
            host_value: host.init_sram_digest.summary_tag(),
            guest_value: guest.init_sram_digest.summary_tag(),
        });
    }
    let all_opt_keys: std::collections::BTreeSet<&String> = host
        .locked_options
        .keys()
        .chain(guest.locked_options.keys())
        .collect();
    for key in all_opt_keys {
        let hv = host.locked_options.get(key);
        let gv = guest.locked_options.get(key);
        if hv != gv {
            diffs.push(CompatDiffField {
                field: format!("option:{key}"),
                host_value: hv
                    .map(OptionValueState::summary_tag)
                    .unwrap_or_else(|| "missing".to_owned()),
                guest_value: gv
                    .map(OptionValueState::summary_tag)
                    .unwrap_or_else(|| "missing".to_owned()),
            });
        }
    }

    CompatibilityReport {
        compatible: diffs.is_empty(),
        matched_profile_id,
        diff_fields: diffs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_distinguishes_missing_empty_and_default_states_and_rejects_mismatches() {
        let rom = b"NES\x1a\x01\x01\x00\x00";
        let a = SessionFingerprint::new_nes_fceumm(
            rom,
            "fceumm-2026",
            "NTSC",
            60_098,
            FieldPresenceDigest::Missing,
        );
        let mut b = a.clone();
        assert!(compare_fingerprints(&a, &b).compatible);

        b.init_sram_digest = FieldPresenceDigest::Empty;
        assert_ne!(a.canonical_digest(), b.canonical_digest());
        let rep = compare_fingerprints(&a, &b);
        assert!(!rep.compatible);
        assert_eq!(rep.diff_fields[0].field, "init_sram_digest");
        assert_eq!(rep.diff_fields[0].host_value, "missing");
        assert_eq!(rep.diff_fields[0].guest_value, "empty");

        let mut c = a.clone();
        c.locked_options.insert(
            "fceumm_overclocking".into(),
            OptionValueState::Default("disabled".into()),
        );
        let mut d = a.clone();
        d.locked_options.insert(
            "fceumm_overclocking".into(),
            OptionValueState::Explicit("disabled".into()),
        );
        assert_ne!(c.canonical_digest(), d.canonical_digest());
        assert!(!compare_fingerprints(&c, &d).compatible);

        let mut unsupported = a.clone();
        unsupported.platform = "3ds".into();
        unsupported.core_id = "citra".into();
        assert!(!compare_fingerprints(&unsupported, &unsupported).compatible);
    }
}
