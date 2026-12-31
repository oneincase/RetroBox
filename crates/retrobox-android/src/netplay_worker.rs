//! Android in-process LAN netplay worker, coordinator, game inspection, and UI formatting.
#![allow(dead_code)]

use retrobox_domain::netplay::{
    sha256_bytes, ArcadeRoute, ExecutedDigestSnapshot, LanIsolationConfig,
    NetplayPortInput, PersonalAccessAudit, NETPLAY_PORTS,
};
use retrobox_netplay::compat::SessionFingerprint;
use retrobox_netplay::invite::{format_fingerprint, parse_fingerprint, InviteError};
use retrobox_netplay::live::{LiveCommand, LiveMatchRunner, LiveStatusSnapshot};
use retrobox_netplay::qr::encode_qr_matrix;
use retrobox_netplay::session::SessionPhase;
use retrobox_netplay::timeline::OfflineTraceLog;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const UI_POLL_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug)]
pub struct AndroidLanSelectedGame {
    pub game_id: String,
    pub title: String,
    pub platform: String,
    pub ext: String,
    pub rom_path: PathBuf,
    pub rom_sha256_hex: String,
    pub fingerprint: SessionFingerprint,
    pub arcade_set: Option<String>,
    pub arcade_route: Option<ArcadeRoute>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardNetplayKind {
    Invite(String),
    EndpointPair { addr: String, fp: String },
    Raw(String),
}

pub fn unix_now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn next_arcade_core(game: &AndroidLanSelectedGame) -> &'static str {
    if game.platform != "arcade" {
        return "";
    }
    match game.fingerprint.arcade_route() {
        Some(ArcadeRoute::Mame) => "FBNeo",
        Some(ArcadeRoute::FbNeo | ArcadeRoute::NeoGeo) => "MAME",
        None => "",
    }
}

pub fn describe_invite_decode_error(raw: &str, err: InviteError) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "请先粘贴 Host 端生成的 rbnp1:... 邀请码（可点输入框右侧「粘贴」按钮）".into();
    }
    if !trimmed.starts_with("rbnp1:") && trimmed.contains('|') {
        return "检测到「IP:端口 | 指纹」直连信息，请切换「路径 B」或点击「粘贴」自动识别拆分"
            .into();
    }
    match err {
        InviteError::Expired => {
            "该一次性邀请码已过期，请在房主端点击「刷新一次性邀请」后重新复制".into()
        }
        InviteError::InvalidChecksum => {
            "邀请码校验失败（字符被截断或有误），请重新在房主端点击「复制邀请码」".into()
        }
        InviteError::DisallowedAddress => "邀请码内含非局域网地址，已按安全策略拒绝".into(),
        InviteError::UnsupportedVersion => "邀请码协议版本与当前应用不匹配".into(),
        InviteError::InvalidFormat => {
            "邀请码格式无效（必须完整复制以 rbnp1: 开头的一次性邀请串）".into()
        }
        other => format!("邀请码校验失败：{other}"),
    }
}

pub fn classify_clipboard_netplay_text(raw: &str) -> Option<ClipboardNetplayKind> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("rbnp1:") {
        let compact: String = trimmed.split_whitespace().collect();
        return Some(ClipboardNetplayKind::Invite(compact));
    }
    if let Some((left, right)) = trimmed.split_once('|') {
        let addr = left.trim();
        let fp = right.trim();
        if addr.parse::<SocketAddr>().is_ok() && parse_fingerprint(fp).is_ok() {
            return Some(ClipboardNetplayKind::EndpointPair {
                addr: addr.to_owned(),
                fp: fp.to_owned(),
            });
        }
    }
    Some(ClipboardNetplayKind::Raw(trimmed.to_owned()))
}

pub fn render_qr_rgba(text: &str) -> Option<(u32, u32, Vec<u8>)> {
    let (dim, dark) = encode_qr_matrix(text)?;
    let quiet = 4usize;
    let total = dim + quiet * 2;
    let scale = (220 / total).clamp(4, 10);
    let px = (total * scale) as u32;
    let mut slice = vec![255u8; (px as usize) * (px as usize) * 4];
    let stride = px as usize * 4;
    for my in 0..dim {
        for mx in 0..dim {
            if !dark[my * dim + mx] {
                continue;
            }
            let x0 = (mx + quiet) * scale;
            let y0 = (my + quiet) * scale;
            for py in y0..y0 + scale {
                let row = py * stride;
                for px_i in x0..x0 + scale {
                    let off = row + px_i * 4;
                    slice[off] = 17;
                    slice[off + 1] = 24;
                    slice[off + 2] = 39;
                    slice[off + 3] = 255;
                }
            }
        }
    }
    Some((px, px, slice))
}

#[cfg(target_os = "android")]
pub fn render_qr_slint_image(text: &str) -> Option<slint::Image> {
    let (w, h, rgba) = render_qr_rgba(text)?;
    Some(slint::Image::from_rgba8(
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&rgba, w, h),
    ))
}

pub fn phase_slug(phase: Option<SessionPhase>) -> &'static str {
    match phase {
        None | Some(SessionPhase::Idle) => "idle",
        Some(SessionPhase::Listening) => "listening",
        Some(SessionPhase::Connecting) => "connecting",
        Some(SessionPhase::Authenticating) => "authenticating",
        Some(SessionPhase::Checking) => "checking",
        Some(SessionPhase::Lobby) => "lobby",
        Some(SessionPhase::Preparing) => "preparing",
        Some(SessionPhase::Countdown) => "countdown",
        Some(SessionPhase::Running) => "running",
        Some(SessionPhase::Pausing { .. }) => "pausing",
        Some(SessionPhase::Paused { .. }) => "paused",
        Some(SessionPhase::Stalled) => "stalled",
        Some(SessionPhase::Desynced { .. }) => "desynced",
        Some(SessionPhase::Ending | SessionPhase::Closing) => "ended",
    }
}

pub fn arcade_local_inputs(ports: [NetplayPortInput; NETPLAY_PORTS]) -> [NetplayPortInput; NETPLAY_PORTS] {
    const ARCADE_BUTTONS: u16 = 0x0fff;
    let buttons = ports.iter().fold(0, |bits, port| bits | port.buttons) & ARCADE_BUTTONS;
    [NetplayPortInput::from_buttons(buttons); NETPLAY_PORTS]
}

pub fn android_lan_core_lib(
    profile: &retrobox_domain::netplay::NetplayProfile,
) -> Option<&'static str> {
    match profile.platform {
        "nes" => Some("libfceumm_libretro.so"),
        "snes" => Some("libsnes9x_libretro.so"),
        "megadrive" => Some("libgenesis_plus_gx_libretro.so"),
        "pce" => Some("libmednafen_pce_libretro.so"),
        "atari2600" => Some("libstella2014_libretro.so"),
        "arcade" if profile.library_name == retrobox_domain::netplay::LAN_MAME_BUILD => {
            Some("libmame2003_plus_libretro.so")
        }
        "arcade" => Some("libfbneo_libretro.so"),
        _ => None,
    }
}

pub fn android_unsupported_lan_game(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "zip" | "7z") {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("archive");
        return format!("仅支持可联机的街机游戏归档（FBNeo / MAME），{name} 不受支持或为非街机压缩包");
    }
    "当前局域网联机已开放并验证 NES、SNES、MD、PCE、Atari 2600 与街机（FBNeo/MAME）".into()
}

pub fn format_live_hud_banner(snap: &LiveStatusSnapshot, en: bool) -> Option<String> {
    if matches!(snap.phase, Some(SessionPhase::Desynced { .. })) {
        if snap.telemetry.initial_digest_mismatch {
            return Some(if en {
                "Initial state or SRAM mismatch. Check core builds and settings.".into()
            } else {
                "开局前核心状态或存档不一致，请核对核心版本和设置。".into()
            });
        }
        if snap.exported_trace_bytes.is_none() {
            return Some(if en {
                "Netplay desync detected — match frozen".into()
            } else {
                "检测到联机失步，已冻结局面".into()
            });
        }
        return Some(if en {
            "Netplay desync detected — frozen (.trace ready)".into()
        } else {
            "检测到联机失步，已冻结局面（可导出 .trace）".into()
        });
    }
    if snap.waiting_notice || matches!(snap.phase, Some(SessionPhase::Stalled)) {
        return Some(if en {
            "Waiting for peer frames…".into()
        } else {
            "正在等待对方帧数据…".into()
        });
    }
    if matches!(snap.phase, Some(SessionPhase::Paused { .. } | SessionPhase::Pausing { .. })) {
        return Some(if en {
            "Match paused across both peers".into()
        } else {
            "双方联机已同步暂停".into()
        });
    }
    if snap.stall_warning {
        return Some(if en {
            "High network wait (>2s); pause and increase Delay D".into()
        } else {
            "网络等待超过 2 秒，建议暂停后调高延迟 D".into()
        });
    }
    None
}

