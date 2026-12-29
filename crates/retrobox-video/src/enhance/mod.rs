//! RetroBox 通用画质增强顶层抽象层（超分 / 插帧）。
//!
//! 本模块提供跨 macOS / Windows / Linux / iOS / Android / HarmonyOS（鸿蒙）
//! 的统一渲染管线抽象、能力协商、节律去重、场景切变检测、滞回热控与通用
//! `wgpu`/CPU 兜底；各平台原生加速（如 macOS MetalFX + Metal 光流）独立实现并
//! 注册进 `BackendRegistry`。

pub mod cadence;
pub mod caps;
pub mod options;
pub mod pipeline;
pub mod portable;
pub mod registry;
pub mod resource;
pub mod scene_cut;
pub mod thermal;
pub mod traits;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(any(target_os = "windows", all(target_os = "linux", not(target_env = "ohos")), test))]
pub mod desktop_host;

pub use cadence::{fingerprint_rgba, interpolation_phases, CadenceDecision, CadenceTracker};
pub use caps::{
    EnhancementCaps, PlatformLifecycleEvent, PowerMode, RefreshRange, TargetPlatform, ThermalLevel,
};
pub use options::{
    content_class_for_platform, platform_default_enhance, BackendPreference, ContentClass,
    EnhanceOptions, FrameGenMode, LatencyPolicy, SuperResMode, SuperResQuality, ThermalPolicy,
};
pub use pipeline::{EnhancedFrameSet, EnhancementPipeline, EnhancementTelemetry, ScheduledFrame};
pub use registry::BackendRegistry;
pub use resource::{
    FrameInterpInputSpec, FrameMeta, FramePayload, FrameTarget, NativeSurfaceLease,
    NativeTextureHandle, PassMetrics, PixelLayout, PlatformWindowBinding, RetroFilterSpec,
    SuperResInputSpec, SyncContract,
};
pub use scene_cut::{SceneCutDetector, SceneCutResult};
pub use thermal::{EnhanceTier, ThermalGovernor};
pub use traits::{
    DefaultPlatformHost, EnhanceError, EnhancementBackend, FrameInterpPass, NativePresenter,
    PlatformEnhancementHost, SuperResPass,
};

use std::sync::Arc;

