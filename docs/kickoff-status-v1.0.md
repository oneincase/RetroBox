# RetroBox 开工状态 v1.0

## 近期提交审计修复与回归（2026-12-31）

- Android 的 [首页索引](../crates/retrobox-android/src/home_index.rs) 在后台维护游戏元数据。文件夹导入逐行显示游戏，结束或取消后合并计算首页、平台统计与联机推荐，UI 只更新变化的行。覆盖 2,000 条批量追加、重复导入、改名、游玩、移除、收藏与清空。
- [跨端标题去重](../crates/retrobox-domain/src/recent.rs) 仅剥离已知附注后缀，保留章节、外传等标题差异。只对入选的候选项排序。
- [预发布验收](../prototype/scripts/pre_release_accept.py) 要求 CrossOver 完成公钥与 ABI 两项检查，拒绝空产物，取消整瓶终止。macOS 应用包按执行策略评估。脚本测试覆盖缺件、失败、空测试摘要、成功路径及命令调用范围。
- [更新恢复](../crates/retrobox-app/src/updater/exchange.rs) 覆盖文件锁释放、重试耗尽、非争用错误及等待期间安装对象被替换。
- 本地验证通过 `cargo test --locked`、Android ARM64 `cargo ndk` mobile 编译检查与 5 套 Python 测试。设备性能、真实 CrossOver 产物和 Apple 公证仍需实机验收。

## PC + Android 性能优化计划 v2.0（Phase 1–4 全面落地，2026-12-31）

按 [`perf-optimization-plan-v2.0.md`](./perf-optimization-plan-v2.0.md) 完成跨 PC（macOS / Windows / Linux）与 Android ARM64 全链路四阶段性能优化并保留未受支持硬件的安全回退：

- **Phase 1（P0 快赢，帧节奏 / 触控 / 唤醒 / Windows 管道 / 启动 I/O）**：
  - **Windows 高精度帧节奏与命名管道**：[`pacing.rs`](../crates/retrobox-emulator/src/pacing.rs) 接入高精度 `CreateWaitableTimerExW` / RAII `timeBeginPeriod(1)` 供 [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) 与 [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) 复用；[`core_process_win.rs`](../crates/retrobox-emulator/src/core_process_win.rs) 在 `WinPipeStream` 内持久复用读/写重叠 I/O 事件句柄。
  - **双端事件驱动帧唤醒与触控增量路径**：[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) 增设 `Condvar` / wakeup 通知消除空转轮询，配合 PC [`bindings/mod.rs`](../crates/retrobox-app/src/bindings/mod.rs)、[`bindings/sync.rs`](../crates/retrobox-app/src/bindings/sync.rs)、[`presenter.rs`](../crates/retrobox-app/src/graphics/presenter.rs) 退频与 Android [`session.rs`](../crates/retrobox-android/src/session.rs) `perf_enabled` HUD 门控；Android [`events.rs`](../crates/retrobox-android/src/events.rs) / [`pad_engine.rs`](../crates/retrobox-android/src/pad_engine.rs) 实现 `sync_pad_visuals` `set_row_data` 单行增量更新、同帧 `ACTION_MOVE` 合并与异步震动工作线程。
  - **Android 解包 I/O、16 KB 对齐与编译优化**：[`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) `copyAssetTree` 移除逐文件 `getFD().sync()`（仅 sentinel 落盘同步）；[`build.rs`](../crates/retrobox-android/build.rs) 强制注入 `-Wl,-z,max-page-size=16384`；[`Cargo.toml`](../Cargo.toml) 为 `[profile.mobile]` 关闭 `overflow-checks` 并设置 `codegen-units = 16`。
- **Phase 2（音频 SPSC / GL PBO / wgpu 异步缓冲池 / AArch64 NEON / 回调批处理）**：
  - [`audio.rs`](../crates/retrobox-emulator/src/runtime/audio.rs) 引入缓存行对齐（`CachePadded`）原子游标定长无锁 `StereoRing`（Android 移动端目标缓冲 ~52 ms 基线 + `SharedControl::burst_floor_frames` 按实机 AAudio HAL `callback_burst_frames` 动态抬升防欠载，Oboe hint ~20 ms）。
  - [`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) 与 [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) 实现 GL/GLES 3.0+ 双 PBO 异步回读环、单遍翻转/64-bit 不透明钳位及 `hw_buf_pool` 统一复用。
  - [`portable/mod.rs`](../crates/retrobox-video/src/enhance/portable/mod.rs)、[`graphics/gpu.rs`](../crates/retrobox-video/src/graphics/gpu.rs) 与 [`enhance/pipeline.rs`](../crates/retrobox-video/src/enhance/pipeline.rs) 引入双 `MAP_READ` staging 异步流水、缓冲池复用与栈上 uniform 写入；[`vulkan_frame.rs`](../crates/retrobox-video/src/vulkan_frame.rs) 与 [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) 新增 AArch64 NEON 像素转码与 8×8 缓存分块旋转；[`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) 新增 `FrameCallbackScope` 帧内 `thread_local!` 无锁输入快照与 64 帧立体声 `audio_sample` 批冲刷。
- **Phase 3（退游内存回收 / 大库拆层 / Android 网格虚拟化与 FD 直读 / ADPF 温控闭环）**：
  - PC [`presenter.rs`](../crates/retrobox-app/src/graphics/presenter.rs) 退游投递 `EnhanceJob::release_sentinel` 清理 [`enhance`](../crates/retrobox-video/src/enhance/mod.rs) 与 [`graphics/gpu.rs`](../crates/retrobox-video/src/graphics/gpu.rs) 显存/历史帧并调用 `cover_cache::trim_for_gameplay()`；[`display_color.rs`](../crates/retrobox-app/src/graphics/display_color.rs) 取消无条件定时重建 33³ LUT。
  - PC [`library_presenter.rs`](../crates/retrobox-app/src/library_presenter.rs) 与 [`bindings/library.rs`](../crates/retrobox-app/src/bindings/library.rs) 复用常驻 `retrobox-library-refresh` 线程并拆分轻量过滤刷新；[`cover_cache.rs`](../crates/retrobox-app/src/cover_cache.rs) 实施 320×480 与 64 MiB 字节上限 LRU。
  - Android [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint) 与 [`catalog.rs`](../crates/retrobox-android/src/catalog.rs) 新增可视行封面虚拟化、96 项有界 LRU 及进游裁减；[`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) / [`catalog.rs`](../crates/retrobox-android/src/catalog.rs) / [`netplay.rs`](../crates/retrobox-android/src/netplay.rs) 新增 `ParcelFileDescriptor` FD 直读大镜像；[`adpf.rs`](../crates/retrobox-android/src/adpf.rs) / [`telemetry.rs`](../crates/retrobox-android/src/telemetry.rs) / [`graphics.rs`](../crates/retrobox-android/src/graphics.rs) / [`session.rs`](../crates/retrobox-android/src/session.rs) 打通 ADPF HintSession 与 `ThermalGovernor` 分级热控。
- **Phase 4（4A Android GLES GPU 着色器 + 4B PC GL 直呈/macOS Metal 异步完成 + 4C Vulkan→GLES AHardwareBuffer 零拷贝）**：
  - **4A**：新增 [`gles_presenter.rs`](../crates/retrobox-android/src/gles_presenter.rs)（基于 FemtoVG `RenderingNotifier` + `BorrowedOpenGLTextureBuilder` 的 `#version 100` 全功能 14 种复古滤镜/UV 裁切/色彩 FBO 与无滤波双纹理直呈，含暂停态 AHB/Shader FBO 完整帧快照），并在 [`graphics.rs`](../crates/retrobox-android/src/graphics.rs) / [`android.rs`](../crates/retrobox-android/src/android.rs) 为 CPU 回退补充 Slint `source-clip-*` 零拷贝裁切，接入 [`session.rs`](../crates/retrobox-android/src/session.rs) 与 [`netplay_worker.rs`](../crates/retrobox-android/src/netplay_worker.rs)。
  - **4B**：[`color_gl.rs`](../crates/retrobox-app/src/graphics/color_gl.rs) 与 [`presenter.rs`](../crates/retrobox-app/src/graphics/presenter.rs) 实现 PC Windows/Linux 无色彩变换时的双纹理 `glTexSubImage2D` 直呈；[`apple_bridge.m`](../crates/retrobox-video/src/enhance/macos/apple_bridge.m)、[`macos/mod.rs`](../crates/retrobox-video/src/enhance/macos/mod.rs) 与 [`macos_shell.rs`](../crates/retrobox-app/src/macos_shell.rs) 以命令跟踪表与 `rb_macos_iosurface_wait_ready` 解除 `prefer_native` 路径同步阻塞。
  - **4C**：[`device.rs`](../crates/retrobox-video/src/vulkan_frontend/device.rs) 与 [`negotiation.rs`](../crates/retrobox-video/src/vulkan_frontend/negotiation.rs) 自动协商并探测 `VK_ANDROID_external_memory_android_hardware_buffer`，新增 [`ahb.rs`](../crates/retrobox-video/src/vulkan_frontend/ahb.rs) 4 槽 `AHardwareBuffer` GPU 复制/重排环（支持 `R8G8B8A8` `vkCmdCopyImage` 与 `B8G8R8A8`/`A2B10G10R10` `vkCmdBlitImage`），经 [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) 经 `NativeSurfaceLease` 直交 [`gles_presenter.rs`](../crates/retrobox-android/src/gles_presenter.rs) 通过 `eglCreateImageKHR` (`GL_TEXTURE_EXTERNAL_OES`) 上屏并保留按需截屏快照与自动回退。
- **小米 15 真机验收与现场闭环修复（`38a4fe3d` / `24129PN74C` / Adreno 830 / Android 17）**：
  - 全链路覆装调试包（`-PretroboxVersionCode=9 -PretroboxVersionName=0.3.1-a6-rc.1`，`adb install -r -t` 完整保留 `library=80`、存档与展示配置）完成 **8 核心（9 场启动：NES/FCEUmm、Arcade/FBNeo、PSP/PPSSPP、3DS/Citra、GC/Dolphin、PSV/Vita3K、Wii U/Cemu、PS2/PCSX2）** 实测，并现场修复三项真机问题：（1）[`audio.rs`](../crates/retrobox-emulator/src/runtime/audio.rs) 针对实机 AAudio 扬声器开启 `Legacy, perf=NO, burst=3536, capacity=7072 @ 44100 Hz`（`80.18 ms` 突发）新增 `SharedControl::burst_floor_frames` 动态抬升目标水位并补充 `burst_aware_target_prevents_underruns_on_large_aaudio_bursts` 单测（另有 `android_oboe_buffer_size` 超限回退与 `SimThread` TID 握手）；（2）[`gles_presenter.rs`](../crates/retrobox-android/src/gles_presenter.rs) 增加 `Pass::capture_snapshot()` 与 `FRAME_EPOCH` / `reset_session()` 修复暂停态 AHB `屏幕截图`；（3）[`session.rs`](../crates/retrobox-android/src/session.rs) 增加 `emulated: Arc<AtomicU64>`（`duped` + 新帧节拍，修正 HUD 绿标 FPS）、`mobile_viewport` 动态传 `frame.aspect` 及 `default_dual_layout_idx("3ds", true) = 0`（`Default Top-Bottom Screen` 全双屏渲染）。
  - 复测实证：冷启动 **`192 ms`**（`gles3=true oes=true egl_ahb=true ahb_ready=true`）；**GC**（`ahb-zero-copy 640x528 A2B10G10R10 Blit`，`ADPF active=true tids=[28819, 28838]`，`t=10 ticks=593 frames=296 ui=296 underruns=0 overruns=0`，HUD 绿标 `60.8 FPS`，`CPU 10% GPU 35°C +5.5W`）、**Wii U**（`ahb-zero-copy 1280x720 R8G8B8A8 Copy`，音频稳态 `t=2 -> t=10` 仅 `+39` 帧，暂停 `屏幕截图` 产出 `1,114,076` 字节 `1280x720` PNG）、**PSV**（`ahb-zero-copy 960x544`，`58.8–59.3 FPS`，`ADPF tids=[21960, 21974]`）、**PS2**（`ahb-zero-copy 512x448`，`CPU 17% GPU 40°C +3.9W`）、**Arcade `mslug`**（`gles-gpu 304x224`，`underruns=0 overruns=0`，HUD 绿标 `59.2 FPS`，CRT 扫描线无畸变）、**3DS**（`gles-gpu 400x480`，Citra `vk_create_device` 未转发 AHB 扩展时安全回退 + LCD 滤镜，HUD 绿标 `61.6 FPS`）、**PSP**（`gles-gpu 960x544`，`59.1 FPS`）及 **NES**（`gles-gpu 256x224`，`ADPF active=true`）；真机过滤器仪器测试（5 类分辨率无关用例：`BackupRules`/`Cloud`/`CredentialBridge`/`OrientationLock`/`GameInputInstrumentedTest#nesMapping`，跳过硬编码 `2160x1080@420dpi` 的 `landscapeP1`）**`OK (14 tests)`（0.629s）**。
- **验证**：`CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` 全工作区零告警通过；`CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast -- --test-threads=1` 通过 **653 passed, 0 failed, 99 ignored（37 个测试套件，含 `retrobox-android` 64 passed、`retrobox-video` 78 passed / 8 ignored、`retrobox-emulator` 164 passed / 2 ignored、`retrobox-app` 单测 84 passed / 1 ignored 与 UI 集成 62 passed / 2 ignored）**；`ANDROID_JAR=... RUSTFLAGS="-D warnings" cargo ndk -t arm64-v8a --platform 26 check --locked -p retrobox-android` 通过；`RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --target x86_64-pc-windows-msvc --xwin-sdk-version 10.0.22621` 通过；`gradle -p platforms/android compileDebugJavaWithJavac` 成功；`bash -n prototype/scripts/*.sh` 与 `python3 prototype/scripts/check-docs.py` 全部通过。后续保留 ARM Mali / 120 Hz 30 分钟长时温控、物理 `16 KiB` 页内核 Android 及 Windows/Linux 实体机延迟与 P99 实测。

## 跨端联机延迟监控、Android 设置/平台对齐与已配对设备管理（2026-12-31）

- **联机延迟毫秒数进入 HUD 性能监控 + Android 全局性能监控开关**：
  - [`diagnostics.rs`](../crates/retrobox-netplay/src/diagnostics.rs) 在 `MatchTelemetry` 新增平滑 `live_rtt_ms` 与 `record_rtt_us`；[`live.rs`](../crates/retrobox-netplay/src/live.rs) 将对局 `Lobby`/`Preparing`/`Running`/`Paused` 心跳周期缩短至 `1 s` 并对所有 `Pong`（含预热探测中位数与局中持续心跳）统计 RTT 毫秒值。
  - [`perf_hud.slint`](../crates/retrobox-ui/ui/components/perf_hud.slint)（桌面完整卡与紧凑行）、[`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint)、[`app.slint`](../crates/retrobox-ui/ui/app.slint) 与 [`android.rs`](../crates/retrobox-android/src/android.rs) 横/竖屏 HUD 胶囊仅在性能监控浮层内以纯毫秒数标签（如 `14 ms`）展示实时联机延迟；[`MobilePrefs`](../crates/retrobox-android/src/library.rs) 新增持久化 `perf_enabled`（默认开启）与 `reduce_motion` 并在 [`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint) 开放开关控制全游态性能监控可见性。
- **Android 游戏库平台排序与桌面对齐（[`platforms.rs`](../crates/retrobox-android/src/platforms.rs) / [`catalog.rs`](../crates/retrobox-android/src/catalog.rs) / [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint)）**：
  - 废除 Android 固定硬编码筛选列表，改为经 `ordered_platforms_pc()` / `display_label_pc()` 与桌面 `ordered_profiles_alphabetical()` 严格一致的 `display_name` 字母序生成动态 `platform-chips` 与 `platform-cards`（同步优先展示有游戏平台）。
- **局域网已配对设备列表、实时在线状态与单设备移除（[`pairing.rs`](../crates/retrobox-sync/src/pairing.rs) / [`bindings/sync.rs`](../crates/retrobox-app/src/bindings/sync.rs) / [`cloud.rs`](../crates/retrobox-android/src/cloud.rs)）**：
  - SPAKE2 配对升级支持 `serve_with_meta` / `join_with_meta` 加密交换设备标识、名称、系统平台与在位端口，持久化至 `paired-devices-v1.tsv`；后台启动 `PresenceServer` 与 `probe_paired_devices`（UDP 端口 `38472` 基于当前共享配对密钥 `ChaCha20-Poly1305` 双向鉴权），在桌面 [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) 第 3 类与 Android [`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint) 第 2 类展示设备列表、在线/离线与延迟及最后活跃时间，支持单选设备二次确认移除并按 `SYNC-009` 立即轮换密钥及迁移 WebDAV 云存档。
- **Android 首页/游戏库半透明标题容器、设置对齐与 PC 启动/退出加载过渡复用**：
  - [`game_card.slint`](../crates/retrobox-ui/ui/components/game_card.slint) 在移动端 `touch-controls == true` 模式下将封面延伸至卡片全高，并将非展开卡片（含首页轮播未聚焦项与游戏库/收藏网格卡片）底部游戏名背景容器切换为半透明渐变玻璃遮罩与顶部微描线；桌面卡片保持原不透明底栏不变。
  - Android [`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint) 与桌面 8 类设置能力全面对齐（保留移动专属全屏/虚拟手柄调节的同时补齐 `全局性能监控`、`减少界面动效`、`右摇杆模拟体感倾斜`、`全局画面与着色器` 入口、直达式 `配对 / WebDAV / 整库同步 / 密钥轮换 / 解绑` 与已配对设备清单）。
  - Android 接入共享 [`LaunchExitOverlay`](../crates/retrobox-ui/ui/pages/launch_exit_overlay.slint)（新增轻量窄矮屏幕响应式布局 `compact: root.height < 520px || root.width < 420px`）并在 [`android.rs`](../crates/retrobox-android/src/android.rs)、[`catalog.rs`](../crates/retrobox-android/src/catalog.rs)、[`session.rs`](../crates/retrobox-android/src/session.rs) 贯通启动预检、镜像解包百分比、Wii U 着色器预热进度、退出落盘释放阶段及警告/失焦遮蔽守护。
- **验证**：`CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` 与 `cargo ndk -t arm64-v8a --platform 26 check --locked -p retrobox-android` 零告警通过；`cargo test --locked --workspace --no-fail-fast` 全工作区 **633 passed, 0 failed, 99 ignored across 37 test suites**（含新增 HUD 延迟、平台序一致、`PresenceServer` 在线与轮换/单设备移除、桌面/移动端 UI 快照回归）；`./prototype/scripts/build-android.sh --ci-smoke` 构建并在硬件 GPU 模拟器 `RetroBoxA0`（`-no-window -gpu host`）通过 **`am instrument` 15 passed, 0 failed (`4.403s`)** 与首页/游戏库/设置页实拍核验。

## 局域网配对监听网卡切换（2026-12-31）

- **问题背景**：原先 [`pairing::Invitation::new`](../crates/retrobox-sync/src/pairing.rs) 仅靠单次默认路由探测绑定唯一 IPv4，在存在 VPN/代理虚拟网卡或 Wi-Fi/有线多网卡共存时易选错网段，且设置页无从切换监听接口。
- **实现方案**：
  - [`pairing.rs`](../crates/retrobox-sync/src/pairing.rs) 新增 [`Invitation::bind_ip`](../crates/retrobox-sync/src/pairing.rs) 支持按选定私有/回环 IPv4 地址建立监听并拒绝公网地址。
  - [`netplay_session.rs`](../crates/retrobox-app/src/netplay_session.rs) 提取 `list_lan_ipv4_candidates` 复用既有的非虚拟私有网卡过滤与去重逻辑；[`bindings/sync.rs`](../crates/retrobox-app/src/bindings/sync.rs) 通过单并发在飞行保护（`retrobox-pair-nics`）在后台刷新网卡列表，支持循环切换、刷新及在活跃配对 `waiting` 态拦截误切提示。
  - [`app.slint`](../crates/retrobox-ui/ui/app.slint) 与 [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) 在第 3 类「本机配对码」卡片内增设「监听网卡」切换与刷新条（同步接入底部手柄/键盘步进提示、焦点高亮与自动滚动，保持现有焦点下标与测试断言兼容）。

## 光盘 `.iso` 误归类 PSP 修复（Sega CD `.cue + .iso` 与非 PSP ISO 屏蔽，2026-12-31）

- **问题根因**：部分多轨光盘镜像（如 Sega CD `.cue + .iso` 套装中的 `BADAPPLE.ISO`、`Blackjack CD - PAL.iso`、`emutosmd-U.iso`）及带有 `SEGADISCSYSTEM` / `LINUX` / `SEGA_CD` 等非 PSP PVD 标识的 `.iso` 在旧版 [`profile_for_path`](../crates/retrobox-domain/src/platform/profiles.rs) 中未命中 GC/PS2/PS1(标准 PVD)/Wii U 后统一兜底落入 `psp`，导致同时存在 `segacd` `.cue` 与误扫 `psp` `.iso` 条目。
- **修复与清理**：
  - [`disc.rs`](../crates/retrobox-domain/src/platform/disc.rs) 与 [`profiles.rs`](../crates/retrobox-domain/src/platform/profiles.rs) 新增 [`is_companion_iso_file`](../crates/retrobox-domain/src/platform/disc.rs)（屏蔽同目录下被 `.cue` / `.toc` / `.ccd` 引用的 `.iso` 附属轨道）与 [`is_non_psp_iso_head`](../crates/retrobox-domain/src/platform/disc.rs) / `sniff_non_psp_disc_iso`（拦截 `SEGADISCSYSTEM`、`SEGA SEGASATURN`、`SEGA SEGAKATANA`、`PC-FX:Hu_CD-ROM`、`PC Engine CD-ROM SYSTEM`、`PLAYSTATION`、3DO/CD-i 以及携带非 `PSP GAME` `system_identifier` 且根目录无 `PSP_GAME` / `UMD_DATA.BIN` 的数据/系统 ISO，同步保留重打包无 `PSP GAME` 标签但含 `PSP_GAME` 根目录的改版 PSP ISO）；[`validators.rs`](../crates/retrobox-domain/src/platform/validators.rs) `valid_psp_rom` 同步接入 [`is_non_psp_iso_head`](../crates/retrobox-domain/src/platform/disc.rs)。
  - Android 单文件导入 [`library.rs`](../crates/retrobox-android/src/library.rs) 在 `.iso` / `.elf` 经 [`profile_for_path`](../crates/retrobox-domain/src/platform/profiles.rs) 判定为 `None` 时显式拒绝而非回退 `psp`；桌面端 [`ReconcilePlan::compute`](../crates/retrobox-library/src/catalog.rs) 启动及重扫时自动清理历史 `library.tsv` 中的误扫 `psp-*` 条目。

## Android 全屏沉浸渲染、分平台人体工学虚拟手柄与所见即所得布局编辑器落地（2026-12-30）

- **全屏沉浸视口与横竖屏自适应布局（[`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) / [`graphics.rs`](../crates/retrobox-android/src/graphics.rs) / [`android.rs`](../crates/retrobox-android/src/android.rs)）**：
  - Android API 30+ 全面屏刘海适配切换为 `LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS`（`setGameplayImmersive` 在游玩态同步隐藏状态栏与手势导航栏）；[`android.rs`](../crates/retrobox-android/src/android.rs) 将原先对称裁切的双边保留改为非对称四边安全区（`inset-left/right/top/bottom`），配合游玩态紧凑浮标 HUD（横屏宽度仅占紧凑右角 `<= 4%`），并在无系统栏挡屏的前提下动态向系统注册左主控/摇杆区域手势豁免矩形（`setSystemGestureExclusions`）。
  - [`graphics.rs`](../crates/retrobox-android/src/graphics.rs) 新增 `mobile_viewport` 与 `FrameProcessor::process_for_mobile`，提供 **4 档画面填充模式**（默认 **`0=智能满屏`**：4:3/近方屏核心采用 `100% H` 等比顶天立地、宽屏 `aspect >= 1.48`（如 GBA/PSP/3DS 左右分屏/Wii U）全屏铺满叠加半透手柄，同时移除 `gb` 旧 `zoom=1` 缩小规则；`1=严格等比`、`2=微裁切铺满 (<=6%)`、`3=全屏拉伸`）；竖屏游玩采用 GBA-SP 三段式无遮挡布局（上屏等比满宽 + 36px 独立信息与切屏控制条 + 下半区人体工学操控台）。
- **28 平台数据驱动人体工学虚拟手柄与 10 指状态机（[`pad_spec.rs`](../crates/retrobox-android/src/pad_spec.rs) / [`pad_engine.rs`](../crates/retrobox-android/src/pad_engine.rs) / [`pad_prefs.rs`](../crates/retrobox-android/src/pad_prefs.rs) / [`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint)）**：
  - 用 15 套高精度几何模板（`PadTemplateId`）全面替换旧固定布局，覆盖全 28 个 Android 平台并严格校准 Libretro 按键位与键盘键值：
    - 3D 单/双摇杆平台横屏同时呈现左摇杆与十字键（含 `ps2`/`psv`/`wiiu`、`n64` 标志八角框与 4 枚 C 键、`gc` 大绿 A / 腰果形 X·Y / 黄 C-Stick / 紫 Z 键）、6 键平台（街机 / MD / Saturn / PCE / PC-FX）弧形 2×3 拳脚键、`wonderswan` 双十字键、`atari2600` 单大红开火键，以及 `flash`（Ruffle）/`java`（FreeJ2ME `0–9`/`*`/`#`/软键 + 系统输入法软键盘按钮 `showSoftInput`）专属按键条（空白中央区域触控穿透至 SWF/双屏触屏）。
    - 肩键提供默认「拇指友好弧位」与「四指爪式」(`claw_shoulders`) 实时切换，并在 `all_28_platforms_fit_bounds_and_never_overlap_across_viewports` 单测中遍历 5 类横竖屏视口 × 28 平台 × 两种肩键姿势校验零越界、零碰撞。
  - [`TouchPadEngine`](../crates/retrobox-android/src/pad_engine.rs) 实现 10 指独立状态机：极坐标 D-Pad 连续滑移 8 向输入与 3 档斜角容差、可切换浮动/固定圆心摇杆、相邻双面键弦桥接（Combo Bridge）、快击锁存/长按松开肩键（L2/R2/PSV 背触/Turbo）、缓存式振动反馈分级（`triggerTouchHaptic`）、3 秒无操作自动淡出至 `45%` 透明度，并与 [`Controls::set_touch_snapshot`](../crates/retrobox-android/src/input.rs) 及 [`events.rs`](../crates/retrobox-android/src/events.rs) / [`session.rs`](../crates/retrobox-android/src/session.rs) 贯通。
  - 保留桌面端 `VirtualPad` 完全不变，新增 `MobilePadControl` 与数据驱动 `NesVirtualPad`（支持高透/极简轮廓/实心 3 套皮肤、PS 几何符号/十字键箭头/`ToggleSoftKeyboard`/`ToggleFlashBar`、`NDS`/`3DS` 横屏自动默认 `Hybrid` 焦点布局）。
- **单层所见即所得布局编辑器与快速调节抽屉（[`android.rs`](../crates/retrobox-android/src/android.rs) / [`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint)）**：
  - 暂停菜单「虚拟按键」打开单层右侧快调抽屉 `menu == 3`（不叠加多层模态），支持即时切换填充模式、皮肤、肩键姿势、全屏叠加、震动分级、浮动圆心、连滑桥接、大小与实体手柄自动隐藏（`hasHardwareGamepad`）。
  - 点击「自定义分组布局」即切入无遮罩透明画布 **`menu == 9` 所见即所得分组编辑器**，直接拖拽六大分组合（左/右主控、左/右肩键、功能栏、辅助区）并微调缩放（`70%–140%`）、组透明度与显隐，由后台线程原子持久化至 `pad-layouts-v1.json`。
- **实测验证**：
  - `ANDROID_HOME="$HOME/Library/Android/sdk" ANDROID_JAR="$HOME/Library/Android/sdk/platforms/android-37.0/android.jar" RUSTFLAGS="-D warnings" cargo ndk -t arm64-v8a --platform 26 check -p retrobox-android` 零告警通过；
  - `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` 与 `cargo test --workspace` 全工作区 **`623 passed, 0 failed, 99 ignored`**（37 个测试套件，含 `retrobox-android` 56 passed）；
  - `./prototype/scripts/build-android.sh --ci-smoke` 打包并在 `RetroBoxA0`（`2160×1080`、`-gpu host`）运行 `am instrument -w -e playback 1 com.retrobox.debug.test/androidx.test.runner.AndroidJUnitRunner` **15/15 全通（`4.461s`）**，同步修正 `GameInputInstrumentedTest#landscapeP1` 适配 `LibraryShell` Spotlight「继续游戏」坐标并用 `screencap` 目检确认横屏 `100% H` 满高渲染、竖屏三段式、`Menu 3` 完整无裁切及 `Menu 9` 拖拽缩放实时效果。

## PC 端默认手柄/键盘映射优化、Flash 默认键盘直连与桌面 UI 缺陷集中整改（2026-12-30）

- **PC 端全平台默认键鼠/手柄映射升级（[`keymap.rs`](../crates/retrobox-emulator/src/keymap.rs) / [`runtime/input.rs`](../crates/retrobox-emulator/src/runtime/input.rs)）**：
  - **非摇杆平台自动开启实体手柄左摇杆→十字键合成**：在 `!core_profile(platform).has_analog_sticks` 的平台（NES/SNES/GB/GBA/NDS/MD/街机/Flash 等）自动将实体手柄左摇杆轴输入合成为 D-Pad，避免仅用摇杆操控时无响应；带原生模拟摇杆的 3D 平台保持独立摇杆轴语义不串联。
  - **全 3D 平台键盘摇杆统一与六键格斗布局优化**：双摇杆 3D 平台（`3ds`/`n64`/`gc`/`wiiu`/`ps2`/`psv`）统一 `WASD` 左摇杆 + 方向键右摇杆/C-Buttons + `T/G/F/H` 十字键（拆分 `PS2_DUALSHOCK_ACTIONS` 使 `ps1` 保持传统十字键直觉）；单摇杆 3D 平台（`psp`/`dreamcast`）启用 `WASD` 左摇杆 + 方向键十字键，并将 `keyboard_mask()` 改为按 `profile.actions` 数据驱动；6 键平台（`arcade`/`megadrive`/`segacd`/`32x`/`saturn`/`pce`/`pcfx`）统一右手 `U/I/O + J/K/L` 2×3 键位（`saturn` L/R 改 `Q/E`）释放左手操作方向；`arcade` 修正 `1`→`1P Start`、`5`→`Coin` 别名与 6 键格斗手柄默认布局，`n64` `Z` 键默认 `Space`，`atari2600` 开火键默认 `Space`。
  - **Flash（Ruffle）特殊处理——默认开启键盘直连 + 全 PC 键透传 + 手柄合成键盘事件**：[`CoreInputProfile`](../crates/retrobox-emulator/src/keymap.rs) 新增 `default_keyboard_passthrough`（仅 `"flash"` 为 `true`），[`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) 抽取 `map_key_to_retrok` 补齐 `Shift/Ctrl/Alt/Delete/Insert/Home/End/PageUp/PageDown/CapsLock/F1–F12` 与大写字符 `RETROKMOD_SHIFT` 修饰符并同步扩展 [`app.slint`](../crates/retrobox-ui/ui/app.slint) `game-key()`；直连开启时物理键盘直通 Ruffle（`Esc` 暂停，不劫持 `F7/F8` 且不注入多余 Joypad 位），同时因 Ruffle 不轮询 `RETRO_DEVICE_JOYPAD`，在 [`runtime/input.rs`](../crates/retrobox-emulator/src/runtime/input.rs) 与 [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) 实现手柄/虚拟手柄→Flash 12 键（`方向键/Space/Z/X/C/A/S/Enter/P`）键盘回调自动合成且与物理键盘按键互不踩踏；[`navigation.rs`](../crates/retrobox-app/src/bindings/navigation.rs) 与 [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) 贯通默认值继承、运行期切换与游玩顶栏一键开关。
- **桌面端 UI 缺陷系统审计与直接修复（详见 [`ui-audit-and-optimization-v0.4.md`](./ui-audit-and-optimization-v0.4.md) 与 [`slint-component-spec-v0.4.md`](./slint-component-spec-v0.4.md)）**：
  - **严守单层弹框规范**：移除 [`DetailPauseOverlay`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) 暂停二次确认的嵌套第二层居中弹窗与双层蒙版，改为 400px 暂停抽屉内联下钻确认视图；在 [`app.slint`](../crates/retrobox-ui/ui/app.slint) 建立 `modal-top-*` 严格可视化遮蔽层级，高层弹窗（退出确认 / 二次确认 / 关于 / 同步冲突 / 作用域选择器 / 暂停改键 / 联机房 / Mod / 核心选项 / 画面）打开时自动隐藏底层浮层与蒙版并保留其状态以便返回恢复；同时修复 `DetailPauseOverlay` 联机暂停条 `94px` 溢出碰撞与详情内联改名缺少取消按钮问题。
  - **`ControllerMapper` 与 `PlayingPage` 修复**：修复 [`controller_mapper.slint`](../crates/retrobox-ui/ui/components/controller_mapper.slint) 手柄蓝图菱形 4 键上下左右颠倒、按平台展示原生键标（PS `×○□△` / 街机 `LP–HK` / 世嘉 `A–Z` / PCE `I–VI` / N64 `C↑↓←→` / Flash `SPC/Z/X/C/A/S/ENT/P`）、单摇杆 3D 快捷摇杆行支持与空列表误显守卫、Flash 键盘直连青色横幅、体感/多手柄窄窗防溢出及列表总高滚动修正；[`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) 增加 Flash 顶部「键盘直连」实时开关并修正窄窗标题防重叠。
  - **`HomePage`、`SettingsPage`、弹窗与导航修复**：[`home_page.slint`](../crates/retrobox-ui/ui/pages/home_page.slint) 改用相对轮播底边锚定消除中等高度碰撞并补齐「最近游玩」鼠标拖拽与左右箭标；[`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) 为局域网配对拆分独立 `pairing-scroll-y`、修复核心/BIOS 右上双胶囊裁切并为 9 处输入框（含 [`app.slint`](../crates/retrobox-ui/ui/app.slint) 搜索框）补齐 `preedit-text == ""` 防 IME 重叠；[`confirm_dialog.slint`](../crates/retrobox-ui/ui/components/confirm_dialog.slint) 与 [`exit_confirm_overlay.slint`](../crates/retrobox-ui/ui/pages/exit_confirm_overlay.slint) 改为内容自适应高度与窄窗限宽；[`app.slint`](../crates/retrobox-ui/ui/app.slint) 修复 `favorites` 顶行按 `Up` 跳错至 Netplay、`netplay` 默认焦点与 `create -> hub` 返回路径、`Backspace` 返回别名及窄窗顶栏跳过隐藏图标。
- **实测验证**：`RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` 零告警通过；`cargo test --workspace` 全工作区 **`614 passed, 0 failed, 99 ignored`**（37 个测试套件，含 `retrobox-emulator` 157 passed、`retrobox-app` lib 83 passed、`ui_tests` 58 passed，新增单层弹框像素遮蔽、Flash 直连全键路由与手柄合成、导航与响应式布局回归及软渲染视觉快照核验）。

## 3DS Vulkan 硬件着色器 MoltenVK OOM 根治、着色器异步加载与 CG 60 FPS 同步呈现修复（2026-12-30）

- **代码层根因定位与修复（保持 `citra_use_hw_shaders = enabled` 默认开启，详见 [分析报告 v1.1](./3ds-vulkan-devicelost-analysis-v1.1.md)）**：
  - **MoltenVK `VK_EXT_index_type_uint8` OOM / `DeviceLost` 根治（[`citra-libretro-hwasync.patch`](../prototype/scripts/citra-libretro-hwasync.patch)）**：在 `vk_instance.cpp` 对 `is_moltenvk` 屏蔽 `VK_EXT_INDEX_TYPE_UINT8_EXTENSION_NAME`，使 Citra `SetupIndexArray()` 使用内置 CPU `u8 -> u16` 展开写入 `stream_buffer`，消除 Metal 因无原生 `uint8` 索引而对每个批次拆出 `Convert Uint8 indices to Uint16 ComputeEncoder` + `Metal renderpass restart` 造成的 128 MB `IOAccelerator (graphics)` 爆发与 `kIOGPUCommandBufferCallbackErrorOutOfMemory`。
  - **首次加载着色器异步编译（[`citra-libretro-hwasync.patch`](../prototype/scripts/citra-libretro-hwasync.patch) / [`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) / [`options_zh_keys.tsv`](../crates/retrobox-emulator/src/libretro/options_zh_keys.tsv)）**：暴露核心选项 `citra_async_shaders` 并全栈默认设为 `"enabled"`；`vk_rasterizer.cpp` 的 `AccelerateDrawBatchInternal`（移除 `num_vertices <= 6` 同步等待特例）与 MoltenVK `TriangleFan` 回退分支 `Draw(false, false)` 均遵循 `Settings::values.async_shader_compilation` 异步跳过未就绪管线由后台 `Pipeline workers` 编译；`vk_shader_util.cpp` `InitializeCompiler()` 改为 `std::call_once` 消除多线程并发 `glslang::InitializeProcess()` 数据竞争。
  - **`DeviceLost` 防假死与超时语义加固**：`vk_master_semaphore.{h,cpp}` 新增 `device_lost` 标志并在 `Wait()` / `WaitThread()` / `SubmitWork()` 中止死循环与 `UNREACHABLE`、`vk_present_window.cpp`、`vk_graphics_pipeline.cpp`、`vk_pipeline_cache.cpp` 与 `vk_shader_util.cpp` 统一优雅抛出/传递 `vk::DeviceLostError`；[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) 对 `WouldBlock`/`TimedOut` 补充 `timed out` 上下文。
  - **3× 超分与 CG 过场 `40–42.9 FPS` 掉帧根治（[`citra-libretro-syncpresent.patch`](../prototype/scripts/citra-libretro-syncpresent.patch) / [`citra-libretro-d16rg8.patch`](../prototype/scripts/citra-libretro-d16rg8.patch)）**：上游 `Settings::values.async_presentation` 默认 `true` 会把 `CopyToSwapchain` + `SwapBuffers()` 卸至后台 `VulkanPresent` 线程，导致 `citra_libretro.cpp` `while (!HasSubmittedFrame()) RunLoop()` 在重渲染 CG 时多跑 1.5–3+ 个虚拟 VBlank（单次 `retro_run` 吐出 `800–1760` 样本而非正常 `545.5` 样本），触发音频 DRC 降频压低至 `~41 FPS`；现新增第 11 项补丁 `citra-libretro-syncpresent.patch` 在 `UpdateSettings()` 强制 `Settings::values.async_presentation = false` 并将 `libretro_window.{h,cpp}` 的 `submittedFrame` 改为 `std::atomic<bool>`，同时在 `citra-libretro-d16rg8.patch` 将 `ConvertD16ToRG8` 每帧日志由 `LOG_INFO` 降为 `LOG_DEBUG`。全端构建脚本（`RetroBox` 与同级 `RetroBoxCore` 含 `manifests/cores.json`）及 [`rendering-backend-fit-v1.0.md`](./rendering-backend-fit-v1.0.md) / [`final-development-plan-v1.0.md`](./final-development-plan-v1.0.md) / [`CORES.md`](../prototype/CORES.md) / [`THIRD_PARTY.md`](../platforms/THIRD_PARTY.md) 已同步更新，并通过 Clean staging 源码全量重编 `../RetroBoxCore/dist/macos/citra_libretro.dylib`、对齐 `platforms/macos/citra_libretro.dylib` 与重打包 `target/RetroBox.app`（三者 SHA-256 `61ee507f...` 完全一致）。
- **实测验证（全部在对应改动后实跑观察）**：
  - 最终源码清理并 Clean 重编 `citra_libretro.dylib` 与 `target/RetroBox.app` 后实跑：`CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` 通过；`cargo test --locked --workspace --no-fail-fast`：**607 passed, 0 failed, 99 ignored across 37 binaries**；`RetroBoxCore/scripts/test_core_inputs.py` 8 项通过；配合本地 DOA ROM 与 BIOS 实跑 `--ignored` 集成测试：`all_bundled_cores_pass_abi_and_loader_probe`、`worker_verifies_3ds_defaults_gc_speed_and_ps2_psv_live_af`、`citra_3ds_screen_layout_and_swap_switches_live_in_worker`、`citra_3ds_resolution_factor_4x_live_smoke`、`citra_fork_boots_3ds_and_round_trips_state` **5 项全通**。
  - 实机 GUI（`3×` `1200×720` 单屏 -> `MetalFX 2560×1440`）对比：改前 DOA 吊桥 CG `scene1250.sav` 为 `fps=42.9 (23.3ms)`、`rt_ticks=14 (40.0Hz)`、`aud_per_tick=822.9`、`pace_us=9375`；应用本次 `async_presentation=false` + `LOG_DEBUG` 改动重编后，`scene1250.sav` CG 34 窗采样 `rt_avg=59.85 Hz`、`fps_avg=58.61`（稳态 `57.1–61.4 FPS`，`aud_per_tick=516.4–579.0`，隔离采样 `avg=546.9` `16.71 ms/tick`、`min=480`、`max=640`，`ovr=0 und=0`），`battle2000.sav` 战斗场景 34 窗采样 `rt_avg=59.59 Hz`、`fps_avg=59.17`（稳态 `57.1–62.9 FPS`）。
  - 随包 `target/RetroBox.app` 孤立工作子进程长跑与首次着色器异步验证：《死或生 多重维度》`slot99` 1× 2400 帧（`p95 = 2.9 ms`、`max = 65.5 ms`，`vmmap` `Physical footprint 2.3→2.4 GB`、`IOAccelerator (graphics) 610.5→629.8 MB` 稳态无泄漏，0 OOM）、`slot99` 4× (`1600×1920`) 2400 帧（`p95 = 5.9 ms`、`max = 67.5 ms`，`Physical footprint 2.5→2.6 GB`、`IOAccelerator 654.9→673.5 MB`）、冷启动 1× 2400 帧（`max = 62.6 ms`），以及《生化危机 启示录》冷启动 1800 帧（`p95 = 3.3 ms`、`max = 61.9 ms`）。

## `0.3.1-rc.2` 公开预发布与官网/文档同步（2026-12-30）

- **公开预发布物与核心归档对齐**：
  - 核心仓库 `oneincase/RetroBoxCore` [`cores-v2026.12.30-rc.1`](https://github.com/oneincase/RetroBoxCore/releases/tag/cores-v2026.12.30-rc.1)（提交 `0f1b4dc9fb37d1fb2966a97d5b99d9b77e89bb11`）已由 Draft 切换为**公开预发布（`isDraft: false, isPrerelease: true`）**并更新四端 26 核心归档说明与 SHA-256 摘要表。
  - 主仓库提交 `7a6bc937a7e9b5437deb210129d5622707024e6f` 通过本机 macOS ARM64 私签暂存（[`ci-macos-local.sh`](../prototype/scripts/ci-macos-local.sh) `stage 0.3.1-rc.2`）与远端 [`release.yml` 运行 `52697524856`](https://github.com/oneincase/RetroBox/actions/runs/52697524856) 构建并验证全 7 项分发包（macOS arm64 DMG/app.zip 本机私签、Windows x86_64 NSIS/便携 ZIP、Linux x86_64 AppImage/tar.gz 及 Android ARM64 `versionCode 13` 正式签名 APK，签名指纹 `5557c8b4f3c1...`）；清理旧 RC1 资产、空草稿及内部交接草稿后公开发布至 [`beta-latest`](https://github.com/oneincase/RetroBox/releases/tag/beta-latest)（`isDraft: false, isPrerelease: true`，Git 标签 `refs/tags/beta-latest` 同步修正为 `7a6bc93`）。
  - 下载并实测校验 [`release-v1.json`](https://github.com/oneincase/RetroBox/releases/download/beta-latest/release-v1.json)（Ed25519 签名、`channel: "beta"`, `min_updater_version: "0.3.1-rc.2"`）与全部 7 个公开 URL 的 HTTP 200、`Content-Length` 及 SHA-256（`sign-release-manifest.py --verify` 7 产物全通）；同时保持 `/releases/latest` 暂不挂载预发布版本（符合 `updater.rs` 稳定频道规则）。
- **官网与文档同步更新**：同步更新 [README](../README.md)、[静态官网](index.html)（升级 Hero 徽章、7 产物下载链接、Android 官方签名 APK 卡片、`?v=rc2-1` 参数、RC1 迁移提示与 macOS 私签说明）、[官网部署说明](website-deployment-v1.0.md)、[发布复审](release-review-0.3.1-v1.0.md)、[最终开发计划](final-development-plan-v1.0.md) 与 [核心说明](../prototype/CORES.md)，随后在合入 `main` 后运行 [`pages.yml`](../.github/workflows/pages.yml) 更新线上 GitHub Pages。

## 主页「最近游玩」上限收口与同游戏去重修复（2026-12-30）

- 抽离桌面端与 Android 共用的主页最近游玩领域模块 [`retrobox-domain::recent`](../crates/retrobox-domain/src/recent.rs)（`HOME_RECENT_LIMIT = 20`、`canonical_game_title`、`select_home_recent_indices`）：
  - **数量上限固定 20 条**：Android 端 [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 首页轮播原直接绑定全量 `root.games` 无限制展示，现改为通过 [`catalog.rs`](../crates/retrobox-android/src/catalog.rs) `apply_home` 同步的去重受限索引 `home-indices` 映射到 `root.games`（`StartupWindow`、`LibraryShell` 触控与手柄导航同步适配，不影响库/收藏完整视图）；桌面端 [`library_presenter.rs`](../crates/retrobox-app/src/library_presenter.rs) 从原硬编码 `6` 统一调整为 `home_recent_entries(HOME_RECENT_LIMIT)`，并移除 [`view_model::recent_save_counts`](../crates/retrobox-app/src/view_model.rs) 原 `.take(8)` 截断以覆盖全部 20 条存档徽章。
  - **同一游戏仅保留最新一条**：同平台条目按规范化游戏名分组（剥离括号地区/版本/语言/重复 `(1)` 与 `Disc N` 后缀，保留数字续作差异），优先保留最近游玩时间戳最高条目（未游玩回落至更新时间与干净文件名）。
- **验证**：`CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets`、`cargo test --locked --workspace --no-fail-fast`（**607 passed, 0 failed, 99 ignored across 37 binaries**，含 `retrobox-domain::recent`、`GameLibrary::home_recent_entries`、`recent_save_counts`、`scale_tests` 20 条上限与 Android `library` 同游戏去重/上限单测）、[`updater::exchange`](../crates/retrobox-app/src/updater/exchange.rs) 瞬态 `WouldBlock` 重试加固、Android ARM64 `cargo ndk -t arm64-v8a check -p retrobox-android` 及 `check-docs.py` 全部通过（Android 实机真包点击/滑动交互待下一轮上机或 CI APK 回归）。

## 独立核心仓 `RetroBoxCore` 拆分与双仓联动及发布前验收加固（2026-12-30）

- 在同级目录新建独立仓库 `../RetroBoxCore`（初始提交 `c5621d1`）统一维护全 26 个 Libretro 核心（覆盖 28 平台、macOS arm64 / Windows x86_64 / Linux x86_64 / Android arm64-v8a 四端）：挂载 27 个 pinned Git submodules（含 `parallel-gx2` / `parallel-ps2` / `citra` / `vita3k` / `ruffle` 等）、迁入 30 个跨平台补丁、`manifests/cores.json`、`manifests/core-inputs-v1.json` 锁（61 项 Buildbot 输入与 97 MB macOS 缓存）、`probes/fceumm-state-probe.c`、`assets/freebios/`、预编译 `dist/{macos,windows-x86_64,android}/` 与 4 端 GitHub Actions workflows（`lint` / `core-snapshot` / `cores-ci` / `release-cores`）。
- 独立仓库围绕锁定提交 `0f1b4dc9fb37d1fb2966a97d5b99d9b77e89bb11` 完成四端核心物闭环：`cores-v2026.12.30-rc.1` 草稿（保持 `isDraft: true` 未公开）已上传并核验 Android ARM64（run 复用包）、macOS ARM64、Linux x86_64（run `52672004723`，恢复 `.so` 与内置 JRE 可执行权限）及 Windows x86_64（run `52671999771`，26 枚 `.dll` + JRE + FreeJ2ME）；[版本锁](../prototype/scripts/core-release-v1.json) 现已锁定全部 4 端 SHA-256 摘要，并实测通过 [`core_release.py`](../prototype/scripts/core_release.py) 分块 `Range` 并行下载（含超时与瞬断重试）、四端全回下载校验及 `--check-lock --check-remote --require-all` 门禁。
- 完成发布前验收流程与工作流加固：
  - [`core_release.py`](../prototype/scripts/core_release.py) 新增 `--check-lock` / `--check-remote` / `--require-all`、GitHub API 查询重试与分块传输超时保护；
  - [`sign-release-manifest.py`](../prototype/scripts/sign-release-manifest.py) 新增 `--verify` / `--dist-dir` / `--require-all-artifacts` 清单与 7 产物全量验签校验，并在 [`release.yml`](../.github/workflows/release.yml) `preflight` 与 `publish-signed-manifest` 阶段强制门禁（本地实测线上 `beta-latest` 清单：Ed25519 签名对 `0.3.1-rc.1` 有效但 `--verify` 正确拒绝其 `min_updater_version=0.2.0` 及缺少的 Android 产物）；
  - [`ci-macos-local.sh`](../prototype/scripts/ci-macos-local.sh) 将 `core_release.py macos` 暂存提前至 `cargo check` / `cargo test` 之前，保障清理隔离工作树内 `freebios` 锚点断言通过；
  - 新增统一预发布验收入口 [`pre_release_accept.py`](../prototype/scripts/pre_release_accept.py) 与单测 [`test_pre_release_accept.py`](../prototype/scripts/test_pre_release_accept.py)（支持 `--skip-linux`、`--macos-signing private|notarized` 与 CrossOver `--windows-crossover-dir` Windows 阶段校验），并在 [`ci.yml`](../.github/workflows/ci.yml) 一并纳入 `test_lan_accept.py` 与 `test_pre_release_accept.py`。
- 本轮最新实测（修改后统一回归，详见[发布复审](release-review-0.3.1-v1.0.md)和[存档验收](cross-platform-save-acceptance-v1.0.md)）：
  - `cargo check --locked --workspace --all-targets`（`-D warnings`）与 `cargo test --locked --workspace --no-fail-fast`：**603 passed, 0 failed, 99 ignored**（37 个测试二进制）；
  - Python 门禁与验收脚本单测（5 套件 **46 项全通**）：`test_core_inputs.py` 11 项、`test_core_release.py` 8 项、`test_release_gate.py` 5 项、`test_lan_accept.py` 13 项、`test_pre_release_accept.py` 9 项；`check-docs.py` **66 篇 Markdown 0 断链**、21 份 `.sh` 语法、`actionlint`、`git diff --check` 全部通过；
  - **macOS ARM64（提交 `5200548` 私签构建）**：通过 `core_provenance`、macOS 26 核 ABI/加载探针、DMG（`hdiutil` 挂载校验）/`.app.zip` 解包（26 核、MoltenVK 软链接、`codesign --verify` 私签 `Signature=adhoc`）、内置 `RETROBOX_UPDATE_PUBKEY_B64` 校验（`--verify-release-build` 通过）与公开 RC1 迁移重启回归（`rc1_migration`）；按用户指令保持私签，不包含 Apple Developer ID 公证；
  - **Android ARM64（`0.3.1 / versionCode 11` 正式签名 + 实体小米 15 升级）**：固定发行证书 `5557c8b4f3c1...`、AAB 27 份原生调试符号、27 枚 `arm64-v8a` ELF `0x4000` 页对齐与 126 项许可资源通过校验；在**小米 15 真机（`38a4fe3d`、`24129PN74C`、Android 17 / API 37、4096 字节页，保留 `com.retrobox.debug` 不受影响）**由全新 `0.3.1-rc.2`（`versionCode 10`）导入 NES 样本并玩至 World 1 地图保存 `slot-0` 退出后，经 [`verify_upgrade.py`](../platforms/android/verify_upgrade.py) 完成 `10 -> 11` 同签名同 UID 原地覆盖升级，升级后实机确认设置页 `核心 26/26`、`继续游戏` 恢复进度并成功手动读入 `slot-0`（连同此前 `RetroBoxQA` 硬件 GPU 模拟器 `10 -> 11` 与 `slot-0`/`slot-99`/`battery` 逐字节校验）；
  - **Windows x86_64（`0.3.1`交叉编译 + CrossOver `RetroBoxQA` 隔离瓶验证）**：使用 `cargo xwin`（`WinSDK 10.0.22621`）产出的 `RetroBox.exe`（52M PE32+）搭配锁定 `cores-v2026.12.30-rc.1` 26 枚 `.dll` 与便携布局实测通过：`--verify-release-build` 验签退出码 0；1280×720 GUI 启动渲染（Apple M5 Vulkan + Slint 软件后备，识别 `核心 28/28` 与 `FreeBIOS`）；`runtime_smoke.exe` 全 26 枚 Windows `.dll`（29 平台探测）通过 ABI 探针；`windows_install_tests.exe` `1 passed, 0 failed, 1 ignored`（`interrupted_upgrade` 通过、`ntfs_disk_full` 忽略）；`updater::tests` `12 passed, 1 failed`（仅 `portable_helper_preserves_user_files_and_restores_on_launch_error` 因 Wine 瓶内未装 `rustc` 报 `NotFound`）；实核与即时档往返通过 `fceumm`、`melonds`、`gambatte`、`mgba`、`snes9x`、`genesis_plus_gx`、`ruffle`（Wine 下 Apple M5 Vulkan）及内嵌 `Temurin-21.0.13.1+2-LTS`；**已知限定**：`freej2me` 经 `javaw` 读取 `Status 1` 后在无头 Wine Java AWT 管道阻塞超时，macOS 本机 `makensis` 打包 160 MB 载荷发生 `std::bad_alloc`（本轮 Windows 验收基于便携目录执行）；
  - **Linux x86_64**：本轮已按用户明确要求跳过本机测试验证（`pre_release_accept.py --skip-linux` 记为 `SKIP`；四端核心锁 `cores-v2026.12.30-rc.1` 与 CI 编译链路先前回合已通过）；
  - **WebDAV HTTPS 轮换**：三阶段累计写入 3/4/5 次全部通过。
- **待完成（阻断正式 `v0.3.1` / `Latest` 放行；`cores-v2026.12.30-rc.1` 与 `beta-latest` `0.3.1-rc.2` 现已作为公开预发布版本对外开放）**：实体 `16 KiB` 内核页 Android 机型实测与真机跨端同步（`SAVE-01..05`）；Windows 实体硬件 NSIS 安装包制作/回滚与 `freej2me` Windows 原生交互；Linux 实机交互验收（本轮已跳过）；最终 `v0.3.1` 提交签收、7 产物 `release-v1.json` 稳定频道验签及按需决定是否补齐 macOS 公证。

## 本机 macOS 验收（2026-12-30）

- 本机打包支持从 GitHub 缓存恢复已审核的 61 个核心输入，继续核对归档与成员摘要。来源与交接脚本 11 项通过，含缺档、额外文件、篡改拒绝及保留原件。

- macOS 在 Apple Silicon 本机执行检查及发布打包，托管 Mac 仅手动选用。联合发布在 Linux 校验本机草稿后汇入六个桌面包与 Android APK。详见[放行步骤](desktop-release-readiness-v1.0.md)。
- 本机严格全目标检查通过，工作区 602 通过、0 失败、99 忽略，核心输入与交接测试 10 项通过。Android 远端私钥与证书指纹核对通过。[macOS 两种试包](rc1-migration-v1.0.md)各 26 个核心摘要一致，接续公开 RC1 的两款游戏共 4 组通过。待冻结 SHA 后全量重建、草稿交接、签名和真机复核。

## Android ARM64 与桌面联合发布（2026-12-30）

- 主 CI 增加 ARM64 APK 构建与校验。发布流程共用版本名，隔离 26 核心构建与签名，固定证书指纹并复核 APK 摘要，清单包含桌面六包和 Android APK。已配置长期签名凭据。正式包和旧 QA 证书不同，待[联合放行验收](desktop-release-readiness-v1.0.md)。
- 本地工作区 602 通过、0 失败、99 忽略，发布脚本 5 项、核心来源 8 项通过。单核心调试包构建和模拟器记录见[复审](release-review-0.3.1-v1.0.md)。0d15b85 远端四端通过，回下载 Android 产物的仪器测试 13 通过、0 失败、2 条件跳过。仍需最终提交的本机 macOS 和其余三端远程 CI、正式全量包、真机双向读档与升级。

## macOS 模拟线程退出回归（2026-12-30）

- 以调用方释放信号验证卡住的核心不会阻止停止调用返回，并检查等待期、退出命令和句柄移交。生产超时不变。本地连续 50 次通过，严格全目标检查通过，工作区 602 通过、0 失败、99 忽略。最终候选仍需按提交核对三端 CI。
## P0-02 Wii U 与 PSV 原生存档（2026-12-30）

- 退出游戏和关闭应用共用后台捕获路径。捕获失败时显示错误并保留磁盘进度。恢复时拒绝空快照，标记提交失败回滚原目录。两平台的备份写入失败、标记替换失败与重试，以及桌面中英文错误状态测试通过。
- 本机 ARM64 拒绝编译警告的全目标检查通过，工作区测试 602 通过、0 失败、99 忽略。公开 RC1 解包、临时 HTTPS 迁移重启和系统钥匙串配对证据见[发布复审](release-review-0.3.1-v1.0.md)。待真机双端读档和签名包退出提示复核。

## OPS-002 Windows 写满后的恢复空间（2026-12-30）

- 替换前分配 2 MiB 实际磁盘空间，回滚核验后释放。加入独立 NTFS 小卷写满、进程中断和重新挂载复验。工作区 598 通过、0 失败、99 忽略，独立助手中断测试通过。[远端 NTFS 写满及重挂载](release-review-0.3.1-v1.0.md)已确认错误 112、恢复两次及再次升级成功，真实硬件掉电和签名包仍待验收。

## OPS-002 桌面回归调度（2026-12-30）

- 2a63809 的 Windows、Linux 和文档通过。macOS 15 未取得运行器，新增手动选择 macOS 26 ARM64，当时默认平台和测试不变。本地按 CI 配置检查全部目标，工作区 598 通过、0 失败、99 忽略，开发核心加载回归通过。48f35d9 复跑 Windows、Linux、文档通过，macOS 26 严格编译通过，模拟线程停止测试超过 120 ms，需验证阻塞行为。

## OPS-002 公开 RC1 游戏读档（2026-12-30）

- 修复仅有 local 槽位目录的备份不能迁移。公开 macOS RC1 核心进程和新版调试程序已用两个 NES 游戏完成跨核心迁移、首帧比对和另存重启复读。工作区 598 通过、0 失败、99 忽略，另行执行两次环境依赖用例均通过。正式签名版 GUI 与其余平台仍待验收，见[证据](rc1-migration-v1.0.md)。

## OPS-002 Windows 中断重放与低空间恢复（2026-12-30）

- 原安装包重试前按文件清单重放未完成恢复，便携助手支持单独 recover。工作区 597 通过、0 失败、98 忽略。独立助手子进程退出、二次中断、错清单和写满注入回归通过。RC1 迁移另在 160 MiB APFS 独立卷实际写满，释放空间重试后 512 个文件逐字节一致。
- 仍需物理断电、签名包跨版本读档，见[验收记录](release-review-0.3.1-v1.0.md)。

## OPS-002 Unix 更新中断恢复（2026-12-30）

- Linux 和 macOS 改为同卷原子交换，加入目标卷空间检查和可重复执行的恢复命令。本机 SIGKILL 后两次恢复成功。工作区 597 通过、0 失败、98 忽略。待实包、外盘和真实断电验证，见[恢复步骤](release-review-0.3.1-v1.0.md)。

## OPS-002 RC1 离线迁移（2026-12-30）

- 新增[离线迁移命令](rc1-migration-v1.0.md)，拒绝覆盖或合并已有数据，校验可用空间与复制前后内容。工作区 596 通过、0 失败、98 忽略。旧版源码使用新签名测试清单，双频道均拒绝危险首跳。待公开 RC1 与发行包离线读档及退回验证。

## OPS-002 Windows 安装事务（2026-12-30）

- NSIS 和便携更新共用独立助手，以包内受管文件为清单，在安装同卷预备新版和旧文件副本，失败时逆序恢复并移除新增文件。保留事务记录和备份。临时目录两种模式的错版回滚、重试及额外文件保留通过。NSIS 模拟包编译、7-Zip 路径检查及 8 项核心门禁通过，工作区 594 通过、0 失败、98 忽略。
- 已增加 Windows 原生安装器故障注入，仍须验收最终签名包和物理机，见[发布复审](release-review-0.3.1-v1.0.md)。

## OPS-002 首跳保护与更新回滚（2026-12-30）

- 发行清单最低更新器设为 0.3.1-rc.2，稳定和 Beta 共用。安装前复核文件大小和 SHA-256。应用包、AppDir、AppImage 切换后先启动不读取用户库的版本与界面探针，异常时恢复原件。探针只确认事件循环可运行。
- 本机全工作区 594 通过、0 失败、98 忽略，签名脚本测试 4 项通过。待完成 RC1 实包拒更、真实签名包迁移、断电恢复和完整启动后读档，见[验收文档](release-review-0.3.1-v1.0.md)。

## P1-07 桌面 WebDAV 账户提交（2026-12-29）

- 按账户和配置代次隔离密码与口令。保存前验证连接与云端清单，配置同步落盘成功后才生效。手动改口令支持断点恢复。全工作区 592 通过、0 失败、98 忽略。
- 待完成系统凭据库拒写、强制退出重启和真实 HTTPS 双机迁移，见[复审](release-review-0.3.1-v1.0.md)。

## P1-09 桌面核心候选清单（2026-12-29）

[12 月 29 日锁更新](https://github.com/oneincase/RetroBox/actions/runs/52553984885)涉及 Windows 和 Linux 的 41 个输入，来源地址和核心集合不变。独立核对全部 61 项索引，并复取 Windows Citra、两端 Gambatte 和 Linux PCSX-ReARMed，4 个 ZIP 及其内部核心的 SHA-256 均一致。以下记录保留首次锁定和排错过程。

- 新增手动 Linux 工作流，按三端构建脚本读取 61 个 Buildbot 输入，与上游日期和 CRC32 索引对照，计算压缩包和核心 SHA-256。候选仅供复核，不能自动更新发布锁。[清单生成成功](https://github.com/oneincase/RetroBox/actions/runs/52550029077)。本机复核全部索引并抽查 6 个压缩包和内部核心。
- 三端构建和缓存读取执行双重摘要校验，复用制品须同仓同提交，发行流程回读六包并在签名前复核。上游索引与缓存不一致时拒绝更新，按构建日期区分下载请求。候选与锁完全一致时直接复验本次下载的 ZIP 再写共享缓存。核心门禁 8 项、原发布门禁 4 项通过，全工作区 592 通过、0 失败、98 忽略。待候选六包实测和许可复核。

## Windows 回归与 P1-06 等待截止时间（2026-12-29）

[a8391f3 的 Windows 结果](https://github.com/oneincase/RetroBox/actions/runs/52539078325/job/162551865864) 中，P0-04 串行全量中的视频用例和三次独立重跑均通过，三次均完成分批光流与插帧，另有逐字节一致性与便携更新复制测试通过。仍需 Windows 实体 GPU。

本轮唯一失败为 P1-06，启动已返回超时但未满四秒。现改为每次唤醒都重新核对单调时钟与存档占用，保持四秒断言。修复后本地工作区 589 通过、0 失败、98 忽略，待最终 SHA 三端复验。

## P0-04 软件适配器光流提交（2026-12-29）

[107a2b3 的 CI](https://github.com/oneincase/RetroBox/actions/runs/52536055419) 中 Windows 主机上的 Android 模块 46 项全通过，原 17 项失败已消除。Windows DX12 软件适配器在两次超分提交后退出 2173，串行和独立测试均复现。暂未取得原生转储，不能确定根因。

- CPU 适配器的粗光流改为每批最多 16 行并等待完成，保持搜索范围与分辨率。Metal 上 39×37 样本分批和单次输出逐字节一致。本地工作区 589 通过、0 失败、98 忽略。待 Windows 串行及三次独立回归、实体 GPU 验收。
- 同轮 macOS 模拟线程停止测试超过 120 毫秒，本机单项连续 40 次通过，保留原阈值并复跑远端。

## Windows 主机上的 Android 存储回归（2026-12-29）

[414063e 的 Windows 日志](https://github.com/oneincase/RetroBox/actions/runs/52532479338/job/162529362330) 已通过严格编译、便携更新原生复制与回滚、DX12 软件适配器视频重跑。Android 模块在游戏导入、存档和传输用例中有 17 项失败。导入提交前已释放标题文件句柄，存档与冲突副本在 Windows 刷新已提交文件，Android 继续同步父目录。macOS 本地全量 588 通过、0 失败、98 忽略。待 Windows 全量复跑，实体机读档仍须另验。

## OPS-002 P1-03（2026-12-29）

- 更新清单按系统、架构、安装模式和包类型匹配，兼容同类型旧键。缺包、错包和安装前拦截已有回归。 本地全工作区 通过 582、失败 0、忽略 98。

## OPS-002 P1-01（2026-12-29）

- 使用系统 ditto 打包的模拟应用已验证 MoltenVK 链接与内容，拒绝越界、绝对路径和便携 ZIP 链接。 本地全工作区 通过 584、失败 0、忽略 98。

## P0-04 Windows 视频回归（2026-12-29）

- 桌面 CI 在 Windows 串行测试后独立复跑 wgpu 超分和插帧，显示适配器、设备、提交、断言完成或未执行。本机 Apple M5 / Metal 单项 1 通过，工作区 584 通过、0 失败、98 忽略。[Windows 独立重跑](https://github.com/oneincase/RetroBox/actions/runs/52531295164/job/162525144010) 实际执行 DX12 软件适配器超分与插帧，1 通过、0 失败、0 忽略。全量检查暴露联机集成测试 Unix 专用导入，已修复。本地全工作区复跑 587 通过、0 失败、98 忽略。待 Windows 全量复验与实体 GPU 验收。

## OPS-002 P1-02（2026-12-29）

- 拒绝缺少便携标记或混有卸载程序的目录。移除清理命令，保留同卷备份，启动命令失败时尝试恢复。已验证脚本结构，新增 Windows 原生复制回归，待远端执行及实包文件占用测试。 本地全工作区 通过 584、失败 0、忽略 98。

## P1-06（2026-12-29）

- Unix 和 Windows 的核心启动入口在等待旧核心保存超时后返回可重试错误。修正最后一个回收任务退出与新任务注册的竞态。双任务占用同目录满四秒触发超时，其他目录及释放后重试通过。 本地全工作区 通过 585、失败 0、忽略 98。

## P1-05（2026-12-29）

- 退出游戏或应用时等待电池存档写入。失败时保留暂停的核心并提示重试。模拟目录不可用和连续两次替换失败，确认旧档不变、新档分别留在 .srm.pending-*，重试成功。待实机核对提示和暂停恢复。 本地全工作区 通过 586、失败 0、忽略 98。

## OPS-002 P1-04（2026-12-29）

- 应用包和 AppImage 使用独立同卷暂存及回滚目录，启动命令失败时恢复旧版。已验证模拟应用恢复和 AppImage 已有备份保护。仍缺断电恢复、低空间实测和新进程健康回执。 本地全工作区 通过 587、失败 0、忽略 98。

## P1-08（2026-12-29）

- 手柄切换经现有核心队列执行，成功后才回写偏好。模拟等待期间连续切换及会话重置，确认只保留最后请求且旧会话无法清空新请求。待无响应核心实机验证交互和失败提示。 本地全工作区 通过 588、失败 0、忽略 98。

## OPS-002 Linux 更新保护（2026-12-29）

- P0-01、P0-03 已在临时样本验证。仅接受独立 RetroBox.AppDir 原地升级，保留顶层和 usr/bin 便携数据、标记及完整旧目录，启动命令失败时尝试恢复。全工作区 581 通过、0 失败、98 忽略。
- 待完成 Linux 实包外盘、断电恢复、重启读档与 RC1 手动迁移，见[发布复核](release-review-0.3.1-v1.0.md)。

## Windows 局域网接口枚举（2026-12-29）

- 仅在 Unix 分支使用可变的网卡集合，修复 Windows 在禁止告警时的两处 unused_mut。首轮远端检查通过 Android 模块后发现桌面同类告警，已限定桌面枚举函数和导入的编译平台。本地全工作区 581 通过、0 失败、98 忽略，待 Windows 复跑。

## 0.3.1 跨端存档修复与待完成项（2026-12-29）

- SYNC-004、SYNC-006。Android 和桌面单槽、批量与启动同步按保存时间自动选择，保留被替换内容。即时档保留来源核心和时间，允许同名核心不同构建尝试读回。Android 补入 Wii U / PSV 原生目录槽 100。桌面刷新失败时停止恢复旧目录。
- 本机 `CARGO_INCREMENTAL=0 cargo test --locked --workspace --no-fail-fast` 576 通过、0 失败、98 忽略。Gradle 离线构建 Debug 与 AndroidTest 成功。回环 HTTPS 密钥轮换的初始化、中断和恢复均通过。
- [跨端验收](cross-platform-save-acceptance-v1.0.md)单列环境测试。macOS 与 Android ARM64 硬件 GPU 模拟器完成 FCEUmm 同版及跨版本的双向即时档、SRAM 往返及第三个空目录读档。Wii U 和 PSV 合成目录测试通过。
- **待完成，阻断放行**。物理手机与三端实机、独立离线设备时钟偏差、其他核心和目录档实际续玩、存档失败提示、Linux 升级、稳定频道及三端 CI 见[发布复审](release-review-0.3.1-v1.0.md)。

## Android 性能遥测、Switch Pro 按键、Wii U 汉化/Mod 与《荒野之息》帧率优化（2026-12-29）

- **直出核心 FPS 口径对齐桌面端 + Android 系统性能遥测**：
  - 将 Android [`session.rs`](../crates/retrobox-android/src/session.rs) 与 [`netplay_worker.rs`](../crates/retrobox-android/src/netplay_worker.rs) 的帧率统计对齐桌面 `direct_frames` 口径：仅在非重复的核心输出帧（`!frame.duped`）实际投递至 UI 时累加 `delivered` 计数，并通过 [`format_perf_pill`](../crates/retrobox-android/src/platforms.rs) 按标称帧率 × 倍速的 `94% / 76%` 划分绿/橙/红健康色调。
  - 新增 [`telemetry.rs`](../crates/retrobox-android/src/telemetry.rs) 与 [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) `samplePerfMetrics`：在后台每 `~1 s` 非阻塞采集进程 CPU%（`getrusage(RUSAGE_SELF)`）、GPU 负载或温度（Android 16+ `SystemHealthManager.getGpuHeadroom` → KGSL/Devfreq sysfs → `thermal/gpuss*` GPU 热敏温度回退）、电池净功耗（`BATTERY_PROPERTY_CURRENT_NOW/AVERAGE` × 电压，通过 `batteryChargeSign` 自动学习高通/OEM 反转充电符号并在零值或极端满电涓流时回退 `--W`）及 `PowerManager.getCurrentThermalStatus()`（`>= Moderate` 标红并后缀 `·热`）。
  - 在 [`android.rs`](../crates/retrobox-android/src/android.rs) 游玩顶栏渲染横屏单行紧凑胶囊与竖屏 `40px` 双行紧凑胶囊，竖屏含遥测信息时自动将游戏区 [`view-y`](../crates/retrobox-android/src/android.rs) 下移至 `top-edge + 90px` 避免遮挡。
- **Wii U 虚拟按键升级为 Switch Pro 布局**：
  - 在 [`platforms.rs`](../crates/retrobox-android/src/platforms.rs) 新增 [`PadLayout::SwitchPro = 7`](../crates/retrobox-android/src/platforms.rs) 并映射至 `wiiu`（保留游玩顶栏 `切屏·电视 / 切屏·GamePad`）；在 [`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 新增 `pad-layout == 7` 布局：顶部 `L / ZL / ZR / R` 四肩键、非对称左上 `L-Stick` + 左下十字键、右上任天堂 `X / Y / A / B` + 右下 `R-Stick` 以及底部 `L3 / − / + / R3` 功能栏，`use-switch` 自动切换 Nintendo 键标。
- **Wii U 汉化包与 Linkle Mod 上传、持久化管理及紧凑横屏弹窗**：
  - 向小米 15 真机（`38a4fe3d`）推送并扫描入库《塞尔达传说：旷野之息》（欧版 `00050000101C9300` `Ver.1.5.0 DLC Ver.3.0`，`.rpx`/Loadiine `U-King`），同步上传 `汉化包`（`91WiiNS官中NS移植`）、`Linkle Mod (林可儿主体)` 及 6 套 `Linkle 可选扩展`（共 158 个文件、`433.8 MiB`）。
  - 新增 [`mods.rs`](../crates/retrobox-android/src/mods.rs) 复用 `retrobox_emulator::wiiu_mods` 的发现、同名覆盖冲突检测与挂载守卫 `MountedWiiuModsGuard`，并在 `<root>/wiiu-mods-v1.json` 持久化按游戏隔离的开关、排序与新增模块列表；《荒野之息》首次扫描自动按「`汉化包` → `Linkle 可选扩展` → `Linkle Mod (林可儿主体)`」顺位启用且后续增量发现不覆盖用户偏好。
  - 在暂停抽屉（「汉化包与 Mod」）与库详情抽屉接入单层 `menu == 8` [`WiiuModsOverlay`](../crates/retrobox-ui/ui/pages/wiiu_mods_overlay.slint)，并为横屏矮视口新增 `short: self.height < 460px` 紧凑排版，修复横屏下安全区叠加导致的列表与底栏裁剪问题。
- **Wii U《荒野之息》Android 帧率综合优化**：
  - 新增 [`cemu-libretro-08-android-perf.patch`](../prototype/scripts/cemu-libretro-08-android-perf.patch) 并在 [`build-cores-android.sh`](../prototype/scripts/build-cores-android.sh) 以 `EXTRA_FLAGS=-O3` 编译 `libcemu_libretro.so`，同时在 Android `CemuLibretro` 开启 `s_render_ahead` 时采用 `60%` 帧周期等待预算（`600000.0 / s_output_fps` μs）。
  - 优化宿主 Vulkan 回读与帧提交：[`readback.rs`](../crates/retrobox-video/src/vulkan_frontend/readback.rs) 增加 `HOST_CACHED` 缓存分配与 `invalidate_mapped_memory_ranges` + `u64` 步进 [`copy_rgba_opaque`](../crates/retrobox-video/src/vulkan_frame.rs)，[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) 为硬件回读接入 6 槽 `hw_buf_pool` 零重复分配复用。
  - 在 [`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) 为 Android/HarmonyOS `wiiu` 下发平衡默认核心选项（`cemu_cpu_mode=multicore_recompiler`、`cemu_thread_quantum=100000`、`cemu_gx2drawdone_sync=disabled`、`cemu_vk_accurate_barriers=disabled`），并在 [`wiiu_packs.rs`](../crates/retrobox-emulator/src/wiiu_packs.rs) 新增 `PackSettings::seed_android_botw_defaults_if_missing`，首次缺省 `.tsv` 时自动初始化《荒野之息》平衡预设（`FPS++` `60FPS Limit (Default)` + `Graphics` `Shadows="Low (50%)"` + `Anti-Aliasing="None"`，保持原生 `1280×720` 输出且不覆盖用户后续更改）。
- **验证与实机实测（小米 15 `38a4fe3d` · Android 17 · `Adreno 830` · `2670×1200`）**：
  - 全量重编与校验：[`build-android.sh --offline`](../prototype/scripts/build-android.sh) 构建并验收 `platforms/android/app/build/outputs/apk/debug/app-debug.apk`（`1,051,572,755 B`，27 枚 ARM64 `.so` 16 KiB 页对齐与 134 项许可/补丁/DEX 校验零错误）。
  - 真机干净首启与实机表现：确认 `00050000101c9300.tsv` 与 `wiiu-mods-v1.json` 从空白自动生成，编译完成 `781 shaders` / `721` 管线并按预期顺位挂载全部 8 个 Mod；实拍验证《荒野之息》简中菜单（`Ver.1.5.0 DLC Ver.3.0`，菜单/对话 `57.9–61.1 FPS`、`CPU 26–27% · GPU 52–53°C`）、林可儿主模型、Switch Pro 全套虚拟按键、遥测胶囊（如 `49.9 FPS · Wii U · 1280×720 · CPU 34% · GPU 51°C · +0.2W`）、神庙满效场景（`1280×720` 原地雾效与光照 `32.9–37.5 FPS · CPU 41–51% · GPU 57–62°C · +0.2–0.7W`，此前热身跑动区间 `44.5–49.7 FPS`）及横屏紧凑 `WiiuModsOverlay`（8 挂载、4 冲突汇总及底栏完整可见），暂停 → 退出游戏安全落盘返库无崩溃，宿主与设备端临时文件均已清理。
  - 主机与 NDK 检查（最终代码与文档落地后复测）：[`check-docs.py`](../prototype/scripts/check-docs.py) 67 份文档 0 断链；`RUSTFLAGS="-D warnings" cargo check --locked --offline --workspace --all-targets`、`cargo ndk -t arm64-v8a --platform 26 check --locked --offline -p retrobox-android -p retrobox-platform`、`gradle --offline compileDebugJavaWithJavac -x cargoDebug -x coresDebug` 全部零告警通过。

## Android Flash（Ruffle）在线资源加载卡死修复（2026-12-29）

- **根因定位**：[`ruffle-libretro-android.patch`](../prototype/scripts/ruffle-libretro-android.patch) 此前为了剥离桌面 `isahc`/libcurl 在 Android 上将 `src/backend/navigator.rs` 的 HTTP/HTTPS 请求直接硬编码返回 `Err(Error::FetchError("HTTP disabled on Android"))`；对依赖远端广告/配置或二次分片资源的 `.swf`（例如《拳皇18_fixed》通过 `MovieClipLoader` 请求 `cdn.comment.4399pk.com` 的 `ad_as2.swf` 与 `base_100005525.xml`），核心即在首屏就触发 `Load ad_as2 Error`，永远停留在「游戏加载中........」。
- **异步 HTTP/HTTPS 与生命周期修复**：在 [`ruffle-libretro-android.patch`](../prototype/scripts/ruffle-libretro-android.patch) 的 Android 依赖中接入纯 RustLS HTTP 客户端 `ureq = "3"`，并在 `src/backend/navigator.rs` 实现 `android_http::AndroidHttpPool`（`MAX_HTTP_WORKERS = 4`、`Mutex<QueueState> + Condvar`、连接 8s / 总超时 30s、上限 128 MiB、支持 GET/POST、`Waker` 驱动异步 Future 不阻塞 `retro_run` 帧循环）；当 `upgrade_to_https` 将 `http://` 改写为 `https://` 遭遇传输/TLS 错误时自动回退原 `http://`；`Drop` 在 `800 ms` 有界等待窗口内唤醒并回收所有工作线程，避免早于 Bionic `dlclose` 悬空导致 `SIGSEGV` 或触发 `SimThread::stop_and_unload_detaching` 2s 超时；同步更新 [`CORES.md`](../prototype/CORES.md) 说明。
- **验证结果（全部在最终改动后完成）**：
  - 全量重编与打包校验：[`build-android.sh --offline`](../prototype/scripts/build-android.sh) 全程构建并验收 `platforms/android/app/build/outputs/apk/debug/app-debug.apk`（`1,051,572,653 B`，27 枚 ARM64 `.so` 满足 `0x4000` 16 KiB 页对齐、133 项许可证与构建资产校验零错误）。
  - **`RetroBoxA0`（`-no-window -gpu host`）AVD 实测**：安装官方 `app-debug.apk` 后复测《拳皇18_fixed》，日志实证成功发起并完成 `GET https://cdn.comment.4399pk.com/baseconfig/base_100005525.xml`（`200 OK`）及不可达广告库 HTTPS→HTTP 回退，读秒至 `广告播放时间：10` → `EventListener,remove ad.` 后顺利清除「4399 游戏加载中」，进入《闪翼拳皇1.8》更新说明页（`59.9 FPS`）及开场动画（`60.4 FPS`）；退出返回游戏库无崩溃且立即复开《摩尔庄园 梦想建筑师》（`60.2 FPS • 960×560`）正常。
  - 主机与 NDK 回归：`RUSTFLAGS="-D warnings" cargo check --locked --offline --workspace --all-targets`、`cargo ndk -t arm64-v8a --platform 26 check --locked --offline -p retrobox-android -p retrobox-platform`、`gradle --offline compileDebugJavaWithJavac -x cargoDebug -x coresDebug` 全部零告警通过。

## Android 对齐桌面端最新优化与 v0.4 体验（2026-12-29）

- **v0.4 一级 `联机` 页签、单层弹框与离线扫码闭环**：
  - 按 [`slint-component-spec-v0.4.md`](./slint-component-spec-v0.4.md) 与 [`AGENTS.md`](../AGENTS.md) 单层弹框规范，将桌面 `NetplayPage` 与 Android [`MobileNetplayPage`](../crates/retrobox-android/src/mobile_netplay.slint) 对齐为顶栏第 3 个主导航页签（`首页 | 游戏库 | 联机 | 收藏`）与页内 `hub -> create -> room` 三态下钻；在 [`PillButton`](../crates/retrobox-ui/ui/components/pill_button.slint) 增加矢量 `icon` 属性以 `"chevron-left"`/`"chevron-right"` 替换 Android 缺字 `◀`/`▶`、修正 `Flickable` 子容器 `x: 0; y: 0; content-width/content-height` 顶边对齐并收紧竖屏 `create`/`room` 单行顶栏高度；修复 [`netplay_lobby.rs`](../crates/retrobox-android/src/netplay_lobby.rs) 与 [`retrobox-netplay/src/lobby.rs`](../crates/retrobox-netplay/src/lobby.rs) 共享 `_retrobox._udp.local.` TXT 发现，新增 [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) `MulticastLock` 与纯 Rust 离线二维码解码（[`qr_decode.rs`](../crates/retrobox-netplay/src/qr_decode.rs) + [`QrScannerActivity.java`](../platforms/android/app/src/main/java/com/retrobox/QrScannerActivity.java)，兼容非 1 `pixelStride` Y 平面），并修复 `create` 页签系统返回键受搜索词抢占及竖屏 `room` 4P 高度截断问题。
- **画面、Wii U 图形包/预热、多屏与触控/输入对齐**：
  - **显示与 PS2/PSV 各向异性过滤**：[`graphics.rs`](../crates/retrobox-android/src/graphics.rs) 与桌面 `profile.rs` 对齐，保留全平台无初始滤镜与 SDR `饱和度/对比度/伽马` 调节，并为 `ps2`/`psv` 开放 13 行 `GfxOverlay` `各向异性过滤` 行及运行期 `set_anisotropic_filtering` 热更新（`psp` 保持 15 行；`netplay_worker.rs` 对局期同步应用色彩与滤镜）。
  - **Wii U 图形包持久化与着色器预热**：将桌面 `PackSettings`、`pack_paths` 与 `build_pack_tree_rows` 抽取至共享模块 [`wiiu_packs.rs`](../crates/retrobox-emulator/src/wiiu_packs.rs)（桌面 [`graphic_packs.rs`](../crates/retrobox-emulator/src/core_process/graphic_packs.rs) 与 [`pack_tree.rs`](../crates/retrobox-app/src/bindings/pack_tree.rs) 直接委托零重复）；Android [`session.rs`](../crates/retrobox-android/src/session.rs) 启动 `wiiu` 时预装载 `<root>/core-saves/wiiu/graphic-pack-options/<title_id>.tsv` 并缓存目录映射，[`android.rs`](../crates/retrobox-android/src/android.rs) 接入 `CoreOptionsOverlay` `wiiu` 模式、`packs` 折叠树及后台线程原子写回；[`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) 与 [`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) 新增通用 `set_warmup_progress_hook`，联合 `set_startup_progress_hook` 将 Wii U 解包与着色器预热进度推入加载提示。
  - **多屏预设、PSV 背触与重启**：[`session.rs`](../crates/retrobox-android/src/session.rs) 升级 3DS 为 5 档 `(citra_layout_option, citra_swap_screen)` 组合切换（双屏/主大/上屏/下屏/左右）；[`input.rs`](../crates/retrobox-android/src/input.rs) 新增 `stylus_allowed_for_layout` 屏蔽 NDS `Top Only`、3DS 单上屏与 Wii U 仅 TV 模式触控；暂停菜单补齐 `Restart`（[`SimThread::restart`](../crates/retrobox-emulator/src/sim_thread.rs)）、Wii U `图形包与核心` 标题与 PSV `背部触控 (L2)`（`BIT_L2`）；[`saves.rs`](../crates/retrobox-android/src/saves.rs)/[`cloud.rs`](../crates/retrobox-android/src/cloud.rs)/[`mobile_dialogs.slint`](../crates/retrobox-android/src/mobile_dialogs.slint) 支持在单层 `slots` 弹窗内直接删除本地手动/自动存档槽。
  - **详情抽屉、库维护与设置对齐**：[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 与 [`catalog.rs`](../crates/retrobox-android/src/catalog.rs) 为 `GameRow` 增补 `lan-supported` 门控与 `bios-missing` 一键跳设置（零嵌套弹窗）；[`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 常规页新增音量步进与静音、库页面新增内联二步确认「清理失效条目 / 移除所有封面 / 移除全部游戏」（[`library.rs`](../crates/retrobox-android/src/library.rs)）以及核心/BIOS 页「全部 / 缺失 / 已有」无闪烁筛选。
- **验证结果（全部在最终代码改动后运行/复测）**：
  - 主机全工作区与桌面集成测试：`RUSTFLAGS="-D warnings" cargo check --locked --offline --workspace --all-targets` 零告警通过。
  - Android 交叉编译、Java 与打包校验：`RUSTFLAGS="-D warnings" cargo ndk -t arm64-v8a --platform 26 check --locked --offline -p retrobox-android -p retrobox-platform` 零告警通过；`gradle --offline compileDebugJavaWithJavac -x cargoDebug -x coresDebug` 通过；[`build-android.sh --offline`](../prototype/scripts/build-android.sh) 生成并通过 133 项验证的 `platforms/android/app/build/outputs/apk/debug/app-debug.apk`（`1,052,705,285 B`）。
  - **跨端真机局域网联机与 UI 实测（Mac `192.168.1.4` ↔ 小米 15 `38a4fe3d` / `192.168.1.3`）**：安装最终 `app-debug.apk` 与构建 `target/debug/retrobox` 后实测通过——小米 15 横屏（`2670×1200`）与竖屏（`1200×2670`）`联机` 页签与 `+ 创建房间` 列表无顶边距留白且矢量网卡箭头正常；Mac 创建《最终幻想 1 - 黑暗篇》（`NES · FCEUmm`，SHA-256 `ffc36fcc05ba`）公开房间后，小米 15 通过 mDNS `_retrobox._udp.local.` 自动发现并点击「加入」，两端同步核对 **Path B `SAS: 110555`** 批准入座；Wi-Fi RTT 探测 `p50 5.9 ms · p99 34.6 ms · D=2`；双方同步推进隔离沙盒联机对局至 **校验帧 `#9119`（`61.2 FPS`、零失步）**，并验证 Mac 游玩态 Pause → 单层 `NetplayRoomOverlay`（「查看房间」）与「退出房间」清洁收尾。
  - **待续验证边界**：按当前节奏暂跳过真机 Camera2 实时拍码、Android 建房反向扫描及真机 Wii U 图形包 / 3DS 五模式 / PSV 背触 / `MobileSettings` 批量清理的实机交互复测（纯 Rust `qr_decode` 4 项单测已于主机通过），后续另行补充。

## Android 全平台追平：26 核心 / 28 平台补齐与 5 平台 AVD 实测（2026-12-29）

- **26 核心 / 28 平台与桌面端全面追平**：
  - [`prototype/scripts/build-cores-android.sh`](../prototype/scripts/build-cores-android.sh)、[`prototype/scripts/build-android.sh`](../prototype/scripts/build-android.sh) 与 [`platforms/android/app/build.gradle`](../platforms/android/app/build.gradle) 新增构建、打包与合规校验 5 款 ARM64 核心（合计 **26 核心 / 28 平台 / 27 枚 ELF**，全程 `android-26`、`c++_static` 与 `0x4000` 页对齐）：`libpcsx2_libretro.so`（PS2，`libretro/parallel-ps2` `a28c11eaa7`）、`libcemu_libretro.so`（Wii U，`libretro/parallel-gx2` `2cd86b5072` + 3 项补丁）、`libvita3k_libretro.so`（PS Vita，`WizzardSK/vita3k-libretro` `ce7eba3f2e` + `vita3k-libretro-android.patch`）、`libruffle_libretro.so`（Flash，`JesseTG/ruffle_libretro` `e7a2498f87` + Cargo 工作区隔离与 `-landroid`）、`libfreej2me_libretro.so` 与 `assets/freej2me/freej2me-android.dex`（Java J2ME，`hex007/freej2me` `eb4ac87e9a` + JDK 9 兼容/`freej2me-android.patch` 26 项补丁）。
  - Android 宿主（[`crates/retrobox-android`](../crates/retrobox-android/Cargo.toml)）完成全 28 平台档案与目录/流式导入（`ps2`/`psv` 8 GiB、`wiiu` 32 GiB、`elf`/`wua`/`wud`/`wux`/`rpx`/`vpk`/`pkg`/`swf`/`jar` 嗅探与 PSV/Wii U 目录式标题包 `bundle` 扫描）、BIOS 导入（`ps2`/`psv`/`wiiu`）、非即时档平台适配（[`progress.rs`](../crates/retrobox-android/src/progress.rs)/[`cloud.rs`](../crates/retrobox-android/src/cloud.rs)/[`session.rs`](../crates/retrobox-android/src/session.rs)）、Wii U 电视/GamePad 动态切屏、Flash 虚拟键盘映射（[`SimThread::send_keyboard_event`](../crates/retrobox-emulator/src/sim_thread.rs)），以及 `:j2me` 独立隔离服务进程 [`FreeJ2meService`](../platforms/android/app/src/main/java/com/retrobox/j2me/FreeJ2meService.java) / [`j2me.rs`](../crates/retrobox-android/src/j2me.rs)。
- **跨层排障与运行期加固**：
  1. **Ruffle (`flash`) 链接与 TLS 退出 `SIGSEGV`**：补齐 `-C link-arg=-landroid` 修复 `ANativeWindow_setBuffersGeometry` 缺失；定位到 Android Bionic 下 `dlopen`/`retro_get_system_info`/`retro_run` 在 `retro-session` 与 `retrobox-sim` 登记的 `pthread_key` 析构在线程退出前若提前 `dlclose` 会触发 `SIGSEGV`，在 [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs)（`DetachedCoreLibrary` 与 scoped 探测 `probe_abi`）、[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs)（`stop_and_unload_detaching` 先等模拟线程退出再卸载）与 [`session.rs`](../crates/retrobox-android/src/session.rs)（`retro-reaper` 在工作线程退出后再释放库句柄）闭环修复。
  2. **FreeJ2ME (`java`) `InMemoryDexClassLoader` 类加载**：修复 `freej2me-android.patch` 中 `MIDletLoader` 父加载器未继承 `freej2me-android.dex` 导致 `NoClassDefFoundError: javax.microedition.midlet.MIDlet` 及 `findClass` 与 `dexLoader` 递归栈溢出问题（显式传 `MIDletLoader.class.getClassLoader()` 并加入 `ThreadLocal<Boolean>` 防重入守卫）。
  3. **Vita3K (`psv`) Android 15 字库崩溃**：[`vita3k-libretro-android.patch`](../prototype/scripts/vita3k-libretro-android.patch) 在 `vita3k/overlay/src/font.cpp` 跳过无任一子字表通过 `stbtt_InitFont` 的 CFF2 可变集合字体（如 Android 15 `/system/fonts/NotoSansCJK-Regular.ttc`），消除缺少 `font.pup` 安装 `preinst.pup` 时的 `SIGSEGV`，稳定回落至 `/system/fonts/Roboto-Regular.ttf`。
  4. **PCSX2 (`ps2`) Vulkan/GLES 协商与回退**：在 [`vulkan_frontend/instance.rs`](../crates/retrobox-video/src/vulkan_frontend/instance.rs) 新增 `VK_KHR_push_descriptor` 探测、[`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) 新增 `gles_version_supported`、[`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) 在 Android 拒绝桌面 `OPENGL`/`OPENGL_CORE` 并校验 `RETRO_HW_CONTEXT_OPENGLES_VERSION`（`3.1`），并在 [`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) 按 `Vulkan (push_descriptor) -> OpenGlCompat (GLES >= 3.1) -> Software (SW)` 自动选优，确保在缺扩展的 `RetroBoxA0` 上稳妥回退至软件渲染而非黑屏报错。
- **验证与实测结果（全部在最终代码后复测通过）**：
  - 主机与交叉检查：`RUSTFLAGS="-D warnings" cargo test --offline --locked --workspace --lib --no-fail-fast` 通过 **`460 passed, 0 failed, 13 ignored`**（含 `retrobox-android` 34、`retrobox-app` 64+1i、`retrobox-domain` 33、`retrobox-emulator` 147+2i、`retrobox-library` 45、`retrobox-netplay` 26、`retrobox-platform` 8、`retrobox-save` 10、`retrobox-sync` 22+2i、`retrobox-ui` 0、`retrobox-video` 71+8i）；`RUSTFLAGS="-D warnings" cargo test --offline --locked -p retrobox-app --test ui_tests --no-fail-fast` 通过 **`56 passed, 0 failed, 2 ignored`**；`RUSTFLAGS="-D warnings" cargo ndk -t arm64-v8a --platform 26 check -p retrobox-android --offline --locked` 零告警通过。
  - 构建与仪器测试：[`build-android.sh --offline`](../prototype/scripts/build-android.sh) 构建 `platforms/android/app/build/outputs/apk/debug/app-debug.apk`（`1,017,277,977` 字节），通过 27 枚 ELF `0x4000` 对齐与 ABI 符号核验、无 `libc++_shared.so`、`zipalign -c -P 16 4` 与 133 项资产/DEX 校验；`RetroBoxA0`（`-no-window -gpu host`）安装重测 `am instrument` 通过 **`OK (15 tests)`**（`0.15s`）。
  - **5 个新增平台 AVD（`-gpu host`）与真机小米 15（`38a4fe3d` / `24129PN74C` · Android `17` SDK `37` · `PAGESIZE=4096` · Qualcomm `Adreno (TM) 830` / GLES `3.2 V@0800.75.1` / Vulkan `0800.75.1`）实测**：
    - `RetroBoxA0`（`-no-window -gpu host`）：Wii U《风之杖 HD》（Vulkan `1280×720`、`切屏·GamePad` `854×480`、`30.0 FPS`；于首版 26 核 Debug APK 验证）、Java《斩妖伏魔录3》（`:j2me` `240×320` `~31.1 FPS`）、Flash《拳皇18》（Vulkan `660×485` `~35–40 FPS`）、PS Vita《伊苏 起源》（无 `font.pup` 安装固件、`960×544` Vulkan `~60.0 FPS`）、PS2《旺达与巨象》（`Software (SW)` `512×448` `~60.0 FPS`、`slot=99`）。
    - **小米 15 真机（`38a4fe3d`）全流程推送 ROM/BIOS 后实机验收**：重装当前 `app-debug.apk`（`1,017,277,977 B`）与测试包执行 `am instrument` 通过 **`OK (15 tests)`**（`0.689s`）；已向 `/sdcard/RetroBoxTest/` 及应用私有目录完整写入 5 平台样本与 `pcsx2/bios/`、`vita3k/{firmware,preinst,font}.pup`、`Cemu/keys.txt`（保留机身既有 21 平台游戏与存档），设置页实拍显示 `核心 26/26` / `已打包 ARM64 原生核心（26 核心 · 28 平台）`、库内共 `80` 款游戏；逐一实机冷启与退卡无一崩溃或 `SIGSEGV`：
      - **Java（`FreeJ2ME`，`斩妖伏魔录3.jar`）**：显示内嵌封面、`:j2me` 隔离进程绘制 `240×320`《斩妖伏魔录3》音量确认画面（`30.96–31.26 FPS` / 目标 `30.00`，`0` 音频欠载）、暂停展示「不支持即时档」并完成二级弹窗退出；
      - **Flash（`Ruffle`，`拳皇18_fixed.swf`）**：Adreno 830 Vulkan（`wgpu_core` 稳定提交、`660×485`）升速稳定至 `59.70–60.88 FPS`（实拍 `60.4 FPS`，`0` 欠载），验证延后 `dlclose` / `pthread_key` 安全退卡；
      - **PS Vita（`Vita3K`，`伊苏 起源[PCSH10049][简体中文][Mai][3.65].zip`）**：提取封面、`preinst(pd0)/firmware(vs0)/font(sa0)` 全数 `YES`、Vulkan `960×544` 稳定 `59.40–60.77 FPS`（实拍 `60.8 FPS` 角色开场立绘，`0` 欠载）、`Guest shutdown begin (display_abort=0)` 正常卸载；
      - **Wii U（`Cemu`，风之杖 HD NUS `title.tmd`）**：提取封面、Adreno 830 Vulkan（`AdrenoVK-0 0800.75.1`）生成 `nn_save` 存档并在 `1280×720`（`30.1 FPS`、`measured=29.44–30.10`、`audible=362552`）完成「存档已创建」画面展示及「切屏·电视 ↔ 切屏·GamePad（`854×480`、`30.1 FPS`）」切换与保存退出；
      - **PS2（`PCSX2`，`旺达与巨象.iso` `SCAJ-20146`）**：直接启用 **`VK_KHR_push_descriptor` 硬件 Vulkan**（`Adreno (TM) 830`）与 ARM64 EE/IOP/microVU1 JIT（存在非致命的 `320 MB main / 305 MB code` 距域告警但 JIT 与 fastmem 正常运行），实测 `512×448` 语言菜单与 **`slot=99` 自动存盘/冷启直达恢复**、虚拟 `○`/`×` 触控进入 SCE 片头与**高空飞鹰 3D 场景（`59.8 FPS`、`0` 欠载）**并验证 `保存并退出` 写回。
    - 仍待：`16 KiB` 物理内核页手机实测（`24129PN74C` 为 4096 B 页）与 `--release` 26 核心 APK/AAB 签名出包；PS2/Wii U/Vita 长时热稳及 PS2 320/305 MB 重编译距域可后续按需继续优化。

## 3DS 上下双屏与出厂滤镜

3DS 初始布局为上下双屏，主屏在上，保留布局切换。桌面与 Android 的 28 个平台在没有配置覆盖时均关闭显示滤镜，保留各自的采样方式、画面比例和内部倍率。已保存的全局、平台与游戏设置不变。

macOS 隔离启动《生化危机 启示录》和《死或生 多重维度》，两款首帧均为 400×480。前者另通过五种布局切换测试。Android ARM64 mobile 构建成功。工作区 `cargo test` 通过 551 项、失败 0 项、忽略 98 项，包含遍历全部平台的默认滤镜测试。

## SDR 游戏画面色彩管理与调节

- 将核心输出按 sRGB 处理。macOS 通过 Core Graphics、Windows 通过 WCS 在后台为所在显示器生成 33³ 查找表。窗口移动后重新匹配显示器，原屏配置定期复查。OpenGL 在普通 RGBA 或 IOSurface 纹理呈现前校色，软件回退在有界工作队列处理。显示器补偿只作用于游戏图像，核心、存档、截图及封面数据不写入设备颜色。Android 沿用系统默认 SDR 输出。
- 全局、平台和单游戏范围均可调节饱和度、对比度与伽马。原图对照保留显示器补偿，绕过手动调节。通用锐化默认值改为 20%，3D 增强推荐值改为 25%，已有显式设置保留。
- 本机 Mac 内置 XDR 屏使用与应用相同的 Slint 渲染后端、GL 呈现代码和显示器转换表做色块窗口测试。输入红 (200,80,60)、绿 (80,180,90)、蓝 (70,100,190)、灰 (128,128,128)，窗口采样转回 sRGB 得 (200,80,61)、(80,180,90)、(71,100,190)、(128,128,128)。IOSurface 红块与 RGBA 同值。饱和度为零的红块三个通道均为 105。
- Android ARM64 mobile 构建通过。RetroBoxA0 使用宿主 GPU，临时 Slint 测试应用截图四个色块与输入一致，去饱和后灰阶为 104、152、100、128。Windows WCS 函数已在 x64 和 ARM64 的独立工程通过目标编译检查，未运行 Windows 应用。工作区 `cargo test` 通过 550 项、失败 0 项、忽略 98 项。

## PSP 单声道破音与 macOS Vita3K 纹理写保护复测

- **PSP**。PPSSPP 同一游戏的 600 次调用中，左声道连续采样差超过 50000 的情况稳定出现 17 次。切换延迟选项及 CPU 选项后仍可复现，暂未证实解码器或混音器发生整数回绕。在本地和独立进程取出音频时，仅对突跳超过 40960 且超过另一声道两倍的通道启用短时平滑，128 个采样帧内恢复原信号。可能减弱极强的单侧瞬态。三次复测均为 441408 个立体声采样帧，突跳为 0，左声道最大相邻差从 63618 降至 40734。另一款游戏运行 1200 次有声，突跳为 0。尚未做人工听感验收。
- **PS Vita**。Apple Silicon 上用同一游戏与存档副本测试。原核心的默认双缓冲在 960 帧内记录 145 条 Dynarmic `Unhandled EXC_BAD_ACCESS`，切换页表或关闭映射仍会出现。部分地址落在系统 `_platform_memmove`，Vita3K 的访存处理器可接管，因此日志条数不代表崩溃次数。macOS 构建补丁启用 Vulkan 纹理哈希校验，避免通过写保护识别纹理更新，保留异常报告。相同固件下旧核心对照 960 帧出现 114 条，新核心两轮各 960 帧和连续 3600 帧均为 0，均有音视频输出。纹理校验的额外开销和其他游戏长稳表现仍待验证。
- **Vita 目录保护**。复制 BIOS 目录会带入 `storage_location.txt` 的绝对路径，Vita3K 可能将原目录迁入副本并清理源文件。RetroBox 装载前拒绝外部迁移来源及未完成的迁移日志。仅以系统固件、字体和独立存档副本复测 1440 帧有音视频输出，未覆盖预装应用分区。
- macOS 开发版构建、核心签名校验及补丁应用检查通过。`cargo test` 546 通过、0 失败、98 忽略。以下逐项检查为修复前的基线。

## 非 Flash 核心音频逐项检查

本轮在 macOS Apple Silicon 上分别加载 25 个非 Flash 核心。Genesis Plus GX 分四个平台检查，街机分别检查 FBNeo 和 MAME 2003 Plus。测试使用本机游戏、独立存档和缓存目录，记录 libretro 回调的统计量。各行取一次代表性运行。突跳指同声道相邻 16 位样本差的绝对值超过 50000，仅用于筛查。峰值取双声道最大绝对值。采样帧为左右声道一对，调用数指 `retro_run` 次数。

| 核心 | 平台 | 调用数 | 采样率 Hz | 最大批次（帧） | 峰值 | 突跳次数 | 观察 |
|---|---|---:|---:|---:|---:|---:|---|
| FCEUmm | NES | 600 | 48000 | 799 | 28474 | 0 | 有声，未见同类突跳。 |
| melonDS | NDS | 600 | 32768 | 548 | 14432 | 0 | 有声，未见同类突跳。 |
| Gambatte | GB / GBC | 600 | 32768 | 1077 | 8116 | 0 | 有声，未见同类突跳。 |
| mGBA | GBA | 600 | 65536 | 1100 | 16992 | 0 | 有声，未见同类突跳。 |
| Snes9x | SNES | 600 | 32040 | 824 | 10145 | 0 | 有声，未见同类突跳。 |
| Genesis Plus GX | Mega Drive | 600 | 44100 | 736 | 6397 | 0 | 有声，未见同类突跳。 |
| Genesis Plus GX | SMS | 600 | 44100 | 736 | 10251 | 0 | 有声，未见同类突跳。 |
| Genesis Plus GX | Game Gear | 600 | 44100 | 736 | 3608 | 0 | 有声，未见同类突跳。 |
| Genesis Plus GX | Sega CD | 600 | 44100 | 888 | 11677 | 0 | 有声，未见同类突跳。 |
| Mednafen PCE | PCE | 600 | 44100 | 739 | 21366 | 0 | 有声，未见同类突跳。 |
| FBNeo | 街机 | 600 | 48002.15 | 805 | 11545 | 0 | 有声，未见同类突跳。 |
| MAME 2003 Plus | 街机 | 600 | 48000 | 800 | 10730 | 0 | 有声，未见同类突跳。 |
| PCSX-ReARMed | PS1 | 1020 | 44100 | 6550 | 2 | 0 | 峰值仅 2，另两次为静音。首批 6550 帧，后续供给稳定。 |
| PPSSPP | PSP | 600 | 44100 | 896 | 32767 | 17 | 同一游戏两次均出现 17 次左声道突跳，均在批次内部。 |
| Citra | 3DS | 600 | 32728 | 2560 | 24124 | 0 | 批次在 0 到 2560 帧之间，详见下文回放。 |
| Stella 2014 | Atari 2600 | 600 | 31400 | 524 | 15110 | 0 | 有声，未见同类突跳。 |
| Mednafen WonderSwan | WS | 600 | 44100 | 732 | 32767 | 0 | 174 个通道采样达到或超过绝对值 32767，未见大幅突跳。 |
| Mednafen NGP | NGP | 600 | 44100 | 736 | 6510 | 0 | 有声，未见同类突跳。 |
| Mednafen PC-FX | PC-FX | 600 | 44100 | 738 | 13328 | 0 | 有声，未见同类突跳。 |
| PicoDrive | 32X | 600 | 44100 | 735 | 29099 | 0 | 有声，未见同类突跳。 |
| Mednafen Saturn | Saturn | 600 | 44100 | 760 | 10171 | 0 | 有声，未见同类突跳。 |
| ParaLLEl-DC | Dreamcast | 600 | 44100 | 792 | 5565 | 0 | 有声，未见同类突跳。 |
| Mupen64Plus-Next | N64 | 600 | 44100 | 773 | 21909 | 0 | 开头连续 101 次未提交，后续供给接近标称。 |
| Dolphin | GameCube | 600 | 48000 | 1602 | 1033 | 0 | 有单次空批，后续批次补齐。 |
| PCSX2 | PS2 | 2700 | 48000 | 801 | 0 | — | 两款游戏各采 2700 次，均仅收到静音。 |
| FreeJ2ME | Java | 1200 | 44100 | — | — | — | 未收到 PCM。JAR 的 WAV 播放器使用 Java Sound，需单独听测。 |
| Vita3K | PS Vita | 600 | 48000 | 1600 | 5466 | 0 | 第二款游戏复测有声，启动阶段 80 次空批。 |
| Cemu | Wii U | 600 | 48000 | 1600 | 28303 | 0 | 启动阶段有空批，切到 30 FPS 后末 300 次平均约 1600 帧。 |

- 共用播放路径修复。单机常速丢弃旧画面时，将最近的同采样率音频顺序合并到下一帧，合并后不超过 50 ms。快进、采样率切换和联机不合并。播放欠载时先衰减，再预缓冲并淡入，容量截断时也从上次输出平滑过渡。浮点设备输出将 -32768 映射为 -1。
- Citra 按画面提交结束一轮模拟，DSP 可能一次送出多个音频块。单机采用 80 ms 目标、200 ms 容量及最多 12 ms 的额外等待。将一次实测的 600 个批次长度按 60 Hz 基准回放，模拟 48 kHz 设备消费并逐次应用队列节奏反馈。普通策略因超出容量丢失 18853 个采样帧，Citra 策略丢失 0 个。两组回放均无欠载。这是队列模拟结果，实际设备和游戏速度仍需长测。
- PPSSPP 的本地源码使用 32 位累加和饱和转换。记录到的突跳集中于同一小段，尚不能判定为整数回绕，未修改其原始波形。Vita3K 复测有声时日志仍出现 `EXC_BAD_ACCESS`，本次仅确认音频输出，稳定性待查。
- Android 的 Dreamcast 使用 Flycast。检查本地源码可见 AICA 混音有饱和限制，libretro 分批提交立体声。Android、Windows 和 Linux 本轮未实机验证。短时统计无法排除其他场景的破音。PS1、PS2 和 Java 仍需有效音源验收。
- 本次 `cargo test` 543 通过、0 失败、98 忽略。新增测试覆盖画面丢弃时保留 PCM、七种采样率的欠载与容量截断恢复、Citra 突发供音和快进节奏。

## Flash 音效叠加与低帧率播放修复

- Ruffle 核心改用浮点混音和软限幅，防止响亮音效叠加时 16 位整数回绕。核心按 60 Hz 提交音频，影片仍按自身帧率绘制。前端对 Flash 启用预缓冲，欠载后重新缓冲并淡入。
- macOS 实测自制双路同相 440 Hz 测试 SWF。60 FPS 下采集 120 次回调，左声道相邻采样差值绝对值超过 50000 的次数由 1760 降至 0，最大差值由 63304 降至 3080。8 FPS 和 60 FPS 新核心均在 120 次回调输出 88200 个立体声采样帧（44.1 kHz）。
- 8、23.976、30、60 FPS 四组 SWF 通过 macOS 核心冒烟测试。Ruffle 音频单测 2 项通过，覆盖双采样率及双声道峰值。仓库 `cargo test` 539 通过、0 失败、98 忽略，含模拟卡顿恢复测试。具体游戏听感及其他系统实机待验。

## 桌面游戏库与封面批量移除

桌面「设置 → 游戏库与封面」可分别移除所有游戏和所有封面，确认默认选中取消。清空库记录保留 ROM、存档和已添加目录。清理封面仅删除应用缓存副本，保留源文件，对原有游戏暂停启动补图，手动补全可恢复。

临时库测试 `bulk_removal_preserves_sources_and_survives_reopen` 覆盖写入失败、重新打开索引、阻止延迟回填及恢复补全。Slint 测试 `settings_bulk_removal_requires_explicit_confirmation` 覆盖两项取消、确认和首个目录重扫。

## LAN-E9 编译、索引和磁盘叠加验收

- 在 10 逻辑核 Mac 上以本地 NES 游戏和 FCEUmm 发行核心、两个 release 进程、静音 CPAL 和两个 Slint 验收窗口进行[混合负载测试](./lan-netplay-design-v1.1.md#lan-e9-编译索引和磁盘叠加验收)。编译合成 C 文件，Spotlight 导入合成文本，磁盘同步写入后逐块回读。首轮通配查询未确认索引，舍弃。改为限定内容类型并等待文件集合完整。E8 无窗口基线重跑 12 路也能通过，两轮工作量不同，不能将性能差异全部归因于缓冲调整。
- 修复偶发轻度水位下降直接触发 108 ms 目标的问题。改用 96 ms 过渡，重复或严重下降仍使用 108 ms，按健康供音时长逐级退回 84 ms。验收端批量处理 PCM 摘要，用有限队列匹配同一帧的 CPAL 预计播放与 Slint 渲染完成时刻。下列数值按房主、客机排序。渲染合并与核心取帧丢失分别统计。
- **12 路编译**完成 1852 次，导入 61 批，确认 128 个文件，读写各 1936 MiB。双方各 3600 帧，匹配 3596 / 3598 帧，预计播放 P95 均为 84 ms，渲染 P95 为 10 / 9 ms，绝对音画差 P95 为 83 / 82 ms，渲染间隔 P99 均为 26 ms。无欠载、溢出或核心取帧丢失。
- **20 路编译**完成 2124 次，导入 61 批，确认 128 个文件，读写各 1936 MiB。双方各 3600 帧，匹配 3594 / 3592 帧，预计播放 P95 均为 84 ms，渲染 P95 为 9 / 10 ms，绝对音画差 P95 均为 82 ms，最大渲染间隔 33.347 / 25.169 ms。无欠载、溢出或核心取帧丢失。两轮均确认最终文件集合，未逐批确认索引内容。
- **发行版双窗口回环长测通过**。独立于上述压力测试，两端耗时 1806.802 / 1806.801 秒，各 108600 帧，60.11 FPS，音画摘要相同，核心取帧零丢失，音频无欠载或溢出。两端均收到全部 108600 个播放标记，匹配渲染 108583 / 108577 帧。预计播放、渲染与绝对音画差 P95 分别为 85、10、83 ms，两端相同。渲染间隔 P99 均为 26 ms，最大 58.075 / 66.542 ms。客机最大单帧渲染延迟为 53.174 ms，仍有偶发长帧。
- [发行检查](../prototype/scripts/lan_accept.py)要求双桌面使用 v4、开启渲染，校验播放覆盖率、渲染与音画时序。另以本机私网地址双窗口 900 帧，普通比较通过，`--desktop` 因客机识别出本地房主地址而拒绝。显式要求渲染的回环和混合负载测试也拒绝旧版报告。
- **调度停顿复验通过**。沿用 E8 的隔离核心暂停方式，房主 12 次各 60 ms，双窗口各 1800 帧。无欠载、溢出或核心取帧丢失。预计播放 P95 为 110 / 96 ms，绝对音画差 P95 为 106 / 94 ms。为保证连续性，严重抖动时延迟仍会上升。
- 本轮 `cargo test --locked --offline --workspace --no-fail-fast` 528 通过、0 失败、98 忽略。另跑 FCEUmm 实核 9 通过、0 失败、30 过滤，Python 验收工具 13 通过。覆盖缓冲分级、回调采样偏移、时序环复用、负载不完整与错误报告。
- **待完成**。目前只有一台已授权桌面。需使用两台独立桌面的发行安装包，分别在有线和 Wi-Fi 下互换角色，每轮至少 30 分钟。还需在完整游戏界面实测显示器与扬声器输出，复核偶发长帧与声画差。本轮为静音回调预计播放时间和验收窗口渲染时间，未测得物理端到端延迟。

## LAN-E8 极端负载调度与音画队列延迟

- QUIC 输入、控制消息和模拟执行回执入队后唤醒协调线程。macOS 联机协调和网络线程请求交互调度级别。短停顿后按门控分步追回最多五帧的时间差，音频积压时停止追平。常规缓冲目标保持 84 ms，稳定供音 12 秒后从 108 ms 目标自动回落。详见[调度策略与验收口径](./lan-netplay-design-v1.1.md#lan-e8-极端负载调度与音画队列延迟)。
- **连续调度停顿对照**。Mac 上使用同一款本地 NES 游戏，双进程 release 回环 1800 帧。启动约 4 秒后仅暂停房主的隔离核心子进程，12 次各 60 ms，间隔约 440 ms。E7 房主欠载 4 次，客机 3 次。初版把常规目标降到 76 ms，房主仍欠载 1 次并溢出 61 个采样帧。恢复 84 ms 并限制回填后的追帧，最终版连续两轮均无欠载、溢出或丢帧。两轮最长取帧间隔为 81.056 ms。另有确定性时钟回归覆盖同类停顿。
- **超额 CPU 并发**。10 逻辑核上运行 30 个求和进程。E7 基线也能通过，不能单凭这项测试推断优化幅度。最终版两轮各 3600 帧均通过，双方取帧间隔 P99 为 21 ms，音频排队 P95 为 89 ms，视频排队 P99 为 2 ms。未重现 E7 编译与系统索引重叠的全部条件。
- **发行回环长测通过**。主客分别耗时 1807.070 和 1807.084 秒，均为 108600 帧、60.10 FPS，验证到帧 108599，每端收到和提交 86732015 个立体声采样帧，音画摘要一致，无欠载、溢出或丢帧。取帧间隔 P99 均为 23 ms，最大分别为 82.550 和 94.335 ms。音频排队中位数均为 82 ms，P95 分别为 91 和 98 ms。第 19 至 20 个窗口双方音频排队 P95 均从 110 ms 回到 85 ms。视频排队 P99 均为 2 ms。31 个窗口缓存峰值为 604、604、4，两端主进程峰值 RSS 首尾各增加 16 KiB。
- [验收报告 v3](../prototype/scripts/lan_accept.py)增加音视频队列统计与客机本地接口检查。另用同机私网地址跑 900 帧，普通比较通过，客机识别出房主地址属于本机，`--desktop` 正确拒绝。
- 本轮 `cargo test --locked --offline --workspace --no-fail-fast` 524 通过、0 失败、98 忽略。另跑 FCEUmm 实核 9 通过、0 失败、30 过滤，Python 验收工具测试 9 通过。覆盖唤醒合并、限速追帧与回填、缓冲回落、报告异常和同机误判。
- 待完成项包括两台独立桌面设备的有线、Wi-Fi 各 30 分钟与角色互换，真实安装包、显示和扬声器延迟，以及编译、索引和磁盘压力叠加复验。当前只有一台已授权桌面设备。静音 CPAL 与无界面取帧验证只覆盖软件路径，不能保证任意时长停顿下音频不断。

## LAN-E7 高负载音频与发行长测

- [核心模拟线程](../crates/retrobox-emulator/src/core_process.rs)每次授权执行后直接提交 PCM，视频消费和淘汰不再决定音频入队。挂载时补交队列内的待取帧，旧对局迟到的提交和暂停不影响新局。macOS 联机核心及模拟线程请求交互调度优先级。[音频队列](../crates/retrobox-emulator/src/runtime/audio.rs)预缓冲 64 ms，正常目标 84 ms，恢复时渐入。低于 40 ms 后按需将目标提高到 108 ms，容量从 125 增至 150 ms。暂停清空时恢复常规目标。额外缓冲会增加延迟。
- [验收工具](../prototype/scripts/lan_accept.py)新增有上限的 CPU 压力回环、v2 报告和双桌面检查。每端分别核对 PCM 收到量与提交量、静音前信号，再比较双方音画。长局回环可通过 `--long`，同一报告在 `--desktop` 下因回环地址被拒绝。详见[命令与统计口径](./lan-netplay-design-v1.1.md#lan-e7-高负载音频连续性与发行长测)。
- Mac 10 逻辑核、同一款本地 NES 游戏、发行构建、双进程 QUIC。原版并发 10 个求和进程运行 3600 帧，双方各欠载 1 次。直送版本连续两轮 3600 帧通过，但首次 108600 帧回环在第 13 个窗口各欠载 1 次，最长取帧间隔分别为 90.131 和 89.287 ms。加入按需缓冲，并用 64 ms 和 91 ms 两次供音间隔做确定性回归。
- **最终版 30 分钟同机回环通过**。房主 1806.805 秒，客机 1806.797 秒。双方各 108600 帧、60.11 FPS，取帧间隔 P99 均为 24 ms，最大分别为 74.611 和 74.927 ms。双方均验证到帧 108599，音画摘要一致，每端收到并提交 86732021 个立体声采样帧，无欠载、溢出和丢帧。31 个统计窗口中缓存峰值为 604、604、4，两端主进程累计峰值 RSS 均为 22052864 字节，首尾窗口未增长。未包含核心子进程。两次长测的实际抖动不同，不能仅凭通过结果量化改善幅度。
- **极端负载仍有失败**。最终版的两轮 10 进程压力测试与其他编译和系统索引活动相邻，结束后一分钟负载约 66。第一轮双方各欠载 51 次，房主漏取 3 帧。第二轮房主和客机分别欠载 39、37 次，客机漏取 2 帧。两轮各自的两端 PCM 提交量仍相等，供音连续性未通过。未关闭其他应用或放宽门槛。
- **最终版受控压力复测通过**。同一可执行文件，开始前一分钟负载约 1.88，连续两轮各并发 10 个求和进程、3600 帧。第一轮主客取帧 P99 分别为 27、26 ms，第二轮均为 27 ms，两轮最慢间隔 63.036 ms。每轮双端 PCM 收到量与提交量相等，无欠载、溢出和丢帧。该结果限于此负载组合。
- 本轮 `cargo test --locked --offline --workspace --no-fail-fast` 520 通过、0 失败、98 忽略。另跑桌面 FCEUmm 实核 9 通过、0 失败、30 过滤，包括停止界面取帧时仍提交音频的[客机回归](../crates/retrobox-app/tests/emulator/lan_netplay.rs)。Python 报告及压力参数测试 7 通过。
- 待完成项包括超出 CPU 容量时的调度与连续性、两台独立桌面设备的有线和 Wi-Fi 各 30 分钟、交换主客角色、Windows 发行包、实际显示和听音延迟。当前仅有一台已授权桌面设备。自动回环走静音 CPAL 回调，不能替代实体设备体验验收。

## LAN-E6 实时音画与双桌面验收

- 桌面联机开局预缓冲 48 ms，欠载衰减后重新缓冲，桌面目标 67 ms。HUD 的 AU 按连续欠载事件计数，暂停和重开分别处理。带 PCM 的联机待取帧上限从 3 调到 6。帧门控授权后分步追平短延迟，超过两帧重新计时。未改输入授权和检查点规则。
- 新增[发行验收入口](../crates/retrobox-app/src/lan_accept.rs)和[双端比较工具](../prototype/scripts/lan_accept.py)。记录整局和每 3600 帧取帧间隔、音频回调与欠载、门控等待、缓存峰值、主进程峰值 RSS 和检查点进度。详见[验收命令与门槛](./lan-netplay-design-v1.1.md#lan-e6-实时音画与双桌面验收)。
- 正常负载下，Mac 本机两个 release 进程使用固定 FCEUmm 核心和一款本地 NES 游戏，QUIC 回环 7200 帧。房主 119.761 秒、60.12 FPS，客机 119.747 秒、60.13 FPS。双方取帧间隔 P99 均为 21 ms，最大分别为 29.059 和 34.574 ms。双方各提交 5750192 个立体声采样帧，音画摘要相同，验证到帧 7199，无丢帧、欠载或溢出。两个窗口内双方缓存峰值均为 604、604、4，主进程峰值 RSS 分别为 21757952 和 21872640 字节，第二窗口未增长。短测通过，追加 `--long` 正确拒绝。另跑脚本自动回环 900 帧通过。
- 并发编译压力下的开发构建未通过。调整队列前 7200 帧房主漏取 1 帧，双方各发生 8、7 次欠载。扩容后 3600 帧无丢帧，仍有 33、34 次欠载。再调整追帧时钟后 3600 帧双方均无丢帧，各有 14 次欠载，比较工具拒绝。编译负载未固定，无法量化优化幅度。没有以正常负载结果覆盖压力失败。
- 本轮 `cargo test --locked --offline --workspace --no-fail-fast` 510 通过、0 失败、98 忽略。首次复跑受 Android 预览函数未使用的编译错误阻塞，补充[残缺 RGBA 回退测试](../crates/retrobox-android/src/graphics.rs)后通过。另跑桌面 FCEUmm 实核 9 通过、0 失败、30 过滤。Python 报告回归 4 通过。
- 待完成项包括可复现的 CPU 饱和压力与音频连续性优化、两台独立桌面设备的有线与 Wi-Fi 各 30 分钟、Windows 安装包和真实显示及扬声器延迟。回环采集使用静音 CPAL 回调并绕过 Slint，无法证明实际显示和听感。

## LAN-E5 FCEUmm 跨平台状态与音画

- [统一构建入口](../prototype/scripts/build-fceumm.sh)锁定上游 `e13f3b02101e8e2a73633dd4f86c5a2ee2def8df` 和源码归档 SHA-256。桌面移除 FCEUmm nightly，四端统一 NTSC、32 位像素、HD Pack、char 符号和浮点优化选项。桌面构建需通过固定摘要，完整发行打包校验产物。Mac 实测旧库搭配新记录会被拒绝，重建后通过。未改联机协议或放宽摘要检查。
- [跨平台探针](../prototype/scripts/fceumm-state-probe.c)在 macOS arm64、Linux x86_64（Mac 上的 GCC 14 容器）和 Android arm64 真机均报告 `FCEUmm (SVN)e13f3b0210`。自制卡带预热 60 帧后状态 25,272 字节，SRAM 8,192 字节。初始状态、随后 10 个检查点、采集的画面与音频分别逐字节相同。三端各收到 660 帧视频回调、527,100 个立体声采样帧。另行执行[桌面与手机重建比对](../prototype/scripts/test-fceumm-android.sh)通过。此结论限于新编译核心，旧版即时档兼容性未验收。
- 本地 5 款 NES 游戏分别在 Mac 双进程执行 2 次冷启动，每次 10,020 帧、167 个检查点，逐帧音画比对及关闭中间摘要的对照均通过。另将相同 5 款游戏分别交给 Mac 和隔离的 Linux 容器运行，每款 660 帧。初次临时测试共用输出目录导致文件冲突，结果作废。按平台和样本隔离后，逐款比对初始状态、检查点、SRAM（若有）、采集的画面和音频均相同。游戏与原始输出未入库。
- [实际游戏 QUIC 回归](../crates/retrobox-app/tests/emulator/lan_netplay.rs)选取其中 1 款在 Mac 双进程回环测试。双方逐帧序号连续，画面尺寸、RGBA、采样率与 PCM 一致，画面变化且有非静音输出。3,600 帧耗时 59.878 秒，每端 2,875,095 个立体声采样帧。测试线程取得相邻成对帧的间隔 P99 为 21.122 ms，最大 32.742 ms。双方验证到帧 3599。未测物理显示器和扬声器。
- 本轮 `cargo test --locked --offline --workspace --no-fail-fast` 498 通过、0 失败、98 忽略。另跑桌面 FCEUmm 9 通过、0 失败、30 过滤，实际游戏回环 1 通过、0 失败、38 过滤。详见[回归命令与口径](./lan-netplay-design-v1.1.md#lan-e5-fceumm-发行构建与音画回归)。
- 待完成项包括 Windows 原生编译与探针、完整安装包、两台独立桌面设备的有线及 Wi-Fi 30 分钟对局、音频欠载和呈现延迟检查。容器仅验证跨系统核心输出，未作为第二台桌面主机参与 QUIC 对局。

## Android 横/竖屏锁定 180° 同向自动反转（2026-12-29）

- **锁定横/竖屏下的同向 180° 自动翻转**：
  - [`AndroidManifest.xml`](../platforms/android/app/src/main/AndroidManifest.xml) 默认 `android:screenOrientation` 由 `"landscape"` 更新为 `"sensorLandscape"`，冷启即可按实际握持方向匹配正向或反向横屏。
  - 新增 [`OrientationLockHelper.java`](../platforms/android/app/src/main/java/com/retrobox/OrientationLockHelper.java) 并在 [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 接入 `DisplayManager.DisplayListener` 与 `OrientationEventListener`（仅在竖屏锁定且前台恢复时启用）：锁定横屏（`landscape = true`）调用 `ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE` 自动在 `ROTATION_90` ↔ `ROTATION_270` 间切换；锁定竖屏（`landscape = false`）时针对手机普遍 `config_allowAllRotations=false` 导致 `SCREEN_ORIENTATION_SENSOR_PORTRAIT` 无法翻入倒置竖屏的限制，以 `±35°` 锥角、`180 ms` 驻留去抖与 `350 ms` 冷却在 `SCREEN_ORIENTATION_PORTRAIT` ↔ `SCREEN_ORIENTATION_REVERSE_PORTRAIT` 间自动切换（无方向传感器时回退 `SCREEN_ORIENTATION_SENSOR_PORTRAIT`），且两侧侧倾 `90°`/`270°` 与平放均保持当前横/竖屏状态不变。
  - `DisplayListener.onDisplayChanged` 捕获 180° 翻转（Android 不触发 `onConfigurationChanged`）并清空在途触摸输入、重申沉浸式状态栏、触发 `requestApplyInsets()` 刷新挖孔安全区，同时重估待决方向；[`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint) 同步更新「屏幕方向锁定」中英文说明（实拍确认竖屏窄列完整无省略）。
- **验证结果**：
  - 新增 [`OrientationLockInstrumentedTest.java`](../platforms/android/app/src/androidTest/java/com/retrobox/OrientationLockInstrumentedTest.java)（Manifest `sensorLandscape`、横/竖屏状态机、`180 ms` 去抖、侧倾抗干扰、横转竖重估与平板自然横屏适配、无传感器回退 5 项测试）；`RetroBoxA0`（`-no-window -gpu host`）实测 `am instrument` **`OK (15 tests)`**（`0.189s`），并在系统自动旋转关闭（`accelerometer_rotation=0`）与开启（`1`）下实测主界/游玩横屏 `ROTATION_90 ↔ ROTATION_270` 与竖屏 `ROTATION_0 ↔ ROTATION_180` 自动反转（侧倾均不切换横竖状态）及倒置冷启恢复。
  - `RUSTFLAGS="-D warnings" cargo ndk -t arm64-v8a --platform 26 check -p retrobox-android --offline --locked` 零告警通过；`cargo test --offline --locked --workspace --lib --no-fail-fast` **`447 passed, 0 failed, 13 ignored`**；[`build-android.sh --offline`](../prototype/scripts/build-android.sh) 构建 `app-debug.apk`（`835,702,703 B`）通过 `zipalign` 与 105 项校验。

## Android 小米 15 真机全量 21 核心实测与阶段 2/3 闭环签收（2026-12-28）

- **真机实测暴露并闭环修复的 6 项硬件/系统缺陷**：
  1. **阶段 2/3 电池与即时档平台白名单及 512 MiB 上限**：[`battery.rs`](../crates/retrobox-sync/src/sync/battery.rs) 补齐 `pcfx`/`segacd`/`32x`/`saturn`/`dreamcast`/`gc`/`3ds` 至 `supports_battery_platform`；[`saves.rs`](../crates/retrobox-android/src/saves.rs) 改用非 panic 的 `validate_key` 校验并将状态大小上限由 `128 MiB` 扩至 `512 MiB`（适配 Dolphin 状态分配）。
  2. **高分屏顶栏徽标与 3D 触控按钮避让**：[`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint) 在 `520 dpi`（`2670×1200`）按 `max(116px, self.preferred-width)` 展宽 `"RETROBOX"` 徽标解决截字；[`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 与 [`input.rs`](../crates/retrobox-android/src/input.rs) 将 Layout 5/6（PS1/GC/3DS）`[摇杆/十字]` 切换胶囊固定至 `x: 2.16 * unit..=3.34 * unit`，避免遮挡中央游戏视口。
  3. **GameCube (`Dolphin`) Adreno 830 Vulkan 出帧与防崩修复**：在 [`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) 对 `Android`/`HarmonyOs` 强制禁用 `dolphin_gpu_texture_decoding`，消除 `Vulkan::StateTracker::UpdateComputeDescriptorSet` → `vkUpdateDescriptorSets` 的 Adreno 计算管线空指针 `SIGSEGV`（`Scogger.dol`/`Wiicross.dol`）；同时在 [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java)（`SurfaceTexture(false) -> Surface -> ANativeWindow`）、[`vulkan_platform/android.rs`](../crates/retrobox-video/src/vulkan_platform/android.rs)、[`vulkan_frontend/negotiation.rs`](../crates/retrobox-video/src/vulkan_frontend/negotiation.rs) 与 [`session.rs`](../crates/retrobox-android/src/session.rs) 补齐 Android 离屏协商窗口桥，解决 Adreno 830 缺乏 `VK_EXT_headless_surface` 导致 Dolphin 跳过交换链建立而 `frames=0` 黑屏的问题（《塞尔达传说：风之杖》实机稳定 `59.5–61.0 FPS`）。
  4. **可变长/延迟就绪状态存读盘适配**：[`progress.rs`](../crates/retrobox-android/src/progress.rs) 与 [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) 移除对变长重型核心状态的初始长度相等断言、将检查点/恢复超时放宽至 `5s`，在 `unserialize_state` 前如核心尚未就绪则预跑 1 帧并跳过 `gc`/`3ds` 初始探针预存，打通 Dolphin/Citra 冷启动 `slot-99` 自动续档。
  5. **Citra (`3DS`) 存档版本号退化为 `UNKNOWN` 修复**：[`build-cores-android.sh`](../prototype/scripts/build-cores-android.sh) `build_citra()` 原在剔除 `.git` 构建时未写入 `GIT-COMMIT`/`GIT-TAG`，令 CMake `GenerateBuildInfo.cmake` 生成 `"UNKNOWN"` 并写出 `0000...` 校验头，导致每次 `LoadStateBuffer` 均拒载。现写入 40 位提交 SHA `ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3` 并重建 `source-bundle.tgz`，清除旧不兼容存档后《死或生：多重维度》实机保存 `8.8 MiB` `slot-99` 并在下次冷启动无缝恢复至 `56.1 FPS`。
- **小米 15（`38a4fe3d` / `24129PN74C`，Android 17 SDK 37，Adreno 830）真实 ROM 全 21 核心 + 阶段 2/3 实测记录**：
  - **全部 21 枚 ARM64 原生核心均有 >= 2 款真实 ROM 实测跑通**（来源 `/Volumes/bit2t/oldgame/` 与真机测试集，全核心截屏与 `RustStdoutStderr` 日志确认出帧与退回，如实记录 ROM 集差异）：`FCEUmm`（最终幻想1 `59.62` / 真侍魂 `50.14 PAL`）、`Gambatte`（仙剑奇侠传 `59.82` / 沙滩排球 `59.85`）、`mGBA`（双截龙A `59.92` / 绿宝石 `60.03`）、`Snes9x`（FF6 `60.32` / DQ3 `59.77`）、`Genesis Plus GX`（MD 七龙珠 `59.89` & 三国演义 `60.26`；CD BADAPPLE `59.94` & BlackjackCD `50.09`；SMS AstroForce `59.88` & SilverValley `59.82`；GG DangerousDemolition `59.99` & Swabby `59.91`）、`PicoDrive`（32X 240pSuite `60.52` & Anarch32X `59.91`）、`Beetle Saturn`（光明力量3剧本1 `59.92` & 剧本3 `60.05`）、`Beetle PC-FX`（blox `59.69` & anarch_cd `59.39`）、`Beetle PCE`（TurboMaria `60.21` & FumoBinning `60.31`）、`Stella 2014`（Anguna2600 `59.89` & FlappyTheDuck `59.45`）、`Beetle WonderSwan`（bug_witch `60.53` & wondercell `60.52`）、`Beetle NeoPop`（KOF R-1 `59.95` & 卡片战士 `59.98`）、`FBNeo`（dino `59.86` & sf2 `59.83`）、`MAME 2003-Plus`（设置切至 `MAME 2003+` 后实测 `dkong` `59.9 FPS` & `tmnt2` `59.45–60.98 FPS`；`1942`/`1943`/`outrun` 与 `tws96`/`xeno` 因 MAME 0.78 与 FBNeo 文件名/NeoGeo BIOS 命名差异报 `readroms failed`）、`Mupen64Plus-Next`（塞尔达时光之笛 `60.8` & 生化危机2 `60.3`）、`PCSX ReARMed`（生化3 `60.10` & MagicCastle `60.32`）、`PPSSPP`（战神斯巴达 `59.94` & 奥特格斗0 `60.1`）、`melonDS`（幻影沙漏 `59.98` + `slot-99` 续档 & 炸弹人1 `60.3` & 洛克人EXE5 `60.06`）、`Flycast` Vulkan（啾啾火箭隊 `60.02 FPS` & 姆沙皮的巧克力记录汉化版 `60.00–60.09 FPS` / `audible=70858`；破茧先锋 CDI 出帧 9.5 秒后触发 ROM 自身 SH4 异常）、`Dolphin` Vulkan（风之杖 `59.5–61.0 FPS` 含 `slot-99` 续档 & Scogger `50.2` & Wiicross `50.0`）、`Citra` Vulkan（死或生多重维度 `56.1–56.5 FPS` 含 `8.8M slot-99` 冷启恢复 & 生化危机启示录 `59.61 FPS`）。
  - **阶段 2 浮层与跨设备 Wi-Fi 真实联机**：`tmnt2` 局中实测开启并抓图核验 `CoreOptionsOverlay`（中文化选项/分类/搜索）与 `GfxOverlay`（CRT 着色器实时预览与 `ENT 应用`），设置页核验 `MobileInputOverlay`（`uinput-xiaomi P1 · ID 4` / 震动 / 体感 / 死区）；完成 **`Mac Host (192.168.1.4)` ↔ `小米 15 Guest (192.168.1.3)`** 同局域网 Wi-Fi QUIC 联机实测（`240pee-bnrom.nes` SHA-256 `41371e93` / `FCEUmm@(SVN)e13f3b0210`，二维码建房与 `rbnp1:` 邀请码入房，`300/300` 帧 `verified: 299`、`duration_ms: 4994`、`dropped: 0`、`underruns: 0`、`max_stall_ms: 0`、`frame_gap_us: [17000, 20000, 23000, 40757]`，手机 HUD 实拍 `60.6 FPS · LAN P2 · Ep1 · D=3 · 校验 #179 / 执行 #209 · AU=2`；另实测手机存在第三方 VPN `tun0` (`com.ninjaclient`, `Uids: {0-99999}`, `0.0.0.0/0 -> tun0`) 时，未绕过 VPN 的入站 UDP 探测在手机宿主端口 `52513` 会被内核计入 `drops` 导致外部客机直连手机房主超时，关闭/绕过 VPN 或以手机作客机可正常打通）。
- **最终代码定版后检验汇总**：
  - `RUSTFLAGS="-D warnings" cargo test --offline --locked --workspace --lib --no-fail-fast`：**`442 passed, 0 failed, 13 ignored`**（11 个 crate 全部通过：`android` 32、`app` 61+1i、`domain` 33、`emulator` 139+2i、`library` 44、`netplay` 26、`platform` 8、`save` 9、`sync` 21+2i、`ui` 0、`video` 69+8i；已修复 [`coordinator_wake_retains_early_notification_and_coalesces`](../crates/retrobox-netplay/src/lib.rs#L46-L73) 测试中 `mpsc::Receiver::recv()` 消费 `thread::unpark` 令牌导致的超时竞态）；
  - `RUSTFLAGS="-D warnings" cargo test --offline --locked -p retrobox-app --test ui_tests`：**`53 passed, 0 failed, 2 ignored`**；
  - [`build-android.sh --offline`](../prototype/scripts/build-android.sh) 构建 `platforms/android/app/build/outputs/apk/debug/app-debug.apk`（`835,702,703 B`，105 项校验无误），小米 15 重装运行 `am instrument` 通过 **`OK (10 tests)`**（`0.643s`）。

## Android 阶段 2/3 进度对齐：21 核心 / 23 平台扩展（DC·GC·3DS）与全 UI 局域网联机（2026-12-28）

- **全 21 ARM64 核心 / 23 平台与阶段 2 体验对齐（已入代码、`RetroBoxA0 -gpu host` 模拟器实测通过，小米 15 真机待最终签收）**：
  - 扩展 [`platforms.rs`](../crates/retrobox-android/src/platforms.rs)、[`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint)（`21/21` 核心 / `23` 平台；补全 `Dreamcast · Flycast`、`GameCube · Dolphin`、`3DS · Citra` 与 `· GPL-3.0 · 23 平台 · 21 核心` 关于副标题）、[`mobile_dialogs.slint`](../crates/retrobox-android/src/mobile_dialogs.slint) 与 [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint)（23 平台芯片条），覆盖阶段 2 经典平台（`Sega CD`、`32X` `PicoDrive`、`Saturn` `Beetle Saturn`、`PC-FX` `Beetle PC-FX`、街机 `MAME 2003-Plus` 双核切换 `arcade_core_for_mode`）及P1–P4 多手柄映射/死区/PlayStation ×↔○ 互换/震动与体感开关（[`input.rs`](../crates/retrobox-android/src/input.rs) `phase2c_multi_gamepad_per_core_remap_deadzone_and_motion_work`、`frame_processor_bypasses_when_unfiltered_and_renders_shaders`）。
  - 阶段 3A 新增构建并校验 `libflycast_libretro.so`（Dreamcast `flyinghead/flycast` `b515623c6a`）、`libdolphin_libretro.so`（GameCube `libretro/dolphin` `d53ba41be2` + 随包 `assets/dolphin-emu/Sys/{totaldb.dsy,codehandler.bin}`）与 `libcitra_libretro.so`（Nintendo 3DS `libretro/citra` `ffd1281b76`，含 9 项补丁与 Android `-llog` / `strerror_r` / headless `vk_platform.cpp` 修复）；[`validators.rs`](../crates/retrobox-domain/src/platform/validators.rs) 补充 `.gdi`/`.cdi`（`looks_like_gdi_descriptor`），[`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 新增 `Layout 6`（`ConsoleNintendo3D`：`L` / `Z|ZL` / `摇杆↔十字` / `ZR` / `R` + Switch 键位，3DS 复用顶栏 `cycle-screen-mode` 与多点触控笔）。
- **Android 全 UI 局域网双人联机（阶段 3B/3C）**：
  - 新增 [`netplay_lobby.rs`](../crates/retrobox-android/src/netplay_lobby.rs)（`libc::getifaddrs` 仅枚举私网/环回接口 + `_retrobox._udp.local.` mDNS 发布与发现）、[`netplay_worker.rs`](../crates/retrobox-android/src/netplay_worker.rs)（纯 Rust QR、进程内单线程 `AndroidInProcessWorker`，使用 `LanIsolationConfig::create_under` 在 `<app_root>/lan-tmp/` 独占隔离沙盒而不触碰无权限的 `/data/local/tmp`，接通 FBNeo Neo Geo `kNetGame` / MAME PGM `0xc00006` 日历 / MD 状态摘要校验）与 [`netplay.rs`](../crates/retrobox-android/src/netplay.rs)（3 线程有界池 `BgPool`、SAF 客机单文件选片回退、系统剪贴板与 [`MainActivity.saveTrace`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) MediaStore `Downloads` 导出），[`AndroidManifest.xml`](../platforms/android/app/src/main/AndroidManifest.xml) 补充 `ACCESS_WIFI_STATE` / `CHANGE_WIFI_MULTICAST_STATE`。
  - [`NetplayRoomOverlay`](../crates/retrobox-ui/ui/pages/netplay_room_overlay.slint) 与 [`NetplayHudOverlay`](../crates/retrobox-ui/ui/pages/netplay_hud_overlay.slint) 增加安全区边距、触控拖动平移与 `room-card.narrow`（`self.width < 660px` 纵向叠放），挂载到 [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 顶栏 `LAN` 按钮、详情「LAN Netplay」及 [`StartupWindow`](../crates/retrobox-android/src/android.rs)（与单机运行严格互斥）。
  - 本机 AVD 实测另暴露并闭环 5 项界面与输入缺陷：[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 横屏 `header-right-w` 改绑 `right-tools.width` 消除 `[联机]` 按钮后右侧与 `[收藏]` 碰撞；[`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 修复关于页副标题截断；[`NetplayRoomOverlay`](../crates/retrobox-ui/ui/pages/netplay_room_overlay.slint) 窄屏两行顶栏防止 `[关闭]` 裁出、补齐 `inv-input.preedit-text == ""` 防 IME preedit 与占位串重叠、`ended` 状态卡改用 `max(112px, status-box.preferred-height + 20px)` 自适应高度防「返回重填」溢出（同步给 [`CoreOptionsOverlay`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint) 补齐 `filter-input.preedit-text == ""`）；[`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) + [`events.rs`](../crates/retrobox-android/src/events.rs) 新增 `nativeTextKey` 修复 `takeInputQueue(null)` 吞掉外接键盘与 `adb input` 文本/退格/回车的缺陷。
- **`RetroBoxA0` 本地模拟器实测（`-no-window -gpu host` · Android 15 API 35 · `1080×2160`）与最终定版验证**：
  - **真机环境探针与多核心实测（`RetroBoxA0`，上一版与本轮构建）**：全 **21/21** 枚内置 ARM64 `.so`（含 `libflycast_libretro.so`、`libdolphin_libretro.so`、`libcitra_libretro.so`）通过 Bionic `dlopen(RTLD_NOW)` + `retro_api_version` + `retro_get_system_info` + `retro_init` + `retro_deinit` ABI 探针；通过应用 SAF `DocumentsUI` 导入 7 款自制/测试 ROM 与 8 枚 BIOS（`library=10`、`必需 7/11`），逐一实玩 NES（`FCEUmm` `60.16 FPS`）、GB（`Gambatte` `59.72 FPS`）、MD（`Genesis Plus GX` `59.88 FPS`）、PCE（`Beetle PCE` `59.99 FPS`）、SNES（`Snes9x` `60.02 FPS`）与 GBA（`mGBA` `59.83 FPS`）共 6 个核心，全数 `0` 音频欠载并抓图核验阶段 2 `CoreOptionsOverlay`、`GfxOverlay` 着色器与 `MobileInputOverlay` 四手柄重映射；完成 Android 房主 `127.0.0.1` 公开安全拦截与 `wlan0` (`10.0.2.16`) 纯 Rust 二维码建房及 `Mac Desktop Host (127.0.0.1)` ↔ `RetroBoxA0 APK Guest (10.0.2.2)` Path B 直连实时 QUIC 对战（`super-tilt-bro.nes` SHA-256 `ed0369a6` 自动匹配、SAS `366734` 核验、RTT `p50 10.7 ms`、`300/300` 帧 `verified: 359`、`failed: null`、`error: null`，HUD 实拍 `60.1 FPS · LAN P2 · Ep1 · D=3 · 校验 #299 / 执行 #304 · AU=1`；因本机 Mac `en0 192.168.1.4` 存在系统防火墙传入弹窗限制，跨端联机通过 QEMU 官方回环 `10.0.2.2 -> 127.0.0.1` 验证）。
  - **最终定版代码后校验**：`RUSTFLAGS="-D warnings" cargo test --offline --locked --workspace --lib --no-fail-fast` **`432 通过、0 失败、13 忽略`**（`retrobox-android` 31、`retrobox-app` 60+1、`retrobox-domain` 33、`retrobox-emulator` 132+2、`retrobox-library` 44、`retrobox-netplay` 25、`retrobox-platform` 8、`retrobox-save` 9、`retrobox-sync` 21+2、`retrobox-ui` 0、`retrobox-video` 69+8）；`RUSTFLAGS="-D warnings" cargo test --offline --locked -p retrobox-app --test ui_tests` **`53 通过、0 失败、2 忽略`**；`RUSTFLAGS="-D warnings" cargo ndk -t arm64-v8a --platform 26 check -p retrobox-android --offline --locked`（附 `ANDROID_JAR`）零告警通过；[`build-android.sh --offline`](../prototype/scripts/build-android.sh) 构建最终 Debug APK（`platforms/android/app/build/outputs/apk/debug/app-debug.apk`，`809,085,568 B`）通过 `zipalign -c -P 16 4` 与 105 项 `verify_archive`；`RetroBoxA0`（`-gpu host`）重装最终 APK 运行 `am instrument` 通过 **`OK (10 tests)`**（`0.143s`）、冷启 `185 ms` 并清理全部临时测试媒体与探针文件。
  - **待完成**：`--release` APK/AAB 打包与 16 KiB 真机验证（`24129PN74C` 为 4096 B 页）、Android 开启全量 VPN (`tun0`) 时宿主机局域网入站旁路提示与 `MobileSettings` 少数长值微调（`< MAME 2... >` 省略与 `wlan0` 步进图标回退）。

## Android PSP 效能/音频重塑与顶部居中性能监控（2026-12-28）

- **异步核心音频丢样本、自动存盘卡顿与 `[profile.mobile]` 优化闭环**：
  - 排查小米 15 真机实测 PSP《战神：斯巴达之魂》定位到 4 项根因：（1）[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) `run_local_frame()` 在每帧进入 `retro_run()` 前调用 `state.audio_samples.clear()`，清除了 PPSSPP GLES 后台 `EmuThread` 在 `SimThread` 休眠期间提交的 95–99% 音频帧（导致 `submitted` 停滞、`underruns` 每 10 秒飙升 ~44 万并触发 DRC `-1.2ms` 加速模拟至 `64.5 FPS`）；（2）[`Cargo.toml`](../Cargo.toml) `[profile.mobile]` 仅优化了核心 crate，导致 `retrobox-android` / `slint` / `femtovg` / `cpal` / `oboe` 以 `opt-level = 0` 运行（`android_main` 58.6% + `Thread-6` 62.0% CPU 满载丢帧）；（3）[`session.rs`](../crates/retrobox-android/src/session.rs) 每 15 秒触发一次 `AUTO_SLOT`（40 MB 状态强制暂停 `EmuThread` 并 `fsync` 校验）；（4）PPSSPP 默认 `ppsspp_audio_latency=low`（`hwBlockSize=16`）与 Android 队列 `max_cap = rate/8`（125ms） headroom 过窄引发频繁通道欠载与溢流。
  - 修复方案：在 [`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs)、[`mod.rs`](../crates/retrobox-emulator/src/libretro/mod.rs)、[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) 与 [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) 移除每帧前清空，改以 2 秒上限有界队列保序承接异步核心线程音频、仅在暂停恢复/读档/卸卡时清零；在 [`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) 默认将 `ppsspp_audio_latency` 设为 `"medium"`（不覆盖用户手动配置）；在 [`audio.rs`](../crates/retrobox-emulator/src/runtime/audio.rs) 为 Android 本地非联机播放提供 `rate/4`（250ms）队列上限；在 [`platforms.rs`](../crates/retrobox-android/src/platforms.rs) 与 [`session.rs`](../crates/retrobox-android/src/session.rs) 对重型 3D/光盘核心（`psp`/`nds`/`ps1` 等）将后台周期自动存盘降频为 `60s`（暂停、切屏与退出仍即时落盘）；将 [`Cargo.toml`](../Cargo.toml) `[profile.mobile]` 与 `[profile.mobile.package."*"]` 统一调为 `opt-level = 2`（保留 `debug = 0` 与符号裁剪）。
- **顶部居中单行 PC 风格性能监控胶囊**：[`android.rs`](../crates/retrobox-android/src/android.rs)、[`platforms.rs`](../crates/retrobox-android/src/platforms.rs)、[`catalog.rs`](../crates/retrobox-android/src/catalog.rs) 与 [`session.rs`](../crates/retrobox-android/src/session.rs) 移除左上角截断的静态 Hz 状态胶囊，改在顶部中央（横屏 `top-edge + 4px`、竖屏位于右上控制条下方 `top-edge + 46px` 并同步调整 `view-y` 防止与 `[切屏]/[↻]/[暂停]` 互遮）渲染仿桌面端 `PerfHud` `compact` 风格的 `24px` 玻璃态单行胶囊（状态圆点 `#34D399`/`#FBBF24`/`#FB7185` + `1Hz` 实时测量 `FPS` + 平台徽章 + 实时分辨率 + 倍速标签），同时不再占用 `LibraryShell` `status` 提示通道。
- **最终代码定版后实测验证**：
  - `cargo test --locked --offline -p retrobox-android -p retrobox-domain -p retrobox-video -p retrobox-emulator -p retrobox-platform -p retrobox-sync --lib --no-fail-fast`：**`281 通过、0 失败、12 忽略`**（`retrobox-android` 21、`retrobox-domain` 33、`retrobox-emulator` 129+2、`retrobox-platform` 8、`retrobox-sync` 21+2、`retrobox-video` 69+8）；`cargo test --locked --offline -p retrobox-app --test ui_tests --no-fail-fast`：**`53 通过、0 失败、2 忽略`**；`RUSTFLAGS="-D warnings" cargo check --locked --offline -p retrobox-app -p retrobox-ui` 零告警通过。
  - [`build-android.sh --offline`](../prototype/scripts/build-android.sh) 构建 Debug APK（`332,746,657 B`）通过 15 ELF `0x4000` 对齐与 69 项资产核验；小米 15（`38a4fe3d` / `24129PN74C`）重装运行 `am instrument` **`OK (10 tests)`**（`0.604s`）；实机复测《战神：斯巴达之魂》（`50s` 运行至 3D 船舱实机与标题界面）：`android_main` CPU 由 `58.6%` 降至 `25.9%`、`Thread-6` 由 `62.0%` 降至 `3.4%`，UI 呈帧率与模拟完全 `1:1`（`t=20..40` `+1200 frames / +1200 ui`，`t=40..50` `+600 / +600`），实时帧率稳定 `59.7–60.2 FPS`，`t=20..50` 共 30 秒内音频仅出现 `93` 帧轻微欠载、`0` 新增溢流（可听比例 `~99.99%`），并完成顶部居中单行胶囊横竖屏截屏与「保存并退出」闭环验证。

## Android 桌面端级全栈 UI 重塑与系统状态栏隐藏（2026-12-28）

- **全应用沉浸式隐藏系统自带状态栏**：[`styles.xml`](../platforms/android/app/src/main/res/values/styles.xml) 新增 `android:windowFullscreen=true`，[`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 新增 `applyImmersiveStatusBar()`（`LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES`、`WindowInsetsController.hide(statusBars())` + `BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE`，并在 `onCreate`/`onResume`/`onWindowFocusChanged`/`onConfigurationChanged`/`setLandscapeLocked` 持续重申），同时将 [`StartupWindow`](../crates/retrobox-android/src/android.rs) 与 [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 顶边距收紧至横屏 `max(14px, safe-area-insets.top)`、竖屏 `max(18px, safe-area-insets.top)`，既保留异形挖孔安全区又彻底消除顶部时钟/电量/5G 系统栏对主界面与游玩视野的占用。
- **主界面、游戏库、详情与设置对齐桌面端（[`docs/screenshots/*.png`](./screenshots/home.png)）**：
  - [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 与 [`catalog.rs`](../crates/retrobox-android/src/catalog.rs)（新增 `platform_art_color` 平台色兜底与 `PlatformStat` 实数统计 `sync_platform_cards`）：复刻桌面版渐变封面虚化大背景与顶栏（`retrobox-icon.svg`、`RETROBOX`、居中白底高亮三页签胶囊、右侧移动端锁定旋转切换 + 搜索 + PC 风格云同步状态胶囊 + 导入 + 设置，横屏居中胶囊在 `header-left-w`/`header-right-w` 之间钳位永不碰撞）；首页改为与桌面一致的固定视口 `Rectangle`（**彻底禁止上下滚动**，在横屏 `821×369` 与竖屏 `369×821` 均完整容纳可横滑「最近游玩」放大轮播卡 + 剧场标题/双 CTA + 带真实数量可横滑「按平台进入」卡片），游戏库采用桌面同款深色 40px 单条平台胶囊 + 右侧「排序 · N」药丸及可折叠搜寻条；详情抽屉重塑为桌面风格 Sticky 顶栏、方图自适应信息卡、白底主启动钮、`< 手动槽位 0N ●/○ >` 矢量箭头步进器与底部 2×2 工具格。
  - [`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint)：对齐桌面 `SettingsPage` 渐变背景、顶部 `← 设置 RETROBOX` 与右上「关于与说明」胶囊、白底左侧青色高亮条导航栏（修复 `常规与操控` 图标名 `"gear"` 缺失问题）、5 大移动端适配分类与 `核心 14/14` + `BIOS 已接入` 状态徽章（窄屏收窄徽章尺寸防与标题碰撞）。
  - [`StartupWindow`](../crates/retrobox-android/src/android.rs) 游玩浮层、共享 [`CoreOptionsOverlay`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint) 与核心非 UTF-8 断管卡退修复：暂停抽屉 `menu == 1` 显示实际游戏名、`PillButton` 栅格并紧缩行高至横屏全可见（保留 `Flickable` 与 `menuState` `11/14` 仪器测试契约），`menu == 2` 采用琥珀描边居中确认弹窗（白底保存退出 / 深红「强制退出（不保存）」 / 取消），`menu == 5` 直接复用共享桌面 [`CoreOptionsOverlay`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint)（补充 `mouse-drag-pan-enabled: true` 打通双端触控滑屏）；同步升级 [`GameCard`](../crates/retrobox-ui/ui/components/game_card.slint) `touch-controls` 布局（星标与 `•••` 移至左上角、底栏双行左起完整展示书名）。针对小米 15 实测《仙剑奇侠传 (简) (Hitek).gbc》无法退出永远显示「正在处理…」问题，定位到 `Gambatte` 打印带非 UTF-8 字节的内部卡带名触发 `android-activity` 日志管道 `InvalidData` 断管，使 `println!` 崩溃并令 `retro-session` 静默死亡从而锁死退出状态；现于 [`log_shim.c`](../crates/retrobox-emulator/src/log_shim.c) 增加就地 UTF-8 清洗、[`android.rs`](../crates/retrobox-android/src/android.rs) 在 `android_main` 屏蔽 `SIGPIPE` 并以 UTF-8 容错管道接管 `stdout/stderr` 至 `logcat`（保留 `RustStdoutStderr` 标签），同时在 [`session.rs`](../crates/retrobox-android/src/session.rs) 与 [`android.rs`](../crates/retrobox-android/src/android.rs) 补充 `catch_unwind`、`SessionExitGuard`、`session_alive` 检查与 2.8s 强制退出看门狗彻底杜绝退出卡死。
- **最终代码定版后实测验证**：
  - `RUSTFLAGS="-D warnings" cargo test --locked --offline -p retrobox-android -p retrobox-domain -p retrobox-video -p retrobox-emulator -p retrobox-platform -p retrobox-sync --lib --no-fail-fast`：**`279 通过、0 失败、12 忽略`**（`retrobox-android` 20、`retrobox-domain` 33、`retrobox-emulator` 128+2、`retrobox-platform` 8、`retrobox-sync` 21+2、`retrobox-video` 69+8）；`RUSTFLAGS="-D warnings" cargo check --locked --offline -p retrobox-app -p retrobox-ui` 零告警通过（上一轮未改 UI 前 `retrobox-app --test ui_tests` `53 通过、0 失败、2 忽略`）。
  - [`build-android.sh --offline`](../prototype/scripts/build-android.sh) 构建 Debug APK（`381,659,185 B`）通过 15 枚 ELF `0x4000` 对齐与 69 项资产核验；小米 15（`38a4fe3d` / `24129PN74C`）重装运行 `am instrument` 通过 **`OK (10 tests)`**（`0.657s`），并全流程实机复测《仙剑奇侠传 (简) (Hitek).gbc》（`[Gambatte] Got internal game name: BOKUJOU GB2A37J?.`、`59.7 Hz` 正常出帧、`32768 B` SRAM 与 `slot-99` 存读往返及 `已退出游戏，进度已保存` 退出闭环）与全部主界面/设置/PSP/核心选项截屏验证。

## Android 小米 15 真机实测反馈 6 项修复与体验加固（2026-12-28）

- **默认锁定横屏与顶栏锁定切换（#1）**：[`AndroidManifest.xml`](../platforms/android/app/src/main/AndroidManifest.xml) 默认 `android:screenOrientation="landscape"` 并补充 `smallestScreenSize`；[`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 新增 `setLandscapeLocked(boolean)` 调用 `SCREEN_ORIENTATION_LANDSCAPE` / `SCREEN_ORIENTATION_PORTRAIT`（不受陀螺仪传感器翻转干扰）；[`icon.slint`](../crates/retrobox-ui/ui/components/icon.slint)、[`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint)、[`android.rs`](../crates/retrobox-android/src/android.rs) 与 [`library.rs`](../crates/retrobox-android/src/library.rs) 持久化 `MobilePrefs::landscape`（默认 `true`）并在主界/游玩顶栏右上角提供 `"rotate"` 切换图标与方向提示。
- **SAF 实时进度浮层、增量入库与 1 MiB 传输加速（#2）**：解除 `busy` 对设置/搜索/旋转切换的锁死，在 [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint) 新增悬浮进度条与红色「取消」按钮；[`catalog.rs`](../crates/retrobox-android/src/catalog.rs) 将 SAF 复制缓冲扩至 `1 MiB`、启动扫库清理残留 `.fbneo-*` 目录并按导入完成进度实时触发 `push_game_if_missing` 单条增行刷回，无需重启即可立即显示已入库游戏与封面。
- **强制退出链路（#3）**：[`progress.rs`](../crates/retrobox-android/src/progress.rs)、[`session.rs`](../crates/retrobox-android/src/session.rs) 与 [`android.rs`](../crates/retrobox-android/src/android.rs) 新增 `Command::ForceExit` 与 `menu == 2` 红色「强制退出（不保存）」（`save-action(4, 0)` 绕过 `saving` 阻塞），并在 `!played` 退出及存档失败提示中接入即时撤离并准确区分「已强制退出游戏」与「已退出游戏，进度已保存」。
- **矢量方向键/PS/N64 图标替换与全页面触摸滚动（#4/#5）**：排查确认小米澎湃 `MiSansVF.ttf` 缺失 `◀`/`▶`（`U+25C0/U+25B6`），在 [`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 将十字键、`△□○×` 与 N64 C-Pad 方向全量改为 Slint 矢量 `Path`；修复 Material `ListView`/`ScrollView` 硬编码 `mouse-drag-pan-enabled: false` 与 `mobile_settings.slint` / `library_shell.slint` 单向 `content-x`/`content-y` 绑定锁死问题，全站启用 `mouse-drag-pan-enabled: true` 并改用 `changed track-*` 命令式定位；在 [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint) 与 [`android.rs`](../crates/retrobox-android/src/android.rs) 对齐桌面端 17 芯片可横向滚动平台筛选条。
- **PSP 实机入库与真机发现的隐藏性能/渲染缺陷闭环（#6）**：向 `/sdcard/RetroBoxTest/games/psp/` 推送并经手机 UI SAF 实机扫描入库 `奥特格斗进化0 本体.iso`（`485,916,672 B`）与 `2410 - 战神-斯巴达之魂 [繁] [官方中文版] [SONY].iso`（`1,709,441,024 B`）两款 PSP ISO（均自动提取 `165,888 B` 内嵌 `ICON0.PNG` 封面）；定位并修复 Adreno 830 上 GL 帧未钳位透明通道导致画面严重发暗问题（[`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) 新增 `read_opaque_pixels*` 钳位 `A = 0xFF` 且保持桌面 `gl_corner_mask` 不变，[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) 全 GL 核心切换调用），并在 [`Cargo.toml`](../Cargo.toml)、[`save.rs`](../crates/retrobox-domain/src/save.rs)（`hash_file` `1 MiB` 缓冲）与 [`session.rs`](../crates/retrobox-android/src/session.rs)（`> 64 MiB` 应用私有光盘副本跳过开局重复复算 SHA-256）将《战神：斯巴达之魂》启动等待由 `~83s` 缩短至 **`0.20s`**。
- **最终代码后实测验证**：
  - `RUSTFLAGS="-D warnings" cargo test --locked --offline -p retrobox-android -p retrobox-domain -p retrobox-video -p retrobox-emulator -p retrobox-platform -p retrobox-sync --lib --no-fail-fast`：**`276 通过、0 失败、12 忽略`**（`retrobox-android` 20、`retrobox-domain` 33、`retrobox-emulator` 125+2、`retrobox-platform` 8、`retrobox-sync` 21+2、`retrobox-video` 69+8）；另 `cargo test --locked --offline -p retrobox-app --lib gl_corner_mask` **`4 通过、0 失败`**，`cargo check -p retrobox-app -p retrobox-ui` 与 `cargo ndk -t arm64-v8a --platform 26 check` 零告警通过。
  - [`build-android.sh --offline`](../prototype/scripts/build-android.sh) 构建 Debug APK（`332,746,495 B`）通过 15 ELF `0x4000` 对齐与 67 项资产核验；小米 15（`38a4fe3d` / `24129PN74C`）`am instrument` 通过 **`OK (10 tests)`**（`0.645s`），并抓图复验默认锁定横屏、锁定竖屏、SAF 悬浮进度条、扫库中打开设置、17 平台横向滚动/网格与详情/暂停滚动、`PSP • 2` 实时增量封面、矢量 `▲▼◀▶`/`△□○×` 与《战神：斯巴达之魂》60 FPS 满亮度出帧。

## LAN-E4 双机实核、弱网、慢盘与异常断连

本轮用 Mac 房主和 Android arm64 实体手机客机，通过同一局域网 Wi-Fi 直连 QUIC。临时无界面探针使用项目的 LiveMatchRunner、帧门控和自制 BatterySram2p，单独加载 FCEUmm，USB 只负责部署、传递一次性邀请和收集统计。双端按 60 帧预热、6 帧输入延迟、每 60 帧检查核心序列化状态与 SRAM，不限速。探针使用相同测试指纹，直接验证初始摘要保护，不代表发行应用已开放跨系统入房。

| 专项 | 本次结果 |
|---|---|
| 核心差异 | 工作区 Mac 与 Android 核心预热后分别输出 13,758 和 25,272 字节，未开始执行。修复后复测，两端提示初始状态或存档不一致，不再误报缺少第 0 帧轨迹。Mac 临时使用 Android 同源版本 `e13f3b02101e8e2a73633dd4f86c5a2ee2def8df` 构建，双方均输出 25,272 字节且初始摘要一致。未替换发行核心。 |
| 双机长局基线 | 本轮改动前启动的同源实核双端均验证到第 100019 帧，共 1,667 个检查点，无失步。门控等待 P50 / P99 和约每 10 秒采样的会话提交、门控提交、输入样本峰值分别为房主 3.843 / 33.364 ms，缓存峰值 607 / 607 / 7，客机 3.414 / 32.693 ms，缓存峰值 607 / 607 / 7。等待从上一执行回执到下一帧获准执行，包含调度开销。 |
| 弱网与完全断流 | 修复后用仅转发该测试房间的 UDP 中继，随机种子 42，双向每包延迟 8–24 ms、目标丢包率 2%。60 秒内丢弃 192 / 9,968 包，等待 P99 为房主 93.918 ms、客机 98.805 ms。停止转发约 10 秒后双方结束，最后一致帧均为 2459。原端口重建后均验证到 239。 |
| 慢盘注入 | 在测试构建的轨迹写入线程打开文件前延迟 7 秒，两端在阻塞期间到达暂停屏障 246。暂停 15 秒后改为 4 帧延迟，验证到 719 后同房重开。新局再次延迟 7 秒，双方验证到 10019。 |
| 房主进程异常退出 | 强制终止本轮测试房主，客机最后验证帧 2099，约 10 秒后报告房主链路超时。原端口重建后双方验证到 599。 |

[修复与回归](./lan-netplay-design-v1.1.md#lan-e4-双机实核与故障处理)覆盖检查点分别计时、保留断线与失步原因、后台有界轨迹写入、开局摘要错误及导出提示。默认 `cargo test --locked --offline --workspace --no-fail-fast` 497 通过、0 失败、97 忽略。单独运行 `retrobox-netplay` 46 通过、0 失败、1 忽略，桌面 FCEUmm 9 通过、0 失败、29 过滤。另跑模拟 Worker 的 10 万帧回环 QUIC 失步重开 1 通过，耗时 140.67 秒，双端轨迹逐字节一致。以上分开统计。完整性单测曾因高速生成输入填满队列失败，测试端分批等待写入后连续 50 次通过，另测阻塞时拒绝残缺轨迹。

LAN-E5 已补充三端核心状态与音画比对。待完成项包括双桌面端有线及 Wi-Fi 30 分钟实时音画、音频欠载与内存曲线、真实慢盘及大型介质、其余核心。手机探针无 Android 应用界面，弱网和慢盘使用故障注入，不能据此放行完整跨平台联机。

## LAN-E3 长局缓存、轨迹与邀请一致性

- [会话和帧门控](../crates/retrobox-netplay/src/session.rs)保留最近 600 帧与待执行提交。采样随执行回执释放，过期输入无法重新进入队列。[10 万帧内存网络回归](../crates/retrobox-netplay/tests/lan_b_gate.rs)逐个确认检查点，最终双端输入链与独立计算一致。
- [本机 QUIC 长测](../crates/retrobox-netplay/tests/lan_c_live.rs)使用两个模拟 Worker，在第 100019 帧注入失步，重开后在第 59 帧再次注入。两次均逐字节比对双方文件，分别包含 100020 帧和 60 帧。单次耗时 153.04 秒。每 10 ms 轮询，主客机各自的会话、门控、样本缓存观测峰值依次为 602、602、4 条。最长一次快照读取 193.625 微秒，测试进程最大常驻内存 18,333,696 字节，含双端及轨迹解码。该数据仅为本次回环测试记录。
- [轨迹](../crates/retrobox-netplay/src/timeline.rs)按执行回执分块写临时文件，在快照锁外截取到故障帧。另测延迟变更后逐帧核对、缺帧拒绝、重复刷新和旧码拒绝。桌面邀请码、二维码、倒计时与房主已处理的指令序号同步。详见[设计](./lan-netplay-design-v1.1.md#lan-e3-长局缓存诊断轨迹与邀请确认)。
- 本次 `cargo test --locked --offline --workspace --no-fail-fast` 492 通过、0 失败、97 忽略。单跑 `retrobox-netplay` 41 通过、0 失败、1 忽略，另行执行该长测 1 通过。桌面 `lan_netplay fceumm -- --ignored --skip 100k` 9 通过、0 失败、29 过滤。各组分开统计。
- NES 双机专项见 LAN-E4。持续记录需要每帧 40 字节临时空间，失步时完整导出仍需与局长成比例的内存。

## LAN-E2 关键消息、核心准备期限与异常退出

- [传输层](../crates/retrobox-netplay/src/transport.rs)区分队满与关闭，关键消息在协调线程保序等待，持续拥塞则断开。正常运行帧先入队再放行。UI 采样与音频统计各保留最新值，离房指令独立于普通队列。容量 1 的测试覆盖 Input、Commit、Digest、PauseAt、Resume 和持续拥塞时两端关闭。
- [实时协调器](../crates/retrobox-netplay/src/live.rs)将创建、预热、初始摘要移到有并发上限的后台任务。准备期限覆盖等待对端，默认 60 秒。取消后拒收迟到任务，桌面只在正式开局后发布句柄。隔离目录独占创建，避免同名重建互删。详见[设计](./lan-netplay-design-v1.1.md#lan-e2-关键消息准备期限与异常退出)。
- [本机 QUIC 注入](../crates/retrobox-netplay/tests/lan_c_live.rs)覆盖创建失败、预热错误、加载和预热无响应、等待对端超时、准备中离房、核心丢失及随后重新开局。另以 [FCEUmm 和 Slint](../crates/retrobox-app/tests/emulator/lan_netplay.rs)验证房主退出后客机在手动离房前解除挂载并保留原因，检查个人存档和同步目录未变化、隔离目录无残留。
- 本次 `cargo test --locked --offline --workspace --no-fail-fast` 485 通过、0 失败、96 忽略。单独复跑 `retrobox-netplay` 三次，每次 35 通过、0 失败、0 忽略。`cargo test --offline --locked -p retrobox-app --test lan_netplay fceumm -- --ignored --skip 100k` 9 通过、0 失败、29 过滤。各组分开统计。
- 长局缓存和重开轨迹见 LAN-E3，双机弱网与慢盘注入见 LAN-E4。超时能结束会话，阻塞中的系统调用仍需返回后才能完成后台清理。

## Android 桌面核心能力追平 · 阶段 1（2026-12-28）

- **多碟光盘与 PS1 `.zip`（M1）**：
  - [`validators.rs`](../crates/retrobox-domain/src/platform/validators.rs) 新增 `looks_like_m3u_playlist` 并将 `.m3u` 纳入 `valid_psx_rom`/`valid_disc_rom`；[`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) 与 [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) 修复 `extract_zip_disc` 缓存路径在 Android 上回退至 `<system_dir>/cache/zip-disc` 并优先按 `.m3u` 解析多碟清单；[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) 与 [`progress.rs`](../crates/retrobox-android/src/progress.rs) 新增 `DiscStatus`/`SetDiscIndex` 与 `Command::CycleDisc`。
  - [`platforms.rs`](../crates/retrobox-android/src/platforms.rs) 开放 `ps1` `cue` 扩展名；[`library.rs`](../crates/retrobox-android/src/library.rs) 新增 `parse_cue_referenced_files`、`parse_m3u_entries`、`import_disc_set`（流式 SHA-256 与 2 GiB 总上限，按 `<root>/ps1/<hash>/disc/` 组织多轨及 `.m3u` 合集）、PS1 `.zip` 嗅探改判 `ps1`，并在 `launch_rom_path()` 为 FBNeo 硬链接 `neogeo.zip`/`neogeo.7z`。
- **SAF 文件夹批量扫库、背景封面补全与 BIOS 导入（M2）**：
  - [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 新增 `pickTree` / `listTreeFiles` / `openTreeDocument` 与 MediaStore PNG `saveScreenshot`；[`catalog.rs`](../crates/retrobox-android/src/catalog.rs) 新增 `ImportFolder`（`.m3u` → `.cue` → 单文件三阶段流式导入，自动识别跳过 BIOS 并使用 JNI `with_local_frame` 防溢出）、`ImportBios`（按 `PLATFORM_BIOS` / `is_bios_file` 校验大小后落盘至私有系统目录）、首次扫描 `seed_freebios_once` 与 `COVER_QUEUE` 单协调线程背景封面回填（先提 PSP/NDS 内嵌封面 `extract_embedded_cover`，开 `cover_auto` 时再经 `MetadataQueue` 自动抓取 `libretro-thumbnails` 并单行增量 `set_row_data` 刷回 UI）；[`library.rs`](../crates/retrobox-android/src/library.rs) 将偏好升级为 `MobilePrefs`（`mobile-prefs-v2.json`，自动迁移旧 `ui-v1` 并持久化 `cover_auto`/`volume`/`muted`）。
- **启动前云存档预检、密钥轮换续传与运行时调控 / 核心选项（M3/M4）**：
  - [`cloud.rs`](../crates/retrobox-android/src/cloud.rs) 新增 `prelaunch_sync`（`SYNC-006`，在后台工作线程借助 `probe.meta` 缓存避开重复核心探测）、`sync_state == 3`（密钥轮换待续传）提示与 `"rotate"`/`"rejoin"`/`"all"`（整库同步）；[`mobile_dialogs.slint`](../crates/retrobox-android/src/mobile_dialogs.slint) 新增 `"import-mode"`、`"bios-mode"`、`"prelaunch-conflict"`（含「跳过同步，仅本地启动」）；[`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint) 与 [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint) 新增封面开关、手动补全、目录/单文件导入与交互式 BIOS 导入入口。
  - [`session.rs`](../crates/retrobox-android/src/session.rs) 与 [`android.rs`](../crates/retrobox-android/src/android.rs) 落地零拷贝 `Arc` 最近帧截图 `capture_screenshot`（MediaStore `Pictures/RetroBox`）与 `capture_cover`、`fast_forward`（1×/2×/4×）、实时音量步进/静音、多碟 `切换光盘 · 第 X/Y 张` 暂停按钮及 **`menu == 5` 核心选项弹窗**（对接 `core_option_entries`/`options_zh`、全部/画面/音频/输入/系统分类、实时搜索、步进编辑与恢复默认）；同时将 `shell` 与游玩浮层统一纳入 `keys := FocusScope` 并为小米澎湃 OS（HyperOS `MiSansTCVF` 回退导致简体字缺字问题）按系统字库自适应设置 `default-font-family`（`MiSans VF` / `Noto Sans CJK SC`）。
- **主机与小米 15（`38a4fe3d` / `24129PN74C`）实机阶段验收**：
  - `RUSTFLAGS="-D warnings" cargo test --locked --offline -p retrobox-android -p retrobox-domain -p retrobox-emulator -p retrobox-sync --lib --no-fail-fast` 全通过：**`199 通过、0 失败、4 忽略`**（`retrobox-android` 20 通过、`retrobox-domain` 33 通过、`retrobox-emulator` 125 通过 + 2 忽略、`retrobox-sync` 21 通过 + 2 忽略）；`cargo ndk -t arm64-v8a --platform 26 check --locked --offline -p retrobox-android -p retrobox-platform` 零告警通过。
  - [`build-android.sh --offline`](../prototype/scripts/build-android.sh) 构建 Debug APK（`380,487,887 B`）及测试包并通过 `zipalign -c -P 16 4`、15 ELF `0x4000` 对齐与 67 项许可资产核验；在物理机小米 15（`38a4fe3d`，`24129PN74C`，Android SDK `37`，`arm64-v8a`，`PAGESIZE=4096`）实测安装运行 `am instrument` 通过 **`OK (10 tests)`**（`0.662s`，`landscapeP1`/`isolatedProcess` 按 `@Assume` 条件跳过），冷启动 `185ms` 且实机截图验证全部简体汉字渲染完整清晰。
  - 已向真机推送全套测试 BIOS（`/sdcard/RetroBoxTest/bios/` 含 `scph5500/5501/5502.bin`、`bios7/9.bin`、`firmware.bin`、`syscard3.pce`、`disksys.rom`、`neogeo.zip`）与多平台真实游戏样本（`/sdcard/RetroBoxTest/games/` 含 `fc`、`gb`、`gbc`、`gba`、`sfc`、`md`、`pce`、`ngp`、`n64`、`nds`、`arcade`、`ps1` ZIP 与 `ps1-cue` 解压目录、`psp` ISO）。
  - 待完成：真机手工实玩全流程验收（批量目录导入、自动封面、BIOS 导入、`.cue`/`.zip` 开局、核心选项、2×/4× 快进与 MediaStore 截图）、真实 HTTPS 双机 WebDAV 轮换/启动预检实测、`--release` 模式重新打包、`16 KiB` 内核页真机实测（`24129PN74C` 为 4096 B 页）与后续阶段 2–4（多手柄 P1–P4、震动/体感、金手指/着色器/成就、平板分栏与 Android TV）。

## Android 经典扩容批次（SNES·MD/SMS/GG·Arcade·PS1·NDS，14 核心 / 16 平台，2026-12-28）

- **NDK r30 经典扩容 5 核心构建、`freebios` 资产与合规流水线**：
  - 扩展 [`prototype/scripts/build-cores-android.sh`](../prototype/scripts/build-cores-android.sh)、[`platforms/android/app/build.gradle`](../platforms/android/app/build.gradle) 与 [`build-android.sh`](../prototype/scripts/build-android.sh)，在既有 9 核心基础上新增 5 个固定提交 ARM64 Libretro 核心（全部启用 `c++_static` 与 `-Wl,-z,max-page-size=16384`，Bundle/APK 合计 **14 核心 / 16 大平台 / 15 枚 ELF**）：**Snes9x**（`snes`，`libretro/snes9x` `af870e0e46`，非商业开源）、**Genesis Plus GX**（`megadrive` / `sms` / `gg`，`libretro/Genesis-Plus-GX` `5d0164bc3f`，非商业开源）、**FBNeo**（`arcade`，`libretro/FBNeo` `a559778bdc`，非商业开源，应用 `fbneo-neomahjong-dip-offset.patch`、去除 Bionic 无效 `-lpthread`、关闭 `ENABLE_RECOMPILER_FRAMEWORK=0` 并将 `tms57002.cpp` 降为 `-O1` 规避 LLVM 21 `-O3` 编译卡顿）、**PCSX ReARMed**（`ps1`，`libretro/pcsx_rearmed` `e18c574694`，GPL-3.0，ARM64 Dynarec + NEON GPU + HLE BIOS）与 **melonDS**（`nds`，`libretro/melonds` `e67278ed38`，GPL-3.0，修复 `src/dolphin/CommonFuncs.cpp` `__BIONIC__` `strerror_r` 检查）。
  - 同步将洁净开源 BSD-2-Clause [`platforms/macos/freebios/`](../platforms/macos/freebios/README.txt)（`bios7.bin`、`bios9.bin` 与 `README.txt`）打入包内 `assets/freebios/` 与 `assets/licenses/freebios-README.txt`，并在 [`build-android.sh`](../prototype/scripts/build-android.sh) 将全量校验扩展为 15 枚 ELF（`AArch64` + `0x4000` LOAD + ABI 符号）、67 项许可/资产条目与 14 核心 `.so.dbg` / mapping 符号校核。
- **16 平台注册、`arcade` 原始 `setname` 启动隔离、`ConsolePS1` 与 NDS 双屏触控笔**：
  - 扩展 [`platforms.rs`](../crates/retrobox-android/src/platforms.rs)（16 平台注册与 `PadLayout::ConsolePS1 = 5`，`psp | ps1 | nds | arcade` 复用 `2 GiB` 流式导入上限，`.cue`/`.pbp` 保持隔离不与 `ps1` 冲突）、[`library.rs`](../crates/retrobox-android/src/library.rs)（>= 4096 B 校验、拒绝 `.nds` 内嵌压缩伪装与 `GDDD` CHD、为 `arcade` 持久化原始 `setname` 元数据并通过 `launch_rom_path()` 在 `.fbneo-*` 目录硬链接 `<setname>.<ext>` 及同目录兄弟归档解决 FBNeo `BurnDrvGetIndexByName("game")` 失配，重命名后仍可保留驱动名）、[`battery.rs`](../crates/retrobox-sync/src/sync/battery.rs)（覆盖全部 16 平台 `BATTERY_SLOT = 101`）与 [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java)（新增 `copyFreebiosAssets` 由 `retro-session` 后台线程释放至系统目录）。
  - [`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint)、[`input.rs`](../crates/retrobox-android/src/input.rs)、[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs)、[`android.rs`](../crates/retrobox-android/src/android.rs)、[`events.rs`](../crates/retrobox-android/src/events.rs) 与 [`session.rs`](../crates/retrobox-android/src/session.rs) 落地 `ConsolePS1`（`L1`/`L2`/`摇杆↔十字`/`R2`/`R1` 顶条 + PlayStation `△□○×` 菱形，按摇杆模式实时切换端口 0 设备 `261` DualShock / `1` 标准手柄）、NDS 顶栏 `切屏·上下/主屏/副屏/左右/大副` 五档轮换与独立多点触控笔 `stylus_finger`（`map_viewport_pointer` 映射到 `-32767..=32767`，与虚拟按键并发不抢占），同步补全 [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 16 平台首页筛选胶囊、空库欢迎卡排版与 [`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 14 核心完整说明（消除文本截断/中字折断）。
- **验证闭环（`RetroBoxA0` `-gpu host`、Release APK/AAB 与最终 Cargo 验证）**：
  - `RetroBoxA0`（`-gpu host`）通过系统 SAF 真实导入并逐一验证 7 项新增平台合成 ROM 的 60 Hz 出帧、控制布局、退出保存与日志状态：`arcade`（`FBNeo`, `dotrikun.zip`, `256x192`, `60.00 Hz`, `Driver successfully started`）、`gg`（`Genesis Plus GX`, `160x144`, `59.9 Hz`）、`megadrive`（`Genesis Plus GX`, `256x192`, `59.9 Hz`）、`sms`（`Genesis Plus GX`, `256x192`, `59.9 Hz`）、`snes`（`Snes9x`, `256x224`, `measured=60.38 target=60.10`, `frames=121 ui=119`）、`ps1`（`PCSX ReARMed`, `256x240`, `60.0 Hz`, `131,072 B` SRAM 提交与 `ConsolePS1` DualShock 布局）、`nds`（`melonDS`, `256x384`, `measured=59.90 target=59.90`, 五档 `切屏` 切换、`freebios` 装载及 ARM7 `EXTKEYIN` 触屏响应：`金 -> 品红 -> 金`）；复建 APK 后重测标准仪器测试 `OK (10 tests)`（`0.153s`）。
  - 临时测试证书签名构建 `--release --offline` 一次通过全检（Release APK `303,557,581 B`、Release AAB `252,629,402 B`、`native-debug-symbols.zip` `66,017,116 B`，全部 15 枚 ELF、67 项许可资产与 20 项 AAB 调试符号检查 `0` 错误），并在 `RetroBoxA0` 完成 `com.retrobox` 冷启动（`119ms`、`non-debuggable`、`allowBackup=false`）及设置/空库截图验收。
  - 文档与脚本语法校验通过；`RUSTFLAGS="-D warnings" cargo ndk -t arm64-v8a --platform 26 check --locked --offline -p retrobox-android -p retrobox-platform -p retrobox-emulator -p retrobox-sync` 零告警通过，`cargo check --locked --offline -p retrobox-emulator` 零告警通过，6 crate 单元测试 `--lib` 实跑 **`148 通过、0 失败、10 忽略`**（`retrobox-android` 19 通过、`retrobox-domain` 32 通过、`retrobox-platform` 8 通过、`retrobox-sync` 21 通过 + 2 忽略、`retrobox-ui` 0 项、`retrobox-video` 68 通过 + 8 忽略；保留工作区已有桌面 LAN 联机并行 WIP，不混入提交）。真机多芯片长稳热功耗、16 KiB 真机实测、真实商业多碟光盘/街机父集游戏样本及正式发布证书签名仍待后续真机验收。

## LAN-E1 桌面联机开局与重开跨流乱序修复（2026-12-28）

- 修复前，初始两条 `Commit` 都早于 `Prepare` 到达时，客机会话丢失第 0、1 帧，门控仍能执行，导致第 59 帧输入链失配。现由[房主、客机和门控](../crates/retrobox-netplay/src/session.rs)按当局延迟统一预填，提前提交校验、同值重复幂等、冲突或缺失输入终止。客机在新局清空轨迹，按执行回执记录。详见[联机设计](./lan-netplay-design-v1.1.md#lan-e1-首局与同房重开)。
- [内存网络回归](../crates/retrobox-netplay/tests/lan_b_gate.rs)修复前在首局两帧提前时失败，修复后覆盖延迟 0 和 2、提前 0/1/2 帧、余下帧在 Start 后到达，同房两局均通过第 59 和 119 帧核对。[本机 QUIC 测试](../crates/retrobox-netplay/tests/lan_c_live.rs)覆盖暂停恢复后重开、故意注入失步和两端轨迹前 120 帧比对。
- 本次 `cargo test --locked --offline --workspace --no-fail-fast` 480 通过、0 失败、95 忽略。单独复跑 `retrobox-netplay` 31 通过、0 失败、0 忽略。另跑 `cargo test --locked --offline -p retrobox-app --test lan_netplay fceumm -- --ignored --skip 100k` 8 通过、0 失败、29 过滤。专项与全量分开统计。
- 队满处理与准备超时见上方 LAN-E2。双实体机弱网与长局见 LAN-E4。本次乱序由内存网络确定性注入，本机实核测试未强制网络乱序。

## 桌面街机父集、BIOS 和 CHD（2026-12-28）

- 桌面大厅按[驱动依赖表](../crates/retrobox-emulator/src/core_process/arcade-deps.tsv)在后台解析附加归档与磁盘。固定构建 FBNeo b59dfea、MAME 2003-Plus 457f5c7 分别导出 6,842 和 3,564 个有依赖记录的驱动，其中分别有 33 和 80 个带磁盘声明。统计仅反映元数据覆盖范围，未逐游戏验收。两次从本地核心导出的索引一致。文件布局见[联机设计](./lan-netplay-design-v1.1.md#街机父集bios-与-chd2026-12-28)。
- 主客机比对规范文件名与原始内容组成的附加文件摘要，开局和重开重新校验。无磁盘的独立集优先直接加载。大 CHD 流式复制到独立会话目录，未复用个人差分文件。macOS 的 MAME 7z 转 ZIP 改用快速压缩，单文件输出上限调至 512 MiB。
- macOS arm64 本机实核检测通过 FBNeo 的 mpatrolut、bonzeadv、megablst、volfied 和 MAME 的 kov、orlegend、kovplus。mpatrolut + mpatrol、bonzeadv + cchip、kov + pgm 另通过本机双端 Slint + QUIC 房主和客机流程，含开局、重开、退出。其余只验证加载与双方指纹。
- CHD 已验证双核心隔离复制、缺盘拒绝、父集磁盘和多盘查找、内容变化检测。MAME 实核日志显示打开 primrag2.chd 并创建或打开差分文件。现有 primrag2 归档缺 at28c16，FBNeo 和 MAME 均未能开局。待完成项包括完整 CHD 样本的双端开局和长局、双实体设备与跨系统验证。
- 冷启动对照曾在 kov 第 240 帧检出差异。MAME 的 PGM 联机日历改为随模拟帧推进，版本计入选项摘要。修复后 kov、orlegend、kovplus、mpatrolut、bonzeadv 各两次冷启动，每次 600 帧，每组 11 个状态与 SRAM 检查点一致。已复跑三组依赖大厅测试。两个核心均已实测在 primrag2 预检时提示缺少 at28c16。
- 最终 `RUSTFLAGS="-D warnings" cargo test --offline --locked --workspace --no-fail-fast` 477 通过、0 失败、95 忽略。新增冷启动测试和时钟修复前另跑 `lan_netplay -- --ignored --skip 100k` 25 通过、0 失败、11 过滤。

## 桌面街机联机开放检测（2026-12-28）

- 24 个已验证游戏集沿用原配置。其他原名 ZIP / 7z 可由隔离进程尝试加载，详情见[联机设计](./lan-netplay-design-v1.1.md#街机归档自动检测2026-12-28)。房主可在建房前改用另一核心。客机按房主实际核心、游戏集名、归档和 BIOS 匹配。继续要求双方构建、帧率、机台选项和初始状态一致。
- macOS arm64 在 22 个名单外游戏集上做装载与双方兼容指纹检查。20 个通过，其中 FBNeo 直接加载 1944、contra、1942、aburner2、altbeast、arkanoid、asuka、asteroid、outrun、armwar、bublbobl、mk、mk3、umk3、wwfmania、gaunt2、twinqix，携带 Neo Geo BIOS 加载 mslug3、kof99，astrof 自动改用 MAME。tapper 和 schasrcv 的本地归档在两个核心上均未通过。
- 另用 MAME 强制探测 11 个归档。1944、aburner2、arkanoid、asuka、asteroid、armwar、bublbobl 通过。contra、1942、altbeast、outrun 的当前归档在 MAME 报读取失败，改用 FBNeo 可加载。
- 本机双端 Slint + QUIC 和双座位独立输入实测覆盖 1944（FBNeo 59.630 Hz、MAME 59.633 Hz）及 mslug3（FBNeo 59.180 Hz），含切换至 MAME、自动匹配、重开和退出。其余名单外游戏仅作装载和匹配检查。待完成项包括名单外游戏长局、双实体设备、跨系统组合、需要额外父集或 CHD 的归档及特殊控制器。
- 本次 `RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 470 通过、0 失败、93 忽略。另跑 `lan_netplay -- --ignored --skip 100k` 实核回归，24 通过、0 失败、11 过滤。

## 桌面 Neo Geo 与 MAME 局域网联机（2026-12-28）

- 大厅按原始街机游戏集名自动路由。新增 FBNeo b59dfea 的 6 个 Neo Geo 游戏集，以及 MAME 2003-Plus 457f5c7 的 11 个游戏集。所有新增样本均验证了两个端口在第 568 帧的输入差异。具体名单、帧率及限制见[联机设计](./lan-netplay-design-v1.1.md)。
- Neo Geo 在隔离进程内提前启用核心联机时钟，消除跨冷启动时钟差异。独立检查同目录 BIOS 归档摘要，不一致可在房内重选。macOS 可将 MAME 的 7z 在隔离目录内临时转为 ZIP，原文件不变。已通过 mslug、snowbros 本机 Slint + QUIC 主客机流程。
- 本次 `RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 469 通过、0 失败、89 忽略。提供本地街机归档后另跑 `lan_netplay -- --ignored --skip 100k` 20 通过、0 失败、11 过滤。
- 本机 macOS arm64 双进程长测覆盖 mslug、mslug2、kof97、snowbros、ssriders、gunbird。每组 3 次冷启动，每次 100,000 帧、1,667 个检查点，共 180 万帧未检出失步。mslug 和 snowbros 另通过关闭中途摘要的对照。MAME 长测使用 ZIP，7z 另跑临时转换和实核短测。
- 待完成项包括双物理设备网络长局、跨系统组合、更多游戏集以及 MAME 部分内存映射状态未写入快照的完整性验证。仅开放双人锁步，不开放快照恢复、回滚及 3P / 4P。

## Android 3D 硬件渲染核心接入（N64 · PSP，2026-12-28）

- **Android OpenGL ES 3.0 / Vulkan 硬件渲染前端与核心生命周期适配**：
  - 新增 [`gl_frontend/android.rs`](../crates/retrobox-video/src/gl_frontend/android.rs)（动态加载 `libEGL.so` 与 `libGLESv3.so`/`libGLESv2.so` 创建 `1x1` PBuffer/Surfaceless ES3/ES2 上下文与共享上下文支持；`restore_current` 在保存态 `dpy` 为空时主动 `eglMakeCurrent(..., EGL_NO_SURFACE, EGL_NO_CONTEXT)` 解绑，避免工作线程切换触发 `EGL_BAD_ACCESS`）并在 [`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) 接入 `gl_compat_supported()`。
  - 新增 [`vulkan_platform/android.rs`](../crates/retrobox-video/src/vulkan_platform/android.rs) 探测 `libvulkan.so` 并接入 `create_headless_surface_for`（[`vulkan_frontend/negotiation.rs`](../crates/retrobox-video/src/vulkan_frontend/negotiation.rs)）。
  - 在 [`libretro/env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) 将移动宿主 `preferred_gl_compat_context` 收敛为 `RETRO_HW_CONTEXT_OPENGLES3`；在 [`libretro/core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) 补充 `start_hw_render()` 完成后释放当前线程 GL 绑定以供 `SimThread` 接管，并在 `unload_rom_impl()` 中保留核心 `retro_unload_game`/`retro_deinit` 期间的 GL 上下文顺序后置 `teardown_hw_frontend()`，消除 `Mupen64Plus-Next` 与 `PPSSPP` 退出清理时的空指针解引用。
- **NDK 30 固定提交双 3D 核心构建、补丁与合规包**：
  - 更新 [`prototype/scripts/build-cores-android.sh`](../prototype/scripts/build-cores-android.sh) 与 [`build-android.sh`](../prototype/scripts/build-android.sh) 新增 **Mupen64Plus-Next**（`n64`，`libretro/mupen64plus-libretro-nx` `8623e490a8`，GPL-2.0，GLES3 + aarch64 dynarec + ParaLLEl-RDP，`5.8M` `.so`）与 **PPSSPP**（`psp`，`libretro/ppsspp` `7b4ddb426b`，GPL-2.0-or-later，NDK `android-26` + CMake，`11M` `.so` + `assets/PPSSPP/assets`）。
  - 排查并修复 PPSSPP Android targetSdk 35 四项上游构建/运行阻塞：(1) 在 `libretro/libretro.cpp` 实现 `SYSPROP_SYSTEMVERSION`（返回 `android_get_device_api_level()`）并在 `Common/MemArenaAndroid.cpp` 优先调用 `ASharedMemory_create`，避免 API 29+ SELinux 拦截 `/dev/ashmem` 导致 `__KernelThreadingInit` 段错误；(2) 初始化 `g_Config.bIgnoreBadMemAccess = true` 并在 `KernelExportModuleFuncs` 跳过空 `libent` 查询，修复模块加载期误触发 `Core_EnableStepping` 退出；(3) 修复 `EmuThreadStop()` 在 `PAUSED` 等状态下提前返回导致退出或二次重开崩溃；(4) 新增 `EnsurePspInitedForState()` 与仅已暂停线程恢复逻辑，打通 `SimThread` 首帧前恢复自动存档时的 `gpu` 空指针保护。
  - 在 [`platforms/android/gradle.properties`](../platforms/android/gradle.properties) 补充 `-Xmx4096m -XX:MaxMetaspaceSize=1024m`，满足 9 核心 `.so.dbg` 与源码归档写入 Release AAB 的 `bundletool` 内存需求；Debug / Release APK 与 AAB 同步随包打包 9 核心源码归档 `source.tgz`（PPSSPP 附 `SUBMODULES.txt` 与 `PPSSPP/assets`）。
- **运行时、2 GiB/128 MiB 上限与 3D 虚拟/手柄布局**：
  - 扩展 [`platforms.rs`](../crates/retrobox-android/src/platforms.rs)（`PadLayout::Handheld3D = 3`、`PadLayout::ConsoleN64 = 4`、`PSP_ROM_LIMIT = 2 GiB`）、[`library.rs`](../crates/retrobox-android/src/library.rs)（按平台流式校验及剔除 GameCube `0xC2339F3D` 魔数伪装）、[`saves.rs`](../crates/retrobox-android/src/saves.rs)（单槽状态上限提升至 `128 MiB`，适配 N64 `~16.7 MiB` 与 PSP-2000 `~72 MiB` 状态）与 [`retrobox-sync::sync::battery`](../crates/retrobox-sync/src/sync/battery.rs)（补齐 `"n64" | "psp"` 跨端原生存档标识）；在 [`sync.rs`](../crates/retrobox-sync/src/sync.rs) 同步将加解密流上限调整至 `128 MiB`。
  - [`session.rs`](../crates/retrobox-android/src/session.rs) 与 [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 在加载 PSP 时于后台 `retro-session` 线程调用 `copyPpssppAssets` 展开随包开源资源，接入手柄 `AXIS_Z`/`AXIS_RZ` 右摇杆与虚拟摇杆全轴量透传；[`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint)、[`input.rs`](../crates/retrobox-android/src/input.rs)、[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 与 [`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 落地 PSP（`L/R` + `摇杆/十字` 切换 + `△□×○`）、N64（`L/Z/摇杆/R` + C-Pad 菱形 + `B/A`）、首页 `N64`/`PSP` 筛选胶囊与 9 核心设置页。
- **验证闭环（`RetroBoxA0` `-gpu host` 与最终测试）**：
  - `RetroBoxA0`（`-gpu host`）实测：`N64`（`mupen64plus_next`）GLES3 60 FPS 出帧（`measured=64.78 target=60.00`、`frames=129 ui=119`）、`296,960 B` SRAM 读写、~16.7 MiB `slot-99` 保存退出并干净卸载；`PSP`（`ppsspp`）GLES3 ~60 FPS 稳定渲染 16:9 彩色画面（`frames=620 ui=600`、`measured=61.89 target=59.94`）、`摇杆/十字` 布局切换、`75,497,690 B` `slot-99` 自动存档退出（`RetroBox A1 closed`）、重开自动续玩（`restored auto`）与二次退出均无异常；设置「核心与 BIOS」9 核心完整显示；标准仪器测试 `OK (10 tests)`（8 项实跑通过，2 项环境条件测试 `isolatedProcess` 与 `landscapeP1` 按 `@Assume` 跳过）；Release APK（`142,956,159 B`）/ AAB（`146,998,142 B`）/ `native-debug-symbols.zip`（`40,796,099 B`）全量 `16 KiB` `LOAD` 与 `v2/v3` 签名校验通过，并完成 `com.retrobox` 冷启动（`99ms`、`non-debuggable`）实机检查。
  - 文档与脚本校验、本机 NDK `30.0.16248370` `cargo ndk -t arm64-v8a --platform 26 check --locked --offline -p retrobox-android -p retrobox-platform` 零告警通过；最终编辑后实跑 6 crate 测试 `RUSTFLAGS="-D warnings" cargo test --locked --offline -p retrobox-android -p retrobox-sync -p retrobox-platform -p retrobox-video -p retrobox-emulator -p retrobox-ui --no-fail-fast` 合计 **234 通过、0 失败、13 忽略**（`retrobox-android` 19 通过 + 1 忽略、`retrobox-emulator` 118 通过 + 2 忽略、`retrobox-platform` 8 通过、`retrobox-sync` 21 通过 + 2 忽略、`retrobox-ui` 0 项、`retrobox-video` 68 通过 + 8 忽略；保留外围并行桌面联机 WIP 不混入）。

## FBNeo CPS1 / CPS2 桌面局域网双人联机（2026-12-28）

- 已接入 FBNeo b59dfea 的 `sf2`、`dino`、`captcomm`、`wof`、`punisher`、`sfa2`、`ddsom`。仅支持完整独立 ZIP / 7z，双方文件内容和游戏集名必须一致。后台隔离加载，检查核心、时序、机台选项和归档摘要，重开复核。详见[设计和验收方式](./lan-netplay-design-v1.1.md)。
- 本次 `RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 466 通过、0 失败、86 忽略。提供本机游戏集目录后，另跑 `lan_netplay -- --ignored --skip 100k` 18 通过、0 失败、9 过滤，含 sf2 和 sfa2 的 Slint + QUIC 主客闭环。已复核街机房主界面的核心标识和投币提示。
- 本机 macOS arm64 双进程对 7 个游戏集各完成 ZIP 和 7z 两种格式的 720 帧检查。7z 双端口分别注入输入差异，14 次均定位在第 568 帧。sf2、dino、sfa2 各完成 3 次冷启动，每次 100,000 帧、1,667 个检查点，合计 90 万帧未检出失步。sf2、sfa2 额外通过关闭中途摘要的对照。
- 待完成项包括双物理设备长局、跨系统构建与更多游戏集验收。依赖外部父集的归档及 3P / 4P 未开放。Neo Geo 和 MAME 后续进展见上方记录。

## 桌面联机候选核心初筛（2026-12-28）

本轮仅审查，未改动大厅的 5 个已开放平台。macOS arm64 上用临时探针复用隔离 Worker，显式指定候选平台。每轮两个独立进程，预热 2 帧，每 60 帧对照状态、SRAM 及采样音画，目标为 2 次冷启动各 600 帧。街机投币场景改为每轮 720 帧，在第 220、260、300、340 帧按投币，第 380、440、520 帧按开始，每次持续 10 帧。另从第 568 帧单独改变一端的 1P 或 2P 方向及 B 键，持续 12 帧，检查是否能区分端口输入。未检出差异可能与游戏所处阶段有关。

| 测试对象 | 观察与限制 |
|---|---|
| FBNeo b59dfea | 投币测试中 `sf2`、`dino`、`captcomm`、`wof`、`punisher`、`sfa2`、`ddsom`、`snowbros` 均通过两轮同输入测试，两个端口都能定位到第 568 帧。前 7 例为 59.63 Hz，`snowbros` 为 57.5 Hz，超出当前大厅范围。`1942`、`contra` 同输入通过但该时点未检出端口差异。`kov` 预热后双端摘要不同。 |
| FBNeo Neo Geo 样本 | `kof97`、`mslug` 第二轮冷启动初始摘要与首轮不同。核心从游戏目录加载额外 BIOS，仅比较所选归档无法覆盖全部依赖。 |
| MAME 2003-Plus 457f5c7 | 3 份 7z 均读取失败。临时转换为 ZIP 后，`dino` 同输入通过但未观察到两端口变化，`sf2` 预热摘要不同，`1942` 未能启动。 |
| SMS、PS1、N64、GC | Genesis Plus GX 自制 SMS 样例、PCSX-ReARMed 1 例、Mupen64Plus-Next 2 例、Dolphin 1 例均在预热后双端摘要不同。MD 专用地址处理不适用于 SMS。 |
| DC、Saturn、Flash | ParaLLEl DC 1 例跨冷启动初始摘要不同。Beetle Saturn 隔离目录缺 BIOS。Ruffle 样例未返回可用状态。 |
| 已开放的 MD 复核 | 本地两份卡带均通过同输入短测。其中一份在第 437 帧改变 1P 或 2P 单帧输入均检出差异，另一份在该帧未检出差异。 |

待完成项包括优先按游戏集验证 FBNeo，统一实际依赖文件、DIP 开关、投币键和隔离 NVRAM，完成 3 样例 × 3 次冷启动 × 10 万帧门槛、大厅与双机验收。32X 缺少本地样例。掌机连接线和无线通信需要独立验证。本轮结果只代表测试样例与当前构建，未覆盖的核心不作兼容结论。

## MD 双人局域网联机与初始摘要修复（2026-12-28）

- 桌面大厅支持 .md / .gen 单文件卡带，约 60 Hz，核心限定 Genesis Plus GX v1.7.4 51348f6。预热和运行期检查点均按[设计记录](./lan-netplay-design-v1.1.md)处理进程相关地址。布局不符时拒绝启动 MD 联机，个人存档保持原格式。
- 本次 `RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 462 通过、0 失败、83 忽略。另跑 `lan_netplay -- --ignored --skip 100k` 16 通过、0 失败、7 过滤，含 MD 主客大厅和双手柄失步定位。复核 Slint 房主截图可见 Genesis Plus GX 标识。
- macOS arm64 本机双进程探针使用 3 个自制样例，各冷启动 3 次，每次 100,000 帧，9 轮累计 90 万帧未检出失步。基础样例额外通过关闭中途摘要读取的对照。
- 待完成项包括双物理设备长局、实际游戏和其他系统核心构建验证。

## 桌面局域网多核心双人联机（2026-12-28）

- 在 NES / FCEUmm 基础上接入 SNES / Snes9x、PC Engine / Beetle PCE 和 Atari 2600 / Stella 2014。仅开放约 60 Hz 单文件卡带。客机获准后按平台及摘要匹配，双方预检实际核心与帧率。启动或预热返回错误会中止准备。详见[联机设计](./lan-netplay-design-v1.1.md)。
- 本次 `RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 459 通过、0 失败、80 忽略。另跑 `lan_netplay -- --ignored --skip 100k` 14 通过、0 失败、6 过滤。三个新增平台均通过本机双端 Slint + QUIC 实核流程及 1P、2P 失步定位。NES 旧版固定帧率指纹保留兼容用例。
- macOS 本机双进程长测通过。每个新增核心 3 个自制样例，每个样例冷启动 3 次，每次 100,000 帧，共 27 轮、270 万帧，未检出失步。
- 待完成列表包括双物理设备长局、真实游戏兼容性、50 Hz 模式与跨系统组合。MD 首次预热差异已在上方修复记录中关闭。

## 桌面局域网联机大厅与客机入房（2026-12-28）

- 房间默认私有。开启附近可见后，[发现服务](../crates/retrobox-app/src/netplay_lobby.rs) 在所选网卡发布有空位的房间。大厅自动刷新并支持手动刷新，发现只填入地址，直连保留完整指纹与六位短码审批，邀请码仍可独立使用。
- [客机加入流程](../crates/retrobox-app/src/bindings/netplay.rs) 取消预选首款 NES 游戏。准入后按房间摘要查库并重新计算文件摘要，未命中可在房间内手选和纠错。增加 QUIC 保活、旧房主缺少游戏信息的超时提示与跨房间 Worker 槽隔离。[协议补充](./lan-netplay-design-v1.1.md) 记录消息顺序。
- 本次 `RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 456 通过、0 失败、73 忽略。另跑 `lan_netplay -- --ignored --skip 100k` 8 通过、0 失败、4 过滤，`discover_public_room -- --ignored` 在本机私网网卡上 1 通过。临时 QUIC 探针等待 33 秒后审批记录仍在，批准后正常开局。
- 待完成：两台物理设备的 Wi-Fi / 有线发现、系统权限与防火墙、弱网和长局验收。此前[实现审阅](./lan-netplay-implementation-review-v1.0.md)中的准备失败、消息背压、长局缓存和轨迹完整性仍需跟进。

## Android 多核心接入（GB/GBC·GBA·PCE·2600·WS·NGP，2026-12-28）

- **全 7 核心固定提交 ARM64 编译与合规打包**：新增[`build-cores-android.sh`](../prototype/scripts/build-cores-android.sh)并接入 [`platforms/android/app/build.gradle`](../platforms/android/app/build.gradle) 与[`build-android.sh`](../prototype/scripts/build-android.sh)，在既有 FCEUmm 基础上固定上游提交并静态校验 SHA-256 接入 **Gambatte**（GB/GBC，GPL-2.0，`5ab5012179`）、**mGBA**（GBA，MPL-2.0，`0756cfb071`）、**Beetle PCE**（PCE HuCard，GPL-2.0，`5cafa6cdf0`）、**Stella 2014**（Atari 2600，GPL-2.0，`7d1361e407`）、**Beetle WonderSwan**（WS/WSC，GPL-2.0，`77d26500ac`）与 **Beetle NeoPop**（NGP/NGPC，GPL-2.0，`a50d5ac288`）；8 枚原生 `.so` 均启用 NDK r30 (`30.0.16248370`)、`c++_static` 与 `0x4000` 16 KiB LOAD 对齐，无 `libc++_shared.so`，Debug APK（`88.5 MiB`）与 Release 签名 APK（`57.5 MiB`）/ AAB（`41.9 MiB`）随包完整归档各核心许可、构建脚本、`source.tgz` 及 `.so.dbg` 调试符号。
- **多平台存储、跨端 SRAM 同步与多布局虚拟/手柄输入**：新增 [`crates/retrobox-android/src/platforms.rs`](../crates/retrobox-android/src/platforms.rs) 注册表并泛化 [`library.rs`](../crates/retrobox-android/src/library.rs)、[`saves.rs`](../crates/retrobox-android/src/saves.rs)、[`transfer.rs`](../crates/retrobox-android/src/transfer.rs)、[`progress.rs`](../crates/retrobox-android/src/progress.rs)、[`cloud.rs`](../crates/retrobox-android/src/cloud.rs)、[`session.rs`](../crates/retrobox-android/src/session.rs) 与 [`catalog.rs`](../crates/retrobox-android/src/catalog.rs) 至 `files/<platform>/<hash>/` 与 `saves/<platform>/<hash>/`；扩展 [`retrobox-sync::sync::battery`](../crates/retrobox-sync/src/sync/battery.rs)（`battery_game_id` / `battery_core_id`）及桌面 [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`bindings/sync.rs`](../crates/retrobox-app/src/bindings/sync.rs) 对非 NES 卡带平台 `BATTERY_SLOT = 101` 的统一跨端同步；[`input.rs`](../crates/retrobox-android/src/input.rs)、[`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint)、[`events.rs`](../crates/retrobox-android/src/events.rs) 与 [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 新增 Layout `1`（GBA `L`/`R` 肩键）与 Layout `2`（PCE/WS `L`/`R` + `X/Y/B/A` 四键菱形）并保持 NES Layout `0` 坐标不变，同时放行物理手柄 `L1`/`L2`/`R2`/`X`/`Y` 进入游戏按键掩码；同步完善 [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint)、[`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint)、[`PlatformIcon`](../crates/retrobox-ui/ui/components/platform_icon.slint) 与 [`CoverFallback`](../crates/retrobox-ui/ui/components/cover_fallback.slint) 展示全部 7 核心/多平台变体徽标与「按平台进入」胶囊栏。
- **验证闭环（`RetroBoxA0` AVD 与本机最终验证）**：`RUSTFLAGS="-D warnings" cargo ndk -t arm64-v8a --platform 26 check --locked --offline -p retrobox-android -p retrobox-platform` 编译零告警通过；Android 与同步相关 crate 全量单测 `RUSTFLAGS="-D warnings" cargo test --locked --offline -p retrobox-android -p retrobox-sync -p retrobox-platform -p retrobox-ui --no-fail-fast` 全数通过（`retrobox-android` **18 通过、0 失败** + `desktop_peer` **1 忽略**，`retrobox-sync` **21 通过、0 失败、2 忽略**，`retrobox-platform` **8 通过、0 失败**），`lan_netplay -- --ignored --skip 100k` **11 通过、0 失败**（过滤 4 项 `100k`）（注：早前全工作区测试曾跑出 **456 通过、0 失败、73 忽略**；随后工作区因并行的桌面多核心联机外部改动 `crates/retrobox-domain/src/netplay.rs` 导致 `retrobox-app` 的 `build_selected_game_rejects_unverified_non_nes_platforms` 暂未同步并通过，故本轮按纪律保留未提交状态不混入）；`RetroBoxA0` 运行标准仪器测试 `OK (10 tests)`、横屏 `GameInputInstrumentedTest#landscapeP1` `OK (1 test)`（`6.653s`），并使用合成 ROM 实测 **全 7 核心 + GBC（8 组）** 稳定 60 Hz 出帧（`Gambatte` `160x144` GB/GBC 彩色、`mGBA` `240x160`、`Beetle PCE` `256x224`、`Stella 2014` `320x210`、`Beetle WonderSwan` `224x144`、`Beetle NeoPop` `160x152`、`FCEUmm` `256x224`）、GBA/PCE 横竖屏肩键与 4 键菱形布局、即时存读退出、设置核心列表与 Release `com.retrobox` 冷启动（`127ms`，`allowBackup=false`，非调试包拒绝 `run-as`）全部通过。真机 16 KiB/热功耗与实体手柄热点仍待真机验收。

## Android UI 全面升级（Slint 自绘玻璃态弹窗、内嵌搜索、详情槽位与响应式打磨，2026-12-28）

- **替换原生 `AlertDialog` 为 Slint 自绘玻璃态弹窗体系（[`MobileDialogs`](../crates/retrobox-android/src/mobile_dialogs.slint)）**：移除 `SyncDialogs.java` 与 `dialog_surface.xml`，统一由 Slint 深色磨砂遮罩弹窗承载重命名（`rename`）、同步设备管理（`sync-hub`）、加入桌面配对（`pair`）、HTTPS WebDAV 配置（`account`）、移除设备确认（`remove`）、游戏按槽同步与 0–9/自动/原生槽位选择器（`slots`）、冲突备份恢复（`backups`）及双向冲突裁决（`conflict`）；[`Host::dialog_reply`](../crates/retrobox-android/src/session.rs) 与 [`cloud::prompt`](../crates/retrobox-android/src/cloud.rs) 在后台工作线程挂起等待 `StartupWindow` 的 `dialog-cancel` / `dialog-submit` 回调并保留全键盘 IME（`DialogField` 通过 `input.text == "" && input.preedit-text == ""` 防止输入法预编辑重叠），敏感表单（`pair` / `account`）通过 [`MainActivity.setSecureWindow`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java)（[`proguard-rules.pro`](../platforms/android/app/proguard-rules.pro) 全量保留 JNI 签名）动态开关 `FLAG_SECURE` 防截屏。
- **桌面级布局重塑、详情槽位网格与系统返回焦点修复**：[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 与 [`GameCard`](../crates/retrobox-ui/ui/components/game_card.slint)（新增向后兼容 `hide-fallback-title`）重塑空库引导卡、去掉触控态主卡常驻白框与重复标题、新增 `1 / N` 翻页胶囊与紧凑缩略条；游戏库加宽 2/3/4 列卡片并内嵌 `open-inline-search` `TextInput` 实时筛选；设置页 [`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 在竖屏改为单行横向可滚胶囊栏、补充实时 `sync-state` 状态标识并精简说明文案消除截断；详情抽屉按全窗口安全区排布（横屏 `panel.pad-r` 避让右侧系统导航栏）、新增 2×5 `0–9` 本地存档圆点网格，并在 [`android.rs`](../crates/retrobox-android/src/android.rs) 与 [`events.rs`](../crates/retrobox-android/src/events.rs) 新增 [`StartupWindow::system-back`](../crates/retrobox-android/src/android.rs) 直通系统返回键（解决 `TextInput` 失焦/销毁后按系统 Back 误退出应用）以及横屏左端独立紧凑帧率 HUD 胶囊（[`session.rs`](../crates/retrobox-android/src/session.rs) 与 [`android.rs`](../crates/retrobox-android/src/android.rs) 避让游戏视口）。
- **验证闭环（最终编辑定版后实测）**：本机 NDK `30.0.16248370` `RUSTFLAGS="-D warnings" cargo ndk -t arm64-v8a --platform 26 check --locked --offline -p retrobox-android -p retrobox-platform` 编译通过；`RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` **449 通过、0 失败、72 忽略**（含 `retrobox-android` 15 项通过及 1 项需真机+模拟器对测的 `desktop_peer` 保持 `ignored`）；`lan_netplay -- --ignored --skip 100k` **8 通过、0 失败**（过滤 4 项 `100k`）；Debug APK（`88.0 MiB`）与签名 Release APK（`24.4 MiB`，`app-release.aab` `15.6 MiB`，使用临时测试证书验证 `versionCode=10` / `0.3.1-ui.1`）全部通过 `zipalign`、`apksigner`（v2/v3）、ELF 16 KiB 对齐与符号隔离检查；隔离 ARM64 模拟器 `RetroBoxA0` 实测标准仪器测试 `OK (10 tests)` 与横屏 `GameInputInstrumentedTest#landscapeP1`（`-e playback 1`）`OK (1 test)`（`6.72s`），全量竖/横屏界面、IME 搜索、返回键恢复、0–9 存档保存、横屏 HUD 避让、Release 启动版本及 `pair` 页面 `FLAG_SECURE` 黑屏防护全部抓图核验通过。真机高刷/实体蓝牙手柄与正式发布密钥签名出包仍待后续真机环境验收。

## Android A6 候选发行包（Release 签名 APK / AAB 与合规收口，2026-12-27）

- **Release 构建与签名链路（`PLAT-002` / `PLAT-004`）**：[`Cargo.toml`](../Cargo.toml) 新增继承 `release` 的 `[profile.mobile-release]`（`strip = "none"`），[`platforms/android/app/build.gradle`](../platforms/android/app/build.gradle) 接入基于环境变量/`-P` 属性的 `signingConfigs.release`（无凭据时在任务图阶段快速失败阻止误出空签包，不干扰 Debug 构建）、`buildTypes.release`（R8 `minifyEnabled`/`shrinkResources` + [`proguard-rules.pro`](../platforms/android/app/proguard-rules.pro) 保留 `MainActivity`/`SyncDialogs`/`CredentialBridge` 与全部 JNI 方法、`ndk.debugSymbolLevel = 'FULL'`）及版本注入（默认 `versionCode 9` / `0.3.1-a6-rc.1`，支持 `-PretroboxVersionCode` / `-PretroboxVersionName` 并经 `RETROBOX_ANDROID_VERSION_NAME` 同步展示于 [`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint)）。
- **图标、隐私声明与三方许可归档（`LEGAL-002`）**：基于 [`retrobox-icon.svg`](../crates/retrobox-ui/assets/retrobox-icon.svg) 生成纯 XML VectorDrawable 自适应启动图标（[`ic_launcher_background.xml`](../platforms/android/app/src/main/res/drawable/ic_launcher_background.xml) / [`ic_launcher_foreground.xml`](../platforms/android/app/src/main/res/drawable/ic_launcher_foreground.xml)，零 PNG 二进制入库）并挂载至 [`AndroidManifest.xml`](../platforms/android/app/src/main/AndroidManifest.xml)；新增 [`platforms/android/PRIVACY.md`](../platforms/android/PRIVACY.md) 明确本地离线、无 ROM/BIOS 上传、`allowBackup=false`、`AndroidKeyStore` 及兼容性声明；[`build.gradle`](../platforms/android/app/build.gradle) 与 [`build-fceumm-android.sh`](../prototype/scripts/build-fceumm-android.sh) 将 `RetroBox-LICENSE`、`THIRD_PARTY.md`、`PRIVACY.md`、`NES_CORE.md`、`build-android.sh` 及 `fceumm/` 上游许可/脚本/`source.tgz` 统一打入 APK 与 AAB 的 `assets/licenses/`，并在 [`.github/workflows/android.yml`](../.github/workflows/android.yml) 补充 `build_mode=debug|release` 手动发布作业与产物上传门禁。
- **打包校验与隔离 ARM64 模拟器验证**：[`build-android.sh --release`](../prototype/scripts/build-android.sh) 校验 `app-release.apk`（`24M`）与 `app-release.aab`（`15M`）通过 `zipalign -c -P 16 4`、`apksigner verify`（v2/v3）、`llvm-readelf` 16 KiB（`0x4000`）对齐、零 `libc++_shared.so`、零调试测试 JNI 导出、`allowBackup=false`、非 debuggable 标志、AAB 原生符号（`.so.dbg` + `proguard.map`）及独立归档 `native-debug-symbols.zip`（`3.6M`）/`mapping.txt`（`22K`）。在本地隔离 ARM64 模拟器 `RetroBoxA0` 上使用临时测试签名证书实测：`v9` Release APK 冷启动通过（`326ms`，`run-as com.retrobox` 按非调试包拒绝、`AndroidRuntime` 零异常）；同签名 `v9 → v10`（`0.3.1-a6-rc.2`）覆盖安装保留 `firstInstallTime` 并冷启动通过（`84ms`）；重新打包的 Debug APK 运行 `am instrument` 通过（10 项计数中 `8` 项实跑通过，`2` 项按 `@Assume` 环境参数跳过：`isolatedProcess` 与 `landscapeP1`）。
- **全工作区与交叉编译验证**：`RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 全量通过（**449 通过、0 失败、72 忽略**）；`lan_netplay -- --ignored --skip 100k` **8 通过、0 失败**（跳过 4 项 `100k`）；本机 NDK `30.0.16248370` `cargo check --locked --offline -p retrobox-android -p retrobox-platform --target aarch64-linux-android` 通过。真机 30 分钟热/功耗基线、实体蓝牙手柄与 16 KiB 设备及 `bundletool` 拆分包在线分发仍留待真机与正式密钥环境验收。

## 桌面端交互加固与 NES 电池同步补齐（2026-12-27）

- **异步文件选择器与冷启动防误触**：[`bindings/mod.rs`](../crates/retrobox-app/src/bindings/mod.rs) 统一通过 `rfd::AsyncFileDialog` + `slint::spawn_local`（`pick_folder_async` / `pick_file_async` + `FILE_DIALOG_OPEN` 防重入锁）替换桌面设置、游戏库、Wii U Mod、自定义封面与同步目录的阻塞弹窗；新增 `startup-confirm-guard`（650ms 与冷启动清空残留手柄动作）防止误触扫描；[`bindings/library.rs`](../crates/retrobox-app/src/bindings/library.rs) 为目录扫描加入 `catch_unwind` 并把路径规范化迁至后台线程，扫描成功后再落盘目录清单；[`lib.rs`](../crates/retrobox-app/src/lib.rs) 注册 `last-panic.log` 诊断钩子（[`ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs) 与 `library::panic_guard_tests` 覆盖验证）。
- **NES 电池存档（`BATTERY_SLOT = 101`）双端/备份统一**：[`retrobox-sync`](../crates/retrobox-sync/src/sync.rs) 与 [`battery.rs`](../crates/retrobox-sync/src/sync/battery.rs) 在 `LocalFolderProvider` 与 `WebDavProvider` 上统一实现 `read_local` / `has_local` / `local_slot_info` / `delete_local` / `write_local` / `restore_backup`（`list_local_slots` 仍显式不扫描 `sram/`），并在 [`app_context.rs`](../crates/retrobox-app/src/app_context.rs)、[`prefs.rs`](../crates/retrobox-app/src/prefs.rs)、[`bindings/mod.rs`](../crates/retrobox-app/src/bindings/mod.rs)、[`bindings/sync.rs`](../crates/retrobox-app/src/bindings/sync.rs) 与 [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) 统一绑定 `sram` 根目录及启动预检并消除 `restore_backup` 重复备份覆盖问题。

## 局域网联机 LAN-D Slint UI 与主/客机真实开局闭环（2026-12-27）

- 按[设计提案 v1.0](./lan-netplay-design-v1.0.md) 与[增补设计 v1.1](./lan-netplay-design-v1.1.md) 完成 Slint 联机页面与主/客机开局、局中、重启与隔离退出全闭环（详细 UI 组件规格与回归同步记录于[`slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md) 与[`ui-audit-and-optimization-v0.3.md`](./ui-audit-and-optimization-v0.3.md)）。
- 协议与离线扫码底座扩展：[`session.rs`](../crates/retrobox-netplay/src/session.rs) 与 [`live.rs`](../crates/retrobox-netplay/src/live.rs) 新增房主拒绝 Path B 连接（`HostSession::reject_manual_connection` / `LiveCommand::RejectManualConnection`）、已准入客机发起跨流暂停/恢复请求（`GuestSession::request_pause` / `request_resume`），以及 `LiveStatusSnapshot::last_invite_expires_unix_s`；[`retrobox-app`](../crates/retrobox-app/src/netplay_qr.rs) 新增零外部依赖的 ISO 18004 Byte-mode EC-L 二维码渲染器 `render_qr_slint_image`（支持 Version 1–12，容量覆盖全长 `rbnp1:` IPv4/IPv6 离线邀请串）。
- Slint 组件与焦点引擎扩展：在 [`retrobox-ui`](../crates/retrobox-ui/ui/app.slint)（与 [`models.slint`](../crates/retrobox-ui/ui/models.slint)、[`state/helpers.slint`](../crates/retrobox-ui/ui/state/helpers.slint)）接入主菜单第 6 项「LAN Netplay (Join / Host)」([`drawer_overlay.slint`](../crates/retrobox-ui/ui/pages/drawer_overlay.slint))、游戏详情页索引 16 房主开房入口及局中 Pause 控制条([`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint))、独立双角色 [`NetplayRoomOverlay`](../crates/retrobox-ui/ui/pages/netplay_room_overlay.slint)（房主选卡建房/`rbnp1:` 二维码/刷新作废/直连信息/Path B SAS 审批；客机 Path A/B 切换/自动选库或手动选本地 NES ROM/6 位 SAS 对码/L1 兼容性差异展示；双方 `1P/2P` 席位卡、`Test Input` 本地指示、延迟探测、`Swap` 换座、`Ready`/`Start` 与单机冲突提示横幅），以及 [`NetplayHudOverlay`](../crates/retrobox-ui/ui/pages/netplay_hud_overlay.slint)（右上角仅展示状态HUD、同步全局暂停模态框+恢复延迟 `D` 步进、失步/中断冻结与后台 `.trace` 导出，同时全局 `nav()` 对 `text-edit-active` 做输入保护并兼容 `pause-open` 收起本地暂停面板）。
- 后台绑定、并发安全与 UI 线程纪律：[`bindings/netplay.rs`](../crates/retrobox-app/src/bindings/netplay.rs) 与 [`bindings/gameplay.rs`](../crates/retrobox-app/src/bindings/gameplay.rs) 全程通过 `UiIo::run` 在后台线程执行 `list_lan_bind_candidates()`、ROM SHA-256 校验、QUIC 房间启停、剪贴板读写及 `.trace` 导出，对建房/加房增加在途互斥与 `session_gen` 代次防护并在 UI 线程退出前先于后台关闭协调器与沙盒（[`bindings/window.rs`](../crates/retrobox-app/src/bindings/window.rs)）；大厅与对局主循环统一按 `<= 4 Hz` 节流并仅在座位/审批变化时更新 `VecModel`。同步修复 [`NetplayFrameGate::new_for_epoch`](../crates/retrobox-netplay/src/session.rs) 与 `worker.set_epoch` 在 `Rematch` 新代次卡死问题、重置 `MatchTelemetry`、将 [`QuicLanHost`](../crates/retrobox-netplay/src/transport.rs) 握手与 [`live.rs`](../crates/retrobox-netplay/src/live.rs) 延迟探测改为非阻塞并发状态机、`Digest`/`Resume` 增加边界校验以及 `exported_trace_bytes` 改为 `Arc<[u8]>`。
- 验证闭环：`RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 全量通过（**433 通过、0 失败、71 忽略**，含 [`retrobox-app`](../crates/retrobox-app/src/netplay_qr.rs) 二维码编解码、`netplay_session` / `netplay_ui_tests`、`retrobox-netplay` 越界/并发握手回归，与 [`ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs) Slint UI 联机测试）；`RUSTFLAGS="-D warnings" cargo test --locked --offline -p retrobox-app --test lan_netplay -- --ignored --skip 100k` **8 项真实 `fceumm_libretro.dylib` QUIC 端到端测试全通过**（含对 `Rematch` 新代次 `local_executed_frame >= 59` 与 `last_verified_digest_frame >= 59` 的双断言验证）。
- 后续待办：LAN-E/F 在两台物理设备（Mac/桌面）跨真实 Wi-Fi/有线局域网验证实时音画手感、延迟探测与断线恢复验收，以及 100k 帧长稳探针视需要复跑。

## Android A5 界面与桌面交互对齐（2026-12-27）

- 00c6676 工作区，0.3.1-a5-ui（versionCode 7，ARM64 调试签名）。[移动外壳](../crates/retrobox-android/src/library_shell.slint) 复用桌面主题、卡片、图标和胶囊按钮，增加首页缩略条、响应式游戏库、收藏、详情抽屉和本地换封面。详情可继续游戏、跳过自动档启动、左右选手动槽、读档或按槽同步。移出库和清除存档分别确认。
- API 35 ARM64 模拟器通过系统选择器导入本地游戏与桌面库封面，五款 NES 样本验证横屏五列、竖屏两列、切换主卡、收藏筛选、封面与收藏重启保留。详情读取《最终幻想2－光明篇》槽 0 成功并出帧。调试包在独立模拟器通过手动存读、退出冷启动、Home、休眠、旋转和后台强停恢复各一轮。ROM 与封面未打包。
- 干净构建、调试签名校验及横屏仪器回归通过。跨进程同步仍以此前专项记录为准。`cargo test --locked --no-fail-fast` 436 通过、0 失败、70 忽略。新增收藏持久化、替换封面失败保留原件测试。搜索、排序、完整设置、菜单手柄操作、大库内存与真机适配待补。
- **审计收口与全量验证（2026-12-27）**：[`retrobox-android::library::scan`](../crates/retrobox-android/src/library.rs) 标题回退排序改用 `to_lowercase()` 大小写归一化比较，`.gitignore` 排除 Python 编译缓存（`__pycache__/`、`*.pyc`）；本机工作区 `RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 全量通过（**449 通过、0 失败、72 忽略**），`lan_netplay -- --ignored --skip 100k` **8 通过、0 失败**（跳过 4 项 `100k` 用例），NDK `30.0.16248370` `cargo check --locked --offline -p retrobox-android -p retrobox-platform --target aarch64-linux-android` 与桌面构建/设备脚本语法检查通过。

## 局域网联机 LAN-C 实时协调、检查点自采与桌面接管（2026-12-27）

- 按[设计提案 v1.0](./lan-netplay-design-v1.0.md) 与[增补设计 v1.1](./lan-netplay-design-v1.1.md) 落地 LAN-C 实时协调器 [`LiveMatchRunner`](../crates/retrobox-netplay/src/live.rs) 与桌面编排器 [`NetplayCoordinator`](../crates/retrobox-app/src/netplay_session.rs)，全程运行于独立协调线程与专属单线程 Tokio UDP reactor，Slint UI 仅通过有界通道及 `<= 4 Hz` 快照节流交互（严禁阻塞 UI 线程）。
- 完成核心进程精准检查点与音画行为接入：在 [`retrobox-domain::netplay`](../crates/retrobox-domain/src/netplay.rs) 与 [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) 的执行循环内，执行完检查点帧 `F` 后立即同步抓取 `ExecutedDigestSnapshot` 并先于 `F + 1` 回投，确保输入链哈希与执行状态同帧对齐（同步修正 `HostSession` 与 `GuestSession` 的输入链推进时机及客人离席 `room_id` 封装）；新增 `Runtime::sample_netplay_local_ports` 与 `AudioOutput::buffered_frames`，在保持既有欠载平滑淡出与 DRC 调偏、绝不跳过逻辑帧的前提下向协调器回报欠载统计。
- 落实“浮层本身不让单端停机”规则：更新 [`gameplay.rs`](../crates/retrobox-app/src/bindings/gameplay.rs)、[`window.rs`](../crates/retrobox-app/src/bindings/window.rs) 与 [`sync.rs`](../crates/retrobox-app/src/bindings/sync.rs)，在 `SessionMode::LanMatch` 下打开暂停浮层或退出确认框时，绝不读取个人槽位、绝不停止单端模拟器或音频泵，仅在窗口失焦/浮层开启时自动发送全中立端口输入并抑制本地热键重复触发，退出联机对局时自动回收 `LanIsolationConfig` 临时沙盒。
- 支持开局前 `Ping`/`Pong` 回环延迟探测、`>150ms` 等待提示 / `>2s` 停顿告警、`Paused` 期间 2.5s 心跳保活（避免 >10s 断线）、跨流同步暂停清口及带新 `delay_frames` 恢复、同房间 `RequestRematch` 递增值守代次重启隔离工人、以及失步冻结局势与脱敏 `.trace` 导出；补齐 `retrobox-netplay` 3 项 QUIC `lan_c_live` 测试与 2 项真实 `fceumm_libretro.dylib` QUIC 端到端集成测试（延迟探测、浮层屏蔽、双检查点、暂停/改延迟恢复、再来一局与帧 `59` 注入失步冻结 + `.trace` 导出）。
- 验证闭环：`RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 全量通过（**435 通过、0 失败、70 忽略**，含 `retrobox-app` 单测 `netplay_session` 2 项与 `retrobox-netplay` 19 项）；`RUSTFLAGS="-D warnings" cargo test --locked --offline -p retrobox-app --test lan_netplay -- --ignored --skip 100k --nocapture` **6 项通过、0 失败**（4 项 `100k` 慢速老化项按 `--skip 100k` 跳过）。
- 后续待办：完成 LAN-D/E/F 的 Slint 房间创建/大厅/快捷加入 UI 页面、实体双机 Wi-Fi/有线联机音画延迟与长时间对局验收。

## Android A5 跨端同步（2026-12-27，模拟器与桌面测试进程）

- 基于 00c6676 工作区的 0.3.1-a5（versionCode 6，ARM64 debug），通过 adb 安装到 API 35、4 KiB 页模拟器。游戏库支持加入桌面配对、配置 HTTPS WebDAV、测试连接、本机解绑和按槽同步。冲突可取消、保留本机或使用云端，可从本地备份恢复。操作步骤见[内测说明](../platforms/android/README.md)。
- [真实 ROM 往返](../platforms/android/roundtrip.py)使用本地《最终幻想2－光明篇》，SHA-256 为 `619ce4c5d0acbf8b8baab7dbce9c0873e18c298a3bdc0ba43930ba6a22c8b300`。桌面 0.3.1 测试进程与安卓经 adb 反向转发配对，使用临时 HTTPS 服务。桌面发出槽 0 和原生 SRAM，安卓恢复并输入 420 帧，确认两份进度均变化。断网、认证失败、取消、使用云端、再次推进和保留本机均通过。桌面分别读回新进度并出帧。即时档两端使用 FCEUmm e13f3b0210，SRAM 桌面使用现有 fb919fb 核心。无 ROM、存档或密钥入库。
- P0-3 在模拟器通过 Rust → JNI → Keystore 跨进程写入、读回、删除和缺失检查。注入提交失败、进程中临时移除密钥服务提供者和损坏密文，确认读写错误可区分且不替换旧值。P1-2 通过受控服务验证 MetadataClient 三次 401、成功缓存后关服并用新客户端读取。配对测试使用隔离凭据，验证重复解绑。桌面独立 [HTTPS 回归](../prototype/scripts/verify-webdav-https.py)已通过轮换中断和重启续迁。
- 干净构建、对齐和调试签名检查通过。横屏输入首次在竖屏执行失败，确认方向后整套仪器回归通过，跨进程用例单独由往返脚本驱动。真实游戏后台恢复、卸载重载、返回重启各通过 1 轮，10 秒采样音频欠载计数 1386，仍需调优。
- Android 与同步专项 32 通过、0 失败、3 忽略。最终全量 `cargo test --locked --no-fail-fast` 435 通过、0 失败、70 忽略。过程中局域网联机模块出现断开超时及暂停清键断言间歇失败，最终复测通过，稳定性待跟踪。
- 未覆盖生产 WebDAV 账户、真实双机界面操作、硬件密钥永久失效、设备撤权和轮换后手机重配。解绑只清理本机，需另行撤销服务器授权。PLAT-002 和双机验收项保持开放。

## Android A4 离线存档与恢复（2026-12-27，模拟器验证）

- [离线内测调试包](../platforms/android/README.md) 在暂停菜单提供 0–9 手动槽。启动时校验私有 ROM 内容，分开加载原生电池 SRAM 和兼容自动档。每 15 秒、暂停、进入后台与确认退出时保存，恢复前台后需手动继续。移除游戏默认保留进度，清除存档有单独确认。
- 模拟线程在帧边界处理快照，后台会话线程串行落盘，先校验临时文件和备份再原子替换。保留上一份，损坏或不兼容的文件替换前另存。进程被杀后只恢复最后成功提交的进度。
- 在 API 35、4 KiB 页 ARM64 模拟器上飞行模式全新安装，经系统选择器导入本机游戏库的《最终幻想2－光明篇》。推进场景后从槽位 0 读回先前对话。冷启动读回 8,192 字节 SRAM 和自动档。运行 [A4 回归](../platforms/android/recovery.py)，手动存读、保存退出与冷启动摘要匹配 3 轮，Home、休眠唤醒、横竖屏往返各 10 轮，后台强停后冷启动恢复通过。无 ROM 或存档入库。
- 临时撤销测试存档目录写权限，确认退出失败时停留在本局，恢复权限后重试成功。部分写入后空间不足、损坏回退和版本隔离通过主机测试。模拟器未实际写满磁盘。另将自动档主文件临时替换为空文件，实际回退载入摘要与上一版一致，随后恢复原件。
- 最终包在真实游戏场景短跑，20 个约一秒的连续窗口中，模拟线程平均 60.23 帧/秒，核心标称 60.10，20 个窗口均达到标称值的 95%。此为模拟器模拟速度基线，不代表屏幕刷新率或 30 分钟长稳结果。
- 本轮 `cargo test --locked` 427 通过、0 失败、67 忽略。干净构建与 APK 签名检查通过。首次横屏注入时设备仍为竖屏，确认横屏后 7 项仪器测试全部通过。模拟器结果不替代实体蓝牙手柄、设备迁移、真机性能与功耗验收。PLAT-002 保持开放。

## Android A3 手机操作（2026-12-27，模拟器验证）

- INPUT-003、UI-012、UI-014 的 Android 部分已接入 [NES 虚拟按键](../crates/retrobox-ui/ui/components/virtual_pad.slint)。横竖屏按安全区排布，暂停页可调大小、垂直位置与透明度，设置在应用重开后重置。系统返回从设置或退出确认回到暂停页，游玩时先暂停，再次返回弹出退出确认。尚未保存游戏进度。
- [Activity](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 按触点 ID 和设备 ID 采集输入，支持方向、左右斜向、A/B、Select/Start、左摇杆和帽开关。短按锁存至模拟线程。触摸取消与设备断开分别清理对应来源，失焦、暂停与配置变化清键。
- API 35 ARM64 模拟器竖屏进入游戏、旋转到横屏，检查暂停、调节三项按键设置、返回与退出确认。按[设备检查流程](../platforms/android/README.md)运行仪器测试，7 项通过。横屏注入三指同时按住右上、A、B 一秒，验证送往模拟线程的 P1 状态，以及单指抬起、触摸取消、滑出、摇杆死区、模拟断连重连及焦点变化。未连接实体手柄，保留真机验收项。
- 干净构建与调试 APK 签名校验通过。本轮 `cargo test --locked` 423 通过、0 失败、67 忽略。播放冒烟检查 10 秒及前后台、卸载重载、返回重开各 3 轮通过。模拟器音频缓冲偶见溢出，继续保留真机音质和调优待办。

## Android A2 离线 NES 游戏库（2026-12-27，模拟器验证）

- [Android 调试宿主](../platforms/android/README.md) 支持 SAF 单文件导入、128 MiB 实际字节上限、iNES / NES 2.0 头与长度检查、SHA-256 去重、私有副本原子提交及启动清理。串行工作线程处理文件和哈希，UI 增量更新。首帧后记录最近游戏。继续入口重新启动游戏，存档恢复及独立删除存档留到 A4。
- API 35 ARM64、4 KiB 页模拟器飞行模式下，验证选择器返回取消、拒绝无效文件、改名重复不增行、同名不同内容共存、取消与确认移除、保留源文件。删除下载目录源文件、强停重开后，两项记录仍在，最近副本可重新启动。
- P0-4 已关闭应用备份并配置新旧排除规则。合成数据测试中，LocalTransport 对调试包返回 Backup is not allowed，恢复未处理任何应用包，未完成有效的跨设备恢复。旧系统和设备迁移待验收。
- Android 构建改为静态链接宿主 C++ 运行库，脚本拒绝遗漏的共享运行库依赖。干净构建和 APK 签名检查通过。仪器测试 5 项通过，含备份开关与三组排除域。播放冒烟 10 秒，前后台、卸载重载、返回重开各 3 轮通过，部分轮次仍有音频缓冲溢出。
- 本轮 `cargo test --locked` 420 通过、0 失败、67 忽略。含 4 项库测试，覆盖部分写入后空间不足注入、取消、异常残留清理、格式与内容标识。未在设备上实际写满磁盘。

## 局域网联机 LAN-B 会话状态机、双向准入与 QUIC 传输落地（2026-12-27）

- 按[设计提案 v1.0](./lan-netplay-design-v1.0.md) 与[增补设计 v1.1](./lan-netplay-design-v1.1.md) 新增独立 workspace 成员 [`retrobox-netplay`](../crates/retrobox-netplay/Cargo.toml)（同步记录于[结构拆分计划](./project-structure-optimization-plan-v1.0.md) 与[最终计划差距表](./final-development-plan-v1.0.md)）；不依赖 `retrobox-ui` 与 `retrobox-emulator`，仅依赖 `retrobox-domain` 与仓内既有锁定依赖 `quinn`/`rustls`/`ring`/`tokio`。
- 完成 LAN-B 全协议与纯粹状态机模块：`protocol`（大端固定头、普通消息 4 KiB / 兼容清单 64 KiB 先校验后分配限制、10 字节端口输入）、`compat`（`SessionFingerprint` 固定字节序无路径规范摘要、缺失/空/默认值区分、L0 默认拒绝）、`invite`（短期 Ed25519 自签 X.509 v3 证书、私网/回环过滤、`rbnp1:` 离线一次性邀请与脱敏日志、TLS Exporter 6 位 SAS）、`timeline`（座位权属、12 帧前瞻上限、幂等/冲突冻结、600 帧诊断环与冷启动 `.trace`）、`diagnostics`（单端单调时钟预热 10 次 + 60 次 `Ping/Pong` 分位数推荐延迟与局中等待/欠载指标），以及 `HostSession`/`GuestSession` 与 `NetplayFrameGate`。
- 完成传输层闭环：`MemoryNetwork`（可控单向延迟、Control/Input 跨流乱序与断开模拟）与真实 `QuicLanHost`/`QuicLanGuest`（TLS 1.3 + SHA-256 证书指纹锁定 + 禁用 0-RTT + `Control`/`Input` 双流分离 + `NetplayAsyncRuntime`）。
- 验证闭环：`RUSTFLAGS="-D warnings" cargo test --locked --offline --workspace --no-fail-fast` 全量通过（**420 通过、0 失败、67 忽略**，含 `retrobox-netplay` 9 项单测与 7 项 `lan_b_gate` 集成测试——覆盖未准入前拒发兼容包、过期/撤销/重用邀请拒绝、Path B 双同名客人互斥与真实 QUIC TLS Exporter SAS、不兼容内容与初始摘要失配拒绝、`PauseAt` 先于延迟 `Commit` 到达、>10 秒正常暂停保活、新代次乱序 2 秒超时、`Pausing(B)` 断线退出与错误指纹 TLS 拒接）；`RUSTFLAGS="-D warnings" cargo test --locked --offline -p retrobox-app --test lan_netplay -- --ignored --skip 100k` 4 项真实 `fceumm_libretro.dylib` 用例在 `1.94s` 内全通过（含双独立 QUIC 运行时驱动双 `fceumm_libretro.dylib` 子进程通过 `NetplayFrameGate` 完成检查点 59 `DigestAck`、`PauseAt(59)` 与跨代次 `D=2->3` 恢复一致性）。
- 待办：推进 LAN-C Slint 房间与局中提示界面、音频时钟微调与节拍对齐，并在两台物理 Mac 上执行真实网络回环延迟与断线恢复验收。

## Android A1 NES 单核出帧（2026-12-27，模拟器验收）

- PLAT-002 已接入[固定版本 FCEUmm](../prototype/NES_CORE.md)，从 ARM64 调试包加载并探测 ABI。复用 LibretroCore、SimThread、AudioOutput，Slint 单次在途回投。仅接受应用私有目录 files/a1.nes。文件准备与验证见[设备说明](../platforms/android/README.md)。
- 独立源码目录构建的调试包 SHA-256 为 `d0747b15f2a18a1315490fe1f1922052c5878c08be3d8f5ab962f68702879a64`。API 35 ARM64 模拟器，4 KiB 页，1080×2160。临时自制滚动色条与固定音诊断样本 SHA-256 为 `4e1b364628fe864b63705928b3b9f93657ade6389ad05f693af7087621c57032`，未入包或入库。两库静态对齐、APK 签名和核心导出检查通过。
- 600 秒内 63 个记录点的核心、界面与音频计数持续增长。256×224 软件帧，累计产出 36,098 帧（起始记录为 4），Slint 接收 35,641 次更新，平均 59.40 次/秒。每分钟两次屏幕中央取样，10 组均有变化。分钟采样 PSS 为 71,974–72,246 KiB。
- 核心 48 kHz，Oboe/AAudio 输出 44.1 kHz。Android 首次预缓冲目标调整至 80 ms。实测非零回调采样帧 26,454,141，欠载 9 帧、溢出 1,463 帧。退出后 AAudio 流 1 关闭成功，随后重载创建流 2 并正常关闭。模拟器未连接主机扬声器，不据此判定真机音质与残音。
- [设备回归](../platforms/android/smoke.py)后台恢复、退出本局再加载、系统返回重开各 5 轮通过。另以本地 MDFourier 样本检查换文件。工作区 cargo test --locked 共 400 通过、0 失败、66 忽略，Android 仪器测试 4 通过。手动 CI 工作流未在云端执行。PLAT-002 仍待文件导入与手机输入等后续阶段验收。

## Android A0 ARM64 宿主（2026-12-27，真机待验）

- PLAT-002 按[审计版计划](./android-development-plan-v1.1.md)启动。新增 [retrobox-android](../crates/retrobox-android/src/lib.rs) 与[构建脚本](../prototype/scripts/build-android.sh)。NativeActivity 启动 Slint，Gradle 自动打包 cdylib。修复 JNI 借用、返回值与全局引用，统一迁移测试服务名。NDK r28c 的 Skia 符号缺失已改为链接时拦截，r30 构建通过。
- 用 HEAD 的 crates 与本次 Android 改动在独立空构建目录离线生成 ARM64 调试包。API 35 ARM64 模拟器（4 KiB 页）通过冷启动、点击计数、后台恢复 5 次和返回退出重开 5 次。仪器测试 4 通过，含 Rust → JNI → Keystore 写读删。APK zipalign 和 ELF 16 KiB 静态检查通过。工作区 cargo test --locked 共 399 通过、0 失败、66 忽略。
- A0 仍需 ARM64 真机按[设备步骤](../platforms/android/README.md)复测。A0 当时尚未接入 NES、游戏导入、同步或发布签名。A5 另验凭据错误分类、跨进程持久化、认证失败和离线缓存。

## 局域网联机 LAN-A 隔离、帧门控与 FCEUmm 确定性门禁落地（2026-12-27）

- 按[局域网联机方案审视报告](./lan-netplay-audit-v1.0.md)新增并落地增补设计[局域网联机设计与隔离方案 v1.1](./lan-netplay-design-v1.1.md)（未覆写 v1.0），在保持 LAN-B/C 协议冻结延后的前提下消解 3 项协议阻塞：`AdmitRequest` / `invite` 作用域 `room_id` 双向准入；执行游标与摘要游标解耦的 4 游标锁步模型；以及 `Pausing(B)`、`input_epoch` 跨流校验与 `B+1..=B+D` 恢复中立填充规则。
- 在 `retrobox-domain::netplay` 实现 `SessionMode`（`Local | LanMatch`）、`LanIsolationConfig`（macOS `/var -> /private/var` 祖先规范化防重叠校验与无跟随符号链接清理）、`PersonalAccessAudit`、`NES_FCEUMM_NETPLAY_PROFILE`（L1：`max_players=2`、`warmup_frames=2`、`checkpoint_interval=60`）、`InputChainHasher`、`FrameGate` 契约、`LocalSampleBuffer` 与状态机原语。
- 在 `core_process.rs` / `worker.rs`、`sim_thread.rs`（`PortBuffer::clear`）、`runtime/input.rs`、`runtime.rs`、`ui_io.rs` 与 `bindings/` 补齐硬边界：`Remote::start_netplay` 强制 `RETROBOX_NETPLAY_ISOLATED=1` 且独立 Worker 拒绝缺失或与 BIOS 目录重叠的 `RETROBOX_SAVE_DIR`（不再回退 `bios_arg`）；联机模式下默认关闭自主推帧泵、`handle_control` 与 `actor_loop` 拦截未授权 `StepFrame`/状态变更、保持暂停或等待期 Worker `exec_count` 严格不变且保持 `Quit` 可达；`ui_io.rs` 先校验 `SessionMode::LanMatch` 隔离目录再解析个人路径，退出 `leave` 等待 Worker 终止后无跟随清理临时目录并保持个人 `.srm`、槽位、云同步与 `library.tsv` 零读写。
- 新增 `crates/retrobox-app/src/netplay_probe.rs`（`retrobox --netplay-probe` 离线探针、`joypad_echo` / `battery_sram_2p` / `apu_raster_2p` 3 个 6502 NROM-128 确定性 2P 测试 ROM、无中间 `DIGEST` 对照组与二分定位）与 `crates/retrobox-app/tests/emulator/lan_netplay.rs`。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast` 全量通过（399 通过、0 失败、66 忽略；含 `retrobox-domain` 32 通过、`retrobox-emulator` 114 通过 / 2 忽略、`lan_netplay` 默认 3 通过 / 4 忽略、`retrobox-app` 单元测试 49 通过）。
- 实测真实 `platforms/macos/fceumm_libretro.dylib`：`lan_netplay` 的 3 项快速 `#[ignore]` 联机测试（个人差异存档隔离、命令层 `FrameGate` 预热/等待/暂停/恢复/退出、双进程不同显示选项 + 对照组 + 第 137 帧定位）1.89s 全数通过；执行 `./target/debug/retrobox --netplay-probe --sample all --frames 100000 --runs 3 --checkpoint 60 --av-interval 60 --verify-localize` 完成 3 样本 × 3 次冷启动 × 100,000 帧（含无中间 `DIGEST` 对照组与单帧注入二分定位）全数 `PASS`：`joypad_echo`（`total_ms=153639`，3 轮 `39022/32867/44247 ms`，`state=a709d522778941b1`，第 137 帧精准定位 `MatchFrame(137)`）、`battery_sram_2p`（`total_ms=156756`，3 轮 `52123/37432/32600 ms`，`state=07168ad0bf7964be` / `sram=5c17a82f4c8c6fea`，`MatchFrame(137)`）、`apu_raster_2p`（`total_ms=160131`，3 轮 `34429/39743/37295 ms`，`state=234558ad755d8dff`，`MatchFrame(137)`）。待在 LAN-B 落地端到端传输握手并在双台物理 Mac 上完成真实局域网回环延迟、滞后重放与断线暂停/恢复验收。

## PSV 重复帧复用与多核心十分钟实测（2026-12-27）

- 修复 PSV 和街机 ZIP 被误当作光盘镜像的问题。Vita3K 读取完整路径时宿主只校验文件头。PSV 独立进程在未旋转 Vulkan 回读时比对完整像素，重复画面复用宿主缓冲，保留音频交付。
- macOS 运行 22 个动态库各 600 秒，21 个有动态输出，Flash 样本无法有效测量游戏 FPS。PSV《伊苏 起源》平均交付 59.92 FPS，画面每秒变化 23.95 次，复用率 59.8%。[各核心帧率、内存和对照实验](./core-performance-soak-v1.0.md)记录并行负载与样本限制。
- `cargo test --locked -j 2` 共 386 通过、0 失败、62 忽略。另对最终保护逻辑复测 PSV 100 秒。待排查 Vita3K 异常日志，补充四个缺样核心、Flash 兼容样本与独占机器的小时级测试。

## 硬件渲染回读与帧交付优化（2026-12-27）

- 进程内 Vulkan、OpenGL 和 Metal 回读帧的缓存与呈现队列共享 RGBA 缓冲，未旋转时省去一次整帧复制，旋转时从共享输入直接写出结果。要求独占像素的兼容接口仍可能复制。Wii U 默认保持 IOSurface 原生交付，强制 Metal 共享内存回退时可将未旋转帧直接写入槽位。
- GameCube 的 Vulkan A2B10G10R10 转 RGBA8 改为逐字节拼接。Apple M5 上用 `rustc -O` 对比 `08c1577` 与当前转换函数，相同输入逐字节核对，交替执行，预热 10 次后各测 101 次，取三轮中位数的中位数。640×528 从 97.54 降至 54.17 微秒，1920×1080 从 610.38 降至 339.71 微秒，3840×2160 从 2468.75 降至 1382.96 微秒。仅统计格式转换，不含 GPU 等待或模拟时间。
- macOS 独立进程实测 Vulkan 出帧通过，覆盖 PSP、3DS、N64、Dreamcast、PS2、GameCube。GameCube 另测 OpenGL。Wii U 初次在通用测试 180 次调用内未出帧，改用现有 Cemu 专项测试 900 次上限，增加传输方式断言，原生 IOSurface 和强制共享内存各收到 30 帧 1280×720。PSP 另测 MoltenVK 探测、画面与音频回读、模拟线程、8× 与 2× 重开。
- `cargo test --locked` 384 通过、0 失败、61 忽略。另行执行的 4 项 Vulkan 验收、9 次硬件后端出帧验收和 9 项软件核心及动态库回归均通过。PSV 与十分钟内存采样见上节，尚未验证完整游戏 FPS 收益及 Windows/Linux 实机表现。

## 多核心运行时帧处理优化（2026-12-27）

- 进程内软件渲染直接用回调暂存区保留最近画面，每个新帧少一次整帧复制。独立核心进程在写入回复后回收音频缓冲，下一帧清空后复用。RGB565 按字节展开颜色，全部 65,536 个色值与原算法一致。未调整画质、跳帧、时钟或核心选项。
- Apple M5、macOS arm64、Release，对比 `08c1577`。用相同本地测试 ROM 运行进程内 `run_frame` 和 `frame_into_rgba`，每轮预热 60 帧，采样 600 帧，取 7 轮各自中位数的中位数。下表单位为微秒，不包含 UI 呈现、限帧等待或进程间通信。XRGB8888 原地转换在 NES 上比基线慢，已撤回。

| 核心 | 优化前 | 优化后 | 耗时降幅 |
|---|---:|---:|---:|
| FCEUmm（NES） | 107.67 | 106.25 | 1.3% |
| Gambatte（GB） | 56.71 | 53.58 | 5.5% |
| mGBA（GBA） | 28.83 | 24.13 | 16.3% |
| Snes9x（SNES） | 205.75 | 196.96 | 4.3% |
| Genesis Plus GX（Mega Drive） | 230.38 | 221.88 | 3.7% |
| Beetle PCE（PCE） | 375.50 | 355.83 | 5.2% |

- `cargo test --locked` 共 382 通过、0 失败、61 忽略。单独运行 9 项集成测试均通过，覆盖 26 个动态库加载及 ABI 检查、六个软件核心模拟线程出帧、存档往返及独立进程出帧（各 121 帧）。
- 可用 `cargo test --release -p retrobox-emulator --lib benchmark_software_frame_conversion -- --ignored --nocapture` 单独测量软件帧转换。硬件渲染核心的后续验证见上节。

## 桌面 Beta 版本与正式发布门禁（2026-12-27）

- OPS-002 后续修复。首轮 `b8542e0` 的版本比较基线为 `0.3.0`，后续应用基线调整为 `0.3.1`。三端打包注入完整 SemVer，设置、关于和更新器使用同一版本。新配置按构建选择频道，保留已有设置。默认 Beta 源比较签名预发布与正式版，稳定源拒绝预发布。详见[发布计划](./desktop-release-readiness-v1.0.md)。
- 发布工作流校验版本、频道、公私钥匹配和程序内置元数据，签名清单覆盖六个安装文件。正式版额外依赖同提交三端常规 CI，创建草稿后人工验收公开。
- 本地 `cargo test --locked` 380 通过、0 失败、60 忽略。临时公钥编译 `0.3.1-beta.2`，验证正确参数通过，错版本和错公钥失败，更新器 5 项通过。发布脚本 4 项通过，模拟 stable 标签和手动 Beta 两种路径的六包签名与缺包阻断通过，actionlint 通过。未触发远端发布，真实包升级、草稿与回滚仍待验收。

## Metal Flow 插帧抖动、拖影与边缘闪烁系统性修复（2026-12-27）

- **节律识别、宿主去重联动与高刷定时器稳定化**：更新 [resource.rs](../crates/retrobox-video/src/enhance/resource.rs)、[runtime.rs](../crates/retrobox-emulator/src/runtime.rs)、[cadence.rs](../crates/retrobox-video/src/enhance/cadence.rs)、[pipeline.rs](../crates/retrobox-video/src/enhance/pipeline.rs)、[graphics/mod.rs](../crates/retrobox-app/src/graphics/mod.rs)、[profile.rs](../crates/retrobox-app/src/graphics/profile.rs)、[presenter.rs](../crates/retrobox-app/src/graphics/presenter.rs) 与 [sync.rs](../crates/retrobox-app/src/bindings/sync.rs)。`FrameMeta` 新增 `host_dup_frames` 回传被呈现层去重跳过的重复帧计数，配合 `observe_fingerprint_with_seq_dups` 精确区分「工作线程背压丢帧（不污染 60fps 估计）」与「Cemu 60Hz 输出下的 30 FPS 游戏重复帧（准确锁定 `30.0 FPS -> 4× Metal Flow · 120Hz`）」；在 `nominal_fps >= 22` 时屏蔽 `>55ms`（`<18.2 FPS`）加载页/切换停顿样本并将频率下限抬升至 `20.0 FPS`，解决游戏启动/读档期曾锁死 `15 FPS` 导致插帧仅产出 `~60 FPS` 且队列频繁清空丢关键帧的问题。另修复主循环每 4ms 重置 `SingleShot` `pace_timer` 的重臂问题（仅在 `!pace_timer.running()` 时启动），且在入队延后呈递或等待 `tail_due` 时抑制 `repaint` 二次重复刷新。
- **Metal 光流金字塔、边缘解遮挡与恒定锐度合成升级**：重构 [apple_bridge.m](../crates/retrobox-video/src/enhance/macos/apple_bridge.m)（并同步收紧 [enhance.wgsl](../crates/retrobox-video/src/enhance/portable/enhance.wgsl) 极高误差回退），保留 `L2/L1/L0` 三级抗混叠 Luma+色度金字塔并在高分辨率（`>=1920` / `>=1200`）自适应限制 `L2 <= 960×540` 降本提速；降低极微运动先验偏置（`0.0001f`）防止平坦植被/山岩撕裂；`fi_flow_smooth` 改为邻域色彩一致性共识（`consensus_v`）离散离群点剔除；`fi_warp_and_present` 移除草地无约束像素级切换（仅在 `mv_edge >= 2.5` 且候选切实达成 `raw_occ < 0.16 && score < err_orig * 0.80` 时切向量）、增加静止 UI 判定保护 HUD 图标/红心/文字、结合前后端点流一致性（`d0 - d1`）与宽域散度（`fstep6`）单边剔除角色解遮挡区拖影、采用主关键帧置信偏置权重配以适度局部对比度恢复（`crisp_clamp_fast`）消除半程插值帧锐度衰减导致的亮暗脉冲闪烁，并在高清桌面分辨率（`w >= 640 && h >= 400`）对独立曲面 CRT（`effect 10`）执行单 pass 内联采样避免二次双线性重采样模糊（小尺寸与双屏仍走标准后置 `rb_spatial_display` 以严格对齐像素对照合同）。
- **IOSurface 环池防覆盖与实机连拍验证**：[apple_bridge.m](../crates/retrobox-video/src/enhance/macos/apple_bridge.m) 将零拷贝输出池扩至 16 槽（`CFGetRetainCount(s) <= 1` 判闲），[macos_shell.m](../crates/retrobox-app/src/macos_shell.m) / [macos_shell.rs](../crates/retrobox-app/src/macos_shell.rs) 扩至 32 个 GL 槽位，并通过 `upgrade_in_event_loop` 触发 `flush-display` 零延迟唤醒。重编 `target/RetroBox.app` 在《塞尔达传说：旷野之息》（1920×1080 内渲染 → 2560×1440 MetalFX + CRT 曲率，`120Hz`）海拉鲁初始台地实机运行 `ScreenCaptureKit` 120Hz 旋转视角连续抓拍验证：`PerfHud` 稳定识别 `30 FPS -> 4× Metal Flow · 120Hz`（静止达 `118.6 FPS`），插帧 GPU 耗时压降至 `4.1–5.6ms`，关键帧与中间插值帧草地梯度保持在 `40.2–43.3` 无脉冲闪烁，红心/小地图/「初始台地」文字及林可儿轮廓解遮挡残影显著消除。
- **验证汇总**：本轮全工作区默认 `cargo test --quiet` 共 **378** 通过、**0** 失败、**60** 忽略（30 个测试结果汇总，含新增 `cadence` 加载恢复单测 `host_dup_frames_recover_30fps_from_loading_screen_stutter` 与 `macos_metal_fast_pan_and_edge_occlusion_suppresses_double_ghost`）；`--ignored` 项 `gpu_display_effects`、`enhanced_gpu_matches_cpu_reference`、`temporal_gpu_matches_cpu_across_repeats`、`metal_native_spatial_interpolates_before_display`、`native_intermediate_frames_share_one_display_history` 全部 **5** 通过、**0** 失败；`python3 prototype/scripts/check-docs.py` 通过。

## macOS 全屏游戏模式、光明力量 III Saturn 识别与平台字母排序修复（2026-12-27）

- **macOS 游戏模式支持**：在 [Info.plist](../platforms/macos/Info.plist) 声明 `LSApplicationCategoryType`（`public.app-category.games`）、`LSSupportsGameMode`（`true`）与 `GCSupportsGameMode`（`true`），并在窗口初始化启用 `set_borderless_game(true)`；重编打包并通过 `lsregister -f` 注册启动 `target/RetroBox.app` 后，macOS `gamepolicyd` 已识别 `retrobox`（`labelReason=LSSupportsGameMode (Info.plist)`）并在进入全屏时授予 `FullScreenGrant`、`ConsoleModeGrant` 与 `Game mode status is now on.`。
- **macOS 独占全屏原生标题栏/菜单栏遮挡修复**：更新 [macos_shell.m](../crates/retrobox-app/src/macos_shell.m)、[macos_shell.rs](../crates/retrobox-app/src/macos_shell.rs) 与 [window_shell.rs](../crates/retrobox-app/src/window_shell.rs)，增加 `RbFullscreenObserver` 监听全屏进出与激活事件，统一应用 `NSWindowTitleHidden`、`titlebarAppearsTransparent = YES`、`NSWindowStyleMaskFullSizeContentView`、隐藏原生系统红黄绿窗口按钮，并在全屏时隐藏 Dock 与系统菜单栏、退出全屏时恢复 `NSApplicationPresentationDefault`；已随 `-Wall -Wextra -Werror` 编译打包验证，实机全屏顶部快捷栏不被遮挡待交互视觉复核。
- **无 `.cue` 光盘 `.bin.zip` 识别与《光明力量 III》运行修复**：更新 [disc.rs](../crates/retrobox-domain/src/platform/disc.rs)、[profiles.rs](../crates/retrobox-domain/src/platform/profiles.rs) 与 [mod.rs](../crates/retrobox-domain/src/platform/mod.rs)，支持流式读取 `.zip` 内 `.bin`/`.iso`/`.img` 前 64 KiB 识别 `SEGA SEGASATURN` / `SEGADISCSYSTEM` / `SEGA SEGAKATANA` / `PLAYSTATION`（普通街机 `.bin` 仍保留 `arcade`）；同步更新 [core.rs](../crates/retrobox-emulator/src/libretro/core.rs) 与 [core_process.rs](../crates/retrobox-emulator/src/core_process.rs)，为纯镜像 `.zip` 自动按扇区同步头合成 `.cue`（`MODE1/2352` / `MODE2/2352` / `MODE1/2048`）并配置解压超时。应用启动预热已将 `library.tsv` 中《光明力量3剧本1 王都巨神[简].bin.zip》与《光明力量3剧本3 冰壁邪神宫[简].bin.zip》自动迁移至 `saturn`，[smoke.rs](../crates/retrobox-app/tests/emulator/smoke.rs) 中 `--ignored` 用例 `saturn_bin_zip_detects_synthesizes_cue_and_renders` 对两盘实测均出帧通过（`GS-9175` / `GS-9203`，`Beetle Saturn@v1.32.1`，`dims=(330, 224)`、`frames=10`）。
- **平台类型按英文字母排序**：更新 [library_presenter.rs](../crates/retrobox-app/src/library_presenter.rs) 与 [bindings/mod.rs](../crates/retrobox-app/src/bindings/mod.rs)，新增 `ordered_profiles_alphabetical()` 按展示名称不区分大小写字母序统一排序首页平台卡片与游戏库/收藏页平台筛选芯片（含启动初始化路径）。
- **验证汇总**：本轮默认 `cargo test --quiet` 共 375 通过、0 失败、60 忽略（含新增单测 `zip_disc_bin_only_sniffs_saturn_without_breaking_arcade_zip`、`extract_zip_disc_synthesizes_cue_for_bin_only_saturn_zip`、`ordered_profiles_are_strictly_alphabetical_by_display_name`），`python3 prototype/scripts/check-docs.py` 文档链接校验通过。

## 桌面最大化圆角（2026-12-29）

无边框窗口最大化后保留 14px 圆角与描边，独占全屏使用直角。Slint 窗口切换快照与 OpenGL 遮罩测试通过。cargo test 共 536 通过、0 失败、98 忽略。

## 同一模拟器核心跨构建恢复即时存档（2026-12-29）

- 手动槽 0–9 和自动槽 99 允许同一 Libretro 库跨构建尝试载入。保留游戏、平台、槽位、摘要和核心名校验，由核心决定是否接受数据。桌面跨版本写回时将旧档及原始元数据单独备份，后续普通退出不会滚动替换这份备份。默认的隔离进程启动读档失败时停止启动，避免空进度覆盖旧档。
- Mupen64Plus-Next 冷启动直接加载同版本自动档失败，先执行一帧后可读回。游戏中手动读档不预跑。
- macOS 独立测试目录使用本机自动槽副本，按实际槽位读取、兼容判定、隔离核心载入、运行 30 帧并重新序列化。首批 15 个平台 20 份均成功，其中 8 份来自不同构建。补测更新后的街机、Saturn 和新增 DC 档也成功，共覆盖 21 款游戏。未核对每份游戏的具体剧情进度。cargo test 536 通过、0 失败、98 忽略。尚未在 Android 设备验证跨版本恢复。

## 桌面显示与游戏详情复测（2026-12-29）

- 《荒野之息》实机展开 Mods 和 FPS++，列表滚动后可见子选项。760×480 界面测试点击第 24 项，收起到 3 项后能点击首项。性能主卡、帧时间和趋势使用前端实际呈现的非生成帧计数，停止使用模拟步数。插帧保留手动开关，标为 Beta 并提示不建议开启。
- 《零》详情无联机入口，CRT 显像管强度 65% 调到 70% 仍显示原预设，取消预览。联机入口按游戏路径与平台匹配联机配置，焦点跳过不支持项。自动化覆盖 NES 入口、预设调参及读档、插帧与关键帧分类。cargo test 共 534 通过、0 失败、98 忽略。

## 桌面 Wii U 图形包

- 暂停 → 图形包 / 核心选项默认显示可折叠的 Cemu 目录，支持搜索、手柄分类切换和调整 Cemu 上报的开关与预设。V2 金手指选项单独标注。调节由核心工作队列执行，结果回投更新单行。
- [核心子进程](../crates/retrobox-emulator/src/core_process/graphic_packs.rs)在 Wii U 存档根目录的 `graphic-pack-options/` 按基础 Title ID 保存选择，无法识别时使用游戏路径摘要。下次启动游戏时通过核心选项恢复，已移除的预设回退到默认值。重置核心选项同时清除本游戏的选择。
- 验证覆盖 V2 选项注册、失效预设、跨游戏隔离、重置、鼠标与手柄导航。本机 Cemu ABI 与 Metal 选项专项测试通过。`cargo test --locked --offline --workspace --no-fail-fast` 共 530 通过、0 失败、98 忽略（已修复联机模块 `coordinator_wake_retains_early_notification_and_coalesces` 用例 `mpsc::Receiver::recv()` 抢占 `thread::unpark` 令牌的偶发超时）。
- 2026-12-29 macOS 开发版界面验收。三款游戏均可从暂停直接进入图形包。《风之杖 HD》展开和收起 Graphics，含 Resolution 和 Shadow Resolution。《零》展开 Mods 可见 60FPS。《荒野之息》展开 Graphics 可见已开启和 Full HD 预设。核心 1920×1080，窗口 MetalFX 2560×1440，最大化与独占全屏均为 3024×1702，与当前窗口物理宽度 3024 一致。3456 像素宽和 5K 由尺寸计算测试覆盖。本次 cargo test 532 通过、0 失败、98 忽略。
- 2026-12-29 日版实机核心加载，按 Cemu 虚拟路径去重，《荒野之息》40 个路径 / 135 项设置，《风之杖 HD》11 / 34，《零 ～濡鸦之巫女～》7 / 12。分组来自启动阶段匹配的 rules.txt，未匹配项回退到其他。搜索显示匹配项的父级。
- Apple M5、Metal、《荒野之息》v208 + DLC，独立存档初始台地固定视角，内部 3×、FPS++ 60，比较原核心和 08 空闲等待补丁。每组从首帧后第 35 秒起采 16 秒，记录 Cemu Game FPS 和 worker 的 proc_pid_rusage 能耗差值，未包含前端 MetalFX，也不代表整机功耗。
  - 图形包 1920×1080，实收同尺寸。平均 59.91 → 60.01 FPS，补丁后 59.7–60.2，CPU 268% → 211%，每秒进程能耗均值 9.34 → 7.23 J。
  - 图形包 3200×1800，实收同尺寸。平均 51.36 → 49.76 FPS，CPU 272% → 237%，每秒进程能耗均值 7.70 → 5.66 J。该档未满足 60 FPS，待验收其他场景和长时间稳定性。
- 2026-12-28 实测《荒野之息》日版 v208 + DLC，Apple M5、Cemu Metal、独立存档副本、核心内部倍率原生。通过 RetroBox 子进程接口调整图形包，退出后用新进程读回开关和预设。初始台地同一存档静止视角，按输出帧尺寸与 Cemu Game FPS 连续 10 次采样，默认 1280×720 平均 29.76 FPS，首次重启 1920×1080 + FPS++ 20 档平均 20.0 FPS，再次重启 1920×1080 + 60 档平均 60.0 FPS。移除测试设置后恢复默认。该轮未覆盖桌面菜单点击、战斗或长时间运行。
- 桌面界面复测使用工作区开发版和日常游戏库。在暂停 → 核心选项 → 图形包中开启 Graphics、选择 1920×1080 (Full HD)，开启 FPS++ 并选定 60FPS Limit。退出至首页再启动同一日版游戏，两项开关与预设均保留。性能面板显示内渲染 1920×1080、插帧未开启、60.0 FPS 直出。
- 待完成：自定义包替换、内部倍率联动及 Windows/Linux 实机复测。

## Wii U 汉化包与 Mod 按需挂载（2026-12-26）

- 新增 [wiiu_mods.rs](../crates/retrobox-emulator/src/wiiu_mods.rs)：自动识别 Wii U 标准 Graphic Pack（`rules.txt`）、SDCafiine（`sdcafiine/<16位TID>/[子Mod]/{content,aoc,code}`）、同级裸 `content/`/`aoc/` 覆盖目录以及包含上述结构的 `.zip` 归档，跳过 `.exe` 补丁器与本体/Update/DLC 目录；首次扫描到某个游戏仅有唯一 1 个汉化包/Mod 时默认开启，多包时默认不自动勾选以避免冲突。
- 启动期在 `cache/wiiu-mods-stage/` 零拷贝生成轻量 `rules.txt`（带递增 `fsPriority`）与目录软链（`.zip` 按需缓存解压），通过 `RETROBOX_WIIU_MOD_PATHS` 透传给独立核心子进程并在退出时清理；新增 [cemu-libretro-06-runtime-mods.patch](../prototype/scripts/cemu-libretro-06-runtime-mods.patch) 接入三端构建脚本，macOS 本地已增量重编并签名 `platforms/macos/cemu_libretro.dylib`。
- 持久化至 `app-prefs-v1.json` 的 `wiiu_game_mods`（按 16 位基础 Title ID 索引）；新增 [wiiu_mods_overlay.slint](../crates/retrobox-ui/ui/pages/wiiu_mods_overlay.slint) 与 [bindings/wiiu_mods.rs](../crates/retrobox-app/src/bindings/wiiu_mods.rs)，在游戏详情抽屉与运行中暂停菜单均可打开（暂停菜单展示当前会话已挂载列表并提示修改将于重新进入游戏后生效），支持开关、上下调整覆盖优先级、手动添加外部目录/压缩包、同名文件冲突提示与 `JPja` 日版主机语言提示。
- 启动时从共享偏好读取 Mod 和端口配置，避免异步写入与启动竞争。目录扫描和冲突检测走后台队列，丢弃过时结果，按 Mod ID 更新提示。ZIP 在私有目录解压完成后再发布，设置 65,536 项、2 GiB 解压上限和 1 MiB 规则文件上限。失败时清理暂存，递归扫描跳过符号链接循环。另在桌面入口与独立核心子进程加入 Unix `raise_nofile_limit()`，修复 macOS `open`/Finder 默认 `RLIMIT_NOFILE=256` 导致《旷野之息》NUS 本体+更新+DLC 打开超 350 个 `.app` 文件触达 `EMFILE` 从而报错 `status 2` 的问题。
- 本轮默认 `cargo test` 共 372 通过、0 失败、59 忽略（含新增 `unix_raise_nofile_limit_ensures_headroom_for_wiiu_nus` 与 7 项 `wiiu_mods` 核心单测）；`cemu_core_exposes_metal_gpu_api_and_passes_abi` 与 `ulimit -S -n 256` 受限环境下的 `wiiu_real_mods_discovery_staging_and_cemu_mount_smoke`（均 `--ignored`）实机通过，验证《旷野之息》`Sdcafiine` 简中汉化包自动发现、默认启用、软链暂存并激活 `RetroBox/Mods/...` 出帧（1280×720 Metal），《风之杖 HD》裸覆盖包识别、《零：濡鸦之巫女》`.exe` 跳过均符合预期。Windows/Linux 编译与进入游戏内中文剧情画面待交互实测复核。

## Wii U 着色器和图形管线预热（2026-12-26）

- Cemu 在首帧调用内加载缓存。Wii U 初始帧允许连续等待 20 分钟，收到缓存进度后续期，单次帧头等待上限 45 分钟。常规帧仍为 6 秒，其他平台初始帧仍为 90 秒。预热超过 1 秒后显示当前阶段、条目计数、百分比和耗时，未知总数时显示等待动画。
- Cemu 补丁 07 提供分阶段计数。修正 macOS 补丁 05 重复包含的 Metal 代码与行数。已从锁定版本验证三端补丁顺序，macOS 本地增量编译并签名，Windows 和 Linux 未编译运行。
- 预热分组 `cargo test` 363 通过、0 失败、58 忽略。测试覆盖模拟 16、44、45 分钟的预算、跨阶段帧协议、界面与暂停。另用隔离存档在 macOS 实测《荒野之息》含更新与 DLC 的冷启动和缓存重启，后者上报 8 条着色器与 4 条管线，均取得 5 帧 1280 × 720 画面。待以真实十分钟以上缓存复测。

## Wii U 键盘移动与视角（2026-12-26）

- WASD 输出左摇杆，方向键输出右摇杆，T/F/G/H 分别输出十字键上、左、下、右。Wii U 关闭十字键到左摇杆的回退，其他平台不变。键盘视图提供三组独立改键入口。
- Slint 组合键与 Libretro 回调分别验证 W + ↓ 同时产生左摇杆向上和右摇杆向下，十字键掩码为零。另测自定义摇杆键、端口选择、物理轴混用和反向同时按下。未做游戏内实测。

## 键盘与手柄设置（2026-12-26）

- 「应用于」支持直接选择界面导航或 28 个游戏平台。对照表并列显示手柄和键盘，点击对应列即可改键。暂停面板锁定当前核心，可用方向键和确认键改键。
- 新键已被其他动作使用时先预览两项变化，确认后才更新运行时并异步保存。按原键或取消不会写入。重置和 PlayStation ○ / × 互换均限定当前设备类型，保留其他设备映射、体感和端口配置。
- 新增绑定回调及 Slint 回归覆盖交换前后状态、重置保留项、平台选择、鼠标点击对照表和暂停改键。软件渲染核查 760×480、1000×620 与 1280×720。实体手柄采集与多设备切换仍待实测。

## 键盘与手柄输入回归（2026-12-26）

- 输入改动单独执行 `cargo test`，343 通过、0 失败、51 忽略。
- 同一动作的多个键独立记录按下状态。失焦、暂停和重置时释放直通键，清空本地模拟线程与独立核心子进程的端口缓存。同步清空未采样的触笔点击和位置，单独取消触控时保留按键。
- 四个端口分别保留两次轮询间的短按。模拟线程合并多次输入时，数字键保留至下一次采样，摇杆取最新值。同一键在一次采样前连续点按多次会合并为一次。
- 菜单按映射后的方向动作处理键盘连发。手柄按设备和控件跟踪方向，摇杆回中不会取消十字键。空闲菜单每秒检查首只手柄接入。
- 新增无头回归覆盖键盘别名、改键连发、短按与暂停组合键、摇杆阈值、子进程松键队列和端口清空。

## 双屏核心着色器验收（2026-12-26）

- NDS、3DS、Wii U 已开放 10 种新增效果，沿用原来的默认值和用户配置。柔光 CRT、复合视频、曲面显像管与模拟录像带依据[分屏矩形](../crates/retrobox-video/src/graphics/regions.rs)限制后处理采样，布局无法识别时旁路这四项并提示。切换同尺寸主副屏时重置动态效果历史。曲面按各屏独立变形，输入使用实际输出帧的局部坐标逆映射。
- macOS Apple M5 使用临时系统与存档目录，分别运行 [dual_screen_shader](../crates/retrobox-app/tests/emulator/smoke.rs)。真实核心输出彩色帧后，同一画面分别走基础 wgpu 和原生 Metal 空间超分路径，对照关闭效果的 RGB 输出。每组检查 GPU 标志、输出尺寸和像素变化。强度 85%，普通效果分别使用 1× 和 1.5×，荫罩与 RGB 点阵均为 2.1×。慢响应 LCD 与荧光余辉用黑场和游戏帧的明暗切换验证。合计 440 次对照通过。

| 核心 | 真实帧布局 | 布局组合 | 两条路径合计 |
|---|---|---:|---:|
| melonDS | 上下、左右及各自反序，单上、单下，两种混合布局 | 8 | 160 |
| Citra | 上下、单屏、大小屏和左右，每种分别选 Top 与 Bottom | 8 | 160 |
| Cemu | TV、GamePad、左右、上下、画中画、Both Screens | 6 | 120 |

- 本次分组验证 `cargo test` 共 359 通过、0 失败、58 忽略。另跑 6 项 GPU 测试全部通过，包含 wgpu 和 Metal 的高对比边界与 CPU 参考逐通道对照。核心测试还检查了触屏中心坐标和按下、释放 RPC，单测覆盖黑角、留白、裁剪和偏心点。单独复跑 Citra 原有布局切换测试通过。
- **待完成** Citra 在游戏启动过渡中快速切换单屏曾出现子进程 `EXC_BAD_ACCESS`，另一款游戏在启动输入后出现内存读取错误。保留上屏再下屏的测试顺序，在上屏有效帧后再运行 60 帧通过，此等待只用于测试。仍需定位核心稳定性问题，复核实体触控落点、非标准布局、Windows / Linux 和长时间帧率。

## NDS 主/副屏快捷切换（2026-12-26）

- [游玩顶栏](../crates/retrobox-ui/ui/pages/playing_page.slint)和[暂停菜单](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint)新增 NDS 主/副屏切换。保留 L2 原有映射，直接操作 melonDS 的 `melonds_screen_layout`，按核心实际提供的模式循环。仅上屏时不传递触控，切换时清空触笔和待发点击。单屏及横向布局不再套用上下双屏的中线分割。
- 回归测试覆盖顶栏、暂停菜单点击与焦点、布局循环、缺项、触控过滤和屏幕分割。另运行 `nds_screen_layout_switches_live_in_worker`，1 通过、0 失败。使用临时固件和存档目录，同一 melonDS 子进程依次输出上下双屏 256×384、大上小下 772×384、主屏 256×192、副屏 256×192、左右双屏 512×192，并回到上下双屏。副屏选项在暂停时写入，恢复后检查帧尺寸。
- **待完成** Windows / Linux 实机、实体手柄、各布局下实际游戏触控落点复核。

## 显示着色器扩展 A/B/C 批（2026-12-26）

- [显示着色器扩展计划](./shader-effects-plan-v1.0.md)首批已接入“画面与着色器”。GB 四色与琥珀单色支持 1×，街机荫罩与掌机 RGB 点阵从超过 2× 开始渐入，3× 达到设定强度。沿用配置分层、旧编号与平台默认值，未知编号按关闭显示。
- 基础与增强路径共用新增 WGSL 运算，Metal 和 CPU 实现相同公式。修复增强 WGSL 采样坐标类型导致的编译失败，逐输出帧判断 GPU 是否已处理，暂停时切换效果重新输出关键帧，浮层按变化行刷新。
- B 批新增柔光 CRT、复合视频、曲面显像管。基础和增强 wgpu 在最终输出后执行同一份 [WGSL](../crates/retrobox-video/src/graphics/spatial.wgsl)，按需复用单个暂存缓冲与绑定组。Metal 在同一命令缓冲内合成，可直接写入 IOSurface。CPU 回退在显示工作线程执行。曲面触控按当前帧参数还原源坐标和裁剪，黑边拒绝点击。双屏核心的布局验证与开放范围见上节。
- C 批新增慢响应 LCD、荧光余辉和模拟录像带。独立显示时钟按插帧相位分配时间，源画面重复时继续计算，暂停时冻结。快进、切换游戏、读档、效果或尺寸变化后重新起算。启用“减少动态效果”会旁路整个录像带效果。wgpu 复用上次输出，Metal 使用独立历史缓冲，CPU 在显示工作线程回退。
- 本机 macOS 另运行 `cargo test -p retrobox-video -- --ignored gpu_display_effects enhanced_gpu_matches_cpu_reference metal_native_spatial_interpolates_before_display temporal_gpu_matches_cpu_across_repeats native_intermediate_frames_share_one_display_history`，5 通过、0 失败。覆盖面板循环与保存、曲面触控与裁剪、同时间戳冻结、快进与重置、重复帧衰减及录像带复现。Metal 原生 64×64 移动色块序列中，B/C 批的插帧及关键帧与 CPU 参考结果逐通道差异 ≤2/255。另用内置测试卡与移动图形输出 360 帧基础 GPU 对照视频。
- Apple M5 短测采用基础 wgpu 工作线程，320×240 → 1920×1080，最近邻，强度 75%，关闭和三种效果轮换。每种每轮预热 15 帧后计 120 帧，共三轮。提交至接收 RGBA 的 p95 三轮中位值分别为关闭 4.04 ms、柔光 CRT 6.51 ms、复合视频 5.29 ms、曲面显像管 5.30 ms。计时包含队列与回读，未计 Slint 呈现。该尺寸下每个使用空间效果的 wgpu 渲染器额外缓存一个 7.91 MiB 输出缓冲。
- C 批在相同尺寸与强度下按效果连续运行，每轮调整测试顺序，每项预热 15 帧后计 120 帧。三轮 p95 中位值为关闭 5.37 ms、慢响应 LCD 5.36 ms、荧光余辉 6.69 ms、模拟录像带 6.92 ms。测试期间另有编译和测试进程，短测仅供参考。1080p 下 Metal 的 LCD 与余辉共用一份 7.91 MiB 历史缓冲。
- **待完成** 三端实机游戏、旋转与多屏边界、真实触控及稳定帧率长测，重点复核高分辨率动态效果、柔光 CRT 帧耗时和 CPU 回退成本。

## Vulkan 前端 1 帧异步流水线回读（PS2 等全 Vulkan 核心加速，2026-12-26）

- **瓶颈定位**：Apple M5 实机采样《旺达与巨象》（`pcsx2_libretro` 2× `1024×896`）显示主线程 43% 时间耗在 `VulkanFrontend::readback_into` 同步 `vkWaitForFences`，导致 CPU（`retro_run`）与 GPU（MoltenVK 渲染）串行。
- **优化实现**（`crates/retrobox-video/src/vulkan_frame.rs`、`crates/retrobox-video/src/vulkan_frontend/readback.rs`）：共享队列且 `slots >= 2` 时启用 1 帧异步双缓冲回读——本帧提交 `vkCmdCopyImageToBuffer` 至当前槽位后，立即回收并拷贝上一帧已在 GPU 并行完成的槽位；首帧与分辨率切换仍同步等待保证即时可见。对 PS2 / GC / 3DS / PSV / N64 / Dreamcast 等全部 Vulkan 核心生效。
- **实机对比**（`ps2_sotc_2x_perf_bench`，默认 `ignored`，《旺达与巨象》第 1500–2100 帧 3D 场景）：
  - 2×（`1024×896`）：平均 **17.26 ms → 9.99 ms**（57.9 → 100.1 FPS），P50 **21.49 ms → 11.40 ms**，P95 **25.97 ms → 14.29 ms**。
  - 1×（`512×448`）：平均 **13.94 ms → 8.30 ms**（71.7 → 120.5 FPS），P50 **17.10 ms → 9.33 ms**。
  - 3DS 1×/2×/4× 实时切换回归 `citra_3ds_resolution_factor_4x_live_smoke` 同步复验通过（7.53 s → 5.66 s）。

macOS arm64 本次工作区测试 **333 通过，0 失败，51 忽略**。

## 3DS 内部分辨率实时切换防闪退与「画质与着色器」接入（2026-12-26）

- **Citra Vulkan 分辨率切换崩溃修复**（`prototype/scripts/citra-libretro-resscale.patch`，已接入三端构建脚本）：
  1. `SlotVector::is_valid` + `RasterizerCache::FlushRegion`：切换 `citra_resolution_factor` 触发 `UnregisterAll() -> FlushAll()` 时，跳过 `dirty_regions` 中已注销回收的悬空 `surface_id`，避免 `vkCmdCopyImageToBuffer` 解引用已销毁的 `MVKImage`（`SIGSEGV`）。
  2. `Surface::~Surface` / `Surface::ScaleUp` / `Surface::Download`：析构时清零 `VkImage` 句柄；`ScaleUp` 覆写 `handles[1]` 前先 `Finish()` 并释放旧视图与 `framebuffers[1]`；`Surface::Download` 的 `SCOPE_EXIT { scheduler->Finish(); }` 捕获异常，防止 `noexcept` 析构直接 `std::terminate`（`SIGABRT`）。
  3. `LibRetro::Vulkan::Swapchain::Destroy`：持 `QueueGuard`、先 `set_image(nullptr)` + `device.waitIdle()` 再销毁 swapchain 图像，消除与前端回读的并发 UAF。
- **Vulkan 前端回读锁与 NULL 清空**（`crates/retrobox-video/src/vulkan_frontend/{queue_lock,readback}.rs`）：`set_image_cb` 支持 `NULL` 清空待回读图像；`readback_into` 将 `queue.readback()` 提前到取出 `PendingImage` 之前。新增 `set_image_null_clears_pending_image` 单测。
- **「画质与着色器」接入 3DS 内部分辨率**（`crates/retrobox-emulator/src/libretro/options.rs`）：新增 `3ds` -> `citra_resolution_factor`（`1× (400×240)` 至 `8× (3200×1920)`），自动支持界面调节、实时生效、按游戏/平台持久化与开局预写入。
- **真机回归**：`citra_3ds_resolution_factor_4x_live_smoke`（需 `RETROBOX_3DS_ROM`，默认 `ignored`）在《生化危机：启示录》上连续验证 `1x -> 2x -> 4x -> 1x -> 4x` 共 1,200 帧切换通过（零崩溃）。

macOS arm64 本次工作区测试 **333 通过，0 失败，50 忽略**。

## 静态官网（2026-12-27）

- 官网支持黄昏与月夜场景、掌机倾斜和换色、实体按键式切图、方向键与触屏滑动。9 张截图可预览原图、CRT 和 LCD 网页效果。28 个平台支持按分类、名称和核心组合查询。README 顶部徽章、图标与主截图直达官网。
- 本地 Edge 验证 320 至 1920 像素共 12 种视口无横向溢出，另测触屏滑动、放大预览、滤镜、配色、夜景、搜索与空结果恢复、手机菜单、暂停及系统减少动态效果偏好。

- RC1 的 [README](../README.md) 和官网下载区已同步三端六个安装包、升级提示、PS Vita 固件说明及[性能实测](core-performance-soak-v1.0.md)。六个公开链接均可访问，响应大小与发布记录一致。Edge 本地检查 320、375、390、492、760、912、1432 像素视口，页面无横向溢出。

- [官网](index.html) 复用 9 张界面截图，提供 28 个平台分类、截图放大与键盘切换、常见问题和源码入口。Edge 本地验证 320、390、768、901、1024、1440 像素宽度的导航、筛选、截图和折叠问答，覆盖直接打开与项目子路径托管。
- 补充 640 × 320 横屏验证，确认菜单可滚动、Esc 关闭后焦点回到菜单按钮，大图关闭键在视口内。发布工作流仅复制 3 个网页文件及指定的 9 张截图。
- [官网](https://oneincase.github.io/RetroBox/) 已通过 [Pages 手动发布](https://github.com/oneincase/RetroBox/actions/runs/51921050333)，线上 12 个文件与发布包逐字节一致，以上 7 种视口在线复验通过。后续更新见[官网部署说明](website-deployment-v1.0.md)。

## 图片无损压缩（2026-12-26）

- 9 张界面截图与 1 张设计稿合计由 3,489,637 字节降至 2,721,417 字节，逐图解码对比原文件，尺寸和 RGBA 像素一致。

## macOS 实机排查：键盘映射恢复、Wii U 封面与性能补丁、近 1× 超分跳过与 Ruffle 崩溃修复（2026-12-26）

- **全核心键盘映射修复**（`crates/retrobox-app/src/prefs.rs`）：`AppPrefs::keyboard_port` 原先使用 `#[serde(default)]` 导致旧配置升级写入 `null` 并默认禁用键盘；改为 `default_keyboard_port() -> Some(0)`，将 `input_schema_version` 升至 `3` 自动恢复 v2 遗留的 `None` 同时保留 v3 显式禁用。
- **Wii U WUP/NUS 内嵌封面提取**（`crates/retrobox-library/src/cover_extract.rs`）：纯 Rust 实现 AES-128-CBC + `title.tik` / `title.tmd` / FST（`00000000.app`，兼容原始与哈希簇）读取，自动提取 `meta/iconTex.{png,tga}` / `bootTvTex.{png,tga}` 并转 PNG。已在本地 3 款加密 NUS 游戏实测回填，并在 `wiiu_real_folder_dedup_and_addon_launch_smoke` 中补充真机封面断言。
- **核心预热超时与错误透传**（`crates/retrobox-emulator/src/core_process.rs`、`log_shim.c`、`libretro/callbacks.rs`）：首帧预热超时由 `25s` 提至 `90s` 并持续至首张有效视频帧到达，避免大型着色器缓存冷加载触发 `WouldBlock`；将 `RETRO_LOG_ERROR` 写入 `last_core_message`，在核心请求关闭时直接展示真实报错。
- **Cemu macOS ARM64 性能补丁**（`prototype/scripts/cemu-libretro-05-macos-perf.patch`）：① `MetalRenderer` 改用 3 槽 `IOSurface` 异步提交（仅复用 2 帧前旧槽位时 `waitUntilCompleted`）；② `host_fiber.c` 新增 Apple ARM64 用户态汇编纤程切换（消除每次 PPC 纤程切换的 4 次 `ucontext` 系统调用）；③ `CemuLibretro.cpp` 在 `__APPLE__` 下将无交换帧等待预算收紧至 60%（~10ms），消除 30fps 游戏因 `semaphore_timedwait` 唤醒抖动导致的 ~50.2 FPS 掉速。实机验证《荒野之息》`retro_run` 稳定 60Hz 满速，CPU 占用显著下降。
- **近 1× 分辨率跳过超分**（`crates/retrobox-video/src/enhance/pipeline.rs`）：当目标输出相对内渲染放大不足 5%（如 `2560×1440 → 2560×1441`）时自动关闭超分阶段，避免全 3D 核心白耗 MetalFX 预算。新增 `near_native_scale_skips_super_res_stage` 回归测试。
- **Flash / Ruffle `SIGBUS` 修复**（`crates/retrobox-emulator/src/libretro/env.rs`）：`ENV_SET_INPUT_DESCRIPTORS` 增加端口/设备/索引/ID 合法性边界检查，防止 `rust_libretro` 无 NULL 哨兵描述符表越界解引用崩溃。新增 `env_set_input_descriptors_stops_on_unterminated_garbage_entry` 回归测试并在真机 SWF 上验证消除 `SIGBUS`。

macOS arm64 本次工作区测试 **332 通过，0 失败，49 忽略**。

## QA-004 Linux EGL 显示连接生命周期（2026-12-26）

桌面作业 160504571948 在共享 GL 上下文创建时偶发失败。默认 EGL display 为进程共享，探针和会话只释放各自的 surface 与 context，避免误终止其他线程的显示连接。新增交错释放后创建共享上下文回归，Linux CI 将以四线程重复运行 5 轮。Linux x86_64 视频测试目标交叉检查与工作流语法检查通过，实跑以远端作业为准。

macOS arm64 本次工作区测试 **329 通过，0 失败，49 忽略**。

## OPS-001 三端桌面、核心与打包复验（2026-12-26）

- [桌面 CI 51901513261](https://github.com/oneincase/RetroBox/actions/runs/51901513261) 在 `bf5f538` 通过。按各作业的 Cargo 汇总，macOS 329 通过、0 失败、49 忽略，Linux 323 通过、0 失败、47 忽略，Windows 315 通过、0 失败、45 忽略。[桌面 CI 51906430026](https://github.com/oneincase/RetroBox/actions/runs/51906430026) 在 `efa5c74` 再次全绿。
- [macOS 核心与打包](https://github.com/oneincase/RetroBox/actions/runs/51901512561/job/160465835596)及 [Windows 核心与打包](https://github.com/oneincase/RetroBox/actions/runs/51901512561/job/160465835573) 在 `bf5f538` 通过。Windows 图标导出和安装包检查通过。原生音频和手柄初始化移出无设备逻辑测试后，访问冲突未再出现。仍需在真实硬件验证。
- 同轮 Linux 在 Dolphin 缺少 GLIBCXX_3.4.31 时失败。[Linux 单独复验](https://github.com/oneincase/RetroBox/actions/runs/51906430707/job/160481464329) 在 `efa5c74` 通过，覆盖 Jammy 运行库、28 项配置及 26 个库、AppDir、Xvfb 启动和两种打包格式。三端均已上传核心包与分发验证产物，未创建正式发布。

### 待完成

- 在 Windows 验证 WCS 实际窗口输出和系统自动颜色管理，补测外接屏换屏、Android 广色域实体设备及完整游戏长局帧率。

真实设备 HTTPS 同步与系统凭据故障、物理音频和手柄回归、真实封面库冷启动、多平台合法游戏长稳及真实安装、签名升级与回滚仍需独立验收。

## OPS-001 Linux Dolphin C++ 运行库（2026-12-26）

Linux 作业 160465835228 在加载 Dolphin 时缺少 GLIBCXX_3.4.31。改为从 Jammy 工具链仓库提取运行库与许可，核验 glibc 上限并逐个检查依赖，AppDir 内携带相同运行库。分平台重试与全量验证分开，避免取消其他平台。待 Linux CI 复验。

macOS arm64 本次工作区测试 **329 通过，0 失败，49 忽略**。

## QA-002 合成 NES 十分钟长稳验收（2026-12-26）

Apple M5、macOS 27.3。用 `cargo test --locked -p retrobox-app --test runtime_smoke synthetic_nes_ten_minute_soak -- --ignored --nocapture` 单独执行，1 通过、0 失败、0 忽略。FCEUmm 独立进程共 35,999 次帧请求，35,999 帧，音频采样值 57,500,222。每分钟 1 次存读档共 10 次，退出重开恢复成功。同步帧请求耗时 P95 为 1.666 ms、P99 为 1.765 ms。采样量不代表扬声器播放或音频无欠载。其他平台长稳和真实游戏仍待验收。

macOS arm64 本次工作区测试 **329 通过，0 失败，49 忽略**。

## 隔离无设备测试与原生音频手柄初始化（2026-12-26）

QA-004 Windows 串行回归在创建运行时的测试附近发生访问冲突。逻辑测试复用真实队列及输入状态但不打开设备。生产装配与核心探针不变，待远端复验。

macOS arm64 本次工作区测试 **329 通过，0 失败，49 忽略**。

## 保证缺字环境的游玩顶栏按钮最小宽度（2026-12-26）

Linux 运行器的 3DS 悬停条未命中固定坐标。给菜单和分屏按钮设置最小命中宽度，保留长文本自适应与真实点击断言。

macOS arm64 本次工作区测试 **329 通过，0 失败，49 忽略**。

## OPS-001 核心缓存提前到应用打包前（2026-12-26）

三端在全量核心通过加载探针后保存构建缓存，避免打包失败时丢弃已验证的动态库。上传产物与分发检查仍在打包验证后执行。工作流 YAML 解析通过。

macOS arm64 本次工作区测试 **329 通过，0 失败，49 忽略**。

## SYNC-009 HTTPS 双客户端与进程重启验证（2026-12-26）

运行 `python3 prototype/scripts/verify-webdav-https.py`，三个独立测试进程各 1 通过。临时 HTTPS 服务累计写入依次为 3、4、5 次。配对后发生冲突，保留本地并恢复备份。服务器写入新密文后丢弃响应，重启后成功续迁两个对象，只补写剩余的一个。旧密钥读档失败，重新配对后校验远端内容通过。该项新增 1 个需临时 HTTPS 服务的独立测试。待真实双机与系统密钥库验收。

macOS arm64 本次工作区测试 **329 通过，0 失败，49 忽略**。

## 项目分析与 P0、P1 验收范围（2026-12-26）

[项目分析与改进建议](./project-analysis-and-recommendations-v1.0.md) 已从 README 链接，按 926f8dc 记录架构、风险排序与验证方法。名称统一为 RetroBox。

待完成三端桌面和核心包复测、真实双机 HTTPS 云同步、多平台代表游戏长稳、原生窗口和真实封面库性能、六种产物的实机安装与签名升级回滚验证。

macOS arm64 本次工作区测试 **329 通过，0 失败，48 忽略**。

## QA-002 合成 NES 长稳测试入口（2026-12-26）

新增可单独执行的 `synthetic_nes_ten_minute_soak`。在隔离核心进程用合成样本按约 60 Hz 发送帧请求，每分钟检查音视频输出、保存和恢复，最后重启核心读回。依赖本机 FCEUmm，新增 1 项环境测试默认忽略，原有忽略条件不变。待记录本次完整 10 分钟结果。

macOS arm64 本次工作区测试 **329 通过，0 失败，48 忽略**。

## QA-003 限制最近游戏排序与复制范围（2026-12-26）

按首页所需的 1 或 6 项维护有界堆，使用原始位置打破并列排序，空查询跳过无用小写副本。比对全排序，覆盖空结果、同时间同名、超大上限。沿用下节基线的 5 轮独立进程和采样方式。

| 万条索引 | 优化前 | 优化后 |
|---|---:|---:|
| 刷新 | 6.421 ms | 5.509 ms |
| 刷新至快照 | 17.855 ms | 17.096 ms |
| 四次连续查询至最终结果 | 8.431 ms | 7.077 ms |
| 进程峰值 RSS（观测） | 64.2 MiB | 62.2 MiB |
| 进程线程数峰值（观测） | 9 | 9 |

优化后打开索引 2.769 ms，聚焦 P95 为 0.003 ms，保存 2.939 ms。数据仅代表当前机器的合成索引，未覆盖实机海量封面。

macOS arm64 本次工作区测试 **329 通过，0 失败，47 忽略**。

## QA-003 游戏库规模回归基线（2026-12-26）

使用 `cargo test --locked -p retrobox-app --lib library_scale_refresh_and_search -- --nocapture`。Apple M5、macOS 27.3、Rust 1.97.1，1280×720 Slint 软件测试后端，无封面合成 TSV。独立测试进程重复 5 次，各项取中位数。聚焦耗时取每轮 100 次窗口定位的 P95，单位均为毫秒。

| 索引行数 | 打开索引 | 异步刷新 | 从刷新到首张快照 | 定位 P95 | 连续四次查询至最后结果 | 保存索引 |
|---:|---:|---:|---:|---:|---:|---:|
| 0 | 0.024 | 1.499 | 15.119 | <0.001 | 1.486 | 0.177 |
| 1,000 | 0.301 | 1.059 | 12.433 | 0.003 | 2.552 | 0.506 |
| 10,000 | 2.728 | 6.421 | 17.855 | 0.003 | 8.431 | 2.898 |

每轮按空库、千条、万条依次运行。外部通过 `proc_pidinfo` 约每 0.5 ms 采样，5 轮单测试进程最大观测 RSS 64.2 MiB、线程数 9。断言网格窗口不超过 14 行、末行可达、最后搜索结果有效、保存后重开条数一致。快照计时包含刷新，独立计算索引打开时间。测试不包含原生窗口启动、BIOS、真实图片与整机退出。性能值仅作对照，不作跨机器硬阈值。

macOS arm64 本次工作区测试 **328 通过，0 失败，47 忽略**。

## OPS-001 Windows 图标导出等待与校验（2026-12-26）

核心作业 160437718000 完成编译和暂存后在图标检查失败。构建与 CI 共用 PowerShell 脚本，等待 GUI 进程结束，核对真实退出码和新文件的 PNG 签名，成功后再替换目标文件。桌面 CI 增加带空格路径回归。待 Windows 运行器验证。

macOS arm64 本次工作区测试 **327 通过，0 失败，47 忽略**。

## 接入可续传轮换并串行调度云端操作（2026-12-26）

SYNC-009 设置页在原账户继续中断的密钥迁移。轮换与启动前探测互斥，待处理期间阻止解绑、重新配对和普通 WebDAV 同步。同步与备份恢复转入固定后台队列，原生目录还原失败时报告错误。真实双机待验收。

macOS arm64 本次工作区测试 **327 通过，0 失败，47 忽略**。

## 分离 WebDAV 连接测试与凭据保存（2026-12-26）

SYNC-005 仅在显式保存成功后更新账户配置。测试新地址不复用其他账户密码，读取手动口令失败时禁止使用配对密钥回退。新增凭据读取失败和手柄触发回归。

macOS arm64 本次工作区测试 **327 通过，0 失败，47 忽略**。

## 后台装配桌面服务并限制封面和查询并发（2026-12-26）

将启动目录、BIOS、偏好、凭据、库索引读取与退出写盘移入后台。运行时保留在 UI 线程。测试队列合并与最新快照，单张封面增量回投。待完成万条库复测。

macOS arm64 本次工作区测试 **326 通过，0 失败，47 忽略**。

## 按进程生命周期和运行时职责拆分模块（2026-12-26）

保留调用接口，拆出 IPC、子进程、共享内存、进程树回收、音频与输入。两个入口分别由 4,858 行降至 2,206 行、3,044 行降至 1,432 行。合成 NES 额外测试 1 通过，子进程出帧、保存、恢复、退出正常。

macOS arm64 本次工作区测试 **325 通过，0 失败，47 忽略**。

## 为 WebDAV 密钥迁移增加可重试的两阶段提交（2026-12-26）

SYNC-009 新增轮换服务。盘点远端，暂存候选密钥并按强 ETag 写入，读回核验后再切换。回环测试覆盖仅远端槽位、写入响应丢失、账户不匹配和清单异常。设置页接入另行验证。

macOS arm64 本次工作区测试 **325 通过，0 失败，47 忽略**。

## 统一十个手动槽与详情菜单（2026-12-26）

SAVE-002 扩展手动槽至 0–9，保留旧编号、自动槽 99 与原生槽 100。验证第十槽读写、删除、左右切换。

macOS arm64 本次工作区测试 **323 通过，0 失败，47 忽略**。

## 让冲突备份和中断写入可恢复（2026-12-26）

SYNC-004 保留本地之前成对发布云端数据和元信息。读取和列表校验中断写入，拒绝错误槽位、哈希和非法备份名。覆盖恢复两代存档以及手动、自动、原生槽。历史缺少可信元信息的文件保持原样。

macOS arm64 本次工作区测试 **322 通过，0 失败，47 忽略**。

## 稳定跨字体核心选项分类命中范围（2026-12-26）

Linux 字体度量造成分类点击偏移，统一分类宽度和鼠标测试中心点，保留音频分类断言。

macOS arm64 本次工作区测试 **321 通过，0 失败，47 忽略**。

## 重复帧复用 GPU 滤镜处理标记（2026-12-26）

保持重复帧与首帧处理状态一致，避免二次 CPU 遮罩。回归校验滤镜标记和帧缓冲复用。

macOS arm64 本次工作区测试 **321 通过，0 失败，47 忽略**。

## 串行发布 Wii U 解压缓存（2026-12-26）

通过跨进程目录锁避免并发清理误删在写目录，获取锁后复查命中并无损更新标记时间。双线程提取回归 5 轮，每轮 2 通过。

macOS arm64 本次工作区测试 **321 通过，0 失败，47 忽略**。

## OPS-001 三端 CI 基线与核心库覆盖（2026-12-26）

桌面和核心构建固定 Rust 1.97.1，Windows 桌面测试改为串行并设置 8 MiB 栈以定位访问冲突。Linux Vita3K 使用 Python 3.12，已在本机使用相同生成器生成语言目录。全部脚本逐一检查，工作流 YAML 解析通过。本机额外运行 ABI 探针 1 通过，28 项配置和街机备选覆盖 26 个不同核心库。

待完成三端 CI 复验和 Windows 原生崩溃定位。

macOS arm64 本次工作区测试 **321 通过，0 失败，47 忽略**。

## v0.3 三端核心 CI 健壮化、仅打标签触发与核心产物复用（2026-12-26）

### 根因排查与流水线重构
1. **收敛为“仅打标签触发核心编译 + 跨运行复用核心”的单通道流水线（[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) / [`.github/workflows/cores-ci.yml`](../.github/workflows/cores-ci.yml) / [`.github/workflows/release.yml`](../.github/workflows/release.yml)）**：
   - [`ci.yml`](../.github/workflows/ci.yml) 仅监听 `push`（`branches: [main]`）、`pull_request` 与 `workflow_dispatch`，新增 `bash -n prototype/scripts/*.sh` 与 YAML 语法校验，绝不触发核心拉取与编译；
   - [`cores-ci.yml`](../.github/workflows/cores-ci.yml) 改为 `push: tags: ["cores-*"]` + `workflow_call` + `workflow_dispatch`（支持 `platform`、`core_filter`、`force_rebuild_cores` 与 `cores_run_id`），核心编译只在推送 `cores-*` 验证标签、由 `release.yml` 响应 `v*.*.*` 发布标签调用或手动调试时触发；
   - **三端核心缓存与独立核心包复用**：在 `macos-arm64`、`windows-x86_64` 与 `linux-x86_64` 作业均接入 `actions/cache/restore@v4` + `save@v4`（按对应平台构建脚本与 `*.patch` 哈希复用全 26 枚核心、精简 JRE、`freej2me-lr.jar`、`PPSSPP/assets`、`licenses/` 及 macOS `libMoltenVK.dylib`，经完整性校验门禁后跳过重型编译器安装与源码编译，但**仍强制跑完 28 平台 ABI 探针与包体冒烟**；验证通过后才回写缓存），同时每次全核运行上传 30 天保留的独立 `cores-{macos-arm64,windows-x86_64,linux-x86_64}` 产物，支持本地下载或通过 `cores_run_id` 在 `cores-ci.yml` / `release.yml` 间跨运行复用；
   - [`release.yml`](../.github/workflows/release.yml)（`push: tags: ["v*.*.*"]` + `workflow_dispatch`）新增 5 秒 `preflight` 凭据与文档/脚本预检门禁（在重型编译前立即校验 `RETROBOX_UPDATE_PUBKEY_B64` 与 `RETROBOX_RELEASE_SIGNING_KEY`），通过 `workflow_call` 复用 `cores-ci.yml` 并限定下载 `pattern: release-*`（不污染正式 GitHub Release 附件），完成 6 产物校验与 `release-v1.json` 签名发布；同步精简更新 [`README.md`](../README.md) 聚焦 v0.3.0 特性、快速开始与标签/核心复用说明。
2. **修复三端核心编译隐性失败与下载产物权限恢复（[`build-cores-macos.sh`](../prototype/scripts/build-cores-macos.sh) / [`build-citra-vulkan.sh`](../prototype/scripts/build-citra-vulkan.sh) / [`build-cores-linux.sh`](../prototype/scripts/build-cores-linux.sh) / [`build-cores-windows.ps1`](../prototype/scripts/build-cores-windows.ps1) / [`package-dmg.sh`](../prototype/scripts/package-dmg.sh) / [`build-macos.sh`](../prototype/scripts/build-macos.sh) / [`build-linux.sh`](../prototype/scripts/build-linux.sh)）**：
   - **跨平台通用加固与产物复用适配**：[`ci.yml`](../.github/workflows/ci.yml) YAML 检查改用 `run: |` 块标量防止单行 `#` 注释截断，[`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) 用 `compare_exchange_weak` 替代新版 Rust 已弃用的 `AtomicU32::fetch_update`；将 `clone_pinned_repo` 改为先 `--no-checkout` 检出锁定 SHA 再 `submodule sync/update`，为 `git` / `curl` / `Invoke-WebRequest` / `cmake` 配置与 `hdiutil create` 增加指数退避重试；将 `apply_patch_safe` / `Invoke-PatchSafe` 改为先 `--reverse --check` 判重、真正冲突时严格失败退出；新增 `CLEAN_CORE_BUILD_DIRS=1`（`-CleanBuildDirs`）释放 CI 磁盘；[`build-macos.sh`](../prototype/scripts/build-macos.sh) 与 [`build-linux.sh`](../prototype/scripts/build-linux.sh) 对随包 JRE 改为按常规文件检入并自动恢复 `+x` 权限，兼容直接解压 CI 上传的 `cores-*` zip 包；
   - **macOS (`macos-15`)**：修复 Bash 3.2 `set -u` 下空数组扩展报错（改用 `${arr[@]+"${arr[@]}"}`）；CI 增装 `openssl@3` 与 `glslang`（[`build-citra-vulkan.sh`](../prototype/scripts/build-citra-vulkan.sh) 前置校验 `glslang` 以便自定义 Vulkan 着色器 `vulkan_d16_to_rg8.comp` 编译为 SPV 头），对 `ruffle_libretro` 启用 `OPENSSL_STATIC=1` 消除对本机 `/opt/homebrew/opt/openssl@*` 的动态库硬编码依赖；`build-citra-vulkan.sh` 兼容任意 Homebrew `MoltenVK` 前缀重写 `@loader_path/libMoltenVK.dylib`；新增 `otool -L` 非系统动态库审计门禁与 `build-macos.sh` `STRICT_CORES=1`；
   - **Linux (`ubuntu-22.04`)**：补齐 `libssl-dev` / `libcurl4-openssl-dev`（`vita3k` 与 `ruffle` 编译依赖）、`libusb-1.0-0`（buildbot `dolphin_libretro.so` 运行库）、`libgl1-mesa-dri` 与 `xauth`（`xvfb-run` 软渲染冒烟）；修复 `llvm.sh 20` 安装后 `ld.lld` 仍指向 `lld-14` 的链接器错配（链接 `ld.lld -> ld.lld-20` 并显式传递 `-fuse-ld=lld-20`），新增 [`vita3k-libretro-ranges-contains.patch`](../prototype/scripts/vita3k-libretro-ranges-contains.patch) 在保留 `GLIBC <= 2.35`（Ubuntu 22.04 `libstdc++-12`）前提下兼容 Vita3K C++23 编译；移除 `build-cores-linux.sh` 命令行 `LDFLAGS` 覆盖避免屏蔽 `parallel-gx2` `Makefile` 的 `-shared` 规则；移除硬编码 `0.3.0` 校验并增加磁盘回收步骤；
   - **Windows (`windows-2022`)**：改用 `msys2/setup-msys2@v2` 安装 `mingw-w64-x86_64-gcc` 与 `mingw-w64-x86_64-make`（修复缺少 `mingw32-make.exe` 与旧版 MSYS2 `pacman` 密钥故障），清除全局 `MSYSTEM` 泄漏并验证 MSVC `link.exe` 优先；`parallel-gx2`（`cemu`）改经 `C:\msys64\usr\bin\bash.exe -lc` 干净跑在 `MINGW64` 下，`freej2me` 优先使用 MSYS2 工具链并静态链接 `LDFLAGS=-static -lm`；`vita3k` 与 `ruffle` 剔除 `msys64`/`Strawberry\c` 路径污染，CI 补装 `nasm` 且 `build-cores-windows.ps1` 前置校验 `nasm.exe` 供 Vita3K OpenSSL 静态配置，`vita3k` 自动拉取缺失的 `vcpkg` `builtin-baseline` 提交并显式注入 Strawberry Perl，跨分支/标签复用 `vcpkg-win-x64-ce7eba3f2e15` 缓存并默认 `VITA3K_USE_LTO=0`。

### 验证结果
- **macOS 本地脚本实测（`/bin/bash` 3.2.57）**：`FETCH_BUILDBOT=0 SKIP_JRE=1 CLEAN_CORE_BUILD_DIRS=1 /bin/bash prototype/scripts/build-cores-macos.sh ruffle` 编译完成并静态嵌入 OpenSSL，全部 macOS 核心通过 `otool -L` 非系统动态库审计。
- **28 平台 / 26 核心 ABI 探针（`cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored --nocapture`）**：**1 passed, 0 failed**（实测加载含新编 `ruffle_libretro.dylib` 在内的全部 28 平台核心）。
- **工作区检查与全量测试（`RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` + `RUSTFLAGS="-D warnings" cargo test --locked --workspace -- --test-threads=1 --quiet`）**：**321 passed, 0 failed, 47 ignored**（0 编译警告 / 0 错误）。
- **脚本与文档校验**：`bash -n prototype/scripts/*.sh` 通过、Ruby `YAML.load_file` 校验 `.github/workflows/{ci,cores-ci,release}.yml` 通过、`python3 prototype/scripts/check-docs.py`（44 份 Markdown，0 断链）通过；云端推送及 `cores-*` 标签三端流水线待推送后实时跟踪确认。

## v0.3 独立作用域输入重塑、启动/退出过渡页与 Wii U / PSV 内嵌封面完善（2026-12-26）

### 核心变更
1. **UI 与 28 核心全独立输入架构、特殊外设能力及多手柄协同**：
   - **彻底取消“全局游戏默认”继承（[`keymap.rs`](../crates/retrobox-emulator/src/keymap.rs) / [`prefs.rs`](../crates/retrobox-app/src/prefs.rs)）**：引入 `"ui"`（前端界面快捷键）与全部 28 核心各自的 `CoreInputProfile`（各自专属按钮集合、默认键位/手柄布局与 `ActionSpec` 中英语义），`AppPrefs` 升级 `input_schema_version = 2`（从旧版升级时按决策 2B 洁净重置为新架构）并通过 `scoped_inputs` 隔离读写，调整任意作用域或还原默认均不波及其他核心。
   - **核心特殊输入 ABI 与 IPC 透传（[`libretro/ffi.rs`](../crates/retrobox-emulator/src/libretro/ffi.rs) / [`libretro/env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) / [`libretro/callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) / [`libretro/core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs)）**：接入 `ENV_SET_INPUT_DESCRIPTORS`、`ENV_SET_CONTROLLER_INFO` 与 `set_controller_port_device`（支持启动前经 `RETROBOX_PORT_DEVICES` 及运行期 `SET_CONTROLLER_DEVICE` 切换 P1/P2 设备子类）、P1–P4 独立震动马达（`port_rumble_states` 与帧尾 `FRAME_STATUS_MULTI_RUMBLE`），以及 `ENV_GET_SENSOR_INTERFACE`（真实跟踪传感器激活掩码与 6 轴浮点数据 `SENSORS_SET`）。
   - **虚拟体感模拟与多手柄管理（[`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`controller_mapper.slint`](../crates/retrobox-ui/ui/components/controller_mapper.slint)）**：`InputPoller` 内置 `MotionEngine`（鼠标 `Alt`/右键拖拽倾斜、`R-Tilt (F8)` 右摇杆切换倾斜与防冲突抑制、`Shake (F7)` 一键摇晃脉冲及灵敏度调校，并预留 `HardwareMotionSource` 物理陀螺仪扩展 trait）；支持 UUID 多手柄识别、`P1–P4` 端口分配/互换、各端口独立 `gilrs::ff` 震动及测振、桌面键盘分配目标端口（`P1–P4`/停用）与界面响应范围（全部手柄 / 仅 `P1`）。
   - **暂停菜单快速改键入口与界面键位自定义（[`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`bindings/navigation.rs`](../crates/retrobox-app/src/bindings/navigation.rs) / [`bindings/gameplay.rs`](../crates/retrobox-app/src/bindings/gameplay.rs)）**：暂停页（`menu-index 18`）一键开启锁定至当前运行核心的控制器配置浮层（关闭直接回到暂停菜单）；游玩 Flash/Java 等 `supports_keyboard_callback` 核心支持「键盘直通」防界面单键热键拦截；PlayStation 核心支持一键 `Swap ○ / ×`。
2. **炫酷启动 / 退出游戏过渡页面（[`launch_exit_overlay.slint`](../crates/retrobox-ui/ui/pages/launch_exit_overlay.slint) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）**：
   - 新增 `LaunchExitOverlay` 展示模糊封面背景、平台与核心徽章、三步阶段管线（准备存档/解压 → 初始化核心/着色器 → 进入画面；退出展示刷盘与同步阶段）、压缩档案真实分块解压进度与平滑进度条；完整遵循 `Theme.reduce-motion`，按决策刻意不设“取消启动”按钮，退出过渡严格等待 `shutdown_and_wait` 与原生存档写回完成后淡出。
3. **Wii U & PS Vita 内嵌封面提取与方形图标适配显示（[`disc.rs`](../crates/retrobox-domain/src/platform/disc.rs) / [`cover_extract.rs`](../crates/retrobox-library/src/cover_extract.rs) / [`catalog.rs`](../crates/retrobox-library/src/catalog.rs) / [`library_presenter.rs`](../crates/retrobox-app/src/library_presenter.rs) / [`game_card.slint`](../crates/retrobox-ui/ui/components/game_card.slint) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint)）**：
   - 强化 `.wua` 内部 ZArchive 查找与短尾部块 Zstd 解压、支持读取嵌套于 `.zip` 内的 `.wua`（`SubSliceReader`）及 16-bit/调色板 TGA 解码；增强 PSV（`eboot.bin`/`.vpk`/`livearea`）内嵌图标回溯搜索；在扫描、启动预热与“补全缺失封面（离线可用）”时自动回填库中历史缺失封面。
   - `GameCard` / `DetailPauseOverlay` / `LaunchExitOverlay` 针对 Wii U（1:1 `iconTex`）与 PSV（1:1 `icon0.png`）方形图标启用“虚化暗底 + 完整圆角居中小图标”呈现，替代原有放大裁切。

### 验证结果
- **工作区全量测试（`cargo test --locked --workspace -- --test-threads=1`，2026-12-26 实测）**：**321 passed, 0 failed, 47 ignored**，编译 0 警告：
  - `retrobox-app --lib` 36 passed / 0 failed；`ui_tests` 43 passed / 2 ignored（含新增 `launch_and_exit_transition_overlay_renders_cleanly_without_cancel`、`square_wiiu_and_psv_icon_covers_render_with_soft_backdrop`、`per_core_input_pause_entry_multipads_motion_and_custom_ui_keys_work`）；其余 `retrobox-app` 硬件/实机测试目标 5 passed / 40 ignored；
  - `retrobox-domain` 25 passed；`retrobox-emulator` 90 passed / 1 ignored；`retrobox-library` 42 passed；`retrobox-platform` 8 passed；`retrobox-save` 8 passed；`retrobox-sync` 15 passed / 1 ignored；`retrobox-video` 49 passed / 3 ignored。
- **文档链接检查（`python3 prototype/scripts/check-docs.py`）**：通过，0 断链。

## v0.3 Wii U 更新档 / DLC 自动合并加载与重复游戏去重（2026-12-26）

### 根因与修复
1. **阻止 Wii U 更新档 / DLC / 系统标题及汉化附属包被扫成独立游戏（[`save.rs`](../crates/retrobox-domain/src/save.rs) / [`disc.rs`](../crates/retrobox-domain/src/platform/disc.rs) / [`profiles.rs`](../crates/retrobox-domain/src/platform/profiles.rs) / [`cover_extract.rs`](../crates/retrobox-library/src/cover_extract.rs)）**：
   - 新增 `WiiuTitleKind` / `classify_wiiu_title_id` / `wiiu_is_addon_or_system_title_id` / `wiiu_base_title_id` 与二进制 `title.tmd` 解析 `parse_tmd_info`（提取 Title ID 与版本）、`parse_wiiu_app_xml`（优先解析 `code/app.xml` 真实十六进制 Title ID 与版本，兼容更新档 `meta.xml` 保留本体 Title ID 的情形）与 `parse_wiiu_meta_xml`；
   - 新增 `resolve_wiiu_loadiine_info`、`resolve_wiiu_nus_info`、`is_wiiu_loadiine_addon_dir`（覆盖无 `.rpx` 的 Loadiine DLC 目录）、`is_wiiu_addon_or_system_path`、`zip_is_explicit_wiiu_addon_only` 与 `list_wua_titles`；`profile_for_path` 与 `valid_lazy_rom_path` 明确排除更新档（`0005000E...`）、DLC（`0005000C...`）及系统标题（且对纯附加包 `.zip` 直接返回 `None`，避免回落误判为街机）；`extract_wiiu_zip_icon_png` 优先提取本体而非附加包的 `meta/iconTex.{png,tga}`。
2. **游戏库按 Base Title ID 去重、历史误扫清理与全目录附加包索引（[`catalog.rs`](../crates/retrobox-library/src/catalog.rs) / [`bindings/library.rs`](../crates/retrobox-app/src/bindings/library.rs)）**：
   - 新增 `wiiu-addons.tsv`（`WiiuAddonEntry` / `wiiu_addons_for_game` / `replace_wiiu_addons_under` / `try_collect_rom_paths_with_wiiu_addons`），在扫描全部配置 ROM 目录后索引并持久化 Wii U 更新档与 DLC，按相同 `addon_title_id` 择优选取最高版本且 NUS 文件完整的一份，支持跨目录存放同一游戏的更新档与 DLC；
   - 在 `upsert_entry` 与 `ReconcilePlan` 中按规范 `wiiu_base_title_id` 对同一 Wii U 游戏的多个本体副本去重（按 `.wua` > 解包 `.tmd`/`.rpx` > `.zip` > `.wud`/`.wux` 与路径长度择优保留唯一卡片），并合并转移收藏状态、最近游玩时间与自定义封面；重扫或启动自检时自动清理历史残留的更新档/DLC/系统标题误扫记录；
   - 修正 `wiiu_title_from_zip` / `read_wiiu_title_id_from_zip` 优先读取同压缩包内的 Base 标题（不再被字母序靠前的 `Update` 覆盖名称或 ID）。
3. **`.zip` 启动解包协同与 Cemu 原生多附加包自动挂载（[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`cemu-libretro-04-addon-titles.patch`](../prototype/scripts/cemu-libretro-04-addon-titles.patch) / [`CORES.md`](../prototype/CORES.md)）**：
   - `extract_zip_wiiu` 升级为 `extract_zip_wiiu_with_addons`：混合 `.zip` 内同时含本体与更新档/DLC 时优先启动本体并解包去重后的最佳更新档/DLC 至 `addons/<tid>/`（记录 `.retrobox-wiiu-addons`），并合并同级目录与库索引传入的 `RETROBOX_WIIU_ADDON_HINTS` 经 `RETROBOX_WIIU_ADDON_PATHS` 递交核心；若试图直接加载纯更新档/DLC 压缩包则前置报错；
   - 新增 [`cemu-libretro-04-addon-titles.patch`](../prototype/scripts/cemu-libretro-04-addon-titles.patch)（同步接入 macOS / Windows / Linux 构建脚本并重编签名 `platforms/macos/cemu_libretro.dylib`）：在 `retro_load_game` 收集 `RETROBOX_WIIU_ADDON_PATHS` 并在 `retro_unload_game` 清理；修复上游 `CafeTitleList::Refresh()` 过早清零 `sTLIsScanMandatory` 导致 `WaitForMandatoryScan()` 未等待扫描线程结束的竞态；在 `libretro_prepare_and_launch_title` 阶段等待扫描完成并调用 `CafeTitleList::AddTitleFromPath` 注册全部外挂更新档与 DLC 路径，使 Cemu 启动游戏时自动挂载最高版本更新档与 DLC。

### 验证结果
- **工作区编译与 Windows 交叉检查**：`RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` 与 `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc` 均以 **0 警告 / 0 错误**通过；`python3 prototype/scripts/check-docs.py` 验证 44 份 Markdown 文档断链为 0。
- **默认测试集（`RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`）**：**311 passed, 0 failed, 47 ignored**（`retrobox-app` 81 passed / 42 ignored，`retrobox-domain` 25 passed，`retrobox-emulator` 85 passed / 1 ignored，`retrobox-library` 40 passed，`retrobox-platform` 8 passed，`retrobox-save` 8 passed，`retrobox-sync` 15 passed / 1 ignored，`retrobox-video` 49 passed / 3 ignored）。
- **真机 Wii U 目录与核心实测（`wiiu_real_folder_dedup_and_addon_launch_smoke` in [`smoke.rs`](../crates/retrobox-app/tests/emulator/smoke.rs) + `cemu_core_exposes_metal_gpu_api_and_passes_abi`）**：
  - 对实盘 `/Volumes/bit2t/oldgame/wiiu`（含《塞尔达传说 荒野之息》日版本体 `00050000101C9300` + `Update v208` `0005000E101C9300` + DLC `0005000C101C9300` + `汉化包...`、以及《风之杖 HD》《零 濡鸦之巫女》）扫描后精确生成 **3** 条游戏记录（0 条更新档/DLC 泄漏，预植历史更新档/DLC 及重复本体后重扫自动收敛回 3 条并继承收藏/游玩记录），并为《荒野之息》索引到 2 个附加包；
  - 经独立核心 worker（Metal 渲染后端）启动《荒野之息》实测日志确认同时挂载 `Base [NUS]`、`Update v208 [NUS]`（`RPX hash (updated): fb7911ad`）与 `DLC [NUS]`，且成功渲染出 `1280×720` Metal IOSurface 画面帧。

## v0.3 macOS 实测六项体验与渲染专项修复（3DS / DC 拖拽与圆角 / PS2 & PSV AF / GC 倍速 / Wii U 风之杖高分阴影，2026-12-26）

### 完成清单
1. **3DS（`citra_libretro`）默认启用硬件着色器加速并默认单主屏（[`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) / [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`options_zh_keys.tsv`](../crates/retrobox-emulator/src/libretro/options_zh_keys.tsv)）**：
   - 将 `citra_use_hw_shaders` 默认改为 `enabled`（仍保留 `citra_use_hw_shader_cache = disabled` 避免启动期 12–20s 同步着色器编译卡顿），移除加载后强制覆盖 `disabled` 的路径，并预置 `citra_layout_option = Single Screen Only` 与 `citra_swap_screen = Top`。
2. **游玩页窗口态顶部拖拽热区扩宽与图 2 / DC 圆角诊断（[`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md)）**：
   - 确认图 2（01:12）顶边/底角残留像素来自后台冻死于 12 月 24 日圆角遮罩落地前的旧版 `RetroBox.app`（`pid=70291`, `STAT=TX`）窗口重合透出；同时将游玩页非全屏空闲顶部拖拽热区由 `24px` 放宽至非触控平台 `44px`（触控平台 `32px`），与非游玩页顶栏拖拽高度对齐，消除 `DC` 等游玩页顶部不易拖动问题并在 `ui_tests` 增加 `DC` 游玩态四角圆角回归断言。
3. **PS2 / PSV「画面与着色器」内部分辨率与动态各向异性过滤（[`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) / [`profile.rs`](../crates/retrobox-app/src/graphics/profile.rs) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`gfx_overlay.slint`](../crates/retrobox-ui/ui/pages/gfx_overlay.slint) / [`graphics.rs`](../crates/retrobox-video/src/graphics.rs)）**：
   - 经逆向与符号校验 `pcsx2_libretro` 后在统一 `internal_resolution_capability` 接入 `ps2`（`pcsx2_upscale_multiplier`: `1x (Native)` / `2x` / `4x` / `8x`，重开游戏生效），并新增 `AnisotropyCapability` / `set_anisotropic_filtering` 统一支持 `ps2`（`pcsx2_anisotropic_filtering`）与 `psv`（`vita3k_anisotropic_filtering`）；`GfxOverlay` 在 PS2 / PSV 下展示 14 行（第 9 项为 `各向异性过滤`），调节后实时动态生效且不弹重开提示（仅修改内部分辨率时提示重开，取消/全局重置同步还原），同时将 PS2 / PSV 默认 AF 设为 `0`（关闭 / 核心安全默认 `disabled` / `1`）并补齐 `options_zh_keys.tsv` 词条。
4. **GC（`dolphin_libretro`）100% 原速锁定与 119.88 Hz 倍速修复（[`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) / [`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) / [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs)）**：
   - 确认随仓 `dolphin_libretro.dylib` 将 `dolphin_emulation_speed` 默认注册为 `"0.0"`（不限速），在 `render_fit` 对 `gc`（含 HW/SW）显式锁定 `"1.0"`；并新增 `normalize_profile_fps` 将 `gc`/`wii` 在启动期通过 `AV_INFO` 上报的倍频 VI 场频（`75 < fps <= 150`，如 `119.88 Hz`）折算为 `fps * 0.5`（`59.94 FPS`），避免音频与画面随帧率倍速加快。
5. **Wii U《风之杖 HD》高分分辨率错位黑块根因修复与 Metal `fragCoordScale` 越界修正（[`cemu-libretro-03-metal-fragcoord-and-respack.patch`](../prototype/scripts/cemu-libretro-03-metal-fragcoord-and-respack.patch) / [`CORES.md`](../prototype/CORES.md)）**：
   - **根因**：非原生倍率（如 `1.5× 1920×1080`）下，上游 `cemu_libretro` 通用 16:9 缩放未启用标题自带的 `Graphics/Resolution` Graphic Pack（缺失《风之杖 HD》4 组阴影/特效缩放着色器补丁及特定尺寸渲染目标），导致 `1024×544` 投影纹理与 `1920×1080` 场景错位出现黑影色块（Metal 与 Vulkan 实测同现）；叠加 `MetalRenderer::BindStageResources` 将 4×float `GetCurrentFragCoordScale` 直接写入 `float2` uniform 缓冲覆写相邻字段的 bug；
   - **修复**：新增补丁 `cemu-libretro-03-metal-fragcoord-and-respack.patch`（`loc_fragCoordScale` 改为仅拷贝 `sizeof(float) * 2`；非原生 `cemu_internal_resolution` 且未手工改动包开关时自动匹配激活当前标题 `Graphics/Resolution` 对应档位，如 `1920x1080 (Default)` / `2560x1440`），重编并签名 `platforms/macos/cemu_libretro.dylib`。

### 验证结果
- **工作区类型检查与交叉检查**：`RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` 与 `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc` 全部 **0 警告 / 0 错误通过**。
- **默认单元测试与 UI 测试（`RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`）**：**308 passed, 0 failed, 46 ignored**（`retrobox-app` 81 passed / 41 ignored，`retrobox-domain` 24 passed，`retrobox-emulator` 84 passed / 1 ignored，`retrobox-library` 39 passed，`retrobox-platform` 8 passed，`retrobox-save` 8 passed，`retrobox-sync` 15 passed / 1 ignored，`retrobox-video` 49 passed / 3 ignored）。
- **真机 ROM 核心回归与截图核验**：
  - `runtime_smoke`（`worker_boots_and_reports_optimal_hw_backend`、`citra_3ds_screen_layout_and_swap_switches_live_in_worker`、`worker_verifies_3ds_defaults_gc_speed_and_ps2_psv_live_af`，3/3 通过，0 失败）：实测 `3DS《生化危机 启示录》` 启用硬件着色器且默认单上屏 `400×240`、5 组屏幕切换正常；`GC《风之杖》` `dolphin_emulation_speed=1.0`、3s 运行 `156` ticks / `59.94 FPS` 无倍速；`PS2《生化危机 4》` `2x` 内部分辨率与动态 `4x -> 16x` 各向异性过滤、PSV《伊苏 起源》动态 `4 -> 16` 各向异性过滤生效；`Wii U《风之杖 HD》` `1.5× (1920×1080)` 与 `2× (2560×1440)` 在 `cemu-libretro-03` 实测出图确认阴影位置完全恢复正常、无黑影遮挡块；
  - `cemu_core_exposes_metal_gpu_api_and_passes_abi`（1 passed）与 `build-macos.sh` 全核 Release 打包 `target/RetroBox.app` 完成。

## v0.3 游玩页四角圆角被画面覆盖修复（OpenGL `AfterRendering` 轻量四角遮罩 + 非 GL `clip` 回退，2026-12-26）

### 根因与修复
- **根因**：此前为消除 FemtoVG 在 `border-radius > 0` 外壳 `clip: true` 时每帧分配并拷贝整窗离屏 FBO 的性能开销，在 `current-page == "playing"` 时直接关闭了 `AppWindow` 主壳层 `clip`。但这使游玩页黑底、`PlayingPage` 画面 `Image`（尤其横屏默认铺满窗体）、顶部悬停条及游玩期叠加层（暂停/画质/核心选项/退出弹窗）在窗口四周溢出 `14px` 圆角弧度并覆盖在圆角外框微描边之下，导致窗口四角呈直角且圆角外框被画面穿透覆盖。
- **跨平台零离屏层修复（[`gl_corner_mask.rs`](../crates/retrobox-app/src/gl_corner_mask.rs) / [`bindings/mod.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`lib.rs`](../crates/retrobox-app/src/lib.rs) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md)）**：
  - 新增跨平台 `GlCornerMask`：在 Slint `RenderingSetup`（`GraphicsAPI::NativeOpenGL`）按目标上下文自适应编译 GLSL `150` / `120` / `100` 着色器与静态 4 角 24 顶点缓冲（`GL >= 3.0` / `GLES >= 3.0` 启用专用 VAO，GL 2.1 / GLES 2.0 兼容回退），成功初始化后置位 `gl-corner-mask-active`；
  - 在 `AfterRendering` 仅针对四个 `ceil(14 * scale) + 2` 物理像素角块执行一次 `GL_ZERO, GL_ONE_MINUS_SRC_ALPHA` SDF 抗锯齿擦除（仅当 `!maximized && !full-screen && !native-frame`），将圆角外侧像素透明化并完整保留内部 `1px` `#FFFFFF22` 边框与游戏画面，彻底避免整窗离屏 FBO 拷贝并兼容 macOS/Windows/Linux；
  - 软件渲染器、WGPU/Skia 或着色器初始化回退时 `gl-corner-mask-active` 保持 `false`，`AppWindow` 主壳层自动保留 `clip: !root.maximized && !root.full-screen && !root.native-frame && !root.gl-corner-mask-active` 兜底裁剪。
- **验证覆盖**：
  - 新增 [`gl_corner_mask.rs`](../crates/retrobox-app/src/gl_corner_mask.rs) 单测与真机 OpenGL 离屏 FBO 实测（覆盖 Core 3.2 与 Compatibility 2.1 双上下文，校验四角擦除为 `(0,0,0,0)`、中心与内边界原像素完好且 `glGetError == 0`）；
  - 新增 [`playing_page_preserves_transparent_rounded_corners_and_clears_when_fullscreen`](../crates/retrobox-app/tests/ui/ui_tests.rs) 无头快照像素断言，验证游玩态全幅画面、暂停弹窗、画质面板开启时四角保持透明圆角，独占全屏时恢复直角不透明。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**307 passed, 0 failed, 45 ignored**（`retrobox-app` 80 passed / 40 ignored，`retrobox-domain` 24 passed，`retrobox-emulator` 84 passed / 1 ignored，`retrobox-library` 39 passed，`retrobox-platform` 8 passed，`retrobox-save` 8 passed，`retrobox-sync` 15 passed / 1 ignored，`retrobox-video` 49 passed / 3 ignored）。
- `python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 街机 CHD 误分类修复、重扫/启动自检去重与 Wii U 压缩缓存管理（2026-12-26）

### 根因与修复
- **排除街机硬盘/附属 `.chd` 误收进 PS1（[`disc.rs`](../crates/retrobox-domain/src/platform/disc.rs) / [`profiles.rs`](../crates/retrobox-domain/src/platform/profiles.rs) / [`validators.rs`](../crates/retrobox-domain/src/platform/validators.rs)）**：
  - 此前 `.chd` 统一兜底归 `ps1`，导致 MAME/FBNeo 街机硬盘 CHD（如 `街机/primrag2/primrag2.chd`，实测 CHD v5 `unitbytes=512`、元数据标签 `GDDD`）与 CPS3/街机附属光盘 CHD（同目录/父目录存在同名 `.7z`/`.zip`）被误收录进 PS1；
  - 新增 `parse_chd_header` / `chd_head_is_non_optical` / `sniff_chd_is_non_optical`（识别 `GDDD` / `GDID` / `AVAV` / `AVLD` / `PCMC` 及 v5 `unitbytes <= 1024`）与 `is_arcade_companion_chd`，使上述街机 CHD 不再被 `profile_for_path`、`valid_psx_rom`、`valid_disc_rom` 或 `valid_lazy_rom_path` 收入家用机光盘平台，同时保留全部家用机光盘 CHD 兼容。
- **重扫与后台启动自检自动清理失效重复项（[`catalog.rs`](../crates/retrobox-library/src/catalog.rs) / [`library.rs`](../crates/retrobox-app/src/bindings/library.rs) / [`mod.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
  - 此前扫描文件夹仅新增/更新条目而不清理已删除/移动/重命名的旧路径，导致用户将 Wii U 解包目录（`title.tmd`）删除或重命名 `.zip` 并重新扫描后，库内同时残留失效旧 `title.tmd` 条目与新 `.zip` 条目，界面显示两张同名卡片且只有一张可启动；
  - 新增 `ReconcilePlan::compute` / `apply_reconcile_plan` 与 `prune_missing_under`：在扫描目录完成及应用启动后台预热时，仅针对当前已挂载存在的 ROM 目录自动清理磁盘已不存在的失效路径（外接盘未挂载时不误删），迁移游玩/收藏记录至同名存活条目，并重新核验磁盘实存文件所属平台（自动剔除历史误收的 `primrag2.chd`）。
- **Wii U `.zip` 缓存内容指纹去重与 LRU 空间保护（[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs)）**：
  - 将 `extract_zip_wiiu` 缓存键由受文件名影响的 `sanitize_cache_stem` 改为基于压缩包长度与头尾采样字节的 `wiiu-<hash>-<len>`，重命名 `.zip` 直接命中缓存免重复解压；
  - 解压前统计解包总大小并结合 `statvfs` / `GetDiskFreeSpaceExW` 剩余空间与 14 GiB 缓存预算自动按 LRU 淘汰旧缓存及遗留 `.staging-*` 目录，并在空间绝对不足时前置返回清晰的所需/可用 GB 错误。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**302 passed, 0 failed, 45 ignored**（`retrobox-app` 75 passed / 40 ignored，`retrobox-domain` 24 passed，`retrobox-emulator` 84 passed / 1 ignored，`retrobox-library` 39 passed，`retrobox-platform` 8 passed，`retrobox-save` 8 passed，`retrobox-sync` 15 passed / 1 ignored，`retrobox-video` 49 passed / 3 ignored）。
- `python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 全平台执行器运行效率系统性优化（2026-12-25）

### 完成清单
- **Vulkan / GL 单遍零分配回读与 Metal 零拷贝呈现管线优化（[`vulkan_frame.rs`](../crates/retrobox-video/src/vulkan_frame.rs) / [`readback.rs`](../crates/retrobox-video/src/vulkan_frontend/readback.rs) / [`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) / [`pipeline.rs`](../crates/retrobox-video/src/enhance/pipeline.rs) / [`apple_bridge.m`](../crates/retrobox-video/src/enhance/macos/apple_bridge.m) / [`macos_shell.m`](../crates/retrobox-app/src/macos_shell.m)）**：
  - Vulkan 回读 staging buffer 优先分配 `HOST_VISIBLE | HOST_COHERENT | HOST_CACHED` 并持久映射（消除每帧 `vkMapMemory`/`vkUnmapMemory`）；在共享队列（所有 context negotiation 核心）上依据队列 FIFO 与 `ALL_COMMANDS → TRANSFER` barrier 移除提交前冗余 `vkQueueWaitIdle`，消除每帧双重 CPU↔GPU 同步空泡；
  - 新增 32-bit 向量化单遍拷贝转码核（`copy_bgra_to_rgba_opaque` / `copy_rgba_opaque` / `copy_a2b10g10r10_to_rgba_opaque`）与零分配 `readback_current_into` / `gl_frontend::read_pixels_into` 接口；
  - Metal 零拷贝增强管线在 `FrameGen == Off && prefer_native` 时跳过同步 GPU `probe_frame_summary`（省去每帧一次 `waitUntilCompleted` 停顿）；为 MetalFX 新增直出 `BGRA8Unorm` 缩放器在零锐化/零复古滤镜时直写 `IOSurface` 纹理免除额外全屏着色器 pass，并缓存 macOS GL 零拷贝 FBO 完整性校验。
- **核心直写 SHM、重复帧零拷贝复用、合并 IPC 与 UI 呈帧节拍优化（[`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) / [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`core_process_win.rs`](../crates/retrobox-emulator/src/core_process_win.rs) / [`presenter.rs`](../crates/retrobox-app/src/graphics/presenter.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs)）**：
  - 独立核心 worker 新增 `run_frame_into_shm` 热路径：Vulkan / OpenGL / SW（含 32-bit XRGB8888 与 RGB565）帧单遍直接写入双缓冲 SHM 槽位，省去逐帧多 MB 堆分配与多次拷贝；软渲染 `CallbackState::sw_scratch` 复用消除每帧分配与双克隆；
  - 新增 `SHM_SLOT_DUPED (0xFD)` 协议标记：核心上报 dupe 帧时跳过 SHM 写入，父进程直接 `Arc::clone` 复用上一帧，UI `presenter.rs` 以 `Arc::ptr_eq` O(1) 判重；父进程新增 4 槽 `pixel_pool` 借 `Arc::get_mut` 循环复用大帧缓冲消除 60Hz `mmap`/`munmap` 缺页中断；
  - 将 worker 每帧 `FRAME` 响应合并为单缓冲 `1 次 write_all`、父进程引入 `BufferedStream` 批量读取与小端批量音频解码；将 `actor_loop` / `sim_thread` 帧节拍尾端自旋阈值由 1ms 降至 300µs；新增 `RemoteState::live_fps_milli` 实时同步 `SET_SYSTEM_AV_INFO` 动态帧率（修复 Wii U 30fps 游戏 HUD 与节拍跟踪误认 60fps）；
  - 将游玩中非高刷插帧时的 UI 轮询间隔由 16ms 调优至 8ms（125Hz，消除 16ms vs 59.94Hz 拍频掉帧并将呈帧延迟减半，暂停/空闲仍维持 32ms/250ms），并在画质面板关闭时跳过每帧 `refresh_info` 字符串构造。
- **各核心默认性能参数调优与 PSV 选项映射修复（[`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) / [`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) / [`options_zh_values.tsv`](../crates/retrobox-emulator/src/libretro/options_zh_values.tsv) / [`libretro/mod.rs`](../crates/retrobox-emulator/src/libretro/mod.rs)）**：
  - **PSV（Vita3K）**：修复 `vita3k_memory_mapping` 误传 `"Double Buffer"`（真实值 `"double-buffer"`）与 `PSV_VALUES` 误传 `"1x".."4x"`（真实值 `"1".."4"`），补齐 `vita3k_cpu_opt = "enabled"` 与对应中文值表；
  - **GC（Dolphin）**：默认启用 `dolphin_shader_compilation_mode = "2"`（Async UberShaders，消除首见着色器 70ms+ p99 卡顿）与 `dolphin_gpu_texture_decoding = "enabled"`，并将默认日志级别降至 Warning 且关闭频繁刷屏日志通道；
  - **Wii U（Cemu）**：默认启用 `cemu_render_ahead = "enabled"` 并关闭 `cemu_log_to_file = "disabled"` 消除持续磁盘日志 I/O；
  - **N64 / PSP / Dreamcast / PS2**：默认开启 `mupen64plus-FrameDuping = "True"`、`ppsspp_inflight_frames = "Up to 2"`、`reicast_gdrom_fast_loading = "enabled"`、`pcsx2_fastcdvd = "enabled"`。

### 实机基准测试对比（Apple M5，`--release` 独立核心 worker，真实 ROM 无节流稳态）
| 平台 / 测试 ROM | 分辨率 | 优化前基线（Release / Debug） | 优化后（Release） | 帧率提升 / CPU 变化 |
|---|---|---|---|---|
| PSP 4×（《奥特格斗进化0》） | 1920×1080 | 403.6 FPS (2.48ms, CPU 66%) / Debug 354.2 FPS | **1000.1 FPS** (1.00ms, p95 1.04ms, CPU 45%) | **2.48×**，CPU -32% |
| PSP 8×（《奥特格斗进化0》4K） | 3840×2160 | 116.2 FPS (8.61ms, CPU 70%) / Debug 93.3 FPS | **321.2 FPS** (3.11ms, p95 3.66ms, CPU 40%) | **2.76×**，CPU -43% |
| Dreamcast 4×（《格兰蒂亚2》） | 2560×1920 | 239.0 FPS (4.18ms, CPU 64%) | **614.4 FPS** (1.63ms, p95 1.84ms, CPU 55%) | **2.57×**，CPU -14% |
| GC（《塞尔达传说 风之杖》） | 640×528 | Debug 297.5 FPS (3.36ms, p99 17.85ms / 冷 p99 69.93ms) | **1078.9 FPS** (0.93ms, p99 6.58ms, CPU 84%) | **3.63×**，p99 降幅 >63% |
| N64（《塞尔达 魔力面具》） | 1280×480 | 312.1 FPS (3.20ms) | **461.4 FPS** (2.17ms, p50 1.19ms, p99 4.44ms) | **+48%** |
| PSV（《伊苏 起源》） | 960×544 | 701.4 FPS (1.43ms, CPU 129%) | **1013.5 FPS** (0.99ms, p95 1.04ms, CPU 105%) | **+44%**，CPU -19% |
| NDS（《风来的西林5》） | 256×384 | Debug 702.1 FPS (1.42ms) | **843.7 FPS** (1.19ms, p99 1.28ms) | **+20%** |
| PS2（《生化危机4》） | 512×448 | Debug 912.3 FPS (1.10ms) | **1012.7 FPS** (0.99ms, p50 0.89ms) | **+11%** |
| 3DS（《生化危机 启示录》） | 400×480 | Debug 326.5–594.9 FPS (CPU 55–96%) | **572.2 FPS** (1.75ms, p99 3.90ms, CPU 39%) | CPU 显著下降 |
| Wii U（《零 濡鸦之巫女》30fps 锁帧） | 1280×720 | 30.3–31.8 FPS（原固定上报 60fps 误导 HUD） | **30.8 FPS**（Metal IOSurface 零拷贝 + 实时 30fps 上报 + 关闭 log.txt + 跳过 GPU probe） | 消除每帧 GPU 停顿与磁盘日志 |

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**300 passed, 0 failed, 45 ignored**（`retrobox-app` 75 passed / 40 ignored，`retrobox-domain` 23 passed，`retrobox-emulator` 84 passed / 1 ignored，`retrobox-library` 38 passed，`retrobox-platform` 8 passed，`retrobox-save` 8 passed，`retrobox-sync` 15 passed / 1 ignored，`retrobox-video` 49 passed / 3 ignored）。
- Khronos Vulkan 同步层验证（`prototype/scripts/validate-vulkan-macos.py`，`VK_LAYER_KHRONOS_validation 1.4.357` + `VK_LAYER_VALIDATE_SYNC=1`）：
  - `shared_queue_submission_stress`：**0 错误 / 0 警告通过**；
  - PPSSPP `stage3_readback_produces_a_real_picture`（597/600 实帧，5504 色）：**0 错误 / 0 警告通过**；
  - Dolphin GC `negotiated_core_uses_shared_queue_lock`（173/180 实帧）：**0 错误 / 0 警告通过**；
  - Citra 3DS `negotiated_core_uses_shared_queue_lock`（《死或生 多重维度》，177/180 实帧）：**0 错误 / 0 警告通过**。
- `python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 3DS 主/副屏快捷切换（与 Wii U 对齐，2026-12-25）

### 完成清单
- **3DS 游玩态顶栏与暂停菜单主/副屏一键切换（[`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`gameplay.rs`](../crates/retrobox-app/src/bindings/gameplay.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs)）**：
  - 将原 Wii U 专用的 `wiiu-screen-mode` / `toggle-wiiu-screen-view` 泛化为 `screen-view-mode` / `toggle-screen-view`，在 `PlayingPage` 顶部悬停条及 `DetailPauseOverlay` 暂停快捷栏（`menu-index 10`，键盘/手柄 `↑ ↓` 可达）同时支持 `WIIU` 与 `3DS`；
  - 3DS 联动 `citra_layout_option` 与 `citra_swap_screen` 顺滑轮换 5 档视图：**上下双屏**（`Default Top-Bottom Screen / Top`）→ **大上小下**（`Large Screen, Small Screen / Top`）→ **主屏 (上)**（`Single Screen Only / Top`）→ **副屏 (下)**（`Single Screen Only / Bottom`）→ **左右双屏**（`Side by Side / Top`），并兼容展示核心选项中手动选中的 `Bottom` 变体；
  - 扩展 `map_stylus_coords` 在 3DS 仅上屏模式（`Single Screen Only + Top`，下屏隐藏）下自动屏蔽误触点击，仅副屏及双屏布局正常透传触摸输入；同步更新 [`docs/slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md) 与 UI/单测覆盖。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**295 passed, 0 failed, 45 ignored**（`retrobox-app` 75 passed / 40 ignored，`retrobox-domain` 23 passed，`retrobox-emulator` 80 passed / 1 ignored，`retrobox-library` 38 passed，`retrobox-platform` 8 passed，`retrobox-save` 8 passed，`retrobox-sync` 15 passed / 1 ignored，`retrobox-video` 48 passed / 3 ignored）。
- 实机 3DS 独立子进程验证（`citra_3ds_screen_layout_and_swap_switches_live_in_worker`，《生化危机 启示录》）：5 档视图实时热切无崩溃，帧几何依次精确响应 `400×480` → `1920×960` → `400×240` → `320×240` → `720×240`。
- `python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 Wii U 内部分辨率默认档位对齐（修复继承全局 `internal = 1` 误跌落至 `0.25x` 模糊问题，2026-12-25）

### 根因与修复
- **统一 Wii U `internal = 1 => 1× Native (1280×720)` 契约（[`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) / [`graphics.rs`](../crates/retrobox-video/src/graphics.rs) / [`profile.rs`](../crates/retrobox-app/src/graphics/profile.rs) / [`presenter.rs`](../crates/retrobox-app/src/graphics/presenter.rs) / [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs)）**：
  - 此前 `WIIU_VALUES` 将 `0.25x` / `0.5x` / `0.75x` 排在 `native` 之前（导致 `internal = 1` 映射 `0.25x (320×180)`、`internal = 4` 才是原生 720p），一旦用户存在全局 `"*"` 配置（默认 `internal = 1`）或走 `Options::default()` 启动 Wii U，核心即以 `320×180` 渲染再放大至 2.5K 导致画面与文字严重模糊；
  - 将 `WIIU_VALUES` / `WIIU_LABELS` 对齐为 `["native", "1.5x", "2x", "3x"]`（`1× Native 1280×720` 至 `3× 3840×2160`，与 PSP/PSV/GC/N64/DC 等全平台 `1 => 1× 原生` 契约完全一致；降分辨率节能档仍可在「核心选项」手动选用），并将 `platform_default("wiiu").internal` 对齐为 `1`；
  - 为 `InternalResolutionCapability` 新增 `value_for` / `label_for` 钳位映射并统一所有调用点，修复跨平台档位数不同时 UI 取模回卷与核心回退首档不一致的问题。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**294 passed, 0 failed, 44 ignored**。
- 实机独立 Metal worker 验收（《零 濡鸦之巫女》）：默认 `internal = 1` 不再降为 `320×180 (0.25x)`，原生 1280×720 清晰出图。
- `python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 Wii U（Cemu）WUP/NUS、ZIP64 压缩包识别与解包启动支持（2026-12-25）

### 完成清单
- **ZIP64 中央目录解析与 Wii U `.zip` 精准识别（[`disc.rs`](../crates/retrobox-domain/src/platform/disc.rs) / [`profiles.rs`](../crates/retrobox-domain/src/platform/profiles.rs) / [`catalog.rs`](../crates/retrobox-library/src/catalog.rs) / [`cover_extract.rs`](../crates/retrobox-library/src/cover_extract.rs)）**：
  - 升级 `sniff_zip_platform` 支持 ZIP64 EOCD Locator（`PK\x06\x07`）与 ZIP64 EOCD Record（`PK\x06\x06`），修复 >4 GiB 归档（如 12 GB Wii U WUP 压缩包）偏移截断为 `0xFFFFFFFF` 导致误归 `arcade` 的缺陷；
  - 识别压缩包内 Wii U NUS（同级 `title.tmd` + `title.tik`/`*.app`）、Loadiine（`code/*.rpx` + `meta/meta.xml`/`content/`）与 `.wua`/`.wud`/`.wux` 并归类 `wiiu`；支持从 `.zip` 提取可读游戏标题与 Loadiine 内嵌 `meta/iconTex.{png,tga}` 封面，且重扫迁移平台时自动升级旧误判 `arcade` 条目的默认标题。
- **`title.tmd` 明文标题编号解析与作用域存档隔离（[`save.rs`](../crates/retrobox-domain/src/save.rs) / [`scoped_dir.rs`](../crates/retrobox-save/src/scoped_dir.rs) / [`catalog.rs`](../crates/retrobox-library/src/catalog.rs)）**：
  - 新增零密钥 `parse_tmd_title_id` 直接读取 `title.tmd` 签名块后的 64 位 Wii U Title ID，覆盖裸 `title.tmd` 目录与 Wii U `.zip` 归档，即使文件夹名未包含 `[00050000...]` 也能精确隔离 `Cemu/mlc01/usr/save/<high8>/<low8>`。
- **Wii U `.zip` 后台流式缓存解包启动（[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）**：
  - 新增 `extract_zip_wiiu` 在独立核心 worker 中按优先级流式提取 `.wua`/`.wud`/`.wux`、Loadiine 目录或 NUS 有效文件（过滤无关 `.exe`/说明文件并严格阻断 `..` 路径穿越），以临时 staging 目录 + `.retrobox-wiiu-ready` 原子切换，二次启动毫秒级命中缓存；为 Wii U `.zip` 首次解压提供 300 秒独立子进程启动握手超时。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**294 passed, 0 failed, 44 ignored**（`retrobox-app` 74 passed / 39 ignored，`retrobox-domain` 23 passed，`retrobox-emulator` 80 passed / 1 ignored，`retrobox-library` 38 passed，`retrobox-platform` 8 passed，`retrobox-save` 8 passed，`retrobox-sync` 15 passed / 1 ignored，`retrobox-video` 48 passed / 3 ignored）。
- 实机 `.zip` 直启验收：`WIIUCH050.zip`（1.83 GB WUP/NUS 压缩包）经 `worker_boots_and_reports_optimal_hw_backend` 独立 Metal worker 端到端解包启动成功（1280×720 渲染 102 帧，10.76s 完成解包+出图+退出刷盘）。
- `python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 Wii U（Cemu）macOS Metal 启动闪退修复（2026-12-25）

### 根因与修复
- **修复上游 `MetalRenderer` 构造函数缓冲区越界导致启动 `SIGSEGV`（[`cemu-libretro-01-metal-headless.patch`](../prototype/scripts/cemu-libretro-01-metal-headless.patch) / [`prototype/CORES.md`](../prototype/CORES.md)）**：
  - 上游 `MetalRenderer.h` 定义 `m_state.m_uniformBufferOffsets[METAL_GENERAL_SHADER_TYPE_TOTAL][MAX_MTL_BUFFERS]`（3×31），而构造函数循环上界误写为 `METAL_SHADER_TYPE_TOTAL`（4），越界写入 248 字节 `INVALID_OFFSET`（`0xFFFFFFFFFFFFFFFF`），直接覆写紧随其后的无头渲染成员 `m_compositeTexture` / `m_compositeSRGBView`；随后 `libretro_context_reset` → `CreatePresentationImage` → `DestroyPresentationImage` 对 `0xFFFFFFFFFFFFFFFF` 调用 `release()` 触发 `objc_msgSend` `EXC_BAD_ACCESS (0x10)` 闪退；
  - 将循环上界修正为 `METAL_GENERAL_SHADER_TYPE_TOTAL`，并在 `CreatePresentationImage` 中补充 `NS::AutoreleasePool` 守卫防止无头线程泄漏自动释放的 `MTL::TextureDescriptor`，重编并重新签名 `platforms/macos/cemu_libretro.dylib`。

### 验证结果
- 补丁洁净验收：基于 `CEMU_REV` (`4276022e`) 洁净源码依次 `git apply --check` 通过 `01`/`02` 补丁，0 空白警告。
- 实机无头 Metal 启动验收（WUP/NUS `title.tmd` 格式）：
  - `runtime_smoke_dumps_frames_for_provided_platforms` 与 `worker_boots_and_reports_optimal_hw_backend` 独立子进程双游戏实测通过（1280×720 渲染 99–107 帧、`hw_backend=Metal`、画面色彩与 MoltenVK Vulkan 基线逐像素一致、音频输出与退出刷盘卸载均无崩溃）。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**291 passed, 0 failed, 44 ignored**；`python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 UI 缺陷整改第四批（Batch 4D）：按键提示贯通、视觉打磨、首页退出确认与双语收口（2026-12-25）

### 完成清单
- **全站 `key-prompt-style` 贯通与上下文底栏提示（[`helpers.slint`](../crates/retrobox-ui/ui/state/helpers.slint) / [`library_page.slint`](../crates/retrobox-ui/ui/pages/library_page.slint) / [`gfx_overlay.slint`](../crates/retrobox-ui/ui/pages/gfx_overlay.slint) / [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) / [`controller_mapper.slint`](../crates/retrobox-ui/ui/components/controller_mapper.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - 扩展 `UiText.prompt-cap` 支持 `lt`/`rt`（键盘 `1`/`2`、PS `L2`/`R2`、Switch `ZL`/`ZR`、Xbox `LT`/`RT`），新增 `UiText.prompt-style-label` 本地化风格名，并将 PlayStation 确认键符号统一为全字体兼容的 `×`（避免缺字空白）；
  - 全量替换 `LibraryPage` 筛选条 `LT`/`RT` 与空收藏提示、`GfxOverlay` 底部按钮、`SettingsPage` 配对/核心提示、`VirtualPad` 动作键与肩键标签及 `ControllerMapper` 原始枚举名，手柄蓝图默认映射不再重复显示两遍键名；
  - 底部提示栏按当前焦点分区动态切换（顶栏/平台卡显示选择/进入、设置分类 4 显示切换核心/BIOS、步进项显示 `← → 调节`）。
- **视觉去重、首页退出确认、空库/搜索体验与精准设置路由（[`cover_fallback.slint`](../crates/retrobox-ui/ui/components/cover_fallback.slint) / [`game_card.slint`](../crates/retrobox-ui/ui/components/game_card.slint) / [`home_page.slint`](../crates/retrobox-ui/ui/pages/home_page.slint) / [`library_page.slint`](../crates/retrobox-ui/ui/pages/library_page.slint) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - `CoverFallback` 新增 `show-title` 属性消除无封面卡片标题重复与告警角标叠压；`GameCard` 网格底栏改 2 行书名消除重复平台名，非焦点/非悬浮卡片禁用隐形收藏/更多热区并补齐悬浮边框反馈；
  - 按确认方案将首页按 `Esc / B` 改为触发 `request-app-exit()` 退出确认弹窗；空库首页支持 `← →` 在「扫描游戏文件夹」与「打开单个 ROM」间切换；
  - `LibraryPage` 通过 `search-bar-open` 稳定空搜索栏直至显式 `Esc`/清空防止点击跳动，并在 `follow-grid()` 计入单平台告警条高度；`open-bios-settings(show-cores)` 按当前条目缺失类型精准跳转核心或 BIOS 选项卡。
- **双语错误、可读备份标题、原生存档语义与更新提醒角标（[`view_model.rs`](../crates/retrobox-app/src/view_model.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`bindings/sync.rs`](../crates/retrobox-app/src/bindings/sync.rs) / [`bindings/updater.rs`](../crates/retrobox-app/src/bindings/updater.rs) / [`bindings/navigation.rs`](../crates/retrobox-app/src/bindings/navigation.rs) / [`exit_confirm_overlay.slint`](../crates/retrobox-ui/ui/pages/exit_confirm_overlay.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint)）**：
  - 新增 `launch_io_error_localized` 并双语化启动 IO 与 ROM 校验文案；新增 `format_backup_row_with_title` 从游戏库反查可读游戏名并本地化槽位/自动存档/原生存档标签；
  - 修正首页 Hero 与 `ExitConfirmOverlay` 对 PSV/Wii U 原生存档的提示文案；切换语言时同步刷新已缓存的软件更新日志/状态与备份列表；顶栏齿轮图标与设置侧栏「常规与音频」在新版本可用或就绪时展示提醒角标。
- **文档与测试同步**：同步更新 [`docs/ui-audit-and-optimization-v0.3.md`](./ui-audit-and-optimization-v0.3.md)（Batch 4A–4D 全部收口）、[`docs/slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md)、[`view_model.rs`](../crates/retrobox-app/src/view_model.rs) 单测与 [`tests/ui/ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs)（新增 `batch4d_prompts_card_polish_home_exit_and_i18n_fixes`）。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**291 passed, 0 failed, 44 ignored**（`retrobox-app` 74 passed / 39 ignored，`retrobox-domain` 22 passed，`retrobox-emulator` 79 passed / 1 ignored，`retrobox-library` 37 passed，`retrobox-platform` 8 passed，`retrobox-save` 8 passed，`retrobox-sync` 15 passed / 1 ignored，`retrobox-video` 48 passed / 3 ignored）。
- `python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 UI 缺陷整改第三批（Batch 4C）：响应式防撞布局与游玩态 HUD / 触控 / PSV 背触同步（2026-12-25）

### 完成清单
- **三端顶栏、同步胶囊与底栏响应式防撞（[`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`header_pill.slint`](../crates/retrobox-ui/ui/components/header_pill.slint)）**：
  - 引入 `header-eff-width` 计入 Windows/Linux `WindowCaptionButtons` 占位宽度，顶栏居中导航胶囊在 `760px` 窄窗自动按左右边界避让，按英文宽度扩展 `HeaderPill` 避免 `"Favorites"` 省略；同步状态胶囊改为 `preferred-width + 44px` 自适应宽度消除英文 `"Not synced"` / `"Sync failed"` 截断；
  - 底部提示栏消除设置页非分类 3 时的空 `HorizontalLayout` 双倍间距，并为 `<920px` 启用紧凑提示排版防止英文溢出。
- **首页 `760×480` 紧凑布局与 `ControllerMapper` 窄窗收口（[`home_page.slint`](../crates/retrobox-ui/ui/pages/home_page.slint) / [`controller_mapper.slint`](../crates/retrobox-ui/ui/components/controller_mapper.slint)）**：
  - 重算 `HomePage` `compact-h` 纵坐标使动作按钮与「按平台进入」标题彻底分离不重叠；平台横向滚动箭头由 `platform-cards.length > 4` 改为 `sys-content-w > width + 2px`，确保窄窗 3 列遇 4 平台时正常显现；
  - `ControllerMapper` 在 `<480px` 窄舞台自动收紧 16 键芯片带宽度与间距防左右裁切，并在窄卡下隐藏过短进度条避免 `"Opacity 100%"` 省略。
- **游玩态 `PerfHud` 紧凑模式、`VirtualPad` 平台补齐与 PSV 背触状态同步（[`perf_hud.slint`](../crates/retrobox-ui/ui/components/perf_hud.slint) / [`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) / [`bindings/window.rs`](../crates/retrobox-app/src/bindings/window.rs) / [`bindings/gameplay.rs`](../crates/retrobox-app/src/bindings/gameplay.rs)）**：
  - 为 `PerfHud` 新增单行紧凑胶囊模式（`<900px` 或 `<560px` 启用），与 `VirtualPad` 同时开启时自动置于顶部居中避让肩键与摇杆；
  - `PlayingPage` 暂停时不再展示顶部控制带避免透过遮罩半透穿帮，全屏触控游戏空闲拖拽条收窄至 `12px`，`DetailPauseOverlay` 空平台名省略分隔符 `"/"`，`VirtualPad` 扩展触发键补齐 `N64`/`DC`/`SATURN`/`PC-FX`；
  - 修复取消退出确认弹窗恢复游玩时未重申 PSV 背触 bit 12 与松开虚拟 `L2` 误清除锁存状态的问题。
- **文档与测试同步**：同步更新 [`docs/ui-audit-and-optimization-v0.3.md`](./ui-audit-and-optimization-v0.3.md)、[`docs/slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md) 与 [`tests/ui/ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs)（新增 `batch4c_responsive_anti_collision_perf_hud_and_psv_sync_fixes` 及 5 张 `760×480` / `1280×720` 渲染验收）。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**289 passed, 0 failed, 44 ignored**（`retrobox-app` 72 passed / 39 ignored，`retrobox-domain` 22 passed，`retrobox-emulator` 79 passed / 1 ignored，`retrobox-library` 37 passed，`retrobox-platform` 8 passed，`retrobox-save` 8 passed，`retrobox-sync` 15 passed / 1 ignored，`retrobox-video` 48 passed / 3 ignored）。
- `python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 UI 缺陷整改第二批（Batch 4B）：焦点滚随、手柄可达性与高危操作二次确认（2026-12-25）

### 完成清单
- **统一高危操作二次确认弹窗（[`confirm_dialog.slint`](../crates/retrobox-ui/ui/components/confirm_dialog.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - 新增可复用 `ConfirmDialog`（默认聚焦「取消」，支持键盘/手柄 `← →` 切换、`Esc/B` 取消、`Enter/A` 确认），覆盖删槽位、移出游戏库、移除 ROM 目录、恢复本地备份、轮换加密密钥、解除配对、重置所有画面覆盖、恢复默认/重置平台键位、恢复默认核心选项共 9 项高危动作。
- **详情 / 暂停抽屉非即时存档收口与底部工具栏手柄可达（[`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) / [`helpers.slint`](../crates/retrobox-ui/ui/state/helpers.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - 扩展 `UiText.supports-save-state-hint` 覆盖 `PSV`/`WIIU`/`FLASH`/`JAVA`，详情抽屉对非即时存档平台隐藏「从头开始 / 槽位选择 / 读取槽位」三行并修正底栏提示；
  - 新增 `item-visible` / `visual-row` / `visible-row-count` 统一行位、内容高度与滚随计算并在重开抽屉时重置 `list-scroll-y`，消除 `760×480` 小窗暂停菜单滚入空白区问题；
  - 全面开放详情底部工具栏（`menu-index 10..15`：画面/换封面/改名/删槽位/目录/移出库）与暂停底部工具栏（`menu-index 10..17`：平台快捷键/音量/倍速/截图/设为封面/核心选项/删槽位/换碟）的键盘与手柄焦点导航及高亮。
- **设置页全分类滚随、分类 0 去重、主音量双侧步进与分类 5 视觉焦点重排（[`settings_row.slint`](../crates/retrobox-ui/ui/components/settings_row.slint) / [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`controller_mapper.slint`](../crates/retrobox-ui/ui/components/controller_mapper.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - 按确认方案移除设置分类 0 中与分类 7 重复的「关于与第三方开源许可」行；
  - 为 `SettingsRow` 新增 `stepper` 双侧 `‹ / ›` 步进模式，接入监控位置、主音量（鼠标可调小/调大）、更新通道与在线封面设置；
  - 为分类 0/1/2/3/5 补齐 `preferred-height` 动态滚动高度与焦点自动滚随，修正分类 4 滚随视口高度、选项卡点击复位及空 BIOS 列表占位卡，补齐分类 2 WebDAV `Test ↔ Save` 与分类 4 `1 → 2` 水平焦点，并在设置页屏蔽 `Q/E/C` 误跳转；
  - `ControllerMapper` 焦点重排为自上而下自然顺序（`0` 手柄/键盘切换 → `1` 重置 → `2` 作用域 → `3..18` 16 项键位 → `19..23` 底部调校卡），补齐滚随与捕获胶囊显式「取消」按钮，修复手柄捕获误导按 `B` 取消文案及非捕获态点击未绑键帽误劫持动作 `"a"` 的缺陷。
- **核心选项与画质浮层滚随与快捷键补齐（[`core_options_overlay.slint`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint) / [`gfx_overlay.slint`](../crates/retrobox-ui/ui/pages/gfx_overlay.slint)）**：
  - 修正 `CoreOptionsOverlay` 滚随视口为 `Math.min(560px, root.height - 48px) - 178px`，新增 `LB/RB`（`Q/E`）切换分类与 `C` 聚焦搜索框；为 `GfxOverlay` 统一 `row-step` 与 `scroll-y` 焦点滚随。
- **文档与测试同步**：同步更新 [`docs/ui-audit-and-optimization-v0.3.md`](./ui-audit-and-optimization-v0.3.md)、[`docs/slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md) 与 [`tests/ui/ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs)（新增 `batch4b_focus_scroll_gamepad_reachability_and_confirm_dialog_fixes` 并对齐既有焦点索引与确认流断言）。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**288 passed, 0 failed, 44 ignored**（`retrobox-app` 71 passed / 39 ignored，`retrobox-domain` 22 passed，`retrobox-emulator` 79 passed / 1 ignored，`retrobox-library` 37 passed，`retrobox-platform` 8 passed，`retrobox-save` 8 passed，`retrobox-sync` 15 passed / 1 ignored，`retrobox-video` 48 passed / 3 ignored）。
- `python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 UI 缺陷整改第一批（Batch 4A）：7 项 P0 级交互与状态机缺陷修复（2026-12-25）

### 完成清单
- **弹性按钮契约与配对/表单焦点修复（[`pill_button.slint`](../crates/retrobox-ui/ui/components/pill_button.slint) / [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - 将 `PillButton` 固定 `width: 120px` 改为 `min-width: 0px; preferred-width: 120px;`，恢复详情/暂停底部三键、`GfxOverlay`、`SyncOverlays` 与设置页分类 3/4 全部 `horizontal-stretch: 1` 等宽填充并消除抽屉右边距溢出；
  - 修复设置页分类 3 折叠态下 `settings-activate` 未加 `manual-open` 守卫导致「轮换加密密钥」「解除配对」死代码及误聚焦隐藏输入框的问题，并补齐底部两键 `← →` 导航与回侧栏；
  - 为设置页分类 0/1/2 全部 7 个 `TextInput` 补齐 `Esc` 退出焦点与回车提交，并在 `DetailPauseOverlay` 改名态点击遮罩关闭时调用 `focus-home()`。
- **画面与着色器作用域/预览/步进热区与冲突/浮层/Toast 修复（[`gameplay.rs`](../crates/retrobox-app/src/bindings/gameplay.rs) / [`profile.rs`](../crates/retrobox-app/src/graphics/profile.rs) / [`presenter.rs`](../crates/retrobox-app/src/graphics/presenter.rs) / [`gfx_overlay.slint`](../crates/retrobox-ui/ui/pages/gfx_overlay.slint) / [`core_options_overlay.slint`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint) / [`sync_overlays.slint`](../crates/retrobox-ui/ui/pages/sync_overlays.slint) / [`bindings/sync.rs`](../crates/retrobox-app/src/bindings/sync.rs) / [`bindings/window.rs`](../crates/retrobox-app/src/bindings/window.rs)）**：
  - 详情页点击「画面」通过 `Display::open_for_detail` 精准进入目标游戏作用域并同步 `gfx-scope-platform`；`Display::send` 与自愈守卫在 `gfx-open` 时实时预览当前编辑的 `self.scope`；`GfxOverlay` 与 `CoreOptionsOverlay` 拆出独立 `‹` / `›` 步进按钮热区且 `GfxOverlay` 末行 Reset 按确认执行重置而非关闭；
  - 新增 `dismiss-conflict()` 清理 `pending_launch`/`pending` 残留；「全部同步」遇冲突写入 `conflict-summary` 状态与引导提示不再弹出无后端支撑的单槽弹窗；
  - 严格对齐全局模态视觉 Z 序与 `nav()` 拦截顺序（`ExitConfirm` → `About` → `SyncOverlays` → `CoreOptions` → `Gfx` → `Detail/Pause`），打开退出确认时同步清除 `capturing-action`；
  - 解除 `Toast` 在详情/暂停页的屏蔽并改为自适应宽度防溢出；分离 `Toast`（4 秒自动消）与 `load-error`（需配置时常驻、普通错误 10 秒自动消）。
- **文档同步**：新增 [`docs/ui-audit-and-optimization-v0.3.md`](./ui-audit-and-optimization-v0.3.md) 并同步更新 [`docs/slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md) 与本状态文档。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**287 passed, 0 failed, 44 ignored**（`retrobox-app` 70 passed / 39 ignored，含新增 `batch4a_p0_pairing_escape_gfx_conflict_zorder_and_toast_fixes`、`retrobox-domain` 22 passed、`retrobox-emulator` 79 passed / 1 ignored、`retrobox-library` 37 passed、`retrobox-platform` 8 passed、`retrobox-save` 8 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 48 passed / 3 ignored）。
- `python3 prototype/scripts/check-docs.py`：**Verified 44 markdown files: 0 broken relative links**。

## v0.3 优化演进第三批（Batch 3C）：PSV/Wii U 作用域原生存档同步、CI 与对抗回归加固（2026-12-25）

### 完成清单
- **PSV / Wii U 作用域目录原生存档快照与云端/本地同步（[`retrobox-domain/src/save.rs`](../crates/retrobox-domain/src/save.rs) / [`retrobox-save/src/scoped_dir.rs`](../crates/retrobox-save/src/scoped_dir.rs) / [`retrobox-save/src/slots.rs`](../crates/retrobox-save/src/slots.rs) / [`cover_extract.rs`](../crates/retrobox-library/src/cover_extract.rs) / [`catalog.rs`](../crates/retrobox-library/src/catalog.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`bindings/sync.rs`](../crates/retrobox-app/src/bindings/sync.rs) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint)）**：
  - 在 `retrobox-domain::save` 定义 `NATIVE_SAVE_SLOT = 100` 并沉淀跨 crate 复用的 `\0PSF` (`param.sfo`) 与 XML（Wii U `meta.xml`）解析辅助；`retrobox-library` 新增 `extract_scoped_title_id` 兼容读取 `.vpk`/`.zip` `TITLE_ID` 与 `.wua` ZArchive 目录标题 ID；
  - 新增 [`scoped_dir.rs`](../crates/retrobox-save/src/scoped_dir.rs)：严格限定按游戏标题作用域打包 PSV `vita3k/ux0/user/00/savedata/<TITLE_ID>` 与 Wii U `Cemu/mlc01/usr/save/<high8>/<low8>`（彻底排除 `usr/title`、`shaderCache`、`addcont`、`*.tmp`/`*.lock` 与软链接，确定性 `RBDS` v1 归档、64 MiB 上限、严格防路径穿越解码、staging 原子替换与退出无变更去重）；
  - 打通桌面启停与 WebDAV/本机备份闭环：`launch_game_with_sync_check` 与 `launch_with_precheck` 对无即时存档但支持作用域原生存档的 `psv`/`wiiu` 自动执行启动前磁盘刷新与云端冲突检查（分离 `launch_slot = -1` 与 `sync_slot = 100`）；`leave()` 与 `shutdown_active_game()` 在 `core.shutdown_and_wait()` 刷盘结束后自动快照退出存档，设置页手动同步/备份恢复/密钥轮换与详情卡片（`Native save synced` / `原生存档已同步`）全面适配 `NATIVE_SAVE_SLOT`。
- **CI `macos-15` 常态化与合成 ROM / IPC 故障注入测试（[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`tests/emulator/smoke.rs`](../crates/retrobox-app/tests/emulator/smoke.rs)）**：
  - 将 `.github/workflows/ci.yml` 的 `macos-15` (`macOS arm64`) 编译与全量单测纳入日常 `push`/`pull_request` 默认门禁（与 `windows-2022`、`ubuntu-22.04` 并行校验 `-D warnings`）；
  - 新增 IPC 负向故障注入单测（超限载荷拒绝、半包 `UnexpectedEof`、`StepFrame` 断链与截断 `FRAME_STATUS_AV_UPDATE` 不挂死），并在 `smoke.rs` 新增零外部版权的最小 NROM-000 homebrew iNES 合成 ROM 验证测试及 `--retrobox-core-worker` `fceumm_libretro` 实机启停/即时存档闭环回归（`#[ignore]` 按核心在场按需执行）。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**286 passed, 0 failed, 44 ignored**（`retrobox-app` 69 passed / 39 ignored、`retrobox-domain` 22 passed、`retrobox-emulator` 79 passed / 1 ignored、`retrobox-library` 37 passed、`retrobox-platform` 8 passed、`retrobox-save` 8 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 48 passed / 3 ignored）。
- `cargo test --locked -p retrobox-emulator cemu_core_exposes_metal_gpu_api_and_passes_abi -- --ignored`：**1 passed, 0 failed**。
- `cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored`：**1 passed, 0 failed**（全部 28 平台 / 26 核心通过）。
- `cargo test --locked -p retrobox-app --test runtime_smoke synthetic_ines_homebrew_boots_saves_and_exits_in_isolated_worker -- --ignored`：**1 passed, 0 failed**。
- `bash prototype/scripts/test-macos.sh`、`bash -n prototype/scripts/*.sh` & `python3 prototype/scripts/check-docs.py`：**全流程通过 / 0 断链**。

## v0.3 优化演进第三批（Batch 3B）：架构解耦、工具合并、构建钉死与工程结构加固（2026-12-25）

### 完成清单
- **`retrobox-app` 职责拆分与集成测试外移（[`bindings/`](../crates/retrobox-app/src/bindings/mod.rs) / [`graphics/`](../crates/retrobox-app/src/graphics/mod.rs) / [`lib.rs`](../crates/retrobox-app/src/lib.rs) / [`main.rs`](../crates/retrobox-app/src/main.rs) / [`tests/ui/ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs)）**：
  - 将原千行单文件 `bindings.rs` 拆分为 `bindings/{mod,navigation,library,gameplay,sync,window,updater}.rs`，将原 `graphics.rs` 拆分为 `graphics/{mod,profile,presenter}.rs`；
  - 将桌面模块与 `run_desktop()` 收编进 `crates/retrobox-app/src/lib.rs`，使 `main.rs` 精简为纯二进制入口，并将 `ui_tests.rs` 从 `src/` 迁出为独立集成测试目标 [`tests/ui/ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs)（`Cargo.toml` 新增 `[[test]] name = "ui_tests"`）。
- **Libretro 会话上下文收敛与中文翻译表数据化（[`context.rs`](../crates/retrobox-emulator/src/libretro/context.rs) / [`options_zh.rs`](../crates/retrobox-emulator/src/libretro/options_zh.rs) / [`options_zh_keys.tsv`](../crates/retrobox-emulator/src/libretro/options_zh_keys.tsv) / [`options_zh_values.tsv`](../crates/retrobox-emulator/src/libretro/options_zh_values.tsv)）**：
  - 将原散落于 `callbacks.rs`、`options.rs` 与 `env.rs` 的 22 个进程内全局可变静态状态收敛至 `SessionContext` (`session()`)，统一由 `clear_session_env_state()`、`clear_hw_render()` 与 `reset_rumble()` 管理生命周期与 `PINNED_CSTRINGS` 驻留池；
  - 将 `options_zh.rs` 中 861 条说明文案与 445 条候选值映射外置为 TSV 表格经 `include_str!` 编译嵌入并保留静态排序回归测试。
- **跨 crate 共享辅助函数与构建/更新加固（[`retrobox-domain`](../crates/retrobox-domain/src/lib.rs) / [`bios.rs`](../crates/retrobox-platform/src/bios.rs) / [`catalog.rs`](../crates/retrobox-library/src/catalog.rs) / [`cover_extract.rs`](../crates/retrobox-library/src/cover_extract.rs) / [`view_model.rs`](../crates/retrobox-app/src/view_model.rs) / [`updater.rs`](../crates/retrobox-app/src/updater.rs) / [`build.rs`](../crates/retrobox-app/build.rs) / [`build-cores-macos.sh`](../prototype/scripts/build-cores-macos.sh) / [`build-cores-linux.sh`](../prototype/scripts/build-cores-linux.sh) / [`build-cores-windows.ps1`](../prototype/scripts/build-cores-windows.ps1)）**：
  - 将 `hash_bytes`/`hash_file`、`find_ci_child`、`ZArchiveFooter`/`read_zarchive_footer` 收敛至 `retrobox-domain`，消除 `bios.rs`、`disc.rs`、`catalog.rs` 与 `cover_extract.rs` 重复实现；以 `io::ErrorKind` 枚举结构化映射 `launch_io_error` 替换英文错文字符串匹配；
  - 将 `retrobox-app/build.rs` 与 `retrobox-video/build.rs` 的 macOS 默认部署目标收敛至 `15.0`；加固 `updater.rs` Windows 便携更新脚本（精确 PID 匹配、`60` 轮退出等待、`robocopy` `errorlevel 8` 错误检查、自动回滚与仅成功后清理 `.bak`）；在三端核心构建脚本为此前未钉死的 `FBNEO_REV`、`RUFFLE_REV`、`FREEJ2ME_REV`、`VITA3K_REV`、`CEMU_REV`、`PPSSPP_REV` 锁定上游实测 commit SHA。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**279 passed, 0 failed, 43 ignored**（`retrobox-app` 67 passed / 38 ignored，含迁出后的 `ui_tests` 34 passed / 2 ignored、`retrobox-domain` 22 passed、`retrobox-emulator` 77 passed / 1 ignored、`retrobox-library` 37 passed、`retrobox-platform` 8 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 48 passed / 3 ignored）。
- `bash -n prototype/scripts/*.sh` & `python3 prototype/scripts/check-docs.py`：**0 语法错误 / 43 markdown 0 断链**。

## v0.3 优化演进第三批（Batch 3A）：Slint 响应式/共享组件、空闲降频、LRU 与懒加载封面（2026-12-25）

### 完成清单
- **共享 UI 组件与 `760×480` 全界面响应式适配（[`window_chrome.slint`](../crates/retrobox-ui/ui/components/window_chrome.slint) / [`settings_row.slint`](../crates/retrobox-ui/ui/components/settings_row.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`home_page.slint`](../crates/retrobox-ui/ui/pages/home_page.slint) / [`library_page.slint`](../crates/retrobox-ui/ui/pages/library_page.slint) / [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) / [`gfx_overlay.slint`](../crates/retrobox-ui/ui/pages/gfx_overlay.slint) / [`about_overlay.slint`](../crates/retrobox-ui/ui/pages/about_overlay.slint)）**：
  - 抽取跨页复用的 `WindowDragArea` 与 `WindowCaptionButtons` 消除 `app.slint` / `playing_page.slint` 重复实现；将 `InlineSettingsRow` 统一合入自适应宽度的 [`SettingsRow`](../crates/retrobox-ui/ui/components/settings_row.slint)；
  - 收敛 `760×480` 最小窗口布局：顶栏动态折叠品牌副字/同步药丸文字/时钟，首页轮播与空库引导卡片按容器高度缩放，`LibraryPage` 网格避让单平台告警条并居中空态，`DetailPauseOverlay` 动作区包入 `Flickable` 自动滚随并隔离底部工具栏，`GfxOverlay` 改为响应式 `panel-w` 并补充 `PSV` / `WIIU` 生效提示，`SettingsPage` 为第 3 类接入 `Flickable`、缩短「解除配对 / Unpair device」、调整第 4 类标题/标签栏防撞并补充 PSV `.pup` 与 Wii U `mlc01`/`keys.txt` 提示，第 7 类与 `AboutOverlay` 改用 `preferred-height` 动态计算滚动高度。
- **游玩 HUD 协调、PSV/Wii U 快捷能力与核心选项筛选（[`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) / [`core_options_overlay.slint`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs)）**：
  - `PlayingPage` 顶部空闲热区收窄为 `24px`，四角 `PerfHud` 在 `touch-controls` 开启时智能避让虚拟肩键与方向键；`VirtualPad` 新增 `L2/R2/L3/R3` 扩展触发键与 PSV「背部触控 (L2)」锁存按钮（与暂停页快捷键双向同步，退出/重开自动复位）；
  - 游玩页顶栏与暂停页新增 Wii U `TV / GamePad` 分屏布局（`cemu_screen_layout1`）一键切换并在纯 TV 视图通过 `map_stylus_coords` 屏蔽误触点击；`CoreOptionsOverlay` 新增关键字搜索与 `All / Video / Audio / Input / System` 分类筛选。
- **空闲轮询降频、真 LRU 缓存与视口懒加载解码（[`cover_cache.rs`](../crates/retrobox-app/src/cover_cache.rs) / [`library_presenter.rs`](../crates/retrobox-app/src/library_presenter.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs)）**：
  - 主循环 `start_main_loop` 通过 `compute_loop_interval_ms` 在纯静态菜单态将轮询间隔从 `16ms` 降频至 `250ms`（活跃手柄/配对/扫描/元数据批处理态为 `32ms`，游玩态维持动态帧间隔），并将时钟/配对倒计时/元数据检测切换为单调时间 `Instant` 节拍；
  - `cover_cache` 升级为通用 `BoundedLru`（封面 320 条 / Backdrop 64 条命中尾部提升）；`missing_core_set()` 改为空初始化避免 UI 线程同步探测核心（后台完成后 `sync_core_missing_into_ui` 增量刷新徽章），`refresh_library` 仅预解码首屏前 36 项并由 2 线程有界 LIFO `LazyCoverPool` 在滚动 `apply_grid_window` 时按需懒加载解码其余可见封面。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**279 passed, 0 failed, 43 ignored**（`retrobox-app` 67 passed / 38 ignored、`retrobox-domain` 22 passed、`retrobox-emulator` 77 passed / 1 ignored、`retrobox-library` 37 passed、`retrobox-platform` 8 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 48 passed / 3 ignored；含 `BoundedLru` 2 项、`bindings::batch3a_tests` 3 项及 Slint `batch3a_` UI 回归 2 项）。
- `python3 prototype/scripts/check-docs.py`：**Verified 43 markdown files: 0 broken relative links**。

## v0.3 优化演进第二批：进程生命周期/IPC/启动与 Metal GPU 性能加固（2026-12-25）

### 完成清单
- **Libretro 生命周期与隔离进程 IPC 加固（[`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) / [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`core_process_win.rs`](../crates/retrobox-emulator/src/core_process_win.rs)）**：
  - `PINNED_CSTRINGS` 改用 `HashSet<Box<CStr>>` 实现 $O(1)$ 去重驻留；`clear_session_env_state` 统一清理 `PIXEL_FORMAT`、`ROTATION`、`KEYBOARD_CALLBACK`、`FRAME_TIME_CALLBACK`、`DISK_CONTROL`、`HW_RENDER`、`RUMBLE_STATE` 与完整 `CallbackState`，并在 `unload_rom()` 与 `load_game()` / `start_hw_render()` 失败路径兜底清理（新增 `pinned_cstrings_deduplicate_and_survive_hashset_rehash` 与 `clear_session_env_state_resets_callbacks_and_video_globals`）；
  - `Runtime::restart` / `load_state` / `serialize_state` 接入 RAII `SimUnpauseGuard`，`unload_game` 在后台核心线程超时分离或bounded加锁失败时同步摘除失活核心句柄；
  - `core_process` 按平台区分 `quit_grace_window_for_platform`（Wii U/PSV 等重核 `2500ms` 落盘窗口，默认 `120ms`）并增加基于 `save_dir` 的 `ACTIVE_SAVE_REAPERS` 回收屏障；新增 `"RBIP"` v1 IPC 握手校验；统一 `CtrlMsg::StepFrame` 与 `actor_loop` 复用 `apply_frame_reply_telemetry`（修复预热帧丢失 `av_update` 动态帧率/采样率与遥测）；按平台分档 SHM 槽位（2D `4 MiB` vs 3D `36 MiB`，同步穿透 Windows `ENV_SHM_SLOT_BYTES`）；音频缓冲区/读超时设置与每 15 帧采样 `process_cpu_us()` 复用减少热路径分配与系统调用（新增 5 项单测验证）。
- **纯 Rust RFC 8878 Zstd 与启动/启动后 IO 提速（[`zstd_pure.rs`](../crates/retrobox-library/src/zstd_pure.rs) / [`cover_extract.rs`](../crates/retrobox-library/src/cover_extract.rs) / [`metadata.rs`](../crates/retrobox-library/src/metadata.rs) / [`bios.rs`](../crates/retrobox-platform/src/bios.rs) / [`main.rs`](../crates/retrobox-app/src/main.rs) / [`app_context.rs`](../crates/retrobox-app/src/app_context.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
  - 新增纯 Rust `zstd_pure` 解压器（Raw/RLE/Compressed 块、Huffman 权重/4 流、FSE NCount 与重放偏移，通过官方 `zstd -19` 真实帧对比回归），替换 `.wua` 提取对 `zstd` 外部子进程的依赖，保持 `Cargo.lock` 零新增外部依赖；
  - `BiosReport::inspect` 对超过 `2 MiB` 的大型固件（如 PSV `.pup`）跳过整包读取与 SHA-256（小文件改用流式 `BufReader` 哈希，`apply_bios_report` 按 `file.directory` 区分目录与未哈希文件）；
  - `LaunchSource::Library` 在文件 `(size, modified_at)` 未变且 `size > 64 KiB` 时复用已入库 SHA-256；`main.rs` 将 `vulkan_frontend::startup_probe()` 移入后台预热，`AppContext::assemble` 不再无视 `cover_mode` 预先入队，改由 `bindings::run` 后台线程探测 `inspect_cores()` 并在非 `"off"` 时入队封面；主循环缓存 `AUTO_CYCLE_ENABLED` 并将元数据批次 `library.save()` 合并为每 16 批或队列排空/退出时落盘。
- **Metal GPU 64×64 帧探测与宿主探测 TTL 缓存（[`apple_bridge.m`](../crates/retrobox-video/src/enhance/macos/apple_bridge.m) / [`macos/mod.rs`](../crates/retrobox-video/src/enhance/macos/mod.rs) / [`pipeline.rs`](../crates/retrobox-video/src/enhance/pipeline.rs) / [`cadence.rs`](../crates/retrobox-video/src/enhance/cadence.rs) / [`scene_cut.rs`](../crates/retrobox-video/src/enhance/scene_cut.rs) / [`traits.rs`](../crates/retrobox-video/src/enhance/traits.rs) / [`desktop_host.rs`](../crates/retrobox-video/src/enhance/desktop_host.rs)）**：
  - `apple_bridge.m` 新增 `probe_frame_64x64` compute kernel 与共享小缓冲 `rb_macos_iosurface_probe_64x64`，打通 Step 3 零拷贝 `IOSurface` `GpuTexture` 至 `CadenceTracker` / `SceneCutDetector`（同步修复开关插帧首帧因静态去重跳过首次入帧导致的 `fi_keyframes_pushed == 0` 卡住问题，新增单测 `iosurface_gpu_texture_probe_feeds_cadence_and_scene_cut_in_pipeline`）；
  - 为 `rb_macos_display_max_fps()` 与 `DesktopEnhancementHost`（Windows/Linux 刷新率与功耗/热状态探测）增加 2 秒单调时钟 TTL 缓存，避免每帧系统查询开销。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `cargo xwin check --locked --workspace --all-targets --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**272 passed, 0 failed, 43 ignored**（`retrobox-app` 60 passed / 38 ignored、`retrobox-domain` 22 passed、`retrobox-emulator` 77 passed / 1 ignored、`retrobox-library` 37 passed、`retrobox-platform` 8 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 48 passed / 3 ignored）。
- `RUSTFLAGS="-D warnings" cargo test --locked -p retrobox-emulator cemu_core_exposes_metal_gpu_api_and_passes_abi -- --ignored`：**1 passed, 0 failed**。
- `RUSTFLAGS="-D warnings" cargo test --locked -p retrobox-app all_bundled_cores_pass_abi_and_loader_probe -- --ignored`：**1 passed, 0 failed**。

## v0.3 优化演进第一批：高优 UI 修复、并发安全、打包纠偏与包体瘦身（2026-12-25）

### 完成清单
- **UI 交互与双语/状态准确性修复（[`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`helpers.slint`](../crates/retrobox-ui/ui/state/helpers.slint) / [`bios.rs`](../crates/retrobox-platform/src/bios.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs)）**：
  - 修复设置第 3 类「手动输入 IP 地址配对」中 `pin-input` 回车与「配对 / Pair」按钮误调用 `settings-activate(1)` 折叠抽屉的缺陷，统一改派 `settings-activate(4)` 触发 `accept-pairing`，并理顺分类 0 更新条目的焦点视觉顺序（`8 -> 9 -> 10 -> 11`）；
  - 修复 `Detail` 重命名进入输入框未置 `text-edit-active = true` 且 `Esc` 误关抽屉的问题；新增 `UiText.supports-save-state-hint`，打开 `PSV`/`WIIU` 游戏详情页即隐藏 `Del slot` 并显示「使用游戏内原生存档」提示；
  - 修复 `worker_lost` 吞掉底层原因、硬编码中文且对不支持即时存档平台误报「原有即时存档保留」的问题；新增 `BiosReport::summary_localized` 并对 `apply_bios_report` 与语言切换实时双语化；修复关闭未加载游戏前的设置预览测试卡未清空导致慢启动核心闪现测试图的问题（新增回归单测 `batch1_pairing_button_and_detail_rename_guards_work` 与 `summary_localized_switches_between_english_and_chinese`）。
- **配置落盘竞争与后台 Panic 保护（[`prefs.rs`](../crates/retrobox-app/src/prefs.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`library_presenter.rs`](../crates/retrobox-app/src/library_presenter.rs)）**：
  - `AppPrefs::save_atomic` 改用 `PID + AtomicU64` 唯一临时文件名，`save_async` 收敛为单后台写入线程 `retrobox-prefs-writer` 合并连续滑块变更并顺序落盘（新增单测 `concurrent_save_async_preserves_valid_latest_json`）；
  - `UiIo::spawn_lane` 与 `library_presenter::refresh_library` 接入 `std::panic::catch_unwind` 与 `RefreshGuard` RAII 门禁复位，避免后台异常导致 `busy` 或 `REFRESH_IN_FLIGHT` 永久锁死。
- **跨端 `freebios` 路径纠偏与产物瘦身（[`Cargo.toml`](../Cargo.toml) / [`build-windows.ps1`](../prototype/scripts/build-windows.ps1) / [`build-linux.sh`](../prototype/scripts/build-linux.sh) / [`build-cores-macos.sh`](../prototype/scripts/build-cores-macos.sh) / [`build-citra-vulkan.sh`](../prototype/scripts/build-citra-vulkan.sh) / [`build-cores-linux.sh`](../prototype/scripts/build-cores-linux.sh) / [`package-dmg.sh`](../prototype/scripts/package-dmg.sh)）**：
  - 修复 Windows 与 Linux 打包脚本将 `freebios` 放入 `bios/freebios/` 子目录导致 `REQ_NDS` / `melonDS` 无法在根目录识别 `bios7.bin`/`bios9.bin` 的缺陷，统一改为平铺进 `bios/`；
  - 工作区根 `Cargo.toml` 新增 `[profile.release]`（`opt-level = 3`、`lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`）；`build-windows.ps1` 支持有 ImageMagick 时单遍 Release 编译；macOS/Linux 核心构建脚本全部接入 `strip -x` / `strip --strip-unneeded`（实测 `platforms/macos` 由 `391M` 降至 `352M`），Linux `parallel-gx2` 增加 `-static-libgcc -static-libstdc++`，macOS DMG 改用 `ULFO`（LZFSE）。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**260 passed, 0 failed, 43 ignored**（`retrobox-app` 60 passed / 38 ignored、`retrobox-domain` 22 passed、`retrobox-emulator` 70 passed / 1 ignored、`retrobox-library` 34 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 47 passed / 3 ignored）。
- `cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored --nocapture`：**1 passed, 0 failed**（全部 28 平台 / 26 枚剥离本地符号后的 macOS 核心通过 ABI 与加载校验）。
- `bash -n prototype/scripts/*.sh` & `python3 prototype/scripts/check-docs.py`：**0 错误 / 43 markdown 0 断链**。

## v0.3 代码审阅缺陷修复与加固（2026-12-25）

### 完成清单
- **Cemu / `parallel-gx2` Metal 补丁与 `retrobox-video` GPU 生命周期加固（[`cemu-libretro-01-metal-headless.patch`](../prototype/scripts/cemu-libretro-01-metal-headless.patch) / [`cemu-libretro-02-metal-backend.patch`](../prototype/scripts/cemu-libretro-02-metal-backend.patch) / [`crates/retrobox-video/`](../crates/retrobox-video/src/graphics.rs)）**：
  - 修复 `MetalRenderer::CreatePresentationImage`：移除 `NS_STACK_SCOPED` 误标，使用 `IOSurfaceAlignProperty` 与至少 16 字节对齐计算 `kIOSurfaceBytesPerRow`/`kIOSurfaceAllocSize`（避免 `854×480` DRC `SIGABRT`），并将展示环扩至 8 槽、宽高与 `m_presentHasContent` 改为原子发布及 `GetPresentedIOSurface` 锁定查询，非 UMA 机型补充 `blitEncoder->synchronizeResource`；修复 `MetalOutputShaderCache::GetPipeline` / `DrawBackbufferQuad` `shaderIndex = 255` 越界前移至开启 render encoder 之前，并统一 iOS/tvOS `-framework IOSurface` 与 Step 2 无头 Metal SHM 编译隔离。已在 `macOS arm64` 重编验证 `platforms/macos/cemu_libretro.dylib`。
  - `FramePayload::GpuTexture` 引入 `lease: Option<Arc<NativeSurfaceLease>>` 并贯通 `EnhancementPipeline::build_stage_payload`、`video/graphics.rs` 与 `apple_bridge.m`（统一输出像素布局为 `PixelLayout::Bgra8Unorm`、修复 `super_res == Off && !prefer_native` 透传分支、`last_reset_epoch` 场景切换复位、`rb_macos_iosurface_readback` 跨行字节边界校验、非 UMA `MTLStorageModeManaged` 同步、`pendingScaler` 校验后提交与 `fiFlowDirty` 在命令缓冲完成回调内清除）；`gl_frontend` 补充 WGL 共享前解绑当前上下文、FBO/纹理状态保存与共享上下文销毁守卫。
- **Libretro 回调 / IPC / Worker 优雅退出与 UI 零阻塞修复（[`retrobox-emulator`](../crates/retrobox-emulator/src/core_process.rs) / [`retrobox-app`](../crates/retrobox-app/src/graphics/mod.rs)）**：
  - `callbacks.rs` / `env.rs` 增加只增不删的 `PINNED_CSTRINGS` 驻留池，确保 `system_directory`、`save_directory` 与 `ENV_GET_VARIABLE` 交付 C 核心的指针在配置刷新后保持有效（新增回归单测 `pinned_cstrings_survive_reconfiguration_and_wiiu_defaults_native`）。
  - `core.rs` 在 `retro_load_game` 前预写入 `psv`/`wiiu` 等核心内部分辨率（对齐 `platform_default("wiiu").internal == 4` -> `"native"` `1280×720`）、开放 `load_prepared_with_display` 并将 Wii U `port 1..3` 映射至 Pro Controller 子类；`core_process.rs` / `sim_thread.rs` 补齐 `NativeIOSurface` 立即 `retain_iosurface_lease` 持有、`FRAME_STATUS_AV_UPDATE` 动态帧率/采样率透传（新增单测 `frame_rpc_decodes_av_update_dynamic_fps_and_sample_rate`）、非阻塞 `begin_shutdown` + `wiiu`/`psv` 退出前 `unload_rom()` 刷盘及 `InputPoller::pump_gamepad_events` 共享去重。
  - `retrobox-app` 扩充 `macos_shell.m` `RB_GL_SLOTS` 至 16 槽与 `PENDING_GL_BLIT` 槽位数组，避免瞬态 `IOSurfaceLookup` 失败永久锁死零拷贝通路；将截图与封面抓取的 `IOSurface` 像素回读全部迁入 `UiIo` 后台线程，严守 Slint UI 线程零同步大块读盘/像素拷贝红线；暂停/退出确认恢复时清理残留键盘按下状态。
- **平台识别、扫描提取、Windows 构建与 UI 文案收口（[`retrobox-domain`](../crates/retrobox-domain/src/platform/disc.rs) / [`retrobox-library`](../crates/retrobox-library/src/catalog.rs) / [`build-cores-windows.ps1`](../prototype/scripts/build-cores-windows.ps1) / [`retrobox-ui`](../crates/retrobox-ui/ui/pages/about_overlay.slint)）**：
  - `disc.rs` 补齐 ZIP EOCD `comment_len == tail_len - (i + 22)` 校验与精准 `sce_sys/param.sfo` 路径边界；`profiles.rs` 移除未知 `.elf` 回落 `psp`；`validators.rs` + `core.rs` + `catalog.rs` 去除 `valid_wiiu_rom` `ROM_HEAD_BYTES` 放行漏洞，改用 `valid_lazy_rom_path` 按容器尾标/整盘尺校验 `.wua`/`.wud`/`.iso`（补充 1 MiB 垃圾块拒绝及截断 ZIP / x64 ELF 单测）。
  - `catalog.rs` / `cover_extract.rs` 支持不区分大小写 `EBOOT.BIN`/`sce_sys/{param.sfo,icon0.png}` 与嵌套 NoNpDrm `.zip`、限定仅 `*/code/*.rpx` Loadiine 结构才提升祖父目录名（独立 `.rpx` 保留文件名标题）、限制嵌入封面读取上限与 `zstd` 子进程 bounded 读取+等待回收（新增混合大小写/嵌套 ZIP 与独立 `.rpx` 单测）。
  - `build-cores-windows.ps1` 在 `freej2me` 与 `cemu` 段 `finally` 恢复 `$env:Path`（防止污染 `package-windows.ps1` MSVC `link.exe`）；`cover_fallback.slint` 将 `WIIU` 纳入光盘水印，`settings_page.slint` 更新在线源平台数为 `26`，`about_overlay.slint` 补全 `Vita3K` 与 `ParaLLEl GX2 / Cemu (MPL-2.0)` 开源署名。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast`：**258 passed, 0 failed, 43 ignored**（`retrobox-app` 58 passed / 38 ignored、`retrobox-domain` 22 passed、`retrobox-emulator` 70 passed / 1 ignored、`retrobox-library` 34 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 47 passed / 3 ignored）。
- `cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored --nocapture`：**1 passed, 0 failed**（实机加载 `platforms/macos/` 全部 28 平台 / 26 核心，含重编后的 `cemu_libretro.dylib` 与 `vita3k_libretro.dylib`）。
- `RETROBOX_WIIU_CORE="$PWD/platforms/macos/cemu_libretro.dylib" cargo test --locked -p retrobox-emulator cemu_core_exposes_metal_gpu_api_and_passes_abi -- --ignored --nocapture`：**1 passed, 0 failed**。
- `bash prototype/scripts/test-macos.sh`：**通过**（`target/RetroBox.app` Release 打包与 `plutil -lint` `OK`）；`bash -n prototype/scripts/*.sh` & `python3 prototype/scripts/check-docs.py`：**0 错误 / 43 markdown 0 断链**。

## v0.3 M3.4–M3.5（`QA-005`）：28 平台内嵌封面、版本/基线收口、三端 CI 与 macOS 全核实机打包（2026-12-25）

### 完成清单
- **Wii U 内嵌封面提取（[`cover_extract.rs`](../crates/retrobox-library/src/cover_extract.rs)）**：
  - 扩展 `extract_wiiu` 支持 Loadiine 目录（`code/*.rpx` 定位根目录 `meta/iconTex.{png,tga}`）与 `.wua` ZArchive 归档（校验 144 字节页脚 `0x61BF_3A01` / `0x169F_52D6`，扫描 `<TitleID_v*>/meta/iconTex.{png,tga}` 并优先选择基础标题 `00050000*`），纯 Rust 读取未压缩 64 KiB 块（辅以可选系统 `zstd -d -q -c` 解压压缩块），并内置无新增 crate 依赖的 8/24/32bpp（含 RLE）TGA 解码器转码标准 RGBA PNG（保持 `Cargo.lock` `--locked` 离线构建零新增外部依赖）。
- **版本、最低系统基线与打包脚本统一升级（`0.2.0` → `0.3.0`）**：
  - 全部 9 个 workspace crate `Cargo.toml`（与 `Cargo.lock`）、`RetroBox` Slint UI `app-version`、[`platforms/macos/Info.plist`](../platforms/macos/Info.plist)（`0.3.0` / `CFBundleVersion=3` / **`LSMinimumSystemVersion=15.0`**）、[`platforms/windows/retrobox.rc`](../platforms/windows/retrobox.rc) / [`retrobox.manifest`](../platforms/windows/retrobox.manifest)、[`platforms/linux/retrobox.desktop`](../platforms/linux/retrobox.desktop) / [`io.github.retrobox.RetroBox.metainfo.xml`](../platforms/linux/io.github.retrobox.RetroBox.metainfo.xml) 与 [`prototype/scripts/retrobox.nsi`](../prototype/scripts/retrobox.nsi)、`build-macos.sh` / `package-{dmg,linux}.sh` / `package-windows.ps1`、`CORES-PROVENANCE.txt` 统一升至 `0.3.0` 与 `26 cores / 28 platforms`（保留 [`sign-release-manifest.py`](../prototype/scripts/sign-release-manifest.py) `--min-updater=0.2.0` 以兼容 `v0.2.0` 客户端平滑自更新）。
- **三端 CI 基线门禁与核心构建开关（[`.github/workflows/{ci,cores-ci,release}.yml`](../.github/workflows/ci.yml)）**：
  - CI 与发布流水线统一锁定桌面最低基线：**`macos-15`** / **`windows-2022`** / **`ubuntu-22.04`**；
  - `cores-ci.yml` 与 `release.yml` 默认开启 `BUILD_VITA3K=1 BUILD_CEMU=1`（Windows `-BuildVita3k -BuildCemu`，配置 MSYS2 MINGW64、Strawberry Perl、Ninja 与 `C:/vcpkg-cache`；Linux `ubuntu-22.04` 配置 `gcc-12`/`g++-12` 与 LLVM 20 Clang/LLD 并沿用 `MAX_GLIBC=2.35` `readelf` 门禁），断言 26 核心完整打包；同步更新 [`README.md`](../README.md)、[`prototype/CORES.md`](../prototype/CORES.md)、[`platforms/macos/README.md`](../platforms/macos/README.md)、[`platforms/macos/THIRD_PARTY.md`](../platforms/macos/THIRD_PARTY.md) 及 [`slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md)。
- **macOS `arm64` 全 26 核心编齐与 worker 探针兼容（[`smoke.rs`](../crates/retrobox-app/tests/emulator/smoke.rs)）**：
  - 实机执行 `bash prototype/scripts/build-cores-macos.sh vita3k` 编译产出 `platforms/macos/vita3k_libretro.dylib`（`49M`，`otool -L` 确认零 Homebrew 动态依赖），并与 `cemu_libretro.dylib`（`23M`）一同并入 `platforms/macos/licenses/{vita3k-libretro,parallel-gx2}/`；
  - 更新 [`smoke.rs`](../crates/retrobox-app/tests/emulator/smoke.rs) `worker_boots_and_reports_optimal_hw_backend` 识别 `HW_BACKEND_METAL` 与 `out.io_surface` 及 `psv` / `wiiu` 最优后端断言。

### 验证结果
- `cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored --nocapture`：**1 passed, 0 failed**（实机加载 `platforms/macos/` 全部 **28 平台 / 26 核心**通过 Libretro ABI 与扩展名校验，含 `Vita3K@v0.2.1 4250 66ddb35d6` 与 `ParaLLEl GX2@2.6-372-g29f2f1fa`）。
- `bash prototype/scripts/test-macos.sh` + `plutil -lint`/`-p target/RetroBox.app/Contents/Info.plist`：**通过**；产出的 `--release` `target/RetroBox.app` 为 `0.3.0`（build `3`，`LSMinimumSystemVersion=15.0`），内含全部 **26 枚** `*_libretro.dylib`、Temurin `jre` 与 `licenses/{vita3k-libretro/COPYING.txt,parallel-gx2/LICENSE.txt}`，应用冒烟通过。
- `python3 prototype/scripts/check-docs.py` & `bash -n prototype/scripts/*.sh`：**43 markdown 文件 0 断链 / 0 语法错误**。
- `RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` & `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo test --locked --workspace --no-fail-fast --quiet`：**256 passed, 0 failed, 43 ignored**（`retrobox-app` 58 passed / 38 ignored、`retrobox-domain` 22 passed、`retrobox-emulator` 68 passed / 1 ignored、`retrobox-library` 34 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 47 passed / 3 ignored）。
- 说明：完整合法 PS Vita `.vpk` 与 Wii U `.wua`/RPX 实机 10 分钟音画长稳、以及 GitHub CI `ubuntu-22.04`（`readelf <= 2.35`）与 `windows-2022` 云端实跑留待真机测试 ROM 与 CI 触发后复测。

## v0.3 M3.3（`GFX-006`）：macOS 15+ Cemu 原生 Metal 离屏 SHM 与跨进程 `IOSurface` 零拷贝（2026-12-25）

### 完成清单
- **Cemu / `parallel-gx2` macOS 15+ 无头 Metal + 4 槽 `IOSurface` 补丁（[`cemu-libretro-01-metal-headless.patch`](../prototype/scripts/cemu-libretro-01-metal-headless.patch) / [`cemu-libretro-02-metal-backend.patch`](../prototype/scripts/cemu-libretro-02-metal-backend.patch)）**：
  - 修复 `MetalLayerHandle` 无 `NSView` / `CAMetalLayer` 空安全保护；扩展 `MetalRenderer(bool headless)`，新增 `m_compositeTexture`（搭配 `BGRA8Unorm` / `BGRA8Unorm_sRGB` 视图匹配 TV/DRC sRGB 输出状态）、DRC `LibretroDRC` 分/合屏视口合成、4 槽全局可见 `'BGRA'` `IOSurfaceRef` 环与 `waitUntilCompleted()` 提交栅栏；
  - 新增 `src/libretro/libretro_metal.h`（`RETRO_HW_CONTEXT_METAL = 13`、`RETRO_HW_RENDER_INTERFACE_METAL = 8` v1 `set_iosurface`），并在 `libretro_core_options.h` + `CemuLibretro.cpp` 启用 `SelectedGraphicsAPI::Metal`（macOS 默认 `"Metal"`，支持 `cemu_gpu_api = "Vulkan"` Step 1 回退，并在前端未提供 Metal HW Render 时自动降级 Step 2 `CopyPresentedXRGB8888` 离屏 SHM）。
- **Libretro Metal 前端桥与零拷贝 GPU 直采管线（[`metal_frontend.rs`](../crates/retrobox-video/src/metal_frontend.rs) / [`apple_bridge.m`](../crates/retrobox-video/src/enhance/macos/apple_bridge.m) / [`macos/mod.rs`](../crates/retrobox-video/src/enhance/macos/mod.rs) / [`pipeline.rs`](../crates/retrobox-video/src/enhance/pipeline.rs) / [`video/graphics.rs`](../crates/retrobox-video/src/graphics.rs)）**：
  - `metal_frontend` 注册 `RetroHwRenderInterfaceMetal`，捕获核心 `set_iosurface` 提交的 `(io_surface_id, width, height)`，提供 `metal_hw_available` 探针、`IOSurfaceLookup` 持有与 `readback_iosurface_id_rgba`（Step 2 `RETROBOX_WIIU_METAL_SHM=1` 验证及截图按需回读）；
  - `apple_bridge.m` 补齐 `rb_macos_upscale_iosurface`（直接绑定 `'BGRA'` `IOSurface` 至 `MTLFXSpatialScaler` / EASU / PixelArt 与 RetroMask 输出零拷贝 `IOSurface` 环）及 `rb_macos_fi_push_iosurface`（GPU compute 直接转换 `'BGRA'` 至光流金字塔关键帧，免 CPU 拷贝与 `copyFromTexture` 色道错位），打通 `FramePayload::GpuTexture(AppleMetal)` 经过超分/插帧到 Slint 的全链零拷贝。
- **跨进程 worker / IPC / UI 呈现实装（[`ffi.rs`](../crates/retrobox-emulator/src/libretro/ffi.rs) / [`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) / [`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) / [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) / [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`app/graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
  - `render_fit` 将 `wiiu` 在 macOS/iOS 切换为 `Metal -> Vulkan`（`cemu_gpu_api = Metal`、`PreferredHwContext::Metal = 4`），支持 `RETROBOX_WIIU_BACKEND=vulkan` 回退；
  - `core_process` 新增 `HW_BACKEND_METAL = 3` 与 `SHM_SLOT_IOSURFACE_ID = 0xFE`（每帧仅经 Unix Socket 传递 4 字节 `IOSurfaceID`），经 `Runtime::tick_delivered` 交由 `Display`：无滤镜 1:1 直连 `macos_shell::prepare_iosurface_image`（`CGLTexImageIOSurface2D`），开启增强则直接在工作线程 `IOSurfaceLookup` 上 GPU；Perf HUD 标注 `Metal`。

### 验证结果
- `bash prototype/scripts/build-cores-macos.sh cemu`：实机 `macOS arm64`（`MACOS_MINVER=15.0`）自动应用两枚补丁并编出 `platforms/macos/cemu_libretro.dylib`（`23M`，零新增文件编译警告，已链接 `Metal.framework` 与 `IOSurface.framework`）。
- `RETROBOX_WIIU_CORE=.../cemu_libretro.dylib cargo test -p retrobox-emulator cemu_core_exposes_metal_gpu_api_and_passes_abi -- --ignored --nocapture`：**passed**（真机加载 `cemu_libretro.dylib` 通过 `probe_abi`，日志实测 `Metal graphics API selected`，注册 `cemu_gpu_api` 默认 `"Metal"`）。
- `python3 prototype/scripts/check-docs.py` & `bash -n prototype/scripts/build-*.sh prototype/scripts/build-cores-*.sh`：**0 错误 / 0 断链**。
- `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` & `cargo xwin check --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `cargo test --workspace --no-fail-fast`：**255 passed, 0 failed, 43 ignored**（`retrobox-app` 58 passed / 38 ignored、`retrobox-domain` 22 passed、`retrobox-emulator` 68 passed / 1 ignored、`retrobox-library` 33 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 47 passed / 3 ignored；新增 `metal_hw_interface_callback_records_and_clears_surface_id`、`macos_global_iosurface_lookup_and_zero_copy_enhance_roundtrip`、`wiiu_prefers_metal_then_vulkan_on_macos_and_vulkan_then_gl45_on_win_linux`、`frame_rpc_decodes_zero_copy_iosurface_id_without_pixel_payload` 与 `#[ignore]` `cemu_core_exposes_metal_gpu_api_and_passes_abi`；完整合法 Wii U ROM 3D 出帧与几何着色器实机长稳待 QA 阶段配合测试内容复验）。

## v0.3 M3.2（`EMU-008`）：Wii U（`cemu_libretro` / `parallel-gx2`）基线接入（2026-12-25）

### 完成清单
- **平台档案、多格式消歧与兼容核查找（[`profiles.rs`](../crates/retrobox-domain/src/platform/profiles.rs) / [`disc.rs`](../crates/retrobox-domain/src/platform/disc.rs) / [`validators.rs`](../crates/retrobox-domain/src/platform/validators.rs) / [`resolve.rs`](../crates/retrobox-domain/src/platform/resolve.rs)）**：
  - 新增第 28 个平台 `"wiiu"`（`WIIU`，`default_core_stem: "cemu_libretro"`，`needs_bios: false`、`touch: true`、`parked_unload: false`），并让 `resolve_core_path_with_exe` 支持优先查找 `cemu_libretro` 并在缺失时回退查找上游产出的 `parallel_gx2_libretro`；
  - 新增 `sniff_wua_file`（精确校验 ZArchive 144 字节页脚 version `0x61bf3a01` + magic `0x169f52d6` + 长度）、`valid_wiiu_rom`（`WUX0` 圧縮盘头、`0xCAFE` RPX / `0x0014` PowerPC ELF、`WUP-` 盘头、`title.tmd` RSA 头与大包懒加载签名放行）、`sniff_wiiu_iso`（在 GC / PS2 / PS1 之后、PSP 之前消歧 `WUP-` 与 25_025_314_816B WUD）、`sniff_elf_platform`（BE PPC vs LE MIPS `.elf` 区分）以及 `is_wiiu_loadiine_dir` / `is_wiiu_nus_dir`。
- **游戏库扫描、`meta.xml` 标题与元数据 DAT（[`catalog.rs`](../crates/retrobox-library/src/catalog.rs) / [`metadata.rs`](../crates/retrobox-library/src/metadata.rs) / [`bios.rs`](../crates/retrobox-platform/src/bios.rs)）**：
  - `collect_roms` 与 `is_bios_file` 识别 Loadiine（`code/*.rpx`+`content/`+`meta/meta.xml`）与 NUS（`title.tmd`+`.app`/`title.tik`）目录边界，解析 `meta.xml` `<longname_en>`/`<shortname_en>` 实体转义标题，并过滤 `mlc01`/`graphicPacks`/`customGraphicPacks`/`shaderCache`/`keys.txt`（保留用户 `roms/cemu/` 目录可扫）；
  - `REQ_WIIU` 注册可选提示 `Cemu/keys.txt`；`metadata.rs` 接入 `Nintendo_-_Wii_U` 缩略图仓与官方 verified `dat/Nintendo - Wii U.dat`。
- **后端矩阵、`ContentClass` 双屏与全量 Cemu 选项翻译（[`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) / [`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) / [`options_zh.rs`](../crates/retrobox-emulator/src/libretro/options_zh.rs) / [`enhance/options.rs`](../crates/retrobox-video/src/enhance/options.rs)）**：
  - `render_fit` 新增 Apple Step 1 MoltenVK（Vulkan v2 协商 + `cemu_gpu_api = Vulkan`、`cemu_async_shader_compile = enabled`、`cemu_audio_thread = disabled`、`reject_gl_hw_render = true`）与 Win/Linux `Vulkan -> OpenGL 4.5 -> 4.1`（探测精确扩展至 `gl_core_45`）；
  - 接入 `cemu_internal_resolution`（`0.25x`..`3x`）、45+ 个 `cemu_*` 核心选项简体中文翻译、`Both Screens` 等竖堆双屏 `ContentClass::DualScreen` 分割保护，以及 `WIIU` 28 平台图标/GamePad 触摸与切屏提示；
  - `build-cores-{macos,linux,windows}.{sh,ps1}` 与 `build-{macos,linux,windows}` 新增 `libretro/parallel-gx2`（`branch=libretro`）克隆与编译脚本（macOS 传 `MACOS_MINVER=15.0`、Linux 使用 `gcc-12/g++-12` 并走 `GLIBC <= 2.35` 门禁、Windows 走 MSYS2 MINGW64），产物统一归档为 `cemu_libretro.*`（实机核心二进制与 Vulkan 出帧待 CI 编译或本地实装后在 M3.3/M3.4 验证）。

### 验证结果
- `bash -n prototype/scripts/build-*.sh prototype/scripts/build-cores-*.sh` & `python3 prototype/scripts/check-docs.py`：**0 错误 / 0 断链**。
- `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo xwin check --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `cargo test --workspace --no-fail-fast`：**251 passed, 0 failed, 42 ignored**（`retrobox-app` 58 passed / 38 ignored、`retrobox-domain` 22 passed、`retrobox-emulator` 66 passed、`retrobox-library` 33 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 45 passed / 3 ignored；新增 `wiiu_wua_wux_wud_iso_elf_rpx_tmd_identification`、`wiiu_resolves_cemu_with_parallel_gx2_fallback`、`wiiu_scan_loadiine_nus_and_skips_mlc01` 与 Wii U `render_fit` / `bios` / `options_zh` 测试）。

## v0.3 M3.1（`EMU-007`）：PS Vita（`vita3k_libretro`）全链路接入（2026-12-25）

### 完成清单
- **平台档案、格式消歧与固件巡检（[`profiles.rs`](../crates/retrobox-domain/src/platform/profiles.rs) / [`disc.rs`](../crates/retrobox-domain/src/platform/disc.rs) / [`validators.rs`](../crates/retrobox-domain/src/platform/validators.rs) / [`bios.rs`](../crates/retrobox-platform/src/bios.rs)）**：
  - 新增第 27 个平台 `"psv"`（`Vita3K`，核心名 `vita3k_libretro`、`needs_bios: true`、`touch: true`、`parked_unload: false`），放在 `"arcade"` 之后保持无路径 `.zip` 扩展名回落语义；
  - 新增 `valid_psv_rom`（`.vpk` ZIP、`\\x7FPKG`、解包 `SCE\\0`/`\\x7FELF`）、`sniff_zip_platform`（按中央目录区分 `ps1` `.cue`/`.chd`、`psv` `eboot.bin`/`sce_sys/param.sfo` 与街机）及 `is_vita_title_dir`（NoNpDrm 解包目录识别，不暴露裸 `.bin`/`.pup`）；
  - `REQ_PSV` 接入 `vita3k/firmware.pup`、`vita3k/preinst.pup`（必需）与 `vita3k/font.pup`（可选）固件巡检。
- **游戏库扫描、`\0PSF` 标题、`icon0.png` 内嵌封面与在线元数据（[`catalog.rs`](../crates/retrobox-library/src/catalog.rs) / [`cover_extract.rs`](../crates/retrobox-library/src/cover_extract.rs) / [`metadata.rs`](../crates/retrobox-library/src/metadata.rs)）**：
  - `is_bios_file` 与 `collect_roms` 排除 `*.pup` 及 `vita3k`/`ux0`/`uma0`/`gro0`/`grw0` 虚存目录；遇到 `is_vita_title_dir` 直接收录 `eboot.bin` 并阻止递归目录内部资产；
  - 新增 Sony `\0PSF` (`param.sfo`) 解析读取 `TITLE`/`STITLE` 默认标题，`cover_extract::extract_psv` 提取解包目录或 `.vpk`/`.zip` 内 `sce_sys/icon0.png`，`metadata.rs` 接入 `Sony_-_PlayStation_Vita` 缩略图仓与 No-Intro DAT。
- **渲染后端适配、按键、分辨率倍增与中文核心选项（[`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) / [`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) / [`options_zh.rs`](../crates/retrobox-emulator/src/libretro/options_zh.rs) / [`keymap.rs`](../crates/retrobox-emulator/src/keymap.rs) / [`enhance/options.rs`](../crates/retrobox-video/src/enhance/options.rs)）**：
  - Apple 平台强制 `Vulkan/MoltenVK` 路径并预置 `vita3k_memory_mapping = Double Buffer`、`vita3k_async_pipeline = enabled` 与 `reject_gl_hw_render = true`；Win/Linux 首选 `Vulkan`、次选 `OpenGL 4.3+`；
  - 接入 `vita3k_resolution_multiplier`（`1x..4x` / `960×544`..`4×`）至画质菜单，补齐 `vita3k_*` 核心选项简体中文翻译表、现代 `L2/R2/L3/R3` 映射与 `Render3D` 画质增强分类。
- **界面图标/触控提示与核心构建脚本（[`platform_icon.slint`](../crates/retrobox-ui/ui/components/platform_icon.slint) / [`helpers.slint`](../crates/retrobox-ui/ui/state/helpers.slint) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) / [`build-cores-macos.sh`](../prototype/scripts/build-cores-macos.sh) / [`build-cores-linux.sh`](../prototype/scripts/build-cores-linux.sh) / [`build-cores-windows.ps1`](../prototype/scripts/build-cores-windows.ps1)）**：
  - 补齐 27 平台矢量轮廓图标 `PSV`、前屏全画幅触控与暂停 `L2+点击背触` 操作提示；
  - 三端构建脚本接入 `WizzardSK/vita3k-libretro` (`branch=libretro`) 配方：`macos` 使用 `ci-macos-arm64` + `-DCMAKE_OSX_DEPLOYMENT_TARGET=15.0`、`linux` 使用 Clang 20/LLD + `readelf` 强制 `GLIBC <= 2.35`（Ubuntu 22.04 基线）、`windows` 使用 `windows-ninja` + vcpkg `x64-windows-static-md`（真机 `.vpk` 启动出帧验收待 CI 编译出核心二进制后复测）。

### 验证结果
- `python3 prototype/scripts/check-docs.py` & `bash -n prototype/scripts/build-*.sh prototype/scripts/build-cores-*.sh`：**0 错误 / 0 断链**。
- `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo xwin check --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `cargo test --workspace --no-fail-fast`：**248 passed, 0 failed, 42 ignored**（`retrobox-app` 58 passed / 38 ignored、`retrobox-domain` 20 passed、`retrobox-emulator` 66 passed、`retrobox-library` 32 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-video` 45 passed / 3 ignored；新增 `psv_vpk_pkg_zip_and_nonpdrm_dir_identification`、`psv_extracts_icon0_from_unpacked_dir_and_vpk`、`psv_scan_reads_sfo_title_extracts_icon0_and_skips_firmware_dirs` 与 PSV `render_fit` / `bios` 测试）。

## v0.3 M3.0（`INPUT-005`）：共性 Libretro ABI、真双模拟摇杆、多端口与独立存档目录（2026-12-25）

### 完成清单
- **独立 `ENV_GET_SAVE_DIRECTORY` 与资产目录隔离（[`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) / [`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) / [`app_context.rs`](../crates/retrobox-app/src/app_context.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs)）**：
  - 拆分 `set_save_directory` / `SAVE_DIRECTORY` 与 `SYSTEM_DIRECTORY`（未显式设置时平滑回退 `SYSTEM_DIRECTORY` 兼容既有测试），新增 `ENV_GET_CORE_ASSETS_DIRECTORY (30)` 指向系统资产目录。
  - `AppContext::assemble` 默认创建 `<root>/core-saves/`（或尊重 `RETROBOX_SAVE_DIR`）；`ui_io::core_save_dir_for` 为每个平台隔离 `<root>/core-saves/<platform>/` 并通过 `--retrobox-core-worker` `RETROBOX_SAVE_DIR` 与本地装载路径透传，确保 Cemu `mlc01/` 与 PSV `ux0/` 不会污染 BIOS 目录。
- **Libretro ABI 补全（[`ffi.rs`](../crates/retrobox-emulator/src/libretro/ffi.rs) / [`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) / [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）**：
  - 接入 `ENV_SET_GEOMETRY (37)`、`ENV_SET_SYSTEM_AV_INFO (32)` 动态更新运行期分辨率、几何宽高比、采样率与 GL FBO 尺寸，并将实时 `av_info` 逐帧贯通至 `SimThread` 与 Worker；
  - 接入 `ENV_SET_MESSAGE (6)`、`ENV_GET_MESSAGE_INTERFACE_VERSION (59) = 1`、`ENV_SET_MESSAGE_EXT (60)`、`ENV_SHUTDOWN (7)` 与 `ENV_GET_SENSOR_INTERFACE (25 | 0x10000)` 静默中性回调；Worker `FRAME` 响应与 `load_rom` 透传核心错误消息与关闭信号，并将重核预热 `WARMUP_FRAME_TIMEOUT` 放宽至 `25s`。
- **真双模拟摇杆与多端口 `port 0..3` 透传（[`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）**：
  - 定义 4 端口 `ControllerInput { buttons, lx, ly, rx, ry }`；`InputPoller` 支持按插槽追踪 4 路 `gilrs` 手柄，采集左/右物理摇杆并通过 `normalize_axis_with_deadzone` 做可调死区线性重映射与 Libretro Y 轴符号翻转（上负下正），同时保留 0 号端口键盘/D-Pad 满行程左摇杆兜底；
  - `SimThread` 与 Worker `FRAME` 线协议升级为全 4 端口 47 字节帧包透传，完整覆盖左右摇杆与 1–4 人控制器。
- **跨平台无头共享 GL 上下文（[`gl_frontend/{mod,windows,linux,macos}.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) / [`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) / [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs)）**：
  - 接入 `ENV_SET_HW_SHARED_CONTEXT (44 | 0x10000)`，为 Windows WGL（`wglCreateContextAttribsARB(..., share_hglrc)` + `wglShareLists` 回退）、Linux EGL（复用 `EGLDisplay`/`EGLConfig` 传 `share_context`，仅主句柄 `eglTerminate` 防误毁共享显示）与 macOS CGL（`CGLCreateContext(..., primary, ...)`）补齐共享兄弟上下文创建与成对回收。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo xwin check --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `cargo test --workspace --no-fail-fast`：**245 passed, 0 failed, 42 ignored**（`retrobox-app` 58 passed / 38 ignored、`retrobox-domain` 19 passed、`retrobox-emulator` 66 passed、`retrobox-library` 30 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-ui` 0、`retrobox-video` 45 passed / 3 ignored；新增 `gl_shared_context_creates_and_tears_down_cleanly`、`save_directory_is_isolated_from_system_directory`、`geometry_av_info_message_shutdown_shared_context_and_sensor_abi_work`、`dual_analog_and_multiport_input_state_propagate_independently`、`frame_ports_wire_encoding_roundtrips_all_four_ports_and_sticks`、`normalize_axis_applies_deadzone_and_inverts_libretro_y_axis`、`input_poller_routes_dual_sticks_and_keyboard_per_port`、`core_save_dir_isolates_per_platform_outside_bios`）。

## v0.3 工程前置：Debug 编译产物瘦身与 `cargo-sweep` 2 天自动清理（2026-12-25）

### 完成清单
- **减少 debug 编译产物（[`Cargo.toml`](../Cargo.toml)）**：`[profile.dev]` 启用 `debug = "line-tables-only"`（保留完整 panic/backtrace 文件行号定位），`[profile.dev.package."*"]` 设置 `debug = 0` + `strip = "none"`（关闭第三方依赖 DWARF 调试符号并显式保留 macOS proc-macro `.dylib` 元数据）。`target/debug` 实测由先前全量约 **15 GiB**（`deps` `12 GiB`）降至 **6.5 GiB**（`deps` `4.2 GiB`、`incremental` `1.8 GiB`、`build` `442 MiB`、`retrobox` `49 MiB`）。
- **`cargo-sweep` 自动清理旧产物（[`sweep-target.sh`](../prototype/scripts/sweep-target.sh)）**：默认清理 `2` 天前未访问构建产物（支持 `RETROBOX_SWEEP_DAYS` 与 `RETROBOX_SKIP_SWEEP=1`），已自动挂入 [`test-macos.sh`](../prototype/scripts/test-macos.sh)、[`build-macos.sh`](../prototype/scripts/build-macos.sh) 与 [`build-linux.sh`](../prototype/scripts/build-linux.sh)，并提供 `--install-launchd` 直接注册 macOS `com.retrobox.cargo-sweep` 后台定时任务（登录触发 + 每 12 小时执行）。

### 验证结果
- `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：**0 警告 / 0 错误通过**。
- `cargo test --workspace`：**237 passed, 0 failed, 42 ignored**。
- `launchctl print gui/$(id -u)/com.retrobox.cargo-sweep`：实测本机已加载运行，退出码 `0`（日志输出清理验证通过）。

## v0.2 超分辨率与光流插帧 P1–P4 修复及 macOS 零拷贝呈现升级（2026-12-25）

### 根因与阶段性目标
- **帧队列、节律与背压缺陷（P1）**：`SimThread::try_frame` 与 `Remote::try_frame` 曾使用 `q.pop_back()` 导致帧序 LIFO 倒放；重复帧返回时清空在途 `paced_queue`；固定 `4ms`/`8ms` tick 缺乏 VSync 前置提前量与连贯重绘同步；`Display::send` 在 `try_send` 丢帧时过早清空 `last_meta`；`DualScreen.split_y_px` 未随超分倍率缩放；`SuperResMode::Off + FrameGen` 会丢失 CRT/LCD/Scanline 滤镜；`1:1` 尺寸下开启锐化的超分被错误旁路。
- **光流复杂度、热控误触发与节律漂移（P2）**：旧版 Metal 与 `wgpu` 全分辨率暴力搜索在 1440p 下耗时过高；Stage 3 `RetroMask` 在 CPU 串联拉慢插帧；`CadenceTracker` 在短暂停顿/命中定格下误判退化；`ThermalGovernor` 超限阈值过严导致插帧频繁闪断；`apple.mcfi` 错标 `supports_temporal_aux: true` 误导硬件能力。
- **呈现链路拷贝与平台节律对齐（P3–P4）**：超分/插帧结果经 CPU 回读再二次上传纹理增加延迟与内存带宽；Slint 渲染事件循环与显示器 VSync 脱节；`SuperResQuality` 分辨率档位未完全接线；`PerfHud` 以 `out_fps.max(fps)` 掩盖真实呈现帧率且未展示插帧后端/热降档状态。

### 完成清单
- **P1 帧序、元数据与滤镜路径修复（[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`pipeline.rs`](../crates/retrobox-video/src/enhance/pipeline.rs) / [`graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs)）**：
  - `SimThread::try_frame` 与 `Remote::try_frame` 改为严格 FIFO `q.pop_front()`（新增 `try_frame_drains_in_strict_fifo_order`、`remote_try_frame_drains_in_strict_fifo_order`）。
  - `EnhancementTelemetry` 新增 `keep_pacing`、`fg_throttled` 与 `retro_applied_on_gpu`；`Display::accept_output` 在 `keep_pacing = true` 且队列非空时保留在途 `paced_queue` 并按 `1800us` VSync 提前量补偿触发时刻。
  - `Display::send` 抽出 `submit_enhance_job` 与 `should_bypass_to_raw_surface`，在 `try_send` 背压时保留 `dirty` 与 `last_meta` 并在 `1:1` 开启锐化（`sharpness > 0`）时不跳过增强管线。
  - `pipeline.rs` 新增 `scale_content_class` 按输入/输出高度缩放 `DualScreen.split_y_px` 与 `gap_px`；`SuperResMode::Off + FrameGen != Off` 时在原生分辨率执行插帧后补齐 Stage 3 放大与 CRT/LCD/Scanline 遮罩。
- **P2 金字塔光流、GPU RetroMask 与节律/热控稳定（[`cadence.rs`](../crates/retrobox-video/src/enhance/cadence.rs) / [`thermal.rs`](../crates/retrobox-video/src/enhance/thermal.rs) / [`apple_bridge.m`](../crates/retrobox-video/src/enhance/macos/apple_bridge.m) / [`macos/mod.rs`](../crates/retrobox-video/src/enhance/macos/mod.rs) / [`enhance.wgsl`](../crates/retrobox-video/src/enhance/portable/enhance.wgsl) / [`portable/mod.rs`](../crates/retrobox-video/src/enhance/portable/mod.rs)）**：
  - `CadenceTracker` 引入 8 槽位中位数间隔窗口、标准帧率吸附（`20/24/25/30/50/60`）、瞬时重复帧免疫（`prev_dup_streak >= 3`）、`>220ms` 停顿 `stale_history` 重置与 `1.35` 倍率死区。
  - `ThermalGovernor` 放宽瞬时预算超支判据至 `frame_budget_ratio > 1.15` 连续 `overrun_streak >= 24` 才降档插帧。
  - macOS Metal（`fi_downsample_luma` / `fi_flow_coarse` / `fi_flow_refine` / `fi_flow_smooth` / `fi_warp_and_present`）与 `wgpu`（显式 6 绑定 `BindGroupLayout`/`PipelineLayout`、`main_flow_coarse` / `main_flow_smooth` / `main_warp_present` 与 GPU `prev`/`curr` 关键帧复用）统一重构为 2 级亮度金字塔粗到精光流 + 空间一致性平滑 + 遮挡感知双线性合成，并将 Stage 3 `RetroMask`（`apply_retro_mask_msl` / `main_sr`）移入 GPU，避免 CPU 串行回读。
- **P3 VSync 重绘同步与 macOS `IOSurface` → OpenGL 零拷贝呈现（[`macos_shell.m`](../crates/retrobox-app/src/macos_shell.m) / [`macos_shell.rs`](../crates/retrobox-app/src/macos_shell.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`retrobox-video/src/graphics.rs`](../crates/retrobox-video/src/graphics.rs)）**：
  - `bindings.rs` 注册 `ui.window().set_rendering_notifier`（`RenderingSetup` / `BeforeRendering` / `AfterRendering`），结合 `Display::wants_continuous_vsync()` 与 `6/12/16ms` 自适应 tick 驱动 macOS `CADisplayLink` 连续重绘；`retrobox-video` worker 队列提升至 `sync_channel(2)`。
  - macOS `apple_bridge.m` 新增 8 槽位 `IOSurface`（`BGRA8Unorm`）环形缓冲与 `NativeSurfaceLease` 生命周期管理；`macos_shell.m` 接入 `CGLTexImageIOSurface2D`（`GL_TEXTURE_RECTANGLE`）→ FBO `glBlitFramebuffer` → `GL_TEXTURE_2D` 交由 Slint `BorrowedOpenGLTextureBuilder` 零拷贝上屏，仅在截图/设封面时按需调用 `rb_macos_iosurface_readback` 回读 RGBA。
- **P4 质量档位、降采样抗锯齿与真实帧率遥测（[`options.rs`](../crates/retrobox-video/src/enhance/options.rs) / [`macos/mod.rs`](../crates/retrobox-video/src/enhance/macos/mod.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
  - 接线 `SuperResQuality::resolve_output_dims`，区分 `SuperResMode::Quality`（16-tap EASU/RCAS）与降采样 3×3 超采样抗锯齿，修正 `apple.mcfi` `supports_temporal_aux: false`。
  - 移除 `PerfHud` 中 `out_fps.max(fps)` 虚高钳位，改为展示真实呈现 FPS 与 `DisplayPerfInfo` 的 `fg_badge`、`fg_throttled` 状态（`GfxOverlay` 13/16 行契约不变）。

### 验证结果
- `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets`：**0 警告 / 0 错误通过**。
- `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。
- `CARGO_INCREMENTAL=0 cargo test --locked --workspace --no-fail-fast`：**237 passed, 0 failed, 42 ignored**（`retrobox-app` 57 passed / 38 ignored、`retrobox-domain` 19 passed、`retrobox-emulator` 60 passed、`retrobox-library` 30 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-ui` 0、`retrobox-video` 44 passed / 3 ignored；含新增 P1–P4 单元与 GPU 管线测试）。
- `cargo test --locked -p retrobox-video macos_metal_1440p_pyramid_flow_and_iosurface_zero_copy_are_realtime -- --nocapture`：实测 Apple Silicon 1440p Metal 管线 **`sr=4786us, fg_total=1979us (zero_copy=true, native_readback_skip=true)`**；桌面端带真 ROM 的长时间交互游玩回归与 Windows/Linux 实机高刷验证待实机阶段继续补齐。

## v0.2 退出游戏后 Java 子进程与跨核心残留音频彻底回收修复（2026-12-25）

### 问题根因与跨核心排查
- **Java（`freej2me_libretro`）退出残留根因**：`freej2me` 会额外派生 `java -jar freej2me-lr.jar` 子进程并由 JVM 直接通过 `javax.sound` 播放音频；而在 `--retrobox-core-worker` 隔离模式下，`run_worker_session` 将 `LibretroCore` 置于 `ManuallyDrop` 并以 `_exit(0)` 快速退出，父端 `spawn_reaper` 仅在 worker 超过 `120ms` 未退出时才调用 `kill_process_tree` / `job.terminate()`，导致正常退出、`QUIT`/EOF 或应用强退时 `java` 子进程脱离并成为 `PPID=1` 孤儿进程持续发声。
- **跨全核心排查结论**：审计全部 24 枚核心（`nm` / `otool`）与运行时生命周期后确认：`dolphin_libretro`（`fork`/`execvp`）与 `ppsspp_libretro`（`system`）亦存在潜在派生进程风险（`mupen64plus_next` 仅链接 `AudioToolbox` 的 `AudioConverter*` 做编解码而不直连音频硬件，其余核心走统一 `AudioOutput`）；同时发现同进程模式下的 `parked_unload`（`nds`）`unload_game` 漏停 `SimThread`、`Runtime::unload_game` 未统一刷空 `AudioOutput` 与停止手柄震动、`Session::leave` 等待 `1200ms` SRAM 超时未先行暂停/销毁无 SRAM 核心（`java`/`flash`/`psp`/`3ds`/`gc`/`ps2`/`dreamcast`），以及退出整个 App 时未等待 `retrobox-worker-reaper` 结束即返回 `main()` 的竞态。

### 完成清单
- **隔离子进程树与孤儿彻底清杀（[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）**：
  - `spawn_reaper`（抽出共用 `reap_child_and_tree`）在 worker 退出或超时后均**无条件**终止其独立会话进程组（Unix `kill(-pid, SIGKILL)`）或 Job Object（Windows `job.terminate()`），彻底杜绝 worker 快速退出或崩溃后派生子进程存活。
  - 新增 Unix 端 `kill_worker_descendants()`（macOS 基于 `proc_listchildpids` 按 PID 计数语义与 `PROC_PGRP_ONLY` 递归遍历子孙并叠加同 PGID；Linux 遍历 `/proc/<pid>/stat` 子孙链与 PGID）与 `WorkerDescendantGuard`，接入 `run_worker_session` 退出与 `exit_worker`（含 `spawn_parent_watchdog`），确保父进程崩溃或强杀（`SIGKILL`）时 worker 亦会先清杀 `java` 等派生进程再退出。
  - 新增 `Remote::shutdown_and_wait()` 与异步 reaper 句柄跟踪，在退出整个应用前同步完成子进程树回收；握手新增 `supports_sram`（`LibretroCore::has_sram`），避免无 SRAM 核心在退出游戏时排队阻塞。
- **全核心音频/震动/后台线程退出清零（[`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
  - `Runtime::unload_game` 与 `Drop for Runtime` 统一立即清零 `AudioOutput`（`audio.flush()`）、停止手柄震动、停掉 `SimThread`（包括 `parked_unload` 平台）并回收 `Remote`；`LibretroCore::unload_rom` 同步清空未消费的 `audio_samples`。
  - `Session::leave`、`Session::save_with(exit=true)` 与 `Session::shutdown_active_game` 在触发后台操作前同步暂停 worker、停振并刷空音频；无 SRAM 或已失联核心在 `leave` 时 0ms 立即发起 `shutdown_async()`，并在退出 App 时调 `shutdown_and_wait()`；`bindings.rs` 修复 `worker_lost` 吞消息与暂停补充 `audio.flush()`。

### 验证结果
- `python3 prototype/scripts/check-docs.py`：24 份 Markdown **0 断链**。
- `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets`：**0 警告 / 0 错误通过**。
- `CARGO_INCREMENTAL=0 cargo test --locked --workspace --no-fail-fast`：**230 passed, 0 failed, 42 ignored**（`retrobox-app` 56 passed / 38 ignored、`retrobox-domain` 19 passed、`retrobox-emulator` 58 passed、`retrobox-library` 30 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-ui` 0、`retrobox-video` 40 passed / 3 ignored；新增 `reaper_kills_worker_grandchild_even_when_worker_exits_cleanly`、`worker_self_cleanup_kills_direct_children_before_exit` 与 `unload_game_flushes_audio_and_stops_rumble_for_parked_and_regular_platforms`）。
- `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。

## v0.2 发布前 P0–P2 收口完善与全链路回归（2026-12-25）

### 完成清单
- **CI 发布流水线与三端安装包元数据对齐（P0 / `OPS-001`）**：
  - 修复 [`.github/workflows/release.yml`](../.github/workflows/release.yml)：为 Windows 补齐 `choco install nsis` 与产物校验；为 Linux 补齐 FUSE-free 提取版 `appimagetool`、以 `python3-cryptography` 替代 Ubuntu 24.04 会受 PEP 668 拦截的 `pip install cryptography`；修复 `workflow_dispatch` 与 tag push 下 `tag_name` / `BASE_URL` / `prerelease` 一致性，并对正式 tag 发布强制检查 `RETROBOX_UPDATE_PUBKEY_B64` 与 `RETROBOX_RELEASE_SIGNING_KEY`。
  - 修复 [`platforms/macos/Info.plist`](../platforms/macos/Info.plist)（正式命名 `RetroBox` 与 `io.github.retrobox.RetroBox`）、[`build-macos.sh`](../prototype/scripts/build-macos.sh)（动态版本写入 `Info.plist`、ad-hoc/Developer ID 加固签名）与 [`package-dmg.sh`](../prototype/scripts/package-dmg.sh)（支持 `VERSION` 传参、`.sha256` 生成与可选 `notarytool` 公证装订）。
  - 为 [`build-cores-windows.ps1`](../prototype/scripts/build-cores-windows.ps1)（`-BuildCitraVulkan`）与 [`build-cores-linux.sh`](../prototype/scripts/build-cores-linux.sh)（`BUILD_CITRA_VULKAN=1`）补齐基于 `libretro/citra @ ffd1281b` + 8 份 Vulkan 补丁的跨平台构建能力。
- **桌面三端软件内更新引擎与设置 UI 闭环（P0–P1 / `OPS-002`）**：
  - [`crates/retrobox-app/src/updater.rs`](../crates/retrobox-app/src/updater.rs) 新增 `find_portable_root_in`（剥离 Windows 便携 ZIP 顶层 `RetroBox/` 包装目录）、`find_linux_tar_root_in` 与 `prepare_linux_tar_apply`（安全处理 `RetroBox.AppDir/` 与 `portable.txt` 同目录自举替换时的非嵌套 staging/rollback），并将 Windows 便携/NSIS 更新批处理改为等待当前 PID 退出释放句柄、`/PURGE /XD data updates /XF portable.txt` + `errorlevel 8` 自动回滚。
  - [`prefs.rs`](../crates/retrobox-app/src/prefs.rs)、[`app.slint`](../crates/retrobox-ui/ui/app.slint)、[`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) 与 [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) 在保留分类 0既有 `ui-index 0..8` 兼容前提下，补齐「下载取消（保留断点分片）」「跳过此版本」「启动后 3 秒静默自动检查更新开关」「自定义 HTTPS 更新镜像 URL 配置」与完整双语更新日志展示。
- **实体手柄双马达震动与音频时钟驱动帧节奏（P1 / `INPUT-004`、`AUDIO-003`）**：
  - [`crates/retrobox-emulator/src/libretro/`](../crates/retrobox-emulator/src/libretro/env.rs) 接入 `ENV_GET_RUMBLE_INTERFACE`（23）回调、`RUMBLE_STATE` 原子状态与 [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) 28 字节帧头 `(strong, weak)` 透传，在 [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) 与 [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) 接入 `gilrs::ff::EffectBuilder` 双马达执行与设置开关/暂停/卸载自动停振。
  - [`StereoQueue`](../crates/retrobox-emulator/src/runtime.rs) 接入 ±0.5% 动态重采样速率调节（DRC）与欠载平滑衰减消爆音，并与 [`SimThread`](../crates/retrobox-emulator/src/sim_thread.rs) / `Remote::actor_loop` 的 ±1.5ms `compute_paced_frame_duration` 反馈联动（仅在活跃 1× 音频流下生效，无头测试与 2×/4× 快进不漂移）。
- **启动前云端存档检查与密钥轮换迁移（P1 / `SYNC-006`、`SYNC-009`）**：
  - [`crates/retrobox-app/src/ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) 新增 `Session::launch_with_precheck` 与 [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) 启动前 WebDAV 探测（自动拉取云端更新、离线降级本地并轻提示、冲突时暂停启动并在 `SyncOverlays` 三选一确认后自动继续启动）。
  - [`crates/retrobox-sync/src/sync.rs`](../crates/retrobox-sync/src/sync.rs) 新增 `WebDavProvider::reencrypt_remote_slot` 与 `migrate_webdav_encryption`，在 `on_rotate_pairing_key` 轮换配对密钥时在后台以新密钥带 `If-Match` 原地重加密已知云端密文槽位（附端到端 HTTP 单测）。
- **设置页键盘/手柄焦点可达性与 Linux 桌面兼容（P1 / `PLAT-001`、`UI-013`/`UI-014`）**：
  - [`app.slint`](../crates/retrobox-ui/ui/app.slint)、[`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) 与 [`controller_mapper.slint`](../crates/retrobox-ui/ui/components/controller_mapper.slint) 补全分类 2 `WebDAV` 按钮焦点、分类 4 `BIOS / Cores` 键鼠切换（`X`/`→`）与核心清单滚动焦点、分类 5 手柄/键盘视图切换（`ui-index 0`）、手柄视图直发 `start-pad-capture` 及平台作用域（`7 + key-bindings.length`）焦点切换。
  - [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) Linux 拖拽接入 `winit::window::Window::drag_window()` 兼容 Wayland；[`window_shell.rs`](../crates/retrobox-app/src/window_shell.rs) 增加无 `_NET_WM_CM_S0` 混成器 X11 会话原生边框自适应回退；[`build-linux.sh`](../prototype/scripts/build-linux.sh) 打包期暂存宿主 Noto CJK 字体与 `fonts.conf`。
- **许可证归档与全量文档同步（P2 / `LEGAL-001`）**：
  - 三端 `build-cores-*.{sh,ps1}` 与打包脚本自动收集上游核心 LICENSE/COPYING 及 `CORES-PROVENANCE.txt` 进入 `licenses/`，并在 [`platforms/THIRD_PARTY.md`](../platforms/THIRD_PARTY.md) 登记 Citra 固定 commit `ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3` 与 8 份补丁源码溯源。
  - 同步校准 [`platform-adaptation-plan-v0.2.md`](./platform-adaptation-plan-v0.2.md)、[`platforms/macos/README.md`](../platforms/macos/README.md)、[`platforms/macos/THIRD_PARTY.md`](../platforms/macos/THIRD_PARTY.md)、[`final-development-plan-v1.0.md`](./final-development-plan-v1.0.md)、[`final-development-backlog-v1.0.md`](./final-development-backlog-v1.0.md)（含 `.csv`）、[`sync-design-v1.0.md`](./sync-design-v1.0.md) 与 [`slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md)。

### 验证结果
- `python3 prototype/scripts/check-docs.py`：24 份 Markdown **0 断链**。
- `bash -n prototype/scripts/*.sh` 与 `python3 -m py_compile prototype/scripts/sign-release-manifest.py prototype/scripts/check-docs.py`：全部语法通过。
- `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets`：**0 警告 / 0 错误通过**。
- `CARGO_INCREMENTAL=0 cargo test --locked --workspace --no-fail-fast`：**227 passed, 0 failed, 42 ignored**（其中 `retrobox-app` 56 passed / 38 ignored、`retrobox-domain` 19 passed、`retrobox-emulator` 55 passed、`retrobox-library` 30 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 15 passed / 1 ignored、`retrobox-ui` 0、`retrobox-video` 40 passed / 3 ignored）。
- `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：**0 警告 / 0 错误通过**。

## v0.2 开源展示型 README 改版与实机多页面截图沉淀（2026-12-25）

### 完成清单
- **新版 [`README.md`](../README.md) 视觉与信息架构改版**：
  - 顶部居中引入 [`retrobox-icon.svg`](../crates/retrobox-ui/assets/retrobox-icon.svg) 矢量图标、`for-the-badge` 徽章组、锚点快捷导航与首页全幅 Hero 展示图；
  - 新增「界面实机预览」双栏网格画廊（共 9 张真实 Slint UI 截图：首页、游戏库、详情与即时存档、游玩 + `PerfHud`、画面与着色器、核心高级选项、核心与 BIOS 巡检、Pro 手柄蓝图、65% 机械键盘直绑）；
  - 采用 2×2 能力网格、平台家族概览 + 可折叠 `<details>` 26 平台支持矩阵、三端源码构建折叠块与 9-crate 仓库架构索引优化页面呼吸感与可读性。
- **可复现应用页面截图生成器与版本控制边界同步**：
  - 在 [`crates/retrobox-app/src/ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs) 新增受控 `#[ignore]` 用例 `generate_readme_showcase_screenshots`（零外部版权依赖，自绘原创像素/合成波封面与实机游戏场景，经 Slint `AppWindow` `TestingBackend` 导出至 [`docs/screenshots/`](./screenshots/)）；
  - 同步更新 [`AGENTS.md`](../AGENTS.md) 二进制入库白名单，明确允许 `docs/screenshots/*.png` 展示截图入库。

### 验证结果
- `python3 prototype/scripts/check-docs.py`：24 份 Markdown 0 断链（另校验 `README.md` 全部 HTML `src`/`href` 本地路径均解析存在）。
- `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets`：0 警告 / 0 错误通过。
- `CARGO_INCREMENTAL=0 cargo test --locked --workspace --no-fail-fast --quiet`：**219 passed, 0 failed, 42 ignored**（`generate_readme_showcase_screenshots` 通过：`1 passed; 0 failed`）。

## v0.2 渲染后端按系统最优适配架构与多核心真机实测（2026-12-24）

### 完成清单
- **架构演进：由全局固定顺序重构为「宿主 OS × 目标系统」二维最优适配（[`rendering-backend-fit-v1.0.md`](./rendering-backend-fit-v1.0.md)）**：
  - 新增 [`crates/retrobox-emulator/src/libretro/render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs)，以声明式矩阵为全部 26 平台按不同宿主 OS（`macOS` / `Windows` / `Linux` / `iOS` / `Android` / `HarmonyOS`）选定最佳适配核心渲染后端，收敛移除 `options.rs` 与 `core.rs` 重复的 PSP/N64/3DS 硬编码分支及 `ps1` 误标为 GL 的缺陷。
  - 16 个纯 2D/经典/PS1/Java 核心统一走 CPU 精准软件渲染 + 前端 GPU 画质增强；`nds` 全端默认 `Threaded Software`（Win/Linux 可通过 `RETROBOX_NDS_BACKEND=opengl` 显式切换 OpenGL）；3D/Stage 平台按最低 API/Compute 能力排序（Apple 上禁止 3DS 退回 GL `4.1` 与 PS2 退回 `4.2+` OpenGL、修正 `psp` 丢失 `OpenGL` 中间降级档、修正 `ruffle` 在 Apple 禁用 Legacy GL 2.1、`dolphin_libretro` 与 `parallel_dc` 按真实无 CPU 软渲染器边界处理）。
- **跨平台真实图形能力探针（`retrobox-video`）**：
  - [`crates/retrobox-video/src/vulkan_frontend/instance.rs`](../crates/retrobox-video/src/vulkan_frontend/instance.rs) 与 [`mod.rs`](../crates/retrobox-video/src/vulkan_frontend/mod.rs) 新增 `Probe::has_compute_hardware_device()` 与 `vulkan_compute_usable()`（区分仅支持图形与具备 Compute 队列的硬件 GPU，供 `ParaLLEl-RDP`/`ParaLLEl-GS` 判定）。
  - [`crates/retrobox-video/src/gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) 在 macOS CGL、Linux EGL 与 Windows WGL 实现真实版本探针 `gl_core_version_supported(major, minor)` 与 `gl_compat_supported()`（消除非 Windows 端 `modern_gl_core_supported()` 恒返回 `true` 的盲区；macOS 严格 `<= 4.1` 封顶；Linux 严格 `EGL_OPENGL_API` 版本校验）。
- **Libretro 卸载与软渲染 Dupe 帧生命周期修复，以及 Worker Sidecar MoltenVK 路径传递**：
  - [`crates/retrobox-emulator/src/libretro/core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) 修复 `unload_rom()` 在 `retro_unload_game()` 之后二次调用 `hw_render.context_destroy()` 导致 PPSSPP Vulkan/OpenGL 双路卸载 `SIGSEGV` 的缺陷，重构为规范顺序 `destroy_hw_context() -> retro_unload_game() -> teardown_hw_frontend()`（同时兼容 `ParaLLEl-RDP`、Citra、Dolphin、DC 与 PPSSPP）。
  - [`crates/retrobox-emulator/src/libretro/callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs) 补齐 SW 核心在 `ENV_GET_CAN_DUPE` 下的 `NULL` 重复帧复用（`last_sw_frame`），修复 PS1 (`pcsx_rearmed`) 静态片头仅输出 1–3 帧的问题；[`crates/retrobox-emulator/src/core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) 在 macOS `--retrobox-core-worker` 启动时向 `DYLD_FALLBACK_LIBRARY_PATH` 追加 sidecar `libMoltenVK.dylib` 目录，解决 `pcsx2` `Vulkan` 后端内部裸 `dlopen` 寻库崩溃。
- **N64 `ParaLLEl-RDP` 协商、`RefCell` 重入与 `LIVE_FRONTEND_HANDLE` 防护（保留合并）**：
  - [`crates/retrobox-video/src/vulkan_frontend/negotiation.rs`](../crates/retrobox-video/src/vulkan_frontend/negotiation.rs) 传入 `&PhysicalDeviceFeatures::default()` 并统一 `DebugUtils` 过滤；[`crates/retrobox-video/src/vulkan_frontend/readback.rs`](../crates/retrobox-video/src/vulkan_frontend/readback.rs) 增加 `LIVE_FRONTEND_HANDLE` 原子门禁；[`crates/retrobox-app/src/bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) 修复工作进程异常超时轮询 `RefCell` 重入。
- **`PerfHud` 与顶部信息行区分核心渲染与前端 GPU 增强口径**：
  - [`crates/retrobox-app/src/graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs) 将纯软渲染核心 + MetalFX/wgpu 前端增强从误导性的 `"Metal"` 更正为 `"软渲染 · Metal"` / `"SW · Metal"` 或 `"软渲染 · wgpu"` / `"SW · wgpu"`，纯 SW 显示 `"软件"` / `"SW"`，并在游玩页顶部信息栏对全部硬件渲染核心展示实际活跃后端（新增单测 `perf_info_distinguishes_core_and_display_render_badges`）。

### 验证结果
- macOS（`aarch64-apple-darwin`, Apple M5）：
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` 通过（0 warnings / 0 errors）。
  - `CARGO_INCREMENTAL=0 cargo test --locked --workspace` 全量通过（29 组测试）：**219 passed, 0 failed, 41 ignored**（其中 `retrobox-app` 52 passed / 37 ignored、`retrobox-domain` 19 passed、`retrobox-emulator` 52 passed、`retrobox-library` 30 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 14 passed / 1 ignored、`retrobox-video` 40 passed / 3 ignored）。
  - 真实核心与 ROM 验证（详细数据见 [`rendering-backend-fit-v1.0.md`](./rendering-backend-fit-v1.0.md) §7）：
    - `all_bundled_cores_pass_abi_and_loader_probe`：**26 平台 / 24 枚核心全部通过**；`probe_hw_core_renderer_options` 核实全部 8 枚 HW 能力核心的注册枚举值；
    - `worker_boots_and_reports_optimal_hw_backend`（生产 `--retrobox-core-worker` 隔离工作进程）：12 个真实 ROM 平台（`nes`/`nds`/`gba`/`ps1`/`java`/`psp`/`3ds`/`dreamcast`/`n64`/`gc`/`ps2`/`flash`）默认最优后端一次性全通（`25.54s`）；并复测 `RETROBOX_RENDER_BACKEND=opengl`（PSP/DC/N64 GLideN64/GC）、`software`（PSP/N64 Angrylion/PS2 SW）与 `RETROBOX_PS2_BACKEND=parallel-gs` 600 帧存读往返通过；`PPSSPP` Vulkan/OpenGL 双路生命周期、PS1/NDS/3DS/Flash 冒烟通过。
- Windows（`x86_64-pc-windows-msvc` 经 `cargo xwin`）：
  - `RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc` 通过（0 warnings / 0 errors）。
- 文档链接检查：`python3 prototype/scripts/check-docs.py` 通过（24 份 Markdown 0 断链）。

## v0.2 缺少核心 / BIOS 显式界面提示、错误横幅防遮挡与子进程启动报错修复（2026-12-24）

### 完成清单
- **缺少核心前置检出与子进程启动错误透传（不再出现 `failed to fill whole buffer` 裸 EOF）**：
  - 在 [crates/retrobox-domain/src/platform/resolve.rs](../crates/retrobox-domain/src/platform/resolve.rs) 新增 `core_dir_hint_for_os` 与 `missing_core_message`（由 [crates/retrobox-platform/src/cores.rs](../crates/retrobox-platform/src/cores.rs) 与 [crates/retrobox-app/src/app_context.rs](../crates/retrobox-app/src/app_context.rs) 统一复用），并在 `cores.rs` 新增 `CoreFileReport`、`inspect_cores`、`missing_core_platforms` 与 `preferred_core_dir`。
  - [crates/retrobox-app/src/ui_io.rs](../crates/retrobox-app/src/ui_io.rs) 抽取 `check_launch_readiness`，在拉起独立工作进程或加载核心前先检查核心文件与 `needs_bios` 平台（如 NDS）必需固件就绪性，直接给出缺核心文件名、推荐存放目录（如 `cores\`）与环境变量提示。
  - [crates/retrobox-emulator/src/core_process.rs](../crates/retrobox-emulator/src/core_process.rs) 在 `--retrobox-core-worker` 启动握手阶段增加 `__RETROBOX_ERR__:` 错误载荷帧并将裸 `UnexpectedEof` 映射为可读退出提示；核心缺失、`LibretroCore::load` 或 `load_rom` 异常均向父进程透传真实原因。
- **全平台核心 / BIOS 界面显著提示、不遮挡错误横幅与设置「核心与 BIOS」清单**：
  - [crates/retrobox-app/src/library_presenter.rs](../crates/retrobox-app/src/library_presenter.rs) 修复 `update_bios_missing` 仅覆盖 `needs_bios`（`nds`）的局限，改为按 `BiosReport::is_platform_ready` 覆盖所有带必需 BIOS 的平台（`nds`/`psp`/`3ds`/`pcfx`/`segacd`/`saturn`/`dreamcast`/`ps2`），并同步维护 `MISSING_CORE_PLATFORMS`，为 `LibraryGame`、`PlatformCard` 与 `PlatformChip` 统一填充 `core-missing` / `bios-missing` 状态；[crates/retrobox-app/src/view_model.rs](../crates/retrobox-app/src/view_model.rs) 新增 `is_core_or_bios_error`，驱动错误横幅出现「配置核心/BIOS」一键直达按钮。
  - [crates/retrobox-ui/ui/models.slint](../crates/retrobox-ui/ui/models.slint)、[game_card.slint](../crates/retrobox-ui/ui/components/game_card.slint)、[header_pill.slint](../crates/retrobox-ui/ui/components/header_pill.slint)、[home_page.slint](../crates/retrobox-ui/ui/pages/home_page.slint)、[library_page.slint](../crates/retrobox-ui/ui/pages/library_page.slint)、[detail_pause_overlay.slint](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) 与 [settings_page.slint](../crates/retrobox-ui/ui/pages/settings_page.slint) 全面接入「缺核心」「缺 BIOS」彩色角标、首页 Hero/按平台进入警告标、筛选条平台警告圆点及单平台顶部警告条、详情页可点配置入口与设置页「核心与 BIOS」双页签清点列表（含「打开核心存放目录」与「刷新核心 / BIOS 状态」）。
  - [crates/retrobox-ui/ui/app.slint](../crates/retrobox-ui/ui/app.slint) 将 `load-error` 横幅从内容区顶部（原先直接盖住 `LibraryPage` 平台筛选条与排序胶囊）移至内容区底部且改用高不透明深红底色与设置直达按钮。

- **Windows 游戏库路径 `\n`/`\r`/`\t` 子目录转义破坏与 `os error 123` 自愈修复（`catalog.rs`）**：
  - 修复 [crates/retrobox-library/src/catalog.rs](../crates/retrobox-library/src/catalog.rs) 中 `unescape` 原先多轮顺序 `.replace("\\n", "\n").replace("\\t", "\t").replace("\\\\", "\\")` 把 Windows 路径中的 `\\n64`、`\\ngc`、`\\tg16` 误替换为字面换行符/制表符导致启动报 `Invalid name. (os error 123)` 的跨平台缺陷；重写为单遍扫描状态机并补充 `\r` 支持与标题反转义 `unescape(fields[1])`，同步新增 `unescape_tsv_path` 自动将旧版写入 `library.tsv` 中的受损转义控制符（如 `oldgame\\\n64`）无损还原为合法路径（回归单测 `windows_paths_with_n_r_t_subfolders_roundtrip_and_heal_legacy_tsv`）。

### 验证结果
- macOS（`aarch64-apple-darwin`）：
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` 通过（0 warnings / 0 errors）。
  - `CARGO_INCREMENTAL=0 cargo test --locked --workspace` 全量通过：**208 passed, 0 failed, 39 ignored**（含 `worker_startup_error_and_eof_are_readable`、`core_and_bios_error_detection_is_accurate`、`launch_readiness_rejects_missing_core_and_required_bios_cleanly`、`missing_core_and_bios_prompts_and_non_overlapping_error_banner` 与 `windows_paths_with_n_r_t_subfolders_roundtrip_and_heal_legacy_tsv`）。
- Windows（`x86_64-pc-windows-msvc` 经 `cargo xwin`）：`RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc` 与 Release 编译通过，已更新 `target/win-dist/RetroBox.exe`（附带 Buildbot 拉取的 22 枚 `x86_64` 核心 DLL 及 `PPSSPP/assets`）。

## v0.2 触屏/鼠标点击支持拓展至全部可交互核心（NDS / 3DS / Flash / J2ME）（2026-12-24）

### 完成清单
- **全触屏与交互舞台平台标记及核心选项预置**：
  - [crates/retrobox-domain/src/platform/profiles.rs](../crates/retrobox-domain/src/platform/profiles.rs) 为 `3ds`（`citra_libretro`）、`flash`（`ruffle_libretro`）与 `java`（`freej2me_libretro`）启用 `touch: true`（连同既有 `nds` 共 4 个支持画面直点的平台）。
  - [crates/retrobox-emulator/src/libretro/options.rs](../crates/retrobox-emulator/src/libretro/options.rs) 的 `seed_core_options` 为 `3ds` 预置 `citra_touch_touchscreen = "enabled"` 与 `citra_mouse_touchscreen = "enabled"`，为 `java` 预置 `freej2me_pointertype = "Touch"`（点击即直达对应像素坐标，若用户在核心选项切回 `Mouse` 同样支持相对指针移动）。
- **Libretro `DEVICE_POINTER` + `DEVICE_MOUSE` 双通道统一输入管线**：
  - [crates/retrobox-emulator/src/libretro/ffi.rs](../crates/retrobox-emulator/src/libretro/ffi.rs) 与 [callbacks.rs](../crates/retrobox-emulator/src/libretro/callbacks.rs) 新增公共 `PointerInput { x, y, pressed }` 与 `DEVICE_MOUSE (2)` 响应：按帧根据 `video_refresh` / `av_info` 帧尺寸把全画幅归一化坐标换算为 `mouse_delta`（帧结束后自动清零，按住或悬停不累加漂移），同时支持 `ROTATION` 逆旋转、Citra `(0, 0)` 防跳过微偏及 `MOUSE_LEFT` / `POINTER_PRESSED` 精确联动，使仅查询相对鼠标增量的 `ruffle_libretro`（Flash）与支持绝/相对指针的 `citra` / `freej2me` / `melonds` 均可在点击、拖拽与悬停时准确命中目标像素。
  - [core.rs](../crates/retrobox-emulator/src/libretro/core.rs)、[sim_thread.rs](../crates/retrobox-emulator/src/sim_thread.rs)、[core_process.rs](../crates/retrobox-emulator/src/core_process.rs) 与 [runtime.rs](../crates/retrobox-emulator/src/runtime.rs) 打通 `PointerInput`（全画幅 `[0.0, 1.0]` → `[-32767, 32767]` + 悬停/按下标志，`FRAME` IPC 第 3 字节与 `tap_point` / `latched_tap` 保序锁存，防止跨帧快速点击在双线程或独立核心子进程下丢tap）。
- **全画面自适应触控/鼠标热区**：
  - [helpers.slint](../crates/retrobox-ui/ui/state/helpers.slint)、[playing_page.slint](../crates/retrobox-ui/ui/pages/playing_page.slint)、[app.slint](../crates/retrobox-ui/ui/app.slint)、[ui_io.rs](../crates/retrobox-app/src/ui_io.rs) 与 [bindings.rs](../crates/retrobox-app/src/bindings/mod.rs) 将原先仅硬编码为 `NDS` 下半屏（`picture.height / 2`）的 `TouchArea` 扩展为全部支持触屏/鼠标平台（`current-game-touch || UiText.supports-touch(current-game-platform)`）的**整帧视频区域**：兼容 `melonds` 横排/单屏/混合布局与 3DS/Flash/J2ME 全屏交互，支持鼠标点击/悬停/拖拽及触摸屏轻触，并在指针离开画面或启用 `VirtualPad` / 暂停浮层时正确让渡或清空状态。

### 验证结果
- macOS（`aarch64-apple-darwin`）：
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` 通过（0 warnings / 0 errors）。
  - `CARGO_INCREMENTAL=0 cargo test --locked --workspace` 全量通过：**203 passed; 0 failed; 39 ignored**（含 `touch_platform_core_options_and_pointer_mouse_callbacks_work`、`playing_touch_platforms_route_mouse_and_touch_clicks_to_stylus` 与更新后的 `quick_input_survives_one_frame_and_clears`）。
- Windows（`x86_64-pc-windows-msvc` 经 `cargo xwin`）：`RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc` 与 `cargo xwin build --locked -p retrobox-app --all-targets` 通过（0 warnings / 0 errors）。

## v0.2 拆分 Push 快速 CI 与手动触发多平台核心构建流水线（2026-12-24）

- **CI 职责解耦（[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) / [`.github/workflows/cores-ci.yml`](../.github/workflows/cores-ci.yml) / [`README.md`](../README.md) / [`final-development-plan-v1.0.md`](./final-development-plan-v1.0.md)）**：
  - 将日常 `push` / `pull_request` 触发的 `RetroBox Desktop CI` 收敛为轻量验证：仅运行 `docs-lint`（`check-docs.py`）与 `Windows x86_64` / `Linux x86_64` 的 `cargo check --locked --workspace --all-targets`（`-D warnings`）及 `cargo test --locked --workspace --no-fail-fast --quiet`，彻底移除日常推送时的 Homebrew / Ant / MinGW / 24 核心下载编译与精简 JRE 构建；新增 `concurrency` 自动取消旧提交的在飞运行，并通过 `workflow_dispatch` 的 `include_macos` 选项按需启用 macOS Rust 检查（避免 GitHub hosted macOS 队列拥堵卡死常规推送）。
  - 将完整 24 核心拉取/补丁编译（FBNeo / Ruffle / FreeJ2ME）、Temurin `jlink` JRE、`all_bundled_cores_pass_abi_and_loader_probe`（26 平台 ABI/加载验证）与三端打包/Xvfb 冒烟独立迁入手动触发工作流 [`cores-ci.yml`](../.github/workflows/cores-ci.yml)（`workflow_dispatch`，支持 `platform` 选择 `all` / `macos` / `windows` / `linux`），按需执行不再拖慢推送反馈。
- **验证**：
  - 远端先前全核心 CI 运行 `51577458324`（提交 `7028ffa`）：`docs-lint`（5s）、`Windows x86_64`（53m39s：29 组单测 **187 通过 / 0 失败 / 35 忽略** + 24 核与 `dumpbin` 审计 + 26/26 ABI 探针 + `win-dist` 图标导出）与 `Linux x86_64`（31m0s：29 组单测 **187 通过 / 0 失败 / 37 忽略** + 24 核 + 26/26 ABI 探针 + `AppDir`/`.tar.gz` + `Xvfb` GUI 启动）均通过（该轮 `macOS arm64` 因 GitHub hosted 队列容量限制未分配到机器）。
  - 本次工作流拆分后本地回归（macOS arm64）：Ruby YAML 解析验证 `.github/workflows/{ci,cores-ci,release}.yml` 通过、`python3 prototype/scripts/check-docs.py`（23 份 Markdown 0 断链）、`RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` 零警告通过、`cargo test --locked --workspace --no-fail-fast` 全量通过（29 组测试 **201 通过 / 0 失败 / 39 忽略**）。

## v0.2 设置快捷返回、24 平台在线封面/元数据、分平台手柄键盘自定义与关于说明（2026-12-24）

### 完成清单
- **设置页 `Esc` / 手柄 `B` 直返主页面**：修正 [crates/retrobox-ui/ui/app.slint](../crates/retrobox-ui/ui/app.slint) 中 `current-page == "settings"` 下的 `Esc` / 手柄 `B`（`back`）导航逻辑——存在捕获态（`capturing-action != ""`）、`about-open`、文本输入聚焦（`text-edit-active`）或 BIOS 手册弹窗（`settings-category == 3 && manual-open`）时先关闭/退出当前浮层或取消按键采集，否则无论焦点在顶栏、左侧分类栏还是右侧详情区（`ui-zone` = `0`/`1`/`2`）均直接返回 `before-settings`（缺省 `"home"`），消除原本在 `ui-zone == 1` 被锁死无法按 `B`/`Esc` 返回主页面的问题。
- **24 个受支持核心全量接入在线封面与元数据**：
  - 在 [crates/retrobox-library/src/metadata.rs](../crates/retrobox-library/src/metadata.rs) 中实测核对并扩展 `auto_thumbnail_repos` 与 `auto_dat_specs`，覆盖 `PROFILES` 全部 24 个有上游资源支撑的平台（`nes`、`nds`、`gb`、`gba`、`snes`、`megadrive`、`pce`、`arcade`、`ps1`、`psp`、`3ds`、`sms`、`gg`、`atari2600`、`wonderswan`、`ngp`、`pcfx`、`segacd`、`32x`、`saturn`、`dreamcast`、`n64`、`gc`、`ps2`）；`flash` 与 `java` 经 live HTTP 实测 `libretro-thumbnails`（`Adobe_-_Flash`、`J2ME`、`FreeJ2ME`）均返回 `404`，继续保留自定义元数据源或本地/暂停截屏封面兜底。
  - 修复历史缺陷 `AUTO_NOINTRO_BASE` 缺失 `/libretro/` 组织段导致 404 的问题（现统一为 `AUTO_DB_BASE = "https://raw.githubusercontent.com/libretro/libretro-database/master"`），按扩展名细化仓库优先级（`.fds` -> `Nintendo_-_Family_Computer_Disk_System`、`.gbc` -> `Nintendo_-_Game_Boy_Color`、`.wsc`/`.pc2` -> `Bandai_-_WonderSwan_Color`、`.ngc`/`.ngpc` -> `SNK_-_Neo_Geo_Pocket_Color`，`arcade` 支持 `MAME` -> `FBNeo_-_Arcade_Games`）。
  - 光盘压缩镜像（`chd`/`cso`/`rvz`/`wia`/`gcz`/`pbp`/`cue`/`m3u`/`ccd`/`toc`/`gdi`/`cdi`）与超大文件（`> 128 MiB`）跳过无效流式 MD5 改走 `DatIndex.by_normalized_title` 规范化标题匹配（区域优先级 `(USA)` > `(World)` > `(USA, Europe)` > `(Europe)` > `(Japan)`）；封面下载新增 `download_cover_with_fallbacks`（仅 HTTP `404` 依次尝试 `Named_Boxarts` -> `Named_Titles` -> `Named_Snaps` 与备选仓库）。同步更新 [crates/retrobox-ui/ui/pages/settings_page.slint](../crates/retrobox-ui/ui/pages/settings_page.slint) 自动源说明文案。
- **分平台实体手柄与键盘自定义（无单游戏粒度）**：
  - [crates/retrobox-emulator/src/keymap.rs](../crates/retrobox-emulator/src/keymap.rs) 新增 `GAMEPAD_BUTTON_DEFAULTS`、`effective_overrides` 与 `resolve_gamepad_bit`（覆盖全部 16 动作含 `l2`/`r2`/`l3`/`r3`）；[crates/retrobox-emulator/src/runtime.rs](../crates/retrobox-emulator/src/runtime.rs) 修正 `button_bit`/`gamepad_button_code` 对 `LeftTrigger2`/`RightTrigger2`/`LeftThumb`/`RightThumb` 的映射，并在 `InputPoller` 增加 `set_input_bindings`、`set_active_platform`、`poll_for(platform)` 与 `poll_captured_gamepad_button`（运行期按当前平台 `Runtime::tick_raw` 实时生效，无需单独单游戏覆盖）。
  - [crates/retrobox-app/src/prefs.rs](../crates/retrobox-app/src/prefs.rs) 为 `AppPrefs` 增加向后兼容字段 `platform_custom_keys`、`custom_gamepad_buttons` 与 `platform_custom_gamepad_buttons`；[crates/retrobox-app/src/bindings.rs](../crates/retrobox-app/src/bindings/mod.rs) 打通全局（`"all"`）与 26 个平台独立切换、实体手柄 16 键实时采集（设置页定时器直采并带冲突自动互换）与单平台一键重置；[crates/retrobox-ui/ui/components/controller_mapper.slint](../crates/retrobox-ui/ui/components/controller_mapper.slint) 在保留原有布局锚点的前提下新增平台作用域切换条、手柄视图 `pad-bindings` 实时展示及底部 16 个可点手柄芯片与手柄键采集反馈。
- **设置页「关于与说明」分类（第 8 类）与 `Start` 快捷直达**：
  - [crates/retrobox-ui/ui/pages/settings_page.slint](../crates/retrobox-ui/ui/pages/settings_page.slint) 新增第 8 分类 `settings-category == 7`（`关于与说明` / `About & Project`，图标 `info`），集中展示项目简介、26 平台核心/隔离架构、端到端云同步、画质增强、常用快捷键说明以及打开开源许可弹窗（`AboutOverlay`）的入口；[crates/retrobox-ui/ui/app.slint](../crates/retrobox-ui/ui/app.slint) 将设置页侧栏 `zone-count(1)` 增至 `8`，在设置页内按下手柄 `Start` / 键盘 `M`（`nav("menu")`）或点击顶栏「`Start · 关于与说明`」胶囊即可一键跳转至该页（主页/游戏库内 `menu` 仍维持打开抽屉菜单）。

### 本次验证结果
- macOS（`aarch64-apple-darwin`）：
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets` 通过（0 warnings / 0 errors）。
  - `CARGO_INCREMENTAL=0 cargo test --locked --workspace` 全量通过：**201 passed, 0 failed, 39 ignored**（其中 `retrobox-app` 47 passed / 35 ignored、`retrobox-domain` 19 passed、`retrobox-emulator` 42 passed、`retrobox-library` 29 passed、`retrobox-platform` 7 passed、`retrobox-save` 5 passed、`retrobox-sync` 14 passed / 1 ignored、`retrobox-video` 38 passed / 3 ignored；含 `settings_esc_and_gamepad_b_return_to_main_page`、`controller_mapper_supports_per_platform_gamepad_and_key_callbacks`、`settings_about_tab_and_start_shortcut_jump_work`、`auto_provider_covers_all_supported_libretro_platforms_and_redump_titles`、`download_cover_with_fallbacks_tries_snap_when_boxart_returns_404`、`per_platform_overrides_layer_cleanly_over_global_keys_and_gamepad`、`per_platform_gamepad_and_keyboard_bindings_apply_independently` 等新回归）。
- Windows（`x86_64-pc-windows-msvc`，macOS 上经 `cargo xwin`）：`RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc` 与 `cargo xwin build --locked -p retrobox-app --all-targets` 通过（0 warnings / 0 errors）。
- Linux（`linux/amd64` Docker）：本轮因宿主机 Docker Desktop 守护进程未启动（`docker.sock` 不存在）未执行。

## v0.2 暂停画面设为封面与 Windows / Linux 最大化防原生标题栏遮挡（2026-12-24）

- **暂停界面截取当前游戏画面设为封面（[`catalog.rs`](../crates/retrobox-library/src/catalog.rs) / [`cover_cache.rs`](../crates/retrobox-app/src/cover_cache.rs) / [`library_presenter.rs`](../crates/retrobox-app/src/library_presenter.rs) / [`graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) / [`helpers.slint`](../crates/retrobox-ui/ui/state/helpers.slint) / [`pill_button.slint`](../crates/retrobox-ui/ui/components/pill_button.slint)）**：
  - `GameLibrary` 抽取 `custom_cover_target` 并新增 `set_custom_cover_bytes`（`.tmp` + `rename` 原子落盘为 `cover-cache/<sha256>.custom.<ext>` 并持久化索引，同步复用于 `set_custom_cover`）。
  - `Display` 抽取 `current_frame_rgba` 并新增 `capture_frame_as_cover`（`encode_and_store_cover` + `apply_capture_cover_result`），经 `UiIo::run` 在后台线程将当前滤镜输出帧或源帧编码为 PNG、更新封面库、刷新 `reload_cover_and_backdrop` 缓存并回投 UI 增量刷新 `library_games`、`recent_games`（含背景模糊）与 `detail`（遵循 UI 线程纪律，不在事件循环做磁盘与图像编码）；缺失帧或未入库游戏返回 `no-frame` / `no-game` 状态码与提示。
  - `DetailPauseOverlay` 暂停快捷工具栏首行固定 4 键布局（音量/静音、倍速、截图、`设为封面` / `Set Cover`，配套 `PillButton.font-size` 可调与 `UiText.state-label` 的 `cover-updated` / `no-frame` / `cover-error` 双语状态反馈；由于 `toast` 在暂停与详情浮层打开期间隐藏，状态结果直接在暂停面板绿色高亮展示）。
- **Windows / Linux 最大化无边框外壳防护与悬停条收起修复（[`window_shell.rs`](../crates/retrobox-app/src/window_shell.rs) / [`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`retrobox-app/Cargo.toml`](../crates/retrobox-app/Cargo.toml)）**：
  - 根因定位：`winit 0.30` 在 Windows 无边框模式仍向 `GWL_STYLE` 注入 `WS_CAPTION` 且在 `WM_NCACTIVATE` 转发 `DefWindowProc`，最大化时触发系统/Wine 重绘原生标题栏并遮挡顶部 UI；Linux X11/桌面管理器缺乏 `_GTK_HIDE_TITLEBAR_WHEN_MAXIMIZED` 声明且最大化切换时可能重加装饰；`PlayingPage` 在最大化改变按钮位置后未重置 `caption-hovered` 导致顶部控制带粘滞显现。
  - 新增 [`window_shell.rs`](../crates/retrobox-app/src/window_shell.rs)（基于 Slint `unstable-winit-030` + `raw-window-handle-06` 接入原生句柄，提供 `RETROBOX_WINDOW_DECORATED=1` 回退开关配合 `AppWindow.native-frame`）：
    - Windows 安装 Win32 子类（`SetWindowSubclass`）：在 `WM_STYLECHANGING(GWL_STYLE)` 与初始阶段持续剥离 `WS_CAPTION`，在 `WM_GETMINMAXINFO` 按所在显示器 `MONITORINFO.rcWork` 对齐 `ptMaxPosition`/`ptMaxSize`（不遮挡任务栏），在 `WM_NCCALCSIZE`（最大化贴合 `rcWork` 返回 `0`）以及 `WM_NCACTIVATE`（返回 `1`）/ `WM_NCPAINT`（返回 `0`）消除非客户区标题栏绘制。
    - Linux 在窗口创建及每次最大化状态切换后重申 `set_decorations(false)`，并通过动态加载 `libX11.so.6` 写入 `_MOTIF_WM_HINTS`（`[2, 0, 0, 0, 0]`）与 `_GTK_HIDE_TITLEBAR_WHEN_MAXIMIZED = 1`。
  - `PlayingPage` 在 `maximized` / `pause-open` / `use-mac-traffic-lights` 变更及右上方三键点击时清零 `caption-hovered`，避免最大化后指针移出或窗口缩放导致顶部播放控制条滞留遮挡画面。
- **验证**：
  - `python3 prototype/scripts/check-docs.py`：23 份 Markdown 0 断链。
  - macOS 原生：新增单测 `set_custom_cover_bytes_writes_and_persists`、`pause_overlay_set_cover_button_works`、`capture_frame_as_cover_updates_catalog_and_models`、`window_shell_helpers_clamp_work_area_and_strip_caption_bits` 及增强的 `non_macos_frameless_caption_controls_and_playing_strip_work`；`CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets`（0 警告 0 错误）与 `CARGO_INCREMENTAL=0 cargo test --locked --workspace` 全量通过：**194 通过 / 0 失败 / 39 忽略**。
  - Windows `x86_64-pc-windows-msvc` 交叉编译链接（`cargo xwin check --locked --workspace --all-targets` + `cargo xwin build --locked -p retrobox-app --all-targets --xwin-sdk-version 10.0.22621`，`RUSTFLAGS="-D warnings"`）：0 警告、0 错误通过（临时 `target/x86_64-pc-windows-msvc` 于验证后清理以释放磁盘空间）。
  - Linux `x86_64-unknown-linux-gnu`（Docker `retrobox-linux-verify:ubuntu2404-amd64` + `RUSTFLAGS="-D warnings"`）：`cargo check --locked --workspace --all-targets` 0 警告 0 错误；`cargo test --locked -p retrobox-library -p retrobox-app` 通过（`retrobox-library` **27/27**、`retrobox-app` 库 **4/4**、`retrobox` 二进制 **36/36**、集成默认用例 **4/4**，合计 **71 通过 / 0 失败 / 35 忽略**）。

## v0.2 开源化 README、26 平台核心 ABI 探针与三端全核心 CI 流水线（2026-12-24）

- **正式开源 `README.md` 与版本控制边界收口（[`README.md`](../README.md) / [`.gitignore`](../.gitignore)）**：
  - 将根目录 [`README.md`](../README.md) 升级为正式开源项目主页：涵盖 CI/GPL-3.0/v0.2.0 徽标、核心能力、26 平台 / 24 核心总览矩阵、GitHub Releases 三端安装包指引、macOS/Windows/Linux 从源码构建与核心 ABI 验证命令、仓库架构、v0.3 移动端路线及开源协议与非商业限制声明。
  - 在 [`.gitignore`](../.gitignore) 增补排除 `*.dll`、`*.so`、`*.AppImage` 与 `/platforms/*/{jre,PPSSPP,*.jar}`，保证本地或 CI 产出的多平台核心与 JRE 二进制不会误入版本库。
- **26 平台核心加载与 Libretro ABI 探测、BIOS 路径兜底与补丁修正（[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`smoke.rs`](../crates/retrobox-app/tests/emulator/smoke.rs) / [`app_context.rs`](../crates/retrobox-app/src/app_context.rs) / [`freej2me-hide-dock.patch`](../prototype/scripts/freej2me-hide-dock.patch)）**：
  - 提取 `open_and_probe` 并新增 `LibretroCore::probe_abi`，在 [`smoke.rs`](../crates/retrobox-app/tests/emulator/smoke.rs) 新增跨平台验收测试 `all_bundled_cores_pass_abi_and_loader_probe`（检查全部 26 平台核心存在性、系统动态链接加载、Libretro ABI v1 及扩展名交集，无需商业 ROM 即可在三端无头 CI 跑通）。
  - 在 `app_context.rs::bundled_bios_source_with` 增加 Windows 同目录 `bios/` 探测分支；修正 `freej2me-hide-dock.patch` 上下文行，使其在带/不带 `freej2me-macos.patch` 时均能无冲突应用，并校正 `#else` 分支日志参数索引。
- **三端全 24 核心 CI 构建与发布脚本打通（[`build-cores-macos.sh`](../prototype/scripts/build-cores-macos.sh) / [`build-macos.sh`](../prototype/scripts/build-macos.sh) / [`build-cores-windows.ps1`](../prototype/scripts/build-cores-windows.ps1) / [`build-cores-linux.sh`](../prototype/scripts/build-cores-linux.sh) / [`ci.yml`](../.github/workflows/ci.yml) / [`release.yml`](../.github/workflows/release.yml)）**：
  - 新增 [`build-cores-macos.sh`](../prototype/scripts/build-cores-macos.sh) 汇编 21 枚 `apple/osx/arm64` buildbot 核心（ad-hoc 签名）、源码补丁构建 FBNeo / Ruffle（清除 `RUSTFLAGS` + Mach-O LINKEDIT 对齐）/ FreeJ2ME（`.dylib` + `freej2me-lr.jar`）、`PPSSPP/assets`、Homebrew `libMoltenVK.dylib` 与 Temurin `jlink` 精简 JRE；[`build-macos.sh`](../prototype/scripts/build-macos.sh) 同步打包 `jre/`、`freej2me-lr.jar` 与 `PPSSPP/assets`。
  - 修正 Windows / Linux 脚本：将 `citra` 与 `fbneo` 补入 Windows 列表并剔除不存在于 buildbot 的 `freej2me` 项，将核心输出目录对齐 `cores.rs` 的 `platforms/windows-x86_64/` 与 `platforms/linux-x86_64/`，为 `freej2me` 补齐 `CC="gcc -std=gnu17"`（兼容 MinGW GCC 15 C23 严格原型）+ `freej2me-lr.jar`、`PPSSPP/assets` 拉取、清理 Ruffle 编译期 `RUSTFLAGS`、`build-windows.ps1` 免命令行转义 `.rc` 生成并放行 Windows `System32` 系统依赖；更新 [`ci.yml`](../.github/workflows/ci.yml) 与 [`release.yml`](../.github/workflows/release.yml) 为三端全核心构建 + 全单测 + `all_bundled_cores_pass_abi_and_loader_probe` + 严格打包（无跳过缺失核心）+ Linux `Xvfb` 冒烟。

## v0.2 Linux x86_64 本机 Docker + Xvfb 实机验证与脚本/测试修复（2026-12-24）

- **Docker（`ubuntu:24.04` `linux/amd64` + Rosetta 2）实机发现并修复三项问题（[`ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs) / [`retrobox-library/Cargo.toml`](../crates/retrobox-library/Cargo.toml) / [`build-linux.sh`](../prototype/scripts/build-linux.sh) / [`package-linux.sh`](../prototype/scripts/package-linux.sh)）**：
  - **并发冷启动轮询放宽**：[`display_skips_duplicate_frame_jobs_and_reuploads_until_frame_or_option_changes`](../crates/retrobox-app/tests/ui/ui_tests.rs#L1416-L1488) 首次提交帧时因 Mesa `lavapipe` / `wgpu` 线程冷初始化在并发加载下超过 `250ms` 失败；改以本地 `poll_until!` 统一轮询逻辑并将首帧等待上限放宽至 `2000ms`（就绪即立即返回，正常场景耗时不变），同时消除 4 处重复轮询循环。
  - **Rust 1.100 manifest 零告警收口**：将仅用于单测的 `rand = "0.8"` 从 `retrobox-library` `[dependencies]` 移至 `[dev-dependencies]`，消除 `cargo::unused_dependencies` 告警。
  - **Linux 打包脚本与 `.sha256` 标准格式对齐**：[`build-linux.sh`](../prototype/scripts/build-linux.sh) 与 [`package-linux.sh`](../prototype/scripts/package-linux.sh) 支持 `CARGO_TARGET_DIR`（默认仍为 `$WORKSPACE/target`）；修正 `package-linux.sh` 的 `.sha256` 输出为标准 `<digest>  <filename>` 格式，使其与 Windows 脚本一致并可通过 `sha256sum -c`。
- **验证**：
  - 本机 Docker `ubuntu:24.04`（`linux/amd64`，`rustc 1.100.1`，安装与 CI 一致系统开发库及 X11/Mesa/EGL/Vulkan/Xvfb 运行时，`CARGO_TARGET_DIR=/linux-target`）：
    - `cargo check --locked --workspace --all-targets`（`RUSTFLAGS="-D warnings"`）：0 警告、0 错误；
    - `cargo test --locked --workspace --no-fail-fast`：**187 通过 / 0 失败 / 36 忽略**（并发全量运行零崩溃、含 `retrobox_emulator` 40/40 与 `retrobox_video` 35/35 覆盖 `libEGL.so.1` + `Mesa lavapipe`）；另在 `--shm-size=64m` 受限容器实测 `linux_dev_shm_budget_selects_full_compact_or_inline_fallback` 通过；
    - `ALLOW_PARTIAL_CORES=1 bash prototype/scripts/package-linux.sh`：生成 `RetroBox.AppDir` 与 `RetroBox-0.2.0-linux-x86_64.tar.gz`（21 MiB），`desktop-file-validate` 0 告警、`sha256sum -c` 通过、`AppRun --export-icon-png`（182K）成功，`xvfb-run` 拉起 `AppRun` GUI 稳定进入事件循环（Vulkan `libvulkan.so.1` + `VK_EXT_headless_surface` + `llvmpipe`、FreeBIOS 播种、`ui apply` 1.59ms，5s 超时前存活）。
  - 回归复验：`python3 prototype/scripts/check-docs.py`（23 份 Markdown 0 断链）；macOS `test-macos.sh`（**190 通过 / 0 失败 / 38 忽略**）；CrossOver Windows 重编并复验 `retrobox_library`（26/26）与最新 `retrobox` 二进制单测（33/33）。

## v0.2 Windows 本机 CrossOver 实机验证与编译/兼容修复（2026-12-24）

- **Windows 全量交叉编译修复（[`core_process_win.rs`](../crates/retrobox-emulator/src/core_process_win.rs) / [`retrobox-app/Cargo.toml`](../crates/retrobox-app/Cargo.toml) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`macos_shell.rs`](../crates/retrobox-app/src/macos_shell.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs)）**：
  - 使用 `cargo xwin build --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`（搭配 LLVM `clang-cl` / `llvm-mt` / `llvm-rc` 与 `rust-lld`，`RUSTFLAGS="-D warnings"`）实测全量 `x86_64` MSVC 编译与链接，修复此前仅按分 crate `check` 未覆盖的 Windows 编译/告警问题：移除 `core_process_win.rs` 未使用且需 nightly 的 `ChildExt` 导入；在 `retrobox-app` 启用 `Win32_System_Threading` 并为 `bindings.rs::process_cpu_seconds` 补齐 Win32 `GetProcessTimes` 实现（替换 `libc::getrusage`）；补全非 macOS 分支 `minimize_window` 的 `slint::ComponentHandle` 导入与 `ui_tests.rs` / `ui_io.rs` 在 Windows 下的 `-D warnings` 洁净编译。
- **CrossOver 实机测试发现并修复两项 Windows 运行期缺陷（[`catalog.rs`](../crates/retrobox-library/src/catalog.rs) / [`gl_frontend/windows.rs`](../crates/retrobox-video/src/gl_frontend/windows.rs) / [`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) / [`main.rs`](../crates/retrobox-app/src/main.rs)）**：
  - **BIOS 目录分隔符兼容**：CrossOver 运行 `retrobox_library` 时捕获 `is_bios_file` 仅按 `std::path::MAIN_SEPARATOR`（`\`）切分父目录导致斜杠路径未识别的问题；现统一按 `['/', '\\']` 切分，覆盖 Windows 原生反斜杠与混合路径（同步增补 `#[cfg(windows)]` 反斜杠用例）。
  - **Slint GUI WGL 失败自动回退**：CrossOver 实机拉起 `retrobox.exe` 时，Slint 默认 `winit-femtovg` 先通过仅查 legacy WGL 的 `glprobe`，却在事件循环 `resumed()` 请求 `glutin` OpenGL 3.3 Core 时因 Wine macOS 驱动 `WGL_ARB_create_context` 返回 `[2095] OS Error 8341`（`ERROR_INVALID_VERSION_ARB`）直接退出；现于 [`gl_frontend/windows.rs`](../crates/retrobox-video/src/gl_frontend/windows.rs) 新增不回退 legacy 的严格探测 `probe_modern_wgl_context`，并在 [`main.rs`](../crates/retrobox-app/src/main.rs) `configure_platform_ui_backend`（未设置 `SLINT_BACKEND` 时）按 `3.3 Core → 4.1 Core → Slint software` 顺序预选渲染器，兼顾常规 Windows 硬件加速与 CrossOver / VM / RDP 稳定启动。
- **验证**：
  - `RUSTFLAGS="-D warnings" cargo xwin build --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc`：全量 MSVC 二进制零警告通过。
  - 本机 CrossOver `26.3.0`（`steam` bottle / `Microsoft Windows 10.0.19045` + `msync`）：
    - 全部 20 个 Windows 测试二进制逐一运行通过：**187 通过 / 0 失败 / 34 忽略**（含 `retrobox_library` 26/26、`retrobox_video` 36/36、`retrobox_emulator` `windows_pipe_shm_and_nonblocking_shutdown_roundtrip`、33/33 `retrobox` 二进制单测及 `updater` 与非 macOS 标题栏用例）；
    - `retrobox.exe --export-icon-png` 正常生成 182K 图标 PNG；`retrobox.exe` 无环境变量覆盖直接启动 GUI 在 CrossOver 下稳定进入 `Slint software` 渲染回退、Vulkan 物理设备探测（`VK_KHR_win32_surface`）、`freebios` 播种与事件循环（存活 > 4s 无崩退）。
  - macOS 回归验证：`python3 prototype/scripts/check-docs.py`（23 份 Markdown 0 断链）、`CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`（0 警告 0 错误）及 `CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh`：**190 通过 / 0 失败 / 38 忽略**，`RetroBox.app` 打包与 `Info.plist` 校验通过。

## v0.2 M2.6 桌面外壳、Manifest、JRE/CJK 收口、三端打包脚本与 GitHub Actions CI（2026-12-24）

- **Windows / Linux 非 macOS 无边框窗口控制与平滑拖曳（[`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`icon.slint`](../crates/retrobox-ui/ui/components/icon.slint) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`about_overlay.slint`](../crates/retrobox-ui/ui/pages/about_overlay.slint)）**：
  - 引入 `use-mac-traffic-lights`（运行时按 `cfg!(target_os = "macos")` 注入）：macOS 保留左上角悬停三大键与原有控制带避让；Windows 与 Linux 关闭 `MacTrafficLights`并在顶栏右侧及游玩悬浮控制带右上角展示紧凑型原生窗口三键（最小化 `win-minimize` / 最大化还原 / 关闭触发退出确认），同时为游玩带增加 `caption-hovered` 保持机制防悬停收起；`AboutOverlay` 许可提示路径改为跨端通用的 `THIRD_PARTY.md`（[`build-macos.sh`](../prototype/scripts/build-macos.sh) 同步拷贝至 macOS `Contents/Resources/`）。
  - 在 `bindings.rs::bind_window_drag_controls` 为 Windows 接入 `Win32 GetCursorPos` 物理坐标 `/ scale` 采样（与 macOS `CGEventGetLocation` 共享 `compute_drag_target_logical` 抗抖动目标计算），消除跨缩放比拖曳漂移。
- **Windows 应用 Manifest / 图标资源脚本与 Linux 桌面入口 / CJK / FreeJ2ME JRE 补齐（[`retrobox.manifest`](../platforms/windows/retrobox.manifest) / [`retrobox.rc`](../platforms/windows/retrobox.rc) / [`retrobox-app/build.rs`](../crates/retrobox-app/build.rs) / [`retrobox.desktop`](../platforms/linux/retrobox.desktop) / [`metainfo`](../platforms/linux/io.github.retrobox.RetroBox.metainfo.xml) / [`freej2me-hide-dock.patch`](../prototype/scripts/freej2me-hide-dock.patch) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）**：
  - 为 Windows MSVC 接入 PerMonitorV2 DPI、UTF-8 活动代码页、LongPath 与 Common-Controls v6 内嵌清单（`/MANIFEST:EMBED`）及版本资源脚本（图标 `.ico/.res` 在构建阶段由 `retrobox --export-icon-png` 动态生成，符合仓库二进制边界）。
  - 修复 `freej2me-hide-dock.patch`：将 `-Dapple.awt.UIElement=true` 收敛到 `#ifdef __APPLE__`，消除 Windows `_WIN32` 上 `params[2]` 参数错位崩溃；在 `core_process.rs` 新增 `resolve_bundled_jre_dir_in` 与 `configure_bundled_jre_env`，启动 `java` 核心时自动探测 `exe/jre`、`Resources/jre` 或 `../lib/retrobox/jre` 并注入 `JAVA_HOME` 与 `PATH`；新增 `platforms/linux/retrobox.desktop`、`AppStream metainfo` 与跨端许可汇总 [`platforms/THIRD_PARTY.md`](../platforms/THIRD_PARTY.md)。
- **三端全核心构建打包脚本与 GitHub Actions CI / 发布流水线（[`build-cores-windows.ps1`](../prototype/scripts/build-cores-windows.ps1) / [`build-windows.ps1`](../prototype/scripts/build-windows.ps1) / [`package-windows.ps1`](../prototype/scripts/package-windows.ps1) / [`retrobox.nsi`](../prototype/scripts/retrobox.nsi) / [`build-cores-linux.sh`](../prototype/scripts/build-cores-linux.sh) / [`build-linux.sh`](../prototype/scripts/build-linux.sh) / [`package-linux.sh`](../prototype/scripts/package-linux.sh) / [`sign-release-manifest.py`](../prototype/scripts/sign-release-manifest.py) / [`ci.yml`](../.github/workflows/ci.yml) / [`release.yml`](../.github/workflows/release.yml) / [`CORES.md`](../prototype/CORES.md)）**：
  - 补全 Windows `x86_64` 与 Linux `x86_64` 全 24 枚核心收集/编译、Temurin `jlink` 精简 JRE 生成、`dumpbin` / `readelf` 外部依赖审计、Windows 便携 `.zip` + NSIS 安装包生成、Linux `.AppDir` + `.tar.gz` + `.AppImage` 生成、`sign-release-manifest.py` Canonical Ed25519 清单签名，以及三端 CI 与 Tag/Beta GitHub Releases 自动发布工作流。
- **验证**：
  - `python3 prototype/scripts/check-docs.py` & `python3 -m py_compile prototype/scripts/sign-release-manifest.py prototype/scripts/check-docs.py`：23 份 Markdown 0 断链、脚本语法通过。
  - `cargo check -p retrobox-domain -p retrobox-platform -p retrobox-video -p retrobox-ui --all-targets --target x86_64-pc-windows-msvc` 与 `cargo check -p retrobox-domain -p retrobox-platform -p retrobox-video --all-targets --target x86_64-unknown-linux-gnu`：均 0 错误。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh`：**190 通过 / 0 失败 / 38 忽略**（新增 `bundled_jre_lookup_covers_windows_linux_and_macos_layouts` 与 `non_macos_frameless_caption_controls_and_playing_strip_work`），`RetroBox.app`（含 `Contents/Resources/THIRD_PARTY.md`）打包与 `plutil` 校验通过。
  - 待续：合入 CI 后在 `windows-latest` / `ubuntu-24.04` 原生 runner 及真机上完成 Windows/Linux 完整核心二进制链接、`NSIS` / `AppImage` 出包及实机端到端验收；注入正式发布 Ed25519 密钥变量 `RETROBOX_UPDATE_PUBKEY_B64` 与 `RETROBOX_RELEASE_SIGNING_KEY`；下一大版本（`v0.3`）推进 iOS（双通道含侧载 JIT）与 Android 移动端适配。

## v0.2 M2.5 桌面三端软件内版本更新引擎、Ed25519 验签与事务回滚（`OPS-002`，2026-12-24）

- **签名清单、断点续传与事务性回滚核心（[`updater.rs`](../crates/retrobox-app/src/updater.rs) / [`retrobox-app/Cargo.toml`](../crates/retrobox-app/Cargo.toml)）**：
  - 实现 [`ReleaseManifest`](../crates/retrobox-app/src/updater.rs) (`release-v1.json`, `schema = 1`) 解析与 `ring::signature::ED25519` 规范序列化验签（`canonical_signing_bytes` 剔除 `signature_ed25519` 并严格检验 32 字节非全零公钥与 `semver` 升级比较）；默认指向 GitHub Releases（`stable`: `releases/latest/download/release-v1.json`；`beta`: `releases/download/beta-latest/release-v1.json`），支持 `RETROBOX_UPDATE_MANIFEST_URL`、`RETROBOX_UPDATE_REPO`、`AppPrefs::update_mirror_url` HTTPS 镜像，禁止非 HTTPS 外部降级 URL。
  - 实现 `download_and_verify_artifact`（HTTP `Range` 分块断点续传至 `<data_dir>/updates/<version>/download.part`，支持节流进度回调与精确体积 + `SHA-256` 校验，校验失败清理残片）；支持按安装形态自动选择 `macos-{arch}-app-zip`、`windows-x86_64-{installer,portable}`、`linux-x86_64-{appimage,tar}` 工件。
  - 实现 `apply_tree_with_rollback`、`apply_single_file_with_rollback`、`apply_staged_package` 与 `spawn_relaunch_or_helper`（macOS `.app` 备份替换 + `open -n` 重启；Linux `AppImage` 原子替换 / tarball 保留 `data/` 替换；Windows NSIS 安装器或隐藏 `cmd` 助手保留 `data/` 与 `portable.txt`），失败自动将 `.rollback` 还原并保留用户 ROM/存档/配置。
- **异步 UI 绑定、游戏会话保护与偏好持久化（[`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`prefs.rs`](../crates/retrobox-app/src/prefs.rs) / [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`about_overlay.slint`](../crates/retrobox-ui/ui/pages/about_overlay.slint)）**：
  - `AppPrefs` 新增 `update_channel`（`stable` / `beta`）与 `update_mirror_url`；`SettingsPage`「常规与音频」尾部新增 `ui-index = 7`（更新通道 ←/→ 切换）与 `ui-index = 8`（检查更新 / 下载进度百分比 / 验签就绪安装重启），保留既有 `0..6` 焦点索引；`AboutOverlay` 标题动态展示 `v{app-version}`。
  - 网络检查、分块下载、SHA-256 与解包替换全部在后台线程完成并经 `upgrade_in_event_loop` 增量回写 UI；若当前仍有核心在运行，点击安装重启会自动保护性提示先退出当前游戏而不强杀内核。
- **验证**：
  - `python3 prototype/scripts/check-docs.py`：22 份 Markdown 0 断链。
  - `cargo check -p retrobox-ui --target x86_64-pc-windows-msvc`：通过（0 错误、0 警告）。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh`：**188 通过 / 0 失败 / 38 忽略**（新增 `signed_manifest_check_resumable_download_and_rollback_preserve_user_data`、`portable_and_linux_appimage_rollback_and_version_detection`，并在 `p3_settings_key_capture_and_preferences_wiring` 与 `roundtrip_atomic_save_and_load_preserves_fields_without_secrets` 覆盖更新通道/进度 UI 与偏好持久化；本地真实 `TcpListener` 覆盖 `Ed25519` 验签、篡改拦截、`HTTP 206` 断点续传与故障注入回滚零丢存档），`RetroBox.app` 打包与 `plutil` 校验通过。

## v0.2 M2.3 跨平台 GL（CGL/WGL/EGL）、Vulkan 多卡选卡与桌面画质增强宿主（2026-12-24）

- **跨平台无头 OpenGL 前端拆分与动态符号分发（[`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs) / [`macos.rs`](../crates/retrobox-video/src/gl_frontend/macos.rs) / [`windows.rs`](../crates/retrobox-video/src/gl_frontend/windows.rs) / [`linux.rs`](../crates/retrobox-video/src/gl_frontend/linux.rs) / [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs)）**：
  - 将原 macOS 独占 `gl_frontend.rs` 拆分为「共享 `GlProcs` + FBO/`read_pixels` + `bind_framebuffer_redirect` 公共层」与三端无头上下文后端：
    - macOS 保留 CGL 3.2 Core/Legacy 无 drawable 上下文；
    - Windows 基于 `windows-sys` (`Win32_Graphics_OpenGL` / `Gdi` / `WindowsAndMessaging`) 以隐藏 `1×1` dummy `HWND` 激活 `wglCreateContextAttribsARB` / Legacy WGL 上下文，并通过 `wglGetProcAddress`（过滤 `-1/1/2/3` 哨兵值）+ `opengl32.dll` `GetProcAddress` 动态解析 GL 函数；
    - Linux 通过 `libc::dlopen("libEGL.so.1")` + `libOpenGL.so.0` / `libGL.so.1` 动态加载 `EGL_MESA_platform_surfaceless` / `EGL_KHR_surfaceless_context` 或 `1×1` Pbuffer，零 X11/Wayland 头文件编译依赖。
  - 在 `gl_frontend` 新增 `begin_teardown_restore_guard` 替代 `core.rs::unload_rom` 的裸指针 `cgl_current/cgl_set`，在 Windows（`HDC + HGLRC`）与 Linux（`EGLDisplay + draw/read + ctx`）卸载核心时同样无损恢复或置空 Slint/外部 GL 上下文。
- **跨平台 Vulkan Loader、无头 Surface 与多 GPU 选卡优先级（[`vulkan_platform/`](../crates/retrobox-video/src/vulkan_platform/mod.rs) / [`device.rs`](../crates/retrobox-video/src/vulkan_frontend/device.rs) / [`instance.rs`](../crates/retrobox-video/src/vulkan_frontend/instance.rs) / [`negotiation.rs`](../crates/retrobox-video/src/vulkan_frontend/negotiation.rs)）**：
  - 新增 [`vulkan_platform/windows.rs`](../crates/retrobox-video/src/vulkan_platform/windows.rs)（`vulkan-1.dll` + `VK_KHR_surface` / `VK_KHR_win32_surface`）与 [`vulkan_platform/linux.rs`](../crates/retrobox-video/src/vulkan_platform/linux.rs)（`libvulkan.so.1` + `VK_KHR_surface` / `VK_EXT_headless_surface`），统一 `vulkan_platform::{INSTANCE_EXTENSIONS, DEVICE_EXTENSIONS, INSTANCE_FLAGS}` 导出；`negotiation.rs`（v1/v2）为 Windows / Linux Dolphin 等依赖非空 `SurfaceKHR` 的核心补齐隐藏 Win32 / Headless surface 协商通路。
  - 新增 `score_physical_device` 与 `select_preferred_physical_device` 并接入 `create_device` 与 v1/v2 协商选卡（独显 > 核显 > 虚拟 GPU > 其它硬件 > CPU / `llvmpipe` / `lavapipe` / `SwiftShader` / `Microsoft Basic Render`），避免双显卡笔记本或 Linux Mesa 容器误选软件渲染器；新增 `Probe::has_hardware_device()` 与 `vulkan_hardware_usable()`，使 [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) 在 macOS / Windows / 非 OHOS Linux 下自动探测硬件 Vulkan 后启用 PPSSPP Vulkan 渲染并在无硬件 Vulkan 时平滑回退软件模式。
- **Windows / Linux 桌面 `PlatformEnhancementHost`（[`desktop_host.rs`](../crates/retrobox-video/src/enhance/desktop_host.rs) / [`enhance/mod.rs`](../crates/retrobox-video/src/enhance/mod.rs)）**：
  - 实现 [`DesktopEnhancementHost`](../crates/retrobox-video/src/enhance/desktop_host.rs)：Windows 经 `EnumDisplaySettingsW(ENUM_CURRENT_SETTINGS)` 与 `GetSystemPowerStatus` 上报屏幕刷新率、供电/省电与低电量状态；Linux 经 `/sys/class/drm/*/modes`（或 `RETROBOX_DISPLAY_HZ`）、`/sys/class/power_supply`、`/sys/firmware/acpi/platform_profile` 与 `/sys/class/thermal/thermal_zone*/temp` 上报刷新率、电源与温控分级，并接入 `build_default_registry()` 与 `PortableWgpuBackend`。
- **验证**：
  - `python3 prototype/scripts/check-docs.py`：22 份 Markdown 0 断链（同步修正 `platform-adaptation-plan-v0.2.md` 与 `video-enhancement-abstraction-plan-v1.0.md` 中的 `gl_frontend` 路径链接）。
  - `cargo check -p retrobox-video --all-targets --target x86_64-pc-windows-msvc`：通过（0 错误、0 警告）。
  - `cargo check -p retrobox-video --all-targets --target x86_64-unknown-linux-gnu`：通过（0 错误、0 警告）。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh`：**186 通过 / 0 失败 / 38 忽略**（新增 `desktop_gl_frontend_creates_and_tears_down_cleanly`、`ranks_discrete_above_integrated_and_software_adapters`、`parses_drm_modes_windows_power_and_linux_thermal_thresholds`），`RetroBox.app` 打包与 `plutil` 校验通过。

## v0.2 M2.2 Windows & Linux 独立核心子进程隔离与跨端 IPC/SHM（2026-12-24）

- **解除 Unix 独享隔离限制并抽象桌面端共享通信协议（[`main.rs`](../crates/retrobox-app/src/main.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）**：
  - 取消 `main.rs` 启动 `--retrobox-core-worker` 入口的 `#[cfg(unix)]` 限制，并将 `uses_isolated_worker_with_override` 扩展至 **macOS / 非 OHOS Linux / Windows 桌面三端** 默认全平台独立子进程隔离（保留 `nds/dreamcast/3ds` 强制隔离与 `RETROBOX_IN_PROCESS_CORES=1` 诊断开关）。
  - 将 `core_process.rs` 内的 `WorkerHandshake`、`read_worker_handshake`、`build_remote_from_stream`、`actor_loop`、`send_frame_rpc`、`handle_control`、`flush_key_events`、`spawn_reaper` 与 `run_worker_session` 提炼为 `#[cfg(any(unix, windows))]` 共享协议层，消除端间 IPC 逻辑重复。
- **Windows Named Pipe / 共享内存 / Job Object 进程树回收后端（[`core_process_win.rs`](../crates/retrobox-emulator/src/core_process_win.rs) / [`retrobox-emulator/Cargo.toml`](../crates/retrobox-emulator/Cargo.toml)）**：
  - 基于 `windows-sys` (`Win32_System_Pipes` / `Memory` / `JobObjects` / `IO` / `Threading`) 新增 Windows 独立子进程传输与回收实现：使用带随机熵后缀的 `PIPE_REJECT_REMOTE_CLIENTS | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED` Named Pipe，`shutdown_async()` 经 `CancelIoEx` + `DisconnectNamedPipe` 微秒级打断阻塞读写；采用 `CreateFileMappingW` + `MapViewOfFile` 双 36 MiB 槽位零拷贝（映射不可用时自动回退管道内联）；子进程启用 `CREATE_NO_WINDOW` 并绑定 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object + 父进程 `SYNCHRONIZE` 阻塞哨兵 + 120ms 优雅超时后 `TerminateJobObject`（覆盖 FreeJ2ME `javaw.exe` 等子孙进程），worker 退出走 `TerminateProcess` 避免 `DllMain` 死锁；接入 `GetProcessTimes` 统计子进程 CPU 微秒耗时。
  - 同步补充 Windows 专属单测 `windows_pipe_shm_and_nonblocking_shutdown_roundtrip`（待 Windows 宿主/CI 实机执行）。
- **Linux `/dev/shm` 配额自适应降级与 `SIGBUS` 防护（[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）**：
  - Linux `ShmMapping::create` 在分配前通过 `libc::statvfs("/dev/shm")` 探测剩余可用字节（保留 4 MiB 安全余量）：充裕时使用双 36 MiB 槽位；遇到 Docker/容器 64 MiB 默认配额时自动降级为双 16 MiB（覆盖 1440p 帧），极端受限（`< 36 MiB`）时优雅跳过 SHM 并回退套接字内联传输，避免运行期触页 `SIGBUS`。
- **验证**：
  - `python3 prototype/scripts/check-docs.py`：22 份 Markdown 0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh`：**183 通过 / 0 失败 / 38 忽略**（新增 `linux_dev_shm_budget_selects_full_compact_or_inline_fallback` 并更新 `isolated_worker_routing_covers_all_desktop_platforms_with_override`），`RetroBox.app` 打包与 `plutil` 校验通过。
  - 交叉编译说明：macOS 宿主机缺少 `libudev`/`alsa` Linux sysroot 及 Windows MSVC C SDK 头文件（`<stdio.h>`），`retrobox-emulator` 对应 Windows/Linux 实机编连与运行时测试将在后续 M2.6 GitHub Actions 原生跑道执行验收。

## v0.2 M2.1 跨平台核心路径解析、数据目录与凭据存储适配（2026-12-24）

- **核心文件名、路径与数据目录跨平台抽象（[`profiles.rs`](../crates/retrobox-domain/src/platform/profiles.rs) / [`resolve.rs`](../crates/retrobox-domain/src/platform/resolve.rs) / [`cores.rs`](../crates/retrobox-platform/src/cores.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`app_context.rs`](../crates/retrobox-app/src/app_context.rs) / [`prefs.rs`](../crates/retrobox-app/src/prefs.rs)）**：
  - 将 26 平台档案表由硬编码 `.dylib` 的 `default_core_file` 重构为无扩展名 `default_core_stem` + `core_filename_for_os` / `PlatformProfile::default_core_filename()`（按 `windows → .dll`、`macos → .dylib`、`linux/android → .so` 解析），同步修正 `core_process.rs` 与 `libretro/{core.rs, env.rs}`、`multicore.rs`、`smoke.rs` 的核心加载及提示逻辑。
  - 在 `resolve.rs` 增加 `strip_windows_verbatim_prefix`（剥离 Windows `\\?\` / `\\?\UNC\` 前缀）与 `resolve_core_path_with_exe`（按环境变量 → `exe_dir/cores` → `exe_dir` → `exe_dir/../Resources` → `exe_dir/../lib/retrobox/cores` → 开发目录顺序探测）；`cores.rs` 新增 `dev_core_dir_for(os, arch)` 并支持 `platforms/common/freebios` 回退 `platforms/macos/freebios`。
  - 在 `app_context.rs` 新增 `default_data_dir_with`（支持 exe 同目录 `portable.txt` 便携模式、Windows `%LOCALAPPDATA%\RetroBox`、Linux `$XDG_DATA_HOME/retrobox` / `$HOME/.local/share/retrobox`、macOS `Application Support/RetroBox`）与 `bundled_bios_source_with` / `copy_missing_tree` 递归播种（涵盖 `PPSSPP/assets` 等嵌套目录且不覆盖用户已有 BIOS），并将启动时 macOS OpenGL 4.1 检测收敛到 `cfg!(target_os = "macos")`。
  - 在 `prefs.rs`（`canonicalize_clean`）与 `bindings.rs`（`open_in_file_manager`）统一剥离 Windows UNC/verbatim 路径前缀。
- **跨平台编译工具链、凭据与版本对齐（`crates/*/Cargo.toml` / [`build.rs`](../crates/retrobox-emulator/build.rs) / [`credentials.rs`](../crates/retrobox-platform/src/credentials.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`vulkan_frontend/`](../crates/retrobox-video/src/vulkan_frontend/device.rs)）**：
  - 将全部 9 个 workspace crate、`platforms/macos/{Info.plist, README.md}` 与 `prototype/scripts/package-dmg.sh` 版本统一升为 **`0.2.0`**（规划详见 [`platform-adaptation-plan-v0.2.md`](./platform-adaptation-plan-v0.2.md)）。
  - `retrobox-emulator/build.rs` 接入 `cc` crate 编译 `log_shim.c` 与 `run_guard.cpp`（移除 `clang` / `clang++` 硬编码）。
  - `retrobox-platform/Cargo.toml` 为 Windows 启用 `keyring` `windows-native`、为 Linux 启用纯 Rust `async-secret-service` + `async-io` + `crypto-rust`（避免编译依赖 C `libdbus`），新增 `NativeCredentialStore::is_native_keyring_available()`；`bindings.rs` 的局域网配对改为按运行时能力判断而不再写死拦截非 macOS 平台。
  - 修复 `retrobox-video/src/vulkan_frontend/{device.rs, instance.rs, negotiation.rs}` 在非 macOS 目标下触发 `#![deny(warnings)]` 的 `unused_mut` 告警。
- **验证**：
  - `python3 prototype/scripts/check-docs.py`：22 份 Markdown 0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `cargo check -p retrobox-domain -p retrobox-platform -p retrobox-ui --target x86_64-pc-windows-msvc`：通过（0 错误）。
  - `cargo check -p retrobox-domain -p retrobox-platform --target x86_64-unknown-linux-gnu`：通过（0 错误；注：macOS 宿主机未安装 Windows/Linux 交叉 C 编译器与 `fontconfig` 头文件，含 `ring` / C sys / Slint Linux 字体探测的其余 crate 将在对应宿主或 GitHub Actions CI 完成全量链接与真机运行验收）。
  - `CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh`：**182 通过 / 0 失败 / 38 忽略**（新增 `resolves_core_filenames_by_target_os_and_strips_windows_verbatim_prefix`、`default_data_dir_maps_windows_linux_macos_and_portable_mode`、`bundled_bios_seeding_copies_nested_assets_without_overwriting_existing`、`is_native_keyring_available_matches_desktop_targets`、`resolves_sidecar_vulkan_library_for_platform_and_custom_path` 等单测），`RetroBox.app` 打包与 `plutil` 校验通过。

## v0.5.106 全平台独立核心子进程隔离、非阻塞退卡回收与 PerfHud 实时采样修复（2026-12-24）

- **全平台核心进程级彻底隔离与非阻塞 IPC（[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) / [`build-macos.sh`](../prototype/scripts/build-macos.sh)）**：
  - 将 `--retrobox-core-worker` 独立子进程隔离由仅限 `nds / dreamcast / 3ds` 扩展为 **Unix（含 macOS）全平台默认隔离**（保留 `RETROBOX_IN_PROCESS_CORES=1` 诊断回退开关，`nds/dreamcast/3ds` 始终强制隔离），彻底消除 PCSX2/Dolphin/Citra/PPSSPP/Flycast/JVM 向 UI 主进程注册信号处理器与 Mach 异常端口造成的 `TX` / 冻结、跨核心静态 Libretro 全局状态互相污染、以及 PCSX-ReARMed/Ruffle 等后台线程与 GB 级显存/内存无法卸载的问题；`build-macos.sh` 同步纳入 `pcsx2`/`citra`/`ruffle`/`freej2me` 动态库打入 `Contents/Resources/`。
  - 隔离 IPC 文件描述符与会话组：改用独立 `RETROBOX_IPC_FD=3` + `RETROBOX_SHM_FD=4` 通道并将子进程 `stdin` 置空（避免 C 核心/FreeJ2ME 派生 `java` 读取 `fd 0` 破坏协议），在 `pre_exec` 调用 `setsid()` 独立会话与进程组，worker 内设父进程存活哨兵（`getppid` 变化即 `_exit(0)`）。
  - 接入 POSIX 共享内存（`shm_open` + 立即 `shm_unlink`，双 36 MiB 槽位，最高支持 4K 帧）零拷贝像素传递，受限环境下自动回退套接字内联传输；在 `Remote` 内设独立 `retrobox-remote-sim` 帧泵与命令复用线程，补齐帧 pacing、热键键盘转发（Ruffle/J2ME）、电池 SRAM 存取、多碟状态查询/切换、`core_lost`、硬件渲染后端与 worker CPU 时间上报，以及初始化握手透传核心选项缓存（打开设置免阻塞 IPC）。
  - **非阻塞退卡与防僵尸回收**：`Remote::shutdown_async` 通过克隆句柄 `shutdown(Shutdown::Both)` 瞬间打断卡死核心的阻塞 `read()`，并将 `Child` 优雅退出等待与 `kill(-pgid, SIGKILL)` + `wait()` 移交后台 `retrobox-worker-reaper` 线程，UI 与 `UiIo` 退出耗时降至毫秒级、杜绝 `<defunct>` 僵尸进程；若核心在 `run_frame` 超时/崩退，`worker_lost` 哨兵自动回收并回退列表且提示保留既有存档。
- **模拟线程、核心锁与双泳道异步队列防卡死（[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) / [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
  - `SimThread` 新增非阻塞 `set_paused` 与有界超时 `stop_with_timeout(180ms)`（超时交后台 `retrobox-sim-reaper` 回收）；`Runtime` 新增 `lock_core_bounded`（有界 `try_lock` 取代 UI 主线程无限 `.lock().unwrap()`），退出确认浮层改用 `set_sim_paused(true/false)`。
  - 将 `UiIo` 拆分为互不阻塞的 `retrobox-ui-io`（游戏库/封面/设置/同步）与 `retrobox-core-io`（启动核心/即时读档/存档/重启/选项调整/换碟），彻底解除“慢核心加载或退卡阻塞游戏库/封面/UI 队列”的连锁冻结。
- **`PerfHud` 实时趋势图与分辨率统计修复（[`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs)）**：
  - 修复暂停/退出确认/短暂 `busy` 时误进 `else` 分支把 32 柱趋势图清空为灰条却保留旧统计数字的问题（仅在真正退出游戏、切游戏或关闭监控时清零 `perf_*`）；按游玩游戏键即时同步内渲染/超分分辨率与远程核心 `vulkan`/`opengl` 后端徽章，并叠加子进程 CPU 耗时真实计算总 `CPU %`。
- **验证**：
  - `python3 prototype/scripts/check-docs.py`：21 份 Markdown 0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 cargo test --workspace --quiet` & `CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh`：**177 通过 / 0 失败 / 38 忽略**（新增 `isolated_worker_routing_covers_all_unix_platforms_with_override`、`display_opts_roundtrip_and_clamping`、`shm_mapping_roundtrip_and_nonblocking_actor_shutdown_while_worker_hangs`、`reaper_kills_and_reaps_stuck_child_process_without_zombie`、`stop_with_timeout_detaches_without_blocking_caller_when_sim_stuck`、`perf_hud_incremental_set_row_data_updates_bars_visibly`、`ui_io_core_lane_does_not_block_local_lane`），`RetroBox.app` 打包与 `plutil` 校验通过。

## v0.5.105 游玩页与设置页左上角悬浮三大键防抢位修复（2026-12-24）

- **游玩页控制带与 `MacTrafficLights` 固定分区防抢位（[`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - 将游玩页左上控制组（`[|| 菜单]` / 静音 / 倍速 / 截图）固定排布于 `x: 98px`（不再于 `12px`/`98px` 间动态跳变），游戏标题区改从 `Math.max(344px, left-controls.x + left-controls.width + 16px)` 起算以免与按钮重叠；
  - `MacTrafficLights`（`x: 14..88px`）在游玩页改随顶部控制带悬浮协同显隐（`playing-strip-hover || mac-lights-hovered` 且非弹窗/暂停遮罩），避免 `98..104px` 边界与 `|| 菜单` 互相抢夺 `has-hover` 造成闪烁或跑位。
- **设置页返回区避让保持（[`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - 顶栏 `traffic-revealed` 激活后将设置页 `< 设置` 返回区避让至 `Math.max(gutter, 104px)`，并通过 `settings-back-hold` 与 `tl-release-timer`（`16ms`）在指针从三大键滑向返回按钮期间保持避让状态，离开或移入其余顶栏区域后回位。
- **同步文档与回归测试**：更新 [`slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md)，在 [`ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs) 新增 `playing_and_settings_top_left_traffic_lights_do_not_fight_controls`（覆盖游玩页常态/`reduce-motion` 横向扫掠像素校验、点击 `|| 菜单`/绿键与设置页平滑过渡）。
- 验证：
  - `python3 prototype/scripts/check-docs.py`：21 份 Markdown 0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 cargo test --workspace --no-fail-fast --quiet`：**171 通过 / 0 失败 / 38 忽略**（含 `playing_and_settings_top_left_traffic_lights_do_not_fight_controls` 等顶栏 3 项回归测试 0.27s 通过）。

## v0.5.104 性能监控浮层升级（角落可选/双帧率/趋势图/分辨率）与全平台核心高级选项中文化（2026-12-24）

- **半透明多色性能监控 HUD 与角落选择（[`perf_hud.slint`](../crates/retrobox-ui/ui/components/perf_hud.slint) / [`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`models.slint`](../crates/retrobox-ui/ui/models.slint) / [`prefs.rs`](../crates/retrobox-app/src/prefs.rs) / [`crates/retrobox-app/src/graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
  - 在 `AppPrefs` 新增 `perf_position`（支持 `"top-right"` / `"bottom-right"` / `"bottom-left"` / `"top-left"`，默认 `"top-right"`，持久化于 `app-prefs-v1.json`）；在「设置 › 常规与音频」`性能监控` 下方新增「监控位置」切换行（支持点击与 `← →` 快捷轮换）。
  - 新建 [`PerfHud`](../crates/retrobox-ui/ui/components/perf_hud.slint) 半透明磨砂渐变浮层，以独立配色区分实时遥测：顶部渲染后端与倍速徽章（`Vulkan` / `OpenGL` / `Metal` / `SW`、`1×–4×`），双帧率主卡并列展示**实际核心帧率**（绿/琥珀/珊瑚动态分级 + 帧耗时 + 满速比）与**插帧/呈现帧率**（青色高光展示 `2× 插帧 · 120Hz` 或直出状态），中间嵌入 **32 柱实时帧率趋势图**（`VecModel::set_row_data` 就地滚动更新，含名义帧率基准线、青色插帧增幅柱与最低/均值/最高统计），底部展示**内渲染分辨率**（紫色 + 3D 核心内部倍率）、**超分输出分辨率**（天蓝色 + `MetalFX` / `Metal EASU` / `Metal Pixel` / `wgpu SR` / `CPU SR` / `原生缩放` 徽章）与 **CPU 负载 / 温控状态**。
  - 在 `Display` 新增 `presented_frames` 实呈计数与 `perf_info(&Runtime, en)` 遥测快照；游玩页顶部悬停控制带滑出时顶部角落 HUD 自动下移避让（不与 macOS 左上角三大键或控制带重叠）。
- **全平台核心高级选项简体中文化与子进程 IPC 透传（[`ffi.rs`](../crates/retrobox-emulator/src/libretro/ffi.rs) / [`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) / [`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) / [`options_zh.rs`](../crates/retrobox-emulator/src/libretro/options_zh.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`core_options_overlay.slint`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint)）**：
  - 在 `env.rs` / `options.rs` 接入 `RETRO_ENVIRONMENT_GET_LANGUAGE`（39，按当前语言回答 `RETRO_LANGUAGE_CHINESE_SIMPLIFIED = 12` 或 `ENGLISH = 0`）与 `RETRO_ENVIRONMENT_SET_CORE_OPTIONS_INTL`（54），完善 `SET_CORE_OPTIONS_V2_INTL`（68）的 `us` + `local` 合并与 `desc_categorized` / `info_categorized` 提取，保留上游自带简体中文（`Gambatte` / `Genesis Plus GX` / `Beetle PCE` / `Beetle WonderSwan` / `FCEUmm` / `mGBA` 等）。
  - 新增 [`options_zh.rs`](../crates/retrobox-emulator/src/libretro/options_zh.rs) 全平台简体中文词库与模式化翻译器（覆盖 `Citra` / `Dolphin` / `melonDS` / `Mupen64Plus-Next` / `ParaLLEl DC` / `PCSX2` / `PCSX-ReARMed` / `PPSSPP` / `Snes9x` / `PicoDrive` / `Beetle Saturn` / `Beetle NGP` / `Beetle PC-FX` / `Stella 2014` / `FreeJ2ME` / `FBNeo` / `MAME 2003-Plus` / `Ruffle` 静态与动态参数键，共 790+ 项核心选项与 420+ 常见值标签，二元查找严格有序校验，且始终保留原始英文键值给核心 `ENV_GET_VARIABLE`）；运行时切换中/英文可即时刷新 `CoreOptionsOverlay` 显示文本，并拓宽值选框至 `244px` 防中文标签截断。
  - 在 `core_process.rs` 补充 `OPTIONS_LIST` / `OPTIONS_SET` / `OPTIONS_RESET` 二进制 IPC 与 `RETROBOX_LANG_EN` 传递，`Runtime` 统一抽象本地核心与 `--retrobox-core-worker` 独立子进程（`NDS` / `Dreamcast` / `3DS`），使独立核心进程同样支持核心高级选项展示、调节、重置与内部倍率联动。
- **既有代码微调顺带修复**：修复工作区 `retrobox-video/src/graphics.rs` 中 `spawn_enhance_worker` 循环内的不可变/可变借用冲突（预取 `single_frame`）、`retrobox-app/src/graphics.rs` 的 `pub(crate) generation` 可见性，以及 `display_skips_duplicate_frame_jobs_and_reuploads_until_frame_or_option_changes` 在并发测试负载下对异步增强通道的短轮询等待（保留 `== gen_while_original + 1` 严格断言）。
- **待续**：在真实 macOS 桌面会话运行各种核心实机验证多色 `PerfHud` 4 角切换与动态帧率走势、插帧 FPS，以及验证更多真实核心（PS2/GC/3DS/PSP/DC/街机）的 `核心高级选项` 中文化清单。
- 验证：
  - `python3 prototype/scripts/check-docs.py`：0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 cargo test --workspace --quiet`：**170 通过 / 0 失败 / 38 忽略**（新增 `desc_and_value_tables_are_strictly_sorted`、`representative_platform_keys_and_dynamic_patterns_translate_to_zh`、`get_language_and_v2_intl_merge_preserve_raw_values_and_localize_ui`、`ipc_options_encode_decode_roundtrip` 与 `perf_hud_and_localized_core_options_visual_snapshot`，更新 `p3_settings_key_capture_and_preferences_wiring` 与 `roundtrip_atomic_save_and_load_preserves_fields_without_secrets`；并导出 `RETROBOX_TEST_SNAPSHOTS` 复核 `preview-perf-hud.png`、`preview-core-options-zh.png` 与 `settings-general-perf.png`）。

## v0.5.103 像素超分保真、HiDPI 物理分辨率呈现与重复帧去重优化（2026-12-24）

- **像素边缘超分保真修复（[`apple_bridge.m`](../crates/retrobox-video/src/enhance/macos/apple_bridge.m) / [`enhance.wgsl`](../crates/retrobox-video/src/enhance/portable/enhance.wgsl) / [`cpu.rs`](../crates/retrobox-video/src/enhance/portable/cpu.rs)）**：
  - 将 `pixel_art_sr` / `pixel_art_sample` / `upscale_cpu` 的角部平滑条件从纯亮度差改为 RGB 最大通道色距 + Scale2x/EPX 正交对边约束（`n != s && w != e`），避免 1px 中文点阵笔画与 1px 棋盘格抖动被削角，同时避免等亮度异色边缘误混并跳过非放大尺寸下的角部混合。
- **HiDPI 物理分辨率渲染与全管线重复帧去重（[`crates/retrobox-app/src/graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs) / [`crates/retrobox-video/src/graphics.rs`](../crates/retrobox-video/src/graphics.rs)）**：
  - 将原 PSP 专用逻辑扩展为通用 `render_surface`：高分辨率 3D 核心（`src > dst`）在所有平台按显示器 `scale_factor` 保留原生细节；超分或复古着色器启用时按 Retina 物理像素渲染（按实际视口等比缩放，最长边保护值 8192 像素），避免 Slint 二次双线性放大导致文字/像素边缘发虚，并在窗口跨屏缩放变化时自动重算。
  - 在 `Display::update` / `Display::send` / `Display::show` 与 `spawn_enhance_worker` 补充多级去重与缓存：静态画面（`FrameGenMode::Off` 且 `<= 1 MiB` 源帧精确比对一致）跳过增强线程派发；`Display::show` 通过 `Arc::ptr_eq` 跳过重复 `SharedPixelBuffer` 拷贝与 Slint 纹理上传；`spawn_enhance_worker` 缓存重复帧的 Stage 3 复古掩膜输出；优化 `apply_retro_mask_in_place`（CRT 3 相孔径格栅常量查表与 LCD 行列预计算，去除内层循环 `cos` 调用）。
- **验证**：
  - `python3 prototype/scripts/check-docs.py`：21 份 Markdown 0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 cargo test --workspace --no-fail-fast --quiet`：164 通过 / 1 失败 / 38 忽略（新增 `pixel_art_preserves_thin_strokes_checkerboard_and_distinct_hues`、`macos_metal_pixel_art_preserves_thin_strokes_and_distinct_hues`、`crt_mask_matches_reference_grille_and_worker_caches_duplicate_mask`、`hidpi_surface_scales_super_res_and_caps_5k`、`display_skips_duplicate_frame_jobs_and_reuploads_until_frame_or_option_changes` 均通过；唯一失败项为工作区既有未提交改动 `settings_page.slint` 引起的 `ui_tests::p3_settings_key_capture_and_preferences_wiring`）。

## v0.5.102 桌面应用与 Dock 图标、左上角悬浮 macOS 三大键及高级手柄/键盘映射器（2026-12-24）

- **矢量应用图标与 macOS Dock / `.icns` 实装（[`retrobox-icon.svg`](../crates/retrobox-ui/assets/retrobox-icon.svg) / [`macos_shell.m`](../crates/retrobox-app/src/macos_shell.m) / [`macos_shell.rs`](../crates/retrobox-app/src/macos_shell.rs) / [`build.rs`](../crates/retrobox-app/build.rs) / [`Info.plist`](../platforms/macos/Info.plist) / [`build-macos.sh`](../prototype/scripts/build-macos.sh)）**：
  - 新增 `1024×1024` macOS squircle 比例矢量应用图标（深海蓝斜向金属底座、荧光复古日落视界屏幕、十字方向键与四色宝石动作键），作为 `AppWindow.icon`、顶栏品牌徽标与 [`AboutOverlay`](../crates/retrobox-ui/ui/pages/about_overlay.slint) 图标源。
  - 在 macOS 通过 `macos_shell.m` 于启动及事件循环启动后调用 `[NSApplication setApplicationIconImage:]` 实时设置 Dock 与 `Cmd+Tab` 图标（覆盖 `cargo run` 非打包运行场景）；新增 `retrobox --export-icon-png` 无头导出通道，并在 `build-macos.sh` 中借助 `sips` + `iconutil` 生成全尺寸 `RetroBox.icns`（16–1024px）写入 `Info.plist` (`CFBundleIconFile=RetroBox`)。
- **无边框左上角悬浮 macOS 三大键与顶栏净化（[`mac_traffic_lights.slint`](../crates/retrobox-ui/ui/components/mac_traffic_lights.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint)）**：
  - 维持 `no-frame: true` 无边框圆角窗口设计，**移除非游玩页顶栏与游玩页控制带右上角的最大化与关闭退出按钮**（游玩页右上角仅保留当前游戏快速保存并退出按钮）。
  - 在左上角新增 [`MacTrafficLights`](../crates/retrobox-ui/ui/components/mac_traffic_lights.slint) 悬浮胶囊：默认隐藏，仅当鼠标悬停在左上角热区（`x < 104px, y < 54px`）时平滑显现红（触发退出确认）、黄（`macos_shell::minimize_window` 补齐 `NSWindowStyleMaskMiniaturizable` 掩码后调用 `miniaturize:`）、绿（切换 `root.full-screen` 独占全屏，双三角实心矢量图标），并将顶栏品牌徽标 / 返回栏 / 游玩页控制组平滑右移避让不重叠。
- **设置页高级感交互式手柄/键盘映射器（[`controller_mapper.slint`](../crates/retrobox-ui/ui/components/controller_mapper.slint) / [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs)）**：
  - 将「手柄与按键」分类重构为双视图交互硬件配置器：
    - **手柄视图**：人体工学 Pro 控制器矢量蓝图（`L1/L2/R1/R2` 肩键、独立四向十字键、`L3/R3` 摇杆含随 `analog-deadzone` 实时缩放的死区可视化环、`SEL/STA` 与 `ABXY/PS/Switch` 宝石键面），点击任意控件即进入按键捕获态并保留 `ui-index = 0..22` 焦点导航语义；
    - **键盘视图**：16 动作快捷选择条 + 65% 机械键盘立体 PBT 键帽矩阵（按动作组高亮着色显示已绑按键），支持物理按键或直接点击键帽绑定；
    - 补齐 `space` / `tab` / `backspace`（含 macOS `0x7f`）键名归一化与 `send_keyboard_event` `RETROK_TAB` 转发，并通过 `apply_custom_key_binding` 实现改键冲突自动互换；补充通用 ASCII 键帽简写与 [`key_cap.slint`](../crates/retrobox-ui/ui/components/key_cap.slint) / [`helpers.slint`](../crates/retrobox-ui/ui/state/helpers.slint) 的 `ENT` 字体兼容修复。
- **同步文档**：[`slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md)、[`final-development-plan-v1.0.md`](./final-development-plan-v1.0.md)、[`final-development-backlog-v1.0.md`](./final-development-backlog-v1.0.md) 与 [`.csv`](./final-development-backlog-v1.0.csv)（`INPUT-004`、`UI-008`、`UI-011`）。
- **待续**：在真实 macOS 桌面 GUI 会话下手动验收 Dock 图标视觉、左上角悬停三大键最小化/最大化交互，以及实体手柄连接下的游戏内改键操控。
- 验证：
  - `python3 prototype/scripts/check-docs.py` + `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` + `CARGO_INCREMENTAL=0 cargo test --workspace --quiet` + `CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh`：**160 通过 / 0 失败 / 38 忽略**（新增 `app_icon_svg_rasterizes_and_exports_png`、`custom_key_binding_swaps_conflicting_primary_action`，更新 `frameless_header_double_click_maximize_top_left_traffic_lights_and_exit_confirm` 与 `top_bar_drag_and_playing_save_exit_controls`），0 断链、0 警告、`RetroBox.app`（含 `RetroBox.icns`）与 `plutil` 校验通过；并用 `RETROBOX_TEST_SNAPSHOTS` 导出复核了图标 PNG、左上角三大键悬停态、游玩顶栏及手柄/键盘两套设置截图。

## v0.5.101 FBNeo NeoGeo 麻将 DIP 偏移越界闪退修复与增强边界验证（2026-12-24）

- **崩溃根因定位（`retrobox-2026-12-24-032536.ips`）**：
  - 用户启动并加载 `bakatono.7z` 时，后台加载线程（`retrobox_emulator::runtime::prepare_local_on_slots`）在 `fbneo_libretro.dylib!InpDIPSWResetDIPs()+272` 触发 `EXC_BAD_ACCESS`（`SIGSEGV`），并在 `libgmalloc` 下通过加载 `/Volumes/bit2t/oldgame/街机/bakatono.7z` 稳定复现。
  - 根因为 FBNeo 上游 PR #2912 将 4 款 NeoGeo 麻将驱动（`mahretsu`、`janshin`、`minasan`、`bakatono`）从旧 `neomahjongInputInfo`（53 项输入，`"Dip 1"` 位于索引 `0x2C = 44`）切换为 `neogeoInputInfo`（34 项输入，`"Dip 1"` 位于索引 `0x19 = 25`），但共用 `neomahjongDIPList` 仍残留旧偏移 `0x2C`，导致 `InpDIPSWResetDIPs()` 与 `create_variables_from_dipswitches()` 对 42 槽 `GameInp`（`nGameInpCount + nMaxMacro`）执行 `44..52` 越界读写破坏堆结构。
- **补丁与构建脚本加固（[`fbneo-neomahjong-dip-offset.patch`](../prototype/scripts/fbneo-neomahjong-dip-offset.patch) / [`build-cores.sh`](../prototype/scripts/build-cores.sh)）**：
  - 在补丁中将 `d_neogeo.cpp` 内 `neomahjongDIPList` 偏移由 `0x2C` 修正为 `0x19`，对齐 `neogeoInputInfo` 的 `"Dip 1"` 槽位（`25..33 < 34`）。
  - 在 `src/burner/libretro/libretro.cpp` 的 `InpDIPSWResetDIPs()` 与 `create_variables_from_dipswitches()` 增加 `GameInp` 空指针与 `0 <= nDipIndex < nGameInpCount + nMaxMacro` 越界校验，遇越界记录 `RETRO_LOG_WARN` 并跳过，杜绝驱动表配置偏差引发堆破坏；`build-cores.sh fbneo` 改为幂等检测并自动应用该补丁，重编并 ad-hoc 重签 `platforms/macos/fbneo_libretro.dylib`。
- **画质增强边界分辨率回归单测（[`crates/retrobox-video/src/enhance/mod.rs`](../crates/retrobox-video/src/enhance/mod.rs)）**：
  - 新增 `macos_metal_handles_edge_dimensions_and_downscale`，在真实 Apple GPU 上覆盖 NeoGeo 分辨率 `304×224→1280×720`、`1:1` 缩放（`304×224→304×224`）、缩小（`640×480→320×240`）、NDS 双屏 `256×384→512×768` 与极小帧（`16×16→64×64`）+ `Fixed2x` 插帧路径，确认无 Metal/MetalFX 异常或崩溃。
- **待续**：macOS 桌面实机交互下长时游玩街机/NeoGeo/3D 平台（含 `Fixed2x` 插帧）主观验收；Windows / Linux / iOS / Android / HarmonyOS 平台增强后端独立实现。
- 验证：
  - `DYLD_INSERT_LIBRARIES=/usr/lib/libgmalloc.dylib` 下连续加载/运行 30+ 帧/存档/读档/卸载 `bakatono.7z`、`minasan.7z`、`bublbobl.7z`、`asteroid.7z`：全部通过、零 `SIGSEGV`。
  - `RETROBOX_BIOS_DIR=/Volumes/bit2t/oldgame/街机 RETROBOX_ARCADE_ROM=/Volumes/bit2t/oldgame/街机/bakatono.7z` 运行忽略测试 `multicore_runtime::fbneo_boots_arcade_and_round_trips_state` 与 `runtime_smoke::runtime_sim_thread_delivers_frames`：通过。
  - `python3 prototype/scripts/check-docs.py` + `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` + `CARGO_INCREMENTAL=0 cargo test --workspace --quiet` + `CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh`：**158 通过 / 0 失败 / 38 忽略**，0 断链、0 警告、`RetroBox.app` 打包与 `plutil` 校验通过。

## v0.5.100 通用画质增强抽象层（超分 / 插帧）与 macOS MetalFX / 光流后端落地（2026-12-24）

- **架构设计方案（[`video-enhancement-abstraction-plan-v1.0.md`](./video-enhancement-abstraction-plan-v1.0.md)）**：
  - 定义覆盖 **macOS / Windows / Linux / iOS / Android / HarmonyOS（鸿蒙 `target_env = "ohos"`）** 的 5 阶段增强管线（源帧去重 → 超分辨率 → 插帧 → 复古显示掩膜 → 呈现调度）、`EnhancementBackend` / `SuperResPass` / `FrameInterpPass` / `PlatformEnhancementHost` 顶层契约、零拷贝与回退双通路，以及六端独立实现蓝图。
- **顶层抽象层与通用 `wgpu`/CPU 兜底（`crates/retrobox-video/src/enhance/`）**：
  - 新增 [`caps.rs`](../crates/retrobox-video/src/enhance/caps.rs)、[`options.rs`](../crates/retrobox-video/src/enhance/options.rs)（`EnhanceOptions` 保持 `Copy` 与历史 `display-v1.json` 向后兼容）、[`resource.rs`](../crates/retrobox-video/src/enhance/resource.rs)、[`traits.rs`](../crates/retrobox-video/src/enhance/traits.rs)、[`registry.rs`](../crates/retrobox-video/src/enhance/registry.rs)、[`pipeline.rs`](../crates/retrobox-video/src/enhance/pipeline.rs)（含重复帧 SR 结果复用缓存）、[`cadence.rs`](../crates/retrobox-video/src/enhance/cadence.rs)（O(4096) 抖动网格防漏检指纹去重与 20/24/30/60Hz 相位调度）、[`scene_cut.rs`](../crates/retrobox-video/src/enhance/scene_cut.rs)（16×16 Luma SAD 突变与 `reset_epoch` 历史重置）、[`thermal.rs`](../crates/retrobox-video/src/enhance/thermal.rs)（4 档 20s 滞回热降级）。
  - 新增 [`portable/`](../crates/retrobox-video/src/enhance/portable/mod.rs)（[`enhance.wgsl`](../crates/retrobox-video/src/enhance/portable/enhance.wgsl) 2D 像素边缘超分 / EASU-RCAS 空间超分 / 双向块匹配 MCFI 插帧 + [`cpu.rs`](../crates/retrobox-video/src/enhance/portable/cpu.rs) CPU 兜底）；[`graphics.rs`](../crates/retrobox-video/src/graphics.rs) 新增 `EnhanceJob` / `EnhanceOutput`、`apply_retro_mask_in_place`（Stage 3 复古掩膜后置）及 `spawn_enhance_worker` 独立后台增强线程。
- **macOS 原生后端实现（[`macos/mod.rs`](../crates/retrobox-video/src/enhance/macos/mod.rs) / [`apple_bridge.m`](../crates/retrobox-video/src/enhance/macos/apple_bridge.m) / [`build.rs`](../crates/retrobox-video/build.rs)）**：
  - `MetalFX.framework` 通过 `dlopen` + `NSClassFromString` 动态弱加载并加 `@available` 守卫，支持 `MTLFXSpatialScaler`（私有存储工作纹理 + RCAS 锐化后处理）与 `MTLFXFrameInterpolatorDescriptor` 能力探测，不可用或 2D 像素模式时自动切换 Metal Compute `pixel_art_sr` / `easu_spatial_sr`。
  - 实现 Metal Compute 双向光流插帧（`mcfi_optical_flow`，含 NDS/3DS `DualScreen` 分屏 `split_y_px` 防越界钳位与双缓冲异步帧上传）。
  - `MacosEnhancementHost` 通过 CoreGraphics 探测主屏最大刷新率（支持 ProMotion 120Hz）及 `NSProcessInfo` 热状态 / 低电量模式。
- **模拟器时序与 UI 链路集成（[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) / [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`crates/retrobox-app/src/graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) / [`gfx_overlay.slint`](../crates/retrobox-ui/ui/pages/gfx_overlay.slint)）**：
  - `SimFrame` 与 `FrameMeta` 传递 `frame_seq`、`pts_ns`、`speed_multiplier` 与 `reset_epoch`（覆盖本地及独立进程核心读档/重启/切碟重置）；`AudioOutput` 与核心步进保持原生频率不变。
  - `Display` 接入 `spawn_enhance_worker` 与时间节拍插帧队列，并在高刷插帧激活时动态将主循环 Slint 定时器切至 `8ms`；`GfxOverlay` 扩展「超分辨率 / 锐化增强 / 流畅插帧」三项控制（非 PSP 13 行、PSP 16 行）及 `gfx-info` 增强状态徽章。
- **测试隔离修复（[`libretro/mod.rs`](../crates/retrobox-emulator/src/libretro/mod.rs)）**：
  - 合并验证时发现 `set_variables_v0_registers_defaults_and_preserves_3ds_seeds` 未在末尾还原全局 `ACTIVE_PLATFORM`，导致并发测试 `set_hw_render_accepts_vulkan_and_rejects_other_contexts` 偶发落入 `3ds` 分支失败；补充首尾重置 `nes` 上下文后全工作区并行稳定通过。
- **待续**：Windows / Linux / iOS / Android / HarmonyOS 平台独立后端实现、通路 A 原生表面零拷贝 Underlay 呈现、桌面实机长跑及主观画质/高刷流畅度验收。
- 验证：
  - `python3 prototype/scripts/check-docs.py`：21 份 Markdown 0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 cargo test --workspace --quiet`：**157 通过 / 0 失败 / 38 忽略**（新增抽象层/wgpu/macOS MetalFX 单测 5 项、`Display` 调度单测 2 项、`ui_tests` 增强面板回归 1 项；保留全部 38 项 `ignored` 测试；尚待真机交互游玩复测）。

## v0.5.99 3DS 启动着色器缓存卡顿根治与大体积存档 IPC 超时放宽（2026-12-24）

- **Citra V0 环境变量与磁盘 Pipeline Cache 启动冻结修复（[`ffi.rs`](../crates/retrobox-emulator/src/libretro/ffi.rs) / [`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) / [`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs)）**：
  - 实机采样 `PID 70445` 与 `3ds` worker 发现：`citra_libretro.dylib` 使用旧版 `RETRO_ENVIRONMENT_SET_VARIABLES`（16）声明选项，此前 `env.rs` 未处理该命令，导致 `citra_use_hw_shader_cache` 等变量获取失败并回落默认 `enabled`。启动时 Citra 在 `Vulkan::PipelineCache::LoadDiskCache()` 同步调用 `vkCreatePipelineCache` 编译 `7.89 MB` 磁盘缓存（耗时 `11.5–20+s`），直接阻塞 `UiIo` / `busy` 锁定界面并触发 `Remote::start` 超时回收。
  - 在 [`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) / [`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) 实现 `ENV_SET_VARIABLES`（`store_v0_variables` 解析 `"描述; 选项1|选项2"` 并复用共享 `record_core_option` 保留预置选项），并在 `seed_core_options` 对 `3ds` 预置 `citra_use_hw_shader_cache = disabled`。
  - 使用完整 `RetroBox.app` worker 实测真实 3DS 游戏《死或生 多重维度》（`.cci`）+ `15 MB` 自动存档：握手从 `11.5–20+s` 降为 `0.43–1.90s`，`LOAD` 15MB 即时存档 `0.21s`，`SAVE` `1.25s`，退出 `_exit` `0.039s`。
- **Dreamcast 大体积即时存档传输保护（[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）**：
  - 实测 Dreamcast《破茧先锋》即时存档达 `30.3 MB`、`SAVE` 耗时 `7.46s`（退场 `_exit` `0.005s`）；将 `boot` 快照过滤空数组，并将 `Remote::save` / `Remote::restore` 的阻塞读超时通过共享 `with_transfer_timeout` 放宽至 `30s`（结束后恢复每帧 `10s`），防止大体积存档在 10s 阈值处误超时中断。
- 验证：
  - `python3 prototype/scripts/check-docs.py`：0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 cargo test --workspace --quiet`：**149 通过 / 0 失败 / 38 忽略**（新增 `set_variables_v0_registers_defaults_and_preserves_3ds_seeds`；保留全部 38 项 `ignored` 测试）。

## v0.5.98 3DS / Dreamcast 独立核心进程隔离、退出防卡死与单一 MoltenVK 路径（2026-12-24）

- **3DS 纳入 `--retrobox-core-worker` 独立子进程隔离（[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
  - 现场采样阻塞实例确认：`citra_libretro.dylib` 在父进程内加载后会常驻 `Dynarmic::Backend::MachHandler::MessagePump` 进程级 Mach 异常监听线程，并与 unbundled `@loader_path/libMoltenVK.dylib` 同时引入第二份 MoltenVK 镜像，导致进程退出/切核心进入 `TX` 僵死状态。
  - 新增 `core_process::uses_isolated_worker` 统一路由 `nds` / `dreamcast` / `3ds` 走 `--retrobox-core-worker` 独立核心子进程；子进程加载 `3ds` 时先校验 `three_ds_vulkan_requested()` 并在 `load_rom` 后自动关闭 `citra_use_hw_shaders`；远程握手补充透传真实 `fps` 与 `supports_save_state`，每帧补充透传旋转后 `aspect`，补齐 `Runtime::core_fps()` / `supports_save_state()`。
- **Dreamcast / Worker 退出防卡死修复（[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) / [`main.rs`](../crates/retrobox-app/src/main.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
  - `main.rs` 的 worker 入口改调 `core_process::exit_worker`（Unix 下走 POSIX `_exit`），彻底绕过已 `dlopen` 核心（Flycast / Citra / melonDS）在 `atexit` / `__cxa_finalize` 阶段的 C++ 全局析构死锁与僵死。
  - `Remote::drop` 写入 `QUIT` 后立即 `shutdown(Shutdown::Both)` 关闭双向套接字，并将优雅退场等待窗口收敛为 `150ms`（2ms 步进轮询）随后 `kill()` + `wait()` 回收子进程，避免阻塞 `UiIo` 串行工作线程。
  - `on_exit_game` 与 `Session::leave` 增加 `ui.get_busy()` 防重入保护；点击游玩页顶栏快捷保存退出后若存档失败且暂停页未开，自动打开暂停面板以显示 `"exit-error"` 与「直接退出（不存档）」入口；worker 错误文案按平台名动态提示。
- **单一 `libMoltenVK.dylib` 动态库统一（[`build-macos.sh`](../prototype/scripts/build-macos.sh) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）**：
  - `build-macos.sh` 打包时在 `Contents/Resources/libMoltenVK.dylib` 建立指向 `../Frameworks/libMoltenVK.dylib` 的符号链接，与打包核心的 `@loader_path` 共享唯一二进制；
  - `Remote::start` 新增 `resolve_sidecar_vulkan_library_in`，若子进程将加载的核心旁存在同目录 `libMoltenVK.dylib`（如未打包核心 `platforms/macos/citra_libretro.dylib` 旁边的 `libMoltenVK.dylib`）且未显式覆盖 `RETROBOX_VULKAN_LIBRARY`，自动向子进程注入该路径，避免与 `.app/Contents/Frameworks/libMoltenVK.dylib` 双份加载冲突。
- 验证：
  - `python3 prototype/scripts/check-docs.py`：0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 cargo test --workspace --quiet`：**148 通过 / 0 失败 / 38 忽略**（新增 `isolated_worker_routing_covers_nds_dreamcast_and_3ds` 与 `sidecar_vulkan_library_prefers_bundled_resources_and_dev_fallback` 2 项单测；保留全部 38 项 `ignored` 测试）。

## v0.5.97 顶部拖拽、3DS 防冻结、横屏默认铺满与快速保存退出（2026-12-24）

- **无边框顶栏拖拽修复（[`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)）**：
  - 排查发现 `i-slint-backend-winit` 在 macOS 无边框窗口与高频 `DisplayLink` 定时器下，`WindowMoveArea` 内嵌 `TouchArea` 会抢占指针事件并导致 `performWindowDragWithEvent:` 丢失，造成顶部无法拖动窗口。
  - 改为顶栏 `TouchArea` 在左键移动超过 `3px` 时触发 `begin-window-drag` / `step-window-drag` / `end-window-drag`（保留 `double-clicked` 双击最大化），在 macOS 上结合 `CoreGraphics` `CGEventGetLocation` 全局坐标（含无头测试相对位移回退）通过 `ui.window().set_position(...)` 平滑移动窗口，消除回环抖动。
- **3DS 启动与运行防卡死修复（[`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) / [`options.rs`](../crates/retrobox-emulator/src/libretro/options.rs) / [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - 修复 `Runtime::core_fps()`、`supports_save_state()` 与 `identity()` 在性能监控开启或运行中反复等待 `sim` 线程 `core.lock()` 的阻塞路径，改为加载时缓存并仅用 `try_lock()` 回退；`sim_thread` 落后帧时 `yield_now()` 让出锁争用机会。
  - 新增 `Runtime::local_loader()` 与 `PreparedLocalGame` / `attach_local`，将本地核心（含 3DS `citra_libretro`、PS1、N64 等）的动态库加载、ROM 装载与即时/电池存档恢复统一切入后台串口工作线程，彻底消除启动期 UI 主线程冻结。
  - 3DS 核心加载前（`seed_core_options`）即预置 `citra_use_hw_shaders = disabled`；游玩页期间关闭 `AppWindow` 外壳与内容区 `clip` 剪裁，消除每帧全屏 FemtoVG 离屏层 FBO 复制开销。
- **横屏游戏默认拉伸铺满（[`crates/retrobox-video/src/graphics.rs`](../crates/retrobox-video/src/graphics.rs) / [`crates/retrobox-app/src/graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs)）**：
  - 新增比例档位 `3: 拉伸铺满 (Stretch)` 与 `4: 横屏铺满 (Wide Fill)`（`w > h` 自动拉伸铺满窗口，竖屏游戏 `w <= h` 与双屏机种仍保持原始比例）；全量单屏/横屏平台默认切换为 `横屏铺满`（`NDS`/`3DS` 保持 `原始比例`）。
- **游玩页快速保存退出图标（[`icon.slint`](../crates/retrobox-ui/ui/components/icon.slint) / [`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - 在 `PlayingPage` 顶部隐藏悬停栏右侧、最大化与关闭窗口按钮左侧（`1px` 分隔线隔开）添加 `save-exit` 图标按钮及悬停提示条，支持即时存档的核心点击直接自动保存并退出至主页/游戏库，不支持核心安全直接退出。
- 验证：
  - `python3 prototype/scripts/check-docs.py`：0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 cargo test --workspace --quiet`：**146 通过 / 0 失败 / 38 忽略**（新增 `viewport_supports_stretch_and_landscape_wide_fill`、`cached_core_caps_avoid_mutex_and_reset_on_unload`、`top_bar_drag_and_playing_save_exit_controls` 3 项单测；保留全部 38 项 `ignored` 测试；尚待用户实机交互复测）。

## v0.5.96 无边框极简双键窗口与 UI 全流程补全（P0–P3，2026-12-24）

- **P0 无边框圆角窗口、极简双键与退出确认**：
  - [`crates/retrobox-ui/ui/app.slint`](../crates/retrobox-ui/ui/app.slint)：采用无系统菜单栏无边框透明窗口设计（`no-frame: true`、`background: transparent`、普通和最大化窗口保留 `14px` 圆角，独占全屏使用直角），顶栏支持拖拽移动（`WindowMoveArea`）、双击空白处切换最大化/还原，右上角仅保留「最大化/还原」与「关闭退出」极简 2 键；桌面最小尺寸放宽至 `760×480`。
  - [`crates/retrobox-ui/ui/pages/exit_confirm_overlay.slint`](../crates/retrobox-ui/ui/pages/exit_confirm_overlay.slint) + [`crates/retrobox-app/src/bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs)：拦截右上角关闭与系统 `close_requested` 弹出退出确认浮层（空闲 / 扫描与同步进行中 / 游戏中支持自动存档退出 / 不支持即时存档平台 / 自动存档失败重试与强退），支持键盘与手柄方向键导航；[`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) 新增 `save_for_app_exit` 与 `shutdown_active_game` 安全卸载流程。
  - 修复 P0 焦点与交互问题：`SyncOverlays` 冲突弹窗键盘/手柄 `conflict-focus`（0..2）选择；`SettingsPage` 手动 IP 配对 IPv4 + 6 位数字 PIN 校验、5 分钟倒计时递减与手柄名前端展示；`Graphics` 取消时还原核心内部分辨率；游戏库平台芯片仅展示有游戏平台（空库回退全平台）。
- **P1/P2/P3 视觉体系、核心运行控制、完整设置与持久化**：
  - **UI 组件与视觉体系（`crates/retrobox-ui/ui/`）**：新增 `PlatformIcon` 26 平台矢量轮廓图标、完整语义 Icon 与 5 态同步云图标、3 种列表排序模式（名称 / 最近游玩 / 平台）、库搜索栏与筛选条不遮挡共存、`LibraryGame.bios-missing` 标识、`Theme.reduce-motion` 无障碍减弱动效与 `UiText.prompt-cap` 按键提示风格切换（Auto / Xbox / PS / Switch / Keyboard）。
  - **游玩与核心控制（`retrobox-emulator` + `ui_io.rs` + `graphics.rs`）**：游戏页悬停显示 32px 隐藏交互带 + 极简 2 键（并可触发静音、倍速 `1×/2×/4×`、截图保存到 `screenshots/`），新增 [`VirtualPad`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 半透明虚拟触控手柄、[`CoreOptionsOverlay`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint) 核心选项动态读取与重置、多碟切换（`disc_status` / `set_disc_index`）以及 [`ui_io.rs`](../crates/retrobox-app/src/ui_io.rs) 电池 SRAM（`.srm`）启动载入与退出原子保存。
  - **存档与库管理工具（`retrobox-save` + `retrobox-library` + `bindings.rs`）**：详情与暂停面板展示手动槽位时间/体积/核心元数据并支持删槽位、详情自定义封面（刷新有界 `COVER_BUFFER_CACHE`）、改名、打开 ROM 目录、移出库；设置 1/2/3/4/5/6 全 7 类完整接入 [`AppPrefs`](../crates/retrobox-app/src/prefs.rs)（`app-prefs-v1.json` 原子保存，机密凭据仅走 `NativeCredentialStore` 钥匙串），包含主音量/静音、在线元数据（自动/自定义/关闭）与补全队列、ROM 记忆目录、一键库清理、WebDAV HTTPS 表单+连接测试+全库批量同步+备份恢复（`retrobox-sync`）、设备解绑与 `rotate_key`（`SYNC-009`）、BIOS 目录打开与 3 态筛选、摇杆死区与键盘改键捕获（`normalize_slint_key_name`）、[`AboutOverlay`](../crates/retrobox-ui/ui/pages/about_overlay.slint) 许可归属及画面全量重置。
- 验证：
  - `python3 prototype/scripts/check-docs.py`：0 断链。
  - `CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`：0 警告、0 错误。
  - `CARGO_INCREMENTAL=0 cargo test --workspace`：**143 通过 / 0 失败 / 38 忽略**（新增无头 UI 测试 `p1_search_chips_sort_coexist_and_detail_slot_tools`、`p2_playing_hud_virtual_pad_and_core_options_navigation`、`p3_settings_key_capture_and_preferences_wiring`、`frameless_header_double_click_maximize_top_right_controls_and_exit_confirm`、`p0_focus_fixes_cover_conflict_drawer_bios_and_manual_pairing`，`AppPrefs` 3 项、`retrobox-sync` key 轮换/解绑 1 项与 `retrobox-save` 槽位检查/删除 1 项单测；保留全部 38 项真机/核心 `ignored` 测试；未手动启动桌面 GUI 软件实测交互）。

## v0.5.95 结构优化 Phase 6：工程质量门禁固化（2026-12-24）

- 按 [`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md)
  Phase 6 完成全工作区质量门禁与文档一致性守卫：
  - **严格无警告门禁**：在全部 9 个 workspace crate 根（`crates/retrobox-{domain,library,save,sync,platform,video,emulator,ui,app}/src/lib.rs`
    与 `crates/retrobox-app/src/main.rs`）启用 `#![deny(warnings)]`；CI/冒烟脚本
    `prototype/scripts/test-macos.sh` 固化 `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`。
  - **文档相对链接校验器**：新增
    [`prototype/scripts/check-docs.py`](../prototype/scripts/check-docs.py)（跳过 fenced code
    block，校验 `README.md`、`AGENTS.md`、`docs/*.md`、`prototype/*.md` 与
    `platforms/**/*.md` 中全部 Markdown 链接及图片相对路径存在性），并接入
    `prototype/scripts/test-macos.sh` 前置执行。
  - **收尾同步文档**：更新 `docs/project-structure-optimization-plan-v1.0.md`（Phase 0–6 全部收口）、`docs/final-development-plan-v1.0.md` §7 与 `docs/final-development-backlog-v1.0.{md,csv}` (`ARC-001`)。
- 验证：
  - `python3 prototype/scripts/check-docs.py`：19 份 Markdown 文档 0 断链。
  - `bash -n prototype/scripts/*.sh`、`python3 -m py_compile prototype/scripts/*.py` 通过。
  - `CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh`：
    `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` 0 警告、
    `cargo test --workspace --quiet` 133 通过 / 0 失败 / 38 忽略、
    `release RetroBox.app` 构建与 `Info.plist` 校验全部通过（`macOS smoke test passed`）。

## v0.5.94 结构优化 Phase 5：桌面入口迁入 crates/retrobox-app 与打包切换（2026-12-24）

- 按 [`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md)
  Phase 5 将原 `prototype` Rust crate 与集成测试全量收编至 `crates/retrobox-app`：
  - **二进制入口与模块迁入**：`git mv` 将
    `{main,bindings,cover_cache,graphics,library_presenter,ui_io,view_model,ui_tests}.rs`
    迁入 `crates/retrobox-app/src/`，输出二进制名统一为 `retrobox`；删除
    `prototype/src/main.rs` 原先剩余的 `type Engine` 别名并复用
    `retrobox_app::{AppContext, Engine}`。
  - **集成测试归口**：10 个集成测试目标（`emulator/`、`library/`、`platform/`、
    `ui/`）随 `[[test]]` 声明迁至 `crates/retrobox-app/tests/`，更新
    `smoke.rs` 为 `env!("CARGO_BIN_EXE_retrobox")`、`app_context.rs` 测试
    ROM 相对路径为 `../../.retrobox-test-roms/srs-demo.sfc`。
  - **退役 `retrobox-prototype` crate**：从根 `Cargo.toml` 移除 `"prototype"`
    成员并移除 `prototype/Cargo.toml`；保留 `prototype/scripts/`（构建/打包脚本与核心补丁）及 `prototype/{CORES,NES_CORE,README}.md`。
  - **macOS 打包与文档同步**：更新 `platforms/macos/Info.plist`（`CFBundleExecutable=retrobox`）、
    `prototype/scripts/{build-macos,run-macos,test-macos,verify-macos-rom,verify-macos-nds}.sh`、
    `README.md`、`AGENTS.md`、`platforms/macos/README.md` 与 `prototype/*.md`。
- 验证：`CARGO_INCREMENTAL=0 bash prototype/scripts/test-macos.sh` 全流程通过——
  `cargo check --workspace --all-targets` 0 警告、`cargo test --workspace --quiet`
  133 通过 / 0 失败 / 38 忽略、release `RetroBox.app` 生成且 `Info.plist` 校验 OK（`macOS smoke test passed`）。

## v0.5.93 结构优化 Phase 4：三大核心模块内部切分与死代码清零（2026-12-24）

- 按 [`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md)
  Phase 4 完成剩余千行单文件的职责拆解与全 workspace 编译警告清零：
  - **`retrobox-domain::platform`（1,548 行）**：拆分为
    `platform/{mod,profiles,validators,disc,resolve}.rs`（消除顶部 `#![allow(dead_code)]`，修复 `mut bin` 警告）。
  - **`retrobox-video`**：`vulkan_frontend.rs`（1,882 行）拆分为
    `vulkan_frontend/{mod,instance,device,queue_lock,negotiation,readback}.rs`，
    抽取 `create_configured_instance` 与 `install_negotiated_device` 消除三处实例创建和两处设备替换重复；清理 `gl_frontend.rs` 7 项未用 C FFI 声明与 `mut frontend` 警告。
  - **`retrobox-emulator::libretro`（2,378 行）**：拆分为
    `libretro/{mod,ffi,options,callbacks,vfs,env,core}.rs`（仅 `ffi.rs` 保留 C ABI 结构体布局所需的局部 `#[allow(dead_code)]`），清理 `core.rs` 与 `runtime.rs` 未使用 `mut` 警告。
  - **`retrobox-library::metadata` 与 `catalog`**：将原已实现但未接入的 `nointro_title`
    MD5 DAT 哈希查找正式接入 `AutoCoverProvider::record`（并将 `md5_of_file` 改为 64 KiB 流式读取避免大镜像整读、`nointro_titles` 收归实例作用域），新增
    `auto_provider_uses_cached_nointro_dat_for_console_title_and_cover` 单测，清理 `catalog.rs` `mut file` 警告。
- 验证：`CARGO_INCREMENTAL=0 cargo test --workspace --quiet` 0 警告、
  133 通过 / 0 失败 / 38 忽略。

## v0.5.92 结构优化 Phase 3b：收口核心解析与清除 prototype 垫片（2026-12-24）

- 按 [`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md)
  Phase 3 收尾清理：
  - **统一核心/BIOS 开发目录锚点**：新增
    `crates/retrobox-platform/src/cores.rs`（`dev_core_dir`、`dev_freebios_dir`、
    `resolve_core_path` 与 2 项归并单测），`crates/retrobox-app/src/app_context.rs`
    与所有集成测试统一调用，消除 `prototype` 与 `retrobox-app` 的双份解析包装。
  - **清理集成测试 `#[path]` 耦合**：更新 `prototype/tests/{emulator,library,platform,ui}/*.rs`
    全部 8 个集成测试文件改为直接 `use retrobox_*::...`；同步清理 `launch_probe.rs`
    未用 `PathBuf` 导入与 `smoke.rs` 未使用 `mut audio` 变量警告。
  - **删除 15 个转发垫片与 `DemoCore` 存根**：删除
    `prototype/src/{android_credentials,bios,credentials,library,libretro,metadata,pairing,platforms,runtime,sim_thread,sync,vulkan_context,vulkan_frame,vulkan_frontend,emulator}.rs`
    与 `prototype/src/vulkan_platform/mod.rs`；`prototype/src/{main,bindings,graphics,view_model,ui_tests}.rs`
    直连各 workspace crate，`prototype` 与 `retrobox-app`/`retrobox-platform`/`retrobox-save`
    编译警告全部清零；更新 `prototype/{README,NES_CORE}.md` 历史 `DemoCore` 描述。
- 验证：`CARGO_INCREMENTAL=0 cargo test --workspace --quiet`
  132 通过 / 0 失败 / 38 忽略（对账：`#[path]` 移除后原先随 `platforms.rs`
  在各测试二进制重复编译 9 次的 `core_resolution_prefers_env_over_bundled`
  收敛到 `retrobox-platform::cores` 统一执行，叠加清理孤立 `DemoCore` 1 项，
  总唯一测试覆盖只增不减）。

## v0.5.91 结构优化 Phase 3a：落位 crates/retrobox-save 存档管理服务（2026-12-24）

- 按 [`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md)
  Phase 3 实装 `crates/retrobox-save`，消除原先空占位 crate 并将散落在
  `prototype/src/{ui_io,view_model}.rs` 的槽位语义与读/写档前置逻辑收归领域服务：
  - `crates/retrobox-save/src/slots.rs`：`MANUAL_SLOTS`/`ALL_SLOTS`、`SaveAvailability`、
    `is_manual_slot`、`resolve_slot`、`probe_game_saves` 与 `collect_save_counts`。
  - `crates/retrobox-save/src/manager.rs`：`validate_state_compatibility`（统一本地与独立子进程核心的 game/platform/core 兼容性校验）、`probe_launch_slot`、`load_local_slot` 与 `save_local_slot`。
  - `crates/retrobox-app/Cargo.toml`、`prototype/Cargo.toml` 与
    `prototype/src/{ui_io,view_model}.rs` 接入 `retrobox-save`。
- 验证：`CARGO_INCREMENTAL=0 cargo test --workspace --quiet`
  140 通过 / 0 失败 / 38 忽略（含 `retrobox-save` 4 项新增单测）。

## v0.5.90 结构优化 Phase 2：拆分 crates/retrobox-ui/ui/app.slint（2026-12-24）

- 按 [`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md)
  Phase 2 将 `crates/retrobox-ui/ui/app.slint`（1,363 → 789 行）拆分为页面、
  浮层与纯辅助全局模块，保持 `AppWindow` 公开属性/回调契约及焦点引擎不变：
  - `ui/state/helpers.slint`：`UiText` 全局纯格式化/双语函数。
  - `ui/pages/{home_page,library_page,playing_page,settings_page}.slint`：四大主页面。
  - `ui/pages/{drawer_overlay,detail_pause_overlay,gfx_overlay,sync_overlays}.slint`：
    快捷抽屉、详情/暂停菜单与二次确认框、画面与着色器实时预览、同步与冲突弹窗。
  - 同步更新 `crates/retrobox-ui/src/lib.rs`、`docs/slint-component-spec-v0.2.md`
    与 `docs/project-structure-optimization-plan-v1.0.md`。
- 验证：`CARGO_INCREMENTAL=0 cargo test --workspace --quiet`
  136 通过 / 0 失败 / 38 忽略（`ui_tests` 24 项全部通过）。

## v0.5.89 结构优化 Phase 1：收口 AppContext 与拆分 prototype/src/main.rs（2026-12-24）

- 按 [`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md)
  Phase 1 完成入口减脂与组合根去重：
  - **消除重复装配**：`prototype/src/main.rs` 去掉对 `AppContext::assemble()`
    返回的 `engine`/`library`/`metadata_queue`/`runtime` 的二次构建与遮蔽
    （不再重复打开 `library.tsv` 并两次入队封面元数据），清零 `main.rs` 全部
    unused-import/unused-variable 警告。
  - **拆分 `main.rs`（1,510 → 73 行）**：
    - `prototype/src/cover_cache.rs`：封面缩略与 backdrop 模糊解码缓存。
    - `prototype/src/library_presenter.rs`：`refresh_library` 异步构建、
      虚拟网格窗口切片、`update_game` 单行增量回投。
    - `prototype/src/bindings.rs`：环境引导、BIOS 报告、导航/库/游戏/同步
      与配对回调、16ms 主循环定时器装配。
- 验证：`CARGO_INCREMENTAL=0 cargo test --workspace --quiet`
  136 通过 / 0 失败 / 38 忽略。

## v0.5.88 文档归整至 docs/、引用漂移修复与项目结构优化拆分计划（2026-12-24）

- **文档目录收口**：将仓库根目录散落的 12 个规划/设计/状态/调研/验收文档与
  `ui-prototype-v0.2.png` 经 `git mv` 统一迁入 `docs/`；根目录仅保留
  `README.md`、`AGENTS.md`、`LICENSE`、`Cargo.toml`、`Cargo.lock`。
- **结构优化拆分计划**：新增
  [`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md)，
  盘点 10 个 workspace 成员现状与实测债务（`main.rs` 重复构造并遮蔽 `AppContext`、
  `main.rs`/`app.slint`/`libretro.rs`/`vulkan_frontend.rs`/`platform.rs` 千行单文件、
  `retrobox-save` 空占位、15 个 `prototype/src/` 垫片与测试 `#[path]` 耦合等），
  给出 Phase 0–6 分步收口路线与验收门禁。
- **修复引用漂移**：
  - 修复 `prototype/scripts/build-cores.sh`（`OUT="$ROOT/../platforms/macos"`
    写到仓库外、`ROOT/scripts/...` 缺 `prototype/`）、`package-dmg.sh` /
    `test-macos.sh` / `verify-macos-rom.sh`（仍指旧 `prototype/target/RetroBox.app`）、
    `verify-macos-nds.sh`（仍指旧 `prototype/macos/`）、`build-macos.sh` 与
    `validate-vulkan-macos.py` 的路径漂移。
  - 同步更新 `AGENTS.md`、`README.md`、`prototype/{README,CORES}.md`、
    `platforms/macos/{README,THIRD_PARTY}.md`、`docs/*.md` 及 crate 注释中的
    失效路径与过时平台/组件描述。
- **清理冗余构建物**：清理过时的 `prototype/target/`（7.7 GB）、`target/`
  膨胀调试缓存（31 GB → 洁净重编后 3.4 GB）与 `cores-src/` 编译中间产物
  （2.1 GB → 1.2 GB），总构建占用由 ~40.8 GB 降至 4.6 GB（磁盘可用空间 22 GiB → 58 GiB）。
- **验证**：`bash -n prototype/scripts/*.sh`、`python3 -m py_compile prototype/scripts/*.py`
  通过；`cargo test --workspace` 136 通过 / 0 失败 / 38 忽略。

## v0.5.87 代码审阅修复：backdrop 缓存边界与 sha256 RGB 长度保护（2026-12-24）

- 针对 v0.5.84 审阅发现的 `prototype/src/main.rs` 边界问题修复：
  - `BACKDROP_CACHE` 改为 `(cover_path, mtime_secs)` 键值并设置 64 条上限
    （避免长会话无限增长或同路径封面替换后命中陈旧模糊缓冲）。
  - `refresh_library` 的 `fallback` 背景分支同步复用 `backdrop_cached`。
  - `entry.sha256.as_bytes()` 构造占位 RGB 前校验长度 ≥ 3，异常或空哈希
    条目回退默认底色 `[0x3a, 0x4b, 0x62]`，防止越界 panic。
- 验证：`cargo test --workspace` 136 通过 / 0 失败 / 38 忽略。

## v0.5.86 代码审阅修复：模糊匹配多词首、去重标题留存与死代码清理（2026-12-24）

- 针对 v0.5.82–v0.5.84 审阅发现的 `retrobox-library` 问题修复：
  - **模糊搜索多词首尝试（`catalog.rs`）**：`fuzzy_match_score` 改为遍历
    `needle` 首字符在 `haystack` 的全部词首候选并取最低分（解决前置同首字母
    干扰词导致漏匹配或次优打分）；同步修正 `substring_match_score` /
    `fuzzy_match_score` 注释与既有单测一致（`0 = 标题开头`）。
  - **扫描去重标题留存与正则边界（`catalog.rs`）**：`upsert_entry` 将旧 `(1)`
    标题清理改写到 `entry.title`（避免被后续 `*existing = entry` 覆写），并在扫到
    `X(1)` 提前返回时同步清理已存干净路径上的遗留 `(1)` 标题；抽共享
    `strip_numbered_duplicate` / `is_numbered_title_of` 限定 1~2 位数字括号后缀
    （排除 `()` 与 `(1993)` 年份误判）；移除未使用的 `platform_for`。
  - **死代码与冗余依赖清理**：移除 `cover_extract.rs` 残留的 `encode_png`
    及 `retrobox-library/Cargo.toml` 中不再使用的 `png` 依赖（`Cargo.lock` 同步）。
- 验证：新增 1 条单测（`upsert_entry_cleans_legacy_numbered_title_even_with_clean_path`），
  `cargo test --workspace` 136 通过 / 0 失败 / 38 忽略。

## v0.5.85 代码审阅修复：has_local 转发补齐（2026-12-24）

- 针对 v0.5.84 审阅发现的 `SyncProvider::has_local` 回归修复：
  - `Box<T>` 与 `WebDavProvider` 补齐 `SyncProvider::has_local` 转发
    （此前 `Engine = SyncEngine<Box<dyn SyncProvider + Send + Sync>>` 落入默认
    `false`，导致 `recent_save_counts` 恒返回 `(0, false)`，首页存档计数与自动
    存档角标失效）。
  - `LocalFolderProvider::has_local` 改为 `.sav` 与 `.meta` 同时存在（`&&`）才
    计为存在，与 `read_from` 保持一致；默认签名参数加下划线消除未使用变量警告。
- 验证：新增 3 条单测（`retrobox-sync` 2 条：`Box<dyn SyncProvider>` 与
  `WebDavProvider` 的 `has_local` 转发及半写入判定；`retrobox-prototype` 1 条：
  `recent_save_counts` 经装箱引擎统计）；清理旧目录缓存后 `cargo test --workspace`
  135 通过 / 0 失败 / 38 忽略。

## v0.5.84 搜索支持模糊匹配 + 库查询性能优化（2026-12-24）

- 用户需求：游戏数量多起来后查询/搜索会慢，要优化建议并落地；搜索要支持模糊。
- 实测基线（766 条）：`filter` 本身 <1ms（release）；refresh 的 **~265ms 固定
  成本来自 `recent_save_counts`**——每次刷新对 recent 8 个游戏 × 4 槽位做
  `load_local`（读整个 .sav + SHA-256 校验），搜索每个词都重算。
- 修复：
  - **模糊搜索**（`catalog.rs`）：`filter` 改两阶段——先只用子串匹配（评分：
    词首 0 / 其它 1）；若无任何子串命中，放宽到「子序列模糊匹配」（评分：
    词首子序列 2，普通 3；要求首字符在词首、且匹配跨度 ≤ len×3+6 降噪）。
    排序按相关度（score 升序）再按标题。新增 `fuzzy_match_score` /
    `substring_match_score`。效果实测：`ysiv` → Ys IV 两条；`doa` →
    "Dead Or Alive ++" 排第一；`supermario` → 4 条 Mario。
  - **性能**：
    - `SyncProvider` 新增 `has_local`（默认 false；LocalFolderProvider 覆盖为
      stat 文件存在性），`SyncEngine::has_local` 直通；
      `recent_save_counts` 改用 `has_local`（不读存档/不算哈希）。
    - `refresh_library`：平台卡片计数不再 `entries().to_vec()` clone 整表，
      改单遍 HashMap 计数；排序相关度分支预先算小写 key（不再每次比较分配）。
    - backdrop 加路径缓存（实测 backdrop 仅 1.5-2.4ms，非瓶颈，缓存保留）。
- 数据：766 条。filter 冷热均 <200µs；冷启动 refresh 735→468ms（-267ms，
  即去掉 32 次存档读+哈希），搜索不再重复该成本。
- 验证：`cargo test` 132 通过 / 0 失败 / 38 忽略（新增 fuzzy 2 测）。

## v0.5.83 PCE 扫描修正：BIOS 不再当游戏 + 重复 cue 保留干净名（2026-12-24）

- 用户反馈「pce 扫描不对」：PCE 列表 4 条里有 2 条是 BIOS
  （`[BIOS]Super CD-ROM System (CN) (3.0_v2).pce`、`syscard3`），
  两个 Ys IV cue 名还带 `(1)`。
- 根因：
  - BIOS 文件（.pce 扩展名）被 `profile_for_path` 当 PCE 游戏扫描进库。
  - 两个目录各有 X.cue 与 X(1).cue（字节相同 → sha 相同 → 同 id），
    upsert 后留下的名字随机（此前留下带 (1) 的）。
- 修复（crates/retrobox-library/src/catalog.rs）：
  - 新增 `is_bios_file(path)`：`[BIOS]` 前缀 / syscard1-3 名 / bios 目录下；
    `build_entry` 与 `collect_roms` 均跳过（bios 目录整个跳过）。
  - 新增 `is_numbered_duplicate(path)`（兼容中文名无空格的 `X(1)`）：
    同 id 时优先保留不带 (1) 的 path；若旧路径是 numbered 而新 path 干净，
    用新 stem 作 title。新 `prune_bios_entries()` 清旧库遗留。
- 数据清理（用户库）：prune_missing 删 2 条失效（syscard3、BS-X BIOS）、
  prune_bios_entries 删 1 条 [BIOS]…；rescan pce-cd 后 PCE 剩 2 条
  （Ys IV The Dawn of Ys CN / … CN Ai Voice，均无 (1)）；库 769 → 766。
- 验证：`cargo test` 130 通过 / 0 失败 / 38 忽略（新增 3 测）；截图确认 PCE 页
  2 条（名称·2）。

## v0.5.82 内嵌封面只保留 PSP 和 Java（NDS/3DS 图标太小，用户裁决移除）（2026-12-23）

- 用户反馈 v0.5.81 的 NDS/3DS 小图标（32×32 / 48×48）放大后仍太糊，
  裁决「只保留 PSP 和 Java 的」内嵌封面。
- `cover_extract.rs`：移除 extract_nds / extract_3ds / rgba_from_rgb565，
  dispatch 只剩 psp / java；文档与测试同步（nds/3ds 现在返回 None）。
- 数据清理：删除 35 个 nds/3ds 的 cover-cache/*.embedded.png，并把
  library.tsv 中对应 cover_path 清空 → 封面 344 → 309（304 原有 + 2 PSP + 3 Java）。
- `game_card.slint` 的小图 contain+pixelated 分支保留（Java 42×42 仍用得上；
  PSP 144×80 走正常 cover）。
- 验证：`cargo test` 127 通过 / 0 失败 / 38 忽略；库内 embedded 文件仅剩
  psp 2 / java 3。

## v0.5.81 内嵌封面小图标不再拉伸糊（NDS 32×32 等按像素风 contain）（2026-12-23）

- 用户反馈：NDS 列表里 ROM 内嵌图标「太糊」——32×32 的 NDS icon 被
  `image-fit: cover` 平滑拉伸到 ~300×180 卡片。
- 修复 `crates/retrobox-ui/ui/components/game_card.slint`：`cover.width <= 64`
  的小图（NDS 32×32 / 3DS 48×48 / Java 42×42）改 `image-fit: contain` +
  `image-rendering: pixelated`（居中、像素风放大，不再平滑糊）；>= 正常封面
  （PSP 144×80 等）保持 cover。
- 限制：源图本身就是 32×32，细节无法凭空变多。
- 验证：截图确认 3DS 卡片不再糊成一片；`cargo test` 127 通过 / 0 失败 / 38 忽略。

## v0.5.80 ROM 内嵌封面提取（NDS / 3DS / PSP / Java）（2026-12-23）

- 需求：库内 465 条无封面，检查哪些可从 ROM 自身提取。调查见
  `rom-cover-extract-survey-v1.0.md`。
- 实现 `crates/retrobox-library/src/cover_extract.rs`：
  - NDS：header 0x68 bannerOffset → banner 0x20 的 32×32 4bpp icon + 0x220 16 色 palette
    （bit15 alpha 或 index 0 透明）→ PNG
  - 3DS：NCSD 分区 → NCCH(exefs offset@0x1A0) → ExeFS 目录 `icon` → SMDH
    0x24C0 48×48 RGB565 → PNG
  - PSP：ISO9660 目录记录 `ICON0.PNG`（LBA×2048）→ 原样 PNG
  - Java：jar 内 `icon.png` / `i.png`（zip crate 解 deflate）→ 原样 PNG
- `catalog.rs::upsert_entry`：无封面时 `extract_embedded_cover` 写入
  `cover-cache/<sha>.embedded.png` 并记 cover_path（幂等；旧路径文件已
  不存在视同 None 重新提取）。
- 依赖 retrobox-library 增 png 0.18 / zip 4。
- 实测：对库内 40 个无封面候选 40/40 提取成功；已写入 cover-cache，
  library.tsv 封面 304 → 344；`cargo test` 127 通过 / 0 失败 / 38 忽略。

## v0.5.79 同进程切换 3DS 游戏闪退：retro_unload_game 复位 Vulkan 设备状态（2026-12-23）

- 用户报告另一个 3DS 测试 app 闪退。崩溃报告
  `retrobox-prototype-2026-12-23-221958.ips`：主线程
  `retro_unserialize → context_reset → recreate_vulkan_renderer_if_needed →
  RendererVulkan(emu_instance->vk_instance, vk_gpu) → Vulkan::Instance →
  vkGetPhysicalDeviceFeatures2 → MVKPhysicalDevice::getFeatures` SIGSEGV。
- 复现：同进程启动 3DS《生化危机启示录》→ 暂停「自动存档并退出」→ 首页
  选《死或生 多重维度》→ Enter → 再次 SIGSEGV（报告 22:27:02，栈为
  `vkGetPhysicalDeviceProperties`）。
- 根因：`retro_unload_game` → `Core::System::Shutdown()`；Rust 侧
  `unload_rom → stop_hw_render → vulkan_frontend::take_frontend()` 的 Drop
  会 `vkDestroyDevice` + `vkDestroyInstance`。但 Citra 的 `emu_instance->hw_setup`
  仍为 true 且 `vk_instance`/`vk_gpu` 指向已销毁对象 → 下一次 `retro_load_game`
  跳过 `SetHWRenderer`/`vk_create_device` 全流程 → `context_reset` 用悬垂
  vk_gpu 重建 `Vulkan::Instance` → SIGSEGV。
- 修复：新补丁 `citra-libretro-reload3ds.patch`（`build-citra-vulkan.sh`
  清单第 8 层）：`retro_unload_game` 里复位 `emu_instance->hw_setup = false`、
  `vk_instance = VK_NULL_HANDLE`、`vk_gpu = VK_NULL_HANDLE` 并
  `VideoCore::g_renderer.reset()`，让下一次 `retro_load_game` 完整重新协商。
  （曾试过只改 `context_destroy` 不 reset renderer —— 无效，已弃用。）
- 验证：同进程 生化危机启示录 → 自动存档退出 → 首页 → DOA → 恢复自动存档 →
  正常进入 DOA 画面，`60.0 FPS · 16.7 ms · 100% · CPU 24%`，进程存活 2:07
  无崩溃；从干净 HEAD 八层补丁重建通过；`cargo test` 124 通过 / 0 失败 /
  38 忽略。

## v0.5.78 3DS Vulkan device lost 根治：关闭 Citra 硬件着色器（2026-12-23）

- 根因（终于定位）：macOS Apple Silicon 上 Citra 硬件着色器（`citra_use_hw_shaders=enabled`）
  在《死或生 多重维度》标题画面触发 Metal 驱动级资源爆发：`vmmap` 显示 5 秒内
  `IOAccelerator (graphics)` 128MB `PURGE=N` region 从 8 个暴涨到 156 个（+19GB），
  footprint 2.3GB → 12-18GB → `kIOGPUCommandBufferCallbackErrorOutOfMemory` →
  `vk::DeviceLostError`。
- 排除项（逐项实测）：VMA heap usage 仅 39MB / images 80 张 8MB / pipeline <64 /
  command pool 8 / descriptor pool 1 / swapchain 4 张 768KB / 自身 wgpu 显示滤镜 /
  前端 Vulkan readback（RETROBOX_NO_READBACK 禁用后仍 OOM）/ 提交队列积压
  （present 与 worker 双 waitIdle 均无效）/ MoltenVK 配置（USE_MTLHEAP、
  SYNCHRONOUS_QUEUE_SUBMITS、MAX_ACTIVE_METAL_COMMAND_BUFFERS_PER_QUEUE、
  RESUME_LOST_DEVICE 全无效）/ 重复加载的 libMoltenVK（统一 realpath 后仍 OOM）。
- 修复：
  - `Runtime::load_prepared` 对 3ds 默认注册 `citra_use_hw_shaders=disabled`
    （走软件着色器，仍使用 Vulkan 后端与 D16→RG8 转换）。
  - 新 Citra 补丁 `citra-libretro-swshaders.patch`：软件着色器路径下
    `RasterizerCache::UnmarkPages` 的 `ASSERT(count >= 0)` 改记 warning 容错
    （缓存页计数诊断断言，不是内存错误；上游会直接 abort）。
  - `build-citra-vulkan.sh` 补丁清单加 swshaders；从干净 HEAD 七层补丁重建成功。
- 验证：不带任何实验 env 启动 DOA，连续 84s footprint 2096→2132MB 稳定，
  RSS 1.41→1.90GB，无 OOM / 无断言 / 无 device lost；画面正常，浮层
  `59.8 FPS · 16.7 ms · 100% · CPU 35%`（此前 1.1~5.7 FPS / 13GB OOM）。
  `cargo test` 124 通过 / 0 失败 / 38 忽略。
- 完整排查证据链（崩溃报告、MoltenVK 日志、vmmap/footprint 数据、sample 栈、
  逐项排除实验、七层补丁清单）另见 `3ds-vulkan-devicelost-analysis-v1.0.md`。

## v0.5.77 实现 Citra Vulkan D16→RG8 重解释转换 + device lost 优雅返回（2026-12-23）

- 新补丁 `citra-libretro-d16rg8.patch`（`build-citra-vulkan.sh` 清单加 d16rg8，最后一层）：
  - 新 compute shader `host_shaders/format_reinterpreter/vulkan_d16_to_rg8.comp`：
    D16Unorm 深度数值 → RGBA8 输出 R=高字节、G=低字节、B=0、A=255（与
    `Common::Color::DecodeRG8` 的 HILO8 布局一致；Vulkan 里 RG8 存为 RGBA8）。
  - `BlitHelper::ConvertD16ToRG8`（照 ConvertDS24S8ToRGBA8：descriptor 0=depth、
    1 复用 depth（D16 无 stencil，shader 不读）、2=dest；pre/post barrier 用
    eDepth aspect；dispatch extent/8），构造/析构/对象名注册。
  - `TextureRuntime::Reinterpret` 新分支 `D16 && RG8 → ConvertD16ToRG8`。
  - device lost 不再 `UNREACHABLE()`：`vk_present_window::CopyToSwapchain` 与
    `vk_master_semaphore` 两处 `SubmitWork` 的 catch 改为 LOG_CRITICAL + return
    （日志含 device lost → Rust 置 CORE_LOST → 自动暂停）。
  - 从 HEAD 干净状态应用 6 层补丁 + 全量重建成功（255 targets）。
- 验证：`ConvertD16ToRG8: src 256x400 dst 256x512 extent 256x400` 出现；
  `Unimplemented reinterpretation` 计数 0。~36.5s 仍 OOM→device lost（说明该
  重解释缺失不是 OOM 根因），但不再崩：自动暂停 + 提示，进程存活。
- 仍未解决：OOM 本身（IOAccelerator 12GB）。
- `cargo test` 124 通过 / 0 失败 / 38 忽略。

## v0.5.76 3DS Vulkan device lost 根因缩窄：Metal OOM ← D16→RG8 reinterpret 失败后的回退路径（2026-12-23）

- device lost 的真面目（MoltenVK INFO 日志 + `MVK_CONFIG_LOG_LEVEL=3`）：
  `[mvk-error] VK_ERROR_OUT_OF_DEVICE_MEMORY: Lost VkDevice after MTLCommandBuffer
  "vkQueueSubmit …" execution failed (code 8): Insufficient Memory
  (kIOGPUCommandBufferCallbackErrorOutOfMemory)` —— **金属 OOM，不是随机的驱动丢设备**。
- 内存数字：进程 footprint 13 GB，其中 **IOAccelerator (graphics) 12 GB**（146 个
  128 MB region）；vm_stat 在 device lost 一刻 wired 3.3→11→13.5 GB、free 3.4 GB→60 MB
  （单步暴增）。增长过程 ps RSS 1.4→1.7 GB（但 footprint 在 33s 前一直 2.3 GB —— 口径差异）。
- 触发点：`Unimplemented reinterpretation D16 -> RG8 (src 256x400 dst 256x512
  copy 256x400 lvl 0)` → Citra Vulkan `Reinterpret` 返回 false → `ValidateSurface`
  回退 `FlushRegion → DownloadSurface → Surface::Download → scheduler->Finish()
  → MasterSemaphoreTimeline::Wait → vkWaitSemaphores` **永久阻塞**（sample 实证：
  sim 线程卡在 condvar，VulkanWorker 空闲）。
- 已排除：VMA heap usage 仅 39 MB / images 80 张 8 MB / pipeline 64 个 / command
  pool 只 grow 了 2 次(0→8) / descriptor pool 未溢出 / wgpu 显示滤镜（zoom=2 走
  基线路径后照样涨）/ ResourcePool 正常。
- 试过 `MVK_CONFIG_RESUME_LOST_DEVICE=1`：MoltenVK 打 "Resumed VkDevice after … OOM"
  反复出现，仍有 page fault —— 不解决。
- 下一步：(1) 在 Citra Vulkan 实现 D16→RG8 的转换（OpenGL 后端也没实现 —— 上游缺），
  不再走失败回退；或 (2) 查回退路径里 12 GB 的 128 MB 块是谁分的（需给
  DownloadSurface/FindStaging 的尺寸加日志）。
- 诊断：cores-src 里有临时日志（ResourcePool grow / VMA images+heap budgets /
  Pipeline created / reinterpret extent），未入补丁；`display-v1.json` 已恢复原样。
## v0.5.75 3DS device lost 也在 VulkanWorker 线程抛 → Citra 补丁 + 日志检测（2026-12-23）

- v0.5.73 的 retro_run C++ 守卫上线后，3DS DOA 仍闪退（20:25 崩溃报告）。
  该报告触发线程 **VulkanWorker**：`Vulkan::MasterSemaphoreTimeline::Refresh →
  ResourcePool::CommitResource → Scheduler::AllocateWorkerCommandBuffers →
  Scheduler::WorkerThread` → `__cxa_throw` → terminate。异常不在 retro_run
  调用栈里，try/catch 守卫抓不到。
- 修复：
  - 新 Citra 补丁 `prototype/scripts/citra-libretro-devicelost.patch`：
    `Scheduler::WorkerThread` 的 while 体包 try/catch，catch(...) 记
    `LOG_CRITICAL(Render_Vulkan, "VulkanWorker exception, worker stopping: {}")`
    并 return。`build-citra-vulkan.sh` 补丁清单加 devicelost，增量 ninja
    重建 citra_libretro.dylib 成功。
  - `log_shim.c` 改为 vsnprintf 进 buffer 后交 `retrobox_note_core_log`
    （libretro.rs `#[no_mangle]`）：日志含 "device lost"/"devicelost"/
    "vulkanworker exception" → 置 CORE_LOST（worker 线程异常也走这里）。
  - 修 `on_toggle_pause` 无条件 `set_state_message("")` 清掉提示的问题：
    state_message 为 "core-lost" 时保留。
- 实测：重跑 DOA，~50s device lost → 这次在 retro_run 线程被守卫抓到 →
  自动暂停；暂停菜单显示橙色「核心异常中止（如 Vulkan device lost），请重新
  启动游戏」；进程存活（RSS 263 MB），不再 SIGABRT。worker 线程路径已打补丁
  （本轮未复现 worker 崩溃，未验证该分支实际触发）。
- 仍未解决：3DS Vulkan device lost 在 DOA 上高频复现（约 40~70s）；根因
  （MoltenVK timeline semaphore / 未实现 D16→RG8 重解释）未定位。本轮 RSS
  稳定 ~250-263 MB；v0.5.74 的 RAM 74%→94% 增长未再复现。
- 验证：`cargo test` 124 通过 / 0 失败 / 38 忽略。

## v0.5.74 3DS 慢帧时 UI 线程被核心锁卡住 + 标题画面内存飙高线索（2026-12-23）

- 现象：3DS《死或生 多重维度》过完首启向导到「Press START」后，浮层 5.7 FPS
  · 176.4 ms · 9% 且数字 16 秒不变（UI 计时器停摆）、Esc 无响应；随后内存
  飙高（菜单栏 RAM 74% → 94%），用户强制退出。
- `sample 61628` 证据：主线程 `Display::update → game_key → Runtime::identity
  → Mutex::lock → __psynch_mutexwait`，等 sim 线程持有的核心锁；sim 线程
  正在 `Vulkan::RasterizerVulkan::Draw → SyncTextureUnits → GetTextureSurface`
  （3DS Vulkan 单帧可能 >1s）。
- 修复：`Runtime` 增 `identity_cache: Option<String>`（load_prepared 写入、
  unload_game 清空），`identity()` 优先缓存 → 每 tick 的 game_key 不再锁
  核心 Mutex。
- 未解决：3DS Vulkan 在标题画面极慢（5.7 FPS）且内存涨（RAM 74%→94%），
  日志刷 `Unimplemented reinterpretation D16 -> RG8`（Citra Reinterpret 直接
  return false）。怀疑 Citra Vulkan 泄漏/异常路径，未定位。
- 后续：想用「自动存档继续」跳过首启向导（向导每次启动都会出现，Extra Data
  已建也不记）—— 走到标题时被上面问题卡住，未完成。
- 验证：`cargo test` 124 通过 / 0 失败 / 38 忽略。

## v0.5.73 3DS《死或生 多重维度》闪退：Citra Vulkan device lost → C++ 异常守卫（2026-12-23）

- 现象：3DS 运行到约 162s 闪退（SIGABRT / Abort trap: 6）。
- 崩溃报告（retrobox-prototype-2026-12-23-201121.ips）：触发线程 retrobox-sim，
  栈 `citra_libretro.dylib Vulkan::Surface::Download → RasterizerCache::FlushRegion`；
  libc++abi `terminating due to uncaught exception of type vk::DeviceLostError:
  vk::Device::getSemaphoreCounterValueKHR: ErrorDeviceLost`。日志先有
  `Unimplemented reinterpretation D16 -> RG8` → `[vulkan] queue_wait_idle
  before readback failed: ERROR_DEVICE_LOST` → `Device lost during submit` →
  `Unreachable code!`。
- 根因：Citra Vulkan 后端（MoltenVK）device lost 抛 vk::DeviceLostError；该
  C++ 异常跨 Rust FFI 未被捕获 → std::terminate → 整个 App 崩。
- 修复：新增 `crates/retrobox-emulator/src/run_guard.cpp`（C++ `try/catch(...)`
  包住 retro_run，返回 0=抛了异常；Rust `catch_unwind` 抓不到外来 C++ 异常）；
  build.rs 用 c++ 编译并链接 `-lc++`；`LibretroCore::run_frame` 改调
  `retrobox_run_guarded`，捕获后置 `CORE_LOST`（`libretro::core_lost()`）、
  返回空帧；`Runtime::core_lost()`；main 计时器检测到 → `state_message =
  "core-lost"` + `invoke_toggle_pause()`；Slint 新增文案「核心异常中止（如
  Vulkan device lost），请重新启动游戏」；load 新游戏时清标记。
- 说明：device lost 本身是 Citra Vulkan 在 MoltenVK 上的稳定性问题（不改核心
  不可修）；现在不再闪退——自动暂停并提示，用户重新启动游戏即可（可读自动档）。
- 验证：`cargo test` 124 通过 / 0 失败 / 38 忽略。

## v0.5.72 3DS《死或生 多重维度》首次启动向导说明（2026-12-23）

- 用户反馈「3ds为什么不是直接进入游戏」：截图停在游戏自带的首次启动向导
  （昵称提示），不是 Citra / 前端 bug。A=J 键、B=K 键，实测流程：
  1. "Your nickname could be displayed…" → A(OK)
  2. "Use the current User Name as your nickname…?" → A(Yes) 或 B(No)
  3. "Activate StreetPass for DEAD OR ALIVE Dimensions?" → **按 B(No)**
     （界面默认高亮 Yes，直接按 A 会掉坑）
  4. "Do you want to create Extra Data?" → A(Yes)（建 SD 附加数据）
  5. "Extra Data created" → A
  6. "Do you want to activate SpotPass?" → **按 B(No)**
  7. "You can change … in the Options Menu." → A → TECMO KOEI logo → 游戏画面
- 若 StreetPass 答 Yes：核心卡在 "Activating StreetPass…" 并循环
  `unmapped Read32 @ 0x00032964 … at PC 0x00000000`（日志有 NWM_UDS
  "Network isn't initialised"）→ 只能强杀重来。Citra 未实现 StreetPass
  （社区已知 DOA Dimensions 不要开 StreetPass/SpotPass，否则冻结）。
- 处理：按上述流程走完向导（已建 Extra Data），游戏进入开场；不需改代码。
  CORES.md 3DS 段补记这个向导。
- 另记：连跑多次后旧 app 进程变成 `TX` 态杀不掉且各留一个窗口 → `System Events
  first process whose name is ...` 会选到僵尸实例、键盘全送错窗口；用
  `first process whose unix id is <pid>` 前置正确实例即可。

## v0.5.71 修复 PS1 爆音：重复帧（video_cb(NULL)）的音频被丢弃（2026-12-23）

- 现象用户：PS1《生化危机3》声音严重爆音。
- 根因：PCSX-ReARMed 的 `retro_run` 在重复帧（vout 未脏）时调用
  `video_cb(NULL, ...)` → 我们的 `LibretroCore::run_frame()` 返回
  `(None, audio)`；而 `sim_loop` 只在 `if let Some(vf) = frame_opt` 时才把
  这一轮的 audio 放进 SimFrame → **这些轮次的音频被丢弃**。实测（临时打点）：
  标题画面 61 calls/s、video_frames 0~1/s、core audio 44834 帧/s → 几乎全部
  被丢；30fps 的 gameplay 也丢一半 → 爆音/断续。
- 修复：`sim_loop` 在无新视频帧时也发「音频专用」SimFrame（width/height=0,
  rgba 空）；`Runtime::tick_raw` 收到 width==0 的帧只 push 音频、不换画面
  （display_aspect 也不更新）。
- 附带：性能监控 FPS 改数 `SimThread::tick_count()`（retro_run 调用次数）
  而不是 produced video frames → PS1 显示 60.0 FPS · 100%（此前 30 FPS ·
  50% 是只数新视频帧的误报）。
- 验证：修复后每 4s `audio.submitted_frames` +176,400 = 44100 帧/s；浮层
  `60.0 FPS · 16.7 ms · 100% · CPU 27%`；`cargo test` 124 通过 / 0 失败 /
  38 忽略。

## v0.5.70 街机画面缩在左上：显示尺寸自愈守卫（2026-12-23）

- 现象：街机《恐龙快打》(dino) 用户截图中同一角色选择画面只占窗口左上约
  608×353（正确按核心 4:3 应为 1004×753，1335×785 窗口）。
- 排查：加临时调试打印验证 `Display::send`：area=[1280,720]→dst=[960,720]，
  area=[1335,753]→dst=[1004,753] 均正确；resize、gfx 面板开/关、库页搜索
  启动、应用/取消都未能复现。窗口/画布/aspect/选项变化依赖 dirty 触发，
  判定为某次参数变化漏了重算的残留状态。
- 修复：`Display::update` 加「自愈守卫」——每 tick 用当前 (画布, effective
  选项, 源尺寸, display_aspect) 重算 viewport，若 != `params[2..4]` 就置
  dirty 重新 send/show。正常时 expected==params 不产生额外 send（实测
  60fps 的 send 来自新帧 dirty，属正常设计）。
- 验证：`cargo test` 124 通过 / 0 失败 / 38 忽略；实测启动/缩放后
  area→dst 正确。

## v0.5.69 游戏性能监控开关（2026-12-23）

- 设置 › 常规与语言 新增第二行「性能监控」：状态 开/关 + 「开启/关闭」按钮，
  点击或键盘 Enter 切换；持久化在 `<root>/performance-monitor.txt`（"1"/"0"，
  默认关）。
- 开启后游戏中**左上角**出现半透明小条：`59.9 FPS · 16.7 ms · 100% · CPU 56%`
- FPS = 模拟线程 `produced_frames()` 增量 / 时间窗口（无 sim 的远程 worker /
  同步路径改用交付帧计数）；`%` = FPS / 核心 `av_info.fps` 标称帧率；
  `CPU` = `getrusage(RUSAGE_SELF)` 的 CPU 时间 / 墙钟 × 100（含全部线程）。
- 每 ~0.5s 刷新一次；暂停/离开游戏自动重置采样基线（不把暂停时间算进窗口）；
  关闭时不绘制任何浮层——沉浸式默认仍无任何常驻 UI。
- 代码：`Runtime::core_fps()`；main.rs timer 采样；prototype 新增 `libc` 依赖
  （getrusage）；Slint `perf-enabled` / `perf-text` 属性 + `toggle-perf` 回调；
  `detail-focus-count` category 0 → 2（语言 + 性能监控）。
- 验证：release 实测开关行（开/关切换，文件 1→0）+ 街机 1943kai 浮层
  `59.9 FPS · 16.7 ms · 100% · CPU 56%`；`cargo test` 124 通过 / 0 失败 /
  38 忽略。

## v0.5.68 修复 PSP ISO 卡黑屏：VFS seek 返回值语义（2026-12-23）

- 现象：启动 PSP《奥特曼 格斗进化0》(奥特格斗进化0 本体.iso) 后停在纯黑
  沉浸式游戏页，App 无响应感（用户「怎么卡住了」）。
- 日志：PPSSPP `CPU_Init didn't recognize file: ...iso. File is too small to
  read the header.` → 加载失败但核心仍报 load 成功 → 黑屏。
- 根因：v0.5.57 为 ruffle 加的前端 VFS 里 `vfs_seek` 成功返回**新位置**。
  RetroArch VFS 实现（de-facto 约定）成功返回 **0**；PPSSPP 的 filestream
  包装写 `filestream_seek(...) != 0 ? -1 : 0` → 把成功当失败 →
  `File::GetFileSize()` 用 seek(END) 得错 → filesize_=0 →
  "File is too small to read the header."。ISO 本身合法（0x8001 CD001、
  0x8008 PSP GAME、463MB）。
- 修复：`vfs_seek` 成功返回 0（位置查询走 vfs_tell），注释说明约定；新增
  单测 `vfs_seek_returns_zero_on_success_and_tell_tracks_position`。
- 验证：release 用 RETROBOX_PSP_ROM 重启该 iso → PPSSPP 正常加载
  disc0:/PSP_GAME 模块，出现《奥特曼 格斗进化0》标题画面（STORY MODE）；
  `cargo test` 124 通过 / 0 失败 / 38 忽略。

## v0.5.67 游戏页沉浸式：播放时只显示游戏画面（2026-12-23）

- 需求：游戏页做成沉浸式设计，除游戏画面外不常驻显示任何内容。
- playing 页移除：左上标题、右上按键提示、`gfx-info` 尺寸/倍率行、左下
  载入/自动读档 state 文案、右下常驻「菜单」按钮（整块删除）。
- 画面框从 `x:24; y:50; w-48; h-76; radius 12; bg #080E1C` 改为铺满整窗
  (0,0,w,h) + #000 背景；NDS 下屏触摸 TouchArea 保留。
- `canvas-w/h`：游戏中不再预留 48/76 边距（= 整窗）；`gfx-open` 时仍减
  480/194 给画面设置面板预览。
- 暂停/菜单入口不变：Esc（键盘）或 Start+Select 手柄和弦 → pause-open
  遮罩（继续 / 存档 / 退出 / 画面与着色器 …）。
- 验证：`cargo test` 123 通过 / 0 失败 / 38 忽略（picture_pipeline 单测的
  画面矩形期望改为全窗口心坐标）；release 实测 1943kai：纯游戏画面无
  常驻 UI，Esc 唤出暂停菜单，Esc 再按恢复。

## v0.5.66 顶部右上角元素对齐同一水平线（2026-12-23）

- 现象（截图框选）：搜索 / 同步状态 / 手柄 / 齿轮 / 时间 高低不一。
- 根因：右上 `HorizontalLayout` 只有 height:36px、没有 y，children 固定高度
  （26/34/21/32/文本）在跨轴顶对齐；Slint 的 layout `alignment` 只管主轴。
  另外整排没设 y 也没垂直居中到 header-h。
- 修复：整排 `y: (parent.height - self.height)/2`；每个子项改成 36px 高容器，
  内部内容用 `y: (parent.height - self.height)/2` 或 `height:36px +
  vertical-alignment: center` 居中（同步胶囊在外层 36 里 y:1 放 34 的胶囊，
  齿轮同理 y:2 + 32）。
- 验证：release 实测像素中心：搜索 292 / 同步 292 / 手柄 294 / 齿轮 292 /
  时间 293（2x 截图，±1 逻辑像素内）；`cargo test` 123 通过 / 0 失败 / 38 忽略。

## v0.5.65 平台筛选条聚焦胶囊上的暗色遮罩：左渐隐矩形缺 x（2026-12-23）

- 现象（截图框选 MD）：选中/聚焦的胶囊上叠着一块 ~56px 宽的暗色渐变遮罩，
  MD 文字被压暗；其他胶囊正常。
- 根因：两端渐隐 Rectangle 里左渐隐没写 x（想默认 0），Slint 实际把它摆到
  了中间。用纯色实验证明：渐变改成纯绿后绿色矩形正覆盖聚焦芯片；补
  `x: 0px` 后绿色回到条带左缘。
- 修复：左渐隐显式 `x: 0px`（右渐隐本来就有 `x: parent.width - self.width`）。
- 验证：release 重建 + 实测（E 进游戏库 → Up → Right×6 → 确认选中 MD）：
  MD 呈现干净粉胶囊 + 白色聚焦边，无暗块；`cargo test` 123 通过 / 0 失败 /
  38 忽略。

## v0.5.64 游戏库平台筛选条布局修复（2026-12-23）

- 问题（截图黄色框）：平台筛选条把 LT 用负 x（-44px）放在条外 → 被窗口左缘
  裁掉一半；整条宽度 `root.width - 2*gutter - 150px` 对右侧 RT 徽标 +「名称
  · N」排序留位不够；胶囊在条带右界硬切、渐隐不明显。
- 修复：布局改为 gutter | LT(28) | 8 | 胶囊条 | 8 | RT(28) | 8 | 排序(96)
  | gutter —— shell `x: gutter + 36px`，`width: max(120, root.width - 2*gutter
  - 176px)`；LT `x: -36px`、RT `x: width + 8px`，都落在窗口留白内不再被裁。
  两端渐隐改 56px 且渐变色 alpha 提高到 F2，被裁的胶囊自然淡出。
- 验证：release 重建 + App 实测截图（首页→E 进游戏库）：LT、RT、名称·769
  全部完整，右侧部分显示的 PCE 由渐隐遮住；`cargo test` 123 通过 / 0 失败 /
  38 忽略。

## v0.5.63 BIOS 与固件面板覆盖全部平台（2026-12-23）

- 需求：BIOS 与固件不能只查 NDS，要支持目前所有平台。
- `retrobox-platform::bios` 重写为全平台需求表 `PLATFORM_BIOS`（26 个平台 id
  全列，单测断言与 `PROFILES` 一一对应）：
  - **必需**：nds（bios7.bin 16K / bios9.bin 4K / firmware.bin 256 或 512K）、
    psp（PPSSPP/assets 目录）、3ds（3DS/aes_keys.txt + 3DS/sysdata）、
    pcfx（pcfx.rom 1M）、segacd（bios_CD_U/E/J.bin 128K 任一）、
    saturn（sega_101.bin / mpr-17933.bin 512K）、dreamcast（dc/dc_boot.bin +
    dc/dc_flash.bin）、ps2（pcsx2/bios 目录非空）。
  - **可选**：nes disksys.rom、gba gba_bios.bin、pce syscard3.pce、
    arcade neogeo.zip、ps1 scph5500/5501/5502.bin。
  - 其余（gb/snes/megadrive/sms/gg/atari2600/wonderswan/ngp/32x/n64/gc/
    flash/java）无 BIOS/固件需求。
  - 候选路径大小写不敏感（BIOS_CD_E.bin 也能匹配 bios_CD_E.bin，区分大小写
    卷也落到实际文件名）；目录型需求 = 存在且非空；文件型按名字+大小。
- `BiosReport::inspect` 巡检所有平台；`is_platform_ready(platform)` 逐平台
  就绪（只看必需项）；`is_complete` = 所有平台必需项；`required_counts()`。
  启动门控 `needs_bios` 改用 `is_platform_ready(profile.id)`（原来误用
  NDS 专用的 is_bootable）。
- `BiosReport::search` 评分改成全平台需求命中数（递归 ≤4 层）。
- UI：BIOS 与固件面板列表改为可滚动的全平台列表（每行 平台 · 名称 [可选] +
  状态详情）；新增 `bios-total` 属性，状态徽标 ok/total；`BiosFileInfo` 增加
  platform/required 字段。
- 验证：真实 `/Users/oneincase/retrobox-bios` 巡检 → **12/12 必需项就绪**
  （NDS/PSP/3DS/PS2/PS1/DC/Saturn/PC-FX/SegaCD 等）；`cargo test` 123 通过 /
  0 失败 / 38 忽略（新增全平台覆盖、大小写不敏感检测、目录型需求测试）。

## v0.5.62 设置：移除局域网配对里的 NDS BIOS 卡片；BIOS 与固件常显匹配列表 + 自动搜索（2026-12-23）

- 局域网配对（设置分类 3）：删除多余的「NDS BIOS / 固件」卡片；可聚焦项从
  3 变 2（本机配对码 / 手动 IP 配对），zone 计数与 settings-activate 的
  index==2 分支一并移除。
- BIOS 与固件（设置分类 4）：面板常显「当前匹配的固件」列表 ——
  bios7.bin / bios9.bin / firmware.bin 的字节数 + sha 前缀与 ok 状态色，
  不再藏在「校验详情」开关后；移除 bios-detail-open 状态与 X=查看校验
  的底部提示，分类 4 只剩「选择文件夹」一项。
- 自动搜索匹配：`BiosReport::search(root)` 递归扫描所选文件夹（最多 4 层），
  文件名+大小都对才算匹配（bios7 16 KiB / bios9 4 KiB / firmware 256 或
  512 KiB），取匹配数最多的目录 inspect（都没匹配上回退所选目录本身）。
  choose-bios：搜索 → 把匹配到的目录写入 bios-directory.txt →
  set_system_directory → apply_bios_report。
- 验证：`cargo test` 121 通过 / 0 失败 / 38 忽略（新增 search 单测：嵌套匹配、
  错误大小干扰、空目录回退）。

## v0.5.61 即时存档核心适配：退出默认存档，不支持的核心直接退出（2026-12-23）

- 需求：「即时存档核心适配，游戏退出默认存档，不支持的直接退出」。
- 核心能力检测：`LibretroCore::supports_save_state()`（`retro_serialize_size() > 0`），
  `Runtime::supports_save_state()`（无游戏 false；NDS/Dreamcast 远程 worker 核心
  按支持处理）。ruffle（Flash）与 FreeJ2ME 的 serialize_size 返回 0 → 不支持。
- 退出流程（`on_exit_game`）：核心支持即时存档 → 照旧自动存 AUTO_SLOT(99)
  后离开；**不支持** → 直接 `leave` 退出，不产生 `exit-error`、不再阻塞在
  暂停页（此前 ruffle/FreeJ2ME 退出会显示「自动存档失败，游戏已保留」且
  出不去）。「放弃存档并退出」路径不变。
- 手动存档/读档：核心不支持时 → `state-message = "unsupported"`，Slint 新增
  文案「此核心不支持即时存档」（不再显示含糊的 save-error / invalid）。
- 验证：`cargo test` 120 通过 / 0 失败 / 38 忽略（新增单测覆盖 PS2 专属键位
  1=L2 与无游戏时 supports_save_state=false）。

## v0.5.60 平台专属默认键位 + 画质/着色器预设（2026-12-23）

- 需求：逐个给平台核心做专属默认按键映射、画质和着色器设置适配。
- **平台专属键位**（新模块 `retrobox-emulator::keymap`）：
  - 通用基线（所有平台）：方向/WASD、J/Z=A、K/X=B、U=X、I=Y、Q=L、E=R、
    回车=Start、退格=Select。
  - 平台附加键：PS 系/现代手柄平台（ps1/ps2/psp/3ds/saturn/dreamcast/gc/
    pcfx/n64）新增 1=L2、2=R2、3=L3、4=R3（N64：L2=Z 触发、R2=C 键模式，
    核心默认 cbutton 映射）；无 L2/R2 概念的平台不抢数字键。
  - `InputPoller::set_keyboard_key_for(platform, key, pressed)` 平台感知；
    `Runtime::set_keyboard_key` 用当前 platform（main.rs 键盘回调改走它）。
    键盘事件改为**所有键**都派发 keyboard callback（原来只派发 joypad
    位非零的键）→ J2ME 的数字 0–9、*、#、q/w/e/r 等能到核心。
  - Slint 按键说明文字补充 L2/R2/L3/R3 与 X/Y 标注。
- **画质 + 着色器预设**（`retrobox-video::graphics::platform_default`，
  `Profiles::effective` 无任何覆盖时的新兜底）：
  - 掌机（gb/gba/wonderswan/ngp）：最近邻 + 整数缩放 + LCD 网格（effect=3,
    strength=55）。
  - 经典家用机/街机（nes/snes/megadrive/pce/sms/gg/segacd/32x/saturn/pcfx/
    atari2600/arcade）：最近邻 + CRT 显像管（effect=2, strength=50）。
  - 3D 主机（ps1/psp/n64/dreamcast/gc）：关闭滤镜 + 内部倍率 2×。
  - ps2/3ds/nds/flash/java 维持默认（linear 双线性、effect 0）。
  - `Runtime::load_prepared` 载入后按 `game/{platform}/{identity}/{game_id}`
    作用域 effective 的 internal 值调用 `set_internal_resolution`（PSP 原
    走 psp_loader 的 display options，仍一致）。
- 验证：`cargo test` 119 通过、0 失败、38 忽略（新增 keymap 2 个单测 + 
  platform_default 预设单测；调整 graphics 旧测试中「gb 未覆盖时 effect=0」
  为 3，体现新的平台默认）。
- 未做：玩家自定义键位编辑 UI（目前是平台默认 + 既有画面设置面板可改）。

## v0.5.59 J2ME 隐藏 java 子进程的 Dock 图标（2026-12-23）

- 现象：启动 Java（J2ME）游戏后 macOS Dock 多出 Java 图标（java 子进程以
  AWT 应用启动，系统把它当作 GUI 应用）。
- 修复：`freej2me-hide-dock.patch`——FreeJ2ME C 桥的 java 启动参数在
  `-jar` 前插入 `-Dapple.awt.UIElement=true`（AWT 不显示 Dock 图标），
  重新构建 freej2me_libretro.dylib 并重签；build-cores.sh freej2me 配方
  增加该补丁。
- 验证：补丁对干净上游 apply-check 通过；`cargo test` 116 通过、0 失败、
  38 忽略。App 实测待用户确认 Dock 不再出现 Java 图标。

## v0.5.58 Flash 游戏卡「加载中」：navigator 异步 executor + 键盘回调派发（2026-12-23）

- 现象：拳皇18_fixed.swf 出加载画面后永远停在「游戏加载中…」/「游戏载入中，请稍候…」。
- 根因：ruffle_libretro 的 navigator 后端被注释掉（`//.with_navigator(...)`），
  核心用 NullNavigatorBackend 且没有 executor 驱动——`spawn_future` 发出的
  fetch future（loadXML / loadMovie / 广告加载）永不完成，加载器永远等下去。
- 修复（新增 `scripts/ruffle-libretro-navigator.patch`，build-cores.sh 应用）：
  - `RetroNavigatorBackend` 改为持有 `upgrade_to_https: bool`（不再借 Config
    生命周期），签名加 bool；`Ruffle` 结构新增 nav_tx/nav_rx +
    `futures::executor::LocalPool`/`LocalSpawner`；`on_load_game` 调
    `.with_navigator(RetroNavigatorBackend::new(&game, movie_url,
    self.nav_tx.clone(), None, self.config.upgrade_to_https))`；`on_run` 每帧
    drain nav_rx 到 nav_spawner 并 `nav_pool.run_until_stalled()`。
  - 实测：App 中加载画面变为「游戏载入中，请稍候…」并出现 4399 广告/统计
    网络请求（isahc），随后 **进入《闪翼拳皇1.8》更新说明界面**（确定按钮）。
- 键盘/鼠标输入：ruffle 的 Flash 按键走 **keyboard callback**
  （`on_keyboard_event`），不走 joypad input_state——此前存了回调但从不派发 →
  有画面无按键。新增 `libretro::send_keyboard_event(down, key)`（映射
  RETROK_UP/DOWN/LEFT/RIGHT=273/274/276/275、RETURN、BACKSPACE、ESCAPE、
  SPACE、字母），`InputPoller::set_keyboard_key` 在更新 joypad 位同时派发
  （未注册回调时 no-op，其它核心不受影响）。
- 遗留：`DefineVideoStream: Couldn't read SWF` 等错误来自截断重建的 SWF 缺数据
  （视频流/尾部），属内容损坏；完整 SWF 不受影响。
- 验证：`cargo test` 116 通过、0 失败、38 忽略；ruffle 冒烟（拳皇18_fixed）
  120 帧通过；App 实测过加载画面到游戏更新界面。
- 注意：dylib 拷到 `platforms/macos/` 后必须在目标路径重新
  `codesign -f -s -`（AMFI 会因 `cs_mtime != mtime` 以 SIGKILL 拒绝 dlopen；
  通用拷出逻辑已有这一步，手动 cp 时别忘）。

## v0.5.57 Flash（Ruffle）跑通：核心构建 + 前端 VFS / 帧时长 / v2 Vulkan 协商（2026-12-23）

- 背景：用户要求准备 Flash 核心并推进真实游戏测试。libretro buildbot 无
  ruffle；找到社区 libretro 端口 `JesseTG/ruffle_libretro`（2023-05 最后
  commit，Ruffle rev 7830a82）。
- **核心构建**（Rust 1.97 / Xcode 27）：
  - `Cargo.toml` 给 wgpu-core 加 `vulkan`+`gles` feature（wgpu 0.16 的
    HalApi for Vulkan 不满足，8 个编译错误）；补丁入库为
    `scripts/ruffle-libretro-wgpu-core-vulkan.patch`。
  - 产物 dlopen 被 dyld 拒："mis-aligned LINKEDIT string pool"
    （LC_SYMTAB.stroff %8 == 4，Xcode 27 ld 的布局 bug）。新增
    `scripts/fix-macho-string-align.py`：在 string pool 前插 4 字节 0，
    ≥ 插入点的 load command 偏移字段 +4；code signature 需 16 对齐 → 在
    其前补 padding 并把 ≥ 该点的字段同步后移；`__LINKEDIT` filesize 同步；
    最后 `codesign -f -s -` 重签 → dlopen OK。
  - `build-cores.sh` 的 ruffle 配方改为 JesseTG 仓库 + 上述补丁/修对齐/重签。
- **前端为 ruffle 补齐**（retrobox-emulator::libretro + retrobox-video）：
  - VFS v3：ruffle 在 set_environment 强制要求 GET_VFS_INTERFACE（缺了
    panic）→ 实现全套 VFS（open/close/size/tell/seek/read/write/flush/
    remove/rename/truncate/stat/mkdir/opendir/readdir/dirent_*/closedir）
    映射到 std::fs。
  - `SET_FRAME_TIME_CALLBACK(21)`：此前只返回 true 不调；现在保存并在每帧
    run() 前调 `callback(reference)`——rust-libretro 的 on_run delta 来自它，
    不调则 ruffle 不 tick（0 帧）。
  - `SET_INPUT_DESCRIPTORS(11)`、`SET_KEYBOARD_CALLBACK(12)`、
    `SET_SUPPORT_NO_GAME(18)`、`SET_CONTROLLER_INFO(35)`、
    `GET_INPUT_BITMASKS(65587)` 接受并（键盘回调）保存。
  - Vulkan negotiation v2：ruffle 只实现 `create_instance` /
    `create_device2`（v1 create_device 恒 false）。vulkan_frontend 新增
    `new_with_negotiation_v2`（create_instance → 枚举 gpu → 早接接口 →
    create_device2 → 替换 frontend）；vulkan_context 补 v2 回调类型。
  - 修正 `GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT`：data 是
    `retro_hw_render_context_negotiation_interface {interface_type@0,
    interface_version@4}`；原来把 version 写到 offset 0（并留 version=0）
    → ruffle 报 "frontend only supports version 0"。现在写 offset 4。
- **测试**：
  - 合成 12fps 最小 SWF 可加载，25/120 帧（12fps×2s@60Hz≈24 帧，行为
    正常）；合成 60fps 1000 帧 SWF 通过 ruffle 冒烟（120 帧 + 音频）。
  - ruffle 无即时存档（retro_serialize_size=0）：flash 门控测试改走
    `run_platform_smoke_opts(..., false)` 关闭往返，其它平台不变。
  - 用户真实游戏「拳皇18.swf」：CWS 压缩流在文件尾被截断（zlib
    incomplete deflate stream；声明 42762108 字节、实际解出 42762126 但
    未到 EOF）→ 原文件无法加载。把已解压部分重建为 FWS 的
    `拳皇18_fixed.swf`（同目录）可加载并跑通 120 帧冒烟。
  - `cargo test` 116 通过、0 失败、38 忽略；release App 以
    `RETROBOX_FLASH_ROM=拳皇18_fixed.swf` 启动，ruffle Vulkan 协商成功、
    持续 submit_frame/render（日志）。
- 未做：完整可玩性（受截断文件所限）、Flash 即时存档。

## v0.5.56 游戏库平台分类条恢复完整标签与横向滚动（2026-12-23）

- 现象：v0.5.10 的收纳布局把非选中平台压成 24px 宽、10px 字号并斜向叠放，
  截图里平台名只剩 `N…/G…/S…` 等省略文本，无法辨认；筛选条还没有左边距，
  LT 徽标被推到窗口之外。
- 修复：平台筛选条改为单行等宽胶囊（17px 完整标签），左侧与顶部导航的
  `gutter` 对齐；外条宽度给 LT/RT 徽标和右侧「名称 · N」排序入口留位。
  `Flickable` 横向滚动，`chip-index` 变化、首次进入游戏库、窗口尺寸变化时
  用 `scroll-to` 把焦点标签滚入视野（居中、两端收敛）；还有隐藏内容的一侧
  显示渐隐提示，鼠标可拖拽/滚轮横向浏览。
- `HeaderPill` 移除 `compact` 状态与 10px 小字分支，恢复统一胶囊样式。
- 验证：新增 `platform_strip_reveals_focused_and_selected_chip`（第 10 个
  平台自动居中、重进游戏库定位已选 JAVA、1000×620 英文界面不截断）；
  `cargo test` 116 通过、0 失败、38 忽略（29 个测试套件，完整输出见当次提交）。
  另以 `RETROBOX_TEST_SNAPSHOTS` 检查 1280×720 与 1000×620 渲染快照。

## v0.5.55 实机验收一轮修复：PS2 输入 / DC 独立进程 / J2ME 跑通（2026-12-23）

- **PS2 输入修复**（`retrobox-emulator::libretro`）：实测 logs 显示 PCSX2
  libretro 用两种此前不处理的方式查询输入——`device=1 id=256`
  （`RETRO_DEVICE_ID_JOYPAD_MASK` 批量掩码查询）与 `device=5`
  （`RETRO_DEVICE_ANALOG` 摇杆查询）；以前 `id>=16` 返回 0、ANALOG 不处理 →
  按键全无。`input_state` 现已实现：JOYPAD_MASK 返回完整 16 位按钮掩码；
  ANALOG 把方向键映射为左摇杆满行程（右-左 / 下-上）、按钮模拟压力
  `i16::MAX`。另补 `retro_set_controller_port_device(0, JOYPAD)`（可选符号，
  缺失时跳过）——核心在收到显式控制器声明前 input 查询落空。
  验证：PS2 实机可选菜单、能移动（用户确认"ps2 目前正常"）。
- **Dreamcast 换游戏闪退修复**：Flycast（C++）进程内二次 `retro_load_game`
  以 `fatal runtime error: Rust cannot catch foreign exceptions` 整 App
  abort（2026-12-23 实测第一 DC 游戏退出后进第二个即闪退）。按用户要求
  **不驻留内存**：Dreamcast 改为与 NDS 同走 `--retrobox-core-worker` 独立
  核心进程（`core_process::Remote::start` 增平台参数，worker 平台 id 由
  启动参数传入而不再硬编码 "nds"）；一次装卡一个进程、退出即回收、换游戏
  等于全新进程。ui_io 的 remote 分支与 main.rs env-boot 分支
  `matches!(platform, "nds" | "dreamcast")`。
- **Dreamcast BIOS 路径**：Flycast 从 `<system>/dc/` 读 BIOS（`dc_boot.bin`
  等），此前放在 system 根目录 → `Unable to find bios` 退到 reios 硬跑
  商业游戏 → `EXC_BAD_ACCESS`。已把 BIOS 放进 `dc/` 子目录（用户侧文件
  操作，代码无改）。**识别空格路径**：老核心的目录遍历有空格路径缺陷
  （`.../Application Support/RetroBox/bios` 下找不到 BIOS，迁到无空格
  路径 `/Users/oneincase/retrobox-bios` 后正常）——已把 BIOS 目录迁到
  无空格路径并更新 `bios-directory.txt`。
- **J2ME（FreeJ2ME）整条跑通链**（`prototype/scripts/freej2me-jdk9-compat.patch`
  + 已有 `freej2me-macos.patch`）：
  - JDK 9+ 类加载兼容：`MIDletLoader.loadClass(String)` 重写在 JDK 9+
    委派模型下不再被调 → 改为 `protected findClass` 重写 + 调用点
    `Class.forName(name, true, this)`；catch 由 `return null` 改为抛
    `ClassNotFoundException`。
  - **中文路径乱码**：C 桥按 UTF-8 字节经管道发路径，Java 端逐字节
    `(char)` 拼成 Latin-1 乱码（`æ%C2%96©…`）→ `findResource` 返回 null
    → className 为 null → NPE。`Libretro.java` 的 case 10 游戏路径与
    case 11 存档路径都改为 `new String(bytes, ISO_8859_1)` → UTF-8 还原。
  - 运行时：把本机 JDK 11 打成 `retrobox-bios/freej2me_system/jre.tar.gz`
    （核心 bundled_jre 自动解压优先使用）；jar 用 JDK 11 重新编译
    （class 55，此前 JDK 21 编译的 65 与 JDK 11 运行时 UnsupportedClassVersionError）。
  - **换游戏重新 init**：FreeJ2ME 的 `retro_unload_game` 只 kill java 子
    进程，管道/booted 全局残留 → 第二次 `retro_load_game` 向死管道写 →
    java 收不到游戏、静默死亡黑屏。`load_with_display` 在 profile=="java"
    且此前已 start 时 `deinit()` → `init()` 重建 java 进程与管道。
    （结构体新增 `init: InitFn` 与 `java_started: bool` 字段。）
  - 验证：斩妖伏魔录3 出画面、可按键；退出后再进斩妖伏魔录4 正常且**有声音**
    （v0.5.53 的 JDK21→11 排查链见本段之前的记录）。
- 验证：`cargo test` 115 通过、0 失败、38 忽略（本轮仅 Rust 行为改动的
  两处：input_state 与 java re-init；另见下）。`smoke.rs` 的
  `Remote::start` 调用点已同步加 `"nds"` 参数。
- 未做：Flash 核心仍无上游分发（用户自备）；PS2/DC/J2ME 真实核心门控冒烟
  仍为 ignored（本轮由用户实机确认，未固化进自动测试）。

## v0.5.54 PS2 BIOS 排障：Abdess 合集格式不兼容（2026-12-23）

- 现象：用户放入 BIOS 后点启动仍报 `Could not find any valid PS2 BIOS File
  in ".../pcsx2/bios"`（核心日志无上游的 "Searching for a BIOS image"）。
- 排查：对 Abdess/retrobios 合集（用户提供的 `/Volumes/bit2t/RetroBIOS`，
  SHA1 与官网清单一致）的 90 个 4MB PS2 BIN 逐一做布局分析：
  - offset 0 是 MIPS 引导代码（`lui $k0,0xbfc0` 等），而非 romdir 表；
  - 全文件用多种标准（表自洽 / ROMDIR 自引用 / RESET→ROMDIR 链含 ROMVER）
    扫描均无符合 PCSX2 `LoadBiosVersion` 判定（从 offset 0 逐 16 字节记录
    读表、按累计偏移取 ROMVER）的自洽 romdir 表；
  - `ROMVER` 字符串（如 `0220JC20060905` + "System ROM Version 5.0"）可
    检出，证明文件是真实 BIOS 内容，但**布局不是模拟器 dump 格式**
    （romdir 表未落在文件头，数据排布与表偏移不对应）。
- 结论与行动：该合集的 PS2 BIOS 对 PCSX2 不可用，不做无把握的格式转换；
  文档（CORES.md）如实记录格式教训，标注"不要从该合集取 PS2 BIOS"。
  需要 PS2 BIOS 时应使用标准来源：PS2 自制软件 BIOS Dumper 从自有主机
  dump（输出即 PCSX2 兼容格式）或其它确认兼容的 dump。合集里的 PS1 BIOS
  （scph5500/5501/5502）与 PS1 核心不受影响。
- 另查证：`libretro/pcsx2` 仓库已 404（libretro-super 配方为历史遗留），
  buildbot 的 pcsx2 dylib 无源码对照；Ruffle 上游消失与 flashem=VTech
  的结论维持 v0.5.53 不变。
- 验证：`cargo test` 115 通过、0 失败、38 忽略。PS2 实机启动继续阻塞在
  BIOS 来源（待用户提供标准格式 dump）。

## v0.5.53 PS2 / J2ME 核心装机；Flash 核心上游查证（2026-12-23）

- 背景：用户在 UI 看到"core dylib not found: pcsx2_libretro.dylib"（识别
  修复后 v0.5.51 声明的三个新平台里，PS2 立即可玩性只差核心本体）。
- **PS2**：从 libretro buildbot nightly（apple/osx/arm64）取预编译
  `pcsx2_libretro.dylib`（10.4 MB，Mach-O arm64，与 Dolphin 同先例），放入
  `platforms/macos/` 并 ad-hoc 签名（Apple silicon 必签，否则 dlopen 被
  SIGKILL）。核心按启动游戏时解析路径，运行中的应用直接拾取，无需重启。
- **J2ME**：上游更正为 `hex007/freej2me`（此前误写 libretro/freej2me，该
  仓库不存在；libretro-super recipes 同指向 hex007）。源码构建成功：
  - dylib：`make -C src/libretro platform=osx ARCH=arm64`，产物 125 KB
    （C 桥）。上游把 POSIX 分支全部写成 `#ifdef __linux__`，macOS 落空
    （extraneous brace / write_to_pipe 未定义）——这也是 buildbot 从不出
    osx 包的原因；新增 `scripts/freej2me-macos.patch`（8 处改为
    `defined(__linux__) || defined(__APPLE__)`）修复。
  - jar：`ant` 产出 `build/freej2me-lr.jar`（本机 brew 装 ant 1.10.18），
    已复制到用户 BIOS 目录 `~/Library/Application Support/RetroBox/bios/`；
    PATH 上 java（JDK 21）跑 jar 验证通过。
  - 架构：dylib 只是 C 桥，运行时由核心 spawn `java -jar freej2me-lr.jar`
    子进程——jar 属运行时必需品而非可选 BIOS。
- **Flash**：查证后不接核心。buildbot 的 `flashem` 实为 VTech V.Flash /
  V.Smile 模拟器（strings 验证：Boot ROM `70004.bin/vflash_us.bin`），与
  Adobe Flash 无关；Ruffle 的 libretro 端口上游已消失（libretro/Ruffle
  404、buildbot 从无 ruffle 包、libretro-super 无 recipe）。flash 平台档案
  与 SWF 校验保留，核心标注为用户自备；THIRD_PARTY.md / CORES.md 如实更新
  （Ruffle 行加"无上游分发"说明，FreeJ2ME 行更正上游与 jar 依赖）。
- 构建：`build-cores.sh` 的 freej2me 配方更正（hex007 仓库 + macos 补丁 +
  `-C src/libretro` make + ant jar + 部署提示）。补丁文件
  `scripts/freej2me-macos.patch` 入库。
- 验证：`cargo test` 115 通过、0 失败、38 忽略（本轮无 Rust 行为变更，仅
  构建配方与文档）。PS2 实机启动、J2ME MIDlet 运行仍待用户提供内容验收。

## v0.5.52 PS2 镜像识别修复：PVD off-by-one + 重排布局（2026-12-23）

- 现象：用户实测生化危机4.iso（PS2 游戏，SLPM_662.13）在游戏库被识别为 PSP。
- 根因一（v0.5.37 遗留，`sniff_playstation_iso`）：ISO9660 PVD 的 `CD001`
  签名在 **0x8001**（类型字节占 0x8000），代码却判定 `buf[0x8000..0x8005]`
  （读到 `\x01CD00`），**恒为 false**——"PLAYSTATION 镜像不兜底归 PSP"的
  历史修复从未实际生效，所有 PS1/PS2 光盘 iso 一直 fallthrough 归 PSP
  （v0.5.37 的 kickoff 记录与真实行为不符，本次更正）。单测镜像构造把
  CD001 也写在 0x8000，与实现同错位、自洽通过，掩盖了缺陷。
- 根因二（v0.5.51 新增 `sniff_ps2_iso`）：先按"头部 1 MiB 内找 `BOOT2`"
  实现，而用户的生化危机4.iso 是重排布局——根目录 LBA 261 正常，但
  SYSTEM.CNF 数据在盘尾 LBA 2151788（≈4.1 GiB），头部窗口内没有 BOOT2。
- 修复（`retrobox-domain::platform`）：
  - `CD001` 判定改 `0x8001..0x8006`（`sniff_playstation_iso` 与新增的
    `playstation_pvd` 同步修正）；测试镜像构造改为真实 PVD 布局。
  - `sniff_ps2_iso` 改为精确解析：PVD `PLAYSTATION` → 根目录记录（PVD
    offset 156）遍历目录扇区找 `SYSTEM.CNF`（共享 `dir_entry_lba`）→
    读其内容判 `BOOT2`。三步 seek 每步 ≤16 KiB，与镜像布局无关。
  - `valid_ps2_rom`（校验头 1 MiB）接受三个特征之一：`BOOT2` 字符串 /
    根目录扇区在头部内可解析出 SYSTEM.CNF 记录 / PS2 独有的 `cdrom0:\`
    路径特征，与精确嗅探互补，避免"嗅探判 ps2、校验拒绝"不一致。
  - cue+bin 分支维持盘前部 16 MiB 内搜 `BOOT2`（raw2352 目录解析另行处理）。
- 验证：用户真实镜像逐扇区复刻算法验证通过（PVD → LBA 261 根目录 →
  LBA 2151788 SYSTEM.CNF → `BOOT2 = cdrom0:\SLPM_662.13;1` → ps2；校验器
  头部特征 b 同过）。单测重造为标准 ISO 结构并新增"SYSTEM.CNF 在盘尾"
  布局用例（旧窗口版在该用例必败）。`cargo test` 115 通过、0 失败、
  38 忽略。PS1 镜像（`BOOT =` 无 BOOT2）仍拒绝兜底。
- 用户侧操作：重新构建并重启应用后**重新扫描游戏库**——旧 psp 条目按路径
  迁移为 ps2（upsert 既有行为）；PS2 运行还需自备 BIOS 放 pcsx2/bios。

## v0.5.51 PS2 / Flash / J2ME 核心接入（2026-12-23）

- 需求：添加 GB、GBC、PS2、Flash、Java 等核心支持。GB/GBC 已由 v0.5.8 的 `gb`
  档案（Gambatte）覆盖，本次实际新增 PS2 / Flash / J2ME 三个平台。
- 平台档案（`retrobox-domain::platform`，PROFILES 23→26）：
  - **PS2**（`ps2`，PCSX2 libretro，GPL-3.0）：扩展名 `.iso`，与 PSP/GC 共用。
    `profile_for_path` 消歧升级为 GC 盘头魔数 → PS2（ISO9660 PVD
    system_identifier `PLAYSTATION` + 头部 SYSTEM.CNF 的 `BOOT2` 行）→ PS1
    拒绝（维持 v0.5.37 不兜底归 PSP 的历史修复）→ PSP；cue+bin 在盘前部
    16 MiB 内搜 `BOOT2` 识别（PS1 的 SYSTEM.CNF 是 `BOOT =`，不会命中）。
    `.chd` 无廉价魔数维持 PS1 默认归属，PS2 镜像请用 iso/cue+bin。校验器与
    嗅探共用 `ps2_iso_marker` 纯函数（校验头 1 MiB）。`needs_bios=false`：
    现有 BIOS 巡检（bios7/bios9）是 melonDS 专用，置 true 会误拦 PS2，无 BIOS
    由核心自行拒绝加载（PCSX2 从 system 目录 pcsx2/bios 读 BIOS）。
  - **Flash**（`flash`，Ruffle libretro，MIT / Apache-2.0）：扩展名 `.swf`，
    校验器认 FWS/CWS/ZWS 签名 + 版本号 ≥1（SWF 可小于 4 KiB，不用弱校验下限）。
  - **J2ME**（`java`，FreeJ2ME，GPL-3.0）：扩展名 `.jar`，zip 魔数 + 4 KiB
    下限。核心执行 MIDlet 需要系统 JDK 8+ 运行时，缺失由核心报错。
- 构建配方（`scripts/build-cores.sh`）：新增 pcsx2（cmake `-DLIBRETRO=ON`）、
  ruffle（`cargo build --release -p ruffle_libretro`）、freej2me（make，需
  JDK）。三个配方按 buildbot 流程整理，尚未在本机实机编译验证；也可直接取
  libretro buildbot 预编译。
- 门控集成测试：multicore 新增 ps2（600 帧）/flash/java（120 帧）冒烟，无核心
  与 ROM 环境时保持 ignored（9→12）。
- 许可与文档：THIRD_PARTY.md 新增 PCSX2/Ruffle/FreeJ2ME 三行；CORES.md 矩阵与
  平台说明、README 平台列表同步；backlog 新增 EMU-006。
- 验证：本机 Apple M5，`cargo test` 116 通过、0 失败、38 忽略；新增 PS2 iso
  消歧（BOOT2 命中→ps2、缺 BOOT2 的 PS1 镜像仍拒绝）、cue BOOT2 嗅探、三平台
  校验器与 SWF/JAR 魔数门禁等单测。PS2/Flash/J2ME 真实核心实机冒烟未验收，
  不视为生产能力。

## v0.5.50 3DS 存档恢复 MoltenVK 崩溃修复（2026-12-23）

- 现象：3DS 游戏读取即时存档时整进程 SIGSEGV，两份崩溃报告（macOS DiagnosticReports）同栈：`retro_unserialize` → `System::LoadStateBuffer` → `System::serialize`（Shutdown+Init 重建）→ `RendererVulkan::BuildPipelines` → `vkCreateGraphicsPipelines` → MoltenVK `MVKPipeline::MVKPipeline` 访问 `0x30` 无效地址。
- 根因：`EmuWindow_LibRetro::ShouldDeferRendererInit` 首次初始化后返回 false，存档恢复的重建走普通 3 参数构造自建 VkInstance（headless 下日志 `Presentation not supported on this platform`），与前端 `vk_create_device` 协商的 device/surface 脱节；普通构造的渲染器在 MoltenVK 上访问失效对象崩溃。
- 修复（`prototype/scripts/citra-libretro-savestate.patch`，构建脚本补丁链第 4 层）：libretro 下渲染器初始化永远走延迟路径（删除 firstInit）；`vk_create_device` 保存协商 `VkInstance`/`VkPhysicalDevice`；新增 `recreate_vulkan_renderer_if_needed` 用协商对象重建；`retro_unserialize` 成功后调 `context_reset()` 补全渲染器与上下文；`System::serialize` 尾部 `g_renderer->Sync()` 加空指针保护。
- 验证（第一阶段）：核心重建部署成功；`cargo test --workspace` 113 通过、0 失败、35 忽略；实机读档确认存档恢复不再 SIGSEGV——重建走协商对象（不再出现 `Presentation not supported`），游戏开始运行。但模拟一开跑即触发 Citra `core/memory.cpp` `RasterizerMarkRegionCached` 的 `UNREACHABLE`（SIGTRAP）：恢复的页表/marker 标记"GPU 已缓存"，而延迟路径新建的 rasterizer cache 为空，首次 `RegisterSurface` 重复 mark 已缓存页触发断言。
- 追加修复：`RasterizerMarkRegionCached` 的页状态切换幂等化——已是目标状态（重复 mark / 重复 unmark）时记录警告并跳过，marker、页表与 cache 向一致收敛，不再中断进程（区别于 v0.5.45 撤回的容错：本次错位源是恢复路径的已知窗口，幂等后状态自然对齐）。幂等化后实机读档推进到 6.26s，再触发 rasterizer cache 深层断言 `Region owner has invalid regions`（v0.5.45 同族）：恢复快照的 marker/页表"已缓存"标记与重建后 cache 的 `cached_pages`/`dirty_regions`/surface 归属多处联动错位。
- 治本修复：新增 `MemorySystem::RasterizerResetCachedPages()`——读档反序列化完成后、重建渲染器之前，把所有进程页表的 `RasterizerCachedMemory` 页转回 `Memory`（恢复指针）并清空 `cache_marker`，页状态统一为"无 GPU 缓存"冷启动起点；随后 `context_reset()` 重建渲染器按需重新 mark，三份状态从头保持一致。
- 验证（第三阶段）：核心重建部署成功（全量重链 246 目标）；实机 3DS 读档往返验收待用户确认后回填。

## v0.5.49 Vulkan 共享队列同步（2026-12-23）

- 核心提交与前端回读共用 FIFO 队列锁。回调独立保存图像和同步索引，避免等待队列时反向获取前端锁。回读提交失败自动解锁，确认 fence 完成后才复用回读资源。Citra 实验核心需用新版脚本重建，覆盖调度、呈现与设备空闲等待。
- `cargo test` 113 通过、0 失败、33 忽略。双线程同一 VkQueue 共 4,000 次提交通过。PSP《战神 斯巴达之魂》8× 注入争用跑满 600 秒，产出 56.94 fps、取帧 53.98 fps，回读等待 26 次，最长帧间隔 314.77 ms。Citra 和 Dolphin 各 180 次循环出帧与卸载通过，macOS 开发包重建成功。
- 3DS / GC 长测已完成。兼容的 1.4.357 验证层下，3DS 600 秒通过，产出 31.34 fps、取帧 30.98 fps，RGB 样本持续变化，验证层 0 错误；GC 600 秒通过，产出 33.32 fps、取帧 32.66 fps，音频 3,148,965 帧，验证层 0 错误。PPSSPP 1.4.370 验证层的 portability subset 报错改为隔离 1.4.357 验证脚本处理，详见验收记录。
- 修正音频验收统计。`audio_audible` 只代表 CPAL 输出端消费到的非零帧，不能代表核心是否提交音频。新增 `audio_submitted` 计数。Citra 180 帧短测收到 104,320 个立体声帧，确认音频回调链路正常。

## v0.5.48 Libretro 核心选项更新回调（2026-12-23）

- 对照 libretro.h 修正命令 17 的应答。有效查询返回接口支持状态，向调用方的布尔值写入是否有更新，读取后清除更新标志。空指针请求失败并保留待通知的变更。PSP 画质仍在重开时应用。
- 验证 `cargo test` 111 通过、0 失败、31 忽略，包含空指针、更新和重复查询测试。另跑 PSP 重开测试通过，8× 切换到 2×，确认 2× MSAA。重建开发包后经启动脚本确认 Vulkan 3840×2160。
- 当时的队列锁回调只记录状态。共享队列同步及并发验收见 v0.5.49。

## v0.5.47 PSP 内部分辨率与 Vulkan 恢复（2026-12-23）

- 修正 v0.5.30 的归因。PPSSPP 1ddfe7da 收到错误的 `8x` 等标签时可留下 0×0 的 Vulkan 输出，在 `VulkanQueueRunner::RunSteps` 读取空帧缓冲表时崩溃。本机用同一核心和《战神》复现，单独改为核心注册的宽高字符串后 2×、8× 均出帧。没有更换核心。
- macOS 自动模式在串行启动线程探测 Vulkan，缺少 loader 或设备时使用软件 1×。按单游戏、平台、全局顺序在装卡前读取已应用的画质配置。新增各向异性过滤、xBRZ 和 MSAA，退出并重新打开游戏生效。显示实际后端与源帧尺寸，PSP 的 Retina 处理尺寸受源图和物理像素上限约束。模拟线程直接移交未旋转 RGBA 缓冲。
- 本机 Apple M5，`cargo test` 111 通过、0 失败、31 忽略。单独运行门控测试，《战神》8× 启动阶段 600 次调用回读 242 帧、3840×2160、末帧 6895 种 RGB 颜色（包含异步启动，不代表运行帧率），模拟线程验收取得 200 帧。重开测试先按平台配置输出 3840×2160，再按单游戏覆盖输出 960×540，两次各取 120 帧，第二次核心日志确认 2× MSAA。《奥特格斗进化0》Vulkan 8× 和显式软件模式均通过即时存档往返。模拟缺失 loader 时《战神》自动回退软件并通过存档往返。
- `prototype/scripts/build-macos.sh --debug` 开发包使用内置 Frameworks/MoltenVK，以用户配置副本启动《战神》确认 Vulkan 与 3840×2160。启动脚本改为指向 workspace 的 target，已验证脚本启动。Slint 测试覆盖三项切换和取消。切换会话、退出游戏及原帧直出时作废旧滤镜结果，新增迟到结果回归测试。未验收全程游戏、全倍率组合及长时间性能。

## v0.5.46 GameCube（Dolphin）接入 Vulkan 后端（2026-12-23）

- 动机：GC 之前走 GL 前端。Dolphin libretro dylib 自带 Vulkan 后端（libretro/dolphin fork，negotiation v2 结构），接入已有 Vulkan 前端。
- 改动：
  - **GET_PREFERRED_HW_RENDER 答 Vulkan 时返回 true**（原来返回 `vulkan_available()`，加载期必经 false → Dolphin 的 `Video::Init` 只在 env 回调返回 true 时才采用偏好值，否则回落到 OpenGL——这是 GC 之前走 OGL 的原因）。
  - `new_with_negotiation` 加 `want_surface` 参数：GC 时用 objc runtime 建不依附 NSView 的 **CAMetalLayer**（`[CAMetalLayer layer]`，drawableSize 640×480），经 `ash::ext::metal_surface` 建 VkSurfaceKHR 传给协商 `create_device`。Dolphin 的 `Video_InitializeBackend` 要求非空 surface（null 会跳过 swapchain → VKGfx 进 headless 分支不出帧）。
  - 回读新增 **VK_FORMAT_A2B10G10R10_UNORM_PACK32** 支持（Dolphin 交换链格式）：10-bit 打包 → RGBA8（R 低 10 位 / G 10-19 / B 20-29，alpha 置 255）+ 单测。
- 验证（CUA 实机，风之杖）：
  - 日志 `Using GFX backend: Vulkan`，画面 640×528 标题画面正常；
  - Esc 暂停 → 保存到槽位 1 → “已保存到槽位 1” ✓；自动存档并退出 → 回首页“已自动存档”，未崩 ✓；
  - `cargo test --workspace` 106 通过 / 0 失败 / 30 忽略。
- 其他平台行为不变：N64/PS1 仍走 GL；PSP 默认软件路径（HW_RENDER_ALLOWED=false）同前；3DS 默认 Vulkan 同前。

## v0.5.45 3DS 实机推进与 Citra 模拟层崩溃记录（2026-12-23）

- **死或生 多重维度**：默认 Vulkan 路径启动 → 昵称告知 → “Use the current User Name…? Yes/No” 对话框（J 确认有效）→ “Activating StreetPass…” 后模拟 CPU `unmapped Read32 @0x320 … PC 0` 刷屏（CEC/StreetPass 存档路径缺失相关）。
- **生化危机启示录汉化版**：约 11.6s 模拟时间触发 Citra `video_core/rasterizer_cache/rasterizer_cache.h:1243 ASSERT_MSG(surface.IsRegionValid(interval), "Region owner has invalid regions")` → SIGTRAP 133 整进程退出。尝试把该断言改为容错（日志 warning + 跳过 interval 并从 dirty_regions 清除）：随后立即在 `core/memory.cpp:708`（`RasterizerMarkRegionCached` 的 UNREACHABLE）崩 → 页状态已不一致，容错无益，**已撤回**（dylib 恢复为与 `prototype/scripts/citra-libretro-macos-vulkan.patch` 一致的版本）。
- 结论：Vulkan 图形转译层已验证出图（DOA 连续推进到 StreetPass、RE 启动）；上述崩溃属 Citra 模拟层缺陷（libretro/citra fork @ ffd1281b 已是上游 HEAD，无更新版本）。后续需升级核心源码或移植上游修复；触摸/双屏 300 帧规范验收仍未做。

## v0.5.44 3DS Vulkan 默认开启（2026-12-23）

- 实机：库里的 3DS 仍显示旧的“3DS 暂不可用”拦截提示（v0.5.43 的 Vulkan 开关需要显式环境变量）。补丁版 Citra 已随仓 → **macOS 上 3DS 默认走 Vulkan**（`three_ds_vulkan_from_env`：未设变量默认 true；`RETROBOX_3DS_BACKEND=opengl|gl|off|0|false` 才退回旧 GL 路径并被前置拦截提示）。
- 用了未打补丁的旧 citra 核心时：3DS Vulkan 路径下 SET_HW_RENDER 拒绝 GL → load_game false → 明确错误“3DS Vulkan 初始化失败：核心未接受 Vulkan 后端（需要补丁版 citra_libretro.dylib，支持 citra_graphics_api 选项）”。
- 补单测（默认/显式退回解析）；`cargo test --workspace` 105 通过 / 0 失败 / 30 忽略。

## v0.5.43 3DS Vulkan 转译实验路径（按 3DS 转译设计提案实施，提案已随落地移除，2026-12-23）

- **核心（cores-src/citra-libretro @ ffd1281b，源码不入库；补丁 prototype/scripts/citra-libretro-macos-vulkan.patch，构建脚本 prototype/scripts/build-citra-vulkan.sh）**：
  - 恢复 `citra_graphics_api` 选项注册与读取（原硬编码 `std::string("OpenGL")`，注释掉了变量读取）；默认仍 Auto→按前端偏好。
  - headless 前端：`surface == VK_NULL_HANDLE` 时 Swapchain 不走 `getSurfaceFormats/PresentModes/CapabilitiesKHR`（固定 RGBA8/Fifo/窗口尺寸）。
  - libretro present 路径修复：`CopyToSwapchain` submit 只等 `frame->render_ready`（libretro 版 `AcquireNextImage` 不 signal `image_acquired` → 原 GPU 提交永远等不到，`MasterSemaphoreTimeline::Wait` 自旋）；post_barrier 的 newLayout 改 `eShaderReadOnlyOptimal` 与 `retro_image.image_layout` 声明一致（否则回读全黑）。
  - `Vulkan::Instance` libretro 构造器：`library{OpenLibrary()}`（此前空 shared_ptr → `SetMoltenVkConfig` `dlsym(NULL)` 崩）；`OpenLibrary` 按名 dlopen 失败时按绝对候选路径找 MoltenVK（同前端 search_paths）；析构里 `release()` instance/device（所有权归前端 ash，避免双重销毁 SEGV）。
  - 构建：cmake Ninja + `-DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DENABLE_OPT=OFF -DUSE_SYSTEM_MOLTENVK=ON`，嵌套子模块；dylib 装 platforms/macos（install_name_tool 改 `@loader_path/libMoltenVK.dylib` + ad-hoc 签名）。
- **前端**：
  - **libretro.h enum 修正**：`OPENGL_CORE=3` / `OPENGLES3=4`（此前写反）；补 ABI 数字断言测试。N64/PS1/GC 走 GL 分支的行为不变。
  - **RETROBOX_3DS_BACKEND=vulkan 实验开关**：seed `citra_graphics_api=Vulkan`；`GET_PREFERRED_HW_RENDER` 答 Vulkan；3DS 实验路径下 GL 请求被拒（返回 false，不伪装 Vulkan）；`app_context::load_platform_core` 默认仍拦截 3DS，仅开关开启时放行（提示里给出开关）。
  - **Vulkan 协商早接接口**：`new_with_negotiation` 改为自行安装；调 `create_device` 前先用前端自建 device 的“临时前端”装入全局槽位（接口指针/句柄稳定），成功后把协商 device/queue 换进同一 Box 并销毁临时设备（不能给 `ash::Device::load` 传 null：会立刻 `vkGetDeviceProcAddr(null)` → MoltenVK 崩）；`start_hw_render` 先置 `VULKAN_INTERFACE_READY`。否则 Citra 在 create_device 内的 Swapchain 构造取不到接口。
- **验证**：
  - headless probe（死或生 多重维度.cci）：load Ok → 300 帧（前 ~84 帧启动黑屏，之后 RGB 非零帧 ~225929 像素）→ 抓帧为 400×480 “Checking save data…” → unload Ok，exit 0。
  - 实机（CUA）：`RETROBOX_3DS_BACKEND=vulkan` + 死或生 自动加载 → 窗口显示 400×480 “Activating StreetPass…”（Vulkan 在 GUI 生效）。
  - `cargo test --workspace` 104 通过 / 0 失败 / 30 忽略。
- **已知限制**：该游戏启动到 StreetPass/CEC 后模拟 CPU 出现 `unmapped Read32 … PC 0`（Citra 用户目录 nand/sdmc 的 CEC 存档缺失相关，属模拟层待查）；触摸/双屏规范 300 帧验收未做；Citra 许可（GPLv2+）发布前核对；默认 3DS 仍被拦截。

## v0.5.42 N64 黑屏修复（上游 GLideN64 macOS core profile 缺陷，2026-12-23）

- **根因（上游 mupen64plus-libretro-nx PR #664 “Fix macOS build and GLideN64 black screen”，Davey-Hughes，未合并）**：GLideN64 `BufferedDrawer` 无条件 `enableVertexAttribArray(rectAttrib::barycoords, true)`，但只在 `_glinfo.coverage` 为真时 `glVertexAttribPointer` 给它设指针（双源混合被禁后 coverage 恒 false）→ 每次矩形绘制（含最终拷贝到前端 framebuffer 的那次）带一个“已启用但无 buffer”的 attribute → **Apple core profile 驱动拒绝，GL_INVALID_OPERATION（正是我们定位到的 0x502）** → 黑屏。此前定位到的 FBO/常量等缺陷都是真问题但不是最后瓶颈。
- **修复**：把 `enableVertexAttribArray(rectAttrib::barycoords, true)` 挪进 `if (_glinfo.coverage) { ... }` 块内与指针设置一起（同 PR 的 hunk）。改 `cores-src/mupen64plus-libretro-nx/GLideN64/src/Graphics/OpenGLContext/opengl_BufferedDrawer.cpp`，`make -j8 platform=osx ARCH=arm64` 重编 `mupen64plus_next_libretro.dylib` → 复制到 `platforms/macos/`。
  - **重编的 dylib 必须 ad-hoc 签名**：`codesign -f -s - platforms/macos/mupen64plus_next_libretro.dylib`，否则 dyld 以 SIGKILL（Code Signature Invalid，崩溃栈在 dlopen/dyld）拒绝加载。
  - `prototype/scripts/build-cores.sh` 的 mupen 分支加入该 patch（python heredoc）并给所有复制出的 dylib 统一 `codesign -f -s -`，保证从源头重建不丢修复。
- **验证（headless，动物森林 z64）**：90 帧，前 87 帧全零 → 修后 frame 87-89 非零字节 1,185,000 / 1,228,800（≈96%）；导出帧为 iQue 开机 logo 画面（正常显示）。
- **另一处真实修复（本轮 headless 复现出的回归）**：新版 `unload_rom` 用 `make_current_guard` 时，保存的 previous 可能正是即将被释放的自家 context → guard Drop 恢复悬垂 context → unload 时 SEGV。改为 `unload_rom` 手动保存/恢复且跳过已释放的 context；`take_frontend_and_teardown` 当 previous == f.ctx 时恢复为 null（不恢复即将 release 的 context）。
- 测试：`cargo test --workspace` 103 通过 / 0 失败 / 30 忽略。

## v0.5.41 PCE-CD cue 校验修复（invalid ROM header，2026-12-23）

- **实机**：PCE 库点开报 `invalid ROM header`。排查：PCE 档案校验器是 `valid_weak_rom`（要求 ≥4096 字节且非归档）；PCE-CD 的 `.cue` 只有 1-2KB（实测 Ys IV 的 cue 1365 字节）→ 被拒。（PCE 改为识别 cue 后暴露：此前这类 cue 兜底归 PS1 走的是 valid_psx_rom 的 cue 分支。）
- **修复**：新增 `valid_pce_rom`：≥4KB 的 HuCard ROM 通过，或 ASCII cue 文本（首 64 字节含 `FILE`/`TRACK`，同 valid_psx_rom 的 cue 判定）通过；归档/小垃圾仍拒绝。`pce` 档案 validator 改用它。
- **headless 验证**：mednafen_pce 核心 `load_rom(Ys IV ... .cue, 1365 字节)` → `Ok(())`；BIOS `.pce`（262144 字节）此前即可加载（库内也会显示 [BIOS]/syscard 条目——属用户目录里的 BIOS 文件被扫描为 PCE 条目，非本次报错源）。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 103 通过 / 0 失败 / 30 忽略（+1 PCE 校验测试）。

## v0.5.40 GameCube 出画面；保存退出后空白屏修复（CGL current context 守卫，2026-12-23）

- **实机确认（用户截图 + 本地 CUA 复现）**：GameCube《塞尔达传说：风之杖》经 GL 前端（Dolphin OGL 后端）正常出画面。Dolphin 警告缺 ARB_buffer_storage 等扩展（性能降级、shader 警告），但画面正常。
- **问题：保存退出后界面空白（进程未崩溃）**。诊断：timer 持续运行、page/busy/library 状态全部正常（page="home" busy=false library_games=758）、按键仍能改变页面（Q → favorites），但窗口整屏空白 → 渲染层问题。
- **根因**：Slint 在 macOS 上默认用 **femtovg（OpenGL）** 渲染 UI，主线程有自己的 current GL context；我们为实现 N64 存档在 UI 线程调用 `gl_frontend::make_current()`，把线程的 current context 换成了 headless CGL context → Slint 的渲染上下文被顶掉 → 整屏空白。
- **修复**：`gl_frontend::make_current_guard()` — 记录调用前的 `CGLGetCurrentContext()`，设我们的 context 为 current，Drop 时恢复原 context。应用于 `restart` / `serialize_state` / `unserialize_state` / `run_frame` / `unload_rom`；`take_frontend_and_teardown` 也改为先保存 previous，glDelete 后恢复 previous 再 release（不再无条件 `CGLSetCurrentContext(null)`）。
- **验证**：CUA 复现 GC（风之杖）→ Esc 暂停 → 自动存档并退出 → 回到首页正常渲染（显示“已自动存档”、最近游玩 GC）；`cargo test --workspace` 102 通过 / 0 失败 / 30 忽略。
- 遗留：N64 仍黑屏（glUseProgram → INVALID_OPERATION，shader program 无效，见 v0.5.37）；3DS 前置拦截（GLSL430）。

## v0.5.39 实机多平台回归：PS1 恢复，3DS 恢复前置拦截（2026-12-23）

- **用户实机日志确认已恢复**：PS1 生化危机3.zip（UI 路径经 Runtime::load_prepared 解包 → PCSX）正常启动运行（`Paused Some("ps1-91f3...")`，多轮音频帧 69989/110733/828734）；NES/NDS/GBA/SNES/PCE/街机（FBNeo）/PSP（软件模式）全部正常。N64 仍能加载运行但黑屏（见 v0.5.37）。
- **3DS 崩溃防呆**：Citra libretro 在 GL 4.1 context 下仍硬编码 `#version 430 core`（GLSL 430 需 OpenGL 4.3，macOS 上限 4.1）→ 断言失败 `assert() abort`（SIGTRAP 133，进程整体崩）。已在 `load_platform_core` 前置拦截并给出明确提示（"Citra 核心的 shader 需要 OpenGL 4.3，macOS 仅支持 OpenGL 4.1"），不再允许点击即崩。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 102 通过 / 0 失败 / 30 忽略。

## v0.5.38 定时器重入保护（Dolphin 加载期间 RefCell already borrowed，2026-12-23）

- **实机**：GL 前端让此前不可加载的 GameCube（Dolphin，`Using GFX backend: OGL`）进入慢加载。加载在 UI 完成回调里 `runtime.borrow_mut().load_prepared(...)` 同步执行并**持续持有 RefCell 借用**（Dolphin 启动约秒级，期间持续输出 core 日志）；16ms 显示定时器重入并 `runtime.borrow_mut()` → `panic: RefCell already borrowed`（main.rs:1059）→ 二次 panic abort（exit 134）。
- **修复**：定时器回调入口加 `if runtime.try_borrow().is_err() { return; }`——另一个 UI 回调持有 Runtime 借用时跳过本轮 tick，16ms 后下一轮继续。与 UiIo::new 已有的 complete_io try_borrow 重试机制同一思路。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 102 通过 / 0 失败 / 30 忽略。实机由用户复测 GC 启动。

## v0.5.37 存档崩溃修复（co_switch 线程 GL context）与黑屏问题定位（2026-12-23）

- **实机复现 + lldb 抓栈**（CUA 自动按键驱动真实 app，lldb `-k bt`）：
  - **存档/读档崩溃（已修）**：N64 暂停后保存到槽位 → SEGV，栈在 `_platform_memmove` ← GLideN64 `BufferedDrawer::_updateTrianglesBuffers` ← … ← `retro_run`（主线程）。根因：mupen64plus-next 的 `retro_serialize/unserialize` 用 co_switch 在**调用线程**（UI 线程）上执行模拟循环迭代并触发 GL 绘制，而 CGL context 的 current 是线程局部的（加载在 ui_io 线程、run 在 sim 线程）→ 无 current context 时 GL 调用失败崩溃。修复：`LibretroCore::serialize_state/unserialize_state/restart` 在 GL 前端启用时先 `gl_frontend::make_current()`。CUA 实测：N64 存档×2 / 读档 全部成功，app 不再崩溃。
  - **PS1 zip 走 UI 路径仍失败（已修）**：zip 解包此前只在 `LibretroCore::load_rom`，UI 走 `Runtime::load_prepared`；已把解包下沉到 `Runtime::load_prepared`（覆盖 load_rom 与 UI 两条路径）。
  - **N64 黑屏（调查中，未解决）**：加载/运行正常（headless 300/300 帧，640×480）但读出像素全零。逐层排除并已修的真实缺陷：
    1. `GL_TEXTURE_MAG_FILTER` 常量笔误 0x2600 → 0x2800（0x2600 是 GL_NEAREST）。
    2. `GL_DEPTH24_STENCIL8` 常量笔误 0x88F4 → 0x88F0 → 之前 renderbufferStorage INVALID_ENUM → FBO INCOMPLETE_ATTACHMENT(0x8cd6)；修复后 FBO complete(0x8cd5)，可写（手动 glClear 红色可读出）。
    3. CGL headless context 无 drawable，核心（GLideN64）绑定 framebuffer 0 不可渲染 → `get_proc_address` 拦截 `glBindFramebuffer` 把 0 重定向到前端 FBO；回读前按核心实际几何（640×480，而非 av_info 的 320×240）重建 FBO。
    4. 仍黑屏：诊断包装显示核心帧内有 `glUseProgram` → GL_INVALID_OPERATION(0x502)（shader program 无效，疑似 GLSL 编译/链接失败；GL_VERSION 4.1 Metal / GLSL 4.10，理论支持 #version 410 core）。存在未决：GLideN64 在 macOS CGL core 4.1 下的 shader program 创建失败原因待查（可能 GL 状态/扩展/VAO 相关）。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 102 通过 / 0 失败 / 30 忽略。实机：存档/读档崩溃已修；N64 仍黑屏；PS1 zip UI 路径待重测。

## v0.5.36 PS1 整盘 zip 支持与 3DS GLSL 限制确认（2026-12-23）

- **PS1 实机问题定位**：`/Volumes/bit2t/oldgame/ps1/生化危机3.zip`（zip 内 .cue MODE2/2352 + .bin）被 `.zip→arcade` 规则误分类为 arcade 入库。修复：
  - `profile_for_path` 增加 zip 中央目录文件名嗅探（`.cue/.chd/.ccd/.toc/.m3u` 条目 → ps1；普通 arcade zip 不受影响），带最小 zip 结构单测。
  - `LibretroCore::load_rom`：含 .cue 的 zip 解包到 `<temp>/retrobox-zip-disc/<stem>-<size>/` 缓存目录，以解出的 .cue 作为实际路径交核心（PCSX-ReARMed 不能直接读 zip 内光盘内容，实测 `invalid CD image`）；zip 跳过字节头校验（PK 魔数非 ROM 头，平台识别层已确认）。
  - 用户库中生化危机3条目（arcade→ps1）修正。
- **PS1 实测（headless probe，pcsx_rearmed + 生化危机3.zip）**：解包 → `Loaded CD Image: ...cue[+cue] (722035776 bytes)` → `load_rom OK` → 出帧（640×480）→ unload OK。
- **3DS（Citra）**：Azahar libretro fork 同样固定 `#version 430 core`（desktop GL），macOS OpenGL 上限 4.1 → 不可用。属上游核心的 GL 版本要求，非前端可解；需支持 GL 3.3/4.1 的 fork 或补丁版构建（后续调研）。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 102 通过 / 0 失败 / 30 忽略（+1 zip 嗅探测试）；git 误入库的 Mupen64plus/ 运行产物已清理并 .gitignore。

## v0.5.35 GL 前端实机修复与 N64 headless 出帧（2026-12-23，补记）

> 注：v0.5.31–v0.5.35 的条目此前因脚本断言失败未写入，现补记汇总。

- **v0.5.31 3DS 定性**：libretro Citra 加载成功但 `Failed to set HW renderer`（OpenGL 系核心，前端仅 Vulkan）→ 前置明确提示。
- **v0.5.32 N64 定性**：mupen64plus-next 同为 GL 系核心，core 日志"libretro frontend doesn't have OpenGL support"→ 前置明确提示。
- **v0.5.33 OpenGL hw render 前端落地**：`retrobox-video::gl_frontend`（CGL headless context + FBO + glReadPixels 回读）；`SET_HW_RENDER` 接受 OpenGL/GLES2/GLES3/OpenGL Core；`GET_PREFERRED_HW_RENDER` 按核心图形栈应答；`hw_render_requested` 语义修正（原硬编码限定 Vulkan）；NDS 保守保持软件渲染。
- **v0.5.34**：CGL core profile 失败降级 legacy（当时误判常量）、PCE-CD SuperCD cue 识别（首轨 AUDIO + "PC Engine CD-ROM SYSTEM" 特征，Ys IV 两条记录 ps1→pce 修正）、MoltenVK 单副本（loader 优先开发仓 platforms/macos 副本）。
- **v0.5.35 GL 三处缺陷修复**：
  1. `SET_HW_RENDER` 未把回填的 `get_proc_address`/`get_current_framebuffer` **就地写回核心结构体**（libretro 规范）→ glsm_state_setup 空指针 SEGV。已 write-back。
  2. GL core profile 常量笔误 `0x2000` → 正确 `0x3200`（kCGLOGLPVersion_3_2_Core）；本机可正常创建 Core 4.1 context。
  3. `read_pixels` 行翻转切片索引错误 → Rust panic。已修。
  另：`get_proc_address` 先 dlopen(OpenGL.framework) 句柄再 dlsym。
- **headless 实测（probe，mupen64plus-next + 动物森林 .z64）**：load_rom OK → GL 4.1 Core → **180/180 帧有效像素 640×480** → unload OK。
- **3DS（Citra）**：GL 4.1 context 创建成功，但 Citra shader 要求 **GLSL 430（GL 4.3）**，macOS OpenGL 上限 4.1 → 断言中止。需支持 GL 3.3/4.1 的 Citra/Azahar libretro 构建。
- **PS1 实机发现**：`/Volumes/bit2t/oldgame/ps1/生化危机3.zip`（zip 内 .cue+.bin）被 `.zip→arcade` 规则误分类为 arcade（`arcade-91f3...`）入库——非 PS1 核心问题，待 zip 内容嗅探识别。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 101 通过 / 0 失败 / 30 忽略。

## v0.5.30 PSP Vulkan readback 队列隔离（用户实测修复，2026-12-23）

- **用户实测裁决**：PSP 软件渲染稳定但性能不可玩（用户原话"太卡了无法玩"），必须走 Vulkan；三种配置（默认 None / 显式 Vulkan / 旧二进制）在 PPSSPP 渲染线程 `VulkanQueueRunner::RunSteps` 同栈 SEGV。
- **根因定位**：`retrobox-video::vulkan_frontend` 的帧回读在 UI tick 线程用 `dev.queue` 提交 `vkCmdCopyImageToBuffer`——而该队列正是交给 PPSSPP 的渲染队列，PPSSPP 内部渲染线程并发提交同一 VkQueue，违反 Vulkan 规范（create_device 仅创建 `queue_count: 1`），队列命令流竞争导致 steps 列表损坏。
- **修复**：`create_device` 检查队列族容量，族内 ≥2 条 queue 时创建第二条专供 readback（Apple M5 族 0 满足）；仅一条 queue 的设备退化为共用并提示（保持旧行为）。readback 提交前 `queue_wait_idle` 主队列，同步核心渲染完成，消除 image 状态竞争窗口。协商回调构造点（核心自建设备/队列时）退化为共用并提示。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 99 通过 / 0 失败 / 30 忽略；修复后以 `RETROBOX_PSP_BACKEND=vulkan` 启动由用户实测战神（结果待用户确认后回写本条）。
- **实机结果补充（用户裁决）**：PSP 软件渲染稳定但性能不可玩；Vulkan 路径在三种配置 + 两份独立构建（本地 hrydgard master 1ddfe7da、libretro CI 161d8cfd）上全部同栈 SEGV。队列隔离修复未消除崩溃——崩溃发生在 PPSSPP 初始化序列（readback 尚未参与），排除前端队列因素。
- **上游定性**：崩溃栈与 PPSSPP issue #21055（hrydgard 维护的上游崩溃汇总，milestone 2.0）收录的 `VulkanQueueRunner::RunSteps` SEGV 完全一致，同 issue 中相关崩溃集中在战神系列重度使用的 framebuffer copy 路径，作者自述 "keeps coming back, I can't figure it out" 并承认需要补越界检查——**PPSSPP 上游已知未修复缺陷**，前端无法修复。构建源为 hrydgard master 滚动版（12-21 合并），v0.5.6 验收时用的是更早的 dylib。
- **PPSSPP assets 修正**（附带发现）：用户数据目录中 assets 被装在 `PPSSPP/assets/` 子目录而核心在 `PPSSPP/` 根查找，已上移——compat.ini / ppge_atlas.zim 现可读取，PPGe 字体初始化成功。
- **当前可用性**：PSP 默认软件渲染（稳定，性能上限低）；Vulkan 为实验路径，战神等 framebuffer copy 密集游戏会触发上游缺陷，等 PPSSPP 2.0 里程碑修复后更新 dylib 即可恢复（无需改前端代码）。

## v0.5.29 PSP 默认软件渲染的前端准入落实（实机回归修复，2026-12-23）

- **现象**：实机启动 PSP《战神：斯巴达之魂》（PPSSPP + Vulkan 后端）在渲染管线建立期 SEGV，栈为 PPSSPP 核心自身渲染线程 `VulkanQueueRunner::RunSteps`（空指针解引用）。**对照实验**：用重构前基线二进制（22:27 构建，v0.5.14 代码）跑同一游戏以完全相同的栈崩溃——**与 workspace 重构无关**，为 PPSSPP+MoltenVK 的既有缺陷。另查明重构前 22:25 亦有 Dolphin `VertexManagerBase::Flush` SEGV（同类 GPU 后端核心崩溃）。
- **根因**：v0.5.12 把 PSP 默认改为软件渲染的意图只在核心变量 seed 层落实（`ppsspp_rendering_mode=None`），但前端仍无条件应答 `GET_PREFERRED_HW_RENDER=Vulkan`，PPSSPP 见声明即请求 SET_HW_RENDER 硬件渲染——"默认软件"从未实际生效。
- **修复**（前端准入开关 `HW_RENDER_ALLOWED`）：每次 load 重置为放行；PSP seed 时按渲染模式收紧——默认（含 `auto`）不声明 preferred hw render（写 0 + false）并拒绝 SET_HW_RENDER 请求，PPSSPP 按 libretro 规范回退软件渲染；显式 `RETROBOX_PSP_BACKEND=vulkan` 时完全放行（实验路径，已知崩溃风险保留）。NDS 子进程等其余平台不受影响（默认放行）。
- **崩洞留档**：PPSSPP Vulkan 在 MoltenVK 上的 SEGV 属核心/驱动层问题，作为实验路径的已知风险记录在案；上游修复前 PSP 建议使用默认软件模式。
- 验证：`cargo test --workspace` 99 通过 / 0 失败 / 30 忽略（+1 为 `psp_software_default_denies_hw_render_and_explicit_vulkan_allows`：默认拒绝 preferred/SET_HW_RENDER、显式 vulkan 放行、非 PSP 平台不受影响三项断言）；修复后应用重启由用户实测 PSP 软件渲染路径。

## v0.5.28 retrobox-app 组合根接管服务装配；main.rs 拆出 view_model（阶段 D，2026-12-22）

- **retrobox-app 从占位 crate 变为真实组合根**：新增 `app_context.rs`，`AppContext::assemble()` 收编 main() 的服务装配段（数据目录、BIOS 目录解析与播种、libretro 系统目录、凭据存储、同步引擎、游戏库、元数据队列初始入队、运行时构造），代码逐行保留；`default_data_dir`/`load_platform_core`/`seed_bundled_bios` 平台胶水随迁（开发目录锚点改为 crate 自身 `../platforms/macos`，与 prototype 侧锚点等价解析）；`load_platform_core` 导出供运行时重建路径与 ui_tests 使用；`bios_config`（BIOS 目录选择持久化文件）纳入上下文供选择回调回写。
- **main.rs 拆出 `view_model.rs`**（102 行）：`show_load_error`/`launch_error_text`/`status_name`/`display_game_title`/`recent_save_counts`/`GRID_WINDOW_ROWS`/`grid_window_start`（含边界单测）/`now_hhmm`/`now_unix` 纯 helpers，经 `use view_model::*;` 保持根作用域可见，graphics/ui_io 的 `use super::*` 解析不变。main.rs 1450→1312 行；回调装配（bindings.rs）与库渲染 helpers 的进一步拆分留待后续增量。
- 依赖方向达成：retrobox-app 依赖 domain/library/sync/platform/emulator（ARC-001 sketch 的 app→全部服务边），prototype 应用入口经 `AppContext::assemble()` 取用服务，不再自带装配细节。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 96 通过 / 0 失败 / 30 忽略，与上一提交一致（网格窗口单测随 view_model 留在主测试二进制）。

## v0.5.27 Slint 结构拆分：theme/models/components 目录化（阶段 D 第二步，2026-12-22）

- `components.slint`（259 行）按计划布局拆为 `ui/theme.slint`（Design Tokens global）+ `ui/components/` 八个单组件文件（icon/key_cap/pill_button/cover_fallback/game_card/header_pill/settings_card/settings_row）；组件互依赖以文件导入显式化（game_card→cover_fallback、settings_row→pill_button），其余仅依赖 Theme。
- app.slint（1345 行）的数据模型 5 个 struct（LibraryGame/LibraryGameRow/PlatformChip/PlatformCard/BiosFileInfo）抽至 `ui/models.slint`，导入行更新为逐文件导入；生成类型名不变，Rust 绑定零改动。
- **页面拆分（pages/home|library|game_detail|playing|settings + overlays）暂缓并记录约束**：AppWindow 根部的焦点引擎直接持有页面内部元素句柄（`search-box.focus()`、`grid-focus-row`、`follow-grid` 操作页面内滚动状态），跨文件抽取需把焦点引擎改为经属性/公共函数与页面通信，并逐区复核手柄/键盘焦点导航——必须配合实机交互回归进行，不宜在无交互验证环境下盲改（ui_tests 覆盖导航回归但非全焦点路径）。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 96 通过 / 0 失败 / 30 忽略，与上一提交一致（UI 交互测试完整实例化拆分后的 AppWindow 并执行导航，验证组件化无损）。

## v0.5.26 graphics 拆分：显示管线核心迁 retrobox-video，UI 胶水实现留应用层（阶段 D，2026-12-22）

- 按依赖边界切分原 `prototype/src/graphics.rs`（480 行）：
  - **retrobox-video::graphics**（UI 无关核心，代码逐行保留）：`Options`/`Profiles`（画面配置模型与分层优先级）、`viewport`（几何视口）、`Job`/`Output`（滤镜任务）、`test_card`、`gpu`（wgpu compute + CPU 同式回退 worker，`display.wgsl` 随迁）；新增 `spawn_worker()`/`cpu_render()` 库 API。可见性提升为库 API，逻辑零改动；3 个配置/几何测试 + 5 个滤镜测试随迁。
  - **prototype/src/graphics.rs**（465→约 240 行 UI 胶水）：`Display`/`bind`（面板回调）、每 tick `update`（属性写入 + 队列出队，UI 线程纪律不变）、`image_from_rgba`。`Display::new` 改用 `graphics::spawn_worker()`。
- prototype 移除 wgpu/pollster 依赖（计算核心已随迁）；serde/serde_json 保留（配置读写仍在 bind）。
- 依赖方向达成：video crate（ash/serde/wgpu/pollster）不依赖 Slint；应用层只消费管线 API 并做 Slint 呈现。`VideoSurface` 的完整管线接线（替代 show() 直发路径）待后续增量，本提交先完成结构迁移。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 96 通过 / 0 失败 / 30 忽略，总数不变——8 个管线测试（7 通过 + 1 忽略）从主二进制**纯迁移**到 retrobox-video（bin 15/2→8/1，video 12/1→20/2），无去重项；ui_tests 的 render_for_test 验收路径（经 cpu_render）全部通过。

## v0.5.25 ARC-002/003 稳定接口落地：emulator 移除 slint/rfd 过渡依赖（2026-12-22）

- 按 ARC-003 交付三端口定义（均不依赖 Slint 具体类型）：
  - `retrobox-video::surface`：`VideoFrame`（RGBA8 呈现帧）、`VideoError`、`trait VideoSurface::submit_frame`；类型在 crate 根重导出。
  - `retrobox-domain::input`：`InputSnapshot`/`TouchPoint` + `trait InputBackend::poll`（计划领域层 sketch 的 input.rs）。
  - `retrobox-platform::audio`：`AudioError` + `trait AudioSink::push_samples`。
- `Runtime` 新增 `tick_frame() -> Result<Option<retrobox_video::VideoFrame>, String>`（与既有 `tick_raw` 裸元组并存；全限定类型名避免与 `libretro::VideoFrame` 原始核心帧混淆）；删除无调用方的 slint 版 `tick()`。
- `image_from_rgba`（RGBA→Slint 图像）迁至应用层 `prototype/src/graphics.rs`；`choose_rom`（rfd 对话框）迁至 `prototype/src/main.rs`——文件选择是应用交互关切，不属于运行时。
- **retrobox-emulator 移除 slint/rfd 过渡依赖**（v0.5.21 记录的两项过渡清零）；runtime_smoke/vulkan 验收测试的 4 处 `rt.tick()` 调用点改 `tick_frame()`。
- `InputBackend` 暂由运行时的 `InputPoller` 保留具体实现（其触摸状态由 `tick_raw` 单独消费，trait 化会改变消费顺序），接线随平台适配层拆分统一处理；`VideoSurface` 的管线侧实现随 graphics 解耦（下一提交）落地。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 96 通过 / 0 失败 / 30 忽略，与上一提交逐目标一致。

## v0.5.24 平台资源目录分离：prototype/macos、android → platforms/（阶段 E 完成，2026-12-22）

- `prototype/macos/`（打包资源 + 开源 freebios + 20 个本地构建 dylib）与 `prototype/android/`（自包含 gradle Keystore 桥工程）git mv 至 `platforms/`；dylib 继续由全局 `*.dylib` 规则排除，freebios 随 git mv 保持入库。
- 代码锚点同步（4 处）：prototype shim `resolve_core_path` 与 main.rs freebios 播种改指 `CARGO_MANIFEST_DIR/../platforms/macos`；retrobox-emulator core_process 改指 `../../platforms/macos`；`retrobox_domain::platform` 文档注释保留历史来源说明。
- 脚本修复：`build-cores.sh` 产物目录改 `platforms/macos`；`build-macos.sh` 除目录引用外，**顺带修复 workspace 迁移遗漏**——target 已移至仓库根，脚本改用 `$WORKSPACE/target/release/...`（此前该脚本在 workspace 下会找不到二进制）。
- 文档同步：AGENTS.md（freebios 入库边界 + 文档对应表）、CORES.md、根 README、vulkan-moltenvk 计划的路径引用；测试注释与断言文案同步。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 96 通过 / 0 失败 / 30 忽略，与上一提交逐目标一致；`core_resolution_prefers_env_over_bundled` 单测在新锚点下确认 dylib 可解析。打包脚本改动以静态审查为准（完整 .app 打包验证待 release 构建时执行）。

## v0.5.23 集成测试按能力归档（阶段 E 第一步，2026-12-22）

- `prototype/tests/` 平铺 10 个集成测试按能力归入子目录：`library/catalog.rs`、`emulator/{nes,nds,multicore,smoke,vulkan,launch_probe}.rs`、`platform/{macos_keychain,android_credentials}.rs`、`ui/app_context.rs`（git mv 保留历史）。
- 子目录测试目标在 Cargo.toml 以 `[[test]]` 显式声明，**目标名与迁移前完全一致**（library_catalog/nes_runtime/...），`--test` 过滤与 CI 调用不受影响；`#[path]` 内联相对路径 `../src/` → `../../src/` 同步修正。
- 验证：`cargo test --workspace` 96 通过 / 0 失败 / 30 忽略，与上一提交逐目标完全一致（仅目录迁移，无测试内容变更）。

## v0.5.22 建立 retrobox-ui：Slint 定义与生成类型独立（阶段 D 第一步，2026-12-22）

- 新增 `crates/retrobox-ui`：`ui/app.slint`（1345 行，单 AppWindow）与 `ui/components.slint`（8 个共享组件）原样迁入，build.rs 仅做 slint-build 编译，`slint::include_modules!()` 在本 crate 生成 AppWindow/全局类型。
- prototype 的 `slint::include_modules!()` 改为 `use retrobox_ui::*;`，全部绑定代码、`ui_io.rs` 后台任务回投与 `graphics.rs` 留在应用层；prototype/build.rs 与 `build =` 声明移除（Slint 编译已迁出）。
- 依赖方向成立：retrobox-ui 不依赖任何业务 crate（仅 slint）；应用层依赖 UI 定义。UI 线程纪律未变：文件扫描/哈希/网络/图片解码仍在后台线程经 `upgrade_in_event_loop` 回投。
- 页面拆分（home/library/game_detail/playing/settings + overlays）与 Rust 侧 bindings/view_model 提取为后续增量（见"待完成"）。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 96 通过 / 0 失败 / 30 忽略，与上一提交完全一致（无测试迁移；bin 的 15 个 UI 交互测试在软件渲染器下实例化 retrobox_ui::AppWindow 全部通过，验证生成类型迁移无损）。

## v0.5.21 建立 retrobox-emulator：核心生命周期与 libretro 适配器（阶段 C 完成，2026-12-22）

- 新增 `crates/retrobox-emulator`：`libretro.rs`（ABI/加载/回调/帧格式/核心选项/日志）、`runtime.rs`（Runtime/音频/输入/帧输出，`core_process.rs` 作为其子模块随迁，NDS 独立进程协议不变）、`sim_thread.rs`（后台模拟线程 + 有界 frame queue）。依赖 retrobox-domain、retrobox-video、libloading、cpal、gilrs；**过渡依赖 slint**（runtime 帧输出直接构造 `slint::Image`/`Rgba8Pixel`，待 ARC-002/003 稳定接口落地后移除）与 **rfd**（choose_rom 文件对话框）。
- 发现并处理两处跨 crate 引用（均在计划依赖图允许的 emulator→video 边上）：libretro.rs 引用 `vulkan_context`（HW_RENDER 回调结构）与 `vulkan_frontend`（能力探测）各 15/8 处，改为 `retrobox_video::` 全路径。
- **日志垫片随迁**：`log_shim.c`（C 可变参数 retro_log_printf_t 垫片）与 build.rs 编译逻辑从 prototype 迁入本 crate；首次全量链接暴露 `_retrobox_log_shim` 未定义符号，垫片编译入 emulator 后经依赖链向 prototype 二进制传播；prototype/build.rs 只保留 Slint 编译。
- **resolve_core_path 参数化下沉**：纯路径逻辑迁至 `retrobox_domain::platform::resolve_core_path_in(profile, dev_core_dir)`（环境变量 → App Resources → 调用方开发目录）；prototype shim 以 `CARGO_MANIFEST_DIR/macos` 锚定（main/测试语义不变），emulator 的 core_process 以 `CARGO_MANIFEST_DIR/../../prototype/macos` 锚定（workspace 布局假设已在代码注释说明，打包运行走 Resources 分支不受影响）。
- prototype 侧 `runtime.rs`/`libretro.rs`/`sim_thread.rs` 改为 shim，7 个集成测试的 `#[path]` 引用不变；prototype 移除 libloading/cpal/gilrs 依赖。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 96 通过 / 0 失败 / 30 忽略。对账：18 个模拟器单元测试此前经 `#[path]` 在 8 个测试目标重复 114 份（3 目标 18 份 + 5 目标 12 份），现仅在 retrobox-emulator 运行一次（+18），唯一测试集合与 ignored 分布逐套件一致。阶段 C 完成：模拟器运行时与 Vulkan 管线均已独立成 crate；`graphics.rs`（wgpu compute，依赖 bin 作用域）按计划留待阶段 D。

## v0.5.20 建立 retrobox-video：Vulkan 画面管线（阶段 C，2026-12-22）

- 新增 `crates/retrobox-video`：`vulkan_context.rs`（libretro Vulkan ABI C 结构与协商）、`vulkan_frame.rs`（帧格式转换）、`vulkan_frontend.rs`（统一前端生命周期）、`vulkan_platform/`（loader 探测，macOS 子模块随迁）。四者代码逐行保留，仅依赖 ash；与 libretro/runtime 零交叉引用（libretro 字样仅存在于注释）。
- 与映射表的差异：`vulkan_platform/` 原计划迁 retrobox-platform，因与前端生命周期强耦合（LoaderError/LoadedLoader/TEST_LOCK 被 vulkan_frontend 直接使用），先留在 video crate 内聚，避免 video→platform 边外依赖；`TEST_LOCK` 由 `#[cfg(test)] pub(crate)` 改为无条件 pub（跨 crate shim 与单元测试共享同进程锁，语义不变）。
- prototype 侧 `vulkan_context.rs`/`vulkan_frame.rs`/`vulkan_frontend.rs`/`vulkan_platform/mod.rs` 改为 shim，7 个集成测试的 `#[path]` 引用方式不变；ash 移至 prototype 的 dev-dependencies（仅 vulkan_acceptance 直接断言 `ash::vk` 句柄）；孤儿文件 `vulkan_platform/macos.rs` 删除。
- graphics.rs（wgpu compute 滤镜）依赖 bin 作用域（`use super::*` + ui_io），按计划留在 prototype，待阶段 D UI 拆分时迁移；wgpu/pollster 依赖随之保留。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 192 通过 / 0 失败 / 30 忽略。对账：12 个 Vulkan 单元测试此前经 `#[path]` 在 8 个测试目标各重复运行（8×12=96），现仅在 retrobox-video 运行一次（+12），唯一测试集合不变，ignored 37→30 同理。另发现 retrobox-sync 的 `previous_generation_and_slots_are_independent` 偶发失败（纳秒时间戳临时目录撞名的既有测试隔离缺陷，与本次迁移无关，12 次单独运行复现 2 次），下一提交单独修复。

## v0.5.19 建立 retrobox-sync：同步引擎、加密与配对（阶段 B 完成，2026-12-22）

- 新增 `crates/retrobox-sync`：`sync.rs`（SyncEngine/冲突处理/WebDAV/本地 provider + 内嵌 webdav_tests 子模块）、`crypto.rs`（EnvelopeKey：argon2 派生 + chacha20poly1305）、`pairing.rs`（SPAKE2 配对码）。三者代码逐行保留，仅调整跨 crate 导入：pairing 改用 `retrobox_domain::credentials::CredentialStore` 端口，其密钥回环测试经 dev-dependency 使用 `retrobox_platform` 的真实 NativeCredentialStore，测试语义未改。
- 存档工件类型共享领域层 `retrobox_domain::save::SaveArtifact`（sync.rs 重导出保持调用方路径不变）；provider 的 sidecar 写入使用领域层 `metadata()`。
- prototype 侧 `sync.rs`/`pairing.rs` 改为同名 shim；`crypto.rs` 无外部引用，随迁删除（`mod crypto;` 移除）；`webdav_tests.rs` 作为 sync.rs 子模块随迁。prototype 移除 reqwest/md-5/argon2/chacha20poly1305/spake2 依赖。
- 至此阶段 B 完成：领域类型（domain）、游戏库/元数据（library）、存档模型（save 占位）、同步/加密/配对（sync）、平台凭据与 BIOS（platform）均已独立成 crate，prototype 保留模拟器、图形与 UI（阶段 C/D 拆分）。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 276 通过 / 0 失败 / 37 忽略，与上一提交完全一致（sync/crypto/pairing/webdav 的 11 通过 + 1 忽略单元测试从主二进制原样迁入 retrobox-sync，无重复运行项）。

## v0.5.18 建立 retrobox-platform：凭据、Android Keystore 与 BIOS 巡检（阶段 B，2026-12-22）

- 新增 `crates/retrobox-platform`：`credentials.rs`（NativeCredentialStore/EnvironmentCredentialStore/default_store，实现代码逐行保留）、`android/credentials.rs`（AndroidKeystoreStore，`#![cfg(target_os = "android")]` 保持）、`bios.rs`（BIOS 大小/SHA-256 巡检，无路径敏感宏，整体迁移）。keyring/jni 依赖随实现迁入该 crate。
- 与计划推荐顺序的差异：平台 crate 先于 sync crate 建立——pairing.rs 的密钥回环测试使用真实 NativeCredentialStore，需要 retrobox-sync 以 dev-dependency 引用平台实现，为不篡改测试语义而调整顺序。
- prototype 侧 `credentials.rs`/`android_credentials.rs`/`bios.rs` 改为同名 shim（pub use 重导出），`mod` 声明与 `tests/macos_keychain.rs` 的 `#[path]` 引用方式不变；prototype 移除 keyring（含 macOS apple-native feature）与 jni 依赖。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 276 通过 / 0 失败 / 37 忽略。相对上一提交 277：credentials 环境变量回退测试此前经 `#[path]` 在 macos_keychain 套件重复运行一份，现仅在 retrobox-platform 运行一次（凭据 1 + BIOS 1 共 2 个单元测试从主二进制迁入该 crate）；唯一测试集合不变，ignored 数量逐套件一致。

## v0.5.17 存档工件类型下沉领域层并建立 retrobox-save 占位（阶段 B，2026-12-22）

- 新增领域模块 `retrobox-domain::save`：`SaveArtifact`（含 sidecar 元数据格式与 SHA-256 完整性哈希）、`AUTO_SLOT` 常量、`hash_bytes`/`now_seconds` 辅助函数从 sync.rs/main.rs 迁入；`metadata()` 由私有改为 pub（本地/远端 provider 跨 crate 写 sidecar 所需）。domain 新增 sha2 依赖（纯 Rust 哈希库，不违反领域层边界）。
- `retrobox-save` crate 建立占位（依赖锚定 save→domain）：工件类型当前在领域层，本地/远端存储仍在同步 provider；槽位管理、SRAM 电池存档（retro_get_memory）与迁移逻辑待模拟器运行时拆分（阶段 C）后落位 manager/slots/battery/migration。
- `sync.rs` 通过 `pub use retrobox_domain::save::SaveArtifact` 重导出，`main.rs`/`ui_io.rs` 的 `sync::SaveArtifact` 引用路径不变；`main.rs` 的本地 `AUTO_SLOT` 常量改为领域层导入。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 277 通过 / 0 失败 / 37 忽略（相对上一提交 +1 为新增的工件元数据格式守护测试；既有测试数量与分布不变）。

## v0.5.16 拆分游戏库与元数据服务（阶段 B，2026-12-22）

- 新增 `crates/retrobox-library`：`library.rs` 原样迁入 `catalog.rs`（GameEntry/GameLibrary/TSV 目录与扫描哈希）、`metadata.rs` 原样迁入 `metadata.rs`（在线元数据队列 + No-Intro/MAME 自动封面）。依赖收敛为 retrobox-domain、sha2、md-5、rand、reqwest、serde/serde_json；`metadata.rs` 中的 "image" 只是 JSON 字段名，未引入 image crate。
- `CredentialStore` trait 下沉为领域端口 `retrobox-domain::credentials`；`migrate_from_environment` 从 NativeCredentialStore 固有方法改为 trait 提供方法（逻辑逐行保留）。Keychain/环境变量实现与 `default_store()` 仍留在 prototype（后续迁 retrobox-platform）。
- `MetadataClient::from_env` / `MetadataQueue::from_env` 新增 `&dyn CredentialStore` 注入参数，`main.rs` 组装处传 `&default_store()`——retrobox-library 不再依赖具体凭据实现，符合依赖边界（library→domain）。
- `catalog::hash_bytes` 从 pub(crate) 改为 pub（prototype/ui_io 校验文件内容时复用）。
- `prototype/src/library.rs`、`prototype/src/metadata.rs` 改为同名 shim（pub use 重导出），`mod` 声明与 `tests/library_catalog.rs` 的 `#[path]` 引用方式不变。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 276 通过 / 0 失败 / 37 忽略。相对上一提交 279：library.rs 的 3 个内部单元测试此前经 `#[path]` 在 library_catalog 集成套件重复运行一份，现仅在 retrobox-library 运行一次（16 个 library+metadata 单元测试从主二进制迁入该 crate）；唯一测试集合不变，ignored 数量逐套件一致。backlog 无本次完成任务（结构性重构，不新增能力），故 md/csv 无改动。

## v0.5.15 建立 Cargo workspace 与领域 crate（ARC-001，2026-12-22）

- 仓库根目录建立 Cargo workspace（`resolver = "2"`），`prototype` 保留为现有可运行 package；`[profile.dev]` 优化配置从 `prototype/Cargo.toml` 上收至 workspace 根，行为不变。
- 新增零依赖领域 crate `crates/retrobox-domain`：`prototype/src/platforms.rs` 的平台档案表与纯函数（`PROFILES`、扩展名识别、ROM 头校验、光盘轨道嗅探）原样迁入 `retrobox-domain::platform`。
- `prototype/src/platforms.rs` 改为同名 shim 模块（`pub use retrobox_domain::platform::*;`）：`main.rs` 的 `mod platforms;` 与 8 个集成测试的 `#[path = "../src/platforms.rs"]` 引用方式不变，调用方零改动。
- `resolve_core_path` 因依赖 `env!("CARGO_MANIFEST_DIR")` 定位开发仓 `prototype/macos/` 核心目录（迁到其他 crate 会改变路径语义），属平台基础设施，保留在 prototype，后续随平台适配层迁往 `retrobox-platform`。
- 新增 `crates/retrobox-app` 组合根占位 crate（依赖方向锚定 app→domain）；应用入口 `main.rs` 在后续阶段（ARC-004 及之后）迁入。
- `prototype/Cargo.lock` 由 workspace 根 `Cargo.lock` 取代；`.gitignore` 增加根级 `/target/`（workspace 构建目录移至仓库根）。
- 验证：`cargo check --workspace --all-targets` 0 错误；`cargo test --workspace` 0 失败、279 通过、37 忽略。改造前基线为 351 通过 / 37 忽略：platforms.rs 的 9 个纯函数测试此前经 `#[path]` 内联在 9 个测试目标（主二进制 + 8 个集成套件）各重复运行一份（9×9=81），现在只在 `retrobox-domain` 运行一次（+9），核心路径解析测试仍留在 prototype 单元测试；去重后唯一测试集合不变，ignored 数量逐套件一致。

## v0.5.14 大型 NGC 引导扫描移出 UI 线程

- 修复环境变量自动启动 GameCube 时，UI 主线程同步执行 1.4GB ISO 的 SHA-256 扫描，导致 macOS 在 `GameLibrary::scan_and_upsert -> sha256::compress256` 崩溃的问题。
- 启动后的游戏库登记和最近游玩状态改由 `UiIo` 后台任务完成，避免大型镜像阻塞或压垮 UI 线程。
- 实测使用《塞尔达传说：风之杖》真实 ISO 和 Dolphin 核心，修复版启动 30 秒进程保持存活，完成 Dolphin 引导与 Vulkan 初始化，没有新增崩溃报告。
- 验证：`cargo test` 主测试二进制 83 通过、0 失败、4 忽略，各集成测试套件均无失败。

## v0.5.13 异步启动回调借用冲突修复

- 修复游戏启动完成回调与 16ms 运行定时器重入时触发 `panic_already_borrowed`，导致 macOS 主线程 `abort()` 闪退的问题。
- `UiIo` 检测到 `Runtime` 正在使用时保留完成消息，并延迟重试，不再让 Slint 主线程因为 `RefCell` 借用冲突退出。
- 验证：`cargo test` 全部通过，主测试二进制 83 通过、0 失败、4 忽略，各集成测试套件通过。

## v0.5.12 PSP Vulkan 卡死回退

- 修复 PPSSPP 使用自定义 `ppsspp_backend` 名称导致实际 `ppsspp_rendering_mode` 未生效的问题。
- PSP 默认使用软件渲染，避免 Vulkan presentation 阻塞 `retro_run`；只有显式设置
  `RETROBOX_PSP_BACKEND=vulkan` 时才启用 Vulkan。
- 新增回归断言覆盖默认软件模式和显式 Vulkan 模式。

## v0.5.11 新增平台：GameCube（Dolphin libretro）

- 核心 `dolphin_libretro.dylib`（`libretro/dolphin`，`dolphin-emu` 2609.0.200+e322f66d9c，arm64）从
  libretro buildbot（nightly/apple/osx/arm64）取得，放入 `prototype/macos/`（不入库）；`need_fullpath=true`。
- `platforms.rs` 新增 `gc` 档案（合计 23 个）：display `GC`，扩展名 `iso/gcm/rvz/ciso/wia/gcz/wbfs/tgc/dol`，
  默认核心 `dolphin_libretro.dylib`，环境变量 `RETROBOX_GC_CORE` / `RETROBOX_GC_ROM`，采样率回退 48000，
  fps 55–62，不需要 BIOS。新增 `valid_gamecube_rom`（0x1C 魔数 `0xC2339F3D`，其余 GC 格式弱校验）。
- **`.iso` 与 PSP 共用**：`profile_for_path` 先读盘头 0x1C 的 GameCube 魔数（同 Dolphin `GAMECUBE_DISC_MAGIC`）→ 命中归
  `gc`，否则回退原 PSP 归属；`sniff_disc_platform` 的 m3u 递归与 gc 专有格式也走 gc。Dolphin 也支持 Wii
  （0x18 魔数 `0x5D1C9EA3`），这里只注册 GameCube，Wii 盘不会误判成 gc。
- 重新扫描时按 ROM 路径迁移旧平台条目，保留标题、收藏、封面和最近游玩状态，避免此前误判为 PSP 的 GameCube ISO 在库中留下重复记录。
- **内部分辨率**：`dolphin_efb_scale`（原生 640×528 的整数倍）取 1–8 档（与界面 internal 上限 8 对齐）。
- 脚本：`build-cores.sh` 增加 `dolphin` 配方（cmake `-DLIBRETRO=ON`）；`build-macos.sh` 打包清单加 `GC:dolphin_libretro.dylib`。
- 文档：CORES.md（核心矩阵 + v0.5.9 说明）、THIRD_PARTY.md（Dolphin GPL-2.0-or-later）、README、plan §7。
- 测试：`gamecube_extensions_and_iso_disambiguation`、内部倍率断言、`rescanning_same_path_migrates_changed_platform_id`；`new_platform_cores_load_and_match_profile_extensions`
  （ignored）实测 `gc` 核心可 `LibretroCore::load`（`dolphin-emu@2609.0.200+e322f66d9c`）。默认 `cargo test` 结果见提交正文。
- 未验收：本机无 GameCube ROM，未做真机出帧/音频/存档；`.iso` 的 GC 魔数消歧只有单元测试（合成头部）。

## v0.5.10 游戏库平台筛选条收纳布局（已被 v0.5.56 取代）

- 平台筛选条改为当前选中平台显示完整名称，其余平台以小尺寸标签向上斜向叠放，平台数量增加时不再把标签压缩成一行难以识别的文字。
- `HeaderPill` 增加紧凑显示状态，短标签使用省略号保护文本，键盘和手柄焦点仍沿用原平台索引与点击行为。
- 验证：`cargo test --bin retrobox-prototype`，81 通过、0 失败、4 忽略。

## v0.5.9 代码审计与共享光盘识别修复

- 修复共享光盘扩展名在无法嗅探时按档案顺序误判为 PC-FX 的问题，统一回退 PS1。
- 修复 CloneCD `.ccd` 解析把轨道文件名转成小写的问题，支持 macOS 大小写敏感路径。
- 新增未识别光盘回退和大小写敏感 `.ccd` 回归测试。
- 本次 `cargo test` 全部通过，主测试二进制为 81 通过、0 失败、4 忽略。

## v0.5.8 新增 11 个平台：SMS/GG、Atari 2600、WonderSwan、NGP、PC-FX、Sega CD、32X、Saturn、Dreamcast、N64

- `platforms.rs` 新增 11 个 `PlatformProfile`（合计 22 个）：`sms`、`gg`、`atari2600`（stella2014）、
  `wonderswan`（beetle-wswan）、`ngp`（beetle-ngp）、`pcfx`（beetle-pcfx，需 pcfx.rom）、
  `segacd`（genesis_plus_gx，需 CD BIOS）、`32x`（picodrive）、`saturn`（beetle-saturn，需 BIOS）、
  `dreamcast`（parallel-dc，需 BIOS）、`n64`（mupen64plus-next）。SMS/GG 复用 genesis_plus_gx。
- **共享光盘扩展名消歧**：`.cue/.chd/.ccd/.toc/.m3u` 被 ps1/saturn/pcfx/segacd/dreamcast 共同认领，
  `profile_for_path` 先读盘内数据轨前 4 KiB 的魔数：`SEGADISCSYSTEM`→segacd、`SEGA SEGASATURN`→saturn、
  `SEGA SEGAKATANA`→dreamcast、`PLAYSTATION`→ps1，无匹配回退 ps1（`.chd` 仍归 PS1，无廉价魔数）。
  新增校验器 `valid_disc_rom`、`valid_n64_rom`（字节序魔数）、`valid_dreamcast_rom`；SUPPORTED_EXTENSIONS 增 22 个扩展名。
- **内部分辨率**：N64 用 `mupen64plus-43screensize`（1×–8×：320x240…2560x1920）；
  Dreamcast 用 `reicast_internal_resolution`（1x/2x/4x/8x）。其余新平台核心（SMS/GG/2600/WS/NGP/PC-FX/
  SegaCD/32X/Saturn）未提供内部倍率选项，`internal_resolution_capability` 返回 None（界面「核心未提供」）。
- **构建**：从 GitHub 源码编出 8 个 macOS arm64 核心 dylib 放 `prototype/macos/`（不入库）：
  mednafen_wswan/ngp/pcfx/saturn、stella2014、mupen64plus_next、parallel_dc、picodrive。
  踩坑记录已写入 `scripts/build-cores.sh`：mupen64plus-next 需修补 libpng `fp.h` 与 zlib K&R/fdopen；
  parallel-dc 的 Makefile 用小写 `arch=arm`（Apple silicon）；picodrive 需 submodule（libpicofe 等）。
  构建产物全部 `file` 确认 arm64；`new_platform_cores_load_and_match_profile_extensions`（ignored）实测 11 个平台核心均能 `LibretroCore::load` 成功。
- 文档：`CORES.md`（核心矩阵 + v0.5.8 说明）、`macos/THIRD_PARTY.md`（新核心许可证）、README、plan §7 差距表。
- 默认 `cargo test` 331 通过、0 失败、37 忽略。**未验收**：无新平台的真实 ROM（本机无 SMS/GG/2600/WS/NGP/PC-FX/SegaCD/32X/Saturn/DC/N64 ROM），
  未做真机出帧/存档/音频；共享扩展名嗅探只覆盖 cue/m3u/ccd/toc。

## v0.5.7 GPU 优先与核心内部倍率

- `prototype/src/graphics/gpu.rs` 保持 GPU compute 优先，初始化或处理失败时自动切换 CPU 同式回退，UI 线程只出队结果。
- `prototype/src/libretro.rs` 按核心真实 option 接入 PSP/PPSSPP 的 `1x` 到 `8x`、PCSX-ReARMed 的增强分辨率、Beetle PCE 的 Auto/Low/High Resolution，以及 MAME 2003-Plus vector resolution，并通过 `RETROBOX_PSP_INTERNAL_RESOLUTION` 设置启动默认值。画面面板的“内部渲染”项可更新该选项，`GET_VARIABLE_UPDATE` 以 dirty 标志通知核心。
- 新增回归测试覆盖 PSP 倍率设置、运行中选项更新和未知平台不误写。
- 本次 `cargo test` 全部通过。主测试二进制为 75 通过、0 失败、4 忽略，`app_context_load` 为 27 通过、0 失败、3 忽略。Vulkan 探测和设备创建在函数缺失时先检查 `vkGetInstanceProcAddr`，无 Vulkan 环境返回结构化错误，不再触发 ash 不可展开 panic。bundled melonDS 核心已审计，只有屏幕布局与间距选项，没有内部倍率 option，界面会显示“核心未提供”并保持锁定。

## v0.5.6 Vulkan 前端阶段 1-4 macOS 验收

- 新增 [Vulkan 前端 macOS 验收记录 v1.0](./vulkan-acceptance-macos-v1.0.md) 与 `prototype/tests/vulkan_acceptance.rs`（阶段 1 两项默认跑；阶段 2/3/4 + 10 分钟 soak 为 ignored，需 `RETROBOX_PSP_ROM`）。
- 阶段 1：macOS 识别 MoltenVK（loader `/opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib`，instance API 1.4.357，Apple M5，queue 0，compute+transfer）；loader 缺失时干净错误（不 panic）。
- 阶段 2：PPSSPP 请求 Vulkan context；interface 字段齐全（device/queue/proc address）；context reset + destroy 不崩。
- 阶段 3：600 帧中 598 帧回读，480×270 `Rgba8` / 518400 字节，6726 种颜色（非空白），alpha 全 255；600 帧累计 439936 音频采样；存档往返通过（`ppsspp_boots`）。
- 阶段 4：`start_sim` 后 tick 只送输入 + `try_frame`，200 帧全由 sim 线程产出，单次 tick 最大 232µs–301µs；10 分钟 soak：产出 35956 帧 (59.93 fps)、UI 取到 33150、max_tick 4.09ms、max_gap 73ms、RSS 158672→104112KB。
- 验收中修掉的三类问题（见验收记录）：① validation layer 下 3 个 real error —— instance 扩展补 `VK_KHR_get_physical_device_properties2`；`apiVersion` 至少 bump 1.1；`VulkanFrontend::drop` 释放回读槽位（12 leaked objects）。② `sim_thread` pacing：`thread::sleep` 在 macOS oversleep 导致 46fps → 改 deadline + 最后 1ms 自旋，re-test 59.93 fps。③ acceptance 测试并发走 vulkan `TEST_LOCK`。
- 新增 `RETROBOX_VULKAN_VALIDATION`（v0.5.6），validation 层下阶段 2-4（含 soak）0 Validation Error。
- 默认 `cargo test` 289 通过、0 失败、27 忽略。**仍未验收**：iOS / Windows / Linux / Android；UI 主观流程；手柄级输入。

## v0.5.5 Vulkan 前端阶段 4：后台模拟线程与有界 frame queue

- 新增 `prototype/src/sim_thread.rs`：`SimThread::{spawn, send_input, try_frame, stop}`。专用线程（`retrobox-sim`）循环「收输入 → `run_frame`（含 Vulkan 回读）→ 有界 frame queue → frame pacing（按 av_info.fps sleep）」。frame queue 是 `Arc<Mutex<VecDeque<SimFrame>>>`，容量 `FRAME_QUEUE_CAPACITY=3`，超限丢最旧帧（`push_bounded` 有单测）。
- `runtime.rs`：`Runtime.cores` 改为 `HashMap<String, Arc<Mutex<LibretroCore>>>`（sim 线程与 UI 线程共用同一把锁，UI 只在存档/读档/重启等短暂操作时拿）。新字段 `pub sim: Option<SimThread>` 与 `start_sim` / `stop_sim` / `ensure_sim`。`tick_raw()`：有 sim 时只 `send_input` + `try_frame`（不调 `retro_run`、不等 GPU）；没 sim 时保留原同步路径（单测的 `tick()` 不受影响）。`identity()` 返回 `Option<String>`。
- `main.rs`：timer 的「可游玩」分支先 `ensure_sim()`（覆盖暂停恢复、重启、读档成功等路径）；`on_toggle_pause` 暂停时 `stop_sim`、恢复时 `start_sim`；env 引导启动成功与 `ui_io.rs` launch 成功各 `start_sim()`。`ui_io.rs` / `graphics.rs` 的 `identity()` 调用适配。
- `libretro.rs`：`unsafe impl Send for LibretroCore`；修 `LibretroCore::drop` 的 teardown 顺序（先 `unload_game` 后 `stop_hw_render`，与 unload_rom 一致；此前 Drop 走旧顺序会在 PPSSPP 卸游戏时崩——被测出并修复）。
- 测试：`tests/runtime_smoke.rs` 新增 ignored 的 `runtime_sim_thread_delivers_frames`（真实 PSP ROM）：start_sim → tick 收到帧（>10 帧）→ 单次 `tick()` 最长时间 < 20ms（UI 线程不阻塞）→ 边跑 sim 边 `serialize_state` 成功 → stop_sim。实测通过（1.9s）。另加 `sim_thread` 的 frame queue 单测 2 项。
- 默认 `cargo test` 254 通过、0 失败、23 忽略。**验收未覆盖**：UI 响应性真机主观验证、音频/画面长时间稳定性（10 分钟）、暂停/恢复的界面流程手动回归。

## v0.5.4 Vulkan 阶段 3 遗留修复：暖 vkshadercache 卡启动（根因：主线程紧循环饿死后台编译线程）

- 根因（sample 采样定位）：PPSSPP 预热 shader cache 时，`Creating 6 pipelines from cache` 后 `PipelinesPending()` 一直为 true（boot 停在 `BootState::Booting`）。此时 `retro_run` 的 boot 轮询（`retro_input(); ctx->SwapBuffers(); return;`）不出图，我们调用方（计时器 / 测试帧循环）立刻再来一帧 → 主线程 tight loop 占满 CPU，`PoolW` 的 `CreateMultiPipelinesTask → vkCreateGraphicsPipelines → SPIRV→MSL(spirv_cross)` 这些后台线程几乎拿不到调度（采样里 460 份中仅 10 份在跑，其余在 cond wait）。冷缓存时 shader 编译走 `DEDICATED_THREAD`（新建线程被调度）而恰好能跑完。
- 修复（`libretro.rs` 的 `run_frame`）：当「拿到 HW 帧但 `readback_current` 没图可回读」（boot 轮询期的 `SwapBuffers`，没有 `set_image`）或「这一帧什么都没产出」且 `hw_render_requested()` 时，sleep 1ms 让出 CPU 给 worker。整帧正常出图后不再触发（不影响每帧开销）。
- 验证：暖 cache 连续 3 次 `ppsspp_boots` 通过（1.4s 内，此前 600 帧 0/600 帧、SIGSEGV）；删 cache 冷启动也通过；默认 `cargo test` 250 通过、0 失败、22 忽略。临时 RB_SLOW 调试开关已移除。

## v0.5.3 Vulkan 前端阶段 2+3：libretro Vulkan ABI 接入与 image 回读

- `vulkan_context.rs`：libretro Vulkan ABI 的 C 结构（`retro_hw_render_callback`、`retro_hw_render_interface_vulkan` VERSION 5、context negotiation VERSION 2、`retro_vulkan_image`、`retro_vulkan_context`）。与 clang 编译的同布局 C 结构交叉验证了 size/offset（64 / 136 字节，字段偏移一致）。
- `libretro.rs`：`ENV_SET_HW_RENDER`（只接受 `RETRO_HW_CONTEXT_VULKAN`，其它返回 false）、`ENV_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE`、`ENV_GET_PREFERRED_HW_RENDER`、`ENV_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT`、`ENV_GET_HW_RENDER_INTERFACE`（context_reset 之前门控为 false）；`video_refresh` 识别 `RETRO_HW_FRAME_BUFFER_VALID` 与 dupe(null)；PSP 默认使用软件渲染，`RETROBOX_PSP_BACKEND=vulkan` 时才启用 Vulkan。
- `vulkan_frontend.rs`：context negotiation 的 `create_device` 回调建 device（PPSSPP 的 VulkanContext 由它建立），填 `retro_hw_render_interface_vulkan` 全部回调（set_image/get_sync_index/get_sync_index_mask/set_command_buffers/wait_sync_index/lock_queue/unlock_queue/set_signal_semaphore）与 proc address；`advance_sync_index` 每帧轮转 4 个 in-flight 槽位。
- `vulkan_frame.rs` 阶段 3：`set_image` 记下 `retro_vulkan_image`；`readback()` 做 layout transition → `vkCmdCopyImageToBuffer` → fence → map staging → RGBA（BGRA→RGBA 交换 + alpha 255，否则 Slint 全透明）；dupe 帧沿用上一帧回读。`PixelFormat::Rgba8` 让 `frame_to_rgba` 直通。
- 关键发现（PPSSPP libretro Vulkan）：a) 必须处理 `SET_CORE_OPTIONS_V2_INTL (68)`，否则拿不到任何选项默认值 → `iInternalResolution=0` → av_info 几何为 0；b) 必须走 negotiation 的 create_device，前端自己建 device 会让 PPSSPP 的 `vk` 为空 → ContextReset 内崩溃；c) PPSSPP 的 `retro_unload_game` 自己完成 Vulkan 清理并置空 `Libretro::ctx`，前端之后再调 `context_destroy` 会崩（已改为不回调）；d) Vulkan 下 boot 要走 shader cache 后台编译（Booting 态只 SwapBuffers 不出图），600 帧才完成启动。
- 验收（macOS arm64，本机 MoltenVK + Apple M5，真实 PSP ROM《奥特格斗进化0》）：`ppsspp_boots_psp_and_round_trips_state`（ignored，手动跑）通过 —— 600 帧里 529 帧成功回读（480×270），即时存档往返、`unload_rom` 不再崩溃；导出一帧 RGBA 看是 Bandai/Banpresto 启动 logo（色块 7252 种，非空白）。默认 `cargo test` 250 通过、0 失败、22 忽略。
- 未做：阶段 4 后台模拟线程/Vulkan worker、阶段 5-7；Windows/Linux/Android/iOS 未验收；未做持续 validation 检查（未装 Vulkan validation layers）。
- 暖 `vkshadercache` 卡启动的已知问题已在 v0.5.4 修复（上述验收最初在删掉 cache 的冷启动下测得；修复后 cold / warm 均通过）。

## v0.5.1 补：大镜像 env 引导与 PSP 软件回退选项

- `runtime.rs` 的 `RETROBOX_<PLATFORM>_ROM` 环境变量引导改走 `read_launch_bytes()`：超过 `LAZY_ROM_LIMIT`（128 MiB）的大镜像不再 `std::fs::read` 整读，交给 need_fullpath 核心按路径读取（与 v0.5.1 的懒加载路径对齐）。
- `libretro.rs` 的 PSP 核心选项预置 `ppsspp_auto_frameskip = enabled`：当前前端 PPSSPP 走软件渲染，自动跳帧保证高负载时输入仍响应（Vulkan backend 生效后按计划 §10 改回 disabled）。
- 新增单测 `large_environment_boot_uses_path_loading`、`psp_seeds_auto_frameskip_for_software_fallback`（后端在 v0.5.3 改成 `psp_backend_defaults_follow_vulkan_availability`）。默认 `cargo test` 135 通过、0 失败、22 忽略。

## v0.5.2 Vulkan 前端阶段 1：loader 与能力探测

- 按 [Vulkan 与 MoltenVK 前端后端实施计划](./vulkan-moltenvk-frontend-plan-v1.0.md) §13 阶段 1 交付：新增 `ash = "0.38"` 依赖；`vulkan_platform` 模块收拢平台差异（统一 loader 搜索顺序 `RETROBOX_VULKAN_LIBRARY` → 平台默认 loader → Apple 的 MoltenVK，macOS 路径见 §6.1）；`vulkan_frontend::probe()` 创建 instance（macOS 启用 `VK_KHR_surface` + `VK_EXT_metal_surface`，实例创建带 `ENUMERATE_PORTABILITY_KHR` 标志）并枚举 physical device，打印 loader 路径、instance API 版本、设备名、vendor/device id、driver 版本、queue family 与 compute/transfer 能力；`startup_probe()` 在 `main` 启动时调用，无 Vulkan 时返回 `Vulkan unavailable`，应用照常启动。
- macOS arm64 实测（本机）：loader 为 Homebrew MoltenVK（`/opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib`），instance API 1.4.357，设备 Apple M5（vendor 0x106b，api 1.1.357，queue family 0，compute + transfer）。本机 MoltenVK 未导出 `VK_KHR_portability_enumeration` 扩展名，故按可用扩展过滤启用列表（该标志本身已在 InstanceCreateInfo 中传入）。
- 默认 `cargo test` 126 通过、0 失败、22 忽略（较 v0.5.1 的 122 通过 +4：`vulkan_frontend` 2 项、`vulkan_platform` 2 项）。Windows / Linux / Android / iOS 未做真机验收。

## v0.5.1 光盘镜像平台扩展（PS1 / PSP / 3DS）

- `platforms.rs` 新增三个平台档案（id `ps1`/`psp`/`3ds`）：PS1 默认核心 PCSX-ReARMed
  （GPL-3.0，HLE 可无 BIOS 启动）、PSP 默认核心 PPSSPP（GPL-2.0+，需在 BIOS 目录
  `PPSSPP/assets` 放置官方 assets 含 flash0 字体）、3DS 实验性（libretro 官方 2024 年
  下架 Citra 核心后无稳定分发，需自备 fork dylib 并用 `RETROBOX_3DS_CORE` 指向）。
  扩展名归属：`.cue/.img/.mdf/.ecm/.chd` → PS1，`.iso/.cso/.pbp/.elf` → PSP，
  `.3ds/.cci/.cxi` → 3DS；`.iso` 让给 PSP（PS1 镜像请转 cue/chd），`.bin` 仍不识别。
- 大镜像懒加载（本次核心工作）：PSP/3DS 镜像可达 1-4 GB，原有启动链路会把整个文件
  读进内存再做哈希。现在超过 `LAZY_ROM_LIMIT`（128 MiB）的文件：扫描与启动均改为
  1 MiB 分块流式 SHA-256，校验只用文件头（前 1 MiB），need_fullpath 核心
  （melonDS/PCSX-ReARMed/PPSSPP/Citra fork）只接收路径、镜像不驻留内存
  （`libretro.rs` load_prepared/load_rom 与 `ui_io.rs` 启动链路同步改造）。
- 本地环境：从 libretro buildbot（nightly/apple/osx/arm64）下载 pcsx_rearmed 与
  ppsspp 核心 dylib 到 `prototype/macos/`（不入库），PPSSPP assets 安装到 BIOS 目录。
  `scripts/build-cores.sh` 增加两个源码构建配方（ppsspp 需拉 submodule）。
- 默认 `cargo test` 122 通过、0 失败、22 忽略（macOS arm64），新增档案/校验器/扩展名
  归属单测与三个平台的 env 门控冒烟用例。真实游戏（PS1 cue/chd、PSP iso、3DS）未做
  真机验收，PPSSPP 性能与即时存档体积待测。

## v0.5.0 画面管线与着色器（GFX-001 至 GFX-004）

- 统一显示管线 `prototype/src/graphics.rs`：本地核心帧与 NDS 独立进程帧共用同一条路径（`pending_picture` 队列 + 工作线程处理 + 事件循环回投）。分层画面配置（单游戏 > 平台 > 全局默认；`display-v1.json` 版本化文件，临时文件原子替换，损坏回退默认并保留原文件）。按着色器与高清倍率支持计划 §3 的 1-3 步交付：画面比例、整数缩放、采样、滤镜与暂停预览已入原型。
- 暂停菜单「画面与着色器」面板：应用范围（全局/平台/当前游戏）、预设（清晰像素/柔和平滑/街机扫描线/CRT/LCD）、比例（原始/核心推荐/4:3）、倍率（适应窗口/自动整数/1×-6×，放不下时提示实际倍率）、采样（最近邻/双线性）、滤镜强度 0-100%、边缘裁剪、恢复继承。左右调节即时预览、A 应用异步落盘、B 取消回滚、按住 X 对照原图；NDS 双屏锁定原始比例与零裁剪。
- 几何与触摸：`viewport()` 以扣除工具栏与边距后的可用区域计算，自动整数取整、固定倍率放不下临时降级并提示；竖屏街机按转正后尺寸适配，旋转只做一次；NDS 触摸区跟随画面矩形下半屏，拖出边界释放触笔。
- 渲染路径决策（计划 §4.1.2）：wgpu 0.20 与 Slint 1.19 无法共享图形设备（Slint 仅提供 unstable wgpu-29/30 适配），首版采用「wgpu compute shader 离屏处理 + 专用线程同步读回 + 事件循环回投」；GPU 不可用或处理失败自动回退纯 CPU（同式实现，CRT 桶形失真以暗角近似、双线性不可用并提示）；无滤镜且 1:1 时跳过处理线程直接显示源帧基线。UI 线程只出队结果与写属性，读回等待在工作线程，过载丢帧保留音频输入。
- 验收：macOS arm64 默认 `cargo test` 114 通过、0 失败、19 忽略。GFX-001 反色验收（mode-99 验证滤镜，界面不提供）：合成色块经处理与 game-frame 显示后，软件渲染器截图逐像素等于 255-原色，关闭后整帧与基线一致，扫描线 2× 下块内第二行被压暗。几何矩阵（1000×620、1280×720、1920×1080、Retina 逻辑换算、竖屏街机、NDS 1100×850 自动整数 2×=512×768、裁剪、越界保护）与分层配置（优先级/原子写/损坏回退）有单元测试；CPU 与 WGSL 双路径一致性有测试（GPU compute 路径需真机，保持 ignored）。
- 未验收：真实核心 10 分钟帧耗时 P95 与内存基线（计划 §5 性能项）、全屏与实体手柄操作回归、GFX-005 内部渲染倍率（待 melonDS 选项探测与带宽实测）。

## v0.4.3 NDS 保存退出与切换游戏

- macOS 桌面端将 melonDS 放入独立子进程，一次只装一张卡。自动即时存档写入成功后关闭并回收子进程，再返回游戏库。写入失败时保持暂停，可重试或确认放弃。下一款 NDS 游戏启动新进程，无需退出应用。此流程替代下文 v0.4.2 的桌面驻留限制。
- 默认 `cargo test` 106 通过、0 失败、18 忽略，`cargo build` 成功。另在 macOS arm64 用两款本地游戏及临时 BIOS 目录运行 `nds_process_switch`，分别验证无 SRAM 文件和空文件下的 A → B → A、重启、画面、音频及即时读档。Slint 独立测试 `nds_save_exit_switch_and_resume` 验证写入失败后保留会话、重试退出、切换游戏和自动恢复。
- 未验收卡带 SRAM 持久化及其他操作系统。非 Unix 平台保留原进程内路径。

## v0.4.2 NDS 重入与重启

- 08:49 的崩溃栈指向 melonDS 重新装卡时的 SRAM 写入。运行时以每个核心实际装载的游戏为准，退出游戏、拒绝换卡和切到其他平台均保留装载记录。同游戏重入与暂停菜单重启使用首次装卡后的内存快照，切回时恢复显示参数。应用退出时驻留核心交由进程回收。更换另一款 NDS 游戏仍需重启应用。
- macOS arm64 默认 `cargo test` 106 通过、0 失败、16 忽略，`cargo build` 成功。另用临时目录运行 `nds_reopen_after_switch`，空 SRAM 文件和无文件各 4 轮，验证出帧、重启、即时存档恢复、拒绝换卡和 SNES 切换，每个进程只装卡一次。未验证卡带 SRAM 持久化或恢复旧文件。

## v0.4.2 街机核心初始化闪退修复

- 按 FBNeo 的 libretro.h 修正 GET_LOG_INTERFACE，只写一个日志函数指针。修复前回归测试复现相邻数据低 32 位被清零，修复后通过。
- macOS arm64 默认 `cargo test` 106 通过、0 失败、15 忽略，`cargo build` 成功。另在临时目录用独立进程运行 `snes_to_fbneo` 5 次均通过，验证 SNES 出帧、内存序列化、卸载游戏并保留核心、FBNeo 启动 1943 出帧。未覆盖界面点击或存档落盘。

## v0.4.2 大屏原型对照（UI-005、UI-014）

- 首页改为横向轮播，选中项扩大，下方显示游戏信息、继续或开始、详情与存档，以及四个横向平台入口。封面背景缩放和柔化在后台完成。
- 游戏库筛选居中，搜索从顶栏或 C 打开。1280×720 显示五列两行，1000×620 显示四列，滚动与焦点共用行高。设置改用带图标的浅色选中项，配对地址与验证码分开显示，手动 IP 输入可展开。
- 本轮默认 `cargo test` 99 通过、0 失败、14 忽略。4 项 Slint 测试另以本地缓存封面运行通过，未加载 ROM。截图的游玩记录、统计和系统状态为测试数据。原型的横幅插画、自动发现设备、二维码及累计时长未随本轮实现。

## v0.4.1 桌面交互与游戏库（原型）

- UI-006、UI-007、UI-009、UI-011 进入桌面回归阶段。首页主操作跟随当前游戏，空库可直接扫描。扫描有并发保护、结果统计和错误提示。搜索用 C，详情用 X，收藏用 V 或手柄 Y。游戏库与收藏共用二维网格，切页分别记录位置。
- 启动优先尝试自动槽位，详情可选择从头开始或读取手动槽位。游戏内 Esc 或手柄 Select + Start 请求暂停。方向键选择操作和槽位，覆盖、读取、重启、放弃存档均需确认。保留单独的自动存档失败退出路径。
- 鼠标、键盘和手柄共用菜单动作。修复启动错误提示递归、卡片星标点击穿透、游戏键被界面截获和窄窗口末行空白。主题和通用组件拆入 `prototype/ui/components.slint`。
- 交互触发的 ROM 读取与校验、索引写入、存档文件读写、封面解码转到后台。运行时核心加载、序列化和恢复调用仍在原线程。网格仅构造 14 行窗口，搜索防抖 160 毫秒，封面按 ID 增量回投。
- 默认 `cargo test` 本轮 98 通过、0 失败、14 忽略（按测试目标汇总）。Slint 软件渲染测试使用合成数据，覆盖 1280×720 的首页、游戏库、详情与确认流程及 1000×620 末行像素检查。键盘、指针和模拟导航动作均有断言。未用真实 ROM 或实体手柄做验收。

## v0.3.9 网格滚动视差修复（2026-12-22）

- 用户反馈滚动易"滚过头"出现空白：窗口行用（row-index - 窗口起点）
  相对定位，窗口起点跳变时行瞬移而滚动位置未补偿 → 视口对不上空白。
- 修复：行改**绝对行号定位**（row-index × 312），窗口滑动只填充新行
  不移动已有行；content-y 双向绑定（滚动状态由 Flickable 自管）；
  回调拆分——焦点移动（focus-grid-row）补窗+滚动跟随到焦点行，
  滚轮/触摸（grid-viewport-changed）仅补窗不抢占。
- cargo test 86 通过 0 失败。

## v0.4.0 全平台自动封面（2026-12-22）

- 家用机平台自动封面升级为**哈希匹配**：ROM 文件 md5 → libretro-database
  的 No-Intro DAT（按平台懒下载：GBA 1MB / NES 3.2MB / SNES 0.9MB /
  MD 0.8MB / PCE 0.1MB / NDS 约 20MB，本地缓存常驻）→ 规范全名 →
  libretro-thumbnails 盒图，并写回真实全名标题。gb 额外尝试 GBC DAT、
  nes 额外尝试 FDS DAT。
- 分层策略：哈希查 DAT（原版 dump 命中率高）→ 文件名直试 → 兜底卡带；
  未命中不写任何数据（下次启动重试）。md5 新增 md-5 crate。
- 已知边界：汉化/魔改 ROM 的哈希不在 No-Intro 原版 DAT 中（如实不命中，
  显示兜底卡带）；街机（MAME XML 映射）与哈希命中的原版家用机 ROM
  均自动获取。cargo test 86 通过 0 失败（+1 DAT 解析单测）。

## v0.3.8 自适应布局与收藏完善（2026-12-22）

- 窗口最小尺寸 1000×620（Window min-width/min-height）。
- 首页整体可垂直滚动；最近游玩轮播与「按平台进入」行可水平滚动
  （超出不再被裁死）。
- 游戏库/收藏网格列数自适应窗口宽度（3-12 列，changed width 回调
  grid-rechunk 重分块，焦点随扁平索引保持），行内卡片水平居中
  （margin 随列数与窗口宽计算）。
- 收藏功能收尾：独立页复用自适应网格、空态引导、卡片/首页/网格三处
  Y 键切换收藏、切换后单行增量刷新。
- cargo test 85 通过 0 失败。

## v0.3.7 melonDS 换卡崩溃防护（2026-12-22）

- 用户换 NDS ROM 后点击新游戏闪退，崩溃报告栈定位：
  NDSCart_SRAMManager::Setup→fwrite(NULL)——新卡带（不同 game_id）
  被重复加载进活着的 melonDS 核心，其内部存档文件句柄失效。
- 修复：Runtime 增加每平台已装载游戏追踪；parked_unload 核心
  （melonDS）已装载其它游戏时，换卡请求拒绝并以错误横幅提示
  （需重启应用再选其它 NDS 游戏），同游戏驻留续玩不受影响。
- 卸载时同步清装载记录（非驻留平台）。cargo test 85 通过 0 失败。
- 诚实的限制：melonDS 核心无法安全卸载/换卡是上游缺陷（进程内
  核心无法隔离崩溃），彻底解决需评估核心进程外化，已属后续架构项。

## v0.3.6 点击递归栈溢出修复（2026-12-22，macOS 崩溃报告定位）

- 用户点 GBA 闪退，macOS .ips 崩溃报告栈实锤：show_load_error 无限
  递归——点击卡片 → launch-library-game 失败 → set_load_error 属性
  同步级联 → 点击回调再次同步触发 → launch → 失败 → set……直至
  主线程栈溢出 abort。
- 修复：show_load_error 改为 invoke_from_event_loop 异步投递属性
  （同步 set 的属性级联不再嵌套在点击调用栈内，结构上杜绝递归）+
  同文本 1 秒幂等去重；横幅依旧 3 秒自动消失。
- cargo test 85 通过 0 失败。

## v0.3.5 栈溢出闪退修复（2026-12-22）

- 根因：窗口模型每次无条件 set 新 ModelRc → 触发卡片重实例化 →
  Flickable content-y 重赋值 → changed 回调同步嵌套回
  apply_grid_window → 无限同步递归 → 主线程栈溢出（NDS 会话中切
  游戏库时必现）。
- 修复三件套：窗口内容与当前一致时跳过模型替换（切断反馈）；
  GRID_WINDOW_UPDATING 重入守卫（递归入口直接返回）；移除
  content-y 单向绑定（Flickable 自管滚动位置）。
- 压测：60 秒自动页面轮换（715 行模型 + 封面抓取并行），0 溢出
  0 panic，切页 40-82µs，空闲 CPU 0.8%。
- 用户数据说明：GBA 启动失败系改名 zip（已见文件头 PK），换正确
  ROM 并重新扫描即可；启动失败走红色横幅不会闪退。

## v0.3.4 对齐/分类/启动修复（2026-12-22）

- 头部三区竖直居中重排（品牌/导航/状态行绝对定位与精确定宽），
  导航胶囊组水平精确居中；Rust 侧移除空标签的「全部」芯片条目
  （此前渲染出空白分类，静态「全部」芯片保留）。
- NDS/GBA 启动失败诊断（launch probe 复现真实链路）：均为数据问题
  而非核心问题——NDS 条目路径过期（外部盘目录已变 zip）、GBA 文件
  实为改名 zip（文件头 PK）。家用机弱校验新增归档魔数排除，改名
  压缩包不再入库；启动失败改为页面顶部红色横幅可见（文件不存在
  给出明确指引），不再静默吞掉。
- BIOS 播种 dev 回退：cargo run 无 Resources 目录时从
  prototype/macos/freebios 播种 bios7/bios9（此前开发模式 NDS 永远
  缺 BIOS）；BIOS 目录配置损坏（bio 截断）由播种兜底。
- cargo test 85 通过 0 失败（+7 平台校验/启动探针）。

## v0.3.3 崩溃修复（2026-12-22）

- 修复窗口化网格的 panic：行数 ≤ 窗口时 clamp 参数反转（min>max），
  进收藏空态/任何少行页面必崩。窗口起点抽为纯函数 grid_window_start
  并加边界回归测试（0/1/3/14/15/16/522 行 × 越界焦点全组合）。
- 回归验证：自动页面循环（含 0 行收藏态）跑满 30 秒零崩溃；
  cargo test 78 通过 0 失败。

## UI v0.3.2：虚拟化网格与切页性能根治（2026-12-22）

- 实测定位：切页 500ms（debug 属性求值慢）+ 进游戏库 8.6 秒（520 张
  卡片全量实例化 + UI 线程急切解码大图）。
- 游戏库网格改为【窗口化虚拟滚动】：Flickable + 仅实例化视口 ±2 行
  （14 行窗口模型），焦点移动/滚轮滚动经回调自动补窗，绝对定位无跳变。
- 封面解码移入后台线程（image crate，320 宽 SharedPixelBuffer 可跨
  线程），按路径全局缓存 + 4 路并行冷解码；UI 线程仅包装。
- 刷新请求在飞行合并 + 待处理补跑；内容未变化时跳过模型替换。
- dev 构建加 opt-level（依赖 3 档 / 本 crate 1 档）：切页 500ms →
  实测 40-74µs 处理耗时；游戏库后台构建冷 715ms / 热 36-52ms。
- cargo test 77 通过 0 失败。

## UI v0.3.1 交互缺陷修复（2026-12-22）

- 游戏库平台分类缺失（模型未填充）、切平台后空列表（收藏过滤残留）、
  点街机卡死（520 张 PNG 在 UI 线程急切解码）、导航胶囊跳动（字重
  变化回流）、窗口不可自适应（固定尺寸声明）——全部修复，详见提交
  5e4124f / fc7d488。
- 封面洪峰期卡死的根治：解码结果全局缓存（按路径只解码一次，与 UI
  模型共享同一份像素）+ 4 路并行冷解码 + 内容未变化时跳过模型替换
  （避免 500+ 卡片重实例化）+ 元数据工作线程池（上限 4）。
- UI 线程纪律写入 AGENTS.md 作为长期硬性红线。

## 自动在线封面（2026-12-22 完成）

- 零配置自动封面：未配置自建元数据服务时，默认启用内置公共源。街机经
  libretro-database 的 MAME 2003-Plus XML（4858 条 rom 名→全名映射，
  首次自动下载 19MB 到 cover-cache/mame-titles.xml 并常驻内存）取全名，
  从 libretro-thumbnails/MAME 抓盒图；七个家用机平台按文件名直试对应
  仓库；`RETROBOX_METADATA_AUTO=off` 关闭。
- 复用既有队列（后台线程/250ms 限速/重试/原子缓存/TTL）；自动模式跳过
  已有旁路封面的条目，不覆盖用户素材；街机全名标题随封面一并入库。
- 修复两个真实缺陷：522 并发线程竞速下载 XML（get_or_init 串行化）；
  封面 URL 缺 /master 分支段导致 404（含旧缓存自愈逻辑）。
- 实测：真实游戏库（522 条）后台抓取正常，封面 PNG（512×732）与全名
  标题持续入库；默认 cargo test 77 通过 0 失败（+3 自动封面单测）。

## UI v0.3：Steam 大屏模式重构（2026-12-22 完成）

- 壳层改为 64px 顶部导航 + 全屏内容 + 44px 底部按键提示的三段式布局，
  移除左侧常驻边栏；Design Tokens 收敛到 Slint Theme 全局。
- 键盘与手柄（gilrs UI 通道，180ms 连发）共用 nav() 分发：方向移动、
  A 确认、B 返回、X/Y 快捷、LB/RB(Q/E) 切页、LT/RT(1/2) 平台、
  M 菜单抽屉；文本编辑态仅 Esc 退出，避免劫持输入。
- 首页轮播 + Hero 绑定真实字段（上次游玩时间、探测所得即时存档数）、
  按平台进入（真实计数）；无封面游戏渲染平台渐变 + 卡带/基板轮廓兜底。
- 游戏库平台芯片动态读取 platforms::PROFILES（含 PCE/ARCADE），
  扫描进度徽章（扫描中 N / M）；收藏升为一级页。
- 设置改为 6 分类双栏；配对码与 IP 配对拆卡修复重叠；BIOS 一行状态 +
  可展开逐文件字节数/SHA-256 校验详情。
- 全部既有回调（启动/存档/同步/配对/BIOS 目录/双语切换）保留；
  cargo test 74 通过 0 失败。

## 街机核心支持（2026-12-22 完成）

- **画面旋转已支持**：竖屏街机游戏经 SET_ROTATION（命令号 1，逆时针 90 度步进）
  转正显示（1943/19XX 竖屏、WOF 横屏实测方向全部正确）。
- 平台从七个扩展到八个：新增 `arcade`（FBNeo 默认核心 + mame2003_plus 备选）。
- 街机 ROM 为 MAME 命名 zip/7z 归档，平台表归档校验器识别两种魔数；用户 772 个
  .7z 游戏集（/Volumes/bit2t/oldgame/街机）经 FBNeo 实测 19xx/altbeast/3wonders/
  wof 四个游戏全链路通过（加载→av_info→帧→音频→即时存档往返）。
- 修复前端三个真实缺陷（全部为多核心通用问题）：
  1. **Libretro 命令号错误**：GET_VARIABLE_UPDATE/SET_CORE_OPTIONS/GET_CORE_OPTIONS_VERSION
     等常量与 libretro.h 权威值不符（34→17、55→53、58→52、98→67）。旧代码把
     34 号命令误当 GET_VARIABLE_UPDATE 回写，实际写入了另一个命令的只读指针
     （snes9x SIGBUS 的真正根因）；GET_CAN_DUPE 恢复写 true（Gambatte 视为硬性要求）。
  2. **核心选项框架缺失**：实现 GET_CORE_OPTIONS_VERSION + SET_CORE_OPTIONS_V2/V1
     注册应答（存默认值供 GET_VARIABLE），mame2003 等把全部行为参数挂在核心选项
     上的核心不再零初始化（修复其 sample_rate=0 无声）。
  3. **日志接口缺失**：mame2003 存在不带判空的 log_cb 调用，GET_LOG_INTERFACE
     返回 false 会跳空指针崩溃。新增 C shim（src/log_shim.c + build.rs，Rust 无法
     定义可变参数 extern 函数），核心日志现输出到 stderr 便于调试。
- mame2003_plus_libretro.dylib 构建成功（zip-only，作 .zip romset 备选核心）；
  FBNeo 构建成功（zip+7z，默认核心）。
- 验证：默认 cargo test 72 通过 / 0 失败；八平台真实核心集成测试全绿
  （含 NES 回归与街机双核心）；GB/GBA/SNES/MD/PCE 开源 ROM 回归通过。

## 多核心适配（EMU-004，2026-12-21 完成）

- 平台从 NES、NDS 扩展到七个 S 级平台：新增 GB/GBC（Gambatte）、GBA（mGBA）、
  SNES（Snes9x）、Mega Drive（Genesis Plus GX）、PC Engine（Beetle PCE）。
- 平台差异收敛到 `src/platforms.rs` 平台档案表：扩展名、默认核心、环境变量、
  ROM 头校验、采样率回退和能力标志的单一事实来源。
- 适配器平台无关化并接入 `retro_get_system_av_info`：音频采样率不再硬编码，
  帧格式支持 XRGB8888 与 RGB565（snes9x 实际输出 RGB565）。
- 核心改为惰性加载（环境变量 → App Resources → 开发仓 prototype/macos/），
  启动时缺失核心不再阻断。
- `scripts/build-cores.sh` 可从上游源码编译全部核心（含 zlib 与新版 clang 的
  兼容补丁）；`build-macos.sh` 打包全部核心；许可证矩阵入册 THIRD_PARTY.md。
- 项目以 GPL-3.0 开源（根目录 LICENSE、README），定位非商业：应用源码不含
  核心代码，核心由用户从上游自行构建；Snes9x 与 Genesis Plus GX 的非商业
  许可允许本项目分发（LEGAL-001 已按非商业定位解决，商业发行需换核心）。
- 验证：默认 `cargo test` 72 通过 / 0 失败；GB/GBA/SNES/MD/PCE 五个新平台以
  开源 homebrew ROM（240p/144p Test Suite、Space Rescue Squad Demo、gentest、
  PCEngine_TestRoms）跑通真实核心集成测试并导出渲染帧人工确认；NES 以开源
  MDFourier ROM 回归通过；六平台画面几何全部正确（GB 160×144、GBA 240×160、
  SNES 256×224 等），无花屏。melonDS 真机回归待用户 ROM 就位后执行
  （need_fullpath 改为按 ABI 规范只传路径）。

## 已完成的第一条垂直切片

- 新增 `EmulatorCore` 统一接口
- 新增 `DemoCore` 原型核心
- 当前保存即时存档改为调用 `serialize_state()`
- 增加核心状态恢复测试
- 保留本地存档、WebDAV、加密、配对和双语界面
- 已加入真实 Libretro NES 动态核心适配器，支持合法 iNES ROM 加载、XRGB8888 视频帧、双声道 int16 音频、Joypad 输入和核心即时存档。核心动态库由用户通过环境变量提供。
- 已接入 wgpu 纹理上传、cpal 音频输出、rfd ROM 文件选择器、16ms 运行循环和 gilrs 手柄轮询。运行时可只配置核心路径，再从游戏库选择合法 ROM。
- 已完成 NES ROM 扫描、SHA-256 游戏库索引、真实启动/退出、即时存档读取，并新增真实 FCEUmm 集成测试。
- 已将索引接入 Slint 可滚动游戏卡片，支持搜索、封面旁车文件和按 `game_id` 启动。
- 已增加封面缓存、NES 平台识别、收藏切换、最近游玩时间、平台筛选和最近排序，并有单元测试与目录集成测试。
- 已接入可配置在线元数据客户端和后台封面下载队列，支持重试、原子缓存、离线回退，主页最近游戏改为真实动态数据。
- 已补充 `MetadataAdapter` 服务适配器接口、Bearer/API-Key 鉴权、请求间隔限流和 TTL 元数据缓存，并增加过期刷新测试。
- 已加入 Android Keystore JNI 桥接、AES-GCM Java 实现、APK 接入说明和 Android instrumentation 测试骨架。
- 已补齐最小 Android Gradle APK 宿主、MainActivity、Manifest、JNI bridge 打包路径和三项 instrumentation 测试。
- 已新增跨平台 `CredentialStore`，接入 keyring 系统后端和环境变量迁移逻辑，覆盖桌面安全存储并为 Android Keystore、iOS Keychain 保留同一接口。

## macOS 同步与游戏回归

- 默认测试通过 34 项，另有 4 项需要指定环境。单独执行了 macOS 钥匙串读写删除、双钥匙串条目配对和 NDS 运行时测试。
- SYNC-007 已用本机 HTTP 测试服务验证两个独立数据目录的加密传输、错误密钥、401、离线、冲突备份和 412 并发更新。实际自托管 HTTPS WebDAV 服务待验收。
- SYNC-008 已接入 macOS 手动 IPv4 地址和六位码配对，验证了回环连接、过期、取消、错误码和单次使用。两台物理设备互联待验收。
- 《炸弹人1》和《王国之心 358/2 天》的存档分别完成加密传输和字节比对。使用原始存档恢复后各运行 300 帧，音频峰值分别为 15424 和 14240。最新版 GUI 截图确认《炸弹人1》进入标题画面。

## 仍待外部环境或实机长稳验收的事项

> 早期原型阶段遗留的代码缺口（`app.slint` / `bindings.rs` / `retrobox-*` 工作区拆分、PS1 `生化危机3.zip` 识别、全平台子进程隔离、启动前云同步提示、密钥轮换密文重加密、音频时钟 DRC pacing、硬件振动、无边框三端适配与设置页焦点可达性等）均已完成并记录于上方各版本进展节，以下仅保留需要真实外设、外部凭据或跨机实机环境方可关闭的验收项：

1. **三端原生 CI 与真实发布验收**：保留首轮旧包，按[发布计划](./desktop-release-readiness-v1.0.md)验证同一签名密钥下 `0.3.0` 旧包、`0.3.1-beta.N` / RC 至 `0.3.1` 正式版的升级、回滚及六包下载。复核 macOS Developer ID 与公证状态、Windows 便携版及 NSIS、Linux AppImage 与 tar.gz 的 GLIBC ≤ 2.35、26 核心和许可归档。
2. **实体硬件与真实 ROM 长跑验收**：
   - 实机复测 Wii U 游戏中移动、转视角与十字键道具操作的独立性。
   - 复测菜单首只手柄热插拔、双手柄交替导航、长按节奏与游戏失焦后的松键行为。
   - 使用实体振动手柄复测 `gilrs::ff` 强/弱双马达震动手感及全局/分平台键位直接采集；
   - 在真实 Windows 10/11、Ubuntu 22.04+ Wayland/X11（含桌面 CJK 字体与 `drag_window()` 拖拽）及 macOS 15+ Apple Silicon 真机完成 28 平台代表性游戏（重点覆盖 **PS Vita 合法 `.vpk`、`Wii U` 合法 `.wua`/RPX macOS Metal `IOSurface` 零拷贝 3D 出帧** 及 3DS / PSP 8× / GC / PS2 / Flash / J2ME / 街机换平台切换）连续 10 分钟音频无漂移/无爆音及长稳验收。
3. **跨机联调与后续版本（`v0.4+`）**：
   - 两台物理设备完成局域网 SPAKE2 配对与自托管 HTTPS WebDAV 端到端存档同步、冲突恢复及密钥轮换实机互测；
   - Android（`PLAT-002` / `PLAT-004` / `LEGAL-002`）按[专项开发计划 v1.1](./android-development-plan-v1.1.md)已完成全 26 核心 / 28 平台追平、A0–A5 能力落地、`RetroBoxA0` 15 项仪器测试及 **小米 15（`38a4fe3d` / `Adreno 830`）真机全 5 新增核心（含 `VK_KHR_push_descriptor` 硬件 Vulkan PS2 60 FPS、`Cemu` Vulkan 切屏、`Vita3K` Vulkan 60 FPS、`Ruffle` Vulkan 60 FPS 与 `FreeJ2ME` `:j2me` 30 FPS）端到端实测与 `am instrument OK (15 tests)`**；仍待 `16 KiB` 页真机复测、多机真实配对/HTTPS 同步、正式发布签名 `--release` AAB/APK 出包与 `bundletool` 校验。P0-4 待补旧系统备份恢复和实际跨设备迁移。
   - 原 `v0.3` 移动端计划已暂缓延后至 **`v0.4+`**：届时按 [`platform-adaptation-plan-v0.2.md`](./platform-adaptation-plan-v0.2.md) §7 与 [`platform-adaptation-plan-v0.3.md`](./platform-adaptation-plan-v0.3.md) 推进 Android / iOS 移动端适配、S3 对象存储 Provider（`SYNC-010`）与 `EMU-003` 原生 Rust 核心评估。
