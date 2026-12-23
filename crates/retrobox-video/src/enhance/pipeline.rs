//! 通用画质增强编排管线：Stage 0 去重/场景切换 → Stage 1 超分 → Stage 2 插帧 → 热控降级。

use super::cadence::{interpolation_phases, CadenceDecision, CadenceTracker};
use super::caps::{PlatformLifecycleEvent, RefreshRange, ThermalLevel};
use super::options::{BackendPreference, EnhanceOptions, FrameGenMode, LatencyPolicy, SuperResMode};
use super::registry::BackendRegistry;
use super::resource::{
    FrameInterpInputSpec, FrameMeta, FramePayload, FrameTarget, PixelLayout, SuperResInputSpec,
};
use super::scene_cut::SceneCutDetector;
use super::thermal::{EnhanceTier, ThermalGovernor};
use super::traits::{FrameInterpPass, SuperResPass};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 管线单帧产出（按时间顺序排好：先输出中间插帧，最后输出当前关键帧）。
#[derive(Debug)]
pub struct EnhancedFrameSet {
    /// 需要依序呈现的帧集合：`(归一化相位 alpha, RGBA 像素, 宽, 高)`；
    /// `alpha == 1.0` 表示当前关键帧，`< 1.0` 表示中间插值帧。
    pub frames: Vec<ScheduledFrame>,
    pub telemetry: EnhancementTelemetry,
}

#[derive(Clone, Debug)]
pub struct ScheduledFrame {
    pub alpha: f32,
    pub rgba: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

/// 供 `GfxOverlay` / 性能 HUD 展示的轻量遥测快照。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnhancementTelemetry {
    pub active_sr_backend: &'static str,
    pub active_fg_backend: &'static str,
    pub effective_sr: SuperResMode,
    pub effective_fg: FrameGenMode,
    pub thermal_tier: EnhanceTier,
    pub thermal_level: ThermalLevel,
    pub source_fps: f32,
    pub display_max_hz: f32,
    pub interp_factor: u32,
    pub last_sr_us: u64,
    pub last_fg_us: u64,
    pub used_gpu: bool,
    pub used_zero_copy: bool,
    pub bypassed_duplicate: bool,
    pub scene_cut_reset: bool,
}

type SrCacheEntry = (
    SuperResInputSpec,
    BackendPreference,
    SuperResMode,
    u32,
    Arc<Vec<u8>>,
    &'static str,
);

pub struct EnhancementPipeline {
    registry: BackendRegistry,
    cadence: CadenceTracker,
    scene_cut: SceneCutDetector,
    thermal: ThermalGovernor,
    sr_pass: Option<Box<dyn SuperResPass>>,
    sr_spec: Option<(SuperResInputSpec, BackendPreference, SuperResMode, u32)>,
    fi_pass: Option<Box<dyn FrameInterpPass>>,
    fi_spec: Option<(FrameInterpInputSpec, BackendPreference)>,
    fi_keyframes_pushed: u64,
    last_sr_cache: Option<SrCacheEntry>,
    started_at: Instant,
    last_budget_ratio: f32,
    last_preferred_hz: f32,
}

impl EnhancementPipeline {
    pub fn new(registry: BackendRegistry) -> Self {
        Self {
            registry,
            cadence: CadenceTracker::new(),
            scene_cut: SceneCutDetector::new(),
            thermal: ThermalGovernor::default(),
            sr_pass: None,
            sr_spec: None,
            fi_pass: None,
            fi_spec: None,
            fi_keyframes_pushed: 0,
            last_sr_cache: None,
            started_at: Instant::now(),
            last_budget_ratio: 0.0,
            last_preferred_hz: 60.0,
        }
    }

    pub fn registry(&self) -> &BackendRegistry {
        &self.registry
    }

    pub fn reset_all_history(&mut self) {
        self.cadence.reset();
        self.scene_cut.reset();
        self.fi_keyframes_pushed = 0;
        self.last_sr_cache = None;
        if let Some(sr) = self.sr_pass.as_mut() {
            sr.reset_history();
        }
        if let Some(fi) = self.fi_pass.as_mut() {
            fi.reset_history();
        }
    }

    fn handle_lifecycle_events(&mut self) {
        for ev in self.registry.host().drain_lifecycle_events() {
            match ev {
                PlatformLifecycleEvent::Background
                | PlatformLifecycleEvent::SurfaceLost
                | PlatformLifecycleEvent::MemoryWarning => {
                    self.reset_all_history();
                }
                PlatformLifecycleEvent::DeviceLost => {
                    self.reset_all_history();
                    self.sr_pass = None;
                    self.sr_spec = None;
                    self.fi_pass = None;
                    self.fi_spec = None;
                }
                PlatformLifecycleEvent::Foreground
                | PlatformLifecycleEvent::SurfaceResized { .. } => {}
            }
        }
    }

