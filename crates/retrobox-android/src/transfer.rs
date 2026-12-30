//! The network sees desktop IDs and allowlisted payloads, never private paths or ROMs.
use crate::saves::{Store, BATTERY};
use retrobox_domain::save::{hash_bytes, SaveArtifact, AUTO_SLOT};
use retrobox_sync::sync::{battery::battery_core_id, SyncError, SyncProvider};
use std::io;

pub struct Mobile<P> {
    pub remote: P,
    pub local: Store,
    pub platform: String,
    pub game: String,
    pub core: String,
    pub slot: u32,
    pub size: usize,
}

fn invalid() -> SyncError {
    io::Error::new(io::ErrorKind::InvalidData, "incompatible save").into()
}
fn disk(message: String) -> SyncError {
    io::Error::other(message).into()
}

pub fn game_id(platform: &str, hash: &str) -> Option<String> {
    (crate::platforms::find(platform).is_some()
        && hash.len() == 64
        && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| format!("{platform}-{}", &hash[..16]))
}

impl<P: SyncProvider> Mobile<P> {
    fn check(&self, id: &str, slot: u32) -> Result<(), SyncError> {
        if slot != self.slot
            || !matches!(slot, 0..=9 | AUTO_SLOT | BATTERY)
            || self.size == 0
            || game_id(&self.platform, &self.game).as_deref() != Some(id)
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn identity(&self) -> String {
        if self.slot == BATTERY {
            battery_core_id(&self.platform)
        } else {
            self.core.clone()
        }
    }
    fn validate(&self, a: &SaveArtifact) -> Result<(), SyncError> {
        self.check(&a.game_id, a.slot)?;
        if a.platform != self.platform
            || !retrobox_domain::save::matches_save_core(a.slot, &a.core_id, &self.identity())
            || a.bytes.is_empty()
            || (a.slot == BATTERY && a.bytes.len() != self.size)
            || hash_bytes(&a.bytes) != a.content_hash
        {
            return Err(invalid());
        }
        Ok(())
    }
}
impl<P: SyncProvider> SyncProvider for Mobile<P> {
    fn read_local(&self, id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError> {
        self.check(id, slot)?;
        let Some(mut a) = self.local.artifact(slot).map_err(disk)? else {
            return Ok(None);
        };
        a.game_id = id.to_owned();
        self.validate(&a)?;
        Ok(Some(a))
    }
    fn read_remote(&self, id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError> {
        self.check(id, slot)?;
        let a = self.remote.read_remote(id, slot)?;
        if let Some(remote) = &a {
            self.validate(remote)?;
        }
        Ok(a)
    }
    fn write_local(&self, a: &SaveArtifact) -> Result<(), SyncError> {
        self.validate(a)?;
        if let Some(old) = self.read_local(&a.game_id, a.slot)? {
            if old.content_hash != a.content_hash {
                self.backup_local(&old)?;
            }
        }
        self.local.import_artifact(a).map_err(disk)
    }
    fn write_remote(&self, a: &SaveArtifact) -> Result<(), SyncError> {
        self.validate(a)?;
        self.remote.write_remote(a)
    }
    fn backup_local(&self, a: &SaveArtifact) -> Result<(), SyncError> {
        self.validate(a)?;
        self.local.preserve(a.slot, a.bytes.clone()).map_err(disk)
    }
}

/// The Android host puts each game's core directory under its full ROM digest.
/// Use the same RBDS archive and slot as the desktop, never a whole emulator directory.
pub fn sync_native<P: SyncProvider>(
    root: &std::path::Path,
    rom: &std::path::Path,
    platform: &str,
    hash: &str,
    provider: P,
) -> Result<retrobox_sync::sync::SyncStatus, SyncError> {
    let id = game_id(platform, hash).ok_or_else(invalid)?;
    let core = match platform {
        "wiiu" => "cemu",
        "psv" => "vita3k",
        _ => return Err(invalid()),
    };
    let dir = root.join("core-saves").join(platform).join(hash);
    let hint = retrobox_library::catalog::extract_scoped_title_id(rom, platform);
    let hint = hint.as_deref();
    retrobox_save::resolve_scoped_title_id(platform, rom, hint).ok_or_else(invalid)?;
    let engine = retrobox_sync::sync::SyncEngine::new(provider);
    retrobox_save::flush_disk_scoped_save_to_engine(&engine, &dir, platform, rom, hint, &id, core)
        .map_err(|e| disk(e.to_string()))?;
    let status = retrobox_save::sync_latest(&engine, &id, retrobox_domain::save::NATIVE_SAVE_SLOT)?;
    retrobox_save::prepare_scoped_save_before_launch(&engine, &dir, platform, rom, hint, &id, core)
        .map_err(|e| disk(e.to_string()))?;
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_sync::sync::{ConflictChoice, LocalFolderProvider, SyncEngine, SyncStatus};
    #[test]
    fn independent_offline_changes_require_a_current_decision_and_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let game = "a".repeat(64);
        let id = game_id("nes", &game).unwrap();
        let remote = LocalFolderProvider::new(tmp.path().join("desktop")).unwrap();
        let local = || Store::open(tmp.path(), "nes", &game, "core@v1").unwrap();
        let make = |data| SaveArtifact::new(&id, "nes", "core@v1", 0, vec![data]);
        let engine = SyncEngine::new(Mobile {
            remote: remote.clone(),
            local: local(),
            platform: "nes".into(),
            game: game.clone(),
            core: "core@v1".into(),
            slot: 0,
            size: 1,
        });
        local().commit(0, vec![1]).unwrap();
        remote.write_remote(&make(2)).unwrap();
        assert_eq!(engine.sync(&id, 0, None).unwrap(), SyncStatus::Conflict);
        assert_eq!(local().primary(0).unwrap(), Some(vec![1]));
        remote.write_remote(&make(3)).unwrap();
        assert!(matches!(
            engine.sync(&id, 0, Some(ConflictChoice::UseRemote)),
            Err(SyncError::Changed)
        ));
        assert_eq!(engine.sync(&id, 0, None).unwrap(), SyncStatus::Conflict);
        engine
            .sync(&id, 0, Some(ConflictChoice::UseRemote))
            .unwrap();
        assert_eq!(local().primary(0).unwrap(), Some(vec![3]));
        local().commit(0, vec![4]).unwrap();
        assert_eq!(engine.sync(&id, 0, None).unwrap(), SyncStatus::Conflict);
        engine
            .sync(&id, 0, Some(ConflictChoice::KeepLocal))
            .unwrap();
        assert_eq!(local().conflicts(0).unwrap().len(), 2);
        local().restore_conflict(0, &hash_bytes(&[1])).unwrap();
        assert_eq!(local().primary(0).unwrap(), Some(vec![1]));
        assert_eq!(remote.read_remote(&id, 0).unwrap().unwrap().bytes, [4]);
    }
    #[test]
    fn blocked_slots_and_wrong_core_and_platform_never_replace_local_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let game = "b".repeat(64);
        let id = game_id("gba", &game).unwrap();
        let remote = LocalFolderProvider::new(tmp.path().join("remote")).unwrap();
        remote
            .write_remote(&SaveArtifact::new(&id, "gba", "old", 0, vec![7]))
            .unwrap();
        let local = Store::open(tmp.path(), "gba", &game, "mgba@1").unwrap();
        let mobile = Mobile {
            remote,
            local,
            platform: "gba".into(),
            game,
            core: "mgba@1".into(),
            slot: 0,
            size: 1,
        };
        assert!(mobile.read_remote(&id, 0).is_err());
        assert!(mobile.read_local(&id, 100).is_err());
        assert!(mobile.read_local("nes-0000000000000000", 0).is_err());
        assert!(mobile.local.primary(0).unwrap().is_none());
        mobile.local.import_cloud(BATTERY, vec![1]).unwrap();
        assert!(mobile.local.prefer_battery().unwrap());
        mobile.local.commit(AUTO_SLOT, vec![2]).unwrap();
        assert!(!mobile.local.prefer_battery().unwrap());
    }

