//! 跨平台无边框/无窗口 headless OpenGL 前端（核心渲染到内部 FBO，再经 glReadPixels 回读）。
//!
//! 平台后端：
//! - macOS：`macos`（CGL 无 drawable 上下文）
//! - Windows：`windows`（WGL + 隐藏 dummy 窗口）
//! - Linux：`linux`（动态 `libEGL.so.1` surfaceless / Pbuffer）

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as backend;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as backend;
#[cfg(target_os = "windows")]
pub use windows::probe_modern_wgl_context;

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
mod linux;
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
use linux as backend;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
use android as backend;

#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "android",
    all(target_os = "linux", not(target_env = "ohos"))
)))]
mod unsupported {
    use std::ffi::{c_char, c_void};

    #[derive(Clone, Copy)]
    pub struct SavedContext;
    pub struct ContextStorage;

    pub fn create_context(_: bool, _: u32, _: u32) -> Result<ContextStorage, String> {
        Err("GL frontend is not implemented on this target platform".into())
    }
    pub fn create_shared_context(
        _: &ContextStorage,
        _: bool,
        _: u32,
        _: u32,
    ) -> Result<ContextStorage, String> {
        Err("GL shared frontend is not implemented on this target platform".into())
    }
    pub fn context_address(_: &ContextStorage) -> usize {
        0
    }
    pub fn make_current(_: &ContextStorage) {}
    pub fn capture_current() -> SavedContext {
        SavedContext
    }
    pub fn restore_current(_: SavedContext) {}
    pub fn teardown_context(_: ContextStorage, _: SavedContext) {}
    pub fn current_address() -> usize {
        0
    }
    pub fn set_current_raw(_: usize) {}
    pub fn raw_proc_address(_: *const c_char) -> *mut c_void {
        std::ptr::null_mut()
    }
}
#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "android",
    all(target_os = "linux", not(target_env = "ohos"))
)))]
use unsupported as backend;

use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock};

const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
const GL_READ_FRAMEBUFFER: u32 = 0x8CA8;
const GL_RENDERBUFFER: u32 = 0x8D41;
const GL_RENDERBUFFER_BINDING: u32 = 0x8CA7;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_DEPTH_STENCIL_ATTACHMENT: u32 = 0x821A;
const GL_DEPTH24_STENCIL8: u32 = 0x88F0;
const GL_RGBA8: u32 = 0x8058;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_TEXTURE_2D: u32 = 0xDE1;
const GL_TEXTURE_BINDING_2D: u32 = 0x8069;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_NEAREST: u32 = 0x2600;

type GlGetIntegervFn = unsafe extern "system" fn(u32, *mut i32);

type GlGenFramebuffersFn = unsafe extern "system" fn(i32, *mut u32);
type GlBindFramebufferFn = unsafe extern "system" fn(u32, u32);
type GlDeleteFramebuffersFn = unsafe extern "system" fn(i32, *const u32);
type GlGenRenderbuffersFn = unsafe extern "system" fn(i32, *mut u32);
type GlBindRenderbufferFn = unsafe extern "system" fn(u32, u32);
type GlRenderbufferStorageFn = unsafe extern "system" fn(u32, u32, i32, i32);
type GlFramebufferRenderbufferFn = unsafe extern "system" fn(u32, u32, u32, u32);
type GlDeleteRenderbuffersFn = unsafe extern "system" fn(i32, *const u32);
type GlGenTexturesFn = unsafe extern "system" fn(i32, *mut u32);
type GlBindTextureFn = unsafe extern "system" fn(u32, u32);
type GlTexImage2DFn =
    unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
type GlTexParameteriFn = unsafe extern "system" fn(u32, u32, i32);
type GlDeleteTexturesFn = unsafe extern "system" fn(i32, *const u32);
type GlFramebufferTexture2DFn = unsafe extern "system" fn(u32, u32, u32, u32, i32);
type GlReadPixelsFn = unsafe extern "system" fn(i32, i32, i32, i32, u32, u32, *mut c_void);

