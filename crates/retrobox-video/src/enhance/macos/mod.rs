//! macOS 平台画质增强实现：MetalFX Spatial Scaler + Metal 分级金字塔光流插帧 + GPU 复古掩膜 + IOSurface 零拷贝。

use super::caps::{
    EnhancementCaps, PlatformLifecycleEvent, PowerMode, RefreshRange, TargetPlatform, ThermalLevel,
};
use super::options::{ContentClass, EnhanceOptions, SuperResMode};
use super::resource::{
    FrameInterpInputSpec, FrameMeta, FramePayload, FrameTarget, NativeSurfaceLease,
    NativeTextureHandle, PassMetrics, PixelLayout, SuperResInputSpec,
};
use super::traits::{
    EnhanceError, EnhancementBackend, FrameInterpPass, PlatformEnhancementHost, SuperResPass,
};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::Instant;

unsafe extern "C" {
    fn rb_macos_ctx_create() -> *mut c_void;
    fn rb_macos_ctx_destroy(raw: *mut c_void);
    fn rb_macos_ctx_caps(
        raw: *mut c_void,
        out_metalfx_spatial: *mut bool,
        out_metalfx_fi: *mut bool,
        out_max_dim: *mut u32,
    );
    fn rb_macos_device_available() -> bool;
    fn rb_macos_lookup_iosurface_id(io_surface_id: u32) -> usize;
    #[cfg_attr(not(test), allow(dead_code))]
    fn rb_macos_create_global_iosurface_bgra(
        w: u32,
        h: u32,
        rgba: *const u8,
        out_sid: *mut u32,
    ) -> usize;
    fn rb_macos_iosurface_release(ptr: usize);
    fn rb_macos_iosurface_wait_ready(ptr: usize) -> bool;
    fn rb_macos_iosurface_readback(ptr: usize, w: u32, h: u32, out_rgba: *mut u8) -> bool;
    fn rb_macos_upscale(
        raw: *mut c_void,
        in_rgba: *const u8,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        mode: u32,
        sharpness: u32,
        retro_effect: u32,
        retro_strength: u32,
        retro_vis_w: u32,
        retro_vis_h: u32,
        step_us: u32,
        phase_us: u32,
        regions: *const u32,
        prefer_native: bool,
        out_rgba: *mut u8,
        out_used_metalfx: *mut bool,
        out_io_surface: *mut usize,
        out_io_slot: *mut u32,
    ) -> bool;
    fn rb_macos_upscale_iosurface(
        raw: *mut c_void,
        in_surf_ptr: usize,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        mode: u32,
        sharpness: u32,
        retro_effect: u32,
        retro_strength: u32,
        retro_vis_w: u32,
        retro_vis_h: u32,
        step_us: u32,
        phase_us: u32,
        regions: *const u32,
        prefer_native: bool,
        out_rgba: *mut u8,
        out_used_metalfx: *mut bool,
        out_io_surface: *mut usize,
        out_io_slot: *mut u32,
    ) -> bool;
    fn rb_macos_fi_push(raw: *mut c_void, rgba: *const u8, w: u32, h: u32) -> bool;
    fn rb_macos_fi_push_iosurface(raw: *mut c_void, in_surf_ptr: usize, w: u32, h: u32) -> bool;
    fn rb_macos_fi_interp(
        raw: *mut c_void,
        w: u32,
        h: u32,
        alpha: f32,
        split_y_px: u32,
        retro_effect: u32,
        retro_strength: u32,
        retro_vis_w: u32,
        retro_vis_h: u32,
        step_us: u32,
        phase_us: u32,
        regions: *const u32,
        prefer_native: bool,
        out_rgba: *mut u8,
        out_io_surface: *mut usize,
        out_io_slot: *mut u32,
    ) -> bool;
    fn rb_macos_iosurface_probe_64x64(
        raw: *mut c_void,
        io_surface_ptr: usize,
        w: u32,
        h: u32,
        out_pixels_4096: *mut u32,
        out_luma_256: *mut u8,
    ) -> bool;
    fn rb_macos_fi_reset(raw: *mut c_void);
    fn rb_macos_display_max_fps() -> f64;
    fn rb_macos_thermal_state() -> u32;
    fn rb_macos_low_power_mode() -> bool;
}

