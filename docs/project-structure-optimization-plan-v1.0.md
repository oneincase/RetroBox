# RetroBox 项目结构优化拆分计划 v1.0

## Android A0 宿主边界

工作区新增第 10 个 crate [retrobox-android](../crates/retrobox-android/Cargo.toml)，按 Android 目标启用 Slint NativeActivity 和平台层。桌面 retrobox-app 及其窗口、更新器、子进程依赖不参与移动构建。Gradle 管理 Java、Manifest 和 APK，cargo-ndk 只生成 ARM64 cdylib。A1 由 [session.rs](../crates/retrobox-android/src/session.rs) 调用 retrobox-domain、retrobox-emulator 的 LibretroCore、SimThread 和 AudioOutput，保持桌面入口不变。Android 不创建 POSIX shm_open 映射。

A2 由 [android.rs](../crates/retrobox-android/src/android.rs) 绑定窗口与生命周期，[catalog.rs](../crates/retrobox-android/src/catalog.rs) 通过单个串行工作线程处理 SAF 和库变更，[library.rs](../crates/retrobox-android/src/library.rs) 负责私有目录、内容校验、去重与最近游玩。存储逻辑可独立运行主机测试。

A3 的 [events.rs](../crates/retrobox-android/src/events.rs) 将 Activity 事件回投到 Slint，区分菜单指针和游戏触点。[input.rs](../crates/retrobox-android/src/input.rs) 独立计算热区、设备状态和短按快照，session.rs 将 P1 输入交给 SimThread。移动端直接复用 VirtualPadButton 视觉组件，禁用其独立触摸事件。

A4 在 SimThread 消息循环内处理帧边界快照与恢复。[progress.rs](../crates/retrobox-android/src/progress.rs) 在会话工作线程协调冷启动、原生 SRAM 和即时档，[saves.rs](../crates/retrobox-android/src/saves.rs) 封装版本与完整性检查、原子替换及回退。复用 retrobox-domain 的 SaveArtifact 和 AUTO_SLOT，离线存读不依赖网络。

A5 的 [cloud.rs](../crates/retrobox-android/src/cloud.rs) 在库工作线程处理配对、凭据和连接，[transfer.rs](../crates/retrobox-android/src/transfer.rs) 将单槽映射到 SyncEngine。桌面 [battery.rs](../crates/retrobox-sync/src/sync/battery.rs) 显式映射 NES 电池文件。原生对话框只收集输入，测试入口 checks.rs 限调试构建。

[LibraryShell](../crates/retrobox-android/src/library_shell.slint) 分离移动导航和详情，引用桌面 Slint 共享组件。catalog.rs 负责工作线程读写封面、收藏和探测手动槽，游戏库与收藏共享 SortModel 和 FilterModel，通过两级索引映射回原始游戏。移动设置使用独立 mobile_settings.slint，catalog.rs 串行保存偏好和本机标题。events.rs 将菜单导航与 P1 游戏输入分离。用户触发的封面与收藏结果仅替换对应行。

> 承接 `docs/final-development-plan-v1.0.md` §7「工程结构」与 `docs/kickoff-status-v1.0.md` v0.5.15–v0.5.28 阶段 A–E 拆分成果。本文给出下一阶段收口拆分的现状审计、目标边界、分步方案与验收门禁。本文为实施计划，每完成一阶段须有代码与测试验收后方可在状态文档记为已完成。

---

## 1. 背景与目标

RetroBox 已于 v0.5.15–v0.5.28 建立 Cargo workspace，将核心领域、游戏库、同步、平台适配、视频后端、模拟器运行时与 UI 声明拆入 `crates/`；但此后 v0.5.29–v0.5.87 连续推进 26 平台核心接入、Vulkan/MoltenVK 兼容、3DS 修复与库搜索优化，遗留了"新旧过渡层并存、应用入口与 UI 再度膨胀、部分脚本/文档引用漂移、警告债务累积"等问题。

本计划的目标是：

