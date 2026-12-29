//! 局域网联机领域模型、会话隔离策略、本地采样缓冲与帧门控原语（LAN-A + 阻塞项状态机验证）。
//!
//! 保持纯函数与纯状态机边界：不依赖 Slint、音频/视频前端或真实网络传输实现。

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// 计算字节切片原始 SHA-256 摘要（供子进程状态与音视频帧一致性校验）。
pub fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

/// 单局允许的最大控制器端口数（与 Libretro `MAX_CONTROLLER_PORTS` 一致）。
pub const NETPLAY_PORTS: usize = 4;

/// 默认检查点间隔（逻辑帧）。
pub const DEFAULT_CHECKPOINT_INTERVAL: u32 = 60;

/// 会话运行策略：必须在解析任何单机存档路径或触发云同步前显式确定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionMode {
    Local,
    LanMatch(LanIsolationConfig),
}

impl SessionMode {
    pub fn is_lan_match(&self) -> bool {
        matches!(self, Self::LanMatch(_))
    }

    pub fn lan_config(&self) -> Option<&LanIsolationConfig> {
        match self {
            Self::LanMatch(cfg) => Some(cfg),
            Self::Local => None,
        }
    }
}

/// 联机独占临时根目录配置（禁止与单机个人存档、云同步目录或系统目录重叠）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanIsolationConfig {
    pub session_id: String,
    pub isolated_root: PathBuf,
    pub save_dir: PathBuf,
    pub system_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub warmup_frames: u32,
}

impl LanIsolationConfig {
    /// 在系统临时目录下构造独立且不随符号链接清理的联机沙盒目录。
    pub fn create_under_temp(session_id: &str, warmup_frames: u32) -> io::Result<Self> {
        Self::create_under(&std::env::temp_dir(), session_id, warmup_frames)
    }

    /// 在指定可写父目录下构造联机沙盒目录（Android 上用于避开 `/data/local/tmp`）。
    pub fn create_under(
        temp_base: &Path,
        session_id: &str,
        warmup_frames: u32,
    ) -> io::Result<Self> {
        let clean_id: String = session_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if clean_id.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty netplay session_id",
            ));
        }
        // A cancelled launch can still be unwinding while the next room starts.
        // Claim a new directory atomically; never remove another launch's files.
        static NEXT_ROOT: AtomicU64 = AtomicU64::new(1);
        let parent = temp_base.join("retrobox-lan-sessions");
        std::fs::create_dir_all(&parent)?;
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut b = std::fs::DirBuilder::new();
            b.mode(0o700);
            b
        };
        #[cfg(not(unix))]
        let builder = std::fs::DirBuilder::new();
        let isolated_root = loop {
            let id = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!("{clean_id}-{id}-{}", std::process::id()));
            match builder.create(&candidate) {
                Ok(()) => break candidate,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        };
        let save_dir = isolated_root.join("save");
        let system_dir = isolated_root.join("system");
        let cache_dir = isolated_root.join("cache");
        for dir in [&save_dir, &system_dir, &cache_dir] {
            if let Err(err) = builder.create(dir) {
                let _ = remove_dir_no_follow(&isolated_root);
                return Err(err);
            }
        }
        Ok(Self {
            session_id: clean_id,
            isolated_root,
            save_dir,
            system_dir,
            cache_dir,
            warmup_frames,
        })
    }

    /// 校验联机隔离目录绝不为空、不为相对路径、不含父目录回溯，且与个人目录/系统目录不重叠。
    pub fn validate_against(
        &self,
        personal_sram_dir: &Path,
        personal_core_saves_dir: &Path,
        personal_bios_dir: &Path,
    ) -> Result<(), String> {
        if self.session_id.trim().is_empty() {
            return Err("联机隔离会话缺少 session_id".to_owned());
        }
        for (label, p) in [
            ("isolated_root", &self.isolated_root),
            ("save_dir", &self.save_dir),
            ("system_dir", &self.system_dir),
            ("cache_dir", &self.cache_dir),
        ] {
            if p.as_os_str().is_empty() {
                return Err(format!("联机隔离目录 {label} 不能为空"));
            }
            if !p.is_absolute() {
                return Err(format!("联机隔离目录 {label} 必须为绝对路径"));
            }
            if p.components().any(|c| matches!(c, Component::ParentDir)) {
                return Err(format!("联机隔离目录 {label} 禁止包含 .."));
            }
            if std::fs::symlink_metadata(p)
                .ok()
                .is_some_and(|m| m.file_type().is_symlink())
            {
                return Err(format!("联机隔离目录 {label} 不能是符号链接"));
            }
        }
        if paths_overlap(&self.save_dir, &self.system_dir) {
            return Err("联机保存目录禁止与系统目录重叠".to_owned());
        }
        for (label, personal) in [
            ("个人 SRAM 目录", personal_sram_dir),
            ("个人核心存档目录", personal_core_saves_dir),
            ("个人 BIOS 目录", personal_bios_dir),
        ] {
            if paths_overlap(&self.isolated_root, personal)
                || paths_overlap(&self.save_dir, personal)
                || paths_overlap(&self.system_dir, personal)
            {
                return Err(format!("联机隔离路径与{label}存在重叠，已拒绝启动"));
            }
        }
        Ok(())
    }

    /// 仅清理本应用持有的隔离根目录（逐项检查并绝不跟随符号链接）。
    pub fn cleanup(&self) -> io::Result<()> {
        remove_dir_no_follow(&self.isolated_root)
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut cur = path.to_path_buf();
    let mut suffix = Vec::new();
    while !cur.exists() {
        let Some(name) = cur.file_name().map(ToOwned::to_owned) else {
            break;
        };
        suffix.push(name);
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent.to_path_buf();
    }
    let mut base = std::fs::canonicalize(&cur).unwrap_or(cur);
    for part in suffix.into_iter().rev() {
        base.push(part);
    }
    let mut out = PathBuf::new();
    for comp in base.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// 判断两个路径是否相等或互为祖先目录（先尝试规范化已存在前缀）。
pub fn paths_overlap(a: &Path, b: &Path) -> bool {
    let na = normalize_lexical(a);
    let nb = normalize_lexical(b);
    na == nb || na.starts_with(&nb) || nb.starts_with(&na)
}

/// 不跟随符号链接安全删除目录树。
pub fn remove_dir_no_follow(path: &Path) -> io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return std::fs::remove_file(path);
    }
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let child = entry.path();
        let child_meta = std::fs::symlink_metadata(&child)?;
        if child_meta.file_type().is_symlink() || !child_meta.is_dir() {
            std::fs::remove_file(&child)?;
        } else {
            remove_dir_no_follow(&child)?;
        }
    }
    std::fs::remove_dir(path)
}

