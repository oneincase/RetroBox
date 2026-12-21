#![allow(dead_code)]

use crate::libretro::{LibretroNesCore, VideoFrame};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use gilrs::{Button, EventType, Gilrs};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::{
    collections::VecDeque,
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

    pub fn upload(&mut self, frame: &VideoFrame) -> Result<Image, String> {
        let rgba = xrgb8888_to_rgba(frame);
        if self.texture.is_none() || self.width != frame.width || self.height != frame.height {
            self.texture = Some(self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("retrobox-nes-frame"),
                size: wgpu::Extent3d {
                    width: frame.width,
                    height: frame.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            }));
            self.width = frame.width;
            self.height = frame.height;
        }
        self.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: self.texture.as_ref().unwrap(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(4 * frame.width),
                rows_per_image: Some(frame.height),
            },
            wgpu::Extent3d {
                width: frame.width,
                height: frame.height,
                depth_or_array_layers: 1,
            },
        );
        Ok(image_from_rgba(frame.width, frame.height, &rgba))
    }
}

fn image_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Image {
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    pixels.make_mut_bytes().copy_from_slice(rgba);
    Image::from_rgba8(pixels)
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
        }
    }

    pub fn clear_desktop(&mut self) {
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
                }
                if let EventType::ButtonReleased(button, _) = event.event {
                    self.buttons &= !button_bit(button);
                }
            }
        }
        self.buttons | self.keyboard | std::mem::take(&mut self.pending)
    }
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

pub fn choose_nes_rom() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("NES / NDS ROM", &["nes", "fds", "unf", "unif", "nds"])
        .pick_file()
}

pub struct Runtime {
    pub nes_core: Option<LibretroNesCore>,
    pub parked_nds: Option<String>,
    pub nds_core: Option<LibretroNesCore>,
    pub active_game_id: Option<String>,
    pub platform: String,
    pub video: Option<WgpuVideo>,
    pub audio: AudioOutput,
    pub input: InputPoller,
}

impl Runtime {
    pub fn has_game(&self) -> bool {
        self.active_game_id.is_some()
    }

    pub fn load_rom(
        &mut self,
        path: impl AsRef<std::path::Path>,
        game_id: String,
    ) -> Result<(), String> {
        let core = self
            .nes_core
            .as_mut()
            .ok_or_else(|| "NES core is not configured".to_owned())?;
        if self.platform == "nes" {
            self.active_game_id = None;
        }
        unsafe { core.load_rom(path) }?;
        self.platform = "nes".into();
        self.active_game_id = Some(game_id);
        Ok(())
    }

    pub fn load_nds_rom(
        &mut self,
        path: impl AsRef<std::path::Path>,
        game_id: String,
    ) -> Result<(), String> {
        if self.parked_nds.as_ref() == Some(&game_id) {
            self.platform = "nds".into();
            self.active_game_id = self.parked_nds.take();
            self.restart();
            return Ok(());
        }
        self.parked_nds = None;
        let core = self
            .nds_core
            .as_mut()
            .ok_or_else(|| "NDS core is not configured".to_owned())?;
        if self.platform == "nds" {
            self.active_game_id = None;
        }
        unsafe { core.load_nds_rom(path) }?;
        self.platform = "nds".into();
        self.active_game_id = Some(game_id);
        Ok(())
    }

    pub fn unload_game(&mut self) {
        // melonDS currently aborts inside retro_unload_game on macOS after a
        // running frame. Keep its session alive until the process exits. A
        // subsequent load_nds_rom call still unloads the previous cartridge
        // before loading the next one.
        if self.platform != "nds" {
            if let Some(core) = self.nes_core.as_mut() {
                unsafe {
                    core.unload_rom();
                }
            }
        }
        if self.platform == "nds" {
            self.parked_nds = self.active_game_id.take();
        }
        self.active_game_id = None;
    }

    pub fn identity(&self) -> Option<&str> {
        self.active_core().map(|c| c.identity.as_str())
    }
    pub fn restart(&mut self) {
        if self.has_game() {
            self.input.clear_desktop();
            self.audio.flush();
            if let Some(core) = self.active_core() {
                unsafe { core.restart() };
            }
        }
    }
    pub fn load_state(&self, bytes: &[u8]) -> Result<(), String> {
        self.active_core()
            .ok_or_else(|| "NES core is not configured".to_owned())
            .and_then(|core| unsafe { core.unserialize_state(bytes) })
    }

    pub fn serialize_state(&self) -> Result<Vec<u8>, String> {
        self.active_core()
            .ok_or_else(|| "Libretro core is not configured".to_owned())
            .and_then(|core| unsafe { core.serialize_state() })
    }

    pub fn has_libretro_core(&self) -> bool {
        self.active_core().is_some()
    }

    fn active_core(&self) -> Option<&LibretroNesCore> {
        match self.platform.as_str() {
            "nds" => self.nds_core.as_ref(),
            _ => self.nes_core.as_ref(),
        }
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
        self.audio.push(
            &audio.samples,
            if self.platform == "nds" {
                32768.0
            } else {
                44100.0
            },
        );
        frame
            .map(|frame| {
                let rgba = xrgb8888_to_rgba(&frame);
                if let Some(video) = self.video.as_mut() {
                    match video.upload(&frame) {
                        Ok(image) => Ok(image),
                        Err(error) => {
                            eprintln!("RetroBox wgpu upload failed, using Slint fallback: {error}");
                            Ok(image_from_rgba(frame.width, frame.height, &rgba))
                        }
                    }
                } else {
                    eprintln!("RetroBox wgpu unavailable, using Slint video fallback");
                    Ok(image_from_rgba(frame.width, frame.height, &rgba))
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
        let mut input = InputPoller {
            gilrs: None,
            buttons: 0,
            keyboard: 0,
            pending: 0,
            stylus: None,
            tap: None,
        };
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
