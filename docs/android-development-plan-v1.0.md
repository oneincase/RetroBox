# RetroBox Android 开发计划 v1.0

**建议先交付一个能离线玩 NES 的 ARM64 内测 APK。** 用户从系统文件选择器导入自己的游戏，用触屏或蓝牙手柄游玩，切到后台再回来能继续，进程被回收后也能读回最近一次成功存档。第二步用同一款游戏验证桌面与手机往返同步，再扩大核心范围。

本文细化 [平台路线 v0.3](./platform-adaptation-plan-v0.3.md) 的 v0.4+ Android 工作，沿用桌面 v0.3 稳定后启动的安排。所有里程碑均待实施。内测范围、工期和阈值为建议值，未改变 [总计划 F4](./final-development-plan-v1.0.md) 的双端目标或 [总 backlog](./final-development-backlog-v1.0.md) 的任务状态。

## 1. 交付顺序与估算

按一名熟悉 Rust 和 Android 的开发者、每周 5 个有效开发日、已有 ARM64 真机和合法测试样本估算。各行按串行累计，含对应开发与回归。A0 后按实际编译阻塞项重估。商店审核、采购、iOS 和全量核心移植另计。

| 阶段 | 前置与对应任务 | 预计人日 | 交付及通过条件 |
|---|---|---:|---|
| A0 构建与启动 | GFX-001、AUDIO-001、INPUT-003 接口盘点，PLAT-002 技术预研 | 3–5 | 从干净检出构建 ARM64 APK，真机冷启动进入 Slint，触摸按钮能更新 Rust 状态，后台返回和退出各 5 次无崩溃 |
| A1 单核出帧 | A0，PLAT-002 | 4–6 | 包内 FCEUmm 通过 ABI 探针，加载合法测试样本，连续 10 分钟有画面和声音，退出再启动另一局无残留音频 |
| A2 离线游戏库 | A1，LIB-003、PLAT-002 | 3–4 | 通过系统选择器导入单个 .nes，重启后从最近游玩进入，重复导入不增行，取消或空间不足不留坏条目 |
| A3 手机操作 | A1，可与 A2 并行，INPUT-003、UI-012、UI-014 | 4–6 | 横屏方向键与 A/B 可同时长按，手柄热插拔、焦点切换、系统返回和触摸取消均不粘键 |
| A4 存档与恢复 | A2、A3，PLAT-002 | 4–6 | 产出离线内测 APK。手动存读、自动保存、旋转、锁屏、进程重建、存储写满均通过第 4 节 |
| A5 跨端往返 | A4，F4 同步子集 | 5–8 | Android 和桌面完成配对、加密同步、两端恢复、离线冲突保留及设备移除复测 |
| A6 候选包 | A5，PLAT-004、LEGAL-002 的 Android 部分 | 4–6 | ARM64 签名 APK 和 AAB 测试分发均通过第 4 节，附兼容清单、许可材料和测试记录 |

**排期参考**　A4 累计 18–27 人日，A6 累计 27–41 人日。原 PLAT-002 的 8 天仅按平台壳和构建预算理解。A6 只代表已验收核心的 Android 候选包，跨平台任务仍需 iOS 独立验收。

## 2. 第一轮开发清单

建议按以下顺序拆提交，每次保留桌面默认构建和测试。首轮最重要的判断是手机能否可靠地启动 Rust UI、加载包内核心并连续出帧。

