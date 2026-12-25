<div align="center">

<img src="crates/retrobox-ui/assets/retrobox-icon.svg" width="108" alt="RetroBox App Icon" />

# RetroBox

**基于 Rust + Slint 构建的跨平台现代复古游戏模拟器**

覆盖 **28 个经典主机 / 掌机 / 街机 / Flash / J2ME 平台（26 枚 Libretro 核心）**<br/>
进程级核心隔离 · 二维最优硬件渲染 · MetalFX / wgpu 超分插帧 · 端到端加密云存档同步

<p>
  <a href="https://github.com/oneincase/RetroBox/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/oneincase/RetroBox/ci.yml?branch=main&style=for-the-badge&logo=githubactions&logoColor=white&label=Desktop%20CI" alt="Desktop CI" /></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/License-GPLv3-3B82F6?style=for-the-badge&logo=gnu&logoColor=white" alt="License GPL-3.0" /></a>
  <a href="#版本与路线图"><img src="https://img.shields.io/badge/Version-v0.3.0-10B981?style=for-the-badge" alt="Version v0.3.0" /></a>
  <a href="#安装与源码构建"><img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20Windows%20%7C%20Linux-1E293B?style=for-the-badge" alt="Platforms" /></a>
  <a href="#仓库结构"><img src="https://img.shields.io/badge/Built%20with-Rust%20%2B%20Slint-FF455E?style=for-the-badge&logo=rust&logoColor=white" alt="Rust + Slint" /></a>
</p>

<p>
  <a href="#界面实机预览">界面预览</a> •
  <a href="#核心特性">核心特性</a> •
  <a href="#支持平台与渲染架构">平台与渲染矩阵</a> •
  <a href="#安装与源码构建">安装与构建</a> •
  <a href="#仓库结构">工程架构</a> •
  <a href="#开源许可与声明">许可声明</a>
</p>

<br/>

<img src="docs/screenshots/home.png" width="92%" alt="RetroBox 首页最近游玩与平台入口" />

<sub><b>RetroBox 首页</b> — 沉浸式「最近游玩」轮播、封面模糊背景光效、一键云同步状态胶囊与 28 平台快捷入口</sub>

</div>

---

## 界面实机预览

> 以下截图均由当前版本的 **RetroBox Slint UI** 直接渲染导出（无边框桌面外壳 · 自适应手柄 / 键盘键帽提示 · 深色客厅视觉体系）。

<table width="100%">
  <tr>
    <td width="50%" align="center" valign="top">
      <img src="docs/screenshots/library.png" width="100%" alt="游戏库多平台筛选与封面网格" /><br/>
      <b>28 平台游戏库与多维检索</b><br/>
      <sub>平台芯片条（LT/RT 切换）· 名称 / 最近 / 平台三态排序 · 缺核心 / BIOS 显式角标</sub>
    </td>
    <td width="50%" align="center" valign="top">
      <img src="docs/screenshots/detail-saves.png" width="100%" alt="游戏详情与多槽位即时存档" /><br/>
      <b>游戏详情与多槽位即时存档</b><br/>
      <sub>手动 1–3 号槽位与自动存档 · 自定义封面 / 暂停截屏设为封面 · 目录直达</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center" valign="top">
      <img src="docs/screenshots/playing-hud.png" width="100%" alt="实机游玩与 PerfHud 性能监控浮层" /><br/>
      <b>实机游玩与四向可移动 <code>PerfHud</code></b><br/>
      <sub>实机 / 插帧双帧率 · 32 柱帧率趋势图 · 内渲染 / 超分分辨率 · 后端与 CPU 占比</sub>
    </td>
    <td width="50%" align="center" valign="top">
      <img src="docs/screenshots/gfx-shaders.png" width="100%" alt="画面增强、着色器与超分插帧配置" /><br/>
      <b>实时画质增强、着色器与插帧管线</b><br/>
      <sub>单游戏 / 平台 / 全局三层配置 · CRT / LCD 着色器 · MetalFX / wgpu 超分与 2× 插帧</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center" valign="top">
      <img src="docs/screenshots/core-options.png" width="100%" alt="790+ 核心高级选项全简体中文界面" /><br/>
      <b>790+ 核心高级选项原生中文化</b><br/>
      <sub>支持 GameCube / PSP / N64 / SNES 等核心原生内倍缩放 · 运行时中英即时切换</sub>
    </td>
    <td width="50%" align="center" valign="top">
      <img src="docs/screenshots/settings-cores-bios.png" width="100%" alt="全平台核心动态库与 BIOS 就绪巡检" /><br/>
      <b>全平台核心动态库与 BIOS 巡检</b><br/>
      <sub>28 平台核心与必需固件状态一览 · 缺失项红色高亮提示 · 一键打开核心目录</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center" valign="top">
      <img src="docs/screenshots/controller-gamepad.png" width="100%" alt="Pro 实体手柄人体工学蓝图映射" /><br/>
      <b>Pro 手柄人体工学蓝图映射</b><br/>
      <sub>全局与 28 分平台独立作用域 · 16 键实时直采互换 · 摇杆死区可视化调节</sub>
    </td>
    <td width="50%" align="center" valign="top">
      <img src="docs/screenshots/controller-keyboard.png" width="100%" alt="65% 机械键盘键帽直绑视图" /><br/>
      <b>65% 机械键盘键帽直绑视图</b><br/>
      <sub>按键动作高亮配色 · 点按键帽直接绑定 · 自动冲突互换与虚拟触控手柄调节</sub>
    </td>
  </tr>
