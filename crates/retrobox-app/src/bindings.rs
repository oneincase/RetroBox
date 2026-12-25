//! Slint UI 回调装配、环境引导、同步/配对动作与 16ms 主循环。

use super::*;
use crate::prefs::{
    build_sync_provider, normalize_perf_position, resolve_webdav_params, AppPrefs,
    SECRET_METADATA_TOKEN, SECRET_SYNC_PASSPHRASE, SECRET_WEBDAV_PASSWORD,
};
use retrobox_emulator::keymap::{effective_overrides, ACTION_DEFAULTS, GAMEPAD_BUTTON_DEFAULTS};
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

pub(crate) fn normalize_slint_key_name(raw: &str) -> Option<String> {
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
pub(crate) fn apply_custom_key_binding(
    custom_keys: &mut std::collections::BTreeMap<String, String>,
    action: &str,
    mapped: &str,
) -> Option<String> {
    apply_custom_binding(custom_keys, ACTION_DEFAULTS, action, mapped)
}

/// 将 `action` 改绑到 `mapped`（物理手柄键位），若被占用则自动互换。
pub(crate) fn apply_custom_gamepad_binding(
    custom_pad: &mut std::collections::BTreeMap<String, String>,
    action: &str,
    mapped: &str,
) -> Option<String> {
    apply_custom_binding(custom_pad, GAMEPAD_BUTTON_DEFAULTS, action, mapped)
}

fn sync_input_runtime(rt: &mut Runtime, prefs: &AppPrefs) {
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
pub(crate) fn core_option_category(key: &str) -> &'static str {
    let k = key.to_ascii_lowercase();
    if [
        "audio", "sound", "volume", "mic", "dsp", "aac", "mute", "reverb",
    ]
    .iter()
    .any(|kw| k.contains(kw))
    {
        return "audio";
    }
    if [
        "input",
        "pad",
        "stick",
        "deadzone",
        "rumble",
        "touch",
        "gyro",
        "motion",
        "mouse",
        "pointer",
        "stylus",
        "controller",
        "lightgun",
        "dpad",
        "trigger",
        "button",
        "multitap",
    ]
    .iter()
    .any(|kw| k.contains(kw))
    {
        return "input";
    }
    if [
        "video",
        "gfx",
        "gpu",
        "render",
        "resolution",
        "res",
        "shader",
        "vulkan",
        "metal",
        "opengl",
        "vsync",
        "aspect",
        "filter",
        "msaa",
        "anisotrop",
        "fps",
        "screen",
        "drc",
        "internal",
        "texture",
        "upscale",
        "widescreen",
        "frameskip",
        "crop",
        "overscan",
        "color",
        "palette",
        "scanline",
        "deinterlace",
        "bc1",
        "xbr",
        "pgxp",
    ]
    .iter()
    .any(|kw| k.contains(kw))
    {
        return "video";
    }
    "system"
}

/// 依据 Wii U 核心选项 `cemu_screen_layout1` 格式化快捷切换角标文案。
pub(crate) fn wiiu_screen_mode_label(rt: &Runtime, en: bool) -> String {
    if rt.platform != "wiiu" {
        return String::new();
    }
    let entries = rt.core_option_entries();
    let Some(entry) = entries.iter().find(|e| e.key == "cemu_screen_layout1") else {
        return if en { "TV/Pad" } else { "双屏" }.to_owned();
    };
    let v = entry.current_value.trim().to_ascii_lowercase();
    if v.contains("gamepad") || v.contains("drc") {
        "GamePad".to_owned()
    } else if v.starts_with("tv") || v == "default screen" {
        if en { "TV" } else { "TV 主屏" }.to_owned()
    } else if v.contains("both") || v.contains("separated") {
        if en { "Split" } else { "双屏" }.to_owned()
    } else {
        entry.display_value_label(&entry.current_value, en)
    }
}

/// 平台触控坐标修正：在 Wii U 纯 TV 视图（未展示 GamePad）下屏蔽误触点击。
pub(crate) fn map_stylus_coords(
    platform: &str,
    cemu_layout: Option<&str>,
    x: f32,
    y: f32,
) -> Option<(f32, f32)> {
    if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return None;
    }
    if platform == "wiiu" {
        if let Some(layout) = cemu_layout {
            let v = layout.trim().to_ascii_lowercase();
            if (v.starts_with("tv") || v == "default screen")
                && !v.contains("both")
                && !v.contains("gamepad")
                && !v.contains("separated")
            {
                return None;
            }
        }
    }
    Some((x, y))
}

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

fn publish_core_options(ui: &AppWindow, rt: &Runtime) {
    let en = ui.get_is_english();
    ui.set_wiiu_screen_mode(wiiu_screen_mode_label(rt, en).into());
    let entries = rt.core_option_entries();
    ui.set_core_options_total(entries.len() as i32);
    let query = ui.get_core_options_query().trim().to_ascii_lowercase();
    let category = ui.get_core_options_category();
    let rows: Vec<CoreOptionItem> = entries
        .into_iter()
        .filter(|e| category == "all" || core_option_category(&e.key) == category.as_str())
        .filter_map(|e| {
            let label = e.display_value_label(&e.current_value, en);
            let choices_text = e.display_choices(en).join(" / ");
            let desc = e.display_desc(en);
            let info = e.display_info(en);
            if !query.is_empty()
                && !e.key.to_ascii_lowercase().contains(&query)
                && !desc.to_ascii_lowercase().contains(&query)
                && !info.to_ascii_lowercase().contains(&query)
            {
                return None;
            }
            Some(CoreOptionItem {
                key: e.key.into(),
                desc: desc.into(),
                info: info.into(),
                current_value: e.current_value.into(),
                current_label: label.into(),
                choices_text: choices_text.into(),
            })
        })
        .collect();
    let len = rows.len() as i32;
    ui.set_core_options(ModelRc::new(VecModel::from(rows)));
    if len == 0 {
        ui.set_core_options_index(0);
    } else if ui.get_core_options_index() >= len {
        ui.set_core_options_index(len - 1);
    }
}

fn format_backup_row(b: &sync::BackupEntry) -> SyncBackupItem {
    let time = chrono::DateTime::from_timestamp(b.updated_at as i64, 0)
        .map(|dt| dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let kb = (b.size_bytes / 1024).max(1);
    SyncBackupItem {
        file_name: b.file_name.clone().into(),
        label: format!("{} · Slot {:02}", b.game_id, b.slot + 1).into(),
        detail: format!("{time} · {kb} KB").into(),
    }
}

fn refresh_backups_into_ui(ui: &AppWindow, engine: &Arc<Mutex<Engine>>) {
    let weak = ui.as_weak();
    let engine = Arc::clone(engine);
    std::thread::spawn(move || {
        let items: Vec<SyncBackupItem> = engine
            .lock()
            .unwrap()
            .list_backups()
            .into_iter()
            .take(12)
            .map(|b| format_backup_row(&b))
            .collect();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_sync_backups(ModelRc::new(VecModel::from(items)));
        });
    });
}

/// 进程累计 CPU 时间（秒）——Unix 用 `getrusage(RUSAGE_SELF)`，Windows 用 `GetProcessTimes`。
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

