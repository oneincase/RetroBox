//! Android LAN netplay UI bindings (`StartupWindow` <-> `NetplayBgPool` <-> `AndroidNetplayCoordinator`).

use crate::netplay_lobby::{self, LanBindInterface, Listing};
use crate::netplay_worker::{
    android_unsupported_lan_game, android_worker_factory, build_android_selected_game_meta,
    classify_clipboard_netplay_text, describe_invite_decode_error, format_live_hud_banner,
    inspect_android_lan_game_for_room, lan_tmp_parent, next_arcade_core, phase_slug,
    render_qr_slint_image, sha256_file_hex, unix_now_s, AndroidLanSelectedGame,
    AndroidNetplayCoordinator, ClipboardNetplayKind, SpawnedAndroidMatchHandle,
};
use super::session::Host;
use super::{
    GameRow, LibraryGame, NetplayRecommendGame, NetplayRequestItem, NetplayRoomCard,
    NetplaySeatInfo, StartupWindow,
};
use rand::RngCore;
use retrobox_domain::netplay::{
    lan_arcade_set, lan_game_profile, netplay_profile_for, ArcadeRoute, NetplayPortInput,
    PersonalAccessAudit, NETPLAY_PORTS,
};
use retrobox_emulator::libretro::set_system_directory;
use retrobox_netplay::compat::FieldPresenceDigest;
use retrobox_netplay::diagnostics::DelayProbeConfig;
use retrobox_netplay::invite::{format_fingerprint, parse_fingerprint, OfflineInvite, RoomIdentity};
use retrobox_netplay::live::{LiveCommand, LiveGuestLaunchConfig, LiveHostLaunchConfig, LiveMatchRunner, LiveStatusSnapshot};
use retrobox_netplay::protocol::{PauseReason, SeatOwner};
use retrobox_netplay::session::{GuestJoinMode, HostConfig, SessionPhase};
use retrobox_netplay::timeline::OfflineTraceLog;
use slint::{Color, ComponentHandle, Image, Model, ModelRc, SharedString, VecModel};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const UI_INVITE_TTL_SECS: u64 = 600;
const MAX_LAN_PICK_BYTES: u64 = 64 * 1024 * 1024;
const BG_POOL_WORKERS: usize = 3;

pub type SharedAndroidNetplay = Arc<Mutex<NetplayUiState>>;

#[derive(Clone)]
pub struct BgPool {
    tx: mpsc::SyncSender<Box<dyn FnOnce() + Send + 'static>>,
}

impl BgPool {
    pub fn start(name: &str) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Box<dyn FnOnce() + Send + 'static>>(32);
        let rx = Arc::new(Mutex::new(rx));
        for idx in 0..BG_POOL_WORKERS {
            let rx_worker = Arc::clone(&rx);
            let _ = std::thread::Builder::new()
                .name(format!("{name}-{idx}"))
                .spawn(move || loop {
                    let job = {
                        let guard = rx_worker.lock().unwrap();
                        guard.recv()
                    };
                    match job {
                        Ok(task) => task(),
                        Err(_) => break,
                    }
                });
        }
        Self { tx }
    }

    pub fn spawn(&self, task: impl FnOnce() + Send + 'static) -> bool {
        self.tx.try_send(Box::new(task)).is_ok()
    }
}

#[derive(Default)]
struct RoomListing {
    handle: Mutex<Option<Listing>>,
    revision: AtomicU64,
}

type SeatRenderKey = (i32, bool, bool, String, String, bool);

pub struct NetplayUiState {
    pub coordinator: AndroidNetplayCoordinator,
    pub selected_game: Option<AndroidLanSelectedGame>,
    pub guest_game: Arc<Mutex<Option<AndroidLanSelectedGame>>>,
    pub interfaces: Vec<LanBindInterface>,
    listing: Arc<RoomListing>,
    pub pending_worker: Arc<Mutex<Option<SpawnedAndroidMatchHandle>>>,
    pub required_game: Option<(String, String, Option<String>)>,
    pub required_files: Option<String>,
    pub required_route: Option<ArcadeRoute>,
    pub required_bios: Option<[u8; 32]>,
    pub session_gen: u64,
    pub op_in_flight: bool,
    pub is_host_role: bool,
    pub entered_playing_epoch: u64,
    pub requested_invite_revision: u64,
    pub last_rendered_invite_code: String,
    pub last_rendered_seats: Vec<SeatRenderKey>,
    pub last_rendered_requests: Vec<(u64, String, u32)>,
    pub test_flash_until: Option<Instant>,
    pub last_phase: Option<SessionPhase>,
    pub listed: bool,
    pub picked_temp_files: Vec<PathBuf>,
}

impl Default for NetplayUiState {
    fn default() -> Self {
        Self::new()
    }
}

impl NetplayUiState {
    pub fn new() -> Self {
        Self {
            coordinator: AndroidNetplayCoordinator::new(),
            selected_game: None,
            guest_game: Arc::default(),
            interfaces: Vec::new(),
            listing: Arc::default(),
            pending_worker: Arc::default(),
            required_game: None,
            required_files: None,
            required_route: None,
            required_bios: None,
            session_gen: 0,
            op_in_flight: false,
            is_host_role: true,
            entered_playing_epoch: 0,
            requested_invite_revision: 0,
            last_rendered_invite_code: String::new(),
            last_rendered_seats: Vec::new(),
            last_rendered_requests: Vec::new(),
            test_flash_until: None,
            last_phase: None,
            listed: false,
            picked_temp_files: Vec::new(),
        }
    }
}

fn set_android_multicast_lock(host: &Host, enabled: bool) {
    let Ok(mut env) = host.vm.attach_current_thread() else {
        return;
    };
    let _ = env.call_method(
        &host.activity,
        "setMulticastLock",
        "(Z)V",
        &[jni::objects::JValue::Bool(u8::from(enabled))],
    );
    let _ = env.exception_clear();
}

fn scan_qr_via_android(host: &Host, is_english: bool) -> Result<Option<String>, String> {
    let mut env = host.vm.attach_current_thread().map_err(|e| e.to_string())?;
    let obj = env
        .call_method(
            &host.activity,
            "scanQrCode",
            "(Z)Ljava/lang/String;",
            &[jni::objects::JValue::Bool(u8::from(is_english))],
        )
        .and_then(|v| v.l())
        .map_err(|e| {
            let _ = env.exception_clear();
            e.to_string()
        })?;
    if obj.is_null() {
        return Ok(None);
    }
    let jstr = jni::objects::JString::from(obj);
    let s = env
        .get_string(&jstr)
        .map(|v| v.to_string_lossy().trim().to_owned())
        .map_err(|e| e.to_string())?;
    Ok(if s.is_empty() { None } else { Some(s) })
}

pub(crate) fn is_lan_eligible_ext(platform: &str, ext: &str) -> bool {
    match platform {
        "nes" => matches!(ext, "nes" | "unf" | "unif"),
        "snes" => matches!(ext, "sfc" | "smc"),
        "megadrive" => matches!(ext, "md" | "gen"),
        "pce" => ext == "pce",
        "atari2600" => ext == "a26",
        "arcade" => matches!(ext, "zip" | "7z"),
        _ => false,
    }
}

/// Filters scanned Android library `GameRow` entries into sorted netplay recommendations (no disk IO).
pub fn refresh_recommended_games(w: &StartupWindow) {
    let games = w.get_games();
    let mut recs: Vec<(bool, String, String, NetplayRecommendGame)> = Vec::new();
    for i in 0..games.row_count() {
        let Some(row) = games.row_data(i) else { continue };
        let plat = row.platform.as_str();
        let ext_lower = row.ext.as_str().to_ascii_lowercase();
        let Some(profile) = netplay_profile_for(plat) else { continue };
        if !is_lan_eligible_ext(plat, &ext_lower) {
            continue;
        }
        let item = NetplayRecommendGame {
            game_id: format!("{}/{}", row.platform, row.hash).into(),
            library_index: i as i32,
            title: row.title,
            platform: row.platform,
            badge: row.badge,
            core_label: profile.library_name.into(),
            art_color: row.art_color,
            cover: row.cover,
        };
        recs.push((row.favorite, row.last.to_string(), item.title.to_lowercase(), item));
    }
    recs.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.0.cmp(&a.0))
            .then_with(|| a.2.cmp(&b.2))
    });
    let items: Vec<NetplayRecommendGame> = recs.into_iter().take(36).map(|(_, _, _, it)| it).collect();
    w.set_netplay_recommended(ModelRc::from(std::rc::Rc::new(VecModel::from(items))));
}

fn game_to_library_item(g: &AndroidLanSelectedGame, cover: Image, art: Color) -> LibraryGame {
    LibraryGame {
        game_id: g.game_id.clone().into(),
        lan_supported: true,
        title: g.title.clone().into(),
        platform: crate::platforms::display_for(&g.platform).into(),
        art_color: art,
        cover,
        backdrop: Image::default(),
        favorite: false,
        last_played_at: 0,
        has_auto: false,
        save_count: 0,
        bios_missing: false,
        core_missing: false,
    }
}

