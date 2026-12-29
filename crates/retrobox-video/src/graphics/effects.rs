//! Stable JSON and shader IDs. Append new entries without renumbering existing ones.
const LABELS: &[(&str, &str)] = &[
    ("关闭", "Off"),
    ("扫描线", "Scanlines"),
    ("CRT 显像管", "CRT"),
    ("LCD 网格", "LCD"),
    ("GB 四色", "GB Four-Tone"),
    ("琥珀单色", "Amber"),
    ("街机荫罩", "Shadow Mask"),
    ("掌机 RGB 点阵", "RGB Matrix"),
    ("柔光 CRT", "Soft Glow CRT"),
    ("复合视频", "Composite Video"),
    ("曲面显像管", "Curved CRT"),
    ("慢响应 LCD", "Slow LCD"),
    ("荧光余辉", "Phosphor"),
    ("模拟录像带", "VHS"),
];

pub(super) const COUNT: i32 = LABELS.len() as i32;

pub fn known_id(id: u32) -> u32 {
    if id < LABELS.len() as u32 {
        id
    } else {
        0
    }
}

pub fn label(id: u32, english: bool) -> &'static str {
    let (zh, en) = LABELS[known_id(id) as usize];
    if english {
        en
    } else {
        zh
    }
}

pub fn temporal(id: u32) -> bool {
    matches!(id, 11..=13)
}

pub fn spatial(id: u32) -> bool {
    matches!(id, 8..=10)
}

pub fn active(id: u32, strength: u32, visible: [u32; 2], dst: [u32; 2]) -> bool {
    if strength == 0 || visible.contains(&0) || dst.contains(&0) {
        return false;
    }
    match id {
        1 | 2 => dst[1] > visible[1],
        3 => (0..2).all(|i| dst[i] as u64 * 2 > visible[i] as u64 * 3),
        4 | 5 | 8..=13 => true,
        6 | 7 => (0..2).all(|i| dst[i] > visible[i].saturating_mul(2)),
        _ => false,
    }
}