</table>

---

## 核心特性

<table width="100%">
  <tr>
    <td width="50%" valign="top">
      <h3>隔离与稳定性 · 进程级核心沙箱</h3>
      <ul>
        <li><b>全平台核心子进程隔离</b>：macOS、Windows（Named Pipe + <code>CreateFileMappingW</code> 双槽共享内存 + Job Object 进程树回收）与 Linux（Unix Socket + <code>/dev/shm</code> 配额自适应 + <code>setsid</code>）默认启用 <code>--retrobox-core-worker</code> 独立运行核心。</li>
        <li><b>零卡顿异步架构</b>：高分辨率帧零拷贝回传、非阻塞退出与双泳道后台 IO，ROM 扫描、SHA-256 校验与在线封面拉取不阻塞 UI 线程。</li>
        <li><b>大体积光盘懒加载与魔数消歧</b>：针对 PS1 / PS2 / PSP / GC / Saturn / DC / 3DS 光盘镜像流式校验，对共享扩展名（<code>.cue</code> / <code>.iso</code>）按磁盘扇区魔数精准识别平台。</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>渲染与画质 · 二维最优图形管线</h3>
      <ul>
        <li><b>宿主 OS × 目标系统二维适配</b>：按运行时能力探针与平台特性（<code>render_fit.rs</code>）在 <b>Vulkan</b>（MoltenVK / Win32 / Linux Headless）、<b>OpenGL</b>（CGL / WGL / 动态 <code>libEGL.so.1</code>）与多线程软件渲染之间自动择优。</li>
        <li><b>GPU 像素超分与光流插帧</b>：内置基于 <b>MetalFX Spatial / Metal 光流</b>（Apple Silicon）与 <b>wgpu compute / CPU</b>（Win &amp; Linux）的 Scale2x/EPX 像素保真超分、运动插帧（MCFI）与 CRT/LCD 栅格着色器。</li>
        <li><b>全画幅鼠标与触控直点</b>：NDS、3DS、Flash 与 Java J2ME 统一接入 <code>DEVICE_POINTER</code> + <code>DEVICE_MOUSE</code> 双通道全画幅精准点击与悬停追踪。</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>安全与同步 · 端到端加密云存档</h3>
      <ul>
        <li><b>零知识客户端加密</b>：所有云端存档与槽位快照采用 <b>Argon2id + XChaCha20-Poly1305</b> 本地加密后上传，支持 WebDAV 与本地同步目录双向增量同步、冲突三选一与自动备份。</li>
        <li><b>局域网 SPAKE2 密钥配对</b>：通过一次性 6 位配对码（TCP <code>38471</code>）在局域网设备间安全交换同步主密钥，不暴露明文密码。</li>
        <li><b>原生系统钥匙串托管</b>：同步主密钥与 WebDAV 凭据加密保存于 macOS Keychain、Windows Credential Manager 与 Linux Secret Service。</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>桌面体验 · 开箱即用与自更新</h3>
      <ul>
        <li><b>无边框圆角窗口与原生外壳</b>：macOS 左上角悬浮显现红黄绿三大键与 Dock 原生图标；Windows / Linux 持续剥离原生最大化标题栏遮挡并对齐工作区。</li>
        <li><b>26 平台在线封面与内嵌图标</b>：自动对接 No-Intro / Redump / Nintendo Wii U 数据库与 <code>Boxarts → Titles → Snaps</code> 三级封面回退，支持 PS Vita <code>icon0.png</code> 与 Wii U <code>.wua</code>/Loadiine <code>iconTex.tga</code> 内嵌图标直采，以及暂停界面一键截取游戏画面设为封面。</li>
        <li><b>签名应用内自更新与开箱固件</b>：支持 GitHub Releases 双通道（<code>stable</code> / <code>beta</code>）、Ed25519 验签、<code>Range</code> 断点续传与事务性回滚；内置开源 <a href="./platforms/macos/freebios/README.txt"><code>freebios</code></a> 与 <code>jlink</code> 精简 Temurin JRE。</li>
      </ul>
    </td>
  </tr>
