#![deny(warnings)]

//! RetroBox 游戏库服务：本地游戏目录扫描、SHA-256 索引、TSV 目录持久化、
//! 在线元数据队列与自动封面（No-Intro DAT / MAME XML 哈希匹配）。
//!
//! 约束（见仓库改造计划）：网络请求、磁盘扫描、封面解码继续运行在后台
//! 线程；对外接口使用明确的数据结构；凭据通过 `retrobox-domain` 的
//! `CredentialStore` 端口注入，不依赖具体平台实现。

pub mod catalog;
pub mod cover_extract;
pub mod metadata;
pub mod zstd_pure;