/// 探测宿主是否支持原生 Metal 设备（`MTLCreateSystemDefaultDevice`）。
pub fn device_available() -> bool {
    unsafe { rb_macos_device_available() }
}

/// 根据跨进程全局 `IOSurfaceID` 获取并持有 +1 `IOSurfaceRef`。
pub fn lookup_iosurface_id(io_surface_id: u32) -> usize {
    unsafe { rb_macos_lookup_iosurface_id(io_surface_id) }
}

/// 释放持有的 `IOSurfaceRef`。
pub unsafe fn release_iosurface_ptr(ptr: usize) {
    rb_macos_iosurface_release(ptr);
}

/// 等待目标 `IOSurface` 关联的异步 Metal 渲染命令完成（若已完成立即返回 true）。
pub fn wait_iosurface_ready(ptr: usize) -> bool {
    unsafe { rb_macos_iosurface_wait_ready(ptr) }
}

/// 提供给 `NativeSurfaceLease` 的 C ABI 释放回调。
pub unsafe extern "C" fn release_iosurface_ptr_raw(ptr: usize) {
    rb_macos_iosurface_release(ptr);
}

/// 测试辅助：创建全局可见 BGRA `IOSurface` 並写入测试 RGBA 数据。
#[cfg(test)]
pub(crate) fn create_global_iosurface_bgra(w: u32, h: u32, rgba: &[u8]) -> Option<(u32, usize)> {
    if w == 0 || h == 0 || rgba.len() != w as usize * h as usize * 4 {
        return None;
    }
    let mut sid = 0u32;
    let ptr = unsafe { rb_macos_create_global_iosurface_bgra(w, h, rgba.as_ptr(), &mut sid) };
    if ptr == 0 || sid == 0 {
        None
    } else {
        Some((sid, ptr))
    }
}

/// 按需从 macOS `IOSurfaceRef` 读回 RGBA8 像素（仅截图/设为封面时触发，热路径零拷贝）。
pub fn readback_iosurface_rgba(io_surface_ptr: usize, width: u32, height: u32) -> Option<Vec<u8>> {
    if io_surface_ptr == 0 || width == 0 || height == 0 {
        return None;
    }
    let len = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    let mut out = vec![0u8; len];
    readback_iosurface_rgba_into(io_surface_ptr, width, height, &mut out).then_some(out)
}

pub(crate) fn readback_iosurface_rgba_into(
    ptr: usize, width: u32, height: u32, out: &mut [u8],
) -> bool {
    let Some(len) = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)) else {
        return false;
    };
    // Objective-C 桥按 uint32_t 写入。拒绝不对齐的切片，避免未定义行为。
    if ptr == 0 || len == 0 || out.len() < len || !out.as_ptr().cast::<u32>().is_aligned() {
        return false;
    }
    unsafe { rb_macos_iosurface_readback(ptr, width, height, out.as_mut_ptr()) }
}

struct MacosRawCtx {
    ptr: *mut c_void,
}

// Objective-C RbMacosCtx 内部所有 Metal 资源仅在 Mutex 串行化访问下使用。
unsafe impl Send for MacosRawCtx {}

impl MacosRawCtx {
    fn new() -> Option<Self> {
        let ptr = unsafe { rb_macos_ctx_create() };
        if ptr.is_null() {
            None
        } else {
            Some(Self { ptr })
        }
    }
}

