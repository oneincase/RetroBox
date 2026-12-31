//! LAN-C 桌面对局编排器（`LiveMatchRunner` <-> `Remote` 隔离工作子进程 <-> 主循环输入/UI 同步）。
//!
//! 设计约束：
//! - 严格遵守 `AGENTS.md` UI 线程纪律：所有 QUIC 收发、锁定步进协调、`WorkerDigest` 抓取与 `.trace` 写入均在后台或显式动作执行，Slint UI 仅以 `<= 4 Hz` 读取快照；
//! - 全程保持 `LanIsolationConfig` 沙盒目录隔离，局末与 `Rematch` / `Drop` 均安全清理隔离临时目录，不写入个人存档/元数据/云目录。

use retrobox_domain::netplay::{
    ArcadeRoute, lan_game_profile, ExecutedDigestSnapshot, LanIsolationConfig, NetplayPortInput,
    PersonalAccessAudit, NETPLAY_PORTS,
};
use retrobox_emulator::runtime::core_process::Remote;
use retrobox_emulator::runtime::Runtime;
use retrobox_netplay::compat::{FieldPresenceDigest, SessionFingerprint};
use retrobox_netplay::invite::detect_lan_ipv4;
use retrobox_netplay::live::{
    LiveCommand, LiveMatchRunner, LiveStatusSnapshot, NetplayWorkerControl, WorkerFactory,
};
use retrobox_netplay::session::{NetplayFrameGate, SessionPhase};
use retrobox_netplay::timeline::OfflineTraceLog;
use retrobox_video::graphics::Options as DisplayOptions;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const UI_POLL_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanBindInterface {
    pub label: String,
    pub ip: IpAddr,
}

#[cfg(unix)]
fn is_virtual_or_tunnel_iface(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("lo")
        || n.starts_with("utun")
        || n.starts_with("tun")
        || n.starts_with("tap")
        || n.starts_with("awdl")
        || n.starts_with("llw")
        || n.starts_with("anpi")
        || n.starts_with("bridge")
        || n.starts_with("docker")
        || n.starts_with("veth")
        || n.starts_with("vmnet")
        || n.starts_with("vboxnet")
        || n.starts_with("gif")
        || n.starts_with("stf")
        || n.starts_with("ap")
}

/// 枚举本机适合局域网联机的私网/回环网卡地址（仅筛选 `is_allowed_lan_ip`，不含公网或未指定地址）。
pub fn list_lan_bind_candidates() -> Vec<LanBindInterface> {
    #[cfg(not(unix))]
    let (phys, seen) = (Vec::<LanBindInterface>::new(), std::collections::BTreeSet::<IpAddr>::new());

    #[cfg(unix)]
    let (phys, seen) = {
        use retrobox_netplay::invite::is_allowed_lan_ip;
        use std::ffi::CStr;
        let mut phys = Vec::<LanBindInterface>::new();
        let mut seen = std::collections::BTreeSet::<IpAddr>::new();
        unsafe {
            let mut ptr: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut ptr) == 0 && !ptr.is_null() {
                let mut cur = ptr;
                while !cur.is_null() {
                    let ifa = &*cur;
                    let flags = ifa.ifa_flags as i32;
                    let is_up_running =
                        (flags & libc::IFF_UP) != 0 && (flags & libc::IFF_RUNNING) != 0;
                    if is_up_running && !ifa.ifa_addr.is_null() && !ifa.ifa_name.is_null() {
                        let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                        if !is_virtual_or_tunnel_iface(&name) {
                            let family = i32::from((*ifa.ifa_addr).sa_family);
                            let ip_opt = if family == libc::AF_INET {
                                let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                                Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(
                                    sa.sin_addr.s_addr,
                                ))))
                            } else if family == libc::AF_INET6 {
                                let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                                let addr = std::net::Ipv6Addr::from(sa.sin6_addr.s6_addr);
                                if addr.is_unicast_link_local() {
                                    None
                                } else {
                                    Some(IpAddr::V6(addr))
                                }
                            } else {
                                None
                            };
                            if let Some(ip) = ip_opt {
                                if is_allowed_lan_ip(ip) && !ip.is_loopback() && seen.insert(ip) {
                                    phys.push(LanBindInterface {
                                        label: format!("{name} · {ip}"),
                                        ip,
                                    });
                                }
                            }
                        }
                    }
                    cur = ifa.ifa_next;
                }
                libc::freeifaddrs(ptr);
            }
        }
        (phys, seen)
    };

    let mut out = Vec::<LanBindInterface>::new();
    let mut final_seen = std::collections::BTreeSet::<IpAddr>::new();
    if let Some(def) = detect_lan_ipv4() {
        let ip = IpAddr::V4(def);
        if (phys.is_empty() || seen.contains(&ip)) && final_seen.insert(ip) {
            out.push(LanBindInterface {
                label: format!("Default LAN · {ip}"),
                ip,
            });
        }
    }
    for cand in phys {
        if final_seen.insert(cand.ip) {
            out.push(cand);
        }
    }

    let lo = IpAddr::V4(Ipv4Addr::LOCALHOST);
    if final_seen.insert(lo) {
        out.push(LanBindInterface {
            label: "Loopback · 127.0.0.1".into(),
            ip: lo,
        });
    }
    out
}

