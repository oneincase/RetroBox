# RetroBox 跨平台复古游戏模拟器
## 最终计划评审与改进版 v1.0

## 1. 评审结论

项目继续采用 Rust 应用核心、Slint 界面、可插拔模拟器核心和 Provider 同步架构。上一阶段原型已经证明以下链路可以编译和运行：

- Slint 桌面界面、中文英文切换和页面状态
- 本地存档原子写入
- LocalFolderProvider
- 存档哈希、加密封装和冲突处理
- WebDAV Provider 的 HTTP 请求路径
- 局域网首次配对码和共享密钥派生
- 冲突、加密和配对码单元测试

最终评审将项目状态定义为“同步和界面原型完成，产品化安全能力和真实模拟器核心仍需继续开发”。不能把当前原型描述为已经具备完整生产同步服务或完整模拟器能力。

## 2. 最终产品边界

### 首发目标

- Windows、macOS、Linux、Android、iOS
- NES、SNES、GB、GBC、GBA、Mega Drive、PCE、部分街机和 PS1
- 本地 ROM 导入、游戏库、手柄、触摸、即时存档、基础滤镜
- 本地文件夹同步和 WebDAV 同步
- 端到端加密存档
- 中文和英文界面

### 暂不承诺

- Switch、PS3 等高复杂度主机（注：Wii U 与 PS Vita 已纳入 v0.3 桌面三端单独接入规划）
- Wi-Fi 自动发现和点对点局域网同步
- 多人联机
- ROM 或 BIOS 商店
- 云端托管 ROM

## 3. 审计后的架构

```text
Slint UI
  ├── HomePage
  ├── LibraryPage
  ├── GameDetailPage
  ├── PlayingPage
  ├── PauseOverlay
  └── SyncStatusCard

Rust application core
  ├── GameLibrary
  ├── SaveManager
  ├── TranslationCatalog
  ├── InputRouter
  └── SyncEngine

Sync layer
  ├── LocalFolderProvider
  ├── WebDavProvider
  ├── SyncProvider trait
  ├── ConflictResolver
  └── EnvelopeKey encryption

Platform layer
  ├── Window and file access
  ├── Audio and input
  ├── Signing and packaging
  └── Keychain or secure credential storage

Emulator cores
  ├── Libretro Adapter
  └── Native Rust Core Adapter
```

## 4. 关键改进决策

### 4.1 同步

- Wi-Fi 先作为 WebDAV 的网络环境使用。用户配置局域网 WebDAV URL 即可同步。
- 首次配对使用局域网配对码，不依赖真实账号服务。
- 配对码为 6 位数字，有效期 5 分钟。配对成功后双方派生同一存档加密密钥。
- 不把 Wi-Fi 自动发现放进首发同步承诺，避免引入广播、权限和网络安全问题。
- `SyncProvider` 继续作为唯一同步抽象，后续可增加 WebDAV、S3 和局域网 Provider。
- 存档必须绑定 `game_id`、ROM 哈希、平台、核心、槽位和内容哈希。
- 冲突覆盖前必须创建备份。

### 4.2 安全

- 当前原型使用 Argon2id 派生密钥和 ChaCha20-Poly1305 加密存档。
- 生产版禁止使用默认同步密码，密码必须来自系统 Keychain、Android Keystore 或 iOS Keychain。
- WebDAV 生产环境强制 HTTPS。局域网 HTTP 仅用于开发或用户明确接受的自托管场景。
- 配对码和派生密钥不能写入日志。
- 配对状态必须保存到系统 Keychain、Android Keystore 或 iOS Keychain。
- 正式版必须支持设备移除、密钥轮换和配对码重复使用保护。

### 4.3 界面

- 首页支持已有游戏、空库、扫描中和扫描失败四种状态。
- 所有主流程支持手柄焦点，不依赖鼠标。
- 桌面和移动横屏共享组件语义，使用不同布局。
- 文字必须由 Slint 组件渲染，不能固化在图片中。
- 同步状态出现在首页、游戏详情、启动前和设置页。
- 冲突弹窗提供保留本地、使用云端、稍后处理。

### 4.4 核心和平台

- 桌面端优先使用成熟 Libretro 核心。
- 移动端核心以静态链接或构建时打包为主。
- iOS 的 JIT、动态加载和商店分发单独验证。
- 高复杂度平台必须按独立项目评估，不能阻塞 S 级平台发布。

## 5. 最终开发阶段

| 阶段 | 目标 | 主要交付 | 退出条件 |
|---|---|---|---|
| F0 原型收敛 | 固定界面、同步接口和存档格式 | Slint 页面、双语、Provider、冲突和加密测试 | `cargo test` 通过，界面主流程可演示 |
| F1 桌面 MVP | 交付三桌面平台和 S 级核心 | 游戏库、核心适配、存档、输入、滤镜、打包 | 三平台安装和回归通过，P0 缺陷清零 |
| F2 本地同步 | 让用户在本地或 Wi-Fi WebDAV 中同步 | LocalFolderProvider、WebDavProvider、冲突和备份 | 两台设备使用同一 WebDAV 目录完成上传、下载和冲突恢复 |
| F3 配对与安全 | 完善局域网配对和安全存储 | 配对码、密钥存储、设备移除、密钥轮换 | 配对安全评审通过，密钥不落明文 |
| F4 移动 MVP | Android 和 iOS 真实设备 | 触摸、蓝牙手柄、移动存档和分发 | 真机完成导入、运行、存档、同步和恢复 |
| F5 发布候选 | 完成质量和发布准备 | CI、签名、崩溃报告、隐私、许可证包 | P0/P1 缺陷清零，发布清单完整 |
| F6 A 级扩展 | 增加 N64、Dreamcast、PSP、DS | 逐平台核心、性能和兼容性 | 每个平台独立达到性能和授权门槛 |

## 6. 最终验收门槛

### 功能