impl Drop for MacosRawCtx {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { rb_macos_ctx_destroy(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

/// macOS 原生后端（MetalFX Spatial + Metal 分级金字塔光流 / 2D 边缘超分 + IOSurface 零拷贝）。
pub struct MacosEnhancementBackend {
    ctx: Arc<Mutex<Option<MacosRawCtx>>>,
}

impl Default for MacosEnhancementBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MacosEnhancementBackend {
    pub fn new() -> Self {
        Self {
            ctx: Arc::new(Mutex::new(MacosRawCtx::new())),
        }
    }
}

impl EnhancementBackend for MacosEnhancementBackend {
    fn backend_id(&self) -> &'static str {
        "apple.metalfx"
    }

    fn platform(&self) -> TargetPlatform {
        TargetPlatform::MacOs
    }

    fn probe_capabilities(&self) -> Result<EnhancementCaps, EnhanceError> {
        let guard = self.ctx.lock().unwrap();
        let Some(raw) = guard.as_ref() else {
            return Err(EnhanceError::CapabilityMissing(
                "Metal device unavailable on macOS".into(),
            ));
        };
        let (mut mfx_spatial, mut _mfx_fi, mut max_dim) = (false, false, 4096u32);
        unsafe { rb_macos_ctx_caps(raw.ptr, &mut mfx_spatial, &mut _mfx_fi, &mut max_dim) };
        Ok(EnhancementCaps {
            backend_id: self.backend_id(),
            display_name: if mfx_spatial {
                "Apple MetalFX + Metal Pyramid Flow"
            } else {
                "Apple Metal Compute (EASU + Pyramid Flow)"
            },
            platform: TargetPlatform::MacOs,
            supports_pixel_art: true,
            supports_spatial_sr: true,
            supports_quality_sr: true,
            supports_frame_gen: true,
            // 仅当真正接入核心 Depth/MV 纹理后置 true，避免误导能力查询。
            supports_temporal_aux: false,
            supports_zero_copy: true,
            prefers_fp16: false,
            max_input_extent: [max_dim, max_dim],
            max_output_extent: [max_dim, max_dim],
            priority: if mfx_spatial { 100 } else { 80 },
        })
    }

    fn create_super_res(
        &self,
        spec: &SuperResInputSpec,
        options: &EnhanceOptions,
    ) -> Result<Box<dyn SuperResPass>, EnhanceError> {
        if self.ctx.lock().unwrap().is_none() {
            return Err(EnhanceError::CapabilityMissing("Metal context unavailable".into()));
        }
        Ok(Box::new(MacosSuperResPass {
            ctx: Arc::clone(&self.ctx),
            spec: *spec,
            mode: options.super_res,
            sharpness: options.sharpness,
            last_backend_id: "apple.metalfx",
        }))
    }

    fn create_frame_interp(
        &self,
        spec: &FrameInterpInputSpec,
        _options: &EnhanceOptions,
    ) -> Result<Box<dyn FrameInterpPass>, EnhanceError> {
        if self.ctx.lock().unwrap().is_none() {
            return Err(EnhanceError::CapabilityMissing("Metal context unavailable".into()));
        }
        Ok(Box::new(MacosFrameInterpPass {
            ctx: Arc::clone(&self.ctx),
            spec: *spec,
            pushed: 0,
        }))
    }

    fn probe_frame_summary(&self, input: &FramePayload) -> Option<(u64, [u8; 256])> {
        let FramePayload::GpuTexture {
            handle: NativeTextureHandle::AppleMetal { io_surface_ptr, .. },
            width,
            height,
            ..
        } = input
        else {
            return None;
        };
        if *io_surface_ptr == 0 || *width == 0 || *height == 0 {
            return None;
        }
        let guard = self.ctx.lock().unwrap();
        let raw = guard.as_ref()?;
        let mut pixels = [0u32; 4096];
        let mut luma = [0u8; 256];
        let ok = unsafe {
            rb_macos_iosurface_probe_64x64(
                raw.ptr,
                *io_surface_ptr,
                *width,
                *height,
                pixels.as_mut_ptr(),
                luma.as_mut_ptr(),
            )
        };
        ok.then(|| (crate::enhance::cadence::fingerprint_packed_rgba_64x64(&pixels), luma))
    }
}

struct MacosSuperResPass {
    ctx: Arc<Mutex<Option<MacosRawCtx>>>,
    spec: SuperResInputSpec,
    mode: SuperResMode,
    sharpness: u32,
    last_backend_id: &'static str,
}

impl SuperResPass for MacosSuperResPass {
    fn backend_id(&self) -> &'static str {
        self.last_backend_id
    }

    fn reconfigure(
        &mut self,
        spec: &SuperResInputSpec,
        options: &EnhanceOptions,
    ) -> Result<(), EnhanceError> {
        self.spec = *spec;
        self.mode = options.super_res;
        self.sharpness = options.sharpness;
        Ok(())
    }