#[derive(Clone, Copy)]
struct GlProcs {
    get_integer_v: GlGetIntegervFn,
    gen_framebuffers: GlGenFramebuffersFn,
    bind_framebuffer: GlBindFramebufferFn,
    delete_framebuffers: GlDeleteFramebuffersFn,
    gen_renderbuffers: GlGenRenderbuffersFn,
    bind_renderbuffer: GlBindRenderbufferFn,
    renderbuffer_storage: GlRenderbufferStorageFn,
    framebuffer_renderbuffer: GlFramebufferRenderbufferFn,
    delete_renderbuffers: GlDeleteRenderbuffersFn,
    gen_textures: GlGenTexturesFn,
    bind_texture: GlBindTextureFn,
    tex_image_2d: GlTexImage2DFn,
    tex_parameter_i: GlTexParameteriFn,
    delete_textures: GlDeleteTexturesFn,
    framebuffer_texture_2d: GlFramebufferTexture2DFn,
    read_pixels: GlReadPixelsFn,
}

unsafe fn load_sym<T: Copy>(primary: &CStr, fallback: Option<&CStr>) -> Result<T, String> {
    let mut ptr = backend::raw_proc_address(primary.as_ptr());
    if ptr.is_null() {
        if let Some(fb) = fallback {
            ptr = backend::raw_proc_address(fb.as_ptr());
        }
    }
    if ptr.is_null() {
        return Err(format!(
            "OpenGL 关键符号缺失: {}",
            primary.to_string_lossy()
        ));
    }
    Ok(std::mem::transmute_copy(&ptr))
}

impl GlProcs {
    fn resolve() -> Result<Self, String> {
        unsafe {
            Ok(Self {
                get_integer_v: load_sym(c"glGetIntegerv", None)?,
                gen_framebuffers: load_sym(
                    c"glGenFramebuffers",
                    Some(c"glGenFramebuffersEXT"),
                )?,
                bind_framebuffer: load_sym(
                    c"glBindFramebuffer",
                    Some(c"glBindFramebufferEXT"),
                )?,
                delete_framebuffers: load_sym(
                    c"glDeleteFramebuffers",
                    Some(c"glDeleteFramebuffersEXT"),
                )?,
                gen_renderbuffers: load_sym(
                    c"glGenRenderbuffers",
                    Some(c"glGenRenderbuffersEXT"),
                )?,
                bind_renderbuffer: load_sym(
                    c"glBindRenderbuffer",
                    Some(c"glBindRenderbufferEXT"),
                )?,
                renderbuffer_storage: load_sym(
                    c"glRenderbufferStorage",
                    Some(c"glRenderbufferStorageEXT"),
                )?,
                framebuffer_renderbuffer: load_sym(
                    c"glFramebufferRenderbuffer",
                    Some(c"glFramebufferRenderbufferEXT"),
                )?,
                delete_renderbuffers: load_sym(
                    c"glDeleteRenderbuffers",
                    Some(c"glDeleteRenderbuffersEXT"),
                )?,
                gen_textures: load_sym(c"glGenTextures", None)?,
                bind_texture: load_sym(c"glBindTexture", None)?,
                tex_image_2d: load_sym(c"glTexImage2D", None)?,
                tex_parameter_i: load_sym(c"glTexParameteri", None)?,
                delete_textures: load_sym(c"glDeleteTextures", None)?,
                framebuffer_texture_2d: load_sym(
                    c"glFramebufferTexture2D",
                    Some(c"glFramebufferTexture2DEXT"),
                )?,
                read_pixels: load_sym(c"glReadPixels", None)?,
            })
        }
    }
}

