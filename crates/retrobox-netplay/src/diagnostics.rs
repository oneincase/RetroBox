//! 开局前单调时钟回环延迟探测与局中分项诊断指标（`v1.1 §3.1, §3.3`）。
//!
//! 口径约束：
//! - 开局前探测统一采用模拟 `Input -> Commit` 回送包并在同一端单调时钟上计时；
//! - 显式分离预热样本数、正式样本数、抖动余量与局中真实排队指标；
//! - 仅导出脱敏诊断信息，不包含完整地址、邀请码或本地文件系统路径。

use std::collections::VecDeque;

const MAX_LATENCY_SAMPLES: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelayProbeConfig {
    pub warmup_samples: u32,
    pub formal_samples: u32,
    pub frame_period_us: u64,
    pub jitter_margin_us: u64,
    pub host_schedule_budget_us: u64,
    pub max_recommended_delay: u32,
}

impl Default for DelayProbeConfig {
    fn default() -> Self {
        Self {
            warmup_samples: 10,
            formal_samples: 60,
            frame_period_us: 16_667,
            jitter_margin_us: 3_000,
            host_schedule_budget_us: 4_000,
            max_recommended_delay: 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelayProbeSummary {
    pub warmup_seen: u32,
    pub samples_collected: u32,
    pub p50_us: u64,
    pub p95_us: u64,
    pub p99_us: u64,
    pub effective_budget_us: u64,
    pub recommended_delay: u32,
    pub high_latency_warning: bool,
}

/// 开局前回送延迟探测采样器：前 `warmup_samples` 次不计入正式分位数。
#[derive(Clone, Debug)]
pub struct PreMatchDelayProbe {
    config: DelayProbeConfig,
    seen: u32,
    rtt_samples_us: Vec<u64>,
    host_proc_samples_us: Vec<u32>,
}

impl PreMatchDelayProbe {
    pub fn new(config: DelayProbeConfig) -> Self {
        Self {
            rtt_samples_us: Vec::with_capacity(config.formal_samples as usize),
            host_proc_samples_us: Vec::with_capacity(config.formal_samples as usize),
            config,
            seen: 0,
        }
    }

    pub fn is_complete(&self) -> bool {
        self.rtt_samples_us.len() >= self.config.formal_samples as usize
    }

    /// 记录一次回送 `Pong`（同一端单调时钟差值为 RTT）。
    pub fn record_pong(&mut self, sent_mono_us: u64, recv_mono_us: u64, host_processing_us: u32) {
        self.seen = self.seen.saturating_add(1);
        if self.seen <= self.config.warmup_samples {
            return;
        }
        if self.is_complete() {
            return;
        }
        self.rtt_samples_us.push(recv_mono_us.saturating_sub(sent_mono_us));
        self.host_proc_samples_us.push(host_processing_us);
    }

    pub fn summarize(&self) -> Option<DelayProbeSummary> {
        if self.rtt_samples_us.is_empty() {
            return None;
        }
        let mut sorted = self.rtt_samples_us.clone();
        sorted.sort_unstable();
        let p50_us = percentile(&sorted, 50);
        let p95_us = percentile(&sorted, 95);
        let p99_us = percentile(&sorted, 99);
        // 含单向输入->房主提交估算、房主调度预算与抖动余量；明确不由纯 RTT p95 单项推导 D <= 2。
        let one_way_plus_commit_p99 = p99_us.saturating_div(2);
        let effective_budget_us = one_way_plus_commit_p99
            .saturating_add(self.config.host_schedule_budget_us)
            .saturating_add(self.config.jitter_margin_us);
        let raw_frames = effective_budget_us.div_ceil(self.config.frame_period_us.max(1)) as u32;
        let recommended_delay = raw_frames.clamp(1, self.config.max_recommended_delay.max(1));
        Some(DelayProbeSummary {
            warmup_seen: self.seen.min(self.config.warmup_samples),
            samples_collected: sorted.len() as u32,
            p50_us,
            p95_us,
            p99_us,
            effective_budget_us,
            recommended_delay,
            high_latency_warning: raw_frames > self.config.max_recommended_delay,
        })
    }
}

fn percentile(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() - 1) * pct).div_ceil(100);
    sorted[idx.min(sorted.len() - 1)]
}

/// 局中运行时分项诊断指标（显式区分执行进度、摘要一致帧与实机等待/欠载）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchTelemetry {
    pub local_executed_frame: i64,
    pub cluster_min_executed_frame: i64,
    pub last_verified_digest_frame: i64,
    pub initial_digest_mismatch: bool,
    pub first_failed_digest_frame: Option<u64>,
    pub pre_match_probe_p99_us: Option<u64>,
    pub live_rtt_ms: Option<u32>,
    pub wait_commit_count: u64,
    /// Completed gate waits, including brief waits below the stall threshold.
    pub gate_wait: GateWaitStats,
    pub max_stall_ms: u64,
    pub audio_underruns: u64,
    input_to_present_us: VecDeque<u64>,
}

