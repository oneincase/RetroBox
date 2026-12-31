//! libretro Vulkan context negotiation（v1 与 v2）及 headless Metal surface 辅助。

use super::device::{create_device, select_preferred_physical_device, VulkanDevice};
use super::instance::{
    create_configured_instance, destroy_instance_if_available, vk_result, FrontendError,
};
use super::readback::{build_frontend, install, take_frontend, FRONTEND};
use crate::vulkan_context::{
    RetroHwRenderContextNegotiationInterfaceVulkan, RetroVulkanContext,
};
use crate::vulkan_platform;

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
        send_size(
            layer,
            set_size_sel,
            CGSize {
                width: 640.0,
                height: 480.0,
            },
        );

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

pub(super) unsafe fn destroy_negotiation_surface(
    entry: &ash::Entry,
    instance: &ash::Instance,
    surface: ash::vk::SurfaceKHR,
) {
    if surface != ash::vk::SurfaceKHR::null() {
        ash::khr::surface::Instance::new(entry, instance).destroy_surface(surface, None);
        #[cfg(target_os = "android")]
        {
            use ash::vk::Handle;
            vulkan_platform::android::release_surface_window(surface.as_raw());
        }
    }
}

#[cfg(target_os = "windows")]
fn create_win32_surface_for(
    entry: &ash::Entry,
    instance: &ash::Instance,
) -> Option<ash::vk::SurfaceKHR> {
    use std::sync::OnceLock;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, RegisterClassExW, WNDCLASSEXW,
        },
    };

    unsafe extern "system" fn vk_dummy_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    static DUMMY_HWND: OnceLock<isize> = OnceLock::new();
    let raw_hwnd = *DUMMY_HWND.get_or_init(|| unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls_name: Vec<u16> = "RetroBoxVkDummyWindow\0".encode_utf16().collect();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(vk_dummy_wnd_proc),
            hInstance: hinst,
            lpszClassName: cls_name.as_ptr(),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        let title: Vec<u16> = "RetroBoxVK\0".encode_utf16().collect();
        CreateWindowExW(
            0,
            cls_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            640,
            480,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        ) as isize
    });
    if raw_hwnd == 0 {
        return None;
    }
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) as isize };
    let ext = ash::khr::win32_surface::Instance::new(entry, instance);
    let info = ash::vk::Win32SurfaceCreateInfoKHR {
        hinstance: hinst,
        hwnd: raw_hwnd,
        ..Default::default()
    };
    unsafe { ext.create_win32_surface(&info, None) }.ok()
}

#[cfg(target_os = "android")]
fn create_android_surface_for(
    entry: &ash::Entry,
    instance: &ash::Instance,
) -> Option<ash::vk::SurfaceKHR> {
    if let Some(headless) = create_headless_surface_for(entry, instance) {
        return Some(headless);
    }
    let handle = vulkan_platform::android::acquire_window()?;
    if unsafe {
        super::instance::instance_function_available(entry, instance, c"vkCreateAndroidSurfaceKHR")
    } {
        use ash::vk::Handle;
        let ext = ash::khr::android_surface::Instance::new(entry, instance);
        let info = ash::vk::AndroidSurfaceCreateInfoKHR {
            window: handle.window.cast(),
            ..Default::default()
        };
        match unsafe { ext.create_android_surface(&info, None) } {
            Ok(surface) => {
                eprintln!("[vulkan] offscreen Android SurfaceTexture surface created for negotiation");
                vulkan_platform::android::track_surface_window(surface.as_raw(), handle);
                return Some(surface);
            }
            Err(e) => {
                eprintln!("[vulkan] vkCreateAndroidSurfaceKHR failed: {e:?}");
            }
        }
    }
    unsafe { (handle.release)(handle.window, handle.userdata) };
    None
}

#[cfg(any(target_os = "android", all(target_os = "linux", not(target_env = "ohos"))))]
fn create_headless_surface_for(
    entry: &ash::Entry,
    instance: &ash::Instance,
) -> Option<ash::vk::SurfaceKHR> {
    if unsafe {
        super::instance::instance_function_available(entry, instance, c"vkCreateHeadlessSurfaceEXT")
    } {
        let ext = ash::ext::headless_surface::Instance::new(entry, instance);
        let info = ash::vk::HeadlessSurfaceCreateInfoEXT::default();
        return unsafe { ext.create_headless_surface(&info, None) }.ok();
    }
    None
}

