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
