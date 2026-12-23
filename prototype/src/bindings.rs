//! Slint UI 回调装配、环境引导、同步/配对动作与 16ms 主循环。

use super::*;
use retrobox_sync::sync::{
    ConflictChoice, LocalFolderProvider, SyncProvider, SyncStatus, WebDavProvider,
};
use std::sync::atomic::{AtomicBool, Ordering};

/// 进程累计 CPU 时间（秒）——性能监控浮层用 `getrusage(RUSAGE_SELF)`。
fn process_cpu_seconds() -> f64 {
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            usage.ru_utime.tv_sec as f64
                + usage.ru_utime.tv_usec as f64 / 1e6
                + usage.ru_stime.tv_sec as f64
                + usage.ru_stime.tv_usec as f64 / 1e6
        } else {
            0.0
        }
    }
}

fn apply_bios_report(ui: &AppWindow, report: &BiosReport) {
    ui.set_bios_status(report.summary().into());
    ui.set_bios_path(report.directory.to_string_lossy().into_owned().into());
    let (ok, total) = report.required_counts();
    ui.set_bios_complete(report.is_complete());
    ui.set_bios_bootable(report.is_platform_ready("nds"));
    ui.set_bios_ok_count(ok as i32);
    ui.set_bios_total(total as i32);
    let files: Vec<BiosFileInfo> = report
        .files
        .iter()
        .map(|file| {
            let (detail, ok) = match &file.status {
                bios::BiosFileStatus::Valid { sha256, bytes } => {
                    if sha256.is_empty() {
                        (format!("{bytes} items · folder"), true)
                    } else {
                        (
                            format!(
                                "{} bytes · sha256 {}",
                                bytes,
                                &sha256[..16.min(sha256.len())]
                            ),
                            true,
                        )
                    }
                }
                bios::BiosFileStatus::Missing => ("missing".to_owned(), false),
                bios::BiosFileStatus::InvalidSize { actual, expected } => {
                    (format!("{actual} bytes · expected {expected:?}"), false)
                }
            };
            BiosFileInfo {
                name: file.name.into(),
                detail: detail.into(),
                ok,
                platform: file.display_name.into(),
                required: file.required,
            }
        })
        .collect();
    ui.set_bios_files(ModelRc::new(VecModel::from(files)));
}

/// 按平台档案遍历 `RETROBOX_<PLATFORM>_ROM`，返回 `(boot_catalog_update, isolated_boot)`。
fn boot_from_env(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    bios_report: &BiosReport,
) -> (Option<(String, String)>, Option<PathBuf>) {
    let mut boot_rom_path: Option<String> = None;
    let mut isolated_boot = None;
    for profile in PROFILES {
        let Ok(rom_path) = env::var(profile.rom_env_var) else {
            continue;
        };
        if profile.needs_bios && !bios_report.is_platform_ready(profile.id) {
            ui.set_library_status(
                format!("{} BIOS/固件缺失，请先到设置页配置", profile.display_name).into(),
            );
            continue;
        }
        if (cfg!(unix) && matches!(profile.id, "nds" | "dreamcast")) || profile.id == "psp" {
            isolated_boot = Some(PathBuf::from(rom_path));
            break;
        }
        let hash = GameLibrary::hash_file(&rom_path)
            .unwrap_or_else(|error| panic!("cannot hash {}: {error}", profile.rom_env_var));
        let result = runtime.borrow_mut().load_rom(
            &rom_path,
            profile.id,
            format!("{}-{:.16}", profile.id, hash),
        );
        match result {
            Ok(()) => {
                boot_rom_path = Some(rom_path);
                ui.set_current_game_title(display_game_title(boot_rom_path.as_ref().unwrap()).into());
                ui.set_current_game_platform(profile.display_name.into());
                ui.set_state_message("".into());
                ui.set_sync_status("idle".into());
                ui.set_current_page("playing".into());
                runtime.borrow_mut().start_sim();
                break;
            }
            Err(error) => {
                ui.set_library_status(format!("Load failed: {error}").into());
            }
        }
    }
    let boot_catalog_update = runtime
        .borrow()
        .active_game_id
        .clone()
        .zip(boot_rom_path);
    (boot_catalog_update, isolated_boot)
}

