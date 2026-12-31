//! Vulkan logical device 与队列选择。

use super::instance::{
    create_configured_instance, destroy_instance_if_available, instance_function_available,
    vk_result, FrontendError,
};
use crate::vulkan_platform;

/// 设备创建结果：logical device、queue 与队列族索引。
pub struct VulkanDevice {
    pub instance: ash::Instance,
    pub entry: ash::Entry,
    pub physical_device: ash::vk::PhysicalDevice,
    pub device: ash::Device,
    /// 交给核心（PPSSPP 等 hw render 核心）的渲染队列。
    pub queue: ash::vk::Queue,
    /// 同族独立队列或核心协商提供的共享队列。两条路径均会访问渲染队列。
    pub readback_queue: ash::vk::Queue,
    pub queue_family_index: u32,
    pub device_name: String,
    pub ahb_supported: bool,
    pub foreign_queue_supported: bool,
}

pub(super) fn detect_ahb_support(instance: &ash::Instance, device: ash::vk::Device) -> bool {
    #[cfg(target_os = "android")]
    unsafe {
        let p1 = instance
            .get_device_proc_addr(device, c"vkGetAndroidHardwareBufferPropertiesANDROID".as_ptr());
        let p2 = instance
            .get_device_proc_addr(device, c"vkGetMemoryAndroidHardwareBufferANDROID".as_ptr());
        p1.is_some() && p2.is_some()
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (instance, device);
        false
    }
}

