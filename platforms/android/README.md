# RetroBox Android 多核心构建与测试指南

ARM64 宿主通过 NativeActivity、Slint 1.19.1 与内置 **26 款 Libretro 核心（覆盖 28 大平台，与桌面端全面对齐）**运行从系统选择器或目录扫描导入的各平台游戏私有副本。在原 21 核心基础上新增 **PS2（`PCSX2`）**、**Wii U（`Cemu`）**、**PS Vita（`Vita3K`）**、**Flash（`Ruffle`）** 与 **Java J2ME（`FreeJ2ME`，经独立 `:j2me` 进程 [`FreeJ2meService`](./app/src/main/java/com/retrobox/j2me/FreeJ2meService.java) 与 `assets/freej2me/freej2me-android.dex` 宿主执行）**。Debug 包名为 `com.retrobox.debug`，Release 候选包名为 `com.retrobox`（默认 `0.3.1-a6-rc.1` / `versionCode 9`），两者相互隔离。应用不附带游戏 ROM 或商业 BIOS，完整数据边界与兼容说明见 [隐私与兼容性声明](./PRIVACY.md)。支持默认横屏锁定切换（`OrientationLockHelper`）、8 套多布局屏幕按键（含 Wii U `SwitchPro` 非对称双摇杆布局及 Xbox / PS / Switch 提示）、NDS / 3DS / Wii U `切屏` 布局轮换、Wii U 汉化包与 Mod 管理（`<root>/wiiu-mods-v1.json` 持久化、冲突检测与横屏紧凑弹窗）、直出核心帧率 + Android CPU/GPU/电池功耗/热状态性能监控胶囊、Flash 虚拟键盘与触控笔、P1–P4 手柄输入与 6 轴体感、局域网双人联机（LAN Netplay），以及本地即时存档（含非即时档平台保护）与跨端 SRAM/槽位同步。

## 首页、游戏库和收藏

0.3.1 延续桌面卡片与响应式导航样式。首页固定视口展示最近游玩与平台入口，底部「按平台进入」胶囊栏覆盖全 28 大平台（`NES`、`GB/C`、`GBA`、`SNES`、`MD`、`CD`、`32X`、`SS`、`PC-FX`、`SMS`、`GG`、`PCE`、`2600`、`WS`、`NGP`、`ARCADE`、`N64`、`PS1`、`PSP`、`NDS`、`DC`、`GC`、`3DS`、`PS2`、`Wii U`、`PSV`、`Flash`、`Java`）。游戏库按可用宽度排成多列，每张卡片展示对应平台图标、变体徽标与核心名称。

- 顶部居中主导航固定四项 **`首页 | 游戏库 | 联机 | 收藏`**，右侧依次覆盖横/竖屏方向锁定切换、搜索、云同步、导入与设置。点击搜索或手柄 Select 展开页内实时搜索框，支持名称、平台/变体缩写或摘要前缀，多个词用空格分开；点「完成」收起焦点、叉号清空，或按系统返回逐层清除关键词。点击排序切换名称和最近游玩，首页始终优先显示最近游戏。
- 切换至 **`联机`** 一级页签自动申请 `WifiManager.MulticastLock` 扫描并每 6 秒刷新同局域网 `_retrobox._udp.local.` 公开房间卡片供一键快速加入（Path B + 6 位 SAS 双向核对），支持**「扫码便捷加入」**（内置离线 `Camera2` + 相册 QR 识别 `QrScannerActivity`）及页内下钻 **`+ 创建房间`**（自动推荐已入库可联机游戏或通过 SAF 单独指定 ROM，与单机运行互斥，隔离根目录 `<app_root>/lan-tmp/`）；游戏详情亦可直接预选游戏跳入建房视图，全程遵循最多一层模态弹框规范。 点详情标题旁的铅笔可修改本机显示名，原文件、摘要和存档不变（街机包额外保存原始 `setname` 并在启动前硬链接隔离运行目录供 FBNeo 识别驱动；Wii U NUS `title.tmd` / Loadiine `.rpx` 与 PS Vita 解包目录经目录扫描以 `bundle` 形式导入）。
- 设置页横屏分栏，窄屏分类在上。「核心与 BIOS」显示 **`核心 26/26`**，列明内置 26 款 ARM64 核心及各自锁定提交、渲染后端（含 PS2 `VK_KHR_push_descriptor` / GLES 3.1 / 软件自适应回退）、GPL/MPL/非商业许可与 `PPSSPP`/`freebios`/`dolphin-emu/Sys`/`pcsx2/bios`/`vita3k/*.pup`/`Cemu/keys.txt` 资源状态。排序、按键大小、位置、透明度保存在本机。按系统返回退出设置或在暂停菜单完成调整后生效并保存。

