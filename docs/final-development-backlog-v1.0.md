# RetroBox：最终开发任务清单 v1.0

## 使用说明

本清单将审计后的项目计划拆成可执行任务。工期按 1 名全职工程师的工作日估算，团队可并行执行。负责人使用角色名称，实际人员可在项目启动时映射。优先级含义如下：P0 是首发阻塞项，P1 是首发必需项，P2 是首发后增强项，P3 是探索项。

## 角色定义

| 角色 | 主要职责 |
|---|---|
| TL | 技术负责人，架构、接口、版本和技术决策 |
| BE | Rust 应用与模拟器后端工程师 |
| GFX | 图形、视频、滤镜和性能工程师 |
| AUDIO | 音频与时序工程师 |
| UI | Slint 界面与交互工程师 |
| PLAT | Windows、macOS、Linux、Android、iOS 平台工程师 |
| QA | 测试、兼容性矩阵、回归和发布验收 |
| LEGAL | 核心许可证、ROM/BIOS 分发和商店合规 |
| OPS | CI、构建、签名、崩溃报告和自动更新 |

## 任务总览

| ID | 优先级 | 任务 | 负责人 | 依赖 | 工期 | 交付物 | 验收标准 |
|---|---|---|---|---|---:|---|---|
| ARC-001 | P0 | 建立 Cargo workspace 和模块边界 | TL, BE | 无 | 2 天 | 工作区、crate 清单、README 已完成（9 个 workspace crate 收口，`retrobox-save` 与 `retrobox-app` 桌面入口已落位，`#![deny(warnings)]` 与 `check-docs.py` 门禁启用，详见 kickoff-status v0.5.95） | `cargo check --workspace` 通过，模块依赖无循环 |
| ARC-002 | P0 | 定义 EmulatorCore trait 和版本策略 | TL, BE | ARC-001 | 3 天 | Rust 接口、版本说明、示例实现 | Libretro 和原生核心均能实现接口，接口有版本兼容规则 |
| ARC-003 | P0 | 定义 VideoSurface、AudioSink、InputBackend 接口 | TL, GFX, AUDIO | ARC-001 | 4 天 | 平台抽象接口 | 桌面和移动端均可提供实现，接口不依赖具体 UI 框架 |
| ARC-004 | P0 | 建立核心许可证和分发清单 | LEGAL, TL | 无 | 4 天 | `core-manifest`、许可证记录 | 每个候选核心有许可证、来源、修改和分发结论 |
| ARC-005 | P0 | 固定首发 S 级平台和候选核心 | TL, LEGAL, BE | ARC-004 | 2 天 | 首发核心矩阵 | 首发清单只含已完成许可证初审的核心 |
| UI-001 | P0 | 完成 NS 风格信息架构和交互流 | UI, TL | 无 | 3 天 | 页面流、焦点规则、交互说明 | 首页、游戏库、详情、模拟器菜单四条流程可走通 |
| UI-002 | P0 | 实现 Slint 主题和布局骨架 | UI | UI-001, ARC-001 | 5 天 | 主题、导航栏、卡片、按钮、焦点态 | 键盘、手柄和触摸焦点状态一致 |
| UI-003 | P1 | 实现游戏库首页和最近游戏卡片 | UI, BE | UI-002, LIB-001 | 5 天 | 首页可运行界面 | 空库、单游戏、多平台库均有合理状态 |
| UI-004 | P1 | 实现游戏详情、设置和模拟器内菜单 | UI, BE | UI-003, EMU-002 | 6 天 | 详情页、设置页、暂停菜单 | 可从启动到暂停、存档、退出完整操作。Android 已接入五类移动设置与偏好保存 |
| UI-005 | P1 | 接入原型图并完成视觉评审 | UI, TL | UI-002 | 2 天 | 视觉对齐记录 | 颜色、间距、选中态和 16:9 布局达到评审通过（三页已做桌面截图对照，待用户评审） |
| GFX-001 | P0 | 创建 wgpu 设备和交换链 | GFX, PLAT | ARC-003 | 4 天 | 视频后端最小实现 | Windows、macOS、Linux 启动并显示测试纹理（原型：compute-shader 反色验收通过，交换链由 Slint 后端承担，见 kickoff-status v0.5.0） |
| GFX-002 | P0 | 实现软件帧上传和双缓冲 | GFX | GFX-001 | 4 天 | RGBA/RGB565 帧路径 | 60Hz 测试帧连续显示 10 分钟，无明显撕裂或内存增长（统一显示管线已入原型，基线路径有截图测试；10 分钟长跑待验收） |
| GFX-003 | P1 | 实现整数缩放、裁剪和帧同步 | GFX | GFX-002 | 4 天 | 缩放和时序模块 | 4:3、像素整数缩放和全屏模式通过视觉回归（几何矩阵已有单元测试；全屏与 Retina 实机回归待做） |
| GFX-004 | P1 | 实现基础着色器 | GFX | GFX-003 | 3 天 | 最近邻、双线性、扫描线 | 三种滤镜可切换，切换不导致核心重启（最近邻/双线性/扫描线/CRT/LCD 与分层配置已入原型，切换不重启核心；真实核心回归待做） |
| GFX-005 | P2 | 评估核心硬件渲染路径 | GFX, BE | GFX-002, EMU-003 | 8 天 | 评估报告和原型 | 明确哪些核心使用软件帧，哪些核心可使用硬件帧 |
| AUDIO-001 | P0 | 实现跨平台音频设备层 | AUDIO, PLAT | ARC-003 | 4 天 | AudioSink 实现 | Windows、macOS、Linux 设备可枚举和播放测试音频 |
| AUDIO-002 | P0 | 实现环形缓冲和采样率转换 | AUDIO | AUDIO-001 | 4 天 | 音频缓冲模块 | 连续运行 10 分钟无明显爆音，缓冲欠载可记录 |
| AUDIO-003 | P1 | 实现音频时钟驱动帧同步 | AUDIO, GFX | AUDIO-002, GFX-002 | 5 天 | 已实现 `StereoQueue` 动态重采样速率调节（DRC ±0.5% + 平滑欠载衰减）与音画时钟偏移反馈驱动 `SimThread`/`Remote` 帧节奏（v0.2.0 单测通过） | 代表性游戏在实机三端运行 10 分钟，音画无持续漂移 |
| INPUT-001 | P0 | 定义统一输入模型和映射格式 | BE, PLAT | ARC-003 | 3 天 | 输入模型、JSON/TOML 映射格式 | 键盘、手柄和触摸都能转换到统一 InputState |
| INPUT-002 | P0 | 实现桌面键盘和手柄输入 | PLAT, BE | INPUT-001 | 5 天 | 桌面输入后端 | 热插拔、按键映射和多手柄识别通过测试 |
| INPUT-003 | P1 | 实现移动触摸和虚拟按键 | PLAT, UI | INPUT-001, UI-002 | 5 天 | VirtualPad 半透明触控层与虚拟位输入、透明度/开关设置（v0.5.96），Android A3 增加触点跟踪、斜向与 P1 合并 | 模拟器横屏三指长按、滑出及取消通过。真机多点与实体蓝牙手柄待验收 |
| INPUT-004 | P1 | 实现振动和手柄配置界面 | PLAT, UI | INPUT-002, UI-004 | 4 天 | 交互式 Pro 手柄蓝图 + 65% 机械键盘视图（ControllerMapper）+ Libretro `ENV_GET_RUMBLE_INTERFACE`（23）、Worker IPC 与 `gilrs::ff` 双马达震动闭环（v0.2.0） | 自定义映射、Libretro/UI 单测全通；实体振动手柄实机手感验收待续 |
| LIB-001 | P0 | 建立本地游戏库数据模型 | BE | ARC-001 | 4 天 | SQLite 或等价数据层 | 游戏、平台、哈希、封面、游玩时间可增删改查 |
| LIB-002 | P0 | 实现 ROM 扫描和哈希 | BE | LIB-001 | 5 天 | NES 文件夹扫描器、SHA-256 索引和持久化已完成 | 重复文件、未知扩展名和扫描中断有明确结果 |
| LIB-003 | P1 | 实现封面、平台识别和筛选 | BE, UI | LIB-002, UI-003 | 6 天 | 动态游戏卡片、封面缓存、在线元数据队列、服务适配器、鉴权、限流、TTL 缓存、桌面/iOS 安全存储、Android Keystore JNI 桥接、macOS App 打包、平台识别、标题/平台搜索、收藏、最近排序和动态主页已完成 | 按平台、收藏、最近游玩和搜索可筛选。Android 已验证换封面、关键词搜索与收藏组合筛选 |
| EMU-001 | P0 | 接入一个 Libretro 核心 | BE | ARC-002, ARC-004 | 6 天 | Libretro NES adapter v0.2 已完成 ABI、ROM、回调、wgpu、cpal、运行循环和手柄输入 | 可加载合法测试 ROM，视频、音频和输入均连通 |
| EMU-002 | P0 | 实现核心生命周期、错误码和退出 | BE | EMU-001 | 4 天 | 核心状态机 + 全平台 `--retrobox-core-worker` 子进程隔离、独立 `retrobox-remote-sim` 帧泵、4K `shm_open` 双缓冲、非阻塞退卡/`reaper` 防僵尸与 `UiIo` 双泳道解耦（v0.5.106） | 加载失败、ROM 不兼容、核心挂死与退出均不阻塞 UI 或 `UiIo`；卡死核心可秒退并自动清理回收（待多平台实机长稳复测） |
| EMU-003 | P0 | 接入一个 Rust 原生核心 | BE | ARC-002, GFX-002, AUDIO-002 | 7 天 | （v0.2 策略调整：统一走 Libretro 独立工作进程 ABI + 全开源 Rust Ruffle，原生 Rust 核心评估延后至 v0.3+） | 若启用原生核心，需共用启动、存档和输入流程 |
| EMU-004 | P1 | 扩展 NES、GB、SNES、GBA、MD、PCE | BE | EMU-001, EMU-002 | 15 天 | S 级核心包已完成：六平台接入 Gambatte/mGBA/Snes9x/Genesis Plus GX/Beetle PCE，开源 ROM 集成测试与画面帧验证通过（每平台≥1 样例，3 样例扩充待续） | 每个平台至少 3 个合法测试样例通过 |
| EMU-005 | P1 | 接入 PS1 并验证 BIOS 策略 | BE, LEGAL | EMU-002, ARC-004 | 8 天 | PS1 核心和 BIOS 提示 | 无 BIOS、错误 BIOS、合法 BIOS 三种状态提示正确 |
| EMU-006 | P1 | 扩展 PS2、Flash、J2ME 三平台 | BE | EMU-002, ARC-004 | 5 天 | 平台档案+`.iso` BOOT2 消歧+三平台校验器+构建配方+门控冒烟测试已完成（kickoff-status v0.5.51） | 每平台至少 1 个合法测试样例通过真实核心冒烟（PS2 另需用户 BIOS；实机验收待续） |
| SAVE-001 | P0 | 实现即时存档序列化接口 | BE | ARC-002, EMU-002 | 5 天 | Libretro NES 保存、读取和退出卸载，Android A4 帧边界快照与暂停读档 | 保存、读取、覆盖和版本不兼容提示，Android 已验证真实游戏读档及版本隔离 |
| SAVE-002 | P1 | 实现自动存档、原子写入和备份 | BE | SAVE-001, LIB-001 | 5 天 | 10 个手动槽、自动存档、槽位详情、删除、备份恢复与电池 SRAM 原子持久化，Android A4 加入独立本地存储 | 模拟写入中断并校验恢复，Android 模拟器强停恢复通过，实机强退及写满待验收 |
| SAVE-003 | P2 | 实现截图和云同步接口 | BE, OPS | SAVE-002 | 8 天 | 可插拔同步接口 | 本地备份、冲突检测和恢复测试通过 |
| PLAT-001 | P0 | Windows/macOS/Linux 桌面壳 | PLAT | GFX-001, AUDIO-001, INPUT-002 | 8 天 | 三端可执行构建、`window_shell.rs`（Win32/Linux 无边框最大化与无混成器 X11 自适应）、Wayland `drag_window()` 与 Linux CJK 字体随包暂存（v0.2.0） | CI 交叉/本地构建通过；Windows/Linux 实机安装、启动与全屏待复测 |
| PLAT-002 | P1 | Android 平台壳和 ARM64 构建 | PLAT | GFX-001, AUDIO-001, INPUT-003 | 8 天 | （v0.4+ Android A0–A6 已完成 ARM64 宿主、`retrobox-android`、SAF 导入（卡带/N64 128 MiB + Arcade/PS1/NDS/PSP 2 GiB）、**14 核心 / 16 平台**（NES·GB/GBC·GBA·SNES·MD·SMS·GG·PCE·2600·WS·NGP·Arcade·N64 GLES3·PS1·NDS·PSP GLES3）游玩 / 3D 摇杆与 N64 C-Pad 及 PS1 DualShock（`Layout 3/4/5`）及 NDS `切屏` 触屏触控笔 / `.fbneo-*` 原始 `setname` 硬链接启动 / 128 MiB 状态存档 / 随包洁净 `freebios`、A6 签名 Release APK/AAB 与 R8/14 核心 `.so.dbg`/启动图标闭环；待与 iOS 协同）APK/AAB、文件导入 | 模拟器冷启动、导入、存读（含 N64/PS1 SRAM 与 PSP 72 MiB 自动续玩）、同步、全部 14 核心出帧（含 NDS 触屏金→品红→金实测）、Release APK/AAB（`303,557,581 B` / `252,629,402 B`）及 16 KiB 静态校验通过；真机 16 KiB、真实多碟光盘/3D 商业游戏热功耗、实体蓝牙手柄及 `bundletool` 拆分包分发待验收 |
| PLAT-003 | P1 | iOS 平台壳和核心打包 | PLAT, LEGAL | GFX-001, AUDIO-001, INPUT-003, ARC-004 | 10 天 | （v0.3 策略调整：移动端计划暂缓延后至 v0.4+）iOS 构建和核心清单 | 真机启动、文件导入、运行，核心加载方式可审核追踪 |
| PLAT-004 | P1 | 移动端性能和电池策略 | PLAT, GFX, AUDIO | PLAT-002, PLAT-003 | 6 天 | Android Release 构建链路与独立调试符号已接入，真机降频、后台、温度阈值待测（iOS 延后至 v0.4+） | 模拟器 600 秒与 A4 帧率基线通过；真机 30 分钟运行无明显失控发热、后台切换与音频欠载调优待验收 |
| QA-001 | P0 | 建立测试样例和兼容性矩阵 | QA, BE | ARC-005 | 4 天 | 测试集、设备矩阵 | 每个平台、核心、图形后端有责任人和测试结果字段 |
| QA-002 | P0 | 建立核心回归测试 | QA, BE | EMU-001, EMU-003 | 6 天 | 自动/半自动回归脚本及合成 NES 十分钟测试 | 加载、运行、输入、存档和退出回归可重复执行 |
| QA-003 | P1 | 建立性能基线和帧时间采集 | QA, GFX, AUDIO | GFX-003, AUDIO-003 | 5 天 | 性能报告模板与空库、千条、万条合成索引回归 | 能输出帧时间、音频欠载、内存和设备信息 |
| QA-004 | P1 | 发布候选测试和崩溃验证 | QA, OPS | PLAT-001, PLAT-002, PLAT-003 | 8 天 | RC 验收报告（含统一预发布门禁 `pre_release_accept.py`、macOS 私签包/26 核 ABI、Windows CrossOver 26 `.dll`/7 核往返与 Android `0.3.1/11` 签名及小米 15 真机/模拟器升级保档证据；Linux 按要求跳过） | P0/P1 修复、自动化预发布门禁、macOS 私签与小米 15 真机 `10 -> 11` 通过；Windows 原生硬件 NSIS/FreeJ2ME、`16 KiB` 真机及跨机同步见[发布复审](release-review-0.3.1-v1.0.md) |
| OPS-001 | P0 | CI 构建和代码质量检查 | OPS, TL | ARC-001 | 4 天 | `.github/workflows/{ci,cores-ci,release}.yml`（日常分支/PR 跑 docs/脚本 lint + `#![deny(warnings)]` + 5 项 Python 门禁 + 全工作区单测；核心物按 `core-release-v1.json` 四端全量版本锁消费 `RetroBoxCore` 归档，`release.yml` 前置 `--check-lock --require-all` 与 `sign-release-manifest.py --verify` 7 产物复验） | PR 检查、四端核心草稿回下载与统一预发布脚本通过（待注入正式签名私钥后跑通全发布） |
| OPS-002 | P1 | 签名、打包和自动更新 | OPS, PLAT | PLAT-001 | 6 天 | `updater.rs` + `sign-release-manifest.py`（签名与 `--verify` 7 产物复验）+ `pre_release_accept.py` + 设置页自动检查/取消下载/跳过版本/自定义 HTTPS 镜像与多目录/PID 替换回滚（v0.2.0） | 本地 HTTPS/压缩包回归、macOS `5200548` 私签与 CrossOver Windows `--verify-release-build`、`manifest` 验签与小米 15/模拟器同证书 `10 -> 11` 升级通过；线上正式频道与实体 Windows NSIS 验收待续 |
| OPS-003 | P1 | 崩溃报告和诊断日志 | OPS, QA | OPS-001 | 4 天 | 脱敏日志和崩溃报告 | 能定位平台、核心、后端和错误码，不记录 ROM 内容 |
| LEGAL-001 | P0 | 完成核心许可证复核 | LEGAL | ARC-004, ARC-005 | 5 天 | 三端打包脚本自动归档 `licenses/`（上游 COPYING/LICENSE + `CORES-PROVENANCE.txt` + `THIRD_PARTY.md` 精确 Citra commit 与补丁列表） | 发布包内全部 24 枚核心均随附完整许可与溯源清单 |
| LEGAL-002 | P1 | 完成商店隐私和内容说明 | LEGAL, OPS | PLAT-002, PLAT-003 | 5 天 | Android `PRIVACY.md`、`allowBackup=false` 及随包 `assets/licenses/`（GPL-3.0/2.0/GPL-2.0+/MPL-2.0 与非商业自定义全部 14 核心源码归档/脚本/补丁/许可、开放 `PPSSPP/assets` 与洁净 BSD-2-Clause `freebios`）已完成；iOS 随移动端计划延后 | Android 包内校验 ROM/商业 BIOS 不上传、非商业分发声明与禁止备份规则一致；商店上架审核材料与 iOS 说明待续 |