fn bind_navigation_and_settings(
    ui: &AppWindow,
    library: &Arc<Mutex<GameLibrary>>,
    engine: &Arc<Mutex<Engine>>,
    io: &ui_io::UiIo,
    bios_config: PathBuf,
    perf_config: PathBuf,
) {
    ui.on_navigate({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(library);
        let engine = Arc::clone(engine);
        move |page| {
            if let Some(ui) = ui_handle.upgrade() {
                if page == "settings" && ui.get_current_page() != "settings" {
                    ui.set_before_settings(ui.get_current_page());
                }
                let favorites = page == "favorites";
                let refresh = matches!(page.as_str(), "favorites" | "library")
                    && favorites != ui.get_library_favorites_only();
                if refresh {
                    ui.set_library_favorites_only(favorites);
                    let previous = ui.get_grid_index();
                    let y = ui.get_grid_content_y();
                    let id = ui
                        .get_library_games()
                        .row_data(previous.max(0) as usize)
                        .map(|g| g.game_id)
                        .unwrap_or_else(|| ui.get_anchor_id());
                    ui.set_grid_index(ui.get_other_grid_index());
                    ui.set_grid_content_y(ui.get_other_grid_y());
                    ui.set_anchor_id(ui.get_other_anchor_id());
                    ui.set_other_anchor_id(id);
                    ui.set_other_grid_index(previous);
                    ui.set_other_grid_y(y);
                    GRID_INDEX.with_borrow_mut(|map| map.clear());
                    ui.set_library_games(ModelRc::default());
                    rebuild_grid(&ui);
                }
                let nav_started = std::time::Instant::now();
                ui.set_current_page(page.clone());
                ui.set_pause_open(false);
                if refresh {
                    refresh_library(&ui, &library, &engine, &ui.get_library_query());
                }
                eprintln!(
                    "[nav-timing] navigate to {page} handler cost {:?}",
                    nav_started.elapsed()
                );
            }
        }
    });

    ui.on_toggle_language({
        let ui_handle = ui.as_weak();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_is_english(!ui.get_is_english());
            }
        }
    });

    ui.on_toggle_perf({
        let ui_handle = ui.as_weak();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let on = !ui.get_perf_enabled();
                ui.set_perf_enabled(on);
                let _ = std::fs::write(&perf_config, if on { "1" } else { "0" });
                if !on {
                    ui.set_perf_text("".into());
                }
            }
        }
    });

    ui.on_choose_bios({
        let io = io.clone();
        move || {
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            let config = bios_config.clone();
            io.run(
                move || {
                    let report = BiosReport::search(&path);
                    std::fs::write(&config, report.directory.to_string_lossy().as_bytes()).ok()?;
                    Some(report)
                },
                |ui, _, result| match result {
                    Some(report) if set_system_directory(&report.directory).is_ok() => {
                        apply_bios_report(ui, &report)
                    }
                    _ => show_load_error(ui, "BIOS 目录配置失败 / BIOS configuration failed"),
                },
            );
        }
    });
}

