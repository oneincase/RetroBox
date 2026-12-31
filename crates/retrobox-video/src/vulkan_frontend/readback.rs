//! Vulkan 前端生命周期、全局槽位管理与帧回读管线（阶段 3/4）。

use super::device::{create_device, VulkanDevice};
use super::instance::FrontendError;
use super::negotiation::destroy_negotiation_surface;
use super::queue_lock::{
    get_sync_index_cb, get_sync_index_mask_cb, lock_queue_cb, set_command_buffers_cb,
    set_image_cb, set_signal_semaphore_cb, unlock_queue_cb, wait_sync_index_cb, Callbacks,
    QueueStats,
};
use crate::vulkan_context::{
    RetroHwRenderInterfaceVulkan, RETRO_HW_RENDER_INTERFACE_VULKAN,
    RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

static LIVE_FRONTEND_HANDLE: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn handle_is_live(handle: *mut std::ffi::c_void) -> bool {
    !handle.is_null() && LIVE_FRONTEND_HANDLE.load(Ordering::Acquire) == handle as usize
}

pub(super) fn clear_live_frontend_handle(handle: usize) {
    let _ = LIVE_FRONTEND_HANDLE.compare_exchange(
        handle,
        0,
        Ordering::AcqRel,
        Ordering::Acquire,
    );
}

#[cfg(test)]
pub(super) fn set_live_frontend_handle_for_test(handle: usize) {
    LIVE_FRONTEND_HANDLE.store(handle, Ordering::Release);
}

pub(super) unsafe extern "C" fn frontend_set_image_cb(
    handle: *mut std::ffi::c_void,
    image: *const crate::vulkan_context::RetroVulkanImage,
    num_semaphores: u32,
    semaphores: *const ash::vk::Semaphore,
    src_queue_family: u32,
) {
    if handle_is_live(handle) {
        set_image_cb(handle, image, num_semaphores, semaphores, src_queue_family);
    }
}

pub(super) unsafe extern "C" fn frontend_get_sync_index_cb(handle: *mut std::ffi::c_void) -> u32 {
    if handle_is_live(handle) {
        get_sync_index_cb(handle)
    } else {
        0
    }
}

pub(super) unsafe extern "C" fn frontend_get_sync_index_mask_cb(
    handle: *mut std::ffi::c_void,
) -> u32 {
    if handle_is_live(handle) {
        get_sync_index_mask_cb(handle)
    } else {
        0
    }
}

pub(super) unsafe extern "C" fn frontend_set_command_buffers_cb(
    handle: *mut std::ffi::c_void,
    num_cmd: u32,
    cmd: *const ash::vk::CommandBuffer,
) {
    if handle_is_live(handle) {
        set_command_buffers_cb(handle, num_cmd, cmd);
    }
}

pub(super) unsafe extern "C" fn frontend_wait_sync_index_cb(handle: *mut std::ffi::c_void) {
    if handle_is_live(handle) {
        wait_sync_index_cb(handle);
    }
}

pub(super) unsafe extern "C" fn frontend_lock_queue_cb(handle: *mut std::ffi::c_void) {
    if handle_is_live(handle) {
        lock_queue_cb(handle);
    }
}

pub(super) unsafe extern "C" fn frontend_unlock_queue_cb(handle: *mut std::ffi::c_void) {
    if handle_is_live(handle) {
        unlock_queue_cb(handle);
    }
}

pub(super) unsafe extern "C" fn frontend_set_signal_semaphore_cb(
    handle: *mut std::ffi::c_void,
    semaphore: ash::vk::Semaphore,
) {
    if handle_is_live(handle) {
        set_signal_semaphore_cb(handle, semaphore);
    }
}

/// interface 和回调状态分别保持地址稳定，核心停止使用接口后才能卸载。
pub struct VulkanFrontend {
    pub dev: VulkanDevice,
    pub interface: RetroHwRenderInterfaceVulkan,
    pub(super) callbacks: Box<Callbacks>,
    // 前端创建的协商 surface 由前端持有，生命周期跨越核心的 device 使用期。
    pub(super) negotiation_surface: ash::vk::SurfaceKHR,
    /// 回读槽位（command buffer / fence / staging）。
    pub reader: std::cell::RefCell<crate::vulkan_frame::FrameReader>,
    /// 是否已经创建回读槽位的设备资源。
    reader_ready: std::cell::Cell<bool>,
    pub(super) ahb_pool: std::cell::RefCell<super::ahb::AhbPool>,
    // 已交付给调用方的上一帧。区别于 last_slot（最近提交、可能仍在飞行）。
    delivered_slot: std::cell::Cell<Option<usize>>,
}

// 前端生命周期和回读入口。队列回调只使用接口自带的 handle。
pub struct FrontendSlot(pub Option<Box<VulkanFrontend>>);
unsafe impl Send for FrontendSlot {}
pub(super) static FRONTEND: Mutex<FrontendSlot> = Mutex::new(FrontendSlot(None));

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
    frontend.callbacks.queue.stats()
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

/// 零分配回读：把当前帧 `set_image` 交来的 image 直接单遍转码写入调用方缓冲（如 SHM 槽位）。
pub fn readback_current_into(width: u32, height: u32, dst: &mut [u8]) -> Option<(u32, u32)> {
    let guard = FRONTEND.lock().unwrap();
    let frontend = guard.0.as_ref()?;
    unsafe { frontend.readback_into(width, height, dst) }
}

static AHB_PRESENTATION_READY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 供渲染前端（如 Android EGL OES 管线）通知底层 `AHardwareBuffer` 直通采样已就绪或已卸载。
pub fn set_ahb_presentation_ready(ready: bool) {
    AHB_PRESENTATION_READY.store(ready, std::sync::atomic::Ordering::Release);
}

pub fn ahb_presentation_ready() -> bool {
    AHB_PRESENTATION_READY.load(std::sync::atomic::Ordering::Acquire)
}

/// Android AHardwareBuffer 零拷贝传输：把核心提交的 `VkImage` 在 GPU 内直接复制/重排至 AHB。
/// 若设备未启用 AHB 扩展或格式暂不支持，安全保留 pending image 供调用方回退 CPU staging 回读。
pub fn readback_current_ahb(
    width: u32,
    height: u32,
) -> Option<(
    usize,
    std::sync::Arc<crate::enhance::NativeSurfaceLease>,
    u32,
    u32,
)> {
    #[cfg(target_os = "android")]
    {
        if !ahb_presentation_ready() {
            return None;
        }
        let guard = FRONTEND.lock().ok()?;
        let frontend = guard.0.as_ref()?;
        if !frontend.dev.ahb_supported
            || frontend.ahb_pool.borrow().is_disabled()
            || width == 0
            || height == 0
        {
            return None;
        }
        let _queue = frontend.callbacks.queue.readback();
        let mut img_guard = frontend.callbacks.image.lock().ok()?;
        let img = img_guard.as_ref()?;
        if super::ahb::ahb_copy_strategy(img.format) == super::ahb::AhbCopyKind::Unsupported
            || img.image == ash::vk::Image::null()
        {
            return None;
        }
        let image = img_guard.take()?;
        drop(img_guard);
        let res = unsafe {
            frontend.ahb_pool.borrow_mut().readback_ahb(
                &frontend.dev,
                image.image,
                image.layout,
                image.format,
                width,
                height,
            )
        };
        if let Some(out) = res {
            frontend.delivered_slot.set(None);
            Some(out)
        } else {
            if let Ok(mut back) = frontend.callbacks.image.lock() {
                if back.is_none() {
                    *back = Some(image);
                }
            }
            None
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (width, height);
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReadbackDelivery {
    Written,
    Repeat,
}

/// 调用方保留上次交付的画面时可使用此接口。Repeat 不写 dst，仍须交付当帧音频。
pub fn readback_current_or_repeat(
    width: u32,
    height: u32,
    dst: &mut [u8],
) -> Option<ReadbackDelivery> {
    let guard = FRONTEND.lock().unwrap();
    let frontend = guard.0.as_ref()?;
    unsafe { frontend.readback_impl(width, height, dst, true) }
}

/// 快速探测 + 逐字节比对两帧 RGBA/RGBA8 像素缓冲是否完全一致。
pub fn frames_identical(src: &[u8], previous: &[u8]) -> bool {
    same_pixels(src, previous)
}

/// 先排除场景变化，最终必须逐字节一致才能省去转换和 IPC 拷贝。
fn same_pixels(src: &[u8], previous: &[u8]) -> bool {
    if src.len() != previous.len() {
        return false;
    }
    for i in 1..8 {
        let offset = src.len() / 8 * i;
        let end = (offset + 64).min(src.len());
        if src[offset..end] != previous[offset..end] {
            return false;
        }
    }
    src == previous
}

pub(super) fn build_frontend(dev: VulkanDevice, sync_mask: u32) -> Box<VulkanFrontend> {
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
            set_image: Some(frontend_set_image_cb),
            get_sync_index: Some(frontend_get_sync_index_cb),
            get_sync_index_mask: Some(frontend_get_sync_index_mask_cb),
            set_command_buffers: Some(frontend_set_command_buffers_cb),
            wait_sync_index: Some(frontend_wait_sync_index_cb),
            lock_queue: Some(frontend_lock_queue_cb),
            unlock_queue: Some(frontend_unlock_queue_cb),
            set_signal_semaphore: Some(frontend_set_signal_semaphore_cb),
        },
        callbacks: Box::new(Callbacks::new(sync_mask)),
        negotiation_surface: ash::vk::SurfaceKHR::null(),
        reader: std::cell::RefCell::new(crate::vulkan_frame::FrameReader::new(0)),
        reader_ready: std::cell::Cell::new(false),
        ahb_pool: std::cell::RefCell::new(super::ahb::AhbPool::new()),
        delivered_slot: std::cell::Cell::new(None),
    });
    let handle = std::ptr::from_ref(&*frontend.callbacks).cast_mut().cast();
    LIVE_FRONTEND_HANDLE.store(handle as usize, Ordering::Release);
    frontend.interface.handle = handle;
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
        let count = (self.callbacks.sync_mask.count_ones() as usize).max(1);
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
                mapped_ptr: std::ptr::null_mut(),
                staging_needs_invalidate: false,
                width: 0,
                height: 0,
                format: ash::vk::Format::UNDEFINED,
                in_flight: false,
                has_data: false,
            });
        }
        *self.reader.borrow_mut() = crate::vulkan_frame::FrameReader {
            slots,
            last_slot: None,
        };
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
        let mem_props = self
            .dev
            .instance
            .get_physical_device_memory_properties(self.dev.physical_device);
        let desired_cached_coherent = ash::vk::MemoryPropertyFlags::HOST_VISIBLE
            | ash::vk::MemoryPropertyFlags::HOST_COHERENT
            | ash::vk::MemoryPropertyFlags::HOST_CACHED;
        let desired_cached = ash::vk::MemoryPropertyFlags::HOST_VISIBLE
            | ash::vk::MemoryPropertyFlags::HOST_CACHED;
        let desired_basic = ash::vk::MemoryPropertyFlags::HOST_VISIBLE
            | ash::vk::MemoryPropertyFlags::HOST_COHERENT;
        let desired_visible = ash::vk::MemoryPropertyFlags::HOST_VISIBLE;
        let mut found_cached_coherent = None;
        let mut found_cached = None;
        let mut found_basic = None;
        let mut found_visible = None;
        for i in 0..mem_props.memory_type_count as usize {
            if req.memory_type_bits & (1 << i) == 0 {
                continue;
            }
            let flags = mem_props.memory_types[i].property_flags;
            if flags.contains(desired_cached_coherent) && found_cached_coherent.is_none() {
                found_cached_coherent = Some(i as u32);
                break;
            }
            if flags.contains(desired_cached) && found_cached.is_none() {
                found_cached = Some(i as u32);
            }
            if flags.contains(desired_basic) && found_basic.is_none() {
                found_basic = Some(i as u32);
            }
            if flags.contains(desired_visible) && found_visible.is_none() {
                found_visible = Some(i as u32);
            }
        }
        let (mem_index, needs_invalidate) = if let Some(i) = found_cached_coherent {
            (i, false)
        } else if let Some(i) = found_cached {
            (i, true)
        } else if let Some(i) = found_basic {
            (i, false)
        } else if let Some(i) = found_visible {
            (i, true)
        } else {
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
        // 持久映射整块 staging memory，避免每帧重复 vkMapMemory/vkUnmapMemory 系统开销。
        let mapped_ptr = device
            .map_memory(memory, 0, ash::vk::WHOLE_SIZE, ash::vk::MemoryMapFlags::empty())
            .map(|p| p.cast::<u8>())
            .unwrap_or(std::ptr::null_mut());
        let mut reader = self.reader.borrow_mut();
        // 调用方已等待旧槽位的 fence。容量取缓冲区的逻辑长度，不能用对齐后的分配大小。
        let slot = &mut reader.slots[slot_index];
        if !slot.mapped_ptr.is_null() && slot.staging_memory != ash::vk::DeviceMemory::null() {
            device.unmap_memory(slot.staging_memory);
            slot.mapped_ptr = std::ptr::null_mut();
        }
        if slot.staging_buffer != ash::vk::Buffer::null() {
            device.destroy_buffer(slot.staging_buffer, None);
            device.free_memory(slot.staging_memory, None);
        }
        slot.staging_buffer = buffer;
        slot.staging_memory = memory;
        slot.staging_size = need;
        slot.mapped_ptr = mapped_ptr;
        slot.staging_needs_invalidate = needs_invalidate;
    }

    /// 阶段 3：把核心最近一次 set_image 的图像读回为 RGBA。
    ///
    /// 返回 None 表示没有可读回的 image 或读回失败（失败只记日志）。
    pub unsafe fn readback(
        &self,
        width: u32,
        height: u32,
    ) -> Option<crate::vulkan_frame::ReadbackFrame> {
        let need = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if need == 0 {
            return None;
        }
        let mut rgba = vec![0u8; need];
        let (w, h) = self.readback_into(width, height, &mut rgba)?;
        Some(crate::vulkan_frame::ReadbackFrame {
            width: w,
            height: h,
            rgba,
        })
    }

    /// 零分配单遍回读：直接把 GPU staging 图像转换写入 `dst[..width*height*4]`。
    pub unsafe fn readback_into(
        &self,
        width: u32,
        height: u32,
        dst: &mut [u8],
    ) -> Option<(u32, u32)> {
        self.readback_impl(width, height, dst, false)?;
        Some((width, height))
    }

    unsafe fn readback_impl(
        &self,
        width: u32,
        height: u32,
        dst: &mut [u8],
        detect_repeat: bool,
    ) -> Option<ReadbackDelivery> {
        // 任何失败或普通回读都会中断重复帧链。
        let previous = self.delivered_slot.take();
        if width == 0 || height == 0 {
            return None;
        }
        let need = (width as u64).checked_mul(height as u64)?.checked_mul(4)?;
        let need_usize = usize::try_from(need).ok()?;
        if dst.len() < need_usize {
            return None;
        }
        // 在取出 pending image 之前先获取队列锁，防止核心线程（如 Citra VulkanPresent）
        // 在分辨率切换重建 swapchain 时并发销毁 raw_image，导致 cmd_copy_image_to_buffer UAF。
        let queue = self.callbacks.queue.readback();
        let image = self.callbacks.image.lock().ok()?.take()?;
        self.ensure_reader_ready();
        let count = self.reader.borrow().slots.len();
        let slot_index = (self.callbacks.sync_index.load(Ordering::Acquire) as usize)
            .checked_rem(count)?;
        if reader_slot_in_flight(&self.reader, slot_index) {
            let fence = self.reader.borrow().slots[slot_index].fence;
            self.dev
                .device
                .wait_for_fences(&[fence], true, u64::MAX)
                .ok()?;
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
        if staging == ash::vk::Buffer::null()
            || cb == ash::vk::CommandBuffer::null()
            || fence == ash::vk::Fence::null()
        {
            return None;
        }
        device.reset_fences(&[fence]).ok()?;
        device
            .reset_command_pool(pool, ash::vk::CommandPoolResetFlags::empty())
            .ok()?;
        let begin = ash::vk::CommandBufferBeginInfo {
            flags: ash::vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT,
            ..Default::default()
        };
        if device.begin_command_buffer(cb, &begin).is_err() {
            return None;
        }

        let core_access = ash::vk::AccessFlags::MEMORY_READ
            | ash::vk::AccessFlags::MEMORY_WRITE
            | ash::vk::AccessFlags::SHADER_READ
            | ash::vk::AccessFlags::COLOR_ATTACHMENT_WRITE
            | ash::vk::AccessFlags::TRANSFER_WRITE;
        // 1) image layout → TRANSFER_SRC_OPTIMAL
        let barrier_src = ash::vk::ImageMemoryBarrier {
            s_type: ash::vk::StructureType::IMAGE_MEMORY_BARRIER,
            src_access_mask: core_access,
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
            image_extent: ash::vk::Extent3D {
                width,
                height,
                depth: 1,
            },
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
            dst_access_mask: core_access,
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
        // 共享队列（所有 context negotiation 核心）内由队列 FIFO 顺序与上方 ALL_COMMANDS→TRANSFER
        // barrier 保证可见性，跳过多余的 vkQueueWaitIdle 以消除每帧双重 CPU↔GPU 同步空泡；
        // 仅当回读位于独立队列时才需先等渲染队列排空并跨等复制完成。
        let shared_queue = self.dev.queue == self.dev.readback_queue;
        if !shared_queue {
            if let Err(e) = device.queue_wait_idle(self.dev.queue) {
                eprintln!("[vulkan] queue_wait_idle before readback failed: {e:?}");
                return None;
            }
        }
        if let Err(e) = device.queue_submit(self.dev.readback_queue, &[submit], fence) {
            eprintln!("[vulkan] queue_submit readback failed: {e:?}");
            return None;
        }
        let read_slot = {
            let mut reader = self.reader.borrow_mut();
            let prev = reader.last_slot;
            {
                let cur = &mut reader.slots[slot_index];
                cur.in_flight = true;
                cur.has_data = true;
                cur.width = width;
                cur.height = height;
                cur.format = format;
            }
            reader.last_slot = Some(slot_index);
            // 共享队列且拥有 ≥2 个独立回读槽位时启用 1 帧异步流水线：本帧提交拷贝后
            // 立即回收上一帧已在 GPU 并行完成的槽位，消除每帧同步 wait_for_fences 的 CPU↔GPU 串行空泡。
            // 首帧或分辨率变化时同步等待当前槽位，保证首帧与切换即时可见。
            if shared_queue && count >= 2 {
                match prev {
                    Some(p)
                        if p != slot_index
                            && reader.slots[p].has_data
                            && reader.slots[p].width == width
                            && reader.slots[p].height == height =>
                    {
                        p
                    }
                    _ => slot_index,
                }
            } else {
                slot_index
            }
        };
        let (read_fence, read_in_flight, read_memory, read_mapped_ptr, read_format, read_needs_invalidate) = {
            let reader = self.reader.borrow();
            let s = &reader.slots[read_slot];
            (
                s.fence,
                s.in_flight,
                s.staging_memory,
                s.mapped_ptr,
                s.format,
                s.staging_needs_invalidate,
            )
        };
        let separate_queue = (!shared_queue).then_some(queue);
        if read_in_flight {
            let completed = device.wait_for_fences(&[read_fence], true, u64::MAX);
            drop(separate_queue);
            if let Err(e) = completed {
                eprintln!("[vulkan] readback fence failed: {e:?}");
                return None;
            }
            self.reader.borrow_mut().slots[read_slot].in_flight = false;
        } else {
            drop(separate_queue);
        }
        if read_needs_invalidate {
            let _ = device.invalidate_mapped_memory_ranges(&[ash::vk::MappedMemoryRange {
                memory: read_memory,
                offset: 0,
                size: ash::vk::WHOLE_SIZE,
                ..Default::default()
            }]);
        }

        // 4) 单遍读 staging memory（优先持久映射 + HOST_CACHED）并直接转码写入目标缓冲
        let read_is_a2b10 = read_format == ash::vk::Format::A2B10G10R10_UNORM_PACK32;
        let read_bgra = if read_is_a2b10 {
            false
        } else {
            crate::vulkan_frame::format_layout(read_format)
                .map(|(_, b)| b)
                .unwrap_or(bgra)
        };
        let (src_ptr, temp_mapped) = if !read_mapped_ptr.is_null() {
            (read_mapped_ptr as *const u8, false)
        } else {
            let p = device
                .map_memory(read_memory, 0, need, ash::vk::MemoryMapFlags::empty())
                .ok()?;
            (p as *const u8, true)
        };
        let src = std::slice::from_raw_parts(src_ptr, need_usize);
        if detect_repeat && !temp_mapped {
            self.delivered_slot.set(Some(read_slot));
            if let Some(index) = previous.filter(|&i| i != slot_index && i != read_slot) {
                let reader = self.reader.borrow();
                let old = &reader.slots[index];
                // 前端锁覆盖整个回读。旧槽既不是本次 GPU 写入目标，也没有未完成的提交。
                // 仅使用已完成、尺寸和格式均匹配的持久映射，不跨调用保留裸指针。
                if old.has_data && !old.in_flight && !old.mapped_ptr.is_null()
                    && old.width == width && old.height == height
                    && old.format == read_format && old.staging_size >= need
                {
                    let bytes = std::slice::from_raw_parts(old.mapped_ptr, need_usize);
                    if same_pixels(src, bytes) {
                        return Some(ReadbackDelivery::Repeat);
                    }
                }
            }
        }
        let out = &mut dst[..need_usize];
        if read_is_a2b10 {
            crate::vulkan_frame::copy_a2b10g10r10_to_rgba_opaque(src, out);
        } else if read_bgra {
            crate::vulkan_frame::copy_bgra_to_rgba_opaque(src, out);
        } else {
            crate::vulkan_frame::copy_rgba_opaque(src, out);
        }
        if temp_mapped {
            device.unmap_memory(read_memory);
        }
        Some(ReadbackDelivery::Written)
    }
}

fn reader_slot_in_flight(
    reader: &std::cell::RefCell<crate::vulkan_frame::FrameReader>,
    index: usize,
) -> bool {
    reader
        .borrow()
        .slots
        .get(index)
        .map(|s| s.in_flight)
        .unwrap_or(false)
}

impl Drop for VulkanFrontend {
    fn drop(&mut self) {
        // 核心卸载并停止回调后才进入 Drop，等最后一次提交结束再释放资源。
        let _queue = self.callbacks.queue.readback();
        clear_live_frontend_handle(self.interface.handle as usize);
        unsafe {
            let _ = self.dev.device.device_wait_idle();
        }
        // validation 层会报「vkDestroyDevice: N leaked objects」——先释放回读
        // 槽位（command pool / fence / staging buffer+memory）再销毁 device。
        let device = &self.dev.device;
        for slot in self.reader.borrow().slots.iter() {
            unsafe {
                if !slot.mapped_ptr.is_null() && slot.staging_memory != ash::vk::DeviceMemory::null()
                {
                    device.unmap_memory(slot.staging_memory);
                }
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
        unsafe {
            self.ahb_pool.borrow_mut().destroy(&self.dev.device);
        }
        unsafe { self.dev.device.destroy_device(None) };
        unsafe {
            destroy_negotiation_surface(
                &self.dev.entry,
                &self.dev.instance,
                self.negotiation_surface,
            );
            self.dev.instance.destroy_instance(None);
        }
    }
}

#[test]
fn repeated_pixels_require_full_equality_even_outside_probes() {
    let pixels = vec![17; 4096];
    let mut other = pixels.clone();
    assert!(same_pixels(&pixels, &other));
    assert!(!same_pixels(&pixels, &other[..4092]));
    for offset in [0, 512, 1783, 4095] {
        other[offset] ^= 1;
        assert!(!same_pixels(&pixels, &other));
        other[offset] ^= 1;
    }
}
