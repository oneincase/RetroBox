//! 帧同步呈现、超分/插帧异步投递、零拷贝 IOSurface 切换与截图/封面截取。

use super::*;

impl Display {
    pub(super) fn display_regions(
        &self,
        rt: &Runtime,
        size: [u32; 2],
        crop: u32,
    ) -> Option<Regions> {
        if self.showing_sample || !rt.has_game() {
            return Some(Regions::default());
        }
        let key = match rt.platform.as_str() {
            "nds" => "melonds_screen_layout",
            "3ds" => "citra_layout_option",
            "wiiu" => "cemu_screen_layout1",
            _ => return Some(Regions::default()),
        };
        let option = |key: &str| match &rt.remote {
            Some(remote) => remote.cached_core_option_value(key),
            None => retrobox_emulator::libretro::core_option_value(key),
        };
        let bottom =
            rt.platform == "3ds" && option("citra_swap_screen").as_deref() == Some("Bottom");
        Regions::resolve(&rt.platform, &option(key)?, bottom, size, crop)
    }

    #[cfg(test)]
    pub(crate) fn wants_high_refresh_tick(&self) -> bool {
        self.telemetry.as_ref().is_some_and(|t| {
            t.effective_fg != FrameGenMode::Off
                && t.display_max_hz >= 90.0
                && t.interp_factor >= 2
        })
    }

    pub(crate) fn wants_continuous_vsync(&self) -> bool {
        !self.paced_queue.is_empty()
            || self
                .telemetry
                .as_ref()
                .is_some_and(|t| t.effective_fg != FrameGenMode::Off && t.interp_factor >= 2)
    }

    #[cfg(test)]
    pub(crate) fn desired_tick_interval_ms(&self) -> u64 {
        if self.wants_high_refresh_tick() {
            6
        } else {
            8
        }
    }

    pub(crate) fn perf_info(&self, rt: &Runtime, en: bool) -> DisplayPerfInfo {
        let [pw, ph, dw, dh, _, _, _, _] = self.params;
        let [w, h] = if pw > 0 && ph > 0 {
            [pw, ph]
        } else if let Some((_, lw, lh)) = &self.last {
            [*lw, *lh]
        } else if let Some((_, sw, sh, _)) = &self.last_io_surface {
            [*sw, *sh]
        } else {
            [0, 0]
        };
        // Cemu packs can override the requested multiplier. Show the received surface.
        let scale_label = if w > 0 && rt.platform != "wiiu" {
            let key = game_key(rt);
            let opts = rt.display_profiles.effective(&key, &rt.platform);
            retrobox_emulator::libretro::internal_resolution_capability(&rt.platform).and_then(
                |cap| (opts.internal > 1).then(|| cap.label_for(opts.internal).to_owned()),
            )
        } else {
            None
        };
        let render_res = if w == 0 || h == 0 {
            "--".to_owned()
        } else if let Some(scale) = scale_label {
            format!("{w}×{h} ({scale})")
        } else {
            format!("{w}×{h}")
        };
        let [bw, bh] = self
            .processed
            .as_ref()
            .map(|f| f.dims)
            .unwrap_or([dw, dh]);
        let (
            sr_badge,
            fg_badge,
            sr_active,
            fg_active,
            fg_throttled,
            interp_factor,
            display_max_hz,
            used_gpu,
            thermal_throttled,
        ) = if let Some(t) = &self.telemetry {
            let (sr_badge, sr_active) = match t.active_sr_backend {
                "apple.metalfx" => ("MetalFX".to_owned(), true),
                "apple.metal_pixel_art" => ("Metal Pixel".to_owned(), true),
                "apple.metal_easu" => ("Metal EASU".to_owned(), true),
                "portable.wgpu" => ("wgpu SR".to_owned(), true),
                "portable.cpu" => ("CPU SR".to_owned(), true),
                _ => (if en { "Native" } else { "原生缩放" }.to_owned(), false),
            };
            let fg_badge = match t.active_fg_backend {
                "apple.mcfi" => "Metal Flow".to_owned(),
                "portable.wgpu" => "wgpu Flow".to_owned(),
                "portable.cpu" => "CPU Flow".to_owned(),
                _ => String::new(),
            };
            let fg_active = t.effective_fg != FrameGenMode::Off && t.interp_factor >= 2;
            (
                sr_badge,
                fg_badge,
                sr_active,
                fg_active,
                t.fg_throttled,
                t.interp_factor.max(1),
                t.display_max_hz.max(60.0),
                t.used_gpu,
                t.thermal_tier != EnhanceTier::Full,
            )
        } else {
            (
                if en { "Native" } else { "原生缩放" }.to_owned(),
                String::new(),
                false,
                false,
                false,
                1,
                60.0,
                false,
                false,
            )
        };
        let upscale_res = if w == 0 || h == 0 {
            "--".to_owned()
        } else if sr_active && bw > 0 && bh > 0 {
            format!("{bw}×{bh}")
        } else if dw > 0 && dh > 0 {
            format!("{dw}×{dh}")
        } else if bw > 0 && bh > 0 {
            format!("{bw}×{bh}")
        } else {
            format!("{w}×{h}")
        };
        let renderer_badge = if w == 0 {
            String::new()
        } else {
            let enh_gpu = match self
                .telemetry
                .as_ref()
                .map(|t| (t.active_sr_backend, t.active_fg_backend))
            {
                Some((
                    "apple.metalfx" | "apple.metal_pixel_art" | "apple.metal_easu"
                    | "apple.metal_scale",
                    _,
                ))
                | Some((_, "apple.mcfi")) => Some("Metal"),
                Some(("portable.wgpu", _)) | Some((_, "portable.wgpu")) => Some("wgpu"),
                _ if used_gpu => Some(if cfg!(target_os = "macos") {
                    "Metal"
                } else {
                    "GPU"
                }),
                _ => None,
            };
            match rt.hw_backend() {
                retrobox_emulator::runtime::core_process::HW_BACKEND_GL => "OpenGL".to_owned(),
                retrobox_emulator::runtime::core_process::HW_BACKEND_VULKAN => "Vulkan".to_owned(),
                retrobox_emulator::runtime::core_process::HW_BACKEND_METAL => "Metal".to_owned(),
                _ => match enh_gpu {
                    Some(gpu) => {
                        if en {
                            format!("SW · {gpu}")
                        } else {
                            format!("软渲染 · {gpu}")
                        }
                    }
                    None if en => "SW".to_owned(),
                    None => "软件".to_owned(),
                },
            }
        };
        DisplayPerfInfo {
            direct_frames: self.direct_frames,
            presented_frames: self.presented_frames,
            render_res,
            upscale_res,
            sr_badge,
            fg_badge,
            sr_active,
            fg_active,
            fg_throttled,
            interp_factor,
            display_max_hz,
            renderer_badge,
            thermal_throttled,
        }
    }

