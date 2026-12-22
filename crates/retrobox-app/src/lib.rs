//! RetroBox 应用组合根（composition root）。
//!
//! 职责（见仓库改造计划）：组装各服务（library / save / sync / emulator /
//! platform / ui）并承载桌面与移动端应用入口。
//!
//! 当前状态（阶段 D）：`app_context.rs` 承接服务装配与平台胶水（数据目录/
//! BIOS 播种/凭据/引擎/库/元数据队列/运行时），由 prototype 的应用入口
//! `main.rs` 调用；UI 绑定与页面编排仍在 prototype，入口迁移与打包适配
//! 随"移动端和发布构建适配"阶段进行。

pub mod app_context;

pub use app_context::{AppContext, Engine};