/// 枚举可用于局域网配对（IPv4）的局域网绑定网卡列表。
pub fn list_lan_ipv4_candidates() -> Vec<(String, Ipv4Addr)> {
    list_lan_bind_candidates()
        .into_iter()
        .filter_map(|cand| match cand.ip {
            IpAddr::V4(v4) => Some((cand.label, v4)),
            IpAddr::V6(_) => None,
        })
        .collect()
}

/// 将短字符串写入系统剪贴板（由后台线程池调用，严禁直接在 Slint UI 线程同步阻塞调用）。
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    #[cfg(target_os = "macos")]
    let mut candidates: Vec<(&str, &[&str])> = vec![("pbcopy", &[])];
    #[cfg(target_os = "windows")]
    let mut candidates: Vec<(&str, &[&str])> = vec![("clip", &[])];
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut candidates: Vec<(&str, &[&str])> = vec![
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];

    for (cmd, args) in candidates.drain(..) {
        if let Ok(mut child) = Command::new(cmd)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if let Ok(status) = child.wait() {
                if status.success() {
                    return Ok(());
                }
            }
        }
    }
    Err("system clipboard utility unavailable".into())
}

pub fn paste_text_from_clipboard() -> Result<String, String> {
    use std::process::Command;

    #[cfg(target_os = "macos")]
    let candidates: Vec<(&str, &[&str])> = vec![("pbpaste", &[])];
    #[cfg(target_os = "windows")]
    let candidates: Vec<(&str, &[&str])> =
        vec![("powershell", &["-NoProfile", "-Command", "Get-Clipboard"])];
    #[cfg(all(unix, not(target_os = "macos")))]
    let candidates: Vec<(&str, &[&str])> = vec![
        ("wl-paste", &["-n"]),
        ("xclip", &["-o", "-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--output"]),
    ];

    for (cmd, args) in candidates {
        if let Ok(out) = Command::new(cmd).args(args).output() {
            if out.status.success() {
                return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
            }
        }
    }
    Err("system clipboard utility unavailable".into())
}

#[derive(Clone)]
pub struct SpawnedWorkerHandle {
    pub platform: String,
    pub remote: Arc<Remote>,
    pub isolation: LanIsolationConfig,
}

/// 根据 ROM 字节流与核心运行参数构造标准 NES (FCEUmm) 联机指纹。
pub fn build_nes_fingerprint_from_rom(
    rom_bytes: &[u8],
    core_version: impl Into<String>,
    region: impl Into<String>,
    fps_milli: u32,
    core_options: FieldPresenceDigest,
) -> SessionFingerprint {
    SessionFingerprint::new_nes_fceumm(rom_bytes, core_version, region, fps_milli, core_options)
}