/// 记录单机个人目录访问与恢复注入计数，用于在联机隔离测试中证明“零读取、零注入、零写入”。
#[derive(Debug, Default)]
pub struct PersonalAccessAudit {
    pub personal_sram_reads: AtomicU64,
    pub personal_slot_probes: AtomicU64,
    pub personal_scoped_flushes: AtomicU64,
    pub personal_scoped_restores: AtomicU64,
    pub sync_prechecks: AtomicU64,
    pub restore_state_injections: AtomicU64,
    pub restore_sram_injections: AtomicU64,
    pub personal_writes: AtomicU64,
    pub library_mutations: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PersonalAccessSnapshot {
    pub personal_sram_reads: u64,
    pub personal_slot_probes: u64,
    pub personal_scoped_flushes: u64,
    pub personal_scoped_restores: u64,
    pub sync_prechecks: u64,
    pub restore_state_injections: u64,
    pub restore_sram_injections: u64,
    pub personal_writes: u64,
    pub library_mutations: u64,
}

impl PersonalAccessAudit {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> PersonalAccessSnapshot {
        PersonalAccessSnapshot {
            personal_sram_reads: self.personal_sram_reads.load(Ordering::Acquire),
            personal_slot_probes: self.personal_slot_probes.load(Ordering::Acquire),
            personal_scoped_flushes: self.personal_scoped_flushes.load(Ordering::Acquire),
            personal_scoped_restores: self.personal_scoped_restores.load(Ordering::Acquire),
            sync_prechecks: self.sync_prechecks.load(Ordering::Acquire),
            restore_state_injections: self.restore_state_injections.load(Ordering::Acquire),
            restore_sram_injections: self.restore_sram_injections.load(Ordering::Acquire),
            personal_writes: self.personal_writes.load(Ordering::Acquire),
            library_mutations: self.library_mutations.load(Ordering::Acquire),
        }
    }

    pub fn is_clean(&self) -> bool {
        self.snapshot() == PersonalAccessSnapshot::default()
    }
}

/// 联机兼容等级：按实测证据分级放行，未知组合默认 L0 关闭。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NetplayCompatLevel {
    L0Disabled,
    L1Lockstep,
    L2Rollback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetplayProfile {
    pub platform: &'static str,
    pub core_stem: &'static str,
    pub library_name: &'static str,
    pub level: NetplayCompatLevel,
    pub max_players: u8,
    pub warmup_frames: u32,
    pub checkpoint_interval: u32,
    pub requires_isolated_save_dir: bool,
    pub allow_pointer: bool,
    pub allow_sensors: bool,
    pub allow_keyboard_callback: bool,
}

pub const NES_FCEUMM_NETPLAY_PROFILE: NetplayProfile = NetplayProfile {
    platform: "nes",
    core_stem: "fceumm_libretro",
    library_name: "FCEUmm",
    level: NetplayCompatLevel::L1Lockstep,
    max_players: 2,
    warmup_frames: 2,
    checkpoint_interval: DEFAULT_CHECKPOINT_INTERVAL,
    requires_isolated_save_dir: true,
    allow_pointer: false,
    allow_sensors: false,
    allow_keyboard_callback: false,
};

pub fn netplay_profile_for(platform: &str) -> Option<NetplayProfile> {
    match platform {
        "nes" => Some(NES_FCEUMM_NETPLAY_PROFILE),
        "arcade" => Some(NetplayProfile {
            platform: "arcade",
            core_stem: "fbneo_libretro",
            library_name: "FinalBurn Neo",
            ..NES_FCEUMM_NETPLAY_PROFILE
        }),
        "megadrive" => Some(NetplayProfile {
            platform: "megadrive",
            core_stem: "genesis_plus_gx_libretro",
            library_name: "Genesis Plus GX",
            ..NES_FCEUMM_NETPLAY_PROFILE
        }),
        "snes" => Some(NetplayProfile {
            platform: "snes",
            core_stem: "snes9x_libretro",
            library_name: "Snes9x",
            ..NES_FCEUMM_NETPLAY_PROFILE
        }),
        "pce" => Some(NetplayProfile {
            platform: "pce",
            core_stem: "mednafen_pce_libretro",
            library_name: "Beetle PCE",
            ..NES_FCEUMM_NETPLAY_PROFILE
        }),
        "atari2600" => Some(NetplayProfile {
            platform: "atari2600",
            core_stem: "stella2014_libretro",
            library_name: "Stella 2014",
            ..NES_FCEUMM_NETPLAY_PROFILE
        }),
        _ => None,
    }
}

/// Drivers are selected by the archive stem, not just the container type.
pub const LAN_CPS_SETS: &[&str] = &["sf2", "dino", "captcomm", "wof", "punisher", "sfa2", "ddsom"];
pub const LAN_FBNEO_BUILD: &str = "FinalBurn Neo@v1.0.0.03  GITb59dfea";

pub const LAN_NEO_GEO_SETS: &[&str] = &["mslug", "kof97", "mslug2", "samsho2", "kof98", "fatfury2"];
pub const LAN_MAME_SETS: &[&str] = &["snowbros", "ssriders", "gunbird", "gunbird2", "s1945ii", "s1945iii", "pbobble", "silkworm", "grdians", "mk2", "arabianm"];
pub const LAN_MAME_BUILD: &str = "MAME 2003-Plus@ 457f5c7";
pub const LAN_MAME_STEM: &str = "mame2003_plus_libretro";

/// Look up only in a background worker. Prefer a ZIP when both are present.
pub fn neo_geo_bios(rom: &std::path::Path) -> Option<PathBuf> {
    ["neogeo.zip", "neogeo.7z", "NEOGEO.ZIP", "NEOGEO.7Z"].iter()
        .map(|name| rom.with_file_name(name)).find(|p| p.is_file())
}

/// Archive names are driver IDs. Eligibility is decided by the isolated core.
pub fn lan_arcade_set(path: &std::path::Path) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    if !ext.eq_ignore_ascii_case("zip") && !ext.eq_ignore_ascii_case("7z") {
        return None;
    }
    let set = path.file_stem()?.to_str()?.to_ascii_lowercase();
    arcade_set_id(&set)?;
    if !cfg!(target_os = "macos") && LAN_MAME_SETS.contains(&set.as_str()) && ext.eq_ignore_ascii_case("7z") {
        return None;
    }
    Some(set)
}

