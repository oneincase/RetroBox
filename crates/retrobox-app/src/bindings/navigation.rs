//! 设置页导航、核心/BIOS 就绪同步与手柄/键盘自定义键位绑定。

use super::*;

fn action_display_label(action: &str, en: bool) -> &'static str {
    match (action, en) {
        ("up", true) => "D-Pad Up",
        ("up", false) => "方向键 上",
        ("down", true) => "D-Pad Down",
        ("down", false) => "方向键 下",
        ("left", true) => "D-Pad Left",
        ("left", false) => "方向键 左",
        ("right", true) => "D-Pad Right",
        ("right", false) => "方向键 右",
        ("a", _) => "A",
        ("b", _) => "B",
        ("x", _) => "X",
        ("y", _) => "Y",
        ("l", _) => "L1 / LB",
        ("r", _) => "R1 / RB",
        ("start", true) => "Start",
        ("start", false) => "开始 (Start)",
        ("select", true) => "Select",
        ("select", false) => "选择 (Select)",
        ("l2", _) => "L2 / LT",
        ("r2", _) => "R2 / RT",
        ("l3", _) => "L3",
        ("r3", _) => "R3",
        _ => "Key",
    }
}

#[doc(hidden)]
pub fn normalize_slint_key_name(raw: &str) -> Option<String> {
    let lower_word = raw.to_ascii_lowercase();
    if matches!(
        lower_word.as_str(),
        "up" | "down" | "left" | "right" | "enter" | "backspace" | "space" | "tab"
    ) {
        return Some(lower_word);
    }
    let ch = raw.chars().next()?;
    let mapped = match ch {
        '\u{f700}' => "up".into(),
        '\u{f701}' => "down".into(),
        '\u{f702}' => "left".into(),
        '\u{f703}' => "right".into(),
        '\n' | '\r' => "enter".into(),
        '\u{0008}' | '\u{007f}' | '\u{f728}' => "backspace".into(),
        '\t' => "tab".into(),
        ' ' => "space".into(),
        c if c.is_ascii_graphic() => c.to_ascii_lowercase().to_string(),
        _ => return None,
    };
    Some(mapped)
}

/// 将 `action` 改绑到 `mapped`，若该键/按键已被其他动作占用则自动互换，返回被交换的动作名。
fn apply_custom_binding(
    bindings: &mut std::collections::BTreeMap<String, String>,
    defaults: &[(&str, u8, &str)],
    action: &str,
    mapped: &str,
) -> Option<String> {
    let prev_val = bindings.get(action).cloned().or_else(|| {
        defaults
            .iter()
            .find(|(a, _, _)| *a == action)
            .map(|(_, _, def)| (*def).to_owned())
    });
    let mut swapped_with: Option<String> = None;
    for (other_action, _, other_default) in defaults {
        if *other_action == action {
            continue;
        }
        let effective = bindings
            .get(*other_action)
            .map(String::as_str)
            .unwrap_or(*other_default);
        if effective.eq_ignore_ascii_case(mapped) {
            if let Some(old) = &prev_val {
                bindings.insert((*other_action).to_owned(), old.clone());
                swapped_with = Some((*other_action).to_owned());
            }
            break;
        }
    }
    bindings.insert(action.to_owned(), mapped.to_owned());
    swapped_with
}

/// 将 `action` 改绑到 `mapped`（键盘键位），若被占用则自动互换。
#[doc(hidden)]
pub fn apply_custom_key_binding(
    custom_keys: &mut std::collections::BTreeMap<String, String>,
    action: &str,
    mapped: &str,
) -> Option<String> {
    apply_custom_binding(custom_keys, ACTION_DEFAULTS, action, mapped)
}

/// 将 `action` 改绑到 `mapped`（物理手柄键位），若被占用则自动互换。
#[doc(hidden)]
pub fn apply_custom_gamepad_binding(
    custom_pad: &mut std::collections::BTreeMap<String, String>,
    action: &str,
    mapped: &str,
) -> Option<String> {
    apply_custom_binding(custom_pad, GAMEPAD_BUTTON_DEFAULTS, action, mapped)
}

pub(super) fn sync_input_runtime(rt: &mut Runtime, prefs: &AppPrefs) {
    rt.input.set_rumble_enabled(prefs.rumble_enabled);
    rt.input.set_input_bindings(
        prefs.custom_keys.clone(),
        prefs.platform_custom_keys.clone(),
        prefs.custom_gamepad_buttons.clone(),
        prefs.platform_custom_gamepad_buttons.clone(),
    );
}