    fn show_frame(
        &mut self,
        ui: &AppWindow,
        frame: &OutputFrame,
        dw: u32,
        dh: u32,
    ) {
        let [bw, bh] = frame.dims;
        let linear = frame.linear;
        if ui.get_game_frame().size().width > 0
            && self.presented.as_ref().is_some_and(|p| {
                let same_source = if frame.native.is_some() {
                    p.native == frame.native
                } else {
                    !frame.rgba.is_empty() && Arc::ptr_eq(&p.rgba, &frame.rgba)
                };
                same_source
                    && p.bw == bw
                    && p.bh == bh
                    && p.dw == dw
                    && p.dh == dh
                    && p.linear == linear
            })
        {
            return;
        }

        let controls = if ui.get_gfx_original() { Default::default() } else { self.color.controls };
        let colored = |rgba: &Arc<Vec<u8>>, texture| {
            color_gl::image(rgba, texture, frame.dims, controls, self.color.cube.clone())
        };
        let needs_color = self.color.cube.is_some() || controls != Default::default();
        let mut fallback = None;
        let image = if let Some(NativeTextureHandle::AppleMetal {
            mtl_texture_ptr,
            io_surface_ptr,
        }) = frame.native
        {
            let imported = if !needs_color || color_gl::available() {
                crate::macos_shell::prepare_iosurface_image(
                    io_surface_ptr, bw, bh, mtl_texture_ptr as u32, frame.lease.clone(),
                )
            } else {
                None
            };
            if let Some((img, texture)) = imported {
                Some(colored(&frame.rgba, Some(texture)).unwrap_or(img))
            } else {
                fallback = Some(CapturedFrame::IoSurface {
                    surf_ptr: io_surface_ptr, io_surface_id: 0, w: bw, h: bh, lease: frame.lease.clone(),
                });
                None
            }
        } else if !frame.rgba.is_empty() {
            if !needs_color {
                Some(
                    color_gl::present_rgba(&frame.rgba, frame.dims, linear)
                        .unwrap_or_else(|| image_from_rgba(bw, bh, &frame.rgba)),
                )
            } else if let Some(img) = colored(&frame.rgba, None) {
                Some(img)
            } else {
                fallback = Some(CapturedFrame::Cpu(frame.rgba.clone(), bw, bh));
                None
            }
        } else {
            return;
        };

        if let Some(src) = fallback {
            if !self.software.submit(src, frame.dims, controls, self.color.cube.clone()) {
                self.repaint = true;
                return;
            }
        } else if let Some(image) = image {
            self.software.invalidate();
            ui.set_game_frame(image);
        }
        ui.set_display_w(dw as f32);
        ui.set_display_h(dh as f32);
        ui.set_gfx_nearest(!linear);
        self.presented = Some(PresentedState {
            rgba: Arc::clone(&frame.rgba),
            native: frame.native,
            _lease: frame.lease.clone(),
            bw,
            bh,
            dw,
            dh,
            linear,
        });
        if !frame.generated { self.direct_frames = self.direct_frames.saturating_add(1); }
        self.presented_frames = self.presented_frames.saturating_add(1);
        self.last_present_at = Some(Instant::now());
    }

