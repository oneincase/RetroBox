//! 帧同步呈现、超分/插帧异步投递、零拷贝 IOSurface 切换与截图/封面截取。

use super::*;

impl Display {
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

    pub(crate) fn desired_tick_interval_ms(&self) -> u64 {
        if self.wants_high_refresh_tick() {
            6
        } else if self.wants_continuous_vsync() {
            12
        } else {
            16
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
        let scale_label = if w > 0 {
            let key = game_key(rt);
            let opts = rt.display_profiles.effective(&key, &rt.platform);
            retrobox_emulator::libretro::internal_resolution_capability(&rt.platform).and_then(
                |cap| {
                    let is_native = (rt.platform == "wiiu" && opts.internal == 4)
                        || (rt.platform != "wiiu" && opts.internal <= 1);
                    let idx = opts.internal.saturating_sub(1) as usize % cap.labels.len();
                    (!is_native).then(|| cap.labels[idx].to_owned())
                },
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

        let image = if let Some(NativeTextureHandle::AppleMetal {
            mtl_texture_ptr,
            io_surface_ptr,
        }) = frame.native
        {
            if let Some(img) = crate::macos_shell::prepare_iosurface_image(
                io_surface_ptr,
                bw,
                bh,
                mtl_texture_ptr as u32,
                frame.lease.clone(),
            ) {
                img
            } else {
                #[cfg(target_os = "macos")]
                if let Some(rgba) =
                    retrobox_video::enhance::macos::readback_iosurface_rgba(io_surface_ptr, bw, bh)
                {
                    image_from_rgba(bw, bh, &rgba)
                } else {
                    return;
                }
                #[cfg(not(target_os = "macos"))]
                {
                    return;
                }
            }
        } else if !frame.rgba.is_empty() {
            image_from_rgba(bw, bh, &frame.rgba)
        } else {
            return;
        };

        ui.set_game_frame(image);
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
        self.presented_frames = self.presented_frames.saturating_add(1);
    }

    // 已出队的工作也可能仍在 GPU 上运行。抬高代号下限，拒绝迟到结果。
    pub(super) fn invalidate_output(&mut self) {
        self.generation += 1;
        self.applied = self.generation;
        self.processed = None;
        self.paced_queue.clear();
        self.telemetry = None;
        self.fallback = false;
        self.submitted = None;
        self.presented = None;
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
                // 裸帧零拷贝使用独立的 GL 纹理槽 8..15，与 MetalFX/MCFI 增强环 0..7 彻底隔离防竞争。
                let slot = 8 + (self.raw_io_slot % 8);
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
            self.submitted = Some(SubmittedState {
                data,
                io_surface_id: sig.io_surface_id,
                sig,
            });
        }
    }

    pub(super) fn accept_output(&mut self, out: EnhanceOutput) {
        if out.job.generation <= self.applied { return; }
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
        let [_,_,_,_,_,_,linear,_] = out.job.params;
        let linear = linear != 0;
        self.paced_queue.clear();

        let first = &out.frames[0];
        self.processed = Some(OutputFrame::from_scheduled(first, linear));
        if out.frames.len() > 1 {
            let interval = Duration::from_secs_f64(
                1.0 / f64::from(out.telemetry.source_fps.clamp(15.0, 60.0)),
            );
            let lead = Duration::from_micros(1800);
            let now = Instant::now();
            let base_alpha = first.alpha;
            for frame in &out.frames[1..] {
                let raw_delay = interval.mul_f32((frame.alpha - base_alpha).clamp(0.0, 1.0));
                let delay = raw_delay.saturating_sub(lead);
                self.paced_queue
                    .push_back((now + delay, OutputFrame::from_scheduled(frame, linear)));
            }
        }
        self.telemetry = Some(out.telemetry);
        self.repaint = true;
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
        let area = [(ui.get_canvas_w().max(1.)) as u32,(ui.get_canvas_h().max(1.)) as u32];
        let dst = graphics::viewport([w,h],area,o,rt.display_aspect);
        // 固定倍率放不下时提示实际倍率（计划 §1）；scale 按高度折算，与 viewport 同式
        let visible_h = h.saturating_sub(2*o.crop).max(1) as f32;
        self.hint = o.zoom >= 2 && dst[1] as f32 / visible_h < (o.zoom - 1) as f32 - 0.001;
        self.params = [w,h,dst[0],dst[1],o.effect,o.strength,o.linear as u32,o.crop];
        let bypass_enhance = ui.get_gfx_original();
        let surface = render_surface(
            [w, h],
            dst,
            ui.window().scale_factor(),
            o.enhance.super_res,
            o.effect,
            bypass_enhance,
        );
        let sig = RenderJobSignature {
            w,
            h,
            io_surface_id,
            surface,
            params: self.params,
            enhance: o.enhance,
            bypass_enhance,
            scope_game: if editing {
                scope.clone()
            } else {
                self.current.clone()
            },
        };
        if (o.enhance.frame_gen == FrameGenMode::Off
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
        if should_bypass_to_raw_surface(o.effect, o.crop, surface, [w, h], &o.enhance) {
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
        let mut params = self.params;
        params[2..4].copy_from_slice(&surface);
        let meta = self.last_meta.clone().unwrap_or_else(|| FrameMeta {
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
        });
        let zero_copy_present = crate::macos_shell::zero_copy_gl_ready() && !bypass_enhance;
        let job = EnhanceJob {
            data: Arc::clone(&data),
            io_surface_id,
            meta,
            params,
            enhance: o.enhance,
            bypass_enhance,
            zero_copy_present,
            generation: self.generation,
        };
        self.submit_enhance_job(job, data, sig);
    }

    /// 顶部信息行：实际核心输出、逻辑显示倍率、PSP 后端及激活的超分/插帧遥测。

    pub fn update(&mut self,ui:&AppWindow,rt:&mut Runtime){
        if !rt.has_game() && !self.current.is_empty() {
            self.current.clear();
            self.last = None;
            self.last_io_surface = None;
            self.last_meta = None;
            self.params = [0; 8];
            self.invalidate_output();
            ui.set_gfx_info("".into());
        }
        if let Some((sid, w, h, lease)) = rt.pending_io_surface.take() {
            self.showing_sample = false;
            let key = game_key(rt);
            if self.current != key {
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
            }
            if let Some(meta) = rt.pending_frame_meta.take() {
                self.last_meta = Some(meta);
            }
        } else if let Some((rgba,w,h)) = rt.pending_picture.take() {
            self.showing_sample = false;
            let key = game_key(rt);
            if self.current != key {
                // 换游戏：上一游戏未取回的处理结果全部作废
                self.current = key;
                self.invalidate_output();
            }
            self.last_io_surface = None;
            let frame_unchanged = self.last.as_ref().is_some_and(|(prev, pw, ph)| {
                *pw == w
                    && *ph == h
                    && prev.len() <= EXACT_DEDUP_MAX_BYTES
                    && prev.as_slice() == rgba.as_slice()
            });
            if !frame_unchanged {
                self.last = Some((Arc::new(rgba),w,h));
                if ui.get_gfx_original() {
                    self.repaint = true;
                }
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
                let o = self.draft.effective(&scope, platform).normalize(nds);
                let expected = graphics::viewport([w, h], area, o, rt.display_aspect);
                if expected != [self.params[2], self.params[3]] {
                    self.dirty = true;
                }
            }
        }
        while let Ok(out) = self.rx.try_recv() {
            self.accept_output(out);
        }
        let now = Instant::now();
        let mut due_frame = None;
        while let Some((due, _)) = self.paced_queue.front() {
            if *due <= now {
                due_frame = self.paced_queue.pop_front();
            } else {
                break;
            }
        }
        if let Some((_, frame)) = due_frame {
            self.processed = Some(frame);
            self.repaint = true;
        }
        let want_original = ui.get_gfx_original();
        if want_original != self.shown_original {
            self.shown_original = want_original;
            self.repaint = true;
            if !want_original && self.submitted.as_ref().is_some_and(|s| s.sig.bypass_enhance) {
                self.dirty = true;
            }
        }
        if self.dirty { self.dirty = false; self.send(ui,rt); }
        if ui.get_gfx_open() && self.dirty_labels {
            self.dirty_labels = false;
            self.labels(ui,rt);
        }
        self.refresh_info(ui,rt);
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
