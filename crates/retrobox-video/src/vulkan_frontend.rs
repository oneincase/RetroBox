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

    #[cfg(target_os = "macos")]
    let flags = vulkan_platform::macos::INSTANCE_FLAGS;
    #[cfg(not(target_os = "macos"))]
    let flags = ash::vk::InstanceCreateFlags::empty();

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
    let instance = unsafe { loaded.entry.create_instance(&create_info, None) }
        .map_err(|e| FrontendError {
            stage: "instance",
            reason: format!("vkCreateInstance 失败: {}", vk_result(e)),
        })?;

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

fn fmt_version(version: u32) -> String {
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
        .map(|physical| unsafe { describe_device(instance, physical) })
        .collect()
}

/// ash 用 panic stub 表示缺失的实例函数。先通过 loader 查询真实地址，
/// 避免在无 Vulkan 或不完整 loader 环境中调用该 stub 造成进程 abort。
unsafe fn instance_function_available(entry: &ash::Entry, instance: &ash::Instance, name: &std::ffi::CStr) -> bool {
    (entry.static_fn().get_instance_proc_addr)(instance.handle(), name.as_ptr()).is_some()
}

unsafe fn destroy_instance_if_available(entry: &ash::Entry, instance: &ash::Instance) {
    if instance_function_available(entry, instance, c"vkDestroyInstance") {
        instance.destroy_instance(None);
    }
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

/// 启动探测能否枚举到 Vulkan 设备，和前端是否已安装是两个状态。
pub fn vulkan_usable() -> bool {
    static USABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *USABLE.get_or_init(|| match probe() {
        Ok(probe) => !probe.devices.is_empty(),
        Err(_) => false,
    })
}

// ---------------------------------------------------------------------------
// 阶段 2：logical device + libretro Vulkan interface
// ---------------------------------------------------------------------------

use crate::vulkan_context::{
    RetroHwRenderInterfaceVulkan, RETRO_HW_RENDER_INTERFACE_VULKAN,
    RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION,
};
use std::sync::{Condvar, Mutex};
use std::sync::atomic::{AtomicU32, Ordering};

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
}

/// 选择并创建 logical device（阶段 2 的验收路径）。
///
/// - 选中首个有 GRAPHICS 队列族的物理设备（macOS 上通常是 Apple GPU）
/// - 启用 `VK_KHR_portability_subset`（MoltenVK 必需）
/// - 请求一个 GRAPHICS queue
pub fn create_device() -> Result<VulkanDevice, FrontendError> {
    let loaded = vulkan_platform::load_vulkan_loader().map_err(FrontendError::from)?;
    let entry = loaded.entry;

    let app_info = ash::vk::ApplicationInfo {
        p_application_name: c"RetroBox".as_ptr(),
        application_version: ash::vk::make_api_version(0, 0, 1, 0),
        p_engine_name: c"RetroBox".as_ptr(),
        engine_version: ash::vk::make_api_version(0, 0, 1, 0),
        api_version: ash::vk::make_api_version(0, 1, 1, 0),
        ..Default::default()
    };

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
    #[cfg(target_os = "macos")]
    for wanted in vulkan_platform::macos::INSTANCE_EXTENSIONS {
        if available_names.iter().any(|name| name == wanted) {
            enabled.push((*wanted).to_owned());
        }
    }
    let enabled_cstrings: Vec<std::ffi::CString> = enabled
        .iter()
        .map(|name| std::ffi::CString::new(name.as_str()).unwrap())
        .collect();
    let enabled_ptrs: Vec<*const std::ffi::c_char> = enabled_cstrings
        .iter()
        .map(|name| name.as_ptr())
        .collect();
    #[cfg(target_os = "macos")]
    let flags = vulkan_platform::macos::INSTANCE_FLAGS;
    #[cfg(not(target_os = "macos"))]
    let flags = ash::vk::InstanceCreateFlags::empty();
    let (_layer_names, layer_ptrs) = validation_layer_ptrs();
    let create_info = ash::vk::InstanceCreateInfo {
        p_application_info: &app_info,
        enabled_extension_count: enabled_ptrs.len() as u32,
        pp_enabled_extension_names: enabled_ptrs.as_ptr(),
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

    if !unsafe { instance_function_available(&entry, &instance, c"vkEnumeratePhysicalDevices") } {
        unsafe { destroy_instance_if_available(&entry, &instance) };
        return Err(FrontendError {
            stage: "physical_devices",
            reason: "Vulkan loader 未提供 vkEnumeratePhysicalDevices".to_owned(),
        });
    }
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
    let mut chosen = None;
    for physical in physicals {
        let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
        if let Some((index, fam)) = families
            .iter()
            .enumerate()
            .find(|(_, fam)| fam.queue_flags.contains(ash::vk::QueueFlags::GRAPHICS))
        {
            chosen = Some((physical, index as u32, fam.queue_count));
            break;
        }
    }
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
    let device_exts = unsafe {
        instance.enumerate_device_extension_properties(physical_device)
    }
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
    #[cfg(target_os = "macos")]
    for wanted in vulkan_platform::macos::DEVICE_EXTENSIONS {
        if device_ext_names.iter().any(|n| n == wanted) {
            device_enabled.push((*wanted).to_owned());
        }
    }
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
    let queue = unsafe { device.get_device_queue(queue_family_index, 0) };
    let readback_queue = unsafe { device.get_device_queue(queue_family_index, readback_queue_index) };

    Ok(VulkanDevice {
        instance,
        entry,
        physical_device,
        device,
        queue,
        readback_queue,
        queue_family_index,
        device_name,
    })
}

/// libretro 的 lock/unlock 分属两个 C 回调，不能把 MutexGuard 放到全局
/// 或跨线程传递。用同一把锁保护票号，先到者先提交，等待期间释放互斥量。
#[derive(Default)]
struct QueueGate {
    state: Mutex<QueueState>,
    ready: Condvar,
}

#[derive(Default)]
struct QueueState {
    next: u64,
    serving: u64,
    stats: QueueStats,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct QueueStats {
    pub core_locks: u64,
    pub readback_locks: u64,
    pub core_waits: u64,
    pub readback_waits: u64,
}

impl QueueGate {
    fn acquire(&self, core: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let ticket = state.next;
        state.next = state.next.wrapping_add(1);
        if ticket != state.serving {
            if core {
                state.stats.core_waits += 1;
            } else {
                state.stats.readback_waits += 1;
            }
            state = self.ready.wait_while(state, |s| s.serving != ticket)
                .unwrap_or_else(|e| e.into_inner());
        }
        if core {
            state.stats.core_locks += 1;
        } else {
            state.stats.readback_locks += 1;
        }
    }

    fn release(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.serving == state.next {
            return;
        }
        state.serving = state.serving.wrapping_add(1);
        if state.serving != state.next {
            // 唤醒单个等待者可能跳过持下一票的线程。
            self.ready.notify_all();
        }
    }

    fn readback(&self) -> QueueGuard<'_> {
        self.acquire(false);
        QueueGuard(self)
    }
}

struct QueueGuard<'a>(&'a QueueGate);

impl Drop for QueueGuard<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

