//! BIOS 文件巡检（大小/SHA-256 校验、状态报告）已迁至
//! `retrobox-platform::bios`。本文件保留为兼容 shim，
//! `mod bios;` 引用方式不变。

pub use retrobox_platform::bios::*;
