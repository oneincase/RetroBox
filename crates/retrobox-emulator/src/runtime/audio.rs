//! 无锁 SPSC 立体声环形缓冲、动态重采样（DRC）与 CPAL/Oboe 实时音频输出。
use super::*;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};

const RING_CAP: usize = 65_536;
const RING_MASK: usize = RING_CAP - 1;
const PROBE_CAP: usize = 128;

#[repr(align(64))]
struct CachePadded<T>(T);

/// 无锁单生产者单消费者（SPSC）立体声环形缓冲，供推流线程与 OS 实时音频回调零锁交互。
struct StereoRing {
    slots: Box<[UnsafeCell<[i16; 2]>]>,
    head: CachePadded<AtomicU64>,
    tail: CachePadded<AtomicU64>,
    min_head: CachePadded<AtomicU64>,
}

// 仅在 SPSC 协议下使用：`tail` 仅由生产者递增，`head` 仅由消费者递增，
// 生产者仅通过 `min_head` 单调抬高下界而不直接读写 `head`，且 `RING_CAP > max_cap`。
unsafe impl Sync for StereoRing {}

impl StereoRing {
    fn new() -> Self {
        let slots = (0..RING_CAP)
            .map(|_| UnsafeCell::new([0i16; 2]))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            slots,
            head: CachePadded(AtomicU64::new(0)),
            tail: CachePadded(AtomicU64::new(0)),
            min_head: CachePadded(AtomicU64::new(0)),
        }
    }

    #[inline]
    fn effective_head(&self) -> u64 {
        self.head
            .0
            .load(Ordering::Acquire)
            .max(self.min_head.0.load(Ordering::Acquire))
    }

    #[inline]
    fn len(&self) -> usize {
        let t = self.tail.0.load(Ordering::Acquire);
        t.saturating_sub(self.effective_head()) as usize
    }

    #[inline]
    fn tail_seq(&self) -> u64 {
        self.tail.0.load(Ordering::Acquire)
    }

    /// 生产者推入交叉立体声样本，返回因物理或逻辑容量裁剪丢弃的帧数。
    fn push_samples(&self, samples: &[i16], max_cap: usize) -> usize {
        let frame_count = samples.len() / 2;
        if frame_count == 0 {
            return 0;
        }
        let t = self.tail.0.load(Ordering::Relaxed);
        let h_raw = self.head.0.load(Ordering::Acquire);
        let mh = self.min_head.0.load(Ordering::Acquire);
        let eff_h = h_raw.max(mh);

        let free_phys = RING_CAP.saturating_sub(t.saturating_sub(h_raw) as usize);
        let mut overrun = 0usize;
        let skip_frames = frame_count.saturating_sub(free_phys);
        overrun = overrun.saturating_add(skip_frames);

        let write_frames = frame_count - skip_frames;
        let src_pairs = &samples[skip_frames * 2..];
        for i in 0..write_frames {
            let idx = (t as usize + i) & RING_MASK;
            unsafe {
                *self.slots[idx].get() = [src_pairs[i * 2], src_pairs[i * 2 + 1]];
            }
        }
        let new_t = t + write_frames as u64;
        self.tail.0.store(new_t, Ordering::Release);

        let cap = max_cap.min(RING_CAP - 1).max(1);
        let buffered = new_t.saturating_sub(eff_h) as usize;
        if buffered > cap {
            let excess = buffered - cap;
            let trim_to = new_t - cap as u64;
            self.min_head.0.fetch_max(trim_to, Ordering::AcqRel);
            overrun = overrun.saturating_add(excess);
        }
        overrun
    }

    #[inline]
    fn clear(&self) -> u64 {
        let t = self.tail.0.load(Ordering::Relaxed);
        self.min_head.0.fetch_max(t, Ordering::AcqRel);
        t
    }

    #[inline]
    fn consumer_sync_head(&self) -> u64 {
        let mut h = self.head.0.load(Ordering::Relaxed);
        let mh = self.min_head.0.load(Ordering::Acquire);
        if mh > h {
            h = mh;
            self.head.0.store(h, Ordering::Release);
        }
        h
    }

    #[inline]
    fn consumer_advance_to(&self, target: u64) -> u64 {
        let mut h = self.head.0.load(Ordering::Relaxed);
        let mh = self.min_head.0.load(Ordering::Acquire);
        let goal = target.max(mh);
        if goal > h {
            h = goal;
            self.head.0.store(h, Ordering::Release);
        }
        h
    }

    #[inline]
    fn consumer_available(&self, h: u64) -> usize {
        self.tail.0.load(Ordering::Acquire).saturating_sub(h) as usize
    }

    #[inline]
    unsafe fn consumer_peek(&self, h: u64, offset: usize) -> [i16; 2] {
        let idx = (h as usize + offset) & RING_MASK;
        *self.slots[idx].get()
    }

    #[inline]
    fn consumer_set_head(&self, h: u64) {
        self.head.0.store(h, Ordering::Release);
    }
}

/// 固定容量无锁 SPSC 环形队列，供诊断 `PlayoutProbe` 在 RT 回调零锁传递时间戳。
struct SpscBounded<T: Copy, const N: usize> {
    slots: Box<[UnsafeCell<Option<T>>]>,
    head: CachePadded<AtomicUsize>,
    tail: CachePadded<AtomicUsize>,
}

unsafe impl<T: Copy + Send, const N: usize> Sync for SpscBounded<T, N> {}

impl<T: Copy, const N: usize> SpscBounded<T, N> {
    fn new() -> Self {
        let slots = (0..N)
            .map(|_| UnsafeCell::new(None))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            slots,
            head: CachePadded(AtomicUsize::new(0)),
            tail: CachePadded(AtomicUsize::new(0)),
        }
    }

    fn push(&self, value: T) {
        let t = self.tail.0.load(Ordering::Relaxed);
        let h = self.head.0.load(Ordering::Acquire);
        if t.wrapping_sub(h) >= N {
            return;
        }
        unsafe {
            *self.slots[t % N].get() = Some(value);
        }
        self.tail.0.store(t.wrapping_add(1), Ordering::Release);
    }

    fn peek(&self) -> Option<T> {
        let h = self.head.0.load(Ordering::Relaxed);
        let t = self.tail.0.load(Ordering::Acquire);
        if h == t {
            return None;
        }
        unsafe { *self.slots[h % N].get() }
    }

    fn pop(&self) -> Option<T> {
        let h = self.head.0.load(Ordering::Relaxed);
        let t = self.tail.0.load(Ordering::Acquire);
        if h == t {
            return None;
        }
        let v = unsafe { (*self.slots[h % N].get()).take() };
        self.head.0.store(h.wrapping_add(1), Ordering::Release);
        v
    }
}

