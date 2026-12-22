//! 统一 Vulkan 前端后端的生命周期（计划 §5.1）。
//!
//! 阶段 1 的范围：loader 加载 → instance 创建 → physical device 枚举 →
//! capability 日志。后续阶段在同一模块上增加 logical device、queue、
//! command pool、command buffer 与同步对象管理。
//!
//! 所有 Vulkan 调用都集中在这里；`libretro.rs` 的 Vulkan ABI 只是把
//! `retro_hw_render_interface_vulkan` 的字段指回本模块的对象。

use crate::vulkan_platform::{self, LoaderError};

/// 一个 physical device 的能力摘要（日志与设备选择用）。
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub device_type: String,
    pub api_version: String,
    pub driver_version: u32,
    pub graphics_queue_family: Option<u32>,
    pub supports_compute: bool,
    pub supports_transfer: bool,
}

/// 初始化失败：带阶段，便于日志定位与软件回退决策。
#[derive(Debug, Clone)]
pub struct FrontendError {
    pub stage: &'static str,
    pub reason: String,
}

impl std::fmt::Display for FrontendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.stage, self.reason)
    }
}

impl From<LoaderError> for FrontendError {
    fn from(error: LoaderError) -> Self {
        Self {
            stage: error.stage,
            reason: error.reason,
        }
    }
}

fn vk_result(code: ash::vk::Result) -> String {
    format!("{code:?}")
}

/// Vulkan 启动探测结果：可用于诊断日志，也可供设备选择复用。
#[derive(Debug, Clone)]
pub struct Probe {
    pub loader_path: String,
    pub instance_api_version: String,
    pub devices: Vec<DeviceInfo>,
    pub enabled_instance_extensions: Vec<String>,
}

