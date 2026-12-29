//! Explicit cartridge battery mapping for desktop WebDAV. Never enumerate the SRAM directory.
use super::{LocalFolderProvider, LocalSlotRef, SaveArtifact, SyncError, SyncProvider, WebDavProvider};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

pub const BATTERY_SLOT: u32 = 101;
pub const BATTERY_ID: &str = "nes-battery-v1";

pub fn supports_battery_platform(platform: &str) -> bool {
    matches!(
        platform,
        "nes"
            | "gb"
            | "gba"
            | "snes"
            | "megadrive"
            | "pce"
            | "sms"
            | "gg"
            | "atari2600"
            | "wonderswan"
            | "ngp"
            | "pcfx"
            | "segacd"
            | "32x"
            | "saturn"
            | "dreamcast"
            | "arcade"
            | "n64"
            | "gc"
            | "ps1"
            | "psp"
            | "nds"
            | "3ds"
    )
}

pub fn battery_game_id(platform: &str, hash: &str) -> Option<String> {
    (supports_battery_platform(platform)
        && hash.len() == 64
        && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| format!("{platform}-{}", &hash[..16]))
}

pub fn battery_core_id(platform: &str) -> String {
    if platform == "nes" {
        BATTERY_ID.to_owned()
    } else {
        format!("{platform}-battery-v1")
    }
}

pub fn nes_id(hash: &str) -> Option<String> {
    battery_game_id("nes", hash)
}

fn invalid() -> SyncError {
    io::Error::new(io::ErrorKind::InvalidData, "incompatible cartridge battery").into()
}

impl LocalFolderProvider {
    pub fn with_nes_battery(mut self, directory: PathBuf) -> Self {
        self.battery_dir = Some(directory);
        self
    }
}

impl WebDavProvider {
    pub fn with_nes_battery(mut self, directory: PathBuf) -> Self {
        self.local = self.local.with_nes_battery(directory);
        self
    }
}

fn parse_game_id(game: &str) -> Option<&str> {
    let (platform, hex) = game.split_once('-')?;
    (supports_battery_platform(platform)
        && hex.len() == 16
        && hex.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some(platform)
}

fn battery_path<'a>(dir: &Path, game: &'a str) -> Result<(PathBuf, &'a str), SyncError> {
    let platform = parse_game_id(game).ok_or_else(invalid)?;
    Ok((dir.join(format!("{game}.srm")), platform))
}

pub(super) fn has(dir: &Path, game: &str) -> bool {
    let Ok((path, _)) = battery_path(dir, game) else {
        return false;
    };
    fs::metadata(path)
        .map(|m| m.is_file() && (1..=2_097_152).contains(&m.len()))
        .unwrap_or(false)
}

pub(super) fn slot_info(dir: &Path, game: &str) -> Option<LocalSlotRef> {
    let (path, platform) = battery_path(dir, game).ok()?;
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || !(1..=2_097_152).contains(&meta.len()) {
        return None;
    }
    let updated_at = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0);
    Some(LocalSlotRef {
        game_id: game.to_owned(),
        slot: BATTERY_SLOT,
        updated_at,
        size_bytes: meta.len(),
        core_id: battery_core_id(platform),
    })
}

pub(super) fn delete(dir: &Path, game: &str) -> Result<bool, SyncError> {
    let (path, _) = battery_path(dir, game)?;
    if path.try_exists()? {
        fs::remove_file(path)?;
        return Ok(true);
    }
    Ok(false)
}

