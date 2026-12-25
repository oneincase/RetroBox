//! Windows WGL 离线隐藏窗口无头 OpenGL 上下文后端。
//!
//! - 通过一次性注册的隐藏 dummy `HWND`（无 `WS_VISIBLE`）提供可绑定 GL ICD 的 `HDC`。
//! - 尝试 `wglCreateContextAttribsARB`（请求 Core/Compat profile）并按需回退 Legacy WGL。
//! - `raw_proc_address` 先走 `wglGetProcAddress`（过滤 `-1/1/2/3` 哨兵值），再回退 `opengl32.dll` 的 `GetProcAddress`（覆盖 GL 1.1 符号）。

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::OnceLock;

use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    Graphics::{
        Gdi::{GetDC, ReleaseDC, HDC},
        OpenGL::{
            wglCreateContext, wglDeleteContext, wglGetCurrentContext, wglGetCurrentDC,
            wglGetProcAddress, wglMakeCurrent, wglShareLists, ChoosePixelFormat, SetPixelFormat,
            HGLRC, PFD_DOUBLEBUFFER, PFD_DRAW_TO_WINDOW, PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA,
            PIXELFORMATDESCRIPTOR,
        },
    },
    System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW},
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, CS_OWNDC, WNDCLASSEXW,
    },
};

const WGL_CONTEXT_MAJOR_VERSION_ARB: c_int = 0x2091;
const WGL_CONTEXT_MINOR_VERSION_ARB: c_int = 0x2092;
const WGL_CONTEXT_PROFILE_MASK_ARB: c_int = 0x9126;
const WGL_CONTEXT_CORE_PROFILE_BIT_ARB: c_int = 0x0000_0001;
const WGL_CONTEXT_COMPATIBILITY_PROFILE_BIT_ARB: c_int = 0x0000_0002;

type WglCreateContextAttribsArbFn =
    unsafe extern "system" fn(HDC, HGLRC, *const c_int) -> HGLRC;

#[derive(Clone, Copy)]
pub(super) struct SavedContext {
    hdc: HDC,
    hglrc: HGLRC,
}

pub(super) struct ContextStorage {
    hwnd: HWND,
    hdc: HDC,
    hglrc: HGLRC,
}

unsafe extern "system" fn dummy_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ensure_dummy_window_class() -> Vec<u16> {
    static CLASS_INIT: OnceLock<()> = OnceLock::new();
    let name: Vec<u16> = "RetroBoxWglDummyWindow"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    CLASS_INIT.get_or_init(|| unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_OWNDC,
            lpfnWndProc: Some(dummy_wnd_proc),
            hInstance: hinst,
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
    });
    name
}

fn wgl_proc_valid(ptr: *const c_void) -> bool {
    let addr = ptr as usize;
    addr > 3 && (ptr as isize) != -1
}

fn opengl32_module() -> usize {
    static MOD: OnceLock<usize> = OnceLock::new();
    *MOD.get_or_init(|| unsafe {
        let name: Vec<u16> = "opengl32.dll\0".encode_utf16().collect();
        LoadLibraryW(name.as_ptr()) as usize
    })
}

pub(super) fn create_context(
    core_profile: bool,
    version_major: u32,
    version_minor: u32,
) -> Result<ContextStorage, String> {
    // 核心显式请求 OpenGL 3.x / Core profile 时，绝不静默降级为 Legacy WGL 2.1：
    // 否则核心侧调用高版本 GL 符号将拿到空指针并直接崩溃（0x00000000）。
    let allow_legacy = !core_profile && version_major < 3;
    create_context_with_options(
        core_profile,
        version_major,
        version_minor,
        allow_legacy,
        std::ptr::null_mut(),
    )
}

pub(super) fn create_shared_context(
    primary: &ContextStorage,
    core_profile: bool,
    version_major: u32,
    version_minor: u32,
) -> Result<ContextStorage, String> {
    let allow_legacy = !core_profile && version_major < 3;
    create_context_with_options(
        core_profile,
        version_major,
        version_minor,
        allow_legacy,
        primary.hglrc,
    )
}

