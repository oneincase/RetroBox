//! 存档槽位策略与存在性统计：集中管理手动槽位（0-9）与自动槽位（99）语义。

use retrobox_domain::save::{AUTO_SLOT, NATIVE_SAVE_SLOT};
use retrobox_sync::sync::{SyncEngine, SyncProvider};
use std::collections::HashMap;

/// 手动存档槽位（Slot 01–10）
pub const MANUAL_SLOTS: [u32; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

/// 全部即时存档槽位（手动 0-9 + 自动 99）
pub const ALL_SLOTS: [u32; 11] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, AUTO_SLOT];

/// 单款游戏的本地存档槽位统计（通常只探测文件，中断恢复时校验内容）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SaveAvailability {
    pub count: i32,
    pub has_auto: bool,
}

/// 单个存档槽位的轻量元数据摘要（供详情页与暂停菜单展示）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlotDetail {
    pub slot: u32,
    pub exists: bool,
    pub updated_at: u64,
    pub size_bytes: u64,
    pub core_id: String,
}

/// 探测单个游戏在全部槽位（0-9 + 自动 99）上的元数据详情。
pub fn inspect_game_slots<P: SyncProvider>(
    engine: &SyncEngine<P>,
    game_id: &str,
) -> Vec<SlotDetail> {
    ALL_SLOTS
        .iter()
        .map(|&slot| match engine.local_slot_info(game_id, slot) {
            Some(info) => SlotDetail {
                slot,
                exists: true,
                updated_at: info.updated_at,
                size_bytes: info.size_bytes,
                core_id: info.core_id,
            },
            None => SlotDetail {
                slot,
                exists: engine.has_local(game_id, slot),
                updated_at: 0,
                size_bytes: 0,
                core_id: String::new(),
            },
        })
        .collect()
}

/// 删除单个本地槽位存档。
pub fn delete_local_slot<P: SyncProvider>(
    engine: &SyncEngine<P>,
    game_id: &str,
    slot: u32,
) -> Result<bool, retrobox_sync::sync::SyncError> {
    engine.delete_local(game_id, slot)
}

/// 判断传入的槽位号是否为手动槽位（0-9）。
pub fn is_manual_slot(slot: i32) -> bool {
    MANUAL_SLOTS.contains(&(slot as u32))
}

/// 根据是否自动槽位与 UI 当前选中槽位解析实际目标槽位号。
pub fn resolve_slot(auto: bool, ui_slot: i32) -> u32 {
    if auto {
        AUTO_SLOT
    } else {
        ui_slot.max(0) as u32
    }
}

/// 探测单个游戏在手动/自动槽位及作用域原生存档上的本地存档数量与是否存在自动存档。
pub fn probe_game_saves<P: SyncProvider>(engine: &SyncEngine<P>, game_id: &str) -> SaveAvailability {
    let mut availability = SaveAvailability::default();
    for slot in ALL_SLOTS {
        if engine.has_local(game_id, slot) {
            availability.count += 1;
            availability.has_auto |= slot == AUTO_SLOT;
        }
    }
    if availability.count == 0 && engine.has_local(game_id, NATIVE_SAVE_SLOT) {
        availability.count = 1;
    }
    availability
}

