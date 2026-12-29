//! Single-writer offline storage. Each file contains both SaveArtifact metadata and payload.
use retrobox_domain::save::{hash_bytes, hash_file, SaveArtifact, AUTO_SLOT};
use retrobox_sync::sync::battery::battery_core_id;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const LIMIT: u64 = 512 * 1024 * 1024;
pub use retrobox_sync::sync::battery::BATTERY_SLOT as BATTERY;

// The payload has been flushed and verified before publication. Unix also
// supports syncing the parent directory. Windows needs a writable file handle.
fn persist_synced(tmp: NamedTempFile, path: &Path) -> Result<(), String> {
    let published = tmp.persist(path).map_err(|e| disk(e.error))?;
    #[cfg(unix)]
    {
        drop(published);
        File::open(path.parent().unwrap())
            .and_then(|dir| dir.sync_all())
            .map_err(disk)
    }
    #[cfg(not(unix))]
    published.sync_all().map_err(disk)
}

fn validate_key(platform: &str, game: &str) -> Result<(), String> {
    if crate::platforms::find(platform).is_none() {
        return Err(format!("不支持该平台存档: {platform}"));
    }
    if game.len() != 64 || !game.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("无效的游戏存档标识".into());
    }
    Ok(())
}

pub fn erase(root: &Path, platform: &str, game: &str) -> Result<(), String> {
    validate_key(platform, game)?;
    let dir = root.join("saves").join(platform).join(game);
    if !dir.try_exists().map_err(disk)? {
        return Ok(());
    }
    // Keep a partially removed set out of the next session, even on interruption.
    let tombstone = dir.with_extension("deleted");
    if tombstone.try_exists().map_err(disk)? {
        fs::remove_dir_all(&tombstone).map_err(disk)?;
    }
    fs::rename(dir, &tombstone).map_err(disk)?;
    fs::remove_dir_all(tombstone).map_err(disk)
}

pub fn delete_slot(root: &Path, platform: &str, game: &str, slot: u32) -> Result<bool, String> {
    validate_key(platform, game)?;
    if slot >= 10 && slot != AUTO_SLOT && slot != BATTERY {
        return Ok(false);
    }
    let dir = root.join("saves").join(platform).join(game);
    if !dir.try_exists().map_err(disk)? {
        return Ok(false);
    }
    let base = match slot {
        BATTERY => dir.join("battery"),
        0..=9 | AUTO_SLOT => dir.join(format!("slot-{slot}")),
        _ => return Ok(false),
    };
    let mut deleted = false;
    for path in [base.clone(), base.with_extension("prev")] {
        match fs::remove_file(&path) {
            Ok(()) => deleted = true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(disk(e)),
        }
    }
    Ok(deleted)
}

pub struct Store {
    dir: PathBuf,
    platform: String,
    game: String,
    core: String,
}

fn disk(e: io::Error) -> String {
    match e.kind() {
        io::ErrorKind::StorageFull => "空间不足，请清理后重试",
        _ => "存档读写失败，请重试",
    }
    .into()
}

impl Store {
    pub fn open(root: &Path, platform: &str, game: &str, core: &str) -> Result<Self, String> {
        validate_key(platform, game)?;
        let dir = root.join("saves").join(platform).join(game);
        let tombstone = dir.with_extension("deleted");
        if tombstone.try_exists().map_err(disk)? {
            fs::remove_dir_all(tombstone).map_err(disk)?;
        }
        fs::create_dir_all(&dir).map_err(disk)?;
        for entry in fs::read_dir(&dir).map_err(disk)? {
            let e = entry.map_err(disk)?;
            if e.file_name().to_string_lossy().starts_with(".pending-") {
                fs::remove_file(e.path()).map_err(disk)?;
            }
        }
        Ok(Self {
            dir,
            platform: platform.into(),
            game: game.into(),
            core: core.into(),
        })
    }

    fn path(&self, slot: u32) -> PathBuf {
        match slot {
            BATTERY => self.dir.join("battery"),
            0..=9 | AUTO_SLOT => self.dir.join(format!("slot-{slot}")),
            _ => unreachable!(),
        }
    }

    fn identity(&self, slot: u32) -> String {
        if slot == BATTERY {
            battery_core_id(&self.platform)
        } else {
            self.core.clone()
        }
    }

