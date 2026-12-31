//! 按「宿主 OS × 目标模拟系统」二维最优适配度选择核心渲染后端与预设核心选项。
//!
//! 设计要点（见 `docs/rendering-backend-fit-v1.0.md`）：
//! 1. **不搞一刀切全局顺序**：不同宿主 OS（macOS/iOS Metal+MoltenVK、Windows DX12/Vulkan/GL、
//!    Linux Mesa/EGL、Android/HarmonyOS Vulkan/GLES）与不同核心（2D 精准软渲染、melonDS
//!    多线程软渲染、N64 ParaLLEl-RDP/GLideN64、PCSX2 Vulkan/paraLLEl-GS、Dolphin 等）各自拥有
//!    最优图形后端；
//! 2. **能力探针驱动**：每个候选后端在真正交由核心前必须通过运行时硬件能力探针（Vulkan 硬件
//!    GPU、Vulkan Compute、OpenGL Core 具体版本号、OpenGL 兼容上下文），禁止盲目应答不支持的
//!    接口导致 C++ 核心 abort；
//! 3. **覆盖分级**：`RETROBOX_<P>_BACKEND` 单平台覆盖 > `RETROBOX_RENDER_BACKEND` 全局覆盖 >
//!    `(platform_id, host_os)` 最优适配候选链。

use std::cell::OnceCell;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;

/// 运行时宿主操作系统族（含后续 v0.3 移动与鸿蒙目标）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostOs {
    MacOs,
    Ios,
    Windows,
    Linux,
    Android,
    HarmonyOs,
    Other,
}

impl HostOs {
    pub fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "ios")]
        {
            Self::Ios
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_env = "ohos")]
        {
            Self::HarmonyOs
        }
        #[cfg(target_os = "android")]
        {
            Self::Android
        }
        #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
        {
            Self::Linux
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "windows",
            target_env = "ohos",
            target_os = "android",
            all(target_os = "linux", not(target_env = "ohos"))
        )))]
        {
            Self::Other
        }
    }

    pub fn is_apple(self) -> bool {
        matches!(self, Self::MacOs | Self::Ios)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MacOs => "macOS",
            Self::Ios => "iOS",
            Self::Windows => "Windows",
            Self::Linux => "Linux",
            Self::Android => "Android",
            Self::HarmonyOs => "HarmonyOS",
            Self::Other => "Other",
        }
    }
}

/// 核心侧可选择的渲染后端形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreRenderBackend {
    /// CPU 软件渲染（包括 2D 精准光栅化、melonDS Threaded SW、Angrylion、PCSX2 Software SW）。
    Software,
    /// OpenGL 2.x/3.x 兼容或移动 GLES 3.x 上下文（如 PPSSPP GL、Ruffle gles/GL、移动端 GLideN64）。
    OpenGlCompat,
    /// 严格要求最低版本号的现代 OpenGL Core 上下文（如 GLideN64/Dolphin/DC 3.3+、PCSX2 4.2+、Citra 4.3+）。
    OpenGlCore { min_major: u8, min_minor: u8 },
    /// Apple 原生 Metal（如 macOS 15+ Cemu 离屏 Metal + cross-process IOSurface 零拷贝）。
    Metal,
    /// Libretro Vulkan 硬件渲染（在 macOS/iOS 经 MoltenVK 转译 Metal）。
    Vulkan,
    /// Mupen64Plus-Next ParaLLEl-RDP + ParaLLEl-RSP（要求硬件 Vulkan + Compute）。
    VulkanParallelRdp,
    /// PCSX2 ParaLLEl-GS（要求硬件 Vulkan + Compute）。
    VulkanParallelGs,
}

/// `RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER` 的首选硬件上下文类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PreferredHwContext {
    None = 0,
    OpenGlCompat = 1,
    OpenGlCore = 2,
    Vulkan = 3,
    Metal = 4,
}

impl PreferredHwContext {
    pub fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::OpenGlCompat,
            2 => Self::OpenGlCore,
            3 => Self::Vulkan,
            4 => Self::Metal,
            _ => Self::None,
        }
    }

    pub fn is_gl(self) -> bool {
        matches!(self, Self::OpenGlCompat | Self::OpenGlCore)
    }
}

/// 运行时图形能力探针抽象（运行时惰性探测；单元测试直接传入静态值）。
pub trait CapabilityProbe {
    fn metal_hw(&self) -> bool;
    fn vulkan_hw(&self) -> bool;
    fn vulkan_compute(&self) -> bool;
    fn vulkan_push_descriptor(&self) -> bool;
    fn gles_version(&self, min_major: u8, min_minor: u8) -> bool;
    fn gl_core(&self, min_major: u8, min_minor: u8) -> bool;
    fn gl_compat(&self) -> bool;

    fn supports(&self, backend: CoreRenderBackend) -> bool {
        match backend {
            CoreRenderBackend::Software => true,
            CoreRenderBackend::Metal => self.metal_hw(),
            CoreRenderBackend::Vulkan => self.vulkan_hw(),
            CoreRenderBackend::VulkanParallelRdp | CoreRenderBackend::VulkanParallelGs => {
                self.vulkan_hw() && self.vulkan_compute()
            }
            CoreRenderBackend::OpenGlCore {
                min_major,
                min_minor,
            } => self.gl_core(min_major, min_minor),
            CoreRenderBackend::OpenGlCompat => self.gl_compat() || self.gl_core(3, 3),
        }
    }
}

/// 静态能力快照（单元测试或离线矩阵校验使用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub metal_hw: bool,
    pub vulkan_hw: bool,
    pub vulkan_compute: bool,
    pub vulkan_push_descriptor: bool,
    pub gles_31: bool,
    pub gl_core_33: bool,
    pub gl_core_42: bool,
    pub gl_core_43: bool,
    pub gl_core_45: bool,
    pub gl_compat: bool,
}

impl BackendCapabilities {
    pub fn all_desktop() -> Self {
        Self {
            metal_hw: true,
            vulkan_hw: true,
            vulkan_compute: true,
            vulkan_push_descriptor: true,
            gles_31: true,
            gl_core_33: true,
            gl_core_42: true,
            gl_core_43: true,
            gl_core_45: true,
            gl_compat: true,
        }
    }

    pub fn macos_typical() -> Self {
        Self {
            metal_hw: true,
            vulkan_hw: true,
            vulkan_compute: true,
            vulkan_push_descriptor: true,
            gles_31: false,
            gl_core_33: true,
            gl_core_42: false,
            gl_core_43: false,
            gl_core_45: false,
            gl_compat: true,
        }
    }

    pub fn software_only() -> Self {
        Self {
            metal_hw: false,
            vulkan_hw: false,
            vulkan_compute: false,
            vulkan_push_descriptor: false,
            gles_31: false,
            gl_core_33: false,
            gl_core_42: false,
            gl_core_43: false,
            gl_core_45: false,
            gl_compat: false,
        }
    }
}

impl CapabilityProbe for BackendCapabilities {
    fn metal_hw(&self) -> bool {
        self.metal_hw
    }

