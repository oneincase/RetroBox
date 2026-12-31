//! 画面参数预设、游戏/平台/全局作用域切换、面板文案发布与配置持久化。

use super::*;

impl Display {
    #[doc(hidden)]
    pub fn new()->Self{
        Self::new_with_wakeup(None)
    }

    pub(super) fn new_with_wakeup(on_output: Option<std::sync::Arc<dyn Fn() + Send + Sync>>)->Self{
        let (tx,rx)=graphics::spawn_enhance_worker_with_wakeup(on_output);
        Self{
            color: Default::default(),
            software: Default::default(),
            tx,
            rx,
            profiles:Profiles::default(),
            draft:Profiles::default(),
            scope:"*".into(),
            detail_scope:None,
            current:String::new(),
            last:None,
            last_io_surface:None,
            raw_io_slot:0,
            last_meta:None,
            skipped_dup_frames:0,
            sample:graphics::test_card(),
            params:[0;8],
            generation:0,
            dirty:true,
            fallback:false,
            path:PathBuf::new(),
            io:None,
            applied:0,
            processed:None,
            paced_queue:VecDeque::new(),
            telemetry:None,
            shown_original:false,
            display_time:Duration::ZERO,
            last_play_tick:None,
            last_effect_time:Duration::ZERO,
            reduce_motion:false,
            curve:None,
            repaint:true,
            hint:false,
            last_area:[0,0],
            last_scale_x100:0,
            lang:false,
            dirty_labels:true,
            submitted:None,
            presented:None,
            draft_rev: 0,
            viewport_guard_key: None,
            direct_frames: 0,
            presented_frames: 0,
            last_present_at: None,
            showing_sample: false,
        }
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn generation_for_test(&self) -> u64 {
        self.generation
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn set_test_frame(&mut self, rgba: Vec<u8>, w: u32, h: u32) {
        self.last = Some((Arc::new(rgba), w, h));
    }


    pub(super) fn platform<'a>(&'a self,rt:&'a Runtime)->&'a str{
        if let Some(rest) = self.scope.strip_prefix("game/") {
            rest.split('/').next().filter(|p| !p.is_empty()).unwrap_or(&rt.platform)
        } else {
            &self.scope
        }
    }
    #[doc(hidden)]
    pub fn open_for_detail(&mut self, ui: &AppWindow, rt: &Runtime, platform_display: &str, game_id: &str) {
        self.draft = self.profiles.clone();
        self.draft_rev = self.draft_rev.wrapping_add(1);
        self.viewport_guard_key = None;
        let pid = platforms::PROFILES
            .iter()
            .find(|p| p.display_name == platform_display || p.id.eq_ignore_ascii_case(platform_display))
            .map(|p| p.id);
        let scope = match (pid, !game_id.is_empty()) {
            (Some(pid), true) => {
                let prefix = format!("game/{pid}/");
                let suffix = format!("/{game_id}");
                self.profiles
                    .entries
                    .keys()
                    .find(|k| k.starts_with(&prefix) && k.ends_with(&suffix))
                    .cloned()
                    .unwrap_or_else(|| format!("game/{pid}//{game_id}"))
            }
            (Some(pid), false) => pid.to_owned(),
            (None, _) => "*".to_owned(),
        };
        self.detail_scope = scope.starts_with("game/").then(|| scope.clone());
        self.scope = scope;
        if self.last.is_none() && self.last_io_surface.is_none() {
            self.last = Some(self.sample.clone());
            self.showing_sample = !rt.has_game();
        }
        ui.set_gfx_original(false);
        self.labels(ui, rt);
        self.dirty = true;
        self.repaint = true;
    }
    pub(super) fn labels(&self,ui:&AppWindow,rt:&Runtime){
        let en=ui.get_is_english();
        let p=self.platform(rt);
        let o=self.draft.effective(&self.scope,p).normalize(p=="nds");
        let scope=if self.scope=="*"{if en{"Global".to_owned()}else{"全局默认".to_owned()}}else if self.scope.starts_with("game/"){if en{"This game".to_owned()}else{"当前游戏".to_owned()}}else{platforms::display_for(p)};
        let ratio=if en{["Original","Core","4:3","Stretch","Wide Fill"]}else{["原始比例","核心推荐","4:3","拉伸铺满","横屏铺满"]};
        let internal = retrobox_emulator::libretro::internal_resolution_capability(p)
            .map(|cap| cap.label_for(o.internal).to_owned());
        let sr_label = match (o.enhance.super_res, en) {
            (SuperResMode::Auto, true) => "Auto",
            (SuperResMode::Auto, false) => "智能自动",
            (SuperResMode::Off, true) => "Off",
            (SuperResMode::Off, false) => "关闭",
            (SuperResMode::PixelArt, true) => "Pixel Art",
            (SuperResMode::PixelArt, false) => "像素边缘",
            (SuperResMode::Spatial, true) => "Spatial SR",
            (SuperResMode::Spatial, false) => "空间超分",
            (SuperResMode::Quality, true) => "Quality SR",
            (SuperResMode::Quality, false) => "高画质超分",
        };
        let fg_label = match (o.enhance.frame_gen, en) {
            (FrameGenMode::Off, true) => "Off",
            (FrameGenMode::Off, false) => "关闭",
            (FrameGenMode::Fixed2x, true) => "2× Interp",
            (FrameGenMode::Fixed2x, false) => "2× 插帧",
            (FrameGenMode::MatchDisplayHz, true) => "Auto Hz",
            (FrameGenMode::MatchDisplayHz, false) => "匹配高刷",
        };
        let mut values:Vec<String>=vec![scope.into(),o.preset_label(en).into(),ratio[o.aspect as usize].into(),
            match o.zoom{0=>if en{"Fit"}else{"适应窗口"}.into(),1=>if en{"Integer"}else{"自动整数"}.into(),n=>format!("{}×",n-1)},
            match (o.linear,en){(true,true)=>"Bilinear",(true,false)=>"双线性",(false,true)=>"Nearest",_=>"最近邻"}.into(),
            format!("{}%",o.strength),
            if p=="nds"{if en{"Locked"}else{"双屏锁定"}.into()}else{format!("{} px",o.crop)},
            if let Some(label) = internal {
                let kind = match (p, en) {
                    ("psp", true) => "target", ("psp", false) => "目标",
                    (_, true) => "core", (_, false) => "核心",
                };
                format!("{label} · {kind}")
            } else if en { "Unsupported by core".to_owned() } else { "核心未提供".to_owned() },
            sr_label.into(),
            format!("{}%", o.enhance.sharpness),
            fg_label.into(),
            match (self.draft.entries.contains_key(&self.scope),en){(true,true)=>"Reset",(true,false)=>"重置此层",(false,true)=>"Default",_=>"已继承默认"}.into()];
        values.splice(11..11, o.color.labels());
        let off = if en { "Off" } else { "关闭" };
        let label = |choices: &[&str], index: u32| {
            if index == 0 {
                off.to_owned()
            } else {
                choices[(index as usize).min(choices.len() - 1)].to_owned()
            }
        };
        if p == "psp" {
            use retrobox_emulator::libretro::{PSP_AF, PSP_MSAA, PSP_UPSCALE};
            values.splice(8..8, [
                label(&PSP_AF, o.anisotropy),
                label(&PSP_UPSCALE, o.upscale),
                label(&PSP_MSAA, o.msaa),
            ]);
        } else if matches!(p, "ps2" | "psv") {
            use retrobox_emulator::libretro::PSP_AF;
            values.splice(8..8, [label(&PSP_AF, o.anisotropy)]);
        }
        let scope_platform = if p == "*" {
            String::new()
        } else {
            platforms::display_for(p)
        };
        ui.set_gfx_scope_platform(scope_platform.into());
        let model = ui.get_gfx_values();
        if model.row_count() == values.len() {
            for (index, value) in values.into_iter().enumerate() {
                if model.row_data(index).as_deref() != Some(value.as_str()) {
                    model.set_row_data(index, value.into());
                }
            }
        } else {
            ui.set_gfx_values(Rc::new(VecModel::from(values.into_iter().map(SharedString::from).collect::<Vec<_>>())).into());
        }
    }
    pub(super) fn edit(&mut self,ui:&AppWindow,rt:&Runtime,row:i32,d:i32){
        match row {
            10=>{
                self.draft=self.profiles.clone();
                self.draft_rev = self.draft_rev.wrapping_add(1);
                self.viewport_guard_key = None;
                self.detail_scope=None;
                self.scope=if rt.has_game(){game_key(rt)}else{"*".into()};
            }
            0=>{
                let mut scopes=vec!["*".to_owned()];
                if rt.has_game(){scopes.extend([rt.platform.clone(),game_key(rt)]);}
                else if let Some(detail_key) = self.detail_scope.clone() {
                    if let Some(pid) = detail_key
                        .strip_prefix("game/")
                        .and_then(|rest| rest.split('/').next())
                        .filter(|p| !p.is_empty())
                    {
                        scopes.push(pid.to_owned());
                    }
                    scopes.push(detail_key);
                }
                else{scopes.extend(PROFILES.iter().map(|p|p.id.to_owned()));}
                let i=scopes.iter().position(|p|p==&self.scope).unwrap_or_default();
                self.scope=scopes[(i as i32+d).rem_euclid(scopes.len() as i32) as usize].clone();
                self.viewport_guard_key = None;
            }
            9=>{
                self.draft.entries.remove(&self.scope);
                self.draft_rev = self.draft_rev.wrapping_add(1);
                self.viewport_guard_key = None;
            }
            1..=8 | 13..=21=>{
                let p=self.platform(rt).to_owned();
                if row == 13 && !matches!(p.as_str(), "psp" | "ps2" | "psv") { return; }
                if (14..=15).contains(&row) && p != "psp" { return; }
                if p=="nds" && matches!(row,2|7){return;}
                if row == 8 && retrobox_emulator::libretro::internal_resolution_option(&p).is_none() { return; }
                let mut o=self.draft.effective(&self.scope,&p);
                let internal_count = retrobox_emulator::libretro::internal_resolution_capability(&p)
                    .map(|cap| cap.values.len() as u32).unwrap_or(1);
                o.adjust(row,d,internal_count);
                self.draft.entries.insert(self.scope.clone(),o);
                self.draft_rev = self.draft_rev.wrapping_add(1);
                self.viewport_guard_key = None;
                if row == 8 && p != "psp" {
                    let _ = rt.set_internal_resolution(&p, o.internal);
                } else if row == 13 && matches!(p.as_str(), "ps2" | "psv") {
                    let _ = rt.set_anisotropic_filtering(&p, o.anisotropy);
                }
            }
            _=>{}
        }
        ui.set_gfx_original(false);
        self.labels(ui,rt);
        self.dirty=true;
    }

    /// 渲染用的作用域：有游戏时固定为当前游戏键，避免上一次编辑残留的作用域
    /// 把 A 游戏的覆盖层套到 B 游戏上。
    pub(super) fn render_scope(&self,rt:&Runtime)->String{
        if rt.has_game(){game_key(rt)}else{"*".to_owned()}
    }

    /// 把一帧（原始缓冲或零拷贝原生表面）发布到界面：图像 + 目标尺寸 + 采样模式。
    /// 若与当前界面已呈现实例完全相同且 Slint 仍持有有效图像，跳过重复纹理上传。

    pub(super) fn refresh_info(&mut self,ui:&AppWindow,rt:&Runtime){
        let [w,h,dw,dh,effect,strength,_,crop] = self.params;
        if w == 0 { return; }
        let en = ui.get_is_english();
        let mult = dh as f32 / h.max(1) as f32;
        let mult_s = if (mult - mult.round()).abs() < 0.05 {
            format!("{}×",mult.round() as i32)
        } else {
            format!("{mult:.2}×")
        };
        let hint = if self.hint {
            if en {" · scaled to fit"} else {" · 空间不足按适配显示"}
        } else { "" };
        let surface = self.processed.as_ref().map_or([dw, dh], |frame| frame.dims);
        let visible = [w,h].map(|v| v.saturating_sub(2 * crop).max(1));
        let back = if ui.get_gfx_original() || strength == 0 {
            ""
        } else if effect == 13 && ui.get_reduce_motion() {
            if en {" · VHS disabled by Reduce Motion"} else {" · 已减少动态效果，录像带已停用"}
        } else if graphics::effects::temporal(effect) && rt.speed() != 1 {
            if en {" · Disabled in fast-forward"} else {" · 快进时停用"}
        } else if matches!(effect,8..=10 | 13) && self.display_regions(rt,[w,h],crop).is_none() {
            if en {" · Unsupported screen layout"} else {" · 当前屏幕布局暂不支持此效果"}
        } else if effect == 0 {
            ""
        } else if matches!(effect, 6 | 7) && !graphics::effects::active(effect, strength, visible, surface) {
            if en {" · Mask needs >2×"} else {" · 点阵需超过 2×"}
        } else if self.fallback && matches!(effect, 4..=13) {
            if en {" · CPU filter"} else {" · CPU 滤镜"}
        } else if self.fallback && matches!(effect, 2 | 3) {
            if en {" · CPU fallback approximates CRT/LCD"} else {" · CPU 回退近似 CRT/LCD"}
        } else { "" };
        let backend = if rt.has_game() && self.current == game_key(rt) {
            match rt.hw_backend() {
                retrobox_emulator::runtime::core_process::HW_BACKEND_GL => "OpenGL · ",
                retrobox_emulator::runtime::core_process::HW_BACKEND_VULKAN => "Vulkan · ",
                retrobox_emulator::runtime::core_process::HW_BACKEND_METAL => "Metal · ",
                _ if rt.platform == "psp" => {
                    if en {
                        "Software (1×) · "
                    } else {
                        "软件 (1×) · "
                    }
                }
                _ if matches!(rt.platform.as_str(), "n64" | "gc" | "ps2" | "nds") => {
                    if en {
                        "Software · "
                    } else {
                        "软渲染 · "
                    }
                }
                _ => "",
            }
        } else {
            ""
        };
        let enh_badge = if let Some(t) = &self.telemetry {
            let sr = match t.active_sr_backend {
                "apple.metalfx" => "MetalFX",
                "apple.metal_pixel_art" => "Metal PixelArt",
                "apple.metal_easu" => "Metal EASU",
                "portable.wgpu" => "wgpu SR",
                "portable.cpu" => "CPU SR",
                _ => "",
            };
            let fg_backend = match t.active_fg_backend {
                "apple.mcfi" => "Metal Flow",
                "portable.wgpu" => "wgpu Flow",
                "portable.cpu" => "CPU Flow",
                _ => "FG",
            };
            let fg = if t.effective_fg != FrameGenMode::Off && t.interp_factor >= 2 {
                format!(" · {}× {fg_backend} ({:.0}Hz)", t.interp_factor, t.display_max_hz)
            } else if t.fg_throttled {
                if en {
                    " · FG Throttled".to_owned()
                } else {
                    " · 插帧高负载降档".to_owned()
                }
            } else {
                String::new()
            };
            let thermal = if t.thermal_tier != EnhanceTier::Full && !t.fg_throttled {
                if en { " · Thermal Adapt" } else { " · 热控降档" }
            } else {
                ""
            };
            if sr.is_empty() && fg.is_empty() {
                String::new()
            } else if sr.is_empty() {
                format!("{fg}{thermal}")
            } else {
                format!(" · {sr}{fg}{thermal}")
            }
        } else {
            String::new()
        };
        let group = if ui.get_gfx_index() == 1 && back.is_empty() {
            match (effect, en) {
                (1..=3, true) => " · Classic",
                (1..=3, false) => " · 经典",
                (4..=5, true) => " · Palette",
                (4..=5, false) => " · 调色",
                (6..=7, true) => " · Screen mask",
                (6..=7, false) => " · 屏幕纹理",
                (8..=10, true) => " · Analog video",
                (8..=10, false) => " · 模拟视频",
                (11..=13, true) => " · Motion",
                (11..=13, false) => " · 动态效果",
                _ => "",
            }
        } else { "" };
        let info = if en {
            format!("{backend}Source {w}×{h} · Display {mult_s}{back}{group}{enh_badge}{hint}")
        } else {
            format!("{backend}源 {w}×{h} · 显示 {mult_s}{back}{group}{enh_badge}{hint}")
        };
        if ui.get_gfx_info().as_str() != info { ui.set_gfx_info(info.into()); }
    }

    /// 每个计时器 tick（UI 线程）调用：取走新帧、轮询处理结果、投递到期插帧并刷新界面属性。
    /// 只做属性写入与队列出队，处理在线程完成（UI 线程纪律）。

    fn restore_live_core_options(&self, rt: &Runtime) {
        if !rt.has_game() {
            return;
        }
        let committed = self.profiles.effective(&game_key(rt), &rt.platform);
        if !matches!(rt.platform.as_str(), "psp" | "psv" | "wiiu" | "ps2") {
            let _ = rt.set_internal_resolution(&rt.platform, committed.internal);
        }
        if matches!(rt.platform.as_str(), "ps2" | "psv") {
            let _ = rt.set_anisotropic_filtering(&rt.platform, committed.anisotropy);
        }
    }

    pub(super) fn apply(&mut self,ui:&AppWindow,rt:&mut Runtime){
        if matches!(rt.platform.as_str(), "psp" | "psv" | "wiiu" | "ps2") && rt.has_game() {
            let key = game_key(rt);
            let before = self.profiles.effective(&key, &rt.platform);
            let after = self.draft.effective(&key, &rt.platform);
            let needs_reopen = if rt.platform == "psp" {
                (before.internal, before.anisotropy, before.upscale, before.msaa)
                    != (after.internal, after.anisotropy, after.upscale, after.msaa)
            } else {
                before.internal != after.internal
            };
            if needs_reopen {
                let label = platforms::display_for(&rt.platform);
                ui.set_toast(if ui.get_is_english() {
                    format!("Reopen the game to apply {label} settings")
                } else {
                    format!("请退出并重新打开游戏以应用 {label} 画质设置")
                }.into());
            }
        }
        rt.display_profiles = Arc::new(self.draft.clone());
        self.profiles = self.draft.clone();
        let (profiles,path) = (self.profiles.clone(),self.path.clone());
        if let Some(io) = &self.io {
            io.run(
                move || profiles.write(&path).is_ok(),
                move |ui,_,saved| if !saved {
                    show_load_error(ui,if ui.get_is_english() {
                        "Display settings write failed. Apply again."
                    } else {
                        "画面配置写入失败，请重新应用"
                    });
                },
            );
        }
        if !rt.has_game() && self.showing_sample {
            self.last = None;
            self.processed = None;
            self.software.invalidate();
            self.showing_sample = false;
            ui.set_game_frame(slint::Image::default());
        }
        self.detail_scope = None;
        ui.set_gfx_open(false);
        ui.set_gfx_original(false);
        ui.set_gfx_scope_platform("".into());
        self.dirty = true;
        self.dirty_labels = true;
    }

    /// B 取消：草稿回滚到已提交配置并关闭面板；若运行中曾试调核心内部分辨率或动态各向异性过滤，一并还原。
    pub(super) fn cancel(&mut self,ui:&AppWindow,rt:&Runtime){
        self.draft = self.profiles.clone();
        self.draft_rev = self.draft_rev.wrapping_add(1);
        self.viewport_guard_key = None;
        self.detail_scope = None;
        self.restore_live_core_options(rt);
        if !rt.has_game() && self.showing_sample {
            self.last = None;
            self.processed = None;
            self.software.invalidate();
            self.showing_sample = false;
            ui.set_game_frame(slint::Image::default());
        }
        ui.set_gfx_open(false);
        ui.set_gfx_original(false);
        ui.set_gfx_scope_platform("".into());
        self.dirty = true;
    }

    /// 全局恢复默认画质与过滤配置并异步持久化。
    pub(crate) fn reset_all(&mut self, _ui: &AppWindow, rt: &mut Runtime) {
        self.profiles = Profiles::default();
        self.draft = Profiles::default();
        self.draft_rev = self.draft_rev.wrapping_add(1);
        self.viewport_guard_key = None;
        rt.display_profiles = Arc::new(self.profiles.clone());
        self.restore_live_core_options(rt);
        let (profiles, path) = (self.profiles.clone(), self.path.clone());
        if let Some(io) = &self.io {
            io.run(
                move || profiles.write(&path).is_ok(),
                move |ui, _, saved| {
                    ui.set_toast(
                        if saved {
                            if ui.get_is_english() { "All display settings reset" } else { "已重置全部画面与着色器配置" }
                        } else if ui.get_is_english() {
                            "Failed to reset display config"
                        } else {
                            "画面配置重置写入失败"
                        }
                        .into(),
                    );
                },
            );
        }
        self.dirty = true;
        self.dirty_labels = true;
        self.repaint = true;
    }


}