fn scope_platform_id(ui: &AppWindow) -> Option<String> {
    let raw = ui.get_input_platform();
    let s = raw.as_str().trim();
    (!s.is_empty() && s != "all").then(|| s.to_owned())
}

fn binding_rows(
    defaults: &[(&str, u8, &str)],
    overrides: &std::collections::BTreeMap<String, String>,
    en: bool,
) -> ModelRc<KeyBindingItem> {
    let rows: Vec<KeyBindingItem> = defaults
        .iter()
        .map(|(action, _, default_val)| {
            let val = overrides
                .get(*action)
                .map(String::as_str)
                .unwrap_or(*default_val);
            KeyBindingItem {
                action: (*action).into(),
                label: action_display_label(action, en).into(),
                key_name: val.to_ascii_uppercase().into(),
            }
        })
        .collect();
    ModelRc::new(VecModel::from(rows))
}

pub(crate) fn publish_key_bindings(ui: &AppWindow, prefs: &AppPrefs) {
    let en = ui.get_is_english();
    let scope = scope_platform_id(ui);
    let scope_ref = scope.as_deref().unwrap_or("");
    let platform_label = scope
        .as_deref()
        .map(platforms::display_for)
        .unwrap_or_else(|| if en { "Global".into() } else { "全局".into() });
    let customized = scope.as_deref().is_some_and(|pid| {
        prefs.platform_custom_keys.contains_key(pid)
            || prefs.platform_custom_gamepad_buttons.contains_key(pid)
    });
    let eff_keys = effective_overrides(&prefs.custom_keys, &prefs.platform_custom_keys, scope_ref);
    let eff_pad = effective_overrides(
        &prefs.custom_gamepad_buttons,
        &prefs.platform_custom_gamepad_buttons,
        scope_ref,
    );
    ui.set_input_platform_label(platform_label.into());
    ui.set_input_platform_customized(customized);
    ui.set_key_bindings(binding_rows(ACTION_DEFAULTS, &eff_keys, en));
    ui.set_pad_bindings(binding_rows(GAMEPAD_BUTTON_DEFAULTS, &eff_pad, en));
}

/// 将核心选项分类归入 `video` / `audio` / `input` / `system` 供搜索栏筛选。

pub(crate) fn apply_core_report(
    ui: &AppWindow,
    cores: &[retrobox_platform::cores::CoreFileReport],
) {
    update_core_missing(cores);
    sync_core_missing_into_ui(ui);
    let ok = cores.iter().filter(|c| c.available).count();
    let total = cores.len();
    ui.set_core_ok_count(ok as i32);
    ui.set_core_total(total as i32);
    ui.set_cores_complete(ok == total);
    ui.set_core_dir_hint(
        retrobox_platform::cores::core_dir_hint_for_os(std::env::consts::OS).into(),
    );
    let items: Vec<CoreFileInfo> = cores
        .iter()
        .map(|core| CoreFileInfo {
            platform: core.platform.into(),
            display_name: core.display_name.into(),
            filename: core.filename.clone().into(),
            env_var: core.env_var.into(),
            ok: core.available,
        })
        .collect();
    ui.set_core_files(ModelRc::new(VecModel::from(items)));
}