pub struct GlFrontend {
    storage: backend::ContextStorage,
    shared_storage: Option<backend::ContextStorage>,
    procs: GlProcs,
    framebuffer: u32,
    framebuffer_storage: u32,
    depth_stencil_rb: u32,
    fbo_width: u32,
    fbo_height: u32,
    fbo_depth_stencil: bool,
    pub depth: bool,
    pub stencil: bool,
    pub version_major: u32,
    pub version_minor: u32,
    pub core_profile: bool,
}

/// 槽位包装：OpenGL 句柄为裸指针，跨线程移交由调用方保证线程亲和。
pub struct FrontendSlot(pub Option<Box<GlFrontend>>);
unsafe impl Send for FrontendSlot {}

static GL_FRONTEND: OnceLock<Mutex<FrontendSlot>> = OnceLock::new();

fn frontend_slot() -> &'static Mutex<FrontendSlot> {
    GL_FRONTEND.get_or_init(|| Mutex::new(FrontendSlot(None)))
}

fn take_frontend() -> Option<Box<GlFrontend>> {
    frontend_slot().lock().ok()?.0.take()
}

fn frontend_ref<T>(f: impl FnOnce(&GlFrontend) -> T) -> Option<T> {
    let guard = frontend_slot().lock().ok()?;
    guard.0.as_ref().map(|frontend| f(frontend))
}

fn frontend_mut<T>(f: impl FnOnce(&mut GlFrontend) -> T) -> Option<T> {
    let mut guard = frontend_slot().lock().ok()?;
    guard.0.as_mut().map(|frontend| f(frontend))
}

/// 按核心请求创建 headless GL context 与 FBO。
pub fn create(
    core_profile: bool,
    depth: bool,
    stencil: bool,
    version_major: u32,
    version_minor: u32,
) -> Result<Box<GlFrontend>, String> {
    let previous = backend::capture_current();
    let storage = backend::create_context(core_profile, version_major, version_minor)?;
    backend::make_current(&storage);
    let procs = match GlProcs::resolve() {
        Ok(p) => p,
        Err(err) => {
            backend::teardown_context(storage, previous);
            return Err(err);
        }
    };

    Ok(Box::new(GlFrontend {
        storage,
        shared_storage: None,
        procs,
        framebuffer: 0,
        framebuffer_storage: 0,
        depth_stencil_rb: 0,
        fbo_width: 0,
        fbo_height: 0,
        fbo_depth_stencil: depth || stencil,
        depth,
        stencil,
        version_major,
        version_minor,
        core_profile,
    }))
}

/// 为当前已安装的 `GlFrontend` 创建并持有共享资源上下文（对应 `RETRO_ENVIRONMENT_SET_HW_SHARED_CONTEXT`）。
pub fn enable_shared_context() -> Result<usize, String> {
    let mut guard = frontend_slot()
        .lock()
        .map_err(|_| "gl frontend lock poisoned".to_owned())?;
    let Some(frontend) = guard.0.as_mut() else {
        return Err("GL frontend 尚未安装，无法创建共享上下文".into());
    };
    if let Some(shared) = frontend.shared_storage.as_ref() {
        return Ok(backend::context_address(shared));
    }
    let shared = backend::create_shared_context(
        &frontend.storage,
        frontend.core_profile,
        frontend.version_major,
        frontend.version_minor,
    )?;
    let addr = backend::context_address(&shared);
    frontend.shared_storage = Some(shared);
    Ok(addr)
}

pub fn shared_context_ready() -> bool {
    frontend_ref(|f| f.shared_storage.is_some()).unwrap_or(false)
}

pub fn install(frontend: Box<GlFrontend>) {
    if let Ok(mut guard) = frontend_slot().lock() {
        guard.0 = Some(frontend);
    }
}

/// 探测当前桌面环境是否支持指定最低版本的现代 OpenGL Core 无头上下文。
pub fn gl_core_version_supported(min_major: u32, min_minor: u32) -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::probe_modern_wgl_context(true, min_major, min_minor)
    }
    #[cfg(target_os = "macos")]
    {
        macos::probe_gl_core_context(min_major, min_minor)
    }
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    {
        linux::probe_modern_egl_context(true, min_major, min_minor)
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        let _ = (min_major, min_minor);
        false
    }
}

