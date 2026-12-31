#![allow(dead_code)]

use crate::libretro::{
    CoreControllerType, CoreInputDescriptor, LibretroCore, LocalFrame, PixelFormat, PointerInput,
    VideoFrame, MAX_CONTROLLER_PORTS,
};
use retrobox_domain::netplay::SessionMode;
use retrobox_domain::platform as platforms;
use std::{collections::HashMap, path::Path, sync::{Arc, Mutex}, time::{Duration, Instant}};

mod audio;
mod input;
pub use audio::AudioOutput;
pub use input::{ConnectedPadMeta, HardwareMotionSource, InputPoller, MotionInputMode, normalize_axis_with_deadzone};

/// 把核心帧转换为 RGBA 并按 SET_ROTATION 转正，返回（像素, 宽, 高）。
/// 竖屏街机游戏（CPS1 射击等）在核心内部横躺渲染，旋转值逐帧跟随核心报告。
pub fn frame_to_rgba(frame: &VideoFrame) -> (Vec<u8>, u32, u32) {
    let mut rgba = if frame.io_surface_id != 0 && frame.pixels.is_empty() {
        retrobox_video::metal_frontend::readback_iosurface_id_rgba(
            frame.io_surface_id,
            frame.width,
            frame.height,
        )
        .unwrap_or_else(|| vec![0; frame.width as usize * frame.height as usize * 4])
    } else {
        match frame.format {
            PixelFormat::Xrgb8888 => xrgb8888_to_rgba(frame),
            PixelFormat::Rgb565 => rgb565_to_rgba(frame),
            PixelFormat::Rgba8 => frame.pixels.clone(),
        }
    };
    rotate_rgba(&mut rgba, frame.width, frame.height, frame.rotation)
}

/// 转移所有权版本的帧转换：已是 `Rgba8` 且无旋转时直接移动缓冲（0 拷贝、0 分配）。
pub fn frame_into_rgba(mut frame: VideoFrame) -> (Vec<u8>, u32, u32) {
    let mut rgba = if frame.io_surface_id != 0 && frame.pixels.is_empty() {
        retrobox_video::metal_frontend::readback_iosurface_id_rgba(
            frame.io_surface_id,
            frame.width,
            frame.height,
        )
        .unwrap_or_else(|| vec![0; frame.width as usize * frame.height as usize * 4])
    } else {
        match frame.format {
            PixelFormat::Xrgb8888 => xrgb8888_to_rgba(&frame),
            PixelFormat::Rgb565 => rgb565_to_rgba(&frame),
            PixelFormat::Rgba8 => std::mem::take(&mut frame.pixels),
        }
    };
    rotate_rgba(&mut rgba, frame.width, frame.height, frame.rotation)
}

/// 零分配单遍软件帧转换：直接写入调用方缓冲（如 SHM 槽位），仅用于未旋转（rotation == 0）帧。
pub(crate) fn convert_sw_to_rgba_into(
    pixels: &[u8],
    width: u32,
    height: u32,
    pitch: usize,
    format: PixelFormat,
    dst: &mut [u8],
) -> bool {
    let Some(need) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return false;
    };
    if need == 0 || dst.len() < need {
        return false;
    }
    match format {
        PixelFormat::Xrgb8888 => {
            xrgb8888_to_rgba_into(pixels, width, height, pitch, &mut dst[..need])
        }
        PixelFormat::Rgb565 => rgb565_to_rgba_into(pixels, width, height, pitch, &mut dst[..need]),
        PixelFormat::Rgba8 => {
            if pixels.len() < need {
                return false;
            }
            dst[..need].copy_from_slice(&pixels[..need]);
            true
        }
    }
}

pub(crate) fn retain_iosurface_lease(
    surface_id: u32,
) -> Option<std::sync::Arc<retrobox_video::enhance::NativeSurfaceLease>> {
    if surface_id == 0 {
        return None;
    }
    let ptr = retrobox_video::metal_frontend::lookup_iosurface_id_retained(surface_id);
    if ptr == 0 {
        return None;
    }
    Some(std::sync::Arc::new(unsafe {
        retrobox_video::enhance::NativeSurfaceLease::new(
            ptr,
            retrobox_video::metal_frontend::release_iosurface_ptr_raw,
        )
    }))
}

/// UI 呈现通道收到的单帧输出（兼容 CPU RGBA 共享缓冲、macOS `IOSurfaceID` 与 Android `AHardwareBuffer`）。
#[derive(Debug)]
pub enum DeliveredFrame {
    Rgba(Arc<Vec<u8>>, u32, u32),
    NativeIOSurface {
        surface_id: u32,
        width: u32,
        height: u32,
        lease: Option<std::sync::Arc<retrobox_video::enhance::NativeSurfaceLease>>,
    },
    NativeAhb {
        ahb_ptr: usize,
        width: u32,
        height: u32,
        lease: std::sync::Arc<retrobox_video::enhance::NativeSurfaceLease>,
    },
}

/// 复用的帧转换目标写入，减少重采样与旋转时的临时分配。
pub fn video_frame_into_rgba_buf(frame: VideoFrame, reuse: &mut Vec<u8>) -> (Vec<u8>, u32, u32, u32) {
    let rotation = frame.rotation;
    if frame.io_surface_id == 0 && (rotation & 3) == 0 {
        match frame.format {
            PixelFormat::Xrgb8888 | PixelFormat::Rgb565 => {
                let need = frame.width as usize * frame.height as usize * 4;
                if reuse.len() != need {
                    reuse.resize(need, 0);
                }
                let ok = convert_sw_to_rgba_into(
                    &frame.pixels,
                    frame.width,
                    frame.height,
                    frame.pitch,
                    frame.format,
                    reuse,
                );
                if ok {
                    return (std::mem::take(reuse), frame.width, frame.height, rotation);
                }
            }
            PixelFormat::Rgba8 => {}
        }
    }
    let (rgba, w, h) = frame_into_rgba(frame);
    (rgba, w, h, rotation)
}

/// 将单帧 `VideoFrame` 转为已转正的 RGBA8888 缓冲，返回 `(rgba, width, height, orig_rotation)`。
pub fn video_frame_to_rgba(frame: VideoFrame) -> (Vec<u8>, u32, u32, u32) {
    let rotation = frame.rotation;
    let (rgba, w, h) = frame_into_rgba(frame);
    (rgba, w, h, rotation)
}

/// 返回已转正的帧和原始旋转值，后者用于校正显示宽高比。
pub(crate) fn deliver_local_frame(frame: LocalFrame) -> (DeliveredFrame, u32) {
    match frame {
        LocalFrame::SharedRgba { pixels, width, height, rotation, .. } if rotation & 3 == 0 => {
            (DeliveredFrame::Rgba(pixels, width, height), rotation)
        }
        LocalFrame::Owned(vf) if vf.io_surface_id != 0 => (
            DeliveredFrame::NativeIOSurface {
                surface_id: vf.io_surface_id,
                width: vf.width,
                height: vf.height,
                lease: retain_iosurface_lease(vf.io_surface_id),
            },
            vf.rotation,
        ),
        LocalFrame::NativeAhb {
            ptr,
            lease,
            width,
            height,
            rotation,
            ..
        } => (
            DeliveredFrame::NativeAhb {
                ahb_ptr: ptr,
                width,
                height,
                lease,
            },
            rotation,
        ),
        LocalFrame::SharedRgba { pixels, width, height, rotation, .. } => {
            let (rgba, w, h) = rotated_copy(&pixels, width, height, rotation);
            (DeliveredFrame::Rgba(Arc::new(rgba), w, h), rotation)
        }
        LocalFrame::Owned(vf) => {
            let rotation = vf.rotation;
            let (rgba, w, h) = frame_into_rgba(vf);
            (DeliveredFrame::Rgba(Arc::new(rgba), w, h), rotation)
        }
    }
}

fn rotate_rgba(rgba: &mut Vec<u8>, width: u32, height: u32, rotation: u32) -> (Vec<u8>, u32, u32) {
    if rotation & 3 == 0 {
        return (std::mem::take(rgba), width, height);
    }
    rotated_copy(rgba, width, height, rotation)
}

