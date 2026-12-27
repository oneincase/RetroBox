# RetroBox 局域网多人联机与对战设计 v1.1

> **文档定位**：本文档承接并增量修订 [`lan-netplay-design-v1.0.md`](./lan-netplay-design-v1.0.md)（遵循 [AGENTS.md](../AGENTS.md) 文档版本纪律，不覆写 v1.0 原文），重点关闭 [`lan-netplay-audit-v1.0.md`](./lan-netplay-audit-v1.0.md) 指出的三项协议阻塞、现有代码隔离路径要求与第三节验收口径缺口。
>
> **状态口径**：面向桌面稳定版之后的独立开发阶段。当前[开发计划第 2 节](./final-development-plan-v1.0.md)仍将联机列为暂不承诺项。依据审计结论，**当前仅启动 LAN-A（双机 FC / FCEUmm 离线确定性探针、命令层 `FrameGate`、端口缓冲清理与个人进度零接触隔离），暂缓冻结 LAN-B/C 网络与大厅协议**，待 LAN-A 实测证据完整闭环后再行冻结进入实现。

---

## 0. 继承的有效约束（来自 v1.0）

1. 首期仅开放**同屏本地多人、跨设备操作**（L1 固定延迟锁步），两台机器独立运行同一合法单文件卡带内容，交换标准化手柄输入，本地各自渲染与发声；不承诺公网穿透、账号登录、RetroArch 互通、房主迁移、热加入或远端快照。
2. 首个可交付场景保持为**两台同构建 macOS 独立安装**，合法双人 FC（FCEUmm）内容完成开局、共同暂停、恢复、再来一局与退出；跨平台矩阵分阶段放行。
3. UI 线程纪律不变：文件哈希、解压、扫描、服务发现、QUIC 传输与核心模拟均不在 Slint UI 线程同步阻塞。
4. 个人存档与同步隔离不变：联机模式显式走 `SessionMode::LanMatch`，严禁读取/写入个人 SRAM、即时存档槽位、作用域原生存档、WebDAV/本地文件夹同步或个人游戏库历史。

---

## 1. 解决审计第 1 节的三项协议阻塞（LAN-B/C 冻结前置契约）

### 1.1 阻塞项一：手动加入与双向准入握手（替代裸 Hello）

**问题回顾**：v1.0 第 5–6 节要求首个 `Hello` 携带邀请中的 `room_id`，但手动直连场景仅持房主端点和证书指纹的客人无法构造 `room_id`，且仅核验房主指纹不能解决房主侧如何识别并批准该条连接。

**v1.1 修订规范**：

1. **首版公开准入路径收口为两条明确路径**：
   - **路径 A（标准邀请直连）**：客人手动填写或扫码/粘贴获得完整**离线邀请**（包含 `host_endpoint`、`room_id`、`host_cert_fingerprint`、128 位一次性 `seat_token` 与过期时间）。客人先在 TLS 握手校验 `host_cert_fingerprint` 匹配，随后发送 `Hello { protocol_major, room_id, seat_token, guest_display_name, guest_nonce }`；房主校验 `room_id` 未关闭、座位令牌未过期/未撤销/未使用，并由房主确认或自动兑现对应座位后回复 `Admit`，令牌立即单次作废。
   - **路径 B（无邀请手动端点模式，若首版或后续开放）**：客人仅填 `host_endpoint` 与核对房主口头/屏幕展示的 `host_cert_fingerprint`。连接建立并完成 TLS 证书指纹核验后，客人在发送任何 `Hello` 前先发起最小前置请求 `AdmitRequest { protocol_major, guest_display_name, client_pub_ephemeral, connection_nonce }`（此时不发送游戏列表、ROM 摘要或房间号）。房主界面对每条待审批连接展示**唯一待审编号、短校验码（SAS，派生自双方 TLS 导出密钥材料与 `connection_nonce`）及来源端点**；房主显式选中并批准某一条特定连接后，才在该已批准连接上通过 `AdmitChallenge { room_id, assigned_seat, admission_token }` 授予 `room_id`，随后双方才互发 `Hello` / `Admit` 完成绑定。
2. **准入硬约束**：
   - 两条路径在**双向准入完成（进入 `Checking`）之前禁止交换游戏指纹、兼容性清单或任何个人库信息**。
   - 两个同名客人同时申请时，房主批准动作绑定内部 `connection_id` 与 SAS 校验码，**只有被选中的那一条连接**可进入 `Checking`，其余同名连接保持待审或被拒绝。
   - 已关闭房间、过期邀请、撤销邀请和已兑现过的一次性 `seat_token` 均在 `Authenticating` 阶段直接返回 `Reject`，不得二次入房。
   - 未认证连接保留严格并发上限、单连接握手超时（默认 10 秒）与失败退避；`0-RTT` 保持禁用。