/// 批量统计多款游戏的本地存档存在情况（调用方决定遍历范围与锁粒度）。
pub fn collect_save_counts<'a, P: SyncProvider>(
    engine: &SyncEngine<P>,
    game_ids: impl IntoIterator<Item = &'a str>,
) -> HashMap<String, SaveAvailability> {
    let mut counts = HashMap::new();
    for game_id in game_ids {
        counts.insert(game_id.to_owned(), probe_game_saves(engine, game_id));
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_domain::save::SaveArtifact;
    use retrobox_sync::sync::LocalFolderProvider;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-save-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn slot_helpers_cover_manual_and_auto_bounds() {
        assert!(!is_manual_slot(-1));
        assert!(is_manual_slot(0));
        assert!(is_manual_slot(2));
        assert!(is_manual_slot(3));
        assert!(is_manual_slot(9));
        assert!(!is_manual_slot(10));
        assert_eq!(ALL_SLOTS[..10], MANUAL_SLOTS);
        assert!(!is_manual_slot(AUTO_SLOT as i32));

        assert_eq!(resolve_slot(true, 1), AUTO_SLOT);
        assert_eq!(resolve_slot(false, 2), 2);
        assert_eq!(resolve_slot(false, -1), 0);
    }

    #[test]
    fn ten_manual_slots_survive_reopen_without_affecting_auto_save() {
        let root = temp_dir("ten-slots");
        let open = || SyncEngine::new(LocalFolderProvider::new(&root).unwrap());
        let engine = open();
        for slot in ALL_SLOTS {
            crate::manager::save_local_slot(&engine, "g", "nes", "core", slot, vec![slot as u8]).unwrap();
        }
        drop(engine);
        let engine = open();
        for slot in ALL_SLOTS {
            assert_eq!(engine.load_local("g", slot).unwrap().unwrap().bytes, [slot as u8]);
        }
        assert!(delete_local_slot(&engine, "g", 9).unwrap());
        assert!(!engine.has_local("g", 9));
        assert!(engine.has_local("g", AUTO_SLOT));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn collect_save_counts_detects_manual_and_auto_slots() {
        let root = temp_dir("slots");
        let provider = LocalFolderProvider::new(&root).unwrap();
        let engine = SyncEngine::new(provider);
        engine
            .save_local(&SaveArtifact::new("g1", "nes", "fceumm", 0, vec![1]))
            .unwrap();
        engine
            .save_local(&SaveArtifact::new("g1", "nes", "fceumm", AUTO_SLOT, vec![2]))
            .unwrap();

        let counts = collect_save_counts(&engine, ["g1", "g2"]);
        assert_eq!(
            counts.get("g1"),
            Some(&SaveAvailability {
                count: 2,
                has_auto: true,
            })
        );
        assert_eq!(counts.get("g2"), Some(&SaveAvailability::default()));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn inspect_and_delete_game_slots_with_backups() {
        let root = temp_dir("inspect");
        let provider = LocalFolderProvider::new(&root).unwrap();
        let engine = SyncEngine::new(provider);
        engine
            .save_local(&SaveArtifact::new("g1", "nes", "fceumm", 1, vec![1, 2, 3]))
            .unwrap();
        // 覆盖写入同一槽位应产生一份备份
        engine
            .save_local(&SaveArtifact::new("g1", "nes", "fceumm", 1, vec![4, 5, 6, 7]))
            .unwrap();

        let details = inspect_game_slots(&engine, "g1");
        assert_eq!(details.len(), 11);
        assert!(!details[0].exists);
        assert!(details[1].exists);
        assert_eq!(details[1].size_bytes, 4);
        assert_eq!(details[1].core_id, "fceumm");

        let backups = engine.list_backups();
        assert_eq!(backups.len(), 1);
        assert_eq!(backups[0].size_bytes, 3);
        let restored = engine.restore_backup(&backups[0].file_name).unwrap();
        assert_eq!(restored.bytes, vec![1, 2, 3]);

        assert!(delete_local_slot(&engine, "g1", 1).unwrap());
        assert!(!inspect_game_slots(&engine, "g1")[1].exists);

        // 作用域原生存档（PSV/Wii U NATIVE_SAVE_SLOT）同样纳入存量计数（且不影响 has_auto）
        engine
            .save_local(&SaveArtifact::new("g-wiiu", "wiiu", "cemu", NATIVE_SAVE_SLOT, vec![7; 8]))
            .unwrap();
        let native_counts = collect_save_counts(&engine, ["g-wiiu"]);
        assert_eq!(
            native_counts.get("g-wiiu"),
            Some(&SaveAvailability {
                count: 1,
                has_auto: false,
            })
        );

        let _ = std::fs::remove_dir_all(root);
    }
}
