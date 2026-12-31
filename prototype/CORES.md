# Libretro 核心接入（多平台）

## 应用使用独立仓库的核心发布物

在 [RetroBoxCore](https://github.com/oneincase/RetroBoxCore) 维护源码、补丁、依赖与许可。复核发布物后，将版本号、完整提交号、清单与各归档 SHA-256 写入[版本锁](scripts/core-release-v1.json)。应用与核心仓提交号分开记录。平台重建如需使用另一提交，在 `platform_commits` 单独固定该平台。不得从 latest、工作区散库或上游夜版自动补缺。当前 [`cores-v2026.12.30-rc.1`](https://github.com/oneincase/RetroBoxCore/releases/tag/cores-v2026.12.30-rc.1) 已在 `RetroBoxCore` 公开发布为预发布归档（`isDraft: false, isPrerelease: true`），并在[版本锁](scripts/core-release-v1.json)完整固定 `android-arm64`、`macos-arm64`、`linux-x86_64` 与 `windows-x86_64` 四端摘要，正由主仓库 `0.3.1-rc.2` 联合预发布直接复用；`v0.3.1` 正式版切出前仍需按需推进剩余真机门禁。

从应用仓库根目录执行 `python3 prototype/scripts/core_release.py android` 可预取已批准归档（下载阶段使用并发分块 `Range` 传输、API 重试与分段超时保护）。支持 `android`、`macos`、`windows`、`linux`，追加空缺的目标目录可校验、解压并安装；运行 `python3 prototype/scripts/core_release.py --check-lock --check-remote --require-all` 可一口气复核四端摘要锁与远端草稿匹配性，`python3 prototype/scripts/pre_release_accept.py --mode full` 则串联发布前全套检查。缓存默认为 `target/core-releases`，可用 `RETROBOX_CORE_ARCHIVES` 指向已有原包目录。首次联网需要 gh，草稿需要有权限的账号。跨仓 CI 如需验收草稿，使用范围仅含核心仓的 `RETROBOX_CORE_TOKEN`，不在日志或仓库保存凭据。公开后可用默认工作流令牌。正式包的核心均来自归档。开发运行可指定 `RETROBOX_CORE_DIR` 指向含 `dist/<平台>` 的根目录，或使用同级 `../RetroBoxCore`。下列源码构建说明供开发排查和复核原始输入使用。

## 桌面核心来源锁

1. 手动运行 Review desktop core inputs，保持 prime 关闭。复核生成的候选清单与上游索引、变更核心、许可及对应源码，独立抽查 ZIP 和内部库的 SHA-256，审核后提交[来源锁](scripts/core-inputs-v1.json)。工作流不会自动改锁。
2. 候选与已提交的锁逐字节一致时，工作流直接复验同一批原包并保存共享缓存。也可在提交后用 prime 模式重新下载和验证全部输入。本机可运行 `python3 prototype/scripts/core_inputs.py prime`。默认目录为 `target/core-inputs`，可用 `RETROBOX_CORE_CACHE` 指定保留副本的目录。缓存按压缩包 SHA-256 命名为 `<摘要>.zip`，每次使用均重新校验。索引请求跳过旧缓存，ZIP 请求带索引日期以区分每日缓存，日期参数不能保证获得历史版本。Buildbot 的 latest 地址会变，缓存也可能被清理。若上游已替换文件，从留存副本恢复原包或重新走审核流程。
3. 完整构建记录 `licenses/core-build-v1.json`，包含提交、来源锁、源码版本、脚本与补丁、许可文件和产出核心的摘要。复用需要匹配版本锁和包内来源记录。发行时将两种包内的核心与暂存目录逐项比对，生成各平台 `core-provenance-<平台>-v1.json`，签名前复核六包摘要。来源记录不能替代许可审核。

## FCEUmm 发行构建

macOS、Linux、Windows 和 Android 共用[固定源码与编译参数](scripts/build-fceumm.sh)。版本、归档校验值见下表 NES 行。桌面构建须通过 660 帧状态与音画探针，Android 可通过真机逐字节复核。完整打包校验产物与来源，详见 [NES 核心说明](NES_CORE.md#lan-e5-发行核心)。其他核心的获取方式保持不变。

## 桌面局域网双人联机

沿用已有 FCEUmm、Snes9x、Genesis Plus GX、Beetle PCE 和 Stella 2014。MD 联机要求 Genesis Plus GX v1.7.4 51348f6、标准 YM2612 状态布局和可解析的 `z80_irq_callback` 符号。更换构建需重验布局与双进程一致性，不能只改版本白名单。除卡带外，FBNeo b59dfea 开放 59.630 Hz 的独立 CPS1 / CPS2 游戏归档。Neo Geo 使用同一 FBNeo 构建，要求可解析的 kNetGame 符号，并额外加载同目录的 neogeo.zip 或 neogeo.7z。已验证游戏保留固定配置，其他原名街机归档可由隔离进程自动探测 FBNeo 和 MAME 2003-Plus 457f5c7，房主可在建房前切换核心，开发环境可用 RETROBOX_MAME_CORE 指定核心。MAME 原生读取 ZIP，macOS 也可将 7z 临时转成 ZIP。依赖索引来自固定的 FBNeo 驱动导出接口及 MAME GameDriver、RomModule 数据，更新构建后需复核 prototype/scripts/arcade-dependencies.py 并重新生成。MAME 的 PGM 联机进程需要构建 457f5c7 的 memory_install_read16_handler 和 memory_install_write16_handler 导出，按模拟帧推进日历。升级时需复核 ABI、CPU 编号与日历寄存器地址。两端自行提供匹配的父集、BIOS 与 CHD，具体布局见[街机依赖](../docs/lan-netplay-design-v1.1.md#街机父集bios-与-chd2026-12-28)。双方须保留相同集合名与归档字节，具体扩展名与实测范围见[联机设计](../docs/lan-netplay-design-v1.1.md#桌面多核心联机2026-12-28)。单机可加载的其他格式和核心仍需单独验证。

## Android ARM64 多核心构建

ARM64 APK/AAB 现已内置 **26 款 Libretro 核心**（全面追平桌面 **28 个平台**、GB/GBC/WS/NGP 变体及卡带/街机/光盘/双屏/3D/Flash/J2ME 扩展名，含 PS2 `PCSX2`、Wii U `Cemu`、PS Vita `Vita3K`、Flash `Ruffle`、Java `FreeJ2ME`、Dreamcast `Flycast`、GameCube `Dolphin`、Nintendo 3DS `Citra`、N64 `Mupen64Plus-Next`、PSP `PPSSPP`、PS1 `PCSX ReARMed`、`melonDS`、`FBNeo`、`MAME 2003-Plus`、`PicoDrive`、`Beetle Saturn`、`Beetle PC-FX`、`Snes9x` 与 `Genesis Plus GX`），由 Gradle 调用[`build-cores-android.sh`](./scripts/build-cores-android.sh) 与 [`build-fceumm-android.sh`](./scripts/build-fceumm-android.sh) 从固定上游提交源码构建，全程启用 NDK r30（`30.0.16248370`）、`android-26`、`c++_static` 与 `-Wl,-z,max-page-size=16384`，不引入 `libc++_shared.so`：

| 平台 | `.so` 文件 | 上游仓库 | 锁定提交 | 源码归档 SHA-256 / 打包方式 | 许可证 | 虚拟布局 |
|---|---|---|---|---|---|---|
| NES / FDS (`nes`) | `libfceumm_libretro.so` | `libretro/libretro-fceumm` | `e13f3b0210` | `1db43e7982549d60460e821f48532d140cdf3268658ee68aadea96cd1e27a17a` | GPL-2.0 | Classic (B/A) |
| GB / GBC (`gb`) | `libgambatte_libretro.so` | `libretro/Gambatte-libretro` | `5ab5012179` | `a3191daedd1f7f27b5f6ccd5a298ef1829083a0599f340eeee968907836102c3` | GPL-2.0 | Classic (B/A) |
| GBA (`gba`) | `libmgba_libretro.so` | `libretro/mgba` | `0756cfb071` | `c4364e8f998c265d6af75362185ffb55cd2903aa2b951d86e2bee8b0d21034f8` | MPL-2.0 | Shoulders (L/R + B/A) |
| SNES (`snes`) | `libsnes9x_libretro.so` | `libretro/snes9x` | `af870e0e46` | `fb00fd185361db48c699550730ec6cd0523e068fdd017632b9d5c951719b4448` | Snes9x 非商业 | Extended (L/R + X/Y/B/A) |
| MD / Sega CD / SMS / GG (`megadrive`/`segacd`/`sms`/`gg`) | `libgenesis_plus_gx_libretro.so` | `libretro/Genesis-Plus-GX` | `5d0164bc3f` | `d8999bce1aee68488f95e02e21b2000406cc91611768c93c84a4aa9925e78b90` | GPGX 非商业 | Extended / Classic |
| Sega 32X (`32x`) | `libpicodrive_libretro.so` | `libretro/picodrive` | `dbdec26359` | Git + 子模块随包归档 (`source.tgz`) | PicoDrive 非商业 | Extended (L/R + X/Y/B/A) |
| Saturn (`saturn`) | `libmednafen_saturn_libretro.so` | `libretro/beetle-saturn-libretro` | `863e8760cc` | `bd46716265c6311fde598f0668224fa4774a4b4649066237981f54dd328d93d5` | GPL-2.0 | Extended (L/R + X/Y/B/A) |
| PC-FX (`pcfx`) | `libmednafen_pcfx_libretro.so` | `libretro/beetle-pcfx-libretro` | `c1650bad5f` | `479b00626f98bf94b60b1041cbfe622b7eb80af280e642fa73ae1a5dfab018d1` | GPL-2.0 | Extended (L/R + X/Y/B/A) |
| PCE (`pce`) | `libmednafen_pce_libretro.so` | `libretro/beetle-pce-libretro` | `5cafa6cdf0` | `041635cd51085deceb3e7273786c4976cd87eb1002caf14a9d6907b8d41660e5` | GPL-2.0 | Extended (L/R + X/Y/B/A) |
| Atari 2600 (`atari2600`) | `libstella2014_libretro.so` | `libretro/stella2014-libretro` | `7d1361e407` | `c0f5e53f3c21e7760e434784634d44a02e57a30917da5279cfd3add4736afd82` | GPL-2.0 | Classic (B/A) |
| WonderSwan (`wonderswan`) | `libmednafen_wswan_libretro.so` | `libretro/beetle-wswan-libretro` | `77d26500ac` | `7f20c166817acabcec5ad682ced4a567fa9de536027f18c3da520a79c19a4149` | GPL-2.0 | Extended (L/R + X/Y/B/A) |
| NGP / NGPC (`ngp`) | `libmednafen_ngp_libretro.so` | `libretro/beetle-ngp-libretro` | `a50d5ac288` | `ffeabf2a357548f3a55423d542c31bb1e08571d81d7104f8213df3bfa2eb9c9f` | GPL-2.0 | Classic (B/A) |
| Arcade 主力 (`arcade`) | `libfbneo_libretro.so` | `libretro/FBNeo` | `a559778bdc` | `7be409cbe4db22a36d32840c267d9db85f9d6466486be9c611b5032a62b38279` | FBNeo 非商业 | Extended (L/R + X/Y/B/A) |
| Arcade 兼容 (`arcade`) | `libmame2003_plus_libretro.so` | `libretro/mame2003-plus-libretro` | `d8f78d701e` | `a9e1986043efa24fef6c670f3c3a0d4202c2ab3cd6ef454cf55541e4523a6568` | MAME 开源 | Extended (L/R + X/Y/B/A) |
| N64 (`n64`) | `libmupen64plus_next_libretro.so` | `libretro/mupen64plus-libretro-nx` | `8623e490a8` | `8a1221f45668effab37a0d1cf70585e8eb5b0402637c1dafbed9b6893f0c3533` | GPL-2.0 | N64 (L/Z/R + 摇杆/十字 + C-Pad) |
| PS1 (`ps1`) | `libpcsx_rearmed_libretro.so` | `libretro/pcsx_rearmed` | `e18c574694` | `cab06e724c17d0b5122dcfa735d548f92fc5debc17a3a726ab792b8572024aff` | GPL-3.0 | ConsolePS1 (L1/L2/R1/R2 + 摇杆/十字 + △□×○) |
| NDS (`nds`) | `libmelonds_libretro.so` | `libretro/melonds` | `e67278ed38` | `3133286d8df21cbff639f7cb6669ff4c36fa6c7e73e91c2dc7eeccb0305cccb2` | GPL-3.0 | Extended + `切屏` + 触屏触控笔 |
| PSP (`psp`) | `libppsspp_libretro.so` | `libretro/ppsspp` | `7b4ddb426b` | `b380a0d44adc663741366eb76085383add0d11ef99e7be08d60ed8071f77f352` | GPL-2.0+ | Handheld3D (L/R + 摇杆/十字 + △□×○) |
| Dreamcast (`dreamcast`) | `libflycast_libretro.so` | `flyinghead/flycast` | `b515623c6a` | Git + 子模块随包归档 (`9ef9c6f6a6d2...fa478f3`) | GPL-2.0 | Handheld3D (L/R + 摇杆/十字 + △□×○) |
| GameCube (`gc`) | `libdolphin_libretro.so` | `libretro/dolphin` | `d53ba41be2` | Git + 子模块随包归档 (`76452532f835...c547e`) | GPL-2.0+ | ConsoleNintendo3D (L/Z/R/ZR + 摇杆 + ABXY) |
| 3DS (`3ds`) | `libcitra_libretro.so` | `libretro/citra` | `ffd1281b76` | Git + 子模块随包归档 (`afcd6b7d523d...5bee00`) | GPL-2.0 | ConsoleNintendo3D + `切屏` + 触屏触控笔 |
| PS2 (`ps2`) | `libpcsx2_libretro.so` | `libretro/parallel-ps2` | `a28c11eaa7` | `a639133aec0b2dc2c16350dba877d788925f9a0fb1001ab69620e289651bb0d5` | GPL-3.0 | ConsolePS1 (L1/L2/R1/R2 + 摇杆/十字 + △□×○) |
| Wii U (`wiiu`) | `libcemu_libretro.so` | `libretro/parallel-gx2` | `2cd86b5072` | Git + 子模块随包归档 (`source.tgz`) | MPL-2.0 | SwitchPro (L/ZL/ZR/R + 双摇杆 + X/Y/A/B) + `切屏` (tv/drc/sub) + 触屏 |
| PS Vita (`psv`) | `libvita3k_libretro.so` | `WizzardSK/vita3k-libretro` | `ce7eba3f2e` | Git + 子模块随包归档 (`source.tgz`) | GPL-2.0+ | ConsolePS1 (L1/L2/R1/R2 + 摇杆/十字 + △□×○) + 触屏 |
| Flash (`flash`) | `libruffle_libretro.so` | `JesseTG/ruffle_libretro` | `e7a2498f87` | `a2e9329a978067b4ed5fe06f79880b41555b787a2ace89cd03ac1be8e57f3bdc` | MIT / Apache-2.0 | Extended + 键盘映射 + 触屏鼠标 |
| Java (`java`) | `libfreej2me_libretro.so` | `hex007/freej2me` | `eb4ac87e9a` | `a94aa6ea0cf86dc5165e54489e5c2406b5a4ee8d8defa41749c2d1b30842f06c` | GPL-3.0 | Extended + 隔离 DEX 宿主 (`FreeJ2meService`) + 触屏 |

Android 宿主在 `crates/retrobox-android/src/platforms.rs` 维护统一 28 平台档案映射（全面追平桌面 28 平台，含街机双核选择 `fbneo`/`mame2003_plus`、光盘幻数消歧、`.gdi`/`.rvz`/`.3ds`/`.wua`/`.wud`/`.wux`/`.rpx`/`.vpk`/`.pkg`/`.swf`/`.jar` 校验与 PS Vita / Wii U 目录式标题包 `bundle` 扫描），复用 `retrobox-domain` ROM 头校验与大文件流式导入（PS2/PSV `8 GiB`、Wii U `32 GiB`），通过 `gl_frontend::android`（动态 `libEGL.so` / `libGLESv3.so` 无头 PBuffer 与 `gles_version_supported`）、`vulkan_platform::android`（`libvulkan.so` 协商入口与 `VK_KHR_push_descriptor` 探测回退、`HOST_CACHED` 持久映射失效读取）、以及独立隔离 `:j2me` 服务进程 [`FreeJ2meService`](../platforms/android/app/src/main/java/com/retrobox/j2me/FreeJ2meService.java)（`InMemoryDexClassLoader` 挂载 `assets/freej2me/freej2me-android.dex` 与共享内存帧环）承接全部核心运行；支持 `ConsolePS1` DualShock、`ConsoleNintendo3D`（GC `L/Z/R/ZR`、3DS `L/ZL/R/ZR` + `切屏`）、`SwitchPro`（Wii U `L/ZL/ZR/R` + 非对称双摇杆 + 任天堂 `X/Y/A/B` + `L3/−/+/R3` + 电视/GamePad `切屏`）、`melonDS` 五档 `切屏` + 多点触控笔穿透，并在 `netplay_worker.rs` 中以进程内 `AndroidInProcessWorker` 隔离 `<app_root>/lan-tmp/` 承接全套 LAN 联机。本地库/即时档/核心 SRAM 目录按 `files/<platform>/<sha256>/` 与 `files/saves/<platform>/<sha256>/` 隔离（非即时档平台如 `wiiu`/`psv`/`flash`/`java` 自动停用快照并仅保原生目录/SRAM 进度；支持即时档的平台通过 [`battery.rs`](../crates/retrobox-sync/src/sync/battery.rs) 统一跨端 `BATTERY_SLOT=101` 电池同步标识）。全 26 核心均已随包归档对应源码压缩包 `source.tgz`（PSP/Cemu/Vita3K 附 `SUBMODULES.txt`、PSP 附 `assets/PPSSPP/assets`、Dolphin 附 `assets/dolphin-emu/Sys/{totaldb.dsy,codehandler.bin}`、NDS 附洁净开源 BSD-2-Clause `assets/freebios/{bios7.bin,bios9.bin}` 与 `freebios-README.txt`、FBNeo 附 `fbneo-neomahjong-dip-offset.patch`、Citra 附 11 项补丁、Cemu 附 4 项补丁含 `cemu-libretro-08-android-perf.patch`、Vita3K 附 `vita3k-libretro-android.patch`、Ruffle 附 4 项补丁、FreeJ2ME 附 2 项补丁与 `assets/freej2me/freej2me-android.dex`）、构建脚本与许可证至 `assets/licenses/<core>/`（合计 136 项构建与许可资产校验条目）；详细测试见[NES 核心说明](./NES_CORE.md)和[设备验证](../platforms/android/README.md)。

Linux 的 Dolphin 需要 GLIBCXX_3.4.31。在 Jammy 启用 Ubuntu Toolchain PPA 后运行 `bash prototype/scripts/stage-linux-runtime.sh`，只提取运行库与许可，不覆盖系统库。探针使用 `platforms/linux-x86_64/runtime`，AppRun 使用随包 runtime，glibc 上限仍为 2.35。

构建与加载验收补注（2026-12-26）。Linux 构建 Vita3K 语言目录需要 Python 3.12 或更高版本。脚本优先查找 `python3.12`，再检查 `python3`，并将解释器路径传给 CMake 的 `Python3_EXECUTABLE`。本机探针遍历 28 项平台配置，额外加载街机备选 MAME 2003-Plus，去重后要求 26 个核心库。探针不需要游戏文件。

原型提供平台无关的 Libretro ABI 适配器（`crates/retrobox-emulator/src/libretro/`）。平台差异集中在
`crates/retrobox-domain/src/platform/` 的 `PlatformProfile` 表：扩展名、默认核心文件、环境变量、
ROM 头校验、采样率回退和能力标志（触摸、驻留卸载）都在这里维护；**各系统 × 各宿主 OS 的渲染后端最优适配顺序、
硬件能力探针门禁与未来新核心准入检查表**收敛在 `libretro::render_fit` 与 [`docs/rendering-backend-fit-v1.0.md`](../docs/rendering-backend-fit-v1.0.md)。

## 全平台 BIOS / 固件巡检（v0.5.63）

- 需求表 `retrobox_platform::bios::PLATFORM_BIOS`（全量与
  `PROFILES` 一一对应）。必需：NDS（bios7/bios9/firmware）、PSP
  （PPSSPP/assets）、3DS（3DS/aes_keys.txt + 3DS/sysdata）、PSV
  （vita3k/firmware.pup + vita3k/preinst.pup）、PC-FX
  （pcfx.rom）、Sega CD（bios_CD_U/E/J.bin）、Saturn（sega_101.bin /
  mpr-17933.bin）、Dreamcast（dc/dc_boot.bin + dc/dc_flash.bin）、
  PS2（pcsx2/bios）。可选：NES disksys.rom、GBA gba_bios.bin、PCE
  syscard3.pce、ARCADE neogeo.zip、PS1 scph5500/5501/5502.bin、
  PSV vita3k/font.pup。
- 匹配：文件名+大小（空 sizes = 任意非空）、目录型=存在且非空、路径
  大小写不敏感。`BiosReport::search` 按全平台命中数取最多目录（≤4 层）。
- 设置 › BIOS 与固件：可滚动的全平台匹配列表 + ok/total 徽标；
  启动门控 `needs_bios` 用 `is_platform_ready(profile.id)`。

## 平台默认键位与画面预设（v0.5.60）

- **独立输入映射与特殊能力（`retrobox-emulator::keymap` / `runtime` / `libretro`）**：取消跨核心全局继承，改由 `"ui"`（前端界面导航与快捷键，支持键盘与手柄独立定制）与 28 个核心各自的独立 `CoreInputProfile` 组成（如 SNES/Wii U 采用任天堂菱形 A/B/X/Y、PlayStation 系列适配 ×/○/□/△ 且支持一键互换确认键、N64 自动映射 Z 与 C 键至右摇杆及独立键位、Arcade 适配 6 键街机+投币+机台服务键、J2ME 数字键与 Flash 全键盘经 keyboard callback 直通传输）。已打通 `ENV_SET_INPUT_DESCRIPTORS`、`ENV_SET_CONTROLLER_INFO` + `set_controller_port_device`（Wii U 端口 0 GamePad / Pro Controller / Wii Remote，端口 1..3 Pro 手柄，PS1 Analog/Digital）、P1–P4 独立强/弱震动、以及 `ENV_GET_SENSOR_INTERFACE`（支持鼠标 Alt/右键拖拽倾斜、右摇杆一键切换倾斜与 `Shake (F7)` 摇晃虚拟体感，及 `HardwareMotionSource` 扩展 trait）。支持 P1–P4 多手柄接入识别与端口互换。
- **画质/着色器默认**（`retrobox-video::graphics::platform_default`）：
  掌机（gb/gba/wonderswan/ngp）= 最近邻 + 整数缩放 + LCD 网格；
  经典家用机/街机（nes/snes/megadrive/pce/sms/gg/segacd/32x/saturn/pcfx/
  atari2600/arcade）= 最近邻 + CRT 显像管；3D 主机（ps1/psp/psv/wiiu/n64/dreamcast/
  gc）= 默认增强（`Render3D`）/ 内部倍率（见各核心选项）；其余保持默认。用户在任何作用域（单游戏/
  平台/全局）的覆盖仍优先于平台默认。

## 首发核心矩阵

| 平台 | id | 核心 dylib | 环境变量 | 许可证 |
|---|---|---|---|---|
| NES / FDS | `nes` | fceumm_libretro.dylib | `RETROBOX_NES_CORE` | GPL-2.0 |
| NDS | `nds` | melonds_libretro.dylib | `RETROBOX_NDS_CORE` | GPL-3.0 |
| GB / GBC | `gb` | gambatte_libretro.dylib | `RETROBOX_GB_CORE` | GPL-2.0 |
| GBA | `gba` | mgba_libretro.dylib | `RETROBOX_GBA_CORE` | MPL-2.0 |
| SNES | `snes` | snes9x_libretro.dylib | `RETROBOX_SNES_CORE` | 非商业自定义（本项目非商用，允许分发） |
| Mega Drive | `megadrive` | genesis_plus_gx_libretro.dylib | `RETROBOX_MD_CORE` | 非商业自定义（本项目非商用，允许分发） |
| PC Engine | `pce` | mednafen_pce_libretro.dylib | `RETROBOX_PCE_CORE` | GPL-2.0 |
| 街机 | `arcade` | fbneo_libretro.dylib | `RETROBOX_ARCADE_CORE` | FBNeo 自有许可（非商业） |
| PS1 | `ps1` | pcsx_rearmed_libretro.dylib | `RETROBOX_PS1_CORE` | GPL-3.0 |
| PSP | `psp` | ppsspp_libretro.dylib | `RETROBOX_PSP_CORE` | GPL-2.0+ |
| 3DS（实验性） | `3ds` | citra_libretro.dylib | `RETROBOX_3DS_CORE` | GPL-2.0（需自备 fork 核心） |
| SMS | `sms` | genesis_plus_gx_libretro.dylib | `RETROBOX_SMS_CORE` | 非商业自定义（同 Mega Drive） |
| Game Gear | `gg` | genesis_plus_gx_libretro.dylib | `RETROBOX_GG_CORE` | 非商业自定义 |
| Atari 2600 | `atari2600` | stella2014_libretro.dylib | `RETROBOX_ATARI2600_CORE` | GPL-2.0 |
| WonderSwan | `wonderswan` | mednafen_wswan_libretro.dylib | `RETROBOX_WONDERSWAN_CORE` | GPL-2.0 |
| Neo Geo Pocket | `ngp` | mednafen_ngp_libretro.dylib | `RETROBOX_NGP_CORE` | GPL-2.0 |
| PC-FX | `pcfx` | mednafen_pcfx_libretro.dylib | `RETROBOX_PCFX_CORE` | GPL-2.0（需 `pcfx.rom`） |
| Sega CD | `segacd` | genesis_plus_gx_libretro.dylib | `RETROBOX_SEGACD_CORE` | 非商业自定义（需 CD BIOS） |
| Sega 32X | `32x` | picodrive_libretro.dylib | `RETROBOX_32X_CORE` | PicoDrive 非商业自定义 |
| Saturn | `saturn` | mednafen_saturn_libretro.dylib | `RETROBOX_SATURN_CORE` | GPL-2.0（需 Saturn BIOS） |
| Dreamcast | `dreamcast` | parallel_dc_libretro.dylib | `RETROBOX_DREAMCAST_CORE` | GPL-2.0（需 Dreamcast BIOS） |
| N64 | `n64` | mupen64plus_next_libretro.dylib | `RETROBOX_N64_CORE` | GPL-2.0 |
| GameCube | `gc` | dolphin_libretro.dylib | `RETROBOX_GC_CORE` | GPL-2.0+ |
| PS2 | `ps2` | pcsx2_libretro.dylib | `RETROBOX_PS2_CORE` | GPL-3.0 |
| PS Vita | `psv` | vita3k_libretro.dylib | `RETROBOX_PSV_CORE` | GPL-2.0+（`WizzardSK/vita3k-libretro`，需 `vita3k/firmware.pup`） |
| Wii U | `wiiu` | cemu_libretro.dylib（兼容 `parallel_gx2_libretro`） | `RETROBOX_WIIU_CORE` | MPL-2.0（`libretro/parallel-gx2` + macOS 原生 Metal/`IOSurface` 补丁，加密盘需 `*.key`/`Cemu/keys.txt`） |
| Flash | `flash` | ruffle_libretro.dylib | `RETROBOX_FLASH_CORE` | MIT / Apache-2.0 |
| J2ME | `java` | freej2me_libretro.dylib | `RETROBOX_JAVA_CORE` | GPL-3.0 |

## v0.5.8 新增平台说明

- **共享光盘扩展名消歧**：`.cue/.chd/.ccd/.toc/.m3u` 同时被 PS1 / Saturn / PC-FX / Sega CD /
  Dreamcast 认领。`platforms::profile_for_path` 对 `.chd` 先读取 CHD v3/v4/v5 头与元数据链表：
  命中街机硬盘（`GDDD`/`GDID`）、激光影碟（`AVAV`/`AVLD`）或 MAME/FBNeo 同目录/上层
  同名 `.7z`/`.zip` 附属 CHD 直接返回 `None` 排除出家用机光盘库；其余光盘 `.cue/.chd/...`
  先读盘内数据轨的前 4 KiB 魔数：
  `SEGADISCSYSTEM`→segacd、`SEGA SEGASATURN`→saturn、`SEGA SEGAKATANA`→dreamcast、
  `PC-FX:Hu_CD-ROM`→pcfx、`PLAYSTATION`→ps1；找不到时退回第一个认领者（PS1）。`.chd` 仅保留光学镜像默认归 PS1。
- **SMS / Game Gear**：用 Genesis Plus GX（与 Mega Drive 同一核心）。`.sms` / `.gg` 扩展名。
- **Atari 2600**：Stella 2014，`.a26` / `.mvc`。
- **WonderSwan**：Beetle WonderSwan，`.ws` / `.wsc` / `.pc2`。
- **Neo Geo Pocket**：Beetle NeoPop，`.ngp` / `.ngc` / `.ngpc` / `.npc`。
- **PC-FX**：Beetle PC-FX，需 BIOS 目录放 `pcfx.rom`。
- **Sega CD**：Genesis Plus GX，需 BIOS（`bios_CD_U/E/J.bin`）。
- **Sega 32X**：PicoDrive，`.32x`。
- **Saturn**：Beetle Saturn，需 BIOS（`sega_101.bin` / `mpr-17933.bin`）。
- **Dreamcast**：ParaLLEl DC（Flycast 派生），`.gdi` / `.cdi` / `.lst`，需 Dreamcast BIOS。
  BIOS 放 **`<BIOS 目录>/dc/`**（`dc_boot.bin`、`dc_flash.bin` 等）；放错位置
  核心会退到 reios 硬跑商业游戏 → `EXC_BAD_ACCESS`。
  BIOS 目录路径不能含空格（老核心目录遍历缺陷：`Application Support/...`
  下找不到 BIOS；宿主已迁到 `/Users/oneincase/retrobox-bios`）。
  **换游戏 = 全新进程**：Flycast 进程内二次 load 会 abort 整个 App（2026-12-23
  实测 `fatal runtime error: Rust cannot catch foreign exceptions`）→
  Dreamcast 与 NDS、3DS 同走 `--retrobox-core-worker` 独立核心进程（一次装卡一个
  进程、退出直接 `_exit` 回收跳过 C++ `atexit` 析构；不驻留内存）。
- **N64**：Mupen64Plus-Next，`.n64` / `.v64` / `.z64` / `.u1`。
- **内部分辨率与各向异性过滤**：N64 用 `mupen64plus-43screensize`（1×–8×：320x240…2560x1920），
  Dreamcast 用 `reicast_internal_resolution`（1x/2x/4x/8x），PS2 用 `pcsx2_upscale_multiplier`（`1x (Native)`/2x/4x/8x）与动态各向异性过滤 `pcsx2_anisotropic_filtering`，PS Vita 用动态各向异性过滤 `vita3k_anisotropic_filtering`。其余未接入内部倍率选项的核心 `internal_resolution_capability` 返回 None，界面显示「核心未提供」。

## v0.5.9 新增平台：GameCube（Dolphin libretro）

- 核心：`dolphin_libretro.dylib`（libretro/dolphin，`dolphin-emu` 2609.0.200+e322f66d9c），
  从 libretro buildbot（nightly/apple/osx/arm64）取得。`need_fullpath=true`。
- 平台 id `gc`，扩展名：`.iso`、`.gcm`、`.rvz`、`.ciso`、`.wia`、`.gcz`、`.wbfs`、`.tgc`、`.dol`。
- **`.iso` 与 PSP 共用**：`profile_for_path` 先读盘头 0x1C 的 GameCube 魔数（大端 `0xC2339F3D`，
  同 Dolphin `GAMECUBE_DISC_MAGIC`）；命中→`gc`，否则回退原 PSP 归属（`.iso` 仍按 PSP 处理）。
  Dolphin 也支持 Wii（Wii 魔数在 0x18 = `0x5D1C9EA3`），但这里只注册了 GameCube，Wii 盘不会误判为 gc。
- **内部分辨率**：`dolphin_efb_scale`（原生 640×528 的整数倍）取 1–8 档（界面 internal 上限 8）。
- 不需要 BIOS；采样率回退 48000，fps 55–62。
- 构建：`scripts/build-cores.sh dolphin`（CMake，`-DLIBRETRO=ON`）；也可从 buildbot 直接取 zip。

## 光盘镜像平台（PS1 / PSP / 3DS）

- 大镜像懒加载：超过 `platforms::LAZY_ROM_LIMIT`（128 MiB）的文件不再整读进内存。
  扫描和启动改用流式 SHA-256，need_fullpath 核心（melonDS/PCSX-ReARMed/PPSSPP/
  Citra fork 均在此列）只接收路径，校验用文件头（前 1 MiB）。
- 扩展名归属：`.cue/.img/.mdf/.ecm/.chd` → PS1，`.iso/.cso/.pbp/.elf` → PSP，
  `.3ds/.cci/.cxi` → 3DS。`.iso` 让给了 PSP——PS1 光盘镜像请转成 cue+bin 或
  chd；`.bin` 无可靠归属、不参与识别（cue 引用的 bin 不单独入库）。
- **PS1**：默认核心 PCSX-ReARMed 可无 BIOS 启动（HLE），放 `scph*.bin` 到 BIOS
  目录可提升兼容性；cue 文件须与引用的 bin 同目录。
- **PS2**（v0.5.51，v0.5.52 修复识别）：PCSX2 libretro。`.iso` 与 PSP/GC 共用
  扩展名，消歧顺序 GC 盘头魔数 → PS2（ISO9660 PVD `PLAYSTATION` + 精确解析
  根目录定位 SYSTEM.CNF、内容含 `BOOT2`）→ PS1 拒绝 → PSP。v0.5.52 起 PS2
  嗅探不再依赖头部窗口找 BOOT2——实测生化危机4.iso（SLPM_662.13，重排布局）
  的 SYSTEM.CNF 在盘尾 LBA 2151788，头部 1 MiB 内没有 BOOT2；同时修正 PVD
  `CD001` 判定的 off-by-one（此前写在 0x8000，读到类型字节恒为 false，
  PLAYSTATION 镜像因此一直兜底归 PSP，v0.5.37 的"不归 PSP"修复实际未生效）。
  cue+bin 仍在盘前部 16 MiB 内搜 `BOOT2` 识别（raw2352 目录解析另行处理）。
  `.chd` 无廉价魔数维持 PS1 默认归属，PS2 镜像请用 `.iso` 或 cue+bin。
  **必须自备 PS2 BIOS**（用户 dump，核心从 system 目录的 pcsx2/bios 读取），
  无 BIOS 由核心拒绝加载（前端不拦——现有 BIOS 巡检是 melonDS 专用，
  `needs_bios` 保持 false）。
  **BIOS 格式要求（2026-12-23 实测教训）**：PCSX2 的 BIOS 判定
  （`LoadBiosVersion`）从文件 offset 0 开始逐 16 字节记录扫描 romdir 表并
  按表累计偏移读 ROMVER——标准 dump（BIOS Dumper 等工具输出）的 romdir 表
  位于文件开头。Abdess/retrobios 合集的 PS2 文件（`ps2-*.bin`、
  `SCPH-*.bin`）offset 0 是 MIPS 引导代码、全文件无自洽 romdir 表，90 个
  4MB BIN 均无法通过 PCSX2 判定（内容是真实 BIOS，ROMVER 字符串可检出，
  但布局不被识别）——**不要从该合集取 PS2 BIOS**；PS1 的
  `scph5500/5501/5502` 不受影响。体量与 Dolphin 同级，建议 release 构建；
  真实核心实机冒烟尚未验收（门控测试 `pcsx2_boots_ps2_and_round_trips_state`
  保持 ignored）。**识别修复后需重新扫描游戏库**：旧扫描入库的 psp 条目会
  在重扫时按路径迁移为 ps2（upsert 按路径清除旧分类）。
- **PSP**：PPSSPP 核心必须提供官方 assets（含 flash0 字体）：把 PPSSPP 的
  `assets/` 目录放到 **BIOS 目录下的 `PPSSPP/assets`**，缺失时启动会被核心拒绝。
  即时存档体积较大（数十 MB）。性能重，建议 release 构建运行。
  macOS 默认探测 Vulkan，缺少加载器或 GPU 时退回软件 1×。可设 `RETROBOX_PSP_BACKEND=software` 或 `vulkan` 强制选择。
  `RETROBOX_PSP_INTERNAL_RESOLUTION=1x` 至 `8x` 优先于单游戏、平台和全局设置。PPSSPP 1ddfe7da 接收宽高字符串，8× 对应 3840×2176，默认裁成 16∶9 后输出 3840×2160。
  在「画面与着色器」应用内部倍率、各向异性过滤、xBRZ 和 MSAA 后，退出并重新打开游戏。MSAA 仅用于 Vulkan。
- **3DS（实验性）**：libretro 官方已不再分发 Citra 核心（2024 年下架）。需自备
  fork 核心 dylib（Azah / Lime3DS / Mandarine 等）并用 `RETROBOX_3DS_CORE=路径`
  指向，默认文件名按 `citra_libretro.dylib` 查找；还需从实机 dump 的系统文件
  （AES 密钥、shared fonts）放在 BIOS 目录。macOS Vulkan 路径可用 `bash prototype/scripts/build-citra-vulkan.sh` 从仓库根目录构建实验核心；桌面端已纳入 `--retrobox-core-worker` 独立核心进程（自动隔离 `Dynarmic::MachHandler` 并向子进程注入核心同目录 `libMoltenVK.dylib`，保证仅加载一份 MoltenVK）。
  **首次启动向导（游戏自带，如《死或生 多重维度》）**：昵称提示 → 是否用主机
  用户名做昵称 → **StreetPass 问句必须按 B 选 No** → 是否建 Extra Data（Yes）
  → **SpotPass 问句按 B 选 No** → 进入游戏。StreetPass 答 Yes 会卡在
  「Activating StreetPass…」（Citra 未实现；日志 NWM_UDS Network isn't
  initialised + unmapped Read32 @ … PC 0x00000000），只能强杀重来。
  已有旧版核心也需重建，以启用共享队列锁、修复呈现信号量复用并释放交换链图像。验证命令见 [macOS Vulkan 验收记录](../docs/vulkan-acceptance-macos-v1.0.md#moltenvk-142-验证层兼容性与多核心回归)。

街机平台说明：
- ROM 为 MAME 命名的 zip/7z 归档（如 `19xx.7z`），具体游戏由核心按 CRC 匹配，
  无法识别的归档会在启动时被核心拒绝。
- 默认核心 FBNeo 支持 zip 与 7z；macOS 构建脚本通过 `prototype/scripts/fbneo-neomahjong-dip-offset.patch`
  修正 NeoGeo 麻将驱动（`mahretsu`/`janshin`/`minasan`/`bakatono`）的 DIP 偏移（`0x2C→0x19`）并补充
  libretro DIP 索引越界校验。备选核心 mame2003_plus（`platforms/macos/mame2003_plus_libretro.dylib`，
  覆盖更全的老 MAME 0.78 romset）**仅支持 zip**，用
  `RETROBOX_ARCADE_CORE=/path/to/mame2003_plus_libretro.dylib` 切换。
- Neo Geo 游戏需要 `neogeo.zip` BIOS 集：放入游戏目录或 BIOS 目录。
- 核心选项默认值（采样率、跳帧等）由前端自动注册应答，无需手动配置。

核心动态库由用户自行构建或提供，应用不内置 ROM，也不下载未经授权的游戏文件。
核心路径解析顺序：环境变量 → 打包 App 的 `Resources/` → 开发仓 `platforms/macos/`。

## v0.5.51 新增平台：PS2 / Flash / J2ME

- **PS2（PCSX2 libretro，GPL-3.0）**：平台 id `ps2`，扩展名仅 `.iso`（按
  SYSTEM.CNF 消歧，见光盘镜像平台一节；v0.5.52 修正识别）。采样率回退
  48000，fps 容忍 25–62（PCSX2 libretro 慢启动）。
- **Flash（Ruffle，MIT / Apache-2.0）**：平台 id `flash`，扩展名 `.swf`。
  校验器认 FWS（未压缩）/ CWS（zlib）/ ZWS（LZMA）签名 + 版本号 ≥1；SWF 可以
  只有几百字节（小动画），不适用 4 KiB 下限。帧率随内容 12–60 fps。Ruffle 的
  兼容目标是 Flash Player 11 及更早（AS1/2/3）的 SWF 内容。
  **核心**：社区 libretro 端口 `JesseTG/ruffle_libretro`（2023 年代码，
  Ruffle rev 7830a82）；libretro buildbot 从未出过 ruffle 包（buildbot 上的
  `flashem` 是 VTech V.Flash 模拟器、与 Flash 无关）。构建：`build-cores.sh
  ruffle` —— 先打 `scripts/ruffle-libretro-wgpu-core-vulkan.patch`（wgpu 0.16
  的 wgpu-core 需显式开 vulkan feature），`cargo build --release` 后用
  `scripts/fix-macho-string-align.py` 修 macOS 27 ld 的 `LC_SYMTAB.stroff`
  非 8 对齐（dyld 会以 "mis-aligned LINKEDIT string pool" 拒载）并重新
  ad-hoc 签名。
  **前端要求（2026-12-23 为 ruffle 补齐）**：核心在 set_environment 强制
  要求 VFS v3（缺了 panic）→ 前端把 `GET_VFS_INTERFACE` 映射到 std::fs；
  `SET_FRAME_TIME_CALLBACK` 必须**每帧调用**（rust-libretro 的 on_run delta
  来自它，不调则 0 帧）；Vulkan 协商走 v2（`create_instance` /
  `create_device2`，ruffle 的 v1 `create_device` 恒 false）；negotiation
  support 查询的 interface_version 要写回 struct 的 offset 4。
  **音频**：在 navigator 后应用 `ruffle-libretro-audio.patch`。前端以 60 Hz
  调用核心，影片由 Ruffle 按自身帧率推进。每次提交 735（44.1 kHz）或
  800（48 kHz）个立体声采样帧。浮点叠加音效后对超过满幅 90% 的峰值
  进行软限幅，再转为 16 位 PCM。更新时需要重新构建并打包 Ruffle 核心。
  **已知**：ruffle `retro_serialize_size` 返回 0 → 无即时存档；静音 SWF 会
  提交空音频样本。实测游戏「拳皇18.swf」的 CWS 压缩流在文件尾被截断
  （zlib incomplete）→ 需完整文件；把解压部分重建为 FWS 的
  `拳皇18_fixed.swf` 可加载运行（120 帧冒烟通过）。
  **navigator（v0.5.58 + Android HTTP）**：ruffle_libretro 的 navigator 后端默认被注释，
  导致 loadXML/loadMovie 等 fetch future 永不完成、加载器类游戏卡在加载
  界面。`ruffle-libretro-navigator.patch` 接回 RetroNavigatorBackend 并在
  on_run 每帧用 futures LocalPool 驱动（`nav_rx` 的任务）。桌面端使用
  `isahc` 发起请求；Android 端此前在 `ruffle-libretro-android.patch` 中停用
  `isahc` 并返回 `HTTP disabled on Android`，导致依赖 `ad_as2.swf`/XML 配
  置等在线资源的 SWF 卡死在加载中，现已在 Android 端补齐基于 `ureq`（`rustls`
  + 内置根证书）的异步有界线程池（最多 4 worker、连接 8s / 总超时 30s、
  128 MiB 上限、`Waker` 非阻塞唤醒、`upgrade_to_https` 失败自动回退原 `http://`
  及卸载期 800ms 有界停池防 Bionic `dlclose` 竞态）。`拳皇18_fixed` 经此从加
  载画面进入《闪翼拳皇1.8》主界面。
  **键盘**：ruffle 的 Flash 按键走 keyboard callback（不走 joypad
  input_state）——`libretro::send_keyboard_event` 在 InputPoller 更新
  joypad 位的同时派发 RETROK keycode。
- **J2ME（FreeJ2ME，GPL-3.0 + ObjectWeb ASM）**：平台 id `java`，扩展名
  `.jar`（zip 容器，`PK` 魔数 + 4 KiB 下限）。上游是
  `hex007/freej2me`（非 libretro org）；**dylib 只是 C 桥**，运行时由核心
  启动 `java -jar freej2me-lr.jar` 子进程：需要（1）`build-cores.sh freej2me`
  用 ant 产出 `freej2me-lr.jar` 并复制到 **BIOS（system）目录**；（2）
  `freej2me_system/jre.tar.gz`（核心自动解压的捆绑 JRE）或 PATH 上有 JDK 8+。
  缺 jar / java 时由核心报错，前端不拦截。macOS 构建需要
  `scripts/freej2me-macos.patch`（上游 POSIX 分支写成 `#ifdef __linux__`，
  macOS 全部落空——这也是 buildbot 从不出 osx 包的原因）+
  `scripts/freej2me-jdk9-compat.patch`（JDK 9+ `MIDletLoader.findClass` 类加载
  兼容；中文路径 UTF-8 字节串 ISO-8859-1→UTF-8 还原——C 桥经管道发 UTF-8
  字节，Java 端逐字节 `(char)` 会成乱码导致 className 为 null → NPE）。
  **运行时必须用 JDK 11 兼容的 jar**（JDK 21 编译的 class 65 与 JDK 11 运行时
  报 UnsupportedClassVersionError）：用 `JAVA_HOME=<jdk11> ant` 重编。
  **换游戏**：FreeJ2ME 的 `retro_unload_game` 只 kill java 子进程、管道残留，
  第二次 `retro_load_game` 会向死管道写 → 黑屏。App 在 `load_with_display`
  对 `java` 平台做了 `deinit` → `init` 重建 java 进程与管道。
  **验证结果（2026-12-23）**：斩妖伏魔录3 出画面可按键，退出后进斩妖伏魔录4
  正常且有声音。
  **Dock 图标**（v0.5.59）：java 子进程以 AWT 应用启动会在 macOS Dock 出现
  Java 图标 → `freej2me-hide-dock.patch` 在 C 桥的 java 启动参数 `-jar` 前
  插入 `-Dapple.awt.UIElement=true` 隐藏 Dock 图标。
- GB / GBC 由既有 `gb` 档案（Gambatte）覆盖，本次无变更。

## v0.3 新增平台：PS Vita（Vita3K）与 Wii U（Cemu / Mac Metal）

- **PS Vita（`psv` / `vita3k_libretro`，GPL-2.0+）**：支持 `.vpk`、`.pkg`、`.zip` 与 NoNpDrm 解包目录（读 `sce_sys/param.sfo` `\0PSF` 标题与内嵌 `sce_sys/icon0.png` 封面，独立过滤 `vita3k`/`ux0`/`uma0`/`gro0`/`grw0` 等虚存目录），通过 `REQ_PSV` 校验 `vita3k/firmware.pup` 与 `vita3k/preinst.pup`。macOS/Apple 端启用 Vulkan/MoltenVK（`Double Buffer` + 异步管线），Win/Linux 遵循 `Vulkan -> OpenGL 4.3+`；Linux 版以 Ubuntu 22.04（Clang 20 + LLD + `-Wl,-Bsymbolic` + `vita3k-libretro-ranges-contains.patch` 兼容 `libstdc++-12` + `GLIBC <= 2.35`）编译。
- **Vita3K 纹理与存储**。macOS arm64 构建应用 `vita3k-libretro-macos-texture-cache.patch`，通过核心已有的纹理哈希路径识别更新，避免对纹理所在的宿主页设置写保护。保留原内存映射、表面同步及异常处理。RetroBox 的系统和核心资源目录相同。加载前如发现 `vita3k/storage_location.txt` 指向别处或 `libretro_move.txt` 迁移未完成，会停止加载，避免核心移动并清理原目录。隔离测试应只复制所需固件和存档，不复制目录迁移记录。
- **PSP 音频**。在本地与子进程两条 PCM 输出路径中，对单侧大幅反向跳变做约 3 ms 的短时低通平滑。未触发的声道保持原始样本，读取即时存档和退卡时清理历史。
- **Wii U 图形包**：桌面 Cemu 在装卡时发布 `cemu_zgp_*` 选项。内置包由核心维护于 `<system>/Cemu/graphicPacks/`，自定义包解压至 `<system>/Cemu/customGraphicPacks/<包目录>/rules.txt`，相同相对路径优先使用自定义包。暂停 → 核心选项 → 图形包，启用并选择预设后重新启动游戏。非原生内部倍率可由核心自动匹配分辨率包，排查时先调回原生倍率。
- **Wii U Mod**：`cemu-libretro-06-runtime-mods.patch` 从独立游戏进程的 `RETROBOX_WIIU_MOD_PATHS` 按行读取 Graphic Pack 路径。原生包使用自己的规则，裸覆盖包按列表顺序生成临时优先级。
- **Wii U 图形包目录、调度与 Android BOTW 优化**  启动工作线程用核心开关键匹配 rules.txt 的 Definition/path。图形包指定的渲染目标优先于通用倍率，超分在输出端独立执行。`cemu-libretro-08-macos-idle.patch` 在 Apple Silicon 上针对《荒野之息》多核模式主核的连续空轮询增加 60 微秒预算的等待，队列收到任务可提前唤醒。Android 端则通过 `cemu-libretro-08-android-perf.patch` 为 `libcemu_libretro.so` 开放 `EXTRA_FLAGS=-O3` 并在启用 `s_render_ahead` 时应用 `600000.0 / s_output_fps` μs 帧等待预算；宿主在 `render_fit.rs` 下发 `multicore_recompiler` / `thread_quantum=100000` / 关闭 `gx2drawdone_sync` 与 `vk_accurate_barriers`，并通过 `PackSettings::seed_android_botw_defaults_if_missing` 首次自动初始化 BOTW `FPS++` (`60FPS Limit`) 与 `Graphics` (`Low` 阴影、`None` 抗锯齿、保留 `1280×720`)；Mod 管理在 `retrobox-android/src/mods.rs` 复用共享发现/冲突/暂存引擎并持久化于 `<root>/wiiu-mods-v1.json`。
- **Wii U 缓存预热**：`cemu-libretro-07-shader-warmup.patch` 在缓存加载循环中通过私有环境命令 `0x52425750` 发送三个 u32（阶段 1 着色器或 2 图形管线、已处理数、总数）。worker 在帧回复前转发 0xFC 进度头。旧核心无需修改即可使用延长的等待窗口，只有重新编译的核心能提供计数。
- **Wii U（`wiiu` / `cemu_libretro`，MPL-2.0）**：优先装载 `cemu_libretro` 并兼容回退 `parallel_gx2_libretro`；支持 `.wua`（ZArchive 页脚 `0x169F_52D6` + 内嵌 `meta/iconTex.{png,tga}` 封面提取）、`.wux`、`.wud`、`.iso`（按 `WUP-` 与 25 GB 盘片大小消歧）、`.rpx`、`.elf`（大端 PowerPC 消歧）、Loadiine/NUS 目录（`title.tmd` + `title.tik` + `*.app`，支持 `title.tmd` 二进制/明文 Title ID、`code/app.xml` / `meta/meta.xml` 解析，以及纯 Rust AES-128-CBC + FST 解密提取加密 NUS 包内嵌 `meta/iconTex.{png,tga}` / `bootTvTex.{png,tga}` 封面）以及内含上述格式的 `.zip` / ZIP64 压缩包（中央目录精准识别避免误归街机，启动时在后台 worker 中流式解包至可复用缓存目录），核心存档按平台隔离于 `<root>/core-saves/wiiu/`。自动过滤 Wii U 更新档（`0005000E...`）、DLC（`0005000C...`）与系统标题不单独成卡，按 Base Title ID 对重复副本去重仅保留一条游戏记录，索引 `wiiu-addons.tsv` 并在启动前由 [`cemu-libretro-04-addon-titles.patch`](./scripts/cemu-libretro-04-addon-titles.patch) 通过 `RETROBOX_WIIU_ADDON_PATHS` + `CafeTitleList::WaitForScan()` 自动为同名 Base 注册并挂载最高版本完整更新档与 DLC。Windows / Linux 遵循 `Vulkan -> OpenGL 4.5 -> 4.1`；**macOS 15+ 应用 `cemu-libretro-{01-metal-headless,02-metal-backend,03-metal-fragcoord-and-respack,04-addon-titles,05-macos-perf}.patch`（含修复上游 `MetalRenderer` 构造函数 `m_uniformBufferOffsets` 越界、`loc_fragCoordScale` 只写 `float2` 防 `SupportBuffer` 覆写、非原生内部分辨率自动联动标题 `Graphics/Resolution` 包补丁、外部同包/跨目录更新档与 DLC 注入及 TitleList 扫描竞态修复，以及 3 槽 `IOSurface` 异步提交、Apple ARM64 用户态零系统调用纤程切换与 60% 帧等待预算防 30fps 抖动掉速），默认走原生无头 Metal 渲染与 8 槽位 `'BGRA'` `IOSurface` 跨进程零拷贝管线（`SHM_SLOT_IOSURFACE_ID=0xFE` 直连 `apple_bridge.m` MetalFX/光流与 `CGLTexImageIOSurface2D`，支持 `RETROBOX_WIIU_BACKEND=vulkan` 回退至 MoltenVK）**。

## 从源码构建核心

```bash
# macOS 15+ (arm64，装配全 26 枚核心含 Vita3K + Cemu Metal)
BUILD_VITA3K=1 BUILD_CEMU=1 ./prototype/scripts/build-cores-macos.sh
# 或单编指定核心：
./prototype/scripts/build-cores-macos.sh vita3k
./prototype/scripts/build-cores-macos.sh cemu

# Windows (x86_64, MSYS2/MinGW64 + MSVC + vcpkg + jlink JRE)
pwsh ./prototype/scripts/build-cores-windows.ps1 -FetchBuildbot -BuildVita3k -BuildCemu

# Linux (x86_64, Ubuntu 22.04 GLIBC <= 2.35, Clang 20 / GCC 12 + jlink JRE, Vita3K requires Python 3.12+)
FETCH_BUILDBOT=1 BUILD_VITA3K=1 BUILD_CEMU=1 ./prototype/scripts/build-cores-linux.sh
```

脚本克隆上游仓库到仓库根目录 `cores-src/`（不入库），分别编译或从官方 buildbot 拉取 `platforms/macos/`（`.dylib`）、`platforms/windows/`（`.dll`）与 `platforms/linux/`（`.so`）核心，并在三端产出自包含核心包、全量 `licenses/` 归档与内置 `jlink` 精简 JRE（`jre/` + `freej2me-lr.jar`）及 `PPSSPP/assets`。fbneo 构建自动应用 [`fbneo-neomahjong-dip-offset.patch`](./scripts/fbneo-neomahjong-dip-offset.patch) 修复 NeoGeo 麻将 DIP 偏移并加固边界校验；Cemu macOS 构建自动应用 [`cemu-libretro-01-metal-headless.patch`](./scripts/cemu-libretro-01-metal-headless.patch)、[`cemu-libretro-02-metal-backend.patch`](./scripts/cemu-libretro-02-metal-backend.patch)、[`cemu-libretro-03-metal-fragcoord-and-respack.patch`](./scripts/cemu-libretro-03-metal-fragcoord-and-respack.patch) 与 [`cemu-libretro-05-macos-perf.patch`](./scripts/cemu-libretro-05-macos-perf.patch) 实现无头 Metal、`IOSurface` 异步零拷贝、高分辨率 Graphic Pack 联动、ARM64 用户态纤程切换与 60% 帧等待预算，三端（macOS/Windows/Linux）构建均应用 [`cemu-libretro-04-addon-titles.patch`](./scripts/cemu-libretro-04-addon-titles.patch) 支持 `RETROBOX_WIIU_ADDON_PATHS` 与 `CafeTitleList::WaitForScan()`；FreeJ2ME 构建自动应用 [`freej2me-hide-dock.patch`](./scripts/freej2me-hide-dock.patch)（通过 `#ifdef __APPLE__` 保护避免 Windows `_WIN32` `params[2]` 参数错位）；Windows/Linux 编译态通过 `dumpbin` / `readelf` 审计消除隐式外部运行库缺失并强制 `MAX_GLIBC=2.35`。

## 启动真实核心

准备合法 ROM 后，在 `prototype` 目录执行：

```bash
RETROBOX_GB_CORE=/path/to/gambatte_libretro.dylib \
RETROBOX_GB_ROM=/path/to/owned-game.gb \
cargo run
```

只设置 `RETROBOX_<平台>_ROM` 而核心已在 `platforms/macos/` 或 App Resources 中时，
无需设置核心环境变量。加载失败只显示状态信息，不再阻断应用启动。

启动时应用按平台档案校验 ROM（NES iNES 魔数、GB 任天堂 logo，其余弱校验后交核心
判定），读取 `retro_get_system_av_info` 驱动音频采样率，核心可用 RGB565 或 XRGB8888
帧格式。点击即时存档时调用 `retro_serialize`。

## 集成测试

`crates/retrobox-app/tests/emulator/multicore.rs`（`--test multicore_runtime`）对每个平台做真实核心冒烟（加载 → av_info → 帧 →
音频 → 即时存档往返），环境变量 `RETROBOX_<P>_ROM` 门控；`crates/retrobox-app/tests/emulator/smoke.rs`（`--test runtime_smoke`）
经真实 Runtime 全链路运行并导出画面帧。开源测试 ROM 来源见仓库文档（240p/144p
Test Suite 等），自有游戏 ROM 由用户提供。

## 合法使用边界

各核心均为独立开源模拟器核心（许可证见 [`../platforms/macos/THIRD_PARTY.md`](../platforms/macos/THIRD_PARTY.md)）。用户需自行确认
ROM、BIOS（若核心需要）和相关内容的合法来源。项目只提供加载用户指定文件的接口。

## 独立核心子进程会话（NDS / Dreamcast / 3DS）

macOS 桌面端对 NDS（melonDS）、Dreamcast（Flycast / parallel-dc）与 3DS（Citra）统一启动同一可执行文件的 `--retrobox-core-worker` 模式，通过继承的本地套接字传输按键、触摸、画面（含 Aspect）、音频和即时存档，并在需要时由父进程注入核心同目录 `libMoltenVK.dylib`（保证进程内单一 MoltenVK 镜像）。worker 退出时以 `_exit` 绕过 C++ 全局析构防止卡死，父进程确认存档成功或用户确认放弃后立即关闭通道并回收子进程。进程内运行时仍禁止不安全核心换卡。卡带 SRAM 持久化与即时存档是两条独立路径。