fn prepare_negotiation_surface(
    entry: &ash::Entry,
    instance: &ash::Instance,
    want_surface: bool,
) -> ash::vk::SurfaceKHR {
    if !want_surface {
        return ash::vk::SurfaceKHR::null();
    }
    #[cfg(target_os = "macos")]
    {
        create_metal_surface_for(entry, instance).unwrap_or(ash::vk::SurfaceKHR::null())
    }
    #[cfg(target_os = "windows")]
    {
        create_win32_surface_for(entry, instance).unwrap_or(ash::vk::SurfaceKHR::null())
    }
    #[cfg(target_os = "android")]
    {
        create_android_surface_for(entry, instance).unwrap_or(ash::vk::SurfaceKHR::null())
    }
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    {
        create_headless_surface_for(entry, instance).unwrap_or(ash::vk::SurfaceKHR::null())
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "android",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        let _ = (entry, instance);
        ash::vk::SurfaceKHR::null()
    }
}

/// 用协商回调返回的设备替换占位前端中的临时 device/instance（保持 Box 地址不变）。
fn install_negotiated_device(
    entry: ash::Entry,
    instance: ash::Instance,
    gpu: ash::vk::PhysicalDevice,
    early_name: String,
    section: &RetroVulkanContext,
    negotiation_surface: ash::vk::SurfaceKHR,
    foreign_queue_supported: bool,
    stage: &'static str,
) -> Result<(), FrontendError> {
    let mut guard = FRONTEND.lock().unwrap();
    let Some(frontend) = guard.0.as_mut() else {
        unsafe {
            ash::Device::load(instance.fp_v1_0(), section.device).destroy_device(None);
            destroy_negotiation_surface(&entry, &instance, negotiation_surface);
            destroy_instance_if_available(&entry, &instance);
        }
        return Err(FrontendError {
            stage,
            reason: "早装的前端对象丢失".to_owned(),
        });
    };
    let negotiated_device = unsafe { ash::Device::load(instance.fp_v1_0(), section.device) };
    let ahb_supported = super::device::detect_ahb_support(&instance, section.device);
    frontend.negotiation_surface = negotiation_surface;
    let old_dev = std::mem::replace(
        &mut frontend.dev,
        VulkanDevice {
            instance,
            entry,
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
            ahb_supported,
            foreign_queue_supported,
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
    Ok(())
}

static RAW_GET_INSTANCE_PROC_ADDR: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

unsafe extern "system" fn negotiation_get_instance_proc_addr(
    instance: ash::vk::Instance,
    p_name: *const std::ffi::c_char,
) -> ash::vk::PFN_vkVoidFunction {
    if !p_name.is_null() {
        let name = std::ffi::CStr::from_ptr(p_name).to_bytes();
        // 前端创建谈判 VkInstance 时未启用 VK_EXT_debug_utils：按 Vulkan 规范返回 NULL，
        // 避免核心（如 ParaLLEl-RDP/Granite）或 winevulkan 对未启用扩展调用调试标签/命名断言崩溃。
        if name.windows(b"DebugUtils".len()).any(|w| w == b"DebugUtils") {
            return None;
        }
    }
    let raw = RAW_GET_INSTANCE_PROC_ADDR.load(std::sync::atomic::Ordering::Acquire);
    if raw == 0 {
        return None;
    }
    let func: ash::vk::PFN_vkGetInstanceProcAddr = std::mem::transmute(raw);
    func(instance, p_name)
}

/// 通过核心的 context negotiation 接口创建 frontend（PPSSPP / N64 ParaLLEl-RDP 等走这条路）。
///
/// libretro Vulkan 协商流程（libretro_vulkan.h）：
/// 1. 前端创建 VkInstance（用 `get_application_info` 给的 apiVersion，若存在）
/// 2. 前端调核心的 `create_device(context, instance, gpu, surface, get_instance_proc_addr, ...)`
///    —— 由核心创建 VkDevice 并填回 gpu/device/queue/queue_family_index
/// 3. 前端用返回的 context 构造 `retro_hw_render_interface_vulkan`
pub fn new_with_negotiation(
    sync_mask: u32,
    negotiation: Option<RetroHwRenderContextNegotiationInterfaceVulkan>,
    want_surface: bool,
) -> Result<(), FrontendError> {
    let Some(negotiation) = negotiation else {
        // 无协商接口：回退到前端自建设备的普通路径。
        install(super::VulkanFrontend::new(sync_mask)?);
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
        install(super::VulkanFrontend::new(sync_mask)?);
        return Ok(());
    };

    let loaded = vulkan_platform::load_vulkan_loader().map_err(FrontendError::from)?;
    let entry = loaded.entry;

    // libretro_vulkan.h：前端可以 bump apiVersion。PPSSPP 的 GetApplicationInfo
    // 报 1.0.0，但它会调 1.1 才有的 vkGetPhysicalDeviceProperties2（validation
    // 报 UNASSIGNED-API-Version-Violation）→ 至少 1.1。
    let core_app = negotiation
        .get_application_info
        .map(|get| unsafe { get() })
        .filter(|p| !p.is_null());
    let min_v = ash::vk::make_api_version(0, 1, 1, 0);
    let api_version = core_app
        .map(|ptr| unsafe { &*ptr }.api_version)
        .filter(|&core_v| {
            core_v != 0
                && (ash::vk::api_version_major(core_v) > 1
                    || (ash::vk::api_version_major(core_v) == 1
                        && ash::vk::api_version_minor(core_v) >= 1))
        })
        .unwrap_or(min_v);

    let (instance, _) = create_configured_instance(&entry, api_version)?;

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
    let gpu = select_preferred_physical_device(&instance, &physicals)
        .map(|(dev, _, _)| dev)
        .or_else(|| physicals.first().copied())
        .unwrap_or(ash::vk::PhysicalDevice::null());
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
    // 调 get_sync_index_mask）。先把一个「临时前端」装入全局槽位，让接口指针在
    // create_device 期间就可用；成功后把协商得到的 device/queue 换进同一个 Box。
    let early_props = unsafe { instance.get_physical_device_properties(gpu) };
    let early_name = early_props
        .device_name_as_c_str()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "<unnamed>".to_owned());
    install(build_frontend(create_device()?, sync_mask));

    let negotiation_surface = prepare_negotiation_surface(&entry, &instance, want_surface);

    RAW_GET_INSTANCE_PROC_ADDR.store(
        entry.static_fn().get_instance_proc_addr as usize,
        std::sync::atomic::Ordering::Release,
    );
    let mut section = RetroVulkanContext::default();
    let default_features = ash::vk::PhysicalDeviceFeatures::default();
    #[cfg(target_os = "android")]
    let (ok, foreign_queue_supported) = {
        use std::ffi::CString;
        let device_exts = unsafe { instance.enumerate_device_extension_properties(gpu) }
            .unwrap_or_default();
        let avail: Vec<String> = device_exts
            .iter()
            .map(|p| {
                p.extension_name_as_c_str()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        let wanted_owned: Vec<CString> = [
            "VK_ANDROID_external_memory_android_hardware_buffer",
            "VK_EXT_queue_family_foreign",
            "VK_KHR_sampler_ycbcr_conversion",
        ]
        .into_iter()
        .filter(|w| avail.iter().any(|a| a == w))
        .filter_map(|w| CString::new(w).ok())
        .collect();
        let wanted_ptrs: Vec<*const std::ffi::c_char> =
            wanted_owned.iter().map(|s| s.as_ptr()).collect();
        let has_foreign = avail.iter().any(|a| a == "VK_EXT_queue_family_foreign");
        let ok_ext = if !wanted_ptrs.is_empty() {
            unsafe {
                create_device_cb(
                    &mut section,
                    instance.handle(),
                    gpu,
                    negotiation_surface,
                    Some(negotiation_get_instance_proc_addr),
                    wanted_ptrs.as_ptr(),
                    wanted_ptrs.len() as u32,
                    std::ptr::null(),
                    0,
                    &default_features,
                )
            }
        } else {
            false
        };
        if ok_ext && section.device != ash::vk::Device::null() {
            (true, has_foreign)
        } else {
            section = RetroVulkanContext::default();
            let ok_base = unsafe {
                create_device_cb(
                    &mut section,
                    instance.handle(),
                    gpu,
                    negotiation_surface,
                    Some(negotiation_get_instance_proc_addr),
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    0,
                    &default_features,
                )
            };
            (ok_base, false)
        }
    };
    #[cfg(not(target_os = "android"))]
    let (ok, foreign_queue_supported) = (
        unsafe {
            create_device_cb(
                &mut section,
                instance.handle(),
                gpu,
                negotiation_surface,
                Some(negotiation_get_instance_proc_addr),
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                &default_features,
            )
        },
        false,
    );
    if !ok || section.device == ash::vk::Device::null() {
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

    install_negotiated_device(
        entry,
        instance,
        gpu,
        early_name,
        &section,
        negotiation_surface,
        foreign_queue_supported,
        "negotiation_create_device",
    )
}

// ---- v2 Vulkan context negotiation（create_instance / create_device2）----

struct V2NegotiationCtx {
    entry: ash::Entry,
    instance: ash::vk::Instance,
    foreign_queue_supported: std::sync::atomic::AtomicBool,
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
    if !vulkan_platform::INSTANCE_EXTENSIONS.is_empty() {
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
        for wanted in vulkan_platform::INSTANCE_EXTENSIONS {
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
    merged.flags |= vulkan_platform::INSTANCE_FLAGS;
    let _ = (&owned, CStr::from_ptr);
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
    #[cfg(target_os = "android")]
    {
        use std::ffi::{CStr, CString};
        let ci = &*create_info;
        let mut names: Vec<*const std::ffi::c_char> = Vec::new();
        let mut owned: Vec<CString> = Vec::new();
        if !ci.pp_enabled_extension_names.is_null() {
            for i in 0..ci.enabled_extension_count as usize {
                names.push(*ci.pp_enabled_extension_names.add(i));
            }
        }
        let avail = instance
            .enumerate_device_extension_properties(gpu)
            .unwrap_or_default();
        let avail_names: Vec<String> = avail
            .iter()
            .map(|p| {
                p.extension_name_as_c_str()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        for wanted in [
            "VK_ANDROID_external_memory_android_hardware_buffer",
            "VK_EXT_queue_family_foreign",
            "VK_KHR_sampler_ycbcr_conversion",
        ] {
            let already = names
                .iter()
                .any(|p| CStr::from_ptr(*p).to_str().is_ok_and(|s| s == wanted));
            if !already && avail_names.iter().any(|n| n == wanted) {
                if let Ok(c) = CString::new(wanted) {
                    names.push(c.as_ptr());
                    owned.push(c);
                }
            }
        }
        let has_foreign = names.iter().any(|p| {
            CStr::from_ptr(*p)
                .to_str()
                .is_ok_and(|s| s == "VK_EXT_queue_family_foreign")
        });
        let mut merged = *ci;
        merged.enabled_extension_count = names.len() as u32;
        merged.pp_enabled_extension_names = if names.is_empty() {
            std::ptr::null()
        } else {
            names.as_ptr()
        };
        if let Ok(dev) = instance.create_device(gpu, &merged, None) {
            ctx.foreign_queue_supported
                .store(has_foreign, std::sync::atomic::Ordering::Release);
            let _ = &owned;
            return dev.handle();
        }
    }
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
    negotiation: RetroHwRenderContextNegotiationInterfaceVulkan,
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
        foreign_queue_supported: std::sync::atomic::AtomicBool::new(false),
    });
    let opaque = (&mut *ctx as *mut V2NegotiationCtx).cast::<c_void>();

    let core_app = negotiation
        .get_application_info
        .map(|get| unsafe { get() })
        .filter(|p| !p.is_null());

    RAW_GET_INSTANCE_PROC_ADDR.store(
        entry.static_fn().get_instance_proc_addr as usize,
        std::sync::atomic::Ordering::Release,
    );
    let instance = unsafe {
        (create_instance_cb)(
            Some(negotiation_get_instance_proc_addr),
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
    let gpu = select_preferred_physical_device(&ash_instance, &physicals)
        .map(|(dev, _, _)| dev)
        .or_else(|| physicals.first().copied())
        .unwrap_or(ash::vk::PhysicalDevice::null());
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

    let negotiation_surface = prepare_negotiation_surface(&entry, &ash_instance, want_surface);

    let mut section = RetroVulkanContext::default();
    let ok = unsafe {
        (create_device2_cb)(
            &mut section,
            instance,
            gpu,
            negotiation_surface,
            Some(negotiation_get_instance_proc_addr),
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

    let foreign_queue = ctx
        .foreign_queue_supported
        .load(std::sync::atomic::Ordering::Acquire);
    install_negotiated_device(
        entry,
        ash_instance,
        gpu,
        early_name,
        &section,
        negotiation_surface,
        foreign_queue,
        "negotiation_create_device2",
    )
}