fn apply_interfaces_to_ui(
    ui: &StartupWindow,
    state: &mut NetplayUiState,
    ifaces: Vec<LanBindInterface>,
) {
    let labels: Vec<SharedString> = ifaces.iter().map(|i| SharedString::from(i.label.as_str())).collect();
    state.interfaces = ifaces;
    let model = std::rc::Rc::new(VecModel::from(labels));
    ui.set_netplay_interfaces(ModelRc::from(model));
    let cur = ui.get_netplay_iface_index();
    if cur < 0 || (cur as usize) >= state.interfaces.len() {
        ui.set_netplay_iface_index(0);
    }
}

fn apply_selected_game_to_ui(
    ui: &StartupWindow,
    state: &mut NetplayUiState,
    game: AndroidLanSelectedGame,
    cover: Image,
    art: Color,
) {
    let supported = true;
    let short_sha = if game.rom_sha256_hex.len() >= 12 {
        game.rom_sha256_hex[..12].to_owned()
    } else {
        game.rom_sha256_hex.clone()
    };
    let label = game
        .arcade_set
        .as_ref()
        .zip(game.arcade_route)
        .map(|(set, route)| format!("{} · {set}", route.label(set)))
        .unwrap_or_else(|| {
            game.arcade_set
                .as_deref()
                .map(retrobox_domain::netplay::arcade_label)
                .map(str::to_owned)
                .unwrap_or_default()
        });
    let item = game_to_library_item(&game, cover, art);
    ui.set_netplay_arcade_label(label.into());
    ui.set_netplay_next_core(next_arcade_core(&game).into());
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
        format!(
            "{} ({})",
            game.title,
            &game.rom_sha256_hex[..8.min(game.rom_sha256_hex.len())]
        )
        .into(),
    );
    state.selected_game = Some(game);
}

fn accept_local_game(
    ui: &StartupWindow,
    state: &mut NetplayUiState,
    game: AndroidLanSelectedGame,
    cover: Image,
    art: Color,
) {
    let fp = game.fingerprint.clone();
    *state.guest_game.lock().unwrap() = Some(game.clone());
    apply_selected_game_to_ui(ui, state, game, cover, art);
    ui.set_netplay_needs_game(false);
    let _ = state.coordinator.send(LiveCommand::SelectGame(Box::new(fp)));
}

fn hex_string(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn copy_text_to_android_clipboard(host: &Host, text: &str) -> Result<(), String> {
    let mut env = host.vm.attach_current_thread().map_err(|e| e.to_string())?;
    let jtxt = env.new_string(text).map_err(|e| e.to_string())?;
    let ok = env
        .call_method(
            &host.activity,
            "copyToClipboard",
            "(Ljava/lang/String;)Z",
            &[jni::objects::JValue::Object(&jtxt)],
        )
        .and_then(|v| v.z())
        .map_err(|e| {
            let _ = env.exception_clear();
            e.to_string()
        })?;
    if ok {
        Ok(())
    } else {
        Err("无法写入系统剪贴板".into())
    }
}

fn paste_text_from_android_clipboard(host: &Host) -> Result<String, String> {
    let mut env = host.vm.attach_current_thread().map_err(|e| e.to_string())?;
    let obj = env
        .call_method(&host.activity, "pasteFromClipboard", "()Ljava/lang/String;", &[])
        .and_then(|v| v.l())
        .map_err(|e| {
            let _ = env.exception_clear();
            e.to_string()
        })?;
    if obj.is_null() {
        return Ok(String::new());
    }
    let jstr = jni::objects::JString::from(obj);
    let rust_str = env
        .get_string(&jstr)
        .map(|s| s.to_string_lossy().trim().to_owned())
        .map_err(|e| e.to_string())?;
    Ok(rust_str)
}

fn pick_lan_rom_via_saf(host: &Host, generation: u64) -> Result<(String, PathBuf), String> {
    let mut env = host.vm.attach_current_thread().map_err(|e| e.to_string())?;
    let picked = env
        .call_method(
            &host.activity,
            "pickNes",
            "(Z)Ljava/lang/String;",
            &[jni::objects::JValue::Bool(0)],
        )
        .and_then(|v| v.l())
        .map_err(|e| {
            let _ = env.exception_clear();
            e.to_string()
        })?;
    if picked.is_null() {
        return Err("已取消选择文件".into());
    }
    let name_j = jni::objects::JString::from(picked);
    let name = env
        .get_string(&name_j)
        .map(|s| s.to_string_lossy().into_owned())
        .map_err(|e| e.to_string())?;
    let clean_name: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | '\0') { '_' } else { c })
        .collect();
    if clean_name.trim().is_empty() {
        let _ = env.call_method(&host.activity, "closeNes", "()V", &[]);
        return Err("文件名无效".into());
    }

    let jbuf = env.new_byte_array(65536).map_err(|e| e.to_string())?;
    let mut data = Vec::<u8>::new();
    let mut raw = vec![0u8; 65536];
    let read_res = (|| -> Result<(), String> {
        loop {
            let n = env
                .call_method(
                    &host.activity,
                    "readNes",
                    "([BI)I",
                    &[
                        jni::objects::JValue::Object(&jbuf),
                        jni::objects::JValue::Int(raw.len() as i32),
                    ],
                )
                .and_then(|v| v.i())
                .map_err(|e| {
                    let _ = env.exception_clear();
                    format!("读取所选文件失败：{e}")
                })?;
            if n == -1 {
                break;
            }
            if n <= 0 || n as usize > raw.len() {
                return Err("读取 ROM 流返回无效长度".into());
            }
            if (data.len() as u64) + (n as u64) > MAX_LAN_PICK_BYTES {
                return Err("所选联机文件超过 64 MiB 限制".into());
            }
            let signed = unsafe {
                std::slice::from_raw_parts_mut(raw.as_mut_ptr().cast::<i8>(), n as usize)
            };
            env.get_byte_array_region(&jbuf, 0, signed)
                .map_err(|e| format!("读取缓冲失败：{e}"))?;
            data.extend_from_slice(&raw[..n as usize]);
        }
        Ok(())
    })();
    let _ = env.call_method(&host.activity, "closeNes", "()V", &[]);
    let _ = env.exception_clear();
    read_res?;

    let dir = host.root.join("lan-picked").join(format!("g{generation}"));
    fs::create_dir_all(&dir).map_err(|e| format!("创建临时选卡目录失败：{e}"))?;
    let out = dir.join(&clean_name);
    fs::write(&out, &data).map_err(|e| format!("写入临时选卡失败：{e}"))?;
    Ok((clean_name, out))
}

fn inspect_stored_game(
    root: &Path,
    game_id: String,
    title: String,
    platform: String,
    hash: String,
    ext: String,
    route: Option<ArcadeRoute>,
    required_files: Option<bool>,
    en: bool,
) -> Result<AndroidLanSelectedGame, String> {
    let rom = crate::library::rom_for(root, &platform, &hash);
    let display_name = if platform == "arcade" {
        let stem = crate::library::setname_for(root, &platform, &hash)
            .unwrap_or_else(|| "arcade".to_owned());
        format!("{stem}.{ext}")
    } else {
        format!("{title}.{ext}")
    };
    let display_path = rom.with_file_name(display_name);
    let meta = fs::metadata(&rom).map_err(|_| "无法访问本地 ROM 文件".to_owned())?;
    if meta.len() > MAX_LAN_PICK_BYTES {
        return Err("仅支持 64 MiB 以内的已验证 ROM/街机包联机".into());
    }
    let (bytes, sha_hex) = sha256_file_hex(&rom)?;
    let fp = inspect_android_lan_game_for_room(
        root,
        &rom,
        &bytes,
        &display_path,
        route,
        required_files,
        en,
    )?;
    Ok(build_android_selected_game_meta(
        game_id, title, &platform, &rom, sha_hex, fp,
    ))
}

fn find_library_row_visual(w: &StartupWindow, platform: &str, hash: &str) -> (Image, Color) {
    let games = w.get_games();
    let key = format!("{platform}/{hash}");
    for i in 0..games.row_count() {
        if let Some(row) = games.row_data(i) {
            if row.key.as_str() == key {
                return (row.cover, row.art_color);
            }
        }
    }
    (Image::default(), Color::from_rgb_u8(38, 59, 89))
}