## 依赖关系摘要

```text
ARC-001 → ARC-002/ARC-003 → GFX-001、AUDIO-001、INPUT-001
ARC-004 → ARC-005 → EMU-001 → EMU-002 → EMU-004/EMU-005
LIB-001 → LIB-002 → LIB-003 → UI-003
GFX-001 + AUDIO-001 + INPUT-002 → PLAT-001
GFX-002 + AUDIO-002 + EMU-001 → SAVE-001
UI-002 + LIB-001 → UI-003 → UI-004
PLAT-001/002/003 + QA-001/002/003 → QA-004
OPS-001 → OPS-002/OPS-003
```

## 建议并行泳道

### 泳道 A，架构与核心

ARC-001、ARC-002、ARC-003、ARC-004、ARC-005、EMU-001、EMU-002、EMU-003、SAVE-001。

### 泳道 B，界面与游戏库

UI-001、UI-002、LIB-001、LIB-002、UI-003、LIB-003、UI-004、UI-005。

### 泳道 C，图形、音频与输入

GFX-001、GFX-002、AUDIO-001、AUDIO-002、INPUT-001、INPUT-002、GFX-003、AUDIO-003、INPUT-003。

### 泳道 D，平台、质量与发布

OPS-001、PLAT-001、QA-001、QA-002，然后并行推进 PLAT-002、PLAT-003、QA-003、OPS-002、OPS-003、LEGAL-002。

