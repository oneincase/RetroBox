//! One optional scratch buffer per renderer, reused across output frames.
use wgpu::*;

pub(crate) struct SpatialPass {
    pipeline: ComputePipeline,
    params: Buffer,
    scratch: Option<Buffer>,
    bind: Option<BindGroup>,
}

impl SpatialPass {
    pub(crate) fn new(device: &Device) -> Self {
        let shader = device.create_shader_module(include_wgsl!("spatial.wgsl"));
        let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("RetroBox spatial display"),
            layout: None,
            module: &shader,
            entry_point: "main",
            compilation_options: Default::default(),
        });
        let params = device.create_buffer(&BufferDescriptor {
            label: None,
            size: 80,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            params,
            scratch: None,
            bind: None,
        }
    }

    // Both renderers replace their output buffer when frame dimensions change.
    pub(crate) fn reset_source(&mut self) {
        self.bind = None;
    }

    pub(crate) fn encode<'a>(
        &'a mut self,
        device: &Device,
        queue: &Queue,
        encoder: &mut CommandEncoder,
        src: &'a Buffer,
        params: [u32; 8],
        regions: super::regions::Regions,
    ) -> &'a Buffer {
        let [w, h, id, strength, ..] = params;
        if !(super::effects::spatial(id) || super::effects::temporal(id)) || strength == 0 {
            return src;
        }
        let bytes = w as u64 * h as u64 * 4;
        if self.scratch.as_ref().is_none_or(|b| b.size() < bytes) {
            self.bind = None;
            self.scratch = Some(device.create_buffer(&BufferDescriptor {
                label: Some("Spatial output"),
                size: bytes.max(16),
                usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }));
        }
        let dst = self.scratch.as_ref().unwrap();
        let mut data = [0; 80];
        for (chunk, v) in data.chunks_exact_mut(4).zip(
            params
                .into_iter()
                .chain(regions.pixels(w, h).into_iter().flatten()),
        ) {
            chunk.copy_from_slice(&v.to_le_bytes());
        }
        queue.write_buffer(&self.params, 0, &data);
        let bind = self.bind.get_or_insert_with(|| {
            device.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: src.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: dst.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 2,
                        resource: self.params.as_entire_binding(),
                    },
                ],
            })
        });
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        dst
    }
}

/// Map a displayed pointer back to the undistorted source. Black corners are not clickable.
pub fn curved_uv(x: f32, y: f32, strength: u32) -> Option<(f32, f32)> {
    let (u, v) = (x * 2. - 1., y * 2. - 1.);
    let k = 0.5 + 0.045 * (strength.min(100) as f32 * 0.01) * (u * u + v * v);
    let (x, y) = (0.5 + u * k, 0.5 + v * k);
    ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some((x, y))
}

