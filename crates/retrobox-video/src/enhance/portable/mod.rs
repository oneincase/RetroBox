//! 全平台通用兜底增强后端：`PortableWgpuBackend`（WGSL 分级光流 + GPU 复古掩膜）与 `PortableCpuBackend`。

pub mod cpu;

use super::caps::{EnhancementCaps, TargetPlatform};
use super::options::{ContentClass, EnhanceOptions, SuperResMode};
use super::resource::{
    FrameInterpInputSpec, FrameMeta, FramePayload, FrameTarget, PassMetrics, PixelLayout,
    RetroFilterSpec, SuperResInputSpec,
};
use super::traits::{EnhanceError, EnhancementBackend, FrameInterpPass, SuperResPass};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;
use wgpu::*;

struct GpuBuffers {
    curr_bytes: u64,
    prev_bytes: u64,
    dst_bytes: u64,
    flow_bytes: u64,
    curr: Buffer,
    prev: Buffer,
    dst: Buffer,
    read: [Buffer; 2],
    params: Buffer,
    _flow0: Buffer,
    _flow1: Buffer,
    bind: BindGroup,
}

struct SharedWgpuEngine {
    device: Device,
    queue: Queue,
    bind_layout: BindGroupLayout,
    sr_pipeline: ComputePipeline,
    spatial: crate::graphics::spatial::SpatialPass,
    flow_coarse_pipeline: ComputePipeline,
    batch_flow: bool,
    flow_smooth_pipeline: ComputePipeline,
    warp_present_pipeline: ComputePipeline,
    buffers: Option<GpuBuffers>,
    read_idx: usize,
    fi_curr_is_uploaded: bool,
    fi_flow_dirty: bool,
}

fn compute_flow_dims(w: u32, h: u32) -> [u32; 2] {
    let div = if w > 1280 || h > 800 {
        4
    } else if w > 640 || h > 400 {
        2
    } else {
        1
    };
    let fw = w.div_ceil(div).clamp(8, 320);
    let fh = h.div_ceil(div).clamp(8, 240);
    [fw, fh]
}