impl Default for MatchTelemetry {
    fn default() -> Self {
        Self {
            local_executed_frame: -1,
            cluster_min_executed_frame: -1,
            last_verified_digest_frame: -1,
            initial_digest_mismatch: false,
            first_failed_digest_frame: None,
            pre_match_probe_p99_us: None,
            live_rtt_ms: None,
            wait_commit_count: 0,
            gate_wait: GateWaitStats::default(),
            max_stall_ms: 0,
            audio_underruns: 0,
            input_to_present_us: VecDeque::new(),
        }
    }
}

impl MatchTelemetry {
    pub fn reset_for_new_match(&mut self) {
        let probe_p99 = self.pre_match_probe_p99_us;
        let live_rtt_ms = self.live_rtt_ms;
        *self = Self::default();
        self.pre_match_probe_p99_us = probe_p99;
        self.live_rtt_ms = live_rtt_ms;
    }

    /// 记录一次往返延迟样本（微秒 -> 四舍五入整数毫秒平滑值，仅供 HUD 展示）。
    pub fn record_rtt_us(&mut self, rtt_us: u64) {
        let ms = (rtt_us.saturating_add(500) / 1000).min(9_999) as u32;
        self.live_rtt_ms = Some(match self.live_rtt_ms {
            Some(prev) => (prev * 3 + ms + 2) / 4,
            None => ms,
        });
    }

    pub fn record_stall(&mut self, duration_ms: u64) {
        self.wait_commit_count = self.wait_commit_count.saturating_add(1);
        if duration_ms > self.max_stall_ms {
            self.max_stall_ms = duration_ms;
        }
    }

    pub fn record_audio_underrun(&mut self, count: u64) {
        self.audio_underruns = self.audio_underruns.saturating_add(count);
    }

    pub fn record_input_to_present_us(&mut self, latency_us: u64) {
        if self.input_to_present_us.len() >= MAX_LATENCY_SAMPLES {
            self.input_to_present_us.pop_front();
        }
        self.input_to_present_us.push_back(latency_us);
    }

    pub fn input_to_present_quantiles_us(&self) -> (u64, u64, u64) {
        if self.input_to_present_us.is_empty() {
            return (0, 0, 0);
        }
        let mut s: Vec<u64> = self.input_to_present_us.iter().copied().collect();
        s.sort_unstable();
        (percentile(&s, 50), percentile(&s, 95), percentile(&s, 99))
    }