/// 探测当前桌面环境是否支持现代 OpenGL 3.3 Core 无头上下文。
pub fn modern_gl_core_supported() -> bool {
    gl_core_version_supported(3, 3)
}

/// 探测当前 Android/HarmonyOS 环境是否支持指定最低版本的 OpenGL ES 无头上下文
///（例如 PCSX2 `GSDeviceOGL` 要求 GLES >= 3.1 + GLSL ES 3.10）。
pub fn gles_version_supported(min_major: u32, min_minor: u32) -> bool {
    #[cfg(target_os = "android")]
    {
        android::probe_gles_context(min_major, min_minor)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (min_major, min_minor);
        false
    }
}

/// 探测当前桌面环境是否能创建基础 OpenGL 兼容/ES 无头上下文（供 PPSSPP / Ruffle 等使用）。
pub fn gl_compat_supported() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::probe_compat_wgl_context()
    }
    #[cfg(target_os = "macos")]
    {
        macos::probe_gl_compat_context()
    }
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    {
        linux::probe_compat_egl_context()
    }
    #[cfg(target_os = "android")]
    {
        android::probe_gles_context(3, 0) || android::probe_gles_context(2, 0)
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "android",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        false
    }
}

pub fn frontend_ready() -> bool {
    frontend_ref(|_| ()).is_some()
}

pub fn current_framebuffer() -> u32 {
    frontend_ref(|f| f.framebuffer).unwrap_or(0)
}

pub fn take_frontend_and_teardown() {
    if let Some(mut f) = take_frontend() {
        let prev_addr = backend::current_address();
        let previous = backend::capture_current();
        let shared_addr = f
            .shared_storage
            .as_ref()
            .map(backend::context_address)
            .unwrap_or(0);
        backend::make_current(&f.storage);
        unsafe {
            if f.framebuffer != 0 {
                (f.procs.delete_framebuffers)(1, &f.framebuffer);
                f.framebuffer = 0;
            }
            if f.framebuffer_storage != 0 {
                (f.procs.delete_textures)(1, &f.framebuffer_storage);
                f.framebuffer_storage = 0;
            }
            if f.depth_stencil_rb != 0 {
                (f.procs.delete_renderbuffers)(1, &f.depth_stencil_rb);
                f.depth_stencil_rb = 0;
            }
        }
        if let Some(shared) = f.shared_storage.take() {
            let shared_prev = backend::capture_current();
            backend::teardown_context(shared, shared_prev);
        }
        // 若进入时 current 正是已释放的 shared context，改为传入 primary自身以促使解绑为 NULL，避免二次绑定悬空上下文。
        let primary_restore = if shared_addr != 0 && prev_addr == shared_addr {
            backend::capture_current()
        } else {
            previous
        };
        backend::teardown_context(f.storage, primary_restore);
    }
}

pub fn make_current() {
    let _ = frontend_ref(|f| backend::make_current(&f.storage));
}

pub fn cgl_current() -> usize {
    backend::current_address()
}

pub fn cgl_set(ctx: usize) {
    backend::set_current_raw(ctx);
}

pub fn frontend_ctx_address() -> usize {
    frontend_ref(|f| backend::context_address(&f.storage)).unwrap_or(0)
}

pub fn frontend_shared_ctx_address() -> usize {
    frontend_ref(|f| {
        f.shared_storage
            .as_ref()
            .map(backend::context_address)
            .unwrap_or(0)
    })
    .unwrap_or(0)
}

/// 借助 Drop 恢复调用前的 OpenGL current context（Slint femtovg 在部分平台使用自身 GL 上下文）。
pub struct CurrentContextGuard {
    previous: backend::SavedContext,
}

