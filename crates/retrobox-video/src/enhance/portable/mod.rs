//! 全平台通用兜底增强后端：`PortableWgpuBackend`（WGSL Compute）与 `PortableCpuBackend`。

pub mod cpu;

use super::caps::{EnhancementCaps, TargetPlatform};
use super::options::{ContentClass, EnhanceOptions, SuperResMode};
use super::resource::{
    FrameInterpInputSpec, FrameMeta, FramePayload, FrameTarget, PassMetrics, PixelLayout,
    SuperResInputSpec,
};
use super::traits::{EnhanceError, EnhancementBackend, FrameInterpPass, SuperResPass};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;
use wgpu::*;

struct GpuBuffers {
    curr_bytes: u64,
    prev_bytes: u64,
    dst_bytes: u64,
    curr: Buffer,
    prev: Buffer,
    dst: Buffer,
    read: Buffer,
    params: Buffer,
    bind: BindGroup,
}

struct SharedWgpuEngine {
    device: Device,
    queue: Queue,
    pipeline: ComputePipeline,
    buffers: Option<GpuBuffers>,
}

impl SharedWgpuEngine {
    fn new() -> Result<Self, String> {
        let adapter = pollster::block_on(
            Instance::default().request_adapter(&RequestAdapterOptions::default()),
        )
        .ok_or_else(|| "no wgpu adapter available".to_owned())?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&DeviceDescriptor::default(), None))
                .map_err(|e| e.to_string())?;
        device.push_error_scope(ErrorFilter::Validation);
        let shader = device.create_shader_module(include_wgsl!("enhance.wgsl"));
        let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("RetroBox video enhance"),
            layout: None,
            module: &shader,
            entry_point: "main",
            compilation_options: Default::default(),
        });
        if let Some(err) = pollster::block_on(device.pop_error_scope()) {
            return Err(err.to_string());
        }
        Ok(Self {
            device,
            queue,
            pipeline,
            buffers: None,
        })
    }

    fn allocate(&self, curr_bytes: u64, prev_bytes: u64, dst_bytes: u64) -> GpuBuffers {
        let make = |size: u64, usage| {
            self.device.create_buffer(&BufferDescriptor {
                label: None,
                size: size.max(4),
                usage,
                mapped_at_creation: false,
            })
        };
        let curr = make(curr_bytes, BufferUsages::STORAGE | BufferUsages::COPY_DST);
        let prev = make(prev_bytes, BufferUsages::STORAGE | BufferUsages::COPY_DST);
        let dst = make(dst_bytes, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
        let read = make(dst_bytes, BufferUsages::MAP_READ | BufferUsages::COPY_DST);
        let params = make(32, BufferUsages::UNIFORM | BufferUsages::COPY_DST);
        let bind = self.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: curr.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: prev.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: dst.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        GpuBuffers {
            curr_bytes,
            prev_bytes,
            dst_bytes,
            curr,
            prev,
            dst,
            read,
            params,
            bind,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &mut self,
        curr_data: &[u8],
        prev_data: Option<&[u8]>,
        sw: u32,
        sh: u32,
        dw: u32,
        dh: u32,
        mode: u32,
        sharpness: u32,
        alpha: f32,
        split_y_px: u32,
    ) -> Result<Vec<u8>, EnhanceError> {
        let curr_bytes = sw as u64 * sh as u64 * 4;
        let prev_bytes = prev_data.map_or(4, |b| b.len() as u64);
        let dst_bytes = dw as u64 * dh as u64 * 4;
        let max_binding = self.device.limits().max_storage_buffer_binding_size as u64;
        if curr_bytes == 0
            || dst_bytes == 0
            || curr_data.len() as u64 != curr_bytes
            || curr_bytes > max_binding
            || dst_bytes > max_binding
        {
            return Err(EnhanceError::InvalidDimensions {
                width: dw,
                height: dh,
            });
        }

        if self.buffers.as_ref().map(|b| (b.curr_bytes, b.prev_bytes, b.dst_bytes))
            != Some((curr_bytes, prev_bytes, dst_bytes))
        {
            self.buffers = Some(self.allocate(curr_bytes, prev_bytes, dst_bytes));
        }

        let b = self.buffers.as_ref().unwrap();
        self.queue.write_buffer(&b.curr, 0, curr_data);
        if let Some(prev) = prev_data {
            self.queue.write_buffer(&b.prev, 0, prev);
        }
        let alpha_q16 = (alpha.clamp(0.0, 1.0) * 65536.0).round() as u32;
        let params: [u32; 8] = [
            sw,
            sh,
            dw,
            dh,
            mode,
            sharpness.min(100),
            alpha_q16,
            split_y_px,
        ];
        let param_bytes: Vec<u8> = params.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.queue.write_buffer(&b.params, 0, &param_bytes);

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &b.bind, &[]);
            pass.dispatch_workgroups(dw.div_ceil(8), dh.div_ceil(8), 1);
        }
        encoder.copy_buffer_to_buffer(&b.dst, 0, &b.read, 0, dst_bytes);
        self.queue.submit([encoder.finish()]);

        let slice = b.read.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(Maintain::Wait);
        rx.recv()
            .map_err(|e| EnhanceError::BackendFailure(e.to_string()))?
            .map_err(|e| EnhanceError::BackendFailure(e.to_string()))?;
        let out = slice.get_mapped_range().to_vec();
        b.read.unmap();
        Ok(out)
    }
}

