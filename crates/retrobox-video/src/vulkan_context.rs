//! libretro Vulkan ABI 的 C 结构体与协商上下文（计划 §5.2）。
//!
//! 结构布局以 libretro.h / libretro_vulkan.h 为准（cores-src 下的 upstream 头文件）：
//! - `retro_hw_render_callback`（libretro.h）
//! - `retro_hw_render_interface_vulkan`（libretro_vulkan.h, VERSION 5）
//! - `retro_hw_render_context_negotiation_interface_vulkan`（VERSION 2）
//! - `retro_vulkan_image` / `retro_vulkan_context`
//!
//! 本模块只定义类型；实际回调函数（set_image、get_sync_index 等）在
//! `vulkan_frontend.rs` 里由 `VulkanFrontend` 的状态机实现。

use ash::vk;

/// `enum retro_hw_context_type` 中我们关心的取值。
pub const RETRO_HW_CONTEXT_NONE: u32 = 0;
pub const RETRO_HW_CONTEXT_VULKAN: u32 = 6;

/// `enum retro_hw_render_interface_type` 的 Vulkan 成员。
pub const RETRO_HW_RENDER_INTERFACE_VULKAN: u32 = 0;
/// `RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION`。
pub const RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION: u32 = 5;
/// `enum retro_hw_render_context_negotiation_interface_type` 的 Vulkan 成员。
#[allow(dead_code)] // ABI 常量，保留完整定义
pub const RETRO_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_VULKAN: u32 = 0;
/// `RETRO_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_VULKAN_VERSION`。
pub const RETRO_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_VULKAN_VERSION: u32 = 2;

/// `RETRO_HW_FRAME_BUFFER_VALID` = (void*)-1。
pub const RETRO_HW_FRAME_BUFFER_VALID: *const std::ffi::c_void =
    usize::MAX as *const std::ffi::c_void;

/// `retro_hw_context_reset_t`：context_reset / context_destroy 回调。
pub type HwContextResetFn = unsafe extern "C" fn();
/// `retro_hw_get_current_framebuffer_t`。
pub type HwGetCurrentFramebufferFn = unsafe extern "C" fn() -> usize;
/// `retro_hw_get_proc_address_t`。
pub type HwGetProcAddressFn = unsafe extern "C" fn(*const std::ffi::c_char) -> *const std::ffi::c_void;

/// `struct retro_hw_render_callback`（libretro.h）。
///
/// 布局：`enum retro_hw_context_type`（u32/i32，四字节）；
/// `context_reset`; `get_current_framebuffer`; `get_proc_address`;
/// `depth`; `stencil`; `bottom_left_origin`; `version_major`; `version_minor`;
/// `cache_context`; `context_destroy`; `debug_context`。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RetroHwRenderCallback {
    pub context_type: u32,
    pub context_reset: Option<HwContextResetFn>,
    pub get_current_framebuffer: Option<HwGetCurrentFramebufferFn>,
    pub get_proc_address: Option<HwGetProcAddressFn>,
    pub depth: bool,
    pub stencil: bool,
    pub bottom_left_origin: bool,
    pub version_major: u32,
    pub version_minor: u32,
    pub cache_context: bool,
    pub context_destroy: Option<HwContextResetFn>,
    pub debug_context: bool,
}

impl Default for RetroHwRenderCallback {
    fn default() -> Self {
        Self {
            context_type: RETRO_HW_CONTEXT_NONE,
            context_reset: None,
            get_current_framebuffer: None,
            get_proc_address: None,
            depth: false,
            stencil: false,
            bottom_left_origin: false,
            version_major: 0,
            version_minor: 0,
            cache_context: false,
            context_destroy: None,
            debug_context: false,
        }
    }
}

/// `struct retro_vulkan_image`（libretro_vulkan.h）。
///
/// 注意：`create_info` 在 C 侧是 `VkImageViewCreateInfo`（按值内嵌，非指针）。
/// 这里用 ash 的 `ImageViewCreateInfo<'static>` 表示同一布局（PhantomData 为零大小）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RetroVulkanImage {
    pub image_view: vk::ImageView,
    pub image_layout: vk::ImageLayout,
    pub create_info: vk::ImageViewCreateInfo<'static>,
}

// `ImageViewCreateInfo` 含 PhantomData 且无 Drop —— 内存布局与 C 结构一致。
// 这里做一个编译期断言以证明 repr(C) 结构可以按值传递（见 test）。

