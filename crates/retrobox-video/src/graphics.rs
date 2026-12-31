//! 显示管线核心（UI 无关）：画面配置模型、几何视口计算、滤镜处理任务与
//! GPU/CPU 双路渲染 worker（阶段 D 自 prototype/src/graphics.rs 切分迁入，
//! 代码逐行保留、可见性提升为库 API；Slint 呈现胶水留在应用层）。

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, sync::Arc};

pub mod color;
pub mod effects;
pub mod gpu;
pub mod regions;
pub mod spatial;
pub mod temporal;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    // Old profiles infer the unfiltered preset once, before editing sampling.
    pub pixel_preset: Option<bool>,
    pub color: color::Color,
    pub aspect:u32, pub zoom:u32, pub linear:bool, pub effect:u32, pub strength:u32, pub crop:u32, pub internal:u32,
    // PSP option indices. Old display-v1 profiles inherit PPSSPP defaults.
    pub anisotropy:u32, pub upscale:u32, pub msaa:u32,
    pub enhance: crate::enhance::EnhanceOptions,
}
impl Default for Options {
    fn default()->Self{Self{color:color::Color::default(),pixel_preset:None,aspect:0,zoom:0,linear:true,effect:0,strength:50,crop:0,internal:1,anisotropy:4,upscale:0,msaa:0,enhance:crate::enhance::EnhanceOptions::default()}}
}
impl Options {
    pub fn normalize(mut self,nds:bool)->Self{
        self.aspect=if nds{0}else{self.aspect.min(4)};
        self.zoom=self.zoom.min(7);
        self.effect=effects::known_id(self.effect);
        self.strength=self.strength.min(100);
        self.crop=if nds{0}else{self.crop.min(8)};
        self.internal=self.internal.clamp(1,8);
        self.anisotropy=self.anisotropy.min(4);
        self.upscale=self.upscale.min(4);
        self.msaa=self.msaa.min(3);
        self.enhance=self.enhance.normalize();
        self.color = self.color.normalized();
        self
    }
    pub fn preset(self)->usize {
        if self.effect == 0 {
            usize::from(!self.pixel_preset.unwrap_or(!self.linear))
        } else {
            effects::known_id(self.effect) as usize + 1
        }
    }
    pub fn preset_label(self, en: bool) -> &'static str {
        match (self.preset(), en) {
            (0, true) => "Pixel", (0, false) => "清晰像素",
            (1, true) => "Soft", (1, false) => "柔和平滑",
            _ => effects::label(self.effect, en),
        }
    }
    pub fn adjust(&mut self,row:i32,d:i32,internal_count:u32){
        let cycle=|n:u32,count:i32|(n as i32+d).rem_euclid(count) as u32;
        match row {
            1=>{
                let i=cycle(self.preset() as u32,effects::COUNT + 1);
                self.pixel_preset=Some(i==0);
                self.zoom=if i==1{0}else{1};
                self.linear=i==1||i==3;
                self.effect=i.saturating_sub(1);
                self.strength=if i==3{65}else{50};
            }
            2=>self.aspect=cycle(self.aspect,5),
            3=>self.zoom=cycle(self.zoom,8),
            4=>{
                self.pixel_preset.get_or_insert(!self.linear);
                self.linear=!self.linear;
            }
            6=>self.strength=(self.strength as i32+d*5).clamp(0,100) as u32,
            7=>self.crop=cycle(self.crop/2,5)*2,
            8 => {
                let count = internal_count.max(1);
                let cur = self.internal.saturating_sub(1).min(count - 1);
                self.internal = cycle(cur, count as i32) + 1;
            }
            13=>self.anisotropy=cycle(self.anisotropy,5),
            14=>self.upscale=cycle(self.upscale,5),
            15=>self.msaa=cycle(self.msaa,4),
            16=>self.enhance.cycle_super_res(d),
            17=>self.enhance.sharpness=(self.enhance.sharpness as i32+d*5).clamp(0,100) as u32,
            18=>self.enhance.cycle_frame_gen(d),
            19..=21=>self.color.adjust(row,d),
            _=>{}
        }
    }
}

/// 所有平台出厂均关闭滤镜，保留各自的比例、采样方式和内部倍率。
pub fn platform_default(platform:&str)->Options{
    let mut o=Options::default();
    match platform {
        // 掌机像素屏
        "gb" | "gba" | "wonderswan" | "ngp" => { o.aspect=4; o.linear=false; o.zoom=1; o.strength=55; }
        // 经典家用机 / 街机（横屏默认铺满，竖屏 TATE 保持比例）
        "nes" | "snes" | "megadrive" | "pce" | "sms" | "gg" | "segacd" | "32x"
        | "saturn" | "pcfx" | "atari2600" | "arcade" => { o.aspect=4; o.linear=false; }
        // 3D 主机/掌机：无滤镜，内部倍率 2×
        "ps1" | "psp" | "n64" | "dreamcast" | "gc" => { o.aspect=4; o.internal=2; }
        "psv" | "ps2" => { o.aspect=4; o.anisotropy=0; }
        // Wii U WIIU_VALUES[0] = "native" (1280×720) 对应 1-indexed internal = 1（与全平台统一契约对齐）
        "wiiu" => { o.aspect=4; o.internal=1; }
        "flash" | "java" => { o.aspect=4; }
        // 双屏掌机默认保持原始比例
        "3ds" | "nds" => {}
        _ => { o.aspect=4; }
    }
    o
}