1. **消除双轨装配与过渡垫片**：让 `crates/retrobox-app` 真正承担唯一应用组合根与最终入口，`prototype/src/` 停止承载胶水与重导出 shim。
2. **拆解超大型单文件**：将千行级入口、Slint UI、Libretro ABI、Vulkan 前端按单一职责切分为可读、可单测的小模块。
3. **补全模块边界**：落位空置的 `crates/retrobox-save`，消除跨测试目标的 `#[path]` 重复编译与警告。
4. **文档与脚本路径收口**：文档统一归入 `docs/`，修复所有脚本、README、规范文档与注释的引用漂移。
5. **零行为回归**：全程遵守 [AGENTS.md](../AGENTS.md) 的 UI 线程红线与验证纪律，分步小粒度提交。

---

## 2. 现状审计（基于 2026-12-24 仓内实测）

### 2.1 当前 Workspace 成员与体量

| Crate / 目录 | 当前角色 | 关键文件与行数（实测） | 当前问题 |
|---|---|---|---|
| `crates/retrobox-domain` | 平台档案、凭据端口、存档工件、输入模型 | `platform.rs`（1,548 行）、`save.rs`（79 行） | `platform.rs` 含 26 平台档案 + ROM 校验 + 光盘消歧 + 路径解析，单文件过长 |
| `crates/retrobox-save` | 存档管理占位 | `lib.rs`（7 行） | 空占位 crate，即时存档读写/槽位策略散落在 `prototype/src/ui_io.rs` 与 `retrobox-sync` |
| `crates/retrobox-library` | ROM 扫描、哈希、内嵌封面、在线元数据 | `metadata.rs`（1,137 行）、`catalog.rs`（885 行）、`cover_extract.rs`（109 行） | `metadata.rs` 留有未使用的 `nointro_*` 死代码（9 条编译警告） |
| `crates/retrobox-platform` | BIOS 巡检、Keychain/Android 凭据 | `bios.rs`（493 行）、`credentials.rs`（84 行） | `resolve_core_path` 仍分别在 `prototype/src/platforms.rs` 与 `retrobox-app` 各自拼路径 |
| `crates/retrobox-sync` | LocalFolder / WebDAV 同步、Argon2id/AEAD、SPAKE2 配对 | `sync.rs`（662 行）、`pairing.rs`（264 行） | 模块内聚度高，但默认状态探测曾漏转发 `Box<T>`/`WebDavProvider`（v0.5.85 已修） |
| `crates/retrobox-video` | Vulkan ABI/前端/帧回读、GL 占位、wgpu 滤镜 | `vulkan_frontend.rs`（1,882 行）、`gl_frontend.rs`（513 行）、`graphics.rs`（260 行） | `vulkan_frontend.rs` 体积过大；`gl_frontend.rs` 含 8 条死代码/mut 警告 |
| `crates/retrobox-emulator` | Libretro 加载器、Runtime、模拟线程、NDS 子进程 | `libretro.rs`（2,378 行）、`runtime.rs`（1,047 行） | `libretro.rs` 混杂 C ABI 类型、环境回调、VFS、日志与视频/音频桥接 |
| `crates/retrobox-ui` | Slint 组件与窗口生成 | `app.slint`（1,363 行）、`components/*.slint`（8 个组件） | `app.slint` 单文件承载全部 6 个页面、抽屉与手柄焦点状态机 |
| `crates/retrobox-app` | 组合根（`AppContext::assemble`） | `app_context.rs`（183 行） | 未接入 `retrobox-ui`/`retrobox-save`；入口仍在 `prototype/` |
| `prototype/` | 桌面二进制、UI 绑定、兼容 shim 与集成测试 | `main.rs`（1,510 行）、`ui_io.rs`（481 行）、`graphics.rs`（405 行）、`ui_tests.rs`（568 行）、15 个 shim 文件 | 体积回涨；集成测试经 `#[path]` 走 shim；遗留 `cfg/`、`fbneo/` 等运行目录 |