// Match effects.wgsl and apple_bridge.m. Quantize the input before selecting
// a palette entry so CPU readback and fused GPU output agree at thresholds.
pub(super) fn apply(rgba: &mut [u8], vis: [u32; 2], dst: [u32; 2], id: u32, strength: u32) {
    if !active(id, strength, vis, dst) {
        return;
    }
    let amount = strength.min(100) as f32 * 0.01;
    if id == 4 || id == 5 {
        const GB: [[f32; 3]; 4] = [
            [15., 56., 15.],
            [48., 98., 48.],
            [139., 172., 15.],
            [155., 188., 15.],
        ];
        for px in rgba.chunks_exact_mut(4) {
            let y = 299 * px[0] as usize + 587 * px[1] as usize + 114 * px[2] as usize;
            let color = if id == 4 {
                GB[(y / 63750).min(3)]
            } else {
                let l = y as f32 * 0.001;
                [l, l * 0.72, l * 0.30]
            };
            for (v, target) in px.iter_mut().zip(color) {
                *v = (*v as f32 + amount * (target - *v as f32)).round() as u8;
            }
        }
        return;
    }
    let scale = (dst[0] as f32 / vis[0] as f32).min(dst[1] as f32 / vis[1] as f32);
    let a = amount * super::smoothstep_scalar(2., 3., scale);
    for (y, row) in rgba.chunks_exact_mut(dst[0] as usize * 4).enumerate() {
        let fy = ((y as f32 + 0.5) * vis[1] as f32 / dst[1] as f32).fract();
        let gap = if id == 7 {
            super::smoothstep_scalar(0.65, 1., fy)
        } else {
            0.
        };
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let channel = if id == 6 {
                (x + y % 2) % 3
            } else {
                ((2 * x + 1) * vis[0] as usize * 3 / (2 * dst[0] as usize)) % 3
            };
            for (k, v) in px[..3].iter_mut().enumerate() {
                let attenuation = if k == channel { 0. } else { 0.55 };
                *v = (*v as f32 * (1. - a * (attenuation + 0.35 * gap))).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::{cpu_render, Job, Options, Profiles};

    #[test]
    fn ids_round_trip_and_unknown_values_do_not_select_lcd() {
        let mut profiles = Profiles::default();
        for id in 0..=14 {
            profiles.entries.insert(
                id.to_string(),
                Options {
                    effect: id,
                    ..Default::default()
                },
            );
        }
        let loaded: Profiles =
            serde_json::from_slice(&serde_json::to_vec(&profiles).unwrap()).unwrap();
        for id in 0..14 {
            let o = loaded.effective(&id.to_string(), "gb");
            assert_eq!(o.effect, id);
            if id > 0 {
                assert_eq!(o.preset(), id as usize + 1);
                assert_eq!(o.preset_label(false), label(id, false));
            }
        }
        assert_eq!(loaded.effective("14", "gb").effect, 0);
        assert_eq!(loaded.entries["14"].effect, 14);
        assert_eq!(label(u32::MAX, true), "Off");
        assert!(!active(99, 100, [1, 1], [4, 4]));
    }

    #[test]
    fn palette_thresholds_and_amber_at_native_resolution() {
        let mut ramp: Vec<u8> = [0, 63, 64, 127, 128, 191, 192, 255]
            .into_iter()
            .flat_map(|v| [v, v, v, 77])
            .collect();
        let mut amber = ramp.clone();
        apply(&mut ramp, [8, 1], [8, 1], 4, 100);
        for (pair, color) in ramp.chunks_exact(8).zip([
            [15, 56, 15, 77],
            [48, 98, 48, 77],
            [139, 172, 15, 77],
            [155, 188, 15, 77],
        ]) {
            assert_eq!(pair, color.repeat(2));
        }
        apply(&mut amber, [8, 1], [8, 1], 5, 100);
        assert_eq!(&amber[..4], &[0, 0, 0, 77]);
        assert_eq!(&amber[28..], &[255, 184, 77, 77]);
        assert!(amber.chunks_exact(4).map(|px| px[0]).is_sorted());
    }

    #[test]
    fn masks_stagger_or_align_with_cropped_cells_and_fade_in() {
        let render = |id, size, strength| {
            cpu_render(&Job {
                data: vec![255; 4 * 4 * 4].into(),
                params: [4, 4, size, size, id, strength, 0, 1],
                generation: 0,
            })
            .unwrap()
        };
        for id in 4..=7 {
            assert_eq!(render(id, 6, 0), render(0, 6, 0));
        }
        for id in 6..=7 {
            assert_eq!(render(id, 4, 100), render(0, 4, 100));
            assert!(render(id, 5, 100)[1] > render(id, 6, 100)[1]);
            assert!(render(id, 5, 100)[1] < 255);
        }
        let mask = render(6, 6, 100);
        let lcd = render(7, 6, 100);
        assert_eq!(mask[0], 255);
        assert_eq!(mask[25], 255);
        assert_eq!(lcd[24], 255);
        assert!(lcd[48] < lcd[24]);
        assert_eq!(&lcd[..12], &lcd[12..24]);
    }

    #[test]
    #[ignore = "requires compute-capable GPU"]
    fn enhanced_gpu_matches_cpu_reference() {
        use crate::enhance::*;
        use std::sync::Arc;
        for backend in [
            BackendPreference::PortableGpu,
            #[cfg(target_os = "macos")]
            BackendPreference::PlatformNative,
        ] {
            let mut registry = BackendRegistry::with_default_host();
            match backend {
                BackendPreference::PortableGpu => {
                    registry.register(Arc::new(portable::PortableWgpuBackend::new()))
                }
                #[cfg(target_os = "macos")]
                BackendPreference::PlatformNative => {
                    registry.register(Arc::new(macos::MacosEnhancementBackend::new()))
                }
                _ => unreachable!(),
            }
            let mut pipeline = EnhancementPipeline::new(registry);
            let opts = EnhanceOptions {
                backend,
                super_res: SuperResMode::Off,
                frame_gen: FrameGenMode::Off,
                sharpness: 0,
                ..Default::default()
            };
            let src =
                FramePayload::from_rgba(Arc::new([180, 210, 235, 255].repeat(16 * 16)), 16, 16);
            for id in 4..=10 {
                for strength in [50, 100] {
                    let spec = RetroFilterSpec {
                        effect: id,
                        strength,
                        vis_width: 16,
                        vis_height: 16,
                        time: Default::default(),
                    };
                    let out = pipeline.process_frame_with_options(
                        &src,
                        &FrameMeta::default(),
                        [48, 48],
                        opts,
                        false,
                        spec,
                        false,
                    );
                    let frame = &out.frames[0];
                    assert!(frame.retro_applied_on_gpu, "{backend:?} {id}");
                    let mut expected = [180, 210, 235, 255].repeat(48 * 48);
                    crate::graphics::apply_retro_mask_in_place(
                        &mut expected,
                        16,
                        16,
                        48,
                        48,
                        id,
                        strength,
                    );
                    assert_eq!(expected.len(), frame.rgba.len());
                    for (i, (a, b)) in expected.iter().zip(frame.rgba.iter()).enumerate() {
                        assert!(
                            a.abs_diff(*b) <= 2,
                            "{backend:?} {id} {strength}% byte {i}: {a} vs {b}"
                        );
                    }
                }
            }
        }
    }
}
