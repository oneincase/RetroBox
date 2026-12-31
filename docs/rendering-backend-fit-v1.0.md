# RetroBox 渲染后端按系统最优适配规范 v1.0

> 适用范围：全部已接入与未来新增的模拟器核心、`retrobox-emulator` Libretro 适配层与工作进程、
> `retrobox-video` 硬件渲染前端与画质增强管线、以及全桌面/移动端目标平台（macOS / Windows / Linux / iOS / Android / HarmonyOS）。

---

## 1. 设计原则：二维最优适配，而非全局单一队列

早先原型曾假设所有系统与所有核心都遵循同一条线性顺序（`Metal -> Vulkan -> OpenGL -> 软件`）。
对仓库现存 24 枚核心二进制与多平台实测后，确认固定单队列在两个维度上均不是最优解：

1. **宿主 OS 维度不同**：
   - **macOS / iOS**：Apple 原生 Metal / MetalFX 最优；常规 Libretro 核心走 `Vulkan (MoltenVK -> Metal)` 或兼容的 OpenGL（macOS 封顶 `4.1 Core`，iOS 无桌面 OpenGL Core），其中 Wii U (`cemu_libretro` / `parallel-gx2`) 自 v0.3 M3.3 起 via `RETRO_HW_CONTEXT_METAL=13` 与 `RETRO_HW_RENDER_INTERFACE_METAL=8` 在 macOS 15+ 走原生离屏 Metal + 跨进程 `IOSurface` 零拷贝（保留 `RETROBOX_WIIU_BACKEND=vulkan` / MoltenVK 回退）。
   - **Windows**：显示增强层（`wgpu`）原生最适配 `DX12 > Vulkan`（不得强制放弃 DX12）；核心侧现有前端提供 `Vulkan` 与 `OpenGL`，未来可按具体核心评估扩展 `RETRO_HW_CONTEXT_D3D11/D3D12`。
   - **Linux**：依赖 Mesa Vulkan（RADV / ANV / NVK）与动态 `libEGL.so.1`；驱动与 Core 版本差异显著，需逐版本探测。
   - **Android / HarmonyOS（v0.3 规划）**：桌面计算重型后端（如 N64 `ParaLLEl-RDP`）在部分中低端移动 GPU 上易受驱动或功耗限制，`GLideN64`（GLES 3.x）往往比强上 Vulkan 更加稳定和省电。
2. **模拟主机 / 核心维度不同**：
   - **2D 与经典主机（NES/GB/GBA/SNES/MD/PCE/街机/PS1 `PCSX-ReARMed` 等）**：CPU 软件光栅化就是原生像素/时序最准确且无 GPU 同步读回开销的最优解，画质增强交给显示层 GPU（MetalFX / wgpu）。
   - **`melonDS`（NDS）**：macOS 随仓构建仅编入多线程软件渲染（无 OpenGL）；即便在编入 OpenGL 的 Windows/Linux 上，多线程软件渲染在 2D/3D 混合特效与时序一致性上仍是最佳默认，OpenGL 留作按需高分辨率可选开关。
   - **部分 3D 核心根本没有 CPU 软件渲染器**：随仓実测确认 **`parallel_dc`（Dreamcast）、`ruffle`（Flash）、`citra`（3DS）与 `dolphin_libretro`（GameCube，仅注册 `Hardware`）** 均不提供纯软件回退；当系统不具备可用硬件后端时，必须在加载前如实报告诊断错误，而不是假装回退软渲染造成崩溃。

因此，RetroBox 的后端选择采用 **「三层职责分离 × 二维最优适配矩阵（宿主 OS × 目标系统）」**。

---

## 2. 三层架构职责边界

