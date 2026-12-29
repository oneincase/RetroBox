# RetroBox Android 开发计划 v1.1（审计修订）

**建议先交付一个能离线玩 NES 的 ARM64 内测 APK。** 用户从系统文件选择器导入自己的游戏，用触屏或蓝牙手柄游玩，切到后台再回来能继续，进程被回收后也能读回最近一次成功存档。第二步用同一款游戏验证桌面与手机往返同步，再扩大核心范围。

本文细化 [平台路线 v0.3](./platform-adaptation-plan-v0.3.md) 的 v0.4+ Android 工作，沿用桌面 v0.3 稳定后启动的安排。所有里程碑均待实施。内测范围、工期和阈值为建议值，未改变 [总计划 F4](./final-development-plan-v1.0.md) 的双端目标或 [总 backlog](./final-development-backlog-v1.0.md) 的任务状态。

## 0. 审计结论与适用范围

**可启动 A0 技术预研，暂不承诺候选包日期或五款高负载核心的发布版本。** 本版继承 [v1.0](./android-development-plan-v1.0.md) 的有效约束。以下发现尚待修复。P0 挡住相应阶段交付，P1 在指定阶段退出前处理。桌面稳定性仍按[桌面发布检查](./desktop-release-readiness-v1.0.md)独立判断。