/// 判断设备类型或名称是否属于软件光栅化器（如 lavapipe / llvmpipe / SwiftShader / WARP）。
pub fn is_software_adapter(device_type: ash::vk::PhysicalDeviceType, name: &str) -> bool {
    if device_type == ash::vk::PhysicalDeviceType::CPU {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.contains("llvmpipe")
        || lower.contains("lavapipe")
        || lower.contains("swiftshader")
        || lower.contains("softpipe")
        || lower.contains("microsoft basic render")
}

/// 同上，基于探测字符串形式（`format!("{:?}", properties.device_type)`）的判定。
pub fn is_software_device_summary(device_type_debug: &str, name: &str) -> bool {
    if device_type_debug.eq_ignore_ascii_case("CPU") {
        return true;
    }
    is_software_adapter(ash::vk::PhysicalDeviceType::OTHER, name)
}

/// 为可用 PHYSICAL_DEVICE 计算优先级分值：
/// 独显 (400) > 核显 (300) > 虚拟 GPU (200) > 其它硬件 (100) > 软件光栅化/CPU (10)。
pub(super) fn score_physical_device(
    device_type: ash::vk::PhysicalDeviceType,
    name: &str,
) -> i32 {
    if is_software_adapter(device_type, name) {
        return 10;
    }
    match device_type {
        ash::vk::PhysicalDeviceType::DISCRETE_GPU => 400,
        ash::vk::PhysicalDeviceType::INTEGRATED_GPU => 300,
        ash::vk::PhysicalDeviceType::VIRTUAL_GPU => 200,
        _ => 100,
    }
}

/// 按多 GPU 优先级选取带 `GRAPHICS` 队列族的最佳物理设备及队列信息。
pub(super) fn select_preferred_physical_device(
    instance: &ash::Instance,
    physicals: &[ash::vk::PhysicalDevice],
) -> Option<(ash::vk::PhysicalDevice, u32, u32)> {
    let mut best: Option<(i32, usize, ash::vk::PhysicalDevice, u32, u32)> = None;
    for (ord, &physical) in physicals.iter().enumerate() {
        let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
        let Some((index, fam)) = families
            .iter()
            .enumerate()
            .find(|(_, fam)| fam.queue_flags.contains(ash::vk::QueueFlags::GRAPHICS))
        else {
            continue;
        };
        let props = unsafe { instance.get_physical_device_properties(physical) };
        let name = props
            .device_name_as_c_str()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let score = score_physical_device(props.device_type, &name);
        let replace = match best {
            None => true,
            Some((best_score, best_ord, _, _, _)) => {
                score > best_score || (score == best_score && ord < best_ord)
            }
        };
        if replace {
            best = Some((score, ord, physical, index as u32, fam.queue_count));
        }
    }
    best.map(|(_, _, dev, q_idx, q_cnt)| (dev, q_idx, q_cnt))
}

/// 选择并创建 logical device（阶段 2 的验收路径）。
///
/// - 按 `Discrete > Integrated > Virtual > Other > CPU` 优先级选取带 GRAPHICS 队列族的物理设备
/// - 启用平台所需设备扩展（如 macOS MoltenVK 的 `VK_KHR_portability_subset`）
/// - 请求 GRAPHICS 与可选独立回读队列
pub fn create_device() -> Result<VulkanDevice, FrontendError> {
    let loaded = vulkan_platform::load_vulkan_loader().map_err(FrontendError::from)?;
    let entry = loaded.entry;
    let (instance, _) =
        create_configured_instance(&entry, ash::vk::make_api_version(0, 1, 1, 0))?;

    if !unsafe { instance_function_available(&entry, &instance, c"vkEnumeratePhysicalDevices") } {
        unsafe { destroy_instance_if_available(&entry, &instance) };
        return Err(FrontendError {
            stage: "physical_devices",
            reason: "Vulkan loader 未提供 vkEnumeratePhysicalDevices".to_owned(),
        });
    }
    let physicals = unsafe { instance.enumerate_physical_devices() }.map_err(|e| FrontendError {
        stage: "physical_devices",
        reason: format!("vkEnumeratePhysicalDevices 失败: {}", vk_result(e)),
    })?;
    let chosen = select_preferred_physical_device(&instance, &physicals);
    let Some((physical_device, queue_family_index, family_queue_count)) = chosen else {
        unsafe { destroy_instance_if_available(&entry, &instance) };
        return Err(FrontendError {
            stage: "physical_device",
            reason: "没有带 GRAPHICS 队列族的物理设备".to_owned(),
        });
    };

    let props = unsafe { instance.get_physical_device_properties(physical_device) };
    let device_name = props
        .device_name_as_c_str()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "<unnamed>".to_owned());

    // 设备扩展：先枚举可用扩展再按需启用（MoltenVK 的 portability subset）。
    let device_exts =
        unsafe { instance.enumerate_device_extension_properties(physical_device) }
            .unwrap_or_default();
    let device_ext_names: Vec<String> = device_exts
        .iter()
        .map(|p| {
            p.extension_name_as_c_str()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();
    let mut device_enabled: Vec<String> = Vec::new();
    for wanted in vulkan_platform::DEVICE_EXTENSIONS {
        if device_ext_names.iter().any(|n| n == wanted) {
            device_enabled.push((*wanted).to_owned());
        }
    }
    #[cfg(target_os = "android")]
    for opt in [
        "VK_ANDROID_external_memory_android_hardware_buffer",
        "VK_EXT_queue_family_foreign",
        "VK_KHR_sampler_ycbcr_conversion",
    ] {
        if device_ext_names.iter().any(|n| n == opt)
            && !device_enabled.iter().any(|n| n == opt)
        {
            device_enabled.push(opt.to_owned());
        }
    }
    let foreign_queue_supported = device_enabled
        .iter()
        .any(|n| n == "VK_EXT_queue_family_foreign");
    let device_enabled_c: Vec<std::ffi::CString> = device_enabled
        .iter()
        .map(|n| std::ffi::CString::new(n.as_str()).unwrap())
        .collect();
    let device_enabled_ptrs: Vec<*const std::ffi::c_char> =
        device_enabled_c.iter().map(|n| n.as_ptr()).collect();

    let readback_queue_index: u32 = if family_queue_count >= 2 { 1 } else { 0 };
    let priorities = [1.0f32, 1.0f32];
    let queue_info = ash::vk::DeviceQueueCreateInfo {
        queue_family_index,
        queue_count: readback_queue_index + 1,
        p_queue_priorities: priorities.as_ptr(),
        ..Default::default()
    };
    let device_create = ash::vk::DeviceCreateInfo {
        queue_create_info_count: 1,
        p_queue_create_infos: &queue_info,
        enabled_extension_count: device_enabled_ptrs.len() as u32,
        pp_enabled_extension_names: device_enabled_ptrs.as_ptr(),
        ..Default::default()
    };
    let device = match unsafe { instance.create_device(physical_device, &device_create, None) } {
        Ok(device) => device,
        Err(e) => {
            unsafe { destroy_instance_if_available(&entry, &instance) };
            return Err(FrontendError {
                stage: "device",
                reason: format!("vkCreateDevice 失败: {}", vk_result(e)),
            });
        }
    };
    let ahb_supported = detect_ahb_support(&instance, device.handle());
    let queue = unsafe { device.get_device_queue(queue_family_index, 0) };
    let readback_queue =
        unsafe { device.get_device_queue(queue_family_index, readback_queue_index) };

    Ok(VulkanDevice {
        instance,
        entry,
        physical_device,
        device,
        queue,
        readback_queue,
        queue_family_index,
        device_name,
        ahb_supported,
        foreign_queue_supported,
    })
}
