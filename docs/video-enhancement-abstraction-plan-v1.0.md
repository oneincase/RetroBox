# RetroBox 通用画质增强方案（超分 / 插帧）与六平台顶层抽象层设计 v1.0

> 本文档定义 RetroBox 通用画质增强子系统（超分辨率 Super Resolution + 帧生成/插帧 Frame Interpolation）的**顶层抽象架构、核心接口契约、管线排序规范与六大目标平台（macOS / Windows / Linux / iOS / Android / HarmonyOS 鸿蒙）的独立实现蓝图**。
>
> **审计声明**：本文档为纯架构与实施设计方案，不包含已交付代码声明；各抽象模块与平台具体实现需在对应 PR 完成代码落地与测试验收后，再按 [AGENTS.md](../AGENTS.md) 规范写入 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md) 与 [`final-development-plan-v1.0.md`](./final-development-plan-v1.0.md)。

---

## 1. 目标与设计范围

### 1.1 核心目标

1. **统一顶层抽象（一次编排、六端适配）**：在渲染无关、UI 无关的层次抽象出完整的超分（SR）、插帧（FI/FG）、能力探测、纹理互操作、刷新率调度与热控降级接口；**macOS、Windows、Linux、iOS、Android、HarmonyOS（鸿蒙）** 各自通过独立平台模块/后端 crate 实现，业务编排与模拟器核心零耦合。
2. **兼顾 2D 像素复古与 3D 主机画面**：针对 RetroBox 覆盖的 26 个平台（NES/SNES/GB/GBA/MD/PCE/街机等 2D 像素平台，以及 PS1/N64/PSP/DC/GC/PS2/3DS/NDS 等 3D/双屏平台），按内容语义自动分流「像素保真超分」与「空间/光流画质增强」，不破坏像素锐度与原有 CRT/LCD 着色器效果。
3. **跨硬件渲染后端与软件渲染统一接入**：同时承接软件渲染帧（CPU RGBA）、本地 Vulkan 前端（[`VulkanFrontend`](../crates/retrobox-video/src/vulkan_frontend/mod.rs)）、OpenGL/GLES 前端（[`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs)）及独立核心子进程帧（[`Remote`](../crates/retrobox-emulator/src/core_process.rs)），支持「同构原生纹理零拷贝」与「异构受控 Staging 回退」双通路。
4. **严格遵守 UI 线程纪律与端侧热功耗边界**：所有模型加载、着色器编译、纹理上传、超分及光流插帧均在专用有界后台线程 / GPU 队列完成；支持移动端低电量与热降频滞回降级、快进旁路、读档防鬼影与输入延迟保护。

### 1.2 非目标（本阶段不做）

- 本文档不修改现有 `crates/` 运行时代码，具体各平台 SDK/Shader 后端由后续对应平台任务单独实现。
- 不依赖修改游戏本体 ROM、金手指或核心 60fps 逻辑超频补丁（核心逻辑帧率保持原生步进，避免游戏加速或物理错乱）。
- 不将闭源第三方 SDK 二进制（如 NVIDIA Streamline/DLSS、Intel XeSS、华为 XEngine 专有库、高通/联发科专有组件）直接硬编进 GPL-3.0 仓库主体；遵循动态探测（`dlopen` / `LoadLibrary` / Weak-link）或系统框架调用策略。

---

## 2. RetroBox 现有画面链路与结构性缺口

基于当前工作区代码实测基线，RetroBox 的帧流向如下：

```text
LibretroCore / Remote 子进程
  ├── 软件帧 (RGB565 / XRGB8888 / RGBA8) ──► frame_to_rgba + SET_ROTATION
  ├── Vulkan 硬件帧 (VkImage) ─────────────► vulkan_frontend::readback_current (CPU 回读)
  └── OpenGL 硬件帧 (FBO) ─────────────────► glReadPixels (CPU 回读)
          │
          ▼  SimThread (retrobox-sim 后台线程，有界队列容量 3)
  Runtime::tick_raw() / tick_frame()
          │
          ▼  16ms Slint UI Timer (crates/retrobox-app/src/bindings.rs)
  Display::send() ──► retrobox_video::graphics::spawn_worker() (1 个 wgpu Compute / CPU 线程)
          │                 └─ display.wgsl: 双线性/最近邻 + Scanline/CRT/LCD
          ▼
  Display::show() ──► image_from_rgba() 拷贝至 Slint SharedPixelBuffer ──► AppWindow
```

现有链路在引入通用**超分**与**插帧**时存在四处关键缺口：

| 维度 | 当前实现 | 引入超分/插帧后的瓶颈与缺口 |
|---|---|---|
| **算法维度** | [`display.wgsl`](../crates/retrobox-video/src/graphics/display.wgsl) 仅提供最近邻/双线性缩放 + 4 种轻量显示滤镜 | 无法消除 3D 低内部分辨率锯齿/模糊（如 N64/PS1/PSP 1×–2×），亦无 2D 边缘感知超分（xBRZ/ScaleFX）与时域帧生成 |
| **帧率与传递** | [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) 以 ~16ms 定时轮询，每帧 CPU `SharedPixelBuffer` 重建上传 | 60→120fps / 30→60fps 插帧若每次走 CPU 回读 + Slint `SharedPixelBuffer` 上传，4K/1080p 内存带宽与功耗不可接受；且 Slint 16ms 固定轮询会吞掉 120Hz 插入帧 |
| **时序语义** | `SimFrame` 仅携带像素、宽高、宽高比与音频；重复帧发 `width=0, height=0` 仅传音频 | 缺少单调帧序号、精确显示时间戳 `pts_ns`、真实有效帧变化识别（去重）与读档/切图历史重置标记 `reset_epoch`，无法正确驱动光流插帧 |
| **平台适配** | [`vulkan_platform/mod.rs`](../crates/retrobox-video/src/vulkan_platform/mod.rs) 仅有 Vulkan loader 搜索，[`retrobox-platform`](../crates/retrobox-platform/src/lib.rs) 尚未覆盖显示增强、VSync/刷新率与热控 | 缺少对 macOS/iOS MetalFX、Windows DirectSR/FSR3、Linux Vulkan FSR3、Android SGSR/AFME、HarmonyOS XEngine 的统一抽象与热状态反馈端口 |

---

## 3. 核心架构决策与管线设计

### 3.1 严格渲染阶段排序（Pipeline Stage Ordering）

插帧与复古滤镜的顺序**不可颠倒**。若先叠加 CRT 扫描线/孔径格栅或 LCD 网格再做光流插帧，静态高频网格线会被误判为静止纹理并撕裂运动物体的边界，产生严重闪烁鬼影。因此所有后端必须遵循统一的 5 阶段管线：

```text
[Stage 0] 源帧规整与节律分析 (Source Normalize & Cadence)
   │  • 像素解包与 SET_ROTATION 转正、有效裁剪 (crop)
   │  • 重复帧去重 (Duplicate Suppression) 与真实内容帧率识别 (20/24/30/50/60 Hz)
   │  • 场景切换检测 (Scene-Cut) 与读档/重置 epoch 校验
   ▼
[Stage 1] 超分辨率 Pass (Super Resolution — 干净游戏画面域)
   │  • Pixel2D 内容：xBRZ / ScaleFX / OmniScale / Lanczos-CAS
   │  • Render3D 内容：MetalFX / DirectSR / FSR / SGSR / XEngine (Spatial 或 Temporal)
   │  • DualScreen (NDS/3DS)：分屏保护裁剪，阻止跨屏边缘采样泄漏
   ▼
[Stage 2] 帧生成 / 插帧 Pass (Frame Interpolation — 无滤镜超分域)
   │  • 仅在 speed == 1× 且非暂停/非低延迟豁免时启用
   │  • 基于 (PrevKeyFrame, CurrKeyFrame, alpha ∈ (0,1)) 生成中间帧
   │  • 场景切换 / epoch 变化 / 帧超时：自动退化为最近关键帧输出，绝不强行混合鬼影
   ▼
[Stage 3] 复古显示掩膜与几何合成 (Retro Post-Mask & Viewport)
   │  • 沿用 display.wgsl 语义：Scanlines / CRT 孔径格栅 / LCD 子像素网格 / 色域与锐化
   │  • 在目标展示分辨率与最终展示帧率下执行，保证扫描线与 LCD 像素格绝对静止锐利
   ▼
[Stage 4] 呈现调度与交换链输出 (Present Scheduler & Surface)
      • 通路 A（目标零拷贝）：原生 Swapchain / MetalLayer / SurfaceView / XComponent 按 VSync/LTPO 输出
      • 通路 B（兼容回退）：受控低频预览或无原生表面时回传 Slint Texture / SharedPixelBuffer
```

### 3.2 内容语义分类路由（Content-Class Routing）

基于 [`crates/retrobox-domain/src/platform/profiles.rs`](../crates/retrobox-domain/src/platform/profiles.rs) 的 26 个平台档案，默认画质增强策略应按内容类型自动差异化：

| 内容分类 (`ContentClass`) | 典型平台 | 默认超分策略 | 默认插帧策略 | 关键保护约束 |
|---|---|---|---|---|
| `Pixel2D` | NES, SNES, GB/GBC, GBA, MD, PCE, SMS, GG, Atari2600, WS, NGP, 街机 2D | **像素边缘感知超分**（xBRZ / ScaleFX / 整数+CAS） | 默认关闭（可选开启，强调输入零延迟） | 禁止使用易糊化 1px 像素文字的盲目通用双三次/AI 降噪 |
| `Render3D` | PS1, N64, PSP, Dreamcast, GameCube, PS2, 3DS（单屏视图） | **平台通用超分**（MetalFX / DirectSR / FSR / SGSR / XEngine） | 20/30fps 游戏可自动升频至 60fps；60fps 可升至 120fps | 支持可选深度/运动矢量挂钩；默认仅凭 RGB 也可运行 |
| `DualScreen` | NDS, 3DS（上下双屏布局） | 同上，但启用分屏保护边界 | 仅按分屏区域独立估计运动 | 保持 NDS 比例/裁剪锁定与下屏触摸坐标映射精确性 |
| `VectorOrMixed` | Flash (Ruffle), J2ME (FreeJ2ME) | 轻量锐化上采样（FSR1 / CAS） | 默认关闭 | 矢量与 UI 混排文字防止振铃伪影 |

### 3.3 音画同步、延迟预算与快进规则

1. **音频与核心步进完全解耦**：
   `SimThread` 的帧率节拍和 [`AudioOutput`](../crates/retrobox-emulator/src/runtime.rs) 采样流**永远锁定原生核心频率**（如 59.94Hz / 30Hz / 32768Hz / 44100Hz）。插帧仅在视觉呈现侧于相邻关键帧时间区间 `[pts_prev, pts_curr]` 内生成展示帧，绝不修改核心运行速率或音频重采样倍率。
2. **输入延迟预算与提示**：
   - 双帧内插（`Prev + Curr -> Interp(0.5)`）在理论上必然引入 **0.5 ~ 1.0 个源帧周期** 的显示延迟（60fps 源约 +16.6ms；30fps 源约 +33.3ms）。
   - 顶层抽象必须提供 `LatencyPolicy::LowLatencyBypass` 模式：超分保持开启（近乎零帧延迟），插帧旁路关闭；并在 UI 说明「插帧会增加约 1 帧操作延迟，格斗/音游建议关闭」。
3. **快进、暂停与预览**：
   - `speed > 1×`（[`SimCmd::SetSpeed`](../crates/retrobox-emulator/src/sim_thread.rs)）时：自动旁路插帧（不浪费算力插补快进丢弃帧），超分视负载降档或旁路。
   - 暂停或打开 [`GfxOverlay`](../crates/retrobox-ui/ui/pages/gfx_overlay.slint) 调参面板时：冻结时间步进，**保持 Stage 1 超分与 Stage 3 滤镜实时生效**，使「按住 X 对比原图」准确对比「原生输出 vs 超分+滤镜结果」。

### 3.4 双呈现通路与线程模型（严格遵守 UI 线程红线）

按照 [AGENTS.md](../AGENTS.md) **UI 线程纪律**，Slint UI 线程禁止任何同步 GPU 等待、fence 阻塞、大内存批量拷贝与着色器/模型初始化。系统采用三层有界异步线程模型：

```text
┌─────────────────────────┐     有界帧队列 (cap=3)     ┌──────────────────────────────────┐
│ retrobox-sim 模拟线程    │ ─────────────────────────► │ retrobox-enhance 增强工作线程 (1)  │
│ • retro_run / HW 渲染   │   FramePacket + pts_ns     │ • Cadence 去重 + SceneCut 检测    │
│ • 音频推入 AudioOutput   │   + reset_epoch            │ • 持有选定平台 SuperRes/FrameGen   │
└─────────────────────────┘                            │ • 运行 Stage 1 → 2 → 3 GPU Pass  │
                                                       └──────────────┬───────────────────┘
                                                                      │
                        ┌─────────────────────────────────────────────┴────────────────────┐
                        ▼ 通路 A（高刷零拷贝，120Hz/VRR 主力）                              ▼ 通路 B（兼容回退）
         ┌────────────────────────────────────────┐                    ┌──────────────────────────────────────┐
         │ 平台 NativePresenter 子表面/Underlay    │                    │ 有界输出槽 (cap=1, generation 去重)    │
         │ • 独立 VSync / DisplayLink 驱动        │                    │ • 仅 UI 需要预览或无原生表面时回读     │
         │ • 透明 Slint HUD 叠层（不拷贝视频帧）    │                    │ • upgrade_in_event_loop 轻量提交     │
         └────────────────────────────────────────┘                    └──────────────────────────────────────┘
```

- **通路 A（Native Underlay + 透明 Slint HUD）**：面向全屏/游玩态与高刷插帧（120Hz ProMotion、Windows/Linux VRR、Android `SurfaceView`、鸿蒙 `XComponent`）。视频帧全程停留在 GPU 显存中，按显示器刷新率由平台 `PresentScheduler` 直接 Flip/Present，Slint 仅渲染透明顶栏、虚拟手柄与暂停菜单层。
- **通路 B（Managed Host/Shared Texture）**：面向桌面无边框窗体混排、截图抓取、[`GfxOverlay`](../crates/retrobox-ui/ui/pages/gfx_overlay.slint) 实时小窗预览及尚未接入原生子表面的平台，继续使用带 `generation` 过期丢弃机制的 `VideoSurface` / `Image` 桥接。

---

## 4. 顶层抽象层架构与 Workspace 归属

### 4.1 Workspace 模块边界规划

沿用 [`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md) 的无环依赖架构，建议按如下层次切分：

