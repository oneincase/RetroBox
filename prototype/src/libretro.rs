//! libretro ABI 适配（加载/回调/帧格式/核心选项/日志）已迁至
//! `retrobox-emulator::libretro`。本文件保留为兼容 shim，
//! `mod libretro;` 与集成测试 `#[path]` 引用方式不变。

pub use retrobox_emulator::libretro::*;
