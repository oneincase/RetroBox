# Android ARM64 五款模拟器核心接入评估 v1.0

**建议先验证 GameCube 和 3DS，PS2 同期做页大小专项预检，随后验证 PS Vita 和 Wii U。** 五项均可提前预研，不阻塞 [Android 计划](./android-development-plan-v1.0.md) A4 离线版。排序依据是验证成本、代码复用和失败影响。尚无 RetroBox Android 性能排名。

## 1. 可用证据与接入判断

[Libretro ARM64 每日构建目录](https://buildbot.libretro.com/nightly/android/latest/arm64-v8a/) 在本次核对时列有下表五个文件（省略共同后缀 `_libretro_android.so.zip`）。目录会滚动更新，文件名只能证明存在构建。每个候选包仍要核对来源、提交、补丁及运行时 `retro_get_system_info`，尤其不能凭名称认定与桌面核心同版。

| 建议顺序 | 平台及目录名 | 已核对的依据 | 首个真机实验与停止条件 |
|---|---|---|---|
| 1 | GameCube · dolphin | [Android AArch64 构建配方](https://github.com/libretro/libretro-super/blob/master/recipes/android/cores-android-aarch64) 指向 libretro/dolphin。单屏可先验证通用 3D 渲染和手柄 | 用自备 GC 镜像，确认与 PS2 ISO 正确区分。核对 Sys 资源、Vulkan 出帧、双摇杆和模拟肩键，保存到记忆卡后完全退出再读。若核心要求未实现的上下文，先修宿主，不扩到 Wii |
| 2 | 3DS · citra | 仓库基线 [ffd1281 的 CI](https://github.com/libretro/citra/blob/ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3/.gitlab-ci.yml) 有 Android ARM64 作业，指定 NDK 29.0.14206865 | 从相同提交构建，逐项核对桌面 Vulkan 补丁适用性。测试上下屏、横竖切换、下屏四角与中心点、触笔和虚拟按键并发。黑屏、错触或重建后花屏均阻止开放。暂不同时引入第二款 3DS 核心 |
| 3 | PS2 · pcsx2 | [ParaLLEl PS2 构建配置](https://github.com/libretro/parallel-ps2/blob/master/.gitlab-ci.yml) 有 Android ARM64 作业。[其 ARM64 说明](https://github.com/libretro/parallel-ps2) 记录了非 Apple 平台的 4 KiB 页假设，实测描述来自 Linux。尚未确认目录中的 pcsx2 与该分支对应 | **先查源码与构建身份**，分别在 4 KiB、16 KiB 系统验证加载、用户自备 BIOS、进入实机操作、记忆卡和重启。若仅小页通过，仅在已验证配置内测。若更换为 Play!，独立建立核心 ID，另验兼容性和存档 |
| 4 | PS Vita · vita3k | [锁定版 ce7eba3 的 CI](https://github.com/WizzardSK/vita3k-libretro/blob/ce7eba3f2e15b0d300730075f2b0acb16af9495f/.github/workflows/libretro.yml) 使用 Android API 28。上游[核心说明](https://github.com/WizzardSK/vita3k-libretro) 要求 Vulkan 路径至少 1.1，并区分 URI 与目录加载 | 先测合法单文件 VPK、固件巡检、前后触摸、双摇杆及账户与游戏存档隔离。再测大文件直读。缺少固件给出提示，不能让安装目录、缓存或其他游戏存档进入同步包 |
| 5 | Wii U · cemu | [锁定版 4276022 的 Makefile](https://github.com/libretro/parallel-gx2/blob/4276022ee50d1164c0c224b99d7dc9b1bca268cd/Makefile) 有 android-arm64，默认 API 28，目标名 parallel_gx2。与目录中的 cemu 需单独核对 | 先用单文件 WUA 验证 Vulkan 设备特性协商、主屏与 GamePad 切换、触摸映射、内存峰值和原生存档。若连续切换出现设备丢失、进程回收或持续降速，保留实验状态，暂缓多文件目录 |

## 2. 先解决的共用问题

1. **宿主与核心分开设门槛。** [宿主](../platforms/android/app/build.gradle) 当前 minSdk 26。Vita3K 和 ParaLLEl GX2 先按 API 28 及以上配置验证，低版本不加载这两个库。构建参数不能直接推算绝对最低版本。无需为两个实验核心抬高全应用门槛。
2. **确认能持续显示。** [render_fit.rs](../crates/retrobox-emulator/src/libretro/render_fit.rs) 对五者均优先 Vulkan。逐核心记录实际请求和启用的扩展、帧同步、旋转及 Surface 重建。只有实测支持 GLES 才开放回退，桌面 OpenGL Core 与 GLES 不能直接互换。先用原生倍率，关闭超分、插帧和额外滤镜。
3. **单独验证大文件。** A2 的小 ROM 路径不足以覆盖这五项。首轮只用私有目录内合法样本，随后验证 SAF 文件描述符可寻址性、授权失效、空间不足和中断清理。禁止把整个镜像读入内存。若核心依赖路径且文件无法随机读，先提示所需空间并由用户选择复制。
4. **按能力显示存档入口。** [Vita3K 源码](https://github.com/WizzardSK/vita3k-libretro/blob/ce7eba3f2e15b0d300730075f2b0acb16af9495f/vita3k/libretro/libretro_vita3k.cpp) 与 [Cemu 说明](https://github.com/libretro/parallel-gx2/blob/4276022ee50d1164c0c224b99d7dc9b1bca268cd/README.md) 对应版本均不支持即时存档。复用 [按游戏隔离的原生存档](../crates/retrobox-save/src/scoped_dir.rs)，在游戏完成保存且核心写入结束后打包。退出前提示用户先在游戏内保存。其余三项分别测序列化和恢复，未通过时不承诺跨端即时续玩。
5. **限制故障影响。** 早期用独立测试 APK，先验证退出后能重新加载。出现原生崩溃时保留脱敏日志，禁用自动恢复故障会话。进入主应用前优先验证独立进程 Service 的异常退出、存档一致性和画面传输开销。

## 3. 建议投入与决策

- **现在可做，预计 1–2 人日**。固定候选源码和构建记录，核对产物名、AArch64、依赖库、页对齐和许可，优先消除 PS2 来源不明与 Wii U 名称差异。静态检查不能替代运行时页大小测试。
- **A1 后，预计 5–8 人日**。增加共用 Vulkan 测试入口和大文件样本路径，以 GameCube 验证第一条完整链路，再接 3DS。其余每项先限定 1–2 人日做启动验证。估算不含驱动修复、核心移植、进程隔离和发布回归。
- **进入公开测试前**，建议每个平台至少选择两款合法样本，覆盖 Adreno 与 Mali。各执行 30 分钟游玩、10 次前后台切换、3 次完全退出读档。按 [A6 指标](./android-development-plan-v1.0.md) 记录模拟速度、温度趋势、内存峰值、音频欠载及失败场景。按设备、驱动、核心版本和游戏列出通过范围，未测组合保持实验标记。

本次完成源码和上游构建目录核对。检查时 adb 未列出设备，本机 Rust 未安装 aarch64-linux-android 目标。未编译或执行这五款 Android 核心，未测帧率、功耗或游戏兼容率。
