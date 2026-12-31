//! 设置页导航、核心/BIOS 就绪同步与手柄/键盘自定义键位绑定。

use super::*;

#[doc(hidden)]
pub fn normalize_slint_key_name(raw: &str) -> Option<String> {
    let lower_word = raw.to_ascii_lowercase();
    if matches!(
        lower_word.as_str(),
        "up" | "down" | "left" | "right" | "enter" | "backspace" | "space" | "tab"
    ) {
        return Some(lower_word);
    }
    let mut chars = raw.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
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
    rt.input.set_deadzone(prefs.analog_deadzone);
    rt.input
        .set_scoped_bindings(prefs.scoped_keys_map(), prefs.scoped_pads_map());
    rt.input
        .set_port_assignments(prefs.port_pad_assignments.clone());
    rt.input.set_keyboard_port(prefs.keyboard_port);
    rt.input.set_ui_pad_scope(&prefs.ui_pad_scope);
    if !rt.platform.is_empty() {
        let profile = core_profile(&rt.platform);
        let cfg = prefs.scoped_inputs.get(&rt.platform);
        let mode = cfg
            .and_then(|c| c.motion_mode.as_deref())
            .map(MotionInputMode::from_str)
            .unwrap_or(MotionInputMode::MouseHotkey);
        let sens = cfg.and_then(|c| c.motion_sensitivity).unwrap_or(100) as f32 / 100.0;
        let kb_passthrough = cfg
            .and_then(|c| c.keyboard_passthrough)
            .unwrap_or(profile.default_keyboard_passthrough);
        rt.input.set_motion_mode(mode);
        rt.input.set_motion_sensitivity(sens);
        rt.input.set_keyboard_passthrough(kb_passthrough);
    }
}

fn scope_id(ui: &AppWindow) -> String {
    let raw = ui.get_input_platform();
    let s = raw.as_str().trim();
    if s.is_empty() || s == "all" || s == SCOPE_UI {
        SCOPE_UI.to_owned()
    } else if let Some(p) = platforms::profile_for(s) {
        p.id.to_owned()
    } else {
        SCOPE_UI.to_owned()
    }
}

fn apply_scoped_binding(
    bindings: &mut std::collections::BTreeMap<String, String>,
    scope: &str,
    is_pad: bool,
    action: &str,
    mapped: &str,
) -> Option<String> {
    let specs = scope_actions(scope);
    let prev_val = bindings.get(action).cloned().or_else(|| {
        specs.iter().find(|s| s.action == action).map(|s| {
            if is_pad {
                s.default_pad.to_owned()
            } else {
                s.default_key.to_owned()
            }
        })
    });
    let mut swapped_with: Option<String> = None;
    for spec in specs {
        if spec.action == action {
            continue;
        }
        let def = if is_pad {
            spec.default_pad
        } else {
            spec.default_key
        };
        let effective = bindings.get(spec.action).map(String::as_str).unwrap_or(def);
        if effective.eq_ignore_ascii_case(mapped) {
            if let Some(old) = &prev_val {
                bindings.insert(spec.action.to_owned(), old.clone());
                swapped_with = Some(spec.action.to_owned());
            }
            break;
        }
    }
    bindings.insert(action.to_owned(), mapped.to_owned());
    swapped_with
}

fn reset_device_bindings(prefs: &mut AppPrefs, scope: &str, pad: bool) {
    if let Some(cfg) = prefs.scoped_inputs.get_mut(scope) {
        if pad {
            cfg.gamepad_buttons.clear();
        } else {
            cfg.keys.clear();
        }
        if cfg.is_default_clean() {
            prefs.scoped_inputs.remove(scope);
        }
    }
}