impl Drop for CurrentContextGuard {
    fn drop(&mut self) {
        backend::restore_current(self.previous);
    }
}

pub fn make_current_guard() -> CurrentContextGuard {
    let previous = backend::capture_current();
    make_current();
    CurrentContextGuard { previous }
}

/// 卸载阶段专用的上下文守卫：捕获卸载前状态并切入前端上下文；若卸载前就是外部上下文（例如 Slint），
/// 则在 Drop 阶段恢复外部上下文；若之前即前端主/共享上下文（已由 teardown 销毁），则跳过恢复避免悬空绑定。
pub struct TeardownRestoreGuard {
    previous: backend::SavedContext,
    prev_addr: usize,
    ours_addr: usize,
    shared_addr: usize,
}

impl Drop for TeardownRestoreGuard {
    fn drop(&mut self) {
        if self.prev_addr != 0
            && self.prev_addr != self.ours_addr
            && self.prev_addr != self.shared_addr
        {
            backend::restore_current(self.previous);
        } else {
            backend::set_current_raw(0);
        }
    }
}

pub fn begin_teardown_restore_guard() -> TeardownRestoreGuard {
    let previous = backend::capture_current();
    let prev_addr = backend::current_address();
    let ours_addr = frontend_ctx_address();
    let shared_addr = frontend_shared_ctx_address();
    make_current();
    TeardownRestoreGuard {
        previous,
        prev_addr,
        ours_addr,
        shared_addr,
    }
}

/// 前端 get_proc_address 实现，同时拦截 `glBindFramebuffer(EXT)` 把 FBO 0 重定向到前端 FBO。
pub fn get_proc_address(name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return std::ptr::null_mut();
    }
    if let Ok(name_str) = unsafe { CStr::from_ptr(name).to_str() } {
        if matches!(name_str, "glBindFramebuffer" | "glBindFramebufferEXT") {
            return bind_framebuffer_redirect as *const c_void as *mut c_void;
        }
    }
    backend::raw_proc_address(name)
}

unsafe extern "system" fn bind_framebuffer_redirect(target: u32, framebuffer: u32) {
    let Some((fbo, bind_fn)) = frontend_ref(|f| (f.framebuffer, f.procs.bind_framebuffer)) else {
        return;
    };
    let real = if framebuffer == 0 { fbo } else { framebuffer };
    bind_fn(target, real);
}