fn arcade_bios(iso: &LanIsolationConfig, rom: &Path, route: Option<ArcadeRoute>) -> Result<FieldPresenceDigest, String> {
    if route != Some(ArcadeRoute::NeoGeo) {
        return Ok(FieldPresenceDigest::Missing);
    }
    use retrobox_domain::netplay::{isolated_arcade_path, neo_geo_bios, sha256_bytes};
    let staged = isolated_arcade_path(iso, rom).ok_or("未知街机游戏集")?;
    let bios = neo_geo_bios(&staged).ok_or("缺少 Neo Geo BIOS")?;
    let bytes = std::fs::read(bios).map_err(|e| format!("读取 Neo Geo BIOS 失败：{e}"))?;
    if bytes.is_empty() { return Err("Neo Geo BIOS 为空".into()); }
    Ok(FieldPresenceDigest::Present(sha256_bytes(&bytes)))
}

fn arcade_options(remote: &Remote, set: &str) -> [u8; 32] {
    // Compare raw option values (including dynamic DIP switches), never translated labels.
    let mut entries = remote.cached_core_options();
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    let mut bytes = Vec::new();
    if remote.identity == retrobox_domain::netplay::LAN_MAME_BUILD
        && retrobox_emulator::runtime::core_process::arcade::mame_pgm(set)
    {
        bytes.extend_from_slice(b"pgm-calendar-frame-clock-v1");
    }
    for entry in entries {
        for value in [entry.key, entry.current_value] {
            bytes.extend_from_slice(&(value.len() as u64).to_le_bytes());
            bytes.extend_from_slice(value.as_bytes());
        }
    }
    retrobox_domain::netplay::sha256_bytes(&bytes)
}

/// 在独立沙盒内读取核心、游戏实际帧率及街机设置。仅从后台调用。
pub fn inspect_lan_game(
    exe: &Path,
    rom: &Path,
    bytes: &[u8],
) -> Result<SessionFingerprint, String> {
    inspect_lan_game_with_route(exe, rom, bytes, None)
}

/// Hosts probe in fresh workers. Guests reproduce the exact route in the offer.
pub fn inspect_lan_game_with_route(
    exe: &Path, rom: &Path, bytes: &[u8], required: Option<ArcadeRoute>,
) -> Result<SessionFingerprint, String> {
    inspect_lan_game_for_room(exe, rom, bytes, required, None)
}

/// A received offer pins whether auxiliary media were used. Never load
/// additional neighboring archives for a host using a standalone set.
pub(crate) fn inspect_lan_game_for_room(
    exe: &Path, rom: &Path, bytes: &[u8], required: Option<ArcadeRoute>, required_files: Option<bool>,
) -> Result<SessionFingerprint, String> {
    use retrobox_domain::netplay::{arcade_fps_milli, lan_arcade_set, neo_geo_bios};
    let profile = lan_game_profile(rom).ok_or("不支持该联机游戏格式")?;
    let Some(set) = lan_arcade_set(rom) else {
        return inspect_candidate(exe, rom, bytes, profile, None, false);
    };
    use retrobox_emulator::runtime::core_process::arcade::{board_rom, dependency_attempts};
    let mut failures = Vec::new();
    let board = board_rom(&set);
    let candidates = if let Some(route) = required {
        if required_files.is_none() && route == ArcadeRoute::FbNeo && board == Some("neogeo") {
            vec![ArcadeRoute::FbNeo, ArcadeRoute::NeoGeo]
        } else { vec![route] }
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
        for &extras in dependency_attempts(&set, route) {
            if required_files.is_some_and(|expected| expected != extras) { continue; }
            match inspect_candidate(exe, rom, bytes, route.profile(), Some(route), extras) {
                Ok(fp) => return Ok(fp),
                Err(e) => error = Some(e),
            }
        }
        let hint = retrobox_emulator::runtime::core_process::arcade::dependency_hint(&set, route);
        let detail = error.as_deref().unwrap_or("本地核心与房主依赖配置不一致");
        failures.push(format!("{}{hint}：{detail}", route.label(&set)));
    }
    Err(format!("无法联机运行 {set}。{}", failures.join(" / ")))
}

