//! 即时存档读写与兼容性校验：统一本地/独立子进程核心的读档前置检查与写档入口。

use crate::slots::is_manual_slot;
use retrobox_domain::save::SaveArtifact;
use retrobox_sync::sync::{SyncEngine, SyncError, SyncProvider};

/// 校验证据：存档是否与当前游戏、平台及运行中核心兼容。
pub fn validate_state_compatibility(
    state: &SaveArtifact,
    expected_game_id: &str,
    expected_platform: &str,
    expected_core_id: Option<&str>,
) -> Result<(), &'static str> {
    if state.game_id != expected_game_id
        || state.platform != expected_platform
        || (state.core_id != "libretro-core"
            && !expected_core_id.is_some_and(|core| {
                retrobox_domain::save::matches_save_core(state.slot, &state.core_id, core)
            }))
    {
        return Err("incompatible");
    }
    Ok(())
}

/// 启动游戏前按槽位读取本地存档（负槽位直接跳过；手动槽位空档返回可读错误）。
pub fn probe_launch_slot<P: SyncProvider>(
    engine: &SyncEngine<P>,
    game_id: &str,
    slot: i32,
) -> Result<Option<SaveArtifact>, String> {
    if slot < 0 {
        return Ok(None);
    }
    let state = engine
        .load_local(game_id, slot as u32)
        .map_err(|_| "Cannot read save / 无法读取存档".to_owned())?;
    if is_manual_slot(slot) && state.is_none() {
        return Err("Empty slot / 此槽位暂无存档".to_owned());
    }
    Ok(state)
}

/// 游戏中按槽位读取本地存档，区分支配损坏/校验失败（`invalid`）与空槽（`empty`）。
pub fn load_local_slot<P: SyncProvider>(
    engine: &SyncEngine<P>,
    game_id: &str,
    slot: u32,
) -> Result<SaveArtifact, &'static str> {
    engine
        .load_local(game_id, slot)
        .map_err(|_| "invalid")?
        .ok_or("empty")
}

/// 构造 `SaveArtifact`（附带 SHA-256 摘要与时间戳）并持久化到本地存储。
pub fn save_local_slot<P: SyncProvider>(
    engine: &SyncEngine<P>,
    game_id: &str,
    platform: &str,
    core_id: &str,
    slot: u32,
    bytes: Vec<u8>,
) -> Result<(), SyncError> {
    let mut artifact = SaveArtifact::new(game_id, platform, core_id, slot, bytes);
    if let Some(previous) = engine.local_slot_info(game_id, slot) {
        // An edit made after importing a save must be newer even after clock rollback.
        let previous = retrobox_domain::save::save_micros(previous.updated_at);
        artifact.updated_at = artifact.updated_at.max(previous.saturating_add(1));
    }
    engine.save_local(&artifact)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_domain::save::AUTO_SLOT;
    use retrobox_sync::sync::LocalFolderProvider;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-save-mgr-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn validate_state_compatibility_enforces_game_platform_and_core() {
        let state = SaveArtifact::new("g1", "nes", "fceumm", 0, vec![1, 2, 3]);
        assert_eq!(
            validate_state_compatibility(&state, "g1", "nes", Some("fceumm")),
            Ok(())
        );
        assert_eq!(
            validate_state_compatibility(&state, "g2", "nes", Some("fceumm")),
            Err("incompatible")
        );
        assert_eq!(
            validate_state_compatibility(&state, "g1", "gba", Some("fceumm")),
            Err("incompatible")
        );
        assert_eq!(
            validate_state_compatibility(&state, "g1", "nes", Some("nestopia")),
            Err("incompatible")
        );

        let generic = SaveArtifact::new("g1", "nes", "libretro-core", 0, vec![1, 2, 3]);
        assert_eq!(
            validate_state_compatibility(&generic, "g1", "nes", Some("nestopia")),
            Ok(())
        );
    }

    #[test]
    fn allow_same_library_across_builds_only_for_savestates() {
        for slot in [0, 9, AUTO_SLOT, 100, 101] {
            let a = SaveArtifact::new("g", "nes", "FCEUmm@(SVN) old", slot, vec![1]);
            let check = |core| validate_state_compatibility(&a, "g", "nes", Some(core));
            assert_eq!(check("FCEUmm@(SVN)new").is_ok(), slot <= AUTO_SLOT);
            for other in ["FCEUmm", "FCEUmm@", "FCEUmmX@old", "Nestopia@old", "FCEUmm@v@bad"] {
                assert!(check(other).is_err());
            }
            assert!(validate_state_compatibility(&a, "other", "nes", Some("FCEUmm@new")).is_err());
            assert!(validate_state_compatibility(&a, "g", "gba", Some("FCEUmm@new")).is_err());
        }
    }

    #[test]
    fn probe_save_and_load_slot_roundtrip_and_errors() {
        let root = temp_dir("mgr");
        let provider = LocalFolderProvider::new(&root).unwrap();
        let engine = SyncEngine::new(provider);

        assert!(probe_launch_slot(&engine, "g1", -1).unwrap().is_none());
        assert_eq!(
            probe_launch_slot(&engine, "g1", 0).unwrap_err(),
            "Empty slot / 此槽位暂无存档"
        );
        assert!(probe_launch_slot(&engine, "g1", AUTO_SLOT as i32)
            .unwrap()
            .is_none());
        assert_eq!(load_local_slot(&engine, "g1", 0).unwrap_err(), "empty");

        save_local_slot(&engine, "g1", "nds", "melonds", 1, vec![9, 8, 7]).unwrap();
        let loaded = load_local_slot(&engine, "g1", 1).unwrap();
        assert_eq!(loaded.bytes, vec![9, 8, 7]);
        assert_eq!(loaded.platform, "nds");

        let probed = probe_launch_slot(&engine, "g1", 1).unwrap().unwrap();
        assert_eq!(probed.content_hash, loaded.content_hash);

        let _ = std::fs::remove_dir_all(root);
    }
}
