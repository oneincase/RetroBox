# 3DS《死或生 多重维度》Vulkan hardware shader OOM / Device Lost 与异步着色器根治分析（v1.1）

> 继承并修订 [`3ds-vulkan-devicelost-analysis-v1.0.md`](./3ds-vulkan-devicelost-analysis-v1.0.md)（v1.0 曾因尚未定位 Metal 驱动 OOM 诱因而临时建议默认关闭 `citra_use_hw_shaders`）。本版完成代码级根因定位与修复：**保持 `citra_use_hw_shaders=enabled` 默认开启**，并在代码层根治 MoltenVK `IOAccelerator` OOM、异步着色器编译及 `DeviceLost` 假死问题。

## 1. 摘要

- 日期：2026-12-30（Asia/Shanghai）
- 环境：macOS 27.3、Apple M5（16 GB 统一内存）、MoltenVK（随包 `libMoltenVK.dylib`）、Citra libretro fork（`ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3` + 11 项补丁）
- 复现游戏：《死或生 多重维度》（`3ds-0ca930c335e2831b`，`/Volumes/bit2t/oldgame/3ds/死或生 多重维度.cci`）与《生化危机 启示录》（`/Volumes/bit2t/oldgame/3ds/生化危机启示录汉化版.cci`）
- 结论：
  1. **OOM / 退出的真因是 `VK_EXT_index_type_uint8` 在 MoltenVK 下拆碎 RenderPass**：`citra_use_hw_shaders=enabled` 走索引绘制（`SetupIndexArray`），而 Metal 硬件仅原生支持 `uint16`/`uint32` 索引，不支持 `uint8`。MoltenVK 暴露 `VK_EXT_index_type_uint8` 后，每次 `uint8` 索引 draw 都会迫使 MoltenVK 结束当前 `MTLRenderCommandEncoder`、插一段 `Convert Uint8 indices to Uint16 ComputeEncoder`、再以 `Load/Store` 重启新 `MTLRenderCommandEncoder`。DOA 标题画面单帧大量小批次 `uint8` draw 使同一命令缓冲积累海量 encoder 拆段与显存重映射，触发 `kIOGPUCommandBufferCallbackErrorOutOfMemory` → `vk::DeviceLostError`。在 `is_moltenvk` 下屏蔽 `VK_EXT_index_type_uint8` 后，Citra 自动使用内置 CPU `u8 -> u16` 展开写入 `stream_buffer`，零拆 pass、零 OOM。
  2. **`Resource temporarily unavailable (os error 35)` 退出副因**：发生 `DeviceLostError` 时，`MasterSemaphoreTimeline::Wait`（`waitSemaphoresKHR` 死循环）、`MasterSemaphoreFence::WaitThread`（`UNREACHABLE()`）与 `PresentWindow::GetRenderFrame`（`waitForFences` 未跳出）会卡死或 abort 工作线程，导致前端 `core_process` 超过 `STEADY_FRAME_TIMEOUT`（6 秒）报 Unix socket `WouldBlock`（macOS `os error 35`）。现已改为统一置位 `device_lost` 并抛出 `vk::DeviceLostError` 优雅退出；`core_process` 对 `WouldBlock | TimedOut` 附加可读超时语义。
  3. **首次加载着色器异步编译（消除卡顿）**：Citra Vulkan 原仅在后台代码存在 `async_shader_compilation` 开关，但 `citra_libretro.cpp` 未暴露选项导致默认关闭、`InitializeCompiler()` 静态 `bool` 非线程安全、且 MoltenVK 回退的 `Draw(false, false)`（无原生 `TriangleFan`）硬编码 `wait_built = true`。现已暴露并默认启用 `citra_async_shaders = enabled`。

---

## 2. 补丁与代码改造（[`citra-libretro-hwasync.patch`](../prototype/scripts/citra-libretro-hwasync.patch)）

在原有 9 项 Citra 补丁之后追加第 10 项补丁 `citra-libretro-hwasync.patch`：

1. **`src/video_core/renderer_vulkan/vk_instance.cpp`**：`is_moltenvk` 下将 `VK_EXT_INDEX_TYPE_UINT8_EXTENSION_NAME` 加入扩展黑名单（`"MoltenVK emulates it by splitting render passes with compute dispatches"`），强制 `SetupIndexArray()` 走 CPU `u8 -> u16` 展开。
2. **`src/citra_libretro/citra_libretro.cpp` + `crates/retrobox-emulator/src/libretro/{render_fit.rs,options_zh_keys.tsv}`**：新增核心选项 `citra_async_shaders`（`enabled|disabled`，默认 `"enabled"`），映射至 `Settings::values.async_shader_compilation`，并在 `render_fit` 对 `3ds` 默认注入 `"citra_async_shaders" = "enabled"`（保持 `citra_use_hw_shaders = "enabled"` 与 `citra_use_hw_shader_cache = "disabled"`）。
3. **`src/video_core/renderer_vulkan/vk_rasterizer.cpp` & `vk_shader_util.cpp`**：
   - `AccelerateDrawBatchInternal` 与 `Draw(false, false)`（MoltenVK 无 `triangleFans` 时的回退分支）均直接按 `!Settings::values.async_shader_compilation.GetValue()` 决定是否同步等待（移除 `num_vertices <= 6` 例外与硬编码 `true`），避免带复杂片元着色器的 4 顶点后处理/UI 四边形在首次遇新着色器时阻塞 MoltenVK 170–516 ms；
   - `InitializeCompiler()` 将 `static bool glslang_initialized` 改为 `std::call_once`，消除 `Pipeline workers` 多线程并发 `glslang::InitializeProcess()` 数据竞争；`CompileSPV` 捕获 `vk::DeviceLostError` 返回空句柄，避免 worker `UNREACHABLE` abort。
