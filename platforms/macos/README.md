# macOS 发布切片

macOS 是当前优先桌面目标。在仓库根目录运行 `prototype/scripts/build-macos.sh` 会生成 `target/RetroBox.app`，默认数据目录为：

```text
~/Library/Application Support/RetroBox/
```

凭据通过 `keyring` 的 Apple Keychain 后端保存，服务名为 `retrobox.metadata.<key>`，账户名默认是 `default-device`，可用 `RETROBOX_CREDENTIAL_ACCOUNT` 覆盖。

当前测试包会把 `platforms/macos/` 下已构建的 20 个核心动态库（包含 `fceumm_libretro.dylib`、`melonds_libretro.dylib` 等）放入 `Contents/Resources`，应用启动时会根据 ROM 类型自动选择核心。ROM 不随包分发，进入游戏库后点击“打开 ROM”选择自己合法拥有的文件。

NDS 真实运行验收可以使用：

```bash
./prototype/scripts/verify-macos-nds.sh "/path/to/your/legal-game.nds"
```

melonDS 在缺少原始 BIOS/固件时会使用随核心提供的 FreeBIOS，并在日志中明确提示。正式分发时建议用户配置自己合法拥有的 BIOS 文件。

应用设置页的 `NDS BIOS / 固件` 区域可以选择 BIOS 文件夹。默认目录是 `~/Library/Application Support/RetroBox/bios`，也可以使用 `RETROBOX_BIOS_DIR` 指定启动目录。选择后会通过 Libretro system directory 传给 melonDS。

应用会在 `bios-directory.txt` 中持久化选择的目录，并检查 `bios7.bin`、`bios9.bin` 和 `firmware.bin`。检查包括文件是否存在、文件大小是否符合规范和 SHA-256 指纹展示。缺失或大小异常会在设置页直接显示。

macOS 当前已将 melonDS / Dreamcast 接入独立核心子进程（`--retrobox-core-worker`），每次启动游戏使用单独核心进程，保存并退出后回收子进程，下一次加载 ROM 会重建全新进程，避免部分核心在 `retro_unload_game` / 二次加载中的状态崩溃。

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

The output is `target/RetroBox-0.2.0-macos-arm64.dmg`. The package contains the bundled cores and the application. It intentionally contains no game ROM.

本地开发可以直接运行 `cargo run -p retrobox-app --bin retrobox`。正式分发前需要使用 Apple Developer 证书签名和 notarize：

```bash
codesign --deep --force --options runtime --entitlements platforms/macos/RetroBox.entitlements \
  --sign "Developer ID Application: YOUR TEAM" target/RetroBox.app
ditto -c -k --keepParent target/RetroBox.app target/RetroBox.zip
```