- 「换封面」通过系统选择器导入 PNG 或 JPEG，最大 12 MiB，每边不超过 4096 像素。仅保存裁切后的本地缩略图。收藏与封面不会上传。
- 「读取选中槽位」通过详情页 2×5 `0–9` 网格选槽，圆点表示检测到本地或暂停保存的存档文件，启动时再校验兼容性。「从头开始」跳过自动即时档，保留游戏原生电池数据。继续游玩后会照常写入自动档。
- 搜索采用页内实时输入框，重命名、配对、HTTPS WebDAV 账户、按槽同步与冲突恢复已统一由 Slint 自绘玻璃态弹窗承载（配对与账户页面动态开启系统 `FLAG_SECURE` 防截屏）；「关于与说明」动态显示构建版本、隐私声明与 `GPL / MPL 源码` 摘要。

## 构建

从仓库根目录运行。准备 JDK 21、rustup、Android SDK、命令行工具和 Python 3，设置 ANDROID_HOME 和 JAVA_HOME。首次安装 SDK 组件需自行确认相应许可。脚本使用 Bash、curl、unzip、tar 和 shasum。本轮验证环境为 Apple Silicon、Rust 1.97.1。

```sh
# 首次准备工具链与构建 Debug / AndroidTest APK
prototype/scripts/build-android.sh --setup

# 后续 Debug 构建
prototype/scripts/build-android.sh

# Release 候选签名构建（APK + AAB，凭据仅由环境变量或 -P 注入，禁止入库）
RETROBOX_ANDROID_KEYSTORE_PATH=/path/to/release.keystore \
RETROBOX_ANDROID_KEYSTORE_PASSWORD=... \
RETROBOX_ANDROID_KEY_ALIAS=... \
  prototype/scripts/build-android.sh --release
```

脚本使用 Gradle 9.5.0、AGP 9.3.3、SDK 37.0、Build Tools 36.0.0、NDK 30.0.16248370、cargo-ndk 4.1.2 和 aarch64-linux-android。首次使用会查找本机 Gradle 或下载到 target 并验证摘要。Gradle 使用 SDK 下的固定 NDK，minSdk 26、targetSdk 35；可通过 `-PretroboxVersionCode` / `-PretroboxVersionName`（或 `RETROBOX_ANDROID_VERSION_*`）注入候选版本并同步至界面关于页。NDK r28c 缺少当前 Skia 所需的 C++ 符号，链接阶段使用 --no-undefined 阻止生成不可启动的库。

`--release` 模式使用 `[profile.mobile-release]`（`opt-level = 3` / `lto = "thin"`）与 R8 混淆裁剪（`proguard-rules.pro` 保留 JNI 宿主回调），禁止关闭调试签名校验，并将 R8 `mapping.txt`、独立 `native-debug-symbols.zip` 与包内 `BUNDLE-METADATA/com.android.tools.build.debugsymbols/` 完整原生符号一并归档；同时关闭 `checks.rs` 与所有 `InstrumentedTest` JNI 导出。

