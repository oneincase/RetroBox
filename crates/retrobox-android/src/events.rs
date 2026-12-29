use super::{session::Host, StartupWindow};
use crate::input::{
    hit_layout_rich, left_stick_axes_for, map_viewport_pointer, right_stick_axes_for, Controls,
    HitResult,
};
use slint::{
    platform::{Key, PointerEventButton, WindowEvent},
    ComponentHandle, LogicalPosition, SharedString, Weak,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{atomic::Ordering, Arc, Mutex},
};

static TARGET: Mutex<Option<Weak<StartupWindow>>> = Mutex::new(None);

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
    if let Some(w) = TARGET.lock().unwrap().as_ref() {
        let _ = w.upgrade_in_event_loop(move |w| w.invoke_raw(kind, id, x, y));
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
        let _ = w.upgrade_in_event_loop(move |w| match action {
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
        });
    }
}

pub fn bind(w: &StartupWindow, host: &Arc<Host>) {
    *TARGET.lock().unwrap() = Some(w.as_weak());
    let stylus_finger = Rc::new(Cell::new(None));
    let stylus_on_pause = stylus_finger.clone();
    let session = host.clone();
    let weak = w.as_weak();
    w.on_pause_game(move |pause| {
        let mut c = session.controls.lock().unwrap();
        c.clear_live_inputs();
        c.set_deadzone_pct(
            session.deadzone_pct.load(Ordering::Acquire).clamp(10, 50) as u8,
        );
        drop(c);
        stylus_on_pause.set(None);
        session.input.lock().unwrap().update_full(0, 0, 0, 0, 0, true);
        session.paused.store(pause, Ordering::Release);
        if let Some(w) = weak.upgrade() {
            w.set_mask(0);
            w.set_lx(0);
            w.set_ly(0);
            w.set_rx(0);
            w.set_ry(0);
        }
    });
    // Keep menu axes independent of P1. One action per threshold crossing.
    let menu_axes = RefCell::new(Controls::default());
    let pointer = Cell::new(None);
    let session = host.clone();
    let weak = w.as_weak();
    w.on_raw(move |kind, id, x, y| {
        let Some(w) = weak.upgrade() else { return };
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
        }
        if w.get_input_capturing() && matches!(kind, 4 | 5 | 6 | 10) {
            if kind == 4 {
                w.invoke_capture_pad_input(id, x as i32);
            }
            return;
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
                return;
            }
            if kind == 10 && menu {
                return;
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
                return;
            }
            *menu_axes.borrow_mut() = Controls::default();
        }
        if kind == 9 {
            if !w.invoke_system_back() {
                let _ = slint::quit_event_loop();
            }
            return;
        }
        // Only a single non-pad finger drives library and menu widgets.
        if matches!(kind, 3 | 8) {
            stylus_finger.set(None);
            session.input.lock().unwrap().set_pointer(None);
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
            let touch_viewport = w.get_running()
                && w.get_menu() == 0
                && w.get_touch_screen()
                && session.ready.load(Ordering::Acquire);
            if touch_viewport {
                let frame = w.get_frame();
                let fsz = frame.size();
                let vw = w.get_view_w();
                let vh = w.get_view_h();
                let mut vx = w.get_view_x();
                let mut vy = w.get_view_y();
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
                if kind == 0 && stylus_finger.get().is_none() {
                    if let Some(pt) = map_viewport_pointer(
                        position.x,
                        position.y,
                        vx,
                        vy,
                        rw,
                        rh,
                        fsz.width as f32,
                        fsz.height as f32,
                        true,
                    ) {
                        stylus_finger.set(Some(id));
                        session.input.lock().unwrap().set_pointer(Some(pt));
                        return;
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
                            fsz.width as f32,
                            fsz.height as f32,
                            false,
                        );
                        session.input.lock().unwrap().set_pointer(pt);
                    }
                    return;
                }
            } else if stylus_finger.take().is_some() {
                session.input.lock().unwrap().set_pointer(None);
            }
            if kind == 0 && (!w.get_running() || w.get_menu() != 0 || position.y < w.get_pad_top())
            {
                if pointer.get().is_none() {
                    pointer.set(Some(id));
                    w.window()
                        .dispatch_event(WindowEvent::PointerPressed { position, button });
                }
                return;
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
                return;
            }
        }
        let layout = w.get_pad_layout();
        let platform = w.get_active_platform().to_string();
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
                let rx_rel = position.x - w.get_side();
                let ry_rel = position.y - w.get_pad_top();
                let pad_w = w.get_pad_width();
                let unit = w.get_unit();
                let pad_h = w.get_pad_bottom() - w.get_pad_top();
                let analog_mode = w.get_analog_active();
                match kind {
                    0 => match hit_layout_rich(rx_rel, ry_rel, pad_w, unit, pad_h, layout, analog_mode) {
                        HitResult::Buttons(mask) => c.touch(id, Some(mask)),
                        HitResult::LeftStick(lx, ly) => c.touch_left_analog(id, Some((lx, ly))),
                        HitResult::RightStick(rx, ry) => c.touch_right_analog(id, Some((rx, ry))),
                        HitResult::ToggleLeftMode => {
                            let next = !analog_mode;
                            w.set_analog_active(next);
                            session.analog_mode.store(next, Ordering::Release);
                        }
                    },
                    1 if c.owns_left_stick(id) => {
                        let (lx, ly) = left_stick_axes_for(layout, rx_rel, ry_rel, unit, 42.0);
                        c.touch_left_analog(id, Some((lx, ly)));
                    }
                    1 if c.owns_right_stick(id) => {
                        let (rx, ry) = right_stick_axes_for(layout, rx_rel, ry_rel, pad_w, unit, 42.0);
                        c.touch_right_analog(id, Some((rx, ry)));
                    }
                    1 if c.has(id) => match hit_layout_rich(rx_rel, ry_rel, pad_w, unit, pad_h, layout, analog_mode) {
                        HitResult::Buttons(mask) => c.touch(id, Some(mask)),
                        HitResult::LeftStick(lx, ly) => c.touch_left_analog(id, Some((lx, ly))),
                        HitResult::RightStick(rx, ry) => c.touch_right_analog(id, Some((rx, ry))),
                        HitResult::ToggleLeftMode => c.touch(id, Some(0)),
                    },
                    2 => c.touch(id, None),
                    3 => c.cancel(),
                    4 | 5 => c.raw_pad_key(id, x as u32, kind == 4),
                    6 => c.stick(id, x, y),
                    10 => c.right_stick(id, x, y),
                    7 => c.unplug(id),
                    _ => return,
                }
            }
            let maps = session.input_maps.lock().unwrap();
            c.all_ports_state(&platform, layout, &maps, ps_swap)
        };
        session
            .input
            .lock()
            .unwrap()
            .update_ports(ports, matches!(kind, 3 | 7 | 8));
        let (mask, lx, ly, rx, ry) = ports[0];
        w.set_mask(mask.into());
        w.set_lx(lx.into());
        w.set_ly(ly.into());
        w.set_rx(rx.into());
        w.set_ry(ry.into());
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