    fn upscale(
        &mut self,
        input: &FramePayload,
        _meta: &FrameMeta,
        output: &mut FrameTarget,
    ) -> Result<PassMetrics, EnhanceError> {
        let (sw, sh, cpu_rgba, in_io_surface) = match input {
            FramePayload::CpuBuffer {
                data,
                width,
                height,
                layout: PixelLayout::Rgba8Unorm,
                ..
            } => {
                if *width == 0
                    || *height == 0
                    || data.len() != *width as usize * *height as usize * 4
                {
                    return Err(EnhanceError::InvalidDimensions {
                        width: *width,
                        height: *height,
                    });
                }
                (*width, *height, Some(data.as_slice()), 0usize)
            }
            FramePayload::GpuTexture {
                handle:
                    NativeTextureHandle::AppleMetal {
                        io_surface_ptr, ..
                    },
                width,
                height,
                layout: PixelLayout::Bgra8Unorm,
                ..
            } if *io_surface_ptr != 0 => (*width, *height, None, *io_surface_ptr),
            _ => {
                return Err(EnhanceError::CapabilityMissing(
                    "macOS MetalFX requires RGBA8 buffer or AppleMetal IOSurface".into(),
                ));
            }
        };
        let (dw, dh) = (self.spec.output_width, self.spec.output_height);
        if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
            return Err(EnhanceError::InvalidDimensions { width: dw, height: dh });
        }

        let t0 = Instant::now();
        let mode_flag = match self.mode {
            SuperResMode::PixelArt => 1,
            SuperResMode::Off => 2,
            SuperResMode::Quality => 3,
            SuperResMode::Spatial | SuperResMode::Auto => 0,
        };
        let prefer_native = output.prefer_native;
        let mut out = if prefer_native {
            Vec::new()
        } else {
            vec![0u8; dw as usize * dh as usize * 4]
        };
        let out_ptr = if prefer_native {
            std::ptr::null_mut()
        } else {
            out.as_mut_ptr()
        };
        let mut used_mfx = false;
        let mut io_surface = 0usize;
        let mut io_slot = 0u32;
        let retro = output.retro;
        let ok = {
            let guard = self.ctx.lock().unwrap();
            let Some(raw) = guard.as_ref() else {
                return Err(EnhanceError::DeviceLost("macOS Metal context dropped".into()));
            };
            unsafe {
                if let Some(rgba) = cpu_rgba {
                    rb_macos_upscale(
                        raw.ptr,
                        rgba.as_ptr(),
                        sw,
                        sh,
                        dw,
                        dh,
                        mode_flag,
                        self.sharpness,
                        retro.effect,
                        retro.strength,
                        retro.vis_width,
                        retro.vis_height,
                        retro.time.step,
                        retro.time.phase,
                        retro.time.regions.pixels(dw,dh).as_ptr().cast(),
                        prefer_native,
                        out_ptr,
                        &mut used_mfx,
                        &mut io_surface,
                        &mut io_slot,
                    )
                } else {
                    rb_macos_upscale_iosurface(
                        raw.ptr,
                        in_io_surface,
                        sw,
                        sh,
                        dw,
                        dh,
                        mode_flag,
                        self.sharpness,
                        retro.effect,
                        retro.strength,
                        retro.vis_width,
                        retro.vis_height,
                        retro.time.step,
                        retro.time.phase,
                        retro.time.regions.pixels(dw,dh).as_ptr().cast(),
                        prefer_native,
                        out_ptr,
                        &mut used_mfx,
                        &mut io_surface,
                        &mut io_slot,
                    )
                }
            }
        };
        if !ok {
            return Err(EnhanceError::BackendFailure("MetalFX/Metal upscale failed".into()));
        }
        self.last_backend_id = if mode_flag == 1 {
            "apple.metal_pixel_art"
        } else if mode_flag == 2 {
            "apple.metal_scale"
        } else if used_mfx {
            "apple.metalfx"
        } else {
            "apple.metal_easu"
        };
        output.width = dw;
        output.height = dh;
        output.layout = if prefer_native && io_surface != 0 {
            PixelLayout::Bgra8Unorm
        } else {
            PixelLayout::Rgba8Unorm
        };
        output.retro_applied_on_gpu = crate::graphics::effects::active(
            retro.effect, retro.strength, [retro.vis_width, retro.vis_height], [output.width, output.height],
        );
        if prefer_native && io_surface != 0 {
            output.rgba_out = Vec::new();
            output.native_handle = Some(NativeTextureHandle::AppleMetal {
                mtl_texture_ptr: io_slot as usize,
                io_surface_ptr: io_surface,
            });
            output.native_lease = Some(Arc::new(unsafe {
                NativeSurfaceLease::new(io_surface, rb_macos_iosurface_release)
            }));
        } else {
            output.rgba_out = out;
            output.native_handle = None;
            output.native_lease = None;
        }
        Ok(PassMetrics {
            pass_us: t0.elapsed().as_micros() as u64,
            used_zero_copy: prefer_native && io_surface != 0,
            used_gpu: true,
        })
    }

