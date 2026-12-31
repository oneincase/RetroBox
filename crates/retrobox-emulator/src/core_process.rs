//! 一次装卡一个子进程。控制通道与核心自身 stdin/stdout/stderr 完全隔离，
//! 并使用 POSIX 共享内存双缓冲零拷贝传递高分辨率视频帧。
//! 子进程通信由专属异步传输线程（`retrobox-remote-sim`）及后台回收器完成，
//! UI 主线程与 `UiIo` 文件队列永不被核心调用或退卡卡死。

use crate::libretro::{
    ControllerInput, CoreControllerType, CoreInputDescriptor, CoreOptionEntry, PointerInput,
    SensorState, MAX_CONTROLLER_PORTS, NEUTRAL_SENSOR_STATE,
};
use crate::sim_thread::{compute_paced_frame_duration, SimFrame};
use retrobox_domain::netplay::{
    sha256_bytes, ExecutedDigestSnapshot, FrameExecutedReport, FrameGate, FrameGateDecision,
    LanIsolationConfig, NetplayPortInput, NETPLAY_PORTS,
};
use retrobox_domain::platform as platforms;
use retrobox_video::graphics::Options as DisplayOptions;
use std::{
    collections::{HashMap, VecDeque},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Child,
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicU8, Ordering},
        mpsc, Arc, Condvar, Mutex, OnceLock,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};


#[path = "core_process/wire.rs"]
mod wire;
use wire::*;
#[path = "core_process/graphic_packs.rs"]
mod graphic_packs;
#[path = "core_process/worker.rs"]
mod worker;
#[path = "core_process/arcade.rs"]
pub mod arcade;
#[path = "core_process/md_digest.rs"]
pub mod md_digest;
pub use worker::{raise_nofile_limit, worker};
pub(crate) use worker::report_warmup;
#[path = "core_process/lifecycle.rs"]
mod lifecycle;
pub use lifecycle::exit_worker;
pub(crate) use lifecycle::wait_for_active_save_reapers;
use lifecycle::*;
#[cfg(unix)]
#[path = "core_process/shm_unix.rs"]
mod shm_unix;
#[cfg(unix)]
use shm_unix::ShmMapping;

#[cfg(windows)]
#[path = "core_process_win.rs"]
mod win_backend;

#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(unix)]
use std::os::unix::net::UnixStream as Stream;
#[cfg(unix)]
type ShutdownHandle = Stream;
#[cfg(windows)]
use win_backend::{ShmMapping, WinPipeCancel as ShutdownHandle, WinPipeStream as Stream};
#[cfg(not(any(unix, windows)))]
type Stream = std::io::Cursor<Vec<u8>>;
#[cfg(not(any(unix, windows)))]
type ShutdownHandle = ();

#[cfg(unix)]
fn shutdown_stream(s: &Stream) {
    let _ = s.shutdown(std::net::Shutdown::Both);
}

#[cfg(windows)]
fn shutdown_stream(s: &Stream) {
    s.shutdown();
}

#[cfg(unix)]
fn cancel_shutdown_handle(h: &ShutdownHandle) {
    let _ = h.shutdown(std::net::Shutdown::Both);
}

#[cfg(windows)]
fn cancel_shutdown_handle(h: &ShutdownHandle) {
    h.cancel();
}

#[cfg(not(any(unix, windows)))]
fn cancel_shutdown_handle(_: &ShutdownHandle) {}

pub const FLAG: &str = "--retrobox-core-worker";
#[cfg(unix)]
const ENV_IPC_FD: &str = "RETROBOX_IPC_FD";
#[cfg(unix)]
const ENV_SHM_FD: &str = "RETROBOX_SHM_FD";
const ENV_SAVE_DIR: &str = "RETROBOX_SAVE_DIR";
const ENV_DISPLAY_OPTS: &str = "RETROBOX_DISPLAY_OPTS";
const ENV_WIIU_ADDON_HINTS: &str = "RETROBOX_WIIU_ADDON_HINTS";
const ENV_PORT_DEVICES: &str = "RETROBOX_PORT_DEVICES";
const ENV_NETPLAY_ISOLATED: &str = "RETROBOX_NETPLAY_ISOLATED";

const FRAME_STATUS_CORE_LOST: u8 = 1 << 0;
const FRAME_STATUS_SHUTDOWN: u8 = 1 << 1;
const FRAME_STATUS_MESSAGE: u8 = 1 << 2;
const FRAME_STATUS_AV_UPDATE: u8 = 1 << 3;
const FRAME_STATUS_MULTI_RUMBLE: u8 = 1 << 4;
const FRAME_STATUS_SENSORS: u8 = 1 << 5;
const PORT_WIRE_BYTES: usize = 10;
const PORTS_WIRE_LEN: usize = MAX_CONTROLLER_PORTS * PORT_WIRE_BYTES;

const FRAME: u8 = 1;
const SAVE: u8 = 2;
const LOAD: u8 = 3;
const RESET: u8 = 4;
const QUIT: u8 = 5;
const OPTIONS_LIST: u8 = 6;
const OPTIONS_SET: u8 = 7;
const OPTIONS_RESET: u8 = 8;
const SRAM: u8 = 9;
const KEY_EVENT: u8 = 10;
const DISC_STATUS: u8 = 11;
const DISC_SET: u8 = 12;
const RESTORE_SRAM: u8 = 13;
const SET_CONTROLLER_DEVICE: u8 = 14;
const SENSORS_SET: u8 = 15;
const DIGEST: u8 = 16;
const WORKER_STATS: u8 = 17;

const LIMIT: usize = 128 * 1024 * 1024;
const FRAME_QUEUE_CAPACITY: usize = 3;
// A queued SimFrame owns its PCM too. Allow a brief consumer stall in LAN mode.
const LAN_FRAME_QUEUE_CAPACITY: usize = 6;

fn trim_frame_queue<T>(queue: &mut VecDeque<T>, lan: bool) {
    let cap = if lan { LAN_FRAME_QUEUE_CAPACITY } else { FRAME_QUEUE_CAPACITY };
    while queue.len() > cap {
        queue.pop_front();
    }
}

#[test]
fn lan_retains_short_backlog_with_a_hard_limit() {
    let mut frames = VecDeque::from([1, 2, 3, 4, 5, 6, 7]);
    trim_frame_queue(&mut frames, true);
    assert_eq!(frames, [2, 3, 4, 5, 6, 7]);
    trim_frame_queue(&mut frames, false);
    assert_eq!(frames, [5, 6, 7]);
}
const STARTUP_TIMEOUT: Duration = Duration::from_secs(25);
const ZIP_EXTRACT_STARTUP_TIMEOUT: Duration = Duration::from_secs(300);
const WARMUP_FRAME_TIMEOUT: Duration = Duration::from_secs(90);
// Cemu 在 retro_run 内同步编译缓存。旧核心没有进度包，也要给首帧留足时间。
const WIIU_WARMUP_IDLE: Duration = Duration::from_secs(20 * 60);
const WIIU_WARMUP_LIMIT: Duration = Duration::from_secs(45 * 60);
const FRAME_WARMUP: u8 = 0xfc;
const STEADY_FRAME_TIMEOUT: Duration = Duration::from_secs(6);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(15);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(3);

/// 每槽位 36 MiB（足以容纳 4K `3840×2160×4` RGBA 帧）；macOS 仅对实际触碰页分配物理内存，
/// Linux 受限 `/dev/shm`（例如容器默认 64 MiB）自动降级为双 16 MiB（1440p）或管道内联。
const SHM_SLOTS: usize = 2;
const SHM_SLOT_BYTES: usize = 36 * 1024 * 1024;
const SHM_2D_SLOT_BYTES: usize = 4 * 1024 * 1024;
#[cfg(any(unix, test))]
const SHM_COMPACT_SLOT_BYTES: usize = 16 * 1024 * 1024;
#[cfg(any(unix, test))]
const SHM_HEADROOM_BYTES: u64 = 4 * 1024 * 1024;

const IPC_PROTOCOL_MAGIC: [u8; 4] = *b"RBIP";
const IPC_PROTOCOL_VERSION: u16 = 1;
const DEFAULT_QUIT_GRACE_WINDOW: Duration = Duration::from_millis(120);
const SAVE_FLUSH_QUIT_GRACE_WINDOW: Duration = Duration::from_millis(2500);

fn startup_timeout_for(platform: &str, rom: &Path) -> Duration {
    startup_timeout_with_addons(platform, rom, &[])
}

fn startup_timeout_with_addons(platform: &str, rom: &Path, addon_hints: &[PathBuf]) -> Duration {
    let is_zip = |p: &Path| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    };
    let zip_disc_platform = matches!(
        platform,
        "wiiu" | "saturn" | "ps1" | "segacd" | "dreamcast" | "pcfx"
    );
    if (zip_disc_platform && is_zip(rom))
        || (platform == "wiiu" && addon_hints.iter().any(|p| is_zip(p)))
    {
        ZIP_EXTRACT_STARTUP_TIMEOUT
    } else {
        STARTUP_TIMEOUT
    }
}

pub(crate) fn shm_slot_bytes_for_platform(platform: &str) -> usize {
    match platform {
        "3ds" | "ps1" | "psp" | "n64" | "nds" | "dreamcast" | "psv" | "wiiu" => SHM_SLOT_BYTES,
        _ => SHM_2D_SLOT_BYTES,
    }
}

pub(crate) fn quit_grace_window_for_platform(platform: &str) -> Duration {
    match platform {
        "wiiu" | "psv" | "gc" | "wii" | "ps2" | "3ds" | "psp" | "n64" | "dreamcast" => {
            SAVE_FLUSH_QUIT_GRACE_WINDOW
        }
        _ => DEFAULT_QUIT_GRACE_WINDOW,
    }
}

#[cfg(any(unix, test))]
fn select_shm_slot_bytes_for_platform(available_bytes: Option<u64>, platform: &str) -> Option<usize> {
    let target = shm_slot_bytes_for_platform(platform);
    let Some(avail) = available_bytes else {
        return Some(target);
    };
    if target == SHM_2D_SLOT_BYTES {
        return (avail >= (SHM_SLOTS * SHM_2D_SLOT_BYTES) as u64 + SHM_HEADROOM_BYTES)
            .then_some(SHM_2D_SLOT_BYTES);
    }
    if avail >= (SHM_SLOTS * SHM_SLOT_BYTES) as u64 + SHM_HEADROOM_BYTES {
        Some(SHM_SLOT_BYTES)
    } else if avail >= (SHM_SLOTS * SHM_COMPACT_SLOT_BYTES) as u64 + SHM_HEADROOM_BYTES {
        Some(SHM_COMPACT_SLOT_BYTES)
    } else {
        None
    }
}

#[cfg(any(unix, test))]
#[allow(dead_code)]
fn select_shm_slot_bytes(available_bytes: Option<u64>) -> Option<usize> {
    select_shm_slot_bytes_for_platform(available_bytes, "wiiu")
}

#[cfg(target_os = "linux")]
fn probe_shm_available_bytes() -> Option<u64> {
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(b"/dev/shm\0".as_ptr().cast(), &mut stat) };
    if rc != 0 {
        return None;
    }
    let unit = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    Some((stat.f_bavail as u64).saturating_mul(unit))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn probe_shm_available_bytes() -> Option<u64> {
    None
}

pub const HW_BACKEND_SW: u8 = 0;
pub const HW_BACKEND_GL: u8 = 1;
pub const HW_BACKEND_VULKAN: u8 = 2;
pub const HW_BACKEND_METAL: u8 = 3;

/// `FRAME` 响应 `hdr[0]` 标记该帧通过 macOS 跨进程 `IOSurfaceID`（4 字节 LE）零拷贝交付。
const SHM_SLOT_IOSURFACE_ID: u8 = 0xFE;
/// `FRAME` 响应 `hdr[0]` 标记该帧与上一帧像素完全相同（core dupe），跳过 SHM 读写与内存拷贝。
const SHM_SLOT_DUPED: u8 = 0xFD;

/// 父进程读取端小缓冲包装：把 worker 单次合并写入的整帧回复一次 `read()` 全部收入 L1 缓存，
/// 消除 `hdr` + `sid` + `audio_len` + `audio` + `av` 逐字段 `read_exact` 的多次系统调用开销。
#[cfg(any(unix, windows, test))]
struct BufferedStream<S> {
    inner: S,
    buf: [u8; 8192],
    pos: usize,
    filled: usize,
}

#[cfg(any(unix, windows, test))]
impl<S> BufferedStream<S> {
    fn new(inner: S) -> Self {
        Self {
            inner,
            buf: [0u8; 8192],
            pos: 0,
            filled: 0,
        }
    }
}

#[cfg(any(unix, windows))]
impl BufferedStream<Stream> {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.set_read_timeout(timeout)
    }

    fn shutdown(&self) {
        shutdown_stream(&self.inner);
    }
}

#[cfg(any(unix, windows, test))]
impl<S: Read> Read for BufferedStream<S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.pos < self.filled {
            let n = (self.filled - self.pos).min(out.len());
            out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        if out.len() >= self.buf.len() {
            return self.inner.read(out);
        }
        let n = self.inner.read(&mut self.buf)?;
        if n == 0 {
            return Ok(0);
        }
        let take = n.min(out.len());
        out[..take].copy_from_slice(&self.buf[..take]);
        self.pos = take;
        self.filled = n;
        Ok(take)
    }
}