/// 严格探测 WGL `wglCreateContextAttribsARB` 是否能创建指定版本与 Profile 的现代上下文（不回退 legacy WGL）。
///
/// 用于 Windows GUI 启动前检查 `glutin`/`femtovg` 所需的现代 WGL 上下文是否受驱动支持
/// （例如 CrossOver/Wine macOS 驱动、远程桌面 RDP 或基础虚拟显卡）。
pub fn probe_modern_wgl_context(
    core_profile: bool,
    version_major: u32,
    version_minor: u32,
) -> bool {
    match create_context_with_options(
        core_profile,
        version_major,
        version_minor,
        false,
        std::ptr::null_mut(),
    ) {
        Ok(storage) => {
            teardown_context(storage, capture_current());
            true
        }
        Err(_) => false,
    }
}

pub(super) fn probe_compat_wgl_context() -> bool {
    match create_context_with_options(false, 2, 1, true, std::ptr::null_mut()) {
        Ok(storage) => {
            teardown_context(storage, capture_current());
            true
        }
        Err(_) => false,
    }
}

fn create_context_with_options(
    core_profile: bool,
    version_major: u32,
    version_minor: u32,
    allow_legacy_fallback: bool,
    share_hglrc: HGLRC,
) -> Result<ContextStorage, String> {
    let class_name = ensure_dummy_window_class();
    let title: Vec<u16> = "RetroBoxGL\0".encode_utf16().collect();
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW 创建隐藏 WGL 窗口失败".into());
    }
    let hdc = unsafe { GetDC(hwnd) };
    if hdc.is_null() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return Err("GetDC 获取 WGL 窗口上下文失败".into());
    }

    let pfd = PIXELFORMATDESCRIPTOR {
        nSize: std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16,
        nVersion: 1,
        dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
        iPixelType: PFD_TYPE_RGBA,
        cColorBits: 32,
        cDepthBits: 24,
        cStencilBits: 8,
        ..Default::default()
    };
    let fmt = unsafe { ChoosePixelFormat(hdc, &pfd) };
    if fmt == 0 || unsafe { SetPixelFormat(hdc, fmt, &pfd) } == 0 {
        unsafe {
            let _ = ReleaseDC(hwnd, hdc);
            let _ = DestroyWindow(hwnd);
        }
        return Err("ChoosePixelFormat/SetPixelFormat 失败".into());
    }

    let legacy = unsafe { wglCreateContext(hdc) };
    if legacy.is_null() {
        unsafe {
            let _ = ReleaseDC(hwnd, hdc);
            let _ = DestroyWindow(hwnd);
        }
        return Err("wglCreateContext 创建失败".into());
    }

    let prev = capture_current();
    if unsafe { wglMakeCurrent(hdc, legacy) } == 0 {
        unsafe {
            let _ = wglDeleteContext(legacy);
            let _ = ReleaseDC(hwnd, hdc);
            let _ = DestroyWindow(hwnd);
        }
        return Err("wglMakeCurrent 激活临时 WGL 上下文失败".into());
    }

    let mut final_ctx = legacy;
    let mut modern_ok = false;
    let arb_raw = unsafe { wglGetProcAddress(c"wglCreateContextAttribsARB".as_ptr().cast()) };
    if let Some(proc_fn) = arb_raw.map(|f| f as *const c_void).filter(|p| wgl_proc_valid(*p)) {
        let create_attribs: WglCreateContextAttribsArbFn =
            unsafe { std::mem::transmute(proc_fn) };
        let req_major = if version_major >= 3 {
            version_major as c_int
        } else {
            3
        };
        let req_minor = if version_major >= 3 {
            version_minor as c_int
        } else {
            2
        };
        let profile = if core_profile {
            WGL_CONTEXT_CORE_PROFILE_BIT_ARB
        } else {
            WGL_CONTEXT_COMPATIBILITY_PROFILE_BIT_ARB
        };
        let attribs = [
            WGL_CONTEXT_MAJOR_VERSION_ARB,
            req_major,
            WGL_CONTEXT_MINOR_VERSION_ARB,
            req_minor,
            WGL_CONTEXT_PROFILE_MASK_ARB,
            profile,
            0,
        ];
        let modern = unsafe { create_attribs(hdc, share_hglrc, attribs.as_ptr()) };
        if !modern.is_null() {
            unsafe {
                let _ = wglMakeCurrent(hdc, modern);
                let _ = wglDeleteContext(legacy);
            }
            final_ctx = modern;
            modern_ok = true;
        }
    }

    if !modern_ok && allow_legacy_fallback && !share_hglrc.is_null() {
        let shared_ok = unsafe {
            let _ = wglMakeCurrent(std::ptr::null_mut(), std::ptr::null_mut());
            wglShareLists(share_hglrc, final_ctx) != 0
        };
        if !shared_ok {
            restore_current(prev);
            unsafe {
                let _ = wglDeleteContext(final_ctx);
                let _ = ReleaseDC(hwnd, hdc);
                let _ = DestroyWindow(hwnd);
            }
            return Err("wglShareLists 共享 OpenGL 上下文失败".into());
        }
    }

    restore_current(prev);
    if !allow_legacy_fallback && !modern_ok {
        unsafe {
            let _ = wglDeleteContext(final_ctx);
            let _ = ReleaseDC(hwnd, hdc);
            let _ = DestroyWindow(hwnd);
        }
        return Err(format!(
            "WGL_ARB_create_context 不支持 OpenGL {version_major}.{version_minor}"
        ));
    }
    Ok(ContextStorage {
        hwnd,
        hdc,
        hglrc: final_ctx,
    })
}

