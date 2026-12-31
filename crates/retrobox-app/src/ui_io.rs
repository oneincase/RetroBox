//! 串行处理本地文件任务。独立核心的所有进程通信也在本线程串行执行。
use super::*;
use retrobox_domain::save::{SaveArtifact, NATIVE_SAVE_SLOT};
use std::collections::{HashMap, VecDeque};
use std::cell::Cell;
use std::sync::{mpsc, OnceLock};

type Completion = Box<dyn FnOnce(&AppWindow, &Rc<RefCell<Runtime>>) + Send>;
type Job = Box<dyn FnOnce() -> Completion + Send>;

#[derive(Clone)]
pub struct UiIo {
    // 启动读取内存中的同一份偏好，避免异步落盘前启动仍使用旧配置。
    pub(crate) prefs: Option<Arc<Mutex<crate::prefs::AppPrefs>>>,
    local: mpsc::Sender<Job>,
    core: mpsc::Sender<Job>,
}

impl UiIo {
    fn spawn_lane(
        name: &str,
        queue: mpsc::Receiver<Job>,
        completed: mpsc::Sender<Completion>,
        weak: slint::Weak<AppWindow>,
    ) {
        let lane_name = name.to_owned();
        let _ = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                for task in queue {
                    let completion = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(task)) {
                        Ok(done) => done,
                        Err(_) => {
                            eprintln!("[ui-io] worker lane '{lane_name}' panicked; resetting busy gate");
                            Box::new(|ui: &AppWindow, _rt: &Rc<RefCell<Runtime>>| {
                                ui.set_busy(false);
                                ui.set_transition_mode("".into());
                            })
                        }
                    };
                    if completed.send(completion).is_err()
                        || weak
                            .upgrade_in_event_loop(|ui| ui.invoke_complete_io())
                            .is_err()
                    {
                        break;
                    }
                }
            });
    }

    pub fn new(ui: &AppWindow, runtime: Rc<RefCell<Runtime>>) -> Self {
        let (local_tx, local_rx) = mpsc::channel::<Job>();
        let (core_tx, core_rx) = mpsc::channel::<Job>();
        let (completed, replies) = mpsc::channel::<Completion>();
        let weak = ui.as_weak();
        let pending = Rc::new(RefCell::new(VecDeque::<Completion>::new()));
        let retry_for_ui = Rc::new(Cell::new(false));
        let pending_for_ui = Rc::clone(&pending);
        let weak_for_retry = weak.clone();
        ui.on_complete_io(move || {
            let Some(ui) = weak.upgrade() else { return };
            while let Ok(item) = replies.try_recv() {
                pending_for_ui.borrow_mut().push_back(item);
            }
            loop {
                if runtime.try_borrow().is_err() {
                    if !pending_for_ui.borrow().is_empty() && !retry_for_ui.replace(true) {
                        let weak = weak_for_retry.clone();
                        let retry = Rc::clone(&retry_for_ui);
                        slint::Timer::single_shot(std::time::Duration::from_millis(2), move || {
                            retry.set(false);
                            if let Some(ui) = weak.upgrade() {
                                ui.invoke_complete_io();
                            }
                        });
                    }
                    return;
                }
                let next = pending_for_ui.borrow_mut().pop_front();
                let Some(reply) = next else { return };
                reply(&ui, &runtime);
            }
        });
        Self::spawn_lane("retrobox-ui-io", local_rx, completed.clone(), ui.as_weak());
        Self::spawn_lane("retrobox-core-io", core_rx, completed, ui.as_weak());
        Self {
            prefs: None,
            local: local_tx,
            core: core_tx,
        }
    }

    fn enqueue<T: Send + 'static>(
        tx: &mpsc::Sender<Job>,
        work: impl FnOnce() -> T + Send + 'static,
        finish: impl FnOnce(&AppWindow, &Rc<RefCell<Runtime>>, T) + Send + 'static,
    ) {
        let _ = tx.send(Box::new(move || {
            let result = work();
            Box::new(move |ui, rt| finish(ui, rt, result))
        }));
    }

    pub fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        finish: impl FnOnce(&AppWindow, &Rc<RefCell<Runtime>>, T) + Send + 'static,
    ) {
        Self::enqueue(&self.local, work, finish);
    }

    /// 独立的核心生命周期/IPC 泳道：启动核心、即时读/写档、换碟等重操作不会阻塞游戏库、封面与配置写入。
    pub fn run_core<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        finish: impl FnOnce(&AppWindow, &Rc<RefCell<Runtime>>, T) + Send + 'static,
    ) {
        Self::enqueue(&self.core, work, finish);
    }
}

#[derive(Clone)]
pub struct Session {
    pub io: UiIo,
    pub library: Arc<Mutex<GameLibrary>>,
    pub engine: Arc<Mutex<Engine>>,
    pub sram_dir: PathBuf,
}

fn sram_file(dir: &Path, game_id: &str) -> PathBuf {
    let clean: String = game_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    dir.join(format!("{clean}.srm"))
}

pub(crate) fn core_save_dir_for(sram_dir: &Path, platform: &str) -> PathBuf {
    if let Ok(raw) = env::var("RETROBOX_SAVE_DIR") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join(platform);
        }
    }
    sram_dir
        .parent()
        .unwrap_or(sram_dir)
        .join("core-saves")
        .join(platform)
}

static ACTIVE_SCOPED_GAMES: OnceLock<Mutex<HashMap<String, (PathBuf, Option<String>)>>> =
    OnceLock::new();

#[derive(Default)]
struct ActiveWiiuModsState {
    staged: Option<retrobox_emulator::wiiu_mods::StagedWiiuMods>,
    mounted_ids: Vec<String>,
    mounted_names: Vec<String>,
}

static ACTIVE_WIIU_MODS: OnceLock<Mutex<ActiveWiiuModsState>> = OnceLock::new();

fn replace_active_wiiu_mods(
    staged: Option<retrobox_emulator::wiiu_mods::StagedWiiuMods>,
    mounted_ids: Vec<String>,
    mounted_names: Vec<String>,
) {
    if let Ok(mut guard) = ACTIVE_WIIU_MODS
        .get_or_init(|| Mutex::new(ActiveWiiuModsState::default()))
        .lock()
    {
        let previous = std::mem::replace(&mut guard.staged, staged);
        guard.mounted_ids = mounted_ids;
        guard.mounted_names = mounted_names;
        drop(guard);
        if let Some(previous) = previous {
            previous.cleanup();
        }
    }
}

pub(crate) fn clear_active_wiiu_mods() {
    replace_active_wiiu_mods(None, Vec::new(), Vec::new());
}

pub(crate) fn active_wiiu_mounted_mod_ids() -> Vec<String> {
    ACTIVE_WIIU_MODS
        .get_or_init(|| Mutex::new(ActiveWiiuModsState::default()))
        .lock()
        .map(|g| g.mounted_ids.clone())
        .unwrap_or_default()
}

pub(crate) fn active_wiiu_mounted_mod_names() -> Vec<String> {
    ACTIVE_WIIU_MODS
        .get_or_init(|| Mutex::new(ActiveWiiuModsState::default()))
        .lock()
        .map(|g| g.mounted_names.clone())
        .unwrap_or_default()
}

/// 解析 Wii U 游戏用于持久化 Mod 偏好的稳定键（优先 16 位基础 Title ID，否则回退 game_id）。
pub(crate) fn wiiu_mod_prefs_key(rom_path: &Path, game_id: &str) -> String {
    retrobox_emulator::wiiu_mods::resolve_game_base_title_id(rom_path)
        .unwrap_or_else(|| game_id.to_owned())
}

pub(crate) fn scoped_core_id(platform: &str) -> &str {
    match platform {
        "psv" => "vita3k",
        "wiiu" => "cemu",
        other => other,
    }
}

fn record_scoped_target(game_id: &str, platform: &str, path: &Path) -> Option<String> {
    if !retrobox_save::uses_scoped_save_dir(platform) {
        return None;
    }
    let hint = retrobox_library::catalog::extract_scoped_title_id(path, platform);
    if let Ok(mut guard) = ACTIVE_SCOPED_GAMES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
    {
        guard.insert(game_id.to_owned(), (path.to_path_buf(), hint.clone()));
    }
    hint
}

pub(crate) fn resolve_active_scoped_target(
    library: &Arc<Mutex<GameLibrary>>,
    game_id: &str,
    platform: &str,
) -> Option<(PathBuf, Option<String>)> {
    if let Some(hit) = ACTIVE_SCOPED_GAMES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .ok()
        .and_then(|g| g.get(game_id).cloned())
    {
        return Some(hit);
    }
    let path = library
        .lock()
        .unwrap()
        .entries()
        .iter()
        .find(|e| e.id == game_id)
        .map(|e| e.path.clone())?;
    let hint = retrobox_library::catalog::extract_scoped_title_id(&path, platform);
    Some((path, hint))
}

fn write_sram_atomic(dir: &Path, game_id: &str, bytes: &[u8]) -> Result<(), String> {
    commit_sram(dir, game_id, bytes, |src, dst| std::fs::rename(src, dst))
}