#[derive(Clone,Default,Serialize,Deserialize)]
pub struct Profiles{ pub entries:BTreeMap<String,Options> }
impl Profiles {
    pub fn effective(&self,scope:&str,platform:&str)->Options{
        [scope,platform,"*"].into_iter().find_map(|key|self.entries.get(key)).copied().unwrap_or_else(||platform_default(platform)).normalize(platform=="nds")
    }
    pub fn write(&self,path:&Path)->std::io::Result<()>{
        let tmp=path.with_extension("json.tmp");
        std::fs::write(&tmp,serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp,path)
    }
}

pub fn viewport(src:[u32;2],area:[u32;2],o:Options,aspect:f32)->[u32;2]{
    let w=src[0].saturating_sub(2*o.crop).max(1) as f32;
    let h=src[1].saturating_sub(2*o.crop).max(1) as f32;
    if o.aspect==3 || (o.aspect==4 && w>h) {
        return [area[0].max(1), area[1].max(1)];
    }
    let base=match o.aspect{
        1 if aspect.is_finite() && aspect>0.=>h*aspect,
        2=>h*4./3.,
        _=>w
    };
    let fit=(area[0] as f32/base).min(area[1] as f32/h);
    let scale=match o.zoom{
        0=>fit,_ if fit<1.=>fit,1=>fit.floor(),n=>fit.floor().min((n-1) as f32)
    };
    [(base*scale).round().max(1.) as u32,(h*scale).round().max(1.) as u32]
}

#[derive(Clone)]
pub struct Job{ pub data:Arc<Vec<u8>>, pub params:[u32;8], pub generation:u64 }
#[derive(Clone)]
pub struct Output{ pub job:Job, pub pixels:Option<Vec<u8>>, pub gpu:bool }
pub type Picture=(Arc<Vec<u8>>,u32,u32);

/// 结合画质增强（Stage 1 超分 + Stage 2 插帧）与复古显示滤镜（Stage 3）的统一后台任务。
#[derive(Clone)]
pub struct EnhanceJob {
    pub regions: regions::Regions,
    pub data: Arc<Vec<u8>>,
    /// macOS 15+ 跨进程零拷贝输入 `IOSurfaceID`（非 0 时优先在工作线程 GPU 直采，0 表示使用 `data`）。
    pub io_surface_id: u32,
    pub meta: crate::enhance::FrameMeta,
    /// Pausable presentation clock, independent of core timestamps used by optical flow.
    pub display_ns: Option<u64>,
    pub params: [u32; 8], // [src_w, src_h, dst_w, dst_h, effect, strength, linear, crop]
    pub enhance: crate::enhance::EnhanceOptions,
    pub bypass_enhance: bool,
    pub zero_copy_present: bool,
    pub generation: u64,
}

impl EnhanceJob {
    /// 空闲资源释放哨兵任务：不触发输出，仅通知增强/GPU 工作线程释放中间缓冲。
    pub fn release_sentinel(generation: u64) -> Self {
        Self {
            regions: Default::default(),
            data: Arc::new(Vec::new()),
            io_surface_id: 0,
            meta: Default::default(),
            display_ns: None,
            params: [0; 8],
            enhance: Default::default(),
            bypass_enhance: true,
            zero_copy_present: false,
            generation,
        }
    }

    pub fn is_release_sentinel(&self) -> bool {
        self.params == [0; 8] && self.io_surface_id == 0 && self.data.is_empty()
    }
}

#[derive(Clone)]
pub struct EnhanceOutput {
    pub job: EnhanceJob,
    pub frames: Vec<crate::enhance::ScheduledFrame>,
    pub telemetry: crate::enhance::EnhancementTelemetry,
    pub gpu: bool,
}

/// 裁剪 RGBA8 缓冲的对称边距，返回可见区像素与尺寸。
pub fn crop_rgba_bytes(data: &Arc<Vec<u8>>, w: u32, h: u32, crop: u32) -> (Arc<Vec<u8>>, u32, u32) {
    if crop == 0 || w <= 2 * crop || h <= 2 * crop || data.len() != w as usize * h as usize * 4 {
        return (Arc::clone(data), w, h);
    }
    let vw = w - 2 * crop;
    let vh = h - 2 * crop;
    let mut out = vec![0u8; vw as usize * vh as usize * 4];
    for row in 0..vh as usize {
        let src_start = ((row + crop as usize) * w as usize + crop as usize) * 4;
        let dst_start = row * vw as usize * 4;
        out[dst_start..dst_start + vw as usize * 4]
            .copy_from_slice(&data[src_start..src_start + vw as usize * 4]);
    }
    (Arc::new(out), vw, vh)
}