### 2.2 已定位的结构性缺陷（必须优先解决）

1. **`AppContext::assemble()` 被 `prototype/src/main.rs` 重复构造并遮蔽**
   - `prototype/src/main.rs` 第 598–625 行调用 `retrobox_app::AppContext::assemble()` 后，解构出的 `engine`、`library`、`metadata_queue`、`runtime`、`bios_dir` 立即被下文同名局部变量重新初始化并覆盖。
   - 直接后果：冷启动重复打开 `library.tsv` 并两次向 `MetadataQueue` 入队全部条目，且产生 5 条 `unused variable` 编译警告。
2. **入口与 UI 绑定的高耦合（`main.rs` 1,510 行 + `app.slint` 1,363 行）**
   - `main.rs` 混合了子进程 worker 入口、Vulkan 启动探测、封面/背景内存缓存、异步库刷新、`update_game` 增量更新、网格窗口切片、WebDAV/配对/BIOS 设置回调与 16ms 帧/性能/手柄轮询定时器。
   - `app.slint` 将首页轮播、游戏库虚拟网格、详情页、游戏画面、暂停/着色器浮层、设置页及全部方向键焦点路由写进单个文件。
3. **测试组织与 shim 层的编译警告债务**
   - `prototype/tests/{emulator,library,platform,ui}/*.rs` 仍通过 `#[path = "../../src/..."]` 引入 `prototype/src/` 垫片，导致每个测试二进制都重复编译垫片并触发 `unused import` 警告。
4. **脚本与文档引用漂移**
   - 此前规划与验收文档散落仓库根目录（12 个文件），部分文档/脚本仍引用旧的 `prototype/ui/components.slint`、`macos/`、`prototype/target/RetroBox.app`、`ROOT/scripts/` 等路径（本计划 Phase 0 已先行修正）。

---

## 3. 目标架构与依赖边界

```text
                ┌──────────────────────────┐
                │   crates/retrobox-app    │  唯一应用入口 + AppContext + 窗口装配
                │  (桌面二进制/Android胶水)  │
                └─────┬──────┬──────┬──────┘
                      │      │      │
          ┌───────────┘      │      └───────────┐
          ▼                  ▼                  ▼
  ┌───────────────┐  ┌──────────────┐  ┌────────────────┐
  │ retrobox-ui   │  │retrobox-save │  │retrobox-library│
  │ pages/ +      │  │槽位/自动存档/ │  │catalog/cover/  │
  │ components/   │  │SRAM/快照协调  │  │metadata        │
  └───────────────┘  └──────┬───────┘  └───────┬────────┘
                            │                  │
          ┌─────────────────┼──────────────────┤
          ▼                 ▼                  ▼
  ┌───────────────┐ ┌───────────────┐  ┌────────────────┐
  │retrobox-sync  │ │retrobox-video │  │retrobox-emulator│
  │WebDAV/加密/配对│ │Vulkan/wgpu滤镜│  │libretro/worker │
  └───────┬───────┘ └───────┬───────┘  └───────┬────────┘
          │                 │                  │
          └─────────────────┼──────────────────┘
                            ▼
                ┌──────────────────────────┐
                │     retrobox-domain      │  零 UI/网络依赖的纯领域层
                │ + retrobox-platform      │  平台档案/核心路径/凭据/BIOS
                └──────────────────────────┘
```

### 仓内目录规范

- `crates/`：全部核心能力与可复用 UI，禁止循环依赖。
- `docs/`：全部规划、架构设计、规格、调研、验收与进度状态文档（含本文与 `ui-prototype-*.png`）。
- `platforms/`：`macos/`、`android/`（未来 `ios/`）平台资源、打包配置、`THIRD_PARTY.md` 与 `freebios/`。
- `prototype/`：在 Phase 1–4 过渡期间保持可运行，Phase 5 入口迁入 `retrobox-app` 后收敛或归档。

---

## 4. 分阶段实施计划