fn bind_mapping_actions(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    prefs: &SharedPrefs,
    save: impl Fn(&AppPrefs) + Clone + 'static,
) {
    let scopes: Vec<_> = all_scope_ids()
        .into_iter()
        .map(|id| PlatformChip {
            id: id.into(),
            label: platforms::display_for(id).into(),
            ..Default::default()
        })
        .collect();
    ui.set_input_scopes(ModelRc::new(VecModel::from(scopes)));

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

    // 键盘、实体手柄与屏幕键帽共用预览与提交逻辑。预览期间不改变运行时或偏好。
    let apply = {
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let save = save.clone();
        Rc::new(
            move |raw: SharedString, pad: bool, approved: Option<SharedString>| {
                let Some(ui) = weak.upgrade() else { return };
                let en = ui.get_is_english();
                let target = if pad { "pad" } else { "key" };
                if approved.is_none() && ui.get_capturing_target() != target {
                    return;
                }
                let scope = scope_id(&ui);
                let action = approved
                    .clone()
                    .unwrap_or_else(|| ui.get_capturing_action());
                let specs = scope_actions(&scope);
                let Some(spec) = specs.iter().find(|s| s.action == action.as_str()) else {
                    return;
                };
                if pad && spec.default_pad.is_empty() {
                    return;
                }
                let mapped = if pad {
                    let code = raw.trim().to_ascii_lowercase();
                    retrobox_emulator::keymap::canonical_pad_bit(&code).map(|_| code)
                } else {
                    normalize_slint_key_name(raw.as_str())
                };
                let Some(mapped) = mapped else {
                    ui.set_toast(
                        if en {
                            "Unsupported input. Try another button or Esc to cancel."
                        } else {
                            "暂不支持此键，请换一个按键或按 Esc 取消"
                        }
                        .into(),
                    );
                    return;
                };
                let mut guard = prefs.lock().unwrap();
                let mut bindings = guard
                    .scoped_inputs
                    .get(&scope)
                    .map(|c| if pad { &c.gamepad_buttons } else { &c.keys })
                    .cloned()
                    .unwrap_or_default();
                let old = bindings
                    .get(action.as_str())
                    .map(String::as_str)
                    .unwrap_or(if pad {
                        spec.default_pad
                    } else {
                        spec.default_key
                    })
                    .to_ascii_uppercase();
                let new = mapped.to_ascii_uppercase();
                let other =
                    apply_scoped_binding(&mut bindings, &scope, pad, action.as_str(), &mapped);
                if other.is_some() && old == "ESCAPE" {
                    ui.set_toast(
                        if en {
                            "Esc is reserved. Choose a free key for Back first."
                        } else {
                            "Esc 保留用于返回，请先为返回选择一个空闲键"
                        }
                        .into(),
                    );
                    return;
                }
                ui.set_capturing_action("".into());
                ui.set_capturing_target("".into());
                if new == old {
                    ui.set_toast(
                        if en {
                            "Binding unchanged"
                        } else {
                            "键位未改变"
                        }
                        .into(),
                    );
                    return;
                }
                let label = if en { spec.label_en } else { spec.label_zh };
                let device = match (pad, en) {
                    (true, true) => "Pad",
                    (true, false) => "手柄",
                    (false, true) => "Keyboard",
                    (false, false) => "键盘",
                };
                let (old, new) = if pad {
                    (
                        ui.invoke_pad_caption(old.into()).to_string(),
                        ui.invoke_pad_caption(new.into()).to_string(),
                    )
                } else {
                    (old, new)
                };
                let other_label = other
                    .as_ref()
                    .and_then(|a| specs.iter().find(|s| s.action == a))
                    .map(|s| if en { s.label_en } else { s.label_zh });
                if let Some(second) = other_label {
                    if approved.is_none() {
                        drop(guard);
                        let body = format!("{label}    {old} → {new}\n{second}    {new} → {old}");
                        ui.invoke_ask_binding_swap(action, mapped.into(), pad, body.into());
                        return;
                    }
                }
                // 换回默认值时移除覆盖，让该动作的备用键也恢复生效。
                bindings.retain(|a, code| {
                    !specs.iter().any(|s| {
                        s.action == a
                            && code.eq_ignore_ascii_case(if pad {
                                s.default_pad
                            } else {
                                s.default_key
                            })
                    })
                });
                let cfg = guard.scoped_inputs.entry(scope.clone()).or_default();
                if pad {
                    cfg.gamepad_buttons = bindings;
                } else {
                    cfg.keys = bindings;
                }
                if cfg.is_default_clean() {
                    guard.scoped_inputs.remove(&scope);
                }
                let mut rt = runtime.borrow_mut();
                sync_input_runtime(&mut rt, &guard);
                publish_key_bindings(&ui, &guard, Some(&rt));
                if pad {
                    publish_connected_pads(&ui, &mut rt);
                }
                let msg = match other_label {
                    Some(second) => format!("{device} · {label} → {new}    {second} → {old}"),
                    None => format!("{device} · {label}    {old} → {new}"),
                };
                ui.set_toast(msg.into());
                save(&guard);
            },
        )
    };
    ui.on_capture_key({
        let apply = Rc::clone(&apply);
        move |raw| apply(raw, false, None)
    });
    ui.on_capture_pad_button({
        let apply = Rc::clone(&apply);
        move |raw| apply(raw, true, None)
    });
    ui.on_accept_binding_swap(move |action, code, pad| apply(code, pad, Some(action)));

    ui.on_reset_key_bindings({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let scope = scope_id(&ui);
            let pad = ui.get_controller_mapper_view() == 0;
            let mut guard = prefs.lock().unwrap();
            reset_device_bindings(&mut guard, &scope, pad);
            let mut rt = runtime.borrow_mut();
            sync_input_runtime(&mut rt, &guard);
            publish_key_bindings(&ui, &guard, Some(&rt));
            save(&guard);
            let msg = match (pad, ui.get_is_english()) {
                (true, true) => "Controller buttons reset",
                (true, false) => "手柄按键已重置",
                (false, true) => "Keyboard keys reset",
                (false, false) => "键盘按键已重置",
            };
            ui.set_toast(format!("{} · {msg}", ui.get_input_platform_label()).into());
        }
    });
}

fn builtin_port_device_options(scope: &str, port: usize) -> Vec<(u32, &'static str, &'static str)> {
    match (scope, port) {
        ("wiiu", 0) => vec![
            (1, "Wii U GamePad", "Wii U GamePad 平板手柄"),
            (257, "Wii U Pro Controller", "Wii U Pro 手柄"),
            (513, "Wii Remote / Classic", "Wii 遥控器 / 经典手柄"),
        ],
        ("wiiu", 1..=3) => vec![
            (257, "Wii U Pro Controller", "Wii U Pro 手柄"),
            (1, "Wii U GamePad", "Wii U GamePad 平板手柄"),
            (513, "Wii Remote / Classic", "Wii 遥控器 / 经典手柄"),
        ],
        ("ps1", 0..=1) => vec![
            (517, "DualShock (Analog)", "DualShock 双摇杆模式"),
            (1, "Digital Controller", "PS1 原版数字十字手柄"),
        ],
        _ => Vec::new(),
    }
}