| 架构层 | 负责模块 | 最优选择准则 | UI 展示口径 |
|---|---|---|---|
| **1. 核心渲染层（Core）** | `retrobox-emulator` ([`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs)) | 由 `(platform_id, HostOs, 运行时能力探针)` 选择最适配的图形后端与核心选项，避免盲目应答核心不支持的接口 | `PerfHud` 主徽标区分 `Vulkan`、`OpenGL`、`软渲染 · Metal` / `软渲染 · wgpu` / `软件` |
| **2. 显示与增强层（Enhance）** | `retrobox-video` ([`enhance/mod.rs`](../crates/retrobox-video/src/enhance/mod.rs)、[`graphics/gpu.rs`](../crates/retrobox-video/src/graphics/gpu.rs)) + Android [`gles_presenter.rs`](../crates/retrobox-android/src/gles_presenter.rs) | macOS 优先 `MacosEnhancementBackend`（MetalFX + 异步 `IOSurface` 命令跟踪）；Win/Linux `PortableWgpuBackend`（双 `MAP_READ` staging 异步流水 + 缓冲池）；Android 优先 FemtoVG OpenGL ES `#version 100` FBO/直呈（含 `AHardwareBuffer` `EGLImageKHR` 直采）+ 退游 `release_sentinel` 回收 | 增强子徽标独立展示 `MetalFX` / `Metal Pixel` / `wgpu SR` / `CPU SR` / `原生缩放` |
| **3. UI 合成层（UI）** | `retrobox-app` ([`main.rs`](../crates/retrobox-app/src/main.rs)、[`color_gl.rs`](../crates/retrobox-app/src/graphics/color_gl.rs)) / `retrobox-android` + `Slint` | Windows 按 `WGL 3.3 -> 4.1 -> 软件` 探测保护，无色彩变换走双纹理 `glTexSubImage2D` 直呈；macOS 走 `IOSurface` blit；Android 走 FemtoVG GLES 借用纹理直呈与 `source-clip-*` 零拷贝回退 | — |

---

## 3. 宿主操作系统图形栈适配准则

| 宿主 OS | 核心侧可用硬件后端 | 显示增强最优栈 | 特殊环境与加载约束 |
|---|---|---|---|
| **macOS** | `Metal (cemu 离屏 IOSurface)`、`Vulkan (MoltenVK)`、`OpenGL Core <= 4.1`、`OpenGL 2.1 Compat` | Metal / MetalFX (`apple.metalfx`) | 1. OpenGL 封顶 `4.1`，**严禁**对需 GL `4.2+`（PCSX2）或 GLSL `430`/`4.3+`（Citra）的核心返回 OpenGL 上下文；<br>2. `--retrobox-core-worker` 必须随 `RETROBOX_VULKAN_LIBRARY` 同步向 `DYLD_FALLBACK_LIBRARY_PATH` 注入 sidecar `libMoltenVK.dylib` 所在目录，保证自行 `dlopen("libMoltenVK.dylib")` 的核心（如 PCSX2 `Vulkan` / PPSSPP）复用同一份 MoltenVK 镜像；<br>3. Cemu 原生 Metal 经 `SHM_SLOT_IOSURFACE_ID=0xFE` 零拷贝透传，`prefer_native` 走命令跟踪表 + `rb_macos_iosurface_wait_ready` 异步完成 |
| **Windows** | `Vulkan`、`OpenGL Core (按需 3.3/4.2/4.3)`、`OpenGL Compat` *(未来可选扩展 `D3D11/D3D12`)* | `wgpu` 原生优先 `DX12 > Vulkan` + `color_gl` 双纹理直呈 | WGL 启动严格探测 `wglCreateContextAttribsARB`，拒绝静默降级至 Legacy WGL 2.1；`gl_frontend` 启用双 PBO 异步回读；Win32 高精度定时 + 重叠管道事件 |
| **Linux** | `Vulkan (Mesa/NVK)`、`OpenGL Core/Compat`（动态 `libEGL.so.1`） | `wgpu`（Vulkan 双 staging 异步）+ `color_gl` 双纹理直呈 | `probe_modern_egl_context` 必须严格绑定 `EGL_OPENGL_API` 并校验 `GL_MAJOR_VERSION/MINOR_VERSION`，禁止静默退到 GLES 误导桌面 Core 选型；`gl_frontend` 启用双 PBO 异步回读 |
| **iOS (v0.3)** | `Vulkan (MoltenVK)` | Metal / MetalFX | 无桌面 OpenGL Core；无 Vulkan 仅走支持 SW 的核心 |
| **Android / HarmonyOS** | `Vulkan`（支持 `AHardwareBuffer` 零拷贝）、`OpenGL ES 3.x`（双 PBO 异步） | OpenGL ES `#version 100` FBO（14 种滤镜/UV 裁切/色彩 + `EGL_image_external` 直采）+ `source-clip-*` 回退 | Vulkan 协商优先尝试开启 `VK_ANDROID_external_memory_android_hardware_buffer`，4 槽 AHB 环经 `vkCmdCopyImage` / `vkCmdBlitImage` + `NativeSurfaceLease` 直交 Slint GLES 上屏，保留 CPU `hw_buf_pool` + AArch64 NEON 与 ADPF + `ThermalGovernor` 分级回退 |

---

## 4. 现有 26 平台 × 24 核心最优适配矩阵

> 实现真源：[`crates/retrobox-emulator/src/libretro/render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) 的 `candidates_for`、`resolve_backend` 与 `build_selection`。

### 4.1 原生纯软件核心（16 枚核心，覆盖 18 个平台）

覆盖：`nes` (`fceumm`)、`gb` (`gambatte`)、`gba` (`mgba`)、`snes` (`snes9x`)、`megadrive`/`sms`/`gg`/`segacd` (`genesis_plus_gx`)、`32x` (`picodrive`)、`pce` (`mednafen_pce`)、`arcade` (`fbneo` / `mame2003_plus`)、`atari2600` (`stella2014`)、`wonderswan` (`mednafen_wswan`)、`ngp` (`mednafen_ngp`)、`pcfx` (`mednafen_pcfx`)、`saturn` (`mednafen_saturn`)、`java` (`freej2me`)、以及 **`ps1` (`pcsx_rearmed`)**。

- **全 OS 核心侧最优解**：`Software`（`HW_RENDER_ALLOWED = false`，`ENV_GET_PREFERRED_HW_RENDER` 返回 `false`）。
- **已修复的历史缺陷**：移除了 `ps1` 误标记为 GL Profile 的旧分支，以及修复 Libretro `ENV_GET_CAN_DUPE = true` 下软渲染核心传入 `NULL` 重复帧导致 `PCSX-ReARMed` 在静态过场仅输出 `1` 帧的缺陷（现同硬件路径一样复用 `last_sw_frame`）。

### 4.2 具备硬件 / 多后端能力的核心（8 枚核心，8 个平台）

| 平台 (`核心`) | 宿主 OS | 最优候选顺序（按适配度） | 注入的核心关键选项 | 无软件兜底时的行为 |
|---|---|---|---|---|
| **`nds`** (`melonds`) | **Apple / Windows / Linux / 移动** | `Software` (`Threaded Software`)；Win/Linux 显式 `RETROBOX_NDS_BACKEND=opengl` 可选 `OpenGlCore(3,3)` | `melonds_threaded_renderer=enabled`、`melonds_opengl_renderer=disabled`、`melonds_boot_directly=enabled`、`melonds_touch_mode=Touch` | 始终安全（自带多线程 SW；Apple 端无 GL 编译时覆盖仍维持 SW） |
| **`n64`** (`mupen64plus_next`) | **桌面三端**<br>**Android / OHOS**<br>**iOS** | `VulkanParallelRdp` -> `OpenGlCore(3,3)` -> `Software`<br>`OpenGlCompat` -> `VulkanParallelRdp` -> `Software`<br>`VulkanParallelRdp` -> `Software` | • `VulkanParallelRdp`: `rdp=parallel`, `rsp=parallel`<br>• `OpenGl*`: `rdp=gliden64`, `rsp=hle`<br>• `Software`: `rdp=angrylion`, `rsp=parallel` | `Angrylion` 兜底 |
| **`psp`** (`ppsspp`) | **全平台** | `Vulkan` -> `OpenGlCompat` -> `Software` | • `Vulkan`: `ppsspp_backend=vulkan`, `software_rendering=disabled`<br>• `OpenGlCompat`: `ppsspp_backend=opengl`, `software_rendering=disabled`<br>• `Software`: `ppsspp_backend=none`, `software_rendering=enabled`, `auto_frameskip=enabled` | 软渲染 1× 兜底 |
| **`3ds`** (`citra`) | **macOS / iOS**<br>**Windows / Linux**<br>**Android / OHOS** | `Vulkan`（唯一）<br>`Vulkan` -> `OpenGlCore(4,3)`<br>`Vulkan` -> `OpenGlCompat` | `citra_graphics_api=Vulkan|OpenGL`、`citra_use_hw_shaders=enabled`、`citra_async_shaders=enabled`、`citra_layout_option=Single Screen Only`、`citra_swap_screen=Top`、`citra_use_hw_shader_cache=disabled`、双模触控启用 | **无 SW**：Apple/低 GL 环境缺 Vulkan 时返回明确诊断拒绝运行 |
| **`ps2`** (`pcsx2`) | **macOS / iOS**<br>**Windows / Linux**<br>**Android / OHOS** | `Vulkan` -> `VulkanParallelGs` -> `Software`<br>`Vulkan` -> `OpenGlCore(4,2)` -> `Software`<br>`Vulkan` -> `OpenGlCompat` -> `Software` | `pcsx2_renderer`: `Vulkan` / `paraLLEl-GS` / `OpenGL` / `Software (SW)`（macOS 严格跳过需 `4.2+` 的 OpenGL，并在工作进程注入 `DYLD_FALLBACK_LIBRARY_PATH`）；支持 `pcsx2_upscale_multiplier` 与动态 `pcsx2_anisotropic_filtering` | `Software (SW)` 兜底 |
| **`gc`** (`dolphin`) | **桌面三端**<br>**iOS**<br>**Android / OHOS** | `Vulkan` -> `OpenGlCore(3,3)`<br>`Vulkan`<br>`Vulkan` -> `OpenGlCompat` | `dolphin_renderer=Hardware`、`dolphin_emulation_speed=1.0`（防止默认 `0.0` 不限速导致随帧率加速，并与 `normalize_profile_fps` 配合消除 119.88 Hz 场频倍速） | **无 SW**：Vulkan 与 GL 3.3+ 均不可用时给出清晰诊断 |
| **`dreamcast`** (`parallel_dc`) | **桌面三端**<br>**iOS**<br>**Android / OHOS** | `Vulkan` -> `OpenGlCore(3,3)`<br>`Vulkan`<br>`Vulkan` -> `OpenGlCompat` | 通过 `ENV_GET_PREFERRED_HW_RENDER` 应答 `VULKAN` / `OPENGL_CORE` / `OPENGL` | **无 SW**：实测 core 无 CPU 渲染器；无可用 HW 上下文时明示报错 |
| **`flash`** (`ruffle`) | **macOS / iOS**<br>**Windows / Linux**<br>**Android / OHOS** | `Vulkan`（唯一；Apple GL 缺现代 compute/gles 支持）<br>`Vulkan` -> `OpenGlCore(3,3)`<br>`Vulkan` -> `OpenGlCompat` | 通过 `ENV_GET_PREFERRED_HW_RENDER` 应答 `VULKAN` / `OPENGL_CORE` / `OPENGL` | **无 SW**：无可用 HW 上下文时明示报错 |

---

## 5. 运行时探针、生命周期与覆盖规则

1. **能力探针（[`retrobox-video`](../crates/retrobox-video/src/lib.rs)）**：
   - `vulkan_hardware_usable()`：校验非软件物理设备（排除 llvmpipe / lavapipe / SwiftShader / WARP）及图形队列。
   - `vulkan_compute_usable()`：进一步校验 `supports_compute`（`ParaLLEl-RDP` 与 `ParaLLEl-GS` 门禁）。
   - `gl_core_version_supported(min_major, min_minor)`：macOS CGL 严格 4.1 上限 + `glGetIntegerv`、Windows WGL `wglCreateContextAttribsARB`、Linux EGL 严格 `EGL_OPENGL_API` + 版本验证（禁止静默回退 GLES/Legacy）。
   - **惰性执行**：仅当目标系统候选链包含对应 HW 后端时才按顺序探测，纯 2D 核心启动零额外上下文探针开销。
2. **标准 Libretro 卸载顺序（[`core.rs`](../crates/retrobox-emulator/src/libretro/core.rs)）**：
   - 严格遵循 `destroy_hw_context()`（调用 `hw.context_destroy()` 时确保底层 GPU 上下文与核心状态均存活）→ `retro_unload_game()` → `teardown_hw_frontend()`。
   - 该顺序同时满足 N64 `ParaLLEl-RDP` 的设备清理时序，以及 PPSSPP 在 `unload_game` 内部执行 `PSP_Shutdown()` 后不再被二次 `context_destroy()` 触发双重释放 `SIGSEGV` 的要求。
3. **环境变量覆盖优先级**：
   - 单系统覆盖（`RETROBOX_N64_BACKEND`、`RETROBOX_3DS_BACKEND`、`RETROBOX_PSP_BACKEND`、`RETROBOX_PS2_BACKEND`、`RETROBOX_GC_BACKEND`、`RETROBOX_DREAMCAST_BACKEND`、`RETROBOX_FLASH_BACKEND`、`RETROBOX_NDS_BACKEND`）
   - ＞ 全局覆盖（`RETROBOX_RENDER_BACKEND`：`vulkan` / `opengl` / `software` / `auto`）
   - ＞ `(platform_id, HostOs)` 最优适配候选链。

---

## 6. 未来新增核心 / 新 OS 准入规范 Checklist

向 RetroBox 引入任何新模拟器核心或新宿主 OS 时，必须在合入前完成以下 5 项检查，禁止跳过：

1. **核心能力与真值审计**：使用 `probe_hw_core_renderer_options` 与核心源码确认真实注册的选项键名与取值枚举（尤其核实是否真的包含可用 CPU 软件渲染器，禁止照抄文档猜测值）。
2. **最低图形 API 版本核验**：明确列出 core 对 Vulkan 版本 / Compute / 扩展，或 OpenGL / GLES 最低版本要求（如 `4.2` / `4.3`），填入 [`render_fit.rs`](../crates/retrobox-emulator/src/libretro/render_fit.rs) 的 `candidates_for` 与 `env_var_for` 表。
3. **跨 OS 分档策略**：分别评估 `macOS`、`Windows`、`Linux`、`iOS`、`Android`、`HarmonyOS` 五类场景的精度、帧率、驱动稳定性与能耗，写明严禁选用的路径（如 Apple 上 OpenGL > 4.1）与动态库搜索依赖（`sidecar` / `DYLD_FALLBACK_LIBRARY_PATH`）。
4. **单测 + ABI 探针**：覆盖 `render_fit` 矩阵单元测试，并在全平台 `all_bundled_cores_pass_abi_and_loader_probe` 通过动态加载与扩展名匹配检查。
5. **真实 ROM 端到端实测**：通过 `worker_boots_and_reports_optimal_hw_backend` 验证 `--retrobox-core-worker` 下帧输出、音频、`hw_backend` 遥测、切游戏与异常恢复正常，并同步更新本文档与 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md)。

---

## 7. 基线实测验收记录（2026-12-24 · macOS arm64 / Apple M5）

- **全核心 ABI 与注册选项核验**：
  - `all_bundled_cores_pass_abi_and_loader_probe`：**26 平台 / 24 枚核心 dylib** 全部通过动态加载、ABI v1 与扩展名校验。
  - `probe_hw_core_renderer_options`：实证 8 枚 HW 能力核心的精确选项定义（并据此确认 `dolphin_libretro` 仅注册 `Hardware`、`melonds_libretro.dylib` 无 `melonds_opengl_renderer`、`pcsx2_libretro.dylib` 完整枚举 6 项）。
- **生产 `--retrobox-core-worker` 隔离工作进程真实 ROM 验证（`worker_boots_and_reports_optimal_hw_backend`）**：
  - 默认最优后端（12 平台一次性全绿，耗时 `25.54s`）：
    - `Software`: `nes` (`256×224`, 121f)、`nds` (`256×384`, 121f)、`gba` (`240×160`, 121f)、`ps1` (`640×480`, 121f)、`java` (`240×320`, 121f)
    - `Vulkan`: `psp` (`480×270`, 30f)、`3ds` (`400×480`, 113f)、`dreamcast` (`640×480`, 49f)、`n64` (`640×240`, 121f)、`gc` (`640×528`, 114f)、`ps2` (`512×448`, 30f，工作进程 sidecar `DYLD_FALLBACK_LIBRARY_PATH` 下生效)、`flash` (`660×485`, 72f)
  - 降级与覆盖后端验证：
    - `RETROBOX_RENDER_BACKEND=opengl`：`psp` / `dreamcast` / `n64` (`GLideN64`) / `gc` 全部以 `OpenGL` 正常启动并持续出帧；
    - `RETROBOX_RENDER_BACKEND=software`：`psp` / `n64` (`Angrylion`) / `ps2` (`Software (SW)`) 全部以 `Software` 正常启动并出帧；
    - `RETROBOX_PS2_BACKEND=parallel-gs`：`pcsx2_boots_ps2_and_round_trips_state` 600 帧 + 即时存档往返通过（`10.41s`）。
  - 专项生命周期与回读验证：
    - `stage2_ppsspp_vulkan_context_lifecycle`、`ppsspp_boots_psp_and_round_trips_state`（Vulkan 与 OpenGL 双路）、`pcsx_rearmed_boots_ps1_and_round_trips_state`（含 SW `dupe` 帧修正）、`real_melonds_runs_video_audio_and_state`（Threaded SW）、`citra_fork_boots_3ds_and_round_trips_state` 与 `ruffle_boots_flash_and_round_trips_state`（Vulkan）均通过。
- **工作区编译与回归门禁**：
  - macOS：`CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --locked --workspace --all-targets`（0 warnings / 0 errors）、`CARGO_INCREMENTAL=0 cargo test --locked --workspace` 全量通过（29 组测试 **219 passed, 0 failed, 41 ignored**）；
  - Windows 交叉检查：`RUSTFLAGS="-D warnings" cargo xwin check --locked --workspace --all-targets --xwin-sdk-version 10.0.22621 --target x86_64-pc-windows-msvc` 通过（0 warnings / 0 errors）；
  - 文档一致性：`python3 prototype/scripts/check-docs.py`（24 份 Markdown 0 断链）。
