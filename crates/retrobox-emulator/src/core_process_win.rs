//! Windows 独立核心子进程传输、共享内存与 Job Object 进程组隔离后端。
//!
//! - **控制/帧 IPC**：加密随机名 Named Pipe（`PIPE_REJECT_REMOTE_CLIENTS` + `FILE_FLAG_OVERLAPPED`），
//!   借助 `CancelIoEx` + `OVERLAPPED` 在 `shutdown_async()` 时微秒级唤醒阻塞读写线程。
//! - **像素零拷贝共享内存**：`CreateFileMappingW` + `MapViewOfFile`（双 36 MiB 槽位，不可映射时回退管道内联）。
//! - **防孤儿与进程树回收**：Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）+ `CREATE_NO_WINDOW`
//!   + `TerminateJobObject` + 父进程 `SYNCHRONIZE` 哨兵（覆盖 FreeJ2ME `javaw.exe` 等子孙进程）。

use std::{
    io::{self, Read, Write},
    os::windows::io::AsRawHandle,
    pin::Pin,
    process::Child,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA,
        ERROR_OPERATION_ABORTED, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, FILETIME,
        GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE,
        FILE_FLAG_OVERLAPPED, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SYNCHRONIZE,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        Memory::{
            CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
            FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
        },
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        },
        Threading::{
            CreateEventW, GetCurrentProcess, GetProcessTimes, OpenProcess, ResetEvent,
            TerminateProcess, WaitForMultipleObjects, WaitForSingleObject, CREATE_NO_WINDOW,
            INFINITE,
        },
    },
};

use super::SHM_SLOTS;

pub(super) const ENV_IPC_PIPE: &str = "RETROBOX_IPC_PIPE";
pub(super) const ENV_SHM_NAME: &str = "RETROBOX_SHM_NAME";
pub(super) const ENV_SHM_SLOT_BYTES: &str = "RETROBOX_SHM_SLOT_BYTES";
pub(super) const ENV_PARENT_PID: &str = "RETROBOX_PARENT_PID";

static PIPE_SEQ: AtomicU64 = AtomicU64::new(1);

fn unique_suffix() -> u64 {
    let seq = PIPE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    // 混入高精度时间戳与原子计数，避免本地管道名可预测。
    nanos ^ seq.rotate_left(17) ^ ((std::process::id() as u64) << 32)
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct SafeHandle(HANDLE);

unsafe impl Send for SafeHandle {}
unsafe impl Sync for SafeHandle {}

impl SafeHandle {
    fn from_nullable(raw: HANDLE) -> Option<Self> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(Self(raw))
        }
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for SafeHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

struct WinPipeInner {
    handle: SafeHandle,
    closed: AtomicBool,
}

#[derive(Clone)]
pub(super) struct WinPipeCancel(Arc<WinPipeInner>);

impl WinPipeCancel {
    pub(super) fn cancel(&self) {
        if !self.0.closed.swap(true, Ordering::AcqRel) {
            unsafe {
                let h = self.0.handle.raw();
                let _ = CancelIoEx(h, std::ptr::null());
                let _ = DisconnectNamedPipe(h);
            }
        }
    }
}

fn create_manual_reset_event() -> io::Result<SafeHandle> {
    let raw_ev = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    SafeHandle::from_nullable(raw_ev).ok_or_else(io::Error::last_os_error)
}

pub(super) struct WinPipeStream {
    inner: Arc<WinPipeInner>,
    read_event: SafeHandle,
    write_event: SafeHandle,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
}

pub(super) struct PendingPipeAccept {
    inner: Arc<WinPipeInner>,
    pipe_name: String,
    event: SafeHandle,
    ov: Pin<Box<OVERLAPPED>>,
    connected_sync: bool,
    completed: bool,
}

impl PendingPipeAccept {
    pub(super) fn bind() -> io::Result<Self> {
        let pipe_name = format!(
            r"\\.\pipe\retrobox-ipc-{}-{:016x}",
            std::process::id(),
            unique_suffix()
        );
        let wide = to_wide_null(&pipe_name);
        let raw = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                256 * 1024,
                256 * 1024,
                5000,
                std::ptr::null(),
            )
        };
        let handle = SafeHandle::from_nullable(raw).ok_or_else(io::Error::last_os_error)?;
        let raw_ev = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        let event = SafeHandle::from_nullable(raw_ev).ok_or_else(io::Error::last_os_error)?;
        let mut ov = Box::pin(OVERLAPPED::default());
        ov.hEvent = event.raw();

        let ok = unsafe { ConnectNamedPipe(handle.raw(), &mut *ov as *mut OVERLAPPED) };
        let (connected_sync, err) = if ok != 0 {
            (true, 0)
        } else {
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_CONNECTED {
                (true, 0)
            } else if err == ERROR_IO_PENDING {
                (false, 0)
            } else {
                (false, err)
            }
        };
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err as i32));
        }

        Ok(Self {
            inner: Arc::new(WinPipeInner {
                handle,
                closed: AtomicBool::new(false),
            }),
            pipe_name,
            event,
            ov,
            connected_sync,
            completed: connected_sync,
        })
    }

    pub(super) fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    pub(super) fn accept(mut self, child: &Child, timeout: Duration) -> io::Result<WinPipeStream> {
        if !self.connected_sync {
            let handles = [self.event.raw(), child.as_raw_handle() as HANDLE];
            let timeout_ms = timeout.as_millis().min(u32::MAX as u128 - 1) as u32;
            let wait =
                unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms) };
            if wait == WAIT_OBJECT_0 {
                let mut transferred = 0u32;
                let ok = unsafe {
                    GetOverlappedResult(
                        self.inner.handle.raw(),
                        &*self.ov as *const OVERLAPPED,
                        &mut transferred,
                        1,
                    )
                };
                self.completed = true;
                if ok == 0 {
                    return Err(io::Error::last_os_error());
                }
            } else {
                unsafe {
                    let _ = CancelIoEx(self.inner.handle.raw(), &*self.ov as *const OVERLAPPED);
                    let mut ignored = 0u32;
                    let _ = GetOverlappedResult(
                        self.inner.handle.raw(),
                        &*self.ov as *const OVERLAPPED,
                        &mut ignored,
                        1,
                    );
                }
                self.completed = true;
                if wait == WAIT_OBJECT_0 + 1 {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "worker exited before connecting to IPC pipe",
                    ));
                }
                if wait == WAIT_TIMEOUT {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "timed out waiting for worker IPC pipe connection",
                    ));
                }
                return Err(io::Error::last_os_error());
            }
        }
        self.completed = true;
        Ok(WinPipeStream {
            inner: Arc::clone(&self.inner),
            read_event: create_manual_reset_event()?,
            write_event: create_manual_reset_event()?,
            read_timeout: None,
            write_timeout: None,
        })
    }
}