    fn vulkan_hw(&self) -> bool {
        self.vulkan_hw
    }

    fn vulkan_compute(&self) -> bool {
        self.vulkan_compute
    }

    fn vulkan_push_descriptor(&self) -> bool {
        self.vulkan_push_descriptor
    }

    fn gles_version(&self, min_major: u8, min_minor: u8) -> bool {
        if (min_major, min_minor) >= (3, 1) {
            self.gles_31
        } else {
            self.gl_compat
        }
    }

    fn gl_core(&self, min_major: u8, min_minor: u8) -> bool {
        match (min_major, min_minor) {
            (4, 5..) | (5.., _) => self.gl_core_45,
            (4, 3..=4) => self.gl_core_43,
            (4, 2) => self.gl_core_42,
            _ => self.gl_core_33,
        }
    }

    fn gl_compat(&self) -> bool {
        self.gl_compat
    }
}

/// 惰性桌面/运行时探针：仅当当前平台候选链实际触及对应后端时才触发真实 GL/Vulkan 探测，
/// 避免纯 2D/SW 核心启动付出额外无头上下文开销。
pub struct RuntimeCapabilityProbe {
    metal_hw: OnceCell<bool>,
    vulkan_hw: OnceCell<bool>,
    vulkan_compute: OnceCell<bool>,
    vulkan_push_descriptor: OnceCell<bool>,
    gles_31: OnceCell<bool>,
    gl_core_33: OnceCell<bool>,
    gl_core_42: OnceCell<bool>,
    gl_core_43: OnceCell<bool>,
    gl_core_45: OnceCell<bool>,
    gl_compat: OnceCell<bool>,
}

impl RuntimeCapabilityProbe {
    pub fn new() -> Self {
        Self {
            metal_hw: OnceCell::new(),
            vulkan_hw: OnceCell::new(),
            vulkan_compute: OnceCell::new(),
            vulkan_push_descriptor: OnceCell::new(),
            gles_31: OnceCell::new(),
            gl_core_33: OnceCell::new(),
            gl_core_42: OnceCell::new(),
            gl_core_43: OnceCell::new(),
            gl_core_45: OnceCell::new(),
            gl_compat: OnceCell::new(),
        }
    }
}

impl CapabilityProbe for RuntimeCapabilityProbe {
    fn metal_hw(&self) -> bool {
        *self
            .metal_hw
            .get_or_init(retrobox_video::metal_frontend::metal_hw_available)
    }

    fn vulkan_hw(&self) -> bool {
        *self
            .vulkan_hw
            .get_or_init(retrobox_video::vulkan_frontend::vulkan_hardware_usable)
    }

    fn vulkan_compute(&self) -> bool {
        *self
            .vulkan_compute
            .get_or_init(retrobox_video::vulkan_frontend::vulkan_compute_usable)
    }

    fn vulkan_push_descriptor(&self) -> bool {
        *self
            .vulkan_push_descriptor
            .get_or_init(retrobox_video::vulkan_frontend::vulkan_push_descriptor_usable)
    }

    fn gles_version(&self, min_major: u8, min_minor: u8) -> bool {
        if (min_major, min_minor) >= (3, 1) {
            *self
                .gles_31
                .get_or_init(|| retrobox_video::gl_frontend::gles_version_supported(3, 1))
        } else {
            self.gl_compat()
        }
    }

    fn gl_core(&self, min_major: u8, min_minor: u8) -> bool {
        match (min_major, min_minor) {
            (4, 5..) | (5.., _) => *self
                .gl_core_45
                .get_or_init(|| retrobox_video::gl_frontend::gl_core_version_supported(4, 5)),
            (4, 3..=4) => *self
                .gl_core_43
                .get_or_init(|| retrobox_video::gl_frontend::gl_core_version_supported(4, 3)),
            (4, 2) => *self
                .gl_core_42
                .get_or_init(|| retrobox_video::gl_frontend::gl_core_version_supported(4, 2)),
            _ => *self
                .gl_core_33
                .get_or_init(retrobox_video::gl_frontend::modern_gl_core_supported),
        }
    }

    fn gl_compat(&self) -> bool {
        *self
            .gl_compat
            .get_or_init(retrobox_video::gl_frontend::gl_compat_supported)
    }
}

/// 最终为当前「目标平台 × 宿主 OS」选定的渲染后端方案及需预置给 Libretro 的核心选项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendSelection {
    pub platform_id: &'static str,
    pub host_os: HostOs,
    pub backend: CoreRenderBackend,
    pub preferred_hw: PreferredHwContext,
    pub hw_render_allowed: bool,
    /// 为 true 时在 `ENV_SET_HW_RENDER` 拒绝 cores 请求 OpenGL（例如 macOS GL 4.1 无法支撑 Citra/PCSX2 GL）。
    pub reject_gl_hw_render: bool,
    pub force_vulkan_n64: bool,
    pub options: Vec<(&'static str, &'static str)>,
    pub diagnostic: Option<String>,
}

