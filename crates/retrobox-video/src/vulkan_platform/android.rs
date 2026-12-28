//! Android 平台差异：系统 Vulkan loader 搜索、离屏 ANativeWindow 协商与可选无头 surface 扩展。

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

pub fn search_paths() -> Vec<String> {
    vec![
        "libvulkan.so".to_owned(),
        "/system/lib64/libvulkan.so".to_owned(),
    ]
}

/// Android 实例扩展：若底层 ICD/模拟器支持 headless surface，协商阶段将按需启用；
/// 否则由宿主提供离屏 SurfaceTexture 背后的 `ANativeWindow` 构造 `VK_KHR_android_surface`。
pub const INSTANCE_EXTENSIONS: &[&str] = &[
    "VK_KHR_surface",
    "VK_KHR_android_surface",
    "VK_EXT_headless_surface",
    "VK_KHR_get_physical_device_properties2",
];

pub const INSTANCE_FLAGS: ash::vk::InstanceCreateFlags = ash::vk::InstanceCreateFlags::empty();

pub const DEVICE_EXTENSIONS: &[&str] = &[];

/// 宿主机提供的离屏 `ANativeWindow*` 句柄（供 Vulkan Android surface 协商使用）。
pub struct AndroidWindowHandle {
    pub window: *mut c_void,
    pub userdata: usize,
    pub release: unsafe extern "C" fn(*mut c_void, usize),
}

unsafe impl Send for AndroidWindowHandle {}

static WINDOW_PROVIDER: OnceLock<fn() -> Option<AndroidWindowHandle>> = OnceLock::new();
static SURFACE_WINDOWS: Mutex<Option<HashMap<u64, AndroidWindowHandle>>> = Mutex::new(None);

pub fn register_window_provider(provider: fn() -> Option<AndroidWindowHandle>) {
    let _ = WINDOW_PROVIDER.set(provider);
}

pub fn acquire_window() -> Option<AndroidWindowHandle> {
    WINDOW_PROVIDER.get().and_then(|f| f())
}

pub fn track_surface_window(surface_raw: u64, handle: AndroidWindowHandle) {
    let mut guard = SURFACE_WINDOWS.lock().unwrap();
    guard
        .get_or_insert_with(HashMap::new)
        .insert(surface_raw, handle);
}

pub fn release_surface_window(surface_raw: u64) {
    let handle = SURFACE_WINDOWS
        .lock()
        .unwrap()
        .as_mut()
        .and_then(|m| m.remove(&surface_raw));
    if let Some(h) = handle {
        unsafe { (h.release)(h.window, h.userdata) };
    }
}
