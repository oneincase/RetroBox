//! Windows 平台差异：Vulkan loader 搜索（由 `ash::Entry::load()` 加载系统 `vulkan-1.dll`）与 Win32 surface 扩展。

/// Windows 额外的 loader 搜索路径（优先交由系统的 `vulkan-1.dll`，同时兼容同目录 sidecar）。
pub fn search_paths() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join("vulkan-1.dll").to_string_lossy().into_owned());
        }
    }
    out
}

/// Windows 需要启用的可选 instance 扩展（仅当驱动实际支持时启用）。
pub const INSTANCE_EXTENSIONS: &[&str] = &["VK_KHR_surface", "VK_KHR_win32_surface"];

pub const INSTANCE_FLAGS: ash::vk::InstanceCreateFlags = ash::vk::InstanceCreateFlags::empty();

pub const DEVICE_EXTENSIONS: &[&str] = &[];