```text
crates/
├── retrobox-domain/
│   └── src/video_enhance.rs          # [纯领域/零依赖] EnhanceOptions, ContentClass, QualityPreset 等可序列化配置与枚举
├── retrobox-video/
│   ├── src/enhance/
│   │   ├── mod.rs                    # 顶层抽象总出口与架构文档内联
│   │   ├── caps.rs                   # TargetPlatform, BackendId, EnhancementCaps, FeatureFlags
│   │   ├── resource.rs               # FramePayload, NativeTextureHandle, SyncPrimitive, TexturePool
│   │   ├── traits.rs                 # EnhancementBackend, SuperResPass, FrameInterpPass, PlatformEnhancementHost
│   │   ├── pipeline.rs               # EnhancementPipeline (Stage 0-3 编排、worker 驱动、generation 控制)
│   │   ├── cadence.rs                # CadenceTracker (重复帧抑制、真实 FPS 推断、相位 alpha 计算)
│   │   ├── scene_cut.rs              # SceneCutDetector (帧间直方图/SAD 突变检测与历史重置)
│   │   ├── thermal.rs                # ThermalGovernor (带滞回冷却的多档功耗/热控自动降级状态机)
│   │   └── registry.rs               # BackendRegistry (平台优先级链与动态回退决策)
│   └── src/enhance/portable/         # 全平台通用 wgpu Compute 兜底实现 (FSR 1.0, xBRZ, 轻量光流 MCFI) + CPU 基线
├── retrobox-video-apple/             # [独立平台 crate 或 feature 模块] macOS + iOS (Metal / MetalFX / DisplayLink)
├── retrobox-video-windows/           # [独立平台 crate] Windows (DirectSR / DX12 / FSR3 / 可选 Streamline)
├── retrobox-video-linux/             # [独立平台 crate] Linux Desktop (Vulkan Compute FSR3 / DMA-BUF / Wayland VRR)
├── retrobox-video-android/           # [独立平台 crate] Android (Vulkan-GLES / SGSR / ARM ASR / AFME / AHardwareBuffer / ADPF)
└── retrobox-video-ohos/              # [独立平台 crate] HarmonyOS / OpenHarmony (XEngine / OH_NativeBuffer / OH_NativeVSync)
```