## 里程碑验收

### M0，架构验证，约 2 周

必须完成 ARC-001 至 ARC-005、EMU-001、EMU-003、GFX-001、AUDIO-001、INPUT-001、OPS-001。退出标准是一个 Libretro 核心和一个 Rust 原生核心在 Windows、macOS 上运行 30 分钟，视频、音频、输入、存档接口都已连通。

### M1，桌面 MVP，约 8–10 周

必须完成 S 级核心、游戏库、即时存档、桌面输入、基础滤镜、三平台桌面壳和回归矩阵。退出标准是三平台安装和升级成功，S 级平台代表性测试通过，P0 缺陷清零。

### M2，移动 MVP，约 8–10 周

必须完成 Android、iOS、触摸、蓝牙手柄、移动端核心打包和移动性能策略。退出标准是真机完成导入、运行、存档、恢复和退出，iOS 核心加载策略有可追踪结论。

### M3，发布候选，约 4–6 周

必须完成性能基线、崩溃报告、签名、隐私说明、许可证包和发布候选回归。退出标准是 P0/P1 缺陷清零，已知限制进入发布说明。

## 初版界面原型

原型文件为 `docs/ui-prototype-v0.2.png`。它表达首页信息架构，不作为最终视觉规范。首版实现应保留四个核心区域：左侧导航、继续游戏主卡片、最近游戏卡片行、控制器和存储状态区。