pub struct PortableWgpuBackend {
    engine: Arc<Mutex<Option<SharedWgpuEngine>>>,
}

impl Default for PortableWgpuBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl PortableWgpuBackend {
    pub fn new() -> Self {
        let engine = std::panic::catch_unwind(SharedWgpuEngine::new)
            .ok()
            .and_then(Result::ok);
        Self {
            engine: Arc::new(Mutex::new(engine)),
        }
    }
}

impl EnhancementBackend for PortableWgpuBackend {
    fn backend_id(&self) -> &'static str {
        "portable.wgpu"
    }

    fn platform(&self) -> TargetPlatform {
        TargetPlatform::current()
    }

    fn probe_capabilities(&self) -> Result<EnhancementCaps, EnhanceError> {
        let guard = self.engine.lock().unwrap();
        if guard.is_none() {
            return Err(EnhanceError::CapabilityMissing(
                "wgpu compute adapter unavailable".into(),
            ));
        }
        Ok(EnhancementCaps {
            backend_id: self.backend_id(),
            display_name: "Portable wgpu (FSR1 / PixelArt / MCFI)",
            platform: self.platform(),
            supports_pixel_art: true,
            supports_spatial_sr: true,
            supports_quality_sr: true,
            supports_frame_gen: true,
            supports_temporal_aux: false,
            supports_zero_copy: false,
            prefers_fp16: false,
            max_input_extent: [4096, 4096],
            max_output_extent: [4096, 4096],
            priority: 30,
        })
    }

    fn create_super_res(
        &self,
        spec: &SuperResInputSpec,
        options: &EnhanceOptions,
    ) -> Result<Box<dyn SuperResPass>, EnhanceError> {
        if self.engine.lock().unwrap().is_none() {
            return Err(EnhanceError::CapabilityMissing("wgpu engine unavailable".into()));
        }
        Ok(Box::new(WgpuSuperResPass {
            engine: Arc::clone(&self.engine),
            spec: *spec,
            mode: options.super_res,
            sharpness: options.sharpness,
        }))
    }

    fn create_frame_interp(
        &self,
        spec: &FrameInterpInputSpec,
        _options: &EnhanceOptions,
    ) -> Result<Box<dyn FrameInterpPass>, EnhanceError> {
        if self.engine.lock().unwrap().is_none() {
            return Err(EnhanceError::CapabilityMissing("wgpu engine unavailable".into()));
        }
        Ok(Box::new(WgpuFrameInterpPass {
            engine: Arc::clone(&self.engine),
            spec: *spec,
            prev: None,
            curr: None,
        }))
    }
}