pub fn arcade_set_id(stem: &str) -> Option<&str> {
    (stem.len() <= 64 && stem.as_bytes().first()?.is_ascii_alphanumeric()
        && stem.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
        && !matches!(stem, "neogeo" | "bios" | "pgm" | "qsound" | "qsound_hle" | "cps3"))
        .then_some(stem)
}

pub fn arcade_fps_milli(set: &str) -> Option<u32> {
    match arcade_set_id(set)? {
        "snowbros" => Some(57_500),
        "mk2" => Some(53_205),
        "gunbird" => Some(59_300),
        id if LAN_MAME_SETS.contains(&id) => Some(60_000),
        id if LAN_NEO_GEO_SETS.contains(&id) => Some(59_180),
        id if LAN_CPS_SETS.contains(&id) => Some(59_630),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArcadeRoute {
    FbNeo,
    NeoGeo,
    Mame,
}

impl ArcadeRoute {
    pub fn preferred(set: &str) -> Self {
        if LAN_MAME_SETS.contains(&set) {
            Self::Mame
        } else if LAN_NEO_GEO_SETS.contains(&set) {
            Self::NeoGeo
        } else {
            Self::FbNeo
        }
    }

    pub fn profile(self) -> NetplayProfile {
        let mut profile = netplay_profile_for("arcade").expect("arcade profile");
        if self == Self::Mame {
            profile.core_stem = LAN_MAME_STEM;
            profile.library_name = "MAME 2003-Plus";
        }
        profile
    }

    pub fn accepts(self, set: &str, fps: u32) -> bool {
        arcade_set_id(set).is_some() && match arcade_fps_milli(set) {
            Some(expected) => self == Self::preferred(set) && fps == expected,
            None => (30_000..=75_000).contains(&fps),
        }
    }

    pub fn label(self, set: &str) -> &'static str {
        match (self, arcade_fps_milli(set).is_some()) {
            (Self::Mame, true) => "MAME 2003-Plus",
            (Self::NeoGeo, true) => "FBNeo · Neo Geo",
            (Self::FbNeo, true) => "FBNeo · CPS1 / CPS2",
            (Self::Mame, false) => "MAME 2003-Plus · 实验性",
            (Self::NeoGeo, false) => "FBNeo · Neo Geo · 实验性",
            (Self::FbNeo, false) => "FBNeo · 实验性",
        }
    }
}

pub fn arcade_label(set: &str) -> &'static str {
    ArcadeRoute::preferred(set).label(set)
}

pub fn arcade_profile(set: &str) -> Option<NetplayProfile> {
    Some(ArcadeRoute::preferred(arcade_set_id(set)?).profile())
}

pub fn isolated_arcade_path(iso: &LanIsolationConfig, rom: &std::path::Path) -> Option<PathBuf> {
    let set = lan_arcade_set(rom)?;
    let ext = rom.extension()?.to_str()?.to_ascii_lowercase();
    Some(iso.cache_dir.join("arcade").join(format!("{set}.{ext}")))
}

pub fn lan_game_profile(path: &std::path::Path) -> Option<NetplayProfile> {
    if let Some(set) = lan_arcade_set(path) {
        return arcade_profile(&set);
    }
    cartridge_profile(path)
}

/// Use the same extension mapping as the library. A disc or archive is never a LAN cartridge.
pub fn cartridge_profile(path: &std::path::Path) -> Option<NetplayProfile> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(extension.as_str(), "nes" | "unf" | "unif" | "sfc" | "smc" | "md" | "gen" | "pce" | "a26") {
        return None;
    }
    let platform = crate::platform::profile_for_extension(&extension)?;
    let profile = netplay_profile_for(platform.id)?;
    (profile.core_stem == platform.default_core_stem).then_some(profile)
}

/// 标准化单端口 10 字节控制器输入（独立于本地键盘/手柄映射与 UI 类型）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetplayPortInput {
    pub buttons: u16,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
}

impl NetplayPortInput {
    pub const WIRE_BYTES: usize = 10;

    pub fn from_buttons(buttons: u16) -> Self {
        Self {
            buttons,
            ..Default::default()
        }
    }

    pub fn encode_le(self) -> [u8; Self::WIRE_BYTES] {
        let mut out = [0u8; Self::WIRE_BYTES];
        out[0..2].copy_from_slice(&self.buttons.to_le_bytes());
        out[2..4].copy_from_slice(&self.lx.to_le_bytes());
        out[4..6].copy_from_slice(&self.ly.to_le_bytes());
        out[6..8].copy_from_slice(&self.rx.to_le_bytes());
        out[8..10].copy_from_slice(&self.ry.to_le_bytes());
        out
    }

    pub fn decode_le(raw: &[u8; Self::WIRE_BYTES]) -> Self {
        Self {
            buttons: u16::from_le_bytes([raw[0], raw[1]]),
            lx: i16::from_le_bytes([raw[2], raw[3]]),
            ly: i16::from_le_bytes([raw[4], raw[5]]),
            rx: i16::from_le_bytes([raw[6], raw[7]]),
            ry: i16::from_le_bytes([raw[8], raw[9]]),
        }
    }
}

/// 滚动确定性输入链哈希：`H[F] = SHA256(H[F-1] || frame_le || epoch_le || 4x10B ports)`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputChainHasher {
    current: [u8; 32],
}

impl InputChainHasher {
    pub fn new(rom_sha256_hex: &str, epoch: u64) -> Self {
        let mut h = Sha256::new();
        h.update(b"retrobox-netplay-chain-v1:");
        h.update(rom_sha256_hex.as_bytes());
        h.update(b":");
        h.update(epoch.to_le_bytes());
        Self {
            current: h.finalize().into(),
        }
    }

    pub fn current_hash(&self) -> [u8; 32] {
        self.current
    }

    pub fn advance(
        &mut self,
        frame: u64,
        epoch: u64,
        ports: &[NetplayPortInput; NETPLAY_PORTS],
    ) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(self.current);
        h.update(frame.to_le_bytes());
        h.update(epoch.to_le_bytes());
        for p in ports {
            h.update(p.encode_le());
        }
        self.current = h.finalize().into();
        self.current
    }
}

