#![deny(warnings)]

//! RetroBox 模拟器运行时：libretro ABI 适配、核心生命周期、后台模拟
//! 线程（有界 frame queue）与独立核心子进程（NDS 换卡）。
//!
//! 约束（见仓库改造计划）：平台档案与存档类型来自领域层；Vulkan 结构
//! 来自 retrobox-video；`VideoSurface`/`AudioSink` 稳定接口（ARC-002/003）
//! 后续在本 crate 定义，消除对 Slint 类型的过渡依赖。

pub mod keymap;
pub mod libretro;
pub(crate) mod pacing;
pub mod runtime;
pub mod sim_thread;
pub mod wiiu_mods;
pub mod wiiu_packs;
