// Standalone helper built with rustc. Both NSIS and the portable updater run it
// from outside the installed program files after the old application exits.
#![cfg_attr(windows, windows_subsystem = "windows")]
#[path = "../../crates/retrobox-app/src/updater/probe.rs"]
mod probe;
mod windows_recovery;
use windows_recovery::{check_path, flush_copy, recover, PENDING};
#[cfg(windows)]
#[path = "../../crates/retrobox-app/src/updater/space.rs"]
mod space;
use std::{
    env, fs, io,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

fn invalid(msg: &str) -> io::Error {
    io::Error::other(msg)
}

fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(m) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 {
                    return Err(invalid("reparse point"));
                }
            }
            if m.is_symlink() {
                return Err(invalid("linked path"));
            }
            Ok(Some(m))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn collect(root: &Path, rel: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(root.join(rel))? {
        let entry = entry?;
        let name = entry.file_name();
        let path = rel.join(&name);
        let m = metadata(&entry.path())?.ok_or_else(|| invalid("missing payload"))?;
        if rel.as_os_str().is_empty() {
            let name = name.to_str().ok_or_else(|| invalid("unexpected payload"))?;
            match name {
                "portable.txt" | "install-helper.exe" if m.is_file() => continue,
                "RetroBox.exe" | "uninstall.exe" | "THIRD_PARTY.md" | "LICENSE" if m.is_file() => {}
                "cores" | "bios" | "licenses" | "jre" if m.is_dir() => {}
                _ => return Err(invalid("unexpected top-level payload")),
            }
        }
        if m.is_dir() {
            collect(root, &path, files)?;
        } else if m.is_file() {
            files.push(path);
        } else {
            return Err(invalid("special file"));
        }
    }
    Ok(())
}

#[derive(Default)]
struct NewDirs(Vec<PathBuf>);

impl Drop for NewDirs {
    fn drop(&mut self) {
        for dir in self.0.iter().rev() {
            // Never recursively delete an installation or user files.
            let _ = fs::remove_dir(dir);
        }
    }
}

fn parents(base: &Path, rel: &Path, made: &mut NewDirs) -> io::Result<()> {
    let mut dir = base.to_owned();
    for part in rel.parent().unwrap().components() {
        dir.push(part);
        match metadata(&dir)? {
            Some(m) if m.is_dir() => {}
            None => {
                fs::create_dir(&dir)?;
                made.0.push(dir.clone());
            }
            _ => return Err(invalid("invalid destination directory")),
        }
    }
    Ok(())
}