/// 帧门控决策（供模拟器核心工作循环查询；不持有网络连接细节）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameGateDecision {
    Ready {
        frame: u64,
        input_epoch: u64,
        ports: [NetplayPortInput; NETPLAY_PORTS],
        auth_token: u64,
    },
    Waiting,
    Paused,
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutedDigestSnapshot {
    pub state_bytes: u32,
    pub state_sha256: [u8; 32],
    pub has_sram: bool,
    pub sram_bytes: u32,
    pub sram_sha256: [u8; 32],
    pub exec_count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameExecutedReport {
    pub frame: u64,
    pub input_epoch: u64,
    pub digest: Option<ExecutedDigestSnapshot>,
}

/// 模拟器侧消费的最小联机帧门控契约。
pub trait FrameGate: Send {
    fn poll_decision(&mut self) -> FrameGateDecision;
    fn on_frame_executed(&mut self, report: FrameExecutedReport);
    fn wants_checkpoint_digest(&self, _frame: u64, _input_epoch: u64) -> bool {
        false
    }
    fn is_state_mutation_allowed(&self) -> bool {
        false
    }
}

/// Retained executed frames for duplicate/conflict checks. Pending digests have separate storage.
pub const NETPLAY_HISTORY_FRAMES: usize = 600;

/// 单调采样锁存缓冲：
/// 1. 同一 `(epoch, target_frame)` 在等待 `Commit` 重试时绝不二次调用底层 `PortBuffer` 采样；
/// 2. 暂停或恢复切换代次时同时清空旧代次与未提交采样，并在 `B+1..=B+D`（或开局 `0..D`）输出中立填充。
#[derive(Debug, Default)]
pub struct LocalSampleBuffer {
    current_epoch: u64,
    fill_until_inclusive: Option<u64>,
    retired_before: u64,
    sampled: BTreeMap<(u64, u64), [NetplayPortInput; NETPLAY_PORTS]>,
}

impl LocalSampleBuffer {
    pub fn new(initial_epoch: u64, initial_delay: u32) -> Self {
        let fill_until_inclusive = initial_delay.checked_sub(1).map(u64::from);
        Self {
            current_epoch: initial_epoch,
            fill_until_inclusive,
            retired_before: 0,
            sampled: BTreeMap::new(),
        }
    }

    pub fn current_epoch(&self) -> u64 {
        self.current_epoch
    }

    pub fn is_neutral_fill(&self, target_frame: u64) -> bool {
        self.fill_until_inclusive
            .is_some_and(|last_fill| target_frame <= last_fill)
    }

    /// 获取目标帧 `target_frame` 在 `epoch` 的本地采样；若已采样过（等待重试）直接复用缓存。
    pub fn sample_once_for_target<F>(
        &mut self,
        epoch: u64,
        target_frame: u64,
        sampler: F,
    ) -> Option<[NetplayPortInput; NETPLAY_PORTS]>
    where
        F: FnOnce() -> [NetplayPortInput; NETPLAY_PORTS],
    {
        if epoch != self.current_epoch || target_frame < self.retired_before {
            return None;
        }
        if self.is_neutral_fill(target_frame) {
            return Some(*self.sampled.entry((epoch, target_frame)).or_insert_with(
                || [NetplayPortInput::default(); NETPLAY_PORTS],
            ));
        }
        if let Some(existing) = self.sampled.get(&(epoch, target_frame)) {
            return Some(*existing);
        }
        let fresh = sampler();
        self.sampled.insert((epoch, target_frame), fresh);
        Some(fresh)
    }

    /// 进入暂停屏障或以新代次恢复时：丢弃全部旧代次及超过 `committed_barrier_frame` 的未提交采样，
    /// 并设定 `B+1 ..= B+new_delay` 的中立填充窗口。
    pub fn reset_for_resume(
        &mut self,
        new_epoch: u64,
        committed_barrier_frame: Option<i64>,
        new_delay: u32,
    ) {
        self.sampled.retain(|&(epoch, frame), _| {
            epoch == new_epoch
                && committed_barrier_frame.is_some_and(|b| b >= 0 && frame <= b as u64)
        });
        self.current_epoch = new_epoch;
        self.retired_before = committed_barrier_frame.map_or(0, |b| b.saturating_add(1).max(0) as u64);
        self.fill_until_inclusive = if new_delay == 0 {
            None
        } else {
            let base = committed_barrier_frame.unwrap_or(-1);
            let last = base + i64::from(new_delay);
            (last >= 0).then_some(last as u64)
        };
    }

    /// 清除所有未提交旧代次采样（用于进入暂停屏障冻结采样前）。
    pub fn discard_uncommitted_after(&mut self, epoch: u64, barrier_frame: Option<i64>) {
        self.sampled.retain(|&(ep, frame), _| {
            ep < epoch || (ep == epoch && barrier_frame.is_some_and(|b| b >= 0 && frame <= b as u64))
        });
    }

    /// 已执行输入由提交历史负责去重。过期请求不能重新读取控制器。
    pub fn retire_executed(&mut self, epoch: u64, frame: u64) {
        if epoch == self.current_epoch {
            self.retired_before = self.retired_before.max(frame.saturating_add(1));
            while self.sampled.first_key_value().is_some_and(|(&(ep, f), _)| {
                (ep, f) < (epoch, self.retired_before)
            }) {
                self.sampled.pop_first();
            }
        }
    }

    pub fn cached_count(&self) -> usize {
        self.sampled.len()
    }
}

/// 联机运行态四个独立进度与一致性游标（解决设计审计阻塞项二）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockstepCursors {
    pub contiguous_committed_frame: i64,
    pub local_executed_frame: i64,
    pub cluster_min_executed_frame: i64,
    pub last_verified_digest_frame: i64,
}

impl Default for LockstepCursors {
    fn default() -> Self {
        Self {
            contiguous_committed_frame: -1,
            local_executed_frame: -1,
            cluster_min_executed_frame: -1,
            last_verified_digest_frame: -1,
        }
    }
}