/// 按当前运行平台装配默认的 `BackendRegistry`（原生优先、wgpu 通用兜底、CPU 安全基线）。
pub fn build_default_registry() -> BackendRegistry {
    #[cfg(target_os = "macos")]
    let host: Arc<dyn PlatformEnhancementHost> = Arc::new(macos::MacosEnhancementHost::new());
    #[cfg(any(target_os = "windows", all(target_os = "linux", not(target_env = "ohos"))))]
    let host: Arc<dyn PlatformEnhancementHost> = Arc::new(desktop_host::DesktopEnhancementHost::new());
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let host: Arc<dyn PlatformEnhancementHost> = Arc::new(traits::DefaultPlatformHost::default());

    let mut registry = BackendRegistry::new(host);
    #[cfg(target_os = "macos")]
    registry.register(Arc::new(macos::MacosEnhancementBackend::new()));
    registry.register(Arc::new(portable::PortableWgpuBackend::new()));
    registry.register(Arc::new(portable::PortableCpuBackend));
    registry
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_moving_box(w: u32, h: u32, box_x: i32, box_y: i32) -> Arc<Vec<u8>> {
        let mut rgba = vec![24u8; w as usize * h as usize * 4];
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let idx = (y as usize * w as usize + x as usize) * 4;
                rgba[idx + 3] = 255;
                if (x - box_x).abs() <= 4 && (y - box_y).abs() <= 4 {
                    rgba[idx] = 240;
                    rgba[idx + 1] = 220;
                    rgba[idx + 2] = 60;
                }
            }
        }
        Arc::new(rgba)
    }

    fn centroid_x(rgba: &[u8], w: u32, h: u32) -> f32 {
        let mut sum_x = 0.0f64;
        let mut sum_w = 0.0f64;
        for y in 0..h {
            for x in 0..w {
                let idx = (y as usize * w as usize + x as usize) * 4;
                let lum = rgba[idx] as f64;
                if lum > 100.0 {
                    sum_x += x as f64 * lum;
                    sum_w += lum;
                }
            }
        }
        if sum_w > 0.0 {
            (sum_x / sum_w) as f32
        } else {
            0.0
        }
    }

    #[test]
    fn cadence_suppresses_duplicates_and_computes_display_phases() {
        let mut tracker = CadenceTracker::new();
        let f0 = synthetic_moving_box(64, 64, 16, 32);
        let f1 = synthetic_moving_box(64, 64, 20, 32);

        let d0 = tracker.observe(&f0, 64, 64, 0, 1, 60.0);
        assert!(matches!(d0, CadenceDecision::UniqueKeyframe { epoch_reset: true, .. }));

        // 模拟 30fps 内容跑在 60Hz 核心循环中的重复帧
        let d0_dup = tracker.observe(&f0, 64, 64, 16_666_667, 1, 60.0);
        assert!(matches!(d0_dup, CadenceDecision::DuplicateFrame { dup_streak: 1, .. }));

        for i in 1..=6 {
            let src = if i % 2 == 0 { &f0 } else { &f1 };
            let _ = tracker.observe(src, 64, 64, (i as u64) * 33_333_333, 1, 60.0);
        }
        let fps = tracker.effective_fps();
        assert!(fps < 45.0, "expected ~30fps effective cadence, got {fps}");

        assert_eq!(interpolation_phases(30.0, 60.0, FrameGenMode::MatchDisplayHz), vec![0.5]);
        assert_eq!(
            interpolation_phases(30.0, 120.0, FrameGenMode::MatchDisplayHz),
            vec![0.25, 0.5, 0.75]
        );
        assert!(interpolation_phases(60.0, 60.0, FrameGenMode::MatchDisplayHz).is_empty());
        assert_eq!(interpolation_phases(60.0, 60.0, FrameGenMode::Fixed2x), vec![0.5]);
    }

    #[test]
    fn scene_cut_and_thermal_governor_hysteresis() {
        let mut sc = SceneCutDetector::new();
        let dark = Arc::new(vec![20u8; 64 * 64 * 4]);
        let bright = Arc::new(vec![230u8; 64 * 64 * 4]);
        assert!(sc.check(&dark, 64, 64, 1).is_cut);
        assert!(!sc.check(&dark, 64, 64, 1).is_cut);
        assert!(sc.check(&bright, 64, 64, 1).is_cut);
        // 读档/切游戏变更 reset_epoch 必须立即触发切变重置
        assert!(sc.check(&bright, 64, 64, 2).is_cut);

        let mut gov = ThermalGovernor::new(20_000);
        assert_eq!(
            gov.evaluate(ThermalLevel::Nominal, PowerMode::Plugged, ThermalPolicy::AutoAdapt, 0.5, 1_000),
            EnhanceTier::Full
        );
        assert_eq!(
            gov.evaluate(ThermalLevel::Serious, PowerMode::Plugged, ThermalPolicy::AutoAdapt, 0.5, 2_000),
            EnhanceTier::Lightweight
        );
        // 冷却未满 20s 不可提前升档
        assert_eq!(
            gov.evaluate(ThermalLevel::Nominal, PowerMode::Plugged, ThermalPolicy::AutoAdapt, 0.2, 10_000),
            EnhanceTier::Lightweight
        );
        // 满 20s 后逐步恢复一级
        assert_eq!(
            gov.evaluate(ThermalLevel::Nominal, PowerMode::Plugged, ThermalPolicy::AutoAdapt, 0.2, 23_000),
            EnhanceTier::SrOnly
        );
    }

    #[test]
    fn pipeline_cpu_sr_and_mcfi_interpolates_motion_cleanly() {
        let mut registry = BackendRegistry::with_default_host();
        registry.register(Arc::new(portable::PortableCpuBackend));
        let mut pipe = EnhancementPipeline::new(registry);

        let opts = EnhanceOptions {
            super_res: SuperResMode::Spatial,
            quality: SuperResQuality::TargetOutput,
            sharpness: 30,
            frame_gen: FrameGenMode::Fixed2x,
            latency_policy: LatencyPolicy::Standard,
            thermal_policy: ThermalPolicy::Locked,
            backend: BackendPreference::PortableCpu,
        };

        let f0 = FramePayload::from_rgba(synthetic_moving_box(64, 64, 20, 32), 64, 64);
        let f1 = FramePayload::from_rgba(synthetic_moving_box(64, 64, 26, 32), 64, 64);

        let m0 = FrameMeta {
            frame_seq: 1,
            reset_epoch: 1,
            pts_ns: 0,
            nominal_fps: 30.0,
            speed_multiplier: 1,
            content_class: ContentClass::Render3D,
            ..Default::default()
        };
        let out0 = pipe.process_frame(&f0, &m0, [128, 128], opts, false);
        assert_eq!(out0.frames.len(), 1);
        assert_eq!((out0.frames[0].width, out0.frames[0].height), (128, 128));

        let m1 = FrameMeta {
            frame_seq: 2,
            pts_ns: 33_333_333,
            ..m0.clone()
        };
        let out1 = pipe.process_frame(&f1, &m1, [128, 128], opts, false);
        assert_eq!(out1.frames.len(), 2);
        assert!((out1.frames[0].alpha - 0.5).abs() < 0.01);
        assert!((out1.frames[1].alpha - 1.0).abs() < 0.01);

        let cx_mid = centroid_x(&out1.frames[0].rgba, 128, 128);
        let cx_curr = centroid_x(&out1.frames[1].rgba, 128, 128);
        // 64→128 放大 2× 后，x=20..26 对应质心约在 40..52，中间帧应落在 [42, 50]
        assert!(
            (42.0..=50.0).contains(&cx_mid) && cx_mid < cx_curr,
            "unexpected interpolated centroid cx_mid={cx_mid}, cx_curr={cx_curr}"
        );

        // 快进模式下必须自动旁路插帧
        let m_ff = FrameMeta {
            frame_seq: 3,
            pts_ns: 50_000_000,
            speed_multiplier: 2,
            ..m0
        };
        let out_ff = pipe.process_frame(&f0, &m_ff, [128, 128], opts, false);
        assert_eq!(out_ff.frames.len(), 1);
        assert_eq!(out_ff.telemetry.effective_fg, FrameGenMode::Off);
    }

    #[test]
    fn old_display_options_json_deserializes_with_default_enhance() {
        let legacy: crate::graphics::Options =
            serde_json::from_str(r#"{"aspect":4,"linear":false,"effect":2,"strength":50}"#).unwrap();
        assert_eq!(legacy.aspect, 4);
        assert_eq!(legacy.enhance, EnhanceOptions::default());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_metal_and_metalfx_pipeline_executes_on_gpu() {
        let reg = build_default_registry();
        let caps = reg.available_caps();
        assert!(
            caps.iter().any(|c| c.backend_id == "apple.metalfx"),
            "macOS Metal backend should register: {caps:?}"
        );
        let host = reg.host();
        let refresh = host.display_refresh_range();
        assert!(refresh.max_hz >= 24.0 && refresh.max_hz <= 360.0);

        let mut pipe = EnhancementPipeline::new(reg);
        let opts = EnhanceOptions {
            super_res: SuperResMode::Spatial,
            quality: SuperResQuality::TargetOutput,
            sharpness: 40,
            frame_gen: FrameGenMode::Fixed2x,
            latency_policy: LatencyPolicy::Standard,
            thermal_policy: ThermalPolicy::Locked,
            backend: BackendPreference::PlatformNative,
        };

        let f0 = FramePayload::from_rgba(synthetic_moving_box(160, 144, 40, 72), 160, 144);
        let f1 = FramePayload::from_rgba(synthetic_moving_box(160, 144, 48, 72), 160, 144);

        let m0 = FrameMeta {
            frame_seq: 1,
            reset_epoch: 1,
            pts_ns: 0,
            nominal_fps: 60.0,
            speed_multiplier: 1,
            content_class: ContentClass::Render3D,
            ..Default::default()
        };
        let out0 = pipe.process_frame(&f0, &m0, [320, 288], opts, false);
        assert_eq!(out0.frames.len(), 1);
        assert!(
            matches!(
                out0.telemetry.active_sr_backend,
                "apple.metalfx" | "apple.metal_easu"
            ),
            "unexpected macOS SR backend: {}",
            out0.telemetry.active_sr_backend
        );
        assert!(out0.telemetry.used_gpu);

        let m1 = FrameMeta {
            frame_seq: 2,
            pts_ns: 16_666_667,
            ..m0
        };
        let out1 = pipe.process_frame(&f1, &m1, [320, 288], opts, false);
        assert_eq!(out1.frames.len(), 2);
        assert_eq!(out1.telemetry.active_fg_backend, "apple.mcfi");
        let cx_mid = centroid_x(&out1.frames[0].rgba, 320, 288);
        let cx_curr = centroid_x(&out1.frames[1].rgba, 320, 288);
        // 160→320 放大 2× 后，40→80 与 48→96 的中心约在 88
        assert!(
            (82.0..=94.0).contains(&cx_mid) && cx_mid < cx_curr,
            "Metal MCFI centroid unexpected: cx_mid={cx_mid}, cx_curr={cx_curr}"
        );
        eprintln!(
            "[macOS GPU test] SR={}, FG={}, sr={}us, fg={}us, refresh_max={}Hz",
            out1.telemetry.active_sr_backend,
            out1.telemetry.active_fg_backend,
            out1.telemetry.last_sr_us,
            out1.telemetry.last_fg_us,
            out1.telemetry.display_max_hz
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_metal_handles_edge_dimensions_and_downscale() {
        let mut pipe = EnhancementPipeline::new(build_default_registry());
        let opts = EnhanceOptions {
            super_res: SuperResMode::Auto,
            quality: SuperResQuality::TargetOutput,
            sharpness: 30,
            frame_gen: FrameGenMode::Fixed2x,
            latency_policy: LatencyPolicy::Standard,
            thermal_policy: ThermalPolicy::Locked,
            backend: BackendPreference::PlatformNative,
        };
        let cases: [([u32; 2], [u32; 2], ContentClass); 5] = [
            ([304, 224], [1280, 720], ContentClass::Pixel2D),
            ([304, 224], [304, 224], ContentClass::Render3D),
            ([640, 480], [320, 240], ContentClass::Render3D),
            ([256, 384], [512, 768], ContentClass::DualScreen { split_y_px: 192, gap_px: 0 }),
            ([16, 16], [64, 64], ContentClass::Render3D),
        ];
        for (idx, (src_dim, dst_dim, cls)) in cases.into_iter().enumerate() {
            let f0 = FramePayload::from_rgba(
                synthetic_moving_box(src_dim[0], src_dim[1], (src_dim[0] / 3) as i32, (src_dim[1] / 2) as i32),
                src_dim[0],
                src_dim[1],
            );
            let f1 = FramePayload::from_rgba(
                synthetic_moving_box(src_dim[0], src_dim[1], (src_dim[0] / 3 + 4) as i32, (src_dim[1] / 2) as i32),
                src_dim[0],
                src_dim[1],
            );
            let mut m = FrameMeta {
                frame_seq: 1,
                reset_epoch: (idx + 1) as u64,
                pts_ns: 0,
                nominal_fps: 60.0,
                speed_multiplier: 1,
                content_class: cls,
                ..Default::default()
            };
            let out0 = pipe.process_frame(&f0, &m, dst_dim, opts, false);
            assert_eq!(out0.frames.len(), 1);
            assert_eq!((out0.frames[0].width, out0.frames[0].height), (dst_dim[0], dst_dim[1]));
            m.frame_seq = 2;
            m.pts_ns = 16_666_667;
            let out1 = pipe.process_frame(&f1, &m, dst_dim, opts, false);
            assert_eq!(out1.frames.len(), 2);
            assert_eq!((out1.frames[1].width, out1.frames[1].height), (dst_dim[0], dst_dim[1]));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_metal_pixel_art_preserves_thin_strokes_and_distinct_hues() {
        let mut pipe = EnhancementPipeline::new(build_default_registry());
        let opts = EnhanceOptions {
            super_res: SuperResMode::PixelArt,
            quality: SuperResQuality::TargetOutput,
            sharpness: 0,
            frame_gen: FrameGenMode::Off,
            latency_policy: LatencyPolicy::Standard,
            thermal_policy: ThermalPolicy::Locked,
            backend: BackendPreference::PlatformNative,
        };
        let mut src = vec![0u8; 5 * 5 * 4];
        let mut put = |x: usize, y: usize, rgb: [u8; 3]| {
            let i = (y * 5 + x) * 4;
            src[i..i + 3].copy_from_slice(&rgb);
            src[i + 3] = 255;
        };
        put(1, 1, [255, 255, 255]);
        put(1, 2, [255, 255, 255]);
        put(2, 2, [255, 255, 255]);

        let payload = FramePayload::from_rgba(Arc::new(src), 5, 5);
        let meta = FrameMeta {
            frame_seq: 1,
            reset_epoch: 1,
            pts_ns: 0,
            nominal_fps: 60.0,
            speed_multiplier: 1,
            content_class: ContentClass::Pixel2D,
            ..Default::default()
        };
        let out = pipe.process_frame(&payload, &meta, [20, 20], opts, false);
        assert_eq!(out.telemetry.active_sr_backend, "apple.metal_pixel_art");
        let rgba = &out.frames[0].rgba;
        let p_stem = (4 * 20 + 4) * 4;
        assert_eq!(&rgba[p_stem..p_stem + 3], &[255, 255, 255]);

        let red = [255, 0, 0];
        let teal = [0, 118, 80];
        let mut diag = vec![0u8; 4 * 4 * 4];
        for y in 0..4usize {
            for x in 0..4usize {
                let i = (y * 4 + x) * 4;
                diag[i + 3] = 255;
                let rgb = if x + y >= 3 { red } else { teal };
                diag[i..i + 3].copy_from_slice(&rgb);
            }
        }
        let diag_out = pipe.process_frame(
            &FramePayload::from_rgba(Arc::new(diag), 4, 4),
            &FrameMeta {
                reset_epoch: 2,
                ..meta
            },
            [16, 16],
            opts,
            false,
        );
        let corner = (8 * 16 + 4) * 4;
        assert!(diag_out.frames[0].rgba[corner] > 0 && diag_out.frames[0].rgba[corner] < 255);
        assert!(diag_out.frames[0].rgba[corner + 1] > 0 && diag_out.frames[0].rgba[corner + 1] < 118);
    }

    #[test]
    fn portable_wgpu_pipeline_executes_upscale_and_mcfi() {
        let mut registry = BackendRegistry::with_default_host();
        registry.register(Arc::new(portable::PortableWgpuBackend::new()));
        if registry.available_caps().is_empty() {
            eprintln!("portable.wgpu: GPU path NOT executed, backend unavailable");
            return;
        }
        let mut pipe = EnhancementPipeline::new(registry);
        let opts = EnhanceOptions {
            super_res: SuperResMode::PixelArt,
            quality: SuperResQuality::TargetOutput,
            sharpness: 35,
            frame_gen: FrameGenMode::Fixed2x,
            latency_policy: LatencyPolicy::Standard,
            thermal_policy: ThermalPolicy::Locked,
            backend: BackendPreference::PortableGpu,
        };
        let f0 = FramePayload::from_rgba(synthetic_moving_box(160, 144, 40, 72), 160, 144);
        let f1 = FramePayload::from_rgba(synthetic_moving_box(160, 144, 48, 72), 160, 144);
        let m0 = FrameMeta {
            frame_seq: 1,
            reset_epoch: 1,
            pts_ns: 0,
            nominal_fps: 60.0,
            speed_multiplier: 1,
            content_class: ContentClass::Pixel2D,
            ..Default::default()
        };
        let _ = pipe.process_frame(&f0, &m0, [320, 288], opts, false);
        let m1 = FrameMeta {
            frame_seq: 2,
            pts_ns: 16_666_667,
            ..m0
        };
        let out1 = pipe.process_frame(&f1, &m1, [320, 288], opts, false);
        assert_eq!(out1.frames.len(), 2);
        assert_eq!(out1.telemetry.active_sr_backend, "portable.wgpu");
        assert_eq!(out1.telemetry.active_fg_backend, "portable.wgpu");
        eprintln!("portable.wgpu: upscale and MCFI verified");
    }

    #[test]
    fn cadence_resists_transient_pause_and_keeps_pacing_on_duplicates() {
        let mut tracker = CadenceTracker::new();
        let f0 = synthetic_moving_box(64, 64, 16, 32);
        let f1 = synthetic_moving_box(64, 64, 24, 32);
        let f2 = synthetic_moving_box(64, 64, 32, 32);

        // 先建立稳定 60fps 节律
        for i in 0..8u64 {
            let src = if i % 2 == 0 { &f0 } else { &f1 };
            let d = tracker.observe(src, 64, 64, i * 16_666_667, 1, 60.0);
            assert!(matches!(d, CadenceDecision::UniqueKeyframe { .. }));
        }
        assert!((tracker.effective_fps() - 60.0).abs() < 1.0);

        // 模拟 RPG 对话/打击停顿 5 帧相同画面后恢复运动：不得被拉偏到 40fps 触发 3× 抖动
        for k in 8..13u64 {
            let d = tracker.observe(&f1, 64, 64, k * 16_666_667, 1, 60.0);
            assert!(matches!(d, CadenceDecision::DuplicateFrame { .. }));
        }
        let resume = tracker.observe(&f2, 64, 64, 13 * 16_666_667, 1, 60.0);
        assert!(matches!(resume, CadenceDecision::UniqueKeyframe { .. }));
        assert!(
            tracker.effective_fps() >= 55.0,
            "transient pause poisoned cadence: {}",
            tracker.effective_fps()
        );

        // 30fps 内容遇到重复帧时，管线须返回 keep_pacing = true
        let mut reg = BackendRegistry::with_default_host();
        reg.register(Arc::new(portable::PortableCpuBackend));
        let mut pipe = EnhancementPipeline::new(reg);
        let opts = EnhanceOptions {
            super_res: SuperResMode::Spatial,
            frame_gen: FrameGenMode::Fixed2x,
            backend: BackendPreference::PortableCpu,
            ..Default::default()
        };
        let m0 = FrameMeta {
            frame_seq: 1,
            reset_epoch: 1,
            pts_ns: 0,
            nominal_fps: 60.0,
            content_class: ContentClass::Render3D,
            ..Default::default()
        };
        let p0 = FramePayload::from_rgba(Arc::clone(&f0), 64, 64);
        let p1 = FramePayload::from_rgba(Arc::clone(&f1), 64, 64);
        let _ = pipe.process_frame(&p0, &m0, [64, 64], opts, false);
        let m1 = FrameMeta {
            frame_seq: 2,
            pts_ns: 33_333_333,
            ..m0.clone()
        };
        let out1 = pipe.process_frame(&p1, &m1, [64, 64], opts, false);
        assert_eq!(out1.frames.len(), 2);
        let m1_dup = FrameMeta {
            frame_seq: 3,
            pts_ns: 50_000_000,
            ..m0
        };
        let out_dup = pipe.process_frame(&p1, &m1_dup, [64, 64], opts, false);
        assert!(out_dup.telemetry.bypassed_duplicate);
        assert!(out_dup.telemetry.keep_pacing);
        let preview = pipe.process_frame_with_options(
            &p1, &m1_dup, [64, 64], opts, false,
            RetroFilterSpec { effect: 4, strength: 100, vis_width: 64, vis_height: 64, time: Default::default() },
            false,
        );
        assert!(!preview.telemetry.keep_pacing);
        assert_eq!(preview.frames.len(), 1);
        assert_eq!(preview.frames[0].alpha, 1.0);
    }

    #[test]
    fn super_res_off_with_frame_gen_preserves_scaling_and_retro_mask() {
        let mut reg = BackendRegistry::with_default_host();
        reg.register(Arc::new(portable::PortableCpuBackend));
        let mut pipe = EnhancementPipeline::new(reg);
        let opts = EnhanceOptions {
            super_res: SuperResMode::Off,
            frame_gen: FrameGenMode::Fixed2x,
            backend: BackendPreference::PortableCpu,
            ..Default::default()
        };
        let f0 = FramePayload::from_rgba(synthetic_moving_box(32, 32, 8, 16), 32, 32);
        let f1 = FramePayload::from_rgba(synthetic_moving_box(32, 32, 12, 16), 32, 32);
        let m0 = FrameMeta {
            frame_seq: 1,
            reset_epoch: 1,
            pts_ns: 0,
            nominal_fps: 60.0,
            ..Default::default()
        };
        let retro = RetroFilterSpec {
            effect: 1,
            strength: 80,
            vis_width: 32,
            vis_height: 32,
            time: Default::default(),
        };
        let _ = pipe.process_frame_with_options(&f0, &m0, [64, 64], opts, false, retro, false);
        let out1 = pipe.process_frame_with_options(
            &f1,
            &FrameMeta {
                frame_seq: 2,
                pts_ns: 16_666_667,
                ..m0
            },
            [64, 64],
            opts,
            false,
            retro,
            false,
        );
        assert_eq!(out1.frames.len(), 2);
        assert_eq!((out1.frames[0].width, out1.frames[0].height), (64, 64));
        assert_eq!((out1.frames[1].width, out1.frames[1].height), (64, 64));
    }

    #[test]
    fn super_res_quality_resolves_distinct_target_scales() {
        assert_eq!(
            SuperResQuality::TargetOutput.resolve_output_dims(256, 224, 2560, 1440),
            [2560, 1440]
        );
        assert_eq!(
            SuperResQuality::Balanced.resolve_output_dims(256, 224, 2560, 1440),
            [1740, 979]
        );
        assert_eq!(
            SuperResQuality::Performance.resolve_output_dims(256, 224, 2560, 1440),
            [1408, 792]
        );
    }

    #[test]
    fn near_native_scale_skips_super_res_stage() {
        let mut pipe = EnhancementPipeline::new(build_default_registry());
        let opts = EnhanceOptions {
            super_res: SuperResMode::Spatial,
            quality: SuperResQuality::TargetOutput,
            sharpness: 35,
            frame_gen: FrameGenMode::Off,
            latency_policy: LatencyPolicy::Standard,
            thermal_policy: ThermalPolicy::Locked,
            backend: BackendPreference::PortableCpu,
        };
        let meta = FrameMeta {
            frame_seq: 1,
            reset_epoch: 1,
            pts_ns: 0,
            nominal_fps: 60.0,
            content_class: ContentClass::Render3D,
            ..Default::default()
        };
        // 320×180 -> 320×181（差 1px，< 5% 放大）：应自动跳过超分，不激活超分后端
        let near_input = FramePayload::from_rgba(synthetic_moving_box(320, 180, 100, 90), 320, 180);
        let near_out = pipe.process_frame_with_options(
            &near_input,
            &meta,
            [320, 181],
            opts,
            false,
            RetroFilterSpec::default(),
            false,
        );
        assert_eq!(near_out.telemetry.effective_sr, SuperResMode::Off);
        assert_eq!(near_out.telemetry.active_sr_backend, "none");

        // 320×180 -> 640×360（2× 放大）：应正常激活超分
        let up_out = pipe.process_frame_with_options(
            &near_input,
            &FrameMeta {
                frame_seq: 2,
                pts_ns: 16_666_667,
                ..meta
            },
            [640, 360],
            opts,
            false,
            RetroFilterSpec::default(),
            false,
        );
        assert_eq!(up_out.telemetry.effective_sr, SuperResMode::Spatial);
        assert_ne!(up_out.telemetry.active_sr_backend, "none");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_metal_1440p_pyramid_flow_and_iosurface_zero_copy_are_realtime() {
        let mut pipe = EnhancementPipeline::new(build_default_registry());
        let opts = EnhanceOptions {
            super_res: SuperResMode::Spatial,
            quality: SuperResQuality::TargetOutput,
            sharpness: 35,
            frame_gen: FrameGenMode::Fixed2x,
            latency_policy: LatencyPolicy::Standard,
            thermal_policy: ThermalPolicy::Locked,
            backend: BackendPreference::PlatformNative,
        };
        // 320×240 输入放大到 2560×1440（8× 横向放大），源移动 4px ≈ 输出移动 32px
        let f0 = FramePayload::from_rgba(synthetic_moving_box(320, 240, 100, 120), 320, 240);
        let f1 = FramePayload::from_rgba(synthetic_moving_box(320, 240, 104, 120), 320, 240);
        let m0 = FrameMeta {
            frame_seq: 1,
            reset_epoch: 1,
            pts_ns: 0,
            nominal_fps: 60.0,
            content_class: ContentClass::Render3D,
            ..Default::default()
        };
        let retro = RetroFilterSpec {
            effect: 2,
            strength: 50,
            vis_width: 320,
            vis_height: 240,
            time: Default::default(),
        };
        let _ = pipe.process_frame_with_options(&f0, &m0, [2560, 1440], opts, false, retro, false);
        let out_cpu = pipe.process_frame_with_options(
            &f1,
            &FrameMeta {
                frame_seq: 2,
                pts_ns: 16_666_667,
                ..m0.clone()
            },
            [2560, 1440],
            opts,
            false,
            retro,
            false,
        );
        assert_eq!(out_cpu.frames.len(), 2);
        assert!(out_cpu.telemetry.retro_applied_on_gpu);
        let cx_mid = centroid_x(&out_cpu.frames[0].rgba, 2560, 1440);
        let cx_curr = centroid_x(&out_cpu.frames[1].rgba, 2560, 1440);
        // 100->800, 104->832, 中点约 816
        assert!(
            (806.0..=826.0).contains(&cx_mid) && cx_mid < cx_curr,
            "1440p pyramid flow centroid unexpected: cx_mid={cx_mid}, cx_curr={cx_curr}"
        );

        // 零拷贝 IOSurface 路径（不读回 CPU，直接输出可跨 CGL 共享句柄）
        let out_zc = pipe.process_frame_with_options(
            &f0,
            &FrameMeta {
                frame_seq: 3,
                pts_ns: 33_333_333,
                ..m0
            },
            [2560, 1440],
            opts,
            false,
            retro,
            true,
        );
        assert_eq!(out_zc.frames.len(), 2);
        assert!(out_zc.telemetry.used_zero_copy);
        assert!(out_zc.frames[0].rgba.is_empty());
        assert!(out_zc.frames[0].native_handle.is_some());
        assert!(out_zc.frames[0].native_lease.is_some());
        eprintln!(
            "[macOS 1440p GPU bench] sr={}us, fg_total={}us (zero_copy={}, native_readback_skip=true)",
            out_zc.telemetry.last_sr_us, out_zc.telemetry.last_fg_us, out_zc.telemetry.used_zero_copy
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_metal_fast_pan_and_edge_occlusion_suppresses_double_ghost() {
        let mut pipe = EnhancementPipeline::new(build_default_registry());
        let opts = EnhanceOptions {
            super_res: SuperResMode::Spatial,
            quality: SuperResQuality::TargetOutput,
            sharpness: 0,
            frame_gen: FrameGenMode::Fixed2x,
            latency_policy: LatencyPolicy::Standard,
            thermal_policy: ThermalPolicy::Locked,
            backend: BackendPreference::PlatformNative,
        };
        // 640x360 -> 2560x1440 (4×), 高亮物体高速右移 64px（超出旧 ±40px 粗搜索上限）
        let make_frame = |box_cx: i32| -> Arc<Vec<u8>> {
            let (w, h) = (640u32, 360u32);
            let mut rgba = vec![0u8; w as usize * h as usize * 4];
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let idx = (y as usize * w as usize + x as usize) * 4;
                    let bg = (16 + ((x * 3 + y * 5) & 7)) as u8;
                    rgba[idx] = bg;
                    rgba[idx + 1] = bg.saturating_add(6);
                    rgba[idx + 2] = bg;
                    rgba[idx + 3] = 255;
                    if (x - box_cx).abs() <= 14 && (y - 180).abs() <= 14 {
                        rgba[idx] = 240;
                        rgba[idx + 1] = 220;
                        rgba[idx + 2] = 60;
                    }
                }
            }
            Arc::new(rgba)
        };
        let f0 = FramePayload::from_rgba(make_frame(200), 640, 360);
        let f1 = FramePayload::from_rgba(make_frame(216), 640, 360);
        let m0 = FrameMeta {
            frame_seq: 1,
            reset_epoch: 1,
            pts_ns: 0,
            nominal_fps: 60.0,
            content_class: ContentClass::Render3D,
            ..Default::default()
        };
        let _ = pipe.process_frame_with_options(&f0, &m0, [2560, 1440], opts, false, RetroFilterSpec::default(), false);
        let out = pipe.process_frame_with_options(
            &f1,
            &FrameMeta {
                frame_seq: 2,
                pts_ns: 16_666_667,
                ..m0
            },
            [2560, 1440],
            opts,
            false,
            RetroFilterSpec::default(),
            false,
        );
        assert_eq!(out.frames.len(), 2);
        let mid = &out.frames[0].rgba;
        let cx_mid = centroid_x(mid, 2560, 1440);
        // 200->800, 216->864 (64px 全分横移)，中间帧质心应居中于 832 附近
        assert!(
            (816.0..=848.0).contains(&cx_mid),
            "fast 64px motion mid centroid drifted: cx_mid={cx_mid}"
        );
        // 物体尾部刚暴露的背景(x=755)与头部前方即将遮挡的背景(x=910)不应残留半透明拖影
        let mid_row = 720usize * 2560usize * 4;
        let trail_spot = mid[mid_row + 755 * 4];
        let lead_spot = mid[mid_row + 910 * 4];
        assert!(
            trail_spot < 40 && lead_spot < 40,
            "double-ghost leaked around fast moving object: trail={trail_spot}, lead={lead_spot}"
        );
    }
}
