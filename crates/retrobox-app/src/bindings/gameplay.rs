//! 游玩中手势/虚拟按键、存档槽操作、暂停快捷控制与核心选项过滤调整。

use super::*;

pub(crate) fn core_option_category(key: &str) -> &'static str {
    if key.starts_with("cemu_zgp_") {
        return "packs";
    }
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

/// 3DS 主/副屏快捷切换预设顺序（结合 `citra_layout_option` 与 `citra_swap_screen`）。
const CITRA_SCREEN_PRESETS: [(&str, &str); 5] = [
    ("Default Top-Bottom Screen", "Top"),
    ("Large Screen, Small Screen", "Top"),
    ("Single Screen Only", "Top"),
    ("Single Screen Only", "Bottom"),
    ("Side by Side", "Top"),
];

/// 将 3DS `(citra_layout_option, citra_swap_screen)` 格式化为紧凑快捷切换角标文案。
pub(crate) fn format_3ds_screen_mode(layout: &str, swap: &str, en: bool) -> String {
    let l = layout.trim().to_ascii_lowercase();
    let bottom = swap.trim().eq_ignore_ascii_case("bottom");
    if l.contains("single") {
        if bottom {
            if en { "Bottom" } else { "副屏 (下)" }.to_owned()
        } else {
            if en { "Top" } else { "主屏 (上)" }.to_owned()
        }
    } else if l.contains("large") {
        if bottom {
            if en { "Lg Bot" } else { "大下小上" }.to_owned()
        } else {
            if en { "Lg Top" } else { "大上小下" }.to_owned()
        }
    } else if l.contains("side") {
        if bottom {
            if en { "Side R" } else { "右左双屏" }.to_owned()
        } else {
            if en { "Side" } else { "左右双屏" }.to_owned()
        }
    } else if bottom {
        if en { "Bot/Top" } else { "下上双屏" }.to_owned()
    } else {
        if en { "Top/Bot" } else { "上下双屏" }.to_owned()
    }
}

/// 计算 3DS 一键切换的下一个 `(citra_layout_option, citra_swap_screen)` 组合。
pub(crate) fn next_3ds_screen_preset(layout: &str, swap: &str) -> (&'static str, &'static str) {
    let exact = CITRA_SCREEN_PRESETS.iter().position(|(l, s)| {
        l.eq_ignore_ascii_case(layout.trim()) && s.eq_ignore_ascii_case(swap.trim())
    });
    let idx = exact.or_else(|| {
        CITRA_SCREEN_PRESETS
            .iter()
            .position(|(l, _)| l.eq_ignore_ascii_case(layout.trim()))
    });
    match idx {
        Some(i) => CITRA_SCREEN_PRESETS[(i + 1) % CITRA_SCREEN_PRESETS.len()],
        None => CITRA_SCREEN_PRESETS[0],
    }
}

const NDS_LAYOUT: &str = "melonds_screen_layout";
const NDS_PRESETS: [(&str, &str, &str); 5] = [
    ("Top/Bottom", "上下双屏", "Top/Bot"),
    ("Hybrid Top", "大上小下", "Lg Top"),
    ("Top Only", "主屏 (上)", "Top"),
    ("Bottom Only", "副屏 (下)", "Bottom"),
    ("Left/Right", "左右双屏", "Side"),
];

fn nds_layout(rt: &Runtime) -> Option<String> {
    match &rt.remote {
        Some(remote) => remote.cached_core_option_value(NDS_LAYOUT),
        None => retrobox_emulator::libretro::core_option_value(NDS_LAYOUT),
    }
}

fn nds_label(layout: &str, en: bool) -> &str {
    NDS_PRESETS.iter().chain([
        ("Bottom/Top", "下上双屏", "Bot/Top"),
        ("Hybrid Bottom", "大下小上", "Lg Bot"),
        ("Right/Left", "右左双屏", "Side R"),
    ].iter()).find(|(raw, _, _)| raw.eq_ignore_ascii_case(layout.trim()))
        .map(|(_, zh, english)| if en { *english } else { *zh }).unwrap_or(layout)
}

fn next_nds_layout(current: &str, choices: &[(String, String)]) -> Option<String> {
    let start = NDS_PRESETS.iter().position(|(raw, _, _)| raw.eq_ignore_ascii_case(current.trim()))
        .map_or(0, |i| i + 1);
    NDS_PRESETS.iter().cycle().skip(start).take(NDS_PRESETS.len())
        .find_map(|(raw, _, _)| choices.iter()
            .find(|(v, _)| v.eq_ignore_ascii_case(raw) && !v.eq_ignore_ascii_case(current))
            .map(|(v, _)| v.clone()))
}