fn bind_library_actions(
    ui: &AppWindow,
    session: &ui_io::Session,
    metadata_queue: &MetadataQueue,
) {
    ui.on_scan_library({
        let weak = ui.as_weak();
        let session = session.clone();
        let metadata = metadata_queue.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_scan_active() {
                return;
            }
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            ui.set_scan_active(true);
            ui.set_scan_done(0);
            ui.set_scan_total(0);
            ui.set_library_status(
                if ui.get_is_english() {
                    "Scanning…"
                } else {
                    "正在扫描…"
                }
                .into(),
            );
            let (weak, session, metadata) = (weak.clone(), session.clone(), metadata.clone());
            std::thread::spawn(move || {
                let result = (|| -> std::io::Result<_> {
                    let files = GameLibrary::try_collect_rom_paths(&path)?;
                    let total = files.len();
                    let (mut added, mut skipped) = (0, 0);
                    for (index, file) in files.iter().enumerate() {
                        if let Some(entry) = GameLibrary::build_entry(file) {
                            if session.library.lock().unwrap().upsert_entry(entry) {
                                added += 1;
                            }
                        } else {
                            skipped += 1;
                        }
                        let done = index + 1;
                        if done % 20 == 0 || done == total {
                            let _ = weak.upgrade_in_event_loop(move |ui| {
                                ui.set_scan_done(done as i32);
                                ui.set_scan_total(total as i32);
                            });
                        }
                    }
                    session.library.lock().unwrap().save()?;
                    if metadata.enabled() {
                        let entries = session.library.lock().unwrap().entries().to_vec();
                        for entry in entries {
                            metadata.enqueue(entry);
                        }
                    }
                    Ok((added, skipped))
                })();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_scan_active(false);
                    let message = match result {
                        Ok((added, skipped)) => {
                            refresh_library(
                                &ui,
                                &session.library,
                                &session.engine,
                                &ui.get_library_query(),
                            );
                            if ui.get_is_english() {
                                format!("Added {added} games · Skipped {skipped}")
                            } else {
                                format!("扫描完成 · 新增 {added} 款 · 跳过 {skipped} 款")
                            }
                        }
                        Err(err) => {
                            let text = if ui.get_is_english() {
                                format!("Scan failed · Retry: {err}")
                            } else {
                                format!("扫描失败，请重试 · {err}")
                            };
                            show_load_error(&ui, &text);
                            text
                        }
                    };
                    ui.set_library_status(message.clone().into());
                    ui.set_toast(message.into());
                });
            });
        }
    });

    ui.on_search_library({
        let weak = ui.as_weak();
        let session = session.clone();
        let debounce = slint::Timer::default();
        move |query| {
            if let Some(ui) = weak.upgrade() {
                ui.set_library_loading(true);
                ui.set_library_query(query);
                ui.invoke_reset_grid();
                let (weak, session) = (weak.clone(), session.clone());
                debounce.start(
                    slint::TimerMode::SingleShot,
                    Duration::from_millis(160),
                    move || {
                        if let Some(ui) = weak.upgrade() {
                            refresh_library(
                                &ui,
                                &session.library,
                                &session.engine,
                                &ui.get_library_query(),
                            );
                        }
                    },
                );
            }
        }
    });

    bind_grid(ui);
    ui.on_sort_library({
        let weak = ui.as_weak();
        let session = session.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_recent_sort(!ui.get_recent_sort());
                ui.invoke_reset_grid();
                refresh_library(
                    &ui,
                    &session.library,
                    &session.engine,
                    &ui.get_library_query(),
                );
            }
        }
    });

    ui.on_set_library_platform({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&session.library);
        let engine = Arc::clone(&session.engine);
        move |platform| {
            if let Some(ui) = ui_handle.upgrade() {
                ui.invoke_reset_grid();
                ui.set_chip_index(
                    ui.get_platform_chips()
                        .iter()
                        .position(|chip| chip.id == platform)
                        .map_or(0, |i| i as i32 + 1),
                );
                ui.set_library_platform(platform.clone());
                refresh_library(&ui, &library, &engine, &ui.get_library_query());
            }
        }
    });

    ui.on_toggle_library_favorite({
        let session = session.clone();
        move |id| {
            let (catalog, session) = (session.library.clone(), session.clone());
            let id = id.to_string();
            session.io.clone().run(
                {
                    let id = id.clone();
                    move || catalog.lock().unwrap().toggle_favorite(&id)
                },
                move |ui, _, result| match result {
                    Ok(favorite) => {
                        update_game(ui, &id, |game| game.favorite = favorite);
                        ui.set_toast(
                            match (ui.get_is_english(), favorite) {
                                (true, true) => "Added to favorites",
                                (true, false) => "Removed from favorites",
                                (false, true) => "已加入收藏",
                                (false, false) => "已取消收藏",
                            }
                            .into(),
                        );
                        if ui.get_library_favorites_only()
                            || REFRESH_IN_FLIGHT.load(Ordering::SeqCst)
                        {
                            refresh_library(
                                ui,
                                &session.library,
                                &session.engine,
                                &ui.get_library_query(),
                            );
                        }
                    }
                    Err(_) => show_load_error(ui, "收藏保存失败 / Favorite write failed"),
                },
            );
        }
    });
}

