//! RetroBox 应用组合根（composition root）。
//!
//! 职责（见仓库改造计划）：组装各服务（library / save / sync / emulator /
//! platform / ui）并承载桌面与移动端应用入口。
//!
//! 当前状态：应用入口与启动编排仍在 `prototype`（ARC-001 阶段 A 的占位
//! crate）。后续阶段将把 `prototype/src/main.rs` 拆分为本 crate 的
//! `main.rs`、`app_context.rs`、`startup.rs` 与 `composition.rs`。