> **选型说明**：将六大平台的原生实现拆为独立平台 crate（或 `retrobox-platform` 下严格受 `cfg` 隔离的后端模块）由 `retrobox-app` 在组合根（`AppContext::assemble`）按目标平台注册进 `BackendRegistry`：
> - **优点**：各平台独立演进与绑定系统 SDK（如 Apple Objective-C/Metal、Windows `windows-rs`/DirectSR、Android `ndk` JNI、HarmonyOS `ohos-rs`/XEngine C-API），互不污染 `Cargo.lock` 依赖与交叉编译工具链，同时保持 `retrobox-video` 纯 Rust 跨平台可测。

### 4.2 Rust 目标平台识别规范（含鸿蒙编译区分）

**关键工程约束**：在 Rust `rustc` target triple 中，HarmonyOS NEXT / OpenHarmony（`aarch64-unknown-linux-ohos`）的 `target_os` 为 `"linux"` 而非 `"ohos"`，必须依赖 `target_env = "ohos"` 区分桌面 Linux 与鸿蒙！顶层抽象的平台枚举与注册条件严格按以下规范编译隔离：

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetPlatform {
    MacOs,
    Windows,
    Linux,
    Ios,
    Android,
    HarmonyOs,
}
```

| 目标平台 | Rust 条件编译属性 (`#[cfg(...)]`) | 典型 Target Triple |
|---|---|---|
| macOS | `target_os = "macos"` | `aarch64-apple-darwin` / `x86_64-apple-darwin` |
| Windows | `target_os = "windows"` | `x86_64-pc-windows-msvc` / `aarch64-pc-windows-msvc` |
| Linux 桌面 | `all(target_os = "linux", not(target_env = "ohos"))` | `x86_64-unknown-linux-gnu` / `aarch64-unknown-linux-gnu` |
| iOS | `target_os = "ios"` | `aarch64-apple-ios` / `aarch64-apple-ios-sim` |
| Android | `target_os = "android"` | `aarch64-linux-android` / `armv7-linux-androideabi` |
| 鸿蒙 (HarmonyOS) | `all(target_os = "linux", target_env = "ohos")` | `aarch64-unknown-linux-ohos` |

---

## 5. 顶层抽象层核心契约设计

以下 Rust 接口契约为所有六大平台实现的统一准绳。所有 Trait 对象必须满足 `Send`（由独立增强工作线程独占运行）且不暴露任何 UI 框架或具体 OS 私有头文件类型。

### 5.1 配置契约与向后兼容模型

```rust
/// 超分目标模式（与图形 API 解耦，可序列化存入 display-v1.json）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SuperResMode {
    /// 随平台默认与内容类型自动决策（Pixel2D -> PixelArt，Render3D -> 平台首选超分）
    #[default]
    Auto,
    /// 关闭超分（退回 Stage 3 原始采样 + 滤镜）
    Off,
    /// 像素艺术边缘保真超分（xBRZ / ScaleFX / OmniScale）
    PixelArt,
    /// 通用空间超分（MetalFX Spatial / FSR 1.0 / SGSR / XEngine Spatial）
    Spatial,
    /// 质量优先超分（DirectSR / MetalFX Temporal / FSR 2+ / Neural SR，若可用否则回退 Spatial）
    Quality,
}

/// 超分倍率 / 质量档位
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SuperResQuality {
    UltraQuality, // ~1.3x（或原生抗锯齿增强）
    #[default]
    Quality,      // ~1.5x
    Balanced,     // ~1.7x
    Performance,  // 2.0x+（移动端/低功耗优先）
    TargetOutput, // 直接放大至当前窗口/屏幕目标视口尺寸
}

/// 插帧模式
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FrameGenMode {
    #[default]
    Off,
    /// 固定 2×（30->60 或 60->120，视屏幕上限而定）
    Fixed2x,
    /// 自适应匹配显示器原生高刷上限（如 20/30->60、60->120、VRR 区间内最大整数倍）
    MatchDisplayHz,
}

/// 延迟与功耗策略
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LatencyPolicy {
    #[default]
    Standard,
    /// 竞技/格斗/音游模式：允许超分，自动旁路插帧以保证零额外帧缓存延迟
    LowLatencyBypass,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ThermalPolicy {
    #[default]
    AutoAdapt, // 允许 ThermalGovernor 在 Serious/Critical 时动态降档
    Locked,    // 尽量维持用户档位（桌面插电场景）
    BatterySaver,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EnhanceOptions {
    pub super_res: SuperResMode,
    pub quality: SuperResQuality,
    pub sharpness: u32, // 0..=100 (RCAS / CAS 锐化强度)
    pub frame_gen: FrameGenMode,
    pub latency_policy: LatencyPolicy,
    pub thermal_policy: ThermalPolicy,
    /// "auto" 或指定 backend_id（如 "apple.metalfx" / "portable.wgpu"）用于排障与回归
    pub backend_override: Option<String>,
}
```

**兼容策略**：在 [`retrobox_video::graphics::Options`](../crates/retrobox-video/src/graphics.rs) 中以 `#[serde(default)] pub enhance: EnhanceOptions` 嵌入（或同级平铺默认值），确保历史 `display-v1.json` 配置文件无需迁移即可无损反序列化。

### 5.2 帧资源与零拷贝互操作抽象

