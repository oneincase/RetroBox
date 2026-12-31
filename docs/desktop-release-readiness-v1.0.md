# RetroBox 桌面正式版发布前计划 v1.0

按 [应用版本](../crates/retrobox-app/Cargo.toml) 以 v0.3.1 为目标。本文只定义执行顺序和放行条件，验收结果统一写入[开工状态](./kickoff-status-v1.0.md)。首轮基线为 [Beta 构建](https://github.com/oneincase/RetroBox/actions/runs/52000739216) 和[同提交 Desktop CI](https://github.com/oneincase/RetroBox/actions/runs/52000737599) 的 `b8542e0`。后续修复以新 SHA 重新取证。

## 1. Beta 出包当天先决定能否扩大测试

1. 发布负责人核对 [Release](../.github/workflows/release.yml) 的 preflight 输出、最终发布步骤及 GitHub 下载页。手动 Beta 应为 `beta-latest`、预发布、清单频道 `beta`，不应占用稳定版入口。首轮旧流程允许手动跳过签名，后续流程强制验签，必须实际下载并用内置公钥验证 `release-v1.json`。核对同一提交的本机 macOS 状态和 [CI](../.github/workflows/ci.yml) Windows、Linux、Android ARM64 结果。
2. **优先验证版本号。** 首轮旧包按 `0.3.0` 比较版本，保持原签名密钥。后续手动发布选择 `beta`，依次使用 `0.3.1-beta.1`、`0.3.1-rc.1`，正式版选 `stable` 和 `0.3.1`。核对应用内版本、清单与包名。旧包默认查稳定频道，需要提前试用时手动切到 Beta。新版 Beta 默认源同时检查正式版，自定义镜像只查指定地址。
3. 留存桌面六包和 Android ARM64 签名 APK 共七个安装文件的 SHA-256、大小、构建 SHA、核心来源及运行编号。公开 RC1 清单六项，本次清单七项，逐项核对下载地址、大小与摘要。新清单须包含 DMG，应用内 macOS 更新仍选 app.zip。保留本轮测试包，避免下一轮覆盖 `beta-latest` 后失去升级起点。
4. 建立反馈模板，收集系统与架构、版本、安装方式、核心、渲染后端、复现步骤、预期与实际结果、脱敏日志。禁止上传游戏、商业 BIOS、凭据和原始用户存档。发现存档丢失、启动崩溃、更新错误时暂停扩大测试。

### 本机 macOS 验收与发布包交接

1. 在可信的 Apple Silicon 主分支检出上运行 [ci-macos-local.sh](../prototype/scripts/ci-macos-local.sh)。默认只在本机执行 Rust 1.97.1 严格检查和全量测试。推送后用 `prototype/scripts/ci-macos-local.sh status` 将结果写回同一提交。没有常驻自托管运行器，外部 PR 不在个人 Mac 执行。
2. 冻结提交后、触发标签或手动发布前，在本机运行统一预发布验收入口 `python3 prototype/scripts/pre_release_accept.py --mode full`（校验四端 [核心版本锁](../prototype/scripts/core-release-v1.json) 完整性与草稿可用性、5 项 Python 门禁测试、`check-docs.py`、Shell/`actionlint`、Rust `-D warnings` 检查与全量测试、macOS 26 核心 ABI 探针、WebDAV HTTPS 轮换，并支持 `--macos-dist`、`--macos-signing private|notarized`、`--windows-crossover-dir`、`--skip-linux`、`--android-dir`、`--android-serial` 与 `--manifest` 串接成品包与升级验签），再运行 `prototype/scripts/ci-macos-local.sh stage 0.3.1`（先由 `core_release.py macos` 暂存锁定的 macOS 核心与 `freebios`，再执行严格检查与打包，Beta 使用完整版本名）。要求 Apple Silicon、Rust、Xcode 命令行工具、gh 和已锁定的 macOS 核心归档。脚本从干净提交打包并校验两个成品、内置更新公钥及签名，发布清单再由 [`sign-release-manifest.py`](../prototype/scripts/sign-release-manifest.py) `--verify --dist-dir ... --require-all-artifacts` 复验七项产物。另核对实际证书与公证状态（当前私签构建通过 `--macos-signing private`）。
   - 指定 `--windows-crossover-dir` 时，暂存目录需包含非空的 `RetroBox.exe`、26 个核心 DLL 和 `runtime_smoke.exe`。通过 `--pubkey-b64` 或 `RETROBOX_UPDATE_PUBKEY_B64` 提供公钥。缺公钥或探针时，快速模式记录 `PENDING`，完整模式记录 `FAIL`。两项验证均通过才记为 `PASS`。验收结束不会关闭整个 Bottle。
   - `--macos-signing notarized` 对解包的应用执行 `spctl -a -vvv -t execute`。发布签收仍需核对实际公证记录。
3. 脚本将两个包与来源记录存入 `stage-macos-版本-完整提交号` 草稿。该草稿仅用于交接，禁止公开。发布任务在 Linux 上核对唯一草稿、目标提交、三个文件名、长度、SHA-256、锁文件和 ZIP 核心清单。缺包或不匹配立即报告失败。Windows 与 Linux 直接复用 [RetroBoxCore 归档](../prototype/CORES.md)，核对核心提交和归档摘要。发布完成且复核后清理交接草稿。
4. 推送、PR 和联合发布均不请求托管 Mac。只有手动选择 CI 的 include_macos 或核心任务的 macos、all 才会请求托管 Mac，默认 remote 只构建 Windows 和 Linux 核心。

### Android 联合放行

- [日常 CI](../.github/workflows/ci.yml) 用独立目录构建含 FCEUmm 的 ARM64 调试包和仪器测试 APK，检查签名、16 KiB 对齐、入口符号和许可资产。构建仪器包不代表仪器测试已执行。
- [发布工作流](../.github/workflows/release.yml) 对 Beta 和正式版都要求 [Android 全量构建](../.github/workflows/android.yml) 成功。使用同一提交和版本名。versionCode 取固定基数（默认 9，可用仓库变量 `RETROBOX_ANDROID_VERSION_BASE` 提高）加发布工作流运行序号，同一次重跑沿用原编号。分发前核对高于所有已分发版本，禁止降低基数或发布旧运行。
- 在 Actions Secrets 中配置 `RETROBOX_ANDROID_KEYSTORE_B64`、`RETROBOX_ANDROID_KEYSTORE_PASSWORD` 和 `RETROBOX_ANDROID_KEY_ALIAS`，密钥口令不同时另配 `RETROBOX_ANDROID_KEY_PASSWORD`。在仓库变量 `RETROBOX_ANDROID_CERT_SHA256` 固定证书 SHA-256（小写、无分隔符），先运行 Android 的 `signing-check` 复核私钥。构建作业不接收密钥，独立签名作业验指纹、签 APK 和 AAB、复核签名与 APK 版本。核对长期证书与在用版本相同。用 26 核心的 com.retrobox 验收覆盖安装、存档、许可、符号及真机兼容性。
- 核对签名清单的 `android-arm64-apk` 文件名、长度和 SHA-256，验证 APK 签名和实际版本。仅 APK 随桌面包上传 GitHub Release。AAB、混淆映射、原生符号只保存为 Actions 构建产物。任一端未通过则暂缓整批放行。

## 2. 修复期间并行验收

| 负责人 | 测试环境与操作 | 放行证据 |
|---|---|---|
| 打包 / QA | macOS 15+ Apple Silicon，DMG 拖入安装、app.zip 更新。以真实下载文件测试首次打开，记录签名、公证、系统提示和最低系统版本 | 干净账户可按公开说明启动，发行说明准确描述签名状态 |
| 打包 / QA | Windows 10/11 x86_64，NSIS 安装、覆盖、卸载及便携 ZIP，覆盖中文和空格路径、普通用户权限 | 无开发环境也可启动，验证数据目录、卸载后存档保留及再次安装 |
| 打包 / QA | Ubuntu 22.04+ x86_64，Wayland 与 X11，AppImage 和 tar.gz，检查 GLIBC ≤ 2.35、运行库、中文字体、窗口拖拽 | 两种包均能启动、导入和退出，记录 AppImage 依赖及备用安装方式 |
| 模拟器 / QA | 每端按 28 个平台逐项选合法样本，各跑至少 10 分钟，覆盖冷启动、输入、音频、存档、退出、重开读档和跨核心切换 | 每行记录平台、核心、驱动、后端、时长和结果。无可复现崩溃、持续爆音或音画漂移。仅运行时间合计至少 14 设备小时 |
| 输入 / 图形 | 双手柄热插拔、焦点切换松键、按键录入、双马达。重点回归 Wii U 移动与视角、十字键、Mod、Metal Flow 开关及高刷，Vita、3DS、PSP、GC、PS2 和街机换核 | 记录设备型号和默认配置结果，增强功能异常需验证关闭后的恢复路径 |
| 存档 / 同步 | 使用独立测试账户和真实 HTTPS WebDAV，按[跨端存档验收方案](cross-platform-save-acceptance-v1.0.md)验证 Android 真机与 Windows、macOS、Linux 双向续玩，覆盖不同核心版本、离线重连、并发写入、备份恢复、移除设备及轮换 | 同一游戏同一存档仅最新有效版本自动胜出，两端实际读档、续玩、回传均成功。旧版可恢复，移除设备不能读取新数据。任一方向失败均阻断放行 |
| 发布负责人 | 解包核对 26 个核心、运行库、许可证、对应源码及补丁来源，排查本机路径、测试数据、ROM、商业 BIOS 和密钥 | 对照[第三方清单](../platforms/THIRD_PARTY.md)逐项留档，来源或分发条件未确认的组件先移除并同步调整支持范围 |

当前 macOS 与 Android 模拟器已跑通 NES 同版和跨版往返。签收时须另列模拟器、物理设备和空数据目录的结果，逐项核对 SAVE-01 至 SAVE-05。未覆盖项保留为待验收。若缩减首发范围，先调整默认配置、README、官网和发布说明，再重测受影响的包。本次 Android 与桌面同版放行，跨端存档互通须在联合放行前验收。S3、新核心和新增画质功能延至后续版本。

## 3. 冻结候选版并演练升级与回退

- 修复阻塞项后冻结代码、核心和依赖，候选版建议观察 48 小时，期间只接收发布阻塞修复。变更后重新验证受影响场景。桌面三端默认测试、Android ARM64 构建、文档检查、核心 ABI 探测及打包验证均须通过，环境限定测试单独记录。
- 用真实旧包和候选包在隔离环境验证升级。若无公开旧版，使用可复现的较低版本签名测试包，注明覆盖限制。稳定频道不接收预发布，Beta 切回稳定后能发现更高正式版，同版不重复提示。补测频道错配、签名错误、下载中断和文件损坏，失败后原版仍能启动。
- 逐种安装方式测升级前后游戏库、设置、手柄映射和存档。演练替换失败恢复及手动重装旧包恢复备份。旧版不能读取新数据时必须说明备份还原步骤。首发无旧稳定包时预备撤下下载与更高补丁版本。
- 正式版从已验收 SHA 推送版本标签或手动运行一次。核对同一 SHA 的四端 CI 和打包结果，打开 GitHub Releases 草稿，检查七包与签名清单、目标提交、说明和稳定版标记。验收通过后手动公开并确认 Latest。若已有标签，使用原标签工作流，避免重复创建。

## 4. 放行与发布后处置

发布负责人逐项签收证据。任何受支持安装方式无法启动、默认路径频繁崩溃、数据损坏、更新验签或恢复失败、分发材料缺失均阻断发布。其余问题需列出受影响环境、规避方法和跟进人。无证据的必测项不能按通过处理。

发布前备齐中英文变更摘要、系统要求、逐包安装与升级指南、备份恢复步骤、已知问题和反馈入口。按最终版本同步 README、官网和应用版本。正式标签只指向验收提交，避免同时触发手动和标签发布。

公开后立即从 GitHub 重新下载并核对七个包、稳定频道清单与官网链接，四端各做一次启动和读档。首日及第三天复查反馈。若出现阻塞故障，先暂停分发并通知用户保留备份，核实稳定入口实际返回内容，提供已验证的恢复办法，再以更高补丁版本修复。撤下 Release 不会自动降级已安装客户端。