fn inspect_candidate(
    exe: &Path, rom: &Path, bytes: &[u8],
    profile: retrobox_domain::netplay::NetplayProfile, route: Option<ArcadeRoute>, extras: bool,
) -> Result<SessionFingerprint, String> {
    let tag = format!("inspect-{:016x}", rand::random::<u64>());
    let iso = LanIsolationConfig::create_under_temp(&tag, profile.warmup_frames)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        let remote = Remote::start_netplay_with_files(exe, rom, &iso, profile.platform, DisplayOptions::default(), None, route, extras)
            .map_err(|e| format!("无法启动 {} 联机核心：{e}", profile.platform))?;
        let files = remote.arcade_files;
        let identity = remote.identity.clone();
        let fps = remote.live_fps();
        let arcade = retrobox_domain::netplay::lan_arcade_set(rom);
        let arcade_digest = arcade.as_ref().map(|set| (remote.digest(), arcade_options(&remote, set)));
        remote.shutdown_and_wait();
        if let Some((result, _)) = &arcade_digest {
            let digest = result.as_ref().map_err(|e| format!("无法读取街机初始状态：{e}"))?;
            if !digest.supported || digest.state_bytes == 0 {
                return Err("街机核心无法加载该游戏集，请检查归档和所需 BIOS 是否完整".into());
            }
        }
        let fps = fps.filter(|f| arcade.is_some() || (59.0..=61.0).contains(f))
            .ok_or("当前联机仅支持已验证的 60 Hz 模式")?;
        let expected_name = profile.library_name;
        if identity.split('@').next() != Some(expected_name) {
            return Err(format!("需要 {expected_name}，当前核心为 {identity}"));
        }
        // Existing NES peers use the nominal NTSC rate on the wire.
        let fps_milli = if profile.platform == "nes" {
            60_098
        } else {
            (fps * 1000.0).round() as u32
        };
        let mut fingerprint = SessionFingerprint::for_profile(
            profile, bytes, identity, "NTSC", fps_milli, FieldPresenceDigest::Missing,
        );
        if let (Some(set), Some((_, options))) = (arcade, arcade_digest) {
            if !route.is_some_and(|r| r.accepts(&set, fps_milli)) {
                return Err("街机核心或帧率不符合联机要求".into());
            }
            fingerprint.bios_digest = arcade_bios(&iso, rom, route)?;
            fingerprint.bind_arcade_set(&set, options);
            fingerprint.bind_arcade_files(files);
        }
        Ok(fingerprint)
    })();
    iso.cleanup().map_err(|e| format!("清理联机检测目录失败：{e}"))?;
    result
}

/// 将 `Remote` 子进程适配为 `LiveMatchRunner` 的 `NetplayWorkerControl` 执行端。
pub struct RemoteWorkerControl {
    remote: Option<Arc<Remote>>,
    isolation: Option<LanIsolationConfig>,
    gate: NetplayFrameGate,
    publication: Option<(String, Arc<Mutex<Option<SpawnedWorkerHandle>>>)>,
    start_failed: bool,
}

impl RemoteWorkerControl {
    pub fn spawn(
        worker_exe: &Path,
        rom_path: &Path,
        session_id: &str,
        warmup_frames: u32,
        display: DisplayOptions,
        gate: NetplayFrameGate,
        route: Option<ArcadeRoute>,
        extras: bool,
    ) -> Result<Self, String> {
        let profile = lan_game_profile(rom_path).ok_or("无法识别联机平台")?;
        let iso = LanIsolationConfig::create_under_temp(session_id, warmup_frames)
            .map_err(|e| format!("create netplay isolation dir failed: {e}"))?;
        match Remote::start_netplay_with_files(
            worker_exe,
            rom_path,
            &iso,
            profile.platform,
            display,
            Some(Box::new(gate.clone())),
            route,
            extras,
        ) {
            Ok(remote) => Ok(Self {
                remote: Some(Arc::new(remote)),
                isolation: Some(iso),
                gate,
                publication: None,
                start_failed: false,
            }),
            Err(e) => {
                let _ = iso.cleanup();
                Err(format!("start netplay worker failed: {e}"))
            }
        }
    }

    pub fn isolation_root(&self) -> Option<&Path> {
        self.isolation.as_ref().map(|i| i.isolated_root.as_path())
    }
}