/// 从原帧直接写出旋转结果，90°/270° 采用 8×8 缓存分块转置以减少跨步缓存未命中。
fn rotated_copy(rgba: &[u8], width: u32, height: u32, rotation: u32) -> (Vec<u8>, u32, u32) {
    let (w, h) = (width as usize, height as usize);
    const TILE: usize = 8;
    match rotation & 3 {
        0 => unreachable!("unrotated frames reuse the original buffer"),
        1 => {
            // 90° CCW：新尺寸 h×w；out[W-1-x][y] = in[y][x]
            let mut output = vec![0u8; w * h * 4];
            for by in (0..h).step_by(TILE) {
                let y_end = (by + TILE).min(h);
                for bx in (0..w).step_by(TILE) {
                    let x_end = (bx + TILE).min(w);
                    for x in bx..x_end {
                        let dst_col_base = (w - 1 - x) * h;
                        for y in by..y_end {
                            let source = (y * w + x) * 4;
                            let target = (dst_col_base + y) * 4;
                            output[target..target + 4].copy_from_slice(&rgba[source..source + 4]);
                        }
                    }
                }
            }
            (output, height, width)
        }
        2 => {
            // 180°：out[H-1-y][W-1-x] = in[y][x]（按像素交换，不能按字节 reverse）
            let mut output = vec![0u8; w * h * 4];
            let total = w * h * 4;
            for (src, dst) in rgba[..total].chunks_exact(4).zip(output.chunks_exact_mut(4).rev()) {
                dst.copy_from_slice(src);
            }
            (output, width, height)
        }
        _ => {
            // 270° CCW（= 90° CW）：out[x][H-1-y] = in[y][x]
            let mut output = vec![0u8; w * h * 4];
            for by in (0..h).step_by(TILE) {
                let y_end = (by + TILE).min(h);
                for bx in (0..w).step_by(TILE) {
                    let x_end = (bx + TILE).min(w);
                    for x in bx..x_end {
                        let dst_col_base = x * h;
                        for y in by..y_end {
                            let source = (y * w + x) * 4;
                            let target = (dst_col_base + (h - 1 - y)) * 4;
                            output[target..target + 4].copy_from_slice(&rgba[source..source + 4]);
                        }
                    }
                }
            }
            (output, height, width)
        }
    }
}

#[cfg(target_arch = "aarch64")]
fn xrgb8888_row_neon(source: &[u8], destination: &mut [u8]) -> usize {
    use std::arch::aarch64::{uint8x16x4_t, vdupq_n_u8, vld4q_u8, vst4q_u8};
    let n = source.len().min(destination.len()) & !63;
    if n == 0 {
        return 0;
    }
    unsafe {
        let alpha = vdupq_n_u8(255);
        let sp = source.as_ptr();
        let dp = destination.as_mut_ptr();
        let mut i = 0usize;
        while i < n {
            let v = vld4q_u8(sp.add(i));
            vst4q_u8(dp.add(i), uint8x16x4_t(v.2, v.1, v.0, alpha));
            i += 64;
        }
    }
    n
}

fn xrgb8888_to_rgba_into(
    pixels: &[u8],
    width: u32,
    height: u32,
    pitch: usize,
    output: &mut [u8],
) -> bool {
    let w = width as usize;
    let h = height as usize;
    let row_bytes = w * 4;
    if output.len() < row_bytes * h {
        return false;
    }
    for y in 0..h {
        let src_start = y * pitch;
        let Some(source) = pixels.get(src_start..src_start + row_bytes) else {
            return false;
        };
        let destination = &mut output[y * row_bytes..(y + 1) * row_bytes];
        #[cfg(target_arch = "aarch64")]
        let done = xrgb8888_row_neon(source, destination);
        #[cfg(not(target_arch = "aarch64"))]
        let done = 0usize;
        for (src, dst) in source[done..]
            .chunks_exact(4)
            .zip(destination[done..].chunks_exact_mut(4))
        {
            let px = u32::from_le_bytes([src[0], src[1], src[2], src[3]]);
            let out = (px & 0x0000_FF00)
                | ((px & 0x00FF_0000) >> 16)
                | ((px & 0x0000_00FF) << 16)
                | 0xFF00_0000;
            dst.copy_from_slice(&out.to_le_bytes());
        }
    }
    true
}

fn xrgb8888_to_rgba(frame: &VideoFrame) -> Vec<u8> {
    let mut output = vec![0u8; frame.width as usize * frame.height as usize * 4];
    let _ = xrgb8888_to_rgba_into(
        &frame.pixels,
        frame.width,
        frame.height,
        frame.pitch,
        &mut output,
    );
    output
}

#[cfg(target_arch = "aarch64")]
fn rgb565_row_neon(source: &[u8], destination: &mut [u8]) -> usize {
    use std::arch::aarch64::{
        uint8x16x4_t, vandq_u8, vdupq_n_u8, vld2q_u8, vorrq_u8, vshlq_n_u8, vshrq_n_u8, vst4q_u8,
    };
    let px = (source.len() / 2).min(destination.len() / 4) & !15;
    if px == 0 {
        return 0;
    }
    unsafe {
        let f8 = vdupq_n_u8(0xf8);
        let mask1c = vdupq_n_u8(0x1c);
        let mask03 = vdupq_n_u8(0x03);
        let mask07 = vdupq_n_u8(0x07);
        let alpha = vdupq_n_u8(255);
        let sp = source.as_ptr();
        let dp = destination.as_mut_ptr();
        let mut p = 0usize;
        while p < px {
            let v = vld2q_u8(sp.add(p * 2));
            let lo = v.0;
            let hi = v.1;
            let r = vorrq_u8(vandq_u8(hi, f8), vshrq_n_u8::<5>(hi));
            let g = vorrq_u8(
                vorrq_u8(vshlq_n_u8::<5>(hi), vandq_u8(vshrq_n_u8::<3>(lo), mask1c)),
                vandq_u8(vshrq_n_u8::<1>(hi), mask03),
            );
            let b = vorrq_u8(vshlq_n_u8::<3>(lo), vandq_u8(vshrq_n_u8::<2>(lo), mask07));
            vst4q_u8(dp.add(p * 4), uint8x16x4_t(r, g, b, alpha));
            p += 16;
        }
    }
    px
}

fn rgb565_to_rgba_into(
    pixels: &[u8],
    width: u32,
    height: u32,
    pitch: usize,
    output: &mut [u8],
) -> bool {
    let w = width as usize;
    let h = height as usize;
    let dst_row_bytes = w * 4;
    let src_row_bytes = w * 2;
    if output.len() < dst_row_bytes * h {
        return false;
    }
    for y in 0..h {
        let row = y * pitch;
        let destination = &mut output[y * dst_row_bytes..(y + 1) * dst_row_bytes];
        let src_end = (row + src_row_bytes).min(pixels.len());
        if row >= src_end {
            continue;
        }
        let source = &pixels[row..src_end];
        #[cfg(target_arch = "aarch64")]
        let done_px = rgb565_row_neon(source, destination);
        #[cfg(not(target_arch = "aarch64"))]
        let done_px = 0usize;
        for (src, dst) in source[done_px * 2..]
            .chunks_exact(2)
            .zip(destination[done_px * 4..].chunks_exact_mut(4))
        {
            // 小端 RGB565 分成两个字节，保持 8 位通道运算，便于 SIMD 并行展开。
            let lo = src[0];
            let hi = src[1];
            let r = (hi & 0xf8) | (hi >> 5);
            let g = ((hi & 7) << 5) | ((lo >> 3) & 0x1c) | ((hi >> 1) & 3);
            let b = (lo << 3) | ((lo >> 2) & 7);
            dst.copy_from_slice(&[r, g, b, 255]);
        }
    }
    true
}

fn rgb565_to_rgba(frame: &VideoFrame) -> Vec<u8> {
    let mut output = vec![0u8; frame.width as usize * frame.height as usize * 4];
    let _ = rgb565_to_rgba_into(
        &frame.pixels,
        frame.width,
        frame.height,
        frame.pitch,
        &mut output,
    );
    output
}

/// Prepare a ROM for environment-variable boot without eagerly loading large images.
fn read_launch_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(path)
        .map_err(|error| error.to_string())?
        .len();
    if size > platforms::LAZY_ROM_LIMIT {
        return Ok(Vec::new());
    }
    std::fs::read(path).map_err(|error| error.to_string())
}

#[path = "core_process.rs"]
pub mod core_process;

type SharedCore = Arc<Mutex<LibretroCore>>;

struct SimUnpauseGuard<'a>(Option<&'a crate::sim_thread::SimThread>);

impl<'a> SimUnpauseGuard<'a> {
    fn pause(sim: Option<&'a crate::sim_thread::SimThread>) -> Self {
        if let Some(sim) = sim {
            sim.set_paused(true);
        }
        Self(sim)
    }
}

impl Drop for SimUnpauseGuard<'_> {
    fn drop(&mut self) {
        if let Some(sim) = self.0 {
            sim.set_paused(false);
        }
    }
}