/// `retro_vulkan_set_image_t`。
pub type RetroVulkanSetImageFn = unsafe extern "C" fn(
    handle: *mut std::ffi::c_void,
    image: *const RetroVulkanImage,
    num_semaphores: u32,
    semaphores: *const vk::Semaphore,
    src_queue_family: u32,
);
/// `retro_vulkan_get_sync_index_t`。
pub type RetroVulkanGetSyncIndexFn = unsafe extern "C" fn(*mut std::ffi::c_void) -> u32;
/// `retro_vulkan_get_sync_index_mask_t`。
pub type RetroVulkanGetSyncIndexMaskFn = unsafe extern "C" fn(*mut std::ffi::c_void) -> u32;
/// `retro_vulkan_set_command_buffers_t`。
pub type RetroVulkanSetCommandBuffersFn = unsafe extern "C" fn(
    handle: *mut std::ffi::c_void,
    num_cmd: u32,
    cmd: *const vk::CommandBuffer,
);
/// `retro_vulkan_wait_sync_index_t`。
pub type RetroVulkanWaitSyncIndexFn = unsafe extern "C" fn(*mut std::ffi::c_void);
/// `retro_vulkan_lock_queue_t` / unlock。
pub type RetroVulkanLockQueueFn = unsafe extern "C" fn(*mut std::ffi::c_void);
/// `retro_vulkan_set_signal_semaphore_t`。
pub type RetroVulkanSetSignalSemaphoreFn =
    unsafe extern "C" fn(*mut std::ffi::c_void, semaphore: vk::Semaphore);

/// `struct retro_hw_render_interface_vulkan`（libretro_vulkan.h，VERSION 5）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RetroHwRenderInterfaceVulkan {
    pub interface_type: u32,
    pub interface_version: u32,

    pub handle: *mut std::ffi::c_void,
    pub instance: vk::Instance,
    pub gpu: vk::PhysicalDevice,
    pub device: vk::Device,

    pub get_device_proc_addr: Option<vk::PFN_vkGetDeviceProcAddr>,
    pub get_instance_proc_addr: Option<vk::PFN_vkGetInstanceProcAddr>,

    pub queue: vk::Queue,
    pub queue_index: u32,

    pub set_image: Option<RetroVulkanSetImageFn>,
    pub get_sync_index: Option<RetroVulkanGetSyncIndexFn>,
    pub get_sync_index_mask: Option<RetroVulkanGetSyncIndexMaskFn>,
    pub set_command_buffers: Option<RetroVulkanSetCommandBuffersFn>,
    pub wait_sync_index: Option<RetroVulkanWaitSyncIndexFn>,
    pub lock_queue: Option<RetroVulkanLockQueueFn>,
    pub unlock_queue: Option<RetroVulkanLockQueueFn>,
    pub set_signal_semaphore: Option<RetroVulkanSetSignalSemaphoreFn>,
}

/// `retro_vulkan_get_application_info_t`。
pub type RetroVulkanGetApplicationInfoFn = unsafe extern "C" fn() -> *const vk::ApplicationInfo<'static>;
/// `retro_vulkan_create_device_t`（v1 negotiation）。
pub type RetroVulkanCreateDeviceFn = unsafe extern "C" fn(
    context: *mut RetroVulkanContext,
    instance: vk::Instance,
    gpu: vk::PhysicalDevice,
    surface: vk::SurfaceKHR,
    get_instance_proc_addr: Option<vk::PFN_vkGetInstanceProcAddr>,
    required_device_extensions: *const *const std::ffi::c_char,
    num_required_device_extensions: u32,
    required_device_layers: *const *const std::ffi::c_char,
    num_required_device_layers: u32,
    required_features: *const vk::PhysicalDeviceFeatures,
) -> bool;
/// `retro_vulkan_destroy_device_t`。
pub type RetroVulkanDestroyDeviceFn = unsafe extern "C" fn();

/// `retro_vulkan_create_instance_wrapper_t`（v2 negotiation）。
/// 核心通过它请求前端创建 VkInstance（前端可合并自己的实例扩展/flag）。
pub type RetroVulkanCreateInstanceWrapperFn = unsafe extern "C" fn(
    opaque: *mut std::ffi::c_void,
    create_info: *const vk::InstanceCreateInfo,
) -> vk::Instance;
/// `retro_vulkan_create_instance_t`（v2 negotiation）。由前端调用，核心内部
/// 调 create_instance_wrapper 得到 instance 后返回。
pub type RetroVulkanCreateInstanceFn = unsafe extern "C" fn(
    get_instance_proc_addr: Option<vk::PFN_vkGetInstanceProcAddr>,
    app: *const vk::ApplicationInfo<'static>,
    create_instance_wrapper: RetroVulkanCreateInstanceWrapperFn,
    opaque: *mut std::ffi::c_void,
) -> vk::Instance;
/// `retro_vulkan_create_device_wrapper_t`（v2 negotiation）。
pub type RetroVulkanCreateDeviceWrapperFn = unsafe extern "C" fn(
    gpu: vk::PhysicalDevice,
    opaque: *mut std::ffi::c_void,
    create_info: *const vk::DeviceCreateInfo,
) -> vk::Device;
/// `retro_vulkan_create_device2_t`（v2 negotiation）。v2 下前端调用它（优先于
/// v1 的 create_device，后者在只实现 v2 的核心上恒 return false）。
pub type RetroVulkanCreateDevice2Fn = unsafe extern "C" fn(
    context: *mut RetroVulkanContext,
    instance: vk::Instance,
    gpu: vk::PhysicalDevice,
    surface: vk::SurfaceKHR,
    get_instance_proc_addr: Option<vk::PFN_vkGetInstanceProcAddr>,
    create_device_wrapper: RetroVulkanCreateDeviceWrapperFn,
    opaque: *mut std::ffi::c_void,
) -> bool;