    #[test]
    fn cross_build_roundtrip_keeps_recorded_time_and_original_core() {
        let tmp = tempfile::tempdir().unwrap();
        let game = "a".repeat(64);
        let id = game_id("nes", &game).unwrap();
        let pc = LocalFolderProvider::new(tmp.path().join("desktop")).unwrap();
        let desktop = SyncEngine::new(pc.clone());
        let store = || Store::open(tmp.path(), "nes", &game, "FCEUmm@old").unwrap();
        for slot in (0..=9).chain([AUTO_SLOT, BATTERY]) {
            let mobile = SyncEngine::new(Mobile {
                remote: pc.clone(),
                local: store(),
                platform: "nes".into(),
                game: game.clone(),
                core: "FCEUmm@old".into(),
                slot,
                size: 2,
            });
            let core = if slot == BATTERY {
                "nes-battery-v1"
            } else {
                "FCEUmm@new"
            };
            let mut seed = SaveArtifact::new(
                &id,
                "nes",
                core,
                slot,
                if slot == BATTERY {
                    vec![1, 2]
                } else {
                    vec![1, 2, 3, 4]
                },
            );
            seed.updated_at = 1_700_000_000;
            desktop.save_local(&seed).unwrap();
            desktop.sync_latest(&id, slot).unwrap();
            mobile.sync_latest(&id, slot).unwrap();
            let original = store().artifact(slot).unwrap().unwrap();
            assert_eq!(original.bytes, seed.bytes);
            assert_eq!(original.updated_at, seed.updated_at);
            assert_eq!(original.core_id, core);
            store().commit(slot, vec![3, 4]).unwrap();
            let next = store().artifact(slot).unwrap().unwrap();
            mobile.sync_latest(&id, slot).unwrap();
            desktop.sync_latest(&id, slot).unwrap();
            assert_eq!(
                desktop.load_local(&id, slot).unwrap().unwrap().bytes,
                [3, 4]
            );
            // A stale upload attempted after a restart must lose, even from the newer core.
            desktop.save_local(&seed).unwrap();
            desktop.sync_latest(&id, slot).unwrap();
            mobile.sync_latest(&id, slot).unwrap();
            let winner = pc.read_remote(&id, slot).unwrap().unwrap();
            assert_eq!(winner.updated_at, next.updated_at);
            assert_eq!(winner.bytes, [3, 4]);
            assert_eq!(
                desktop.load_local(&id, slot).unwrap().unwrap().bytes,
                winner.bytes
            );
        }
    }