pub(crate) fn apply_bios_report(
    ui: &AppWindow,
    report: &BiosReport,
    filter_mode: i32,
    owned_platforms: &HashSet<String>,
) {
    let en = ui.get_is_english();
    update_bios_missing(report);
    ui.set_bios_status(report.summary_localized(en).into());
    ui.set_bios_path(report.directory.to_string_lossy().into_owned().into());
    let (ok, total) = report.required_counts();
    ui.set_bios_complete(report.is_complete());
    ui.set_bios_bootable(report.is_platform_ready("nds"));
    ui.set_bios_ok_count(ok as i32);
    ui.set_bios_total(total as i32);
    let files: Vec<BiosFileInfo> = report
        .files
        .iter()
        .filter_map(|file| {
            let (detail, ok) = match &file.status {
                bios::BiosFileStatus::Valid { sha256, bytes } => {
                    if file.directory {
                        (
                            if en {
                                format!("{bytes} items · folder")
                            } else {
                                format!("{bytes} 项 · 目录")
                            },
                            true,
                        )
                    } else if sha256.is_empty() {
                        (
                            if en {
                                format!("{bytes} bytes")
                            } else {
                                format!("{bytes} 字节")
                            },
                            true,
                        )
                    } else {
                        (
                            format!(
                                "{} {} · sha256 {}",
                                bytes,
                                if en { "bytes" } else { "字节" },
                                &sha256[..16.min(sha256.len())]
                            ),
                            true,
                        )
                    }
                }
                bios::BiosFileStatus::Missing => (
                    if en { "missing" } else { "缺失" }.to_owned(),
                    false,
                ),
                bios::BiosFileStatus::InvalidSize { actual, expected } => (
                    if en {
                        format!("{actual} bytes · expected {expected:?}")
                    } else {
                        format!("{actual} 字节 · 预期 {expected:?}")
                    },
                    false,
                ),
            };
            let keep = match filter_mode {
                1 => !ok,
                2 => owned_platforms.contains(file.platform),
                _ => true,
            };
            keep.then(|| BiosFileInfo {
                name: file.name.into(),
                detail: detail.into(),
                ok,
                platform: file.display_name.into(),
                required: file.required,
            })
        })
        .collect();
    ui.set_bios_files(ModelRc::new(VecModel::from(files)));
}

/// 按平台档案遍历 `RETROBOX_<PLATFORM>_ROM`，返回 `(boot_catalog_update, isolated_boot)`。