为同时覆盖「CPU RGBA 软件核心」「Vulkan 核心」「GL/GLES 核心」「OS 原生 Surface」，抽象层定义不透明帧载荷与显式同步契约：

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelLayout {
    Rgba8Unorm,
    Bgra8Unorm,
    Rgba16Float, // 移动端 FP16 / HDR 管线中间缓冲优先格式
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentClass {
    Pixel2D,
    Render3D,
    DualScreen { split_y_px: u32, gap_px: u32 },
    VectorOrMixed,
}

/// 平台原生 GPU 资源不透明句柄（跨后端零拷贝桥接核心）
#[derive(Debug)]
pub enum NativeTextureHandle {
    /// macOS / iOS: `id<MTLTexture>` / `IOSurfaceRef`（由平台后端负责 retain/release）
    AppleMetal { mtl_texture_ptr: usize, io_surface_ptr: usize },
    /// Windows: `ID3D12Resource*` 或共享 NT Handle
    WindowsDx12 { d3d12_resource_ptr: usize, shared_nt_handle: usize },
    /// Linux / Windows / Android / OHOS: Vulkan 图像句柄与布局
    VulkanImage {
        vk_image: u64,
        vk_image_view: u64,
        vk_format: i32,
        vk_layout: i32,
        queue_family: u32,
    },
    /// Android: `AHardwareBuffer*`（零拷贝贯通 Vulkan / EGLImage / 厂商 SDK / SurfaceView）
    AndroidHardwareBuffer { ahb_ptr: usize },
    /// HarmonyOS: `OH_NativeBuffer*`（零拷贝贯通 Vulkan / EGLImage / XEngine / XComponent）
    OhosNativeBuffer { oh_buffer_ptr: usize },
    /// Linux: DMA-BUF 文件描述符
    LinuxDmaBuf { fd: i32, drm_fourcc: u32, modifier: u64 },
}

/// 跨队列/跨 API 显式同步原语（避免隐式卡顿或竞态撕裂）
#[derive(Debug, Default)]
pub struct SyncContract {
    /// 消费端在读取输入纹理前必须等待的信号（如 VkSemaphore / MTLSharedEvent / SyncFence fd）
    pub wait_handle: Option<u64>,
    pub wait_value: u64,
    /// 生产端完成后发出的完成信号
    pub signal_handle: Option<u64>,
    pub signal_value: u64,
}

/// 输入/输出帧描述符
pub enum FramePayload {
    /// 通用 CPU 缓冲（兼容现有 SimFrame 与 Remote worker）
    CpuBuffer {
        data: std::sync::Arc<Vec<u8>>,
        width: u32,
        height: u32,
        stride_bytes: u32,
        layout: PixelLayout,
    },
    /// 平台 GPU 纹理句柄（零拷贝首选）
    GpuTexture {
        handle: NativeTextureHandle,
        width: u32,
        height: u32,
        layout: PixelLayout,
        sync: SyncContract,
    },
}

/// 帧时序与辅助元数据（驱动去重、场景突变、运动矢量与分屏保护）
#[derive(Clone, Debug)]
pub struct FrameMeta {
    pub frame_seq: u64,         // SimThread 单调递增序列号
    pub reset_epoch: u64,       // 读档/重启/换碟/切游戏时递增，强制清除光流/时域历史
    pub pts_ns: u64,            // 核心标称呈现时间戳
    pub nominal_fps: f32,       // 核心标称帧率 (e.g. 59.94, 50.0, 30.0)
    pub speed_multiplier: u32,  // 当前快进倍率 (1..=4)
    pub content_class: ContentClass,
    pub aspect_ratio: f32,
    pub crop_px: u32,
    /// 可选：若 3D 硬件核心未来导出 Depth / MotionVector 纹理，则传入供 Temporal SR / 精插帧使用
    pub aux_depth: Option<u64>,
    pub aux_motion_vectors: Option<u64>,
}
```

**互操作降级规则**：
- 若上游产出的 `FramePayload` 与下游选中后端支持同一 `NativeTextureHandle` 家族（如 `AppleMetal` ↔ `MetalFX`，`AndroidHardwareBuffer` ↔ `SGSR/AFME`，`OhosNativeBuffer` ↔ `XEngine`），执行**零拷贝 GPU 传递**。
- 若上游为 `CpuBuffer`（如软件核心 FCEUmm/mGBA/Snes9x 或跨进程 `Remote` worker），后端自动使用预分配环形纹理池（Ring Buffer ≥ 3 槽）执行**异步非阻塞 Staging 上传**，绝不在热路径重建纹理对象。

### 5.3 核心 Trait 抽象（工厂 / 超分 / 插帧 / 平台宿主）

采用接口隔离原则拆分为四个职责正交的 Trait：

```rust
#[derive(Debug, thiserror::Error)]
pub enum EnhanceError {
    UnsupportedPlatform(&'static str),
    CapabilityMissing(String),
    DeviceLost(String),
    InvalidDimensions { width: u32, height: u32 },
    BackendFailure(String),
}

/// 后端能力快照（用于 UI 选项过滤、状态徽章展示与降级路由）
#[derive(Clone, Debug)]
pub struct EnhancementCaps {
    pub backend_id: &'static str,
    pub display_name: &'static str,
    pub platform: TargetPlatform,
    pub supported_sr_modes: Vec<SuperResMode>,
    pub supports_frame_gen: bool,
    pub supports_temporal_aux: bool, // 是否可消费 Depth/MV
    pub supports_zero_copy: bool,
    pub prefers_fp16: bool,
    pub max_input_extent: [u32; 2],
    pub max_output_extent: [u32; 2],
    /// 优先级评分（同平台多后端排序，如 MetalFX=100, PortableWGPU=30）
    pub priority: u32,
}

/// 1) 后端工厂 Trait：每个平台实现至少一个具体实例，启动期注册进 BackendRegistry
pub trait EnhancementBackend: Send + Sync {
    fn backend_id(&self) -> &'static str;
    fn platform(&self) -> TargetPlatform;

    /// 运行时探测（不可阻塞 UI；必须安全处理驱动缺失/系统版本过旧）
    fn probe_capabilities(&self) -> Result<EnhancementCaps, EnhanceError>;

    fn create_super_res(
        &self,
        spec: &SuperResInputSpec,
        options: &EnhanceOptions,
    ) -> Result<Box<dyn SuperResPass>, EnhanceError>;

    fn create_frame_interp(
        &self,
        spec: &FrameInterpInputSpec,
        options: &EnhanceOptions,
    ) -> Result<Box<dyn FrameInterpPass>, EnhanceError>;

    /// 可选：提供直接绑定平台原生窗口/层的零拷贝呈现器（通路 A）
    fn create_native_presenter(
        &self,
        _surface: &PlatformWindowBinding,
    ) -> Result<Box<dyn NativePresenter>, EnhanceError> {
        Err(EnhanceError::CapabilityMissing("native presenter not provided".into()))
    }
}

/// 2) 超分辨率 Pass Trait
pub trait SuperResPass: Send {
    fn backend_id(&self) -> &'static str;

    /// 分辨率、旋转方向或画质档位变化时调用；在此阶段预分配中间缓冲，禁止每帧 alloc
    fn reconfigure(&mut self, spec: &SuperResInputSpec, options: &EnhanceOptions) -> Result<(), EnhanceError>;

    /// 执行超分；input 与 output 为槽位借用视图
    fn upscale(
        &mut self,
        input: &FramePayload,
        meta: &FrameMeta,
        output: &mut FrameTarget,
    ) -> Result<PassMetrics, EnhanceError>;

    /// 清空时域累积历史（读档/切游戏/场景突变时触发）
    fn reset_history(&mut self);
}

/// 3) 帧生成 / 插帧 Pass Trait
pub trait FrameInterpPass: Send {
    fn backend_id(&self) -> &'static str;

    fn reconfigure(&mut self, spec: &FrameInterpInputSpec, options: &EnhanceOptions) -> Result<(), EnhanceError>;

    /// 提交新的唯一关键帧（已经过 CadenceTracker 去重）
    fn push_keyframe(&mut self, frame: &FramePayload, meta: &FrameMeta) -> Result<(), EnhanceError>;

    /// 在最近两个关键帧之间生成归一化相位 alpha ∈ (0.0, 1.0) 的中间帧
    /// 支持 2× (0.5)、3× (0.33/0.67)、任意 VRR 显示器相位对齐
    fn generate_intermediate(
        &mut self,
        alpha: f32,
        output: &mut FrameTarget,
    ) -> Result<PassMetrics, EnhanceError>;

    /// 必须释放/失效全部引用帧（场景跳变、读档、暂停恢复、DeviceLost 时调用）
    fn reset_history(&mut self);
}

/// 4) 平台宿主环境端口（由各 OS 壳/平台层单独实现并注入 Pipeline）
pub trait PlatformEnhancementHost: Send + Sync {
    /// 查询当前显示屏物理刷新率及支持的自适应刷新范围（如 [24.0, 120.0]）
    fn display_refresh_range(&self) -> RefreshRange;

    /// 向操作系统建议目标呈现帧率（iOS CADisplayLink / Android setFrameRate / OHOS ExpectedFrameRateRange）
    fn set_preferred_frame_rate(&self, range: RefreshRange);

    /// 获取当前设备热压力与电源状态
    fn thermal_status(&self) -> ThermalLevel;
    fn power_mode(&self) -> PowerMode;

    /// 轮询/消费前后台、Surface 尺寸变化或设备丢失生命周期事件
    fn drain_lifecycle_events(&self) -> Vec<PlatformLifecycleEvent>;
}
```

### 5.4 核心内部机制：节律去重、场景突变检测与热控状态机

#### A. `CadenceTracker`（重复帧抑制与动态步距）
许多 3D 核心（如 N64/PS1/PSP 部分锁 20/30fps 游戏）仍以 60Hz 节拍调用 `retro_run` 并输出像素完全一致的相邻帧。若直接送入插帧器会导致 `Prev == Curr`、光流为零、输出仍旧卡在 30fps：
1. 对输入帧采用 **低开销快速指纹**（采样 8×8 网格均匀分布像素的 xxHash/FNV1a + 中心/HUD 抽样，耗时 < 20µs CPU 或在 GPU Copy Pass 顺带计算差异归约）。
2. 若当前帧与上一关键帧指纹完全一致且 `reset_epoch` 未变，标记为 `DuplicateFrame`：**不推入 `FrameInterpPass::push_keyframe`**，而是延长当前有效关键帧周期估计 `effective_frame_interval_ns`。
3. 连续观察 4–8 个唯一关键帧周期后，自动锁定真实游戏帧率（如 `20fps`、`24fps`、`30fps`、`50fps`、`60fps`），配合 `PlatformEnhancementHost::display_refresh_range()` 计算目标输出调度表：
   - 例如：30fps 源 + 60Hz 屏 → 输出序列 `[K_n, Interp(0.5), K_{n+1}]`；
   - 30fps 源 + 120Hz 屏 → 输出序列 `[K_n, Interp(0.25), Interp(0.50), Interp(0.75), K_{n+1}]`（或受热控限制为 60Hz：`2×` 省电模式）；
   - 60fps 源 + 120Hz 屏 → 输出序列 `[K_n, Interp(0.5), K_{n+1}]`。

#### B. `SceneCutDetector`（防鬼影与闪屏保护）
- 在估算光流前，计算下采样缩略图（如 32×18 luma）的归一化直方图差 / SAD 突变率，或直接消费上层 `FrameMeta::reset_epoch` 变更。
- 当 `reset_epoch` 变更（读档、切游戏、切碟、重开）或画面发生硬切（SAD > 阈值且大面积色彩分布跳变）时：
  立即调用 `reset_history()`，当前过渡拍直接复制关键帧，禁止将旧场景残影涂抹到新场景。
- 识别经典复古「受击闪烁 / 隔帧透明」（NES/SNES 常见 Sprite 30Hz 闪烁技巧）：若检测到周期性单帧交替闪烁而非全局镜头移动，光流抑制置信度降低并回退局部混合保护，避免人物边缘被撕裂。

#### C. `ThermalGovernor`（滞回降级与功耗保护）
针对移动端（iOS/Android/鸿蒙）及笔记本电池模式建立 4 级滞回状态机：

```text
[Tier 0: Full]         超分 (Quality/Spatial) + 插帧 (MatchDisplayHz / 2x)
    │  (触发条件: Thermal::Fair 持续 >10s 或 帧耗时连续 > 预算 85%)
    ▼
[Tier 1: SrOnly]       保留超分 (Spatial) + 降频至原生帧率 (关闭插帧)
    │  (触发条件: Thermal::Serious 或 LowPowerMode 开启)
    ▼
[Tier 2: Lightweight]  超分降档为轻量 CAS/FSR1-Fast/Bilinear + 关闭插帧
    │  (触发条件: Thermal::Critical 或 连续超时丢帧)
    ▼
[Tier 3: SafeBaseline] 回退现有 wgpu / CPU 最小显示管线 (零增强开销)
```

- **滞回升档**：必须等待温度回落到下一安全级且稳定冷却 `>= 20 秒` 才允许向上恢复一档，防止在热阈值边缘反复震荡引起画面突然抖动或闪烁。

### 5.5 跨平台通用兜底后端（Portable Fallback: `portable.wgpu` & `portable.cpu`）

在任何平台尚未接入原生专有 SDK、或者硬件不支持（如老旧 Intel Mac、无 DirectSR 的 Win10、无 XEngine 的社区 OpenHarmony 开发板、CI 无头测试环境）时，顶层 `BackendRegistry` 自动兜底选用 `retrobox-video` 内置的通用后备引擎：
- **通用 GPU 计算管线 (`wgpu 0.20` Compute Shader)**：
  - **2D 超分**：WGSL 实现 `xBRZ-2x/4x` 或 `ScaleFX-Lite`（适合像素风）。
  - **3D 空间超分**：WGSL 实现 **FSR 1.0 (EASU 边缘自适应空间上采样 + RCAS 鲁棒对比度自适应锐化)**（基于 MIT 开源算法语义重写为 WGSL，6 端原生 Metal/DX12/Vulkan/GLES 全覆盖）。
  - **通用轻量插帧**：WGSL 实现 **半分辨率金字塔块匹配光流 + 双向置信度遮挡修复（MCFI）**，作为不支持原生插帧 SDK 设备的可选基础插帧路径（低性能设备可默认探测标为 `LowPerf` 不默认开启）。
- **纯 CPU 基线 (`portable.cpu`)**：沿用并扩展 [`gpu::cpu::render`](../crates/retrobox-video/src/graphics/gpu.rs) 保障 CI 单元测试与极端无 GPU 环境可启动、可对比。

---

## 6. 六大目标平台独立实现方案

每个平台作为独立的实现模块/crate 接入 `EnhancementBackend` 与 `PlatformEnhancementHost`，以下逐一给出技术栈、接口映射、内存与同步模型及交付约束。

### 6.1 macOS（`target_os = "macos"`）

- **图形底层与前端对接**：
  - 原生 Metal (`MTLDevice` / `MTLCommandQueue`)，同时承接现有 MoltenVK 后端（[`vulkan_platform/macos.rs`](../crates/retrobox-video/src/vulkan_platform/macos.rs)）与 GL 前端（[`gl_frontend/mod.rs`](../crates/retrobox-video/src/gl_frontend/mod.rs)）。
- **超分辨率实现**：
  - **主力 (`apple.metalfx`)**：`MetalFX.framework` 中的 `MTLFXSpatialScaler`（macOS 13+ Apple Silicon 与受支持 GPU），支持空间超分与色彩处理；若未来 3D 核心输出 Depth/MV，可扩展 `MTLFXTemporalScaler`。
  - **2D / 兜底**：Metal Compute 编写的 `xBRZ` / `FSR 1.0`（当 `MTLFXSpatialScalerDescriptor.supportsDevice` 返回 false 时，如旧款 Intel Mac / 虚拟机 GPU）。
- **插帧实现**：
  - **高版本优先**：运行期探测 `MTLFXFrameInterpolator`（macOS 26+ / Metal 4 受支持机型）并接入关键帧与 `alpha` 调度。
  - **macOS 13–15 通用实现**：Metal Compute 半分辨率金字塔光流 + `MPSImage` / 双向运动补偿 Warp（Apple Silicon Unified Memory 下延迟极低）。
- **纹理零拷贝路径**：
  - MoltenVK 与 Metal 间通过 `VK_EXT_metal_objects` (`vkExportMetalObjectsEXT`) 直接提取 `MTLTexture` 指针；OpenGL Core 路径通过 `IOSurface` 绑定 `CGLTexImageIOSurface2D` 与 `newTextureWithDescriptor:iosurface:plane:` 零拷贝共享。
- **刷新率与热控宿主**：
  - 通过 `NSScreen.maximumFramesPerSecond`（ProMotion MacBook Pro 支持 120Hz）与 `CVDisplayLink` / `CADisplayLink`（macOS 14+）对齐呈现节拍。
  - 读取 `NSProcessInfo.processInfo.thermalState` 映射为 `ThermalLevel`（Nominal / Fair / Serious / Critical）。
- **打包与系统兼容约束**：
  - `MetalFX.framework` 必须采用 **Weak-Linking（弱链接）** + 运行时 `NSClassFromString` / `@available` 检测，保证打包后的 `RetroBox.app` 在旧版 macOS 上绝不因 dyld symbol missing 崩溃。

### 6.2 Windows（`target_os = "windows"`）

- **图形底层与前端对接**：
  - 主力 Direct3D 12（`windows` crate），辅以原生 Vulkan 1.2/1.3（承接 PPSSPP / Dolphin / Citra 的 Vulkan 后端）。
- **超分辨率实现**：
  - **首选统一入口 (`win.directsr`)**：**Microsoft DirectSR**（Windows 11 + DirectX 12 Agility SDK）。由操作系统与显卡驱动自动路由至 **NVIDIA DLSS Super Resolution**、**Intel XeSS** 或 **AMD FSR 2/3**，应用端只需维护一套 DirectSR 接口！
  - **次选跨卡开源入口 (`win.fsr`)**：**AMD FidelityFX SDK（FSR 1.0 / FSR 3 Upscaler，MIT 许可）**，覆盖 Windows 10 或未提供 DirectSR 驱动的老卡（NVIDIA / AMD / Intel 全兼容）。
  - **可选独立插件 (`win.streamline`)**：通过独立动态加载（`LoadLibraryW` 检测用户系统/可选插件目录下的 `sl.interposer.dll`）按需启用原生 DLSS / XeSS，不随主仓库静态打包专有二进制。
- **插帧实现**：
  - **主力 (`win.fsr3_fg`)**：**AMD FidelityFX Optical Flow + Frame Interpolation (FSR 3.x)** DX12 / Vulkan Compute 管线——开源 MIT 许可且不限制显卡厂商，可直接在 GTX/RTX/Radeon/Arc 上跑通插帧。
  - **可选增强**：若支持并检测到 NVIDIA Streamline DLSS-G（RTX 40+）或 Intel XeSS-FG，作为高优先级插件选项；否则回落 FSR 3 Optical Flow 或 `portable.wgpu` MCFI。
- **纹理零拷贝路径**：
  - D3D12 内部全链路 `ID3D12Resource` + Fence；Vulkan 核心帧通过 `VK_KHR_external_memory_win32` + `ID3D12Device::OpenSharedHandle`（NT Handle）实现 Vulkan → D3D12 DirectSR/FSR3 零拷贝。
- **刷新率与热控宿主**：
  - `IDXGIOutput6` 查询显示器原生刷新率与 VRR（FreeSync / G-Sync）支持状态；Swapchain 启用 `DXGI_SWAP_EFFECT_FLIP_DISCARD` + `DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING` 降低高刷延迟。
  - 电源状态读取 `GetSystemPowerStatus`（AC 插电 vs 电池省电），游戏笔记本支持 DXGI 功耗预算监测（`IDXGIAdapter3::QueryVideoMemoryInfo`）。

### 6.3 Linux（`all(target_os = "linux", not(target_env = "ohos"))`）

- **图形底层与前端对接**：
  - 原生 **Vulkan 1.2 / 1.3**（复用于 `ash 0.38`）为主力；OpenGL 4.x / EGL 仅用于兼容老旧核心输出，并通过 `EGL_MESA_image_dma_buf_export` 转为 Vulkan 可采样的 `VkImage`。
- **超分辨率实现**：
  - **主力 (`linux.fsr`)**：**AMD FidelityFX FSR 1.0 / FSR 3** Vulkan Compute（SPIR-V 预编译管线），对开源 Mesa 驱动（AMD RADV、Intel ANV、NVIDIA NVK）以及 Steam Deck / Linux 掌机提供一流兼容性与零外部依赖。
  - **可选扩展**：`dlopen` 运行时探测系统安装的 NVIDIA NGX/DLSS 运行库（仅在 x86_64 专有驱动且用户显式启用时激活）。
  - **ARM Linux / SBC 适配**：针对树莓派、Linux 掌机等 Mesa Panfrost / Freedreno GPU，自动启用 FP16 `SGSR` / `FSR1-Lite` 与 `xBRZ`。
- **插帧实现**：
  - **主力 (`linux.fsr3_fg`)**：Vulkan Compute 光流 + 双向插帧（`VK_KHR_timeline_semaphore` 同步关键帧与中间帧）。
  - **兜底**：`portable.wgpu` Vulkan Compute MCFI。
- **纹理零拷贝路径**：
  - Vulkan 核心输出天然与 Vulkan 增强引擎处于同一 `VkDevice` / 同一 Queue Family 或跨队列信号量共享，真正做到端到端零拷贝；OpenGL 核心经 `DMA-BUF fd`（`VK_EXT_external_memory_dma_buf`）无拷贝导入 Vulkan。
- **显示与刷新率宿主**：
  - Wayland 环境优先对接 `wp_presentation` 与 VRR（Adaptive Sync / Gamescope HDR-VRR）；X11 环境查询 XRandR 刷新率并配置 `VK_PRESENT_MODE_FIFO_KHR` / `MAILBOX_KHR`。
  - 通过 `/sys/class/thermal/` 与 `power-profiles-daemon` D-Bus 接口采集掌机/笔记本热与电源状态。

### 6.4 iOS（`target_os = "ios"`）

- **图形底层与前端对接**：
  - 原生 **Metal (`CAMetalLayer`)**，与 [`vulkan-moltenvk-frontend-plan-v1.0.md`](./vulkan-moltenvk-frontend-plan-v1.0.md) 第 8.2 节规划的 `MoltenVK.xcframework` 共用设备与 `CAMetalLayer`。
- **超分辨率实现**：
  - **主力 (`apple.metalfx`)**：`MTLFXSpatialScaler`（iOS 16+，A13/A14 及以上支持机型经 `supportsDevice` 动态探测）；对于 A12 等更早机型或 2D 像素游戏，无缝切换至 Metal Compute FP16 `SGSR` / `xBRZ`。
- **插帧实现**：
  - **高系统版本**：iOS 新版 Metal 4 支持 `MTLFXFrameInterpolator` 时直接调用系统实现。
  - **通用移动实现**：**Metal Compute FP16 半分辨率光流插帧**（使用 `MTLPixelFormatRGBA16Float` 与 Threadgroup 共享内存优化 Apple TBDR 架构带宽，避免大幅增加片外内存读写功耗）。
- **纹理零拷贝路径**：
  - 全链路停留在 `id<MTLTexture>`，MoltenVK 渲染帧经 `VK_EXT_metal_objects` 零拷贝交由 MetalFX/Metal Compute，最终直接渲染至 `CAMetalLayer` drawable。
- **刷新率、热控与生命周期（关键强约束）**：
  - **ProMotion 120Hz 调度**：使用 `CADisplayLink` 并通过 `preferredFrameRateRange = CAFrameRateRangeMake(min, max, preferred)` 向系统声明准确节拍（如 30→60Hz 设 `60`，60→120Hz 设 `120`，`Thermal::Serious` 时主动降为 `60` 省电）。
  - **严格热保护**：监听 `NSProcessInfoThermalStateDidChangeNotification` 与 `NSProcessInfoPowerStateDidChangeNotification`（低电量模式强制关闭插帧、降至 Tier 1/2）。
  - **前后台生命周期**：收到 `UIApplicationWillResignActive` / `DidEnterBackground` 及 `didReceiveMemoryWarning` 时，立即暂停增强工作线程、等待所有 `MTLCommandBuffer` 完成、释放可重建的临时插帧历史纹理，回到前台后按需重建。

### 6.5 Android（`target_os = "android"`）

- **图形底层与前端对接**：
  - 主力 **Vulkan 1.1 / 1.2 / 1.3**（通过 `ash`），兼容性兜底 **OpenGL ES 3.2**（覆盖旧款或 Vulkan 驱动有缺陷的 SoC）。与现有 [`platforms/android/`](../platforms/android/README.md) 壳工程结合，通过 JNI / NDK `ANativeWindow` 与 `SurfaceView` 对接。
- **超分辨率实现**：
  - **主力 (`android.sgsr` / `android.arm_asr`)**：
    - **Qualcomm Snapdragon Game Super Resolution (SGSR v1/v2)**：单 Pass/轻量化空间与边缘增强 Compute/Fragment 着色器，使用 `FP16` (`mediump` / `shaderFloat16`)，在 Adreno GPU 上极低功耗且跨 Mali/Immortalis/Xclipse 通用。
    - **ARM Accuracy Super Resolution (ARM ASR)**：针对 Mali / Immortalis GPU 优化的移动超分路径（运行时按 `VkPhysicalDeviceProperties::vendorID` 自动偏好：Qualcomm `0x5143` 选 SGSR、ARM `0x13B5` 选 ARM ASR）。
  - **2D 像素**：Vulkan/GLES Compute `xBRZ-2x/3x`（FP16 优化）。
- **插帧实现**：
  - **厂商硬件/SDK 挂钩（可选高优先级 Provider）**：预留独立插件探测口，如高通 Adreno Frame Motion Engine（AFME Vulkan 扩展/SDK）或联发科 MFRC（Dimensity Frame Rate Converter）动态库探测，探测命中即接入硬件插帧。
  - **跨 SoC 通用兜底 (`android.vk_mcfi`)**：Vulkan 1.1+ FP16 Compute 轻量块匹配光流（基于 4×4 / 8×8 Luma Pyramid + 遮挡掩膜），不依赖单一手机厂商，所有 Android 8.0+ / Vulkan 设备均可使用。
- **纹理零拷贝路径**：
  - 以 **`AHardwareBuffer`**（API 26+）作为跨模块通用零拷贝载体：
    - GLES 渲染经 `eglGetNativeClientBufferANDROID` + `EGLImage`；
    - Vulkan 经 `VK_ANDROID_external_memory_android_hardware_buffer` 导入为 `VkImage`；
    - 最终由增强管线直出到与 `SurfaceView` 绑定的 `VkSwapchainKHR`（通路 A），透明 Slint HUD 置于上层 `Surface`/`Compose` 覆盖层。
- **刷新率、热控与生命周期**：
  - 调用 `ANativeWindow_setFrameRate`（API 30+，`CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS`）向 SurfaceFlinger 精准报告 60 / 90 / 120Hz 目标帧率。
  - 接入 **ADPF（Android Dynamic Performance Framework）**：通过 `PowerManager.getCurrentThermalStatus()`（API 29+）及 `PerformanceHintManager` 动态调控 `ThermalGovernor` 与工作线程功耗提示。
  - `surfaceDestroyed` / `onPause` 必须立即销毁 Swapchain 与 `AHardwareBuffer` 池并重置插帧历史，防止 Android Vulkan `VK_ERROR_SURFACE_LOST_KHR` 崩溃。

### 6.6 鸿蒙 / HarmonyOS（`all(target_os = "linux", target_env = "ohos")`）

- **图形底层与前端对接**：
  - 面向 **HarmonyOS NEXT / OpenHarmony** 原生 NDK（C/C++ ABI + Rust `aarch64-unknown-linux-ohos`）：
  - UI 容器层采用 ArkUI **`XComponent`**（`OH_NativeXComponent`）暴露原生 **`OHNativeWindow*`**；图形主力为 **Vulkan 1.2/1.3**（`VK_OHOS_surface`），老旧/兼容芯片提供 **OpenGL ES 3.2 + EGL** 回退。
- **超分辨率实现**：
  - **主力 (`ohos.xengine`)**：接入 **华为 XEngine Kit 图形加速引擎**（`HMS_XEngine_*` C API），动态 `dlopen("libxengine.so")` 探测系统 XEngine 超分能力（支持 **GPU 空间超分** 与受支持麒麟芯片的 **AI 超分**），支持 Vulkan 与 OpenGL ES 双管线接入。
  - **可选 NPU 旁路**：预留 **MindSpore Lite / HiAI** 静态超分 Provider 槽位（仅适用于 2D 静止/低帧率画面或 30fps 以下重负载场景，需严控 NPU 数据搬运延迟）。
  - **开源 OpenHarmony / 非 XEngine 设备兜底 (`ohos.sgsr` / `portable.wgpu`)**：当 `libxengine.so` 不存在或设备不支持时，自动降级为 Vulkan/GLES FP16 **SGSR / FSR 1.0 / xBRZ** 计算着色器，确保全量鸿蒙生态设备可用。
- **插帧实现**：
  - **主力 (`ohos.xengine_fg`)**：若设备与系统 XEngine 版本支持 **GPU/AI 帧率预测插帧（Frame Generation）**，由 `ohos.xengine` Provider 统一承接 `FrameInterpPass`；
  - **跨设备通用兜底 (`ohos.vk_mcfi`)**：Vulkan / GLES Compute FP16 轻量光流插帧（与 Android 共享核心着色器资产，通过编译宏隔离 `AHardwareBuffer` 与 `OH_NativeBuffer`）。
- **纹理零拷贝路径**：
  - 以 **`OH_NativeBuffer*`**（`native_buffer.h`）与 **`OHNativeWindowBuffer*`** 作为鸿蒙内部零拷贝总线：
    - Vulkan 侧通过 `VK_OHOS_external_memory` 无拷贝绑定 `VkImage`；
    - GLES 侧通过 `EGL_OHOS_image_native_buffer` 转为 `EGLImage`；
    - 增强后帧直接提交至 `XComponent` 下层 `OHNativeWindow` Swapchain，Slint/ArkUI 透明覆盖层渲染在上方，零 CPU 回读。
- **刷新率（LTPO）、热控与生命周期**：
  - **刷新率精准调度**：接入 `OH_NativeVSync`（VSync 信号回调驱动 `PresentScheduler`）与 **`OH_NativeWindow_NativeWindowSetExpectedFrameRateRange`**（支持鸿蒙设备 1–120Hz LTPO 自适应高刷：原生 60fps 关闭插帧时锁 60Hz 省电；开启插帧时请求 90/120Hz）。
  - **热与功耗监测**：通过鸿蒙 `@ohos.thermal` NDK/ArkTS 回调向 Rust `PlatformEnhancementHost` 推送 `ThermalLevel`（COOL / NORMAL / WARM / HOT / OVERHEATED），驱动 `ThermalGovernor` 自动平滑降档。
  - **XComponent 生命周期**：严格响应 `OnSurfaceCreated` / `OnSurfaceChanged` / `OnSurfaceDestroyed` 与 Ability `onBackground`/`onForeground`，退后台立即停帧并回收临时中间纹理。

---

## 7. 六平台实现对比总览矩阵

| 平台 | 主力图形 API | 超分主力 / 兜底方案 | 插帧主力 / 兜底方案 | 零拷贝载体 | 刷新率调度接口 | 热控/省电接口 | 依赖/分发合规要点 |
|---|---|---|---|---|---|---|---|
| **macOS** | Metal / MoltenVK | `MTLFXSpatialScaler` / Metal Compute FSR1 & xBRZ | `MTLFXFrameInterpolator` (macOS 26+) / Metal Compute 光流 | `MTLTexture` / `IOSurface` (`VK_EXT_metal_objects`) | `CVDisplayLink` / `CADisplayLink` (ProMotion 120Hz) | `NSProcessInfo.thermalState` | Weak-link `MetalFX.framework` |
| **Windows** | D3D12 / Vulkan | DirectSR (DLSS/XeSS/FSR2+) / AMD FSR 1 & 3 (MIT) | AMD FSR 3 Optical Flow (DX12/VK) / 可选 Streamline | `ID3D12Resource` / NT Shared Handle | DXGI Flip + `ALLOW_TEARING` + VRR | `GetSystemPowerStatus` / 电池策略 | 不捆绑闭源 DLL；Streamline 按需动态加载 |
| **Linux** | Vulkan 1.2+ / EGL | AMD FSR 1/3 (SPIR-V) / 可选动态 DLSS / SGSR (ARM) | AMD FSR 3 Optical Flow (VK) / Compute MCFI | `VkImage` / `DMA-BUF fd` | Wayland `wp_presentation` / VRR / XRandR | `/sys/class/thermal` + `power-profiles-daemon` | 纯开源 SPIR-V / `ash`，无专有包分发 |
| **iOS** | Metal / MoltenVK | `MTLFXSpatialScaler` / Metal FP16 SGSR & xBRZ | `MTLFXFrameInterpolator` / Metal FP16 半分辨率光流 | `MTLTexture` (`CAMetalLayer`) | `CADisplayLink` (`CAFrameRateRange` 60–120Hz) | `NSProcessInfo` 热状态 + 低电量模式 | `MoltenVK.xcframework` + App 审核合规 |
| **Android** | Vulkan 1.1+ / GLES 3.2 | SGSR v1/v2 (Adreno) / ARM ASR (Mali) / xBRZ | 厂商挂钩 (AFME/MFRC) / Vulkan FP16 轻量光流 | `AHardwareBuffer` (`VK_ANDROID_external_memory`) | `ANativeWindow_setFrameRate` + Choreographer | ADPF (`ThermalStatus` + `PerformanceHint`) | 仅静态/开源着色器随包；厂商 SDK 动态探测 |
| **HarmonyOS** | Vulkan 1.2+ / GLES 3.2 | 华为 XEngine 超分 / Vulkan FP16 SGSR & xBRZ | XEngine 帧生成 / Vulkan FP16 轻量光流 | `OH_NativeBuffer` (`VK_OHOS_external_memory`) | `OH_NativeVSync` + `ExpectedFrameRateRange` | `@ohos.thermal` NDK/ArkTS 映射 | `dlopen("libxengine.so")` 兼容非华为 OpenHarmony |

---

## 8. 与 RetroBox 现有代码模块的集成方案

为保证后续实施平滑且不破坏现有桌面功能，集成点严格收敛如下：

1. **`crates/retrobox-emulator`**（[`sim_thread.rs`](../crates/retrobox-emulator/src/sim_thread.rs) / [`runtime.rs`](../crates/retrobox-emulator/src/runtime.rs) / [`core_process.rs`](../crates/retrobox-emulator/src/core_process.rs)）：
   - 为 `SimFrame` 与 `VideoFrame` 增补轻量字段：`frame_seq: u64`、`pts_ns: u64`、`reset_epoch: u64`、`content_class: ContentClass`。
   - 在 `Runtime::load_state`、`Runtime::restart`、`Runtime::unload_game` 与光盘切碟 `libretro::set_disc_index`（[`libretro/callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs)）时递增 `reset_epoch`，确保插帧器绝不在跨存档/跨场景瞬间混合旧画面。
   - **不修改** `AudioOutput` 逻辑及 `SimThread` 帧 pacing 周期。
2. **`crates/retrobox-video`**（[`surface.rs`](../crates/retrobox-video/src/surface.rs) / [`graphics.rs`](../crates/retrobox-video/src/graphics.rs) / [`gpu.rs`](../crates/retrobox-video/src/graphics/gpu.rs)）：
   - 在 `graphics::Options` 内扩展 `enhance: EnhanceOptions`（`#[serde(default)]`），延续 `Profiles` 三级覆盖优先级（单游戏 > 平台 > 全局 `*` > `platform_default(platform)`）。
   - 将现有 `display.wgsl` 固化为 Stage 3 滤镜 Pass，允许在超分与插帧后的输出纹理上继续叠加 Scanline / CRT / LCD（不再从低分辨率原图一次性模糊拉大）。
3. **`crates/retrobox-app` & `crates/retrobox-ui`**（[`crates/retrobox-app/src/graphics.rs`](../crates/retrobox-app/src/graphics/mod.rs) / [`prefs.rs`](../crates/retrobox-app/src/prefs.rs) / [`gfx_overlay.slint`](../crates/retrobox-ui/ui/pages/gfx_overlay.slint)）：
   - 将 [`Display`](../crates/retrobox-app/src/graphics/mod.rs) 内部的 `mpsc` worker 升级为封装 `EnhancementPipeline`：
     - 保持 `GfxOverlay` 既有行项结构与键盘/手柄焦点模型，增补「画质增强预设 / 超分模式 / 插帧倍频 / 锐化强度 / 低延迟保护」可选项；
     - 保留 `X 对比原图`（`gfx-original`）：按住时展示未经 Stage 1–3 增强的原始比例缩放画面；
     - `gfx-info` 顶部状态条新增增强徽章（例如 `MetalFX Spatial · 2×FG (120Hz)` 或 `SGSR · 热降档关闭插帧`）。

---

## 9. 关键风险与合规约束

| 风险项 | 影响 | 缓解与门禁策略 |
|---|---|---|
| **闭源驱动/SDK 与 GPL-3.0 许可证冲突** | 直接静态链接或随仓库分发 NVIDIA/Intel/高通专有闭源库违反项目非商业 GPL-3.0 边界 | 系统内置框架（Apple MetalFX / Windows DirectSR / 鸿蒙系统 XEngine）仅通过系统 API / 动态 `dlopen` 调用；跨卡主力采用 MIT 开源算法（FSR 1/3 语义、SGSR、xBRZ） |
| **插帧增加输入延迟** | 格斗、音游、高难动作类玩家手感发粘 | 提供 `LowLatencyBypass` 单游戏开关与默认格斗/音游提示文案，按游戏粒度记住用户选择 |
| **2D 复古特效闪烁被光流撕裂** | NES/SNES 30Hz 闪烁隐身精灵或全屏闪白产生大面积伪影 | `SceneCutDetector` 探测帧间全局跳变立即旁路；`Pixel2D` 平台默认关闭插帧，需手动开启 |
| **NDS / 3DS 双屏跨屏串扰** | 上屏 3D 镜头移动带动下屏静止菜单撕裂 | 通过 `ContentClass::DualScreen { split_y_px, gap_px }` 强制分屏域裁剪，插帧向量禁止跨越分界线 |
| **移动端发热与续航骤降** | iOS/Android/鸿蒙高刷插帧导致降频卡顿甚至系统杀后台 | `ThermalGovernor` + `ExpectedFrameRateRange` 联动：Serious/LowPower 自动降回原生帧率，带 20s 滞回冷却 |
| **前后台 / DeviceLost 资源悬挂** | Vulkan/Metal 中间光流历史帧未清理引发闪退或花屏 | 收到 `SurfaceDestroyed` / `Background` / `DeviceLost` 信号同步清零历史纹理池并执行安全重建 |

---

## 10. 分阶段实施路线与验收门禁

后续工程落地严格按以下阶段拆分独立 PR，每阶段验收通过后方可更新 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md)：