#[inline]
fn smoothstep_scalar(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Stage 3 复古显示掩膜（在超分与插帧之后执行，确保扫描线/LCD 网格保持锐利静止且不干扰光流）。
pub fn apply_retro_mask_in_place(
    rgba: &mut [u8],
    vis_w: u32,
    vis_h: u32,
    dst_w: u32,
    dst_h: u32,
    effect: u32,
    strength: u32,
) {
    if effect == 0 || strength == 0 || vis_w == 0 || vis_h == 0 || dst_w == 0 || dst_h == 0 {
        return;
    }
    let (dw, dh) = (dst_w as usize, dst_h as usize);
    if rgba.len() < dw * dh * 4 {
        return;
    }
    if effects::spatial(effect) {
        spatial::apply(&mut rgba[..dw * dh * 4], [vis_w, vis_h], [dst_w, dst_h], effect, strength);
        return;
    }
    if matches!(effect, 4..=7) {
        effects::apply(&mut rgba[..dw * dh * 4], [vis_w, vis_h], [dst_w, dst_h], effect, strength);
        return;
    }
    let scale_x = dst_w as f32 / vis_w as f32;
    let scale_y = dst_h as f32 / vis_h as f32;
    let amount = strength.min(100) as f32 * 0.01 * smoothstep_scalar(1.0, 2.0, scale_y);
    if amount <= 0.0001 {
        return;
    }
    let inv_dw = 1.0 / dst_w as f32;
    let inv_dh = 1.0 / dst_h as f32;

    if effect == 1 {
        for y in 0..dh {
            let xy_y = (y as f32 + 0.5) * inv_dh * vis_h as f32;
            let fract_y = xy_y - xy_y.floor();
            let f = 1.0 - amount * smoothstep_scalar(0.48, 1.0, fract_y);
            if f >= 0.9999 {
                continue;
            }
            let row = &mut rgba[y * dw * 4..(y + 1) * dw * 4];
            for px in row.chunks_exact_mut(4) {
                px[0] = (f32::from(px[0]) * f).round().clamp(0.0, 255.0) as u8;
                px[1] = (f32::from(px[1]) * f).round().clamp(0.0, 255.0) as u8;
                px[2] = (f32::from(px[2]) * f).round().clamp(0.0, 255.0) as u8;
            }
        }
    } else if effect == 2 {
        // 周期为 3 的孔径格栅：0.5 + 0.5 * cos(2π/3 * (x - k)) 在同相为 1.0、异相为 0.25，
        // 预计算为常量避免内层像素循环逐像素算 3 次 cos。
        let mask_other = 1.0 - 0.15 * amount;
        let corner_scale = 0.45 * amount;
        let duv_x_sq: Vec<f32> = (0..dw)
            .map(|x| {
                let d = (x as f32 + 0.5) * inv_dw - 0.5;
                d * d
            })
            .collect();
        for y in 0..dh {
            let uv_y = (y as f32 + 0.5) * inv_dh;
            let xy_y = uv_y * vis_h as f32;
            let beam = 0.5 + 0.5 * (6.283_185_3_f32 * xy_y).cos();
            let duv_y = uv_y - 0.5;
            let row_base = 1.0 - amount * (0.55 * beam + 0.45 * duv_y * duv_y);
            let row = &mut rgba[y * dw * 4..(y + 1) * dw * 4];
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let base_factor = row_base - corner_scale * duv_x_sq[x];
                let other_factor = base_factor * mask_other;
                let phase = x % 3;
                let f0 = if phase == 0 { base_factor } else { other_factor };
                let f1 = if phase == 1 { base_factor } else { other_factor };
                let f2 = if phase == 2 { base_factor } else { other_factor };
                px[0] = (f32::from(px[0]) * f0).round().clamp(0.0, 255.0) as u8;
                px[1] = (f32::from(px[1]) * f1).round().clamp(0.0, 255.0) as u8;
                px[2] = (f32::from(px[2]) * f2).round().clamp(0.0, 255.0) as u8;
            }
        }
    } else if effect == 3 {
        let scale_gate = smoothstep_scalar(1.5, 3.0, scale_x.min(scale_y));
        if scale_gate <= 0.0001 {
            return;
        }
        let gated_amount = amount * scale_gate;
        let edge_x: Vec<f32> = (0..dw)
            .map(|x| {
                let xy_x = (x as f32 + 0.5) * inv_dw * vis_w as f32;
                let fract_x = xy_x - xy_x.floor();
                (fract_x * 2.0 - 1.0).abs()
            })
            .collect();
        for y in 0..dh {
            let xy_y = (y as f32 + 0.5) * inv_dh * vis_h as f32;
            let fract_y = xy_y - xy_y.floor();
            let edge_y = (fract_y * 2.0 - 1.0).abs();
            let row = &mut rgba[y * dw * 4..(y + 1) * dw * 4];
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let f = 1.0 - gated_amount * smoothstep_scalar(0.55, 1.0, edge_x[x].max(edge_y));
                if f < 0.9999 {
                    px[0] = (f32::from(px[0]) * f).round().clamp(0.0, 255.0) as u8;
                    px[1] = (f32::from(px[1]) * f).round().clamp(0.0, 255.0) as u8;
                    px[2] = (f32::from(px[2]) * f).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

struct RetroMaskCache {
    regions: regions::Regions,
    src_rgba: Arc<Vec<u8>>,
    vw: u32,
    vh: u32,
    dst_w: u32,
    dst_h: u32,
    effect: u32,
    strength: u32,
    masked_rgba: Arc<Vec<u8>>,
}

/// 启动含超分/插帧编排的增强工作线程（UI 线程只做 try_send/try_recv），可选回调用于结果就绪后立即唤醒事件循环。
pub fn spawn_enhance_worker() -> (std::sync::mpsc::SyncSender<EnhanceJob>, std::sync::mpsc::Receiver<EnhanceOutput>) {
    spawn_enhance_worker_with_wakeup(None)
}

pub fn spawn_enhance_worker_with_wakeup(
    on_output: Option<Arc<dyn Fn() + Send + Sync>>,
) -> (std::sync::mpsc::SyncSender<EnhanceJob>, std::sync::mpsc::Receiver<EnhanceOutput>) {
    let (tx, jobs) = std::sync::mpsc::sync_channel::<EnhanceJob>(2);
    let (out_tx, rx) = std::sync::mpsc::sync_channel::<EnhanceOutput>(2);
    std::thread::Builder::new()
        .name("retrobox-enhance".to_owned())
        .spawn(move || {
            let mut pipeline =
                crate::enhance::EnhancementPipeline::new(crate::enhance::build_default_registry());
            let (legacy_tx, inputs) = std::sync::mpsc::sync_channel(1);
            let (results, legacy_rx) = std::sync::mpsc::sync_channel(1);
            std::thread::spawn(move || gpu::timed_worker(inputs, results));
            let mut clock = temporal::Clock::default();
            let mut history = temporal::History::default();
            let mut mask_cache: Option<RetroMaskCache> = None;
            for job in jobs {
                if job.is_release_sentinel() {
                    pipeline.release_resources();
                    mask_cache = None;
                    history = temporal::History::default();
                    let _ = legacy_tx.try_send((
                        Job {
                            data: Arc::new(Vec::new()),
                            params: [0; 8],
                            generation: job.generation,
                        },
                        temporal::DisplayParams::default(),
                    ));
                    continue;
                }
                let [sw, sh, dw, dh, effect, strength, linear, crop] = job.params;
                let effect = if job.bypass_enhance || strength == 0 || (effects::temporal(effect) && job.meta.speed_multiplier != 1) {
                    0
                } else {
                    effects::known_id(effect)
                };
                let use_baseline_only = job.io_surface_id == 0
                    && (job.bypass_enhance
                        || (job.enhance.super_res == crate::enhance::SuperResMode::Off
                            && job.enhance.frame_gen == crate::enhance::FrameGenMode::Off));
                let time = clock.next(&job, effect, use_baseline_only);
                if use_baseline_only || (effects::temporal(effect) && time.step == 0) {
                    pipeline.reset_all_history();
                }
                if use_baseline_only {
                    mask_cache = None;
                    let legacy_job = Job {
                        data: Arc::clone(&job.data),
                        params: [sw, sh, dw, dh, effect, strength, linear, crop],
                        generation: job.generation,
                    };
                    if legacy_tx.send((legacy_job, time)).is_ok() {
                        if let Ok(out) = legacy_rx.recv() {
                            if let Some(pixels) = out.pixels {
                                let frame = crate::enhance::ScheduledFrame {
                                    retro_applied_on_gpu: out.gpu && effects::active(effect, strength, [sw.saturating_sub(2 * crop), sh.saturating_sub(2 * crop)], [dw, dh]),
                                    alpha: 1.0,
                                    rgba: Arc::new(pixels),
                                    width: dw,
                                    height: dh,
                                    native_handle: None,
                                    native_lease: None,
                                };
                                let mut telemetry = crate::enhance::EnhancementTelemetry::default();
                                telemetry.used_gpu = out.gpu;
                                telemetry.retro_applied_on_gpu = frame.retro_applied_on_gpu;
                                telemetry.source_fps = job.meta.nominal_fps;
                                if out_tx
                                    .send(EnhanceOutput {
                                        job,
                                        frames: vec![frame],
                                        telemetry,
                                        gpu: out.gpu,
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                                if let Some(wake) = &on_output {
                                    wake();
                                }
                                continue;
                            }
                        }
                    }
                }

                // 若来源是 macOS 跨进程 IOSurfaceID 且无裁剪/强原图旁路，优先直转 GpuTexture 在 GPU 端消费，
                // 避免在工作线程执行任何 CPU 像素拷贝。
                let mut tried_iosurface_gpu = false;
                let (vw, vh, payload) = if job.io_surface_id != 0 && crop == 0 && !job.bypass_enhance {
                    let surf_ptr = crate::metal_frontend::lookup_iosurface_id_retained(job.io_surface_id);
                    if surf_ptr != 0 {
                        tried_iosurface_gpu = true;
                        #[cfg(target_os = "macos")]
                        let native_lease_guard = Some(Arc::new(unsafe {
                            crate::enhance::NativeSurfaceLease::new(
                                surf_ptr,
                                crate::enhance::macos::release_iosurface_ptr_raw,
                            )
                        }));
                        #[cfg(not(target_os = "macos"))]
                        let native_lease_guard: Option<Arc<crate::enhance::NativeSurfaceLease>> = None;
                        (
                            sw,
                            sh,
                            crate::enhance::FramePayload::GpuTexture {
                                handle: crate::enhance::NativeTextureHandle::AppleMetal {
                                    mtl_texture_ptr: 0,
                                    io_surface_ptr: surf_ptr,
                                },
                                width: sw,
                                height: sh,
                                layout: crate::enhance::PixelLayout::Bgra8Unorm,
                                sync: crate::enhance::SyncContract::default(),
                                lease: native_lease_guard,
                            },
                        )
                    } else {
                        let Some(readback) = crate::metal_frontend::readback_iosurface_id_rgba(
                            job.io_surface_id,
                            sw,
                            sh,
                        ) else {
                            continue;
                        };
                        let (cropped, cvw, cvh) = crop_rgba_bytes(&Arc::new(readback), sw, sh, crop);
                        let p = crate::enhance::FramePayload::from_rgba(cropped, cvw, cvh);
                        (cvw, cvh, p)
                    }
                } else if job.io_surface_id != 0 {
                    let Some(readback) = crate::metal_frontend::readback_iosurface_id_rgba(
                        job.io_surface_id,
                        sw,
                        sh,
                    ) else {
                        continue;
                    };
                    let (cropped, cvw, cvh) = crop_rgba_bytes(&Arc::new(readback), sw, sh, crop);
                    let p = crate::enhance::FramePayload::from_rgba(cropped, cvw, cvh);
                    (cvw, cvh, p)
                } else {
                    let (cropped, cvw, cvh) = crop_rgba_bytes(&job.data, sw, sh, crop);
                    let p = crate::enhance::FramePayload::from_rgba(cropped, cvw, cvh);
                    (cvw, cvh, p)
                };
                let mut meta = job.meta.clone();
                meta.crop_px = 0;
                let retro = crate::enhance::RetroFilterSpec {
                    effect,
                    strength: if job.bypass_enhance { 0 } else { strength },
                    vis_width: vw,
                    vis_height: vh,
                    time,
                };
                let mut result = pipeline.process_frame_with_options(
                    &payload,
                    &meta,
                    [dw, dh],
                    job.enhance,
                    job.bypass_enhance,
                    retro,
                    job.zero_copy_present,
                );
                if result.frames.is_empty() && tried_iosurface_gpu {
                    if let Some(rgba) = crate::metal_frontend::readback_iosurface_id_rgba(
                        job.io_surface_id,
                        sw,
                        sh,
                    ) {
                        let (cropped, cvw, cvh) = crop_rgba_bytes(&Arc::new(rgba), sw, sh, crop);
                        let fallback_payload = crate::enhance::FramePayload::from_rgba(cropped, cvw, cvh);
                        result = pipeline.process_frame_with_options(
                            &fallback_payload,
                            &meta,
                            [dw, dh],
                            job.enhance,
                            job.bypass_enhance,
                            retro,
                            job.zero_copy_present,
                        );
                    }
                }
                drop(payload);
                if effects::temporal(effect) {
                    mask_cache = None;
                    let mut start = 0.0;
                    for frame in &mut result.frames {
                        if !frame.retro_applied_on_gpu && !frame.rgba.is_empty() {
                            history.apply(Arc::make_mut(&mut frame.rgba).as_mut_slice(), frame.width, effect,
                                strength, time.segment(start,frame.alpha));
                        } else {
                            history = temporal::History::default();
                        }
                        start = frame.alpha;
                    }
                } else if effect > 0 && result.frames.iter().any(|f| !f.retro_applied_on_gpu) {
                    let can_reuse_cache = result.telemetry.bypassed_duplicate
                        && result.frames.len() == 1
                        && !result.frames[0].rgba.is_empty()
                        && mask_cache.as_ref().is_some_and(|c| {
                            Arc::ptr_eq(&c.src_rgba, &result.frames[0].rgba)
                                && c.vw == vw
                                && c.vh == vh
                                && c.dst_w == result.frames[0].width
                                && c.dst_h == result.frames[0].height
                                && c.regions == job.regions
                                && c.effect == effect
                                && c.strength == strength
                        });
                    if can_reuse_cache {
                        if let Some(cache) = &mask_cache {
                            result.frames[0].rgba = Arc::clone(&cache.masked_rgba);
                        }
                    } else {
                        let single_frame = result.frames.len() == 1;
                        for frame in &mut result.frames {
                            if frame.retro_applied_on_gpu || frame.rgba.is_empty()
                                || !effects::active(effect, strength, [vw, vh], [frame.width, frame.height])
                            {
                                continue;
                            }
                            if single_frame {
                                let src_ref = Arc::clone(&frame.rgba);
                                let mut buf = (*frame.rgba).clone();
                                if effects::spatial(effect) {
                                    spatial::apply_regions(&mut buf,[vw,vh],[frame.width,frame.height],effect,strength,job.regions);
                                } else {
                                    apply_retro_mask_in_place(
                                        &mut buf,
                                        vw,
                                        vh,
                                        frame.width,
                                        frame.height,
                                        effect,
                                        strength,
                                    );
                                }
                                let masked = Arc::new(buf);
                                frame.rgba = Arc::clone(&masked);
                                mask_cache = Some(RetroMaskCache {
                                    regions: job.regions,
                                    src_rgba: src_ref,
                                    vw,
                                    vh,
                                    dst_w: frame.width,
                                    dst_h: frame.height,
                                    effect,
                                    strength,
                                    masked_rgba: masked,
                                });
                            } else {
                                let buf = Arc::make_mut(&mut frame.rgba);
                                if effects::spatial(effect) {
                                    spatial::apply_regions(buf,[vw,vh],[frame.width,frame.height],effect,strength,job.regions);
                                } else {
                                    apply_retro_mask_in_place(
                                        buf,
                                        vw,
                                        vh,
                                        frame.width,
                                        frame.height,
                                        effect,
                                        strength,
                                    );
                                }
                            }
                        }
                    }
                } else {
                    mask_cache = None;
                }
                let gpu = result.telemetry.used_gpu;
                if out_tx
                    .send(EnhanceOutput {
                        job,
                        frames: result.frames,
                        telemetry: result.telemetry,
                        gpu,
                    })
                    .is_err()
                {
                    break;
                }
                if let Some(wake) = &on_output {
                    wake();
                }
            }
        })
        .expect("spawn retrobox-enhance thread");
    (tx, rx)
}

/// 内置测试卡（不读 ROM、不联网），供画面设置面板预览。
pub fn test_card()->Picture{
    // A stepped mountain skyline, water reflections and pixel-width test stripes.
    let mut p=Vec::new();
    for y in 0i32..144 {
        for x in 0i32..192 {
            let horizon=92;
            let mut c=if y<horizon{[32+y,44+y/3,104+y/2]}else{[17,47,91]};
            if (x-121).pow(2)+(y-59).pow(2)<31*31 && (y<60||y%5!=0){ c=[255,224-y,112]; }
            for (a,b) in [(23,43),(78,71),(168,49)]{
                if y<horizon && y>b+(x-a).abs()*2/3{c=[28,29,72];}
            }
            if y>=horizon && y%4==0{
                c=if (x-121+(y*23%17)-8).abs()<30-(y-horizon)/3{[247,140,117]}else{[58,118,165]};
            }
            if y>128 && x>11 && x<180 {
                let n=(x-12)/28;
                c=if x%2==0 || y<136 {[[235,74,105],[246,152,73],[255,225,142],[75,216,174],[76,172,255],[185,135,243]][n as usize]}else{[18,26,59]};
            }
            p.extend([c[0] as u8,c[1] as u8,c[2] as u8,255]);
        }
    }
    (Arc::new(p),192,144)
}

/// 启动滤镜处理线程（GPU 优先、CPU 同式回退），返回任务提交端与结果接收端。
/// 线程内不做 UI 等待（UI 线程纪律）；过载由调用方丢弃重发。
pub fn spawn_worker()->(std::sync::mpsc::SyncSender<Job>,std::sync::mpsc::Receiver<Output>){
    let (tx,jobs)=std::sync::mpsc::sync_channel(1);
    let (result,rx)=std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move||gpu::worker(jobs,result));
    (tx,rx)
}

/// 纯 CPU 滤镜渲染（测试与无 GPU 环境校验用；与 display.wgsl 逐项同式）。
pub fn cpu_render(job:&Job)->Option<Vec<u8>>{
    let mut pixels = gpu::cpu::render(job)?;
    if job.params[4] == 13 {
        let time = temporal::DisplayParams { regions: Default::default(), step: 0, phase: job.generation.wrapping_mul(16_667) as u32 };
        temporal::History::default().apply(&mut pixels, job.params[2], 13, job.params[5], time);
    }
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_matches_plan_geometry_cases() {
        // 计划 §1 示例：256×384 的 NDS 双屏帧在 1100×850 可用区域内，自动整数 = 2× → 512×768
        assert_eq!(viewport([256,384],[1100,850],Options{zoom:1,..Default::default()},0.),[512,768]);
        // 适应窗口（默认）：256×240 → 1000×620 内容区
        assert_eq!(viewport([256,240],[1000,620],Options::default(),0.),[661,620]);
        // 竖屏街机（已转正 240×256）：按高度适配
        assert_eq!(viewport([240,256],[1000,620],Options::default(),0.),[581,620]);
        // 固定 3×（zoom=4）放不下：临时降到 2×，保留偏好
        assert_eq!(viewport([256,240],[1000,620],Options{zoom:4,..Default::default()},0.),[512,480]);
        // 固定 1×（zoom=2）
        assert_eq!(viewport([256,240],[1000,620],Options{zoom:2,..Default::default()},0.),[256,240]);
        // 空间不足：自动整数改用等比缩小（计划 §4.2）
        assert_eq!(viewport([256,240],[100,620],Options{zoom:1,..Default::default()},0.),[100,94]);
        // 4:3 校正：非方形像素，按高度整数对齐
        assert_eq!(viewport([256,240],[1000,620],Options{aspect:2,..Default::default()},0.),[827,620]);
        // 核心推荐：aspect 由核心报告（含旋转取倒数），这里 1.5
        assert_eq!(viewport([256,240],[1000,620],Options{aspect:1,..Default::default()},1.5),[930,620]);
        // 裁剪缩小可见区域后仍按可用区适配
        assert_eq!(viewport([256,240],[1000,620],Options{crop:4,..Default::default()},0.),[663,620]);
        // 1920×1080 与 Retina 2×（逻辑像素换算后）常规档位不越界
        for area in [[1280,720],[1920,1080],[2560,1350]] {
            for zoom in 0..8u32 {
                let [w,h] = viewport([256,240],area,Options{zoom,..Default::default()},0.);
                assert!(w <= area[0] && h <= area[1], "zoom {zoom} 在 {area:?} 越界 {w}×{h}");
                assert!(w >= 1 && h >= 1);
            }
        }
    }

    #[test]
    fn options_lock_nds_and_cycle_rows() {
        // NDS 双屏锁定：原始比例 + 不裁剪（保证下屏触摸映射精确到一个原生像素）
        let o = Options{aspect:2,crop:8,..Default::default()}.normalize(true);
        assert_eq!((o.aspect,o.crop),(0,0));
        assert_eq!(Options{effect:9,strength:255,zoom:99,..Default::default()}.normalize(false).strength,100);
        let mut o = Options::default();
        o.adjust(3,-1,8); // 倍率循环（0=适应 → 7）
        assert_eq!(o.zoom,7);
        o.adjust(3,1,8);
        assert_eq!(o.zoom,0);
        o.adjust(2,1,8);
        assert_eq!(o.aspect,1);
        o.adjust(4,1,8);
        assert!(!o.linear); // 默认双线性（柔和平滑基线），切换后为最近邻
        o.adjust(6,-2,8);
        assert_eq!(o.strength,40);
        // 预设轮转：默认（柔和平滑）→ 下一档街机扫描线（强度 50）
        let mut o = Options::default();
        assert_eq!(o.preset(),1);
        o.adjust(1,1,8);
        assert_eq!((o.zoom,o.linear,o.effect,o.strength),(1,false,1,50));
    }

    #[test]
    fn preset_is_stable_after_tuning_and_reload() {
        let mut o = Options::default();
        for _ in 0..=effects::COUNT {
            let selected = o.preset();
            for row in [2, 3, 4, 6, 7, 8] {
                o.adjust(row, 1, 8);
                assert_eq!(o.preset(), selected);
            }
            o = serde_json::from_slice(&serde_json::to_vec(&o).unwrap()).unwrap();
            assert_eq!(o.preset(), selected);
            o.adjust(1, 1, 8);
        }
        assert_eq!(o.preset(), 1);
    }

    #[test]
    fn old_psp_profiles_keep_resolution_and_safe_quality_defaults() {
        let mut o: Options = serde_json::from_str(r#"{"internal":8}"#).unwrap();
        assert_eq!((o.internal, o.anisotropy, o.upscale, o.msaa), (8,4,0,0));
        for row in [13,14,15] { o.adjust(row,1,8); }
        assert_eq!((o.anisotropy, o.upscale, o.msaa), (0,1,1));
        assert_eq!(serde_json::from_slice::<Options>(&serde_json::to_vec(&o).unwrap()).unwrap(),o);
    }

    #[test]
    fn profiles_layer_precedence_and_roundtrip() {
        let mut p = Profiles::default();
        p.entries.insert("nes".into(),Options{effect:1,..Default::default()});
        p.entries.insert("game/nes/core/h1".into(),Options{effect:2,strength:70,..Default::default()});
        // 优先级：单游戏 > 平台 > 全局默认
        assert_eq!(p.effective("game/nes/core/h1","nes").effect,2);
        assert_eq!(p.effective("game/nes/core/h2","nes").effect,1);
        // 无覆盖时关闭滤镜，显式设置仍按层级生效。
        assert_eq!(p.effective("game/gb/core/h2","gb").effect,0);
        // 版本化文件 + 临时文件原子替换 + 回读
        let dir = std::env::temp_dir().join(format!("retrobox-display-test-{}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("display-v1.json");
        p.write(&path).unwrap();
        let loaded:Profiles = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(loaded.entries.len(),2);
        assert_eq!(loaded.effective("game/nes/core/h1","nes").strength,70);
        // 损坏配置必须可被识别（bind 层回退默认值，不崩溃）
        std::fs::write(&path,b"{broken").unwrap();
        assert!(serde_json::from_slice::<Profiles>(&std::fs::read(&path).unwrap()).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn platform_default_presets_cover_handheld_console_3d() {
        use super::platform_default;
        let gb = platform_default("gb");
        assert_eq!((gb.aspect, gb.linear, gb.zoom, gb.effect), (4, false, 1, 0));
        let nes = platform_default("nes");
        assert_eq!((nes.aspect, nes.linear, nes.effect), (4, false, 0));
        let ps1 = platform_default("ps1");
        assert_eq!((ps1.aspect, ps1.internal, ps1.effect), (4, 2, 0));
        assert_eq!(platform_default("3ds"), Options::default());
        assert_eq!(platform_default("nds"), Options::default());
        assert_eq!(platform_default("psp").anisotropy, 4);
        assert_eq!(platform_default("ps2").anisotropy, 0);
        assert_eq!(platform_default("psv").anisotropy, 0);
        assert_eq!(platform_default("flash").aspect, 4);
        // effective 在无任何覆盖时落平台默认
        let p = Profiles::default();
        assert_eq!(p.effective("game/gb/x/y", "gb").effect, 0);
        assert_eq!(p.effective("game/nes/x/y", "nes").aspect, 4);
    }

    #[test]
    fn viewport_supports_stretch_and_landscape_wide_fill() {
        // aspect = 3: 强制拉伸铺满任何画面
        let stretch = Options { aspect: 3, zoom: 1, ..Default::default() };
        assert_eq!(viewport([256, 240], [1280, 720], stretch, 0.), [1280, 720]);
        assert_eq!(viewport([400, 480], [1280, 720], stretch, 0.), [1280, 720]);
        // aspect = 4 (横屏铺满): 横屏画面铺满，竖屏画面(如竖屏街机/3DS/NDS)保持比例
        let wide_fit = Options { aspect: 4, zoom: 0, ..Default::default() };
        assert_eq!(viewport([256, 240], [1280, 720], wide_fit, 0.), [1280, 720]);
        assert_eq!(viewport([480, 272], [1280, 720], wide_fit, 0.), [1280, 720]);
        // 竖屏街机 240x256 -> 不拉伸，按比例 fit
        assert_eq!(viewport([240, 256], [1280, 720], wide_fit, 0.), [675, 720]);
        // 3DS 400x480 -> w <= h 保持比例不拉伸
        assert_eq!(viewport([400, 480], [1280, 720], wide_fit, 0.), [600, 720]);
        // 开启整数缩放时，竖屏仍按整数倍放大而不拉伸
        let wide_int = Options { aspect: 4, zoom: 1, ..Default::default() };
        assert_eq!(viewport([480, 272], [1280, 720], wide_int, 0.), [1280, 720]);
        assert_eq!(viewport([400, 480], [1280, 720], wide_int, 0.), [400, 480]);
    }

    #[test]
    fn crt_mask_matches_reference_grille_and_worker_caches_duplicate_mask() {
        let mut fast = vec![200u8; 16 * 16 * 4];
        apply_retro_mask_in_place(&mut fast, 8, 8, 16, 16, 2, 65);
        // 第 0 列同相红通道未受孔径格栅压暗，绿/蓝通道受孔径格栅压暗
        assert!(fast[0] >= fast[1] && fast[1] == fast[2]);
        // 第 1 列绿通道为同相通道
        assert!(fast[5] >= fast[4] && fast[4] == fast[6]);

        let (tx, rx) = spawn_enhance_worker();
        let src = Arc::new(vec![180u8; 16 * 16 * 4]);
        let mut enhance = crate::enhance::EnhanceOptions::default();
        enhance.frame_gen = crate::enhance::FrameGenMode::MatchDisplayHz;
        enhance.super_res = crate::enhance::SuperResMode::PixelArt;
        let job1 = EnhanceJob {
            data: Arc::clone(&src),
            io_surface_id: 0,
            regions: Default::default(),
            display_ns: None,
            meta: crate::enhance::FrameMeta {
                frame_seq: 1,
                reset_epoch: 1,
                pts_ns: 0,
                nominal_fps: 60.0,
                ..Default::default()
            },
            params: [16, 16, 32, 32, 2, 65, 0, 0],
            enhance,
            bypass_enhance: false,
            zero_copy_present: false,
            generation: 1,
        };
        tx.send(job1).unwrap();
        let out1 = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();

        let job2 = EnhanceJob {
            data: Arc::clone(&src),
            io_surface_id: 0,
            regions: Default::default(),
            display_ns: None,
            meta: crate::enhance::FrameMeta {
                frame_seq: 2,
                reset_epoch: 1,
                pts_ns: 16_666_667,
                nominal_fps: 60.0,
                ..Default::default()
            },
            params: [16, 16, 32, 32, 2, 65, 0, 0],
            enhance,
            bypass_enhance: false,
            zero_copy_present: false,
            generation: 2,
        };
        tx.send(job2).unwrap();
        let out2 = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(out2.telemetry.bypassed_duplicate);
        assert_eq!(out1.telemetry.retro_applied_on_gpu, out2.telemetry.retro_applied_on_gpu);
        assert!(Arc::ptr_eq(&out1.frames[0].rgba, &out2.frames[0].rgba));
    }
}
