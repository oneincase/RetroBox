# RetroBox PC + Android 性能优化计划（v2.0）

> **基线提交**：`10f669d`（`0.3.1-rc.2`）
> **状态**：Phase 1–4 代码与单测/交叉检查已全部落地，并完成**小米 15（`38a4fe3d`、Snapdragon / Adreno 830、Android 17）8 核心全链路真机验收与三项现场闭环修复**（`2026-12-31`，详见 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md)），ARM Mali / 120 Hz 30 分钟长时温控、物理 `16 KiB` 页内核 Android 与 Windows/Linux 实体机实测延迟仍作为后续硬件门禁项保留。
> **原则**：只针对最新源码中实证存在的瓶颈立项，优先实施「一改双端受益」的共享底座与低风险高收益快赢，再完成架构级零拷贝与 GPU 管线升级。

---

## 1. 现状诊断与核心差距

在首轮优化落地（Vulkan 1 帧异步回读、SHM 直写、重复帧复用、macOS `IOSurface` 零拷贝直呈、后台服务装配与万条库虚拟网格）的基础上，v2.0 聚焦 PC 与 Android 全链路实查暴露出的六类结构性瓶颈：

1. **非 macOS 零拷贝断层（PC Win/Linux + Android）**：Windows/Linux `wgpu` 增强管线每帧存在 `device.poll(Maintain::Wait)` 同步阻塞与整帧缓冲复制；PC OpenGL 与 Android GLES 仍使用同步 `glReadPixels` / `SharedPixelBuffer` 每帧搬运；Android 硬件渲染核心存在 Vulkan/GLES → CPU → GPU 往返拷贝。
2. **实时音频与帧节奏抖动（双端共用 + Windows 重灾区）**：`audio.rs` 在实时音频回调线程持锁访问队列并有扩容风险；Windows 未启用高精度系统定时器，默认 15.6 ms 粒度影响 60 FPS 节奏。
3. **高频轮询与违规全量模型重建**：Android 触控 `ACTION_MOVE` 每触点触发 `sync_pad_visuals` 全量模型重建且在 UI 线程同步震动 JNI；PC 游玩态 UI 与 Android 帧拉取存在高频空转唤醒。
4. **游玩/退游内存驻留与冷启动 I/O 阻塞**：PC 退游后 `retrobox-enhance` 滞留显存与工作集；Android 启动加载过量封面且缺网格虚拟化与进游释放；Android 首次解包逐文件 `sync()` 且 SAF 导入走 JNI 缓冲逐块拷贝。
5. **移动端调度与温控闭环缺失**：Android 未接入 ADPF（`PerformanceHintManager`），且 `thermal_status` 仅用于 HUD 展示而未驱动 [`ThermalGovernor`](../crates/retrobox-video/src/enhance/thermal.rs) 动态分级。
6. **像素转码与复古滤镜 CPU 瓶颈**：像素格式转换/旋转缺乏 ARM64 NEON 加速；Android 14 种复古滤镜、色彩调节与微裁切仍在单线程 CPU 执行。

---

## 2. 分阶段实施清单与落地情况

### Phase 1：P0 快赢（已完成并验证）

