#![allow(dead_code)]

use crate::libretro::{LibretroCore, PixelFormat, VideoFrame};
use crate::platforms;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use gilrs::{Button, EventType, Gilrs};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub struct WgpuVideo {
    device: wgpu::Device,
    queue: wgpu::Queue,
    texture: Option<wgpu::Texture>,
    width: u32,
    height: u32,
}

impl WgpuVideo {
    pub fn new() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::default());
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .ok_or_else(|| "no compatible wgpu adapter found".to_owned())?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
                .map_err(|e| e.to_string())?;
        Ok(Self {
            device,
            queue,
            texture: None,
            width: 0,
            height: 0,
        })
    }

    pub fn upload(&mut self, rgba: &[u8], width: u32, height: u32) -> Result<Image, String> {
        if self.texture.is_none() || self.width != width || self.height != height {
            self.texture = Some(self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("retrobox-nes-frame"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            }));
            self.width = width;
            self.height = height;
        }
        self.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: self.texture.as_ref().unwrap(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        Ok(image_from_rgba(width, height, rgba))
    }
}

pub fn image_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Image {
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    pixels.make_mut_bytes().copy_from_slice(rgba);
    Image::from_rgba8(pixels)
}

/// 把核心帧转换为 RGBA 并按 SET_ROTATION 转正，返回（像素, 宽, 高）。
/// 竖屏街机游戏（CPS1 射击等）在核心内部横躺渲染，旋转值逐帧跟随核心报告。
pub fn frame_to_rgba(frame: &VideoFrame) -> (Vec<u8>, u32, u32) {
    let mut rgba = match frame.format {
        PixelFormat::Xrgb8888 => xrgb8888_to_rgba(frame),
        PixelFormat::Rgb565 => rgb565_to_rgba(frame),
    };
    rotate_rgba(&mut rgba, frame.width, frame.height, frame.rotation)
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

fn xrgb8888_to_rgba(frame: &VideoFrame) -> Vec<u8> {
    let mut output = vec![0u8; frame.width as usize * frame.height as usize * 4];
    for y in 0..frame.height as usize {
        let source = &frame.pixels[y * frame.pitch..y * frame.pitch + frame.width as usize * 4];
        let destination =
            &mut output[y * frame.width as usize * 4..(y + 1) * frame.width as usize * 4];
        for (src, dst) in source.chunks_exact(4).zip(destination.chunks_exact_mut(4)) {
            dst.copy_from_slice(&[src[2], src[1], src[0], 255]);
        }
    }
    output
}

fn rgb565_to_rgba(frame: &VideoFrame) -> Vec<u8> {
    let stride = frame.width as usize * 2;
    let mut output = vec![0u8; frame.width as usize * frame.height as usize * 4];
    for y in 0..frame.height as usize {
        let row = y * frame.pitch;
        let destination =
            &mut output[y * frame.width as usize * 4..(y + 1) * frame.width as usize * 4];
        for (index, dst) in destination.chunks_exact_mut(4).enumerate() {
            let offset = row + index * 2;
            if offset + 1 >= frame.pixels.len() {
                break;
            }
            let pixel = u16::from_le_bytes([frame.pixels[offset], frame.pixels[offset + 1]]);
            let red = ((pixel >> 11) & 0x1F) as u8;
            let green = ((pixel >> 5) & 0x3F) as u8;
            let blue = (pixel & 0x1F) as u8;
            dst.copy_from_slice(&[
                (red << 3) | (red >> 2),
                (green << 2) | (green >> 4),
                (blue << 3) | (blue >> 2),
                255,
            ]);
        }
        let _ = stride;
    }
    output
}

#[derive(Default)]
struct StereoQueue {
    frames: VecDeque<[i16; 2]>,
    phase: f64,
    rate: f64,
    audible: usize,
}
impl StereoQueue {
    fn next_frame(&mut self, output_rate: f64) -> [i16; 2] {
        if self.frames.len() < 2 {
            return [0, 0];
        }
        let a = self.frames[0];
        let b = self.frames[1];
        let result = std::array::from_fn(|i| {
            (a[i] as f64 + self.phase * (b[i] as f64 - a[i] as f64)) as i16
        });
        self.phase += self.rate / output_rate;
        while self.phase >= 1.0 {
            self.frames.pop_front();
            self.phase -= 1.0;
        }
        if result != [0, 0] {
            self.audible += 1;
        }
        result
    }
}

pub struct AudioOutput {
    queue: Arc<Mutex<StereoQueue>>,
    _stream: Option<cpal::Stream>,
}

impl AudioOutput {
    pub fn new() -> Self {
        let queue = Arc::new(Mutex::new(StereoQueue::default()));
        let stream = build_audio_stream(Arc::clone(&queue))
            .map_err(|e| eprintln!("Audio init failed: {e}"))
            .ok();
        if let Some(stream) = &stream {
            if let Err(e) = stream.play() {
                eprintln!("Audio playback failed: {e}");
            }
        }
        Self {
            queue,
            _stream: stream,
        }
    }

    pub fn push(&self, samples: &[i16], rate: f64) {
        let mut queue = self.queue.lock().unwrap();
        if queue.rate != rate {
            *queue = StereoQueue {
                rate,
                ..Default::default()
            };
        }
        queue
            .frames
            .extend(samples.chunks_exact(2).map(|s| [s[0], s[1]]));
        let excess = queue.frames.len().saturating_sub(rate as usize / 8);
        queue.frames.drain(..excess);
    }

    pub fn flush(&self) {
        let mut queue = self.queue.lock().unwrap();
        queue.frames.clear();
        queue.phase = 0.0;
    }
    pub fn audible_frames(&self) -> usize {
        self.queue.lock().unwrap().audible
    }
}

fn build_audio_stream(queue: Arc<Mutex<StereoQueue>>) -> Result<cpal::Stream, String> {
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
                move |data: &mut [f32], _| fill_audio(data, channels, &queue, output_rate),
                error,
                None,
            )
            .map_err(|e| e.to_string()),
        cpal::SampleFormat::I16 => device
            .build_output_stream(
                &config.into(),
                move |data: &mut [i16], _| fill_audio(data, channels, &queue, output_rate),
                error,
                None,
            )
            .map_err(|e| e.to_string()),
        cpal::SampleFormat::U16 => device
            .build_output_stream(
                &config.into(),
                move |data: &mut [u16], _| fill_audio(data, channels, &queue, output_rate),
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
) {
    let mut queue = queue.lock().unwrap();
    for frame in data.chunks_mut(channels) {
        let pair = queue.next_frame(output_rate);
        for (i, output) in frame.iter_mut().enumerate() {
            let value = if channels == 1 {
                ((pair[0] as i32 + pair[1] as i32) / 2) as i16
            } else {
                pair.get(i).copied().unwrap_or(0)
            };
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

pub struct InputPoller {
    gilrs: Option<Gilrs>,
    buttons: u16,
    keyboard: u16,
    pending: u16,
    stylus: Option<(i16, i16)>,
    tap: Option<(i16, i16)>,
    /// 界面导航：按住的手柄动作 → 上次触发时间（连发节流 180ms）
    ui_repeat: std::collections::HashMap<&'static str, std::time::Instant>,
    pause_requested: bool,
}

impl InputPoller {
    pub fn new() -> Self {
        Self {
            gilrs: Gilrs::new().ok(),
            buttons: 0,
            keyboard: 0,
            pending: 0,
            stylus: None,
            tap: None,
            ui_repeat: std::collections::HashMap::new(),
            pause_requested: false,
        }
    }

    /// 手柄是否连接（设置页状态徽章）。
    pub fn has_gamepad(&self) -> bool {
        self.gilrs
            .as_ref()
            .map(|gilrs| gilrs.gamepads().next().is_some())
            .unwrap_or(false)
    }

    fn ui_button_action(button: Button) -> Option<&'static str> {
        match button {
            Button::South => Some("confirm"),
            Button::East => Some("back"),
            Button::West => Some("secondary"),
            Button::North => Some("tertiary"),
            Button::LeftTrigger => Some("shoulder-left"),
            Button::RightTrigger => Some("shoulder-right"),
            Button::LeftTrigger2 => Some("trigger-left"),
            Button::RightTrigger2 => Some("trigger-right"),
            Button::Start => Some("menu"),
            Button::DPadUp => Some("up"),
            Button::DPadDown => Some("down"),
            Button::DPadLeft => Some("left"),
            Button::DPadRight => Some("right"),
            _ => None,
        }
    }

    /// 界面导航手柄动作（在非游戏页和暂停时调用；游戏页由 tick 消费同一事件队列）。
    /// 含 180ms 连发节流。
    pub fn ui_gamepad_actions(&mut self) -> Vec<&'static str> {
        use gilrs::{Axis, EventType};
        const REPEAT: std::time::Duration = std::time::Duration::from_millis(180);
        let Some(gilrs) = &mut self.gilrs else {
            return Vec::new();
        };
        let now = std::time::Instant::now();
        let mut actions: Vec<&'static str> = Vec::new();
        while let Some(event) = gilrs.next_event() {
            match event.event {
                EventType::ButtonPressed(button, _) => {
                    if let Some(action) = Self::ui_button_action(button) {
                        if matches!(action, "left" | "right" | "up" | "down") {
                            self.ui_repeat.insert(action, now);
                        }
                        actions.push(action);
                    }
                }
                EventType::ButtonReleased(button, _) => {
                    if let Some(action) = Self::ui_button_action(button) {
                        self.ui_repeat.remove(action);
                    }
                }
                EventType::AxisChanged(axis, value, _) => {
                    let (negative, positive) = match axis {
                        Axis::LeftStickX => ("left", "right"),
                        Axis::LeftStickY => ("down", "up"),
                        _ => continue,
                    };
                    for (action, held) in [(negative, value <= -0.5), (positive, value >= 0.5)] {
                        if !held {
                            self.ui_repeat.remove(action);
                        } else if let std::collections::hash_map::Entry::Vacant(entry) = self.ui_repeat.entry(action) {
                            entry.insert(now);
                            actions.push(action);
                        }
                    }
                }
                EventType::Disconnected => self.ui_repeat.clear(),
                _ => {}
            }
        }
        if actions.is_empty() {
            // 连发：按住方向每 180ms 重发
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

    pub fn take_pause_request(&mut self) -> bool {
        std::mem::take(&mut self.pause_requested)
    }

    pub fn clear_desktop(&mut self) {
        self.ui_repeat.clear();
        self.buttons = 0;
        self.pause_requested = false;
        self.keyboard = 0;
        self.pending = 0;
        self.stylus = None;
        self.tap = None;
    }
    pub fn touch(&mut self, x: f32, y: f32, down: bool) {
        // Slint reports lower-screen fractions, melonDS expects full-frame coordinates.
        self.stylus = if down && (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y) {
            Some((
                (x * 65536.0 - 32768.0).max(-32767.0) as i16,
                (y * 32768.0) as i16,
            ))
        } else {
            None
        };
        if down {
            self.tap = self.stylus;
        }
    }
    /// Feed the desktop keyboard into the same libretro joypad bitset as a
    /// controller. This makes the NDS boot menu and games usable without a
    /// physical gamepad.
    pub fn set_keyboard_key(&mut self, key: &str, pressed: bool) {
        let bit = match key.to_ascii_lowercase().as_str() {
            "up" | "w" => 1 << 4,
            "down" | "s" => 1 << 5,
            "left" | "a" => 1 << 6,
            "right" | "d" => 1 << 7,
            "j" | "z" => 1 << 8,
            "k" | "x" => 1 << 0,
            "u" => 1 << 9,
            "i" => 1 << 1,
            "q" => 1 << 10,
            "e" => 1 << 11,
            "enter" => 1 << 3,
            "backspace" => 1 << 2,
            _ => 0,
        };
        if pressed {
            self.keyboard |= bit;
            self.pending |= bit;
        } else {
            self.keyboard &= !bit;
        }
    }
    pub fn poll(&mut self) -> u16 {
        if let Some(gilrs) = &mut self.gilrs {
            while let Some(event) = gilrs.next_event() {
                if let EventType::ButtonPressed(button, _) = event.event {
                    self.buttons |= button_bit(button);
                    if pause_chord(self.buttons, button) {
                        self.pause_requested = true;
                        self.buttons &= !(button_bit(Button::Select) | button_bit(Button::Start));
                    }
                }
                if let EventType::ButtonReleased(button, _) = event.event {
                    self.buttons &= !button_bit(button);
                }
            }
        }
        self.buttons | self.keyboard | std::mem::take(&mut self.pending)
    }
}

fn pause_chord(buttons: u16, pressed: Button) -> bool {
    let chord = button_bit(Button::Select) | button_bit(Button::Start);
    pressed == Button::Mode || buttons & chord == chord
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
        _ => 0,
    }
}

pub fn choose_rom() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Supported ROM", platforms::SUPPORTED_EXTENSIONS)
        .pick_file()
}

#[path = "core_process.rs"]
pub mod core_process;

pub struct Runtime {
    pub remote: Option<Arc<core_process::Remote>>,
    pub frame_pending: bool,
    /// 已加载的平台核心，按平台 id 缓存；首次用到该平台时惰性创建。
    pub cores: HashMap<String, LibretroCore>,
    /// 每平台当前已装载的游戏 id（unload 后移除；驻留会话保留）。
    pub loaded_games: HashMap<String, String>,
    // melonDS 的 retro_reset 也会重新装卡，重启时改用首次装卡后的内存快照。
    boot_states: HashMap<String, Vec<u8>>,
    pub active_game_id: Option<String>,
    pub platform: String,
    pub video: Option<WgpuVideo>,
    pub audio: AudioOutput,
    pub input: InputPoller,
    pub loader: fn(&platforms::PlatformProfile) -> Result<LibretroCore, String>,
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // 应用退出时也不能调用驻留核心的 retro_unload_game。
        for (id, core) in self.cores.drain() {
            if platforms::profile_for(&id).is_some_and(|p| p.parked_unload)
                && self.loaded_games.contains_key(&id)
            {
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
            video: WgpuVideo::new().ok(),
            audio: AudioOutput::new(),
            input: InputPoller::new(),
            loader,
        }
    }

    pub fn next_input(&mut self) -> (u16, Option<(i16, i16)>) {
        (self.input.poll(), self.input.tap.take().or(self.input.stylus))
    }

    pub fn has_game(&self) -> bool {
        self.active_game_id.is_some()
    }

    pub fn platform_profile(&self) -> Option<&'static platforms::PlatformProfile> {
        platforms::profile_for(&self.platform)
    }

    fn ensure_core(&mut self, platform_id: &str) -> Result<&mut LibretroCore, String> {
        if !self.cores.contains_key(platform_id) {
            let profile = platforms::profile_for(platform_id)
                .ok_or_else(|| format!("unsupported platform: {platform_id}"))?;
            let core = (self.loader)(profile)?;
            self.cores.insert(platform_id.to_owned(), core);
        }
        self.cores
            .get_mut(platform_id)
            .ok_or_else(|| "core slot missing".to_owned())
    }

    pub fn load_rom(
        &mut self,
        path: impl AsRef<std::path::Path>,
        platform_id: &str,
        game_id: String,
    ) -> Result<(), String> {
        let bytes = std::fs::read(path.as_ref()).map_err(|e| e.to_string())?;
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
        // 已装卡状态随核心保留，切换平台、拒绝换卡都不能丢失它。
        if profile.parked_unload {
            if let Some(loaded) = self.loaded_games.get(profile.id) {
                if loaded != &game_id {
                    return Err(format!(
                        "{} 核心限制：更换游戏前请完全退出应用后重新启动。",
                        profile.display_name
                    ));
                }
                self.restore_boot(profile.id)?;
                self.input.clear_desktop();
                self.audio.flush();
                self.platform = profile.id.to_owned();
                self.active_game_id = Some(game_id);
                return Ok(());
            }
        }
        if self.platform == profile.id {
            self.active_game_id = None;
        }
        let core = self.ensure_core(profile.id)?;
        unsafe { core.load_prepared(path, bytes)? };
        if profile.parked_unload {
            if let Ok(state) = unsafe { core.serialize_state() } {
                self.boot_states.insert(profile.id.to_owned(), state);
            }
        }
        self.loaded_games
            .insert(profile.id.to_owned(), game_id.clone());
        self.platform = profile.id.to_owned();
        self.active_game_id = Some(game_id);
        Ok(())
    }

    pub fn unload_game(&mut self) {
        let parked_unload = self
            .platform_profile()
            .is_some_and(|profile| profile.parked_unload);
        if self.active_game_id.take().is_some() && !parked_unload {
            if let Some(core) = self.cores.get_mut(&self.platform) {
                unsafe { core.unload_rom() };
                self.loaded_games.remove(&self.platform);
            }
        }
    }

    fn restore_boot(&self, platform: &str) -> Result<(), String> {
        let error = "核心无法恢复初始状态，请重新启动应用";
        let core = self.cores.get(platform).ok_or(error)?;
        let state = self.boot_states.get(platform).ok_or(error)?;
        unsafe { core.unserialize_state(state) }.map_err(|_| error.to_owned())?;
        core.activate_video();
        Ok(())
    }

    pub fn identity(&self) -> Option<&str> {
        self.remote.as_ref().map(|c| c.identity.as_str())
            .or_else(|| self.active_core().map(|c| c.identity.as_str()))
    }
    pub fn restart(&mut self) -> Result<(), String> {
        if self.has_game() {
            self.input.clear_desktop();
            self.audio.flush();
            if self.platform_profile().is_some_and(|p| p.parked_unload) {
                return self.restore_boot(&self.platform);
            }
            if let Some(core) = self.active_core() {
                unsafe { core.restart() };
            }
        }
        Ok(())
    }
    pub fn load_state(&self, bytes: &[u8]) -> Result<(), String> {
        self.active_core()
            .ok_or_else(|| "core is not configured".to_owned())
            .and_then(|core| unsafe { core.unserialize_state(bytes) })
    }

    pub fn serialize_state(&self) -> Result<Vec<u8>, String> {
        self.active_core()
            .ok_or_else(|| "core is not configured".to_owned())
            .and_then(|core| unsafe { core.serialize_state() })
    }

    pub fn has_libretro_core(&self) -> bool {
        self.remote.is_some() || self.active_core().is_some()
    }

    fn active_core(&self) -> Option<&LibretroCore> {
        self.cores.get(&self.platform)
    }

    pub fn tick(&mut self) -> Result<Option<Image>, String> {
        if !self.has_game() {
            return Ok(None);
        }
        let buttons = self.input.poll();
        let point = self.input.tap.take().or(self.input.stylus);
        let Some(core) = self.active_core() else {
            return Ok(None);
        };
        core.set_input(buttons);
        core.set_pointer(point);
        let (frame, audio) = unsafe { core.run_frame() };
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
        self.audio.push(&audio.samples, rate);
        frame
            .map(|frame| {
                let (rgba, width, height) = frame_to_rgba(&frame);
                if let Some(video) = self.video.as_mut() {
                    match video.upload(&rgba, width, height) {
                        Ok(image) => Ok(image),
                        Err(error) => {
                            eprintln!("RetroBox wgpu upload failed, using Slint fallback: {error}");
                            Ok(image_from_rgba(width, height, &rgba))
                        }
                    }
                } else {
                    eprintln!("RetroBox wgpu unavailable, using Slint video fallback");
                    Ok(image_from_rgba(width, height, &rgba))
                }
            })
            .transpose()
    }
}

#[cfg(test)]
mod desktop_tests {
    use super::*;
    #[test]
    fn quick_input_survives_one_frame_and_clears() {
        assert!(!pause_chord(button_bit(Button::Start), Button::Start));
        assert!(pause_chord(button_bit(Button::Start) | button_bit(Button::Select), Button::Select));
        assert!(pause_chord(0, Button::Mode));
        let mut input = InputPoller {
            gilrs: None,
            buttons: 0,
            keyboard: 0,
            pending: 0,
            stylus: None,
            tap: None,
            ui_repeat: std::collections::HashMap::new(),
            pause_requested: false,
        };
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
        input.touch(0.0, 0.0, false);
        assert_eq!(input.tap.take(), Some((0, 16384)));
        assert_eq!(input.stylus, None);
        input.touch(0.0, 0.0, true);
        assert_eq!(input.stylus, Some((-32767, 0)));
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
    let mut rgba: Vec<u8> = [1u8, 2, 3, 4].iter().flat_map(|p| pixel(*p)).collect();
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