| 编号 | 证据与影响 | 责任与关闭标准 |
|---|---|---|
| P0-1 | Android 依赖树只有 android-activity 0.6.2 的空 default 特性。该版本源码在 native-activity 和 game-activity 都未选中时直接 compile_error。当前 [app](../crates/retrobox-app/Cargo.toml) 无 cdylib 声明，[Manifest](../platforms/android/app/src/main/AndroidManifest.xml) 只启动普通 Activity | PLAT / A0。按 [Slint Android 入口](https://docs.rs/slint/1.19.1/slint/android/index.html)启用 backend-android-activity-06，确认唯一 NativeActivity 路径、库名和 android_main，完成 Slint 初始化。Java 桥由同一宿主调用。依赖树、编译、安装和触摸回调都通过 |
| P0-2 | [凭据桥](../crates/retrobox-platform/src/android/credentials.rs)隔离检查复现两处 E0597 和一处 E0382。value 借用超出分支，result.l() 消耗同一值两次，末尾字符串借用超过 object 生命周期。另有未使用的 JNIEnv，平台 crate 禁止警告。当前 app 依赖该 crate | PLAT / A0。先修类型和所有权，使用真实全局引用管理应用上下文。Android 目标编译平台层和宿主均无错误。不能靠删除模块或放宽警告通过 |
| P0-3 | [Java 桥](../platforms/android/app/src/main/java/com/retrobox/security/CredentialBridge.java)读取失败和缺失都返回 null，写入失败也可能返回 null，Rust set 将 Ok(None) 映射成成功。配对可能显示成功却无法恢复 | PLAT、SYNC / A5。明确缺失、失败、成功三种结果，持久化失败时不得显示配对成功。注入写失败、密钥不可用和进程重启，验证不覆盖旧凭据、不回退明文、本地仍可玩 |
| P0-4 | 私有目录和偏好文件可能进入[系统备份](https://developer.android.com/identity/data/autobackup)。现有 Manifest 未定义排除规则。等到 A6 再处理会影响内测数据 | PLAT / A2 首次导入前。将 ROM、BIOS、凭据、配对材料、缓存及默认本地存档排除出自动备份和设备迁移，覆盖新旧规则。用合成数据做备份恢复测试，确认显式同步之外没有带走这些文件 |
| P1-1 | [AGP 8.5.2](../platforms/android/build.gradle) 与 compileSdk 35 超出 [8.5 的官方支持范围](https://developer.android.com/build/releases/agp-8-5-0-release-notes)，不能据此断言一定构建失败 | PLAT / A0。保留 API 35 时选用[支持 35 的 AGP](https://developer.android.com/build/releases/agp-8-6-0-release-notes)及匹配 Gradle、JDK，干净环境重复构建。发布前另核渠道要求 |
| P1-2 | [仪器测试](../platforms/android/app/src/androidTest/java/com/retrobox/CredentialBridgeInstrumentedTest.java)用 retrobox.metadata.test 读，而 MainActivity 迁移写 retrobox.metadata。另两项分别吞掉连接异常及直接读写文件，不能证明产品处理认证失败与离线缓存 | QA / A0 修正测试命名空间并隔离测试数据，A5 用可控服务返回 401 和断网，走实际客户端和缓存路径。保留原有环境依赖测试，增加断言确保失败路径确实执行 |
| P1-3 | 同进程原生崩溃无法保证当场返回游戏库。A4 原引用整张验收表还会提前依赖 A5、A6 | EMU、QA / A4。用测试进程异常终止模拟故障，下一次冷启动回库，保留最近有效存档。按第 4 节分阶段签收 |
| P1-4 | 原 PLAT-002 已包含导入、运行、触摸与蓝牙手柄。原 8 天估算与 A0–A4 有重叠。Android 单核跑通也不能关闭跨端任务 | 项目负责人 / A0 后按实测重估，按第 1 节映射签收，禁止重复计费或把建议版本写成已交付 |

**检查范围。** 本次执行 Android 目标的 cargo tree --locked，确认还引入 rfd、gilrs、cpal/oboe、Slint winit 和两版 jni。依赖存在本身不代表编译失败。用临时 Rust 2021 工程复制领域 credentials.rs 与 Android 凭据模块，只移除后者首行平台条件，沿用仓库锁文件、jni 0.21.1 和 rustc 1.97.1，执行宿主 cargo check --offline 得到 P0-2。未修改产品源码。检查时未安装 Rust Android 目标，PATH 未发现 gradle，adb 无连接设备。未执行 Android 交叉编译、仪器测试或真机性能验证。

## 1. 交付顺序与估算

按一名熟悉 Rust 和 Android 的开发者、每周 5 个有效开发日、已有 ARM64 真机和合法测试样本估算。各行按串行累计，含对应开发与回归。下表保留 v1.0 的工作量基线，未单独估入审计新增修复。A0 后按实际编译阻塞项重估。商店审核、采购、iOS 和全量核心移植另计。

| 阶段 | 前置与对应任务 | 预计人日 | 交付及通过条件 |
|---|---|---:|---|
| A0 构建与启动 | GFX-001、AUDIO-001、INPUT-003 接口盘点，PLAT-002 技术预研 | 3–5 | 关闭 P0-1、P0-2、P1-1，修正 P1-2 迁移测试。从干净检出构建 ARM64 APK，真机冷启动进入 Slint，触摸按钮能更新 Rust 状态，后台返回和退出各 5 次无崩溃 |
| A1 单核出帧 | A0，PLAT-002 | 4–6 | 包内 FCEUmm 通过 ABI 探针，加载合法测试样本，连续 10 分钟有画面和声音，退出再启动另一局无残留音频 |
| A2 离线游戏库 | A1，LIB-003、PLAT-002 | 3–4 | 先关闭 P0-4。通过系统选择器导入单个 .nes，重启后从最近游玩进入，重复导入不增行，取消或空间不足不留坏条目 |
| A3 手机操作 | A1，可与 A2 并行，INPUT-003、UI-012、UI-014 | 4–6 | 横屏方向键与 A/B 可同时长按，手柄热插拔、焦点切换、系统返回和触摸取消均不粘键 |
| A4 存档与恢复 | A2、A3，PLAT-002 | 4–6 | 产出离线内测 APK。手动存读、自动保存、旋转、锁屏、进程重建、存储写满通过第 4 节对应阶段检查 |
| A5 跨端往返 | A4，F4 同步子集 | 5–8 | 关闭 P0-3、P1-2。Android 和桌面完成配对、加密同步、两端恢复、离线冲突保留及设备移除复测 |
| A6 候选包 | A5，PLAT-004、LEGAL-002 的 Android 部分 | 4–6 | ARM64 签名 APK 和 AAB 测试分发通过第 4 节对应阶段检查，附兼容清单、许可材料和测试记录 |

**排期参考**　A4 累计 18–27 人日，A6 累计 27–41 人日。PLAT-002 的 8 天与 A0–A4 重叠，不再叠加。A4 记录真机功能证据，A6 补齐 APK/AAB 后再核对 PLAT-002 全部验收项。A6 只代表已验收核心的 Android 候选包，跨平台任务仍需 iOS 独立验收。

**费用与工期边界。** A4、A6 的数字只覆盖 NES 主线。A0 结束时用实际耗时替换 A0 估值，把尚未包含的备份、测试修复、同步故障注入、签名升级与设备补测逐项估算后再加到余下阶段。未关闭阻塞项时保留区间，不给发布日期。单人承担高负载预研时另计 1–2 + 5–8 + 3 × (1–2) = 9–16 人日，合计基线 36–57 人日，也只到五款核心初验。多核心产品化、其余 Tier 1 和 PSP 等第三批仍未估算。

## 2. 第一轮开发清单

建议按以下顺序拆提交，每次保留桌面默认构建和测试。首轮最重要的判断是手机能否可靠地启动 Rust UI、加载包内核心并连续出帧。

1. **复现宿主基线。** [Gradle 配置](../platforms/android/app/build.gradle) 当前为 minSdk 26、compileSdk/targetSdk 35，先以此做预研。记录 JDK、Gradle、SDK、NDK、Rust 和 cargo-ndk 版本，补齐可复现的工具安装脚本。先运行现有 Java 仪器测试，记录失败原因。[MainActivity](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 当前只显示固定文字，不能以此判断 Keystore 或 Rust 可用。
2. **打通移动入口。** 优先在 retrobox-app 拆出 Android 专用 cdylib 入口，使用锁文件对应的 Slint 1.19.1 验证 Android Activity 后端。明确唯一事件循环负责人，新增 Java 文件选择接口，保留凭据桥。逐个检查 app、ui、emulator、video 的目标依赖，隔离桌面窗口、文件对话框、更新器、gilrs 和桌面核心子进程。若共享入口牵连过多桌面代码，改用薄 Android 宿主 crate 直接依赖服务层，记录取舍。
3. **建立可重复构建。** 用 cargo-ndk 构建 aarch64-linux-android，Gradle 在合并原生库前自动构建并收集 arm64-v8a 产物。CI 检查 APK 内宿主、核心、依赖库的 ABI、符号、页对齐和体积。保留独立调试符号。签名凭据由发布环境注入，仓库只保存源码、版本锁定和脚本。
4. **只加载一个核心。** 复用 [平台解析](../crates/retrobox-domain/src/platform/resolve.rs)。单独锁定 Android FCEUmm 来源、提交、补丁与构建参数，记录许可证和随包源码提供方式。建立核心 ID 到包内库名的映射，验证实际安装后的加载路径、retro_api_version、加载、运行、卸载与再次加载。禁止从导入目录加载可执行库。首轮直接使用私有目录中的开发样本，A2 再接用户导入。
5. **验证线程与音画。** 复用 [SimThread](../crates/retrobox-emulator/src/sim_thread.rs) 同进程单会话，绕开 [桌面 worker](../crates/retrobox-emulator/src/core_process.rs)。软件帧先走有界队列，消费落后时保留最新画面。验证 cpal 输出、音频焦点丢失与耳机切换。记录模拟速度、呈现帧间隔、音频欠载和内存。原生核心崩溃可能终止整个应用，异常退出后的下一次冷启动回游戏库，禁止自动重启故障核心。

预研可先在仓库根执行下列检查。Gradle 命令依赖本机工具和已连接设备，当前工程未附 wrapper。单独构建现有 Java APK 不能通过 A0。

```sh
rustup target list --installed
cargo tree --locked -p retrobox-app --target aarch64-linux-android -e features
cargo tree --locked -p retrobox-app --target aarch64-linux-android -i android-activity -e features
cargo check --locked -p retrobox-platform --target aarch64-linux-android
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

A4 验收基础流程和生命周期，附 A3 手柄结果与 P0-4 备份恢复证据。A5 增加跨端及凭据故障测试，A6 在签名构建重跑全部场景。A4 即记录性能基线，A6 判定长稳。A4 不依赖 WebDAV、签名发布或 AAB。

至少覆盖一台接近最低支持版本的 ARM64 设备和一台较新设备，尽量覆盖 Adreno 与 Mali。另测 16 KiB 页环境及一只实体蓝牙手柄。缺少目标设备时明确记录未覆盖项，模拟器结果单列。

| 场景 | 操作与建议通过标准 |
|---|---|
| 基础流程 | 飞行模式全新安装，导入、启动、暂停、存档、退出、冷启动读档连续 3 轮，进度一致。另测同名不同内容、重复文件、取消与空间不足 |
| 生命周期 | 锁屏、切应用、旋转各 10 次，无重复会话、后台音频或粘键。后台回收进程后读档，模拟写入中断，上一份有效存档仍能打开 |
| 长稳与功耗 | 每机同样本连续运行 30 分钟，固定亮度并记录电量、热状态、内存和音频欠载。默认关闭超分和插帧，建议至少 95% 的 1 秒窗口达到核心标称速度的 95%，末 5 分钟均速较首 5 分钟下降不超过 10%，无崩溃、ANR 或持续爆音 |
| 跨端 | 桌面存档 → 手机续玩 → 桌面再恢复，分别测 SRAM 和兼容即时档。断网重试、错误凭据、冲突、设备移除和密钥轮换后复测，失败不丢本地进度 |
| 分发 | 直接安装签名 APK，并从 AAB 生成设备安装包验证原生库加载。覆盖旧版升级保留存档。发布前复核目标 SDK、渠道规则、核心许可、源码提供方式、隐私说明和备份排除项 |

- **性能口径**从进入可操作游戏后连续采样 1,800 个一秒窗口，至少 1,710 个达标。速度按实际完成的模拟帧数除以该窗口的核心目标帧数计算，显示重复帧、插帧不计。固定样本和操作路线，后台切换另测。电量、温度及内存先记录基线，未制定阈值前不宣称功耗达标。
- **安装与升级**用相同签名、相同 applicationId 和递增 versionCode 从上一内测包升级。首版缺历史包时用两个连续构建演练。分别验证 APK 和 AAB 拆分安装后的库名、加载、签名与存档。按 [Android 页大小指南](https://developer.android.com/guide/practices/page-sizes)分别检查每个原生库 ELF LOAD 段、生成 APK 的 zipalign -c -P 16 -v 4 及真实页大小环境运行。单纯隐藏不兼容核心无法消除随包库的对齐问题，未通过的库不进入相应发行包。
- **决策记录**每项填写通过、失败、未测或不适用及理由。必测项未通过或缺证据时，不对对应设备或渠道宣称支持。另附 Android 与桌面各自版本、安装来源、签名通道及失败复现步骤。

每次记录提交号、构建类型、设备与系统、核心版本、合法样本哈希、步骤、预期、实测和脱敏日志。涉及 crates 或构建脚本时执行 cargo test，保留环境相关 ignored 测试。只将实际结果写入 [进度文档](./kickoff-status-v1.0.md)，完成总任务时同步更新 backlog 的 Markdown 和 CSV。

## 5. 扩充核心与范围控制

此前讨论的 v0.4.0–v0.4.5 仅为候选顺序，不作为版本承诺。A6 对应单核候选包。每一批进入公开包前均要重新验证存档、输入、长稳、安装升级和许可。五款核心按[专项评估](./android-heavy-core-assessment-v1.0.md)执行，新增以下证据要求。

| 核心 | 进入下一阶段前需要的证据 |
|---|---|
| Dolphin | 分别验证 Android 核心实际接受的上下文、Sys 资源和记忆卡重启读回，独立应用表现不计入 |
| Citra | 使用项目锁定提交复现 Android 构建，保存补丁差异、双屏坐标和旋转回归记录 |
| PCSX2 / ParaLLEl PS2 | 先确定构建来源与提交，不能由 nightly 文件名推断。未完成页大小和记忆卡验证前，可行性标为待定，Play! 另计 |
| Vita3K | API 28 是候选构建参数。分别验固件失败提示、前后触控及按账户和游戏隔离的原生存档，隐藏即时档操作 |
| ParaLLEl GX2 | 本地源码快照 2cd86b5 与桌面脚本默认 4276022 不同，按完整提交复现并核对 cemu 与 parallel_gx2 的产物映射，验证 GamePad、内存峰值与原生存档 |

沿用 [原平台计划 §7](./platform-adaptation-plan-v0.2.md) 的分级目标。以下是验证批次，内测单核通过不代表 Tier 1 已全部交付。原表数量和列举项存在差异，出包时以逐项验收清单为准。

- **第二批**优先 GB/GBC（Gambatte）、GBA（mGBA），复用小文件导入，重点验证 SRAM、不同屏幕比例和切换游戏。其余 Tier 1 按许可与测试样本逐个纳入。NDS 增加双屏触控和 BIOS 验收，光盘平台先补目录授权、多文件映射、随机读取和权限失效恢复。
- **第三批**单独评估 PSP、N64、Dreamcast。先验证 GLES/Vulkan、资源打包、热控和崩溃恢复，再决定是否采用独立进程 Service。原生库随签名包或代码模块交付，资源包仅放数据。重型核心或分发条件未通过时留在实验构建。
- **高负载核心预研**按[五款核心接入评估](./android-heavy-core-assessment-v1.0.md)先验证 GameCube、3DS，同期预检 PS2，随后验证 PS Vita 与 Wii U。通过真机验收后再决定发行批次。
- **后续另排**包括 J2ME、画质增强与更多桌面独占核心。高负载 3D 扩展与 LAN 联机已完成阶段 2/3 代码实现、主机/NDK 检查与离线多核心打包，真机实拍与长稳验收将在下次连接小米 15 设备时开展。

## 6. 阶段 2 / 阶段 3 增量实现对齐说明（2026-12-28）

- **全 21 核心 / 23 平台覆盖**：[`build-cores-android.sh`](../prototype/scripts/build-cores-android.sh) 与 [`platforms.rs`](../crates/retrobox-android/src/platforms.rs) 在阶段 1（14 核 / 16 平台）与阶段 2（+`PicoDrive`/`Beetle Saturn`/`Beetle PC-FX`/`MAME 2003-Plus` + `Sega CD`）基础上，阶段 3A 新增构建并校验 `libflycast_libretro.so`（Dreamcast `.gdi`/`.cdi`/`.chd`）、`libdolphin_libretro.so`（GameCube `.iso`/`.rvz` 等 + 随包 `assets/dolphin-emu/Sys/{totaldb.dsy,codehandler.bin}`）与 `libcitra_libretro.so`（Nintendo 3DS `.3ds`/`.cci`/`.cxi`）；全数保持 `c++_static`、ARM64 `android-26`、`0x4000` ELF `LOAD` 页对齐与 7 项 Libretro 符号导出，[`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 新增 `Layout 6`（`ConsoleNintendo3D`）。
- **Android 全 UI 局域网双人联机（阶段 3B/3C）**：新增 [`netplay_lobby.rs`](../crates/retrobox-android/src/netplay_lobby.rs)（`libc::getifaddrs` 枚举私网/环回接口 + `_retrobox._udp.local.` mDNS 发布与浏览）、[`netplay_worker.rs`](../crates/retrobox-android/src/netplay_worker.rs)（进程内单线程 `AndroidInProcessWorker`，使用 `LanIsolationConfig::create_under` 将沙盒隔离在 `<app_root>/lan-tmp/`，严禁使用 Android 无权限的 `/data/local/tmp`，接通 QUIC 帧门控与 FBNeo/MAME/MD 联机时钟/摘要适配）与 [`netplay.rs`](../crates/retrobox-android/src/netplay.rs)（3 线程有界后台池、SAF 客机单文件回退选择器、系统剪贴板、MediaStore Downloads `.trace` 导出 `MainActivity.saveTrace`），并在 [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 与 [`StartupWindow`](../crates/retrobox-android/src/android.rs) 挂载响应式 `NetplayRoomOverlay` / `NetplayHudOverlay`（与单机运行严格互斥）。
## 7. 桌面端 28 平台 / 26 核心全量追平补齐（2026-12-29）

- **全 26 核心 / 28 平台构建与宿主打通**：[`build-cores-android.sh`](../prototype/scripts/build-cores-android.sh) 与 [`build-android.sh`](../prototype/scripts/build-android.sh) 新增构建并校验 `libpcsx2_libretro.so`（PS2）、`libcemu_libretro.so`（Wii U）、`libvita3k_libretro.so`（PS Vita）、`libruffle_libretro.so`（Flash）与 `libfreej2me_libretro.so` + `assets/freej2me/freej2me-android.dex`（Java J2ME，通过 [`FreeJ2meService`](../platforms/android/app/src/main/java/com/retrobox/j2me/FreeJ2meService.java) 隔离 `:j2me` 进程加载），使 Android ARM64 与桌面端达成 **26 核心 / 28 平台**对齐；同步补齐 5 平台目录/大文件导入、`bundle` 扫库、BIOS 导入（`ps2`/`psv`/`wiiu`）、非即时档保护、Wii U `切屏`、Flash 虚拟键盘与 PSV/PS2 字体/Vulkan `VK_KHR_push_descriptor` / GLES 3.1 自适应回退及退出阶段 `DetachedCoreLibrary` 安全 `dlclose`。
- **验证边界**：全工作区 `--lib`（`460 passed, 0 failed, 13 ignored`）、`ui_tests`（`56 passed, 0 failed, 2 ignored`）、ARM64 `cargo ndk check`、`build-android.sh --offline`（`app-debug.apk` `1,017,277,977 B`、27 ELF `0x4000` 对齐与 133 项许可/DEX 校验）、`RetroBoxA0`（`-gpu host`）及**小米 15 真机（`38a4fe3d` / `Adreno 830` / Android `17` SDK `37` / `PAGESIZE=4096`）**实测：真机 `am instrument OK (15 tests)`（`0.689s`）、设置页 `核心 26/26`、Java（`~31.1 FPS`）/ Flash（`~60.4 FPS`）/ PSV（`~60.8 FPS`）/ Wii U（`30.1 FPS` + `切屏·GamePad`）/ PS2（**`VK_KHR_push_descriptor` 硬件 Vulkan**、`59.8 FPS` 3D 鹰羽过场与 `slot=99` 自动续档退出）端到端零崩溃通过；`16 KiB` 页真机复测、长时间热控及 `--release` 出包待后续签收。
