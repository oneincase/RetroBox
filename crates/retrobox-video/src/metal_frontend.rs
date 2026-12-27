#![allow(clippy::missing_safety_doc)]

//! libretro Metal 前端桥接（macOS 15+ Cemu 跨进程 `IOSurface` 零拷贝 + SHM 兼容读回）。
//!
//! 严格对齐 libretro `RETRO_HW_CONTEXT_METAL` (`13`) 与
//! `RETRO_HW_RENDER_INTERFACE_METAL` (`8`, version 1)：
//! - 在核心子进程中向 libretro 核心暴露 `set_iosurface(handle, surface_id, w, h, flags)`；
//! - `take_submitted_frame()` 返回当前帧刚提交的全局 `IOSurfaceID`，全程零 CPU 回读；
//! - `readback_iosurface_id_rgba()` 仅用于 Step 2 离屏 Metal SHM 回退路径与自动化验证。

use std::ffi::c_void;
use std::sync::Mutex;

/// `RETRO_HW_CONTEXT_METAL`（libretro.h）。
pub const RETRO_HW_CONTEXT_METAL: u32 = 13;
/// `RETRO_HW_RENDER_INTERFACE_METAL`（libretro.h）。
pub const RETRO_HW_RENDER_INTERFACE_METAL: u32 = 8;
/// `RETRO_HW_RENDER_INTERFACE_METAL_VERSION`。
pub const RETRO_HW_RENDER_INTERFACE_METAL_VERSION: u32 = 1;

/// 核心提交的一帧跨进程 `IOSurface` 描述。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetalFrameHandle {
    pub io_surface_id: u32,
    pub width: u32,
    pub height: u32,
    pub flags: u32,
}

/// `retro_metal_set_iosurface_t`。
pub type RetroMetalSetIosurfaceFn = unsafe extern "C" fn(
    handle: *mut c_void,
    io_surface_id: u32,
    width: u32,
    height: u32,
    flags: u32,
);

/// `struct retro_hw_render_interface_metal`。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RetroHwRenderInterfaceMetal {
    pub interface_type: u32,
    pub interface_version: u32,
    pub handle: *mut c_void,
    pub set_iosurface: Option<RetroMetalSetIosurfaceFn>,
}

// 仅存静态函数指针与零句柄的只读 C 接口描述符。
unsafe impl Send for RetroHwRenderInterfaceMetal {}
unsafe impl Sync for RetroHwRenderInterfaceMetal {}

static SUBMITTED_FRAME: Mutex<MetalFrameHandle> = Mutex::new(MetalFrameHandle {
    io_surface_id: 0,
    width: 0,
    height: 0,
    flags: 0,
});

/// libretro 核心在 `retro_run()` 内调用此回调登记本帧产出的全局 `IOSurfaceID`。
pub unsafe extern "C" fn set_iosurface_callback(
    _handle: *mut c_void,
    io_surface_id: u32,
    width: u32,
    height: u32,
    flags: u32,
) {
    if let Ok(mut guard) = SUBMITTED_FRAME.lock() {
        *guard = MetalFrameHandle {
            io_surface_id,
            width,
            height,
            flags,
        };
    }
}

/// 构造传给 `RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE` 的 `RetroHwRenderInterfaceMetal`。
pub fn make_hw_render_interface() -> RetroHwRenderInterfaceMetal {
    RetroHwRenderInterfaceMetal {
        interface_type: RETRO_HW_RENDER_INTERFACE_METAL,
        interface_version: RETRO_HW_RENDER_INTERFACE_METAL_VERSION,
        handle: std::ptr::null_mut(),
        set_iosurface: Some(set_iosurface_callback),
    }
}

/// 取出并清空当前帧提交的 `IOSurfaceID` 句柄（无帧时返回 `None`）。
pub fn take_submitted_frame() -> Option<MetalFrameHandle> {
    let mut guard = SUBMITTED_FRAME.lock().ok()?;
    let frame = *guard;
    *guard = MetalFrameHandle::default();
    if frame.io_surface_id == 0 || frame.width == 0 || frame.height == 0 {
        None
    } else {
        Some(frame)
    }
}

/// 清空遗留状态（用于核心销毁或重置时）。
pub fn clear_submitted_frame() {
    if let Ok(mut guard) = SUBMITTED_FRAME.lock() {
        *guard = MetalFrameHandle::default();
    }
}

/// 探测宿主是否支持原生 Metal（`MTLCreateSystemDefaultDevice`）。
pub fn metal_hw_available() -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::enhance::macos::device_available()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// 通过跨进程全局 `IOSurfaceID` 查找並持有一次引用（+1 Retain，调用方需通过 `release_iosurface_ptr` 释放）。
pub fn lookup_iosurface_id_retained(io_surface_id: u32) -> usize {
    #[cfg(target_os = "macos")]
    {
        crate::enhance::macos::lookup_iosurface_id(io_surface_id)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = io_surface_id;
        0
    }
}