## 本轮审计后的限制

- 工期是单人工作日估算，不代表固定日历承诺。
- iOS 的最终核心加载方式必须通过真实设备和目标分发渠道验证。
- 高复杂度主机仍属于单独评估项目，不应挤占首发平台任务。
- 原型图中的封面为生成式占位视觉，开发时应替换为合法、可分发的素材。

## v0.2 界面审计新增任务

| ID | 优先级 | 任务 | 负责人 | 依赖 | 工期 | 交付物 | 验收标准 |
|---|---|---|---|---|---:|---|---|
| UI-006 | P0 | 定义首页四种状态：已有游戏、空库、扫描中、扫描失败 | UI, BE, QA | UI-001, LIB-002 | 3 天 | 状态图和交互规格 | 四种状态均有主操作、错误提示和恢复路径（扫描互斥与结果反馈已接入，待真实目录验收） |
| UI-007 | P0 | 定义手柄焦点导航规则和快捷键 | UI, PLAT, QA | INPUT-001 | 3 天 | 焦点地图、按键规范 | 无鼠标完成首页到启动、暂停、保存和退出（桌面输入回归已接入，待实体手柄验收）。Android 模拟器已验证菜单手柄注入与返回游戏 |
| UI-008 | P0 | 将原型拆成可复用 Slint 组件 | UI | UI-002, UI-005 | 6 天 | 组件、页面与应用图标、`MacTrafficLights` / `PerfHud` / `ControllerMapper` / 26 平台矢量 `PlatformIcon` / `VirtualPad` / `CoreOptionsOverlay` / `AboutOverlay` / `ExitConfirmOverlay`（v0.5.96–v0.5.104） | 组件脱离整图依赖，无边框圆角 760×480–1280×720 编译与无头回归通过 |
| UI-009 | P1 | 实现游戏库筛选栏、封面网格和详情面板 | UI, BE | LIB-003, UI-008 | 7 天 | 搜索/筛选/3态排序共存、详情槽位详情/删槽/换封面/改名/移出库（v0.5.96） | 无头 UI 回归通过；大库实机帧耗时待验收。Android 已验证五款游戏的横竖屏网格、详情读档、改名与名称和最近游玩排序 |
| UI-010 | P1 | 实现详情页的启动前配置 | UI, BE | UI-009, EMU-002 | 5 天 | 详情页槽位选择、画面预设入口、自定义封面/改名/移出库（v0.5.96） | 危险操作（删槽/移出）及选项链路已接入，待实机复测 |
| UI-011 | P1 | 实现模拟器内三层菜单 | UI, BE | UI-004, SAVE-001 | 5 天 | 游玩悬停控制带（静音/倍速/截图/快速保存退出）+ 4 角可选 `PerfHud` 多色监控浮层（含子进程 CPU%、分辨率即时同步与暂停柱状图保留，v0.5.106）+ 左上角悬浮 macOS 三大键 + 暂停抽屉 + 全平台中文化核心高级选项（异步 IPC 不卡 UI）/多碟切换（v0.5.96–v0.5.106） | 无头 HUD（含 `set_row_data` 像素回归）与核心选项测试通过；真实核心实机验收待续 |
| UI-012 | P1 | 实现触摸区域、虚拟按键和移动横屏布局 | UI, PLAT | INPUT-003, UI-008 | 6 天 | VirtualPad ≥44px 触控热区、可调透明度、桌面窄屏 760×480 响应式布局（v0.5.96），Android A3 新增横竖屏 NES 按键布局及三档调节 | 触控路由通过无头回归，模拟器验证横竖屏切换。真机小屏与安全区待验收 |
| UI-013 | P1 | 添加可访问性和减少动效设置 | UI, QA | UI-008 | 4 天 | Theme.reduce-motion、高对比状态徽章与多风格按键提示（v0.5.96） | 不依赖单一颜色识别状态，减少动效与无头切换回归通过 |
| UI-014 | P1 | 完成视觉回归和焦点回归 | QA, UI | UI-009, UI-011, UI-012 | 5 天 | 无边框/退出确认/P0–P3 全无头 Slint 焦点与交互回归（v0.5.96），Android A3 新增返回层级及焦点清键回归 | 桌面无头测试及 Android 模拟器注入通过。实体手柄与移动端实机待验收 |
| UI-015 | P2 | 设计收藏、最近游玩和多手柄配置的空状态 | UI, BE | UI-006, INPUT-004 | 3 天 | 空库/无收藏/无匹配筛选/空核心选项/无手柄提示（v0.5.96） | 空状态引导文案与下一步动作按钮已接入；待实机全览 |