| 编号 | 平台 | 优化项 | 主要变更文件 | 实现摘要 |
|---|---|---|---|---|
| **P0-1** | **PC (Win)** | Windows 高精度帧节奏定时器 | [`pacing.rs`](../crates/retrobox-emulator/src/pacing.rs)、[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs)、[`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs) | 封装高精度 `FramePacer`（Win32 `CreateWaitableTimerExW` 高精度等待，兜底 RAII `timeBeginPeriod(1)`）驱动模拟与子进程节拍 |
| **P0-2** | **Android** | 触控增量更新、MOVE 合并与异步震动 | [`events.rs`](../crates/retrobox-android/src/events.rs)、[`pad_engine.rs`](../crates/retrobox-android/src/pad_engine.rs)、[`session.rs`](../crates/retrobox-android/src/session.rs) | `sync_pad_visuals` 改为单行 `set_row_data` 增量更新；合并同帧 `ACTION_MOVE`；触控震动移入后台常驻工作线程；游玩期直写核心输入快照 |
| **P0-3** | **双端共用** | 消除帧拉取与 UI 空转轮询 | [`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs)、[`session.rs`](../crates/retrobox-android/src/session.rs)、[`presenter.rs`](../crates/retrobox-app/src/graphics/presenter.rs)、[`bindings/mod.rs`](../crates/retrobox-app/src/bindings/mod.rs)、[`bindings/sync.rs`](../crates/retrobox-app/src/bindings/sync.rs) | `SimThread` 增加 `Condvar` / wakeup 事件唤醒替代轮询；Android `perf_enabled` 门控 HUD 采样周期；PC UI 改为事件唤醒 + 16 ms 兜底并移除冗余重绘 |
| **P0-4** | **PC (Win)** | Windows 命名管道复用内核事件 | [`core_process_win.rs`](../crates/retrobox-emulator/src/core_process_win.rs) | 在 `WinPipeStream` 内持久复用读/写重叠 IO 内核 `Event` 句柄，消除高频 `CreateEventW` / `CloseHandle` |
| **P0-5** | **Android** | 首启解包 I/O、16 KB 对齐与编译优化 | [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java)、[`build.rs`](../crates/retrobox-android/build.rs)、[`Cargo.toml`](../Cargo.toml) | `copyAssetTree` 去除逐文件 `getFD().sync()`；链接参数显式锁定 `-Wl,-z,max-page-size=16384`；`[profile.mobile]` 关闭 `overflow-checks` 并设置 `codegen-units = 16` |

### Phase 2：共享渲染/音频核心管线提速（已完成并验证）

