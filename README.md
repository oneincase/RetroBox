<div align="center">

<a href="https://oneincase.github.io/RetroBox/"><img src="crates/retrobox-ui/assets/retrobox-icon.svg" alt="进入 RetroBox 官网" width="84" height="84" /></a>

# RetroBox

[![进入 RetroBox 官网](https://img.shields.io/badge/RetroBox-进入官网%20↗-ff855c?style=for-the-badge)](https://oneincase.github.io/RetroBox/) [![下载 RC2](https://img.shields.io/badge/下载-0.3.1%20RC2-75dfcc?style=for-the-badge)](https://oneincase.github.io/RetroBox/#download)

**Rust + Slint 跨平台复古游戏模拟器 · 0.3.1 RC2（桌面三端 + Android ARM64 全量核心公测）**

独立核心进程隔离 · 硬件渲染 / 120Hz 插帧与色彩管理 · 局域网双人联机 · 端到端加密云同步 · 28 平台 / 26 核心全端覆盖

[![Desktop CI](https://github.com/oneincase/RetroBox/actions/workflows/ci.yml/badge.svg)](https://github.com/oneincase/RetroBox/actions/workflows/ci.yml)
[![Cores CI](https://github.com/oneincase/RetroBoxCore/actions/workflows/cores-ci.yml/badge.svg)](https://github.com/oneincase/RetroBoxCore/actions/workflows/cores-ci.yml)
[![Android CI](https://github.com/oneincase/RetroBox/actions/workflows/android.yml/badge.svg)](https://github.com/oneincase/RetroBox/actions/workflows/android.yml)
[![Release](https://github.com/oneincase/RetroBox/actions/workflows/release.yml/badge.svg)](https://github.com/oneincase/RetroBox/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL%203.0-blue.svg)](./LICENSE)

[交互式界面预览](https://oneincase.github.io/RetroBox/#preview) · [下载安装](#下载安装) · [核心特性](#核心特性) · [支持平台](#支持平台28-平台--26-核心) · [快速开始](#快速开始) · [CI/CD 与核心复用](#cicd-与核心复用) · [文档索引](#仓库结构与文档索引)

<br/>

<a href="https://oneincase.github.io/RetroBox/"><img src="docs/screenshots/home.png" alt="RetroBox 首页 · 点击进入官网" width="86%" /></a>

</div>

---

## 下载安装

**[0.3.1-rc.2 发布说明](https://github.com/oneincase/RetroBox/releases/tag/beta-latest)** · Beta 频道公测候选版（含全 7 产物、[Ed25519 签名更新清单 `release-v1.json`](https://github.com/oneincase/RetroBox/releases/download/beta-latest/release-v1.json) 与公开核心归档 [`RetroBoxCore 2026.12.30-rc.1`](https://github.com/oneincase/RetroBoxCore/releases/tag/cores-v2026.12.30-rc.1)）。每个平台任选一个安装包；升级前请在游戏内保存进度，退出 RetroBox 并备份重要存档。

| 系统 | 推荐下载 | 其他格式 / 说明 |
|---|---|---|
| macOS · Apple Silicon | [DMG](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.2-macos-arm64.dmg) | [应用 ZIP](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.2-macos-arm64.app.zip) |
| Windows · x86_64 | [安装版 EXE](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.2-windows-x86_64-setup.exe) | [便携版 ZIP](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.2-windows-x86_64-portable.zip) |
| Linux · x86_64 | [AppImage](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.2-linux-x86_64.AppImage) | [tar.gz](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.2-linux-x86_64.tar.gz) |
| Android · ARM64 | [官方签名 APK（versionCode 13）](https://github.com/oneincase/RetroBox/releases/download/beta-latest/RetroBox-0.3.1-rc.2-android-arm64.apk) | [Actions 工作流构建](https://github.com/oneincase/RetroBox/actions/workflows/android.yml) · [本地构建指南](./platforms/android/README.md) |

- **macOS**　打开 DMG，将 RetroBox 拖入“应用程序”。仅支持 Apple Silicon（M 系列芯片）。当前包为本机私签（`adhoc`，未含 Apple Developer ID 公证）；若系统拦截，请在“系统设置 → 隐私与安全性”允许运行，或执行 `xattr -dr com.apple.quarantine`。
- **Windows**　支持安装版 EXE 与便携版 ZIP；便携版请完整解压到可写目录并运行 `RetroBox.exe`，升级时保留 `data` 和 `portable.txt`。
- **Linux**　为 AppImage 添加执行权限后运行。若无法挂载，解压 `tar.gz` 并运行 `RetroBox.AppDir/AppRun`（本轮通过 CI 构建与核心溯源校验，物理机交互验收跳过）。
- **Android**　随 `0.3.1-rc.2` 首次公开发布全 **26 核心 / 28 平台**官方签名 APK（`com.retrobox`、`versionCode 13`，发行证书 SHA-256：`5557c8b4f3c10bd99ac20d7011e0c16cb1e91b611cd8b192e196d858e0fad4c8`）。同证书正式包可直接覆盖升级保档；旧测试证书构建包不可直接覆盖，需保留存档或单独安装。

**桌面端从 `0.3.1-rc.1` 升级请手动迁移。** `0.3.1-rc.2` 起将签名清单的 `min_updater_version` 设为 `0.3.1-rc.2`，旧版 `0.3.1-rc.1` 会拒绝自动原地更新。请先退出程序并独立备份完整数据目录，下载 `0.3.1-rc.2` 到独立目录后按 [`docs/rc1-migration-v1.0.md`](./docs/rc1-migration-v1.0.md) 恢复原数据，确认读档正常后再清理旧版；Linux `tar.gz` 请勿用 RC1 原地更新，新版更新器仅支持独立的 `RetroBox.AppDir`，回退可核对 `.retrobox-rollback-*/previous` 目录。

首次使用时，在游戏库添加游戏目录（Android 支持文件与目录批量扫描导入，含 Wii U NUS / Loadiine 与 PS Vita 标题目录），并在核心设置中检查 BIOS。安装包不含商业游戏、商业 BIOS 或密钥。PS Vita 固件位于 BIOS 目录下 `vita3k/firmware.pup`、`vita3k/preinst.pup` 与可选 `vita3k/font.pup`；PS2 BIOS 置于 `pcsx2/bios/`，Wii U 光盘密钥置于 `Cemu/keys.txt`。

### 近期主线更新重点（Desktop + Android）

- **Android ARM64 全量追平 28 平台 / 26 核心并完成真机验收**：在原 21 核心基础上新增构建与适配 **PS2（`PCSX2`）**、**Wii U（`Cemu`）**、**PS Vita（`Vita3K`）**、**Flash（`Ruffle`）** 与 **Java J2ME（`FreeJ2ME`，独立 `:j2me` 服务进程）**，补齐 PS2 `VK_KHR_push_descriptor` → `GLES >= 3.1` → `SW` 协商、Vita3K 字体兼容补丁、Ruffle Bionic TLS 安全卸载及默认横屏锁定；已在 **小米 15（Android 17 / Adreno 830）** 完成推送 ROM/BIOS 后全 5 新增核心（含 PS2 硬件 Vulkan 60 FPS、`slot=99` 自动续档、Wii U `切屏·GamePad`）与 `am instrument OK (15 tests)` 实机闭环。
- **桌面端渲染、色彩、插帧与音频加固**：接入 macOS Core Graphics / Windows WCS 显示器 `33³` 3D LUT SDR 校色及饱和度/对比度/伽马调节；升级 3 级金字塔 **Metal Flow 120Hz** 高刷插帧节律与静止 HUD 保护；新增 Wii U 图形包按游戏树形分类配置、3DS 出厂上下双屏与全平台无滤镜默认配置、桌面库/封面批量清理，以及 Ruffle 浮点限幅、PPSSPP 突跳平滑、Citra 突发缓冲与 Vita3K 纹理哈希校验。
- **0.3.1 RC2 公测发行、四端 7 产物签名清单与主页「最近游玩」修复**：公开发布 [`RetroBoxCore 2026.12.30-rc.1`](https://github.com/oneincase/RetroBoxCore/releases/tag/cores-v2026.12.30-rc.1) 四端全量 26 核心归档，完成 `0.3.1-rc.2`（`beta-latest`）桌面六包 + Android 正式签名 APK 全 7 产物 Ed25519 签名清单、`min_updater_version = 0.3.1-rc.2` 与 Unix 原子交换文件锁瞬态重试加固；桌面与 Android 主页统一通过 `retrobox-domain::recent` 将「最近游玩」限制在 20 条并按同游戏最新记录去重；延续顶栏第 3 项 **`联机`** 主页签、局域网房间自动发现/建房、`Camera2`/相册离线扫码及 Mac ↔ 小米 15 无线锁步对战闭环。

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
| **macOS (Apple Silicon arm64)** | `.app` + `.dmg`（Metal / Vulkan via MoltenVK + 内置 JRE） | `0.3.1-rc.2` 本机私签发布包（未公证）已公开，已完成[部分核心十分钟实测](./docs/core-performance-soak-v1.0.md) |
| **Windows (x86_64)** | 便携 `.zip` + NSIS `.exe`（D3D11 / Vulkan + 内置 JRE） | CI 与打包发布已通过，CrossOver 完成便携阶段、26 核心 ABI 与 7 核心读档实测；物理机 NSIS 与原生 FreeJ2ME 待补验 |
| **Linux (x86_64)** | `.tar.gz` + `.AppImage`（OpenGL / Vulkan + 内置 JRE） | CI 编译、`GLIBC <= 2.35` 与包体发布通过，本轮按计划跳过物理机实测 |
| **Android (ARM64 arm64-v8a)** | 签名 APK + AAB（OpenGL ES 3.2 / Vulkan + `:j2me` 隔离服务） | **`0.3.1-rc.2`（`versionCode 13`）正式签名 APK 已随 Release 公开发布**；全 26 核心 / 28 平台已在 `RetroBoxA0` 与 **小米 15（Adreno 830）** 完成实机验证与 `10 -> 11` 同签名保档升级，物理 `16 KiB` 页真机回归待补齐（[Android 指南](./platforms/android/README.md)） |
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

### 复用核心包与本地运行

[RetroBoxCore](https://github.com/oneincase/RetroBoxCore) 负责构建和维护核心。本仓发布流程按[版本锁](prototype/scripts/core-release-v1.json)取包，核验 SHA-256、核心仓提交、来源和许可。缺包、缺少草稿读取权限或校验失败都会中止。离线复用方式见[核心接入](prototype/CORES.md)。

```bash
# 1. Apple Silicon 示例，使用全新目录。开发时也可指向同级核心仓。
export RETROBOX_CORE_DIR="$PWD/target/RetroBoxCore"
python3 prototype/scripts/core_release.py macos "$RETROBOX_CORE_DIR/dist/macos"

# 2. 编译并启动开发版桌面应用
cargo run --locked -p retrobox-app

# 3. 运行工作区测试、28 平台核心 ABI/加载探针、文档校验与统一发布前验收
RUSTFLAGS="-D warnings" cargo test --locked --workspace -- --test-threads=1
cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored --nocapture
python3 prototype/scripts/check-docs.py
python3 prototype/scripts/pre_release_accept.py --mode quick --with-remote

# 4. Android ARM64 全 26 核心与 APK 构建（需 ANDROID_HOME / NDK 30 / cargo-ndk）
# bash prototype/scripts/build-cores-android.sh all
# prototype/scripts/build-android.sh --setup
```

---

## CI/CD 与核心复用

仓库将**轻量日常检查**与**重型三端核心编译**彻底隔离，避免普通分支提交误触长时间编译，同时保证打标签或复跑时高效复用已编译的核心产物：

| 工作流 | 触发方式 | 职责与核心复用策略 |
|---|---|---|
| [`.github/workflows/ci.yml`](./.github/workflows/ci.yml) | `push (main)` / `pull_request` / 手动 | Rust `-D warnings` 静态检查、全工作区单元测试（含 `retrobox-ui` 测试）、5 项 Python 门禁测试与 Shell / YAML / Markdown 断链校验；**不编译核心**。 |
| [`.github/workflows/cores-ci.yml`](./.github/workflows/cores-ci.yml) | 由 `release.yml` 调用 | Windows、Linux 复用锁定核心包并核对成品。macOS 在本机打包。 |
| [`.github/workflows/android.yml`](./.github/workflows/android.yml) | 手动（`debug` / `release`） | 编齐 Android ARM64 全 26 枚 `.so`、`freej2me-android.dex` 与完整 APK/AAB，校验 `0x4000` 对齐、ABI 符号与许可归档。 |
| [`.github/workflows/release.yml`](./.github/workflows/release.yml) | **`v*.*.*` 标签** / 手动 | 校验四端核心锁、版本、频道和签名密钥，核对程序内置版本与公钥，签名并复验覆盖桌面六包 + Android APK 的七项清单。Beta / RC 发布至 `beta-latest`，正式版还需同提交 Desktop CI 通过，只创建待验收草稿。[发布步骤](./docs/desktop-release-readiness-v1.0.md) |
| [`.github/workflows/pages.yml`](./.github/workflows/pages.yml) | 手动选择 `main` | 将官网页面、样式、脚本及截图部署到 [GitHub Pages](https://oneincase.github.io/RetroBox/)。 |

---

## 仓库结构与文档索引

```text
RetroBox/ (与同级 RetroBoxCore/ 配合维护全 26 枚 Libretro 核心)
├── crates/retrobox-{app,ui,domain,emulator,library,platform,save,sync,video}/
├── platforms/{macos,windows,linux,android}/   # 打包清单、开源 freebios 与本地回退核心目录
├── prototype/scripts/                         # 优先委托 ../RetroBoxCore/scripts/，缺失时本地回退
├── .github/workflows/{ci,cores-ci,release,pages}.yml
└── docs/                                      # 架构、状态、规格与开发计划文档
```

- **进度与规范**：[项目分析与改进建议](./docs/project-analysis-and-recommendations-v1.0.md) · [开工状态](./docs/kickoff-status-v1.0.md) · [最终开发计划](./docs/final-development-plan-v1.0.md) · [开发任务 Backlog](./docs/final-development-backlog-v1.0.md)
- **平台与核心**：[核心说明](./prototype/CORES.md) · [Android 指南](./platforms/android/README.md) · [第三方组件许可](./platforms/THIRD_PARTY.md) · [v0.3 平台适配](./docs/platform-adaptation-plan-v0.3.md) · [PSV / Cemu 接入](./docs/v0.3-psv-cemu-integration-plan-v1.0.md) · [渲染后端适配](./docs/rendering-backend-fit-v1.0.md)
- **界面与同步**：[Slint UI 规格 v0.4](./docs/slint-component-spec-v0.4.md) · [Slint UI 规格 v0.3](./docs/slint-component-spec-v0.3.md) · [端到端加密云同步设计](./docs/sync-design-v1.0.md)

## 开源许可

RetroBox 主程序源码以 **GNU General Public License v3.0 ([LICENSE](./LICENSE))** 发布；各 Libretro 核心、MoltenVK、Temurin JRE 及开源 BIOS 的原始许可与构建溯源见 [platforms/THIRD_PARTY.md](./platforms/THIRD_PARTY.md)。