4. **`src/video_core/renderer_vulkan/vk_master_semaphore.{h,cpp}` / `vk_present_window.cpp` / `vk_graphics_pipeline.cpp` / `vk_pipeline_cache.cpp`**：
   - `MasterSemaphore` 增加 `device_lost` 原子标志；`Wait()`、`WaitThread()`、`GetRenderFrame()`、`PresentThread()`、`GraphicsPipeline::Build()` 与 `BindPipeline()` 在 `DeviceLostError` / Fence-Semaphore 失败时不死循环、不 `UNREACHABLE`，及时唤醒等待并抛出 `vk::DeviceLostError` 交由 `retrobox_run_guarded` 干净置 `CORE_LOST`。
5. **`crates/retrobox-emulator/src/core_process.rs`**：新增 `format_worker_comm_error`，将 `WouldBlock`/`TimedOut` 格式化为 `"<context> timed out (...)"`，避免上层仅展示原始 `os error 35`。

---

## 3. 验证记录

详见 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md) 最新验收节与 `prototype/scripts/build-citra-vulkan.sh` 实测数据（覆盖 DOA Dimensions `slot99`/冷启动、`1x`/`4x` `vmmap` 显存/IOAccelerator 监控、《生化危机 启示录》首载帧耗时对照、`scene1250.sav` 3× CG / `battle2000.sav` 实机帧率对照、`runtime_smoke` / `multicore_runtime` 3DS 集成用例及全工作区 `cargo test`）。

---

## 4. 补充修复：3× 超分过场 CG 掉帧与同步呈现契约（[`citra-libretro-syncpresent.patch`](../prototype/scripts/citra-libretro-syncpresent.patch)）

1. **现象与误区排查**：DOA Dimensions 在 `3×`（`1200×720` 单屏）+ `MetalFX 2560×1440` 下，过场 CG（`scene1250.sav` 吊桥场景）实机 HUD 显示 **`42.9 FPS`（`23.3 ms`，`均 40 / 最高 45`，`CPU 24%`）**。隔离测量证明 GPU 与超分均未打满：Citra 纯渲染 `avg = 2.32 ms`（421 raw FPS），`MetalFX` `2560×1440` 耗时 `3.0–4.0 ms`（`p95 = 5.1–6.7 ms`），Slint GL 呈现 `0.5–0.6 ms`。
2. **真因**：Citra 上游 `Settings::values.async_presentation` 默认为 `true`，使 `PresentWindow::Present` 将 `CopyToSwapchain` 与 `emu_window.SwapBuffers()`（置位 `submittedFrame`）放进后台 `VulkanPresent` 线程。而 `citra_libretro.cpp` 主循环按 `while (!emu_window->HasSubmittedFrame()) { Core::System::GetInstance().RunLoop(); }` 等待交帧——每逢 CG 重渲染或异步 `ConvertD16ToRG8` 令 `VulkanPresent` 滞后，CPU 侧 `RunLoop()` 就无节流多跑 **1.5–3+ 个虚拟 VBlank**（单次 `retro_run` 吐出 `800–1760` 帧 `32728 Hz` 音频而非正常 `545.5` 帧）。前端 `audio::DRC` 为保持 1.0× 实时音速（`~32,728 Hz`）注入 `+9,000..+12,000 us` 节流，`retro_run` 频率被数学锁死在 `32,728 / ~800 ≈ 40.9 FPS`（实机表现为 `40–42.9 FPS`），同时还伴随非原子 `bool submittedFrame` 数据竞争导致交替出现 `0` / `1600` 样本 tick。
3. **修复**：
   - 新增第 11 项补丁 [`citra-libretro-syncpresent.patch`](../prototype/scripts/citra-libretro-syncpresent.patch)：在 `citra_libretro.cpp` `UpdateSettings()` 中显式强制 `Settings::values.async_presentation = false;`（保持与 libretro `while (!HasSubmittedFrame()) RunLoop()` 单 VBlank 1:1 契约及三缓冲非阻塞 GPU fence 一致，无需额外引入整帧 CPU 等待）；同时将 `libretro_window.{h,cpp}` 中的 `submittedFrame` 改为 `std::atomic<bool>`（`.exchange(false, std::memory_order_acq_rel)`）。
   - 同步更新 [`citra-libretro-d16rg8.patch`](../prototype/scripts/citra-libretro-d16rg8.patch)：将 `BlitHelper::ConvertD16ToRG8` 每帧高频 `LOG_INFO` 降为 `LOG_DEBUG`，消除 CG 期间日志刷屏（原 14 秒内刷出 932 行）。
4. **实测对照（实机 `RetroBox` 3× `Single Screen Only` -> `MetalFX 2560×1440`）**：
   - 改前 `scene1250.sav` CG：`fps=42.9 (23.3ms)`、`rt_ticks=14 (40.0Hz)`、`aud_per_tick=822.9`、`pace_us=9375`、`deliv=14`（`smoke` 隔离采样 `avg_audio_frames=590.9, min=0, max=1760`）；
   - 改后 `scene1250.sav` CG：`aud_per_tick` 收敛至 `516.4–579.0`（`smoke` 采样 `avg_audio_frames=546.9, min=480, max=640`，即精确 `16.71 ms/tick`）、34 窗实机采样 `rt_avg=59.85 Hz`、`fps_avg=58.61`（稳态 `57.1–61.4 FPS`，`ovr=0 und=0`）；`battle2000.sav` 战斗场景 34 窗采样 `rt_avg=59.59 Hz`、`fps_avg=59.17`（稳态 `57.1–62.9 FPS`）。
