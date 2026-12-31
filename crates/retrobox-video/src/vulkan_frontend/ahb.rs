//! Android Vulkan `AHardwareBuffer` (AHB) 零拷贝帧环（4 槽位 GPU→GPU 直转）。
//!
//! 职责：
//! 1. 在支持 `VK_ANDROID_external_memory_android_hardware_buffer` 的设备上，按需通过 `libandroid.so`
//!    分配 `AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM`（`GPU_SAMPLED_IMAGE | GPU_FRAMEBUFFER`）并导入 Vulkan；
//! 2. 每帧直接在 GPU 内执行 `vkCmdCopyImage`（RGBA8）或 `vkCmdBlitImage`（BGRA8 / A2B10G10R10），
//!    彻底省去 CPU staging 回读、NEON 像素转码及 OpenGL ES `glTexSubImage2D` 纹理二次上传；
//! 3. 通过 `Arc<NativeSurfaceLease>`（内部调用 `AHardwareBuffer_acquire` / `release`）配合 4 槽位
//!    `Weak` 忙闲跟踪，保证 UI / GLES 仍在采样某槽位时绝不会被 Vulkan 生产端覆写。

use ash::vk;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) enum AhbCopyKind {
    Copy,
    Blit,
    Unsupported,
}

/// 根据源 `VkImage` 的像素格式选择 GPU->AHB 传输方式：
/// - `R8G8B8A8_UNORM | R8G8B8A8_SRGB`：同布局兼容性类直接 `vkCmdCopyImage`（零色域/Gamma 畸变）；
/// - `B8G8R8A8_UNORM | A2B10G10R10_UNORM_PACK32`：同线性 UNORM 用 `vkCmdBlitImage` GPU 硬件重排；
/// - 其余格式（如 `B8G8R8A8_SRGB` 等）安全回退到 CPU staging 路径。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn ahb_copy_strategy(format: vk::Format) -> AhbCopyKind {
    match format {
        vk::Format::R8G8B8A8_UNORM | vk::Format::R8G8B8A8_SRGB => AhbCopyKind::Copy,
        vk::Format::B8G8R8A8_UNORM | vk::Format::A2B10G10R10_UNORM_PACK32 => AhbCopyKind::Blit,
        _ => AhbCopyKind::Unsupported,
    }
}

/// 选取可用（无存活租约）的 AHB 环槽位；全部在用时返回 `None` 触发安全回退。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn select_free_slot_index(busy: &[bool], start_from: usize) -> Option<usize> {
    if busy.is_empty() {
        return None;
    }
    let len = busy.len();
    for step in 0..len {
        let idx = (start_from + step) % len;
        if !busy[idx] {
            return Some(idx);
        }
    }
    None
}

/// Android NDK `AHardwareBuffer_Desc` C ABI 镜像（API 26+）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) struct AHardwareBufferDesc {
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub format: u32,
    pub usage: u64,
    pub stride: u32,
    pub rfu0: u32,
    pub rfu1: u64,
}

#[cfg(target_os = "android")]
mod imp {
    use super::*;
    use crate::enhance::NativeSurfaceLease;
    use crate::vulkan_frontend::VulkanDevice;
    use std::ffi::c_void;
    use std::sync::{Arc, OnceLock, Weak};

    const AHB_FORMAT_R8G8B8A8_UNORM: u32 = 1;
    const AHB_USAGE_GPU_SAMPLED_IMAGE: u64 = 1 << 8;
    const AHB_USAGE_GPU_FRAMEBUFFER: u64 = 1 << 9;
    const AHB_SLOT_COUNT: usize = 4;

    #[derive(Clone, Copy)]
    struct AhbApi {
        allocate: unsafe extern "C" fn(*const AHardwareBufferDesc, *mut *mut c_void) -> i32,
        acquire: unsafe extern "C" fn(*mut c_void),
        release: unsafe extern "C" fn(*mut c_void),
    }

    static AHB_API: OnceLock<Option<AhbApi>> = OnceLock::new();

    fn load_ahb_api() -> Option<AhbApi> {
        *AHB_API.get_or_init(|| unsafe {
            let lib = libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if lib.is_null() {
                return None;
            }
            macro_rules! sym {
                ($name:expr) => {{
                    let p = libc::dlsym(lib, $name.as_ptr());
                    if p.is_null() {
                        return None;
                    }
                    std::mem::transmute(p)
                }};
            }
            Some(AhbApi {
                allocate: sym!(c"AHardwareBuffer_allocate"),
                acquire: sym!(c"AHardwareBuffer_acquire"),
                release: sym!(c"AHardwareBuffer_release"),
            })
        })
    }

