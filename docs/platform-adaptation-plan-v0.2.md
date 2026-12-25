# RetroBox 多平台适配计划：v0.2 桌面全平台内置核心与 v0.3 移动端规划

> **文档定位**：本文档承接 [`final-development-plan-v1.0.md`](./final-development-plan-v1.0.md)、[`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md)、[`vulkan-moltenvk-frontend-plan-v1.0.md`](./vulkan-moltenvk-frontend-plan-v1.0.md) 与 [`video-enhancement-abstraction-plan-v1.0.md`](./video-enhancement-abstraction-plan-v1.0.md)，制定 **v0.2（Windows + Linux 桌面端全量适配且全部核心内置）** 的实施蓝图，并将 **v0.3（iOS + Android 移动端适配）** 作为下一版本规划。
>
> **审计声明**：本文档为纯工程规划文档，不包含已完成能力声明。各阶段实现与真机验收通过后，方按 [AGENTS.md](../AGENTS.md) 规范写入 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md) 与 [`final-development-backlog-v1.0.md`](./final-development-backlog-v1.0.md)。

---

## 1. 版本定位与规划总纲

### 1.1 版本演进边界

当前工作区所有 crate（`crates/*/Cargo.toml`）声明包版本为 `0.1.0`，macOS 产物清单 [`Info.plist`](../platforms/macos/Info.plist) 为 `0.1.1`，内部开发切片在 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md) 迭代至 `v0.5.106`。按产品发布口径划分为三个版本阶段：

| 版本 | 目标定位 | 目标平台 | 核心分发策略 | 主要交付物 |
|---|---|---|---|---|
| **v0.1（当前基线）** | macOS 桌面单端成型 | macOS（Apple Silicon `arm64`） | `platforms/macos/` 预编译 24 枚核心动态库打包入 `RetroBox.app/Contents/Resources/` | `RetroBox.app` / DMG，26 平台档案与全平台子进程隔离、`PerfHud`、中文化核心选项、MetalFX 画质增强 |
| **v0.2（本计划重点）** | **桌面三端齐备、全核内置与自更新** | **Windows（`x86_64`）+ Linux（`x86_64`）+ macOS（`arm64`）**（Win/Linux ARM 架构延后补齐） | **全部 26 平台 / 24 枚核心及必需运行时资产（`freebios`、`PPSSPP/assets`、`freej2me-lr.jar` + 内置精简 `jlink` JRE、补丁版 `citra` / `ruffle`）随包全量内置** | Windows `x86_64` 便携 `.zip` + NSIS 安装包；Linux `x86_64` `AppImage` + `.tar.gz`；**基于 GitHub Releases 的三端软件内版本更新（验签/下载/热替换/回滚）**；三端 CI 流水线 |
| **v0.3（下一版本）** | **移动端务实适配版本** | **iOS（`arm64`，双通道：`App Store` + `侧载 JIT`）+ Android（`arm64-v8a`，可选 `armeabi-v7a`）** | **按移动端真实算力/沙箱/JIT 约束分档内置（不强求与 PC 26 平台 1:1 一致）**：Android 分批/AAB 按需包；iOS 签名 Embedded `.framework` 分 `App Store 合规` 与 `侧载 JIT` 双通道矩阵 | Android APK/AAB（承接 `platforms/android/`）；iOS IPA（App Store 合规包 + 侧载 JIT 包）；移动端触控/生命周期/热控/商店合规闭环 |

### 1.2 不可突破的既有红线

1. **UI 线程纪律（[AGENTS.md](../AGENTS.md)）**：Slint UI 线程禁止同步磁盘批量 IO、网络请求、核心阻塞调用、GPU 等待或无限线程生成；跨端适配的新增接口（IPC 通信、GL/Vulkan 上下文、密钥读取、解压资产播种）一律跑在后台线程或工作进程中。
2. **安全与非商业边界**：应用主体保持 GPL-3.0 与非商业定位；ROM 与商业/需授权 BIOS（如 PS1/PS2/Saturn/Dreamcast/PC-FX/Sega CD/3DS 实机固件）**严禁入库或随包分发**；随包内嵌全部核心时，必须严格遵守各核心许可证（含 Snes9x / Genesis Plus GX / FBNeo / MAME 2003-Plus / PicoDrive 的非商业分发条款及 GPL source offer）。

---

## 2. 现有代码跨平台审计（v0.1 仓内实测缺口）

基于当前仓内源码实测，桌面端在向 Windows 和 Linux 迁移时，存在以下 **9 类结构性阻塞点**：

| 序号 | 所属模块与位置 | 当前 v0.1（macOS）实现现状 | Windows / Linux 直接阻塞点 |
|---|---|---|---|
| **G1** | [`profiles.rs`](../crates/retrobox-domain/src/platform/profiles.rs) | 26 个 `PlatformProfile` 的 `default_core_file` 硬编码为 `*_libretro.dylib` | Windows 需 `.dll`、Linux 需 `.so`；直接查找必定全部 `core dylib not found` |
| **G2** | [`resolve.rs`](../crates/retrobox-domain/src/platform/resolve.rs)、[`cores.rs`](../crates/retrobox-platform/src/cores.rs)、[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) | 包内搜索仅查 `exe/../../Resources/`；`dev_core_dir()` 在两处重复硬编码 `../../platforms/macos` | Windows/Linux 安装与便携目录没有 `Contents/Resources/` 结构；开发期需要分平台核心目录 |
| **G3** | [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) | `--retrobox-core-worker` 全部基于 `#[cfg(unix)]`（`UnixStream::pair`、`shm_open`、`setsid`、`dup2`、`_exit`、`killpg`）；`#[cfg(not(unix))]` 直接关闭隔离并报 `Unsupported` | **Windows 失去核心隔离**，Flycast 换游戏崩溃、Citra/PCSX2/JVM 异常会直接拖垮主进程；Linux 需确认 `/dev/shm` 小容量（如 64MB 容器）下回退稳定性 |
| **G4** | [`app_context.rs`](../crates/retrobox-app/src/app_context.rs) | `default_data_dir()` 仅处理 `target_os = "macos"`（`~/Library/Application Support/RetroBox`），其余 OS 退回 `current_dir()/.retrobox-data` | 安装到 `C:\Program Files\` 或 `/usr/bin` 只读目录时，启动建库/写入配置文件会**直接 panic**；Windows `canonicalize()` 产生的 `\\?\` UNC 前缀也会使 C 核心打开 ROM 失败 |
| **G5** | [`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) | 全文强绑定 macOS `OpenGL.framework` 与 `CGLChoosePixelFormat` / `CGLCreateContext` | **Windows 与 Linux 无法编译或运行任何 OpenGL 核心**（N64 `mupen64plus_next`、3DS GL 路径等） |
| **G6** | [`vulkan_platform/mod.rs`](../crates/retrobox-video/src/vulkan_platform/mod.rs)、[`instance.rs`](../crates/retrobox-video/src/vulkan_frontend/instance.rs)、[`device.rs`](../crates/retrobox-video/src/vulkan_frontend/device.rs)、[`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) | `vulkan_platform` 仅实现 `macos.rs`；`three_ds_vulkan_from_env` 与 PPSSPP 自动探测仅在 `target_os = "macos"` 默认走 Vulkan | 缺少 Windows（多卡选卡、MoltenVK 排除）与 Linux（Mesa/NVK/Lavapipe 识别、Surface 扩展）专用模块；非 macOS 下 3DS/PSP 硬件策略需重新对齐 |
| **G7** | [`retrobox-emulator/build.rs`](../crates/retrobox-emulator/build.rs) | 直接调用 `Command::new("cc")` / `"c++"` / `"ar"`，硬编码 `-std=c++17` 与 `#[cfg(target_os = "macos")] println!("cargo:rustc-link-lib=dylib=c++")` | Windows MSVC 环境无 `cc`/`ar` 工具链会直接编译失败；Linux 需正确链接 `libstdc++` 并处理 C++ 异常跨 FFI 边界 |
| **G8** | [`retrobox-platform/Cargo.toml`](../crates/retrobox-platform/Cargo.toml)、[`credentials.rs`](../crates/retrobox-platform/src/credentials.rs)、[`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) | `keyring = "3"` 仅在 `macos` 启用 `apple-native`；`bindings.rs` 硬编码 `if !cfg!(target_os = "macos") { ui.set_pairing_status("storage"); return; }` | Windows/Linux 无法保存 WebDAV/同步/元数据密钥，局域网配对直接被拦截拒绝 |
| **G9** | [`macos_shell.rs`](../crates/retrobox-app/src/macos_shell.rs)、[`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)、[`app.slint`](../crates/retrobox-ui/ui/app.slint)、[`theme.slint`](../crates/retrobox-ui/ui/theme.slint)、[`about_overlay.slint`](../crates/retrobox-ui/ui/pages/about_overlay.slint) | 窗口拖拽全局光标依赖 `CoreGraphics::CGEventGetLocation`；无边框窗口仅左上角有悬停 `MacTrafficLights`；未指定跨平台 CJK 字体；`AboutOverlay` 写死 `platforms/macos/THIRD_PARTY.md`；Linux `rfd` 默认拉取 `gtk3` | Windows/Linux 窗口拖拽不跟手、缺少符合本地习惯的右上角控制按钮、无合成器 Linux 下透明圆角窗体出现黑边、精简 Linux 缺中文字体显示方框 |

---

## 3. v0.2“全部核心内置”专项构建与资产打包方案

v0.2 要求**全部 26 个平台对应的 24 枚核心动态库（SMS/GG/Sega CD 复用 `genesis_plus_gx_libretro`；街机含主力 FBNeo + 备选 MAME 2003-Plus 共 24 枚）及必需内嵌运行时随安装包开箱即用**。不能再像 v0.1 那样依赖用户自备核心或手动把运行资源放进 BIOS 目录。

### 3.1 26 平台 / 24 核心全量内置矩阵

> 说明：SMS / Game Gear / Sega CD 与 Mega Drive 共用 `genesis_plus_gx_libretro`；街机同时内置 `fbneo_libretro`（主力，支持 zip/7z）与 `mame2003_plus_libretro`（老 romset 备选，zip-only）。

| 平台 ID | 显示名 | 核心文件名（去后缀 stem） | 上游仓库 | 许可证 | Windows 构建链与关键依赖 | Linux 构建链与关键依赖 | 额外内置运行时要求 |
|---|---|---|---|---|---|---|---|
| `nes` | NES | `fceumm_libretro` | `libretro-fceumm` | GPL-2.0 | MinGW64 `make`（`-static`） | `make`（C） | 无 |
| `nds` | NDS | `melonds_libretro` | `libretro-melonds` | GPL-3.0 | MinGW64 / CMake（`-static`） | `make` / CMake | **内置 `freebios/`（`bios7.bin`/`bios9.bin`）自动播种** |
| `gb` | GB / GBC | `gambatte_libretro` | `libretro/Gambatte-libretro` | GPL-2.0 | MinGW64 `make -f Makefile.libretro` | `make -f Makefile.libretro` | 无 |
| `gba` | GBA | `mgba_libretro` | `libretro/mgba` | MPL-2.0 | CMake + Ninja（MSVC 或 MinGW64） | CMake + Ninja | 无 |
| `snes` | SNES | `snes9x_libretro` | `libretro/snes9x` | Snes9x 非商业 | MinGW64 `make -C libretro` | `make -C libretro` | 随附非商业许可说明 |
| `megadrive`/`sms`/`gg`/`segacd` | MD/SMS/GG/CD | `genesis_plus_gx_libretro` | `libretro/Genesis-Plus-GX` | 自定义非商业 | MinGW64 `make -f Makefile.libretro` | `make -f Makefile.libretro` | Sega CD 商业游戏仍需用户自备 CD BIOS |
| `pce` | PCE | `mednafen_pce_libretro` | `libretro/beetle-pce-libretro` | GPL-2.0 | MinGW64 `make` | `make`（注意 zlib 补丁幂等） | 无 |
| `arcade` | ARCADE | `fbneo_libretro` | `libretro/FBNeo` | FBNeo 非商业 | MinGW64 `make -C src/burner/libretro` | `make -C src/burner/libretro` | **保留 [`fbneo-neomahjong-dip-offset.patch`](../prototype/scripts/fbneo-neomahjong-dip-offset.patch)** |
| `arcade`（备选） | ARCADE | `mame2003_plus_libretro` | `libretro/mame2003-plus-libretro` | MAME 2003-Plus 非商业 | MinGW64 `make` | `make` | 随附非商业许可说明 |
| `ps1` | PS1 | `pcsx_rearmed_libretro` | `libretro/pcsx_rearmed` | GPL-3.0 | MinGW64 `make -f Makefile.libretro` | `make -f Makefile.libretro` | HLE 可无 BIOS 启动，可选用户 `scph*.bin` |
| `psp` | PSP | `ppsspp_libretro` | `libretro/ppsspp` | GPL-2.0+ | CMake + MSVC/Ninja（预编译 ffmpeg submodule） | CMake + Ninja | **必须随包内置 `PPSSPP/assets` 并自动播种（见 §3.2）** |
| `3ds` | 3DS | `citra_libretro` | `libretro/citra`（pinned `ffd1281b`） | GPL-2.0 | CMake + MSVC/Ninja + 跨平台化补丁 | CMake + Ninja + 跨平台化补丁 | **必须完成跨平台补丁拆分与 GPL source offer（见 §3.2）** |
| `atari2600` | 2600 | `stella2014_libretro` | `libretro/stella2014-libretro` | GPL-2.0 | MinGW64 `make` | `make` | 无 |
| `wonderswan` | WS | `mednafen_wswan_libretro` | `libretro/beetle-wswan-libretro` | GPL-2.0 | MinGW64 `make` | `make` | 无 |
| `ngp` | NGP | `mednafen_ngp_libretro` | `libretro/beetle-ngp-libretro` | GPL-2.0 | MinGW64 `make` | `make` | 无 |
| `pcfx` | PC-FX | `mednafen_pcfx_libretro` | `libretro/beetle-pcfx-libretro` | GPL-2.0 | MinGW64 `make` | `make` | 需用户自备 `pcfx.rom` |
| `32x` | 32X | `picodrive_libretro` | `libretro/picodrive` | PicoDrive 非商业 | MinGW64 `make -f Makefile.libretro` | `make -f Makefile.libretro` | 随附非商业许可说明 |
| `saturn` | SATURN | `mednafen_saturn_libretro` | `libretro/beetle-saturn-libretro` | GPL-2.0 | MinGW64 `make` | `make` | 需用户自备 Saturn BIOS |
| `dreamcast` | DC | `parallel_dc_libretro` | `libretro/parallel-dc` | GPL-2.0 | MinGW64 `make`（x86_64/arm 区分） | `make` | 需用户自备 `dc/dc_boot.bin` + `dc_flash.bin` |
| `n64` | N64 | `mupen64plus_next_libretro` | `libretro/mupen64plus-libretro-nx` | GPL-2.0 | MinGW64 `make`（需 GLideN64 补丁） | `make` | 依赖 `gl_frontend`（WGL / EGL） |
| `gc` | GC | `dolphin_libretro` | `libretro/dolphin` | GPL-2.0+ | CMake + MSVC/Ninja | CMake + Ninja | Vulkan / OpenGL 后端验证 |
| `ps2` | PS2 | `pcsx2_libretro` | `libretro/pcsx2` | GPL-3.0 | CMake + MSVC/Ninja | CMake + Ninja | 需用户自备标准 romdir 格式 PS2 BIOS |
| `flash` | FLASH | `ruffle_libretro` | `JesseTG/ruffle_libretro` | MIT / Apache-2.0 | `cargo build --release`（MSVC） | `cargo build --release` | **应用 `wgpu-core-vulkan` 与 `navigator` 补丁，跳过 Mach-O 对齐脚本** |
| `java` | JAVA | `freej2me_libretro` | `hex007/freej2me` | GPL-3.0 + ASM | MinGW64 `make` + `ant`（JDK 11） | `make` + `ant`（JDK 11） | **必须修复 `_WIN32` 参数偏移 Bug，并内置 `freej2me-lr.jar` + 精简 `jlink` JRE（见 §3.2）** |

### 3.2 五大特殊内置核心的专项改造

1. **`freej2me_libretro`（J2ME）—— 修复 Windows 致命参数错位并内置 Jar + 精简 JRE**
   - **现状隐患**：[`freej2me-hide-dock.patch`](../prototype/scripts/freej2me-hide-dock.patch) 在 `params[]` 的 `-jar` 前无条件插入了 `"-Dapple.awt.UIElement=true"`。原上游代码在 `#elif _WIN32` 分支使用 `javaOpen(params[2], params)` 硬编码索引 `2` 去取 `outPath`，插入后 `params[2]` 变成 `"-jar"` 而非 jar 路径，会导致 **Windows 版 FreeJ2ME 直接启动失败**。
   - **改造方案**：
     - 将 `-Dapple.awt.UIElement=true` 改为仅在 `#ifdef __APPLE__` 下插入，同时保留 [`freej2me-jdk9-compat.patch`](../prototype/scripts/freej2me-jdk9-compat.patch) 的中文路径 UTF-8 还原和 `MIDletLoader` 补丁，将 `freej2me-macos.patch` 中通用 POSIX 修复与 macOS 专用部分分离。
     - **全内置实现（已确认内置精简 JRE）**：构建时用 JDK 11 `ant` 产出 `freej2me-lr.jar`，并用 Adoptium/Temurin `jlink`（扫描 `jdeps` 后仅保留 `java.base,java.desktop,java.logging` 等最小必需模块 + `--strip-debug --no-man-pages --no-header-files --compress=zip-6`，约 35–45 MB）分别为 Windows `x86_64` 与 Linux `x86_64` 裁出预置 JRE 目录 `freej2me-jre/`。
     - **零弹框与直接路径启动**：补丁调整 `freej2me_libretro.c`，使其优先直调 `<system>/freej2me_system/jre/bin/java[.exe]`（Windows 需传 `CREATE_NO_WINDOW` 或改用 `javaw.exe` 防止弹出黑色控制台窗口），免去首次启动现场解压 `jre.tar.gz` 的耗时与双倍磁盘占用；`seed_bundled_bios()` 在启动时自动同步 `freej2me-lr.jar` 与内置精简 JRE（Linux 同步校验 `+x` 可执行权限），实现 J2ME 零外部依赖开箱即玩。

2. **`ppsspp_libretro`（PSP）—— 随包内置开源 `assets/` 消除首次启动拒载**
   - [`bios.rs`](../crates/retrobox-platform/src/bios.rs) 将 `PPSSPP/assets` 标记为必需项（包含核心自带字体与 UI 资源，缺失时核心直接拒载游戏）。
   - v0.2 构建脚本从 `cores-src/ppsspp/assets/` 提取必需资源随安装包放入 `resources/bios/PPSSPP/assets/`，并在 `seed_bundled_bios()` 中同步写入用户 BIOS 目录（不覆盖用户自定义版本），确保 PSP 真正做到开箱即玩。

3. **`citra_libretro`（3DS）—— 补丁集跨平台化与双渲染路径选择**
   - 现有 [`build-citra-vulkan.sh`](../prototype/scripts/build-citra-vulkan.sh) 的 8 个补丁中，`queue` / `validation` / `savestate` / `devicelost` / `d16rg8` / `swshaders` / `reload3ds` 是渲染与状态层通用修复；仅 [`citra-libretro-macos-vulkan.patch`](../prototype/scripts/citra-libretro-macos-vulkan.patch) 的 `vk_platform.cpp` 含有 `/opt/homebrew/.../libMoltenVK.dylib` 硬编码。
   - **改造方案**：将 `vk_platform.cpp` 查找改为 `#ifdef _WIN32` 加载 `vulkan-1.dll`、`#ifdef __linux__` 加载 `libvulkan.so.1`、`#ifdef __APPLE__` 保留 MoltenVK 路径；在 [`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) 中按桌面平台评估：若显卡支持 Vulkan 1.1+ 则默认 `citra_graphics_api = Vulkan`（复用 headless swapchain + `citra_use_hw_shader_cache = disabled` 防卡顿方案），Windows/Linux 无 Vulkan 驱动时允许 `RETROBOX_3DS_BACKEND=opengl` 走桌面 OpenGL 4.3+ Core Profile（通过新版 `gl_frontend`）。
   - **合规标注**：由于上游 libretro 2024 年下架 Citra，v0.2 随包内置该补丁版核心必须在随包 `THIRD_PARTY.md` / `source-offer` 中标明精确 fork commit `ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3`、全部补丁文件及源码获取方式。

4. **`ruffle_libretro`（Flash）—— 跨平台 `wgpu 0.16` 适配**
   - Windows/Linux 继续使用 [`ruffle-libretro-wgpu-core-vulkan.patch`](../prototype/scripts/ruffle-libretro-wgpu-core-vulkan.patch) 与 [`ruffle-libretro-navigator.patch`](../prototype/scripts/ruffle-libretro-navigator.patch)，跳过 `fix-macho-string-align.py`。
   - 确认 Windows 上 Ruffle 的 `wgpu 0.16` 通过 Vulkan negotiation v2 正常取帧（而非落入与前端共享冲突的 DX12 后端）；Linux 上验证 Vulkan 驱动与软回退。

5. **`melonds_libretro`（NDS）—— `freebios` 跨平台共享源**
   - 将 [`platforms/macos/freebios/`](../platforms/macos/freebios/) 提升（或链接/迁移）到跨平台共享位置 `platforms/common/freebios/`，保留现有测试锚点或同步更新 [`cores.rs`](../crates/retrobox-platform/src/cores.rs) 的开发期检查测试。

### 3.3 动态库自包含与二进制清洁门禁

- **Windows（MSVC + MinGW64 混编防缺 DLL）**：
  - 所有 MinGW64 Makefile 核心统一追加链接标志 `-static -static-libgcc -static-libstdc++`（或对确需动态依赖的核心显式运行 `objdump -p` 校验只允许依赖 Windows 系统自带 DLL：`KERNEL32.dll`、`USER32.dll`、`GDI32.dll`、`OPENGL32.dll`、`SHELL32.dll`、`WS2_32.dll`、`ADVAPI32.dll`、`OLE32.dll`、`WINMM.dll`、`msvcrt.dll`/`ucrtbase.dll`）。
  - 禁止核心隐式依赖用户机器上缺失的 `libwinpthread-1.dll`、`libstdc++-6.dll`、`zlib1.dll`。
- **Linux（低 GLIBC 基线与驱动解耦）**：
  - 统一在 **Ubuntu 22.04 LTS（GLIBC 2.35）** 或更低 `manylinux` 基线环境编译全部 25 个 `.so` 核心与 `retrobox` 主程序，保证兼容 Debian 12+、Ubuntu 22.04/24.04、Fedora 39+、Arch、SteamOS 3.x。
  - 打包校验脚本逐个执行 `ldd` 审计：静态编入 `zlib` / `zstd` / `libpng` 等第三方静态库，**严禁将宿主机的 `libGL.so.1`、`libvulkan.so.1`、`libEGL.so.1`、`libc.so.6`、`libstdc++.so.6`（过高版本符号）打入 AppImage 覆盖系统驱动**。

---

## 4. v0.2 Windows 与 Linux 工程适配分步设计

### 4.1 阶段 1：核心解析、路径抽象与数据目录跨平台化

涉及 crate：`retrobox-domain`、`retrobox-platform`、`retrobox-emulator`、`retrobox-app`。

1. **去 `.dylib` 硬编码（`PlatformProfile`）**：
   - 将 [`profiles.rs`](../crates/retrobox-domain/src/platform/profiles.rs) 中的 `default_core_file: "fceumm_libretro.dylib"` 拆分为无扩展名基准字段 `default_core_stem: "fceumm_libretro"`（并保留或提供 `pub fn default_core_filename(&self) -> String` 利用 `std::env::consts::DLL_SUFFIX` 自动生成 `.dll` / `.so` / `.dylib`）。
   - 同步清理 [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs)、[`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs)、[`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) 中错误提示文本的 `citra_libretro.dylib` 硬编码。
2. **统一包内核心与资产查找顺序（[`resolve.rs`](../crates/retrobox-domain/src/platform/resolve.rs)）**：
   - 扩展 `resolve_core_path_in` 与 `seed_bundled_bios` 的目录探测链（按优先级）：
     1. 环境变量 `RETROBOX_<P>_CORE`
     2. 便携/Windows/同目录布局：`<exe_dir>/cores/<core_file>` 与 `<exe_dir>/<core_file>`
     3. macOS Bundle 布局：`<exe_dir>/../Resources/<core_file>`
     4. Linux FHS / AppImage 布局：`<exe_dir>/../lib/retrobox/cores/<core_file>`
     5. 开发工作区目录：`platforms/<os>-<arch>/`（v0.2 锁定 `platforms/windows-x86_64/`、`platforms/linux-x86_64/`、`platforms/macos/`）
   - 收敛 `dev_core_dir()`：消除 [`cores.rs`](../crates/retrobox-platform/src/cores.rs) 与 [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) 的双份定义，统一由 `retrobox-platform::cores` 提供按 `cfg!(target_os)` 分发的开发目录锚点。
3. **跨平台应用数据目录与 Windows UNC 路径剥离（[`app_context.rs`](../crates/retrobox-app/src/app_context.rs) / [`prefs.rs`](../crates/retrobox-app/src/prefs.rs)）**：
   - `default_data_dir()` 实现标准系统目录映射：
     - **Portable 覆盖**：若 `<exe_dir>/portable.txt` 存在，直接使用 `<exe_dir>/data`（便于 Windows U 盘免安装便携用户）。
     - **macOS**：`~/Library/Application Support/RetroBox`
     - **Windows**：读取 `LOCALAPPDATA`（回退 `APPDATA` / `USERPROFILE`）→ `%LOCALAPPDATA%\RetroBox`
     - **Linux**：读取 `XDG_DATA_HOME`（回退 `$HOME/.local/share`）→ `$XDG_DATA_HOME/retrobox`
   - **Windows `\\?\` UNC 路径规范化**：`prefs.rs`、`catalog.rs` 与核心路径解析在 Windows 调用 `canonicalize()` 后必须剥离 `\\?\` 前缀（普通盘符还原为 `C:\...`），防止 Libretro C 核心（Flycast / PCSX-ReARMed / FBNeo / FreeJ2ME / Citra）及 `explorer.exe` 拒绝处理 verbatim 路径；同时验证 BIOS 目录含空格或非 ASCII 中文路径时 VFS 与系统目录传递正确（参考 [`CORES.md`](../prototype/CORES.md) 对 Flycast 空格路径缺陷的记录，必要时为 `parallel-dc` 补充目录符号链接/短路径兼容）。
4. **重写 [`retrobox-emulator/build.rs`](../crates/retrobox-emulator/build.rs)**：
   - 引入标准 `cc` build-dependency 统一编译 `src/log_shim.c` 与 `src/run_guard.cpp`（`.cpp(true)` 自动适配 MSVC `/EHsc`、Linux `g++`/`clang++` + `libstdc++`、macOS `clang++` + `libc++`）。
   - 在 Windows 验证 SEH vs C++ 异常守卫：当 MSVC 主程序调用 MinGW64 编译的 C++ 核心（或 Citra MSVC 编译核心）时，分别实测 `retrobox_run_guarded` 的 `try { run(); } catch (...)` 捕获效果；若遇到 MinGW DWARF/SEH 跨 DLL 边界无法捕获的极端情况，因已启用全核心子进程隔离，worker 崩退将触发父进程 `worker_lost` 哨兵并提示保档回退列表，实现双重兜底。

### 4.2 阶段 2：Windows & Linux 独立核心子进程隔离（[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）

v0.5.106 已证明全核心子进程隔离对稳定性至关重要。v0.2 **严禁让 Windows 退回同进程运行**，必须为 Windows 与 Linux 提供对等的隔离通道：

1. **抽象内部 `TransportChannel` 与 `SharedFrameRing`**：
   - 将 `core_process.rs` 的 IPC 与共享内存从裸 `OwnedFd` / `UnixStream` 解耦为平台内部模块：
     - **`ipc_unix.rs`（macOS + Linux）**：保留 `UnixStream::pair()` + `ENV_IPC_FD=3` + `ENV_SHM_FD=4` + `shm_open`（立即 `shm_unlink`）+ `setsid()` + `kill(-pgid, SIGKILL)` + `_exit`。
       - **Linux 专项加固**：在容器/轻量桌面环境 `/dev/shm` 默认配额仅 `64 MiB` 时，双槽位 `72 MiB`（`2 × 36 MiB`）的 `ftruncate` 会触发 `ENOSPC`/`SIGBUS`！因此 Linux 需先探测 `/dev/shm` 可用容量（或按 `SHM_SLOT_BYTES` 仅触碰实际页，甚至失败自动回退为 `16 MiB` 槽位或 `UnixStream` 内联帧传递），并增补单元测试覆盖。
     - **`ipc_win.rs`（Windows）**：
       - **IPC 控制/帧信道**：父进程创建随机唯一命名管道 `\\.\pipe\retrobox-ipc-<pid>-<seq>`（双向字节流模式 + `FILE_FLAG_OVERLAPPED` 模拟有界 `read_timeout` / `write_timeout` + 异步关闭打断阻塞 `CancelIoEx` / `DisconnectNamedPipe`），通过环境变量 `RETROBOX_IPC_PIPE` 传给子进程，确保核心/JVM（`fd 0/1/2`）完全不与协议混淆。
       - **共享内存零拷贝**：父进程调用 `CreateFileMappingW(INVALID_HANDLE_VALUE, ..., SEC_COMMIT, 0, SHM_TOTAL_BYTES, sh_name)` + `MapViewOfFile`，通过 `RETROBOX_SHM_NAME` 传给子进程由 `OpenFileMappingW` 映射（同样支持按槽位触发失败回退内联管道传输）。
       - **进程树级联回收与防僵尸（替代 `setsid` + `killpg`）**：父进程创建 Windows Job Object（`CreateJobObjectW`）并设置 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`，创建子进程后立即 `AssignProcessToJobObject`。`Remote::shutdown_async` 触发管道取消并交由 `retrobox-worker-reaper` 在 120ms 后执行 `TerminateJobObject` + `CloseHandle`，确保连同 FreeJ2ME 派生的 `java.exe` 子进程树一并瞬时清零；子进程侧监控父进程句柄（`DuplicateHandle` 继承父进程 handle 并后台 `WaitForSingleObject(parent_handle, INFINITE)`），父进程崩溃即刻退出。
       - **快速退出绕过析构（替代 `_exit`）**：`exit_worker(status)` 在 Windows 调用 `TerminateProcess(GetCurrentProcess(), status as u32)`（先刷新诊断缓冲），绕过 `DllMain(DLL_PROCESS_DETACH)` 与 C++ `atexit` 析构死锁。
       - **CPU 统计**：使用 `GetProcessTimes` 计算用户态 + 内核态微秒数供 `PerfHud` 上报 `CPU %`。
   - 解除 [`main.rs`](../crates/retrobox-app/src/main.rs) 中 `--retrobox-core-worker` 入口的 `#[cfg(unix)]` 限制，并把 `uses_isolated_worker_with_override` 从 `cfg!(unix)` 扩展至 **macOS + Linux + Windows 全桌面默认启用**。

### 4.3 阶段 3：跨平台 OpenGL / Vulkan 前端与画质增强接入（`retrobox-video`）

1. **重构 [`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) 为“共享 FBO/回读逻辑 + 三端 Headless Context 后端”**：
   - 将 FBO 创建、分辨率动态重建、帧缓冲 `0` 重定向（`bind_framebuffer_redirect` 解决 GLideN64 黑屏）以及 `glReadPixels` 垂直翻转抽离为跨平台共用层。
   - 平台上下文子模块：
     - **`macos`**：保留现有 CGL (`OpenGL.framework`) 与 Core Profile 4.1 降级逻辑。
     - **`windows`（WGL）**：动态加载 `opengl32.dll`，创建不可见的 Message-Only / Hidden Dummy Window（`HWND_MESSAGE` 或零尺寸隐藏窗口）获取 `HDC`，使用 `wglCreateContext` + `wglGetProcAddress("wglCreateContextAttribsARB")` 构造请求版本的 OpenGL Context（支持 Legacy 2.1 与 Core Profile 3.2–4.6），`glGetProcAddress` 对核心 GL 1.1 函数（如 `glBindFramebuffer` 外的 `glEnable` 等）同时回退 `GetProcAddress(opengl32_handle, name)`！
     - **`linux`（EGL Surfaceless + GLX 回退）**：优先动态加载 `libEGL.so.1` + `libOpenGL.so.0`（或 `libGL.so.1`），通过 `eglGetPlatformDisplay(EGL_PLATFORM_SURFACELESS_MESA, ...)` + `eglBindAPI(EGL_OPENGL_API)` / `EGL_OPENGL_ES_API` + `EGL_NO_SURFACE` 创建真正不依赖 X11 DISPLAY 或 Wayland 窗口的 headless 上下文（支持 OpenGL Core、Compatibility 与 GLES2/3）；若老旧专有驱动缺失 `EGL_PLATFORM_SURFACELESS_MESA`，自动退回 `1×1` Pbuffer 或 hidden X11 GLX。
   - **线程上下文守卫**：保留 `CurrentContextGuard`，在退出/存档调用前后保存并恢复 Slint/FemtoVG 的线程当前 GL/WGL/EGL 上下文。

2. **扩展 [`vulkan_platform/`](../crates/retrobox-video/src/vulkan_platform/mod.rs) 与后端策略**：
   - 新增 `windows.rs` 与 `linux.rs`：
     - **Loader 探测**：Windows 优先 `vulkan-1.dll`；Linux 优先 `libvulkan.so.1`（并正确过滤/识别纯 CPU 软件光栅设备 `llvmpipe` / `lavapipe`：当只有软件 Vulkan 设备时，记入诊断日志并可按配置退回或警告）。
     - **多 GPU 优先级（[`device.rs`](../crates/retrobox-video/src/vulkan_frontend/device.rs)）**：Windows/Linux 双显卡笔记本默认按 `DISCRETE_GPU` > `INTEGRATED_GPU` > `VIRTUAL_GPU` > `CPU` 排序（同时支持 `RETROBOX_VULKAN_DEVICE` 索引或名称覆盖），取代当前“直接取第 0 个物理设备”的简单逻辑（否则极易选中核显或软件设备）。
     - **Windows / Linux 平台扩展**：按平台补齐实例与设备扩展配置（headless 路径避免强制依赖窗口系统 WSI 扩展，保证独立子进程 worker 与无头集成测试正常初始化）。
   - **PSP / 3DS 后端自动选择策略（[`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs)、[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs)）**：
     - 将当前写死 `cfg!(target_os = "macos")` 的 `vulkan_usable()` 自动探测推广到 **Windows 与 Linux**（检测到真实硬件 Vulkan 设备即优先启用 PSP/3DS Vulkan，仅软件 Vulkan 或无 Vulkan 时安全回退 GL/软件路径）。

3. **画质增强后端（`retrobox-video/src/enhance/`）**：
   - v0.2 发布基线全量激活跨平台 **`portable.wgpu`**（已实现 2D `pixel_art_sr`、3D `easu_spatial_sr` + RCAS 锐化、双向光流 `mcfi` 插帧）与 `portable.cpu` 兜底，确保 Windows（DX12 / Vulkan）与 Linux（Vulkan / GL）在 v0.2 第一天即拥有完整可用的超分与插帧能力。
   - 依据 [`video-enhancement-abstraction-plan-v1.0.md`](./video-enhancement-abstraction-plan-v1.0.md) §6.2–§6.3 实施 Windows 与 Linux 的 `PlatformEnhancementHost`（Windows `IDXGIOutput6` 刷新率 + `GetSystemPowerStatus`；Linux XRandR/Wayland 刷新率 + `/sys/class/thermal` + `power-profiles-daemon`），并按进度评估接入 Windows DirectSR / FSR3 与 Linux Vulkan FSR3 原生实现。

### 4.4 阶段 4：安全凭据、窗口外壳、UI、音频与输入适配

1. **凭据安全存储与局域网配对解禁**：
   - 修改 [`crates/retrobox-platform/Cargo.toml`](../crates/retrobox-platform/Cargo.toml)：
     - `[target.'cfg(target_os = "windows")'.dependencies]`：`keyring = { version = "3", features = ["windows-native"] }`
     - `[target.'cfg(all(target_os = "linux", not(target_env = "ohos")))'.dependencies]`：`keyring = { version = "3", features = ["sync-secret-service", "crypto-rust"] }`（纯 Rust D-Bus 与加解密，不引入 `libdbus` 动态库兼容包袱）。
   - 为无 Secret Service 守护进程（无 GNOME Keyring / KWallet 的轻量平铺 WM 或 SteamOS 游戏模式）的 Linux 环境设计显式降级提示或受控硬件指纹/口令派生存储策略，严禁静默降级为明文 JSON。
   - 更新 [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) 第 2509 行配对门控：用真实的 `store.probe()` 可用性检查取代 `cfg!(target_os = "macos")` 硬拦截，并新增 Windows Credential Manager 与 Linux Secret Service 集成测试（`ignored` 标记或 CI 虚拟 keyring 校验）。

2. **窗口外壳、标题栏、拖拽与无边框兼容性**：
   - **标题栏控制区分化（[`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`mac_traffic_lights.slint`](../crates/retrobox-ui/ui/components/mac_traffic_lights.slint) / [`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint)）**：
     - 保留 macOS 左上角悬停式 `MacTrafficLights`；
     - 在 Windows 与 Linux（通过应用启动传入 `is-macos: bool` 属性）在顶栏右上角提供符合本地桌面直觉的最小化 / 最大化还原 / 关闭按钮（在 `PlayingPage` 控制带同样与 `save-exit` 图标合理间距排布），关闭行为统一触发 `ExitConfirmOverlay` 安全保存确认；
     - 新增 Windows / Linux 无合成器或平铺窗口管理器回退开关（如 `RETROBOX_WINDOW_DECORATED=1` 或 Linux 探测无 X11 compositor 时关闭 `no-frame` 透明圆角，防止窗口四周出现黑块）。
   - **丝滑窗口拖拽（[`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
     - 为 Windows 实现 `GetCursorPos`（Win32 `winapi`/FFI 仅 1 个函数），补齐多屏 DPI 混合缩放下的精确窗口拖动；
     - 为 Linux（Wayland 下禁止应用主动 `set_position`，X11 下坐标有差异）封装 `winit` 原生 `drag_window()` 或按后端分支处理，确保 Wayland 桌面拖拽同样正常工作。
   - **文件选择器与路径浏览**：
     - 验证 [`crates/retrobox-app/Cargo.toml`](../crates/retrobox-app/Cargo.toml) 中 `rfd = "0.14"` 在 Linux 上的依赖后端（建议在 Linux 切换 `default-features = false, features = ["xdg-portal"]` 或评估 `gtk3` 与 AppImage 体积/兼容性，推荐 `xdg-portal` + `tokio`/`pollster` 避免捆绑 GTK3）；
     - 确认 `open_in_file_manager` 对 Windows 路径剥离 `\\?\` 且对 `explorer.exe` 使用规范反斜杠路径。

3. **图标、Manifest、字体与桌面集成**：
   - **Windows**：在 [`crates/retrobox-app/build.rs`](../crates/retrobox-app/build.rs) 接入 `winres`/`embed-resource`，构建期调用图标生成逻辑将矢量 [`retrobox-icon.svg`](../crates/retrobox-ui/assets/retrobox-icon.svg) 光栅化为多尺寸 `.ico` 嵌入 `retrobox.exe`，并注入 Windows Application Manifest（开启 `PerMonitorV2` DPI 感知与 `UTF-8` Active Code Page，彻底避免 `std::ffi::CString` 传中文路径给旧 C 核心时发生 GBK/UTF-8 编码错乱！）。
   - **Linux**：运行期通过 `AppWindow.icon` 设置像素图标，分发包附带标准 `retrobox.desktop`（含 `Categories=Game;Emulator;` 与 ROM MIME 关联）及 `icons/hicolor/scalable/apps/retrobox.svg` + 多尺寸 PNG。
   - **跨平台中文字体策略（[`theme.slint`](../crates/retrobox-ui/ui/theme.slint)）**：实测验证 Windows 英文系统+中文包、Ubuntu/Arch/SteamOS 最小安装下的 Slint (`FemtoVG` / `Skia`) 中文字体回退；若 Linux 非中文 locale 下缺 CJK 字体产生方框，计划在包内内置一套精简开源中文字体（如 Noto Sans CJK SC 子集或霞鹜文楷/思源黑体常规+粗体，遵循 SIL OFL 1.1）通过 Slint `@font-face` 注册为确定性兜底字体。
   - **关于页与许可引用（[`about_overlay.slint`](../crates/retrobox-ui/ui/pages/about_overlay.slint)）**：将第 64 行硬编码的 `platforms/macos/THIRD_PARTY.md` 改为跨平台描述（并可增加"打开第三方许可目录"按钮，直接用 `open_in_file_manager` 打开包内 `THIRD_PARTY.md` / `licenses/`）。

4. **音频与手柄外设（`cpal` + `gilrs`）**：
   - **Windows**：验证 `cpal` WASAPI 共享模式在不同采样率（44.1kHz/48kHz）与独占设备拔插下的流重建；验证 `gilrs` XInput / WGI 对 Xbox/PS5 DualSense/Switch Pro 蓝牙与有线连接、热插拔及力反馈振动支持。
   - **Linux**：在 Ubuntu / Fedora / SteamOS 验证 PipeWire-ALSA（`libasound2`）音频低延迟与 `gilrs` 对 `/dev/input/event*` 权限及 Steam Input 虚拟手柄（Steam Deck 手柄按钮映射与 1280×800 缩放布局）的兼容性。

### 4.5 阶段 5：自动化构建脚本、打包流水线与三端 CI

1. **目录与脚本重组规划（保持历史路径兼容）**：
   - `platforms/common/freebios/`、`platforms/common/ppsspp-assets/`、`platforms/common/licenses/`（抽离跨平台共享资源）。
   - `prototype/scripts/build-cores-linux.sh`（Linux `x86_64` 25 核心一键编译 + 补丁 + `ldd` 白名单检查 + `jlink` 精简 JRE 生成；预留 `aarch64` 参数但 v0.2 不构建 ARM）。
   - `prototype/scripts/build-cores-windows.ps1`（Windows `x86_64` MSYS2 MinGW64 + MSVC/Ninja 混合编译 25 核心 + 静态 CRT/libstdc++ 校验 + `jlink` 精简 JRE 生成）。
   - `prototype/scripts/build-windows.ps1` & `package-windows.ps1`（生成 `RetroBox-<ver>-windows-x86_64-portable.zip` 与 NSIS `.exe` 安装包）。
   - `prototype/scripts/build-linux.sh` & `package-linux.sh`（生成 `RetroBox-<ver>-linux-x86_64.tar.gz` 与 `.AppImage`）。
   - 各核心、JRE 与主程序的构建产物继续保持 `.gitignore` 排除，不入库二进制。

2. **标准安装包内置目录结构（v0.2 交付形态，`x86_64`）**：

```text
Windows x86_64 (Portable / Installed):
RetroBox/
├── retrobox.exe                 # 含嵌入 .ico 与 UTF-8/PerMonitorV2 Manifest
├── THIRD_PARTY.md               # 全部核心上游 commit、源码获取方式与汇总说明
├── licenses/                    # 25 个核心 + freebios + Ruffle + FreeJ2ME + JRE + 开源库许可证全文
├── cores/                       # 全部 25 个 *_libretro.dll（零外部非系统 DLL 依赖）
├── assets/
│   ├── bios/                    # 预置 freebios (bios7/bios9/README) + PPSSPP/assets + freej2me-lr.jar
│   └── freej2me-jre/            # 内置 jlink 精简 JRE（Windows x86_64，含 javaw.exe），使 J2ME 开箱即用
└── fonts/                       # （如需要）轻量开源 CJK 兜底字体

Linux x86_64 (Tarball / AppImage $APPDIR/usr/):
usr/
├── bin/retrobox
├── lib/retrobox/cores/          # 全部 25 个 *_libretro.so
├── share/retrobox/
│   ├── bios/                    # freebios + PPSSPP/assets + freej2me-lr.jar
│   ├── freej2me-jre/            # 内置 jlink 精简 JRE（Linux x86_64），使 J2ME 开箱即用
│   ├── licenses/
│   └── THIRD_PARTY.md
├── share/applications/retrobox.desktop
└── share/icons/hicolor/scalable/apps/retrobox.svg
```

3. **CI / 发布门禁（GitHub Actions 矩阵：`ubuntu-22.04` / `windows-2022` / `macos-14`）**：
   - `python3 prototype/scripts/check-docs.py`
   - `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`
   - `cargo test --workspace`（全量默认单测 + 无头 UI 测试，Windows/Linux 必须 0 失败）
   - 核心缓存层（Hash 锁定上游 commit，变更补丁自动重编核心）+ 打包产物结构校验脚本（验证全部 24 枚核心与 `freebios`/`PPSSPP/assets`/`freej2me-lr.jar`/`freej2me-jre`/`licenses/` 齐备）。
   - 自动生成三端签名更新清单 `release-v1.json` 并发布至 GitHub Releases（含平台包 SHA-256 与 Ed25519 签名）。

---

## 5. 桌面三端软件内版本更新架构（macOS + Windows + Linux，`OPS-002`）

由于 RetroBox 含 GPL-3.0 与非商业定位核心、依赖自建分发渠道而非单一封闭应用商店，且 v0.2 **全部 24 枚核心随主程序一起内置**，**macOS / Windows / Linux 三个 PC 端必须具备统一的软件内检查更新、下载验签、无损替换与回滚能力**（对应 [`final-development-backlog-v1.0.md`](./final-development-backlog-v1.0.md) `OPS-002`）。

### 5.1 统一更新模型与安全验签

建议新增独立领域/平台服务模块（如 `crates/retrobox-updater` 或归入 `retrobox-platform::updater` + `retrobox-app` 编排），复用工作区已有 `reqwest`（`rustls-tls`）+ `sha2` + `zip` + `serde_json`：

1. **统一版本号对齐**：
   - v0.2 起统一由工作区 `Cargo.toml`（`0.2.0`）作为单一事实来源，通过 `env!("CARGO_PKG_VERSION")` 注入构建脚本（macOS [`Info.plist`](../platforms/macos/Info.plist)、Windows `.exe` 资源清单与 Linux `.desktop` 全部自动对齐），消除当前 `Cargo.toml (0.1.0)` 与 `Info.plist (0.1.1)` 漂移。
2. **基于 GitHub Releases 的签名更新清单（`release-v1.json`）**：
   - **托管源锁定 GitHub Releases**：
     - 稳定版通道通过 GitHub Releases 滚动固定直链拉取：`https://github.com/<owner>/<repo>/releases/latest/download/release-v1.json`（不消耗 GitHub REST API 60 次/小时的匿名限额，且支持 HTTP `ETag` / `If-None-Match` 轻量缓存）；
     - 测试版（Beta）通道对应固定滚动 tag 直链（`releases/download/beta-latest/release-v1.json`）；
     - 支持环境变量 `RETROBOX_UPDATE_MANIFEST_URL`（本地回归测试）及设置项可选的「GitHub 下载加速/自定义 HTTPS 镜像前缀」（严禁明文 HTTP 降级与跳过 TLS 证书校验）。
   - 按 `os`（`macos` / `windows` / `linux`）+ `arch`（v0.2 锁定 `macos: aarch64`、`windows: x86_64`、`linux: x86_64`）+ `package_kind`（`macos_app_tar` / `win_installer` / `win_portable_zip` / `linux_appimage` / `linux_tarball`）匹配目标包：
     - `version`（SemVer）、`min_supported_version`、`published_at`
     - `release_notes_zh` / `release_notes_en`
     - `url`（GitHub Release 附件 HTTPS 直链）、`size_bytes`、`sha256`、`ed25519_sig`
   - **双层强校验**：客户端内嵌唯一发行方 Ed25519 公钥，**先验 manifest 签名再提示更新，安装包下载完成后校验字节长度 + SHA-256 + Ed25519 签名**，即使加速镜像或中间网络异常也无法篡改内置的 24 枚核心二进制。
3. **用户数据零破坏保证**：
   - 更新过程仅替换**程序二进制、内置 `cores/` 与包内只读模板资产**；用户的 `library.tsv`、`saves/`、`screenshots/`、`bios/`、`app-prefs-v1.json` 与系统钥匙串/凭据均存放在包外应用数据目录，升级或回滚绝不触碰用户数据。
   - 仅在版本升级首次启动时，由 `seed_bundled_bios()` 按版本标记增量同步包内新增开源资产（如 `freebios`、`PPSSPP/assets`、`freej2me-lr.jar`），不覆盖用户自放 BIOS。

### 5.2 严格遵守 UI 线程纪律的交互与调度流程

```text
[启动后 3s 后台延迟 / 设置页手动点击 "检查更新"]
   │  (UiIo 后台网络线程，带 ETag 缓存，不阻塞冷启动与游戏库)
   ▼
拉取并验证 release-v1.json 签名 → 对比 SemVer（含 "跳过此版本" 偏好过滤）
   │
   ├── 正在游玩 (runtime.has_game() == true)：仅后台静默记录状态，绝不弹窗抢焦或打断游戏
   ├── 空闲且命中更新：通过 upgrade_in_event_loop 在顶栏/设置「常规」/关于页显示「发现新版本」徽标
   ▼
用户点击「下载更新」→ 流式分片下载至 <data_dir>/updates/staging/（支持 Range 断点续传与中途取消）
   │
   ▼
SHA-256 + Ed25519 验签通过 → 进入「准备重启安装」
   │
   ▼
安全收尾门禁：若存在残留会话则先执行 save_for_app_exit() 并等待 core_process 完全回收
   │
   ▼
移交平台替换器（Helper / 原地原子替换）→ 重启新版本 RetroBox --post-update <old_ver>
```

### 5.3 三大 PC 平台原地替换与回滚实现差异

运行时必须先检测当前安装形态（通过 `current_exe()` 路径特征、目录写权限与环境变量），不可原位写入的受管包（如 Linux `/usr/bin` 系统级 `.deb`/Flatpak 包）改为提示"由系统包管理器升级或打开下载页"。

| 平台 | 运行态打包形态 | 文件锁/权限处理与替换流程 | 回滚与防损坏机制 |
|---|---|---|---|
| **macOS** | `RetroBox.app`（`.tar.gz` / `.zip` 更新包，避免挂 DMG 交互） | 1. 后台解压新包至 `<data_dir>/updates/staging/RetroBox.app` 并执行 `codesign --verify --deep --strict` 校验合法性；<br>2. 若当前 `.app` 目录可写，启动脱离父进程组的轻量 shell/helper 等待主进程 PID 退出 → `mv` 旧 `.app` 到 `updates/rollback/` → `mv` 新 `.app` 到原位 → `open -n` 重启；<br>3. 若位于不可写目录（如 `/Applications` 无权）则通过 macOS 授权提权提示或打开更新包目录引导覆盖 | 保留 `updates/rollback/RetroBox-<old>.app`；若新版本 `--post-update` 首次启动异常，提示一键回退旧版或手动恢复 |
| **Windows** | 1. **安装版**（NSIS/MSI）<br>2. **便携版**（`.zip`） | **关键约束**：Windows 锁住运行中 `retrobox.exe` 文件句柄，不能自删自身。<br>• **安装版**：验签后拉起新版本安装器（NSIS `/S /CLOSEAPPLICATIONS` 或带进度条重启向导），主程序随后正常退出；<br>• **便携版**：将轻量替换器（独立 `retrobox-updater.exe` 或复制自身 `--self-update-helper` 副本到 `%TEMP%`）拉起并传入 `parent_pid + staging_dir + target_dir`，主进程安全退出释放全部锁后，替换器等待 PID 结束 → 备份旧 `retrobox.exe` 与 `cores/` → 替换新文件 → 重启 `retrobox.exe --post-update` | 便携版先将旧 `retrobox.exe` + `cores/` 移动至 `updates/rollback/` 再写入新文件，校验主程序与关键核心存在后再启动；失败时由替换器立即还原 `rollback/` 并重启旧版 |
| **Linux** | 1. **`AppImage`**（主推）<br>2. **便携 `.tar.gz`** | • **AppImage（原生支持原子覆盖）**：Linux 允许在二进制 mmap 运行时 `rename` 替换磁盘文件。读取 `$APPIMAGE` 路径 → 验证下载的新 AppImage 签名与哈希并 `chmod +x` → 将旧 `$APPIMAGE` 备份为 `$APPIMAGE.bak` → 原子 `rename` 覆盖 `$APPIMAGE` → 清理旧 `APPDIR`/`ARGV0` 环境变量后直接重新拉起新 `$APPIMAGE --post-update` 进程并退出当前实例；<br>• **便携 `.tar.gz`**：采用同文件系统的辅助进程等待退出后原子目录交换 | 保留 `$APPIMAGE.bak`（或 `updates/rollback/`），启动自检通过后再清理超过 1 版的旧备份；不支持自替换的 `/usr/bin` 只读包弹出包管理器提示与外部发布页链接 |

### 5.4 UI 入口规划（融入现有 Slint 体系）

- **[`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint)「常规与音频」**：在「关于与第三方开源许可」上方新增：
  - **版本更新（`Check for updates`）**：显示当前版本（`v0.2.0`）、最新状态胶囊（`已是最新` / `发现 v0.2.1` / `下载中 42%` / `重启以安装`），支持点击与手柄焦点操作；
  - **更新通道与自动检查**：切换 `稳定版 (Stable)` / `测试版 (Beta)` 与启动自动检查开关（持久化写入 [`prefs.rs`](../crates/retrobox-app/src/prefs.rs) `app-prefs-v1.json`）。
- **[`about_overlay.slint`](../crates/retrobox-ui/ui/pages/about_overlay.slint) & 更新确认浮层**：展示双语更新日志、包体积、SHA-256 校验状态，提供「立即更新」「取消下载」「跳过此版本」按钮，全程适配手柄/键盘导航。

---

## 6. v0.2 里程碑、估算工期与验收标准

> 工期按 1 名全职工程师有效工作日估算，可按「核心构建基建」「Rust 宿主适配」与「更新基础设施」并行推进。

| 阶段 | 核心内容 | 依赖 | 估算工期 | 退出验收标准（Exit Criteria） |
|---|---|---|---:|---|
| **M2.1 编译通畅与路径/凭据收口** | `default_core_stem` 去 `.dylib`、数据目录 (`LOCALAPPDATA`/`XDG`)、UNC 剥离、`build.rs` 切 `cc` crate、`keyring` 跨端启用、取消配对平台拦截、统一版本号 | 无 | 4 天 | Windows & Linux 均可执行 `cargo check --workspace --all-targets` 0 警告、`cargo test --workspace` 全绿 |
| **M2.2 Windows & Linux 子进程隔离** | Windows Named Pipe + `CreateFileMappingW` + Job Object + `TerminateProcess` 实现；Linux `/dev/shm` 自适应降级测试；取消 `--retrobox-core-worker` Unix 限制 | M2.1 | 6 天 | Windows/Linux 压测强制 kill/退卡 0 僵尸/孤儿进程（含 FreeJ2ME 子 Java），不阻塞 UI 队列 |
| **M2.3 跨平台 GL/Vulkan/画质增强** | `gl_frontend` 接入 WGL（Win）与 EGL Surfaceless（Linux）；`vulkan_platform` 多 GPU 选卡；激活 `portable.wgpu` 超分/插帧与刷新率/电池宿主 | M2.1 | 7 天 | Windows（NVIDIA/AMD/Intel）与 Linux（Mesa/NV）实机跑通 N64(GL)、PSP(Vulkan)、GC(Vulkan)、3DS(Vulkan/GL) 与滤镜切换 |
| **M2.4 24 核心全量编译与内置改造** | `build-cores-windows.ps1` / `build-cores-linux.sh`；修复 `freej2me` 参数偏移；内置 `PPSSPP/assets`、`freebios`、`freej2me-lr.jar`+`jlink` JRE、补丁版 Citra/Ruffle | M2.2, M2.3 | 10 天 | 两端各自产出全部 24 枚自包含核心；`multicore_runtime` 门控冒烟测试在 Win/Linux 实机 26 平台全过 |
| **M2.5 桌面三端软件内更新（`OPS-002`）** | 签名 `release-v1.json` 规范与 Ed25519/SHA-256 校验、后台断点下载与 UI 进度条、macOS `.app`/Win 安装&便携/Linux `AppImage` 替换器与回滚 | M2.1 | 6 天 | macOS / Windows / Linux 均通过「本地 HTTPS 测试服务器模拟跨版本升级 + 伪造签名拦截 + 失败回滚 + 用户存档/库零丢失」全套回归 |
| **M2.6 桌面外壳、字体、打包与发布候选** | Win/Linux 右上角控制按钮、拖拽（`GetCursorPos`/`drag_window`）、图标/Manifest、CJK 字体、`.desktop`/AppImage/NSIS 打包、三端 CI、全量许可归档 | M2.1–M2.5 | 7 天 | 在干净 Windows 10/11 与 Ubuntu/Fedora/SteamOS 虚拟机/实机完成安装、导入 ROM、26 平台启动、软件内升级、存档/WebDAV 同步、长跑 10 分钟音频无爆音全链路验收 |

---

## 7. 下一版本计划（v0.3）：iOS 与 Android 移动端务实适配规划

v0.2 完成桌面三端全核心内置与自更新收口后，下一版本 **v0.3** 聚焦 **Android 与 iOS 移动端**（对应 [`final-development-plan-v1.0.md`](./final-development-plan-v1.0.md) F4 阶段与 [`video-enhancement-abstraction-plan-v1.0.md`](./video-enhancement-abstraction-plan-v1.0.md) §6.4–§6.5）。仓库内目前已具备 [`platforms/android/`](../platforms/android/README.md)（Gradle + `MainActivity` + `CredentialBridge` JNI）与 [`VirtualPad`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 原型基础。

### 7.1 移动端核心支持策略：按实际情况分层，不强求与 PC 26 平台一致

移动端受限于 **ARM64/非越狱 iOS 无 JIT、移动端散热功耗墙、App 包体积上限、GPU 驱动差异及运行环境（无桌面 `java` 进程）**，v0.3 明确采用**务实的平台差异化核心矩阵**，并在库/同步层优雅容错（当移动端从 PC 同步到暂不支持平台的 ROM 或存档时，提示“当前移动设备暂不支持运行该平台”，不闪退且完整保留存档元数据）：

| 分级 | 平台与核心 | Android（`arm64-v8a`）策略 | iOS（`arm64` 双通道）策略 | 务实依据 |
|---|---|---|---|---|
| **Tier 1：移动首发全内置必选**（14 平台 / 11 核心） | NES (`fceumm`)、GB/GBC (`gambatte`)、GBA (`mgba`)、SNES (`snes9x`*)、MD/SMS/GG/CD (`genesis_plus_gx`)、32X (`picodrive`)、PCE (`mednafen_pce`)、Atari 2600 (`stella2014`)、WS (`mednafen_wswan`)、NGP (`mednafen_ngp`)、PC-FX (`mednafen_pcfx`)、街机 (`fbneo`)、PS1 (`pcsx_rearmed`)、NDS (`melonds` + `freebios`) | **全部内置进主 APK/AAB**（合集体积 ~25–35 MB），ARM64 全速流畅，触控与手柄体验成熟 | **双通道均全内置**（独立签名 `.framework`）：PS1/NDS 解释器在 A13+ 已可流畅运行（侧载版可再开 Dynarec）。*`App Store` 通道需按 `LEGAL` 审查将非商业核心替换为商业合规核心（如 `bsnes`） | 体积小、无硬性 JIT 门槛、耗电可控，覆盖绝大多数掌机与经典家用机场景 |
| **Tier 2：分端差异化支持**（Android 优先 / iOS 分通道） | **PSP** (`ppsspp` + `PPSSPP/assets`)<br>**N64** (`mupen64plus_next`)<br>**Dreamcast** (`parallel_dc`)<br>**Saturn** (`mednafen_saturn`)<br>**Flash** (`ruffle`) | **PSP / N64 / Dreamcast 纳入 Android 首发或按需包**：Android 具备 ARM64 JIT 与完整 Vulkan/GLES 3.2，主流芯片高画质流畅；Saturn / Flash 按真机帧率实测决定内置或实验开启 | • **`App Store` 通道**：不作强承诺（无 JIT 下 PSP/DC/N64 仅部分轻负载游戏可跑，GL 核心需经 ANGLE 转 Metal）；<br>• **`侧载 JIT` 通道**：检测到 JIT 可用即开启 ARM64 Dynarec，**PSP / DC / N64 全速运行** | Android 开放 `MAP_JIT` 与 Vulkan/GLES；iOS 通过 `appstore` 与 `sideload-jit` 双构建通道兼顾合规与发烧性能 |
| **Tier 3：移动端暂缓 / 按渠道收敛** | **PS2** (`pcsx2`)<br>**GameCube** (`dolphin`)<br>**3DS** (`citra`)<br>**J2ME** (`freej2me`) | • **PS2 (`pcsx2`)**：上游 libretro 核心对 Android ARM64 支持不完善，**v0.3 不支持**；<br>• **GC / 3DS**：体积大、发热高且高度依赖 SoC Vulkan 驱动质量，**不阻塞 v0.3 首发**，后续视需要以 AAB 按需包/高通旗舰实验支持；<br>• **J2ME (`freej2me`)**：依赖桌面 `java` 外部子进程，Android 不可直接复用，暂缓或后续评估 ART 原生桥接 | • **`App Store` 通道**：**GC / 3DS / PS2** 明确不内置；<br>• **`侧载 JIT` 通道**：**GC (`dolphin`) 与 3DS (`citra`) 列为侧载实验可选项**（依赖 MoltenVK + AltStore/SideStore JIT）；<br>• **J2ME (`freej2me`) & PS2 (`pcsx2`)**：iOS 沙箱禁止外部 `java` 子进程且缺 ARM64 PCSX2 支持，**两通道均排除** | 既不让 App Store 通道触碰审核红线，又为侧载用户保留 3D 重核扩展能力 |

### 7.2 Android 平台关键技术改造（`aarch64-linux-android`）

1. **构建与窗口宿主接入**：
   - 使用 `cargo-ndk` 将 `retrobox-app` 编译为 `libretrobox.so`（`cdylib`），接入 Slint `android-activity` 后端；保留并升级 `platforms/android/` 中的 `CredentialBridge.java` 与 [`android/credentials.rs`](../crates/retrobox-platform/src/android/credentials.rs) 完成真机自动化复测。
2. **存储权限与大镜像访问（SAF 痛点）**：
   - Android 11+ Scoped Storage 下文件选择器返回 `content://` URI 而非真实 POSIX 路径；但 `need_fullpath=true` 的光盘/大镜像核心（PS1/PSP/DC）依赖真实文件指针或 `retro_vfs_interface`。
   - **方案**：小 ROM（≤128 MiB）拷贝/缓存到 App 私有目录；大光盘镜像优先在 `retrobox-emulator::vfs` 对接 Android `ContentResolver` FD（`/proc/self/fd/<fd>`）或引导授权 SAF 目录 / `MANAGE_EXTERNAL_STORAGE`（视分发渠道：Play Store vs 官网 APK），并对 `.cue+.bin` 多文件光盘做目录级授权与映射。
3. **进程模型与全核心包体控制**：
   - Android 应用不可任意 `fork/exec` 普通二进制进程；若保留核心隔离防止 C++ 核心崩溃拖死主 UI，可将高危 3D 核心（PSP/DC/N64）演进为 **Android 独立进程 Service（`android:process=":core_worker"`）+ Binder 传递 `ParcelFileDescriptor` / `ASharedMemory`**，而 Tier 1 轻核心可同进程运行降低调度开销。
   - **包体分发**：官网直装 APK 内置 Tier 1 + Tier 2 全量核心；Google Play 渠道采用 **AAB（Android App Bundle）+ Play Asset Delivery**，将重型核心与 `PPSSPP/assets` 拆为按需分片。
4. **图形、输入、音频与热控**：
   - 图形：Vulkan 1.1+（优先）+ `EGL/GLES 3.2` `gl_frontend` 回退；落地 `AHardwareBuffer` 零拷贝与高通 SGSR / ARM ASR 超分 + ADPF（`PerformanceHintManager` + `getCurrentThermalStatus`）热降频状态机。
   - 音频与输入：`cpal`（AAudio/Oboe 后端，低延迟防爆音）、`VirtualPad` 横屏多点触控与位置自定义布局保存、蓝牙手柄（Xbox/PS/Switch/拉伸手柄）映射。

### 7.3 iOS 平台关键技术改造（`aarch64-apple-ios`，兼顾 App Store 与侧载 JIT 双通道）

1. **双通道构建变体（`flavor = appstore` vs `flavor = sideload-jit`）**：
   - **共性底座**：两套通道共用 `MoltenVK.xcframework`、`MetalFX`、`CADisplayLink`、`VirtualPad`、`iOS Keychain` 与独立签名 Embedded `.framework` 核心加载机制（防止静态链接全部核心导致 `retro_init`/`retro_run` 同名符号冲突）。
   - **`appstore` 合规包**：仅编入 Tier 1（及经 `LEGAL` 替换的非商业核心，如评估 `bsnes` 替换 `snes9x`）无 JIT 解释器版本，移除 `citra`/`dolphin`/`pcsx2`/`freej2me`，满足 App Store FairPlay/DRM 与代码签名审核。
   - **`sideload-jit` 侧载包**（面向 AltStore / SideStore / TrollStore / 个人开发者签发）：
     - 启动期通过 `csops(CS_OPS_STATUS)` 检查当前进程 `CS_DEBUGGED` 标志以实时探测 JIT 是否已激活；未激活时在启动 PSP/DC/GC/3DS 前弹出友好引导（提示通过 AltStore/SideStore 启用 JIT 或以解释器模式回退运行）；
     - 内置含 ARM64 Dynarec 的 PPSSPP / Flycast / Mupen64Plus-Next 及实验性 Dolphin / Citra `.framework`；对多核心同时切游戏实行严格的「单核心驻留 + 内存上限保护」，防止 Jetsam 强杀。
2. **图形、生命周期、输入与存储**：
   - 图形：集成 `MoltenVK.xcframework`（已在 [`vulkan-moltenvk-frontend-plan-v1.0.md`](./vulkan-moltenvk-frontend-plan-v1.0.md) 规划）；注意 iOS 已移除桌面 OpenGL 仅保留有限 GLES 且逐步废弃，N64/GL 核心在侧载通道需通过 **ANGLE（OpenGL ES → Metal）**；画质增强直连 `MetalFX`（与 macOS 共享 `apple_bridge` 逻辑，扩展 `CADisplayLink` ProMotion 与 `UIApplication` 生命周期）。
   - 生命周期与安全：响应 `UIApplicationWillResignActive` / `DidEnterBackground` / `didReceiveMemoryWarning` 立即暂停模拟与释放可重建显存/插帧历史并触发自动即时存档；通过 `UIDocumentPickerViewController` + Security-Scoped Bookmark 管理外部 ROM 目录访问；凭据直接使用 `keyring` `apple-native`（iOS Keychain）。
3. **移动端更新策略（与 PC 端区分）**：
   - **`appstore` 版**：禁止应用内自下载替换二进制，更新由 App Store / TestFlight 承担（仅作轻量跳转引导）；
   - **`sideload-jit` 版**：可复用 §5 的签名 `release-v1.json` 检查更新，并导出兼容 AltStore/SideStore Source JSON（`altstore-source.json`）供侧载客户端直接一键更新 IPA；
   - **Android**：官网直装版可验签下载 `.apk` 调起系统 `ACTION_INSTALL_PACKAGE`，Play Store 版交由 Play In-App Updates API。
4. **Apple App Store / Play Store 商店法务合规（v0.3 P0 前置门禁）**：
   - 提交商店前必须完成 `LEGAL` 专题审查：处理 GPL-3.0 与 App Store FairPlay DRM 的合规路径、评估 `Snes9x` / `Genesis Plus GX` / `FBNeo` / `PicoDrive` 非商业许可在商店渠道的可行性（必要时切换开源可商用替代核心如 `bsnes`/GPL 核心），并完善商店隐私声明（`LEGAL-001`、`LEGAL-002`）。

---

## 8. 跨版本关键风险与缓解策略

| 风险项 | 影响版本 | 风险描述 | 缓解方案 |
|---|---|---|---|
| **Windows MinGW64 与 MSVC ABI / CRT 混编问题** | v0.2 | 部分 Libretro Makefile 仅维护 MinGW64，主程序是 MSVC；混用时可能出现 CRT 冲突或 C++ 异常穿透崩溃 | Libretro 接口为纯 C ABI；核心层强制 `-static-libgcc -static-libstdc++`，不跨 DLL 边界传 `FILE*` 或 C++ 对象；全核心跑在 `--retrobox-core-worker` 隔离进程内，异常崩退由父进程 `worker_lost` 兜底 |
| **全部核心内置导致的安装包体积与更新带宽膨胀** | v0.2 | 25 个核心（含 PCSX2/Dolphin/FBNeo/MAME/Citra）+ `PPSSPP/assets` + FreeJ2ME JRE 解压后体积大，软件内更新全量包下载耗时长 | 启用二进制 `strip`、关闭非必要调试符号/Qt GUI/Tests；精简 `jlink` JRE 仅保留 3 个必需模块；压缩打包（预估约 150–220 MB）；后续版本评估核心资源与主程序拆分差量更新（仍同清单验签） |
| **PC 软件内自更新的文件锁与签名风险** | v0.2 | Windows 锁死运行中 `.exe`、macOS `/Applications` 提权、镜像被篡改导致内置核心被投毒 | 客户端硬编码 Ed25519 公钥校验 manifest 与包 SHA-256（拒绝 HTTP/无效签名）；Windows 走独立临时替换器 + Job 等待退出；所有三端均先保存游戏退出 worker 再覆盖并保留 `rollback/` |
| **Linux 碎片化（Wayland / 无合成器 / 无 Keyring / 字体缺失）** | v0.2 | 透明无边框窗口在无合成器 X11 下变黑；Wayland 禁程序改坐标；极简环境缺中文字体或 Secret Service | 探测不到合成器时自动回退系统装饰/直边窗体；Wayland 拖拽走 `winit::drag_window`；内置轻量开源 CJK 字体；AppImage 遵守系统驱动不随包原则 |
| **PC 与移动端核心矩阵差异引发的跨端同步体验落差** | v0.3 | 用户在 PC 玩 PS2/GC/3DS/J2ME 后在手机同步游戏库或存档，可能疑惑为何手机不能直接打开 | 游戏库同步保留完整元数据，移动端清晰标注「当前平台仅桌面端支持」徽标而不删除或损坏云端存档；v0.3 发布说明公开各端核心支持对照表 |

---

## 9. 已确认执行口径（Locked Decisions）

以下口径已由产品方确认并正式锁定为 v0.2 与 v0.3 工程基线：

1. **PC 三端软件内更新托管源**：锁定 **GitHub Releases**（`releases/latest/download/release-v1.json` + Beta 滚动 tag，客户端强制校验 Ed25519 签名与 SHA-256，支持自定义镜像前缀覆盖）。
2. **J2ME（FreeJ2ME）桌面内置方式**：锁定 **随 Windows / Linux 包内置 `jlink` 精简 JRE（~35–45 MB）**，Windows 侧采用 `javaw.exe` / `CREATE_NO_WINDOW` 避免黑框弹窗，实现 J2ME 零外部依赖开箱即玩。
3. **v0.2 桌面目标架构与分发范围**：锁定 **`Windows x86_64`（便携 `.zip` + NSIS 安装包）+ `Linux x86_64`（`AppImage` + `.tar.gz`）+ `macOS arm64`**；Windows ARM64 与 Linux aarch64 延后至后续独立增量迭代。
4. **v0.3 iOS 发行路线**：锁定 **双通道并行（`App Store 合规通道` + `侧载 JIT 通道`）**，通过构建变体区分核心集合、Dynarec/JIT 与 AltStore/SideStore 更新源支持，同时移动端全部核心支持按端侧实际情况分级裁剪，不强求与 PC 26 平台完全一致。