</table>

---

## 支持平台与渲染架构

RetroBox 放弃粗糙的全局单一渲染队列，改用 **「宿主 OS × 目标系统」二维最优适配矩阵**（设计细节见 [`docs/rendering-backend-fit-v1.0.md`](./docs/rendering-backend-fit-v1.0.md)）：

- **16 枚 2D / 经典 / PS1 / Java 核心**（NES、SNES、GB/GBA、MD/SMS/GG/CD/32X、PCE、PC-FX、Saturn、Atari 2600、WonderSwan、NGP、街机、PS1 `PCSX-ReARMed`、J2ME）：默认采用像素时序最精准的 CPU 软渲染，配合显示端 **MetalFX / wgpu** 完成超分、锐化与插帧。
- **NDS（`melonDS`）**：默认启用多线程软件渲染（`Threaded Software`），内置 clean-room 开源 [`freebios`](./platforms/macos/freebios/README.txt)；Windows / Linux 支持通过 `RETROBOX_NDS_BACKEND=opengl` 按需切换 OpenGL。
- **8 枚 3D / 硬件渲染核心**（N64、PSP、3DS、PS2、GameCube、Dreamcast、PS Vita、Flash）：启动前经真实 Vulkan Compute / OpenGL Core 版本探针检验，自动避开不兼容组合（如 macOS OpenGL `4.1` 封顶时跳过需 `4.2+` 的 PCSX2/Citra OpenGL 后端，并向独立工作进程注入 sidecar `libMoltenVK.dylib`）。
- **Wii U（`cemu_libretro` / `parallel-gx2`）**：Windows / Linux 遵循 `Vulkan -> OpenGL 4.5 -> 4.1`；**macOS 15+ 默认使用原生 headless Metal 渲染器 + 4 槽位跨进程 `'BGRA'` `IOSurface` 零拷贝管线**（`cemu_gpu_api = Metal`，直连 MetalFX 超分 / 光流插帧与 `CGLTexImageIOSurface2D`，支持 `RETROBOX_WIIU_BACKEND=vulkan` 回退至 MoltenVK，独立核心存档按平台隔离于 `core-saves/<platform>/`）。

### 平台家族概览（共 28 平台 · 26 枚核心）

