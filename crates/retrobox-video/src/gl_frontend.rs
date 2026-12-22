//! libretro OpenGL hw render 前端（阶段 D/GL 支持落地）。
//!
//! macOS 上通过 CGL 创建无 drawable 的 headless GL context（核心渲染到
//! 自己的 FBO，前端按需 `glReadPixels` 回读 RGBA），与 `vulkan_frontend`
//! 对称地实现 `retro_hw_render_callback`（OpenGL / OpenGL Core / GLES）。
//!
//! 实测解锁：N64（mupen64plus-next）、3DS（Citra）等 OpenGL 系核心
//! ——此前它们在 Vulkan-only 前端上报
//! "libretro frontend doesn't have OpenGL support" / "Failed to set HW
//! renderer"（2026-12-23，kickoff v0.5.31-33）。
//!
//! 线程模型：context 在加载线程创建并 current；`retro_run`（后台模拟
//! 线程）每帧开始前重新 `make_current`，回读在同一线程完成。

#![allow(non_snake_case, non_upper_case_globals, clippy::too_many_arguments)]

use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock};

// ---- CGL（macOS OpenGL framework） ------------------------------------

type CGLContextObj = *mut c_void;
type CGLPixelFormatObj = *mut c_void;

/// kCGLPFAOpenGLProfile
const K_CGL_PFA_OPENGL_PROFILE: u32 = 99;
/// kCGLOGLPVersion_Legacy（GL 2.1）
const K_CGL_OGLP_LEGACY: u32 = 0x1000;
/// kCGLOGLPVersion_3_2_Core（macOS 上实际提供 4.1 core）。
/// 注意不是 0x2000：正确值来自 OpenGL/OpenGL.h（早先 0x2000 是笔误，
/// 导致本机 core profile 请求报 kCGLBadAttribute）。
const K_CGL_OGLP_3_2_CORE: u32 = 0x3200;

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
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlopen(filename: *const c_char, flag: i32) -> *mut c_void;
}

/// RTLD_DEFAULT（macOS）
const RTLD_DEFAULT: *mut c_void = (-2isize) as *mut c_void;

// ---- 核心 GL 函数（OpenGL framework 直接导出，前端回读/FBO 用） --------

unsafe extern "C" {
    fn glGenFramebuffers(n: i32, ids: *mut u32);
    fn glBindFramebuffer(target: u32, framebuffer: u32);
    fn glGenRenderbuffers(n: i32, ids: *mut u32);
    fn glBindRenderbuffer(target: u32, renderbuffer: u32);
    fn glRenderbufferStorage(
        target: u32,
        internalformat: u32,
        width: i32,
        height: i32,
    );
    fn glFramebufferRenderbuffer(
        target: u32,
        attachment: u32,
        renderbuffertarget: u32,
        renderbuffer: u32,
    );
    fn glGenTextures(n: i32, ids: *mut u32);
    fn glBindTexture(target: u32, texture: u32);
    fn glTexImage2D(
        target: u32,
        level: i32,
        internalformat: i32,
        width: i32,
        height: i32,
        border: i32,
        format: u32,
        ty: u32,
        pixels: *const c_void,
    );
    fn glFramebufferTexture2D(
        target: u32,
        attachment: u32,
        textarget: u32,
        texture: u32,
        level: i32,
    );
    fn glCheckFramebufferStatus(target: u32) -> u32;
    fn glGetError() -> u32;
    fn glGetString(name: u32) -> *const c_char;
    fn glClearColor(r: f32, g: f32, b: f32, a: f32);
    fn glClear(mask: u32);
    fn glFinish();
    fn glGetIntegerv(pname: u32, data: *mut i32);
    fn glReadPixels(
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        format: u32,
        ty: u32,
        pixels: *mut c_void,
    );
}

const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_READ_FRAMEBUFFER: u32 = 0x8CA8;
const GL_RENDERBUFFER: u32 = 0x8D41;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_DEPTH_STENCIL_ATTACHMENT: u32 = 0x821A;
const GL_DEPTH24_STENCIL8: u32 = 0x88F0;
const GL_RGBA8: u32 = 0x8058;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_TEXTURE_2D: u32 = 0xDE1;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_NEAREST: u32 = 0x2600;

// ---- 前端对象 ----------------------------------------------------------