#[cfg(any(unix, windows, test))]
impl<S: Write> Write for BufferedStream<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub struct Output {
    pub image: Option<(Vec<u8>, u32, u32)>,
    pub io_surface: Option<(u32, u32, u32)>,
    pub audio: Vec<i16>,
    pub aspect: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerDigest {
    pub supported: bool,
    pub state_bytes: u32,
    pub state_sha256: [u8; 32],
    pub has_sram: bool,
    pub sram_bytes: u32,
    pub sram_sha256: [u8; 32],
    pub exec_count: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetplayStepKind {
    Warmup,
    MatchFrame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetplayControlPhase {
    PreStart,
    Running,
    Paused,
    Ended,
}

pub struct NetplayFrameOutput {
    pub output: Output,
    pub video_sha256: [u8; 32],
    pub audio_sha256: [u8; 32],
}

pub(crate) struct NetplayController {
    arcade_files: Option<[u8; 32]>,
    arcade_route: Option<retrobox_domain::netplay::ArcadeRoute>,
    phase: NetplayControlPhase,
    warmup_target: u32,
    warmup_done: u32,
    next_frame: u64,
    input_epoch: u64,
    pending_token: u64,
    token_seq: u64,
    external_gate: Option<Box<dyn FrameGate>>,
}

impl NetplayController {
    pub(crate) fn new(warmup_target: u32, external_gate: Option<Box<dyn FrameGate>>) -> Self {
        Self {
            arcade_files: None,
            arcade_route: None,
            phase: NetplayControlPhase::PreStart,
            warmup_target,
            warmup_done: 0,
            next_frame: 0,
            input_epoch: 1,
            pending_token: 0,
            token_seq: 1,
            external_gate,
        }
    }

    fn alloc_token(&mut self) -> u64 {
        let tok = self.token_seq;
        self.token_seq = self.token_seq.wrapping_add(1).max(1);
        tok
    }

    fn issue_warmup_ticket(&mut self) -> io::Result<(u64, u64)> {
        if self.phase != NetplayControlPhase::PreStart {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "warmup only permitted before match start",
            ));
        }
        if self.warmup_done >= self.warmup_target {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "profile warmup frame budget exhausted",
            ));
        }
        let tok = self.alloc_token();
        self.pending_token = tok;
        Ok((u64::from(self.warmup_done), tok))
    }

    fn begin_match(&mut self) -> io::Result<()> {
        if self.phase != NetplayControlPhase::PreStart {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "match already started or ended",
            ));
        }
        if self.warmup_done < self.warmup_target {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "profile warmup frames incomplete before start",
            ));
        }
        self.phase = NetplayControlPhase::Running;
        self.next_frame = 0;
        self.pending_token = 0;
        Ok(())
    }

    fn set_paused(&mut self, paused: bool) {
        if paused && self.phase == NetplayControlPhase::Running {
            self.phase = NetplayControlPhase::Paused;
            self.pending_token = 0;
        } else if !paused && self.phase == NetplayControlPhase::Paused {
            self.phase = NetplayControlPhase::Running;
        }
    }

    fn set_epoch(&mut self, new_epoch: u64) {
        if new_epoch > self.input_epoch {
            self.input_epoch = new_epoch;
            self.pending_token = 0;
        }
    }

    fn end(&mut self) {
        self.phase = NetplayControlPhase::Ended;
        self.pending_token = 0;
    }

    fn issue_match_ticket(&mut self, frame: u64, epoch: u64) -> io::Result<u64> {
        if self.phase != NetplayControlPhase::Running {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "netplay match is not in Running phase",
            ));
        }
        if frame != self.next_frame || epoch != self.input_epoch {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "netplay step out of frame/epoch order",
            ));
        }
        let tok = self.alloc_token();
        self.pending_token = tok;
        Ok(tok)
    }

    fn authorize_and_consume(
        &mut self,
        kind: NetplayStepKind,
        frame: u64,
        epoch: u64,
        token: u64,
    ) -> io::Result<()> {
        if token == 0 || token != self.pending_token {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unauthorized netplay step token",
            ));
        }
        match kind {
            NetplayStepKind::Warmup => {
                if self.phase != NetplayControlPhase::PreStart
                    || self.warmup_done >= self.warmup_target
                    || frame != u64::from(self.warmup_done)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "unauthorized netplay warmup step",
                    ));
                }
                self.pending_token = 0;
                self.warmup_done += 1;
                Ok(())
            }
            NetplayStepKind::MatchFrame => {
                if self.phase != NetplayControlPhase::Running
                    || frame != self.next_frame
                    || epoch != self.input_epoch
                {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "unauthorized netplay match step",
                    ));
                }
                self.pending_token = 0;
                self.next_frame += 1;
                Ok(())
            }
        }
    }
}

enum CtrlMsg {
    StepFrame {
        ports: [ControllerInput; MAX_CONTROLLER_PORTS],
        point: Option<PointerInput>,
        reply: mpsc::SyncSender<io::Result<Output>>,
    },
    AuthorizedStep {
        kind: NetplayStepKind,
        frame: u64,
        epoch: u64,
        token: u64,
        ports: [ControllerInput; MAX_CONTROLLER_PORTS],
        hash_av: bool,
        reply: mpsc::SyncSender<io::Result<NetplayFrameOutput>>,
    },
    Digest {
        reply: mpsc::SyncSender<io::Result<WorkerDigest>>,
    },
    WorkerStats {
        reply: mpsc::SyncSender<io::Result<u64>>,
    },
    Save {
        reply: mpsc::SyncSender<io::Result<Vec<u8>>>,
    },
    Restore {
        data: Option<Vec<u8>>,
        reply: mpsc::SyncSender<io::Result<()>>,
    },
    RestoreSram {
        data: Vec<u8>,
        reply: mpsc::SyncSender<bool>,
    },
    SramSnapshot {
        reply: mpsc::SyncSender<Option<Vec<u8>>>,
    },
    OptionsList {
        reply: mpsc::SyncSender<io::Result<Vec<CoreOptionEntry>>>,
    },
    OptionsSet {
        key: String,
        value: String,
        reply: mpsc::SyncSender<Result<Vec<CoreOptionEntry>, String>>,
    },
    OptionsReset {
        reply: mpsc::SyncSender<io::Result<Vec<CoreOptionEntry>>>,
    },
    SetDisc {
        index: u32,
        reply: mpsc::SyncSender<Result<(u32, u32), String>>,
    },
    SetControllerDevice {
        port: u32,
        device_id: u32,
        reply: mpsc::SyncSender<bool>,
    },
    Quit,
}

#[derive(Clone, Copy, Debug)]
pub struct WarmupProgress {
    pub started: Instant,
    pub stage: u8,
    pub done: u32,
    pub total: u32,
}

type WarmupSlot = Arc<Mutex<Option<WarmupProgress>>>;

struct RemoteState {
    warmup: Option<WarmupSlot>,
    rate: f64,
    fps: f64,
    /// 运行期实时标称帧率（milli-fps，例如 30000 = 30.0 FPS；随 `SET_SYSTEM_AV_INFO` 更新）。
    live_fps_milli: AtomicU32,
    running: AtomicBool,
    pump_enabled: AtomicBool,
    paused: AtomicBool,
    ports: Mutex<crate::sim_thread::PortBuffer>,
    point: AtomicU64,
    tap_point: AtomicU64,
    speed: AtomicU32,
    ticks: AtomicU64,
    core_lost: AtomicBool,
    worker_cpu_us: AtomicU64,
    hw_backend: AtomicU8,
    disc_status: AtomicU64,
    rumble: AtomicU32,
    port_rumble: [AtomicU32; MAX_CONTROLLER_PORTS],
    sensor_active_mask: AtomicU8,
    sensors: Mutex<[SensorState; MAX_CONTROLLER_PORTS]>,
    sensors_dirty: AtomicBool,
    pacing_offset_ns: AtomicI64,
    worker_lost: Mutex<Option<String>>,
    cached_options: Mutex<Vec<CoreOptionEntry>>,
    input_descriptors: Mutex<Vec<CoreInputDescriptor>>,
    controller_info: Mutex<[Vec<CoreControllerType>; MAX_CONTROLLER_PORTS]>,
    frames: Mutex<VecDeque<SimFrame>>,
    frame_wakeup: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    lan_audio: OnceLock<super::audio::LanAudioFeed>,
    key_events: Mutex<VecDeque<(bool, String)>>,
    frame_seq: AtomicU64,
    netplay: Option<Mutex<NetplayController>>,
}

impl RemoteState {
    fn publish_frame(&self, frames: &mut VecDeque<SimFrame>) {
        self.feed_audio(frames.back().unwrap());
        if self.is_netplay() {
            // LAN audio has already been submitted independently.
            trim_frame_queue(frames, true);
        } else {
            crate::sim_thread::trim_local_frames(frames, FRAME_QUEUE_CAPACITY);
        }
    }

    fn feed_audio(&self, frame: &SimFrame) {
        if let Some(feed) = self.lan_audio.get() {
            if !self.paused.load(Ordering::Acquire) {
                let offset = feed.submit(frame.frame_seq, &frame.audio, frame.sample_rate);
                self.pacing_offset_ns.store(offset, Ordering::Relaxed);
            }
        }
    }

    fn notify_frame_ready(&self) {
        let cb = self.frame_wakeup.lock().ok().and_then(|g| g.clone());
        if let Some(wake) = cb {
            wake();
        }
    }

    fn is_netplay(&self) -> bool {
        self.netplay.is_some()
    }

    fn warmup_timeout(&self) -> Duration {
        if self.warmup.is_some() {
            WIIU_WARMUP_IDLE
        } else {
            WARMUP_FRAME_TIMEOUT
        }
    }
}

#[inline]
fn pack_rumble(pair: (u16, u16)) -> u32 {
    (u32::from(pair.0) << 16) | u32::from(pair.1)
}

#[inline]
fn unpack_rumble(packed: u32) -> (u16, u16) {
    ((packed >> 16) as u16, packed as u16)
}

struct SpawnedChild {
    child: Child,
    #[cfg(windows)]
    job: Option<win_backend::WinJob>,
}

pub struct Remote {
    pub graphic_pack_paths: HashMap<String, String>,
    pub arcade_files: Option<[u8; 32]>,
    pub identity: String,
    pub rate: f64,
    pub fps: Option<f64>,
    pub supports_save_state: bool,
    pub supports_sram: bool,
    state: Arc<RemoteState>,
    ctrl_tx: mpsc::Sender<CtrlMsg>,
    shutdown_fd: Mutex<Option<ShutdownHandle>>,
    actor: Mutex<Option<JoinHandle<()>>>,
    child: Mutex<Option<SpawnedChild>>,
    reaper: Mutex<Option<JoinHandle<()>>>,
    quit_grace: Duration,
    save_dir: Option<PathBuf>,
    #[cfg(any(unix, windows))]
    _shm: Option<Arc<ShmMapping>>,
}

fn uses_isolated_worker_with_override(platform: &str, in_process_override: Option<&str>) -> bool {
    let desktop_supported = cfg!(any(
        target_os = "macos",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "windows"
    ));
    if !desktop_supported || platform.trim().is_empty() {
        return false;
    }
    if matches!(platform, "nds" | "dreamcast" | "3ds") {
        return true;
    }
    in_process_override.map(str::trim) != Some("1")
}

/// 是否使用 `--retrobox-core-worker` 独立子进程隔离加载。
/// 在 Unix（含 macOS）上默认对**全部平台**启用独立子进程隔离，彻底消除：
/// - 跨核心静态 Libretro 全局状态互相污染；
/// - PCSX2/Dolphin/Citra/PPSSPP/Flycast/JVM 对 UI 进程注册信号与 Mach 异常端口造成的卡死；
/// - C++ 核心后台线程/显存/内存（4GB+ 泄露）留在 UI 进程内无法卸载；
/// - `unload_game` / `retro_run` / 析构死锁拖死主线程。
/// 若诊断需要切回同进程运行除 nds/dreamcast/3ds 外的核心，可设 `RETROBOX_IN_PROCESS_CORES=1`。
pub fn uses_isolated_worker(platform: &str) -> bool {
    let raw = std::env::var("RETROBOX_IN_PROCESS_CORES").ok();
    uses_isolated_worker_with_override(platform, raw.as_deref())
}