    fn resolve_modes(
        &self,
        options: EnhanceOptions,
        meta: &FrameMeta,
        tier: EnhanceTier,
        bypass_all: bool,
    ) -> (SuperResMode, FrameGenMode) {
        if bypass_all || tier == EnhanceTier::SafeBaseline {
            return (SuperResMode::Off, FrameGenMode::Off);
        }

        let mut sr = match options.super_res {
            SuperResMode::Auto => match meta.content_class {
                super::options::ContentClass::Pixel2D => SuperResMode::PixelArt,
                super::options::ContentClass::Render3D
                | super::options::ContentClass::DualScreen { .. }
                | super::options::ContentClass::VectorOrMixed => SuperResMode::Spatial,
            },
            explicit => explicit,
        };

        let mut fg = options.frame_gen;
        if meta.speed_multiplier > 1 || options.latency_policy == LatencyPolicy::LowLatencyBypass {
            fg = FrameGenMode::Off;
        }
        match tier {
            EnhanceTier::Full => {}
            EnhanceTier::SrOnly => {
                fg = FrameGenMode::Off;
            }
            EnhanceTier::Lightweight => {
                fg = FrameGenMode::Off;
                if sr == SuperResMode::Quality {
                    sr = SuperResMode::Spatial;
                }
            }
            EnhanceTier::SafeBaseline => {
                sr = SuperResMode::Off;
                fg = FrameGenMode::Off;
            }
        }
        (sr, fg)
    }

    fn ensure_sr_pass(
        &mut self,
        spec: SuperResInputSpec,
        options: &EnhanceOptions,
        resolved_mode: SuperResMode,
    ) {
        let key = (spec, options.backend, resolved_mode, options.sharpness);
        if self.sr_spec.as_ref() == Some(&key) && self.sr_pass.is_some() {
            return;
        }
        let mut effective_opts = *options;
        effective_opts.super_res = resolved_mode;

        if let Some(pass) = self.sr_pass.as_mut() {
            if let Some((prev_spec, prev_pref, _, _)) = &self.sr_spec {
                if *prev_pref == options.backend
                    && prev_spec.content_class == spec.content_class
                    && pass.reconfigure(&spec, &effective_opts).is_ok()
                {
                    self.sr_spec = Some(key);
                    return;
                }
            }
        }

        self.sr_pass = None;
        for backend in self.registry.ordered_candidates(options.backend, false) {
            if let Ok(pass) = backend.create_super_res(&spec, &effective_opts) {
                self.sr_pass = Some(pass);
                self.sr_spec = Some(key);
                return;
            }
        }
    }

    fn ensure_fi_pass(&mut self, spec: FrameInterpInputSpec, options: &EnhanceOptions) {
        let key = (spec, options.backend);
        if self.fi_spec.as_ref() == Some(&key) && self.fi_pass.is_some() {
            return;
        }
        if let Some(pass) = self.fi_pass.as_mut() {
            if let Some((prev_spec, prev_pref)) = &self.fi_spec {
                if *prev_pref == options.backend
                    && prev_spec.content_class == spec.content_class
                    && pass.reconfigure(&spec, options).is_ok()
                {
                    self.fi_spec = Some(key);
                    self.fi_keyframes_pushed = 0;
                    return;
                }
            }
        }

        self.fi_pass = None;
        self.fi_keyframes_pushed = 0;
        for backend in self.registry.ordered_candidates(options.backend, true) {
            if let Ok(pass) = backend.create_frame_interp(&spec, options) {
                self.fi_pass = Some(pass);
                self.fi_spec = Some(key);
                return;
            }
        }
    }