**新增验收用例**：关闭互联网与 mDNS，从空白安装分别验证「手动端点 + 导入离线邀请」和（若启用）「免邀请端点 + 双向确认」两条入口；并发发起两个同名客人申请，断言仅选中连接进入 `Checking`；回放过期、撤销与已使用邀请，断言全部拒绝且不泄露兼容性信息。

---

### 1.2 阻塞项二：执行进度游标与摘要一致性游标完全分离

**问题回顾**：v1.0 第 6–7 节只定义房主回报单一“全局通过帧”，若将其理解为摘要通过帧，则每 60 帧才检查一次的策略会导致从 `-1` 起步的客户端在执行完帧 0、1 后永久等待；若将其理解为最慢执行帧，则客户端无法区分“已执行未核对”与“状态已摘要一致”。

**v1.1 修订规范**：

1. **全链路分别维护四个独立单调游标**（初始值均为 `-1`）：
   - `contiguous_committed_frame`：房主已连续广播且本端已收齐不缺帧的 `Commit` 最大帧号。
   - `local_executed_frame`：本端核心已真实调用 `retro_run` 并成功返回的最后逻辑帧号。
   - `cluster_min_executed_frame`：全员当前已上报的 `local_executed_frame` 的最小值（由房主汇总）。
   - `last_verified_digest_frame`：在某检查点（每 60 帧）全员 `input_chain_hash` 与 `state_digest` 均已收到且校验一致的最大帧号。
2. **协议反馈独立化**：
   - 各端在成功执行帧 `F` 后立即更新 `local_executed_frame = F` 并向房主上报 `Progress { input_epoch, local_executed_frame: F }`。
   - 当房主观测到 `cluster_min_executed_frame` 推进时，**即使当前没有新的 `Commit` 可发，也必须独立下发 `ClusterProgress { input_epoch, cluster_min_executed_frame }`**。
   - 各端在检查点帧 `C`（例如 `C % 60 == 59` 或 `60` 的约定边界）执行完成后发送 `Digest { input_epoch, checkpoint_frame: C, input_chain_hash, state_digest, sram_digest }`；房主收齐所有在线端同一 `(input_epoch, C)` 的摘要并比对一致后，广播 `DigestAck { input_epoch, last_verified_digest_frame: C }`；任一端摘要失配则广播 `Desync { input_epoch, checkpoint_frame: C, last_verified_digest_frame }` 并立即冻结提交与推进。
3. **执行窗口与摘要超时规则**：
   - 本地执行逻辑帧 `F` 的必要条件是：`Commit(F)` 已连续就绪，**且** `F <= cluster_min_executed_frame + 2`（当 `cluster_min_executed_frame == -1` 时允许执行 `F = 0` 与 `F = 1`，从而推动最小执行帧前进并跨过检查点）。
   - `Digest` **只用于一致性判定**，不作为逐帧推进的前置门槛，但设有**检查点缺失截止时间**（例如检查点触发后 5 秒或落后超过 2 个检查点周期未收齐全部成员 `Digest` 时进入 `Stalled` / 停局）。
   - UI 与诊断指标严禁把 `cluster_min_executed_frame` 展示为“已确认同步一致”，必须区分显示「执行进度帧」与「最近摘要验证帧」。

**新增验收用例**：使用假时钟在 `D = 1..=4` 下运行状态机，人为延迟单端 `Progress` 并暂停发送新 `Commit`，断言另一端在收到滞后 `ClusterProgress` 后即使无新 `Commit` 也能恢复执行已缓存的 `Commit`；连续跨过至少两个 60 帧检查点，断言任意时刻领先量 `<= 2`；单独延迟 `Digest` 到达，断言系统不会将执行成功标示为摘要一致，并在超过缺失截止时间后进入明确停局。

---

### 1.3 阻塞项三：暂停、恢复与跨流乱序屏障（`Pausing(B)` 与 `input_epoch`）