pub struct GlFrontend {
    pub ctx: CGLContextObj,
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

/// 槽位包装：CGL/OpenGL 句柄为裸指针，跨线程移交由调用方保证线程亲和
/// （同 vulkan_frontend::FrontendSlot）。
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

// ---- 创建 --------------------------------------------------------------

/// 按核心请求创建 headless GL context 与 FBO。
///
/// - `core_profile`：RETRO_HW_CONTEXT_OPENGL_CORE / OPENGLES3 时为 true
///   （macOS 提供 4.1 core context，兼容 GL 3.3 需求）；否则 legacy（2.1）。
/// - `depth`/`stencil`：核心是否需要深度/模板附件（FBO 一并创建）。
pub fn create(
    core_profile: bool,
    depth: bool,
    stencil: bool,
    version_major: u32,
    version_minor: u32,
) -> Result<Box<GlFrontend>, String> {
    // 本机实测（2026-12-23）：Core profile（0x2000/0x4000）请求被 CGL 以
    // kCGLBadAttribute(10000) 拒绝，仅 Legacy（GL 2.1）可用——按需降级。
    let profile = if core_profile { K_CGL_OGLP_3_2_CORE } else { K_CGL_OGLP_LEGACY };
    let mut pix: CGLPixelFormatObj = std::ptr::null_mut();
    let mut npix: i32 = 0;
    let attribs: [u32; 3] = [K_CGL_PFA_OPENGL_PROFILE, profile, 0];
    let mut err = unsafe { CGLChoosePixelFormat(attribs.as_ptr(), &mut pix, &mut npix) };
    if err != 0 || pix.is_null() {
        eprintln!(
            "[gl] CGL profile {profile:#x} 不可用（err={err}），降级 Legacy GL 2.1"
        );
        let fallback: [u32; 3] = [K_CGL_PFA_OPENGL_PROFILE, K_CGL_OGLP_LEGACY, 0];
        err = unsafe { CGLChoosePixelFormat(fallback.as_ptr(), &mut pix, &mut npix) };
        if err != 0 || pix.is_null() {
            return Err(format!("CGLChoosePixelFormat 失败: {err}"));
        }
    }
    let mut ctx: CGLContextObj = std::ptr::null_mut();
    let err = unsafe { CGLCreateContext(pix, std::ptr::null_mut(), &mut ctx) };
    unsafe { CGLReleasePixelFormat(pix) };
    if err != 0 || ctx.is_null() {
        return Err(format!("CGLCreateContext 失败: {err}"));
    }
    unsafe { CGLSetCurrentContext(ctx) };

    let mut frontend = Box::new(GlFrontend {
        ctx,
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
    });

    // 核心在 context_reset 时会用前端的 proc address 加载 GL 函数，
    // 先确认符号可见（OpenGL.framework 已链接，dlsym 即可达）。
    let probe = c"glGenFramebuffers";
    let ptr = unsafe { dlsym(RTLD_DEFAULT, probe.as_ptr()) };
    if ptr.is_null() {
        return Err("OpenGL 符号不可见（dlsym 失败）".into());
    }
    Ok(frontend)
}

/// 安装到全局槽位（interface 回调的目标）。
pub fn install(frontend: Box<GlFrontend>) {
    if let Ok(mut guard) = frontend_slot().lock() {
        guard.0 = Some(frontend);
    }
}

/// 当前前端是否已就绪。
pub fn frontend_ready() -> bool {
    frontend_ref(|_| ()).is_some()
}

/// 渲染目标 FBO（核心经 GET_CURRENT_FRAMEBUFFER 回调获取）。
pub fn current_framebuffer() -> u32 {
    frontend_ref(|f| f.framebuffer).unwrap_or(0)
}

/// 释放前端持有的 GL 资源（unload / 回退时调用）。
pub fn take_frontend_and_teardown() {
    if let Some(mut f) = take_frontend() {
        let previous = unsafe { CGLGetCurrentContext() };
        unsafe {
            CGLSetCurrentContext(f.ctx);
            if f.framebuffer != 0 {
                glDeleteFramebuffers(1, &f.framebuffer);
            }
            if f.framebuffer_storage != 0 {
                glDeleteTextures(1, &f.framebuffer_storage);
            }
            if f.depth_stencil_rb != 0 {
                glDeleteRenderbuffers(1, &f.depth_stencil_rb);
            }
            // 若 previous 就是即将释放的我们自己（调用方刚把 ours 设为
            // current 且原 current 也是 ours），不能恢复它，置空。
            let restore = if previous == f.ctx { std::ptr::null_mut() } else { previous };
            CGLSetCurrentContext(restore);
            CGLReleaseContext(f.ctx);
            f.ctx = std::ptr::null_mut();
        }
    }
}

unsafe extern "C" {
    fn glDeleteFramebuffers(n: i32, framebuffers: *const u32);
    fn glDeleteTextures(n: i32, textures: *const u32);
    fn glDeleteRenderbuffers(n: i32, renderbuffers: *const u32);
}

// ---- current / proc address -------------------------------------------

/// 让 headless context 在当前线程生效（retro_run / 回读前调用）。
pub fn make_current() {
    frontend_ref(|f| f.ctx).inspect(|ctx| unsafe {
        CGLSetCurrentContext(*ctx);
    });
}

/// 当前线程的 CGL current context（原始指针数值，便于外部比较/恢复）。
pub fn cgl_current() -> usize {
    unsafe { CGLGetCurrentContext() as usize }
}

/// 设置当前线程的 CGL current context（0 = 置空）。
pub fn cgl_set(ctx: usize) {
    unsafe {
        CGLSetCurrentContext(ctx as CGLContextObj);
    }
}

/// 当前前端 GL context 的指针数值（0 表示无）。
pub fn frontend_ctx_address() -> usize {
    frontend_ref(|f| f.ctx as usize).unwrap_or(0)
}

/// 借助 Drop 恢复调用前的 CGL current context。
///
/// Slint（femtovg）在 macOS 上用 OpenGL 渲染 UI，有自己的 current context；
/// 在 UI 线程上调用核心（存档、卸载等）时把我们的 headless context 设为
/// current，必须在使用完恢复原 context，否则 Slint 的渲染上下文被顶掉，
/// 界面整屏空白（2026-12-23 实测）。
pub struct CurrentContextGuard {
    previous: CGLContextObj,
}

impl Drop for CurrentContextGuard {
    fn drop(&mut self) {
        unsafe {
            CGLSetCurrentContext(self.previous);
        }
    }
}

/// 把我们的 headless GL context 设为该线程 current，并返回恢复守卫。
pub fn make_current_guard() -> CurrentContextGuard {
    let previous = unsafe { CGLGetCurrentContext() };
    make_current();
    CurrentContextGuard { previous }
}

/// 前端 get_proc_address 实现：对 OpenGL.framework 句柄 dlsym（dlopen
/// 幂等）；拿不到再退 RTLD_DEFAULT（RetroArch macOS 前端同法）。
pub fn get_proc_address(name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return std::ptr::null_mut();
    }
    // GLideN64（mupen64plus-next）用函数指针直接调真实 GL，绘制到默认
    // framebuffer 0。我们的是无 drawable 的 CGL headless context，FBO 0 不
    // 可渲染 → 画面全黑（2026-12-23 实测）。拦截 glBindFramebuffer：把 0
    // 重定向到前端 FBO（与 RetroArch 有窗口 drawable 的语义对齐）。
    if let Ok(name_str) = unsafe { CStr::from_ptr(name).to_str() } {
        if matches!(name_str, "glBindFramebuffer" | "glBindFramebufferEXT") {
            return bind_framebuffer_redirect as *const c_void as *mut c_void;
        }
    }
    unsafe {
        let handle = opengl_framework_handle();
        if !handle.is_null() {
            let sym = dlsym(handle, name);
            if !sym.is_null() {
                return sym;
            }
        }
        dlsym(RTLD_DEFAULT, name)
    }
}

