//! 无边框窗口跨平台拖拽轨迹计算与退出前自动保存确认流。

use super::*;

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

#[doc(hidden)]
pub fn compute_drag_target_logical(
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

pub(crate) fn bind_window_exit_controls(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    session: &ui_io::Session,
    io: &ui_io::UiIo,
    netplay: &super::netplay::SharedNetplayUi,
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
            if !ui.get_capturing_action().is_empty() {
                ui.set_capturing_action("".into());
                ui.set_capturing_target("".into());
            }
            let (has_game, is_lan, can_save) = {
                let rt = runtime.borrow();
                (
                    rt.has_game(),
                    rt.is_lan_match(),
                    rt.supports_save_state() && !rt.is_lan_match(),
                )
            };
            if has_game && !ui.get_pause_open() && !is_lan {
                runtime.borrow().audio.flush();
                runtime.borrow().set_sim_paused(true);
                paused_for_exit.set(true);
            } else {
                if has_game && is_lan {
                    let mut rt = runtime.borrow_mut();
                    rt.clear_controls();
                    rt.input.clear_for_netplay_resume();
                }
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
                rt.clear_controls();
                if rt.is_lan_match() {
                    rt.input.clear_for_netplay_resume();
                } else {
                    if rt.platform == "psv" && ui.get_psv_rear_touch() {
                        rt.input.set_virtual_button(12, true);
                    }
                    rt.set_sim_paused(false);
                }
            }
        }
    });

    ui.on_confirm_app_exit({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let session = session.clone();
        let io = io.clone();
        let netplay = Arc::clone(netplay);
        let exit_allowed = Arc::clone(&exit_allowed);
        move |save_first| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_busy() {
                return;
            }
            // 事件循环结束后由 DesktopSession 统一等待后台落盘。
            fn finish_quit(ui: &AppWindow, exit_allowed: &Arc<AtomicBool>) {
                exit_allowed.store(true, Ordering::Release);
                ui.set_app_exit_confirm_open(false);
                let _ = ui.window().hide();
                let _ = slint::quit_event_loop();
            }
            let (has_game, is_lan, can_save) = {
                let rt = runtime.borrow();
                (
                    rt.has_game(),
                    rt.is_lan_match(),
                    rt.supports_save_state() && !rt.is_lan_match(),
                )
            };
            let netplay_active = netplay.lock().unwrap().coordinator.is_active();
            if is_lan || netplay_active {
                let exit_allowed_inner = Arc::clone(&exit_allowed);
                super::netplay::shutdown_for_app_exit(&ui, &runtime, &netplay, &io, move |ui| {
                    finish_quit(ui, &exit_allowed_inner);
                });
            } else if save_first && has_game && can_save {
                let session_inner = session.clone();
                let exit_allowed_inner = Arc::clone(&exit_allowed);
                session.save_for_app_exit(&ui, &runtime.borrow(), move |ui, rt, saved| {
                    if saved {
                        let exit_allowed_done = Arc::clone(&exit_allowed_inner);
                        session_inner.shutdown_active_game(ui, rt, move |ui| {
                            finish_quit(ui, &exit_allowed_done);
                        });
                    } else {
                        ui.set_app_exit_save_failed(true);
                        ui.set_app_exit_focus(1);
                    }
                });
            } else if has_game {
                let exit_allowed_inner = Arc::clone(&exit_allowed);
                session.shutdown_active_game(&ui, &runtime, move |ui| {
                    finish_quit(ui, &exit_allowed_inner);
                });
            } else {
                finish_quit(&ui, &exit_allowed);
            }
        }
    });
}

