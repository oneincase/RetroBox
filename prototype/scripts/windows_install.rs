// Standalone helper built with rustc. Both NSIS and the portable updater run it
// from outside the installed program files after the old application exits.
#![cfg_attr(windows, windows_subsystem = "windows")]
#[path = "../../crates/retrobox-app/src/updater/probe.rs"]
mod probe;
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
    if portable || fs::read_dir(dst)?.next().is_some() {
        if !regular(&dst.join("RetroBox.exe"))?
            || regular(&dst.join("portable.txt"))? != portable
            || regular(&dst.join("uninstall.exe"))? == portable
            || metadata(&dst.join("unins000.exe"))?.is_some()
        {
            return Err(invalid("unknown or mixed installation"));
        }
    }
    let next = work.join("next");
    let previous = work.join("previous");
    fs::create_dir(&next)?;
    fs::create_dir(&previous)?;
    let mut journal = fs::File::create_new(work.join("transaction.txt"))?;
    writeln!(journal, "target {}", dst.display())?;
    // Finish copying every payload and backup before any live file is replaced.
    for rel in &files {
        parents(dst, rel, &mut dirs)?;
        parents(&next, rel, &mut dirs)?;
        let live = dst.join(rel);
        if let Some(m) = metadata(&live)? {
            if !m.is_file() {
                return Err(invalid("file collision"));
            }
            parents(&previous, rel, &mut dirs)?;
            fs::copy(&live, previous.join(rel))?;
            writeln!(journal, "replace {}", rel.display())?;
        } else {
            writeln!(journal, "add {}", rel.display())?;
        }
        fs::copy(src.join(rel), next.join(rel))?;
    }
    writeln!(journal, "applying")?;
    journal.sync_all()?;
    let mut done = 0;
    let result = (|| {
        for rel in &files {
            fs::rename(next.join(rel), dst.join(rel))?;
            done += 1;
        }
        writeln!(journal, "checking-ui")?;
        journal.sync_all()?;
        launch()
    })();
    if let Err(error) = result {
        let mut failed = false;
        for rel in files[..done].iter().rev() {
            let old = previous.join(rel);
            let restore = if old.try_exists().unwrap_or(true) {
                fs::copy(&old, next.join(rel))
                    .and_then(|_| fs::rename(next.join(rel), dst.join(rel)))
            } else {
                fs::remove_file(dst.join(rel))
            };
            if let Err(e) = restore {
                failed = true;
                let _ = writeln!(journal, "restore failed {} {e}", rel.display());
            }
        }
        let _ = writeln!(
            journal,
            "{}",
            if failed {
                "recovery required"
            } else {
                "restored"
            }
        );
        return Err(error);
    }
    dirs.0.clear();
    let _ = writeln!(journal, "complete");
    Ok(())
}

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let portable = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("portable") => true,
        Some("installer") => false,
        _ => return Err(invalid("mode")),
    };
    let dst = PathBuf::from(args.next().ok_or_else(|| invalid("destination"))?);
    let version = args
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or_else(|| invalid("version"))?;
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
    let result = install(src, &dst, &work, portable, || {
        probe::verify(&app, &version)?;
        if portable {
            Command::new(&app).current_dir(&dst).spawn()?;
        }
        Ok(())
    });
    if let Err(e) = &result {
        let _ = fs::write(work.join("error.txt"), e.to_string());
    }
    result
}
