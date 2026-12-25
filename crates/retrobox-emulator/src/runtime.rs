#![allow(dead_code)]

use crate::libretro::{
    CoreControllerType, CoreInputDescriptor, LibretroCore, PixelFormat, PointerInput, SensorState,
    VideoFrame, MAX_CONTROLLER_PORTS, NEUTRAL_SENSOR_STATE,
};
use retrobox_domain::platform as platforms;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Replay, Repeat, Ticks};
use gilrs::{Button, EventType, GamepadId, Gilrs};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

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

/// UI 呈现通道收到的单帧输出（兼容 CPU RGBA 共享缓冲与 macOS 跨进程 `IOSurfaceID` 零拷贝）。
#[derive(Debug)]
pub enum DeliveredFrame {
    Rgba(Arc<Vec<u8>>, u32, u32),
    NativeIOSurface {
        surface_id: u32,
        width: u32,
        height: u32,
        lease: Option<std::sync::Arc<retrobox_video::enhance::NativeSurfaceLease>>,
    },
}

/// 逆时针旋转 RGBA 缓冲 rotation × 90 度，返回旋转后的缓冲与尺寸。
fn rotate_rgba(rgba: &mut Vec<u8>, width: u32, height: u32, rotation: u32) -> (Vec<u8>, u32, u32) {
    let (w, h) = (width as usize, height as usize);
    match rotation & 3 {
        0 => (std::mem::take(rgba), width, height),
        1 => {
            // 90° CCW：新尺寸 h×w；out[W-1-x][y] = in[y][x]
            let mut output = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let source = (y * w + x) * 4;
                    let target = ((w - 1 - x) * h + y) * 4;
                    output[target..target + 4].copy_from_slice(&rgba[source..source + 4]);
                }
            }
            (output, height, width)
        }
        2 => {
            // 180°：out[H-1-y][W-1-x] = in[y][x]（按像素交换，不能按字节 reverse）
            let mut output = vec![0u8; w * h * 4];
            for index in 0..w * h {
                let source = index * 4;
                let target = (w * h - 1 - index) * 4;
                output[target..target + 4].copy_from_slice(&rgba[source..source + 4]);
            }
            (output, width, height)
        }
        _ => {
            // 270° CCW（= 90° CW）：out[x][H-1-y] = in[y][x]
            let mut output = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let source = (y * w + x) * 4;
                    let target = (x * h + (h - 1 - y)) * 4;
                    output[target..target + 4].copy_from_slice(&rgba[source..source + 4]);
                }
            }
            (output, height, width)
        }
    }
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
        for (src, dst) in source.chunks_exact(4).zip(destination.chunks_exact_mut(4)) {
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
        for (src, dst) in source.chunks_exact(2).zip(destination.chunks_exact_mut(4)) {
            let pixel = u16::from_le_bytes([src[0], src[1]]);
            let red = ((pixel >> 11) & 0x1F) as u32;
            let green = ((pixel >> 5) & 0x3F) as u32;
            let blue = (pixel & 0x1F) as u32;
            let r = (red << 3) | (red >> 2);
            let g = (green << 2) | (green >> 4);
            let b = (blue << 3) | (blue >> 2);
            let out = r | (g << 8) | (b << 16) | 0xFF00_0000;
            dst.copy_from_slice(&out.to_le_bytes());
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

#[derive(Default)]
struct StereoQueue {
    frames: VecDeque<[i16; 2]>,
    phase: f64,
    rate: f64,
    audible: usize,
    last_sample: [i16; 2],
    drc_skew: f64,
    callback_ticks: u64,
    underruns: u64,
    overruns: u64,
}
impl StereoQueue {
    fn target_frames(rate: f64) -> f64 {
        let r = rate.max(4000.0);
        (r * 0.050).clamp(512.0, r / 8.0)
    }

    fn compute_drc_skew(buffered_frames: usize, rate: f64) -> f64 {
        let target = Self::target_frames(rate);
        let fill_err = (((buffered_frames as f64) - target) / target).clamp(-1.0, 1.0);
        fill_err * 0.005
    }

    fn effective_step(&self, output_rate: f64) -> f64 {
        (self.rate * (1.0 + self.drc_skew)) / output_rate.max(4000.0)
    }

    fn next_frame(&mut self, output_rate: f64) -> [i16; 2] {
        self.callback_ticks = self.callback_ticks.saturating_add(1);
        if self.frames.len() < 2 {
            if self.audible > 0 {
                self.underruns = self.underruns.saturating_add(1);
            }
            // 欠载时按 15/16 平滑衰减到静音，消除硬切零点的爆音脉冲。
            self.last_sample = [
                (i32::from(self.last_sample[0]) * 15 / 16) as i16,
                (i32::from(self.last_sample[1]) * 15 / 16) as i16,
            ];
            return self.last_sample;
        }
        let a = self.frames[0];
        let b = self.frames[1];
        let result = std::array::from_fn(|i| {
            (a[i] as f64 + self.phase * (b[i] as f64 - a[i] as f64)) as i16
        });
        self.phase += self.effective_step(output_rate);
        while self.phase >= 1.0 {
            self.frames.pop_front();
            self.phase -= 1.0;
        }
        self.last_sample = result;
        if result != [0, 0] {
            self.audible += 1;
        }
        result
    }
}

pub(crate) fn compute_drc_offset_ns(buffered_frames: usize, rate: f64, audio_active: bool) -> i64 {
    if !audio_active {
        return 0;
    }
    let target = StereoQueue::target_frames(rate);
    let err = (((buffered_frames as f64) - target) / target).clamp(-1.0, 1.0);
    (err * 1_200_000.0).round() as i64
}

pub struct AudioOutput {
    queue: Arc<Mutex<StereoQueue>>,
    volume: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    _stream: Option<cpal::Stream>,
    submitted_frames: AtomicUsize,
    pacing_offset_ns: AtomicI64,
}

impl AudioOutput {
    pub fn new() -> Self {
        let queue = Arc::new(Mutex::new(StereoQueue::default()));
        let volume = Arc::new(AtomicU32::new(100));
        let muted = Arc::new(AtomicBool::new(false));
        let stream = build_audio_stream(
            Arc::clone(&queue),
            Arc::clone(&volume),
            Arc::clone(&muted),
        )
        .map_err(|e| eprintln!("Audio init failed: {e}"))
        .ok();
        if let Some(stream) = &stream {
            if let Err(e) = stream.play() {
                eprintln!("Audio playback failed: {e}");
            }
        }
        Self {
            queue,
            volume,
            muted,
            _stream: stream,
            submitted_frames: AtomicUsize::new(0),
            pacing_offset_ns: AtomicI64::new(0),
        }
    }

    pub fn set_volume(&self, pct: u32) {
        self.volume.store(pct.min(100), Ordering::Relaxed);
    }

    pub fn volume(&self) -> u32 {
        self.volume.load(Ordering::Relaxed)
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn pacing_offset_ns(&self) -> i64 {
        self.pacing_offset_ns.load(Ordering::Relaxed)
    }

    pub fn underruns(&self) -> u64 {
        self.queue.lock().unwrap().underruns
    }

    pub fn overruns(&self) -> u64 {
        self.queue.lock().unwrap().overruns
    }

    pub fn push(&self, samples: &[i16], rate: f64) {
        self.submitted_frames
            .fetch_add(samples.len() / 2, Ordering::Relaxed);
        let nominal_rate = rate.max(4000.0);
        let mut queue = self.queue.lock().unwrap();
        if (queue.rate - nominal_rate).abs() > 1.0 {
            queue.frames.clear();
            queue.phase = 0.0;
            queue.rate = nominal_rate;
            queue.last_sample = [0, 0];
        }
        queue
            .frames
            .extend(samples.chunks_exact(2).map(|s| [s[0], s[1]]));
        let max_cap = (nominal_rate as usize / 8).max(1024);
        let excess = queue.frames.len().saturating_sub(max_cap);
        if excess > 0 {
            queue.overruns = queue.overruns.saturating_add(excess as u64);
            queue.frames.drain(..excess);
        }
        let active = self._stream.is_some() && queue.callback_ticks > 0;
        queue.drc_skew = if active {
            StereoQueue::compute_drc_skew(queue.frames.len(), nominal_rate)
        } else {
            0.0
        };
        let offset = compute_drc_offset_ns(queue.frames.len(), nominal_rate, active);
        self.pacing_offset_ns.store(offset, Ordering::Relaxed);
    }

    pub fn flush(&self) {
        self.pacing_offset_ns.store(0, Ordering::Relaxed);
        let mut queue = self.queue.lock().unwrap();
        queue.frames.clear();
        queue.phase = 0.0;
        queue.drc_skew = 0.0;
        queue.last_sample = [0, 0];
    }
    /// Stereo frames accepted from the core, independent of output hardware playback.
    pub fn submitted_frames(&self) -> usize {
        self.submitted_frames.load(Ordering::Relaxed)
    }

    pub fn audible_frames(&self) -> usize {
        self.queue.lock().unwrap().audible
    }
}

fn build_audio_stream(
    queue: Arc<Mutex<StereoQueue>>,
    volume: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no audio output device".to_owned())?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let output_rate = config.sample_rate().0 as f64;
    let channels = config.channels() as usize;
    let error = |e| eprintln!("RetroBox audio stream error: {e}");
    match config.sample_format() {
        cpal::SampleFormat::F32 => device
            .build_output_stream(
                &config.into(),
                move |data: &mut [f32], _| {
                    fill_audio(data, channels, &queue, output_rate, &volume, &muted)
                },
                error,
                None,
            )
            .map_err(|e| e.to_string()),
        cpal::SampleFormat::I16 => device
            .build_output_stream(
                &config.into(),
                move |data: &mut [i16], _| {
                    fill_audio(data, channels, &queue, output_rate, &volume, &muted)
                },
                error,
                None,
            )
            .map_err(|e| e.to_string()),
        cpal::SampleFormat::U16 => device
            .build_output_stream(
                &config.into(),
                move |data: &mut [u16], _| {
                    fill_audio(data, channels, &queue, output_rate, &volume, &muted)
                },
                error,
                None,
            )
            .map_err(|e| e.to_string()),
        format => Err(format!("unsupported audio format: {format:?}")),
    }
}

fn fill_audio<T: cpal::SizedSample + FromI16>(
    data: &mut [T],
    channels: usize,
    queue: &Arc<Mutex<StereoQueue>>,
    output_rate: f64,
    volume: &AtomicU32,
    muted: &AtomicBool,
) {
    let gain = if muted.load(Ordering::Relaxed) {
        0
    } else {
        volume.load(Ordering::Relaxed).min(100) as i32
    };
    let mut queue = queue.lock().unwrap();
    for frame in data.chunks_mut(channels) {
        let pair = queue.next_frame(output_rate);
        for (i, output) in frame.iter_mut().enumerate() {
            let raw = if channels == 1 {
                (pair[0] as i32 + pair[1] as i32) / 2
            } else {
                pair.get(i).copied().unwrap_or(0) as i32
            };
            let value = (raw * gain / 100) as i16;
            *output = T::from_i16(value);
        }
    }
}

trait FromI16 {
    fn from_i16(value: i16) -> Self;
}
impl FromI16 for f32 {
    fn from_i16(value: i16) -> Self {
        value as f32 / i16::MAX as f32
    }
}
impl FromI16 for i16 {
    fn from_i16(value: i16) -> Self {
        value
    }
}
impl FromI16 for u16 {
    fn from_i16(value: i16) -> Self {
        (value as i32 + 32_768) as u16
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct PadSlotState {
    id: Option<GamepadId>,
    raw_buttons: u16,
    lx: f32,
    ly: f32,
    rx: f32,
    ry: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectedPadMeta {
    pub uuid_key: String,
    pub name: String,
    pub supports_rumble: bool,
    pub assigned_port: Option<u8>,
}

#[derive(Clone, Debug)]
struct ConnectedPadEntry {
    id: GamepadId,
    uuid_key: String,
    name: String,
    supports_rumble: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionInputMode {
    MouseHotkey,
    RightStickTilt,
    Combined,
}

impl MotionInputMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MouseHotkey => "mouse",
            Self::RightStickTilt => "right_stick",
            Self::Combined => "combined",
        }
    }

    pub fn from_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "right_stick" | "stick" => Self::RightStickTilt,
            "combined" | "both" => Self::Combined,
            _ => Self::MouseHotkey,
        }
    }
}

/// 预留物理陀螺仪/加速度计扩展接口（未来可直接接入 DualSense / Switch Pro HID 传感器）。
pub trait HardwareMotionSource: Send + Sync {
    fn poll_sensor(&self) -> Option<SensorState>;
}

struct MotionEngine {
    mode: MotionInputMode,
    sensitivity: f32,
    mouse_tilt_held: bool,
    mouse_tilt_xy: (f32, f32),
    prev_tilt_xy: (f32, f32),
    right_stick_tilt_active: bool,
    shake_ticks: u8,
    hw_source: Option<Box<dyn HardwareMotionSource>>,
    current: [SensorState; MAX_CONTROLLER_PORTS],
}

impl Default for MotionEngine {
    fn default() -> Self {
        Self {
            mode: MotionInputMode::MouseHotkey,
            sensitivity: 1.0,
            mouse_tilt_held: false,
            mouse_tilt_xy: (0.0, 0.0),
            prev_tilt_xy: (0.0, 0.0),
            right_stick_tilt_active: false,
            shake_ticks: 0,
            hw_source: None,
            current: [NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS],
        }
    }
}

impl MotionEngine {
    fn right_stick_as_motion(&self) -> bool {
        self.right_stick_tilt_active || matches!(self.mode, MotionInputMode::RightStickTilt)
    }

    fn recenter(&mut self) {
        self.mouse_tilt_xy = (0.0, 0.0);
        self.prev_tilt_xy = (0.0, 0.0);
        self.mouse_tilt_held = false;
        self.shake_ticks = 0;
        self.current = [NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS];
    }

    fn step(&mut self, slot0: PadSlotState, deadzone: f32) -> [SensorState; MAX_CONTROLLER_PORTS] {
        let mut s = self
            .hw_source
            .as_ref()
            .and_then(|hw| hw.poll_sensor())
            .unwrap_or_else(|| {
                let (mut tx, mut ty) = (0.0f32, 0.0f32);
                if self.mouse_tilt_held
                    && matches!(
                        self.mode,
                        MotionInputMode::MouseHotkey | MotionInputMode::Combined
                    )
                {
                    tx += self.mouse_tilt_xy.0;
                    ty += self.mouse_tilt_xy.1;
                }
                if self.right_stick_as_motion() {
                    let dz = deadzone.clamp(0.05, 0.85);
                    let rx = if slot0.rx.abs() > dz { slot0.rx } else { 0.0 };
                    let ry = if slot0.ry.abs() > dz { slot0.ry } else { 0.0 };
                    tx += rx;
                    ty -= ry;
                }
                tx = tx.clamp(-1.0, 1.0);
                ty = ty.clamp(-1.0, 1.0);
                let sens = self.sensitivity.clamp(0.3, 2.5);
                let vx = tx - self.prev_tilt_xy.0;
                let vy = ty - self.prev_tilt_xy.1;
                self.prev_tilt_xy = (tx, ty);
                let accel_x = (tx * 9.81 * sens).clamp(-19.62, 19.62);
                let accel_z = (ty * 9.81 * sens).clamp(-19.62, 19.62);
                let accel_y = (9.81 * (1.0 - 0.35 * (tx.abs() + ty.abs()).min(1.0))).max(0.5);
                let gyro_x = (vy * 4.5 * sens).clamp(-8.0, 8.0);
                let gyro_y = (vx * 4.5 * sens).clamp(-8.0, 8.0);
                [accel_x, accel_y, accel_z, gyro_x, gyro_y, 0.0]
            });

        if self.shake_ticks > 0 {
            let phase = if self.shake_ticks % 2 == 0 { 1.0 } else { -1.0 };
            let strength = 15.0 * self.sensitivity.clamp(0.5, 2.0) * phase;
            s[0] += strength;
            s[1] += strength.abs() * 0.6;
            s[4] += phase * 5.0;
            self.shake_ticks -= 1;
        }
        self.current[0] = s;
        self.current
    }
}

fn format_pad_uuid(raw: [u8; 16]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(32);
    for b in raw {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn empty_binding_map() -> &'static BTreeMap<String, String> {
    static EMPTY: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    EMPTY.get_or_init(BTreeMap::new)
}

/// 将物理摇杆浮点轴 `[-1.0, 1.0]` 按死区重映射为 Libretro `i16` 模拟值。
/// Libretro Y 轴约定与 `gilrs` 相反（`gilrs` 上正下负 → Libretro 上负下正），通过 `invert_y` 翻转。
pub fn normalize_axis_with_deadzone(raw: f32, deadzone: f32, invert_y: bool) -> i16 {
    let clamped = raw.clamp(-1.0, 1.0);
    let dz = deadzone.clamp(0.0, 0.95);
    let mag = clamped.abs();
    if mag <= dz {
        return 0;
    }
    let scaled = ((mag - dz) / (1.0 - dz)).clamp(0.0, 1.0) * f32::from(i16::MAX);
    let signed = if clamped < 0.0 { -scaled } else { scaled };
    let oriented = if invert_y { -signed } else { signed };
    oriented
        .round()
        .clamp(f32::from(i16::MIN + 1), f32::from(i16::MAX)) as i16
}

pub struct InputPoller {
    gilrs: Option<Gilrs>,
    pad_slots: [PadSlotState; MAX_CONTROLLER_PORTS],
    connected_pads: Vec<ConnectedPadEntry>,
    port_assignments: [String; MAX_CONTROLLER_PORTS],
    keyboard_port: Option<u8>,
    ui_pad_scope: String,
    last_active_pad_uuid: Option<String>,
    keyboard: u16,
    virtual_buttons: u16,
    pending_kb: u16,
    pending_virt: u16,
    stylus: Option<PointerInput>,
    tap: Option<PointerInput>,
    /// 界面导航：按住的手柄动作 → 上次触发时间（连发节流 180ms）
    ui_repeat: HashMap<&'static str, Instant>,
    pause_requested: bool,
    deadzone: f32,
    scoped_keys: BTreeMap<String, BTreeMap<String, String>>,
    scoped_pads: BTreeMap<String, BTreeMap<String, String>>,
    active_platform: String,
    motion: MotionEngine,
    rumble_enabled: bool,
    port_rumbles: [(u16, u16); MAX_CONTROLLER_PORTS],
    port_rumble_effects: [Mutex<Option<Effect>>; MAX_CONTROLLER_PORTS],
    port_rumble_refreshed_at: [Option<Instant>; MAX_CONTROLLER_PORTS],
}

impl InputPoller {
    pub fn new() -> Self {
        let mut poller = Self {
            gilrs: Gilrs::new().ok(),
            pad_slots: [PadSlotState::default(); MAX_CONTROLLER_PORTS],
            connected_pads: Vec::new(),
            port_assignments: std::array::from_fn(|_| String::new()),
            keyboard_port: Some(0),
            ui_pad_scope: "any".to_owned(),
            last_active_pad_uuid: None,
            keyboard: 0,
            virtual_buttons: 0,
            pending_kb: 0,
            pending_virt: 0,
            stylus: None,
            tap: None,
            ui_repeat: HashMap::new(),
            pause_requested: false,
            deadzone: 0.35,
            scoped_keys: BTreeMap::new(),
            scoped_pads: BTreeMap::new(),
            active_platform: String::new(),
            motion: MotionEngine::default(),
            rumble_enabled: true,
            port_rumbles: [(0, 0); MAX_CONTROLLER_PORTS],
            port_rumble_effects: std::array::from_fn(|_| Mutex::new(None)),
            port_rumble_refreshed_at: [None; MAX_CONTROLLER_PORTS],
        };
        poller.sync_connected_pads();
        poller
    }

    #[cfg(test)]
    fn new_headless() -> Self {
        Self {
            gilrs: None,
            pad_slots: [PadSlotState::default(); MAX_CONTROLLER_PORTS],
            connected_pads: Vec::new(),
            port_assignments: std::array::from_fn(|_| String::new()),
            keyboard_port: Some(0),
            ui_pad_scope: "any".to_owned(),
            last_active_pad_uuid: None,
            keyboard: 0,
            virtual_buttons: 0,
            pending_kb: 0,
            pending_virt: 0,
            stylus: None,
            tap: None,
            ui_repeat: HashMap::new(),
            pause_requested: false,
            deadzone: 0.35,
            scoped_keys: BTreeMap::new(),
            scoped_pads: BTreeMap::new(),
            active_platform: String::new(),
            motion: MotionEngine::default(),
            rumble_enabled: true,
            port_rumbles: [(0, 0); MAX_CONTROLLER_PORTS],
            port_rumble_effects: std::array::from_fn(|_| Mutex::new(None)),
            port_rumble_refreshed_at: [None; MAX_CONTROLLER_PORTS],
        }
    }

    pub fn set_rumble_enabled(&mut self, enabled: bool) {
        self.rumble_enabled = enabled;
        if !enabled {
            self.set_port_rumbles([(0, 0); MAX_CONTROLLER_PORTS]);
        }
    }

    pub fn rumble_state(&self) -> (u16, u16) {
        if self.rumble_enabled {
            self.port_rumbles[0]
        } else {
            (0, 0)
        }
    }

    pub fn port_rumble_states(&self) -> [(u16, u16); MAX_CONTROLLER_PORTS] {
        if self.rumble_enabled {
            self.port_rumbles
        } else {
            [(0, 0); MAX_CONTROLLER_PORTS]
        }
    }

    fn stop_port_rumble(&self, port: usize) {
        if let Some(mtx) = self.port_rumble_effects.get(port) {
            if let Ok(mut guard) = mtx.lock() {
                if let Some(effect) = guard.take() {
                    let _ = effect.stop();
                }
            }
        }
    }

    pub fn stop_active_rumble(&self) {
        for port in 0..MAX_CONTROLLER_PORTS {
            self.stop_port_rumble(port);
        }
    }

    pub fn set_rumble(&mut self, strong: u16, weak: u16) {
        self.set_port_rumbles([(strong, weak), (0, 0), (0, 0), (0, 0)]);
    }

    pub fn set_port_rumbles(&mut self, rumbles: [(u16, u16); MAX_CONTROLLER_PORTS]) {
        for (port, &raw_target) in rumbles.iter().enumerate() {
            let target = if self.rumble_enabled {
                raw_target
            } else {
                (0, 0)
            };
            if target == (0, 0) {
                self.stop_port_rumble(port);
                self.port_rumbles[port] = (0, 0);
                self.port_rumble_refreshed_at[port] = None;
                continue;
            }
            let changed = self.port_rumbles[port] != target;
            let stale = self.port_rumble_refreshed_at[port]
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(180));
            if !changed && !stale {
                continue;
            }
            self.stop_port_rumble(port);
            self.port_rumbles[port] = target;
            self.port_rumble_refreshed_at[port] = Some(Instant::now());

            let Some(gilrs) = self.gilrs.as_mut() else {
                continue;
            };
            let target_ids: Vec<GamepadId> = if let Some(id) = self.pad_slots[port].id {
                gilrs
                    .connected_gamepad(id)
                    .filter(|gp| gp.is_ff_supported())
                    .map(|_| vec![id])
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            if target_ids.is_empty() {
                continue;
            }
            let dur = Ticks::from_ms(300);
            let scheduling = Replay {
                after: Ticks::from_ms(0),
                play_for: dur,
                with_delay: Ticks::from_ms(0),
            };
            let mut builder = EffectBuilder::new();
            if target.0 > 0 {
                builder.add_effect(BaseEffect {
                    kind: BaseEffectType::Strong {
                        magnitude: target.0,
                    },
                    scheduling,
                    envelope: Default::default(),
                });
            }
            if target.1 > 0 {
                builder.add_effect(BaseEffect {
                    kind: BaseEffectType::Weak {
                        magnitude: target.1,
                    },
                    scheduling,
                    envelope: Default::default(),
                });
            }
            if let Ok(effect) = builder
                .repeat(Repeat::For(dur))
                .gamepads(&target_ids)
                .finish(gilrs)
            {
                let _ = effect.play();
                if let Ok(mut guard) = self.port_rumble_effects[port].lock() {
                    *guard = Some(effect);
                }
            }
        }
    }

    pub fn test_rumble_port(&mut self, port: usize) {
        if port >= MAX_CONTROLLER_PORTS {
            return;
        }
        let mut rumbles = [(0u16, 0u16); MAX_CONTROLLER_PORTS];
        rumbles[port] = (46_000, 28_000);
        self.set_port_rumbles(rumbles);
    }

    pub fn set_deadzone(&mut self, pct: u32) {
        self.deadzone = (pct.clamp(10, 80) as f32) / 100.0;
    }

    pub fn set_scoped_bindings(
        &mut self,
        keys: BTreeMap<String, BTreeMap<String, String>>,
        pads: BTreeMap<String, BTreeMap<String, String>>,
    ) {
        self.scoped_keys = keys;
        self.scoped_pads = pads;
    }

    pub fn set_port_assignments(&mut self, assignments: [String; MAX_CONTROLLER_PORTS]) {
        self.port_assignments = assignments;
        self.sync_connected_pads();
        self.reconcile_port_slots();
    }

    pub fn port_assignments(&self) -> &[String; MAX_CONTROLLER_PORTS] {
        &self.port_assignments
    }

    pub fn set_keyboard_port(&mut self, port: Option<u8>) {
        self.keyboard_port = port.filter(|&p| usize::from(p) < MAX_CONTROLLER_PORTS);
    }

    pub fn keyboard_port(&self) -> Option<u8> {
        self.keyboard_port
    }

    pub fn set_ui_pad_scope(&mut self, scope: &str) {
        self.ui_pad_scope = if scope.eq_ignore_ascii_case("p1") {
            "p1".to_owned()
        } else {
            "any".to_owned()
        };
    }

    pub fn set_motion_mode(&mut self, mode: MotionInputMode) {
        self.motion.mode = mode;
    }

    pub fn motion_mode(&self) -> MotionInputMode {
        self.motion.mode
    }

    pub fn set_motion_sensitivity(&mut self, sensitivity: f32) {
        self.motion.sensitivity = sensitivity.clamp(0.3, 2.5);
    }

    pub fn motion_sensitivity(&self) -> f32 {
        self.motion.sensitivity
    }

    pub fn set_mouse_tilt_active(&mut self, active: bool) {
        self.motion.mouse_tilt_held = active;
        if !active {
            self.motion.mouse_tilt_xy = (0.0, 0.0);
        }
    }

    pub fn set_mouse_tilt_pos(&mut self, x: f32, y: f32) {
        if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
            self.motion.mouse_tilt_xy = ((x - 0.5) * 2.0, (y - 0.5) * 2.0);
        }
    }

    pub fn toggle_right_stick_tilt(&mut self) -> bool {
        self.motion.right_stick_tilt_active = !self.motion.right_stick_tilt_active;
        self.motion.right_stick_tilt_active
    }

    pub fn set_right_stick_tilt_active(&mut self, active: bool) {
        self.motion.right_stick_tilt_active = active;
    }

    pub fn is_right_stick_tilt_active(&self) -> bool {
        self.motion.right_stick_as_motion()
    }

    pub fn trigger_shake(&mut self) {
        self.motion.shake_ticks = 10;
    }

    pub fn recenter_motion(&mut self) {
        self.motion.recenter();
    }

    pub fn set_hardware_motion_source(&mut self, source: Option<Box<dyn HardwareMotionSource>>) {
        self.motion.hw_source = source;
    }

    pub fn step_motion(&mut self) -> [SensorState; MAX_CONTROLLER_PORTS] {
        self.motion.step(self.pad_slots[0], self.deadzone)
    }

    pub fn sensor_states(&self) -> [SensorState; MAX_CONTROLLER_PORTS] {
        self.motion.current
    }

    pub fn set_active_platform(&mut self, platform: impl Into<String>) {
        self.active_platform = platform.into();
    }

    pub fn set_virtual_button(&mut self, bit: u8, pressed: bool) {
        if bit < 16 {
            let mask = 1u16 << bit;
            if pressed {
                self.virtual_buttons |= mask;
                self.pending_virt |= mask;
            } else {
                self.virtual_buttons &= !mask;
            }
        }
    }

    fn sync_connected_pads(&mut self) {
        let Some(gilrs) = self.gilrs.as_ref() else {
            return;
        };
        let mut live_ids: Vec<(GamepadId, String, String, bool)> = Vec::new();
        for (id, gp) in gilrs.gamepads() {
            if !gp.is_connected() {
                continue;
            }
            live_ids.push((
                id,
                format_pad_uuid(gp.uuid()),
                gp.name().to_owned(),
                gp.is_ff_supported(),
            ));
        }
        // 保留仍在线设备已有 uuid_key，确保断连重插或拔掉另一只同名手柄时不串号。
        self.connected_pads
            .retain(|entry| live_ids.iter().any(|(id, ..)| *id == entry.id));
        for (id, base_uuid, name, ff) in live_ids {
            if let Some(existing) = self.connected_pads.iter_mut().find(|e| e.id == id) {
                existing.name = name;
                existing.supports_rumble = ff;
                continue;
            }
            let mut idx = 1usize;
            let uuid_key = loop {
                let candidate = format!("{base_uuid}#{idx}");
                if !self
                    .connected_pads
                    .iter()
                    .any(|e| e.uuid_key == candidate)
                {
                    break candidate;
                }
                idx += 1;
            };
            self.connected_pads.push(ConnectedPadEntry {
                id,
                uuid_key,
                name,
                supports_rumble: ff,
            });
        }
        self.reconcile_port_slots();
    }

    fn reconcile_port_slots(&mut self) {
        let prev = self.pad_slots;
        let mut next = [PadSlotState::default(); MAX_CONTROLLER_PORTS];
        let mut used_ids: Vec<GamepadId> = Vec::new();

        // 第一轮：优先兑现用户在 port_assignments 指定的 UUID → P1..P4 映射。
        for port in 0..MAX_CONTROLLER_PORTS {
            let want = self.port_assignments[port].trim();
            if want.is_empty() {
                continue;
            }
            if let Some(entry) = self
                .connected_pads
                .iter()
                .find(|e| e.uuid_key == want && !used_ids.contains(&e.id))
            {
                let old = prev
                    .iter()
                    .find(|s| s.id == Some(entry.id))
                    .copied()
                    .unwrap_or_default();
                next[port] = PadSlotState {
                    id: Some(entry.id),
                    ..old
                };
                used_ids.push(entry.id);
            }
        }

        // 第二轮：未指定固定槽位的新插入手柄，顺次填入首个空闲端口。
        for entry in &self.connected_pads {
            if used_ids.contains(&entry.id) {
                continue;
            }
            if let Some(free_port) = next.iter().position(|s| s.id.is_none()) {
                let old = prev
                    .iter()
                    .find(|s| s.id == Some(entry.id))
                    .copied()
                    .unwrap_or_default();
                next[free_port] = PadSlotState {
                    id: Some(entry.id),
                    ..old
                };
                used_ids.push(entry.id);
            }
        }
        self.pad_slots = next;
    }

    pub fn connected_pads(&mut self) -> Vec<ConnectedPadMeta> {
        self.sync_connected_pads();
        self.connected_pads
            .iter()
            .map(|e| ConnectedPadMeta {
                uuid_key: e.uuid_key.clone(),
                name: e.name.clone(),
                supports_rumble: e.supports_rumble,
                assigned_port: self
                    .pad_slots
                    .iter()
                    .position(|s| s.id == Some(e.id))
                    .map(|p| p as u8),
            })
            .collect()
    }

    pub fn assign_pad_to_port(&mut self, uuid_key: &str, target_port: Option<u8>) {
        self.sync_connected_pads();
        for slot in &mut self.port_assignments {
            if slot == uuid_key {
                slot.clear();
            }
        }
        if let Some(p) = target_port.filter(|&p| usize::from(p) < MAX_CONTROLLER_PORTS) {
            self.port_assignments[usize::from(p)] = uuid_key.to_owned();
        }
        self.reconcile_port_slots();
    }

    pub fn swap_p1_p2(&mut self) {
        self.sync_connected_pads();
        for port in 0..2 {
            if self.port_assignments[port].is_empty() {
                if let Some(id) = self.pad_slots[port].id {
                    if let Some(entry) = self.connected_pads.iter().find(|e| e.id == id) {
                        self.port_assignments[port] = entry.uuid_key.clone();
                    }
                }
            }
        }
        self.port_assignments.swap(0, 1);
        self.reconcile_port_slots();
    }

    pub fn last_active_pad_uuid(&self) -> Option<&str> {
        self.last_active_pad_uuid.as_deref()
    }

    /// 手柄是否连接（设置页状态徽章）。
    pub fn has_gamepad(&self) -> bool {
        !self.connected_pads.is_empty()
            || self
                .gilrs
                .as_ref()
                .map(|gilrs| gilrs.gamepads().any(|(_, gp)| gp.is_connected()))
                .unwrap_or(false)
    }

    /// P1（或首个已连接手柄）名称（设置页与提示展示）。
    pub fn gamepad_name(&self) -> Option<String> {
        if let Some(p1_id) = self.pad_slots[0].id {
            if let Some(entry) = self.connected_pads.iter().find(|e| e.id == p1_id) {
                return Some(entry.name.clone());
            }
        }
        self.connected_pads
            .first()
            .map(|e| e.name.clone())
            .or_else(|| {
                self.gilrs.as_ref().and_then(|gilrs| {
                    gilrs
                        .gamepads()
                        .find(|(_, gp)| gp.is_connected())
                        .map(|(_, pad)| pad.name().to_owned())
                })
            })
    }

    fn ui_button_action(&self, button: Button) -> Option<&'static str> {
        let code = gamepad_button_code(button)?;
        let overrides = self
            .scoped_pads
            .get(crate::keymap::SCOPE_UI)
            .unwrap_or_else(|| empty_binding_map());
        crate::keymap::resolve_ui_pad_action(code, overrides)
    }

    fn pump_gamepad_events(&mut self, emit_ui_actions: bool) -> Vec<&'static str> {
        use gilrs::{Axis, EventType};
        const REPEAT: Duration = Duration::from_millis(180);
        let mut events = Vec::new();
        let mut topology_changed = false;
        if let Some(gilrs) = &mut self.gilrs {
            while let Some(event) = gilrs.next_event() {
                if matches!(event.event, EventType::Connected | EventType::Disconnected) {
                    topology_changed = true;
                }
                events.push(event);
            }
        }
        if topology_changed {
            self.sync_connected_pads();
        }
        let now = Instant::now();
        let mut actions: Vec<&'static str> = Vec::new();
        for event in events {
            match event.event {
                EventType::ButtonPressed(button, _) => {
                    if let Some(entry) = self.connected_pads.iter().find(|e| e.id == event.id) {
                        self.last_active_pad_uuid = Some(entry.uuid_key.clone());
                    }
                    let slot_idx = self.slot_index_for_pad(event.id);
                    if let Some(slot_idx) = slot_idx {
                        self.pad_slots[slot_idx].raw_buttons |= raw_gamepad_mask(button);
                        if !emit_ui_actions
                            && slot_idx == 0
                            && pause_chord(self.pad_slots[0].raw_buttons, button)
                        {
                            self.pause_requested = true;
                            self.pad_slots[0].raw_buttons &= !(raw_gamepad_mask(Button::Select)
                                | raw_gamepad_mask(Button::Start));
                        }
                    }
                    let allow_ui = self.ui_pad_scope != "p1" || slot_idx == Some(0);
                    if emit_ui_actions && allow_ui {
                        if let Some(action) = self.ui_button_action(button) {
                            if matches!(action, "left" | "right" | "up" | "down") {
                                self.ui_repeat.insert(action, now);
                            }
                            actions.push(action);
                        }
                    }
                }
                EventType::ButtonReleased(button, _) => {
                    let slot_idx = self.slot_index_for_pad(event.id);
                    if let Some(slot_idx) = slot_idx {
                        self.pad_slots[slot_idx].raw_buttons &= !raw_gamepad_mask(button);
                    }
                    if emit_ui_actions {
                        if let Some(action) = self.ui_button_action(button) {
                            self.ui_repeat.remove(action);
                        }
                    }
                }
                EventType::AxisChanged(axis, value, _) => {
                    let slot_idx = self.slot_index_for_pad(event.id);
                    if let Some(slot_idx) = slot_idx {
                        let slot = &mut self.pad_slots[slot_idx];
                        match axis {
                            Axis::LeftStickX => slot.lx = value,
                            Axis::LeftStickY => slot.ly = value,
                            Axis::RightStickX => slot.rx = value,
                            Axis::RightStickY => slot.ry = value,
                            _ => {}
                        }
                    }
                    let allow_ui = self.ui_pad_scope != "p1" || slot_idx == Some(0);
                    if emit_ui_actions && allow_ui {
                        let (negative, positive) = match axis {
                            Axis::LeftStickX => ("left", "right"),
                            Axis::LeftStickY => ("down", "up"),
                            _ => continue,
                        };
                        let dz = self.deadzone.max(0.2);
                        for (action, held) in [(negative, value <= -dz), (positive, value >= dz)] {
                            if !held {
                                self.ui_repeat.remove(action);
                            } else if let std::collections::hash_map::Entry::Vacant(entry) =
                                self.ui_repeat.entry(action)
                            {
                                entry.insert(now);
                                actions.push(action);
                            }
                        }
                    }
                }
                EventType::Disconnected => {
                    self.connected_pads.retain(|e| e.id != event.id);
                    if let Some(pos) = self.pad_slots.iter().position(|s| s.id == Some(event.id)) {
                        self.pad_slots[pos] = PadSlotState::default();
                        if pos == 0 {
                            self.ui_repeat.clear();
                        }
                    } else if emit_ui_actions {
                        self.ui_repeat.clear();
                    }
                    self.reconcile_port_slots();
                }
                _ => {}
            }
        }
        if emit_ui_actions && actions.is_empty() {
            let mut due: Option<&'static str> = None;
            for (action, last) in self.ui_repeat.iter() {
                if now.duration_since(*last) >= REPEAT {
                    due = Some(action);
                    break;
                }
            }
            if let Some(action) = due {
                self.ui_repeat.insert(action, now);
                actions.push(action);
            }
        }
        actions
    }

    /// 界面导航手柄动作（在非游戏页和暂停时调用；游戏页由 tick 消费同一事件队列）。
    /// 含 180ms 连发节流，并持续同步物理手柄插槽按下/松开状态防止恢复游戏时粘键。
    pub fn ui_gamepad_actions(&mut self) -> Vec<&'static str> {
        self.pump_gamepad_events(true)
    }

    pub fn take_pause_request(&mut self) -> bool {
        std::mem::take(&mut self.pause_requested)
    }

    pub fn clear_desktop(&mut self) {
        self.set_port_rumbles([(0, 0); MAX_CONTROLLER_PORTS]);
        self.ui_repeat.clear();
        for slot in &mut self.pad_slots {
            slot.raw_buttons = 0;
            slot.lx = 0.0;
            slot.ly = 0.0;
            slot.rx = 0.0;
            slot.ry = 0.0;
        }
        self.pause_requested = false;
        self.keyboard = 0;
        self.virtual_buttons = 0;
        self.pending_kb = 0;
        self.pending_virt = 0;
        self.stylus = None;
        self.tap = None;
        self.motion.recenter();
    }

    pub fn touch(&mut self, x: f32, y: f32, down: bool) {
        // Slint 传递显示帧全区域归一化坐标 [0.0, 1.0]，统一映射为 libretro [-32767, 32767]。
        // 越界坐标（例如 (-1, -1) 或离开区域）表示指针已离开，清空状态。
        let in_bounds = (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y);
        let next = in_bounds.then(|| PointerInput {
            x: (x * 65534.0 - 32767.0).round().clamp(-32767.0, 32767.0) as i16,
            y: (y * 65534.0 - 32767.0).round().clamp(-32767.0, 32767.0) as i16,
            pressed: down,
        });
        self.stylus = next;
        if down {
            if let Some(pt) = next {
                self.tap = Some(pt);
            }
        }
    }

    /// 按测试与直传需要输入默认 "snes" 键盘或按活跃平台解析。
    pub fn set_keyboard_key(&mut self, key: &str, pressed: bool) {
        let scope = if self.active_platform.is_empty() {
            "snes".to_owned()
        } else {
            self.active_platform.clone()
        };
        self.set_keyboard_key_for(&scope, key, pressed);
    }

    /// 改键捕获模式：读取下一个按下的物理手柄键编码（清空普通导航缓冲）。
    pub fn poll_captured_gamepad_button(&mut self) -> Option<&'static str> {
        let mut topology_changed = false;
        let mut captured = None;
        if let Some(gilrs) = self.gilrs.as_mut() {
            while let Some(event) = gilrs.next_event() {
                if matches!(event.event, EventType::Connected | EventType::Disconnected) {
                    topology_changed = true;
                }
                if let EventType::ButtonPressed(button, _) = event.event {
                    if let Some(entry) = self.connected_pads.iter().find(|e| e.id == event.id) {
                        self.last_active_pad_uuid = Some(entry.uuid_key.clone());
                    }
                    if let Some(code) = gamepad_button_code(button) {
                        captured = Some(code);
                        break;
                    }
                }
            }
        }
        if topology_changed {
            self.sync_connected_pads();
        }
        if captured.is_some() {
            self.ui_repeat.clear();
        }
        captured
    }

    /// 纯单核心键盘映射（互不继承全局/其它核心），并同步直传 core keyboard callback。
    pub fn set_keyboard_key_for(&mut self, platform: &str, key: &str, pressed: bool) {
        let overrides = self
            .scoped_keys
            .get(platform)
            .unwrap_or_else(|| empty_binding_map());
        let bit = crate::keymap::resolve_scope_bit(platform, key, overrides)
            .map(|b| 1u16 << b)
            .unwrap_or(0);
        if pressed {
            self.keyboard |= bit;
            self.pending_kb |= bit;
        } else {
            self.keyboard &= !bit;
        }
        crate::libretro::send_keyboard_event(pressed, key);
    }

    fn slot_index_for_pad(&mut self, id: GamepadId) -> Option<usize> {
        if let Some(pos) = self.pad_slots.iter().position(|s| s.id == Some(id)) {
            return Some(pos);
        }
        self.sync_connected_pads();
        if let Some(pos) = self.pad_slots.iter().position(|s| s.id == Some(id)) {
            return Some(pos);
        }
        if let Some(free) = self.pad_slots.iter().position(|s| s.id.is_none()) {
            self.pad_slots[free] = PadSlotState {
                id: Some(id),
                ..Default::default()
            };
            return Some(free);
        }
        None
    }

    pub fn poll(&mut self) -> u16 {
        let platform = if self.active_platform.is_empty() {
            "snes".to_owned()
        } else {
            self.active_platform.clone()
        };
        self.poll_for(&platform)
    }

    pub fn poll_for(&mut self, platform: &str) -> u16 {
        self.poll_ports(platform)[0].buttons
    }

    pub fn poll_ports(
        &mut self,
        platform: &str,
    ) -> [crate::libretro::ControllerInput; MAX_CONTROLLER_PORTS] {
        let _ = self.pump_gamepad_events(false);

        let pad_overrides = self
            .scoped_pads
            .get(platform)
            .unwrap_or_else(|| empty_binding_map());
        let kb_extra = self.keyboard | std::mem::take(&mut self.pending_kb);
        let virt_extra = self.virtual_buttons | std::mem::take(&mut self.pending_virt);
        let right_stick_as_motion = self.motion.right_stick_as_motion();
        let mut out =
            [crate::libretro::ControllerInput::default(); MAX_CONTROLLER_PORTS];
        for (idx, dst) in out.iter_mut().enumerate() {
            let slot = self.pad_slots[idx];
            let pad_bits = resolve_gamepad_bits(platform, slot.raw_buttons, pad_overrides);
            let kb_for_port = if self.keyboard_port == Some(idx as u8) {
                kb_extra
            } else {
                0
            };
            let virt_for_port = if idx == 0 { virt_extra } else { 0 };
            dst.buttons = pad_bits | kb_for_port | virt_for_port;
            dst.lx = normalize_axis_with_deadzone(slot.lx, self.deadzone, false);
            dst.ly = normalize_axis_with_deadzone(slot.ly, self.deadzone, true);
            if idx == 0 && right_stick_as_motion {
                dst.rx = 0;
                dst.ry = 0;
            } else {
                dst.rx = normalize_axis_with_deadzone(slot.rx, self.deadzone, false);
                dst.ry = normalize_axis_with_deadzone(slot.ry, self.deadzone, true);
            }
        }
        out
    }
}

