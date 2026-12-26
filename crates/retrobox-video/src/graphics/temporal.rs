//! Display time is independent of the core's frame counter and of worker throughput.
use super::EnhanceJob;
use crate::enhance::{ContentClass, EnhanceOptions};

/// Zero step starts a new history. Otherwise encode elapsed microseconds plus one
/// so that a repeated timestamp can hold the previous display exactly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayParams {
    pub regions: super::regions::Regions,
    pub step: u32,
    pub phase: u32,
}

impl DisplayParams {
    pub fn segment(self, start: f32, end: f32) -> Self {
        let dt = self.step.saturating_sub(1);
        let offset = |alpha: f32| (dt as f32 * alpha).round() as u32;
        Self {
            regions: self.regions,
            step: if self.step == 0 {
                0
            } else {
                1 + offset(end).saturating_sub(offset(start))
            },
            phase: self.phase.wrapping_sub(dt.saturating_sub(offset(end))),
        }
    }
}

#[derive(PartialEq, Eq)]
struct Key {
    epoch: u64,
    params: [u32; 8],
    layout: ContentClass,
    regions: super::regions::Regions,
    options: EnhanceOptions,
    native: bool,
    baseline: bool,
}

#[derive(Default)]
pub(super) struct Clock {
    previous: Option<(Key, u64, u64)>,
}

impl Clock {
    pub(super) fn next(&mut self, job: &EnhanceJob, id: u32, baseline: bool) -> DisplayParams {
        if !super::effects::temporal(id) {
            self.previous = None;
            return DisplayParams {
                regions: job.regions,
                ..Default::default()
            };
        }
        let key = Key {
            epoch: job.meta.reset_epoch,
            params: job.params,
            regions: job.regions,
            layout: job.meta.content_class,
            options: job.enhance,
            native: job.zero_copy_present,
            baseline,
        };
        let now = job.display_ns.unwrap_or(job.meta.pts_ns) / 1000;
        // Invalidating the presenter skips a generation, including on game changes.
        let step = self
            .previous
            .as_ref()
            .and_then(|(old, pts, generation)| {
                let dt = now.checked_sub(*pts)?;
                (old == &key && generation.wrapping_add(1) == job.generation && dt <= 250_000)
                    .then(|| dt as u32 + 1)
            })
            .unwrap_or(0);
        self.previous = Some((key, now, job.generation));
        DisplayParams {
            regions: job.regions,
            step,
            phase: now as u32,
        }
    }
}

fn hash(mut n: u32) -> u32 {
    n ^= n >> 16;
    n = n.wrapping_mul(0x7feb352d);
    n ^= n >> 15;
    n = n.wrapping_mul(0x846ca68b);
    n ^ (n >> 16)
}

#[derive(Default)]
pub(super) struct History(Vec<u8>);