    unsafe extern "C" fn ahb_release_raw(raw_ptr: usize) {
        if raw_ptr != 0 {
            if let Some(api) = load_ahb_api() {
                (api.release)(raw_ptr as *mut c_void);
            }
        }
    }

    struct AhbSlot {
        ahb_ptr: *mut c_void,
        width: u32,
        height: u32,
        image: vk::Image,
        memory: vk::DeviceMemory,
        command_pool: vk::CommandPool,
        command_buffer: vk::CommandBuffer,
        fence: vk::Fence,
        active_lease: Option<Weak<NativeSurfaceLease>>,
    }

    impl AhbSlot {
        fn empty() -> Self {
            Self {
                ahb_ptr: std::ptr::null_mut(),
                width: 0,
                height: 0,
                image: vk::Image::null(),
                memory: vk::DeviceMemory::null(),
                command_pool: vk::CommandPool::null(),
                command_buffer: vk::CommandBuffer::null(),
                fence: vk::Fence::null(),
                active_lease: None,
            }
        }

        fn is_busy(&self) -> bool {
            self.active_lease
                .as_ref()
                .is_some_and(|w| w.strong_count() > 0)
        }

        unsafe fn destroy_image_and_ahb(&mut self, device: &ash::Device) {
            if self.image != vk::Image::null() {
                device.destroy_image(self.image, None);
                self.image = vk::Image::null();
            }
            if self.memory != vk::DeviceMemory::null() {
                device.free_memory(self.memory, None);
                self.memory = vk::DeviceMemory::null();
            }
            if !self.ahb_ptr.is_null() {
                if let Some(api) = load_ahb_api() {
                    (api.release)(self.ahb_ptr);
                }
                self.ahb_ptr = std::ptr::null_mut();
            }
            self.width = 0;
            self.height = 0;
        }

        unsafe fn destroy_all(&mut self, device: &ash::Device) {
            self.destroy_image_and_ahb(device);
            if self.fence != vk::Fence::null() {
                device.destroy_fence(self.fence, None);
                self.fence = vk::Fence::null();
            }
            if self.command_pool != vk::CommandPool::null() {
                device.destroy_command_pool(self.command_pool, None);
                self.command_pool = vk::CommandPool::null();
            }
            self.command_buffer = vk::CommandBuffer::null();
            self.active_lease = None;
        }
    }

    fn find_memory_type_for_bits(
        instance: &ash::Instance,
        physical_device: vk::PhysicalDevice,
        type_bits: u32,
        required: vk::MemoryPropertyFlags,
    ) -> Option<u32> {
        let mem_props = unsafe { instance.get_physical_device_memory_properties(physical_device) };
        for i in 0..mem_props.memory_type_count {
            let bit = 1u32 << i;
            if (type_bits & bit) != 0
                && mem_props.memory_types[i as usize]
                    .property_flags
                    .contains(required)
            {
                return Some(i);
            }
        }
        None
    }

    pub(crate) struct AhbPool {
        slots: Vec<AhbSlot>,
        next_idx: usize,
        disabled: bool,
        logged_active: bool,
    }

    impl AhbPool {
        pub(crate) fn new() -> Self {
            Self {
                slots: Vec::new(),
                next_idx: 0,
                disabled: false,
                logged_active: false,
            }
        }

        pub(crate) fn is_disabled(&self) -> bool {
            self.disabled
        }