/// 协议层锁步/暂停/准入纯状态机模型（用于 LAN-A 验证阻塞项 1–3 的时序与恢复契约）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PausePhase {
    Running,
    Pausing { barrier_frame: i64 },
    Paused { barrier_frame: i64 },
    Faulted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockstepPeerState {
    pub input_epoch: u64,
    pub delay_frames: u32,
    pub checkpoint_interval: u32,
    pub max_lead_frames: i64,
    pub cursors: LockstepCursors,
    pub phase: PausePhase,
    pub committed: BTreeMap<u64, (u64, [NetplayPortInput; NETPLAY_PORTS])>,
    pub pending_checkpoints: BTreeSet<(u64, u64)>,
    pub first_failed_checkpoint: Option<u64>,
    pub digest_deadline_exceeded: bool,
    pub last_liveness_ms: u64,
    pub auth_seq: u64,
}

impl LockstepPeerState {
    pub fn new(delay_frames: u32, checkpoint_interval: u32) -> Self {
        Self {
            input_epoch: 1,
            delay_frames,
            checkpoint_interval: checkpoint_interval.max(1),
            max_lead_frames: 2,
            cursors: LockstepCursors::default(),
            phase: PausePhase::Running,
            committed: BTreeMap::new(),
            pending_checkpoints: BTreeSet::new(),
            first_failed_checkpoint: None,
            digest_deadline_exceeded: false,
            last_liveness_ms: 0,
            auth_seq: 1,
        }
    }

    /// 接收房主提交的帧输入；拒绝旧代次或超过 `Pausing(B)` 边界的过期帧。
    pub fn on_commit(
        &mut self,
        epoch: u64,
        frame: u64,
        ports: [NetplayPortInput; NETPLAY_PORTS],
    ) -> bool {
        if self.phase == PausePhase::Faulted || self.first_failed_checkpoint.is_some() {
            return false;
        }
        if epoch < self.input_epoch {
            return false;
        }
        if let PausePhase::Pausing { barrier_frame } | PausePhase::Paused { barrier_frame } =
            self.phase
        {
            if epoch == self.input_epoch && (barrier_frame < 0 || frame as i64 > barrier_frame) {
                return false;
            }
        }
        if let Some((prev_ep, prev_ports)) = self.committed.get(&frame) {
            if *prev_ep == epoch && *prev_ports != ports {
                self.phase = PausePhase::Faulted;
                return false;
            }
            if *prev_ep >= epoch {
                return true;
            }
        }
        // A retired frame cannot become a fresh commit. Bound unsolicited future frames too.
        let next = self.cursors.local_executed_frame.saturating_add(1) as u64;
        if frame < next || frame >= next.saturating_add(NETPLAY_HISTORY_FRAMES as u64) {
            return false;
        }
        self.committed.insert(frame, (epoch, ports));
        while self
            .committed
            .contains_key(&((self.cursors.contiguous_committed_frame + 1) as u64))
        {
            self.cursors.contiguous_committed_frame += 1;
        }
        true
    }

    /// 仅更新集群最慢已执行游标（不修改 `last_verified_digest_frame`）。
    pub fn on_cluster_progress(&mut self, epoch: u64, min_executed_frame: i64) -> bool {
        if epoch != self.input_epoch {
            return false;
        }
        if min_executed_frame > self.cursors.cluster_min_executed_frame {
            self.cursors.cluster_min_executed_frame = min_executed_frame;
        }
        true
    }

    pub fn on_digest_ack(&mut self, epoch: u64, checkpoint_frame: u64) -> bool {
        if epoch > self.input_epoch {
            return false;
        }
        self.pending_checkpoints.remove(&(epoch, checkpoint_frame));
        if checkpoint_frame as i64 > self.cursors.last_verified_digest_frame {
            self.cursors.last_verified_digest_frame = checkpoint_frame as i64;
        }
        true
    }

    pub fn on_digest_mismatch(&mut self, checkpoint_frame: u64) {
        self.first_failed_checkpoint.get_or_insert(checkpoint_frame);
        self.phase = PausePhase::Faulted;
    }

    pub fn on_digest_timeout(&mut self) {
        self.digest_deadline_exceeded = true;
        self.phase = PausePhase::Faulted;
    }

    pub fn on_pause_at(&mut self, epoch: u64, barrier_frame: i64) {
        if epoch != self.input_epoch || self.phase == PausePhase::Faulted {
            return;
        }
        if barrier_frame < 0 || self.cursors.local_executed_frame >= barrier_frame {
            self.phase = PausePhase::Paused { barrier_frame };
        } else {
            self.phase = PausePhase::Pausing { barrier_frame };
        }
    }

    pub fn on_resume(
        &mut self,
        prev_epoch: u64,
        new_epoch: u64,
        barrier_frame: i64,
        new_delay: u32,
        sample_buf: &mut LocalSampleBuffer,
    ) -> bool {
        if new_epoch <= prev_epoch || prev_epoch != self.input_epoch {
            return false;
        }
        let PausePhase::Paused {
            barrier_frame: cur_b,
        } = self.phase
        else {
            return false;
        };
        if cur_b != barrier_frame {
            return false;
        }
        self.input_epoch = new_epoch;
        self.delay_frames = new_delay;
        self.phase = PausePhase::Running;
        sample_buf.reset_for_resume(new_epoch, Some(barrier_frame), new_delay);
        true
    }

    /// 正常 `Paused` 状态按连接存活判断掉线，不按运行期无帧进展超时。
    pub fn check_liveness(&mut self, now_ms: u64, liveness_timeout_ms: u64) -> bool {
        if matches!(self.phase, PausePhase::Paused { .. })
            && now_ms.saturating_sub(self.last_liveness_ms) <= liveness_timeout_ms
        {
            return true;
        }
        if now_ms.saturating_sub(self.last_liveness_ms) > liveness_timeout_ms {
            self.phase = PausePhase::Faulted;
            return false;
        }
        true
    }

    pub fn on_barrier_peer_disconnected(&mut self) {
        if matches!(self.phase, PausePhase::Pausing { .. }) {
            self.phase = PausePhase::Faulted;
        }
    }

    pub fn poll_next_decision(&mut self) -> FrameGateDecision {
        if self.phase == PausePhase::Faulted || self.first_failed_checkpoint.is_some() {
            return FrameGateDecision::End;
        }
        if let PausePhase::Paused { .. } = self.phase {
            return FrameGateDecision::Paused;
        }
        let next_frame = (self.cursors.local_executed_frame + 1) as u64;
        if let PausePhase::Pausing { barrier_frame } = self.phase {
            if barrier_frame < 0 || next_frame as i64 > barrier_frame {
                self.phase = PausePhase::Paused { barrier_frame };
                return FrameGateDecision::Paused;
            }
        }
        if next_frame as i64 > self.cursors.contiguous_committed_frame {
            return FrameGateDecision::Waiting;
        }
        if next_frame as i64 > self.cursors.cluster_min_executed_frame + self.max_lead_frames {
            return FrameGateDecision::Waiting;
        }
        let Some(&(epoch, ports)) = self.committed.get(&next_frame) else {
            return FrameGateDecision::Waiting;
        };
        if epoch != self.input_epoch {
            return FrameGateDecision::Waiting;
        }
        let token = self.auth_seq;
        self.auth_seq = self.auth_seq.wrapping_add(1).max(1);
        FrameGateDecision::Ready {
            frame: next_frame,
            input_epoch: epoch,
            ports,
            auth_token: token,
        }
    }