`Runtime::new_headless` 与桌面共用运行时装配，仅禁用实体手柄与音频设备。用于 CI 无设备逻辑测试，真实桌面仍调用 `Runtime::new`。

- `AppContext<()>::prepare` 在启动线程准备服务，`attach_runtime` 在事件循环装配运行时。`background.rs` 将同步、封面和检查任务分为三条串行队列。后续优先拆分 UI 回归用例、扫描索引、Libretro 装载与会话调度，逐项保持现有测试可执行。

`AppContext<()>::prepare` 在启动线程准备服务，`attach_runtime` 在事件循环装配运行时。封面和检查队列各使用单个工作线程。

### v0.3 核心与运行时拆分边界

- 新增 workspace 成员 [`retrobox-netplay`](../crates/retrobox-netplay/Cargo.toml)（独立承载 LAN-B 会话状态机、`SessionFingerprint` 兼容校验、Ed25519 自签证书与离线邀请、QUIC TLS 1.3 双流传输、`PreMatchDelayProbe` / `MatchTelemetry` 与 `NetplayFrameGate` 桥接）：仅依赖 `retrobox-domain` 与现成 `quinn`/`rustls`/`ring`/`tokio` 栈，保持不依赖 `retrobox-ui` 或 `retrobox-emulator`。
- `retrobox-emulator/src/core_process.rs` 保留宿主控制与传输调度。`core_process/wire.rs` 承担协议编解码，`worker.rs` 运行子进程，`shm_unix.rs` 封装 Unix 共享内存，`lifecycle.rs` 管理进程树与存档目录回收，`tests.rs` 保留原测试。Windows 后端继续位于 `core_process_win.rs`。
- `runtime/audio.rs` 负责音频缓冲、重采样与时序，`runtime/input.rs` 负责手柄、按键与体感。父模块维持调用入口。分模块后用合成 NES 样本验证跨进程出帧、存读档与退出。

### Phase 0：文档归整、引用漂移修复与构建物清理（已完成 — v0.5.88）

- **范围**：
  - 将根目录下全部规划/设计/状态/调研/验收文档与原型图移入 `docs/`，根目录仅保留 `README.md`、`AGENTS.md`、`LICENSE`、`Cargo.toml`、`Cargo.lock`。
  - 修复 `AGENTS.md`、`README.md`、`prototype/{README,CORES}.md`、`platforms/macos/{README,THIRD_PARTY}.md`、`docs/*.md` 及 `prototype/scripts/{build-cores,build-macos,package-dmg,test-macos,verify-macos-nds,verify-macos-rom}.sh`、`validate-vulkan-macos.py` 的路径漂移。
  - 删除过时的 `prototype/target/` 与冗余调试/核心编译中间产物，压缩本地磁盘占用（~40.8 GB → 4.6 GB）。
- **验收**：`bash -n prototype/scripts/*.sh`、`rg` 确认无断链引用、`cargo test --workspace` 全绿。

### Phase 1：收口 `AppContext` 与拆分 `prototype/src/main.rs`（已完成 — v0.5.89）

- **已完成改动**：
  1. 修复 `prototype/src/main.rs` 重复实例化：`main()` 直接使用 `AppContext::assemble()` 返回的 `engine`、`library`、`metadata_queue`、`runtime`。
  2. 将 `main.rs`（1,510 → 73 行）拆分为职责清晰的子模块：
     - `prototype/src/cover_cache.rs`：`COVER_BUFFER_CACHE`、`BACKDROP_CACHE`、封面缩略与高斯模糊。
     - `prototype/src/library_presenter.rs`：`refresh_library` 并发防抖、虚拟网格窗口切片、`update_game` 单行增量回投。
     - `prototype/src/bindings.rs`：环境引导、BIOS 报告、Slint 回调装配、同步/配对与 16ms 主循环定时器。
  3. 会话动作（`Session`）暂留 `prototype/src/ui_io.rs`，在 Phase 3 与 `retrobox-save` 一并收口。