    // 已出队的工作也可能仍在 GPU 上运行。抬高代号下限，拒绝迟到结果。
    pub(super) fn invalidate_output(&mut self) {
        self.generation += 1;
        self.applied = self.generation;
        self.processed = None;
        self.curve = None;
        self.last_play_tick = None;
        self.last_effect_time = Duration::ZERO;
        self.display_time = Duration::ZERO;
        self.paced_queue.clear();
        self.telemetry = None;
        self.fallback = false;
        self.submitted = None;
        self.presented = None;
        self.last_present_at = None;
        self.skipped_dup_frames = 0;
    }

    fn make_raw_iosurface_frame(
        &mut self,
        sid: u32,
        existing_lease: Option<Arc<NativeSurfaceLease>>,
        w: u32,
        h: u32,
        linear: bool,
    ) -> Option<OutputFrame> {
        if sid == 0 || w == 0 || h == 0 {
            return None;
        }
        if crate::macos_shell::zero_copy_gl_ready() {
            let lease = existing_lease.or_else(|| {
                let surf_ptr = retrobox_video::metal_frontend::lookup_iosurface_id_retained(sid);
                if surf_ptr != 0 {
                    Some(Arc::new(unsafe {
                        NativeSurfaceLease::new(
                            surf_ptr,
                            retrobox_video::metal_frontend::release_iosurface_ptr_raw,
                        )
                    }))
                } else {
                    None
                }
            });
            if let Some(lease) = lease {
                let surf_ptr = lease.raw_ptr();
                // 裸帧零拷贝使用独立的 GL 纹理槽 16..31，与 MetalFX/MCFI 增强环 0..15 彻底隔离防竞争。
                let slot = 16 + (self.raw_io_slot % 16);
                self.raw_io_slot = self.raw_io_slot.wrapping_add(1);
                return Some(OutputFrame::from_native(
                    NativeTextureHandle::AppleMetal {
                        mtl_texture_ptr: slot as usize,
                        io_surface_ptr: surf_ptr,
                    },
                    lease,
                    [w, h],
                    linear,
                ));
            }
        }
        retrobox_video::metal_frontend::readback_iosurface_id_rgba(sid, w, h)
            .map(|rgba| OutputFrame::from_rgba(Arc::new(rgba), [w, h], linear))
    }

    pub(super) fn submit_enhance_job(
        &mut self,
        job: EnhanceJob,
        data: Arc<Vec<u8>>,
        sig: RenderJobSignature,
    ) {
        if self.tx.try_send(job).is_err() {
            // 处理线程忙：保留 dirty 与 last_meta，下一帧重发（过载丢帧，符合计划 §4.1.4）
            self.dirty = true;
            self.generation = self.generation.saturating_sub(1);
        } else {
            self.last_meta = None;
            self.skipped_dup_frames = 0;
            self.submitted = Some(SubmittedState {
                data,
                io_surface_id: sig.io_surface_id,
                sig,
            });
        }
    }

    pub(super) fn accept_output(&mut self, out: EnhanceOutput) {
        if out.job.generation <= self.applied { return; }
        // Keep normal frame pacing, but never publish a preview for an obsolete shader.
        if out.job.generation < self.generation && self.submitted.as_ref().is_some_and(|latest| {
            latest.sig.params[4..6] != out.job.params[4..6]
                || latest.sig.bypass_enhance != out.job.bypass_enhance
        }) {
            return;
        }
        if out.telemetry.keep_pacing {
            self.applied = out.job.generation;
            self.fallback = !out.gpu;
            self.telemetry = Some(out.telemetry.clone());
            if self.processed.is_some() || !self.paced_queue.is_empty() {
                return;
            }
        }
        if out.frames.is_empty() { return; }
        self.applied = out.job.generation;
        self.fallback = !out.gpu;
        let [sw,sh,_,_,effect,strength,linear,crop] = out.job.params;
        self.curve = (effect == 10 && strength > 0 && !out.job.bypass_enhance)
            .then_some((strength, sw, sh, crop, out.job.regions, [out.frames[0].width,out.frames[0].height]));
        let linear = linear != 0;
        let first = &out.frames[0];
        if out.frames.len() == 1 {
            self.paced_queue.clear();
            self.processed = Some(OutputFrame::from_scheduled(first, linear));
        } else {
            let source_fps = out.telemetry.source_fps.clamp(15.0, 120.0);
            let interval = Duration::from_secs_f64(1.0 / f64::from(source_fps));
            let slot_step = interval / (out.frames.len() as u32).max(1);
            let lead = Duration::from_micros(900);
            let now = Instant::now();
            let base_alpha = first.alpha;

            let tail_due = (self.paced_queue.len() == 1)
                .then(|| self.paced_queue.front().map(|(d, _)| *d))
                .flatten()
                .filter(|d| *d <= now + slot_step);

            if let Some(prev_due) = tail_due {
                let base_offset = prev_due.saturating_duration_since(now) + slot_step;
                for frame in &out.frames {
                    let raw_delay = interval.mul_f32((frame.alpha - base_alpha).clamp(0.0, 1.0));
                    let delay = (base_offset + raw_delay)
                        .saturating_sub(lead)
                        .min(interval + slot_step);
                    self.paced_queue
                        .push_back((now + delay, OutputFrame::from_scheduled(frame, linear)));
                }
            } else {
                self.paced_queue.clear();
                let hold_offset = self
                    .last_present_at
                    .and_then(|last| {
                        let elapsed = now.saturating_duration_since(last);
                        let min_hold = slot_step.mul_f32(0.65);
                        (elapsed < min_hold)
                            .then(|| (slot_step.saturating_sub(elapsed)).min(slot_step.mul_f32(0.55)))
                    })
                    .unwrap_or(Duration::ZERO);
                if hold_offset > Duration::from_millis(1) {
                    for frame in &out.frames {
                        let raw_delay = interval.mul_f32((frame.alpha - base_alpha).clamp(0.0, 1.0));
                        let delay = (hold_offset + raw_delay).saturating_sub(lead);
                        self.paced_queue
                            .push_back((now + delay, OutputFrame::from_scheduled(frame, linear)));
                    }
                    self.telemetry = Some(out.telemetry);
                    self.repaint = false;
                    return;
                } else {
                    self.processed = Some(OutputFrame::from_scheduled(first, linear));
                    for frame in &out.frames[1..] {
                        let raw_delay = interval.mul_f32((frame.alpha - base_alpha).clamp(0.0, 1.0));
                        let delay = raw_delay.saturating_sub(lead);
                        self.paced_queue
                            .push_back((now + delay, OutputFrame::from_scheduled(frame, linear)));
                    }
                }
            }
            if tail_due.is_some() {
                self.telemetry = Some(out.telemetry);
                self.repaint = false;
                return;
            }
        }
        self.telemetry = Some(out.telemetry);
        self.repaint = true;
    }

