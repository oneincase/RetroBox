//! Slint UI 回调装配、环境引导与动态主循环编排。

mod gameplay;
mod library;
mod navigation;
mod sync;
mod updater;
mod window;

use super::*;
use crate::prefs::{
    build_sync_provider, normalize_perf_position, resolve_webdav_params, AppPrefs,
    SECRET_METADATA_TOKEN, SECRET_SYNC_PASSPHRASE, SECRET_WEBDAV_PASSWORD,
};
use retrobox_emulator::keymap::{
    all_scope_ids, core_profile, scope_actions, ACTION_DEFAULTS, GAMEPAD_BUTTON_DEFAULTS,
    SCOPE_UI,
};
use retrobox_emulator::runtime::MotionInputMode;
use retrobox_emulator::libretro::set_core_language_english;
use retrobox_sync::sync::{
    ConflictChoice, LocalFolderProvider, SyncStatus, WebDavProvider,
};
use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::OnceLock;

static AUTO_CYCLE_ENABLED: OnceLock<bool> = OnceLock::new();

const PERF_HISTORY_LEN: usize = 32;
const PERF_POSITIONS: [&str; 4] = ["top-right", "bottom-right", "bottom-left", "top-left"];

fn step_perf_position(current: &str, delta: i32) -> &'static str {
    let norm = normalize_perf_position(current);
    let idx = PERF_POSITIONS.iter().position(|&p| p == norm).unwrap_or(0) as i32;
    let next = (idx + delta).rem_euclid(PERF_POSITIONS.len() as i32) as usize;
    PERF_POSITIONS[next]
}

fn clear_perf_hud(ui: &AppWindow) {
    ui.set_perf_text("".into());
    ui.set_perf_fps_value("".into());
    ui.set_perf_fps_meta("".into());
    ui.set_perf_interp_value("--".into());
    ui.set_perf_interp_meta("".into());
    ui.set_perf_render_res("--".into());
    ui.set_perf_upscale_res("--".into());
    ui.set_perf_sr_badge("".into());
    ui.set_perf_sr_active(false);
    ui.set_perf_fg_active(false);
    ui.set_perf_cpu_text("--".into());
    ui.set_perf_renderer_badge("".into());
    ui.set_perf_chart_summary("".into());
}

type SharedPrefs = Arc<Mutex<AppPrefs>>;

fn open_in_file_manager(path: &Path) {
    let clean = retrobox_domain::platform::strip_windows_verbatim_prefix(path);
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(&clean).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(&clean).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(&clean).spawn();
    }
}

fn owned_platform_set(library: &Arc<Mutex<GameLibrary>>) -> HashSet<String> {
    library
        .lock()
        .unwrap()
        .entries()
        .iter()
        .map(|e| e.platform.clone())
        .collect()
}

fn publish_rom_folders(ui: &AppWindow, folders: &[PathBuf]) {
    let rows: Vec<RomFolderItem> = folders
        .iter()
        .map(|p| {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or("ROMs");
            RomFolderItem {
                name: name.into(),
                path: p.to_string_lossy().into_owned().into(),
            }
        })
        .collect();
    ui.set_rom_folders(ModelRc::new(VecModel::from(rows)));
}


use gameplay::bind_gameplay_actions;
pub(crate) use gameplay::{publish_core_options, screen_view_mode_label};
#[cfg(test)]
pub(crate) use gameplay::{
    core_option_category, format_3ds_screen_mode, map_stylus_coords, next_3ds_screen_preset,
};
use library::bind_library_actions;
use navigation::{bind_navigation_and_settings, sync_input_runtime};
pub(crate) use navigation::{
    apply_bios_report, apply_core_report, publish_connected_pads, publish_key_bindings,
};
#[doc(hidden)]
pub use navigation::{
    apply_custom_gamepad_binding, apply_custom_key_binding, normalize_slint_key_name,
};
use sync::{bind_sync_and_pairing, start_main_loop};
pub(crate) use sync::{launch_game_with_sync_check, refresh_backups_into_ui, PendingLaunchSlot};
#[doc(hidden)]
pub use sync::format_backup_row_with_title;
use updater::bind_software_updater;
pub(crate) use window::{bind_window_drag_controls, bind_window_exit_controls};
#[doc(hidden)]
pub use window::compute_drag_target_logical;

/// 空闲态动态降频间隔（纯静态界面 250ms，活跃输入/任务态 32ms，游玩态遵循核心节拍）。
pub(crate) fn compute_loop_interval_ms(
    playing_unpaused: bool,
    playing_tick_ms: u64,
    active_ui: bool,
) -> u64 {
    if playing_unpaused {
        playing_tick_ms
    } else if active_ui {
        32
    } else {
        250
    }
}