impl Drop for PendingPipeAccept {
    fn drop(&mut self) {
        if !self.completed {
            unsafe {
                let _ = CancelIoEx(self.inner.handle.raw(), &*self.ov as *const OVERLAPPED);
                let mut ignored = 0u32;
                let _ = GetOverlappedResult(
                    self.inner.handle.raw(),
                    &*self.ov as *const OVERLAPPED,
                    &mut ignored,
                    1,
                );
            }
        }
    }
}

impl WinPipeStream {
    pub(super) fn connect(pipe_name: &str) -> io::Result<Self> {
        let wide = to_wide_null(pipe_name);
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        let handle = SafeHandle::from_nullable(raw).ok_or_else(io::Error::last_os_error)?;
        Ok(Self {
            inner: Arc::new(WinPipeInner {
                handle,
                closed: AtomicBool::new(false),
            }),
            read_event: create_manual_reset_event()?,
            write_event: create_manual_reset_event()?,
            read_timeout: None,
            write_timeout: None,
        })
    }

    pub(super) fn set_read_timeout(&mut self, dur: Option<Duration>) -> io::Result<()> {
        self.read_timeout = dur;
        Ok(())
    }

    pub(super) fn set_write_timeout(&mut self, dur: Option<Duration>) -> io::Result<()> {
        self.write_timeout = dur;
        Ok(())
    }

    pub(super) fn shutdown_handle(&self) -> WinPipeCancel {
        WinPipeCancel(Arc::clone(&self.inner))
    }

    pub(super) fn shutdown(&self) {
        self.shutdown_handle().cancel();
    }

