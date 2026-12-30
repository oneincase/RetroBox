# RetroBox 桌面客户端说明

这是一个可运行的 Rust + Slint 跨平台复古游戏模拟器（入口已迁至 `crates/retrobox-app/`），支持界面交互、双语切换和本地/WebDAV 端到端加密存档同步流程。

## 运行

在仓库根目录执行：

```bash
cargo run -p retrobox-app --bin retrobox
```

指定数据目录：

```bash
RETROBOX_DATA_DIR=/path/to/shared-folder cargo run -p retrobox-app --bin retrobox
```

默认目录是当前工作目录下的 `.retrobox-data/`，结构如下：

```text
.retrobox-data/
├── local/    # 当前设备本地存档
├── remote/   # 本地文件夹 Provider 的共享端模拟目录
└── backups/  # 冲突覆盖前的备份
```

## 已实现

- 本地即时存档原子写入
- SHA-256 内容哈希
- LocalFolderProvider
- 同步状态 `local-only`、`syncing`、`synced`、`conflict`、`failed`
- 本地与共享端双向同步
- 冲突选择保留本地或使用云端
- 冲突覆盖前备份
- 中英文界面切换
- 同步、加密、配对和核心状态回归测试
- 真实 Libretro NES 核心适配器，见 [NES_CORE.md](NES_CORE.md)
- 统一画面管线（wgpu compute 滤镜 + CPU 回退 + 暂停实时预览）、cpal 音频输出、ROM 文件选择、60Hz 运行循环和 gilrs 手柄输入
- NES ROM 扫描、SHA-256 入库、真实游戏启动/退出和即时存档读取
- 可滚动游戏库卡片、标题/平台搜索和同名 `.png`、`.jpg`、`.jpeg`、`.webp` 封面发现
- 封面缓存、收藏状态、最近游玩时间和平台筛选/最近排序
- 可配置在线元数据服务、后台封面下载队列、重试和离线回退
- 元数据服务适配器接口、Bearer/API-Key 鉴权、客户端限流和 TTL 缓存
- 元数据凭据优先使用系统安全存储，首次运行可从环境变量迁移
- Android Keystore JNI 桥接源码和真机测试骨架

## 当前限制

- `remote/` 是共享文件夹的本地模拟，不是网络服务
- 没有账号服务、S3 Provider、系统安全存储或 Wi-Fi 自动发现
- 未提供或未配置对应核心动态库时，无法启动真实游戏核心（全核心源码与构建已收敛至同级 `../RetroBoxCore`，本仓保留 `prototype/scripts/` 委托入口与独立回退）
- 未加载 ROM 时 UI 使用占位游戏封面和画面

## WebDAV / Wi-Fi 配置

### macOS 首次配对

1. 两台 Mac 连入同一局域网，在已有存档密钥的设备打开「设置 → 局域网配对 → 生成配对码」。
2. 在另一台设备输入主机显示的 IPv4 地址和六位码，点击「配对」。主机使用默认路由对应的私网地址，监听 TCP 38471。请允许本地网络访问。如果 VPN 改变了路由，请先确认地址可达。
3. 邀请在五分钟后失效，可以手动取消。连接尝试会消耗邀请码，输错后需要重新生成。已有不同密钥时保留原密钥。
4. 两端使用 SPAKE2 协商临时会话。主机通过该会话共享随机存档密钥，macOS 将其保存在钥匙串。旧版 pairing.state 不会被自动导入或删除。升级时请先保留旧设备和本地存档，旧版密文需要原密钥才能读取。

### 传输已保存的槽位

配对只共享密钥。两端需要配置同一个已存在的 WebDAV 目录。示例中的用户名和密码指自托管服务的凭据，RetroBox 无需注册账号。

```bash
RETROBOX_WEBDAV_URL=https://dav.example.org/retrobox \
RETROBOX_WEBDAV_USER=alice \
RETROBOX_WEBDAV_PASSWORD="$DAV_PASSWORD" \
cargo run
```

打开同一 ROM，选择相同的手动槽位。发送端先保存，再进入「设置 → 立即同步」。接收端同步后回到游戏菜单读取该槽位。未配置地址时，立即同步仅复制到本机数据目录下的 remote 文件夹。未保存的游戏进度不会自动传输。

调试时可设置 RETROBOX_SYNC_PASSWORD 覆盖配对密钥，设置后暂停新配对。HTTP 仅限本机回环测试。服务需支持条件写入，覆盖已有远端版本需要强 ETag。若收到版本变化提示，请重新同步后再选择。单个加密文件上限为 64 MiB。远端可见游戏标识、槽位和文件大小。

