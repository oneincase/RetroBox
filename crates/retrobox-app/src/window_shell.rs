//! 跨平台无边框窗口增强（Windows / Linux）：
//! 防止窗口最大化后系统重新绘制原生标题栏（`WS_CAPTION` / X11 & Wayland 装饰）
//! 并确保最大化尺寸严格贴合显示器工作区（不遮挡任务栏）。

use crate::AppWindow;

/// 是否通过环境变量或无混成器 X11 环境启用原生系统窗口边框。
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
pub(crate) fn use_native_frame() -> bool {
    if let Ok(raw) = std::env::var("RETROBOX_WINDOW_DECORATED") {
        return raw.trim() == "1";
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_some() {
            return !imp::has_x11_compositor();
        }
    }
    false
}

/// 根据显示器工作区 `work` 与总区 `monitor`（均为 `(left, top, right, bottom)`）
/// 计算 `MINMAXINFO` 所需的 `ptMaxPosition` 与 `ptMaxSize`。
#[doc(hidden)]
#[allow(dead_code)]
pub fn compute_work_area_minmax(
    work: (i32, i32, i32, i32),
    monitor: (i32, i32, i32, i32),
) -> ((i32, i32), (i32, i32)) {
    let pos_x = work.0 - monitor.0;
    let pos_y = work.1 - monitor.1;
    let size_w = (work.2 - work.0).max(1);
    let size_h = (work.3 - work.1).max(1);
    ((pos_x, pos_y), (size_w, size_h))
}

/// 从 `GWL_STYLE` 位掩码中剥离 `WS_CAPTION`（`0x00C0_0000`），保留尺寸调节与系统菜单位。
#[doc(hidden)]
#[allow(dead_code)]
pub fn strip_caption_style_bits(style: usize, ws_caption: u32) -> usize {
    style & !(ws_caption as usize)
}

/// 生成 `_MOTIF_WM_HINTS` 禁用标题栏/边框装饰的 5 元素负载（`flags = 2, decorations = 0`）。
#[doc(hidden)]
#[allow(dead_code)]
pub fn motif_frameless_hints_payload() -> [usize; 5] {
    [2, 0, 0, 0, 0]
}

