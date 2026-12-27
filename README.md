<div align="center">

<a href="https://oneincase.github.io/RetroBox/"><img src="crates/retrobox-ui/assets/retrobox-icon.svg" alt="进入 RetroBox 官网" width="84" height="84" /></a>

# RetroBox

[![进入 RetroBox 官网](https://img.shields.io/badge/RetroBox-进入官网%20↗-ff855c?style=for-the-badge)](https://oneincase.github.io/RetroBox/) [![下载 RC1](https://img.shields.io/badge/下载-0.3.1%20RC1-75dfcc?style=for-the-badge)](https://oneincase.github.io/RetroBox/#download)

**Rust + Slint 跨平台复古游戏模拟器 · 0.3.1 RC1（候选版）**

独立核心进程隔离 · 硬件渲染 / 着色器 · 多格式存档管理 · 端到端加密云同步 · 28 平台 / 26 核心开箱即用

[![Desktop CI](https://github.com/oneincase/RetroBox/actions/workflows/ci.yml/badge.svg)](https://github.com/oneincase/RetroBox/actions/workflows/ci.yml)
[![Cores CI](https://github.com/oneincase/RetroBox/actions/workflows/cores-ci.yml/badge.svg)](https://github.com/oneincase/RetroBox/actions/workflows/cores-ci.yml)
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

- **macOS**　打开 DMG，将 RetroBox 拖入“应用程序”。本次仅支持 M 系列芯片。
- **Windows**　便携版请完整解压到可写目录，运行 `RetroBox.exe`。升级时保留 `data` 和 `portable.txt`。
- **Linux**　为 AppImage 添加执行权限后运行。若无法挂载，解压 tar.gz 并运行 `RetroBox.AppDir/AppRun`。

首次使用时，在游戏库添加游戏目录，并在核心设置中检查 BIOS。安装包不含商业游戏、商业 BIOS 或密钥。PS Vita 的系统固件和预装包分别放在 BIOS 目录下的 `vita3k/firmware.pup`、`vita3k/preinst.pup`，可选字体包为 `vita3k/font.pup`。

### RC1 更新重点

- 修复 PS Vita 和街机 ZIP 被误当作光盘镜像的问题。Vita3K 按路径加载时，宿主只读取文件头做校验。
- PSV 在未旋转的 Vulkan 共享内存路径上复用像素完全相同的画面，音频照常交付。优化软件渲染、GameCube 像素转换和多核心音频缓冲复用。
- 统一三端版本显示，修复候选版升级至正式版时的版本判断。签名更新清单覆盖六个安装包。

在 Apple M5 上，《伊苏 起源》10 分钟测试中有 59.8% 的交付帧复用了上一帧缓冲。该比例不能换算为游戏帧率增幅。PSV 仍有 Dynarmic 异常日志，部分 Flash 内容依赖当前核心不支持的 ActionScript 3 功能。

[22 个核心的帧率与内存实测](./docs/core-performance-soak-v1.0.md) · [原始采样](./docs/core-performance-samples-v1.0.csv)

## 核心特性

- **28 平台 / 26 枚 Libretro 核心开箱即用**：覆盖 FC/SFC/GB/GBA/NDS/3DS/N64/GC/Wii U、PS1/PSP/PS2/PS Vita、MD/32X/SS/DC、PCE/PC-FX/WSwan/NGP/Atari 2600、FBNeo/MAME 2003-Plus 街机以及 Adobe Flash（Ruffle）与 Java J2ME（FreeJ2ME + 内置精简 JRE）；已随附开源 NDS BIOS（[freebios](./platforms/macos/freebios/README.txt)），不含商业 ROM / BIOS。
- **跨平台原生界面与硬件渲染**：基于 Rust + Slint 构筑轻量界面（UI 线程严禁批量磁盘 IO 与网络阻塞），核心独立子进程崩溃隔离；支持 macOS Metal `IOSurface` 零拷贝、3DS 硬件着色器默认加速、Wii U Cemu 更新档 / DLC 自动索引合并及分辨率包自动匹配、PS2/PSV 动态各向异性过滤，以及零离屏 FBO 的 OpenGL 轻量四角圆角遮罩。
- **独立作用域外设、体感与存档系统**：UI 与全部 28 个平台各自维护独立键位与映射作用域；支持多手柄 UUID 端口（`P1–P4`）指派、分端口震动、鼠标与右摇杆模拟体感、暂停菜单一键快速改键、10 槽即时存档与槽位详情、压缩 ROM 智能解包及启动/退出过渡状态流。
- **端到端加密云同步与签名更新**：采用 `SPAKE2` 配对和 `ChaCha20-Poly1305` + `Argon2id` 存档加密（凭据入 macOS Keychain / Windows Credential Manager / Linux Secret Service），支持本地目录与 WebDAV 同步、局域网配对，并通过 Ed25519 签名校验应用内自动更新。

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
| **Android / iOS** | 保留 Android 宿主与跨平台接口 | 延至 v0.4+ |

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
```

---

## CI/CD 与核心复用

仓库将**轻量日常检查**与**重型三端核心编译**彻底隔离，避免普通分支提交误触长时间编译，同时保证打标签或复跑时高效复用已编译的核心产物：

| 工作流 | 触发方式 | 职责与核心复用策略 |
|---|---|---|
| [`.github/workflows/ci.yml`](./.github/workflows/ci.yml) | `push (main)` / `pull_request` / 手动 | Rust `-D warnings` 静态检查、全工作区单元测试（含 `retrobox-ui` 测试）、Shell / YAML / Markdown 断链校验；**不编译核心**。 |
| [`.github/workflows/cores-ci.yml`](./.github/workflows/cores-ci.yml) | **`cores-*` 标签** / `release.yml` 调用 / 手动 | 三端（`macos-15` / `windows-2022` / `ubuntu-22.04`）核心构建、`all_bundled_cores_pass_abi_and_loader_probe` 与包体冒烟。<br/>• **缓存复用**：`actions/cache/restore` + `save` 按 `build-cores-*` 与 `*.patch` 哈希缓存 26 核心 + JRE + PPSSPP/FreeJ2ME 资产 + `licenses/`，命中并校验完整即跳过编译器安装与编译，直接跑当前代码 ABI 探针与打包（支持 `force_rebuild_cores=true` 强制重建）。<br/>• **产物复用**：每次全核运行上传 30 天保留的 `cores-macos-arm64`、`cores-windows-x86_64`、`cores-linux-x86_64`，可供本地下载或传入 `cores_run_id` 跨运行直接复用。 |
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
- **平台与核心**：[核心说明](./prototype/CORES.md) · [第三方组件许可](./platforms/THIRD_PARTY.md) · [v0.3 平台适配](./docs/platform-adaptation-plan-v0.3.md) · [PSV / Cemu 接入](./docs/v0.3-psv-cemu-integration-plan-v1.0.md) · [渲染后端适配](./docs/rendering-backend-fit-v1.0.md)
- **界面与同步**：[Slint UI 规格 v0.3](./docs/slint-component-spec-v0.3.md) · [端到端加密云同步设计](./docs/sync-design-v1.0.md)

## 开源许可

RetroBox 主程序源码以 **GNU General Public License v3.0 ([LICENSE](./LICENSE))** 发布；各 Libretro 核心、MoltenVK、Temurin JRE 及开源 BIOS 的原始许可与构建溯源见 [platforms/THIRD_PARTY.md](./platforms/THIRD_PARTY.md)。
