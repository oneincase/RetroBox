# RetroBox

跨平台复古游戏模拟器（Windows / macOS / Linux / Android / iOS），基于 Rust 与 Slint。

- 支持平台：NES、NDS、GB/GBC、GBA、SNES、Mega Drive、PC Engine、街机、PS1、PS2、PSP、3DS（实验性）、Flash、J2ME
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

- `crates/retrobox-domain/` — 领域层：26 平台档案、ROM 校验/消歧、凭据端口与存档工件
- `crates/retrobox-library/` — 游戏库目录、SHA-256 扫描、内嵌封面提取与在线元数据队列
- `crates/retrobox-save/` — 存档管理服务：槽位策略（手动 0–2 / 自动 99）、存在性探测与读档兼容性校验
- `crates/retrobox-sync/` — 存档同步引擎（LocalFolder / WebDAV）、端到端加密与 SPAKE2 配对
- `crates/retrobox-platform/` — 平台适配：全平台 BIOS 巡检、核心开发目录解析、Keychain / Android Keystore 凭据
- `crates/retrobox-video/` — Vulkan ABI/前端/帧回读、显示管线与 wgpu compute 着色器滤镜
- `crates/retrobox-emulator/` — Libretro 加载器、Runtime、后台模拟线程与独立核心子进程
- `crates/retrobox-ui/` — Slint 界面定义、页面/浮层模块与组件（`ui/`）
- `crates/retrobox-app/` — 桌面应用入口（`retrobox` 二进制）、组合根（`AppContext::assemble`）、UI 绑定与集成测试
- `prototype/` — 核心源码编译脚本/补丁与 macOS 打包脚本（`scripts/`）及核心接入说明（`CORES.md`、`NES_CORE.md`）
- `platforms/` — macOS / Android 平台配置、打包资源与开源 `freebios/`
- `docs/` — 架构规划、任务清单、设计规格、验收报告与进度状态文档

仓库根目录是 Cargo workspace；`cargo check --workspace`、`cargo test --workspace`
作用于全部成员。工程现状见 [`docs/kickoff-status-v1.0.md`](./docs/kickoff-status-v1.0.md)，
后续结构收敛路线见 [`docs/project-structure-optimization-plan-v1.0.md`](./docs/project-structure-optimization-plan-v1.0.md)。

## 开发文档

规划、任务清单与状态文档均位于 [`docs/`](./docs/)（如
[`docs/final-development-plan-v1.0.md`](./docs/final-development-plan-v1.0.md)、
[`docs/final-development-backlog-v1.0.md`](./docs/final-development-backlog-v1.0.md)、
[`docs/kickoff-status-v1.0.md`](./docs/kickoff-status-v1.0.md)），
运行与构建说明见 [`prototype/README.md`](./prototype/README.md)。