| 编号 | 平台 | 优化项 | 主要变更文件 | 实现摘要 |
|---|---|---|---|---|
| **P1-1** | **双端共用** | 无锁 SPSC 音频队列与自适应低延迟 Oboe | [`audio.rs`](../crates/retrobox-emulator/src/runtime/audio.rs) | 以缓存行对齐（`CachePadded`）原子读/写游标的定长无锁 `StereoRing` 替代 `Mutex<StereoQueue>`；Android 采用 ~52 ms 基线 + `SharedControl::burst_floor_frames` 动态对齐 AAudio HAL `callback_burst_frames`（适配小米 15 `3536@44100 Hz` / `80.18 ms` 突发，Oboe hint ~20 ms） |
| **P1-2** | **双端共用** | `GlFrontend` 双 PBO 异步回读与单遍融合 | [`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs)、[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) | 新增 GL/GLES 3.0+ 双 PBO 环异步回读（保留 GL 2.x/ES 2.0 回退）、单遍倒序拷贝与 64-bit 不透明 Alpha 钳位，统一复用 `hw_buf_pool` |
| **P1-3** | **PC (Win/Linux)** | `wgpu` 双 staging 异步流水与池化复用 | [`portable/mod.rs`](../crates/retrobox-video/src/enhance/portable/mod.rs)、[`graphics/gpu.rs`](../crates/retrobox-video/src/graphics/gpu.rs)、[`enhance/pipeline.rs`](../crates/retrobox-video/src/enhance/pipeline.rs) | 改为双 `MAP_READ` staging 异步流水线 + 输出/中间缓冲池化复用，消除 `Write` 参数堆分配与关键帧冗余 `.to_vec()` |
| **P1-4** | **双端共用** | AArch64 NEON 像素转码、分块旋转与减拷贝 | [`vulkan_frame.rs`](../crates/retrobox-video/src/vulkan_frame.rs)、[`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs)、[`graphics.rs`](../crates/retrobox-android/src/graphics.rs)、[`netplay_worker.rs`](../crates/retrobox-android/src/netplay_worker.rs) | 新增 `aarch64` NEON 转码核（`BGRA`/`RGBA`/`A2B10G10R10`/`XRGB8888`/`RGB565`）、8×8 缓存分块 90°/270° 旋转、Android `FrameProcessor` 缓冲池、联机复用池化转换与原始帧前置判重 |
| **P1-5** | **双端共用** | Libretro 逐样本音频与输入回调去锁批处理 | [`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs)、[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs) | 新增 `FrameCallbackScope` 帧内 `thread_local!` 输入快照与 64 帧立体声 `audio_sample` 批缓冲冲刷 |

### Phase 3：内存治理、大库体验、I/O 与移动端调度温控（已完成并验证）

| 编号 | 平台 | 优化项 | 主要变更文件 | 实现摘要 |
|---|---|---|---|---|
| **P2-1** | **PC** | 退游释放增强显存与按需色彩 LUT | [`enhance/mod.rs`](../crates/retrobox-video/src/enhance/mod.rs)、[`graphics/gpu.rs`](../crates/retrobox-video/src/graphics/gpu.rs)、[`presenter.rs`](../crates/retrobox-app/src/graphics/presenter.rs)、[`display_color.rs`](../crates/retrobox-app/src/graphics/display_color.rs) | 退游触发 `EnhanceJob::release_sentinel` 释放 `retrobox-enhance` 后端与 `gpu` 渲染器显存/历史帧并收缩封面缓存；ICC 33³ LUT 仅在显示器变更/首次/显式请求时重建 |
| **P2-2** | **PC** | 游戏库轻量搜索拆分与 64 MiB 封面预算 | [`library_presenter.rs`](../crates/retrobox-app/src/library_presenter.rs)、[`bindings/library.rs`](../crates/retrobox-app/src/bindings/library.rs)、[`cover_cache.rs`](../crates/retrobox-app/src/cover_cache.rs) | 复用常驻 `retrobox-library-refresh` 工作线程并拆分 `refresh_library_filter`；`cover_cache` 按 320×480 与 64 MiB 字节上限 LRU 淘汰，进游 `trim_for_gameplay()` 收敛内存 |
| **P2-3** | **Android** | 游戏网格视口虚拟化与封面 LRU | [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint)、[`catalog.rs`](../crates/retrobox-android/src/catalog.rs)、[`android.rs`](../crates/retrobox-android/src/android.rs) | `GridView` 基于可视行触发 `sync-visible-covers` 视口懒加载，扫描首屏仅预解码前 32 项，96 项有界 `ANDROID_COVER_LRU` 并在启动游戏时清减内存 |
| **P2-4** | **Android** | SAF 大镜像 `ParcelFileDescriptor` 直读 | [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java)、[`catalog.rs`](../crates/retrobox-android/src/catalog.rs)、[`netplay.rs`](../crates/retrobox-android/src/netplay.rs) | 通过 `detachReadableFd` / `takePickedFd` 暴露只读 FD 给 Rust `PickedReader` 直读大镜像，失败时无缝回退 `InputStream` 分块流 |
| **P2-5** | **Android** | ADPF 性能提示与 `ThermalGovernor` 温控闭环 | [`adpf.rs`](../crates/retrobox-android/src/adpf.rs)、[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs)、[`telemetry.rs`](../crates/retrobox-android/src/telemetry.rs)、[`graphics.rs`](../crates/retrobox-android/src/graphics.rs)、[`session.rs`](../crates/retrobox-android/src/session.rs) | 动态加载 `libandroid.so` `APerformanceHint_*` 纳入 `retrobox-sim` 与 `retro-session` 线程上报帧耗时；采集热态接入 `ThermalGovernor` 分级收敛滤镜与 3D 倍率 |

### Phase 4：跨端零拷贝与移动端 GPU 管线（4A / 4B / 4C 均已完成并验证）

| 子阶段 | 平台 | 优化项 | 主要变更文件 | 实现摘要 |
|---|---|---|---|---|
| **4A** | **Android** | OpenGL ES GPU 复古着色器、UV 裁切与零拷贝 CPU 裁剪回退 | [`gles_presenter.rs`](../crates/retrobox-android/src/gles_presenter.rs)、[`graphics.rs`](../crates/retrobox-android/src/graphics.rs)、[`android.rs`](../crates/retrobox-android/src/android.rs)、[`session.rs`](../crates/retrobox-android/src/session.rs)、[`netplay_worker.rs`](../crates/retrobox-android/src/netplay_worker.rs) | 通过 Slint FemtoVG `RenderingNotifier` + `BorrowedOpenGLTextureBuilder` 提供双纹理 direct upload 与 `#version 100` FBO 单 pass 14 种复古着色器/UV 裁切/色彩调节（含 11/12 时域双缓冲、暂停态 FBO/AHB 截图 `Pass::capture_snapshot()` 与 `emulated` `ticks` HUD 帧率计数）；CPU 回退支持 Slint `source-clip-*` 零拷贝裁切 |
| **4B** | **PC** | PC GL 双纹理直呈 + macOS Metal 异步完成 | [`color_gl.rs`](../crates/retrobox-app/src/graphics/color_gl.rs)、[`presenter.rs`](../crates/retrobox-app/src/graphics/presenter.rs)、[`apple_bridge.m`](../crates/retrobox-video/src/enhance/macos/apple_bridge.m)、[`macos/mod.rs`](../crates/retrobox-video/src/enhance/macos/mod.rs)、[`macos_shell.rs`](../crates/retrobox-app/src/macos_shell.rs) | PC Win/Linux 无色彩/LUT 路径新增 `direct` 双纹理 `glTexSubImage2D` 直呈；macOS `prefer_native` 路径以 `os_unfair_lock` 命令跟踪表与 `rb_macos_iosurface_wait_ready` 取代同步 `[cmd waitUntilCompleted]` |
| **4C** | **Android** | Vulkan → GLES `AHardwareBuffer` 4 槽零拷贝链路 | [`device.rs`](../crates/retrobox-video/src/vulkan_frontend/device.rs)、[`negotiation.rs`](../crates/retrobox-video/src/vulkan_frontend/negotiation.rs)、[`ahb.rs`](../crates/retrobox-video/src/vulkan_frontend/ahb.rs)、[`readback.rs`](../crates/retrobox-video/src/vulkan_frontend/readback.rs)、[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs)、[`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs)、[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs)、[`gles_presenter.rs`](../crates/retrobox-android/src/gles_presenter.rs)、[`session.rs`](../crates/retrobox-android/src/session.rs) | 启用并探测 `VK_ANDROID_external_memory_android_hardware_buffer`，4 槽 AHB 环经 `vkCmdCopyImage` / `vkCmdBlitImage` + `NativeSurfaceLease` 直交 Slint GLES `eglCreateImageKHR` (`GL_TEXTURE_EXTERNAL_OES`) FBO 着色输出，保留按需快照截屏与自动 CPU 回退 |

---

## 3. 验证状态

最近一次全量检查与回归（与本文档同次提交校验：`37` 套件 `653 passed, 0 failed, 99 ignored`、`cargo check`/`cargo ndk`/`cargo xwin`/Gradle Java 零告警通过）以及小米 15（`38a4fe3d`、Adreno 830）真机验收（冷启动 `192 ms`、`ahb-zero-copy` 在 GC/Wii U/PSV/PS2 四套 Vulkan 核心落地且 ADPF 激活、Arcade/GC `underruns=0`、暂停态 Wii U AHB `1280x720` PNG 截图、`am instrument` 指定 5 类用例 `14/14` 通过）均见 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md) 最新节；后续保留 Mali / 120 Hz 30 分钟长时温控、物理 `16 KiB` 页内核 Android 与 Windows/Linux 实机延迟及 P99 采集项。
