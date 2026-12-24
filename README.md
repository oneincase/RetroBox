# RetroBox

[![Desktop CI](https://github.com/oneincase/RetroBox/actions/workflows/ci.yml/badge.svg)](https://github.com/oneincase/RetroBox/actions/workflows/ci.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPLv3-blue.svg)](./LICENSE)
[![Version](https://img.shields.io/badge/version-v0.2.0-emerald.svg)](#版本与路线图)
[![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-slate.svg)](#安装与构建)

基于 **Rust + Slint** 构建的跨平台现代复古游戏模拟器，覆盖 **26 个经典主机、掌机、街机、Flash 与 J2ME 平台（24 枚 Libretro 核心）**，提供进程级核心隔离、跨平台硬件渲染、端到端加密云存档同步与签名自动更新。

---

## 核心特性

- **26 平台一体化集成**：内置标准化的 Libretro 核心解析与组装链路（macOS arm64 / Windows x86_64 / Linux x86_64），大体积光盘镜像（PS1 / PS2 / PSP / GameCube / Saturn / Dreamcast / 3DS 等）按需流式 SHA-256 校验与懒加载，支持共享光盘扩展名（`.cue` / `.iso`）磁盘魔数精确消歧。
- **全平台核心进程级隔离与防卡死**：macOS、Windows（Named Pipe + `CreateFileMappingW` 双槽共享内存 + Job Object 进程树回收）与 Linux（Unix Socket + `/dev/shm` 配额自适应 + `setsid`）默认开启 `--retrobox-core-worker` 独立子进程运行核心，支持非阻塞退卡、崩溃隔离与高分辨率帧零拷贝回传；退出确认与后台双泳道 IO 不阻塞游戏库浏览。
- **跨平台渲染与画质增强管线**：
  - 原生接入 **Vulkan**（macOS MoltenVK / Windows Win32 Surface / Linux Headless Surface，多 GPU 自动优先独显）与无头 **OpenGL**（CGL / WGL / 动态 `libEGL.so.1`）；Windows 缺乏现代 WGL 驱动时自动回退 Slint `software` 渲染器。
  - 提供基于 **wgpu compute / MetalFX / CPU** 的像素边缘超分（Scale2x/EPX 保真）、运动插帧（MCFI）、CRT/LCD 栅格着色器与半透明可移动四角 `PerfHud`（含 32 柱帧率趋势图、内渲染/输出分辨率与温控提示）。
  - 全平台 **790+ 核心高级选项简体中文化**，运行时支持中英即时切换。
- **端到端加密存档同步与安全存储**：支持本地文件夹与 WebDAV 双向同步、冲突保留与自动备份、Argon2id + XChaCha20-Poly1305 客户端加密、局域网 SPAKE2 配对码（TCP 38471），并将同步密钥与元数据凭据保存于各平台系统钥匙串（macOS Keychain / Windows Credential Manager / Linux Secret Service）。
- **桌面端应用内自更新**：接入 GitHub Releases（`stable` / `beta` 双通道）、Ed25519 规范清单验签、HTTP `Range` 断点续传、SHA-256 校验与事务性回滚（保留用户 `data/` 存档与配置）。
- **开箱即用的开源固件与 JRE**：随包附带 clean-room 开源 NDS 固件 [`freebios`](./platforms/macos/freebios/README.txt)，并为 FreeJ2ME 内置 `jlink` 精简版 Eclipse Temurin JRE。

---

## 支持平台与核心矩阵

| 类别 | 平台 | 默认核心 | 扩展名 | 备注 / 固件需求 |
|---|---|---|---|---|
| **任天堂** | NES / FDS | `fceumm` | `.nes`, `.fds`, `.unf` | 可选 `disksys.rom` |
| | SNES / SFC | `snes9x` | `.smc`, `.sfc`, `.swc` | 非商业许可 |
| | GB / GBC | `gambatte` | `.gb`, `.gbc` | — |
| | GBA | `mgba` | `.gba` | 可选 `gba_bios.bin` |
| | N64 | `mupen64plus_next` | `.n64`, `.v64`, `.z64`, `.u1` | 支持内部分辨率 1×–8× |
| | NDS | `melonds` | `.nds`, `.ids` | 内置开源 [`freebios`](./platforms/macos/freebios/README.txt) |
| | GameCube | `dolphin` | `.iso`, `.gcm`, `.rvz`, `.gcz` | 磁盘魔数消歧；支持 EFB 缩放 |
| | 3DS（实验性） | `citra` | `.3ds`, `.cci`, `.cxi` | 需用户自备实机系统密钥/字体 |
| **索尼** | PS1 | `pcsx_rearmed` | `.cue`, `.chd`, `.img`, `.mdf`, `.zip` | 支持 HLE，可选 `scph*.bin` |
| | PS2 | `pcsx2` | `.iso`, `.cue`, `.chd` | 需自备标准 dump `pcsx2/bios` |
| | PSP | `ppsspp` | `.iso`, `.cso`, `.pbp`, `.elf` | 随包或用户提供 `PPSSPP/assets` |
| **世嘉 & 复古** | MD / SMS / GG / Sega CD | `genesis_plus_gx` | `.md`, `.bin`, `.gen`, `.sms`, `.gg`, `.cue` | Sega CD 需 `bios_CD_*.bin` |
| | Sega 32X | `picodrive` | `.32x` | 非商业许可 |
| | Sega Saturn | `mednafen_saturn` | `.cue`, `.chd`, `.ccd`, `.m3u` | 需自备 `sega_101.bin` 等 |
| | Dreamcast | `parallel_dc` | `.gdi`, `.cdi`, `.lst`, `.chd` | 需 `dc/dc_boot.bin` + `dc_flash.bin` |
| | PC Engine / CD | `mednafen_pce` | `.pce`, `.cue`, `.chd` | PCE CD 需系统卡固件 |
| | PC-FX | `mednafen_pcfx` | `.cue`, `.chd`, `.toc` | 需自备 `pcfx.rom` |
| | Atari 2600 | `stella2014` | `.a26`, `.mvc` | — |
| | WonderSwan / Color | `mednafen_wswan` | `.ws`, `.wsc`, `.pc2` | — |
| | Neo Geo Pocket / Color | `mednafen_ngp` | `.ngp`, `.ngc`, `.ngpc` | — |
| **街机 & 平台虚拟** | Arcade | `fbneo` / `mame2003_plus` | `.zip`, `.7z` | FBNeo 含 NeoGeo 麻将 DIP 越界补丁 |
| | Flash | `ruffle` | `.swf`, `.spl` | 含 wgpu Vulkan & 异步 Navigator 补丁 |
| | Java J2ME | `freej2me` | `.jar` | 含 JDK9+ / 中文路径 / 精简 JRE 集成 |

完整核心说明、平台消歧规则与第三方许可证清单请参阅 [`platforms/THIRD_PARTY.md`](./platforms/THIRD_PARTY.md) 与 [`prototype/CORES.md`](./prototype/CORES.md)。

---

## 安装与构建

### 1. 直接安装预编译发布包

前往 [GitHub Releases](https://github.com/oneincase/RetroBox/releases) 下载对应桌面平台发行包（含 `.sha256` 校验与 Ed25519 签名清单 `release-v1.json`）：

- **macOS（Apple Silicon `arm64`）**：`RetroBox-<ver>-macos-arm64.dmg` / `.app.zip`
- **Windows（`x86_64`）**：`RetroBox-<ver>-windows-x86_64-setup.exe`（NSIS 安装器）或 `portable.zip`（含 `portable.txt`，数据与存档保存在同级 `data/`）
- **Linux（`x86_64`）**：`RetroBox-<ver>-linux-x86_64.AppImage` 或 `.tar.gz`（解压执行 `./RetroBox.AppDir/AppRun`）

### 2. 从源码构建与运行测试

前置要求：Rust `stable`、JDK 21（含 `jlink`，用于构建 FreeJ2ME 精简运行时）、`ant`（编译 `freej2me-lr.jar`）。

#### macOS (`arm64`)

```bash
brew install molten-vk ant
bash prototype/scripts/build-cores-macos.sh   # 获取/编译全 24 枚核心、MoltenVK 与精简 JRE（或 build-cores.sh 全量源码编）
cargo test --workspace
bash prototype/scripts/test-macos.sh          # 构建并校验 target/RetroBox.app
```

#### Windows (`x86_64` MSVC)

在 VS Developer PowerShell（含 MSVC `rc.exe` / `dumpbin.exe` 与 MSYS2 MinGW64）中执行：

```powershell
./prototype/scripts/build-cores-windows.ps1 -FetchBuildbot
cargo test --workspace
./prototype/scripts/package-windows.ps1 -Version 0.2.0
```

#### Linux (`x86_64`)

Ubuntu 24.04 / Debian 系安装系统开发库与运行时依赖后构建：

```bash
sudo apt-get update && sudo apt-get install -y \
  pkg-config libudev-dev libasound2-dev libfontconfig1-dev \
  libegl1-mesa-dev libgl-dev mesa-vulkan-drivers libdbus-1-dev \
  fonts-noto-cjk ant binutils unzip curl libxcursor1 libxrandr2 libxi6 libxkbcommon-x11-0

FETCH_BUILDBOT=1 bash prototype/scripts/build-cores-linux.sh
cargo test --workspace
bash prototype/scripts/package-linux.sh
```

#### 核心 ABI 连通性验证

各端组装好 24 枚核心后，可运行全 26 平台核心加载与 Libretro ABI 导出检查：

```bash
cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored --nocapture
```

日常 `push` / PR 仅触发轻量级 Rust 编译、单测与文档检查（[`.github/workflows/ci.yml`](./.github/workflows/ci.yml)）；如需在 GitHub Actions 上全量拉取/编译多平台核心并做打包冒烟，请在 Actions 中手动触发 **RetroBox Cores & Bundle CI**（`gh workflow run cores-ci.yml`）。

---

## 仓库结构

```text
├── crates/
│   ├── retrobox-domain/     # 领域模型：26 平台档案、ROM 魔数校验/消歧、存档元数据
│   ├── retrobox-library/    # 游戏库扫描、流式 SHA-256、内嵌封面提取与元数据队列
│   ├── retrobox-save/       # 即时存档管理：槽位策略（手动 0-2 / 自动 99）与兼容性校验
│   ├── retrobox-sync/       # 端到端加密云存档同步（WebDAV / 本地）与 SPAKE2 配对
│   ├── retrobox-platform/   # 平台适配：全平台 BIOS 巡检、核心定位与系统安全存储
│   ├── retrobox-video/      # Vulkan ABI/前端、CGL/WGL/EGL 无头后端、wgpu/MetalFX 增强
│   ├── retrobox-emulator/   # Libretro ABI、独立子进程 worker、SHM/Pipe IPC、选项中文化
│   ├── retrobox-ui/         # Slint 界面定义、页面/浮层组件与矢量应用图标
│   └── retrobox-app/        # 桌面入口、组合根（AppContext）、自更新引擎与集成测试
├── platforms/               # macOS / Windows / Linux / Android 资源、清单与开源 freebios
├── prototype/scripts/       # 三端核心构建、自定义补丁、App/DMG/AppDir/NSIS 打包与 CI 脚本
├── .github/workflows/       # 轻量 Push CI（ci.yml）、手动多端核心构建测试（cores-ci.yml）与签名发布（release.yml）
└── docs/                    # 架构设计、开发规划、进度状态与 UI/Vulkan 验收文档
```

---

## 版本与路线图

- **v0.2.0（当前，桌面三端 GA 收口）**：完成 macOS `arm64` / Windows `x86_64` / Linux `x86_64` 全平台内核隔离、图形渲染、桌面外壳、签名更新与 GitHub Actions 三端 CI；当前进展见 [`docs/kickoff-status-v1.0.md`](./docs/kickoff-status-v1.0.md)。
- **v0.3（规划中，移动端）**：推进 **Android** 与 **iOS**（支持双通道 / 侧载 JIT）适配，规划详见 [`docs/platform-adaptation-plan-v0.2.md`](./docs/platform-adaptation-plan-v0.2.md)。

更多开发文档请参阅 [`docs/`](./docs/) 目录（如 [`docs/final-development-plan-v1.0.md`](./docs/final-development-plan-v1.0.md)、[`docs/final-development-backlog-v1.0.md`](./docs/final-development-backlog-v1.0.md) 与 [`prototype/README.md`](./prototype/README.md)）。

---

## 开源许可与法律声明

- 本项目源码以 **[GPL-3.0](./LICENSE)** 协议开源，项目本身坚持非商业开源定位。
- 应用本体不包含任何游戏 ROM 或商业机密 BIOS 文件；随附 [`freebios`](./platforms/macos/freebios/README.txt) 为 clean-room 开源 NDS 引导固件（BSD-2-Clause）。用户需自行确保所用游戏 ROM 及特定机种商业 BIOS 具备合法授权。
- 第三方 Libretro 核心动态库与开源运行库遵循各自原始许可证（见 [`platforms/THIRD_PARTY.md`](./platforms/THIRD_PARTY.md)）；其中 `Snes9x`、`Genesis Plus GX`、`FBNeo`、`MAME 2003-Plus`、`PicoDrive` 等核心限非商业用途分发，不得用于商业发行。
