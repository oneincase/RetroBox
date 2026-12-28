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
        Self::for_profile(
            retrobox_domain::netplay::NES_FCEUMM_NETPLAY_PROFILE, content_bytes,
            core_version, region, fps_milli, init_sram_digest,
        )
    }

    pub fn for_profile(
        profile: retrobox_domain::netplay::NetplayProfile,
        content_bytes: &[u8],
        core_version: impl Into<String>,
        region: impl Into<String>,
        fps_milli: u32,
        init_sram_digest: FieldPresenceDigest,
    ) -> Self {
        Self {
            schema_version: FINGERPRINT_SCHEMA_VERSION,
            protocol_major: 1,
            platform: profile.platform.to_owned(),
            core_id: profile.core_stem.to_owned(),
            core_version: core_version.into(),
            single_file_content: true,
            content_sha256: sha256_bytes(content_bytes),
            content_size: content_bytes.len() as u64,
            region: region.into(),
            fps_milli,
            max_players: profile.max_players,
            controller_types: [1, 1, 0, 0],
            locked_options: BTreeMap::new(),
            bios_digest: FieldPresenceDigest::Missing,
            init_sram_digest,
        }
    }

    // Retain the original FBNeo wire keys so CPS peers stay compatible.
    fn arcade_keys(&self) -> (&'static str, &'static str) {
        if self.core_id == retrobox_domain::netplay::LAN_MAME_STEM {
            ("mame-set", "mame-options")
        } else {
            ("fbneo-set", "fbneo-options")
        }
    }

    pub fn bind_arcade_set(&mut self, set: &str, options: [u8; 32]) {
        let (game, settings) = self.arcade_keys();
        self.locked_options.insert(game.into(), OptionValueState::Explicit(set.into()));
        let digest = options.iter().map(|b| format!("{b:02x}")).collect();
        self.locked_options.insert(settings.into(), OptionValueState::Default(digest));
    }

    pub fn arcade_set(&self) -> Option<&str> {
        match self.locked_options.get(self.arcade_keys().0) {
            Some(OptionValueState::Explicit(set)) if self.platform == "arcade"
                && retrobox_domain::netplay::arcade_set_id(set) == Some(set.as_str()) => Some(set),
            _ => None,
        }
    }

    pub fn bind_arcade_files(&mut self, digest: Option<[u8; 32]>) {
        self.locked_options.remove("arcade-files-v1");
        if let Some(bytes) = digest {
            let hex = bytes.iter().map(|b| format!("{b:02x}")).collect();
            self.locked_options.insert("arcade-files-v1".into(), OptionValueState::Explicit(hex));
        }
    }

    pub fn arcade_files(&self) -> Option<&str> {
        match self.locked_options.get("arcade-files-v1") {
            Some(OptionValueState::Explicit(hex)) if self.platform == "arcade"
                && hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) => Some(hex),
            _ => None,
        }
    }

    pub fn arcade_route(&self) -> Option<retrobox_domain::netplay::ArcadeRoute> {
        use retrobox_domain::netplay::{ArcadeRoute, LAN_MAME_STEM};
        self.arcade_set()?;
        match (self.core_id.as_str(), &self.bios_digest) {
            (LAN_MAME_STEM, FieldPresenceDigest::Missing) => Some(ArcadeRoute::Mame),
            ("fbneo_libretro", FieldPresenceDigest::Present(_)) => Some(ArcadeRoute::NeoGeo),
            ("fbneo_libretro", FieldPresenceDigest::Missing) => Some(ArcadeRoute::FbNeo),
            _ => None,
        }
    }

    pub fn profile(&self) -> Option<retrobox_domain::netplay::NetplayProfile> {
        if self.platform == "arcade" {
            return Some(self.arcade_route()?.profile());
        }
        netplay_profile_for(&self.platform)
    }

    pub fn matches_arcade_state(&self, set: &str, options: [u8; 32], files: Option<[u8; 32]>) -> bool {
        let mut expected = self.clone();
        expected.bind_arcade_set(set, options);
        expected.bind_arcade_files(files);
        self.arcade_set() == expected.arcade_set()
            && self.locked_options == expected.locked_options
    }

    pub(crate) fn valid_arcade_profile(&self) -> bool {
        use retrobox_domain::netplay::{ArcadeRoute, LAN_FBNEO_BUILD, LAN_MAME_BUILD};
        let Some(set) = self.arcade_set() else { return false; };
        let Some(route) = self.arcade_route() else { return false; };
        let expected = if route == ArcadeRoute::Mame { LAN_MAME_BUILD } else { LAN_FBNEO_BUILD };
        self.core_version == expected && route.accepts(set, self.fps_milli)
            && self.region == "NTSC"
            && matches!(self.locked_options.get(self.arcade_keys().1),
                Some(OptionValueState::Default(digest)) if digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
            && self.locked_options.len() == 2 + usize::from(self.arcade_files().is_some())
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
    let profile = host.profile();
    let matched_profile_id = match profile {
        Some(p) if p.level != NetplayCompatLevel::L0Disabled
            && p.core_stem == host.core_id && p.max_players == host.max_players
            && (p.platform != "arcade" || (host.valid_arcade_profile() && guest.valid_arcade_profile()))
            && host.controller_types == [1, 1, 0, 0] => {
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
    fn experimental_sets_bind_core_measured_timing_and_canonical_driver() {
        use retrobox_domain::netplay::{ArcadeRoute, LAN_FBNEO_BUILD, LAN_MAME_BUILD};
        let mut fb = SessionFingerprint::for_profile(ArcadeRoute::FbNeo.profile(),
            b"archive", LAN_FBNEO_BUILD, "NTSC", 59_630, FieldPresenceDigest::Missing);
        let mut mame = SessionFingerprint::for_profile(ArcadeRoute::Mame.profile(),
            b"archive", LAN_MAME_BUILD, "NTSC", 59_633, FieldPresenceDigest::Missing);
        fb.bind_arcade_set("1944", [1; 32]);
        mame.bind_arcade_set("1944", [1; 32]);
        assert!(compare_fingerprints(&fb, &fb).compatible);
        assert!(compare_fingerprints(&mame, &mame).compatible);
        assert!(!compare_fingerprints(&fb, &mame).compatible);
        let mut other = mame.clone();
        other.fps_milli += 1;
        assert!(!compare_fingerprints(&mame, &other).compatible);
        for fps in [0, 29_999, 75_001, u32::MAX] {
            other.fps_milli = fps;
            assert!(!compare_fingerprints(&other, &other).compatible);
        }
        for invalid in ["", "A", "../other", "a/b", "a.b", "bios", "neogeo", &"a".repeat(65)] {
            fb.bind_arcade_set(invalid, [1; 32]);
            assert!(!compare_fingerprints(&fb, &fb).compatible);
        }
    }

    #[test]
    fn arcade_file_manifest_must_match_and_be_canonical() {
        use retrobox_domain::netplay::{ArcadeRoute, LAN_MAME_BUILD};
        let mut fp = SessionFingerprint::for_profile(ArcadeRoute::Mame.profile(),
            b"archive", LAN_MAME_BUILD, "NTSC", 60_000, FieldPresenceDigest::Missing);
        fp.bind_arcade_set("primrag2", [1;32]);
        let bare = fp.clone();
        fp.bind_arcade_files(Some([2;32]));
        assert!(compare_fingerprints(&fp, &fp).compatible);
        assert!(!compare_fingerprints(&bare,&fp).compatible);
        let mut other = fp.clone();
        other.bind_arcade_files(Some([3;32]));
        assert!(!compare_fingerprints(&fp,&other).compatible);
        for invalid in ["../private", &"X".repeat(64), &"0".repeat(65)] {
            other.locked_options.insert("arcade-files-v1".into(), OptionValueState::Explicit(invalid.into()));
            assert!(!compare_fingerprints(&other,&other).compatible);
        }
    }

    #[test]
    fn arcade_requires_verified_build_set_and_factory_dip() {
        let mut fp = SessionFingerprint::for_profile(netplay_profile_for("arcade").unwrap(),
            b"archive", retrobox_domain::netplay::LAN_FBNEO_BUILD, "NTSC", 59_630, FieldPresenceDigest::Missing);
        assert!(!compare_fingerprints(&fp, &fp).compatible);
        fp.bind_arcade_set("sf2", [1; 32]);
        assert!(compare_fingerprints(&fp, &fp).compatible);
        let mut other = fp.clone();
        other.bind_arcade_set("dino", [1; 32]);
        assert!(!compare_fingerprints(&fp, &other).compatible);
        other.bind_arcade_set("kof97", [1; 32]);
        assert!(!compare_fingerprints(&other, &other).compatible);
        other = fp.clone();
        other.core_version = "MAME".into();
        assert!(!compare_fingerprints(&other, &other).compatible);
        other = fp.clone();
        other.bind_arcade_set("sf2", [2; 32]);
        assert!(!compare_fingerprints(&fp, &other).compatible);
        fp.locked_options.remove("fbneo-options");
        assert!(!compare_fingerprints(&fp, &fp).compatible);
    }

    #[test]
    fn neo_geo_needs_matching_bios_and_mame_needs_its_own_build() {
        use retrobox_domain::netplay::{arcade_profile, LAN_FBNEO_BUILD, LAN_MAME_BUILD};
        let mut neo = SessionFingerprint::for_profile(arcade_profile("kof97").unwrap(),
            b"archive", LAN_FBNEO_BUILD, "NTSC", 59_180, FieldPresenceDigest::Missing);
        neo.bind_arcade_set("kof97", [1; 32]);
        assert!(!compare_fingerprints(&neo, &neo).compatible);
        neo.bios_digest = FieldPresenceDigest::Present([2; 32]);
        assert!(compare_fingerprints(&neo, &neo).compatible);
        let mut wrong = neo.clone();
        wrong.bios_digest = FieldPresenceDigest::Present([3; 32]);
        assert!(!compare_fingerprints(&neo, &wrong).compatible);
        let mut mame = SessionFingerprint::for_profile(arcade_profile("snowbros").unwrap(),
            b"archive", LAN_MAME_BUILD, "NTSC", 57_500, FieldPresenceDigest::Missing);
        mame.bind_arcade_set("snowbros", [1; 32]);
        assert!(compare_fingerprints(&mame, &mame).compatible);
        mame.core_version = LAN_FBNEO_BUILD.into();
        assert!(!compare_fingerprints(&mame, &mame).compatible);
    }

    #[test]
    fn cartridge_profiles_bind_platform_core_timing_and_seats() {
        for platform in ["nes", "snes", "megadrive", "pce", "atari2600"] {
            let profile = netplay_profile_for(platform).unwrap();
            let fp = SessionFingerprint::for_profile(
                profile, b"local", "test", "NTSC", 60_000, FieldPresenceDigest::Missing,
            );
            assert!(compare_fingerprints(&fp, &fp).compatible);
            let mut wrong = fp.clone();
            wrong.fps_milli = 50_000;
            assert!(!compare_fingerprints(&fp, &wrong).compatible);
            wrong = fp.clone();
            wrong.core_id = "different_libretro".into();
            assert!(!compare_fingerprints(&wrong, &wrong).compatible);
            wrong = fp.clone();
            wrong.max_players = 4;
            assert!(!compare_fingerprints(&wrong, &wrong).compatible);
        }
    }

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
