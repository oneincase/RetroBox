//! Unix 共享内存映射与槽位读写。

use super::*;

#[cfg(not(target_os = "android"))]
static SHM_SEQ: AtomicU64 = AtomicU64::new(1);

pub(super) struct ShmMapping {
    ptr: *mut u8,
    len: usize,
    slot_bytes: usize,
    fd: OwnedFd,
}

unsafe impl Send for ShmMapping {}
unsafe impl Sync for ShmMapping {}

impl ShmMapping {
    #[allow(dead_code)]
    pub(super) fn create() -> Option<Self> {
        Self::create_for_platform("wiiu")
    }

    pub(super) fn create_for_platform(platform: &str) -> Option<Self> {
        let slot_bytes = select_shm_slot_bytes_for_platform(probe_shm_available_bytes(), platform)?;
        let total_bytes = SHM_SLOTS * slot_bytes;
        let fd = Self::create_fd(total_bytes)?;
        unsafe { Self::map_fd(fd, slot_bytes) }
    }

    // Android uses the in-process host, never desktop POSIX shared memory.
    #[cfg(target_os = "android")]
    fn create_fd(_: usize) -> Option<OwnedFd> {
        None
    }

    #[cfg(not(target_os = "android"))]
    fn create_fd(total_bytes: usize) -> Option<OwnedFd> {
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
            Some(fd)
        }
    }

    pub(super) fn from_raw(raw_fd: i32) -> Option<Self> {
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

    pub(super) fn raw_fd(&self) -> i32 {
        self.fd.as_raw_fd()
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
        let off = slot * self.slot_bytes;
        if off + byte_len > self.len {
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
        let off = slot * self.slot_bytes;
        if off + byte_len > self.len {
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
        unsafe {
            libc::munmap(self.ptr.cast(), self.len);
        }
    }
}