- **验收**：`CARGO_INCREMENTAL=0 cargo test --workspace --quiet` 136 通过 / 0 失败 / 38 忽略，`main.rs` 警告归零。

### Phase 2：拆分 `crates/retrobox-ui/ui/app.slint`（已完成 — v0.5.90）

- **已完成改动**：
  1. 在 `crates/retrobox-ui/ui/` 下新增 `state/` 与 `pages/` 目录：
     - `state/helpers.slint`：`UiText` 全局纯函数工具（`tx`、`relative-time`、`sync-pill-text`、`sync-pill-color`、`state-label`）。
     - `pages/home_page.slint`：继续游戏横卡、最近游戏轮播与按平台入口。
     - `pages/library_page.slint`：平台筛选条、排序入口、虚拟化二维网格与空状态引导。
     - `pages/playing_page.slint`：游戏视口、NDS 触控映射与性能监控浮层。
     - `pages/settings_page.slint`：7 类设置导航与右侧详情面板。
     - `pages/{drawer_overlay,detail_pause_overlay,gfx_overlay,sync_overlays}.slint`：快捷菜单、详情/暂停抽屉与确认框、着色器实时预览、同步/冲突弹窗。
  2. `app.slint`（1,363 → 789 行）保持 `AppWindow` 全部公开属性/回调签名与键盘/手柄焦点引擎不变。
- **验收**：`CARGO_INCREMENTAL=0 cargo test --workspace --quiet` 136 通过 / 0 失败 / 38 忽略（`ui_tests` 24 项全绿）。

### Phase 3：落位 `retrobox-save` 与清除 `prototype/src/` 垫片（已完成 — v0.5.91 / v0.5.92）

- **已完成改动**：
  1. 实装 `crates/retrobox-save`（`slots.rs` 槽位策略/统计与 `manager.rs` 读/写档与兼容性校验），接入 `retrobox-app` 与 `prototype/src/{ui_io,view_model}.rs`（4 项单测通过）。
  2. 把 `prototype/src/platforms.rs` 的 `resolve_core_path` 与开发目录锚点统一收编到 `crates/retrobox-platform/src/cores.rs`，`retrobox-app/src/app_context.rs` 复用同一实现。
  3. 修改 `prototype/tests/{emulator,library,platform,ui}/*.rs`，全面移除 `#[path = "../../src/..."]` 垫片引用，改为直接 `use retrobox_*::...`。
  4. 删除 `prototype/src/` 中全部 15 个转发垫片及失效 `emulator.rs`（`DemoCore`）存根，`prototype/` 与 `retrobox-{app,platform,save}` 警告清零。
- **验收**：`CARGO_INCREMENTAL=0 cargo test --workspace --quiet` 132 通过 / 0 失败 / 38 忽略（垫片重复测试收敛至单次执行）。
- **验收**：`cargo test --workspace` 全绿，垫片相关的 `unused import` 警告归零。

### Phase 4：大模块内部切分与死代码清偿（已完成 — v0.5.93）

- **已完成改动**：
  1. `crates/retrobox-emulator/src/libretro.rs`（2,378 行）拆为 `libretro/{mod.rs, ffi.rs, callbacks.rs, options.rs, env.rs, vfs.rs, core.rs}`。
  2. `crates/retrobox-video/src/vulkan_frontend.rs`（1,882 行）拆为 `vulkan_frontend/{mod.rs, instance.rs, device.rs, negotiation.rs, readback.rs, queue_lock.rs}`，同步清理重复 instance/设备替换代码。
  3. `crates/retrobox-domain/src/platform.rs`（1,548 行）拆为 `platform/{mod.rs, profiles.rs, validators.rs, disc.rs, resolve.rs}`。
  4. 将 `crates/retrobox-library/src/metadata.rs` 的 `nointro_title`（64 KiB 流式 MD5 + 实例内 cache）接入 `AutoCoverProvider::record` 并补充单测，清零 `gl_frontend.rs`、`catalog.rs`、`runtime.rs` 等全 workspace 编译警告。