    fn run_sr_stage(
        &mut self,
        sr_spec: SuperResInputSpec,
        options: &EnhanceOptions,
        eff_sr: SuperResMode,
        input: &FramePayload,
        meta: &FrameMeta,
        telemetry: &mut EnhancementTelemetry,
    ) -> (Arc<Vec<u8>>, u32, u32) {
        self.ensure_sr_pass(sr_spec, options, eff_sr);
        let mut target = FrameTarget::new_rgba(sr_spec.output_width, sr_spec.output_height);
        if let Some(pass) = self.sr_pass.as_mut() {
            if let Ok(metrics) = pass.upscale(input, meta, &mut target) {
                if !target.rgba_out.is_empty() {
                    let backend_id = pass.backend_id();
                    telemetry.active_sr_backend = backend_id;
                    telemetry.last_sr_us = metrics.pass_us;
                    telemetry.used_gpu |= metrics.used_gpu;
                    telemetry.used_zero_copy |= metrics.used_zero_copy;
                    let arc = Arc::new(target.rgba_out);
                    self.last_sr_cache = Some((
                        sr_spec,
                        options.backend,
                        eff_sr,
                        options.sharpness,
                        Arc::clone(&arc),
                        backend_id,
                    ));
                    return (arc, target.width, target.height);
                }
            } else {
                self.sr_pass = None;
                self.sr_spec = None;
            }
        }
        self.last_sr_cache = None;
        if let Some((rgba, w, h)) = input.as_cpu_rgba() {
            (Arc::new(rgba.to_vec()), w, h)
        } else {
            (Arc::new(Vec::new()), 0, 0)
        }
    }

