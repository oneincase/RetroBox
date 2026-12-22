//! Vulkan loader 探测已迁至 `retrobox-video::vulkan_platform`。本文件
//! 保留为兼容 shim，集成测试 `#[path = "../src/vulkan_platform/mod.rs"]`
//! 引用方式不变。

pub use retrobox_video::vulkan_platform::*;