fn apply_core_report(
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

fn apply_bios_report(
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

fn bind_navigation_and_settings(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    library: &Arc<Mutex<GameLibrary>>,
    engine: &Arc<Mutex<Engine>>,
    display: &Rc<RefCell<graphics::Display>>,
    io: &ui_io::UiIo,
    root: &Path,
    prefs: &SharedPrefs,
    latest_bios: &Arc<Mutex<BiosReport>>,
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
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let next = !ui.get_is_english();
                ui.set_is_english(next);
                set_core_language_english(next);
                let mut guard = prefs.lock().unwrap();
                guard.language_en = next;
                publish_key_bindings(&ui, &guard);
                if ui.get_core_options_open() || runtime.borrow().has_game() {
                    publish_core_options(&ui, &runtime.borrow());
                }
                let mode = guard.bios_filter_mode;
                guard.save_async(root.clone());
                drop(guard);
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

fn run_folder_scan(
    ui: &AppWindow,
    session: &ui_io::Session,
    metadata: &MetadataQueue,
    prefs: &SharedPrefs,
    root: &Path,
    path: PathBuf,
) {
    if ui.get_scan_active() {
        return;
    }
    {
        let mut guard = prefs.lock().unwrap();
        guard.add_rom_folder(path.clone());
        publish_rom_folders(ui, &guard.rom_folders);
        guard.save_async(root.to_path_buf());
    }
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
    let (weak, session, metadata) = (ui.as_weak(), session.clone(), metadata.clone());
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

fn bind_library_actions(
    ui: &AppWindow,
    session: &ui_io::Session,
    metadata_queue: &MetadataQueue,
    prefs: &SharedPrefs,
    root: &Path,
) {
    ui.on_scan_library({
        let weak = ui.as_weak();
        let session = session.clone();
        let metadata = metadata_queue.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_scan_active() {
                return;
            }
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            run_folder_scan(&ui, &session, &metadata, &prefs, &root, path);
        }
    });

    ui.on_rescan_rom_folder({
        let weak = ui.as_weak();
        let session = session.clone();
        let metadata = metadata_queue.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |folder| {
            if let Some(ui) = weak.upgrade() {
                run_folder_scan(
                    &ui,
                    &session,
                    &metadata,
                    &prefs,
                    &root,
                    PathBuf::from(folder.as_str()),
                );
            }
        }
    });

    ui.on_remove_rom_folder({
        let weak = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |folder| {
            if let Some(ui) = weak.upgrade() {
                let mut guard = prefs.lock().unwrap();
                guard.remove_rom_folder(Path::new(folder.as_str()));
                publish_rom_folders(&ui, &guard.rom_folders);
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_cycle_cover_mode({
        let weak = ui.as_weak();
        let metadata = metadata_queue.clone();
        let library = Arc::clone(&session.library);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |delta| {
            const MODES: [&str; 3] = ["auto", "custom", "off"];
            let Some(ui) = weak.upgrade() else { return };
            let cur = ui.get_cover_mode();
            let pos = MODES.iter().position(|m| *m == cur.as_str()).unwrap_or(0) as i32;
            let next = MODES[(pos + delta).rem_euclid(MODES.len() as i32) as usize];
            ui.set_cover_mode(next.into());
            let custom_url = {
                let mut guard = prefs.lock().unwrap();
                guard.cover_mode = next.to_owned();
                guard.save_async(root.clone());
                guard.metadata_url.clone()
            };
            let metadata = metadata.clone();
            let library = Arc::clone(&library);
            let mode = next.to_owned();
            std::thread::spawn(move || {
                metadata.reconfigure(&mode, &custom_url, &credentials::default_store());
                if metadata.enabled() {
                    let missing: Vec<_> = library
                        .lock()
                        .unwrap()
                        .entries()
                        .iter()
                        .filter(|e| e.cover_path.is_none())
                        .cloned()
                        .collect();
                    for entry in missing {
                        metadata.enqueue(entry);
                    }
                }
            });
        }
    });

    ui.on_apply_metadata_config({
        let weak = ui.as_weak();
        let metadata = metadata_queue.clone();
        let library = Arc::clone(&session.library);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |url, token| {
            let Some(ui) = weak.upgrade() else { return };
            let url = url.trim().to_owned();
            let token = token.trim().to_owned();
            {
                let mut guard = prefs.lock().unwrap();
                guard.cover_mode = "custom".into();
                guard.metadata_url = url.clone();
                guard.save_async(root.clone());
            }
            ui.set_cover_mode("custom".into());
            let metadata = metadata.clone();
            let library = Arc::clone(&library);
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                let store = credentials::default_store();
                if token.is_empty() {
                    let _ = store.delete(SECRET_METADATA_TOKEN);
                } else {
                    let _ = store.set(SECRET_METADATA_TOKEN, &token);
                }
                metadata.reconfigure("custom", &url, &store);
                let ok = metadata.enabled();
                if ok {
                    let missing: Vec<_> = library
                        .lock()
                        .unwrap()
                        .entries()
                        .iter()
                        .filter(|e| e.cover_path.is_none())
                        .cloned()
                        .collect();
                    for entry in missing {
                        metadata.enqueue(entry);
                    }
                }
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_toast(
                        if ok {
                            if ui.get_is_english() {
                                "Metadata service configured"
                            } else {
                                "已应用自定义元数据服务"
                            }
                        } else if ui.get_is_english() {
                            "Invalid metadata URL"
                        } else {
                            "元数据服务地址无效"
                        }
                        .into(),
                    );
                });
            });
        }
    });

    ui.on_fetch_missing_covers({
        let weak = ui.as_weak();
        let metadata = metadata_queue.clone();
        let library = Arc::clone(&session.library);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if !metadata.enabled() {
                ui.set_toast(
                    if ui.get_is_english() {
                        "Enable Auto or Custom metadata mode first"
                    } else {
                        "请先开启自动或自定义封面模式"
                    }
                    .into(),
                );
                return;
            }
            let metadata = metadata.clone();
            let library = Arc::clone(&library);
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                let entries: Vec<_> = library
                    .lock()
                    .unwrap()
                    .entries()
                    .iter()
                    .filter(|e| e.cover_path.is_none())
                    .cloned()
                    .collect();
                let count = entries.len();
                for entry in entries {
                    metadata.enqueue(entry);
                }
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_toast(
                        if ui.get_is_english() {
                            format!("Queued {count} games for cover lookup")
                        } else {
                            format!("已将 {count} 款缺失封面的游戏加入补全队列")
                        }
                        .into(),
                    );
                });
            });
        }
    });

    ui.on_clean_library({
        let session = session.clone();
        move || {
            let session_work = session.clone();
            let session_done = session.clone();
            session.io.clone().run(
                move || {
                    let mut guard = session_work.library.lock().unwrap();
                    let removed = guard.prune_missing() + guard.prune_bios_entries();
                    let saved = guard.save().is_ok();
                    (removed, saved)
                },
                move |ui, _, (removed, saved)| {
                    if saved {
                        refresh_library(
                            ui,
                            &session_done.library,
                            &session_done.engine,
                            &ui.get_library_query(),
                        );
                        ui.set_toast(
                            if ui.get_is_english() {
                                format!("Cleaned {removed} invalid entries")
                            } else {
                                format!("已清理 {removed} 条失效或误扫条目")
                            }
                            .into(),
                        );
                    } else {
                        show_load_error(ui, "库清理保存失败 / Library save failed");
                    }
                },
            );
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
                let next = (ui.get_sort_mode() + 1).rem_euclid(3);
                ui.set_sort_mode(next);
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

struct PendingLaunch {
    source: ui_io::LaunchSource,
    slot: i32,
    game_id: String,
    engine: Engine,
}

type PendingLaunchSlot = Arc<Mutex<Option<PendingLaunch>>>;

fn map_sync_error_code(err: &sync::SyncError) -> &'static str {
    match err {
        sync::SyncError::Unauthorized => "auth",
        sync::SyncError::Crypto(_) => "decrypt",
        sync::SyncError::Network(_) => "network",
        sync::SyncError::Changed => "changed",
        sync::SyncError::Io(_) => "failed",
    }
}

#[allow(clippy::too_many_arguments)]
fn launch_game_with_sync_check(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    session: &ui_io::Session,
    prefs: &SharedPrefs,
    store: &credentials::NativeCredentialStore,
    root: &Path,
    pending_launch: &PendingLaunchSlot,
    source: ui_io::LaunchSource,
    slot: i32,
) {
    let snapshot = prefs.lock().unwrap().clone();
    let is_webdav = snapshot.sync_mode == "webdav" || env::var_os("RETROBOX_WEBDAV_URL").is_some();
    if !is_webdav || slot < 0 {
        session.launch(ui, &runtime.borrow(), source, slot);
        return;
    }
    let en = ui.get_is_english();
    let store_bg = store.clone();
    let root_bg = root.to_path_buf();
    let precheck: ui_io::PreLaunchSyncHook = Box::new(move |game_id, target_slot| {
        let provider = match build_sync_provider(&root_bg, &snapshot, &store_bg) {
            Ok(p) => p,
            Err(_) => {
                return ui_io::PreLaunchSyncResult::Proceed(Some(
                    if en {
                        "Cloud sync unconfigured — launched locally"
                    } else {
                        "云同步未配置完整，已使用本地存档启动"
                    }
                    .into(),
                ));
            }
        };
        let sync_eng = Engine::new(provider);
        match sync_eng.sync(game_id, target_slot, None) {
            Ok(SyncStatus::Conflict) => ui_io::PreLaunchSyncResult::Conflict(sync_eng),
            Ok(SyncStatus::Synced) | Ok(SyncStatus::LocalOnly) => {
                ui_io::PreLaunchSyncResult::Proceed(None)
            }
            Ok(SyncStatus::Syncing) | Ok(SyncStatus::Failed) => {
                ui_io::PreLaunchSyncResult::Proceed(None)
            }
            Err(sync::SyncError::Network(_)) => ui_io::PreLaunchSyncResult::Proceed(Some(
                if en {
                    "Cloud offline — launched with local save"
                } else {
                    "云端离线，已使用本地存档启动"
                }
                .into(),
            )),
            Err(_) => ui_io::PreLaunchSyncResult::Proceed(Some(
                if en {
                    "Cloud save unavailable — launched with local save"
                } else {
                    "云同步暂不可用，已使用本地存档启动"
                }
                .into(),
            )),
        }
    });
    let pending_on_conflict = Arc::clone(pending_launch);
    session.launch_with_precheck(
        ui,
        &runtime.borrow(),
        source,
        slot,
        Some(precheck),
        Box::new(move |ui, eng, game_id, source, slot| {
            *pending_on_conflict.lock().unwrap() = Some(PendingLaunch {
                source,
                slot,
                game_id,
                engine: eng,
            });
            ui.set_sync_status("conflict".into());
        }),
    );
}

fn bind_gameplay_actions(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    display: &Rc<RefCell<graphics::Display>>,
    io: &ui_io::UiIo,
    root: &Path,
    session: &ui_io::Session,
    prefs: &SharedPrefs,
    store: &credentials::NativeCredentialStore,
    pending_launch: &PendingLaunchSlot,
) {
    ui.on_stylus({
        let runtime = Rc::clone(runtime);
        move |x, y, down| {
            let mut rt = runtime.borrow_mut();
            let layout = if rt.platform == "wiiu" {
                rt.core_option_entries()
                    .into_iter()
                    .find(|e| e.key == "cemu_screen_layout1")
                    .map(|e| e.current_value)
            } else {
                None
            };
            match map_stylus_coords(&rt.platform, layout.as_deref(), x, y) {
                Some((mx, my)) => rt.input.touch(mx, my, down),
                None => rt.input.touch(-1.0, -1.0, false),
            }
        }
    });
    ui.on_virtual_input({
        let runtime = Rc::clone(runtime);
        move |bit, down| {
            if let Ok(bit) = u8::try_from(bit) {
                runtime.borrow_mut().input.set_virtual_button(bit, down);
            }
        }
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
        let prefs = Arc::clone(prefs);
        let store = store.clone();
        let root = root.to_path_buf();
        let pending_launch = Arc::clone(pending_launch);
        move |id, slot| {
            if let Some(ui) = weak.upgrade() {
                launch_game_with_sync_check(
                    &ui,
                    &runtime,
                    &session,
                    &prefs,
                    &store,
                    &root,
                    &pending_launch,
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
        let prefs = Arc::clone(prefs);
        let store = store.clone();
        let root = root.to_path_buf();
        let pending_launch = Arc::clone(pending_launch);
        move || {
            if let (Some(ui), Some(path)) = (weak.upgrade(), choose_rom()) {
                launch_game_with_sync_check(
                    &ui,
                    &runtime,
                    &session,
                    &prefs,
                    &store,
                    &root,
                    &pending_launch,
                    ui_io::LaunchSource::File(path),
                    -1,
                );
            }
        }
    });

    ui.on_toggle_pause({
        let runtime = runtime.clone();
        let session = session.clone();
        let ui_handle = ui.as_weak();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let opening = !ui.get_pause_open();
                if opening {
                    let (id, wiiu_mode) = {
                        let rt = runtime.borrow();
                        rt.audio.flush();
                        eprintln!(
                            "Paused {:?}, non-silent CPAL output frames: {}",
                            rt.active_game_id,
                            rt.audio.audible_frames()
                        );
                        (
                            rt.active_game_id.clone(),
                            wiiu_screen_mode_label(&rt, ui.get_is_english()),
                        )
                    };
                    ui.set_wiiu_screen_mode(wiiu_mode.into());
                    if let Some(id) = id {
                        inspect_slots_into_ui(&ui, &session.engine, id);
                    }
                    let mut rt = runtime.borrow_mut();
                    rt.input.clear_desktop();
                    rt.stop_sim();
                    rt.audio.flush();
                } else {
                    let mut rt = runtime.borrow_mut();
                    rt.input.clear_desktop();
                    if rt.platform == "psv" && ui.get_psv_rear_touch() {
                        rt.input.set_virtual_button(12, true);
                    }
                    rt.start_sim();
                }
                if ui.get_state_message() != "core-lost" {
                    ui.set_state_message("".into());
                }
                ui.set_pause_open(opening);
            }
        }
    });

    ui.on_toggle_psv_rear_touch({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        move || {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let next = !ui.get_psv_rear_touch();
            ui.set_psv_rear_touch(next);
            runtime.borrow_mut().input.set_virtual_button(12, next);
            let en = ui.get_is_english();
            ui.set_toast(
                if next {
                    if en {
                        "PS Vita Rear Touch (L2) enabled"
                    } else {
                        "PS Vita 背部触控 (L2) 已开启"
                    }
                } else if en {
                    "PS Vita Rear Touch (L2) disabled"
                } else {
                    "PS Vita 背部触控 (L2) 已关闭"
                }
                .into(),
            );
        }
    });

    ui.on_toggle_wiiu_screen_view({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let io = io.clone();
        move || {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let rt = runtime.borrow();
            let entries = rt.core_option_entries();
            let Some(entry) = entries.into_iter().find(|e| e.key == "cemu_screen_layout1") else {
                return;
            };
            let candidates: Vec<(String, String)> = entry
                .values
                .iter()
                .filter(|(v, _)| !v.eq_ignore_ascii_case("disabled"))
                .cloned()
                .collect();
            let pool = if candidates.is_empty() {
                entry.values.clone()
            } else {
                candidates
            };
            if pool.is_empty() {
                return;
            }
            let cur = pool
                .iter()
                .position(|(v, _)| v == &entry.current_value)
                .unwrap_or(0);
            let next_val = pool[(cur + 1) % pool.len()].0.clone();
            if let Some(remote) = rt.remote.clone() {
                io.run_core(
                    move || remote.set_core_option("cemu_screen_layout1", &next_val),
                    move |ui, rt, res| {
                        if res.is_ok() {
                            let rt_ref = rt.borrow();
                            publish_core_options(ui, &rt_ref);
                            let mode = wiiu_screen_mode_label(&rt_ref, ui.get_is_english());
                            ui.set_wiiu_screen_mode(mode.clone().into());
                            ui.set_toast(
                                if ui.get_is_english() {
                                    format!("Wii U Screen: {mode}")
                                } else {
                                    format!("Wii U 屏幕布局：{mode}")
                                }
                                .into(),
                            );
                        }
                    },
                );
            } else {
                let _ = rt.set_core_option("cemu_screen_layout1", &next_val);
                publish_core_options(&ui, &rt);
                let mode = wiiu_screen_mode_label(&rt, ui.get_is_english());
                ui.set_wiiu_screen_mode(mode.clone().into());
                ui.set_toast(
                    if ui.get_is_english() {
                        format!("Wii U Screen: {mode}")
                    } else {
                        format!("Wii U 屏幕布局：{mode}")
                    }
                    .into(),
                );
            }
        }
    });

    ui.on_cycle_speed({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let next = match runtime.borrow().speed() {
                    1 => 2,
                    2 => 4,
                    _ => 1,
                };
                runtime.borrow_mut().set_speed(next);
                ui.set_fast_forward(next as i32);
            }
        }
    });

    ui.on_take_screenshot({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let display = Rc::clone(display);
        let io = io.clone();
        let root = root.to_path_buf();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let id = runtime.borrow().active_game_id.clone();
                display
                    .borrow()
                    .save_screenshot(id.as_deref(), &root, &io, &ui);
            }
        }
    });

    ui.on_capture_frame_as_cover({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let display = Rc::clone(display);
        let io = io.clone();
        let library = Arc::clone(&session.library);
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let id = runtime.borrow().active_game_id.clone();
                display.borrow().capture_frame_as_cover(
                    id.as_deref(),
                    &io,
                    &library,
                    &ui,
                );
            }
        }
    });

    ui.on_cycle_disc({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let io = io.clone();
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let rt = runtime.borrow();
            let Some((cur, total)) = rt.disc_status() else {
                ui.set_toast(
                    if ui.get_is_english() {
                        "Multi-disc switching unavailable"
                    } else {
                        "当前游戏不支持多碟切换"
                    }
                    .into(),
                );
                return;
            };
            let next = (cur + 1) % total.max(1);
            if let Some(remote) = rt.remote.clone() {
                io.run_core(
                    move || remote.set_disc_index(next),
                    move |ui, rt, res| match res {
                        Ok((cur_idx, tot)) => {
                            rt.borrow().bump_reset_epoch();
                            ui.set_disc_index(cur_idx as i32);
                            ui.set_disc_total(tot as i32);
                            ui.set_toast(
                                if ui.get_is_english() {
                                    format!("Switched to Disc {}/{tot}", cur_idx + 1)
                                } else {
                                    format!("已切换至第 {} / {tot} 碟", cur_idx + 1)
                                }
                                .into(),
                            );
                        }
                        Err(err) => show_load_error(ui, &err),
                    },
                );
                return;
            }
            match rt.set_disc_index(next) {
                Ok((cur_idx, tot)) => {
                    ui.set_disc_index(cur_idx as i32);
                    ui.set_disc_total(tot as i32);
                    ui.set_toast(
                        if ui.get_is_english() {
                            format!("Switched to Disc {}/{tot}", cur_idx + 1)
                        } else {
                            format!("已切换至第 {} / {tot} 碟", cur_idx + 1)
                        }
                        .into(),
                    );
                }
                Err(err) => show_load_error(&ui, &err),
            }
        }
    });

    ui.on_inspect_slots_for({
        let ui_handle = ui.as_weak();
        let engine = Arc::clone(&session.engine);
        move |game_id| {
            if let Some(ui) = ui_handle.upgrade() {
                inspect_slots_into_ui(&ui, &engine, game_id.to_string());
            }
        }
    });

    ui.on_delete_selected_slot({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let session = session.clone();
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let game_id = if ui.get_detail_open() {
                ui.get_detail().game_id.to_string()
            } else if let Some(id) = runtime.borrow().active_game_id.clone() {
                id
            } else {
                return;
            };
            let slot = ui.get_slot().max(0) as u32;
            let engine = Arc::clone(&session.engine);
            let session_done = session.clone();
            let game_for_done = game_id.clone();
            session.io.run(
                move || retrobox_save::delete_local_slot(&*engine.lock().unwrap(), &game_id, slot),
                move |ui, _, res| match res {
                    Ok(true) => {
                        inspect_slots_into_ui(ui, &session_done.engine, game_for_done);
                        refresh_library(
                            ui,
                            &session_done.library,
                            &session_done.engine,
                            &ui.get_library_query(),
                        );
                        ui.set_toast(
                            if ui.get_is_english() {
                                format!("Deleted Slot {:02}", slot + 1)
                            } else {
                                format!("已删除手动槽位 {:02}", slot + 1)
                            }
                            .into(),
                        );
                    }
                    Ok(false) => {
                        ui.set_toast(
                            if ui.get_is_english() {
                                "Selected slot is already empty"
                            } else {
                                "当前选中槽位为空"
                            }
                            .into(),
                        );
                    }
                    Err(e) => show_load_error(ui, &e.to_string()),
                },
            );
        }
    });

    ui.on_open_core_options({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_core_options_query("".into());
                ui.set_core_options_category("all".into());
                publish_core_options(&ui, &runtime.borrow());
                ui.set_core_options_index(0);
                ui.set_core_options_open(true);
            }
        }
    });

    ui.on_filter_core_options({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                publish_core_options(&ui, &runtime.borrow());
            }
        }
    });

    ui.on_step_core_option({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let io = io.clone();
        move |key, delta| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let rt = runtime.borrow();
            let entries = rt.core_option_entries();
            if let Some(entry) = entries.iter().find(|e| e.key == key.as_str()) {
                if !entry.values.is_empty() {
                    let cur = entry
                        .values
                        .iter()
                        .position(|(v, _)| v == &entry.current_value)
                        .unwrap_or(0) as i32;
                    let next_idx = (cur + delta).rem_euclid(entry.values.len() as i32) as usize;
                    let next_val = entry.values[next_idx].0.clone();
                    let k = entry.key.clone();
                    if let Some(remote) = rt.remote.clone() {
                        io.run_core(
                            move || remote.set_core_option(&k, &next_val),
                            move |ui, rt, res| {
                                if res.is_ok() {
                                    publish_core_options(ui, &rt.borrow());
                                }
                            },
                        );
                    } else {
                        let _ = rt.set_core_option(&k, &next_val);
                        publish_core_options(&ui, &rt);
                    }
                }
            }
        }
    });

    ui.on_reset_core_options({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let io = io.clone();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let rt = runtime.borrow();
                if let Some(remote) = rt.remote.clone() {
                    io.run_core(
                        move || remote.reset_core_options(),
                        move |ui, rt, res| {
                            if res.is_ok() {
                                publish_core_options(ui, &rt.borrow());
                                ui.set_toast(
                                    if ui.get_is_english() {
                                        "Core options reset to defaults"
                                    } else {
                                        "已恢复核心默认选项"
                                    }
                                    .into(),
                                );
                            }
                        },
                    );
                } else {
                    rt.reset_core_options();
                    publish_core_options(&ui, &rt);
                    ui.set_toast(
                        if ui.get_is_english() {
                            "Core options reset to defaults"
                        } else {
                            "已恢复核心默认选项"
                        }
                        .into(),
                    );
                }
            }
        }
    });

    ui.on_open_game_graphics({
        let ui_handle = ui.as_weak();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_detail_open(false);
                ui.invoke_graphics(10, 0);
                ui.set_gfx_index(1);
                ui.set_gfx_open(true);
            }
        }
    });

    ui.on_pick_custom_cover({
        let ui_handle = ui.as_weak();
        let session = session.clone();
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let game_id = ui.get_detail().game_id.to_string();
            if game_id.is_empty() {
                return;
            }
            let Some(source) = rfd::FileDialog::new()
                .add_filter("Image", &["png", "jpg", "jpeg", "webp"])
                .pick_file()
            else {
                return;
            };
            let library = Arc::clone(&session.library);
            let gid = game_id.clone();
            session.io.run(
                move || {
                    let cached = library
                        .lock()
                        .unwrap()
                        .set_custom_cover(&gid, Some(&source))
                        .map_err(|e| e.to_string())?;
                    let (pixels, bg) = reload_cover_and_backdrop(cached.as_deref());
                    Ok::<_, String>((gid, pixels, bg))
                },
                move |ui, _, res| match res {
                    Ok((gid, pixels, bg)) => {
                        apply_cover_update(ui, &gid, pixels, bg);
                        ui.set_toast(
                            if ui.get_is_english() {
                                "Custom cover updated"
                            } else {
                                "已更新自定义封面"
                            }
                            .into(),
                        );
                    }
                    Err(e) => show_load_error(ui, &e),
                },
            );
        }
    });

    ui.on_rename_game_prompt({
        let ui_handle = ui.as_weak();
        let session = session.clone();
        move |new_title| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let game_id = ui.get_detail().game_id.to_string();
            let trimmed = new_title.trim().to_owned();
            if game_id.is_empty() || trimmed.is_empty() {
                return;
            }
            let library = Arc::clone(&session.library);
            let gid = game_id.clone();
            let title_for_save = trimmed.clone();
            session.io.run(
                move || {
                    library
                        .lock()
                        .unwrap()
                        .rename_entry(&gid, &title_for_save)
                        .map_err(|e| e.to_string())
                },
                move |ui, _, res| match res {
                    Ok(true) => {
                        update_game(ui, &game_id, |item| item.title = trimmed.clone().into());
                        ui.set_toast(
                            if ui.get_is_english() {
                                "Game renamed"
                            } else {
                                "已更新游戏名称"
                            }
                            .into(),
                        );
                    }
                    Ok(false) => {}
                    Err(e) => show_load_error(ui, &e),
                },
            );
        }
    });

    ui.on_open_rom_folder({
        let ui_handle = ui.as_weak();
        let session = session.clone();
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let game_id = ui.get_detail().game_id.to_string();
            let library = Arc::clone(&session.library);
            session.io.run(
                move || {
                    library
                        .lock()
                        .unwrap()
                        .entries()
                        .iter()
                        .find(|e| e.id == game_id)
                        .and_then(|e| e.path.parent().map(Path::to_path_buf))
                },
                |_, _, parent| {
                    if let Some(dir) = parent {
                        open_in_file_manager(&dir);
                    }
                },
            );
        }
    });

    ui.on_remove_from_library({
        let ui_handle = ui.as_weak();
        let session = session.clone();
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let game_id = ui.get_detail().game_id.to_string();
            if game_id.is_empty() {
                return;
            }
            let library = Arc::clone(&session.library);
            let session_done = session.clone();
            session.io.run(
                move || {
                    let mut guard = library.lock().unwrap();
                    let removed = guard.remove_entry(&game_id);
                    if removed {
                        guard.save().map_err(|e| e.to_string())?;
                    }
                    Ok::<_, String>(removed)
                },
                move |ui, _, res| match res {
                    Ok(true) => {
                        ui.set_detail_open(false);
                        refresh_library(
                            ui,
                            &session_done.library,
                            &session_done.engine,
                            &ui.get_library_query(),
                        );
                        ui.set_toast(
                            if ui.get_is_english() {
                                "Removed from library"
                            } else {
                                "已从游戏库移除（未删本地 ROM）"
                            }
                            .into(),
                        );
                    }
                    Ok(false) => {}
                    Err(e) => show_load_error(ui, &e),
                },
            );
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
                    io.run_core(move || remote.restore(None), |ui, rt, result| {
                        ui.set_busy(false);
                        if result.is_ok() {
                            rt.borrow().bump_reset_epoch();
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
                if ui.get_busy() {
                    return;
                }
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

#[derive(Default)]
struct DragState {
    active: bool,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    drag_triggered: bool,
    start_win_logical: Option<(f64, f64)>,
    start_cursor_pt: Option<(f64, f64)>,
    used_os_cursor: bool,
    last_delta_logical: Option<(f64, f64)>,
}

pub(crate) fn compute_drag_target_logical(
    start_win_logical: (f64, f64),
    start_cursor_pt: Option<(f64, f64)>,
    cur_cursor_pt: Option<(f64, f64)>,
    used_os_cursor: &mut bool,
    last_delta_logical: &mut Option<(f64, f64)>,
    cur_win_logical: (f64, f64),
    dx: f64,
    dy: f64,
) -> Option<(f64, f64)> {
    if let (Some(start_pt), Some(cur_pt)) = (start_cursor_pt, cur_cursor_pt) {
        let gx = cur_pt.0 - start_pt.0;
        let gy = cur_pt.1 - start_pt.1;
        if *used_os_cursor || gx.abs() >= 0.25 || gy.abs() >= 0.25 {
            *used_os_cursor = true;
            return Some((start_win_logical.0 + gx, start_win_logical.1 + gy));
        }
    }
    if !dx.is_finite() || !dy.is_finite() || *last_delta_logical == Some((dx, dy)) {
        return None;
    }
    *last_delta_logical = Some((dx, dy));
    Some((cur_win_logical.0 + dx, cur_win_logical.1 + dy))
}

pub(crate) fn bind_window_drag_controls(ui: &AppWindow) {
    #[cfg(target_os = "macos")]
    mod mac_cursor {
        #[repr(C)]
        #[derive(Clone, Copy)]
        pub struct CGPoint {
            pub x: f64,
            pub y: f64,
        }
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGEventCreate(source: *const std::ffi::c_void) -> *const std::ffi::c_void;
            fn CGEventGetLocation(event: *const std::ffi::c_void) -> CGPoint;
        }
        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFRelease(cf: *const std::ffi::c_void);
        }
        pub fn global_cursor_points(_scale: f64) -> Option<(f64, f64)> {
            unsafe {
                let ev = CGEventCreate(std::ptr::null());
                if ev.is_null() {
                    return None;
                }
                let pt = CGEventGetLocation(ev);
                CFRelease(ev);
                (pt.x.is_finite() && pt.y.is_finite()).then_some((pt.x, pt.y))
            }
        }
    }
    #[cfg(target_os = "windows")]
    mod mac_cursor {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

        pub fn global_cursor_points(scale: f64) -> Option<(f64, f64)> {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) } != 0 {
                let s = scale.max(1.0);
                Some((pt.x as f64 / s, pt.y as f64 / s))
            } else {
                None
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    mod mac_cursor {
        pub fn global_cursor_points(_scale: f64) -> Option<(f64, f64)> {
            None
        }
    }

    let state = Rc::new(RefCell::new(DragState::default()));

    ui.on_begin_window_drag({
        let weak = ui.as_weak();
        let state = Rc::clone(&state);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.window().is_maximized() || ui.window().is_fullscreen() {
                *state.borrow_mut() = DragState::default();
                return;
            }
            let scale = (ui.window().scale_factor() as f64).max(1.0);
            let pos = ui.window().position();
            *state.borrow_mut() = DragState {
                active: true,
                drag_triggered: false,
                start_win_logical: Some((pos.x as f64 / scale, pos.y as f64 / scale)),
                start_cursor_pt: mac_cursor::global_cursor_points(scale),
                used_os_cursor: false,
                last_delta_logical: None,
            };
        }
    });

    ui.on_step_window_drag({
        let weak = ui.as_weak();
        let state = Rc::clone(&state);
        move |dx, dy| {
            let Some(ui) = weak.upgrade() else { return };
            let mut s = state.borrow_mut();
            if !s.active {
                return;
            }
            #[cfg(target_os = "linux")]
            if !s.drag_triggered && (dx.abs() >= 1.5 || dy.abs() >= 1.5) {
                use slint::winit_030::WinitWindowAccessor;
                if ui
                    .window()
                    .with_winit_window(|win| win.drag_window().is_ok())
                    .unwrap_or(false)
                {
                    s.drag_triggered = true;
                    s.active = false;
                    return;
                }
            }
            let Some(start_win) = s.start_win_logical else {
                return;
            };
            let start_pt = s.start_cursor_pt;
            let scale = (ui.window().scale_factor() as f64).max(1.0);
            let cur_pt = mac_cursor::global_cursor_points(scale);
            let cur = ui.window().position();
            let cur_win = (cur.x as f64 / scale, cur.y as f64 / scale);
            let mut used_os = s.used_os_cursor;
            let mut last_delta = s.last_delta_logical;
            let target = compute_drag_target_logical(
                start_win,
                start_pt,
                cur_pt,
                &mut used_os,
                &mut last_delta,
                cur_win,
                dx as f64,
                dy as f64,
            );
            s.used_os_cursor = used_os;
            s.last_delta_logical = last_delta;
            if let Some((tx, ty)) = target {
                ui.window()
                    .set_position(slint::LogicalPosition::new(tx as f32, ty as f32));
            }
        }
    });

    ui.on_end_window_drag({
        let state = Rc::clone(&state);
        move || {
            *state.borrow_mut() = DragState::default();
        }
    });
}

fn bind_window_exit_controls(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    session: &ui_io::Session,
    library: &Arc<Mutex<GameLibrary>>,
    library_save_dirty: &Arc<AtomicBool>,
) {
    let exit_allowed = Arc::new(AtomicBool::new(false));
    let paused_for_exit = Rc::new(Cell::new(false));

    ui.on_minimize_window({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                crate::macos_shell::minimize_window(&ui);
            }
        }
    });

    ui.window().on_close_requested({
        let weak = ui.as_weak();
        let exit_allowed = Arc::clone(&exit_allowed);
        move || {
            if exit_allowed.load(Ordering::Acquire) {
                return slint::CloseRequestResponse::HideWindow;
            }
            if let Some(ui) = weak.upgrade() {
                ui.invoke_request_app_exit();
            }
            slint::CloseRequestResponse::KeepWindowShown
        }
    });

    ui.on_request_app_exit({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let paused_for_exit = Rc::clone(&paused_for_exit);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_busy() || ui.get_app_exit_confirm_open() {
                return;
            }
            let (has_game, can_save) = {
                let rt = runtime.borrow();
                (rt.has_game(), rt.supports_save_state())
            };
            if has_game && !ui.get_pause_open() {
                runtime.borrow().audio.flush();
                runtime.borrow().set_sim_paused(true);
                paused_for_exit.set(true);
            } else {
                paused_for_exit.set(false);
            }
            ui.set_app_exit_has_game(has_game);
            ui.set_app_exit_can_save(can_save);
            ui.set_app_exit_save_failed(false);
            ui.set_app_exit_focus(if has_game && can_save {
                2
            } else if has_game {
                0
            } else {
                1
            });
            ui.set_app_exit_confirm_open(true);
        }
    });

    ui.on_cancel_app_exit({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let paused_for_exit = Rc::clone(&paused_for_exit);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_app_exit_confirm_open(false);
            ui.set_app_exit_save_failed(false);
            if paused_for_exit.replace(false) && !ui.get_pause_open() && runtime.borrow().has_game() {
                let mut rt = runtime.borrow_mut();
                rt.input.clear_desktop();
                rt.set_sim_paused(false);
            }
        }
    });

    ui.on_confirm_app_exit({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let session = session.clone();
        let exit_allowed = Arc::clone(&exit_allowed);
        let library = Arc::clone(library);
        let library_save_dirty = Arc::clone(library_save_dirty);
        move |save_first| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_busy() {
                return;
            }
            fn finish_quit(
                ui: &AppWindow,
                exit_allowed: &Arc<AtomicBool>,
                library: &Arc<Mutex<GameLibrary>>,
                library_save_dirty: &Arc<AtomicBool>,
            ) {
                if library_save_dirty.swap(false, Ordering::AcqRel) {
                    let _ = library.lock().unwrap().save();
                }
                exit_allowed.store(true, Ordering::Release);
                ui.set_app_exit_confirm_open(false);
                let _ = ui.window().hide();
                let _ = slint::quit_event_loop();
            }
            let (has_game, can_save) = {
                let rt = runtime.borrow();
                (rt.has_game(), rt.supports_save_state())
            };
            if save_first && has_game && can_save {
                let session_inner = session.clone();
                let exit_allowed_inner = Arc::clone(&exit_allowed);
                let flush_lib = Arc::clone(&library);
                let flush_dirty = Arc::clone(&library_save_dirty);
                session.save_for_app_exit(&ui, &runtime.borrow(), move |ui, rt, saved| {
                    if saved {
                        let exit_allowed_done = Arc::clone(&exit_allowed_inner);
                        let flush_lib_done = Arc::clone(&flush_lib);
                        let flush_dirty_done = Arc::clone(&flush_dirty);
                        session_inner.shutdown_active_game(ui, rt, move |ui| {
                            finish_quit(ui, &exit_allowed_done, &flush_lib_done, &flush_dirty_done);
                        });
                    } else {
                        ui.set_app_exit_save_failed(true);
                        ui.set_app_exit_focus(1);
                    }
                });
            } else if has_game {
                let exit_allowed_inner = Arc::clone(&exit_allowed);
                let flush_lib = Arc::clone(&library);
                let flush_dirty = Arc::clone(&library_save_dirty);
                session.shutdown_active_game(&ui, &runtime, move |ui| {
                    finish_quit(ui, &exit_allowed_inner, &flush_lib, &flush_dirty);
                });
            } else {
                finish_quit(&ui, &exit_allowed, &library, &library_save_dirty);
            }
        }
    });
}

