//! 平台能力、刷新率范围、热控与生命周期枚举定义。

/// 六大目标运行平台。
///
/// 注意 Rust 条件编译中鸿蒙 (`aarch64-unknown-linux-ohos`) 的 `target_os` 为 `"linux"`，
/// 必须通过 `target_env = "ohos"` 与桌面 Linux 严格区分。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetPlatform {
    MacOs,
    Windows,
    Linux,
    Ios,
    Android,
    HarmonyOs,
}

impl TargetPlatform {
    /// 编译期当前目标平台识别。
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(all(target_os = "linux", target_env = "ohos"))]
        {
            Self::HarmonyOs
        }
        #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
        {
            Self::Linux
        }
        #[cfg(target_os = "ios")]
        {
            Self::Ios
        }
        #[cfg(target_os = "android")]
        {
            Self::Android
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MacOs => "macos",
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Ios => "ios",
            Self::Android => "android",
            Self::HarmonyOs => "ohos",
        }
    }
}

/// 屏幕刷新率与自适应范围（ProMotion / VRR / LTPO）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RefreshRange {
    pub min_hz: f32,
    pub max_hz: f32,
    pub preferred_hz: f32,
}

impl Default for RefreshRange {
    fn default() -> Self {
        Self {
            min_hz: 60.0,
            max_hz: 60.0,
            preferred_hz: 60.0,
        }
    }
}

/// 设备热压力等级（映射 macOS/iOS thermalState、Android ADPF、鸿蒙 @ohos.thermal 等）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThermalLevel {
    #[default]
    Nominal,
    Fair,
    Serious,
    Critical,
}

/// 供电状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PowerMode {
    #[default]
    Plugged,
    BatteryBalanced,
    LowPower,
}

/// 平台宿主生命周期与图形上下文事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformLifecycleEvent {
    Foreground,
    Background,
    SurfaceResized { width: u32, height: u32 },
    SurfaceLost,
    DeviceLost,
    MemoryWarning,
}

/// 单个画质增强后端的运行时能力快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnhancementCaps {
    pub backend_id: &'static str,
    pub display_name: &'static str,
    pub platform: TargetPlatform,
    pub supports_pixel_art: bool,
    pub supports_spatial_sr: bool,
    pub supports_quality_sr: bool,
    pub supports_frame_gen: bool,
    pub supports_temporal_aux: bool,
    pub supports_zero_copy: bool,
    pub prefers_fp16: bool,
    pub max_input_extent: [u32; 2],
    pub max_output_extent: [u32; 2],
    /// 同平台多后端排序优先级（越高越优先，如 MetalFX=100, PortableWGPU=30, PortableCPU=10）。
    pub priority: u32,
}
