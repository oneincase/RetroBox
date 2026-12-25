//! 一次装卡一个子进程。控制通道与核心自身 stdin/stdout/stderr 完全隔离，
//! 并使用 POSIX 共享内存双缓冲零拷贝传递高分辨率视频帧。
//! 子进程通信由专属异步传输线程（`retrobox-remote-sim`）及后台回收器完成，
//! UI 主线程与 `UiIo` 文件队列永不被核心调用或退卡卡死。

use crate::libretro::{
    ControllerInput, CoreControllerType, CoreInputDescriptor, CoreOptionEntry, PointerInput,
    SensorState, MAX_CONTROLLER_PORTS, NEUTRAL_SENSOR_STATE,
};
use crate::sim_thread::{compute_paced_frame_duration, SimFrame};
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

const LIMIT: usize = 128 * 1024 * 1024;
const FRAME_QUEUE_CAPACITY: usize = 3;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(25);
const ZIP_EXTRACT_STARTUP_TIMEOUT: Duration = Duration::from_secs(300);
const WARMUP_FRAME_TIMEOUT: Duration = Duration::from_secs(25);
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
    if platform == "wiiu" && (is_zip(rom) || addon_hints.iter().any(|p| is_zip(p))) {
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

#[inline]
fn extend_i16_le_bytes(dst: &mut Vec<u8>, samples: &[i16]) {
    #[cfg(target_endian = "little")]
    {
        if !samples.is_empty() {
            let bytes = unsafe {
                std::slice::from_raw_parts(samples.as_ptr().cast::<u8>(), samples.len() * 2)
            };
            dst.extend_from_slice(bytes);
        }
    }
    #[cfg(not(target_endian = "little"))]
    {
        dst.reserve(samples.len() * 2);
        for &sample in samples {
            dst.extend_from_slice(&sample.to_le_bytes());
        }
    }
}

#[inline]
fn decode_i16_le_bytes(raw: &[u8]) -> Vec<i16> {
    let count = raw.len() / 2;
    if count == 0 {
        return Vec::new();
    }
    #[cfg(target_endian = "little")]
    {
        let mut out = vec![0i16; count];
        unsafe {
            std::ptr::copy_nonoverlapping(raw.as_ptr(), out.as_mut_ptr().cast::<u8>(), count * 2);
        }
        out
    }
    #[cfg(not(target_endian = "little"))]
    {
        raw.chunks_exact(2)
            .map(|v| i16::from_le_bytes([v[0], v[1]]))
            .collect()
    }
}

#[cfg(unix)]
static SHM_SEQ: AtomicU64 = AtomicU64::new(1);

fn write_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b);
}

fn read_str(buf: &[u8], off: &mut usize) -> io::Result<String> {
    if *off + 4 > buf.len() {
        return Err(invalid());
    }
    let len = u32::from_le_bytes([buf[*off], buf[*off + 1], buf[*off + 2], buf[*off + 3]]) as usize;
    *off += 4;
    if *off + len > buf.len() {
        return Err(invalid());
    }
    let s = std::str::from_utf8(&buf[*off..*off + len])
        .map_err(|_| invalid())?
        .to_owned();
    *off += len;
    Ok(s)
}

fn encode_options(entries: &[CoreOptionEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        write_str(&mut out, &e.key);
        write_str(&mut out, &e.desc);
        write_str(&mut out, &e.desc_zh);
        write_str(&mut out, &e.info);
        write_str(&mut out, &e.info_zh);
        write_str(&mut out, &e.default_value);
        write_str(&mut out, &e.current_value);
        out.extend_from_slice(&(e.values.len() as u32).to_le_bytes());
        for (i, (val, lbl)) in e.values.iter().enumerate() {
            write_str(&mut out, val);
            write_str(&mut out, lbl);
            write_str(&mut out, e.values_zh.get(i).map(String::as_str).unwrap_or(""));
        }
    }
    out
}

fn decode_options(buf: &[u8]) -> io::Result<Vec<CoreOptionEntry>> {
    let mut off = 0;
    if buf.len() < 4 {
        return Err(invalid());
    }
    let count = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    off += 4;
    let mut out = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        let key = read_str(buf, &mut off)?;
        let desc = read_str(buf, &mut off)?;
        let desc_zh = read_str(buf, &mut off)?;
        let info = read_str(buf, &mut off)?;
        let info_zh = read_str(buf, &mut off)?;
        let default_value = read_str(buf, &mut off)?;
        let current_value = read_str(buf, &mut off)?;
        if off + 4 > buf.len() {
            return Err(invalid());
        }
        let vc = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
        off += 4;
        let mut values = Vec::with_capacity(vc.min(256));
        let mut values_zh = Vec::with_capacity(vc.min(256));
        for _ in 0..vc {
            let val = read_str(buf, &mut off)?;
            let lbl = read_str(buf, &mut off)?;
            let zh = read_str(buf, &mut off)?;
            values.push((val, lbl));
            values_zh.push(zh);
        }
        out.push(CoreOptionEntry {
            key,
            desc,
            desc_zh,
            info,
            info_zh,
            values,
            values_zh,
            default_value,
            current_value,
        });
    }
    Ok(out)
}

fn encode_input_meta(
    sensor_mask: u8,
    descriptors: &[CoreInputDescriptor],
    controller_info: &[Vec<CoreControllerType>; MAX_CONTROLLER_PORTS],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(sensor_mask);
    let desc_len = descriptors.len().min(512);
    out.extend_from_slice(&(desc_len as u32).to_le_bytes());
    for d in descriptors.iter().take(desc_len) {
        out.extend_from_slice(&d.port.to_le_bytes());
        out.extend_from_slice(&d.device.to_le_bytes());
        out.extend_from_slice(&d.index.to_le_bytes());
        out.extend_from_slice(&d.id.to_le_bytes());
        write_str(&mut out, &d.description);
    }
    for port_types in controller_info {
        let len = port_types.len().min(64);
        out.extend_from_slice(&(len as u32).to_le_bytes());
        for t in port_types.iter().take(len) {
            out.extend_from_slice(&t.id.to_le_bytes());
            write_str(&mut out, &t.desc);
        }
    }
    out
}

fn decode_input_meta(
    buf: &[u8],
) -> io::Result<(
    u8,
    Vec<CoreInputDescriptor>,
    [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS],
)> {
    let mut off = 0usize;
    if buf.len() < 5 {
        return Err(invalid());
    }
    let sensor_mask = buf[off];
    off += 1;
    let desc_len = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
    off += 4;
    if desc_len > 1024 {
        return Err(invalid());
    }
    let mut descriptors = Vec::with_capacity(desc_len);
    for _ in 0..desc_len {
        if off + 16 > buf.len() {
            return Err(invalid());
        }
        let port = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]);
        let device = u32::from_le_bytes([buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]]);
        let index = u32::from_le_bytes([buf[off + 8], buf[off + 9], buf[off + 10], buf[off + 11]]);
        let id = u32::from_le_bytes([buf[off + 12], buf[off + 13], buf[off + 14], buf[off + 15]]);
        off += 16;
        let description = read_str(buf, &mut off)?;
        descriptors.push(CoreInputDescriptor {
            port,
            device,
            index,
            id,
            description,
        });
    }
    let mut controller_info: [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS] =
        std::array::from_fn(|_| Vec::new());
    for port_vec in &mut controller_info {
        if off + 4 > buf.len() {
            return Err(invalid());
        }
        let len = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
        off += 4;
        if len > 128 {
            return Err(invalid());
        }
        port_vec.reserve(len);
        for _ in 0..len {
            if off + 4 > buf.len() {
                return Err(invalid());
            }
            let id = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]);
            off += 4;
            let desc = read_str(buf, &mut off)?;
            port_vec.push(CoreControllerType { id, desc });
        }
    }
    Ok((sensor_mask, descriptors, controller_info))
}

fn encode_display_opts(o: DisplayOptions) -> String {
    format!("{},{},{},{}", o.internal, o.anisotropy, o.upscale, o.msaa)
}

fn decode_display_opts(raw: &str) -> DisplayOptions {
    let mut opts = DisplayOptions::default();
    let mut parts = raw.split(',').filter_map(|p| p.trim().parse::<u32>().ok());
    if let Some(v) = parts.next() {
        opts.internal = v.clamp(1, 8);
    }
    if let Some(v) = parts.next() {
        opts.anisotropy = v.min(4);
    }
    if let Some(v) = parts.next() {
        opts.upscale = v.min(4);
    }
    if let Some(v) = parts.next() {
        opts.msaa = v.min(3);
    }
    opts
}

fn invalid() -> io::Error {
    io::Error::other("invalid core packet")
}
fn send(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > LIMIT {
        return Err(invalid());
    }
    out.write_all(&(bytes.len() as u32).to_le_bytes())?;
    out.write_all(bytes)
}
fn number(input: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    input.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn number_u64(input: &mut impl Read) -> io::Result<u64> {
    let mut b = [0; 8];
    input.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}
fn receive(input: &mut impl Read, max: usize) -> io::Result<Vec<u8>> {
    let len = number(input)? as usize;
    if len > max {
        return Err(invalid());
    }
    let mut data = vec![0; len];
    input.read_exact(&mut data)?;
    Ok(data)
}

fn pack_disc(status: Option<(u32, u32)>) -> u64 {
    match status {
        Some((cur, total)) if total > 1 => {
            (1u64 << 63) | (u64::from(cur) << 32) | u64::from(total)
        }
        _ => 0,
    }
}

fn unpack_disc(packed: u64) -> Option<(u32, u32)> {
    if packed & (1u64 << 63) == 0 {
        return None;
    }
    let cur = ((packed >> 32) & 0xFFFF_FFFF) as u32;
    let total = (packed & 0xFFFF_FFFF) as u32;
    (total > 1).then_some((cur.min(total - 1), total))
}

const POINT_VALID_BIT: u64 = 1u64 << 63;
const POINT_PRESSED_BIT: u64 = 1u64 << 62;

fn pack_point(point: Option<PointerInput>) -> u64 {
    match point {
        Some(p) => {
            POINT_VALID_BIT
                | if p.pressed { POINT_PRESSED_BIT } else { 0 }
                | ((p.x as u16 as u64) << 16)
                | (p.y as u16 as u64)
        }
        None => 0,
    }
}

fn unpack_point(packed: u64) -> Option<PointerInput> {
    if packed & POINT_VALID_BIT == 0 {
        return None;
    }
    let pressed = packed & POINT_PRESSED_BIT != 0;
    let x = ((packed >> 16) & 0xFFFF) as u16 as i16;
    let y = (packed & 0xFFFF) as u16 as i16;
    Some(PointerInput { x, y, pressed })
}

fn process_cpu_us() -> u64 {
    #[cfg(unix)]
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            let u = i64::from(usage.ru_utime.tv_sec) * 1_000_000 + i64::from(usage.ru_utime.tv_usec);
            let s = i64::from(usage.ru_stime.tv_sec) * 1_000_000 + i64::from(usage.ru_stime.tv_usec);
            return (u + s).max(0) as u64;
        }
    }
    #[cfg(windows)]
    {
        return win_backend::process_cpu_us();
    }
    #[cfg(not(windows))]
    0
}

#[cfg(unix)]
struct ShmMapping {
    ptr: *mut u8,
    len: usize,
    slot_bytes: usize,
    fd: OwnedFd,
}

#[cfg(unix)]
unsafe impl Send for ShmMapping {}
#[cfg(unix)]
unsafe impl Sync for ShmMapping {}

#[cfg(unix)]
impl ShmMapping {
    #[allow(dead_code)]
    fn create() -> Option<Self> {
        Self::create_for_platform("wiiu")
    }

    fn create_for_platform(platform: &str) -> Option<Self> {
        let slot_bytes = select_shm_slot_bytes_for_platform(probe_shm_available_bytes(), platform)?;
        let total_bytes = SHM_SLOTS * slot_bytes;
        let seq = SHM_SEQ.fetch_add(1, Ordering::Relaxed);
        // macOS PSHMNAMLEN 上限 31 字节：保持名称简短避免 ENAMETOOLONG。
        let name = format!("/rbx-{}-{}\0", std::process::id(), seq);
        unsafe {
            let raw = libc::shm_open(
                name.as_ptr().cast(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                0o600,
            );
            if raw < 0 {
                return None;
            }
            // 立即 unlink：无论进程如何退出（含 SIGKILL），内核都能自动释放对象。
            let _ = libc::shm_unlink(name.as_ptr().cast());
            let fd = OwnedFd::from_raw_fd(raw);
            if libc::ftruncate(fd.as_raw_fd(), total_bytes as libc::off_t) != 0 {
                return None;
            }
            Self::map_fd(fd, slot_bytes)
        }
    }

    fn from_raw(raw_fd: i32) -> Option<Self> {
        if raw_fd < 0 {
            return None;
        }
        unsafe {
            let fd = OwnedFd::from_raw_fd(raw_fd);
            let mut st: libc::stat = std::mem::zeroed();
            if libc::fstat(fd.as_raw_fd(), &mut st) != 0 {
                return None;
            }
            let min_total = SHM_SLOTS * SHM_2D_SLOT_BYTES;
            if st.st_size <= 0 || (st.st_size as usize) < min_total {
                return None;
            }
            let slot_bytes = (st.st_size as usize) / SHM_SLOTS;
            Self::map_fd(fd, slot_bytes)
        }
    }

    unsafe fn map_fd(fd: OwnedFd, slot_bytes: usize) -> Option<Self> {
        let total_bytes = SHM_SLOTS * slot_bytes;
        let ptr = libc::mmap(
            std::ptr::null_mut(),
            total_bytes,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd.as_raw_fd(),
            0,
        );
        if ptr == libc::MAP_FAILED || ptr.is_null() {
            return None;
        }
        Some(Self {
            ptr: ptr.cast(),
            len: total_bytes,
            slot_bytes,
            fd,
        })
    }

    fn raw_fd(&self) -> i32 {
        self.fd.as_raw_fd()
    }

    fn read_slot(&self, slot: usize, byte_len: usize) -> Option<Vec<u8>> {
        let mut out = vec![0u8; byte_len];
        self.read_slot_into(slot, &mut out).then_some(out)
    }

    fn read_slot_into(&self, slot: usize, dst: &mut [u8]) -> bool {
        let byte_len = dst.len();
        if slot >= SHM_SLOTS || byte_len > self.slot_bytes {
            return false;
        }
        let off = slot * self.slot_bytes;
        if off + byte_len > self.len {
            return false;
        }
        let slice = unsafe { std::slice::from_raw_parts(self.ptr.add(off), byte_len) };
        dst.copy_from_slice(slice);
        true
    }

    fn slot_mut(&mut self, slot: usize, byte_len: usize) -> Option<&mut [u8]> {
        if slot >= SHM_SLOTS || byte_len > self.slot_bytes {
            return None;
        }
        let off = slot * self.slot_bytes;
        if off + byte_len > self.len {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts_mut(self.ptr.add(off), byte_len) })
    }

