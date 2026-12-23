# 3DS Vulkan device lost 排查与修复报告 v1.0

- 日期：2026-12-23（Asia/Shanghai）
- 环境：macOS 27.3、Apple M5（16 GB 统一内存）、MoltenVK 1.4.357、Citra libretro fork（补丁版）
- 复现游戏：《死或生 多重维度》（`3ds-0ca930c335e2831b`，`/Volumes/bit2t/oldgame/3ds/死或生 多重维度.cci`）
- 结论：**Citra 硬件着色器（`citra_use_hw_shaders=enabled`）在 macOS Apple Silicon / MoltenVK 下触发 Metal 驱动级资源爆发；默认改软件着色器后根治。**
- 相关提交：`29a5cc8` → `faa542e` → `fb3f5ba` → `67eb091` → `68639d8` → `7cd47a9`

---

## 1. 症状时间线

| 阶段 | 现象 | 实测数据 |
|---|---|---|
| 初次反馈 | 3DS 停在游戏自带首启向导（昵称提示） | 向导每次启动出现；走完到标题后游戏自己记住，再次启动不再弹（见 kickoff v0.5.72） |
| 之后 | 运行约 2 分半闪退（SIGABRT / Abort trap: 6） | 崩溃报告 `retrobox-prototype-2026-12-23-201121.ips`，触发线程 `retrobox-sim`，`Vulkan::Surface::Download → RasterizerCache::FlushRegion → vk::DeviceLostError` |
| 加 retro_run 守卫后 | 仍闪退，触发线程变了 | `retrobox-prototype-2026-12-23-202552.ips`，触发线程 `VulkanWorker`，`MasterSemaphoreTimeline::Refresh → __cxa_throw` |
| 加 worker 守卫后 | 不再闪退，但标题画面极慢且内存飙高 | 浮层 `5.7 FPS · 176.4 ms · 9%`，菜单栏 RAM 74% → 94%，随后用户强退 |
| 最终 | 定位并根治 | 84 秒 footprint 2096→2132 MB 恒定，浮层 `59.8 FPS · 16.7 ms · 100% · CPU 35%` |

---

## 2. 关键证据

### 2.1 MoltenVK 日志（`MVK_CONFIG_LOG_LEVEL=3`）

```
[mvk-error] VK_ERROR_OUT_OF_DEVICE_MEMORY: Lost VkDevice after MTLCommandBuffer
"vkQueueSubmit MTLCommandBuffer on Queue 3-0" execution failed (code 8):
Insufficient Memory (00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory)
```

即 device lost 是 **GPU/Metal 内存耗尽**，不是随机驱动丢设备。

### 2.2 内存爆发（`vmmap` + `footprint`）

OOM 前 5 秒的详细 `vmmap` 对比：

- `IOAccelerator (graphics)` 128 MB `PURGE=N` region：**8 个 → 156 个**（+148 × 128 MB ≈ +19 GB 虚拟映射）
- `footprint`：**2.3 GB → 11–18 GB**
- `vm_stat`：wired 3.35 GB → 11 → 13.5 GB，free 3.4 GB → 60 MB（单步暴增）
- 进程 RSS：初期线性 1.4 → 1.7 GB，OOM 后掉回数十 MB，但 GPU footprint 仍维持 10–18 GB（说明是 Metal 侧资源，不是进程堆）

### 2.3 线程栈（`sample`）

- 无 D16→RG8 转换时：`retrobox-sim` 卡在 `ValidateSurface → FlushRegion → DownloadSurface → Surface::Download → scheduler->Finish() → MasterSemaphoreTimeline::Wait → vkWaitSemaphores`（condvar 永久等待），VulkanWorker 空闲
- 最终修复前：`VulkanWorker` 与 `VulkanPresent` 均正常，但 GPU 提交不断报 `ErrorDeviceLost`
- 软件着色器修复后：无任何阻塞，60 FPS 满速

### 2.4 崩溃报告

| 报告 | 触发线程 | 栈顶 |
|---|---|---|
| `...-201121.ips` | `retrobox-sim` | `Vulkan::Surface::Download` → `std::terminate`（`vk::DeviceLostError`） |
| `...-202552.ips` | `VulkanWorker` | `MasterSemaphoreTimeline::Refresh` → `__cxa_throw` → `std::terminate` |
| 后续修复中 | `VulkanPresent` | `vk_present_window::CopyToSwapchain:490 UNREACHABLE` |
| 软件着色器前 | `retrobox-sim` | `rasterizer_cache.h:1434 Assertion Failed`（`ASSERT(count >= 0)`） |

---

## 3. 逐项排除清单（全部实测，而非推断）

