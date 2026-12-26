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

const HISTORY_CAP: usize = 12;

/// 对输入帧执行低开销网格指纹去重并估算真实内容刷新率（稳健识别 20/24/25/30/50/60Hz）。
#[derive(Debug)]
pub struct CadenceTracker {
    last_fingerprint: Option<u64>,
    last_dims: (u32, u32),
    last_epoch: u64,
    last_keyframe_pts_ns: Option<u64>,
    last_observed_seq: Option<u64>,
    nominal_fps: f32,
    ema_interval_ns: f64,
    recent_intervals: [u64; HISTORY_CAP],
    recent_len: usize,
    recent_cursor: usize,
    dup_streak: u32,
    locked_fps: Option<f32>,
    mismatch_streak: u32,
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
            last_observed_seq: None,
            nominal_fps: 60.0,
            ema_interval_ns: 1_000_000_000.0 / 60.0,
            recent_intervals: [0; HISTORY_CAP],
            recent_len: 0,
            recent_cursor: 0,
            dup_streak: 0,
            locked_fps: None,
            mismatch_streak: 0,
        }
    }

    pub fn reset(&mut self) {
        self.last_fingerprint = None;
        self.last_dims = (0, 0);
        self.last_keyframe_pts_ns = None;
        self.last_observed_seq = None;
        self.recent_intervals = [0; HISTORY_CAP];
        self.recent_len = 0;
        self.recent_cursor = 0;
        self.dup_streak = 0;
        self.locked_fps = None;
        self.mismatch_streak = 0;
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
        let min_fps = if nominal_fps >= 22.0 { 20.0 } else { 15.0 };
        let candidates = [20.0f32, 24.0, 25.0, 30.0, 50.0, 60.0, nominal_fps];
        for &target in &candidates {
            if target >= min_fps && (raw_fps - target).abs() / target <= 0.085 {
                return target;
            }
        }
        raw_fps.clamp(min_fps, 120.0)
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
        self.observe_fingerprint_with_seq(fp, width, height, pts_ns, reset_epoch, nominal_fps, 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn observe_fingerprint_with_seq(
        &mut self,
        fp: u64,
        width: u32,
        height: u32,
        pts_ns: u64,
        reset_epoch: u64,
        nominal_fps: f32,
        frame_seq: u64,
    ) -> CadenceDecision {
        self.observe_fingerprint_with_seq_dups(
            fp,
            width,
            height,
            pts_ns,
            reset_epoch,
            nominal_fps,
            frame_seq,
            0,
        )
    }

    /// Observe a frame summary while accounting for `host_dup_frames` skipped on the UI host.
    #[allow(clippy::too_many_arguments)]
    pub fn observe_fingerprint_with_seq_dups(
        &mut self,
        fp: u64,
        width: u32,
        height: u32,
        pts_ns: u64,
        reset_epoch: u64,
        nominal_fps: f32,
        frame_seq: u64,
        host_dup_frames: u32,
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
            self.last_observed_seq = None;
            self.nominal_fps = nom;
            self.ema_interval_ns = 1_000_000_000.0 / f64::from(nom);
            self.recent_intervals = [0; HISTORY_CAP];
            self.recent_len = 0;
            self.recent_cursor = 0;
            self.dup_streak = 0;
            self.locked_fps = None;
            self.mismatch_streak = 0;
        } else {
            self.nominal_fps = nom;
        }

        let seq_gap = frame_seq != 0
            && self
                .last_observed_seq
                .is_some_and(|prev| frame_seq > prev.saturating_add(1 + u64::from(host_dup_frames)));
        if frame_seq != 0 {
            self.last_observed_seq = Some(frame_seq);
        }

        if !epoch_reset && self.last_fingerprint == Some(fp) {
            self.dup_streak = self.dup_streak.saturating_add(1);
            return CadenceDecision::DuplicateFrame {
                dup_streak: self.dup_streak,
                effective_fps: self.effective_fps(),
            };
        }

        let prev_dup_streak = self.dup_streak;
        let effective_prev_dups = prev_dup_streak.saturating_add(host_dup_frames);
        self.dup_streak = 0;
        self.last_fingerprint = Some(fp);
        let max_interval_ns = if self.nominal_fps >= 22.0 {
            55_000_000
        } else {
            110_000_000
        };
        let mut stale_history = false;
        let interval_ns = match self.last_keyframe_pts_ns {
            Some(prev) if pts_ns > prev => {
                let dt = pts_ns - prev;
                // 超过 220ms 或连续 >= 12 帧静态停顿（菜单/对话/切换）视为不连续，重置光流历史而不污染帧率估计。
                if dt > 220_000_000 || effective_prev_dups >= 12 {
                    stale_history = true;
                } else if seq_gap && effective_prev_dups == 0 {
                    // 核心连续输出了未重复帧但中间帧被背压/抽帧跳过：不能把跳帧后的 2× 间隔误判为 30fps。
                } else if (4_000_000..=max_interval_ns).contains(&dt) {
                    // 仅在合理间隔且非长时间静止时更新节奏窗口，防止过场加载(<18fps)或短暂卡顿把帧率拉低。
                    let is_transient_hold =
                        effective_prev_dups >= 3 && (dt as f64) > self.ema_interval_ns * 2.4;
                    if !is_transient_hold {
                        self.push_interval(dt);
                        let med = self.median_interval_ns();
                        self.ema_interval_ns = self.ema_interval_ns * 0.70 + med * 0.30;
                        if self.recent_len >= 6 {
                            let secs = (med / 1_000_000_000.0).max(1e-4);
                            let snapped =
                                Self::snap_standard_fps((1.0 / secs) as f32, self.nominal_fps);
                            if let Some(locked) = self.locked_fps {
                                if (snapped - locked).abs() / locked.max(1.0) > 0.12 {
                                    self.mismatch_streak = self.mismatch_streak.saturating_add(1);
                                    if self.mismatch_streak >= 4 {
                                        self.locked_fps = Some(snapped);
                                        self.mismatch_streak = 0;
                                    }
                                } else {
                                    self.mismatch_streak = 0;
                                }
                            } else {
                                self.locked_fps = Some(snapped);
                                self.mismatch_streak = 0;
                            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_seq_gaps_do_not_poison_60fps_into_30fps_and_unlocks_on_transition() {
        let mut tracker = CadenceTracker::new();
        // 即使因 worker 背压每两帧丢一帧 (frame_seq=1,3,5,7,9...)，也不得锁死在 30fps 触发 4× 抖动
        for i in 0..10u64 {
            let seq = i * 2 + 1;
            tracker.observe_fingerprint_with_seq(100 + i, 64, 64, seq * 16_666_667, 1, 60.0, seq);
        }
        assert!(
            (tracker.effective_fps() - 60.0).abs() < 1.0,
            "dropped frames poisoned effective_fps={}",
            tracker.effective_fps()
        );

        // 先在真实 30fps 过场锁频，随后切回 60fps 实机游玩必须自动解锁回到 60fps
        let mut seq = 1u64;
        for i in 0..12u64 {
            tracker.observe_fingerprint_with_seq(200 + i, 64, 64, i * 33_333_333, 2, 60.0, seq);
            seq += 1;
        }
        assert!((tracker.effective_fps() - 30.0).abs() < 1.0);

        let base_pts = 12 * 33_333_333;
        for i in 1..=20u64 {
            tracker.observe_fingerprint_with_seq(
                500 + i,
                64,
                64,
                base_pts + i * 16_666_667,
                2,
                60.0,
                seq,
            );
            seq += 1;
        }
        assert!(
            (tracker.effective_fps() - 60.0).abs() < 1.0,
            "locked 30fps failed to unlock on 60fps gameplay: {}",
            tracker.effective_fps()
        );
    }

    #[test]
    fn host_dup_frames_recover_30fps_from_loading_screen_stutter() {
        let mut tracker = CadenceTracker::new();
        // Simulate 15 FPS loading screen spikes (>55ms) followed by 30 FPS inside 60Hz host loop
        // where even ticks are deduplicated by the UI presenter (`host_dup_frames = 1`).
        let mut pts = 0u64;
        let mut seq = 1u64;
        for i in 0..8u64 {
            pts += 66_666_667;
            seq += 4;
            tracker.observe_fingerprint_with_seq_dups(
                1000 + i,
                64,
                64,
                pts,
                1,
                60.0,
                seq,
                3,
            );
        }
        assert!(
            tracker.effective_fps() >= 20.0,
            "15fps loading screen poisoned floor: {}",
            tracker.effective_fps()
        );

        for i in 0..16u64 {
            pts += 33_333_333;
            seq += 2;
            tracker.observe_fingerprint_with_seq_dups(
                2000 + i,
                64,
                64,
                pts,
                1,
                60.0,
                seq,
                1,
            );
        }
        assert!(
            (tracker.effective_fps() - 30.0).abs() < 1.0,
            "30fps with host_dup_frames=1 failed to settle: {}",
            tracker.effective_fps()
        );
    }
}
