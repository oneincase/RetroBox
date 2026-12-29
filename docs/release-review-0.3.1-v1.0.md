# RetroBox 0.3.1 发布复审 v1.0

2026-12-29 · **暂缓正式版和扩大 Beta 分发。** 以桌面 0.3.1 为主，Android 单独放行。本文记录检查时的证据，进度仍以[状态文档](kickoff-status-v1.0.md)为准。[原审计](pre-release-code-audit-v1.0.md)和[桌面放行计划](desktop-release-readiness-v1.0.md)的验收要求继续适用。

## 先保护旧版用户

公开 RC1 对应 68ba877a，main 的 0e60b84 已领先 18 个提交，但 [updater.rs](../crates/retrobox-app/src/updater.rs) 与 RC1 无差异。以下三条在原审计用临时样本复现，本轮静态复核，未在真实用户目录重新执行。

| 风险 | 本轮代码证据 | 关闭条件 |
|---|---|---|
| P0-01 Linux 便携升级丢档 | [程序同级识别](../crates/retrobox-app/src/app_context.rs#L115)可落在 usr/bin，[目录替换](../crates/retrobox-app/src/updater.rs#L1042)仅保留顶层 data 和 portable.txt，随后清理外部备份 | 统一解析数据根。覆盖 usr/bin、顶层、内部自定义目录、外盘和 XDG。中断和重启失败后仍可恢复，逐字节比对存档 |
| P0-03 Linux 误搬共享目录 | [路径推断](../crates/retrobox-app/src/updater.rs#L906)仍可把整个 prefix 当成安装目录，连带搬走其他应用 | 只更新可证明独占的 AppDir。未知布局写入前拒绝，旁边的文件保持原位 |
| P0-02 Wii U / PSV 旧档覆盖 | [退出捕获](../crates/retrobox-app/src/ui_io.rs#L1764)和[启动刷新](../crates/retrobox-app/src/ui_io.rs#L842)仍可忽略错误，随后[恢复库内版本](../crates/retrobox-app/src/ui_io.rs#L913)。历史复现覆盖 Wii U，PSV 共用路径 | 捕获或刷新失败时保留磁盘进度，阻止自动覆盖并提示重试。两平台验证只读、空间不足、备份失败、直接关窗和双侧冲突，重启读回最新进度 |

**首跳迁移必须单独验收。** RC1 自己执行安装，且 Beta 也查稳定源。先留存旧包和独立备份，发布风险提示，验证新目录安装、复制数据、读档、回退。签名脚本的[最低更新器版本](../prototype/scripts/sign-release-manifest.py#L76)默认 0.2.0，工作流未覆盖。可在两个频道将最低版本设为首个已修复版本，实测 [RC1 拒绝自动升级](../crates/retrobox-app/src/updater.rs#L448)后再开放下载。旧版会报清单错误，须同时给出手动迁移说明，覆盖自定义镜像用户。

## 冻结候选前

1. [main 的 Desktop CI](https://github.com/oneincase/RetroBox/actions/runs/52478102772) 中 Linux 和文档通过，Windows 在检查阶段失败，macOS 取消。[Android 共享代码](../crates/retrobox-android/src/netplay_lobby.rs#L40)的 phys 和 seen 仅在 Unix 分支修改，Windows 将两处 unused_mut 当作错误。按平台拆开初始化并重跑三端。旧 P0-04 视频异常退出需单独复测，当前失败发生在测试之前。
2. 本轮此前未跟踪的联机页、共享 lobby、扫码、Wii U 图形包和 Cemu 补丁均已纳入版本控制。代码基线为 `e700041`。上条 Windows 告警所在的两个声明仍存在。放行前须查最终发布 SHA 的三端 CI，不能沿用旧结果。Beta 工作流会跳过内置桌面 CI，需独立核验。
3. GitHub [公开 RC1](https://github.com/oneincase/RetroBox/releases/tag/beta-latest) 为 Latest、prerelease=false，另有空的同名草稿。实取[稳定清单](https://github.com/oneincase/RetroBox/releases/latest/download/release-v1.json)返回 beta / 0.3.1-rc.1，[稳定客户端会拒绝](../crates/retrobox-app/src/updater.rs#L369)。先归档 RC1，核对两条 Release 的 ID 和标签指向，修正预发布标记，复验无稳定版时的提示。下一轮 Beta 核对标签实际 SHA 和资产。正式版只从验收 SHA 创建 v0.3.1 草稿，签收后再设 Latest。
4. [原审计第 3 节](pre-release-code-audit-v1.0.md)逐项补关闭证据。P1-01 至 04 覆盖 macOS ZIP 软链接、Windows 便携目录清理、安装模式严格匹配和回滚失败。P1-05 至 09 覆盖 SRAM 写入报错、旧核心保存完成、同步账户切换一致性、手柄切换 UI 等待及核心来源固定。未逐项重做故障注入。

## 放行证据

- **待验收，阻断放行**。即使 Android 单独发包，也须通过[Android 与 PC 跨端存档验收](cross-platform-save-acceptance-v1.0.md)。核心版本不同不能妨碍双向续玩，同一存档只保留最新有效版本为当前进度。本轮确认两端有不同进度时仍要求手动选档，Android 同步入口缺少原生目录槽 100，跨构建即时档仍有长度限制。详见验收方案的代码复核表。

- 桌面六包逐包验证全新安装、覆盖、失败恢复和重启读档。包括 macOS 签名与公证状态、Windows 普通用户中文路径、Linux Wayland/X11。核对 26 核心 ABI、来源摘要、许可、对应源码及包内敏感文件。按计划完成三端各 28 平台每项至少 10 分钟，共至少 14 设备小时。补双机 HTTPS WebDAV 冲突与恢复、实体手柄和音频、真实库冷启动、跨端联机及高风险核心回归。
- [README](../README.md) 和[官网](index.html)仍固定 RC1。准备中英文说明、已知问题、迁移和反馈入口。建议候选观察 48 小时。发布后重下六包，复验签名、摘要、两个频道、启动与读档。
- Android 发包前，[默认版本](../platforms/android/app/build.gradle#L3)仍为 9 / 0.3.1-a6-rc.1。按已分发最高版本递增，确认长期签名与旧证书兼容性。仓库级 Secrets 未见[工作流](../.github/workflows/android.yml#L33)要求的三项 Android 签名配置，另核实可用签名渠道。用最终 26 核心签名 APK/AAB 验证升级、符号和许可，已有小米 15 Debug 包 Wii U 汉化、Mod、虚拟按键及性能抽测记录。签名包仍须补 16 KiB 页真机、相机拒权和双向扫码、Wii U 回归、3DS / PSV 操作及长时热稳。
- Android [Ruffle 网络补丁](../prototype/scripts/ruffle-libretro-android.patch#L267)对原为 HTTP、尝试升级 HTTPS 的请求，在传输错误时可用原方法及请求体重试明文 HTTP，并记录完整 URL。建议禁止 POST 自动降级和重发，默认关闭明文回退，日志移除参数，测试断网和证书错误。此项为静态发现。

## 本轮验证范围

- 本机 cargo test --locked --workspace --no-fail-fast 共 570 通过、0 失败、98 忽略。测试时关闭增量编译，覆盖本轮合并代码。发布门禁 Python 测试 4 项通过，文档链接和 Shell 语法检查通过。
- 前次线上核对用仓库配置的更新公钥验证线上 RC1 清单签名通过，六项 URL、大小、SHA-256 和 GitHub 资产元数据一致。未重新下载六个二进制文件或执行安装。
- 本机 cargo fmt --all -- --check 未通过。git diff --check 报告两份 Android 核心补丁的上下文空白。已按构建脚本顺序在本地缓存源码副本上分别应用 Ruffle 和 Cemu 各四份补丁，全部成功。未重建签名包。