fn publish_netplay_snapshot_to_ui(
    ui: &StartupWindow,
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
        format_live_hud_banner(snap, en).unwrap_or_default().into(),
    );

    if let Some(addr) = snap.local_addr {
        ui.set_netplay_host_endpoint(addr.to_string().into());
    }
    if let Some(fp) = snap.cert_fingerprint {
        ui.set_netplay_host_fingerprint(format_fingerprint(&fp).into());
    }

    let left_s = snap.last_invite_expires_unix_s.unwrap_or(0).saturating_sub(unix_now_s());
    let inv_code = if snap.invite_revision == state.requested_invite_revision && left_s > 0 {
        snap.last_invite_code.as_deref().unwrap_or("")
    } else {
        ""
    };
    if inv_code != state.last_rendered_invite_code {
        state.last_rendered_invite_code = inv_code.to_owned();
        ui.set_netplay_invite_code(inv_code.into());
        let qr = if inv_code.is_empty() {
            None
        } else {
            render_qr_slint_image(inv_code)
        };
        ui.set_netplay_invite_qr(qr.unwrap_or_default());
    }
    ui.set_netplay_invite_seconds_left(if inv_code.is_empty() {
        0
    } else {
        left_s.min(i32::MAX as u64) as i32
    });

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
            if en {
                "Local Touch / Gamepad".into()
            } else {
                "本地触屏 / 手柄".into()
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
        snap.seat_owners.iter().position(|o| *o == SeatOwner::Host)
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
        ui.set_netplay_seats(ModelRc::from(std::rc::Rc::new(VecModel::from(seat_items))));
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
        ui.set_netplay_pending_requests(ModelRc::from(std::rc::Rc::new(VecModel::from(reqs))));
    }

    if snap.telemetry.initial_digest_mismatch {
        ui.set_netplay_error_message(ui.get_netplay_hud_summary());
    } else if let Some(err) = &snap.last_error {
        ui.set_netplay_error_message(err.clone().into());
    } else if snap.phase == Some(SessionPhase::Preparing) {
        ui.set_netplay_error_message("".into());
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

struct LanCleanupHandles {
    listing: Arc<RoomListing>,
    runner: Option<LiveMatchRunner>,
    temp_paths: Vec<PathBuf>,
    root: PathBuf,
}

impl LanCleanupHandles {
    fn is_empty(&self) -> bool {
        self.runner.is_none() && self.temp_paths.is_empty()
    }

    fn shutdown_blocking(self, reason: &str) {
        self.listing.handle.lock().unwrap().take();
        if let Some(runner) = self.runner {
            runner.shutdown(reason);
        }
        for p in self.temp_paths {
            let _ = fs::remove_file(&p);
        }
        let _ = retrobox_domain::netplay::remove_dir_no_follow(&self.root.join("lan-picked"));
        let _ = set_system_directory(&self.root);
    }
}

fn take_cleanup_handles(
    ui: &StartupWindow,
    host: &Arc<Host>,
    netplay: &SharedAndroidNetplay,
) -> LanCleanupHandles {
    let handles = {
        let mut st = netplay.lock().unwrap();
        st.session_gen = st.session_gen.wrapping_add(1);
        st.last_phase = None;
        st.entered_playing_epoch = 0;
        st.requested_invite_revision = 0;
        st.last_rendered_invite_code.clear();
        st.last_rendered_seats.clear();
        st.last_rendered_requests.clear();
        st.pending_worker = Arc::default();
        st.required_game = None;
        st.required_files = None;
        st.required_route = None;
        st.required_bios = None;
        ui.set_netplay_required_platform("".into());
        st.guest_game = Arc::default();
        st.listed = false;
        st.listing.revision.fetch_add(1, Ordering::AcqRel);
        ui.set_netplay_needs_game(false);
        ui.set_netplay_public(false);
        let runner = st.coordinator.take_runner_for_bg_shutdown();
        let temp_paths = std::mem::take(&mut st.picked_temp_files);
        LanCleanupHandles {
            listing: std::mem::take(&mut st.listing),
            runner,
            temp_paths,
            root: host.root.clone(),
        }
    };

    host.paused.store(false, Ordering::Release);
    host.controls.lock().unwrap().clear_live_inputs();
    host.input.lock().unwrap().update_full(0, 0, 0, 0, 0, true);
    ui.invoke_raw(8, 0, 0., 0.);

    let stay_open_for_retry =
        !ui.get_netplay_in_match() && ui.get_netplay_phase() == "ended" && ui.get_netplay_role() == "guest";
    ui.set_netplay_active(false);
    ui.set_netplay_in_match(false);
    ui.set_netplay_open(false);
    ui.set_netplay_subview(if stay_open_for_retry { "room" } else { "hub" }.into());
    if ui.get_running() && !host.session_alive.load(Ordering::Acquire) {
        ui.set_running(false);
        ui.set_menu(0);
        ui.set_fast_forward(1);
        ui.set_disc_index(0);
        ui.set_disc_total(0);
        ui.set_frame(Image::default());
        ui.set_frame_display_w(0.0);
        ui.set_frame_display_h(0.0);
        ui.set_running_nearest(true);
        crate::android::reset_perf_hud(ui, "", "");
        ui.set_tab(2);
    }
    if !stay_open_for_retry && ui.get_tab() == 2 {
        ui.invoke_netplay_refresh_rooms();
    }
    ui.set_netplay_phase("idle".into());
    ui.set_netplay_invite_code("".into());
    ui.set_netplay_invite_qr(Image::default());
    ui.set_netplay_sas_code("".into());
    ui.set_netplay_error_message("".into());
    ui.set_netplay_probe_status("idle".into());
    ui.set_netplay_probe_summary("".into());
    ui.set_netplay_probe_warning(false);
    ui.set_netplay_pending_requests(ModelRc::from(std::rc::Rc::new(VecModel::<NetplayRequestItem>::default())));
    ui.set_netplay_seats(ModelRc::from(std::rc::Rc::new(VecModel::<NetplaySeatInfo>::default())));
    handles
}

fn perform_leave_cleanup(
    ui: &StartupWindow,
    host: &Arc<Host>,
    netplay: &SharedAndroidNetplay,
    pool: &BgPool,
) {
    let handles = take_cleanup_handles(ui, host, netplay);
    if !handles.is_empty() {
        let _ = pool.spawn(move || handles.shutdown_blocking("user left netplay room"));
    }
}

pub fn drive_netplay_tick(
    ui: &StartupWindow,
    host: &Arc<Host>,
    netplay: &SharedAndroidNetplay,
    pool: &BgPool,
) {
    let solo_running = ui.get_running() && !ui.get_netplay_in_match();
    if ui.get_netplay_in_single_player() != solo_running {
        ui.set_netplay_in_single_player(solo_running);
    }

    let (snap_opt, active) = {
        let mut st = netplay.lock().unwrap();
        if !st.coordinator.is_active() {
            return;
        }
        if ui.get_netplay_in_match() && ui.get_running() {
            let suppressed = ui.get_netplay_open()
                || ui.get_menu() != 0
                || !host.foreground.load(Ordering::Acquire);
            let mut ports = [NetplayPortInput::default(); NETPLAY_PORTS];
            if !suppressed {
                let (_, raw_ports, _) = host.input.lock().unwrap().take_ports_with_pointer();
                for (dst, src) in ports.iter_mut().zip(raw_ports.iter()) {
                    dst.buttons = src.pressed | src.held;
                    dst.lx = src.lx;
                    dst.ly = src.ly;
                    dst.rx = src.rx;
                    dst.ry = src.ry;
                }
            } else {
                host.controls.lock().unwrap().clear_live_inputs();
                host.input.lock().unwrap().update_full(0, 0, 0, 0, 0, true);
            }
            let platform = st
                .pending_worker
                .lock()
                .unwrap()
                .as_ref()
                .map(|w| w.platform.clone())
                .unwrap_or_default();
            let underruns = st
                .pending_worker
                .lock()
                .unwrap()
                .as_ref()
                .map(|w| w.starvation_events.load(Ordering::Acquire))
                .unwrap_or(0);
            let (snap_opt, changed) = st
                .coordinator
                .tick_inputs(&platform, ports, suppressed, underruns);
            if changed {
                host.controls.lock().unwrap().clear_live_inputs();
                host.input.lock().unwrap().update_full(0, 0, 0, 0, 0, true);
                ui.invoke_raw(8, 0, 0., 0.);
            }
            (snap_opt, true)
        } else {
            (st.coordinator.poll_snapshot_throttled(), true)
        }
    };

    if !active {
        return;
    }
    let Some(snap) = snap_opt else {
        return;
    };

    enum FollowUp {
        None,
        UpdatePublicListing {
            revision: u64,
            meta: Option<netplay_lobby::LanRoomMeta>,
        },
        CheckMatchGame { platform: String, digest: String, generation: u64 },
        DetachedEnded,
    }

    let mut follow_up = FollowUp::None;
    {
        let mut st = netplay.lock().unwrap();
        publish_netplay_snapshot_to_ui(ui, &mut st, &snap);

        if snap.phase != Some(SessionPhase::Checking) {
            ui.set_netplay_needs_game(false);
        }
        if snap.is_host {
            let available = ui.get_netplay_public()
                && snap.epoch == 0
                && matches!(
                    snap.phase,
                    Some(SessionPhase::Listening | SessionPhase::Checking | SessionPhase::Lobby)
                )
                && !snap
                    .seat_owners
                    .iter()
                    .any(|o| matches!(o, SeatOwner::Guest { .. }));
            if available != st.listed {
                st.listed = available;
                let rev = st.listing.revision.fetch_add(1, Ordering::AcqRel) + 1;
                let meta = snap
                    .local_addr
                    .zip(snap.cert_fingerprint)
                    .filter(|_| available)
                    .map(|(addr, cert_fp)| {
                        let nick = ui.get_netplay_nickname().trim().to_owned();
                        let g = st.selected_game.as_ref();
                        let game_title = g.map(|x| x.title.clone()).unwrap_or_else(|| "LAN Match".into());
                        let platform = g
                            .map(|x| crate::platforms::display_for(&x.platform).to_owned())
                            .unwrap_or_else(|| "LAN".into());
                        let core_label = g
                            .and_then(|x| {
                                x.fingerprint
                                    .arcade_set()
                                    .zip(x.fingerprint.arcade_route())
                                    .map(|(set, route)| route.label(set).to_owned())
                                    .or_else(|| x.fingerprint.profile().map(|p| p.library_name.to_owned()))
                            })
                            .unwrap_or_default();
                        netplay_lobby::LanRoomMeta {
                            addr,
                            host_name: if nick.is_empty() { "Host".into() } else { nick },
                            game_title,
                            platform,
                            core_label,
                            cert_fp,
                        }
                    });
                follow_up = FollowUp::UpdatePublicListing {
                    revision: rev,
                    meta,
                };
            }
        } else if st.required_game.is_none() && snap.phase == Some(SessionPhase::Checking) {
            if let (Some(hash), Some(platform)) = (snap.required_game, snap.required_platform.as_ref())
            {
                let digest = hex_string(&hash);
                ui.set_netplay_rom_sha_short(digest[..12].into());
                st.required_files.clone_from(&snap.required_files);
                st.required_route = snap.required_route;
                st.required_bios = snap.required_bios;
                st.required_game = Some((
                    platform.clone(),
                    digest.clone(),
                    snap.required_arcade_set.clone(),
                ));
                let label = snap
                    .required_arcade_set
                    .as_ref()
                    .zip(snap.required_route)
                    .map(|(set, route)| format!("{} · {set}", route.label(set)))
                    .unwrap_or_else(|| crate::platforms::display_for(platform).to_owned());
                ui.set_netplay_required_platform(label.into());
                follow_up = FollowUp::CheckMatchGame {
                    platform: platform.clone(),
                    digest,
                    generation: st.session_gen,
                };
            }
        }

        if matches!(snap.phase, Some(SessionPhase::Ending | SessionPhase::Closing))
            && ui.get_netplay_in_match()
        {
            ui.set_netplay_in_match(false);
            ui.set_running(false);
            ui.set_menu(0);
            ui.set_frame(Image::default());
            ui.set_netplay_open(false);
            ui.set_netplay_subview("room".into());
            ui.set_tab(2);
            st.entered_playing_epoch = 0;
            follow_up = FollowUp::DetachedEnded;
        } else if matches!(snap.phase, Some(SessionPhase::Running))
            && st.entered_playing_epoch != snap.epoch
        {
            let worker_opt = st.pending_worker.lock().unwrap().as_ref().cloned();
            if let Some(worker) = worker_opt {
                let plat_id = worker.platform.clone();
                let title = st
                    .selected_game
                    .as_ref()
                    .map(|g| g.title.clone())
                    .unwrap_or_else(|| "LAN Netplay".into());
                let pad_layout = crate::platforms::find(&plat_id)
                    .map_or(0, |p| p.pad_layout as i32);
                let _ = host.paused.swap(false, Ordering::AcqRel);
                host.controls.lock().unwrap().clear_live_inputs();
                host.input.lock().unwrap().update_full(0, 0, 0, 0, 0, true);
                ui.invoke_raw(8, 0, 0., 0.);
                ui.set_active_platform(plat_id.into());
                ui.set_active_title(title.into());
                ui.set_pad_layout(pad_layout);
                ui.set_touch_screen(false);
                ui.set_screen_mode("".into());
                ui.set_disc_index(0);
                ui.set_disc_total(0);
                ui.set_frame(Image::default());
                ui.set_netplay_in_match(true);
                ui.set_netplay_open(false);
                ui.set_menu(0);
                ui.set_running(true);
                st.entered_playing_epoch = snap.epoch;
            }
        }
    }

    match follow_up {
        FollowUp::None => {}
        FollowUp::DetachedEnded => {
            host.controls.lock().unwrap().clear_live_inputs();
            host.input.lock().unwrap().update_full(0, 0, 0, 0, 0, true);
            ui.invoke_raw(8, 0, 0., 0.);
        }
        FollowUp::UpdatePublicListing { revision, meta } => {
            let listing = Arc::clone(&netplay.lock().unwrap().listing);
            let host_bg = Arc::clone(host);
            let weak = ui.as_weak();
            pool.spawn(move || {
                let mut handle = listing.handle.lock().unwrap();
                if listing.revision.load(Ordering::Acquire) != revision {
                    return;
                }
                *handle = None;
                set_android_multicast_lock(&host_bg, meta.is_some());
                let res = meta.map(netplay_lobby::publish).transpose();
                match res {
                    Ok(h) => *handle = h,
                    Err(e) => {
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            ui.set_netplay_error_message(
                                format!("附近房间发布失败，可使用邀请码：{e}").into(),
                            );
                        });
                    }
                }
            });
        }
        FollowUp::CheckMatchGame {
            platform,
            digest,
            generation,
        } => {
            ui.invoke_netplay_find_game(
                platform.into(),
                digest.into(),
                generation.to_string().into(),
            );
        }
    }
}

