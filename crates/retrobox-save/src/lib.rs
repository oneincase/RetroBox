#![deny(warnings)]

//! 存档管理服务：槽位策略、存在性统计、读档兼容性校验与本地持久化。

pub mod manager;
pub mod scoped_dir;
pub mod slots;

pub use manager::{
    load_local_slot, probe_launch_slot, save_local_slot, validate_state_compatibility,
};
pub use scoped_dir::{
    capture_scoped_save_after_exit, decode_scoped_dir, encode_scoped_dir,
    flush_disk_scoped_save_to_engine, prepare_scoped_save_before_launch, resolve_scoped_title_id,
    restore_scoped_save_dir, scoped_save_dir, snapshot_scoped_save_dir, uses_scoped_save_dir,
    ScopedSaveError,
};
pub use slots::{
    ALL_SLOTS, MANUAL_SLOTS, SaveAvailability, SlotDetail, collect_save_counts,
    delete_local_slot, inspect_game_slots, is_manual_slot, probe_game_saves, resolve_slot,
};
