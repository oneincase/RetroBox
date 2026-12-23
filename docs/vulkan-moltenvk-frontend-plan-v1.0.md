# RetroBox Vulkan 与 MoltenVK 前端后端实施计划 v1.0

## 1. 文档目的

本文规划 RetroBox 的统一 libretro Vulkan 前端后端。macOS 和 iOS 通过 MoltenVK 将 Vulkan 映射到 Metal，Windows、Linux 和 Android 使用系统 Vulkan loader。该后端优先支持 PPSSPP，并为其他支持 libretro Vulkan ABI 的核心提供复用能力。

本文是实施计划，不代表能力已经完成。每个阶段只有在代码、测试和真机验收记录完成后，才能写入 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md) 的已完成章节。

## 2. 当前基线与差距

当前工程已经具备以下能力：

- libretro 软件像素回调和音频回调
- Slint 界面与 WGPU 图像处理管线
- 后台画面滤镜 worker
- PPSSPP 核心接入和软件渲染启动
- macOS 构建目录中的 PPSSPP 核心
- 大镜像路径加载和自动跳帧配置

当前缺少以下能力：

- `RETRO_ENVIRONMENT_SET_HW_RENDER`
- `RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE`
- libretro Vulkan interface 结构和回调
- Vulkan loader、instance、physical device 和 logical device 管理
- MoltenVK 的 macOS 与 iOS 集成
- Vulkan 图像同步、回读和生命周期管理
- 模拟线程与 UI 线程分离
- Vulkan 设备丢失和前后台恢复
- WGPU Vulkan texture 的零拷贝路径

## 3. 目标与非目标

### 3.1 目标

- 为 libretro 核心提供统一 Vulkan hardware context
- macOS 使用 MoltenVK 映射到 Metal
- iOS 使用 MoltenVK 映射到 Metal，并处理应用生命周期
- Windows、Linux、Android 使用原生 Vulkan loader
- PPSSPP 优先使用 Vulkan backend
- Vulkan 初始化失败时回退软件渲染
- UI 线程不执行同步 `retro_run` 和 GPU 等待
- 先实现稳定的 GPU 渲染加 CPU 回读，再实现零拷贝显示

### 3.2 非目标

- 第一阶段不同时重写 Slint 的窗口系统
- 第一阶段不要求所有现有核心支持硬件渲染
- 第一阶段不把 MoltenVK 二进制直接提交到仓库
- 第一阶段不依赖具体商业 ROM、BIOS 或真实用户密钥
- 第一阶段不把 Vulkan 设备资源与 Slint 内部资源强行共享

## 4. 总体架构

```text
libretro core
    ↓
libretro Vulkan ABI adapter
    ↓
VulkanFrontend
    ↓
platform loader and surface layer
    ├── macOS → MoltenVK → Metal
    ├── iOS → MoltenVK → Metal
    ├── Windows → system Vulkan
    ├── Linux → system Vulkan
    └── Android → system Vulkan
    ↓
Vulkan frame worker
    ↓
GPU image readback
    ↓
existing Display GPU worker
    ↓
Slint UI
```

第一阶段采用 GPU 渲染加 CPU 回读。核心仍然使用 Vulkan 绘制，前端将核心图像复制到 staging buffer，再交给现有画面管线。该方案便于跨平台验证，并避免第一阶段处理 Vulkan 设备和 WGPU 设备共享。

第二阶段增加 WGPU Vulkan backend 下的零拷贝纹理路径。macOS 和 iOS 的零拷贝实现需要单独验证 MoltenVK、WGPU 和 Metal 资源的兼容性。

## 5. 模块拆分

新增模块规划如下（阶段 C 拆分后现已迁入 `crates/retrobox-video/src/`，`prototype/src/` 仅保留兼容 shim）：

```text
crates/retrobox-video/src/vulkan_frontend.rs
crates/retrobox-video/src/vulkan_context.rs
crates/retrobox-video/src/vulkan_frame.rs
crates/retrobox-video/src/vulkan_platform/mod.rs
crates/retrobox-video/src/vulkan_platform/macos.rs
```

### 5.1 `vulkan_frontend.rs`