    fn overlapped_wait(&self, ev: &SafeHandle, ov: &mut OVERLAPPED, timeout: Option<Duration>) -> io::Result<u32> {
        let err = unsafe { GetLastError() };
        if err != ERROR_IO_PENDING {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        if self.inner.closed.load(Ordering::Acquire) {
            unsafe {
                let _ = CancelIoEx(self.inner.handle.raw(), ov as *const OVERLAPPED);
                let mut ignored = 0u32;
                let _ = GetOverlappedResult(self.inner.handle.raw(), ov as *const OVERLAPPED, &mut ignored, 1);
            }
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"));
        }
        let timeout_ms = timeout
            .map(|d| d.as_millis().min(u32::MAX as u128 - 1) as u32)
            .unwrap_or(INFINITE);
        let wait = unsafe { WaitForSingleObject(ev.raw(), timeout_ms) };
        if wait == WAIT_OBJECT_0 {
            let mut n = 0u32;
            let ok = unsafe {
                GetOverlappedResult(self.inner.handle.raw(), ov as *const OVERLAPPED, &mut n, 1)
            };
            if ok != 0 {
                Ok(n)
            } else {
                Err(io::Error::last_os_error())
            }
        } else {
            unsafe {
                let _ = CancelIoEx(self.inner.handle.raw(), ov as *const OVERLAPPED);
            }
            let mut n = 0u32;
            let ok = unsafe {
                GetOverlappedResult(self.inner.handle.raw(), ov as *const OVERLAPPED, &mut n, 1)
            };
            if ok != 0 {
                return Ok(n);
            }
            if wait == WAIT_TIMEOUT {
                Err(io::Error::new(io::ErrorKind::TimedOut, "pipe io timed out"))
            } else {
                Err(io::Error::last_os_error())
            }
        }
    }
}

fn is_pipe_eof(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error().map(|c| c as u32),
        Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED)
    )
}

fn is_pipe_abort(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error().map(|c| c as u32),
        Some(ERROR_OPERATION_ABORTED | ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED)
    )
}

impl Read for WinPipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.inner.closed.load(Ordering::Acquire) {
            return Ok(0);
        }
        unsafe {
            let _ = ResetEvent(self.read_event.raw());
        }
        let mut ov = OVERLAPPED::default();
        ov.hEvent = self.read_event.raw();

        let len = buf.len().min(u32::MAX as usize) as u32;
        let ok = unsafe {
            ReadFile(
                self.inner.handle.raw(),
                buf.as_mut_ptr(),
                len,
                std::ptr::null_mut(),
                &mut ov,
            )
        };
        let res = if ok != 0 {
            let mut n = 0u32;
            let ov_ok = unsafe { GetOverlappedResult(self.inner.handle.raw(), &ov, &mut n, 1) };
            if ov_ok != 0 {
                Ok(n as usize)
            } else {
                Err(io::Error::last_os_error())
            }
        } else {
            self.overlapped_wait(&self.read_event, &mut ov, self.read_timeout)
                .map(|n| n as usize)
        };
        match res {
            Ok(n) => Ok(n),
            Err(err) if is_pipe_eof(&err) => Ok(0),
            Err(err) if is_pipe_abort(&err) || self.inner.closed.load(Ordering::Acquire) => {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe shutdown"))
            }
            Err(err) => Err(err),
        }
    }
}

impl Write for WinPipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe shutdown"));
        }
        unsafe {
            let _ = ResetEvent(self.write_event.raw());
        }
        let mut ov = OVERLAPPED::default();
        ov.hEvent = self.write_event.raw();

        let len = buf.len().min(u32::MAX as usize) as u32;
        let ok = unsafe {
            WriteFile(
                self.inner.handle.raw(),
                buf.as_ptr(),
                len,
                std::ptr::null_mut(),
                &mut ov,
            )
        };
        let res = if ok != 0 {
            let mut n = 0u32;
            let ov_ok = unsafe { GetOverlappedResult(self.inner.handle.raw(), &ov, &mut n, 1) };
            if ov_ok != 0 {
                Ok(n as usize)
            } else {
                Err(io::Error::last_os_error())
            }
        } else {
            self.overlapped_wait(&self.write_event, &mut ov, self.write_timeout)
                .map(|n| n as usize)
        };
        match res {
            Ok(n) => Ok(n),
            Err(err) if is_pipe_abort(&err) => {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, err))
            }
            Err(err) => Err(err),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.inner.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        unsafe {
            let _ = FlushFileBuffers(self.inner.handle.raw());
        }
        Ok(())
    }
}

pub(super) struct ShmMapping {
    ptr: *mut u8,
    len: usize,
    slot_bytes: usize,
    _handle: SafeHandle,
}

unsafe impl Send for ShmMapping {}
unsafe impl Sync for ShmMapping {}

