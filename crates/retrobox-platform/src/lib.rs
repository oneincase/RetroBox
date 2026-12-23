#![deny(warnings)]

//! RetroBox 平台适配层：凭据存储（系统钥匙串/Keystore）、BIOS 文件巡检，
//! 以及后续的音频、输入、窗口等平台实现。
//!
//! 约束（见仓库改造计划）：实现领域端口（如 `CredentialStore`），
//! 平台相关代码按 `macos/`、`android/` 等子模块组织。

pub mod android;
pub mod audio;
pub mod bios;
pub mod cores;
pub mod credentials;
