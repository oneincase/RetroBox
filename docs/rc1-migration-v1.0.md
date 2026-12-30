# RetroBox RC1 首次迁移 v1.0

适用于桌面 0.3.1-rc.1 转到包含迁移命令的新版。旧版发现最低更新器为 0.3.1-rc.2 时会提示清单错误。不要降低最低版本或覆盖旧安装目录。稳定源、Beta 和自定义镜像都应发布带相同下限的已签名清单。

## 准备

1. 退出所有游戏和两端程序，暂停同步，保留旧版，单独备份数据和外部存档。把新版装到独立目录，先不要正常启动。
2. 确认实际数据根。优先查看 `RETROBOX_DATA_DIR`。便携版查找可执行文件旁的 `portable.txt`，取同级 `data`（Linux 还要检查 AppDir/usr/bin/data）。普通版默认用 Windows 的 `%LOCALAPPDATA%\RetroBox`、macOS 的 `~/Library/Application Support/RetroBox`、Linux 的 `$XDG_DATA_HOME/retrobox` 或 `~/.local/share/retrobox`。核对库、偏好和最新槽位。多个目录都有进度时先分别保留，禁止混合覆盖。
3. 选择不存在的新数据目录，父目录须已存在且位于旧数据之外。便携版使用新版可执行文件旁的 data，保留或创建同级 portable.txt。普通版选用独立目录，后续启动始终指定 `RETROBOX_DATA_DIR` 指向它。外部 ROM、BIOS 和 `RETROBOX_SAVE_DIR` 不随数据根迁移，另行备份并核对配置。系统凭据库不会复制，可能需要重新登录。

## 离线复制

用新版可执行文件运行以下命令，替换示例中的绝对路径。macOS 用应用包内 Contents/MacOS/retrobox，Linux 也可使用新版 AppRun。

```sh
"/path/to/new/retrobox" --migrate-rc1-data "/absolute/old/data" "/absolute/new/data"
```

Windows PowerShell 可等待图形程序返回退出码。

```powershell
$p = Start-Process -Wait -PassThru -FilePath 'D:\RetroBox-New\RetroBox.exe' -ArgumentList '--migrate-rc1-data "D:\RetroBox-RC1\data" "D:\RetroBox-New\data"'
$p.ExitCode
```

返回 0 才表示成功。工具不启动同步，预检空间，在目标同卷临时目录逐文件复制、核对 SHA-256 和目录内容，再发布到新路径。已有目标、嵌套目录、链接或空间不足会阻止迁移。意外关机后保留原件，检查目标目录。若已存在则先核对或改用另一空路径，切勿删除唯一副本。

## 验收与退回

离线启动新版，确认库数量、游戏路径、偏好、SRAM、即时槽及 Wii U / PSV 原生存档。读最新档后另存，完全退出并重启读档。确认无误后再恢复账号和同步。失败时退出新版，单独保存新进度，恢复旧环境变量并用旧版打开未修改的原数据。不要用旧进度覆盖云端新档。

## 公开 RC1 核心进程复验（2026-12-30）

从 [beta-latest](https://github.com/oneincase/RetroBox/releases/tag/beta-latest) 取得 macOS arm64 的 0.3.1-rc.1 应用 ZIP（Release ID 499231045，提交 68ba877a），SHA-256 为 `035e7d771d3eade3db914462ef69a94fc1b90666a12ef4056f77968f8d8f621b`。核对发布摘要并通过本机 codesign 严格检查。使用解压后的原程序及随包 FCEUmm 2423a0b 运行游戏，新版使用本机调试程序及 FCEUmm e13f3b0210。

| 本机 NES 样本 | 即时状态字节 | 电池存档字节 | 迁移读档与重启复读 |
|---|---:|---:|---|
| Nova the Squirrel | 58092 | 32768 | 通过 |
| BabelBlox | 574726 | 524800 | 通过 |

[验收用例](../crates/retrobox-app/tests/emulator/rc1_migration.rs)用公开程序的核心子进程运行 480 帧，取即时状态与电池快照。测试按旧版的 local 槽位、秒级时间戳和 sram 格式写入隔离目录。通过新版迁移命令、槽位兼容性校验和核心恢复后，电池内容逐字节一致，首帧与旧版继续运行的同一帧一致。另运行 90 帧，保存到槽 2，重启核心进程并再次比对画面。原槽和电池文件保持不变。未通过旧版 GUI 点击保存，未验证最终签名新版安装界面。

复测时指定 `RETROBOX_RC1_APP` 为校验后的 .app 绝对路径，`RETROBOX_NES_ROM` 为本机合法游戏路径，取消 `RETROBOX_NES_CORE` 覆盖，准备好新版开发核心。运行 `cargo test --locked -p retrobox-app --test nes_runtime public_worker_to_current_restart -- --ignored --nocapture`。游戏和存档均不入库。

### macOS 本机两种试包复验（2026-12-30）

用 0d15b85 和本机已有的 26 个核心构建 0.3.1 Release 配置。DMG 只读挂载，app.zip 用 ditto 解包，分别运行包内程序。两个包的核心摘要与暂存目录一致，深度严格验签通过。签名为 ad hoc，未做 Developer ID 和公证验收。旧程序来自更新器实际解包的公开 RC1。

在前述用例中将 `RETROBOX_TEST_BINARY` 分别设为两份应用中 `Contents/MacOS/retrobox` 的绝对路径。两款游戏在两种包内均通过迁移、读档、续玩和重启复读，共 4 组通过。未设置该变量时使用 Cargo 测试构建。此项不覆盖 Finder 安装、Gatekeeper 或正式包的全量核心重建。