impl NetplayWorkerControl for RemoteWorkerControl {
    fn warmup_and_initial_digest(
        &mut self,
        warmup_frames: u32,
    ) -> Result<ExecutedDigestSnapshot, String> {
        let Some(remote) = self.remote.as_ref() else {
            return Err("netplay worker already shut down".into());
        };
        for _ in 0..warmup_frames {
            if self.gate.is_ended() {
                return Err("netplay preparation cancelled".into());
            }
            remote
                .netplay_warmup_step(false)
                .map_err(|e| format!("netplay warmup step failed: {e}"))?;
        }
        let dig = remote
            .digest()
            .map_err(|e| format!("netplay initial digest failed: {e}"))?;
        if !dig.supported {
            return Err("core does not support deterministic serialization".into());
        }
        Ok(ExecutedDigestSnapshot {
            state_bytes: dig.state_bytes,
            state_sha256: dig.state_sha256,
            has_sram: dig.has_sram,
            sram_bytes: dig.sram_bytes,
            sram_sha256: dig.sram_sha256,
            exec_count: dig.exec_count,
        })
    }

    fn start_gated(&mut self) {
        if let Some(remote) = self.remote.as_ref() {
            if let Err(e) = remote.begin_netplay_match() {
                self.start_failed = true;
                eprintln!("[netplay] begin_netplay_match error: {e}");
                return;
            }
            remote.start_sim();
            if let (Some((platform, slot)), Some(iso)) = (&self.publication, &self.isolation) {
                *slot.lock().unwrap() = Some(SpawnedWorkerHandle {
                    platform: platform.clone(),
                    remote: Arc::clone(remote),
                    isolation: iso.clone(),
                });
            }
        }
    }

    fn core_lost(&self) -> bool {
        self.start_failed || self.remote.as_ref().is_none_or(|remote| remote.is_core_lost())
    }

    fn set_paused(&mut self, paused: bool) {
        if let Some(remote) = self.remote.as_ref() {
            remote.set_netplay_paused(paused);
        }
    }

    fn set_epoch(&mut self, new_epoch: u64) {
        if let Some(remote) = self.remote.as_ref() {
            remote.set_netplay_epoch(new_epoch);
        }
    }

    fn clear_ports(&mut self) {
        if let Some(remote) = self.remote.as_ref() {
            remote.clear_ports();
        }
    }

    fn end_and_shutdown(&mut self) {
        if let Some(remote) = self.remote.take() {
            if let Some((_, slot)) = self.publication.take() {
                let mut pending = slot.lock().unwrap();
                if pending.as_ref().is_some_and(|h| Arc::ptr_eq(&h.remote, &remote)) {
                    pending.take();
                }
            }
            remote.end_netplay();
            remote.shutdown_and_wait();
        }
        if let Some(iso) = self.isolation.take() {
            let _ = iso.cleanup();
        }
    }
}

impl Drop for RemoteWorkerControl {
    fn drop(&mut self) {
        self.end_and_shutdown();
    }
}

/// 构造按局次隔离重建 `RemoteWorkerControl` 的工厂（初局与 `Rematch` 均获全新净沙盒）。
pub fn remote_worker_factory(
    worker_exe: PathBuf,
    rom_path: PathBuf,
    session_prefix: impl Into<String>,
    warmup_frames: u32,
    display: DisplayOptions,
) -> WorkerFactory {
    remote_worker_factory_with_handle(worker_exe, rom_path, session_prefix, warmup_frames, display, None, None)
}