pub(super) fn apply(dst: &mut [u8], vis: [u32; 2], size: [u32; 2], id: u32, strength: u32) {
    apply_regions(dst, vis, size, id, strength, Default::default())
}
pub(super) fn apply_regions(
    dst: &mut [u8],
    vis: [u32; 2],
    size: [u32; 2],
    id: u32,
    strength: u32,
    regions: super::regions::Regions,
) {
    let rects = regions.pixels(size[0], size[1]);
    use super::smoothstep_scalar as smooth;
    if !super::effects::spatial(id) || strength == 0 {
        return;
    }
    let (w, h) = (size[0] as i32, size[1] as i32);
    let src = dst.to_vec();
    let luma = |c: [f32; 3]| c[0] * 0.299 + c[1] * 0.587 + c[2] * 0.114;
    let a = strength.min(100) as f32 * 0.01;
    for (y, row) in dst.chunks_exact_mut(w as usize * 4).enumerate() {
        let y = y as i32;
        let v = (y as f32 + 0.5) / h as f32;
        let scan = smooth(1., 2., h as f32 / vis[1] as f32)
            * smooth(0.45, 1., (v * vis[1] as f32).fract());
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let x = x as i32;
            let Some(rect) = super::regions::bounds(&rects, x as u32, y as u32) else {
                continue;
            };
            let [l, t, r, b] = rect.map(|v| v as i32);
            let fetch = |i: i32, j: i32| {
                let (i, j) = (i.clamp(l, r - 1), j.clamp(t, b - 1));
                let (i, j) =
                    if rect != rects[0] && super::regions::inside(rects[0], i as u32, j as u32) {
                        (x, y)
                    } else {
                        (i, j)
                    };
                let n = ((j * w + i) * 4) as usize;
                [src[n], src[n + 1], src[n + 2]].map(|v| v as f32 / 255.)
            };
            let c = fetch(x, y);
            let mut out = [0.; 3];
            if id == 8 {
                let mut glow = [0.; 3];
                for j in -1i32..=1 {
                    for i in -1i32..=1 {
                        let t = fetch(x + i, y + j);
                        let weight = ((2 - i.abs()) * (2 - j.abs())) as f32 / 16.
                            * smooth(0.45, 0.9, luma(t));
                        for k in 0..3 {
                            glow[k] += t[k] * weight;
                        }
                    }
                }
                for k in 0..3 {
                    out[k] = c[k] * (1. - 0.36 * a * scan) + (1. - c[k]) * glow[k] * 0.95 * a;
                }
            } else if id == 9 {
                let mut chroma = [0.; 3];
                for i in -2i32..=2 {
                    let t = fetch(x + i, y);
                    let weight = (3 - i.abs() - i.min(0)) as f32 / 12.;
                    for k in 0..3 {
                        chroma[k] += weight * (t[k] - luma(t));
                    }
                }
                for k in 0..3 {
                    out[k] = c[k] + a * (luma(c) + chroma[k] - c[k]);
                }
            } else {
                let u = ((x - l) as f32 + 0.5) / (r - l) as f32;
                let v = ((y - t) as f32 + 0.5) / (b - t) as f32;
                if let Some((sx, sy)) = curved_uv(u, v, strength) {
                    let (fx, fy) = (
                        l as f32 + sx * (r - l) as f32 - 0.5,
                        t as f32 + sy * (b - t) as f32 - 0.5,
                    );
                    let (i, j) = (fx.floor() as i32, fy.floor() as i32);
                    let (dx, dy) = (fx - i as f32, fy - j as f32);
                    let shade = 1. - 0.2 * a * ((2. * u - 1.).powi(2) + (2. * v - 1.).powi(2));
                    for (ox, oy, t) in [
                        (0, 0, (1. - dx) * (1. - dy)),
                        (1, 0, dx * (1. - dy)),
                        (0, 1, (1. - dx) * dy),
                        (1, 1, dx * dy),
                    ] {
                        let sample = fetch(i + ox, j + oy);
                        for k in 0..3 {
                            out[k] += sample[k] * t * shade;
                        }
                    }
                }
            }
            for (ch, val) in px.iter_mut().zip(out) {
                *ch = (val * 255.).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glow_spreads_highlights_and_composite_preserves_monochrome_edges() {
        let mut spot = [0, 0, 0, 255].repeat(81);
        spot[160..163].fill(255);
        let mut mono = spot.clone();
        apply(&mut mono, [9, 9], [9, 9], 9, 100);
        assert_eq!(mono, spot);
        apply(&mut spot, [9, 9], [9, 9], 8, 100);
        assert!(spot[156] > 0 && spot[124] > 0);
        assert_eq!(spot[152], 0);
        let mut color = [255, 0, 0, 255].repeat(9);
        color.extend([0, 0, 255, 255].repeat(9));
        apply(&mut color, [18, 1], [18, 1], 9, 100);
        assert!(color[36] > 0 && color[34] > 0);
        assert_eq!(&color[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn curvature_matches_pointer() {
        assert_eq!(curved_uv(0.5, 0.5, 100), Some((0.5, 0.5)));
        assert_eq!(curved_uv(0., 0., 100), None);
        assert_eq!(curved_uv(0., 0., 0), Some((0., 0.)));
        let mut gradient: Vec<u8> = (0..101).flat_map(|x| [x * 2, 0, 0, 255]).collect();
        apply(&mut gradient, [101, 1], [101, 1], 10, 100);
        assert_eq!(gradient[0], 0);
        assert_eq!(gradient[200], 100);
        let u = 75.5 / 101.;
        let (sx, _) = curved_uv(u, 0.5, 100).unwrap();
        assert!(sx > u);
        let expected = (sx * 101. - 0.5) * 2. * (1. - 0.2 * (2. * u - 1.).powi(2));
        assert!((gradient[300] as f32 - expected).abs() < 1.);
        for id in 8..=10 {
            let mut plain = gradient.clone();
            apply(&mut plain, [101, 1], [101, 1], id, 0);
            assert_eq!(plain, gradient);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires Metal and native IOSurface"]
    fn metal_native_spatial_interpolates_before_display() {
        use crate::enhance::*;
        use std::sync::Arc;
        let opts = EnhanceOptions {
            backend: BackendPreference::PlatformNative,
            super_res: SuperResMode::Off,
            frame_gen: FrameGenMode::Fixed2x,
            thermal_policy: ThermalPolicy::Locked,
            latency_policy: LatencyPolicy::Standard,
            sharpness: 0,
            ..Default::default()
        };
        let render = |id| {
            let mut pipe = EnhancementPipeline::new(build_default_registry());
            let mut frames = vec![];
            for seq in 0..2 {
                let mut buf = [16, 24, 32, 255].repeat(64 * 64);
                for y in 20..44 {
                    for x in (16 + seq * 4)..(36 + seq * 4) {
                        let i = 4 * (y * 64 + x);
                        buf[i..i + 4].copy_from_slice(&[255, 230, 100, 255]);
                    }
                }
                let src = FramePayload::from_rgba(Arc::new(buf), 64, 64);
                let meta = FrameMeta {
                    frame_seq: seq as u64 + 1,
                    pts_ns: seq as u64 * 16_666_667,
                    nominal_fps: 60.,
                    reset_epoch: 1,
                    ..Default::default()
                };
                let retro = RetroFilterSpec {
                    effect: id,
                    strength: 75,
                    vis_width: 64,
                    vis_height: 64,
                    time: Default::default(),
                };
                let out = pipe.process_frame_with_options(
                    &src,
                    &meta,
                    [64, 64],
                    opts,
                    false,
                    retro,
                    true,
                );
                if seq == 0 {
                    continue;
                }
                assert_eq!(out.frames.len(), 2);
                for frame in out.frames {
                    assert!(frame.rgba.is_empty());
                    assert_eq!(frame.retro_applied_on_gpu, id != 0);
                    let Some(NativeTextureHandle::AppleMetal { io_surface_ptr, .. }) =
                        frame.native_handle
                    else {
                        panic!("expected IOSurface")
                    };
                    frames.push(macos::readback_iosurface_rgba(io_surface_ptr, 64, 64).unwrap());
                }
            }
            frames
        };
        let clean = render(0);
        for id in 8..=10 {
            for (mut expected, actual) in clean.clone().into_iter().zip(render(id)) {
                apply(&mut expected, [64, 64], [64, 64], id, 75);
                assert!(
                    expected.iter().zip(actual).all(|(a, b)| a.abs_diff(b) <= 2),
                    "effect {id}"
                );
            }
        }
    }
}