## 多端存档同步新增任务

| ID | 优先级 | 任务 | 负责人 | 依赖 | 工期 | 交付物 | 验收标准 |
|---|---|---|---|---|---:|---|---|
| SYNC-001 | P0 | 定义 SaveArtifact 和版本元数据 | BE, TL | SAVE-001, LIB-001 | 3 天 | 存档元数据模型 | 可唯一识别游戏、核心、槽位和版本 |
| SYNC-002 | P0 | 实现本地同步队列和哈希校验 | BE | SYNC-001, SAVE-002 | 5 天 | 同步队列 | 离线写入可排队，重启后队列不丢失 |
| SYNC-003 | P1 | 实现 SyncProvider 抽象 | BE, TL | SYNC-001 | 3 天 | Provider 接口和本地文件夹实现 | 业务层不依赖云厂商，上传和下载可回归 |
| SYNC-004 | P1 | 实现冲突检测和备份恢复 | BE, QA | SYNC-002, SYNC-003 | 6 天 | 同槽最新有效存档自动胜出，替换前备份 | 验证双向覆盖、并发重试、离线分叉和独立恢复，物理双机待验收 |
| SYNC-005 | P1 | 实现同步设置和状态组件 | UI, BE | UI-008, SYNC-002 | 5 天 | 同步状态、WebDAV 设置、独立连接测试、全库同步与备份恢复面板 | 测试连接不触发保存，真实云端待验收，Android 已接入配对与账户设置 |
| SYNC-006 | P1 | 实现启动前云端存档提示 | UI, BE | SYNC-004, UI-010 | 4 天 | 启动前 WebDAV 双向比较，断网回落本地 | macOS 与 Android 模拟器跨版本即时档及 SRAM 往返通过，三端实机启动待验收 |
| SYNC-007 | P2 | 接入 WebDAV provider | BE, PLAT | SYNC-003, LEGAL-002 | 8 天 | WebDAVProvider（含 test_connection、HTTPS/Keychain 配置、端到端加密）（v0.5.96） | 本机 HTTP 集成测试通过；自托管 HTTPS 实机待验收，A5 加密 HTTPS 回环完成双向存档恢复 |
| SYNC-008 | P1 | 实现首次配对码和共享密钥派生 | BE, UI | SYNC-003, SYNC-005 | 5 天 | SPAKE2 配对码（5 分钟 UI 倒计时）与手动 IPv4/PIN 输入校验（v0.5.96） | 回环回归通过；双机实机互联待验收，A5 桌面与模拟器配对通过 |
| SYNC-009 | P1 | 实现设备移除和密钥轮换 | BE, UI, QA | SYNC-008 | 5 天 | 本机解绑与配对密钥轮换，WebDAV 盘点远端并条件写入、读回验证和中断续传 | HTTPS 回环覆盖仅远端槽位、响应丢失、重启续迁与重新配对，双机撤销待验收，Android 隔离凭据解绑复测通过 |
| SYNC-010 | P2 | 接入 S3 provider | BE, OPS | SYNC-003 | 8 天 | S3 provider | S3 兼容服务可完成加密对象存储流程 |