| 平台家族 | 覆盖平台 | 代表核心 | 关键能力亮点 |
|---|---|---|---|
| **任天堂（9）** | NES/FDS · SNES · GB/GBC · GBA · N64 · NDS · GameCube · 3DS · Wii U | `fceumm` · `snes9x` · `gambatte` · `mgba` · `mupen64plus_next` · `melonds` · `dolphin` · `citra` · `cemu` | N64 `ParaLLEl-RDP` / `GLideN64`；GC/Wii U 内倍；Wii U macOS 15+ 原生 Metal `IOSurface` 零拷贝 & GamePad 切屏；NDS/3DS 触控与开源固件 |
| **索尼（4）** | PS1 · PS2 · PSP · PS Vita | `pcsx_rearmed` · `pcsx2` · `ppsspp` · `vita3k` | PS1 DUPE 静态帧修复；PS2 `Vulkan`/`paraLLEl-GS`；PSP 最高 10× 4K；PS Vita 双模拟摇杆、前/后触控与 `.vpk`/NoNpDrm `\0PSF` 解析 |
| **世嘉 & 复古（12）** | MD · SMS · GG · Sega CD · 32X · Saturn · Dreamcast · PCE/CD · PC-FX · Atari 2600 · WonderSwan · NGP | `genesis_plus_gx` · `picodrive` · `mednafen_*` · `parallel_dc` · `stella2014` | DC 原生 Vulkan/GL 渲染；多碟（`.m3u`/`.cue`）运行时热切盘；Sega CD/Saturn/PC-FX BIOS 巡检 |
| **街机 & 平台虚拟（3）** | Arcade · Flash · Java J2ME | `fbneo` / `mame2003_plus` · `ruffle` · `freej2me` | FBNeo NeoGeo 麻将 DIP 修复补丁；Ruffle Vulkan wgpu 异步 Navigator；FreeJ2ME 集成 `jlink` JRE |

<details>
<summary><b>展开查看完整 28 平台 × 26 枚核心支持矩阵（含扩展名与固件要求）</b></summary>

<br/>

