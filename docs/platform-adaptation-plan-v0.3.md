# RetroBox 多平台适配计划 v0.3：移动端暂缓与 PSV / Cemu 核心接入总览

> **文档定位**：本文档承接并增量修订 [`platform-adaptation-plan-v0.2.md`](./platform-adaptation-plan-v0.2.md)（遵循 [AGENTS.md](../AGENTS.md) 文档版本纪律，不覆写 v0.2 原文）。按最新产品规划，**原定 v0.3 的 Android / iOS 移动端适配计划暂时搁置（延后至 v0.4+）**，**v0.3 聚焦桌面三端（macOS 15+ `arm64` / Windows `x86_64` / Linux Ubuntu 22.04+ `x86_64`）的高阶主机扩展：接入 PS Vita（`vita3k`）与 Wii U（`cemu` / `parallel-gx2`，macOS 按「MoltenVK 基线 → 离屏 Metal SHM → 跨进程 IOSurface 零拷贝」三步推进）**。
>
> **审计声明**：本文档为纯工程规划文档，不包含已完成能力声明。各阶段实现与真机验收通过后，方按 [AGENTS.md](../AGENTS.md) 规范写入 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md) 与 [`final-development-backlog-v1.0.md`](./final-development-backlog-v1.0.md)。

---

## 1. 版本演进重定基线（v0.2 → v0.3 → v0.4+）

### 1.1 继承的有效约束（来自 v0.2）

1. **UI 线程纪律（[AGENTS.md](../AGENTS.md)）**：Slint UI 线程禁止同步磁盘批量 IO、网络请求、核心阻塞调用、GPU 等待或无上限线程生成；PSV / Cemu 的解包、固件/密钥检验、着色器编译与核心渲染均必须在 `--retrobox-core-worker` 独立子进程或 `UiIo` 后台线程池中执行。
2. **全核心独立进程隔离**：macOS / Windows / Linux 桌面三端统一启用 `--retrobox-core-worker` 沙箱，防止重型 C++ 核心（尤其是高内存占用的 Vita3K 与 Cemu）崩溃、异常或退卡析构拖垮主 UI。
3. **二维渲染后端最优适配原则（[`rendering-backend-fit-v1.0.md`](./rendering-backend-fit-v1.0.md)）**：继续沿用「宿主 OS × 目标系统」二维矩阵与惰性 `RuntimeCapabilityProbe`，禁止用单一全局渲染队列硬套全部系统。
4. **合法与非商业边界**：应用主体维持 GPL-3.0 与非商业定位；严禁随仓或随安装包分发任何游戏 ROM、PS Vita 官方系统固件（`PSP2UPDAT.PUP`）、Wii U `keys.txt` / `title.tik` / 商业 BIOS。

### 1.2 v0.3 范围调整与移动端搁置口径

| 版本 | 原规划定位（`platform-adaptation-plan-v0.2.md`） | **最新规划定位（本版锁定）** | 资产与代码处置策略 |
|---|---|---|---|
| **v0.2（桌面 GA 收口）** | Windows + Linux + macOS 全核内置（26 平台 / 24 核）与软件内自更新 | **维持不变**（继续完成 Windows/Linux 实机收口与发布签名） | 不受影响 |
| **v0.3（本次重定）** | iOS（双通道含侧载 JIT）+ Android 移动端适配 | **桌面三端（macOS 15+ `arm64` / Windows `x86_64` / Linux Ubuntu 22.04+ `x86_64`）高阶平台扩充：PS Vita (`psv`) + Wii U (`wiiu` / Cemu)**，全平台矩阵由 **26 平台 / 24 核心** 扩展至 **28 平台 / 26 核心** | 锁定最低系统基线（Linux 22.04 GLIBC 2.35、macOS 15），补齐双模拟摇杆、独立原生存档目录（`mlc01` / `ux0`）、`SET_GEOMETRY` 动态布局及 macOS Cemu 三步 Metal 渲染演进 |
| **v0.4+（延后）** | — | **承接原移动端计划（Android `arm64-v8a` + iOS `appstore`/`sideload-jit`）** | 仓内既有 `platforms/android/`、`VirtualPad`、`CredentialBridge` 与移动渲染规划原文保留冻结，不破坏兼容接口，待桌面 v0.3 稳定后再重启调度 |

