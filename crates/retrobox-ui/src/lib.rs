#![deny(warnings)]

//! RetroBox Slint UI：页面、组件与生成的类型（AppWindow / 全局单例）。
//!
//! 目录结构（Phase 2 拆分完成）：`ui/app.slint` 保留 `AppWindow` 契约、
//! 壳层导航与焦点引擎；页面与浮层拆分至 `ui/pages/`（home/library/playing/
//! settings/drawer/detail_pause/gfx/sync），文案与状态格式化在 `ui/state/helpers.slint`，
//! 可复用组件位于 `ui/components/`。
//! 本 crate 只做 UI 定义与类型生成，不承载磁盘/网络/核心加载逻辑。

/// RetroBox 矢量应用图标（1024×1024 SVG，供运行时 Dock 图标与打包 .icns 共用）。
pub const APP_ICON_SVG: &str = include_str!("../assets/retrobox-icon.svg");

slint::include_modules!();