struct WgpuSuperResPass {
    engine: Arc<Mutex<Option<SharedWgpuEngine>>>,
    spec: SuperResInputSpec,
    mode: SuperResMode,
    sharpness: u32,
}

impl SuperResPass for WgpuSuperResPass {
    fn backend_id(&self) -> &'static str {
        "portable.wgpu"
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
                "portable.wgpu requires CPU RGBA payload".into(),
            ));
        };
        let t0 = Instant::now();
        let mode_id = match self.mode {
            SuperResMode::PixelArt => 1,
            SuperResMode::Spatial | SuperResMode::Quality | SuperResMode::Auto => 2,
            SuperResMode::Off => 0,
        };
        let (dw, dh) = (self.spec.output_width, self.spec.output_height);
        let mut guard = self.engine.lock().unwrap();
        let Some(engine) = guard.as_mut() else {
            return Err(EnhanceError::DeviceLost("wgpu engine dropped".into()));
        };
        let pixels = engine.dispatch(rgba, None, sw, sh, dw, dh, mode_id, self.sharpness, 0.0, 0)?;
        output.width = dw;
        output.height = dh;
        output.layout = PixelLayout::Rgba8Unorm;
        output.rgba_out = pixels;
        Ok(PassMetrics {
            pass_us: t0.elapsed().as_micros() as u64,
            used_zero_copy: false,
            used_gpu: true,
        })
    }

    fn reset_history(&mut self) {}
}

struct WgpuFrameInterpPass {
    engine: Arc<Mutex<Option<SharedWgpuEngine>>>,
    spec: FrameInterpInputSpec,
    prev: Option<Arc<Vec<u8>>>,
    curr: Option<Arc<Vec<u8>>>,
}

impl FrameInterpPass for WgpuFrameInterpPass {
    fn backend_id(&self) -> &'static str {
        "portable.wgpu"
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
                "portable.wgpu requires CPU RGBA payload".into(),
            ));
        };
        if w != self.spec.width || h != self.spec.height {
            return Err(EnhanceError::InvalidDimensions { width: w, height: h });
        }
        self.prev = self.curr.take();
        self.curr = Some(Arc::new(rgba.to_vec()));
        Ok(())
    }

    fn generate_intermediate(
        &mut self,
        alpha: f32,
        output: &mut FrameTarget,
    ) -> Result<PassMetrics, EnhanceError> {
        let (Some(prev), Some(curr)) = (&self.prev, &self.curr) else {
            return Err(EnhanceError::BackendFailure("missing keyframe pair".into()));
        };
        let t0 = Instant::now();
        let split_y = match self.spec.content_class {
            ContentClass::DualScreen { split_y_px, .. } => split_y_px,
            _ => 0,
        };
        let mut guard = self.engine.lock().unwrap();
        let Some(engine) = guard.as_mut() else {
            return Err(EnhanceError::DeviceLost("wgpu engine dropped".into()));
        };
        let pixels = engine.dispatch(
            curr,
            Some(prev),
            self.spec.width,
            self.spec.height,
            self.spec.width,
            self.spec.height,
            3,
            0,
            alpha,
            split_y,
        )?;
        output.width = self.spec.width;
        output.height = self.spec.height;
        output.layout = PixelLayout::Rgba8Unorm;
        output.rgba_out = pixels;
        Ok(PassMetrics {
            pass_us: t0.elapsed().as_micros() as u64,
            used_zero_copy: false,
            used_gpu: true,
        })
    }

    fn reset_history(&mut self) {
        self.prev = None;
        self.curr = None;
    }
}

/// 纯 CPU 兜底后端（保障任何无 GPU/无头环境均可执行超分与 MCFI 插帧）。
#[derive(Debug, Default)]
pub struct PortableCpuBackend;

