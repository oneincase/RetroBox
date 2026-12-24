//! macOS 桌面外壳适配：运行时设置 Dock 图标，并为无边框窗口启用原生最小化。

use crate::AppWindow;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn retrobox_macos_set_dock_icon(rgba_premul: *const u8, width: u32, height: u32);
    fn retrobox_macos_minimize_key_window();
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
pub(crate) fn export_icon_png(dest: &std::path::Path) -> Result<(), String> {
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