fn nds_next_option(entries: &[retrobox_emulator::libretro::CoreOptionEntry]) -> Result<String, String> {
    entries.iter().find(|e| e.key == NDS_LAYOUT)
        .and_then(|e| next_nds_layout(&e.current_value, &e.values))
        .ok_or_else(|| "melonDS screen layout unavailable".to_owned())
}

fn finish_nds_switch(ui: &AppWindow, rt: &Runtime, result: Result<(), String>) {
    let en = ui.get_is_english();
    if let Err(error) = result {
        eprintln!("NDS screen switch: {error}");
        ui.set_toast(if en { "NDS screen switch failed" } else { "NDS 切屏失败" }.into());
        return;
    }
    let mode = screen_view_mode_label(rt, en);
    ui.set_screen_view_mode(mode.clone().into());
    ui.set_toast(if en { format!("NDS Screen: {mode}") } else { format!("NDS 主/副屏：{mode}") }.into());
}

/// 根据核心实际选项显示游玩顶栏与暂停菜单的当前布局。
pub(crate) fn screen_view_mode_label(rt: &Runtime, en: bool) -> String {
    match rt.platform.as_str() {
        "nds" => nds_label(nds_layout(rt).as_deref().unwrap_or("Top/Bottom"), en).to_owned(),
        "wiiu" => {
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
        "3ds" => {
            let entries = rt.core_option_entries();
            let layout = entries
                .iter()
                .find(|e| e.key == "citra_layout_option")
                .map(|e| e.current_value.as_str())
                .unwrap_or("Default Top-Bottom Screen");
            let swap = entries
                .iter()
                .find(|e| e.key == "citra_swap_screen")
                .map(|e| e.current_value.as_str())
                .unwrap_or("Top");
            format_3ds_screen_mode(layout, swap, en)
        }
        _ => String::new(),
    }
}

/// 纯 TV 或仅上屏时忽略触控。其余布局将整帧归一化坐标交给核心转换。
pub(crate) fn map_stylus_coords(
    platform: &str,
    screen_layout: Option<&str>,
    x: f32,
    y: f32,
) -> Option<(f32, f32)> {
    if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return None;
    }
    if platform == "wiiu" {
        if let Some(layout) = screen_layout {
            let v = layout.trim().to_ascii_lowercase();
            if (v.starts_with("tv") || v == "default screen")
                && !v.contains("both")
                && !v.contains("gamepad")
                && !v.contains("separated")
            {
                return None;
            }
        }
    } else if platform == "nds" && screen_layout.is_some_and(|v| v.eq_ignore_ascii_case("Top Only")) {
        return None;
    } else if platform == "3ds" {
        if let Some(layout) = screen_layout {
            if layout.eq_ignore_ascii_case("single:top") {
                return None;
            }
        }
    }
    Some((x, y))
}


pub(crate) fn publish_core_options(ui: &AppWindow, rt: &Runtime) {
    let en = ui.get_is_english();
    ui.set_screen_view_mode(screen_view_mode_label(rt, en).into());
    let entries = rt.core_option_entries();
    ui.set_core_options_total(entries.len() as i32);
    let query = ui.get_core_options_query().trim().to_ascii_lowercase();
    let category = ui.get_core_options_category();
    let rows: Vec<CoreOptionItem> = if category == "packs" {
        let empty = std::collections::HashMap::new();
        let paths = rt.remote.as_ref().map(|r| &r.graphic_pack_paths).unwrap_or(&empty);
        let expanded = ui.get_expanded_pack_groups().iter().collect::<Vec<_>>();
        pack_tree::rows(entries, paths, &expanded, &query, en)
    } else {
        entries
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
        .collect()
    };
    let len = rows.len() as i32;
    ui.set_core_options(ModelRc::new(VecModel::from(rows)));
    if len == 0 {
        ui.set_core_options_index(0);
    } else if ui.get_core_options_index() >= len {
        ui.set_core_options_index(len - 1);
    }
}