- **验收**：`CARGO_INCREMENTAL=0 cargo test --workspace --quiet` 全 workspace 0 警告、133 通过 / 0 失败 / 38 忽略。

### Phase 5：桌面入口迁入 `crates/retrobox-app` 与打包切换（已完成 — v0.5.94）

- **已完成改动**：
  1. 将 `{main,bindings,cover_cache,graphics,library_presenter,ui_io,view_model,ui_tests}.rs`
     与全部 10 个集成测试经 `git mv` 迁入 `crates/retrobox-app/`，二进制名收口为 `retrobox`，复用 `retrobox_app::{AppContext, Engine}`。
  2. 退役 `prototype/Cargo.toml` 并从根 `Cargo.toml` 移除 `"prototype"` 成员；保留 `prototype/scripts/` 核心构建/打包脚本及 `{CORES,NES_CORE,README}.md`。
  3. 同步更新 `platforms/macos/Info.plist`、`prototype/scripts/{build-macos,run-macos,test-macos,verify-macos-rom,verify-macos-nds}.sh`、`README.md`、`AGENTS.md`、`platforms/macos/README.md` 与 `prototype/*.md`。
- **验收**：`CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh` 全流程通过（`cargo check` 0 警告、`cargo test` 133 通过 / 0 失败 / 38 忽略、`target/RetroBox.app` release 构建与 `plutil -lint` 均通过）。

### Phase 6：工程质量门禁固化（已完成 — v0.5.95）

- **已完成改动**：
  1. 在全部 9 个 workspace crate 根（`lib.rs` 与 `retrobox-app/src/main.rs`）启用 `#![deny(warnings)]`，并在 `prototype/scripts/test-macos.sh` 固化 `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`。
  2. 新增 `prototype/scripts/check-docs.py` 校验 `docs/`、`README.md`、`AGENTS.md`、`prototype/*.md` 与 `platforms/**/*.md` 相对路径链接及图片存在性，并串联进 `test-macos.sh`。
- **验收**：`check-docs.py` 19 份文档 0 断链；`CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh` 全流程通过（`cargo check` 0 警告、`cargo test` 133 通过 / 0 失败 / 38 忽略、`RetroBox.app` release 构建 OK）。

### Phase 7：v0.3 二次模块切分、上下文收敛与数据外置（已完成 — Batch 3B）

