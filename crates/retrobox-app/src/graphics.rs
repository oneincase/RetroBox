//! Common display path for local software frames and the NDS worker.
//!
//! 应用层呈现胶水（阶段 D 拆分）：滤镜计算核心（Options/Profiles/viewport/
//! GPU/CPU worker 与其测试）已迁至 `retrobox_video::graphics`；本文件只保留
//! Slint 属性发布、画面设置面板回调与 UI 线程纪律下的每 tick 更新。

use retrobox_video::enhance::{
    content_class_for_platform, EnhanceTier, EnhancementTelemetry, FrameGenMode, FrameMeta,
    NativeSurfaceLease, NativeTextureHandle, ScheduledFrame, SuperResMode,
};
use retrobox_video::graphics::{
    self, EnhanceJob, EnhanceOutput, Options, Picture, Profiles,
};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::collections::VecDeque;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use ui_io::UiIo;

/// RGBA → Slint 图像（应用层转换；运行时已改交 `retrobox_video::VideoFrame`，
/// 见 runtime::tick_frame，ARC-003）。
fn image_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Image {
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    pixels.make_mut_bytes().copy_from_slice(rgba);
    Image::from_rgba8(pixels)
}
use super::*;

const EXACT_DEDUP_MAX_BYTES: usize = 1_048_576;
const MAX_HIDPI_ENHANCE_W: f32 = 2560.0;
const MAX_HIDPI_ENHANCE_H: f32 = 1600.0;

fn should_bypass_to_raw_surface(
    effect: u32,
    crop: u32,
    surface: [u32; 2],
    src: [u32; 2],
    enhance: &retrobox_video::enhance::EnhanceOptions,
) -> bool {
    let sr_inactive_or_unsharpened =
        enhance.super_res == SuperResMode::Off || enhance.sharpness == 0;
    effect == 0
        && crop == 0
        && surface == src
        && enhance.frame_gen == FrameGenMode::Off
        && sr_inactive_or_unsharpened
}

#[derive(Clone, PartialEq, Eq)]
struct RenderJobSignature {
    w: u32,
    h: u32,
    io_surface_id: u32,
    surface: [u32; 2],
    params: [u32; 8],
    enhance: retrobox_video::enhance::EnhanceOptions,
    bypass_enhance: bool,
    scope_game: String,
}

#[derive(Clone)]
struct OutputFrame {
    rgba: Arc<Vec<u8>>,
    dims: [u32; 2],
    linear: bool,
    native: Option<NativeTextureHandle>,
    lease: Option<Arc<NativeSurfaceLease>>,
}

impl OutputFrame {
    fn from_rgba(rgba: Arc<Vec<u8>>, dims: [u32; 2], linear: bool) -> Self {
        Self {
            rgba,
            dims,
            linear,
            native: None,
            lease: None,
        }
    }

    fn from_native(
        native: NativeTextureHandle,
        lease: Arc<NativeSurfaceLease>,
        dims: [u32; 2],
        linear: bool,
    ) -> Self {
        Self {
            rgba: Arc::new(Vec::new()),
            dims,
            linear,
            native: Some(native),
            lease: Some(lease),
        }
    }

    fn from_scheduled(frame: &ScheduledFrame, linear: bool) -> Self {
        Self {
            rgba: Arc::clone(&frame.rgba),
            dims: [frame.width, frame.height],
            linear,
            native: frame.native_handle,
            lease: frame.native_lease.clone(),
        }
    }
}

struct SubmittedState {
    data: Arc<Vec<u8>>,
    io_surface_id: u32,
    sig: RenderJobSignature,
}

struct PresentedState {
    rgba: Arc<Vec<u8>>,
    native: Option<NativeTextureHandle>,
    _lease: Option<Arc<NativeSurfaceLease>>,
    bw: u32,
    bh: u32,
    dw: u32,
    dh: u32,
    linear: bool,
}

enum CapturedFrame {
    Cpu(Arc<Vec<u8>>, u32, u32),
    IoSurface {
        surf_ptr: usize,
        io_surface_id: u32,
        w: u32,
        h: u32,
        lease: Option<Arc<NativeSurfaceLease>>,
    },
}