/// 按「目标系统 × 宿主 OS」返回从高到低的最佳后端候选顺序（见架构规范文档 §3）。
pub fn candidates_for(platform_id: &str, host_os: HostOs) -> &'static [CoreRenderBackend] {
    use CoreRenderBackend as B;
    const SW_ONLY: &[B] = &[B::Software];
    const GL33_THEN_VK_THEN_SW: &[B] = &[
        B::OpenGlCompat,
        B::VulkanParallelRdp,
        B::Software,
    ];
    const VK_RDP_THEN_GL33_THEN_SW: &[B] = &[
        B::VulkanParallelRdp,
        B::OpenGlCore {
            min_major: 3,
            min_minor: 3,
        },
        B::Software,
    ];
    const VK_RDP_THEN_SW: &[B] = &[B::VulkanParallelRdp, B::Software];
    const MTL_THEN_VK: &[B] = &[B::Metal, B::Vulkan];
    const VK_ONLY: &[B] = &[B::Vulkan];
    const VK_THEN_GL43: &[B] = &[
        B::Vulkan,
        B::OpenGlCore {
            min_major: 4,
            min_minor: 3,
        },
    ];
    const VK_THEN_GL45_THEN_GL41: &[B] = &[
        B::Vulkan,
        B::OpenGlCore {
            min_major: 4,
            min_minor: 5,
        },
        B::OpenGlCore {
            min_major: 4,
            min_minor: 1,
        },
    ];
    const VK_THEN_GL_COMPAT: &[B] = &[B::Vulkan, B::OpenGlCompat];
    const VK_THEN_GL_COMPAT_THEN_SW: &[B] = &[B::Vulkan, B::OpenGlCompat, B::Software];
    const VK_THEN_PGS_THEN_SW: &[B] = &[B::Vulkan, B::VulkanParallelGs, B::Software];
    const VK_THEN_GL42_THEN_SW: &[B] = &[
        B::Vulkan,
        B::OpenGlCore {
            min_major: 4,
            min_minor: 2,
        },
        B::Software,
    ];
    const VK_THEN_GL33: &[B] = &[
        B::Vulkan,
        B::OpenGlCore {
            min_major: 3,
            min_minor: 3,
        },
    ];

    match platform_id {
        "n64" => match host_os {
            HostOs::Android | HostOs::HarmonyOs => GL33_THEN_VK_THEN_SW,
            HostOs::Ios => VK_RDP_THEN_SW,
            HostOs::MacOs | HostOs::Windows | HostOs::Linux | HostOs::Other => {
                VK_RDP_THEN_GL33_THEN_SW
            }
        },
        "3ds" => match host_os {
            HostOs::MacOs | HostOs::Ios => VK_ONLY,
            HostOs::Android | HostOs::HarmonyOs => VK_THEN_GL_COMPAT,
            HostOs::Windows | HostOs::Linux | HostOs::Other => VK_THEN_GL43,
        },
        "psv" => match host_os {
            // Apple 平台 OpenGL 止步 4.1，Vita3K 仅允许 MoltenVK (Vulkan)；
            // 桌面 Win/Linux 首选 Vulkan，次选 OpenGL 4.3+。
            HostOs::MacOs | HostOs::Ios => VK_ONLY,
            HostOs::Android | HostOs::HarmonyOs => VK_THEN_GL_COMPAT,
            HostOs::Windows | HostOs::Linux | HostOs::Other => VK_THEN_GL43,
        },
        "wiiu" => match host_os {
            // M3.3：macOS 15+ 优先原生 Metal（离屏复合 + 跨进程 IOSurface 零拷贝），回退 MoltenVK (Vulkan)；
            // Win/Linux 首选 Vulkan，次选 OpenGL 4.5 (回退 4.1) 并强制 SET_HW_SHARED_CONTEXT。
            HostOs::MacOs | HostOs::Ios => MTL_THEN_VK,
            HostOs::Android | HostOs::HarmonyOs => VK_THEN_GL_COMPAT,
            HostOs::Windows | HostOs::Linux | HostOs::Other => VK_THEN_GL45_THEN_GL41,
        },
        "psp" => VK_THEN_GL_COMPAT_THEN_SW,
        "ps2" => match host_os {
            // macOS OpenGL 止步 4.1（缺 GL_ARB_shading_language_420pack），禁止退到 GL；
            // 首选 Vulkan（需 worker 携带 sidecar DYLD 路径），次选 paraLLEl-GS，兜底 Software (SW)。
            HostOs::MacOs | HostOs::Ios => VK_THEN_PGS_THEN_SW,
            HostOs::Android | HostOs::HarmonyOs => VK_THEN_GL_COMPAT_THEN_SW,
            HostOs::Windows | HostOs::Linux | HostOs::Other => VK_THEN_GL42_THEN_SW,
        },
        "gc" => match host_os {
            // Dolphin Libretro 仅打包 Hardware 后端（Vulkan / OpenGL 3.3+），无软件渲染器
            HostOs::Ios => VK_ONLY,
            HostOs::Android | HostOs::HarmonyOs => VK_THEN_GL_COMPAT,
            HostOs::MacOs | HostOs::Windows | HostOs::Linux | HostOs::Other => VK_THEN_GL33,
        },
        "dreamcast" => match host_os {
            HostOs::Ios => VK_ONLY,
            HostOs::Android | HostOs::HarmonyOs => VK_THEN_GL_COMPAT,
            HostOs::MacOs | HostOs::Windows | HostOs::Linux | HostOs::Other => VK_THEN_GL33,
        },
        "flash" => match host_os {
            // macOS wgpu-hal/gles 不支持 Apple OpenGL 2.1/4.1，Apple 平台仅走 Vulkan (MoltenVK)
            HostOs::MacOs | HostOs::Ios => VK_ONLY,
            HostOs::Android | HostOs::HarmonyOs => VK_THEN_GL_COMPAT,
            HostOs::Windows | HostOs::Linux | HostOs::Other => VK_THEN_GL33,
        },
        // 包括 nds（默认 Threaded Software）与 16 个纯 2D/经典/PS1/Java 核心
        _ => SW_ONLY,
    }
}

/// 每个平台对应的独立环境变量名。
pub fn env_var_for(platform_id: &str) -> Option<&'static str> {
    match platform_id {
        "n64" => Some("RETROBOX_N64_BACKEND"),
        "3ds" => Some("RETROBOX_3DS_BACKEND"),
        "psv" => Some("RETROBOX_PSV_BACKEND"),
        "wiiu" => Some("RETROBOX_WIIU_BACKEND"),
        "psp" => Some("RETROBOX_PSP_BACKEND"),
        "ps2" => Some("RETROBOX_PS2_BACKEND"),
        "gc" => Some("RETROBOX_GC_BACKEND"),
        "dreamcast" => Some("RETROBOX_DREAMCAST_BACKEND"),
        "flash" => Some("RETROBOX_FLASH_BACKEND"),
        "nds" => Some("RETROBOX_NDS_BACKEND"),
        _ => None,
    }
}

