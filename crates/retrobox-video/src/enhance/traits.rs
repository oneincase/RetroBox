//! 顶层抽象 Trait 契约：后端工厂、超分 Pass、插帧 Pass、原生呈现器与平台宿主端口。

use super::caps::{
    EnhancementCaps, PlatformLifecycleEvent, PowerMode, RefreshRange, TargetPlatform, ThermalLevel,
};
use super::options::EnhanceOptions;
use super::resource::{
    FrameInterpInputSpec, FrameMeta, FramePayload, FrameTarget, PassMetrics, PlatformWindowBinding,
    SuperResInputSpec,
};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnhanceError {
    UnsupportedPlatform(&'static str),
    CapabilityMissing(String),
    DeviceLost(String),
    InvalidDimensions { width: u32, height: u32 },
    BackendFailure(String),
}

impl fmt::Display for EnhanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform(p) => write!(f, "unsupported platform: {p}"),
            Self::CapabilityMissing(msg) => write!(f, "capability missing: {msg}"),
            Self::DeviceLost(msg) => write!(f, "graphics device lost: {msg}"),
            Self::InvalidDimensions { width, height } => {
                write!(f, "invalid enhance frame dimensions: {width}x{height}")
            }
            Self::BackendFailure(msg) => write!(f, "enhancement backend error: {msg}"),
        }
    }
}

impl std::error::Error for EnhanceError {}

/// 后端工厂：各平台通过独立模块/crate 实现此 Trait 并注册进 `BackendRegistry`。
pub trait EnhancementBackend: Send + Sync {
    fn backend_id(&self) -> &'static str;
    fn platform(&self) -> TargetPlatform;

    /// 探测当前主机与 GPU 支持的能力；不可阻塞 UI，驱动缺失时返回干净错误或降级能力。
    fn probe_capabilities(&self) -> Result<EnhancementCaps, EnhanceError>;

    fn create_super_res(
        &self,
        spec: &SuperResInputSpec,
        options: &EnhanceOptions,
    ) -> Result<Box<dyn SuperResPass>, EnhanceError>;

    fn create_frame_interp(
        &self,
        spec: &FrameInterpInputSpec,
        options: &EnhanceOptions,
    ) -> Result<Box<dyn FrameInterpPass>, EnhanceError>;

    /// 可选：对零拷贝硬件纹理（如 macOS `IOSurface`）采样 64×64 指纹与 16×16 亮度网格，
    /// 供 `CadenceTracker` 与 `SceneCutDetector` 使用，避免整帧回读 CPU。
    fn probe_frame_summary(&self, _input: &FramePayload) -> Option<(u64, [u8; 256])> {
        None
    }

    /// 可选：直接绑定平台原生窗口/表面（通路 A 零拷贝呈现）。
    fn create_native_presenter(
        &self,
        _surface: &PlatformWindowBinding,
    ) -> Result<Box<dyn NativePresenter>, EnhanceError> {
        Err(EnhanceError::CapabilityMissing(
            "native underlay presenter not implemented for this backend".into(),
        ))
    }

    /// 退出游戏回到列表等空闲场景时释放缓存缓冲与中间纹理，控制常驻内存/显存占用。
    fn release_resources(&self) {}
}

/// 有状态超分辨率处理 Pass。
pub trait SuperResPass: Send {
    fn backend_id(&self) -> &'static str;

    fn reconfigure(
        &mut self,
        spec: &SuperResInputSpec,
        options: &EnhanceOptions,
    ) -> Result<(), EnhanceError>;

    fn upscale(
        &mut self,
        input: &FramePayload,
        meta: &FrameMeta,
        output: &mut FrameTarget,
    ) -> Result<PassMetrics, EnhanceError>;

    fn reset_history(&mut self);
}

/// 有状态帧生成 / 插帧 Pass。
pub trait FrameInterpPass: Send {
    fn backend_id(&self) -> &'static str;

    fn reconfigure(
        &mut self,
        spec: &FrameInterpInputSpec,
        options: &EnhanceOptions,
    ) -> Result<(), EnhanceError>;

    fn push_keyframe(&mut self, frame: &FramePayload, meta: &FrameMeta)
        -> Result<(), EnhanceError>;

    /// 在最近两帧之间生成归一化相位 `alpha ∈ (0.0, 1.0]` 的中间帧。
    fn generate_intermediate(
        &mut self,
        alpha: f32,
        output: &mut FrameTarget,
    ) -> Result<PassMetrics, EnhanceError>;

    /// 批量生成多组相位帧，允许后端在多个 staging 读回缓冲间交叠提交 GPU 命令。
    fn generate_intermediates(
        &mut self,
        alphas: &[f32],
        outputs: &mut [FrameTarget],
    ) -> Vec<Result<PassMetrics, EnhanceError>> {
        alphas
            .iter()
            .zip(outputs.iter_mut())
            .map(|(&alpha, target)| self.generate_intermediate(alpha, target))
            .collect()
    }

    fn reset_history(&mut self);
}

/// 平台原生高刷呈现接口（通路 A 预留）。
pub trait NativePresenter: Send {
    fn resize(&mut self, width: u32, height: u32) -> Result<(), EnhanceError>;
    fn present(&mut self, frame: &FrameTarget) -> Result<(), EnhanceError>;
}

/// 平台宿主环境端口：刷新率调度、热状态、电源与生命周期事件。
pub trait PlatformEnhancementHost: Send + Sync {
    fn platform(&self) -> TargetPlatform;
    fn display_refresh_range(&self) -> RefreshRange;
    fn set_preferred_frame_rate(&self, range: RefreshRange);
    fn thermal_status(&self) -> ThermalLevel;
    fn power_mode(&self) -> PowerMode;
    fn drain_lifecycle_events(&self) -> Vec<PlatformLifecycleEvent>;
}

/// 测试/桌面无头环境或尚未实现专属宿主端口时的默认兜底实现。
#[derive(Debug, Default)]
pub struct DefaultPlatformHost {
    pub fixed_refresh_hz: f32,
}

impl PlatformEnhancementHost for DefaultPlatformHost {
    fn platform(&self) -> TargetPlatform {
        TargetPlatform::current()
    }

    fn display_refresh_range(&self) -> RefreshRange {
        let hz = if self.fixed_refresh_hz > 1.0 {
            self.fixed_refresh_hz
        } else {
            60.0
        };
        RefreshRange {
            min_hz: hz,
            max_hz: hz,
            preferred_hz: hz,
        }
    }

    fn set_preferred_frame_rate(&self, _range: RefreshRange) {}

    fn thermal_status(&self) -> ThermalLevel {
        ThermalLevel::Nominal
    }

    fn power_mode(&self) -> PowerMode {
        PowerMode::Plugged
    }

    fn drain_lifecycle_events(&self) -> Vec<PlatformLifecycleEvent> {
        Vec::new()
    }
}