fn bind_gameplay_actions(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    io: &ui_io::UiIo,
    session: &ui_io::Session,
) {
    ui.on_stylus({
        let runtime = Rc::clone(runtime);
        move |x, y, down| runtime.borrow_mut().input.touch(x, y, down)
    });
    ui.on_clear_controls({
        let runtime = Rc::clone(runtime);
        move || runtime.borrow_mut().input.clear_desktop()
    });
    ui.on_keyboard_input({
        let runtime = Rc::clone(runtime);
        move |key, pressed| {
            runtime.borrow_mut().set_keyboard_key(key.as_str(), pressed);
        }
    });

    ui.on_start_game({
        let runtime = runtime.clone();
        let weak = ui.as_weak();
        let session = session.clone();
        move |id, slot| {
            if let Some(ui) = weak.upgrade() {
                session.launch(
                    &ui,
                    &runtime.borrow(),
                    ui_io::LaunchSource::Library(id.to_string()),
                    slot,
                );
            }
        }
    });
    ui.on_choose_rom({
        let runtime = runtime.clone();
        let weak = ui.as_weak();
        let session = session.clone();
        move || {
            if let (Some(ui), Some(path)) = (weak.upgrade(), choose_rom()) {
                session.launch(&ui, &runtime.borrow(), ui_io::LaunchSource::File(path), -1);
            }
        }
    });

    ui.on_toggle_pause({
        let runtime = runtime.clone();
        let ui_handle = ui.as_weak();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let opening = !ui.get_pause_open();
                if opening {
                    let rt = runtime.borrow();
                    rt.audio.flush();
                    eprintln!(
                        "Paused {:?}, non-silent CPAL output frames: {}",
                        rt.active_game_id,
                        rt.audio.audible_frames()
                    );
                    drop(rt);
                    runtime.borrow_mut().stop_sim();
                } else {
                    runtime.borrow_mut().start_sim();
                }
                if ui.get_state_message() != "core-lost" {
                    ui.set_state_message("".into());
                }
                ui.set_pause_open(opening);
            }
        }
    });

    ui.on_save_state({
        let (weak, runtime, session) = (ui.as_weak(), runtime.clone(), session.clone());
        move || {
            if let Some(ui) = weak.upgrade() {
                session.save(&ui, &runtime.borrow(), false);
            }
        }
    });
    ui.on_load_state({
        let (weak, runtime, session) = (ui.as_weak(), runtime.clone(), session.clone());
        move |auto| {
            if let Some(ui) = weak.upgrade() {
                session.load(&ui, &runtime.borrow(), auto);
            }
        }
    });
    ui.on_restart_game({
        let io = io.clone();
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                if ui.get_busy() {
                    return;
                }
                if let Some(remote) = runtime.borrow().remote.clone() {
                    ui.set_busy(true);
                    io.run(move || remote.restore(None), |ui, rt, result| {
                        ui.set_busy(false);
                        if result.is_ok() {
                            rt.borrow().audio.flush();
                            rt.borrow_mut().input.clear_desktop();
                            ui.set_pause_open(false);
                            ui.set_state_message("".into());
                        } else {
                            ui.set_state_message("incompatible".into());
                        }
                    });
                    return;
                }
                if let Err(error) = runtime.borrow_mut().restart() {
                    ui.set_state_message(error.into());
                    return;
                }
                ui.set_pause_open(false);
                ui.set_state_message("".into());
            }
        }
    });
    ui.on_exit_game({
        let (weak, runtime, session) = (ui.as_weak(), runtime.clone(), session.clone());
        move |skip_save| {
            if let Some(ui) = weak.upgrade() {
                let supported = runtime.borrow().supports_save_state();
                if skip_save || !supported {
                    session.leave(&ui, &runtime, false);
                } else {
                    session.save(&ui, &runtime.borrow(), true);
                }
            }
        }
    });
}

