# NES Libretro 核心接入

## 桌面局域网兼容

FCEUmm 沿用独立的联机临时目录和双手柄配置。加载卡带后检查实际核心身份和帧率，NES 兼容指纹沿用 60,098 毫赫兹。新增平台共用联机流程，各自使用对应核心和帧率。MD 的摘要处理和 街机的原名归档自动检测、父集和磁盘隔离、核心切换、Neo Geo 时钟初始化及投币按键映射均不应用于 FCEUmm。

## LAN-E5 发行核心

四端共享 [FCEUmm 构建脚本](scripts/build-fceumm.sh)（当存在 `RETROBOX_CORE_DIR` 或同级 `../RetroBoxCore` 时自动委托到 `RetroBoxCore/scripts/build-fceumm.sh`）。来源、提交、归档校验值见下节。桌面不再从滚动 nightly 获取该核心。统一启用 NTSC 和 32 位前端像素格式，关闭 HD Pack，使用有符号 char，禁用 fast-math 和浮点收缩。桌面使用 GNU C17 和上游发行优化，Android 仍使用 NDK release、API 26 和 ARM64 ABI。未要求不同 ABI 的库文件本身相同。

在仓库根目录按本机平台运行一条命令。

```sh
bash prototype/scripts/build-cores-macos.sh fceumm
bash prototype/scripts/build-cores-linux.sh fceumm
pwsh ./prototype/scripts/build-cores-windows.ps1 -Filter fceumm
bash prototype/scripts/build-cores-android.sh target/fceu-jni target/fceu-assets fceumm
```

Windows 使用 MSYS2 MINGW64，Android 需设置 `ANDROID_NDK_HOME`。桌面构建在独立临时目录运行[自制测试卡带探针](scripts/fceumm-state-probe.c)，验证初始状态、检查点和音画摘要后才替换库。发行包校验构建脚本、探针、源码包与核心校验记录。macOS 使用 `STRICT_CORES=1`，Linux 与 Windows 使用完整打包模式。开发时仍可单独覆盖核心路径。旧版即时存档使用不同状态布局，未验证直接迁移，升级前请保留原核心与存档备份。

Mac 或 Linux 主机连接一台 ARM64 Android 设备后运行 `bash prototype/scripts/test-fceumm-android.sh`。可通过 `ANDROID_SERIAL` 指定设备。脚本会重新编译并逐字节比对三组输出，清理本轮临时目录，不安装应用。实际游戏回归与验收边界见 [LAN-E5](../docs/lan-netplay-design-v1.1.md#lan-e5-fceumm-发行构建与音画回归)。

## Android A1

- [libretro-fceumm](https://github.com/libretro/libretro-fceumm/tree/e13f3b02101e8e2a73633dd4f86c5a2ee2def8df) 锁定提交 `e13f3b02101e8e2a73633dd4f86c5a2ee2def8df`，源码归档 SHA-256 为 `1db43e7982549d60460e821f48532d140cdf3268658ee68aadea96cd1e27a17a`。源码原样使用，NDK r30 从 jni/ 目录构建，APP_ABI=arm64-v8a、APP_PLATFORM=android-26。
- 将上游 libretro.so 复制为 libfceumm_libretro.so。仅向系统加载器传入这个受控库名，先探测 ABI 和 NES 扩展名，再校验应用私有副本。A1 使用临时 files/a1.nes，A2 改为从游戏库选择 files/nes/〈SHA-256〉/game.nes。Release 打包时通过 `RETROBOX_ANDROID_UNSTRIPPED_CORE=1` 向 AGP 传递未剥离符号以生成 AAB `BUNDLE-METADATA` 与独立 `native-debug-symbols.zip`，随后由 AGP 自动剥离运行时库并在 `assets/licenses/` 随包附带许可与源码。测试文件、BIOS 和密钥不进入 APK/AAB 或版本库。
- A1 使用同进程 SimThread，视频最多四帧排队，Slint 最多有一次图像回投在途，音频独立送入 cpal。退出后停止音频、释放焦点并限时等待核心退出。若超时，本进程拒绝开启下一局。
- [构建和上机步骤](../platforms/android/README.md)仅适用于 Android 调试宿主。下文保留原型及桌面接入说明。

> 本文仍是 NES 平台接入的详细说明。多平台核心矩阵、构建脚本与环境变量总览已迁移到 `CORES.md`。NDS 保存退出后的进程回收也见该文档，NES 仍在应用进程中运行。PSP 的 Vulkan 后端、分辨率设置及 3DS 共享队列与 Vulkan 验证补丁的构建方法见 [多平台核心说明](CORES.md#光盘镜像平台ps1--psp--3ds)。

原型已经提供真实 Libretro ABI 适配器，优先兼容 FCEUmm 这类支持 NES 的核心。核心动态库由用户自行从官方源码构建或提供，应用不内置 ROM，也不会下载未经授权的游戏文件。

## 构建核心

```bash
bash prototype/scripts/build-cores-macos.sh fceumm
```

不同操作系统生成的动态库后缀可能是 `.dylib`、`.so` 或 `.dll`。请使用与当前目标平台和 CPU 架构匹配的文件。

## 启动原型

macOS 测试包会自动从 `RetroBox.app/Contents/Resources/fceumm_libretro.dylib` 发现 FCEUmm。自定义核心可以设置 `RETROBOX_NES_CORE` 覆盖内置路径。

准备自己拥有合法使用权的 iNES ROM 后，在仓库根目录执行：

```bash
RETROBOX_NES_CORE=/path/to/fceumm_libretro.dylib \
RETROBOX_NES_ROM=/path/to/owned-game.nes \
cargo run -p retrobox-app --bin retrobox
```

启动时会校验 Libretro API 版本和 `nes` 扩展名，读取 ROM 的 iNES 头，调用 `retro_load_game`，并注册视频、音频和输入回调。运行循环会调用 `retro_run`，将视频帧上传到 wgpu，并把音频样本交给 cpal 输出。点击界面的即时存档时，已加载的核心会调用 `retro_serialize`（早期的内置 `DemoCore` 演示存根已随 workspace 架构收口清理）。

## 当前 ABI 范围

- 视频采用 `XRGB8888`，每帧复制为宽、高、pitch 和像素字节。
- 音频接收交错的 `int16` 双声道采样。
- 输入映射为端口 0 的 Libretro Joypad，使用 16 位按钮掩码。
- 即时存档使用 `retro_serialize_size`、`retro_serialize` 和 `retro_unserialize`。
- 存档目录暂由环境回调返回当前目录，后续接入平台目录和图形、音频设备层。

## 合法使用边界

FCEUmm 是独立的开源模拟器核心。用户需要自行确认 ROM、BIOS（若核心需要）和相关内容的合法来源。项目只提供加载用户指定文件的接口。
