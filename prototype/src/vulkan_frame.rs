//! 帧格式转换（BGRA/RGBA、不透明化）已迁至 `retrobox-video::vulkan_frame`。
//! 本文件保留为兼容 shim，`mod vulkan_frame;` 引用方式不变。

pub use retrobox_video::vulkan_frame::*;