    fn reset_history(&mut self) {}
}

struct MacosFrameInterpPass {
    ctx: Arc<Mutex<Option<MacosRawCtx>>>,
    spec: FrameInterpInputSpec,
    pushed: u64,
}

impl FrameInterpPass for MacosFrameInterpPass {
    fn backend_id(&self) -> &'static str {
        "apple.mcfi"
    }

    fn reconfigure(
        &mut self,
        spec: &FrameInterpInputSpec,
        _options: &EnhanceOptions,
    ) -> Result<(), EnhanceError> {
        if self.spec.width != spec.width || self.spec.height != spec.height {
            self.reset_history();
        }
        self.spec = *spec;
        Ok(())
    }

    fn push_keyframe(
        &mut self,
        frame: &FramePayload,
        _meta: &FrameMeta,
    ) -> Result<(), EnhanceError> {
        let ok = match frame {
            FramePayload::CpuBuffer {
                data,
                width,
                height,
                layout: PixelLayout::Rgba8Unorm,
                ..
            } => {
                if *width != self.spec.width
                    || *height != self.spec.height
                    || data.len() != *width as usize * *height as usize * 4
                {
                    return Err(EnhanceError::InvalidDimensions {
                        width: *width,
                        height: *height,
                    });
                }
                let guard = self.ctx.lock().unwrap();
                let Some(raw) = guard.as_ref() else {
                    return Err(EnhanceError::DeviceLost("macOS Metal context dropped".into()));
                };
                unsafe { rb_macos_fi_push(raw.ptr, data.as_ptr(), *width, *height) }
            }
            FramePayload::GpuTexture {
                handle:
                    NativeTextureHandle::AppleMetal {
                        io_surface_ptr, ..
                    },
                width,
                height,
                layout: PixelLayout::Bgra8Unorm,
                ..
            } if *io_surface_ptr != 0 => {
                if *width != self.spec.width || *height != self.spec.height {
                    return Err(EnhanceError::InvalidDimensions {
                        width: *width,
                        height: *height,
                    });
                }
                let guard = self.ctx.lock().unwrap();
                let Some(raw) = guard.as_ref() else {
                    return Err(EnhanceError::DeviceLost("macOS Metal context dropped".into()));
                };
                unsafe { rb_macos_fi_push_iosurface(raw.ptr, *io_surface_ptr, *width, *height) }
            }
            _ => {
                return Err(EnhanceError::CapabilityMissing(
                    "macOS MCFI requires RGBA8 buffer or AppleMetal IOSurface".into(),
                ));
            }
        };
        if !ok {
            return Err(EnhanceError::BackendFailure("Metal frame push failed".into()));
        }
        self.pushed += 1;
        Ok(())
    }

    fn generate_intermediate(
        &mut self,
        alpha: f32,
        output: &mut FrameTarget,
    ) -> Result<PassMetrics, EnhanceError> {
        if self.pushed < 2 && alpha < 0.999 {
            return Err(EnhanceError::BackendFailure("need at least 2 keyframes".into()));
        }
        if self.pushed < 1 {
            return Err(EnhanceError::BackendFailure("no keyframe pushed".into()));
        }
        let t0 = Instant::now();
        let (w, h) = (self.spec.width, self.spec.height);
        let split_y = match self.spec.content_class {
            ContentClass::DualScreen { split_y_px, .. } => split_y_px,
            _ => 0,
        };
        let prefer_native = output.prefer_native;
        let mut out = if prefer_native {
            Vec::new()
        } else {
            vec![0u8; w as usize * h as usize * 4]
        };
        let mut io_surface = 0usize;
        let mut io_slot = 0u32;
        let retro = output.retro;
        let ok = {
            let guard = self.ctx.lock().unwrap();
            let Some(raw) = guard.as_ref() else {
                return Err(EnhanceError::DeviceLost("macOS Metal context dropped".into()));
            };
            unsafe {
                rb_macos_fi_interp(
                    raw.ptr,
                    w,
                    h,
                    alpha.clamp(0.0, 1.0),
                    split_y,
                    retro.effect,
                    retro.strength,
                    retro.vis_width,
                    retro.vis_height,
                    retro.time.step,
                    retro.time.phase,
                    retro.time.regions.pixels(w,h).as_ptr().cast(),
                    prefer_native,
                    if prefer_native {
                        std::ptr::null_mut()
                    } else {
                        out.as_mut_ptr()
                    },
                    &mut io_surface,
                    &mut io_slot,
                )
            }
        };
        if !ok {
            return Err(EnhanceError::BackendFailure("Metal optical flow interp failed".into()));
        }
        output.width = w;
        output.height = h;
        output.layout = if prefer_native && io_surface != 0 {
            PixelLayout::Bgra8Unorm
        } else {
            PixelLayout::Rgba8Unorm
        };
        output.retro_applied_on_gpu = crate::graphics::effects::active(
            retro.effect, retro.strength, [retro.vis_width, retro.vis_height], [output.width, output.height],
        );
        if prefer_native && io_surface != 0 {
            output.rgba_out = Vec::new();
            output.native_handle = Some(NativeTextureHandle::AppleMetal {
                mtl_texture_ptr: io_slot as usize,
                io_surface_ptr: io_surface,
            });
            output.native_lease = Some(Arc::new(unsafe {
                NativeSurfaceLease::new(io_surface, rb_macos_iosurface_release)
            }));
        } else {
            output.rgba_out = out;
            output.native_handle = None;
            output.native_lease = None;
        }
        Ok(PassMetrics {
            pass_us: t0.elapsed().as_micros() as u64,
            used_zero_copy: prefer_native && io_surface != 0,
            used_gpu: true,
        })
    }

    fn reset_history(&mut self) {
        self.pushed = 0;
        if let Ok(guard) = self.ctx.lock() {
            if let Some(raw) = guard.as_ref() {
                unsafe { rb_macos_fi_reset(raw.ptr) };
            }
        }
    }
}