- 用户可以导入 ROM、启动游戏、暂停、保存即时存档和退出。
- 用户可以在中文和英文之间切换，当前页面和焦点保持不变。
- 本地存档损坏时不会覆盖有效备份。
- 同一 WebDAV 目录可被两台设备读取和写入。
- 两台设备同时修改时进入冲突流程，不能静默覆盖。
- 移除设备后，客户端不能继续使用旧的配对密钥同步。

### 性能

- S 级平台连续运行 10 分钟，音频无明显爆音。
- 同步操作不阻塞 UI 线程。
- 大文件上传有进度和失败重试策略。
- 移动端连续运行 30 分钟没有异常发热或后台恢复失败。

### 安全

- 存档在上传前加密，服务端不能直接读取内容。
- 设备密钥来自系统安全存储。
- HTTPS 证书错误不能被静默忽略。
- 日志不包含 ROM、BIOS、配对码、密钥或明文存档。

## 7. 当前实现与差距

| 能力 | 当前状态 | 下一步 |
|---|---|---|
| 桌面游戏库与封面 | 支持分别移除所有库记录或封面，保留 ROM、存档和原图，已完成过滤刷新拆分（`refresh_library_filter` + 常驻 `retrobox-library-refresh` 线程）及 320×480 / 64 MiB 封面字节预算与进游裁剪。已验证确认流程、边界缩放预算与重启后的移除状态 | 极端万条真实图库物理机滚动复测 |
| 多人联机（LAN-A / LAN-B / LAN-C / LAN-D / LAN-E1 / LAN-E2 / LAN-E3 / LAN-E4 / LAN-E5 / LAN-E6 / LAN-E7 / LAN-E8 / LAN-E9） | 增补设计 [`lan-netplay-design-v1.1.md`](./lan-netplay-design-v1.1.md) 已解决 3 项协议阻塞；LAN-A 已落地 `SessionMode::LanMatch` 个人存档零接触硬隔离、`FrameGate` 命令层帧门控、`PortBuffer`/输入清零与 FCEUmm 3×3×100,000 帧探针；LAN-B 新增独立 [`retrobox-netplay`](../crates/retrobox-netplay/Cargo.toml)（二进制协议编解码、`SessionFingerprint`、`RoomIdentity` + `OfflineInvite` + TLS Exporter SAS、`HostSession`/`GuestSession` 阻塞项 1–3 全状态机、`MemoryNetwork` 与真实 `quinn`/TLS 1.3 双流传输、`NetplayFrameGate`）；LAN-C 已落地 [`LiveMatchRunner`](../crates/retrobox-netplay/src/live.rs) 与 [`NetplayCoordinator`](../crates/retrobox-app/src/netplay_session.rs)、核心进程同步检查点摘要抓取、UI 浮层/失焦中立屏蔽不单端停机、`<= 4 Hz` 状态节流、`AudioOutput` 统计同步、再来一局与失步冻结 `.trace` 导出；LAN-D 已落地 Slint 联机房间大厅/客机加入/[`NetplayHudOverlay`](../crates/retrobox-ui/ui/pages/netplay_hud_overlay.slint)、零依赖 QR 码渲染、`UiIo::run` 后台异步绑定与双端实核 QUIC+UI 闭环（含 `Rematch` 新代次隔离、并发 QUIC 握手与延迟/消息校验加固）。桌面大厅已支持可选 mDNS 发布、附近房间列表与准入后按平台与本地 SHA-256 匹配，未命中时可在房间内手选重试。已验证本机私网接口发布发现和本机双端开局，详见[状态记录](./kickoff-status-v1.0.md)。已在本机双端验证 NES、SNES、MD、PCE 和 Atari 2600 的约 60 Hz 单文件卡带联机。MD 仅接受已验证的 Genesis Plus GX 构建和状态布局。桌面街机已接入 FBNeo 的 7 个 CPS 和 6 个 Neo Geo 游戏集、MAME 2003-Plus 的 11 个游戏集，支持双人锁步、自动选核心及 Neo Geo BIOS 摘要比对。其他原名归档已开放实验性检测、房主切换核心与客机跟随。拆分父集和独立 BIOS 已通过本机大厅验收，CHD 已接入隔离加载与摘要匹配，仍需完整磁盘游戏开局、逐游戏长局和特殊输入验证。LAN-E1 已统一开局和重开的中立帧预填，通过内存网络跨流乱序回归。LAN-E2 已覆盖关键消息队满处理、核心准备期限、异常退出与迟到任务清理。LAN-E3 已通过长局缓存、失步轨迹与邀请状态回归，10 万帧长测使用本机回环 QUIC 和模拟 Worker。LAN-E4 已用 Mac 与 Android 真机的临时无界面探针验证同源 FCEUmm、Wi-Fi 弱网、慢盘注入、断流与重新建房。LAN-E5 统一 FCEUmm 四端构建，Mac、Linux 容器和 Android 真机原始状态及音画探针一致，5 款本地游戏通过 Mac 双进程和 Mac/Linux 核心比对。LAN-E6 增加联机预缓冲、限速追帧、门控等待统计和[双端报告校验](../prototype/scripts/lan_accept.py)。LAN-E7 解耦模拟供音与界面取帧，增加 CPU 压力回归、PCM 入队核对和发行长测条件，受控压力与同机 30 分钟回环通过。LAN-E8 增加消息和帧回执唤醒、限速追帧、稳定后缓冲回落与同机私网地址检查。LAN-E9 引入分级缓冲、编译与索引及磁盘叠加验收、同帧预计播放和 Slint 渲染统计 | 继续验证物理音画延迟、Windows 构建、双桌面实体机有线及 Wi-Fi 实时音画、实体慢盘和多核心长局 |
| SDR 游戏色彩 | macOS、Windows 显示器配置转换及跨端饱和度、对比度、伽马调节。已验证 Mac 和 Android 模拟器的 Slint 色块窗口，详见[验收记录](./kickoff-status-v1.0.md) | Windows 实际输出、换屏和 Android 实体屏复测 |
| 多核心帧处理 | 软件帧减少一次复制，RGB565/XRGB8888/BGRA/A2B10G10R10 转码新增 AArch64 NEON 与 8×8 分块旋转，独立进程与音频/回读复用缓冲池，`audio.rs` 升级无锁 SPSC `StereoRing` 并新增 `SharedControl::burst_floor_frames` 自适应 AAudio HAL 突发长度，`callbacks.rs` 帧作用域无锁输入快照与 64 帧音频批处理，`GlFrontend` 接入双 PBO 异步回读。进程内共享硬件回读帧与 Metal 共享内存回退；Android 新增 Vulkan→GLES `AHardwareBuffer` 4 槽零拷贝环。已在 macOS 与小米 15（`38a4fe3d`）实测并全量通过单测与交叉校验 | 待在 Mali GPU / 120 Hz Android 与 Windows/Linux 实体硬件完成 P99 帧间隔与长时温控采集 |
| 桌面发布与升级 | 应用基线 0.3.1，打包注入 Beta / RC 版本；`0.3.1-rc.2`（`beta-latest`）已于提交 `7a6bc93` 公开发布含桌面六包 + Android ARM64 APK 的 7 产物 Ed25519 签名清单（`min_updater_version = 0.3.1-rc.2`）。正式版工作流依赖同提交 CI 并创建待验收草稿 | 补齐剩余真机门禁后推进 `v0.3.1` 正式版草稿与实包升级/回滚签收 |
| Wii U 图形包 | 桌面按游戏和 Cemu 虚拟路径分组，支持折叠、搜索和重启恢复，超分目标跟随物理视口 | macOS《荒野之息》已验证 1080p 与 FPS++ 20/60 档重启恢复及实测帧率，已核对三款日版游戏的包路径与 3× 下的分辨率优先级，待复测自定义包替换与长时负载 |
| Wii U 汉化包和 Mod | 桌面与 Android 均可在详情与暂停菜单（单层 [`WiiuModsOverlay`](../crates/retrobox-ui/ui/pages/wiiu_mods_overlay.slint)，含横屏 `short < 460px` 紧凑布局）启用、排序与添加/扫描包，按游戏持久化（Android 端 [`mods.rs`](../crates/retrobox-android/src/mods.rs) `wiiu-mods-v1.json`）并于启动时自动挂载。已在小米 15 真机验证《荒野之息》`汉化包` + `Linkle` 本体/6 个扩展同启简中画面、4 处覆盖冲突提示与优先级调度 | 待补测原生 Graphic Pack 自带优先级覆盖组合与 Windows/Linux 真实挂载 |
| Wii U 缓存预热 | Cemu 上报着色器和图形管线条目，首帧等待支持较大缓存，旧核心显示耗时。macOS 已验证《荒野之息》冷启动和有缓存启动 | 待用十分钟以上的大缓存及 Windows、Linux 实机复测 |
| Wii U 键盘双摇杆 | WASD 移动、方向键转视角、T/F/G/H 十字键。支持同时操作，八个摇杆方向可改键 | 在实际游戏中复测视角速度和斜向移动手感 |
| 按键映射设置 | 界面导航与 28 个游戏平台可直接选择，支持双列改键、冲突确认、按设备类型重置与暂停面板方向键操作；**2026-12-30 完成 PC 默认映射升级（非摇杆平台自动开启实体手柄左摇杆→十字键合成、双/单摇杆 3D 平台统一 `WASD`+方向键、6 键平台右手 `U/I/O + J/K/L` 格斗布局、街机 `1`/`5` 与 N64/2600 快捷键修正）及 Flash（Ruffle）默认开启键盘直连（全 PC 键含 `Shift/Ctrl/Alt/F1–F12` 直通 + 手柄/虚拟手柄自动合成 Flash 键盘事件）** | 实体手柄复测采集、取消、多设备切换与真实 Flash SWF 交互复核 |
| 键盘与手柄 | 无头测试覆盖同动作多键释放、四端口输入缓存、摇杆防抖与自定义方向键连发 | 实机复测热插拔、多手柄导航和暂停恢复 |
| NDS 快捷切屏 | 游玩顶栏、暂停菜单和确认键复用主/副屏切换入口。macOS melonDS 子进程实测五档切换与回环，单上屏屏蔽触控 | 补验 Windows、Linux、实体手柄和不同布局下的触控落点 |
| 显示着色器 | 着色器统一在预设行选择，调节强度、采样和倍率保留预设。桌面监控按直出帧统计，插帧列为 Beta，默认关闭且不建议开启。 [A/B/C 批](./shader-effects-plan-v1.0.md)新增 GB 四色、琥珀单色、街机荫罩、掌机 RGB 点阵、柔光 CRT、复合视频、曲面显像管、慢响应 LCD、荧光余辉和模拟录像带。已通过 macOS 面板、CPU、wgpu、Metal 及原生插帧对照。NDS、3DS 和 Wii U 已按布局开放，22 种组合在两条 GPU 路径上完成[实测](./kickoff-status-v1.0.md) | 复核 Citra 启动期快速切屏稳定性、非标准分屏、实体触控与三端长测 |
| 项目官网 | GitHub Pages 首页已同步更新至 `0.3.1-rc.2`（`beta-latest`，桌面六包 + Android ARM64 官方签名 APK 下载及 `v=rc2-1`），并保留 9 张界面截图与 28 平台检索体验 | 随本轮更新运行 `RetroBox Pages` 工作流刷新线上页面，后续随 `v0.3.1` 正式版切换稳定下载地址 |
| Android 与桌面联合发布 | `RetroBoxCore` `cores-v2026.12.30-rc.1` 已公开发布为四端预发布归档并锁定于[版本锁](../prototype/scripts/core-release-v1.json)；主仓库 `0.3.1-rc.2`（`beta-latest`，Android `versionCode 13`，CI `52697524856`）已完成七产物（桌面 6 包 + Android APK）与 `release-v1.json` 验签及公开预发布，配合本地 `0.3.1 / 11` 小米 15 真机 `10 -> 11` 保档、macOS `5200548` 私签与 CrossOver Windows 阶段验证 | 仍待物理 `16 KiB` 页 Android、Windows 实体硬件 NSIS/FreeJ2ME、Linux 实机交互验收（本轮跳过）、多端真机同步及按需确认 macOS 公证后切出正式 `v0.3.1` (`Latest`) |
| 桌面构建与加载 | macOS 默认本机验收与打包，经同提交草稿交接。Windows、Linux、Android 在远端构建。固定 Rust 1.97.1，Linux Vita3K 指定 Python 3.12，探针覆盖 28 项配置和 26 个库，锁定 61 个 Buildbot 输入并加入制品来源和签名前摘要检查，Unix 支持原子交换与中断恢复，RC1 支持仅含 local 槽位的独立目录迁移，两个 NES 样本已跨核心复读，更新前复核摘要并探测新界面，Windows 两种模式共用逐文件回滚助手，支持未完成事务重放、容量预检及 2 MiB 恢复预留，待六包实测 | 三端桌面、加载与打包作业通过。待真实音频手柄环境与安装升级回滚复核 |
| 槽位与中断恢复 | Wii U 和 PSV 原生目录恢复时标记提交失败会回滚，桌面退出捕获失败提示重试。两平台故障注入通过，真机双端读档待验。同一核心跨构建尝试恢复即时档，桌面写回前独立保留升级前的版本。核心仍可能拒绝旧格式。 手动槽 0–9、自动槽 99 和原生槽 100 编号独立。分步发布中断后校验并补交元数据 | 实机强制退出和断电演练，核查旧版缺元数据备份 |
| 启动与任务调度 | 启动准备和退出写盘移入后台，同步、封面、检查按类排队，IPC 和运行时已拆出子模块 | 无封面万条合成索引回归通过，真实封面库与原生窗口冷启动待实测 |
| Android 宿主 | 除上述 26 核心 / 28 平台全 stack 交付与 v0.4 体验对齐（顶栏 4 页签 `MobileNetplayPage` 单层下钻、`MulticastLock`、离线 `QrScannerActivity`、PS2/PSV 各向异性过滤、3DS 五档切屏与单上屏屏蔽、`CoreOptionsOverlay` Wii U 图形包树与着色器预热、`MobileSettings` 音量与库维护）外，**已完成直出 FPS + Android CPU/GPU/功耗/热态性能监控、Wii U `SwitchPro` 虚拟手柄布局（[`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) `Layout 7`）、Wii U 汉化包/Linkle Mod 挂载与横屏紧凑弹窗（[`mods.rs`](../crates/retrobox-android/src/mods.rs)）、及《荒野之息》帧率专项优化**（[`cemu-libretro-08-android-perf.patch`](../prototype/scripts/cemu-libretro-08-android-perf.patch) `-O3` + `s_render_ahead` `60%` 帧等待、Vulkan `HOST_CACHED` 读取与 [`hw_buf_pool`](../crates/retrobox-emulator/src/libretro/core.rs) 池复用、[`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) 多核重编译默认项及 [`PackSettings::seed_android_botw_defaults_if_missing`](../crates/retrobox-emulator/src/wiiu_packs.rs)）；全工作区 `570 passed / 0 failed / 98 ignored`（`--lib` `479 passed`、`ui_tests` `56 passed`）、ARM64 `cargo ndk check`、`build-android.sh --offline`（`app-debug.apk` `1,051,572,755 B` / 134 项校验）通过，且在**小米 15 真机（`38a4fe3d`）**实测《荒野之息》首启自动注入配置、汉化与 Linkle Mod、Switch Pro 按键、CPU/GPU/功耗遥测（菜单 `57.9–61.1 FPS`、神庙全效 `32.9–37.5 FPS`）与横屏紧凑 Mod 界面（[`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md)） | 连机实机补测 Camera2 实时扫码、Android 建房反向扫描、`MobileSettings` 库管理及 3DS/PS2/PSV 新增选项；另续推进 VPN (`tun0`) 提示、真实 HTTPS 双机配对与 `16 KiB` 内核页 `--release` 出包 |
| 工程结构 | 联合发布使用 [RetroBoxCore 版本锁](../prototype/scripts/core-release-v1.json)（四端 `android-arm64` / `macos-arm64` / `linux-x86_64` / `windows-x86_64` 均已锁定 `cores-v2026.12.30-rc.1` 草稿并通过分块下载与回下载校验，辅以统一验收入口 [`pre_release_accept.py`](../prototype/scripts/pre_release_accept.py)）。归档缺失或摘要、提交与清单不匹配时阻断打包。四端结果以[发布复审](release-review-0.3.1-v1.0.md)为准。仓库根已建立 10 个 crate（含独立 retrobox-android 宿主） 的 Cargo workspace（Phase 0–7 与 v0.3 M3.0–M3.5 / Batch 1–3 收口，见 `docs/kickoff-status-v1.0.md` 与 `docs/project-structure-optimization-plan-v1.0.md`），**并在同级目录拆出独立核心维护仓 `../RetroBoxCore`**（27 个 pinned Git submodules、30 个补丁、61 个 Buildbot 锁、四端脚本与独立 CI，本仓 Rust 工作区 / 打包脚本 / Android Gradle / MoltenVK 路径解析均已支持 `RETROBOX_CORE_DIR` 与 `../RetroBoxCore` 优先解析并保留仓内回退）：`retrobox-domain`（含统一工作区核心解析 `dev_core_dir_for_workspace`、`dev_freebios_dir_for_workspace` 与哈希/容器解析/SFO+XML 公共辅助）、`retrobox-library`（纯 Rust RFC 8878 `zstd_pure`）、`retrobox-save`（即时存档 + PSV/Wii U 作用域原生存档打包）、`retrobox-sync`、`retrobox-platform`、`retrobox-video`（CGL/WGL/EGL + Win/Linux Vulkan + macOS `IOSurface` 64×64 GPU 探测零拷贝 + `DesktopEnhancementHost` 2s 探测缓存）、`retrobox-emulator`（全桌面三端隔离 + 平台独立 `core-saves/<platform>/` + `SessionContext` 状态收敛 + 外置 `options_zh` TSV 表 + 2s/120ms 分档退出落盘与 `ACTIVE_SAVE_REAPERS` + `"RBIP"` v1 IPC 握手 + 真双摇杆/4 端口 + `configure_bundled_jre_env` + 硬件振动/音频时钟 DRC pacing）、`retrobox-ui`（共享 `WindowChrome`/`SettingsRow` + `760×480` 全页响应式 + 虚拟 `L2/R2/L3/R3` & Wii U 布局切换 + 选项搜索/分类 + `250ms/32ms` 动态降频 &真 LRU 封面懒加载）、`retrobox-app`（`lib.rs` 桌面收口 + `bindings/`/`graphics/` 拆分 + `tests/ui/` 独立 UI 集成测试 + Windows `robocopy`/PID 更新回滚加固 `updater.rs`）；各 crate 启用 `#![deny(warnings)]`；`prototype/scripts/`（锁定上游核心 commit SHA、网络/DMG 重试、分块 `Range` 归档下载、`--verify` 清单验签与 `pre_release_accept.py` 预发布检查、严格补丁检查、macOS Ruffle 静态 OpenSSL 与 `otool -L` 审计、Windows MSYS2 MINGW64 隔离与 `vcpkg` 基线自动拉取、Linux `clang-20`/`ld.lld-20`/OpenSSL/`libusb` 依赖收口与 `CLEAN_CORE_BUILD_DIRS=1` 盘空间清理、发行版本取自应用 Cargo 基线 / `--min-updater=0.3.1-rc.2` / macOS `LSMinimumSystemVersion=15.0`、`[profile.release]` + 核心 strip + DMG `ULFO`）与 `.github/workflows/{ci,cores-ci,release}.yml` 已全面对齐 **`macos-15` / `windows-2022` / `ubuntu-22.04`（`GLIBC <= 2.35`）**：日常分支/PR 仅跑轻量 Rust/文档/脚本 lint 与 5 项 Python 门禁测试，核心物通过四端版本锁复用，`release.yml` 在打标签（`v*.*.*`）或手动发布时强制校对完整四端锁、7 产物清单与签名 | 待真机与 Windows/Linux 实包 CI 复测，注入正式签名密钥与公证后完成 `v0.3.0 -> v0.3.1` 端到端放行；原 `iOS` / `Android` 移动端后续迭代计划见 [`v0.4+`](./platform-adaptation-plan-v0.2.md) |
| 界面 | 已完成无边框圆角窗口（`no-frame: !root.native-frame`、`window_shell.rs` 跨端最大化防 Win32 `WS_CAPTION`/Linux X11 标题栏重绘及无混成器 X11 回退、自定义矢量应用图标与 macOS Dock/`.icns` 图标、顶栏拖拽移动 + Linux Wayland `drag_window()` + 双击最大化、macOS 左上角悬浮显现三大键 / Win+Linux 右上角紧凑三键及游玩页顶部条 `caption-hovered` 防滞留、快速保存退出图标 + `ExitConfirmOverlay`）与 8 类完整设置（含监控角落切换、更新通道/自动检查/镜像源/更新日志/取消与跳过、`WebDAV` 焦点操作、`Cores`/`BIOS` 键鼠切换与列表滚动、`Start`/顶栏胶囊一键跳转第 8 类「关于与说明」页与开源许可、**`ControllerMapper` 全独立 `"ui"` 界面导航键与 28 核心专属交互式映射器：各核心仅亮起真实支持的键位并附特性/外设与 P1–P4 多手柄端口分配、震动测试、键盘直通、PS ○↔× 互换及体感灵敏度/模式切换；暂停菜单 `Controls` 可运行期锁定改键当前核心**）、**`LaunchExitOverlay` 游戏启动（含归档解压实时百分比）/ 安全退出过渡页**、`HomePage` / `LibraryPage`（**含 Wii U / PSV 1:1 内嵌图标封面软虚化暗底居中展示**）、`PlayingPage`（**含鼠标 Alt/右键倾斜及 `Shake (F7)` / `R-Tilt (F8)` 虚拟体感操控**）、`DetailPauseOverlay`、`CoreOptionsOverlay`、`AboutOverlay` / 28 平台矢量图标；已补 `TestingBackend` 无头回归 | 用实体手柄和用户自有游戏在真实 Windows / Linux / macOS 桌面环境实机复测最大化、多手柄震动/体感与分平台手柄直采、暂停截屏封面，继续验证移动端真机横屏触控与大库极限滚动帧耗时 |
| 画面管线 | 统一显示路径（本地核心与 NDS 子进程共用）+ 分层画面配置（单游戏/平台/全局 + 一键全量重置 + 当前帧 PNG 截图）+ 扫描线/CRT/LCD 滤镜 + 画面比例（含「拉伸铺满」与默认非双屏「横屏铺满」策略：横屏 `w > h` 拉伸铺满、竖屏/双屏保持原比例）与整数倍率 + 暂停实时预览已入代码（GFX-001 至 GFX-004）；**v0.5.100 新增通用画质增强顶层抽象层（`retrobox-video::enhance`，含去重/场景突变/滞回热控/wgpu+CPU 兜底）与 macOS MetalFX Spatial + Metal 光流插帧后端（`GfxOverlay` 已接入超分辨率/锐化/插帧调节）；v0.2 M2.3 已将 `gl_frontend` 重构为 macOS CGL / Windows WGL / Linux 动态 EGL 三端无头 OpenGL（支持 `gl_core_version_supported` 精确版本探测）、新增 `vulkan_compute_usable` 队列探测与 `DesktopEnhancementHost`（Windows `wgpu` 保持原生 DX12/Vulkan 自动择优）；`PerfHud` 明确拆分核心后端与前端显示增强标签（[`rendering-backend-fit-v1.0.md`](./rendering-backend-fit-v1.0.md)）**；**v0.2 完成超分/插帧 P1–P4 稳定化与零拷贝呈现升级：修复 `SimThread`/`Remote` FIFO 帧序、重复帧保活 `paced_queue`、`try_send` 背压保留 `last_meta`、`DualScreen.split_y_px` 缩放、`SuperRes::Off + FrameGen` 滤镜保留及 1:1 锐化不旁路；Metal 与 `wgpu` 升级为 2 级金字塔光流 + GPU RetroMask，优化 `CadenceTracker`/`ThermalGovernor` 稳态；接入 Slint `RenderingNotifier`（`6/12/16ms` + `CADisplayLink`）与 macOS 8 槽位 `IOSurface` → OpenGL FBO blit 零拷贝呈现；接线 `SuperResQuality` 分辨率缩放、`SuperResMode::Quality` 区分与 `PerfHud` 真实呈现 FPS / `fg_badge` / `fg_throttled` 遥测**；PSP/PPSSPP、PCSX-ReARMed、Beetle PCE 和 MAME 2003-Plus vector 内部分辨率 option 已接入画面设置；**2026-12-27 完成 Metal Flow 高刷节律与 1440p 实机转视角稳定性升级：新增 `host_dup_frames` 与 `observe_fingerprint_with_seq_dups` 消除加载停顿与宿主去重引起的 `15fps`/`~60fps` 伪插帧锁定，`SingleShot` `pace_timer` 对齐 `120Hz` 投递，`apple_bridge.m` 升级 3 级 Luma+色度金字塔、共识离群点过滤、静止 HUD 保护、前后端点一致性解遮挡、主关键帧置信权重与局部对比度恢复以及高清曲面 CRT 单 pass 内联采样（`30 -> 120 FPS`，海拉鲁 120Hz 旋转视角连续抓拍验证无锐度脉冲与残影闪烁）** | 推进桌面端真 ROM 高刷长时间交互游玩验收及 Windows/Linux/iOS/Android/HarmonyOS 实机真卡与跨平台零拷贝呈现回归；按需评估 Libretro `D3D11/D3D12` 核心上下文与继续探测 melonDS 等核心的实际内部倍率选项 |
| 本地存档 | 核心序列化接口 + 电池 SRAM（`.srm` 启动恢复与退出原子落盘）+ 槽位元数据（时间/体积/核心）与删槽位操作已接入 `retrobox-save` 与 `ui_io.rs`；**Batch 3C 已补齐 PSV（`ux0/user/00/savedata/<tid>`）与 Wii U（`mlc01/usr/save/<tid>`）按标题作用域目录快照/原子还原（`NATIVE_SAVE_SLOT = 100`，排除升级/DLC/shaderCache）及启停与云冲突检查闭环** | 真机验收跨会话 SRAM/即时存档恢复、PSV/Wii U 跨机原生存档同步与极限磁盘空间失败 |
| 冲突处理 | SYNC-004、SYNC-006 在桌面与 Android 自动选择同槽最新有效存档并备份旧进度。macOS 与 Android 模拟器 FCEUmm 同版、跨版本即时档及 SRAM 往返通过，目录槽 100 有合成回归 | [验收矩阵](cross-platform-save-acceptance-v1.0.md)仍缺物理双机、Windows/Linux、独立离线时钟偏差与其他核心真实读档 |
| 端到端加密 | 已完成原型，加密口令/WebDAV 密码与元数据 Token 统一经 `CredentialStore` 存储，不再写入明文 JSON | 桌面 WebDAV 已验证分代提交和口令迁移重试，待系统密钥库中断测试及 iOS Keychain 与 Android Keystore 真机互联复核 |
| WebDAV Provider | 已接入设置页 WebDAV HTTPS 表单、`test_connection` 测试连接、启动前云端检测、`Sync All` 批量同步与备份恢复 | 增加真实自托管 HTTPS WebDAV 服务长稳集成测试与大文件断点续传 |
| 局域网配对 | 已实现本地配对码与监听网卡切换/刷新、手动 IP/PIN 校验、5 分钟 UI 倒计时、SPAKE2 元数据交换（设备名/平台/在位端口）及 `PresenceServer` 实时在线状态与毫秒延迟探测 | 两台物理设备实际配对与长时弱网验收 |
| 设备移除 | 支持本机完整解绑、`paired-devices-v1.tsv` 持久化已配对设备清单与**单选指定设备独立移除**；移除指定设备或轮换密钥（`SYNC-009`）均通过 WebDAV 远端清单、候选密钥、条件写入、读回验证及 `PresenceServer` 密钥同步刷新来即时作废旧设备权限 | HTTPS 回环重启及 `PresenceServer` 密钥失效测试通过，待跨物理设备多机协同与服务端主动撤权演练 |
| Wi-Fi | 可使用局域网 WebDAV URL | 后续评估自动发现和点对点协议 |
| 模拟器核心 | v0.5.8 起 22 个平台、v0.5.11 起 23 个平台（+GameCube/Dolphin）、v0.5.51 起 26 个平台（+PS2/Flash/J2ME）已接入真实 Libretro 核心（NES/FCEUmm、NDS/melonDS、GB/GBC/Gambatte、GBA/mGBA、SNES/Snes9x、MD/Genesis Plus GX、PCE/Beetle PCE、街机/FBNeo+mame2003p 备选、PS1/PCSX-ReARMed、PSP/PPSSPP、3DS/Citra fork 实验性需自备核心；v0.5.8：SMS/GG/Sega CD→Genesis Plus GX、Atari 2600→Stella 2014、WonderSwan/NGP/PC-FX/Saturn→Beetle 系列、32X→PicoDrive、Dreamcast→ParaLLEl DC、N64→Mupen64Plus-Next；v0.5.11：GameCube→Dolphin（`.iso` 按 GC 魔数消歧）；v0.5.51：PS2→PCSX2（`.iso` 按 PVD+SYSTEM.CNF BOOT2 消歧，需自备 BIOS）、Flash→Ruffle（`.swf`）、J2ME→FreeJ2ME（`.jar`，需系统 JDK）；内部倍率新增 N64、Dreamcast、GameCube），平台差异收敛到 platforms.rs 档案表；光盘镜像平台（PS1/PSP/3DS/PS2）走大镜像懒加载——流式 SHA-256、need_fullpath 核心只接收路径、镜像不驻留内存；**v0.5.106 起在 Unix/macOS 默认将全部平台统一纳入 `--retrobox-core-worker` 独立核心子进程隔离**（`RETROBOX_IPC_FD=3` / 4K POSIX `shm_open` 双缓冲帧环 + `setsid()` 进程组与父进程哨兵 + 专属异步 `retrobox-remote-sim` 帧泵 + `UiIo` 双泳道解耦 + 瞬时非阻塞 `shutdown_async` 后台 `killpg` 回收，彻底防信号/Mach 异常污染与退卡冻结，补齐远程 SRAM、键盘回调、`DEVICE_POINTER`/`DEVICE_MOUSE` 全画幅触控点击悬停与快点保序锁存、多碟切换、`core_lost` 与实时选项缓存；`SimThread`/`Runtime` 同步具备有界等待与超分隔离回收）；**v0.3 M3.0（`INPUT-005`）已补齐独立 `ENV_GET_SAVE_DIRECTORY`（`<root>/core-saves/<platform>/`）、`SET_GEOMETRY`/`SET_SYSTEM_AV_INFO`/`SET_MESSAGE(_EXT)`/`SHUTDOWN`/`GET_SENSOR_INTERFACE`、`SET_HW_SHARED_CONTEXT`（Win WGL / Linux EGL / macOS CGL 共享上下文）与 4 端口真双模拟摇杆透传**；**2026-12-26 进一步完成 `"ui"` + 28 核心全独立 `CoreInputProfile`、`ENV_SET_INPUT_DESCRIPTORS` / `ENV_SET_CONTROLLER_INFO` / `set_controller_port_device` / P1–P4 多端口 `FRAME_STATUS_MULTI_RUMBLE` 与 6 轴 `SENSORS_SET` 虚拟体感引擎（鼠标拖拽/右摇杆倾斜/摇一摇 + `HardwareMotionSource` trait）、多手柄 UUID 端口分配**；**v0.3 M3.1（`EMU-007`）已完成 PS Vita（`psv`/`vita3k_libretro`）第 27 平台全栈接入（`.vpk`/`.pkg`/`.zip`/NoNpDrm `eboot.bin`+`\0PSF` 识别、`REQ_PSV` 固件巡检、`sce_sys/icon0.png` 与 No-Intro 元数据、`Double Buffer` Vulkan 适配、前/后触控提示、`vita3k_*` 选项翻译及 macOS 15+/Ubuntu 22.04 `GLIBC <= 2.35`/Win 构建脚本）**；**v0.3 M3.2（`EMU-008`）已完成 Wii U（`wiiu`/`cemu_libretro`/`parallel-gx2`）第 28 平台基线接入**；**v0.3 M3.3（`GFX-006`）已实现 macOS 15+ Cemu 原生 Metal 离屏 SHM 与跨进程 `IOSurface` 零拷贝（`cemu-libretro-{01-metal-headless,02-metal-backend}.patch`、4 槽 `'BGRA'` `IOSurface` 环、`RETRO_HW_CONTEXT_METAL=13` / `RETRO_HW_RENDER_INTERFACE_METAL=8`、`SHM_SLOT_IOSURFACE_ID=0xFE` 直入 `apple_bridge.m` MetalFX/光流与 `CGLTexImageIOSurface2D`，并在本机编译出 `cemu_libretro.dylib` 通过 ABI 与默认 `"Metal"` 实测）**；**v0.3 M3.4–M3.5（`QA-005`）已完成 Wii U `.wua`/Loadiine/`.zip` 嵌 `.wua`/16-bit TGA 与 PSV 多形态内嵌封面提取与库离线自动回填、全部 9 个 crate/Slint/`Info.plist` (`15.0`/`0.3.0`)/`retrobox.rc`/`.manifest`/`.desktop`/`.metainfo.xml`/NSIS/打包脚本与 `ubuntu-22.04`/`macos-15`/`windows-2022` CI 升级，并在本机实编出 `vita3k_libretro.dylib`（49M）与 `cemu_libretro.dylib`（23M），全 28 平台 / 26 核心 `all_bundled_cores_pass_abi_and_loader_probe` 通过**；已接 av_info 时序、RGB565/XRGB8888 帧格式、`ENV_GET_LANGUAGE`（中文/英文）与 `V1/V2_INTL` + `options_zh.rs` 全平台核心高级选项简体中文化、日志接口与 SET_ROTATION 竖屏转正；另有 ROM 扫描入库、动态游戏卡片、搜索、封面缓存、全平台自动封面（26 个有上游 `libretro-thumbnails` 与 No-Intro/Redump/Nintendo DAT 支撑的平台全量在线封面与标题匹配：`MAME`/`FBNeo` 街机 XML+缩略图、扩展名细分、光盘镜像规范化标题回退、`Boxarts -> Titles -> Snaps` 404 自动顺延与 `libretro-database` 路径修正；`Flash`/`J2ME` 上游 404 保持自定义服务/本地兜底）、在线元数据队列、鉴权限流 TTL 缓存、桌面/iOS 凭据存储和 Android Keystore JNI 桥接、macOS App 打包、收藏/最近排序、动态主页、统一画面管线（wgpu compute 滤镜 + CPU 回退 + 暂停画面设置面板）、cpal 音频输出、运行循环、独立核心+多手柄 P1–P4 轮询（含摇杆/体感/震动反馈）和即时存档读写 | 使用自备合法 `.vpk` / `.wua` / `.rpx` 完成 PS Vita 与 Wii U（macOS Metal `IOSurface` 零拷贝 & Win/Linux Vulkan）10 分钟实机音画/热控长稳与切换退卡验收，并在 GitHub CI 验证 Linux `ubuntu-22.04`（`readelf` `GLIBC <= 2.35`）与 Windows `windows-2022` 云端核心编译打包，补齐 macOS 公证签名与三端真机交互复测；GPL-3.0 非商业定位下 Snes9x/GPGX/FBNeo/mame2003p 许可允许分发，商业发行需替换 |
| 3DS Vulkan 转译（实验） | v0.5.43 起按 3DS 转译设计提案落地（提案已随实施移除）：补丁版 Citra libretro（恢复 citra_graphics_api、headless swapchain、present 信号量/布局/所有权修复）+ RetroBox Vulkan 协商早接接口 + `RETROBOX_3DS_BACKEND=vulkan` 开关 + libretro.h enum 修正（OPENGL_CORE=3/OPENGLES3=4）；v0.5.98–v0.5.99 纳入 `--retrobox-core-worker` 独立子进程并统一单一 `libMoltenVK.dylib`，默认启用 `citra_use_hw_shaders = enabled` 并通过 [`citra-libretro-hwasync.patch`](../prototype/scripts/citra-libretro-hwasync.patch) 在 MoltenVK 下屏蔽 `VK_EXT_index_type_uint8` 根治 `MTLRenderCommandEncoder` 拆pass爆 `IOAccelerator (graphics)` OOM（见[`3ds-vulkan-devicelost-analysis-v1.1.md`](./3ds-vulkan-devicelost-analysis-v1.1.md)），同时新增并默认启用 `citra_async_shaders = enabled`（后台异步编译着色器与管线，保留 `citra_use_hw_shader_cache = disabled` 避免启动 `vkCreatePipelineCache` 卡顿）、`DeviceLostError` 等待防死循环保护，以及 [`citra-libretro-syncpresent.patch`](../prototype/scripts/citra-libretro-syncpresent.patch) 强制 `async_presentation = false` 对齐 libretro 单 VBlank 同步交帧契约以消除 3× CG 过场音频 DRC 降频至 ~41 FPS 的问题 | 自备可运行 3DS 内容的完整长稳交互验收、StreetPass/CEC 等模拟层问题、Citra GPLv2+ 许可核对 |
| PSP 画质 | v0.5.47 在 macOS 默认探测 Vulkan，PPSSPP 1–8×、AF、xBRZ、MSAA 按配置启动。实测 8× 回读、重开切换及存档往返。v0.5.49 通过 8× 共享队列争用 10 分钟测试 | 高画质组合性能与跨机型回归 |
| GameCube Vulkan 后端 | v0.5.46：Dolphin libretro 的 Vulkan 后端接入（GET_PREFERRED_HW_RENDER 返回 true、headless CAMetalLayer Metal surface 协商、A2B10G10R10 回读）；实机风之杖 Vulkan 标题画面/存档/退出正常 | 其它 GC 游戏回归、性能对比 |
| Vulkan 前端后端 | 阶段 1-4 已交付（详见 kickoff-status v0.5.2 / v0.5.3 / v0.5.4 / v0.5.5）：ash 0.38、loader 探测、libretro Vulkan ABI、Vulkan image 回读；阶段 4 后台模拟线程（sim_thread.rs）+ 有界 frame queue + frame pacing，`tick_raw` 不再同步 retro_run；暖 vkshadercache 卡启动已修。macOS 实测 MoltenVK + Apple M5，PPSSPP 真实 PSP ROM。v0.5.49 将核心提交与回读纳入同一队列锁，验证双线程 4,000 次同队列提交及补丁版 Citra、Dolphin 出帧与卸载 | 已补充兼容验证脚本，3DS/GC 各完成 600 秒压力测试。阶段 5-7：iOS 生命周期、零拷贝与多平台打包；UI 响应性/音频·画面长时间稳定性的真机验收 |

## 8. 发布前必须补齐的事项

1. 配对密钥的系统安全存储和密钥轮换。
2. 配对码过期、重复使用和设备移除测试。
3. WebDAV 真实服务集成测试。
4. 模拟器核心的合法分发和许可证清单。
5. ROM 哈希与存档绑定的迁移策略。
6. 网络中断、重复上传、半写入和冲突恢复测试。
7. Windows、macOS、Linux、Android、iOS 发布构建。
8. 中文字体回退、长文本和可访问性回归。

## 9. 最终基线文件

- `prototype/` 是当前可运行实现基线。
- `docs/kickoff-status-v1.0.md` 记录已开工的垂直切片和下一批任务。
- `docs/platform-adaptation-plan-v0.3.md` 与 `docs/v0.3-psv-cemu-integration-plan-v1.0.md` 是 v0.3 桌面 PSV + Wii U（Cemu Mac Metal）接入规划与移动端暂缓延后口径。
- `docs/rendering-backend-fit-v1.0.md` 是按「宿主 OS × 模拟系统」二维最优适配度的渲染后端架构与新核心准入规范。
- `docs/project-structure-optimization-plan-v1.0.md` 是工作区收口与结构优化拆分计划。
- `docs/slint-component-spec-v0.2.md` 是界面组件和状态规格。
- `docs/ui-audit-and-optimization-v0.2.md` 是界面审计记录。
- `docs/sync-design-v1.0.md` 是同步和安全设计。
- `docs/final-development-backlog-v1.0.md` 是最终任务清单。
- `docs/final-development-backlog-v1.0.csv` 是可导入项目管理工具的版本。

## 10. 评审后的结论

建议继续推进 F1 桌面 MVP，同时将 F2 本地同步作为并行工作流。局域网配对和移动端分发不应在没有安全存储、配对过期策略和真实设备测试之前进入发布阶段。当前原型适合作为工程基线和交互演示，不能直接作为生产同步客户端发布。
