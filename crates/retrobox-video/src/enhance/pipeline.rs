//! 通用画质增强编排管线：Stage 0 去重/场景切换 → Stage 1 超分 → Stage 2 插帧 → Stage 3 复古掩膜与热控。

use super::cadence::{interpolation_phases, CadenceDecision, CadenceTracker};
use super::caps::{PlatformLifecycleEvent, RefreshRange, ThermalLevel};
use super::options::{
    BackendPreference, ContentClass, EnhanceOptions, FrameGenMode, LatencyPolicy, SuperResMode,
};
use super::registry::BackendRegistry;
use super::resource::{
    FrameInterpInputSpec, FrameMeta, FramePayload, FrameTarget, NativeSurfaceLease,
    NativeTextureHandle, PixelLayout, RetroFilterSpec, SuperResInputSpec, SyncContract,
};
use super::scene_cut::SceneCutDetector;
use super::thermal::{EnhanceTier, ThermalGovernor};
use super::traits::{FrameInterpPass, SuperResPass};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 管线单帧产出（按时间顺序排好：先输出中间插帧，最后输出当前关键帧）。
#[derive(Debug)]
pub struct EnhancedFrameSet {
    /// 需要依序呈现的帧集合：`(归一化相位 alpha, RGBA 像素, 宽, 高, 原生纹理句柄)`；
    /// `alpha == 1.0` 表示当前关键帧，`< 1.0` 表示中间插值帧。
    pub frames: Vec<ScheduledFrame>,
    pub telemetry: EnhancementTelemetry,
}

#[derive(Clone, Debug)]
pub struct ScheduledFrame {
    /// Per-output flag: interpolation and the final keyframe can use different backends.
    pub retro_applied_on_gpu: bool,
    pub alpha: f32,
    pub rgba: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub native_handle: Option<NativeTextureHandle>,
    pub native_lease: Option<Arc<NativeSurfaceLease>>,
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
    pub keep_pacing: bool,
    pub fg_throttled: bool,
    pub retro_applied_on_gpu: bool,
}

type SrCacheEntry = (
    SuperResInputSpec,
    BackendPreference,
    SuperResMode,
    u32,
    RetroFilterSpec,
    Arc<Vec<u8>>,
    &'static str,
    bool, // 缓存像素是否已由 GPU 应用复古掩膜
);