fn parse_override(
    platform_id: &str,
    host_os: HostOs,
    raw: Option<&str>,
) -> Option<CoreRenderBackend> {
    let val = raw.map(str::trim).filter(|s| !s.is_empty())?;
    let lower = val.to_ascii_lowercase();
    if lower == "auto" {
        return None;
    }
    match platform_id {
        "n64" => match lower.as_str() {
            "vulkan" | "parallel" | "parallel-rdp" => Some(CoreRenderBackend::VulkanParallelRdp),
            "opengl" | "gl" | "gliden64" => Some(if matches!(host_os, HostOs::Android | HostOs::HarmonyOs) {
                CoreRenderBackend::OpenGlCompat
            } else {
                CoreRenderBackend::OpenGlCore {
                    min_major: 3,
                    min_minor: 3,
                }
            }),
            "software" | "sw" | "angrylion" => Some(CoreRenderBackend::Software),
            _ => None,
        },
        "3ds" => match lower.as_str() {
            "vulkan" => Some(CoreRenderBackend::Vulkan),
            "opengl" | "gl" | "off" | "0" | "false" => Some(CoreRenderBackend::OpenGlCore {
                min_major: 4,
                min_minor: 3,
            }),
            _ => None,
        },
        "psv" => match lower.as_str() {
            "vulkan" => Some(CoreRenderBackend::Vulkan),
            "opengl" | "gl" => Some(if matches!(host_os, HostOs::Android | HostOs::HarmonyOs) {
                CoreRenderBackend::OpenGlCompat
            } else {
                CoreRenderBackend::OpenGlCore {
                    min_major: 4,
                    min_minor: 3,
                }
            }),
            _ => None,
        },
        "wiiu" => match lower.as_str() {
            "metal" if host_os.is_apple() => Some(CoreRenderBackend::Metal),
            "vulkan" => Some(CoreRenderBackend::Vulkan),
            "opengl" | "gl" => Some(if matches!(host_os, HostOs::Android | HostOs::HarmonyOs) {
                CoreRenderBackend::OpenGlCompat
            } else {
                CoreRenderBackend::OpenGlCore {
                    min_major: 4,
                    min_minor: 5,
                }
            }),
            _ => None,
        },
        "psp" => match lower.as_str() {
            "vulkan" => Some(CoreRenderBackend::Vulkan),
            "opengl" | "gl" => Some(CoreRenderBackend::OpenGlCompat),
            "software" | "sw" | "none" | "off" => Some(CoreRenderBackend::Software),
            _ => None,
        },
        "ps2" => match lower.as_str() {
            "vulkan" => Some(CoreRenderBackend::Vulkan),
            "parallel-gs" | "parallel" => Some(CoreRenderBackend::VulkanParallelGs),
            "opengl" | "gl" => Some(if matches!(host_os, HostOs::Android | HostOs::HarmonyOs) {
                CoreRenderBackend::OpenGlCompat
            } else {
                CoreRenderBackend::OpenGlCore {
                    min_major: 4,
                    min_minor: 2,
                }
            }),
            "software" | "sw" => Some(CoreRenderBackend::Software),
            _ => None,
        },
        "gc" => match lower.as_str() {
            "vulkan" => Some(CoreRenderBackend::Vulkan),
            "opengl" | "gl" => Some(CoreRenderBackend::OpenGlCore {
                min_major: 3,
                min_minor: 3,
            }),
            _ => None,
        },
        "dreamcast" => match lower.as_str() {
            "vulkan" => Some(CoreRenderBackend::Vulkan),
            "opengl" | "gl" => Some(CoreRenderBackend::OpenGlCore {
                min_major: 3,
                min_minor: 3,
            }),
            _ => None,
        },
        "flash" => match lower.as_str() {
            "vulkan" => Some(CoreRenderBackend::Vulkan),
            "opengl" | "gl" if !host_os.is_apple() => Some(if matches!(host_os, HostOs::Android | HostOs::HarmonyOs) {
                CoreRenderBackend::OpenGlCompat
            } else {
                CoreRenderBackend::OpenGlCore {
                    min_major: 3,
                    min_minor: 3,
                }
            }),
            _ => None,
        },
        "nds" => match lower.as_str() {
            // macOS/iOS 随仓构建的 melonDS 未编入 OpenGL 渲染器，仍保持多线程软渲染。
            "opengl" | "gl" if !host_os.is_apple() => Some(CoreRenderBackend::OpenGlCore {
                min_major: 3,
                min_minor: 3,
            }),
            "software" | "sw" | "threaded" => Some(CoreRenderBackend::Software),
            _ => None,
        },
        _ => None,
    }
}

fn core_supports_software(platform_id: &str) -> bool {
    !matches!(platform_id, "dreamcast" | "flash" | "3ds" | "gc" | "psv" | "wiiu")
}

/// 根据「平台 × OS × 能力探针 × 环境变量覆盖」计算唯一权威渲染方案。
pub fn resolve_backend(
    platform_id: &'static str,
    host_os: HostOs,
    probe: &impl CapabilityProbe,
    platform_override: Option<&str>,
    global_override: Option<&str>,
) -> BackendSelection {
    let explicit = parse_override(platform_id, host_os, platform_override)
        .or_else(|| parse_override(platform_id, host_os, global_override));

    let candidates = candidates_for(platform_id, host_os);
    let mut diagnostic = None;
    let chosen = if let Some(forced) = explicit {
        forced
    } else if let Some(&best) = candidates.iter().find(|&&cand| {
        if platform_id == "ps2" {
            if cand == CoreRenderBackend::Vulkan && !probe.vulkan_push_descriptor() {
                return false;
            }
            if cand == CoreRenderBackend::OpenGlCompat
                && matches!(host_os, HostOs::Android | HostOs::HarmonyOs)
                && !probe.gles_version(3, 1)
            {
                return false;
            }
        }
        probe.supports(cand)
    }) {
        best
    } else if core_supports_software(platform_id) {
        CoreRenderBackend::Software
    } else {
        // 无软件渲染器且所有硬件候选都不满足时，如实记录诊断信息并禁用 hw_render
        diagnostic = Some(format!(
            "{platform_id} 在 {} 无可用硬件渲染环境（Vulkan/所需 OpenGL 均未就绪）且核心无 CPU 软件渲染器",
            host_os.label()
        ));
        CoreRenderBackend::Software
    };

    build_selection(platform_id, host_os, chosen, diagnostic, explicit.is_some())
}

