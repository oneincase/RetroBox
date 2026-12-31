//! 统一 Vulkan 前端后端的生命周期（计划 §5.1）。
//!
//! 拆分结构：
//! - `instance`: loader 探测、VkInstance 构建与物理设备枚举；
//! - `device`: logical device 与渲染/回读队列选择；
//! - `queue_lock`: libretro Vulkan 队列票号门控与 C ABI 回调；
//! - `negotiation`: v1/v2 context negotiation 与 headless Metal surface 协商；
//! - `readback`: 全局前端槽位、回读命令缓冲分配与 GPU→CPU 图像回读。

pub(crate) mod ahb;
mod device;
mod instance;
mod negotiation;
mod queue_lock;
mod readback;

pub use device::{create_device, is_software_adapter, is_software_device_summary, VulkanDevice};
pub use instance::{
    log_probe, probe, startup_probe, vulkan_compute_usable, vulkan_hardware_usable,
    vulkan_push_descriptor_usable, vulkan_usable, DeviceInfo, FrontendError, Probe,
};
pub use negotiation::new_with_negotiation;
pub use queue_lock::QueueStats;
pub use readback::{
    advance_sync_index, ahb_presentation_ready, frames_identical, install, installed_device_name,
    interface_pointer, queue_stats, readback_current, readback_current_ahb, readback_current_into,
    readback_current_or_repeat, set_ahb_presentation_ready, take_frontend, vulkan_available,
    FrontendSlot, ReadbackDelivery, VulkanFrontend,
};

#[cfg(test)]
mod tests {
    use super::instance::fmt_version;
    use super::queue_lock::{lock_queue_cb, set_image_cb, unlock_queue_cb, Callbacks};
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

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
        let (next, serving, stats) = callbacks.queue.snapshot_counts();
        assert_eq!(serving, next);
        assert_eq!(stats.core_locks, u64::from(ROUNDS) * 3);
        assert_eq!(stats.readback_locks, u64::from(ROUNDS));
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
        let (next, serving, _) = callbacks.queue.snapshot_counts();
        assert_eq!(next, serving);