> **桌面端对移动端资产的保护**：搁置期间不删除 `crates/retrobox-platform/src/android.rs`、`crates/retrobox-ui/ui/components/virtual_pad.slint`、`crates/retrobox-domain/src/platform/resolve.rs` 及 [`rendering-backend-fit-v1.0.md`](./rendering-backend-fit-v1.0.md) 中的 `HostOs::{Ios, Android, HarmonyOs}` 枚举分支，确保将来重启移动端时零返工。

---

## 2. v0.3 新增两平台核心选型总览

详细技术方案与按 crate 改造清单见专项文档：**[`v0.3-psv-cemu-integration-plan-v1.0.md`](./v0.3-psv-cemu-integration-plan-v1.0.md)**。

| 维度 | PS Vita (`psv`) | Wii U (`wiiu`) |
|---|---|---|
| **选定核心** | `vita3k_libretro`（[`WizzardSK/vita3k-libretro`](https://github.com/WizzardSK/vita3k-libretro)，`libretro` 分支） | `parallel_gx2` / `cemu_libretro`（[`libretro/parallel-gx2`](https://github.com/libretro/parallel-gx2) + [`cemu-project/Cemu`](https://github.com/cemu-project/Cemu) Metal 修复同步） |
| **开源协议** | **GPL-2.0+**（与 RetroBox GPL-3.0 兼容） | **MPL-2.0**（与 RetroBox GPL-3.0 兼容，需随附源码与补丁溯源） |
| **macOS 核心获取与图形栈（最低 macOS 15）** | Buildbot 暂无 macOS 包 → 由 `build-cores-macos.sh` 从源码（`ci-macos-arm64` CMake preset，target `15.0`）编译，走 **Vulkan (`MoltenVK`)** | Buildbot 提供 `cemu_libretro.dylib.zip`；按**三步推进**（`15.0` 部署基线）：**① MoltenVK 基线 → ② 离屏 Metal SHM → ③ 跨进程 `IOSurface` 零拷贝** |
| **Windows / Linux 核心与图形栈（Linux 最低 Ubuntu 22.04）** | Buildbot 已提供 Windows `vita3k_libretro.dll`；**Linux 为满足 Ubuntu 22.04（GLIBC 2.35）基线不可直接采用 Buildbot 24.04 产物**，由 `build-cores-linux.sh` 在 22.04 环境编出并通过 GLIBC 符号审查；图形走 **Vulkan >= 1.1 -> GL Core 4.3+** | Buildbot 已提供 `cemu_libretro.{dll,so}`（Linux 在 22.04 环境重编或校验 GLIBC <= 2.35）；优先 **Vulkan**（v2 协商），回退 **OpenGL Core 4.5**（需 `SET_HW_SHARED_CONTEXT`，Wayland 强制 Vulkan） |
| **内容格式** | `.vpk`、`.pkg`、NoNpDrm `.zip`、解压目录 `eboot.bin` | `.wua`（推荐单文件含升级/DLC）、`.wud`、`.wux`、`.iso`（WUD）、`.rpx`（Loadiine 目录）、`.elf`（PPC）、`title.tmd`（NUS） |
| **必需固件 / 密钥** | 用户自备 `vita3k/firmware.pup` + `vita3k/preinst.pup`（可选 `font.pup`）；内置资源随核心自动解包至 `system/vita3k/` | `.wua`/已解密格式免密钥；加密 `.wud`/`.wux` 需同目录 `*.key` 或 `system/Cemu/keys.txt` |
| **即时存档 vs 原生存档** | **`savestate = false`**（不支持即时存档）；游戏存档写入 `system/vita3k/ux0/user/00/savedata/` | **`savestate = false`**（不支持即时存档）；游戏存档/升级/DLC 写入 `<save_dir>/Cemu/mlc01/` |
| **关键外设与交互** | 双模拟摇杆、前屏直点触控 + `L2` 背板触控修饰、陀螺仪/加速度计接口 | GamePad + Pro 手柄（1–4 端口）、双摇杆、TV/GamePad(DRC) 多屏布局动态切换（`SET_GEOMETRY`）、GamePad 触控、陀螺仪/麦克风 |

---

## 3. v0.3 版本总交付与里程碑概要

v0.3 按 6 个递进里程碑推进（总估算约 38–46 人日，详细任务拆分与验收门禁见 [`v0.3-psv-cemu-integration-plan-v1.0.md`](./v0.3-psv-cemu-integration-plan-v1.0.md) §7）：

1. **M3.0 共性前端与运行时前置底座**：修复 `ENV_GET_SAVE_DIRECTORY` 与 `SYSTEM_DIRECTORY` 混用、接入 `SET_GEOMETRY` / `SET_SYSTEM_AV_INFO` / `SET_MESSAGE_EXT` / `ENV_SHUTDOWN`、补齐真双模拟摇杆（Left/Right `Axis` 透传 `DEVICE_ANALOG` 与 `core_process` 帧协议）及原生存档目录语义。
2. **M3.1 PSV（`vita3k_libretro`）三端基线接入**：`psv` 平台档案、`.vpk`/`.pkg`/`.zip`/`eboot.bin` 识别与防误扫、`vita3k` 三件套固件巡检、macOS `arm64` 源码构建脚本 + MoltenVK 兼容调优、前/后触控与图标/元数据接入。
3. **M3.2 Cemu（`parallel-gx2`）三端基线接入（Step 1：MoltenVK / Vulkan / GL 4.5）**：`wiiu` 平台档案、`.wua`/`.wud`/`.wux`/`.iso`/`.rpx`/`.elf`/`title.tmd` 消歧与 Loadiine/NUS 目录识别、`keys.txt` / `mlc01` / `graphicPacks` 路径隔离、多屏布局与 GamePad 触控映射、macOS `MoltenVK` 与 Win/Linux Vulkan + OpenGL 共享上下文基线跑通。
4. **M3.3 macOS 15+ Cemu 原生 Metal 演进（Step 2 → Step 3）**：基于 `parallel-gx2` 已编入的 `MetalRenderer` + `metal-cpp`（锁定 `-mmacosx-version-min=15.0`），先完成 **Step 2 离屏 Metal SHM**（验证几何着色器与稳定性），再推进 **Step 3 跨进程 `IOSurface` 零拷贝**直通宿主 MetalFX 与 [`macos_shell.m`](../crates/retrobox-app/src/macos_shell.m)。
5. **M3.4 在线封面、内嵌图标提取、双语核心选项与 UI 完善**：接入 `Sony_-_PlayStation_Vita` / `Nintendo_-_Wii_U` 在线封面与 DAT 匹配、`.vpk` `sce_sys/icon0.png` 与 `.wua`/`meta/iconTex.tga` 内嵌图标提取、`platform_icon.slint` 新增 PSV & Wii U 矢量图标、补齐约 60+ 项 `cemu_*` / `vita3k_*` 中文选项翻译与原生目录存档同步评估。
6. **M3.5 全三端打包、基线门禁与长稳验收**：升级 `Info.plist` `LSMinimumSystemVersion=15.0`、`vita3k_libretro`（Linux Ubuntu 22.04 `GLIBC <= 2.35` 验证）与 `cemu_libretro`（含 Metal 补丁链）三端构建、`licenses/` 归档（GPL-2.0+ / MPL-2.0 源码要约）、桌面实机 10 分钟稳定性与音画/热控回归。

---

## 4. 关联文档索引

- [`v0.3-psv-cemu-integration-plan-v1.0.md`](./v0.3-psv-cemu-integration-plan-v1.0.md) — **v0.3 PSV 与 Cemu（含 Mac Metal）详细接入方案与工程实施蓝图**
- [`platform-adaptation-plan-v0.2.md`](./platform-adaptation-plan-v0.2.md) — v0.2 桌面全核内置与自更新基线（原 §7 移动端计划现已延后至 v0.4+）
- [`rendering-backend-fit-v1.0.md`](./rendering-backend-fit-v1.0.md) — 宿主 OS × 目标系统二维渲染后端适配规范
- [`vulkan-moltenvk-frontend-plan-v1.0.md`](./vulkan-moltenvk-frontend-plan-v1.0.md) — 统一 Vulkan / MoltenVK 前端设计
- [`video-enhancement-abstraction-plan-v1.0.md`](./video-enhancement-abstraction-plan-v1.0.md) — MetalFX / wgpu 超分插帧与 `IOSurface` 零拷贝管线设计