负责统一后端生命周期：

- 创建和销毁 Vulkan instance
- 选择 physical device
- 创建 logical device
- 获取 graphics、compute 和 transfer queue
- 管理 command pool、command buffer 和同步对象
- 保存当前核心图像
- 提交 staging copy
- 暴露 libretro Vulkan interface

### 5.2 `vulkan_context.rs`

负责 libretro hardware context negotiation：

- `retro_hw_render_callback`
- `retro_hw_render_interface`
- `retro_hw_render_interface_vulkan`
- `retro_hw_render_context_negotiation_interface_vulkan`
- `retro_vulkan_context`
- `retro_vulkan_image`

### 5.3 `vulkan_frame.rs`

负责一帧图像的生命周期：

- image view 和 image layout 保存
- semaphore 记录
- sync index 管理
- staging buffer 回读
- frame duplication
- 旧帧回收

### 5.4 `vulkan_platform/*`

平台模块只处理平台差异：

- Vulkan loader 搜索
- instance extension
- surface 创建
- device feature 兼容性
- 前后台和窗口生命周期

## 6. Vulkan loader 与依赖

建议引入：

- `ash` 作为 Vulkan API 封装
- 现有 `libloading` 用于动态发现 loader
- `raw-window-handle` 用于窗口和 Metal layer 句柄

统一 loader 搜索顺序：

```text
RETROBOX_VULKAN_LIBRARY
↓
平台默认 Vulkan loader
↓
Apple 平台的 MoltenVK
```

### 6.1 macOS 搜索路径

```text
App Bundle/Contents/Frameworks/libMoltenVK.dylib
App Bundle/Contents/Resources/libMoltenVK.dylib
/opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib
/usr/local/opt/molten-vk/lib/libMoltenVK.dylib
```

### 6.2 iOS 加载方式

iOS 不使用 Homebrew 或系统动态搜索路径。正式 App 需要集成 `MoltenVK.xcframework`，并由 Xcode 完成签名和嵌入。

需要增加：

```text
platforms/ios/MoltenVK.xcframework
platforms/ios/Info.plist
platforms/ios/Entitlements.plist
platforms/ios/build-ios.sh
platforms/ios/THIRD_PARTY.md
```

架构至少包括：

```text
arm64 device
arm64 simulator
```

开发阶段可以额外支持 `x86_64 simulator`，正式设备包以 arm64 为主。

## 7. libretro Vulkan ABI 接入

在 `libretro.rs` 中增加以下环境命令：

- `RETRO_ENVIRONMENT_SET_HW_RENDER`
- `RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE`
- `RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER`

增加以下枚举和结构：

- `RETRO_HW_CONTEXT_VULKAN`
- `RETRO_HW_RENDER_INTERFACE_VULKAN`
- `retro_hw_render_callback`
- `retro_hw_render_interface_vulkan`
- `retro_hw_render_context_negotiation_interface_vulkan`
- `retro_vulkan_image`
- `retro_vulkan_context`

核心加载时的顺序：

1. 核心调用 `SET_HW_RENDER`
2. 前端检查请求的 context 类型
3. Vulkan frontend 创建或复用 context
4. 前端返回 Vulkan interface
5. 核心在 `retro_run` 中执行 Vulkan 渲染
6. 核心调用 `set_image`
7. 前端接收 image view、layout 和同步信息
8. 视频回调收到 `RETRO_HW_FRAME_BUFFER_VALID`
9. Vulkan worker 提交图像回读
10. UI 线程接收完成的 RGBA 帧

必须实现或提供的回调包括：

- context reset
- context destroy
- current framebuffer
- proc address
- set image
- sync index 获取
- sync index 等待
- command buffer 设置
- queue lock 和 unlock
- signal semaphore 设置

## 8. Vulkan 设备创建

### 8.1 macOS

调用链为：

```text
Vulkan loader → MoltenVK → Metal
```

实例需要启用：

- `VK_KHR_surface`
- `VK_EXT_metal_surface`
- `VK_KHR_portability_enumeration`
- `VK_KHR_portability_subset`

