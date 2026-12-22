# RetroBox 在 macOS 上的 3DS 图形转译方案 v1.0

设计提案。已探测现有 arm64 核心的后端请求，尚未构建 Vulkan 版核心或验证游戏出帧。

## 1. 选择转译位置

建议从 Citra 模拟的 PICA200 图形命令处分流。复用 Citra 的 Vulkan 渲染器，把 Vulkan API 和 SPIR-V 着色器交给 [MoltenVK](https://github.com/KhronosGroup/MoltenVK) 映射到 Metal 和 MSL。绕开 macOS 的 OpenGL 4.1 限制。第一阶段复用现有帧回读和 Slint 显示。

```text
3DS PICA200 → Citra Vulkan → MoltenVK → Metal GPU
                   │                       │
                   └─ libretro set_image ──┘
                              ↓
               RetroBox 同步与回读 → VideoFrame → Slint
```

若必须保留原版 dylib，才考虑通用桌面 GL 转译层。它需要同时覆盖 GL 函数解析、上下文、资源绑定、同步和着色器语义。仅把 GLSL 430 改成 410 无法补齐缺失的 API 和语义。当前没有证据支持这种改写能跑通。

## 2. 为什么前端开关不够

- 仓库的 kickoff-status-v1.0.md 在 v0.5.39 记录了 GL 路径编译 GLSL 430 后断言退出。crates/retrobox-app/src/app_context.rs 的 load_platform_core 因此拦截 3ds。
- 本机 platforms/macos/citra_libretro.dylib 的 SHA-256 为 b7452fb5db28814dcbc76568ee9c1a5746303338f4f4096c019179f174c507e0。otool -L 显示依赖 @loader_path/libMoltenVK.dylib，strings 可见 renderer_vulkan 和 vk_swapchain.cpp。
- 独立进程用不存在的 missing.3ds 调用 retro_load_game，在 SET_HW_RENDER 处截停。预设偏好值 6、4 的两次运行均未收到 GET_PREFERRED_HW_RENDER（56），直接收到类型 3 的请求。另一次拒绝请求后 load 返回 false。此探测只覆盖加载早期协商。
- [上游核心选项读取](https://github.com/libretro/citra/blob/ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3/src/citra_libretro/citra_libretro.cpp#L253-L263) 把 graphicsApi 固定为 OpenGL，注释掉了变量读取。[加载分支](https://github.com/libretro/citra/blob/ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3/src/citra_libretro/citra_libretro.cpp#L670-L719) 仍保留 Vulkan 和设备协商回调。该源码行为与探测一致，本地二进制的源码版本未确认。

## 3. 按风险分步落地

### A. 先在独立进程验证核心入口

1. 固定上游提交和子模块，先复现 macOS arm64 libretro 构建。恢复 citra_graphics_api 的注册和读取，保留原默认 OpenGL。首次加载前显式传 Vulkan，运行中禁止热切换。实验构建另名保存，确认与前端加载同一份 MoltenVK。构建产物留在仓库外。
2. 用同一探针分别验证原版和补丁版。补丁版必须收到 SET_HW_RENDER 类型 6。允许该请求后继续记录协商接口、版本及 create_device 是否有效。若仍请求 GL，检查变量读取时机与构建分支，停止进入渲染。
3. 核对 [libretro.h](https://github.com/libretro/libretro-common/blob/master/include/libretro.h) 枚举。当前 crates/retrobox-emulator/src/libretro.rs 将 OPENGL_CORE 与 OPENGLES3 写反，正确值分别为 3 和 4。单独修正并用 ABI 数字断言，回归 N64、PS1。两者当前都进入 GL 分支，修正枚举本身无法解除 3DS 限制。

### B. 接入 RetroBox 的 Vulkan 前端

- 建议新增 RETROBOX_3DS_BACKEND=vulkan 实验开关，配合已有 RETROBOX_3DS_CORE 指向补丁版。默认保留应用拦截。只对 macOS 3ds 实验路径设置核心变量、返回 Vulkan 偏好并拒绝所有 GL 请求。拒绝时返回明确错误，禁止把 GL 请求伪装成 Vulkan。
- 在 libretro.rs 的 start_hw_render 中检查协商版本与必要回调，再进入 retrobox-video/src/vulkan_frontend.rs 的 new_with_negotiation。当前前端主要使用 v1 的 create_device，但版本常量为 2，需核对版本应答与 v2 回调支持，先对齐 ABI。检查无窗口 surface、设备扩展、队列族和图像格式。协商失败时终止本次加载并清理状态，避免沿用通用软件回退继续运行。
- 在 context_reset 前安装 Vulkan 接口。依次记录 create_device、GET_HW_RENDER_INTERFACE、set_image、video_refresh 和首次回读。无图像先查核心提交路径，有图像却黑屏再查布局、信号量等待、队列所有权和颜色格式。用带方向标记的双屏测试画面检查上下翻转和触摸坐标。
- 现有 VulkanFrontend::drop 会销毁 device 和 instance。对照核心的设备包装与释放流程，确保 GPU 工作完成、回读资源释放、设备只销毁一次。用子进程隔离断言和超时。探针通过前不在 GUI 进程直接试跑。
- 在有并发上限的模拟工作线程上加载、编译、等待和回读，UI 仅通过事件循环接收最新帧与状态。首版沿用现有回读，采样帧耗时和回读开销后再决定是否优化共享纹理。

### C. 验收与回退

| 检查 | 放行条件 |
|---|---|
| 默认保护 | 未开启实验、旧核心请求 GL、缺少 MoltenVK 时均可控退出，随后可加载其他平台 |
| 真实渲染 | 自备可运行的 3DS 自制测试程序，1× 分辨率连续跑 300 帧，检查预期颜色、动画变化、双屏布局及触摸响应 |
| 生命周期 | 连续加载、运行、卸载 10 轮，无崩溃、死锁或重复销毁，记录内存趋势 |
| 回归 | cargo test 记录实际结果，另测 N64、PS1、PSP 默认路径和已有 Vulkan 核心 |

上述均为拟定标准。若核心 Vulkan 路径无法完成设备协商，先按失败阶段修复核心适配，保持默认拦截。关闭实验开关即可恢复原行为。若只能使用未修改的二进制，重新评估完整 GL 转译层的成本与兼容范围。发布前核对核心及依赖许可，按仓库规范更新状态、差距表及第三方说明。
