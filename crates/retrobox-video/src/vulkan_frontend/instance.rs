//! Vulkan loader 探测、instance 构建与物理设备枚举（阶段 1）。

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
    pub supports_push_descriptor: bool,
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

pub(super) fn vk_result(code: ash::vk::Result) -> String {
    format!("{code:?}")
}

/// 计划 §12：`RETROBOX_VULKAN_VALIDATION=1` 时启用 Khronos validation layer。
/// 返回要启用的 layer 名字（CString 由调用方持有到 create_instance 之后）。
fn validation_layer() -> Option<&'static str> {
    let on = std::env::var("RETROBOX_VULKAN_VALIDATION")
        .map(|v| matches!(v.as_str(), "1" | "true" | "on" | "yes"))
        .unwrap_or(false);
    if on {
        Some("VK_LAYER_KHRONOS_validation")
    } else {
        None
    }
}

/// 构造要启用的 instance layer 名字（CString 数组，指针需存活到 create_instance）。
fn validation_layer_ptrs() -> (Vec<std::ffi::CString>, Vec<*const std::ffi::c_char>) {
    let cnames: Vec<std::ffi::CString> = validation_layer()
        .into_iter()
        .map(|n| std::ffi::CString::new(n).unwrap())
        .collect();
    let ptrs: Vec<*const std::ffi::c_char> = cnames.iter().map(|n| n.as_ptr()).collect();
    (cnames, ptrs)
}

