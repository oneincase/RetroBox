//! 存档槽位策略与存在性统计：集中管理手动槽位（0-2）与自动槽位（99）语义。

use retrobox_domain::save::AUTO_SLOT;
use retrobox_sync::sync::{SyncEngine, SyncProvider};
use std::collections::HashMap;

/// 手动存档槽位（Slot 0/1/2）
pub const MANUAL_SLOTS: [u32; 3] = [0, 1, 2];

/// 全部即时存档槽位（手动 0-2 + 自动 99）
pub const ALL_SLOTS: [u32; 4] = [0, 1, 2, AUTO_SLOT];

/// 单款游戏的本地存档槽位统计（只做轻量 stat，不读内容/不校验哈希）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SaveAvailability {
    pub count: i32,
    pub has_auto: bool,
}

/// 判断传入的槽位号是否为手动槽位（0-2）。
pub fn is_manual_slot(slot: i32) -> bool {
    (0..3).contains(&slot)
}

/// 根据是否自动槽位与 UI 当前选中槽位解析实际目标槽位号。
pub fn resolve_slot(auto: bool, ui_slot: i32) -> u32 {
    if auto {
        AUTO_SLOT
    } else {
        ui_slot.max(0) as u32
    }
}

/// 探测单个游戏在手动/自动槽位上的本地存档数量与是否存在自动存档。
pub fn probe_game_saves<P: SyncProvider>(engine: &SyncEngine<P>, game_id: &str) -> SaveAvailability {
    let mut availability = SaveAvailability::default();
    for slot in ALL_SLOTS {
        if engine.has_local(game_id, slot) {
            availability.count += 1;
            availability.has_auto |= slot == AUTO_SLOT;
        }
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
        assert!(!is_manual_slot(3));
        assert!(!is_manual_slot(AUTO_SLOT as i32));

        assert_eq!(resolve_slot(true, 1), AUTO_SLOT);
        assert_eq!(resolve_slot(false, 2), 2);
        assert_eq!(resolve_slot(false, -1), 0);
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
}