pub fn build_android_selected_game_meta(
    game_id: String,
    title: String,
    platform: &str,
    rom_path: &Path,
    rom_sha256_hex: String,
    fingerprint: SessionFingerprint,
) -> AndroidLanSelectedGame {
    let arcade_set = fingerprint.arcade_set().map(str::to_owned);
    let arcade_route = fingerprint.arcade_route();
    let ext = rom_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    AndroidLanSelectedGame {
        game_id,
        title,
        platform: platform.to_owned(),
        ext,
        rom_path: rom_path.to_path_buf(),
        rom_sha256_hex,
        fingerprint,
        arcade_set,
        arcade_route,
    }
}

pub fn sha256_file_hex(path: &Path) -> Result<(Vec<u8>, String), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("无法读取本地游戏文件：{e}"))?;
    let sum = sha256_bytes(&bytes);
    let mut hex = String::with_capacity(64);
    for b in sum {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok((bytes, hex))
}

pub fn lan_tmp_parent(root: &Path) -> PathBuf {
    root.join("lan-tmp")
}

pub fn personal_dirs_for_validation(root: &Path) -> [PathBuf; 3] {
    [
        root.join("saves"),
        root.join("core-saves"),
        root.join("bios"),
    ]
}

/// Manages active `LiveMatchRunner` lifecycle, throttled HUD snapshot reads (<= 4 Hz), and clean isolation cleanup.
pub struct AndroidNetplayCoordinator {
    runner: Option<LiveMatchRunner>,
    cached_snapshot: Option<LiveStatusSnapshot>,
    last_ui_poll: Instant,
    last_sent_underruns: u64,
    last_suppressed: bool,
    audit: Option<Arc<PersonalAccessAudit>>,
}

impl Default for AndroidNetplayCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl AndroidNetplayCoordinator {
    pub fn new() -> Self {
        Self {
            runner: None,
            cached_snapshot: None,
            last_ui_poll: Instant::now() - UI_POLL_INTERVAL,
            last_sent_underruns: 0,
            last_suppressed: false,
            audit: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.runner.is_some()
    }

    #[must_use]
    pub fn attach(
        &mut self,
        runner: LiveMatchRunner,
        initial: LiveStatusSnapshot,
        audit: Option<Arc<PersonalAccessAudit>>,
    ) -> Option<LiveMatchRunner> {
        let prev = self.take_runner_for_bg_shutdown();
        self.cached_snapshot = Some(initial);
        self.runner = Some(runner);
        self.last_ui_poll = Instant::now() - UI_POLL_INTERVAL;
        self.last_sent_underruns = 0;
        self.last_suppressed = false;
        self.audit = audit;
        prev
    }

    pub fn latest_snapshot(&self) -> Option<&LiveStatusSnapshot> {
        self.cached_snapshot.as_ref()
    }

    pub fn audit(&self) -> Option<&Arc<PersonalAccessAudit>> {
        self.audit.as_ref()
    }

    pub fn send(&self, cmd: LiveCommand) -> Result<(), &'static str> {
        let Some(runner) = self.runner.as_ref() else {
            return Err("no active netplay runner");
        };
        runner.send(cmd)
    }

    /// Pushes sampled local inputs non-blockingly and returns an updated UI snapshot at most 4 times/sec.
    pub fn tick_inputs(
        &mut self,
        platform: &str,
        raw_ports: [NetplayPortInput; NETPLAY_PORTS],
        suppressed: bool,
        underruns: u64,
    ) -> (Option<LiveStatusSnapshot>, bool) {
        let Some(runner) = self.runner.as_ref() else {
            return (None, false);
        };
        let suppressed_changed = suppressed != self.last_suppressed;
        self.last_suppressed = suppressed;
        let ports = if suppressed {
            [NetplayPortInput::default(); NETPLAY_PORTS]
        } else if platform == "arcade" {
            arcade_local_inputs(raw_ports)
        } else {
            raw_ports
        };
        let _ = runner.send(LiveCommand::SetLocalInputs { ports, suppressed });
        if underruns != self.last_sent_underruns {
            self.last_sent_underruns = underruns;
            let _ = runner.send(LiveCommand::UpdateAudioStats { underruns });
        }
        if self.last_ui_poll.elapsed() >= UI_POLL_INTERVAL {
            self.last_ui_poll = Instant::now();
            let snap = runner.snapshot();
            self.cached_snapshot = Some(snap.clone());
            return (Some(snap), suppressed_changed);
        }
        (None, suppressed_changed)
    }

    pub fn poll_snapshot_throttled(&mut self) -> Option<LiveStatusSnapshot> {
        let runner = self.runner.as_ref()?;
        if self.last_ui_poll.elapsed() < UI_POLL_INTERVAL {
            return None;
        }
        self.last_ui_poll = Instant::now();
        let snap = runner.snapshot();
        self.cached_snapshot = Some(snap.clone());
        Some(snap)
    }

    pub fn refresh_snapshot_now(&mut self) -> Option<LiveStatusSnapshot> {
        let snap = self.runner.as_ref()?.snapshot();
        self.last_ui_poll = Instant::now();
        self.cached_snapshot = Some(snap.clone());
        Some(snap)
    }

    pub fn export_desync_trace(&self, dest_dir: &Path) -> Result<Option<PathBuf>, String> {
        let Some(snap) = self
            .runner
            .as_ref()
            .map(LiveMatchRunner::snapshot)
            .or_else(|| self.cached_snapshot.clone())
        else {
            return Ok(None);
        };
        let Some(bytes) = snap.exported_trace_bytes.as_deref() else {
            return Ok(None);
        };
        OfflineTraceLog::decode(bytes).map_err(|e| format!("invalid trace payload: {e}"))?;
        std::fs::create_dir_all(dest_dir).map_err(|e| format!("create trace dir failed: {e}"))?;
        let out = dest_dir.join(format!("retrobox-desync-{}.trace", unix_now_s()));
        std::fs::write(&out, bytes).map_err(|e| format!("write trace failed: {e}"))?;
        Ok(Some(out))
    }

    pub fn take_runner_for_bg_shutdown(&mut self) -> Option<LiveMatchRunner> {
        self.cached_snapshot = None;
        self.audit = None;
        self.last_suppressed = false;
        self.last_sent_underruns = 0;
        self.runner.take()
    }

    pub fn shutdown(&mut self, reason: &str) {
        if let Some(runner) = self.take_runner_for_bg_shutdown() {
            runner.shutdown(reason);
        }
    }
}

impl Drop for AndroidNetplayCoordinator {
    fn drop(&mut self) {
        self.shutdown("android netplay coordinator dropped");
    }
}

pub fn format_cert_fp_short(fp: &[u8; 32]) -> String {
    format_fingerprint(fp)
}

#[cfg(target_os = "android")]
mod runtime_core {
    use super::*;
    use crate::android::session::Host;
    use crate::android::StartupWindow;
    use crate::graphics::FrameProcessor;
    use crate::library::{arcade_set_stem, is_known_bios_filename, valid_hash};
    use retrobox_domain::netplay::{
        arcade_fps_milli, lan_arcade_set, lan_game_profile, neo_geo_bios, FrameExecutedReport,
        FrameGate, FrameGateDecision, NetplayProfile, LAN_CPS_SETS, LAN_FBNEO_BUILD, LAN_MAME_BUILD,
    };
    use retrobox_emulator::libretro::{
        capture_arcade_load, core_lost, core_option_entries, reset_rumble, set_pgm_clock_frame,
        set_save_directory, set_system_directory, ControllerInput, LibretroCore,
        MAX_CONTROLLER_PORTS,
    };
    use retrobox_emulator::runtime::core_process::{arcade, md_digest};
    use retrobox_emulator::runtime::AudioOutput;
    use retrobox_netplay::compat::FieldPresenceDigest;
    use retrobox_netplay::live::{NetplayWorkerControl, WorkerFactory};
    use retrobox_netplay::session::NetplayFrameGate;
    use retrobox_video::graphics::Options as DisplayOptions;
    use slint::{Rgba8Pixel, SharedPixelBuffer, Weak};
    use std::fs;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{mpsc, Mutex};
    use std::thread::{self, JoinHandle};

    static INSPECT_LOCK: Mutex<()> = Mutex::new(());