fn resolve_gamepad_bits(
    platform: &str,
    raw_buttons: u16,
    overrides: &BTreeMap<String, String>,
) -> u16 {
    crate::keymap::resolve_scope_gamepad_bits(platform, raw_buttons, overrides)
}

fn pause_chord(buttons: u16, pressed: Button) -> bool {
    let chord = raw_gamepad_mask(Button::Select) | raw_gamepad_mask(Button::Start);
    pressed == Button::Mode || buttons & chord == chord
}

fn gamepad_button_code(button: Button) -> Option<&'static str> {
    Some(match button {
        Button::South => "south",
        Button::East => "east",
        Button::Select => "select",
        Button::Start => "start",
        Button::DPadUp => "dpad_up",
        Button::DPadDown => "dpad_down",
        Button::DPadLeft => "dpad_left",
        Button::DPadRight => "dpad_right",
        Button::West => "west",
        Button::North => "north",
        Button::LeftTrigger => "l1",
        Button::RightTrigger => "r1",
        Button::LeftTrigger2 => "l2",
        Button::RightTrigger2 => "r2",
        Button::LeftThumb => "l3",
        Button::RightThumb => "r3",
        _ => return None,
    })
}

fn raw_gamepad_mask(button: Button) -> u16 {
    button_bit(button)
}