1. **复现宿主基线。** [Gradle 配置](../platforms/android/app/build.gradle) 当前为 minSdk 26、compileSdk/targetSdk 35，先以此做预研。记录 JDK、Gradle、SDK、NDK、Rust 和 cargo-ndk 版本，补齐可复现的工具安装脚本。先运行现有 Java 仪器测试，记录失败原因。[MainActivity](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 当前只显示固定文字，不能以此判断 Keystore 或 Rust 可用。
2. **打通移动入口。** 优先在 retrobox-app 拆出 Android 专用 cdylib 入口，使用锁文件对应的 Slint 1.19.1 验证 Android Activity 后端。明确唯一事件循环负责人，保留 Java 文件选择和凭据接口。逐个检查 app、ui、emulator、video 的目标依赖，隔离桌面窗口、文件对话框、更新器、gilrs 和桌面核心子进程。若共享入口牵连过多桌面代码，改用薄 Android 宿主 crate 直接依赖服务层，记录取舍。
3. **建立可重复构建。** 用 cargo-ndk 构建 aarch64-linux-android，Gradle 在合并原生库前自动构建并收集 arm64-v8a 产物。CI 检查 APK 内宿主、核心、依赖库的 ABI、符号、页对齐和体积。保留独立调试符号。签名凭据由发布环境注入，仓库只保存源码、版本锁定和脚本。
4. **只加载一个核心。** 复用 [平台解析](../crates/retrobox-domain/src/platform/resolve.rs) 和现有核心版本锁定。建立核心 ID 到包内库名的映射，验证实际安装后的加载路径、retro_api_version、加载、运行、卸载与再次加载。禁止从导入目录加载可执行库。首轮直接使用私有目录中的开发样本，A2 再接用户导入。
5. **验证线程与音画。** 复用 [SimThread](../crates/retrobox-emulator/src/sim_thread.rs) 同进程单会话，绕开 [桌面 worker](../crates/retrobox-emulator/src/core_process.rs)。软件帧先走有界队列，消费落后时保留最新画面。验证 cpal 输出、音频焦点丢失与耳机切换。记录模拟速度、呈现帧间隔、音频欠载和内存。原生核心崩溃可能终止整个应用，异常退出后回游戏库，禁止自动重启故障核心。

预研可先在仓库根执行下列检查。Gradle 命令依赖本机工具和已连接设备，当前工程未附 wrapper。单独构建现有 Java APK 不能通过 A0。

```sh
rustup target list --installed
cargo tree -p retrobox-app --target aarch64-linux-android -e features
cargo check -p retrobox-platform --target aarch64-linux-android
adb devices -l
(cd platforms/android && gradle :app:assembleDebug :app:connectedDebugAndroidTest)
```

## 3. 用户流程与工程边界

### 导入和游戏库

- 首屏提供「导入游戏」和「继续游戏」。用 SAF 选择文件，通过 ContentResolver 流式复制到私有临时文件，同步计算现有内容哈希，校验格式和大小后原子提交，再更新索引。首轮只接受未压缩 .nes，沿用 128 MiB 小文件上限，未知长度也按实际字节限制。拒绝伪造扩展名，取消或失败清理临时文件。
- 导入后从私有副本启动，原文件移动不影响游玩。删除时分别确认本地副本与存档，默认保留存档。封面缺失用占位图，断网可完成 A4。无需全盘访问权限。
- 文件读取、哈希、图片解码、存档写入、网络和凭据调用进入有界工作池。按游戏 ID 合并在途请求，用 upgrade_in_event_loop 回投，单行 set_row_data 更新。旋转或退出后丢弃过期回调。

### 触控和手柄

- 竖屏优先展示游戏库，横屏优先游玩。复用 [VirtualPad](../crates/retrobox-ui/ui/components/virtual_pad.slint)，按安全区布局，保留可调透明度、大小与位置。小屏检查菜单、存档槽和退出按钮可达，避免依赖桌面 760×480 最小窗口。
- 按触点 ID 维护按键集合，支持滑出松开、斜向移动和多指组合。蓝牙手柄先支持 P1，映射 Android 按键及摇杆轴，处理死区和重连。失焦、断连和取消时释放对应输入。返回键依次关闭浮层、暂停游戏、确认退出。
- 若 Slint 层无法稳定区分多个触点，在 Activity 层采集原始事件并转发同一输入模型，避免一次操作重复触发。

### 存档和生命周期

- 分开管理原生 SRAM 与即时存档。运行中定期检查脏 SRAM，暂停、切后台和主动退出触发保存。模拟线程在帧边界取一致快照，由后台串行写入临时文件，校验后原子替换并保留上一份。主动退出显示保存结果，失败可重试。进程突杀只承诺恢复最后成功提交的版本。
- 失焦立即停输入、暂停模拟并静音。界面重建只重新绑定显示表面，禁止重复启动核心。回前台后先显示暂停页，由用户继续。以游戏哈希、核心标识和版本检查状态兼容性，不兼容时保留原件并优先提示读取兼容的原生存档。
- A5 沿用 [同步设计](./sync-design-v1.0.md)。先核对 [AndroidKeystoreStore](../crates/retrobox-platform/src/android/credentials.rs) 的 JNI 引用生命周期、后台类加载、异常处理及线程约束，将应用 Context 和 JavaVM 注入实际 CredentialStore 调用链。[default_store](../crates/retrobox-platform/src/credentials.rs) 当前返回 NativeCredentialStore。补 Rust → Java → Keystore 重启读写删除测试，[现有忽略测试](../crates/retrobox-app/tests/platform/android_credentials.rs) 仅检查环境变量。
- 使用自托管 HTTPS WebDAV 与桌面端配对验证。仅同步明确允许的存档及元数据，不上传 ROM、BIOS 或明文凭据。两端离线修改时保留两份并让用户选择。手机缺少核心时保留云端记录并禁用启动，禁止以空存档覆盖。凭据不可用时关闭同步，保留本地游玩。

## 4. 真机验收与发布决策

至少覆盖一台接近最低支持版本的 ARM64 设备和一台较新设备，尽量覆盖 Adreno 与 Mali。另测 16 KiB 页环境及一只实体蓝牙手柄。缺少目标设备时明确记录未覆盖项，模拟器结果单列。

| 场景 | 操作与建议通过标准 |
|---|---|
| 基础流程 | 飞行模式全新安装，导入、启动、暂停、存档、退出、冷启动读档连续 3 轮，进度一致。另测同名不同内容、重复文件、取消与空间不足 |
| 生命周期 | 锁屏、切应用、旋转各 10 次，无重复会话、后台音频或粘键。后台回收进程后读档，模拟写入中断，上一份有效存档仍能打开 |
| 长稳与功耗 | 每机同样本连续运行 30 分钟，固定亮度并记录电量、热状态、内存和音频欠载。默认关闭超分和插帧，建议至少 95% 的 1 秒窗口达到核心标称速度的 95%，末 5 分钟均速较首 5 分钟下降不超过 10%，无崩溃、ANR 或持续爆音 |
| 跨端 | 桌面存档 → 手机续玩 → 桌面再恢复，分别测 SRAM 和兼容即时档。断网重试、错误凭据、冲突、设备移除和密钥轮换后复测，失败不丢本地进度 |
| 分发 | 直接安装签名 APK，并从 AAB 生成设备安装包验证原生库加载。覆盖旧版升级保留存档。发布前复核目标 SDK、渠道规则、核心许可、源码提供方式、隐私说明和备份排除项 |

每次记录提交号、构建类型、设备与系统、核心版本、合法样本哈希、步骤、预期、实测和脱敏日志。涉及 crates 或构建脚本时执行 cargo test，保留环境相关 ignored 测试。只将实际结果写入 [进度文档](./kickoff-status-v1.0.md)，完成总任务时同步更新 backlog 的 Markdown 和 CSV。

## 5. 扩充核心与范围控制

沿用 [原平台计划 §7](./platform-adaptation-plan-v0.2.md) 的分级目标。以下是验证批次，内测单核通过不代表 Tier 1 已全部交付。原表数量和列举项存在差异，出包时以逐项验收清单为准。

- **第二批**优先 GB/GBC（Gambatte）、GBA（mGBA），复用小文件导入，重点验证 SRAM、不同屏幕比例和切换游戏。其余 Tier 1 按许可与测试样本逐个纳入。NDS 增加双屏触控和 BIOS 验收，光盘平台先补目录授权、多文件映射、随机读取和权限失效恢复。
- **第三批**单独评估 PSP、N64、Dreamcast。先验证 GLES/Vulkan、资源打包、热控和崩溃恢复，再决定是否采用独立进程 Service。原生库随签名包或代码模块交付，资源包仅放数据。重型核心或分发条件未通过时留在实验构建。
- **高负载核心预研**按[五款核心接入评估](./android-heavy-core-assessment-v1.0.md)先验证 GameCube、3DS，同期预检 PS2，随后验证 PS Vita 与 Wii U。通过真机验收后再决定发行批次。
- **后续另排**包括 J2ME、局域网联机、画质增强和自动更新。首轮不承诺桌面全平台覆盖，也不以 S3 或 iOS 完成为 Android 内测前置条件。