fn bind_sync_and_pairing(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    store: &credentials::NativeCredentialStore,
    root: &Path,
) {
    let sync_slot = {
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        let store = store.clone();
        let root = root.to_path_buf();
        let pending = Arc::new(Mutex::new(None::<Engine>));
        move |decision: Option<ConflictChoice>| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_sync_status() == "syncing" {
                return;
            }
            let Some(id) = runtime.borrow().active_game_id.clone() else {
                ui.set_sync_status("no-game".into());
                return;
            };
            let slot = ui.get_slot() as u32;
            ui.set_sync_status(status_name(SyncStatus::Syncing));
            let (weak, store, root, pending) =
                (weak.clone(), store.clone(), root.clone(), pending.clone());
            std::thread::spawn(move || {
                let result = (|| {
                    let mut pending = pending.lock().unwrap();
                    let engine = if decision.is_some() {
                        pending.take().ok_or("changed")?
                    } else {
                        *pending = None;
                        let provider: Box<dyn SyncProvider + Send + Sync> =
                            if let Ok(url) = env::var("RETROBOX_WEBDAV_URL") {
                                let password = match env::var("RETROBOX_SYNC_PASSWORD") {
                                    Ok(v) => v,
                                    Err(_) => store
                                        .get(pairing::KEY)
                                        .map_err(|_| "storage")?
                                        .ok_or("key")?,
                                };
                                Box::new(
                                    WebDavProvider::new(
                                        root,
                                        url,
                                        env::var("RETROBOX_WEBDAV_USER").unwrap_or_default(),
                                        env::var("RETROBOX_WEBDAV_PASSWORD").unwrap_or_default(),
                                        password,
                                    )
                                    .map_err(|_| "config")?,
                                )
                            } else {
                                Box::new(LocalFolderProvider::new(root).map_err(|_| "failed")?)
                            };
                        Engine::new(provider)
                    };
                    let status = engine.sync(&id, slot, decision).map_err(|err| match err {
                        sync::SyncError::Unauthorized => "auth",
                        sync::SyncError::Crypto(_) => "decrypt",
                        sync::SyncError::Network(_) => "network",
                        sync::SyncError::Changed => "changed",
                        sync::SyncError::Io(_) => "failed",
                    })?;
                    if status == SyncStatus::Conflict {
                        *pending = Some(engine);
                    }
                    Ok::<_, &'static str>(status.as_str())
                })()
                .unwrap_or_else(|err| err);
                let _ = weak.upgrade_in_event_loop(move |ui| ui.set_sync_status(result.into()));
            });
        }
    };
    let sync_now = sync_slot.clone();
    ui.on_sync_now(move || sync_now(None));
    ui.on_resolve_conflict(move |choice| {
        sync_slot(Some(if choice == "local" {
            ConflictChoice::KeepLocal
        } else {
            ConflictChoice::UseRemote
        }))
    });

    let cancel = Rc::new(RefCell::new(None::<Arc<AtomicBool>>));
    ui.on_cancel_pairing({
        let cancel = cancel.clone();
        move || {
            if let Some(flag) = cancel.borrow().as_ref() {
                flag.store(true, Ordering::Release);
            }
        }
    });
    let start_pairing = {
        let weak = ui.as_weak();
        let store = store.clone();
        move |peer: Option<(String, String)>| {
            let Some(ui) = weak.upgrade() else { return };
            if matches!(ui.get_pairing_status().as_str(), "waiting" | "joining") {
                return;
            }
            if env::var_os("RETROBOX_SYNC_PASSWORD").is_some() {
                ui.set_pairing_status("override".into());
                return;
            }
            if !cfg!(target_os = "macos") {
                ui.set_pairing_status("storage".into());
                return;
            }
            let invite = if peer.is_none() {
                let Ok(invite) = pairing::Invitation::new() else {
                    ui.set_pairing_status("network".into());
                    return;
                };
                *cancel.borrow_mut() = Some(invite.cancelled.clone());
                ui.set_local_address(invite.address.to_string().into());
                ui.set_pairing_code(invite.code.to_string().into());
                ui.set_pairing_status("waiting".into());
                Some(invite)
            } else {
                ui.set_pairing_status("joining".into());
                None
            };
            let (weak, store) = (weak.clone(), store.clone());
            std::thread::spawn(move || {
                let result = match (invite, peer) {
                    (Some(invite), _) => invite.serve(&store),
                    (_, Some((address, code))) => pairing::join(&address, &code, &store),
                    _ => Err("invalid"),
                };
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_local_address("".into());
                    ui.set_pairing_code("".into());
                    ui.set_pairing_status(result.err().unwrap_or("paired").into());
                });
            });
        }
    };
    let create = start_pairing.clone();
    ui.on_create_pairing(move || create(None));
    ui.on_accept_pairing(move |address, code| {
        start_pairing(Some((address.to_string(), code.to_string())))
    });
}

