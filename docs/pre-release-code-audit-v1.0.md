# RetroBox 桌面正式版发布前代码审计 v1.0

审计基线为本地 `main` 的 `08c1577d11f28be5c4db410b348927878ae80e3b`，应用基线 0.3.1。此次只审计，没有修复代码、改动发布设置或操作发布任务。下文行号均对应此提交。本文是审计证据，项目进度仍以[开工状态](./kickoff-status-v1.0.md)为准。

## 1. 放行结论

**暂缓正式版，暂停扩大 Beta 测试范围。** 有两条已经复现的数据丢失路径，另有一条 Linux 安装目录误判路径和一项未关闭的 Windows 测试失败。旧版客户端执行更新时使用旧版自己的安装逻辑，新包中的修复不能保护用户第一次升级。首批用户的迁移方案是放行条件之一。

| 优先级 | 数量 | 本报告的处理标准 |
|---|---:|---|
| P0 | 4 | 含数据丢失、误替换非应用目录或强制 CI 失败。修复或可靠隔离后重新验证 |
| P1 | 9 | 影响更新可用性、存档可靠性、账户一致性、发布可追溯性或 UI 线程纪律。保留相关能力时需在正式版前解决 |
| P2 | 3 | 影响功能语义、维护和后续排障。明确支持范围或安排后续修复 |

证据区分为**复现**（本机以真实项目函数和临时样本执行）、**远端**（GitHub Actions 原始结果）、**静态**（可追踪的代码路径，未宣称已发生线上事故）。复现均在独立临时目录，不读取玩家存档、不调用真实云账户，也未执行安装器。Linux 分支使用本机 macOS 文件系统运行，因此目录逻辑已验证，Linux 文件系统、打包和重启仍需原生复测。

## 2. P0 逐项证据

### P0-01　Linux 便携更新可以删除玩家数据【复现】

