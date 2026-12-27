//! 立体声重采样、音频时钟偏差控制和 cpal 输出。
use super::*;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicUsize, Ordering};

#[derive(Default)]
struct StereoQueue {
    frames: VecDeque<[i16; 2]>,
    phase: f64,
    rate: f64,
    audible: usize,
    last_sample: [i16; 2],
    drc_skew: f64,
    // Android may request several large AAudio bursts before the next NES frame.
    // Hold the first buffer until enough real samples are queued.
    priming: bool,
    callback_ticks: u64,
    underruns: u64,
    overruns: u64,
}
impl StereoQueue {
    fn target_frames(rate: f64) -> f64 {
        let r = rate.max(4000.0);
        let seconds = if cfg!(target_os = "android") { 0.080 } else { 0.050 };
        (r * seconds).clamp(512.0, r / 8.0)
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
        if self.priming {
            if self.frames.len() < Self::target_frames(self.rate) as usize {
                return [0, 0];
            }
            self.priming = false;
        }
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
        Self::with_device(true)
    }

    pub(super) fn with_device(enabled: bool) -> Self {
        let queue = Arc::new(Mutex::new(StereoQueue::default()));
        let volume = Arc::new(AtomicU32::new(100));
        let muted = Arc::new(AtomicBool::new(false));
        let stream = if enabled {
            build_audio_stream(
            Arc::clone(&queue),
            Arc::clone(&volume),
            Arc::clone(&muted),
        )
        .map_err(|e| eprintln!("Audio init failed: {e}"))
        .ok()
        } else { None };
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

    pub fn buffered_frames(&self) -> usize {
        self.queue.lock().unwrap().frames.len()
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
            queue.priming = cfg!(target_os = "android");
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

    /// Progress even during silence. A disconnected device stops requesting samples.
    pub fn callback_frames(&self) -> u64 {
        self.queue.lock().unwrap().callback_ticks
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




#[test]
fn startup_preroll_preserves_first_sample_until_target_fill() {
    let mut q = StereoQueue { rate: 48_000.0, priming: true, ..Default::default() };
    let target = StereoQueue::target_frames(q.rate) as usize;
    q.frames.resize(target - 1, [700, -200]);
    assert_eq!(q.next_frame(q.rate), [0, 0]);
    assert_eq!(q.frames.len(), target - 1);
    q.frames.push_back([0, 0]);
    assert_eq!(q.next_frame(q.rate), [700, -200]);
    assert!(!q.priming);
    assert_eq!(q.underruns, 0);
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
fn unload_game_flushes_audio_and_stops_rumble_for_parked_and_regular_platforms() {
    let mut rt = Runtime::new_headless(|_| Err("no core".into()));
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