        unsafe fn ensure_slot_resources(
            &mut self,
            slot_idx: usize,
            dev: &VulkanDevice,
            width: u32,
            height: u32,
        ) -> bool {
            let Some(api) = load_ahb_api() else {
                self.disabled = true;
                return false;
            };
            let slot = &mut self.slots[slot_idx];
            if slot.command_pool == vk::CommandPool::null() {
                let Ok(pool) = dev.device.create_command_pool(
                    &vk::CommandPoolCreateInfo {
                        queue_family_index: dev.queue_family_index,
                        flags: vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER,
                        ..Default::default()
                    },
                    None,
                ) else {
                    return false;
                };
                let Ok(cbs) = dev.device.allocate_command_buffers(&vk::CommandBufferAllocateInfo {
                    command_pool: pool,
                    level: vk::CommandBufferLevel::PRIMARY,
                    command_buffer_count: 1,
                    ..Default::default()
                }) else {
                    dev.device.destroy_command_pool(pool, None);
                    return false;
                };
                let Ok(fence) = dev.device.create_fence(&vk::FenceCreateInfo::default(), None)
                else {
                    dev.device.destroy_command_pool(pool, None);
                    return false;
                };
                slot.command_pool = pool;
                slot.command_buffer = cbs[0];
                slot.fence = fence;
            }

            if !slot.ahb_ptr.is_null() && slot.width == width && slot.height == height {
                return true;
            }
            slot.destroy_image_and_ahb(&dev.device);

            let desc = AHardwareBufferDesc {
                width,
                height,
                layers: 1,
                format: AHB_FORMAT_R8G8B8A8_UNORM,
                usage: AHB_USAGE_GPU_SAMPLED_IMAGE | AHB_USAGE_GPU_FRAMEBUFFER,
                stride: 0,
                rfu0: 0,
                rfu1: 0,
            };
            let mut ahb_ptr: *mut c_void = std::ptr::null_mut();
            if (api.allocate)(&desc, &mut ahb_ptr) != 0 || ahb_ptr.is_null() {
                return false;
            }

            let ahb_ext =
                ash::android::external_memory_android_hardware_buffer::Device::new(&dev.instance, &dev.device);
            let mut ahb_props = vk::AndroidHardwareBufferPropertiesANDROID::default();
            if (ahb_ext.fp().get_android_hardware_buffer_properties_android)(
                dev.device.handle(),
                ahb_ptr.cast(),
                &mut ahb_props,
            ) != vk::Result::SUCCESS
            {
                (api.release)(ahb_ptr);
                return false;
            }

            let mut ext_img_info = vk::ExternalMemoryImageCreateInfo {
                handle_types: vk::ExternalMemoryHandleTypeFlags::ANDROID_HARDWARE_BUFFER_ANDROID,
                ..Default::default()
            };
            let img_ci = vk::ImageCreateInfo {
                p_next: std::ptr::from_ref(&mut ext_img_info).cast(),
                image_type: vk::ImageType::TYPE_2D,
                format: vk::Format::R8G8B8A8_UNORM,
                extent: vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                },
                mip_levels: 1,
                array_layers: 1,
                samples: vk::SampleCountFlags::TYPE_1,
                tiling: vk::ImageTiling::OPTIMAL,
                usage: vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::SAMPLED,
                sharing_mode: vk::SharingMode::EXCLUSIVE,
                initial_layout: vk::ImageLayout::UNDEFINED,
                ..Default::default()
            };
            let Ok(vk_img) = dev.device.create_image(&img_ci, None) else {
                (api.release)(ahb_ptr);
                return false;
            };

            let reqs = dev.device.get_image_memory_requirements(vk_img);
            let type_bits = reqs.memory_type_bits & ahb_props.memory_type_bits;
            let mem_idx = find_memory_type_for_bits(
                &dev.instance,
                dev.physical_device,
                if type_bits != 0 {
                    type_bits
                } else {
                    ahb_props.memory_type_bits
                },
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )
            .or_else(|| {
                find_memory_type_for_bits(
                    &dev.instance,
                    dev.physical_device,
                    ahb_props.memory_type_bits,
                    vk::MemoryPropertyFlags::empty(),
                )
            });
            let Some(mem_type_index) = mem_idx else {
                dev.device.destroy_image(vk_img, None);
                (api.release)(ahb_ptr);
                return false;
            };

            let import_info = vk::ImportAndroidHardwareBufferInfoANDROID {
                buffer: ahb_ptr.cast(),
                ..Default::default()
            };
            let mut dedicated_info = vk::MemoryDedicatedAllocateInfo {
                p_next: std::ptr::from_ref(&import_info).cast(),
                image: vk_img,
                ..Default::default()
            };
            let alloc_info = vk::MemoryAllocateInfo {
                p_next: std::ptr::from_ref(&mut dedicated_info).cast(),
                allocation_size: ahb_props.allocation_size.max(reqs.size),
                memory_type_index: mem_type_index,
                ..Default::default()
            };
            let Ok(vk_mem) = dev.device.allocate_memory(&alloc_info, None) else {
                dev.device.destroy_image(vk_img, None);
                (api.release)(ahb_ptr);
                return false;
            };
            if dev.device.bind_image_memory(vk_img, vk_mem, 0).is_err() {
                dev.device.destroy_image(vk_img, None);
                dev.device.free_memory(vk_mem, None);
                (api.release)(ahb_ptr);
                return false;
            }