- **已完成改动**：
  1. 切分 `retrobox-app/src/{bindings.rs,graphics.rs}` 为 `bindings/{mod,navigation,library,gameplay,sync,window,updater}.rs` 与 `graphics/{mod,profile,presenter}.rs`。
  2. 将 `retrobox-app` 桌面模块与 `run_desktop()` 收口进 `lib.rs`（`main.rs` 精简为 5 行入口），并将 `ui_tests.rs` 从 `src/` 迁出为独立集成测试 [`tests/ui/ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs)。
  3. 收敛 `retrobox-emulator/src/libretro/` 全局可变静态状态至 [`context.rs`](../crates/retrobox-emulator/src/libretro/context.rs) (`SessionContext`)，并将 `options_zh.rs` 翻译表外置为 [`options_zh_keys.tsv`](../crates/retrobox-emulator/src/libretro/options_zh_keys.tsv) 与 [`options_zh_values.tsv`](../crates/retrobox-emulator/src/libretro/options_zh_values.tsv)；将 `hash_bytes`/`hash_file`、`find_ci_child`、`ZArchiveFooter`/`read_zarchive_footer` 下沉至 [`retrobox-domain`](../crates/retrobox-domain/src/lib.rs) 消除重复实现。
- **验收**：`cargo check --locked --workspace --all-targets` & `cargo xwin check --locked` 0 警告 / 0 错误；`RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet` **279 passed, 0 failed, 43 ignored**；`check-docs.py` **43 markdown 0 断链**。

---

## 5. 风险与约束

| 风险 | 应对策略 |
|---|---|
| `app.slint` 拆分改变内部元素作用域导致焦点引擎或 `ui_tests` 失效 | Phase 2 严格保持 `AppWindow` 公开属性/回调签名不变，每次只拆 1 个页面并跑 `ui_tests` 截图对照 |
| 移动 `CARGO_MANIFEST_DIR` 所在 crate 导致 `platforms/macos` 核心路径解析失效 | 先在 Phase 3 统一到 `retrobox-platform` / `retrobox-app` 的测试锚点，复用 `freebios_seed_source_exists_in_dev_workspace` 回归测试 |
| 一次改动跨越多层造成回滚困难 | 严格按 Phase 1–6 顺序推进，每个 Phase 再按 crate/页面拆成单任务提交 |
| 拆分期间意外在 UI 线程引入磁盘/网络阻塞 | 严守 `AGENTS.md` UI 线程纪律，任何新回调均复查 `upgrade_in_event_loop` 与线程池边界 |

---

## 6. 文档同步要求

按 [AGENTS.md](../AGENTS.md) 规范，每完成上述任一 Phase：

1. 同步更新 `docs/kickoff-status-v1.0.md`（记录实际变更与当次 `cargo test --workspace` 实测数据）。
2. 同步更新 `docs/final-development-plan-v1.0.md` §7「工程结构」差距表，以及本文对应阶段状态。
3. 若涉及 `ARC-001`–`ARC-003` 或打包任务完结，同步更新 `docs/final-development-backlog-v1.0.md` 与 `.csv`。

## 7. 跨端复用提取增量（2026-12-29）

- 新增 [`crates/retrobox-emulator/src/wiiu_packs.rs`](../crates/retrobox-emulator/src/wiiu_packs.rs) 统一承载 Wii U `PackSettings`、`pack_paths` 与 `build_pack_tree_rows`，消除桌面 [`graphic_packs.rs`](../crates/retrobox-emulator/src/core_process/graphic_packs.rs)/[`pack_tree.rs`](../crates/retrobox-app/src/bindings/pack_tree.rs) 与 Android 宿主之间的重复实现；同步在 [`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) 抽取通用 `set_warmup_progress_hook` 与在 [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) 补齐 `SimThread::restart`。

## 8. 独立核心维护仓 `RetroBoxCore` 拆分与双仓联动（2026-12-30）

- 在同级目录新建独立仓库 `../RetroBoxCore`，统一通过 Git submodules（`cores/*`，27 个核心仓库）、`manifests/cores.json`、`manifests/core-inputs-v1.json`、`patches/`、`probes/`、`scripts/` 与 `.github/workflows/{lint,core-snapshot,cores-ci,release-cores}.yml` 维护全 26 核心 / 28 平台在 macOS / Windows / Linux / Android 四端的构建、补丁与溯源。
- `RetroBox` 通过 [`retrobox-domain/src/platform/resolve.rs`](../crates/retrobox-domain/src/platform/resolve.rs) 中的 `dev_core_dir_for_workspace` / `dev_freebios_dir_for_workspace`、[`retrobox-platform/src/cores.rs`](../crates/retrobox-platform/src/cores.rs)、[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)、[`vulkan_platform/macos.rs`](../crates/retrobox-video/src/vulkan_platform/macos.rs)、[`prototype/scripts/`](../prototype/scripts/) 与 [`platforms/android/app/build.gradle`](../platforms/android/app/build.gradle) 支持 `RETROBOX_CORE_DIR` 与同级 `../RetroBoxCore` 优先解析及脚本委托，同时完整保留仓内回退路径（`RETROBOX_FORCE_LOCAL_CORES=1` 或未检出 `RetroBoxCore` 时）。
- 应用发布与核心构建分离。移动端完整包和桌面发布流水线使用 [core_release.py](../prototype/scripts/core_release.py) 安装锁定的独立仓库归档，保留开发路径解析和单核心调试夹具。
