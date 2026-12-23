//! 源帧去重与真实刷新率识别 (`CadenceTracker`) 及插帧相位调度。

use super::options::FrameGenMode;

/// 单帧节律分析结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CadenceDecision {
    UniqueKeyframe {
        interval_ns: u64,
        effective_fps: f32,
        epoch_reset: bool,
    },
    DuplicateFrame {
        dup_streak: u32,
        effective_fps: f32,
    },
}

/// 对输入帧执行低开销网格指纹去重并估算真实内容刷新率（识别 20/24/30/50/60Hz）。
#[derive(Debug)]
pub struct CadenceTracker {
    last_fingerprint: Option<u64>,
    last_dims: (u32, u32),
    last_epoch: u64,
    last_keyframe_pts_ns: Option<u64>,
    ema_interval_ns: f64,
    dup_streak: u32,
}

impl Default for CadenceTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl CadenceTracker {
    pub fn new() -> Self {
        Self {
            last_fingerprint: None,
            last_dims: (0, 0),
            last_epoch: 0,
            last_keyframe_pts_ns: None,
            ema_interval_ns: 1_000_000_000.0 / 60.0,
            dup_streak: 0,
        }
    }

    pub fn reset(&mut self) {
        self.last_fingerprint = None;
        self.last_dims = (0, 0);
        self.last_keyframe_pts_ns = None;
        self.dup_streak = 0;
    }

    pub fn effective_fps(&self) -> f32 {
        let secs = (self.ema_interval_ns / 1_000_000_000.0).max(1e-4);
        (1.0 / secs) as f32
    }

    pub fn observe(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        pts_ns: u64,
        reset_epoch: u64,
        nominal_fps: f32,
    ) -> CadenceDecision {
        let epoch_reset = self.last_fingerprint.is_none()
            || self.last_epoch != reset_epoch
            || self.last_dims != (width, height);
        if epoch_reset {
            self.last_epoch = reset_epoch;
            self.last_dims = (width, height);
            self.last_keyframe_pts_ns = None;
            let nom = if nominal_fps.is_finite() && nominal_fps > 5.0 {
                nominal_fps as f64
            } else {
                60.0
            };
            self.ema_interval_ns = 1_000_000_000.0 / nom;
        }

        let fp = fingerprint_rgba(rgba, width, height);
        if !epoch_reset && self.last_fingerprint == Some(fp) {
            self.dup_streak = self.dup_streak.saturating_add(1);
            return CadenceDecision::DuplicateFrame {
                dup_streak: self.dup_streak,
                effective_fps: self.effective_fps(),
            };
        }

        self.dup_streak = 0;
        self.last_fingerprint = Some(fp);
        let interval_ns = match self.last_keyframe_pts_ns {
            Some(prev) if pts_ns > prev => {
                let dt = pts_ns - prev;
                // 仅在合理视频帧间隔（4ms..250ms）内更新 EMA
                if (4_000_000..=250_000_000).contains(&dt) {
                    self.ema_interval_ns = self.ema_interval_ns * 0.75 + (dt as f64) * 0.25;
                }
                dt
            }
            _ => self.ema_interval_ns.round() as u64,
        };
        self.last_keyframe_pts_ns = Some(pts_ns);

        CadenceDecision::UniqueKeyframe {
            interval_ns,
            effective_fps: self.effective_fps(),
            epoch_reset,
        }
    }
}

/// 在 `[0.0, 1.0]` 之间计算当前关键帧对需要生成的插值相位列表。
pub fn interpolation_phases(source_fps: f32, display_hz: f32, mode: FrameGenMode) -> Vec<f32> {
    match mode {
        FrameGenMode::Off => Vec::new(),
        FrameGenMode::Fixed2x => vec![0.5],
        FrameGenMode::MatchDisplayHz => {
            let src = source_fps.clamp(10.0, 120.0);
            let disp = display_hz.clamp(30.0, 240.0);
            let factor = (disp / src).round().clamp(1.0, 4.0) as usize;
            if factor <= 1 {
                return Vec::new();
            }
            (1..factor).map(|i| i as f32 / factor as f32).collect()
        }
    }
}

/// O(4096) 高密度抖动采样指纹（< 15µs，避免小精灵移动落在固定网格缝隙被误判为重复帧）。
pub fn fingerprint_rgba(rgba: &[u8], width: u32, height: u32) -> u64 {
    let pixel_count = width as usize * height as usize;
    if width == 0 || height == 0 || rgba.len() < pixel_count * 4 {
        return 0;
    }
    let mut hash: u64 = 0xcbf29ce484222325;
    if pixel_count <= 4096 {
        for chunk in rgba[..pixel_count * 4].chunks_exact(4) {
            let px = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            hash ^= u64::from(px);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        return hash;
    }
    let cols = 64u32;
    let rows = 64u32;
    for ry in 0..rows {
        let y = ((ry * 2 + 1) * height) / (rows * 2);
        let row_jitter = (ry * 13) % 7;
        for rx in 0..cols {
            let x = ((((rx * 2 + 1) * width) / (cols * 2)) + row_jitter).min(width - 1);
            let idx = (y as usize * width as usize + x as usize) * 4;
            let px = u32::from_le_bytes([rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]);
            hash ^= u64::from(px);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}