impl SharedWgpuEngine {
    fn new() -> Result<Self, String> {
        #[cfg(test)]
        eprintln!("portable.wgpu: requesting adapter");
        let adapter = pollster::block_on(
            Instance::default().request_adapter(&RequestAdapterOptions::default()),
        )
        .ok_or_else(|| "no wgpu adapter available".to_owned())?;
        #[cfg(test)]
        eprintln!("portable.wgpu: requesting device on {:?}", adapter.get_info());
        let (device, queue) =
            pollster::block_on(adapter.request_device(&DeviceDescriptor::default(), None))
                .map_err(|e| e.to_string())?;
        #[cfg(test)]
        eprintln!("portable.wgpu: device ready, compiling shader");
        device.push_error_scope(ErrorFilter::Validation);
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("enhance.wgsl"),
            source: ShaderSource::Wgsl(concat!(include_str!("../../graphics/effects.wgsl"), include_str!("enhance.wgsl")).into()),
        });
        if let Some(err) = pollster::block_on(device.pop_error_scope()) {
            return Err(format!("enhance.wgsl shader compile error: {err}"));
        }
        device.push_error_scope(ErrorFilter::Validation);
        let bind_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("RetroBox enhance bind layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 2,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 3,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 4,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 5,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("RetroBox enhance pipeline layout"),
            bind_group_layouts: &[&bind_layout],
            push_constant_ranges: &[],
        });
        let make_pipe = |entry: &str, label: &str| {
            device.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: entry,
                compilation_options: Default::default(),
            })
        };
        let spatial = crate::graphics::spatial::SpatialPass::new(&device);
        let sr_pipeline = make_pipe("main_sr", "RetroBox enhance SR");
        let flow_coarse_pipeline = make_pipe("main_flow_coarse", "RetroBox enhance Flow Coarse");
        let flow_smooth_pipeline = make_pipe("main_flow_smooth", "RetroBox enhance Flow Smooth");
        let warp_present_pipeline = make_pipe("main_warp_present", "RetroBox enhance Warp");
        if let Some(err) = pollster::block_on(device.pop_error_scope()) {
            return Err(format!("enhance.wgsl pipeline error: {err}"));
        }
        Ok(Self {
            device,
            queue,
            bind_layout,
            sr_pipeline,
            spatial,
            flow_coarse_pipeline,
            batch_flow: adapter.get_info().device_type == DeviceType::Cpu,
            flow_smooth_pipeline,
            warp_present_pipeline,
            buffers: None,
            read_idx: 0,
            fi_curr_is_uploaded: false,
            fi_flow_dirty: true,
        })
    }

    fn allocate(&self, curr_bytes: u64, prev_bytes: u64, dst_bytes: u64, flow_bytes: u64) -> GpuBuffers {
        let make = |size: u64, usage| {
            self.device.create_buffer(&BufferDescriptor {
                label: None,
                size: size.max(16),
                usage,
                mapped_at_creation: false,
            })
        };
        let curr = make(
            curr_bytes,
            BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        );
        let prev = make(prev_bytes, BufferUsages::STORAGE | BufferUsages::COPY_DST);
        let dst = make(dst_bytes, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
        let read = [
            make(dst_bytes, BufferUsages::MAP_READ | BufferUsages::COPY_DST),
            make(dst_bytes, BufferUsages::MAP_READ | BufferUsages::COPY_DST),
        ];
        let params = make(64, BufferUsages::UNIFORM | BufferUsages::COPY_DST);
        let flow0 = make(flow_bytes, BufferUsages::STORAGE);
        let flow1 = make(flow_bytes, BufferUsages::STORAGE);
        let bind = self.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &self.bind_layout,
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
                BindGroupEntry {
                    binding: 4,
                    resource: flow0.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 5,
                    resource: flow1.as_entire_binding(),
                },
            ],
        });
        GpuBuffers {
            curr_bytes,
            prev_bytes,
            dst_bytes,
            flow_bytes,
            curr,
            prev,
            dst,
            read,
            params,
            _flow0: flow0,
            _flow1: flow1,
            bind,
        }
    }

    fn ensure_buffers(
        &mut self,
        curr_bytes: u64,
        prev_bytes: u64,
        dst_bytes: u64,
        flow_bytes: u64,
    ) -> Result<(), EnhanceError> {
        let max_binding = self.device.limits().max_storage_buffer_binding_size as u64;
        if curr_bytes == 0
            || dst_bytes == 0
            || curr_bytes > max_binding
            || prev_bytes > max_binding
            || dst_bytes > max_binding
            || flow_bytes > max_binding
        {
            return Err(EnhanceError::InvalidDimensions {
                width: 0,
                height: 0,
            });
        }
        if self
            .buffers
            .as_ref()
            .map(|b| (b.curr_bytes, b.prev_bytes, b.dst_bytes, b.flow_bytes))
            != Some((curr_bytes, prev_bytes, dst_bytes, flow_bytes))
        {
            self.spatial.reset_source();
            self.buffers = Some(self.allocate(curr_bytes, prev_bytes, dst_bytes, flow_bytes));
            self.fi_curr_is_uploaded = false;
            self.fi_flow_dirty = true;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn write_params(
        &self,
        b: &GpuBuffers,
        sw: u32,
        sh: u32,
        dw: u32,
        dh: u32,
        mode: u32,
        sharpness: u32,
        alpha: f32,
        split_y_px: u32,
        retro: RetroFilterSpec,
        flow_dims: [u32; 2],
    ) {
        let alpha_q16 = (alpha.clamp(0.0, 1.0) * 65536.0).round() as u32;
        let params: [u32; 16] = [
            sw,
            sh,
            dw,
            dh,
            mode,
            sharpness.min(100),
            alpha_q16,
            split_y_px,
            retro.effect,
            retro.strength,
            retro.vis_width,
            retro.vis_height,
            flow_dims[0],
            flow_dims[1],
            0,
            0,
        ];
        let mut param_bytes = [0u8; 64];
        for (dst, v) in param_bytes.chunks_exact_mut(4).zip(params) {
            dst.copy_from_slice(&v.to_le_bytes());
        }
        self.queue.write_buffer(&b.params, 0, &param_bytes);
    }

    fn readback_dst(&self, b: &GpuBuffers, read_idx: usize) -> Result<Vec<u8>, EnhanceError> {
        let read_buf = &b.read[read_idx & 1];
        let slice = read_buf.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(Maintain::Wait);
        rx.recv()
            .map_err(|e| EnhanceError::BackendFailure(e.to_string()))?
            .map_err(|e| EnhanceError::BackendFailure(e.to_string()))?;
        let out = slice.get_mapped_range().to_vec();
        read_buf.unmap();
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_sr(
        &mut self,
        curr_data: &[u8],
        sw: u32,
        sh: u32,
        dw: u32,
        dh: u32,
        mode: u32,
        sharpness: u32,
        retro: RetroFilterSpec,
    ) -> Result<Vec<u8>, EnhanceError> {
        let curr_bytes = sw as u64 * sh as u64 * 4;
        let dst_bytes = dw as u64 * dh as u64 * 4;
        if curr_data.len() as u64 != curr_bytes {
            return Err(EnhanceError::InvalidDimensions {
                width: dw,
                height: dh,
            });
        }
        let flow_dims = compute_flow_dims(dw, dh);
        let flow_bytes = flow_dims[0] as u64 * flow_dims[1] as u64 * 16;
        let prev_bytes = self
            .buffers
            .as_ref()
            .map_or(curr_bytes.max(16), |b| b.prev_bytes.max(curr_bytes));
        self.ensure_buffers(curr_bytes, prev_bytes, dst_bytes, flow_bytes)?;

        let read_idx = self.read_idx & 1;
        self.read_idx = read_idx ^ 1;
        let b = self.buffers.as_ref().unwrap();
        self.queue.write_buffer(&b.curr, 0, curr_data);
        self.fi_curr_is_uploaded = false;
        self.fi_flow_dirty = true;
        self.write_params(
            b,
            sw,
            sh,
            dw,
            dh,
            mode,
            sharpness,
            0.0,
            0,
            retro,
            flow_dims,
        );

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.sr_pipeline);
            pass.set_bind_group(0, &b.bind, &[]);
            pass.dispatch_workgroups(dw.div_ceil(8), dh.div_ceil(8), 1);
        }
        let result = self.spatial.encode(&self.device, &self.queue, &mut encoder, &b.dst,
            [dw, dh, retro.effect, retro.strength, retro.vis_width, retro.vis_height, retro.time.step, retro.time.phase],retro.time.regions);
        encoder.copy_buffer_to_buffer(result, 0, &b.read[read_idx], 0, dst_bytes);
        #[cfg(test)]
        eprintln!("portable.wgpu: submitting compute commands");
        self.queue.submit([encoder.finish()]);
        self.readback_dst(self.buffers.as_ref().unwrap(), read_idx)
    }

    fn push_fi_keyframe(&mut self, rgba: &[u8], w: u32, h: u32) -> Result<(), EnhanceError> {
        let bytes = w as u64 * h as u64 * 4;
        if rgba.len() as u64 != bytes {
            return Err(EnhanceError::InvalidDimensions { width: w, height: h });
        }
        let flow_dims = compute_flow_dims(w, h);
        let flow_bytes = flow_dims[0] as u64 * flow_dims[1] as u64 * 16;
        self.ensure_buffers(bytes, bytes, bytes, flow_bytes)?;

        let b = self.buffers.as_ref().unwrap();
        if self.fi_curr_is_uploaded {
            let mut encoder = self.device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(&b.curr, 0, &b.prev, 0, bytes);
            self.queue.submit([encoder.finish()]);
        }
        self.queue.write_buffer(&b.curr, 0, rgba);
        self.fi_curr_is_uploaded = true;
        self.fi_flow_dirty = true;
        Ok(())
    }

    fn encode_fi_flow_if_dirty(
        &mut self,
        flow_dims: [u32; 2],
        alpha: f32,
        encoder: &mut CommandEncoder,
    ) {
        if !self.fi_flow_dirty || alpha >= 0.999 {
            return;
        }
        let b = self.buffers.as_ref().unwrap();
        // Software adapters execute up to 120 block comparisons per flow cell.
        // Bound each submission without reducing the search radius or resolution.
        let encode_coarse = |enc: &mut CommandEncoder, rows: u32| {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.flow_coarse_pipeline);
            pass.set_bind_group(0, &b.bind, &[]);
            pass.dispatch_workgroups(flow_dims[0].div_ceil(8), rows.div_ceil(8), 1);
        };
        if self.batch_flow {
            const ROWS: u32 = 16;
            // EnhanceParams.flow_start_y immediately follows the two flow dimensions.
            const OFFSET: u64 = 14 * 4;
            for y in (0..flow_dims[1]).step_by(ROWS as usize) {
                self.queue.write_buffer(&b.params, OFFSET, &y.to_le_bytes());
                let mut batch = self.device.create_command_encoder(&Default::default());
                encode_coarse(&mut batch, ROWS.min(flow_dims[1] - y));
                #[cfg(test)]
                eprintln!("portable.wgpu: coarse flow starting at row {y}");
                let submission = self.queue.submit([batch.finish()]);
                self.device
                    .poll(Maintain::WaitForSubmissionIndex(submission));
            }
            self.queue
                .write_buffer(&b.params, OFFSET, &0u32.to_le_bytes());
        } else {
            encode_coarse(encoder, flow_dims[1]);
        }
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.flow_smooth_pipeline);
            pass.set_bind_group(0, &b.bind, &[]);
            pass.dispatch_workgroups(flow_dims[0].div_ceil(8), flow_dims[1].div_ceil(8), 1);
        }
        self.fi_flow_dirty = false;
    }

    fn dispatch_fi(
        &mut self,
        w: u32,
        h: u32,
        alpha: f32,
        split_y_px: u32,
        retro: RetroFilterSpec,
    ) -> Result<Vec<u8>, EnhanceError> {
        let bytes = w as u64 * h as u64 * 4;
        let flow_dims = compute_flow_dims(w, h);
        let flow_bytes = flow_dims[0] as u64 * flow_dims[1] as u64 * 16;
        self.ensure_buffers(bytes, bytes, bytes, flow_bytes)?;

        let read_idx = self.read_idx & 1;
        self.read_idx = read_idx ^ 1;
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let b = self.buffers.as_ref().unwrap();
            self.write_params(b, w, h, w, h, 3, 0, alpha, split_y_px, retro, flow_dims);
        }
        self.encode_fi_flow_if_dirty(flow_dims, alpha, &mut encoder);
        {
            let b = self.buffers.as_ref().unwrap();
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&self.warp_present_pipeline);
                pass.set_bind_group(0, &b.bind, &[]);
                pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
            }
            let result = self.spatial.encode(&self.device, &self.queue, &mut encoder, &b.dst,
                [w, h, retro.effect, retro.strength, retro.vis_width, retro.vis_height, retro.time.step, retro.time.phase], retro.time.regions);
            encoder.copy_buffer_to_buffer(result, 0, &b.read[read_idx], 0, bytes);
        }
        #[cfg(test)]
        eprintln!("portable.wgpu: submitting warp and readback");
        self.queue.submit([encoder.finish()]);
        self.readback_dst(self.buffers.as_ref().unwrap(), read_idx)
    }

    /// 批量双 staging 异步重叠调度多个插帧相位，减少多相位之间串行 `Maintain::Wait` 气泡。
    fn dispatch_fi_batch(
        &mut self,
        w: u32,
        h: u32,
        split_y_px: u32,
        items: &[(f32, RetroFilterSpec)],
    ) -> Result<Vec<Vec<u8>>, EnhanceError> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        if items.len() == 1 {
            return Ok(vec![self.dispatch_fi(
                w,
                h,
                items[0].0,
                split_y_px,
                items[0].1,
            )?]);
        }
        let bytes = w as u64 * h as u64 * 4;
        let flow_dims = compute_flow_dims(w, h);
        let flow_bytes = flow_dims[0] as u64 * flow_dims[1] as u64 * 16;
        self.ensure_buffers(bytes, bytes, bytes, flow_bytes)?;

        let mut results: Vec<Vec<u8>> = vec![Vec::new(); items.len()];
        let mut in_flight: [Option<(usize, mpsc::Receiver<Result<(), BufferAsyncError>>)>; 2] =
            [None, None];
        let mut slot_base = self.read_idx & 1;

        let drain_slot = |device: &Device,
                              b: &GpuBuffers,
                              slot: usize,
                              entry: Option<(usize, mpsc::Receiver<Result<(), BufferAsyncError>>)>,
                              out: &mut [Vec<u8>]|
         -> Result<(), EnhanceError> {
            let Some((idx, rx)) = entry else {
                return Ok(());
            };
            device.poll(Maintain::Wait);
            rx.recv()
                .map_err(|e| EnhanceError::BackendFailure(e.to_string()))?
                .map_err(|e| EnhanceError::BackendFailure(e.to_string()))?;
            let read_buf = &b.read[slot];
            out[idx] = read_buf.slice(..).get_mapped_range().to_vec();
            read_buf.unmap();
            Ok(())
        };

        for (item_idx, &(alpha, retro)) in items.iter().enumerate() {
            let slot = slot_base & 1;
            slot_base ^= 1;
            if let Some(pending) = in_flight[slot].take() {
                let res = {
                    let b = self.buffers.as_ref().unwrap();
                    drain_slot(&self.device, b, slot, Some(pending), &mut results)
                };
                if let Err(err) = res {
                    for (rem_slot, rem) in in_flight.iter_mut().enumerate() {
                        if let Some((_idx, rx)) = rem.take() {
                            self.device.poll(Maintain::Wait);
                            let _ = rx.recv();
                            self.buffers.as_ref().unwrap().read[rem_slot].unmap();
                        }
                    }
                    return Err(err);
                }
            }

            let mut encoder = self.device.create_command_encoder(&Default::default());
            {
                let b = self.buffers.as_ref().unwrap();
                self.write_params(b, w, h, w, h, 3, 0, alpha, split_y_px, retro, flow_dims);
            }
            self.encode_fi_flow_if_dirty(flow_dims, alpha, &mut encoder);
            let rx = {
                let b = self.buffers.as_ref().unwrap();
                {
                    let mut pass = encoder.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&self.warp_present_pipeline);
                    pass.set_bind_group(0, &b.bind, &[]);
                    pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
                }
                let result = self.spatial.encode(&self.device, &self.queue, &mut encoder, &b.dst,
                    [w, h, retro.effect, retro.strength, retro.vis_width, retro.vis_height, retro.time.step, retro.time.phase], retro.time.regions);
                encoder.copy_buffer_to_buffer(result, 0, &b.read[slot], 0, bytes);
                self.queue.submit([encoder.finish()]);
                let (tx, rx) = mpsc::channel();
                b.read[slot].slice(..).map_async(MapMode::Read, move |res| {
                    let _ = tx.send(res);
                });
                rx
            };
            in_flight[slot] = Some((item_idx, rx));
        }

        self.read_idx = slot_base;
        let drain_order = [slot_base, slot_base ^ 1];
        for slot in drain_order {
            if let Some(pending) = in_flight[slot].take() {
                let b = self.buffers.as_ref().unwrap();
                drain_slot(&self.device, b, slot, Some(pending), &mut results)?;
            }
        }
        Ok(results)
    }

    fn release_resources(&mut self) {
        self.buffers = None;
        self.spatial.reset_source();
        self.fi_curr_is_uploaded = false;
        self.fi_flow_dirty = true;
    }
}

