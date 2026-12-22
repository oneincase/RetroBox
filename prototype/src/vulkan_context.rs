//! libretro Vulkan ABI 的 C 结构体与协商上下文已迁至
//! `retrobox-video::vulkan_context`。本文件保留为兼容 shim，
//! `mod vulkan_context;` 与集成测试 `#[path]` 引用方式不变。

pub use retrobox_video::vulkan_context::*;