- [app_context.rs 110–119](../crates/retrobox-app/src/app_context.rs#L110) 以可执行文件所在目录识别 `portable.txt` 和 `data/`。[AppRun 125–142](../prototype/scripts/build-linux.sh#L125) 实际执行 `RetroBox.AppDir/usr/bin/retrobox`。[updater.rs 1042–1073](../crates/retrobox-app/src/updater.rs#L1042) 却只迁移 AppDir 顶层的两个名称，成功后删除外部临时回滚目录。
- 在临时目录构造 AppDir，程序同级放 `usr/bin/portable.txt` 与 `usr/bin/data/save`。用含 AppRun 和新程序的 tar.gz 调用 `apply_staged_package`，指定 LinuxTarball、上述数据根和程序路径。返回成功，新程序存在，样本存档和原标记不再位于原处，外部备份也已清理。现有测试 [updater.rs 1742](../crates/retrobox-app/src/updater.rs#L1742) 的标记在 AppDir 根，未覆盖真实识别布局。自定义数据根放在安装目录内部也有类似风险。普通 XDG 外置数据目录没有触发本样本。
- 修正应由应用与更新器共享同一安装布局解析结果。升级前识别实际数据根，若嵌套在待替换树内则先拒绝或迁出并完整验证，待新程序验证数据后再回收。不要仅按两个固定名称迁移。
- 验收覆盖 AppDir 根、usr/bin 同级、XDG、内部自定义数据根和外盘。比较升级前后的样本字节、槽位、偏好、库索引和便携模式。模拟迁移中断、重启失败及第二次尝试，至少保留一份可恢复的完整副本。

### P0-02　Wii U / PSV 原生存档入库失败后，下次启动可能用旧进度覆盖磁盘【Wii U 路径复现，PSV 共用逻辑】

- [ui_io.rs 1423–1448、1563](../crates/retrobox-app/src/ui_io.rs#L1423) 退出时只处理成功或丢弃错误。下次启动 [731–739](../crates/retrobox-app/src/ui_io.rs#L731) 忽略磁盘刷新失败，仍会在 [784](../crates/retrobox-app/src/ui_io.rs#L784) 进入恢复。[scoped_dir.rs 564–593](../crates/retrobox-save/src/scoped_dir.rs#L564) 发现摘要不同便恢复库内版本，恢复成功后 [493–495](../crates/retrobox-save/src/scoped_dir.rs#L493) 删除被替换的旧目录备份。
- 使用与仓库测试相同的合成 Wii U 目录结构和 LocalFolderProvider，写入 `first` 并正常入库，随后磁盘内容改为 `second`。在临时样本中让备份目录不可创建。依次调用退出捕获、启动刷新、启动恢复。实际结果依次为 `Ok(true)`（首次）、`Err`、`Err`、`Ok(true)`，最终读取到 `first`。无需接入 WebDAV 即可复现。
- 任何读取、备份、打包或入库失败都应阻止自动恢复旧状态和继续云端覆盖。保留原目录，显示失败原因并允许重试。根据上次成功标记、磁盘和存档库三方摘要判断变更方向，两边都变则提示冲突。恢复前需要可独立找回的备份。
- 验收覆盖两平台、正常退出和直接关闭、只读目录、备份失败、磁盘空间不足、断电遗留及云端同时变化。失败时最新磁盘内容必须逐字节保持，恢复写入条件后应能成功重试。

### P0-03　Linux 更新器可能替换整个共享安装前缀【复现】

- [updater.rs 890–923](../crates/retrobox-app/src/updater.rs#L890) 对 `<prefix>/bin/retrobox` 直接推导出整个 prefix，使用 `usr` 父目录名也会放宽 AppDir 判定。[725–734](../crates/retrobox-app/src/updater.rs#L725) 对推导出的目录整体改名后部署。
- 临时样本 `custom/bin/retrobox` 与 `custom/other-app`，数据根位于外部。调用返回成功，原目录的 `other-app` 消失，在 `updates/0.3.2/install.rollback/other-app` 找到。这个样本有备份，属于错误搬移，不能等同于永久删除。可写的共享前缀受到影响。
- 仅支持带明确安装清单、规范路径和归属标识的独占 AppDir。拒绝未知布局、共享前缀、根目录及危险的父子目录关系；系统包管理器安装应交由原渠道升级。
- 验收要求非托管安装在第一次写入前拒绝，其他文件位置和内容保持不变。真实 AppDir 正常升级且可恢复。

### P0-04　Windows 视频测试进程异常退出【远端】

- [Desktop CI 52000737599](https://github.com/oneincase/RetroBox/actions/runs/52000737599) 对应 `b8542e0`。Windows 串行执行 `retrobox-video --lib` 进程以 2173 退出，日志中未完成的测试为 [portable_wgpu_pipeline_executes_upscale_and_mcfi](../crates/retrobox-video/src/enhance/mod.rs#L430)。Linux 和文档任务成功，macOS 取消。未取得原生崩溃转储，不能断定是驱动、着色器或程序缺陷。本地 HEAD 到该提交之间没有修改 retrobox-video。
- [Beta 52000739216](https://github.com/oneincase/RetroBox/actions/runs/52000739216) 是独立任务，检查时仍在构建。该次执行使用旧工作流，不能作为新门禁已在云端通过的证据。
- 建议在同款 Windows runner 重放完整串行测试和单项测试，记录实际 adapter、后端、驱动、设备创建与首次提交阶段；比较软件适配器与实体 GPU。保留失败日志和原生转储，禁止改为忽略或允许失败。若未取到 adapter，[432–436](../crates/retrobox-video/src/enhance/mod.rs#L432) 会提前返回，绿色结果也需注明是否实际执行了 GPU 路径。
- 放行要求最终候选 SHA 三端成功，问题在重复运行中关闭，至少一次真实 Windows GPU 运行有证据。

## 3. P1 风险与验收

| 编号、证据 | 发现与位置 | 修复及回归标准 |
|---|---|---|
| P1-01 复现 | macOS [构建脚本 86–91](../prototype/scripts/build-macos.sh#L86) 创建 MoltenVK 相对软链接。[ZIP 解包 666–693](../crates/retrobox-app/src/updater.rs#L666) 把所有非目录当普通文件。用发布同款 ditto 打包模拟 .app 后调用解包函数，得到普通文本 `../Frameworks/libMoltenVK.dylib`，`is_symlink=false`。JRE 也包含软链接。未断言真实签名检查必然失败 | 保持包结构、签名资源和链接语义，限定链接目标在包内。对真实发布 ZIP 解包后检查链接、codesign、冷启动、Vulkan 与 JRE。通过前优先提供经验证的 DMG 手动安装 |
| P1-02 静态 | Windows 便携版 [updater.rs 291–307、949–962](../crates/retrobox-app/src/updater.rs#L949) 对未知路径默认按便携处理，用 robocopy /PURGE 同步，成功后先删备份再启动。[微软命令说明](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/robocopy)确认该选项会删除目标中源没有的项目。未证明目标目录独占 | 使用安装清单只替换受管文件，未知布局禁止自动替换。新版本确认启动后再删备份。测试同目录有额外 ROM、配置和工具、中文路径、文件被占用及启动失败 |
| P1-03 静态 | [updater.rs 319–355](../crates/retrobox-app/src/updater.rs#L319) 允许跨安装模式选包，但 [995–1104](../crates/retrobox-app/src/updater.rs#L995) 仍按原模式执行。缺 AppImage 时可能把 tar.gz 复制为可执行文件。发布工作流现要求六包齐全，主要影响旧版、镜像和不完整清单 | 精确匹配 OS、架构、模式与 kind，缺项拒绝。逐项删除或交换六包记录，确认无写入且旧程序可继续使用 |
| P1-04 静态 | [目录替换 718–760](../crates/retrobox-app/src/updater.rs#L718) 先把 data 移入新树，后续迁移失败可能删除已移动的数据。文件和目录备份用 rename 跨挂载点会失败，且恢复错误被忽略。[Rust rename 约束](https://doc.rust-lang.org/std/fs/fn.rename.html)。[启动流程](../crates/retrobox-app/src/bindings/updater.rs#L291) 没有新进程健康回执 | 备份放在目标同卷，复制并核验受保护数据，记录事务阶段。保留上一份可启动版本。逐阶段注入失败并重启恢复，覆盖外盘和低空间 |
| P1-05 静态 | [ui_io.rs 256–270](../crates/retrobox-app/src/ui_io.rs#L256) 的 SRAM 持久化不返回错误，创建目录、写入或改名失败后仍可正常退出。即时存档成功不能证明电池存档已保存 | 返回分阶段错误，保留可恢复的临时文件，UI 明确提示并允许重试。对目标不可写和改名失败验证旧档完好、新档可找回 |
| P1-06 静态 | [core_process.rs 1670、1917](../crates/retrobox-emulator/src/core_process.rs#L1670) 两个启动分支忽略旧进程保存回收器等待结果。[lifecycle.rs 261–288](../crates/retrobox-emulator/src/core_process/lifecycle.rs#L261) 超时会返回 false。极慢退出时新核心仍可使用同目录 | 超时后阻止新核心写入，允许取消或重试。在旧回收任务持有目录超过 4 秒时验证第二个进程没有使用该目录 |
| P1-07 静态 | [bindings/sync.rs 453–499](../crates/retrobox-app/src/bindings/sync.rs#L453) 先更新全局凭据，再异步保存地址、用户并提示成功；[prefs.rs 337–369](../crates/retrobox-app/src/prefs.rs#L337) 丢弃写入错误。换账户时中断可能留下旧地址与新凭据组合。手动替换存档口令也没有在此路径迁移既有密文 | 按账户隔离凭据，切换前验证配置，持久化失败回退；更新口令前验证旧档可读并完成可恢复迁移。模拟凭据第二次写入失败、配置只读、快速退出和重启，检查旧账户仍可用 |
| P1-08 静态 | [navigation.rs 1334–1356](../crates/retrobox-app/src/bindings/navigation.rs#L1334) 手柄类型切换回调持偏好锁调用 [runtime.rs 902–910](../crates/retrobox-emulator/src/runtime.rs#L902)，远端分支在 [core_process.rs 2323–2339、2395](../crates/retrobox-emulator/src/core_process.rs#L2323) 同步等待，超时上限 3 秒；即使切换失败仍保存选项 | 移至现有有界核心任务队列，按会话与端口合并，成功后事件循环回投再写偏好。注入无响应核心，确认界面可用、失败恢复原选择 |
| P1-09 静态 | [三端构建脚本](../prototype/scripts/build-cores-macos.sh#L86)使用 Buildbot nightly/latest，另见 [Windows](../prototype/scripts/build-cores-windows.ps1#L110)、[Linux](../prototype/scripts/build-cores-linux.sh#L87)。[cores-ci.yml 664–667](../.github/workflows/cores-ci.yml#L664) 获取 continuous 工具直接执行。可复用其他运行的核心包，但当前预检只检查 run ID 形式。相同代码不保证相同核心输入 | 固定上游版本和批准的摘要，保留实际核心、补丁、许可证、源码和工具清单。对复用包核对工作流、提交、成功状态与摘要。正式版应复验最终包内文件，不能只复验打包前目录 |

## 4. P2 与维护项

1. **同步范围**。[同步全部 585–615](../crates/retrobox-app/src/bindings/sync.rs#L585) 只枚举本地槽位，空设备无法借该操作获取只有远端存在的槽。若产品仅承诺同步已有本地槽，明确界面文案；否则增加远端盘点与合并验收。启动前按已知游戏和槽位检查是另一条路径。
2. **退出持久化**。[事件循环结束 334–342](../crates/retrobox-app/src/bindings/mod.rs#L334) 等待脏游戏库保存，未发现与偏好写入线程对应的完成屏障。最后一次频道、映射和设置变更可能未落盘。增加带超时的刷新和错误回执。另将 [prefs.rs 371–390](../crates/retrobox-app/src/prefs.rs#L371) 对全部游戏目录执行的 canonicalize 从添加、移除回调移到后台，以断开的网络卷测试响应。
3. **工具链债务**。Clippy 降级为告警扫描，日志有 150 个不同的工作区源码定位，包含帮助提示和测试，并非 150 个独立缺陷。优先补齐公开 unsafe 接口的安全契约，单独处理 Cargo 报告的 block 0.1.6 未来兼容提示。不要为了清零而批量关闭规则。

## 5. 依赖、签名及交付边界

- 对照 [RustSec 公告库快照 bc59f0e](https://github.com/RustSec/advisory-db/tree/bc59f0e1a3b483937cc168f612e1fee83e0216ec) 的 crates 条目，按 Cargo.lock 的包名和版本，使用 Rust semver 比对 patched 与 unaffected 条件，排除已撤回公告，再用 cargo tree 查看依赖路径。环境没有 cargo-audit，本次为定向版本筛查，不替代完整的依赖审查，也未覆盖外部核心、Java、驱动及打包工具的二进制依赖。
- 命中 **7 条非 informational 公告的版本范围**，不等于发现 7 个可触发缺陷。zip 4.6.1 出现在 app、emulator、library。相关编号为 RUSTSEC-2026-0367、0368、0369、0429、0545、0548。当前三个 crate 显式关闭默认功能并使用 deflate，仓库 Rust 源码检索没有发现调用 ZipStreamReader 或通用 .extract()。应对目标平台特性、实际调用路径和自定义解包另做回归，评估迁移至符合全部修复范围的版本。[zip 公告目录](https://github.com/RustSec/advisory-db/tree/bc59f0e1a3b483937cc168f612e1fee83e0216ec/crates/zip)
- retrobox-sync 经 spake2 依赖 curve25519-dalek 4.1.3。[RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620.html) 对该系列涉及特定 x86_64 后端和 nightly 条件。工作流声明 Rust 1.97.1，未确认标准发行构建满足触发条件。保留实际构建参数和工具链记录，跟踪上游修复，不自行修改密码算法。
- 另外出现 8 个不再维护的包名，共 11 个版本匹配项。包括 bincode、chrono、paste、pin-utils、ttf-parser、zbus_names、zvariant、zvariant_derive。按直接与间接依赖分别安排替换。
- [发布流程](../.github/workflows/release.yml) 在本地版本对 stable 增加同提交 CI、签名和草稿步骤。发布清单签名与系统代码签名是两个验收点。[macOS 脚本 129–135](../prototype/scripts/build-macos.sh#L129) 无身份时尝试 ad-hoc 并忽略错误，没有本次正式包的 Developer ID、公证或 Gatekeeper 验收证据。Windows 安装包亦需从真实下载路径确认签名与系统提示。核对每个分发核心及运行库的许可证、来源和随附材料，不能从 ABI 成功推断分发审查通过。
- 已跟踪文件按常见 ROM、存档、密钥及构建产物扩展名筛查，匹配到仓库明确允许的两个 freebios 文件。未扫描完整 Git 历史或对全部内容作秘密检测，不能据此证明无任何敏感信息。

## 6. 执行证据和覆盖限制

基线仓库 311 个已跟踪文件，9 个 workspace crate，135 个 Rust 文件共 76,341 行（含测试）、32 个 Slint 文件、14 个 Shell 脚本、4 个 PowerShell 脚本、7 个 Python 脚本和 4 个工作流。使用全工作区自动检查、跨模块调用链阅读和高风险路径故障注入。未对每一行、全部原生桥接和 23 份第三方补丁逐行认证。审计设备为 macOS arm64，rustc 1.97.1。

| 检查 | 本次结果 |
|---|---|
| `cargo check --workspace --all-targets --locked` | 通过，含上述未来兼容提醒 |
| `cargo test --locked --workspace --no-fail-fast` | 30 组结果，380 通过、0 失败、60 忽略 |
| `cargo test --locked -p retrobox-video --lib -- --ignored --test-threads=1` | 8 通过、0 失败、0 忽略。只代表本机图形环境 |
| `cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored` | 1 通过，检查 26 个不同核心库。没有加载真实游戏长跑 |
| `python3 prototype/scripts/verify-webdav-https.py` | 临时回环 HTTPS 服务，seed、interrupt 和 resume 三阶段通过，分别累计 3、4、5 次写入 |
| `cargo clippy --locked --workspace --all-targets -- --cap-lints warn` | 已运行，有告警。未作为零告警放行证明 |
| `prototype/scripts/test_release_gate.py`、actionlint、bash -n | 4 项发布脚本测试通过，4 份工作流和 14 份 Shell 语法通过 |
| 本机临时探针 | 链接实际项目库，复现 P0-01、P0-02、P0-03、P1-01。未向仓库加入探针或二进制文件 |
| 远端原生 CI | 旧提交 Windows 失败、macOS 取消、Linux 成功。当前本地提交未推送，未触发新 CI |

额外执行的环境测试单独计数，不抵扣默认测试中的忽略数。未实测真实密码库、两台物理设备、真实自托管服务、全平台游戏长稳、Windows 和 Linux 本地安装与卸载、全部六包跨版本升级与回退。未进行实际用户配置变更。完整发布验收仍应按[桌面发布前计划](./desktop-release-readiness-v1.0.md)执行。

## 7. 修复与复审顺序

1. **保护现有用户**。先保留独立备份和旧版安装包。对已有 Beta 单独说明风险，尤其 Linux 便携或自定义目录用户。未验证前不要让受影响旧版执行原地更新。优先验证独立目录手动安装、复制并核对备份、保留旧程序的迁移方案。旧版本所用的签名清单也要检查，不应依赖缺项触发不安全的跨包回退。
2. **先修数据一致性**。将两类存档和 Linux 两套目录样本转为默认自动化回归，加入应用退出、磁盘故障和恢复失败测试。确认失败时可以取回最新完整进度。
3. **并行处理原生平台差异**。定位 Windows 2173，验证 macOS ZIP 链接、Windows 便携更新、自定义安装位置和 Linux 双包。为每个安装模式建立独立的拒绝和回滚用例。修复 UI 同步等待及账户切换一致性。
4. **冻结候选**。记录最终 SHA、核心来源与摘要，跑三端 CI 和六包验证。以首轮旧包、修复后 Beta、RC 为起点做有备份的迁移演练，检查用户数据和回退能力。对没有证据的功能收缩支持范围。
5. **复审后再公开**。P0 全部通过回归，保留功能的 P1 有修复证据，真实安装包与更新路径通过，方可从草稿公开。只有文档、签名成功或一次构建成功均不足以放行。