            slot.ahb_ptr = ahb_ptr;
            slot.width = width;
            slot.height = height;
            slot.image = vk_img;
            slot.memory = vk_mem;
            true
        }

        pub(crate) unsafe fn readback_ahb(
            &mut self,
            dev: &VulkanDevice,
            raw_image: vk::Image,
            image_layout: vk::ImageLayout,
            format: vk::Format,
            width: u32,
            height: u32,
        ) -> Option<(usize, Arc<NativeSurfaceLease>, u32, u32)> {
            if self.disabled || !dev.ahb_supported || width == 0 || height == 0 {
                return None;
            }
            let copy_kind = ahb_copy_strategy(format);
            if copy_kind == AhbCopyKind::Unsupported || raw_image == vk::Image::null() {
                return None;
            }
            if self.slots.is_empty() {
                self.slots.resize_with(AHB_SLOT_COUNT, AhbSlot::empty);
            }
            let busy: Vec<bool> = self.slots.iter().map(AhbSlot::is_busy).collect();
            let slot_idx = select_free_slot_index(&busy, self.next_idx)?;
            if !self.ensure_slot_resources(slot_idx, dev, width, height) {
                self.disabled = true;
                eprintln!("[vulkan] AHardwareBuffer slot allocation failed; falling back to staging readback");
                return None;
            }
            if !self.logged_active {
                self.logged_active = true;
                println!(
                    "RetroBox Vulkan AHB zero-copy active {width}x{height} format={format:?} mode={copy_kind:?}"
                );
            }
            self.next_idx = (slot_idx + 1) % self.slots.len();

            let device = &dev.device;
            let (pool, cb, fence, dst_img, ahb_ptr) = {
                let s = &self.slots[slot_idx];
                (s.command_pool, s.command_buffer, s.fence, s.image, s.ahb_ptr)
            };
            if device.reset_fences(&[fence]).is_err()
                || device
                    .reset_command_pool(pool, vk::CommandPoolResetFlags::empty())
                    .is_err()
            {
                return None;
            }
            let begin = vk::CommandBufferBeginInfo {
                flags: vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT,
                ..Default::default()
            };
            if device.begin_command_buffer(cb, &begin).is_err() {
                return None;
            }

            let core_access = vk::AccessFlags::MEMORY_READ
                | vk::AccessFlags::MEMORY_WRITE
                | vk::AccessFlags::SHADER_READ
                | vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                | vk::AccessFlags::TRANSFER_WRITE;
            let range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            let src_to_xfer = vk::ImageMemoryBarrier {
                src_access_mask: core_access,
                dst_access_mask: vk::AccessFlags::TRANSFER_READ,
                old_layout: image_layout,
                new_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                src_queue_family_index: dev.queue_family_index,
                dst_queue_family_index: dev.queue_family_index,
                image: raw_image,
                subresource_range: range,
                ..Default::default()
            };
            let dst_to_xfer = vk::ImageMemoryBarrier {
                src_access_mask: vk::AccessFlags::empty(),
                dst_access_mask: vk::AccessFlags::TRANSFER_WRITE,
                old_layout: vk::ImageLayout::UNDEFINED,
                new_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                image: dst_img,
                subresource_range: range,
                ..Default::default()
            };
            device.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[src_to_xfer, dst_to_xfer],
            );

            match copy_kind {
                AhbCopyKind::Copy => {
                    let region = vk::ImageCopy {
                        src_subresource: vk::ImageSubresourceLayers {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            mip_level: 0,
                            base_array_layer: 0,
                            layer_count: 1,
                        },
                        src_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                        dst_subresource: vk::ImageSubresourceLayers {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            mip_level: 0,
                            base_array_layer: 0,
                            layer_count: 1,
                        },
                        dst_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                        extent: vk::Extent3D {
                            width,
                            height,
                            depth: 1,
                        },
                    };
                    device.cmd_copy_image(
                        cb,
                        raw_image,
                        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        dst_img,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        &[region],
                    );
                }
                AhbCopyKind::Blit => {
                    let w_i32 = i32::try_from(width).ok()?;
                    let h_i32 = i32::try_from(height).ok()?;
                    let region = vk::ImageBlit {
                        src_subresource: vk::ImageSubresourceLayers {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            mip_level: 0,
                            base_array_layer: 0,
                            layer_count: 1,
                        },
                        src_offsets: [
                            vk::Offset3D { x: 0, y: 0, z: 0 },
                            vk::Offset3D {
                                x: w_i32,
                                y: h_i32,
                                z: 1,
                            },
                        ],
                        dst_subresource: vk::ImageSubresourceLayers {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            mip_level: 0,
                            base_array_layer: 0,
                            layer_count: 1,
                        },
                        dst_offsets: [
                            vk::Offset3D { x: 0, y: 0, z: 0 },
                            vk::Offset3D {
                                x: w_i32,
                                y: h_i32,
                                z: 1,
                            },
                        ],
                    };
                    device.cmd_blit_image(
                        cb,
                        raw_image,
                        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        dst_img,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        &[region],
                        vk::Filter::NEAREST,
                    );
                }
                AhbCopyKind::Unsupported => return None,
            }