| 阶段 | 交付范围 | 独立验收标准（未实机验收不得记为完成） |
|---|---|---|
| **Phase E0：抽象层与领域契约** | `EnhanceOptions`、`crates/retrobox-video/src/enhance/` 全部 Trait/Registry/Cadence/SceneCut/Thermal 状态机、`SimFrame` 元数据扩展 | `cargo test --workspace` 全绿；Mock 后端完整单测覆盖去重、场景切变清空、滞回热降级、旧 `display-v1.json` 兼容 |
| **Phase E1：通用 `wgpu` 兜底引擎** | WGSL `xBRZ` + `FSR 1.0 (EASU+RCAS)` + 轻量块匹配 MCFI，接入 `Display` 与 `GfxOverlay`（通路 B） | 60Hz 桌面软件核心与 3D 测试帧跑通超分与对比模式；GPU 不可用时自动回退 CPU 路径，UI 线程 0 阻塞 |
| **Phase E2：Apple 平台后端（macOS + iOS）** | `retrobox-video-apple`：`MTLFXSpatialScaler` + Metal 光流 + `IOSurface`/`CAMetalLayer` 零拷贝 + `CADisplayLink` + 热状态监控 | macOS Apple Silicon（PPSSPP/Dolphin）与 iOS 真机完成 30 分钟长跑；前后台切换、ProMotion 120Hz、热降级全部通过 |
| **Phase E3：桌面双端（Windows + Linux）** | `retrobox-video-windows` (DirectSR / FSR3 DX12) 与 `retrobox-video-linux` (Vulkan FSR3 / DMA-BUF / VRR) | Windows 11 独显/集显与 Linux Mesa/NVIDIA 真机验证超分+插帧、窗口拖动/全屏 VRR 切换、DeviceLost 恢复 |
| **Phase E4：Android 平台后端** | `retrobox-video-android`：SGSR / ARM ASR / 厂商插件挂钩 / Vulkan FP16 光流 / `AHardwareBuffer` / ADPF | Android 真机完成高通与联发科/Mali 机型 30 分钟运行、90/120Hz 锁帧与热降级验证、`onPause` 恢复无崩溃 |
| **Phase E5：HarmonyOS（鸿蒙）平台后端** | `retrobox-video-ohos`：XEngine 动态接入 / SGSR 兜底 / `OH_NativeBuffer` / `OH_NativeVSync` LTPO / `@ohos.thermal` | 鸿蒙真机（含支持 XEngine 与纯 Vulkan 兜底两类路径）验证超分/插帧、LTPO 帧率收敛、退后台资源释放 |
| **Phase E6：高刷零拷贝呈现（通路 A）** | 各平台 `NativePresenter` Underlay 与透明 Slint HUD 合成、性能/帧时间/输入延迟基线回归 | 120Hz 输出场景 CPU 占用较 CPU 回读显著下降，P95 帧时间稳定满足目标刷屏间隔，完整写入状态与文档 |