    #[test]
    fn native_directory_roundtrip_rejects_damaged_remote_without_touching_disk() {
        use retrobox_domain::save::NATIVE_SAVE_SLOT;
        for (platform, title, core) in [
            ("psv", "PCSA00017", "vita3k"),
            ("wiiu", "0005000010123400", "cemu"),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let game = "d".repeat(64);
            let id = game_id(platform, &game).unwrap();
            let rom = root.join(format!("demo [{title}].zip"));
            let dir = root.join("core-saves").join(platform).join(&game);
            let save = retrobox_save::scoped_save_dir(&dir, platform, title).unwrap();
            std::fs::create_dir_all(&save).unwrap();
            std::fs::write(save.join("progress"), b"A").unwrap();
            let pc = LocalFolderProvider::new(root.join("cloud")).unwrap();
            let run = || sync_native(root, &rom, platform, &game, pc.clone());
            assert_eq!(run().unwrap(), SyncStatus::Synced);
            let mut b = pc.read_remote(&id, NATIVE_SAVE_SLOT).unwrap().unwrap();
            assert_eq!(b.core_id, core);
            let other = root.join("other");
            std::fs::create_dir_all(&other).unwrap();
            std::fs::write(other.join("progress"), b"B").unwrap();
            b.bytes = retrobox_save::encode_scoped_dir(&other).unwrap().unwrap();
            b.content_hash = hash_bytes(&b.bytes);
            b.updated_at += 1;
            pc.write_remote(&b).unwrap();
            run().unwrap();
            assert_eq!(std::fs::read(save.join("progress")).unwrap(), b"B");
            b.bytes = vec![1, 2, 3];
            b.content_hash = hash_bytes(&b.bytes);
            b.updated_at += 1;
            pc.write_remote(&b).unwrap();
            assert!(run().is_err());
            assert_eq!(std::fs::read(save.join("progress")).unwrap(), b"B");
        }
    }

