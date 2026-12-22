//! RetroBox 存档管理：槽位策略、即时存档/电池存档（SRAM）读写与存档迁移。
//!
//! 当前状态（阶段 B 占位）：存档工件领域类型在 `retrobox-domain::save`，
//! 本地/远端工件存储位于同步引擎的 provider（`retrobox-sync`，后续提交迁入）。
//! 待 `retrobox-emulator` 拆分出核心生命周期后，槽位管理与 SRAM 电池存档
//! （retro_get_memory）逻辑将落位到本 crate 的 `manager.rs`、`slots.rs`、
//! `battery.rs` 与 `migration.rs`。
