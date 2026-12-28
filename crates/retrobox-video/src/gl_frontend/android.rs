//! Android 动态 EGL（1x1 Pbuffer / Surfaceless）无头 OpenGL ES 3/2 上下文后端。
//!
//! 全程通过 `dlopen("libEGL.so")` + `libGLESv3.so` / `libGLESv2.so` 动态装配，
//! 在后台模拟线程创建独立的无头 EGLContext 与离屏 FBO，不干扰 Slint 主线程窗口。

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
const EGL_OPENGL_ES2_BIT: c_int = 0x0004;
const EGL_OPENGL_ES3_BIT: c_int = 0x0040;
const EGL_WIDTH: c_int = 0x3057;
const EGL_HEIGHT: c_int = 0x3056;
const EGL_EXTENSIONS: c_int = 0x3055;
const EGL_DRAW: c_int = 0x3059;
const EGL_READ: c_int = 0x305A;
const EGL_OPENGL_ES_API: EglEnum = 0x30A0;
const EGL_CONTEXT_CLIENT_VERSION: c_int = 0x3098;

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
static GLES_LIB_HANDLES: OnceLock<[usize; 2]> = OnceLock::new();

fn load_egl() -> Result<EglApi, String> {
    EGL_API
        .get_or_init(|| unsafe {
            let lib = libc::dlopen(c"libEGL.so".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if lib.is_null() {
                return Err("Android 未找到 libEGL.so（EGL 不可用）".into());
            }
            macro_rules! sym {
                ($name:expr) => {{
                    let p = libc::dlsym(lib, $name.as_ptr());
                    if p.is_null() {
                        return Err(format!("libEGL 缺少符号: {}", $name.to_string_lossy()));
                    }
                    std::mem::transmute(p)
                }};
            }
            Ok(EglApi {
                get_display: sym!(c"eglGetDisplay"),
                initialize: sym!(c"eglInitialize"),
                query_string: sym!(c"eglQueryString"),
                bind_api: sym!(c"eglBindAPI"),
                choose_config: sym!(c"eglChooseConfig"),
                create_context: sym!(c"eglCreateContext"),
                destroy_context: sym!(c"eglDestroyContext"),
                create_pbuffer_surface: sym!(c"eglCreatePbufferSurface"),
                destroy_surface: sym!(c"eglDestroySurface"),
                make_current: sym!(c"eglMakeCurrent"),
                get_current_display: sym!(c"eglGetCurrentDisplay"),
                get_current_context: sym!(c"eglGetCurrentContext"),
                get_current_surface: sym!(c"eglGetCurrentSurface"),
                get_proc_address: sym!(c"eglGetProcAddress"),
            })
        })
        .as_ref()
        .map(|api| *api)
        .map_err(Clone::clone)
}

fn gles_lib_handles() -> &'static [usize; 2] {
    GLES_LIB_HANDLES.get_or_init(|| unsafe {
        let h3 = libc::dlopen(c"libGLESv3.so".as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL) as usize;
        let h2 = libc::dlopen(c"libGLESv2.so".as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL) as usize;
        [h3, h2]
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
    es_major: c_int,
}

unsafe fn try_create_for_es_major(
    egl: &EglApi,
    dpy: EglDisplay,
    es_major: c_int,
    share_ctx: EglContext,
    forced_config: Option<EglConfig>,
) -> Option<(EglConfig, EglSurface, EglContext)> {
    let renderable = if es_major >= 3 {
        EGL_OPENGL_ES3_BIT
    } else {
        EGL_OPENGL_ES2_BIT
    };
    let config = if let Some(cfg) = forced_config {
        cfg
    } else {
        let mut cfg: EglConfig = std::ptr::null_mut();
        let mut num_cfg = 0;
        let pbuf_attribs = [
            EGL_RENDERABLE_TYPE,
            renderable,
            EGL_SURFACE_TYPE,
            EGL_PBUFFER_BIT,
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
        if (egl.choose_config)(dpy, pbuf_attribs.as_ptr(), &mut cfg, 1, &mut num_cfg) == EGL_FALSE
            || num_cfg == 0
        {
            let basic_attribs = [EGL_RENDERABLE_TYPE, renderable, EGL_NONE];
            if (egl.choose_config)(dpy, basic_attribs.as_ptr(), &mut cfg, 1, &mut num_cfg)
                == EGL_FALSE
                || num_cfg == 0
            {
                return None;
            }
        }
        cfg
    };

    let dpy_exts = (egl.query_string)(dpy, EGL_EXTENSIONS);
    let surfaceless_ok = has_extension(dpy_exts, "EGL_KHR_surfaceless_context");
    let pb_attribs = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
    let mut surface = (egl.create_pbuffer_surface)(dpy, config, pb_attribs.as_ptr());
    if surface.is_null() && !surfaceless_ok {
        return None;
    }

    let ctx_attribs = [EGL_CONTEXT_CLIENT_VERSION, es_major, EGL_NONE];
    let mut ctx = (egl.create_context)(dpy, config, share_ctx, ctx_attribs.as_ptr());
    if ctx.is_null() && !surface.is_null() && surfaceless_ok {
        let _ = (egl.destroy_surface)(dpy, surface);
        surface = std::ptr::null_mut();
        ctx = (egl.create_context)(dpy, config, share_ctx, ctx_attribs.as_ptr());
    }
    if ctx.is_null() {
        if !surface.is_null() {
            let _ = (egl.destroy_surface)(dpy, surface);
        }
        return None;
    }
    Some((config, surface, ctx))
}

fn create_context_with_share(
    core_profile: bool,
    version_major: u32,
    allow_es2_fallback: bool,
    share: Option<(EglDisplay, EglConfig, EglContext, c_int)>,
) -> Result<ContextStorage, String> {
    let egl = load_egl()?;
    unsafe {
        if (egl.bind_api)(EGL_OPENGL_ES_API) == EGL_FALSE {
            return Err("eglBindAPI(EGL_OPENGL_ES_API) 失败".into());
        }
        if let Some((dpy, config, share_ctx, es_major)) = share {
            let (cfg, surface, ctx) =
                try_create_for_es_major(&egl, dpy, es_major, share_ctx, Some(config))
                    .ok_or_else(|| "eglCreateContext 共享上下文失败".to_owned())?;
            let _ = gles_lib_handles();
            return Ok(ContextStorage {
                dpy,
                config: cfg,
                surface,
                ctx,
                es_major,
            });
        }

        let dpy = (egl.get_display)(std::ptr::null_mut());
        if dpy.is_null() {
            return Err("eglGetDisplay 返回空（无可用 Android EGL display）".into());
        }
        let mut maj = 0;
        let mut min = 0;
        if (egl.initialize)(dpy, &mut maj, &mut min) == EGL_FALSE {
            return Err("Android eglInitialize 失败".into());
        }

        // GLES 3 兼容 GLES 2 且提供 gl_frontend ReadPixels 必需的 GL_RGBA8 / GL_READ_FRAMEBUFFER。
        let require_es3 = core_profile || version_major >= 3;
        if let Some((config, surface, ctx)) =
            try_create_for_es_major(&egl, dpy, 3, std::ptr::null_mut(), None)
        {
            let _ = gles_lib_handles();
            return Ok(ContextStorage {
                dpy,
                config,
                surface,
                ctx,
                es_major: 3,
            });
        }
        if !require_es3 && allow_es2_fallback {
            if let Some((config, surface, ctx)) =
                try_create_for_es_major(&egl, dpy, 2, std::ptr::null_mut(), None)
            {
                let _ = gles_lib_handles();
                return Ok(ContextStorage {
                    dpy,
                    config,
                    surface,
                    ctx,
                    es_major: 2,
                });
            }
        }
        Err("Android EGL 无法创建 OpenGL ES 3/2 无头上下文".into())
    }
}

pub(super) fn create_context(
    core_profile: bool,
    version_major: u32,
    _version_minor: u32,
) -> Result<ContextStorage, String> {
    let allow_es2_fallback = !core_profile && version_major < 3;
    create_context_with_share(core_profile, version_major, allow_es2_fallback, None)
}

pub(super) fn create_shared_context(
    primary: &ContextStorage,
    core_profile: bool,
    version_major: u32,
    _version_minor: u32,
) -> Result<ContextStorage, String> {
    let allow_es2_fallback = !core_profile && version_major < 3;
    create_context_with_share(
        core_profile,
        version_major,
        allow_es2_fallback,
        Some((primary.dpy, primary.config, primary.ctx, primary.es_major)),
    )
}

pub(super) fn probe_gles_context(min_major: u32, min_minor: u32) -> bool {
    const GL_MAJOR_VERSION: u32 = 0x821B;
    const GL_MINOR_VERSION: u32 = 0x821C;
    type GlGetIntegervFn = unsafe extern "system" fn(u32, *mut i32);

    let previous = capture_current();
    let Ok(storage) = create_context_with_share(
        min_major >= 3,
        min_major,
        min_major < 3,
        None,
    ) else {
        return false;
    };
    if min_major < 3 {
        teardown_context(storage, previous);
        return true;
    }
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
    unsafe {
        if !saved.dpy.is_null() {
            let _ = (egl.make_current)(saved.dpy, saved.draw, saved.read, saved.ctx);
        } else {
            let cur_dpy = (egl.get_current_display)();
            if !cur_dpy.is_null() {
                let _ = (egl.make_current)(
                    cur_dpy,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
            }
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
    for &handle in gles_lib_handles() {
        if handle != 0 {
            let sym = unsafe { libc::dlsym(handle as *mut c_void, name) };
            if !sym.is_null() {
                return sym;
            }
        }
    }
    std::ptr::null_mut()
}
