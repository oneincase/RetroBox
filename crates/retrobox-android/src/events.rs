use super::{
    session::{monotonic_ms, Host},
    MobilePadControl, StartupWindow,
};
use crate::input::{map_viewport_pointer, Controls};
use crate::pad_engine::{HapticEvent, PadAction, TouchPadEngine, VisualControlState};
use crate::pad_spec::{solve_layout, template_for_platform, SolveOpts};
use slint::{
    platform::{Key, PointerEventButton, WindowEvent},
    Color, ComponentHandle, LogicalPosition, Model, SharedString, VecModel, Weak,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak as StdWeak,
    },
};

static TARGET: Mutex<Option<Weak<StartupWindow>>> = Mutex::new(None);
static HOST_TARGET: Mutex<Option<StdWeak<Host>>> = Mutex::new(None);
static PENDING_EVENTS: Mutex<Vec<(i32, i32, f32, f32)>> = Mutex::new(Vec::new());
static FLUSH_PENDING: AtomicBool = AtomicBool::new(false);

thread_local! {
    static VIS_SCRATCH: RefCell<Vec<VisualControlState>> = const { RefCell::new(Vec::new()) };
    static RAW_BATCH_HANDLER: RefCell<Option<Rc<dyn Fn(&StartupWindow, &[(i32, i32, f32, f32)])>>> = const { RefCell::new(None) };
}

fn push_pending_event(kind: i32, id: i32, x: f32, y: f32) -> bool {
    let mut q = PENDING_EVENTS.lock().unwrap();
    if kind == 1 {
        // 合并同一批末尾连续 MOVE 中相同触点的坐标，避免多指高频滑动阻塞事件循环。
        for item in q.iter_mut().rev() {
            if item.0 != 1 {
                break;
            }
            if item.1 == id {
                item.2 = x;
                item.3 = y;
                return !FLUSH_PENDING.swap(true, Ordering::AcqRel);
            }
        }
    }
    q.push((kind, id, x, y));
    !FLUSH_PENDING.swap(true, Ordering::AcqRel)
}

fn flush_pending_events(w: &StartupWindow) {
    loop {
        let batch = {
            let mut q = PENDING_EVENTS.lock().unwrap();
            if q.is_empty() {
                FLUSH_PENDING.store(false, Ordering::Release);
                break;
            }
            std::mem::take(&mut *q)
        };
        let handler = RAW_BATCH_HANDLER.with(|cell| cell.borrow().clone());
        if let Some(handler) = handler {
            handler(w, &batch);
        } else {
            for (kind, id, x, y) in batch {
                w.invoke_raw(kind, id, x, y);
            }
        }
    }
}