    pub(crate) fn next_paced_due(&self) -> Option<Instant> {
        self.paced_queue.front().map(|(due, _)| *due)
    }

    fn pop_due_paced_frame(&mut self, now: Instant) -> Option<OutputFrame> {
        let mut due_frame = None;
        while let Some((due, _)) = self.paced_queue.front() {
            if *due <= now {
                due_frame = self.paced_queue.pop_front();
            } else {
                break;
            }
        }
        due_frame.map(|(_, frame)| frame)
    }

    pub(crate) fn pump_paced_frame(&mut self, ui: &AppWindow) -> bool {
        let Some(frame) = self.pop_due_paced_frame(Instant::now()) else {
            return false;
        };
        self.processed = Some(frame);
        if !ui.get_gfx_original() {
            if let Some(ref f) = self.processed {
                let f = f.clone();
                self.repaint = false;
                self.show_frame(ui, &f, self.params[2], self.params[3]);
                ui.window().request_redraw();
            }
        }
        true
    }

    pub(crate) fn drain_and_show_enhanced(&mut self, ui: &AppWindow) {
        let _ = self.pump_paced_frame(ui);
        while let Ok(out) = self.rx.try_recv() {
            self.accept_output(out);
        }
        let _ = self.pump_paced_frame(ui);
        if self.repaint && !ui.get_gfx_original() {
            if let Some(frame) = self.processed.clone() {
                self.repaint = false;
                self.show_frame(ui, &frame, self.params[2], self.params[3]);
                ui.window().request_redraw();
            }
        }
    }

    pub(crate) fn stylus_uv(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let Some((strength, w, h, crop, regions, size)) = self.curve.filter(|_| !self.shown_original) else {
            return Some((x, y));
        };
        let (u, v) = regions.pointer(x, y, strength, size)?;
        let uncrop = |p: f32, n: u32| {
            (crop as f32 + p * n.saturating_sub(2 * crop) as f32) / n.max(1) as f32
        };
        Some((uncrop(u, w), uncrop(v, h)))
    }