pub struct Runtime {
    pub display_profiles: Arc<retrobox_video::graphics::Profiles>,
    psp_identity: Option<String>,
    /// 加载后不变的 identity 缓存：`Display::update` 每 tick 都要算 game key，
    /// 之前每次 `identity()` 都去锁核心的 Mutex；sim 线程在慢帧（3DS Vulkan
    /// ~176ms/帧）里持锁时，UI 线程会被卡住（今天实测 3DS 标题画面 UI 冻结）。
    identity_cache: Option<String>,
    nominal_fps_cache: Option<f64>,
    supports_save_state_cache: bool,
    pub remote: Option<Arc<core_process::Remote>>,
    pub frame_pending: bool,
    /// 已加载的平台核心，按平台 id 缓存；首次用到该平台时惰性创建。
    pub cores: HashMap<String, std::sync::Arc<Mutex<LibretroCore>>>,
    /// 每平台当前已装载的游戏 id（unload 后移除；驻留会话保留）。
    pub loaded_games: HashMap<String, String>,
    // melonDS 的 retro_reset 也会重新装卡，重启时改用首次装卡后的内存快照。
    boot_states: HashMap<String, Vec<u8>>,
    pub active_game_id: Option<String>,
    pub platform: String,
    pub pending_picture: Option<(Arc<Vec<u8>>, u32, u32)>,
    pub pending_io_surface: Option<(
        u32,
        u32,
        u32,
        Option<std::sync::Arc<retrobox_video::enhance::NativeSurfaceLease>>,
    )>,
    pub pending_frame_meta: Option<retrobox_video::enhance::FrameMeta>,
    pub display_aspect: f32,
    pub audio: AudioOutput,
    pub input: InputPoller,
    pub loader: fn(&platforms::PlatformProfile) -> Result<LibretroCore, String>,
    /// 阶段 4：后台模拟线程（有活跃游戏时存在）。UI 线程不再同步 retro_run。
    pub sim: Option<crate::sim_thread::SimThread>,
    frame_wakeup: Option<Arc<dyn Fn() + Send + Sync>>,
    speed: u32,
    session_mode: SessionMode,
    reset_epoch: std::sync::atomic::AtomicU64,
    sync_frame_seq: u64,
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // 应用退出时也不能调用驻留核心的 retro_unload_game。
        // 先停后台模拟线程、清零音频与震动，并等待隔离子进程树完全回收。
        self.input.stop_active_rumble();
        self.audio.flush();
        if let Some(remote) = self.remote.take() {
            remote.shutdown_and_wait();
        }
        if let Some(sim) = self.sim.take() {
            sim.stop();
        }
        for (id, core) in self.cores.drain() {
            if platforms::profile_for(&id).is_some_and(|p| p.parked_unload)
                && self.loaded_games.contains_key(&id)
            {
                // 驻留核心：不解 Arc 也不 drop（保持原有 std::mem::forget 语义）。
                std::mem::forget(core);
            }
        }
    }
}

impl Runtime {
    pub fn new(loader: fn(&platforms::PlatformProfile) -> Result<LibretroCore, String>) -> Self {
        Self::with_devices(loader, AudioOutput::new(), InputPoller::new())
    }

    /// 保留运行时逻辑和音频缓冲，不打开系统声卡或注册实体手柄。
    pub fn new_headless(loader: fn(&platforms::PlatformProfile) -> Result<LibretroCore, String>) -> Self {
        Self::with_devices(loader, AudioOutput::with_device(false), InputPoller::new_headless())
    }

    fn with_devices(
        loader: fn(&platforms::PlatformProfile) -> Result<LibretroCore, String>,
        audio: AudioOutput,
        input: InputPoller,
    ) -> Self {
        Self {
            remote: None,
            frame_pending: false,
            cores: HashMap::new(),
            loaded_games: HashMap::new(),
            boot_states: HashMap::new(),
            active_game_id: None,
            platform: "nes".into(),
            display_profiles: Arc::default(),
            psp_identity: None,
            identity_cache: None,
            nominal_fps_cache: None,
            supports_save_state_cache: false,
            pending_picture: None,
            pending_io_surface: None,
            pending_frame_meta: None,
            display_aspect: 0.,
            audio,
            input,
            loader,
            sim: None,
            frame_wakeup: None,
            speed: 1,
            session_mode: SessionMode::Local,
            reset_epoch: std::sync::atomic::AtomicU64::new(1),
            sync_frame_seq: 0,
        }
    }

    pub fn set_session_mode(&mut self, mode: SessionMode) {
        let lan = mode.is_lan_match();
        self.audio.set_netplay(lan);
        self.session_mode = mode;
        if lan {
            self.speed = 1;
            self.input.set_suppress_keyboard_callback(true);
        } else {
            self.input.set_suppress_keyboard_callback(false);
        }
    }

    pub fn session_mode(&self) -> &SessionMode {
        &self.session_mode
    }

    pub fn is_lan_match(&self) -> bool {
        self.session_mode.is_lan_match()
    }

    /// 对核心 Mutex 进行有界尝试加锁：当后台模拟线程在异常 C++ 核心里死锁时，
    /// 绝不让 UI 主线程在 `.lock().unwrap()` 上永久卡死。
    fn lock_core_bounded(core: &SharedCore, timeout: Duration) -> Result<std::sync::MutexGuard<'_, LibretroCore>, String> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match core.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err("core lock poisoned".to_owned());
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    if std::time::Instant::now() >= deadline {
                        return Err("核心繁忙或无响应，已取消等待以防止界面卡死".to_owned());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
    }

    /// 递增场景/历史重置纪元（读档、切游戏、重启、多碟切换时调用，防止插帧鬼影）。
    pub fn bump_reset_epoch(&self) {
        self.reset_epoch
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn current_reset_epoch(&self) -> u64 {
        self.reset_epoch
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_speed(&mut self, speed: u32) {
        self.speed = if self.is_lan_match() {
            1
        } else {
            speed.clamp(1, 4)
        };
        if let Some(remote) = &self.remote {
            remote.set_speed(self.speed);
        }
        if let Some(sim) = &self.sim {
            sim.set_speed(self.speed);
        }
    }

    pub fn speed(&self) -> u32 {
        self.speed
    }

    pub fn sram_snapshot(&self) -> Option<Vec<u8>> {
        if self.is_lan_match() {
            return None;
        }
        if let Some(remote) = &self.remote {
            return remote.sram_snapshot();
        }
        let core = self.active_core()?;
        let guard = Self::lock_core_bounded(&core, Duration::from_millis(250)).ok()?;
        unsafe { guard.sram_snapshot() }
    }

    pub fn restore_sram(&self, data: &[u8]) -> bool {
        if self.is_lan_match() {
            return false;
        }
        if let Some(remote) = &self.remote {
            return remote.restore_sram(data);
        }
        let Some(core) = self.active_core() else {
            return false;
        };
        let Ok(guard) = Self::lock_core_bounded(&core, Duration::from_millis(250)) else {
            return false;
        };
        unsafe { guard.restore_sram(data) }
    }

    pub fn next_input(&mut self) -> (u16, Option<PointerInput>) {
        (self.input.poll(), self.input.take_pointer())
    }

    pub fn has_game(&self) -> bool {
        self.active_game_id.is_some()
    }

    pub fn platform_profile(&self) -> Option<&'static platforms::PlatformProfile> {
        platforms::profile_for(&self.platform)
    }

    fn ensure_core(&mut self, platform_id: &str) -> Result<std::sync::Arc<Mutex<LibretroCore>>, String> {
        if !self.cores.contains_key(platform_id) {
            let profile = platforms::profile_for(platform_id)
                .ok_or_else(|| format!("unsupported platform: {platform_id}"))?;
            let core = (self.loader)(profile)?;
            self.cores.insert(
                platform_id.to_owned(),
                std::sync::Arc::new(Mutex::new(core)),
            );
        }
        self.cores
            .get(platform_id)
            .cloned()
            .ok_or_else(|| "core slot missing".to_owned())
    }

    /// Capture only sendable handles. The serial IO worker performs PSP init,
    /// ROM validation and Vulkan negotiation before publishing the loaded core.
    pub fn psp_loader(&self) -> impl FnOnce(&Path, &str, Vec<u8>) -> Result<(SharedCore, String), String> + Send + 'static {
        let cached = self.cores.get("psp").cloned();
        let loader = self.loader;
        let profiles = self.display_profiles.clone();
        move |path, game_id, bytes| {
            let core = match cached {
                Some(core) => core,
                None => Arc::new(Mutex::new(loader(platforms::profile_for("psp").unwrap())?)),
            };
            let mut guard = core.lock().map_err(|_| "PSP core lock poisoned")?;
            let identity = guard.identity.clone();
            let key = format!("game/psp/{identity}/{game_id}");
            let options = profiles.effective(&key, "psp");
            unsafe { guard.load_with_display(path, bytes, options)? };
            drop(guard);
            Ok((core, identity))
        }
    }

    pub fn attach_psp(&mut self, loaded: (SharedCore, String), game_id: String) {
        let (core, identity) = loaded;
        self.psp_identity = Some(identity.clone());
        self.identity_cache = Some(identity);
        if let Ok(guard) = core.lock() {
            self.refresh_core_caps_from_guard(&guard);
        }
        self.cores.insert("psp".into(), core);
        self.loaded_games.insert("psp".into(), game_id.clone());
        self.platform = "psp".into();
        self.input.set_active_platform("psp");
        self.active_game_id = Some(game_id);
        self.bump_reset_epoch();
    }

