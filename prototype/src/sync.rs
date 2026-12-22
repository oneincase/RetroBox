//! 同步引擎、provider 与冲突处理已迁至 `retrobox-sync` crate。存档工件
//! 类型共享 `retrobox-domain::save`。本文件保留为兼容 shim：
//! `main.rs` 的 `mod sync;` 与 `mod webdav_tests;`（use super::*）引用
//! 方式不变。

pub use retrobox_sync::sync::*;
