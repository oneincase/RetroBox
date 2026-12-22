# RetroBox

跨平台复古游戏模拟器（Windows / macOS / Linux / Android / iOS），基于 Rust 与 Slint。

- 支持平台：NES、NDS、GB/GBC、GBA、SNES、Mega Drive、PC Engine、街机、PS1、PSP、3DS（实验性）
- 端到端加密存档同步：WebDAV / 本地文件夹 / 局域网配对码
- 模拟器核心：平台无关 Libretro 动态核心，由用户从上游源码自行构建（见 `prototype/CORES.md` 与 `prototype/scripts/build-cores.sh`），应用不内置 ROM，也不下载未经授权的游戏文件

## 许可证

本项目以 [GPL-3.0](./LICENSE) 协议开源，项目自身保持非商业定位。

- 应用源码不含任何模拟器核心代码；核心动态库由用户按上述脚本从各自上游构建，
  属于独立的第三方组件，各自遵循其原始许可证（清单见 `platforms/macos/THIRD_PARTY.md`）。
- Snes9x 与 Genesis Plus GX 的许可证仅允许非商业分发，与本项目定位一致；
  如未来需要商业发行，必须替换这两个核心或取得授权。
- 用户需自行确认 ROM、BIOS 及相关游戏内容的合法来源。

## 仓库结构

- `prototype/` — 当前可运行实现基线（Slint 桌面原型，构建与测试入口）
- `crates/retrobox-domain/` — 领域层：平台档案等稳定类型与纯函数（不依赖 UI/图形/网络）
- `crates/retrobox-app/` — 应用组合根占位（应用入口在后续重构阶段迁入）

仓库根目录是 Cargo workspace；`cargo check --workspace`、`cargo test --workspace`
作用于全部成员。workspace 改造计划见各阶段状态记录（`kickoff-status-v1.0.md`）。

## 开发文档

[着色器与高清倍率支持计划](./shader-and-hd-scaling-plan-v1.0.md)

规划、任务清单与状态文档见仓库根目录（`final-development-plan-v1.0.md` 等），
运行与构建说明见 `prototype/README.md`。