    pub fn redacted_summary(&self) -> String {
        let (p50, p95, p99) = self.input_to_present_quantiles_us();
        format!(
            "exec={} cluster_min={} digest_ok={} failed_ckpt={:?} pre_p99_us={:?} waits={} max_stall_ms={} underruns={} gate_count={} gate_total_us={} gate_p99_us={} input_present_us={}/{}/{}",
            self.local_executed_frame,
            self.cluster_min_executed_frame,
            self.last_verified_digest_frame,
            self.first_failed_digest_frame,
            self.pre_match_probe_p99_us,
            self.wait_commit_count,
            self.max_stall_ms,
            self.audio_underruns,
            self.gate_wait.count,
            self.gate_wait.total_us,
            self.gate_wait.percentile_us(99),
            p50,
            p95,
            p99,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_probe_skips_warmup_and_computes_p99_and_warning() {
        let cfg = DelayProbeConfig::default();
        let mut probe = PreMatchDelayProbe::new(cfg.clone());
        // 10 个预热离群高样本应被跳过
        for _ in 0..10 {
            probe.record_pong(0, 250_000, 100);
        }
        assert!(!probe.is_complete());
        for i in 0..60u64 {
            probe.record_pong(1_000, 1_000 + 6_000 + (i % 4) * 500, 50);
        }
        assert!(probe.is_complete());
        let sum = probe.summarize().unwrap();
        assert_eq!(sum.warmup_seen, 10);
        assert_eq!(sum.samples_collected, 60);
        assert!(sum.p99_us <= 8_000);
        assert_eq!(sum.recommended_delay, 1);
        assert!(!sum.high_latency_warning);

        // 极高网络延迟应触发高延迟告警
        let mut slow = PreMatchDelayProbe::new(DelayProbeConfig {
            warmup_samples: 0,
            formal_samples: 5,
            ..cfg
        });
        for _ in 0..5 {
            slow.record_pong(0, 180_000, 200);
        }
        let s2 = slow.summarize().unwrap();
        assert_eq!(s2.recommended_delay, 4);
        assert!(s2.high_latency_warning);
    }

    #[test]
    fn match_telemetry_separates_execution_digest_and_stall_metrics() {
        let mut m = MatchTelemetry {
            local_executed_frame: 120,
            cluster_min_executed_frame: 118,
            last_verified_digest_frame: 59,
            ..MatchTelemetry::default()
        };
        m.record_stall(18);
        m.record_audio_underrun(2);
        m.record_input_to_present_us(20_000);
        m.record_input_to_present_us(35_000);
        let text = m.redacted_summary();
        assert!(text.contains("exec=120"));
        assert!(text.contains("cluster_min=118"));
        assert!(text.contains("digest_ok=59"));
        assert!(text.contains("waits=1"));
        assert!(text.contains("max_stall_ms=18"));
        assert!(text.contains("underruns=2"));
    }

    #[test]
    fn match_telemetry_records_and_preserves_live_rtt_ms() {
        let mut m = MatchTelemetry::default();
        assert_eq!(m.live_rtt_ms, None);
        m.record_rtt_us(12_400);
        assert_eq!(m.live_rtt_ms, Some(12));
        // Smoothing + clamping
        m.record_rtt_us(20_000);
        assert_eq!(m.live_rtt_ms, Some(14));
        m.reset_for_new_match();
        assert_eq!(m.live_rtt_ms, Some(14));
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct GateWaitStats {
    pub count: u64,
    pub total_us: u64,
    pub max_us: u64,
    bins: [u64; 32],
}

impl GateWaitStats {
    pub(crate) fn record(&mut self, us: u64) {
        self.count += 1;
        self.total_us = self.total_us.saturating_add(us);
        self.max_us = self.max_us.max(us);
        self.bins[us.div_ceil(1000).min(31) as usize] += 1;
    }

    /// Upper bound in microseconds. Waits above 30 ms share the overflow bucket.
    pub fn percentile_us(&self, p: u64) -> u64 {
        let mut rank = (self.count * p.min(100)).div_ceil(100);
        for (i, &n) in self.bins.iter().take(31).enumerate() {
            if rank <= n {
                return (i as u64 * 1000).min(self.max_us);
            }
            rank -= n;
        }
        self.max_us
    }
}

#[test]
fn wait_percentiles_bound_the_tail() {
    let mut stats = GateWaitStats::default();
    assert_eq!(stats.percentile_us(99), 0);
    for _ in 0..99 {
        stats.record(1200);
    }
    stats.record(83001);
    assert_eq!(stats.percentile_us(99), 2000);
    assert_eq!(stats.percentile_us(100), 83001);
}