/// macOS 宿主环境实现：实时探测全部活跃屏幕最高刷新率（支持 ProMotion 120Hz）与热状态。
#[derive(Debug, Default)]
pub struct MacosEnhancementHost {
    events: Mutex<Vec<PlatformLifecycleEvent>>,
}

impl MacosEnhancementHost {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_lifecycle_event(&self, ev: PlatformLifecycleEvent) {
        if let Ok(mut guard) = self.events.lock() {
            guard.push(ev);
        }
    }
}

impl PlatformEnhancementHost for MacosEnhancementHost {
    fn platform(&self) -> TargetPlatform {
        TargetPlatform::MacOs
    }

    fn display_refresh_range(&self) -> RefreshRange {
        let max_hz = unsafe { rb_macos_display_max_fps() } as f32;
        let max_hz = if max_hz.is_finite() && max_hz >= 24.0 {
            max_hz
        } else {
            60.0
        };
        RefreshRange {
            min_hz: 48.0_f32.min(max_hz),
            max_hz,
            preferred_hz: max_hz,
        }
    }

    fn set_preferred_frame_rate(&self, _range: RefreshRange) {}

    fn thermal_status(&self) -> ThermalLevel {
        match unsafe { rb_macos_thermal_state() } {
            1 => ThermalLevel::Fair,
            2 => ThermalLevel::Serious,
            3 => ThermalLevel::Critical,
            _ => ThermalLevel::Nominal,
        }
    }

    fn power_mode(&self) -> PowerMode {
        if unsafe { rb_macos_low_power_mode() } {
            PowerMode::LowPower
        } else {
            PowerMode::Plugged
        }
    }