创建 instance 时增加 portability enumerate 标志。设备选择优先使用 Apple GPU，并检查 graphics、compute、transfer 能力以及核心要求的 format 和 feature。

### 8.2 iOS

iOS 使用 `VK_EXT_metal_surface` 连接 `CAMetalLayer`。生命周期处理需要覆盖：

- `applicationDidEnterBackground`
- `applicationWillEnterForeground`
- `sceneDidDisconnect`
- `sceneWillEnterForeground`
- 屏幕旋转
- Metal layer 重建
- 内存警告

进入后台时停止 `retro_run`，等待 in-flight fence，保存游戏状态并释放临时 staging 资源。回到前台时重新检查 surface、swapchain 和同步对象，必要时调用核心 context reset。

### 8.3 Windows、Linux、Android

使用系统 Vulkan loader，平台模块只负责：

- loader 发现
- surface 创建
- device extension
- queue family 选择
- platform 生命周期

## 9. 图像处理与同步

PPSSPP 交付的 Vulkan image 需要保存：

- `VkImageView`
- `VkImage`
- image layout
- format
- extent
- queue family
- semaphore
- sync index

第一阶段的帧流程如下：

```text
core Vulkan image
    ↓ image layout transition
command buffer copy
    ↓
staging buffer
    ↓ fence / semaphore
CPU RGBA buffer
    ↓
existing Display GPU worker
    ↓
Slint Image
```

每帧使用三帧或四帧 in-flight slot。每个 slot 保存：

- command pool
- command buffer
- fence
- staging buffer
- staging memory
- semaphore
- image 引用

UI 线程不等待 GPU。帧队列超过上限时丢弃旧帧，音频缓冲作为节奏校正参考。

## 10. PPSSPP 集成

PPSSPP 的初始配置：

```text
ppsspp_backend = vulkan
ppsspp_auto_frameskip = disabled
```

Vulkan context 创建成功后使用 Vulkan backend。context 创建失败时记录原因，重新加载核心并回退到软件 backend。

界面状态增加：

```text
GPU Vulkan
GPU Vulkan fallback
Software rendering
Vulkan unavailable
```

## 11. 线程模型

### UI 线程

- 采集输入
- 更新暂停状态
- 接收已完成帧
- 更新 Slint 属性
- 处理窗口和 Metal layer 生命周期

### 模拟线程

- 调用 `retro_run`
- 更新 libretro input
- 处理核心状态
- 提交 Vulkan work

### Vulkan worker

- 分配 command buffer
- 执行 layout transition
- 执行 staging copy
- 等待 fence 和 semaphore
- 回读 CPU 帧
- 回收 Vulkan 资源

该调整同时解决当前 PPSSPP 在 UI 线程执行软件渲染造成的界面卡顿问题。

## 12. 配置、诊断和打包

新增环境变量：

```text
RETROBOX_VULKAN_LIBRARY
RETROBOX_VULKAN_DEVICE
RETROBOX_VULKAN_VALIDATION
RETROBOX_VULKAN_READBACK
RETROBOX_PSP_BACKEND
```

启动日志记录：

- Vulkan loader 路径
- MoltenVK 版本
- instance API version
- physical device 名称
- vendor id
- driver version
- queue family
- 启用的 instance 和 device extension
- PPSSPP 最终 backend
- 软件回退原因
- 设备丢失原因

MoltenVK 二进制不直接提交到仓库。构建脚本负责复制，许可证随 `platforms/macos/THIRD_PARTY.md` 和未来 `platforms/ios/THIRD_PARTY.md` 维护。

## 13. 实施阶段与验收标准

### 阶段 1：loader 和能力探测

交付内容：

- `ash` 依赖
- 统一 Vulkan loader
- instance 创建
- physical device 枚举
- capability 日志

验收标准：

- macOS 能识别 MoltenVK
- iOS 真机能识别 MoltenVK
- Windows、Linux、Android 能识别系统 Vulkan
- 无 Vulkan 时应用仍可启动

### 阶段 2：libretro Vulkan ABI

交付内容：

- hardware render environment commands
- Vulkan interface structures
- context negotiation
- callback 生命周期

