//! 画质增强配置契约与内容语义分类（纯数据、向后兼容 display-v1.json）。

use serde::{Deserialize, Serialize};

/// 超分辨率模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SuperResMode {
    /// 随内容分类（2D 像素 vs 3D 渲染）与平台能力自动选择。
    #[default]
    Auto,
    /// 关闭超分，仅保留基础显示缩放与复古滤镜。
    Off,
    /// 像素边缘保真超分（xBRZ / 边缘感知插值）。
    PixelArt,
    /// 通用空间超分（MetalFX Spatial / FSR 1.0 / SGSR / XEngine Spatial）。
    Spatial,
    /// 质量优先超分（若平台提供高质量/时域超分则优先，否则回落 Spatial）。
    Quality,
}

/// 超分输出倍率 / 质量档位。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SuperResQuality {
    UltraQuality,
    #[default]
    Quality,
    Balanced,
    Performance,
    /// 直接放大至当前显示视口分辨率。
    TargetOutput,
}

impl SuperResQuality {
    /// 根据质量档位计算超分输出尺寸（始终钳位到 `[1, target]`，保证 `TargetOutput` 全尺寸输出）。
    pub fn resolve_output_dims(self, in_w: u32, in_h: u32, target_w: u32, target_h: u32) -> [u32; 2] {
        let tw = target_w.max(1);
        let th = target_h.max(1);
        let iw = in_w.max(1);
        let ih = in_h.max(1);
        if tw <= iw && th <= ih {
            return [tw, th];
        }
        let scale_num_den = match self {
            Self::TargetOutput => return [tw, th],
            Self::UltraQuality => (100u64, 100u64),
            Self::Quality => (80, 100),
            Self::Balanced => (68, 100),
            Self::Performance => (55, 100),
        };
        let min_w = (iw.saturating_mul(2)).min(tw);
        let min_h = (ih.saturating_mul(2)).min(th);
        let w = ((u64::from(tw) * scale_num_den.0) / scale_num_den.1) as u32;
        let h = ((u64::from(th) * scale_num_den.0) / scale_num_den.1) as u32;
        [w.max(min_w).min(tw), h.max(min_h).min(th)]
    }
}

/// 帧生成 / 插帧模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameGenMode {
    #[default]
    Off,
    /// 固定 2× 视觉插帧（如 30→60 或 60→120）。
    Fixed2x,
    /// 自动匹配显示器最大刷新率（如 20/30→60、30→120、60→120）。
    MatchDisplayHz,
}

/// 延迟优先级策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LatencyPolicy {
    #[default]
    Standard,
    /// 低延迟模式：保留超分，自动旁路插帧以避免 0.5–1 帧缓冲延迟。
    LowLatencyBypass,
}

/// 热控与功耗自适应策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThermalPolicy {
    #[default]
    AutoAdapt,
    Locked,
    BatterySaver,
}

/// 后端偏好（排障或对比测试时可指定）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendPreference {
    #[default]
    Auto,
    PlatformNative,
    PortableGpu,
    PortableCpu,
}

/// 画面内容语义分类：用于决定默认超分算法与双屏防越界保护。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContentClass {
    #[default]
    Pixel2D,
    Render3D,
    DualScreen {
        split_y_px: u32,
        gap_px: u32,
    },
    VectorOrMixed,
}

/// 嵌入 `graphics::Options` 的可持久化增强配置（保持 `Copy` 与向后兼容）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnhanceOptions {
    pub super_res: SuperResMode,
    pub quality: SuperResQuality,
    /// 锐化强度 0..=100（RCAS / 边缘清晰度增强）。
    pub sharpness: u32,
    pub frame_gen: FrameGenMode,
    pub latency_policy: LatencyPolicy,
    pub thermal_policy: ThermalPolicy,
    pub backend: BackendPreference,
}

impl Default for EnhanceOptions {
    fn default() -> Self {
        Self {
            super_res: SuperResMode::Auto,
            quality: SuperResQuality::TargetOutput,
            sharpness: 35,
            frame_gen: FrameGenMode::Off,
            latency_policy: LatencyPolicy::Standard,
            thermal_policy: ThermalPolicy::AutoAdapt,
            backend: BackendPreference::Auto,
        }
    }
}

impl EnhanceOptions {
    pub fn normalize(mut self) -> Self {
        self.sharpness = self.sharpness.min(100);
        self
    }