/// 带共享句柄回传的隔离工作子进程工厂：供桌面主循环绑定视频流与音频播放。
pub fn remote_worker_factory_with_handle(
    worker_exe: PathBuf,
    rom_path: PathBuf,
    session_prefix: impl Into<String>,
    warmup_frames: u32,
    display: DisplayOptions,
    handle_slot: Option<Arc<Mutex<Option<SpawnedWorkerHandle>>>>,
    expected: Option<SessionFingerprint>,
) -> WorkerFactory {
    let prefix = session_prefix.into();
    let seq = Arc::new(AtomicU64::new(1));
    Box::new(move |gate| {
        let ep = seq.fetch_add(1, Ordering::AcqRel);
        let sid = format!("{prefix}-ep{ep}");
        if gate.is_ended() {
            return Err("netplay preparation cancelled".into());
        }
        let mut ctrl =
            RemoteWorkerControl::spawn(&worker_exe, &rom_path, &sid, warmup_frames, display, gate,
                expected.as_ref().and_then(SessionFingerprint::arcade_route),
                expected.as_ref().and_then(SessionFingerprint::arcade_files).is_some())?;
        if let (Some(remote), Some(iso)) = (ctrl.remote.as_ref(), ctrl.isolation.as_ref())
        {
            if let Some(fp) = expected.as_ref().filter(|fp| fp.platform == "arcade") {
                let staged = retrobox_domain::netplay::isolated_arcade_path(iso, &rom_path)
                    .ok_or("不支持该街机游戏集")?;
                let bytes = std::fs::read(staged).map_err(|e| e.to_string())?;
                let mut actual = fp.clone();
                let set = fp.arcade_set().ok_or("缺少街机游戏集")?;
                actual.bind_arcade_set(set, arcade_options(remote, set));
                actual.bind_arcade_files(remote.arcade_files);
                if remote.identity != fp.core_version
                    || remote.live_fps().map(|f| (f * 1000.0).round() as u32) != Some(fp.fps_milli)
                    || arcade_bios(iso, &rom_path, fp.arcade_route())? != fp.bios_digest
                    || actual.locked_options != fp.locked_options
                    || retrobox_domain::netplay::sha256_bytes(&bytes) != fp.content_sha256
                {
                    return Err("街机游戏集、父集、BIOS、CHD 或机台选项已变化，请重新匹配".into());
                }
            }
            if let Some(slot) = &handle_slot {
                let platform = lan_game_profile(&rom_path).ok_or("不支持该联机平台")?.platform.to_owned();
                ctrl.publication = Some((platform, Arc::clone(slot)));
            }
        }
        Ok(Box::new(ctrl))
    })
}

// An arcade player owns one network seat. A guest's local keyboard/pad
// usually occupies port 0 even when the host assigns them seat 1.
// Only the assigned seat is submitted by the runner.
fn arcade_local_inputs(ports: [NetplayPortInput; NETPLAY_PORTS]) -> [NetplayPortInput; NETPLAY_PORTS] {
    const ARCADE_BUTTONS: u16 = 0x0fff; // directions, six actions, coin, start. No service/test.
    let buttons = ports.iter().fold(0, |bits, port| bits | port.buttons) & ARCADE_BUTTONS;
    [NetplayPortInput::from_buttons(buttons); NETPLAY_PORTS]
}

/// 主循环侧联机房间协调器（非阻塞写输入、同步音频欠载与 `<= 4 Hz` UI 状态快照节流）。
pub struct NetplayCoordinator {
    runner: Option<LiveMatchRunner>,
    cached_snapshot: Option<LiveStatusSnapshot>,
    last_ui_poll: Instant,
    last_sent_underruns: u64,
    last_suppressed: bool,
    audit: Option<Arc<PersonalAccessAudit>>,
}

impl Default for NetplayCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl NetplayCoordinator {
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

    /// 每次桌面主循环调度一次：非阻塞推送本地采样输入与音频欠载，并按 `<= 4 Hz` 节流刷新 HUD 快照。
    pub fn tick_main_loop(
        &mut self,
        rt: &mut Runtime,
        overlay_open: bool,
        window_focused: bool,
    ) -> Option<LiveStatusSnapshot> {
        let Some(runner) = self.runner.as_ref() else {
            return None;
        };
        let suppressed = overlay_open || !window_focused;
        if suppressed != self.last_suppressed {
            rt.clear_controls();
            rt.input.clear_for_netplay_resume();
            self.last_suppressed = suppressed;
        }
        let ports: [NetplayPortInput; NETPLAY_PORTS] = rt.sample_netplay_local_ports(suppressed);
        let ports = if rt.platform == "arcade" { arcade_local_inputs(ports) } else { ports };
        let _ = runner.send(LiveCommand::SetLocalInputs { ports, suppressed });

        let underruns = rt.audio.starvation_events();
        if underruns != self.last_sent_underruns {
            self.last_sent_underruns = underruns;
            let _ = runner.send(LiveCommand::UpdateAudioStats { underruns });
        }

        if self.last_ui_poll.elapsed() >= UI_POLL_INTERVAL {
            self.last_ui_poll = Instant::now();
            let snap = runner.snapshot();
            self.cached_snapshot = Some(snap.clone());
            return Some(snap);
        }
        None
    }