## 多平台核心试运行

原型不会捆绑 ROM 或核心动态库。当前支持 NES、NDS、GB/GBC、GBA、SNES、Mega Drive、
PC Engine、街机、PS1、PS2、PSP、3DS（实验性，需自备 fork 核心）、SMS、Game Gear、
Atari 2600、WonderSwan、Neo Geo Pocket、PC-FX、Sega CD、Sega 32X、Saturn、
Dreamcast、N64、GameCube、PS Vita、Wii U、Flash、J2ME 共 28 个平台（26 枚核心），
核心接入、环境变量与构建方法见 [CORES.md](CORES.md)；核心可用 `prototype/scripts/build-cores.sh` 从上游源码编译。
光盘镜像平台（PS1/PS2/PSP/GC/3DS 等）的大镜像走懒加载：流式哈希 + need_fullpath 核心按路径读取，
镜像不整读进内存（上限与魔数校验见 `crates/retrobox-domain/src/platform.rs`）。

也可以只设置核心路径，启动后在“游戏库”点击“打开 ROM”选择合法文件：

```bash
RETROBOX_GB_CORE=/path/to/gambatte_libretro.dylib cargo run
```

运行循环每 16ms 调用一次 `retro_run`。视频帧交给统一画面管线（`src/graphics.rs`）：
无滤镜基线直接进 Slint，开滤镜时由 wgpu compute 离屏处理 + CPU 回退生成显示帧，
画面比例/整数倍率/采样/扫描线等在暂停菜单「画面与着色器」面板调节；音频样本进入
cpal 输出队列，gilrs 读取手柄按钮并映射到 NES Joypad。

## Vulkan 前端（阶段 1-4：loader 探测、libretro Vulkan ABI、image 回读、后台模拟线程）

`crates/retrobox-video/src/vulkan_platform/` 收拢平台差异，统一 loader 搜索顺序为
`RETROBOX_VULKAN_LIBRARY` → 平台默认 loader → Apple 平台的 MoltenVK
（macOS 的 App Bundle 内路径与 Homebrew 路径见 [`../docs/vulkan-moltenvk-frontend-plan-v1.0.md`](../docs/vulkan-moltenvk-frontend-plan-v1.0.md) §6.1）。
`crates/retrobox-video/src/vulkan_frontend.rs` 的 `startup_probe()` 在启动时创建 instance（macOS 启用
`VK_KHR_surface` + `VK_EXT_metal_surface`）、枚举 physical device 并打印诊断日志。
没有 Vulkan 时输出 `Vulkan unavailable`，应用照常启动。

阶段 2：`crates/retrobox-video/src/vulkan_context.rs` 定义 libretro Vulkan ABI 的 C 结构；
`crates/retrobox-emulator/src/libretro.rs` 处理
`SET_HW_RENDER`（仅 `RETRO_HW_CONTEXT_VULKAN`）/`SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE`/
`GET_PREFERRED_HW_RENDER`/`GET_HW_RENDER_INTERFACE`；`video_refresh` 识别
`RETRO_HW_FRAME_BUFFER_VALID` 与 dupe。PSP 默认使用软件渲染（前端准入开关强制：
不声明 preferred hw render 并拒绝核心的 SET_HW_RENDER 请求，落实 v0.5.12 意图；
此前变量 seed 未生效，PPSSPP 仍走 Vulkan 并在 MoltenVK 上触发
`VulkanQueueRunner::RunSteps` SEGV，见 [`../docs/kickoff-status-v1.0.md`](../docs/kickoff-status-v1.0.md) v0.5.29）。设置
`RETROBOX_PSP_BACKEND=vulkan` 可显式启用 Vulkan（实验路径，已知崩溃风险），
`ppsspp_auto_frameskip`
随之 disabled。context 协商时调用核心的 `create_device` 回调建 device。
阶段 3：`crates/retrobox-video/src/vulkan_frame.rs` 的 `readback()` 把 `set_image` 交来的 image 做 layout
transition → `vkCmdCopyImageToBuffer` → fence → staging → RGBA（BGRA 交换 + alpha 255）；
`PixelFormat::Rgba8` 让显示管线直通。

阶段 4：`crates/retrobox-emulator/src/sim_thread.rs` 的后台模拟线程把 `retro_run`（含 Vulkan 回读）从 UI 线程移走——`Runtime::start_sim()` 后，`tick_raw()` 只送输入并 `try_frame()` 取帧（有界 frame queue，容量 3，超限丢最旧帧；按 av_info.fps pacing）。暂停时 `stop_sim`、恢复时 `start_sim`。