fn build_selection(
    platform_id: &'static str,
    host_os: HostOs,
    backend: CoreRenderBackend,
    mut diagnostic: Option<String>,
    explicit_override: bool,
) -> BackendSelection {
    let hw_allowed = backend != CoreRenderBackend::Software;
    let preferred_hw = match backend {
        CoreRenderBackend::Software => PreferredHwContext::None,
        CoreRenderBackend::OpenGlCompat => PreferredHwContext::OpenGlCompat,
        CoreRenderBackend::OpenGlCore { .. } => PreferredHwContext::OpenGlCore,
        CoreRenderBackend::Metal => PreferredHwContext::Metal,
        CoreRenderBackend::Vulkan
        | CoreRenderBackend::VulkanParallelRdp
        | CoreRenderBackend::VulkanParallelGs => PreferredHwContext::Vulkan,
    };

    // macOS/iOS OpenGL 止步 4.1：3DS (GLSL 430)、PSV (Vita3K GL 4.3)、Wii U (macOS 核心未编入 GL) 与 PS2 (GL 4.2+)
    // 在选定 Metal/Vulkan 后绝不可静默接受 Core 回调请求的 GL 上下文，否则直接 C++ 断言崩溃。
    let reject_gl_hw_render = host_os.is_apple()
        && matches!(
            preferred_hw,
            PreferredHwContext::Vulkan | PreferredHwContext::Metal
        )
        && matches!(platform_id, "3ds" | "ps2" | "psv" | "wiiu");

    if platform_id == "3ds" && host_os.is_apple() && backend != CoreRenderBackend::Vulkan {
        diagnostic = Some(
            "3DS 实验路径在 Apple 平台要求 Vulkan（macOS OpenGL 4.1 不支持 GLSL 430）；请移除 RETROBOX_3DS_BACKEND=opengl 后重试".to_owned(),
        );
    }
    if platform_id == "psv" && host_os.is_apple() && backend != CoreRenderBackend::Vulkan {
        diagnostic = Some(
            "PS Vita (Vita3K) 在 Apple 平台仅支持 Vulkan/MoltenVK（macOS OpenGL 4.1 低于要求的 4.3）；请移除 RETROBOX_PSV_BACKEND=opengl 后重试".to_owned(),
        );
    }
    if platform_id == "wiiu"
        && host_os.is_apple()
        && !matches!(backend, CoreRenderBackend::Metal | CoreRenderBackend::Vulkan)
    {
        diagnostic = Some(
            "Wii U (Cemu) 在 Apple 平台仅支持原生 Metal 或 Vulkan/MoltenVK（核心未编入 macOS OpenGL）；请移除 RETROBOX_WIIU_BACKEND=opengl 后重试".to_owned(),
        );
    }
    if platform_id == "ps2" && host_os.is_apple() && matches!(backend, CoreRenderBackend::OpenGlCore { .. }) && explicit_override {
        diagnostic = Some(
            "PCSX2 OpenGL 渲染器要求 GL 4.2+，macOS OpenGL 最高为 4.1，请改用 Vulkan 或 Software".to_owned(),
        );
    }

    let mut options: Vec<(&'static str, &'static str)> = Vec::new();
    let mut force_vulkan_n64 = false;

    match platform_id {
        "n64" => {
            // 开启 FrameDuping 允许 20/30fps N64 游戏复发重复帧，配合 SHM_SLOT_DUPED 零拷贝通路减半回读开销
            options.push(("mupen64plus-FrameDuping", "True"));
            match backend {
                CoreRenderBackend::VulkanParallelRdp | CoreRenderBackend::Vulkan => {
                    force_vulkan_n64 = true;
                    options.push(("mupen64plus-rdp-plugin", "parallel"));
                    options.push(("mupen64plus-rsp-plugin", "parallel"));
                }
                CoreRenderBackend::OpenGlCore { .. } | CoreRenderBackend::OpenGlCompat => {
                    options.push(("mupen64plus-rdp-plugin", "gliden64"));
                    options.push(("mupen64plus-rsp-plugin", "hle"));
                }
                CoreRenderBackend::Software => {
                    options.push(("mupen64plus-rdp-plugin", "angrylion"));
                    options.push(("mupen64plus-rsp-plugin", "parallel"));
                }
                CoreRenderBackend::VulkanParallelGs | CoreRenderBackend::Metal => {}
            }
        }
        "3ds" => {
            options.push(("citra_use_hw_shaders", "enabled"));
            options.push(("citra_async_shaders", "enabled"));
            options.push(("citra_layout_option", "Default Top-Bottom Screen"));
            options.push(("citra_swap_screen", "Top"));
            // Citra 磁盘 Vulkan pipeline cache 在 load_rom 阶段同步编译全部缓存管线，
            // 会把 MoltenVK 启动拖到 12-20+ 秒；默认关闭以避免启动冻结。
            options.push(("citra_use_hw_shader_cache", "disabled"));
            options.push(("citra_mouse_touchscreen", "enabled"));
            options.push(("citra_touch_touchscreen", "enabled"));
            match backend {
                CoreRenderBackend::Vulkan => options.push(("citra_graphics_api", "Vulkan")),
                CoreRenderBackend::OpenGlCore { .. } | CoreRenderBackend::OpenGlCompat => {
                    options.push(("citra_graphics_api", "OpenGL"));
                }
                _ => {}
            }
        }
        "psv" => {
            options.push(("vita3k_async_pipeline", "enabled"));
            options.push(("vita3k_cpu_opt", "enabled"));
            if host_os.is_apple() {
                options.push(("vita3k_memory_mapping", "double-buffer"));
            }
            match backend {
                CoreRenderBackend::Vulkan => options.push(("vita3k_backend_renderer", "Vulkan")),
                CoreRenderBackend::OpenGlCore { .. } | CoreRenderBackend::OpenGlCompat => {
                    options.push(("vita3k_backend_renderer", "OpenGL"));
                }
                _ => {}
            }
        }
        "wiiu" => {
            options.push(("cemu_async_shader_compile", "enabled"));
            options.push(("cemu_render_ahead", "enabled"));
            options.push(("cemu_log_to_file", "disabled"));
            options.push(("cemu_audio_thread", "disabled"));
            if matches!(host_os, HostOs::Android | HostOs::HarmonyOs) {
                options.push(("cemu_cpu_mode", "multicore_recompiler"));
                options.push(("cemu_thread_quantum", "100000"));
                options.push(("cemu_gx2drawdone_sync", "disabled"));
                options.push(("cemu_vk_accurate_barriers", "disabled"));
            }
            match backend {
                CoreRenderBackend::Metal => options.push(("cemu_gpu_api", "Metal")),
                CoreRenderBackend::Vulkan => options.push(("cemu_gpu_api", "Vulkan")),
                CoreRenderBackend::OpenGlCore { .. } | CoreRenderBackend::OpenGlCompat => {
                    options.push(("cemu_gpu_api", "OpenGL"));
                }
                _ => {}
            }
        }
        "psp" => match backend {
            CoreRenderBackend::Vulkan => {
                options.push(("ppsspp_backend", "vulkan"));
                options.push(("ppsspp_software_rendering", "disabled"));
                options.push(("ppsspp_auto_frameskip", "disabled"));
                options.push(("ppsspp_inflight_frames", "Up to 2"));
            }
            CoreRenderBackend::OpenGlCompat | CoreRenderBackend::OpenGlCore { .. } => {
                options.push(("ppsspp_backend", "opengl"));
                options.push(("ppsspp_software_rendering", "disabled"));
                options.push(("ppsspp_auto_frameskip", "disabled"));
                options.push(("ppsspp_inflight_frames", "Up to 2"));
            }
            CoreRenderBackend::Software => {
                options.push(("ppsspp_backend", "none"));
                options.push(("ppsspp_software_rendering", "enabled"));
                options.push(("ppsspp_auto_frameskip", "enabled"));
            }
            CoreRenderBackend::VulkanParallelRdp
            | CoreRenderBackend::VulkanParallelGs
            | CoreRenderBackend::Metal => {}
        },
        "ps2" => {
            options.push(("pcsx2_fastcdvd", "enabled"));
            match backend {
                CoreRenderBackend::Vulkan => options.push(("pcsx2_renderer", "Vulkan")),
                CoreRenderBackend::VulkanParallelGs => options.push(("pcsx2_renderer", "paraLLEl-GS")),
                CoreRenderBackend::OpenGlCore { .. } | CoreRenderBackend::OpenGlCompat => {
                    options.push(("pcsx2_renderer", "OpenGL"));
                }
                CoreRenderBackend::Software => options.push(("pcsx2_renderer", "Software (SW)")),
                CoreRenderBackend::VulkanParallelRdp | CoreRenderBackend::Metal => {}
            }
        }
        "gc" => {
            // Dolphin libretro 默认 dolphin_emulation_speed = 0.0（不限速）；强制 1.0 (100%)
            // 确保画面与音频保持正常原速，不随主机高刷或空闲周期加速。
            options.push(("dolphin_emulation_speed", "1.0"));
            if backend != CoreRenderBackend::Software {
                options.push(("dolphin_renderer", "Hardware"));
                // 2 = Async (UberShaders)：消除同步编译着色器导致的 70ms+ p99 卡顿
                options.push(("dolphin_shader_compilation_mode", "2"));
                // Android Adreno Vulkan 在 StateTracker::UpdateComputeDescriptorSet 执行
                // GPU 纹理计算着色器时会在 vkUpdateDescriptorSets 触发空指针段错误；移动端改走 CPU 解码。
                options.push((
                    "dolphin_gpu_texture_decoding",
                    if matches!(host_os, HostOs::Android | HostOs::HarmonyOs) {
                        "disabled"
                    } else {
                        "enabled"
                    },
                ));
                // 降低默认日志噪音（2 = Warning），关闭频繁刷屏通道
                options.push(("dolphin_log_level", "2"));
                options.push(("dolphin_log_boot_enabled", "disabled"));
                options.push(("dolphin_log_core_enabled", "disabled"));
                options.push(("dolphin_log_video_enabled", "disabled"));
                options.push(("dolphin_log_common_enabled", "disabled"));
            }
        }
        "dreamcast" => {
            options.push(("reicast_gdrom_fast_loading", "enabled"));
        }
        "nds" => {
            options.push(("melonds_boot_directly", "enabled"));
            options.push(("melonds_touch_mode", "Touch"));
            match backend {
                CoreRenderBackend::OpenGlCore { .. } | CoreRenderBackend::OpenGlCompat => {
                    options.push(("melonds_opengl_renderer", "enabled"));
                    options.push(("melonds_threaded_renderer", "disabled"));
                }
                _ => {
                    options.push(("melonds_threaded_renderer", "enabled"));
                    options.push(("melonds_opengl_renderer", "disabled"));
                }
            }
        }
        "java" => {
            // FreeJ2ME 默认在相对位移的 Mouse 模式；切到 Touch 模式可点击对应像素坐标。
            options.push(("freej2me_pointertype", "Touch"));
        }
        _ => {}
    }

    BackendSelection {
        platform_id,
        host_os,
        backend,
        preferred_hw,
        hw_render_allowed: hw_allowed && diagnostic.is_none(),
        reject_gl_hw_render,
        force_vulkan_n64,
        options,
        diagnostic,
    }
}