**问题回顾**：控制流（`PauseAt`、`Resume`）与输入流（`Input`、`Commit`）在 QUIC 多流上不保证跨流交付顺序（[RFC 9000 §2](https://www.rfc-editor.org/rfc/rfc9000.html#section-2)）。`PauseAt(100)` 可能早于 `Commit(100)` 到达客人端；若客人立即停止消费 `Commit`，将永远无法抵达屏障帧 `100`。同时 v1.0 第 8 节把恢复规则写在“后续增强”列，与同节末尾“首期普通暂停适用”的约束冲突。

**v1.1 修订规范**：

1. **增加 `Pausing(B)` 显式屏障状态**（`Running -> Pausing(B) -> Paused -> Countdown/Running`）：
   - 发起暂停后，房主立即停止为 `> B` 生成新 `Commit`，确定当前已提交连续上界 `B`（若尚未产生任何 `Commit`，则 **`B = -1`**），并广播 `PauseAt { input_epoch, barrier_frame: B, reason }`。
   - 客人收到 `PauseAt(E, B)` 后立即进入 `Pausing(B)`：**停止为后续目标帧采集新本地输入**，继续从输入流接收并顺序执行 `Commit` 直至 `local_executed_frame == B`（若 `B == -1` 则无需执行任何帧，直接确认）。
   - 执行至 `B` 后，本端清空 `PortBuffer` 的当前值和锁存短按（`latest` 与 `pending`），并发送 `Paused { input_epoch: E, barrier_frame: B }`。房主收齐所有在线端 `Paused(E, B)` 后进入 `Paused` 并广播 `PauseSettled(E, B)`。
2. **恢复规则纳入首期强制范围**：
   - `Resume { prev_epoch: E, new_epoch: E + 1, barrier_frame: B, new_delay: D, start_at_monotonic }` 明确新代次 `E + 1` 与新延迟 `D`。
   - 自 `B + 1` 起至 `B + D` 共 `D` 帧由房主/全员使用**中立输入**填充（`D == 0` 时无填充帧；`B == -1` 时即 `0 ..= D - 1` 帧为中立填充）。第一份由新代次采样得到的真实玩家输入固定作用于逻辑帧 **`B + D + 1`**（若 `B == -1` 则为 `D`）。
   - 恢复前，各端必须**同时清空** `PortBuffer.latest`、`PortBuffer.pending`、触控/指针缓存（聯机禁用指针时保持为空）以及本地采样缓存中所有旧代次（`epoch < E + 1`）或未提交（`frame > B`）的残留输入；在等待重试 `Commit` 时不得再次消费 `PortBuffer.sample()`。
3. **跨流消息的代次与边界归属**：
   - `Input`、`Commit`、`Progress`、`Digest` 四类帧消息**全部携带 `input_epoch`**。
   - 进入 `Pausing(B)` 或切换至 `E + 1` 后，旧代次（`< E + 1`）迟到的 `Input` 以及超过暂停边界 `B` 的旧代次提交一律丢弃。
   - 在旧代次中**已执行至 `B`（含）但尚未完成检查点核对的 `Digest`**（例如恰好暂停在检查点帧上，或 `B` 包含之前已跨越的检查点）仍按原 `(E, checkpoint_frame)` 结算完成，不因切入 `Paused` 而吞掉失步检测。
   - 若因跨流乱序导致新代次 `E + 1` 的 `Commit` 先于控制流 `Resume` 到达客人端：客人按代次隔离缓存该待处理流帧并等待控制流 `Resume` 在有界窗口（如 2 秒）内到达（或触发对控制流的确认）；超时未收到 `Resume` 才报错停局，不因先到半步而丢帧或用旧规则误执行。
4. **正常暂停期间的断线判定**：
   - 正常处于 `Paused` 状态时，帧游标本来就静止，**严禁沿用运行中“10 秒无帧进展即结束”的规则**。暂停态使用 QUIC 连接存活（心跳 `Ping/Pong` 与传输层超时）判断断线；而如果在 `Pausing(B)` 屏障收尾期间某端断线，其余端退出屏障并进入明确的故障/结束状态，绝不无限死等。

**新增验收用例**：在测试中显式构造 7 个场景——① `PauseAt(100)` 先于 `Commit(100)` 到达、② 延迟最后一帧 `B`、③ 正常暂停超过 10 秒、④ 恢复时变更延迟 `D`、⑤ 旧代次 `Input` 在恢复后迟到、⑥ 恰好在 60 帧检查点处暂停、⑦ `Pausing(B)` 屏障等待期间对端断线——逐项断言无重复执行、无旧按键残留、已执行检查点正确结算、正常长暂停不误判掉线且断线无永久等待。

---

## 2. LAN-A 必须覆盖的现有代码路径与隔离合同

对照 [`lan-netplay-audit-v1.0.md`](./lan-netplay-audit-v1.0.md) 第 2 节实查代码路径，LAN-A 在代码层面明确确立四项硬约束：

1. **会话策略前置与零个人数据接触（`SessionMode::Local | LanMatch`）**：
   - `ui_io.rs` 在解析单机 `core-saves/<platform>/`、`sram_dir`、`probe_launch_slot`、作用域原生存档、云同步 precheck、启动期 `restore_sram` / `restore_remote` 与退出期 `write_sram_atomic` / `capture_scoped_save_after_exit` / `library.mark_played` **之前**，必须先行判定 `SessionMode`。
   - `SessionMode::LanMatch` 缺少独立隔离目录、或隔离目录为空/与个人存档目录或系统目录重叠时，在应用启动层**与**子进程（`RETROBOX_NETPLAY_ISOLATED=1`）双端同时拒绝启动（子进程禁止回退到 `bios_arg`）。
   - 启动时预置两份不同的个人进度（SRAM、槽位、库记录），记录个人目录读取与恢复注入审计计数，要求 **0 次个人读取、0 次个人恢复注入、0 次个人写入**，且两端初始 `DIGEST` 完全一致。
2. **命令层 `FrameGate` 与初始关闭的帧泵（`core_process.rs` / `worker.rs`）**：
   - `Remote` 在联机模式下，`handle_control`（位于检查 `paused` 之前）必须在命令处理层直接拒绝未授权 `CtrlMsg::StepFrame` 以及一切改状态命令（`Save`、`Restore`、`RestoreSram`、`OptionsSet`、`OptionsReset`、`SetDisc`、`SetControllerDevice`）。
   - 利用 `RemoteState.pump_enabled` 初始为 `false` 的特性，未收到 `Start` 前只允许执行兼容档案规定的确定性 `warmup_frames`，等待与暂停期间子进程 `retro_run` 执行次数保持严格不变，且 `Quit` / `shutdown_async` / `shutdown_and_wait` 仍能毫秒级响应退出。
   - 封住 `key_events` 键盘直通回调、`sensors` 体感刷新、指针触控注入与 `speed > 1` 快进旁路。
3. **`PortBuffer` 锁存清理与重试幂等（`sim_thread.rs` / `input.rs`）**：
   - `PortBuffer` 提供显式 `clear()` 同时清零 `latest` 与 `pending`，并在暂停/恢复、切代次时同步清空 `InputPoller`（键盘、虚拟键、手柄 `pending_buttons`、`stylus`、`tap`）及旧代次未提交采样缓冲。
   - 在进入帧 `F` 等待 `Commit` 而多次重试 `FrameGate` 时，不得再次调用 `PortBuffer::sample()` 重复消费采样。
4. **离线双进程探针覆盖真实启停与三样本复测**：
   - 提供离线双进程确定性探针（`--netplay-probe`）以及应用层 `Session` 隔离集成用例。
   - 保留每候选至少 3 个合法双人样本、每样本 3 次冷启动、每次至少 10 万逻辑帧、检查点全量零失配的长期验证要求（按实际无阻塞或实机节拍在验证记录中如实写明运行时长与环境条件）。

---

## 3. 解决审计第 3 节的发布验收澄清

1. **延迟测量口径**：
   - 开局前 `p99` 测量采用**模拟 `Input -> Commit` 回送包**在**同一端单调时钟**上计时（不依赖未对时的跨机系统时钟），明确预热样本数（如 10 次）、正式样本数（如 60 次）及抖动余量计算式；四人阶段再单独定义跨机器时钟偏斜误差模型。
   - 实机局中将「开局前探测延迟」与「真实局中 `Commit` 排队等待」分开打点记录；明确声明“RTT `p95 <= 10 ms` 不能单独推出 `D <= 2`”，必须结合房主调度抖动与单端处理周期实测。
2. **失步定位口径**：
   - 联机运行时每 60 帧计算的 `Digest` 用于**在线确定 `last_verified_digest_frame` 与 `first_failed_digest_frame`**（检查点粒度）。
   - 若要精确缩小到第一错误逻辑帧，离线验证工具保存从冷启动帧 0 起可完整复现的整局输入轨迹（`.trace`），通过二分/逐帧重放比对定位首个分歧帧；联机运行时的最近 600 帧诊断环不承诺替代从冷启动重放长局。
3. **分阶段放行标准**：
   - 显式拆开**第一阶段（同一构建双 Mac 同端组合）**与**第二阶段（Windows / Linux / 跨端混合组合）**的签收门禁，先签收双 Mac 再逐个开放跨系统组合。
   - 稳定网络验收除“30 分钟零失步”外，强制采集并记录：**等待 `Commit` 次数、最长单次停顿时长、音频欠载（underrun）次数、本地按键到呈现分位数（`p50`/`p95`/`p99`）**；首轮实机试跑后以实测分位数确定后续版本阈值（零失步本身不证明可玩性）。