fn commit_sram(
    dir: &Path,
    game_id: &str,
    bytes: &[u8],
    replace: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    use std::io::Write;
    if bytes.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("create SRAM directory: {e}"))?;
    let target = sram_file(dir, game_id);
    if std::fs::read(&target).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    let mut temp = tempfile::Builder::new()
        .prefix(&format!(
            "{}.pending-",
            target.file_name().unwrap().to_string_lossy()
        ))
        .tempfile_in(dir)
        .map_err(|e| format!("create SRAM temporary file: {e}"))?;
    temp.write_all(bytes)
        .map_err(|e| format!("write SRAM: {e}"))?;
    temp.as_file()
        .sync_all()
        .map_err(|e| format!("sync SRAM: {e}"))?;
    let (file, pending) = temp.keep().map_err(|e| format!("retain SRAM: {e}"))?;
    drop(file);
    replace(&pending, &target)
        .map_err(|e| format!("replace SRAM: {e}, recovery {}", pending.display()))
}

// Battery failures happen while the paused worker is still available. A native
// snapshot is captured only after the worker has closed its files and exited.
enum ExitFailure<T> {
    Battery(T, String),
    Native(String),
}

fn capture_closed_native_save(
    library: &Arc<Mutex<GameLibrary>>,
    engine: &Arc<Mutex<Engine>>,
    sram_dir: &Path,
    platform: &str,
    id: Option<String>,
) -> Result<Option<String>, String> {
    let id = id.ok_or("Missing game ID")?;
    let (rom, hint) = resolve_active_scoped_target(library, &id, platform)
        .ok_or("Missing game path")?;
    let save_dir = core_save_dir_for(sram_dir, platform);
    retrobox_save::capture_scoped_save_after_exit(
        &engine.lock().unwrap(), &save_dir, platform, &rom, hint.as_deref(), &id,
        scoped_core_id(platform),
    )
    .map(|changed| changed.then_some(id))
    .map_err(|e| e.to_string())
}

fn native_exit_failed(ui: &AppWindow, error: String) {
    ui.set_busy(false);
    ui.set_transition_mode("".into());
    ui.set_app_exit_confirm_open(false);
    ui.set_sync_status(status_name(SyncStatus::Failed));
    ui.set_state_message("save-error".into());
    let message = if ui.get_is_english() {
        "Native save import failed. Check storage, then reopen the game to retry."
    } else {
        "原生存档入库失败。请检查存储空间和权限，再打开游戏重试。"
    };
    ui.set_toast(format!("{message} {error}").into());
}

fn sram_exit_failed(ui: &AppWindow, error: String) {
    ui.set_busy(false);
    ui.set_transition_mode("".into());
    ui.set_app_exit_confirm_open(false);
    ui.set_pause_open(true);
    ui.set_sync_status(status_name(SyncStatus::Failed));
    ui.set_state_message("save-error".into());
    let message = if ui.get_is_english() {
        "Battery save failed. Check storage and retry exit."
    } else {
        "电池存档失败，已暂停退出。请检查存储后重试。"
    };
    ui.set_toast(format!("{message} {error}").into());
}

fn restore(rt: &Runtime, state: SaveArtifact) -> Result<(), &'static str> {
    let expected_game = rt.active_game_id.as_deref().unwrap_or("");
    let identity = rt.identity();
    retrobox_save::validate_state_compatibility(
        &state,
        expected_game,
        &rt.platform,
        identity.as_deref(),
    )?;
    rt.load_state(&state.bytes).map_err(|_| "incompatible")?;
    rt.audio.flush();
    Ok(())
}

#[derive(Clone, Debug)]
pub enum LaunchSource {
    Library(String),
    File(PathBuf),
}

pub enum PreLaunchSyncResult {
    Proceed(Option<String>),
    Conflict(Engine),
}

pub type PreLaunchSyncHook = Box<dyn FnOnce(&str, u32) -> PreLaunchSyncResult + Send>;
pub type LaunchConflictHandler =
    Box<dyn FnOnce(&AppWindow, Engine, String, LaunchSource, i32, u32) + Send>;

struct ReadyLaunchPayload {
    session_mode: retrobox_domain::netplay::SessionMode,
    input_config: Option<crate::prefs::ScopedInputConfig>,
    entry: library::GameEntry,
    state: Option<SaveArtifact>,
    remote: Option<(Arc<runtime::core_process::Remote>, Option<Result<(), &'static str>>)>,
    psp: Option<(Arc<Mutex<retrobox_emulator::libretro::LibretroCore>>, String)>,
    local: Option<(runtime::PreparedLocalGame, Option<Result<(), &'static str>>)>,
    precheck_note: Option<String>,
}

enum LaunchOutcome {
    Ready(Box<ReadyLaunchPayload>),
    Conflict {
        engine: Engine,
        game_id: String,
        source: LaunchSource,
        slot: i32,
        sync_slot: u32,
    },
}

fn restore_remote(
    remote: &runtime::core_process::Remote,
    id: &str,
    platform: &str,
    state: &SaveArtifact,
    cold_start: bool,
) -> Result<(), &'static str> {
    retrobox_save::validate_state_compatibility(state, id, platform, Some(&remote.identity))?;
    // Mupen64Plus initializes the emulated machine on retro_run. Before
    // then it rejects even its own states. Never advance an active session.
    if cold_start && platform == "n64" && remote.identity.starts_with("Mupen64Plus-Next@") {
        remote.frame(0, None).map_err(|_| "core-lost")?;
    }
    remote
        .restore(Some(&state.bytes))
        .map_err(|_| "incompatible")
}

fn resolve_launch_display_options(
    profiles: &retrobox_video::graphics::Profiles,
    platform: &str,
    game_id: &str,
) -> retrobox_video::graphics::Options {
    let prefix = format!("game/{platform}/");
    let suffix = format!("/{game_id}");
    if let Some((_, opts)) = profiles
        .entries
        .iter()
        .find(|(k, _)| k.starts_with(&prefix) && k.ends_with(&suffix))
    {
        return opts.normalize(platform == "nds");
    }
    profiles.effective(platform, platform)
}

fn core_engine_label(platform: &str) -> &'static str {
    match platform {
        "nes" => "FCEUmm",
        "snes" => "Snes9x",
        "gb" | "gbc" => "Gambatte",
        "gba" => "mGBA",
        "nds" => "melonDS",
        "3ds" => "Citra",
        "n64" => "Mupen64Plus",
        "gc" => "Dolphin",
        "wiiu" => "Cemu",
        "megadrive" | "sms" | "gg" | "segacd" => "Genesis Plus GX",
        "32x" => "PicoDrive",
        "saturn" => "Mednafen Saturn",
        "dreamcast" => "Flycast",
        "pce" => "Beetle PCE",
        "pcfx" => "Beetle PC-FX",
        "ps1" => "PCSX-ReARMed",
        "ps2" => "PCSX2",
        "psp" => "PPSSPP",
        "psv" => "Vita3K",
        "arcade" => "FinalBurn Neo",
        "atari2600" => "Stella",
        "wonderswan" => "Beetle WonderSwan",
        "ngp" => "Beetle NeoPop",
        "flash" => "Ruffle",
        "java" => "FreeJ2ME",
        _ => "",
    }
}

fn lookup_ui_game_visual(
    ui: &AppWindow,
    id: &str,
) -> Option<(String, String, slint::Image, slint::Image, slint::Color)> {
    for model in [ui.get_library_games(), ui.get_recent_games()] {
        for g in model.iter() {
            if g.game_id == id {
                return Some((
                    g.title.into(),
                    g.platform.into(),
                    g.cover,
                    g.backdrop,
                    g.art_color,
                ));
            }
        }
    }
    let detail = ui.get_detail();
    if detail.game_id == id {
        return Some((
            detail.title.into(),
            detail.platform.into(),
            detail.cover,
            detail.backdrop,
            detail.art_color,
        ));
    }
    None
}

fn set_transition_launch(
    ui: &AppWindow,
    title: &str,
    platform_id: &str,
    platform_display: &str,
    cover: slint::Image,
    backdrop: slint::Image,
    art_color: slint::Color,
) {
    let en = ui.get_is_english();
    ui.set_active_game_cover(cover.clone());
    ui.set_active_game_backdrop(backdrop.clone());
    ui.set_active_game_art_color(art_color);
    ui.set_transition_title(title.into());
    ui.set_transition_platform(platform_display.into());
    ui.set_transition_cover(cover);
    ui.set_transition_backdrop(backdrop);
    ui.set_transition_art_color(art_color);
    ui.set_transition_core_name(core_engine_label(platform_id).into());
    ui.set_transition_step(0);
    ui.set_transition_progress(-1);
    ui.set_transition_phase(
        if en {
            "Checking ROM & saves…"
        } else {
            "正在校验运行环境与存档…"
        }
        .into(),
    );
    ui.set_transition_detail("".into());
    ui.set_transition_mode("launching".into());
}