/// 阶段 1 的探测：加载 loader、创建 instance、枚举物理设备。
/// 失败返回带阶段的错误；调用方据此决定「Vulkan unavailable」并回退软件渲染。
pub fn probe() -> Result<Probe, FrontendError> {
    let loaded = vulkan_platform::load_vulkan_loader().map_err(FrontendError::from)?;

    let app_info = ash::vk::ApplicationInfo {
        p_application_name: c"RetroBox".as_ptr(),
        application_version: ash::vk::make_api_version(0, 0, 1, 0),
        p_engine_name: c"RetroBox".as_ptr(),
        engine_version: ash::vk::make_api_version(0, 0, 1, 0),
        api_version: ash::vk::make_api_version(0, 1, 1, 0),
        ..Default::default()
    };

    // 只启用本平台实际提供的扩展（后续设备能力不足时降级）。
    let available = unsafe { loaded.entry.enumerate_instance_extension_properties(None) }
        .map_err(|e| FrontendError {
            stage: "instance_extensions",
            reason: format!("枚举 instance 扩展失败: {}", vk_result(e)),
        })?;
    let available_names: Vec<String> = available
        .iter()
        .map(|p| {
            p.extension_name_as_c_str()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();

    let mut enabled: Vec<String> = Vec::new();
    #[cfg(target_os = "macos")]
    for wanted in vulkan_platform::macos::INSTANCE_EXTENSIONS {
        if available_names.iter().any(|name| name == wanted) {
            enabled.push((*wanted).to_owned());
        }
    }
    // 指针必须是带 NUL 的 C 字符串，CString 需存活到 create_instance 之后。
    let extension_cstrings: Vec<std::ffi::CString> = enabled
        .iter()
        .map(|name| std::ffi::CString::new(name.as_str()).unwrap())
        .collect();
    let extension_ptrs: Vec<*const std::ffi::c_char> = extension_cstrings
        .iter()
        .map(|name| name.as_ptr())
        .collect();

    let mut flags = ash::vk::InstanceCreateFlags::empty();
    #[cfg(target_os = "macos")]
    {
        flags = vulkan_platform::macos::INSTANCE_FLAGS;
    }

    let create_info = ash::vk::InstanceCreateInfo {
        p_application_info: &app_info,
        enabled_extension_count: extension_ptrs.len() as u32,
        pp_enabled_extension_names: extension_ptrs.as_ptr(),
        flags,
        ..Default::default()
    };
    let instance = unsafe { loaded.entry.create_instance(&create_info, None) }
        .map_err(|e| FrontendError {
            stage: "instance",
            reason: format!("vkCreateInstance 失败: {}", vk_result(e)),
        })?;

    let instance_version = unsafe { loaded.entry.try_enumerate_instance_version() }
        .ok()
        .flatten()
        .unwrap_or(ash::vk::make_api_version(0, 1, 0, 0));

    let devices = unsafe { enumerate_devices(&instance) };

    unsafe { instance.destroy_instance(None) };

    Ok(Probe {
        loader_path: loaded.path,
        instance_api_version: fmt_version(instance_version),
        devices,
        enabled_instance_extensions: enabled,
    })
}

fn fmt_version(version: u32) -> String {
    format!(
        "{}.{}.{}",
        ash::vk::api_version_major(version),
        ash::vk::api_version_minor(version),
        ash::vk::api_version_patch(version)
    )
}

unsafe fn enumerate_devices(instance: &ash::Instance) -> Vec<DeviceInfo> {
    let physicals = match instance.enumerate_physical_devices() {
        Ok(list) => list,
        Err(_) => return Vec::new(),
    };
    physicals
        .into_iter()
        .map(|physical| unsafe { describe_device(instance, physical) })
        .collect()
}

unsafe fn describe_device(instance: &ash::Instance, physical: ash::vk::PhysicalDevice) -> DeviceInfo {
    let properties = unsafe { instance.get_physical_device_properties(physical) };
    let name = properties
        .device_name_as_c_str()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "<unnamed>".to_owned());
    let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
    let mut graphics = None;
    let mut supports_compute = false;
    let mut supports_transfer = false;
    for (index, family) in families.iter().enumerate() {
        let flags = family.queue_flags;
        if graphics.is_none() && flags.contains(ash::vk::QueueFlags::GRAPHICS) {
            graphics = Some(index as u32);
            supports_compute = flags.contains(ash::vk::QueueFlags::COMPUTE);
            supports_transfer = flags.contains(ash::vk::QueueFlags::TRANSFER);
        }
    }
    DeviceInfo {
        name,
        vendor_id: properties.vendor_id,
        device_id: properties.device_id,
        device_type: format!("{:?}", properties.device_type),
        api_version: fmt_version(properties.api_version),
        driver_version: properties.driver_version,
        graphics_queue_family: graphics,
        supports_compute,
        supports_transfer,
    }
}

/// 一行式诊断日志（启动时打印，计划 §12）。
pub fn log_probe(probe: &Probe) {
    eprintln!("[vulkan] loader: {}", probe.loader_path);
    eprintln!(
        "[vulkan] instance api: {} extensions: [{}]",
        probe.instance_api_version,
        probe.enabled_instance_extensions.join(", ")
    );
    if probe.devices.is_empty() {
        eprintln!("[vulkan] no physical device");
    }
    for device in &probe.devices {
        eprintln!(
            "[vulkan] device: {} vendor=0x{:04x} device=0x{:04x} type={} api={} driver={} queue_family={:?} compute={} transfer={}",
            device.name,
            device.vendor_id,
            device.device_id,
            device.device_type,
            device.api_version,
            device.driver_version,
            device.graphics_queue_family,
            device.supports_compute,
            device.supports_transfer
        );
    }
}

/// 启动时调用一次：探测并打印诊断日志，把结论缓存为 UI 状态文案。
/// 永远不失败——没有 Vulkan 时返回 "Vulkan unavailable"（计划 §10 状态集）。
pub fn startup_probe() -> &'static str {
    use std::sync::OnceLock;
    static STATUS: OnceLock<&'static str> = OnceLock::new();
    *STATUS.get_or_init(|| match probe() {
        Ok(probe) => {
            log_probe(&probe);
            if probe.devices.is_empty() {
                "Vulkan unavailable"
            } else {
                "GPU Vulkan"
            }
        }
        Err(error) => {
            eprintln!("[vulkan] unavailable at {}: {}", error.stage, error.reason);
            "Vulkan unavailable"
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_reports_at_least_one_device_or_a_clean_error() {
        // 无 Vulkan 环境（CI 容器等）也必须「能启动」：只允许干净的错误，不许 panic。
        match probe() {
            Ok(probe) => {
                assert!(!probe.loader_path.is_empty());
                assert!(!probe.instance_api_version.is_empty());
                // 有设备时检查关键字段有值
                for device in &probe.devices {
                    assert!(!device.name.is_empty());
                }
            }
            Err(error) => {
                assert!(!error.stage.is_empty());
                assert!(!error.reason.is_empty());
            }
        }
    }

    #[test]
    fn fmt_version_formats_major_minor_patch() {
        let v = ash::vk::make_api_version(0, 1, 3, 280);
        assert_eq!(fmt_version(v), "1.3.280");
    }
}

