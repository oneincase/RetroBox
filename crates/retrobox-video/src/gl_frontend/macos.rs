//! macOS 无 drawable CGL 无头上下文后端。

use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

type CGLContextObj = *mut c_void;
type CGLPixelFormatObj = *mut c_void;

const K_CGL_PFA_OPENGL_PROFILE: u32 = 99;
const K_CGL_OGLP_LEGACY: u32 = 0x1000;
const K_CGL_OGLP_3_2_CORE: u32 = 0x3200;
const RTLD_DEFAULT: *mut c_void = (-2isize) as *mut c_void;

#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    fn CGLChoosePixelFormat(
        attribs: *const u32,
        pix: *mut CGLPixelFormatObj,
        npix: *mut i32,
    ) -> i32;
    fn CGLCreateContext(pix: CGLPixelFormatObj, share: CGLContextObj, ctx: *mut CGLContextObj)
        -> i32;
    fn CGLSetCurrentContext(ctx: CGLContextObj) -> bool;
    fn CGLGetCurrentContext() -> CGLContextObj;
    fn CGLReleasePixelFormat(pix: CGLPixelFormatObj);
    fn CGLReleaseContext(ctx: CGLContextObj);
}

#[derive(Clone, Copy)]
pub(super) struct SavedContext(CGLContextObj);

pub(super) struct ContextStorage {
    ctx: CGLContextObj,
}

pub(super) fn create_context(
    core_profile: bool,
    version_major: u32,
    version_minor: u32,
) -> Result<ContextStorage, String> {
    create_context_with_share(core_profile, version_major, version_minor, std::ptr::null_mut())
}

pub(super) fn create_shared_context(
    primary: &ContextStorage,
    core_profile: bool,
    version_major: u32,
    version_minor: u32,
) -> Result<ContextStorage, String> {
    create_context_with_share(core_profile, version_major, version_minor, primary.ctx)
}

fn create_context_with_share(
    core_profile: bool,
    _version_major: u32,
    _version_minor: u32,
    share_ctx: CGLContextObj,
) -> Result<ContextStorage, String> {
    let profile = if core_profile {
        K_CGL_OGLP_3_2_CORE
    } else {
        K_CGL_OGLP_LEGACY
    };
    let mut pix: CGLPixelFormatObj = std::ptr::null_mut();
    let mut npix: i32 = 0;
    let attribs: [u32; 3] = [K_CGL_PFA_OPENGL_PROFILE, profile, 0];
    let mut err = unsafe { CGLChoosePixelFormat(attribs.as_ptr(), &mut pix, &mut npix) };
    if err != 0 || pix.is_null() {
        eprintln!("[gl] CGL profile {profile:#x} 不可用（err={err}），降级 Legacy GL 2.1");
        let fallback: [u32; 3] = [K_CGL_PFA_OPENGL_PROFILE, K_CGL_OGLP_LEGACY, 0];
        err = unsafe { CGLChoosePixelFormat(fallback.as_ptr(), &mut pix, &mut npix) };
        if err != 0 || pix.is_null() {
            return Err(format!("CGLChoosePixelFormat 失败: {err}"));
        }
    }
    let mut ctx: CGLContextObj = std::ptr::null_mut();
    let err = unsafe { CGLCreateContext(pix, share_ctx, &mut ctx) };
    unsafe { CGLReleasePixelFormat(pix) };
    if err != 0 || ctx.is_null() {
        return Err(format!("CGLCreateContext 失败: {err}"));
    }
    Ok(ContextStorage { ctx })
}

pub(super) fn context_address(s: &ContextStorage) -> usize {
    s.ctx as usize
}

pub(super) fn make_current(s: &ContextStorage) {
    unsafe {
        CGLSetCurrentContext(s.ctx);
    }
}

pub(super) fn capture_current() -> SavedContext {
    SavedContext(unsafe { CGLGetCurrentContext() })
}

pub(super) fn restore_current(saved: SavedContext) {
    unsafe {
        CGLSetCurrentContext(saved.0);
    }
}

pub(super) fn teardown_context(s: ContextStorage, previous: SavedContext) {
    unsafe {
        let restore = if previous.0 == s.ctx {
            std::ptr::null_mut()
        } else {
            previous.0
        };
        CGLSetCurrentContext(restore);
        CGLReleaseContext(s.ctx);
    }
}

pub(super) fn current_address() -> usize {
    unsafe { CGLGetCurrentContext() as usize }
}

pub(super) fn set_current_raw(ctx: usize) {
    unsafe {
        CGLSetCurrentContext(ctx as CGLContextObj);
    }
}

fn opengl_framework_handle() -> *mut c_void {
    static HANDLE: OnceLock<usize> = OnceLock::new();
    let raw = *HANDLE.get_or_init(|| unsafe {
        libc::dlopen(
            c"/System/Library/Frameworks/OpenGL.framework/OpenGL".as_ptr(),
            libc::RTLD_LAZY | libc::RTLD_GLOBAL,
        ) as usize
    });
    raw as *mut c_void
}

pub(super) fn raw_proc_address(name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        let handle = opengl_framework_handle();
        if !handle.is_null() {
            let sym = libc::dlsym(handle, name);
            if !sym.is_null() {
                return sym;
            }
        }
        libc::dlsym(RTLD_DEFAULT, name)
    }
}

/// 严格探测 macOS CGL 是否能提供指定版本的现代 Core OpenGL 上下文。
/// Apple OpenGL 在 macOS 最高仅支持 4.1 Core，请求 4.2+ 直接返回 false。
pub(super) fn probe_gl_core_context(min_major: u32, min_minor: u32) -> bool {
    if (min_major, min_minor) > (4, 1) {
        return false;
    }
    const GL_MAJOR_VERSION: u32 = 0x821B;
    const GL_MINOR_VERSION: u32 = 0x821C;
    type GlGetIntegervFn = unsafe extern "system" fn(u32, *mut i32);

    let mut pix: CGLPixelFormatObj = std::ptr::null_mut();
    let mut npix: i32 = 0;
    let attribs: [u32; 3] = [K_CGL_PFA_OPENGL_PROFILE, K_CGL_OGLP_3_2_CORE, 0];
    let err = unsafe { CGLChoosePixelFormat(attribs.as_ptr(), &mut pix, &mut npix) };
    if err != 0 || pix.is_null() {
        return false;
    }
    let mut ctx: CGLContextObj = std::ptr::null_mut();
    let err = unsafe { CGLCreateContext(pix, std::ptr::null_mut(), &mut ctx) };
    unsafe { CGLReleasePixelFormat(pix) };
    if err != 0 || ctx.is_null() {
        return false;
    }
    let storage = ContextStorage { ctx };
    let previous = capture_current();
    make_current(&storage);
    let get_int_ptr = raw_proc_address(c"glGetIntegerv".as_ptr());
    let supported = if get_int_ptr.is_null() {
        false
    } else {
        let get_int: GlGetIntegervFn = unsafe { std::mem::transmute(get_int_ptr) };
        let (mut major, mut minor) = (0i32, 0i32);
        unsafe {
            get_int(GL_MAJOR_VERSION, &mut major);
            get_int(GL_MINOR_VERSION, &mut minor);
        }
        (major.max(0) as u32, minor.max(0) as u32) >= (min_major, min_minor)
    };
    teardown_context(storage, previous);
    supported
}

pub(super) fn probe_gl_compat_context() -> bool {
    let previous = capture_current();
    match create_context(false, 2, 1) {
        Ok(storage) => {
            teardown_context(storage, previous);
            true
        }
        Err(_) => false,
    }
}