    fn decode(&self, slot: u32, data: &[u8]) -> Result<SaveArtifact, String> {
        let split = data
            .windows(2)
            .position(|x| x == b"\n\n")
            .ok_or("存档损坏")?;
        let meta = std::str::from_utf8(&data[..split]).map_err(|_| "存档损坏")?;
        let bytes = &data[split + 2..];
        let mut lines = meta.lines();
        if lines.next() != Some(&format!("game_id={}", self.game))
            || lines.next() != Some(&format!("platform={}", self.platform))
        {
            return Err("存档游戏或平台不匹配".into());
        }
        let core = lines
            .next()
            .and_then(|line| line.strip_prefix("core_id="))
            .ok_or("存档损坏")?;
        if !retrobox_domain::save::matches_save_core(slot, core, &self.identity(slot))
            || lines.next() != Some(&format!("slot={slot}"))
        {
            return Err("存档不兼容，已保留原件".into());
        }
        if bytes.is_empty() || lines.next() != Some(&format!("content_hash={}", hash_bytes(bytes)))
        {
            return Err("存档校验失败".into());
        }
        let updated_at = lines
            .next()
            .and_then(|line| line.strip_prefix("updated_at="))
            .and_then(|s| s.parse().ok())
            .ok_or("存档时间损坏")?;
        Ok(SaveArtifact {
            game_id: self.game.clone(),
            platform: self.platform.clone(),
            core_id: core.into(),
            slot,
            bytes: bytes.to_vec(),
            content_hash: hash_bytes(bytes),
            updated_at,
        })
    }

    fn read(&self, slot: u32, path: &Path) -> Result<Option<Vec<u8>>, String> {
        Ok(self.read_artifact(slot, path)?.map(|a| a.bytes))
    }

    pub fn artifact(&self, slot: u32) -> Result<Option<SaveArtifact>, String> {
        self.read_artifact(slot, &self.path(slot))
    }