    fn refresh_core_caps_from_guard(&mut self, guard: &LibretroCore) {
        self.identity_cache = Some(guard.identity.clone());
        self.nominal_fps_cache = guard
            .av_info()
            .map(|info| info.fps)
            .filter(|fps| *fps > 1.0 && *fps < 1000.0);
        self.supports_save_state_cache = unsafe { guard.supports_save_state() };
    }

    /// Capture only sendable state so the serial IO worker can load heavy cores
    /// (such as 3DS / PS1 / N64) off the Slint UI main thread.
    pub fn local_loader(
        &self,
    ) -> impl FnOnce(&Path, &str, String, Vec<u8>) -> Result<PreparedLocalGame, String> + Send + 'static
    {
        let cores = self.cores.clone();
        let loaded_games = self.loaded_games.clone();
        let boot_states = self.boot_states.clone();
        let loader = self.loader;
        let profiles = self.display_profiles.clone();
        move |path, platform_id, game_id, bytes| {
            prepare_local_on_slots(
                &cores,
                &loaded_games,
                &boot_states,
                loader,
                &profiles,
                path,
                platform_id,
                game_id,
                bytes,
            )
        }
    }

    pub fn attach_local(&mut self, prepared: PreparedLocalGame) {
        self.cores.insert(prepared.platform.clone(), prepared.core);
        self.identity_cache = Some(prepared.identity);
        self.nominal_fps_cache = prepared.nominal_fps;
        self.supports_save_state_cache = prepared.supports_save_state;
        if let Some(boot_state) = prepared.boot_state {
            self.boot_states.insert(prepared.platform.clone(), boot_state);
        }
        self.loaded_games
            .insert(prepared.platform.clone(), prepared.game_id.clone());
        if prepared.restore_boot_only {
            self.clear_controls();
            self.audio.flush();
        }
        self.platform = prepared.platform.clone();
        self.input.set_active_platform(prepared.platform);
        self.active_game_id = Some(prepared.game_id);
        self.bump_reset_epoch();
    }

    /// 布局改变时丢弃旧坐标和未消费的点击，保留仍按住的按键。
    pub fn cancel_touch(&mut self) {
        self.input.cancel_touch();
        if let Some(remote) = &self.remote {
            remote.cancel_touch();
        }
        if let Some(sim) = &self.sim {
            sim.cancel_touch();
        }
    }

    /// 失焦、暂停或重置时同时释放核心直通键和两条模拟路径的待采样按键。
    pub fn clear_controls(&mut self) {
        let flash_keys = self.input.drain_flash_pad_keys();
        if let Some(remote) = &self.remote {
            for key in self.input.held_keys() {
                remote.push_key_event(false, key);
            }
            for key in &flash_keys {
                remote.push_key_event(false, key);
            }
            remote.clear_ports();
        }
        if let Some(sim) = &self.sim {
            for key in &flash_keys {
                sim.send_keyboard_event(false, key);
            }
            sim.clear_ports();
        }
        self.input.clear_desktop();
    }

    /// 当前平台的默认键盘键位（基线 + 平台专属键）。
    pub fn set_keyboard_key(&mut self, key: &str, pressed: bool) {
        let cb_key = self.input.set_keyboard_key_for(&self.platform, key, pressed);
        if !self.is_lan_match() {
            if let Some(remote) = &self.remote {
                remote.push_key_event(pressed, &cb_key);
            }
        }
    }

    pub fn load_rom(
        &mut self,
        path: impl AsRef<std::path::Path>,
        platform_id: &str,
        game_id: String,
    ) -> Result<(), String> {
        let bytes = read_launch_bytes(path.as_ref())?;
        self.load_prepared(path, platform_id, game_id, bytes)
    }

    pub fn load_prepared(
        &mut self,
        path: impl AsRef<std::path::Path>,
        platform_id: &str,
        game_id: String,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        let profile = platforms::profile_for(platform_id)
            .ok_or_else(|| format!("unsupported platform: {platform_id}"))?;
        if profile.id == "psp" {
            if self.sim.is_some() {
                return Err("Stop the running game before loading PSP".into());
            }
            let loaded = self.psp_loader()(path.as_ref(), &game_id, bytes)?;
            self.attach_psp(loaded, game_id);
            return Ok(());
        }
        if self.platform == profile.id && !profile.parked_unload {
            self.active_game_id = None;
        }
        let prepared = prepare_local_on_slots(
            &self.cores,
            &self.loaded_games,
            &self.boot_states,
            self.loader,
            &self.display_profiles,
            path.as_ref(),
            platform_id,
            game_id,
            bytes,
        )?;
        self.attach_local(prepared);
        Ok(())
    }

    pub fn unload_game(&mut self) {
        self.clear_controls();
        self.input.stop_active_rumble();
        self.audio.flush();
        self.identity_cache = None;
        self.nominal_fps_cache = None;
        self.supports_save_state_cache = false;
        self.pending_picture = None;
        self.pending_io_surface = None;
        self.pending_frame_meta = None;
        self.display_aspect = 0.;
        self.bump_reset_epoch();
        if let Some(remote) = self.remote.take() {
            remote.shutdown_async();
        }
        let had_game = self.active_game_id.take().is_some();
        // 先无条件停掉后台模拟线程（含 parked_unload 核心，避免退出 NDS 等驻留核心后后台继续跑帧产音）。
        let exited_cleanly = self.sim.take().is_none_or(|sim| sim.stop());
        let parked_unload = self
            .platform_profile()
            .is_some_and(|profile| profile.parked_unload);
        if !exited_cleanly {
            self.loaded_games.remove(&self.platform);
            self.cores.remove(&self.platform);
        } else if had_game && !parked_unload {
            let timed_out = if let Some(core) = self.cores.get(&self.platform) {
                if let Ok(mut guard) = Self::lock_core_bounded(core, Duration::from_millis(120)) {
                    unsafe { guard.unload_rom() };
                    self.loaded_games.remove(&self.platform);
                    false
                } else {
                    true
                }
            } else {
                false
            };
            if timed_out {
                self.loaded_games.remove(&self.platform);
                self.cores.remove(&self.platform);
            }
        }
        self.audio.flush();
        self.set_session_mode(SessionMode::Local);
    }

    fn restore_boot(&mut self, platform: &str) -> Result<(), String> {
        let error = "核心无法恢复初始状态，请重新启动应用";
        let core = self.cores.get(platform).cloned().ok_or(error)?;
        let state = self.boot_states.get(platform).ok_or(error)?;
        let guard = Self::lock_core_bounded(&core, Duration::from_millis(250)).map_err(|_| error.to_owned())?;
        unsafe { guard.unserialize_state(state) }.map_err(|_| error.to_owned())?;
        guard.activate_video();
        self.refresh_core_caps_from_guard(&guard);
        self.bump_reset_epoch();
        Ok(())
    }

    pub fn identity(&self) -> Option<String> {
        if self.platform == "psp" && self.psp_identity.is_some() {
            return self.psp_identity.clone();
        }
        if let Some(remote) = self.remote.as_ref() {
            return Some(remote.identity.clone());
        }
        if let Some(cached) = &self.identity_cache {
            return Some(cached.clone());
        }
        self.active_core()
            .and_then(|c| c.try_lock().ok().map(|c| c.identity.clone()))
    }
    pub fn restart(&mut self) -> Result<(), String> {
        if self.is_lan_match() {
            return Err("LAN match disables single-player core restart".to_owned());
        }
        if self.has_game() {
            self.clear_controls();
            self.audio.flush();
            if self.platform_profile().is_some_and(|p| p.parked_unload) {
                let platform = self.platform.clone();
                return self.restore_boot(&platform);
            }
            if let Some(core) = self.cores.get(&self.platform) {
                let _unpause = SimUnpauseGuard::pause(self.sim.as_ref());
                let guard = Self::lock_core_bounded(core, Duration::from_millis(250))?;
                unsafe { guard.restart() };
            }
            self.bump_reset_epoch();
        }
        Ok(())
    }
    pub fn load_state(&self, bytes: &[u8]) -> Result<(), String> {
        if self.is_lan_match() {
            return Err("LAN match disables save state loading".to_owned());
        }
        let core = self
            .cores
            .get(&self.platform)
            .ok_or_else(|| "core is not configured".to_owned())?;
        let _unpause = SimUnpauseGuard::pause(self.sim.as_ref());
        let core = Self::lock_core_bounded(core, Duration::from_millis(300))?;
        let res = unsafe { core.unserialize_state(bytes) };
        drop(_unpause);
        if res.is_ok() {
            self.bump_reset_epoch();
        }
        res
    }

    pub fn serialize_state(&self) -> Result<Vec<u8>, String> {
        if self.is_lan_match() {
            return Err("LAN match disables save state serialization".to_owned());
        }
        let core = self
            .cores
            .get(&self.platform)
            .ok_or_else(|| "core is not configured".to_owned())?;
        let _unpause = SimUnpauseGuard::pause(self.sim.as_ref());
        let guard = Self::lock_core_bounded(core, Duration::from_millis(300))?;
        unsafe { guard.serialize_state() }
    }