pub(super) fn read(dir: &Path, game: &str) -> Result<Option<SaveArtifact>, SyncError> {
    let (path, platform) = battery_path(dir, game)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    let mut file = fs::File::open(path)?;
    if !(1..=2_097_152).contains(&file.metadata()?.len()) {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes)?;
    let mut artifact = SaveArtifact::new(
        game,
        platform,
        &battery_core_id(platform),
        BATTERY_SLOT,
        bytes,
    );
    artifact.updated_at = retrobox_domain::save::save_time(file.metadata()?.modified()?);
    Ok(Some(artifact))
}
pub fn replace(
    directory: &Path,
    a: &SaveArtifact,
    backups: &LocalFolderProvider,
) -> Result<(), SyncError> {
    let (path, platform) = battery_path(directory, &a.game_id)?;
    if a.slot != BATTERY_SLOT
        || a.platform != platform
        || a.core_id != battery_core_id(platform)
        || a.bytes.is_empty()
        || a.bytes.len() > 2_097_152
        || super::hash_bytes(&a.bytes) != a.content_hash
    {
        return Err(invalid());
    }
    if let Some(old) = read(directory, &a.game_id)? {
        if old.bytes.len() != a.bytes.len() {
            return Err(invalid());
        }
        backups.backup_local(&old)?;
    }
    let dir = path.parent().ok_or_else(invalid)?;
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(&a.bytes)?;
    let stamp = std::time::Duration::from_micros(retrobox_domain::save::save_micros(a.updated_at));
    temp.as_file()
        .set_modified(UNIX_EPOCH.checked_add(stamp).ok_or_else(invalid)?)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn battery_uses_desktop_raw_path_and_preserves_displaced_save() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("sram");
        let dav = WebDavProvider::new(
            root.path(),
            "https://example.invalid",
            String::new(),
            String::new(),
            "test".into(),
        )
        .unwrap()
        .with_nes_battery(folder.clone());
        let id = nes_id(&"a".repeat(64)).unwrap();
        let save = |bytes| SaveArtifact::new(&id, "nes", BATTERY_ID, BATTERY_SLOT, bytes);
        assert!(!dav.has_local(&id, BATTERY_SLOT));
        dav.write_local(&save(vec![1, 2])).unwrap();
        assert!(dav.has_local(&id, BATTERY_SLOT));
        assert_eq!(
            dav.local_slot_info(&id, BATTERY_SLOT).map(|r| r.size_bytes),
            Some(2)
        );
        // Must never enumerate SRAM directory implicitly in list_local_slots.
        assert!(dav.list_local_slots().is_empty());
        assert_eq!(fs::read(folder.join(format!("{id}.srm"))).unwrap(), [1, 2]);
        assert!(dav.read_local("../bad", BATTERY_SLOT).is_err());
        assert!(dav.write_local(&save(vec![1])).is_err());
        dav.write_local(&save(vec![3, 4])).unwrap();
        assert_eq!(dav.list_backups().len(), 1);
        assert_eq!(
            dav.read_local(&id, BATTERY_SLOT).unwrap().unwrap().bytes,
            [3, 4]
        );
        dav.restore_backup(&dav.list_backups()[0].file_name)
            .unwrap();
        assert_eq!(fs::read(folder.join(format!("{id}.srm"))).unwrap(), [1, 2]);
        // Restoring once creates a single displaced backup (total 2 backups, never double-written).
        assert_eq!(dav.list_backups().len(), 2);
        assert!(dav.delete_local(&id, BATTERY_SLOT).unwrap());
        assert!(!dav.has_local(&id, BATTERY_SLOT));
    }

    #[test]
    fn local_provider_with_custom_sync_root_keeps_battery_backups_in_active_root() {
        let root = tempfile::tempdir().unwrap();
        let sram_dir = root.path().join("sram");
        let custom_sync = root.path().join("custom-sync");
        let provider = LocalFolderProvider::new(&custom_sync)
            .unwrap()
            .with_nes_battery(sram_dir.clone());
        let id = nes_id(&"b".repeat(64)).unwrap();
        let save = |bytes| SaveArtifact::new(&id, "nes", BATTERY_ID, BATTERY_SLOT, bytes);
        provider.write_local(&save(vec![10, 20])).unwrap();
        provider.write_local(&save(vec![30, 40])).unwrap();
        assert_eq!(provider.list_backups().len(), 1);
        provider
            .restore_backup(&provider.list_backups()[0].file_name)
            .unwrap();
        assert_eq!(fs::read(sram_dir.join(format!("{id}.srm"))).unwrap(), [10, 20]);
        assert_eq!(provider.list_backups().len(), 2);
        assert!(!root.path().join("backups").exists());
    }

    #[test]
    fn non_nes_cartridge_platforms_share_battery_sync_and_reject_mismatches() {
        let root = tempfile::tempdir().unwrap();
        let sram_dir = root.path().join("sram");
        let dav = LocalFolderProvider::new(root.path()).unwrap().with_nes_battery(sram_dir.clone());
        for plat in [
            "gb",
            "gba",
            "snes",
            "megadrive",
            "pce",
            "sms",
            "gg",
            "atari2600",
            "wonderswan",
            "ngp",
            "pcfx",
            "segacd",
            "32x",
            "saturn",
            "dreamcast",
            "arcade",
            "n64",
            "gc",
            "ps1",
            "psp",
            "nds",
            "3ds",
        ] {
            let hash = "c".repeat(64);
            let id = battery_game_id(plat, &hash).unwrap();
            let core = battery_core_id(plat);
            let save = SaveArtifact::new(&id, plat, &core, BATTERY_SLOT, vec![7, 8, 9]);
            dav.write_local(&save).unwrap();
            assert_eq!(fs::read(sram_dir.join(format!("{id}.srm"))).unwrap(), [7, 8, 9]);
            assert_eq!(
                dav.read_local(&id, BATTERY_SLOT).unwrap().unwrap().platform,
                plat
            );
            let wrong_plat = SaveArtifact::new(&id, "nes", &core, BATTERY_SLOT, vec![7, 8, 9]);
            assert!(dav.write_local(&wrong_plat).is_err());
        }
        assert!(battery_game_id("psv", &"c".repeat(64)).is_none());
    }
}