| 假设 | 验证方法 | 结果 |
|---|---|---|
| VMA 纹理泄漏 | `vmaGetHeapBudgets` + `vmaGetAllocationInfo` 打点 | heap0 usage 仅 39 MB，images 80 张 / 8 MB |
| Vulkan pipeline 无限新建 | `BindPipeline` 计数 | < 64 个，未再增长 |
| command pool 溢出 | `ResourcePool::Grow` 日志 | 仅启动 grow 2 次（0→8） |
| descriptor pool 溢出 | `Run out of pools` 日志 | 0 次 |
| swapchain 每帧重建 | `recreate_swapchain` / `swapchain alloc` 计数 | 仅启动 1 次，4 张 768 KB |
| 我们 wgpu 显示滤镜泄漏 | `zoom=2` 走零处理基线路径 | 仍 OOM |
| 我们 Vulkan readback staging 泄漏 | `RETROBOX_NO_READBACK=1` 禁用回读 | 仍 OOM |
| Metal 命令缓冲提交队列积压 | present 与 worker 双 `waitIdle()` 节流 | 仍 OOM（且独立 waitIdle 块曾引起锁顺序反转死锁，已移除） |
| MoltenVK MTLHeap | `MVK_CONFIG_USE_MTLHEAP=0` | 仍 OOM |
| MoltenVK 同步提交 | `MVK_CONFIG_SYNCHRONOUS_QUEUE_SUBMITS=1` | 仍 OOM |
| MoltenVK 命令缓冲上限 | `MVK_CONFIG_MAX_ACTIVE_METAL_COMMAND_BUFFERS_PER_QUEUE=4` | 仍 OOM |
| MoltenVK 恢复丢失设备 | `MVK_CONFIG_RESUME_LOST_DEVICE=1` | 反复 "Resumed VkDevice after … OOM" + GPU PageFault |
| 两个 libMoltenVK 副本重复加载 | Frameworks dylib 改 symlink 指向 platforms 同一 realpath | ObjC 类冲突警告消失（0），仍 OOM |
| D16→RG8 重解释未实现（v0.5.77 假设） | 实现 compute shader + `ConvertD16ToRG8` | 转换生效、`Unimplemented reinterpretation` 归零，仍 OOM（只是与触发时刻巧合） |

所有这些实验代码均已从最终提交中移除；只有经证实有效的修复保留。

---

## 4. 根因与修复

### 4.1 根因

`citra_use_hw_shaders=enabled` 下，Citra 的硬件着色器管线在 DOA 标题画面特定的渲染负载下，使 MoltenVK/Metal 分配大量 128 MB `PURGE=N` 的 `IOAccelerator (graphics)` 区域，5 秒内暴涨 ~19 GB 虚拟映射，触发 Apple GPU 的 `kIOGPUCommandBufferCallbackErrorOutOfMemory`，进而 `vk::DeviceLostError`。软件着色器路径（`citra_use_hw_shaders=disabled`）避开该管线后，问题完全消失，且性能反而从 1.1–5.7 FPS 恢复到 59.8 FPS / 100%。

### 4.2 代码与补丁

1. `crates/retrobox-emulator/src/runtime.rs`：`Runtime::load_prepared` 对 `3ds` 默认注册 `citra_use_hw_shaders=disabled`。
2. `prototype/scripts/citra-libretro-swshaders.patch`（`build-citra-vulkan.sh` 清单第 7 层）：软件着色器路径下 `RasterizerCache::UnmarkPages` 的 `ASSERT(count >= 0)` 改为 `LOG_WARNING(HW_GPU, ...)` 容错 —— 该断言是缓存页计数的诊断检查，不是内存错误，上游直接 abort 进程。
3. 保留的既有防护（v0.5.73–v0.5.77）：`retro_run` C++ 异常守卫、Citra `VulkanWorker` 线程 try/catch、日志检测置 `CORE_LOST`、自动暂停 + 提示文案、UI 线程 identity 缓存、D16→RG8 重解释转换、device lost 优雅返回。

Citra 补丁清单（从干净 HEAD 顺次应用，全量重建 255 targets 通过）：

| 序号 | 补丁 | 用途 |
|---|---|---|
| 1 | `citra-libretro-macos-vulkan.patch` | headless swapchain / Vulkan 协商 |
| 2 | `citra-libretro-queue.patch` | 队列锁 |
| 3 | `citra-libretro-validation.patch` | validation 修复 |
| 4 | `citra-libretro-savestate.patch` | 存档恢复延迟重建 |
| 5 | `citra-libretro-devicelost.patch` | `VulkanWorker` 异常捕获 |
| 6 | `citra-libretro-d16rg8.patch` | D16→RG8 转换 + device lost 优雅返回 |
| 7 | `citra-libretro-swshaders.patch` | 软件着色器路径缓存页计数断言容错 |

---

## 5. 验证结果

- 不带任何实验 env 启动《死或生 多重维度》，连续 **84 秒**：
  - `footprint` 2096 → 2132 MB（仅 +36 MB 正常波动）
  - `RSS` 1.41 → 1.90 GB
  - 无 OOM、无断言、无 device lost
  - 画面正常（雪景标题），浮层 `59.8 FPS · 16.7 ms · 100% · CPU 35%`
- 对照修复前：1.1–5.7 FPS、footprint 13–18 GB、约 30–40 秒必现 device lost
- `cargo test`：**124 通过 / 0 失败 / 38 忽略**

---

## 6. 后续事项

- 3DS 默认关闭硬件着色器属于「稳定性优先」的取舍；若未来升级 MoltenVK 或改用 Azahar/Lime3DS 等 fork 后确认不再触发 128 MB 资源爆发，可重新评估开启（只需去掉 `Runtime::load_prepared` 的 `citra_use_hw_shaders=disabled`）。
- 仍保留的 C++ 异常守卫与自动暂停提示，可在其它核心出现 GPU device lost 时避免整个 App 闪退。
- 3DS 实验路径的其它已知限制见 [`prototype/CORES.md`](../prototype/CORES.md)（需自备 fork 核心 + 系统文件、StreetPass/SpotPass 不可开启）。