// 核心可在任意线程提交。回调只访问独立分配的共享状态，绝不借用
// VulkanFrontend 或获取 FRONTEND，否则回读等队列、核心等前端会死锁。
struct Callbacks {
    queue: QueueGate,
    sync_index: AtomicU32,
    sync_mask: u32,
    image: Mutex<Option<PendingImage>>,
}

struct PendingImage {
    image: ash::vk::Image,
    format: ash::vk::Format,
    layout: ash::vk::ImageLayout,
}

impl Callbacks {
    fn new(sync_mask: u32) -> Self {
        Self {
            queue: QueueGate::default(),
            sync_index: AtomicU32::new(0),
            sync_mask,
            image: Mutex::new(None),
        }
    }
}

/// interface 和回调状态分别保持地址稳定，核心停止使用接口后才能卸载。
pub struct VulkanFrontend {
    pub dev: VulkanDevice,
    pub interface: RetroHwRenderInterfaceVulkan,
    callbacks: Box<Callbacks>,
    // 前端创建的协商 surface 由前端持有，生命周期跨越核心的 device 使用期。
    negotiation_surface: ash::vk::SurfaceKHR,
    /// 回读槽位（command buffer / fence / staging）。
    pub reader: std::cell::RefCell<crate::vulkan_frame::FrameReader>,
    /// 是否已经创建回读槽位的设备资源。
    reader_ready: std::cell::Cell<bool>,
}

// 前端生命周期和回读入口。队列回调只使用接口自带的 handle。
pub struct FrontendSlot(pub Option<Box<VulkanFrontend>>);
unsafe impl Send for FrontendSlot {}
static FRONTEND: Mutex<FrontendSlot> = Mutex::new(FrontendSlot(None));

pub fn install(frontend: Box<VulkanFrontend>) {
    FRONTEND.lock().unwrap().0 = Some(frontend);
}

pub fn take_frontend() -> Option<Box<VulkanFrontend>> {
    FRONTEND.lock().unwrap().0.take()
}

/// 返回当前已安装的 libretro Vulkan interface 的稳定指针（指向 Box 内）。
pub fn interface_pointer() -> Option<*const std::ffi::c_void> {
    let guard = FRONTEND.lock().ok()?;
    let frontend = guard.0.as_ref()?;
    Some((&frontend.interface as *const RetroHwRenderInterfaceVulkan).cast::<std::ffi::c_void>())
}

/// 已安装前端的设备名（启动诊断日志用）。
pub fn installed_device_name() -> Option<String> {
    FRONTEND
        .lock()
        .ok()
        .and_then(|g| g.0.as_ref().map(|f| f.dev.device_name.clone()))
}

/// 当前是否有可用的 Vulkan 前端（已成功创建并安装）。
pub fn vulkan_available() -> bool {
    FRONTEND.lock().map(|g| g.0.is_some()).unwrap_or(false)
}

/// 已安装前端的队列统计。压测时区分真实核心回调与前端回读。
pub fn queue_stats() -> Option<QueueStats> {
    let guard = FRONTEND.lock().ok()?;
    let frontend = guard.0.as_ref()?;
    let stats = frontend.callbacks.queue.state.lock().ok()?.stats;
    Some(stats)
}

/// 推进到下一帧的 sync index（在 `retro_run` 前调用）。返回该帧的 index。
pub fn advance_sync_index() -> u32 {
    let guard = FRONTEND.lock().unwrap();
    let Some(frontend) = guard.0.as_ref() else {
        return 0;
    };
    unsafe { frontend.ensure_reader_ready() };
    let count = frontend.reader.borrow().slots.len().max(1) as u32;
    let index = &frontend.callbacks.sync_index;
    let next = (index.load(Ordering::Relaxed) + 1) % count;
    index.store(next, Ordering::Release);
    next
}

/// 对当前帧 `set_image` 交来的 image 做回读（`retro_run` 之后调用）。
pub fn readback_current(width: u32, height: u32) -> Option<crate::vulkan_frame::ReadbackFrame> {
    let guard = FRONTEND.lock().unwrap();
    let frontend = guard.0.as_ref()?;
    unsafe { frontend.readback(width, height) }
}


/// 为协商 create_device 造一个不依附 NSView 的 MoltenVK Metal surface（macOS）。
///
/// **仅 GC（Dolphin libretro 的 Vulkan 后端）需要**：它的 libretro swapchain 虽用
/// 拦截的 vkCreateSwapchainKHR，但初始化时仍查询 surface 能力，且传入 VK_NULL_HANDLE
/// 会让 Video_InitializeBackend 跳过 swapchain 创建 → VKGfx 进入 headless 分支
/// 永不出帧。CAMetalLayer 用 objc runtime 直接 [CAMetalLayer layer] 创建（不挂到
/// 任何 view / NSWindow，不影响 Slint 窗口）。
#[cfg(target_os = "macos")]
fn create_metal_surface_for(
    entry: &ash::Entry,
    instance: &ash::Instance,
) -> Option<ash::vk::SurfaceKHR> {
    use std::ffi::{c_char, c_void, CString};
    extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
        fn dlopen(filename: *const c_char, flag: i32) -> *mut c_void;
    }
    unsafe {
        // 确保 QuartzCore 已加载（CAMetalLayer 定义在那里）。
        let framework =
            CString::new("/System/Library/Frameworks/QuartzCore.framework/QuartzCore").ok()?;
        dlopen(framework.as_ptr(), 1 /* RTLD_LAZY */);
        let cls = objc_getClass(c"CAMetalLayer".as_ptr());
        if cls.is_null() {
            eprintln!("[vulkan] CAMetalLayer class not found");
            return None;
        }
        let sel = sel_registerName(c"layer".as_ptr());
        let send: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const ());
        let layer = send(cls, sel);
        if layer.is_null() {
            eprintln!("[vulkan] CAMetalLayer layer == null");
            return None;
        }
        #[repr(C)]
        struct CGSize {
            width: f64,
            height: f64,
        }
        let set_size_sel = sel_registerName(c"setDrawableSize:".as_ptr());
        let send_size: extern "C" fn(*mut c_void, *mut c_void, CGSize) =
            std::mem::transmute(objc_msgSend as *const ());
        send_size(layer, set_size_sel, CGSize { width: 640.0, height: 480.0 });

        let ext = ash::ext::metal_surface::Instance::new(entry, instance);
        let info = ash::vk::MetalSurfaceCreateInfoEXT {
            p_layer: layer as *const ash::vk::CAMetalLayer,
            ..Default::default()
        };
        match ext.create_metal_surface(&info, None) {
            Ok(surface) => {
                eprintln!("[vulkan] headless CAMetalLayer Metal surface created for negotiation");
                Some(surface)
            }
            Err(e) => {
                eprintln!("[vulkan] vkCreateMetalSurfaceEXT failed: {e:?}");
                None
            }
        }
    }
}

unsafe fn destroy_negotiation_surface(
    entry: &ash::Entry,
    instance: &ash::Instance,
    surface: ash::vk::SurfaceKHR,
) {
    if surface != ash::vk::SurfaceKHR::null() {
        ash::khr::surface::Instance::new(entry, instance).destroy_surface(surface, None);
    }
}