    #[test]
    fn imported_clock_ahead_does_not_reverse_followup_edits_or_promote_old_auto() {
        let dir = tempfile::tempdir().unwrap();
        let game = "a".repeat(64);
        let store = Store::open(dir.path(), "nes", &game, "core@new").unwrap();
        let mut ram = SaveArtifact::new(&game, "nes", "nes-battery-v1", BATTERY, vec![7]);
        ram.updated_at += 60_000_000;
        store.import_artifact(&ram).unwrap();
        let auto = SaveArtifact::new(&game, "nes", "core@old", AUTO_SLOT, vec![1]);
        store.import_artifact(&auto).unwrap();
        assert!(store.prefer_battery().unwrap());
        store.commit(BATTERY, vec![8]).unwrap();
        assert!(store.artifact(BATTERY).unwrap().unwrap().updated_at > ram.updated_at);
        let id = game_id("nes", &game).unwrap();
        let pc = SyncEngine::new(LocalFolderProvider::new(dir.path().join("pc")).unwrap());
        let mut save = SaveArtifact::new(&id, "nes", "core@old", 0, vec![1]);
        save.updated_at = ram.updated_at;
        pc.save_local(&save).unwrap();
        retrobox_save::save_local_slot(&pc, &id, "nes", "core@new", 0, vec![2]).unwrap();
        assert!(pc.load_local(&id, 0).unwrap().unwrap().updated_at > save.updated_at);
    }

    #[test]
    fn failed_native_capture_never_replaces_dirty_wiiu_directory() {
        check_capture_failure("wiiu", "0005000010123400", "cemu");
    }

    #[test]
    fn failed_native_capture_never_replaces_dirty_psv_directory() {
        check_capture_failure("psv", "PCSA00017", "vita3k");
    }

    fn check_capture_failure(platform: &str, title: &str, core: &str) {
        let id = format!("{platform}-test");
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("core-saves");
        let rom = tmp.path().join("test.wua");
        let hint = Some(title);
        let folder = retrobox_save::scoped_save_dir(&dir, platform, title).unwrap();
        let engine = SyncEngine::new(LocalFolderProvider::new(tmp.path().join("sync")).unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("progress");
        std::fs::write(&file, b"first").unwrap();
        let capture = || {
            retrobox_save::flush_disk_scoped_save_to_engine(
                &engine,
                &dir,
                platform,
                &rom,
                hint,
                &id,
                core,
            )
        };
        assert!(capture().unwrap());
        std::fs::write(&file, b"second").unwrap();
        let backups = tmp.path().join("sync/backups");
        std::fs::remove_dir(&backups).unwrap();
        std::fs::write(&backups, b"blocked").unwrap();
        assert!(capture().is_err());
        assert!(retrobox_save::prepare_scoped_save_before_launch(
            &engine,
            &dir,
            platform,
            &rom,
            hint,
            &id,
            core
        )
        .is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"second");
        std::fs::remove_file(&backups).unwrap();
        std::fs::create_dir(&backups).unwrap();
        assert!(capture().unwrap());
        std::fs::remove_file(&file).unwrap();
        assert!(retrobox_save::prepare_scoped_save_before_launch(
            &engine, &dir, platform, &rom, hint, &id, core
        ).unwrap());
        assert_eq!(std::fs::read(file).unwrap(), b"second");
    }
}