struct PlayoutProbe {
    enabled: AtomicBool,
    pending: SpscBounded<(u64, u64), PROBE_CAP>,
    ready: SpscBounded<(u64, Instant), PROBE_CAP>,
}

impl PlayoutProbe {
    fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            pending: SpscBounded::new(),
            ready: SpscBounded::new(),
        }
    }

    fn mark(&self, seq: u64, ring_pos: u64) {
        if self.enabled.load(Ordering::Acquire) {
            self.pending.push((seq, ring_pos));
        }
    }

    fn clear_pending(&self) {
        while self.pending.pop().is_some() {}
    }

    fn advance(&self, consumed_head: u64, output: Instant, offset: usize, rate: f64) {
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        while let Some((seq, pos)) = self.pending.peek() {
            if pos < consumed_head {
                let _ = self.pending.pop();
                self.ready
                    .push((seq, output + Duration::from_secs_f64(offset as f64 / rate)));
            } else {
                break;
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

struct SharedControl {
    rate_bits: AtomicU64,
    drc_skew_bits: AtomicU64,
    clear_seq: AtomicU64,
    clear_target_tail: AtomicU64,
    clear_priming: AtomicBool,
    disc_seq: AtomicU64,
    netplay: AtomicBool,
    citra: AtomicBool,
    jitter_reserve: AtomicBool,
    deep_reserve: AtomicBool,
    underruns: AtomicU64,
    overruns: AtomicU64,
    starvation_events: AtomicU64,
    callback_ticks: AtomicU64,
    audible_frames: AtomicUsize,
    output_rate_bits: AtomicU64,
    callback_burst_frames: AtomicUsize,
}

impl SharedControl {
    fn new() -> Self {
        Self {
            rate_bits: AtomicU64::new(0.0f64.to_bits()),
            drc_skew_bits: AtomicU64::new(0.0f64.to_bits()),
            clear_seq: AtomicU64::new(0),
            clear_target_tail: AtomicU64::new(0),
            clear_priming: AtomicBool::new(cfg!(target_os = "android")),
            disc_seq: AtomicU64::new(0),
            netplay: AtomicBool::new(false),
            citra: AtomicBool::new(false),
            jitter_reserve: AtomicBool::new(false),
            deep_reserve: AtomicBool::new(false),
            underruns: AtomicU64::new(0),
            overruns: AtomicU64::new(0),
            starvation_events: AtomicU64::new(0),
            callback_ticks: AtomicU64::new(0),
            audible_frames: AtomicUsize::new(0),
            output_rate_bits: AtomicU64::new(0.0f64.to_bits()),
            callback_burst_frames: AtomicUsize::new(0),
        }
    }

    #[inline]
    fn burst_floor_frames(&self, rate: f64) -> f64 {
        let burst = self.callback_burst_frames.load(Ordering::Relaxed);
        let out_rate = f64::from_bits(self.output_rate_bits.load(Ordering::Relaxed));
        if burst == 0 || !out_rate.is_finite() || out_rate <= 0.0 {
            return 0.0;
        }
        let burst_sec = (burst as f64 / out_rate).clamp(0.0, 0.160);
        // 仅当硬件单次回调突发明显大于默认抖动窗口（如 Android AAudio Legacy 3536@44.1kHz ≈ 80 ms）时
        // 自动抬高缓冲下限至 1.25×burst + 20 ms，消除单次回调抽空环形缓冲引发的周期性欠载爆音。
        let needed_sec = (burst_sec * 1.25 + 0.020).min(0.220);
        (rate.max(4000.0) * needed_sec).round()
    }
}

#[derive(Default)]
struct ProducerState {
    rate: f64,
    netplay: bool,
    timing: LocalTiming,
    generation: u64,
    jitter_reserve: bool,
    deep_reserve: bool,
    stable_frames: usize,
}

impl ProducerState {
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
        let seconds = if netplay {
            0.084 // Includes the most recent audio batch.
        } else if cfg!(target_os = "android") {
            // 无锁 SPSC 消除优先级反转，移动基础目标降至 52 ms（大 HAL 突发时由 burst_floor 动态上浮）。
            0.052
        } else {
            0.050
        };
        (r * seconds).clamp(512.0, (r / 8.0).max(512.0))
    }

    fn citra(&self) -> bool {
        !self.netplay && self.timing == LocalTiming::Citra
    }

    fn base_playback_target(&self) -> f64 {
        if self.citra() {
            (self.rate * 0.080).max(512.0)
        } else if self.jitter_reserve {
            let target = if self.deep_reserve { 0.108 } else { 0.096 };
            (self.rate * target).max(512.0)
        } else {
            Self::target_frames(self.rate, self.netplay)
        }
    }

    fn playback_target(&self, ctrl: &SharedControl) -> f64 {
        self.base_playback_target()
            .max(ctrl.burst_floor_frames(self.rate))
    }

    fn compute_drc_skew(buffered_frames: usize, target: f64) -> f64 {
        let fill_err = (((buffered_frames as f64) - target) / target).clamp(-1.0, 1.0);
        fill_err * 0.005
    }

    fn clear_playback(&mut self, ring: &StereoRing, ctrl: &SharedControl) {
        self.jitter_reserve = false;
        self.deep_reserve = false;
        self.stable_frames = 0;
        let tail = ring.clear();
        let priming = self.netplay || self.timing != LocalTiming::Standard || cfg!(target_os = "android");
        ctrl.netplay.store(self.netplay, Ordering::Release);
        ctrl.citra.store(self.citra(), Ordering::Release);
        ctrl.jitter_reserve.store(false, Ordering::Release);
        ctrl.deep_reserve.store(false, Ordering::Release);
        ctrl.drc_skew_bits.store(0.0f64.to_bits(), Ordering::Release);
        ctrl.clear_priming.store(priming, Ordering::Release);
        ctrl.clear_target_tail.store(tail, Ordering::Release);
        ctrl.clear_seq.fetch_add(1, Ordering::AcqRel);
    }

    fn enqueue(
        &mut self,
        ring: &StereoRing,
        ctrl: &SharedControl,
        samples: &[i16],
        rate: f64,
        device: bool,
    ) -> i64 {
        let nominal_rate = rate.max(4000.0);
        if (self.rate - nominal_rate).abs() > 1.0 {
            self.clear_playback(ring, ctrl);
            self.rate = nominal_rate;
            ctrl.rate_bits.store(nominal_rate.to_bits(), Ordering::Release);
        }
        let priming_now = ctrl.clear_priming.load(Ordering::Acquire);
        if self.netplay && (!priming_now || ctrl.starvation_events.load(Ordering::Relaxed) > 0) {
            let buffered = ring.len() as f64 / nominal_rate;
            if buffered < 0.040 {
                let was_starved = self.jitter_reserve || buffered < 0.025;
                self.deep_reserve |= was_starved;
                self.jitter_reserve = true;
                self.stable_frames = 0;
            } else if self.jitter_reserve {
                if buffered < 0.055 {
                    self.stable_frames = 0;
                } else {
                    self.stable_frames = self.stable_frames.saturating_add(samples.len() / 2);
                    if self.stable_frames >= (nominal_rate * 5.0) as usize {
                        self.deep_reserve = false;
                    }
                    if self.stable_frames >= (nominal_rate * 12.0) as usize {
                        self.jitter_reserve = false;
                        self.stable_frames = 0;
                    }
                }
            }
            ctrl.jitter_reserve.store(self.jitter_reserve, Ordering::Release);
            ctrl.deep_reserve.store(self.deep_reserve, Ordering::Release);
        }

        let base_target = self.base_playback_target();
        let target = base_target.max(ctrl.burst_floor_frames(self.rate));
        let burst_headroom = if target > base_target {
            ((target * 2.4).ceil() as usize).min((nominal_rate * 0.45) as usize)
        } else {
            0
        };
        let max_cap = if self.citra() {
            ((nominal_rate * 0.200) as usize).max(burst_headroom)
        } else if self.jitter_reserve {
            (((nominal_rate * 0.150) as usize).max(1024)).max(burst_headroom)
        } else {
            Self::max_capacity(nominal_rate, self.netplay).max(burst_headroom)
        };
        let excess = ring.push_samples(samples, max_cap);
        if !device {
            ring.consumer_sync_head();
        }
        if excess > 0 {
            ctrl.overruns.fetch_add(excess as u64, Ordering::Relaxed);
            if !self.netplay {
                ctrl.disc_seq.fetch_add(1, Ordering::Release);
            }
        }
        let buffered_len = ring.len();
        let active = device && ctrl.callback_ticks.load(Ordering::Relaxed) > 0;
        let drc_skew = if active {
            Self::compute_drc_skew(buffered_len, target)
        } else {
            0.0
        };
        ctrl.drc_skew_bits.store(drc_skew.to_bits(), Ordering::Release);
        let offset = compute_drc_offset_ns(buffered_len, target, active);
        if active && self.citra() {
            let ahead = (buffered_len as f64 - target) / nominal_rate;
            if ahead > 0.0 {
                return offset.max((ahead * 0.30 * 1e9).min(12_000_000.0) as i64);
            }
        }
        offset
    }
}

/// 独占归属实时音频回调线程的消费端状态（无锁、零堆分配）。
struct AudioConsumer {
    ring: Arc<StereoRing>,
    ctrl: Arc<SharedControl>,
    probe: Arc<PlayoutProbe>,
    phase: f64,
    last_sample: [i16; 2],
    priming: bool,
    fade_in: usize,
    playing: bool,
    rebuffering: bool,
    audible: usize,
    seen_clear_seq: u64,
    seen_disc_seq: u64,
}

impl AudioConsumer {
    fn new(ring: Arc<StereoRing>, ctrl: Arc<SharedControl>, probe: Arc<PlayoutProbe>) -> Self {
        Self {
            ring,
            ctrl,
            probe,
            phase: 0.0,
            last_sample: [0, 0],
            priming: cfg!(target_os = "android"),
            fade_in: 0,
            playing: false,
            rebuffering: false,
            audible: 0,
            seen_clear_seq: 0,
            seen_disc_seq: 0,
        }
    }

    #[inline]
    fn sync_control(&mut self) -> u64 {
        let cseq = self.ctrl.clear_seq.load(Ordering::Acquire);
        if cseq != self.seen_clear_seq {
            self.seen_clear_seq = cseq;
            self.phase = 0.0;
            self.fade_in = 0;
            self.playing = false;
            self.rebuffering = false;
            self.last_sample = [0, 0];
            self.priming = self.ctrl.clear_priming.load(Ordering::Acquire);
            self.seen_disc_seq = self.ctrl.disc_seq.load(Ordering::Acquire);
            self.probe.clear_pending();
            let target_tail = self.ctrl.clear_target_tail.load(Ordering::Acquire);
            return self.ring.consumer_advance_to(target_tail);
        }
        self.ring.consumer_sync_head()
    }

    #[inline]
    fn playback_target(&self, rate: f64) -> f64 {
        let netplay = self.ctrl.netplay.load(Ordering::Relaxed);
        let base = if self.ctrl.citra.load(Ordering::Relaxed) {
            (rate * 0.080).max(512.0)
        } else if self.ctrl.jitter_reserve.load(Ordering::Relaxed) {
            let target = if self.ctrl.deep_reserve.load(Ordering::Relaxed) {
                0.108
            } else {
                0.096
            };
            (rate * target).max(512.0)
        } else {
            ProducerState::target_frames(rate, netplay)
        };
        base.max(self.ctrl.burst_floor_frames(rate))
    }

    #[inline]
    fn next_frame(&mut self, output_rate: f64) -> ([i16; 2], u64) {
        self.ctrl.callback_ticks.fetch_add(1, Ordering::Relaxed);
        let mut h = self.sync_control();
        let rate = f64::from_bits(self.ctrl.rate_bits.load(Ordering::Acquire)).max(4000.0);
        let netplay = self.ctrl.netplay.load(Ordering::Relaxed);
        let avail = self.ring.consumer_available(h);

        if self.priming {
            let target = if netplay && !self.rebuffering {
                (rate * 0.064).max(2.0)
            } else {
                self.playback_target(rate)
            };
            if avail >= target as usize {
                if self.rebuffering {
                    self.fade_in = (output_rate * 0.003).round() as usize;
                }
                self.priming = false;
                self.rebuffering = false;
                self.ctrl.clear_priming.store(false, Ordering::Release);
            } else if !self.rebuffering {
                return ([0, 0], h);
            }
        }

        if avail < 2 || self.rebuffering {
            if self.playing && !self.rebuffering {
                self.ctrl.starvation_events.fetch_add(1, Ordering::Relaxed);
                self.rebuffering = true;
                self.priming = true;
            }
            if netplay || self.audible > 0 {
                self.ctrl.underruns.fetch_add(1, Ordering::Relaxed);
            }
            // 欠载时按 15/16 平滑衰减到静音，消除硬切零点的爆音脉冲。
            self.last_sample = [
                (i32::from(self.last_sample[0]) * 15 / 16) as i16,
                (i32::from(self.last_sample[1]) * 15 / 16) as i16,
            ];
            return (self.last_sample, h);
        }

        let dseq = self.ctrl.disc_seq.load(Ordering::Acquire);
        if dseq != self.seen_disc_seq {
            self.seen_disc_seq = dseq;
            if self.playing && !netplay {
                self.fade_in = (output_rate * 0.003).round() as usize;
            }
        }

        self.playing = true;
        let a = unsafe { self.ring.consumer_peek(h, 0) };
        let b = unsafe { self.ring.consumer_peek(h, 1) };
        let mut result: [i16; 2] = [
            (a[0] as f64 + self.phase * (b[0] as f64 - a[0] as f64)) as i16,
            (a[1] as f64 + self.phase * (b[1] as f64 - a[1] as f64)) as i16,
        ];
        let drc_skew = f64::from_bits(self.ctrl.drc_skew_bits.load(Ordering::Relaxed));
        self.phase += (rate * (1.0 + drc_skew)) / output_rate.max(4000.0);
        let mut step_frames = 0u64;
        while self.phase >= 1.0 {
            step_frames += 1;
            self.phase -= 1.0;
        }
        if step_frames > 0 {
            h += step_frames;
            self.ring.consumer_set_head(h);
        }
        if self.fade_in > 0 {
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
            self.ctrl.audible_frames.store(self.audible, Ordering::Relaxed);
        }
        (result, h)
    }
}

pub(crate) fn compute_drc_offset_ns(buffered_frames: usize, target: f64, audio_active: bool) -> i64 {
    if !audio_active {
        return 0;
    }
    let err = (((buffered_frames as f64) - target) / target).clamp(-1.0, 1.0);
    (err * 1_200_000.0).round() as i64
}

// The device stays on its owner thread. Only this match may feed its queue.
pub(super) struct LanAudioFeed {
    producer: Arc<Mutex<ProducerState>>,
    ring: Arc<StereoRing>,
    ctrl: Arc<SharedControl>,
    probe: Arc<PlayoutProbe>,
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
        let mut p = self.producer.lock().unwrap();
        if !p.netplay || self.generation != p.generation {
            return 0;
        }
        self.submitted.fetch_add(pcm.len() / 2, Ordering::Relaxed);
        let batch_pos = self.ring.tail_seq();
        let offset = p.enqueue(&self.ring, &self.ctrl, pcm, rate, self.device);
        self.probe.mark(seq, batch_pos);
        offset
    }

    pub(super) fn pause(&self) {
        let mut p = self.producer.lock().unwrap();
        if p.netplay && p.generation == self.generation {
            p.clear_playback(&self.ring, &self.ctrl);
        }
    }
}

pub struct AudioOutput {
    producer: Arc<Mutex<ProducerState>>,
    ring: Arc<StereoRing>,
    ctrl: Arc<SharedControl>,
    probe: Arc<PlayoutProbe>,
    #[cfg(test)]
    test_consumer: Option<Mutex<AudioConsumer>>,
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
        let ring = Arc::new(StereoRing::new());
        let ctrl = Arc::new(SharedControl::new());
        let probe = Arc::new(PlayoutProbe::new());
        let producer = Arc::new(Mutex::new(ProducerState::default()));
        let volume = Arc::new(AtomicU32::new(100));
        let muted = Arc::new(AtomicBool::new(false));
        let consumer = AudioConsumer::new(
            Arc::clone(&ring),
            Arc::clone(&ctrl),
            Arc::clone(&probe),
        );
        let stream = if enabled {
            build_audio_stream(
                consumer,
                Arc::clone(&volume),
                Arc::clone(&muted),
            )
            .map_err(|e| eprintln!("Audio init failed: {e}"))
            .ok()
        } else {
            None
        };
        #[cfg(test)]
        let test_consumer = (!enabled).then(|| {
            Mutex::new(AudioConsumer::new(
                Arc::clone(&ring),
                Arc::clone(&ctrl),
                Arc::clone(&probe),
            ))
        });
        if let Some(stream) = &stream {
            if let Err(e) = stream.play() {
                eprintln!("Audio playback failed: {e}");
            }
        }
        Self {
            producer,
            ring,
            ctrl,
            probe,
            #[cfg(test)]
            test_consumer,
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
        self.ctrl.underruns.load(Ordering::Relaxed)
    }

    pub fn overruns(&self) -> u64 {
        self.ctrl.overruns.load(Ordering::Relaxed)
    }

    pub fn buffered_frames(&self) -> usize {
        self.ring.len()
    }

    pub fn push(&self, samples: &[i16], rate: f64) {
        self.push_for_platform(samples, rate, "");
    }

    pub fn push_for_platform(&self, samples: &[i16], rate: f64, platform: &str) {
        let mut p = self.producer.lock().unwrap();
        let timing = match platform {
            "flash" => LocalTiming::Flash,
            "3ds" => LocalTiming::Citra,
            _ => LocalTiming::Standard,
        };
        if p.timing != timing {
            p.timing = timing;
            p.clear_playback(&self.ring, &self.ctrl);
        }
        self.submitted_frames.fetch_add(samples.len() / 2, Ordering::Relaxed);
        let offset = p.enqueue(&self.ring, &self.ctrl, samples, rate, self._stream.is_some());
        self.pacing_offset_ns.store(offset, Ordering::Relaxed);
    }

    /// Reset playback and per-match fault counters atomically on attach/rematch.
    pub fn set_netplay(&self, enabled: bool) {
        let mut p = self.producer.lock().unwrap();
        if enabled || p.netplay {
            p.generation = p.generation.wrapping_add(1);
            p.netplay = enabled;
            self.ctrl.underruns.store(0, Ordering::Relaxed);
            self.ctrl.overruns.store(0, Ordering::Relaxed);
            self.ctrl.starvation_events.store(0, Ordering::Relaxed);
            self.pacing_offset_ns.store(0, Ordering::Relaxed);
            p.clear_playback(&self.ring, &self.ctrl);
        }
    }

    pub(super) fn lan_feed(&self, last_seq: u64) -> LanAudioFeed {
        LanAudioFeed {
            producer: Arc::clone(&self.producer),
            ring: Arc::clone(&self.ring),
            ctrl: Arc::clone(&self.ctrl),
            probe: Arc::clone(&self.probe),
            submitted: Arc::clone(&self.submitted_frames),
            generation: self.producer.lock().unwrap().generation,
            device: self._stream.is_some(),
            last_seq,
        }
    }

    pub fn starvation_events(&self) -> u64 {
        self.ctrl.starvation_events.load(Ordering::Relaxed)
    }

    pub fn flush(&self) {
        let mut p = self.producer.lock().unwrap();
        self.pacing_offset_ns.store(0, Ordering::Relaxed);
        p.clear_playback(&self.ring, &self.ctrl);
    }

    /// Stereo frames accepted from the core, independent of output hardware playback.
    pub fn submitted_frames(&self) -> usize {
        self.submitted_frames.load(Ordering::Relaxed)
    }

    /// Enable bounded timing markers for a diagnostic match.
    pub fn enable_playout_probe(&self) {
        self.probe.enabled.store(true, Ordering::Release);
    }

    /// CPAL's estimated device time of each batch's first consumed sample.
    pub fn take_playout(&self) -> Option<(u64, Instant)> {
        self.probe.ready.pop()
    }

    /// Progress even during silence. A disconnected device stops requesting samples.
    pub fn callback_frames(&self) -> u64 {
        self.ctrl.callback_ticks.load(Ordering::Relaxed)
    }

    pub fn audible_frames(&self) -> usize {
        self.ctrl.audible_frames.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn next_frame_for_test(&self, output_rate: f64) -> [i16; 2] {
        self.test_consumer
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .next_frame(output_rate)
            .0
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn android_oboe_buffer_size(output_rate: f64, min: u32, max: u32) -> Option<u32> {
    if min > max || min > 4096 || !output_rate.is_finite() || output_rate <= 0.0 {
        return None;
    }
    let desired = (output_rate * 0.020).round().max(1.0) as u32;
    let upper = max.min(4096).max(min);
    Some(desired.clamp(min, upper))
}

fn build_audio_stream(
    consumer: AudioConsumer,
    volume: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no audio output device".to_owned())?;
    let default_cfg = device.default_output_config().map_err(|e| e.to_string())?;
    let output_rate = default_cfg.sample_rate().0 as f64;
    let channels = default_cfg.channels() as usize;
    let sample_format = default_cfg.sample_format();
    #[cfg(target_os = "android")]
    let stream_cfg = {
        let mut cfg: cpal::StreamConfig = default_cfg.clone().into();
        if let cpal::SupportedBufferSize::Range { min, max } = default_cfg.buffer_size() {
            if let Some(target) = android_oboe_buffer_size(output_rate, *min, *max) {
                cfg.buffer_size = cpal::BufferSize::Fixed(target);
            }
        }
        cfg
    };
    #[cfg(not(target_os = "android"))]
    let stream_cfg: cpal::StreamConfig = default_cfg.into();

    let error = |e| eprintln!("RetroBox audio stream error: {e}");
    let build = |cfg: &cpal::StreamConfig, consumer_slot: AudioConsumer| -> Result<cpal::Stream, String> {
        let mut consumer = consumer_slot;
        match sample_format {
            cpal::SampleFormat::F32 => device
                .build_output_stream(
                    cfg,
                    move |data: &mut [f32], info| {
                        fill_audio(data, channels, &mut consumer, output_rate, &volume, &muted, info)
                    },
                    error,
                    None,
                )
                .map_err(|e| e.to_string()),
            cpal::SampleFormat::I16 => device
                .build_output_stream(
                    cfg,
                    move |data: &mut [i16], info| {
                        fill_audio(data, channels, &mut consumer, output_rate, &volume, &muted, info)
                    },
                    error,
                    None,
                )
                .map_err(|e| e.to_string()),
            cpal::SampleFormat::U16 => device
                .build_output_stream(
                    cfg,
                    move |data: &mut [u16], info| {
                        fill_audio(data, channels, &mut consumer, output_rate, &volume, &muted, info)
                    },
                    error,
                    None,
                )
                .map_err(|e| e.to_string()),
            format => Err(format!("unsupported audio format: {format:?}")),
        }
    };
    build(&stream_cfg, consumer)
}

fn fill_audio<T: cpal::SizedSample + FromI16>(
    data: &mut [T],
    channels: usize,
    consumer: &mut AudioConsumer,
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
    let timing = info.timestamp();
    let output = timing
        .playback
        .duration_since(&timing.callback)
        .and_then(|delay| entered.checked_add(delay));
    let has_probe = output.is_some() && consumer.probe.enabled.load(Ordering::Relaxed);
    let burst_frames = data.len() / channels.max(1);
    let out_rate_bits = output_rate.to_bits();
    if consumer.ctrl.output_rate_bits.load(Ordering::Relaxed) != out_rate_bits {
        consumer.ctrl.output_rate_bits.store(out_rate_bits, Ordering::Release);
    }
    if burst_frames > consumer.ctrl.callback_burst_frames.load(Ordering::Relaxed) {
        consumer
            .ctrl
            .callback_burst_frames
            .store(burst_frames.min(32_768), Ordering::Release);
    }
    for (index, frame) in data.chunks_mut(channels).enumerate() {
        let (pair, head_pos) = consumer.next_frame(output_rate);
        if has_probe {
            if let Some(out_time) = output {
                consumer.probe.advance(head_pos, out_time, index, output_rate);
            }
        }
        for (i, out_sample) in frame.iter_mut().enumerate() {
            let raw = if channels == 1 {
                (pair[0] as i32 + pair[1] as i32) / 2
            } else {
                pair.get(i).copied().unwrap_or(0) as i32
            };
            let value = (raw * gain / 100) as i16;
            *out_sample = T::from_i16(value);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_harness(rate: f64, netplay: bool, timing: LocalTiming, priming: bool) -> (AudioOutput, ProducerState) {
        let out = AudioOutput::with_device(false);
        let p = ProducerState {
            rate,
            netplay,
            timing,
            ..Default::default()
        };
        out.ctrl.rate_bits.store(rate.to_bits(), Ordering::Release);
        out.ctrl.netplay.store(netplay, Ordering::Release);
        out.ctrl.citra.store(p.citra(), Ordering::Release);
        out.ctrl.clear_priming.store(priming, Ordering::Release);
        out.ctrl.clear_seq.fetch_add(1, Ordering::AcqRel);
        if !priming {
            // Sync test consumer priming flag immediately.
            out.test_consumer.as_ref().unwrap().lock().unwrap().priming = false;
            out.test_consumer.as_ref().unwrap().lock().unwrap().seen_clear_seq =
                out.ctrl.clear_seq.load(Ordering::Acquire);
        }
        (out, p)
    }

    #[test]
    fn startup_preroll_preserves_first_sample_until_target_fill() {
        let (out, _) = mk_harness(48_000.0, false, LocalTiming::Standard, true);
        let target = ProducerState::target_frames(48_000.0, false) as usize;
        out.push(&vec![700; (target - 1) * 2], 48_000.0);
        // Set explicit non-uniform first sample via ring reset:
        out.flush();
        out.ctrl.clear_priming.store(true, Ordering::Release);
        let mut batch = vec![0i16; (target - 1) * 2];
        batch[0] = 700;
        batch[1] = -200;
        out.push(&batch, 48_000.0);
        assert_eq!(out.next_frame_for_test(48_000.0), [0, 0]);
        assert_eq!(out.buffered_frames(), target - 1);
        out.push(&[0, 0], 48_000.0);
        assert_eq!(out.next_frame_for_test(48_000.0), [700, -200]);
        assert!(!out.test_consumer.as_ref().unwrap().lock().unwrap().priming);
        assert_eq!(out.underruns(), 0);
    }

    #[test]
    fn resamples_stereo_without_merging_channels() {
        let out = AudioOutput::with_device(false);
        let mut batch = Vec::with_capacity(32770 * 2);
        for _ in 0..32770 {
            batch.push(1200);
            batch.push(-800);
        }
        // Push in two chunks within max_capacity? Wait: max_capacity is rate/8 = 4096,
        // so test direct ring push with large cap to verify resampling precision.
        let _ = out.ring.push_samples(&batch, 32770);
        out.ctrl.rate_bits.store(32768.0f64.to_bits(), Ordering::Release);
        {
            let mut c = out.test_consumer.as_ref().unwrap().lock().unwrap();
            c.priming = false;
            c.seen_clear_seq = out.ctrl.clear_seq.load(Ordering::Acquire);
        }
        for _ in 0..48000 {
            assert_eq!(out.next_frame_for_test(48000.0), [1200, -800]);
        }
        assert!((2..=3).contains(&out.buffered_frames()));
        assert_eq!(out.audible_frames(), 48000);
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
        assert!(rt.loaded_games.contains_key("nds"));
        assert_eq!(rt.audio.buffered_frames(), 0);
        assert_eq!(rt.audio.next_frame_for_test(48_000.0), [0, 0]);
    }

    #[test]
    fn stereo_queue_drc_smooth_underrun_and_rumble_toggle_gate() {
        let (out, _) = mk_harness(48_000.0, false, LocalTiming::Standard, false);
        {
            let mut c = out.test_consumer.as_ref().unwrap().lock().unwrap();
            c.audible = 10;
            c.last_sample = [1600, -1600];
        }
        let decayed = out.next_frame_for_test(48_000.0);
        assert_eq!(decayed, [1500, -1500]);
        assert_eq!(out.underruns(), 1);

        let target = ProducerState::target_frames(48_000.0, false);
        assert!(ProducerState::compute_drc_skew(4800, target) > 0.0);
        assert!(ProducerState::compute_drc_skew(400, target) < 0.0);
        let fast_step = (48_000.0 * (1.0 + ProducerState::compute_drc_skew(4800, target))) / 48_000.0;
        let slow_step = (48_000.0 * (1.0 + ProducerState::compute_drc_skew(400, target))) / 48_000.0;
        assert!(fast_step > 1.0);
        assert!(slow_step < 1.0);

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
        assert_eq!(output.next_frame_for_test(rate), [0, 0]);
        assert_eq!(output.underruns(), 0);
        output.push(&[1600; 2], rate);
        assert_eq!(output.next_frame_for_test(rate), [1600; 2]);
        output.ring.clear();
        assert_eq!(output.next_frame_for_test(rate), [1500; 2]);
        let target = (rate * 0.108) as usize;
        output.push(&vec![700; (target - 1) * 2], rate);
        output.next_frame_for_test(rate);
        assert_eq!(output.starvation_events(), 1);
        assert_eq!(output.underruns(), 2);
        output.push(&[700; 2], rate);
        let first = output.next_frame_for_test(rate);
        assert!(first[0] > 700 && first[0] < 1407);
        for _ in 0..144 {
            output.next_frame_for_test(rate);
        }
        assert_eq!(output.next_frame_for_test(rate), [700; 2]);
        output.flush();
        assert_eq!(output.next_frame_for_test(rate), [0, 0]);
        assert_eq!(output.underruns(), 2);
        output.push(&[100; 16000], rate);
        assert!(output.overruns() > 0);
        output.set_netplay(true);
        assert_eq!(output.buffered_frames(), 0);
        assert_eq!(output.underruns() + output.overruns() + output.starvation_events(), 0);
        output.set_netplay(false);
        assert!(!output.producer.lock().unwrap().netplay);
        assert_eq!(ProducerState::max_capacity(48_000.0, true), 6000);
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
        for _ in 0..2640 {
            assert_eq!(audio.next_frame_for_test(48000.0), [1234; 2]);
        }
        assert_eq!(audio.buffered_frames(), 560);
        assert_eq!(audio.underruns(), 0);
    }

    #[test]
    fn lan_low_water_builds_reserve_before_a_second_long_gap() {
        let audio = AudioOutput::with_device(false);
        audio.set_netplay(true);
        let rate = 48_000.0;
        let pcm = [900; 800 * 2];
        for _ in 0..5 {
            audio.push(&pcm, rate);
        }
        assert!(!audio.producer.lock().unwrap().jitter_reserve);
        for _ in 0..3072 {
            assert_eq!(audio.next_frame_for_test(rate), [900; 2]);
        }
        let mut fraction = 0.0;
        for _ in 0..420 {
            let offset = {
                let mut p = audio.producer.lock().unwrap();
                let o = p.enqueue(&audio.ring, &audio.ctrl, &pcm, rate, true);
                assert!(p.jitter_reserve && !audio.ctrl.clear_priming.load(Ordering::Relaxed));
                o
            };
            fraction += 800.0 + offset as f64 * rate / 1e9;
            while fraction >= 1.0 {
                audio.next_frame_for_test(rate);
                fraction -= 1.0;
            }
        }
        audio.push(&pcm, rate);
        for _ in 0..4368 {
            assert_ne!(audio.next_frame_for_test(rate), [0, 0]);
        }
        assert_eq!(audio.underruns() + audio.overruns(), 0);
        audio.flush();
        assert!(!audio.producer.lock().unwrap().jitter_reserve);
    }

    #[test]
    fn lan_reserve_expires_only_after_uninterrupted_healthy_audio() {
        let rate: f64 = 48_000.0;
        let audio = AudioOutput::with_device(false);
        audio.set_netplay(true);
        audio.ctrl.rate_bits.store(rate.to_bits(), Ordering::Release);
        audio.ctrl.clear_priming.store(false, Ordering::Release);
        {
            let mut p = audio.producer.lock().unwrap();
            p.rate = rate;
        }
        let batch = [900; 1600];
        for i in 0..=1440 {
            let depth = match i {
                0 => 1600,
                720 => 2304,
                _ => 4000,
            };
            let _ = audio.ring.clear();
            audio.ring.consumer_sync_head();
            let _ = audio.ring.push_samples(&vec![900; depth * 2], RING_CAP - 1);
            let mut p = audio.producer.lock().unwrap();
            p.enqueue(&audio.ring, &audio.ctrl, &batch, rate, true);
            assert_eq!(p.jitter_reserve, i != 1440);
            assert_eq!(audio.buffered_frames(), depth + 800);
        }
        assert_eq!(audio.underruns() + audio.overruns(), 0);
        assert_eq!(
            audio.producer.lock().unwrap().playback_target(&audio.ctrl),
            ProducerState::target_frames(rate, true)
        );
    }

    #[test]
    fn playout_probe_tracks_callback_offsets_and_ignores_priming() {
        let probe = PlayoutProbe::new();
        probe.enabled.store(true, Ordering::Release);
        let t = Instant::now();
        probe.mark(1, 0);
        probe.mark(2, 2);
        probe.advance(0, t, 0, 48000.0);
        assert!(probe.ready.peek().is_none());
        probe.advance(2, t, 48, 48000.0);
        assert_eq!(probe.ready.pop(), Some((1, t + Duration::from_millis(1))));
        assert!(probe.ready.peek().is_none());
        probe.advance(3, t, 96, 48000.0);
        assert_eq!(probe.ready.pop(), Some((2, t + Duration::from_millis(2))));
        for i in 0..512 {
            probe.mark(i, 0);
        }
        probe.advance(1, t, 0, 48000.0);
        let mut count = 0;
        while probe.ready.pop().is_some() {
            count += 1;
        }
        assert_eq!(count, PROBE_CAP);
    }

    #[test]
    fn lan_mild_dip_and_repeated_stalls_have_distinct_reserve_targets() {
        let audio = AudioOutput::with_device(false);
        audio.set_netplay(true);
        let rate: f64 = 48_000.0;
        audio.ctrl.rate_bits.store(rate.to_bits(), Ordering::Release);
        audio.ctrl.clear_priming.store(false, Ordering::Release);
        audio.producer.lock().unwrap().rate = rate;
        for expected in [96, 108] {
            audio.ring.clear();
            audio.ring.consumer_sync_head();
            audio.ring.push_samples(&vec![100; 1440 * 2], RING_CAP - 1);
            let mut p = audio.producer.lock().unwrap();
            p.enqueue(&audio.ring, &audio.ctrl, &[100; 1600], rate, true);
            assert_eq!(p.playback_target(&audio.ctrl) as usize, expected * 48);
        }
        for _ in 0..300 {
            audio.ring.clear();
            audio.ring.consumer_sync_head();
            audio.ring.push_samples(&vec![100; 4000 * 2], RING_CAP - 1);
            let mut p = audio.producer.lock().unwrap();
            p.enqueue(&audio.ring, &audio.ctrl, &[100; 1600], rate, true);
        }
        assert_eq!(
            audio.producer.lock().unwrap().playback_target(&audio.ctrl) as usize,
            96 * 48
        );
        assert_eq!(audio.underruns() + audio.overruns(), 0);
        audio.flush();
        let p = audio.producer.lock().unwrap();
        assert!(!p.deep_reserve && !p.jitter_reserve);
    }

    #[test]
    fn flash_primes_and_fades_in_after_a_render_stall() {
        let audio = AudioOutput::with_device(false);
        let batch = [16000; 1600];
        let rate = 48000.0;
        audio.push_for_platform(&batch, rate, "flash");
        assert_eq!(audio.next_frame_for_test(rate), [0, 0]);
        for _ in 0..4 {
            audio.push_for_platform(&batch, rate, "flash");
        }
        assert_eq!(audio.next_frame_for_test(rate), [16000; 2]);
        for _ in 0..4400 {
            audio.next_frame_for_test(rate);
        }
        assert_eq!(audio.starvation_events(), 1);
        assert_eq!(
            audio.test_consumer.as_ref().unwrap().lock().unwrap().last_sample,
            [0, 0]
        );

        audio.push_for_platform(&batch, rate, "flash");
        assert_eq!(audio.next_frame_for_test(rate), [0, 0]);
        for _ in 0..4 {
            audio.push_for_platform(&batch, rate, "flash");
        }
        assert!((1..200).contains(&audio.next_frame_for_test(rate)[0]));
        for _ in 0..144 {
            audio.next_frame_for_test(rate);
        }
        assert_eq!(
            audio.test_consumer.as_ref().unwrap().lock().unwrap().last_sample,
            [16000; 2]
        );
        audio.push_for_platform(&batch, rate, "nes");
        assert_eq!(audio.buffered_frames(), 800);
        assert!(audio.producer.lock().unwrap().timing == LocalTiming::Standard);
    }

    #[test]
    fn local_audio_smooths_stalls_and_capacity_cuts_at_core_rates() {
        for rate in [31400.0, 32040.0, 32728.0, 32768.0, 44100.0, 48000.0, 65536.0] {
            let (out, mut p) = mk_harness(rate, false, LocalTiming::Standard, false);
            let target = ProducerState::target_frames(rate, false) as usize;
            let batch = vec![24000; target * 2];
            p.enqueue(&out.ring, &out.ctrl, &batch, rate, false);
            assert_eq!(out.next_frame_for_test(48000.0), [24000; 2]);
            out.ring.clear();
            for _ in 0..240 {
                out.next_frame_for_test(48000.0);
            }
            assert_eq!(out.starvation_events(), 1);
            p.enqueue(&out.ring, &out.ctrl, &batch[..batch.len() - 2], rate, false);
            assert_eq!(out.next_frame_for_test(48000.0), [0; 2]);
            p.enqueue(&out.ring, &out.ctrl, &[24000; 2], rate, false);
            assert!((1..200).contains(&out.next_frame_for_test(48000.0)[0]));
            for _ in 0..144 {
                out.next_frame_for_test(48000.0);
            }
            assert_eq!(
                out.test_consumer.as_ref().unwrap().lock().unwrap().last_sample,
                [24000; 2]
            );
            let cap = ProducerState::max_capacity(rate, false);
            p.enqueue(&out.ring, &out.ctrl, &vec![-24000; cap * 2], rate, false);
            assert!(out.overruns() > 0);
            assert!(out.next_frame_for_test(48000.0)[0] > 23000);
            for _ in 0..144 {
                out.next_frame_for_test(48000.0);
            }
            assert_eq!(
                out.test_consumer.as_ref().unwrap().lock().unwrap().last_sample,
                [-24000; 2]
            );
            p.clear_playback(&out.ring, &out.ctrl);
            out.next_frame_for_test(48000.0);
            assert!(!out.test_consumer.as_ref().unwrap().lock().unwrap().rebuffering);
        }
        assert_eq!(f32::from_i16(i16::MIN), -1.0);
    }

    #[test]
    fn citra_bursts_drain_without_sample_drops_or_fast_forward_delays() {
        use crate::sim_thread::compute_paced_frame_duration;
        let (out, mut p) = mk_harness(32728.0, false, LocalTiming::Citra, false);
        let rate = 32728.0;
        let base = Duration::from_secs_f64(1.0 / 60.0);
        let mut max_offset = 0;
        let mut device_frames = 0.0;
        let bursts = [1120, 480, 480, 1120, 480, 640, 480, 1120, 640, 480, 480, 640, 1600, 0, 0];
        for frames in bursts.into_iter().cycle().take(600) {
            let offset = p.enqueue(&out.ring, &out.ctrl, &vec![800; frames * 2], rate, true);
            max_offset = max_offset.max(offset);
            let step = compute_paced_frame_duration(base, 1, offset);
            device_frames += step.as_secs_f64() * 48000.0;
            while device_frames >= 1.0 {
                out.next_frame_for_test(48000.0);
                device_frames -= 1.0;
            }
        }
        assert!((1_500_001..=12_000_000).contains(&max_offset));
        assert_eq!(compute_paced_frame_duration(base, 2, max_offset), base / 2);
        assert_eq!(out.overruns(), 0);
        assert_eq!(out.starvation_events(), 0);
        assert!(out.audible_frames() > 400000);
    }

    // 仅用于生产者退出后的 48 kHz 同采样率测试。DRC 最多减速 0.5%，
    // 每两次回调至少消费一帧，超出预算说明读取没有进展。
    fn drain_spsc_tail(consumer: &mut AudioConsumer) -> usize {
        let mut audible = 0;
        for _ in 0..consumer.ring.len() * 2 {
            let remaining = consumer.ring.len();
            // 生产者已退出，欠载后不足恢复阈值的尾帧不会再被消费。
            if remaining < 2 || (consumer.rebuffering && remaining < consumer.playback_target(48_000.0) as usize) {
                return audible;
            }
            let (s, _) = consumer.next_frame(48_000.0);
            assert_eq!(s[0], -s[1]);
            if s != [0, 0] {
                audible += 1;
            }
        }
        assert!(
            consumer.ring.len() < 2,
            "SPSC drain stalled with {} frames",
            consumer.ring.len()
        );
        audible
    }

    #[test]
    fn spsc_drain_stops_on_short_tail_after_starvation_and_resumes_at_target() {
        let (out, _) = mk_harness(48_000.0, false, LocalTiming::Standard, false);
        let mut consumer = out.test_consumer.as_ref().unwrap().lock().unwrap();
        let ring = &out.ring;
        ring.push_samples(&[100, -100, 200, -200], RING_CAP);
        assert_eq!(consumer.next_frame(48_000.0).0, [100, -100]);
        consumer.next_frame(48_000.0);
        assert!(consumer.rebuffering);

        // 最后一批到达时已有插值所需的两帧，但不足以结束重新缓冲。
        ring.push_samples(&[300, -300], RING_CAP);
        assert_eq!(ring.len(), 2);
        assert_eq!(drain_spsc_tail(&mut consumer), 0);
        assert_eq!(ring.len(), 2);

        let target = consumer.playback_target(48_000.0) as usize;
        ring.push_samples(&[400, -400].repeat(target - 2), RING_CAP);
        assert!(drain_spsc_tail(&mut consumer) > 0);
        assert!(!consumer.rebuffering);
        assert_eq!(ring.len(), 1);
    }

    #[test]
    fn lock_free_spsc_concurrent_producer_consumer_preserves_monotonic_samples() {
        let ring = Arc::new(StereoRing::new());
        let ctrl = Arc::new(SharedControl::new());
        let probe = Arc::new(PlayoutProbe::new());
        ctrl.rate_bits.store(48_000.0f64.to_bits(), Ordering::Release);
        ctrl.clear_priming.store(false, Ordering::Release);
        let mut consumer = AudioConsumer::new(Arc::clone(&ring), Arc::clone(&ctrl), Arc::clone(&probe));
        consumer.priming = false;

        let ring_p = Arc::clone(&ring);
        let ctrl_p = Arc::clone(&ctrl);
        let prod = std::thread::spawn(move || {
            let mut p = ProducerState { rate: 48_000.0, ..Default::default() };
            let mut seq = 1i16;
            for _ in 0..200 {
                let mut pcm = [0i16; 160 * 2];
                for pair in pcm.chunks_exact_mut(2) {
                    pair[0] = seq;
                    pair[1] = -seq;
                    seq = seq.wrapping_add(1).max(1);
                }
                p.enqueue(&ring_p, &ctrl_p, &pcm, 48_000.0, true);
                std::thread::yield_now();
            }
        });
        let mut samples_read = 0usize;
        for _ in 0..40_000 {
            let (s, _) = consumer.next_frame(48_000.0);
            if s != [0, 0] {
                assert_eq!(s[0], -s[1]);
                samples_read += 1;
            }
        }
        prod.join().unwrap();
        samples_read += drain_spsc_tail(&mut consumer);
        assert!(samples_read > 0);
    }

    #[test]
    fn android_oboe_buffer_size_handles_large_hal_minimums_without_panicking() {
        assert_eq!(android_oboe_buffer_size(48_000.0, 28_288, 65_536), None);
        assert_eq!(android_oboe_buffer_size(48_000.0, 96, 8192), Some(960));
        assert_eq!(android_oboe_buffer_size(48_000.0, 2000, 1000), None);
        assert_eq!(android_oboe_buffer_size(44_100.0, 128, 512), Some(512));
    }

    #[test]
    fn burst_aware_target_prevents_underruns_on_large_aaudio_bursts() {
        let (out, mut p) = mk_harness(47_994.98, false, LocalTiming::Standard, true);
        let rate = 47_994.98;
        let out_rate: f64 = 44_100.0;
        let burst_frames = 3536usize; // Xiaomi 15 AAudio Legacy burst (~80.18 ms)
        out.ctrl
            .output_rate_bits
            .store(out_rate.to_bits(), Ordering::Release);
        out.ctrl
            .callback_burst_frames
            .store(burst_frames, Ordering::Release);

        // Simulate initial AAudio buffer callbacks before audio arrives.
        for _ in 0..(burst_frames * 2) {
            out.next_frame_for_test(out_rate);
        }

        // Steady 60Hz production paired with 3536-frame AAudio consumer bursts (~80.18ms).
        let mut device_accum = 0.0;
        for _ in 0..180 {
            let offset = p.enqueue(&out.ring, &out.ctrl, &vec![600; 811 * 2], rate, true);
            let step = crate::sim_thread::compute_paced_frame_duration(
                Duration::from_secs_f64(1.0 / 59.18),
                1,
                offset,
            );
            device_accum += step.as_secs_f64() * out_rate;
            while device_accum >= burst_frames as f64 {
                for _ in 0..burst_frames {
                    out.next_frame_for_test(out_rate);
                }
                device_accum -= burst_frames as f64;
            }
        }
        assert_eq!(out.underruns(), 0);
        assert_eq!(out.overruns(), 0);
        assert_eq!(out.starvation_events(), 0);
        assert!(out.audible_frames() > 80_000);
    }
}