        // PPSSPP may publish an image while its submission lock is still held.
        let image = crate::vulkan_context::RetroVulkanImage {
            image_view: ash::vk::ImageView::null(),
            image_layout: ash::vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            create_info: ash::vk::ImageViewCreateInfo::default()
                .format(ash::vk::Format::R8G8B8A8_UNORM),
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
    fn ranks_discrete_above_integrated_and_software_adapters() {
        use ash::vk::PhysicalDeviceType as Ty;
        let discrete = device::score_physical_device(Ty::DISCRETE_GPU, "NVIDIA GeForce RTX 4070");
        let integrated = device::score_physical_device(Ty::INTEGRATED_GPU, "AMD Radeon Graphics");
        let vgpu = device::score_physical_device(Ty::VIRTUAL_GPU, "Virgl");
        let cpu = device::score_physical_device(Ty::CPU, "llvmpipe");
        let disguised_sw = device::score_physical_device(Ty::OTHER, "Lavapipe LLVM");
        assert!(discrete > integrated);
        assert!(integrated > vgpu);
        assert!(vgpu > cpu);
        assert_eq!(cpu, disguised_sw);

        let p_hw = Probe {
            loader_path: "test".into(),
            instance_api_version: "1.3.0".into(),
            enabled_instance_extensions: vec![],
            devices: vec![
                DeviceInfo {
                    name: "llvmpipe (LLVM 18)".into(),
                    vendor_id: 0x10005,
                    device_id: 0,
                    device_type: "CPU".into(),
                    api_version: "1.3.0".into(),
                    driver_version: 1,
                    graphics_queue_family: Some(0),
                    supports_compute: true,
                    supports_transfer: true,
                    supports_push_descriptor: true,
                },
                DeviceInfo {
                    name: "AMD Radeon RX 7800 XT".into(),
                    vendor_id: 0x1002,
                    device_id: 0x747e,
                    device_type: "DISCRETE_GPU".into(),
                    api_version: "1.3.0".into(),
                    driver_version: 1,
                    graphics_queue_family: Some(0),
                    supports_compute: true,
                    supports_transfer: true,
                    supports_push_descriptor: true,
                },
            ],
        };
        assert!(p_hw.has_hardware_device());
        assert!(p_hw.has_compute_hardware_device());
        assert!(p_hw.has_push_descriptor_hardware_device());
        let p_no_compute = Probe {
            devices: vec![DeviceInfo {
                supports_compute: false,
                supports_push_descriptor: false,
                ..p_hw.devices[1].clone()
            }],
            ..p_hw.clone()
        };
        assert!(p_no_compute.has_hardware_device());
        assert!(!p_no_compute.has_compute_hardware_device());
        assert!(!p_no_compute.has_push_descriptor_hardware_device());
        let p_sw_only = Probe {
            devices: vec![p_hw.devices[0].clone()],
            ..p_hw.clone()
        };
        assert!(!p_sw_only.has_hardware_device());
        assert!(!p_sw_only.has_compute_hardware_device());
    }

    #[test]
    #[ignore = "requires Vulkan device; deliberately submits on one shared VkQueue"]
    fn shared_queue_submission_stress() {
        let _serial = crate::vulkan_platform::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let frontend = VulkanFrontend::new(0b11).unwrap();
        let device = &frontend.dev.device;
        let queue = frontend.dev.queue;
        let callbacks = &*frontend.callbacks;
        let start = std::sync::Barrier::new(2);
        const COUNT: usize = 2_000;

        // 两个独立 fence 只在各自的线程中复用。空提交也会实际发出 fence 信号。
        let run = |core: bool| unsafe {
            let fence = device
                .create_fence(&ash::vk::FenceCreateInfo::default(), None)
                .unwrap();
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
        let (next, serving, stats) = callbacks.queue.snapshot_counts();
        eprintln!("[queue-stress] {stats:?}");
        assert_eq!(next, serving);
        assert_eq!(stats.core_locks, COUNT as u64);
        assert_eq!(stats.readback_locks, COUNT as u64);
    }

    #[test]
    fn probe_reports_at_least_one_device_or_a_clean_error() {
        let _guard = crate::vulkan_platform::TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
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

    #[test]
    fn stale_frontend_callbacks_no_op_after_handle_cleared() {
        let _guard = crate::vulkan_platform::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let callbacks = Box::new(queue_lock::Callbacks::new(0b101));
        let handle = std::ptr::from_ref(&*callbacks).cast_mut().cast();

        readback::set_live_frontend_handle_for_test(handle as usize);
        unsafe {
            assert_eq!(readback::frontend_get_sync_index_mask_cb(handle), 0b101);
            assert_eq!(readback::frontend_get_sync_index_cb(handle), 0);
            readback::frontend_lock_queue_cb(handle);
            readback::frontend_unlock_queue_cb(handle);
        }

        // 模拟前端 Drop 撤销句柄后，即使 C++ 静态析构再次回调也不得解引用已释放内存。
        readback::clear_live_frontend_handle(handle as usize);
        drop(callbacks);
        unsafe {
            readback::frontend_lock_queue_cb(handle);
            readback::frontend_unlock_queue_cb(handle);
            readback::frontend_set_image_cb(handle, std::ptr::null(), 0, std::ptr::null(), 0);
            assert_eq!(readback::frontend_get_sync_index_mask_cb(handle), 0);
            assert_eq!(readback::frontend_get_sync_index_cb(handle), 0);

            readback::frontend_lock_queue_cb(std::ptr::null_mut());
            readback::frontend_unlock_queue_cb(std::ptr::null_mut());
            assert_eq!(
                readback::frontend_get_sync_index_mask_cb(std::ptr::null_mut()),
                0
            );
        }
    }

    #[test]
    fn set_image_null_clears_pending_image() {
        use ash::vk::Handle;
        let callbacks = Box::new(queue_lock::Callbacks::new(0b111));
        let handle = std::ptr::from_ref(&*callbacks).cast_mut().cast();
        let img = crate::vulkan_context::RetroVulkanImage {
            image_view: ash::vk::ImageView::null(),
            image_layout: ash::vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            create_info: ash::vk::ImageViewCreateInfo {
                image: ash::vk::Image::from_raw(42),
                format: ash::vk::Format::B8G8R8A8_UNORM,
                ..Default::default()
            },
        };
        unsafe {
            set_image_cb(handle, &img, 0, std::ptr::null(), 0);
        }
        assert!(callbacks.image.lock().unwrap().is_some());
        unsafe {
            set_image_cb(handle, std::ptr::null(), 0, std::ptr::null(), 0);
        }
        assert!(callbacks.image.lock().unwrap().is_none());
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;
    use crate::vulkan_context::{
        RETRO_HW_RENDER_INTERFACE_VULKAN, RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION,
    };

    #[test]
    #[ignore = "requires a Vulkan loader with a usable physical device"]
    fn creates_device_and_interface_fields_are_populated() {
        let _guard = crate::vulkan_platform::TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // 无 Vulkan 环境下只允许干净错误（不能 panic）。
        match VulkanFrontend::new(0b1111) {
            Ok(f) => {
                assert_eq!(f.interface.interface_type, RETRO_HW_RENDER_INTERFACE_VULKAN);
                assert_eq!(
                    f.interface.interface_version,
                    RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION
                );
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

    #[test]
    fn frames_identical_detects_diff_across_all_bytes_and_sizes() {
        let a = vec![42u8; 4096];
        let b = vec![42u8; 4096];
        assert!(frames_identical(&a, &b));

        let mut c = b.clone();
        c[17] = 99;
        assert!(!frames_identical(&a, &c));

        let mut d = b.clone();
        d[4095] = 0;
        assert!(!frames_identical(&a, &d));

        assert!(!frames_identical(&a, &b[..2048]));
    }
}