    fn write_slot(&mut self, slot: usize, bytes: &[u8]) -> bool {
        let Some(dst) = self.slot_mut(slot, bytes.len()) else {
            return false;
        };
        dst.copy_from_slice(bytes);
        true
    }
}

#[cfg(unix)]
impl Drop for ShmMapping {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr.cast(), self.len);
        }
    }
}

pub struct Output {
    pub image: Option<(Vec<u8>, u32, u32)>,
    pub io_surface: Option<(u32, u32, u32)>,
    pub audio: Vec<i16>,
    pub aspect: f32,
}

enum CtrlMsg {
    StepFrame {
        ports: [ControllerInput; MAX_CONTROLLER_PORTS],
        point: Option<PointerInput>,
        reply: mpsc::SyncSender<io::Result<Output>>,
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

struct RemoteState {
    rate: f64,
    fps: f64,
    /// 运行期实时标称帧率（milli-fps，例如 30000 = 30.0 FPS；随 `SET_SYSTEM_AV_INFO` 更新）。
    live_fps_milli: AtomicU32,
    running: AtomicBool,
    pump_enabled: AtomicBool,
    paused: AtomicBool,
    ports: Mutex<[ControllerInput; MAX_CONTROLLER_PORTS]>,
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
    key_events: Mutex<VecDeque<(bool, String)>>,
    frame_seq: AtomicU64,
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

#[cfg(unix)]
unsafe extern "C" {
    fn _exit(status: std::ffi::c_int) -> !;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn proc_listpids(
        r#type: u32,
        typeinfo: u32,
        buffer: *mut std::ffi::c_void,
        buffersize: libc::c_int,
    ) -> libc::c_int;
    fn proc_listchildpids(
        ppid: libc::pid_t,
        buffer: *mut std::ffi::c_void,
        buffersize: libc::c_int,
    ) -> libc::c_int;
}

#[cfg(target_os = "macos")]
fn collect_macos_pids(
    returns_bytes: bool,
    list_fn: impl Fn(&mut [libc::pid_t]) -> libc::c_int,
) -> Vec<libc::pid_t> {
    let mut cap = 256usize;
    for _ in 0..4 {
        let mut buf = vec![0 as libc::pid_t; cap];
        let raw = list_fn(&mut buf);
        if raw <= 0 {
            return Vec::new();
        }
        // Apple XNU 实测：proc_listpids 返回字节数，而 proc_listchildpids 直接返回 PID 个数。
        let count = if returns_bytes {
            (raw as usize) / std::mem::size_of::<libc::pid_t>()
        } else {
            raw as usize
        };
        if count < cap {
            buf.truncate(count);
            return buf;
        }
        cap *= 2;
    }
    Vec::new()
}

#[cfg(target_os = "macos")]
fn collect_unix_worker_descendants(
    my_pid: libc::pid_t,
    my_pgid: libc::pid_t,
) -> Vec<libc::pid_t> {
    use std::collections::{BTreeSet, VecDeque};
    const PROC_PGRP_ONLY: u32 = 2;

    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(my_pid);
    while let Some(ppid) = queue.pop_front() {
        let children = collect_macos_pids(false, |buf| unsafe {
            proc_listchildpids(
                ppid,
                buf.as_mut_ptr().cast(),
                (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
            )
        });
        for child in children {
            if child > 1 && child != my_pid && seen.insert(child) {
                queue.push_back(child);
            }
        }
    }
    if my_pgid == my_pid && my_pid > 1 {
        let group_pids = collect_macos_pids(true, |buf| unsafe {
            proc_listpids(
                PROC_PGRP_ONLY,
                my_pgid as u32,
                buf.as_mut_ptr().cast(),
                (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
            )
        });
        for pid in group_pids {
            if pid > 1 && pid != my_pid {
                seen.insert(pid);
            }
        }
    }
    seen.into_iter().collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn parse_proc_stat_ppid_pgrp(stat: &str) -> Option<(libc::pid_t, libc::pid_t)> {
    let rparen = stat.rfind(')')?;
    let rest = stat.get(rparen + 1..)?.trim_start();
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    let ppid = fields.next()?.parse::<libc::pid_t>().ok()?;
    let pgrp = fields.next()?.parse::<libc::pid_t>().ok()?;
    Some((ppid, pgrp))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn collect_unix_worker_descendants(
    my_pid: libc::pid_t,
    my_pgid: libc::pid_t,
) -> Vec<libc::pid_t> {
    use std::collections::{BTreeSet, HashMap, VecDeque};

    let mut children_by_ppid: HashMap<libc::pid_t, Vec<libc::pid_t>> = HashMap::new();
    let mut pgrp_matches = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(pid) = name.parse::<libc::pid_t>() else {
            continue;
        };
        if pid <= 1 || pid == my_pid {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((ppid, pgrp)) = parse_proc_stat_ppid_pgrp(&stat) else {
            continue;
        };
        children_by_ppid.entry(ppid).or_default().push(pid);
        if my_pgid == my_pid && my_pid > 1 && pgrp == my_pgid {
            pgrp_matches.push(pid);
        }
    }
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(my_pid);
    for pid in pgrp_matches {
        if seen.insert(pid) {
            queue.push_back(pid);
        }
    }
    while let Some(ppid) = queue.pop_front() {
        if let Some(children) = children_by_ppid.get(&ppid) {
            for &child in children {
                if child > 1 && child != my_pid && seen.insert(child) {
                    queue.push_back(child);
                }
            }
        }
    }
    seen.into_iter().collect()
}

#[cfg(unix)]
fn kill_worker_descendants() {
    let my_pid = unsafe { libc::getpid() };
    if my_pid <= 1 {
        return;
    }
    let my_pgid = unsafe { libc::getpgrp() };
    for _ in 0..2 {
        let pids = collect_unix_worker_descendants(my_pid, my_pgid);
        if pids.is_empty() {
            break;
        }
        for pid in pids {
            if pid > 1 && pid != my_pid {
                unsafe {
                    let _ = libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        unsafe {
            while libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) > 0 {}
        }
    }
}

/// 以绕过 C/C++ `atexit` / `__cxa_finalize` / `DllMain` 析构函数的方式立即结束 worker 进程，
/// 避免动态加载核心（如 Flycast / Citra / melonDS）在进程退出阶段死锁或崩溃；
/// 退出前先清杀核心派生的所有子/孙进程（如 FreeJ2ME 的 `java` 子进程）。
pub fn exit_worker(status: i32) -> ! {
    #[cfg(unix)]
    unsafe {
        kill_worker_descendants();
        _exit(status);
    }
    #[cfg(windows)]
    {
        win_backend::terminate_self(status);
    }
    #[cfg(not(any(unix, windows)))]
    std::process::exit(status);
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
    let subdir = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => "macos",
        ("windows", "aarch64") => "windows-aarch64",
        ("windows", _) => "windows-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("linux", _) => "linux-x86_64",
        _ => "macos",
    };
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../platforms")
        .join(subdir)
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

#[cfg(unix)]
fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    unsafe {
        // 先杀独立会话进程组（含 FreeJ2ME 等再派生的 java 子进程）。
        let _ = libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        let _ = libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
}

static ACTIVE_SAVE_REAPERS: OnceLock<Mutex<HashMap<PathBuf, Arc<(Mutex<usize>, Condvar)>>>> =
    OnceLock::new();

fn normalize_save_dir_key(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

struct SaveReaperTicket {
    key: PathBuf,
    gate: Arc<(Mutex<usize>, Condvar)>,
}

impl Drop for SaveReaperTicket {
    fn drop(&mut self) {
        let map = ACTIVE_SAVE_REAPERS.get_or_init(|| Mutex::new(HashMap::new()));
        let (lock, cvar) = &*self.gate;
        let mut count = lock.lock().unwrap();
        *count = count.saturating_sub(1);
        if *count == 0 {
            if let Ok(mut guard) = map.lock() {
                if guard
                    .get(&self.key)
                    .is_some_and(|cur| Arc::ptr_eq(cur, &self.gate))
                {
                    guard.remove(&self.key);
                }
            }
        }
        cvar.notify_all();
    }
}

#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
fn acquire_save_reaper_ticket(dir: &Path) -> SaveReaperTicket {
    let key = normalize_save_dir_key(dir);
    let map = ACTIVE_SAVE_REAPERS.get_or_init(|| Mutex::new(HashMap::new()));
    let gate = {
        let mut guard = map.lock().unwrap();
        guard
            .entry(key.clone())
            .or_insert_with(|| Arc::new((Mutex::new(0), Condvar::new())))
            .clone()
    };
    let (lock, _) = &*gate;
    *lock.lock().unwrap() += 1;
    SaveReaperTicket { key, gate }
}

pub(crate) fn wait_for_active_save_reapers(dir: &Path, timeout: Duration) -> bool {
    let key = normalize_save_dir_key(dir);
    let Some(map) = ACTIVE_SAVE_REAPERS.get() else {
        return true;
    };
    let gate = {
        let guard = map.lock().unwrap();
        guard.get(&key).cloned()
    };
    let Some(gate) = gate else {
        return true;
    };
    let (lock, cvar) = &*gate;
    let mut count = lock.lock().unwrap();
    let deadline = Instant::now() + timeout;
    while *count > 0 {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        let (next, res) = cvar.wait_timeout(count, rem).unwrap();
        count = next;
        if res.timed_out() && *count > 0 {
            return false;
        }
    }
    true
}

#[cfg(any(unix, windows))]
fn reap_child_and_tree(child: Option<SpawnedChild>, actor: Option<JoinHandle<()>>) {
    reap_child_and_tree_with_policy(child, actor, None, DEFAULT_QUIT_GRACE_WINDOW, None);
}

#[cfg(any(unix, windows))]
fn reap_child_and_tree_with_shutdown(
    child: Option<SpawnedChild>,
    actor: Option<JoinHandle<()>>,
    shutdown_handle: Option<ShutdownHandle>,
) {
    reap_child_and_tree_with_policy(
        child,
        actor,
        shutdown_handle,
        DEFAULT_QUIT_GRACE_WINDOW,
        None,
    );
}

#[cfg(any(unix, windows))]
fn reap_child_and_tree_with_policy(
    mut child: Option<SpawnedChild>,
    actor: Option<JoinHandle<()>>,
    shutdown_handle: Option<ShutdownHandle>,
    quit_grace: Duration,
    _save_ticket: Option<SaveReaperTicket>,
) {
    if let Some(fd) = shutdown_handle {
        // 先给 actor 线程短暂窗口把 `[QUIT]` 写入 worker，再于超时后强制断开阻塞读。
        let quit_deadline = Instant::now() + Duration::from_millis(60);
        while actor.as_ref().is_some_and(|handle| !handle.is_finished())
            && Instant::now() < quit_deadline
        {
            thread::sleep(Duration::from_millis(4));
        }
        if actor.as_ref().is_some_and(|handle| !handle.is_finished()) {
            cancel_shutdown_handle(&fd);
        }
    }
    if let Some(mut spawned) = child.take() {
        let c = &mut spawned.child;
        let pid = c.id();
        let until = Instant::now() + quit_grace;
        let mut exited = false;
        while Instant::now() < until {
            match c.try_wait() {
                Ok(Some(_)) => {
                    exited = true;
                    break;
                }
                Ok(None) => thread::sleep(Duration::from_millis(4)),
                Err(_) => break,
            }
        }
        // 即使 worker 在优雅窗口内自行退出（包括崩溃/正常 _exit），
        // 也必须无条件清杀其进程组/Job 内的派生子进程（如 FreeJ2ME 的 java 子进程）。
        #[cfg(unix)]
        {
            if exited {
                unsafe {
                    let _ = libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
                }
            } else {
                kill_process_tree(pid);
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        #[cfg(windows)]
        {
            let _ = pid;
            if let Some(job) = spawned.job.as_ref() {
                job.terminate();
            }
            if !exited {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
    if let Some(join) = actor {
        let _ = join.join();
    }
}

#[cfg(any(unix, windows))]
fn spawn_reaper(child: Option<SpawnedChild>, actor: Option<JoinHandle<()>>) -> Option<JoinHandle<()>> {
    spawn_reaper_with_shutdown(child, actor, None)
}

#[cfg(any(unix, windows))]
fn spawn_reaper_with_shutdown(
    child: Option<SpawnedChild>,
    actor: Option<JoinHandle<()>>,
    shutdown_handle: Option<ShutdownHandle>,
) -> Option<JoinHandle<()>> {
    spawn_reaper_with_policy(
        child,
        actor,
        shutdown_handle,
        DEFAULT_QUIT_GRACE_WINDOW,
        None,
    )
}

#[cfg(any(unix, windows))]
fn spawn_reaper_with_policy(
    child: Option<SpawnedChild>,
    actor: Option<JoinHandle<()>>,
    shutdown_handle: Option<ShutdownHandle>,
    quit_grace: Duration,
    save_ticket: Option<SaveReaperTicket>,
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("retrobox-worker-reaper".to_owned())
        .spawn(move || {
            reap_child_and_tree_with_policy(child, actor, shutdown_handle, quit_grace, save_ticket)
        })
        .ok()
}

#[cfg(any(unix, windows, test))]
fn encode_ports(ports: &[ControllerInput; MAX_CONTROLLER_PORTS]) -> [u8; PORTS_WIRE_LEN] {
    let mut out = [0u8; PORTS_WIRE_LEN];
    for (i, port) in ports.iter().enumerate() {
        let off = i * PORT_WIRE_BYTES;
        out[off..off + 2].copy_from_slice(&port.buttons.to_le_bytes());
        out[off + 2..off + 4].copy_from_slice(&port.lx.to_le_bytes());
        out[off + 4..off + 6].copy_from_slice(&port.ly.to_le_bytes());
        out[off + 6..off + 8].copy_from_slice(&port.rx.to_le_bytes());
        out[off + 8..off + 10].copy_from_slice(&port.ry.to_le_bytes());
    }
    out
}

#[cfg(any(unix, windows, test))]
fn decode_ports(buf: &[u8]) -> [ControllerInput; MAX_CONTROLLER_PORTS] {
    let mut out = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
    for (i, port) in out.iter_mut().enumerate() {
        let off = i * PORT_WIRE_BYTES;
        if off + PORT_WIRE_BYTES > buf.len() {
            break;
        }
        port.buttons = u16::from_le_bytes([buf[off], buf[off + 1]]);
        port.lx = i16::from_le_bytes([buf[off + 2], buf[off + 3]]);
        port.ly = i16::from_le_bytes([buf[off + 4], buf[off + 5]]);
        port.rx = i16::from_le_bytes([buf[off + 6], buf[off + 7]]);
        port.ry = i16::from_le_bytes([buf[off + 8], buf[off + 9]]);
    }
    out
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

#[cfg(any(unix, windows, test))]
fn write_ipc_greeting(out: &mut impl Write) -> io::Result<()> {
    let mut buf = [0u8; 6];
    buf[..4].copy_from_slice(&IPC_PROTOCOL_MAGIC);
    buf[4..6].copy_from_slice(&IPC_PROTOCOL_VERSION.to_le_bytes());
    out.write_all(&buf)
}

#[cfg(any(unix, windows, test))]
fn read_ipc_greeting(input: &mut impl Read) -> io::Result<()> {
    let mut buf = [0u8; 6];
    input.read_exact(&mut buf).map_err(map_handshake_io_error)?;
    if buf[..4] != IPC_PROTOCOL_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid IPC protocol magic",
        ));
    }
    let ver = u16::from_le_bytes([buf[4], buf[5]]);
    if ver != IPC_PROTOCOL_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "incompatible IPC protocol version {ver} (expected {IPC_PROTOCOL_VERSION})"
            ),
        ));
    }
    Ok(())
}

#[cfg(any(unix, windows, test))]
fn receive_into(input: &mut impl Read, max: usize, out: &mut Vec<u8>) -> io::Result<()> {
    let len = number(input)? as usize;
    if len > max {
        return Err(invalid());
    }
    out.resize(len, 0);
    input.read_exact(out)
}

#[cfg(any(unix, windows))]
#[derive(Default)]
struct FrameScratch {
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
    s.read_exact(&mut hdr)?;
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
    if !matches!(msg, CtrlMsg::Quit | CtrlMsg::StepFrame { .. }) {
        ensure_read_timeout(s, &mut scratch.last_timeout, TRANSFER_TIMEOUT);
    }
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
            let res = send_frame_rpc_with_scratch(
                s,
                shm,
                &ports,
                point,
                WARMUP_FRAME_TIMEOUT,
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
        CtrlMsg::Save { reply } => {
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
            let res = (|| {
                s.write_all(&[OPTIONS_RESET])?;
                let payload = receive(s, LIMIT)?;
                let parsed = decode_options(&payload)?;
                if let Ok(mut guard) = state.cached_options.lock() {
                    *guard = parsed.clone();
                }
                Ok(parsed)
            })();
            let _ = reply.send(res);
        }
        CtrlMsg::SetDisc { index, reply } => {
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

#[cfg(any(unix, windows))]
fn actor_loop(
    raw_s: Stream,
    shm: Option<Arc<ShmMapping>>,
    state: Arc<RemoteState>,
    ctrl_rx: mpsc::Receiver<CtrlMsg>,
) {
    let mut s = BufferedStream::new(raw_s);
    let mut fps = if state.fps > 1.0 && state.fps < 1000.0 {
        state.fps
    } else {
        60.0
    };
    let mut rate = state.rate;
    let mut frame_time = Duration::from_secs_f64(1.0 / fps);
    let mut next_deadline = Instant::now();
    let mut scratch = FrameScratch::default();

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

        if let Err(err) = flush_key_events(&mut s, &state, &mut scratch.last_timeout) {
            if state.running.load(Ordering::Acquire) {
                *state.worker_lost.lock().unwrap() = Some(err.to_string());
            }
            return;
        }
        if let Err(err) = flush_sensors(&mut s, &state, &mut scratch.last_timeout) {
            if state.running.load(Ordering::Acquire) {
                *state.worker_lost.lock().unwrap() = Some(err.to_string());
            }
            return;
        }

        let tick_idx = state.ticks.fetch_add(1, Ordering::Relaxed) + 1;
        let pts_ns = ((tick_idx as f64) * (1_000_000_000.0 / fps)) as u64;
        let ports = *state.ports.lock().unwrap();
        let latched_tap = state.tap_point.swap(0, Ordering::AcqRel);
        let point = unpack_point(if latched_tap != 0 {
            latched_tap
        } else {
            state.point.load(Ordering::Relaxed)
        });
        let speed = state.speed.load(Ordering::Relaxed).clamp(1, 4);
        let timeout = if tick_idx <= 30 {
            WARMUP_FRAME_TIMEOUT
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
                if let Some(next_ft) =
                    apply_frame_reply_telemetry(&state, &reply, &mut fps, &mut rate)
                {
                    frame_time = next_ft;
                }
                if let Some((sid, w, h)) = reply.io_surface {
                    let seq = state.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    let mut q = state.frames.lock().unwrap();
                    q.push_back(SimFrame {
                        width: w,
                        height: h,
                        rgba: Arc::new(Vec::new()),
                        io_surface_id: sid,
                        io_surface_lease: reply.io_surface_lease,
                        aspect: reply.aspect,
                        audio: reply.audio,
                        sample_rate: rate,
                        frame_seq: seq,
                        pts_ns,
                        speed_multiplier: speed,
                    });
                    while q.len() > FRAME_QUEUE_CAPACITY {
                        q.pop_front();
                    }
                } else if let Some((rgba, w, h)) = reply.image {
                    let seq = state.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    let mut q = state.frames.lock().unwrap();
                    q.push_back(SimFrame {
                        width: w,
                        height: h,
                        rgba,
                        io_surface_id: 0,
                        io_surface_lease: None,
                        aspect: reply.aspect,
                        audio: reply.audio,
                        sample_rate: rate,
                        frame_seq: seq,
                        pts_ns,
                        speed_multiplier: speed,
                    });
                    while q.len() > FRAME_QUEUE_CAPACITY {
                        q.pop_front();
                    }
                } else if !reply.audio.is_empty() {
                    let seq = state.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    let mut q = state.frames.lock().unwrap();
                    q.push_back(SimFrame {
                        width: 0,
                        height: 0,
                        rgba: Arc::new(Vec::new()),
                        io_surface_id: 0,
                        io_surface_lease: None,
                        aspect: reply.aspect,
                        audio: reply.audio,
                        sample_rate: rate,
                        frame_seq: seq,
                        pts_ns,
                        speed_multiplier: speed,
                    });
                    while q.len() > FRAME_QUEUE_CAPACITY {
                        q.pop_front();
                    }
                }
                if reply.shutdown_requested {
                    return;
                }
            }
            Err(err) => {
                if state.running.load(Ordering::Acquire) {
                    *state.worker_lost.lock().unwrap() = Some(err.to_string());
                }
                return;
            }
        }

        // 精确节奏同步（结合音频时钟偏移并保证不累积迟滞；收窄自旋尾至 300µs 减少空转 CPU）
        next_deadline += compute_paced_frame_duration(
            frame_time,
            speed,
            state.pacing_offset_ns.load(Ordering::Relaxed),
        );
        let now = Instant::now();
        if next_deadline > now {
            let wait = next_deadline - now;
            let spin = Duration::from_micros(300);
            if wait > spin {
                thread::sleep(wait - spin);
            }
            while Instant::now() < next_deadline {
                std::hint::spin_loop();
            }
        } else {
            next_deadline = now;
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
    quit_grace: Duration,
    save_dir: Option<PathBuf>,
) -> io::Result<Remote> {
    let init_fps_milli = hs
        .fps
        .map(|f| (f * 1000.0).round() as u32)
        .unwrap_or(0);
    let state = Arc::new(RemoteState {
        rate: hs.rate,
        fps: hs.fps.unwrap_or(60.0),
        live_fps_milli: AtomicU32::new(init_fps_milli),
        running: AtomicBool::new(true),
        pump_enabled: AtomicBool::new(false),
        paused: AtomicBool::new(false),
        ports: Mutex::new([ControllerInput::default(); MAX_CONTROLLER_PORTS]),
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
        key_events: Mutex::new(VecDeque::new()),
        frame_seq: AtomicU64::new(0),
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
            let _ = wait_for_active_save_reapers(dir, Duration::from_secs(4));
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
        cmd.env(ENV_IPC_FD, "3");
        if shm_fd.is_some() {
            cmd.env(ENV_SHM_FD, "4");
        } else {
            cmd.env_remove(ENV_SHM_FD);
        }
        cmd.env(ENV_DISPLAY_OPTS, encode_display_opts(display));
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
            quit_grace_window_for_platform(platform),
            save_dir.map(Path::to_path_buf),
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
        use std::process::{Command, Stdio};
        let _profile = platforms::profile_for(platform).ok_or_else(invalid)?;
        if let Some(dir) = save_dir {
            let _ = wait_for_active_save_reapers(dir, Duration::from_secs(4));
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
            quit_grace_window_for_platform(platform),
            save_dir.map(Path::to_path_buf),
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
        self.state.paused.store(false, Ordering::Release);
        self.state.pump_enabled.store(true, Ordering::Release);
    }

    pub fn is_sim_active(&self) -> bool {
        self.state.pump_enabled.load(Ordering::Acquire)
    }

    pub fn set_paused(&self, paused: bool) {
        self.state.paused.store(paused, Ordering::Release);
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
            *guard = *ports;
        }
        let packed = pack_point(point);
        let prev = self.state.point.swap(packed, Ordering::Relaxed);
        if point.is_some_and(|p| p.pressed) && (prev & POINT_PRESSED_BIT) == 0 {
            self.state.tap_point.store(packed, Ordering::Release);
        }
    }

    pub fn set_speed(&self, speed: u32) {
        self.state.speed.store(speed.clamp(1, 4), Ordering::Relaxed);
    }

    pub fn push_key_event(&self, down: bool, key: &str) {
        if let Ok(mut q) = self.state.key_events.lock() {
            if q.len() < 64 {
                q.push_back((down, key.to_owned()));
            }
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

    pub fn worker_cpu_seconds(&self) -> f64 {
        self.state.worker_cpu_us.load(Ordering::Relaxed) as f64 / 1_000_000.0
    }

    pub fn take_worker_lost(&self) -> Option<String> {
        self.state.worker_lost.lock().ok()?.take()
    }

    pub fn disc_status(&self) -> Option<(u32, u32)> {
        unpack_disc(self.state.disc_status.load(Ordering::Relaxed))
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
        self.request(WARMUP_FRAME_TIMEOUT, |reply| CtrlMsg::StepFrame {
            ports,
            point,
            reply,
        })?
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.shutdown_async();
    }
}

fn current_hw_backend() -> u8 {
    if crate::libretro::hw_render_is_gl() {
        HW_BACKEND_GL
    } else if crate::libretro::hw_render_is_metal() {
        HW_BACKEND_METAL
    } else if crate::libretro::hw_render_requested() {
        HW_BACKEND_VULKAN
    } else {
        HW_BACKEND_SW
    }
}

#[cfg(unix)]
fn spawn_parent_watchdog() {
    let initial_ppid = unsafe { libc::getppid() };
    let _ = thread::Builder::new()
        .name("retrobox-parent-watch".to_owned())
        .spawn(move || loop {
            thread::sleep(Duration::from_millis(250));
            let now_ppid = unsafe { libc::getppid() };
            if now_ppid <= 1 || now_ppid != initial_ppid {
                exit_worker(0);
            }
        });
}

#[cfg(unix)]
pub fn worker() -> io::Result<()> {
    use std::os::fd::AsFd;
    spawn_parent_watchdog();
    let s = if let Ok(raw_str) = std::env::var(ENV_IPC_FD) {
        let fd = raw_str.trim().parse::<i32>().map_err(|_| invalid())?;
        if fd < 3 {
            return Err(invalid());
        }
        unsafe { Stream::from(OwnedFd::from_raw_fd(fd)) }
    } else {
        Stream::from(io::stdin().as_fd().try_clone_to_owned()?)
    };
    let shm = std::env::var(ENV_SHM_FD)
        .ok()
        .and_then(|v| v.trim().parse::<i32>().ok())
        .and_then(ShmMapping::from_raw);
    run_worker_session(s, shm)
}

#[cfg(windows)]
pub fn worker() -> io::Result<()> {
    win_backend::spawn_parent_watchdog();
    let pipe_name = std::env::var(win_backend::ENV_IPC_PIPE).map_err(|_| invalid())?;
    let s = Stream::connect(&pipe_name)?;
    let slot_bytes = std::env::var(win_backend::ENV_SHM_SLOT_BYTES)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= SHM_2D_SLOT_BYTES && *n <= SHM_SLOT_BYTES)
        .unwrap_or(SHM_SLOT_BYTES);
    let shm = std::env::var(win_backend::ENV_SHM_NAME)
        .ok()
        .and_then(|name| ShmMapping::open_named(&name, slot_bytes));
    run_worker_session(s, shm)
}

#[cfg(unix)]
struct WorkerDescendantGuard;

#[cfg(unix)]
impl Drop for WorkerDescendantGuard {
    fn drop(&mut self) {
        kill_worker_descendants();
    }
}

#[cfg(any(unix, windows))]
fn run_worker_session(mut s: Stream, mut shm: Option<ShmMapping>) -> io::Result<()> {
    #[cfg(unix)]
    let _descendant_guard = WorkerDescendantGuard;
    let mut shm_slot = 0usize;
    write_ipc_greeting(&mut s)?;

    let mut args = std::env::args_os().skip(2);
    let rom = args.next().ok_or_else(invalid)?;
    let bios_arg = args.next().ok_or_else(invalid)?;
    crate::libretro::set_system_directory(&bios_arg).map_err(io::Error::other)?;
    let save_arg = std::env::var_os(ENV_SAVE_DIR)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&bios_arg));
    crate::libretro::set_save_directory(save_arg).map_err(io::Error::other)?;
    let platform = args.next().ok_or_else(invalid)?;
    let platform = platform.to_string_lossy().into_owned();
    let profile = platforms::profile_for(&platform).ok_or_else(invalid)?;
    if cfg!(target_os = "macos")
        && profile.id == "3ds"
        && !crate::libretro::three_ds_vulkan_requested()
    {
        return Err(io::Error::other(
            "3DS 实验路径要求 Vulkan 后端；请移除 RETROBOX_3DS_BACKEND=opengl 后重试",
        ));
    }
    let display_opts = std::env::var(ENV_DISPLAY_OPTS)
        .map(|s| decode_display_opts(&s))
        .unwrap_or_default();
    let dev_core_dir = dev_core_dir();
    let ipc_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(s)));
    let hook_slot = std::sync::Arc::clone(&ipc_slot);
    crate::libretro::set_startup_progress_hook(Some(Box::new(move |step, pct, detail| {
        if let Ok(mut guard) = hook_slot.lock() {
            if let Some(stream) = guard.as_mut() {
                let clean = detail.replace('\n', " ");
                let msg = format!("{}{}:{}:{}", String::from_utf8_lossy(STARTUP_PROGRESS_PREFIX), step, pct, clean);
                let _ = send(stream, msg.as_bytes());
                let _ = stream.flush();
            }
        }
    })));
    let load_res = (|| -> io::Result<(
        std::mem::ManuallyDrop<crate::libretro::LibretroCore>,
        Option<Vec<u8>>,
        bool,
        bool,
    )> {
        let path = retrobox_domain::platform::resolve_core_path_in(profile, &dev_core_dir)
            .ok_or_else(|| {
                io::Error::other(retrobox_domain::platform::missing_core_message(
                    profile,
                    std::env::consts::OS,
                ))
            })?;
        crate::libretro::set_core_language_english(
            std::env::var("RETROBOX_LANG_EN").as_deref() == Ok("1"),
        );
        // 无论正常退出还是协议错误都不能走不安全的卸卡/析构路径。
        let mut core = std::mem::ManuallyDrop::new(
            unsafe { crate::libretro::LibretroCore::load(path, profile) }
                .map_err(io::Error::other)?,
        );
        unsafe { core.load_rom_with_display(rom, display_opts) }.map_err(io::Error::other)?;
        let _ = crate::libretro::set_internal_resolution(profile.id, display_opts.internal);
        let _ = crate::libretro::set_anisotropic_filtering(profile.id, display_opts.anisotropy);
        let supports_save = unsafe { core.supports_save_state() };
        let supports_sram = unsafe { core.has_sram() };
        let boot = if supports_save {
            unsafe { core.serialize_state() }
                .ok()
                .filter(|bytes| !bytes.is_empty())
        } else {
            None
        };
        Ok((core, boot, supports_save, supports_sram))
    })();
    crate::libretro::set_startup_progress_hook(None);
    let mut s = ipc_slot.lock().unwrap().take().unwrap();
    let (mut core, boot, supports_save, supports_sram) = match load_res {
        Ok(v) => v,
        Err(err) => {
            let mut payload = STARTUP_ERR_PREFIX.to_vec();
            payload.extend_from_slice(err.to_string().as_bytes());
            let _ = send(&mut s, &payload);
            let _ = s.flush();
            return Err(err);
        }
    };

    send(&mut s, core.identity.as_bytes())?;
    let rate = core
        .av_info()
        .map(|a| a.sample_rate)
        .filter(|r| *r >= 4000.)
        .unwrap_or(profile.fallback_sample_rate);
    s.write_all(&(rate as u32).to_le_bytes())?;
    let fps_milli = core
        .av_info()
        .map(|a| a.fps)
        .filter(|fps| *fps > 1.0 && *fps < 1000.0)
        .map(|fps| (fps * 1000.0).round() as u32)
        .unwrap_or(0);
    s.write_all(&fps_milli.to_le_bytes())?;
    let disc = crate::libretro::disc_status();
    let hw_backend = current_hw_backend();
    let caps_flags = (supports_save as u8) | ((supports_sram as u8) << 1);
    s.write_all(&[caps_flags, hw_backend, disc.is_some() as u8])?;
    if let Some((cur, total)) = disc {
        s.write_all(&cur.to_le_bytes())?;
        s.write_all(&total.to_le_bytes())?;
    }
    let init_opts = encode_options(&crate::libretro::core_option_entries());
    send(&mut s, &init_opts)?;
    let init_sensor_mask = crate::libretro::sensor_active_mask();
    let init_meta = encode_input_meta(
        init_sensor_mask,
        &crate::libretro::captured_input_descriptors(),
        &crate::libretro::captured_controller_info(),
    );
    send(&mut s, &init_meta)?;
    let _ = s.flush();

    let mut last_fps_milli = fps_milli;
    let mut last_rate_u32 = rate as u32;
    let mut last_extra_rumble = [(0u16, 0u16); MAX_CONTROLLER_PORTS - 1];
    let mut last_sensor_mask = init_sensor_mask;
    let mut telemetry_tick = 0u64;
    let mut cached_cpu_us = process_cpu_us();
    let mut reply_buf: Vec<u8> = Vec::with_capacity(8192);
    loop {
        let mut op = [0];
        if s.read(&mut op)? == 0 {
            return Ok(());
        }
        match op[0] {
            QUIT => {
                // 对依赖宿主退卡回调落盘缓冲存档的核心（如 Cemu mlc01 / Vita3K ux0），在退出前刷盘卸载；
                // `core` 仍保持 `ManuallyDrop` 以绕过可能导致进程崩溃的 C++ 静态析构。
                if matches!(profile.id, "wiiu" | "psv") {
                    unsafe { core.unload_rom(); }
                }
                drop(s);
                return Ok(());
            }
            SAVE => send(
                &mut s,
                &unsafe { core.serialize_state() }.unwrap_or_default(),
            )?,
            SRAM => send(
                &mut s,
                &unsafe { core.sram_snapshot() }.unwrap_or_default(),
            )?,
            RESTORE_SRAM => {
                let data = receive(&mut s, LIMIT)?;
                let ok = unsafe { core.restore_sram(&data) };
                s.write_all(&[ok as u8])?;
            }
            KEY_EVENT => {
                let mut down = [0u8; 1];
                s.read_exact(&mut down)?;
                let key = String::from_utf8(receive(&mut s, 256)?).unwrap_or_default();
                crate::libretro::send_keyboard_event(down[0] != 0, &key);
                s.write_all(&[1])?;
            }
            DISC_STATUS => {
                if let Some((cur, total)) = crate::libretro::disc_status() {
                    s.write_all(&[1])?;
                    s.write_all(&cur.to_le_bytes())?;
                    s.write_all(&total.to_le_bytes())?;
                } else {
                    s.write_all(&[0])?;
                }
            }
            DISC_SET => {
                let idx = number(&mut s)?;
                match crate::libretro::set_disc_index(idx) {
                    Ok(()) => {
                        let (cur, total) = crate::libretro::disc_status().unwrap_or((idx, idx + 1));
                        let mut payload = Vec::with_capacity(8);
                        payload.extend_from_slice(&cur.to_le_bytes());
                        payload.extend_from_slice(&total.to_le_bytes());
                        s.write_all(&[1])?;
                        send(&mut s, &payload)?;
                    }
                    Err(e) => {
                        s.write_all(&[0])?;
                        send(&mut s, e.as_bytes())?;
                    }
                }
            }
            OPTIONS_LIST => {
                let bytes = encode_options(&crate::libretro::core_option_entries());
                send(&mut s, &bytes)?;
            }
            OPTIONS_SET => {
                let key = String::from_utf8(receive(&mut s, 4096)?).map_err(|_| invalid())?;
                let val = String::from_utf8(receive(&mut s, 4096)?).map_err(|_| invalid())?;
                match crate::libretro::set_core_option(&key, &val) {
                    Ok(()) => {
                        let bytes = encode_options(&crate::libretro::core_option_entries());
                        s.write_all(&[1])?;
                        send(&mut s, &bytes)?;
                    }
                    Err(e) => {
                        s.write_all(&[0])?;
                        send(&mut s, e.as_bytes())?;
                    }
                }
            }
            OPTIONS_RESET => {
                crate::libretro::reset_core_options();
                let bytes = encode_options(&crate::libretro::core_option_entries());
                send(&mut s, &bytes)?;
            }
            LOAD | RESET => {
                let data;
                let state = if op[0] == LOAD {
                    data = receive(&mut s, LIMIT)?;
                    Some(data.as_slice())
                } else {
                    boot.as_deref()
                };
                let ok = state.is_some_and(|b| unsafe { core.unserialize_state(b) }.is_ok());
                s.write_all(&[ok as u8])?;
            }
            SET_CONTROLLER_DEVICE => {
                let mut raw = [0u8; 8];
                s.read_exact(&mut raw)?;
                let port = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                let dev = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
                let ok = core.set_controller_port_device(port, dev);
                s.write_all(&[ok as u8])?;
            }
            SENSORS_SET => {
                let mut raw = [0u8; MAX_CONTROLLER_PORTS * 6 * 4];
                s.read_exact(&mut raw)?;
                let mut sensors = [NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS];
                for (p_idx, port_chunk) in raw.chunks_exact(24).enumerate() {
                    for (c_idx, f_chunk) in port_chunk.chunks_exact(4).enumerate() {
                        sensors[p_idx][c_idx] = f32::from_le_bytes([
                            f_chunk[0], f_chunk[1], f_chunk[2], f_chunk[3],
                        ]);
                    }
                }
                core.set_sensors(&sensors);
                s.write_all(&[1])?;
            }
            FRAME => {
                let mut b = [0u8; 6 + PORTS_WIRE_LEN];
                s.read_exact(&mut b)?;
                let _port_count = b[0];
                let ptr_flag = b[1];
                let px = i16::from_le_bytes([b[2], b[3]]);
                let py = i16::from_le_bytes([b[4], b[5]]);
                let ports = decode_ports(&b[6..]);
                core.set_inputs(&ports);
                core.set_pointer((ptr_flag != 0).then(|| PointerInput {
                    x: px,
                    y: py,
                    pressed: ptr_flag == 1,
                }));
                let (worker_frame, audio) = unsafe {
                    core.run_frame_into_shm(|need| {
                        shm.as_mut().and_then(|m| m.slot_mut(shm_slot, need))
                    })
                };
                let base_aspect = core.av_info().map_or(0., |info| info.aspect_ratio);
                let aspect_for_rot = |rot: u32| -> f32 {
                    if rot % 2 == 1 && base_aspect > 0. {
                        1. / base_aspect
                    } else {
                        base_aspect
                    }
                };
                let (used_slot, w, h, aspect, io_surface_id, inline_rgba) = match worker_frame {
                    crate::libretro::WorkerFrame::DirectShm {
                        width,
                        height,
                        rotation,
                    } => {
                        let used = shm_slot as u8;
                        shm_slot = (shm_slot + 1) % SHM_SLOTS;
                        (used, width, height, aspect_for_rot(rotation), 0u32, Vec::new())
                    }
                    crate::libretro::WorkerFrame::Duped {
                        width,
                        height,
                        rotation,
                    } => (
                        SHM_SLOT_DUPED,
                        width,
                        height,
                        aspect_for_rot(rotation),
                        0u32,
                        Vec::new(),
                    ),
                    crate::libretro::WorkerFrame::IoSurface {
                        id,
                        width,
                        height,
                        rotation,
                    } => (
                        SHM_SLOT_IOSURFACE_ID,
                        width,
                        height,
                        aspect_for_rot(rotation),
                        id,
                        Vec::new(),
                    ),
                    crate::libretro::WorkerFrame::Rgba {
                        pixels,
                        width,
                        height,
                        rotation,
                    } => {
                        let asp = aspect_for_rot(rotation);
                        if !pixels.is_empty() {
                            if let Some(m) = shm.as_mut() {
                                if m.write_slot(shm_slot, &pixels) {
                                    let used = shm_slot as u8;
                                    shm_slot = (shm_slot + 1) % SHM_SLOTS;
                                    (used, width, height, asp, 0u32, Vec::new())
                                } else {
                                    (u8::MAX, width, height, asp, 0u32, pixels)
                                }
                            } else {
                                (u8::MAX, width, height, asp, 0u32, pixels)
                            }
                        } else {
                            (u8::MAX, 0, 0, 0.0, 0u32, Vec::new())
                        }
                    }
                    crate::libretro::WorkerFrame::Empty => {
                        (u8::MAX, 0, 0, 0.0, 0u32, Vec::new())
                    }
                };
                let disc_now = crate::libretro::disc_status();
                let live_av = core.av_info();
                let cur_fps_milli = live_av
                    .map(|a| a.fps)
                    .filter(|f| *f > 1.0 && *f < 1000.0)
                    .map(|f| (f * 1000.0).round() as u32)
                    .unwrap_or(last_fps_milli);
                let cur_rate_u32 = live_av
                    .map(|a| a.sample_rate)
                    .filter(|r| *r >= 4000.0)
                    .map(|r| r.round() as u32)
                    .unwrap_or(last_rate_u32);
                let av_changed = cur_fps_milli != last_fps_milli || cur_rate_u32 != last_rate_u32;
                if av_changed {
                    last_fps_milli = cur_fps_milli;
                    last_rate_u32 = cur_rate_u32;
                }
                let lost = crate::libretro::core_lost();
                let shutdown = crate::libretro::core_shutdown_requested();
                let core_msg = crate::libretro::take_core_message()
                    .filter(|m| m.level >= 2 || lost || shutdown)
                    .map(|m| m.text);
                let all_rumbles = crate::libretro::port_rumble_states();
                let (rumble_strong, rumble_weak) = all_rumbles[0];
                let extra_now: [(u16, u16); MAX_CONTROLLER_PORTS - 1] =
                    [all_rumbles[1], all_rumbles[2], all_rumbles[3]];
                let extra_changed = extra_now != last_extra_rumble
                    || extra_now.iter().any(|&(st, wk)| st != 0 || wk != 0);
                last_extra_rumble = extra_now;
                let cur_sensor_mask = crate::libretro::sensor_active_mask();
                let sensor_changed = cur_sensor_mask != last_sensor_mask;
                last_sensor_mask = cur_sensor_mask;

                let status_flags = (u8::from(lost) * FRAME_STATUS_CORE_LOST)
                    | (u8::from(shutdown) * FRAME_STATUS_SHUTDOWN)
                    | (u8::from(core_msg.is_some()) * FRAME_STATUS_MESSAGE)
                    | (u8::from(av_changed) * FRAME_STATUS_AV_UPDATE)
                    | (u8::from(extra_changed) * FRAME_STATUS_MULTI_RUMBLE)
                    | (u8::from(sensor_changed) * FRAME_STATUS_SENSORS);
                let backend = current_hw_backend();
                if telemetry_tick == 0 || telemetry_tick % 15 == 0 {
                    cached_cpu_us = process_cpu_us();
                }
                telemetry_tick = telemetry_tick.wrapping_add(1);
                let cpu_us = cached_cpu_us;

                // 合并整帧响应至单块连续缓冲，一次 write_all 系统调用发完（原需 4-6 次）。
                reply_buf.clear();
                let mut hdr = [0u8; 36];
                hdr[0] = used_slot;
                hdr[1] = status_flags;
                hdr[2] = backend;
                hdr[3] = disc_now.is_some() as u8;
                hdr[4..8].copy_from_slice(&w.to_le_bytes());
                hdr[8..12].copy_from_slice(&h.to_le_bytes());
                hdr[12..16].copy_from_slice(&aspect.to_bits().to_le_bytes());
                hdr[16..24].copy_from_slice(&cpu_us.to_le_bytes());
                hdr[24..26].copy_from_slice(&rumble_strong.to_le_bytes());
                hdr[26..28].copy_from_slice(&rumble_weak.to_le_bytes());
                let hdr_len = if let Some((cur, total)) = disc_now {
                    hdr[28..32].copy_from_slice(&cur.to_le_bytes());
                    hdr[32..36].copy_from_slice(&total.to_le_bytes());
                    36
                } else {
                    28
                };
                reply_buf.extend_from_slice(&hdr[..hdr_len]);
                if io_surface_id != 0 {
                    reply_buf.extend_from_slice(&io_surface_id.to_le_bytes());
                } else if !inline_rgba.is_empty() && used_slot == u8::MAX {
                    reply_buf.extend_from_slice(&inline_rgba);
                }
                let audio_byte_len = audio.samples.len() * 2;
                if audio_byte_len > LIMIT {
                    return Err(invalid());
                }
                reply_buf.extend_from_slice(&(audio_byte_len as u32).to_le_bytes());
                extend_i16_le_bytes(&mut reply_buf, &audio.samples);
                if let Some(msg_text) = core_msg {
                    let mb = msg_text.as_bytes();
                    if mb.len() > LIMIT {
                        return Err(invalid());
                    }
                    reply_buf.extend_from_slice(&(mb.len() as u32).to_le_bytes());
                    reply_buf.extend_from_slice(mb);
                }
                if av_changed {
                    reply_buf.extend_from_slice(&cur_fps_milli.to_le_bytes());
                    reply_buf.extend_from_slice(&cur_rate_u32.to_le_bytes());
                }
                if extra_changed {
                    for &(st, wk) in &extra_now {
                        reply_buf.extend_from_slice(&st.to_le_bytes());
                        reply_buf.extend_from_slice(&wk.to_le_bytes());
                    }
                }
                if sensor_changed {
                    reply_buf.push(cur_sensor_mask);
                }
                s.write_all(&reply_buf)?;
            }
            _ => return Err(invalid()),
        }
    }
}

#[cfg(not(any(unix, windows)))]
pub fn worker() -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_startup_error_and_eof_are_readable() {
        let mut msg = STARTUP_ERR_PREFIX.to_vec();
        msg.extend_from_slice("缺少 NES 核心".as_bytes());
        let err = decode_handshake_identity(msg).unwrap_err();
        assert_eq!(err.to_string(), "缺少 NES 核心");

        assert_eq!(
            decode_handshake_identity(b"FCEUmm 1.0".to_vec()).unwrap(),
            "FCEUmm 1.0"
        );

        let eof = map_handshake_io_error(io::Error::from(io::ErrorKind::UnexpectedEof));
        assert!(!eof.to_string().contains("failed to fill whole buffer"));
        assert!(eof.to_string().contains("Worker exited"));
    }

    #[test]
    fn isolated_worker_routing_covers_all_desktop_platforms_with_override() {
        let expected_default = cfg!(any(
            target_os = "macos",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "windows"
        ));
        for profile in platforms::PROFILES {
            assert_eq!(uses_isolated_worker_with_override(profile.id, None), expected_default);
        }
        assert_eq!(
            uses_isolated_worker_with_override("nds", Some("1")),
            expected_default
        );
        assert_eq!(
            uses_isolated_worker_with_override("dreamcast", Some("1")),
            expected_default
        );
        assert_eq!(
            uses_isolated_worker_with_override("3ds", Some("1")),
            expected_default
        );
        assert!(!uses_isolated_worker_with_override("nes", Some("1")));
        assert!(!uses_isolated_worker_with_override("psp", Some("1")));
        assert!(!uses_isolated_worker_with_override("ps1", Some("1")));
        assert!(!uses_isolated_worker_with_override("", None));
    }

    #[test]
    fn linux_dev_shm_budget_selects_full_compact_or_inline_fallback() {
        assert_eq!(select_shm_slot_bytes(None), Some(SHM_SLOT_BYTES));
        assert_eq!(
            select_shm_slot_bytes(Some(128 * 1024 * 1024)),
            Some(SHM_SLOT_BYTES)
        );
        // 容器默认 /dev/shm = 64 MiB：应优雅降级至双 16 MiB（1440p），不崩溃。
        assert_eq!(
            select_shm_slot_bytes(Some(64 * 1024 * 1024)),
            Some(SHM_COMPACT_SLOT_BYTES)
        );
        // 极端受限容器（< 36 MiB）：自动回退管道内联。
        assert_eq!(select_shm_slot_bytes(Some(24 * 1024 * 1024)), None);
    }

    #[test]
    fn ipc_options_encode_decode_roundtrip() {
        let input = vec![CoreOptionEntry {
            key: "melonds_screen_layout".into(),
            desc: "Screen Layout".into(),
            desc_zh: "双屏排列布局".into(),
            info: "Choose DS screen layout".into(),
            info_zh: "切换上下或左右双屏".into(),
            values: vec![
                ("Top/Bottom".into(), "Top/Bottom".into()),
                ("Hybrid Top".into(), "Hybrid Top".into()),
            ],
            values_zh: vec!["上下排列".into(), "大屏主上 + 混合小屏".into()],
            default_value: "Top/Bottom".into(),
            current_value: "Hybrid Top".into(),
        }];
        let bytes = encode_options(&input);
        let decoded = decode_options(&bytes).unwrap();
        assert_eq!(decoded, input);
    }

    #[test]
    fn display_opts_roundtrip_and_clamping() {
        let raw = encode_display_opts(DisplayOptions {
            internal: 4,
            anisotropy: 3,
            upscale: 2,
            msaa: 1,
            ..Default::default()
        });
        let parsed = decode_display_opts(&raw);
        assert_eq!((parsed.internal, parsed.anisotropy, parsed.upscale, parsed.msaa), (4, 3, 2, 1));
        let clamped = decode_display_opts("99,99,99,99");
        assert_eq!((clamped.internal, clamped.anisotropy, clamped.upscale, clamped.msaa), (8, 4, 4, 3));
    }

    #[test]
    fn sidecar_vulkan_library_prefers_bundled_resources_and_dev_fallback() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrobox-mvk-test-{stamp}"));
        let macos = root.join("RetroBox.app/Contents/MacOS");
        let resources = root.join("RetroBox.app/Contents/Resources");
        let dev_dir = root.join("platforms/macos");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::create_dir_all(&resources).unwrap();
        std::fs::create_dir_all(&dev_dir).unwrap();

        let exe = macos.join("retrobox");
        std::fs::write(&exe, b"").unwrap();
        std::fs::write(dev_dir.join("libMoltenVK.dylib"), b"dev").unwrap();

        let three_ds = platforms::profile_for("3ds").unwrap();
        assert_eq!(
            resolve_sidecar_vulkan_library_in(&exe, three_ds, &dev_dir).as_deref(),
            Some(dev_dir.join("libMoltenVK.dylib").as_path())
        );

        let dc = platforms::profile_for("dreamcast").unwrap();
        std::fs::write(resources.join(dc.default_core_filename()), b"dc").unwrap();
        std::fs::write(resources.join("libMoltenVK.dylib"), b"res").unwrap();
        assert_eq!(
            resolve_sidecar_vulkan_library_in(&exe, dc, &dev_dir).as_deref(),
            Some(resources.join("libMoltenVK.dylib").as_path())
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bundled_jre_lookup_covers_windows_linux_and_macos_layouts() {
        let root = std::env::temp_dir().join(format!(
            "retrobox-jre-lookup-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let win_bin = root.join("win/jre/bin");
        std::fs::create_dir_all(&win_bin).unwrap();
        let win_exe = root.join("win/retrobox.exe");
        std::fs::write(&win_exe, b"").unwrap();
        std::fs::write(win_bin.join("javaw.exe"), b"").unwrap();
        assert_eq!(resolve_bundled_jre_dir_in(&win_exe), Some(root.join("win/jre")));

        let linux_jre = root.join("appdir/usr/lib/retrobox/jre/bin");
        let linux_bin = root.join("appdir/usr/bin");
        std::fs::create_dir_all(&linux_jre).unwrap();
        std::fs::create_dir_all(&linux_bin).unwrap();
        let linux_exe = linux_bin.join("retrobox");
        std::fs::write(&linux_exe, b"").unwrap();
        std::fs::write(linux_jre.join("java"), b"").unwrap();
        assert_eq!(
            resolve_bundled_jre_dir_in(&linux_exe),
            Some(linux_bin.join("../lib/retrobox/jre"))
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn shm_mapping_roundtrip_and_nonblocking_actor_shutdown_while_worker_hangs() {
        let mut shm = ShmMapping::create().expect("posix shm_open available");
        let payload = vec![42u8; 4096];
        assert!(shm.write_slot(0, &payload));
        assert_eq!(shm.read_slot(0, payload.len()).unwrap(), payload);

        // 模拟子端读取彻底卡死（永不回包），验证 shutdown_async() + socket shutdown
        // 在毫秒级解除阻塞并立即释放句柄，绝不拖死 UI 或后台队列。
        let (s_parent, s_child) = Stream::pair().unwrap();
        let state = Arc::new(RemoteState {
            rate: 44100.0,
            fps: 60.0,
            live_fps_milli: AtomicU32::new(60_000),
            running: AtomicBool::new(true),
            pump_enabled: AtomicBool::new(true),
            paused: AtomicBool::new(false),
            ports: Mutex::new([ControllerInput::default(); MAX_CONTROLLER_PORTS]),
            point: AtomicU64::new(0),
            tap_point: AtomicU64::new(0),
            speed: AtomicU32::new(1),
            ticks: AtomicU64::new(0),
            core_lost: AtomicBool::new(false),
            worker_cpu_us: AtomicU64::new(0),
            hw_backend: AtomicU8::new(0),
            disc_status: AtomicU64::new(0),
            rumble: AtomicU32::new(0),
            port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
            sensor_active_mask: AtomicU8::new(0),
            sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
            sensors_dirty: AtomicBool::new(false),
            pacing_offset_ns: AtomicI64::new(0),
            worker_lost: Mutex::new(None),
            cached_options: Mutex::new(Vec::new()),
            input_descriptors: Mutex::new(Vec::new()),
            controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
            frames: Mutex::new(VecDeque::new()),
            key_events: Mutex::new(VecDeque::new()),
            frame_seq: AtomicU64::new(0),
        });
        let (ctrl_tx, ctrl_rx) = mpsc::channel();
        let shutdown_fd = s_parent.try_clone().ok();
        let actor_state = Arc::clone(&state);
        let actor = thread::spawn(move || actor_loop(s_parent, None, actor_state, ctrl_rx));

        // 等 actor 发出第一帧请求并阻塞在 socket read 上
        thread::sleep(Duration::from_millis(20));
        let remote = Remote {
            identity: "hung-test".into(),
            rate: 44100.0,
            fps: Some(60.0),
            supports_save_state: false,
            supports_sram: false,
            state,
            ctrl_tx,
            shutdown_fd: Mutex::new(shutdown_fd),
            actor: Mutex::new(Some(actor)),
            child: Mutex::new(None),
            reaper: Mutex::new(None),
            quit_grace: DEFAULT_QUIT_GRACE_WINDOW,
            save_dir: None,
            _shm: None,
        };
        let t0 = Instant::now();
        remote.shutdown_async();
        assert!(
            t0.elapsed() < Duration::from_millis(50),
            "shutdown_async blocked for {:?}",
            t0.elapsed()
        );
        drop(s_child);
    }

    #[cfg(unix)]
    #[test]
    fn reaper_kills_and_reaps_stuck_child_process_without_zombie() {
        use std::os::unix::process::CommandExt;
        use std::process::Command;
        let mut cmd = Command::new("/bin/sleep");
        cmd.arg("30");
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }
        let child = cmd.spawn().expect("spawn sleep child");
        let pid = child.id() as libc::pid_t;
        spawn_reaper(Some(SpawnedChild { child }), None);
        // reaper 会在 120ms 优雅窗口后发 kill(-pgid, SIGKILL) 并 wait() 回收，绝不遗留僵尸进程。
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut reaped = false;
        while Instant::now() < deadline {
            let alive = unsafe { libc::kill(pid, 0) == 0 };
            if !alive {
                reaped = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(reaped, "stuck child process {pid} was not killed and reaped");
    }

    #[cfg(unix)]
    #[test]
    fn reaper_kills_worker_grandchild_even_when_worker_exits_cleanly() {
        use std::io::Read as _;
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "sleep 30 </dev/null >/dev/null 2>&1 & echo $! >&2; exit 0",
        ]);
        cmd.stderr(Stdio::piped());
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }
        let mut child = cmd.spawn().expect("spawn sh worker");
        let mut err_out = String::new();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err_out)
            .expect("read grandchild pid");
        let grandchild: libc::pid_t = err_out.trim().parse().expect("parse grandchild pid");
        assert!(grandchild > 1);
        assert_eq!(
            unsafe { libc::kill(grandchild, 0) },
            0,
            "grandchild {grandchild} should still be alive before reap"
        );

        reap_child_and_tree(Some(SpawnedChild { child }), None);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut dead = false;
        while Instant::now() < deadline {
            if unsafe { libc::kill(grandchild, 0) != 0 } {
                dead = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            dead,
            "grandchild {grandchild} survived cleanly-exited worker shutdown"
        );
    }

    #[cfg(unix)]
    #[test]
    fn worker_self_cleanup_kills_direct_children_before_exit() {
        use std::io::Read as _;
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 30 </dev/null >/dev/null 2>&1 & echo $!; sleep 30"]);
        cmd.stdout(Stdio::piped());
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }
        let mut child = cmd.spawn().expect("spawn helper");
        let mut line = [0u8; 32];
        let n = child.stdout.take().unwrap().read(&mut line).expect("read pid");
        let grandchild: libc::pid_t = std::str::from_utf8(&line[..n])
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // 验证 kill_worker_descendants 逻辑的等价进程树枚举（基于当前进程自身子孙集合）。
        let my_pid = unsafe { libc::getpid() };
        let my_pgid = unsafe { libc::getpgrp() };
        let direct_children = collect_unix_worker_descendants(my_pid, my_pgid);
        let worker_pid = child.id() as libc::pid_t;
        assert!(
            direct_children.contains(&worker_pid) && direct_children.contains(&grandchild),
            "expected worker {worker_pid} and grandchild {grandchild} in {direct_children:?}"
        );
        // 用 worker 进程组做最终清理，确认 grandchild 也同步消失。
        kill_process_tree(worker_pid as u32);
        let _ = child.wait();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut dead = false;
        while Instant::now() < deadline {
            if unsafe { libc::kill(grandchild, 0) != 0 } {
                dead = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(dead, "grandchild {grandchild} was not cleaned up");
    }

    #[test]
    fn remote_try_frame_drains_in_strict_fifo_order() {
        let state = Arc::new(RemoteState {
            rate: 44100.0,
            fps: 60.0,
            live_fps_milli: AtomicU32::new(60_000),
            running: AtomicBool::new(false),
            pump_enabled: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            ports: Mutex::new([ControllerInput::default(); MAX_CONTROLLER_PORTS]),
            point: AtomicU64::new(0),
            tap_point: AtomicU64::new(0),
            speed: AtomicU32::new(1),
            ticks: AtomicU64::new(0),
            core_lost: AtomicBool::new(false),
            worker_cpu_us: AtomicU64::new(0),
            hw_backend: AtomicU8::new(0),
            disc_status: AtomicU64::new(0),
            rumble: AtomicU32::new(0),
            port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
            sensor_active_mask: AtomicU8::new(0),
            sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
            sensors_dirty: AtomicBool::new(false),
            pacing_offset_ns: AtomicI64::new(0),
            worker_lost: Mutex::new(None),
            cached_options: Mutex::new(Vec::new()),
            input_descriptors: Mutex::new(Vec::new()),
            controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
            frames: Mutex::new(VecDeque::new()),
            key_events: Mutex::new(VecDeque::new()),
            frame_seq: AtomicU64::new(0),
        });
        {
            let mut q = state.frames.lock().unwrap();
            for seq in 1..=3u64 {
                q.push_back(SimFrame {
                    width: 1,
                    height: 1,
                    rgba: Arc::new(vec![seq as u8; 4]),
                    io_surface_id: 0,
                    io_surface_lease: None,
                    aspect: 1.0,
                    audio: Vec::new(),
                    sample_rate: 44100.0,
                    frame_seq: seq,
                    pts_ns: seq * 16_666_667,
                    speed_multiplier: 1,
                });
            }
        }
        let (ctrl_tx, _ctrl_rx) = mpsc::channel();
        let remote = Remote {
            identity: "fifo-test".into(),
            rate: 44100.0,
            fps: Some(60.0),
            supports_save_state: false,
            supports_sram: false,
            state,
            ctrl_tx,
            shutdown_fd: Mutex::new(None),
            actor: Mutex::new(None),
            child: Mutex::new(None),
            reaper: Mutex::new(None),
            quit_grace: DEFAULT_QUIT_GRACE_WINDOW,
            save_dir: None,
            #[cfg(any(unix, windows))]
            _shm: None,
        };
        assert_eq!(remote.try_frame().unwrap().frame_seq, 1);
        assert_eq!(remote.try_frame().unwrap().frame_seq, 2);
        assert_eq!(remote.try_frame().unwrap().frame_seq, 3);
        assert!(remote.try_frame().is_none());
    }

    #[test]
    fn frame_ports_wire_encoding_roundtrips_all_four_ports_and_sticks() {
        let ports = [
            ControllerInput {
                buttons: 0xA55A,
                lx: 12_000,
                ly: -32_767,
                rx: -4_567,
                ry: 32_767,
            },
            ControllerInput {
                buttons: 1 << 3,
                lx: -100,
                ly: 200,
                rx: 300,
                ry: -400,
            },
            ControllerInput {
                buttons: 0x00FF,
                lx: 0,
                ly: 0,
                rx: 15_000,
                ry: -15_000,
            },
            ControllerInput {
                buttons: 0x8001,
                lx: -32_000,
                ly: 31_000,
                rx: 1,
                ry: -1,
            },
        ];
        let encoded = encode_ports(&ports);
        let decoded = decode_ports(&encoded);
        assert_eq!(decoded, ports);
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipe_shm_and_nonblocking_shutdown_roundtrip() {
        let (mut shm, shm_name) =
            win_backend::ShmMapping::create_named(SHM_SLOT_BYTES).expect("win file mapping");
        let reopened =
            win_backend::ShmMapping::open_named(&shm_name, SHM_SLOT_BYTES).expect("reopen mapping");
        let payload = vec![0x5Au8; 4096];
        assert!(shm.write_slot(1, &payload));
        assert_eq!(reopened.read_slot(1, payload.len()).unwrap(), payload);

        let job = win_backend::WinJob::create().expect("win job object");
        let accept = win_backend::PendingPipeAccept::bind().expect("named pipe");
        let client_name = accept.pipe_name().to_owned();
        let client_thread = thread::spawn(move || {
            let mut pipe = Stream::connect(&client_name).expect("connect pipe");
            // 故意挂起读取模拟卡死核心，直到父端 CancelIoEx/Disconnect。
            let mut buf = [0u8; 8];
            let _ = pipe.read(&mut buf);
        });
        let current = std::process::Command::new("cmd")
            .args(["/C", "ping -n 30 127.0.0.1 >nul"])
            .spawn();
        if let Ok(child) = current {
            let _ = job.assign(&child);
            let parent = accept
                .accept(&child, Duration::from_secs(3))
                .expect("accept pipe");
            let shutdown_fd = Some(parent.shutdown_handle());
            let state = Arc::new(RemoteState {
                rate: 44100.0,
                fps: 60.0,
                live_fps_milli: AtomicU32::new(60_000),
                running: AtomicBool::new(true),
                pump_enabled: AtomicBool::new(true),
                paused: AtomicBool::new(false),
                ports: Mutex::new([ControllerInput::default(); MAX_CONTROLLER_PORTS]),
                point: AtomicU64::new(0),
                tap_point: AtomicU64::new(0),
                speed: AtomicU32::new(1),
                ticks: AtomicU64::new(0),
                core_lost: AtomicBool::new(false),
                worker_cpu_us: AtomicU64::new(0),
                hw_backend: AtomicU8::new(0),
                disc_status: AtomicU64::new(0),
                rumble: AtomicU32::new(0),
                port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
                sensor_active_mask: AtomicU8::new(0),
                sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
                sensors_dirty: AtomicBool::new(false),
                pacing_offset_ns: AtomicI64::new(0),
                worker_lost: Mutex::new(None),
                cached_options: Mutex::new(Vec::new()),
                input_descriptors: Mutex::new(Vec::new()),
                controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
                frames: Mutex::new(VecDeque::new()),
                key_events: Mutex::new(VecDeque::new()),
                frame_seq: AtomicU64::new(0),
            });
            let (ctrl_tx, ctrl_rx) = mpsc::channel();
            let actor_state = Arc::clone(&state);
            let actor = thread::spawn(move || actor_loop(parent, None, actor_state, ctrl_rx));
            thread::sleep(Duration::from_millis(20));
            let remote = Remote {
                identity: "win-hung-test".into(),
                rate: 44100.0,
                fps: Some(60.0),
                supports_save_state: false,
                supports_sram: false,
                state,
                ctrl_tx,
                shutdown_fd: Mutex::new(shutdown_fd),
                actor: Mutex::new(Some(actor)),
                child: Mutex::new(Some(SpawnedChild {
                    child,
                    job: Some(job),
                })),
                reaper: Mutex::new(None),
                quit_grace: DEFAULT_QUIT_GRACE_WINDOW,
                save_dir: None,
                _shm: None,
            };
            let t0 = Instant::now();
            remote.shutdown_async();
            assert!(t0.elapsed() < Duration::from_millis(80));
        }
        let _ = client_thread.join();
    }

    #[cfg(unix)]
    #[test]
    fn frame_rpc_decodes_zero_copy_iosurface_id_without_pixel_payload() {
        let (parent_sock, mut child_sock) =
            std::os::unix::net::UnixStream::pair().expect("unix stream pair");
        let server = thread::spawn(move || {
            let mut req = [0u8; 7 + PORTS_WIRE_LEN];
            child_sock.read_exact(&mut req).expect("read request");
            assert_eq!(req[0], FRAME);
            let mut hdr = Vec::with_capacity(32);
            hdr.push(SHM_SLOT_IOSURFACE_ID);
            hdr.push(0); // status_flags
            hdr.push(HW_BACKEND_METAL);
            hdr.push(0); // has_disc
            hdr.extend_from_slice(&1280u32.to_le_bytes());
            hdr.extend_from_slice(&720u32.to_le_bytes());
            hdr.extend_from_slice(&(16.0f32 / 9.0f32).to_bits().to_le_bytes());
            hdr.extend_from_slice(&123u64.to_le_bytes());
            hdr.extend_from_slice(&0u16.to_le_bytes());
            hdr.extend_from_slice(&0u16.to_le_bytes());
            child_sock.write_all(&hdr).expect("write hdr");
            child_sock
                .write_all(&0xDEAD_BEEFu32.to_le_bytes())
                .expect("write surface id");
            let audio_samples = [12i16, -34i16, 56, -78];
            let audio_bytes: Vec<u8> = audio_samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            send(&mut child_sock, &audio_bytes).expect("write audio");
        });

        let ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
        let mut parent_sock = BufferedStream::new(parent_sock);
        let reply = send_frame_rpc(
            &mut parent_sock,
            None,
            &ports,
            None,
            Duration::from_secs(2),
        )
        .expect("rpc reply");
        server.join().unwrap();

        assert!(reply.image.is_none());
        assert_eq!(reply.io_surface, Some((0xDEAD_BEEF, 1280, 720)));
        assert_eq!(reply.hw_backend, HW_BACKEND_METAL);
        assert_eq!(reply.audio, vec![12, -34, 56, -78]);
    }

    #[cfg(unix)]
    #[test]
    fn frame_rpc_decodes_av_update_dynamic_fps_and_sample_rate() {
        let (parent_sock, mut child_sock) =
            std::os::unix::net::UnixStream::pair().expect("unix stream pair");
        let server = thread::spawn(move || {
            let mut req = [0u8; 7 + PORTS_WIRE_LEN];
            child_sock.read_exact(&mut req).expect("read request");
            assert_eq!(req[0], FRAME);
            let mut hdr = Vec::with_capacity(28);
            hdr.push(u8::MAX); // shm_slot
            hdr.push(FRAME_STATUS_AV_UPDATE);
            hdr.push(0); // hw_backend
            hdr.push(0); // has_disc
            hdr.extend_from_slice(&0u32.to_le_bytes()); // w
            hdr.extend_from_slice(&0u32.to_le_bytes()); // h
            hdr.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
            hdr.extend_from_slice(&0u64.to_le_bytes());
            hdr.extend_from_slice(&0u16.to_le_bytes());
            hdr.extend_from_slice(&0u16.to_le_bytes());
            child_sock.write_all(&hdr).expect("write hdr");
            send(&mut child_sock, &[]).expect("write empty audio");
            child_sock
                .write_all(&59_940u32.to_le_bytes())
                .expect("write fps");
            child_sock
                .write_all(&44_100u32.to_le_bytes())
                .expect("write rate");
        });

        let ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
        let mut parent_sock = BufferedStream::new(parent_sock);
        let reply = send_frame_rpc(
            &mut parent_sock,
            None,
            &ports,
            None,
            Duration::from_secs(2),
        )
        .expect("rpc reply");
        server.join().unwrap();

        assert_eq!(reply.av_update, Some((Some(59.94), Some(44_100.0))));
    }

    #[test]
    fn shm_slot_bytes_splits_2d_and_3d_profiles_and_degrades_gracefully() {
        assert_eq!(shm_slot_bytes_for_platform("nes"), SHM_2D_SLOT_BYTES);
        assert_eq!(shm_slot_bytes_for_platform("snes"), SHM_2D_SLOT_BYTES);
        assert_eq!(shm_slot_bytes_for_platform("gba"), SHM_2D_SLOT_BYTES);
        assert_eq!(shm_slot_bytes_for_platform("wiiu"), SHM_SLOT_BYTES);
        assert_eq!(shm_slot_bytes_for_platform("psv"), SHM_SLOT_BYTES);
        assert_eq!(shm_slot_bytes_for_platform("3ds"), SHM_SLOT_BYTES);
        assert_eq!(shm_slot_bytes_for_platform("nds"), SHM_SLOT_BYTES);

        assert_eq!(
            select_shm_slot_bytes_for_platform(Some(16 * 1024 * 1024), "nes"),
            Some(SHM_2D_SLOT_BYTES)
        );
        assert_eq!(
            select_shm_slot_bytes_for_platform(Some(16 * 1024 * 1024), "wiiu"),
            None
        );
        assert_eq!(
            select_shm_slot_bytes_for_platform(Some(64 * 1024 * 1024), "wiiu"),
            Some(SHM_COMPACT_SLOT_BYTES)
        );
    }

    #[test]
    fn ipc_greeting_accepts_v1_and_rejects_bad_magic_or_version() {
        let mut ok_wire = Vec::new();
        write_ipc_greeting(&mut ok_wire).unwrap();
        assert_eq!(&ok_wire[..4], b"RBIP");
        assert!(read_ipc_greeting(&mut io::Cursor::new(ok_wire)).is_ok());

        let bad_magic = b"XXXX\x01\x00".to_vec();
        let err_magic = read_ipc_greeting(&mut io::Cursor::new(bad_magic)).unwrap_err();
        assert_eq!(err_magic.kind(), io::ErrorKind::InvalidData);
        assert!(err_magic.to_string().contains("magic"));

        let bad_ver = [b'R', b'B', b'I', b'P', 2, 0];
        let err_ver = read_ipc_greeting(&mut io::Cursor::new(bad_ver)).unwrap_err();
        assert_eq!(err_ver.kind(), io::ErrorKind::InvalidData);
        assert!(err_ver.to_string().contains("version"));
    }

    #[test]
    fn quit_grace_window_extends_for_save_flushing_cores() {
        assert_eq!(
            quit_grace_window_for_platform("wiiu"),
            Duration::from_millis(2500)
        );
        assert_eq!(
            quit_grace_window_for_platform("psv"),
            Duration::from_millis(2500)
        );
        assert_eq!(
            quit_grace_window_for_platform("nes"),
            Duration::from_millis(120)
        );
        assert_eq!(
            startup_timeout_for("wiiu", Path::new("WIIUCH030.zip")),
            ZIP_EXTRACT_STARTUP_TIMEOUT
        );
        assert_eq!(
            startup_timeout_for("wiiu", Path::new("title.tmd")),
            STARTUP_TIMEOUT
        );
    }

    #[test]
    fn save_reaper_barrier_waits_until_ticket_dropped() {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-save-barrier-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ticket = acquire_save_reaper_ticket(&dir);
        assert!(!wait_for_active_save_reapers(&dir, Duration::from_millis(20)));
        let drop_thread = thread::spawn(move || {
            thread::sleep(Duration::from_millis(45));
            drop(ticket);
        });
        assert!(wait_for_active_save_reapers(&dir, Duration::from_secs(2)));
        drop_thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn step_frame_applies_av_update_and_telemetry_identically_to_actor_loop() {
        let (parent_sock, mut child_sock) =
            std::os::unix::net::UnixStream::pair().expect("unix stream pair");
        let server = thread::spawn(move || {
            let mut req = [0u8; 7 + PORTS_WIRE_LEN];
            child_sock.read_exact(&mut req).expect("read request");
            let mut hdr = Vec::with_capacity(28);
            hdr.push(u8::MAX);
            hdr.push(FRAME_STATUS_AV_UPDATE);
            hdr.push(HW_BACKEND_METAL);
            hdr.push(0);
            hdr.extend_from_slice(&0u32.to_le_bytes());
            hdr.extend_from_slice(&0u32.to_le_bytes());
            hdr.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
            hdr.extend_from_slice(&42u64.to_le_bytes());
            hdr.extend_from_slice(&100u16.to_le_bytes());
            hdr.extend_from_slice(&200u16.to_le_bytes());
            child_sock.write_all(&hdr).expect("write hdr");
            send(&mut child_sock, &[]).expect("write empty audio");
            child_sock
                .write_all(&59_940u32.to_le_bytes())
                .expect("write fps");
            child_sock
                .write_all(&44_100u32.to_le_bytes())
                .expect("write rate");
        });

        let state = Arc::new(RemoteState {
            rate: 48_000.0,
            fps: 60.0,
            live_fps_milli: AtomicU32::new(60_000),
            running: AtomicBool::new(true),
            pump_enabled: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            ports: Mutex::new([ControllerInput::default(); MAX_CONTROLLER_PORTS]),
            point: AtomicU64::new(0),
            tap_point: AtomicU64::new(0),
            speed: AtomicU32::new(1),
            ticks: AtomicU64::new(0),
            core_lost: AtomicBool::new(false),
            worker_cpu_us: AtomicU64::new(0),
            hw_backend: AtomicU8::new(0),
            disc_status: AtomicU64::new(0),
            rumble: AtomicU32::new(0),
            port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
            sensor_active_mask: AtomicU8::new(0),
            sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
            sensors_dirty: AtomicBool::new(false),
            pacing_offset_ns: AtomicI64::new(0),
            worker_lost: Mutex::new(None),
            cached_options: Mutex::new(Vec::new()),
            input_descriptors: Mutex::new(Vec::new()),
            controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
            frames: Mutex::new(VecDeque::new()),
            key_events: Mutex::new(VecDeque::new()),
            frame_seq: AtomicU64::new(0),
        });
        let mut parent_sock = BufferedStream::new(parent_sock);
        let mut scratch = FrameScratch::default();
        let mut fps = 60.0;
        let mut rate = 48_000.0;
        let (tx, rx) = mpsc::sync_channel(1);
        assert!(handle_control(
            &mut parent_sock,
            None,
            &state,
            CtrlMsg::StepFrame {
                ports: [ControllerInput::default(); MAX_CONTROLLER_PORTS],
                point: None,
                reply: tx,
            },
            &mut scratch,
            &mut fps,
            &mut rate,
        ));
        rx.recv().unwrap().unwrap();
        server.join().unwrap();

        assert!((fps - 59.94).abs() < 0.01);
        assert_eq!(state.live_fps_milli.load(Ordering::Relaxed), 59_940);
        assert!((rate - 44_100.0).abs() < 0.1);
        assert_eq!(state.worker_cpu_us.load(Ordering::Relaxed), 42);
        assert_eq!(state.hw_backend.load(Ordering::Relaxed), HW_BACKEND_METAL);
        let packed_rumble = state.rumble.load(Ordering::Relaxed);
        assert_eq!(((packed_rumble >> 16) as u16, packed_rumble as u16), (100, 200));
    }

    #[test]
    fn receive_into_rejects_oversized_payload_and_truncated_stream() {
        let mut oversized = Vec::new();
        oversized.extend_from_slice(&(LIMIT as u32 + 1).to_le_bytes());
        oversized.extend_from_slice(&[0u8; 8]);
        let mut buf = Vec::new();
        let err = receive_into(&mut io::Cursor::new(oversized), LIMIT, &mut buf).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);

        let mut truncated = Vec::new();
        truncated.extend_from_slice(&16u32.to_le_bytes());
        truncated.extend_from_slice(&[1, 2, 3]);
        let err_eof = receive_into(&mut io::Cursor::new(truncated), LIMIT, &mut buf).unwrap_err();
        assert_eq!(err_eof.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[cfg(unix)]
    #[test]
    fn step_frame_handles_eof_and_truncated_av_update_without_hanging() {
        fn mk_state() -> Arc<RemoteState> {
            Arc::new(RemoteState {
                rate: 48_000.0,
                fps: 60.0,
                live_fps_milli: AtomicU32::new(60_000),
                running: AtomicBool::new(true),
                pump_enabled: AtomicBool::new(false),
                paused: AtomicBool::new(false),
                ports: Mutex::new([ControllerInput::default(); MAX_CONTROLLER_PORTS]),
                point: AtomicU64::new(0),
                tap_point: AtomicU64::new(0),
                speed: AtomicU32::new(1),
                ticks: AtomicU64::new(0),
                core_lost: AtomicBool::new(false),
                worker_cpu_us: AtomicU64::new(0),
                hw_backend: AtomicU8::new(0),
                disc_status: AtomicU64::new(0),
                rumble: AtomicU32::new(0),
                port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
                sensor_active_mask: AtomicU8::new(0),
                sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
                sensors_dirty: AtomicBool::new(false),
                pacing_offset_ns: AtomicI64::new(0),
                worker_lost: Mutex::new(None),
                cached_options: Mutex::new(Vec::new()),
                input_descriptors: Mutex::new(Vec::new()),
                controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
                frames: Mutex::new(VecDeque::new()),
                key_events: Mutex::new(VecDeque::new()),
                frame_seq: AtomicU64::new(0),
            })
        }

        // Case 1: peer drops socket mid-reply during StepFrame
        let (parent_eof, mut child_eof) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut parent_eof = BufferedStream::new(parent_eof);
        let peer_eof = thread::spawn(move || {
            let mut req = [0u8; 7 + PORTS_WIRE_LEN];
            child_eof.read_exact(&mut req).unwrap();
            child_eof.write_all(&[u8::MAX, 0, 0]).unwrap();
            drop(child_eof);
        });
        let state = mk_state();
        let mut scratch = FrameScratch::default();
        let (mut fps, mut rate) = (60.0, 48_000.0);
        let (tx, rx) = mpsc::sync_channel(1);
        assert!(handle_control(
            &mut parent_eof,
            None,
            &state,
            CtrlMsg::StepFrame {
                ports: [ControllerInput::default(); MAX_CONTROLLER_PORTS],
                point: None,
                reply: tx,
            },
            &mut scratch,
            &mut fps,
            &mut rate,
        ));
        assert!(rx.recv().unwrap().is_err());
        peer_eof.join().unwrap();

        // Case 2: worker claims FRAME_STATUS_AV_UPDATE but truncates fps/rate tail
        let (parent_trunc, mut child_trunc) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut parent_trunc = BufferedStream::new(parent_trunc);
        let peer_trunc = thread::spawn(move || {
            let mut req = [0u8; 7 + PORTS_WIRE_LEN];
            child_trunc.read_exact(&mut req).unwrap();
            let mut hdr = Vec::with_capacity(28);
            hdr.push(u8::MAX);
            hdr.push(FRAME_STATUS_AV_UPDATE);
            hdr.push(HW_BACKEND_SW);
            hdr.push(0);
            hdr.extend_from_slice(&0u32.to_le_bytes());
            hdr.extend_from_slice(&0u32.to_le_bytes());
            hdr.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
            hdr.extend_from_slice(&0u64.to_le_bytes());
            hdr.extend_from_slice(&0u16.to_le_bytes());
            hdr.extend_from_slice(&0u16.to_le_bytes());
            child_trunc.write_all(&hdr).unwrap();
            send(&mut child_trunc, &[]).unwrap();
            child_trunc.write_all(&[1, 2]).unwrap();
            drop(child_trunc);
        });
        let state2 = mk_state();
        let (tx2, rx2) = mpsc::sync_channel(1);
        assert!(handle_control(
            &mut parent_trunc,
            None,
            &state2,
            CtrlMsg::StepFrame {
                ports: [ControllerInput::default(); MAX_CONTROLLER_PORTS],
                point: None,
                reply: tx2,
            },
            &mut scratch,
            &mut fps,
            &mut rate,
        ));
        assert!(rx2.recv().unwrap().is_err());
        peer_trunc.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn frame_rpc_reuses_arc_on_duped_slot_and_recycles_pixel_pool_without_realloc() {
        let (parent_sock, mut child_sock) =
            std::os::unix::net::UnixStream::pair().expect("unix stream pair");
        let mut shm_parent = ShmMapping::create_for_platform("nes").expect("shm");
        let shm_clone_fd = unsafe { libc::dup(shm_parent.raw_fd()) };
        let mut shm_child = ShmMapping::from_raw(shm_clone_fd).expect("shm child");
        let frame1 = vec![0xABu8; 16 * 16 * 4];
        let frame3 = vec![0xCDu8; 16 * 16 * 4];
        let f1_c = frame1.clone();
        let f3_c = frame3.clone();

        let server = thread::spawn(move || {
            let mut req = [0u8; 7 + PORTS_WIRE_LEN];
            for (round, slot) in [(0usize, 0u8), (1, SHM_SLOT_DUPED), (2, 1u8)] {
                child_sock.read_exact(&mut req).expect("read req");
                if round == 0 {
                    assert!(shm_child.write_slot(0, &f1_c));
                } else if round == 2 {
                    assert!(shm_child.write_slot(1, &f3_c));
                }
                let mut reply = Vec::with_capacity(64);
                reply.push(slot);
                reply.push(0);
                reply.push(HW_BACKEND_VULKAN);
                reply.push(0);
                reply.extend_from_slice(&16u32.to_le_bytes());
                reply.extend_from_slice(&16u32.to_le_bytes());
                reply.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
                reply.extend_from_slice(&0u64.to_le_bytes());
                reply.extend_from_slice(&0u16.to_le_bytes());
                reply.extend_from_slice(&0u16.to_le_bytes());
                let samples = [10i16, -20i16, 30i16, -40i16];
                reply.extend_from_slice(&((samples.len() * 2) as u32).to_le_bytes());
                extend_i16_le_bytes(&mut reply, &samples);
                child_sock.write_all(&reply).expect("write coalesced reply");
            }
        });

        let mut parent = BufferedStream::new(parent_sock);
        let mut scratch = FrameScratch::default();
        let ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
        let r1 = send_frame_rpc_with_scratch(
            &mut parent,
            Some(&shm_parent),
            &ports,
            None,
            Duration::from_secs(2),
            &mut scratch,
        )
        .expect("r1");
        let (img1, w1, h1) = r1.image.expect("img1");
        assert_eq!((w1, h1), (16, 16));
        assert_eq!(&*img1, &frame1);
        assert_eq!(r1.audio, vec![10, -20, 30, -40]);

        // Frame 2: SHM_SLOT_DUPED 必须零拷贝复用同一个 Arc 实例（O(1) ptr_eq）
        let r2 = send_frame_rpc_with_scratch(
            &mut parent,
            Some(&shm_parent),
            &ports,
            None,
            Duration::from_secs(2),
            &mut scratch,
        )
        .expect("r2");
        let (img2, w2, h2) = r2.image.expect("img2");
        assert_eq!((w2, h2), (16, 16));
        assert!(Arc::ptr_eq(&img1, &img2));

        // 释放外部持有后继续读入新帧，pixel_pool 应在容量上限内复用已分配槽位
        let img1_ptr = img1.as_ptr();
        drop(img1);
        drop(img2);
        // 清掉 last_frame 模拟下一轮新帧到来时所有外部引用均已释放
        scratch.last_frame = None;
        let r3 = send_frame_rpc_with_scratch(
            &mut parent,
            Some(&shm_parent),
            &ports,
            None,
            Duration::from_secs(2),
            &mut scratch,
        )
        .expect("r3");
        let (img3, _, _) = r3.image.expect("img3");
        assert_eq!(&*img3, &frame3);
        assert_eq!(img3.as_ptr(), img1_ptr, "pixel_pool must recycle buffer in-place");
        let _ = &mut shm_parent;
        server.join().unwrap();
    }

    #[test]
    fn buffered_stream_handles_small_and_large_reads_accurately() {
        let mut data = Vec::with_capacity(20_000);
        for i in 0..20_000u32 {
            data.push((i % 251) as u8);
        }
        let mut bs = BufferedStream::new(io::Cursor::new(data.clone()));
        let mut head = [0u8; 28];
        bs.read_exact(&mut head).unwrap();
        assert_eq!(&head[..], &data[..28]);
        let mut mid = [0u8; 3200];
        bs.read_exact(&mut mid).unwrap();
        assert_eq!(&mid[..], &data[28..3228]);
        let mut tail = vec![0u8; data.len() - 3228];
        bs.read_exact(&mut tail).unwrap();
        assert_eq!(&tail[..], &data[3228..]);
    }

    #[test]
    fn encode_and_decode_input_meta_roundtrips_descriptors_controller_info_and_sensors() {
        let descriptors = vec![
            CoreInputDescriptor {
                port: 0,
                device: 1,
                index: 0,
                id: 0,
                description: "Jump / Confirm".to_owned(),
            },
            CoreInputDescriptor {
                port: 1,
                device: 257,
                index: 0,
                id: 8,
                description: "Boost".to_owned(),
            },
        ];
        let mut controller_info: [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS] =
            std::array::from_fn(|_| Vec::new());
        controller_info[0] = vec![
            CoreControllerType {
                id: 1,
                desc: "Wii U GamePad".to_owned(),
            },
            CoreControllerType {
                id: 257,
                desc: "Wii U Pro Controller".to_owned(),
            },
        ];
        controller_info[1] = vec![CoreControllerType {
            id: 257,
            desc: "Wii U Pro Controller".to_owned(),
        }];
        let encoded = encode_input_meta(0b11, &descriptors, &controller_info);
        let (mask, dec_desc, dec_info) = decode_input_meta(&encoded).unwrap();
        assert_eq!(mask, 0b11);
        assert_eq!(dec_desc, descriptors);
        assert_eq!(dec_info, controller_info);
    }

    #[cfg(unix)]
    #[test]
    fn step_frame_reads_multi_rumble_and_sensor_status_tail() {
        let (parent_sock, mut child_sock) = Stream::pair().unwrap();
        let server = thread::spawn(move || {
            let mut req = [0u8; 7 + PORTS_WIRE_LEN];
            child_sock.read_exact(&mut req).expect("read frame req");
            let mut reply = Vec::new();
            reply.push(u8::MAX);
            reply.push(FRAME_STATUS_MULTI_RUMBLE | FRAME_STATUS_SENSORS);
            reply.push(HW_BACKEND_SW);
            reply.push(0);
            reply.extend_from_slice(&0u32.to_le_bytes());
            reply.extend_from_slice(&0u32.to_le_bytes());
            reply.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
            reply.extend_from_slice(&0u64.to_le_bytes());
            reply.extend_from_slice(&111u16.to_le_bytes());
            reply.extend_from_slice(&222u16.to_le_bytes());
            reply.extend_from_slice(&0u32.to_le_bytes()); // audio bytes
            // extra rumble ports 1..3
            reply.extend_from_slice(&333u16.to_le_bytes());
            reply.extend_from_slice(&444u16.to_le_bytes());
            reply.extend_from_slice(&555u16.to_le_bytes());
            reply.extend_from_slice(&666u16.to_le_bytes());
            reply.extend_from_slice(&0u16.to_le_bytes());
            reply.extend_from_slice(&0u16.to_le_bytes());
            // sensor_active_mask
            reply.push(0b11);
            child_sock.write_all(&reply).expect("write multi rumble frame");
        });
        let state = Arc::new(RemoteState {
            rate: 48_000.0,
            fps: 60.0,
            live_fps_milli: AtomicU32::new(60_000),
            running: AtomicBool::new(true),
            pump_enabled: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            ports: Mutex::new([ControllerInput::default(); MAX_CONTROLLER_PORTS]),
            point: AtomicU64::new(0),
            tap_point: AtomicU64::new(0),
            speed: AtomicU32::new(1),
            ticks: AtomicU64::new(0),
            core_lost: AtomicBool::new(false),
            worker_cpu_us: AtomicU64::new(0),
            hw_backend: AtomicU8::new(0),
            disc_status: AtomicU64::new(0),
            rumble: AtomicU32::new(0),
            port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
            sensor_active_mask: AtomicU8::new(0),
            sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
            sensors_dirty: AtomicBool::new(false),
            pacing_offset_ns: AtomicI64::new(0),
            worker_lost: Mutex::new(None),
            cached_options: Mutex::new(Vec::new()),
            input_descriptors: Mutex::new(Vec::new()),
            controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
            frames: Mutex::new(VecDeque::new()),
            key_events: Mutex::new(VecDeque::new()),
            frame_seq: AtomicU64::new(0),
        });
        let mut parent = BufferedStream::new(parent_sock);
        let mut scratch = FrameScratch::default();
        let mut fps = 60.0;
        let mut rate = 48_000.0;
        let (tx, rx) = mpsc::sync_channel(1);
        assert!(handle_control(
            &mut parent,
            None,
            &state,
            CtrlMsg::StepFrame {
                ports: [ControllerInput::default(); MAX_CONTROLLER_PORTS],
                point: None,
                reply: tx,
            },
            &mut scratch,
            &mut fps,
            &mut rate,
        ));
        rx.recv().unwrap().unwrap();
        server.join().unwrap();
        assert_eq!(unpack_rumble(state.port_rumble[0].load(Ordering::Relaxed)), (111, 222));
        assert_eq!(unpack_rumble(state.port_rumble[1].load(Ordering::Relaxed)), (333, 444));
        assert_eq!(unpack_rumble(state.port_rumble[2].load(Ordering::Relaxed)), (555, 666));
        assert_eq!(unpack_rumble(state.port_rumble[3].load(Ordering::Relaxed)), (0, 0));
        assert_eq!(state.sensor_active_mask.load(Ordering::Relaxed), 0b11);
    }
}