impl ShmMapping {
    pub(super) fn create_named(slot_bytes: usize) -> Option<(Self, String)> {
        let total = SHM_SLOTS.checked_mul(slot_bytes)?;
        let total_u32 = u32::try_from(total).ok()?;
        let name = format!(
            r"Local\retrobox-shm-{}-{:016x}",
            std::process::id(),
            unique_suffix()
        );
        let wide = to_wide_null(&name);
        unsafe {
            let raw = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                total_u32,
                wide.as_ptr(),
            );
            let handle = SafeHandle::from_nullable(raw)?;
            let view = MapViewOfFile(handle.raw(), FILE_MAP_ALL_ACCESS, 0, 0, total);
            if view.Value.is_null() {
                return None;
            }
            Some((
                Self {
                    ptr: view.Value.cast(),
                    len: total,
                    slot_bytes,
                    _handle: handle,
                },
                name,
            ))
        }
    }

    pub(super) fn open_named(name: &str, slot_bytes: usize) -> Option<Self> {
        let total = SHM_SLOTS.checked_mul(slot_bytes)?;
        let wide = to_wide_null(name);
        unsafe {
            let raw = OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, wide.as_ptr());
            let handle = SafeHandle::from_nullable(raw)?;
            let view = MapViewOfFile(handle.raw(), FILE_MAP_ALL_ACCESS, 0, 0, total);
            if view.Value.is_null() {
                return None;
            }
            Some(Self {
                ptr: view.Value.cast(),
                len: total,
                slot_bytes,
                _handle: handle,
            })
        }
    }

    pub(super) fn read_slot(&self, slot: usize, byte_len: usize) -> Option<Vec<u8>> {
        let mut out = vec![0u8; byte_len];
        self.read_slot_into(slot, &mut out).then_some(out)
    }

    pub(super) fn read_slot_into(&self, slot: usize, dst: &mut [u8]) -> bool {
        let byte_len = dst.len();
        if slot >= SHM_SLOTS || byte_len > self.slot_bytes {
            return false;
        }
        let Some(off) = slot.checked_mul(self.slot_bytes) else {
            return false;
        };
        if off.checked_add(byte_len).is_none_or(|end| end > self.len) {
            return false;
        }
        let slice = unsafe { std::slice::from_raw_parts(self.ptr.add(off), byte_len) };
        dst.copy_from_slice(slice);
        true
    }

    pub(super) fn slot_mut(&mut self, slot: usize, byte_len: usize) -> Option<&mut [u8]> {
        if slot >= SHM_SLOTS || byte_len > self.slot_bytes {
            return None;
        }
        let off = slot.checked_mul(self.slot_bytes)?;
        if off.checked_add(byte_len)? > self.len {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts_mut(self.ptr.add(off), byte_len) })
    }

    pub(super) fn write_slot(&mut self, slot: usize, bytes: &[u8]) -> bool {
        let Some(dst) = self.slot_mut(slot, bytes.len()) else {
            return false;
        };
        dst.copy_from_slice(bytes);
        true
    }
}

impl Drop for ShmMapping {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.ptr.cast(),
                });
            }
            self.ptr = std::ptr::null_mut();
        }
    }
}

pub(super) struct WinJob(SafeHandle);

impl WinJob {
    pub(super) fn create() -> io::Result<Self> {
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        let handle = SafeHandle::from_nullable(raw).ok_or_else(io::Error::last_os_error)?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                handle.raw(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    pub(super) fn assign(&self, child: &Child) -> io::Result<()> {
        let ok = unsafe { AssignProcessToJobObject(self.0.raw(), child.as_raw_handle() as HANDLE) };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub(super) fn terminate(&self) {
        unsafe {
            let _ = TerminateJobObject(self.0.raw(), 1);
        }
    }
}

pub(super) fn configure_worker_command(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

pub(super) fn terminate_self(status: i32) -> ! {
    unsafe {
        TerminateProcess(GetCurrentProcess(), status as u32);
    }
    std::process::abort()
}

pub(super) fn process_cpu_us() -> u64 {
    unsafe {
        let mut create = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut create,
            &mut exit,
            &mut kernel,
            &mut user,
        ) != 0
        {
            let k = ((kernel.dwHighDateTime as u64) << 32) | (kernel.dwLowDateTime as u64);
            let u = ((user.dwHighDateTime as u64) << 32) | (user.dwLowDateTime as u64);
            // FILETIME 单位为 100ns -> 微秒。
            (k.saturating_add(u)) / 10
        } else {
            0
        }
    }
}

pub(super) fn spawn_parent_watchdog() {
    let Ok(raw_pid) = std::env::var(ENV_PARENT_PID) else {
        return;
    };
    let Ok(parent_pid) = raw_pid.trim().parse::<u32>() else {
        return;
    };
    if parent_pid == 0 {
        return;
    }
    let Some(parent) = SafeHandle::from_nullable(unsafe { OpenProcess(SYNCHRONIZE, 0, parent_pid) })
    else {
        terminate_self(0);
    };
    let _ = thread::Builder::new()
        .name("retrobox-parent-watch".to_owned())
        .spawn(move || {
            let _ = unsafe { WaitForSingleObject(parent.raw(), INFINITE) };
            terminate_self(0);
        });
}
