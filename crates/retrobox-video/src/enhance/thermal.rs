//! 热控与功耗滞回降级状态机 (`ThermalGovernor`)。

use super::caps::{PowerMode, ThermalLevel};
use super::options::ThermalPolicy;

/// 运行时增强算力档位。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum EnhanceTier {
    /// 档位 0：全量超分 + 插帧
    #[default]
    Full,
    /// 档位 1：保留超分，关闭插帧（降频回原生帧率）
    SrOnly,
    /// 档位 2：轻量清晰/CAS，关闭插帧
    Lightweight,
    /// 档位 3：回退最小原生滤镜基线（零增强开销）
    SafeBaseline,
}

/// 带滞回冷却时间窗的状态机，防止热阈值边界震荡。
#[derive(Debug)]
pub struct ThermalGovernor {
    tier: EnhanceTier,
    fair_since_ms: Option<u64>,
    overrun_streak: u32,
    last_step_down_ms: u64,
    cooldown_ms: u64,
}

impl Default for ThermalGovernor {
    fn default() -> Self {
        Self::new(20_000)
    }
}

impl ThermalGovernor {
    pub fn new(cooldown_ms: u64) -> Self {
        Self {
            tier: EnhanceTier::Full,
            fair_since_ms: None,
            overrun_streak: 0,
            last_step_down_ms: 0,
            cooldown_ms,
        }
    }

    pub fn current_tier(&self) -> EnhanceTier {
        self.tier
    }

    pub fn evaluate(
        &mut self,
        thermal: ThermalLevel,
        power: PowerMode,
        policy: ThermalPolicy,
        frame_budget_ratio: f32,
        now_ms: u64,
    ) -> EnhanceTier {
        if policy == ThermalPolicy::Locked {
            self.tier = EnhanceTier::Full;
            return self.tier;
        }
        if policy == ThermalPolicy::BatterySaver || power == PowerMode::LowPower {
            self.tier = self.tier.max(EnhanceTier::Lightweight);
            if thermal >= ThermalLevel::Critical {
                self.tier = EnhanceTier::SafeBaseline;
            }
            return self.tier;
        }

        if thermal == ThermalLevel::Fair {
            self.fair_since_ms.get_or_insert(now_ms);
        } else {
            self.fair_since_ms = None;
        }

        if frame_budget_ratio > 1.15 {
            self.overrun_streak = self.overrun_streak.saturating_add(1);
        } else {
            self.overrun_streak = 0;
        }

        let desired_floor = match thermal {
            ThermalLevel::Critical => EnhanceTier::SafeBaseline,
            ThermalLevel::Serious => EnhanceTier::Lightweight,
            ThermalLevel::Fair => {
                let fair_elapsed = now_ms.saturating_sub(self.fair_since_ms.unwrap_or(now_ms));
                if fair_elapsed >= 10_000 {
                    EnhanceTier::SrOnly
                } else {
                    EnhanceTier::Full
                }
            }
            ThermalLevel::Nominal => {
                if self.overrun_streak >= 24 {
                    EnhanceTier::SrOnly
                } else {
                    EnhanceTier::Full
                }
            }
        };

        if desired_floor > self.tier {
            self.tier = desired_floor;
            self.last_step_down_ms = now_ms;
        } else if desired_floor < self.tier
            && now_ms.saturating_sub(self.last_step_down_ms) >= self.cooldown_ms
        {
            // 每次冷却后只向上恢复一级，防止突变卡顿
            self.tier = match self.tier {
                EnhanceTier::SafeBaseline => EnhanceTier::Lightweight,
                EnhanceTier::Lightweight => EnhanceTier::SrOnly,
                EnhanceTier::SrOnly | EnhanceTier::Full => EnhanceTier::Full,
            };
            self.last_step_down_ms = now_ms;
        }

        self.tier
    }
}