fn dev_core_dir() -> PathBuf {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    retrobox_domain::platform::dev_core_dir_for_workspace(
        &repo_root,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

/// 按子进程 `exe` 解析该核心预期加载路径旁边的 `libMoltenVK.dylib` sidecar，
/// 使子进程 `ash` 与核心 `@loader_path/libMoltenVK.dylib` 共享同一份动态库镜像。
/// 查找随安装包分发的内置精简 JRE 根目录（覆盖 Windows `exe/jre`、Linux `lib/retrobox/jre` 与 macOS `Resources/jre`）。
pub fn resolve_bundled_jre_dir_in(exe: &Path) -> Option<PathBuf> {
    let exe_dir = exe.parent()?;
    let candidates = [
        exe_dir.join("jre"),
        exe_dir.join("runtime/jre"),
        exe_dir.join("../Resources/jre"),
        exe_dir.join("../lib/retrobox/jre"),
        exe_dir.join("../share/retrobox/jre"),
    ];
    for root in candidates {
        let bin = root.join("bin");
        if bin.join("javaw.exe").is_file()
            || bin.join("java.exe").is_file()
            || bin.join("java").is_file()
        {
            return Some(root);
        }
    }
    None
}

#[cfg(any(unix, windows))]
fn configure_bundled_jre_env(exe: &Path, platform: &str, cmd: &mut std::process::Command) {
    if platform != "java" {
        return;
    }
    let Some(jre_home) = resolve_bundled_jre_dir_in(exe) else {
        return;
    };
    let bin_dir = jre_home.join("bin");
    cmd.env("JAVA_HOME", &jre_home);
    let mut entries = vec![bin_dir];
    if let Some(existing) = std::env::var_os("PATH") {
        entries.extend(std::env::split_paths(&existing));
    }
    if let Ok(joined) = std::env::join_paths(entries) {
        cmd.env("PATH", joined);
    }
}

pub fn resolve_sidecar_vulkan_library_in(
    exe: &Path,
    profile: &platforms::PlatformProfile,
    dev_dir: &Path,
) -> Option<PathBuf> {
    let filename = profile.default_core_filename();
    let core_path = if let Ok(path) = std::env::var(profile.core_env_var) {
        PathBuf::from(path)
    } else if let Some(resources) = exe
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("Resources").join(&filename))
        .filter(|p| p.exists())
    {
        resources
    } else {
        dev_dir.join(&filename)
    };
    let sidecar = core_path.parent()?.join("libMoltenVK.dylib");
    sidecar.exists().then_some(sidecar)
}

#[cfg(any(unix, windows))]
struct FrameReply {
    image: Option<(Arc<Vec<u8>>, u32, u32)>,
    io_surface: Option<(u32, u32, u32)>,
    io_surface_lease: Option<Arc<retrobox_video::enhance::NativeSurfaceLease>>,
    audio: Vec<i16>,
    aspect: f32,
    core_lost: bool,
    shutdown_requested: bool,
    core_message: Option<String>,
    hw_backend: u8,
    worker_cpu_us: u64,
    disc: Option<(u32, u32)>,
    rumble: (u16, u16),
    extra_rumble: Option<[(u16, u16); MAX_CONTROLLER_PORTS - 1]>,
    sensor_active_mask: Option<u8>,
    av_update: Option<(Option<f64>, Option<f64>)>,
}

#[cfg(any(unix, windows))]
#[derive(Default)]
struct FrameScratch {
    warmup: Option<WarmupSlot>,
    last_timeout: Option<Duration>,
    audio_raw: Vec<u8>,
    /// 4 槽可回收大帧缓冲池：当下游不再持有引用 (`Arc::get_mut`) 时直接复用已常驻物理页，
    /// 消除高倍率 3D（8–33 MiB/帧）每秒 60 次 `mmap`/`munmap` 软缺页开销。
    pixel_pool: Vec<Arc<Vec<u8>>>,
    /// 最近一次解码完成的 CPU 帧（供 `SHM_SLOT_DUPED` 零拷贝 O(1) 复用）。
    last_frame: Option<(Arc<Vec<u8>>, u32, u32)>,
}

#[cfg(any(unix, windows))]
impl FrameScratch {
    fn acquire_pixel_buffer(&mut self, nbytes: usize, fill: impl FnOnce(&mut [u8]) -> io::Result<()>) -> io::Result<Arc<Vec<u8>>> {
        if let Some(idx) = self
            .pixel_pool
            .iter_mut()
            .position(|slot| Arc::get_mut(slot).is_some())
        {
            let vec = Arc::get_mut(&mut self.pixel_pool[idx]).unwrap();
            vec.resize(nbytes, 0);
            fill(vec.as_mut_slice())?;
            return Ok(Arc::clone(&self.pixel_pool[idx]));
        }
        let mut vec = vec![0u8; nbytes];
        fill(vec.as_mut_slice())?;
        let arc = Arc::new(vec);
        if self.pixel_pool.len() < 4 {
            self.pixel_pool.push(Arc::clone(&arc));
        }
        Ok(arc)
    }
}

fn warmup_budget(elapsed: Duration) -> io::Result<Duration> {
    let remaining = WIIU_WARMUP_LIMIT.saturating_sub(elapsed);
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Cemu warmup timed out",
        ));
    }
    Ok(remaining.min(WIIU_WARMUP_IDLE))
}

// A cache update is a fixed-size intermediate frame header, never a video slot.
#[cfg(any(unix, windows))]
fn read_frame_header(
    s: &mut BufferedStream<Stream>,
    scratch: &mut FrameScratch,
    timeout: Duration,
    hdr: &mut [u8; 28],
) -> io::Result<()> {
    let Some(slot) = &scratch.warmup else {
        s.read_exact(hdr)?;
        if hdr[0] == FRAME_WARMUP {
            return Err(invalid());
        }
        return Ok(());
    };
    let started = Instant::now();
    let mut last_stage = 0;
    if timeout == WIIU_WARMUP_IDLE {
        *slot.lock().unwrap() = Some(WarmupProgress {
            started,
            stage: 0,
            done: 0,
            total: 0,
        });
    }
    let result = loop {
        if let Err(err) = s.read_exact(hdr) {
            break Err(err);
        }
        if hdr[0] != FRAME_WARMUP {
            break Ok(());
        }
        let stage = hdr[1];
        if !matches!(stage, 1 | 2) {
            break Err(invalid());
        }
        let done = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
        let total = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
        if last_stage != stage {
            #[cfg(debug_assertions)]
            eprintln!("[Cemu] cache stage={stage} entries={total}");
            last_stage = stage;
        }
        *slot.lock().unwrap() = Some(WarmupProgress {
            started,
            stage,
            done,
            total,
        });
        match warmup_budget(started.elapsed()) {
            Ok(budget) => ensure_read_timeout(s, &mut scratch.last_timeout, budget),
            Err(err) => break Err(err),
        }
    };
    if timeout == WIIU_WARMUP_IDLE || last_stage != 0 {
        *slot.lock().unwrap() = None;
    }
    result
}

#[cfg(any(unix, windows))]
fn ensure_read_timeout(
    s: &mut BufferedStream<Stream>,
    last: &mut Option<Duration>,
    timeout: Duration,
) {
    if *last != Some(timeout) {
        if s.set_read_timeout(Some(timeout)).is_ok() {
            *last = Some(timeout);
        }
    }
}

#[cfg(any(unix, windows, test))]
fn apply_frame_reply_telemetry(
    state: &Arc<RemoteState>,
    reply: &FrameReply,
    fps: &mut f64,
    rate: &mut f64,
) -> Option<Duration> {
    state
        .core_lost
        .store(reply.core_lost || reply.shutdown_requested, Ordering::Relaxed);
    state.hw_backend.store(reply.hw_backend, Ordering::Relaxed);
    state
        .worker_cpu_us
        .store(reply.worker_cpu_us, Ordering::Relaxed);
    state
        .disc_status
        .store(pack_disc(reply.disc), Ordering::Relaxed);
    let p0 = pack_rumble(reply.rumble);
    state.rumble.store(p0, Ordering::Relaxed);
    state.port_rumble[0].store(p0, Ordering::Relaxed);
    if let Some(extra) = reply.extra_rumble {
        for (idx, pair) in extra.iter().enumerate() {
            if let Some(slot) = state.port_rumble.get(idx + 1) {
                slot.store(pack_rumble(*pair), Ordering::Relaxed);
            }
        }
    }
    if let Some(mask) = reply.sensor_active_mask {
        state.sensor_active_mask.store(mask, Ordering::Relaxed);
    }
    if (reply.core_lost || reply.shutdown_requested) && state.running.load(Ordering::Acquire) {
        if let Some(msg) = reply.core_message.as_ref() {
            *state.worker_lost.lock().unwrap() = Some(msg.clone());
        } else if reply.shutdown_requested {
            *state.worker_lost.lock().unwrap() = Some("核心请求关闭会话".to_owned());
        }
    }
    let mut next_frame_time = None;
    if let Some((next_fps, next_rate)) = reply.av_update {
        if let Some(f) = next_fps.filter(|f| (*f - *fps).abs() > 0.01) {
            *fps = f;
            state
                .live_fps_milli
                .store((f * 1000.0).round() as u32, Ordering::Relaxed);
            next_frame_time = Some(Duration::from_secs_f64(1.0 / f));
        }
        if let Some(r) = next_rate {
            *rate = r;
        }
    }
    next_frame_time
}

#[cfg(any(unix, windows))]
#[allow(dead_code)]
fn send_frame_rpc(
    s: &mut BufferedStream<Stream>,
    shm: Option<&ShmMapping>,
    ports: &[ControllerInput; MAX_CONTROLLER_PORTS],
    point: Option<PointerInput>,
    read_timeout: Duration,
) -> io::Result<FrameReply> {
    let mut scratch = FrameScratch::default();
    send_frame_rpc_with_scratch(s, shm, ports, point, read_timeout, &mut scratch)
}

#[cfg(any(unix, windows))]
fn send_frame_rpc_with_scratch(
    s: &mut BufferedStream<Stream>,
    shm: Option<&ShmMapping>,
    ports: &[ControllerInput; MAX_CONTROLLER_PORTS],
    point: Option<PointerInput>,
    read_timeout: Duration,
    scratch: &mut FrameScratch,
) -> io::Result<FrameReply> {
    ensure_read_timeout(s, &mut scratch.last_timeout, read_timeout);
    // b[2]: 0 = 无指针，1 = 指针存在且按下，2 = 仅移动悬停（未按下）。
    let pointer_flag = match point {
        Some(p) if p.pressed => 1u8,
        Some(_) => 2u8,
        None => 0u8,
    };
    let mut request = [0u8; 7 + PORTS_WIRE_LEN];
    request[0] = FRAME;
    request[1] = MAX_CONTROLLER_PORTS as u8;
    request[2] = pointer_flag;
    if let Some(p) = point {
        request[3..5].copy_from_slice(&p.x.to_le_bytes());
        request[5..7].copy_from_slice(&p.y.to_le_bytes());
    }
    request[7..].copy_from_slice(&encode_ports(ports));
    s.write_all(&request)?;

    let mut hdr = [0u8; 28];
    read_frame_header(s, scratch, read_timeout, &mut hdr)?;
    let shm_slot = hdr[0];
    let status_flags = hdr[1];
    let core_lost = (status_flags & FRAME_STATUS_CORE_LOST) != 0;
    let shutdown_requested = (status_flags & FRAME_STATUS_SHUTDOWN) != 0;
    let has_message = (status_flags & FRAME_STATUS_MESSAGE) != 0;
    let has_av_update = (status_flags & FRAME_STATUS_AV_UPDATE) != 0;
    let has_multi_rumble = (status_flags & FRAME_STATUS_MULTI_RUMBLE) != 0;
    let has_sensors = (status_flags & FRAME_STATUS_SENSORS) != 0;
    let hw_backend = hdr[2];
    let has_disc = hdr[3] != 0;
    let w = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    let h = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
    let aspect = f32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
    let worker_cpu_us = u64::from_le_bytes([
        hdr[16], hdr[17], hdr[18], hdr[19], hdr[20], hdr[21], hdr[22], hdr[23],
    ]);
    let rumble = (
        u16::from_le_bytes([hdr[24], hdr[25]]),
        u16::from_le_bytes([hdr[26], hdr[27]]),
    );
    let disc = if has_disc {
        let cur = number(s)?;
        let total = number(s)?;
        (total > 1).then_some((cur.min(total - 1), total))
    } else {
        None
    };

    let (image, io_surface, io_surface_lease) = match (w, h) {
        (0, 0) => (None, None, None),
        (1..=8192, 1..=8192) if shm_slot == SHM_SLOT_IOSURFACE_ID => {
            let mut id_bytes = [0u8; 4];
            s.read_exact(&mut id_bytes)?;
            let sid = u32::from_le_bytes(id_bytes);
            let lease = crate::runtime::retain_iosurface_lease(sid);
            (None, (sid != 0).then_some((sid, w, h)), lease)
        }
        (1..=8192, 1..=8192) if shm_slot == SHM_SLOT_DUPED => {
            let reused = scratch
                .last_frame
                .as_ref()
                .filter(|(_, lw, lh)| *lw == w && *lh == h)
                .map(|(arc, lw, lh)| (Arc::clone(arc), *lw, *lh));
            (reused, None, None)
        }
        (1..=8192, 1..=8192) if u64::from(w) * u64::from(h) * 4 <= 64 * 1024 * 1024 => {
            let nbytes = (w as usize) * (h as usize) * 4;
            let pixels = if shm_slot < SHM_SLOTS as u8 {
                let shm = shm.ok_or_else(invalid)?;
                scratch.acquire_pixel_buffer(nbytes, |dst| {
                    if shm.read_slot_into(shm_slot as usize, dst) {
                        Ok(())
                    } else {
                        Err(invalid())
                    }
                })?
            } else {
                scratch.acquire_pixel_buffer(nbytes, |dst| s.read_exact(dst))?
            };
            scratch.last_frame = Some((Arc::clone(&pixels), w, h));
            (Some((pixels, w, h)), None, None)
        }
        _ => return Err(invalid()),
    };
    receive_into(s, 1024 * 1024, &mut scratch.audio_raw)?;
    if scratch.audio_raw.len() % 2 != 0 {
        return Err(invalid());
    }
    let audio = decode_i16_le_bytes(&scratch.audio_raw);
    let core_message = if has_message {
        let raw = receive(s, 4096)?;
        Some(String::from_utf8_lossy(&raw).into_owned())
    } else {
        None
    };
    let av_update = if has_av_update {
        let mut av_bytes = [0u8; 8];
        s.read_exact(&mut av_bytes)?;
        let fps_milli = u32::from_le_bytes([av_bytes[0], av_bytes[1], av_bytes[2], av_bytes[3]]);
        let rate_u32 = u32::from_le_bytes([av_bytes[4], av_bytes[5], av_bytes[6], av_bytes[7]]);
        let fps_opt = (fps_milli > 1000 && fps_milli < 1_000_000).then(|| f64::from(fps_milli) / 1000.0);
        let rate_opt = (4000..=384_000).contains(&rate_u32).then(|| f64::from(rate_u32));
        Some((fps_opt, rate_opt))
    } else {
        None
    };
    let extra_rumble = if has_multi_rumble {
        let mut er = [(0u16, 0u16); MAX_CONTROLLER_PORTS - 1];
        let mut raw = [0u8; (MAX_CONTROLLER_PORTS - 1) * 4];
        s.read_exact(&mut raw)?;
        for (idx, chunk) in raw.chunks_exact(4).enumerate() {
            er[idx] = (
                u16::from_le_bytes([chunk[0], chunk[1]]),
                u16::from_le_bytes([chunk[2], chunk[3]]),
            );
        }
        Some(er)
    } else {
        None
    };
    let sensor_active_mask = if has_sensors {
        let mut b = [0u8; 1];
        s.read_exact(&mut b)?;
        Some(b[0])
    } else {
        None
    };
    Ok(FrameReply {
        image,
        io_surface,
        io_surface_lease,
        audio,
        aspect,
        core_lost,
        shutdown_requested,
        core_message,
        hw_backend,
        worker_cpu_us,
        disc,
        rumble,
        extra_rumble,
        sensor_active_mask,
        av_update,
    })
}

fn netplay_forbidden_io() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "command forbidden during netplay session",
    )
}

fn netplay_ports_to_controller(
    ports: &[NetplayPortInput; NETPLAY_PORTS],
) -> [ControllerInput; MAX_CONTROLLER_PORTS] {
    std::array::from_fn(|i| ControllerInput {
        buttons: ports[i].buttons,
        lx: ports[i].lx,
        ly: ports[i].ly,
        rx: ports[i].rx,
        ry: ports[i].ry,
    })
}