fn resolve_port_device_ui(
    scope: &str,
    port: usize,
    cfg: Option<&crate::prefs::ScopedInputConfig>,
    rt_opt: Option<&Runtime>,
    en: bool,
) -> (Vec<PortDeviceOption>, String) {
    let mut opts: Vec<PortDeviceOption> = Vec::new();
    if let Some(rt) = rt_opt {
        if rt.has_game() && rt.platform == scope {
            let info = rt.controller_info();
            if let Some(list) = info.get(port) {
                for entry in list {
                    opts.push(PortDeviceOption {
                        id: entry.id as i32,
                        label: entry.desc.clone().into(),
                    });
                }
            }
        }
    }
    if opts.is_empty() {
        for (id, lbl_en, lbl_zh) in builtin_port_device_options(scope, port) {
            opts.push(PortDeviceOption {
                id: id as i32,
                label: if en { lbl_en } else { lbl_zh }.into(),
            });
        }
    }
    let selected_id = cfg
        .and_then(|c| c.port_devices.get(port).copied().flatten())
        .or_else(|| opts.first().map(|o| o.id as u32));
    let label = selected_id
        .and_then(|sid| opts.iter().find(|o| o.id as u32 == sid))
        .map(|o| o.label.to_string())
        .unwrap_or_else(|| {
            opts.first()
                .map(|o| o.label.to_string())
                .unwrap_or_default()
        });
    (opts, label)
}

pub(crate) fn publish_connected_pads(ui: &AppWindow, rt: &mut Runtime) {
    let pads = rt.input.connected_pads();
    let last_uuid = rt.input.last_active_pad_uuid().map(str::to_owned);
    let last_name = last_uuid
        .as_deref()
        .and_then(|u| pads.iter().find(|p| p.uuid_key == u))
        .map(|p| p.name.clone())
        .unwrap_or_default();
    let rows: Vec<ConnectedPadItem> = pads
        .into_iter()
        .map(|p| ConnectedPadItem {
            uuid_key: p.uuid_key.into(),
            name: p.name.into(),
            supports_rumble: p.supports_rumble,
            assigned_port: p.assigned_port.map(i32::from).unwrap_or(-1),
        })
        .collect();
    ui.set_connected_pads(ModelRc::new(VecModel::from(rows)));
    ui.set_last_active_pad_name(last_name.into());
}

fn publish_ui_key_properties(ui: &AppWindow, prefs: &crate::prefs::AppPrefs) {
    let cfg = prefs.scoped_inputs.get(SCOPE_UI);
    let key_for = |action: &str, default: &str| -> SharedString {
        cfg.and_then(|c| c.keys.get(action))
            .map(String::as_str)
            .unwrap_or(default)
            .to_ascii_lowercase()
            .into()
    };
    let ui_specs = scope_actions(SCOPE_UI);
    let def_for = |action: &str| -> &'static str {
        ui_specs
            .iter()
            .find(|s| s.action == action)
            .map(|s| s.default_key)
            .unwrap_or("")
    };
    ui.set_ui_key_up(key_for("up", def_for("up")));
    ui.set_ui_key_down(key_for("down", def_for("down")));
    ui.set_ui_key_left(key_for("left", def_for("left")));
    ui.set_ui_key_right(key_for("right", def_for("right")));
    ui.set_ui_key_a(key_for("a", def_for("a")));
    ui.set_ui_key_b(key_for("b", def_for("b")));
    ui.set_ui_key_x(key_for("x", def_for("x")));
    ui.set_ui_key_y(key_for("y", def_for("y")));
    ui.set_ui_key_l(key_for("l", def_for("l")));
    ui.set_ui_key_r(key_for("r", def_for("r")));
    ui.set_ui_key_l2(key_for("l2", def_for("l2")));
    ui.set_ui_key_r2(key_for("r2", def_for("r2")));
    ui.set_ui_key_start(key_for("start", def_for("start")));
    ui.set_ui_key_select(key_for("select", def_for("select")));
}

