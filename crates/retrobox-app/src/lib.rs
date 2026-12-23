#![deny(warnings)]

//! RetroBox 应用组合根与桌面应用入口。
//!
//! 职责（见仓库改造计划）：组装各服务（library / save / sync / emulator /
//! platform / video / ui）并承载桌面 UI 绑定与会话编排（Phase 5 已收口至此）。

pub mod app_context;

pub use app_context::{AppContext, Engine};