/// glBindFramebuffer 的拦截实现：framebuffer 0（默认帧缓冲）映射为前端 FBO。
unsafe extern "C" fn bind_framebuffer_redirect(target: u32, framebuffer: u32) {
    let real = if framebuffer == 0 {
        // 取前端当前 FBO（无锁死风险：绑定调用来自核心渲染线程，不在持有槽锁时）。
        frontend_ref(|f| f.framebuffer).unwrap_or(0)
    } else {
        framebuffer
    };
    glBindFramebuffer(target, real);
}

/// OpenGL.framework 的 dlopen 句柄（进程内单例句柄，RTLD_LAZY|RTLD_GLOBAL）。
fn opengl_framework_handle() -> *mut c_void {
    use std::sync::OnceLock;
    static HANDLE: OnceLock<usize> = OnceLock::new();
    let raw = *HANDLE.get_or_init(|| unsafe {
        let path = c"/System/Library/Frameworks/OpenGL.framework/OpenGL";
        dlopen(path.as_ptr(), 0x1 | 0x100) as usize
    });
    raw as *mut c_void
}

// ---- FBO 与回读 --------------------------------------------------------

/// 确保渲染目标 FBO 尺寸/附件就绪（核心经回调请求渲染目标）。
pub fn ensure_fbo(width: u32, height: u32, depth: bool, stencil: bool) {
    frontend_mut(|f| {
        if width == 0 || height == 0 {
            return;
        }
        if f.fbo_width == width && f.fbo_height == height && f.framebuffer != 0 && f.fbo_depth_stencil == (depth || stencil) {
            return;
        }
        unsafe {
            if f.framebuffer == 0 {
                glGenFramebuffers(1, &mut f.framebuffer);
            }
            glBindFramebuffer(GL_FRAMEBUFFER, f.framebuffer);
            if f.framebuffer_storage == 0 {
                glGenTextures(1, &mut f.framebuffer_storage);
            }
            if f.depth_stencil_rb != 0 {
                glDeleteRenderbuffers(1, &f.depth_stencil_rb);
                f.depth_stencil_rb = 0;
            }
            glBindTexture(GL_TEXTURE_2D, f.framebuffer_storage);
            glTexImage2D(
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
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST as i32);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST as i32);
            glFramebufferTexture2D(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                f.framebuffer_storage,
                0,
            );
            if depth || stencil {
                glGenRenderbuffers(1, &mut f.depth_stencil_rb);
                glBindRenderbuffer(GL_RENDERBUFFER, f.depth_stencil_rb);
                glRenderbufferStorage(GL_RENDERBUFFER, GL_DEPTH24_STENCIL8, width as i32, height as i32);
                glFramebufferRenderbuffer(
                    GL_FRAMEBUFFER,
                    GL_DEPTH_STENCIL_ATTACHMENT,
                    GL_RENDERBUFFER,
                    f.depth_stencil_rb,
                );
                glBindRenderbuffer(GL_RENDERBUFFER, 0);
            }
            glBindFramebuffer(GL_FRAMEBUFFER, 0);
        }
        f.fbo_width = width;
        f.fbo_height = height;
        f.fbo_depth_stencil = depth || stencil;
    });
}

