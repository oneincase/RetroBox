//! Source-space rectangles from the libretro compositors. End coordinates are exclusive.
//! The first rectangle has priority (Wii U picture-in-picture).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Regions {
    size: [u32; 2],
    rects: [[u32; 4]; 3],
    // Even identical geometry can have different content after a screen switch.
    swapped: bool,
}

pub type Rects = [[u32; 4]; 3];

impl Regions {
    pub fn resolve(
        platform: &str,
        layout: &str,
        bottom: bool,
        [w, h]: [u32; 2],
        crop: u32,
    ) -> Option<Self> {
        if !matches!(platform, "nds" | "3ds" | "wiiu") {
            return Some(Self::default());
        }
        if w <= 2 * crop || h <= 2 * crop {
            return None;
        }
        let full = [0, 0, w, h];
        let empty = [0; 4];
        let mut swapped = bottom;
        let (a, b, c) = match (platform, layout) {
            ("nds", "Top/Bottom" | "Bottom/Top") if w * 3 == h * 2 => {
                swapped = layout == "Bottom/Top";
                ([0, 0, w, h / 2], [0, h / 2, w, h], empty)
            }
            ("nds", "Left/Right" | "Right/Left") if w * 3 == h * 8 => {
                swapped = layout == "Right/Left";
                ([0, 0, w / 2, h], [w / 2, 0, w, h], empty)
            }
            ("nds", "Top Only" | "Bottom Only") if w * 3 == h * 4 => {
                swapped = layout == "Bottom Only";
                (full, empty, empty)
            }
            ("nds", "Hybrid Top" | "Hybrid Bottom") if w == 772 && h == 384 => {
                swapped = layout == "Hybrid Bottom";
                ([0, 0, 512, h], [513, 0, 769, 192], [513, 192, 769, h])
            }
            ("3ds", "Default Top-Bottom Screen") if w * 6 == h * 5 => {
                let (y1, y2) = if bottom { (h / 2, 0) } else { (0, h / 2) };
                (
                    [0, y1, w, y1 + h / 2],
                    [w / 10, y2, w - w / 10, y2 + h / 2],
                    empty,
                )
            }
            ("3ds", "Single Screen Only") if w * 3 == h * if bottom { 4 } else { 5 } => {
                (full, empty, empty)
            }
            ("3ds", "Side by Side") if w == 3 * h => {
                let split = w * if bottom { 4 } else { 5 } / 9;
                ([0, 0, split, h], [split, 0, w, h], empty)
            }
            ("3ds", "Large Screen, Small Screen") if w * 4 == h * if bottom { 7 } else { 8 } => {
                let split = h * if bottom { 4 } else { 5 } / 3;
                ([0, 0, split, h], [split, h * 3 / 4, w, h], empty)
            }
            ("wiiu", "Default Screen" | "GamePad Screen") => {
                swapped = layout == "GamePad Screen";
                (full, empty, empty)
            }
            ("wiiu", "Both Screens") if [w, h] == [1280, 1200] => {
                ([0, 0, w, 720], [213, 720, 1067, h], empty)
            }
            ("wiiu", "Top Bottom") => ([0, 0, w, h * 7 / 10], [0, h * 7 / 10, w, h], empty),
            ("wiiu", "Side by Side") => {
                let split = w * 4 / 5;
                (
                    [0, 0, split, h.min(split * 9 / 16)],
                    [split, h.saturating_sub((w - split) * 9 / 16), w, h],
                    empty,
                )
            }
            ("wiiu", "Picture in Picture") if w > 20 && h > 20 => (
                [w - w / 5 - 10, h - h / 5 - 10, w - 10, h - 10],
                full,
                empty,
            ),
            _ => return None,
        };
        let size = [w - 2 * crop, h - 2 * crop];
        let rects = [a, b, c].map(|mut r| {
            for i in 0..4 {
                r[i] = r[i].saturating_sub(crop).min(size[i % 2]);
            }
            r
        });
        Some(Self {
            size,
            rects,
            swapped,
        })
    }

    pub fn pixels(self, w: u32, h: u32) -> Rects {
        if self.size[0] == 0 {
            return [[0, 0, w, h], [0; 4], [0; 4]];
        }
        self.rects.map(|mut r| {
            for i in 0..4 {
                let n = self.size[i % 2];
                r[i] = (r[i] * [w, h][i % 2] + n / 2) / n;
            }
            r
        })
    }

    pub fn pointer(self, x: f32, y: f32, strength: u32, output: [u32; 2]) -> Option<(f32, f32)> {
        let [w, h] = output.map(|v| v as f32);
        let rects = self.pixels(output[0], output[1]);
        let (px, py) = (x * w, y * h);
        let [l, t, r, b] = bounds(&rects, px as u32, py as u32)?.map(|v| v as f32);
        let (u, v) = super::spatial::curved_uv((px - l) / (r - l), (py - t) / (b - t), strength)?;
        let (sx, sy) = (l + u * (r - l), t + v * (b - t));
        if !inside(rects[0], px as u32, py as u32) && inside(rects[0], sx as u32, sy as u32) {
            return None;
        }
        Some((sx / w, sy / h))
    }
}