fn start_main_loop(
    ui: &AppWindow,
    runtime: Rc<RefCell<Runtime>>,
    library: Arc<Mutex<GameLibrary>>,
    metadata_queue: MetadataQueue,
    session: ui_io::Session,
    io: ui_io::UiIo,
    display: Rc<RefCell<graphics::Display>>,
) -> slint::Timer {
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(16), {
        let ui_handle = ui.as_weak();
        let mut frame: u64 = 0;
        let mut notice = (SharedString::default(), SharedString::default());
        let mut shown = std::time::Instant::now();
        let mut perf_at = std::time::Instant::now();
        let mut perf_frames: Option<u64> = None;
        let mut perf_cpu = process_cpu_seconds();
        let mut perf_delivered = 0u64;
        let mut perf_shown = String::new();
        let metadata_active = Arc::new(AtomicBool::new(false));
        move || {
            if runtime.try_borrow().is_err() {
                return;
            }
            frame += 1;
            let ui = ui_handle.upgrade().unwrap();
            let current = (ui.get_load_error(), ui.get_toast());
            if current != notice {
                notice = current;
                shown = std::time::Instant::now();
            }
            if shown.elapsed() > Duration::from_secs(4)
                && (!notice.0.is_empty() || !notice.1.is_empty())
            {
                ui.set_load_error("".into());
                ui.set_toast("".into());
            }
            if ui.get_current_page() != "playing" || ui.get_pause_open() {
                let actions: Vec<&'static str> = runtime.borrow_mut().input.ui_gamepad_actions();
                for action in actions {
                    ui.invoke_ui_action(action.into());
                }
            }
            if std::env::var("RETROBOX_UI_AUTO_CYCLE").as_deref() == Ok("1") && frame % 300 == 0 {
                let next = match ui.get_current_page().as_str() {
                    "home" => "library",
                    "library" => "favorites",
                    "favorites" => "settings",
                    _ => "home",
                };
                eprintln!("[nav-timing] auto-cycle -> {next}");
                ui.invoke_navigate(next.into());
            }
            if frame % 64 == 0 {
                ui.set_clock_text(now_hhmm().into());
                ui.set_now_unix(now_unix());
                ui.set_gamepad_connected(runtime.borrow().input.has_gamepad());
            }
            if frame % 12 == 0
                && !metadata_active.load(Ordering::SeqCst)
                && !REFRESH_IN_FLIGHT.load(Ordering::SeqCst)
            {
                let results = metadata_queue.drain_batch(12);
                if !results.is_empty() {
                    let (library, active) = (library.clone(), metadata_active.clone());
                    active.store(true, Ordering::SeqCst);
                    io.run(
                        move || {
                            let mut changes = Vec::new();
                            for result in results {
                                if let MetadataResult::Applied {
                                    game_id,
                                    title,
                                    platform,
                                    cover_path,
                                } = result
                                {
                                    if library.lock().unwrap().apply_metadata(
                                        &game_id,
                                        title.clone(),
                                        platform.clone(),
                                        cover_path.clone(),
                                    ) {
                                        let pixels = decode_cover_buffer(cover_path.as_deref());
                                        let background = pixels.as_ref().map(backdrop);
                                        changes
                                            .push((game_id, title, platform, pixels, background));
                                    }
                                }
                            }
                            let saved =
                                changes.is_empty() || library.lock().unwrap().save().is_ok();
                            (changes, saved)
                        },
                        move |ui, _, (changes, saved)| {
                            active.store(false, Ordering::SeqCst);
                            if !saved {
                                show_load_error(ui, "封面索引保存失败 / Index write failed");
                            }
                            if !changes.is_empty() && REFRESH_IN_FLIGHT.load(Ordering::SeqCst) {
                                REFRESH_PENDING.store(true, Ordering::SeqCst);
                            }
                            for (id, title, platform, pixels, background) in changes {
                                let background = background.map(slint::Image::from_rgba8);
                                if ui.get_fallback_background().size().width == 0 {
                                    if let Some(image) = &background {
                                        ui.set_fallback_background(image.clone());
                                    }
                                }
                                let image = pixels.map(slint::Image::from_rgba8);
                                update_game(ui, &id, |item| {
                                    if let Some(title) = &title {
                                        item.title = title.clone().into();
                                    }
                                    if let Some(platform) = &platform {
                                        item.platform = platforms::display_for(platform).into();
                                    }
                                    if let Some(image) = &image {
                                        item.cover = image.clone();
                                    }
                                    if let Some(background) = &background {
                                        item.backdrop = background.clone();
                                    }
                                });
                            }
                        },
                    );
                }
            }
            if ui.get_current_page() == "playing" && !ui.get_pause_open() && !ui.get_busy() {
                runtime.borrow_mut().ensure_sim();
                let image = if runtime.borrow().remote.is_some() {
                    session.remote_frame(&mut runtime.borrow_mut());
                    None
                } else {
                    runtime.borrow_mut().tick_raw().ok().flatten()
                };
                let pause = runtime.borrow_mut().input.take_pause_request();
                if pause {
                    ui.invoke_toggle_pause();
                }
                if image.is_some() && runtime.borrow().sim.is_none() {
                    perf_delivered += 1;
                }
                if let Some(image) = image {
                    runtime.borrow_mut().pending_picture = Some(image);
                }
            }
            if runtime.borrow().remote.is_some() && runtime.borrow().pending_picture.is_some() {
                perf_delivered += 1;
            }
            display.borrow_mut().update(&ui, &mut runtime.borrow_mut());
            if runtime.borrow().core_lost()
                && ui.get_current_page() == "playing"
                && !ui.get_pause_open()
                && !ui.get_busy()
            {
                ui.set_state_message("core-lost".into());
                ui.invoke_toggle_pause();
            }
            if ui.get_perf_enabled()
                && ui.get_current_page() == "playing"
                && !ui.get_pause_open()
                && !ui.get_busy()
            {
                let now = std::time::Instant::now();
                let elapsed = now.duration_since(perf_at).as_secs_f64();
                if elapsed >= 0.5 {
                    let (frames, core_fps) = {
                        let rt = runtime.borrow();
                        let frames = match &rt.sim {
                            Some(sim) => sim.tick_count(),
                            None => perf_delivered,
                        };
                        (frames, rt.core_fps())
                    };
                    let cpu_now = process_cpu_seconds();
                    if let Some(prev) = perf_frames {
                        let fps = frames.saturating_sub(prev) as f64 / elapsed;
                        let cpu = ((cpu_now - perf_cpu) / elapsed * 100.0).max(0.0);
                        let mut text = if fps > 0.0 {
                            format!("{fps:.1} FPS · {:.1} ms", 1000.0 / fps)
                        } else {
                            "0 FPS · -- ms".to_owned()
                        };
                        if let Some(nominal) = core_fps {
                            text.push_str(&format!(" · {:.0}%", fps / nominal * 100.0));
                        }
                        text.push_str(&format!(" · CPU {cpu:.0}%"));
                        if text != perf_shown {
                            perf_shown = text.clone();
                            ui.set_perf_text(text.into());
                        }
                    }
                    perf_frames = Some(frames);
                    perf_at = now;
                    perf_cpu = cpu_now;
                }
            } else {
                perf_at = std::time::Instant::now();
                perf_frames = None;
                perf_cpu = process_cpu_seconds();
            }
        }
    });
    timer
}

