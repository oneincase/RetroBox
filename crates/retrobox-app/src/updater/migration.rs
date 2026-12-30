// Offline first hop. Neither the GUI nor a cloud provider is opened here.
use super::{copy_preserved, install_io, sha256_file_hex, space, UpdateError};
use std::{fs, path::Path};

fn verify_tree(src: &Path, dst: &Path) -> Result<(), UpdateError> {
    let meta = src.symlink_metadata().map_err(install_io)?;
    if meta.is_dir() {
        let mut count = 0;
        for entry in fs::read_dir(src).map_err(install_io)? {
            let entry = entry.map_err(install_io)?;
            verify_tree(&entry.path(), &dst.join(entry.file_name()))?;
            count += 1;
        }
        if count == fs::read_dir(dst).map_err(install_io)?.count() {
            return Ok(());
        }
    } else if meta.is_file() && sha256_file_hex(src)? == sha256_file_hex(dst)? {
        return Ok(());
    }
    Err(UpdateError::Io("source changed during migration".into()))
}

pub fn migrate_rc1_data(source: &Path, destination: &Path) -> Result<(), UpdateError> {
    let bad = || {
        UpdateError::Io("select an RC1 data folder and a new, separate absolute destination".into())
    };
    if !source.is_absolute()
        || !destination.is_absolute()
        || destination.file_name().is_none()
        || !source.symlink_metadata().map_err(install_io)?.is_dir()
        || ![
            "library.tsv",
            "app-prefs-v1.json",
            "local",
            "core-saves",
            "sram",
            "saves",
        ]
        .iter()
        .any(|name| source.join(name).exists())
        || destination.symlink_metadata().is_ok()
    {
        return Err(bad());
    }
    let parent = destination.parent().ok_or_else(bad)?;
    let original = source.canonicalize().map_err(install_io)?;
    if parent
        .canonicalize()
        .map_err(install_io)?
        .starts_with(&original)
    {
        return Err(bad());
    }
    let bytes = space::size(source).map_err(install_io)?;
    space::require(parent, bytes).map_err(install_io)?;
    let tmp = tempfile::Builder::new()
        .prefix(".retrobox-migration-")
        .tempdir_in(parent)
        .map_err(install_io)?;
    let staged = tmp.path().join("data");
    copy_preserved(source, &staged)?;
    verify_tree(source, &staged)?;
    // Keep any prior installation and the original RC1 data intact.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    super::exchange::publish_new(&staged, destination).map_err(install_io)?;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fs::rename(staged, destination).map_err(install_io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rc1_migration_keeps_original_and_never_merges() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("旧 data");
        let new = dir.path().join("新 data");
        fs::create_dir_all(old.join("core-saves/wiiu/title")).unwrap();
        fs::create_dir_all(old.join("sram")).unwrap();
        let files = [
            "app-prefs-v1.json",
            "library.tsv",
            "core-saves/wiiu/title/slot",
            "sram/game.srm",
        ];
        for f in files {
            fs::write(old.join(f), f).unwrap();
        }
        assert!(migrate_rc1_data(&old, &old.join("nested")).is_err());
        migrate_rc1_data(&old, &new).unwrap();
        for f in files {
            assert_eq!(
                fs::read(old.join(f)).unwrap(),
                fs::read(new.join(f)).unwrap()
            );
        }
        fs::write(new.join("library.tsv"), b"newer").unwrap();
        assert!(migrate_rc1_data(&old, &new).is_err());
        assert_eq!(fs::read(new.join("library.tsv")).unwrap(), b"newer");
        assert_eq!(fs::read(old.join("library.tsv")).unwrap(), b"library.tsv");
    }

    #[test]
    fn rc1_slot_only_backup_is_a_valid_source() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("rc1");
        let new = dir.path().join("new");
        fs::create_dir_all(old.join("local")).unwrap();
        for ext in ["sav", "meta"] {
            fs::write(old.join(format!("local/nes-game_slot1.{ext}")), ext).unwrap();
        }
        migrate_rc1_data(&old, &new).unwrap();
        assert_eq!(
            fs::read(new.join("local/nes-game_slot1.sav")).unwrap(),
            b"sav"
        );
        assert_eq!(
            fs::read(new.join("local/nes-game_slot1.meta")).unwrap(),
            b"meta"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rc1_links_abort_before_publication() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old");
        fs::create_dir_all(old.join("saves")).unwrap();
        std::os::unix::fs::symlink(dir.path(), old.join("saves/link")).unwrap();
        let new = dir.path().join("new");
        assert!(migrate_rc1_data(&old, &new).is_err());
        assert!(!new.exists());
    }
}
