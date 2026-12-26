//! Linux 动态 EGL（Surfaceless / 1x1 Pbuffer）无头 OpenGL 上下文后端。
//!
//! 全程通过 `dlopen("libEGL.so.1")` + `libOpenGL.so.0` / `libGL.so.1` 动态装配，
//! 编译期与运行期都不硬链接 X11 / Wayland 开发头文件，兼容 X11、Wayland、SteamOS 与容器无头会话。

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::sync::OnceLock;

type EglDisplay = *mut c_void;
type EglConfig = *mut c_void;
type EglContext = *mut c_void;
type EglSurface = *mut c_void;
type EglBoolean = c_uint;
type EglEnum = c_uint;

const EGL_FALSE: EglBoolean = 0;
const EGL_NONE: c_int = 0x3038;
const EGL_RED_SIZE: c_int = 0x3024;
const EGL_GREEN_SIZE: c_int = 0x3023;
const EGL_BLUE_SIZE: c_int = 0x3022;
const EGL_ALPHA_SIZE: c_int = 0x3021;
const EGL_SURFACE_TYPE: c_int = 0x3033;
const EGL_PBUFFER_BIT: c_int = 0x0001;
const EGL_RENDERABLE_TYPE: c_int = 0x3040;
const EGL_OPENGL_BIT: c_int = 0x0008;
const EGL_OPENGL_ES3_BIT: c_int = 0x0040;
const EGL_WIDTH: c_int = 0x3057;
const EGL_HEIGHT: c_int = 0x3056;
const EGL_EXTENSIONS: c_int = 0x3055;
const EGL_DRAW: c_int = 0x3059;
const EGL_READ: c_int = 0x305A;
const EGL_OPENGL_API: EglEnum = 0x30A2;
const EGL_OPENGL_ES_API: EglEnum = 0x30A0;
const EGL_CONTEXT_MAJOR_VERSION: c_int = 0x3098;
const EGL_CONTEXT_MINOR_VERSION: c_int = 0x30FB;
const EGL_CONTEXT_OPENGL_PROFILE_MASK: c_int = 0x30FD;
const EGL_CONTEXT_OPENGL_CORE_PROFILE_BIT: c_int = 0x0000_0001;
const EGL_CONTEXT_OPENGL_COMPATIBILITY_PROFILE_BIT: c_int = 0x0000_0002;
const EGL_PLATFORM_SURFACELESS_MESA: EglEnum = 0x31DD;

#[derive(Clone, Copy)]
struct EglApi {
    get_display: unsafe extern "C" fn(*mut c_void) -> EglDisplay,
    initialize: unsafe extern "C" fn(EglDisplay, *mut c_int, *mut c_int) -> EglBoolean,
    query_string: unsafe extern "C" fn(EglDisplay, c_int) -> *const c_char,
    bind_api: unsafe extern "C" fn(EglEnum) -> EglBoolean,
    choose_config: unsafe extern "C" fn(
        EglDisplay,
        *const c_int,
        *mut EglConfig,
        c_int,
        *mut c_int,
    ) -> EglBoolean,
    create_context:
        unsafe extern "C" fn(EglDisplay, EglConfig, EglContext, *const c_int) -> EglContext,
    destroy_context: unsafe extern "C" fn(EglDisplay, EglContext) -> EglBoolean,
    create_pbuffer_surface:
        unsafe extern "C" fn(EglDisplay, EglConfig, *const c_int) -> EglSurface,
    destroy_surface: unsafe extern "C" fn(EglDisplay, EglSurface) -> EglBoolean,
    make_current:
        unsafe extern "C" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBoolean,
    get_current_display: unsafe extern "C" fn() -> EglDisplay,
    get_current_context: unsafe extern "C" fn() -> EglContext,
    get_current_surface: unsafe extern "C" fn(c_int) -> EglSurface,
    get_proc_address: unsafe extern "C" fn(*const c_char) -> *mut c_void,
}

static EGL_API: OnceLock<Result<EglApi, String>> = OnceLock::new();
static GL_LIB_HANDLES: OnceLock<[usize; 2]> = OnceLock::new();

unsafe fn sym<T: Copy>(lib: *mut c_void, name: &CStr) -> Result<T, String> {
    let ptr = libc::dlsym(lib, name.as_ptr());
    if ptr.is_null() {
        return Err(format!("libEGL 缺少符号: {}", name.to_string_lossy()));
    }
    Ok(std::mem::transmute_copy(&ptr))
}

