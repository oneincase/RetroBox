//! RetroBox 画面管线：libretro Vulkan ABI 结构与协商上下文、帧格式转换、
//! 统一 Vulkan 前端生命周期、平台 Vulkan loader 探测。
//!
//! 约束（见仓库改造计划）：`VideoSurface` 等稳定接口（ARC-003）后续在本
//! crate 定义，不依赖 Slint 具体类型；Vulkan loader 探测随本 crate 内聚
//! （`vulkan_platform` 原计划放 retrobox-platform，因与前端生命周期强耦合
//! 先留在本 crate，见 kickoff-status v0.5.20）。

pub mod vulkan_context;
pub mod vulkan_frame;
pub mod vulkan_frontend;
pub mod vulkan_platform;
