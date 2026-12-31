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

fn identity(path: &Path) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.symlink_metadata()?;
    if !meta.is_file() && !meta.is_dir() {
        return Err(io::Error::other("invalid update object"));
    }
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

fn sync_parents(a: &Path, b: &Path) -> io::Result<()> {
    for file in [a, b] {
        fs::File::open(file.parent().unwrap())?.sync_all()?;
    }
    Ok(())
}

// Move the candidate, never the live installation, into the durable reservation.
// Both names exist on either side of the one atomic exchange.
pub fn install(stage: &Path, current: &Path, previous: &Path) -> io::Result<()> {
    use std::io::Write;
    publish_new(stage, previous)?;
    if previous.file_name() == Some("previous".as_ref()) {
        let mut record = fs::File::create_new(previous.with_file_name("exchange-v1"))?;
        writeln!(record, "{} {}", identity(current)?, identity(previous)?)?;
        record.sync_all()?;
    }
    sync_parents(current, previous)?;
    rename(current, previous, true)?;
    if let Err(e) = sync_parents(current, previous) {
        // If the first exchange succeeded but metadata flush failed, keep both names.
        rename(current, previous, true).map_err(|restore| {
            io::Error::other(format!("{e}; check {} ({restore})", previous.display()))
        })?;
        sync_parents(current, previous)?;
        return Err(e);
    }
    Ok(())
}

/// Restore only the exact pair recorded before the exchange. A second invocation
/// after interruption must not swap a rejected candidate back into service.
pub fn restore_update(current: &Path, recovery: &Path) -> io::Result<()> {
    if !current.is_absolute()
        || !recovery.is_absolute()
        || current.parent() != recovery.parent()
        || !recovery.symlink_metadata()?.is_dir()
        || !recovery
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with(".retrobox-rollback-"))
    {
        return Err(io::Error::other(
            "expected adjacent installation and rollback directory",
        ));
    }
    let record = fs::File::open(recovery.join("exchange-v1"))?;
    retry_lock(|| record.try_lock(), std::thread::sleep)?;
    restore_locked(current, recovery, &record)
}

fn retry_lock(
    mut try_lock: impl FnMut() -> Result<(), fs::TryLockError>,
    mut wait: impl FnMut(std::time::Duration),
) -> io::Result<()> {
    for attempt in 0..=100 {
        match try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) if attempt < 100 => {
                wait(std::time::Duration::from_millis(5));
            }
            Err(fs::TryLockError::WouldBlock) => return Err(io::ErrorKind::WouldBlock.into()),
            Err(fs::TryLockError::Error(err)) => return Err(err),
        }
    }
    unreachable!()
}

fn restore_locked(current: &Path, recovery: &Path, record: &fs::File) -> io::Result<()> {
    let saved = std::io::read_to_string(record)?;
    let previous = recovery.join("previous");
    let live = identity(current)?;
    let other = identity(&previous)?;
    if saved == format!("{other} {live}\n") {
        rename(current, &previous, true)?;
    } else if saved != format!("{live} {other}\n") {
        return Err(io::Error::other("installation changed since this update"));
    }
    sync_parents(current, &previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retries_only_contention_and_stops_at_budget() {
        let mut waits = 0;
        let err = retry_lock(
            || Err(fs::TryLockError::WouldBlock),
            |delay| {
                assert_eq!(delay, std::time::Duration::from_millis(5));
                waits += 1;
            },
        )
        .unwrap_err();
        assert_eq!(waits, 100);
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        let err = retry_lock(
            || {
                Err(fs::TryLockError::Error(
                    io::ErrorKind::PermissionDenied.into(),
                ))
            },
            |_| panic!("unexpected retry"),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn releases_contended_record_and_rechecks_identity_after_wait() {
        for replace in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let current = root.path().join("live");
            let recovery = root.path().join(".retrobox-rollback-test");
            let previous = recovery.join("previous");
            fs::create_dir(&recovery).unwrap();
            fs::write(&current, b"new").unwrap();
            fs::write(&previous, b"old").unwrap();
            let path = recovery.join("exchange-v1");
            fs::write(
                &path,
                format!(
                    "{} {}\n",
                    identity(&previous).unwrap(),
                    identity(&current).unwrap()
                ),
            )
            .unwrap();
            let owner = fs::File::open(&path).unwrap();
            owner.try_lock().unwrap();
            let record = fs::File::open(&path).unwrap();
            let mut waited = false;
            retry_lock(
                || record.try_lock(),
                |_| {
                    assert!(!waited);
                    waited = true;
                    if replace {
                        fs::rename(&current, root.path().join("moved")).unwrap();
                        fs::write(&current, b"other").unwrap();
                    }
                    owner.unlock().unwrap();
                },
            )
            .unwrap();
            assert!(waited);
            let result = restore_locked(&current, &recovery, &record);
            if replace {
                assert!(result
                    .unwrap_err()
                    .to_string()
                    .contains("installation changed"));
                assert_eq!(fs::read(current).unwrap(), b"other");
            } else {
                result.unwrap();
                assert_eq!(fs::read(current).unwrap(), b"old");
            }
        }
    }

    #[test]
    fn interruption_either_side_of_exchange_is_recoverable_once() {
        for swapped in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let current = root.path().join("RetroBox.AppDir");
            let recovery = root.path().join(".retrobox-rollback-test");
            let previous = recovery.join("previous");
            for (dir, data) in [(&current, b"old"), (&previous, b"new")] {
                fs::create_dir_all(dir).unwrap();
                fs::write(dir.join("slot"), data).unwrap();
            }
            fs::write(
                recovery.join("exchange-v1"),
                format!(
                    "{} {}\n",
                    identity(&current).unwrap(),
                    identity(&previous).unwrap()
                ),
            )
            .unwrap();
            if swapped {
                rename(&current, &previous, true).unwrap();
            }
            for _ in 0..2 {
                restore_update(&current, &recovery).unwrap();
                assert_eq!(fs::read(current.join("slot")).unwrap(), b"old");
                assert_eq!(fs::read(previous.join("slot")).unwrap(), b"new");
            }
            fs::rename(&current, root.path().join("moved")).unwrap();
            fs::create_dir(&current).unwrap();
            assert!(restore_update(&current, &recovery).is_err());
        }
    }
}
