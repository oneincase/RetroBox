# RetroBox 项目分析与改进建议 v1.0

分析基线为 2026-12-26 的 `926f8dc`，产品版本为 v0.3.0。本文记录分析依据、决策和验收方法。实际完成情况统一查阅[开工状态](./kickoff-status-v1.0.md)。

## 1. 发布判断

建议先把桌面版的存档恢复、三端 CI 和启动响应做稳。现有核心覆盖足以验证完整游玩流程，继续增加平台会扩大每次发布的验证范围。优先安排两条验证路径。

- 新用户从空目录启动，配置 BIOS，扫描游戏库，启动游戏，保存、退出并重新载入。
- 老用户升级后保留原有槽位，在第二台设备上同步，处理冲突并恢复被替换的版本。轮换密钥中途断网后可以重试。

发布前两条路径都要留下可复查的结果。核心动态库能加载，只说明导出符号和加载依赖能满足探针要求。游戏兼容性、帧时间、输入、音频与长时间稳定性需独立验证。

## 2. 架构与维护成本

基线在 `crates/` 下有 9 个 workspace 成员、150 个 Rust 和 Slint 文件，按 Git 中的换行符计 76,353 行，含测试和注释，排除外部核心与构建目录。应用、模拟器和视频三个 crate 合计约占 69%。

| 模块 | 行数 | 主要职责与边界 |
|---|---:|---|
| retrobox-app | 21,822 | 组合服务、Slint 回调、游戏会话、更新和集成测试 |
| retrobox-emulator | 19,182 | Libretro、核心子进程、IPC、输入与音频 |
| retrobox-video | 11,776 | 图像增强、滤镜、缩放与 GPU 后端 |
| retrobox-ui | 9,021 | Slint 外壳、页面、焦点与手柄操作 |
| retrobox-library | 6,838 | 扫描、索引、封面和元数据 |
| retrobox-domain | 3,905 | 平台配置、共享类型、存档工件和凭据接口 |
| retrobox-sync | 1,608 | 本地与 WebDAV 同步、冲突处理和配对 |
| retrobox-save | 1,271 | 槽位、即时存档和原生目录快照 |
| retrobox-platform | 930 | 核心路径、BIOS 检查与系统凭据实现 |

沿调用链排查问题时，先看 [应用装配](../crates/retrobox-app/src/app_context.rs) 和 [界面绑定](../crates/retrobox-app/src/bindings/mod.rs)。启动游戏经 [会话调度](../crates/retrobox-app/src/ui_io.rs) 进入 [运行时](../crates/retrobox-emulator/src/runtime.rs)。独立核心进程通过 IPC 交换控制消息和帧数据，平台相关路径还会使用共享内存或 IOSurface。显示异常应区分核心产帧、跨进程传输和视频后处理。存档异常先核对游戏 ID、槽位、核心与内容哈希，再检查同步决策。

28 项平台配置映射到 25 个不同的默认核心库，另有街机备选 MAME 2003-Plus，共 26 个库。CI 应同时校验平台映射与去重后的文件集合。当前桌面同步后端为本地目录和 WebDAV。S3/R2、物理陀螺仪及移动端发布需另行验收，移动端按 v0.4+ 规划。

## 3. P0 风险与验收

这里的优先级按本轮缺陷的影响排序。关联的功能任务沿用[原任务清单](./final-development-backlog-v1.0.md)中的编号与级别。