验收标准：

- PPSSPP 能请求 Vulkan context
- 核心能取得 device、queue 和 proc address
- context reset 和 destroy 不崩溃

### 阶段 3：Vulkan image 回读

交付内容：

- set image
- sync index
- command buffer copy
- staging buffer
- CPU RGBA 输出

验收标准：

- PPSSPP Vulkan 画面正确显示
- 输入、音频、存档正常
- 无持续 validation error

### 阶段 4：后台模拟和 GPU worker

交付内容：

- 模拟线程
- Vulkan worker
- frame queue
- frame pacing

验收标准：

- UI 线程不执行同步 `retro_run`
- UI 响应不因 PPSSPP 高负载而冻结
- 音频和画面保持稳定

### 阶段 5：iOS 生命周期

交付内容：

- MoltenVK XCFramework
- CAMetalLayer surface
- 前后台恢复
- 内存压力处理
- 设备旋转

验收标准：

- 锁屏、解锁后画面可恢复
- 前后台切换后游戏状态保持
- 内存警告后不会崩溃
- 外接手柄和触摸输入正常

### 阶段 6：零拷贝路径

交付内容：

- WGPU Vulkan backend 适配
- Vulkan image 到 WGPU texture 共享
- semaphore 和 layout 共享

验收标准：

- Vulkan frame 不经过 CPU 回读
- CPU 占用下降
- macOS 和 iOS 设备上没有资源泄漏

### 阶段 7：多平台打包和回归

交付内容：

- macOS App Bundle
- iOS App Bundle
- Windows、Linux、Android loader 配置
- 签名、许可证和构建脚本

验收标准：

- 各平台缺少 Vulkan 时可软件回退
- Vulkan 可用时 PPSSPP 进入 Vulkan backend
- 构建产物不包含 ROM、商业 BIOS 或真实密钥

## 14. 测试矩阵

### 单元测试

- loader 搜索顺序
- extension 去重
- queue family 选择
- device feature 检查
- frame slot 生命周期
- sync index 状态机
- 前后台状态机
- 软件回退逻辑

### 集成测试

- Vulkan instance 创建
- MoltenVK physical device 枚举
- PPSSPP Vulkan context negotiation
- Vulkan image 回读为 RGBA
- 多帧 in-flight
- 暂停和恢复
- 核心卸载和重新加载
- context reset
- device lost recovery

### 真机验收

macOS：

- Apple Silicon
- MoltenVK
- PPSSPP 高负载游戏
- 持续运行 30 分钟

 iOS：

- iPhone 12
- iPhone 13
- iPhone 15
- iPad Air
- iPad Pro
- 前后台切换
- 锁屏解锁
- 屏幕旋转
- 内存警告
- 外接手柄

Windows、Linux、Android：

- 至少一个原生 Vulkan 设备
- 核心启动和软件回退
- 设备丢失恢复

## 15. 风险与应对

### MoltenVK 与 WGPU 设备不能直接共享

第一阶段使用 CPU 回读，第二阶段再验证零拷贝共享。

### iOS Metal layer 生命周期变化

所有 surface 和 swapchain 资源都支持重建，核心 context reset 作为恢复入口。

### Vulkan 核心线程模型不一致

前端通过队列锁、sync index 和 fence 管理提交顺序，避免 UI 线程直接接触核心 Vulkan 资源。

### 高负载游戏仍然卡顿

优先使用后台模拟线程和 GPU worker，再根据实际 frame time 调整渲染分辨率、纹理缩放和帧队列深度。

### Vulkan 初始化失败

记录完整设备信息和失败阶段，自动回退软件渲染，保持游戏仍可启动。

## 16. 文档与状态同步

实现各阶段时同步更新：

- `docs/kickoff-status-v1.0.md`
- `docs/final-development-plan-v1.0.md` 第 7 节差距表
- `platforms/macos/THIRD_PARTY.md`
- 新增的 `platforms/ios/THIRD_PARTY.md`
- `prototype/README.md`

每个阶段使用独立提交，提交正文记录实际测试通过、失败和忽略数量。未完成硬件验收的内容不得写入已完成能力。