pub(crate) fn publish_key_bindings(
    ui: &AppWindow,
    prefs: &AppPrefs,
    rt_opt: Option<&Runtime>,
) {
    let en = ui.get_is_english();
    let scope = scope_id(ui);
    if ui.get_input_platform().as_str() != scope {
        ui.set_input_platform(scope.clone().into());
    }
    let profile = core_profile(&scope);
    let cfg = prefs.scoped_inputs.get(&scope);
    let platform_label = if scope == SCOPE_UI {
        if en { "UI Interface".into() } else { "前端界面".into() }
    } else {
        platforms::display_for(&scope)
    };
    let customized = cfg.is_some_and(|c| !c.keys.is_empty() || !c.gamepad_buttons.is_empty());
    ui.set_input_scope_index(all_scope_ids().iter().position(|id| *id == scope).unwrap_or(0) as i32);
    let descriptors = rt_opt
        .filter(|rt| rt.has_game() && rt.platform == scope)
        .map(Runtime::input_descriptors)
        .unwrap_or_default();

    let mut key_rows = Vec::with_capacity(profile.actions.len());
    let mut pad_rows = Vec::with_capacity(profile.actions.len());
    for spec in profile.actions {
        let label = if en { spec.label_en } else { spec.label_zh };
        let k_val = cfg
            .and_then(|c| c.keys.get(spec.action))
            .map(String::as_str)
            .unwrap_or(spec.default_key);
        let p_val = cfg
            .and_then(|c| c.gamepad_buttons.get(spec.action))
            .map(String::as_str)
            .unwrap_or(spec.default_pad);
        let hint = spec
            .bit
            .and_then(|bit| {
                descriptors
                    .iter()
                    .find(|d| d.port == 0 && d.id == u32::from(bit) && !d.description.trim().is_empty())
                    .map(|d| d.description.clone())
            })
            .unwrap_or_default();
        key_rows.push(KeyBindingItem {
            action: spec.action.into(),
            label: label.into(),
            key_name: k_val.to_ascii_uppercase().into(),
            hint: hint.clone().into(),
        });
        if spec.default_pad.is_empty() {
            continue;
        }
        pad_rows.push(KeyBindingItem {
            action: spec.action.into(),
            label: label.into(),
            key_name: p_val.to_ascii_uppercase().into(),
            hint: hint.into(),
        });
    }

    let (p0_opts, p0_lbl) = resolve_port_device_ui(&scope, 0, cfg, rt_opt, en);
    let (p1_opts, p1_lbl) = resolve_port_device_ui(&scope, 1, cfg, rt_opt, en);
    let runtime_motion = rt_opt.is_some_and(|rt| rt.platform == scope && rt.sensor_active_mask() != 0);

    ui.set_input_platform_label(platform_label.into());
    ui.set_input_platform_customized(customized);
    ui.set_key_bindings(ModelRc::new(VecModel::from(key_rows)));
    ui.set_pad_bindings(ModelRc::new(VecModel::from(pad_rows)));
    ui.set_core_input_summary(
        if en { profile.summary_en } else { profile.summary_zh }.into(),
    );
    ui.set_scope_supports_motion(profile.supports_motion || runtime_motion);
    ui.set_scope_has_rumble(profile.supports_rumble);
    ui.set_scope_supports_kb_callback(profile.supports_keyboard_callback);
    ui.set_keyboard_passthrough(
        cfg.and_then(|c| c.keyboard_passthrough)
            .unwrap_or(profile.default_keyboard_passthrough),
    );
    ui.set_scope_is_ps(matches!(scope.as_str(), "ps1" | "ps2" | "psp" | "psv"));
    ui.set_motion_mode(
        cfg.and_then(|c| c.motion_mode.as_deref())
            .unwrap_or("mouse")
            .into(),
    );
    ui.set_motion_sensitivity(cfg.and_then(|c| c.motion_sensitivity).unwrap_or(100) as i32);
    ui.set_keyboard_port(prefs.keyboard_port.map(i32::from).unwrap_or(-1));
    ui.set_ui_pad_scope(prefs.ui_pad_scope.clone().into());
    ui.set_port0_device_options(ModelRc::new(VecModel::from(p0_opts)));
    ui.set_port0_device_label(p0_lbl.into());
    ui.set_port1_device_options(ModelRc::new(VecModel::from(p1_opts)));
    ui.set_port1_device_label(p1_lbl.into());
    publish_ui_key_properties(ui, prefs);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PortRequest {
    epoch: u64,
    device: u32,
}

#[derive(Clone, Default)]
struct PortQueue(Arc<Mutex<Option<PortRequest>>>);

impl PortQueue {
    fn pending(&self, epoch: u64) -> Option<u32> {
        self.0
            .lock()
            .unwrap()
            .filter(|r| r.epoch == epoch)
            .map(|r| r.device)
    }

    fn enqueue(&self, request: PortRequest) -> bool {
        self.0
            .lock()
            .unwrap()
            .replace(request)
            .is_none_or(|r| r.epoch != request.epoch)
    }

    fn complete(&self, attempted: PortRequest) -> Option<PortRequest> {
        let mut pending = self.0.lock().unwrap();
        if pending.is_some_and(|r| r.epoch == attempted.epoch) {
            return pending.take().filter(|r| r.device != attempted.device);
        }
        None
    }
}

#[derive(Clone)]
struct PortChange {
    queue: PortQueue,
    io: ui_io::UiIo,
    prefs: SharedPrefs,
    root: PathBuf,
    scope: String,
    port: usize,
}

impl PortChange {
    fn submit(self, rt: &Runtime, request: PortRequest) {
        if !self.queue.enqueue(request) {
            return;
        }
        let apply = rt.controller_port_task(self.port as u32);
        let queue = self.queue.clone();
        self.io.clone().run_core(
            move || {
                let device = queue.pending(request.epoch)?;
                Some((PortRequest { device, ..request }, apply(device)))
            },
            move |ui, runtime, result| {
                let Some((attempted, success)) = result else {
                    return;
                };
                let next = self.queue.complete(attempted);
                let rt = runtime.borrow();
                if rt.current_reset_epoch() != attempted.epoch
                    || !rt.has_game()
                    || rt.platform != self.scope
                    || rt.is_lan_match()
                {
                    return;
                }
                if success {
                    let mut prefs = self.prefs.lock().unwrap();
                    prefs
                        .scoped_inputs
                        .entry(self.scope.clone())
                        .or_default()
                        .port_devices[self.port] = Some(attempted.device);
                    prefs.save_async(self.root.clone());
                    publish_key_bindings(ui, &prefs, Some(&rt));
                } else if next.is_none() {
                    ui.set_toast(
                        if ui.get_is_english() {
                            "Controller change failed. Try again."
                        } else {
                            "手柄类型切换失败，请重试"
                        }
                        .into(),
                    );
                }
                if let Some(next) = next {
                    self.submit(&rt, next);
                }
            },
        );
    }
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
                if page == "netplay" && ui.get_netplay_subview().is_empty() {
                    ui.set_netplay_subview("hub".into());
                }
                ui.set_current_page(page.clone());
                ui.set_pause_open(false);
                ui.set_detail_open(false);
                ui.set_drawer_open(false);
                if page == "netplay" {
                    ui.invoke_netplay_enter_tab();
                }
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
                {
                    let mut rt = runtime.borrow_mut();
                    publish_key_bindings(&ui, &guard, Some(&rt));
                    publish_connected_pads(&ui, &mut rt);
                }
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
        let io = io.clone();
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let on = !ui.get_perf_enabled();
                ui.set_perf_enabled(on);
                let config = perf_config.clone();
                io.run(move || { let _ = std::fs::write(config, if on { "1" } else { "0" }); }, |_, _, _| {});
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
        let ui_handle = ui.as_weak();
        let io = io.clone();
        let library = Arc::clone(library);
        let engine = Arc::clone(engine);
        let prefs = Arc::clone(prefs);
        let latest_bios = Arc::clone(latest_bios);
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let title = if ui.get_is_english() {
                "Select BIOS / Firmware Folder"
            } else {
                "选择 BIOS / 固件文件夹"
            };
            let io = io.clone();
            let config = bios_config.clone();
            let library_work = Arc::clone(&library);
            let library_done = Arc::clone(&library);
            let engine = Arc::clone(&engine);
            let prefs = Arc::clone(&prefs);
            let latest_bios = Arc::clone(&latest_bios);
            pick_folder_async(&ui, None, title, move |_ui, path| {
                let config = config.clone();
                let library_work = Arc::clone(&library_work);
                let library_done = Arc::clone(&library_done);
                let engine = Arc::clone(&engine);
                let prefs = Arc::clone(&prefs);
                let latest_bios = Arc::clone(&latest_bios);
                io.run(
                    move || {
                        let report = BiosReport::search(&path);
                        std::fs::write(&config, report.directory.to_string_lossy().as_bytes())
                            .ok()?;
                        let owned = owned_platform_set(&library_work);
                        let mode = prefs.lock().unwrap().bios_filter_mode;
                        Some((report, owned, mode))
                    },
                    move |ui, _, result| match result {
                        Some((report, owned, mode))
                            if set_system_directory(&report.directory).is_ok() =>
                        {
                            *latest_bios.lock().unwrap() = report.clone();
                            apply_bios_report(ui, &report, mode, &owned);
                            refresh_library(ui, &library_done, &engine, &ui.get_library_query());
                        }
                        _ => show_load_error(ui, "BIOS 目录配置失败 / BIOS configuration failed"),
                    },
                );
            });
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
        let io = io.clone();
        move || io.run(|| {
            let dir = retrobox_platform::cores::preferred_core_dir();
            let _ = std::fs::create_dir_all(&dir);
            open_in_file_manager(&dir);
        }, |_, _, _| {})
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
                submit(Task::Bios, move || {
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
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        move |delta| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let scopes = all_scope_ids();
            let cur = scope_id(&ui);
            let cur_idx = scopes.iter().position(|&s| s == cur).unwrap_or(0) as i32;
            let next_idx = (cur_idx + delta).rem_euclid(scopes.len() as i32) as usize;
            let next = scopes[next_idx];
            ui.set_input_platform(next.into());
            ui.set_capturing_action("".into());
            let guard = prefs.lock().unwrap();
            let mut rt = runtime.borrow_mut();
            publish_key_bindings(&ui, &guard, Some(&rt));
            publish_connected_pads(&ui, &mut rt);
        }
    });

    ui.on_select_input_platform({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        move |id| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let clean = if id.is_empty() || id.as_str() == "all" || id.as_str() == SCOPE_UI {
                SCOPE_UI
            } else if let Some(p) = platforms::profile_for(id.as_str()) {
                p.id
            } else {
                SCOPE_UI
            };
            ui.set_input_platform(clean.into());
            ui.set_capturing_action("".into());
            let guard = prefs.lock().unwrap();
            let mut rt = runtime.borrow_mut();
            publish_key_bindings(&ui, &guard, Some(&rt));
            publish_connected_pads(&ui, &mut rt);
        }
    });

    let prefs_path = root.to_path_buf();
    bind_mapping_actions(ui, runtime, prefs, move |guard| guard.save_async(prefs_path.clone()));

    ui.on_assign_pad_port({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |uuid_key, port| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let target = u8::try_from(port).ok().filter(|&p| p < 4);
            let mut guard = prefs.lock().unwrap();
            for slot in &mut guard.port_pad_assignments {
                if slot == uuid_key.as_str() {
                    *slot = "auto".into();
                }
            }
            if let Some(p) = target {
                guard.port_pad_assignments[usize::from(p)] = uuid_key.to_string();
            }
            let mut rt = runtime.borrow_mut();
            rt.input.assign_pad_to_port(uuid_key.as_str(), target);
            rt.input
                .set_port_assignments(guard.port_pad_assignments.clone());
            publish_connected_pads(&ui, &mut rt);
            guard.save_async(root.clone());
        }
    });

    ui.on_swap_p1_p2({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let mut guard = prefs.lock().unwrap();
            let mut rt = runtime.borrow_mut();
            rt.input.swap_p1_p2();
            guard.port_pad_assignments = rt.input.port_assignments().clone();
            for s in &mut guard.port_pad_assignments {
                if s.is_empty() {
                    *s = "auto".into();
                }
            }
            publish_connected_pads(&ui, &mut rt);
            guard.save_async(root.clone());
            ui.set_toast(
                if ui.get_is_english() {
                    "Swapped P1 ↔ P2 controllers"
                } else {
                    "已互换 P1 ↔ P2 玩家手柄"
                }
                .into(),
            );
        }
    });

    ui.on_test_rumble_port({
        let runtime = Rc::clone(runtime);
        move |port| {
            if let Ok(p) = usize::try_from(port) {
                runtime.borrow_mut().input.test_rumble_port(p);
            }
        }
    });

    ui.on_cycle_keyboard_port({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |delta| {
            let Some(ui) = ui_handle.upgrade() else { return };
            const CHOICES: [Option<u8>; 5] = [Some(0), Some(1), Some(2), Some(3), None];
            let mut guard = prefs.lock().unwrap();
            let cur = CHOICES
                .iter()
                .position(|c| *c == guard.keyboard_port)
                .unwrap_or(0) as i32;
            let next = CHOICES[(cur + delta).rem_euclid(CHOICES.len() as i32) as usize];
            guard.keyboard_port = next;
            let mut rt = runtime.borrow_mut();
            rt.input.set_keyboard_port(next);
            publish_key_bindings(&ui, &guard, Some(&rt));
            guard.save_async(root.clone());
        }
    });

    ui.on_toggle_ui_pad_scope({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let mut guard = prefs.lock().unwrap();
            guard.ui_pad_scope = if guard.ui_pad_scope == "p1" {
                "any".into()
            } else {
                "p1".into()
            };
            let mut rt = runtime.borrow_mut();
            rt.input.set_ui_pad_scope(&guard.ui_pad_scope);
            publish_key_bindings(&ui, &guard, Some(&rt));
            guard.save_async(root.clone());
        }
    });

    ui.on_cycle_motion_mode({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |delta| {
            const MODES: [&str; 3] = ["mouse", "right_stick", "combined"];
            let Some(ui) = ui_handle.upgrade() else { return };
            let scope = scope_id(&ui);
            let mut guard = prefs.lock().unwrap();
            let cfg = guard.scoped_inputs.entry(scope.clone()).or_default();
            let cur = MODES
                .iter()
                .position(|m| Some(*m) == cfg.motion_mode.as_deref())
                .unwrap_or(0) as i32;
            let next = MODES[(cur + delta).rem_euclid(MODES.len() as i32) as usize];
            cfg.motion_mode = Some(next.to_owned());
            let mut rt = runtime.borrow_mut();
            sync_input_runtime(&mut rt, &guard);
            publish_key_bindings(&ui, &guard, Some(&rt));
            guard.save_async(root.clone());
        }
    });

    ui.on_step_motion_sensitivity({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |delta| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let scope = scope_id(&ui);
            let mut guard = prefs.lock().unwrap();
            let cfg = guard.scoped_inputs.entry(scope.clone()).or_default();
            let next = (cfg.motion_sensitivity.unwrap_or(100) as i32 + delta).clamp(40, 220) as u32;
            cfg.motion_sensitivity = Some(next);
            let mut rt = runtime.borrow_mut();
            sync_input_runtime(&mut rt, &guard);
            publish_key_bindings(&ui, &guard, Some(&rt));
            guard.save_async(root.clone());
        }
    });

    ui.on_toggle_keyboard_passthrough({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = ui_handle.upgrade() else { return };
            let in_live_play = ui.get_current_page() == "playing" && !ui.get_pause_input_open();
            let scope = if in_live_play {
                let plat = runtime.borrow().platform.clone();
                if plat.is_empty() { scope_id(&ui) } else { plat }
            } else {
                scope_id(&ui)
            };
            let profile = core_profile(&scope);
            let default_on = profile.default_keyboard_passthrough;
            let mut guard = prefs.lock().unwrap();
            let cur = guard
                .scoped_inputs
                .get(&scope)
                .and_then(|c| c.keyboard_passthrough)
                .unwrap_or(default_on);
            let next = !cur;
            if next == default_on {
                if let Some(cfg) = guard.scoped_inputs.get_mut(&scope) {
                    cfg.keyboard_passthrough = None;
                    if cfg.is_default_clean() {
                        guard.scoped_inputs.remove(&scope);
                    }
                }
            } else {
                guard
                    .scoped_inputs
                    .entry(scope.clone())
                    .or_default()
                    .keyboard_passthrough = Some(next);
            }
            let mut rt = runtime.borrow_mut();
            sync_input_runtime(&mut rt, &guard);
            if in_live_play {
                ui.set_keyboard_passthrough(next);
                let en = ui.get_is_english();
                ui.set_toast(
                    if next {
                        if en {
                            "Direct keyboard: ON (Esc opens menu)"
                        } else {
                            "键盘直连已开启（按 Esc 打开菜单）"
                        }
                    } else if en {
                        "Direct keyboard: OFF (custom mappings active)"
                    } else {
                        "键盘直连已关闭（按自定义键位映射）"
                    }
                    .into(),
                );
            } else {
                publish_key_bindings(&ui, &guard, Some(&rt));
            }
            guard.save_async(root.clone());
        }
    });

    ui.on_cycle_port_device({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        let io = io.clone();
        let queues: [PortQueue; 4] = std::array::from_fn(|_| PortQueue::default());
        move |port, delta| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let Ok(p_idx) = usize::try_from(port) else { return };
            if p_idx >= 4 {
                return;
            }
            let scope = scope_id(&ui);
            let en = ui.get_is_english();
            let mut guard = prefs.lock().unwrap();
            let rt = runtime.borrow();
            let (opts, _) = {
                let cfg_ref = guard.scoped_inputs.get(&scope);
                resolve_port_device_ui(&scope, p_idx, cfg_ref, Some(&rt), en)
            };
            if opts.is_empty() {
                return;
            }
            let active = rt.has_game() && rt.platform == scope;
            if active && (rt.is_lan_match() || ui.get_busy()) {
                return;
            }
            let epoch = rt.current_reset_epoch();
            let cur_id = queues[p_idx]
                .pending(epoch)
                .filter(|_| active)
                .or_else(|| {
                    guard
                        .scoped_inputs
                        .get(&scope)
                        .and_then(|cfg| cfg.port_devices[p_idx])
                })
                .unwrap_or(opts[0].id as u32);
            let cur_pos = opts.iter().position(|o| o.id as u32 == cur_id).unwrap_or(0) as i32;
            let next_pos = (cur_pos + delta).rem_euclid(opts.len() as i32) as usize;
            let next_dev = opts[next_pos].id as u32;
            if active {
                drop(guard);
                PortChange {
                    queue: queues[p_idx].clone(),
                    io: io.clone(),
                    prefs: prefs.clone(),
                    root: root.clone(),
                    scope,
                    port: p_idx,
                }
                .submit(
                    &rt,
                    PortRequest {
                        epoch,
                        device: next_dev,
                    },
                );
                return;
            }
            guard.scoped_inputs.entry(scope).or_default().port_devices[p_idx] = Some(next_dev);
            publish_key_bindings(&ui, &guard, Some(&rt));
            guard.save_async(root.clone());
        }
    });

    ui.on_swap_ps_confirm({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if !ui.get_scope_is_ps() {
                return;
            }
            let pad = ui.get_controller_mapper_view() == 0;
            let rows = if pad {
                ui.get_pad_bindings()
            } else {
                ui.get_key_bindings()
            };
            if let Some(other) = rows.iter().find(|row| row.action == "b") {
                if pad {
                    ui.invoke_start_pad_capture("a".into());
                    ui.invoke_capture_pad_button(other.key_name);
                } else {
                    ui.invoke_start_key_capture("a".into());
                    ui.invoke_capture_key(other.key_name);
                }
            }
        }
    });
}