    pub fn has_libretro_core(&self) -> bool {
        self.remote.is_some() || self.cores.contains_key(&self.platform)
    }

    pub fn core_option_entries(&self) -> Vec<crate::libretro::CoreOptionEntry> {
        if let Some(remote) = &self.remote {
            remote.cached_core_options()
        } else {
            crate::libretro::core_option_entries()
        }
    }

    pub fn set_core_option(&self, key: &str, value: &str) -> Result<(), String> {
        if self.is_lan_match() {
            return Err("LAN match forbids core option changes".to_owned());
        }
        let _ = crate::libretro::set_core_option(key, value);
        if let Some(remote) = &self.remote {
            remote.set_core_option(key, value)
        } else {
            Ok(())
        }
    }

    pub fn reset_core_options(&self) {
        if self.is_lan_match() {
            return;
        }
        crate::libretro::reset_core_options();
        if let Some(remote) = &self.remote {
            let _ = remote.reset_core_options();
        }
    }

    pub fn set_internal_resolution(&self, platform: &str, scale: u32) -> Result<bool, String> {
        if self.is_lan_match() {
            return Err("LAN match forbids internal resolution changes".to_owned());
        }
        let changed = crate::libretro::set_internal_resolution(platform, scale)?;
        if changed {
            if let Some(remote) = &self.remote {
                if let Some(cap) = crate::libretro::internal_resolution_capability(platform) {
                    remote.set_core_option(cap.key, cap.value_for(scale))?;
                }
            }
        }
        Ok(changed)
    }

    pub fn set_anisotropic_filtering(&self, platform: &str, level: u32) -> Result<bool, String> {
        if self.is_lan_match() {
            return Err("LAN match forbids anisotropic filtering changes".to_owned());
        }
        let changed = crate::libretro::set_anisotropic_filtering(platform, level)?;
        if changed {
            if let Some(remote) = &self.remote {
                if let Some(cap) = crate::libretro::anisotropy_capability(platform) {
                    remote.set_core_option(cap.key, cap.value_for(level))?;
                }
            }
        }
        Ok(changed)
    }

    fn active_core(&self) -> Option<std::sync::Arc<Mutex<LibretroCore>>> {
        self.cores.get(&self.platform).cloned()
    }

    /// 当前核心是否支持即时存档。
    pub fn supports_save_state(&self) -> bool {
        if !self.has_game() {
            return false;
        }
        if let Some(remote) = &self.remote {
            return remote.supports_save_state;
        }
        self.supports_save_state_cache
    }

    /// 当前核心是否已因 C++ 异常（如 Vulkan device lost）失效：前端应暂停并提示。
    pub fn core_lost(&self) -> bool {
        self.remote.as_ref().is_some_and(|r| r.is_core_lost()) || crate::libretro::core_lost()
    }

    pub fn take_worker_lost(&self) -> Option<String> {
        self.remote.as_ref()?.take_worker_lost()
    }

    pub fn hw_backend(&self) -> u8 {
        if let Some(remote) = &self.remote {
            return remote.hw_backend();
        }
        if crate::libretro::hw_render_is_gl() {
            core_process::HW_BACKEND_GL
        } else if crate::libretro::hw_render_is_metal() {
            core_process::HW_BACKEND_METAL
        } else if crate::libretro::hw_render_requested() {
            core_process::HW_BACKEND_VULKAN
        } else {
            core_process::HW_BACKEND_SW
        }
    }

    pub fn worker_cpu_seconds(&self) -> f64 {
        self.remote
            .as_ref()
            .map(|r| r.worker_cpu_seconds())
            .unwrap_or(0.0)
    }

    pub fn disc_status(&self) -> Option<(u32, u32)> {
        if let Some(remote) = &self.remote {
            return remote.disc_status();
        }
        crate::libretro::disc_status()
    }

    pub fn set_disc_index(&self, index: u32) -> Result<(u32, u32), String> {
        if self.is_lan_match() {
            return Err("LAN match forbids disc swaps".to_owned());
        }
        if let Some(remote) = &self.remote {
            let pair = remote.set_disc_index(index)?;
            self.bump_reset_epoch();
            return Ok(pair);
        }
        crate::libretro::set_disc_index(index)?;
        let pair = crate::libretro::disc_status().unwrap_or((index, index + 1));
        self.bump_reset_epoch();
        Ok(pair)
    }

    pub fn input_descriptors(&self) -> Vec<CoreInputDescriptor> {
        if let Some(remote) = &self.remote {
            return remote.input_descriptors();
        }
        crate::libretro::captured_input_descriptors()
    }

    pub fn controller_info(&self) -> [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS] {
        if let Some(remote) = &self.remote {
            return remote.controller_info();
        }
        crate::libretro::captured_controller_info()
    }

    pub fn sensor_active_mask(&self) -> u8 {
        if let Some(remote) = &self.remote {
            return remote.sensor_active_mask();
        }
        crate::libretro::sensor_active_mask()
    }