    /// 计算几何并发送处理任务；无滤镜且无增强且 1:1 时直接走零处理基线路径。
    fn send(&mut self,ui:&AppWindow,rt:&Runtime){
        let (data, w, h, io_surface_id, io_lease) =
            if let Some((sid, sw, sh, ref lease)) = self.last_io_surface {
                (Arc::new(Vec::new()), sw, sh, sid, lease.clone())
            } else if let Some((data, sw, sh)) = self.last.clone() {
                (data, sw, sh, 0, None)
            } else {
                return;
            };
        let editing = ui.get_gfx_open();
        let scope = if editing {
            self.scope.clone()
        } else {
            self.render_scope(rt)
        };
        let platform = if editing {
            self.platform(rt)
        } else if rt.has_game() {
            rt.platform.as_str()
        } else {
            self.platform(rt)
        };
        let nds = platform == "nds";
        let o = self.draft.effective(&scope,platform).normalize(nds);
        let content_class = content_class_for_platform(platform, w, h);
        if self.color.controls != o.color {
            self.software.invalidate();
            self.color.controls = o.color;
            self.presented = None;
            self.repaint = true;
        }
        let area = [(ui.get_canvas_w().max(1.)) as u32,(ui.get_canvas_h().max(1.)) as u32];
        let dst = graphics::viewport([w,h],area,o,rt.display_aspect);
        // 固定倍率放不下时提示实际倍率（计划 §1）；scale 按高度折算，与 viewport 同式
        let visible_h = h.saturating_sub(2*o.crop).max(1) as f32;
        let regions = if matches!(o.effect,4..=13) {
            self.display_regions(rt,[w,h],o.crop)
        } else { Some(Regions::default()) };
        let restricted = (regions.is_none() && matches!(o.effect,8..=10 | 13))
            || (o.effect == 13 && ui.get_reduce_motion())
            || (graphics::effects::temporal(o.effect) && rt.speed() != 1);
        self.hint = o.zoom >= 2 && dst[1] as f32 / visible_h < (o.zoom - 1) as f32 - 0.001;
        self.params = [w,h,dst[0],dst[1],o.effect,o.strength,o.linear as u32,o.crop];
        let bypass_enhance = ui.get_gfx_original();
        let effect = if bypass_enhance || o.strength == 0 || restricted { 0 } else { o.effect };
        let surface = render_surface(
            [w, h],
            dst,
            ui.window().scale_factor(),
            o.enhance.super_res,
            effect,
            bypass_enhance,
        );
        let sig = RenderJobSignature {
            regions: regions.unwrap_or_default(),
            w,
            h,
            io_surface_id,
            surface,
            params: [w, h, dst[0], dst[1], effect, o.strength, o.linear as u32, o.crop],
            enhance: o.enhance,
            bypass_enhance,
            scope_game: if editing {
                scope.clone()
            } else {
                self.current.clone()
            },
        };
        let advance = graphics::effects::temporal(effect)
            && self.display_time != self.last_effect_time && self.paced_queue.is_empty();
        if !advance && (o.enhance.frame_gen == FrameGenMode::Off
            || !self.paced_queue.is_empty()
            || io_surface_id != 0)
            && (self.processed.is_some() || self.generation > self.applied)
            && self.submitted.as_ref().is_some_and(|prev| {
                prev.sig == sig
                    && if io_surface_id != 0 {
                        prev.io_surface_id == io_surface_id
                    } else {
                        Arc::ptr_eq(&prev.data, &data)
                            || (data.len() <= EXACT_DEDUP_MAX_BYTES
                                && prev.data.as_slice() == data.as_slice())
                    }
            })
        {
            return;
        }
        if should_bypass_to_raw_surface(effect, o.crop, surface, [w, h], &o.enhance) {
            // 无滤镜基线：跳过处理线程，源帧 / IOSurface 直接交由 Slint 呈现
            self.invalidate_output();
            self.processed = if io_surface_id != 0 {
                self.make_raw_iosurface_frame(io_surface_id, io_lease, w, h, o.linear)
            } else {
                Some(OutputFrame::from_rgba(Arc::clone(&data), [w, h], o.linear))
            };
            self.submitted = Some(SubmittedState {
                data,
                io_surface_id,
                sig,
            });
            self.repaint = true;
            return;
        }
        self.generation += 1;
        let mut params = sig.params;
        params[2..4].copy_from_slice(&surface);
        let mut meta = self.last_meta.clone().unwrap_or_else(|| FrameMeta {
            frame_seq: self.generation,
            reset_epoch: rt.current_reset_epoch(),
            pts_ns: self.generation * 16_666_667,
            nominal_fps: rt.core_fps().unwrap_or(60.0) as f32,
            speed_multiplier: rt.speed(),
            content_class,
            aspect_ratio: rt.display_aspect,
            crop_px: o.crop,
            aux_depth: None,
            aux_motion_vectors: None,
            host_dup_frames: 0,
        });
        meta.host_dup_frames = self.skipped_dup_frames;
        let zero_copy_present = crate::macos_shell::zero_copy_gl_ready() && !bypass_enhance;
        let job = EnhanceJob {
            regions: sig.regions,
            data: Arc::clone(&data),
            io_surface_id,
            meta,
            display_ns: Some(self.display_time.as_nanos() as u64),
            params,
            enhance: o.enhance,
            bypass_enhance,
            zero_copy_present,
            generation: self.generation,
        };
        self.submit_enhance_job(job, data, sig);
        if !self.dirty && graphics::effects::temporal(effect) {
            self.last_effect_time = self.display_time;
        }
    }

    /// 顶部信息行：实际核心输出、逻辑显示倍率、PSP 后端及激活的超分/插帧遥测。