尚未做：iOS 生命周期、零拷贝与多平台打包（计划 §13 阶段 5-7）。

## NES 运行时集成测试

默认测试覆盖 ROM 扫描和库索引持久化。提供真实核心与合法测试 ROM 后，可执行被标记为 ignored 的真实核心测试：

```bash
RETROBOX_NES_CORE=/path/to/fceumm_libretro.dylib \
RETROBOX_NES_ROM=/path/to/owned-game.nes \
cargo test --test nes_runtime -- --ignored
```

该测试会运行一帧，检查视频和音频回调，序列化并恢复核心状态，然后卸载游戏。

macOS 完整验收可以使用：

```bash
./scripts/verify-macos-rom.sh /path/to/legal-game.nes
./scripts/package-dmg.sh
```

游戏库索引保存在 `RETROBOX_DATA_DIR/library.tsv`，封面缓存保存在 `RETROBOX_DATA_DIR/cover-cache/`。索引兼容旧版 7 列格式，新版本增加封面缓存路径、收藏状态和最近游玩时间列。封面文件与 ROM 使用相同文件名时会自动关联，例如 `game.nes` 和 `game.png`。

## 在线元数据服务

## 自动在线封面（零配置）

未配置 `RETROBOX_METADATA_URL` 时，封面抓取默认走内置公共源：街机游戏经
libretro-database 的 MAME 2003-Plus XML（rom 名 → 全名映射，首次使用自动下载
到 cover-cache 并常驻内存）把 rom 名转成全名，再从 libretro-thumbnails
仓库抓取盒图；GB/GBC/GBA/SNES/NES/MD/PCE/NDS 按文件名直接尝试对应平台
仓库。抓取以 250ms 限速后台进行（约每分钟 240 个），不会阻塞界面；
已有旁路封面文件的游戏不会被覆盖；抓取失败不重写本地数据。
`RETROBOX_METADATA_AUTO=off` 可整体关闭，`RETROBOX_METADATA_RATE_MS`
可调限速。街机游戏的全名标题（如 "1943 - The Battle of Midway (US)"）
会随封面一并写入游戏库。

设置 `RETROBOX_METADATA_URL` 后，应用会后台请求以下形式的 HTTP JSON 服务：

```json
{"items":[{"title":"Super Mario","platform":"nes","cover_url":"https://example.com/cover.png"}]}
```

请求会携带 `title`、`platform` 和 `sha256` 查询参数。服务失败时最多重试 3 次，成功封面会原子写入 `cover-cache/`。离线时保留本地文件名、平台和已有封面，应用仍可正常启动和运行。

可选配置：

```bash
RETROBOX_METADATA_TOKEN='bearer-token' \
RETROBOX_METADATA_API_KEY='api-key' \
RETROBOX_METADATA_RATE_MS=250 \
RETROBOX_METADATA_TTL_SECS=604800 \
cargo run
```

元数据 JSON 缓存按 ROM SHA-256 保存到 `cover-cache/metadata-<sha256>.json`。缓存未过期时不会访问网络，超过 TTL 后自动刷新。Rust 代码通过 `MetadataAdapter` 接口隔离服务实现，后续可以替换为本地数据库、局域网服务或其他第三方 API。

凭据存储使用 `keyring` 的系统后端。Windows 使用 Credential Manager，macOS 使用 Keychain，Linux 使用 Secret Service。Android 和 iOS 构建沿用同一 `CredentialStore` 接口，由对应平台后端映射到 Keystore 和 Keychain。`RETROBOX_METADATA_TOKEN`、`RETROBOX_METADATA_API_KEY` 只作为迁移和开发回退，成功读取后会尝试写入系统安全存储。

Android 的 JNI 桥接位于 `platforms/android/java/com/retrobox/security/CredentialBridge.java`，使用 Android Keystore 生成 AES-GCM 密钥，再把密文存入应用私有 `SharedPreferences`。APK 宿主需要把该 Java 类打包进应用，并用 `AndroidKeystoreStore::from_vm_and_context` 初始化 Rust 侧凭据存储。Android 真机测试需要在 APK instrumentation 环境中执行。

Android 宿主工程位于 `platforms/android/`，包含 Gradle 配置、`MainActivity`、JNI bridge 和 instrumentation tests。执行 `gradle :app:connectedDebugAndroidTest` 可运行凭据迁移、鉴权失败和离线缓存测试。