    /// 非对局阶段（大厅 / 准备等）同样遵循 `<= 4 Hz` 节流刷新状态快照，避免 UI 线程每帧重建模型。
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

    /// 强制刷新一次最新状态快照（用于 UI 显式按键即时反馈或测试断言）。
    pub fn refresh_snapshot_now(&mut self) -> Option<LiveStatusSnapshot> {
        let snap = self.runner.as_ref()?.snapshot();
        self.last_ui_poll = Instant::now();
        self.cached_snapshot = Some(snap.clone());
        Some(snap)
    }

    /// 将当前局录制的脱敏 `.trace` 字节写入指定目录（仅在存在 `exported_trace_bytes` 时写出）。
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
        // 写盘前验证脱敏结构合法性，避免写出损坏或非白名单二进制。
        OfflineTraceLog::decode(bytes).map_err(|e| format!("invalid trace payload: {e}"))?;
        std::fs::create_dir_all(dest_dir).map_err(|e| format!("create trace dir failed: {e}"))?;
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let out = dest_dir.join(format!("retrobox-desync-{ts}.trace"));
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

impl Drop for NetplayCoordinator {
    fn drop(&mut self) {
        self.shutdown("coordinator dropped");
    }
}

/// 生成供 HUD 状态行消费的脱敏简洁提示文案（无个人路径、IP 或邀请秘密）。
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
                "联机检测到失步，已冻结局势".into()
            });
        }
        return Some(if en {
            "Netplay desync detected — match frozen (export .trace ready)".into()
        } else {
            "联机检测到失步，已冻结局势（可导出 .trace）".into()
        });
    }
    if snap.stall_warning {
        return Some(if en {
            "Waiting for peer (>2s) — check LAN connection".into()
        } else {
            "联机等待超时 (>2s)，请检查局域网连接".into()
        });
    }
    if snap.waiting_notice {
        return Some(if en {
            "Syncing with peer…".into()
        } else {
            "正在等待联机对端…".into()
        });
    }
    if matches!(snap.phase, Some(SessionPhase::Paused { .. })) {
        return Some(if en {
            "Netplay match paused".into()
        } else {
            "联机对局已暂停".into()
        });
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn arcade_guest_can_coin_and_start_from_local_port_zero() {
        let mut rt = Runtime::new_headless(|_| Err("no core".into()));
        rt.platform = "arcade".into();
        rt.input.set_active_platform("arcade");
        for key in ["5", "enter", "1", "2"] {
            rt.input.set_keyboard_key_for("arcade", key, true);
        }
        let ports = rt.sample_netplay_local_ports(false);
        assert_eq!(ports[0].buttons & 12, 12);
        assert_eq!(arcade_local_inputs(ports)[1].buttons, 12);
        assert_eq!(arcade_local_inputs(rt.sample_netplay_local_ports(true))[1].buttons, 0);
    }

    use super::*;
    use retrobox_netplay::compat::FieldPresenceDigest;
    use retrobox_netplay::diagnostics::DelayProbeConfig;
    use retrobox_netplay::invite::RoomIdentity;
    use retrobox_netplay::live::{LiveGuestLaunchConfig, LiveHostLaunchConfig};
    use retrobox_netplay::protocol::SeatOwner;
    use retrobox_netplay::session::{GuestJoinMode, HostConfig};

    #[derive(Default)]
    struct DummyWorker;
    impl NetplayWorkerControl for DummyWorker {
        fn warmup_and_initial_digest(
            &mut self,
            _warmup_frames: u32,
        ) -> Result<ExecutedDigestSnapshot, String> {
            Ok(ExecutedDigestSnapshot {
                state_bytes: 0,
                state_sha256: [0; 32],
                has_sram: false,
                sram_bytes: 0,
                sram_sha256: [0; 32],
                exec_count: 0,
            })
        }
        fn start_gated(&mut self) {}
        fn set_paused(&mut self, _paused: bool) {}
        fn set_epoch(&mut self, _new_epoch: u64) {}
        fn clear_ports(&mut self) {}
        fn end_and_shutdown(&mut self) {}
    }

    #[test]
    fn coordinator_suppresses_overlay_or_unfocused_inputs_and_throttles_hud_at_4hz() {
        let rom = b"NES\x1a\x01\x01\x00\x00coord-test";
        let fp = build_nes_fingerprint_from_rom(
            rom,
            "fceumm-test",
            "NTSC",
            60_098,
            FieldPresenceDigest::Missing,
        );
        assert_eq!(fp.core_id, "fceumm_libretro");

        let id = RoomIdentity::generate_ephemeral().unwrap();
        let rom_hex = retrobox_domain::netplay::sha256_bytes(rom)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let (host, h_init) = LiveMatchRunner::start_host(
            LiveHostLaunchConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                identity: id.clone(),
                host_cfg: HostConfig {
                    host_name: "Host".into(),
                    room_id: [0x11; 16],
                    host_cert_fingerprint: id.cert_fingerprint,
                    fingerprint: fp,
                    delay_frames: 2,
                    warmup_frames: 2,
                    checkpoint_interval: 60,
                    allow_manual_endpoints: true,
                    digest_timeout_ms: 5_000,
                    liveness_timeout_ms: 10_000,
                },
                rom_sha256_hex: rom_hex,
                record_trace: false,
            },
            Box::new(|_| Ok(Box::new(DummyWorker))),
        )
        .unwrap();

        let mut rt = Runtime::new_headless(|_| Err("headless".into()));
        rt.input.set_keyboard_key_for("nes", "a", true);
        let mut coord = NetplayCoordinator::new();
        assert!(coord.attach(host, h_init, None).is_none());

        // First tick emits an immediate snapshot (UI_POLL_INTERVAL pre-elapsed); immediately
        // following ticks inside 250ms window are throttled (`None`), both in-match and in lobby.
        assert!(coord.poll_snapshot_throttled().is_some());
        assert!(coord.poll_snapshot_throttled().is_none());
        assert!(coord.tick_main_loop(&mut rt, false, true).is_none());

        // Switching overlay_open = true clears local controls and sends neutral samples.
        assert!(coord.tick_main_loop(&mut rt, true, true).is_none());
        let neutral = rt.sample_netplay_local_ports(true);
        assert_eq!(neutral, [NetplayPortInput::default(); NETPLAY_PORTS]);
        assert!(coord.tick_main_loop(&mut rt, true, false).is_none());

        let _ = coord.send(LiveCommand::RunDelayProbe(DelayProbeConfig::default()));
        let _ = (LiveGuestLaunchConfig {
            server_addr: "127.0.0.1:12345".parse().unwrap(),
            expected_host_cert_fp: [0; 32],
            guest_name: "G".into(),
            join_mode: GuestJoinMode::ManualEndpoint {
                guest_name: "G".into(),
                host_cert_fingerprint: [0; 32],
            },
            fingerprint: build_nes_fingerprint_from_rom(
                rom,
                "fceumm-test",
                "NTSC",
                60_098,
                FieldPresenceDigest::Missing,
            ),
            rom_sha256_hex: String::new(),
            record_trace: false,
        }, SeatOwner::Empty);

        coord.shutdown("test done");
        assert!(!coord.is_active());
    }

    #[test]
    fn hud_banner_reflects_stall_pause_and_desync_without_leaking_secrets() {
        let mut s = LiveStatusSnapshot::default();
        assert_eq!(format_live_hud_banner(&s, true), None);

        s.waiting_notice = true;
        assert_eq!(
            format_live_hud_banner(&s, true).as_deref(),
            Some("Syncing with peer…")
        );

        s.stall_warning = true;
        assert!(format_live_hud_banner(&s, false)
            .unwrap()
            .contains(">2s"));

        s.phase = Some(SessionPhase::Desynced {
            checkpoint_frame: 119,
            last_verified_digest: 59,
        });
        assert!(!format_live_hud_banner(&s, true).unwrap().contains(".trace"));
        s.telemetry.initial_digest_mismatch = true;
        assert!(format_live_hud_banner(&s, false).unwrap().contains("开局前"));
        s.telemetry.initial_digest_mismatch = false;
        s.exported_trace_bytes = Some(vec![1].into());
        assert!(format_live_hud_banner(&s, true).unwrap().contains(".trace"));
    }
}