fn install(
    src: &Path,
    dst: &Path,
    work: &Path,
    portable: bool,
    verify: impl FnOnce() -> io::Result<()>,
    launch: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let regular = |p: &Path| -> io::Result<bool> { Ok(metadata(p)?.is_some_and(|m| m.is_file())) };
    if !regular(&src.join("RetroBox.exe"))?
        || regular(&src.join("portable.txt"))? != portable
        || regular(&src.join("uninstall.exe"))? == portable
    {
        return Err(invalid("wrong installation payload"));
    }
    let mut dirs = NewDirs::default();
    let mut files = Vec::new();
    collect(src, Path::new(""), &mut files)?;
    files.sort();
    if metadata(dst)?.is_none() {
        fs::create_dir(dst)?;
        dirs.0.push(dst.to_owned());
    }
    if !metadata(dst)?.is_some_and(|m| m.is_dir()) {
        return Err(invalid("invalid destination"));
    }
    recover(dst, &files)?;
    if portable || fs::read_dir(dst)?.next().is_some() {
        if !regular(&dst.join("RetroBox.exe"))?
            || regular(&dst.join("portable.txt"))? != portable
            || regular(&dst.join("uninstall.exe"))? == portable
            || metadata(&dst.join("unins000.exe"))?.is_some()
        {
            return Err(invalid("unknown or mixed installation"));
        }
    }
    #[cfg(windows)]
    {
        let mut bytes = space::size(src)?;
        for rel in &files {
            check_path(dst, rel)?;
            if let Some(m) = metadata(&dst.join(rel))? {
                bytes = bytes.saturating_add(m.len());
            }
        }
        space::require(work, bytes)?;
    }
    let _reserve = windows_recovery::Reserve::allocate(work)?;
    let next = work.join("next");
    let previous = work.join("previous");
    fs::create_dir(&next)?;
    fs::create_dir(&previous)?;
    let mut journal = fs::File::create_new(work.join("transaction.txt"))?;
    writeln!(journal, "target {}", dst.display())?;
    // Finish copying every payload and backup before any live file is replaced.
    for rel in &files {
        check_path(dst, rel)?;
        parents(&next, rel, &mut dirs)?;
        let live = dst.join(rel);
        if let Some(m) = metadata(&live)? {
            if !m.is_file() {
                return Err(invalid("file collision"));
            }
            parents(&previous, rel, &mut dirs)?;
            flush_copy(&live, &previous.join(rel))?;
            writeln!(journal, "replace {}", rel.display())?;
        } else {
            writeln!(journal, "add {}", rel.display())?;
        }
        flush_copy(&src.join(rel), &next.join(rel))?;
    }
    writeln!(journal, "applying")?;
    journal.sync_all()?;
    let pending = dst.join(PENDING);
    let marker = work.join("pending");
    let mut ticket = fs::File::create_new(&marker)?;
    write!(ticket, "{}", work.file_name().unwrap().to_string_lossy())?;
    ticket.sync_all()?;
    drop(ticket);
    fs::rename(marker, &pending)?;
    let result = (|| {
        for rel in &files {
            parents(dst, rel, &mut dirs)?;
            fs::rename(next.join(rel), dst.join(rel))?;
        }
        writeln!(journal, "checking-ui")?;
        journal.sync_all()?;
        verify()?;
        let committed = work.join("committed");
        fs::rename(&pending, &committed)?;
        if let Err(e) = launch() {
            fs::rename(committed, &pending)?;
            return Err(e);
        }
        Ok(())
    })();
    if let Err(error) = result {
        if let Err(restore) = recover(dst, &files) {
            dirs.0.clear();
            let _ = writeln!(journal, "recovery required {restore}");
            return Err(io::Error::other(format!(
                "{error}; recovery required: {restore}"
            )));
        }
        let _ = writeln!(journal, "restored");
        return Err(error);
    }
    dirs.0.clear();
    let _ = writeln!(journal, "complete");
    Ok(())
}

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let mode = args.next();
    let portable = match mode.as_deref().and_then(|s| s.to_str()) {
        Some("portable" | "recover") => true,
        Some("installer") => false,
        _ => return Err(invalid("mode")),
    };
    let dst = PathBuf::from(args.next().ok_or_else(|| invalid("destination"))?);
    let exe = env::current_exe()?;
    let src = exe.parent().unwrap();
    let parent = dst
        .parent()
        .filter(|_| dst.is_absolute())
        .ok_or_else(|| invalid("install parent"))?;
    fs::create_dir_all(parent)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(parent.join(".retrobox-install.lock"))?;
    lock.try_lock()?;
    if mode.as_deref() == Some("recover".as_ref()) {
        if !metadata(&dst)?.is_some_and(|m| m.is_dir()) {
            return Err(invalid("missing installation"));
        }
        let mut files = Vec::new();
        collect(src, Path::new(""), &mut files)?;
        files.sort();
        return recover(&dst, &files);
    }
    let version = args
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or_else(|| invalid("version"))?;
    let work = parent.join(format!(
        ".retrobox-rollback-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&work)?;
    let app = dst.join("RetroBox.exe");
    let result = install(
        src,
        &dst,
        &work,
        portable,
        || probe::verify(&app, &version),
        || {
            if portable {
                Command::new(&app).current_dir(&dst).spawn()?;
            }
            Ok(())
        },
    );
    if let Err(e) = &result {
        let _ = fs::write(work.join("error.txt"), e.to_string());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    #[ignore = "requires isolated NTFS image from test-windows-ntfs.ps1"]
    fn ntfs_disk_full() {
        let root = PathBuf::from(env::var_os("RB_VHD_ROOT").unwrap());
        assert!(root.is_absolute() && root.is_dir());
        let src = root.join("payload");
        let dst = root.join("RetroBox");
        let work = root.join(".retrobox-rollback-20-1");
        let filler = root.join("fill.bin");
        if env::var("RB_VHD_PHASE").unwrap() == "interrupt" {
            fs::create_dir(&work).unwrap();
            for dir in [&src, &dst] {
                fs::create_dir_all(dir.join("cores")).unwrap();
                fs::write(dir.join("portable.txt"), b"portable").unwrap();
            }
            fs::write(src.join("RetroBox.exe"), b"new").unwrap();
            fs::write(src.join("cores/extra.dll"), b"added").unwrap();
            fs::write(dst.join("RetroBox.exe"), b"previous").unwrap();
            fs::create_dir(dst.join("data")).unwrap();
            fs::write(dst.join("data/slot"), b"player").unwrap();
            install(
                &src,
                &dst,
                &work,
                true,
                || {
                    assert_eq!(fs::read(dst.join("RetroBox.exe")).unwrap(), b"new");
                    let mut output = fs::File::create_new(&filler).unwrap();
                    let block = vec![0xa5u8; 64 * 1024];
                    // Hard cap even if a test configuration is broken.
                    for _ in 0..(161 * 16) {
                        if let Err(e) = output.write_all(&block) {
                            assert_eq!(e.raw_os_error(), Some(112));
                            drop(output);
                            std::process::exit(33);
                        }
                    }
                    panic!("volume did not report ERROR_DISK_FULL");
                },
                || Ok(()),
            )
            .unwrap();
            unreachable!();
        }
        assert_eq!(env::var("RB_VHD_PHASE").unwrap(), "restore");
        assert!(dst.join(PENDING).is_file());
        assert!(work.join("rollback-space").is_file());
        assert!(fs::metadata(&filler).unwrap().len() > 0);
        let mut files = Vec::new();
        collect(&src, Path::new(""), &mut files).unwrap();
        files.sort();
        recover(&dst, &files).unwrap();
        recover(&dst, &files).unwrap();
        assert_eq!(fs::read(dst.join("RetroBox.exe")).unwrap(), b"previous");
        assert!(!dst.join("cores/extra.dll").exists());
        assert!(!dst.join(PENDING).exists());
        assert!(!work.join("rollback-space").exists());
        assert_eq!(fs::read(dst.join("data/slot")).unwrap(), b"player");
        fs::remove_file(filler).unwrap();
        let retry = root.join(".retrobox-rollback-20-2");
        fs::create_dir(&retry).unwrap();
        install(&src, &dst, &retry, true, || Ok(()), || Ok(())).unwrap();
        assert_eq!(fs::read(dst.join("RetroBox.exe")).unwrap(), b"new");
        assert_eq!(fs::read(dst.join("data/slot")).unwrap(), b"player");
        fs::write(root.join("verified"), b"ok").unwrap();
    }

    #[test]
    fn interrupted_upgrade() {
        let child = env::var_os("RB_RECOVERY_TEST_ROOT");
        let root = child.as_ref().map(PathBuf::from).unwrap_or_else(|| {
            env::temp_dir().join(format!(
                "retrobox-replay-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
        });
        let src = root.join("payload");
        let dst = root.join("中文 portable");
        let work = root.join(".retrobox-rollback-1-1");
        if child.is_some() {
            install(
                &src,
                &dst,
                &work,
                true,
                || std::process::exit(33),
                || Ok(()),
            )
            .unwrap();
            unreachable!();
        }
        fs::create_dir(&root).unwrap();
        fs::create_dir(&work).unwrap();
        for dir in [&src, &dst] {
            fs::create_dir_all(dir.join("cores")).unwrap();
            fs::write(dir.join("portable.txt"), b"portable").unwrap();
        }
        fs::write(dst.join("RetroBox.exe"), b"old").unwrap();
        fs::write(dst.join("save"), b"mine").unwrap();
        fs::write(src.join("RetroBox.exe"), b"new").unwrap();
        fs::write(src.join("cores/added.dll"), b"new").unwrap();
        let status = Command::new(env::current_exe().unwrap())
            .env("RB_RECOVERY_TEST_ROOT", &root)
            .args(["--exact", "tests::interrupted_upgrade"])
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(33));
        let mut files = Vec::new();
        collect(&src, Path::new(""), &mut files).unwrap();
        files.sort();
        assert!(recover(&dst, &files[..1]).is_err());
        assert!(dst.join(PENDING).exists());
        // Second interruption after the candidate was moved aside.
        fs::rename(dst.join("RetroBox.exe"), work.join("next/RetroBox.exe")).unwrap();
        for _ in 0..2 {
            recover(&dst, &files).unwrap();
        }
        assert_eq!(fs::read(dst.join("RetroBox.exe")).unwrap(), b"old");
        assert!(!dst.join("cores/added.dll").exists());
        let retry = root.join(".retrobox-rollback-1-2");
        fs::create_dir(&retry).unwrap();
        let err = install(
            &src,
            &dst,
            &retry,
            true,
            || Err(io::ErrorKind::StorageFull.into()),
            || Ok(()),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        assert_eq!(fs::read(dst.join("RetroBox.exe")).unwrap(), b"old");
        assert_eq!(fs::read(dst.join("save")).unwrap(), b"mine");
        assert!(!dst.join(PENDING).exists());
        fs::remove_dir_all(root).unwrap();
    }
}