// Android's main looper and Slint's native event loop are different threads.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_retrobox_MainActivity_nativeEvent(
    _env: jni::JNIEnv<'_>,
    _activity: jni::objects::JObject<'_>,
    kind: i32,
    id: i32,
    x: f32,
    y: f32,
) {
    if push_pending_event(kind, id, x, y) {
        if let Some(w) = TARGET.lock().unwrap().as_ref() {
            if w.upgrade_in_event_loop(move |w| flush_pending_events(&w)).is_err() {
                FLUSH_PENDING.store(false, Ordering::Release);
            }
        } else {
            FLUSH_PENDING.store(false, Ordering::Release);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_retrobox_MainActivity_nativeTextKey(
    mut env: jni::JNIEnv<'_>,
    _activity: jni::objects::JObject<'_>,
    action: i32,
    special: i32,
    text: jni::objects::JString<'_>,
) {
    let raw = env.get_string(&text).map(String::from).unwrap_or_default();
    let core_key: Option<String> = match special {
        1 => Some("backspace".into()),
        2 => Some("delete".into()),
        3 => Some("enter".into()),
        4 => Some("tab".into()),
        5 => Some("escape".into()),
        6 => Some("home".into()),
        7 => Some("end".into()),
        _ if !raw.is_empty() => Some(raw.clone()),
        _ => None,
    };
    let mapped: SharedString = match special {
        1 => Key::Backspace.into(),
        2 => Key::Delete.into(),
        3 => Key::Return.into(),
        4 => "\t".into(),
        5 => Key::Escape.into(),
        6 => Key::Home.into(),
        7 => Key::End.into(),
        _ if !raw.is_empty() => raw.into(),
        _ => return,
    };
    if let Some(w) = TARGET.lock().unwrap().as_ref() {
        let host_weak = HOST_TARGET.lock().unwrap().clone();
        let _ = w.upgrade_in_event_loop(move |w| {
            // 在运行态且焦点位于 Flash / Java 游戏上时，将系统键盘与外接键盘按键直接透传至核心
            if w.get_running() && w.get_menu() == 0 {
                let plat = w.get_active_platform();
                if plat.as_str() == "flash" || plat.as_str() == "java" {
                    if let (Some(k), Some(host)) = (core_key, host_weak.and_then(|h| h.upgrade())) {
                        let mut q = host.text_key_events.lock().unwrap();
                        match action {
                            0 | 1 => q.push((true, k)),
                            2 => q.push((false, k)),
                            3 => {
                                q.push((true, k.clone()));
                                q.push((false, k));
                            }
                            _ => {}
                        }
                    }
                    return;
                }
            }
            match action {
                0 => w
                    .window()
                    .dispatch_event(WindowEvent::KeyPressed { text: mapped }),
                1 => w
                    .window()
                    .dispatch_event(WindowEvent::KeyPressRepeated { text: mapped }),
                2 => w
                    .window()
                    .dispatch_event(WindowEvent::KeyReleased { text: mapped }),
                3 => {
                    w.window()
                        .dispatch_event(WindowEvent::KeyPressed { text: mapped.clone() });
                    w.window()
                        .dispatch_event(WindowEvent::KeyReleased { text: mapped });
                }
                _ => {}
            }
        });
    }
}

/// 根据当前屏幕尺寸、非对称安全区、手型偏好及用户自定义偏移，重新求解虚拟手柄几何布局并更新视觉列表与系统手势豁免区。
pub fn sync_pad_layout(w: &StartupWindow, host: &Host) {
    let cw = w.get_pad_canvas_w();
    let ch = w.get_pad_canvas_h();
    if cw < 100.0 || ch < 100.0 {
        return;
    }
    let plat = w.get_active_platform().to_string();
    let tpl_key = template_for_platform(&plat).key();
    let landscape = cw > ch;
    let custom_layout = host.pad_layouts.lock().unwrap().get(tpl_key, landscape);
    let opts = SolveOpts {
        canvas_w: cw,
        canvas_h: ch,
        inset_left: w.get_inset_left_val(),
        inset_right: w.get_inset_right_val(),
        inset_top: w.get_inset_top_val(),
        inset_bottom: w.get_inset_bottom_val(),
        portrait_pad_top: w.get_portrait_pad_top_val(),
        landscape,
        size_index: w.get_size_index().clamp(0, 2) as u8,
        position_index: w.get_position_index().clamp(0, 2) as u8,
        claw_shoulders: w.get_claw_shoulders(),
        flash_collapsed: host.flash_collapsed.load(Ordering::Acquire),
        custom_layout,
    };
    let solved = solve_layout(&plat, &opts);
    host.turbo_mask.store(
        u32::from(TouchPadEngine::turbo_mask_for_layout(&solved)),
        Ordering::Release,
    );
    let show_exclusions = w.get_running() && w.get_menu() == 0 && w.get_pad_visible();
    if show_exclusions {
        let scale = w.window().scale_factor().max(1.0);
        let rects = solved.exclusion_rects_px(scale);
        host.set_system_gesture_exclusions(&rects);
    } else {
        host.set_system_gesture_exclusions(&[]);
    }
    *host.solved_layout.lock().unwrap() = Some(solved);
    sync_pad_editor_readouts(w, host);
    rebuild_pad_visuals(w, host);
}

pub fn sync_pad_editor_readouts(w: &StartupWindow, host: &Host) {
    let plat = w.get_active_platform().to_string();
    let tpl_key = template_for_platform(&plat).key();
    let landscape = w.get_pad_canvas_w() > w.get_pad_canvas_h();
    let g_idx = (w.get_pad_editor_group().clamp(0, 5)) as usize;
    let layout = host.pad_layouts.lock().unwrap().get(tpl_key, landscape);
    let g = layout.groups[g_idx];
    let en = w.get_is_english();
    let label = match g_idx {
        0 => crate::pad_spec::ControlGroup::LeftPrimary.label(en),
        1 => crate::pad_spec::ControlGroup::RightPrimary.label(en),
        2 => crate::pad_spec::ControlGroup::LeftShoulder.label(en),
        3 => crate::pad_spec::ControlGroup::RightShoulder.label(en),
        4 => crate::pad_spec::ControlGroup::CenterBar.label(en),
        _ => crate::pad_spec::ControlGroup::AuxCluster.label(en),
    };
    w.set_pad_editor_group_label(label.into());
    w.set_pad_editor_scale_pct((g.scale * 100.0).round() as i32);
    w.set_pad_editor_opacity_pct((g.opacity * 100.0).round() as i32);
    w.set_pad_editor_hidden(g.hidden);
}

fn rebuild_pad_visuals(w: &StartupWindow, host: &Host) {
    let solved_guard = host.solved_layout.lock().unwrap();
    let Some(solved) = solved_guard.as_ref() else {
        return;
    };
    let items: Vec<MobilePadControl> = VIS_SCRATCH.with(|scratch| {
        let mut vis = scratch.borrow_mut();
        {
            let eng = host.touch_engine.lock().unwrap();
            eng.visual_states_into(solved, w.get_psv_rear_touch(), &mut vis);
        }
        solved
            .controls
            .iter()
            .zip(vis.iter())
            .map(|(c, v)| MobilePadControl {
                kind: c.shape as i32,
                group: c.group.into(),
                x: c.cx - c.w * 0.5,
                y: c.cy - c.h * 0.5,
                w: c.w,
                h: c.h,
                label: c.label.into(),
                accent: Color::from_rgb_u8(c.accent[0], c.accent[1], c.accent[2]),
                opacity_scale: c.group_opacity,
                pressed: v.pressed,
                latched: v.latched,
                octagon: c.octagon,
                vx: v.knob_x,
                vy: v.knob_y,
                ring_dx: v.ring_dx,
                ring_dy: v.ring_dy,
            })
            .collect()
    });
    drop(solved_guard);
    let model = w.get_pad_controls();
    if let Some(vec_model) = model.as_any().downcast_ref::<VecModel<MobilePadControl>>() {
        vec_model.set_vec(items);
    } else {
        w.set_pad_controls(Rc::new(VecModel::from(items)).into());
    }
}

pub fn sync_pad_visuals(w: &StartupWindow, host: &Host) {
    let control_count = {
        let solved_guard = host.solved_layout.lock().unwrap();
        let Some(solved) = solved_guard.as_ref() else {
            return;
        };
        let psv_rear = w.get_psv_rear_touch();
        VIS_SCRATCH.with(|scratch| {
            let mut vis = scratch.borrow_mut();
            let eng = host.touch_engine.lock().unwrap();
            eng.visual_states_into(solved, psv_rear, &mut vis);
        });
        solved.controls.len()
    };
    let model = w.get_pad_controls();
    let Some(vec_model) = model.as_any().downcast_ref::<VecModel<MobilePadControl>>() else {
        rebuild_pad_visuals(w, host);
        return;
    };
    if vec_model.row_count() != control_count {
        rebuild_pad_visuals(w, host);
        return;
    }
    VIS_SCRATCH.with(|scratch| {
        let vis = scratch.borrow();
        for (idx, v) in vis.iter().enumerate() {
            let Some(mut row) = vec_model.row_data(idx) else {
                continue;
            };
            let changed = row.pressed != v.pressed
                || row.latched != v.latched
                || (row.vx - v.knob_x).abs() > 1e-4
                || (row.vy - v.knob_y).abs() > 1e-4
                || (row.ring_dx - v.ring_dx).abs() > 1e-4
                || (row.ring_dy - v.ring_dy).abs() > 1e-4;
            if changed {
                row.pressed = v.pressed;
                row.latched = v.latched;
                row.vx = v.knob_x;
                row.vy = v.knob_y;
                row.ring_dx = v.ring_dx;
                row.ring_dy = v.ring_dy;
                vec_model.set_row_data(idx, row);
            }
        }
    });
}

fn hits_hud_chrome(w: &StartupWindow, px: f32, py: f32) -> bool {
    if !w.get_running() || w.get_menu() != 0 {
        return false;
    }
    if w.get_wide() {
        let has_split = w.get_touch_screen() && !w.get_screen_mode().is_empty();
        let right_span = if has_split { 164.0 } else { 88.0 };
        py <= w.get_inset_top_val() + 44.0 && px >= w.get_pad_canvas_w() - w.get_inset_right_val() - right_span
    } else {
        let bar_top = w.get_view_y_val() + w.get_view_h_val() - 2.0;
        let bar_bot = w.get_portrait_pad_top_val();
        py >= bar_top && py <= bar_bot
    }
}

pub fn bind(w: &StartupWindow, host: &Arc<Host>) {
    *TARGET.lock().unwrap() = Some(w.as_weak());
    *HOST_TARGET.lock().unwrap() = Some(Arc::downgrade(host));
    w.set_pad_controls(Rc::new(VecModel::<MobilePadControl>::default()).into());
    w.set_hardware_pad_present(host.query_hardware_gamepad());

    let stylus_finger = Rc::new(Cell::new(None));
    let stylus_on_pause = stylus_finger.clone();
    let session = host.clone();
    let weak = w.as_weak();
    w.on_pause_game(move |pause| {
        {
            let mut c = session.controls.lock().unwrap();
            c.clear_live_inputs();
            c.set_deadzone_pct(
                session.deadzone_pct.load(Ordering::Acquire).clamp(10, 50) as u8,
            );
        }
        {
            let mut eng = session.touch_engine.lock().unwrap();
            eng.clear_all();
            eng.reset_activity();
        }
        session.held_vkeys.lock().unwrap().clear();
        session.turbo_armed.store(false, Ordering::Release);
        stylus_on_pause.set(None);
        session.input.lock().unwrap().update_full(0, 0, 0, 0, 0, true);
        session.paused.store(pause, Ordering::Release);
        if let Some(w) = weak.upgrade() {
            w.set_mask(0);
            w.set_lx(0);
            w.set_ly(0);
            w.set_rx(0);
            w.set_ry(0);
            w.set_pad_idle_faded(false);
            sync_pad_layout(&w, &session);
        }
    });

    // Keep menu axes independent of P1. One action per threshold crossing.
    let menu_axes = Rc::new(RefCell::new(Controls::default()));
    let pointer = Rc::new(Cell::new(None));
    let last_hud_ports = Rc::new(Cell::new((0u16, 0i16, 0i16, 0i16, 0i16)));
    let sync_pad_and_ports = {
        let session = host.clone();
        let last_hud = Rc::clone(&last_hud_ports);
        Rc::new(move |w: &StartupWindow, dz: u8| {
            sync_pad_visuals(w, &session);
            let layout = w.get_pad_layout();
            let platform = w.get_active_platform();
            let ps_swap = w.get_ps_swap();
            let ports = {
                let mut c = session.controls.lock().unwrap();
                c.set_deadzone_pct(dz);
                let maps = session.input_maps.lock().unwrap();
                c.all_ports_state(platform.as_str(), layout, &maps, ps_swap)
            };
            session.input.lock().unwrap().update_ports(ports, false);
            let p0 = ports[0];
            if last_hud.get() != p0 {
                last_hud.set(p0);
                w.set_mask(p0.0.into());
                w.set_lx(p0.1.into());
                w.set_ly(p0.2.into());
                w.set_rx(p0.3.into());
                w.set_ry(p0.4.into());
            }
        })
    };
    let dispatch_one: Rc<dyn Fn(&StartupWindow, i32, i32, f32, f32, bool) -> Option<u8>> = {
        let session = host.clone();
        let stylus_finger = Rc::clone(&stylus_finger);
        let menu_axes = Rc::clone(&menu_axes);
        let pointer = Rc::clone(&pointer);
        let last_hud = Rc::clone(&last_hud_ports);
        let sync_pad_and_ports = Rc::clone(&sync_pad_and_ports);
        Rc::new(move |w: &StartupWindow, kind: i32, id: i32, x: f32, y: f32, defer_pad_sync: bool| -> Option<u8> {
            let scale = w.window().scale_factor();
            let position = LogicalPosition::new(x / scale, y / scale);
            let button = PointerEventButton::Left;
            if matches!(kind, 0 | 7 | 8 | 9) {
                w.set_held_direction(0);
            }
            if kind == 0 {
                w.set_pad_mode(false);
            }
            if kind == 8 {
                *menu_axes.borrow_mut() = Controls::default();
            }
            if kind == 7 {
                menu_axes.borrow_mut().unplug(id);
                session.controls.lock().unwrap().unplug(id);
                let hw = session.query_hardware_gamepad();
                w.set_hardware_pad_present(hw);
            }
            if w.get_input_capturing() && matches!(kind, 4 | 5 | 6 | 10) {
                if kind == 4 {
                    w.invoke_capture_pad_input(id, x as i32);
                }
                return None;
            }
            if matches!(kind, 4..=6 | 10) {
                let menu = !w.get_running() || w.get_menu() != 0;
                if kind == 6 && menu {
                    let mut axes = menu_axes.borrow_mut();
                    let old = axes.mask();
                    axes.stick(id, x, y);
                    let pressed = axes.mask() & !old;
                    drop(axes);
                    if pressed != 0 {
                        let direction = 1 << pressed.trailing_zeros();
                        w.set_held_direction(direction);
                        w.invoke_navigate(direction);
                    } else if i32::from(menu_axes.borrow().mask()) & w.get_held_direction() == 0 {
                        w.set_held_direction(0);
                    }
                    return None;
                }
                if kind == 10 && menu {
                    return None;
                }
                let r1_opens_menu = x == 4096. && w.get_pad_layout() == 0;
                if !matches!(kind, 6 | 10) && (menu || x == 8192. || r1_opens_menu) {
                    if kind == 4 {
                        let key = x as i32;
                        w.set_held_direction(if matches!(key, 16 | 32 | 64 | 128) {
                            key
                        } else {
                            0
                        });
                        w.invoke_navigate(key);
                    } else if w.get_held_direction() == x as i32 {
                        w.set_held_direction(0);
                    }
                    return None;
                }
                *menu_axes.borrow_mut() = Controls::default();
            }
            if kind == 9 {
                if !w.invoke_system_back() {
                    let _ = slint::quit_event_loop();
                }
                return None;
            }

            if matches!(kind, 3 | 8) {
                stylus_finger.set(None);
                session.input.lock().unwrap().set_pointer(None);
                session.touch_engine.lock().unwrap().clear_all();
                session.held_vkeys.lock().unwrap().clear();
                sync_pad_visuals(w, &session);
                if pointer.take().is_some() {
                    let outside = LogicalPosition::new(-100., -100.);
                    w.window()
                        .dispatch_event(WindowEvent::PointerMoved { position: outside });
                    w.window().dispatch_event(WindowEvent::PointerReleased {
                        position: outside,
                        button,
                    });
                    w.window().dispatch_event(WindowEvent::PointerExited);
                }
            } else if kind <= 2 {
                // Slint 单指针交互：非游玩态 / 菜单弹窗态 / 点击右上或中条 HUD 按钮
                let slint_ui_hit = !w.get_running()
                    || w.get_menu() != 0
                    || (kind == 0 && hits_hud_chrome(w, position.x, position.y));
                if kind == 0 && slint_ui_hit {
                    if pointer.get().is_none() {
                        pointer.set(Some(id));
                        w.window()
                            .dispatch_event(WindowEvent::PointerPressed { position, button });
                    }
                    return None;
                }
                if pointer.get() == Some(id) {
                    if kind == 2 {
                        pointer.set(None);
                        w.window()
                            .dispatch_event(WindowEvent::PointerReleased { position, button });
                    } else {
                        w.window()
                            .dispatch_event(WindowEvent::PointerMoved { position });
                    }
                    return None;
                }

                // 优先级 2：虚拟手柄多指引擎（游玩态且菜单关闭且虚拟手柄可见）
                let in_play = w.get_running()
                    && w.get_menu() == 0
                    && session.ready.load(Ordering::Acquire);
                if in_play && w.get_pad_visible() {
                    let now_ms = monotonic_ms();
                    let dz = w.get_deadzone_pct().clamp(10, 50) as u8;
                    let diag = session.diagonal_bias.load(Ordering::Acquire) as u8;
                    let float_stick = session.floating_stick.load(Ordering::Acquire);
                    let chord = session.chord_bridge.load(Ordering::Acquire);
                    let haptic_lvl = session.haptic_level.load(Ordering::Acquire) as u8;
                    let mut haptics = Vec::new();
                    let mut actions = Vec::new();
                    let mut snap_res = None;
                    let mut claimed = false;

                    {
                        let solved_guard = session.solved_layout.lock().unwrap();
                        if let Some(solved) = solved_guard.as_ref() {
                            let mut eng = session.touch_engine.lock().unwrap();
                            eng.deadzone_pct = dz;
                            eng.diagonal_bias = diag;
                            eng.floating_stick = float_stick;
                            eng.chord_bridge = chord;
                            claimed = match kind {
                                0 => {
                                    if stylus_finger.get() == Some(id) {
                                        false
                                    } else {
                                        eng.on_pointer_down(id, position.x, position.y, now_ms, solved)
                                    }
                                }
                                1 => eng.on_pointer_move(id, position.x, position.y, now_ms, solved),
                                2 => eng.on_pointer_up(id, now_ms),
                                _ => false,
                            };
                            if claimed {
                                haptics = std::mem::take(&mut eng.pending_haptics);
                                actions = std::mem::take(&mut eng.pending_actions);
                                snap_res = Some(eng.snapshot(solved));
                            }
                        }
                    }

                    if claimed {
                        if w.get_pad_idle_faded() {
                            w.set_pad_idle_faded(false);
                        }
                        for h in haptics {
                            let k = match h {
                                HapticEvent::LatchToggle => 1,
                                _ => 0,
                            };
                            session.trigger_touch_haptic(haptic_lvl, k);
                        }
                        for act in actions {
                            match act {
                                PadAction::ToggleSplitScreen => w.invoke_cycle_screen_mode(),
                                PadAction::ToggleFlashBar => {
                                    let prev = session.flash_collapsed.load(Ordering::Acquire);
                                    session.flash_collapsed.store(!prev, Ordering::Release);
                                    sync_pad_layout(w, &session);
                                }
                                PadAction::ToggleSoftKeyboard => {
                                    let next = !session.soft_ime_open.load(Ordering::Acquire);
                                    session.show_soft_input(next);
                                }
                                PadAction::TogglePsvRearLatch => w.invoke_toggle_psv_rear_touch(),
                            }
                        }
                        if let Some(snap) = snap_res {
                            session.turbo_armed.store(snap.turbo_armed, Ordering::Release);
                            *session.held_vkeys.lock().unwrap() = snap.held_keys.clone();
                            session.controls.lock().unwrap().set_touch_snapshot(
                                snap.bits, snap.lx, snap.ly, snap.rx, snap.ry,
                            );
                        }
                        if defer_pad_sync {
                            return Some(dz);
                        }
                        sync_pad_and_ports(w, dz);
                        return None;
                    }
                }

                // 优先级 3：触屏指针 / 手写笔交互（NDS / 3DS / Wii U / PSV / Flash）
                let touch_viewport = in_play && w.get_touch_screen();
                if touch_viewport {
                    let frame = w.get_frame();
                    let fsz = frame.size();
                    let vw = w.get_view_w_val();
                    let vh = w.get_view_h_val();
                    let mut vx = w.get_view_x_val();
                    let mut vy = w.get_view_y_val();
                    let mut rw = vw;
                    let mut rh = vh;
                    let dw = w.get_frame_display_w();
                    let dh = w.get_frame_display_h();
                    if dw > 0.0 && dh > 0.0 {
                        rw = dw.min(vw);
                        rh = dh.min(vh);
                        vx += (vw - rw) * 0.5;
                        vy += (vh - rh) * 0.5;
                    }
                    let (eff_fw, eff_fh) = if dw > 0.0 && dh > 0.0 {
                        (rw.max(1.0), rh.max(1.0))
                    } else {
                        (fsz.width as f32, fsz.height as f32)
                    };
                    if kind == 0 && stylus_finger.get().is_none() {
                        if let Some(pt) = map_viewport_pointer(
                            position.x,
                            position.y,
                            vx,
                            vy,
                            rw,
                            rh,
                            eff_fw,
                            eff_fh,
                            true,
                        ) {
                            stylus_finger.set(Some(id));
                            session.input.lock().unwrap().set_pointer(Some(pt));
                            return None;
                        }
                    } else if stylus_finger.get() == Some(id) {
                        if kind == 2 {
                            stylus_finger.set(None);
                            session.input.lock().unwrap().set_pointer(None);
                        } else {
                            let pt = map_viewport_pointer(
                                position.x,
                                position.y,
                                vx,
                                vy,
                                rw,
                                rh,
                                eff_fw,
                                eff_fh,
                                false,
                            );
                            session.input.lock().unwrap().set_pointer(pt);
                        }
                        return None;
                    }
                } else if stylus_finger.take().is_some() {
                    session.input.lock().unwrap().set_pointer(None);
                }
                return None;
            }

            // 实体手柄按键/摇杆/设备拔插更新
            let layout = w.get_pad_layout();
            let platform = w.get_active_platform();
            let ps_swap = w.get_ps_swap();
            let dz = w.get_deadzone_pct().clamp(10, 50) as u8;
            let ports = {
                let mut c = session.controls.lock().unwrap();
                c.set_deadzone_pct(dz);
                if kind == 8
                    || !w.get_running()
                    || w.get_menu() != 0
                    || !session.ready.load(Ordering::Acquire)
                {
                    c.clear_live_inputs();
                } else {
                    match kind {
                        3 => c.cancel(),
                        4 | 5 => c.raw_pad_key(id, x as u32, kind == 4),
                        6 => c.stick(id, x, y),
                        10 => c.right_stick(id, x, y),
                        7 => c.unplug(id),
                        _ => return None,
                    }
                }
                let maps = session.input_maps.lock().unwrap();
                c.all_ports_state(platform.as_str(), layout, &maps, ps_swap)
            };
            session
                .input
                .lock()
                .unwrap()
                .update_ports(ports, matches!(kind, 3 | 7 | 8));
            let p0 = ports[0];
            if last_hud.get() != p0 || matches!(kind, 3 | 7 | 8) {
                last_hud.set(p0);
                w.set_mask(p0.0.into());
                w.set_lx(p0.1.into());
                w.set_ly(p0.2.into());
                w.set_rx(p0.3.into());
                w.set_ry(p0.4.into());
            }
            None
        })
    };
    {
        let dispatch = Rc::clone(&dispatch_one);
        let sync = Rc::clone(&sync_pad_and_ports);
        RAW_BATCH_HANDLER.with(move |cell| {
            *cell.borrow_mut() = Some(Rc::new(move |w, batch| {
                let mut pending_sync_dz: Option<u8> = None;
                for (idx, &(kind, id, x, y)) in batch.iter().enumerate() {
                    let next_is_move = batch.get(idx + 1).is_some_and(|n| n.0 == 1);
                    let defer = kind == 1 && next_is_move;
                    if let Some(dz) = dispatch(w, kind, id, x, y, defer) {
                        pending_sync_dz = Some(dz);
                    } else if !defer {
                        pending_sync_dz = None;
                    }
                }
                if let Some(dz) = pending_sync_dz {
                    sync(w, dz);
                }
            }));
        });
    }
    let weak = w.as_weak();
    w.on_raw(move |kind, id, x, y| {
        let Some(w) = weak.upgrade() else { return };
        let _ = dispatch_one(&w, kind, id, x, y, false);
    });
}

// Read only coarse UI state from the instrumentation thread, never a title or credential.
#[cfg(debug_assertions)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_retrobox_GameInputInstrumentedTest_menuState(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JClass<'_>,
) -> i32 {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let target = TARGET.lock().unwrap().clone();
    let Some(w) = target else { return -1 };
    if w.upgrade_in_event_loop(move |w| {
        let state = if w.get_busy() {
            -1
        } else if w.get_running() {
            10 + w.get_menu()
        } else if w.get_settings() {
            4
        } else if w.get_detail() >= 0 {
            3
        } else {
            w.get_tab()
        };
        let _ = tx.try_send(state);
    })
    .is_err()
    {
        return -1;
    }
    rx.recv_timeout(std::time::Duration::from_millis(500))
        .unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_trailing_move_events_per_pointer_without_reordering_edges() {
        PENDING_EVENTS.lock().unwrap().clear();
        FLUSH_PENDING.store(false, Ordering::Release);

        assert!(push_pending_event(0, 1, 10.0, 20.0));
        assert!(!push_pending_event(1, 1, 11.0, 21.0));
        assert!(!push_pending_event(1, 2, 50.0, 60.0));
        assert!(!push_pending_event(1, 1, 15.0, 25.0));
        assert!(!push_pending_event(2, 1, 15.0, 25.0));
        assert!(!push_pending_event(1, 1, 16.0, 26.0));

        let drained = std::mem::take(&mut *PENDING_EVENTS.lock().unwrap());
        FLUSH_PENDING.store(false, Ordering::Release);
        assert_eq!(
            drained,
            vec![
                (0, 1, 10.0, 20.0),
                (1, 2, 50.0, 60.0),
                (1, 1, 15.0, 25.0),
                (2, 1, 15.0, 25.0),
                (1, 1, 16.0, 26.0),
            ]
        );
    }
}
