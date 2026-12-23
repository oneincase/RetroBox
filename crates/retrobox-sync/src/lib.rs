#![deny(warnings)]

//! RetroBox 存档同步：端到端加密（EnvelopeKey）、同步引擎与冲突处理、
//! WebDAV / 本地文件夹 provider、局域网配对码（SPAKE2）。
//!
//! 约束（见仓库改造计划）：网络请求继续运行在后台线程；存档工件类型
//! 共享 `retrobox-domain::save`；凭据通过 `CredentialStore` 端口访问，
//! 不直接依赖平台钥匙串实现（测试除外，走 dev-dependency）。

pub mod crypto;
pub mod pairing;
pub mod sync;