#[allow(clippy::too_many_arguments)]
pub(super) fn bind_navigation_and_settings(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    library: &Arc<Mutex<GameLibrary>>,
    engine: &Arc<Mutex<Engine>>,
    display: &Rc<RefCell<graphics::Display>>,
    io: &ui_io::UiIo,
    root: &Path,
    prefs: &SharedPrefs,
    latest_bios: &Arc<Mutex<BiosReport>>,
    updater_state: &Arc<Mutex<updater::UpdaterCoordinator>>,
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
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        let runtime = Rc::clone(runtime);
        let io = io.clone();
        let latest_bios = Arc::clone(latest_bios);
        let library = Arc::clone(library);
        let engine = Arc::clone(engine);
        let updater_state = Arc::clone(updater_state);
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let next = !ui.get_is_english();
                ui.set_is_english(next);
                set_core_language_english(next);
                updater::refresh_updater_language(&ui, &updater_state);
                let mut guard = prefs.lock().unwrap();
                guard.language_en = next;
                publish_key_bindings(&ui, &guard);
                if ui.get_core_options_open() || runtime.borrow().has_game() {
                    publish_core_options(&ui, &runtime.borrow());
                }
                let mode = guard.bios_filter_mode;
                guard.save_async(root.clone());
                drop(guard);
                refresh_backups_into_ui(&ui, &engine, &library);
                let report = latest_bios.lock().unwrap().clone();
                let library = Arc::clone(&library);
                io.run(
                    move || owned_platform_set(&library),
                    move |ui, _, owned| apply_bios_report(ui, &report, mode, &owned),
                );
            }
        }
    });

    ui.on_toggle_perf({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let on = !ui.get_perf_enabled();
                ui.set_perf_enabled(on);
                let _ = std::fs::write(&perf_config, if on { "1" } else { "0" });
                let mut guard = prefs.lock().unwrap();
                guard.perf_monitor = on;
                guard.save_async(root.clone());
                if !on {
                    clear_perf_hud(&ui);
                }
            }
        }
    });

    ui.on_cycle_perf_position({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |delta| {
            if let Some(ui) = ui_handle.upgrade() {
                let next = step_perf_position(ui.get_perf_position().as_str(), delta);
                ui.set_perf_position(next.into());
                let mut guard = prefs.lock().unwrap();
                guard.perf_position = next.to_owned();
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_toggle_reduce_motion({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let next = !ui.get_reduce_motion();
                ui.set_reduce_motion(next);
                let mut guard = prefs.lock().unwrap();
                guard.reduce_motion = next;
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_step_volume({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |delta| {
            if let Some(ui) = ui_handle.upgrade() {
                let current = ui.get_audio_volume();
                let next = if delta > 0 && current == 100 {
                    100
                } else {
                    (current + delta).clamp(0, 100)
                } as u32;
                runtime.borrow().audio.set_volume(next);
                ui.set_audio_volume(next as i32);
                let mut guard = prefs.lock().unwrap();
                guard.volume = next;
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_toggle_mute({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let next = !ui.get_audio_muted();
                runtime.borrow().audio.set_muted(next);
                ui.set_audio_muted(next);
                let mut guard = prefs.lock().unwrap();
                guard.muted = next;
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_reset_all_display({
        let ui_handle = ui.as_weak();
        let display = Rc::clone(display);
        let runtime = Rc::clone(runtime);
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                display.borrow_mut().reset_all(&ui, &mut runtime.borrow_mut());
            }
        }
    });

    ui.on_choose_bios({
        let io = io.clone();
        let library = Arc::clone(library);
        let engine = Arc::clone(engine);
        let prefs = Arc::clone(prefs);
        let latest_bios = Arc::clone(latest_bios);
        move || {
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            let config = bios_config.clone();
            let library_work = Arc::clone(&library);
            let library_done = Arc::clone(&library);
            let engine = Arc::clone(&engine);
            let prefs = Arc::clone(&prefs);
            let latest_bios = Arc::clone(&latest_bios);
            io.run(
                move || {
                    let report = BiosReport::search(&path);
                    std::fs::write(&config, report.directory.to_string_lossy().as_bytes()).ok()?;
                    let owned = owned_platform_set(&library_work);
                    let mode = prefs.lock().unwrap().bios_filter_mode;
                    Some((report, owned, mode))
                },
                move |ui, _, result| match result {
                    Some((report, owned, mode)) if set_system_directory(&report.directory).is_ok() => {
                        *latest_bios.lock().unwrap() = report.clone();
                        apply_bios_report(ui, &report, mode, &owned);
                        refresh_library(ui, &library_done, &engine, &ui.get_library_query());
                    }
                    _ => show_load_error(ui, "BIOS 目录配置失败 / BIOS configuration failed"),
                },
            );
        }
    });

    ui.on_open_bios_folder({
        let ui_handle = ui.as_weak();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                open_in_file_manager(Path::new(ui.get_bios_path().as_str()));
            }
        }
    });

    ui.on_open_cores_folder({
        move || {
            let dir = retrobox_platform::cores::preferred_core_dir();
            let _ = std::fs::create_dir_all(&dir);
            open_in_file_manager(&dir);
        }
    });

    ui.on_refresh_system_readiness({
        let io = io.clone();
        let library = Arc::clone(library);
        let engine = Arc::clone(engine);
        let prefs = Arc::clone(prefs);
        let latest_bios = Arc::clone(latest_bios);
        move || {
            let bios_dir = latest_bios.lock().unwrap().directory.clone();
            let library_work = Arc::clone(&library);
            let library_done = Arc::clone(&library);
            let engine = Arc::clone(&engine);
            let prefs = Arc::clone(&prefs);
            let latest_bios = Arc::clone(&latest_bios);
            io.run(
                move || {
                    let report = BiosReport::inspect(&bios_dir);
                    let cores = retrobox_platform::cores::inspect_cores();
                    let owned = owned_platform_set(&library_work);
                    let mode = prefs.lock().unwrap().bios_filter_mode;
                    (report, cores, owned, mode)
                },
                move |ui, _, (report, cores, owned, mode)| {
                    *latest_bios.lock().unwrap() = report.clone();
                    apply_core_report(ui, &cores);
                    apply_bios_report(ui, &report, mode, &owned);
                    refresh_library(ui, &library_done, &engine, &ui.get_library_query());
                },
            );
        }
    });

    ui.on_cycle_bios_filter({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let latest_bios = Arc::clone(latest_bios);
        let library = Arc::clone(library);
        let root = root.to_path_buf();
        move |delta| {
            if let Some(ui) = ui_handle.upgrade() {
                let next = (ui.get_bios_filter_mode() + delta).rem_euclid(3);
                ui.set_bios_filter_mode(next);
                let mut guard = prefs.lock().unwrap();
                guard.bios_filter_mode = next;
                guard.save_async(root.clone());
                drop(guard);
                let report = latest_bios.lock().unwrap().clone();
                let weak = ui.as_weak();
                let library = Arc::clone(&library);
                std::thread::spawn(move || {
                    let owned = owned_platform_set(&library);
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        apply_bios_report(&ui, &report, next, &owned);
                    });
                });
            }
        }
    });

    ui.on_cycle_prompt_style({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |delta| {
            const STYLES: [&str; 5] = ["auto", "xbox", "ps", "switch", "keyboard"];
            if let Some(ui) = ui_handle.upgrade() {
                let cur = ui.get_key_prompt_style();
                let pos = STYLES.iter().position(|s| *s == cur.as_str()).unwrap_or(0) as i32;
                let next = STYLES[(pos + delta).rem_euclid(STYLES.len() as i32) as usize];
                ui.set_key_prompt_style(next.into());
                let mut guard = prefs.lock().unwrap();
                guard.key_prompt_style = next.to_owned();
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_step_deadzone({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |delta| {
            if let Some(ui) = ui_handle.upgrade() {
                let next = (ui.get_analog_deadzone() + delta).clamp(10, 80) as u32;
                ui.set_analog_deadzone(next as i32);
                runtime.borrow_mut().input.set_deadzone(next);
                let mut guard = prefs.lock().unwrap();
                guard.analog_deadzone = next;
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_toggle_rumble({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let next = !ui.get_rumble_enabled();
                ui.set_rumble_enabled(next);
                runtime.borrow_mut().input.set_rumble_enabled(next);
                let mut guard = prefs.lock().unwrap();
                guard.rumble_enabled = next;
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_toggle_touch_controls({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let next = !ui.get_touch_controls();
                ui.set_touch_controls(next);
                let mut guard = prefs.lock().unwrap();
                guard.touch_controls = next;
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_step_touch_opacity({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |delta| {
            if let Some(ui) = ui_handle.upgrade() {
                let next = (ui.get_touch_opacity() + delta).clamp(20, 100) as u32;
                ui.set_touch_opacity(next as i32);
                let mut guard = prefs.lock().unwrap();
                guard.touch_opacity = next;
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_cycle_input_platform({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        move |delta| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let total = 1 + platforms::PROFILES.len() as i32;
            let cur_idx = match ui.get_input_platform().as_str() {
                "" | "all" => 0,
                pid => platforms::PROFILES
                    .iter()
                    .position(|p| p.id == pid)
                    .map(|i| 1 + i as i32)
                    .unwrap_or(0),
            };
            let next_idx = (cur_idx + delta).rem_euclid(total) as usize;
            let next = if next_idx == 0 {
                "all"
            } else {
                platforms::PROFILES[next_idx - 1].id
            };
            ui.set_input_platform(next.into());
            ui.set_capturing_action("".into());
            let guard = prefs.lock().unwrap();
            publish_key_bindings(&ui, &guard);
        }
    });

    ui.on_select_input_platform({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        move |id| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let clean = if id.is_empty() || id.as_str() == "all" {
                "all"
            } else if let Some(p) = platforms::profile_for(id.as_str()) {
                p.id
            } else {
                "all"
            };
            ui.set_input_platform(clean.into());
            ui.set_capturing_action("".into());
            let guard = prefs.lock().unwrap();
            publish_key_bindings(&ui, &guard);
        }
    });

    ui.on_start_key_capture({
        let ui_handle = ui.as_weak();
        move |action| {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_capturing_target("key".into());
                ui.set_capturing_action(action);
            }
        }
    });

    ui.on_start_pad_capture({
        let ui_handle = ui.as_weak();
        move |action| {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_capturing_target("pad".into());
                ui.set_capturing_action(action);
            }
        }
    });

    ui.on_capture_key({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |raw| {
            if let Some(ui) = ui_handle.upgrade() {
                let action = ui.get_capturing_action().to_string();
                ui.set_capturing_action("".into());
                ui.set_capturing_target("".into());
                if action.is_empty() {
                    return;
                }
                let Some(mapped) = normalize_slint_key_name(raw.as_str()) else {
                    return;
                };
                let scope = scope_platform_id(&ui);
                let mut guard = prefs.lock().unwrap();
                let swapped_with = if let Some(pid) = &scope {
                    let mut eff = effective_overrides(
                        &guard.custom_keys,
                        &guard.platform_custom_keys,
                        pid,
                    );
                    let swapped = apply_custom_key_binding(&mut eff, &action, &mapped);
                    guard.platform_custom_keys.insert(pid.clone(), eff);
                    swapped
                } else {
                    apply_custom_key_binding(&mut guard.custom_keys, &action, &mapped)
                };
                sync_input_runtime(&mut runtime.borrow_mut(), &guard);
                publish_key_bindings(&ui, &guard);
                let en = ui.get_is_english();
                let scope_prefix = scope
                    .as_deref()
                    .map(|p| format!("[{}] ", platforms::display_for(p)))
                    .unwrap_or_default();
                let msg = match swapped_with {
                    Some(other) if en => format!(
                        "{scope_prefix}Swapped {} ↔ {} ({})",
                        action_display_label(&action, true),
                        action_display_label(&other, true),
                        mapped.to_ascii_uppercase()
                    ),
                    Some(other) => format!(
                        "{scope_prefix}已交换 {} ↔ {} 键位 ({})",
                        action_display_label(&action, false),
                        action_display_label(&other, false),
                        mapped.to_ascii_uppercase()
                    ),
                    None if en => format!(
                        "{scope_prefix}Bound {} → {}",
                        action_display_label(&action, true),
                        mapped.to_ascii_uppercase()
                    ),
                    None => format!(
                        "{scope_prefix}已绑定 {} → {}",
                        action_display_label(&action, false),
                        mapped.to_ascii_uppercase()
                    ),
                };
                ui.set_toast(msg.into());
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_capture_pad_button({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |raw_code| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let action = ui.get_capturing_action().to_string();
            ui.set_capturing_action("".into());
            ui.set_capturing_target("".into());
            if action.is_empty() {
                return;
            }
            let code = raw_code.trim().to_ascii_lowercase();
            let Some((_, _, canonical)) = GAMEPAD_BUTTON_DEFAULTS
                .iter()
                .find(|(_, _, def)| *def == code)
            else {
                return;
            };
            let scope = scope_platform_id(&ui);
            let mut guard = prefs.lock().unwrap();
            let swapped_with = if let Some(pid) = &scope {
                let mut eff = effective_overrides(
                    &guard.custom_gamepad_buttons,
                    &guard.platform_custom_gamepad_buttons,
                    pid,
                );
                let swapped = apply_custom_gamepad_binding(&mut eff, &action, canonical);
                guard.platform_custom_gamepad_buttons.insert(pid.clone(), eff);
                swapped
            } else {
                apply_custom_gamepad_binding(&mut guard.custom_gamepad_buttons, &action, canonical)
            };
            sync_input_runtime(&mut runtime.borrow_mut(), &guard);
            publish_key_bindings(&ui, &guard);
            let en = ui.get_is_english();
            let scope_prefix = scope
                .as_deref()
                .map(|p| format!("[{}] ", platforms::display_for(p)))
                .unwrap_or_default();
            let msg = match swapped_with {
                Some(other) if en => format!(
                    "{scope_prefix}Swapped pad {} ↔ {} ({})",
                    action_display_label(&action, true),
                    action_display_label(&other, true),
                    canonical.to_ascii_uppercase()
                ),
                Some(other) => format!(
                    "{scope_prefix}已交换手柄 {} ↔ {} ({})",
                    action_display_label(&action, false),
                    action_display_label(&other, false),
                    canonical.to_ascii_uppercase()
                ),
                None if en => format!(
                    "{scope_prefix}Pad {} → {}",
                    action_display_label(&action, true),
                    canonical.to_ascii_uppercase()
                ),
                None => format!(
                    "{scope_prefix}手柄 {} → {}",
                    action_display_label(&action, false),
                    canonical.to_ascii_uppercase()
                ),
            };
            ui.set_toast(msg.into());
            guard.save_async(root.clone());
        }
    });

    ui.on_reset_key_bindings({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let scope = scope_platform_id(&ui);
                let mut guard = prefs.lock().unwrap();
                let toast = if let Some(pid) = &scope {
                    guard.platform_custom_keys.remove(pid);
                    guard.platform_custom_gamepad_buttons.remove(pid);
                    let label = platforms::display_for(pid);
                    if ui.get_is_english() {
                        format!("Restored {label} bindings to global defaults")
                    } else {
                        format!("已将 {label} 手柄与按键恢复为全局默认")
                    }
                } else {
                    guard.custom_keys.clear();
                    guard.custom_gamepad_buttons.clear();
                    if ui.get_is_english() {
                        "Global gamepad & key bindings reset".to_owned()
                    } else {
                        "已恢复全局默认手柄与键位映射".to_owned()
                    }
                };
                sync_input_runtime(&mut runtime.borrow_mut(), &guard);
                publish_key_bindings(&ui, &guard);
                guard.save_async(root.clone());
                ui.set_toast(toast.into());
            }
        }
    });
}