## v0.3 桌面扩展：PS Vita 与 Wii U（Cemu / Mac Metal）新增任务

| ID | 优先级 | 任务 | 负责人 | 依赖 | 工期 | 交付物 | 验收标准 |
|---|---|---|---|---|---:|---|---|
| INPUT-005 | P0 | 补齐 v0.3 共性 ABI、真双模拟摇杆与独立存档目录 | BE, PLAT | EMU-002 | 6 天 | 已完成（v0.3 M3.0）：独立 `ENV_GET_SAVE_DIRECTORY`（`<root>/core-saves/<platform>/`）、`SET_GEOMETRY`/`SET_SYSTEM_AV_INFO`/`SET_MESSAGE_EXT`/`SHUTDOWN`/`GET_SENSOR_INTERFACE`/`SET_HW_SHARED_CONTEXT`、左/右真双摇杆与多端口（`port 0..3`）透传及 Win/Linux/macOS 共享 GL 上下文 | 双模拟摇杆、动态几何分辨率与共享 GL 上下文单测及 Windows `cargo xwin` 交叉校验通过（Linux EGL 共享上下文编译/运行待 Ubuntu 环境复测） |
| EMU-007 | P1 | 接入 PS Vita 核心（`vita3k_libretro`） | BE, PLAT, LEGAL | INPUT-005 | 8 天 | 代码/UI/脚本已落地（v0.3 M3.1）：`psv` 档案、`.vpk`/`.pkg`/`.zip`/NoNpDrm `\0PSF` 识别、`REQ_PSV`、`icon0.png` 与 No-Intro 元数据、`vita3k_*` 选项翻译、macOS 15+ 与 Ubuntu 22.04 (`GLIBC <= 2.35`) 构建配方 | `cargo test` 全工作区单测与 `cargo xwin` 通过；三端 `probe_abi`、`readelf` 门禁与合法 `.vpk` 实机出帧待 CI 编译出核心二进制后复测 |
| EMU-008 | P1 | 接入 Wii U 基线（`cemu_libretro` / `parallel-gx2`） | BE, PLAT, LEGAL | INPUT-005 | 7 天 | 代码/UI/脚本已落地（v0.3 M3.2）：`wiiu` 档案（兼容 `cemu_libretro`/`parallel_gx2_libretro`）、`.wua`/`.wux`/`.wud`/`.iso`/`.elf`/Loadiine/NUS 消歧、`REQ_WIIU` 可选 `keys.txt`、Apple MoltenVK 基线与 Win/Linux GL 4.5、`cemu_*` 翻译与构建配方 | `cargo test` 全工作区与 `cargo xwin` 通过；三端 `probe_abi`、MoltenVK 实机出帧与切屏验证待核心编译后复测（M3.3 切原生 Metal） |
| GFX-006 | P1 | 实现 macOS 15+ Cemu 原生 Metal 离屏 SHM 与跨进程 `IOSurface` 零拷贝 | GFX, BE, PLAT | EMU-008 | 10 天 | 已落地（v0.3 M3.3）：`parallel-gx2` 补丁（`cemu-libretro-{01-metal-headless,02-metal-backend}.patch`，无 `NSView` 离屏 `m_compositeTexture` + 4 槽全局 `'BGRA'` `IOSurface` 环 + Step 2 SHM + `RETRO_HW_CONTEXT_METAL=13` / `RETRO_HW_RENDER_INTERFACE_METAL=8`）、跨进程 `SHM_SLOT_IOSURFACE_ID=0xFE` 与 `apple_bridge.m` 零拷贝 MetalFX/光流/`CGLTexImageIOSurface2D` | 已编译 `cemu_libretro.dylib` 通过 ABI 与默认 `"Metal"` 实测；`IOSurfaceLookup`->MetalFX/光流及 IPC 零拷贝单测通过；合法 Wii U ROM 实机 3D 几何着色器出帧与吞吐对比待 QA 阶段配合游戏镜像复验 |
| QA-005 | P1 | 完成 v0.3 28 平台打包、文档/图标/中文化与 10 分钟长稳验收 | QA, UI, OPS | EMU-007, GFX-006 | 5 天 | 代码与工程收口已落地（v0.3 M3.4–M3.5）：`.wua`/Loadiine 内嵌 `iconTex.{png,tga}` 提取（`cover_extract.rs`）、全工作区 crate/Slint/`Info.plist` (`15.0`/`0.3.0`)/`retrobox.rc`/`.manifest`/`.desktop`/`.metainfo.xml`/NSIS 升版、`ubuntu-22.04`/`macos-15`/`windows-2022` 三端全 26 核 CI 流水线、`licenses/`（含 `vita3k-libretro` GPL-2.0+ 与 `parallel-gx2` MPL-2.0）归档与 macOS `vita3k_libretro.dylib`/`cemu_libretro.dylib` 实编打包 | `check-docs.py` 0 断链、`cargo test --locked` 与 `cargo xwin` 全过、28 平台 ABI 探针全通、`RetroBox.app` 装配通过；Linux Ubuntu 22.04 `readelf`/Windows CI 云端跑通及自备合法 PSV/Wii U ROM 10 分钟实机长稳待实机与 CI 触发复测 |