pub fn ensure_fbo(width: u32, height: u32, depth: bool, stencil: bool) {
    frontend_mut(|f| {
        if width == 0 || height == 0 {
            return;
        }
        if f.fbo_width == width
            && f.fbo_height == height
            && f.framebuffer != 0
            && f.fbo_depth_stencil == (depth || stencil)
        {
            return;
        }
        let p = f.procs;
        let ours_addr = backend::context_address(&f.storage);
        let cur_addr = backend::current_address();
        let saved_ctx = if cur_addr != ours_addr {
            let prev = backend::capture_current();
            backend::make_current(&f.storage);
            Some(prev)
        } else {
            None
        };
        unsafe {
            let mut prev_fbo: i32 = 0;
            let mut prev_tex: i32 = 0;
            let mut prev_rb: i32 = 0;
            (p.get_integer_v)(GL_FRAMEBUFFER_BINDING, &mut prev_fbo);
            (p.get_integer_v)(GL_TEXTURE_BINDING_2D, &mut prev_tex);
            (p.get_integer_v)(GL_RENDERBUFFER_BINDING, &mut prev_rb);

            if f.framebuffer == 0 {
                (p.gen_framebuffers)(1, &mut f.framebuffer);
            }
            (p.bind_framebuffer)(GL_FRAMEBUFFER, f.framebuffer);
            if f.framebuffer_storage == 0 {
                (p.gen_textures)(1, &mut f.framebuffer_storage);
            }
            if f.depth_stencil_rb != 0 {
                (p.delete_renderbuffers)(1, &f.depth_stencil_rb);
                f.depth_stencil_rb = 0;
            }
            (p.bind_texture)(GL_TEXTURE_2D, f.framebuffer_storage);
            (p.tex_image_2d)(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8 as i32,
                width as i32,
                height as i32,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                std::ptr::null(),
            );
            (p.tex_parameter_i)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST as i32);
            (p.tex_parameter_i)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST as i32);
            (p.framebuffer_texture_2d)(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                f.framebuffer_storage,
                0,
            );
            if depth || stencil {
                (p.gen_renderbuffers)(1, &mut f.depth_stencil_rb);
                (p.bind_renderbuffer)(GL_RENDERBUFFER, f.depth_stencil_rb);
                (p.renderbuffer_storage)(
                    GL_RENDERBUFFER,
                    GL_DEPTH24_STENCIL8,
                    width as i32,
                    height as i32,
                );
                (p.framebuffer_renderbuffer)(
                    GL_FRAMEBUFFER,
                    GL_DEPTH_STENCIL_ATTACHMENT,
                    GL_RENDERBUFFER,
                    f.depth_stencil_rb,
                );
                (p.bind_renderbuffer)(GL_RENDERBUFFER, prev_rb.max(0) as u32);
            }
            (p.bind_texture)(GL_TEXTURE_2D, prev_tex.max(0) as u32);
            (p.bind_framebuffer)(GL_FRAMEBUFFER, prev_fbo.max(0) as u32);
        }
        if let Some(prev) = saved_ctx {
            backend::restore_current(prev);
        }
        f.fbo_width = width;
        f.fbo_height = height;
        f.fbo_depth_stencil = depth || stencil;
    });
}

pub fn read_pixels_into(framebuffer: u32, width: u32, height: u32, dst: &mut [u8]) -> bool {
    let Some(need) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return false;
    };
    if need == 0 || dst.len() < need {
        return false;
    }
    if framebuffer == 0 {
        let (depth, stencil) = frontend_ref(|f| (f.depth, f.stencil)).unwrap_or((false, false));
        ensure_fbo(width, height, depth, stencil);
    }
    let Some((default_fb, procs)) = frontend_ref(|f| (f.framebuffer, f.procs)) else {
        return false;
    };
    let fb = if framebuffer == 0 {
        default_fb
    } else {
        framebuffer
    };
    if fb == 0 {
        return false;
    }
    let pixels = &mut dst[..need];
    unsafe {
        (procs.bind_framebuffer)(GL_READ_FRAMEBUFFER, fb);
        (procs.read_pixels)(
            0,
            0,
            width as i32,
            height as i32,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            pixels.as_mut_ptr().cast(),
        );
        (procs.bind_framebuffer)(GL_READ_FRAMEBUFFER, 0);
    }
    let stride = width as usize * 4;
    let rows = height as usize;
    for row in 0..rows / 2 {
        let top_start = row * stride;
        let bottom_start = (rows - 1 - row) * stride;
        let (a, b) = pixels.split_at_mut(bottom_start);
        a[top_start..top_start + stride].swap_with_slice(&mut b[..stride]);
    }
    true
}

pub fn read_pixels(framebuffer: u32, width: u32, height: u32) -> Option<Vec<u8>> {
    let need = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    if need == 0 {
        return None;
    }
    let mut pixels = vec![0u8; need];
    read_pixels_into(framebuffer, width, height, &mut pixels).then_some(pixels)
}

/// 将 GL 帧缓冲读取为不透明 RGBA（alpha 强制 0xFF），避免核心写入非 255 alpha 导致前端半透发暗。
pub fn read_opaque_pixels_into(framebuffer: u32, width: u32, height: u32, dst: &mut [u8]) -> bool {
    if !read_pixels_into(framebuffer, width, height, dst) {
        return false;
    }
    if let Some(need) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
    {
        clamp_opaque_alpha(&mut dst[..need]);
    }
    true
}

