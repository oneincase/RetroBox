use std::{ffi::CString, fs, io, os::unix::ffi::OsStrExt, path::Path};

fn rename(a: &Path, b: &Path, swap: bool) -> io::Result<()> {
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: both C strings remain alive for this synchronous syscall.
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            if swap {
                libc::RENAME_EXCHANGE
            } else {
                libc::RENAME_NOREPLACE
            },
        )
    };
    #[cfg(target_os = "macos")]
    let rc = unsafe {
        libc::renamex_np(
            a.as_ptr(),
            b.as_ptr(),
            if swap {
                libc::RENAME_SWAP
            } else {
                libc::RENAME_EXCL
            },
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn sync_tree(path: &Path) -> io::Result<()> {
    let meta = path.symlink_metadata()?;
    if meta.is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            sync_tree(&entry?.path())?;
        }
    } else if !meta.is_file() {
        return Err(io::Error::other("unsupported file type"));
    }
    fs::File::open(path)?.sync_all()
}

pub fn publish_new(src: &Path, dst: &Path) -> io::Result<()> {
    sync_tree(src)?;
    rename(src, dst, false)?;
    fs::File::open(dst.parent().unwrap())?.sync_all()
}