| 风险 | 依据与处理建议 | 验收条件 |
|---|---|---|
| 桌面和核心 CI 失败 | [桌面流水线](https://github.com/oneincase/RetroBox/actions/runs/51892699627)暴露 Wii U 解压缓存竞态、CRT 重复帧处理、字体相关点击偏差和 Windows 访问冲突。[核心流水线](https://github.com/oneincase/RetroBox/actions/runs/51892733593)中 Linux 的 Python 3.10 无法解析 Vita3K 生成器。固定工具版本，隔离共享缓存，保留并行回归 | 三端在同一提交上通过检查和测试。Linux 完成 Vita3K 生成与编译。Windows 若仍异常退出，记录最后执行的测试并单独复现，保留崩溃信息 |
| 被替换版本无法恢复（SYNC-004、SAVE-002） | 选择保留本地时旧实现只写云端数据，列表却依赖元数据。按数据与元数据成对写入，先备份再覆盖，恢复前验明内容 | 从备份列表恢复原云端字节，再恢复覆盖前的本地版本。模拟两次改名之间退出，手动、自动、原生槽均可恢复。拒绝错配元数据 |
| 云端迁移中断（SYNC-009） | 提前替换旧密钥会让迁移失败的对象无法读取。先枚举远端，凭据库暂存候选密钥，按强 ETag 条件写入并读回，最后切换 | 覆盖仅远端存在的槽位、丢失 PUT 响应、凭据库异常、清单不完整与账户变化。真实双机还要覆盖并发修改、重启继续和旧设备重新配对 |

迁移期间应暂停其他设备写入。单对象条件写入和两次清单比对无法提供跨设备事务。服务端缺少 PROPFIND 或强 ETag 时应保留原密钥并明确报错。历史上仅剩数据文件且没有可信元数据的备份需先保留原件，再人工核对来源，禁止猜测对应槽位。

## 4. P1 工程与体验

1. 启动时先显示忙碌状态，后台完成目录、BIOS、偏好、凭据和索引读取。运行时在 UI 线程装配。对空库、千条和万条库分别记录冷启动首帧、可操作时间、搜索输入延迟、内存峰值和线程峰值，保存机型与样本数。
2. 同步、封面、槽位检查使用有界工作线程。重复查询只保留最新请求，异步回投校验目标，单张封面只更新对应行。压测滚动、切换详情、快速重复点击和离线退出，检查任务是否积压或覆盖其他用户操作。
3. 统一 10 个手动槽。界面显示 01–10，持久化编号 0–9，自动槽 99 与原生槽 100 保持独立。验证旧档、第十槽、左右循环、删除与冲突恢复。
4. 优先从 4,858 行的核心进程文件拆出协议、子进程、共享内存、回收和测试，再从 3,044 行的运行时拆出音频与输入。沿用原测试及调用接口。后续按变更频率拆分 UI 测试、游戏库扫描与索引、Libretro 装载、Slint 外壳、会话调度和更新器。
5. 对照实际入口维护 README、构建说明和同步设计。分别标记本机验证、跨平台 CI、真实设备验收，避免把规划中的能力写进发布承诺。

## 5. 建议的发布验收顺序

- 先运行下列不依赖用户游戏或真实凭据的检查。构建本机核心后额外运行 ABI 探针和合成 NES 子进程测试。保留默认忽略标记。
- 每个桌面系统按 2D、3D、双屏及原生目录存档选择代表性游戏，使用合法自备样本，各运行至少 10 分钟，记录帧时间、音频异常、手柄、存读档、退出和重开。验收记录只写环境和结果。
- 两台设备连接自托管 HTTPS WebDAV，依次演练冲突三选一、离线重试、密钥轮换中断和重新配对。验证所有原始内容可恢复后再开放批量迁移。
- 对 macOS 应用与 DMG、Windows ZIP 与安装程序、Linux 压缩包与 AppImage 分别检查依赖和许可、全新安装、更新签名校验、回滚与用户数据保留。

```sh
export RUSTFLAGS="-D warnings"
cargo check --locked --workspace --all-targets
cargo test --locked --workspace --no-fail-fast
python3 prototype/scripts/check-docs.py
for script in prototype/scripts/*.sh; do bash -n "$script" || exit 1; done

# 需要本机核心
cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored
cargo test --locked -p retrobox-app --test runtime_smoke synthetic_ines_homebrew_boots_saves_and_exits_in_isolated_worker -- --ignored
```