    pub fn update(&mut self,ui:&AppWindow,rt:&mut Runtime){
        if !rt.has_game() && !self.current.is_empty() {
            self.software.invalidate();
            self.current.clear();
            self.last = None;
            self.last_io_surface = None;
            self.last_meta = None;
            self.viewport_guard_key = None;
            self.params = [0; 8];
            self.generation += 1;
            let _ = self.tx.try_send(EnhanceJob::release_sentinel(self.generation));
            self.invalidate_output();
            ui.set_gfx_info("".into());
        }
        if let Some((sid, w, h, lease)) = rt.pending_io_surface.take() {
            self.showing_sample = false;
            let key = game_key(rt);
            if self.current != key {
                if self.current.is_empty() {
                    crate::cover_cache::trim_for_gameplay();
                }
                self.software.invalidate();
                self.current = key;
                self.invalidate_output();
            }
            self.last = None;
            let frame_unchanged = self
                .last_io_surface
                .as_ref()
                .is_some_and(|(prev_sid, pw, ph, _)| *prev_sid == sid && *pw == w && *ph == h);
            if !frame_unchanged {
                self.last_io_surface = Some((sid, w, h, lease));
                self.dirty = true;
                if ui.get_gfx_original() {
                    self.repaint = true;
                }
            } else {
                self.skipped_dup_frames = self.skipped_dup_frames.saturating_add(1);
            }
            if let Some(meta) = rt.pending_frame_meta.take() {
                self.last_meta = Some(meta);
            }
        } else if let Some((rgba,w,h)) = rt.pending_picture.take() {
            self.showing_sample = false;
            let key = game_key(rt);
            if self.current != key {
                if self.current.is_empty() {
                    crate::cover_cache::trim_for_gameplay();
                }
                // 换游戏：上一游戏未取回的处理结果全部作废
                self.software.invalidate();
                self.current = key;
                self.invalidate_output();
            }
            self.last_io_surface = None;
            let frame_unchanged = self.last.as_ref().is_some_and(|(prev, pw, ph)| {
                *pw == w
                    && *ph == h
                    && (Arc::ptr_eq(prev, &rgba)
                        || (prev.len() <= EXACT_DEDUP_MAX_BYTES
                            && prev.as_slice() == rgba.as_slice()))
            });
            if !frame_unchanged {
                self.last = Some((rgba, w, h));
                if ui.get_gfx_original() {
                    self.repaint = true;
                }
            } else {
                self.skipped_dup_frames = self.skipped_dup_frames.saturating_add(1);
            }
            if let Some(meta) = rt.pending_frame_meta.take() {
                self.last_meta = Some(meta);
            }
            if !frame_unchanged || self.paced_queue.is_empty() {
                self.dirty = true;
            }
        }
        let lang = ui.get_is_english();
        if self.lang != lang {
            self.lang = lang;
            self.dirty_labels = true;
        }
        let area = [(ui.get_canvas_w().max(1.)) as u32,(ui.get_canvas_h().max(1.)) as u32];
        if area != self.last_area {
            self.last_area = area;
            self.dirty = true;
        }
        let scale_x100 = (ui.window().scale_factor().max(1.0) * 100.0).round() as u32;
        if scale_x100 != self.last_scale_x100 {
            self.last_scale_x100 = scale_x100;
            self.dirty = true;
        }
        // 自愈守卫：显示尺寸必须始终等于 (画布, 选项, 源尺寸, 核心宽高比) 的
        // viewport 结果。任一变化如果漏了 dirty（窗口/画布切换、aspect 迟到
        // 等），下一 tick 主动重算（用户 2026-12-23 报告：街机画面停在旧尺寸
        // 缩在左上）。正常时 expected == params，无额外重发。
        if !self.dirty {
            let src_dims = self
                .last
                .as_ref()
                .map(|(_, w, h)| (*w, *h))
                .or_else(|| {
                    self.last_io_surface
                        .as_ref()
                        .map(|(_, w, h, _)| (*w, *h))
                });
            if let Some((w, h)) = src_dims {
                let editing = ui.get_gfx_open();
                let platform = if editing {
                    self.platform(rt)
                } else if rt.has_game() {
                    rt.platform.as_str()
                } else {
                    self.platform(rt)
                };
                let aspect_bits = rt.display_aspect.to_bits();
                let fast_scope = if editing {
                    Some(self.scope.as_str())
                } else if rt.has_game() && !self.current.is_empty() {
                    Some(self.current.as_str())
                } else if !rt.has_game() {
                    Some("*")
                } else {
                    None
                };
                let cache_hit = fast_scope.is_some_and(|scope_ref| {
                    self.viewport_guard_key.as_ref().is_some_and(|k| {
                        k.editing == editing
                            && k.draft_rev == self.draft_rev
                            && k.aspect_bits == aspect_bits
                            && k.area == area
                            && k.src_dims == [w, h]
                            && k.platform == platform
                            && k.scope == scope_ref
                    })
                });
                if !cache_hit {
                    let scope = if editing {
                        self.scope.clone()
                    } else {
                        self.render_scope(rt)
                    };
                    let nds = platform == "nds";
                    let o = self.draft.effective(&scope, platform).normalize(nds);
                    let expected = graphics::viewport([w, h], area, o, rt.display_aspect);
                    if expected != [self.params[2], self.params[3]] {
                        self.dirty = true;
                        self.viewport_guard_key = None;
                    } else {
                        self.viewport_guard_key = Some(ViewportGuardKey {
                            editing,
                            scope,
                            platform: platform.to_owned(),
                            draft_rev: self.draft_rev,
                            aspect_bits,
                            area,
                            src_dims: [w, h],
                        });
                    }
                }
            }
        }
        let now = Instant::now();
        if let Some(frame) = self.pop_due_paced_frame(now) {
            self.processed = Some(frame);
            self.repaint = true;
        }
        while let Ok(out) = self.rx.try_recv() {
            self.accept_output(out);
        }
        if let Some(frame) = self.pop_due_paced_frame(Instant::now()) {
            self.processed = Some(frame);
            self.repaint = true;
        }
        let playing = rt.has_game() && ui.get_current_page() == "playing"
            && !ui.get_pause_open() && !ui.get_app_exit_confirm_open() && !ui.get_busy();
        if self.reduce_motion != ui.get_reduce_motion() {
            self.reduce_motion = ui.get_reduce_motion();
            self.dirty |= self.params[4] == 13;
        }
        if playing && graphics::effects::temporal(self.params[4]) {
            if let Some(prev) = self.last_play_tick.replace(now) {
                self.display_time += now.saturating_duration_since(prev);
            }
            // Audio-only ticks may have no new source image. Decay at most once
            // per display interval, without overtaking pending interpolated frames.
            if self.params[5] != 0 && self.paced_queue.is_empty()
                && self.generation == self.applied
                && self.display_time.saturating_sub(self.last_effect_time) >= Duration::from_millis(17)
                && !(self.params[4] == 13 && self.reduce_motion) && rt.speed() == 1 {
                self.dirty = true;
            }
        } else {
            self.last_play_tick = None;
        }
        if (rt.has_game() || ui.get_gfx_open()) && self.color.poll(ui) {
            self.software.invalidate();
            self.presented = None;
            self.repaint = true;
        }
        let want_original = ui.get_gfx_original();
        if want_original != self.shown_original {
            self.presented = None;
            self.software.invalidate();
            self.shown_original = want_original;
            self.repaint = true;
            if !want_original && self.submitted.as_ref().is_some_and(|s| s.sig.bypass_enhance) {
                self.dirty = true;
            }
        }
        if self.dirty { self.dirty = false; self.send(ui,rt); }
        if let Some(([w, h], bytes)) = self.software.take() {
            if rt.has_game() || ui.get_gfx_open() {
                ui.set_game_frame(image_from_rgba(w, h, &bytes));
            }
        }
        if ui.get_gfx_open() {
            if self.dirty_labels {
                self.dirty_labels = false;
                self.labels(ui,rt);
            }
            self.refresh_info(ui,rt);
        }
        if self.repaint {
            self.repaint = false;
            if want_original {
                // 按住 X 查看原图：源缓冲 / 源 IOSurface 按同一目标矩形显示
                let [_,_,dw,dh,_,_,linear,_] = self.params;
                if let Some((sid, w, h, lease)) = self.last_io_surface.clone() {
                    if let Some(orig) = self.make_raw_iosurface_frame(sid, lease, w, h, linear != 0) {
                        self.show_frame(ui, &orig, dw, dh);
                    }
                } else if let Some((data,w,h)) = self.last.clone() {
                    let orig = OutputFrame::from_rgba(data, [w, h], linear != 0);
                    self.show_frame(ui, &orig, dw, dh);
                }
            } else if let Some(frame) = self.processed.clone() {
                self.show_frame(ui, &frame, self.params[2], self.params[3]);
            }
        }
    }