            let src_restore = vk::ImageMemoryBarrier {
                old_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                new_layout: image_layout,
                src_access_mask: vk::AccessFlags::TRANSFER_READ,
                dst_access_mask: core_access,
                ..src_to_xfer
            };
            let ext_queue = if dev.foreign_queue_supported {
                vk::QUEUE_FAMILY_FOREIGN_EXT
            } else {
                vk::QUEUE_FAMILY_EXTERNAL
            };
            let dst_release = vk::ImageMemoryBarrier {
                src_access_mask: vk::AccessFlags::TRANSFER_WRITE,
                dst_access_mask: vk::AccessFlags::empty(),
                old_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                new_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                src_queue_family_index: dev.queue_family_index,
                dst_queue_family_index: ext_queue,
                image: dst_img,
                subresource_range: range,
                ..Default::default()
            };
            device.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[src_restore, dst_release],
            );
            if device.end_command_buffer(cb).is_err() {
                return None;
            }
            if dev.queue != dev.readback_queue {
                let _ = device.queue_wait_idle(dev.queue);
            }
            let submit = vk::SubmitInfo {
                command_buffer_count: 1,
                p_command_buffers: &cb,
                ..Default::default()
            };
            if device.queue_submit(dev.readback_queue, &[submit], fence).is_err() {
                return None;
            }
            if device.wait_for_fences(&[fence], true, u64::MAX).is_err() {
                return None;
            }

            let api = load_ahb_api()?;
            (api.acquire)(ahb_ptr);
            let lease = Arc::new(NativeSurfaceLease::new(ahb_ptr as usize, ahb_release_raw));
            self.slots[slot_idx].active_lease = Some(Arc::downgrade(&lease));
            Some((ahb_ptr as usize, lease, width, height))
        }

        pub(crate) unsafe fn destroy(&mut self, device: &ash::Device) {
            for slot in &mut self.slots {
                slot.destroy_all(device);
            }
            self.slots.clear();
        }
    }
}

#[cfg(not(target_os = "android"))]
mod imp {
    pub(crate) struct AhbPool;
    impl AhbPool {
        pub(crate) fn new() -> Self {
            Self
        }
        pub(crate) unsafe fn destroy(&mut self, _device: &ash::Device) {}
    }
}

pub(crate) use imp::AhbPool;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ahb_copy_strategy_classifies_formats_without_gamma_distortion() {
        assert_eq!(ahb_copy_strategy(vk::Format::R8G8B8A8_UNORM), AhbCopyKind::Copy);
        assert_eq!(ahb_copy_strategy(vk::Format::R8G8B8A8_SRGB), AhbCopyKind::Copy);
        assert_eq!(ahb_copy_strategy(vk::Format::B8G8R8A8_UNORM), AhbCopyKind::Blit);
        assert_eq!(
            ahb_copy_strategy(vk::Format::A2B10G10R10_UNORM_PACK32),
            AhbCopyKind::Blit
        );
        assert_eq!(
            ahb_copy_strategy(vk::Format::B8G8R8A8_SRGB),
            AhbCopyKind::Unsupported
        );
    }

    #[test]
    fn select_free_slot_index_skips_pinned_leases() {
        assert_eq!(select_free_slot_index(&[false, false, false, false], 2), Some(2));
        assert_eq!(select_free_slot_index(&[false, true, true, false], 1), Some(3));
        assert_eq!(select_free_slot_index(&[true, true, true, true], 0), None);
        assert_eq!(select_free_slot_index(&[], 0), None);
    }

    #[test]
    fn ahb_desc_matches_android_ndk_abi_layout() {
        assert_eq!(std::mem::size_of::<AHardwareBufferDesc>(), 40);
        assert_eq!(std::mem::align_of::<AHardwareBufferDesc>(), 8);
    }
}