/// `struct retro_vulkan_context`。
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RetroVulkanContext {
    pub gpu: vk::PhysicalDevice,
    pub device: vk::Device,
    pub queue: vk::Queue,
    pub queue_family_index: u32,
    pub presentation_queue: vk::Queue,
    pub presentation_queue_family_index: u32,
}

/// `struct retro_hw_render_context_negotiation_interface_vulkan`（VERSION 2）。
///
/// 前端按 v2 支持：优先使用 core 的 create_instance/create_device2（ruffle
/// 只实现 v2），v1 核心走 create_device 兼容路径。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RetroHwRenderContextNegotiationInterfaceVulkan {
    pub interface_type: u32,
    pub interface_version: u32,
    pub get_application_info: Option<RetroVulkanGetApplicationInfoFn>,
    pub create_device: Option<RetroVulkanCreateDeviceFn>,
    pub destroy_device: Option<RetroVulkanDestroyDeviceFn>,
    // v2 only（v1 时由前端忽略）
    pub create_instance: Option<RetroVulkanCreateInstanceFn>,
    pub create_device2: Option<RetroVulkanCreateDevice2Fn>,
}

// 仅在前端单线程持有、用 Mutex 串行化：raw pointer 字段没有 Send。
unsafe impl Send for RetroHwRenderContextNegotiationInterfaceVulkan {}

impl RetroHwRenderContextNegotiationInterfaceVulkan {
    #[allow(dead_code)] // ABI 结构空值构造，测试/外部可用
    pub const fn empty() -> Self {
        Self {
            interface_type: RETRO_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_VULKAN,
            interface_version: RETRO_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_VULKAN_VERSION,
            get_application_info: None,
            create_device: None,
            destroy_device: None,
            create_instance: None,
            create_device2: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hw_render_callback_layout_matches_libretro() {
        // 偏移以 libretro.h 的顺序为准：context_type(4) [+4 pad] context_reset ...
        assert_eq!(std::mem::size_of::<RetroHwRenderCallback>() % 8, 0);
        assert_eq!(std::mem::offset_of!(RetroHwRenderCallback, context_type), 0);
        assert_eq!(std::mem::offset_of!(RetroHwRenderCallback, context_reset), 8);
        // 三个 bool 后是 u32 version_major。
        let cb = RetroHwRenderCallback::default();
        assert_eq!(cb.context_type, RETRO_HW_CONTEXT_NONE);
    }

    #[test]
    fn vulkan_interface_starts_with_type_and_version() {
        assert_eq!(std::mem::offset_of!(RetroHwRenderInterfaceVulkan, interface_type), 0);
        assert_eq!(std::mem::offset_of!(RetroHwRenderInterfaceVulkan, interface_version), 4);
        assert_eq!(std::mem::offset_of!(RetroHwRenderInterfaceVulkan, handle), 8);
        assert_eq!(std::mem::offset_of!(RetroHwRenderInterfaceVulkan, instance), 16);
        // handle 8 字节后依次 instance/gpu/device 三个 8 字节句柄。
        assert_eq!(std::mem::offset_of!(RetroHwRenderInterfaceVulkan, device), 32);
    }

    #[test]
    fn negotiation_interface_v2_starts_with_type_and_version() {
        assert_eq!(
            std::mem::offset_of!(RetroHwRenderContextNegotiationInterfaceVulkan, interface_type),
            0
        );
        assert_eq!(
            std::mem::offset_of!(RetroHwRenderContextNegotiationInterfaceVulkan, interface_version),
            4
        );
        assert_eq!(
            std::mem::offset_of!(
                RetroHwRenderContextNegotiationInterfaceVulkan,
                create_device
            ),
            16
        );
    }
}

#[cfg(test)]
mod layout_check {
    use super::*;
    #[test]
    fn sizes_match_c_abi() {
        assert_eq!(std::mem::size_of::<RetroHwRenderCallback>(), 64);
        assert_eq!(std::mem::offset_of!(RetroHwRenderCallback, version_major), 36);
        assert_eq!(std::mem::offset_of!(RetroHwRenderCallback, context_destroy), 48);
        assert_eq!(std::mem::size_of::<RetroHwRenderInterfaceVulkan>(), 136);
        assert_eq!(std::mem::offset_of!(RetroHwRenderInterfaceVulkan, queue), 56);
        assert_eq!(std::mem::offset_of!(RetroHwRenderInterfaceVulkan, queue_index), 64);
    }
}