    #[derive(Clone)]
    pub struct SpawnedAndroidMatchHandle {
        pub platform: String,
        pub isolation: LanIsolationConfig,
        pub starvation_events: Arc<AtomicU64>,
    }

    fn stage_android_arcade_tree(
        root: &Path,
        iso: &LanIsolationConfig,
        rom: &Path,
        hash_hint: Option<&str>,
    ) -> Result<(PathBuf, Option<tempfile::TempDir>), String> {
        let arcade_dir = root.join("arcade");
        let is_store = rom.starts_with(&arcade_dir);
        if !is_store {
            return Ok((rom.to_path_buf(), None));
        }
        let hash = hash_hint
            .map(str::to_owned)
            .or_else(|| {
                rom.parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .map(str::to_owned)
            })
            .ok_or("无效的街机归档目录")?;
        let staging = tempfile::Builder::new()
            .prefix("prestage-")
            .tempdir_in(&iso.isolated_root)
            .map_err(|e| format!("无法准备街机联机缓存: {e}"))?;
        let read_stem = |dir: &Path| {
            fs::read_to_string(dir.join("setname"))
                .or_else(|_| fs::read_to_string(dir.join("title")))
                .map(|s| arcade_set_stem(&s))
                .unwrap_or_else(|_| "arcade".to_owned())
        };
        if let Ok(entries) = fs::read_dir(&arcade_dir) {
            for entry in entries.flatten() {
                let entry_hash = entry.file_name().to_string_lossy().into_owned();
                if entry_hash == hash || !valid_hash(&entry_hash) {
                    continue;
                }
                if let Some((sib_rom, sib_ext)) =
                    crate::library::find_rom_in(&entry.path(), "arcade")
                {
                    let sib_stem = read_stem(&entry.path());
                    let dst = staging.path().join(format!("{sib_stem}.{sib_ext}"));
                    if !dst.exists() {
                        if fs::hard_link(&sib_rom, &dst).is_err() {
                            let _ = fs::copy(&sib_rom, &dst);
                        }
                    }
                    let sib_chd_dir = entry.path().join("chd");
                    if sib_chd_dir.is_dir() {
                        if let Ok(chds) = fs::read_dir(&sib_chd_dir) {
                            let dst_sub = staging.path().join(&sib_stem);
                            let _ = fs::create_dir_all(&dst_sub);
                            for chd in chds.flatten() {
                                let p = chd.path();
                                if p.is_file() {
                                    let dst_chd = dst_sub.join(chd.file_name());
                                    if !dst_chd.exists() && fs::hard_link(&p, &dst_chd).is_err() {
                                        let _ = fs::copy(&p, &dst_chd);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Ok(root_entries) = fs::read_dir(root) {
            for entry in root_entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let lower = fname.to_ascii_lowercase();
                if (lower.ends_with(".zip") || lower.ends_with(".7z"))
                    && is_known_bios_filename(fname)
                {
                    let bios_dst = staging.path().join(fname);
                    if !bios_dst.exists() && fs::hard_link(&path, &bios_dst).is_err() {
                        let _ = fs::copy(&path, &bios_dst);
                    }
                }
            }
        }
        let target_dir = arcade_dir.join(&hash);
        let target_stem = read_stem(&target_dir);
        let target_chd_dir = target_dir.join("chd");
        if target_chd_dir.is_dir() {
            if let Ok(chds) = fs::read_dir(&target_chd_dir) {
                let dst_sub = staging.path().join(&target_stem);
                let _ = fs::create_dir_all(&dst_sub);
                for chd in chds.flatten() {
                    let p = chd.path();
                    if p.is_file() {
                        let dst_chd = dst_sub.join(chd.file_name());
                        if !dst_chd.exists() && fs::hard_link(&p, &dst_chd).is_err() {
                            let _ = fs::copy(&p, &dst_chd);
                        }
                    }
                }
            }
        }
        let ext = rom.extension().and_then(|e| e.to_str()).unwrap_or("zip");
        let dst = staging.path().join(format!("{target_stem}.{ext}"));
        if fs::hard_link(rom, &dst).is_err() {
            fs::copy(rom, &dst).map_err(|e| format!("无法准备街机联机 ROM：{e}"))?;
        }
        Ok((dst, Some(staging)))
    }

    fn stage_for_isolated_session(
        root: &Path,
        iso: &LanIsolationConfig,
        rom: &Path,
        route: Option<ArcadeRoute>,
        extras: bool,
    ) -> Result<(PathBuf, Option<[u8; 32]>, Option<tempfile::TempDir>), String> {
        if let Some(route_val) = route {
            let (pre_src, _guard) = stage_android_arcade_tree(root, iso, rom, None)?;
            let (staged, files_digest) =
                arcade::stage(iso, &pre_src, route_val, extras).map_err(|e| e.to_string())?;
            return Ok((staged, files_digest, _guard));
        }
        let name = rom
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("rom.bin");
        let dst = iso.isolated_root.join(name);
        if !dst.exists() && fs::hard_link(rom, &dst).is_err() {
            fs::copy(rom, &dst).map_err(|e| format!("无法复制联机 ROM 到隔离区：{e}"))?;
        }
        Ok((dst, None, None))
    }

    fn compute_arcade_options_digest(identity: &str, set: &str) -> [u8; 32] {
        let mut entries = core_option_entries();
        entries.sort_by(|a, b| a.key.cmp(&b.key));
        let mut bytes = Vec::new();
        if identity == LAN_MAME_BUILD && arcade::mame_pgm(set) {
            bytes.extend_from_slice(b"pgm-calendar-frame-clock-v1");
        }
        for entry in entries {
            for value in [entry.key, entry.current_value] {
                bytes.extend_from_slice(&(value.len() as u64).to_le_bytes());
                bytes.extend_from_slice(value.as_bytes());
            }
        }
        sha256_bytes(&bytes)
    }

    fn arcade_bios_digest(
        iso: &LanIsolationConfig,
        rom: &Path,
        route: Option<ArcadeRoute>,
    ) -> Result<FieldPresenceDigest, String> {
        if route != Some(ArcadeRoute::NeoGeo) {
            return Ok(FieldPresenceDigest::Missing);
        }
        let staged =
            retrobox_domain::netplay::isolated_arcade_path(iso, rom).ok_or("未知街机游戏集")?;
        let bios = neo_geo_bios(&staged).ok_or("缺少 Neo Geo BIOS")?;
        let bytes = fs::read(bios).map_err(|e| format!("读取 Neo Geo BIOS 失败：{e}"))?;
        if bytes.is_empty() {
            return Err("Neo Geo BIOS 为空".into());
        }
        Ok(FieldPresenceDigest::Present(sha256_bytes(&bytes)))
    }

    pub fn inspect_android_lan_game_for_room(
        root: &Path,
        rom: &Path,
        bytes: &[u8],
        display_rom_path: &Path,
        required: Option<ArcadeRoute>,
        required_files: Option<bool>,
        en: bool,
    ) -> Result<SessionFingerprint, String> {
        let _guard = INSPECT_LOCK.lock().unwrap();
        let profile = lan_game_profile(display_rom_path)
            .or_else(|| lan_game_profile(rom))
            .ok_or_else(|| android_unsupported_lan_game(display_rom_path))?;
        let Some(set) = lan_arcade_set(display_rom_path).or_else(|| lan_arcade_set(rom)) else {
            return inspect_candidate(root, rom, bytes, profile, None, false, en);
        };
        let mut failures = Vec::new();
        let board = arcade::board_rom(&set);
        let candidates = if let Some(route) = required {
            if required_files.is_none() && route == ArcadeRoute::FbNeo && board == Some("neogeo") {
                vec![ArcadeRoute::FbNeo, ArcadeRoute::NeoGeo]
            } else {
                vec![route]
            }
        } else if arcade_fps_milli(&set).is_some() {
            vec![ArcadeRoute::preferred(&set)]
        } else {
            let mut routes = vec![ArcadeRoute::FbNeo];
            if board == Some("neogeo") || (board.is_none() && neo_geo_bios(rom).is_some()) {
                routes.push(ArcadeRoute::NeoGeo);
            }
            routes.push(ArcadeRoute::Mame);
            routes
        };
        for route in candidates {
            let mut error = None;
            for &extras in arcade::dependency_attempts(&set, route) {
                if required_files.is_some_and(|expected| expected != extras) {
                    continue;
                }
                match inspect_candidate(root, rom, bytes, route.profile(), Some(route), extras, en) {
                    Ok(fp) => return Ok(fp),
                    Err(e) => error = Some(e),
                }
            }
            let hint = arcade::dependency_hint(&set, route);
            let detail = error.as_deref().unwrap_or("本地核心与房主依赖配置不一致");
            failures.push(format!("{}{hint}：{detail}", route.label(&set)));
        }
        Err(format!("无法联机运行 {set}。{}", failures.join(" / ")))
    }

    fn inspect_candidate(
        root: &Path,
        rom: &Path,
        bytes: &[u8],
        profile: NetplayProfile,
        route: Option<ArcadeRoute>,
        extras: bool,
        en: bool,
    ) -> Result<SessionFingerprint, String> {
        let lan_parent = lan_tmp_parent(root);
        let tag = format!("inspect-{:016x}", rand::random::<u64>());
        let iso = LanIsolationConfig::create_under(&lan_parent, &tag, profile.warmup_frames)
            .map_err(|e| e.to_string())?;
        let [sram_dir, core_saves, bios_dir] = personal_dirs_for_validation(root);
        iso.validate_against(&sram_dir, &core_saves, &bios_dir)?;

        let result = (|| {
            let (staged_rom, files_digest, _prestage) =
                stage_for_isolated_session(root, &iso, rom, route, extras)?;
            let core_lib =
                android_lan_core_lib(&profile).ok_or("不支持的 Android 联机核心")?;
            let dom_profile =
                crate::platforms::domain_profile(profile.platform).ok_or("缺少平台档案")?;
            set_system_directory(&iso.system_dir)?;
            set_save_directory(&iso.save_dir)?;
            retrobox_emulator::libretro::set_core_language_english(en);
            let mut core = unsafe { LibretroCore::load(core_lib, dom_profile)? };
            let arcade_set = lan_arcade_set(&staged_rom);
            let mame = route == Some(ArcadeRoute::Mame);
            if let Some(set) = &arcade_set {
                let expected = if mame { LAN_MAME_BUILD } else { LAN_FBNEO_BUILD };
                if core.identity != expected {
                    return Err(format!("街机联机需要 {expected}，当前为 {}", core.identity));
                }
                if !mame && !LAN_CPS_SETS.contains(&set.as_str()) {
                    core.init_fbneo_netplay_clock()?;
                }
            }
            let pgm_clock = mame && arcade_set.as_deref().is_some_and(arcade::mame_pgm);
            if profile.platform == "arcade" {
                let (load_res, missing) =
                    capture_arcade_load(|| unsafe { core.load_rom_with_display(&staged_rom, DisplayOptions::default()) });
                if !missing.is_empty() && (load_res.is_err() || !unsafe { core.supports_save_state() })
                {
                    return Err(format!("游戏集缺少必要文件：{}", missing.join("、")));
                }
                load_res?;
                if pgm_clock {
                    core.install_pgm_netplay_clock()?;
                }
            } else {
                unsafe { core.load_rom_with_display(&staged_rom, DisplayOptions::default()) }?;
            }
            let supports_save = unsafe { core.supports_save_state() };
            let fps = core.av_info().map(|a| a.fps);
            let identity = core.identity.clone();
            let options_digest = arcade_set
                .as_deref()
                .map(|set| compute_arcade_options_digest(&identity, set));
            drop(core);

            if arcade_set.is_some() && !supports_save {
                return Err("街机核心无法初始化确定性存档状态，请检查游戏归档和 BIOS".into());
            }
            let fps = fps
                .filter(|f| arcade_set.is_some() || (59.0..=61.0).contains(f))
                .ok_or("当前联机仅支持已验证的 60 Hz 模式")?;
            let expected_name = profile.library_name;
            if identity.split('@').next() != Some(expected_name) {
                return Err(format!("需要 {expected_name}，当前核心为 {identity}"));
            }
            let fps_milli = if profile.platform == "nes" {
                60_098
            } else {
                (fps * 1000.0).round() as u32
            };
            let mut fingerprint = SessionFingerprint::for_profile(
                profile,
                bytes,
                identity,
                "NTSC",
                fps_milli,
                FieldPresenceDigest::Missing,
            );
            if let (Some(set), Some(options)) = (arcade_set, options_digest) {
                if !route.is_some_and(|r| r.accepts(&set, fps_milli)) {
                    return Err("街机核心或帧率不符合联机要求".into());
                }
                fingerprint.bios_digest = arcade_bios_digest(&iso, &staged_rom, route)?;
                fingerprint.bind_arcade_set(&set, options);
                fingerprint.bind_arcade_files(files_digest);
            }
            Ok(fingerprint)
        })();
        let _ = set_system_directory(root);
        let _ = iso.cleanup();
        result
    }

    enum WorkerCmd {
        Warmup {
            frames: u32,
            reply: mpsc::SyncSender<Result<ExecutedDigestSnapshot, String>>,
        },
        StartGated,
        SetPaused(bool),
        SetEpoch(u64),
        ClearPorts,
        Shutdown,
    }

    fn controller_inputs_from_netplay(ports: &[NetplayPortInput; NETPLAY_PORTS]) -> [ControllerInput; MAX_CONTROLLER_PORTS] {
        let mut out = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
        for (dst, src) in out.iter_mut().zip(ports.iter()) {
            dst.buttons = src.buttons;
            dst.lx = src.lx;
            dst.ly = src.ly;
            dst.rx = src.rx;
            dst.ry = src.ry;
        }
        out
    }

    fn compute_digest(
        core: &LibretroCore,
        platform: &str,
        md_irq: Option<u64>,
        exec_count: u64,
    ) -> Result<ExecutedDigestSnapshot, String> {
        let mut state = unsafe { core.serialize_state() }?;
        if platform == "megadrive" {
            md_digest::normalize(&mut state, &core.identity, md_irq)?;
        }
        let sram = unsafe { core.sram_snapshot() };
        let (has_sram, sram_bytes, sram_sha256) = match sram {
            Some(buf) if !buf.is_empty() => (true, buf.len() as u32, sha256_bytes(&buf)),
            _ => (false, 0, [0u8; 32]),
        };
        Ok(ExecutedDigestSnapshot {
            state_bytes: state.len() as u32,
            state_sha256: sha256_bytes(&state),
            has_sram,
            sram_bytes,
            sram_sha256,
            exec_count,
        })
    }

    pub struct AndroidInProcessWorker {
        tx: mpsc::Sender<WorkerCmd>,
        thread: Option<JoinHandle<()>>,
        gate: NetplayFrameGate,
        isolation: Option<LanIsolationConfig>,
        root: PathBuf,
        core_lost_flag: Arc<AtomicBool>,
        paused_flag: Arc<AtomicBool>,
        starvation_events: Arc<AtomicU64>,
        platform: String,
        publication: Option<Arc<Mutex<Option<SpawnedAndroidMatchHandle>>>>,
        start_failed: bool,
    }

    impl AndroidInProcessWorker {
        pub fn spawn(
            host: Arc<Host>,
            ui: Weak<StartupWindow>,
            game: AndroidLanSelectedGame,
            session_id: String,
            display: DisplayOptions,
            expected_fingerprint: Option<SessionFingerprint>,
            publication: Arc<Mutex<Option<SpawnedAndroidMatchHandle>>>,
            gate: NetplayFrameGate,
        ) -> Result<Self, String> {
            let profile = game
                .fingerprint
                .profile()
                .ok_or("不支持的联机游戏档案")?;
            let lan_parent = lan_tmp_parent(&host.root);
            let iso = LanIsolationConfig::create_under(&lan_parent, &session_id, profile.warmup_frames)
                .map_err(|e| format!("无法创建联机隔离目录：{e}"))?;
            let [sram_dir, core_saves, bios_dir] = personal_dirs_for_validation(&host.root);
            if let Err(e) = iso.validate_against(&sram_dir, &core_saves, &bios_dir) {
                let _ = iso.cleanup();
                return Err(e);
            }

            let (tx, rx) = mpsc::channel::<WorkerCmd>();
            let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);
            let core_lost_flag = Arc::new(AtomicBool::new(false));
            let paused_flag = Arc::new(AtomicBool::new(false));
            let starvation_events = Arc::new(AtomicU64::new(0));

            let iso_bg = iso.clone();
            let gate_bg = gate.clone();
            let host_bg = Arc::clone(&host);
            let lost_bg = Arc::clone(&core_lost_flag);
            let paused_bg = Arc::clone(&paused_flag);
            let starv_bg = Arc::clone(&starvation_events);
            let plat = game.platform.clone();

            let thread = thread::Builder::new()
                .name("retro-netplay-core".into())
                .spawn(move || {
                    let init_res = (|| -> Result<_, String> {
                        let route = game.arcade_route;
                        let extras = game.fingerprint.arcade_files().is_some();
                        let (staged_rom, staged_files, _prestage) = stage_for_isolated_session(
                            &host_bg.root,
                            &iso_bg,
                            &game.rom_path,
                            route,
                            extras,
                        )?;
                        let core_lib = android_lan_core_lib(&profile)
                            .ok_or("不支持的 Android 联机核心")?;
                        let dom_profile = crate::platforms::domain_profile(profile.platform)
                            .ok_or("缺少平台档案")?;
                        set_system_directory(&iso_bg.system_dir)?;
                        set_save_directory(&iso_bg.save_dir)?;
                        retrobox_emulator::libretro::set_core_language_english(
                            host_bg.is_english.load(Ordering::Acquire),
                        );
                        let mut core = unsafe { LibretroCore::load(core_lib, dom_profile)? };
                        let set_opt = lan_arcade_set(&staged_rom);
                        let mame = route == Some(ArcadeRoute::Mame);
                        if let Some(set) = &set_opt {
                            let expected = if mame { LAN_MAME_BUILD } else { LAN_FBNEO_BUILD };
                            if core.identity != expected {
                                return Err(format!("街机联机需要 {expected}，当前为 {}", core.identity));
                            }
                            if !mame && !LAN_CPS_SETS.contains(&set.as_str()) {
                                core.init_fbneo_netplay_clock()?;
                            }
                        }
                        let pgm_clock = mame && set_opt.as_deref().is_some_and(arcade::mame_pgm);
                        if profile.platform == "arcade" {
                            let (res, missing) = capture_arcade_load(|| unsafe {
                                core.load_rom_with_display(&staged_rom, display)
                            });
                            if !missing.is_empty()
                                && (res.is_err() || !unsafe { core.supports_save_state() })
                            {
                                return Err(format!("游戏集缺少必要文件：{}", missing.join("、")));
                            }
                            res?;
                            if pgm_clock {
                                core.install_pgm_netplay_clock()?;
                            }
                        } else {
                            unsafe { core.load_rom_with_display(&staged_rom, display) }?;
                        }
                        if let Some(expected) = &expected_fingerprint {
                            if let Some(set) = &set_opt {
                                if core.identity != expected.core_version {
                                    return Err(format!("街机核心不一致：{}", core.identity));
                                }
                                let actual_opts = compute_arcade_options_digest(&core.identity, set);
                                if !expected.matches_arcade_state(set, actual_opts, staged_files) {
                                    return Err("街机游戏集、依赖或设置与校验时不一致，请重新校验".into());
                                }
                            }
                        }
                        let md_irq = if profile.platform == "megadrive" {
                            let irq = core.md_irq_address();
                            let mut probe_state = unsafe { core.serialize_state() }?;
                            md_digest::normalize(&mut probe_state, &core.identity, irq)?;
                            irq
                        } else {
                            None
                        };
                        Ok((core, dom_profile.fallback_sample_rate, pgm_clock, md_irq, _prestage))
                    })();

                    let (core, fallback_sample_rate, pgm_clock, md_irq, _prestage) = match init_res {
                        Ok(v) => {
                            let _ = ready_tx.send(Ok(()));
                            v
                        }
                        Err(err) => {
                            lost_bg.store(true, Ordering::Release);
                            let _ = ready_tx.send(Err(err));
                            let _ = set_system_directory(&host_bg.root);
                            return;
                        }
                    };

                    let mut exec_count: u64 = 0;
                    let mut gated_started = false;
                    let mut frame_processor = FrameProcessor::default();
                    let pending = Arc::new(AtomicBool::new(false));
                    let av = core.av_info();
                    let target_fps = av.map_or(60.0, |a| a.fps.clamp(30.0, 120.0));
                    let badge = crate::platforms::display_badge(profile.platform, &game.ext);
                    let init_res_str = av
                        .filter(|a| a.base_width > 0 && a.base_height > 0)
                        .map(|a| format!("{}×{}", a.base_width, a.base_height))
                        .unwrap_or_default();
                    let mut audio: Option<AudioOutput> = None;
                    let mut last_vol = host_bg.audio_volume.load(Ordering::Acquire).min(100);
                    let mut last_muted = host_bg.audio_muted.load(Ordering::Acquire);
                    let mut last_display_rev = host_bg.display_rev.load(Ordering::Acquire);
                    let mut last_ctx_gen = crate::gles_presenter::context_gen();
                    let mut last_present_ts = Instant::now();
                    let mut cur_display = display;
                    let mut perf_since = Instant::now();
                    let perf_delivered = Arc::new(std::sync::atomic::AtomicU64::new(0));
                    let mut perf_prev_delivered = 0u64;
                    let mut prev_netplay_rgba: Option<(Arc<Vec<u8>>, u32, u32)> = None;
                    let mut netplay_scratch: Vec<u8> = Vec::new();
                    let mut netplay_pool: Vec<Arc<Vec<u8>>> = Vec::with_capacity(4);
                    let mut telemetry = crate::telemetry::SystemTelemetry::new();
                    let mut live_res = av.map_or((256, 224), |a| (a.base_width, a.base_height));
                    let mut next_deadline = Instant::now();

                    'worker: loop {
                        while let Ok(cmd) = rx.try_recv() {
                            match cmd {
                                WorkerCmd::Warmup { frames, reply } => {
                                    let res = (|| {
                                        let neutral = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
                                        core.set_inputs(&neutral);
                                        core.set_pointer(None);
                                        for _ in 0..frames {
                                            if gate_bg.is_ended() {
                                                return Err("netplay warmup cancelled".into());
                                            }
                                            if pgm_clock {
                                                set_pgm_clock_frame(exec_count);
                                            }
                                            exec_count = exec_count.saturating_add(1);
                                            let _ = unsafe { core.run_frame() };
                                        }
                                        compute_digest(&core, profile.platform, md_irq, exec_count)
                                    })();
                                    let _ = reply.send(res);
                                }
                                WorkerCmd::StartGated => {
                                    gated_started = true;
                                    next_deadline = Instant::now();
                                    let out = AudioOutput::new();
                                    out.set_netplay(true);
                                    out.set_volume(last_vol);
                                    out.set_muted(last_muted);
                                    audio = Some(out);
                                    let b = badge.to_owned();
                                    let r = init_res_str.clone();
                                    let near = !cur_display.linear;
                                    let _ = ui.upgrade_in_event_loop(move |w| {
                                        crate::android::reset_perf_hud(&w, &b, &r);
                                        w.set_running_nearest(near);
                                    });
                                }
                                WorkerCmd::SetPaused(p) => {
                                    paused_bg.store(p, Ordering::Release);
                                    if p {
                                        core.set_inputs(&[ControllerInput::default(); MAX_CONTROLLER_PORTS]);
                                        if let Some(a) = &audio {
                                            a.flush();
                                        }
                                    } else {
                                        next_deadline = Instant::now();
                                    }
                                }
                                WorkerCmd::SetEpoch(_) => {
                                    next_deadline = Instant::now();
                                }
                                WorkerCmd::ClearPorts => {
                                    core.set_inputs(&[ControllerInput::default(); MAX_CONTROLLER_PORTS]);
                                    core.set_pointer(None);
                                    reset_rumble();
                                }
                                WorkerCmd::Shutdown => break 'worker,
                            }
                        }

                        if gate_bg.is_ended() {
                            break 'worker;
                        }
                        if !gated_started {
                            match rx.recv_timeout(Duration::from_millis(5)) {
                                Ok(cmd) => {
                                    // Re-queue / handle cleanly via one-step match
                                    match cmd {
                                        WorkerCmd::Warmup { frames, reply } => {
                                            let res = (|| {
                                                let neutral = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
                                                core.set_inputs(&neutral);
                                                core.set_pointer(None);
                                                for _ in 0..frames {
                                                    if gate_bg.is_ended() {
                                                        return Err("netplay warmup cancelled".into());
                                                    }
                                                    if pgm_clock {
                                                        set_pgm_clock_frame(exec_count);
                                                    }
                                                    exec_count = exec_count.saturating_add(1);
                                                    let _ = unsafe { core.run_frame() };
                                                }
                                                compute_digest(&core, profile.platform, md_irq, exec_count)
                                            })();
                                            let _ = reply.send(res);
                                        }
                                        WorkerCmd::StartGated => {
                                            gated_started = true;
                                            next_deadline = Instant::now();
                                            let out = AudioOutput::new();
                                            out.set_netplay(true);
                                            out.set_volume(last_vol);
                                            out.set_muted(last_muted);
                                            audio = Some(out);
                                        }
                                        WorkerCmd::SetPaused(p) => {
                                            paused_bg.store(p, Ordering::Release);
                                        }
                                        WorkerCmd::SetEpoch(_) => {}
                                        WorkerCmd::ClearPorts => {
                                            core.set_inputs(&[ControllerInput::default(); MAX_CONTROLLER_PORTS]);
                                        }
                                        WorkerCmd::Shutdown => break 'worker,
                                    }
                                }
                                Err(mpsc::RecvTimeoutError::Timeout) => {}
                                Err(mpsc::RecvTimeoutError::Disconnected) => break 'worker,
                            }
                            continue;
                        }

                        if let Some(a) = &audio {
                            let want_vol = host_bg.audio_volume.load(Ordering::Acquire).min(100);
                            if want_vol != last_vol {
                                a.set_volume(want_vol);
                                last_vol = want_vol;
                            }
                            let want_muted = host_bg.audio_muted.load(Ordering::Acquire);
                            if want_muted != last_muted {
                                a.set_muted(want_muted);
                                last_muted = want_muted;
                            }
                            starv_bg.store(a.starvation_events(), Ordering::Release);
                        }

                        let mut g = gate_bg.clone();
                        match g.poll_decision() {
                            FrameGateDecision::End => break 'worker,
                            FrameGateDecision::Paused => {
                                core.set_inputs(&[ControllerInput::default(); MAX_CONTROLLER_PORTS]);
                                thread::sleep(Duration::from_millis(4));
                                next_deadline = Instant::now();
                            }
                            FrameGateDecision::Waiting => {
                                thread::sleep(Duration::from_millis(1));
                                if next_deadline.elapsed() > Duration::from_millis(40) {
                                    next_deadline = Instant::now();
                                }
                            }
                            FrameGateDecision::Ready {
                                frame,
                                input_epoch,
                                ports,
                                ..
                            } => {
                                let controllers = controller_inputs_from_netplay(&ports);
                                core.set_inputs(&controllers);
                                core.set_pointer(None);
                                if pgm_clock {
                                    set_pgm_clock_frame(exec_count);
                                }
                                exec_count = exec_count.saturating_add(1);
                                let (video_opt, chunk) = unsafe { core.run_frame() };
                                if core_lost() {
                                    lost_bg.store(true, Ordering::Release);
                                    break 'worker;
                                }
                                let digest = if g.wants_checkpoint_digest(frame, input_epoch) {
                                    match compute_digest(&core, profile.platform, md_irq, exec_count)
                                    {
                                        Ok(d) => Some(d),
                                        Err(e) => {
                                            eprintln!("[android-netplay] checkpoint digest error: {e}");
                                            lost_bg.store(true, Ordering::Release);
                                            break 'worker;
                                        }
                                    }
                                } else {
                                    None
                                };
                                g.on_frame_executed(FrameExecutedReport {
                                    frame,
                                    input_epoch,
                                    digest,
                                });

                                let sample_rate = core
                                    .av_info()
                                    .map_or(fallback_sample_rate, |a| a.sample_rate);
                                if let Some(a) = &audio {
                                    a.push(&chunk.samples, sample_rate);
                                    let pace_ns = a.pacing_offset_ns().clamp(-4_000_000, 4_000_000);
                                    let base_ns = (1_000_000_000.0 / target_fps) as i64;
                                    let step = Duration::from_nanos((base_ns + pace_ns).max(4_000_000) as u64);
                                    next_deadline += step;
                                } else {
                                    next_deadline += Duration::from_secs_f64(1.0 / target_fps);
                                }

                                if perf_since.elapsed() >= Duration::from_millis(500) {
                                    let now = Instant::now();
                                    let cur_delivered = perf_delivered.load(Ordering::Relaxed);
                                    if host_bg.perf_enabled.load(Ordering::Relaxed) {
                                        let fps = (cur_delivered - perf_prev_delivered) as f64
                                            / now.duration_since(perf_since).as_secs_f64();
                                        let tel = telemetry.sample_with(|| {
                                            crate::telemetry::poll_jni_perf(&host_bg.vm, &host_bg.activity)
                                        });
                                        let (tone, fps_text, res_text) = crate::platforms::format_perf_pill(
                                            fps,
                                            target_fps,
                                            1,
                                            live_res.0,
                                            live_res.1,
                                        );
                                        let _ = ui.upgrade_in_event_loop(move |w| {
                                            crate::android::apply_perf_hud(&w, tone, &fps_text, &res_text, &tel);
                                        });
                                    }
                                    perf_since = now;
                                    perf_prev_delivered = cur_delivered;
                                }

                                if let Some(vf) = video_opt {
                                    if netplay_scratch.is_empty() {
                                        if let Some(idx) = netplay_pool
                                            .iter()
                                            .position(|a| Arc::strong_count(a) == 1)
                                        {
                                            if let Ok(raw) = Arc::try_unwrap(netplay_pool.swap_remove(idx)) {
                                                netplay_scratch = raw;
                                            }
                                        }
                                    }
                                    let (rgba, w_raw, h_raw, rot) =
                                        retrobox_emulator::runtime::video_frame_into_rgba_buf(
                                            vf,
                                            &mut netplay_scratch,
                                        );
                                    if w_raw > 0 && h_raw > 0 {
                                        live_res = (w_raw, h_raw);
                                        let rev = host_bg.display_rev.load(Ordering::Acquire);
                                        let display_changed = rev != last_display_rev;
                                        let ctx_gen = crate::gles_presenter::context_gen();
                                        let ctx_changed = ctx_gen != last_ctx_gen;
                                        let unchanged = !display_changed
                                            && !ctx_changed
                                            && prev_netplay_rgba.as_ref().is_some_and(|(prev, pw, ph)| {
                                                *pw == w_raw
                                                    && *ph == h_raw
                                                    && retrobox_video::vulkan_frontend::frames_identical(
                                                        &rgba, prev,
                                                    )
                                            });
                                        if unchanged || pending.swap(true, Ordering::AcqRel) {
                                            netplay_scratch = rgba;
                                        } else {
                                            last_ctx_gen = ctx_gen;
                                            if display_changed {
                                                last_display_rev = rev;
                                                cur_display = host_bg
                                                    .display_profiles
                                                    .lock()
                                                    .unwrap()
                                                    .effective(&game.platform, &game.platform)
                                                    .normalize(false);
                                                frame_processor.reset();
                                            }
                                            let (avail_w, avail_h, ui_scale) =
                                                *host_bg.viewport_phys.lock().unwrap();
                                            let raw_aspect = core
                                                .av_info()
                                                .map_or(w_raw as f32 / h_raw.max(1) as f32, |a| a.aspect_ratio);
                                            let aspect = if rot % 2 == 1 && raw_aspect > 0.0 {
                                                1.0 / raw_aspect
                                            } else {
                                                raw_aspect
                                            };
                                            let rgba_arc = Arc::new(rgba);
                                            if netplay_pool.len() < 4 {
                                                netplay_pool.push(Arc::clone(&rgba_arc));
                                            }
                                            prev_netplay_rgba = Some((Arc::clone(&rgba_arc), w_raw, h_raw));
                                            let step_us = last_present_ts.elapsed().as_micros().clamp(1, 1_000_000) as u64;
                                            last_present_ts = Instant::now();
                                            let flag = Arc::clone(&pending);
                                            let delivered_cnt = Arc::clone(&perf_delivered);
                                            let upgrade_res = if crate::gles_presenter::available() {
                                                let (extra_cut_y, [disp_w, disp_h]) =
                                                    crate::graphics::mobile_viewport(
                                                        [w_raw, h_raw],
                                                        [avail_w, avail_h],
                                                        cur_display,
                                                        aspect,
                                                        1,
                                                        false,
                                                    );
                                                let dw_log = disp_w as f32 / ui_scale;
                                                let dh_log = disp_h as f32 / ui_scale;
                                                let gpu_rgba = Arc::clone(&rgba_arc);
                                                ui.upgrade_in_event_loop(move |w| {
                                                    crate::android::apply_game_frame_gpu_or_fallback(
                                                        &w,
                                                        &gpu_rgba,
                                                        [w_raw, h_raw],
                                                        [disp_w, disp_h],
                                                        cur_display,
                                                        1,
                                                        extra_cut_y,
                                                        step_us,
                                                        dw_log,
                                                        dh_log,
                                                    );
                                                    delivered_cnt.fetch_add(1, Ordering::Relaxed);
                                                    flag.store(false, Ordering::Release);
                                                })
                                            } else {
                                                let (out_rgba, tw, th, disp_w, disp_h, nearest, clip) =
                                                    frame_processor.process_for_mobile_clipped(
                                                        &rgba_arc,
                                                        w_raw,
                                                        h_raw,
                                                        [avail_w, avail_h],
                                                        aspect,
                                                        cur_display,
                                                        1,
                                                        false,
                                                        1,
                                                        false,
                                                    );
                                                let pixels =
                                                    SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                                                        out_rgba.as_slice(),
                                                        tw,
                                                        th,
                                                    );
                                                let dw_log = disp_w as f32 / ui_scale;
                                                let dh_log = disp_h as f32 / ui_scale;
                                                ui.upgrade_in_event_loop(move |w| {
                                                    crate::android::apply_game_frame_cpu(
                                                        &w, pixels, clip, dw_log, dh_log, nearest,
                                                    );
                                                    delivered_cnt.fetch_add(1, Ordering::Relaxed);
                                                    flag.store(false, Ordering::Release);
                                                })
                                            };
                                            if upgrade_res.is_err() {
                                                pending.store(false, Ordering::Release);
                                                break 'worker;
                                            }
                                        }
                                    }
                                }
                                let now = Instant::now();
                                if next_deadline > now {
                                    let sleep_for = next_deadline - now;
                                    if sleep_for > Duration::from_millis(2) {
                                        thread::sleep(sleep_for - Duration::from_millis(1));
                                    }
                                } else if now - next_deadline > Duration::from_millis(45) {
                                    next_deadline = now;
                                }
                            }
                        }
                    }

                    core.set_inputs(&[ControllerInput::default(); MAX_CONTROLLER_PORTS]);
                    reset_rumble();
                    drop(audio);
                    drop(core);
                    let _ = set_system_directory(&host_bg.root);
                })
                .map_err(|e| format!("无法创建联机模拟线程：{e}"))?;

            ready_rx
                .recv()
                .map_err(|_| "联机模拟线程异常退出".to_owned())??;

            Ok(Self {
                tx,
                thread: Some(thread),
                gate,
                isolation: Some(iso),
                root: host.root.clone(),
                core_lost_flag,
                paused_flag,
                starvation_events,
                platform: plat,
                publication: Some(publication),
                start_failed: false,
            })
        }
    }

    impl NetplayWorkerControl for AndroidInProcessWorker {
        fn warmup_and_initial_digest(
            &mut self,
            warmup_frames: u32,
        ) -> Result<ExecutedDigestSnapshot, String> {
            let (reply, rx) = mpsc::sync_channel(1);
            self.tx
                .send(WorkerCmd::Warmup {
                    frames: warmup_frames,
                    reply,
                })
                .map_err(|_| "netplay core thread closed".to_owned())?;
            rx.recv()
                .map_err(|_| "netplay warmup aborted".to_owned())?
        }

        fn start_gated(&mut self) {
            if self.tx.send(WorkerCmd::StartGated).is_err() {
                self.start_failed = true;
                return;
            }
            if let (Some(slot), Some(iso)) = (&self.publication, &self.isolation) {
                *slot.lock().unwrap() = Some(SpawnedAndroidMatchHandle {
                    platform: self.platform.clone(),
                    isolation: iso.clone(),
                    starvation_events: Arc::clone(&self.starvation_events),
                });
            }
        }

        fn core_lost(&self) -> bool {
            self.start_failed
                || self.core_lost_flag.load(Ordering::Acquire)
                || self.thread.as_ref().is_none_or(JoinHandle::is_finished)
        }

        fn set_paused(&mut self, paused: bool) {
            let _ = self.tx.send(WorkerCmd::SetPaused(paused));
        }

        fn set_epoch(&mut self, new_epoch: u64) {
            let _ = self.tx.send(WorkerCmd::SetEpoch(new_epoch));
        }

        fn clear_ports(&mut self) {
            let _ = self.tx.send(WorkerCmd::ClearPorts);
        }

        fn end_and_shutdown(&mut self) {
            self.gate.end();
            let _ = self.tx.send(WorkerCmd::Shutdown);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            if let Some(slot) = self.publication.take() {
                slot.lock().unwrap().take();
            }
            let _ = set_system_directory(&self.root);
            if let Some(iso) = self.isolation.take() {
                let _ = iso.cleanup();
            }
        }
    }

    impl Drop for AndroidInProcessWorker {
        fn drop(&mut self) {
            self.end_and_shutdown();
        }
    }

    pub fn android_worker_factory(
        host: Arc<Host>,
        ui: Weak<StartupWindow>,
        game: AndroidLanSelectedGame,
        session_prefix: String,
        display: DisplayOptions,
        expected_fingerprint: Option<SessionFingerprint>,
        publication: Arc<Mutex<Option<SpawnedAndroidMatchHandle>>>,
    ) -> WorkerFactory {
        let generation = AtomicU64::new(0);
        Box::new(move |gate| {
            let id = format!("{session_prefix}-{}", generation.fetch_add(1, Ordering::Relaxed) + 1);
            let w = AndroidInProcessWorker::spawn(
                Arc::clone(&host),
                ui.clone(),
                game.clone(),
                id,
                display,
                expected_fingerprint.clone(),
                Arc::clone(&publication),
                gate,
            )?;
            Ok(Box::new(w))
        })
    }
}

#[cfg(target_os = "android")]
pub use runtime_core::{
    android_worker_factory, inspect_android_lan_game_for_room, SpawnedAndroidMatchHandle,
};

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_domain::netplay::{netplay_profile_for, FrameGate, NetplayCompatLevel};
    use retrobox_netplay::compat::FieldPresenceDigest;
    use retrobox_netplay::invite::{OfflineInvite, RoomIdentity};
    use retrobox_netplay::live::{LiveGuestLaunchConfig, LiveHostLaunchConfig, NetplayWorkerControl, WorkerFactory};
    use retrobox_netplay::protocol::PauseReason;
    use retrobox_netplay::session::{GuestJoinMode, HostConfig, NetplayFrameGate};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Mutex;
    use std::thread::{self, JoinHandle};

    struct MockAndroidLanWorker {
        gate: NetplayFrameGate,
        isolation: Option<LanIsolationConfig>,
        stopped: Arc<AtomicBool>,
        epoch: Arc<AtomicU64>,
        paused: Arc<AtomicBool>,
        desync_at: Option<u64>,
        thread: Option<JoinHandle<()>>,
    }

    impl NetplayWorkerControl for MockAndroidLanWorker {
        fn warmup_and_initial_digest(
            &mut self,
            _warmup_frames: u32,
        ) -> Result<ExecutedDigestSnapshot, String> {
            Ok(ExecutedDigestSnapshot {
                state_bytes: 128,
                state_sha256: [0x11; 32],
                has_sram: false,
                sram_bytes: 0,
                sram_sha256: [0u8; 32],
                exec_count: 15,
            })
        }

        fn start_gated(&mut self) {
            let mut gate = self.gate.clone();
            let stopped = Arc::clone(&self.stopped);
            let desync_at = self.desync_at;
            self.thread = Some(
                thread::Builder::new()
                    .name("mock-android-netplay".into())
                    .spawn(move || {
                        let mut acc = 0u64;
                        while !stopped.load(Ordering::Acquire) && !gate.is_ended() {
                            match gate.poll_decision() {
                                retrobox_domain::netplay::FrameGateDecision::End => break,
                                retrobox_domain::netplay::FrameGateDecision::Paused
                                | retrobox_domain::netplay::FrameGateDecision::Waiting => {
                                    thread::sleep(Duration::from_millis(2));
                                }
                                retrobox_domain::netplay::FrameGateDecision::Ready {
                                    frame,
                                    input_epoch,
                                    ports,
                                    ..
                                } => {
                                    acc = acc.wrapping_add(u64::from(ports[0].buttons) + 1);
                                    let digest = if gate.wants_checkpoint_digest(frame, input_epoch) {
                                        let mut hash = sha256_bytes(&frame.to_le_bytes());
                                        if desync_at == Some(frame) {
                                            hash[0] ^= 0xFF;
                                        }
                                        Some(ExecutedDigestSnapshot {
                                            state_bytes: 128,
                                            state_sha256: hash,
                                            has_sram: false,
                                            sram_bytes: 0,
                                            sram_sha256: [0u8; 32],
                                            exec_count: frame + 1,
                                        })
                                    } else {
                                        None
                                    };
                                    gate.on_frame_executed(retrobox_domain::netplay::FrameExecutedReport {
                                        frame,
                                        input_epoch,
                                        digest,
                                    });
                                }
                            }
                        }
                    })
                    .unwrap(),
            );
        }

        fn set_paused(&mut self, paused: bool) {
            self.paused.store(paused, Ordering::Release);
        }

        fn set_epoch(&mut self, new_epoch: u64) {
            self.epoch.store(new_epoch, Ordering::Release);
        }

        fn clear_ports(&mut self) {}

        fn end_and_shutdown(&mut self) {
            self.stopped.store(true, Ordering::Release);
            self.gate.end();
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
            if let Some(iso) = self.isolation.take() {
                let _ = iso.cleanup();
            }
        }
    }

    impl Drop for MockAndroidLanWorker {
        fn drop(&mut self) {
            self.end_and_shutdown();
        }
    }

    #[test]
    fn helpers_cover_phases_clipboard_and_qr() {
        assert_eq!(phase_slug(None), "idle");
        assert_eq!(phase_slug(Some(SessionPhase::Running)), "running");
        assert_eq!(phase_slug(Some(SessionPhase::Ending)), "ended");
        assert!(render_qr_rgba("rbnp1:test").is_some());

        let fp = format_fingerprint(&[0x42; 32]);
        assert_eq!(
            classify_clipboard_netplay_text(&format!("192.168.1.9:50000 | {fp}")),
            Some(ClipboardNetplayKind::EndpointPair {
                addr: "192.168.1.9:50000".into(),
                fp,
            })
        );
        assert!(describe_invite_decode_error("", InviteError::InvalidFormat).contains("粘贴"));
        assert!(android_unsupported_lan_game(Path::new("/tmp/foo.gba")).contains("NES"));
        assert!(android_unsupported_lan_game(Path::new("/tmp/foo.zip")).contains("街机"));
    }

    #[test]
    fn android_lan_isolation_under_app_root_and_live_quic_loopback_work() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path();
        let [sram, core_saves, bios] = personal_dirs_for_validation(app_root);
        std::fs::create_dir_all(&sram).unwrap();
        std::fs::create_dir_all(&core_saves).unwrap();
        std::fs::create_dir_all(&bios).unwrap();

        let rom_bytes = b"NES\x1a\x02\x01\x00\x00\0\0\0\0\0\0\0\0";
        let fp = SessionFingerprint::new_nes_fceumm(
            rom_bytes,
            "FCEUmm@v1",
            "NTSC",
            60_098,
            FieldPresenceDigest::Missing,
        );
        assert_eq!(
            netplay_profile_for("nes").unwrap().level,
            NetplayCompatLevel::L1Lockstep
        );

        let id = RoomIdentity::generate_ephemeral().unwrap();
        let mut room_id = [0u8; 16];
        room_id[0] = 0x5A;

        let make_factory = |root: PathBuf, desync_at: Option<u64>, iso_log: Arc<Mutex<Vec<PathBuf>>>| -> WorkerFactory {
            let n = AtomicU64::new(0);
            Box::new(move |gate| {
                let tag = format!("android-test-{}", n.fetch_add(1, Ordering::Relaxed) + 1);
                let iso = LanIsolationConfig::create_under(&lan_tmp_parent(&root), &tag, 15)
                    .map_err(|e| e.to_string())?;
                let [s, c, b] = personal_dirs_for_validation(&root);
                iso.validate_against(&s, &c, &b)?;
                iso_log.lock().unwrap().push(iso.isolated_root.clone());
                Ok(Box::new(MockAndroidLanWorker {
                    gate,
                    isolation: Some(iso),
                    stopped: Arc::new(AtomicBool::new(false)),
                    epoch: Arc::new(AtomicU64::new(1)),
                    paused: Arc::new(AtomicBool::new(false)),
                    desync_at,
                    thread: None,
                }))
            })
        };

        let host_isos = Arc::new(Mutex::new(Vec::new()));
        let guest_isos = Arc::new(Mutex::new(Vec::new()));
        let (host_runner, _h_init) = LiveMatchRunner::start_host(
            LiveHostLaunchConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                identity: id.clone(),
                host_cfg: HostConfig {
                    host_name: "PixelHost".into(),
                    room_id,
                    host_cert_fingerprint: id.cert_fingerprint,
                    fingerprint: fp.clone(),
                    delay_frames: 1,
                    warmup_frames: 15,
                    checkpoint_interval: 10,
                    allow_manual_endpoints: true,
                    digest_timeout_ms: 4_000,
                    liveness_timeout_ms: 8_000,
                },
                rom_sha256_hex: "00".repeat(32),
                record_trace: true,
            },
            make_factory(app_root.to_path_buf(), None, Arc::clone(&host_isos)),
        )
        .unwrap();

        host_runner
            .send(LiveCommand::IssueInvite {
                seat_token: [0x77; 16],
                ttl_secs: 300,
            })
            .unwrap();

        let invite_code = (0..100)
            .find_map(|_| {
                let s = host_runner.snapshot();
                if s.last_invite_code.is_some() {
                    s.last_invite_code
                } else {
                    thread::sleep(Duration::from_millis(20));
                    None
                }
            })
            .expect("host invite code");
        let invite = OfflineInvite::decode_compact(&invite_code, unix_now_s()).unwrap();

        let (guest_runner, _) = LiveMatchRunner::start_guest(
            LiveGuestLaunchConfig {
                server_addr: invite.endpoint,
                expected_host_cert_fp: invite.host_cert_fingerprint,
                guest_name: "PhoneGuest".into(),
                join_mode: GuestJoinMode::OfflineInvite(invite),
                fingerprint: Some(fp),
                rom_sha256_hex: "00".repeat(32),
                record_trace: true,
            },
            make_factory(app_root.to_path_buf(), None, Arc::clone(&guest_isos)),
        )
        .unwrap();

        let mut host_coord = AndroidNetplayCoordinator::new();
        let h_init = host_runner.snapshot();
        let _ = host_coord.attach(host_runner, h_init, Some(Arc::new(PersonalAccessAudit::default())));
        let mut guest_coord = AndroidNetplayCoordinator::new();
        let g_init = guest_runner.snapshot();
        let _ = guest_coord.attach(guest_runner, g_init, Some(Arc::new(PersonalAccessAudit::default())));

        // Wait until both see Lobby
        for _ in 0..120 {
            let hs = host_coord.refresh_snapshot_now().unwrap();
            let gs = guest_coord.refresh_snapshot_now().unwrap();
            if hs.phase == Some(SessionPhase::Lobby) && gs.phase == Some(SessionPhase::Lobby) {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }

        host_coord.send(LiveCommand::SetReady(true)).unwrap();
        guest_coord.send(LiveCommand::SetReady(true)).unwrap();
        for _ in 0..80 {
            let hs = host_coord.refresh_snapshot_now().unwrap();
            if hs.seats.iter().filter(|s| s.ready).count() >= 2 {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        host_coord.send(LiveCommand::StartMatch).unwrap();

        let mut verified = false;
        for _ in 0..200 {
            let _ = host_coord.tick_inputs(
                "nes",
                [NetplayPortInput::from_buttons(1), NetplayPortInput::default(), NetplayPortInput::default(), NetplayPortInput::default()],
                false,
                0,
            );
            let _ = guest_coord.tick_inputs("nes", [NetplayPortInput::default(); NETPLAY_PORTS], false, 0);
            let hs = host_coord.refresh_snapshot_now().unwrap();
            if hs.phase == Some(SessionPhase::Running) && hs.telemetry.last_verified_digest_frame >= 9 {
                verified = true;
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(verified, "host & guest should reach Running and verify checkpoint digest");

        // Synchronized pause -> neutral suppressed inputs -> resume at epoch 2
        host_coord.send(LiveCommand::RequestPause(PauseReason::UserMenu)).unwrap();
        for _ in 0..80 {
            if matches!(host_coord.refresh_snapshot_now().unwrap().phase, Some(SessionPhase::Paused { .. })) {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        host_coord.send(LiveCommand::RequestResume { new_delay: 2 }).unwrap();
        for _ in 0..80 {
            let hs = host_coord.refresh_snapshot_now().unwrap();
            if hs.phase == Some(SessionPhase::Running) && hs.epoch == 2 && hs.delay_frames == 2 {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        let hs = host_coord.refresh_snapshot_now().unwrap();
        assert_eq!(hs.epoch, 2);
        assert_eq!(hs.delay_frames, 2);

        host_coord.shutdown("test complete");
        guest_coord.shutdown("test complete");

        // All isolated LAN dirs cleaned up without touching personal dirs
        for p in host_isos.lock().unwrap().iter().chain(guest_isos.lock().unwrap().iter()) {
            assert!(!p.exists(), "isolated dir should be removed on shutdown: {}", p.display());
            assert!(p.starts_with(lan_tmp_parent(app_root)));
        }
    }
}