/// 通过核心的 context negotiation 接口创建 frontend（PPSSPP 走这条路）。
///
/// libretro Vulkan 协商流程（libretro_vulkan.h）：
/// 1. 前端创建 VkInstance（用 `get_application_info` 给的 apiVersion，若存在）
/// 2. 前端调核心的 `create_device(context, instance, gpu, surface, get_instance_proc_addr, ...)`
///    —— 由核心创建 VkDevice 并填回 gpu/device/queue/queue_family_index
/// 3. 前端用返回的 context 构造 `retro_hw_render_interface_vulkan`
pub fn new_with_negotiation(
    sync_mask: u32,
    negotiation: Option<crate::vulkan_context::RetroHwRenderContextNegotiationInterfaceVulkan>,
    want_surface: bool,
) -> Result<(), FrontendError> {
    let Some(negotiation) = negotiation else {
        // 无协商接口：回退到前端自建设备的普通路径。
        install(VulkanFrontend::new(sync_mask)?);
        return Ok(());
    };
    // v2 协商：核心提供 create_instance/create_device2（ruffle 等只实现 v2）。
    if negotiation.interface_version >= 2
        && negotiation.create_instance.is_some()
        && negotiation.create_device2.is_some()
    {
        return new_with_negotiation_v2(sync_mask, negotiation, want_surface);
    }
    let Some(create_device_cb) = negotiation.create_device else {
        install(VulkanFrontend::new(sync_mask)?);
        return Ok(());
    };

    let loaded = vulkan_platform::load_vulkan_loader().map_err(FrontendError::from)?;
    let entry = loaded.entry;

    // 应用信息：优先使用核心给的 VkApplicationInfo。
    let core_app = negotiation
        .get_application_info
        .map(|get| unsafe { get() })
        .filter(|p| !p.is_null());
    let mut app_info = ash::vk::ApplicationInfo {
        p_application_name: c"RetroBox".as_ptr(),
        application_version: ash::vk::make_api_version(0, 0, 1, 0),
        p_engine_name: c"RetroBox".as_ptr(),
        engine_version: ash::vk::make_api_version(0, 0, 1, 0),
        api_version: ash::vk::make_api_version(0, 1, 1, 0),
        ..Default::default()
    };
    if let Some(core_app) = core_app {
        let app = unsafe { &*core_app };
        if app.api_version != 0 {
            // libretro_vulkan.h：前端可以 bump apiVersion。PPSSPP 的 GetApplicationInfo
            // 报 1.0.0，但它会调 1.1 才有的 vkGetPhysicalDeviceProperties2（validation
            // 报 UNASSIGNED-API-Version-Violation）→ 至少 1.1。
            let core_v = app.api_version;
            let min = ash::vk::make_api_version(0, 1, 1, 0);
            app_info.api_version = if ash::vk::api_version_major(core_v) < 1
                || (ash::vk::api_version_major(core_v) == 1 && ash::vk::api_version_minor(core_v) < 1)
            {
                min
            } else {
                core_v
            };
        }
    }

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
    #[cfg(target_os = "macos")]
    for wanted in vulkan_platform::macos::INSTANCE_EXTENSIONS {
        if available_names.iter().any(|name| name == wanted) {
            enabled.push((*wanted).to_owned());
        }
    }
    let enabled_cstrings: Vec<std::ffi::CString> = enabled
        .iter()
        .map(|name| std::ffi::CString::new(name.as_str()).unwrap())
        .collect();
    let enabled_ptrs: Vec<*const std::ffi::c_char> =
        enabled_cstrings.iter().map(|name| name.as_ptr()).collect();
    #[cfg(target_os = "macos")]
    let flags = vulkan_platform::macos::INSTANCE_FLAGS;
    #[cfg(not(target_os = "macos"))]
    let flags = ash::vk::InstanceCreateFlags::empty();
    let (_layer_names, layer_ptrs) = validation_layer_ptrs();
    let create_info = ash::vk::InstanceCreateInfo {
        p_application_info: &app_info,
        enabled_extension_count: enabled_ptrs.len() as u32,
        pp_enabled_extension_names: enabled_ptrs.as_ptr(),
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

    let physicals = match unsafe { instance.enumerate_physical_devices() } {
        Ok(list) => list,
        Err(e) => {
            unsafe { destroy_instance_if_available(&entry, &instance) };
            return Err(FrontendError {
                stage: "physical_devices",
                reason: format!("vkEnumeratePhysicalDevices 失败: {}", vk_result(e)),
            });
        }
    };
    let gpu = physicals.first().copied().unwrap_or(ash::vk::PhysicalDevice::null());
    if gpu == ash::vk::PhysicalDevice::null() {
        unsafe { destroy_instance_if_available(&entry, &instance) };
        return Err(FrontendError {
            stage: "physical_device",
            reason: "没有物理设备".to_owned(),
        });
    }

    // ---- 早接接口 --------------------------------------------------------
    // 核心的 create_device 回调内部就可能 GET_HW_RENDER_INTERFACE 并立即读接口
    // （Citra：Vulkan 渲染器构造 → PresentWindow → Swapchain 构造函数缓存接口并
    // 调 get_sync_index_mask）。所以先把一个「临时前端」（前端自建的 device 占位）
    // 装入全局槽位，让接口指针在 create_device 期间就可用；成功后把协商得到的
    // device/queue 换进**同一个** Box（地址不变，核心缓存的接口指针继续有效），
    // 并销毁临时 device。注意不能给 ash::Device::load 传 null device —— 它会立刻
    // 调 vkGetDeviceProcAddr(null) → MoltenVK 崩（2026-12-23 实测）。
    let early_props = unsafe { instance.get_physical_device_properties(gpu) };
    let early_name = early_props
        .device_name_as_c_str()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "<unnamed>".to_owned());
    install(build_frontend(create_device()?, sync_mask));

    // Dolphin（GC）的 Vulkan 后端要求非空 VkSurfaceKHR：它的 libretro swapchain 通过
    // 拦截 vkCreateSwapchainKHR 实现，但创建前会查询 surface 能力。我们无窗口，用
    // 不依附 NSView 的 CAMetalLayer 造一个 MoltenVK Metal surface 交给协商。
    // PPSSPP 等其它核心不传 surface（want_surface=false），保持原有行为。
    #[cfg(target_os = "macos")]
    let negotiation_surface = if want_surface {
        create_metal_surface_for(&entry, &instance).unwrap_or(ash::vk::SurfaceKHR::null())
    } else {
        ash::vk::SurfaceKHR::null()
    };
    #[cfg(not(target_os = "macos"))]
    let negotiation_surface = {
        let _ = want_surface;
        ash::vk::SurfaceKHR::null()
    };

    let mut section = crate::vulkan_context::RetroVulkanContext::default();
    let ok = unsafe {
        create_device_cb(
            &mut section,
            instance.handle(),
            gpu,
            negotiation_surface,
            Some(entry.static_fn().get_instance_proc_addr),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
        )
    };
    if !ok || section.device == ash::vk::Device::null() {
        // 撤掉早装的半成品（Drop 不会 destroy instance —— ash Instance 无 Drop）。
        let _ = take_frontend();
        unsafe {
            destroy_negotiation_surface(&entry, &instance, negotiation_surface);
            destroy_instance_if_available(&entry, &instance);
        }
        return Err(FrontendError {
            stage: "negotiation_create_device",
            reason: "核心的 create_device 协商回调失败".to_owned(),
        });
    }

    // 设备由协商回调创建：用 ash::Device::load 包住它（不重复创建），换掉占位的
    // 临时前端 device（同一个前端 Box，接口地址不变）。
    {
        let mut guard = FRONTEND.lock().unwrap();
        let Some(frontend) = guard.0.as_mut() else {
            unsafe {
                ash::Device::load(instance.fp_v1_0(), section.device).destroy_device(None);
                destroy_negotiation_surface(&entry, &instance, negotiation_surface);
                destroy_instance_if_available(&entry, &instance);
            }
            return Err(FrontendError {
                stage: "negotiation_create_device",
                reason: "早装的前端对象丢失".to_owned(),
            });
        };
        let negotiated_device = unsafe { ash::Device::load(instance.fp_v1_0(), section.device) };
        frontend.negotiation_surface = negotiation_surface;
        let old_dev = std::mem::replace(
            &mut frontend.dev,
            VulkanDevice {
                instance: instance.clone(),
                entry: entry.clone(),
                physical_device: if section.gpu == ash::vk::PhysicalDevice::null() {
                    gpu
                } else {
                    section.gpu
                },
                device: negotiated_device,
                queue: section.queue,
                readback_queue: section.queue,
                queue_family_index: section.queue_family_index,
                device_name: early_name,
            },
        );
        // 销毁占位用的临时 device/instance（ash 无 Drop，需手动）。
        unsafe {
            old_dev.device.destroy_device(None);
            old_dev.instance.destroy_instance(None);
        }
        frontend.interface.instance = frontend.dev.instance.handle();
        frontend.interface.gpu = frontend.dev.physical_device;
        frontend.interface.device = section.device;
        frontend.interface.queue = section.queue;
        frontend.interface.queue_index = section.queue_family_index;
        frontend.interface.get_device_proc_addr =
            Some(frontend.dev.instance.fp_v1_0().get_device_proc_addr);
        frontend.interface.get_instance_proc_addr =
            Some(frontend.dev.entry.static_fn().get_instance_proc_addr);
    }
    Ok(())
}