impl EnhancementBackend for PortableCpuBackend {
    fn backend_id(&self) -> &'static str {
        "portable.cpu"
    }

    fn platform(&self) -> TargetPlatform {
        TargetPlatform::current()
    }

    fn probe_capabilities(&self) -> Result<EnhancementCaps, EnhanceError> {
        Ok(EnhancementCaps {
            backend_id: self.backend_id(),
            display_name: "Portable CPU Fallback",
            platform: self.platform(),
            supports_pixel_art: true,
            supports_spatial_sr: true,
            supports_quality_sr: false,
            supports_frame_gen: true,
            supports_temporal_aux: false,
            supports_zero_copy: false,
            prefers_fp16: false,
            max_input_extent: [4096, 4096],
            max_output_extent: [4096, 4096],
            priority: 10,
        })
    }

    fn create_super_res(
        &self,
        spec: &SuperResInputSpec,
        options: &EnhanceOptions,
    ) -> Result<Box<dyn SuperResPass>, EnhanceError> {
        Ok(Box::new(CpuSuperResPass {
            spec: *spec,
            mode: options.super_res,
            sharpness: options.sharpness,
        }))
    }

    fn create_frame_interp(
        &self,
        spec: &FrameInterpInputSpec,
        _options: &EnhanceOptions,
    ) -> Result<Box<dyn FrameInterpPass>, EnhanceError> {
        Ok(Box::new(CpuFrameInterpPass {
            spec: *spec,
            prev: None,
            curr: None,
        }))
    }
}

struct CpuSuperResPass {
    spec: SuperResInputSpec,
    mode: SuperResMode,
    sharpness: u32,
}

impl SuperResPass for CpuSuperResPass {
    fn backend_id(&self) -> &'static str {
        "portable.cpu"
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
            return Err(EnhanceError::CapabilityMissing("CPU backend requires RGBA buffer".into()));
        };
        let t0 = Instant::now();
        let pixels = cpu::upscale_cpu(
            rgba,
            sw,
            sh,
            self.spec.output_width,
            self.spec.output_height,
            self.mode,
            self.sharpness,
        )
        .ok_or(EnhanceError::InvalidDimensions {
            width: self.spec.output_width,
            height: self.spec.output_height,
        })?;
        output.width = self.spec.output_width;
        output.height = self.spec.output_height;
        output.layout = PixelLayout::Rgba8Unorm;
        output.rgba_out = pixels;
        Ok(PassMetrics {
            pass_us: t0.elapsed().as_micros() as u64,
            used_zero_copy: false,
            used_gpu: false,
        })
    }

    fn reset_history(&mut self) {}
}

struct CpuFrameInterpPass {
    spec: FrameInterpInputSpec,
    prev: Option<Arc<Vec<u8>>>,
    curr: Option<Arc<Vec<u8>>>,
}

impl FrameInterpPass for CpuFrameInterpPass {
    fn backend_id(&self) -> &'static str {
        "portable.cpu"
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
            return Err(EnhanceError::CapabilityMissing("CPU backend requires RGBA buffer".into()));
        };
        if w != self.spec.width || h != self.spec.height {
            return Err(EnhanceError::InvalidDimensions { width: w, height: h });
        }
        self.prev = self.curr.take();
        self.curr = Some(Arc::new(rgba.to_vec()));
        Ok(())
    }

    fn generate_intermediate(
        &mut self,
        alpha: f32,
        output: &mut FrameTarget,
    ) -> Result<PassMetrics, EnhanceError> {
        let (Some(prev), Some(curr)) = (&self.prev, &self.curr) else {
            return Err(EnhanceError::BackendFailure("missing keyframe pair".into()));
        };
        let t0 = Instant::now();
        let pixels = cpu::interpolate_cpu(
            prev,
            curr,
            self.spec.width,
            self.spec.height,
            alpha,
            self.spec.content_class,
        )
        .ok_or(EnhanceError::InvalidDimensions {
            width: self.spec.width,
            height: self.spec.height,
        })?;
        output.width = self.spec.width;
        output.height = self.spec.height;
        output.layout = PixelLayout::Rgba8Unorm;
        output.rgba_out = pixels;
        Ok(PassMetrics {
            pass_us: t0.elapsed().as_micros() as u64,
            used_zero_copy: false,
            used_gpu: false,
        })
    }

    fn reset_history(&mut self) {
        self.prev = None;
        self.curr = None;
    }
}