## 桌面局域网联机

| ID | 优先级 | 任务 | 负责人 | 依赖 | 工期 | 交付物 | 验收标准 |
|---|---|---|---|---|---|---|---|
| LAN-E1 | P1 | 修复开局与同房重开的跨流乱序失步 | BE, QA | LAN-B、LAN-C | — | 已完成会话与门控统一预填、冲突检查和回归测试 | 初始提交提前、迟到及零延迟场景均通过两局第 59、119 帧核对，冲突输入停止执行 |
| LAN-E2 | P1 | 联机关键消息可靠入队、核心准备超时与退出清理 | BE, QA | LAN-E1 | — | 已完成有界保序等待、后台准备、迟到结果隔离和异常清场 | 队满时有序交付或断开，初始化超时双方结束，断开后客机返回房间且个人存档不变 |
| LAN-E3 | P2 | 长局缓存回收、完整失步轨迹与邀请状态一致性 | BE, QA | LAN-E2 | — | 已完成滚动淘汰、临时文件记录和房主邀请确认 | 10 万帧缓存有界，重开前后双方轨迹逐字节一致，撤销及过期旧码不可用 |
| LAN-E4 | P1 | 双机实核长局、弱网、慢盘和异常断连 | BE, QA | LAN-E3 | — | 已完成 NES 无界面双机专项与回归，发行端完整矩阵待验收 | 检查点独立计时，慢盘不阻塞锁步，异常断流退出后可重建，初始摘要不一致不导出伪轨迹 |
| LAN-E5 | P1 | 统一 FCEUmm 发行核心与跨平台初始状态，验证实际游戏音画 | BE, QA | LAN-E4 | — | 构建统一及现有环境回归完成，Windows 与双桌面真机待验收 | 固定源码与编译选项，核对初始摘要、SRAM、检查点和音画，拒绝过期发行核心 |
| LAN-E6 | P1 | 优化实时音画并补齐长局统计与双桌面发行验收工具 | BE, QA | LAN-E5 | — | 已实现缓冲恢复、等待统计和双报告校验，双桌面实机待验收 | 按窗口核对帧间隔、音频回调、欠载与缓存，检查同局音画一致及末帧验证 |
| LAN-E7 | P1 | 高负载音频连续性和双桌面发行长测 | BE, QA | LAN-E6 | — | 受控压力与同机 30 分钟回环通过，极端负载及双桌面实机待验收 | 界面停取画面时继续提交音频，核对每端 PCM、欠载与帧间隔，区分回环长测和双桌面发行报告 |
| LAN-E8 | P1 | 极端负载下音频调度、队列延迟与双桌面验收 | BE, QA | LAN-E7 | — | 连续停顿、超额并发及 30 分钟回环通过，双桌面实机待验收 | 验证反复调度停顿、超额 CPU 并发和缓冲回落，双桌面拒绝同机接口与缺失延迟统计 |
| LAN-E9 | P1 | 编译、系统索引和磁盘叠加负载及同帧音画验收 | BE, QA | LAN-E8 | — | 已接入混合负载与 v4 时序检查，双桌面实机待验收 | 验证并发编译、索引覆盖、磁盘回读和音画连续性，双桌面要求可见窗口及同帧时序 |
| PERF-001 | P0 | PC+Android Phase 1 帧节奏/触控/唤醒/Windows 管道/首启 I/O 快赢 | GFX, AUDIO, PLAT | EMU-002 | 4 天 | 已完成：Win32 高精度定时 `FramePacer`、`WinPipeStream` 重叠事件复用、`SimThread` `Condvar` 唤醒与 PC/Android 轮询消除、Android `set_row_data` 触控合并与异步震动、去逐文件 `sync()` + 16 KB 页对齐 + `[profile.mobile]` | 全工作区单测及 `cargo ndk`/`cargo xwin` 零告警通过；Win/Android 真机 P99 实测采集待续 |
| PERF-002 | P1 | PC+Android Phase 2 无锁 SPSC 音频、GL 双 PBO、wgpu 双 staging 与 NEON 批处理 | GFX, AUDIO, BE | PERF-001 | 7 天 | 已完成：`StereoRing` 原子无锁队列（含 `burst_floor_frames` 自适应 AAudio 突发）与低延迟 Oboe hint、`GlFrontend` 双 PBO 与单遍翻转、`wgpu` 双 `MAP_READ` staging + 缓冲池、AArch64 NEON 转码与 8×8 分块旋转、Libretro 帧作用域 TLS 批回调 | `retrobox-video`/`retrobox-emulator`/`retrobox-android` 单测、交叉校验与小米 15 真机 `mslug`/`GC` `underruns=0` 通过；Mali/Win 音画长稳待测 |
| PERF-003 | P1 | PC+Android Phase 3 退游显存回收、库裁剪与移动端网格/FD/ADPF 温控 | GFX, UI, PLAT | PERF-002 | 6 天 | 已完成：PC `release_sentinel` 与按需 LUT、`refresh_library_filter` + 64 MiB 封面 LRU、Android 网格视口封面 LRU + 进游裁剪、SAF `ParcelFileDescriptor` 直读、`adpf.rs` + `ThermalGovernor` 分级热控闭环 | `retrobox-app` 84 单测与 `retrobox-android` 64 单测通过；物理机 30 分钟温控梯度实测待续 |
| PERF-004 | P1 | Phase 4 Android GLES 着色器、PC GL 直呈/Metal 异步与 AHardwareBuffer 零拷贝 | GFX, PLAT, QA | PERF-003 | 10 天 | 已完成：Android `gles_presenter.rs` (`#version 100` 14 滤镜/UV 裁切/色彩 FBO、暂停态截图与 `source-clip-*` 零拷贝回退)、PC `color_gl` 双纹理直呈、macOS Metal 命令跟踪异步化、`vulkan_frontend::ahb` 4 槽 `AHardwareBuffer` (`EGL_image_external`) 零拷贝链路 | `cargo test --locked --workspace` **653 passed / 0 failed / 99 ignored**、`cargo ndk` / `cargo xwin` / Gradle 全过；小米 15（Adreno 830）真机验收 GC/Wii U/PSV/PS2 `ahb-zero-copy` 与指定仪器测试 `14/14` 通过，Mali/Win 实测待续 |

## 最终审计说明

该清单保留原型、界面、同步、加密、WebDAV 和局域网配对任务。工期仍按单名全职工程师工作日估算。生产发布前必须完成最终计划中的安全、配对和真实设备验收。