// ---- v2 Vulkan context negotiation（create_instance / create_device2）----
//
// 部分核心（ruffle_libretro 等）只实现 v2 回调：v1 的 create_device 恒
// return false（"create_device is not supported due to its inability to
// specify instance extensions"）。v2 下由核心自己创建 VkInstance/VkDevice，
// 前端通过 wrapper 提供创建入口并把自己的必需实例扩展/flag 合并进
// create_info（见 libretro_vulkan.h）。

struct V2NegotiationCtx {
    entry: ash::Entry,
    instance: ash::vk::Instance,
}

/// 核心调 create_instance_wrapper 时，用核心给的 create_info 造 VkInstance；
/// 合并前端在 macOS 必需的实例扩展（portability enumeration 等）与 flag。
unsafe extern "C" fn v2_create_instance_wrapper(
    opaque: *mut std::ffi::c_void,
    create_info: *const ash::vk::InstanceCreateInfo,
) -> ash::vk::Instance {
    use std::ffi::{CStr, CString};
    if create_info.is_null() || opaque.is_null() {
        return ash::vk::Instance::null();
    }
    let ctx = &*(opaque as *const V2NegotiationCtx);
    let ci = &*create_info;
    let mut names: Vec<*const std::ffi::c_char> = Vec::new();
    let mut owned: Vec<CString> = Vec::new();
    if !ci.pp_enabled_extension_names.is_null() {
        for i in 0..ci.enabled_extension_count as usize {
            names.push(*ci.pp_enabled_extension_names.add(i));
        }
    }
    #[cfg(target_os = "macos")]
    {
        let available = ctx
            .entry
            .enumerate_instance_extension_properties(None)
            .unwrap_or_default();
        let available_names: Vec<String> = available
            .iter()
            .map(|p| {
                p.extension_name_as_c_str()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        for wanted in vulkan_platform::macos::INSTANCE_EXTENSIONS {
            let already = names
                .iter()
                .any(|p| CStr::from_ptr(*p).to_str().map(|s| s == *wanted).unwrap_or(false));
            if !already && available_names.iter().any(|n| n == wanted) {
                if let Ok(c) = CString::new(*wanted) {
                    names.push(c.as_ptr());
                    owned.push(c);
                }
            }
        }
    }
    let mut merged = *ci;
    merged.enabled_extension_count = names.len() as u32;
    merged.pp_enabled_extension_names = if names.is_empty() {
        std::ptr::null()
    } else {
        names.as_ptr()
    };
    #[cfg(target_os = "macos")]
    {
        merged.flags |= vulkan_platform::macos::INSTANCE_FLAGS;
    }
    let _ = &owned;
    match ctx.entry.create_instance(&merged, None) {
        Ok(inst) => inst.handle(),
        Err(e) => {
            eprintln!("[vulkan] v2 create_instance_wrapper failed: {e:?}");
            ash::vk::Instance::null()
        }
    }
}

/// 核心调 create_device_wrapper 时，用实例函数指针创建 VkDevice。
unsafe extern "C" fn v2_create_device_wrapper(
    gpu: ash::vk::PhysicalDevice,
    opaque: *mut std::ffi::c_void,
    create_info: *const ash::vk::DeviceCreateInfo,
) -> ash::vk::Device {
    if create_info.is_null() || opaque.is_null() {
        return ash::vk::Device::null();
    }
    let ctx = &*(opaque as *const V2NegotiationCtx);
    let instance = ash::Instance::load(ctx.entry.static_fn(), ctx.instance);
    match instance.create_device(gpu, &*create_info, None) {
        Ok(dev) => dev.handle(),
        Err(e) => {
            eprintln!("[vulkan] v2 create_device2 wrapper failed: {e:?}");
            ash::vk::Device::null()
        }
    }
}

/// v2 negotiation 路径：create_instance → 枚举 gpu → create_device2 → 换 frontend。
fn new_with_negotiation_v2(
    sync_mask: u32,
    negotiation: crate::vulkan_context::RetroHwRenderContextNegotiationInterfaceVulkan,
    want_surface: bool,
) -> Result<(), FrontendError> {
    use std::ffi::c_void;
    let Some(create_instance_cb) = negotiation.create_instance else {
        return Err(FrontendError {
            stage: "negotiation_create_instance",
            reason: "核心未提供 create_instance 回调".to_owned(),
        });
    };
    let Some(create_device2_cb) = negotiation.create_device2 else {
        return Err(FrontendError {
            stage: "negotiation_create_device2",
            reason: "核心未提供 create_device2 回调".to_owned(),
        });
    };

    let loaded = vulkan_platform::load_vulkan_loader().map_err(FrontendError::from)?;
    let entry = loaded.entry;

    let mut ctx = Box::new(V2NegotiationCtx {
        entry: entry.clone(),
        instance: ash::vk::Instance::null(),
    });
    let opaque = (&mut *ctx as *mut V2NegotiationCtx).cast::<c_void>();

    let core_app = negotiation
        .get_application_info
        .map(|get| unsafe { get() })
        .filter(|p| !p.is_null());

    let instance = unsafe {
        (create_instance_cb)(
            Some(entry.static_fn().get_instance_proc_addr),
            core_app.map(|p| p as *const _).unwrap_or(std::ptr::null()),
            v2_create_instance_wrapper,
            opaque,
        )
    };
    if instance == ash::vk::Instance::null() {
        return Err(FrontendError {
            stage: "negotiation_create_instance",
            reason: "核心的 create_instance 协商回调失败".to_owned(),
        });
    }
    ctx.instance = instance;

    let ash_instance = unsafe { ash::Instance::load(entry.static_fn(), instance) };
    let physicals = unsafe { ash_instance.enumerate_physical_devices() }.map_err(|e| FrontendError {
        stage: "v2_physical_devices",
        reason: format!("vkEnumeratePhysicalDevices 失败: {}", vk_result(e)),
    })?;
    let gpu = physicals.first().copied().unwrap_or(ash::vk::PhysicalDevice::null());
    if gpu == ash::vk::PhysicalDevice::null() {
        unsafe { ash_instance.destroy_instance(None) };
        return Err(FrontendError {
            stage: "v2_physical_device",
            reason: "没有物理设备".to_owned(),
        });
    }

    let early_props = unsafe { ash_instance.get_physical_device_properties(gpu) };
    let early_name = early_props
        .device_name_as_c_str()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "<unnamed>".to_owned());
    // 早接接口：核心的 create_device2 可能立即 GET_HW_RENDER_INTERFACE（Citra 同款）。
    install(build_frontend(create_device()?, sync_mask));

    #[cfg(target_os = "macos")]
    let negotiation_surface = if want_surface {
        create_metal_surface_for(&entry, &ash_instance).unwrap_or(ash::vk::SurfaceKHR::null())
    } else {
        ash::vk::SurfaceKHR::null()
    };
    #[cfg(not(target_os = "macos"))]
    let negotiation_surface = {
        let _ = want_surface;
        ash::vk::SurfaceKHR::null()
    };

    let mut section = crate::vulkan_context::RetroVulkanContext::default();
    let ok = unsafe {
        (create_device2_cb)(
            &mut section,
            instance,
            gpu,
            negotiation_surface,
            Some(entry.static_fn().get_instance_proc_addr),
            v2_create_device_wrapper,
            opaque,
        )
    };
    if !ok || section.device == ash::vk::Device::null() {
        let _ = take_frontend();
        unsafe {
            destroy_negotiation_surface(&entry, &ash_instance, negotiation_surface);
            ash_instance.destroy_instance(None);
        }
        return Err(FrontendError {
            stage: "negotiation_create_device2",
            reason: "核心的 create_device2 协商回调失败".to_owned(),
        });
    }

    {
        let mut guard = FRONTEND.lock().unwrap();
        let Some(frontend) = guard.0.as_mut() else {
            unsafe {
                ash::Device::load(ash_instance.fp_v1_0(), section.device).destroy_device(None);
                destroy_negotiation_surface(&entry, &ash_instance, negotiation_surface);
                ash_instance.destroy_instance(None);
            }
            return Err(FrontendError {
                stage: "negotiation_create_device2",
                reason: "早装的前端对象丢失".to_owned(),
            });
        };
        let negotiated_device = unsafe { ash::Device::load(ash_instance.fp_v1_0(), section.device) };
        frontend.negotiation_surface = negotiation_surface;
        let old_dev = std::mem::replace(
            &mut frontend.dev,
            VulkanDevice {
                instance: ash_instance,
                entry: entry.clone(),
                physical_device: if section.gpu == ash::vk::PhysicalDevice::null() {
                    gpu
                } else {
                    section.gpu
                },
                device: negotiated_device,
                queue: section.queue,
                readback_queue: section.queue,
                queue_family_index: section.queue_family_index,
                device_name: early_name,
            },
        );
        unsafe {
            old_dev.device.destroy_device(None);
            old_dev.instance.destroy_instance(None);
        }
        frontend.interface.instance = frontend.dev.instance.handle();
        frontend.interface.gpu = frontend.dev.physical_device;
        frontend.interface.device = section.device;
        frontend.interface.queue = section.queue;
        frontend.interface.queue_index = section.queue_family_index;
        frontend.interface.get_device_proc_addr =
            Some(frontend.dev.instance.fp_v1_0().get_device_proc_addr);
        frontend.interface.get_instance_proc_addr =
            Some(frontend.dev.entry.static_fn().get_instance_proc_addr);
    }
    Ok(())
}

fn build_frontend(dev: VulkanDevice, sync_mask: u32) -> Box<VulkanFrontend> {
    let mut frontend = Box::new(VulkanFrontend {
        dev,
        interface: RetroHwRenderInterfaceVulkan {
            interface_type: RETRO_HW_RENDER_INTERFACE_VULKAN,
            interface_version: RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION,
            handle: std::ptr::null_mut(),
            instance: ash::vk::Instance::null(),
            gpu: ash::vk::PhysicalDevice::null(),
            device: ash::vk::Device::null(),
            get_device_proc_addr: None,
            get_instance_proc_addr: None,
            queue: ash::vk::Queue::null(),
            queue_index: 0,
            set_image: Some(set_image_cb),
            get_sync_index: Some(get_sync_index_cb),
            get_sync_index_mask: Some(get_sync_index_mask_cb),
            set_command_buffers: Some(set_command_buffers_cb),
            wait_sync_index: Some(wait_sync_index_cb),
            lock_queue: Some(lock_queue_cb),
            unlock_queue: Some(unlock_queue_cb),
            set_signal_semaphore: Some(set_signal_semaphore_cb),
        },
        callbacks: Box::new(Callbacks::new(sync_mask)),
        negotiation_surface: ash::vk::SurfaceKHR::null(),
        reader: std::cell::RefCell::new(crate::vulkan_frame::FrameReader::new(0)),
        reader_ready: std::cell::Cell::new(false),
    });
    frontend.interface.handle = std::ptr::from_ref(&*frontend.callbacks).cast_mut().cast();
    frontend.interface.instance = frontend.dev.instance.handle();
    frontend.interface.gpu = frontend.dev.physical_device;
    frontend.interface.device = frontend.dev.device.handle();
    frontend.interface.queue = frontend.dev.queue;
    frontend.interface.queue_index = frontend.dev.queue_family_index;
    frontend.interface.get_instance_proc_addr =
        Some(frontend.dev.entry.static_fn().get_instance_proc_addr);
    frontend.interface.get_device_proc_addr =
        Some(frontend.dev.instance.fp_v1_0().get_device_proc_addr);
    frontend
}

impl VulkanFrontend {
    /// 创建 device 并把 interface 字段填好。`sync_mask` 是阶段 3/4 帧槽位
    /// 数量的位掩码（如 4 帧 in-flight → 0b1111）。
    pub fn new(sync_mask: u32) -> Result<Box<Self>, FrontendError> {
        Ok(build_frontend(create_device()?, sync_mask))
    }

    /// 阶段 3：初始化回读槽位（按 sync_mask 的位数建 n 个槽位）。
    pub unsafe fn ensure_reader_ready(&self) {
        if self.reader_ready.get() {
            return;
        }
        let count = self.callbacks.sync_mask.count_ones() as usize;
        let count = count.max(1);
        let device = &self.dev.device;
        let mut slots = Vec::with_capacity(count);
        for _ in 0..count {
            let pool = match device.create_command_pool(
                &ash::vk::CommandPoolCreateInfo {
                    queue_family_index: self.dev.queue_family_index,
                    flags: ash::vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER,
                    ..Default::default()
                },
                None,
            ) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("[vulkan] create_command_pool failed: {e:?}");
                    return;
                }
            };
            let cbs = device
                .allocate_command_buffers(&ash::vk::CommandBufferAllocateInfo {
                    command_pool: pool,
                    level: ash::vk::CommandBufferLevel::PRIMARY,
                    command_buffer_count: 1,
                    ..Default::default()
                })
                .unwrap_or_default();
            let cb = cbs.first().copied().unwrap_or(ash::vk::CommandBuffer::null());
            let fence = device
                .create_fence(&ash::vk::FenceCreateInfo::default(), None)
                .unwrap_or(ash::vk::Fence::null());
            slots.push(crate::vulkan_frame::FrameSlot {
                command_pool: pool,
                command_buffer: cb,
                fence,
                staging_buffer: ash::vk::Buffer::null(),
                staging_memory: ash::vk::DeviceMemory::null(),
                staging_size: 0,
                width: 0,
                height: 0,
                in_flight: false,
            });
        }
        *self.reader.borrow_mut() = crate::vulkan_frame::FrameReader { slots };
        self.reader_ready.set(true);
    }

    /// 确保 slot 的 staging buffer 能容纳 `bytes` 大小。
    unsafe fn ensure_staging(&self, slot_index: usize, bytes: ash::vk::DeviceSize) {
        let need = bytes.max(16);
        {
            let reader = self.reader.borrow();
            if reader.slots[slot_index].staging_size >= need {
                return;
            }
        }
        let device = &self.dev.device;
        let buffer = match device.create_buffer(
            &ash::vk::BufferCreateInfo {
                size: need,
                usage: ash::vk::BufferUsageFlags::TRANSFER_DST,
                sharing_mode: ash::vk::SharingMode::EXCLUSIVE,
                ..Default::default()
            },
            None,
        ) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("[vulkan] create staging buffer failed: {e:?}");
                return;
            }
        };
        let req = device.get_buffer_memory_requirements(buffer);
        let mem_props = self.dev.instance.get_physical_device_memory_properties(self.dev.physical_device);
        let mut found = None;
        for i in 0..mem_props.memory_type_count as usize {
            let ty = mem_props.memory_types[i];
            if req.memory_type_bits & (1 << i) != 0
                && ty.property_flags.contains(
                    ash::vk::MemoryPropertyFlags::HOST_VISIBLE | ash::vk::MemoryPropertyFlags::HOST_COHERENT,
                )
            {
                found = Some(i as u32);
                break;
            }
        }
        let Some(mem_index) = found else {
            device.destroy_buffer(buffer, None);
            eprintln!("[vulkan] no host-visible memory type for staging");
            return;
        };
        let memory = match device.allocate_memory(
            &ash::vk::MemoryAllocateInfo {
                allocation_size: req.size,
                memory_type_index: mem_index,
                ..Default::default()
            },
            None,
        ) {
            Ok(m) => m,
            Err(e) => {
                device.destroy_buffer(buffer, None);
                eprintln!("[vulkan] allocate staging memory failed: {e:?}");
                return;
            }
        };
        if let Err(e) = device.bind_buffer_memory(buffer, memory, 0) {
            device.destroy_buffer(buffer, None);
            device.free_memory(memory, None);
            eprintln!("[vulkan] bind staging memory failed: {e:?}");
            return;
        }
        let mut reader = self.reader.borrow_mut();
        // 调用方已等待旧槽位的 fence。容量取缓冲区的逻辑长度，不能用对齐后的分配大小。
        let slot = &mut reader.slots[slot_index];
        if slot.staging_buffer != ash::vk::Buffer::null() {
            device.destroy_buffer(slot.staging_buffer, None);
            device.free_memory(slot.staging_memory, None);
        }
        slot.staging_buffer = buffer;
        slot.staging_memory = memory;
        slot.staging_size = need;
    }

    /// 阶段 3：把核心最近一次 set_image 的图像读回为 RGBA。
    ///
    /// 返回 None 表示没有可读回的 image 或读回失败（失败只记日志）。
    pub unsafe fn readback(&self, width: u32, height: u32) -> Option<crate::vulkan_frame::ReadbackFrame> {
        let image = self.callbacks.image.lock().ok()?.take()?;
        if width == 0 || height == 0 {
            return None;
        }
        self.ensure_reader_ready();
        let count = self.reader.borrow().slots.len();
        let slot_index = (self.callbacks.sync_index.load(Ordering::Acquire) as usize).checked_rem(count)?;
        let need = (width as u64).checked_mul(height as u64)?.checked_mul(4)?;
        if reader_slot_in_flight(&self.reader, slot_index) {
            let fence = self.reader.borrow().slots[slot_index].fence;
            self.dev.device.wait_for_fences(&[fence], true, u64::MAX).ok()?;
            self.reader.borrow_mut().slots[slot_index].in_flight = false;
        }
        self.ensure_staging(slot_index, need);
        if self.reader.borrow().slots[slot_index].staging_size < need {
            return None;
        }

        let device = &self.dev.device;

        let format = image.format;
        // Dolphin（GC）的 Vulkan 交换链是 A2B10G10R10_UNORM_PACK32（10-bit 打包）；
        // 其余核心走 format_layout 的 RGBA8/BGRA8。
        let is_a2b10 = format == ash::vk::Format::A2B10G10R10_UNORM_PACK32;
        let (_bpp, bgra) = if is_a2b10 {
            (4u8, false)
        } else {
            match crate::vulkan_frame::format_layout(format) {
                Some(v) => v,
                None => {
                    eprintln!("[vulkan] unsupported image format {:?}", format);
                    return None;
                }
            }
        };
        let raw_image = image.image;
        if raw_image == ash::vk::Image::null() {
            return None;
        }
        let (pool, cb, fence, staging) = {
            let reader = self.reader.borrow();
            let slot = &reader.slots[slot_index];
            (
                slot.command_pool,
                slot.command_buffer,
                slot.fence,
                slot.staging_buffer,
            )
        };
        if staging == ash::vk::Buffer::null() || cb == ash::vk::CommandBuffer::null() {
            return None;
        }
        if fence == ash::vk::Fence::null() {
            return None;
        }
        device.reset_fences(&[fence]).ok()?;
        device.reset_command_pool(pool, ash::vk::CommandPoolResetFlags::empty()).ok()?;
        let begin = ash::vk::CommandBufferBeginInfo::default();
        if device.begin_command_buffer(cb, &begin).is_err() {
            return None;
        }

        // 1) image layout → TRANSFER_SRC_OPTIMAL
        let barrier_src = ash::vk::ImageMemoryBarrier {
            s_type: ash::vk::StructureType::IMAGE_MEMORY_BARRIER,
            src_access_mask: ash::vk::AccessFlags::MEMORY_READ | ash::vk::AccessFlags::SHADER_READ | ash::vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
            dst_access_mask: ash::vk::AccessFlags::TRANSFER_READ,
            old_layout: image.layout,
            new_layout: ash::vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            src_queue_family_index: self.dev.queue_family_index,
            dst_queue_family_index: self.dev.queue_family_index,
            image: raw_image,
            subresource_range: ash::vk::ImageSubresourceRange {
                aspect_mask: ash::vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
            ..Default::default()
        };
        device.cmd_pipeline_barrier(
            cb,
            ash::vk::PipelineStageFlags::ALL_COMMANDS,
            ash::vk::PipelineStageFlags::TRANSFER,
            ash::vk::DependencyFlags::empty(),
            &[],
            &[],
            &[barrier_src],
        );
        // 2) copy → staging
        let region = ash::vk::BufferImageCopy {
            buffer_offset: 0,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: ash::vk::ImageSubresourceLayers {
                aspect_mask: ash::vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            image_offset: ash::vk::Offset3D { x: 0, y: 0, z: 0 },
            image_extent: ash::vk::Extent3D { width, height, depth: 1 },
        };
        device.cmd_copy_image_to_buffer(
            cb,
            raw_image,
            ash::vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            staging,
            &[region],
        );
        // 3) 恢复 image 到核心原来的 layout
        let barrier_dst = ash::vk::ImageMemoryBarrier {
            old_layout: ash::vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            new_layout: image.layout,
            src_access_mask: ash::vk::AccessFlags::TRANSFER_READ,
            dst_access_mask: ash::vk::AccessFlags::MEMORY_READ | ash::vk::AccessFlags::SHADER_READ | ash::vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
            ..barrier_src
        };
        device.cmd_pipeline_barrier(
            cb,
            ash::vk::PipelineStageFlags::TRANSFER,
            ash::vk::PipelineStageFlags::ALL_COMMANDS,
            ash::vk::DependencyFlags::empty(),
            &[],
            &[],
            &[barrier_dst],
        );
        if device.end_command_buffer(cb).is_err() {
            return None;
        }
        let submit = ash::vk::SubmitInfo {
            command_buffer_count: 1,
            p_command_buffers: &cb,
            ..Default::default()
        };
        // vkQueueWaitIdle 本身也需要主机侧互斥。连续保护等待与提交，
        // 让核心不能在两者之间插入工作。共享队列提交后靠队列内的
        // barrier 排序；独立队列需等复制完成后才能让核心复用图像。
        let queue = self.callbacks.queue.readback();
        if let Err(e) = device.queue_wait_idle(self.dev.queue) {
            eprintln!("[vulkan] queue_wait_idle before readback failed: {e:?}");
            return None;
        }
        if let Err(e) = device.queue_submit(self.dev.readback_queue, &[submit], fence) {
            eprintln!("[vulkan] queue_submit readback failed: {e:?}");
            return None;
        }
        self.reader.borrow_mut().slots[slot_index].in_flight = true;
        let separate_queue = (self.dev.queue != self.dev.readback_queue).then_some(queue);
        let completed = device.wait_for_fences(&[fence], true, u64::MAX);
        drop(separate_queue);
        if let Err(e) = completed {
            eprintln!("[vulkan] readback fence failed: {e:?}");
            return None;
        }
        {
            let mut reader = self.reader.borrow_mut();
            reader.slots[slot_index].in_flight = false;
            reader.slots[slot_index].width = width;
            reader.slots[slot_index].height = height;
        }

        // 4) 读 staging memory（host coherent）
        let memory = {
            let reader = self.reader.borrow();
            reader.slots[slot_index].staging_memory
        };
        let ptr = device.map_memory(memory, 0, need, ash::vk::MemoryMapFlags::empty()).ok()?;
        let mut rgba = std::slice::from_raw_parts(ptr as *const u8, need as usize).to_vec();
        device.unmap_memory(memory);
        if is_a2b10 {
            crate::vulkan_frame::a2b10g10r10_to_rgba_in_place(&mut rgba);
        } else if bgra {
            crate::vulkan_frame::bgra_to_rgba_in_place(&mut rgba);
        } else {
            crate::vulkan_frame::force_opaque(&mut rgba);
        }
        Some(crate::vulkan_frame::ReadbackFrame { width, height, rgba })
    }
}

fn reader_slot_in_flight(reader: &std::cell::RefCell<crate::vulkan_frame::FrameReader>, index: usize) -> bool {
    reader.borrow().slots.get(index).map(|s| s.in_flight).unwrap_or(false)
}

impl Drop for VulkanFrontend {
    fn drop(&mut self) {
        // 核心卸载并停止回调后才进入 Drop，等最后一次提交结束再释放资源。
        let _queue = self.callbacks.queue.readback();
        unsafe { let _ = self.dev.device.device_wait_idle(); }
        // validation 层会报「vkDestroyDevice: N leaked objects」——先释放回读
        // 槽位（command pool / fence / staging buffer+memory）再销毁 device。
        let device = &self.dev.device;
        for slot in self.reader.borrow().slots.iter() {
            unsafe {
                if slot.staging_buffer != ash::vk::Buffer::null() {
                    device.destroy_buffer(slot.staging_buffer, None);
                }
                if slot.staging_memory != ash::vk::DeviceMemory::null() {
                    device.free_memory(slot.staging_memory, None);
                }
                if slot.fence != ash::vk::Fence::null() {
                    device.destroy_fence(slot.fence, None);
                }
                if slot.command_pool != ash::vk::CommandPool::null() {
                    device.destroy_command_pool(slot.command_pool, None);
                }
            }
        }
        unsafe { self.dev.device.destroy_device(None) };
        unsafe {
            destroy_negotiation_surface(&self.dev.entry, &self.dev.instance, self.negotiation_surface);
            self.dev.instance.destroy_instance(None);
        }
    }
}

// SAFETY: handle 来源于 build_frontend，核心须在卸载前结束所有回调。
unsafe fn callbacks<'a>(handle: *mut std::ffi::c_void) -> Option<&'a Callbacks> {
    handle.cast::<Callbacks>().as_ref()
}

unsafe extern "C" fn get_sync_index_cb(handle: *mut std::ffi::c_void) -> u32 {
    callbacks(handle).map_or(0, |c| c.sync_index.load(Ordering::Acquire))
}

unsafe extern "C" fn get_sync_index_mask_cb(handle: *mut std::ffi::c_void) -> u32 {
    callbacks(handle).map_or(0, |c| c.sync_mask)
}

unsafe extern "C" fn set_image_cb(
    handle: *mut std::ffi::c_void,
    image: *const crate::vulkan_context::RetroVulkanImage,
    _num_semaphores: u32,
    _semaphores: *const ash::vk::Semaphore,
    _src_queue_family: u32,
) {
    if let (Some(c), Some(image)) = (callbacks(handle), image.as_ref()) {
        *c.image.lock().unwrap_or_else(|e| e.into_inner()) = Some(PendingImage {
            image: image.create_info.image,
            format: image.create_info.format,
            layout: image.image_layout,
        });
    }
}

unsafe extern "C" fn set_command_buffers_cb(
    _handle: *mut std::ffi::c_void,
    _num_cmd: u32,
    _cmd: *const ash::vk::CommandBuffer,
) {
}

unsafe extern "C" fn wait_sync_index_cb(_handle: *mut std::ffi::c_void) {}

unsafe extern "C" fn lock_queue_cb(handle: *mut std::ffi::c_void) {
    if let Some(c) = callbacks(handle) {
        c.queue.acquire(true);
    }
}

unsafe extern "C" fn unlock_queue_cb(handle: *mut std::ffi::c_void) {
    if let Some(c) = callbacks(handle) {
        c.queue.release();
    }
}

unsafe extern "C" fn set_signal_semaphore_cb(
    _handle: *mut std::ffi::c_void,
    _semaphore: ash::vk::Semaphore,
) {
}

/// 多个测试同时加载 MoltenVK 时 ash/loader 有全局状态竞争，所有实际触碰
/// Vulkan 的测试都用这把锁串行化。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_callbacks_serialize_core_and_readback_threads() {
        use std::sync::Barrier;
        const ROUNDS: u32 = 2_000;
        let callbacks = Callbacks::new(0b1111);
        let start = Barrier::new(4);
        let active = AtomicU32::new(0);
        let overlaps = AtomicU32::new(0);
        let critical = || {
            if active.fetch_add(1, Ordering::SeqCst) != 0 {
                overlaps.fetch_add(1, Ordering::Relaxed);
            }
            std::thread::yield_now();
            active.fetch_sub(1, Ordering::SeqCst);
        };

        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    let handle = std::ptr::from_ref(&callbacks).cast_mut().cast();
                    start.wait();
                    for _ in 0..ROUNDS {
                        unsafe { lock_queue_cb(handle) };
                        critical();
                        unsafe { unlock_queue_cb(handle) };
                    }
                });
            }
            start.wait();
            for _ in 0..ROUNDS {
                let _guard = callbacks.queue.readback();
                critical();
            }
        });

        assert_eq!(overlaps.load(Ordering::Relaxed), 0);
        let state = callbacks.queue.state.lock().unwrap();
        assert_eq!(state.serving, state.next);
        assert_eq!(state.stats.core_locks, u64::from(ROUNDS) * 3);
        assert_eq!(state.stats.readback_locks, u64::from(ROUNDS));
    }

    #[test]
    fn readback_error_releases_queue_and_image_callbacks_are_independent() {
        let callbacks = Callbacks::new(0b11);
        let handle = std::ptr::from_ref(&callbacks).cast_mut().cast();
        let failed_submit = || -> Result<(), ()> {
            let _guard = callbacks.queue.readback();
            Err(())
        };
        assert!(failed_submit().is_err());
        {
            let state = callbacks.queue.state.lock().unwrap();
            assert_eq!(state.next, state.serving);
        }

        // PPSSPP may publish an image while its submission lock is still held.
        let image = crate::vulkan_context::RetroVulkanImage {
            image_view: ash::vk::ImageView::null(),
            image_layout: ash::vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            create_info: ash::vk::ImageViewCreateInfo::default().format(ash::vk::Format::R8G8B8A8_UNORM),
        };
        unsafe {
            lock_queue_cb(handle);
            set_image_cb(handle, &image, 0, std::ptr::null(), 0);
            unlock_queue_cb(handle);
        }
        let published = callbacks.image.lock().unwrap().take().unwrap();
        assert_eq!(published.format, image.create_info.format);
        assert_eq!(published.layout, image.image_layout);
    }

    #[test]
    #[ignore = "requires Vulkan device; deliberately submits on one shared VkQueue"]
    fn shared_queue_submission_stress() {
        let _serial = crate::vulkan_platform::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let frontend = VulkanFrontend::new(0b11).unwrap();
        let device = &frontend.dev.device;
        let queue = frontend.dev.queue;
        let callbacks = &*frontend.callbacks;
        let start = std::sync::Barrier::new(2);
        const COUNT: usize = 2_000;

        // 两个独立 fence 只在各自的线程中复用。空提交也会实际发出 fence 信号。
        let run = |core: bool| unsafe {
            let fence = device.create_fence(&ash::vk::FenceCreateInfo::default(), None).unwrap();
            let handle = std::ptr::from_ref(callbacks).cast_mut().cast();
            start.wait();
            for _ in 0..COUNT {
                if core {
                    lock_queue_cb(handle);
                    let submitted = device.queue_submit(queue, &[], fence);
                    unlock_queue_cb(handle);
                    submitted.unwrap();
                } else {
                    let _guard = callbacks.queue.readback();
                    device.queue_wait_idle(queue).unwrap();
                    device.queue_submit(queue, &[], fence).unwrap();
                }
                device.wait_for_fences(&[fence], true, 5_000_000_000).unwrap();
                device.reset_fences(&[fence]).unwrap();
            }
            device.destroy_fence(fence, None);
        };
        std::thread::scope(|scope| {
            scope.spawn(|| run(true));
            run(false);
        });
        let state = callbacks.queue.state.lock().unwrap();
        eprintln!("[queue-stress] {:?}", state.stats);
        assert_eq!(state.next, state.serving);
        assert_eq!(state.stats.core_locks, COUNT as u64);
        assert_eq!(state.stats.readback_locks, COUNT as u64);
    }

    #[test]
    fn probe_reports_at_least_one_device_or_a_clean_error() {
        let _guard = crate::vulkan_platform::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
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


#[cfg(test)]
mod device_tests {
    use super::*;

    #[test]
    #[ignore = "requires a Vulkan loader with a usable physical device"]
    fn creates_device_and_interface_fields_are_populated() {
        let _guard = crate::vulkan_platform::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        // 无 Vulkan 环境下只允许干净错误（不能 panic）。
        match VulkanFrontend::new(0b1111) {
            Ok(f) => {
                assert_eq!(f.interface.interface_type, RETRO_HW_RENDER_INTERFACE_VULKAN);
                assert_eq!(f.interface.interface_version, RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION);
                assert!(!f.interface.handle.is_null());
                assert_ne!(f.interface.instance, ash::vk::Instance::null());
                assert_ne!(f.interface.device, ash::vk::Device::null());
                assert_ne!(f.interface.queue, ash::vk::Queue::null());
                assert!(f.interface.get_device_proc_addr.is_some());
                assert!(f.interface.get_instance_proc_addr.is_some());
                assert!(f.interface.set_image.is_some());
                assert!(f.interface.get_sync_index.is_some());
                assert!(f.interface.get_sync_index_mask.is_some());
                assert!(f.interface.set_command_buffers.is_some());
                assert!(f.interface.wait_sync_index.is_some());
                assert!(f.interface.lock_queue.is_some());
                assert!(f.interface.unlock_queue.is_some());
                assert!(f.interface.set_signal_semaphore.is_some());
                // 回调能通过 handle 找回前端状态。
                let handle = f.interface.handle;
                let mask = unsafe { (f.interface.get_sync_index_mask.unwrap())(handle) };
                assert_eq!(mask, 0b1111);
                let index = unsafe { (f.interface.get_sync_index.unwrap())(handle) };
                assert_eq!(index, 0);
            }
            Err(error) => {
                assert!(!error.stage.is_empty());
                assert!(!error.reason.is_empty());
            }
        }
    }
}