    fn drain_lifecycle_events(&self) -> Vec<PlatformLifecycleEvent> {
        self.events
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enhance::{
        BackendRegistry, ContentClass, EnhanceOptions, EnhancementPipeline, FrameGenMode,
        FrameMeta, RetroFilterSpec, SuperResMode, SyncContract,
    };

    #[test]
    fn iosurface_gpu_texture_probe_feeds_cadence_and_scene_cut_in_pipeline() {
        if !device_available() {
            return;
        }
        let backend = Arc::new(MacosEnhancementBackend::new());
        let (w, h) = (128u32, 128u32);
        let dark = vec![24u8; (w * h * 4) as usize];
        let bright = vec![228u8; (w * h * 4) as usize];

        let (sid_a, ptr_a) = create_global_iosurface_bgra(w, h, &dark).expect("iosurface a");
        let lease_a = Arc::new(unsafe { NativeSurfaceLease::new(ptr_a, release_iosurface_ptr_raw) });
        let (sid_b, ptr_b) = create_global_iosurface_bgra(w, h, &bright).expect("iosurface b");
        let lease_b = Arc::new(unsafe { NativeSurfaceLease::new(ptr_b, release_iosurface_ptr_raw) });

        let payload_a = FramePayload::GpuTexture {
            handle: NativeTextureHandle::AppleMetal {
                mtl_texture_ptr: 0,
                io_surface_ptr: ptr_a,
            },
            width: w,
            height: h,
            layout: PixelLayout::Bgra8Unorm,
            sync: SyncContract::default(),
            lease: Some(lease_a),
        };
        let payload_b = FramePayload::GpuTexture {
            handle: NativeTextureHandle::AppleMetal {
                mtl_texture_ptr: 0,
                io_surface_ptr: ptr_b,
            },
            width: w,
            height: h,
            layout: PixelLayout::Bgra8Unorm,
            sync: SyncContract::default(),
            lease: Some(lease_b),
        };
        assert_ne!(sid_a, sid_b);

        let (fp_a, grid_a) = backend.probe_frame_summary(&payload_a).expect("probe a");
        let (fp_b, grid_b) = backend.probe_frame_summary(&payload_b).expect("probe b");
        assert_ne!(fp_a, fp_b);
        assert!(grid_b[0] > grid_a[0] + 150);

        let mut registry = BackendRegistry::new(Arc::new(MacosEnhancementHost::new()));
        registry.register(backend);
        let mut pipe = EnhancementPipeline::new(registry);
        let opts = EnhanceOptions {
            super_res: SuperResMode::Spatial,
            frame_gen: FrameGenMode::Fixed2x,
            ..Default::default()
        };

        let meta1 = FrameMeta {
            frame_seq: 1,
            reset_epoch: 1,
            pts_ns: 16_666_667,
            nominal_fps: 60.0,
            content_class: ContentClass::Render3D,
            ..Default::default()
        };
        let f1 = pipe.process_frame_with_options(
            &payload_a,
            &meta1,
            [256, 256],
            opts,
            false,
            RetroFilterSpec::default(),
            true,
        );
        assert!(!f1.telemetry.bypassed_duplicate);
        assert!(f1.telemetry.scene_cut_reset);

        let mut meta2 = meta1.clone();
        meta2.frame_seq = 2;
        meta2.pts_ns = 33_333_334;
        let f2 = pipe.process_frame_with_options(
            &payload_a,
            &meta2,
            [256, 256],
            opts,
            false,
            RetroFilterSpec::default(),
            true,
        );
        assert!(
            f2.telemetry.bypassed_duplicate,
            "identical IOSurface texture frame should trigger cadence duplicate bypass"
        );

        let mut meta3 = meta1;
        meta3.frame_seq = 3;
        meta3.pts_ns = 50_000_000;
        let f3 = pipe.process_frame_with_options(
            &payload_b,
            &meta3,
            [256, 256],
            opts,
            false,
            RetroFilterSpec::default(),
            true,
        );
        assert!(!f3.telemetry.bypassed_duplicate);
        assert!(f3.telemetry.scene_cut_reset);
    }
}
