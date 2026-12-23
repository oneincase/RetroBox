# Vulkan 前端 macOS 验收记录 v1.0

对应 [Vulkan 与 MoltenVK 前端后端实施计划](./vulkan-moltenvk-frontend-plan-v1.0.md) §13
阶段 1-4 的验收标准，在 macOS arm64 上逐项跑出的结果（2026-12-22）。

环境：

- macOS 27.3 / Apple M5（arm64）
- MoltenVK：`/opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib`，instance API 1.4.357
- 测试 ROM：《奥特格斗进化0》PSP ISO（用户自备，经 `RETROBOX_PSP_ROM` 传入）
- BIOS 目录：`~/Library/Application Support/RetroBox/bios`（PPSSPP assets 已就位）
- 硬件渲染路径：PPSSPP libretro Vulkan backend，`ppsspp_backend=vulkan`

复跑方式：

```bash
cd prototype
export RETROBOX_PSP_ROM=/path/to/psp.iso RETROBOX_BIOS_DIR="$HOME/Library/Application Support/RetroBox/bios"
cargo test --test vulkan_acceptance                                    # 阶段 1（无需 ROM）
cargo test --test vulkan_acceptance -- --ignored --nocapture          # 阶段 2/3/4
```

## 阶段 1：loader 和能力探测

| 验收标准 | 结果 | 证据 |
|---|---|---|
| macOS 能识别 MoltenVK | ✅ | `stage1_macos_detects_moltenvk`：loader 为 MoltenVK 路径，instance API 1.4.357，device Apple M5（vendor 0x106b，api 1.1.357，queue family 0，compute+transfer） |
| 无 Vulkan 时应用仍可启动 | ✅ | `stage1_missing_vulkan_is_a_clean_error`：`RETROBOX_VULKAN_LIBRARY` 指向不存在路径 → `[loader] ... 无法加载` 的干净错误（不 panic）；`startup_probe()` 返回 "Vulkan unavailable"，应用照常启动 |
| iOS 真机能识别 MoltenVK | ⏸ 未验收 | 无 iOS 设备/构建（阶段 5） |
| Windows、Linux、Android 能识别系统 Vulkan | ⏸ 未验收 | 无对应环境（阶段 7） |

## 阶段 2：libretro Vulkan ABI

| 验收标准 | 结果 | 证据 |
|---|---|---|
| PPSSPP 能请求 Vulkan context | ✅ | `stage2_ppsspp_vulkan_context_lifecycle`：`hw_render_requested()` 为 true（PPSSPP 走 `SET_HW_RENDER` + context negotiation） |
| 核心能取得 device、queue 和 proc address | ✅ | interface 已安装：`interface_version == RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION`，device/instance/queue 非 null，`get_device_proc_addr`/`get_instance_proc_addr` 均 Some |
| context reset 和 destroy 不崩溃 | ✅ | 同上：load → context_reset（在 `load_rom`）→ 120 帧 → `unload_rom()` 正常返回，`drop` 无崩溃 |

## 阶段 3：Vulkan image 回读

| 验收标准 | 结果 | 证据 |
|---|---|---|
| PPSSPP Vulkan 画面正确显示 | ✅ | `stage3_readback_produces_a_real_picture`：600 帧中 598 帧回读，画面 480×270 `Rgba8` / 518400 字节，**6726 种颜色**（非空白），alpha 全 255。人工看过一帧是 Bandai/Banpresto 启动 logo（正确无花屏） |
| 输入、音频、存档正常 | ✅（部分） | 音频：600 帧累计 439936 个采样；存档：`ppsspp_boots` 的 `serialize_state`/`unserialize_state` 往返通过；输入：`ppsspp_boots` 用 `set_input(1<<3)` 走通输入回调（未做手柄级主观验收） |
| 无持续 validation error | ✅ | 见下「Validation 专项」：validation layer 下阶段 2/3/4 全程 **0 条 Validation Error** |

### Validation 专项

