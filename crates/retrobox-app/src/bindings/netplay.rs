//! LAN 联机 Slint 房间/大厅/局中控制回调与状态回投（LAN-D）。
//!
//! 线程纪律（`AGENTS.md`）：
//! - Slint UI 线程只读写属性与增量模型，所有网卡扫描、ROM SHA-256 哈希、Ed25519 证书生成、
//!   QUIC 房间启动/连接/关闭与 `.trace` 写盘一律经由 `UiIo::run` 后台线程执行；
//! - 主循环仅通过 `NetplayCoordinator::tick_main_loop` 非阻塞推入输入并按 `<= 4 Hz` 刷新界面。

use super::*;
use crate::netplay_qr::render_qr_slint_image;
use crate::netplay_session::{
    build_nes_fingerprint_from_rom, copy_text_to_clipboard, format_live_hud_banner,
    list_lan_bind_candidates, paste_text_from_clipboard, remote_worker_factory_with_handle,
    LanBindInterface, NetplayCoordinator, SpawnedWorkerHandle,
};
use rand::RngCore;
use retrobox_domain::netplay::{
    netplay_profile_for, sha256_bytes, PersonalAccessAudit, SessionMode,
};
use retrobox_netplay::compat::{FieldPresenceDigest, SessionFingerprint};
use retrobox_netplay::diagnostics::DelayProbeConfig;
use retrobox_netplay::invite::{
    format_fingerprint, parse_fingerprint, InviteError, OfflineInvite, RoomIdentity,
};
use retrobox_netplay::live::{
    LiveCommand, LiveGuestLaunchConfig, LiveHostLaunchConfig, LiveMatchRunner, LiveStatusSnapshot,
};
use retrobox_netplay::protocol::{PauseReason, SeatOwner};
use retrobox_netplay::session::{GuestJoinMode, HostConfig, SessionPhase};
use std::net::SocketAddr;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const UI_INVITE_TTL_SECS: u64 = 600;