    pub fn mark_executed(&mut self, frame: u64, epoch: u64) {
        if frame as i64 > self.cursors.local_executed_frame {
            self.cursors.local_executed_frame = frame as i64;
            let first = frame.saturating_add(1).saturating_sub(NETPLAY_HISTORY_FRAMES as u64);
            while self.committed.first_key_value().is_some_and(|(&f, _)| f < first) {
                self.committed.pop_first();
            }
        }
        let interval = u64::from(self.checkpoint_interval);
        if (frame + 1).is_multiple_of(interval) {
            self.pending_checkpoints.insert((epoch, frame));
        }
        if let PausePhase::Pausing { barrier_frame } = self.phase {
            if barrier_frame < 0 || self.cursors.local_executed_frame >= barrier_frame {
                self.phase = PausePhase::Paused { barrier_frame };
            }
        }
    }
}

/// 阻塞项一：房主准入状态（区分一次性邀请入房与免邀请连接编号审批，双向准入前禁止交换兼容性）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmissionStage {
    Authenticating,
    Checking,
    Rejected(&'static str),
}

#[derive(Clone, Debug)]
pub struct HostAdmissionGate {
    room_id: [u8; 16],
    valid_invites: BTreeSet<[u8; 16]>,
    revoked_invites: BTreeSet<[u8; 16]>,
    used_invites: BTreeSet<[u8; 16]>,
    pending_connections: BTreeMap<u64, (String, u64)>,
    approved_connection: Option<u64>,
}

impl HostAdmissionGate {
    pub fn new(room_id: [u8; 16]) -> Self {
        Self {
            room_id,
            valid_invites: BTreeSet::new(),
            revoked_invites: BTreeSet::new(),
            used_invites: BTreeSet::new(),
            pending_connections: BTreeMap::new(),
            approved_connection: None,
        }
    }

    pub fn issue_invite(&mut self, token: [u8; 16]) {
        self.valid_invites.insert(token);
    }

    pub fn revoke_invite(&mut self, token: [u8; 16]) {
        self.valid_invites.remove(&token);
        self.revoked_invites.insert(token);
    }

    pub fn forget_expired_invite(&mut self, token: [u8; 16]) {
        self.valid_invites.remove(&token);
        self.revoked_invites.remove(&token);
        self.used_invites.remove(&token);
    }

    pub fn admit_with_invite(
        &mut self,
        room_id: [u8; 16],
        token: [u8; 16],
        expired: bool,
    ) -> AdmissionStage {
        if room_id != self.room_id {
            return AdmissionStage::Rejected("wrong-room");
        }
        if expired {
            return AdmissionStage::Rejected("expired");
        }
        if self.revoked_invites.contains(&token) {
            return AdmissionStage::Rejected("revoked");
        }
        if self.used_invites.contains(&token) {
            return AdmissionStage::Rejected("already-used");
        }
        if !self.valid_invites.remove(&token) {
            return AdmissionStage::Rejected("unknown-token");
        }
        self.used_invites.insert(token);
        AdmissionStage::Checking
    }

    pub fn submit_manual_request(&mut self, conn_id: u64, guest_name: &str, sas: u64) {
        self.pending_connections
            .insert(conn_id, (guest_name.to_owned(), sas));
    }

    pub fn forget_connection(&mut self, conn_id: u64) {
        self.pending_connections.remove(&conn_id);
        if self.approved_connection == Some(conn_id) {
            self.approved_connection = None;
        }
    }

    pub fn approve_connection(&mut self, conn_id: u64) -> bool {
        if !self.pending_connections.contains_key(&conn_id) {
            return false;
        }
        self.approved_connection = Some(conn_id);
        true
    }

