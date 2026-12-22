//! 凭据存储实现已迁至 `retrobox-platform::credentials`（阶段 B 拆分）。
//! 端口定义在 `retrobox-domain::credentials`。本文件保留为兼容 shim：
//! `main.rs` 的 `mod credentials;` 与 `tests/macos_keychain.rs` 的 `#[path]`
//! 引用方式不变。

pub use retrobox_platform::credentials::*;