fn describe_invite_decode_error(raw: &str, err: InviteError) -> String {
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum ClipboardNetplayKind {
    Invite(String),
    EndpointPair { addr: String, fp: String },
    Raw(String),
}

fn classify_clipboard_netplay_text(raw: &str) -> Option<ClipboardNetplayKind> {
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

#[derive(Clone, Debug)]
pub struct NetplaySelectedGame {
    pub game_id: String,
    pub title: String,
    pub platform: String,
    pub rom_path: PathBuf,
    pub rom_sha256_hex: String,
    pub fingerprint: SessionFingerprint,
}

type SeatRenderKey = (i32, bool, bool, String, String, bool);

pub struct NetplayUiState {
    pub coordinator: NetplayCoordinator,
    pub pending_worker: Arc<Mutex<Option<SpawnedWorkerHandle>>>,
    pub interfaces: Vec<LanBindInterface>,
    pub selected_game: Option<NetplaySelectedGame>,
    pub current_invite_token: Option<[u8; 16]>,
    pub last_rendered_invite_code: String,
    pub last_phase: Option<SessionPhase>,
    pub entered_playing_epoch: u64,
    pub test_flash_until: Option<Instant>,
    pub is_host_role: bool,
    pub op_in_flight: bool,
    pub session_gen: u64,
    last_rendered_seats: Vec<SeatRenderKey>,
    last_rendered_requests: Vec<(u64, String, u32)>,
}

impl NetplayUiState {
    pub fn new() -> Self {
        Self {
            coordinator: NetplayCoordinator::new(),
            pending_worker: Arc::new(Mutex::new(None)),
            interfaces: Vec::new(),
            selected_game: None,
            current_invite_token: None,
            last_rendered_invite_code: String::new(),
            last_phase: None,
            entered_playing_epoch: 0,
            test_flash_until: None,
            is_host_role: true,
            op_in_flight: false,
            session_gen: 0,
            last_rendered_seats: Vec::new(),
            last_rendered_requests: Vec::new(),
        }
    }
}

pub type SharedNetplayUi = Arc<Mutex<NetplayUiState>>;

fn phase_slug(phase: Option<SessionPhase>) -> &'static str {
    match phase {
        None | Some(SessionPhase::Idle) => "idle",
        Some(SessionPhase::Listening) => "listening",
        Some(SessionPhase::Connecting) => "connecting",
        Some(SessionPhase::Authenticating) => "authenticating",
        Some(SessionPhase::Checking) => "checking",
        Some(SessionPhase::Lobby) => "lobby",
        Some(SessionPhase::Preparing | SessionPhase::Countdown) => "preparing",
        Some(SessionPhase::Running) => "running",
        Some(SessionPhase::Pausing { .. } | SessionPhase::Paused { .. }) => "paused",
        Some(SessionPhase::Stalled) => "stalled",
        Some(SessionPhase::Desynced { .. }) => "desynced",
        Some(SessionPhase::Ending | SessionPhase::Closing) => "ended",
    }
}

fn hex_string(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn unix_now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn resolve_worker_executable() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("locate retrobox executable failed: {e}"))?;
    #[cfg(debug_assertions)]
    {
        if let Some(bin) = std::env::var_os("RETROBOX_TEST_BINARY") {
            return Ok(PathBuf::from(bin));
        }
        if exe.parent().and_then(|p| p.file_name()) == Some(std::ffi::OsStr::new("deps")) {
            let bin_name = if cfg!(windows) {
                "retrobox.exe"
            } else {
                "retrobox"
            };
            if let Some(target_dir) = exe.parent().and_then(|p| p.parent()) {
                let candidate = target_dir.join(bin_name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    Ok(exe)
}

fn resolve_nes_core_version() -> Result<String, String> {
    let profile = platforms::profile_for("nes")
        .ok_or_else(|| "NES platform profile unavailable".to_owned())?;
    let core = crate::app_context::load_platform_core(profile)?;
    Ok(core.identity.clone())
}

fn build_selected_game_from_path(
    game_id: String,
    title: String,
    platform: &str,
    rom_path: &Path,
) -> Result<NetplaySelectedGame, String> {
    let norm_plat = platform.to_ascii_lowercase();
    if netplay_profile_for(&norm_plat).is_none() {
        return Err("当前版本仅支持 NES (FCEUmm) 局域网联机（其他核心处于 L0 未验证阶段）".into());
    }
    let rom_bytes =
        std::fs::read(rom_path).map_err(|e| format!("读取本地 ROM 失败 ({}): {e}", rom_path.display()))?;
    let sha_hex = hex_string(&sha256_bytes(&rom_bytes));
    let core_version = resolve_nes_core_version()?;
    let fp = build_nes_fingerprint_from_rom(
        &rom_bytes,
        core_version.clone(),
        "NTSC",
        60_098,
        FieldPresenceDigest::Missing,
    );
    Ok(NetplaySelectedGame {
        game_id,
        title,
        platform: norm_plat,
        rom_path: rom_path.to_path_buf(),
        rom_sha256_hex: sha_hex,
        fingerprint: fp,
    })
}

fn apply_selected_game_to_ui(ui: &AppWindow, state: &mut NetplayUiState, game: NetplaySelectedGame) {
    let supported = netplay_profile_for(&game.platform).is_some();
    let short_sha: String = game.rom_sha256_hex.chars().take(12).collect();
    let mut item = LibraryGame::default();
    item.game_id = game.game_id.clone().into();
    item.title = game.title.clone().into();
    item.platform = platforms::display_for(&game.platform).into();
    item.art_color = Color::from_rgb_u8(42, 68, 102);
    ui.set_netplay_game(item);
    ui.set_netplay_game_supported(supported);
    ui.set_netplay_rom_sha_short(short_sha.into());
    ui.set_netplay_rom_path_hint(
        game.rom_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .into(),
    );
    ui.set_netplay_local_match_label(
        format!("{} ({})", game.title, &game.rom_sha256_hex[..8.min(game.rom_sha256_hex.len())])
            .into(),
    );
    state.selected_game = Some(game);
}

pub(crate) fn apply_interfaces_to_ui(
    ui: &AppWindow,
    state: &mut NetplayUiState,
    ifaces: Vec<LanBindInterface>,
) {
    let labels: Vec<SharedString> = ifaces.iter().map(|i| SharedString::from(i.label.as_str())).collect();
    state.interfaces = ifaces;
    let model = Rc::new(VecModel::from(labels));
    ui.set_netplay_interfaces(ModelRc::from(model));
    let cur = ui.get_netplay_iface_index();
    if cur < 0 || (cur as usize) >= state.interfaces.len() {
        ui.set_netplay_iface_index(0);
    }
}

pub(crate) fn publish_netplay_snapshot_to_ui(
    ui: &AppWindow,
    state: &mut NetplayUiState,
    snap: &LiveStatusSnapshot,
) {
    let en = ui.get_is_english();
    ui.set_netplay_phase(phase_slug(snap.phase).into());
    ui.set_netplay_epoch(snap.epoch as i32);
    ui.set_netplay_delay_frames(snap.delay_frames as i32);
    ui.set_netplay_assigned_seat(snap.assigned_seat.unwrap_or(0) as i32);
    ui.set_netplay_verified_frame(snap.telemetry.last_verified_digest_frame as i32);
    ui.set_netplay_executed_frame(snap.telemetry.local_executed_frame as i32);
    ui.set_netplay_wait_count(snap.telemetry.wait_commit_count as i32);
    ui.set_netplay_max_stall_ms(snap.telemetry.max_stall_ms as i32);
    ui.set_netplay_audio_underruns(snap.telemetry.audio_underruns as i32);
    ui.set_netplay_waiting_notice(snap.waiting_notice);
    ui.set_netplay_stall_warning(snap.stall_warning);

    let desync_frame = match snap.phase {
        Some(SessionPhase::Desynced { checkpoint_frame, .. }) => checkpoint_frame as i32,
        _ => snap
            .telemetry
            .first_failed_digest_frame
            .map(|f| f as i32)
            .unwrap_or(-1),
    };
    let is_desynced = matches!(snap.phase, Some(SessionPhase::Desynced { .. }));
    ui.set_netplay_desynced(is_desynced);
    ui.set_netplay_desync_frame(desync_frame);
    ui.set_netplay_has_trace(snap.exported_trace_bytes.is_some());
    ui.set_netplay_hud_summary(
        format_live_hud_banner(snap, en)
            .unwrap_or_default()
            .into(),
    );

    if let Some(addr) = snap.local_addr {
        ui.set_netplay_host_endpoint(addr.to_string().into());
    }
    if let Some(fp) = snap.cert_fingerprint {
        ui.set_netplay_host_fingerprint(format_fingerprint(&fp).into());
    }

    let inv_code = snap.last_invite_code.as_deref().unwrap_or("");
    if inv_code != state.last_rendered_invite_code {
        state.last_rendered_invite_code = inv_code.to_owned();
        ui.set_netplay_invite_code(inv_code.into());
        if inv_code.is_empty() {
            ui.set_netplay_invite_qr(slint::Image::default());
        } else if let Some(img) = render_qr_slint_image(inv_code) {
            ui.set_netplay_invite_qr(img);
        }
    }
    let left_s = snap
        .last_invite_expires_unix_s
        .map(|exp| exp.saturating_sub(unix_now_s()) as i32)
        .unwrap_or(0);
    ui.set_netplay_invite_seconds_left(left_s);

    if let Some(sas) = snap.local_sas_code {
        ui.set_netplay_sas_code(format!("{sas:06}").into());
    } else {
        ui.set_netplay_sas_code("".into());
    }

    if let Some(rep) = &snap.compat_report {
        ui.set_netplay_compat_checked(true);
        ui.set_netplay_compat_ok(rep.compatible);
        let diffs = rep
            .diff_fields
            .iter()
            .map(|d| format!("{}: {} != {}", d.field, d.host_value, d.guest_value))
            .collect::<Vec<_>>()
            .join("; ");
        ui.set_netplay_compat_diffs(diffs.into());
    } else {
        ui.set_netplay_compat_checked(false);
        ui.set_netplay_compat_ok(false);
        ui.set_netplay_compat_diffs("".into());
    }

    if let Some(probe) = &snap.probe_summary {
        let p50 = probe.p50_us as f64 / 1000.0;
        let p99 = probe.p99_us as f64 / 1000.0;
        ui.set_netplay_probe_status("done".into());
        ui.set_netplay_probe_warning(probe.high_latency_warning);
        ui.set_netplay_probe_summary(
            if en {
                format!(
                    "RTT p50 {p50:.1} ms · p99 {p99:.1} ms · Recommended D={}",
                    probe.recommended_delay
                )
            } else {
                format!(
                    "往返 p50 {p50:.1} ms · p99 {p99:.1} ms · 推荐延迟 D={}",
                    probe.recommended_delay
                )
            }
            .into(),
        );
    }

    // 座位表构建（保证固定 2 槽 1P/2P）
    let mut seat_items = Vec::<NetplaySeatInfo>::with_capacity(2);
    for idx in 0..2 {
        let seat_from_list = snap.seats.iter().find(|s| usize::from(s.seat) == idx);
        let owner = snap.seat_owners.get(idx).copied().unwrap_or(SeatOwner::Empty);
        let occupied = owner != SeatOwner::Empty;
        let is_local_seat = snap.assigned_seat.map(|s| usize::from(s) == idx).unwrap_or(
            snap.is_host && owner == SeatOwner::Host,
        );
        let input_hint = if !occupied {
            if en { "Waiting for peer" } else { "等待玩家加入" }.to_owned()
        } else if is_local_seat {
            let kb = ui.get_keyboard_port() as usize == idx;
            if ui.get_gamepad_connected() {
                if kb {
                    format!("Local Gamepad + KB ({})", ui.get_gamepad_name())
                } else {
                    format!("Local Gamepad ({})", ui.get_gamepad_name())
                }
            } else if en {
                "Local Keyboard".into()
            } else {
                "本地键盘".into()
            }
        } else if en {
            "Remote Peer (QUIC)".into()
        } else {
            "远端网络输入 (QUIC)".into()
        };
        let display_name = seat_from_list
            .map(|s| s.display_name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| match owner {
                SeatOwner::Host => ui.get_netplay_nickname().to_string(),
                SeatOwner::Guest { participant_id } => format!("Guest #{participant_id}"),
                SeatOwner::Empty => String::new(),
            });
        seat_items.push(NetplaySeatInfo {
            seat: idx as i32,
            occupied,
            is_host: owner == SeatOwner::Host,
            display_name: display_name.into(),
            input_hint: input_hint.into(),
            ready: seat_from_list.map(|s| s.ready).unwrap_or(false),
        });
    }
    let my_seat_idx = if snap.is_host {
        snap.seat_owners
            .iter()
            .position(|o| *o == SeatOwner::Host)
    } else {
        snap.assigned_seat.map(usize::from)
    };
    let local_ready = my_seat_idx
        .and_then(|i| seat_items.get(i))
        .is_some_and(|s| s.ready);
    let can_ready = matches!(
        snap.phase,
        Some(SessionPhase::Listening | SessionPhase::Lobby)
    ) && (!snap.is_host || snap.seat_owners.iter().any(|o| matches!(o, SeatOwner::Guest { .. })));
    let occupied_count = seat_items.iter().filter(|s| s.occupied).count();
    let can_start = snap.is_host
        && matches!(snap.phase, Some(SessionPhase::Lobby))
        && occupied_count >= 2
        && seat_items.iter().filter(|s| s.occupied).all(|s| s.ready);

    ui.set_netplay_local_ready(local_ready);
    ui.set_netplay_can_ready(can_ready);
    ui.set_netplay_can_start(can_start);

    let seat_keys: Vec<SeatRenderKey> = seat_items
        .iter()
        .map(|s| {
            (
                s.seat,
                s.occupied,
                s.is_host,
                s.display_name.to_string(),
                s.input_hint.to_string(),
                s.ready,
            )
        })
        .collect();
    if seat_keys != state.last_rendered_seats {
        state.last_rendered_seats = seat_keys;
        ui.set_netplay_seats(ModelRc::from(Rc::new(VecModel::from(seat_items))));
    }

    if snap.pending_manual_requests != state.last_rendered_requests {
        state.last_rendered_requests = snap.pending_manual_requests.clone();
        let reqs: Vec<NetplayRequestItem> = snap
            .pending_manual_requests
            .iter()
            .map(|(cid, name, sas)| NetplayRequestItem {
                conn_id: *cid as i32,
                guest_name: name.clone().into(),
                sas_code: format!("{sas:06}").into(),
            })
            .collect();
        ui.set_netplay_pending_requests(ModelRc::from(Rc::new(VecModel::from(reqs))));
    }

    if let Some(err) = &snap.last_error {
        ui.set_netplay_error_message(err.clone().into());
    }

    if let Some(until) = state.test_flash_until {
        if Instant::now() < until {
            ui.set_netplay_test_flash_seat(my_seat_idx.unwrap_or(0) as i32);
        } else {
            state.test_flash_until = None;
            ui.set_netplay_test_flash_seat(-1);
        }
    } else {
        ui.set_netplay_test_flash_seat(-1);
    }

    state.last_phase = snap.phase;
}

/// 在 `start_main_loop` 中调用：处理从 Lobby 切入 Running、重开新 epoch 工人交接与退出清场。
pub fn drive_netplay_main_loop(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    state: &mut NetplayUiState,
    io: &ui_io::UiIo,
    overlay_open: bool,
) {
    let has_solo = {
        let rt = runtime.borrow();
        rt.has_game() && !rt.is_lan_match()
    };
    if ui.get_netplay_in_single_player() != has_solo {
        ui.set_netplay_in_single_player(has_solo);
    }

    if !state.coordinator.is_active() {
        return;
    }

    let snap_opt = if ui.get_netplay_in_match() && ui.get_current_page() == "playing" {
        use slint::winit_030::WinitWindowAccessor;
        let focused = ui
            .window()
            .with_winit_window(|w| w.has_focus())
            .unwrap_or(true);
        let mut rt = runtime.borrow_mut();
        state.coordinator.tick_main_loop(&mut rt, overlay_open, focused)
    } else {
        // Lobby / 准备等待中（尚未切入 playing）严格沿用 <= 4 Hz 节流刷新。
        state.coordinator.poll_snapshot_throttled()
    };

    if let Some(snap) = snap_opt {
        publish_netplay_snapshot_to_ui(ui, state, &snap);

        // 检查工作子进程是否已随 MatchStarted / Rematch 就绪并需挂载到 Runtime。
        if matches!(snap.phase, Some(SessionPhase::Running))
            && state.entered_playing_epoch != snap.epoch
        {
            if let Some(worker) = state.pending_worker.lock().unwrap().take() {
                let mut rt = runtime.borrow_mut();
                rt.audio.flush();
                rt.set_session_mode(SessionMode::LanMatch(worker.isolation));
                rt.platform = "nes".into();
                rt.input.set_active_platform("nes");
                rt.input.clear_for_netplay_resume();
                rt.active_game_id = state
                    .selected_game
                    .as_ref()
                    .map(|g| g.game_id.clone())
                    .or_else(|| Some("lan-nes".into()));
                rt.remote = Some(worker.remote);
                rt.pending_io_surface = None;
                rt.pending_picture = None;
                rt.frame_pending = false;
                rt.bump_reset_epoch();
                drop(rt);

                let (title, plat_disp) = state
                    .selected_game
                    .as_ref()
                    .map(|g| (g.title.clone(), platforms::display_for(&g.platform).to_owned()))
                    .unwrap_or_else(|| ("LAN Netplay".into(), "NES".into()));
                ui.set_current_game_title(title.into());
                ui.set_current_game_platform(plat_disp.into());
                ui.set_current_game_touch(false);
                ui.set_current_can_save_state(false);
                ui.set_game_frame(slint::Image::default());
                ui.set_netplay_in_match(true);
                ui.set_netplay_open(false);
                ui.set_pause_open(false);
                ui.set_return_page("home".into());
                ui.set_current_page("playing".into());
                ui.invoke_focus_home();
                state.entered_playing_epoch = snap.epoch;
            }
        }
    }

    // 若已不在 playing（且并非 Lobby）且仍挂载着关闭态会话，则保持由用户点击退出或重开，不强跳页面。
    let _ = io;
}

struct LanCleanupHandles {
    runner: Option<LiveMatchRunner>,
    remote: Option<Arc<retrobox_emulator::runtime::core_process::Remote>>,
    isolation: Option<retrobox_domain::netplay::LanIsolationConfig>,
}

impl LanCleanupHandles {
    fn is_empty(&self) -> bool {
        self.runner.is_none() && self.remote.is_none() && self.isolation.is_none()
    }

    fn shutdown_blocking(self, reason: &str) {
        if let Some(runner) = self.runner {
            runner.shutdown(reason);
        }
        if let Some(remote) = self.remote {
            remote.end_netplay();
            remote.shutdown_and_wait();
        }
        if let Some(iso) = self.isolation {
            let _ = iso.cleanup();
        }
    }
}

fn take_cleanup_handles(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    netplay: &SharedNetplayUi,
) -> LanCleanupHandles {
    let handles = {
        let mut st = netplay.lock().unwrap();
        st.session_gen = st.session_gen.wrapping_add(1);
        st.last_phase = None;
        st.entered_playing_epoch = 0;
        st.current_invite_token = None;
        st.last_rendered_invite_code.clear();
        st.last_rendered_seats.clear();
        st.last_rendered_requests.clear();
        *st.pending_worker.lock().unwrap() = None;
        let runner = st.coordinator.take_runner_for_bg_shutdown();
        let mut rt = runtime.borrow_mut();
        rt.input.stop_active_rumble();
        rt.clear_controls();
        rt.audio.flush();
        let remote = rt.remote.take();
        let isolation = rt.session_mode().lan_config().cloned();
        rt.set_session_mode(SessionMode::Local);
        rt.unload_game();
        LanCleanupHandles {
            runner,
            remote,
            isolation,
        }
    };

    let stay_open_for_retry =
        !ui.get_netplay_in_match() && ui.get_netplay_phase() == "ended" && ui.get_netplay_role() == "guest";
    ui.set_netplay_active(false);
    ui.set_netplay_in_match(false);
    ui.set_netplay_open(stay_open_for_retry);
    ui.set_pause_open(false);
    ui.set_netplay_phase("idle".into());
    ui.set_netplay_invite_code("".into());
    ui.set_netplay_invite_qr(slint::Image::default());
    ui.set_netplay_sas_code("".into());
    ui.set_netplay_error_message("".into());
    ui.set_netplay_probe_status("idle".into());
    ui.set_netplay_probe_summary("".into());
    ui.set_netplay_probe_warning(false);
    ui.set_netplay_pending_requests(ModelRc::from(Rc::new(VecModel::<NetplayRequestItem>::default())));
    ui.set_netplay_seats(ModelRc::from(Rc::new(VecModel::<NetplaySeatInfo>::default())));
    ui.set_current_can_save_state(true);
    if ui.get_current_page() == "playing" {
        let ret = ui.get_return_page();
        ui.set_current_page(if ret.is_empty() { "home".into() } else { ret });
    }
    ui.invoke_focus_home();
    handles
}

fn perform_leave_cleanup(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    netplay: &SharedNetplayUi,
    io: &ui_io::UiIo,
) {
    let handles = take_cleanup_handles(ui, runtime, netplay);
    if !handles.is_empty() {
        io.run(
            move || handles.shutdown_blocking("user left netplay room"),
            |_, _, _| {},
        );
    }
}

pub(crate) fn shutdown_for_app_exit(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    netplay: &SharedNetplayUi,
    io: &ui_io::UiIo,
    done: impl FnOnce(&AppWindow) + Send + 'static,
) {
    let handles = take_cleanup_handles(ui, runtime, netplay);
    if handles.is_empty() {
        done(ui);
        return;
    }
    ui.set_busy(true);
    io.run_core(
        move || handles.shutdown_blocking("application exiting"),
        move |ui, _, _| {
            ui.set_busy(false);
            done(ui);
        },
    );
}

pub fn bind_netplay_actions(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    session: &ui_io::Session,
    io: &ui_io::UiIo,
    netplay: &SharedNetplayUi,
) {
    // 详情页 -> 打开房主联机界面（后台读库与校验 NES ROM，绝不在 UI 线程做 IO）
    ui.on_open_netplay_for_detail({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let session = session.clone();
        let io = io.clone();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let detail = ui.get_detail();
            let game_id = detail.game_id.to_string();
            let has_solo = {
                let rt = runtime.borrow();
                rt.has_game() && !rt.is_lan_match()
            };
            ui.set_netplay_in_single_player(has_solo);
            ui.set_netplay_role("host".into());
            ui.set_netplay_error_message("".into());
            ui.set_netplay_open(true);
            netplay.lock().unwrap().is_host_role = true;

            let library = Arc::clone(&session.library);
            let np = Arc::clone(&netplay);
            io.run(
                move || {
                    let ifaces = list_lan_bind_candidates();
                    let entry = library
                        .lock()
                        .unwrap()
                        .entries()
                        .iter()
                        .find(|e| e.id == game_id)
                        .cloned();
                    let game_res = entry.map(|e| {
                        build_selected_game_from_path(e.id, e.title, &e.platform, &e.path)
                    });
                    (ifaces, game_res)
                },
                move |ui, _, (ifaces, game_res)| {
                    let mut st = np.lock().unwrap();
                    apply_interfaces_to_ui(ui, &mut st, ifaces);
                    match game_res {
                        Some(Ok(g)) => apply_selected_game_to_ui(ui, &mut st, g),
                        Some(Err(err)) => {
                            ui.set_netplay_game_supported(false);
                            ui.set_netplay_error_message(err.into());
                        }
                        None => {
                            ui.set_netplay_game_supported(false);
                            ui.set_netplay_error_message("未在游戏库找到该条目".into());
                        }
                    }
                },
            );
        }
    });

    // 快捷菜单 -> 加入联机或返回当前房间
    ui.on_open_netplay_join({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let session = session.clone();
        let io = io.clone();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let active = netplay.lock().unwrap().coordinator.is_active();
            let has_solo = {
                let rt = runtime.borrow();
                rt.has_game() && !rt.is_lan_match()
            };
            ui.set_netplay_in_single_player(has_solo);
            if !active {
                ui.set_netplay_role("guest".into());
                netplay.lock().unwrap().is_host_role = false;
            }
            ui.set_netplay_error_message("".into());
            ui.set_netplay_open(true);

            let library = Arc::clone(&session.library);
            let np = Arc::clone(&netplay);
            let needs_default_game = netplay.lock().unwrap().selected_game.is_none();
            io.run(
                move || {
                    let ifaces = list_lan_bind_candidates();
                    let default_nes = if needs_default_game {
                        library
                            .lock()
                            .unwrap()
                            .entries()
                            .iter()
                            .find(|e| e.platform.eq_ignore_ascii_case("nes"))
                            .cloned()
                            .and_then(|e| {
                                build_selected_game_from_path(e.id, e.title, &e.platform, &e.path).ok()
                            })
                    } else {
                        None
                    };
                    (ifaces, default_nes)
                },
                move |ui, _, (ifaces, default_nes)| {
                    let mut st = np.lock().unwrap();
                    apply_interfaces_to_ui(ui, &mut st, ifaces);
                    if let Some(g) = default_nes {
                        apply_selected_game_to_ui(ui, &mut st, g);
                    }
                },
            );
        }
    });

    ui.on_netplay_open_room({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_netplay_open(true);
            }
        }
    });

    ui.on_netplay_switch_role({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move |role| {
            let Some(ui) = weak.upgrade() else { return };
            if netplay.lock().unwrap().coordinator.is_active() {
                return;
            }
            netplay.lock().unwrap().is_host_role = role == "host";
            ui.set_netplay_role(role);
            ui.set_netplay_error_message("".into());
        }
    });

    ui.on_netplay_cycle_iface({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move |delta| {
            let Some(ui) = weak.upgrade() else { return };
            let len = netplay.lock().unwrap().interfaces.len() as i32;
            if len > 0 {
                let next = (ui.get_netplay_iface_index() + delta).rem_euclid(len);
                ui.set_netplay_iface_index(next);
            }
        }
    });

    ui.on_netplay_step_delay({
        let weak = ui.as_weak();
        move |delta| {
            if let Some(ui) = weak.upgrade() {
                let next = (ui.get_netplay_delay_frames() + delta).clamp(0, 6);
                ui.set_netplay_delay_frames(next);
            }
        }
    });

    ui.on_netplay_exit_single_player_first({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.invoke_exit_game(false);
            }
        }
    });

    ui.on_netplay_pick_local_rom({
        let weak = ui.as_weak();
        let io = io.clone();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let title = if ui.get_is_english() {
                "Select Local NES ROM"
            } else {
                "选择本地 NES ROM"
            };
            let io = io.clone();
            let np = Arc::clone(&netplay);
            pick_file_async(
                &ui,
                "NES ROM",
                &["nes", "NES", "unf", "UNF"],
                None,
                title,
                move |ui, picked| {
                    ui.set_netplay_error_message("".into());
                    let np_done = Arc::clone(&np);
                    io.run(
                        move || {
                            let title = picked
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("NES ROM")
                                .to_owned();
                            build_selected_game_from_path(
                                format!("lan-{}", title),
                                title,
                                "nes",
                                &picked,
                            )
                        },
                        move |ui, _, res| match res {
                            Ok(game) => {
                                let mut st = np_done.lock().unwrap();
                                apply_selected_game_to_ui(ui, &mut st, game);
                            }
                            Err(e) => ui.set_netplay_error_message(e.into()),
                        },
                    );
                },
            );
        }
    });

    // 创建房间（Host）
    ui.on_netplay_create_room({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let io = io.clone();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if runtime.borrow().has_game() {
                ui.set_netplay_error_message("请先退出当前单机游戏后再创建联机房间".into());
                return;
            }
            let Some(game) = netplay.lock().unwrap().selected_game.clone() else {
                ui.set_netplay_error_message("请先选择一个本地 NES 游戏文件".into());
                return;
            };
            let bind_ip = {
                let st = netplay.lock().unwrap();
                let idx = ui.get_netplay_iface_index().max(0) as usize;
                st.interfaces
                    .get(idx)
                    .map(|i| i.ip)
                    .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
            };
            let delay_frames = ui.get_netplay_delay_frames().clamp(0, 6) as u32;
            let host_name = {
                let raw = ui.get_netplay_nickname().trim().to_owned();
                if raw.is_empty() { "Host".into() } else { raw }
            };
            let display_opts = runtime.borrow().display_profiles.effective("nes", "nes");
            let (pending_slot, expected_gen) = {
                let mut st = netplay.lock().unwrap();
                if st.op_in_flight {
                    return;
                }
                st.op_in_flight = true;
                st.session_gen = st.session_gen.wrapping_add(1);
                (Arc::clone(&st.pending_worker), st.session_gen)
            };
            let np = Arc::clone(&netplay);
            let io_cleanup = io.clone();
            ui.set_netplay_error_message("".into());

            io.run(
                move || {
                    let bin = resolve_worker_executable()?;
                    let profile = netplay_profile_for("nes")
                        .ok_or_else(|| "missing NES netplay profile".to_owned())?;
                    let id = RoomIdentity::generate_ephemeral().map_err(|e| e.to_string())?;
                    let mut room_id = [0u8; 16];
                    rand::thread_rng().fill_bytes(&mut room_id);
                    let mut fp = game.fingerprint.clone();
                    fp.max_players = profile.max_players;
                    let factory = remote_worker_factory_with_handle(
                        bin,
                        game.rom_path.clone(),
                        format!("lan-host-{}", std::process::id()),
                        profile.warmup_frames,
                        display_opts,
                        Some(pending_slot),
                    );
                    let (runner, init_snap) = LiveMatchRunner::start_host(
                        LiveHostLaunchConfig {
                            bind_addr: SocketAddr::new(bind_ip, 0),
                            identity: id.clone(),
                            host_cfg: HostConfig {
                                host_name,
                                room_id,
                                host_cert_fingerprint: id.cert_fingerprint,
                                fingerprint: fp,
                                delay_frames,
                                warmup_frames: profile.warmup_frames,
                                checkpoint_interval: profile.checkpoint_interval,
                                allow_manual_endpoints: true,
                                digest_timeout_ms: 5_000,
                                liveness_timeout_ms: 10_000,
                            },
                            rom_sha256_hex: game.rom_sha256_hex.clone(),
                            record_trace: true,
                        },
                        factory,
                    )
                    .map_err(|e| e.to_string())?;
                    let mut tok = [0u8; 16];
                    rand::thread_rng().fill_bytes(&mut tok);
                    let _ = runner.send(LiveCommand::IssueInvite {
                        seat_token: tok,
                        ttl_secs: UI_INVITE_TTL_SECS,
                    });
                    Ok::<_, String>((runner, init_snap, tok))
                },
                move |ui, _, res| {
                    let obsolete = {
                        let mut st = np.lock().unwrap();
                        st.op_in_flight = false;
                        match res {
                            Ok((runner, init_snap, tok)) => {
                                if st.session_gen != expected_gen {
                                    Some(Ok(runner))
                                } else {
                                    st.current_invite_token = Some(tok);
                                    st.last_rendered_invite_code.clear();
                                    st.last_rendered_seats.clear();
                                    st.last_rendered_requests.clear();
                                    st.entered_playing_epoch = 0;
                                    let prev = st.coordinator.attach(
                                        runner,
                                        init_snap.clone(),
                                        Some(Arc::new(PersonalAccessAudit::default())),
                                    );
                                    ui.set_netplay_active(true);
                                    publish_netplay_snapshot_to_ui(ui, &mut st, &init_snap);
                                    prev.map(Ok)
                                }
                            }
                            Err(err) => Some(Err(err)),
                        }
                    };
                    match obsolete {
                        Some(Ok(old_runner)) => {
                            io_cleanup.run(
                                move || old_runner.shutdown("replaced or aborted before attach"),
                                |_, _, _| {},
                            );
                        }
                        Some(Err(err)) => ui.set_netplay_error_message(err.into()),
                        None => {}
                    }
                },
            );
        }
    });

    // 加入房间（Guest：路径 A 邀请码 or 路径 B 手动端点+指纹）
    ui.on_netplay_join_room({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let io = io.clone();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if runtime.borrow().has_game() {
                ui.set_netplay_error_message("请先退出当前单机游戏后再加入联机房间".into());
                return;
            }
            let Some(game) = netplay.lock().unwrap().selected_game.clone() else {
                ui.set_netplay_error_message("请先点击「选本地ROM」选择您的合法 NES 卡带文件".into());
                return;
            };
            let guest_name = {
                let raw = ui.get_netplay_nickname().trim().to_owned();
                if raw.is_empty() { "Guest".into() } else { raw }
            };
            let mode_str = ui.get_netplay_join_mode().to_string();
            let inv_raw = ui.get_netplay_join_invite_input().to_string();
            let addr_raw = ui.get_netplay_join_addr_input().to_string();
            let fp_raw = ui.get_netplay_join_fp_input().to_string();
            let display_opts = runtime.borrow().display_profiles.effective("nes", "nes");
            let (pending_slot, expected_gen) = {
                let mut st = netplay.lock().unwrap();
                if st.op_in_flight {
                    return;
                }
                st.op_in_flight = true;
                st.session_gen = st.session_gen.wrapping_add(1);
                (Arc::clone(&st.pending_worker), st.session_gen)
            };
            let np = Arc::clone(&netplay);
            let io_cleanup = io.clone();
            ui.set_netplay_error_message("".into());

            io.run(
                move || {
                    let bin = resolve_worker_executable()?;
                    let profile = netplay_profile_for("nes")
                        .ok_or_else(|| "missing NES netplay profile".to_owned())?;
                    let (server_addr, expected_fp, join_mode) = if mode_str == "invite" {
                        let compact: String = inv_raw.split_whitespace().collect();
                        let inv = OfflineInvite::decode_compact(&compact, unix_now_s())
                            .map_err(|e| describe_invite_decode_error(&inv_raw, e))?;
                        (
                            inv.endpoint,
                            inv.host_cert_fingerprint,
                            GuestJoinMode::OfflineInvite(inv),
                        )
                    } else {
                        let addr: SocketAddr = addr_raw
                            .trim()
                            .parse()
                            .map_err(|_| "请输入有效的房主 IP:端口（如 192.168.1.10:52345）".to_owned())?;
                        let fp = parse_fingerprint(&fp_raw)
                            .map_err(|_| "证书指纹格式无效，请完整粘贴 64 位十六进制指纹".to_owned())?;
                        (
                            addr,
                            fp,
                            GuestJoinMode::ManualEndpoint {
                                guest_name: guest_name.clone(),
                                host_cert_fingerprint: fp,
                            },
                        )
                    };
                    let mut fp = game.fingerprint.clone();
                    fp.max_players = profile.max_players;
                    let factory = remote_worker_factory_with_handle(
                        bin,
                        game.rom_path.clone(),
                        format!("lan-guest-{}", std::process::id()),
                        profile.warmup_frames,
                        display_opts,
                        Some(pending_slot),
                    );
                    let (runner, init_snap) = LiveMatchRunner::start_guest(
                        LiveGuestLaunchConfig {
                            server_addr,
                            expected_host_cert_fp: expected_fp,
                            guest_name,
                            join_mode,
                            fingerprint: fp,
                            rom_sha256_hex: game.rom_sha256_hex.clone(),
                            record_trace: true,
                        },
                        factory,
                    )
                    .map_err(|e| format!("连接房间失败：{e}"))?;
                    Ok::<_, String>((runner, init_snap))
                },
                move |ui, _, res| {
                    let obsolete = {
                        let mut st = np.lock().unwrap();
                        st.op_in_flight = false;
                        match res {
                            Ok((runner, init_snap)) => {
                                if st.session_gen != expected_gen {
                                    Some(Ok(runner))
                                } else {
                                    st.entered_playing_epoch = 0;
                                    st.last_rendered_seats.clear();
                                    st.last_rendered_requests.clear();
                                    let prev = st.coordinator.attach(
                                        runner,
                                        init_snap.clone(),
                                        Some(Arc::new(PersonalAccessAudit::default())),
                                    );
                                    ui.set_netplay_active(true);
                                    publish_netplay_snapshot_to_ui(ui, &mut st, &init_snap);
                                    prev.map(Ok)
                                }
                            }
                            Err(err) => Some(Err(err)),
                        }
                    };
                    match obsolete {
                        Some(Ok(old_runner)) => {
                            io_cleanup.run(
                                move || old_runner.shutdown("replaced or aborted before attach"),
                                |_, _, _| {},
                            );
                        }
                        Some(Err(err)) => ui.set_netplay_error_message(err.into()),
                        None => {}
                    }
                },
            );
        }
    });

    ui.on_netplay_refresh_invite({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut tok = [0u8; 16];
            rand::thread_rng().fill_bytes(&mut tok);
            let mut st = netplay.lock().unwrap();
            if let Some(old) = st.current_invite_token.replace(tok) {
                let _ = st.coordinator.send(LiveCommand::RevokeInvite { seat_token: old });
            }
            if let Err(e) = st.coordinator.send(LiveCommand::IssueInvite {
                seat_token: tok,
                ttl_secs: UI_INVITE_TTL_SECS,
            }) {
                ui.set_netplay_error_message(e.into());
            }
        }
    });

    ui.on_netplay_revoke_invite({
        let netplay = Arc::clone(netplay);
        move || {
            let mut st = netplay.lock().unwrap();
            if let Some(tok) = st.current_invite_token.take() {
                let _ = st.coordinator.send(LiveCommand::RevokeInvite { seat_token: tok });
            }
        }
    });

    ui.on_netplay_copy_invite({
        let weak = ui.as_weak();
        let io = io.clone();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut code = ui.get_netplay_invite_code().to_string();
            if code.is_empty() {
                let mut st = netplay.lock().unwrap();
                if let Some(snap) = st.coordinator.refresh_snapshot_now() {
                    publish_netplay_snapshot_to_ui(&ui, &mut st, &snap);
                }
                code = ui.get_netplay_invite_code().to_string();
            }
            if code.is_empty() {
                ui.set_toast(
                    if ui.get_is_english() {
                        "Invite token initializing, try again in 1s"
                    } else {
                        "邀请码生成中，请稍候 1 秒再复制"
                    }
                    .into(),
                );
                return;
            }
            io.run(
                move || copy_text_to_clipboard(&code),
                |ui, _, res| {
                    if res.is_ok() {
                        ui.set_toast(
                            if ui.get_is_english() { "Invite copied" } else { "已复制一次性邀请码" }
                                .into(),
                        );
                    }
                },
            );
        }
    });

    ui.on_netplay_paste_clipboard({
        let weak = ui.as_weak();
        let io = io.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_netplay_error_message("".into());
            io.run(paste_text_from_clipboard, |ui, _, res| match res {
                Ok(raw) => match classify_clipboard_netplay_text(&raw) {
                    Some(ClipboardNetplayKind::Invite(code)) => {
                        ui.set_netplay_join_mode("invite".into());
                        ui.set_netplay_join_invite_input(code.into());
                        ui.set_toast(
                            if ui.get_is_english() {
                                "Invite pasted from clipboard"
                            } else {
                                "已从剪贴板填入 rbnp1 邀请码"
                            }
                            .into(),
                        );
                    }
                    Some(ClipboardNetplayKind::EndpointPair { addr, fp }) => {
                        ui.set_netplay_join_mode("manual".into());
                        ui.set_netplay_join_addr_input(addr.into());
                        ui.set_netplay_join_fp_input(fp.into());
                        ui.set_toast(
                            if ui.get_is_english() {
                                "Endpoint & cert filled (Path B)"
                            } else {
                                "已自动拆分填入路径 B 直连信息"
                            }
                            .into(),
                        );
                    }
                    Some(ClipboardNetplayKind::Raw(txt)) => {
                        if ui.get_netplay_join_mode() == "manual" {
                            if txt.parse::<SocketAddr>().is_ok() {
                                ui.set_netplay_join_addr_input(txt.into());
                            } else {
                                ui.set_netplay_join_fp_input(txt.into());
                            }
                        } else {
                            ui.set_netplay_join_invite_input(txt.into());
                        }
                    }
                    None => ui.set_toast(
                        if ui.get_is_english() {
                            "Clipboard is empty"
                        } else {
                            "剪贴板为空，请先在房主端复制"
                        }
                        .into(),
                    ),
                },
                Err(e) => ui.set_netplay_error_message(e.into()),
            });
        }
    });

    ui.on_netplay_copy_endpoint({
        let weak = ui.as_weak();
        let io = io.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let ep = ui.get_netplay_host_endpoint().to_string();
            let fp = ui.get_netplay_host_fingerprint().to_string();
            if ep.is_empty() {
                return;
            }
            let payload = format!("{ep} | {fp}");
            io.run(
                move || copy_text_to_clipboard(&payload),
                |ui, _, res| {
                    if res.is_ok() {
                        ui.set_toast(
                            if ui.get_is_english() {
                                "Endpoint & cert fingerprint copied"
                            } else {
                                "已复制直连地址与证书指纹"
                            }
                            .into(),
                        );
                    }
                },
            );
        }
    });

    ui.on_netplay_approve_request({
        let netplay = Arc::clone(netplay);
        move |cid| {
            let _ = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::ApproveManualConnection { conn_id: cid as u64 });
        }
    });

    ui.on_netplay_reject_request({
        let netplay = Arc::clone(netplay);
        move |cid| {
            let _ = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::RejectManualConnection { conn_id: cid as u64 });
        }
    });

    ui.on_netplay_test_input({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut st = netplay.lock().unwrap();
            st.test_flash_until = Some(Instant::now() + Duration::from_millis(600));
            if let Some(snap) = st.coordinator.refresh_snapshot_now() {
                publish_netplay_snapshot_to_ui(&ui, &mut st, &snap);
            }
        }
    });

    ui.on_netplay_swap_seats({
        let netplay = Arc::clone(netplay);
        move || {
            let _ = netplay.lock().unwrap().coordinator.send(LiveCommand::SwapSeats);
        }
    });

    ui.on_netplay_toggle_ready({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let next = !ui.get_netplay_local_ready();
            let _ = netplay.lock().unwrap().coordinator.send(LiveCommand::SetReady(next));
        }
    });

    ui.on_netplay_run_probe({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_netplay_probe_status("probing".into());
            let _ = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::RunDelayProbe(DelayProbeConfig::default()));
        }
    });

    ui.on_netplay_start_match({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if let Err(e) = netplay.lock().unwrap().coordinator.send(LiveCommand::StartMatch) {
                ui.set_netplay_error_message(e.into());
            }
        }
    });

    ui.on_netplay_request_pause({
        let netplay = Arc::clone(netplay);
        move || {
            let _ = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::RequestPause(PauseReason::UserMenu));
        }
    });

    ui.on_netplay_request_resume({
        let netplay = Arc::clone(netplay);
        move |delay| {
            let _ = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::RequestResume {
                    new_delay: delay.clamp(0, 6) as u32,
                });
        }
    });

    ui.on_netplay_request_rematch({
        let netplay = Arc::clone(netplay);
        move || {
            let _ = netplay.lock().unwrap().coordinator.send(LiveCommand::RequestRematch);
        }
    });

    ui.on_netplay_toggle_hud({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_netplay_hud_enabled(!ui.get_netplay_hud_enabled());
            }
        }
    });

    ui.on_netplay_export_trace({
        let weak = ui.as_weak();
        let io = io.clone();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let title = if ui.get_is_english() {
                "Select Export Folder"
            } else {
                "选择日志导出文件夹"
            };
            let io = io.clone();
            let netplay = Arc::clone(&netplay);
            pick_folder_async(&ui, None, title, move |_ui, dir| {
                let bytes = netplay
                    .lock()
                    .unwrap()
                    .coordinator
                    .latest_snapshot()
                    .and_then(|s| s.exported_trace_bytes.clone());
                let Some(payload) = bytes else { return };
                io.run(
                    move || {
                        retrobox_netplay::timeline::OfflineTraceLog::decode(&payload)
                            .map_err(|e| format!("invalid trace payload: {e}"))?;
                        let ts = unix_now_s();
                        let out = dir.join(format!("retrobox-desync-{ts}.trace"));
                        std::fs::write(&out, payload)
                            .map_err(|e| format!("write trace failed: {e}"))?;
                        Ok::<_, String>(out)
                    },
                    |ui, _, res| match res {
                        Ok(p) => ui.set_toast(format!("Trace saved: {}", p.display()).into()),
                        Err(e) => ui.set_netplay_error_message(e.into()),
                    },
                );
            });
        }
    });

    ui.on_netplay_leave_room({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let io = io.clone();
        let netplay = Arc::clone(netplay);
        move || {
            if let Some(ui) = weak.upgrade() {
                perform_leave_cleanup(&ui, &runtime, &netplay, &io);
            }
        }
    });
}