#[test]
fn batched_flow_matches_single_dispatch_across_partial_rows() {
    let mut engine = match SharedWgpuEngine::new() {
        Ok(engine) => engine,
        Err(e) if e == "no wgpu adapter available" => return,
        Err(e) => panic!("{e}"),
    };
    let (w, h) = (39u32, 37u32);
    for offset in [0, 2] {
        let pixels: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let value = if (14..20).contains(&(i % w + offset)) {
                    220
                } else {
                    20
                };
                [value, (i / w) as u8, 10, 255]
            })
            .collect();
        engine.push_fi_keyframe(&pixels, w, h).unwrap();
    }
    let mut render = |batch| {
        engine.batch_flow = batch;
        engine.fi_flow_dirty = true;
        engine
            .dispatch_fi(w, h, 0.5, 0, RetroFilterSpec::default())
            .unwrap()
    };
    let single = render(false);
    assert!(single.chunks_exact(4).any(|p| p[0] > 100));
    assert_eq!(render(true), single);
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
            display_name: "Portable wgpu (FSR1 / PixelArt / Pyramid MCFI)",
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
            gpu_synced: false,
        }))
    }

    fn release_resources(&self) {
        if let Ok(mut guard) = self.engine.lock() {
            if let Some(engine) = guard.as_mut() {
                engine.release_resources();
            }
        }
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
            SuperResMode::Spatial | SuperResMode::Auto => 2,
            SuperResMode::Quality => 4,
            SuperResMode::Off => 0,
        };
        let (dw, dh) = (self.spec.output_width, self.spec.output_height);
        let retro = output.retro;
        let mut guard = self.engine.lock().unwrap();
        let Some(engine) = guard.as_mut() else {
            return Err(EnhanceError::DeviceLost("wgpu engine dropped".into()));
        };
        let pixels = engine.dispatch_sr(rgba, sw, sh, dw, dh, mode_id, self.sharpness, retro)?;
        output.width = dw;
        output.height = dh;
        output.layout = PixelLayout::Rgba8Unorm;
        output.retro_applied_on_gpu = crate::graphics::effects::active(
            retro.effect, retro.strength, [retro.vis_width, retro.vis_height], [output.width, output.height],
        );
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
    gpu_synced: bool,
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
        let (rgba_arc, w, h) = match frame {
            FramePayload::CpuBuffer {
                data,
                width,
                height,
                layout: PixelLayout::Rgba8Unorm,
                ..
            } => (Arc::clone(data), *width, *height),
            _ => {
                return Err(EnhanceError::CapabilityMissing(
                    "portable.wgpu requires CPU RGBA payload".into(),
                ));
            }
        };
        if w != self.spec.width || h != self.spec.height {
            return Err(EnhanceError::InvalidDimensions { width: w, height: h });
        }
        self.prev = self.curr.take();
        self.curr = Some(rgba_arc);
        let curr_slice = self.curr.as_ref().unwrap();
        if let Ok(mut guard) = self.engine.lock() {
            if let Some(engine) = guard.as_mut() {
                if engine.push_fi_keyframe(curr_slice, w, h).is_ok() {
                    self.gpu_synced = true;
                    return Ok(());
                }
            }
        }
        self.gpu_synced = false;
        Ok(())
    }

    fn generate_intermediate(
        &mut self,
        alpha: f32,
        output: &mut FrameTarget,
    ) -> Result<PassMetrics, EnhanceError> {
        let Some(curr) = &self.curr else {
            return Err(EnhanceError::BackendFailure("missing keyframe".into()));
        };
        if alpha < 0.999 && self.prev.is_none() {
            return Err(EnhanceError::BackendFailure("missing keyframe pair".into()));
        }
        let t0 = Instant::now();
        let split_y = match self.spec.content_class {
            ContentClass::DualScreen { split_y_px, .. } => split_y_px,
            _ => 0,
        };
        let retro = output.retro;
        let mut guard = self.engine.lock().unwrap();
        let Some(engine) = guard.as_mut() else {
            return Err(EnhanceError::DeviceLost("wgpu engine dropped".into()));
        };
        // 若中间曾运行 SR pass 覆写了共享 `curr` 缓冲，或尚未同步两帧，补齐两帧上传。
        if !self.gpu_synced || !engine.fi_curr_is_uploaded {
            if let Some(prev) = &self.prev {
                engine.push_fi_keyframe(prev, self.spec.width, self.spec.height)?;
            }
            engine.push_fi_keyframe(curr, self.spec.width, self.spec.height)?;
            self.gpu_synced = true;
        }
        let pixels = engine.dispatch_fi(self.spec.width, self.spec.height, alpha, split_y, retro)?;
        output.width = self.spec.width;
        output.height = self.spec.height;
        output.layout = PixelLayout::Rgba8Unorm;
        output.retro_applied_on_gpu = crate::graphics::effects::active(
            retro.effect, retro.strength, [retro.vis_width, retro.vis_height], [output.width, output.height],
        );
        output.rgba_out = pixels;
        Ok(PassMetrics {
            pass_us: t0.elapsed().as_micros() as u64,
            used_zero_copy: false,
            used_gpu: true,
        })
    }

    fn generate_intermediates(
        &mut self,
        alphas: &[f32],
        outputs: &mut [FrameTarget],
    ) -> Vec<Result<PassMetrics, EnhanceError>> {
        if alphas.len() <= 1 || alphas.len() != outputs.len() {
            return alphas
                .iter()
                .zip(outputs.iter_mut())
                .map(|(&alpha, target)| self.generate_intermediate(alpha, target))
                .collect();
        }
        let Some(curr) = &self.curr else {
            return (0..outputs.len())
                .map(|_| Err(EnhanceError::BackendFailure("missing keyframe".into())))
                .collect();
        };
        if alphas.iter().any(|&a| a < 0.999) && self.prev.is_none() {
            return (0..outputs.len())
                .map(|_| Err(EnhanceError::BackendFailure("missing keyframe pair".into())))
                .collect();
        }
        let t0 = Instant::now();
        let split_y = match self.spec.content_class {
            ContentClass::DualScreen { split_y_px, .. } => split_y_px,
            _ => 0,
        };
        let mut guard = self.engine.lock().unwrap();
        let Some(engine) = guard.as_mut() else {
            return (0..outputs.len())
                .map(|_| Err(EnhanceError::DeviceLost("wgpu engine dropped".into())))
                .collect();
        };
        if !self.gpu_synced || !engine.fi_curr_is_uploaded {
            if let Some(prev) = &self.prev {
                if let Err(err) = engine.push_fi_keyframe(prev, self.spec.width, self.spec.height) {
                    return (0..outputs.len())
                        .map(|_| Err(EnhanceError::BackendFailure(err.to_string())))
                        .collect();
                }
            }
            if let Err(err) = engine.push_fi_keyframe(curr, self.spec.width, self.spec.height) {
                return (0..outputs.len())
                    .map(|_| Err(EnhanceError::BackendFailure(err.to_string())))
                    .collect();
            }
            self.gpu_synced = true;
        }
        let items: Vec<(f32, RetroFilterSpec)> = alphas
            .iter()
            .zip(outputs.iter())
            .map(|(&a, o)| (a, o.retro))
            .collect();
        match engine.dispatch_fi_batch(self.spec.width, self.spec.height, split_y, &items) {
            Ok(frames) => {
                let per_us = (t0.elapsed().as_micros() as u64 / frames.len() as u64).max(1);
                frames
                    .into_iter()
                    .zip(outputs.iter_mut())
                    .map(|(pixels, output)| {
                        output.width = self.spec.width;
                        output.height = self.spec.height;
                        output.layout = PixelLayout::Rgba8Unorm;
                        output.retro_applied_on_gpu = crate::graphics::effects::active(
                            output.retro.effect,
                            output.retro.strength,
                            [output.retro.vis_width, output.retro.vis_height],
                            [output.width, output.height],
                        );
                        output.rgba_out = pixels;
                        Ok(PassMetrics {
                            pass_us: per_us,
                            used_zero_copy: false,
                            used_gpu: true,
                        })
                    })
                    .collect()
            }
            Err(err) => (0..outputs.len())
                .map(|_| Err(EnhanceError::BackendFailure(err.to_string())))
                .collect(),
        }
    }

    fn reset_history(&mut self) {
        self.prev = None;
        self.curr = None;
        self.gpu_synced = false;
        if let Ok(mut guard) = self.engine.lock() {
            if let Some(engine) = guard.as_mut() {
                engine.fi_curr_is_uploaded = false;
                engine.fi_flow_dirty = true;
            }
        }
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
        let Some(curr) = &self.curr else {
            return Err(EnhanceError::BackendFailure("missing keyframe".into()));
        };
        if alpha < 0.999 && self.prev.is_none() {
            return Err(EnhanceError::BackendFailure("missing keyframe pair".into()));
        }
        let t0 = Instant::now();
        let pixels = if alpha >= 0.999 {
            curr.as_ref().clone()
        } else {
            cpu::interpolate_cpu(
                self.prev.as_ref().unwrap(),
                curr,
                self.spec.width,
                self.spec.height,
                alpha,
                self.spec.content_class,
            )
            .ok_or(EnhanceError::InvalidDimensions {
                width: self.spec.width,
                height: self.spec.height,
            })?
        };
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
