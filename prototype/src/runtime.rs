//! 模拟器运行时（Runtime/音频/输入/帧输出）与核心子进程已迁至
//! `retrobox-emulator::runtime`（core_process 为其子模块）。本文件保留为
//! 兼容 shim，`mod runtime;` 与集成测试 `#[path]` 引用方式不变。

pub use retrobox_emulator::runtime::*;