pub(crate) fn run(
    ui: AppWindow,
    ctx: retrobox_app::AppContext,
) -> Result<(), slint::PlatformError> {
    let retrobox_app::AppContext {
        root,
        bios_dir: _,
        bios_config,
        bios_report,
        store,
        engine,
        library,
        metadata_queue,
        runtime,
    } = ctx;
    ui.set_webdav(env::var_os("RETROBOX_WEBDAV_URL").is_some());
    let (boot_catalog_update, isolated_boot) = boot_from_env(&ui, &runtime, &bios_report);

    let chips: Vec<PlatformChip> = platforms::PROFILES
        .iter()
        .map(|profile| PlatformChip {
            id: profile.id.into(),
            label: profile.display_name.into(),
        })
        .collect();
    ui.set_platform_chips(ModelRc::new(VecModel::from(chips)));
    ui.set_pairing_status(if store.get(pairing::KEY).ok().flatten().is_some() {
        "paired".into()
    } else {
        "unpaired".into()
    });
    apply_bios_report(&ui, &bios_report);
    ui.set_cover_mode(if env::var("RETROBOX_METADATA_URL").is_ok() {
        "custom".into()
    } else if env::var("RETROBOX_METADATA_AUTO").as_deref() == Ok("off") {
        "off".into()
    } else {
        "auto".into()
    });
    refresh_library(&ui, &library, &engine, "");
    if !runtime.borrow().has_game() {
        if let Some(entry) = library
            .lock()
            .unwrap()
            .filter("", None, false, true)
            .into_iter()
            .next()
        {
            ui.set_current_game_title(entry.title.into());
            ui.set_current_game_platform(platforms::display_for(&entry.platform).into());
        }
    }

    let io = ui_io::UiIo::new(&ui, runtime.clone());
    let display = graphics::bind(&ui, &io, runtime.clone(), root.join("display-v1.json"));
    let perf_config = root.join("performance-monitor.txt");
    ui.set_perf_enabled(
        std::fs::read_to_string(&perf_config)
            .map(|v| v.trim() == "1")
            .unwrap_or(false),
    );
    let session = ui_io::Session {
        io: io.clone(),
        library: library.clone(),
        engine: engine.clone(),
    };
    if let Some((id, path)) = boot_catalog_update {
        let library = library.clone();
        io.run(
            move || {
                let mut catalog = library.lock().unwrap();
                let _ = catalog.scan_and_upsert(&path);
                let _ = catalog.mark_played(&id);
            },
            |_, _, _| {},
        );
    }
    if let Some(path) = isolated_boot {
        session.launch(&ui, &runtime.borrow(), ui_io::LaunchSource::File(path), -1);
    }

    bind_navigation_and_settings(&ui, &library, &engine, &io, bios_config, perf_config);
    bind_library_actions(&ui, &session, &metadata_queue);
    bind_gameplay_actions(&ui, &runtime, &io, &session);
    bind_sync_and_pairing(&ui, &runtime, &store, &root);
    let _timer = start_main_loop(
        &ui,
        runtime,
        library,
        metadata_queue,
        session,
        io,
        display,
    );

    ui.run()
}