pub(super) fn bind_gameplay_actions(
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
        let display = Rc::clone(display);
        let runtime = Rc::clone(runtime);
        move |x, y, down| {
            let mut rt = runtime.borrow_mut();
            let layout = if rt.platform == "nds" {
                nds_layout(&rt)
            } else if rt.platform == "wiiu" {
                rt.core_option_entries()
                    .into_iter()
                    .find(|e| e.key == "cemu_screen_layout1")
                    .map(|e| e.current_value)
            } else if rt.platform == "3ds" {
                let entries = rt.core_option_entries();
                let l = entries
                    .iter()
                    .find(|e| e.key == "citra_layout_option")
                    .map(|e| e.current_value.as_str())
                    .unwrap_or("");
                let s = entries
                    .iter()
                    .find(|e| e.key == "citra_swap_screen")
                    .map(|e| e.current_value.as_str())
                    .unwrap_or("Top");
                if l.to_ascii_lowercase().contains("single") && !s.eq_ignore_ascii_case("bottom") {
                    Some("single:top".to_owned())
                } else {
                    None
                }
            } else {
                None
            };
            let mapped = display.borrow().stylus_uv(x, y)
                .and_then(|(u, v)| map_stylus_coords(&rt.platform, layout.as_deref(), u, v));
            match mapped {
                Some((mx, my)) => rt.input.touch(mx, my, down),
                None => rt.input.touch(-1.0, -1.0, false),
            }
        }
    });
    ui.on_virtual_input({
        let runtime = Rc::clone(runtime);
        let weak = ui.as_weak();
        move |bit, down| {
            if let Ok(bit) = u8::try_from(bit) {
                if bit == 12
                    && !down
                    && weak
                        .upgrade()
                        .is_some_and(|ui| ui.get_psv_rear_touch())
                {
                    // PSV 背部触控锁存开启时，释放虚拟 L2 键不得悄悄解除 bit 12 锁存状态。
                    return;
                }
                runtime.borrow_mut().input.set_virtual_button(bit, down);
            }
        }
    });
    ui.on_clear_controls({
        let runtime = Rc::clone(runtime);
        move || runtime.borrow_mut().clear_controls()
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
            let Some(ui) = weak.upgrade() else { return };
            let title = if ui.get_is_english() {
                "Open ROM File"
            } else {
                "选择单个游戏 ROM 文件"
            };
            let runtime = runtime.clone();
            let session = session.clone();
            let prefs = Arc::clone(&prefs);
            let store = store.clone();
            let root = root.clone();
            let pending_launch = Arc::clone(&pending_launch);
            pick_file_async(
                &ui,
                "Supported ROM",
                retrobox_domain::platform::SUPPORTED_EXTENSIONS,
                None,
                title,
                move |ui, path| {
                    launch_game_with_sync_check(
                        ui,
                        &runtime,
                        &session,
                        &prefs,
                        &store,
                        &root,
                        &pending_launch,
                        ui_io::LaunchSource::File(path),
                        -1,
                    );
                },
            );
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
                    let (id, is_lan, screen_mode, has_motion, r_tilt) = {
                        let rt = runtime.borrow();
                        let is_lan = rt.is_lan_match();
                        if !is_lan {
                            rt.audio.flush();
                            eprintln!(
                                "Paused {:?}, non-silent CPAL output frames: {}",
                                rt.active_game_id,
                                rt.audio.audible_frames()
                            );
                        }
                        (
                            (!is_lan).then(|| rt.active_game_id.clone()).flatten(),
                            is_lan,
                            screen_view_mode_label(&rt, ui.get_is_english()),
                            core_profile(&rt.platform).supports_motion
                                || rt.sensor_active_mask() != 0,
                            rt.input.is_right_stick_tilt_active(),
                        )
                    };
                    ui.set_screen_view_mode(screen_mode.into());
                    ui.set_core_has_motion(has_motion);
                    ui.set_right_stick_tilt_active(r_tilt);
                    if let Some(id) = id {
                        inspect_slots_into_ui(&ui, &session.engine, id);
                    }
                    let mut rt = runtime.borrow_mut();
                    rt.clear_controls();
                    if is_lan {
                        // LAN 对局期间开本地浮层仅抑制本地按键输入，绝不停止单端模拟器与音频时钟。
                        rt.input.clear_for_netplay_resume();
                    }
                    publish_connected_pads(&ui, &mut rt);
                    if !is_lan {
                        rt.stop_sim();
                        rt.audio.flush();
                    }
                } else {
                    ui.set_pause_input_open(false);
                    ui.set_capturing_action("".into());
                    let mut rt = runtime.borrow_mut();
                    rt.clear_controls();
                    if rt.is_lan_match() {
                        rt.input.clear_for_netplay_resume();
                    } else {
                        if rt.platform == "psv" && ui.get_psv_rear_touch() {
                            rt.input.set_virtual_button(12, true);
                        }
                        rt.start_sim();
                    }
                }
                if ui.get_state_message() != "core-lost" {
                    ui.set_state_message("".into());
                }
                ui.set_pause_open(opening);
            }
        }
    });

    ui.on_open_pause_input({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let mut rt = runtime.borrow_mut();
            if rt.platform.is_empty() {
                return;
            }
            ui.set_capturing_action("".into());
            ui.set_input_platform(rt.platform.clone().into());
            let guard = prefs.lock().unwrap();
            publish_key_bindings(&ui, &guard, Some(&rt));
            publish_connected_pads(&ui, &mut rt);
            ui.set_pause_input_open(true);
        }
    });

    ui.on_close_pause_input({
        let ui_handle = ui.as_weak();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_capturing_action("".into());
                ui.set_pause_input_open(false);
                ui.invoke_focus_home();
            }
        }
    });

    ui.on_toggle_right_stick_tilt({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let active = runtime.borrow_mut().input.toggle_right_stick_tilt();
            ui.set_right_stick_tilt_active(active);
            ui.set_toast(
                if ui.get_is_english() {
                    if active { "Right-stick motion tilt: ON" } else { "Right-stick motion tilt: OFF" }
                } else if active {
                    "已开启：右摇杆模拟体感倾斜"
                } else {
                    "已关闭：右摇杆恢复普通视角控制"
                }
                .into(),
            );
        }
    });

    ui.on_trigger_motion_shake({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        move || {
            runtime.borrow_mut().input.trigger_shake();
            if let Some(ui) = ui_handle.upgrade() {
                if ui.get_pause_open() || ui.get_pause_input_open() {
                    ui.set_toast(
                        if ui.get_is_english() {
                            "Triggered motion shake impulse"
                        } else {
                            "已发送体感摇一摇信号"
                        }
                        .into(),
                    );
                }
            }
        }
    });

    ui.on_recenter_motion({
        let runtime = Rc::clone(runtime);
        move || {
            runtime.borrow_mut().input.recenter_motion();
        }
    });

    ui.on_set_mouse_motion({
        let runtime = Rc::clone(runtime);
        move |x, y, active| {
            let mut rt = runtime.borrow_mut();
            if active {
                rt.input.set_mouse_tilt_pos(x, y);
            }
            rt.input.set_mouse_tilt_active(active);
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

    ui.on_toggle_screen_view({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let io = io.clone();
        move || {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            if runtime.borrow().platform == "nds" {
                let mut rt = runtime.borrow_mut();
                rt.cancel_touch();
                if let Some(remote) = rt.remote.clone() {
                    let session = Arc::downgrade(&remote);
                    io.run_core(
                        move || {
                            // Resolve on the serial core lane so rapid taps see the last completed change.
                            let next = nds_next_option(&remote.cached_core_options())?;
                            remote.set_core_option(NDS_LAYOUT, &next)
                        },
                        move |ui, rt, result| {
                            let rt = rt.borrow();
                            if rt.platform == "nds" && rt.remote.as_ref().is_some_and(|current|
                                session.ptr_eq(&Arc::downgrade(current))) {
                                finish_nds_switch(ui, &rt, result);
                            }
                        },
                    );
                } else {
                    let result = nds_next_option(&rt.core_option_entries())
                        .and_then(|next| retrobox_emulator::libretro::set_core_option(NDS_LAYOUT, &next));
                    finish_nds_switch(&ui, &rt, result);
                }
                return;
            }
            let rt = runtime.borrow();
            if rt.platform == "3ds" {
                let entries = rt.core_option_entries();
                let cur_layout = entries
                    .iter()
                    .find(|e| e.key == "citra_layout_option")
                    .map(|e| e.current_value.as_str())
                    .unwrap_or("Default Top-Bottom Screen");
                let cur_swap = entries
                    .iter()
                    .find(|e| e.key == "citra_swap_screen")
                    .map(|e| e.current_value.as_str())
                    .unwrap_or("Top");
                let (next_layout, next_swap) = next_3ds_screen_preset(cur_layout, cur_swap);
                let has_layout = entries.iter().any(|e| e.key == "citra_layout_option");
                let has_swap = entries.iter().any(|e| e.key == "citra_swap_screen");
                if !has_layout && !has_swap {
                    return;
                }
                if let Some(remote) = rt.remote.clone() {
                    io.run_core(
                        move || {
                            if has_layout {
                                remote.set_core_option("citra_layout_option", next_layout)?;
                            }
                            if has_swap {
                                remote.set_core_option("citra_swap_screen", next_swap)?;
                            }
                            Ok::<(), String>(())
                        },
                        move |ui, rt, res| {
                            if res.is_ok() {
                                let rt_ref = rt.borrow();
                                publish_core_options(ui, &rt_ref);
                                let mode = screen_view_mode_label(&rt_ref, ui.get_is_english());
                                ui.set_screen_view_mode(mode.clone().into());
                                ui.set_toast(
                                    if ui.get_is_english() {
                                        format!("3DS Screen: {mode}")
                                    } else {
                                        format!("3DS 主/副屏：{mode}")
                                    }
                                    .into(),
                                );
                            }
                        },
                    );
                } else {
                    if has_layout {
                        let _ = rt.set_core_option("citra_layout_option", next_layout);
                    }
                    if has_swap {
                        let _ = rt.set_core_option("citra_swap_screen", next_swap);
                    }
                    publish_core_options(&ui, &rt);
                    let mode = screen_view_mode_label(&rt, ui.get_is_english());
                    ui.set_screen_view_mode(mode.clone().into());
                    ui.set_toast(
                        if ui.get_is_english() {
                            format!("3DS Screen: {mode}")
                        } else {
                            format!("3DS 主/副屏：{mode}")
                        }
                        .into(),
                    );
                }
                return;
            }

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
                            let mode = screen_view_mode_label(&rt_ref, ui.get_is_english());
                            ui.set_screen_view_mode(mode.clone().into());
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
                let mode = screen_view_mode_label(&rt, ui.get_is_english());
                ui.set_screen_view_mode(mode.clone().into());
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
                if runtime.borrow().is_lan_match() {
                    ui.set_fast_forward(1);
                    return;
                }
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
            if rt.is_lan_match() {
                return;
            }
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
        let session = session.clone();
        let prefs = Arc::clone(prefs);
        move |game_id| {
            if let Some(ui) = ui_handle.upgrade() {
                let gid = game_id.to_string();
                inspect_slots_into_ui(&ui, &engine, gid.clone());
                super::wiiu_mods::refresh_detail_summary(&ui, &session, &prefs, &gid);
            }
        }
    });

    ui.on_delete_selected_slot({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let session = session.clone();
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            if runtime.borrow().is_lan_match() {
                return;
            }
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
                ui.set_expanded_pack_groups(ModelRc::default());
                let category = if ui.get_current_game_platform() == "WIIU" { "packs" } else { "all" };
                ui.set_core_options_category(category.into());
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
        use std::sync::atomic::{AtomicBool, Ordering};
        let busy = Arc::new(AtomicBool::new(false));
        move |key, delta| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let rt = runtime.borrow();
            if rt.is_lan_match() {
                return;
            }
            if key.starts_with("pack-group/") {
                if !ui.get_core_options_query().trim().is_empty() { return; }
                let mut groups = ui.get_expanded_pack_groups().iter().collect::<Vec<_>>();
                if let Some(i) = groups.iter().position(|g| g == &key) {
                    if delta > 0 { return; }
                    groups.remove(i);
                } else {
                    if delta < 0 { return; }
                    groups.push(key);
                }
                ui.set_expanded_pack_groups(ModelRc::new(VecModel::from(groups)));
                publish_core_options(&ui, &rt);
                return;
            }
            if key.starts_with("cemu_zgp_") {
                if let Some(remote) = rt.remote.clone() {
                    if busy.swap(true, Ordering::Relaxed) {
                        return;
                    }
                    let pending = busy.clone();
                    let game = rt.active_game_id.clone();
                    let key = key.to_string();
                    let k = key.clone();
                    let en = ui.get_is_english();
                    io.run_core(
                        move || {
                            let entry = remote.cached_core_options().into_iter()
                                .find(|e| e.key == k && !e.values.is_empty())
                                .ok_or_else(|| "Unknown pack".to_string())?;
                            let cur = entry.values.iter().position(|(v, _)| v == &entry.current_value)
                                .unwrap_or(0) as i32;
                            let idx = (cur + delta).rem_euclid(entry.values.len() as i32) as usize;
                            let value = entry.values[idx].0.clone();
                            remote.set_core_option(&k, &value)?;
                            Ok::<_, String>((entry.display_value_label(&value, en), value))
                        },
                        move |ui, rt, result| {
                            pending.store(false, Ordering::Relaxed);
                            if rt.borrow().active_game_id != game {
                                return;
                            }
                            let Ok((label, value)) = result else {
                                ui.set_toast(if en { "Could not save graphic pack" } else { "图形包设置保存失败" }.into());
                                return;
                            };
                            let model = ui.get_core_options();
                            if let Some((i, mut row)) = model.iter().enumerate().find(|(_, r)| r.key == key.as_str()) {
                                row.current_value = value.into();
                                row.current_label = label.into();
                                model.set_row_data(i, row);
                            }
                        },
                    );
                    return;
                }
            }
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
                if rt.is_lan_match() {
                    return;
                }
                if let Some(remote) = rt.remote.clone() {
                    io.run_core(
                        move || remote.reset_core_options(),
                        move |ui, rt, res| {
                            if res.is_err() {
                                ui.set_toast(if ui.get_is_english() { "Reset failed" } else { "恢复默认选项失败" }.into());
                            } else {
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
        let display = Rc::clone(display);
        let runtime = Rc::clone(runtime);
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let detail = ui.get_detail();
                ui.set_detail_open(false);
                ui.invoke_focus_home();
                ui.set_gfx_index(1);
                ui.set_gfx_open(true);
                display.borrow_mut().open_for_detail(
                    &ui,
                    &runtime.borrow(),
                    detail.platform.as_str(),
                    detail.game_id.as_str(),
                );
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
            let title = if ui.get_is_english() {
                "Select Custom Cover Image"
            } else {
                "选择自定义游戏封面"
            };
            let session = session.clone();
            pick_file_async(
                &ui,
                "Image",
                &["png", "jpg", "jpeg", "webp"],
                None,
                title,
                move |_ui, source| {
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
                if runtime.borrow().is_lan_match() {
                    ui.set_state_message("disabled".into());
                    return;
                }
                if let Some(remote) = runtime.borrow().remote.clone() {
                    ui.set_busy(true);
                    io.run_core(move || remote.restore(None), |ui, rt, result| {
                        ui.set_busy(false);
                        if result.is_ok() {
                            rt.borrow().bump_reset_epoch();
                            rt.borrow().audio.flush();
                            rt.borrow_mut().clear_controls();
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
                if ui.get_netplay_in_match() {
                    ui.invoke_netplay_leave_room();
                    return;
                }
                let (supported, lan_match) = {
                    let rt = runtime.borrow();
                    (rt.supports_save_state(), rt.is_lan_match())
                };
                if skip_save || !supported || lan_match {
                    session.leave(&ui, &runtime, false);
                } else {
                    session.save(&ui, &runtime.borrow(), true);
                }
            }
        }
    });
}

#[cfg(test)]
mod nds_tests {
    use super::*;

    #[test]
    fn quick_layouts_use_core_values_and_skip_missing_modes() {
        let mut choices: Vec<_> = NDS_PRESETS.iter()
            .map(|(v, _, _)| (v.to_string(), "localized".to_owned())).collect();
        choices.reverse();
        let mut current = "Top/Bottom".to_owned();
        for next in ["Hybrid Top", "Top Only", "Bottom Only", "Left/Right", "Top/Bottom"] {
            current = next_nds_layout(&current, &choices).unwrap();
            assert_eq!(current, next);
        }
        choices.retain(|(v, _)| !v.starts_with("Hybrid"));
        assert_eq!(next_nds_layout("Top/Bottom", &choices).as_deref(), Some("Top Only"));
        assert_eq!(next_nds_layout("Bottom/Top", &choices).as_deref(), Some("Top/Bottom"));
        assert_eq!(next_nds_layout("Top Only", &[]), None);
        assert_eq!(nds_label("Top Only", false), "主屏 (上)");
        assert_eq!(nds_label("Bottom Only", true), "Bottom");
        assert_eq!(nds_label("Hybrid Bottom", false), "大下小上");
    }

    #[test]
    fn nds_top_only_suppresses_stylus_without_rescaling_other_layouts() {
        assert_eq!(map_stylus_coords("nds", Some("Top Only"), 0.4, 0.8), None);
        for layout in ["Bottom Only", "Top/Bottom", "Left/Right", "Hybrid Top"] {
            assert_eq!(map_stylus_coords("nds", Some(layout), 0.4, 0.8), Some((0.4, 0.8)));
        }
    }
}