完整构建从 [RetroBoxCore](https://github.com/oneincase/RetroBoxCore) 获取经[版本锁](../../prototype/scripts/core-release-v1.json)审核的 Android ARM64 归档。离线时先按[核心说明](../../prototype/CORES.md)准备原包，Gradle 的 `--offline` 只作用于 Gradle。调试用 `--ci-smoke` 单独编译 FCEUmm，不能用于发布。APK 与 AAB 向 `arm64-v8a` 目录写入宿主与全部 26 个核心 `.so`（共 27 枚 ELF，零 `libc++_shared.so` 依赖），并在 `assets/licenses/` 下打包 `RetroBox-LICENSE`、`THIRD_PARTY.md`、`PRIVACY.md`、`NES_CORE.md`、`CORES.md`、`freebios-README.txt`、`build-android.sh`、`build-cores-android.sh` 与各核心子目录的源码/脚本/许可。构建脚本检查全部 27 个 ELF 的架构、`0x4000` LOAD 对齐、NativeActivity 入口、全 26 核心 ABI 符号、全量许可/DEX/资产归档（134 项）、ZIP 对齐、apksigner v2/v3 签名、清单 `allowBackup=false`、非 debuggable 标志及 AAB 全部 26 枚核心与宿主原生 `.so.dbg` 符号目录。[手动 CI](../../.github/workflows/android.yml) 通过 `workflow_dispatch` 的 `build_mode=debug|release` 复用同一脚本；全 26 核心已于 `RetroBoxA0`（`-gpu host`）及 **小米 15（`24129PN74C` / Android 17 / Adreno 830）** 完成仪器测试（`OK (15 tests)`）与实机运行验证，静态检查不能替代 `16 KiB` 内核页真机与长时间热控测试。

## 离线导入与移除

连接已解锁的 ARM64 竖屏测试设备，设置 ANDROID_SERIAL，确保 adb 在 PATH 内。准备有使用权的未压缩 .nes 游戏文件，放在设备的下载目录。安装后打开 RetroBox。

```sh
adb install -r platforms/android/app/build/outputs/apk/debug/app-debug.apk
adb shell am start -n com.retrobox.debug/com.retrobox.MainActivity
```

1. 开启飞行模式，点击「导入游戏」，通过系统文件选择器选取一个本地文件。返回取消或选择伪造扩展名的文件时，条目数应不变。
2. 卡带类及 N64 平台单文件最大 128 MiB，Arcade / PS1 / NDS / PSP 镜像支持流式导入上限 2 GiB（本地存档单槽上限 128 MiB）。后台边复制边计算 SHA-256，按平台规则与文件头校验（支持 `.nes/.fds/.unf/.unif/.gb/.gbc/.gba/.sfc/.smc/.swc/.fig/.md/.gen/.smd/.bin/.sms/.gg/.pce/.a26/.mvc/.ws/.wsc/.pc2/.ngp/.ngc/.ngpc/.npc/.zip/.7z/.z64/.n64/.v64/.img/.mdf/.ecm/.chd/.nds/.dsi/.iso/.cso/.pbp` 及测试用 `.elf`，拒绝 GameCube / 街机 `GDDD` CHD 魔数、`.nds` 伪装归档或 `.cue`），成功后原子提交到 `files/<platform>/<hash>/game.<ext>`。相同内容只保留一条，同名不同内容可按摘要前缀区分。应用无需全盘权限，也不保存 URI 授权。
3. 点击卡片启动，首帧后更新最近游玩。退出后移动原文件并结束应用进程，重开后「继续游戏」应从私有副本重新启动最近一款游戏。此入口和点击游戏条目均尝试恢复自动档。
4. 在详情点击「移出库」后先试取消，再确认。确认只删除本地游戏副本与列表记录，保留源文件和独立存档。卸载应用会清除私有库。A1 的临时测试文件不会自动导入。
5. 应用禁用系统备份，并分别配置旧版、云备份及设备迁移排除规则。只在隔离设备上用合成数据测试备份恢复和迁移。规则检查不替代实际跨设备迁移。

## 游玩和暂停

- 横屏画面居中，竖屏按键在下方。十字键角落支持斜向，可和 A、B 同时长按。滑出热区松开，滑到其他按键可换键。Select 和 Start 位于底部。
- 点「暂停」或按系统返回暂停。进入「虚拟按键」切换大小、上下位置和透明度，返回后保存到本机。设置页返回暂停页，暂停页再按返回进入退出确认，取消可继续本局。确认后保存进度再退出。
- Android 标准手柄方向键、左摇杆、帽开关、A/B、Select、Start 合并到 P1。摇杆按下阈值 0.50，释放阈值 0.35。断连清除对应设备，失焦、旋转和暂停清除全部输入。菜单支持触摸和手柄。LB / RB 切页，方向键或左摇杆选择，A 启动或确认，B 返回，X 详情，Y 收藏，Select 搜索，Start 设置。游戏内 RB 暂停，Start / Select 仍发送给 NES。暂停页 B 继续游戏，保存退出需单独确认。删除和清档仍需触摸确认。
- 真机验收时，用实体蓝牙手柄按住方向键后断开，检查触屏仍有效，重连后不出现旧按键。分别长按 A/B 时切 Home、锁屏、转屏、返回和恢复，确认画面与声音暂停且没有残留输入。记录机型、系统、手柄型号、按键及死区差异。

## 存档与恢复

- 在暂停页点「存档 / 读档」。点击槽位可在 0–9 间循环，点「保存」覆盖当前槽位并保留上一版。读档成功后返回暂停页再点「继续游戏」。读档会替换本局进度，必要时先另存一个槽位。
- 每 15 秒、暂停、进入后台和确认退出时保存自动档，检查 SRAM 变化后单独写入。保存失败时，退出确认页保留本局，清理空间后再点「保存并退出」。从后台回来先停在暂停页。系统强制终止时只能恢复上次成功提交的版本。
- 存档在应用私有的 `files/saves/<platform>/〈完整内容哈希〉` 下，核心原生目录位于 `files/core-saves/<platform>/〈哈希〉`。自动槽为 99，原生电池数据单独保存为 battery（跨端统一通过 `battery_game_id` 标识 `BATTERY_SLOT = 101`）。存档内包含元数据，不可直接当成裸 .sav 使用。加载时校验游戏哈希、平台、槽位、内容摘要和即时档的核心版本。主文件校验失败会尝试上一版。无兼容即时档时保留原件，尝试使用长度匹配的原生存档。
- 「移出库」默认保留存档，重新导入相同内容可继续。要重新开始，可在详情另选「清除存档」并确认。这会删除该游戏的全部本地进度和备份，保留游戏副本。卸载调试包会同时清空应用私有存档。

## 自动验证

测试会切换前后台并重启调试应用。保持屏幕常亮、竖屏且无遮挡。若使用本地隔离模拟器 `RetroBoxA0`（`ANDROID_AVD_HOME="$PWD/target/android-tools/avd"`），**必须显式传入 `-gpu host` 启用硬件 GPU 渲染**（禁止使用 `swiftshader_indirect` 等软渲染模式，确保启动与画面呈现速度）；先导入可持续显示画面和发声的真实游戏，并启动一次再退出，使其排在首行。

```sh
ANDROID_AVD_HOME="$PWD/target/android-tools/avd" "$ANDROID_HOME/emulator/emulator" \
  -avd RetroBoxA0 -no-snapshot -no-boot-anim -gpu host -screen no-touch -read-only
adb install -r platforms/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
adb shell am instrument -w com.retrobox.debug.test/androidx.test.runner.AndroidJUnitRunner
python3 platforms/android/smoke.py --seconds 600 --cycles 5 --require-signal
```

- 仪器测试检查备份开关和三组排除域，并覆盖 Java 迁移不覆盖已有值、调试入口调用 Rust → JNI → Keystore 读写删除，以及两个遗留缓存冒烟用例。A5 另用受控服务验证元数据客户端的 401 和离线缓存，注入提交失败、密钥服务不可用和损坏密文。
- smoke.py 点击游戏库第一行，在冷启动后检查 FCEUmm 身份和播放进度，再检查前后台、卸载重载和系统返回重开。短跑默认 10 秒。--require-signal 要求存在非零采样，静音标题页应另用有声样本补测。
- 日志 t 表示最近一次音频启用后的秒数。frames 为核心产帧，ui 为 Slint 接收的图像数，不等于面板实际刷新次数。submitted 为提交的双声道帧，callbacks 为输出设备请求帧数，audible 为回调取出的非零帧。underruns 和 overruns 按缺少或过量的采样帧计。模拟器的输出计数不能证明实体扬声器音质。
- 真机另测来电或其他应用抢占音频焦点、插拔耳机和蓝牙音频切换。记录型号、Android 版本、页大小、实际发声、残音和恢复结果。物理设备与模拟器分开签收。


### A3 横屏注入回归

仅在 2160×1080、420 dpi 的隔离 ARM64 模拟器运行以下命令。先在游戏库首行准备可用的 NES 游戏。该用例会启动首行、更新最近游玩记录并结束测试进程。普通仪器测试会跳过需要样本的横屏用例。

```sh
adb shell wm user-rotation lock 1
adb shell am instrument -w -e playback 1 com.retrobox.debug.test/androidx.test.runner.AndroidJUnitRunner
adb shell wm user-rotation free
```

测试先检查肩键切页、详情和设置返回，再检查按 RB 暂停、存档子菜单和返回游戏。测试构造 Android 多点事件、手柄键和轴事件，读取调试宿主最后送往模拟线程的 P1 位掩码。设备增删和窗口焦点由测试调用回调，不能证明真实蓝牙链路和系统事件分发可靠。主机另运行 `cargo test --locked -p retrobox-android` 检查输入合并、短按锁存和文件库。

### A4 恢复回归

仅在独立的 1080×2160、420 dpi ARM64 模拟器运行。开启飞行模式，先用系统选择器导入有使用权的真实游戏，最好支持电池存档。脚本会覆盖首行游戏的槽位 0 和自动档，切换旋转与休眠状态，强制停止调试进程。请使用可丢弃的测试进度。

```sh
python3 platforms/android/recovery.py --isolated-avd
adb shell wm user-rotation free
```

默认验证三轮手动存读、保存退出与冷启动摘要一致，随后各十轮 Home、休眠唤醒、横竖屏往返，最后终止后台进程再恢复。另需手动推进至不同场景再读档，核对画面和操作。模拟器仅记录每秒模拟帧数与标称帧率，不据此判断真机长稳、发热或功耗。

### A5 桌面与手机往返

1. 两端导入内容相同的 NES 游戏。桌面生成一次性配对码，安卓顶栏「云朵 → 加入桌面配对」输入同一局域网内的桌面 IPv4 地址和六位码。
2. 两端配置同一个 HTTPS WebDAV 目录。桌面使用配对密钥，独立加密口令与安卓配对密钥不互通。安卓「测试并保存」成功后才保存新账户。
3. 退出游戏后点「详情与存档 → 同步存档与冲突备份」。同一游戏同一槽位双向同步，保存时间较新的版本自动胜出。可在两端选择相同手动槽读档。即时档允许同名核心版本不同，实际兼容性取决于核心能否读回。跨版本优先选择「原生存档」，Wii U / PSV 使用目录快照，支持 SRAM 的平台按容量校验。两端请开启系统自动校时，长时间离线后同步前保留备份。
4. 「移除此设备」清除本机账户与配对，保留游戏和进度。丢失设备时还应撤销服务器授权，在桌面轮换密钥后重新配对。

以下回归需要已安装调试包和仪器测试包的专用 ARM64 模拟器、macOS 桌面核心、Python 3、OpenSSL 及一份能持续更新电池存档的本地 NES 样本。通过 ANDROID_SERIAL 选择模拟器。下例使用同版本核心，再将 `--core` 指向不同版本的 FCEUmm 重跑跨版本用例。

```sh
bash prototype/scripts/build-cores-macos.sh fceumm
python3 platforms/android/roundtrip.py --rom "$NES_ROM" --core platforms/macos/fceumm_libretro.dylib
python3 prototype/scripts/verify-webdav-https.py
```

往返脚本默认使用模拟器。专用测试手机安装调试包与测试 APK 后，关闭调试应用，显式传入 `--physical-serial "$ANDROID_SERIAL"`。不能用调试包代替正式包验收。使用独立目录和测试凭据，通过 adb reverse 将 38471、38472 端口连接到主机回环服务。脚本结束时清理测试目录与端口转发。轮换脚本独立验证桌面中断恢复。


### 同签名覆盖升级

专用测试设备先通过 ADB 授权。两份 APK 必须是非调试的单体包。证书摘要来自已复核的发布证书，不能从待验 APK 反推。执行前关闭应用。

```bash
python3 platforms/android/verify_upgrade.py --serial "$ANDROID_SERIAL" \
  --cert-sha256 "$RETROBOX_ANDROID_CERT_SHA256" --baseline "$OLD_APK" --apk "$NEW_APK"
```

空设备会先安装基线。已有旧包时核对其摘要，签名不符或目标版本号未递增即停止。脚本只做覆盖安装，检查 UID、首次安装时间、安装后 APK 内容和启动。要验证真实进度，先在旧包保存可辨认的关卡，再执行升级，离线读档并按[跨端方案](../../docs/cross-platform-save-acceptance-v1.0.md)回传。