    pub fn preset_index(self) -> usize {
        match (self.super_res, self.frame_gen) {
            (SuperResMode::Off, FrameGenMode::Off) => 0,
            (SuperResMode::Auto, FrameGenMode::Off) => 1,
            (SuperResMode::PixelArt, FrameGenMode::Off) => 2,
            (SuperResMode::Spatial | SuperResMode::Quality, FrameGenMode::Off) => 3,
            (SuperResMode::Off, _) => 4,
            (_, FrameGenMode::Fixed2x | FrameGenMode::MatchDisplayHz) => 5,
        }
    }

    pub fn cycle_preset(&mut self, delta: i32) {
        let next = (self.preset_index() as i32 + delta).rem_euclid(6);
        match next {
            0 => {
                self.super_res = SuperResMode::Off;
                self.frame_gen = FrameGenMode::Off;
            }
            1 => {
                self.super_res = SuperResMode::Auto;
                self.frame_gen = FrameGenMode::Off;
            }
            2 => {
                self.super_res = SuperResMode::PixelArt;
                self.frame_gen = FrameGenMode::Off;
            }
            3 => {
                self.super_res = SuperResMode::Spatial;
                self.frame_gen = FrameGenMode::Off;
            }
            4 => {
                self.super_res = SuperResMode::Off;
                self.frame_gen = FrameGenMode::Fixed2x;
            }
            _ => {
                self.super_res = SuperResMode::Auto;
                self.frame_gen = FrameGenMode::MatchDisplayHz;
            }
        }
    }

    pub fn cycle_super_res(&mut self, delta: i32) {
        let order = [
            SuperResMode::Off,
            SuperResMode::Auto,
            SuperResMode::PixelArt,
            SuperResMode::Spatial,
            SuperResMode::Quality,
        ];
        let cur = order
            .iter()
            .position(|m| *m == self.super_res)
            .unwrap_or(1) as i32;
        let next = (cur + delta).rem_euclid(order.len() as i32) as usize;
        self.super_res = order[next];
    }

    pub fn cycle_frame_gen(&mut self, delta: i32) {
        let order = [
            FrameGenMode::Off,
            FrameGenMode::Fixed2x,
            FrameGenMode::MatchDisplayHz,
        ];
        let cur = order
            .iter()
            .position(|m| *m == self.frame_gen)
            .unwrap_or(0) as i32;
        let next = (cur + delta).rem_euclid(order.len() as i32) as usize;
        self.frame_gen = order[next];
    }
}

/// 根据平台标识和当前输出尺寸推断默认内容语义。
pub fn content_class_for_platform(platform: &str, width: u32, height: u32) -> ContentClass {
    match platform {
        // Only the vertically stacked DS layout has a horizontal seam.
        "nds" if width >= height => ContentClass::Pixel2D,
        "nds" => ContentClass::DualScreen {
            split_y_px: height / 2,
            gap_px: 0,
        },
        "3ds" if height > width => ContentClass::DualScreen {
            split_y_px: height / 2,
            gap_px: 0,
        },
        // Wii U `Both Screens` (1280×1200 竖向拼接 TV 720 + DRC 480) 等竖堆双屏形态：保护 TV/DRC 边界不跨屏光流
        "wiiu" if height.saturating_mul(4) > width.saturating_mul(3) => ContentClass::DualScreen {
            split_y_px: height.saturating_mul(3) / 5,
            gap_px: 0,
        },
        "ps1" | "n64" | "psp" | "dreamcast" | "gc" | "ps2" | "3ds" | "psv" | "wiiu" => {
            ContentClass::Render3D
        }
        "flash" | "java" => ContentClass::VectorOrMixed,
        _ => ContentClass::Pixel2D,
    }
}

/// 各平台推荐默认增强配置（默认保持低侵入，3D/2D 由 Auto 按需选型）。
pub fn platform_default_enhance(platform: &str) -> EnhanceOptions {
    let mut opts = EnhanceOptions::default();
    match platform {
        "ps1" | "n64" | "psp" | "dreamcast" | "gc" | "ps2" | "3ds" | "psv" | "wiiu" => {
            opts.super_res = SuperResMode::Auto;
            opts.sharpness = 40;
        }
        "nds" => {
            opts.super_res = SuperResMode::PixelArt;
            opts.sharpness = 25;
        }
        _ => {}
    }
    opts
}

#[test]
fn nds_only_splits_vertically_stacked_screens() {
    for (w, h) in [(256, 192), (512, 192), (772, 384)] {
        assert_eq!(content_class_for_platform("nds", w, h), ContentClass::Pixel2D);
    }
    assert_eq!(content_class_for_platform("nds", 256, 384),
        ContentClass::DualScreen { split_y_px: 192, gap_px: 0 });
}