    fn read_artifact(&self, slot: u32, path: &Path) -> Result<Option<SaveArtifact>, String> {
        match fs::metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(disk(e)),
            Ok(m) if m.len() > LIMIT => return Err("存档尺寸异常".into()),
            _ => {}
        }
        let bytes = fs::read(path).map_err(disk)?;
        self.decode(slot, &bytes).map(Some)
    }

    pub fn load(&self, slot: u32) -> Result<Option<Vec<u8>>, String> {
        let path = self.path(slot);
        match self.read(slot, &path) {
            Ok(Some(bytes)) => Ok(Some(bytes)),
            primary => match self.read(slot, &path.with_extension("prev"))? {
                Some(bytes) => Ok(Some(bytes)),
                None => primary,
            },
        }
    }

    // Never propagate an older fallback as if it were the current save.
    pub fn preserve(&self, slot: u32, bytes: Vec<u8>) -> Result<(), String> {
        let path = self
            .dir
            .join(format!("conflict-{slot}-{}", hash_bytes(&bytes)));
        if self.read(slot, &path).ok().flatten().as_ref() == Some(&bytes) {
            return Ok(());
        }
        let artifact = SaveArtifact::new(
            &self.game,
            &self.platform,
            &self.identity(slot),
            slot,
            bytes,
        );
        let mut tmp = NamedTempFile::with_prefix_in(".pending-", &self.dir).map_err(disk)?;
        writeln!(tmp, "{}", artifact.metadata()).map_err(disk)?;
        tmp.write_all(&artifact.bytes).map_err(disk)?;
        tmp.as_file().sync_all().map_err(disk)?;
        if self.read(slot, tmp.path())?.as_ref() != Some(&artifact.bytes) {
            return Err("冲突备份校验失败".into());
        }
        persist_synced(tmp, &path)
    }

    pub fn conflicts(&self, slot: u32) -> Result<Vec<String>, String> {
        let prefix = format!("conflict-{slot}-");
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.dir).map_err(disk)? {
            let name = item.map_err(disk)?.file_name();
            if let Some(h) = name.to_str().and_then(|s| s.strip_prefix(&prefix)) {
                if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
                    entries.push(h.to_owned());
                }
            }
        }
        entries.sort();
        Ok(entries)
    }

    pub fn restore_conflict(&self, slot: u32, digest: &str) -> Result<(), String> {
        if !self.conflicts(slot)?.iter().any(|v| v == digest) {
            return Err("找不到备份".into());
        }
        let bytes = self
            .read(slot, &self.dir.join(format!("conflict-{slot}-{digest}")))?
            .ok_or("备份已移除")?;
        if hash_bytes(&bytes) != digest {
            return Err("备份校验失败".into());
        }
        if let Some(old) = self.primary(slot)? {
            self.preserve(slot, old)?;
        }
        self.import_cloud(slot, bytes)
    }

    pub fn primary(&self, slot: u32) -> Result<Option<Vec<u8>>, String> {
        self.read(slot, &self.path(slot))
    }

    pub fn prefer_battery(&self) -> Result<bool, String> {
        let marker = self.dir.join("cloud-battery");
        if let (Some(battery), Ok(Some(auto))) = (self.artifact(BATTERY)?, self.artifact(AUTO_SLOT))
        {
            let saved = retrobox_domain::save::save_micros;
            if saved(battery.updated_at) != saved(auto.updated_at) {
                return Ok(saved(battery.updated_at) > saved(auto.updated_at));
            }
        }
        if !marker.try_exists().map_err(disk)? {
            return Ok(false);
        }
        let digest = fs::read_to_string(marker).map_err(disk)?;
        Ok(self
            .primary(BATTERY)?
            .is_some_and(|b| hash_bytes(&b) == digest))
    }

    pub fn import_cloud(&self, slot: u32, bytes: Vec<u8>) -> Result<(), String> {
        self.import_artifact(&SaveArtifact::new(
            &self.game,
            &self.platform,
            &self.identity(slot),
            slot,
            bytes,
        ))
    }

    pub fn import_artifact(&self, incoming: &SaveArtifact) -> Result<(), String> {
        let slot = incoming.slot;
        if slot == BATTERY {
            // Bind the preference to the new battery. A failed write cannot
            // suppress the old automatic state on the next launch.
            let mut tmp = NamedTempFile::with_prefix_in(".pending-", &self.dir).map_err(disk)?;
            tmp.write_all(incoming.content_hash.as_bytes())
                .map_err(disk)?;
            tmp.as_file().sync_all().map_err(disk)?;
            tmp.persist(self.dir.join("cloud-battery"))
                .map_err(|e| disk(e.error))?;
        }
        let mut artifact = incoming.clone();
        artifact.game_id = self.game.clone();
        self.persist(&artifact, |f, b| f.write_all(b))?;
        self.update_preference(slot)
    }

    pub fn commit(&self, slot: u32, bytes: Vec<u8>) -> Result<(), String> {
        self.write(slot, bytes, |f, b| f.write_all(b))?;
        self.update_preference(slot)
    }

    fn update_preference(&self, slot: u32) -> Result<(), String> {
        if slot == AUTO_SLOT {
            let marker = self.dir.join("cloud-battery");
            if marker.try_exists().map_err(disk)? {
                fs::remove_file(marker).map_err(disk)?;
            }
        }
        Ok(())
    }

    fn write(
        &self,
        slot: u32,
        bytes: Vec<u8>,
        writer: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> Result<(), String> {
        let mut artifact = SaveArtifact::new(
            &self.game,
            &self.platform,
            &self.identity(slot),
            slot,
            bytes,
        );
        if let Ok(Some(old)) = self.artifact(slot) {
            if old.content_hash == artifact.content_hash {
                return Ok(());
            }
            artifact.updated_at = artifact
                .updated_at
                .max(retrobox_domain::save::save_micros(old.updated_at).saturating_add(1));
        }
        self.persist(&artifact, writer)
    }

    fn persist(
        &self,
        artifact: &SaveArtifact,
        writer: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> Result<(), String> {
        let slot = artifact.slot;
        let path = self.path(slot);
        let old = self.read(slot, &path);
        let mut tmp = tempfile::Builder::new()
            .prefix(".pending-")
            .tempfile_in(&self.dir)
            .map_err(disk)?;
        writeln!(tmp, "{}", artifact.metadata()).map_err(disk)?;
        writer(tmp.as_file_mut(), &artifact.bytes).map_err(disk)?;
        tmp.as_file().sync_all().map_err(disk)?;
        if self.read(slot, tmp.path())?.as_ref() != Some(&artifact.bytes) {
            return Err("写入校验失败".into());
        }
        if path.try_exists().map_err(disk)? {
            // Never replace a valid fallback with a damaged or foreign primary.
            let backup = if old.is_err() {
                self.dir.join(format!(
                    "rejected-{}-{slot}",
                    hash_file(&path).map_err(disk)?
                ))
            } else {
                path.with_extension("prev")
            };
            let mut copy = NamedTempFile::with_prefix_in(".pending-", &self.dir).map_err(disk)?;
            io::copy(&mut File::open(&path).map_err(disk)?, copy.as_file_mut()).map_err(disk)?;
            copy.as_file().sync_all().map_err(disk)?;
            if hash_file(copy.path()).map_err(disk)? != hash_file(&path).map_err(disk)? {
                return Err("备份校验失败".into());
            }
            copy.persist(backup).map_err(|e| disk(e.error))?;
        }
        persist_synced(tmp, &path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn erase_only_removes_selected_progress() {
        let dir = tempfile::tempdir().unwrap();
        let open = |plat: &str, id: &str| {
            Store::open(dir.path(), plat, &id.repeat(64), "core").unwrap()
        };
        let first = open("nes", "a");
        let second = open("nes", "b");
        let third = open("gba", "a");
        first.commit(BATTERY, vec![1]).unwrap();
        first.commit(1, vec![2]).unwrap();
        second.commit(AUTO_SLOT, vec![3]).unwrap();
        third.commit(0, vec![9]).unwrap();
        erase(dir.path(), "nes", &first.game).unwrap();
        assert!(open("nes", "a").load(1).unwrap().is_none());
        assert!(open("nes", "a").load(BATTERY).unwrap().is_none());
        assert_eq!(second.load(AUTO_SLOT).unwrap(), Some(vec![3]));
        assert_eq!(third.load(0).unwrap(), Some(vec![9]));
    }

    #[test]
    fn interrupted_and_full_writes_keep_last_commit() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Store::open(dir.path(), "nes", &"a".repeat(64), "fceu@1").unwrap();
        let db = open();
        db.commit(AUTO_SLOT, vec![1, 2]).unwrap();
        let e = db
            .write(AUTO_SLOT, vec![3, 4], |f, b| {
                f.write_all(&b[..1])?;
                Err(io::ErrorKind::StorageFull.into())
            })
            .unwrap_err();
        assert!(e.contains("空间不足"));
        assert!(db
            .write(AUTO_SLOT, vec![3], |f, _| f.write_all(&[8]))
            .is_err());
        fs::write(db.dir.join(".pending-test"), [5]).unwrap();
        assert_eq!(open().load(AUTO_SLOT).unwrap(), Some(vec![1, 2]));
        assert!(!db.dir.join(".pending-test").exists());
    }
    #[test]
    fn fallback_survives_repeated_save_after_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(dir.path(), "gb", &"a".repeat(64), "gambatte@1").unwrap();
        for v in [1, 2, 2] {
            db.commit(0, vec![v]).unwrap();
        }
        for _ in 0..2 {
            fs::write(db.path(0), b"bad").unwrap();
            assert_eq!(db.load(0).unwrap(), Some(vec![1]));
            db.commit(0, vec![4]).unwrap();
        }
    }
    #[test]
    fn slots_hash_version_and_battery_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let open = |c: &str| Store::open(dir.path(), "nes", &"a".repeat(64), c).unwrap();
        let db = open("fceu@1");
        db.commit(0, vec![1]).unwrap();
        db.commit(BATTERY, vec![2]).unwrap();
        let other = open("fceu@2");
        assert_eq!(other.load(0).unwrap(), Some(vec![1]));
        assert!(open("different@2").load(0).is_err());
        assert_eq!(other.load(BATTERY).unwrap(), Some(vec![2]));
        fs::copy(db.path(0), db.path(1)).unwrap();
        assert!(db.load(1).is_err());
        let foreign = Store::open(dir.path(), "nes", &"b".repeat(64), "fceu@1").unwrap();
        fs::copy(db.path(0), foreign.path(0)).unwrap();
        assert!(foreign.load(0).is_err());

        db.commit(2, vec![7, 8]).unwrap();
        assert!(delete_slot(dir.path(), "nes", &"a".repeat(64), 2).unwrap());
        assert_eq!(db.load(2).unwrap(), None);
        assert!(!delete_slot(dir.path(), "nes", &"a".repeat(64), 2).unwrap());
    }

    #[test]
    fn stage2_and_stage3_platforms_open_save_and_erase_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let hash = "d".repeat(64);
        for plat in [
            "pcfx", "segacd", "32x", "saturn", "dreamcast", "gc", "3ds", "ps2", "wiiu", "psv",
            "flash", "java",
        ] {
            let db = Store::open(dir.path(), plat, &hash, "core@v1").unwrap();
            db.commit(BATTERY, vec![11, 22]).unwrap();
            db.commit(AUTO_SLOT, vec![33, 44]).unwrap();
            assert_eq!(db.load(BATTERY).unwrap(), Some(vec![11, 22]));
            assert_eq!(db.load(AUTO_SLOT).unwrap(), Some(vec![33, 44]));
            erase(dir.path(), plat, &hash).unwrap();
        }
        assert!(Store::open(dir.path(), "unknown-plat", &hash, "core@v1").is_err());
        assert!(Store::open(dir.path(), "saturn", "bad-hash", "core@v1").is_err());
    }
}
