//! Linux 平台差异：Vulkan loader 搜索（`libvulkan.so.1` / `libvulkan.so`）与无头 surface 扩展。

pub fn search_paths() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join("libvulkan.so.1").to_string_lossy().into_owned());
        }
    }
    out.extend([
        "libvulkan.so.1".to_owned(),
        "/usr/lib/x86_64-linux-gnu/libvulkan.so.1".to_owned(),
        "/usr/lib/libvulkan.so.1".to_owned(),
        "/usr/lib64/libvulkan.so.1".to_owned(),
    ]);
    out
}

/// Linux 无头协商所需的 instance 扩展（驱动实际提供时启用）。
pub const INSTANCE_EXTENSIONS: &[&str] = &["VK_KHR_surface", "VK_EXT_headless_surface"];

pub const INSTANCE_FLAGS: ash::vk::InstanceCreateFlags = ash::vk::InstanceCreateFlags::empty();

pub const DEVICE_EXTENSIONS: &[&str] = &[];