/// 释放由 `lookup_iosurface_id_retained` 等返回的 `IOSurfaceRef`。
pub unsafe fn release_iosurface_ptr(ptr: usize) {
    #[cfg(target_os = "macos")]
    {
        crate::enhance::macos::release_iosurface_ptr(ptr);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = ptr;
    }
}

/// C ABI 释放回调（供跨平台构造 `NativeSurfaceLease` 使用）。
pub unsafe extern "C" fn release_iosurface_ptr_raw(ptr: usize) {
    release_iosurface_ptr(ptr);
}

/// 按需把某个全局 `IOSurfaceID` 读回为紧凑 RGBA8 像素（仅 Step 2 SHM 回退或测试验证使用）。
pub fn readback_iosurface_id_rgba(io_surface_id: u32, width: u32, height: u32) -> Option<Vec<u8>> {
    #[cfg(target_os = "macos")]
    {
        if io_surface_id == 0 || width == 0 || height == 0 {
            return None;
        }
        let ptr = crate::enhance::macos::lookup_iosurface_id(io_surface_id);
        if ptr == 0 {
            return None;
        }
        let rgba = crate::enhance::macos::readback_iosurface_rgba(ptr, width, height);
        unsafe { crate::enhance::macos::release_iosurface_ptr(ptr) };
        rgba
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (io_surface_id, width, height);
        None
    }
}