fn hash_av_reply(image: Option<&(Arc<Vec<u8>>, u32, u32)>, audio: &[i16]) -> ([u8; 32], [u8; 32]) {
    let v_hash = if let Some((pixels, w, h)) = image {
        let mut buf = Vec::with_capacity(8 + pixels.len());
        buf.extend_from_slice(&w.to_le_bytes());
        buf.extend_from_slice(&h.to_le_bytes());
        buf.extend_from_slice(pixels);
        sha256_bytes(&buf)
    } else {
        [0u8; 32]
    };
    let a_hash = if audio.is_empty() {
        [0u8; 32]
    } else {
        let mut raw = Vec::with_capacity(audio.len() * 2);
        extend_i16_le_bytes(&mut raw, audio);
        sha256_bytes(&raw)
    };
    (v_hash, a_hash)
}

#[cfg(any(unix, windows))]
fn send_digest_rpc(s: &mut BufferedStream<Stream>) -> io::Result<WorkerDigest> {
    s.write_all(&[DIGEST])?;
    let mut pkt = [0u8; 1 + 4 + 32 + 1 + 4 + 32 + 8];
    s.read_exact(&mut pkt)?;
    let supported = pkt[0] != 0;
    let state_bytes = u32::from_le_bytes([pkt[1], pkt[2], pkt[3], pkt[4]]);
    let mut state_sha256 = [0u8; 32];
    state_sha256.copy_from_slice(&pkt[5..37]);
    let has_sram = pkt[37] != 0;
    let sram_bytes = u32::from_le_bytes([pkt[38], pkt[39], pkt[40], pkt[41]]);
    let mut sram_sha256 = [0u8; 32];
    sram_sha256.copy_from_slice(&pkt[42..74]);
    let exec_count = u64::from_le_bytes([
        pkt[74], pkt[75], pkt[76], pkt[77], pkt[78], pkt[79], pkt[80], pkt[81],
    ]);
    Ok(WorkerDigest {
        supported,
        state_bytes,
        state_sha256,
        has_sram,
        sram_bytes,
        sram_sha256,
        exec_count,
    })
}

#[cfg(any(unix, windows))]
fn handle_control(
    s: &mut BufferedStream<Stream>,
    shm: Option<&ShmMapping>,
    state: &Arc<RemoteState>,
    msg: CtrlMsg,
    scratch: &mut FrameScratch,
    fps: &mut f64,
    rate: &mut f64,
) -> bool {
    if !matches!(
        msg,
        CtrlMsg::Quit | CtrlMsg::StepFrame { .. } | CtrlMsg::AuthorizedStep { .. }
    ) {
        ensure_read_timeout(s, &mut scratch.last_timeout, TRANSFER_TIMEOUT);
    }
    let is_netplay = state.is_netplay();
    match msg {
        CtrlMsg::Quit => {
            state.rumble.store(0, Ordering::Relaxed);
            for slot in &state.port_rumble {
                slot.store(0, Ordering::Relaxed);
            }
            let _ = s.write_all(&[QUIT]);
            s.shutdown();
            return false;
        }
        CtrlMsg::StepFrame {
            ports,
            point,
            reply,
        } => {
            if is_netplay {
                let _ = reply.send(Err(netplay_forbidden_io()));
                return true;
            }
            let res = send_frame_rpc_with_scratch(
                s,
                shm,
                &ports,
                point,
                state.warmup_timeout(),
                scratch,
            )
            .map(|f| {
                let _ = apply_frame_reply_telemetry(state, &f, fps, rate);
                Output {
                    image: f.image.map(|(arc, w, h)| ((*arc).clone(), w, h)),
                    io_surface: f.io_surface,
                    audio: f.audio,
                    aspect: f.aspect,
                }
            });
            let _ = reply.send(res);
        }
        CtrlMsg::AuthorizedStep {
            kind,
            frame,
            epoch,
            token,
            ports,
            hash_av,
            reply,
        } => {
            let auth_res = match &state.netplay {
                Some(mtx) => mtx
                    .lock()
                    .unwrap()
                    .authorize_and_consume(kind, frame, epoch, token),
                None => Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "AuthorizedStep requires netplay session",
                )),
            };
            if let Err(err) = auth_res {
                let _ = reply.send(Err(err));
                return true;
            }
            let res = send_frame_rpc_with_scratch(
                s,
                shm,
                &ports,
                None,
                state.warmup_timeout(),
                scratch,
            )
            .map(|f| {
                let _ = apply_frame_reply_telemetry(state, &f, fps, rate);
                let (video_sha256, audio_sha256) = if hash_av {
                    hash_av_reply(f.image.as_ref(), &f.audio)
                } else {
                    ([0u8; 32], [0u8; 32])
                };
                NetplayFrameOutput {
                    output: Output {
                        image: f.image.map(|(arc, w, h)| ((*arc).clone(), w, h)),
                        io_surface: f.io_surface,
                        audio: f.audio,
                        aspect: f.aspect,
                    },
                    video_sha256,
                    audio_sha256,
                }
            });
            let _ = reply.send(res);
        }
        CtrlMsg::Digest { reply } => {
            let _ = reply.send(send_digest_rpc(s));
        }
        CtrlMsg::WorkerStats { reply } => {
            let res = (|| -> io::Result<u64> {
                s.write_all(&[WORKER_STATS])?;
                number_u64(s)
            })();
            let _ = reply.send(res);
        }
        CtrlMsg::Save { reply } => {
            if is_netplay {
                let _ = reply.send(Err(netplay_forbidden_io()));
                return true;
            }
            let res = (|| {
                s.write_all(&[SAVE])?;
                let bytes = receive(s, LIMIT)?;
                if bytes.is_empty() {
                    return Err(invalid());
                }
                Ok(bytes)
            })();
            let _ = reply.send(res);
        }
        CtrlMsg::Restore { data, reply } => {
            if is_netplay {
                let _ = reply.send(Err(netplay_forbidden_io()));
                return true;
            }
            let res = (|| {
                if let Some(data) = data {
                    if data.is_empty() || data.len() > LIMIT {
                        return Err(invalid());
                    }
                    s.write_all(&[LOAD])?;
                    send(s, &data)?;
                } else {
                    s.write_all(&[RESET])?;
                }
                let mut ack = [0u8; 1];
                s.read_exact(&mut ack)?;
                if ack[0] != 1 {
                    return Err(invalid());
                }
                Ok(())
            })();
            let _ = reply.send(res);
        }
        CtrlMsg::RestoreSram { data, reply } => {
            if is_netplay {
                let _ = reply.send(false);
                return true;
            }
            let ok = (|| -> io::Result<bool> {
                if data.is_empty() || data.len() > LIMIT {
                    return Ok(false);
                }
                s.write_all(&[RESTORE_SRAM])?;
                send(s, &data)?;
                let mut ack = [0u8; 1];
                s.read_exact(&mut ack)?;
                Ok(ack[0] != 0)
            })()
            .unwrap_or(false);
            let _ = reply.send(ok);
        }
        CtrlMsg::SramSnapshot { reply } => {
            if is_netplay {
                let _ = reply.send(None);
                return true;
            }
            let res = (|| -> io::Result<Option<Vec<u8>>> {
                s.write_all(&[SRAM])?;
                let bytes = receive(s, LIMIT)?;
                Ok((!bytes.is_empty()).then_some(bytes))
            })()
            .ok()
            .flatten();
            let _ = reply.send(res);
        }
        CtrlMsg::OptionsList { reply } => {
            let res = (|| {
                s.write_all(&[OPTIONS_LIST])?;
                let payload = receive(s, LIMIT)?;
                let parsed = decode_options(&payload)?;
                if let Ok(mut guard) = state.cached_options.lock() {
                    *guard = parsed.clone();
                }
                Ok(parsed)
            })();
            let _ = reply.send(res);
        }
        CtrlMsg::OptionsSet { key, value, reply } => {
            if is_netplay {
                let _ = reply.send(Err("netplay session forbids core option changes".to_owned()));
                return true;
            }
            let res = (|| -> Result<Vec<CoreOptionEntry>, String> {
                s.write_all(&[OPTIONS_SET]).map_err(|e| e.to_string())?;
                send(s, key.as_bytes()).map_err(|e| e.to_string())?;
                send(s, value.as_bytes()).map_err(|e| e.to_string())?;
                let mut status = [0u8; 1];
                s.read_exact(&mut status).map_err(|e| e.to_string())?;
                let payload = receive(s, LIMIT).map_err(|e| e.to_string())?;
                if status[0] == 1 {
                    let parsed = decode_options(&payload).map_err(|e| e.to_string())?;
                    if let Ok(mut guard) = state.cached_options.lock() {
                        *guard = parsed.clone();
                    }
                    Ok(parsed)
                } else {
                    Err(String::from_utf8_lossy(&payload).into_owned())
                }
            })();
            let _ = reply.send(res);
        }
        CtrlMsg::OptionsReset { reply } => {
            if is_netplay {
                let _ = reply.send(Err(netplay_forbidden_io()));
                return true;
            }
            let res = (|| {
                s.write_all(&[OPTIONS_RESET])?;
                let payload = receive(s, LIMIT)?;
                if payload.is_empty() {
                    return Err(io::Error::other("Cannot reset Cemu graphic pack settings"));
                }
                let parsed = decode_options(&payload)?;
                if let Ok(mut guard) = state.cached_options.lock() {
                    *guard = parsed.clone();
                }
                Ok(parsed)
            })();
            let _ = reply.send(res);
        }
        CtrlMsg::SetDisc { index, reply } => {
            if is_netplay {
                let _ = reply.send(Err("netplay session forbids disc changes".to_owned()));
                return true;
            }
            let res = (|| -> Result<(u32, u32), String> {
                s.write_all(&[DISC_SET]).map_err(|e| e.to_string())?;
                s.write_all(&index.to_le_bytes())
                    .map_err(|e| e.to_string())?;
                let mut status = [0u8; 1];
                s.read_exact(&mut status).map_err(|e| e.to_string())?;
                let msg = receive(s, 4096).map_err(|e| e.to_string())?;
                if status[0] == 1 && msg.len() == 8 {
                    let cur = u32::from_le_bytes([msg[0], msg[1], msg[2], msg[3]]);
                    let total = u32::from_le_bytes([msg[4], msg[5], msg[6], msg[7]]);
                    state
                        .disc_status
                        .store(pack_disc(Some((cur, total))), Ordering::Relaxed);
                    Ok((cur, total))
                } else {
                    Err(String::from_utf8_lossy(&msg).into_owned())
                }
            })();
            let _ = reply.send(res);
        }
        CtrlMsg::SetControllerDevice {
            port,
            device_id,
            reply,
        } => {
            if is_netplay {
                let _ = reply.send(false);
                return true;
            }
            let ok = (|| -> io::Result<bool> {
                s.write_all(&[SET_CONTROLLER_DEVICE])?;
                s.write_all(&port.to_le_bytes())?;
                s.write_all(&device_id.to_le_bytes())?;
                let mut ack = [0u8; 1];
                s.read_exact(&mut ack)?;
                Ok(ack[0] != 0)
            })()
            .unwrap_or(false);
            let _ = reply.send(ok);
        }
    }
    true
}

#[cfg(any(unix, windows))]
fn flush_sensors(
    s: &mut BufferedStream<Stream>,
    state: &Arc<RemoteState>,
    last_timeout: &mut Option<Duration>,
) -> io::Result<()> {
    if state.sensor_active_mask.load(Ordering::Relaxed) == 0
        || !state.sensors_dirty.swap(false, Ordering::AcqRel)
    {
        return Ok(());
    }
    let snapshot = *state.sensors.lock().unwrap();
    ensure_read_timeout(s, last_timeout, CONTROL_TIMEOUT);
    let mut pkt = [0u8; 1 + MAX_CONTROLLER_PORTS * 6 * 4];
    pkt[0] = SENSORS_SET;
    let mut off = 1;
    for port in &snapshot {
        for &val in port {
            pkt[off..off + 4].copy_from_slice(&val.to_le_bytes());
            off += 4;
        }
    }
    s.write_all(&pkt)?;
    let mut ack = [0u8; 1];
    s.read_exact(&mut ack)?;
    Ok(())
}

#[cfg(any(unix, windows))]
fn flush_key_events(
    s: &mut BufferedStream<Stream>,
    state: &Arc<RemoteState>,
    last_timeout: &mut Option<Duration>,
) -> io::Result<()> {
    let batch: Vec<(bool, String)> = {
        let mut q = state.key_events.lock().unwrap();
        if q.is_empty() {
            return Ok(());
        }
        q.drain(..).collect()
    };
    ensure_read_timeout(s, last_timeout, CONTROL_TIMEOUT);
    for (down, key) in batch {
        s.write_all(&[KEY_EVENT, down as u8])?;
        send(s, key.as_bytes())?;
        let mut ack = [0u8; 1];
        s.read_exact(&mut ack)?;
    }
    Ok(())
}

fn format_worker_comm_error(context: &str, err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
            format!("{context} timed out ({err})")
        }
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe => {
            format!("{context} disconnected ({err})")
        }
        _ => format!("{context} failed: {err}"),
    }
}

