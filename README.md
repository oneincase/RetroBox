<div align="center">

<a href="https://oneincase.github.io/RetroBox/"><img src="crates/retrobox-ui/assets/retrobox-icon.svg" alt="进入 RetroBox 官网" width="84" height="84" /></a>

# RetroBox

[![进入 RetroBox 官网](https://img.shields.io/badge/RetroBox-进入官网%20↗-ff855c?style=for-the-badge)](https://oneincase.github.io/RetroBox/) [![下载 RC1](https://img.shields.io/badge/下载-0.3.1%20RC1-75dfcc?style=for-the-badge)](https://oneincase.github.io/RetroBox/#download)

**Rust + Slint 跨平台复古游戏模拟器 · 0.3.1 RC1（桌面端）/ Android ARM64 全平台对齐**

独立核心进程隔离 · 硬件渲染 / 120Hz 插帧与色彩管理 · 局域网双人联机 · 端到端加密云同步 · 28 平台 / 26 核心全端覆盖

[![Desktop CI](https://github.com/oneincase/RetroBox/actions/workflows/ci.yml/badge.svg)](https://github.com/oneincase/RetroBox/actions/workflows/ci.yml)
[![Cores CI](https://github.com/oneincase/RetroBox/actions/workflows/cores-ci.yml/badge.svg)](https://github.com/oneincase/RetroBox/actions/workflows/cores-ci.yml)
[![Android CI](https://github.com/oneincase/RetroBox/actions/workflows/android.yml/badge.svg)](https://github.com/oneincase/RetroBox/actions/workflows/android.yml)
[![Release](https://github.com/oneincase/RetroBox/actions/workflows/release.yml/badge.svg)](https://github.com/oneincase/RetroBox/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL%203.0-blue.svg)](./LICENSE)

[交互式界面预览](https://oneincase.github.io/RetroBox/#preview) · [下载安装](#下载安装) · [核心特性](#核心特性) · [支持平台](#支持平台28-平台--26-核心) · [快速开始](#快速开始) · [CI/CD 与核心复用](#cicd-与核心复用) · [文档索引](#仓库结构与文档索引)

<br/>

<a href="https://oneincase.github.io/RetroBox/"><img src="docs/screenshots/home.png" alt="RetroBox 首页 · 点击进入官网" width="86%" /></a>

</div>

---

## 下载安装

**[0.3.1-rc.1 发布说明](https://github.com/oneincase/RetroBox/releases/tag/beta-latest)** · Beta 频道候选版。每个平台任选一个安装包。升级前请在游戏内保存进度，退出 RetroBox 并备份重要存档。

| 系统 | 推荐下载 | 其他格式 |
|---|---|---|
| macOS · Apple Silicon | [DMG](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.1-macos-arm64.dmg) | [应用 ZIP](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.1-macos-arm64.app.zip) |
| Windows · x86_64 | [安装版 EXE](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.1-windows-x86_64-setup.exe) | [便携版 ZIP](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.1-windows-x86_64-portable.zip) |
| Linux · x86_64 | [AppImage](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.1-linux-x86_64.AppImage) | [tar.gz](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.1-linux-x86_64.tar.gz) |
| Android · ARM64 | [Actions 工作流构建](https://github.com/oneincase/RetroBox/actions/workflows/android.yml) | [本地源码构建指南](./platforms/android/README.md) |

- **macOS**　打开 DMG，将 RetroBox 拖入“应用程序”。本次仅支持 M 系列芯片。
- **Windows**　便携版请完整解压到可写目录，运行 `RetroBox.exe`。升级时保留 `data` 和 `portable.txt`。
- **Linux**　为 AppImage 添加执行权限后运行。若无法挂载，解压 tar.gz 并运行 `RetroBox.AppDir/AppRun`。
- **Android**　`main` 分支已完成 **26 核心 / 28 平台**全量追平并在真机实测通过；暂未随 `0.3.1-rc.1` 上传预编译签名 APK，可在 `RetroBox Android ARM64` 工作流或本地运行 [`build-android.sh`](./prototype/scripts/build-android.sh) 构建安装。

**Linux tar.gz 版从 RC1 升级时请手动迁移。** 退出程序，独立备份实际数据目录，在新目录解压新版，复制原有数据和便携标记，验证读档后再清理旧版。请勿用 RC1 原地更新。新版更新器仅支持独立的 `RetroBox.AppDir`，保留顶层和 `usr/bin` 下的 `data` 与 `portable.txt`。原地升级前请预留复制空间。需回退时先退出并备份最新进度，移开新目录，核对同级隐藏目录 `.retrobox-rollback-*/previous` 的版本和数据，再将对应的 `previous` 移回并改名为 `RetroBox.AppDir`。

首次使用时，在游戏库添加游戏目录（Android 支持文件与目录批量扫描导入，含 Wii U NUS / Loadiine 与 PS Vita 标题目录），并在核心设置中检查 BIOS。安装包不含商业游戏、商业 BIOS 或密钥。PS Vita 固件位于 BIOS 目录下 `vita3k/firmware.pup`、`vita3k/preinst.pup` 与可选 `vita3k/font.pup`；PS2 BIOS 置于 `pcsx2/bios/`，Wii U 光盘密钥置于 `Cemu/keys.txt`。

### 近期主线更新重点（Desktop + Android）

- **Android ARM64 全量追平 28 平台 / 26 核心并完成真机验收**：在原 21 核心基础上新增构建与适配 **PS2（`PCSX2`）**、**Wii U（`Cemu`）**、**PS Vita（`Vita3K`）**、**Flash（`Ruffle`）** 与 **Java J2ME（`FreeJ2ME`，独立 `:j2me` 服务进程）**，补齐 PS2 `VK_KHR_push_descriptor` → `GLES >= 3.1` → `SW` 协商、Vita3K 字体兼容补丁、Ruffle Bionic TLS 安全卸载及默认横屏锁定；已在 **小米 15（Android 17 / Adreno 830）** 完成推送 ROM/BIOS 后全 5 新增核心（含 PS2 硬件 Vulkan 60 FPS、`slot=99` 自动续档、Wii U `切屏·GamePad`）与 `am instrument OK (15 tests)` 实机闭环。
- **桌面端渲染、色彩、插帧与音频加固**：接入 macOS Core Graphics / Windows WCS 显示器 `33³` 3D LUT SDR 校色及饱和度/对比度/伽马调节；升级 3 级金字塔 **Metal Flow 120Hz** 高刷插帧节律与静止 HUD 保护；新增 Wii U 图形包按游戏树形分类配置、3DS 出厂上下双屏与全平台无滤镜默认配置、桌面库/封面批量清理，以及 Ruffle 浮点限幅、PPSSPP 突跳平滑、Citra 突发缓冲与 Vita3K 纹理哈希校验。
- **0.3.1 RC1 发行与 v0.4 联机页面改造**：延续 PSV/街机 ZIP 启动修复、同帧纹理复用、统一六包 Ed25519 签名清单，并在桌面与 Android 对齐顶栏第 3 项 **`联机`** 主页签（自动扫描局域网房间、`+ 创建房间` 自动推荐可联机库游戏与单独指定 ROM、Android 离线 `Camera2`/相册扫码入房与严格 `<= 1` 单层弹框规范），已完成 Mac ↔ 小米 15 无线局域网实机发现、SAS 核对与锁步对战验证。

[22 个核心的帧率与内存实测](./docs/core-performance-soak-v1.0.md) · [原始采样](./docs/core-performance-samples-v1.0.csv)

## 核心特性

- **28 平台 / 26 枚 Libretro 核心全端对齐**：桌面端（macOS / Windows / Linux）与 **Android ARM64** 现已全部覆盖 FC/SFC/GB/GBA/NDS/3DS/N64/GC/Wii U、PS1/PSP/PS2/PS Vita、MD/32X/SS/DC、PCE/PC-FX/WSwan/NGP/Atari 2600、FBNeo/MAME 2003-Plus 街机以及 Adobe Flash（Ruffle）与 Java J2ME（FreeJ2ME）；随附开源 NDS BIOS（[freebios](./platforms/macos/freebios/README.txt)），不含商业 ROM / BIOS。
- **硬件渲染、Metal Flow 120Hz 与 SDR 色彩管理**：桌面端核心独立子进程崩溃隔离，Android 通过 `:j2me` 隔离进程运行 FreeJ2ME、通过 `DetachedCoreLibrary` 延后卸载保护 Bionic TLS；支持 macOS Metal `IOSurface` 零拷贝、MetalFX 超分与 3 级金字塔 120Hz 光流插帧、macOS/Windows 显示器 `33³` 3D LUT 校色与饱和度/对比度/伽马分档、3DS 硬件着色器、Wii U 图形包按游戏分类配置，以及 Android Adreno `VK_KHR_push_descriptor` / GLES 3.1 自适应协商与横屏锁定切换。
- **独立外设作用域、局域网联机与跨端加密同步**：UI 与全 28 平台各自维护独立键位映射；支持多手柄 `P1–P4` 指派、分端口震动与 6 轴体感、10 槽即时存档与 `slot=99` 自动续档；支持桌面端与 Android 全 UI **局域网双人 QUIC 联机（LAN Netplay）**、WebDAV + `SPAKE2` + `ChaCha20-Poly1305` 端到端加密云同步，以及桌面端 Ed25519 签名自更新。

<details>
<summary>界面预览（游戏库 / 存档详情 / 游玩与画质 / 核心选项 / 手柄与核心设置）</summary>

<br/>

<table>
  <tr>
    <td width="50%" align="center"><img src="docs/screenshots/library.png" alt="游戏库" /><br/><sub>游戏库分类、Wii U 去重与方形图标适配</sub></td>
    <td width="50%" align="center"><img src="docs/screenshots/detail-saves.png" alt="游戏详情与存档" /><br/><sub>详情页、10 槽即时存档与电池存档管理</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><img src="docs/screenshots/playing-hud.png" alt="游玩浮层 HUD" /><br/><sub>独立核心子进程游玩与自适应控制条</sub></td>
    <td width="50%" align="center"><img src="docs/screenshots/gfx-shaders.png" alt="画面与着色器" /><br/><sub>内置 CRT / LCD / xBR 着色器与分辨率/AF 实时调节</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><img src="docs/screenshots/core-options.png" alt="核心选项" /><br/><sub>Libretro 核心选项中文化与实时生效</sub></td>
    <td width="50%" align="center"><img src="docs/screenshots/settings-cores-bios.png" alt="核心与 BIOS 体检" /><br/><sub>核心状态、BIOS 校验与硬件后备状态</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><img src="docs/screenshots/controller-gamepad.png" alt="多手柄绑定" /><br/><sub>28 平台独立手柄绑定与 P1–P4 端口分配</sub></td>
    <td width="50%" align="center"><img src="docs/screenshots/controller-keyboard.png" alt="独立键盘映射" /><br/><sub>UI 与各核心独立键盘快捷键及直通开关</sub></td>
  </tr>
</table>

</details>

---

## 支持平台（28 平台 / 26 核心）

| 目标端 | 运行与打包形态 | 状态 |
|---|---|---|
| **macOS (Apple Silicon arm64)** | `.app` + `.dmg`（Metal / Vulkan via MoltenVK + 内置 JRE） | 桌面与打包 CI 通过，已完成[部分核心十分钟实测](./docs/core-performance-soak-v1.0.md) |
| **Windows (x86_64)** | 便携 `.zip` + NSIS `.exe`（D3D11 / Vulkan + 内置 JRE） | 桌面与打包 CI 通过，实机验收待完成 |
| **Linux (x86_64)** | `.tar.gz` + `.AppImage`（OpenGL / Vulkan + 内置 JRE） | 桌面与打包 CI 通过，实机验收待完成 |
| **Android (ARM64 arm64-v8a)** | Debug/Release APK & AAB（OpenGL ES 3.2 / Vulkan + `:j2me` 隔离服务） | 源码构建与 CI 就绪，**全 26 核心 / 28 平台对齐**并已在 `RetroBoxA0` 与 **小米 15（Adreno 830）** 完成实机验证；`16 KiB` 页真机与正式签名发行包待完成（[Android 指南](./platforms/android/README.md)） |
| **iOS** | 保留跨平台内核与同步接口 | 规划于 `v0.4+` |

<details>
<summary>展开查看全部 28 个模拟平台与内置核心对照表</summary>

| 分类 | 平台 | 内置 Libretro 核心 | 渲染与关键特性 |
|---|---|---|---|
| 家用机 | FC / NES | `fceumm` | 原生帧 / 着色器 |
| 家用机 | SFC / SNES | `snes9x` | 原生帧 / 着色器 |
| 家用机 | SEGA Mega Drive / 32X / Saturn / Dreamcast | `genesis_plus_gx` / `picodrive` / `mednafen_saturn` / `parallel_dc` | DC 支持 OpenGL / Vulkan 硬件加速 |
| 家用机 | PC Engine / PC-FX | `mednafen_pce` / `mednafen_pcfx` | 光盘与 HuCard 多格式 |
| 家用机 | PlayStation 1 / PS2 | `pcsx_rearmed` / `pcsx2` | PS2 支持 D3D11/GL 内部分辨率与动态 AF |
| 家用机 | Nintendo 64 / GameCube / Wii | `mupen64plus_next` / `dolphin` | GC/Wii 硬件渲染 |
| 家用机 | Wii U | `cemu` (patched `parallel-gx2`) | macOS Metal / Win & Linux Vulkan，自动合并更新档与 DLC |
| 家用机 | Atari 2600 | `stella2014` | — |
| 掌机 | GB / GBC / GBA | `gambatte` / `mgba` | RTC / 多槽位即时存档 |
| 掌机 | Nintendo DS / Nintendo 3DS | `melonds` / `citra` | NDS 免自备 BIOS；3DS 默认硬件着色器 + 单主屏 |
| 掌机 | PSP / PlayStation Vita | `ppsspp` / `vita3k` | macOS Metal via MoltenVK，PSV 支持动态 AF 与图标提取 |
| 掌机 | WonderSwan / Neo Geo Pocket | `mednafen_wswan` / `mednafen_ngp` | 支持竖屏 / 色板 |
| 街机 | Arcade (FBA / MAME) | `fbneo` / `mame2003_plus` | CHD / 街机名称索引去重 |
| 网页与移动端 | Adobe Flash / Java J2ME | `ruffle` / `freej2me` | 键盘直通 + 随包 `freej2me-lr.jar` 与 `jlink` JRE |

</details>

---

## 快速开始

以下步骤供从源码构建的开发者使用。直接运行请见[下载安装](#下载安装)。

### 构建环境要求

- **Rust**：`1.97.1`（与桌面 CI 基线一致，支持 Cargo workspace，`--locked` 模式构建）
- **macOS**：macOS 15+、Xcode Command Line Tools；编译/打包可选 `cmake`、`ninja`、`ant`、`molten-vk`、`glslang`、`openssl@3`、JDK 21
- **Windows**：Visual Studio Build Tools（MSVC x64）、MSYS2 `MINGW64`、`ant`、`ninja`、Strawberry Perl、NASM、NSIS、JDK 21
- **Linux**：Ubuntu 22.04+，OpenGL / EGL / Vulkan / ALSA / udev / D-Bus / X11 / libusb / libssl 开发包、Python 3.12+、`clang-20` + `lld-20`、`ant`、JDK 21

### 本地编译核心与运行（或直接复用 CI 核心）

> **可直接复用 CI 产物**：在 Actions 的 `Cores CI` 成功运行页下载 `cores-macos-arm64` / `cores-windows-x86_64` / `cores-linux-x86_64`（例如 `gh run download <run-id> -n cores-macos-arm64 -D platforms/macos`），即可跳过耗时核心编译。

```bash
# 1. 拉取或源码编译当前平台全 26 枚核心 + 精简 JRE + PPSSPP/FreeJ2ME 资产
# macOS (Apple Silicon):
BUILD_VITA3K=1 BUILD_CEMU=1 BUILD_CITRA_VULKAN=1 bash prototype/scripts/build-cores-macos.sh all
# Windows (PowerShell):
# ./prototype/scripts/build-cores-windows.ps1 -Filter all -FetchBuildbot -BuildVita3k -BuildCemu -CleanBuildDirs
# Linux (x86_64):
# FETCH_BUILDBOT=1 BUILD_VITA3K=1 BUILD_CEMU=1 bash prototype/scripts/build-cores-linux.sh all

# 2. 编译并启动开发版桌面应用
cargo run --locked -p retrobox-app

# 3. 运行工作区测试、28 平台核心 ABI/加载探针与文档校验
RUSTFLAGS="-D warnings" cargo test --locked --workspace -- --test-threads=1
cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored --nocapture
python3 prototype/scripts/check-docs.py

# 4. Android ARM64 全 26 核心与 APK 构建（需 ANDROID_HOME / NDK 30 / cargo-ndk）
# bash prototype/scripts/build-cores-android.sh all
# prototype/scripts/build-android.sh --setup
```

---

## CI/CD 与核心复用

仓库将**轻量日常检查**与**重型三端核心编译**彻底隔离，避免普通分支提交误触长时间编译，同时保证打标签或复跑时高效复用已编译的核心产物：

| 工作流 | 触发方式 | 职责与核心复用策略 |
|---|---|---|
| [`.github/workflows/ci.yml`](./.github/workflows/ci.yml) | `push (main)` / `pull_request` / 手动 | Rust `-D warnings` 静态检查、全工作区单元测试（含 `retrobox-ui` 测试）、Shell / YAML / Markdown 断链校验；**不编译核心**。 |
| [`.github/workflows/cores-ci.yml`](./.github/workflows/cores-ci.yml) | **`cores-*` 标签** / `release.yml` 调用 / 手动 | 三端（`macos-15` / `windows-2022` / `ubuntu-22.04`）核心构建、`all_bundled_cores_pass_abi_and_loader_probe` 与包体冒烟。<br/>• **缓存复用**：`actions/cache/restore` + `save` 按 `build-cores-*` 与 `*.patch` 哈希缓存 26 核心 + JRE + PPSSPP/FreeJ2ME 资产 + `licenses/`，命中并校验完整即跳过编译器安装与编译，直接跑当前代码 ABI 探针与打包（支持 `force_rebuild_cores=true` 强制重建）。<br/>• **产物复用**：每次全核运行上传 30 天保留的 `cores-macos-arm64`、`cores-windows-x86_64`、`cores-linux-x86_64`，可供本地下载或传入 `cores_run_id` 跨运行直接复用。 |
| [`.github/workflows/android.yml`](./.github/workflows/android.yml) | 手动（`debug` / `release`） | 编齐 Android ARM64 全 26 枚 `.so`、`freej2me-android.dex` 与完整 APK/AAB，校验 `0x4000` 对齐、ABI 符号与许可归档。 |
| [`.github/workflows/release.yml`](./.github/workflows/release.yml) | **`v*.*.*` 标签** / 手动 | 校验版本、频道和签名密钥，核对三端程序内置版本与公钥，签名覆盖六包。Beta / RC 发布至 `beta-latest`，正式版还需同提交 Desktop CI 通过，只创建待验收草稿。[发布步骤](./docs/desktop-release-readiness-v1.0.md) |
| [`.github/workflows/pages.yml`](./.github/workflows/pages.yml) | 手动选择 `main` | 将官网页面、样式、脚本及截图部署到 [GitHub Pages](https://oneincase.github.io/RetroBox/)。 |

---

## 仓库结构与文档索引

```text
RetroBox/
├── crates/retrobox-{app,ui,domain,emulator,library,platform,save,sync,video}/
├── platforms/{macos,windows,linux,android}/   # 打包清单、开源 freebios 与本地核心放置目录
├── prototype/scripts/                         # 三端拉核/编译/补丁/打包/签名与文档检查脚本
├── .github/workflows/{ci,cores-ci,release,pages}.yml
└── docs/                                      # 架构、状态、规格与开发计划文档
```

- **进度与规范**：[项目分析与改进建议](./docs/project-analysis-and-recommendations-v1.0.md) · [开工状态](./docs/kickoff-status-v1.0.md) · [最终开发计划](./docs/final-development-plan-v1.0.md) · [开发任务 Backlog](./docs/final-development-backlog-v1.0.md)
- **平台与核心**：[核心说明](./prototype/CORES.md) · [Android 指南](./platforms/android/README.md) · [第三方组件许可](./platforms/THIRD_PARTY.md) · [v0.3 平台适配](./docs/platform-adaptation-plan-v0.3.md) · [PSV / Cemu 接入](./docs/v0.3-psv-cemu-integration-plan-v1.0.md) · [渲染后端适配](./docs/rendering-backend-fit-v1.0.md)
- **界面与同步**：[Slint UI 规格 v0.3](./docs/slint-component-spec-v0.3.md) · [端到端加密云同步设计](./docs/sync-design-v1.0.md)

## 开源许可

RetroBox 主程序源码以 **GNU General Public License v3.0 ([LICENSE](./LICENSE))** 发布；各 Libretro 核心、MoltenVK、Temurin JRE 及开源 BIOS 的原始许可与构建溯源见 [platforms/THIRD_PARTY.md](./platforms/THIRD_PARTY.md)。