fn process_cpu_seconds() -> f64 {
    #[cfg(unix)]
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
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let mut create = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut create,
            &mut exit,
            &mut kernel,
            &mut user,
        ) != 0
        {
            let k = ((kernel.dwHighDateTime as u64) << 32) | (kernel.dwLowDateTime as u64);
            let u = ((user.dwHighDateTime as u64) << 32) | (user.dwLowDateTime as u64);
            // FILETIME 为 100ns ticks -> 秒。
            (k.saturating_add(u)) as f64 / 1e7
        } else {
            0.0
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        0.0
    }
}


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
        if retrobox_emulator::runtime::core_process::uses_isolated_worker(profile.id) || profile.id == "psp" {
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
                ui.set_current_game_touch(profile.touch);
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


pub(crate) fn run(
    ui: AppWindow,
    ctx: crate::AppContext,
) -> Result<(), slint::PlatformError> {
    let crate::AppContext {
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
        let initial_prefs = AppPrefs::load(&root);
    let perf_config = root.join("performance-monitor.txt");
    let perf_on = initial_prefs.perf_monitor
        || std::fs::read_to_string(&perf_config)
            .map(|v| v.trim() == "1")
            .unwrap_or(false);

    let native_frame = crate::window_shell::use_native_frame();
    ui.set_use_mac_traffic_lights(cfg!(target_os = "macos") && !native_frame);
    ui.set_native_frame(native_frame);
    ui.set_app_version(crate::updater::CURRENT_APP_VERSION.into());
    ui.set_manual_slot_count(retrobox_save::MANUAL_SLOTS.len() as i32);
    ui.set_update_channel(initial_prefs.update_channel.clone().into());
    ui.set_update_mirror_url(initial_prefs.update_mirror_url.clone().into());
    ui.set_update_auto_check(initial_prefs.auto_check_updates);
    ui.set_update_skipped_version(initial_prefs.skipped_update_version.clone().into());
    ui.set_is_english(initial_prefs.language_en);
    set_core_language_english(initial_prefs.language_en);
    ui.set_perf_enabled(perf_on);
    ui.set_perf_position(initial_prefs.perf_position.clone().into());
    ui.set_reduce_motion(initial_prefs.reduce_motion);
    ui.set_audio_volume(initial_prefs.volume as i32);
    ui.set_audio_muted(initial_prefs.muted);
    ui.set_metadata_url(initial_prefs.metadata_url.clone().into());
    ui.set_sync_mode(initial_prefs.sync_mode.clone().into());
    ui.set_webdav(
        initial_prefs.sync_mode == "webdav" || env::var_os("RETROBOX_WEBDAV_URL").is_some(),
    );
    if let Some(dir) = &initial_prefs.local_sync_dir {
        ui.set_local_sync_dir(dir.to_string_lossy().into_owned().into());
        if let Ok(provider) = LocalFolderProvider::new(dir) {
            *engine.lock().unwrap() = Engine::new(Box::new(provider));
        }
    }
    ui.set_webdav_url(initial_prefs.webdav_url.clone().into());
    ui.set_webdav_user(initial_prefs.webdav_user.clone().into());
    ui.set_bios_filter_mode(initial_prefs.bios_filter_mode);
    ui.set_key_prompt_style(initial_prefs.key_prompt_style.clone().into());
    ui.set_analog_deadzone(initial_prefs.analog_deadzone as i32);
    ui.set_rumble_enabled(initial_prefs.rumble_enabled);
    ui.set_touch_controls(initial_prefs.touch_controls);
    ui.set_touch_opacity(initial_prefs.touch_opacity as i32);
    publish_rom_folders(&ui, &initial_prefs.rom_folders);
    {
        let mut rt = runtime.borrow_mut();
        rt.audio.set_volume(initial_prefs.volume);
        rt.audio.set_muted(initial_prefs.muted);
        rt.input.set_deadzone(initial_prefs.analog_deadzone);
        sync_input_runtime(&mut rt, &initial_prefs);
        publish_key_bindings(&ui, &initial_prefs, Some(&rt));
        publish_connected_pads(&ui, &mut rt);
    }

    let (boot_catalog_update, isolated_boot) = boot_from_env(&ui, &runtime, &bios_report);

    let owned_platforms = owned_platform_set(&library);
    apply_bios_report(
        &ui,
        &bios_report,
        initial_prefs.bios_filter_mode,
        &owned_platforms,
    );

    let chips: Vec<PlatformChip> = platforms::PROFILES
        .iter()
        .map(|profile| PlatformChip {
            id: profile.id.into(),
            label: profile.display_name.into(),
            bios_missing: is_platform_bios_missing(profile.id),
            core_missing: is_platform_core_missing(profile.id),
        })
        .collect();
    ui.set_platform_chips(ModelRc::new(VecModel::from(chips)));
    ui.set_pairing_status(if store.get(pairing::KEY).ok().flatten().is_some() {
        "paired".into()
    } else {
        "unpaired".into()
    });
    let cover_mode = if env::var("RETROBOX_METADATA_URL").is_ok() {
        "custom".to_owned()
    } else if env::var("RETROBOX_METADATA_AUTO").as_deref() == Ok("off") {
        "off".to_owned()
    } else {
        initial_prefs.cover_mode.clone()
    };
    ui.set_cover_mode(cover_mode.clone().into());
    {
        let weak_startup = ui.as_weak();
        let m_queue = metadata_queue.clone();
        let lib_bg = Arc::clone(&library);
        let eng_bg = Arc::clone(&engine);
        let url_cfg = initial_prefs.metadata_url.clone();
        let mode_bg = cover_mode.clone();
        let rom_folders_bg = initial_prefs.rom_folders.clone();
        let bios_report_bg = bios_report.clone();
        let bios_filter_bg = initial_prefs.bios_filter_mode;
        let reconfigure_needed =
            mode_bg != "auto" && env::var("RETROBOX_METADATA_URL").is_err();
        let _ = std::thread::Builder::new()
            .name("retrobox-startup-warm".to_owned())
            .spawn(move || {
                let cores = retrobox_platform::cores::inspect_cores();
                let _ = weak_startup.upgrade_in_event_loop(move |ui| {
                    apply_core_report(&ui, &cores);
                });

                // 后台核对已挂载 ROM 目录下的失效文件路径与更新后的平台分类（不持锁做磁盘 IO）
                let snapshot = lib_bg.lock().unwrap().entries().to_vec();
                let plan = retrobox_library::catalog::ReconcilePlan::compute(
                    &snapshot,
                    &rom_folders_bg,
                );
                if !plan.is_empty() {
                    let changed = {
                        let mut guard = lib_bg.lock().unwrap();
                        let n = guard.apply_reconcile_plan(plan);
                        if n > 0 {
                            let _ = guard.save();
                        }
                        n
                    };
                    if changed > 0 {
                        let owned = owned_platform_set(&lib_bg);
                        let top_recent = lib_bg
                            .lock()
                            .unwrap()
                            .filter("", None, false, true)
                            .into_iter()
                            .next();
                        let lib_ui = Arc::clone(&lib_bg);
                        let eng_ui = Arc::clone(&eng_bg);
                        let _ = weak_startup.upgrade_in_event_loop(move |ui| {
                            refresh_library(&ui, &lib_ui, &eng_ui, &ui.get_library_query());
                            apply_bios_report(&ui, &bios_report_bg, bios_filter_bg, &owned);
                            if ui.get_current_page() != "playing" {
                                if let Some(entry) = top_recent {
                                    ui.set_current_game_title(entry.title.into());
                                    ui.set_current_game_platform(
                                        platforms::display_for(&entry.platform).into(),
                                    );
                                    ui.set_current_game_touch(
                                        platforms::profile_for(&entry.platform)
                                            .is_some_and(|p| p.touch),
                                    );
                                }
                            }
                        });
                    }
                }

                // 后台补全存量 Wii U / PSV / PSP / Java 条目的内置封面（不持锁 IO）
                let backfilled = library::backfill_embedded_covers(&lib_bg);
                if !backfilled.is_empty() {
                    let mut decoded = Vec::with_capacity(backfilled.len());
                    for (id, cover_path) in backfilled {
                        let pixels = decode_cover_buffer(Some(cover_path.as_path()));
                        let bg = pixels
                            .as_ref()
                            .map(|b| backdrop_cached(Some(cover_path.as_path()), b));
                        decoded.push((id, cover_path, pixels, bg));
                    }
                    let _ = weak_startup.upgrade_in_event_loop(move |ui| {
                        for (id, path, pixels, bg) in decoded {
                            update_grid_cover_path(&id, path);
                            apply_cover_update(&ui, &id, pixels, bg);
                        }
                    });
                }

                if reconfigure_needed {
                    m_queue.reconfigure(&mode_bg, &url_cfg, &credentials::default_store());
                }
                if m_queue.enabled() {
                    let entries = lib_bg.lock().unwrap().entries().to_vec();
                    for entry in entries {
                        m_queue.enqueue(entry);
                    }
                }
            });
    }
    refresh_library(&ui, &library, &engine, "");
    refresh_backups_into_ui(&ui, &engine, &library);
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
            ui.set_current_game_touch(
                platforms::profile_for(&entry.platform).is_some_and(|p| p.touch),
            );
        }
    }

    let io = ui_io::UiIo::new(&ui, runtime.clone());
    let display = graphics::bind(&ui, &io, runtime.clone(), root.join("display-v1.json"));
    let session = ui_io::Session {
        io: io.clone(),
        library: library.clone(),
        engine: engine.clone(),
        sram_dir: root.join("sram"),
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

    let prefs = Arc::new(Mutex::new(initial_prefs));
    let latest_bios = Arc::new(Mutex::new(bios_report));
    let pairing_deadline = Arc::new(Mutex::new(None));
    let pending_launch: PendingLaunchSlot = Arc::new(Mutex::new(None));
    let updater_state = Arc::new(Mutex::new(updater::UpdaterCoordinator::default()));
    bind_navigation_and_settings(
        &ui,
        &runtime,
        &library,
        &engine,
        &display,
        &io,
        &root,
        &prefs,
        &latest_bios,
        &updater_state,
        bios_config,
        perf_config,
    );
    bind_library_actions(&ui, &session, &metadata_queue, &prefs, &root);
    bind_gameplay_actions(
        &ui,
        &runtime,
        &display,
        &io,
        &root,
        &session,
        &prefs,
        &store,
        &pending_launch,
    );
    let library_save_dirty = Arc::new(AtomicBool::new(false));
    crate::window_shell::configure_frameless_window(&ui, native_frame);
    bind_window_drag_controls(&ui);
    bind_window_exit_controls(&ui, &runtime, &session, &library, &library_save_dirty);
    bind_software_updater(&ui, &runtime, &root, &prefs, Arc::clone(&updater_state));
    bind_sync_and_pairing(
        &ui,
        &runtime,
        &engine,
        &store,
        &root,
        &prefs,
        &pairing_deadline,
        &session,
        &pending_launch,
    );
    let vsync_active = Arc::new(AtomicBool::new(false));
    let notifier_ui = ui.as_weak();
    let notifier_vsync = Arc::clone(&vsync_active);
    let corner_mask: RefCell<Option<crate::gl_corner_mask::GlCornerMask>> = RefCell::new(None);
    let _ = ui.window().set_rendering_notifier(move |state, api| match state {
        slint::RenderingState::RenderingSetup => {
            if let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api {
                crate::macos_shell::on_gl_rendering_setup();
                if let Some(prev) = corner_mask.borrow_mut().take() {
                    prev.teardown();
                }
                let installed = crate::gl_corner_mask::GlCornerMask::setup(get_proc_address);
                let active = installed.is_some();
                *corner_mask.borrow_mut() = installed;
                if let Some(ui) = notifier_ui.upgrade() {
                    if ui.get_gl_corner_mask_active() != active {
                        ui.set_gl_corner_mask_active(active);
                    }
                }
            }
        }
        slint::RenderingState::BeforeRendering => {
            crate::macos_shell::flush_pending_iosurface_blit();
        }
        slint::RenderingState::AfterRendering => {
            if let Some(ui) = notifier_ui.upgrade() {
                if let Some(mask) = corner_mask.borrow().as_ref() {
                    if crate::gl_corner_mask::should_apply_corner_mask(
                        ui.window().is_maximized(),
                        ui.window().is_fullscreen(),
                        ui.get_native_frame(),
                    ) {
                        let size = ui.window().size();
                        let scale = ui.window().scale_factor();
                        if let Some(params) = crate::gl_corner_mask::compute_corner_mask_params(
                            size.width,
                            size.height,
                            scale,
                            crate::gl_corner_mask::WINDOW_CORNER_RADIUS_LOGICAL,
                        ) {
                            mask.apply(params);
                        }
                    }
                }
                if notifier_vsync.load(Ordering::Acquire) {
                    ui.window().request_redraw();
                }
            }
        }
        slint::RenderingState::RenderingTeardown => {
            crate::macos_shell::on_gl_rendering_teardown();
            if let Some(mask) = corner_mask.borrow_mut().take() {
                mask.teardown();
            }
            if let Some(ui) = notifier_ui.upgrade() {
                if ui.get_gl_corner_mask_active() {
                    ui.set_gl_corner_mask_active(false);
                }
            }
        }
        _ => {}
    });

    let _timer = start_main_loop(
        &ui,
        runtime,
        library.clone(),
        library_save_dirty.clone(),
        metadata_queue,
        session,
        io,
        display,
        pairing_deadline,
        vsync_active,
    );

    slint::Timer::single_shot(Duration::from_millis(80), crate::macos_shell::apply_dock_icon);

    let run_res = ui.run();
    if library_save_dirty.swap(false, Ordering::AcqRel) {
        let _ = library.lock().unwrap().save();
    }
    run_res
}


#[cfg(test)]
mod batch3a_tests {
    use super::{
        compute_loop_interval_ms, core_option_category, format_3ds_screen_mode, map_stylus_coords,
        next_3ds_screen_preset,
    };

    #[test]
    fn compute_loop_interval_drops_to_250ms_on_idle() {
        assert_eq!(compute_loop_interval_ms(true, 8, false), 8);
        assert_eq!(compute_loop_interval_ms(false, 8, true), 32);
        assert_eq!(compute_loop_interval_ms(false, 8, false), 250);
    }

    #[test]
    fn core_option_category_classifies_known_keys() {
        assert_eq!(core_option_category("cemu_audio_channels"), "audio");
        assert_eq!(core_option_category("cemu_screen_layout1"), "video");
        assert_eq!(core_option_category("vita3k_show_touchpad_cursor"), "input");
        assert_eq!(core_option_category("cemu_thread_quantum"), "system");
    }

    #[test]
    fn map_stylus_coords_blocks_wiiu_tv_only_view_and_clamps_bounds() {
        assert_eq!(
            map_stylus_coords("wiiu", Some("TV"), 0.5, 0.5),
            None
        );
        assert_eq!(
            map_stylus_coords("wiiu", Some("Both Screens"), 0.5, 0.75),
            Some((0.5, 0.75))
        );
        assert_eq!(
            map_stylus_coords("wiiu", Some("GamePad"), 0.3, 0.4),
            Some((0.3, 0.4))
        );
        assert_eq!(
            map_stylus_coords("3ds", Some("single:top"), 0.5, 0.5),
            None
        );
        assert_eq!(
            map_stylus_coords("3ds", None, 0.5, 0.75),
            Some((0.5, 0.75))
        );
        assert_eq!(
            map_stylus_coords("nds", None, -0.1, 0.4),
            None
        );
    }

    #[test]
    fn three_ds_screen_view_cycles_presets_and_formats_labels() {
        let (l1, s1) = next_3ds_screen_preset("Default Top-Bottom Screen", "Top");
        assert_eq!((l1, s1), ("Large Screen, Small Screen", "Top"));
        assert_eq!(format_3ds_screen_mode(l1, s1, false), "大上小下");
        assert_eq!(format_3ds_screen_mode(l1, s1, true), "Lg Top");

        let (l2, s2) = next_3ds_screen_preset(l1, s1);
        assert_eq!((l2, s2), ("Single Screen Only", "Top"));
        assert_eq!(format_3ds_screen_mode(l2, s2, false), "主屏 (上)");
        assert_eq!(format_3ds_screen_mode(l2, s2, true), "Top");

        let (l3, s3) = next_3ds_screen_preset(l2, s2);
        assert_eq!((l3, s3), ("Single Screen Only", "Bottom"));
        assert_eq!(format_3ds_screen_mode(l3, s3, false), "副屏 (下)");
        assert_eq!(format_3ds_screen_mode(l3, s3, true), "Bottom");

        let (l4, s4) = next_3ds_screen_preset(l3, s3);
        assert_eq!((l4, s4), ("Side by Side", "Top"));
        assert_eq!(format_3ds_screen_mode(l4, s4, false), "左右双屏");

        let (l5, s5) = next_3ds_screen_preset(l4, s4);
        assert_eq!((l5, s5), ("Default Top-Bottom Screen", "Top"));
        assert_eq!(format_3ds_screen_mode(l5, s5, false), "上下双屏");

        // 非预设的 Bottom 变体（如用户在核心选项里手选“大下小上”）也能顺滑步进到下一档
        assert_eq!(
            next_3ds_screen_preset("Large Screen, Small Screen", "Bottom"),
            ("Single Screen Only", "Top")
        );
        assert_eq!(
            format_3ds_screen_mode("Large Screen, Small Screen", "Bottom", false),
            "大下小上"
        );
    }
}