#[cfg(test)]
mod netplay_ui_tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn lan_interfaces_list_is_non_empty_and_strictly_filtered() {
        let list = list_lan_bind_candidates();
        assert!(!list.is_empty());
        assert!(list.iter().any(|i| i.ip == IpAddr::V4(Ipv4Addr::LOCALHOST)));
        for item in &list {
            assert!(retrobox_netplay::invite::is_allowed_lan_ip(item.ip));
        }
    }

    #[test]
    fn phase_slug_covers_all_session_phases() {
        assert_eq!(phase_slug(None), "idle");
        assert_eq!(phase_slug(Some(SessionPhase::Listening)), "listening");
        assert_eq!(phase_slug(Some(SessionPhase::Lobby)), "lobby");
        assert_eq!(phase_slug(Some(SessionPhase::Running)), "running");
        assert_eq!(phase_slug(Some(SessionPhase::Paused { barrier_frame: 10 })), "paused");
        assert_eq!(
            phase_slug(Some(SessionPhase::Desynced {
                checkpoint_frame: 59,
                last_verified_digest: 0,
            })),
            "desynced"
        );
        assert_eq!(phase_slug(Some(SessionPhase::Ending)), "ended");
    }

    #[test]
    fn build_selected_game_rejects_unverified_non_nes_platforms() {
        let err = build_selected_game_from_path(
            "g1".into(),
            "SNES Sample".into(),
            "snes",
            Path::new("/tmp/missing.sfc"),
        )
        .unwrap_err();
        assert!(err.contains("NES"));
    }

    #[test]
    fn classify_clipboard_handles_invite_endpoint_pair_and_diagnostics() {
        assert_eq!(classify_clipboard_netplay_text("  \n "), None);
        assert_eq!(
            classify_clipboard_netplay_text("  rbnp1:dead beef\n"),
            Some(ClipboardNetplayKind::Invite("rbnp1:deadbeef".into()))
        );
        let fp = format_fingerprint(&[0xAB; 32]);
        assert_eq!(
            classify_clipboard_netplay_text(&format!("127.0.0.1:54449 | {fp}")),
            Some(ClipboardNetplayKind::EndpointPair {
                addr: "127.0.0.1:54449".into(),
                fp,
            })
        );
        assert!(describe_invite_decode_error("", InviteError::InvalidFormat).contains("粘贴"));
        assert!(describe_invite_decode_error("127.0.0.1:54449 | abcd", InviteError::InvalidFormat).contains("路径 B"));
        assert!(describe_invite_decode_error("rbnp1:aa", InviteError::Expired).contains("已过期"));
    }
}