pub(super) fn context_address(s: &ContextStorage) -> usize {
    s.hglrc as usize
}

pub(super) fn make_current(s: &ContextStorage) {
    unsafe {
        let _ = wglMakeCurrent(s.hdc, s.hglrc);
    }
}

pub(super) fn capture_current() -> SavedContext {
    unsafe {
        SavedContext {
            hdc: wglGetCurrentDC(),
            hglrc: wglGetCurrentContext(),
        }
    }
}

pub(super) fn restore_current(saved: SavedContext) {
    unsafe {
        if saved.hglrc.is_null() || saved.hdc.is_null() {
            let _ = wglMakeCurrent(std::ptr::null_mut(), std::ptr::null_mut());
        } else {
            let _ = wglMakeCurrent(saved.hdc, saved.hglrc);
        }
    }
}

pub(super) fn teardown_context(s: ContextStorage, previous: SavedContext) {
    unsafe {
        if previous.hglrc == s.hglrc || previous.hglrc.is_null() || previous.hdc.is_null() {
            let _ = wglMakeCurrent(std::ptr::null_mut(), std::ptr::null_mut());
        } else {
            let _ = wglMakeCurrent(previous.hdc, previous.hglrc);
        }
        let _ = wglDeleteContext(s.hglrc);
        let _ = ReleaseDC(s.hwnd, s.hdc);
        let _ = DestroyWindow(s.hwnd);
    }
}

pub(super) fn current_address() -> usize {
    unsafe { wglGetCurrentContext() as usize }
}

pub(super) fn set_current_raw(ctx: usize) {
    if ctx == 0 {
        unsafe {
            let _ = wglMakeCurrent(std::ptr::null_mut(), std::ptr::null_mut());
        }
    } else {
        let cur_dc = unsafe { wglGetCurrentDC() };
        if !cur_dc.is_null() {
            unsafe {
                let _ = wglMakeCurrent(cur_dc, ctx as HGLRC);
            }
        }
    }
}

pub(super) fn raw_proc_address(name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return std::ptr::null_mut();
    }
    let cname = unsafe { CStr::from_ptr(name) };
    if let Some(proc_fn) = unsafe { wglGetProcAddress(cname.as_ptr().cast()) } {
        let raw = proc_fn as *const c_void;
        if wgl_proc_valid(raw) {
            return raw.cast_mut();
        }
    }
    let hmod = opengl32_module() as windows_sys::Win32::Foundation::HMODULE;
    if !hmod.is_null() {
        if let Some(proc_fn) = unsafe { GetProcAddress(hmod, cname.as_ptr().cast()) } {
            return proc_fn as *const c_void as *mut c_void;
        }
    }
    std::ptr::null_mut()
}