pub(super) fn inside([l, t, r, b]: [u32; 4], x: u32, y: u32) -> bool {
    x >= l && x < r && y >= t && y < b
}
pub(super) fn bounds(rects: &Rects, x: u32, y: u32) -> Option<[u32; 4]> {
    rects.iter().copied().find(|r| inside(*r, x, y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::{
        spatial,
        temporal::{DisplayParams, History},
    };

    #[test]
    fn dual_screen_curvature_uses_local_centers_and_rejects_gaps() {
        let ds = Regions::resolve("nds", "Left/Right", false, [512, 192], 0).unwrap();
        assert_eq!(ds.pointer(0.75, 0.5, 100, [1024, 384]), Some((0.75, 0.5)));
        assert_eq!(ds.pointer(0.5, 0.5, 100, [1024, 384]), None);
        let (u, v) = ds.pointer(0.875, 0.5, 100, [1024, 384]).unwrap();
        assert!((u - 0.8778125).abs() < 1e-6 && v == 0.5);
        let ctr =
            Regions::resolve("3ds", "Default Top-Bottom Screen", false, [400, 480], 0).unwrap();
        assert_eq!(ctr.pointer(0.04, 0.75, 100, [800, 960]), None);
        assert_eq!(ctr.pointer(0.5, 0.75, 100, [800, 960]), Some((0.5, 0.75)));
        assert_eq!(
            Regions::resolve("wiiu", "Both Screens", false, [1280, 1200], 4)
                .unwrap()
                .pixels(1272, 1192)[1],
            [209, 716, 1063, 1192]
        );
        assert!(Regions::resolve("nds", "Left/Right", false, [256, 384], 0).is_none());
        assert!(Regions::resolve("wiiu", "Custom", false, [1280, 720], 0).is_none());
    }

    fn pattern(regions: Regions) -> Vec<u8> {
        let rects = regions.pixels(96, 72);
        (0..96 * 72)
            .flat_map(|i| {
                if inside(rects[0], i % 96, i / 96) {
                    [255, 240, 0, 255]
                } else {
                    [0, 0, 0, 255]
                }
            })
            .collect()
    }

    fn layouts() -> [Regions; 5] {
        [
            ("nds", "Top/Bottom", [256, 384]),
            ("nds", "Left/Right", [512, 192]),
            ("nds", "Hybrid Top", [772, 384]),
            ("3ds", "Large Screen, Small Screen", [1920, 960]),
            ("wiiu", "Picture in Picture", [1280, 720]),
        ]
        .map(|(p, l, s)| Regions::resolve(p, l, false, s, 0).unwrap())
    }

    fn reference(regions: Regions, id: u32) -> Vec<u8> {
        let mut px = pattern(regions);
        spatial::apply_regions(&mut px, [96, 72], [96, 72], id, 100, regions);
        History::default().apply(
            &mut px,
            96,
            id,
            100,
            DisplayParams {
                regions,
                ..Default::default()
            },
        );
        px
    }

    #[test]
    fn dual_screen_neighbors_never_copy_highlights_across_a_seam() {
        for regions in layouts() {
            for id in [8, 9, 10, 13] {
                let px = reference(regions, id);
                for (i, p) in px.chunks_exact(4).enumerate() {
                    if !inside(regions.pixels(96, 72)[0], i as u32 % 96, i as u32 / 96) {
                        assert!(
                            p[..3].iter().all(|v| *v <= if id == 13 { 21 } else { 0 }),
                            "{regions:?} {id} {i}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "requires compute GPU"]
    fn dual_screen_gpu_seams_match_reference() {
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
            for regions in layouts() {
                let src = FramePayload::from_rgba(Arc::new(pattern(regions)), 96, 72);
                for id in [8, 9, 10, 13] {
                    let spec = RetroFilterSpec {
                        effect: id,
                        strength: 100,
                        vis_width: 96,
                        vis_height: 72,
                        time: DisplayParams {
                            regions,
                            ..Default::default()
                        },
                    };
                    let out = pipeline.process_frame_with_options(
                        &src,
                        &FrameMeta::default(),
                        [96, 72],
                        opts,
                        false,
                        spec,
                        false,
                    );
                    let f = &out.frames[0];
                    assert!(f.retro_applied_on_gpu);
                    let expected = reference(regions, id);
                    assert_eq!(f.rgba.len(), expected.len());
                    for (i, (a, b)) in f.rgba.iter().zip(expected).enumerate() {
                        assert!(
                            a.abs_diff(b) <= 2,
                            "{backend:?} {regions:?} effect {id} byte {i}: {a} vs {b}"
                        );
                    }
                }
            }
        }
    }
}
