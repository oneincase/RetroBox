# RetroBox 0.3.1 发布复审 v1.0

2026-12-30 · **暂缓正式版和扩大 Beta 分发。** 0.3.1 的桌面三端与 Android ARM64 [联合放行](desktop-release-readiness-v1.0.md)。本文记录检查时的证据，进度仍以[状态文档](kickoff-status-v1.0.md)为准。[原审计](pre-release-code-audit-v1.0.md)和[桌面放行计划](desktop-release-readiness-v1.0.md)的验收要求继续适用。

## Android 联合构建（2026-12-30）

本机 ARM64 单核心 APK、测试 APK 验签通过，测试版本 0.3.1 / 10。在只读 RetroBoxA0 使用 `-gpu host`，仪器报告 OK (15 tests)，其中 2 项需要 playback 或 isolated 参数，未执行对应分支。[0d15b85 四端 CI](https://github.com/oneincase/RetroBox/actions/runs/52661709860) 全部通过，含 macOS 26。在全新只读 ARM64 AVD 上用宿主 GPU 复测该次远端产物。下载归档 SHA-256 匹配，两个 APK 均验签并安装成功。仪器逐项结果 13 通过、0 失败、2 项按前置条件跳过。临时测试密钥验证了签名脚本的 APK 和 JAR 测试样本及错误指纹拦截。长期私钥已在本机通过证书请求测试。七项清单用临时文件验证缺 APK 时拒绝签名。

2026-12-30 进一步在本机完成锁定 `2026.12.30-rc.1` 的正式签名 26 核心 Android 构建（`0.3.1` / `versionCode 11`）：产出全量签名 `app-release.apk` 与 `app-release.aab`、`mapping.txt` 与 `native-debug-symbols.zip`（27 份原生调试符号），核验通过固定发行证书 `5557c8b4f3c10bd99ac20d7011e0c16cb1e91b611cd8b192e196d858e0fad4c8`、`jarsigner`、27 枚 `arm64-v8a` ELF `0x4000` 页对齐与 126 项许可资源。随后完成两轮同签名保档原地升级实测：（1）在只读硬件 GPU 模拟器 `RetroBoxQA`（`-gpu host`）上由基线 `0.3.1-rc.2`（`versionCode 10`）导入 `qasave.nes` 生成 `slot-0` / `slot-99` / `battery` / `probe.meta`，经 [`verify_upgrade.py`](../platforms/android/verify_upgrade.py) 完成 `10 -> 11` 覆盖升级并核对全部存档 SHA-256 逐字节一致、载入 `slot-0` 且设置页确认 `核心 26/26`；（2）在物理真机**小米 15（`38a4fe3d`、`24129PN74C`、Android 17 / API 37、4096 字节页，独立保留 `com.retrobox.debug`）**上全新安装 `0.3.1-rc.2`（`10`），实机游玩至 World 1 保存 `slot-0` 并安全退出后原地升级至 `0.3.1`（`11`），升级后设置页确认 `核心 26/26`、`继续游戏` 恢复进度且手动读取 `slot-0` 成功（提示 `已读入槽位 0，继续后生效`）。16 KiB 内核页真机实测仍需后续补齐。

## P1-07 账户切换与手动口令迁移

[桌面账户提交](../crates/retrobox-app/src/prefs/account.rs)与[WebDAV 迁移](../crates/retrobox-sync/src/sync/rotation.rs)已用内存凭据库、临时目录和本地 HTTP 服务验证。第二次凭据写入失败、配置路径无法替换、保存后立即重读、旧快照延迟写回、跨账户误用和凭据缺项均有回归。后续槽损坏时首次写入前中止。条件 PUT 已成功而响应丢失时，用两代口令重试并核对远端明文一致。

2026-12-30 在本机临时 HTTPS WebDAV 服务上分进程执行初始写入、迁移中断、恢复，累计写入分别为 3、4、5 次。macOS 钥匙串两个临时账户配对测试单独通过。

放行前仍需在系统密钥库和 HTTPS WebDAV 上切换两个账户。分别在凭据写入后、迁移中、偏好替换后强制退出。重启确认只使用完整配置，迁移中普通同步被暂停，原账户留空凭据重新保存可继续。另一台设备更新口令后逐槽读档。未执行真实密钥库破坏性测试。

## P1-09 桌面核心来源固定

[12 月 29 日锁更新](https://github.com/oneincase/RetroBox/actions/runs/52553984885)涉及 Windows 和 Linux 的 41 个输入，来源地址和核心集合不变。独立核对全部 61 项索引，并复取 Windows Citra、两端 Gambatte 和 Linux PCSX-ReARMed，4 个 ZIP 及其内部核心的 SHA-256 均一致。以下记录保留首次锁定和排错过程。

[候选清单](https://github.com/oneincase/RetroBox/actions/runs/52550029077)覆盖三端 61 个 Buildbot ZIP。本机核对全部索引并抽查 6 个 ZIP 和核心摘要。按[维护步骤](../prototype/CORES.md)更新锁。上游 latest 变化且缓存缺失时必须中止，不能自动更新摘要。Linux 的 appimagetool、运行时和 LLVM 安装脚本也校验摘要。

[门禁测试](../prototype/scripts/test_core_inputs.py) 8 项通过，覆盖留存原包后离线复核。[首次预热](https://github.com/oneincase/RetroBox/actions/runs/52552600041)拒绝摘要不符的 Windows Citra，本机复取也发现内部 DLL 已变化。[再取候选](https://github.com/oneincase/RetroBox/actions/runs/52553598733)发现 Linux PCSX-ReARMed 与索引不符。刷新索引请求并按索引日期区分下载缓存，仍需逐项核验摘要，另验证旧提交的成功运行被拒绝，并用本机 26 个核心临时组装 ZIP 回读比对。放行前在最终 SHA 对三端各两个真实发行包执行[回读检查](../prototype/scripts/core_provenance.py)，逐一对照 26 个核心、源码版本、补丁、许可和包摘要。macOS 以签名后暂存目录为比对基准，另核签名和公证。替换任一发行包应在签名前失败。真实六包尚未验收。

## P1-04 中断和低空间恢复

Linux AppDir、AppImage 和 macOS 应用包先在安装同卷准备完整候选，刷新文件并记录原件与候选的设备号和 inode，再通过一次系统交换切换。文件系统不支持时停止，不退回到分两次移动。解包、复制便携数据及 AppImage 前检查目标卷可用空间，预留 16 MiB 给元数据，实际写入仍可能因配额或其他程序占用而失败。

中断后先退出应用，另存新进度。使用独立的新版可执行文件运行 `retrobox --restore-update "/绝对路径/RetroBox.AppDir" "/绝对路径/.retrobox-rollback-本次编号"`。AppImage 传文件本身，macOS 传 .app 目录。两个参数必须同级，恢复目录需含 exchange-v1 和 previous。按原件身份确认交换方向，尚未切换或已恢复时保持原状，身份不符则拒绝。恢复后候选留在 previous，勿按目录名称盲目覆盖。

本机模拟交换前后中断、重复恢复和旧记录误用。另在临时目录交换后对测试进程发出 SIGKILL，用实际调试程序连续恢复两次，两份样本都完整。另在独立 160 MiB APFS 测试卷上，RC1 数据复制开始后占用剩余空间，实际触发 ENOSPC（错误 28），目标未发布，源目录 512 个文件均保留。释放测试占用后重试，512 个文件逐字节一致。仍须在发行包上验证物理断电、程序切换阶段写满、外盘及重新读档。

Windows 构建在安装卷预检候选和旧文件备份容量。逐文件刷新副本后才发布 `.retrobox-pending-v1`。发现标记先退出应用，保留同级回滚目录和原更新包。安装版重新运行同一安装包并选择相同目录，助手会先恢复未完成的操作。便携版把同一个 ZIP 解压到另一空目录，从新解压的 RetroBox 目录执行 `install-helper.exe recover "D:\RetroBox"`（参数为中断的绝对安装路径），等待返回 0 后检查旧程序和存档，再重新升级。不要直接删除标记。助手只按与包清单吻合的相对路径恢复，用移动和硬链接复用已落盘的原件，未通过核对时停止。若原包不匹配或备份丢失，应保留现场并从独立备份迁移。

[Windows NTFS 写满验收](../prototype/scripts/test-windows-ntfs.ps1)在 Windows CI 新建 160 MiB VHD，限定磁盘 ID、容量、盘符与唯一卷标。助手在替换前实际写入并刷新 2 MiB 恢复预留文件，恢复时先验证日志和清单再释放预留。测试在替换完成后写到系统报告 ERROR_DISK_FULL（112），进程退出前不执行清理。卸载并重新挂载卷后由新进程恢复两次，要求旧程序和用户档一致、新增 DLL 撤销、待恢复标记清除，移除填充文件后能再次升级。[Windows 原生作业](https://github.com/oneincase/RetroBox/actions/runs/52654976755/job/162949147839)已核对错误 112、卷重挂载、两次恢复、数据核验和再次升级成功，NSIS 与便携回归均通过。该场景未切断物理供电，仍需断电和真实签名包验证。

[助手回归](../prototype/scripts/windows_install.rs)覆盖未完成提交的进程退出、错误清单、恢复中断、重复恢复与注入 StorageFull。签名版仍须在隔离设备复测系统卷写满、断电及被占用文件。

## 先保护旧版用户

公开 RC1 对应 `68ba877a`。本次在 `c9a925a` 上复核并修复存档路径。[更新器](../crates/retrobox-app/src/updater.rs) 已修复下列 Linux 路径，实包与首跳迁移仍阻断放行。所有故障注入均在临时样本上进行。

| 风险 | 本轮代码证据 | 关闭条件 |
|---|---|---|
| P0-01 Linux 便携升级丢档 | 顶层及 usr/bin 下的 data 和 portable.txt 在替换前复制校验，保留完整旧目录。重复升级、启动命令失败恢复、外部数据与冲突中止均已回归 | 实测外盘、XDG、断电恢复与进程启动后崩溃，重启读档并逐字节核对 |
| P0-03 Linux 误搬共享目录 | 限定 RetroBox.AppDir/usr/bin/retrobox 并检查启动器和桌面文件。共享前缀、内部自定义根和链接拒绝用例通过 | 用发行包验证独立目录、系统共享目录与同级文件不受损 |
| P0-02 Wii U / PSV 旧档覆盖 | [桌面退出](../crates/retrobox-app/src/ui_io.rs)捕获失败时取消退出并提示重试，启动刷新失败时阻止旧档恢复。[目录恢复](../crates/retrobox-save/src/scoped_dir.rs)拒绝空快照，直到标记提交才清理旧目录。两平台均注入备份受阻与标记替换失败，确认保留原进度且可重试 | 中英文错误状态已用无头界面测试。待签名包实机确认提示可见并在两台设备上读档 |

**[RC1 首跳迁移步骤](rc1-migration-v1.0.md)**。从 68ba877a 直接编译旧更新器源码，用临时密钥签署稳定版 0.3.1 和 Beta 0.3.1-rc.2，通过本地 HTTP 测试入口均返回最低版本错误。未替换公开频道。实际调试程序在稀疏文件需求超过可用空间时拒绝复制，移除样本后重试成功，重复迁移拒绝覆盖。[公开 RC1 游戏迁移实测](rc1-migration-v1.0.md)已覆盖两个 NES 样本，使用公开版核心进程生成快照和新版调试程序读档。仍须用正式签名包验证真实频道、GUI 保存与读档以及其他平台。

**首跳迁移必须单独验收。** RC1 自己执行安装，且 Beta 也查稳定源。[签名脚本](../prototype/scripts/sign-release-manifest.py)已把两频道最低更新器设为 0.3.1-rc.2，拒绝降至 RC1 或更早。下一候选须为含修复的 RC2 或更新版本。用旧版分别检查稳定、Beta 和镜像，确认报清单错误且无安装写入，发布说明同步给出手动路径。

RC1 用户先退出程序，独立备份整个数据目录（含便携标记、存档、偏好与库索引），保留旧程序。把新版本装到空目录，复制备份到对应数据位置后启动，核对游戏库和最新槽位，读档后另存再重启。失败时退出新版，保留新进度副本，恢复旧程序及升级前的数据副本，确认可读档后再恢复同步。

- P1-03 更新清单按系统、架构、安装模式和包类型匹配，兼容同类型旧键。缺包、错包和安装前拦截已有回归。正式签名包仍须单独验收。

- P1-01 使用系统 ditto 打包的模拟应用已验证 MoltenVK 链接与内容，拒绝越界、绝对路径和便携 ZIP 链接。本次再用项目更新器解包公开 RC1 的 macOS ARM64 ZIP，codesign 深度严格校验通过。Resources 中的 MoltenVK 链接指向 Frameworks，Apple M5 实测 Vulkan 计算和传输队列可用。内置 Java 21 和图标导出正常。用该解包副本再次跑通[两款 NES 游戏迁移](rc1-migration-v1.0.md)。仍须单独验收新签名包、系统首次打开及完整界面。

- P1-02 Windows [安装器](../prototype/scripts/retrobox.nsi)先在临时目录解包，再与便携 ZIP 共用[更新助手](../prototype/scripts/windows_install.rs)。非空未知目录、混合标记、目标链接和非受管顶层内容拒绝安装。按新包文件列表替换，旧目录的其他文件保留。安装目录旁的 `.retrobox-rollback-*` 下保留 previous 和 transaction.txt，失败时逆序恢复已替换文件，移除本轮新增文件。若记录为 recovery required，先复制备份和当前数据，按中断恢复步骤核对本次更新包并恢复，不能把 previous 当作完整安装目录。
- [Windows CI 用例](../prototype/scripts/test-windows-install.ps1)使用临时 NSIS 包和模拟启动程序，覆盖首次安装失败、重试、升级后段 DLL 被占用、界面探测异常、恢复及再次升级。另有便携更新原生进程测试。本机已编译模拟安装包并检查内部路径，使用临时样本验证两种模式下错版回滚、重试和额外文件保留。放行前还须在普通账户中文路径用最终签名包验证快捷方式、卸载、低空间、断电和恢复后重启读档，检查目录内额外 ROM、配置、工具及存档字节。

- P1-06 Unix 和 Windows 的核心启动入口在等待旧核心保存超时后返回可重试错误。修正最后一个回收任务退出与新任务注册的竞态。双任务占用同目录满四秒触发超时，其他目录及释放后重试通过。实机仍须单独验收。

- P1-05 退出游戏或应用时等待电池存档写入。失败时保留暂停的核心并提示重试。模拟目录不可用和连续两次替换失败，确认旧档不变、新档分别留在 .srm.pending-*，重试成功。待实机核对提示和暂停恢复。实机仍须单独验收。

- P1-04 应用包和 AppImage 使用独立同卷暂存及回滚目录，启动命令失败时恢复旧版。已验证模拟应用恢复和 AppImage 已有备份保护。安装前再次核验包摘要和长度。新进程在读取用户数据前核对版本、显示窗口、进入事件循环，45 秒内未返回指定退出码则恢复旧版。回滚目录的 phase 记录探测、恢复状态。本机实际调试程序正确版本返回 42，错版返回 1，临时 AppDir 进程返回 0 时恢复旧版。仍缺断电恢复、低空间及正常启动后崩溃实测。正式签名包仍须单独验收。

- P1-08 手柄切换经现有核心队列执行，成功后才回写偏好。模拟等待期间连续切换及会话重置，确认只保留最后请求且旧会话无法清空新请求。待无响应核心实机验证交互和失败提示。 实机仍须单独验收。

## Windows 回归与 P1-06 等待截止时间（2026-12-29）

[a8391f3 的 Windows 结果](https://github.com/oneincase/RetroBox/actions/runs/52539078325/job/162551865864) 中，P0-04 串行全量中的视频用例和三次独立重跑均通过，三次均完成分批光流与插帧，另有逐字节一致性与便携更新复制测试通过。仍需 Windows 实体 GPU。

本轮唯一失败为 P1-06，启动已返回超时但未满四秒。现改为每次唤醒都重新核对单调时钟与存档占用，保持四秒断言。修复后本地工作区 589 通过、0 失败、98 忽略，待最终 SHA 三端复验。

## P0-04 软件适配器光流提交（2026-12-29）

[107a2b3 的 CI](https://github.com/oneincase/RetroBox/actions/runs/52536055419) 中 Windows 主机上的 Android 模块 46 项全通过，原 17 项失败已消除。Windows DX12 软件适配器在两次超分提交后退出 2173，串行和独立测试均复现。暂未取得原生转储，不能确定根因。

- CPU 适配器的粗光流改为每批最多 16 行并等待完成，保持搜索范围与分辨率。Metal 上 39×37 样本分批和单次输出逐字节一致。本地工作区 589 通过、0 失败、98 忽略。待 Windows 串行及三次独立回归、实体 GPU 验收。
- 同轮 macOS 模拟线程停止测试超过 120 毫秒，本机单项连续 40 次通过，保留原阈值并复跑远端。

## Windows 主机上的 Android 存储回归（2026-12-29）

[414063e 的 Windows 日志](https://github.com/oneincase/RetroBox/actions/runs/52532479338/job/162529362330) 已通过严格编译、便携更新原生复制与回滚、DX12 软件适配器视频重跑。Android 模块在游戏导入、存档和传输用例中有 17 项失败。导入提交前已释放标题文件句柄，存档与冲突副本在 Windows 刷新已提交文件，Android 继续同步父目录。macOS 本地全量 588 通过、0 失败、98 忽略。待 Windows 全量复跑，实体机读档仍须另验。

## 本机 macOS 与远端 CI 分工（2026-12-30）

本机预取时 61 个锁定输入有 26 次未通过，包含上游 ZIP 摘要变化。新增按现有锁文件从 Actions 缓存离线导出与导入的检查。缺项、篡改或缓存附带的额外文件均不得进入交接包。未修改核心版本。

按[本机交接步骤](desktop-release-readiness-v1.0.md)执行。默认推送和发布不再占用 GitHub 托管 Mac。对错误版本、目标提交、草稿状态、资产集合、摘要和 ZIP 内核心不一致均有拒绝测试。实际仓库中的旧 Beta 草稿也未被选中。[本机 DMG 与 app.zip](rc1-migration-v1.0.md) 用现有核心和 ad hoc 签名完成 4 组跨版本读档，尚未用最终候选草稿验收交接。[Android 远端证书检查](https://github.com/oneincase/RetroBox/actions/runs/52661715015)已用新密钥生成证书请求并核对指纹，未发布安装包。

## 三端回归复核（2026-12-30）

[2a63809 桌面 CI](https://github.com/oneincase/RetroBox/actions/runs/52654976755) 的 Windows、Linux、文档通过。macOS 15 因托管 ARM64 容量不足取消，未执行测试。手动调度可指定 macos_runner 为 macos-26，保留 ARM64、Rust 版本、拒绝警告、全目标检查和全工作区测试。当时默认推送与发行检查仍为 macos-15。不得将排队取消视为通过。

[48f35d9 的 macOS 26 作业](https://github.com/oneincase/RetroBox/actions/runs/52657246745/job/162956566173)严格编译通过，测试仅模拟线程停止一项超过 120 ms。同期 Windows、Linux、文档通过。将 [模拟线程测试](../crates/retrobox-emulator/src/sim_thread.rs)的墙钟上限改为调用返回后才释放模拟核心，5 秒看门狗防止死锁，检查等待至少 30 ms、发送 Quit、移交句柄及随后完成。生产逻辑不变。本机连续 50 次通过，未据此认定 UI 响应时间达标。

本机 ARM64 严格编译和全量测试通过。实际加载 26 个核心库，检查 28 个平台及街机备选路由。开发库复验不替代最终发行包。

在 48f35d9 的 macOS ARM64 开发核心上分别运行 `measured_worker_soak` 600 秒。BabelBlox 固定按键序列接收 36,057 帧，画面变化 9,451 次，平均接收 60.09 FPS，队列缺帧 0，进程 RSS 峰值 15,680 KiB。Nova the Squirrel 无输入接收 36,058 帧，平均 60.10 FPS，队列缺帧 0，画面只变化 1 次，仅作静置样本。两组仅测核心进程，未测窗口呈现、音频及实体手柄。

## 冻结候选前

1. [修复前的 Desktop CI](https://github.com/oneincase/RetroBox/actions/runs/52524966353) 中 Linux 和文档通过，Windows 失败，macOS 取消。本轮将 [LAN 枚举](../crates/retrobox-android/src/netplay_lobby.rs#L40) 的可变变量限制在 Unix 分支，针对先前的 Windows unused_mut 报错。[复跑](https://github.com/oneincase/RetroBox/actions/runs/52529061505)中 macOS、Linux、文档通过，Windows 暴露桌面 netplay_session 四处同类告警，已补平台限定。P0-04 增加独立重跑。核对日志中适配器及 `upscale and MCFI verified`，若无后端提前返回则不计为 GPU 验收。[第二轮 Windows](https://github.com/oneincase/RetroBox/actions/runs/52531295164/job/162525144010) 独立重跑已见完成标记，使用 Microsoft Basic Render Driver（DX12、CPU）。全量检查在联机测试导入处失败，已限定 Unix。仍需串行全量和 Windows 实体 GPU 证据。
2. 最终发布 SHA 上核对本机 macOS 结果及 Windows、Linux、Android 远端 CI。Beta 跳过内置桌面 CI，仍需独立核验。
3. GitHub [公开 RC1](https://github.com/oneincase/RetroBox/releases/tag/beta-latest) 为 Latest、prerelease=false，另有空的同名草稿。实取[稳定清单](https://github.com/oneincase/RetroBox/releases/latest/download/release-v1.json)返回 beta / 0.3.1-rc.1，[稳定客户端会拒绝](../crates/retrobox-app/src/updater.rs#L369)。先归档 RC1，核对两条 Release 的 ID 和标签指向，修正预发布标记，复验无稳定版时的提示。下一轮 Beta 核对标签实际 SHA 和资产。正式版只从验收 SHA 创建 v0.3.1 草稿，签收后再设 Latest。
4. [原审计第 3 节](pre-release-code-audit-v1.0.md)逐项补关闭证据。P1-01 至 04 覆盖 macOS ZIP 软链接、Windows 便携目录清理、安装模式严格匹配和回滚失败。P1-05 至 09 覆盖 SRAM 写入报错、旧核心保存完成、同步账户切换一致性、手柄切换 UI 等待及核心来源固定。未逐项重做故障注入。

## 放行证据

- **部分通过，仍阻断放行**。见[Android 与 PC 跨端存档验收](cross-platform-save-acceptance-v1.0.md)。Android 模拟器与 macOS 的 NES 同版和跨版往返通过，自动胜出和原生目录槽 100 已有回归。Windows、Linux、物理手机、独立离线时钟偏差及其余平台实机读档待验收。

- 桌面六包逐包验证全新安装、覆盖、失败恢复和重启读档。包括 macOS 签名与公证状态、Windows 普通用户中文路径、Linux Wayland/X11。核对 26 核心 ABI、来源摘要、许可、对应源码及包内敏感文件。按计划完成三端各 28 平台每项至少 10 分钟，共至少 14 设备小时。补双机 HTTPS WebDAV 冲突与恢复、实体手柄和音频、真实库冷启动、跨端联机及高风险核心回归。
- [README](../README.md) 和[官网](index.html)已更新至 `0.3.1-rc.2`（`beta-latest`，桌面六包 + Android 正式签名 APK 下载与 RC1 手动迁移指引）。`v0.3.1` 正式版（`Latest`）仍需补齐中文/英文稳定版发行说明并建议候选观察期；当前每次公开发布后重下七包复验签名、摘要、`beta` 频道与官网链接。
- Android 在主 CI 验证单核心调试 APK 和仪器测试 APK。发布流程按桌面版本名覆盖本地默认值，以基数加发布运行序号生成版本码，独立构建并校验 26 核心 APK 和 AAB，签名清单加入 APK。单独调用 Gradle 时[默认版本](../platforms/android/app/build.gradle#L3)仍为 9 / 0.3.1-a6-rc.1。按已分发最高版本递增，确认长期签名与旧证书兼容性。已配置[签名作业](../.github/workflows/android.yml)所需三项 Secrets 与证书摘要。旧本地 QA 包证书不同，不能直接覆盖。先备份并验证可恢复，切勿卸载唯一存档所在的测试包。用最终 26 核心签名 APK/AAB 验证升级、符号和许可，已有小米 15 Debug 包 Wii U 汉化、Mod、虚拟按键及性能抽测记录。签名包仍须补 16 KiB 页真机、相机拒权和双向扫码、Wii U 回归、3DS / PSV 操作及长时热稳。
- Android [Ruffle 网络补丁](../prototype/scripts/ruffle-libretro-android.patch#L267)对原为 HTTP、尝试升级 HTTPS 的请求，在传输错误时可用原方法及请求体重试明文 HTTP，并记录完整 URL。建议禁止 POST 自动降级和重发，默认关闭明文回退，日志移除参数，测试断网和证书错误。此项为静态发现。

## 本轮验证范围（2026-12-30 更新：`0.3.1-rc.2` 公开预发布与官网更新）

- 核心归档与门禁：`RetroBoxCore` `cores-v2026.12.30-rc.1`（提交 `0f1b4dc9fb37d1fb2966a97d5b99d9b77e89bb11`）已由 Draft 切换为公开预发布（`isDraft: false, isPrerelease: true`）并更新公开归档说明与 SHA-256 清单；四端归档与[版本锁](../prototype/scripts/core-release-v1.json)通过 [`core_release.py`](../prototype/scripts/core_release.py) `--check-lock --check-remote --require-all` 与回下载核验。
- 统一预发布验收与跨平台验证：[`pre_release_accept.py`](../prototype/scripts/pre_release_accept.py) 串接核心锁/远端校验、5 项 Python 门禁测试、`check-docs.py`、Shell/`actionlint`/`git diff --check`、`-D warnings` 工作区检查与测试、macOS 26 核 ABI 探针、WebDAV HTTPS 三阶段轮换、macOS 私签包（`--macos-signing private`）、CrossOver Windows 阶段校验（`--windows-crossover-dir`）、Linux 显式跳过标记（`--skip-linux`）与 Android `0.3.1 / 11` 签名成品校验。`7a6bc93` 轮全量 Rust 测试 **607 passed, 0 failed, 99 ignored**（37 个测试二进制）；Python 门禁 **46 passed**（11+8+5+13+9）；`check-docs.py` **66 篇 Markdown 0 断链**；macOS `5200548` 私签包（`Signature=adhoc`、内置公钥 `--verify-release-build` 与 `rc1_migration`）通过；Windows `0.3.1` 交叉编译产物在 CrossOver `RetroBoxQA`（`win10_64`）通过 `--verify-release-build`、1280×720 GUI 启动（Apple M5 Vulkan + Slint 软件，识别 `核心 28/28`）、全 26 `.dll` ABI 探针、`windows_install_tests.exe`（`1 passed, 0 failed, 1 ignored`）、`updater::tests` 12/13（仅 1 项因 Wine 瓶缺 `rustc` 报 `NotFound`）及 `fceumm`/`melonds`/`gambatte`/`mgba`/`snes9x`/`genesis_plus_gx`/`ruffle` 实核存档往返（`freej2me` 经 `javaw` 读取 `Status 1` 后在无头 Wine AWT 管道超时、macOS `makensis` 报 `bad_alloc` 改以便携目录复测）；Android 小米 15 真机 `10 -> 11` 原地升级保档通过；Linux 本轮跳过。
- `0.3.1-rc.2` 公开预发布与官网同步：在提交 `7a6bc937a7e9b5437deb210129d5622707024e6f` 通过 [联合发布 CI `52697524856`](https://github.com/oneincase/RetroBox/actions/runs/52697524856) 构建并签发全部 7 项分发包（macOS arm64 DMG/app.zip 本机暂存私签、Windows x86_64 NSIS/便携 ZIP、Linux x86_64 AppImage/tar.gz 与 Android ARM64 `versionCode 13` 官方签名 APK）及 `release-v1.json`（`channel: "beta"`, `min_updater_version: "0.3.1-rc.2"`），清理失效 RC1 资产、空草稿及内部交接草稿后更新 [`beta-latest`](https://github.com/oneincase/RetroBox/releases/tag/beta-latest) 并对齐 Git 标签指向 `7a6bc93`。通过 `sign-release-manifest.py --verify` 与 HTTP 200 / `Content-Length` 逐项复核 7 个公开下载地址（`releases/latest` 保持未设正式版，按规范避免以 Beta 包覆盖稳定源）。已同步更新 [README](../README.md)、[官网](index.html)、[官网部署说明](website-deployment-v1.0.md) 与 [状态文档](kickoff-status-v1.0.md)。正式版 **`v0.3.1` (`stable` / `Latest`)** 仍待补齐物理 `16 KiB` 页 Android、Windows 原生硬件 NSIS/FreeJ2ME、Linux 实机验收（本轮跳过）、macOS 是否公证决策及最终提交签收后方可推进。