#[cfg(any(unix, windows))]
fn actor_loop(
    raw_s: Stream,
    shm: Option<Arc<ShmMapping>>,
    state: Arc<RemoteState>,
    ctrl_rx: mpsc::Receiver<CtrlMsg>,
) {
    if state.is_netplay() {
        prioritize_lan_thread();
    }
    let mut s = BufferedStream::new(raw_s);
    let mut fps = if state.fps > 1.0 && state.fps < 1000.0 {
        state.fps
    } else {
        60.0
    };
    let mut rate = state.rate;
    let mut frame_time = Duration::from_secs_f64(1.0 / fps);
    let mut next_deadline = Instant::now();
    let mut scratch = FrameScratch {
        warmup: state.warmup.clone(),
        ..Default::default()
    };
    let mut first_video_seen = false;
    let pacer = crate::pacing::FramePacer::new();

    while state.running.load(Ordering::Acquire) {
        // 1) 优先处理全部排队控制请求（读/写档、换碟、核心选项、退出）
        while let Ok(msg) = ctrl_rx.try_recv() {
            if !handle_control(
                &mut s,
                shm.as_deref(),
                &state,
                msg,
                &mut scratch,
                &mut fps,
                &mut rate,
            ) {
                return;
            }
            next_deadline = Instant::now();
        }

        if !state.pump_enabled.load(Ordering::Acquire) || state.paused.load(Ordering::Acquire) {
            state.rumble.store(0, Ordering::Relaxed);
            for slot in &state.port_rumble {
                slot.store(0, Ordering::Relaxed);
            }
            next_deadline = Instant::now();
            match ctrl_rx.recv_timeout(Duration::from_millis(8)) {
                Ok(msg) => {
                    if !handle_control(
                        &mut s,
                        shm.as_deref(),
                        &state,
                        msg,
                        &mut scratch,
                        &mut fps,
                        &mut rate,
                    ) {
                        return;
                    }
                    next_deadline = Instant::now();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            continue;
        }

        // 联机会话严禁在未获 FrameGate 授权时私自采样端口、发送键盘回调或推进帧数。
        let netplay_gate_step: Option<(u64, u64, [ControllerInput; MAX_CONTROLLER_PORTS])> =
            if let Some(mtx) = &state.netplay {
                let decision = {
                    let mut guard = mtx.lock().unwrap();
                    if guard.phase != NetplayControlPhase::Running {
                        FrameGateDecision::Paused
                    } else if let Some(gate) = guard.external_gate.as_mut() {
                        let d = gate.poll_decision();
                        if let FrameGateDecision::Ready {
                            frame,
                            input_epoch,
                            ports,
                            auth_token,
                        } = d
                        {
                            if auth_token != 0
                                && frame == guard.next_frame
                                && input_epoch == guard.input_epoch
                            {
                                guard.next_frame += 1;
                                FrameGateDecision::Ready {
                                    frame,
                                    input_epoch,
                                    ports,
                                    auth_token,
                                }
                            } else {
                                FrameGateDecision::Waiting
                            }
                        } else {
                            if d == FrameGateDecision::End {
                                guard.end();
                                state.pump_enabled.store(false, Ordering::Release);
                            }
                            d
                        }
                    } else {
                        FrameGateDecision::Waiting
                    }
                };
                match decision {
                    FrameGateDecision::Ready {
                        frame,
                        input_epoch,
                        ports,
                        ..
                    } => Some((frame, input_epoch, netplay_ports_to_controller(&ports))),
                    FrameGateDecision::Waiting
                    | FrameGateDecision::Paused
                    | FrameGateDecision::End => {
                        match ctrl_rx.recv_timeout(Duration::from_millis(1)) {
                            Ok(msg) => {
                                if !handle_control(
                                    &mut s,
                                    shm.as_deref(),
                                    &state,
                                    msg,
                                    &mut scratch,
                                    &mut fps,
                                    &mut rate,
                                ) {
                                    return;
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                        continue;
                    }
                }
            } else {
                None
            };

        if netplay_gate_step.is_none() {
            if let Err(err) = flush_key_events(&mut s, &state, &mut scratch.last_timeout) {
                if state.running.load(Ordering::Acquire) {
                    *state.worker_lost.lock().unwrap() =
                        Some(format_worker_comm_error("key event RPC", &err));
                }
                return;
            }
            if let Err(err) = flush_sensors(&mut s, &state, &mut scratch.last_timeout) {
                if state.running.load(Ordering::Acquire) {
                    *state.worker_lost.lock().unwrap() =
                        Some(format_worker_comm_error("sensor RPC", &err));
                }
                return;
            }
        }

        let tick_idx = state.ticks.fetch_add(1, Ordering::Relaxed) + 1;
        let pts_ns = ((tick_idx as f64) * (1_000_000_000.0 / fps)) as u64;
        let authorized_at = netplay_gate_step.as_ref().map(|_| Instant::now());
        let (ports, point, speed) = if let Some((_, _, gated_ports)) = netplay_gate_step {
            (gated_ports, None, 1u32)
        } else {
            let ports = state.ports.lock().unwrap().sample();
            let latched_tap = state.tap_point.swap(0, Ordering::AcqRel);
            let point = unpack_point(if latched_tap != 0 {
                latched_tap
            } else {
                state.point.load(Ordering::Relaxed)
            });
            let speed = state.speed.load(Ordering::Relaxed).clamp(1, 4);
            (ports, point, speed)
        };
        let timeout = if tick_idx <= 30 || !first_video_seen {
            state.warmup_timeout()
        } else {
            STEADY_FRAME_TIMEOUT
        };

        match send_frame_rpc_with_scratch(
            &mut s,
            shm.as_deref(),
            &ports,
            point,
            timeout,
            &mut scratch,
        ) {
            Ok(reply) => {
                if let Some((frame, input_epoch, _)) = netplay_gate_step {
                    let wants_digest = state.netplay.as_ref().is_some_and(|mtx| {
                        mtx.lock()
                            .unwrap()
                            .external_gate
                            .as_ref()
                            .is_some_and(|g| g.wants_checkpoint_digest(frame, input_epoch))
                    });
                    let digest = if wants_digest {
                        match send_digest_rpc(&mut s) {
                            Ok(d) => Some(ExecutedDigestSnapshot {
                                state_bytes: d.state_bytes,
                                state_sha256: d.state_sha256,
                                has_sram: d.has_sram,
                                sram_bytes: d.sram_bytes,
                                sram_sha256: d.sram_sha256,
                                exec_count: d.exec_count,
                            }),
                            Err(err) => {
                                if state.running.load(Ordering::Acquire) {
                                    *state.worker_lost.lock().unwrap() =
                                        Some(format_worker_comm_error("digest RPC", &err));
                                }
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    if let Some(mtx) = &state.netplay {
                        if let Some(gate) = mtx.lock().unwrap().external_gate.as_mut() {
                            gate.on_frame_executed(FrameExecutedReport {
                                frame,
                                input_epoch,
                                digest,
                            });
                        }
                    }
                }
                if let Some(next_ft) =
                    apply_frame_reply_telemetry(&state, &reply, &mut fps, &mut rate)
                {
                    frame_time = next_ft;
                }
                if let Some((sid, w, h)) = reply.io_surface {
                    first_video_seen = true;
                    let seq = state.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    {
                        let mut q = state.frames.lock().unwrap();
                        q.push_back(SimFrame {
                            queued_at: Instant::now(),
                            width: w,
                            height: h,
                            rgba: Arc::new(Vec::new()),
                            io_surface_id: sid,
                            ahb_ptr: 0,
                            io_surface_lease: reply.io_surface_lease,
                            aspect: reply.aspect,
                            audio: reply.audio,
                            sample_rate: rate,
                            frame_seq: seq,
                            pts_ns,
                            speed_multiplier: speed,
                            duped: false,
                        });
                        state.publish_frame(&mut q);
                    }
                    state.notify_frame_ready();
                } else if let Some((rgba, w, h)) = reply.image {
                    first_video_seen = true;
                    let seq = state.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    {
                        let mut q = state.frames.lock().unwrap();
                        q.push_back(SimFrame {
                            queued_at: Instant::now(),
                            width: w,
                            height: h,
                            rgba,
                            io_surface_id: 0,
                            ahb_ptr: 0,
                            io_surface_lease: None,
                            aspect: reply.aspect,
                            audio: reply.audio,
                            sample_rate: rate,
                            frame_seq: seq,
                            pts_ns,
                            speed_multiplier: speed,
                            duped: false,
                        });
                        state.publish_frame(&mut q);
                    }
                    state.notify_frame_ready();
                } else if !reply.audio.is_empty() {
                    let seq = state.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    {
                        let mut q = state.frames.lock().unwrap();
                        q.push_back(SimFrame {
                            queued_at: Instant::now(),
                            width: 0,
                            height: 0,
                            rgba: Arc::new(Vec::new()),
                            io_surface_id: 0,
                            ahb_ptr: 0,
                            io_surface_lease: None,
                            aspect: reply.aspect,
                            audio: reply.audio,
                            sample_rate: rate,
                            frame_seq: seq,
                            pts_ns,
                            speed_multiplier: speed,
                            duped: true,
                        });
                        state.publish_frame(&mut q);
                    }
                    state.notify_frame_ready();
                }
                if reply.shutdown_requested {
                    return;
                }
            }
            Err(err) => {
                if state.running.load(Ordering::Acquire) {
                    *state.worker_lost.lock().unwrap() =
                        Some(format_worker_comm_error("frame RPC", &err));
                }
                return;
            }
        }

        // 精确节奏同步（结合音频时钟偏移并保证不累积迟滞；Windows 使用高精度 waitable timer）。
        let step = compute_paced_frame_duration(
            frame_time,
            speed,
            state.pacing_offset_ns.load(Ordering::Relaxed),
        );
        let wake = if let Some(start) = authorized_at {
            lan_next_wake(&mut next_deadline, start, step, step > frame_time)
        } else {
            next_deadline += step;
            next_deadline
        };
        if !pacer.sleep_until(wake, crate::pacing::DEFAULT_SPIN) {
            if authorized_at.is_none() {
                next_deadline = Instant::now();
            }
            thread::yield_now();
        }
    }
}

#[cfg(any(unix, windows))]
struct WorkerHandshake {
    identity: String,
    rate: f64,
    fps: Option<f64>,
    supports_save_state: bool,
    supports_sram: bool,
    hw_backend: u8,
    disc: Option<(u32, u32)>,
    cached_options: Vec<CoreOptionEntry>,
    sensor_active_mask: u8,
    input_descriptors: Vec<CoreInputDescriptor>,
    controller_info: [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS],
}

const STARTUP_ERR_PREFIX: &[u8] = b"__RETROBOX_ERR__:";
const STARTUP_PROGRESS_PREFIX: &[u8] = b"__RETROBOX_PROGRESS__:";

fn decode_handshake_identity(raw: Vec<u8>) -> io::Result<String> {
    if let Some(err_bytes) = raw.strip_prefix(STARTUP_ERR_PREFIX) {
        let msg = String::from_utf8_lossy(err_bytes).into_owned();
        return Err(io::Error::other(msg));
    }
    String::from_utf8(raw).map_err(|_| invalid())
}

fn map_handshake_io_error(err: io::Error) -> io::Error {
    if err.kind() == io::ErrorKind::UnexpectedEof {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "核心工作进程在完成启动握手前意外退出 / Worker exited before handshake",
        )
    } else {
        err
    }
}

#[cfg(any(unix, windows))]
#[allow(dead_code)]
fn read_worker_handshake(socket: &mut Stream) -> io::Result<WorkerHandshake> {
    read_worker_handshake_with_progress(socket, &mut |_, _, _| {})
}

#[cfg(any(unix, windows))]
fn read_worker_handshake_with_progress(
    socket: &mut Stream,
    on_progress: &mut dyn FnMut(u8, i32, &str),
) -> io::Result<WorkerHandshake> {
    read_ipc_greeting(socket)?;
    let mut raw = receive(socket, LIMIT).map_err(map_handshake_io_error)?;
    while let Some(rest) = raw.strip_prefix(STARTUP_PROGRESS_PREFIX) {
        if let Ok(text) = std::str::from_utf8(rest) {
            let mut parts = text.splitn(3, ':');
            let step = parts.next().and_then(|s| s.parse::<u8>().ok()).unwrap_or(1);
            let pct = parts.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(-1);
            let detail = parts.next().unwrap_or("");
            on_progress(step, pct, detail);
        }
        raw = receive(socket, LIMIT).map_err(map_handshake_io_error)?;
    }
    let identity = decode_handshake_identity(raw)?;
    let rate = number(socket)? as f64;
    let fps_milli = number(socket)?;
    let fps = (fps_milli > 0)
        .then_some(fps_milli as f64 / 1000.0)
        .filter(|fps| *fps > 1.0 && *fps < 1000.0);
    let mut flags = [0u8; 3];
    socket.read_exact(&mut flags)?;
    let supports_save_state = (flags[0] & 1) != 0;
    let supports_sram = (flags[0] & 2) != 0;
    let hw_backend = flags[1];
    let disc = if flags[2] != 0 {
        let cur = number(socket)?;
        let total = number(socket)?;
        (total > 1).then_some((cur.min(total - 1), total))
    } else {
        None
    };
    let opts_bytes = receive(socket, LIMIT)?;
    let cached_options = decode_options(&opts_bytes)?;
    let meta_bytes = receive(socket, LIMIT)?;
    let (sensor_active_mask, input_descriptors, controller_info) = decode_input_meta(&meta_bytes)?;
    if identity.is_empty() || !(4000.0..=384000.0).contains(&rate) {
        return Err(invalid());
    }
    Ok(WorkerHandshake {
        identity,
        rate,
        fps,
        supports_save_state,
        supports_sram,
        hw_backend,
        disc,
        cached_options,
        sensor_active_mask,
        input_descriptors,
        controller_info,
    })
}

#[cfg(any(unix, windows))]
fn build_remote_from_stream(
    socket: Stream,
    shutdown_handle: Option<ShutdownHandle>,
    shm: Option<Arc<ShmMapping>>,
    spawned: SpawnedChild,
    hs: WorkerHandshake,
    wiiu_system: Option<&Path>,
    quit_grace: Duration,
    save_dir: Option<PathBuf>,
    netplay: Option<NetplayController>,
) -> io::Result<Remote> {
    // Called on the launch lane after Cemu has installed the bundled rules.
    let graphic_pack_paths = wiiu_system
        .map(|dir| graphic_packs::pack_paths(dir, &hs.cached_options))
        .unwrap_or_default();
    let is_wiiu = wiiu_system.is_some();
    let init_fps_milli = hs
        .fps
        .map(|f| (f * 1000.0).round() as u32)
        .unwrap_or(0);
    let arcade_files = netplay.as_ref().and_then(|c| c.arcade_files);
    let state = Arc::new(RemoteState {
        warmup: is_wiiu.then(WarmupSlot::default),
        rate: hs.rate,
        fps: hs.fps.unwrap_or(60.0),
        live_fps_milli: AtomicU32::new(init_fps_milli),
        running: AtomicBool::new(true),
        pump_enabled: AtomicBool::new(false),
        paused: AtomicBool::new(false),
        ports: Mutex::default(),
        point: AtomicU64::new(0),
        tap_point: AtomicU64::new(0),
        speed: AtomicU32::new(1),
        ticks: AtomicU64::new(0),
        core_lost: AtomicBool::new(false),
        worker_cpu_us: AtomicU64::new(0),
        hw_backend: AtomicU8::new(hs.hw_backend),
        disc_status: AtomicU64::new(pack_disc(hs.disc)),
        rumble: AtomicU32::new(0),
        port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
        sensor_active_mask: AtomicU8::new(hs.sensor_active_mask),
        sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
        sensors_dirty: AtomicBool::new(false),
        pacing_offset_ns: AtomicI64::new(0),
        worker_lost: Mutex::new(None),
        cached_options: Mutex::new(hs.cached_options),
        input_descriptors: Mutex::new(hs.input_descriptors),
        controller_info: Mutex::new(hs.controller_info),
        frames: Mutex::new(VecDeque::with_capacity(FRAME_QUEUE_CAPACITY)),
        frame_wakeup: Mutex::new(None),
        lan_audio: OnceLock::new(),
        key_events: Mutex::new(VecDeque::new()),
        frame_seq: AtomicU64::new(0),
        netplay: netplay.map(Mutex::new),
    });
    let (ctrl_tx, ctrl_rx) = mpsc::channel();
    let actor_state = Arc::clone(&state);
    let actor_shm = shm.clone();
    let actor = thread::Builder::new()
        .name("retrobox-remote-sim".to_owned())
        .spawn(move || actor_loop(socket, actor_shm, actor_state, ctrl_rx));
    let actor = match actor {
        Ok(handle) => handle,
        Err(err) => {
            if let Some(h) = shutdown_handle.as_ref() {
                cancel_shutdown_handle(h);
            }
            spawn_reaper(Some(spawned), None);
            return Err(err);
        }
    };

    Ok(Remote {
        graphic_pack_paths,
        arcade_files,
        identity: hs.identity,
        rate: hs.rate,
        fps: hs.fps,
        supports_save_state: hs.supports_save_state,
        supports_sram: hs.supports_sram,
        state,
        ctrl_tx,
        shutdown_fd: Mutex::new(shutdown_handle),
        actor: Mutex::new(Some(actor)),
        child: Mutex::new(Some(spawned)),
        reaper: Mutex::new(None),
        quit_grace,
        save_dir,
        _shm: shm,
    })
}

impl Remote {
    pub fn warmup_progress(&self) -> Option<WarmupProgress> {
        *self.state.warmup.as_ref()?.lock().ok()?
    }

    pub fn start(exe: &Path, rom: &Path, bios: &Path, platform: &str) -> io::Result<Self> {
        Self::start_with_dirs(exe, rom, bios, None, platform, DisplayOptions::default())
    }

    pub fn start_with_options(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        platform: &str,
        display: DisplayOptions,
    ) -> io::Result<Self> {
        Self::start_with_dirs(exe, rom, bios, None, platform, display)
    }

    #[cfg(unix)]
    pub fn start_with_dirs(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
    ) -> io::Result<Self> {
        Self::start_with_dirs_and_addons(exe, rom, bios, save_dir, platform, display, &[])
    }

    #[cfg(unix)]
    pub fn start_with_dirs_and_addons(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
        addon_hints: &[PathBuf],
    ) -> io::Result<Self> {
        Self::start_with_dirs_addons_and_progress(
            exe,
            rom,
            bios,
            save_dir,
            platform,
            display,
            addon_hints,
            &mut |_, _, _| {},
        )
    }

    #[cfg(unix)]
    pub fn start_with_dirs_addons_and_progress(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
        addon_hints: &[PathBuf],
        on_progress: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        Self::start_with_dirs_addons_devices_and_progress(
            exe,
            rom,
            bios,
            save_dir,
            platform,
            display,
            addon_hints,
            &[],
            on_progress,
        )
    }

    #[cfg(unix)]
    pub fn start_with_dirs_addons_devices_and_progress(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
        addon_hints: &[PathBuf],
        port_devices: &[Option<u32>],
        on_progress: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        Self::start_with_dirs_addons_mods_devices_and_progress(
            exe,
            rom,
            bios,
            save_dir,
            platform,
            display,
            addon_hints,
            &[],
            port_devices,
            on_progress,
        )
    }

    #[cfg(unix)]
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_dirs_addons_mods_devices_and_progress(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
        addon_hints: &[PathBuf],
        wiiu_mod_paths: &[PathBuf],
        port_devices: &[Option<u32>],
        on_progress: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        Self::start_unix_inner(
            exe,
            rom,
            bios,
            save_dir,
            platform,
            display,
            addon_hints,
            wiiu_mod_paths,
            port_devices,
            false,
            None,
            None,
            on_progress,
        )
    }

    /// 联机专用隔离进程启动入口（强制 `ENV_NETPLAY_ISOLATED=1`、独立临时目录、`FrameGate` 与初始关闭帧泵）。
    pub fn start_netplay(
        exe: &Path,
        rom: &Path,
        isolation: &LanIsolationConfig,
        platform: &str,
        display: DisplayOptions,
        gate: Option<Box<dyn FrameGate>>,
    ) -> io::Result<Self> {
        Self::start_netplay_with_route(exe, rom, isolation, platform, display, gate, None)
    }

    pub fn start_netplay_with_route(
        exe: &Path,
        rom: &Path,
        isolation: &LanIsolationConfig,
        platform: &str,
        display: DisplayOptions,
        gate: Option<Box<dyn FrameGate>>,
        route: Option<retrobox_domain::netplay::ArcadeRoute>,
    ) -> io::Result<Self> {
        let extras = platform == "arcade" && retrobox_domain::netplay::lan_arcade_set(rom)
            .is_some_and(|set| arcade::dependency_attempts(&set, route.unwrap_or_else(|| retrobox_domain::netplay::ArcadeRoute::preferred(&set))) == [true]);
        Self::start_netplay_with_files(exe, rom, isolation, platform, display, gate, route, extras)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_netplay_with_files(
        exe: &Path,
        rom: &Path,
        isolation: &LanIsolationConfig,
        platform: &str,
        display: DisplayOptions,
        gate: Option<Box<dyn FrameGate>>,
        route: Option<retrobox_domain::netplay::ArcadeRoute>,
        extras: bool,
    ) -> io::Result<Self> {
        if isolation.save_dir.as_os_str().is_empty()
            || isolation.system_dir.as_os_str().is_empty()
            || retrobox_domain::netplay::paths_overlap(&isolation.save_dir, &isolation.system_dir)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid netplay isolation directories",
            ));
        }
        std::fs::create_dir_all(&isolation.save_dir)?;
        std::fs::create_dir_all(&isolation.system_dir)?;
        let mut controller = NetplayController::new(isolation.warmup_frames, gate);
        let staged;
        let rom = if platform == "arcade" {
            let set = retrobox_domain::netplay::lan_arcade_set(rom).ok_or_else(invalid)?;
            let route = route.unwrap_or_else(|| retrobox_domain::netplay::ArcadeRoute::preferred(&set));
            controller.arcade_route = Some(route);
            (staged, controller.arcade_files) = arcade::stage(isolation, rom, route, extras)?;
            staged.as_path()
        } else {
            rom
        };
        #[cfg(unix)]
        {
            Self::start_unix_inner(
                exe,
                rom,
                &isolation.system_dir,
                Some(&isolation.save_dir),
                platform,
                display,
                &[],
                &[],
                &[],
                true,
                Some(&isolation.isolated_root),
                Some(controller),
                &mut |_, _, _| {},
            )
        }
        #[cfg(windows)]
        {
            Self::start_windows_inner(
                exe,
                rom,
                &isolation.system_dir,
                Some(&isolation.save_dir),
                platform,
                display,
                &[],
                &[],
                &[],
                true,
                Some(&isolation.isolated_root),
                Some(controller),
                &mut |_, _, _| {},
            )
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (exe, rom, platform, display, controller);
            Err(io::Error::Unsupported.into())
        }
    }

    #[cfg(unix)]
    #[allow(clippy::too_many_arguments)]
    fn start_unix_inner(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
        addon_hints: &[PathBuf],
        wiiu_mod_paths: &[PathBuf],
        port_devices: &[Option<u32>],
        netplay_isolated: bool,
        worker_cwd: Option<&Path>,
        netplay: Option<NetplayController>,
        on_progress: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        use std::{
            os::unix::process::CommandExt,
            process::{Command, Stdio},
        };
        if cfg!(target_os = "macos")
            && platform == "3ds"
            && !crate::libretro::three_ds_vulkan_requested()
        {
            return Err(io::Error::other(
                "3DS 实验路径要求 Vulkan 后端；请移除 RETROBOX_3DS_BACKEND=opengl 后重试",
            ));
        }
        let profile = platforms::profile_for(platform).ok_or_else(invalid)?;
        if let Some(dir) = save_dir {
            if !wait_for_active_save_reapers(dir, Duration::from_secs(4)) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "上一核心仍在保存进度，请稍后重试",
                ));
            }
        }
        let (mut socket, client) = Stream::pair()?;
        socket.set_read_timeout(Some(startup_timeout_with_addons(platform, rom, addon_hints)))?;
        socket.set_write_timeout(Some(Duration::from_secs(10)))?;
        let shm = ShmMapping::create_for_platform(platform).map(Arc::new);

        let sock_fd = client.as_raw_fd();
        let shm_fd = shm.as_ref().map(|m| m.raw_fd());

        let mut cmd = Command::new(exe);
        cmd.arg(FLAG)
            .arg(rom)
            .arg(bios)
            .arg(platform)
            .stdin(Stdio::null());
        if let Some(cwd) = worker_cwd {
            cmd.current_dir(cwd);
        }
        cmd.env(ENV_IPC_FD, "3");
        if shm_fd.is_some() {
            cmd.env(ENV_SHM_FD, "4");
        } else {
            cmd.env_remove(ENV_SHM_FD);
        }
        cmd.env(ENV_DISPLAY_OPTS, encode_display_opts(display));
        if netplay_isolated {
            cmd.env(ENV_NETPLAY_ISOLATED, "1");
            cmd.env("RETROBOX_NETPLAY_CORE", netplay.as_ref()
                .and_then(|c| c.arcade_route).map_or("", |r| r.profile().core_stem));
        } else {
            cmd.env_remove(ENV_NETPLAY_ISOLATED);
        }
        if let Some(dir) = save_dir {
            cmd.env(ENV_SAVE_DIR, dir);
        } else {
            cmd.env_remove(ENV_SAVE_DIR);
        }
        if addon_hints.is_empty() {
            cmd.env_remove(ENV_WIIU_ADDON_HINTS);
        } else {
            let joined = addon_hints
                .iter()
                .map(|p| p.to_string_lossy())
                .collect::<Vec<_>>()
                .join("\n");
            cmd.env(ENV_WIIU_ADDON_HINTS, joined);
        }
        if wiiu_mod_paths.is_empty() {
            cmd.env_remove(crate::wiiu_mods::ENV_WIIU_MOD_PATHS);
        } else {
            cmd.env(
                crate::wiiu_mods::ENV_WIIU_MOD_PATHS,
                crate::wiiu_mods::encode_mod_paths_env(wiiu_mod_paths),
            );
        }
        if port_devices.iter().any(|d| d.is_some()) {
            let joined = port_devices
                .iter()
                .map(|d| d.map(|v| v.to_string()).unwrap_or_default())
                .collect::<Vec<_>>()
                .join(",");
            cmd.env(ENV_PORT_DEVICES, joined);
        } else {
            cmd.env_remove(ENV_PORT_DEVICES);
        }
        if cfg!(target_os = "macos") {
            let sidecar = resolve_sidecar_vulkan_library_in(exe, profile, &dev_core_dir());
            if let Some(sidecar) = sidecar {
                if std::env::var_os("RETROBOX_VULKAN_LIBRARY").is_none() {
                    cmd.env("RETROBOX_VULKAN_LIBRARY", &sidecar);
                }
                // 让通过裸 dlopen("libMoltenVK.dylib") 查找驱动的核心（PCSX2 Vulkan / PPSSPP）
                // 与 frontend 共享同一份 sidecar 目录下的 MoltenVK 动态库。
                if let Some(dir) = sidecar.parent() {
                    let mut paths = vec![dir.to_path_buf()];
                    if let Some(existing) = std::env::var_os("DYLD_FALLBACK_LIBRARY_PATH") {
                        paths.extend(std::env::split_paths(&existing));
                    }
                    if let Ok(joined) = std::env::join_paths(paths) {
                        cmd.env("DYLD_FALLBACK_LIBRARY_PATH", joined);
                    }
                }
            }
        }
        cmd.env(
            "RETROBOX_LANG_EN",
            if crate::libretro::core_language_is_english() {
                "1"
            } else {
                "0"
            },
        );
        configure_bundled_jre_env(exe, platform, &mut cmd);
        unsafe {
            cmd.pre_exec(move || {
                // 独立进程会话与进程组：子核心或 JVM 异常/信号绝不波及 UI 父进程。
                let _ = libc::setsid();
                let mut cur_sock = sock_fd;
                let mut cur_shm = shm_fd;
                if cur_sock == 4 || cur_shm == Some(3) {
                    cur_sock = libc::fcntl(cur_sock, libc::F_DUPFD_CLOEXEC, 5);
                    if cur_sock < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if let Some(m) = cur_shm {
                        let dup_m = libc::fcntl(m, libc::F_DUPFD_CLOEXEC, 5);
                        if dup_m < 0 {
                            return Err(io::Error::last_os_error());
                        }
                        cur_shm = Some(dup_m);
                    }
                }
                if cur_sock != 3 && libc::dup2(cur_sock, 3) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if let Some(m) = cur_shm {
                    if m != 4 && libc::dup2(m, 4) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::fcntl(4, libc::F_SETFD, 0) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        drop(client);

        let spawned = SpawnedChild { child };
        let hs = match read_worker_handshake_with_progress(&mut socket, on_progress) {
            Ok(v) => v,
            Err(err) => {
                shutdown_stream(&socket);
                spawn_reaper(Some(spawned), None);
                return Err(err);
            }
        };
        let _ = socket.set_read_timeout(Some(STEADY_FRAME_TIMEOUT));
        let shutdown_handle = socket.try_clone().ok();
        build_remote_from_stream(
            socket,
            shutdown_handle,
            shm,
            spawned,
            hs,
            platform.eq_ignore_ascii_case("wiiu").then_some(bios),
            quit_grace_window_for_platform(platform),
            save_dir.map(Path::to_path_buf),
            netplay,
        )
    }

    #[cfg(windows)]
    pub fn start_with_dirs(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
    ) -> io::Result<Self> {
        Self::start_with_dirs_and_addons(exe, rom, bios, save_dir, platform, display, &[])
    }

    #[cfg(windows)]
    pub fn start_with_dirs_and_addons(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
        addon_hints: &[PathBuf],
    ) -> io::Result<Self> {
        Self::start_with_dirs_addons_and_progress(
            exe,
            rom,
            bios,
            save_dir,
            platform,
            display,
            addon_hints,
            &mut |_, _, _| {},
        )
    }

    #[cfg(windows)]
    pub fn start_with_dirs_addons_and_progress(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
        addon_hints: &[PathBuf],
        on_progress: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        Self::start_with_dirs_addons_devices_and_progress(
            exe,
            rom,
            bios,
            save_dir,
            platform,
            display,
            addon_hints,
            &[],
            on_progress,
        )
    }

    #[cfg(windows)]
    pub fn start_with_dirs_addons_devices_and_progress(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
        addon_hints: &[PathBuf],
        port_devices: &[Option<u32>],
        on_progress: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        Self::start_with_dirs_addons_mods_devices_and_progress(
            exe,
            rom,
            bios,
            save_dir,
            platform,
            display,
            addon_hints,
            &[],
            port_devices,
            on_progress,
        )
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_dirs_addons_mods_devices_and_progress(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
        addon_hints: &[PathBuf],
        wiiu_mod_paths: &[PathBuf],
        port_devices: &[Option<u32>],
        on_progress: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        Self::start_windows_inner(
            exe,
            rom,
            bios,
            save_dir,
            platform,
            display,
            addon_hints,
            wiiu_mod_paths,
            port_devices,
            false,
            None,
            None,
            on_progress,
        )
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    fn start_windows_inner(
        exe: &Path,
        rom: &Path,
        bios: &Path,
        save_dir: Option<&Path>,
        platform: &str,
        display: DisplayOptions,
        addon_hints: &[PathBuf],
        wiiu_mod_paths: &[PathBuf],
        port_devices: &[Option<u32>],
        netplay_isolated: bool,
        worker_cwd: Option<&Path>,
        netplay: Option<NetplayController>,
        on_progress: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        use std::process::{Command, Stdio};
        let _profile = platforms::profile_for(platform).ok_or_else(invalid)?;
        if let Some(dir) = save_dir {
            if !wait_for_active_save_reapers(dir, Duration::from_secs(4)) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "上一核心仍在保存进度，请稍后重试",
                ));
            }
        }
        let accept = win_backend::PendingPipeAccept::bind()?;
        let job = win_backend::WinJob::create().ok();
        let slot_bytes = shm_slot_bytes_for_platform(platform);
        let (shm, shm_name) = match win_backend::ShmMapping::create_named(slot_bytes) {
            Some((mapping, name)) => (Some(Arc::new(mapping)), Some(name)),
            None => (None, None),
        };

        let mut cmd = Command::new(exe);
        cmd.arg(FLAG)
            .arg(rom)
            .arg(bios)
            .arg(platform)
            .stdin(Stdio::null());
        if let Some(cwd) = worker_cwd {
            cmd.current_dir(cwd);
        }
        win_backend::configure_worker_command(&mut cmd);
        cmd.env(win_backend::ENV_IPC_PIPE, accept.pipe_name());
        cmd.env(win_backend::ENV_PARENT_PID, std::process::id().to_string());
        if let Some(name) = shm_name.as_deref() {
            cmd.env(win_backend::ENV_SHM_NAME, name);
            cmd.env(win_backend::ENV_SHM_SLOT_BYTES, slot_bytes.to_string());
        } else {
            cmd.env_remove(win_backend::ENV_SHM_NAME);
            cmd.env_remove(win_backend::ENV_SHM_SLOT_BYTES);
        }
        cmd.env(ENV_DISPLAY_OPTS, encode_display_opts(display));
        if netplay_isolated {
            cmd.env(ENV_NETPLAY_ISOLATED, "1");
            cmd.env("RETROBOX_NETPLAY_CORE", netplay.as_ref()
                .and_then(|c| c.arcade_route).map_or("", |r| r.profile().core_stem));
        } else {
            cmd.env_remove(ENV_NETPLAY_ISOLATED);
        }
        if let Some(dir) = save_dir {
            cmd.env(ENV_SAVE_DIR, dir);
        } else {
            cmd.env_remove(ENV_SAVE_DIR);
        }
        if addon_hints.is_empty() {
            cmd.env_remove(ENV_WIIU_ADDON_HINTS);
        } else {
            let joined = addon_hints
                .iter()
                .map(|p| p.to_string_lossy())
                .collect::<Vec<_>>()
                .join("\n");
            cmd.env(ENV_WIIU_ADDON_HINTS, joined);
        }
        if wiiu_mod_paths.is_empty() {
            cmd.env_remove(crate::wiiu_mods::ENV_WIIU_MOD_PATHS);
        } else {
            cmd.env(
                crate::wiiu_mods::ENV_WIIU_MOD_PATHS,
                crate::wiiu_mods::encode_mod_paths_env(wiiu_mod_paths),
            );
        }
        if port_devices.iter().any(|d| d.is_some()) {
            let joined = port_devices
                .iter()
                .map(|d| d.map(|v| v.to_string()).unwrap_or_default())
                .collect::<Vec<_>>()
                .join(",");
            cmd.env(ENV_PORT_DEVICES, joined);
        } else {
            cmd.env_remove(ENV_PORT_DEVICES);
        }
        cmd.env(
            "RETROBOX_LANG_EN",
            if crate::libretro::core_language_is_english() {
                "1"
            } else {
                "0"
            },
        );
        configure_bundled_jre_env(exe, platform, &mut cmd);

        let mut child = cmd.spawn()?;
        if let Some(j) = job.as_ref() {
            let _ = j.assign(&child);
        }
        let startup_timeout = startup_timeout_with_addons(platform, rom, addon_hints);
        let mut socket = match accept.accept(&child, STARTUP_TIMEOUT) {
            Ok(pipe) => pipe,
            Err(err) => {
                let _ = child.kill();
                spawn_reaper(Some(SpawnedChild { child, job }), None);
                return Err(err);
            }
        };
        let _ = socket.set_read_timeout(Some(startup_timeout));
        let _ = socket.set_write_timeout(Some(Duration::from_secs(10)));

        let spawned = SpawnedChild { child, job };
        let hs = match read_worker_handshake_with_progress(&mut socket, on_progress) {
            Ok(v) => v,
            Err(err) => {
                shutdown_stream(&socket);
                spawn_reaper(Some(spawned), None);
                return Err(err);
            }
        };
        let _ = socket.set_read_timeout(Some(STEADY_FRAME_TIMEOUT));
        let shutdown_handle = Some(socket.shutdown_handle());
        build_remote_from_stream(
            socket,
            shutdown_handle,
            shm,
            spawned,
            hs,
            platform.eq_ignore_ascii_case("wiiu").then_some(bios),
            quit_grace_window_for_platform(platform),
            save_dir.map(Path::to_path_buf),
            netplay,
        )
    }

    #[cfg(not(any(unix, windows)))]
    pub fn start_with_dirs(
        _: &Path,
        _: &Path,
        _: &Path,
        _: Option<&Path>,
        _: &str,
        _: DisplayOptions,
    ) -> io::Result<Self> {
        Err(io::Error::Unsupported.into())
    }

    #[cfg(not(any(unix, windows)))]
    pub fn start_with_dirs_addons_and_progress(
        _: &Path,
        _: &Path,
        _: &Path,
        _: Option<&Path>,
        _: &str,
        _: DisplayOptions,
        _: &[PathBuf],
        _: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        Err(io::Error::Unsupported.into())
    }

    #[cfg(not(any(unix, windows)))]
    pub fn start_with_dirs_addons_devices_and_progress(
        _: &Path,
        _: &Path,
        _: &Path,
        _: Option<&Path>,
        _: &str,
        _: DisplayOptions,
        _: &[PathBuf],
        _: &[Option<u32>],
        _: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        Err(io::Error::Unsupported.into())
    }

    #[cfg(not(any(unix, windows)))]
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_dirs_addons_mods_devices_and_progress(
        _: &Path,
        _: &Path,
        _: &Path,
        _: Option<&Path>,
        _: &str,
        _: DisplayOptions,
        _: &[PathBuf],
        _: &[PathBuf],
        _: &[Option<u32>],
        _: &mut dyn FnMut(u8, i32, &str),
    ) -> io::Result<Self> {
        Err(io::Error::Unsupported.into())
    }

    #[cfg(not(any(unix, windows)))]
    pub fn start_with_dirs_and_addons(
        _: &Path,
        _: &Path,
        _: &Path,
        _: Option<&Path>,
        _: &str,
        _: DisplayOptions,
        _: &[PathBuf],
    ) -> io::Result<Self> {
        Err(io::Error::Unsupported.into())
    }

    /// 启用后台异步推帧泵（App 运行环使用；单元测试 `smoke.rs` 直接调 `frame()` 时不启用）。
    pub fn start_sim(&self) {
        if self.state.is_netplay() {
            let has_gate = self
                .state
                .netplay
                .as_ref()
                .is_some_and(|m| m.lock().unwrap().external_gate.is_some());
            if !has_gate {
                return;
            }
        }
        self.state.paused.store(false, Ordering::Release);
        self.state.pump_enabled.store(true, Ordering::Release);
    }

    pub fn is_sim_active(&self) -> bool {
        self.state.pump_enabled.load(Ordering::Acquire)
    }

    pub fn is_netplay(&self) -> bool {
        self.state.is_netplay()
    }

    /// Serialize attachment with publication so the pending prefix is fed exactly once.
    pub fn attach_lan_audio(&self, output: &super::AudioOutput, last_seq: u64) {
        if !self.is_netplay() {
            return;
        }
        let frames = self.state.frames.lock().unwrap();
        if self.state.lan_audio.set(output.lan_feed(last_seq)).is_ok() {
            for frame in frames.iter() {
                self.state.feed_audio(frame);
            }
        }
    }

    pub fn has_lan_audio(&self) -> bool {
        self.state.lan_audio.get().is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.state.paused.load(Ordering::Acquire)
    }

    pub fn set_paused(&self, paused: bool) {
        self.state.paused.store(paused, Ordering::Release);
        if paused {
            if let Some(feed) = self.state.lan_audio.get() {
                let _frames = self.state.frames.lock().unwrap();
                feed.pause();
                self.set_pacing_offset_ns(0);
            }
        }
        if let Some(mtx) = &self.state.netplay {
            mtx.lock().unwrap().set_paused(paused);
        }
        if paused {
            self.state.rumble.store(0, Ordering::Relaxed);
            for slot in &self.state.port_rumble {
                slot.store(0, Ordering::Relaxed);
            }
        }
    }

    pub fn set_pacing_offset_ns(&self, offset_ns: i64) {
        self.state.pacing_offset_ns.store(offset_ns, Ordering::Relaxed);
    }

    pub fn rumble(&self) -> (u16, u16) {
        unpack_rumble(self.state.rumble.load(Ordering::Relaxed))
    }

    pub fn port_rumbles(&self) -> [(u16, u16); MAX_CONTROLLER_PORTS] {
        std::array::from_fn(|i| unpack_rumble(self.state.port_rumble[i].load(Ordering::Relaxed)))
    }

    pub fn sensor_active_mask(&self) -> u8 {
        self.state.sensor_active_mask.load(Ordering::Relaxed)
    }

    pub fn set_sensors(&self, sensors: &[SensorState; MAX_CONTROLLER_PORTS]) {
        if self.state.is_netplay() {
            return;
        }
        if let Ok(mut guard) = self.state.sensors.lock() {
            *guard = *sensors;
            self.state.sensors_dirty.store(true, Ordering::Release);
        }
    }

    pub fn input_descriptors(&self) -> Vec<CoreInputDescriptor> {
        self.state
            .input_descriptors
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn controller_info(&self) -> [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS] {
        self.state
            .controller_info
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| std::array::from_fn(|_| Vec::new()))
    }

    pub fn send_input(&self, buttons: u16, point: Option<PointerInput>) {
        let mut ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
        ports[0].buttons = buttons;
        self.send_inputs(&ports, point);
    }

    pub fn send_inputs(
        &self,
        ports: &[ControllerInput; MAX_CONTROLLER_PORTS],
        point: Option<PointerInput>,
    ) {
        if let Ok(mut guard) = self.state.ports.lock() {
            guard.update(*ports);
        }
        let packed = pack_point(point);
        let prev = self.state.point.swap(packed, Ordering::Relaxed);
        if point.is_some_and(|p| p.pressed) && (prev & POINT_PRESSED_BIT) == 0 {
            self.state.tap_point.store(packed, Ordering::Release);
        }
    }

    pub fn set_speed(&self, speed: u32) {
        let clamped = if self.state.is_netplay() {
            1
        } else {
            speed.clamp(1, 4)
        };
        self.state.speed.store(clamped, Ordering::Relaxed);
    }

    pub(crate) fn cancel_touch(&self) {
        self.state.point.store(0, Ordering::Release);
        self.state.tap_point.store(0, Ordering::Release);
    }

    pub fn clear_ports(&self) {
        self.cancel_touch();
        if let Ok(mut ports) = self.state.ports.lock() {
            ports.clear();
        }
    }

    pub fn push_key_event(&self, down: bool, key: &str) {
        if self.state.is_netplay() {
            return;
        }
        if let Ok(mut q) = self.state.key_events.lock() {
            if q.len() < 64 {
                q.push_back((down, key.to_owned()));
            }
        }
    }

    /// 注册或清除新帧到达后的事件循环唤醒回调。
    pub fn set_frame_wakeup(&self, wakeup: Option<Arc<dyn Fn() + Send + Sync>>) {
        if let Ok(mut slot) = self.state.frame_wakeup.lock() {
            *slot = wakeup;
        }
    }

    /// UI 线程非阻塞取最新帧。
    pub fn try_frame(&self) -> Option<SimFrame> {
        let mut q = self.state.frames.lock().ok()?;
        q.pop_front()
    }

    pub fn tick_count(&self) -> u64 {
        self.state.ticks.load(Ordering::Relaxed)
    }

    /// 实时标称帧率（优先反映运行期 `SET_SYSTEM_AV_INFO` 的最新帧率，如 Wii U 30fps）。
    pub fn live_fps(&self) -> Option<f64> {
        let milli = self.state.live_fps_milli.load(Ordering::Relaxed);
        if milli > 1000 && milli < 1_000_000 {
            Some(f64::from(milli) / 1000.0)
        } else {
            self.fps
        }
    }

    pub fn is_core_lost(&self) -> bool {
        self.state.core_lost.load(Ordering::Relaxed)
    }

    pub fn hw_backend(&self) -> u8 {
        self.state.hw_backend.load(Ordering::Relaxed)
    }

    /// 当前核心进程的系统 PID，供诊断采样使用。移交退出回收后不再返回。
    pub fn worker_pid(&self) -> Option<u32> {
        Some(self.child.lock().ok()?.as_ref()?.child.id())
    }

    pub fn worker_cpu_seconds(&self) -> f64 {
        self.state.worker_cpu_us.load(Ordering::Relaxed) as f64 / 1_000_000.0
    }

    pub fn take_worker_lost(&self) -> Option<String> {
        self.state.worker_lost.lock().ok()?.take()
    }

    pub fn disc_status(&self) -> Option<(u32, u32)> {
        unpack_disc(self.state.disc_status.load(Ordering::Relaxed))
    }

    /// 触笔移动等高频回调仅读单项，不做 IPC 或复制完整选项列表。
    pub fn cached_core_option_value(&self, key: &str) -> Option<String> {
        self.state.cached_options.lock().ok()?.iter()
            .find(|entry| entry.key == key)
            .map(|entry| entry.current_value.clone())
    }

    /// 从缓存读取全部核心选项（毫秒级非阻塞，永不卡住 UI 线程）。
    pub fn cached_core_options(&self) -> Vec<CoreOptionEntry> {
        self.state
            .cached_options
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn begin_shutdown(
        &self,
    ) -> (
        Option<SpawnedChild>,
        Option<JoinHandle<()>>,
        Option<ShutdownHandle>,
    ) {
        self.state.paused.store(true, Ordering::Release);
        let was_running = self.state.running.swap(false, Ordering::AcqRel);
        let shutdown_fd = if was_running {
            let _ = self.ctrl_tx.send(CtrlMsg::Quit);
            self.shutdown_fd.lock().ok().and_then(|mut g| g.take())
        } else {
            None
        };
        #[cfg(any(unix, windows))]
        let child = self.child.lock().ok().and_then(|mut g| g.take());
        #[cfg(not(any(unix, windows)))]
        let child = None;
        let actor = self.actor.lock().ok().and_then(|mut g| g.take());
        (child, actor, shutdown_fd)
    }

    /// 非阻塞立即开始安全销毁与后台进程回收（UI / UiIo 线程绝不 wait/sleep）。
    pub fn shutdown_async(&self) {
        let (child, actor, shutdown_fd) = self.begin_shutdown();
        #[cfg(any(unix, windows))]
        if child.is_some() || actor.is_some() || shutdown_fd.is_some() {
            let save_ticket = self.save_dir.as_deref().map(acquire_save_reaper_ticket);
            if let Some(handle) = spawn_reaper_with_policy(
                child,
                actor,
                shutdown_fd,
                self.quit_grace,
                save_ticket,
            ) {
                if let Ok(mut slot) = self.reaper.lock() {
                    *slot = Some(handle);
                }
            }
        }
        #[cfg(not(any(unix, windows)))]
        let _ = (child, actor, shutdown_fd);
    }

    /// 退出整个应用前调用：立即销毁通信通道并等待子进程树/回收器完全结束，防止孤儿进程残留。
    pub fn shutdown_and_wait(&self) {
        let (child, actor, shutdown_fd) = self.begin_shutdown();
        #[cfg(any(unix, windows))]
        if child.is_some() || actor.is_some() || shutdown_fd.is_some() {
            let save_ticket = self.save_dir.as_deref().map(acquire_save_reaper_ticket);
            reap_child_and_tree_with_policy(
                child,
                actor,
                shutdown_fd,
                self.quit_grace,
                save_ticket,
            );
        }
        #[cfg(not(any(unix, windows)))]
        let _ = (child, actor, shutdown_fd);
        if let Some(reaper) = self.reaper.lock().ok().and_then(|mut g| g.take()) {
            let _ = reaper.join();
        }
    }

    fn request<T>(
        &self,
        timeout: Duration,
        build: impl FnOnce(mpsc::SyncSender<T>) -> CtrlMsg,
    ) -> io::Result<T> {
        if !self.state.running.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "worker closed",
            ));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.ctrl_tx
            .send(build(tx))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "worker channel closed"))?;
        rx.recv_timeout(timeout)
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "worker request timed out"))
    }

    pub fn save(&self) -> io::Result<Vec<u8>> {
        self.request(TRANSFER_TIMEOUT, |reply| CtrlMsg::Save { reply })?
    }

    pub fn restore(&self, state: Option<&[u8]>) -> io::Result<()> {
        let data = state.map(|s| s.to_vec());
        self.request(TRANSFER_TIMEOUT, |reply| CtrlMsg::Restore { data, reply })?
    }

    pub fn restore_sram(&self, data: &[u8]) -> bool {
        if data.is_empty() {
            return false;
        }
        self.request(CONTROL_TIMEOUT, |reply| CtrlMsg::RestoreSram {
            data: data.to_vec(),
            reply,
        })
        .unwrap_or(false)
    }

    pub fn sram_snapshot(&self) -> Option<Vec<u8>> {
        self.request(Duration::from_millis(1200), |reply| CtrlMsg::SramSnapshot {
            reply,
        })
        .ok()
        .flatten()
    }

    pub fn core_options(&self) -> io::Result<Vec<CoreOptionEntry>> {
        self.request(CONTROL_TIMEOUT, |reply| CtrlMsg::OptionsList { reply })?
    }

    pub fn set_core_option(&self, key: &str, value: &str) -> Result<(), String> {
        let res = self
            .request(CONTROL_TIMEOUT, |reply| CtrlMsg::OptionsSet {
                key: key.to_owned(),
                value: value.to_owned(),
                reply,
            })
            .map_err(|e| e.to_string())?;
        res.map(|_| ())
    }

    pub fn reset_core_options(&self) -> io::Result<()> {
        let res = self.request(CONTROL_TIMEOUT, |reply| CtrlMsg::OptionsReset { reply })?;
        res.map(|_| ())
    }

    pub fn set_disc_index(&self, index: u32) -> Result<(u32, u32), String> {
        self.request(CONTROL_TIMEOUT, |reply| CtrlMsg::SetDisc { index, reply })
            .map_err(|e| e.to_string())?
    }

    pub fn set_controller_port_device(&self, port: u32, device_id: u32) -> bool {
        self.request(CONTROL_TIMEOUT, |reply| CtrlMsg::SetControllerDevice {
            port,
            device_id,
            reply,
        })
        .unwrap_or(false)
    }

    pub fn frame(&self, buttons: u16, point: Option<PointerInput>) -> io::Result<Output> {
        let mut ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
        ports[0].buttons = buttons;
        self.step_inputs(&ports, point)
    }

    pub fn step_inputs(
        &self,
        ports: &[ControllerInput; MAX_CONTROLLER_PORTS],
        point: Option<PointerInput>,
    ) -> io::Result<Output> {
        let ports = *ports;
        let timeout = if self.state.warmup.is_some() {
            WIIU_WARMUP_LIMIT + CONTROL_TIMEOUT
        } else {
            WARMUP_FRAME_TIMEOUT
        };
        self.request(timeout, |reply| CtrlMsg::StepFrame {
            ports,
            point,
            reply,
        })?
    }

    /// 联机预热步进（仅在 `PreStart` 阶段执行档案规定的 `warmup_frames`）。
    pub fn netplay_warmup_step(&self, hash_av: bool) -> io::Result<NetplayFrameOutput> {
        let Some(mtx) = &self.state.netplay else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a netplay session",
            ));
        };
        let (frame, token) = mtx.lock().unwrap().issue_warmup_ticket()?;
        let ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
        self.request(WARMUP_FRAME_TIMEOUT, |reply| CtrlMsg::AuthorizedStep {
            kind: NetplayStepKind::Warmup,
            frame,
            epoch: 1,
            token,
            ports,
            hash_av,
            reply,
        })?
    }

    /// 完成预热后进入正式联机开局。
    pub fn begin_netplay_match(&self) -> io::Result<()> {
        let Some(mtx) = &self.state.netplay else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a netplay session",
            ));
        };
        mtx.lock().unwrap().begin_match()
    }

    /// 联机授权单帧推进（`Running` 阶段，顺序校验 `frame` 与 `epoch` 并注入全端口输入）。
    pub fn step_netplay_frame(
        &self,
        frame: u64,
        epoch: u64,
        ports: &[NetplayPortInput; NETPLAY_PORTS],
        hash_av: bool,
    ) -> io::Result<NetplayFrameOutput> {
        let Some(mtx) = &self.state.netplay else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a netplay session",
            ));
        };
        let token = mtx.lock().unwrap().issue_match_ticket(frame, epoch)?;
        let ctrl_ports = netplay_ports_to_controller(ports);
        self.request(STEADY_FRAME_TIMEOUT, |reply| CtrlMsg::AuthorizedStep {
            kind: NetplayStepKind::MatchFrame,
            frame,
            epoch,
            token,
            ports: ctrl_ports,
            hash_av,
            reply,
        })?
    }

    /// 切换联机暂停状态，同时清零双方待采样端口并同步控制门控阶段。
    pub fn set_netplay_paused(&self, paused: bool) {
        self.clear_ports();
        self.set_paused(paused);
    }

    /// 更新联机代次（暂停恢复后递增代次并清除待消耗票据）。
    pub fn set_netplay_epoch(&self, new_epoch: u64) {
        self.clear_ports();
        if let Some(mtx) = &self.state.netplay {
            mtx.lock().unwrap().set_epoch(new_epoch);
        }
    }

    /// 结束联机门控，禁止任何后续步进但仍允许只读检查与 `Quit`。
    pub fn end_netplay(&self) {
        if let Some(mtx) = &self.state.netplay {
            mtx.lock().unwrap().end();
        }
        self.state.pump_enabled.store(false, Ordering::Release);
    }

    /// 请求工作子进程返回当前完整逻辑状态和 SRAM 摘要以及已执行帧计数。
    pub fn digest(&self) -> io::Result<WorkerDigest> {
        self.request(TRANSFER_TIMEOUT, |reply| CtrlMsg::Digest { reply })?
    }

    /// 查询工作子进程只读执行计数（不触发核心序列化）。
    pub fn worker_exec_count(&self) -> io::Result<u64> {
        self.request(CONTROL_TIMEOUT, |reply| CtrlMsg::WorkerStats { reply })?
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.shutdown_async();
    }
}

