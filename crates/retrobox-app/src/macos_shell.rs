//! macOS 桌面外壳适配：运行时设置 Dock 图标、无边框窗口原生最小化与 Metal→OpenGL 零拷贝桥接。

use crate::AppWindow;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "macos")]
use std::sync::Mutex;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn retrobox_macos_set_dock_icon(rgba_premul: *const u8, width: u32, height: u32);
    fn retrobox_macos_minimize_key_window();
    fn retrobox_macos_configure_frameless_window(ns_view_ptr: *mut std::ffi::c_void);
    fn rb_gl_iosurface_init() -> bool;
    fn rb_gl_iosurface_tex_id(slot: u32) -> u32;
    fn rb_gl_iosurface_context_ready() -> bool;
    fn rb_gl_iosurface_blit(io_surface_ptr: usize, width: u32, height: u32, slot: u32) -> bool;
    fn rb_gl_iosurface_teardown();
}

static GL_ZERO_COPY_READY: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "macos")]
const GL_IOSURFACE_SLOT_COUNT: usize = 32;

#[cfg(target_os = "macos")]
#[derive(Clone)]
struct PendingGlBlit {
    io_surface_ptr: usize,
    width: u32,
    height: u32,
    slot: u32,
    _lease: Option<std::sync::Arc<retrobox_video::enhance::NativeSurfaceLease>>,
}

#[cfg(target_os = "macos")]
static PENDING_GL_BLITS: Mutex<[Option<PendingGlBlit>; GL_IOSURFACE_SLOT_COUNT]> =
    Mutex::new([const { None }; GL_IOSURFACE_SLOT_COUNT]);

/// 当前渲染会话是否已就绪 macOS Metal IOSurface → Slint OpenGL 零拷贝直通。
pub(crate) fn zero_copy_gl_ready() -> bool {
    cfg!(target_os = "macos") && GL_ZERO_COPY_READY.load(Ordering::Acquire)
}

/// 在 Slint OpenGL `RenderingSetup` 阶段初始化 IOSurface→GL 互操作状态。
pub(crate) fn on_gl_rendering_setup() {
    #[cfg(target_os = "macos")]
    {
        let ok = unsafe { rb_gl_iosurface_init() };
        GL_ZERO_COPY_READY.store(ok, Ordering::Release);
    }
}

/// 在 Slint OpenGL `RenderingTeardown` 阶段释放互操作资源。
pub(crate) fn on_gl_rendering_teardown() {
    #[cfg(target_os = "macos")]
    {
        GL_ZERO_COPY_READY.store(false, Ordering::Release);
        if let Ok(mut g) = PENDING_GL_BLITS.lock() {
            for slot in g.iter_mut() {
                *slot = None;
            }
        }
        unsafe { rb_gl_iosurface_teardown() };
    }
}

/// 登记待在下一 `BeforeRendering` 阶段同步进 Slint `BorrowedOpenGLTexture` 的 `IOSurface`。
pub(crate) fn prepare_iosurface_image(
    io_surface_ptr: usize,
    width: u32,
    height: u32,
    slot: u32,
    lease: Option<std::sync::Arc<retrobox_video::enhance::NativeSurfaceLease>>,
) -> Option<(slint::Image, std::num::NonZeroU32)> {
    #[cfg(target_os = "macos")]
    {
        let idx = slot as usize;
        if !zero_copy_gl_ready()
            || io_surface_ptr == 0
            || width == 0
            || height == 0
            || idx >= GL_IOSURFACE_SLOT_COUNT
        {
            return None;
        }
        let tex_raw = unsafe { rb_gl_iosurface_tex_id(slot) };
        let tex_id = std::num::NonZeroU32::new(tex_raw)?;
        if let Ok(mut g) = PENDING_GL_BLITS.lock() {
            g[idx] = Some(PendingGlBlit {
                io_surface_ptr,
                width,
                height,
                slot,
                _lease: lease,
            });
        }
        let img = unsafe {
            slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(
                tex_id,
                [width, height].into(),
            )
        }
        .origin(slint::BorrowedOpenGLTextureOrigin::TopLeft)
        .build();
        Some((img, tex_id))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (io_surface_ptr, width, height, slot, lease);
        None
    }
}

/// 在 Slint OpenGL `BeforeRendering` 阶段执行 GPU 端 `IOSurface -> GL_TEXTURE_2D` 无拷贝传输。
pub(crate) fn flush_pending_iosurface_blit() {
    #[cfg(target_os = "macos")]
    {
        let pending = match PENDING_GL_BLITS.lock() {
            Ok(mut g) => std::mem::replace(&mut *g, [const { None }; GL_IOSURFACE_SLOT_COUNT]),
            Err(_) => return,
        };
        for job in pending.into_iter().flatten() {
            let _ = retrobox_video::enhance::macos::wait_iosurface_ready(job.io_surface_ptr);
            let ok = unsafe {
                rb_gl_iosurface_blit(job.io_surface_ptr, job.width, job.height, job.slot)
            };
            if !ok && !unsafe { rb_gl_iosurface_context_ready() } {
                GL_ZERO_COPY_READY.store(false, Ordering::Release);
            }
        }
    }
}

/// 将内置 SVG 图标光栅化后应用到当前应用（macOS Dock / Cmd+Tab）。
pub(crate) fn apply_dock_icon() {
    #[cfg(target_os = "macos")]
    {
        if let Ok(img) = slint::Image::load_from_svg_data(retrobox_ui::APP_ICON_SVG.as_bytes()) {
            if let Some(buf) = img.to_rgba8_premultiplied() {
                unsafe {
                    retrobox_macos_set_dock_icon(
                        buf.as_bytes().as_ptr(),
                        buf.width(),
                        buf.height(),
                    );
                }
            }
        }
    }
}

/// 导出 1024×1024 RGBA PNG 图标（供 `build-macos.sh` 生成 `.icns` 包内图标资源）。
#[doc(hidden)]
pub fn export_icon_png(dest: &std::path::Path) -> Result<(), String> {
    let img = slint::Image::load_from_svg_data(retrobox_ui::APP_ICON_SVG.as_bytes())
        .map_err(|e| format!("SVG load failed: {e}"))?;
    let buf = img
        .to_rgba8()
        .ok_or_else(|| "SVG rasterization returned empty buffer".to_owned())?;
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    image::save_buffer(
        dest,
        buf.as_bytes(),
        buf.width(),
        buf.height(),
        image::ColorType::Rgba8,
    )
    .map_err(|e| e.to_string())
}

/// 最小化主窗口：macOS 无边框窗口默认不带 `Miniaturizable` 掩码，需在桥接层补齐后调用 `miniaturize:`。
pub(crate) fn minimize_window(ui: &AppWindow) {
    #[cfg(target_os = "macos")]
    {
        let _ = ui;
        unsafe { retrobox_macos_minimize_key_window() };
    }
    #[cfg(not(target_os = "macos"))]
    {
        use slint::ComponentHandle;
        ui.window().set_minimized(true);
    }
}

/// 为 macOS 无边框窗口启用 `borderless_game` 全屏模式并隐藏原生标题栏/系统菜单栏遮挡。
#[cfg(target_os = "macos")]
pub(crate) fn configure_frameless_fullscreen(win: &slint::winit_030::winit::window::Window) {
    use slint::winit_030::winit::platform::macos::WindowExtMacOS;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    win.set_borderless_game(true);
    if let Ok(handle) = win.window_handle() {
        if let RawWindowHandle::AppKit(raw) = handle.as_raw() {
            unsafe {
                retrobox_macos_configure_frameless_window(raw.ns_view.as_ptr());
            }
        }
    }
}