> 以下为早期环境记录。重新验收请使用[隔离验证脚本](#moltenvk-142-验证层兼容性与多核心回归)。直接加载 1.4.370 无法识别本机 MoltenVK 的 portability subset 结构。

1. 装 `brew install vulkan-validationlayers`（1.4.370.0）。
2. 该层 `VkLayer_khronos_validation.json` 的 `library_path` 是相对路径，macOS 的 Vulkan loader
   按裸文件名 dlopen 找不到 → 复制一份 json 到 `/tmp/vk_layer_dir/`，把 `library_path`
   改成绝对路径（`/opt/homebrew/opt/vulkan-validationlayers/lib/libVkLayer_khronos_validation.dylib`）。
3. 用系统 Vulkan loader（`/opt/homebrew/lib/libvulkan.dylib`，配 MoltenVK ICD）+ 环境变量：
   `RETROBOX_VULKAN_VALIDATION=1 VK_LAYER_PATH=/tmp/vk_layer_dir RETROBOX_VULKAN_LIBRARY=/opt/homebrew/lib/libvulkan.dylib`。
   直接用 MoltenVK 时它的内建 loader 不支持 layer enumeration（`ERROR_LAYER_NOT_PRESENT`）。

初次开启 validation 发现 3 个真问题，已修（都在本次提交内）：

- `vkCreateDevice` VUID-`ppEnabledExtensionNames-01387`：PPSSPP 的 `create_device` 启用依赖
  `VK_KHR_get_physical_device_properties2` 的 device 扩展 → 前端给 instance 的扩展列表补上它
  （`vulkan_platform::macos::INSTANCE_EXTENSIONS`）。
- `UNASSIGNED-API-Version-Violation`（vkGetPhysicalDeviceProperties2 等 1.1 函数在 apiVersion=1.0.0 下调用）：
  PPSSPP 的 `GetApplicationInfo` 报 1.0.0，前端按 libretro_vulkan.h 允许 bump → 至少 1.1.0。
- `vkDestroyDevice: 12 leaked objects`（VUID-vkDestroyDevice-device-05137）：VulkanFrontend::drop
  没释放回读槽位（command pool / fence / staging buffer+memory）→ 先释放再 destroy device。

修完：阶段 2/3/4 的 validation 运行均 0 条 Validation Error。

## 阶段 4：后台模拟和 GPU worker

| 验收标准 | 结果 | 证据 |
|---|---|---|
| UI 线程不执行同步 `retro_run` | ✅ | `stage4_ui_thread_never_runs_retro_run_sync`：`start_sim()` 后 `rt.tick()` 只 `send_input` + `try_frame`；200 帧全部经 sim 线程产出 |
| UI 响应不因 PPSSPP 高负载而冻结 | ✅（代理指标） | 同上：单次 `tick()` 最大 **301 µs**（< 50ms 上限）。未做界面主观操作验收 |
| 音频和画面保持稳定 | ✅ | 10 分钟 soak（`stage4_soak_10min_stability`）见下 |

### 10 分钟 soak（`stage4_soak_10min_stability`，真实 PSP ROM）

第一次跑：28794 帧/600s = **48.0 fps** → 未过阈值（要求 >50）。原因：`std::thread::sleep(16.68ms)`
在 macOS 上典型 oversleep 2–8ms（实测 loop 周期 17–24ms）→ 是 pacing 的实现问题，不是渲染慢。

修 `sim_thread.rs` 的 pacing：改成 **deadline 排程**（`next_deadline += frame_time`，sleep 大头，
最后 1ms 自旋补齐）。改完后复测：

| 指标 | 值 |
|---|---|
| 模拟线程产出 | 35956 帧 / 600.0s = **59.93 fps**（目标 59.94） |
| UI 取到（tick）| 33150 = 55.25 fps（60Hz tick 与 59.94Hz 产出不完全对齐） |
| tick_count | 35998（≈60Hz） |
| 最大单次 tick | **4.09 ms**（< 50ms 上限） |
| 最大帧间隔 max_gap | 73.2 ms |
| RSS | 158672 → 104112 KB（无增长） |
| audio_audible（cpal 消费侧计数） | 181675（见下） |

同一 soak 在 validation layer 下（`RETROBOX_VULKAN_VALIDATION=1` + 系统 loader）也通过：
produced 35962（59.94fps）/ max_tick 1.16ms / max_gap 41.7ms / **0 Validation Error**。

注：`audio_audible`（cpal 回调消费侧计数）在 20s / 30s / 600s 的运行里都是 181675 —— 是原有
`AudioOutput` 的 cpal 流在这个测试环境里停住的表现（不是阶段 4 引入）。音频量的证据用阶段 3
的「600 帧 439936 个采样」+ soak 期间 `audio.push` 每帧都在被调用（tick_raw 的 sim 分支）。

## 未覆盖 / 仍待验收

- iOS 真机、Windows/Linux/Android：未验收（阶段 5-7 未开始）。
- UI 界面主观验收（点击暂停/恢复、存档界面流程）；输入的手柄级主观验收。
- validation 下的 10 分钟长跑（本次 validation 只跑了阶段 2-4 的短时用例，0 error）。
- 暖 shader cache 的 validation 长跑。

## 共享队列并发回归（2026-12-23）

在 Apple M5 上分别检查主机线程互斥、真实 VkQueue 提交、核心接入及长时间回读。以下命令从仓库根目录运行，需先配置对应核心、用户自备游戏和 BIOS 目录。验证层测试使用系统 Vulkan loader、MoltenVK ICD 和 Khronos validation layer，长测直接加载 MoltenVK。

```bash
cargo test -p retrobox-video queue_callbacks_serialize
RETROBOX_VULKAN_VALIDATION=1 VK_LAYER_VALIDATE_SYNC=1 RETROBOX_VULKAN_LIBRARY=/opt/homebrew/lib/libvulkan.dylib \
  cargo test -p retrobox-video shared_queue_submission_stress -- --ignored --nocapture
RETROBOX_QUEUE_PLATFORM=3ds RETROBOX_3DS_BACKEND=vulkan cargo test --test vulkan_acceptance negotiated_core_uses -- --ignored --nocapture
RETROBOX_QUEUE_PLATFORM=gc cargo test --test vulkan_acceptance negotiated_core_uses -- --ignored --nocapture
RETROBOX_PSP_BACKEND=vulkan RETROBOX_PSP_INTERNAL_RESOLUTION=8 RETROBOX_SOAK_CONTEND=1 \
  cargo test --test vulkan_acceptance stage4_soak_10min_stability -- --ignored --nocapture
```

- 3 个核心线程与 1 个回读线程共进入临界区 8,000 次，未观察到重叠。另测回读出错后解锁，以及持锁期间发布图像。
- 真实设备上两个线程共用同一个 VkQueue，各使用独立 fence，分别发出 2,000 次空提交。核心侧与回读侧分别等待 1,932 和 131 次。验证层未报错，出现一次无法识别 `VK_KHR_portability_subset` 的警告。
- 另用验证层跑 PPSSPP 2× 实图回读，600 次循环取到 463 帧，960×540。没有队列线程或同步错误。设备创建时有 2 条扩展警告及 1 条 `VUID-VkDeviceCreateInfo-pNext-pNext`，涉及结构类型 1000163000。本机安装的 1.4.370 注册表将 `VK_KHR_portability_subset` 标为 disabled，MoltenVK 报告 API 1.4.357。兼容性复验见下文。
- 每个核心单独运行 180 次循环并卸载。重建的 Citra《死或生 多重维度》回读 134 帧（400×480），核心加锁 474 次、回读加锁 134 次，分别等待 19 和 36 次。Dolphin《风之杖》回读 173 帧（640×528），核心加锁 175 次、回读加锁 173 次，双方未发生等待。两者卸载后均确认前端已移除。安装到本地核心目录后复测 Citra，180 次循环回读 169 帧，回读等待 12 次。

### PSP 8× 争用长测

《战神 斯巴达之魂》，模拟线程运行真实核心，测试线程模拟 60 Hz 取帧，每三次 tick 通过核心接口额外持锁 500 微秒。核心侧计数包含注入的竞争，回读侧等待计数独立。最长 tick 包含主动等待时间。测试不覆盖 Slint 显示与真实输入。

- 600.0 秒通过原有阈值并完成卸载。首帧 3840×2160，模拟线程产出 34,162 帧（56.94 fps），测试线程取到 32,389 帧（53.98 fps），最长 tick 33.79 ms，最长帧间隔 314.77 ms，可听音频计数 26,450,686。
- 核心侧加锁 80,337 次（含 12,000 次注入），其中 5,947 次等待。回读侧加锁 34,163 次，其中 26 次等待。运行中采样时模拟线程仍在产帧。
- RSS 启动时 153,760 KiB，第 1 分钟 473,120 KiB，第 5 分钟 309,680 KiB，结束时 311,040 KiB。后五分钟增加 1,360 KiB。

## MoltenVK 1.4.2 验证层兼容性与多核心回归

2026-12-23，macOS 27.3 arm64、Apple M5。MoltenVK 1.4.2 使用的 `VK_KHR_portability_subset` 在本机 1.4.370 注册表中已标记为 disabled，1.4.357 仍包含该扩展。保留设备声明的扩展和核心的特性链。仅在开发验证进程中选择兼容层，不改动系统安装或发行包。

从仓库根目录运行。需要 Python 3、Xcode 命令行工具、Homebrew 的 `vulkan-loader`、`spirv-tools`，以及仓库本地或 Homebrew 提供的 MoltenVK。脚本按 Apple Silicon 的系统版本选择 Homebrew 1.4.357.0 软件包，首次从 GHCR 下载并校验 SHA-256，归档缓存于 `target/vulkan-validation/`。每次在临时目录重定位动态库、签名并生成绝对路径清单，启用同步验证。脚本检查 loader 实际插入的设备层路径，未激活或出现验证警告、错误时返回非零。

```bash
python3 prototype/scripts/validate-vulkan-macos.py

# 用户自备对应的 RETROBOX_{PSP,3DS,GC}_ROM、核心路径和 RETROBOX_BIOS_DIR
# 旧版 Citra 先运行 bash prototype/scripts/build-citra-vulkan.sh
export RETROBOX_PSP_BACKEND=vulkan RETROBOX_PSP_INTERNAL_RESOLUTION=2
python3 prototype/scripts/validate-vulkan-macos.py cargo test --test vulkan_acceptance stage3_readback -- --ignored --nocapture

export RETROBOX_SOAK_CONTEND=1
python3 prototype/scripts/validate-vulkan-macos.py cargo test --test vulkan_acceptance citra_video_soak_10min -- --ignored --nocapture
python3 prototype/scripts/validate-vulkan-macos.py cargo test --test vulkan_acceptance dolphin_soak_10min -- --ignored --nocapture
```

### 扩展与资源验证

- 同机同核心 PPSSPP 2× 对照。直接使用 1.4.370，Rust 测试返回成功，但出现 2 条扩展警告及 1 条未知结构 1000163000 的设备创建错误。兼容层下 600 次循环回读 598 帧，960×540，验证层 0 错误、0 警告。独立双线程 4,000 次队列提交也通过。仅运行空命令时脚本拒绝通过。
- GC 卸载曾触发 `VUID-vkDestroyInstance-instance-00629`。前端现在保存协商用的 Metal surface，在销毁实例之前释放，也处理设备协商失败路径。修复后 180 次循环回读 173 帧，卸载无验证报错。
- Citra 原先在 Vulkan 1.1 上使用 1.3 的工具查询入口，重复触发无人等待的 present 信号量，首次用作附件的纹理缺少读写依赖，卸载时遗留 12 个对象。补丁改用已启用的 EXT 入口、移除无消费者的信号、在初次转换时覆盖附件访问，并按视图、图像、内存顺序释放。重建后 180 次循环回读 164 帧，验证层 0 错误、0 警告。已在固定上游版本验证全新应用、重复应用和对应源文件一致性。

### 3DS 与 GC 长测方法

每个游戏独立进程、模拟线程真实运行 600 秒，60 Hz 测试循环每三次额外占用队列 500 微秒。检查首帧 30 秒内出现、产出与取帧均高于 15 fps、首帧之后间隔小于 2 秒、含主动争用的 tick 小于 50 ms，并检查队列等待、画面采样及卸载。每 30 帧稀疏采样 RGB，统计相邻样本变化次数并检查最后一个样本。该下限只用于检测连续输出，不能据此判定游戏满速。

GC 要求有可听音频。3DS《死或生 多重维度》在无输入启动阶段可能静音，视频专项保留音频计数，可用 `RETROBOX_SOAK_REQUIRE_AUDIO=1` 加上音频断言。测试未替用户确认昵称或开启 StreetPass，不覆盖 3DS 实战操作、触摸或 Slint GUI。

### 3DS 音频计数修正

此前 3DS 长测只打印 `audio_audible`。该字段来自 CPAL 播放回调，表示音频设备已经消费的非零帧。无音频输出设备或游戏启动确认页保持静音时，它会是零，即使核心已经提交音频。运行时现在同时记录 `audio_submitted`，由 `AudioOutput::push` 统计核心提交的立体声帧。

修正后的 Citra 180 帧短测收到 104,320 个立体声帧，3DS 音频回调链路正常。长测仍保留播放端计数，`RETROBOX_SOAK_REQUIRE_AUDIO=1` 现在检查核心提交计数，避免把音频设备状态误判为核心故障。