fn bind_sync_and_pairing(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    engine: &Arc<Mutex<Engine>>,
    store: &credentials::NativeCredentialStore,
    root: &Path,
    prefs: &SharedPrefs,
    pairing_deadline: &Arc<Mutex<Option<std::time::Instant>>>,
    session: &ui_io::Session,
    pending_launch: &PendingLaunchSlot,
) {
    let sync_slot = {
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        let store = store.clone();
        let root = root.to_path_buf();
        let prefs = Arc::clone(prefs);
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
            let prefs_snapshot = prefs.lock().unwrap().clone();
            let (weak, store, root, pending) =
                (weak.clone(), store.clone(), root.clone(), pending.clone());
            std::thread::spawn(move || {
                let result = (|| {
                    let mut pending = pending.lock().unwrap();
                    let engine = if decision.is_some() {
                        pending.take().ok_or("changed")?
                    } else {
                        *pending = None;
                        let provider = build_sync_provider(&root, &prefs_snapshot, &store)?;
                        Engine::new(provider)
                    };
                    let status = engine
                        .sync(&id, slot, decision)
                        .map_err(|err| map_sync_error_code(&err))?;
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
    ui.on_resolve_conflict({
        let weak = ui.as_weak();
        let pending_launch = Arc::clone(pending_launch);
        let session = session.clone();
        move |choice| {
            let conflict_choice = if choice == "local" {
                ConflictChoice::KeepLocal
            } else {
                ConflictChoice::UseRemote
            };
            if let Some(pending) = pending_launch.lock().unwrap().take() {
                let Some(ui) = weak.upgrade() else { return };
                ui.set_sync_status(status_name(SyncStatus::Syncing));
                let weak_done = weak.clone();
                let session_done = session.clone();
                std::thread::spawn(move || {
                    let res = pending
                        .engine
                        .sync(&pending.game_id, pending.slot as u32, Some(conflict_choice))
                        .map(|s| s.as_str())
                        .map_err(|err| map_sync_error_code(&err));
                    match res {
                        Ok(status) => {
                            let session_launch = session_done.clone();
                            let source = pending.source;
                            let slot = pending.slot;
                            session_done.io.run(
                                || (),
                                move |ui, rt, ()| {
                                    ui.set_sync_status(status.into());
                                    session_launch.launch(ui, &rt.borrow(), source, slot);
                                },
                            );
                        }
                        Err(err) => {
                            let _ = weak_done.upgrade_in_event_loop(move |ui| {
                                ui.set_sync_status(err.into());
                            });
                        }
                    }
                });
                return;
            }
            sync_slot(Some(conflict_choice));
        }
    });

    ui.on_toggle_sync_mode({
        let weak = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let next = if ui.get_sync_mode() == "webdav" {
                "local"
            } else {
                "webdav"
            };
            ui.set_sync_mode(next.into());
            ui.set_webdav(next == "webdav" || env::var_os("RETROBOX_WEBDAV_URL").is_some());
            let mut guard = prefs.lock().unwrap();
            guard.sync_mode = next.to_owned();
            guard.save_async(root.clone());
        }
    });

    ui.on_choose_local_sync_dir({
        let weak = ui.as_weak();
        let engine = Arc::clone(engine);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let Some(dir) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            {
                let mut guard = prefs.lock().unwrap();
                guard.local_sync_dir = Some(dir.clone());
                guard.save_async(root.clone());
            }
            ui.set_local_sync_dir(dir.to_string_lossy().into_owned().into());
            let engine = Arc::clone(&engine);
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                match LocalFolderProvider::new(&dir) {
                    Ok(provider) => {
                        *engine.lock().unwrap() = Engine::new(Box::new(provider));
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            refresh_backups_into_ui(&ui, &engine);
                            ui.set_toast(
                                if ui.get_is_english() {
                                    "Local sync directory updated"
                                } else {
                                    "已更新本机同步根目录"
                                }
                                .into(),
                            );
                        });
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        let _ = weak.upgrade_in_event_loop(move |ui| show_load_error(&ui, &msg));
                    }
                }
            });
        }
    });

    ui.on_save_webdav_config({
        let weak = ui.as_weak();
        let store = store.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |url, user, password, passphrase| {
            let Some(ui) = weak.upgrade() else { return };
            let url = url.trim().to_owned();
            let user = user.trim().to_owned();
            {
                let mut guard = prefs.lock().unwrap();
                guard.sync_mode = "webdav".into();
                guard.webdav_url = url.clone();
                guard.webdav_user = user;
                guard.save_async(root.clone());
            }
            ui.set_sync_mode("webdav".into());
            ui.set_webdav(true);
            let store = store.clone();
            let password = password.to_string();
            let passphrase = passphrase.to_string();
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                if !password.is_empty() {
                    let _ = store.set(SECRET_WEBDAV_PASSWORD, &password);
                }
                if !passphrase.is_empty() {
                    let _ = store.set(SECRET_SYNC_PASSPHRASE, &passphrase);
                }
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_toast(
                        if url.is_empty() {
                            if ui.get_is_english() { "Enter WebDAV URL" } else { "请输入 WebDAV HTTPS 地址" }
                        } else if ui.get_is_english() {
                            "WebDAV settings saved"
                        } else {
                            "已保存 WebDAV 与密钥库配置"
                        }
                        .into(),
                    );
                });
            });
        }
    });

    ui.on_test_webdav({
        let weak = ui.as_weak();
        let store = store.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut snapshot = prefs.lock().unwrap().clone();
            snapshot.sync_mode = "webdav".into();
            snapshot.webdav_url = ui.get_webdav_url().trim().to_owned();
            snapshot.webdav_user = ui.get_webdav_user().trim().to_owned();
            let pw_in = ui.get_webdav_password().to_string();
            let pp_in = ui.get_sync_passphrase().to_string();
            let store = store.clone();
            let root = root.clone();
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                let res = (|| -> Result<(), String> {
                    if !pw_in.is_empty() {
                        let _ = store.set(SECRET_WEBDAV_PASSWORD, &pw_in);
                    }
                    if !pp_in.is_empty() {
                        let _ = store.set(SECRET_SYNC_PASSPHRASE, &pp_in);
                    }
                    let pass = if !pw_in.is_empty() {
                        pw_in
                    } else {
                        store
                            .get(SECRET_WEBDAV_PASSWORD)
                            .ok()
                            .flatten()
                            .unwrap_or_default()
                    };
                    let key = if !pp_in.is_empty() {
                        pp_in
                    } else {
                        store
                            .get(SECRET_SYNC_PASSPHRASE)
                            .ok()
                            .flatten()
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| store.get(pairing::KEY).ok().flatten())
                            .ok_or_else(|| "Missing encryption passphrase or pairing key".to_owned())?
                    };
                    let dav = WebDavProvider::new(
                        snapshot.local_sync_dir.as_deref().unwrap_or(&root),
                        &snapshot.webdav_url,
                        snapshot.webdav_user,
                        pass,
                        key,
                    )
                    .map_err(|e| e.to_string())?;
                    dav.test_connection().map_err(|e| e.to_string())
                })();
                let _ = weak.upgrade_in_event_loop(move |ui| match res {
                    Ok(()) => ui.set_toast(
                        if ui.get_is_english() {
                            "WebDAV connection succeeded"
                        } else {
                            "WebDAV 连接测试通过"
                        }
                        .into(),
                    ),
                    Err(e) => show_load_error(&ui, &e),
                });
            });
        }
    });

    ui.on_sync_all_saves({
        let weak = ui.as_weak();
        let engine = Arc::clone(engine);
        let store = store.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_sync_status() == "syncing" {
                return;
            }
            ui.set_sync_status(status_name(SyncStatus::Syncing));
            let snapshot = prefs.lock().unwrap().clone();
            let (weak, engine, store, root) = (
                ui.as_weak(),
                Arc::clone(&engine),
                store.clone(),
                root.clone(),
            );
            std::thread::spawn(move || {
                let slots = engine.lock().unwrap().list_local_slots();
                let total = slots.len();
                let mut ok = 0usize;
                let mut conflicts = 0usize;
                let mut failed = 0usize;
                match build_sync_provider(&root, &snapshot, &store) {
                    Ok(provider) => {
                        let sync_eng = Engine::new(provider);
                        for entry in slots {
                            match sync_eng.sync(&entry.game_id, entry.slot, None) {
                                Ok(SyncStatus::Synced) | Ok(SyncStatus::LocalOnly) => ok += 1,
                                Ok(SyncStatus::Conflict) => conflicts += 1,
                                _ => failed += 1,
                            }
                        }
                    }
                    Err(_) => failed = total.max(1),
                }
                let status_str = if failed > 0 {
                    "failed"
                } else if conflicts > 0 {
                    "conflict"
                } else if total == 0 {
                    "idle"
                } else {
                    "synced"
                };
                let summary_en =
                    format!("Total {total}: {ok} synced · {conflicts} conflict · {failed} failed");
                let summary_zh =
                    format!("共 {total} 项：{ok} 成功 · {conflicts} 冲突 · {failed} 失败");
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_sync_status(status_str.into());
                    ui.set_batch_sync_summary(
                        if ui.get_is_english() {
                            summary_en
                        } else {
                            summary_zh
                        }
                        .into(),
                    );
                    refresh_backups_into_ui(&ui, &engine);
                });
            });
        }
    });

    ui.on_restore_backup({
        let weak = ui.as_weak();
        let engine = Arc::clone(engine);
        move |file_name| {
            let Some(ui) = weak.upgrade() else { return };
            let engine = Arc::clone(&engine);
            let file_name = file_name.to_string();
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                let res = {
                    let guard = engine.lock().unwrap();
                    guard
                        .restore_backup(&file_name)
                        .and_then(|artifact| guard.save_local(&artifact).map(|()| artifact))
                };
                let _ = weak.upgrade_in_event_loop(move |ui| match res {
                    Ok(artifact) => {
                        refresh_backups_into_ui(&ui, &engine);
                        ui.set_toast(
                            if ui.get_is_english() {
                                format!("Restored backup to Slot {:02}", artifact.slot + 1)
                            } else {
                                format!("已恢复备份至槽位 {:02}", artifact.slot + 1)
                            }
                            .into(),
                        );
                    }
                    Err(e) => show_load_error(&ui, &e.to_string()),
                });
            });
        }
    });

    ui.on_rotate_pairing_key({
        let weak = ui.as_weak();
        let store = store.clone();
        let engine = Arc::clone(engine);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        let runtime = Rc::clone(runtime);
        move || {
            let store = store.clone();
            let weak = weak.clone();
            let engine = Arc::clone(&engine);
            let snapshot = prefs.lock().unwrap().clone();
            let root = root.clone();
            let active_game = runtime.borrow().active_game_id.clone();
            std::thread::spawn(move || {
                let webdav_before = resolve_webdav_params(&root, &snapshot, &store).ok().flatten();
                let res = pairing::rotate_key(&store);
                let migration = match (&res, webdav_before) {
                    (Ok(new_key), Some(params)) if params.uses_pairing_key => {
                        let mut slots: Vec<(String, u32)> = engine
                            .lock()
                            .unwrap()
                            .list_local_slots()
                            .into_iter()
                            .map(|s| (s.game_id, s.slot))
                            .collect();
                        if let Some(gid) = active_game {
                            for slot in [0, 1, 2, retrobox_domain::save::AUTO_SLOT] {
                                slots.push((gid.clone(), slot));
                            }
                        }
                        Some(sync::migrate_webdav_encryption(
                            &params.local_root,
                            &params.url,
                            params.username,
                            params.password,
                            &params.passphrase,
                            new_key,
                            &slots,
                        ))
                    }
                    _ => None,
                };
                let _ = weak.upgrade_in_event_loop(move |ui| match res {
                    Ok(_) => {
                        ui.set_pairing_status("rotated".into());
                        let en = ui.get_is_english();
                        let toast = match migration {
                            Some(Ok(rep)) if rep.failed > 0 => {
                                if en {
                                    format!(
                                        "Key rotated · Re-encrypted {} cloud save(s), {} failed",
                                        rep.migrated, rep.failed
                                    )
                                } else {
                                    format!(
                                        "已轮换密钥 · 已重加密 {} 份云端存档，{} 份失败",
                                        rep.migrated, rep.failed
                                    )
                                }
                            }
                            Some(Ok(rep)) if rep.migrated > 0 => {
                                if en {
                                    format!(
                                        "Encryption key rotated & re-encrypted {} cloud save(s)",
                                        rep.migrated
                                    )
                                } else {
                                    format!(
                                        "已轮换密钥，并重加密 {} 份云端存档",
                                        rep.migrated
                                    )
                                }
                            }
                            _ => {
                                if en {
                                    "Encryption key rotated".to_owned()
                                } else {
                                    "已轮换加密密钥".to_owned()
                                }
                            }
                        };
                        ui.set_toast(toast.into());
                    }
                    Err(e) => show_load_error(&ui, &e),
                });
            });
        }
    });

    ui.on_unpair_device({
        let weak = ui.as_weak();
        let store = store.clone();
        move || {
            let store = store.clone();
            let weak = weak.clone();
            std::thread::spawn(move || {
                let res = pairing::unpair(&store);
                let _ = weak.upgrade_in_event_loop(move |ui| match res {
                    Ok(()) => {
                        ui.set_pairing_status("unpaired".into());
                        ui.set_toast(
                            if ui.get_is_english() {
                                "Device unpaired"
                            } else {
                                "已解除本机配对"
                            }
                            .into(),
                        );
                    }
                    Err(e) => show_load_error(&ui, &e),
                });
            });
        }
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
        let pairing_deadline = Arc::clone(pairing_deadline);
        move |peer: Option<(String, String)>| {
            let Some(ui) = weak.upgrade() else { return };
            if matches!(ui.get_pairing_status().as_str(), "waiting" | "joining") {
                return;
            }
            if let Some((ref address, ref code)) = peer {
                let valid_ip = address.trim().parse::<std::net::Ipv4Addr>().is_ok();
                let trimmed_code = code.trim();
                let valid_code =
                    trimmed_code.len() == 6 && trimmed_code.bytes().all(|b| b.is_ascii_digit());
                if !valid_ip || !valid_code {
                    ui.set_pairing_status("invalid".into());
                    ui.set_toast(
                        if ui.get_is_english() {
                            "Enter a valid LAN IPv4 and 6-digit code"
                        } else {
                            "请输入有效的局域网 IPv4 和 6 位数字配对码"
                        }
                        .into(),
                    );
                    return;
                }
            }
            if env::var_os("RETROBOX_SYNC_PASSWORD").is_some() {
                ui.set_pairing_status("override".into());
                return;
            }
            if !store.is_native_keyring_available() {
                ui.set_pairing_status("storage".into());
                return;
            }
            let invite = if peer.is_none() {
                let Ok(invite) = pairing::Invitation::new() else {
                    ui.set_pairing_status("network".into());
                    return;
                };
                *cancel.borrow_mut() = Some(invite.cancelled.clone());
                *pairing_deadline.lock().unwrap() =
                    Some(std::time::Instant::now() + Duration::from_secs(300));
                ui.set_pairing_seconds_left(300);
                ui.set_local_address(invite.address.to_string().into());
                ui.set_pairing_code(invite.code.to_string().into());
                ui.set_pairing_status("waiting".into());
                Some(invite)
            } else {
                ui.set_pairing_status("joining".into());
                None
            };
            let (weak, store, pairing_deadline) =
                (weak.clone(), store.clone(), Arc::clone(&pairing_deadline));
            std::thread::spawn(move || {
                let result = match (invite, peer) {
                    (Some(invite), _) => invite.serve(&store),
                    (_, Some((address, code))) => pairing::join(&address, &code, &store),
                    _ => Err("invalid"),
                };
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    *pairing_deadline.lock().unwrap() = None;
                    ui.set_pairing_seconds_left(0);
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
    library_save_dirty: Arc<AtomicBool>,
    metadata_queue: MetadataQueue,
    session: ui_io::Session,
    io: ui_io::UiIo,
    display: Rc<RefCell<graphics::Display>>,
    pairing_deadline: Arc<Mutex<Option<std::time::Instant>>>,
    vsync_active: Arc<AtomicBool>,
) -> Rc<slint::Timer> {
    let timer = Rc::new(slint::Timer::default());
    let timer_weak = Rc::downgrade(&timer);
    let mut current_interval_ms = 16u64;
    let metadata_dirty_batches = Arc::new(AtomicU32::new(0));
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(16), {
        let ui_handle = ui.as_weak();
        let mut last_clock_at = std::time::Instant::now() - Duration::from_secs(2);
        let mut last_pairing_at = std::time::Instant::now();
        let mut last_metadata_at = std::time::Instant::now();
        let mut last_auto_cycle_at = std::time::Instant::now();
        let mut notice = (SharedString::default(), SharedString::default());
        let mut shown = std::time::Instant::now();
        let mut perf_at = std::time::Instant::now();
        let mut perf_frames: Option<u64> = None;
        let mut perf_presented: Option<u64> = None;
        let mut perf_cpu = process_cpu_seconds();
        let mut perf_delivered = 0u64;
        let mut perf_shown = String::new();
        let mut perf_game_key: Option<String> = None;
        let mut perf_fps_window: VecDeque<f64> = VecDeque::with_capacity(PERF_HISTORY_LEN);
        let mut perf_samples: VecDeque<PerfSample> = VecDeque::from(vec![
            PerfSample {
                ratio: 0.0,
                interp_ratio: 0.0,
                tone: 0,
            };
            PERF_HISTORY_LEN
        ]);
        let perf_history_model = Rc::new(VecModel::from(
            perf_samples.iter().cloned().collect::<Vec<_>>(),
        ));
        ui.set_perf_history(ModelRc::from(perf_history_model.clone()));
        let metadata_active = Arc::new(AtomicBool::new(false));
        move || {
            if runtime.try_borrow().is_err() {
                return;
            }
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
            let gamepad_known = ui.get_gamepad_connected();
            let capturing_pad = !ui.get_capturing_action().is_empty()
                && ui.get_capturing_target() == "pad";
            let clock_due = last_clock_at.elapsed() >= Duration::from_secs(1);
            if ui.get_current_page() != "playing"
                || ui.get_pause_open()
                || ui.get_app_exit_confirm_open()
            {
                if gamepad_known || capturing_pad || clock_due {
                    let mut rt = runtime.borrow_mut();
                    if ui.get_current_page() == "settings" && capturing_pad {
                        if let Some(code) = rt.input.poll_captured_gamepad_button() {
                            drop(rt);
                            ui.invoke_capture_pad_button(code.into());
                        }
                    } else if gamepad_known || rt.input.has_gamepad() {
                        let actions: Vec<&'static str> = rt.input.ui_gamepad_actions();
                        drop(rt);
                        for action in actions {
                            ui.invoke_ui_action(action.into());
                        }
                    }
                }
            }
            let auto_cycle = *AUTO_CYCLE_ENABLED
                .get_or_init(|| std::env::var("RETROBOX_UI_AUTO_CYCLE").as_deref() == Ok("1"));
            if auto_cycle && last_auto_cycle_at.elapsed() >= Duration::from_secs(5) {
                last_auto_cycle_at = std::time::Instant::now();
                let next = match ui.get_current_page().as_str() {
                    "home" => "library",
                    "library" => "favorites",
                    "favorites" => "settings",
                    _ => "home",
                };
                eprintln!("[nav-timing] auto-cycle -> {next}");
                ui.invoke_navigate(next.into());
            }
            if clock_due {
                last_clock_at = std::time::Instant::now();
                ui.set_clock_text(now_hhmm().into());
                ui.set_now_unix(now_unix());
                let rt = runtime.borrow();
                ui.set_gamepad_connected(rt.input.has_gamepad());
                ui.set_gamepad_name(rt.input.gamepad_name().unwrap_or_default().into());
            }
            if ui.get_pairing_status() == "waiting"
                && last_pairing_at.elapsed() >= Duration::from_millis(250)
            {
                last_pairing_at = std::time::Instant::now();
                if let Some(deadline) = *pairing_deadline.lock().unwrap() {
                    let left = deadline
                        .saturating_duration_since(std::time::Instant::now())
                        .as_secs() as i32;
                    if ui.get_pairing_seconds_left() != left {
                        ui.set_pairing_seconds_left(left);
                    }
                }
            }
            if last_metadata_at.elapsed() >= Duration::from_millis(190)
                && !metadata_active.load(Ordering::SeqCst)
                && !REFRESH_IN_FLIGHT.load(Ordering::SeqCst)
            {
                last_metadata_at = std::time::Instant::now();
                let results = metadata_queue.drain_batch(12);
                if !results.is_empty() {
                    let (library, active, dirty_flag, batch_counter, m_queue) = (
                        library.clone(),
                        metadata_active.clone(),
                        Arc::clone(&library_save_dirty),
                        Arc::clone(&metadata_dirty_batches),
                        metadata_queue.clone(),
                    );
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
                            let saved = if changes.is_empty() {
                                true
                            } else {
                                let count = batch_counter.fetch_add(1, Ordering::AcqRel) + 1;
                                if count >= 16 || !m_queue.has_pending() {
                                    batch_counter.store(0, Ordering::Release);
                                    dirty_flag.store(false, Ordering::Release);
                                    library.lock().unwrap().save().is_ok()
                                } else {
                                    dirty_flag.store(true, Ordering::Release);
                                    true
                                }
                            };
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
                } else if !metadata_queue.has_pending()
                    && library_save_dirty.swap(false, Ordering::AcqRel)
                {
                    metadata_dirty_batches.store(0, Ordering::Release);
                    let library = library.clone();
                    let active = metadata_active.clone();
                    active.store(true, Ordering::SeqCst);
                    io.run(
                        move || library.lock().unwrap().save().is_ok(),
                        move |ui, _, saved| {
                            active.store(false, Ordering::SeqCst);
                            if !saved {
                                show_load_error(ui, "封面索引保存失败 / Index write failed");
                            }
                        },
                    );
                }
            }
            if ui.get_current_page() == "playing"
                && !ui.get_pause_open()
                && !ui.get_app_exit_confirm_open()
                && !ui.get_busy()
            {
                let mut rt = runtime.borrow_mut();
                rt.ensure_sim();
                let delivered = rt.tick_delivered().ok().flatten();
                let pause = rt.input.take_pause_request();
                let worker_count_ticks = rt.sim_tick_count().is_none();
                if delivered.is_some() && worker_count_ticks {
                    perf_delivered += 1;
                }
                match delivered {
                    Some(retrobox_emulator::runtime::DeliveredFrame::Rgba(rgba, w, h)) => {
                        rt.pending_io_surface = None;
                        rt.pending_picture = Some((rgba, w, h));
                    }
                    Some(retrobox_emulator::runtime::DeliveredFrame::NativeIOSurface {
                        surface_id,
                        width,
                        height,
                        lease,
                    }) => {
                        rt.pending_picture = None;
                        rt.pending_io_surface = Some((surface_id, width, height, lease));
                    }
                    None => {}
                }
                drop(rt);
                if pause {
                    ui.invoke_toggle_pause();
                }
            }
            if ui.get_current_page() == "playing" && !ui.get_busy() {
                let worker_lost = {
                    let rt = runtime.borrow();
                    rt.take_worker_lost().map(|reason| {
                        (reason, rt.platform.clone(), rt.supports_save_state())
                    })
                };
                if let Some((reason, platform, can_save_state)) = worker_lost {
                    let display_name = platforms::display_for(&platform);
                    eprintln!("{display_name} worker stopped: {reason}");
                    let detail: String = reason
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(160)
                        .collect();
                    let en = ui.get_is_english();
                    session.leave(&ui, &runtime, false);
                    let msg = match (en, can_save_state, detail.is_empty()) {
                        (true, true, false) => format!(
                            "{display_name} core stopped unexpectedly ({detail}). Existing save states preserved."
                        ),
                        (true, true, true) => format!(
                            "{display_name} core became unresponsive or exited unexpectedly. Existing save states preserved."
                        ),
                        (true, false, false) => format!(
                            "{display_name} core stopped unexpectedly ({detail})."
                        ),
                        (true, false, true) => format!(
                            "{display_name} core became unresponsive or exited unexpectedly."
                        ),
                        (false, true, false) => format!(
                            "{display_name} 核心异常退出（{detail}），原有即时存档保留"
                        ),
                        (false, true, true) => format!(
                            "{display_name} 核心无响应或已意外退出，原有即时存档保留"
                        ),
                        (false, false, false) => format!(
                            "{display_name} 核心异常退出（{detail}）"
                        ),
                        (false, false, true) => format!(
                            "{display_name} 核心无响应或已意外退出"
                        ),
                    };
                    show_load_error(&ui, &msg);
                }
            }
            display.borrow_mut().update(&ui, &mut runtime.borrow_mut());
            let playing_unpaused = ui.get_current_page() == "playing"
                && !ui.get_pause_open()
                && !ui.get_app_exit_confirm_open()
                && !ui.get_busy();
            let active_ui = ui.get_gamepad_connected()
                || capturing_pad
                || ui.get_pairing_status() == "waiting"
                || !notice.0.is_empty()
                || !notice.1.is_empty()
                || metadata_active.load(Ordering::Acquire)
                || metadata_queue.has_pending()
                || library_save_dirty.load(Ordering::Acquire)
                || ui.get_scan_active()
                || auto_cycle;
            let (desired_interval_ms, continuous_vsync) = if playing_unpaused {
                let disp = display.borrow();
                (disp.desired_tick_interval_ms(), disp.wants_continuous_vsync())
            } else {
                (compute_loop_interval_ms(false, 16, active_ui), false)
            };
            vsync_active.store(continuous_vsync, Ordering::Release);
            if continuous_vsync {
                ui.window().request_redraw();
            }
            if desired_interval_ms != current_interval_ms {
                current_interval_ms = desired_interval_ms;
                if let Some(t) = timer_weak.upgrade() {
                    t.set_interval(Duration::from_millis(desired_interval_ms));
                }
            }
            if runtime.borrow().core_lost()
                && ui.get_current_page() == "playing"
                && !ui.get_pause_open()
                && !ui.get_busy()
            {
                ui.set_state_message("core-lost".into());
                ui.invoke_toggle_pause();
            }
            let active_session_key = {
                let rt = runtime.borrow();
                rt.has_game()
                    .then(|| format!("{}:{}", rt.platform, rt.active_game_id.as_deref().unwrap_or("")))
            };
            let reset_perf_hud_state = ui.get_current_page() != "playing"
                || !ui.get_perf_enabled()
                || active_session_key.is_none()
                || (perf_game_key.is_some() && perf_game_key != active_session_key);
            if reset_perf_hud_state {
                if perf_game_key.is_some() || perf_frames.is_some() || !perf_fps_window.is_empty() {
                    perf_game_key = None;
                    perf_frames = None;
                    perf_presented = None;
                    perf_fps_window.clear();
                    perf_shown.clear();
                    for item in perf_samples.iter_mut() {
                        *item = PerfSample {
                            ratio: 0.0,
                            interp_ratio: 0.0,
                            tone: 0,
                        };
                    }
                    for (idx, item) in perf_samples.iter().enumerate() {
                        perf_history_model.set_row_data(idx, item.clone());
                    }
                    clear_perf_hud(&ui);
                }
                perf_at = std::time::Instant::now();
                perf_cpu = process_cpu_seconds() + runtime.borrow().worker_cpu_seconds();
            } else if ui.get_current_page() == "playing"
                && !ui.get_pause_open()
                && !ui.get_app_exit_confirm_open()
                && !ui.get_busy()
            {
                let en = ui.get_is_english();
                let now = std::time::Instant::now();
                let elapsed = now.duration_since(perf_at).as_secs_f64();
                let (frames, core_fps, speed, info, cpu_total) = {
                    let rt = runtime.borrow();
                    let frames = rt.sim_tick_count().unwrap_or(perf_delivered);
                    let info = display.borrow().perf_info(&rt, en);
                    let cpu_total = process_cpu_seconds() + rt.worker_cpu_seconds();
                    (frames, rt.core_fps(), rt.speed().max(1), info, cpu_total)
                };
                if perf_game_key != active_session_key {
                    perf_game_key = active_session_key;
                }
                if info.render_res != "--" || ui.get_perf_render_res().as_str() != info.render_res {
                    ui.set_perf_render_res(info.render_res.clone().into());
                    ui.set_perf_upscale_res(info.upscale_res.clone().into());
                    ui.set_perf_sr_badge(info.sr_badge.clone().into());
                    ui.set_perf_sr_active(info.sr_active);
                    ui.set_perf_fg_active(info.fg_active);
                    ui.set_perf_renderer_badge(info.renderer_badge.clone().into());
                    ui.set_perf_speed_badge(format!("{speed}×").into());
                }
                if perf_frames.is_none() {
                    if ui.get_perf_fps_value().is_empty() {
                        ui.set_perf_fps_value("--".into());
                        ui.set_perf_fps_tone(0);
                        ui.set_perf_fps_meta("-- ms · --%".into());
                        ui.set_perf_interp_value(if en { "Off" } else { "未开启" }.into());
                        ui.set_perf_interp_meta(
                            if info.fg_active {
                                format!("{}× · {:.0}Hz", info.interp_factor, info.display_max_hz)
                            } else if en {
                                "Sampling...".into()
                            } else {
                                "采样中...".into()
                            }
                            .into(),
                        );
                    }
                    perf_frames = Some(frames);
                    perf_presented = Some(info.presented_frames);
                    perf_at = now;
                    perf_cpu = cpu_total;
                } else if elapsed >= 0.35 {
                    let prev = perf_frames.unwrap_or(frames);
                    let prev_pres = perf_presented.unwrap_or(info.presented_frames);
                    let cpu_now = cpu_total;
                    let fps = frames.saturating_sub(prev) as f64 / elapsed;
                    let out_fps = info.presented_frames.saturating_sub(prev_pres) as f64 / elapsed;
                    let cpu = ((cpu_now - perf_cpu) / elapsed * 100.0).max(0.0);
                    let nominal = core_fps.unwrap_or(60.0).max(1.0);
                    let pct = fps / nominal * 100.0;
                    let tone = if fps < 0.5 {
                        0
                    } else if pct >= 94.0 {
                        1
                    } else if pct >= 76.0 {
                        2
                    } else {
                        3
                    };
                    let fps_text = if fps > 0.0 {
                        format!("{fps:.1}")
                    } else {
                        "--".to_owned()
                    };
                    let fps_meta = if fps > 0.0 {
                        let ms = 1000.0 / fps;
                        if core_fps.is_some() {
                            format!("{ms:.1} ms · {pct:.0}%")
                        } else {
                            format!("{ms:.1} ms")
                        }
                    } else {
                        "-- ms · --%".to_owned()
                    };
                    let (interp_val, interp_meta) = if info.fg_active {
                        let shown_interp = out_fps;
                        let fg_tag = if info.fg_badge.is_empty() {
                            if en { "FG" } else { "插帧" }
                        } else {
                            info.fg_badge.as_str()
                        };
                        (
                            format!("{shown_interp:.1}"),
                            format!(
                                "{}× {} · {:.0}Hz",
                                info.interp_factor, fg_tag, info.display_max_hz
                            ),
                        )
                    } else if info.fg_throttled {
                        (
                            if en { "Throttled" } else { "高负载降档" }.to_owned(),
                            if out_fps >= 1.0 {
                                if en {
                                    format!("{out_fps:.1} FPS · Budget")
                                } else {
                                    format!("{out_fps:.1} FPS · 预算保护")
                                }
                            } else if en {
                                "Budget cap".to_owned()
                            } else {
                                "预算保护降档".to_owned()
                            },
                        )
                    } else {
                        (
                            if en { "Off" } else { "未开启" }.to_owned(),
                            if out_fps >= 1.0 {
                                if en {
                                    format!("{out_fps:.1} FPS out")
                                } else {
                                    format!("{out_fps:.1} FPS 直出")
                                }
                            } else if en {
                                "Static dedup".to_owned()
                            } else {
                                "静态帧复用".to_owned()
                            },
                        )
                    };
                    let cpu_text = if info.thermal_throttled {
                        if en {
                            format!("CPU {cpu:.0}% · Warm")
                        } else {
                            format!("CPU {cpu:.0}% · 温控")
                        }
                    } else {
                        format!("CPU {cpu:.0}%")
                    };
                    if fps > 0.1 {
                        if perf_fps_window.len() >= PERF_HISTORY_LEN {
                            perf_fps_window.pop_front();
                        }
                        perf_fps_window.push_back(fps);
                    }
                    let chart_summary = if perf_fps_window.is_empty() {
                        String::new()
                    } else {
                        let min_v = perf_fps_window.iter().copied().fold(f64::INFINITY, f64::min);
                        let max_v = perf_fps_window.iter().copied().fold(0.0f64, f64::max);
                        let avg_v = perf_fps_window.iter().sum::<f64>() / perf_fps_window.len() as f64;
                        if en {
                            format!("Min {min_v:.0} · Avg {avg_v:.0} · Max {max_v:.0}")
                        } else {
                            format!("最低 {min_v:.0} · 均 {avg_v:.0} · 最高 {max_v:.0}")
                        }
                    };
                    let scale_ceil = if info.fg_active {
                        (nominal * (info.interp_factor.max(2) as f64) * 1.12).max(nominal * 2.15)
                    } else {
                        let max_seen = perf_fps_window.iter().copied().fold(nominal, f64::max);
                        (max_seen * 1.12).max(nominal * 1.38)
                    };
                    let target_ratio = (nominal / scale_ceil).clamp(0.15, 0.92) as f32;
                    let sample = PerfSample {
                        ratio: (fps / scale_ceil).clamp(0.0, 1.0) as f32,
                        interp_ratio: if info.fg_active {
                            (out_fps / scale_ceil).clamp(0.0, 1.0) as f32
                        } else {
                            0.0
                        },
                        tone,
                    };
                    if perf_samples.len() >= PERF_HISTORY_LEN {
                        perf_samples.pop_front();
                    }
                    perf_samples.push_back(sample);
                    for (idx, item) in perf_samples.iter().enumerate() {
                        perf_history_model.set_row_data(idx, item.clone());
                    }

                    ui.set_perf_fg_active(info.fg_active);
                    ui.set_perf_fps_tone(tone);
                    ui.set_perf_fps_value(fps_text.into());
                    ui.set_perf_fps_meta(fps_meta.into());
                    ui.set_perf_interp_value(interp_val.into());
                    ui.set_perf_interp_meta(interp_meta.into());
                    ui.set_perf_render_res(info.render_res.clone().into());
                    ui.set_perf_upscale_res(info.upscale_res.clone().into());
                    ui.set_perf_sr_badge(info.sr_badge.clone().into());
                    ui.set_perf_sr_active(info.sr_active);
                    ui.set_perf_cpu_text(cpu_text.into());
                    ui.set_perf_speed_badge(format!("{speed}×").into());
                    ui.set_perf_renderer_badge(info.renderer_badge.into());
                    ui.set_perf_chart_summary(chart_summary.into());
                    ui.set_perf_target_ratio(target_ratio);

                    let mut text = if fps > 0.0 {
                        format!("{fps:.1} FPS · {:.1} ms · {} · {}", 1000.0 / fps, info.render_res, info.upscale_res)
                    } else {
                        "0 FPS · -- ms".to_owned()
                    };
                    if info.fg_active {
                        text.push_str(&format!(" · FG {:.1}", out_fps));
                    }
                    if text != perf_shown {
                        perf_shown = text.clone();
                        ui.set_perf_text(text.into());
                    }
                    perf_frames = Some(frames);
                    perf_presented = Some(info.presented_frames);
                    perf_at = now;
                    perf_cpu = cpu_now;
                }
            } else {
                // 暂停、退出确认或繁忙态仅重新锚定采样窗口，不擦除历史柱状趋势图。
                perf_at = std::time::Instant::now();
                perf_frames = None;
                perf_presented = None;
                perf_cpu = process_cpu_seconds() + runtime.borrow().worker_cpu_seconds();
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
    publish_key_bindings(&ui, &initial_prefs);
    {
        let mut rt = runtime.borrow_mut();
        rt.audio.set_volume(initial_prefs.volume);
        rt.audio.set_muted(initial_prefs.muted);
        rt.input.set_deadzone(initial_prefs.analog_deadzone);
        sync_input_runtime(&mut rt, &initial_prefs);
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
        let url_cfg = initial_prefs.metadata_url.clone();
        let mode_bg = cover_mode.clone();
        let reconfigure_needed =
            mode_bg != "auto" && env::var("RETROBOX_METADATA_URL").is_err();
        let _ = std::thread::Builder::new()
            .name("retrobox-startup-warm".to_owned())
            .spawn(move || {
                let cores = retrobox_platform::cores::inspect_cores();
                let _ = weak_startup.upgrade_in_event_loop(move |ui| {
                    apply_core_report(&ui, &cores);
                });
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
    refresh_backups_into_ui(&ui, &engine);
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
    bind_software_updater(&ui, &runtime, &root, &prefs);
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
    let _ = ui.window().set_rendering_notifier(move |state, api| match state {
        slint::RenderingState::RenderingSetup => {
            if matches!(api, slint::GraphicsAPI::NativeOpenGL { .. }) {
                crate::macos_shell::on_gl_rendering_setup();
            }
        }
        slint::RenderingState::BeforeRendering => {
            crate::macos_shell::flush_pending_iosurface_blit();
        }
        slint::RenderingState::AfterRendering => {
            if notifier_vsync.load(Ordering::Acquire) {
                if let Some(ui) = notifier_ui.upgrade() {
                    ui.window().request_redraw();
                }
            }
        }
        slint::RenderingState::RenderingTeardown => {
            crate::macos_shell::on_gl_rendering_teardown();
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

#[derive(Default)]
struct UpdaterCoordinator {
    in_flight: bool,
    available: Option<crate::updater::UpdateAvailable>,
    staged_package: Option<PathBuf>,
}

fn bind_software_updater(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    root: &Path,
    prefs: &Arc<Mutex<AppPrefs>>,
) {
    use std::sync::atomic::AtomicBool;
    let state = Arc::new(Mutex::new(UpdaterCoordinator::default()));
    let cancel = Arc::new(AtomicBool::new(false));

    ui.on_cancel_update_download({
        let ui_handle = ui.as_weak();
        let cancel = Arc::clone(&cancel);
        move || {
            cancel.store(true, Ordering::Release);
            if let Some(ui) = ui_handle.upgrade() {
                let en = ui.get_is_english();
                ui.set_update_status_text(
                    if en {
                        "Cancelling download..."
                    } else {
                        "正在取消下载..."
                    }
                    .into(),
                );
            }
        }
    });

    ui.on_skip_update_version({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let ver = ui.get_update_latest_version().to_string();
            if ver.trim().is_empty() {
                return;
            }
            {
                let mut g = prefs.lock().unwrap();
                g.skipped_update_version = ver.clone();
                g.save_async(root.clone());
            }
            if let Ok(mut s) = state.lock() {
                if !s.in_flight {
                    s.available = None;
                    s.staged_package = None;
                }
            }
            let en = ui.get_is_english();
            ui.set_update_skipped_version(ver.clone().into());
            ui.set_update_state("idle".into());
            ui.set_update_progress(0);
            ui.set_update_latest_version("".into());
            ui.set_update_notes("".into());
            ui.set_update_status_text(
                if en {
                    format!("Skipped v{ver}; press Check anytime to inspect manually")
                } else {
                    format!("已跳过 v{ver}；随时点击“检查更新”可重新拉取")
                }
                .into(),
            );
        }
    });

    ui.on_toggle_auto_check_updates({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let next = !ui.get_update_auto_check();
            ui.set_update_auto_check(next);
            let mut g = prefs.lock().unwrap();
            g.auto_check_updates = next;
            g.save_async(root.clone());
        }
    });

    ui.on_save_update_mirror({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |raw_url| {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let trimmed = raw_url.trim().to_owned();
            let en = ui.get_is_english();
            let allow_http = env::var("RETROBOX_UPDATE_ALLOW_HTTP").as_deref() == Ok("1");
            if !trimmed.is_empty() {
                if let Err(err) = crate::updater::validate_transport_url(&trimmed, allow_http) {
                    ui.set_update_state("error".into());
                    ui.set_update_status_text(
                        if en {
                            format!("Invalid mirror URL: {err}")
                        } else {
                            format!("镜像地址无效：{err}")
                        }
                        .into(),
                    );
                    return;
                }
            }
            ui.set_update_mirror_url(trimmed.clone().into());
            {
                let mut g = prefs.lock().unwrap();
                g.update_mirror_url = trimmed.clone();
                g.save_async(root.clone());
            }
            ui.set_update_status_text(
                if trimmed.is_empty() {
                    if en {
                        "Using official GitHub Releases mirror"
                    } else {
                        "已恢复默认 GitHub Releases 官方更新源"
                    }
                } else if en {
                    "Saved custom HTTPS update mirror"
                } else {
                    "已保存自定义 HTTPS 更新镜像源"
                }
                .into(),
            );
        }
    });

    ui.on_cycle_update_channel({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let root = root.to_path_buf();
        move |_delta| {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let current = crate::updater::UpdateChannel::parse(ui.get_update_channel().as_str());
            let next = current.toggle();
            ui.set_update_channel(next.as_str().into());
            if let Ok(mut s) = state.lock() {
                if !s.in_flight {
                    s.available = None;
                    s.staged_package = None;
                    ui.set_update_state("idle".into());
                    ui.set_update_status_text("".into());
                    ui.set_update_progress(0);
                    ui.set_update_latest_version("".into());
                }
            }
            let mut guard = prefs.lock().unwrap();
            guard.update_channel = next.as_str().to_owned();
            guard.save_async(root.clone());
        }
    });

    ui.on_check_or_apply_update({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let cancel = Arc::clone(&cancel);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let en = ui.get_is_english();
            let ui_state = ui.get_update_state().to_string();

            if ui_state == "ready" {
                if runtime.borrow().has_game() {
                    ui.set_update_status_text(
                        if en {
                            "Exit the current game before installing the update"
                        } else {
                            "更新包已验签就绪，请先退出当前游戏后再安装重启"
                        }
                        .into(),
                    );
                    return;
                }
                let (avail, pkg) = {
                    let mut guard = state.lock().unwrap();
                    if guard.in_flight {
                        return;
                    }
                    let Some(avail) = guard.available.clone() else {
                        return;
                    };
                    let Some(pkg) = guard.staged_package.clone() else {
                        return;
                    };
                    guard.in_flight = true;
                    (avail, pkg)
                };
                ui.set_update_state("checking".into());
                ui.set_update_status_text(
                    if en {
                        "Installing verified update..."
                    } else {
                        "正在应用已验签更新..."
                    }
                    .into(),
                );
                let weak = ui_handle.clone();
                let state_done = Arc::clone(&state);
                let data_dir = root.clone();
                let _ = std::thread::Builder::new()
                    .name("retrobox-updater-apply".into())
                    .spawn(move || {
                        let exe = env::current_exe().ok();
                        let res = crate::updater::apply_staged_package(
                            &data_dir,
                            &avail,
                            &pkg,
                            exe.as_deref(),
                        )
                        .and_then(|report| {
                            crate::updater::spawn_relaunch_or_helper(&report, exe.as_deref())
                        });
                        if let Ok(mut guard) = state_done.lock() {
                            guard.in_flight = false;
                        }
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            let en = ui.get_is_english();
                            match res {
                                Ok(()) => {
                                    let _ = slint::quit_event_loop();
                                }
                                Err(err) => {
                                    ui.set_update_state("error".into());
                                    ui.set_update_status_text(
                                        if en {
                                            format!("Install rolled back cleanly: {err}")
                                        } else {
                                            format!("安装已安全回滚：{err}")
                                        }
                                        .into(),
                                    );
                                }
                            }
                        });
                    });
                return;
            }

            if ui_state == "available" {
                let avail = {
                    let mut guard = state.lock().unwrap();
                    if guard.in_flight {
                        return;
                    }
                    let Some(avail) = guard.available.clone() else {
                        return;
                    };
                    guard.in_flight = true;
                    avail
                };
                cancel.store(false, std::sync::atomic::Ordering::Release);
                ui.set_update_state("downloading".into());
                ui.set_update_progress(0);
                ui.set_update_status_text(
                    if en {
                        format!("Downloading v{}...", avail.manifest.version)
                    } else {
                        format!("正在下载 v{}...", avail.manifest.version)
                    }
                    .into(),
                );
                let weak = ui_handle.clone();
                let state_done = Arc::clone(&state);
                let cancel_flag = Arc::clone(&cancel);
                let data_dir = root.clone();
                let allow_http = env::var("RETROBOX_UPDATE_ALLOW_HTTP").as_deref() == Ok("1");
                let _ = std::thread::Builder::new()
                    .name("retrobox-updater-dl".into())
                    .spawn(move || {
                        let weak_prog = weak.clone();
                        let version = avail.manifest.version.clone();
                        let ver_for_cb = version.clone();
                        let res = crate::updater::download_and_verify_artifact(
                            &data_dir,
                            &version,
                            &avail.artifact,
                            &cancel_flag,
                            allow_http,
                            move |got, total| {
                                let pct = if total > 0 {
                                    ((got.saturating_mul(100)) / total).min(100) as i32
                                } else {
                                    0
                                };
                                let got_mb = got as f64 / (1024.0 * 1024.0);
                                let tot_mb = total as f64 / (1024.0 * 1024.0);
                                let ver = ver_for_cb.clone();
                                let _ = weak_prog.upgrade_in_event_loop(move |ui| {
                                    let en = ui.get_is_english();
                                    ui.set_update_progress(pct);
                                    ui.set_update_status_text(
                                        if en {
                                            format!(
                                                "Downloading v{ver} · {pct}% ({got_mb:.1}/{tot_mb:.1} MB)"
                                            )
                                        } else {
                                            format!(
                                                "正在下载 v{ver} · {pct}% ({got_mb:.1}/{tot_mb:.1} MB)"
                                            )
                                        }
                                        .into(),
                                    );
                                });
                            },
                        );
                        let mut pkg_ok = None;
                        if let Ok(ref p) = res {
                            pkg_ok = Some(p.clone());
                        }
                        if let Ok(mut guard) = state_done.lock() {
                            guard.in_flight = false;
                            guard.staged_package = pkg_ok;
                        }
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            let en = ui.get_is_english();
                            match res {
                                Ok(_) => {
                                    ui.set_update_state("ready".into());
                                    ui.set_update_progress(100);
                                    ui.set_update_status_text(
                                        if en {
                                            "Verified SHA-256 · Ready to install and relaunch"
                                        } else {
                                            "SHA-256 校验通过 · 点击安装重启即可升级"
                                        }
                                        .into(),
                                    );
                                }
                                Err(err) => {
                                    if matches!(err, crate::updater::UpdateError::Cancelled) {
                                        ui.set_update_state("available".into());
                                        ui.set_update_progress(0);
                                        ui.set_update_status_text(
                                            if en {
                                                "Download cancelled (partial file kept for resume)"
                                            } else {
                                                "已取消下载（已保留断点分片，可稍后继续）"
                                            }
                                            .into(),
                                        );
                                    } else {
                                        ui.set_update_state("error".into());
                                        ui.set_update_progress(0);
                                        ui.set_update_status_text(err.to_string().into());
                                    }
                                }
                            }
                        });
                    });
                return;
            }

            // 检查最新 release-v1.json 清单并校验证书签名
            {
                let mut guard = state.lock().unwrap();
                if guard.in_flight {
                    return;
                }
                guard.in_flight = true;
                guard.available = None;
                guard.staged_package = None;
            }
            let (channel, mirror) = {
                let g = prefs.lock().unwrap();
                (
                    crate::updater::UpdateChannel::parse(&g.update_channel),
                    g.update_mirror_url.clone(),
                )
            };
            ui.set_update_state("checking".into());
            ui.set_update_progress(0);
            ui.set_update_status_text(
                if en {
                    "Checking GitHub Releases..."
                } else {
                    "正在连接 GitHub Releases 检查更新..."
                }
                .into(),
            );
            let weak = ui_handle.clone();
            let state_done = Arc::clone(&state);
            let allow_http = env::var("RETROBOX_UPDATE_ALLOW_HTTP").as_deref() == Ok("1");
            let _ = std::thread::Builder::new()
                .name("retrobox-updater-check".into())
                .spawn(move || {
                    let result = (|| -> Result<crate::updater::UpdateCheckOutcome, crate::updater::UpdateError> {
                        let url = crate::updater::manifest_url_for(channel, &mirror, allow_http)?;
                        let pubkey = crate::updater::default_pubkey_bytes()?;
                        let exe = env::current_exe().ok();
                        let appimage = env::var("APPIMAGE").ok();
                        let mode = crate::updater::detect_package_mode(
                            env::consts::OS,
                            exe.as_deref(),
                            appimage.as_deref(),
                        );
                        crate::updater::check_for_update_at(
                            &url,
                            crate::updater::CURRENT_APP_VERSION,
                            &pubkey,
                            env::consts::OS,
                            env::consts::ARCH,
                            mode,
                            allow_http,
                        )
                    })();
                    if let Ok(mut guard) = state_done.lock() {
                        guard.in_flight = false;
                        if let Ok(crate::updater::UpdateCheckOutcome::Available(ref avail)) = result {
                            guard.available = Some(avail.clone());
                        }
                    }
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        let en = ui.get_is_english();
                        match result {
                            Ok(crate::updater::UpdateCheckOutcome::UpToDate { current, .. }) => {
                                ui.set_update_state("up-to-date".into());
                                ui.set_update_latest_version(current.clone().into());
                                ui.set_update_status_text(
                                    if en {
                                        format!("Already on latest version (v{current})")
                                    } else {
                                        format!("已是最新版本 (v{current})")
                                    }
                                    .into(),
                                );
                            }
                            Ok(crate::updater::UpdateCheckOutcome::Available(avail)) => {
                                let v = avail.manifest.version.clone();
                                let note = if en {
                                    avail.manifest.notes_en.clone()
                                } else {
                                    avail.manifest.notes_zh.clone()
                                };
                                ui.set_update_state("available".into());
                                ui.set_update_latest_version(v.clone().into());
                                ui.set_update_notes(note.trim().into());
                                ui.set_update_status_text(
                                    if note.trim().is_empty() {
                                        if en {
                                            format!("New release v{v} available")
                                        } else {
                                            format!("发现新版本 v{v}，可立即下载")
                                        }
                                    } else {
                                        format!("v{v} · {}", note.trim())
                                    }
                                    .into(),
                                );
                            }
                            Err(err) => {
                                ui.set_update_state("error".into());
                                ui.set_update_notes("".into());
                                ui.set_update_status_text(err.to_string().into());
                            }
                        }
                    });
                });
        }
    });

    // 启动后 3 秒静默后台检查更新（尊重 auto_check_updates、跳过版本与离线静默不报错）
    if env::var("RETROBOX_NO_AUTO_UPDATE").as_deref() != Ok("1") {
        let weak = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let state_bg = Arc::clone(&state);
        let allow_http = env::var("RETROBOX_UPDATE_ALLOW_HTTP").as_deref() == Ok("1");
        let _ = std::thread::Builder::new()
            .name("retrobox-updater-autocheck".into())
            .spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                let (auto_on, channel, mirror, skipped) = {
                    let g = prefs.lock().unwrap();
                    (
                        g.auto_check_updates,
                        crate::updater::UpdateChannel::parse(&g.update_channel),
                        g.update_mirror_url.clone(),
                        g.skipped_update_version.clone(),
                    )
                };
                if !auto_on {
                    return;
                }
                let Ok(pubkey) = crate::updater::default_pubkey_bytes() else {
                    return;
                };
                let Ok(url) = crate::updater::manifest_url_for(channel, &mirror, allow_http) else {
                    return;
                };
                let exe = env::current_exe().ok();
                let appimage = env::var("APPIMAGE").ok();
                let mode = crate::updater::detect_package_mode(
                    env::consts::OS,
                    exe.as_deref(),
                    appimage.as_deref(),
                );
                let Ok(crate::updater::UpdateCheckOutcome::Available(avail)) =
                    crate::updater::check_for_update_at(
                        &url,
                        crate::updater::CURRENT_APP_VERSION,
                        &pubkey,
                        env::consts::OS,
                        env::consts::ARCH,
                        mode,
                        allow_http,
                    )
                else {
                    return;
                };
                if !skipped.is_empty() && avail.manifest.version == skipped {
                    return;
                }
                if let Ok(mut guard) = state_bg.lock() {
                    if guard.in_flight || guard.available.is_some() {
                        return;
                    }
                    guard.available = Some(avail.clone());
                }
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    if ui.get_update_state() != "idle" {
                        return;
                    }
                    let en = ui.get_is_english();
                    let v = avail.manifest.version.clone();
                    let note = if en {
                        avail.manifest.notes_en.clone()
                    } else {
                        avail.manifest.notes_zh.clone()
                    };
                    ui.set_update_state("available".into());
                    ui.set_update_latest_version(v.clone().into());
                    ui.set_update_notes(note.trim().into());
                    ui.set_update_status_text(
                        if note.trim().is_empty() {
                            if en {
                                format!("New release v{v} available")
                            } else {
                                format!("发现新版本 v{v}，可立即下载")
                            }
                        } else {
                            format!("v{v} · {}", note.trim())
                        }
                        .into(),
                    );
                });
            });
    }
}

#[cfg(test)]
mod batch3a_tests {
    use super::{compute_loop_interval_ms, core_option_category, map_stylus_coords};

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
            map_stylus_coords("nds", None, -0.1, 0.4),
            None
        );
    }
}
