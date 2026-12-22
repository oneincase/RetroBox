//! 后台模拟线程与有界 frame queue 已迁至 `retrobox-emulator::sim_thread`。
//! 本文件保留为兼容 shim，`mod sim_thread;` 引用方式不变。

pub use retrobox_emulator::sim_thread::*;
