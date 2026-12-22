//! 在线元数据队列与自动封面服务已迁至 `retrobox-library` crate 的
//! `metadata` 模块。本文件保留为兼容 shim，`mod metadata;` 引用方式不变。
//! 凭据改为通过 `CredentialStore` 端口注入（见 main.rs 组装处）。

pub use retrobox_library::metadata::*;