// Keep the ideal clock separate from the earliest safe wake. Discarding the
// whole delay on every late commit makes repeated short waits drain the audio.
fn lan_next_wake(
    deadline: &mut Instant,
    start: Instant,
    step: Duration,
    above_audio_target: bool,
) -> Instant {
    // Recover bounded scheduler gaps over several authorized frames. Rebasing
    // at two frames permanently lost ~50 ms on every 60 ms scheduling stall.
    let late = start.saturating_duration_since(*deadline);
    // A positive pacing adjustment means PCM has already recovered. Retire
    // residual debt before a refill turns into an overflow. Keep small jitter.
    if late > step * 5 || (above_audio_target && late > step / 4) {
        *deadline = start;
    }
    *deadline += step;
    (*deadline).max(start + step - step / 4)
}

#[test]
fn lan_caps_catch_up_after_commit_wait() {
    let t = Instant::now();
    let ms = Duration::from_millis;
    let mut deadline = t;
    let mut start = t + ms(12);
    for expected in [24, 36, 48, 64] {
        start = lan_next_wake(&mut deadline, start, ms(16), false);
        assert_eq!(start, t + ms(expected));
    }
    assert_eq!(lan_next_wake(&mut deadline, t + ms(150), ms(16), false), t + ms(166));
}

#[test]
fn lan_retires_catch_up_debt_after_audio_refill() {
    let mut deadline = Instant::now();
    let start = deadline + Duration::from_millis(55);
    let step = Duration::from_millis(17);
    assert_eq!(lan_next_wake(&mut deadline, start, step, true), start + step);
    assert_eq!(deadline, start + step);
}

#[test]
fn repeated_sixty_ms_stalls_recover_without_bursts_or_clock_drift() {
    let step = Duration::from_millis(16);
    let origin = Instant::now();
    let mut deadline = origin;
    let mut start = origin;
    for i in 0..360 {
        if i % 30 == 0 {
            start += Duration::from_millis(60);
        }
        let wake = lan_next_wake(&mut deadline, start, step, false);
        assert!(wake >= start + step * 3 / 4);
        start = wake;
        if i % 30 == 29 {
            assert_eq!(start, origin + step * (i + 1));
        }
    }
}

#[cfg(test)]
#[path = "core_process/tests.rs"]
mod tests;


fn prioritize_lan_thread() {
    #[cfg(target_os = "macos")]
    // SAFETY: only changes the calling thread, with a valid QoS and relative priority.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}