    /// 执行完整增强管线（Stage 0 → Stage 1 → Stage 2），供增强工作线程调用。
    pub fn process_frame(
        &mut self,
        input: &FramePayload,
        meta: &FrameMeta,
        target_dims: [u32; 2],
        options: EnhanceOptions,
        bypass_all: bool,
    ) -> EnhancedFrameSet {
        self.handle_lifecycle_events();

        let now_ms = self.started_at.elapsed().as_millis() as u64;
        let thermal_level = self.registry.host().thermal_status();
        let power_mode = self.registry.host().power_mode();
        let tier = self.thermal.evaluate(
            thermal_level,
            power_mode,
            options.thermal_policy,
            self.last_budget_ratio,
            now_ms,
        );

        let refresh = self.registry.host().display_refresh_range();
        let [in_w, in_h] = input.dimensions();
        let out_w = target_dims[0].max(1);
        let out_h = target_dims[1].max(1);
        let (eff_sr, eff_fg) = self.resolve_modes(options, meta, tier, bypass_all);

        let mut telemetry = EnhancementTelemetry {
            active_sr_backend: "none",
            active_fg_backend: "none",
            effective_sr: eff_sr,
            effective_fg: eff_fg,
            thermal_tier: tier,
            thermal_level,
            source_fps: meta.nominal_fps,
            display_max_hz: refresh.max_hz,
            interp_factor: 1,
            ..Default::default()
        };

        // Stage 0: 节律去重与场景切换检测（仅对有效 CPU RGBA 缓冲分析；GPU 句柄默认视作唯一关键帧）
        let (is_duplicate, scene_cut) = if let Some((rgba, w, h)) = input.as_cpu_rgba() {
            let cadence_res = self.cadence.observe(
                rgba,
                w,
                h,
                meta.pts_ns,
                meta.reset_epoch,
                meta.nominal_fps,
            );
            match cadence_res {
                CadenceDecision::DuplicateFrame { effective_fps, .. } => {
                    telemetry.source_fps = effective_fps;
                    telemetry.bypassed_duplicate = true;
                    (true, false)
                }
                CadenceDecision::UniqueKeyframe {
                    effective_fps,
                    epoch_reset,
                    ..
                } => {
                    telemetry.source_fps = effective_fps;
                    let cut = self.scene_cut.check(rgba, w, h, meta.reset_epoch);
                    (false, epoch_reset || cut.is_cut)
                }
            }
        } else {
            (false, false)
        };

        if scene_cut {
            telemetry.scene_cut_reset = true;
            self.fi_keyframes_pushed = 0;
            self.last_sr_cache = None;
            if let Some(sr) = self.sr_pass.as_mut() {
                sr.reset_history();
            }
            if let Some(fi) = self.fi_pass.as_mut() {
                fi.reset_history();
            }
        }

        // Stage 1: 超分辨率（重复帧且配置未变时直接复用上一帧超分缓存）
        let total_start = Instant::now();
        let (sr_rgba, sr_w, sr_h) = if eff_sr != SuperResMode::Off && in_w > 0 && in_h > 0 {
            let sr_spec = SuperResInputSpec {
                input_width: in_w,
                input_height: in_h,
                output_width: out_w,
                output_height: out_h,
                quality: options.quality,
                content_class: meta.content_class,
            };
            if is_duplicate {
                if let Some((c_spec, c_pref, c_mode, c_sharp, cached, c_backend)) =
                    &self.last_sr_cache
                {
                    if *c_spec == sr_spec
                        && *c_pref == options.backend
                        && *c_mode == eff_sr
                        && *c_sharp == options.sharpness
                    {
                        telemetry.active_sr_backend = c_backend;
                        (Arc::clone(cached), out_w, out_h)
                    } else {
                        self.run_sr_stage(sr_spec, &options, eff_sr, input, meta, &mut telemetry)
                    }
                } else {
                    self.run_sr_stage(sr_spec, &options, eff_sr, input, meta, &mut telemetry)
                }
            } else {
                self.run_sr_stage(sr_spec, &options, eff_sr, input, meta, &mut telemetry)
            }
        } else if let Some((rgba, w, h)) = input.as_cpu_rgba() {
            self.last_sr_cache = None;
            (Arc::new(rgba.to_vec()), w, h)
        } else {
            self.last_sr_cache = None;
            (Arc::new(Vec::new()), 0, 0)
        };

        if sr_w == 0 || sr_h == 0 || sr_rgba.is_empty() {
            return EnhancedFrameSet {
                frames: Vec::new(),
                telemetry,
            };
        }

        // Stage 2: 帧生成 / 插帧
        let mut scheduled = Vec::new();
        let phases = interpolation_phases(telemetry.source_fps, refresh.max_hz, eff_fg);
        let desired_hz = if phases.is_empty() {
            telemetry.source_fps.clamp(30.0, refresh.max_hz)
        } else {
            (telemetry.source_fps * (phases.len() + 1) as f32).min(refresh.max_hz)
        };
        if (desired_hz - self.last_preferred_hz).abs() >= 2.0 {
            self.last_preferred_hz = desired_hz;
            self.registry.host().set_preferred_frame_rate(RefreshRange {
                min_hz: refresh.min_hz,
                max_hz: refresh.max_hz,
                preferred_hz: desired_hz,
            });
        }

        if !phases.is_empty() && eff_fg != FrameGenMode::Off {
            let fi_spec = FrameInterpInputSpec {
                width: sr_w,
                height: sr_h,
                content_class: meta.content_class,
            };
            self.ensure_fi_pass(fi_spec, &options);
            let sr_payload = FramePayload::CpuBuffer {
                data: Arc::clone(&sr_rgba),
                width: sr_w,
                height: sr_h,
                stride_bytes: sr_w * 4,
                layout: PixelLayout::Rgba8Unorm,
            };

            if let Some(fi) = self.fi_pass.as_mut() {
                if !is_duplicate {
                    if fi.push_keyframe(&sr_payload, meta).is_ok() {
                        self.fi_keyframes_pushed += 1;
                    } else {
                        self.fi_pass = None;
                        self.fi_spec = None;
                        self.fi_keyframes_pushed = 0;
                    }
                }
                if !is_duplicate && self.fi_keyframes_pushed >= 2 {
                    if let Some(fi) = self.fi_pass.as_mut() {
                        telemetry.active_fg_backend = fi.backend_id();
                        telemetry.interp_factor = (phases.len() + 1) as u32;
                        let mut fg_us_sum = 0u64;
                        for &alpha in &phases {
                            let mut interp_target = FrameTarget::new_rgba(sr_w, sr_h);
                            if let Ok(metrics) = fi.generate_intermediate(alpha, &mut interp_target)
                            {
                                if !interp_target.rgba_out.is_empty() {
                                    fg_us_sum += metrics.pass_us;
                                    telemetry.used_gpu |= metrics.used_gpu;
                                    telemetry.used_zero_copy |= metrics.used_zero_copy;
                                    scheduled.push(ScheduledFrame {
                                        alpha,
                                        rgba: Arc::new(interp_target.rgba_out),
                                        width: sr_w,
                                        height: sr_h,
                                    });
                                }
                            }
                        }
                        telemetry.last_fg_us = fg_us_sum;
                    }
                }
            }
        } else {
            self.fi_keyframes_pushed = 0;
        }

        // 末尾附加当前关键帧 (alpha = 1.0)
        if !is_duplicate || scheduled.is_empty() {
            scheduled.push(ScheduledFrame {
                alpha: 1.0,
                rgba: sr_rgba,
                width: sr_w,
                height: sr_h,
            });
        }

        let elapsed_us = total_start.elapsed().as_micros() as f32;
        let budget_us = Duration::from_secs_f32(1.0 / telemetry.source_fps.max(15.0)).as_micros()
            as f32;
        self.last_budget_ratio = (elapsed_us / budget_us.max(1000.0)).clamp(0.0, 2.0);

        EnhancedFrameSet {
            frames: scheduled,
            telemetry,
        }
    }
}
