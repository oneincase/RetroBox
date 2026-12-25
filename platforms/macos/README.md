# macOS 发布切片

macOS 是当前优先桌面目标。在仓库根目录运行 `prototype/scripts/build-macos.sh` 会生成 `target/RetroBox.app`，默认数据目录为：

```text
~/Library/Application Support/RetroBox/
```

凭据通过 `keyring` 的 Apple Keychain 后端保存，服务名为 `retrobox.metadata.<key>`，账户名默认是 `default-device`，可用 `RETROBOX_CREDENTIAL_ACCOUNT` 覆盖。

当前发布与构建流程会把 `platforms/macos/` 下全部 24 枚核心动态库（覆盖 26 个复古主机/掌机/街机/Web/Java 平台）与 `libMoltenVK.dylib`、`PPSSPP/assets`、`freej2me-lr.jar`、精简 `jlink` JRE、`freebios/` 及 `licenses/` 归档一并打入 `RetroBox.app/Contents/Resources`（Bundle ID 为 `io.github.retrobox.RetroBox`），应用启动时会根据 ROM 类型自动选择核心。ROM 与商业主机 BIOS 不随包分发，用户需自备合法拥有的 ROM 文件与商业 BIOS。

NDS 真实运行验收可以使用：

```bash
./prototype/scripts/verify-macos-nds.sh "/path/to/your/legal-game.nds"
```

melonDS 在缺少原始 BIOS/固件时会使用随包附带的开源 FreeBIOS，并在日志与设置页明确显示状态。正式分发时用户也可在设置页选择自定义 BIOS 目录。

应用设置页的 `核心与 BIOS` 区域可切换查看全部 24 枚核心就绪状态并选择 BIOS 文件夹。默认目录是 `~/Library/Application Support/RetroBox/bios`，也可以使用 `RETROBOX_BIOS_DIR` 指定启动目录。选择后会通过 Libretro system directory 传给各平台核心。

应用会在 `bios-directory.txt` 中持久化选择的目录，并检查各平台 BIOS/固件（含 `bios7.bin`、`bios9.bin` 和 `firmware.bin` 校验与 SHA-256 指纹展示），缺失或大小异常会在设置页直接标出。

macOS 桌面端现默认将全部 26 平台纳入 `--retrobox-core-worker` 独立核心子进程隔离（含 `shm_open` 帧缓冲、`setsid()` 进程组清理与 `reaper` 防僵尸），每次启动游戏使用单独核心进程，保存并退出后非阻塞回收子进程，下一次加载 ROM 会重建全新进程，避免 C++ 核心静态状态与退出清理问题（排查需要时可通过 `RETROBOX_IN_PROCESS_CORES=1` 临时切回同进程）。

运行循环只有在 ROM 成功加载后才会调用 `retro_run`。空库启动时不会驱动未加载游戏的核心，避免 macOS 上 FCEUmm 对空游戏句柄访问造成 SIGSEGV。

## 构建和启动

```bash
./prototype/scripts/build-macos.sh
./prototype/scripts/run-macos.sh
```

Generate a distributable DMG:

```bash
./prototype/scripts/package-dmg.sh
```

The output is `target/RetroBox-${VERSION}-macos-arm64.dmg` (default `0.2.0`) plus `.sha256`. The package contains the bundled cores, trimmed JRE, open-source BIOS/assets, license archive, and application (ad-hoc signed locally, or hardened Developer ID signed + notarized when `APPLE_SIGNING_IDENTITY` / `APPLE_NOTARY_*` env vars are set). It intentionally contains no game ROM.

本地开发可以直接运行 `cargo run -p retrobox-app --bin retrobox`。正式分发前需要使用 Apple Developer 证书签名和 notarize：

```bash
codesign --deep --force --options runtime --entitlements platforms/macos/RetroBox.entitlements \
  --sign "Developer ID Application: YOUR TEAM" target/RetroBox.app
ditto -c -k --keepParent target/RetroBox.app target/RetroBox.zip
```