#[test]
fn controller_changes_coalesce_during_stalled_call_and_ignore_old_sessions() {
    let queue = PortQueue::default();
    let first = PortRequest {
        epoch: 2,
        device: 1,
    };
    assert!(queue.enqueue(first));
    let worker = queue.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let stalled = std::thread::spawn(move || {
        rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        worker.complete(first)
    });
    for device in 2..=32 {
        assert!(!queue.enqueue(PortRequest { device, ..first }));
    }
    tx.send(()).unwrap();
    let latest = stalled.join().unwrap().unwrap();
    assert_eq!(latest.device, 32);
    assert!(queue.enqueue(latest));
    let new_game = PortRequest {
        epoch: 3,
        device: 4,
    };
    assert!(queue.enqueue(new_game));
    assert_eq!(queue.complete(latest), None);
    assert_eq!(queue.pending(3), Some(4));
    assert_eq!(queue.complete(new_game), None);
    assert_eq!(queue.pending(3), None);
}

#[test]
fn mapper_previews_swaps_before_saving_and_resets_only_the_selected_device() {
    use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let ui = AppWindow::new().unwrap();
    let rt = Rc::new(RefCell::new(Runtime::new_headless(|_| unreachable!())));
    let prefs = Arc::new(Mutex::new(AppPrefs::default()));
    let saves = Rc::new(Cell::new(0));
    let count = saves.clone();
    bind_mapping_actions(&ui, &rt, &prefs, move |_| count.set(count.get() + 1));
    ui.set_input_platform("nes".into());
    ui.set_controller_mapper_view(1);
    publish_key_bindings(&ui, &prefs.lock().unwrap(), None);
    assert_eq!(ui.get_input_scopes().row_count(), all_scope_ids().len());
    ui.invoke_start_key_capture("a".into());
    ui.invoke_capture_key("Shift".into());
    assert_eq!(ui.get_capturing_action(), "a");
    ui.invoke_capture_key("J".into());
    assert_eq!(saves.get(), 0);
    ui.invoke_start_key_capture("a".into());
    ui.invoke_capture_key("K".into());
    assert!(ui.get_confirm_dialog_open());
    assert!(ui.get_confirm_dialog_body().contains("J → K"));
    assert!(ui.get_confirm_dialog_body().contains("K → J"));
    ui.invoke_ui_action("confirm".into());
    assert!(!ui.get_confirm_dialog_open());
    assert!(!prefs.lock().unwrap().scoped_inputs.contains_key("nes"));
    assert_eq!(saves.get(), 0);
    ui.invoke_start_key_capture("a".into());
    ui.invoke_capture_key("K".into());
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    assert_eq!(saves.get(), 1);
    assert_eq!(prefs.lock().unwrap().scoped_inputs["nes"].keys["a"], "k");
    rt.borrow_mut().set_keyboard_key("k", true);
    assert_eq!(rt.borrow_mut().input.poll_for("nes"), 1 << 8);
    ui.set_controller_mapper_view(0);
    ui.set_key_prompt_style("ps".into());
    ui.invoke_start_pad_capture("a".into());
    ui.invoke_capture_key("z".into());
    assert_eq!(ui.get_capturing_target(), "pad");
    ui.invoke_capture_pad_button("south".into());
    assert!(ui.get_confirm_dialog_body().contains("○ → ×"));
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    {
        let mut guard = prefs.lock().unwrap();
        let cfg = guard.scoped_inputs.get_mut("nes").unwrap();
        assert_eq!(cfg.gamepad_buttons["a"], "south");
        cfg.port_devices[0] = Some(1);
        cfg.motion_sensitivity = Some(140);
    }
    ui.invoke_reset_key_bindings();
    {
        let guard = prefs.lock().unwrap();
        let cfg = &guard.scoped_inputs["nes"];
        assert!(cfg.gamepad_buttons.is_empty());
        assert_eq!(cfg.keys["b"], "j");
        assert_eq!(cfg.motion_sensitivity, Some(140));
        assert_eq!(cfg.port_devices[0], Some(1));
    }
    ui.set_controller_mapper_view(1);
    ui.invoke_reset_key_bindings();
    assert!(prefs.lock().unwrap().scoped_inputs["nes"].keys.is_empty());
    assert_eq!(saves.get(), 4);

    // Wii U 摇杆方向是键盘动作，允许和十字键交换，不能占用实体手柄按钮。
    rt.borrow_mut().clear_controls();
    rt.borrow_mut().platform = "wiiu".into();
    ui.set_input_platform("wiiu".into());
    publish_key_bindings(&ui, &prefs.lock().unwrap(), None);
    assert_eq!(ui.get_key_bindings().row_count(), 24);
    assert_eq!(ui.get_pad_bindings().row_count(), 16);
    ui.invoke_start_key_capture("rs_down".into());
    ui.invoke_capture_key("g".into());
    assert!(ui.get_confirm_dialog_open());
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    rt.borrow_mut().set_keyboard_key("g", true);
    let p = rt.borrow_mut().input.poll_ports("wiiu")[0];
    assert_eq!((p.buttons, p.ry), (0, 32767));
    ui.invoke_reset_key_bindings();
    assert!(!prefs.lock().unwrap().scoped_inputs.contains_key("wiiu"));

    // Flash 默认开启键盘直连（keyboard_passthrough == true），且支持完整 12 键映射与运行时同步
    rt.borrow_mut().clear_controls();
    rt.borrow_mut().platform = "flash".into();
    sync_input_runtime(&mut rt.borrow_mut(), &prefs.lock().unwrap());
    ui.set_input_platform("flash".into());
    {
        let rt_ref = rt.borrow();
        publish_key_bindings(&ui, &prefs.lock().unwrap(), Some(&rt_ref));
    }
    assert!(ui.get_scope_supports_kb_callback());
    assert!(
        ui.get_keyboard_passthrough(),
        "Flash must default to direct keyboard passthrough ON"
    );
    assert!(rt.borrow().input.keyboard_passthrough());
    assert_eq!(ui.get_key_bindings().row_count(), 12);
    assert!(!ui.get_input_platform_customized());

    // 切换回非默认直连开关时会落盘，切回默认 true 时自动清理冗余项
    {
        let mut guard = prefs.lock().unwrap();
        guard
            .scoped_inputs
            .entry("flash".into())
            .or_default()
            .keyboard_passthrough = Some(false);
        sync_input_runtime(&mut rt.borrow_mut(), &guard);
        assert!(!rt.borrow().input.keyboard_passthrough());
        guard.scoped_inputs.remove("flash");
        sync_input_runtime(&mut rt.borrow_mut(), &guard);
        assert!(rt.borrow().input.keyboard_passthrough());
    }
}