/// 分配并返回不透明 RGBA 帧，供 Libretro GL 核心输出到视频管线或 UI 图像。
pub fn read_opaque_pixels(framebuffer: u32, width: u32, height: u32) -> Option<Vec<u8>> {
    let need = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    if need == 0 {
        return None;
    }
    let mut pixels = vec![0u8; need];
    read_opaque_pixels_into(framebuffer, width, height, &mut pixels).then_some(pixels)
}

fn clamp_opaque_alpha(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        px[3] = 0xff;
    }
}

unsafe extern "C" fn get_proc_address_cb(name: *const c_char) -> *const c_void {
    get_proc_address(name)
}

unsafe extern "C" fn get_current_framebuffer_cb() -> usize {
    current_framebuffer() as usize
}

pub fn fill_gl_callback(callback: &mut crate::vulkan_context::RetroHwRenderCallback) {
    callback.get_proc_address = Some(get_proc_address_cb);
    callback.get_current_framebuffer = Some(get_current_framebuffer_cb);
}

pub fn request_fbo_size(width: u32, height: u32, depth: bool, stencil: bool) {
    ensure_fbo(width, height, depth, stencil);
}

#[cfg(test)]
mod tests {
    use super::*;

    static GL_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn desktop_gl_frontend_creates_and_tears_down_cleanly() {
        let _guard = GL_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        // 仅验证当前运行平台至少能干净创建/销毁上下文或在无显示设备时返回清晰错误而不 panic。
        match create(true, true, false, 3, 2) {
            Ok(frontend) => {
                let addr = backend::context_address(&frontend.storage);
                assert_ne!(addr, 0);
                install(frontend);
                ensure_fbo(64, 64, true, false);
                assert_ne!(current_framebuffer(), 0);
                take_frontend_and_teardown();
                assert!(!frontend_ready());
            }
            Err(err) => {
                assert!(!err.is_empty());
            }
        }
    }

    #[test]
    fn gl_shared_context_creates_and_tears_down_cleanly() {
        let _guard = GL_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let before = backend::current_address();
        match create(true, true, false, 3, 2) {
            Ok(frontend) => {
                let primary_addr = backend::context_address(&frontend.storage);
                install(frontend);
                let shared_addr = enable_shared_context().expect("shared GL context");
                assert_ne!(shared_addr, 0);
                assert_ne!(shared_addr, primary_addr);
                assert!(shared_context_ready());
                take_frontend_and_teardown();
                assert!(!shared_context_ready());
                assert!(!frontend_ready());
            }
            Err(err) => {
                assert!(!err.is_empty());
            }
        }
        assert_eq!(backend::current_address(), before);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_modern_wgl_probe_returns_cleanly_without_leaking_current_context() {
        let before = backend::current_address();
        let _supported_33 = probe_modern_wgl_context(true, 3, 3);
        let _supported_41 = probe_modern_wgl_context(true, 4, 1);
        assert_eq!(backend::current_address(), before);
    }

    #[test]
    fn gl_version_and_compat_probes_do_not_leak_current_context() {
        let before = backend::current_address();
        let _compat = gl_compat_supported();
        let _core_33 = gl_core_version_supported(3, 3);
        let core_43 = gl_core_version_supported(4, 3);
        #[cfg(target_os = "macos")]
        assert!(!core_43, "macOS OpenGL caps at 4.1 Core");
        let _ = core_43;
        assert_eq!(backend::current_address(), before);
    }

    #[test]
    fn clamp_opaque_alpha_forces_full_alpha_on_every_pixel() {
        let mut rgba = vec![10, 20, 30, 0, 200, 150, 100, 42, 255, 255, 255, 255];
        clamp_opaque_alpha(&mut rgba);
        assert_eq!(
            rgba,
            vec![10, 20, 30, 255, 200, 150, 100, 255, 255, 255, 255, 255]
        );
    }
}
