use super::{session::Host, StartupWindow};
use crate::input::{hit, Controls};
use slint::{
    platform::{PointerEventButton, WindowEvent},
    ComponentHandle, LogicalPosition, Weak,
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

pub fn bind(w: &StartupWindow, host: &Arc<Host>) {
    *TARGET.lock().unwrap() = Some(w.as_weak());
    let controls = Rc::new(RefCell::new(Controls::default()));
    let state = controls.clone();
    let session = host.clone();
    let weak = w.as_weak();
    w.on_pause_game(move |pause| {
        *state.borrow_mut() = Controls::default();
        session.input.lock().unwrap().update(0, true);
        session.paused.store(pause, Ordering::Release);
        if let Some(w) = weak.upgrade() {
            w.set_mask(0);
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
        }
        if matches!(kind, 4..=6) {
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
            if kind != 6 && (menu || x >= 512.) {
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
            let text: slint::SharedString = slint::platform::Key::Back.into();
            let result = w
                .window()
                .dispatch_event_with_result(WindowEvent::KeyPressed { text: text.clone() });
            w.window().dispatch_event(WindowEvent::KeyReleased { text });
            if !matches!(
                result,
                Ok(slint::platform::WindowEventDispatchResult::Accepted)
            ) {
                let _ = slint::quit_event_loop();
            }
            return;
        }
        // Only a single non-pad finger drives library and menu widgets.
        if matches!(kind, 3 | 8) {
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
        let mut c = controls.borrow_mut();
        if kind == 8
            || !w.get_running()
            || w.get_menu() != 0
            || !session.ready.load(Ordering::Acquire)
        {
            *c = Controls::default();
        } else {
            match kind {
                0 | 1 if kind == 0 || c.has(id) => {
                    let mask = hit(
                        position.x - w.get_side(),
                        position.y - w.get_pad_top(),
                        w.get_pad_width(),
                        w.get_unit(),
                        w.get_pad_bottom() - w.get_pad_top(),
                    );
                    c.touch(id, Some(mask));
                }
                2 => c.touch(id, None),
                3 => c.cancel(),
                4 | 5 => c.key(id, x as u16, kind == 4),
                6 => c.stick(id, x, y),
                7 => c.unplug(id),
                _ => return,
            }
        }
        let mask = c.mask();
        session
            .input
            .lock()
            .unwrap()
            .update(mask, matches!(kind, 3 | 7 | 8));
        w.set_mask(mask.into());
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
