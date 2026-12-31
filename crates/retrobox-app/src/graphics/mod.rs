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
    self, regions::Regions, EnhanceJob, EnhanceOutput, Picture, Profiles,
};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::collections::VecDeque;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use ui_io::UiIo;

pub(crate) mod color_gl;
mod display_color;
mod presenter;
mod profile;


/// RGBA → Slint 图像（应用层转换；运行时已改交 `retrobox_video::VideoFrame`，
/// 见 runtime::tick_frame，ARC-003）。
pub(super) fn image_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Image {
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    pixels.make_mut_bytes().copy_from_slice(rgba);
    Image::from_rgba8(pixels)
}
use super::*;

const EXACT_DEDUP_MAX_BYTES: usize = 1_048_576;
const MAX_ENHANCE_EDGE: f32 = 8192.0;

pub(super) fn should_bypass_to_raw_surface(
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
pub(super) struct RenderJobSignature {
    regions: Regions,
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
pub(super) struct OutputFrame {
    generated: bool,
    rgba: Arc<Vec<u8>>,
    dims: [u32; 2],
    linear: bool,
    native: Option<NativeTextureHandle>,
    lease: Option<Arc<NativeSurfaceLease>>,
}

impl OutputFrame {
    pub(super) fn from_rgba(rgba: Arc<Vec<u8>>, dims: [u32; 2], linear: bool) -> Self {
        Self {
            generated: false,
            rgba,
            dims,
            linear,
            native: None,
            lease: None,
        }
    }

    pub(super) fn from_native(
        native: NativeTextureHandle,
        lease: Arc<NativeSurfaceLease>,
        dims: [u32; 2],
        linear: bool,
    ) -> Self {
        Self {
            generated: false,
            rgba: Arc::new(Vec::new()),
            dims,
            linear,
            native: Some(native),
            lease: Some(lease),
        }
    }

    pub(super) fn from_scheduled(frame: &ScheduledFrame, linear: bool) -> Self {
        Self {
            generated: frame.alpha < 1.0,
            rgba: Arc::clone(&frame.rgba),
            dims: [frame.width, frame.height],
            linear,
            native: frame.native_handle,
            lease: frame.native_lease.clone(),
        }
    }
}

pub(super) struct SubmittedState {
    data: Arc<Vec<u8>>,
    io_surface_id: u32,
    sig: RenderJobSignature,
}

pub(super) struct PresentedState {
    rgba: Arc<Vec<u8>>,
    native: Option<NativeTextureHandle>,
    _lease: Option<Arc<NativeSurfaceLease>>,
    bw: u32,
    bh: u32,
    dw: u32,
    dh: u32,
    linear: bool,
}

pub(super) enum CapturedFrame {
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
pub(super) fn resolve_captured_rgba(captured: CapturedFrame) -> Option<(Arc<Vec<u8>>, u32, u32)> {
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


pub(super) struct ViewportGuardKey {
    editing: bool,
    scope: String,
    platform: String,
    draft_rev: u64,
    aspect_bits: u32,
    area: [u32; 2],
    src_dims: [u32; 2],
}

pub struct Display {
    color: display_color::Management,
    software: display_color::Software,
    pub(super) tx: mpsc::SyncSender<EnhanceJob>,
    pub(super) rx: mpsc::Receiver<EnhanceOutput>,
    pub(super) profiles: Profiles,
    pub(super) draft: Profiles,
    pub(super) scope: String,
    pub(super) detail_scope: Option<String>,
    pub(super) current: String,
    pub(super) last: Option<Picture>,
    pub(super) last_io_surface: Option<(u32, u32, u32, Option<Arc<NativeSurfaceLease>>)>,
    pub(super) raw_io_slot: u32,
    pub(super) last_meta: Option<FrameMeta>,
    pub(super) skipped_dup_frames: u32,
    pub(super) sample: Picture,
    pub(super) params: [u32; 8],
    pub(crate) generation: u64,
    pub(super) dirty: bool,
    pub(super) fallback: bool,
    pub(super) path: PathBuf,
    pub(super) io: Option<UiIo>,
    /// 已应用的最大结果代（丢弃过期帧）；processed 为最近一次处理输出。
    pub(super) applied: u64,
    pub(super) processed: Option<OutputFrame>,
    pub(super) paced_queue: VecDeque<(Instant, OutputFrame)>,
    pub(super) telemetry: Option<EnhancementTelemetry>,
    pub(super) shown_original: bool,
    pub(super) display_time: Duration,
    pub(super) last_play_tick: Option<Instant>,
    pub(super) last_effect_time: Duration,
    pub(super) reduce_motion: bool,
    pub(super) curve: Option<(u32, u32, u32, u32, Regions, [u32;2])>,
    pub(super) repaint: bool,
    pub(super) hint: bool,
    pub(super) last_area: [u32; 2],
    pub(super) last_scale_x100: u32,
    pub(super) lang: bool,
    pub(super) dirty_labels: bool,
    pub(super) submitted: Option<SubmittedState>,
    pub(super) presented: Option<PresentedState>,
    pub(super) draft_rev: u64,
    pub(super) viewport_guard_key: Option<ViewportGuardKey>,
    pub(super) direct_frames: u64,
    pub(super) presented_frames: u64,
    pub(super) last_present_at: Option<Instant>,
    pub(super) showing_sample: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DisplayPerfInfo {
    pub direct_frames: u64,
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

pub(super) fn game_key(rt:&Runtime)->String{
    format!("game/{}/{}/{}",rt.platform,rt.identity().as_deref().unwrap_or(""),rt.active_game_id.as_deref().unwrap_or(""))
}

// Slint layout uses logical pixels. Keep high-res native core detail (PSP/N64/GC/DC)
// up to physical display density without oversampling, and render SuperRes / retro
// shader outputs at physical Retina resolution (bounded by the Metal texture limit) to avoid
// a secondary Slint bilinear upscale pass.
pub(super) fn render_surface(
    src: [u32; 2],
    dst: [u32; 2],
    density: f32,
    super_res: SuperResMode,
    effect: u32,
    bypass_enhance: bool,
) -> [u32; 2] {
    let density = if density.is_finite() { density.max(1.0) } else { 1.0 };

    let dw = dst[0].max(1) as f32;
    let dh = dst[1].max(1) as f32;
    let native_factor = density
        .min(src[0] as f32 / dw)
        .min(src[1] as f32 / dh)
        .max(1.0);
    let enhance_active = !bypass_enhance && (super_res != SuperResMode::Off || effect > 0);
    let factor = if enhance_active { density } else { native_factor };
    let factor = factor.min(MAX_ENHANCE_EDGE / dw.max(dh));
    dst.map(|v| (v as f32 * factor).round().max(1.0) as u32)
}


pub fn bind(ui:&AppWindow,io:&UiIo,runtime:Rc<RefCell<Runtime>>,path:PathBuf)->Rc<RefCell<Display>>{
    let weak_wake = ui.as_weak();
    let wake_pending = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wake_flag = Arc::clone(&wake_pending);
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if !wake_flag.swap(true, std::sync::atomic::Ordering::AcqRel) {
            let flag = Arc::clone(&wake_flag);
            let _ = weak_wake.upgrade_in_event_loop(move |ui| {
                flag.store(false, std::sync::atomic::Ordering::Release);
                ui.invoke_flush_display();
            });
        }
    });
    let mut display = Display::new_with_wakeup(Some(wake));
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

#[doc(hidden)]
#[allow(dead_code)]
pub fn render_for_test(data: Arc<Vec<u8>>, params: [u32; 8]) -> Option<Vec<u8>> {
    graphics::cpu_render(&graphics::Job {
        data,
        params,
        generation: 1,
    })
}

#[cfg(test)]
pub(crate) fn job_for_test(data:Arc<Vec<u8>>,params:[u32;8])->EnhanceJob{
    EnhanceJob{
        regions: Regions::default(),
        data,
        io_surface_id:0,
        meta:FrameMeta::default(),
        display_ns:None,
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
fn hidpi_surface_tracks_physical_viewport_and_preserves_aspect() {
    assert_eq!(render_surface([256, 224], [940, 720], 2.0, SuperResMode::Auto, 0, false), [1880, 1440]);
    assert_eq!(render_surface([256, 224], [1280, 720], 2.0, SuperResMode::PixelArt, 0, false), [2560, 1440]);
    assert_eq!(render_surface([1920, 1080], [1728, 972], 2.0, SuperResMode::Auto, 0, false), [3456, 1944]);
    assert_eq!(render_surface([1920, 1080], [2304, 1296], 1.5, SuperResMode::Auto, 0, false), [3456, 1944]);
    assert_eq!(render_surface([1920, 1080], [5120, 2880], 2.0, SuperResMode::Auto, 0, false), [8192, 4608]);
    assert_eq!(render_surface([256, 224], [2560, 1440], 2.0, SuperResMode::Auto, 0, false), [5120, 2880]);
    assert_eq!(render_surface([1920, 1080], [10240, 5760], 1.0, SuperResMode::Auto, 0, false), [8192, 4608]);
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
            retro_applied_on_gpu: false,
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
fn curved_display_maps_stylus_back_through_crop_and_rejects_black_corners() {
    let mut display = Display::new();
    display.curve = Some((100, 100, 80, 4, Regions::default(), [100,80]));
    assert_eq!(display.stylus_uv(0.5, 0.5), Some((0.5, 0.5)));
    assert_eq!(display.stylus_uv(0., 0.), None);
    let (u,v) = display.stylus_uv(0.75,0.5).unwrap();
    assert!((u - (4. + 0.755625 * 92.) / 100.).abs() < 1e-5);
    assert_eq!(v,0.5);
    display.shown_original = true;
    assert_eq!(display.stylus_uv(0.,0.), Some((0.,0.)));
    display.shown_original = false;
    display.invalidate_output();
    assert_eq!(display.stylus_uv(0.,0.), Some((0.,0.)));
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
                retro_applied_on_gpu: false,
                alpha: 0.5,
                rgba: Arc::new(vec![10; 16]),
                width: 2,
                height: 2,
                native_handle: None,
                native_lease: None,
            },
            retrobox_video::enhance::ScheduledFrame {
                retro_applied_on_gpu: false,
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

    // 若新一批插帧结果在上一关键帧尚差几毫秒到期时提前到达，不得直接清空丢弃前一批关键帧
    display.accept_output(EnhanceOutput {
        job: EnhanceJob { generation: 3, ..job_for_test(Arc::new(vec![0; 4]), [1,1,2,2,0,0,1,0]) },
        frames: vec![
            retrobox_video::enhance::ScheduledFrame {
                retro_applied_on_gpu: false,
                alpha: 0.5,
                rgba: Arc::new(vec![30; 16]),
                width: 2,
                height: 2,
                native_handle: None,
                native_lease: None,
            },
            retrobox_video::enhance::ScheduledFrame {
                retro_applied_on_gpu: false,
                alpha: 1.0,
                rgba: Arc::new(vec![40; 16]),
                width: 2,
                height: 2,
                native_handle: None,
                native_lease: None,
            },
        ],
        telemetry: EnhancementTelemetry {
            active_sr_backend: "apple.metalfx",
            active_fg_backend: "apple.mcfi",
            effective_sr: SuperResMode::Spatial,
            effective_fg: FrameGenMode::MatchDisplayHz,
            source_fps: 60.0,
            display_max_hz: 120.0,
            interp_factor: 2,
            ..Default::default()
        },
        gpu: true,
    });
    assert_eq!(display.paced_queue.len(), 3);
    assert_eq!(display.paced_queue[0].1.rgba[0], 20);
    assert_eq!(display.paced_queue[1].1.rgba[0], 30);
    assert_eq!(display.paced_queue[2].1.rgba[0], 40);
    assert!(display.paced_queue[1].1.generated);
    assert!(!display.paced_queue[2].1.generated);
}

#[test]
fn perf_info_distinguishes_core_and_display_render_badges() {
    let mut display = Display::new();
    display.params = [256, 224, 1280, 1120, 0, 0, 0, 0];
    let mut rt = Runtime::new_headless(|_| Err("unused".into()));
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
    let mut rt = Runtime::new_headless(|_| Err("unused".into()));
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
    assert_eq!(display.desired_tick_interval_ms(), 8);

    // 1:1 开启锐化的 SuperRes 不应被旁路（默认 Auto + sharpness=20 也不旁路）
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
        regions: Regions::default(),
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