| 类别 | 平台 | 默认核心 | 扩展名 | 备注 / 固件需求 |
|---|---|---|---|---|
| **任天堂** | NES / FDS | `fceumm` | `.nes`, `.fds`, `.unf` | 可选 `disksys.rom` |
| | SNES / SFC | `snes9x` | `.smc`, `.sfc`, `.swc` | 限非商业用途分发 |
| | GB / GBC | `gambatte` | `.gb`, `.gbc` | — |
| | GBA | `mgba` | `.gba` | 可选 `gba_bios.bin` |
| | N64 | `mupen64plus_next` | `.n64`, `.v64`, `.z64`, `.u1` | 支持 `ParaLLEl-RDP` / `GLideN64` / `Angrylion` 与 1×–8× 内倍 |
| | NDS | `melonds` | `.nds`, `.ids` | 内置开源 [`freebios`](./platforms/macos/freebios/README.txt)，支持多线程渲染与触控 |
| | GameCube | `dolphin` | `.iso`, `.gcm`, `.rvz`, `.gcz` | 磁盘魔数消歧；支持 EFB 缩放（需 Vulkan / GL 3.3+） |
| | 3DS（实验性） | `citra` | `.3ds`, `.cci`, `.cxi` | Vulkan 加速 + 全画幅触控；需用户自备实机系统密钥/字体 |
| | Wii U | `cemu`（兼容 `parallel_gx2`） | `.wua`, `.wux`, `.wud`, `.iso`, `.rpx`, `.elf` | macOS 15+ 原生 Metal `IOSurface` 零拷贝（Win/Linux Vulkan/GL4.5）；加密镜像需 `*.key`/`Cemu/keys.txt` |
| **索尼** | PS1 | `pcsx_rearmed` | `.cue`, `.chd`, `.img`, `.mdf`, `.zip` | 支持 HLE，可选 `scph*.bin` |
| | PS2 | `pcsx2` | `.iso`, `.cue`, `.chd` | 支持 `Vulkan` / `paraLLEl-GS` / `OpenGL` / `SW`；需自备 `pcsx2/bios` |
| | PSP | `ppsspp` | `.iso`, `.cso`, `.pbp`, `.elf` | 支持 `Vulkan` / `OpenGL` / `SW` 与 AF/MSAA；附带 `PPSSPP/assets` |
| | PS Vita | `vita3k` | `.vpk`, `.pkg`, `.zip`, `eboot.bin` | 支持 Vulkan/MoltenVK、真双摇杆与前/后触控；需 `vita3k/firmware.pup` + `preinst.pup` |
| **世嘉 & 复古** | MD / SMS / GG / Sega CD | `genesis_plus_gx` | `.md`, `.bin`, `.gen`, `.sms`, `.gg`, `.cue` | Sega CD 需 `bios_CD_*.bin` |
| | Sega 32X | `picodrive` | `.32x` | 限非商业用途分发 |
| | Sega Saturn | `mednafen_saturn` | `.cue`, `.chd`, `.ccd`, `.m3u` | 需自备 `sega_101.bin` 等 |
| | Dreamcast | `parallel_dc` | `.gdi`, `.cdi`, `.lst`, `.chd` | 需 `dc/dc_boot.bin` + `dc_flash.bin`（Vulkan / GL 3.3+） |
| | PC Engine / CD | `mednafen_pce` | `.pce`, `.cue`, `.chd` | PCE CD 需系统卡固件 |
| | PC-FX | `mednafen_pcfx` | `.cue`, `.chd`, `.toc` | 需自备 `pcfx.rom` |
| | Atari 2600 | `stella2014` | `.a26`, `.mvc` | — |
| | WonderSwan / Color | `mednafen_wswan` | `.ws`, `.wsc`, `.pc2` | — |
| | Neo Geo Pocket / Color | `mednafen_ngp` | `.ngp`, `.ngc`, `.ngpc` | — |
| **街机 & 虚拟** | Arcade | `fbneo` / `mame2003_plus` | `.zip`, `.7z` | FBNeo 含 NeoGeo 麻将 DIP 越界补丁 |
| | Flash | `ruffle` | `.swf`, `.spl` | 含 wgpu Vulkan、异步 Navigator 与鼠标交互支持 |
| | Java J2ME | `freej2me` | `.jar` | 含 JDK9+ / 中文路径 / 精简 JRE 集成与触屏/鼠标双模 |

完整核心说明、平台消歧规则与第三方许可证清单请参阅 [`platforms/THIRD_PARTY.md`](./platforms/THIRD_PARTY.md) 与 [`prototype/CORES.md`](./prototype/CORES.md)。

</details>

---

## 安装与源码构建

### 1. 直接安装预编译发布包