impl History {
    pub(super) fn apply(
        &mut self,
        pixels: &mut [u8],
        width: u32,
        id: u32,
        strength: u32,
        time: DisplayParams,
    ) {
        if strength == 0 || !super::effects::temporal(id) || width == 0 {
            self.0.clear();
            return;
        }
        let a = strength.min(100) as f32 * 0.01;
        if id == 13 {
            self.0.clear();
            let rects = time
                .regions
                .pixels(width, (pixels.len() / 4 / width as usize) as u32);
            let tick = time.phase / 16_667;
            let mut original = vec![0; width as usize * 4];
            for (y, row) in pixels.chunks_exact_mut(original.len()).enumerate() {
                original.copy_from_slice(row);
                let seed = hash(tick ^ (y as u32 / 3).wrapping_mul(131));
                let shift = (seed % 5) as i32 - 2;
                for (x, px) in row.chunks_exact_mut(4).enumerate() {
                    let Some(rect) = super::regions::bounds(&rects, x as u32, y as u32) else {
                        continue;
                    };
                    let noise = ((hash(seed ^ x as u32 ^ (y as u32).wrapping_mul(719)) & 255)
                        as f32
                        - 127.5)
                        * 0.16;
                    for k in 0..3 {
                        let sx = (x as i32 + shift + k as i32 - 1)
                            .clamp(rect[0] as i32, rect[2] as i32 - 1)
                            as usize;
                        let sx = if rect != rects[0]
                            && super::regions::inside(rects[0], sx as u32, y as u32)
                        {
                            x
                        } else {
                            sx
                        };
                        let v = px[k] as f32;
                        px[k] = (v + a * (original[sx * 4 + k] as f32 + noise - v)).round() as u8;
                    }
                }
            }
            return;
        }
        if self.0.len() == pixels.len() && time.step != 0 {
            let elapsed = (time.step - 1) as f32;
            let decay = |tau: f32| (-elapsed / (tau * a)).exp();
            let lcd = [decay(48_000.), decay(92_000.)];
            let phosphor = [decay(75_000.), decay(115_000.), decay(55_000.)];
            for (px, old) in pixels.chunks_exact_mut(4).zip(self.0.chunks_exact(4)) {
                for k in 0..3 {
                    let c = px[k] as f32;
                    let h = old[k] as f32;
                    let value = if time.step == 1 {
                        h
                    } else if id == 11 {
                        let t = lcd[usize::from(c < h)];
                        let change = ((c - h).abs() * (1. - t)).max(1.).min((c - h).abs());
                        h + (c - h).signum() * change
                    } else {
                        c.max((h * phosphor[k]).min(h - 1.))
                    };
                    px[k] = value.round() as u8;
                }
            }
        }
        self.0.clear();
        self.0.extend_from_slice(pixels);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enhance::*;
    use crate::graphics::spawn_enhance_worker;
    use std::{sync::Arc, time::Duration};

    fn job(id: u32) -> EnhanceJob {
        EnhanceJob {
            data: Arc::new([255, 255, 255, 255].repeat(32 * 32)),
            io_surface_id: 0,
            meta: FrameMeta::default(),
            regions: Default::default(),
            display_ns: None,
            params: [32, 32, 32, 32, id, 80, 0, 0],
            enhance: EnhanceOptions {
                super_res: SuperResMode::Off,
                frame_gen: FrameGenMode::Off,
                sharpness: 0,
                ..Default::default()
            },
            bypass_enhance: false,
            zero_copy_present: false,
            generation: 0,
        }
    }

    #[test]
    fn display_time_resets_on_discontinuities() {
        let mut clock = Clock::default();
        let mut j = job(11);
        let mut tick = |j: &mut EnhanceJob| {
            j.generation += 1;
            clock.next(j, j.params[4], true).step
        };
        assert_eq!(tick(&mut j), 0);
        assert_eq!(tick(&mut j), 1);
        j.display_ns = Some(16_666_667);
        assert_eq!(tick(&mut j), 16_667);
        j.params[5] = 50;
        assert_eq!(tick(&mut j), 0);
        j.params[7] = 1;
        assert_eq!(tick(&mut j), 0);
        j.meta.reset_epoch += 1;
        assert_eq!(tick(&mut j), 0);
        j.generation += 1;
        assert_eq!(tick(&mut j), 0);
        j.display_ns = Some(5_000_000_000_000);
        assert_eq!(tick(&mut j), 0);
        j.display_ns = Some(0);
        assert_eq!(tick(&mut j), 0);
        j.regions =
            crate::graphics::regions::Regions::resolve("nds", "Top Only", false, [256, 192], 0)
                .unwrap();
        assert_eq!(tick(&mut j), 0);
        assert_eq!(tick(&mut j), 1);
        j.regions =
            crate::graphics::regions::Regions::resolve("nds", "Bottom Only", false, [256, 192], 0)
                .unwrap();
        assert_eq!(tick(&mut j), 0);
        j.params[2] = 64;
        assert_eq!(tick(&mut j), 0);
    }

    #[test]
    fn decay_converges_and_matches_split_intervals() {
        let dt = DisplayParams {
            regions: Default::default(),
            step: 33335,
            phase: 33334,
        };
        for id in [11, 12] {
            let mut h = History::default();
            let mut split = History::default();
            let mut full = [0, 0, 0, 255];
            let mut half = full;
            for state in [&mut h, &mut split] {
                state.apply(&mut [255; 4], 1, id, 100, DisplayParams::default());
            }
            h.apply(&mut full, 1, id, 100, dt);
            split.apply(&mut half, 1, id, 100, dt.segment(0., 0.5));
            assert!(half[0] > full[0] && full[0] > 0);
            let mut second = [0, 0, 0, 255];
            split.apply(&mut second, 1, id, 100, dt.segment(0.5, 1.));
            assert!(second.iter().zip(full).all(|(x, y)| x.abs_diff(y) <= 1));
            if id == 12 {
                assert!(full[1] > full[0] && full[0] > full[2]);
            }
            for _ in 0..60 {
                full = [0, 0, 0, 255];
                h.apply(&mut full, 1, id, 100, dt);
            }
            assert_eq!(full, [0, 0, 0, 255]);
        }
    }

    #[test]
    fn tape_is_repeatable_and_never_samples_other_rows() {
        let render = |phase| {
            let mut px = [255, 0, 0, 255].repeat(32);
            px.extend([0, 0, 255, 255].repeat(32));
            History::default().apply(
                &mut px,
                32,
                13,
                100,
                DisplayParams {
                    regions: Default::default(),
                    phase,
                    step: 0,
                },
            );
            px
        };
        let first = render(100);
        assert_eq!(first, render(100));
        assert_ne!(first, render(20000));
        assert!(first[..128]
            .chunks_exact(4)
            .all(|p| p[0] > 230 && p[2] < 24));
    }

    #[test]
    fn worker_preserves_pause_and_resets_after_load_and_fast_forward() {
        let (tx, rx) = spawn_enhance_worker();
        let mut j = job(12);
        let mut send = |color, pts, epoch, speed| {
            j.generation += 1;
            j.meta.pts_ns = pts;
            j.meta.reset_epoch = epoch;
            j.meta.speed_multiplier = speed;
            j.data = Arc::new([color, color, color, 255].repeat(32 * 32));
            tx.send(j.clone()).unwrap();
            rx.recv_timeout(Duration::from_secs(10)).unwrap().frames[0].rgba[0]
        };
        assert_eq!(send(255, 0, 1, 1), 255);
        let prev = send(0, 16_666_667, 1, 1);
        assert!(prev > 0 && prev < 255);
        assert_eq!(send(0, 16_666_667, 1, 1), prev);
        assert!(send(0, 33_333_334, 1, 1) < prev);
        assert_eq!(send(0, 50_000_000, 2, 1), 0);
        assert_eq!(send(255, 66_666_667, 2, 1), 255);
        assert_eq!(send(0, 83_333_334, 2, 2), 0);
        assert_eq!(send(0, 100_000_000, 2, 1), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires Metal and native IOSurface"]
    fn native_intermediate_frames_share_one_display_history() {
        let render = |id| {
            let mut pipe = EnhancementPipeline::new(build_default_registry());
            let opts = EnhanceOptions {
                backend: BackendPreference::PlatformNative,
                frame_gen: FrameGenMode::Fixed2x,
                latency_policy: LatencyPolicy::Standard,
                thermal_policy: ThermalPolicy::Locked,
                ..job(id).enhance
            };
            let mut frames = vec![];
            for seq in 0..3 {
                let mut buf = [16, 24, 32, 255].repeat(64 * 64);
                let dx = seq.min(1) * 5;
                for y in 16..48 {
                    for x in 16 + dx..36 + dx {
                        let i = 4 * (y * 64 + x);
                        buf[i..i + 4].copy_from_slice(&[240, 200, 100, 255]);
                    }
                }
                let meta = FrameMeta {
                    frame_seq: seq as u64 + 1,
                    pts_ns: seq as u64 * 16_667_000,
                    nominal_fps: 60.,
                    reset_epoch: 1,
                    ..Default::default()
                };
                let src = FramePayload::from_rgba(Arc::new(buf), 64, 64);
                let time = DisplayParams {
                    regions: Default::default(),
                    step: if seq == 0 { 0 } else { 16_668 },
                    phase: seq as u32 * 16_667,
                };
                let spec = RetroFilterSpec {
                    effect: id,
                    strength: 80,
                    vis_width: 64,
                    vis_height: 64,
                    time,
                };
                let out =
                    pipe.process_frame_with_options(&src, &meta, [64, 64], opts, false, spec, true);
                if seq == 1 {
                    assert_eq!(out.frames.len(), 2);
                }
                if seq == 2 && id != 0 {
                    assert_eq!(out.frames.len(), 1);
                }
                let mut prev = 0.;
                for frame in out.frames {
                    // Without a filter an unscaled keyframe can be the original RGBA buffer.
                    if id == 0 && frame.native_handle.is_none() {
                        assert_eq!(frame.rgba.len(), 64 * 64 * 4);
                        frames.push((frame.rgba.as_ref().clone(), time));
                        continue;
                    }
                    let Some(NativeTextureHandle::AppleMetal { io_surface_ptr, .. }) =
                        frame.native_handle
                    else {
                        panic!("expected native texture for {id} frame {seq}")
                    };
                    let pixels = macos::readback_iosurface_rgba(io_surface_ptr, 64, 64).unwrap();
                    frames.push((pixels, time.segment(prev, frame.alpha)));
                    prev = frame.alpha;
                }
            }
            frames
        };
        let clean = render(0);
        for id in 11..=13 {
            let mut history = History::default();
            for (idx, (actual, time)) in render(id).into_iter().enumerate() {
                let mut expected = clean[idx.min(clean.len() - 1)].0.clone();
                history.apply(&mut expected, 64, id, 80, time);
                for (x, y) in expected.iter().zip(actual) {
                    assert!(x.abs_diff(y) <= 2, "id {id} output {idx}: {x} vs {y}");
                }
            }
        }
    }

    #[test]
    #[ignore = "requires compute-capable GPU"]
    fn temporal_gpu_matches_cpu_across_repeats() {
        for backend in [
            BackendPreference::PortableGpu,
            #[cfg(target_os = "macos")]
            BackendPreference::PlatformNative,
        ] {
            let mut reg = BackendRegistry::with_default_host();
            match backend {
                BackendPreference::PortableGpu => {
                    reg.register(Arc::new(portable::PortableWgpuBackend::new()))
                }
                #[cfg(target_os = "macos")]
                BackendPreference::PlatformNative => {
                    reg.register(Arc::new(macos::MacosEnhancementBackend::new()))
                }
                _ => unreachable!(),
            }
            let mut pipe = EnhancementPipeline::new(reg);
            let mut opts = job(11).enhance;
            opts.backend = backend;
            for id in 11..=13 {
                let mut history = History::default();
                for (i, v) in [200, 20, 20, 20, 190, 190].into_iter().enumerate() {
                    let time = DisplayParams {
                        regions: Default::default(),
                        step: if i == 0 { 0 } else { 16_668 },
                        phase: i as u32 * 16_667,
                    };
                    let mut raw = [v, v, v, 255].repeat(32 * 32);
                    let src = FramePayload::from_rgba(Arc::new(raw.clone()), 32, 32);
                    let retro = RetroFilterSpec {
                        effect: id,
                        strength: 80,
                        vis_width: 32,
                        vis_height: 32,
                        time,
                    };
                    let out = pipe.process_frame_with_options(
                        &src,
                        &FrameMeta::default(),
                        [32, 32],
                        opts,
                        false,
                        retro,
                        false,
                    );
                    let frame = &out.frames[0];
                    assert!(frame.retro_applied_on_gpu);
                    history.apply(&mut raw, 32, id, 80, time);
                    for (x, y) in raw.iter().zip(frame.rgba.iter()) {
                        assert!(
                            x.abs_diff(*y) <= 2,
                            "{backend:?} {id} frame {i}: {x} vs {y}"
                        );
                    }
                }
            }
        }
    }
}