/// 统一构建配置好平台扩展与 validation layer 的 VkInstance，并返回启用的扩展名。
pub(super) fn create_configured_instance(
    entry: &ash::Entry,
    api_version: u32,
) -> Result<(ash::Instance, Vec<String>), FrontendError> {
    let app_info = ash::vk::ApplicationInfo {
        p_application_name: c"RetroBox".as_ptr(),
        application_version: ash::vk::make_api_version(0, 0, 1, 0),
        p_engine_name: c"RetroBox".as_ptr(),
        engine_version: ash::vk::make_api_version(0, 0, 1, 0),
        api_version,
        ..Default::default()
    };

    // 只启用本平台实际提供的扩展（后续设备能力不足时降级）。
    let available = unsafe { entry.enumerate_instance_extension_properties(None) }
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
    for wanted in vulkan_platform::INSTANCE_EXTENSIONS {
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

    let flags = vulkan_platform::INSTANCE_FLAGS;

    let (_layer_names, layer_ptrs) = validation_layer_ptrs();
    let create_info = ash::vk::InstanceCreateInfo {
        p_application_info: &app_info,
        enabled_extension_count: extension_ptrs.len() as u32,
        pp_enabled_extension_names: extension_ptrs.as_ptr(),
        enabled_layer_count: layer_ptrs.len() as u32,
        pp_enabled_layer_names: layer_ptrs.as_ptr(),
        flags,
        ..Default::default()
    };
    let instance = unsafe { entry.create_instance(&create_info, None) }.map_err(|e| {
        FrontendError {
            stage: "instance",
            reason: format!("vkCreateInstance 失败: {}", vk_result(e)),
        }
    })?;
    Ok((instance, enabled))
}

/// Vulkan 启动探测结果：可用于诊断日志，也可供设备选择复用。
#[derive(Debug, Clone)]
pub struct Probe {
    pub loader_path: String,
    pub instance_api_version: String,
    pub devices: Vec<DeviceInfo>,
    pub enabled_instance_extensions: Vec<String>,
}

impl Probe {
    /// 是否存在至少一台硬件 GPU（排除 lavapipe / llvmpipe / SwiftShader 等纯软件光栅化器）。
    pub fn has_hardware_device(&self) -> bool {
        self.devices.iter().any(|d| {
            d.graphics_queue_family.is_some()
                && !super::device::is_software_device_summary(&d.device_type, &d.name)
        })
    }

    /// 是否存在支持 Compute 着色器的硬件 GPU（ParaLLEl-RDP / ParaLLEl-GS 等必需）。
    pub fn has_compute_hardware_device(&self) -> bool {
        self.devices.iter().any(|d| {
            d.graphics_queue_family.is_some()
                && d.supports_compute
                && !super::device::is_software_device_summary(&d.device_type, &d.name)
        })
    }

    /// 是否存在支持 `VK_KHR_push_descriptor` 的硬件 GPU（PCSX2 Vulkan 后端必需）。
    pub fn has_push_descriptor_hardware_device(&self) -> bool {
        self.devices.iter().any(|d| {
            d.graphics_queue_family.is_some()
                && d.supports_push_descriptor
                && !super::device::is_software_device_summary(&d.device_type, &d.name)
        })
    }
}

/// 阶段 1 的探测：加载 loader、创建 instance、枚举物理设备。
/// 失败返回带阶段的错误；调用方据此决定「Vulkan unavailable」并回退软件渲染。
pub fn probe() -> Result<Probe, FrontendError> {
    let loaded = vulkan_platform::load_vulkan_loader().map_err(FrontendError::from)?;
    let (instance, enabled) =
        create_configured_instance(&loaded.entry, ash::vk::make_api_version(0, 1, 1, 0))?;

    let instance_version = unsafe { loaded.entry.try_enumerate_instance_version() }
        .ok()
        .flatten()
        .unwrap_or(ash::vk::make_api_version(0, 1, 0, 0));

    let devices = unsafe { enumerate_devices(&loaded.entry, &instance) };

    unsafe { destroy_instance_if_available(&loaded.entry, &instance) };

    Ok(Probe {
        loader_path: loaded.path,
        instance_api_version: fmt_version(instance_version),
        devices,
        enabled_instance_extensions: enabled,
    })
}

pub(super) fn fmt_version(version: u32) -> String {
    format!(
        "{}.{}.{}",
        ash::vk::api_version_major(version),
        ash::vk::api_version_minor(version),
        ash::vk::api_version_patch(version)
    )
}

unsafe fn enumerate_devices(entry: &ash::Entry, instance: &ash::Instance) -> Vec<DeviceInfo> {
    if !instance_function_available(entry, instance, c"vkEnumeratePhysicalDevices") {
        return Vec::new();
    }
    let physicals = match instance.enumerate_physical_devices() {
        Ok(list) => list,
        Err(_) => return Vec::new(),
    };
    physicals
        .into_iter()
        .map(|physical| unsafe { describe_device(entry, instance, physical) })
        .collect()
}

/// ash 用 panic stub 表示缺失的实例函数。先通过 loader 查询真实地址，
/// 避免在无 Vulkan 或不完整 loader 环境中调用该 stub 造成进程 abort。
pub(super) unsafe fn instance_function_available(
    entry: &ash::Entry,
    instance: &ash::Instance,
    name: &std::ffi::CStr,
) -> bool {
    (entry.static_fn().get_instance_proc_addr)(instance.handle(), name.as_ptr()).is_some()
}

pub(super) unsafe fn destroy_instance_if_available(entry: &ash::Entry, instance: &ash::Instance) {
    if instance_function_available(entry, instance, c"vkDestroyInstance") {
        instance.destroy_instance(None);
    }
}

unsafe fn describe_device(
    entry: &ash::Entry,
    instance: &ash::Instance,
    physical: ash::vk::PhysicalDevice,
) -> DeviceInfo {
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
    let supports_push_descriptor = if unsafe {
        instance_function_available(entry, instance, c"vkEnumerateDeviceExtensionProperties")
    } {
        unsafe { instance.enumerate_device_extension_properties(physical) }
            .map(|exts| {
                exts.iter().any(|ext| {
                    ext.extension_name_as_c_str()
                        .is_ok_and(|s| s == c"VK_KHR_push_descriptor")
                })
            })
            .unwrap_or(false)
    } else {
        false
    };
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
        supports_push_descriptor,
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

/// 启动探测能否枚举到 Vulkan 设备，和前端是否已安装是两个状态。
pub fn vulkan_usable() -> bool {
    static USABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *USABLE.get_or_init(|| match probe() {
        Ok(probe) => !probe.devices.is_empty(),
        Err(_) => false,
    })
}

/// 启动探测能否枚举到非软件 Vulkan 硬件 GPU（Windows/Linux 自动启用 PSP 等硬件 Vulkan 的依据）。
pub fn vulkan_hardware_usable() -> bool {
    static HW_USABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HW_USABLE.get_or_init(|| match probe() {
        Ok(probe) => probe.has_hardware_device(),
        Err(_) => false,
    })
}

/// 启动探测能否枚举到支持 Compute 的非软件 Vulkan 硬件 GPU（N64 ParaLLEl-RDP / PS2 ParaLLEl-GS 等依据）。
pub fn vulkan_compute_usable() -> bool {
    static COMPUTE_USABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *COMPUTE_USABLE.get_or_init(|| match probe() {
        Ok(probe) => probe.has_compute_hardware_device(),
        Err(_) => false,
    })
}

/// 启动探测能否枚举到支持 `VK_KHR_push_descriptor` 的非软件 Vulkan 硬件 GPU（PCSX2 Vulkan 必需）。
pub fn vulkan_push_descriptor_usable() -> bool {
    static PUSH_DESC_USABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PUSH_DESC_USABLE.get_or_init(|| match probe() {
        Ok(probe) => probe.has_push_descriptor_hardware_device(),
        Err(_) => false,
    })
}
