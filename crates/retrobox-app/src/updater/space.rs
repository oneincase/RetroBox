// Also compiled into the standalone Windows installer.
use std::{fs, io, path::Path};

#[cfg(windows)]
fn free(parent: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            path: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let path: Vec<_> = parent.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    // SAFETY: the path is NUL-terminated and the only requested output is a live u64.
    if unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}

#[cfg(unix)]
fn free(parent: &Path) -> io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(parent.as_os_str().as_bytes())?;
    let mut out = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: statvfs writes the output structure on success only.
    let info = unsafe {
        if libc::statvfs(path.as_ptr(), out.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        out.assume_init()
    };
    Ok((info.f_bavail as u64).saturating_mul(info.f_frsize as u64))
}

pub fn require(parent: &Path, bytes: u64) -> io::Result<()> {
    let available = free(parent)?;
    // Leave headroom for metadata, phase records and temporary files.
    let needed = bytes.saturating_add(16 * 1024 * 1024);
    if available < needed {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!(
                "not enough space at {} (need {needed} bytes, available {available})",
                parent.display()
            ),
        ));
    }
    Ok(())
}

pub fn size(path: &Path) -> io::Result<u64> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("reparse point in data"));
        }
    }
    if meta.is_file() {
        return Ok(meta.len());
    }
    if !meta.is_dir() {
        return Err(io::Error::other("linked or special file in data"));
    }
    fs::read_dir(path)?.try_fold(
        4096u64,
        |n, item| Ok(n.saturating_add(size(&item?.path())?)),
    )
}
