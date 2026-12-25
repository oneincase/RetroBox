//! 串行处理本地文件任务。独立核心的所有进程通信也在本线程串行执行。
use super::*;
use retrobox_domain::save::{SaveArtifact, NATIVE_SAVE_SLOT};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, OnceLock};

type Completion = Box<dyn FnOnce(&AppWindow, &Rc<RefCell<Runtime>>) + Send>;
type Job = Box<dyn FnOnce() -> Completion + Send>;

#[derive(Clone)]
pub struct UiIo {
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
        let retry_scheduled = Arc::new(AtomicBool::new(false));
        let pending_for_ui = Rc::clone(&pending);
        let retry_for_ui = Arc::clone(&retry_scheduled);
        let weak_for_retry = weak.clone();
        ui.on_complete_io(move || {
            let Some(ui) = weak.upgrade() else { return };
            while let Ok(item) = replies.try_recv() {
                pending_for_ui.borrow_mut().push_back(item);
            }
            loop {
                if runtime.try_borrow().is_err() {
                    if !pending_for_ui.borrow().is_empty() && !retry_for_ui.swap(true, Ordering::AcqRel) {
                        let weak = weak_for_retry.clone();
                        let retry = Arc::clone(&retry_for_ui);
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(2));
                            retry.store(false, Ordering::Release);
                            let _ = weak.upgrade_in_event_loop(|ui| ui.invoke_complete_io());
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

fn write_sram_atomic(dir: &Path, game_id: &str, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let target = sram_file(dir, game_id);
    let tmp = dir.join(format!("{game_id}.srm.tmp.{}", std::process::id()));
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &target);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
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
) -> Result<(), &'static str> {
    retrobox_save::validate_state_compatibility(state, id, platform, Some(&remote.identity))?;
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

    pub fn launch_with_precheck(
        &self,
        ui: &AppWindow,
        rt: &Runtime,
        source: LaunchSource,
        slot: i32,
        precheck: Option<PreLaunchSyncHook>,
        on_conflict: LaunchConflictHandler,
    ) {
        if ui.get_busy() || ui.get_current_page() == "playing" {
            return;
        }
        ui.set_busy(true);
        ui.set_load_error("".into());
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
        let en = ui.get_is_english();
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
                let platform_save_dir = core_save_dir_for(&sram_dir, &entry.platform);
                let scoped_save = retrobox_save::uses_scoped_save_dir(&entry.platform);
                let scoped_hint = if scoped_save {
                    let hint = record_scoped_target(&entry.id, &entry.platform, &entry.path);
                    let _ = retrobox_save::flush_disk_scoped_save_to_engine(
                        &engine.lock().unwrap(),
                        &platform_save_dir,
                        &entry.platform,
                        &entry.path,
                        hint.as_deref(),
                        &entry.id,
                        scoped_core_id(&entry.platform),
                    );
                    hint
                } else {
                    None
                };
                let precheck_slot = if slot >= 0 {
                    Some(slot as u32)
                } else if scoped_save {
                    Some(NATIVE_SAVE_SLOT)
                } else {
                    None
                };
                let precheck_note = match (precheck_slot, precheck) {
                    (Some(sync_slot), Some(hook)) => match hook(&entry.id, sync_slot) {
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
                    },
                    _ => None,
                };
                let state = retrobox_save::probe_launch_slot(
                    &engine.lock().unwrap(),
                    &entry.id,
                    slot,
                )?;
                let profile = platforms::profile_for(&entry.platform);
                let core_available = profile.is_some_and(|p| {
                    retrobox_platform::cores::resolve_core_path(p).is_some_and(|path| path.exists())
                });
                let bios_missing = if entry.platform == "nds" {
                    !bootable
                } else {
                    is_platform_bios_missing(&entry.platform)
                };
                check_launch_readiness(profile, core_available, bios_missing)?;
                let sram_bytes = std::fs::read(sram_file(&sram_dir, &entry.id)).ok();
                let _ = std::fs::create_dir_all(&platform_save_dir);
                if scoped_save {
                    if let Err(err) = retrobox_save::prepare_scoped_save_before_launch(
                        &engine.lock().unwrap(),
                        &platform_save_dir,
                        &entry.platform,
                        &entry.path,
                        scoped_hint.as_deref(),
                        &entry.id,
                        scoped_core_id(&entry.platform),
                    ) {
                        eprintln!(
                            "[scoped-save] pre-launch restore skipped for {}: {err}",
                            entry.id
                        );
                    }
                }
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
                    let core = runtime::core_process::Remote::start_with_dirs(
                        &exe,
                        &entry.path,
                        &bios,
                        Some(&platform_save_dir),
                        &entry.platform,
                        opts,
                    )
                    .map_err(|e| format!("{display} 核心启动失败：{e}"))?;
                    let restored = state
                        .as_ref()
                        .map(|s| restore_remote(&core, &entry.id, &entry.platform, s));
                    if !matches!(restored, Some(Ok(()))) {
                        if let Some(sram) = &sram_bytes {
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
                Ok::<_, String>(LaunchOutcome::Ready(Box::new(ReadyLaunchPayload {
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
                        on_conflict(ui, engine, game_id, source, slot, sync_slot);
                        return;
                    }
                    Ok(LaunchOutcome::Ready(payload)) => payload,
                    Err(error) => {
                        show_load_error(ui, &error);
                        return;
                    }
                };
                let ReadyLaunchPayload {
                    entry,
                    state,
                    remote,
                    psp,
                    local,
                    precheck_note,
                } = *payload;
                let restored = if let Some((core, restored)) = remote {
                    let mut rt = runtime.borrow_mut();
                    rt.audio.flush();
                    rt.platform = entry.platform.clone();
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
                    state.map(|state| restore(&runtime.borrow(), state))
                } else if let Some((prepared, restored)) = local {
                    let mut rt = runtime.borrow_mut();
                    rt.attach_local(prepared);
                    if matches!(restored, Some(Ok(()))) {
                        rt.audio.flush();
                    }
                    restored
                } else {
                    None
                };
                ui.set_game_frame(slint::Image::default());
                ui.set_psv_rear_touch(false);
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
                    platforms::profile_for(&entry.platform).is_some_and(|p| p.touch),
                );
                ui.set_current_can_save_state(runtime.borrow().supports_save_state());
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
            },
        );
    }

    pub fn load(&self, ui: &AppWindow, runtime: &Runtime, auto: bool) {
        if ui.get_busy() {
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
                    restore_remote(&core, &id, &platform, &state)?;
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
                    cb(ui, runtime, saved);
                    return;
                }
                if !saved {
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
        let (remote, active_id, platform) = {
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
            )
        };
        if let Some(core) = remote {
            let sram_dir = self.sram_dir.clone();
            let io = self.io.clone();
            let engine = self.engine.clone();
            let library = self.library.clone();
            let scoped_save = retrobox_save::uses_scoped_save_dir(&platform);
            // 立即恢复 UI 控制权并返回页面：绝不在 UI 或 UiIo 上同步等待子进程回收。
            // 若核心不带 Libretro SRAM（如 FreeJ2ME / Ruffle / PPSSPP / Citra 等）或已失联，
            // 同步发起即时销毁，避免 java 等子进程等待 SRAM 查询队列继续出声。
            self.finish_leave(ui, runtime, saved);
            if scoped_save {
                io.run_core(
                    move || {
                        core.shutdown_and_wait();
                        if let Some(id) = active_id {
                            if let Some((rom_path, hint)) =
                                resolve_active_scoped_target(&library, &id, &platform)
                            {
                                let platform_save_dir = core_save_dir_for(&sram_dir, &platform);
                                if matches!(
                                    retrobox_save::capture_scoped_save_after_exit(
                                        &engine.lock().unwrap(),
                                        &platform_save_dir,
                                        &platform,
                                        &rom_path,
                                        hint.as_deref(),
                                        &id,
                                        scoped_core_id(&platform),
                                    ),
                                    Ok(true)
                                ) {
                                    return Some(id);
                                }
                            }
                        }
                        None
                    },
                    move |ui, _, updated_id| {
                        if let Some(gid) = updated_id {
                            update_game(ui, &gid, |item| {
                                item.save_count = item.save_count.max(1);
                            });
                        }
                    },
                );
            } else if !core.supports_sram || core.is_core_lost() {
                core.shutdown_async();
            } else {
                io.run_core(
                    move || {
                        if let Some(id) = active_id {
                            if let Some(bytes) = core.sram_snapshot() {
                                write_sram_atomic(&sram_dir, &id, &bytes);
                            }
                        }
                        core.shutdown_async();
                    },
                    |_, _, ()| {},
                );
            }
        } else {
            self.finish_leave(ui, runtime, saved);
        }
    }

    /// 退出整个 App 前的安全核心卸载（保存电池 SRAM、捕获 PSV/Wii U 作用域原生存档、同步回收子进程树并停止模拟线程）。
    pub fn shutdown_active_game(
        &self,
        ui: &AppWindow,
        runtime: &Rc<RefCell<Runtime>>,
        done: impl FnOnce(&AppWindow) + Send + 'static,
    ) {
        let (remote, id, platform, local_sram) = {
            let mut rt_b = runtime.borrow_mut();
            rt_b.input.stop_active_rumble();
            rt_b.audio.flush();
            if let Some(core) = rt_b.remote.as_ref() {
                core.set_paused(true);
            }
            let remote = rt_b.remote.take();
            let id = rt_b.active_game_id.clone();
            let platform = rt_b.platform.clone();
            let local_sram = if remote.is_none() {
                rt_b.sram_snapshot()
            } else {
                None
            };
            (remote, id, platform, local_sram)
        };
        let sram_dir = self.sram_dir.clone();
        if let Some(core) = remote {
            let engine = self.engine.clone();
            let library = self.library.clone();
            ui.set_busy(true);
            self.io.run_core(
                move || {
                    if core.supports_sram && !core.is_core_lost() {
                        if let Some(id) = id.as_ref() {
                            if let Some(bytes) = core.sram_snapshot() {
                                write_sram_atomic(&sram_dir, id, &bytes);
                            }
                        }
                    }
                    core.shutdown_and_wait();
                    if retrobox_save::uses_scoped_save_dir(&platform) {
                        if let Some(id) = id.as_ref() {
                            if let Some((rom_path, hint)) =
                                resolve_active_scoped_target(&library, id, &platform)
                            {
                                let platform_save_dir = core_save_dir_for(&sram_dir, &platform);
                                let _ = retrobox_save::capture_scoped_save_after_exit(
                                    &engine.lock().unwrap(),
                                    &platform_save_dir,
                                    &platform,
                                    &rom_path,
                                    hint.as_deref(),
                                    id,
                                    scoped_core_id(&platform),
                                );
                            }
                        }
                    }
                },
                move |ui, runtime, ()| {
                    ui.set_busy(false);
                    runtime.borrow_mut().unload_game();
                    runtime.borrow_mut().input.clear_desktop();
                    runtime.borrow().audio.flush();
                    done(ui);
                },
            );
        } else {
            if let Some((id, bytes)) = id.zip(local_sram) {
                self.io.run(
                    move || write_sram_atomic(&sram_dir, &id, &bytes),
                    move |ui, runtime, ()| {
                        runtime.borrow_mut().unload_game();
                        runtime.borrow_mut().input.clear_desktop();
                        runtime.borrow().audio.flush();
                        done(ui);
                    },
                );
                return;
            }
            runtime.borrow_mut().unload_game();
            runtime.borrow_mut().input.clear_desktop();
            runtime.borrow().audio.flush();
            done(ui);
        }
    }

    fn finish_leave(&self, ui: &AppWindow, runtime: &Rc<RefCell<Runtime>>, saved: bool) {
        let sram_pair = {
            let rt_b = runtime.borrow();
            rt_b.active_game_id.clone().zip(rt_b.sram_snapshot())
        };
        let sram_dir = self.sram_dir.clone();
        if let Some((id, bytes)) = sram_pair {
            self.io.run(move || write_sram_atomic(&sram_dir, &id, &bytes), |_, _, _| {});
        }
        runtime.borrow_mut().unload_game();
        runtime.borrow_mut().input.clear_desktop();
        runtime.borrow().audio.flush();
        ui.set_game_frame(slint::Image::default());
        ui.set_psv_rear_touch(false);
        ui.set_screen_view_mode("".into());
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