    pub fn stage_for_connection(&self, conn_id: u64) -> AdmissionStage {
        if self.approved_connection == Some(conn_id) {
            AdmissionStage::Checking
        } else if self.pending_connections.contains_key(&conn_id) {
            AdmissionStage::Authenticating
        } else {
            AdmissionStage::Rejected("unrecognized-connection")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolation_config_rejects_missing_relative_symlink_and_overlapping_personal_dirs() {
        let root = std::env::temp_dir().join(format!("retrobox-iso-val-{}", std::process::id()));
        let _ = remove_dir_no_follow(&root);
        let personal_sram = root.join("sram");
        let personal_saves = root.join("core-saves");
        let personal_bios = root.join("bios");
        std::fs::create_dir_all(&personal_sram).unwrap();
        std::fs::create_dir_all(&personal_saves).unwrap();
        std::fs::create_dir_all(&personal_bios).unwrap();

        let empty = LanIsolationConfig {
            session_id: "s1".into(),
            isolated_root: PathBuf::new(),
            save_dir: root.join("lan/save"),
            system_dir: root.join("lan/sys"),
            cache_dir: root.join("lan/cache"),
            warmup_frames: 2,
        };
        assert!(empty
            .validate_against(&personal_sram, &personal_saves, &personal_bios)
            .is_err());

        let same_save_and_sys = LanIsolationConfig {
            session_id: "s2".into(),
            isolated_root: root.join("lan2"),
            save_dir: root.join("lan2/shared"),
            system_dir: root.join("lan2/shared"),
            cache_dir: root.join("lan2/cache"),
            warmup_frames: 2,
        };
        assert!(same_save_and_sys
            .validate_against(&personal_sram, &personal_saves, &personal_bios)
            .is_err());

        let overlaps_personal = LanIsolationConfig {
            session_id: "s3".into(),
            isolated_root: root.join("lan3"),
            save_dir: personal_saves.join("nes"),
            system_dir: root.join("lan3/sys"),
            cache_dir: root.join("lan3/cache"),
            warmup_frames: 2,
        };
        assert!(overlaps_personal
            .validate_against(&personal_sram, &personal_saves, &personal_bios)
            .is_err());

        let valid = LanIsolationConfig {
            session_id: "s4".into(),
            isolated_root: root.join("lan4"),
            save_dir: root.join("lan4/save"),
            system_dir: root.join("lan4/sys"),
            cache_dir: root.join("lan4/cache"),
            warmup_frames: 2,
        };
        assert!(valid
            .validate_against(&personal_sram, &personal_saves, &personal_bios)
            .is_ok());

        let _ = remove_dir_no_follow(&root);
    }

    #[test]
    fn overlapping_launches_with_same_name_own_separate_directories() {
        let old = LanIsolationConfig::create_under_temp("quick-rejoin", 2).unwrap();
        std::fs::write(old.save_dir.join("old"), b"old").unwrap();
        let next = LanIsolationConfig::create_under_temp("quick-rejoin", 2).unwrap();
        assert_ne!(old.isolated_root, next.isolated_root);
        assert!(old.save_dir.join("old").exists());
        std::fs::write(next.save_dir.join("next"), b"next").unwrap();
        old.cleanup().unwrap();
        assert!(next.save_dir.join("next").exists());
        next.cleanup().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_does_not_follow_symlinks_into_personal_directories() {
        let root = std::env::temp_dir().join(format!("retrobox-symlink-{}", std::process::id()));
        let _ = remove_dir_no_follow(&root);
        let personal = root.join("personal");
        std::fs::create_dir_all(&personal).unwrap();
        let sentinel = personal.join("keep.srm");
        std::fs::write(&sentinel, b"DO_NOT_DELETE").unwrap();

        let iso = LanIsolationConfig::create_under_temp("symlink-safe", 2).unwrap();
        std::os::unix::fs::symlink(&personal, iso.save_dir.join("escape")).unwrap();
        assert!(iso
            .validate_against(&personal, &personal, &personal)
            .is_ok());
        iso.cleanup().unwrap();
        assert!(!iso.isolated_root.exists());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"DO_NOT_DELETE");

        let _ = remove_dir_no_follow(&root);
    }

    #[test]
    fn local_sample_buffer_never_resamples_on_retry_and_clears_old_epochs_on_resume() {
        let mut buf = LocalSampleBuffer::new(1, 2);
        // Frames 0 and 1 are neutral fill for D=2; sampler is not consumed.
        let mut calls = 0usize;
        for f in 0..=1 {
            let ports = buf
                .sample_once_for_target(1, f, || {
                    calls += 1;
                    [NetplayPortInput::from_buttons(0x00FF); NETPLAY_PORTS]
                })
                .unwrap();
            assert_eq!(ports[0].buttons, 0);
        }
        assert_eq!(calls, 0);

        // Target frame 2 calls sampler once; retry on same (epoch=1, frame=2) reuses cached sample!
        let p2_first = buf
            .sample_once_for_target(1, 2, || {
                calls += 1;
                [NetplayPortInput::from_buttons(1 << 8); NETPLAY_PORTS]
            })
            .unwrap();
        let p2_retry = buf
            .sample_once_for_target(1, 2, || {
                calls += 1;
                [NetplayPortInput::from_buttons(1 << 3); NETPLAY_PORTS]
            })
            .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(p2_first, p2_retry);

        // Uncommitted sample for frame 101 in epoch 1 is cleared when resuming at barrier B=100, epoch=2, D=2.
        let _ = buf.sample_once_for_target(1, 101, || [NetplayPortInput::from_buttons(7); NETPLAY_PORTS]);
        buf.reset_for_resume(2, Some(100), 2);
        // Old epoch requests are rejected.
        assert!(buf.sample_once_for_target(1, 101, || [NetplayPortInput::default(); NETPLAY_PORTS]).is_none());
        // Neutral fill for B+1..=B+D (101, 102).
        for fill_f in 101..=102 {
            let p = buf
                .sample_once_for_target(2, fill_f, || {
                    calls += 1;
                    [NetplayPortInput::from_buttons(9); NETPLAY_PORTS]
                })
                .unwrap();
            assert_eq!(p[0].buttons, 0);
        }
        // First non-fill frame B+D+1 = 103 samples cleanly in new epoch 2.
        let p103 = buf
            .sample_once_for_target(2, 103, || {
                calls += 1;
                [NetplayPortInput::from_buttons(1 << 5); NETPLAY_PORTS]
            })
            .unwrap();
        assert_eq!(p103[0].buttons, 1 << 5);
    }

    #[test]
    fn blocker_1_admission_distinguishes_same_name_guests_and_blocks_reused_invites() {
        let mut host = HostAdmissionGate::new([7u8; 16]);
        let tok = [9u8; 16];
        host.issue_invite(tok);
        assert_eq!(
            host.admit_with_invite([7u8; 16], tok, true),
            AdmissionStage::Rejected("expired")
        );
        assert_eq!(
            host.admit_with_invite([7u8; 16], tok, false),
            AdmissionStage::Checking
        );
        // Single-use token cannot re-enter.
        assert_eq!(
            host.admit_with_invite([7u8; 16], tok, false),
            AdmissionStage::Rejected("already-used")
        );

        let rev_tok = [3u8; 16];
        host.issue_invite(rev_tok);
        host.revoke_invite(rev_tok);
        assert_eq!(
            host.admit_with_invite([7u8; 16], rev_tok, false),
            AdmissionStage::Rejected("revoked")
        );

        // Two guests with identical display name: only host-selected connection_id advances to Checking.
        host.submit_manual_request(101, "Alex", 0x1111);
        host.submit_manual_request(102, "Alex", 0x2222);
        assert!(host.approve_connection(102));
        assert_eq!(host.stage_for_connection(101), AdmissionStage::Authenticating);
        assert_eq!(host.stage_for_connection(102), AdmissionStage::Checking);
    }

    #[test]
    fn blocker_2_execution_progress_advances_independently_of_digest_across_checkpoints() {
        for d in 1..=4u32 {
            let mut peer = LockstepPeerState::new(d, 60);
            for f in 0..130u64 {
                assert!(peer.on_commit(1, f, [NetplayPortInput::from_buttons(f as u16); NETPLAY_PORTS]));
            }
            // Initially cluster_min_executed = -1, so frames 0, 1, 2 can run? Wait: -1 + 2 = 1 -> frames 0 and 1 run!
            let mut executed = 0u64;
            for _ in 0..2 {
                match peer.poll_next_decision() {
                    FrameGateDecision::Ready { frame, input_epoch, .. } => {
                        peer.mark_executed(frame, input_epoch);
                        executed += 1;
                    }
                    other => panic!("expected Ready at start (D={d}), got {other:?}"),
                }
            }
            assert_eq!(executed, 2);
            // Frame 2 must wait while cluster_min_executed is still -1 (lead cap = 2).
            assert_eq!(peer.poll_next_decision(), FrameGateDecision::Waiting);
            // Delayed Progress arrives WITHOUT any new Commit -> buffered committed frames resume!
            assert!(peer.on_cluster_progress(1, 0));
            assert!(matches!(peer.poll_next_decision(), FrameGateDecision::Ready { frame: 2, .. }));

            // Cross two 60-frame checkpoints without digest acks blocking execution.
            while peer.cursors.local_executed_frame < 125 {
                let min_adv = peer.cursors.local_executed_frame - 1;
                peer.on_cluster_progress(1, min_adv);
                match peer.poll_next_decision() {
                    FrameGateDecision::Ready { frame, input_epoch, .. } => {
                        assert!(frame as i64 <= peer.cursors.cluster_min_executed_frame + 2);
                        peer.mark_executed(frame, input_epoch);
                    }
                    FrameGateDecision::Waiting => {
                        peer.on_cluster_progress(1, peer.cursors.local_executed_frame);
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
            // Delayed Digest must NOT allow last_verified_digest_frame to claim execution progress!
            assert_eq!(peer.cursors.last_verified_digest_frame, -1);
            assert!(peer.pending_checkpoints.contains(&(1, 59)));
            assert!(peer.pending_checkpoints.contains(&(1, 119)));
            assert!(peer.on_digest_ack(1, 59));
            assert_eq!(peer.cursors.last_verified_digest_frame, 59);
            peer.on_digest_timeout();
            assert_eq!(peer.poll_next_decision(), FrameGateDecision::End);
        }
    }

    #[test]
    fn blocker_3_pausing_barrier_handles_reordering_epoch_delay_change_and_liveness() {
        // 1) PauseAt(100) arrives BEFORE Commit(100), plus delayed last frame B.
        let mut peer = LockstepPeerState::new(2, 60);
        let mut sample_buf = LocalSampleBuffer::new(1, 2);
        for f in 0..=98u64 {
            assert!(peer.on_commit(1, f, [NetplayPortInput::default(); NETPLAY_PORTS]));
            peer.on_cluster_progress(1, (f as i64) - 1);
            let FrameGateDecision::Ready { frame, input_epoch, .. } = peer.poll_next_decision() else {
                panic!("expected frame {f}");
            };
            peer.mark_executed(frame, input_epoch);
        }
        peer.on_pause_at(1, 100);
        assert_eq!(peer.phase, PausePhase::Pausing { barrier_frame: 100 });
        assert_eq!(peer.poll_next_decision(), FrameGateDecision::Waiting);
        // Late Commit(99) & delayed Commit(100) arrive out-of-order relative to PauseAt(100).
        assert!(peer.on_commit(1, 99, [NetplayPortInput::default(); NETPLAY_PORTS]));
        assert!(peer.on_commit(1, 100, [NetplayPortInput::from_buttons(1); NETPLAY_PORTS]));
        // Stale post-barrier commit > 100 in same epoch is rejected.
        assert!(!peer.on_commit(1, 101, [NetplayPortInput::default(); NETPLAY_PORTS]));
        peer.on_cluster_progress(1, 99);
        for f in 99..=100u64 {
            let FrameGateDecision::Ready { frame, input_epoch, .. } = peer.poll_next_decision() else {
                panic!("expected frame {f} during Pausing(100)");
            };
            peer.mark_executed(frame, input_epoch);
        }
        assert_eq!(peer.phase, PausePhase::Paused { barrier_frame: 100 });
        assert_eq!(peer.poll_next_decision(), FrameGateDecision::Paused);

        // 2) Normal pause > 10 seconds stays Paused while connection liveness heartbeat is fresh.
        peer.last_liveness_ms = 12_000;
        assert!(peer.check_liveness(14_000, 5_000));
        assert_eq!(peer.phase, PausePhase::Paused { barrier_frame: 100 });

        // 3) Resume changes D=2 -> D=3, bumps epoch=2, rejects stale epoch=1 input.
        assert!(peer.on_resume(1, 2, 100, 3, &mut sample_buf));
        assert!(!peer.on_commit(1, 101, [NetplayPortInput::from_buttons(0xFFFF); NETPLAY_PORTS]));
        assert!(sample_buf.is_neutral_fill(101));
        assert!(sample_buf.is_neutral_fill(103));
        assert!(!sample_buf.is_neutral_fill(104));

        // 4) Pause with no commits (B = -1) settles immediately.
        let mut at_start = LockstepPeerState::new(2, 60);
        at_start.on_pause_at(1, -1);
        assert_eq!(at_start.phase, PausePhase::Paused { barrier_frame: -1 });
        assert_eq!(at_start.poll_next_decision(), FrameGateDecision::Paused);

        // 5) Pause exactly at checkpoint frame settles pending checkpoint digest cleanly.
        let mut at_ckpt = LockstepPeerState::new(1, 60);
        for f in 0..=59u64 {
            assert!(at_ckpt.on_commit(1, f, [NetplayPortInput::default(); NETPLAY_PORTS]));
            at_ckpt.on_cluster_progress(1, (f as i64) - 1);
            let FrameGateDecision::Ready { frame, input_epoch, .. } = at_ckpt.poll_next_decision() else {
                panic!("expected frame {f}");
            };
            at_ckpt.mark_executed(frame, input_epoch);
        }
        at_ckpt.on_pause_at(1, 59);
        assert_eq!(at_ckpt.phase, PausePhase::Paused { barrier_frame: 59 });
        assert!(at_ckpt.pending_checkpoints.contains(&(1, 59)));
        assert!(at_ckpt.on_digest_ack(1, 59));
        assert_eq!(at_ckpt.cursors.last_verified_digest_frame, 59);

        // 6) Disconnect during Pausing(B) exits barrier cleanly without hanging.
        let mut disconnecting = LockstepPeerState::new(2, 60);
        disconnecting.on_pause_at(1, 50);
        disconnecting.on_barrier_peer_disconnected();
        assert_eq!(disconnecting.poll_next_decision(), FrameGateDecision::End);
    }
}