#[allow(unused_variables)]
fn resolve_captured_rgba(captured: CapturedFrame) -> Option<(Arc<Vec<u8>>, u32, u32)> {
    match captured {
        CapturedFrame::Cpu(rgba, w, h) => Some((rgba, w, h)),
        CapturedFrame::IoSurface {
            surf_ptr,
            io_surface_id,
            w,
            h,
            lease,
        } => {
            #[cfg(target_os = "macos")]
            if surf_ptr != 0 {
                if let Some(rgba) =
                    retrobox_video::enhance::macos::readback_iosurface_rgba(surf_ptr, w, h)
                {
                    drop(lease);
                    return Some((Arc::new(rgba), w, h));
                }
            }
            drop(lease);
            if io_surface_id != 0 {
                retrobox_video::metal_frontend::readback_iosurface_id_rgba(io_surface_id, w, h)
                    .map(|rgba| (Arc::new(rgba), w, h))
            } else {
                None
            }
        }
    }
}

pub struct Display {
    tx: mpsc::SyncSender<EnhanceJob>,
    rx: mpsc::Receiver<EnhanceOutput>,
    profiles: Profiles,
    draft: Profiles,
    scope: String,
    current: String,
    last: Option<Picture>,
    last_io_surface: Option<(u32, u32, u32, Option<Arc<NativeSurfaceLease>>)>,
    raw_io_slot: u32,
    last_meta: Option<FrameMeta>,
    sample: Picture,
    params: [u32; 8],
    pub(crate) generation: u64,
    dirty: bool,
    fallback: bool,
    path: PathBuf,
    io: Option<UiIo>,
    /// 已应用的最大结果代（丢弃过期帧）；processed 为最近一次处理输出。
    applied: u64,
    processed: Option<OutputFrame>,
    paced_queue: VecDeque<(Instant, OutputFrame)>,
    telemetry: Option<EnhancementTelemetry>,
    shown_original: bool,
    repaint: bool,
    hint: bool,
    last_area: [u32; 2],
    last_scale_x100: u32,
    lang: bool,
    dirty_labels: bool,
    submitted: Option<SubmittedState>,
    presented: Option<PresentedState>,
    presented_frames: u64,
    showing_sample: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DisplayPerfInfo {
    pub presented_frames: u64,
    pub render_res: String,
    pub upscale_res: String,
    pub sr_badge: String,
    pub fg_badge: String,
    pub sr_active: bool,
    pub fg_active: bool,
    pub fg_throttled: bool,
    pub interp_factor: u32,
    pub display_max_hz: f32,
    pub renderer_badge: String,
    pub thermal_throttled: bool,
}

fn game_key(rt:&Runtime)->String{
    format!("game/{}/{}/{}",rt.platform,rt.identity().as_deref().unwrap_or(""),rt.active_game_id.as_deref().unwrap_or(""))
}

// Slint layout uses logical pixels. Keep high-res native core detail (PSP/N64/GC/DC)
// up to physical display density without oversampling, and render SuperRes / retro
// shader outputs at physical Retina resolution (capped for 4K/5K displays) to avoid
// a secondary Slint bilinear upscale pass.
fn render_surface(
    src: [u32; 2],
    dst: [u32; 2],
    density: f32,
    super_res: SuperResMode,
    effect: u32,
    bypass_enhance: bool,
) -> [u32; 2] {
    let density = if density.is_finite() { density.max(1.0) } else { 1.0 };
    if density <= 1.01 {
        return dst;
    }
    let dw = dst[0].max(1) as f32;
    let dh = dst[1].max(1) as f32;
    let native_factor = density
        .min(src[0] as f32 / dw)
        .min(src[1] as f32 / dh)
        .max(1.0);
    let enhance_active = !bypass_enhance && (super_res != SuperResMode::Off || effect > 0);
    let enhance_factor = if enhance_active {
        let cap = (MAX_HIDPI_ENHANCE_W / dw).min(MAX_HIDPI_ENHANCE_H / dh);
        density.min(cap).max(1.0)
    } else {
        1.0
    };
    let factor = native_factor.max(enhance_factor);
    dst.map(|v| (v as f32 * factor).round().max(1.0) as u32)
}

impl Display{
    pub(crate) fn new()->Self{
        let (tx,rx)=graphics::spawn_enhance_worker();
        Self{
            tx,
            rx,
            profiles:Profiles::default(),
            draft:Profiles::default(),
            scope:"*".into(),
            current:String::new(),
            last:None,
            last_io_surface:None,
            raw_io_slot:0,
            last_meta:None,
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
            repaint:true,
            hint:false,
            last_area:[0,0],
            last_scale_x100:0,
            lang:false,
            dirty_labels:true,
            submitted:None,
            presented:None,
            presented_frames: 0,
            showing_sample: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn generation_for_test(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    pub(crate) fn set_test_frame(&mut self, rgba: Vec<u8>, w: u32, h: u32) {
        self.last = Some((Arc::new(rgba), w, h));
    }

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
    fn platform<'a>(&'a self,rt:&'a Runtime)->&'a str{
        if self.scope.starts_with("game/"){&rt.platform}else{&self.scope}
    }
    fn labels(&self,ui:&AppWindow,rt:&Runtime){
        let en=ui.get_is_english();
        let p=self.platform(rt);
        let o=self.draft.effective(&self.scope,p).normalize(p=="nds");
        let scope=if self.scope=="*"{if en{"Global".to_owned()}else{"全局默认".to_owned()}}else if self.scope.starts_with("game/"){if en{"This game".to_owned()}else{"当前游戏".to_owned()}}else{platforms::display_for(p)};
        let presets=if en{["Pixel","Soft","Arcade","CRT","LCD","Custom"]}else{["清晰像素","柔和平滑","街机扫描线","CRT 显像管","LCD 网格","自定义"]};
        let ratio=if en{["Original","Core","4:3","Stretch","Wide Fill"]}else{["原始比例","核心推荐","4:3","拉伸铺满","横屏铺满"]};
        let effects=if en{["Off","Scanlines","CRT","LCD"]}else{["关闭","扫描线","CRT 显像管","LCD 网格"]};
        let internal = retrobox_emulator::libretro::internal_resolution_capability(p).map(|cap| {
            let index = o.internal.saturating_sub(1) as usize % cap.labels.len();
            cap.labels[index].to_owned()
        });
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
        let mut values:Vec<String>=vec![scope.into(),presets[o.preset()].into(),ratio[o.aspect as usize].into(),
            match o.zoom{0=>if en{"Fit"}else{"适应窗口"}.into(),1=>if en{"Integer"}else{"自动整数"}.into(),n=>format!("{}×",n-1)},
            match (o.linear,en){(true,true)=>"Bilinear",(true,false)=>"双线性",(false,true)=>"Nearest",_=>"最近邻"}.into(),
            effects[o.effect as usize].into(),format!("{}%",o.strength),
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
        if p == "psp" {
            use retrobox_emulator::libretro::{PSP_AF, PSP_MSAA, PSP_UPSCALE};
            let off = if en { "Off" } else { "关闭" };
            let label = |choices: &[&str], index: u32| {
                if index == 0 { off.to_owned() } else { choices[index as usize].to_owned() }
            };
            values.splice(9..9, [
                label(&PSP_AF, o.anisotropy),
                label(&PSP_UPSCALE, o.upscale),
                label(&PSP_MSAA, o.msaa),
            ]);
        }
        ui.set_gfx_values(Rc::new(VecModel::from(values.into_iter().map(SharedString::from).collect::<Vec<_>>())).into());
    }
    fn edit(&mut self,ui:&AppWindow,rt:&Runtime,row:i32,d:i32){
        match row {
            10=>{self.draft=self.profiles.clone();self.scope=if rt.has_game(){game_key(rt)}else{"*".into()};}
            0=>{
                let mut scopes=vec!["*".to_owned()];
                if rt.has_game(){scopes.extend([rt.platform.clone(),game_key(rt)]);}
                else{scopes.extend(PROFILES.iter().map(|p|p.id.to_owned()));}
                let i=scopes.iter().position(|p|p==&self.scope).unwrap_or_default();
                self.scope=scopes[(i as i32+d).rem_euclid(scopes.len() as i32) as usize].clone();
            }
            9=>{self.draft.entries.remove(&self.scope);}
            1..=8 | 13..=18=>{
                let p=self.platform(rt).to_owned();
                if (13..=15).contains(&row) && p != "psp" { return; }
                if p=="nds" && matches!(row,2|7){return;}
                if row == 8 && retrobox_emulator::libretro::internal_resolution_option(&p).is_none() { return; }
                let mut o=self.draft.effective(&self.scope,&p);
                let internal_count = retrobox_emulator::libretro::internal_resolution_capability(&p)
                    .map(|cap| cap.values.len() as u32).unwrap_or(1);
                o.adjust(row,d,internal_count);
                self.draft.entries.insert(self.scope.clone(),o);
                if row == 8 && p != "psp" {
                    let _ = rt.set_internal_resolution(&p, o.internal);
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
    fn render_scope(&self,rt:&Runtime)->String{
        if rt.has_game(){game_key(rt)}else{"*".to_owned()}
    }

    /// 把一帧（原始缓冲或零拷贝原生表面）发布到界面：图像 + 目标尺寸 + 采样模式。
    /// 若与当前界面已呈现实例完全相同且 Slint 仍持有有效图像，跳过重复纹理上传。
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
    fn invalidate_output(&mut self) {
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

    fn submit_enhance_job(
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

    fn accept_output(&mut self, out: EnhanceOutput) {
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
        let nds = rt.platform == "nds";
        let scope = self.render_scope(rt);
        let platform = if rt.has_game() { rt.platform.as_str() } else { self.platform(rt) };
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
            scope_game: self.current.clone(),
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
    fn refresh_info(&mut self,ui:&AppWindow,rt:&Runtime){
        let [w,h,_,dh,effect,_,_,_] = self.params;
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
        let back = if self.fallback && effect >= 2 {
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
        let info = if en {
            format!("{backend}Source {w}×{h} · Display {mult_s}{enh_badge}{hint}{back}")
        } else {
            format!("{backend}源 {w}×{h} · 显示 {mult_s}{enh_badge}{hint}{back}")
        };
        if ui.get_gfx_info().as_str() != info { ui.set_gfx_info(info.into()); }
    }

    /// 每个计时器 tick（UI 线程）调用：取走新帧、轮询处理结果、投递到期插帧并刷新界面属性。
    /// 只做属性写入与队列出队，处理在线程完成（UI 线程纪律）。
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
                let nds = rt.platform == "nds";
                let scope = self.render_scope(rt);
                let platform = if rt.has_game() { rt.platform.as_str() } else { self.platform(rt) };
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
    fn apply(&mut self,ui:&AppWindow,rt:&mut Runtime){
        if matches!(rt.platform.as_str(), "psp" | "psv" | "wiiu") && rt.has_game() {
            let key = game_key(rt);
            let quality = |o: Options| (o.internal, o.anisotropy, o.upscale, o.msaa);
            if quality(self.profiles.effective(&key, &rt.platform))
                != quality(self.draft.effective(&key, &rt.platform))
            {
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
            self.showing_sample = false;
            ui.set_game_frame(slint::Image::default());
        }
        ui.set_gfx_open(false);
        ui.set_gfx_original(false);
        self.dirty = true;
        self.dirty_labels = true;
    }

    /// B 取消：草稿回滚到已提交配置并关闭面板；若运行中曾试调核心内部分辨率，一并还原。
    fn cancel(&mut self,ui:&AppWindow,rt:&Runtime){
        self.draft = self.profiles.clone();
        if rt.has_game() && !matches!(rt.platform.as_str(), "psp" | "psv" | "wiiu") {
            let committed = self.profiles.effective(&game_key(rt), &rt.platform);
            let _ = rt.set_internal_resolution(&rt.platform, committed.internal);
        }
        if !rt.has_game() && self.showing_sample {
            self.last = None;
            self.processed = None;
            self.showing_sample = false;
            ui.set_game_frame(slint::Image::default());
        }
        ui.set_gfx_open(false);
        ui.set_gfx_original(false);
        self.dirty = true;
    }

    /// 全局恢复默认画质与过滤配置并异步持久化。
    pub(crate) fn reset_all(&mut self, _ui: &AppWindow, rt: &mut Runtime) {
        self.profiles = Profiles::default();
        self.draft = Profiles::default();
        rt.display_profiles = Arc::new(self.profiles.clone());
        if rt.has_game() && !matches!(rt.platform.as_str(), "psp" | "psv" | "wiiu") {
            let committed = self.profiles.effective(&game_key(rt), &rt.platform);
            let _ = rt.set_internal_resolution(&rt.platform, committed.internal);
        }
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
    pub(crate) fn capture_frame_as_cover(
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

    pub(crate) fn encode_and_store_cover(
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

    pub(crate) fn apply_capture_cover_result(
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

/// 构建画面管线：读取本机配置（损坏时回退默认值）、注册面板回调。
pub fn bind(ui:&AppWindow,io:&UiIo,runtime:Rc<RefCell<Runtime>>,path:PathBuf)->Rc<RefCell<Display>>{
    let mut display = Display::new();
    display.path = path.clone();
    display.io = Some(io.clone());
    match std::fs::read(&path).map_err(|e| e.to_string())
        .and_then(|bytes| serde_json::from_slice::<Profiles>(&bytes).map_err(|e| e.to_string()))
    {
        Ok(profiles) => display.profiles = profiles,
        Err(error) => eprintln!("RetroBox display config unavailable, defaults in use: {error}"),
    }
    runtime.borrow_mut().display_profiles = Arc::new(display.profiles.clone());
    display.draft = display.profiles.clone();
    let display = Rc::new(RefCell::new(display));
    let ui_handle = ui.as_weak();
        ui.on_graphics({
            let (display, rt, io) = (display.clone(), runtime.clone(), io.clone());
            move |row, d| {
                let Some(ui) = ui_handle.upgrade() else { return };
                let mut gfx = display.borrow_mut();
                match row {
                    11 => gfx.apply(&ui, &mut rt.borrow_mut()),
                    12 => gfx.cancel(&ui, &rt.borrow()),
                    10 => {
                        // 首次打开且尚无画面时用内置测试卡预览（不读 ROM、不联网）
                        if gfx.last.is_none() && gfx.last_io_surface.is_none() {
                            gfx.last = Some(gfx.sample.clone());
                            gfx.showing_sample = !rt.borrow().has_game();
                        }
                        gfx.edit(&ui, &rt.borrow(), row, d);
                    }
                    _ => {
                        let _ = &io;
                        gfx.edit(&ui, &rt.borrow(), row, d);
                    }
                }
                gfx.repaint = true;
            }
        });
    display
}

#[cfg(test)]
pub(crate) fn render_for_test(data:Arc<Vec<u8>>,params:[u32;8])->Option<Vec<u8>>{
    graphics::cpu_render(&graphics::Job{data,params,generation:1})
}

#[cfg(test)]
pub(crate) fn job_for_test(data:Arc<Vec<u8>>,params:[u32;8])->EnhanceJob{
    EnhanceJob{
        data,
        io_surface_id:0,
        meta:FrameMeta::default(),
        params,
        enhance:Default::default(),
        bypass_enhance:false,
        zero_copy_present:false,
        generation:1,
    }
}


#[test]
fn psp_retina_keeps_native_detail_without_upscaling() {
    let logical = [1280,720];
    assert_eq!(render_surface([3840,2160], logical, 2., SuperResMode::Off, 0, false), [2560,1440]);
    assert_eq!(render_surface([1920,1080], logical, 2., SuperResMode::Off, 0, false), [1920,1080]);
    assert_eq!(render_surface([480,270], logical, 2., SuperResMode::Off, 0, false), logical);
    assert_eq!(render_surface([3840,2160], logical, 1., SuperResMode::Off, 0, false), logical);
}

#[test]
fn hidpi_surface_scales_super_res_and_caps_5k() {
    assert_eq!(render_surface([256, 224], [940, 720], 2.0, SuperResMode::Auto, 0, false), [1880, 1440]);
    assert_eq!(render_surface([256, 224], [1280, 720], 2.0, SuperResMode::PixelArt, 0, false), [2560, 1440]);
    // 5K 窗口上限：不再膨胀至 5120×2880
    assert_eq!(render_surface([256, 224], [2560, 1440], 2.0, SuperResMode::Auto, 0, false), [2560, 1440]);
    // 原图对比或无增强无滤镜的低分辨率内容保持逻辑尺寸
    assert_eq!(render_surface([256, 224], [940, 720], 2.0, SuperResMode::Auto, 2, true), [940, 720]);
    assert_eq!(render_surface([256, 224], [940, 720], 2.0, SuperResMode::Off, 0, false), [940, 720]);
    // 高清 3D（如 N64 4× / GC 3×）走增强/原生混合时同样保留物理 Retina 细节
    assert_eq!(render_surface([1280, 960], [960, 720], 2.0, SuperResMode::Off, 0, false), [1280, 960]);
}

#[test]
fn late_filter_output_cannot_replace_a_new_session_or_native_frame() {
    let mut display = Display::new();
    let result = |generation| EnhanceOutput {
        job: EnhanceJob { generation, ..job_for_test(Arc::new(vec![0; 4]), [1,1,1,1,0,0,0,0]) },
        frames: vec![retrobox_video::enhance::ScheduledFrame {
            alpha: 1.0,
            rgba: Arc::new(vec![0; 4]),
            width: 1,
            height: 1,
            native_handle: None,
            native_lease: None,
        }],
        telemetry: EnhancementTelemetry::default(),
        gpu: false,
    };
    display.generation = 5;
    display.invalidate_output();
    display.accept_output(result(5));
    assert!(display.processed.is_none() && !display.fallback);
    display.accept_output(result(7));
    assert!(display.processed.is_some() && display.fallback);
}

#[test]
fn interpolated_frames_schedule_into_pacing_queue_and_trigger_high_refresh() {
    let mut display = Display::new();
    let telemetry = EnhancementTelemetry {
        active_sr_backend: "apple.metalfx",
        active_fg_backend: "apple.mcfi",
        effective_sr: SuperResMode::Spatial,
        effective_fg: FrameGenMode::MatchDisplayHz,
        source_fps: 60.0,
        display_max_hz: 120.0,
        interp_factor: 2,
        ..Default::default()
    };
    display.accept_output(EnhanceOutput {
        job: EnhanceJob { generation: 1, ..job_for_test(Arc::new(vec![0; 4]), [1,1,2,2,0,0,1,0]) },
        frames: vec![
            retrobox_video::enhance::ScheduledFrame {
                alpha: 0.5,
                rgba: Arc::new(vec![10; 16]),
                width: 2,
                height: 2,
                native_handle: None,
                native_lease: None,
            },
            retrobox_video::enhance::ScheduledFrame {
                alpha: 1.0,
                rgba: Arc::new(vec![20; 16]),
                width: 2,
                height: 2,
                native_handle: None,
                native_lease: None,
            },
        ],
        telemetry: telemetry.clone(),
        gpu: true,
    });
    assert!(display.wants_high_refresh_tick());
    assert_eq!(display.desired_tick_interval_ms(), 6);
    assert_eq!(display.paced_queue.len(), 1);
    assert_eq!(display.processed.as_ref().unwrap().rgba[0], 10);

    // 重复帧返回 keep_pacing = true 时，不得清空在途 paced_queue
    let mut keep_tel = telemetry;
    keep_tel.keep_pacing = true;
    keep_tel.bypassed_duplicate = true;
    display.accept_output(EnhanceOutput {
        job: EnhanceJob { generation: 2, ..job_for_test(Arc::new(vec![0; 4]), [1,1,2,2,0,0,1,0]) },
        frames: Vec::new(),
        telemetry: keep_tel,
        gpu: true,
    });
    assert_eq!(display.paced_queue.len(), 1);
    assert_eq!(display.processed.as_ref().unwrap().rgba[0], 10);
}

#[test]
fn perf_info_distinguishes_core_and_display_render_badges() {
    let mut display = Display::new();
    display.params = [256, 224, 1280, 1120, 0, 0, 0, 0];
    let mut rt = Runtime::new(|_| Err("unused".into()));
    rt.platform = "snes".into();

    display.telemetry = Some(EnhancementTelemetry {
        active_sr_backend: "apple.metalfx",
        used_gpu: true,
        ..Default::default()
    });
    assert_eq!(display.perf_info(&rt, false).renderer_badge, "软渲染 · Metal");
    assert_eq!(display.perf_info(&rt, true).renderer_badge, "SW · Metal");

    display.telemetry = Some(EnhancementTelemetry {
        active_sr_backend: "portable.wgpu",
        used_gpu: true,
        ..Default::default()
    });
    assert_eq!(display.perf_info(&rt, false).renderer_badge, "软渲染 · wgpu");
    assert_eq!(display.perf_info(&rt, true).renderer_badge, "SW · wgpu");

    display.telemetry = Some(EnhancementTelemetry {
        active_sr_backend: "portable.cpu",
        used_gpu: false,
        ..Default::default()
    });
    assert_eq!(display.perf_info(&rt, false).renderer_badge, "软件");
    assert_eq!(display.perf_info(&rt, true).renderer_badge, "SW");
}

#[test]
fn perf_info_and_submit_track_fg_backends_backpressure_and_1x_sharpen() {
    let mut display = Display::new();
    display.params = [256, 224, 1280, 1120, 0, 0, 0, 0];
    let mut rt = Runtime::new(|_| Err("unused".into()));
    rt.platform = "snes".into();

    // SuperRes::Off + FrameGen 开启：应显示插帧后端且保持非高刷降档
    display.telemetry = Some(EnhancementTelemetry {
        active_sr_backend: "none",
        active_fg_backend: "apple.mcfi",
        effective_sr: SuperResMode::Off,
        effective_fg: FrameGenMode::MatchDisplayHz,
        interp_factor: 2,
        display_max_hz: 120.0,
        used_gpu: true,
        ..Default::default()
    });
    let info_metal = display.perf_info(&rt, true);
    assert_eq!(info_metal.fg_badge, "Metal Flow");
    assert!(info_metal.fg_active);
    assert!(!info_metal.fg_throttled);
    assert!(!info_metal.sr_active);
    assert_eq!(info_metal.renderer_badge, "SW · Metal");
    assert!(display.wants_continuous_vsync());
    assert_eq!(display.desired_tick_interval_ms(), 6);

    // wgpu 插帧高负载热降档场景
    display.telemetry = Some(EnhancementTelemetry {
        active_sr_backend: "none",
        active_fg_backend: "portable.wgpu",
        effective_sr: SuperResMode::Off,
        effective_fg: FrameGenMode::Off,
        interp_factor: 1,
        display_max_hz: 60.0,
        used_gpu: true,
        fg_throttled: true,
        ..Default::default()
    });
    let info_wgpu = display.perf_info(&rt, false);
    assert_eq!(info_wgpu.fg_badge, "wgpu Flow");
    assert!(!info_wgpu.fg_active);
    assert!(info_wgpu.fg_throttled);
    assert_eq!(info_wgpu.renderer_badge, "软渲染 · wgpu");
    assert!(!display.wants_continuous_vsync());
    assert_eq!(display.desired_tick_interval_ms(), 16);

    // 1:1 开启锐化的 SuperRes 不应被旁路（默认 Auto + sharpness=35 也不旁路）
    let mut enh = retrobox_video::enhance::EnhanceOptions::default();
    assert!(!should_bypass_to_raw_surface(0, 0, [256, 224], [256, 224], &enh));
    enh.super_res = SuperResMode::Off;
    assert!(should_bypass_to_raw_surface(0, 0, [256, 224], [256, 224], &enh));
    enh.super_res = SuperResMode::Auto;
    enh.sharpness = 50;
    assert!(!should_bypass_to_raw_surface(0, 0, [256, 224], [256, 224], &enh));
    enh.sharpness = 0;
    assert!(should_bypass_to_raw_surface(0, 0, [256, 224], [256, 224], &enh));

    // try_send 背压时必须保留 last_meta 与 dirty，并在成功后清零
    let (tx, rx) = mpsc::sync_channel(1);
    display.tx = tx;
    let sig = RenderJobSignature {
        w: 2,
        h: 2,
        io_surface_id: 0,
        surface: [2, 2],
        params: [2, 2, 2, 2, 0, 0, 0, 0],
        enhance: enh,
        bypass_enhance: false,
        scope_game: "*".into(),
    };
    let data = Arc::new(vec![0u8; 16]);
    display.generation = 10;
    display.last_meta = Some(FrameMeta { frame_seq: 42, ..Default::default() });
    // 先占满容量=1的通道
    display.submit_enhance_job(
        job_for_test(Arc::clone(&data), sig.params),
        Arc::clone(&data),
        sig.clone(),
    );
    assert!(display.last_meta.is_none());

    display.generation = 11;
    display.dirty = false;
    display.last_meta = Some(FrameMeta { frame_seq: 43, ..Default::default() });
    display.submit_enhance_job(
        EnhanceJob {
            generation: 11,
            ..job_for_test(Arc::clone(&data), sig.params)
        },
        Arc::clone(&data),
        sig.clone(),
    );
    assert!(display.dirty);
    assert_eq!(display.generation, 10);
    assert_eq!(display.last_meta.as_ref().map(|m| m.frame_seq), Some(43));

    let _ = rx.try_recv();
    display.generation = 11;
    display.submit_enhance_job(
        EnhanceJob {
            generation: 11,
            ..job_for_test(Arc::clone(&data), sig.params)
        },
        data,
        sig,
    );
    assert!(display.last_meta.is_none());
}