/// 关闭硬件渲染时同时拒绝前端偏好与实际上下文请求。
pub(super) static HW_RENDER_ALLOWED: AtomicBool = AtomicBool::new(true);
/// `ENV_GET_PREFERRED_HW_RENDER` 应答目标上下文（对应 `PreferredHwContext as u8`）。
static PREFERRED_HW: AtomicU8 = AtomicU8::new(PreferredHwContext::None as u8);
/// 严格 Vulkan 模式（启用时在 `ENV_SET_HW_RENDER` 拒绝核心退回 GL，避免触发 macOS GL 4.1 断言崩）。
pub(super) static REJECT_GL_HW_RENDER: AtomicBool = AtomicBool::new(false);
pub(super) static FORCE_VULKAN_N64: AtomicBool = AtomicBool::new(false);
static LAST_BACKEND_DIAGNOSTIC: Mutex<Option<String>> = Mutex::new(None);

pub(super) fn preferred_hw_context() -> PreferredHwContext {
    PreferredHwContext::from_u8(PREFERRED_HW.load(Ordering::Relaxed))
}

pub(super) fn last_backend_diagnostic() -> Option<String> {
    LAST_BACKEND_DIAGNOSTIC.lock().unwrap().clone()
}

pub(super) fn select_runtime_for_profile(platform_id: &'static str) -> BackendSelection {
    let host_os = HostOs::current();
    let probe = RuntimeCapabilityProbe::new();
    let plat_env = env_var_for(platform_id).and_then(|k| std::env::var(k).ok());
    let global_env = std::env::var("RETROBOX_RENDER_BACKEND").ok();
    resolve_backend(
        platform_id,
        host_os,
        &probe,
        plat_env.as_deref(),
        global_env.as_deref(),
    )
}