pub fn bind_netplay_actions(
    ui: &StartupWindow,
    host: &Arc<Host>,
    netplay: &SharedAndroidNetplay,
    pool: &BgPool,
) {
    ui.set_netplay_nearby(ModelRc::from(std::rc::Rc::new(VecModel::<NetplayRoomCard>::default())));
    ui.set_netplay_recommended(ModelRc::from(std::rc::Rc::new(VecModel::<NetplayRecommendGame>::default())));

    let (refresh, requests) = std::sync::mpsc::sync_channel::<()>(1);
    let target = ui.as_weak();
    let browse_host = Arc::clone(host);
    let _ = std::thread::Builder::new()
        .name("retro-np-lobby".into())
        .spawn(move || {
            for () in requests {
                set_android_multicast_lock(&browse_host, true);
                let result = netplay_lobby::browse();
                if target
                    .upgrade_in_event_loop(move |ui| {
                        ui.set_netplay_searching(false);
                        let model = ui.get_netplay_nearby();
                        let Some(rows) = model.as_any().downcast_ref::<VecModel<NetplayRoomCard>>()
                        else {
                            return;
                        };
                        let rooms = result.unwrap_or_else(|e| {
                            if !ui.get_netplay_active() && ui.get_netplay_role() == "guest" {
                                ui.set_netplay_error_message(
                                    format!("搜索失败，可使用邀请码：{e}").into(),
                                );
                            }
                            Vec::new()
                        });
                        while rows.row_count() > rooms.len() {
                            rows.remove(rows.row_count() - 1);
                        }
                        for (i, room) in rooms.into_iter().enumerate() {
                            let card = NetplayRoomCard {
                                room_id: room.room_id.into(),
                                endpoint: room.endpoint.to_string().into(),
                                host_name: room.host_name.into(),
                                game_title: room.game_title.into(),
                                platform: room.platform.into(),
                                core_label: room.core_label.into(),
                                fingerprint: room.cert_fp_formatted.into(),
                                fp_short: room.fp_short.into(),
                            };
                            if i == rows.row_count() {
                                rows.push(card);
                            } else {
                                let same = rows.row_data(i).is_some_and(|old| {
                                    old.endpoint == card.endpoint
                                        && old.game_title == card.game_title
                                        && old.host_name == card.host_name
                                        && old.platform == card.platform
                                        && old.fingerprint == card.fingerprint
                                });
                                if !same {
                                    rows.set_row_data(i, card);
                                }
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });

    ui.on_netplay_refresh_rooms({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_netplay_searching() || ui.get_netplay_active() {
                return;
            }
            if refresh.try_send(()).is_ok() {
                ui.set_netplay_searching(true);
            } else {
                ui.set_netplay_error_message("附近房间搜索不可用，请使用邀请码".into());
            }
        }
    });

    ui.on_netplay_enter_tab({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let active = netplay.lock().unwrap().coordinator.is_active() || ui.get_netplay_connecting();
            let has_solo = ui.get_running() && !ui.get_netplay_in_match();
            ui.set_netplay_in_single_player(has_solo);
            ui.set_netplay_open(false);
            refresh_recommended_games(&ui);
            if active {
                ui.set_netplay_subview("room".into());
                return;
            }
            if ui.get_netplay_subview().is_empty() {
                ui.set_netplay_subview("hub".into());
            }
            let np = Arc::clone(&netplay);
            let target = ui.as_weak();
            pool.spawn(move || {
                let ifaces = netplay_lobby::list_lan_bind_candidates();
                let _ = target.upgrade_in_event_loop(move |ui| {
                    apply_interfaces_to_ui(&ui, &mut np.lock().unwrap(), ifaces);
                });
            });
            if ui.get_netplay_subview() == "hub" {
                ui.invoke_netplay_refresh_rooms();
            }
        }
    });

    ui.on_netplay_open_create({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if netplay.lock().unwrap().coordinator.is_active() || ui.get_netplay_connecting() {
                ui.set_netplay_subview("room".into());
                return;
            }
            let has_solo = ui.get_running() && !ui.get_netplay_in_match();
            ui.set_netplay_in_single_player(has_solo);
            ui.set_netplay_role("host".into());
            netplay.lock().unwrap().is_host_role = true;
            ui.set_netplay_error_message("".into());
            refresh_recommended_games(&ui);
            ui.set_netplay_subview("create".into());
            if ui.get_netplay_game().game_id.is_empty() {
                if let Some(first) = ui.get_netplay_recommended().row_data(0) {
                    ui.invoke_netplay_select_recommended(first.game_id);
                }
            }
            let np = Arc::clone(&netplay);
            let target = ui.as_weak();
            pool.spawn(move || {
                let ifaces = netplay_lobby::list_lan_bind_candidates();
                let _ = target.upgrade_in_event_loop(move |ui| {
                    let has_lan = ifaces.iter().any(|i| !i.ip.is_loopback());
                    let mut st = np.lock().unwrap();
                    apply_interfaces_to_ui(&ui, &mut st, ifaces);
                    if has_lan && !st.coordinator.is_active() {
                        ui.set_netplay_public(true);
                    }
                });
            });
        }
    });

    ui.on_netplay_select_recommended({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move |game_id| {
            let Some(ui) = weak.upgrade() else { return };
            let gid = game_id.to_string();
            let en = ui.get_is_english();
            let (plat, hash) = match gid.split_once('/') {
                Some((p, h)) => (p.to_owned(), h.to_owned()),
                None => return,
            };
            let games = ui.get_games();
            let mut found_meta = None;
            for i in 0..games.row_count() {
                if let Some(row) = games.row_data(i) {
                    if row.platform.as_str() == plat && row.hash.as_str() == hash {
                        found_meta = Some((row.title.to_string(), row.ext.to_string()));
                        break;
                    }
                }
            }
            let Some((title, ext)) = found_meta else {
                ui.set_netplay_error_message("未在游戏库找到该游戏条目".into());
                return;
            };
            let generation = {
                let mut st = netplay.lock().unwrap();
                if st.coordinator.is_active() || st.op_in_flight {
                    return;
                }
                st.is_host_role = true;
                ui.set_netplay_role("host".into());
                ui.set_netplay_error_message("".into());
                st.session_gen
            };
            let root = host.root.clone();
            let np = Arc::clone(&netplay);
            let target = ui.as_weak();
            pool.spawn(move || {
                let game_res = inspect_stored_game(
                    &root,
                    gid,
                    title,
                    plat.clone(),
                    hash.clone(),
                    ext,
                    None,
                    None,
                    en,
                );
                let _ = target.upgrade_in_event_loop(move |ui| {
                    let (cover, art) = find_library_row_visual(&ui, &plat, &hash);
                    let mut st = np.lock().unwrap();
                    if st.session_gen != generation || st.coordinator.is_active() {
                        return;
                    }
                    match game_res {
                        Ok(g) => apply_selected_game_to_ui(&ui, &mut st, g, cover, art),
                        Err(err) => {
                            ui.set_netplay_game_supported(false);
                            ui.set_netplay_error_message(err.into());
                        }
                    }
                });
            });
        }
    });

    ui.on_netplay_quick_join({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move |endpoint, fp| {
            let Some(ui) = weak.upgrade() else { return };
            if netplay.lock().unwrap().coordinator.is_active() || ui.get_netplay_connecting() {
                ui.set_netplay_subview("room".into());
                return;
            }
            ui.set_netplay_role("guest".into());
            netplay.lock().unwrap().is_host_role = false;
            ui.set_netplay_join_mode("manual".into());
            ui.set_netplay_join_addr_input(endpoint);
            ui.set_netplay_join_fp_input(fp.clone());
            ui.set_netplay_error_message("".into());
            if parse_fingerprint(fp.as_str()).is_ok() {
                ui.set_netplay_subview("room".into());
                ui.invoke_netplay_join_room();
            } else {
                ui.set_status("已填入房间地址，请补全证书指纹或改用邀请码".into());
            }
        }
    });

    ui.on_netplay_scan_qr({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if netplay.lock().unwrap().coordinator.is_active() || ui.get_netplay_connecting() {
                ui.set_netplay_subview("room".into());
                return;
            }
            let en = ui.get_is_english();
            let host_bg = Arc::clone(&host);
            let np = Arc::clone(&netplay);
            let target = ui.as_weak();
            ui.set_netplay_error_message("".into());
            pool.spawn(move || {
                let res = scan_qr_via_android(&host_bg, en);
                let _ = target.upgrade_in_event_loop(move |ui| match res {
                    Ok(Some(raw)) => match classify_clipboard_netplay_text(&raw) {
                        Some(ClipboardNetplayKind::Invite(code)) => {
                            ui.set_netplay_role("guest".into());
                            np.lock().unwrap().is_host_role = false;
                            ui.set_netplay_join_mode("invite".into());
                            ui.set_netplay_join_invite_input(code.into());
                            ui.set_netplay_subview("room".into());
                            ui.invoke_netplay_join_room();
                        }
                        Some(ClipboardNetplayKind::EndpointPair { addr, fp }) => {
                            ui.invoke_netplay_quick_join(addr.into(), fp.into());
                        }
                        Some(ClipboardNetplayKind::Raw(txt)) => {
                            ui.set_netplay_role("guest".into());
                            np.lock().unwrap().is_host_role = false;
                            ui.set_netplay_join_mode("invite".into());
                            ui.set_netplay_join_invite_input(txt.into());
                            ui.set_netplay_subview("room".into());
                            ui.invoke_netplay_join_room();
                        }
                        None => {}
                    },
                    Ok(None) => {}
                    Err(e) => ui.set_netplay_error_message(format!("扫码启动失败：{e}").into()),
                });
            });
        }
    });

    ui.on_netplay_find_game({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move |platform, digest, generation| {
            let Some(ui) = weak.upgrade() else { return };
            let en = ui.get_is_english();
            let mut candidates: Vec<(String, String, String, String, String, Image, Color)> = Vec::new();
            let games = ui.get_games();
            for i in 0..games.row_count() {
                if let Some(row) = games.row_data(i) {
                    if row.platform.as_str().eq_ignore_ascii_case(&platform)
                        && row.hash.as_str().eq_ignore_ascii_case(&digest)
                    {
                        let r: GameRow = row;
                        candidates.push((
                            format!("{}/{}", r.platform, r.hash),
                            r.title.to_string(),
                            r.platform.to_string(),
                            r.hash.to_string(),
                            r.ext.to_string(),
                            r.cover,
                            r.art_color,
                        ));
                    }
                }
            }
            if platform.eq_ignore_ascii_case("arcade") && candidates.is_empty() {
                for i in 0..games.row_count() {
                    if let Some(row) = games.row_data(i) {
                        if row.platform.as_str() == "arcade" {
                            let r: GameRow = row;
                            candidates.push((
                                format!("{}/{}", r.platform, r.hash),
                                r.title.to_string(),
                                r.platform.to_string(),
                                r.hash.to_string(),
                                r.ext.to_string(),
                                r.cover,
                                r.art_color,
                            ));
                        }
                    }
                }
            }
            let root = host.root.clone();
            let np = Arc::clone(&netplay);
            let target = ui.as_weak();
            let bg_candidates: Vec<(String, String, String, String, String)> = candidates
                .iter()
                .map(|c| (c.0.clone(), c.1.clone(), c.2.clone(), c.3.clone(), c.4.clone()))
                .collect();
            pool.spawn(move || {
                let (route, set, bios, files) = {
                    let st = np.lock().unwrap();
                    (
                        st.required_route,
                        st.required_game.as_ref().and_then(|g| g.2.clone()),
                        st.required_bios,
                        st.required_files.clone(),
                    )
                };
                let mut res: Result<Option<(AndroidLanSelectedGame, String, String)>, String> =
                    Ok(None);
                let mut last_error = None;
                for (id, title, plat, hash, ext) in bg_candidates {
                    if let Some(ref req_set) = set {
                        let sname = crate::library::setname_for(&root, &plat, &hash);
                        if sname.as_deref() != Some(req_set.as_str()) {
                            continue;
                        }
                    }
                    match inspect_stored_game(
                        &root,
                        id,
                        title,
                        plat.clone(),
                        hash.clone(),
                        ext,
                        route,
                        Some(files.is_some()),
                        en,
                    ) {
                        Ok(game) if game.fingerprint.arcade_files() != files.as_deref() => {
                            last_error = Some(
                                "父集、BIOS 或 CHD 与房主不一致，请核对后重选游戏归档".into(),
                            );
                        }
                        Ok(game)
                            if bios.is_some_and(|h| {
                                game.fingerprint.bios_digest
                                    != FieldPresenceDigest::Present(h)
                            }) =>
                        {
                            last_error = Some(
                                "Neo Geo BIOS 与房主不一致，请检查后重选游戏归档".into(),
                            );
                        }
                        Ok(game) if game.rom_sha256_hex == digest.as_str() => {
                            res = Ok(Some((game, plat, hash)));
                            break;
                        }
                        Ok(_) => last_error = Some("本地文件校验不一致".to_owned()),
                        Err(e) => last_error = Some(e),
                    }
                }
                if matches!(res, Ok(None)) {
                    if let Some(err) = last_error {
                        res = Err(err);
                    }
                }
                let np_done = Arc::clone(&np);
                let _ = target.upgrade_in_event_loop(move |ui| {
                    let (found, plat, hash) = match res {
                        Ok(Some((g, p, h))) => (Some(g), p, h),
                        Ok(None) => {
                            ui.set_netplay_needs_game(true);
                            return;
                        }
                        Err(err) => {
                            ui.set_netplay_needs_game(true);
                            ui.set_netplay_error_message(err.into());
                            return;
                        }
                    };
                    let (cover, art) = find_library_row_visual(&ui, &plat, &hash);
                    let mut st = np_done.lock().unwrap();
                    if generation.parse::<u64>() != Ok(st.session_gen)
                        || st.last_phase != Some(SessionPhase::Checking)
                    {
                        return;
                    }
                    ui.set_netplay_needs_game(true);
                    if let Some(game) = found {
                        accept_local_game(&ui, &mut st, game, cover, art);
                    }
                });
            });
        }
    });

    ui.on_open_netplay_for_detail({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move |row_idx| {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_detail(-1);
            ui.set_confirm(0);
            ui.set_netplay_open(false);
            if netplay.lock().unwrap().coordinator.is_active() || ui.get_netplay_connecting() {
                ui.set_netplay_subview("room".into());
                ui.set_tab(2);
                return;
            }
            let Some(row) = ui.get_games().row_data(row_idx as usize) else {
                return;
            };
            let en = ui.get_is_english();
            let has_solo = ui.get_running() && !ui.get_netplay_in_match();
            ui.set_netplay_in_single_player(has_solo);
            ui.set_netplay_role("host".into());
            ui.set_netplay_error_message("".into());
            ui.set_netplay_subview("create".into());
            ui.set_tab(2);
            {
                let mut st = netplay.lock().unwrap();
                st.is_host_role = true;
                st.selected_game = None;
                ui.set_netplay_game(LibraryGame::default());
                ui.set_netplay_game_supported(false);
                ui.set_netplay_local_match_label("".into());
                ui.set_netplay_rom_sha_short("".into());
            }

            let root = host.root.clone();
            let np = Arc::clone(&netplay);
            let target = ui.as_weak();
            let gid = format!("{}/{}", row.platform, row.hash);
            let title = row.title.to_string();
            let platform = row.platform.to_string();
            let hash = row.hash.to_string();
            let ext = row.ext.to_string();
            pool.spawn(move || {
                let ifaces = netplay_lobby::list_lan_bind_candidates();
                let game_res = inspect_stored_game(
                    &root, gid, title, platform.clone(), hash.clone(), ext, None, None, en,
                );
                let _ = target.upgrade_in_event_loop(move |ui| {
                    let has_lan = ifaces.iter().any(|i| !i.ip.is_loopback());
                    let (cover, art) = find_library_row_visual(&ui, &platform, &hash);
                    let mut st = np.lock().unwrap();
                    apply_interfaces_to_ui(&ui, &mut st, ifaces);
                    if !st.is_host_role || st.op_in_flight || st.coordinator.is_active() {
                        return;
                    }
                    if has_lan {
                        ui.set_netplay_public(true);
                    }
                    match game_res {
                        Ok(g) => apply_selected_game_to_ui(&ui, &mut st, g, cover, art),
                        Err(err) => {
                            ui.set_netplay_game_supported(false);
                            ui.set_netplay_error_message(err.into());
                        }
                    }
                });
            });
        }
    });

    ui.on_open_netplay_join({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let active = netplay.lock().unwrap().coordinator.is_active();
            let has_solo = ui.get_running() && !ui.get_netplay_in_match();
            ui.set_netplay_in_single_player(has_solo);
            ui.set_netplay_open(false);
            if active {
                ui.set_netplay_subview("room".into());
                ui.set_tab(2);
                return;
            }
            ui.set_netplay_role("guest".into());
            netplay.lock().unwrap().is_host_role = false;
            ui.set_netplay_error_message("".into());
            ui.set_netplay_subview("hub".into());
            ui.set_tab(2);
            let np = Arc::clone(&netplay);
            let target = ui.as_weak();
            pool.spawn(move || {
                let ifaces = netplay_lobby::list_lan_bind_candidates();
                let _ = target.upgrade_in_event_loop(move |ui| {
                    apply_interfaces_to_ui(&ui, &mut np.lock().unwrap(), ifaces);
                });
            });
            ui.invoke_netplay_refresh_rooms();
        }
    });

    ui.on_netplay_open_room({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_menu(0);
                ui.set_detail(-1);
                ui.set_confirm(0);
                ui.set_netplay_open(true);
            }
        }
    });

    ui.on_netplay_switch_role({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move |role| {
            let Some(ui) = weak.upgrade() else { return };
            let busy = {
                let st = netplay.lock().unwrap();
                st.op_in_flight || st.coordinator.is_active()
            };
            if busy {
                return;
            }
            netplay.lock().unwrap().is_host_role = role == "host";
            if role == "guest" {
                ui.invoke_netplay_refresh_rooms();
            }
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
                if ui.get_running() && !ui.get_netplay_in_match() {
                    ui.invoke_save_action(2, 0);
                }
            }
        }
    });

    ui.on_netplay_switch_arcade({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let en = ui.get_is_english();
            let (game, generation) = {
                let mut st = netplay.lock().unwrap();
                if st.op_in_flight || st.coordinator.is_active() || !st.is_host_role {
                    return;
                }
                let Some(game) = st.selected_game.clone() else { return };
                if next_arcade_core(&game).is_empty() {
                    return;
                }
                st.op_in_flight = true;
                (game, st.session_gen)
            };
            ui.set_netplay_next_core("...".into());
            ui.set_netplay_error_message("".into());
            let np = Arc::clone(&netplay);
            let root = host.root.clone();
            let target = ui.as_weak();
            let orig_path = game.rom_path.clone();
            pool.spawn(move || {
                let route = if game.fingerprint.arcade_route() == Some(ArcadeRoute::Mame) {
                    ArcadeRoute::FbNeo
                } else {
                    ArcadeRoute::Mame
                };
                let display_name = game
                    .arcade_set
                    .as_deref()
                    .map(|s| format!("{s}.{}", game.ext))
                    .unwrap_or_else(|| format!("{}.{}", game.title, game.ext));
                let display_path = game.rom_path.with_file_name(display_name);
                let result = sha256_file_hex(&game.rom_path).and_then(|(bytes, sha_hex)| {
                    let fp = inspect_android_lan_game_for_room(
                        &root,
                        &game.rom_path,
                        &bytes,
                        &display_path,
                        Some(route),
                        None,
                        en,
                    )?;
                    Ok(build_android_selected_game_meta(
                        game.game_id,
                        game.title,
                        &game.platform,
                        &game.rom_path,
                        sha_hex,
                        fp,
                    ))
                });
                let _ = target.upgrade_in_event_loop(move |ui| {
                    let mut st = np.lock().unwrap();
                    if st.session_gen != generation {
                        return;
                    }
                    st.op_in_flight = false;
                    let Some(current) = &st.selected_game else { return };
                    if current.rom_path != orig_path {
                        return;
                    }
                    match result {
                        Ok(new_game) => apply_selected_game_to_ui(
                            &ui,
                            &mut st,
                            new_game,
                            Image::default(),
                            Color::from_rgb_u8(38, 59, 89),
                        ),
                        Err(e) => {
                            ui.set_netplay_next_core(next_arcade_core(current).into());
                            ui.set_netplay_error_message(
                                format!("切换失败，已保留原核心。{e}").into(),
                            );
                        }
                    }
                });
            });
        }
    });

    ui.on_netplay_pick_local_rom({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let en = ui.get_is_english();
            let (expected_gen, required, route, required_files) = {
                let st = netplay.lock().unwrap();
                (
                    st.session_gen,
                    st.required_game.clone(),
                    st.required_route,
                    st.required_route.map(|_| st.required_files.is_some()),
                )
            };
            ui.set_netplay_error_message("".into());
            let host_bg = Arc::clone(&host);
            let np = Arc::clone(&netplay);
            let target = ui.as_weak();
            pool.spawn(move || {
                let res = (|| -> Result<(AndroidLanSelectedGame, PathBuf), String> {
                    let (name, path) = pick_lan_rom_via_saf(&host_bg, expected_gen)?;
                    let profile = lan_game_profile(&path)
                        .ok_or_else(|| android_unsupported_lan_game(&path))?;
                    if let Some((expected, _, set)) = required.as_ref() {
                        if let Some(id) = set {
                            if lan_arcade_set(&path).as_deref() != Some(id.as_str()) {
                                return Err(format!("请选择房主使用的 {id}.zip 或 {id}.7z"));
                            }
                        }
                        if expected != profile.platform {
                            return Err(format!(
                                "请选择 {} 游戏",
                                crate::platforms::display_for(expected)
                            ));
                        }
                    }
                    let (bytes, sha_hex) = sha256_file_hex(&path)?;
                    let fp = inspect_android_lan_game_for_room(
                        &host_bg.root,
                        &path,
                        &bytes,
                        &path,
                        route,
                        required_files,
                        en,
                    )?;
                    let title = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&name)
                        .to_owned();
                    let game = build_android_selected_game_meta(
                        format!("lan-{title}"),
                        title,
                        profile.platform,
                        &path,
                        sha_hex,
                        fp,
                    );
                    Ok((game, path))
                })();

                let _ = target.upgrade_in_event_loop(move |ui| {
                    let mut st = np.lock().unwrap();
                    if st.session_gen != expected_gen
                        || (st.coordinator.is_active() && !ui.get_netplay_needs_game())
                    {
                        return;
                    }
                    match res {
                        Ok((game, temp_file)) => {
                            st.picked_temp_files.push(temp_file);
                            accept_local_game(
                                &ui,
                                &mut st,
                                game,
                                Image::default(),
                                Color::from_rgb_u8(38, 59, 89),
                            );
                        }
                        Err(e) => {
                            if e != "已取消选择文件" {
                                ui.set_netplay_error_message(e.into());
                            }
                        }
                    }
                });
            });
        }
    });

    ui.on_netplay_create_room({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_running() {
                ui.set_netplay_error_message("请先退出当前单机游戏后再创建联机房间".into());
                return;
            }
            let Some(game) = netplay.lock().unwrap().selected_game.clone() else {
                ui.set_netplay_error_message("请先选择本地联机游戏文件".into());
                return;
            };
            let bind_ip = {
                let st = netplay.lock().unwrap();
                let idx = ui.get_netplay_iface_index().max(0) as usize;
                st.interfaces
                    .get(idx)
                    .map(|i| i.ip)
                    .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
            };
            if ui.get_netplay_public() && bind_ip.is_loopback() {
                ui.set_netplay_error_message("附近可见需要选择局域网网卡，当前为本机回环地址".into());
                return;
            }
            let delay_frames = ui.get_netplay_delay_frames().clamp(0, 6) as u32;
            let host_name = {
                let raw = ui.get_netplay_nickname().trim().to_owned();
                if raw.is_empty() { "Host".into() } else { raw }
            };
            let display_opts = host
                .display_profiles
                .lock()
                .unwrap()
                .effective(&game.platform, &game.platform);
            let (pending_slot, expected_gen) = {
                let mut st = netplay.lock().unwrap();
                if st.op_in_flight || st.coordinator.is_active() {
                    return;
                }
                st.op_in_flight = true;
                st.session_gen = st.session_gen.wrapping_add(1);
                (Arc::clone(&st.pending_worker), st.session_gen)
            };
            ui.set_netplay_error_message("".into());
            let np = Arc::clone(&netplay);
            let host_bg = Arc::clone(&host);
            let target = ui.as_weak();
            let pool_cleanup = pool.clone();

            pool.spawn(move || {
                let res = (|| -> Result<(LiveMatchRunner, LiveStatusSnapshot), String> {
                    let profile = game
                        .fingerprint
                        .profile()
                        .ok_or("不支持的联机游戏档案")?;
                    let iso_check = retrobox_domain::netplay::LanIsolationConfig::create_under(
                        &lan_tmp_parent(&host_bg.root),
                        &format!("precheck-h-{expected_gen}"),
                        profile.warmup_frames,
                    )
                    .map_err(|e| e.to_string())?;
                    let _ = iso_check.cleanup();
                    let id = RoomIdentity::generate_ephemeral().map_err(|e| e.to_string())?;
                    let mut room_id = [0u8; 16];
                    rand::thread_rng().fill_bytes(&mut room_id);
                    let fp = game.fingerprint.clone();
                    let rom_sha = game.rom_sha256_hex.clone();
                    let factory = android_worker_factory(
                        Arc::clone(&host_bg),
                        target.clone(),
                        game,
                        format!("lan-host-{expected_gen}"),
                        display_opts,
                        Some(fp.clone()),
                        pending_slot,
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
                            rom_sha256_hex: rom_sha,
                            record_trace: true,
                        },
                        factory,
                    )
                    .map_err(|e| e.to_string())?;
                    let mut tok = [0u8; 16];
                    rand::thread_rng().fill_bytes(&mut tok);
                    runner
                        .send(LiveCommand::IssueInvite {
                            seat_token: tok,
                            ttl_secs: UI_INVITE_TTL_SECS,
                        })
                        .map_err(str::to_owned)?;
                    Ok((runner, init_snap))
                })();

                let _ = target.upgrade_in_event_loop(move |ui| {
                    let obsolete = {
                        let mut st = np.lock().unwrap();
                        st.op_in_flight = false;
                        match res {
                            Ok((runner, init_snap)) => {
                                if st.session_gen != expected_gen {
                                    Some(Ok(runner))
                                } else {
                                    st.requested_invite_revision = 1;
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
                                    ui.set_netplay_subview("room".into());
                                    publish_netplay_snapshot_to_ui(&ui, &mut st, &init_snap);
                                    prev.map(Ok)
                                }
                            }
                            Err(err) => Some(Err(err)),
                        }
                    };
                    match obsolete {
                        Some(Ok(old_runner)) => {
                            let _ = pool_cleanup.spawn(move || {
                                old_runner.shutdown("replaced or aborted before attach");
                            });
                        }
                        Some(Err(err)) => ui.set_netplay_error_message(err.into()),
                        None => {}
                    }
                });
            });
        }
    });

    ui.on_netplay_join_room({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_running() {
                ui.set_netplay_error_message("请先退出当前单机游戏后再加入联机房间".into());
                return;
            }
            let guest_game = Arc::new(Mutex::new(None::<AndroidLanSelectedGame>));
            let guest_name = {
                let raw = ui.get_netplay_nickname().trim().to_owned();
                if raw.is_empty() { "Guest".into() } else { raw }
            };
            let mode_str = ui.get_netplay_join_mode().to_string();
            if mode_str == "invite" && ui.get_netplay_join_invite_input().trim().is_empty() {
                ui.set_netplay_error_message("请先粘贴邀请码，或从附近房间选择地址直连".into());
                return;
            }
            let inv_raw = ui.get_netplay_join_invite_input().to_string();
            let addr_raw = ui.get_netplay_join_addr_input().to_string();
            let fp_raw = ui.get_netplay_join_fp_input().to_string();
            let (pending_slot, expected_gen) = {
                let mut st = netplay.lock().unwrap();
                if st.op_in_flight || st.coordinator.is_active() {
                    return;
                }
                st.op_in_flight = true;
                st.session_gen = st.session_gen.wrapping_add(1);
                st.guest_game = Arc::clone(&guest_game);
                (Arc::clone(&st.pending_worker), st.session_gen)
            };
            ui.set_netplay_error_message("".into());
            ui.set_netplay_connecting(true);
            let np = Arc::clone(&netplay);
            let host_bg = Arc::clone(&host);
            let target = ui.as_weak();
            let pool_cleanup = pool.clone();

            pool.spawn(move || {
                let res = (|| -> Result<(LiveMatchRunner, LiveStatusSnapshot), String> {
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
                    let mut inner_factory: Option<retrobox_netplay::live::WorkerFactory> = None;
                    let factory_ui = target.clone();
                    let host_factory = Arc::clone(&host_bg);
                    let factory: retrobox_netplay::live::WorkerFactory = Box::new(move |gate| {
                        if inner_factory.is_none() {
                            let game = guest_game
                                .lock()
                                .unwrap()
                                .clone()
                                .ok_or("尚未匹配本地游戏")?;
                            let display_opts = host_factory
                                .display_profiles
                                .lock()
                                .unwrap()
                                .effective(&game.platform, &game.platform);
                            let fp = game.fingerprint.clone();
                            inner_factory = Some(android_worker_factory(
                                Arc::clone(&host_factory),
                                factory_ui.clone(),
                                game,
                                format!("lan-guest-{expected_gen}"),
                                display_opts,
                                Some(fp),
                                Arc::clone(&pending_slot),
                            ));
                        }
                        inner_factory.as_mut().ok_or("联机核心未准备好")?(gate)
                    });
                    LiveMatchRunner::start_guest(
                        LiveGuestLaunchConfig {
                            server_addr,
                            expected_host_cert_fp: expected_fp,
                            guest_name,
                            join_mode,
                            fingerprint: None,
                            rom_sha256_hex: String::new(),
                            record_trace: true,
                        },
                        factory,
                    )
                    .map_err(|e| format!("连接房间失败：{e}"))
                })();

                let _ = target.upgrade_in_event_loop(move |ui| {
                    ui.set_netplay_connecting(false);
                    let obsolete = {
                        let mut st = np.lock().unwrap();
                        st.op_in_flight = false;
                        match res {
                            Ok((runner, init_snap)) => {
                                if st.session_gen != expected_gen {
                                    Some(Ok(runner))
                                } else {
                                    st.selected_game = None;
                                    ui.set_netplay_game(LibraryGame::default());
                                    ui.set_netplay_game_supported(false);
                                    ui.set_netplay_local_match_label("".into());
                                    ui.set_netplay_rom_sha_short("".into());
                                    st.entered_playing_epoch = 0;
                                    st.last_rendered_seats.clear();
                                    st.last_rendered_requests.clear();
                                    let prev = st.coordinator.attach(
                                        runner,
                                        init_snap.clone(),
                                        Some(Arc::new(PersonalAccessAudit::default())),
                                    );
                                    ui.set_netplay_active(true);
                                    ui.set_netplay_subview("room".into());
                                    publish_netplay_snapshot_to_ui(&ui, &mut st, &init_snap);
                                    prev.map(Ok)
                                }
                            }
                            Err(err) => Some(Err(err)),
                        }
                    };
                    match obsolete {
                        Some(Ok(old_runner)) => {
                            let _ = pool_cleanup.spawn(move || {
                                old_runner.shutdown("replaced or aborted before attach");
                            });
                        }
                        Some(Err(err)) => {
                            if !ui.get_netplay_active() && ui.get_netplay_subview() == "room" {
                                ui.set_netplay_subview("hub".into());
                            }
                            ui.set_netplay_error_message(err.into());
                        }
                        None => {}
                    }
                });
            });
        }
    });

    let change_invitation = {
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move |cmd| {
            let Some(ui) = weak.upgrade() else { return };
            let mut st = netplay.lock().unwrap();
            match st.coordinator.send(cmd) {
                Ok(()) => {
                    st.requested_invite_revision = st.requested_invite_revision.wrapping_add(1);
                    st.last_rendered_invite_code.clear();
                    ui.set_netplay_invite_code("".into());
                    ui.set_netplay_invite_qr(Image::default());
                    ui.set_netplay_invite_seconds_left(0);
                }
                Err(err) => ui.set_netplay_error_message(err.into()),
            }
        }
    };
    ui.on_netplay_refresh_invite({
        let change = change_invitation.clone();
        move || {
            change(LiveCommand::IssueInvite {
                seat_token: rand::random(),
                ttl_secs: UI_INVITE_TTL_SECS,
            })
        }
    });
    ui.on_netplay_revoke_invite(move || change_invitation(LiveCommand::RevokeCurrentInvite));

    ui.on_netplay_copy_invite({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let code = {
                let mut st = netplay.lock().unwrap();
                let Some(snap) = st.coordinator.refresh_snapshot_now() else {
                    return;
                };
                publish_netplay_snapshot_to_ui(&ui, &mut st, &snap);
                ui.get_netplay_invite_code().to_string()
            };
            if code.is_empty() {
                ui.set_status(
                    if ui.get_is_english() {
                        "No active invite. Refresh and try again."
                    } else {
                        "暂无有效邀请码，请刷新后重试"
                    }
                    .into(),
                );
                return;
            }
            let h = Arc::clone(&host);
            let target = ui.as_weak();
            pool.spawn(move || {
                let res = copy_text_to_android_clipboard(&h, &code);
                let _ = target.upgrade_in_event_loop(move |ui| {
                    if res.is_ok() {
                        ui.set_status(
                            if ui.get_is_english() {
                                "Invite copied"
                            } else {
                                "已复制一次性邀请码"
                            }
                            .into(),
                        );
                    }
                });
            });
        }
    });

    ui.on_netplay_paste_clipboard({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_netplay_error_message("".into());
            let h = Arc::clone(&host);
            let target = ui.as_weak();
            pool.spawn(move || {
                let res = paste_text_from_android_clipboard(&h);
                let _ = target.upgrade_in_event_loop(move |ui| match res {
                    Ok(raw) => match classify_clipboard_netplay_text(&raw) {
                        Some(ClipboardNetplayKind::Invite(code)) => {
                            ui.set_netplay_join_mode("invite".into());
                            ui.set_netplay_join_invite_input(code.into());
                            ui.set_status(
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
                            ui.set_status(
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
                        None => ui.set_status(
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
            });
        }
    });

    ui.on_netplay_copy_endpoint({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let ep = ui.get_netplay_host_endpoint().to_string();
            let fp = ui.get_netplay_host_fingerprint().to_string();
            if ep.is_empty() {
                return;
            }
            let payload = format!("{ep} | {fp}");
            let h = Arc::clone(&host);
            let target = ui.as_weak();
            pool.spawn(move || {
                let res = copy_text_to_android_clipboard(&h, &payload);
                let _ = target.upgrade_in_event_loop(move |ui| {
                    if res.is_ok() {
                        ui.set_status(
                            if ui.get_is_english() {
                                "Endpoint & cert fingerprint copied"
                            } else {
                                "已复制直连地址与证书指纹"
                            }
                            .into(),
                        );
                    }
                });
            });
        }
    });

    ui.on_netplay_approve_request({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move |cid| {
            let Some(ui) = weak.upgrade() else { return };
            if let Err(err) = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::ApproveManualConnection { conn_id: cid as u64 })
            {
                ui.set_netplay_error_message(err.into());
            }
        }
    });

    ui.on_netplay_reject_request({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move |cid| {
            let Some(ui) = weak.upgrade() else { return };
            if let Err(err) = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::RejectManualConnection { conn_id: cid as u64 })
            {
                ui.set_netplay_error_message(err.into());
            }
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
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if let Err(err) = netplay.lock().unwrap().coordinator.send(LiveCommand::SwapSeats) {
                ui.set_netplay_error_message(err.into());
            }
        }
    });

    ui.on_netplay_toggle_ready({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let next = !ui.get_netplay_local_ready();
            if let Err(err) = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::SetReady(next))
            {
                ui.set_netplay_error_message(err.into());
            }
        }
    });

    ui.on_netplay_run_probe({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if let Err(err) = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::RunDelayProbe(DelayProbeConfig::default()))
            {
                ui.set_netplay_error_message(err.into());
            } else {
                ui.set_netplay_probe_status("probing".into());
            }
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
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if let Err(err) = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::RequestPause(PauseReason::UserMenu))
            {
                ui.set_netplay_error_message(err.into());
            }
        }
    });

    ui.on_netplay_request_resume({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move |delay| {
            let Some(ui) = weak.upgrade() else { return };
            if let Err(err) = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::RequestResume {
                    new_delay: delay.clamp(0, 6) as u32,
                })
            {
                ui.set_netplay_error_message(err.into());
            }
        }
    });

    ui.on_netplay_request_rematch({
        let weak = ui.as_weak();
        let netplay = Arc::clone(netplay);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if let Err(err) = netplay
                .lock()
                .unwrap()
                .coordinator
                .send(LiveCommand::RequestRematch)
            {
                ui.set_netplay_error_message(err.into());
            }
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
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let bytes: Option<std::sync::Arc<[u8]>> = netplay
                .lock()
                .unwrap()
                .coordinator
                .latest_snapshot()
                .and_then(|s| s.exported_trace_bytes.clone());
            let Some(payload) = bytes else { return };
            let h = Arc::clone(&host);
            let target = ui.as_weak();
            pool.spawn(move || {
                let res = (|| -> Result<String, String> {
                    OfflineTraceLog::decode(&payload)
                        .map_err(|e| format!("invalid trace payload: {e}"))?;
                    let fname = format!("retrobox-desync-{}.trace", unix_now_s());
                    let mut env = h.vm.attach_current_thread().map_err(|e| e.to_string())?;
                    let jname = env.new_string(&fname).map_err(|e| e.to_string())?;
                    let jbytes = env.byte_array_from_slice(&payload).map_err(|e| e.to_string())?;
                    let saved = env
                        .call_method(
                            &h.activity,
                            "saveTrace",
                            "(Ljava/lang/String;[B)Ljava/lang/String;",
                            &[
                                jni::objects::JValue::Object(&jname),
                                jni::objects::JValue::Object(&jbytes),
                            ],
                        )
                        .and_then(|v| v.l())
                        .map_err(|e| {
                            let _ = env.exception_clear();
                            e.to_string()
                        })?;
                    let jstr = jni::objects::JString::from(saved);
                    let path_str = env
                        .get_string(&jstr)
                        .map(|s| s.to_string_lossy().into_owned())
                        .map_err(|e| e.to_string())?;
                    Ok(path_str)
                })();
                let _ = target.upgrade_in_event_loop(move |ui| match res {
                    Ok(p) => ui.set_notice(format!("Trace saved: {p}").into()),
                    Err(e) => ui.set_netplay_error_message(e.into()),
                });
            });
        }
    });

    ui.on_netplay_leave_room({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                perform_leave_cleanup(&ui, &host, &netplay, &pool);
            }
        }
    });

    ui.on_netplay_tick({
        let weak = ui.as_weak();
        let host = Arc::clone(host);
        let netplay = Arc::clone(netplay);
        let pool = pool.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                drive_netplay_tick(&ui, &host, &netplay, &pool);
            }
        }
    });
}