fn scale_content_class(cls: ContentClass, in_h: u32, out_h: u32) -> ContentClass {
    match cls {
        ContentClass::DualScreen { split_y_px, gap_px } if in_h > 0 && out_h > 0 => {
            let num = u64::from(out_h);
            let den = u64::from(in_h);
            let scaled_split = (((u64::from(split_y_px) * num) + den / 2) / den)
                .min(u64::from(out_h.saturating_sub(1))) as u32;
            let scaled_gap = ((u64::from(gap_px) * num) / den) as u32;
            ContentClass::DualScreen {
                split_y_px: scaled_split,
                gap_px: scaled_gap,
            }
        }
        other => other,
    }
}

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
    last_display: Option<(RetroFilterSpec, [u32; 2])>,
    last_reset_epoch: Option<u64>,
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
            last_display: None,
            last_reset_epoch: None,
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
        self.last_display = None;
        self.last_reset_epoch = None;
        self.last_sr_cache = None;
        if let Some(sr) = self.sr_pass.as_mut() {
            sr.reset_history();
        }
        if let Some(fi) = self.fi_pass.as_mut() {
            fi.reset_history();
        }
    }

    /// 退出游戏进入空闲态时释放所有后端 pass 与中间渲染缓冲，收回 VRAM/RSS。
    pub fn release_resources(&mut self) {
        self.reset_all_history();
        self.sr_pass = None;
        self.sr_spec = None;
        self.fi_pass = None;
        self.fi_spec = None;
        self.registry.release_all_resources();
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
                ContentClass::Pixel2D => SuperResMode::PixelArt,
                ContentClass::Render3D
                | ContentClass::DualScreen { .. }
                | ContentClass::VectorOrMixed => SuperResMode::Spatial,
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

    #[allow(clippy::too_many_arguments)]
    fn run_sr_stage(
        &mut self,
        sr_spec: SuperResInputSpec,
        options: &EnhanceOptions,
        eff_sr: SuperResMode,
        input: &FramePayload,
        meta: &FrameMeta,
        retro: RetroFilterSpec,
        prefer_native: bool,
        allow_cache: bool,
        telemetry: &mut EnhancementTelemetry,
    ) -> (
        Arc<Vec<u8>>,
        u32,
        u32,
        Option<NativeTextureHandle>,
        Option<Arc<NativeSurfaceLease>>,
        bool,
    ) {
        self.ensure_sr_pass(sr_spec, options, eff_sr);
        let mut target = if prefer_native {
            FrameTarget::new_native(sr_spec.output_width, sr_spec.output_height, retro)
        } else {
            let mut t = FrameTarget::new_rgba(sr_spec.output_width, sr_spec.output_height);
            t.retro = retro;
            t
        };
        if let Some(pass) = self.sr_pass.as_mut() {
            if let Ok(metrics) = pass.upscale(input, meta, &mut target) {
                if target.native_handle.is_some() || !target.rgba_out.is_empty() {
                    let backend_id = pass.backend_id();
                    if eff_sr != SuperResMode::Off {
                        telemetry.active_sr_backend = backend_id;
                    }
                    telemetry.last_sr_us += metrics.pass_us;
                    telemetry.used_gpu |= metrics.used_gpu;
                    telemetry.used_zero_copy |= metrics.used_zero_copy;
                    telemetry.retro_applied_on_gpu |= target.retro_applied_on_gpu;
                    let native = target.native_handle;
                    let lease = target.native_lease;
                    let arc = Arc::new(target.rgba_out);
                    if allow_cache && native.is_none() && !arc.is_empty() {
                        self.last_sr_cache = Some((
                            sr_spec,
                            options.backend,
                            eff_sr,
                            options.sharpness,
                            retro,
                            Arc::clone(&arc),
                            backend_id,
                            target.retro_applied_on_gpu,
                        ));
                    } else if native.is_some() {
                        self.last_sr_cache = None;
                    }
                    return (arc, target.width, target.height, native, lease, target.retro_applied_on_gpu);
                }
            } else {
                self.sr_pass = None;
                self.sr_spec = None;
            }
        }
        self.last_sr_cache = None;
        if let Some((rgba, w, h)) = input.as_cpu_rgba() {
            (Arc::new(rgba.to_vec()), w, h, None, None, false)
        } else {
            (Arc::new(Vec::new()), 0, 0, None, None, false)
        }
    }

    /// 执行完整增强管线（Stage 0 → Stage 1 → Stage 2），供测试与标准路径调用。
    pub fn process_frame(
        &mut self,
        input: &FramePayload,
        meta: &FrameMeta,
        target_dims: [u32; 2],
        options: EnhanceOptions,
        bypass_all: bool,
    ) -> EnhancedFrameSet {
        self.process_frame_with_options(
            input,
            meta,
            target_dims,
            options,
            bypass_all,
            RetroFilterSpec::default(),
            false,
        )
    }

    /// 完整增强管线（支持 GPU 端内嵌 Stage 3 复古显示掩膜与原生纹理零拷贝直出）。
    fn evaluate_cadence_and_cut(
        &mut self,
        fp: u64,
        w: u32,
        h: u32,
        meta: &FrameMeta,
        telemetry: &mut EnhancementTelemetry,
        grid_fn: impl FnOnce() -> [u8; 256],
    ) -> (bool, bool) {
        self.last_reset_epoch = Some(meta.reset_epoch);
        match self.cadence.observe_fingerprint_with_seq_dups(
            fp,
            w,
            h,
            meta.pts_ns,
            meta.reset_epoch,
            meta.nominal_fps,
            meta.frame_seq,
            meta.host_dup_frames,
        ) {
            CadenceDecision::DuplicateFrame { effective_fps, .. } => {
                telemetry.source_fps = effective_fps;
                telemetry.bypassed_duplicate = true;
                (true, false)
            }
            CadenceDecision::UniqueKeyframe {
                effective_fps,
                epoch_reset,
                stale_history,
                ..
            } => {
                telemetry.source_fps = effective_fps;
                let cut = self.scene_cut.check_luma_grid(grid_fn(), w, h, meta.reset_epoch);
                (false, epoch_reset || stale_history || cut.is_cut)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn process_frame_with_options(
        &mut self,
        input: &FramePayload,
        meta: &FrameMeta,
        target_dims: [u32; 2],
        options: EnhanceOptions,
        bypass_all: bool,
        retro: RetroFilterSpec,
        prefer_native: bool,
    ) -> EnhancedFrameSet {
        self.handle_lifecycle_events();

        let temporal = crate::graphics::effects::temporal(retro.effect);
        // Same-size layout changes must not interpolate two different screen arrangements.
        if self.last_display.is_some_and(|(prev, _)| prev.time.regions != retro.time.regions) {
            self.reset_all_history();
        }
        let display = (retro, target_dims);
        let display_changed = self.last_display.replace(display) != Some(display);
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
        let (mut eff_sr, eff_fg) = self.resolve_modes(options, meta, tier, bypass_all);
        if eff_sr != SuperResMode::Off && in_w > 0 && in_h > 0 {
            let [sr_w, sr_h] = options
                .quality
                .resolve_output_dims(in_w, in_h, out_w, out_h);
            // 源/目标分辨率差值不足 5%（如 2560×1440 → 2560×1441 的 1px 舍入误差）时自动跳过超分，
            // 避免所有 3D 核心在原生高分下为几像素白跑一整遍 MetalFX / 超分 Pass。
            if sr_w.saturating_mul(20) <= in_w.saturating_mul(21)
                && sr_h.saturating_mul(20) <= in_h.saturating_mul(21)
            {
                eff_sr = SuperResMode::Off;
            }
        }

        let fg_throttled = options.frame_gen != FrameGenMode::Off
            && !bypass_all
            && meta.speed_multiplier <= 1
            && options.latency_policy != LatencyPolicy::LowLatencyBypass
            && eff_fg == FrameGenMode::Off
            && tier != EnhanceTier::Full;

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
            fg_throttled,
            ..Default::default()
        };

        // Stage 0: 节律去重与场景切换检测（CPU 帧直接采样；Metal IOSurface 零拷贝走 64×64 GPU 探针）。
        // 当插帧关闭且走原生零拷贝直出（stage1_native）时，Stage 1 不会命中 CPU SR 缓存也无光流状态，
        // 跳过同步 64×64 GPU 探针可消除每帧一次完整的 Metal commandBuffer + waitUntilCompleted 空泡。
        let need_cadence = !bypass_all
            && (eff_fg != FrameGenMode::Off || (eff_sr != SuperResMode::Off && !prefer_native));
        let (is_duplicate, scene_cut) = if !need_cadence {
            let prev_epoch = self.last_reset_epoch.replace(meta.reset_epoch);
            let epoch_changed = prev_epoch.is_some_and(|prev| prev != meta.reset_epoch);
            (false, epoch_changed)
        } else if let Some((rgba, w, h)) = input.as_cpu_rgba() {
            let fp = super::cadence::fingerprint_rgba(rgba, w, h);
            self.evaluate_cadence_and_cut(fp, w, h, meta, &mut telemetry, || {
                super::scene_cut::sample_luma_grid_16x16(rgba, w, h)
            })
        } else if let FramePayload::GpuTexture { width, height, .. } = input {
            let probe = self
                .registry
                .ordered_candidates(options.backend, false)
                .into_iter()
                .find_map(|b| b.probe_frame_summary(input));
            if let Some((fp, grid)) = probe {
                self.evaluate_cadence_and_cut(
                    fp,
                    *width,
                    *height,
                    meta,
                    &mut telemetry,
                    || grid,
                )
            } else {
                let prev_epoch = self.last_reset_epoch.replace(meta.reset_epoch);
                let epoch_changed = prev_epoch.is_some_and(|prev| prev != meta.reset_epoch);
                (false, epoch_changed)
            }
        } else {
            let prev_epoch = self.last_reset_epoch.replace(meta.reset_epoch);
            let epoch_changed = prev_epoch.is_some_and(|prev| prev != meta.reset_epoch);
            (false, epoch_changed)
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

        let phases = interpolation_phases(telemetry.source_fps, refresh.max_hz, eff_fg);
        let fg_active = !phases.is_empty() && eff_fg != FrameGenMode::Off;

        // Stage 1: 超分辨率
        // - 当插帧关闭时：直接输出最终目标尺寸并内联 RetroMask / 原生零拷贝；
        // - 当插帧开启且 SR != Off 时：Stage 1 输出干净无掩膜超分域，交由 Stage 2 统一输出（避免扫描线干扰光流）；
        // - 当插帧开启且 SR == Off 时：在原生输入域执行插帧，随后在 Stage 3 统一缩放到目标尺寸与 RetroMask。
        let total_start = Instant::now();
        let [sr_target_w, sr_target_h] = if eff_sr != SuperResMode::Off {
            options
                .quality
                .resolve_output_dims(in_w, in_h, out_w, out_h)
        } else {
            [out_w, out_h]
        };

        let (sr_rgba, sr_w, sr_h, sr_native, sr_lease, sr_masked) =
            if eff_sr != SuperResMode::Off && in_w > 0 && in_h > 0 {
                let sr_spec = SuperResInputSpec {
                    input_width: in_w,
                    input_height: in_h,
                    output_width: sr_target_w,
                    output_height: sr_target_h,
                    quality: options.quality,
                    content_class: meta.content_class,
                };
                let stage1_retro = if fg_active {
                    RetroFilterSpec::default()
                } else {
                    retro
                };
                let stage1_native = prefer_native && !fg_active;
                if is_duplicate && !stage1_native && !temporal {
                    if let Some((c_spec, c_pref, c_mode, c_sharp, c_retro, cached, c_backend, masked)) =
                        &self.last_sr_cache
                    {
                        if *c_spec == sr_spec
                            && *c_pref == options.backend
                            && *c_mode == eff_sr
                            && *c_sharp == options.sharpness
                            && *c_retro == stage1_retro
                        {
                            telemetry.active_sr_backend = c_backend;
                            telemetry.retro_applied_on_gpu = *masked;
                            (Arc::clone(cached), sr_target_w, sr_target_h, None, None, *masked)
                        } else {
                            self.run_sr_stage(
                                sr_spec,
                                &options,
                                eff_sr,
                                input,
                                meta,
                                stage1_retro,
                                stage1_native,
                                true,
                                &mut telemetry,
                            )
                        }
                    } else {
                        self.run_sr_stage(
                            sr_spec,
                            &options,
                            eff_sr,
                            input,
                            meta,
                            stage1_retro,
                            stage1_native,
                            true,
                            &mut telemetry,
                        )
                    }
                } else {
                    self.run_sr_stage(
                        sr_spec,
                        &options,
                        eff_sr,
                        input,
                        meta,
                        stage1_retro,
                        stage1_native,
                        !stage1_native,
                        &mut telemetry,
                    )
                }
            } else if !fg_active
                && in_w > 0
                && in_h > 0
                && (retro.effect > 0
                    || out_w != in_w
                    || out_h != in_h
                    || prefer_native
                    || matches!(input, FramePayload::GpuTexture { .. }))
            {
                let sr_spec = SuperResInputSpec {
                    input_width: in_w,
                    input_height: in_h,
                    output_width: out_w,
                    output_height: out_h,
                    quality: options.quality,
                    content_class: meta.content_class,
                };
                self.run_sr_stage(
                    sr_spec,
                    &options,
                    SuperResMode::Off,
                    input,
                    meta,
                    retro,
                    prefer_native,
                    !prefer_native,
                    &mut telemetry,
                )
            } else if let FramePayload::CpuBuffer {
                data,
                width,
                height,
                layout: PixelLayout::Rgba8Unorm,
                ..
            } = input
            {
                self.last_sr_cache = None;
                (Arc::clone(data), *width, *height, None, None, false)
            } else if let FramePayload::GpuTexture {
                handle,
                width,
                height,
                lease,
                ..
            } = input
            {
                self.last_sr_cache = None;
                (Arc::new(Vec::new()), *width, *height, Some(*handle), lease.clone(), false)
            } else {
                self.last_sr_cache = None;
                (Arc::new(Vec::new()), 0, 0, None, None, false)
            };

        if sr_w == 0 || sr_h == 0 || (sr_rgba.is_empty() && sr_native.is_none()) {
            return EnhancedFrameSet {
                frames: Vec::new(),
                telemetry,
            };
        }

        // Stage 2: 帧生成 / 插帧
        let mut scheduled = Vec::new();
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

        if fg_active {
            let fi_content_class = scale_content_class(meta.content_class, in_h, sr_h);
            let fi_spec = FrameInterpInputSpec {
                width: sr_w,
                height: sr_h,
                content_class: fi_content_class,
            };
            self.ensure_fi_pass(fi_spec, &options);
            let sr_payload = build_stage_payload(&sr_rgba, sr_w, sr_h, sr_native, &sr_lease);
            let needs_post_scale =
                eff_sr == SuperResMode::Off && (out_w != sr_w || out_h != sr_h);
            let stage2_retro = if needs_post_scale {
                RetroFilterSpec::default()
            } else {
                retro
            };
            let stage2_native = prefer_native && !needs_post_scale;

            if let Some(fg_backend) = self.fi_pass.as_ref().map(|p| p.backend_id()) {
                if !is_duplicate || self.fi_keyframes_pushed == 0 {
                    let pushed_ok = self
                        .fi_pass
                        .as_mut()
                        .is_some_and(|fi| fi.push_keyframe(&sr_payload, meta).is_ok());
                    if pushed_ok {
                        self.fi_keyframes_pushed += 1;
                    } else {
                        self.fi_pass = None;
                        self.fi_spec = None;
                        self.fi_keyframes_pushed = 0;
                    }
                }
                if is_duplicate && self.fi_keyframes_pushed >= 2 && self.fi_pass.is_some() {
                    telemetry.active_fg_backend = fg_backend;
                    telemetry.interp_factor = (phases.len() + 1) as u32;
                    // A paused preview needs a fresh keyframe even if its source is unchanged.
                    telemetry.keep_pacing = !display_changed && !temporal;
                } else if !is_duplicate && self.fi_keyframes_pushed >= 2 && self.fi_pass.is_some() {
                    telemetry.active_fg_backend = fg_backend;
                    telemetry.interp_factor = (phases.len() + 1) as u32;
                    let mut fg_us_sum = 0u64;
                    let mut key_pushed_via_gpu = false;
                    let mut start = 0.;
                    let mut batch_alphas = Vec::with_capacity(phases.len() + 1);
                    let mut batch_targets = Vec::with_capacity(phases.len() + 1);
                    for &alpha in &phases {
                        let mut seg_stage2 = stage2_retro;
                        let mut seg_retro = retro;
                        seg_retro.time = seg_retro.time.segment(start, alpha);
                        seg_stage2.time = seg_retro.time;
                        start = alpha;
                        let target = if stage2_native {
                            FrameTarget::new_native(sr_w, sr_h, seg_stage2)
                        } else {
                            let mut t = FrameTarget::new_rgba(sr_w, sr_h);
                            t.retro = seg_stage2;
                            t
                        };
                        batch_alphas.push(alpha);
                        batch_targets.push(target);
                    }
                    let key_needs_fi_pass = stage2_retro.effect > 0
                        || (stage2_native
                            && (eff_sr == SuperResMode::Off || sr_native.is_none()));
                    let include_key_in_batch = !needs_post_scale
                        && key_needs_fi_pass
                        && fg_backend != "portable.cpu";
                    if include_key_in_batch {
                        let mut seg_stage2 = stage2_retro;
                        let mut seg_retro = retro;
                        seg_retro.time = seg_retro.time.segment(start, 1.);
                        seg_stage2.time = seg_retro.time;
                        let key_target = if stage2_native {
                            FrameTarget::new_native(sr_w, sr_h, seg_stage2)
                        } else {
                            let mut t = FrameTarget::new_rgba(sr_w, sr_h);
                            t.retro = seg_stage2;
                            t
                        };
                        batch_alphas.push(1.0);
                        batch_targets.push(key_target);
                    }

                    let batch_metrics = self
                        .fi_pass
                        .as_mut()
                        .unwrap()
                        .generate_intermediates(&batch_alphas, &mut batch_targets);
                    let phases_len = phases.len();
                    for (idx, ((&alpha, target), res)) in batch_alphas
                        .iter()
                        .zip(batch_targets.into_iter())
                        .zip(batch_metrics.into_iter())
                        .enumerate()
                    {
                        if let Ok(metrics) = res {
                            if target.native_handle.is_some() || !target.rgba_out.is_empty() {
                                fg_us_sum += metrics.pass_us;
                                telemetry.used_gpu |= metrics.used_gpu;
                                telemetry.used_zero_copy |= metrics.used_zero_copy;
                                telemetry.retro_applied_on_gpu |= target.retro_applied_on_gpu;
                                if idx == phases_len && include_key_in_batch {
                                    scheduled.push(ScheduledFrame {
                                        alpha: 1.0,
                                        rgba: Arc::new(target.rgba_out),
                                        width: sr_w,
                                        height: sr_h,
                                        native_handle: target.native_handle,
                                        retro_applied_on_gpu: target.retro_applied_on_gpu,
                                        native_lease: target.native_lease,
                                    });
                                    key_pushed_via_gpu = true;
                                } else if needs_post_scale {
                                    let inter_payload = FramePayload::from_rgba(
                                        Arc::new(target.rgba_out),
                                        sr_w,
                                        sr_h,
                                    );
                                    let post_spec = SuperResInputSpec {
                                        input_width: sr_w,
                                        input_height: sr_h,
                                        output_width: out_w,
                                        output_height: out_h,
                                        quality: options.quality,
                                        content_class: meta.content_class,
                                    };
                                    let (s_rgba, sw, sh, s_nat, s_lease, s_masked) = self.run_sr_stage(
                                        post_spec,
                                        &options,
                                        SuperResMode::Off,
                                        &inter_payload,
                                        meta,
                                        retro,
                                        prefer_native,
                                        false,
                                        &mut telemetry,
                                    );
                                    scheduled.push(ScheduledFrame {
                                        alpha,
                                        rgba: s_rgba,
                                        width: sw,
                                        height: sh,
                                        native_handle: s_nat,
                                        retro_applied_on_gpu: s_masked,
                                        native_lease: s_lease,
                                    });
                                } else {
                                    scheduled.push(ScheduledFrame {
                                        alpha,
                                        rgba: Arc::new(target.rgba_out),
                                        width: sr_w,
                                        height: sr_h,
                                        native_handle: target.native_handle,
                                        retro_applied_on_gpu: target.retro_applied_on_gpu,
                                        native_lease: target.native_lease,
                                    });
                                }
                            }
                        }
                    }

                    if needs_post_scale {
                        let key_payload =
                            build_stage_payload(&sr_rgba, sr_w, sr_h, sr_native, &sr_lease);
                        let post_spec = SuperResInputSpec {
                            input_width: sr_w,
                            input_height: sr_h,
                            output_width: out_w,
                            output_height: out_h,
                            quality: options.quality,
                            content_class: meta.content_class,
                        };
                        let (k_rgba, kw, kh, k_nat, k_lease, k_masked) = self.run_sr_stage(
                            post_spec,
                            &options,
                            SuperResMode::Off,
                            &key_payload,
                            meta,
                            retro,
                            prefer_native,
                            false,
                            &mut telemetry,
                        );
                        if kw > 0 && kh > 0 {
                            scheduled.push(ScheduledFrame {
                                alpha: 1.0,
                                rgba: k_rgba,
                                width: kw,
                                height: kh,
                                native_handle: k_nat,
                                retro_applied_on_gpu: k_masked,
                                native_lease: k_lease,
                            });
                            key_pushed_via_gpu = true;
                        }
                    }
                    telemetry.last_fg_us = fg_us_sum;
                    if key_pushed_via_gpu {
                        let elapsed_us = total_start.elapsed().as_micros() as f32;
                        let budget_us = Duration::from_secs_f32(
                            1.0 / telemetry.source_fps.clamp(15.0, 60.0),
                        )
                        .as_micros() as f32;
                        self.last_budget_ratio = (elapsed_us / budget_us.max(1000.0)).clamp(0.0, 2.0);
                        return EnhancedFrameSet {
                            frames: scheduled,
                            telemetry,
                        };
                    }
                }
            }
            if scheduled.is_empty() && (needs_post_scale || temporal || (sr_native.is_some() && retro.effect != 0)) && !telemetry.keep_pacing {
                let key_payload =
                    build_stage_payload(&sr_rgba, sr_w, sr_h, sr_native, &sr_lease);
                let post_spec = SuperResInputSpec {
                    input_width: sr_w,
                    input_height: sr_h,
                    output_width: out_w,
                    output_height: out_h,
                    quality: options.quality,
                    content_class: meta.content_class,
                };
                let (k_rgba, kw, kh, k_nat, k_lease, k_masked) = self.run_sr_stage(
                    post_spec,
                    &options,
                    SuperResMode::Off,
                    &key_payload,
                    meta,
                    retro,
                    prefer_native,
                    false,
                    &mut telemetry,
                );
                if kw > 0 && kh > 0 {
                    scheduled.push(ScheduledFrame {
                        alpha: 1.0,
                        rgba: k_rgba,
                        width: kw,
                        height: kh,
                        native_handle: k_nat,
                        retro_applied_on_gpu: k_masked,
                        native_lease: k_lease,
                    });
                }
            }
        } else {
            self.fi_keyframes_pushed = 0;
        }

        // 末尾附加当前关键帧 (alpha = 1.0)
        if (!is_duplicate && scheduled.is_empty()) || scheduled.is_empty() {
            if !telemetry.keep_pacing {
                scheduled.push(ScheduledFrame {
                    alpha: 1.0,
                    rgba: sr_rgba,
                    width: sr_w,
                    height: sr_h,
                    native_handle: sr_native,
                    retro_applied_on_gpu: sr_masked,
                    native_lease: sr_lease,
                });
            }
        } else if !scheduled.is_empty() && scheduled.last().is_some_and(|f| f.alpha < 0.999) {
            scheduled.push(ScheduledFrame {
                alpha: 1.0,
                rgba: sr_rgba,
                width: sr_w,
                height: sr_h,
                native_handle: sr_native,
                retro_applied_on_gpu: sr_masked,
                native_lease: sr_lease,
            });
        }

        let elapsed_us = total_start.elapsed().as_micros() as f32;
        let budget_us =
            Duration::from_secs_f32(1.0 / telemetry.source_fps.clamp(15.0, 60.0)).as_micros()
                as f32;
        self.last_budget_ratio = (elapsed_us / budget_us.max(1000.0)).clamp(0.0, 2.0);

        EnhancedFrameSet {
            frames: scheduled,
            telemetry,
        }
    }
}

fn build_stage_payload(
    rgba: &Arc<Vec<u8>>,
    width: u32,
    height: u32,
    native_handle: Option<NativeTextureHandle>,
    native_lease: &Option<Arc<NativeSurfaceLease>>,
) -> FramePayload {
    if let (Some(native), true) = (native_handle, rgba.is_empty()) {
        FramePayload::GpuTexture {
            handle: native,
            width,
            height,
            layout: match native {
                NativeTextureHandle::AppleMetal { .. } => PixelLayout::Bgra8Unorm,
                _ => PixelLayout::Rgba8Unorm,
            },
            sync: SyncContract::default(),
            lease: native_lease.clone(),
        }
    } else {
        FramePayload::CpuBuffer {
            data: Arc::clone(rgba),
            width,
            height,
            stride_bytes: width.saturating_mul(4),
            layout: PixelLayout::Rgba8Unorm,
        }
    }
}