pub(super) fn apply_selection_state(sel: &BackendSelection) {
    HW_RENDER_ALLOWED.store(sel.hw_render_allowed, Ordering::Relaxed);
    PREFERRED_HW.store(sel.preferred_hw as u8, Ordering::Relaxed);
    REJECT_GL_HW_RENDER.store(sel.reject_gl_hw_render, Ordering::Relaxed);
    FORCE_VULKAN_N64.store(sel.force_vulkan_n64, Ordering::Relaxed);
    *LAST_BACKEND_DIAGNOSTIC.lock().unwrap() = sel.diagnostic.clone();
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_domain::platform::PROFILES;

    #[test]
    fn pure_2d_and_ps1_cores_select_software_on_every_os() {
        let caps = BackendCapabilities::all_desktop();
        for os in [
            HostOs::MacOs,
            HostOs::Ios,
            HostOs::Windows,
            HostOs::Linux,
            HostOs::Android,
            HostOs::HarmonyOs,
        ] {
            for id in [
                "nes",
                "gb",
                "gba",
                "snes",
                "megadrive",
                "sms",
                "gg",
                "segacd",
                "32x",
                "pce",
                "arcade",
                "atari2600",
                "wonderswan",
                "ngp",
                "pcfx",
                "saturn",
                "ps1",
                "java",
            ] {
                let sel = resolve_backend(id, os, &caps, None, None);
                assert_eq!(sel.backend, CoreRenderBackend::Software, "{id} @ {os:?}");
                assert!(!sel.hw_render_allowed, "{id} @ {os:?} must not request HW render");
                assert_eq!(sel.preferred_hw, PreferredHwContext::None);
            }
        }
    }

    #[test]
    fn nds_defaults_to_threaded_software_with_explicit_win_linux_opengl_opt_in() {
        let desktop = BackendCapabilities::all_desktop();
        let mac = resolve_backend("nds", HostOs::MacOs, &desktop, None, None);
        assert_eq!(mac.backend, CoreRenderBackend::Software);
        assert!(!mac.hw_render_allowed);
        assert!(mac.options.contains(&("melonds_threaded_renderer", "enabled")));
        assert!(mac.options.contains(&("melonds_opengl_renderer", "disabled")));

        // macOS 核心未编入 OpenGL 渲染器：即使覆盖也维持软渲染安全运行
        let mac_gl = resolve_backend("nds", HostOs::MacOs, &desktop, Some("opengl"), None);
        assert_eq!(mac_gl.backend, CoreRenderBackend::Software);

        // Windows / Linux 默认多线程软渲染，显式覆盖才切到 OpenGL
        let win_default = resolve_backend("nds", HostOs::Windows, &desktop, None, None);
        assert_eq!(win_default.backend, CoreRenderBackend::Software);
        let win_gl = resolve_backend("nds", HostOs::Windows, &desktop, Some("opengl"), None);
        assert_eq!(
            win_gl.backend,
            CoreRenderBackend::OpenGlCore {
                min_major: 3,
                min_minor: 3
            }
        );
        assert!(win_gl.hw_render_allowed);
        assert!(win_gl.options.contains(&("melonds_opengl_renderer", "enabled")));
    }

    #[test]
    fn ps2_skips_macos_gl41_and_supports_win_linux_gl42_fallback() {
        let mac_caps = BackendCapabilities::macos_typical();
        let mac_vk = resolve_backend("ps2", HostOs::MacOs, &mac_caps, None, None);
        assert_eq!(mac_vk.backend, CoreRenderBackend::Vulkan);
        assert!(mac_vk.reject_gl_hw_render);
        assert!(mac_vk.options.contains(&("pcsx2_renderer", "Vulkan")));

        let mac_no_vk = resolve_backend("ps2", HostOs::MacOs, &BackendCapabilities::software_only(), None, None);
        assert_eq!(mac_no_vk.backend, CoreRenderBackend::Software);
        assert!(mac_no_vk.options.contains(&("pcsx2_renderer", "Software (SW)")));

        // Windows 缺 Vulkan 但有 OpenGL 4.2+ 时应落在 OpenGL，而非跌软渲染
        let win_gl42_only = BackendCapabilities {
            metal_hw: false,
            vulkan_hw: false,
            vulkan_compute: false,
            vulkan_push_descriptor: false,
            gles_31: false,
            gl_core_33: true,
            gl_core_42: true,
            gl_core_43: false,
            gl_core_45: false,
            gl_compat: true,
        };
        let win_ps2 = resolve_backend("ps2", HostOs::Windows, &win_gl42_only, None, None);
        assert_eq!(
            win_ps2.backend,
            CoreRenderBackend::OpenGlCore {
                min_major: 4,
                min_minor: 2
            }
        );
        assert!(win_ps2.options.contains(&("pcsx2_renderer", "OpenGL")));
        assert!(!win_ps2.reject_gl_hw_render);

        // Windows 既无 Vulkan 又只有 GL 3.3（不足 4.2）时应退回 Software (SW)
        let win_gl33_only = BackendCapabilities {
            gl_core_42: false,
            ..win_gl42_only
        };
        let win_sw = resolve_backend("ps2", HostOs::Windows, &win_gl33_only, None, None);
        assert_eq!(win_sw.backend, CoreRenderBackend::Software);

        // 支持 RETROBOX_PS2_BACKEND=parallel-gs 覆盖
        let pgs = resolve_backend("ps2", HostOs::MacOs, &mac_caps, Some("parallel-gs"), None);
        assert_eq!(pgs.backend, CoreRenderBackend::VulkanParallelGs);
        assert!(pgs.options.contains(&("pcsx2_renderer", "paraLLEl-GS")));

        // Android 设备若 Vulkan 缺少 VK_KHR_push_descriptor（如虚拟 GPU / 旧驱动），自动跳过 Vulkan 选 GLES / SW
        let android_no_push_desc = BackendCapabilities {
            vulkan_push_descriptor: false,
            ..BackendCapabilities::all_desktop()
        };
        let android_gl = resolve_backend("ps2", HostOs::Android, &android_no_push_desc, None, None);
        assert_eq!(android_gl.backend, CoreRenderBackend::OpenGlCompat);
        assert!(android_gl.options.contains(&("pcsx2_renderer", "OpenGL")));
        assert_eq!(android_gl.preferred_hw, PreferredHwContext::OpenGlCompat);

        // Android 设备既缺 push_descriptor 又只有 OpenGL ES 3.0（不足 3.1）时，自动降级到 Software (SW)
        let android_es30_only = BackendCapabilities {
            gles_31: false,
            ..android_no_push_desc
        };
        let android_es30_sw = resolve_backend("ps2", HostOs::Android, &android_es30_only, None, None);
        assert_eq!(android_es30_sw.backend, CoreRenderBackend::Software);
        assert!(!android_es30_sw.hw_render_allowed);
        assert!(android_es30_sw.options.contains(&("pcsx2_renderer", "Software (SW)")));

        let android_no_gl_no_push = BackendCapabilities {
            gles_31: false,
            gl_compat: false,
            gl_core_33: false,
            ..android_no_push_desc
        };
        let android_sw = resolve_backend("ps2", HostOs::Android, &android_no_gl_no_push, None, None);
        assert_eq!(android_sw.backend, CoreRenderBackend::Software);
        assert!(android_sw.options.contains(&("pcsx2_renderer", "Software (SW)")));

        let android_gl_ovr = resolve_backend(
            "ps2",
            HostOs::Android,
            &BackendCapabilities::software_only(),
            Some("opengl"),
            None,
        );
        assert_eq!(android_gl_ovr.backend, CoreRenderBackend::OpenGlCompat);
    }

    #[test]
    fn n64_fits_desktop_vulkan_compute_and_mobile_gles() {
        let no_compute = BackendCapabilities {
            vulkan_compute: false,
            ..BackendCapabilities::all_desktop()
        };
        // 缺少 Vulkan Compute 时 ParaLLEl-RDP 不可用，桌面端回退 GLideN64 (OpenGL Core 3.3 + HLE RSP)
        let win_fallback = resolve_backend("n64", HostOs::Windows, &no_compute, None, None);
        assert_eq!(
            win_fallback.backend,
            CoreRenderBackend::OpenGlCore {
                min_major: 3,
                min_minor: 3
            }
        );
        assert!(win_fallback.options.contains(&("mupen64plus-rdp-plugin", "gliden64")));
        assert!(win_fallback.options.contains(&("mupen64plus-rsp-plugin", "hle")));

        // 移动端（Android / HarmonyOS）默认更适配 OpenGlCompat (GLideN64 ES)
        let android = resolve_backend(
            "n64",
            HostOs::Android,
            &BackendCapabilities::all_desktop(),
            None,
            None,
        );
        assert_eq!(android.backend, CoreRenderBackend::OpenGlCompat);
        assert!(android.options.contains(&("mupen64plus-rdp-plugin", "gliden64")));
    }

    #[test]
    fn psp_falls_back_vulkan_then_opengl_then_software() {
        let all = BackendCapabilities::all_desktop();
        assert_eq!(resolve_backend("psp", HostOs::MacOs, &all, None, None).backend, CoreRenderBackend::Vulkan);

        let no_vk = BackendCapabilities {
            vulkan_hw: false,
            vulkan_compute: false,
            ..all
        };
        let gl = resolve_backend("psp", HostOs::MacOs, &no_vk, None, None);
        assert_eq!(gl.backend, CoreRenderBackend::OpenGlCompat);
        assert!(gl.hw_render_allowed);
        assert!(gl.options.contains(&("ppsspp_backend", "opengl")));

        let sw = resolve_backend("psp", HostOs::MacOs, &BackendCapabilities::software_only(), None, None);
        assert_eq!(sw.backend, CoreRenderBackend::Software);
        assert!(!sw.hw_render_allowed);
        assert!(sw.options.contains(&("ppsspp_backend", "none")));
        assert!(sw.options.contains(&("ppsspp_software_rendering", "enabled")));
    }

    #[test]
    fn dreamcast_and_3ds_report_diagnostic_when_no_usable_hw_backend() {
        let sw_only = BackendCapabilities::software_only();
        let dc = resolve_backend("dreamcast", HostOs::Linux, &sw_only, None, None);
        assert!(!dc.hw_render_allowed);
        assert!(dc.diagnostic.is_some());

        // Dolphin Libretro 无软件渲染器：既无 Vulkan 又无 GL 3.3+ 时必须给出明确诊断
        let gc_sw = resolve_backend("gc", HostOs::Linux, &sw_only, None, None);
        assert!(!gc_sw.hw_render_allowed);
        assert!(gc_sw.diagnostic.is_some());

        let citra_mac_no_vk = resolve_backend("3ds", HostOs::MacOs, &sw_only, None, None);
        assert!(!citra_mac_no_vk.hw_render_allowed);
        assert!(citra_mac_no_vk.diagnostic.is_some());

        // PSV 在 macOS 强制 Vulkan + double-buffer，无硬件渲染器时明确诊断
        let psv_mac = resolve_backend("psv", HostOs::MacOs, &BackendCapabilities::all_desktop(), None, None);
        assert_eq!(psv_mac.backend, CoreRenderBackend::Vulkan);
        assert!(psv_mac.reject_gl_hw_render);
        assert!(psv_mac.options.contains(&("vita3k_backend_renderer", "Vulkan")));
        assert!(psv_mac.options.contains(&("vita3k_memory_mapping", "double-buffer")));
        assert!(psv_mac.options.contains(&("vita3k_async_pipeline", "enabled")));
        assert!(psv_mac.options.contains(&("vita3k_cpu_opt", "enabled")));

        let psv_mac_gl = resolve_backend("psv", HostOs::MacOs, &BackendCapabilities::all_desktop(), Some("opengl"), None);
        assert!(psv_mac_gl.diagnostic.is_some());

        let psv_mac_sw = resolve_backend("psv", HostOs::MacOs, &sw_only, None, None);
        assert!(!psv_mac_sw.hw_render_allowed);
        assert!(psv_mac_sw.diagnostic.is_some());

        // Windows 上仅 GL 4.3 满足 Citra，GL 4.1 不可满足
        let win_41 = BackendCapabilities::macos_typical();
        let citra_win_41 = resolve_backend(
            "3ds",
            HostOs::Windows,
            &BackendCapabilities {
                vulkan_hw: false,
                ..win_41
            },
            None,
            None,
        );
        assert!(!citra_win_41.hw_render_allowed);
        assert!(citra_win_41.diagnostic.is_some());
    }

    #[test]
    fn wiiu_prefers_metal_then_vulkan_on_macos_and_vulkan_then_gl45_on_win_linux() {
        let caps = BackendCapabilities::macos_typical();
        let mac_mtl = resolve_backend("wiiu", HostOs::MacOs, &caps, None, None);
        assert_eq!(mac_mtl.backend, CoreRenderBackend::Metal);
        assert_eq!(mac_mtl.preferred_hw, PreferredHwContext::Metal);
        assert!(mac_mtl.hw_render_allowed);
        assert!(mac_mtl.reject_gl_hw_render);
        assert!(mac_mtl.options.contains(&("cemu_gpu_api", "Metal")));

        // 覆盖回退 Step 1 MoltenVK
        let mac_vk_ovr = resolve_backend("wiiu", HostOs::MacOs, &caps, Some("vulkan"), None);
        assert_eq!(mac_vk_ovr.backend, CoreRenderBackend::Vulkan);
        assert_eq!(mac_vk_ovr.preferred_hw, PreferredHwContext::Vulkan);
        assert!(mac_vk_ovr.options.contains(&("cemu_gpu_api", "Vulkan")));

        // Metal 不可用时自动降级 MoltenVK
        let no_metal = BackendCapabilities {
            metal_hw: false,
            ..caps
        };
        let mac_vk_fallback = resolve_backend("wiiu", HostOs::MacOs, &no_metal, None, None);
        assert_eq!(mac_vk_fallback.backend, CoreRenderBackend::Vulkan);

        // Windows/Linux 不选 Metal，按 Vulkan -> OpenGL 4.5 -> 4.1 推进
        let desktop = BackendCapabilities::all_desktop();
        let lin_vk = resolve_backend("wiiu", HostOs::Linux, &desktop, None, None);
        assert_eq!(lin_vk.backend, CoreRenderBackend::Vulkan);
        let lin_gl = resolve_backend(
            "wiiu",
            HostOs::Linux,
            &BackendCapabilities {
                vulkan_hw: false,
                vulkan_compute: false,
                ..desktop
            },
            None,
            None,
        );
        assert_eq!(
            lin_gl.backend,
            CoreRenderBackend::OpenGlCore {
                min_major: 4,
                min_minor: 5,
            }
        );
    }

    #[test]
    fn every_platform_profile_has_defined_fit_resolution() {
        let caps = BackendCapabilities::all_desktop();
        for profile in PROFILES {
            let sel = resolve_backend(profile.id, HostOs::MacOs, &caps, None, None);
            assert!(sel.diagnostic.is_none(), "unexpected error for {}: {:?}", profile.id, sel.diagnostic);
        }
    }

    #[test]
    fn per_core_performance_defaults_match_registered_option_tokens() {
        let caps = BackendCapabilities::all_desktop();

        let gc = resolve_backend("gc", HostOs::MacOs, &caps, None, None);
        assert!(gc.options.contains(&("dolphin_emulation_speed", "1.0")));
        assert!(gc.options.contains(&("dolphin_shader_compilation_mode", "2")));
        assert!(gc.options.contains(&("dolphin_gpu_texture_decoding", "enabled")));
        assert!(gc.options.contains(&("dolphin_log_level", "2")));
        assert!(gc.options.contains(&("dolphin_log_video_enabled", "disabled")));

        let gc_android = resolve_backend("gc", HostOs::Android, &caps, None, None);
        assert!(gc_android.options.contains(&("dolphin_gpu_texture_decoding", "disabled")));

        let citra = resolve_backend("3ds", HostOs::MacOs, &caps, None, None);
        assert!(citra.options.contains(&("citra_use_hw_shaders", "enabled")));
        assert!(citra.options.contains(&("citra_async_shaders", "enabled")));
        assert!(citra.options.contains(&("citra_layout_option", "Default Top-Bottom Screen")));
        assert!(citra.options.contains(&("citra_swap_screen", "Top")));
        assert!(citra.options.contains(&("citra_use_hw_shader_cache", "disabled")));

        let wiiu = resolve_backend("wiiu", HostOs::MacOs, &caps, None, None);
        assert!(wiiu.options.contains(&("cemu_render_ahead", "enabled")));
        assert!(wiiu.options.contains(&("cemu_log_to_file", "disabled")));
        assert!(wiiu.options.contains(&("cemu_async_shader_compile", "enabled")));

        let n64 = resolve_backend("n64", HostOs::MacOs, &caps, None, None);
        assert!(n64.options.contains(&("mupen64plus-FrameDuping", "True")));

        let psp = resolve_backend("psp", HostOs::MacOs, &caps, None, None);
        assert!(psp.options.contains(&("ppsspp_inflight_frames", "Up to 2")));

        let dc = resolve_backend("dreamcast", HostOs::MacOs, &caps, None, None);
        assert!(dc.options.contains(&("reicast_gdrom_fast_loading", "enabled")));

        let ps2 = resolve_backend("ps2", HostOs::MacOs, &caps, None, None);
        assert!(ps2.options.contains(&("pcsx2_fastcdvd", "enabled")));
    }
}
