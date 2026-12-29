//! 立体声重采样、音频时钟偏差控制和 cpal 输出。
use super::*;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicUsize, Ordering};

// Optional acceptance instrumentation. Fixed capacity, no allocations or IPC
// in the device callback. Sequence numbers mark the first sample of a batch.
struct PlayoutProbe {
    consumed: u64,
    pending: VecDeque<(u64, u64)>,
    ready: VecDeque<(u64, Instant)>,
}

impl PlayoutProbe {
    const CAP: usize = 128;

    fn new() -> Self {
        Self {
            consumed: 0,
            pending: VecDeque::with_capacity(Self::CAP),
            ready: VecDeque::with_capacity(Self::CAP),
        }
    }

    fn mark(&mut self, seq: u64, ahead: usize) {
        if self.pending.len() < Self::CAP {
            self.pending.push_back((seq, self.consumed + ahead as u64));
        }
    }

    fn advance(&mut self, count: usize, output: Instant, offset: usize, rate: f64) {
        self.consumed += count as u64;
        while self.pending.front().is_some_and(|&(_, pos)| pos < self.consumed) {
            let (seq, _) = self.pending.pop_front().unwrap();
            if self.ready.len() < Self::CAP {
                self.ready.push_back((seq, output + Duration::from_secs_f64(offset as f64 / rate)));
            }
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum LocalTiming {
    #[default]
    Standard,
    Flash,
    Citra,
}

#[derive(Default)]
struct StereoQueue {
    probe: Option<PlayoutProbe>,
    frames: VecDeque<[i16; 2]>,
    phase: f64,
    rate: f64,
    audible: usize,
    last_sample: [i16; 2],
    drc_skew: f64,
    // Android may request several large AAudio bursts before the next NES frame.
    // Hold the first buffer until enough real samples are queued.
    priming: bool,
    netplay: bool,
    timing: LocalTiming,
    generation: u64,
    fade_in: usize,
    playing: bool,
    discontinuity: bool,
    rebuffering: bool,
    jitter_reserve: bool,
    deep_reserve: bool,
    stable_frames: usize,
    starvation_events: u64,
    callback_ticks: u64,
    underruns: u64,
    overruns: u64,
}
impl StereoQueue {
    fn clear_playback(&mut self) {
        self.jitter_reserve = false;
        self.deep_reserve = false;
        self.stable_frames = 0;
        self.priming = self.netplay || self.timing != LocalTiming::Standard || cfg!(target_os = "android");
        self.rebuffering = false;
        self.frames.clear();
        if let Some(probe) = &mut self.probe {
            probe.pending.clear();
        }
        self.phase = 0.0;
        self.fade_in = 0;
        self.playing = false;
        self.discontinuity = false;
        self.drc_skew = 0.0;
        self.last_sample = [0, 0];
    }

    fn max_capacity(rate: f64, netplay: bool) -> usize {
        let divisor = if !netplay && cfg!(target_os = "android") {
            4
        } else {
            8
        };
        (rate.max(4000.0) as usize / divisor).max(1024)
    }

    fn target_frames(rate: f64, netplay: bool) -> f64 {
        let r = rate.max(4000.0);
        let seconds = if cfg!(target_os = "android") {
            0.080
        } else if netplay {
            0.084 // Includes the most recent audio batch.
        } else {
            0.050
        };
        (r * seconds).clamp(512.0, (r / 8.0).max(512.0))
    }

    fn citra(&self) -> bool {
        !self.netplay && self.timing == LocalTiming::Citra
    }

    fn playback_target(&self) -> f64 {
        if self.citra() {
            (self.rate * 0.080).max(512.0)
        } else if self.jitter_reserve {
            let target = if self.deep_reserve { 0.108 } else { 0.096 };
            (self.rate * target).max(512.0)
        } else {
            Self::target_frames(self.rate, self.netplay)
        }
    }

    fn compute_drc_skew(buffered_frames: usize, target: f64) -> f64 {
        let fill_err = (((buffered_frames as f64) - target) / target).clamp(-1.0, 1.0);
        fill_err * 0.005
    }

    fn effective_step(&self, output_rate: f64) -> f64 {
        (self.rate * (1.0 + self.drc_skew)) / output_rate.max(4000.0)
    }

    fn next_frame(&mut self, output_rate: f64) -> [i16; 2] {
        self.callback_ticks = self.callback_ticks.saturating_add(1);
        if self.priming {
            // Start after about four 60 Hz frames. After a real gap, refill to
            // the full DRC target before consuming again.
            let target = if self.netplay && !self.rebuffering {
                (self.rate * 0.064).max(2.0)
            } else {
                self.playback_target()
            };
            if self.frames.len() >= target as usize {
                if self.rebuffering {
                    self.fade_in = (output_rate * 0.003).round() as usize;
                }
                self.priming = false;
                self.rebuffering = false;
            } else if !self.rebuffering {
                return [0, 0];
            }
        }
        if self.frames.len() < 2 || self.rebuffering {
            if self.playing && !self.rebuffering {
                self.starvation_events = self.starvation_events.saturating_add(1);
                self.rebuffering = true;
                self.priming = true;
            }
            if self.netplay || self.audible > 0 {
                self.underruns = self.underruns.saturating_add(1);
            }
            // 欠载时按 15/16 平滑衰减到静音，消除硬切零点的爆音脉冲。
            self.last_sample = [
                (i32::from(self.last_sample[0]) * 15 / 16) as i16,
                (i32::from(self.last_sample[1]) * 15 / 16) as i16,
            ];
            return self.last_sample;
        }
        if self.discontinuity {
            self.fade_in = (output_rate * 0.003).round() as usize;
            self.discontinuity = false;
        }
        self.playing = true;
        let a = self.frames[0];
        let b = self.frames[1];
        let mut result: [i16; 2] = std::array::from_fn(|i| {
            (a[i] as f64 + self.phase * (b[i] as f64 - a[i] as f64)) as i16
        });
        self.phase += self.effective_step(output_rate);
        while self.phase >= 1.0 {
            self.frames.pop_front();
            self.phase -= 1.0;
        }
        if self.fade_in > 0 {
            // Resume from the decayed output, never from a discontinuous full-scale sample.
            let length = (output_rate * 0.003).round().max(1.0);
            self.fade_in -= 1;
            let gain = (1.0 - self.fade_in as f64 / length).max(0.0);
            for (sample, previous) in result.iter_mut().zip(self.last_sample) {
                *sample = (previous as f64 + gain * (*sample as f64 - previous as f64)) as i16;
            }
        }
        self.last_sample = result;
        if result != [0, 0] {
            self.audible += 1;
        }
        result
    }
}

pub(crate) fn compute_drc_offset_ns(buffered_frames: usize, target: f64, audio_active: bool) -> i64 {
    if !audio_active {
        return 0;
    }
    let err = (((buffered_frames as f64) - target) / target).clamp(-1.0, 1.0);
    (err * 1_200_000.0).round() as i64
}

fn enqueue(queue: &mut StereoQueue, samples: &[i16], rate: f64, device: bool) -> i64 {
    let nominal_rate = rate.max(4000.0);
    if (queue.rate - nominal_rate).abs() > 1.0 {
        queue.clear_playback();
        queue.rate = nominal_rate;
    }
    // A low-water crossing after startup predicts that a later scheduling gap
    // could exhaust the normal target. Grow through DRC, without stopping playback.
    if queue.netplay && (!queue.priming || queue.rebuffering) {
        let buffered = queue.frames.len() as f64 / nominal_rate;
        if buffered < 0.040 {
            // A single mild dip should not add 24 ms for the entire hold.
            // Repeated dips and real starvation still get the full reserve.
            queue.deep_reserve = queue.jitter_reserve || queue.rebuffering || buffered < 0.025;
            queue.jitter_reserve = true;
            queue.stable_frames = 0;
        } else if queue.jitter_reserve {
            // A short second dip restarts the hold. Measure stable media time,
            // not wall time spent paused. DRC drains the reserve without drops.
            if buffered < 0.055 {
                queue.stable_frames = 0;
            } else {
                queue.stable_frames = queue.stable_frames.saturating_add(samples.len() / 2);
                if queue.stable_frames >= (nominal_rate * 5.0) as usize {
                    queue.deep_reserve = false;
                }
                if queue.stable_frames >= (nominal_rate * 12.0) as usize {
                    queue.jitter_reserve = false;
                    queue.stable_frames = 0;
                }
            }
        }
    }
    queue
        .frames
        .extend(samples.chunks_exact(2).map(|s| [s[0], s[1]]));
    let max_cap = if queue.citra() {
        (nominal_rate * 0.200) as usize
    } else if queue.jitter_reserve {
        ((nominal_rate * 0.150) as usize).max(1024)
    } else {
        StereoQueue::max_capacity(nominal_rate, queue.netplay)
    };
    let excess = queue.frames.len().saturating_sub(max_cap);
    if excess > 0 {
        queue.overruns = queue.overruns.saturating_add(excess as u64);
        queue.frames.drain(..excess);
        // A hard capacity cut can splice opposite waveform peaks together.
        queue.discontinuity = queue.playing && !queue.netplay;
    }
    let active = device && queue.callback_ticks > 0;
    let target = queue.playback_target();
    queue.drc_skew = if active {
        StereoQueue::compute_drc_skew(queue.frames.len(), target)
    } else {
        0.0
    };
    let offset = compute_drc_offset_ns(queue.frames.len(), target, active);
    if active && queue.citra() {
        // Citra runs until it submits a video frame. Multiple DSP blocks can
        // arrive per call. Let the device drain excess PCM without pitch shifts.
        let ahead = (queue.frames.len() as f64 - target) / nominal_rate;
        if ahead > 0.0 {
            return offset.max((ahead * 0.30 * 1e9).min(12_000_000.0) as i64);
        }
    }
    offset
}

// The device stays on its owner thread. Only this match may feed its queue.
pub(super) struct LanAudioFeed {
    queue: Arc<Mutex<StereoQueue>>,
    submitted: Arc<AtomicUsize>,
    generation: u64,
    device: bool,
    last_seq: u64,
}

impl LanAudioFeed {
    pub(super) fn submit(&self, seq: u64, pcm: &[i16], rate: f64) -> i64 {
        if seq > self.last_seq || pcm.is_empty() {
            return 0;
        }
        let mut q = self.queue.lock().unwrap();
        if !q.netplay || self.generation != q.generation {
            return 0;
        }
        self.submitted.fetch_add(pcm.len() / 2, Ordering::Relaxed);
        let offset = enqueue(&mut q, pcm, rate, self.device);
        let ahead = q.frames.len().saturating_sub(pcm.len() / 2);
        if let Some(probe) = &mut q.probe {
            probe.mark(seq, ahead);
        }
        offset
    }

    pub(super) fn pause(&self) {
        let mut q = self.queue.lock().unwrap();
        if q.netplay && q.generation == self.generation {
            q.clear_playback();
        }
    }
}

pub struct AudioOutput {
    queue: Arc<Mutex<StereoQueue>>,
    volume: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    _stream: Option<cpal::Stream>,
    submitted_frames: Arc<AtomicUsize>,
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
            submitted_frames: Arc::new(AtomicUsize::new(0)),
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
        self.push_for_platform(samples, rate, "");
    }

    pub fn push_for_platform(&self, samples: &[i16], rate: f64, platform: &str) {
        let mut queue = self.queue.lock().unwrap();
        // Flash can stall while ActionScript or vector rendering runs. Prime
        // before playback and reuse the fade-in after a genuine underrun.
        let timing = match platform {
            "flash" => LocalTiming::Flash,
            "3ds" => LocalTiming::Citra,
            _ => LocalTiming::Standard,
        };
        if queue.timing != timing {
            queue.timing = timing;
            queue.clear_playback();
        }
        self.submitted_frames.fetch_add(samples.len() / 2, Ordering::Relaxed);
        let offset = enqueue(&mut queue, samples, rate, self._stream.is_some());
        self.pacing_offset_ns.store(offset, Ordering::Relaxed);
    }

    /// Reset playback and per-match fault counters atomically on attach/rematch.
    pub fn set_netplay(&self, enabled: bool) {
        let mut queue = self.queue.lock().unwrap();
        if enabled || queue.netplay {
            queue.generation = queue.generation.wrapping_add(1);
            queue.netplay = enabled;
            queue.underruns = 0;
            queue.overruns = 0;
            queue.starvation_events = 0;
            self.clear_queue(&mut queue);
        }
    }

    pub(super) fn lan_feed(&self, last_seq: u64) -> LanAudioFeed {
        LanAudioFeed {
            queue: self.queue.clone(),
            submitted: self.submitted_frames.clone(),
            generation: self.queue.lock().unwrap().generation,
            device: self._stream.is_some(),
            last_seq,
        }
    }

    pub fn starvation_events(&self) -> u64 {
        self.queue.lock().unwrap().starvation_events
    }

    pub fn flush(&self) {
        self.clear_queue(&mut self.queue.lock().unwrap());
    }

    fn clear_queue(&self, queue: &mut StereoQueue) {
        self.pacing_offset_ns.store(0, Ordering::Relaxed);
        queue.clear_playback();
    }
    /// Stereo frames accepted from the core, independent of output hardware playback.
    pub fn submitted_frames(&self) -> usize {
        self.submitted_frames.load(Ordering::Relaxed)
    }

    /// Enable bounded timing markers for a diagnostic match.
    pub fn enable_playout_probe(&self) {
        self.queue.lock().unwrap().probe = Some(PlayoutProbe::new());
    }

    /// CPAL's estimated device time of each batch's first consumed sample.
    pub fn take_playout(&self) -> Option<(u64, Instant)> {
        self.queue.lock().unwrap().probe.as_mut()?.ready.pop_front()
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
                move |data: &mut [f32], info| {
                    fill_audio(data, channels, &queue, output_rate, &volume, &muted, info)
                },
                error,
                None,
            )
            .map_err(|e| e.to_string()),
        cpal::SampleFormat::I16 => device
            .build_output_stream(
                &config.into(),
                move |data: &mut [i16], info| {
                    fill_audio(data, channels, &queue, output_rate, &volume, &muted, info)
                },
                error,
                None,
            )
            .map_err(|e| e.to_string()),
        cpal::SampleFormat::U16 => device
            .build_output_stream(
                &config.into(),
                move |data: &mut [u16], info| {
                    fill_audio(data, channels, &queue, output_rate, &volume, &muted, info)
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
    info: &cpal::OutputCallbackInfo,
) {
    let entered = Instant::now();
    let gain = if muted.load(Ordering::Relaxed) {
        0
    } else {
        volume.load(Ordering::Relaxed).min(100) as i32
    };
    let mut queue = queue.lock().unwrap();
    let timing = info.timestamp();
    let output = timing.playback.duration_since(&timing.callback)
        .and_then(|delay| entered.checked_add(delay));
    for (index, frame) in data.chunks_mut(channels).enumerate() {
        let before = queue.frames.len();
        let pair = queue.next_frame(output_rate);
        let consumed = before - queue.frames.len();
        if let (Some(probe), Some(output)) = (&mut queue.probe, output) {
            probe.advance(consumed, output, index, output_rate);
        }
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
        value as f32 / 32768.0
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
    let target = StereoQueue::target_frames(q.rate, false) as usize;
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
    let target = StereoQueue::target_frames(48_000.0, false);
    assert!(StereoQueue::compute_drc_skew(4800, target) > 0.0);
    assert!(StereoQueue::compute_drc_skew(400, target) < 0.0);
    q.drc_skew = StereoQueue::compute_drc_skew(4800, target);
    assert!(q.effective_step(48_000.0) > 1.0);
    q.drc_skew = StereoQueue::compute_drc_skew(400, target);
    assert!(q.effective_step(48_000.0) < 1.0);

    assert_eq!(compute_drc_offset_ns(4800, target, false), 0);
    assert!(compute_drc_offset_ns(4800, target, true) > 0);
    assert!(compute_drc_offset_ns(400, target, true) < 0);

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
fn lan_primes_recovers_once_and_resets_on_rematch() {
    let output = AudioOutput::with_device(false);
    output.set_netplay(true);
    let rate = 48_000.0;
    output.push(&[1600; 3071 * 2], rate);
    let next = || output.queue.lock().unwrap().next_frame(rate);
    assert_eq!(next(), [0, 0]);
    assert_eq!(output.underruns(), 0);
    output.push(&[1600; 2], rate);
    assert_eq!(next(), [1600; 2]);
    output.queue.lock().unwrap().frames.clear();
    assert_eq!(next(), [1500; 2]);
    let target = (rate * 0.108) as usize;
    output.push(&vec![700; (target - 1) * 2], rate);
    next();
    assert_eq!(output.starvation_events(), 1);
    assert_eq!(output.underruns(), 2);
    output.push(&[700; 2], rate);
    let first = next();
    assert!(first[0] > 700 && first[0] < 1407);
    for _ in 0..144 {
        next();
    }
    assert_eq!(next(), [700; 2]);
    output.flush();
    assert_eq!(next(), [0, 0]);
    assert_eq!(output.underruns(), 2);
    output.push(&[100; 16000], rate);
    assert!(output.overruns() > 0);
    output.set_netplay(true);
    assert_eq!(output.buffered_frames(), 0);
    assert_eq!(output.underruns() + output.overruns() + output.starvation_events(), 0);
    output.set_netplay(false);
    assert!(!output.queue.lock().unwrap().netplay);
    assert_eq!(StereoQueue::max_capacity(48_000.0, true), 6000);
}

#[test]
fn lan_feed_rejects_late_pcm_and_pause_from_previous_match() {
    let audio = AudioOutput::with_device(false);
    audio.set_netplay(true);
    let old = audio.lan_feed(2);
    old.submit(1, &[800; 1600], 48000.0);
    assert_eq!(audio.buffered_frames(), 800);
    old.pause();
    assert_eq!(audio.buffered_frames(), 0);
    old.submit(3, &[800; 1600], 48000.0);
    assert_eq!(audio.submitted_frames(), 800);
    audio.set_netplay(true);
    let current = audio.lan_feed(u64::MAX);
    current.submit(1, &[900; 1600], 48000.0);
    old.submit(2, &[100; 1600], 44100.0);
    old.pause();
    assert_eq!(audio.buffered_frames(), 800);
    assert_eq!(audio.submitted_frames(), 1600);
    audio.set_netplay(false);
    current.submit(2, &[800; 1600], 48000.0);
    assert_eq!(audio.buffered_frames(), 0);
}

#[test]
fn lan_survives_a_55ms_supply_gap_without_repeating_or_silencing_pcm() {
    let audio = AudioOutput::with_device(false);
    audio.set_netplay(true);
    let feed = audio.lan_feed(u64::MAX);
    for seq in 1..=4 {
        feed.submit(seq, &[1234; 1600], 48000.0);
    }
    let mut q = audio.queue.lock().unwrap();
    for _ in 0..2640 {
        assert_eq!(q.next_frame(48000.0), [1234; 2]);
    }
    assert_eq!(q.frames.len(), 560);
    assert_eq!(q.underruns, 0);
}

#[test]
fn lan_low_water_builds_reserve_before_a_second_long_gap() {
    let mut q = StereoQueue { netplay: true, ..Default::default() };
    let rate = 48_000.0;
    let pcm = [900; 800 * 2];
    for _ in 0..5 {
        enqueue(&mut q, &pcm, rate, true);
    }
    assert!(!q.jitter_reserve);
    for _ in 0..3072 { // 64 ms
        assert_eq!(q.next_frame(rate), [900; 2]);
    }
    let mut fraction = 0.0;
    for _ in 0..420 {
        let offset = enqueue(&mut q, &pcm, rate, true);
        assert!(q.jitter_reserve && !q.priming);
        fraction += 800.0 + offset as f64 * rate / 1e9;
        while fraction >= 1.0 {
            q.next_frame(rate);
            fraction -= 1.0;
        }
    }
    enqueue(&mut q, &pcm, rate, true);
    for _ in 0..4368 { // 91 ms
        assert_ne!(q.next_frame(rate), [0, 0]);
    }
    assert_eq!(q.underruns + q.overruns, 0);
    q.clear_playback();
    assert!(!q.jitter_reserve);
}

#[test]
fn lan_reserve_expires_only_after_uninterrupted_healthy_audio() {
    let rate = 48_000.0;
    let mut q = StereoQueue { rate, netplay: true, ..Default::default() };
    let batch = [900; 1600];
    for i in 0..=1440 {
        // Low water at startup, a second moderate dip just before release.
        let depth = match i {
            0 => 1600,
            720 => 2304,
            _ => 4000,
        };
        q.frames.resize(depth, [900; 2]);
        enqueue(&mut q, &batch, rate, true);
        assert_eq!(q.jitter_reserve, i != 1440);
        assert_eq!(q.frames.len(), depth + 800);
    }
    assert_eq!(q.underruns + q.overruns, 0);
    assert_eq!(q.playback_target(), StereoQueue::target_frames(rate, true));
}

#[test]
fn playout_probe_tracks_callback_offsets_and_ignores_priming() {
    let mut probe = PlayoutProbe::new();
    let t = Instant::now();
    probe.mark(1, 0);
    probe.mark(2, 2);
    probe.advance(0, t, 0, 48000.0);
    assert!(probe.ready.is_empty());
    probe.advance(2, t, 48, 48000.0);
    assert_eq!(probe.ready.pop_front(), Some((1, t + Duration::from_millis(1))));
    assert!(probe.ready.is_empty());
    probe.advance(1, t, 96, 48000.0);
    assert_eq!(probe.ready.pop_front(), Some((2, t + Duration::from_millis(2))));
    for i in 0..512 {
        probe.mark(i, 0);
    }
    probe.advance(1, t, 0, 48000.0);
    assert_eq!(probe.ready.len(), PlayoutProbe::CAP);
}

#[test]
fn lan_mild_dip_and_repeated_stalls_have_distinct_reserve_targets() {
    let mut q = StereoQueue { rate: 48000.0, netplay: true, ..Default::default() };
    for expected in [96, 108] {
        q.frames.resize(1440, [100; 2]); // 30 ms left
        enqueue(&mut q, &[100; 1600], 48000.0, true);
        assert_eq!(q.playback_target() as usize, expected * 48);
    }
    for _ in 0..300 {
        q.frames.resize(4000, [100; 2]);
        enqueue(&mut q, &[100; 1600], 48000.0, true);
    }
    assert_eq!(q.playback_target() as usize, 96 * 48);
    assert_eq!(q.underruns + q.overruns, 0);
    q.clear_playback();
    assert!(!q.deep_reserve && !q.jitter_reserve);
}

#[test]
fn flash_primes_and_fades_in_after_a_render_stall() {
    let audio = AudioOutput::with_device(false);
    let batch = [16000; 1600];
    let rate = 48000.0;
    audio.push_for_platform(&batch, rate, "flash");
    assert_eq!(audio.queue.lock().unwrap().next_frame(rate), [0, 0]);
    for _ in 0..4 {
        audio.push_for_platform(&batch, rate, "flash");
    }
    {
        let mut q = audio.queue.lock().unwrap();
        assert_eq!(q.next_frame(rate), [16000; 2]);
        for _ in 0..4400 {
            q.next_frame(rate);
        }
        assert_eq!(q.starvation_events, 1);
        assert_eq!(q.last_sample, [0, 0]);
    }
    audio.push_for_platform(&batch, rate, "flash");
    assert_eq!(audio.queue.lock().unwrap().next_frame(rate), [0, 0]);
    for _ in 0..4 {
        audio.push_for_platform(&batch, rate, "flash");
    }
    {
        let mut q = audio.queue.lock().unwrap();
        assert!((1..200).contains(&q.next_frame(rate)[0]));
        for _ in 0..144 {
            q.next_frame(rate);
        }
        assert_eq!(q.last_sample, [16000; 2]);
    }
    audio.push_for_platform(&batch, rate, "nes");
    assert_eq!(audio.buffered_frames(), 800);
    assert!(audio.queue.lock().unwrap().timing == LocalTiming::Standard);
}

#[test]
fn local_audio_smooths_stalls_and_capacity_cuts_at_core_rates() {
    for rate in [31400.0, 32040.0, 32728.0, 32768.0, 44100.0, 48000.0, 65536.0] {
        let mut q = StereoQueue::default();
        let target = StereoQueue::target_frames(rate, false) as usize;
        let batch = vec![24000; target * 2];
        enqueue(&mut q, &batch, rate, false);
        assert_eq!(q.next_frame(48000.0), [24000; 2]);
        q.frames.clear();
        for _ in 0..240 {
            q.next_frame(48000.0);
        }
        assert_eq!(q.starvation_events, 1);
        enqueue(&mut q, &batch[..batch.len() - 2], rate, false);
        assert_eq!(q.next_frame(48000.0), [0; 2]);
        enqueue(&mut q, &[24000; 2], rate, false);
        assert!((1..200).contains(&q.next_frame(48000.0)[0]));
        for _ in 0..144 {
            q.next_frame(48000.0);
        }
        assert_eq!(q.last_sample, [24000; 2]);
        let cap = StereoQueue::max_capacity(rate, false);
        enqueue(&mut q, &vec![-24000; cap * 2], rate, false);
        assert!(q.overruns > 0);
        assert!(q.next_frame(48000.0)[0] > 23000);
        for _ in 0..144 {
            q.next_frame(48000.0);
        }
        assert_eq!(q.last_sample, [-24000; 2]);
        q.clear_playback();
        q.next_frame(48000.0);
        assert!(!q.rebuffering);
    }
    assert_eq!(f32::from_i16(i16::MIN), -1.0);
}

#[test]
fn citra_bursts_drain_without_sample_drops_or_fast_forward_delays() {
    use crate::sim_thread::compute_paced_frame_duration;
    let mut q = StereoQueue {
        timing: LocalTiming::Citra,
        ..Default::default()
    };
    let rate = 32728.0;
    let base = Duration::from_secs_f64(1.0 / 60.0);
    let mut max_offset = 0;
    let mut device_frames = 0.0;
    // Citra emits multiples of 160 samples, sometimes skipping two calls.
    let bursts = [1120, 480, 480, 1120, 480, 640, 480, 1120, 640, 480, 480, 640, 1600, 0, 0];
    for frames in bursts.into_iter().cycle().take(600) {
        let offset = enqueue(&mut q, &vec![800; frames * 2], rate, true);
        max_offset = max_offset.max(offset);
        let step = compute_paced_frame_duration(base, 1, offset);
        device_frames += step.as_secs_f64() * 48000.0;
        while device_frames >= 1.0 {
            q.next_frame(48000.0);
            device_frames -= 1.0;
        }
    }
    assert!((1_500_001..=12_000_000).contains(&max_offset));
    assert_eq!(compute_paced_frame_duration(base, 2, max_offset), base / 2);
    assert_eq!(q.overruns, 0);
    assert_eq!(q.starvation_events, 0);
    assert!(q.audible > 400000);
}