    /// Snapshot the target on the event loop, then wait for IPC or the local core on the worker.
    pub fn controller_port_task(&self, port: u32) -> impl FnOnce(u32) -> bool + Send + 'static {
        let isolated = self.is_lan_match();
        let remote = self.remote.clone();
        let local = self.active_core();
        move |device_id| {
            if isolated {
                return false;
            }
            if let Some(remote) = remote {
                return remote.set_controller_port_device(port, device_id);
            }
            local.is_some_and(|core| {
                Self::lock_core_bounded(&core, Duration::from_millis(250))
                    .is_ok_and(|guard| guard.set_controller_port_device(port, device_id))
            })
        }
    }

    pub fn set_controller_port_device(&self, port: u32, device_id: u32) -> bool {
        self.controller_port_task(port)(device_id)
    }

    /// 性能监控：真实模拟 tick 计数（Remote 与 SimThread 统一口径）。
    pub fn sim_tick_count(&self) -> Option<u64> {
        if let Some(remote) = &self.remote {
            if remote.is_sim_active() {
                return Some(remote.tick_count());
            }
        }
        self.sim.as_ref().map(|s| s.tick_count())
    }

    /// 性能监控：核心报告的标称帧率（av_info.fps）；使用加载时缓存，避免
    /// UI 线程每秒阻塞等待 sim 线程的 `core.lock()`。
    pub fn core_fps(&self) -> Option<f64> {
        if let Some(remote) = &self.remote {
            return remote.live_fps();
        }
        if let Some(fps) = self.nominal_fps_cache {
            return Some(fps);
        }
        let core = self.active_core()?;
        let fps = core.try_lock().ok()?.av_info()?.fps;
        (fps > 1.0 && fps < 1000.0).then_some(fps)
    }

    /// 注册新帧就绪事件循环唤醒回调，并绑定到当前及后续启动的 `SimThread` / `Remote`。
    pub fn set_frame_wakeup(&mut self, wakeup: Option<Arc<dyn Fn() + Send + Sync>>) {
        self.frame_wakeup = wakeup;
        if let Some(remote) = &self.remote {
            remote.set_frame_wakeup(self.frame_wakeup.clone());
        }
        if let Some(sim) = &self.sim {
            sim.set_frame_wakeup(self.frame_wakeup.clone());
        }
    }

    /// 阶段 4：主计时器每次进入「可游玩」状态时调用——没 sim 就起一个并恢复运行。
    pub fn ensure_sim(&mut self) {
        if !self.has_game() {
            return;
        }
        if let Some(remote) = &self.remote {
            remote.set_frame_wakeup(self.frame_wakeup.clone());
            if self.is_lan_match() {
                if !remote.is_sim_active() {
                    remote.start_sim();
                }
                return;
            }
            if !remote.is_sim_active() {
                remote.set_speed(self.speed);
                remote.start_sim();
            } else {
                remote.set_paused(false);
            }
            return;
        }
        if let Some(sim) = &self.sim {
            sim.set_frame_wakeup(self.frame_wakeup.clone());
            sim.set_paused(false);
        } else {
            self.start_sim();
        }
    }

    /// 非阻塞暂停/恢复模拟推进（用于退出确认弹窗等瞬时交互，绝不在 UI 线程 join）。
    pub fn set_sim_paused(&self, paused: bool) {
        if paused {
            self.input.stop_active_rumble();
        }
        if let Some(remote) = &self.remote {
            remote.set_paused(paused);
        }
        if let Some(sim) = &self.sim {
            sim.set_paused(paused);
        }
    }

    /// 阶段 4：启动后台模拟线程（有活跃游戏时）。已启动则不动。
    pub fn start_sim(&mut self) {
        if !self.has_game() {
            return;
        }
        if let Some(remote) = &self.remote {
            remote.set_frame_wakeup(self.frame_wakeup.clone());
            remote.set_speed(self.speed);
            remote.start_sim();
            return;
        }
        if self.sim.is_some() {
            return;
        }
        let Some(core) = self.cores.get(&self.platform).cloned() else {
            return;
        };
        let sim = crate::sim_thread::SimThread::spawn(core, FRAME_QUEUE_CAPACITY);
        sim.set_frame_wakeup(self.frame_wakeup.clone());
        sim.set_speed(self.speed);
        sim.set_paused(false);
        self.sim = Some(sim);
    }

    /// 阶段 4：停止后台模拟（有界等待或异步释放）。
    pub fn stop_sim(&mut self) {
        if let Some(remote) = &self.remote {
            remote.set_paused(true);
        }
        if let Some(sim) = self.sim.take() {
            let _ = sim.stop();
        }
    }

    fn consume_sim_frame(
        &mut self,
        frame: crate::sim_thread::SimFrame,
        nominal_fps: f32,
        reset_epoch: u64,
    ) -> Option<DeliveredFrame> {
        if !self.is_lan_match() || !self.remote.as_ref().is_some_and(|r| r.is_paused() || r.has_lan_audio()) {
            self.audio.push_for_platform(&frame.audio, frame.sample_rate, &self.platform);
        }
        if frame.width > 0 && frame.height > 0 {
            self.display_aspect = frame.aspect;
            self.pending_frame_meta = Some(retrobox_video::enhance::FrameMeta {
                frame_seq: frame.frame_seq,
                reset_epoch,
                pts_ns: frame.pts_ns,
                nominal_fps,
                speed_multiplier: frame.speed_multiplier,
                content_class: retrobox_video::enhance::content_class_for_platform(
                    &self.platform,
                    frame.width,
                    frame.height,
                ),
                aspect_ratio: frame.aspect,
                crop_px: 0,
                aux_depth: None,
                aux_motion_vectors: None,
                host_dup_frames: 0,
            });
            if frame.io_surface_id != 0 {
                let lease = frame
                    .io_surface_lease
                    .or_else(|| retain_iosurface_lease(frame.io_surface_id));
                Some(DeliveredFrame::NativeIOSurface {
                    surface_id: frame.io_surface_id,
                    width: frame.width,
                    height: frame.height,
                    lease,
                })
            } else if frame.ahb_ptr != 0 {
                frame
                    .io_surface_lease
                    .map(|lease| DeliveredFrame::NativeAhb {
                        ahb_ptr: frame.ahb_ptr,
                        width: frame.width,
                        height: frame.height,
                        lease,
                    })
            } else {
                Some(DeliveredFrame::Rgba(frame.rgba, frame.width, frame.height))
            }
        } else {
            None
        }
    }

    /// 稳定接口出口（ARC-003）：返回 RGBA 呈现帧，Slint 转换由应用层完成。
    pub fn tick_frame(&mut self) -> Result<Option<retrobox_video::VideoFrame>, String> {
        Ok(self.tick_raw()?.map(|(rgba, w, h)| retrobox_video::VideoFrame {
            width: w,
            height: h,
            rgba,
        }))
    }

    /// 兼容入口：统一返回 CPU RGBA 像素（遇到 `IOSurfaceID` 时自动按需读回）。
    pub fn tick_raw(&mut self) -> Result<Option<(Vec<u8>, u32, u32)>, String> {
        Ok(match self.tick_delivered()? {
            Some(DeliveredFrame::Rgba(rgba, w, h)) => Some((
                Arc::try_unwrap(rgba).unwrap_or_else(|shared| (*shared).clone()),
                w,
                h,
            )),
            Some(DeliveredFrame::NativeIOSurface {
                surface_id,
                width,
                height,
                ..
            }) => retrobox_video::metal_frontend::readback_iosurface_id_rgba(
                surface_id, width, height,
            )
            .map(|rgba| (rgba, width, height)),
            Some(DeliveredFrame::NativeAhb { .. }) => None,
            None => None,
        })
    }

    /// 在 `LanMatch` 下采样标准化 10 字节输入（若浮层打开、失焦或抑制控制则返回全中立输入）。
    pub fn sample_netplay_local_ports(
        &mut self,
        suppress_controls: bool,
    ) -> [retrobox_domain::netplay::NetplayPortInput; retrobox_domain::netplay::NETPLAY_PORTS]
    {
        if suppress_controls {
            [retrobox_domain::netplay::NetplayPortInput::default();
                retrobox_domain::netplay::NETPLAY_PORTS]
        } else {
            self.input.netplay_port_inputs(&self.platform)
        }
    }

    fn drain_remote_frames(&mut self, remote: &core_process::Remote) -> Option<DeliveredFrame> {
        let lan_match = self.is_lan_match();
        if !remote.has_lan_audio() {
            if lan_match && remote.is_paused() {
                self.audio.flush();
                remote.set_pacing_offset_ns(0);
            } else {
                remote.set_pacing_offset_ns(self.audio.pacing_offset_ns());
            }
        }
        let mut picture = None;
        let nominal_fps = self.core_fps().unwrap_or(60.0) as f32;
        let reset_epoch = self.current_reset_epoch();
        while let Some(frame) = remote.try_frame() {
            if let Some(pic) = self.consume_sim_frame(frame, nominal_fps, reset_epoch) {
                picture = Some(pic);
            }
        }
        picture
    }

    fn drain_sim_frames(&mut self, sim: &crate::sim_thread::SimThread) -> Option<DeliveredFrame> {
        sim.set_pacing_offset_ns(self.audio.pacing_offset_ns());
        let mut picture = None;
        let nominal_fps = self.core_fps().unwrap_or(60.0) as f32;
        let reset_epoch = self.current_reset_epoch();
        while let Some(frame) = sim.try_frame() {
            if let Some(pic) = self.consume_sim_frame(frame, nominal_fps, reset_epoch) {
                picture = Some(pic);
            }
        }
        picture
    }

    /// 仅排空后台模拟队列中已就绪的帧（由 `frame_wakeup` 驱动，避免轮询抖动）。
    pub fn drain_delivered(&mut self) -> Option<DeliveredFrame> {
        if !self.has_game() {
            return None;
        }
        if let Some(remote) = self.remote.clone() {
            if remote.is_sim_active() {
                return self.drain_remote_frames(&remote);
            }
        }
        if let Some(sim) = self.sim.take() {
            let picture = self.drain_sim_frames(&sim);
            self.sim = Some(sim);
            return picture;
        }
        None
    }

    /// 阶段 4：UI 线程的每 tick 入口（零拷贝 `IOSurfaceID` 或 RGBA 缓冲）。
    ///
    /// 无论远程隔离进程还是后台模拟线程：只把输入送进去，非阻塞取回最新帧——
    /// **UI 主线程绝不调 retro_run、绝不阻塞 IPC、绝不等 GPU**。
    pub fn tick_delivered(&mut self) -> Result<Option<DeliveredFrame>, String> {
        if !self.has_game() {
            return Ok(None);
        }
        let lan_match = self.is_lan_match();
        let ports = self.input.poll_ports(&self.platform);
        let flash_key_events = if self.platform == "flash" && !lan_match {
            self.input.sync_flash_pad_keys()
        } else {
            Vec::new()
        };
        let point = if lan_match {
            None
        } else {
            self.input.take_pointer()
        };
        if let Some(remote) = self.remote.clone() {
            if remote.is_sim_active() {
                if !lan_match {
                    for (down, key) in &flash_key_events {
                        remote.push_key_event(*down, key);
                    }
                    remote.send_inputs(&ports, point);
                    if remote.sensor_active_mask() != 0 {
                        let sensors = self.input.step_motion();
                        remote.set_sensors(&sensors);
                    }
                }
                let picture = self.drain_remote_frames(&remote);
                self.input.set_port_rumbles(remote.port_rumbles());
                return Ok(picture);
            }
        }
        if let Some(sim) = self.sim.take() {
            for (down, key) in &flash_key_events {
                sim.send_keyboard_event(*down, key);
            }
            sim.send_inputs(ports, point);
            if crate::libretro::sensor_active_mask() != 0 {
                let sensors = self.input.step_motion();
                sim.send_sensors(sensors);
            }
            let picture = self.drain_sim_frames(&sim);
            self.sim = Some(sim);
            self.input
                .set_port_rumbles(crate::libretro::port_rumble_states());
            return Ok(picture);
        }
        let Some(core) = self.active_core() else {
            return Ok(None);
        };
        if crate::libretro::sensor_active_mask() != 0 {
            let sensors = self.input.step_motion();
            if let Ok(guard) = core.try_lock() {
                guard.set_sensors(&sensors);
            }
        }
        let core = core.lock().unwrap();
        core.set_inputs(&ports);
        core.set_pointer(point);
        let (frame, audio) = unsafe { core.run_local_frame() };
        self.input
            .set_port_rumbles(crate::libretro::port_rumble_states());
        // 音频采样率来自核心报告的 av_info，缺失时回退到平台档案常量
        let rate = core
            .av_info()
            .map(|info| info.sample_rate)
            .filter(|rate| *rate >= 4000.0)
            .unwrap_or_else(|| {
                self.platform_profile()
                    .map(|profile| profile.fallback_sample_rate)
                    .unwrap_or(44100.0)
            });
        let aspect = core.av_info().map_or(0., |info| info.aspect_ratio);
        let nominal_fps = core
            .av_info()
            .map(|info| info.fps)
            .filter(|fps| *fps > 1.0 && *fps < 1000.0)
            .unwrap_or(60.0) as f32;
        self.audio.push_for_platform(&audio.samples, rate, &self.platform);
        let reset_epoch = self.current_reset_epoch();
        Ok(frame.map(|frame| {
            let (width, height) = match &frame {
                LocalFrame::Owned(vf) => (vf.width, vf.height),
                LocalFrame::SharedRgba { width, height, .. }
                | LocalFrame::NativeAhb { width, height, .. } => (*width, *height),
            };
            let (delivered, rotation) = deliver_local_frame(frame);
            self.display_aspect = if rotation % 2 == 1 && aspect > 0. { 1. / aspect } else { aspect };
            self.sync_frame_seq = self.sync_frame_seq.wrapping_add(1);
            let pts_ns = ((self.sync_frame_seq as f64) * (1_000_000_000.0 / f64::from(nominal_fps))) as u64;
            self.pending_frame_meta = Some(retrobox_video::enhance::FrameMeta {
                frame_seq: self.sync_frame_seq,
                reset_epoch,
                pts_ns,
                nominal_fps,
                speed_multiplier: self.speed,
                content_class: retrobox_video::enhance::content_class_for_platform(
                    &self.platform,
                    width,
                    height,
                ),
                aspect_ratio: self.display_aspect,
                crop_px: 0,
                aux_depth: None,
                aux_motion_vectors: None,
                host_dup_frames: 0,
            });
            delivered
        }))
    }
}

