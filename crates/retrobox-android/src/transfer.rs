//! The network sees desktop IDs and allowlisted payloads, never private paths or ROMs.
use crate::saves::{Store, BATTERY};
use retrobox_domain::save::{hash_bytes, SaveArtifact, AUTO_SLOT};
use retrobox_sync::sync::{
    battery::{battery_core_id, battery_game_id},
    SyncError, SyncProvider,
};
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

impl<P: SyncProvider> Mobile<P> {
    fn check(&self, id: &str, slot: u32) -> Result<(), SyncError> {
        if slot != self.slot
            || !matches!(slot, 0..=9 | AUTO_SLOT | BATTERY)
            || self.size == 0
            || battery_game_id(&self.platform, &self.game).as_deref() != Some(id)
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
            || a.bytes.len() != self.size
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
        let Some(bytes) = self.local.primary(slot).map_err(disk)? else {
            return Ok(None);
        };
        let a = SaveArtifact::new(id, &self.platform, &self.identity(), slot, bytes);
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
            self.backup_local(&old)?;
        }
        self.local
            .import_cloud(a.slot, a.bytes.clone())
            .map_err(disk)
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

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_sync::sync::{ConflictChoice, LocalFolderProvider, SyncEngine, SyncStatus};
    #[test]
    fn independent_offline_changes_require_a_current_decision_and_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let game = "a".repeat(64);
        let id = battery_game_id("nes", &game).unwrap();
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
        let id = battery_game_id("gba", &game).unwrap();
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
}