fn button_bit(button: Button) -> u16 {
    match button {
        Button::South => 1 << 8,
        Button::East => 1 << 0,
        Button::Select => 1 << 2,
        Button::Start => 1 << 3,
        Button::DPadUp => 1 << 4,
        Button::DPadDown => 1 << 5,
        Button::DPadLeft => 1 << 6,
        Button::DPadRight => 1 << 7,
        Button::West => 1 << 1,
        Button::North => 1 << 9,
        Button::LeftTrigger => 1 << 10,
        Button::RightTrigger => 1 << 11,
        Button::LeftTrigger2 => 1 << 12,
        Button::RightTrigger2 => 1 << 13,
        Button::LeftThumb => 1 << 14,
        Button::RightThumb => 1 << 15,
        _ => 0,
    }
}

// choose_rom（rfd 文件对话框）已迁至应用层 crates/retrobox-app/src/main.rs——
// 文件选择是应用交互关切，不属于运行时（阶段 D 拆分，ARC-003）。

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
    speed: u32,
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
            audio: AudioOutput::new(),
            input: InputPoller::new(),
            loader,
            sim: None,
            speed: 1,
            reset_epoch: std::sync::atomic::AtomicU64::new(1),
            sync_frame_seq: 0,
        }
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
        self.speed = speed.clamp(1, 4);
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
        if let Some(remote) = &self.remote {
            return remote.sram_snapshot();
        }
        let core = self.active_core()?;
        let guard = Self::lock_core_bounded(&core, Duration::from_millis(250)).ok()?;
        unsafe { guard.sram_snapshot() }
    }

    pub fn restore_sram(&self, data: &[u8]) -> bool {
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
        (self.input.poll(), self.input.tap.take().or(self.input.stylus))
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
            self.input.clear_desktop();
            self.audio.flush();
        }
        self.platform = prepared.platform.clone();
        self.input.set_active_platform(prepared.platform);
        self.active_game_id = Some(prepared.game_id);
        self.bump_reset_epoch();
    }

    /// 当前平台的默认键盘键位（基线 + 平台专属键）。
    pub fn set_keyboard_key(&mut self, key: &str, pressed: bool) {
        let platform = self.platform.clone();
        self.input.set_keyboard_key_for(&platform, key, pressed);
        if let Some(remote) = &self.remote {
            remote.push_key_event(pressed, key);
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
        self.input.clear_desktop();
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
        if self.has_game() {
            self.input.clear_desktop();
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
        let _ = crate::libretro::set_core_option(key, value);
        if let Some(remote) = &self.remote {
            remote.set_core_option(key, value)
        } else {
            Ok(())
        }
    }

    pub fn reset_core_options(&self) {
        crate::libretro::reset_core_options();
        if let Some(remote) = &self.remote {
            let _ = remote.reset_core_options();
        }
    }

    pub fn set_internal_resolution(&self, platform: &str, scale: u32) -> Result<bool, String> {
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

    pub fn set_controller_port_device(&self, port: u32, device_id: u32) -> bool {
        if let Some(remote) = &self.remote {
            return remote.set_controller_port_device(port, device_id);
        }
        if let Some(core) = self.active_core() {
            if let Ok(guard) = Self::lock_core_bounded(&core, Duration::from_millis(250)) {
                return guard.set_controller_port_device(port, device_id);
            }
        }
        false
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

    /// 阶段 4：主计时器每次进入「可游玩」状态时调用——没 sim 就起一个并恢复运行。
    pub fn ensure_sim(&mut self) {
        if !self.has_game() {
            return;
        }
        if let Some(remote) = &self.remote {
            if !remote.is_sim_active() {
                remote.set_speed(self.speed);
                remote.start_sim();
            } else {
                remote.set_paused(false);
            }
            return;
        }
        if let Some(sim) = &self.sim {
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
        self.audio.push(&frame.audio, frame.sample_rate);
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
            None => None,
        })
    }

    /// 阶段 4：UI 线程的每 tick 入口（零拷贝 `IOSurfaceID` 或 RGBA 缓冲）。
    ///
    /// 无论远程隔离进程还是后台模拟线程：只把输入送进去，非阻塞取回最新帧——
    /// **UI 主线程绝不调 retro_run、绝不阻塞 IPC、绝不等 GPU**。
    pub fn tick_delivered(&mut self) -> Result<Option<DeliveredFrame>, String> {
        if !self.has_game() {
            return Ok(None);
        }
        let ports = self.input.poll_ports(&self.platform);
        let point = self.input.tap.take().or(self.input.stylus);
        if let Some(remote) = self.remote.clone() {
            if remote.is_sim_active() {
                remote.send_inputs(&ports, point);
                if remote.sensor_active_mask() != 0 {
                    let sensors = self.input.step_motion();
                    remote.set_sensors(&sensors);
                }
                remote.set_pacing_offset_ns(self.audio.pacing_offset_ns());
                let mut picture = None;
                let nominal_fps = self.core_fps().unwrap_or(60.0) as f32;
                let reset_epoch = self.current_reset_epoch();
                while let Some(frame) = remote.try_frame() {
                    if let Some(pic) = self.consume_sim_frame(frame, nominal_fps, reset_epoch) {
                        picture = Some(pic);
                    }
                }
                self.input.set_port_rumbles(remote.port_rumbles());
                return Ok(picture);
            }
        }
        if let Some(sim) = self.sim.take() {
            sim.send_inputs(ports, point);
            if crate::libretro::sensor_active_mask() != 0 {
                let sensors = self.input.step_motion();
                sim.send_sensors(sensors);
            }
            sim.set_pacing_offset_ns(self.audio.pacing_offset_ns());
            let mut picture = None;
            let nominal_fps = self.core_fps().unwrap_or(60.0) as f32;
            let reset_epoch = self.current_reset_epoch();
            while let Some(frame) = sim.try_frame() {
                if let Some(pic) = self.consume_sim_frame(frame, nominal_fps, reset_epoch) {
                    picture = Some(pic);
                }
            }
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
        let (frame, audio) = unsafe { core.run_frame() };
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
        self.audio.push(&audio.samples, rate);
        let reset_epoch = self.current_reset_epoch();
        Ok(frame.map(|frame| {
            self.display_aspect = if frame.rotation % 2 == 1 && aspect > 0. { 1. / aspect } else { aspect };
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
                    frame.width,
                    frame.height,
                ),
                aspect_ratio: self.display_aspect,
                crop_px: 0,
                aux_depth: None,
                aux_motion_vectors: None,
            });
            if frame.io_surface_id != 0 {
                DeliveredFrame::NativeIOSurface {
                    surface_id: frame.io_surface_id,
                    width: frame.width,
                    height: frame.height,
                    lease: retain_iosurface_lease(frame.io_surface_id),
                }
            } else {
                let (rgba, w, h) = frame_into_rgba(frame);
                DeliveredFrame::Rgba(Arc::new(rgba), w, h)
            }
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
    let extracted = if path_ref
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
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

    #[test]
    fn quick_input_survives_one_frame_and_clears() {
        assert!(!pause_chord(button_bit(Button::Start), Button::Start));
        assert!(pause_chord(button_bit(Button::Start) | button_bit(Button::Select), Button::Select));
        assert!(pause_chord(0, Button::Mode));
        let mut input = InputPoller::new_headless();
        for (key, bit) in [("enter", 3), ("q", 10), ("e", 11), ("x", 0)] {
            input.set_keyboard_key(key, true);
            assert_eq!(input.poll(), 1 << bit);
            input.set_keyboard_key(key, false);
            assert_eq!(input.poll(), 0);
        }
        input.set_keyboard_key("J", true);
        input.set_keyboard_key("j", false);
        assert_eq!(input.poll(), 1 << 8);
        assert_eq!(input.poll(), 0);
        input.touch(0.5, 0.5, true);
        input.touch(0.5, 0.5, false);
        assert_eq!(
            input.tap.take(),
            Some(PointerInput {
                x: 0,
                y: 0,
                pressed: true
            })
        );
        assert_eq!(
            input.stylus,
            Some(PointerInput {
                x: 0,
                y: 0,
                pressed: false
            })
        );
        input.touch(0.0, 0.75, true);
        assert_eq!(
            input.stylus,
            Some(PointerInput {
                x: -32767,
                y: 16384,
                pressed: true
            })
        );
        input.touch(-1.0, -1.0, false);
        assert_eq!(input.stylus, None);
        input.touch(1.1, 0.5, true);
        assert_eq!(input.stylus, None);
        input.set_keyboard_key("up", true);
        input.clear_desktop();
        assert_eq!(input.poll(), 0);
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
fn resamples_stereo_without_merging_channels() {
    let mut q = StereoQueue {
        rate: 32768.0,
        ..Default::default()
    };
    q.frames.resize(32770, [1200, -800]);
    for _ in 0..48000 {
        assert_eq!(q.next_frame(48000.0), [1200, -800]);
    }
    assert!((2..=3).contains(&q.frames.len()));
    assert_eq!(q.audible, 48000);
}

#[test]
fn platform_key_defaults_and_unsupported_save_state() {
    let mut input = InputPoller::new_headless();
    // PS2 平台专属：1 = L2（bit 12）
    input.set_keyboard_key_for("ps2", "1", true);
    assert_eq!(input.poll(), 1 << 12);
    input.set_keyboard_key_for("ps2", "1", false);
    assert_eq!(input.poll(), 0);
    // NES 没有 L2 概念，数字键不应映射到 joypad 位
    input.set_keyboard_key_for("nes", "1", true);
    assert_eq!(input.poll(), 0);
    input.set_keyboard_key_for("nes", "1", false);
    input.clear_desktop();

    // 无游戏时 Runtime 报告不支持即时存档（退出流程走直接退出分支）
    let rt = Runtime::new(|_| Err("no core".into()));
    assert!(!rt.supports_save_state());
}

#[test]
fn per_platform_gamepad_and_keyboard_bindings_apply_independently() {
    let mut input = InputPoller::new_headless();
    let mut scoped_keys = BTreeMap::new();
    let mut arcade_keys = BTreeMap::new();
    arcade_keys.insert("a".into(), "space".into());
    scoped_keys.insert("arcade".into(), arcade_keys);
    let mut ui_keys = BTreeMap::new();
    ui_keys.insert("a".into(), "f9".into());
    scoped_keys.insert(crate::keymap::SCOPE_UI.into(), ui_keys);

    let mut scoped_pads = BTreeMap::new();
    let mut n64_pad = BTreeMap::new();
    n64_pad.insert("b".into(), "east".into()); // N64 A (BIT_B) <- physical East
    n64_pad.insert("a".into(), "north".into()); // 释放默认 east 给 b
    scoped_pads.insert("n64".into(), n64_pad);

    input.set_scoped_bindings(scoped_keys, scoped_pads);

    // 模拟按下物理手柄 South (BIT_A=8), East (BIT_B=0) 与 L2 (BIT_L2=12)
    input.pad_slots[0].raw_buttons = button_bit(Button::South) | button_bit(Button::LeftTrigger2);
    // NES 独立默认：Nintendo 菱形 A=East, B=South, 且无 L2 → South 映射 BIT_B (0), 不受 UI 或其它核心影响
    assert_eq!(input.poll_for("nes"), 1 << 0);
    // PS2 独立默认：Cross (BIT_B) = South, L2 = L2 → South(0) + L2(12)
    assert_eq!(input.poll_for("ps2"), (1 << 0) | (1 << 12));
    // N64 使用自身自定义：physical East -> BIT_B (0), South 未被 n64 分配，L2 -> L2 (12)
    input.pad_slots[0].raw_buttons = button_bit(Button::East) | button_bit(Button::LeftTrigger2);
    assert_eq!(input.poll_for("n64"), (1 << 0) | (1 << 12));

    // 键盘同理：Arcade 自定义 space -> A (bit 8)；NES 不继承 Arcade 或 UI
    input.pad_slots[0].raw_buttons = 0;
    input.set_keyboard_key_for("arcade", "space", true);
    assert_eq!(input.poll_for("arcade"), 1 << 8);
    input.set_keyboard_key_for("arcade", "space", false);
    input.set_keyboard_key_for("nes", "space", true);
    assert_eq!(input.poll_for("nes"), 0);
    input.set_keyboard_key_for("nes", "space", false);
    input.set_keyboard_key_for("nes", "j", true);
    assert_eq!(input.poll_for("nes"), 1 << 8);
}

#[test]
fn cached_core_caps_avoid_mutex_and_reset_on_unload() {
    let mut rt = Runtime::new(|_| Err("no core".into()));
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
fn unload_game_flushes_audio_and_stops_rumble_for_parked_and_regular_platforms() {
    let mut rt = Runtime::new(|_| Err("no core".into()));
    rt.platform = "nds".into();
    rt.active_game_id = Some("nds-game".into());
    rt.loaded_games.insert("nds".into(), "nds-game".into());
    rt.audio.push(&[1200, -1200, 1400, -1400], 32768.0);
    rt.input.set_rumble(30_000, 15_000);
    assert_eq!(rt.input.rumble_state(), (30_000, 15_000));

    rt.unload_game();

    assert!(!rt.has_game());
    assert_eq!(rt.input.rumble_state(), (0, 0));
    assert_eq!(rt.audio.pacing_offset_ns(), 0);
    // 驻留核心保留已装载槽位，但其音频/震动必须被彻底清空。
    assert!(rt.loaded_games.contains_key("nds"));
    let mut guard = rt.audio.queue.lock().unwrap();
    assert!(guard.frames.is_empty());
    assert_eq!(guard.last_sample, [0, 0]);
    assert_eq!(guard.next_frame(48_000.0), [0, 0]);
}

#[test]
fn stereo_queue_drc_smooth_underrun_and_rumble_toggle_gate() {
    let mut q = StereoQueue {
        rate: 48_000.0,
        audible: 10,
        last_sample: [1600, -1600],
        ..Default::default()
    };
    // Underrun decays smoothly rather than hard-cutting straight to [0, 0].
    let decayed = q.next_frame(48_000.0);
    assert_eq!(decayed, [1500, -1500]);
    assert_eq!(q.underruns, 1);

    // High buffer fill speeds consumption slightly; low fill slows slightly.
    assert!(StereoQueue::compute_drc_skew(4800, 48_000.0) > 0.0);
    assert!(StereoQueue::compute_drc_skew(400, 48_000.0) < 0.0);
    q.drc_skew = StereoQueue::compute_drc_skew(4800, 48_000.0);
    assert!(q.effective_step(48_000.0) > 1.0);
    q.drc_skew = StereoQueue::compute_drc_skew(400, 48_000.0);
    assert!(q.effective_step(48_000.0) < 1.0);

    assert_eq!(compute_drc_offset_ns(4800, 48_000.0, false), 0);
    assert!(compute_drc_offset_ns(4800, 48_000.0, true) > 0);
    assert!(compute_drc_offset_ns(400, 48_000.0, true) < 0);

    let mut input = InputPoller::new_headless();
    input.set_rumble(50_000, 20_000);
    assert_eq!(input.rumble_state(), (50_000, 20_000));
    input.set_rumble_enabled(false);
    assert_eq!(input.rumble_state(), (0, 0));
    input.set_rumble(50_000, 20_000);
    assert_eq!(input.rumble_state(), (0, 0));
    input.set_rumble_enabled(true);
    input.set_rumble(12_000, 8_000);
    assert_eq!(input.rumble_state(), (12_000, 8_000));
}

#[test]
fn normalize_axis_applies_deadzone_and_inverts_libretro_y_axis() {
    assert_eq!(normalize_axis_with_deadzone(0.20, 0.35, false), 0);
    assert_eq!(normalize_axis_with_deadzone(-0.35, 0.35, true), 0);
    // Full X tilt: +1.0 -> +32767, -1.0 -> -32767
    assert_eq!(normalize_axis_with_deadzone(1.0, 0.35, false), i16::MAX);
    assert_eq!(normalize_axis_with_deadzone(-1.0, 0.35, false), -i16::MAX);
    // Full Y tilt (gilrs +1.0 up -> Libretro -32767 up; -1.0 down -> +32767 down)
    assert_eq!(normalize_axis_with_deadzone(1.0, 0.35, true), -i16::MAX);
    assert_eq!(normalize_axis_with_deadzone(-1.0, 0.35, true), i16::MAX);
    // Mid-range rescaled smoothly above deadzone rather than snapping immediately.
    let mid = normalize_axis_with_deadzone(0.675, 0.35, false);
    assert!(
        (15_500..=17_200).contains(&mid),
        "expected ~0.5x max magnitude after deadzone rescaling, got {mid}"
    );
}

#[test]
fn input_poller_routes_dual_sticks_and_keyboard_per_port() {
    let mut poller = InputPoller::new_headless();
    poller.pad_slots[0].lx = 1.0;
    poller.pad_slots[0].ly = 1.0; // gilrs up
    poller.pad_slots[0].rx = -1.0;
    poller.pad_slots[0].ry = -1.0; // gilrs down
    poller.pad_slots[1].raw_buttons = button_bit(Button::South); // P2 South -> WiiU B (bit 0)
    poller.pad_slots[1].rx = 1.0;
    poller.set_keyboard_key_for("wiiu", "j", true); // A on P1 by default

    let ports = poller.poll_ports("wiiu");
    assert_eq!(ports[0].buttons, 1 << 8);
    assert_eq!((ports[0].lx, ports[0].ly), (i16::MAX, -i16::MAX));
    assert_eq!((ports[0].rx, ports[0].ry), (-i16::MAX, i16::MAX));
    assert_eq!(ports[1].buttons, 1 << 0);
    assert_eq!((ports[1].rx, ports[1].ry), (i16::MAX, 0));
    assert_eq!(ports[2].buttons, 0);
    assert_eq!(ports[3].buttons, 0);

    // 切换键盘输出到 P2 (index=1)，并验证 P1 不再收到键盘按键
    poller.set_keyboard_port(Some(1));
    let p2_ports = poller.poll_ports("wiiu");
    assert_eq!(p2_ports[0].buttons, 0);
    assert_eq!(p2_ports[1].buttons, (1 << 0) | (1 << 8));

    // 禁用键盘注入后两者均为空
    poller.set_keyboard_port(None);
    let no_kb = poller.poll_ports("wiiu");
    assert_eq!(no_kb[0].buttons, 0);
    assert_eq!(no_kb[1].buttons, 1 << 0);
}

#[test]
fn motion_engine_mouse_hotkey_right_stick_tilt_and_shake() {
    let mut poller = InputPoller::new_headless();
    poller.set_motion_mode(MotionInputMode::MouseHotkey);
    poller.set_mouse_tilt_active(true);
    poller.set_mouse_tilt_pos(1.0, 0.25); // tilt +X, -Y
    let s = poller.step_motion();
    assert!(s[0][0] > 5.0, "expected positive accel X on right tilt: {:?}", s[0]);
    assert!(s[0][2] < -2.0, "expected negative accel Z on top tilt: {:?}", s[0]);

    // 切换为右摇杆体感模式后，右摇杆倾斜驱动传感器且不再透传普通 rx/ry
    poller.set_mouse_tilt_active(false);
    poller.set_motion_mode(MotionInputMode::RightStickTilt);
    poller.pad_slots[0].rx = 0.85;
    poller.pad_slots[0].ry = -0.8;
    let ports = poller.poll_ports("wiiu");
    assert_eq!((ports[0].rx, ports[0].ry), (0, 0));
    let s_stick = poller.step_motion();
    assert!(s_stick[0][0] > 5.0);

    // 触发摇一摇脉冲
    poller.trigger_shake();
    let s_shake = poller.step_motion();
    assert!(s_shake[0][0].abs() > 10.0 || s_shake[0][1] > 10.0);
}

#[test]
fn per_port_rumble_tracks_four_ports_independently() {
    let mut poller = InputPoller::new_headless();
    poller.set_port_rumbles([(10_000, 1_000), (20_000, 2_000), (30_000, 3_000), (0, 500)]);
    assert_eq!(poller.rumble_state(), (10_000, 1_000));
    assert_eq!(
        poller.port_rumble_states(),
        [(10_000, 1_000), (20_000, 2_000), (30_000, 3_000), (0, 500)]
    );
    poller.set_rumble_enabled(false);
    assert_eq!(poller.port_rumble_states(), [(0, 0); MAX_CONTROLLER_PORTS]);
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