/// 阶段 4：frame queue 的容量（帧）。
const FRAME_QUEUE_CAPACITY: usize = 3;

/// Off-thread local core load result consumed by `Runtime::attach_local`.
pub struct PreparedLocalGame {
    platform: String,
    game_id: String,
    core: SharedCore,
    pub identity: String,
    nominal_fps: Option<f64>,
    supports_save_state: bool,
    boot_state: Option<Vec<u8>>,
    restore_boot_only: bool,
}

impl PreparedLocalGame {
    pub fn unserialize_state(&self, bytes: &[u8]) -> Result<(), String> {
        let guard = self.core.lock().map_err(|_| "core lock poisoned".to_owned())?;
        unsafe { guard.unserialize_state(bytes) }
    }

    pub fn restore_sram(&self, data: &[u8]) -> bool {
        let Ok(guard) = self.core.lock() else {
            return false;
        };
        unsafe { guard.restore_sram(data) }
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_local_on_slots(
    cores: &HashMap<String, SharedCore>,
    loaded_games: &HashMap<String, String>,
    boot_states: &HashMap<String, Vec<u8>>,
    loader: fn(&platforms::PlatformProfile) -> Result<LibretroCore, String>,
    profiles: &retrobox_video::graphics::Profiles,
    path_ref: &Path,
    platform_id: &str,
    game_id: String,
    bytes: Vec<u8>,
) -> Result<PreparedLocalGame, String> {
    let profile = platforms::profile_for(platform_id)
        .ok_or_else(|| format!("unsupported platform: {platform_id}"))?;
    let extracted = if crate::libretro::zip_needs_extraction(platform_id, path_ref) {
        crate::libretro::extract_zip_disc(path_ref).ok()
    } else {
        None
    };
    let path = extracted.as_deref().unwrap_or(path_ref);
    // 已装卡状态随核心保留，切换平台、拒绝换卡都不能丢失它。
    if profile.parked_unload {
        if let Some(loaded) = loaded_games.get(profile.id) {
            if loaded != &game_id {
                return Err(format!(
                    "{} 核心限制：更换游戏前请完全退出应用后重新启动。",
                    profile.display_name
                ));
            }
            let error = "核心无法恢复初始状态，请重新启动应用";
            let core = cores.get(profile.id).cloned().ok_or(error)?;
            let state = boot_states.get(profile.id).ok_or(error)?;
            let guard = core.lock().map_err(|_| error.to_owned())?;
            unsafe { guard.unserialize_state(state) }.map_err(|_| error.to_owned())?;
            guard.activate_video();
            let identity = guard.identity.clone();
            let nominal_fps = guard
                .av_info()
                .map(|info| info.fps)
                .filter(|fps| *fps > 1.0 && *fps < 1000.0);
            let supports_save_state = unsafe { guard.supports_save_state() };
            drop(guard);
            return Ok(PreparedLocalGame {
                platform: profile.id.to_owned(),
                game_id,
                core,
                identity,
                nominal_fps,
                supports_save_state,
                boot_state: None,
                restore_boot_only: true,
            });
        }
    }
    let core = match cores.get(profile.id).cloned() {
        Some(existing) => existing,
        None => Arc::new(Mutex::new(loader(profile)?)),
    };
    let launch_opts = {
        let prefix = format!("game/{}/", profile.id);
        let suffix = format!("/{game_id}");
        profiles
            .entries
            .iter()
            .find(|(k, _)| k.starts_with(&prefix) && k.ends_with(&suffix))
            .map(|(_, o)| o.normalize(profile.id == "nds"))
            .unwrap_or_else(|| profiles.effective(profile.id, profile.id))
    };
    unsafe { core.lock().unwrap().load_prepared_with_display(path, bytes, launch_opts)? };
    let (identity, nominal_fps, supports_save_state) = {
        let guard = core.lock().map_err(|_| "core lock poisoned".to_owned())?;
        (
            guard.identity.clone(),
            guard
                .av_info()
                .map(|info| info.fps)
                .filter(|fps| *fps > 1.0 && *fps < 1000.0),
            unsafe { guard.supports_save_state() },
        )
    };
    let key = format!("game/{}/{}/{}", profile.id, identity, game_id);
    let options = profiles.effective(&key, profile.id);
    let _ = crate::libretro::set_internal_resolution(profile.id, options.internal);
    let _ = crate::libretro::set_anisotropic_filtering(profile.id, options.anisotropy);
    let boot_state = if profile.parked_unload {
        unsafe { core.lock().unwrap().serialize_state() }.ok()
    } else {
        None
    };
    Ok(PreparedLocalGame {
        platform: profile.id.to_owned(),
        game_id,
        core,
        identity,
        nominal_fps,
        supports_save_state,
        boot_state,
        restore_boot_only: false,
    })
}

#[cfg(test)]
mod desktop_tests {
    use super::*;

    #[test]
    fn large_environment_boot_uses_path_loading() {
        let path = std::env::temp_dir().join(format!(
            "retrobox-large-boot-{}",
            std::process::id()
        ));
        let file = std::fs::File::create(&path).expect("create sparse ROM");
        file.set_len(platforms::LAZY_ROM_LIMIT + 1)
            .expect("size sparse ROM");

        let bytes = read_launch_bytes(&path).expect("prepare launch ROM");
        assert!(bytes.is_empty(), "large boot must not read the whole ROM");

        std::fs::remove_file(path).expect("remove sparse ROM");
    }

}

#[test]
fn rotates_rgba_counter_clockwise_per_rotation_value() {
    // 2×2 图：[A B / C D]，每像素 4 字节
    let pixel = |index: u8| [index, 0, 0, 255];
    let rgba: Vec<u8> = [1u8, 2, 3, 4].iter().flat_map(|p| pixel(*p)).collect();
    let (w, h) = (2u32, 2u32);

    // 90° CCW：[B D / A C]
    let (out, nw, nh) = rotate_rgba(&mut rgba.clone(), w, h, 1);
    assert_eq!((nw, nh), (2, 2));
    let at = |buf: &[u8], row: usize, col: usize| buf[(row * 2 + col) * 4];
    assert_eq!(at(&out, 0, 0), 2);
    assert_eq!(at(&out, 0, 1), 4);
    assert_eq!(at(&out, 1, 0), 1);
    assert_eq!(at(&out, 1, 1), 3);

    // 180°：[D C / B A]
    let (out, _, _) = rotate_rgba(&mut rgba.clone(), w, h, 2);
    assert_eq!(at(&out, 0, 0), 4);
    assert_eq!(at(&out, 1, 1), 1);

    // 270° CCW（=90° CW）：[C A / D B]
    let (out, nw, nh) = rotate_rgba(&mut rgba.clone(), w, h, 3);
    assert_eq!((nw, nh), (2, 2));
    assert_eq!(at(&out, 0, 0), 3);
    assert_eq!(at(&out, 0, 1), 1);
    assert_eq!(at(&out, 1, 0), 4);
    assert_eq!(at(&out, 1, 1), 2);

    // 0°：原样
    let (out, nw, nh) = rotate_rgba(&mut rgba.clone(), w, h, 0);
    assert_eq!((nw, nh), (2, 2));
    assert_eq!(at(&out, 0, 0), 1);
}

#[test]
fn cached_core_caps_avoid_mutex_and_reset_on_unload() {
    let mut rt = Runtime::new_headless(|_| Err("no core".into()));
    rt.active_game_id = Some("g1".into());
    rt.identity_cache = Some("Citra".into());
    rt.nominal_fps_cache = Some(59.83);
    rt.supports_save_state_cache = true;

    assert_eq!(rt.identity().as_deref(), Some("Citra"));
    assert_eq!(rt.core_fps(), Some(59.83));
    assert!(rt.supports_save_state());

    rt.unload_game();
    assert!(!rt.has_game());
    assert_eq!(rt.identity(), None);
    assert_eq!(rt.core_fps(), None);
    assert!(!rt.supports_save_state());
}

#[test]
fn convert_sw_to_rgba_into_matches_frame_to_rgba_for_xrgb8888_and_rgb565() {
    // 2×2 XRGB8888 with pitch = 12 (4 bytes padding per row)
    let xrgb_pixels: Vec<u8> = vec![
        0x11, 0x22, 0x33, 0x00, 0xAA, 0xBB, 0xCC, 0x55, 0xDE, 0xAD, 0xBE, 0xEF,
        0x44, 0x55, 0x66, 0x77, 0x01, 0x02, 0x03, 0x04, 0xCA, 0xFE, 0xBA, 0xBE,
    ];
    let xrgb_frame = VideoFrame {
        pixels: xrgb_pixels.clone(),
        width: 2,
        height: 2,
        pitch: 12,
        format: PixelFormat::Xrgb8888,
        rotation: 0,
        io_surface_id: 0,
    };
    let (expected_xrgb, _, _) = frame_to_rgba(&xrgb_frame);
    let mut dst_xrgb = vec![0u8; 16];
    assert!(convert_sw_to_rgba_into(
        &xrgb_pixels,
        2,
        2,
        12,
        PixelFormat::Xrgb8888,
        &mut dst_xrgb,
    ));
    assert_eq!(dst_xrgb, expected_xrgb);
    assert_eq!(&dst_xrgb[0..4], &[0x33, 0x22, 0x11, 0xFF]);

    // 2×2 RGB565 with pitch = 6 (2 bytes padding per row)
    let p0: u16 = 0xF800; // pure red
    let p1: u16 = 0x07E0; // pure green
    let p2: u16 = 0x001F; // pure blue
    let p3: u16 = 0xFFFF; // white
    let mut rgb565_pixels = Vec::new();
    rgb565_pixels.extend_from_slice(&p0.to_le_bytes());
    rgb565_pixels.extend_from_slice(&p1.to_le_bytes());
    rgb565_pixels.extend_from_slice(&[0x99, 0x88]);
    rgb565_pixels.extend_from_slice(&p2.to_le_bytes());
    rgb565_pixels.extend_from_slice(&p3.to_le_bytes());
    rgb565_pixels.extend_from_slice(&[0x77, 0x66]);
    let rgb565_frame = VideoFrame {
        pixels: rgb565_pixels.clone(),
        width: 2,
        height: 2,
        pitch: 6,
        format: PixelFormat::Rgb565,
        rotation: 0,
        io_surface_id: 0,
    };
    let (expected_565, _, _) = frame_to_rgba(&rgb565_frame);
    let mut dst_565 = vec![0u8; 16];
    assert!(convert_sw_to_rgba_into(
        &rgb565_pixels,
        2,
        2,
        6,
        PixelFormat::Rgb565,
        &mut dst_565,
    ));
    assert_eq!(dst_565, expected_565);
    assert_eq!(&dst_565[0..4], &[255, 0, 0, 255]);
    assert_eq!(&dst_565[4..8], &[0, 255, 0, 255]);
    assert_eq!(&dst_565[8..12], &[0, 0, 255, 255]);
    assert_eq!(&dst_565[12..16], &[255, 255, 255, 255]);
}

#[test]
#[ignore = "手动测量软件帧转换耗时，使用 --release --ignored --nocapture"]
fn benchmark_software_frame_conversion() {
    use std::hint::black_box;
    for (w, h) in [(256, 240), (640, 480), (1280, 720)] {
        for (format, bytes) in [(PixelFormat::Rgb565, 2), (PixelFormat::Xrgb8888, 4)] {
            let pitch = w as usize * bytes;
            let pixels: Vec<_> = (0..pitch * h as usize).map(|i| i as u8).collect();
            let mut out = vec![0; w as usize * h as usize * 4];
            let frames = 16_000_000 / (w * h);
            let mut times = [0; 11];
            for time in &mut times {
                let start = Instant::now();
                for _ in 0..frames {
                    assert!(convert_sw_to_rgba_into(
                        black_box(&pixels),
                        w,
                        h,
                        pitch,
                        format,
                        black_box(&mut out),
                    ));
                }
                *time = start.elapsed().as_nanos() / frames as u128;
            }
            times.sort_unstable();
            println!("{format:?} {w}x{h} median {} ns/frame", times[5]);
        }
    }
}

#[test]
fn rgb565_matches_bit_replication_for_every_color() {
    let pixels: Vec<u8> = (0..=u16::MAX).flat_map(u16::to_le_bytes).collect();
    let mut out = vec![0; 256 * 256 * 4];
    assert!(convert_sw_to_rgba_into(
        &pixels,
        256,
        256,
        512,
        PixelFormat::Rgb565,
        &mut out,
    ));
    for (value, rgba) in (0..=u16::MAX).zip(out.chunks_exact(4)) {
        let r = (value >> 11) as u8;
        let g = ((value >> 5) & 63) as u8;
        let b = (value & 31) as u8;
        assert_eq!(
            rgba,
            [
                (r << 3) | (r >> 2),
                (g << 2) | (g >> 4),
                (b << 3) | (b >> 2),
                255
            ]
        );
    }
}

#[test]
fn shared_readback_reuses_cache_and_rotates_without_mutating_it() {
    let cache = Arc::new(vec![1, 2, 3, 255, 4, 5, 6, 255]);
    let deliver = |rotation| {
        deliver_local_frame(LocalFrame::SharedRgba {
            pixels: Arc::clone(&cache),
            width: 2,
            height: 1,
            rotation,
            duped: false,
        })
    };
    let (DeliveredFrame::Rgba(frame, 2, 1), 0) = deliver(0) else { panic!() };
    assert!(Arc::ptr_eq(&cache, &frame));
    let (DeliveredFrame::Rgba(rotated, 1, 2), 1) = deliver(1) else { panic!() };
    assert_eq!(rotated.as_slice(), &[4, 5, 6, 255, 1, 2, 3, 255]);
    assert_eq!(cache.as_slice(), &[1, 2, 3, 255, 4, 5, 6, 255]);
}

#[test]
fn tiled_rotation_and_xrgb_neon_match_odd_dimensions_and_tails() {
    let (w, h) = (19u32, 13u32);
    let pitch = w as usize * 4 + 8;
    let mut xrgb = vec![0u8; pitch * h as usize];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let p = y * pitch + x * 4;
            xrgb[p] = (x * 11) as u8;
            xrgb[p + 1] = (y * 17) as u8;
            xrgb[p + 2] = ((x + y) * 7) as u8;
            xrgb[p + 3] = ((x ^ y) as u8) & 0x7f;
        }
    }
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    assert!(convert_sw_to_rgba_into(
        &xrgb,
        w,
        h,
        pitch,
        PixelFormat::Xrgb8888,
        &mut rgba
    ));
    for y in 0..h as usize {
        for x in 0..w as usize {
            let sp = y * pitch + x * 4;
            let dp = (y * w as usize + x) * 4;
            assert_eq!(
                &rgba[dp..dp + 4],
                &[xrgb[sp + 2], xrgb[sp + 1], xrgb[sp], 255]
            );
        }
    }

    let (r90, w90, h90) = rotated_copy(&rgba, w, h, 1);
    assert_eq!((w90, h90), (h, w));
    let (r180, w180, h180) = rotated_copy(&rgba, w, h, 2);
    assert_eq!((w180, h180), (w, h));
    let (r270, w270, h270) = rotated_copy(&rgba, w, h, 3);
    assert_eq!((w270, h270), (h, w));
    // 90° + 270° == identity, 180° + 180° == identity
    let (back_from_90, bw, bh) = rotated_copy(&r90, w90, h90, 3);
    assert_eq!((bw, bh), (w, h));
    assert_eq!(back_from_90, rgba);
    let (back_from_180, _, _) = rotated_copy(&r180, w180, h180, 2);
    assert_eq!(back_from_180, rgba);
    let (r90_via_270, _, _) = rotated_copy(&r270, w270, h270, 2);
    assert_eq!(r90_via_270, r90);
}