    /// A 应用：草稿提交为本层覆盖并异步落盘（失败保留内存值并提示重试）。

    fn capture_current_frame(&self) -> Option<CapturedFrame> {
        if let Some(frame) = &self.processed {
            let [w, h] = frame.dims;
            if !frame.rgba.is_empty() {
                return Some(CapturedFrame::Cpu(Arc::clone(&frame.rgba), w, h));
            }
            if let Some(NativeTextureHandle::AppleMetal { io_surface_ptr, .. }) = frame.native {
                if io_surface_ptr != 0 {
                    return Some(CapturedFrame::IoSurface {
                        surf_ptr: io_surface_ptr,
                        io_surface_id: 0,
                        w,
                        h,
                        lease: frame.lease.clone(),
                    });
                }
            }
        }
        if let Some((data, w, h)) = &self.last {
            return Some(CapturedFrame::Cpu(Arc::clone(data), *w, *h));
        }
        if let Some((sid, w, h, ref lease)) = self.last_io_surface {
            return Some(CapturedFrame::IoSurface {
                surf_ptr: lease.as_ref().map_or(0, |l| l.raw_ptr()),
                io_surface_id: sid,
                w,
                h,
                lease: lease.clone(),
            });
        }
        None
    }

    /// 截取当前渲染帧（优先滤镜后，否则源帧）并异步保存到 `<root>/screenshots/`；IOSurface 回读留在后台线程。
    pub(crate) fn save_screenshot(
        &self,
        game_id: Option<&str>,
        root: &Path,
        io: &UiIo,
        ui: &AppWindow,
    ) {
        let Some(captured) = self.capture_current_frame() else {
            ui.set_toast(
                if ui.get_is_english() {
                    "No frame available for screenshot"
                } else {
                    "当前暂无可保存的画面"
                }
                .into(),
            );
            return;
        };
        let safe_id: String = game_id
            .unwrap_or("capture")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let file_name = format!("{safe_id}-{}.png", now_unix());
        let dir = root.join("screenshots");
        let target = dir.join(&file_name);
        io.run(
            move || {
                let (rgba, w, h) =
                    resolve_captured_rgba(captured).ok_or_else(|| "no frame".to_owned())?;
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                image::save_buffer_with_format(
                    &target,
                    &rgba,
                    w,
                    h,
                    image::ColorType::Rgba8,
                    image::ImageFormat::Png,
                )
                .map_err(|e| e.to_string())
            },
            move |ui, _, result| {
                ui.set_toast(
                    match result {
                        Ok(()) => {
                            if ui.get_is_english() {
                                format!("Saved screenshot: {file_name}")
                            } else {
                                format!("已保存截图：{file_name}")
                            }
                        }
                        Err(_) => {
                            if ui.get_is_english() {
                                "Screenshot failed".into()
                            } else {
                                "截图保存失败".into()
                            }
                        }
                    }
                    .into(),
                );
            },
        );
    }