unsafe extern "C" {
    fn glTexParameteri(target: u32, pname: u32, param: i32);
}

/// 回读渲染目标 FBO 为 RGBA（左下原点 → 翻转为左上，与软件帧一致）。
/// framebuffer=0 时回读当前前端 FBO；核心自管 FBO 时可传其 id。
pub fn read_pixels(framebuffer: u32, width: u32, height: u32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    // 核心实际几何（video_cb 报告的 640x480）可能大于 av_info 初始几何
    // （320x240）：回读前按实际尺寸重建/放大前端 FBO，否则读越界/抓到旧尺寸。
    if framebuffer == 0 {
        let (depth, stencil) = frontend_ref(|f| (f.depth, f.stencil)).unwrap_or((false, false));
        ensure_fbo(width, height, depth, stencil);
    }
    let fb = if framebuffer == 0 {
        frontend_ref(|f| f.framebuffer).unwrap_or(0)
    } else {
        framebuffer
    };
    if fb == 0 {
        return None;
    }
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    unsafe {
        glBindFramebuffer(GL_READ_FRAMEBUFFER, fb);
        glReadPixels(
            0,
            0,
            width as i32,
            height as i32,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            pixels.as_mut_ptr().cast(),
        );
        glBindFramebuffer(GL_READ_FRAMEBUFFER, 0);
    }
    // GL 帧为左下原点：行序翻转为左上，交显示层（一次性 O(n)）。
    let stride = width as usize * 4;
    let rows = height as usize;
    for row in 0..rows / 2 {
        let top_start = row * stride;
        let bottom_start = (rows - 1 - row) * stride;
        let (a, b) = pixels.split_at_mut(bottom_start);
        a[top_start..top_start + stride].swap_with_slice(&mut b[..stride]);
    }
    Some(pixels)
}

// ---- libretro 回调（经 retro_hw_render_callback 交给核心） -------------

unsafe extern "C" fn get_proc_address_cb(name: *const c_char) -> *const c_void {
    get_proc_address(name)
}

unsafe extern "C" fn get_current_framebuffer_cb() -> usize {
    current_framebuffer() as usize
}

/// 回填 GL hw render 回调的函数指针与参数（供 libretro.rs 的 SET_HW_RENDER
/// 处理分支在核心请求 OpenGL 时使用）。
pub fn fill_gl_callback(callback: &mut crate::vulkan_context::RetroHwRenderCallback) {
    callback.get_proc_address = Some(get_proc_address_cb);
    callback.get_current_framebuffer = Some(get_current_framebuffer_cb);
}

/// FBO 尺寸更新（av_info 几何变化时由 libretro.rs 调用）。
pub fn request_fbo_size(width: u32, height: u32, depth: bool, stencil: bool) {
    ensure_fbo(width, height, depth, stencil);
}
