//! macOS 平台画质增强实现：MetalFX Spatial Scaler + Metal Compute 2D超分/光流插帧 + 刷新率/热控宿主。

use super::caps::{
    EnhancementCaps, PlatformLifecycleEvent, PowerMode, RefreshRange, TargetPlatform, ThermalLevel,
};
use super::options::{ContentClass, EnhanceOptions, SuperResMode};
use super::resource::{
    FrameInterpInputSpec, FrameMeta, FramePayload, FrameTarget, PassMetrics, PixelLayout,
    SuperResInputSpec,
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
    fn rb_macos_upscale(
        raw: *mut c_void,
        in_rgba: *const u8,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        mode: u32,
        sharpness: u32,
        out_rgba: *mut u8,
        out_used_metalfx: *mut bool,
    ) -> bool;
    fn rb_macos_fi_push(raw: *mut c_void, rgba: *const u8, w: u32, h: u32) -> bool;
    fn rb_macos_fi_interp(
        raw: *mut c_void,
        w: u32,
        h: u32,
        alpha: f32,
        split_y_px: u32,
        out_rgba: *mut u8,
    ) -> bool;
    fn rb_macos_fi_reset(raw: *mut c_void);
    fn rb_macos_display_max_fps() -> f64;
    fn rb_macos_thermal_state() -> u32;
    fn rb_macos_low_power_mode() -> bool;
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

/// macOS 原生后端（MetalFX Spatial + Metal Compute 光流/2D 边缘超分）。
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
        let (mut mfx_spatial, mut mfx_fi, mut max_dim) = (false, false, 4096u32);
        unsafe { rb_macos_ctx_caps(raw.ptr, &mut mfx_spatial, &mut mfx_fi, &mut max_dim) };
        Ok(EnhancementCaps {
            backend_id: self.backend_id(),
            display_name: if mfx_spatial {
                "Apple MetalFX + Metal Optical Flow"
            } else {
                "Apple Metal Compute (EASU + Optical Flow)"
            },
            platform: TargetPlatform::MacOs,
            supports_pixel_art: true,
            supports_spatial_sr: true,
            supports_quality_sr: mfx_spatial,
            supports_frame_gen: true,
            supports_temporal_aux: mfx_fi,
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
        let Some((rgba, sw, sh)) = input.as_cpu_rgba() else {
            return Err(EnhanceError::CapabilityMissing(
                "macOS MetalFX staging bridge requires RGBA8 buffer".into(),
            ));
        };
        let (dw, dh) = (self.spec.output_width, self.spec.output_height);
        if sw == 0 || sh == 0 || dw == 0 || dh == 0 || rgba.len() != sw as usize * sh as usize * 4 {
            return Err(EnhanceError::InvalidDimensions { width: dw, height: dh });
        }

        let t0 = Instant::now();
        let mode_flag = if self.mode == SuperResMode::PixelArt { 1 } else { 0 };
        let mut out = vec![0u8; dw as usize * dh as usize * 4];
        let mut used_mfx = false;
        let ok = {
            let guard = self.ctx.lock().unwrap();
            let Some(raw) = guard.as_ref() else {
                return Err(EnhanceError::DeviceLost("macOS Metal context dropped".into()));
            };
            unsafe {
                rb_macos_upscale(
                    raw.ptr,
                    rgba.as_ptr(),
                    sw,
                    sh,
                    dw,
                    dh,
                    mode_flag,
                    self.sharpness,
                    out.as_mut_ptr(),
                    &mut used_mfx,
                )
            }
        };
        if !ok {
            return Err(EnhanceError::BackendFailure("MetalFX/Metal upscale failed".into()));
        }
        self.last_backend_id = if mode_flag == 1 {
            "apple.metal_pixel_art"
        } else if used_mfx {
            "apple.metalfx"
        } else {
            "apple.metal_easu"
        };
        output.width = dw;
        output.height = dh;
        output.layout = PixelLayout::Rgba8Unorm;
        output.rgba_out = out;
        Ok(PassMetrics {
            pass_us: t0.elapsed().as_micros() as u64,
            used_zero_copy: false,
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
        let Some((rgba, w, h)) = frame.as_cpu_rgba() else {
            return Err(EnhanceError::CapabilityMissing(
                "macOS MCFI requires RGBA8 buffer".into(),
            ));
        };
        if w != self.spec.width || h != self.spec.height {
            return Err(EnhanceError::InvalidDimensions { width: w, height: h });
        }
        let guard = self.ctx.lock().unwrap();
        let Some(raw) = guard.as_ref() else {
            return Err(EnhanceError::DeviceLost("macOS Metal context dropped".into()));
        };
        if !unsafe { rb_macos_fi_push(raw.ptr, rgba.as_ptr(), w, h) } {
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
        if self.pushed < 2 {
            return Err(EnhanceError::BackendFailure("need at least 2 keyframes".into()));
        }
        let t0 = Instant::now();
        let (w, h) = (self.spec.width, self.spec.height);
        let split_y = match self.spec.content_class {
            ContentClass::DualScreen { split_y_px, .. } => split_y_px,
            _ => 0,
        };
        let mut out = vec![0u8; w as usize * h as usize * 4];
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
                    out.as_mut_ptr(),
                )
            }
        };
        if !ok {
            return Err(EnhanceError::BackendFailure("Metal optical flow interp failed".into()));
        }
        output.width = w;
        output.height = h;
        output.layout = PixelLayout::Rgba8Unorm;
        output.rgba_out = out;
        Ok(PassMetrics {
            pass_us: t0.elapsed().as_micros() as u64,
            used_zero_copy: false,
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

/// macOS 宿主环境实现：实时探测 CoreGraphics/CoreVideo 最高刷新率（支持 ProMotion 120Hz）与热状态。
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

    fn set_preferred_frame_rate(&self, _range: RefreshRange) {
        // 桌面 macOS 窗口刷新率由 Slint/winit 调度器间隔与 DisplayLink 联合对齐。
    }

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