前往 [GitHub Releases](https://github.com/oneincase/RetroBox/releases) 下载对应桌面平台发行包（附 `.sha256` 校验与 Ed25519 签名清单 `release-v1.json`）：

| 目标系统 | 架构 | 发行包格式 | 数据目录位置 |
|---|---|---|---|
| **macOS** | Apple Silicon (`arm64`) | `RetroBox-<ver>-macos-arm64.dmg` / `.app.zip` | `~/Library/Application Support/RetroBox/` |
| **Windows** | `x86_64` | `RetroBox-<ver>-windows-x86_64-setup.exe` / `portable.zip` | `%LOCALAPPDATA%\RetroBox\`（便携版同级 `data/`） |
| **Linux** | `x86_64` | `RetroBox-<ver>-linux-x86_64.AppImage` / `.tar.gz` | `$XDG_DATA_HOME/RetroBox/`（解压运行 `./RetroBox.AppDir/AppRun`） |

### 2. 从源码构建与运行测试

前置要求：Rust `stable`、JDK 21（含 `jlink`，用于构建 FreeJ2ME 精简运行时）、`ant`（编译 `freej2me-lr.jar`）。

<details>
<summary><b>macOS (Apple Silicon arm64) 构建与打包步骤</b></summary>

```bash
brew install molten-vk ant cmake ninja
BUILD_VITA3K=1 BUILD_CEMU=1 bash prototype/scripts/build-cores-macos.sh   # 装配全 26 枚核心、MoltenVK 与精简 JRE
cargo test --locked --workspace
bash prototype/scripts/test-macos.sh          # 构建并校验 target/RetroBox.app
```

</details>

<details>
<summary><b>Windows (x86_64 MSVC) 构建与打包步骤</b></summary>

在 VS Developer PowerShell（含 MSVC `rc.exe` / `dumpbin.exe`、vcpkg 与 MSYS2 MinGW64）中执行：

```powershell
./prototype/scripts/build-cores-windows.ps1 -FetchBuildbot -BuildVita3k -BuildCemu
cargo test --locked --workspace
./prototype/scripts/package-windows.ps1 -Version 0.3.0
```

</details>

<details>
<summary><b>Linux (x86_64) 构建与打包步骤</b></summary>

Ubuntu 22.04+ / Debian 系（最低基线 `GLIBC 2.35`，需 GCC 12 与 Clang 20/LLD 编译 Cemu/Vita3K）安装系统开发库与运行时依赖后构建：

```bash
sudo apt-get update && sudo apt-get install -y \
  pkg-config libudev-dev libasound2-dev libfontconfig1-dev \
  libegl1-mesa-dev libegl-dev libgl-dev mesa-vulkan-drivers libdbus-1-dev \
  fonts-noto-cjk ant binutils unzip curl libxcursor1 libxrandr2 libxi6 libxkbcommon-x11-0 \
  ninja-build lld g++-12 gcc-12

FETCH_BUILDBOT=1 BUILD_VITA3K=1 BUILD_CEMU=1 bash prototype/scripts/build-cores-linux.sh
cargo test --locked --workspace
bash prototype/scripts/package-linux.sh
```

</details>

#### 核心 ABI 探针与流水线验证

```bash
# 28 平台 / 26 枚核心动态加载与 Libretro ABI 导出校验
cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored --nocapture

# 本地 Markdown 文档相对链接校验
python3 prototype/scripts/check-docs.py
```

> 日常 `push` / PR 仅触发轻量级 Rust `-D warnings` 检查、全工作区单测与文档链接 lint（[`.github/workflows/ci.yml`](./.github/workflows/ci.yml)）；三端全核心拉取编译与打包冒烟由手动工作流 **RetroBox Cores & Bundle CI**（`gh workflow run cores-ci.yml`）按需执行。

---

## 仓库结构

```text
RetroBox/
├── crates/
│   ├── retrobox-domain/     # 领域模型：28 平台档案、ROM 魔数校验与消歧、存档元数据
│   ├── retrobox-library/    # 游戏库扫描、流式 SHA-256、内嵌封面提取与元数据队列
│   ├── retrobox-save/       # 即时存档管理：槽位策略（手动 0–2 / 自动 99）与兼容性校验
│   ├── retrobox-sync/       # 端到端加密云存档同步（WebDAV / 本地）与 SPAKE2 配对
│   ├── retrobox-platform/   # 平台适配：全平台核心/BIOS 巡检、路径定位与系统钥匙串
│   ├── retrobox-video/      # Vulkan ABI/前端、CGL/WGL/EGL 无头后端、MetalFX/wgpu 增强
│   ├── retrobox-emulator/   # Libretro ABI、二维渲染后端适配、独立子进程 worker 与双语选项
│   ├── retrobox-ui/         # Slint 界面定义、页面/浮层组件与矢量应用图标
│   └── retrobox-app/        # 桌面入口、组合根（AppContext）、自更新引擎与集成测试
├── platforms/               # macOS / Windows / Linux / Android 清单资源与开源 freebios
├── prototype/scripts/       # 三端核心构建、自定义补丁、App/DMG/AppDir/NSIS 打包与校验脚本
├── .github/workflows/       # 轻量 Push CI（ci.yml）、手动多端核心构建（cores-ci.yml）与签名发布（release.yml）
└── docs/                    # 架构设计、渲染规范、开发规划、状态追踪与界面截图（screenshots/）
```

---

## 版本与路线图

- **v0.3.0（当前 · 桌面 28 平台扩展与 Mac Metal Zero-Copy）**：桌面最低基线锁定 **macOS 15+ (`arm64`) / Linux Ubuntu 22.04+ (`GLIBC <= 2.35`) / Windows 10+ (`x86_64`)**；接入 **PS Vita（`vita3k_libretro`）** 与 **Wii U（`cemu_libretro` / `parallel-gx2`，macOS 15+ 默认原生 Metal + 4 槽位 `'BGRA'` `IOSurface` 跨进程零拷贝，支持 MoltenVK 回退）**，补齐真双模拟摇杆/4 端口透传、按平台隔离存档 `core-saves/<platform>/`、`.vpk`/`icon0.png` 与 `.wua`/`iconTex.tga` 内嵌封面提取与中文化核心选项；原移动端计划继续延后至 **v0.4+**。
- **v0.2.0（里程碑 · 桌面三端 GA 收口）**：完成 26 平台 / 24 枚核心内核隔离、二维最优图形渲染、无边框桌面外壳、签名自更新与 GitHub Actions CI；历史与最新验收记录见 [`docs/kickoff-status-v1.0.md`](./docs/kickoff-status-v1.0.md)。
- **v0.4+（规划延后 · 移动端适配）**：推进 **Android** 与 **iOS**（支持双通道与侧载 JIT）适配，历史规划保留于 [`docs/platform-adaptation-plan-v0.2.md`](./docs/platform-adaptation-plan-v0.2.md)。

<details>
<summary><b>核心设计与规划文档索引</b></summary>

- [`docs/platform-adaptation-plan-v0.3.md`](./docs/platform-adaptation-plan-v0.3.md) · [`docs/v0.3-psv-cemu-integration-plan-v1.0.md`](./docs/v0.3-psv-cemu-integration-plan-v1.0.md) — v0.3 桌面 PSV / Wii U（Cemu Mac Metal）接入规划与移动端延后口径
- [`docs/kickoff-status-v1.0.md`](./docs/kickoff-status-v1.0.md) — 项目唯一实时进展与实测验收状态文档
- [`docs/rendering-backend-fit-v1.0.md`](./docs/rendering-backend-fit-v1.0.md) — 宿主 OS × 目标系统二维渲染后端适配规范与核心准入清单
- [`docs/slint-component-spec-v0.3.md`](./docs/slint-component-spec-v0.3.md) — 无边框桌面外壳、Slint 页面组件与交互契约
- [`docs/sync-design-v1.0.md`](./docs/sync-design-v1.0.md) — 端到端加密云存档同步与 SPAKE2 局域网配对协议设计
- [`docs/final-development-plan-v1.0.md`](./docs/final-development-plan-v1.0.md) · [`docs/final-development-backlog-v1.0.md`](./docs/final-development-backlog-v1.0.md) — 总体开发计划与 Backlog
- [`prototype/README.md`](./prototype/README.md) · [`prototype/CORES.md`](./prototype/CORES.md) — 26 核心接入细节与补丁说明

</details>

---

## 开源许可与声明

- 本项目源码以 **[GPL-3.0](./LICENSE)** 协议开源，项目本身坚持非商业开源定位。
- 应用本体不包含任何游戏 ROM 或商业机密 BIOS 文件；随附 [`freebios`](./platforms/macos/freebios/README.txt) 为 clean-room 开源 NDS 引导固件（BSD-2-Clause）。用户需自行确保所用游戏 ROM 及特定机种商业 BIOS 具备合法授权。
- 第三方 Libretro 核心动态库与开源运行库遵循各自原始许可证（见 [`platforms/THIRD_PARTY.md`](./platforms/THIRD_PARTY.md)）；其中 `Snes9x`、`Genesis Plus GX`、`FBNeo`、`MAME 2003-Plus`、`PicoDrive` 等核心限非商业用途分发，不得用于商业发行。
