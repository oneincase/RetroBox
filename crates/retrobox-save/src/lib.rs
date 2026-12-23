#![deny(warnings)]

//! 存档管理服务：槽位策略、存在性统计、读档兼容性校验与本地持久化。

pub mod manager;
pub mod slots;

pub use manager::{
    load_local_slot, probe_launch_slot, save_local_slot, validate_state_compatibility,
};
pub use slots::{
    ALL_SLOTS, MANUAL_SLOTS, SaveAvailability, SlotDetail, collect_save_counts,
    delete_local_slot, inspect_game_slots, is_manual_slot, probe_game_saves, resolve_slot,
};
