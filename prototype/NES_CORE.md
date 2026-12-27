# NES Libretro 核心接入

## Android A1

- [libretro-fceumm](https://github.com/libretro/libretro-fceumm/tree/e13f3b02101e8e2a73633dd4f86c5a2ee2def8df) 锁定提交 `e13f3b02101e8e2a73633dd4f86c5a2ee2def8df`，源码归档 SHA-256 为 `1db43e7982549d60460e821f48532d140cdf3268658ee68aadea96cd1e27a17a`。源码原样使用，NDK r30 从 jni/ 目录构建，APP_ABI=arm64-v8a、APP_PLATFORM=android-26。
- 将上游 libretro.so 复制为 libfceumm_libretro.so。仅向系统加载器传入这个受控库名，先探测 ABI 和 NES 扩展名，再校验应用私有副本。A1 使用临时 files/a1.nes，A2 改为从游戏库选择 files/nes/〈SHA-256〉/game.nes。Release 打包时通过 `RETROBOX_ANDROID_UNSTRIPPED_CORE=1` 向 AGP 传递未剥离符号以生成 AAB `BUNDLE-METADATA` 与独立 `native-debug-symbols.zip`，随后由 AGP 自动剥离运行时库并在 `assets/licenses/` 随包附带许可与源码。测试文件、BIOS 和密钥不进入 APK/AAB 或版本库。
- A1 使用同进程 SimThread，视频最多四帧排队，Slint 最多有一次图像回投在途，音频独立送入 cpal。退出后停止音频、释放焦点并限时等待核心退出。若超时，本进程拒绝开启下一局。
- [构建和上机步骤](../platforms/android/README.md)仅适用于 Android 调试宿主。下文保留原型及桌面接入说明。

> 本文仍是 NES 平台接入的详细说明。多平台核心矩阵、构建脚本与环境变量总览已迁移到 `CORES.md`。NDS 保存退出后的进程回收也见该文档，NES 仍在应用进程中运行。PSP 的 Vulkan 后端、分辨率设置及 3DS 共享队列与 Vulkan 验证补丁的构建方法见 [多平台核心说明](CORES.md#光盘镜像平台ps1--psp--3ds)。

原型已经提供真实 Libretro ABI 适配器，优先兼容 FCEUmm 这类支持 NES 的核心。核心动态库由用户自行从官方源码构建或提供，应用不内置 ROM，也不会下载未经授权的游戏文件。

## 构建核心

```bash
git clone --recursive https://github.com/libretro/libretro-fceumm.git
cd libretro-fceumm
make -f Makefile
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