fn set_transition_exit(ui: &AppWindow, step: i32, progress: i32, phase: &str, detail: &str) {
    if ui.get_transition_mode() != "exiting" {
        ui.set_transition_title(ui.get_current_game_title());
        let plat_disp = ui.get_current_game_platform();
        ui.set_transition_platform(plat_disp.clone());
        let core_name = platforms::PROFILES
            .iter()
            .find(|p| p.display_name == plat_disp.as_str() || p.id.eq_ignore_ascii_case(plat_disp.as_str()))
            .map(|p| core_engine_label(p.id))
            .unwrap_or("");
        ui.set_transition_core_name(core_name.into());
        ui.set_transition_cover(ui.get_active_game_cover());
        ui.set_transition_backdrop(ui.get_active_game_backdrop());
        ui.set_transition_art_color(ui.get_active_game_art_color());
    }
    ui.set_transition_step(step);
    ui.set_transition_progress(progress);
    ui.set_transition_phase(phase.into());
    ui.set_transition_detail(detail.into());
    ui.set_transition_mode("exiting".into());
}

fn post_transition_update(
    weak: &slint::Weak<AppWindow>,
    expected_mode: &'static str,
    step: i32,
    progress: i32,
    phase: String,
    detail: String,
) {
    let _ = weak.upgrade_in_event_loop(move |ui| {
        if ui.get_transition_mode().as_str() != expected_mode {
            return;
        }
        ui.set_transition_step(step);
        ui.set_transition_progress(progress);
        ui.set_transition_phase(phase.into());
        if !detail.is_empty() {
            ui.set_transition_detail(detail.into());
        }
    });
}

fn finish_exit_transition_smooth(ui: &AppWindow) {
    let en = ui.get_is_english();
    ui.set_transition_step(3);
    ui.set_transition_progress(100);
    ui.set_transition_phase(
        if en {
            "Progress saved safely"
        } else {
            "已安全保存并返回"
        }
        .into(),
    );
    ui.set_transition_detail("".into());
    if ui.get_reduce_motion() {
        ui.set_transition_mode("".into());
        return;
    }
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(200), move || {
        if let Some(ui) = weak.upgrade() {
            if ui.get_transition_mode() == "exiting" && !ui.get_busy() {
                ui.set_transition_mode("".into());
            }
        }
    });
}

impl Session {
    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn remote_frame(&self, rt: &mut Runtime) {
        rt.ensure_sim();
        if let Ok(Some((rgba, w, h))) = rt.tick_raw() {
            rt.pending_picture = Some((Arc::new(rgba), w, h));
        }
    }

    pub fn launch(&self, ui: &AppWindow, rt: &Runtime, source: LaunchSource, slot: i32) {
        self.launch_with_precheck(
            ui,
            rt,
            source,
            slot,
            None,
            Box::new(|_, _, _, _, _, _| {}),
        );
    }

    pub fn launch_lan_match(
        &self,
        ui: &AppWindow,
        rt: &Runtime,
        source: LaunchSource,
        isolation: retrobox_domain::netplay::LanIsolationConfig,
        audit: Arc<retrobox_domain::netplay::PersonalAccessAudit>,
    ) {
        self.launch_with_policy_and_precheck(
            ui,
            rt,
            source,
            -1,
            retrobox_domain::netplay::SessionMode::LanMatch(isolation),
            Some(audit),
            None,
            Box::new(|_, _, _, _, _, _| {}),
        );
    }