    /// 截取当前渲染帧（优先滤镜后，否则源帧）并异步写入游戏封面缓存；IOSurface 回读留在后台线程。
    #[doc(hidden)]
    pub fn capture_frame_as_cover(
        &self,
        game_id: Option<&str>,
        io: &UiIo,
        library: &Arc<Mutex<GameLibrary>>,
        ui: &AppWindow,
    ) {
        let Some(captured) = self.capture_current_frame() else {
            ui.set_state_message("no-frame".into());
            ui.set_toast(
                if ui.get_is_english() {
                    "No frame available to capture"
                } else {
                    "当前暂无可截取的画面"
                }
                .into(),
            );
            return;
        };
        let Some(gid) = game_id.filter(|id| !id.is_empty()).map(str::to_owned) else {
            ui.set_state_message("no-game".into());
            ui.set_toast(
                if ui.get_is_english() {
                    "Open a game first"
                } else {
                    "请先打开游戏"
                }
                .into(),
            );
            return;
        };
        let library = Arc::clone(library);
        io.run(
            move || {
                let (rgba, w, h) =
                    resolve_captured_rgba(captured).ok_or_else(|| "no-frame".to_owned())?;
                Self::encode_and_store_cover(&gid, &rgba, w, h, &library)
            },
            move |ui, _, res| Self::apply_capture_cover_result(ui, res),
        );
    }

    #[doc(hidden)]
    pub fn encode_and_store_cover(
        gid: &str,
        rgba: &[u8],
        w: u32,
        h: u32,
        library: &Arc<Mutex<GameLibrary>>,
    ) -> Result<
        (
            String,
            Option<SharedPixelBuffer<Rgba8Pixel>>,
            Option<SharedPixelBuffer<Rgba8Pixel>>,
        ),
        String,
    > {
        use image::ImageEncoder;
        let mut png_bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png_bytes)
            .write_image(rgba, w, h, image::ExtendedColorType::Rgba8)
            .map_err(|e| format!("encode:{e}"))?;
        let cached = library
            .lock()
            .unwrap()
            .set_custom_cover_bytes(gid, "png", &png_bytes)
            .map_err(|e| format!("io:{e}"))?;
        let Some(target) = cached else {
            return Err("no-game".to_owned());
        };
        let (pixels, bg) = reload_cover_and_backdrop(Some(&target));
        Ok((gid.to_owned(), pixels, bg))
    }

    #[doc(hidden)]
    pub fn apply_capture_cover_result(
        ui: &AppWindow,
        res: Result<
            (
                String,
                Option<SharedPixelBuffer<Rgba8Pixel>>,
                Option<SharedPixelBuffer<Rgba8Pixel>>,
            ),
            String,
        >,
    ) {
        match res {
            Ok((gid, pixels, bg)) => {
                apply_cover_update(ui, &gid, pixels, bg);
                ui.set_state_message("cover-updated".into());
                ui.set_toast(
                    if ui.get_is_english() {
                        "Current frame set as cover"
                    } else {
                        "已将当前画面设为封面"
                    }
                    .into(),
                );
            }
            Err(err) if err == "no-game" => {
                ui.set_state_message("no-game".into());
                ui.set_toast(
                    if ui.get_is_english() {
                        "Open a game first"
                    } else {
                        "请先打开游戏"
                    }
                    .into(),
                );
            }
            Err(_) => {
                ui.set_state_message("cover-error".into());
                ui.set_toast(
                    if ui.get_is_english() {
                        "Failed to update cover"
                    } else {
                        "设置封面失败"
                    }
                    .into(),
                );
            }
        }
    }
}
