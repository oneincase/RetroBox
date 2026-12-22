//! 游戏库目录（GameEntry / GameLibrary）已迁至 `retrobox-library` crate
//! 的 `catalog` 模块。本文件保留为兼容 shim：`main.rs` 的 `mod library;`
//! 与 `tests/library_catalog.rs` 的 `#[path]` 引用方式不变。

pub use retrobox_library::catalog::*;
