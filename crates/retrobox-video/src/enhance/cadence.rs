//! 源帧去重与真实刷新率识别 (`CadenceTracker`) 及插帧相位调度。

use super::options::FrameGenMode;

/// 单帧节律分析结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CadenceDecision {
    UniqueKeyframe {
        interval_ns: u64,
        effective_fps: f32,
        epoch_reset: bool,
        /// 经历长时静止/菜单停顿（> 220ms）后恢复运动，插帧应重置引用历史避免瞬移鬼影。
        stale_history: bool,
    },
    DuplicateFrame {
        dup_streak: u32,
        effective_fps: f32,
    },
}

const HISTORY_CAP: usize = 8;

/// 对输入帧执行低开销网格指纹去重并估算真实内容刷新率（稳健识别 20/24/25/30/50/60Hz）。
#[derive(Debug)]
pub struct CadenceTracker {
    last_fingerprint: Option<u64>,
    last_dims: (u32, u32),
    last_epoch: u64,
    last_keyframe_pts_ns: Option<u64>,
    nominal_fps: f32,
    ema_interval_ns: f64,
    recent_intervals: [u64; HISTORY_CAP],
    recent_len: usize,
    recent_cursor: usize,
    dup_streak: u32,
    locked_fps: Option<f32>,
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
            nominal_fps: 60.0,
            ema_interval_ns: 1_000_000_000.0 / 60.0,
            recent_intervals: [0; HISTORY_CAP],
            recent_len: 0,
            recent_cursor: 0,
            dup_streak: 0,
            locked_fps: None,
        }
    }

    pub fn reset(&mut self) {
        self.last_fingerprint = None;
        self.last_dims = (0, 0);
        self.last_keyframe_pts_ns = None;
        self.recent_intervals = [0; HISTORY_CAP];
        self.recent_len = 0;
        self.recent_cursor = 0;
        self.dup_streak = 0;
        self.locked_fps = None;
    }

    fn push_interval(&mut self, dt_ns: u64) {
        self.recent_intervals[self.recent_cursor] = dt_ns;
        self.recent_cursor = (self.recent_cursor + 1) % HISTORY_CAP;
        self.recent_len = (self.recent_len + 1).min(HISTORY_CAP);
    }

    fn median_interval_ns(&self) -> f64 {
        if self.recent_len == 0 {
            return self.ema_interval_ns;
        }
        let mut buf = [0u64; HISTORY_CAP];
        buf[..self.recent_len].copy_from_slice(&self.recent_intervals[..self.recent_len]);
        buf[..self.recent_len].sort_unstable();
        buf[self.recent_len / 2] as f64
    }

    fn snap_standard_fps(raw_fps: f32, nominal_fps: f32) -> f32 {
        let candidates = [20.0f32, 24.0, 25.0, 30.0, 50.0, 60.0, nominal_fps];
        for &target in &candidates {
            if target >= 15.0 && (raw_fps - target).abs() / target <= 0.085 {
                return target;
            }
        }
        raw_fps.clamp(15.0, 120.0)
    }

    pub fn effective_fps(&self) -> f32 {
        if let Some(locked) = self.locked_fps {
            return locked;
        }
        let interval = if self.recent_len >= 3 {
            self.median_interval_ns()
        } else {
            self.ema_interval_ns
        };
        let secs = (interval / 1_000_000_000.0).max(1e-4);
        Self::snap_standard_fps((1.0 / secs) as f32, self.nominal_fps)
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
        let fp = fingerprint_rgba(rgba, width, height);
        self.observe_fingerprint(fp, width, height, pts_ns, reset_epoch, nominal_fps)
    }

    pub fn observe_fingerprint(
        &mut self,
        fp: u64,
        width: u32,
        height: u32,
        pts_ns: u64,
        reset_epoch: u64,
        nominal_fps: f32,
    ) -> CadenceDecision {
        let nom = if nominal_fps.is_finite() && nominal_fps > 5.0 {
            nominal_fps
        } else {
            60.0
        };
        let epoch_reset = self.last_fingerprint.is_none()
            || self.last_epoch != reset_epoch
            || self.last_dims != (width, height);
        if epoch_reset {
            self.last_epoch = reset_epoch;
            self.last_dims = (width, height);
            self.last_keyframe_pts_ns = None;
            self.nominal_fps = nom;
            self.ema_interval_ns = 1_000_000_000.0 / f64::from(nom);
            self.recent_intervals = [0; HISTORY_CAP];
            self.recent_len = 0;
            self.recent_cursor = 0;
            self.dup_streak = 0;
            self.locked_fps = None;
        } else {
            self.nominal_fps = nom;
        }

        if !epoch_reset && self.last_fingerprint == Some(fp) {
            self.dup_streak = self.dup_streak.saturating_add(1);
            return CadenceDecision::DuplicateFrame {
                dup_streak: self.dup_streak,
                effective_fps: self.effective_fps(),
            };
        }

        let prev_dup_streak = self.dup_streak;
        self.dup_streak = 0;
        self.last_fingerprint = Some(fp);
        let mut stale_history = false;
        let interval_ns = match self.last_keyframe_pts_ns {
            Some(prev) if pts_ns > prev => {
                let dt = pts_ns - prev;
                // 超过 220ms 或连续 >= 12 帧静态停顿（菜单/对话/切换）视为不连续，重置光流历史而不污染帧率估计。
                if dt > 220_000_000 || prev_dup_streak >= 12 {
                    stale_history = true;
                } else if (4_000_000..=110_000_000).contains(&dt) {
                    // 仅在 9~250fps 合理间隔且非长时间静止（prev_dup_streak <= 3）时更新节奏窗口，
                    // 防止角色站立 4~8 帧或偶发顿帧把 60fps 误拖成 40fps 触发 2x/3x 抽搐。
                    let is_transient_hold =
                        prev_dup_streak >= 3 && (dt as f64) > self.ema_interval_ns * 2.4;
                    if !is_transient_hold {
                        self.push_interval(dt);
                        let med = self.median_interval_ns();
                        self.ema_interval_ns = self.ema_interval_ns * 0.70 + med * 0.30;
                        if self.recent_len >= 4 {
                            let secs = (med / 1_000_000_000.0).max(1e-4);
                            let snapped = Self::snap_standard_fps((1.0 / secs) as f32, self.nominal_fps);
                            self.locked_fps = Some(snapped);
                        }
                    }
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
            stale_history,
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
            let ratio = disp / src;
            // 增加 1.25 死区，避免 50Hz/59.94Hz 内容在 60Hz 屏上产生无效 1× 抖动
            let factor = if ratio < 1.35 {
                1usize
            } else {
                ratio.round().clamp(1.0, 4.0) as usize
            };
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

#[cfg(target_os = "macos")]
pub(crate) fn fingerprint_packed_rgba_64x64(samples: &[u32; 4096]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &px in samples {
        hash ^= u64::from(px);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}