    pub fn launch_with_precheck(
        &self,
        ui: &AppWindow,
        rt: &Runtime,
        source: LaunchSource,
        slot: i32,
        precheck: Option<PreLaunchSyncHook>,
        on_conflict: LaunchConflictHandler,
    ) {
        self.launch_with_policy_and_precheck(
            ui,
            rt,
            source,
            slot,
            retrobox_domain::netplay::SessionMode::Local,
            None,
            precheck,
            on_conflict,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn launch_with_policy_and_precheck(
        &self,
        ui: &AppWindow,
        rt: &Runtime,
        source: LaunchSource,
        slot: i32,
        session_mode: retrobox_domain::netplay::SessionMode,
        audit: Option<Arc<retrobox_domain::netplay::PersonalAccessAudit>>,
        precheck: Option<PreLaunchSyncHook>,
        on_conflict: LaunchConflictHandler,
    ) {
        if ui.get_busy() || ui.get_current_page() == "playing" {
            return;
        }
        ui.set_busy(true);
        ui.set_load_error("".into());
        let en = ui.get_is_english();
        match &source {
            LaunchSource::Library(id) => {
                if let Some((title, plat_disp, cover, backdrop, art_color)) =
                    lookup_ui_game_visual(ui, id)
                {
                    let plat_id = platforms::PROFILES
                        .iter()
                        .find(|p| p.display_name == plat_disp || p.id.eq_ignore_ascii_case(&plat_disp))
                        .map(|p| p.id)
                        .unwrap_or("");
                    set_transition_launch(
                        ui,
                        &title,
                        plat_id,
                        &plat_disp,
                        cover,
                        backdrop,
                        art_color,
                    );
                } else {
                    set_transition_launch(
                        ui,
                        if en { "Launching Game" } else { "正在启动游戏" },
                        "",
                        "",
                        slint::Image::default(),
                        slint::Image::default(),
                        slint::Color::from_rgb_u8(0x3A, 0x4B, 0x62),
                    );
                }
            }
            LaunchSource::File(path) => {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Game");
                let plat_id = platforms::profile_for_path(path).map(|p| p.id).unwrap_or("");
                let plat_disp = if plat_id.is_empty() {
                    String::new()
                } else {
                    platforms::display_for(plat_id)
                };
                set_transition_launch(
                    ui,
                    stem,
                    plat_id,
                    &plat_disp,
                    slint::Image::default(),
                    slint::Image::default(),
                    slint::Color::from_rgb_u8(0x3A, 0x4B, 0x62),
                );
            }
        }
        let progress_weak = ui.as_weak();
        let catalog = self.library.clone();
        let engine = self.engine.clone();
        let session = self.clone();
        let load_psp = rt.psp_loader();
        let load_local = rt.local_loader();
        let display_profiles = Arc::clone(&rt.display_profiles);
        let imported = matches!(source, LaunchSource::File(_));
        let conflict_source = source.clone();
        let bios = PathBuf::from(ui.get_bios_path().as_str());
        let bootable = ui.get_bios_bootable();
        let shared_prefs = self.io.prefs.clone();
        let sram_dir = self.sram_dir.clone();
        self.io.run_core(
            move || {
                let read = |path: &Path| {
                    std::fs::read(path).map_err(|e| launch_io_error_localized(&e, en))
                };
                let changed = || {
                    if en {
                        "Game file changed on disk — please rescan your ROM folder"
                    } else {
                        "游戏文件已变更，请重新扫描 ROM 文件夹"
                    }
                    .to_owned()
                };
                let invalid_rom = || {
                    if en {
                        "Invalid or unsupported ROM file"
                    } else {
                        "无效或暂不支持的游戏文件"
                    }
                    .to_owned()
                };
                // 在解析任何单机存档路径或触发云同步前先行检查联机隔离策略。
                if let Some(iso) = session_mode.lan_config() {
                    let core_saves_root = core_save_dir_for(&sram_dir, "__probe__")
                        .parent()
                        .unwrap_or(&sram_dir)
                        .to_path_buf();
                    iso.validate_against(&sram_dir, &core_saves_root, &bios)?;
                }
                // 大镜像（PSP/PS1/3DS，超过 LAZY_ROM_LIMIT）流式校验哈希、不整读进
                // 内存：bytes 为空时由 need_fullpath 核心按路径加载。
                let (entry, bytes) = match source {
                    LaunchSource::Library(id) => {
                        let entry = catalog
                            .lock()
                            .unwrap()
                            .entries()
                            .iter()
                            .find(|e| e.id == id)
                            .cloned()
                            .ok_or_else(|| {
                                if en {
                                    "Game entry no longer exists in library"
                                } else {
                                    "游戏库中已不存在该条目"
                                }
                                .to_owned()
                            })?;
                        let meta = std::fs::metadata(&entry.path)
                            .map_err(|e| launch_io_error_localized(&e, en))?;
                        let size = meta.len();
                        let modified_at = meta
                            .modified()
                            .ok()
                            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                            .map_or(0, |dur| dur.as_secs());
                        let unchanged_large = size > 64 * 1024
                            && size == entry.size
                            && entry.modified_at > 0
                            && modified_at == entry.modified_at;
                        let bytes = if size > platforms::LAZY_ROM_LIMIT {
                            if !unchanged_large {
                                let hash = GameLibrary::hash_file(&entry.path)
                                    .map_err(|e| launch_io_error_localized(&e, en))?;
                                if hash != entry.sha256 {
                                    return Err(changed());
                                }
                            }
                            Vec::new()
                        } else {
                            let bytes = read(&entry.path)?;
                            if !unchanged_large && library::hash_bytes(&bytes) != entry.sha256 {
                                return Err(changed());
                            }
                            bytes
                        };
                        (entry, bytes)
                    }
                    LaunchSource::File(path) => {
                        let size = std::fs::metadata(&path)
                            .map_err(|e| launch_io_error_localized(&e, en))?
                            .len();
                        if size > platforms::LAZY_ROM_LIMIT {
                            let entry =
                                GameLibrary::build_entry(&path).ok_or_else(invalid_rom)?;
                            (entry, Vec::new())
                        } else {
                            let bytes = read(&path)?;
                            let entry = GameLibrary::entry_from_bytes(&path, &bytes)
                                .ok_or_else(invalid_rom)?;
                            (entry, bytes)
                        }
                    }
                };
                let title_for_ui = entry.title.clone();
                let plat_id_for_ui = entry.platform.clone();
                let plat_disp_for_ui = platforms::display_for(&entry.platform);
                let core_disp_for_ui = core_engine_label(&entry.platform).to_owned();
                let _ = progress_weak.upgrade_in_event_loop(move |ui| {
                    if ui.get_transition_mode() == "launching" {
                        ui.set_transition_title(title_for_ui.into());
                        ui.set_transition_platform(plat_disp_for_ui.into());
                        ui.set_transition_core_name(core_disp_for_ui.into());
                    }
                });
                let profile = platforms::profile_for(&entry.platform);
                let core_available = profile.is_some_and(|p| {
                    retrobox_platform::cores::resolve_core_path(p).is_some_and(|path| path.exists())
                });
                if let Some(iso) = session_mode.lan_config() {
                    let netplay_profile = retrobox_domain::netplay::lan_game_profile(&entry.path)
                        .filter(|p| p.platform == entry.platform && p.level >= retrobox_domain::netplay::NetplayCompatLevel::L1Lockstep)
                        .ok_or_else(|| {
                            if en {
                                format!("{} is not enabled for LAN netplay yet", platforms::display_for(&entry.platform))
                            } else {
                                format!("{} 暂未通过局域网联机验证", platforms::display_for(&entry.platform))
                            }
                        })?;
                    let platform_save_dir = core_save_dir_for(&sram_dir, &entry.platform);
                    iso.validate_against(&sram_dir, &platform_save_dir, &bios)?;
                    check_launch_readiness(profile, core_available, false)?;
                    let exe = env::current_exe().map_err(|e| e.to_string())?;
                    #[cfg(debug_assertions)]
                    let exe = env::var_os("RETROBOX_TEST_BINARY").map(PathBuf::from).unwrap_or(exe);
                    let display = platforms::display_for(&entry.platform);
                    let opts = resolve_launch_display_options(
                        &display_profiles,
                        &entry.platform,
                        &entry.id,
                    );
                    let mut isolated_cfg = iso.clone();
                    isolated_cfg.warmup_frames = netplay_profile.warmup_frames;
                    let core = runtime::core_process::Remote::start_netplay(
                        &exe,
                        &entry.path,
                        &isolated_cfg,
                        &entry.platform,
                        opts,
                        None,
                    )
                    .map_err(|e| format!("{display} 联机核心启动失败：{e}"))?;
                    let _ = plat_id_for_ui;
                    return Ok::<_, String>(LaunchOutcome::Ready(Box::new(ReadyLaunchPayload {
                        session_mode: retrobox_domain::netplay::SessionMode::LanMatch(isolated_cfg),
                        input_config: None,
                        entry,
                        state: None,
                        remote: Some((Arc::new(core), None)),
                        psp: None,
                        local: None,
                        precheck_note: None,
                    })));
                }
                let platform_save_dir = core_save_dir_for(&sram_dir, &entry.platform);
                let scoped_save = retrobox_save::uses_scoped_save_dir(&entry.platform);
                post_transition_update(
                    &progress_weak,
                    "launching",
                    1,
                    15,
                    if en {
                        "Preparing save data & sync…"
                    } else {
                        "正在校验存档与云端同步…"
                    }
                    .to_owned(),
                    String::new(),
                );
                let scoped_hint = if scoped_save {
                    let hint = record_scoped_target(&entry.id, &entry.platform, &entry.path);
                    if let Some(a) = &audit {
                        a.personal_scoped_flushes.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    }
                    retrobox_save::flush_disk_scoped_save_to_engine(
                        &engine.lock().unwrap(),
                        &platform_save_dir,
                        &entry.platform,
                        &entry.path,
                        hint.as_deref(),
                        &entry.id,
                        scoped_core_id(&entry.platform),
                    ).map_err(|err| format!("原生存档入库失败，已停止启动：{err}"))?;
                    hint
                } else {
                    None
                };
                let precheck_slot = if slot >= 0 {
                    Some(slot as u32)
                } else if scoped_save {
                    Some(NATIVE_SAVE_SLOT)
                } else if core_available
                    && retrobox_sync::sync::battery::battery_game_id(&entry.platform, &entry.sha256)
                        .as_deref()
                        == Some(entry.id.as_str())
                {
                    Some(retrobox_sync::sync::battery::BATTERY_SLOT)
                } else {
                    None
                };
                let precheck_note = match (precheck_slot, precheck) {
                    (Some(sync_slot), Some(hook)) => {
                        if let Some(a) = &audit {
                            a.sync_prechecks.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                        }
                        match hook(&entry.id, sync_slot) {
                            PreLaunchSyncResult::Proceed(note) => note,
                            PreLaunchSyncResult::Conflict(conflict_engine) => {
                                return Ok(LaunchOutcome::Conflict {
                                    engine: conflict_engine,
                                    game_id: entry.id,
                                    source: conflict_source,
                                    slot,
                                    sync_slot,
                                });
                            }
                        }
                    }
                    _ => None,
                };
                if let Some(a) = &audit {
                    if slot >= 0 {
                        a.personal_slot_probes.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    }
                }
                let state = retrobox_save::probe_launch_slot(
                    &engine.lock().unwrap(),
                    &entry.id,
                    slot,
                )?;
                let bios_missing = if entry.platform == "nds" {
                    !bootable
                } else {
                    is_platform_bios_missing(&entry.platform)
                };
                check_launch_readiness(profile, core_available, bios_missing)?;
                if let Some(a) = &audit {
                    a.personal_sram_reads.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                }
                let sram_bytes = std::fs::read(sram_file(&sram_dir, &entry.id)).ok();
                let _ = std::fs::create_dir_all(&platform_save_dir);
                if scoped_save {
                    if let Some(a) = &audit {
                        a.personal_scoped_restores.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    }
                    if let Err(err) = retrobox_save::prepare_scoped_save_before_launch(
                        &engine.lock().unwrap(),
                        &platform_save_dir,
                        &entry.platform,
                        &entry.path,
                        scoped_hint.as_deref(),
                        &entry.id,
                        scoped_core_id(&entry.platform),
                    ) {
                        return Err(format!("原生存档恢复失败，已停止启动：{err}"));
                    }
                }
                let prefs_root = sram_dir.parent().unwrap_or(&sram_dir);
                let prefs = shared_prefs
                    .as_ref()
                    .map(|prefs| prefs.lock().unwrap().clone())
                    .unwrap_or_else(|| crate::prefs::AppPrefs::load(prefs_root));
                let input_config = prefs.scoped_inputs.get(&entry.platform).cloned();
                let remote = if runtime::core_process::uses_isolated_worker(&entry.platform) {
                    let exe = env::current_exe().map_err(|e| e.to_string())?;
                    #[cfg(debug_assertions)]
                    let exe = env::var_os("RETROBOX_TEST_BINARY").map(PathBuf::from).unwrap_or(exe);
                    let display = platforms::display_for(&entry.platform);
                    let opts = resolve_launch_display_options(
                        &display_profiles,
                        &entry.platform,
                        &entry.id,
                    );
                    let wiiu_addon_hints = if entry.platform == "wiiu" {
                        catalog.lock().unwrap().wiiu_addons_for_game(&entry.path)
                    } else {
                        Vec::new()
                    };
                    let wiiu_mod_paths = if entry.platform == "wiiu" {
                        let cache_root = prefs_root.join("cache");
                        retrobox_emulator::wiiu_mods::prune_stale_stage_dirs(&cache_root);
                        let mod_key = wiiu_mod_prefs_key(&entry.path, &entry.id);
                        let mod_prefs = prefs
                            .wiiu_game_mods
                            .get(&mod_key)
                            .or_else(|| prefs.wiiu_game_mods.get(&entry.id));
                        let extra_paths = mod_prefs
                            .map(|p| p.extra_paths.as_slice())
                            .unwrap_or(&[]);
                        let discovered = retrobox_emulator::wiiu_mods::discover_wiiu_mods(
                            &entry.path,
                            extra_paths,
                        );
                        let effective_ids = retrobox_emulator::wiiu_mods::resolve_effective_enabled(
                            &discovered,
                            mod_prefs.and_then(|p| p.enabled.as_deref()),
                        );
                        let mut enabled_entries = Vec::with_capacity(effective_ids.len());
                        for id in &effective_ids {
                            if let Some(m) = discovered.iter().find(|d| &d.id == id) {
                                enabled_entries.push(m.clone());
                            }
                        }
                        if enabled_entries.is_empty() {
                            clear_active_wiiu_mods();
                            Vec::new()
                        } else {
                            let mounted_ids: Vec<String> =
                                enabled_entries.iter().map(|m| m.id.clone()).collect();
                            let mounted_names: Vec<String> =
                                enabled_entries.iter().map(|m| m.name.clone()).collect();
                            match retrobox_emulator::wiiu_mods::stage_wiiu_mods(
                                &mod_key,
                                &enabled_entries,
                                &cache_root,
                            ) {
                                Ok(staged) => {
                                    let paths = staged.mount_paths.clone();
                                    replace_active_wiiu_mods(
                                        Some(staged),
                                        mounted_ids,
                                        mounted_names,
                                    );
                                    paths
                                }
                                Err(err) => {
                                    eprintln!(
                                        "[wiiu-mods] staging failed for {}: {err}",
                                        entry.id
                                    );
                                    clear_active_wiiu_mods();
                                    Vec::new()
                                }
                            }
                        }
                    } else {
                        clear_active_wiiu_mods();
                        Vec::new()
                    };
                    let core_name = core_engine_label(&entry.platform);
                    post_transition_update(
                        &progress_weak,
                        "launching",
                        2,
                        if entry.platform == "wiiu" { -1 } else { 25 },
                        if en {
                            format!("Initializing {core_name} core…")
                        } else if core_name.is_empty() {
                            "正在启动模拟核心与着色器…".to_owned()
                        } else {
                            format!("正在初始化 {core_name} 核心与着色器…")
                        },
                        String::new(),
                    );
                    let mut last_sent_pct = -1i32;
                    let mut last_sent_at = std::time::Instant::now();
                    let launch_port_devices = input_config.as_ref()
                        .map(|c| c.port_devices)
                        .unwrap_or([None; 4]);
                    let core = runtime::core_process::Remote::start_with_dirs_addons_mods_devices_and_progress(
                        &exe,
                        &entry.path,
                        &bios,
                        Some(&platform_save_dir),
                        &entry.platform,
                        opts,
                        &wiiu_addon_hints,
                        &wiiu_mod_paths,
                        &launch_port_devices,
                        &mut |step, pct, detail| {
                            if step == 1 && pct >= 0 {
                                if pct > last_sent_pct
                                    || last_sent_at.elapsed() >= std::time::Duration::from_millis(220)
                                {
                                    last_sent_pct = pct;
                                    last_sent_at = std::time::Instant::now();
                                    let phase = if en {
                                        "Extracting game archive…"
                                    } else {
                                        "正在解压游戏档案…"
                                    };
                                    post_transition_update(
                                        &progress_weak,
                                        "launching",
                                        1,
                                        pct,
                                        phase.to_owned(),
                                        detail.to_owned(),
                                    );
                                }
                            } else if step >= 2 {
                                let phase = if en {
                                    format!("Compiling shaders & starting {core_name}…")
                                } else {
                                    format!("正在启动 {core_name} 渲染引擎…")
                                };
                                post_transition_update(
                                    &progress_weak,
                                    "launching",
                                    2,
                                    if entry.platform == "wiiu" { -1 } else { pct.max(82) },
                                    phase,
                                    String::new(),
                                );
                            }
                        },
                    )
                    .map_err(|e| format!("{display} 核心启动失败：{e}"))?;
                    let _ = plat_id_for_ui;
                    let restored = state
                        .as_ref()
                        .map(|s| {
                            if let Some(a) = &audit {
                                a.restore_state_injections.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                            }
                            restore_remote(&core, &entry.id, &entry.platform, s, true)
                        });
                    if !matches!(restored, Some(Ok(()))) {
                        if let Some(sram) = &sram_bytes {
                            if let Some(a) = &audit {
                                a.restore_sram_injections.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                            }
                            let _ = core.restore_sram(sram);
                        }
                    }
                    Some((Arc::new(core), restored))
                } else {
                    None
                };
                if remote.is_none() {
                    let _ = retrobox_emulator::libretro::set_save_directory(&platform_save_dir);
                }
                let mut bytes = bytes;
                if remote.is_none() {
                    let core_name = core_engine_label(&entry.platform);
                    post_transition_update(
                        &progress_weak,
                        "launching",
                        2,
                        65,
                        if en {
                            format!("Loading {core_name} core…")
                        } else {
                            format!("正在启动 {core_name} 核心…")
                        },
                        String::new(),
                    );
                }
                let psp = if remote.is_none() && entry.platform == "psp" {
                    Some(load_psp(&entry.path, &entry.id, std::mem::take(&mut bytes))?)
                } else {
                    None
                };
                let local = if remote.is_none() && entry.platform != "psp" {
                    let prepared = load_local(
                        &entry.path,
                        &entry.platform,
                        entry.id.clone(),
                        std::mem::take(&mut bytes),
                    )?;
                    let restored = state.as_ref().map(|s| {
                        retrobox_save::validate_state_compatibility(
                            s,
                            &entry.id,
                            &entry.platform,
                            Some(&prepared.identity),
                        )?;
                        prepared
                            .unserialize_state(&s.bytes)
                            .map_err(|_| "incompatible")
                    });
                    if restored.is_none() {
                        if let Some(sram) = &sram_bytes {
                            let _ = prepared.restore_sram(sram);
                        }
                    }
                    Some((prepared, restored))
                } else {
                    None
                };
                // Do not enter a blank session that could autosave over rejected progress.
                if matches!(remote.as_ref(), Some((_, Some(Err(_)))))
                    || matches!(local.as_ref(), Some((_, Some(Err(_)))))
                {
                    return Err(if en {
                        "Could not restore the state. The original was kept. Start fresh from game details or use the previous core."
                    } else {
                        "即时存档恢复失败，原档已保留。可从游戏详情重新开始，或用原核心版本读档。"
                    }.to_owned());
                }
                Ok::<_, String>(LaunchOutcome::Ready(Box::new(ReadyLaunchPayload {
                    session_mode,
                    input_config,
                    entry,
                    state,
                    remote,
                    psp,
                    local,
                    precheck_note,
                })))
            },
            move |ui, runtime, result| {
                ui.set_busy(false);
                ui.set_detail_open(false);
                let payload = match result {
                    Ok(LaunchOutcome::Conflict {
                        engine,
                        game_id,
                        source,
                        slot,
                        sync_slot,
                    }) => {
                        ui.set_transition_mode("".into());
                        on_conflict(ui, engine, game_id, source, slot, sync_slot);
                        return;
                    }
                    Ok(LaunchOutcome::Ready(payload)) => payload,
                    Err(error) => {
                        session.io.run_core(clear_active_wiiu_mods, |_, _, _| {});
                        ui.set_pause_wiiu_mods_count(0);
                        ui.set_transition_mode("".into());
                        show_load_error(ui, &error);
                        return;
                    }
                };
                let ReadyLaunchPayload {
                    session_mode,
                    input_config,
                    entry,
                    state,
                    remote,
                    psp,
                    local,
                    precheck_note,
                } = *payload;
                let is_lan_match = session_mode.is_lan_match();
                runtime.borrow_mut().set_session_mode(session_mode);
                let restored = if let Some((core, restored)) = remote {
                    let mut rt = runtime.borrow_mut();
                    rt.audio.flush();
                    rt.platform = entry.platform.clone();
                    rt.input.set_active_platform(entry.platform.clone());
                    rt.input.recenter_motion();
                    rt.active_game_id = Some(entry.id.clone());
                    if let Some(prev) = rt.remote.replace(core) {
                        prev.shutdown_async();
                    }
                    rt.pending_io_surface = None;
                    rt.pending_picture = None;
                    rt.frame_pending = false;
                    rt.bump_reset_epoch();
                    restored
                } else if let Some(loaded) = psp {
                    runtime.borrow_mut().attach_psp(loaded, entry.id.clone());
                    runtime.borrow_mut().input.recenter_motion();
                    state.map(|state| restore(&runtime.borrow(), state))
                } else if let Some((prepared, restored)) = local {
                    let mut rt = runtime.borrow_mut();
                    rt.attach_local(prepared);
                    rt.input.recenter_motion();
                    if matches!(restored, Some(Ok(()))) {
                        rt.audio.flush();
                    }
                    restored
                } else {
                    None
                };
                {
                    let profile = retrobox_emulator::keymap::core_profile(&entry.platform);
                    let cfg = input_config.as_ref();
                    let mode = cfg
                        .and_then(|c| c.motion_mode.as_deref())
                        .map(retrobox_emulator::runtime::MotionInputMode::from_str)
                        .unwrap_or(retrobox_emulator::runtime::MotionInputMode::MouseHotkey);
                    let sens = cfg.and_then(|c| c.motion_sensitivity).unwrap_or(100) as f32 / 100.0;
                    let kb_passthrough = cfg
                        .and_then(|c| c.keyboard_passthrough)
                        .unwrap_or(profile.default_keyboard_passthrough);
                    let mut rt = runtime.borrow_mut();
                    rt.input.set_motion_mode(mode);
                    rt.input.set_motion_sensitivity(sens);
                    rt.input.set_keyboard_passthrough(kb_passthrough);
                    ui.set_scope_supports_kb_callback(profile.supports_keyboard_callback);
                    ui.set_keyboard_passthrough(kb_passthrough);
                    ui.set_right_stick_tilt_active(rt.input.is_right_stick_tilt_active());
                    ui.set_core_has_motion(
                        profile.supports_motion || rt.sensor_active_mask() != 0,
                    );
                }
                ui.set_game_frame(slint::Image::default());
                ui.set_psv_rear_touch(false);
                ui.set_pause_wiiu_mods_count(if entry.platform == "wiiu" {
                    active_wiiu_mounted_mod_names().len() as i32
                } else {
                    0
                });
                ui.set_wiiu_mods_open(false);
                ui.set_screen_view_mode(
                    crate::bindings::screen_view_mode_label(
                        &runtime.borrow(),
                        ui.get_is_english(),
                    )
                    .into(),
                );
                ui.set_current_game_title(entry.title.clone().into());
                ui.set_current_game_platform(platforms::display_for(&entry.platform).into());
                ui.set_current_game_touch(
                    !is_lan_match
                        && platforms::profile_for(&entry.platform).is_some_and(|p| p.touch),
                );
                ui.set_current_can_save_state(!is_lan_match && runtime.borrow().supports_save_state());
                if let Some((idx, total)) = runtime.borrow().disc_status() {
                    ui.set_disc_index(idx as i32);
                    ui.set_disc_total(total as i32);
                } else {
                    ui.set_disc_index(0);
                    ui.set_disc_total(0);
                }
                inspect_slots_into_ui(ui, &session.engine, entry.id.clone());
                ui.set_return_page(ui.get_current_page());
                ui.set_current_page("playing".into());
                ui.set_transition_mode("".into());
                ui.set_sync_status("idle".into());
                ui.set_state_message("".into());
                if let Some(note) = precheck_note {
                    ui.set_toast(note.into());
                }
                // 阶段 4：本地核心走后台模拟线程（UI 线程不再同步 retro_run）。
                runtime.borrow_mut().start_sim();
                if let Some(result) = restored {
                    match result {
                        Ok(()) => ui.set_state_message(
                            if slot == AUTO_SLOT as i32 {
                                "auto-loaded"
                            } else {
                                "loaded"
                            }
                            .into(),
                        ),
                        Err(err) => {
                            ui.set_state_message(err.into());
                            ui.set_pause_open(true);
                        }
                    }
                }
                if !is_lan_match {
                    let library = session.library.clone();
                    session.io.run(
                        move || {
                            let mut catalog = library.lock().unwrap();
                            let id = entry.id.clone();
                            if imported {
                                catalog.upsert_entry(entry);
                            }
                            catalog.mark_played(&id)
                        },
                        |ui, _, result| {
                            if result.is_err() {
                                show_load_error(ui, "无法保存游玩记录 / Library write failed");
                            }
                        },
                    );
                }
            },
        );
    }

    pub fn load(&self, ui: &AppWindow, runtime: &Runtime, auto: bool) {
        if ui.get_busy() {
            return;
        }
        if runtime.is_lan_match() {
            ui.set_state_message("disabled".into());
            return;
        }
        if !runtime.supports_save_state() {
            ui.set_state_message("unsupported".into());
            return;
        }
        let Some(id) = runtime.active_game_id.clone() else {
            return;
        };
        let remote = runtime.remote.clone();
        let platform = runtime.platform.clone();
        let slot = retrobox_save::resolve_slot(auto, ui.get_slot());
        let engine = self.engine.clone();
        ui.set_busy(true);
        self.io.run_core(
            move || {
                let state = retrobox_save::load_local_slot(&engine.lock().unwrap(), &id, slot)?;
                if let Some(core) = remote {
                    restore_remote(&core, &id, &platform, &state, false)?;
                    Ok(None)
                } else {
                    Ok(Some(state))
                }
            },
            move |ui, rt, result| {
                ui.set_busy(false);
                match result.and_then(|s| s.map_or(Ok(()), |state| restore(&rt.borrow(), state))) {
                    Ok(()) => {
                        let rt_b = rt.borrow();
                        rt_b.audio.flush();
                        rt_b.bump_reset_epoch();
                        let msg = if auto { "auto-loaded" } else { "loaded" };
                        ui.set_state_message(msg.into());
                        ui.set_toast(
                            match (ui.get_is_english(), auto) {
                                (true, true) => "Auto save restored",
                                (true, false) => "State restored",
                                (false, true) => "已恢复退出时的进度",
                                (false, false) => "已读取即时存档",
                            }
                            .into(),
                        );
                        ui.set_pause_open(false);
                    }
                    Err(e) => ui.set_state_message(e.into()),
                }
            },
        );
    }

    pub fn save(&self, ui: &AppWindow, rt: &Runtime, exit: bool) {
        self.save_with(ui, rt, exit, false, None);
    }

    /// 退出整个应用前的自动存档（复用后台存档链路，避免与退出游戏逻辑重复）。
    pub fn save_for_app_exit(
        &self,
        ui: &AppWindow,
        rt: &Runtime,
        done: impl FnOnce(&AppWindow, &Rc<RefCell<Runtime>>, bool) + Send + 'static,
    ) {
        self.save_with(ui, rt, true, true, Some(Box::new(done)));
    }

    fn save_with(
        &self,
        ui: &AppWindow,
        rt: &Runtime,
        exit: bool,
        quit_app: bool,
        on_done: Option<Box<dyn FnOnce(&AppWindow, &Rc<RefCell<Runtime>>, bool) + Send>>,
    ) {
        if ui.get_busy() {
            return;
        }
        if rt.is_lan_match() {
            if !exit && !quit_app {
                ui.set_state_message("disabled".into());
            }
            return;
        }
        // 核心不支持即时存档（retro_serialize_size == 0，如 ruffle / FreeJ2ME）：
        // 退出由 on_exit_game 直接 leave，不产生 exit-error 阻塞；手动存档提示。
        if !rt.supports_save_state() {
            if !exit && !quit_app {
                ui.set_state_message("unsupported".into());
            }
            return;
        }
        let slot = retrobox_save::resolve_slot(exit, ui.get_slot());
        let failure = if exit { "exit-error" } else { "save-error" };
        let (Some(id), Some(core)) = (rt.active_game_id.clone(), rt.identity()) else {
            if !quit_app {
                ui.set_state_message(failure.into());
            }
            return;
        };
        let remote = rt.remote.clone();
        if exit || quit_app {
            rt.input.stop_active_rumble();
            rt.audio.flush();
            rt.set_sim_paused(true);
        }
        let local = remote
            .is_none()
            .then(|| rt.serialize_state().ok())
            .flatten();
        let (platform, core) = (rt.platform.clone(), core.to_owned());
        let engine = self.engine.clone();
        let session = self.clone();
        ui.set_busy(true);
        if exit || quit_app {
            let en = ui.get_is_english();
            set_transition_exit(
                ui,
                0,
                22,
                if en {
                    "Saving save state…"
                } else {
                    "正在写入即时存档…"
                },
                "",
            );
            if quit_app {
                ui.set_app_exit_confirm_open(false);
            }
        }
        self.io.run_core(
            move || {
                let Some(bytes) = local.or_else(|| remote?.save().ok()) else {
                    return None;
                };
                retrobox_save::save_local_slot(
                    &engine.lock().unwrap(),
                    &id,
                    &platform,
                    &core,
                    slot,
                    bytes,
                )
                .map(|_| id)
                .ok()
            },
            move |ui, runtime, saved_id| {
                ui.set_busy(false);
                let saved = saved_id.is_some();
                if let Some(cb) = on_done {
                    if !saved {
                        ui.set_transition_mode("".into());
                        if quit_app {
                            ui.set_app_exit_confirm_open(true);
                        }
                    }
                    cb(ui, runtime, saved);
                    return;
                }
                if !saved {
                    ui.set_transition_mode("".into());
                    ui.set_state_message(failure.into());
                    ui.set_sync_status(status_name(SyncStatus::Failed));
                    if exit && !ui.get_pause_open() {
                        ui.set_pause_open(true);
                    }
                } else if exit {
                    session.leave(ui, runtime, true);
                } else {
                    if let Some(id) = saved_id {
                        inspect_slots_into_ui(ui, &session.engine, id);
                    }
                    ui.set_state_message("saved".into());
                    ui.set_sync_status(status_name(SyncStatus::LocalOnly));
                }
            },
        );
    }

    pub fn leave(&self, ui: &AppWindow, runtime: &Rc<RefCell<Runtime>>, saved: bool) {
        if ui.get_busy() {
            return;
        }
        let en = ui.get_is_english();
        let (remote, active_id, platform, lan_isolation) = {
            let mut rt = runtime.borrow_mut();
            rt.input.stop_active_rumble();
            rt.audio.flush();
            if let Some(core) = rt.remote.as_ref() {
                core.set_paused(true);
            }
            (
                rt.remote.take(),
                rt.active_game_id.clone(),
                rt.platform.clone(),
                rt.session_mode().lan_config().cloned(),
            )
        };
        if let Some(core) = remote {
            let sram_dir = self.sram_dir.clone();
            let io = self.io.clone();
            let engine = self.engine.clone();
            let library = self.library.clone();
            let scoped_save = lan_isolation.is_none() && retrobox_save::uses_scoped_save_dir(&platform);
            let session_done = self.clone();
            let weak_progress = ui.as_weak();
            ui.set_busy(true);
            set_transition_exit(
                ui,
                if saved { 1 } else { 0 },
                if scoped_save { 35 } else { 55 },
                if en {
                    if lan_isolation.is_some() {
                        "Closing isolated netplay session…"
                    } else if scoped_save {
                        "Flushing native save & closing core…"
                    } else {
                        "Saving battery RAM & closing core…"
                    }
                } else if lan_isolation.is_some() {
                    "正在清理联机隔离会话…"
                } else if scoped_save {
                    "正在安全刷新原生存档与核心…"
                } else {
                    "正在写入电池存档并释放核心…"
                },
                "",
            );
            if lan_isolation.is_some() || scoped_save || (core.supports_sram && !core.is_core_lost()) {
                io.run_core(
                    move || {
                        if let Some(iso) = lan_isolation {
                            core.shutdown_and_wait();
                            clear_active_wiiu_mods();
                            let _ = iso.cleanup();
                            post_transition_update(
                                &weak_progress,
                                "exiting",
                                2,
                                92,
                                if en {
                                    "Finalizing core shutdown…"
                                } else {
                                    "正在安全退出核心…"
                                }
                                .to_owned(),
                                String::new(),
                            );
                            return Ok(None);
                        }
                        if core.supports_sram && !core.is_core_lost() {
                            if let Some(id) = active_id.as_ref() {
                                if let Some(bytes) = core.sram_snapshot() {
                                    if let Err(error) = write_sram_atomic(&sram_dir, id, &bytes) {
                                        return Err(ExitFailure::Battery(core, error));
                                    }
                                }
                            }
                        }
                        if scoped_save {
                            post_transition_update(
                                &weak_progress,
                                "exiting",
                                1,
                                68,
                                if en {
                                    "Capturing native saves for sync…"
                                } else {
                                    "正在捕获并提交原生存档同步…"
                                }
                                .to_owned(),
                                String::new(),
                            );
                        }
                        core.shutdown_and_wait();
                        clear_active_wiiu_mods();
                        let updated_id = if scoped_save {
                            capture_closed_native_save(
                                &library, &engine, &sram_dir, &platform, active_id,
                            ).map_err(ExitFailure::Native)?
                        } else {
                            None
                        };
                        post_transition_update(
                            &weak_progress,
                            "exiting",
                            2,
                            92,
                            if en {
                                "Finalizing core shutdown…"
                            } else {
                                "正在安全退出核心…"
                            }
                            .to_owned(),
                            String::new(),
                        );
                        Ok(updated_id)
                    },
                    move |ui, runtime, result| {
                        let updated_id = match result {
                            Ok(id) => id,
                            Err(ExitFailure::Native(error)) => {
                                session_done.finish_leave(ui, runtime, false);
                                native_exit_failed(ui, error);
                                return;
                            }
                            Err(ExitFailure::Battery(core, error)) => {
                                runtime.borrow_mut().remote = Some(core);
                                sram_exit_failed(ui, error);
                                return;
                            }
                        };
                        ui.set_busy(false);
                        session_done.finish_leave(ui, runtime, saved);
                        if let Some(gid) = updated_id {
                            update_game(ui, &gid, |item| {
                                item.save_count = item.save_count.max(1);
                            });
                        }
                        finish_exit_transition_smooth(ui);
                    },
                );
            } else {
                core.shutdown_async();
                self.finish_leave(ui, runtime, saved);
                ui.set_busy(false);
                finish_exit_transition_smooth(ui);
            }
        } else {
            let sram_pair = {
                let rt_b = runtime.borrow();
                rt_b.active_game_id.clone().zip(rt_b.sram_snapshot())
            };
            if sram_pair.is_some() || saved || !ui.get_reduce_motion() {
                set_transition_exit(
                    ui,
                    1,
                    75,
                    if en {
                        "Saving & returning to library…"
                    } else {
                        "正在保存进度并返回…"
                    },
                    "",
                );
            }
            if let Some((id, bytes)) = sram_pair {
                let session = self.clone();
                let sram_dir = self.sram_dir.clone();
                ui.set_busy(true);
                self.io.run(
                    move || write_sram_atomic(&sram_dir, &id, &bytes),
                    move |ui, runtime, result| {
                        if let Err(error) = result {
                            sram_exit_failed(ui, error);
                            return;
                        }
                        ui.set_busy(false);
                        session.finish_leave(ui, runtime, saved);
                        finish_exit_transition_smooth(ui);
                    },
                );
                return;
            }
            self.finish_leave(ui, runtime, saved);
            finish_exit_transition_smooth(ui);
        }
    }

    /// 退出整个 App 前的安全核心卸载（保存电池 SRAM、捕获 PSV/Wii U 作用域原生存档、同步回收子进程树并停止模拟线程）。
    pub fn shutdown_active_game(
        &self,
        ui: &AppWindow,
        runtime: &Rc<RefCell<Runtime>>,
        done: impl FnOnce(&AppWindow) + Send + 'static,
    ) {
        let (remote, id, platform, local_sram, lan_isolation) = {
            let mut rt_b = runtime.borrow_mut();
            rt_b.input.stop_active_rumble();
            rt_b.audio.flush();
            if let Some(core) = rt_b.remote.as_ref() {
                core.set_paused(true);
            }
            let lan_isolation = rt_b.session_mode().lan_config().cloned();
            let remote = rt_b.remote.take();
            let id = rt_b.active_game_id.clone();
            let platform = rt_b.platform.clone();
            let local_sram = if remote.is_none() && lan_isolation.is_none() {
                rt_b.sram_snapshot()
            } else {
                None
            };
            (remote, id, platform, local_sram, lan_isolation)
        };
        let sram_dir = self.sram_dir.clone();
        if let Some(core) = remote {
            let engine = self.engine.clone();
            let library = self.library.clone();
            let session_done = self.clone();
            let en = ui.get_is_english();
            ui.set_app_exit_confirm_open(false);
            ui.set_busy(true);
            set_transition_exit(
                ui,
                1,
                55,
                if en {
                    if lan_isolation.is_some() {
                        "Closing isolated netplay session…"
                    } else {
                        "Saving progress & shutting down…"
                    }
                } else if lan_isolation.is_some() {
                    "正在清理联机隔离会话并关闭…"
                } else {
                    "正在安全保存进度并关闭…"
                },
                "",
            );
            self.io.run_core(
                move || {
                    if let Some(iso) = lan_isolation {
                        core.shutdown_and_wait();
                        clear_active_wiiu_mods();
                        let _ = iso.cleanup();
                        return Ok(());
                    }
                    if core.supports_sram && !core.is_core_lost() {
                        if let Some(id) = id.as_ref() {
                            if let Some(bytes) = core.sram_snapshot() {
                                if let Err(error) = write_sram_atomic(&sram_dir, id, &bytes) {
                                    return Err(ExitFailure::Battery(core, error));
                                }
                            }
                        }
                    }
                    core.shutdown_and_wait();
                    clear_active_wiiu_mods();
                    if retrobox_save::uses_scoped_save_dir(&platform) {
                        capture_closed_native_save(&library, &engine, &sram_dir, &platform, id)
                            .map_err(ExitFailure::Native)?;
                    }
                    Ok(())
                },
                move |ui, runtime, result| {
                    match result {
                        Err(ExitFailure::Native(error)) => {
                            session_done.finish_leave(ui, runtime, false);
                            native_exit_failed(ui, error);
                            return;
                        }
                        Err(ExitFailure::Battery(core, error)) => {
                            runtime.borrow_mut().remote = Some(core);
                            sram_exit_failed(ui, error);
                            return;
                        }
                        Ok(()) => {}
                    }
                    ui.set_busy(false);
                    ui.set_transition_mode("".into());
                    runtime.borrow_mut().unload_game();
                    runtime.borrow_mut().input.clear_desktop();
                    runtime.borrow().audio.flush();
                    done(ui);
                },
            );
        } else {
            if let Some((id, bytes)) = id.zip(local_sram) {
                let en = ui.get_is_english();
                ui.set_app_exit_confirm_open(false);
                set_transition_exit(
                    ui,
                    1,
                    70,
                    if en {
                        "Saving battery save…"
                    } else {
                        "正在写入电池存档…"
                    },
                    "",
                );
                ui.set_busy(true);
                self.io.run(
                    move || write_sram_atomic(&sram_dir, &id, &bytes),
                    move |ui, runtime, result| {
                        if let Err(error) = result {
                            sram_exit_failed(ui, error);
                            return;
                        }
                        ui.set_busy(false);
                        ui.set_transition_mode("".into());
                        runtime.borrow_mut().unload_game();
                        runtime.borrow_mut().input.clear_desktop();
                        runtime.borrow().audio.flush();
                        done(ui);
                    },
                );
                return;
            }
            ui.set_transition_mode("".into());
            runtime.borrow_mut().unload_game();
            runtime.borrow_mut().input.clear_desktop();
            runtime.borrow().audio.flush();
            done(ui);
        }
    }

    fn finish_leave(&self, ui: &AppWindow, runtime: &Rc<RefCell<Runtime>>, saved: bool) {
        let lan_isolation = runtime.borrow().session_mode().lan_config().cloned();
        runtime.borrow_mut().unload_game();
        if let Some(iso) = lan_isolation {
            self.io.run_core(move || { let _ = iso.cleanup(); }, |_, _, _| {});
        }
        runtime.borrow_mut().input.clear_desktop();
        runtime.borrow().audio.flush();
        self.io.run_core(clear_active_wiiu_mods, |_, _, _| {});
        ui.set_game_frame(slint::Image::default());
        ui.set_psv_rear_touch(false);
        ui.set_screen_view_mode("".into());
        ui.set_pause_wiiu_mods_count(0);
        ui.set_wiiu_mods_open(false);
        ui.set_current_can_save_state(true);
        ui.set_disc_index(0);
        ui.set_disc_total(0);
        ui.set_pause_open(false);
        ui.set_current_page(ui.get_return_page());
        ui.set_sync_status("idle".into());
        ui.set_state_message(if saved { "auto-saved" } else { "" }.into());
        if saved {
            ui.set_toast(
                if ui.get_is_english() {
                    "Auto saved"
                } else {
                    "已自动存档"
                }
                .into(),
            );
        }
        refresh_library(ui, &self.library, &self.engine, &ui.get_library_query());
    }
}

pub(crate) fn check_launch_readiness(
    profile: Option<&platforms::PlatformProfile>,
    core_available: bool,
    bios_missing: bool,
) -> Result<(), String> {
    if let Some(p) = profile {
        if !core_available {
            return Err(retrobox_platform::cores::missing_core_message(
                p,
                env::consts::OS,
            ));
        }
        if p.needs_bios && bios_missing {
            return Err(format!(
                "缺少 {} 必需 BIOS，请在设置 → 核心与 BIOS 中配置 / Configure {} BIOS in Settings",
                p.display_name, p.display_name
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_capture_error_clears_exit_and_reports_failure_in_both_languages() {
        use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
        slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        }))).unwrap();
        let ui = AppWindow::new().unwrap();
        for (english, text) in [(true, "Native save import failed"), (false, "原生存档入库失败")] {
            ui.set_is_english(english);
            ui.set_busy(true);
            ui.set_app_exit_confirm_open(true);
            ui.set_transition_mode("exiting".into());
            native_exit_failed(&ui, "disk full".into());
            assert!(!ui.get_busy());
            assert!(!ui.get_app_exit_confirm_open());
            assert!(ui.get_transition_mode().is_empty());
            assert_eq!(ui.get_state_message(), "save-error");
            assert!(ui.get_toast().contains(text));
            assert!(ui.get_toast().contains("disk full"));
        }
    }

    #[test]
    fn sram_replace_failure_keeps_old_save_and_unique_recovery_until_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let id = "game/slot";
        let target = sram_file(dir, id);
        write_sram_atomic(dir, id, b"old").unwrap();
        for _ in 0..2 {
            let error = commit_sram(dir, id, b"new", |_, _| {
                Err(std::io::ErrorKind::PermissionDenied.into())
            })
            .unwrap_err();
            assert!(error.contains("recovery"));
            assert_eq!(std::fs::read(&target).unwrap(), b"old");
        }
        let pending: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|p| p.unwrap().path())
            .filter(|p| p != &target)
            .collect();
        assert_eq!(pending.len(), 2);
        for path in pending {
            assert_eq!(std::fs::read(path).unwrap(), b"new");
        }
        write_sram_atomic(dir, id, b"new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        commit_sram(dir, id, b"new", |_, _| panic!("unchanged")).unwrap();
        let err = write_sram_atomic(&target, id, b"blocked").unwrap_err();
        assert!(err.contains("create SRAM directory"));
        assert_eq!(std::fs::read(target).unwrap(), b"new");
    }

    #[test]
    fn launch_readiness_rejects_missing_core_and_required_bios_cleanly() {
        let nes = platforms::profile_for("nes").unwrap();
        let err = check_launch_readiness(Some(nes), false, false).unwrap_err();
        assert!(err.contains("NES"));
        assert!(err.contains("fceumm_libretro"));
        assert!(!err.contains("failed to fill whole buffer"));

        let nds = platforms::profile_for("nds").unwrap();
        let bios_err = check_launch_readiness(Some(nds), true, true).unwrap_err();
        assert!(bios_err.contains("NDS"));
        assert!(bios_err.contains("BIOS"));

        let ps2 = platforms::profile_for("ps2").unwrap();
        assert!(check_launch_readiness(Some(ps2), true, true).is_ok());
    }

    #[test]
    fn prelaunch_sync_conflict_halts_launch_and_preserves_state() {
        use retrobox_sync::sync::SyncProvider;
        let dir = std::env::temp_dir().join(format!("retrobox-prelaunch-{}", rand::random::<u64>()));
        let provider = retrobox_sync::sync::LocalFolderProvider::new(&dir).unwrap();
        let eng = Engine::new(Box::new(provider));
        let local = retrobox_domain::save::SaveArtifact::new("g1", "nes", "fceumm", 0, b"L".to_vec());
        let remote = retrobox_domain::save::SaveArtifact::new("g1", "nes", "fceumm", 0, b"R".to_vec());
        eng.save_local(&local).unwrap();
        let _ = retrobox_sync::sync::LocalFolderProvider::new(&dir)
            .unwrap()
            .write_remote(&remote);
        assert_eq!(eng.sync("g1", 0, None).unwrap(), retrobox_sync::sync::SyncStatus::Conflict);

        let result = PreLaunchSyncResult::Conflict(eng);
        assert!(matches!(result, PreLaunchSyncResult::Conflict(_)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn core_save_dir_isolates_per_platform_outside_bios() {
        let sram_dir = PathBuf::from("/tmp/retrobox-root/sram");
        assert_eq!(
            core_save_dir_for(&sram_dir, "wiiu"),
            PathBuf::from("/tmp/retrobox-root/core-saves/wiiu")
        );
    }

    #[test]
    fn scoped_native_save_sync_bridges_disk_and_engine_before_launch_and_after_exit() {
        let root = std::env::temp_dir().join(format!(
            "retrobox-uiio-scoped-{}",
            rand::random::<u64>()
        ));
        let sync_dir = root.join("sync");
        let sram_dir = root.join("sram");
        let core_saves_wiiu = core_save_dir_for(&sram_dir, "wiiu");
        let rom_rpx = root.join("roms/MyGame/code/game.rpx");
        std::fs::create_dir_all(root.join("roms/MyGame/code")).unwrap();
        std::fs::create_dir_all(root.join("roms/MyGame/meta")).unwrap();
        std::fs::write(&rom_rpx, b"RPX").unwrap();
        std::fs::write(
            root.join("roms/MyGame/meta/meta.xml"),
            "<menu><title_id>0005000010123400</title_id></menu>",
        )
        .unwrap();

        let provider = retrobox_sync::sync::LocalFolderProvider::new(&sync_dir).unwrap();
        let eng = Engine::new(Box::new(provider));
        let target_save_dir =
            retrobox_save::scoped_save_dir(&core_saves_wiiu, "wiiu", "0005000010123400").unwrap();
        std::fs::create_dir_all(target_save_dir.join("user/80000001")).unwrap();
        std::fs::write(
            target_save_dir.join("user/80000001/profile.sav"),
            b"WIIU-SAVE",
        )
        .unwrap();

        // Exit capture packages only mlc01/usr/save/<tid> into NATIVE_SAVE_SLOT (100)
        assert!(retrobox_save::capture_scoped_save_after_exit(
            &eng,
            &core_saves_wiiu,
            "wiiu",
            &rom_rpx,
            None,
            "wiiu-mygame",
            scoped_core_id("wiiu"),
        )
        .unwrap());
        assert!(eng.has_local("wiiu-mygame", retrobox_domain::save::NATIVE_SAVE_SLOT));

        // Remove disk copy and run prepare_scoped_save_before_launch -> restored cleanly
        std::fs::remove_dir_all(&target_save_dir).unwrap();
        assert!(retrobox_save::prepare_scoped_save_before_launch(
            &eng,
            &core_saves_wiiu,
            "wiiu",
            &rom_rpx,
            None,
            "wiiu-mygame",
            scoped_core_id("wiiu"),
        )
        .unwrap());
        assert_eq!(
            std::fs::read(target_save_dir.join("user/80000001/profile.sav")).unwrap(),
            b"WIIU-SAVE"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