fn load_egl() -> Result<&'static EglApi, String> {
    EGL_API
        .get_or_init(|| unsafe {
            let mut lib = libc::dlopen(c"libEGL.so.1".as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL);
            if lib.is_null() {
                lib = libc::dlopen(c"libEGL.so".as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL);
            }
            if lib.is_null() {
                return Err("无法加载 libEGL.so.1 / libEGL.so".into());
            }
            Ok(EglApi {
                get_display: sym(lib, c"eglGetDisplay")?,
                initialize: sym(lib, c"eglInitialize")?,
                query_string: sym(lib, c"eglQueryString")?,
                bind_api: sym(lib, c"eglBindAPI")?,
                choose_config: sym(lib, c"eglChooseConfig")?,
                create_context: sym(lib, c"eglCreateContext")?,
                destroy_context: sym(lib, c"eglDestroyContext")?,
                create_pbuffer_surface: sym(lib, c"eglCreatePbufferSurface")?,
                destroy_surface: sym(lib, c"eglDestroySurface")?,
                make_current: sym(lib, c"eglMakeCurrent")?,
                get_current_display: sym(lib, c"eglGetCurrentDisplay")?,
                get_current_context: sym(lib, c"eglGetCurrentContext")?,
                get_current_surface: sym(lib, c"eglGetCurrentSurface")?,
                get_proc_address: sym(lib, c"eglGetProcAddress")?,
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn gl_lib_handles() -> &'static [usize; 2] {
    GL_LIB_HANDLES.get_or_init(|| unsafe {
        let h1 = libc::dlopen(c"libOpenGL.so.0".as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL) as usize;
        let h2 = libc::dlopen(c"libGL.so.1".as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL) as usize;
        [h1, h2]
    })
}

fn has_extension(ext_ptr: *const c_char, needle: &str) -> bool {
    if ext_ptr.is_null() {
        return false;
    }
    let Ok(s) = (unsafe { CStr::from_ptr(ext_ptr).to_str() }) else {
        return false;
    };
    s.split_whitespace().any(|w| w == needle)
}

#[derive(Clone, Copy)]
pub(super) struct SavedContext {
    dpy: EglDisplay,
    draw: EglSurface,
    read: EglSurface,
    ctx: EglContext,
}

pub(super) struct ContextStorage {
    dpy: EglDisplay,
    config: EglConfig,
    surface: EglSurface,
    ctx: EglContext,
    is_es: bool,
}

fn create_context_with_options(
    core_profile: bool,
    version_major: u32,
    version_minor: u32,
    allow_es_and_legacy_fallback: bool,
) -> Result<ContextStorage, String> {
    create_context_with_share(
        core_profile,
        version_major,
        version_minor,
        allow_es_and_legacy_fallback,
        None,
    )
}

pub(super) fn create_shared_context(
    primary: &ContextStorage,
    core_profile: bool,
    version_major: u32,
    version_minor: u32,
) -> Result<ContextStorage, String> {
    let allow_fallback = !core_profile && version_major < 3;
    create_context_with_share(
        core_profile,
        version_major,
        version_minor,
        allow_fallback,
        Some((primary.dpy, primary.config, primary.ctx, primary.is_es)),
    )
}

fn create_context_with_share(
    core_profile: bool,
    version_major: u32,
    version_minor: u32,
    allow_es_and_legacy_fallback: bool,
    share: Option<(EglDisplay, EglConfig, EglContext, bool)>,
) -> Result<ContextStorage, String> {
    let egl = load_egl()?;
    unsafe {
        let (dpy, config, share_ctx, is_es) = if let Some((dpy, cfg, ctx, es)) = share
        {
            let _ = (egl.bind_api)(if es { EGL_OPENGL_ES_API } else { EGL_OPENGL_API });
            (dpy, cfg, ctx, es)
        } else {
            let client_exts = (egl.query_string)(std::ptr::null_mut(), EGL_EXTENSIONS);
            let mut dpy = std::ptr::null_mut();
            if has_extension(client_exts, "EGL_MESA_platform_surfaceless") {
                let ext_fn = (egl.get_proc_address)(c"eglGetPlatformDisplayEXT".as_ptr());
                if !ext_fn.is_null() {
                    let get_platform_dpy: unsafe extern "C" fn(
                        EglEnum,
                        *mut c_void,
                        *const c_int,
                    ) -> EglDisplay = std::mem::transmute(ext_fn);
                    dpy = get_platform_dpy(
                        EGL_PLATFORM_SURFACELESS_MESA,
                        std::ptr::null_mut(),
                        std::ptr::null(),
                    );
                }
            }
            if dpy.is_null() {
                dpy = (egl.get_display)(std::ptr::null_mut());
            }
            if dpy.is_null() {
                return Err("eglGetDisplay 返回空（无可用 EGL display）".into());
            }
            // 默认 display 由整个进程共享，反复 eglInitialize 不增加引用计数。
            // 探针和工作线程只销毁自己的 context/surface，不终止其他线程仍在用的连接。
            let mut maj = 0;
            let mut min = 0;
            if (egl.initialize)(dpy, &mut maj, &mut min) == EGL_FALSE {
                return Err("eglInitialize 失败".into());
            }

            let mut is_es = false;
            if (egl.bind_api)(EGL_OPENGL_API) == EGL_FALSE {
                if !allow_es_and_legacy_fallback
                    || (egl.bind_api)(EGL_OPENGL_ES_API) == EGL_FALSE
                {
                    return Err("eglBindAPI 不支持 OpenGL（或 OpenGL ES）".into());
                }
                is_es = true;
            }

            let dpy_exts = (egl.query_string)(dpy, EGL_EXTENSIONS);
            let surfaceless_ok = has_extension(dpy_exts, "EGL_KHR_surfaceless_context");

            let mut config: EglConfig = std::ptr::null_mut();
            let mut num_cfg = 0;
            let renderable = if is_es {
                EGL_OPENGL_ES3_BIT
            } else {
                EGL_OPENGL_BIT
            };
            let cfg_attribs = [
                EGL_RENDERABLE_TYPE,
                renderable,
                EGL_SURFACE_TYPE,
                if surfaceless_ok { 0 } else { EGL_PBUFFER_BIT },
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_NONE,
            ];
            if (egl.choose_config)(dpy, cfg_attribs.as_ptr(), &mut config, 1, &mut num_cfg)
                == EGL_FALSE
                || num_cfg == 0
            {
                let fallback_attribs = [EGL_RENDERABLE_TYPE, renderable, EGL_NONE];
                if (egl.choose_config)(dpy, fallback_attribs.as_ptr(), &mut config, 1, &mut num_cfg)
                    == EGL_FALSE
                    || num_cfg == 0
                {
                    return Err("eglChooseConfig 无匹配配置".into());
                }
            }
            (dpy, config, std::ptr::null_mut(), is_es)
        };

        let dpy_exts = (egl.query_string)(dpy, EGL_EXTENSIONS);
        let surfaceless_ok = has_extension(dpy_exts, "EGL_KHR_surfaceless_context");

        let surface = if surfaceless_ok {
            std::ptr::null_mut()
        } else {
            let pb_attribs = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
            let s = (egl.create_pbuffer_surface)(dpy, config, pb_attribs.as_ptr());
            if s.is_null() {
                return Err("eglCreatePbufferSurface 失败".into());
            }
            s
        };

        let ctx = if is_es {
            let attribs = [EGL_CONTEXT_MAJOR_VERSION, 3, EGL_NONE];
            (egl.create_context)(dpy, config, share_ctx, attribs.as_ptr())
        } else {
            let maj_req = version_major.max(3) as c_int;
            let min_req = version_minor as c_int;
            let profile = if core_profile {
                EGL_CONTEXT_OPENGL_CORE_PROFILE_BIT
            } else {
                EGL_CONTEXT_OPENGL_COMPATIBILITY_PROFILE_BIT
            };
            let attribs = [
                EGL_CONTEXT_MAJOR_VERSION,
                maj_req,
                EGL_CONTEXT_MINOR_VERSION,
                min_req,
                EGL_CONTEXT_OPENGL_PROFILE_MASK,
                profile,
                EGL_NONE,
            ];
            let c = (egl.create_context)(dpy, config, share_ctx, attribs.as_ptr());
            if c.is_null() && allow_es_and_legacy_fallback {
                let simple = [EGL_NONE];
                (egl.create_context)(dpy, config, share_ctx, simple.as_ptr())
            } else {
                c
            }
        };
        if ctx.is_null() {
            if !surface.is_null() {
                let _ = (egl.destroy_surface)(dpy, surface);
            }
            return Err("eglCreateContext 创建失败".into());
        }

        let _ = gl_lib_handles();
        Ok(ContextStorage {
            dpy,
            config,
            surface,
            ctx,
            is_es,
        })
    }
}

pub(super) fn create_context(
    core_profile: bool,
    version_major: u32,
    version_minor: u32,
) -> Result<ContextStorage, String> {
    let allow_fallback = !core_profile && version_major < 3;
    create_context_with_options(core_profile, version_major, version_minor, allow_fallback)
}

pub(super) fn probe_modern_egl_context(
    core_profile: bool,
    min_major: u32,
    min_minor: u32,
) -> bool {
    const GL_MAJOR_VERSION: u32 = 0x821B;
    const GL_MINOR_VERSION: u32 = 0x821C;
    type GlGetIntegervFn = unsafe extern "system" fn(u32, *mut i32);

    let Ok(storage) = create_context_with_options(core_profile, min_major, min_minor, false) else {
        return false;
    };
    let previous = capture_current();
    make_current(&storage);
    let get_int_ptr = raw_proc_address(c"glGetIntegerv".as_ptr());
    let ok = if get_int_ptr.is_null() {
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
    ok
}

pub(super) fn probe_compat_egl_context() -> bool {
    let previous = capture_current();
    match create_context_with_options(false, 2, 1, true) {
        Ok(storage) => {
            teardown_context(storage, previous);
            true
        }
        Err(_) => false,
    }
}

pub(super) fn context_address(s: &ContextStorage) -> usize {
    s.ctx as usize
}

pub(super) fn make_current(s: &ContextStorage) {
    if let Ok(egl) = load_egl() {
        unsafe {
            let _ = (egl.make_current)(s.dpy, s.surface, s.surface, s.ctx);
        }
    }
}

pub(super) fn capture_current() -> SavedContext {
    let Ok(egl) = load_egl() else {
        return SavedContext {
            dpy: std::ptr::null_mut(),
            draw: std::ptr::null_mut(),
            read: std::ptr::null_mut(),
            ctx: std::ptr::null_mut(),
        };
    };
    unsafe {
        SavedContext {
            dpy: (egl.get_current_display)(),
            draw: (egl.get_current_surface)(EGL_DRAW),
            read: (egl.get_current_surface)(EGL_READ),
            ctx: (egl.get_current_context)(),
        }
    }
}

pub(super) fn restore_current(saved: SavedContext) {
    let Ok(egl) = load_egl() else {
        return;
    };
    if !saved.dpy.is_null() {
        unsafe {
            let _ = (egl.make_current)(saved.dpy, saved.draw, saved.read, saved.ctx);
        }
    }
}

pub(super) fn teardown_context(s: ContextStorage, previous: SavedContext) {
    if let Ok(egl) = load_egl() {
        unsafe {
            if previous.ctx == s.ctx || previous.dpy.is_null() {
                let _ = (egl.make_current)(
                    s.dpy,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
            } else {
                let _ = (egl.make_current)(
                    previous.dpy,
                    previous.draw,
                    previous.read,
                    previous.ctx,
                );
            }
            let _ = (egl.destroy_context)(s.dpy, s.ctx);
            if !s.surface.is_null() {
                let _ = (egl.destroy_surface)(s.dpy, s.surface);
            }
        }
    }
}

pub(super) fn current_address() -> usize {
    load_egl()
        .map(|egl| unsafe { (egl.get_current_context)() as usize })
        .unwrap_or(0)
}

pub(super) fn set_current_raw(ctx: usize) {
    let Ok(egl) = load_egl() else {
        return;
    };
    unsafe {
        let dpy = (egl.get_current_display)();
        if ctx == 0 && !dpy.is_null() {
            let _ = (egl.make_current)(
                dpy,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        } else if ctx != 0 && !dpy.is_null() {
            let draw = (egl.get_current_surface)(EGL_DRAW);
            let read = (egl.get_current_surface)(EGL_READ);
            let _ = (egl.make_current)(dpy, draw, read, ctx as EglContext);
        }
    }
}

pub(super) fn raw_proc_address(name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return std::ptr::null_mut();
    }
    if let Ok(egl) = load_egl() {
        let sym = unsafe { (egl.get_proc_address)(name) };
        if !sym.is_null() {
            return sym;
        }
    }
    for &handle in gl_lib_handles() {
        if handle != 0 {
            let sym = unsafe { libc::dlsym(handle as *mut c_void, name) };
            if !sym.is_null() {
                return sym;
            }
        }
    }
    std::ptr::null_mut()
}

#[test]
fn probe_teardown_keeps_live_display_available_for_sharing() {
    let previous = capture_current();
    let Ok(primary) = create_context(true, 3, 2) else {
        // 纯无头机器可能没有可用 EGL 驱动。
        return;
    };
    make_current(&primary);
    let primary_addr = context_address(&primary);
    assert_eq!(current_address(), primary_addr);
    std::thread::spawn(|| {
        let probe = create_context(true, 3, 2).expect("second EGL user");
        teardown_context(probe, capture_current());
    })
    .join()
    .unwrap();
    let shared = create_shared_context(&primary, true, 3, 2).expect("live primary display");
    make_current(&shared);
    assert_eq!(current_address(), context_address(&shared));
    teardown_context(shared, previous);
    teardown_context(primary, previous);
    assert_eq!(current_address(), previous.ctx as usize);
}