/// 将 Metal 回退帧直接写入已分配的共享内存槽位。
pub fn readback_iosurface_id_rgba_into(
    io_surface_id: u32, width: u32, height: u32, dst: &mut [u8],
) -> bool {
    #[cfg(target_os = "macos")]
    {
        let ptr = lookup_iosurface_id_retained(io_surface_id);
        if ptr == 0 {
            return false;
        }
        let ok = crate::enhance::macos::readback_iosurface_rgba_into(ptr, width, height, dst);
        unsafe { release_iosurface_ptr(ptr) };
        ok
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (io_surface_id, width, height, dst);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metal_hw_interface_callback_records_and_clears_surface_id() {
        clear_submitted_frame();
        let iface = make_hw_render_interface();
        assert_eq!(iface.interface_type, RETRO_HW_RENDER_INTERFACE_METAL);
        assert_eq!(iface.interface_version, RETRO_HW_RENDER_INTERFACE_METAL_VERSION);
        let cb = iface.set_iosurface.expect("set_iosurface cb");
        unsafe { cb(iface.handle, 0x1234_5678, 1280, 720, 0) };
        let got = take_submitted_frame().expect("submitted handle");
        assert_eq!(
            got,
            MetalFrameHandle {
                io_surface_id: 0x1234_5678,
                width: 1280,
                height: 720,
                flags: 0,
            }
        );
        assert!(take_submitted_frame().is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_global_iosurface_lookup_and_zero_copy_enhance_roundtrip() {
        use crate::enhance::build_default_registry;
        use crate::enhance::macos::create_global_iosurface_bgra;
        use crate::enhance::options::{
            BackendPreference, ContentClass, EnhanceOptions, FrameGenMode, SuperResMode,
            SuperResQuality,
        };
        use crate::enhance::pipeline::EnhancementPipeline;
        use crate::enhance::resource::{
            FrameMeta, FramePayload, NativeSurfaceLease, NativeTextureHandle, PixelLayout,
            RetroFilterSpec, SyncContract,
        };

        if !metal_hw_available() {
            return;
        }
        let w = 64u32;
        let h = 48u32;
        let make_pattern = |shift: u32| -> Vec<u8> {
            let mut rgba = vec![0u8; w as usize * h as usize * 4];
            for y in 0..h {
                for x in 0..w {
                    let i = (y as usize * w as usize + x as usize) * 4;
                    rgba[i] = ((x + shift) * 3) as u8;
                    rgba[i + 1] = (y * 4) as u8;
                    rgba[i + 2] = 0x80;
                    rgba[i + 3] = 0xFF;
                }
            }
            rgba
        };
        let rgba1 = make_pattern(0);
        let rgba2 = make_pattern(8);
        let Some((sid1, surf_ptr1)) = create_global_iosurface_bgra(w, h, &rgba1) else {
            return;
        };
        let Some((sid2, surf_ptr2)) = create_global_iosurface_bgra(w, h, &rgba2) else {
            unsafe { release_iosurface_ptr(surf_ptr1) };
            return;
        };
        assert_ne!(sid1, 0);
        assert_ne!(sid2, 0);

        // 验证 Step 2 读回 & IOSurfaceLookup ID 解析通道。
        let readback = readback_iosurface_id_rgba(sid1, w, h).expect("IOSurfaceLookup readback");
        assert_eq!(readback, rgba1);
        let mut slot = vec![0x55; rgba1.len() + 4];
        assert!(!readback_iosurface_id_rgba_into(sid1, w, h, &mut slot[..rgba1.len() - 1]));
        assert!(!readback_iosurface_id_rgba_into(sid1, w, h, &mut slot[1..]));
        assert!(readback_iosurface_id_rgba_into(sid1, w, h, &mut slot));
        assert_eq!(&slot[..rgba1.len()], rgba1);
        assert_eq!(&slot[rgba1.len()..], &[0x55; 4]);

        let lookup_payload = |sid: u32| -> (FramePayload, std::sync::Arc<NativeSurfaceLease>) {
            let looked_up = lookup_iosurface_id_retained(sid);
            assert_ne!(looked_up, 0);
            let lease = std::sync::Arc::new(unsafe {
                NativeSurfaceLease::new(looked_up, crate::enhance::macos::release_iosurface_ptr_raw)
            });
            let payload = FramePayload::GpuTexture {
                handle: NativeTextureHandle::AppleMetal {
                    mtl_texture_ptr: 0,
                    io_surface_ptr: looked_up,
                },
                width: w,
                height: h,
                layout: PixelLayout::Bgra8Unorm,
                sync: SyncContract::default(),
                lease: Some(lease.clone()),
            };
            (payload, lease)
        };

        // 验证 Step 3a：跨进程/同构 IOSurface 直入超分零拷贝路径。
        let (payload1, lease1) = lookup_payload(sid1);
        let mut pipe = EnhancementPipeline::new(build_default_registry());
        let mut opts = EnhanceOptions::default();
        opts.backend = BackendPreference::PlatformNative;
        opts.super_res = SuperResMode::Spatial;
        opts.quality = SuperResQuality::UltraQuality;
        opts.frame_gen = FrameGenMode::Off;
        let meta1 = FrameMeta {
            frame_seq: 1,
            nominal_fps: 60.0,
            content_class: ContentClass::Render3D,
            aspect_ratio: w as f32 / h as f32,
            ..Default::default()
        };
        let set_sr = pipe.process_frame_with_options(
            &payload1,
            &meta1,
            [128, 96],
            opts,
            false,
            RetroFilterSpec::default(),
            true,
        );
        assert!(!set_sr.frames.is_empty());
        assert!(set_sr.telemetry.used_gpu);
        assert!(set_sr.telemetry.used_zero_copy);
        assert_eq!((set_sr.frames[0].width, set_sr.frames[0].height), (128, 96));
        assert!(matches!(
            set_sr.frames[0].native_handle,
            Some(NativeTextureHandle::AppleMetal { io_surface_ptr, .. }) if io_surface_ptr != 0
        ));

        // 验证 Step 3b：SuperRes=Off + Fixed2x 光流插帧直吃 BGRA IOSurface（零 CPU copy）。
        opts.super_res = SuperResMode::Off;
        opts.frame_gen = FrameGenMode::Fixed2x;
        let _ = pipe.process_frame_with_options(
            &payload1,
            &FrameMeta {
                frame_seq: 2,
                pts_ns: 0,
                nominal_fps: 30.0,
                content_class: ContentClass::Render3D,
                aspect_ratio: w as f32 / h as f32,
                ..Default::default()
            },
            [w, h],
            opts,
            false,
            RetroFilterSpec::default(),
            true,
        );
        let (payload2, lease2) = lookup_payload(sid2);
        let set_fg = pipe.process_frame_with_options(
            &payload2,
            &FrameMeta {
                frame_seq: 3,
                pts_ns: 33_333_333,
                nominal_fps: 30.0,
                content_class: ContentClass::Render3D,
                aspect_ratio: w as f32 / h as f32,
                ..Default::default()
            },
            [w, h],
            opts,
            false,
            RetroFilterSpec::default(),
            true,
        );
        drop(lease1);
        drop(lease2);
        unsafe {
            release_iosurface_ptr(surf_ptr1);
            release_iosurface_ptr(surf_ptr2);
        }

        assert!(set_fg.frames.len() >= 2, "expected interpolated + keyframe");
        assert!(set_fg.telemetry.used_gpu);
        assert!(set_fg.telemetry.used_zero_copy);
        assert!(matches!(
            set_fg.frames[0].native_handle,
            Some(NativeTextureHandle::AppleMetal { io_surface_ptr, .. }) if io_surface_ptr != 0
        ));
    }
}