/// 注册无边框窗口原生补丁：Windows 剥离 `WS_CAPTION` 并托管工作区最大化，
/// Linux 补齐 `_MOTIF_WM_HINTS` 与 `_GTK_HIDE_TITLEBAR_WHEN_MAXIMIZED` 并在最大化状态切换时重申 `decorations(false)`。
pub(crate) fn configure_frameless_window(ui: &AppWindow, decorated: bool) {
    if decorated {
        return;
    }
    imp::install(ui);
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{compute_work_area_minmax, strip_caption_style_bits};
    use crate::AppWindow;
    use slint::ComponentHandle;
    use slint::winit_030::winit::event::WindowEvent;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::winit_030::{EventResult, WinitWindowAccessor};
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::rc::Rc;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, GetWindowThreadProcessId, IsZoomed, MINMAXINFO,
        NCCALCSIZE_PARAMS, STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WM_GETMINMAXINFO,
        WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCPAINT, WM_STYLECHANGING, WS_CAPTION,
    };

    const FRAMELESS_SUBCLASS_ID: usize = 0x5242_4652;

    pub(super) fn install(ui: &AppWindow) {
        let weak = ui.as_weak();
        let _ = slint::spawn_local(async move {
            let Some(ui) = weak.upgrade() else { return };
            if let Ok(win) = ui.window().winit_window().await {
                apply(&win);
            }
        });

        let applied = Rc::new(Cell::new(false));
        ui.window().on_winit_window_event({
            let applied = Rc::clone(&applied);
            move |slint_win, event| {
                if !applied.get()
                    || matches!(
                        event,
                        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
                    )
                {
                    slint_win.with_winit_window(|win| {
                        apply(win);
                        applied.set(true);
                    });
                }
                EventResult::Propagate
            }
        });
    }

    fn apply(win: &slint::winit_030::winit::window::Window) {
        let Ok(handle) = win.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            return;
        };
        let hwnd = raw.hwnd.get() as *mut c_void as HWND;
        if hwnd.is_null() {
            return;
        }
        unsafe {
            if GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) != GetCurrentThreadId() {
                return;
            }
            let _ = SetWindowSubclass(
                hwnd,
                Some(frameless_subclass_proc),
                FRAMELESS_SUBCLASS_ID,
                0,
            );
            strip_caption_if_needed(hwnd);
        }
    }

    unsafe fn strip_caption_if_needed(hwnd: HWND) {
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as usize;
            let cleaned = strip_caption_style_bits(style, WS_CAPTION);
            if cleaned != style {
                SetWindowLongPtrW(hwnd, GWL_STYLE, cleaned as isize);
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    unsafe fn monitor_info(hwnd: HWND) -> Option<MONITORINFO> {
        unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if monitor.is_null() {
                return None;
            }
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            (GetMonitorInfoW(monitor, &mut mi) != 0).then_some(mi)
        }
    }

    unsafe extern "system" fn frameless_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        uid_subclass: usize,
        _dw_ref_data: usize,
    ) -> LRESULT {
        unsafe {
            match msg {
                WM_STYLECHANGING if wparam == GWL_STYLE as usize && lparam != 0 => {
                    let styles = &mut *(lparam as *mut STYLESTRUCT);
                    styles.styleNew &= !WS_CAPTION;
                    DefSubclassProc(hwnd, msg, wparam, lparam)
                }
                WM_GETMINMAXINFO if lparam != 0 => {
                    let result = DefSubclassProc(hwnd, msg, wparam, lparam);
                    if let Some(mi) = monitor_info(hwnd) {
                        let ((px, py), (sw, sh)) = compute_work_area_minmax(
                            (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom),
                            (
                                mi.rcMonitor.left,
                                mi.rcMonitor.top,
                                mi.rcMonitor.right,
                                mi.rcMonitor.bottom,
                            ),
                        );
                        let mmi = &mut *(lparam as *mut MINMAXINFO);
                        mmi.ptMaxPosition = POINT { x: px, y: py };
                        mmi.ptMaxSize = POINT { x: sw, y: sh };
                    }
                    result
                }
                WM_NCCALCSIZE if wparam != 0 && lparam != 0 => {
                    if IsZoomed(hwnd) != 0 {
                        if let Some(mi) = monitor_info(hwnd) {
                            let params = &mut *(lparam as *mut NCCALCSIZE_PARAMS);
                            params.rgrc[0] = mi.rcWork;
                        }
                    }
                    0
                }
                WM_NCACTIVATE => 1,
                WM_NCPAINT => 0,
                WM_NCDESTROY => {
                    let _ = RemoveWindowSubclass(hwnd, Some(frameless_subclass_proc), uid_subclass);
                    DefSubclassProc(hwnd, msg, wparam, lparam)
                }
                _ => DefSubclassProc(hwnd, msg, wparam, lparam),
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::motif_frameless_hints_payload;
    use crate::AppWindow;
    use slint::ComponentHandle;
    use slint::winit_030::winit::event::WindowEvent;
    use slint::winit_030::winit::raw_window_handle::{
        HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
    };
    use slint::winit_030::{EventResult, WinitWindowAccessor};
    use std::cell::Cell;
    use std::ffi::{c_char, c_int, c_uchar, c_ulong, c_void};
    use std::rc::Rc;
    use std::sync::OnceLock;

    const PROP_MODE_REPLACE: c_int = 0;
    const XA_CARDINAL: c_ulong = 6;

    struct X11Api {
        open_display: unsafe extern "C" fn(*const c_char) -> *mut c_void,
        close_display: unsafe extern "C" fn(*mut c_void) -> c_int,
        get_selection_owner: unsafe extern "C" fn(*mut c_void, c_ulong) -> c_ulong,
        intern_atom: unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_ulong,
        change_property: unsafe extern "C" fn(
            *mut c_void,
            c_ulong,
            c_ulong,
            c_ulong,
            c_int,
            c_int,
            *const c_uchar,
            c_int,
        ) -> c_int,
        flush: unsafe extern "C" fn(*mut c_void) -> c_int,
    }

    static X11_API: OnceLock<Option<X11Api>> = OnceLock::new();

    fn load_x11_api() -> Option<&'static X11Api> {
        X11_API
            .get_or_init(|| unsafe {
                let handle = libc::dlopen(
                    b"libX11.so.6\0".as_ptr().cast::<c_char>(),
                    libc::RTLD_LAZY | libc::RTLD_LOCAL,
                );
                if handle.is_null() {
                    return None;
                }
                let open_sym = libc::dlsym(handle, b"XOpenDisplay\0".as_ptr().cast::<c_char>());
                let close_sym = libc::dlsym(handle, b"XCloseDisplay\0".as_ptr().cast::<c_char>());
                let owner_sym =
                    libc::dlsym(handle, b"XGetSelectionOwner\0".as_ptr().cast::<c_char>());
                let intern_sym = libc::dlsym(handle, b"XInternAtom\0".as_ptr().cast::<c_char>());
                let change_sym =
                    libc::dlsym(handle, b"XChangeProperty\0".as_ptr().cast::<c_char>());
                let flush_sym = libc::dlsym(handle, b"XFlush\0".as_ptr().cast::<c_char>());
                if open_sym.is_null()
                    || close_sym.is_null()
                    || owner_sym.is_null()
                    || intern_sym.is_null()
                    || change_sym.is_null()
                    || flush_sym.is_null()
                {
                    return None;
                }
                Some(X11Api {
                    open_display: std::mem::transmute(open_sym),
                    close_display: std::mem::transmute(close_sym),
                    get_selection_owner: std::mem::transmute(owner_sym),
                    intern_atom: std::mem::transmute(intern_sym),
                    change_property: std::mem::transmute(change_sym),
                    flush: std::mem::transmute(flush_sym),
                })
            })
            .as_ref()
    }

    pub(super) fn has_x11_compositor() -> bool {
        let Some(api) = load_x11_api() else {
            return true;
        };
        unsafe {
            let dpy = (api.open_display)(std::ptr::null());
            if dpy.is_null() {
                return true;
            }
            let cm_atom = (api.intern_atom)(
                dpy,
                b"_NET_WM_CM_S0\0".as_ptr().cast::<c_char>(),
                0,
            );
            let owner = if cm_atom != 0 {
                (api.get_selection_owner)(dpy, cm_atom)
            } else {
                0
            };
            (api.close_display)(dpy);
            owner != 0
        }
    }

    pub(super) fn install(ui: &AppWindow) {
        let weak = ui.as_weak();
        let _ = slint::spawn_local(async move {
            let Some(ui) = weak.upgrade() else { return };
            if let Ok(win) = ui.window().winit_window().await {
                apply(&win);
            }
        });

        let last_maximized: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
        ui.window().on_winit_window_event({
            let last_maximized = Rc::clone(&last_maximized);
            move |slint_win, event| {
                if matches!(event, WindowEvent::Resized(_) | WindowEvent::Focused(_)) {
                    slint_win.with_winit_window(|win| {
                        let max_now = win.is_maximized();
                        if last_maximized.get() != Some(max_now) {
                            last_maximized.set(Some(max_now));
                            apply(win);
                        }
                    });
                }
                EventResult::Propagate
            }
        });
    }

    fn apply(win: &slint::winit_030::winit::window::Window) {
        win.set_decorations(false);
        let (Ok(win_handle), Ok(disp_handle)) = (win.window_handle(), win.display_handle()) else {
            return;
        };
        let (RawWindowHandle::Xlib(xwin), RawDisplayHandle::Xlib(xdisp)) =
            (win_handle.as_raw(), disp_handle.as_raw())
        else {
            return;
        };
        let Some(display) = xdisp.display else {
            return;
        };
        let Some(api) = load_x11_api() else {
            return;
        };
        let dpy = display.as_ptr();
        let window_id = xwin.window as c_ulong;
        unsafe {
            let motif_atom = (api.intern_atom)(
                dpy,
                b"_MOTIF_WM_HINTS\0".as_ptr().cast::<c_char>(),
                0,
            );
            if motif_atom != 0 {
                let raw = motif_frameless_hints_payload();
                let payload: [c_ulong; 5] = [
                    raw[0] as c_ulong,
                    raw[1] as c_ulong,
                    raw[2] as c_ulong,
                    raw[3] as c_ulong,
                    raw[4] as c_ulong,
                ];
                (api.change_property)(
                    dpy,
                    window_id,
                    motif_atom,
                    motif_atom,
                    32,
                    PROP_MODE_REPLACE,
                    payload.as_ptr().cast::<c_uchar>(),
                    payload.len() as c_int,
                );
            }
            let gtk_hide_atom = (api.intern_atom)(
                dpy,
                b"_GTK_HIDE_TITLEBAR_WHEN_MAXIMIZED\0"
                    .as_ptr()
                    .cast::<c_char>(),
                0,
            );
            if gtk_hide_atom != 0 {
                let hide_value: [c_ulong; 1] = [1];
                (api.change_property)(
                    dpy,
                    window_id,
                    gtk_hide_atom,
                    XA_CARDINAL,
                    32,
                    PROP_MODE_REPLACE,
                    hide_value.as_ptr().cast::<c_uchar>(),
                    1,
                );
            }
            (api.flush)(dpy);
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use crate::AppWindow;
    use slint::ComponentHandle;
    use slint::winit_030::WinitWindowAccessor;

    pub(super) fn install(ui: &AppWindow) {
        let weak = ui.as_weak();
        let _ = slint::spawn_local(async move {
            let Some(ui) = weak.upgrade() else { return };
            if let Ok(win) = ui.window().winit_window().await {
                crate::macos_shell::configure_frameless_fullscreen(&win);
            }
        });
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
mod imp {
    use crate::AppWindow;

    pub(super) fn install(_ui: &AppWindow) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frameless_helpers_produce_valid_geometry_and_hints() {
        assert_eq!(compute_work_area_minmax((10, 20, 1930, 1060), (0, 0, 1920, 1080)), ((10, 20), (1920, 1040)));
        assert_eq!(strip_caption_style_bits(0x00FF_0000, 0x00C0_0000), 0x003F_0000);
        assert_eq!(motif_frameless_hints_payload(), [2, 0, 0, 0, 0]);
    }
}
