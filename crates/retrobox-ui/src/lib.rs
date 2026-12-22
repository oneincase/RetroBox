//! RetroBox Slint UI：页面、组件与生成的类型（AppWindow / 全局单例）。
//!
//! 当前状态（阶段 D 第一步）：`ui/app.slint` 与 `ui/components.slint`
//! 原样迁入，Slint 绑定与 UI 状态编排仍在 prototype 应用层（`mod ui_io`
//! 已承担后台任务提交与事件循环回投）；页面拆分（home/library/game_detail/
//! playing/settings）与 bindings/view_model 提取按改造计划后续增量进行。
//! 本 crate 只做 UI 定义与类型生成，不承载磁盘/网络/核心加载逻辑。

slint::include_modules!();
