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

#### LAN-E1 首局与同房重开

   - 房主、客机与执行门控按同一份 `Prepare(epoch, D)` 建立空白时间线，并将 `[0, D)` 预填为全端口中立输入。D 为 0 时从第 0 帧接收真实输入。预填不授权提前执行，仍须完成初始化摘要比对并收到对应代次的 `Start`。
   - 房主照常发送初始 `Commit`。客机隔离先到的提交，收到 `Prepare` 后校验代次对应的帧号与内容。相同输入重复到达不重复推进摘要，冲突或执行回执缺少本代次提交时终止。等待 `Prepare` 或 `Resume` 的提前提交最多 12 条，超时沿用 2 秒。
   - 每次重新准备时重置输入链。客机依据执行回执记录当局轨迹，避免遗漏提前到达的中立帧。暂停恢复只切换代次，沿用当前局的输入链。消息格式和协议版本保持不变。
   - [内存网络回归](../crates/retrobox-netplay/tests/lan_b_gate.rs)在同一连接连续开两局，每局验证第 59、119 帧。[实时 QUIC 回归](../crates/retrobox-netplay/tests/lan_c_live.rs)另覆盖暂停恢复后重开、真实失步注入及双方轨迹比对。

#### LAN-E2 关键消息、准备期限与异常退出

- [传输](../crates/retrobox-netplay/src/transport.rs)仍使用 Control 和 Input 两条可靠流。协调线程对会话动作按流保序入队。队满时保留原消息，每毫秒重试，等待预算 50 ms。持续队满、写失败或任一读流结束会关闭连接。房主在提交成功入队后才把正常运行帧交给本地门控。入队不代表对端已执行，双方仍按检查点确认一致性。探测与周期心跳可丢弃，不能代替提交或摘要。
- [协调器](../crates/retrobox-netplay/src/live.rs)将尚未分配帧号的本地控制器状态和音频统计分别保留最新值。控制指令队列容量 256，入队失败向调用方返回错误。离房单独传递，优先于待处理指令。网络收包每轮每连接最多 256 条，避免持续收包拖延退出和超时检查。
- 准备阶段从本地处理 PrepareMatch 开始计时，默认 60 秒，覆盖加载、预热、初始摘要和等待另一端就绪。重开重新计时。准备期间保持心跳，心跳不延长准备期限。核心任务在后台运行，同一进程最多 8 项。每次准备有独立回传通道和代次检查。超时或取消关闭门控并撤销回传。正在执行的阻塞调用须返回后才能释放对应资源与并发名额。
- 创建或预热失败时只在本端显示具体诊断，通过 End 或 Leave 通知另一端，不传本地路径。核心丢失、对端断开、取消和迟到结果均走门控停止和 Worker 回收。每局用独占创建的目录，重名另选，清理不得跟随符号链接。桌面句柄在正式开始时才发布，销毁时只撤销本实例尚未挂载的句柄。
- [回归用例](../crates/retrobox-netplay/tests/lan_c_live.rs)使用缩短到 300 ms 的期限注入加载、预热或等待对端超时。另有容量 1 的双流拥塞测试、本机 Slint 与 FCEUmm 断开清场测试。50 ms 和 60 秒为工程初值，仍需双机弱网、大型街机介质和慢盘验收。

#### LAN-E3 长局缓存、诊断轨迹与邀请确认

- [锁步状态](../crates/retrobox-domain/src/netplay.rs)保留最近 600 个已执行帧和待执行提交。已执行采样释放，针对旧帧的重试不能再次读取控制器。房主[时间线](../crates/retrobox-netplay/src/timeline.rs)最多保留 600 项已提交输入，窗口内仍检测重复与冲突，已淘汰输入不得重新进入待提交表。暂停恢复按新代次重置收集器。帧门控把检查点随执行回执交给会话，未确认摘要由会话单独跟踪。
- 开启轨迹记录时，双方按执行回执从帧 0 连续写入匿名临时文件，使用 32 KiB 写缓冲。每帧 40 字节，60 Hz 每小时约 8.64 MB。暂停恢复沿用当前文件，重开释放旧文件。失步后在快照锁外读取到故障检查点（含），仅将冻结结果放入快照。沿用 RBTRACE1 格式。缺帧、写入或读取失败时报告错误并拒绝导出不完整文件。临时磁盘用量和失步导出时的内存用量随局长增加。
- [实时房主](../crates/retrobox-netplay/src/live.rs)只公布一份当前邀请。刷新为单条命令，先检查空位、令牌、编码与有效期，成功后在同一轮操作内撤销旧码并发布新码。失败保留有效旧码。按令牌撤销旧邀请不影响新码。实际入座、过期、撤销或关闭后清除显示，定期回收过期记录。房主按协议整秒到期时间换算单调时钟期限，兼顾系统时钟前跳。
- [桌面房间](../crates/retrobox-app/src/bindings/netplay.rs)以房主已处理的邀请指令序号核对请求，确认前隐藏旧码、二维码和倒计时。复制时重新读取快照。入队失败保留当前状态并提示。命令与快照序号只在本机使用，未修改联机协议。
- 默认回归覆盖 100,000 帧的内存网络、时间线和门控。[回环 QUIC 长测](../crates/retrobox-netplay/tests/lan_c_live.rs)可通过 `cargo test --locked --offline -p retrobox-netplay --test lan_c_live live_100k_trace_and_rematch -- --ignored --nocapture` 单独执行，使用两个模拟 Worker，在第 100019 帧注入失步，重开后在第 59 帧再次注入，分别逐字节核对主客机轨迹。

#### LAN-E4 双机实核与故障处理

- [会话](../crates/retrobox-netplay/src/session.rs)按输入代次与检查点分别保留最早的本地执行或发送时刻。ACK 到达后仅清除对应项。慢链路上连续存在未确认帧时，已确认的旧帧不能触发新帧超时。重复发送不延长原期限。失步、停顿、结束和关闭后停止客机超时检查，保留首个故障原因。忽略过时代次的失步通知。
- 预热摘要不一致仍沿用协议的帧 0 标记。准备阶段的两端分别设置 `initial_digest_mismatch`，不计作已执行帧的摘要失败，不生成输入轨迹。真正执行第 0 帧后失步仍按普通检查点处理。重开清理旧错误及标志。
- [轨迹写入](../crates/retrobox-netplay/src/timeline.rs)从协调循环移到独立线程。每 128 帧投递一批，队列容量 32 批，进程最多 8 个写入任务。临时文件创建、写入、冻结时截取和关闭均在后台进行。协调器只尝试入队和轮询结果。磁盘积压超过容量、文件失败或无可用线程时放弃本局轨迹并报告错误，禁止导出残缺文件，对局继续。重开丢弃旧结果通道，迟到结果不会覆盖新局。阻塞中的磁盘调用返回前仍占用任务名额。
- [内存网络](../crates/retrobox-netplay/tests/lan_b_gate.rs)验证交叠 ACK、重复发送与终态。[真实 QUIC 回环](../crates/retrobox-netplay/tests/lan_c_live.rs)每 47 个 UDP 包丢弃 1 个，通过第 119 帧后双向断流，检查双方工作线程退出及重新建房。另测准备阶段初始摘要不一致。磁盘单测阻塞临时文件创建，覆盖排队上限、迟到结果、打开失败与重开。双实体机配置与实测数据见[验收记录](./kickoff-status-v1.0.md#lan-e4-双机实核弱网慢盘与异常断连)。

#### LAN-E5 FCEUmm 发行构建与音画回归

- 统一[源码归档、编译参数和版本串](../prototype/NES_CORE.md#lan-e5-发行核心)。每次从经过 SHA-256 校验的归档解包到独立目录。CI 缓存纳入构建脚本与探针，恢复旧产物时校验来源和二进制。保留原有联机指纹、初始摘要、SRAM 和逐检查点比对，禁止用版本别名或跳过校验放行。
- [状态探针](../prototype/scripts/fceumm-state-probe.c)生成 mapper 0 测试程序，轮询两只手柄并写入 SRAM。预热 60 帧后对比序列化状态和 SRAM，之后每 60 帧采集一次共 10 次。音画数据包括每个检查点的有效像素行和全程立体声采样。桌面构建分别对照固定摘要。升级核心时先在各目标独立复核，再更新基线。Android 真机比对见[脚本](../prototype/scripts/test-fceumm-android.sh)。
- [实际游戏回归](../crates/retrobox-app/tests/emulator/lan_netplay.rs)通过两次独立探测构造指纹，启动两个隔离进程和本机 QUIC 对局。逐帧比对序号、尺寸、RGBA、采样率和音频，要求画面变化、音频非静音、双方验证到最后检查点。使用能输出声音和动态画面的本地 NES 游戏，帧数取 60 的正整数倍。此测试消费工作进程输出，未测量声卡和显示器延迟。

```sh
RETROBOX_LAN_NES_ROM="$NES_ROM" RETROBOX_LAN_FRAMES=3600 cargo test --locked --offline -p retrobox-app --test lan_netplay lan_e5_real_game -- --ignored --nocapture
target/debug/retrobox --netplay-probe --rom "$NES_ROM" --frames 10020 --runs 2 --checkpoint 60 --av-interval 1
```

实测平台、游戏数量和待验收范围见[状态文档](./kickoff-status-v1.0.md#lan-e5-fceumm-跨平台状态与音画)。

#### LAN-E6 实时音画与双桌面验收

[桌面播放队列](../crates/retrobox-emulator/src/runtime/audio.rs)在 E6 阶段先积累 48 ms 音频，桌面动态速率控制目标为 67 ms。当前参数和供音路径见 LAN-E7、LAN-E8、LAN-E9。欠载时衰减至静音，缓冲恢复到目标后再消费。一次连续缺口只记一个事件。主动暂停清队列，恢复重新预缓冲，重开和离房清除本局计数。此策略用额外音频延迟换取短时抖动余量，实际声画延迟需在设备上测量。

[核心进程](../crates/retrobox-emulator/src/core_process.rs)仍逐帧等待门控授权。保留最多两帧的计划时间偏差，每次最多缩短四分之一帧间隔，更长停顿从当前时刻重新计时。联机队列最多保留 6 帧及对应 PCM，单机仍为 3 帧。超过上限淘汰旧帧，验收按序号缺口判失败。

**双端操作**

在两台桌面设备安装同一版本的 RetroBox 及 LAN-E5 固定核心，各自准备相同、能持续产生动态画面和音频的 NES 文件。确认系统默认音频输出可用。使用 Python 3 和[验收脚本](../prototype/scripts/lan_accept.py)，分别指定本机发行可执行文件、游戏路径和全新的报告文件。房主使用实际局域网地址，客机在 120 秒内通过私密渠道获取并粘贴一次性邀请码。禁止录屏、记录终端输出或提交邀请码。仅交换 JSON。

```sh
# 房主
python3 prototype/scripts/lan_accept.py host "$EXE" "$NES_ROM" host.json --bind "$LAN_IP"
# 客机
python3 prototype/scripts/lan_accept.py guest "$EXE" "$NES_ROM" guest.json
# 两份报告收齐后
python3 prototype/scripts/lan_accept.py compare host.json guest.json --long
# 单机回环短测。目录须为新路径，邀请码只走进程管道
python3 prototype/scripts/lan_accept.py loopback "$EXE" "$NES_ROM" "$NEW_DIRECTORY" --frames 7200
# 不需要设备的报告回归
python3 -B prototype/scripts/test_lan_accept.py
```

## Android 全 UI 局域网联机实现（2026-12-28）

- **进程内隔离执行与 SELinux 合规**：Android NativeActivity 单进程宿主在 [`netplay_worker.rs`](../crates/retrobox-android/src/netplay_worker.rs) 中实现 `AndroidInProcessWorker`（单专用线程 `retro-netplay-core` 承载加载、预热、门控步进与安全释放），通过 `LanIsolationConfig::create_under` 在 `<app_root>/lan-tmp/` 创建每局独占隔离沙盒（绝不触碰 `std::env::temp_dir()` `/data/local/tmp`），并通过 [`android.rs`](../crates/retrobox-android/src/android.rs) 阻止在单机游戏运行中同时启动 LAN 会话。
- **局域网发现、配对与跨格式适配**：[`netplay_lobby.rs`](../crates/retrobox-android/src/netplay_lobby.rs) 通过 `libc::getifaddrs` 仅枚举并绑定合法 RFC1918/ULA 私网与环回地址并接通 mDNS `_retrobox._udp.local.`；[`AndroidManifest.xml`](../platforms/android/app/src/main/AndroidManifest.xml) 新增 `ACCESS_WIFI_STATE` 与 `CHANGE_WIFI_MULTICAST_STATE`；[`netplay_worker.rs`](../crates/retrobox-android/src/netplay_worker.rs) 复用桌面端 FBNeo Neo Geo `kNetGame`、MAME PGM `0xc00006` 虚拟日历与 Genesis Plus GX MD 指针偏移摘要，[`netplay.rs`](../crates/retrobox-android/src/netplay.rs) 将重活统一投递至有界后台线程池并提供 SAF 单 ROM 回退选择、纯 Rust 二维码、`rbnp1:` 剪贴板解析与 [`MainActivity.saveTrace`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java)（MediaStore `Downloads` 导出诊断轨迹）。
- **共享响应式 Slint UI 与当前验证**：[`NetplayRoomOverlay`](../crates/retrobox-ui/ui/pages/netplay_room_overlay.slint) 与 [`NetplayHudOverlay`](../crates/retrobox-ui/ui/pages/netplay_hud_overlay.slint) 适配手机窄屏（`< 660px` 纵向叠放 + 安全边距 + 触控平移）且不改动桌面双栏布局；`retrobox-android::netplay_worker::tests::android_lan_isolation_under_app_root_and_live_quic_loopback_work` 已通过本机隔离目录 QUIC 主客回环及多局检查点校验，物理机双端联机实测待连接小米 15 设备后补齐。

- 默认 108600 帧。短测可在两端追加 `--frames 7200`，比较时去掉 `--long`。双方帧数必须一致，为 60 的倍数，范围 60 至 5184000。单端退出码 0 表示采集结束，质量结论取决于双报告比较。长测要求双方采集各满 1800 秒。分别记录有线、Wi-Fi 和交换主客角色的结果，另核对两台实体设备、安装包版本及实际网络接口。脚本无法证明物理拓扑。
- [应用入口](../crates/retrobox-app/src/lan_accept.rs)通过 `--lan-accept` 启动独立核心和真实 QUIC，固定延迟 3 帧，每 60 帧验证。全程流式摘要覆盖序号、画面尺寸、RGBA、采样率、PCM 长度及数据。局标识来自一次性证书指纹的摘要。报告不写地址、邀请码、游戏路径或原始音画。只在结束时写报告，异常杀进程产生的空文件不可用。
- 每 3600 帧及末尾余段记录窗口内取帧间隔 P99 和最大值，其他窗口字段为累计值。全局 `frame_gap_us` 依次为 P50、P95、P99 和最大值。`gate_wait` 从首次等待门控到获得授权计一次，包含等输入和限制领先帧数的时间。两类分位数均按毫秒向上分桶，分别超过 249 ms 和 30 ms 时以实际最大值保守估计。短等待与 `waits` 长停顿分开统计。
- `cache_peaks` 按会话提交、门控提交、本地采样排列，约每 100 ms 采样，沿用长局回归的 613、613、13 上限。窗口内累计检查点和门控等待总量不可倒退。`peak_rss_bytes` 是 macOS/Linux 验收主进程累计峰值，未含核心子进程，其他平台为空。`callback_frames` 为静音输出时声卡请求的采样帧数。`underruns` 统计缺失的输出采样帧，含重新缓冲期间，`overruns` 统计丢弃的输入采样帧，`starvation_events` 为欠载次数。
- 本轮暂定 NTSC 正常网络门槛为全局和各窗口 59–62 FPS、取帧间隔 P99 ≤ 34 ms、最大 ≤ 100 ms，窗口内音频回调必须推进。两端须同局同版本、固定核心、满帧且无缺口、验证到末帧、音画摘要与采样帧总数一致，画面有变化、PCM 有信号、无欠载或溢出。强负载及故障注入使用相同判定并单列失败。
- 该入口绕过 Slint，实际驱动静音 CPAL 回调。仍需在发行界面单独验收显示器呈现、扬声器听感、手柄响应、暂停、重开和断连。实测见[状态记录](./kickoff-status-v1.0.md#lan-e6-实时音画与双桌面验收)。

#### LAN-E7 高负载音频连续性与发行长测

以下为 E7 阶段方案，缓冲回落、可选压力上限与双桌面检查已由 E8 更新。

桌面 LAN 的[音频队列](../crates/retrobox-emulator/src/runtime/audio.rs)改由[模拟线程](../crates/retrobox-emulator/src/core_process.rs)在授权执行后直接写入。设备和 CPAL 流仍由原线程持有。挂载时与帧发布共用队列锁，按序补入尚在队列中的至多六帧，之后 Slint 取图不会重复提交 PCM。画面淘汰不再同时丢弃已提交的音频。核心仍须等待门控，缺失的模拟帧不会凭空补音。旧对局的音频提交和暂停操作按本地代次丢弃。

- 当前联机预缓冲 64 ms，桌面常规速率控制目标 84 ms，常规容量 125 ms。预缓冲和目标相较 E6 分别增加 16 和 17 ms。开始消费后若下次提交前仅剩不足 40 ms 音频，目标提升至 108 ms，容量提升至 150 ms。通过速率控制逐步补足，期间持续播放。保留至暂停清空、采样率改变、重开或离房，最多比常规目标额外增加 24 ms。该机制无法保证抵御首次突发长停顿，设备实际延迟需另测。欠载时间继续计入缺失采样帧，恢复时约 3 ms 渐入。暂停清空缓冲，恢复重新预缓冲。macOS 的联机模拟线程及隔离核心请求交互级调度优先级，系统调度仍可能延迟。
- 使用同一机器、同一发行二进制和游戏分别做普通与压力回环。压力进程数取本机逻辑核数与 32 的较小值，命令示例按 10 核设置。每进程循环执行整数求和，限时 90 秒，测试结束时回收，工作进程提前退出判失败。仅允许 60–3600 帧的压力回环。不要在常规长测同时运行压力任务。
- 报告 v2 同时记录逐帧收到的立体声采样帧、实际入队量和静音处理前的非零输出采样帧。某个窗口末尾模拟线程可能领先于读取端，允许已提交量暂时领先。最终入队量须等于收到量，并有非零回调输出。保留 E6 的丢帧、欠载、溢出、帧间隔、缓存和检查点门槛。普通比较仍支持成对的 v1 报告。
- 两台桌面分别按 E6 的 host 与 guest 命令运行，使用默认 108600 帧，每次新建报告。有线及 Wi-Fi 分开验证并互换角色。E7 的 `--desktop` 要求 v2、关闭调试断言、非回环端点、每端至少 1800 秒。它无法排除同一机器使用私网地址，也无法验证安装包来源。须人工核实设备、发行包、网络接口、手柄、显示器和扬声器。普通 `--long` 仅额外核对时长。

```sh
python3 prototype/scripts/lan_accept.py loopback "$EXE" "$NES_ROM" "$LOAD_DIR" --frames 3600 --load-workers 10
python3 prototype/scripts/lan_accept.py loopback "$EXE" "$NES_ROM" "$LONG_DIR" --frames 108600
python3 prototype/scripts/lan_accept.py compare "$LONG_DIR/host.json" "$LONG_DIR/guest.json" --long
# 仅用于两台桌面的发行报告
python3 prototype/scripts/lan_accept.py compare host.json guest.json --desktop
```

[验收记录](./kickoff-status-v1.0.md#lan-e7-高负载音频与发行长测)区分同机压力、回环长测和双桌面实机。

#### LAN-E8 极端负载调度与音画队列延迟

- [QUIC 收包线程](../crates/retrobox-netplay/src/transport.rs)将控制或输入消息成功入队、[帧门控](../crates/retrobox-netplay/src/session.rs)发布执行结果后唤醒对应[会话协调线程](../crates/retrobox-netplay/src/live.rs)。通知可合并，消息仍由原队列保存。保留运行期 1 ms、空闲期 8 ms 超时轮询处理计时器和其他命令。macOS 协调线程和 QUIC 运行时请求与模拟线程相同的交互调度级别，操作系统仍决定实际调度。
- [帧时钟](../crates/retrobox-emulator/src/core_process.rs)在门控授权后允许分步追回最多五个帧周期的延迟，每个周期最多缩短四分之一。超过五个周期重新计时。音频速率控制已要求放慢且仍落后超过四分之一周期时清除积欠，避免恢复阶段追帧导致音频溢出。保持每个逻辑帧都需要授权。
- [播放队列](../crates/retrobox-emulator/src/runtime/audio.rs)保留 64 ms 开始播放、84 ms 常规目标和 108 ms 抖动目标。进入额外缓冲后，若入队前余量连续 12 秒音频都不低于 55 ms，回到常规目标并通过速率控制逐步消化额外缓冲。按收到的采样帧累计稳定时长。低于 55 ms 重置计时，低于 40 ms 时仍启用额外缓冲。暂停、换采样率和重开清空计时。
- [报告 v3](../crates/retrobox-app/src/lan_accept.rs)按整局及每 3600 帧记录 `audio_queue_us` 与 `video_queue_us`。依次为 P50、P95、P99 和最大值，单位微秒。音频值为取帧时排队采样帧数除以源采样率，包含尚未播放的当前音频。视频值为模拟端帧入队到验收线程取走的单调时钟间隔。两者均为软件队列统计，不能直接相减推算声画同步，也不覆盖显示器、声卡和扬声器延迟。
- 本轮新增暂定门槛为整局及每窗口音频排队时长 P95 不超过 125 ms、视频排队时长 P99 不超过 17 ms。沿用 E6、E7 的完整性和播放质量门槛。普通比较支持同版 v1、v2、v3 报告。E8 的双桌面 `--desktop` 需要 v3（E9 起改用 v4 与显示窗口），客机检查房主地址是否属于本地接口，若相同或无法确认则拒绝。仅记录判断结果。仍需核实设备独立性、网络路径和包来源。
- 依照 E6 两台桌面的 host 和 guest 命令采集默认 108600 帧。先后使用有线、Wi-Fi 并互换角色，每轮使用新的输出路径。回环压力测试为可选操作，最多每逻辑核三个计算进程且总数不超过 32，仍限 3600 帧和 90 秒，以下按 10 核举例。其他负载需单独记录，避免将同样的进程数等同于同样的调度压力。

```sh
python3 prototype/scripts/lan_accept.py loopback "$EXE" "$NES_ROM" "$LOAD_DIR" --frames 3600 --load-workers 30
python3 prototype/scripts/lan_accept.py compare host.json guest.json --desktop
python3 -B prototype/scripts/test_lan_accept.py
```

确定性时钟、缓冲回落、通知和报告回归随默认测试及 Python 测试运行。实际结果见[状态记录](./kickoff-status-v1.0.md#lan-e8-极端负载调度与音画队列延迟)。

#### LAN-E9 编译、索引和磁盘叠加验收

[混合负载脚本](../prototype/scripts/lan_mixed_load.py)在 macOS 单机双进程回环上同时执行以下工作。准备已编译的发行可执行文件、与 E5 一致的核心、同一款有活动画面和持续声音的 NES 游戏，以及位于 Spotlight 可索引卷上的现有临时目录。目录不应位于云同步区，默认使用仓库的 `target`。脚本只创建并回收自己的随机子目录。结果目录须为新路径。

- 并行使用系统 Clang 以 `-O2` 编译合成 C 代码，每路反复覆盖一个独立目标文件，最多两倍逻辑核且不超过 20 路。不会清理项目构建缓存。
- 每秒更新 128 个合成文本文件并执行 `mdimport -i`，结束后等待 `mdfind` 返回对应目录下的完整文件集合。统计导入请求和最终确认的文件数，未逐次证明服务端已处理每个版本。不会修改系统索引设置。
- 每半秒最多写入 16 MiB，使用 `F_NOCACHE`、`fsync` 并逐块回读比对。始终复用同一文件。单次最多启动 90 秒的负载，子进程另有超时。默认 3600 帧，允许 600–3600 帧且为 60 的倍数。
- 等所有工作线程都完成首轮才开始对局采集，`load.json` 统计双端进程运行区间的完成量，含建联和退出。各路至少完成两次，必须确认 128 个文件，仍须通过主客机报告比较。工作进程启动失败、索引不可用或负载提前结束均不能放行。不同设备上同样的任务数不等于相同压力。

```sh
python3 -B prototype/scripts/lan_mixed_load.py "$EXE" "$NES_ROM" "$MIX_DIR" --jobs 12 --render
python3 -B prototype/scripts/lan_mixed_load.py "$EXE" "$NES_ROM" "$MAX_DIR" --jobs 20 --render
python3 -B prototype/scripts/lan_accept.py loopback "$EXE" "$NES_ROM" "$LONG_DIR" --frames 108600 --render
```

**双桌面发行检查**沿用 E6 的邀请保密要求。使用同一版本的发行包，在两台机器分别运行房主和客机命令，保持窗口正常显示，不要遮挡或最小化。交换角色及切换网络都需要新的报告。默认 108600 帧，时长仍以两端各满 1800 秒判定。

```sh
python3 -B prototype/scripts/lan_accept.py host "$EXE" "$NES_ROM" host.json --bind "$LAN_IP" --render
python3 -B prototype/scripts/lan_accept.py guest "$EXE" "$NES_ROM" guest.json --render
python3 -B prototype/scripts/lan_accept.py compare host.json guest.json --desktop
```

**v4 时序报告**保留 E8 门槛。普通比较兼容同版 v1 至 v4，`--desktop` 必须为 v4 且两端都启用 `--render`。指标数组依次为 P50、P95、P99、最大值，单位微秒。统计只保留有界时序记录，不写入游戏画面、原始音频或路径。

- `playout_us` 从核心帧入队到该批首个源采样帧被音频回调消费的预计播放时间，含回调内偏移和 CPAL 提供的预计播放延迟。每一批都须有记录。输出保持静音，不改变系统音量。
- `render_us` 从同一入队时刻到 Slint 验收窗口的 AfterRendering 回调。`render_gap_us` 记录不同帧实际渲染完成的间隔。验收窗口只保留最新待显示帧，合并显示更新与工作进程输出缺帧分别检查。
- `absolute_skew_us` 仅配对同帧号的两端时刻，统计绝对差。`video_later` 是视频时间晚于预计播放的次数。该组合不含真实扬声器出声、显示器扫描输出及完整大厅界面的增强渲染开销。物理端到端延迟仍需外部采集。
- 本轮暂定 P95 预计播放延迟 ≤ 140 ms，开启显示时还要求同帧匹配达到总数的 90%、渲染延迟 P95 ≤ 34 ms、渲染间隔 P99 ≤ 50 ms 且最大 ≤ 150 ms、同帧绝对差 P95 ≤ 125 ms。所有阈值均为工程回归条件，仍需实际体验验收。

[播放队列](../crates/retrobox-emulator/src/runtime/audio.rs)维持 84 ms 常规目标。第一次余量低于 40 ms 时，若尚有至少 25 ms 则先增至 96 ms。低于 25 ms、欠载恢复或再次跌破低水位时增至 108 ms。保持健康水位累计 5 秒后退回 96 ms，12 秒后回到常规目标，均通过速率调节过渡。详见[验收记录](./kickoff-status-v1.0.md#lan-e9-编译索引和磁盘叠加验收)。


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

## 桌面大厅实现补充（2026-12-28）

1. 公开发现采用 `_retrobox._udp.local.`，默认关闭。房主仅在所选局域网地址上发布随机实例名、随机主机名、端点、协议大版本和空位。发现仅填入地址，禁止把发现记录当作身份凭证。指纹、昵称、邀请码和游戏信息不写入发现记录。房间满员、开局或离开时撤销发布。
2. 准入完成后，房主在控制流的 `Admit` 后发送 `Compatibility { requested_seats: 0 }`，约定零表示房主提供游戏及兼容指纹。已预选游戏的客机仍可直接提交兼容信息。大厅客机等收到房间指纹后，在本地按平台和 SHA-256 索引查找并重读文件校验，仅在摘要匹配后发送 `requested_seats: 1` 的本机指纹。双方按原兼容规则判定。未找到游戏或选错文件时保留本次准入，允许手选重试，不传游戏文件。
3. QUIC 每 5 秒保活，手动审批仍有独立期限。获准后 10 秒仍未收到游戏信息的大厅客机提示检查房主版本并关闭连接，该期限不限制收到指纹后的本地选文件时间。

## 桌面多核心联机（2026-12-28）

| 平台 | 核心 | 单文件卡带 | 指纹帧率（毫赫兹） |
|---|---|---|---|
| NES | FCEUmm | .nes / .unf / .unif | 保留原协议值 60098 |
| SNES | Snes9x | .sfc / .smc | 样例 60099 |
| MD | Genesis Plus GX v1.7.4 51348f6 | .md / .gen | 样例 59923 |
| PC Engine | Beetle PCE | .pce | 样例 59826 |
| Atari 2600 | Stella 2014 | .a26 | 样例 59920 |

- 双方使用[平台配置](../crates/retrobox-domain/src/netplay.rs)选择核心。后台通过隔离的核心进程读取身份和帧率，仅接受预期核心与 59–61 Hz，按 NTSC 配置处理。新增平台按核心报告值取整到毫赫兹。卡带压缩包、光盘及 50 Hz 模式暂未开放。FBNeo 归档的独立规则见下文。
- 客机先核对平台和文件摘要，再提交兼容指纹。双方须通过核心版本、时序、控制器等兼容检查。双人锁步使用两帧预热和每 60 帧一次的状态检查。核心启动或预热返回错误时通知对端中止。
- [实核回归](../crates/retrobox-app/tests/emulator/lan_multicore.rs)使用现场生成的双手柄、视频寄存器和内存混合样例。分别向两端口注入差异，三个新增核心均能定位到第 17 帧。MD 后续验证见下节。仍需补做双机网络、实际游戏和特殊芯片验收。
- 2026-12-28 在同一台 Mac 上运行 `--netplay-probe`，9 个自制样例各 3 次冷启动，每次 100,000 帧、1,667 个检查点，全部通过。每个核心的基础样例另含关闭中间摘要的对照。该结果限于双进程确定性，双机长局仍按 LAN-E/F 验收。

## MD 双进程初始摘要修复（2026-12-28）

同一自制卡带预热两帧后，两份序列化状态中有 164 个字节不同。逐字段对照 Genesis Plus GX 51348f6 的 `core/sound/ym2612.c` 和 `core/state.c`，差异来自 6 个声道各 4 个 DT 指针、5 个连接指针和 Z80 的中断回调。进程间的加载地址会变化。

- [隔离 Worker](../crates/retrobox-emulator/src/core_process/worker.rs) 在启动时检查核心身份、64 位小端布局、1,036,288 字节状态长度、`GENPLUS-GX 1.7.6` 状态头以及回调字段与实际导出符号的对应关系。缺少符号或布局不符时拒绝启动 MD 联机。
- [摘要处理](../crates/retrobox-emulator/src/core_process/md_digest.rs) 对预热和后续检查点采用同一规则。仅在一次性摘要缓冲区中将 55 个指针槽中的非空地址转换为相对回调地址的偏移，保留算法 5 的空连接。音频路由、寄存器、工作内存和 SRAM 仍参与比对。单机存档及运行中的核心内存不受影响。
- 三组自制卡带均在第 137 帧注入输入差异并准确定位。双端大厅分别以 .md 和 .gen 验证主客流程，两个手柄端口分别在第 17 帧注入差异并定位。验证环境为本机 macOS arm64。
- MD 长测中，双手柄、工作内存、FM 寄存器样例各通过 3 次 100,000 帧冷启动，每轮 1,667 个检查点。双手柄样例另通过关闭中间摘要的对照。

## FBNeo 双人锁步（2026-12-28）

| 板型 | 已验证的游戏集名 | 核心与帧率 |
|---|---|---|
| CPS1（含 QSound） | `sf2`、`dino`、`captcomm`、`wof`、`punisher` | FinalBurn Neo v1.0.0.03 b59dfea，59.630 Hz |
| CPS2 | `sfa2`、`ddsom` | 同上 |

- 这是单文件卡带以外的受限扩展。[游戏集表](../crates/retrobox-domain/src/netplay.rs)检查文件名与 .zip / .7z 后缀。独立游戏集按标准小写游戏集名加载。拆分集和独立磁盘按下文的依赖规则准备。个人机台存档不参与联机。其他游戏集可尝试下文的实验性检测。
- 双方必须具有相同的归档字节。重新压缩即使内容相同也需要重新匹配。兼容指纹记录归档 SHA-256、集合名、核心构建、时序及按键名排序的核心原始选项值摘要（含动态 DIP）。启动、重开时再次检查临时副本和核心选项。游戏文件不通过网络分发。
- 仅开放两个网络座位。各端用本地数字控制器操作自己的座位。默认按 5 或手柄 Select 投币，Enter 或 Start 开始。按键映射沿用街机配置，机台服务和测试键不参与本地联机采样。
- 实核测试需本地提供完整游戏集。设置 `RETROBOX_CPS_DIR` 指向归档目录后运行 `cargo test -p retrobox-app --test lan_netplay fbneo_cps -- --ignored`。短测覆盖 7 个游戏集，先投币和开始，再于第 568 帧分别改变 1P 或 2P 输入。大厅用例使用 sf2、sfa2，长测使用 sf2、sfa2、dino。不要把归档或 BIOS 提交到仓库。

## Neo Geo 和 MAME 双人锁步（2026-12-28）

已验证的桌面街机按原始游戏集名选择核心。下表扩展此前 CPS 的范围。不同构建、时序、游戏集、归档摘要、机台选项或 BIOS 摘要不允许对局。文件必须由双方在本机提供。

| 核心 | 游戏集 | 实测帧率（Hz） |
|---|---|---|
| FBNeo b59dfea · Neo Geo | `mslug`、`mslug2`、`kof97`、`kof98`、`samsho2`、`fatfury2` | 59.180 |
| MAME 2003-Plus 457f5c7 | `snowbros` | 57.500 |
| MAME 2003-Plus 457f5c7 | `gunbird` | 59.300 |
| MAME 2003-Plus 457f5c7 | `mk2` | 53.205 |
| MAME 2003-Plus 457f5c7 | `ssriders`、`gunbird2`、`s1945ii`、`s1945iii`、`pbobble`、`silkworm`、`grdians`、`arabianm` | 60.000 |

- Neo Geo 的时钟在装载时初始化。FBNeo b59dfea 的 `BurnGetLocalTime` 在联机模式下使用固定起点，常规的首次状态序列化才设置联机标记，晚于装载。[隔离进程](../crates/retrobox-emulator/src/core_process/worker.rs)在装载前检查构建并设置核心导出的 `kNetGame`。不屏蔽任何序列化字段，也不改系统时间。更换构建需重验导出符号、数据类型与初始化时序。
- [归档隔离](../crates/retrobox-emulator/src/core_process/arcade.rs)为 Neo Geo 额外复制与游戏同目录的 `neogeo.zip` 或 `neogeo.7z`，两者同时存在时优先 ZIP。比较实际使用的 BIOS 归档摘要，重开时再次检查。双方不得混用重新压缩过的文件。
- MAME 直接读取 ZIP。macOS 可用系统 bsdtar 在临时目录内把 7z 转成 ZIP，单个转换输出上限 512 MiB，不解包到游戏目录。双方仍比对原始归档。锁步不执行快照恢复。当前核心报告部分存储区映射未纳入快照，不能仅靠序列化摘要排除所有失步，离线探针还在检查点对照音画摘要。暂不支持回滚和快照重连。
- 本机实核测试设置 `RETROBOX_ARCADE_DIR` 指向自备游戏集目录，运行 `cargo test -p retrobox-app --test lan_netplay neo_geo_and_mame -- --ignored`。短测分别改变第 568 帧 1P 和 2P 输入，检查此前摘要一致、此后可区分。长测对两个核心各选三组，另跑 mslug 和 snowbros 关闭中途摘要的对照。

## 街机归档自动检测（2026-12-28）

以上 24 个游戏集保留原有实测配置。其他游戏集可在桌面大厅尝试双人锁步，界面标注“实验性”。双端匹配通过只说明当前核心可以装载并读取状态，具体游戏的双人输入、长局确定性和特殊控制器仍需单独检查。

1. 游戏集名取自 ZIP / 7z 文件主名，统一转小写，限 1–64 个 ASCII 字符，首字符为字母或数字，其余可含下划线和连字符。排除常见独立 BIOS 名称。克隆版和磁盘游戏的依赖由本地驱动索引解析。
2. 房主[后台探测](../crates/retrobox-app/src/netplay_session.rs)优先选择 FBNeo，再尝试 MAME 2003-Plus。按驱动声明检查父集、主板 BIOS 和磁盘。每次使用独立临时目录和独立进程。MAME 在 macOS 以外需要 ZIP。名单外归档可在建房前切换核心，切换失败保留原选择。
3. [兼容检查](../crates/retrobox-netplay/src/compat.rs)沿用固定构建、控制器及机台设置校验。未收录游戏使用核心报告的 30–75 Hz 帧率，精确到毫赫兹，双方必须相同。客机按房主的核心 ID、游戏集名、原始归档摘要、BIOS 和附加文件摘要匹配。重开前复核沙盒副本、核心、帧率与选项，双方初始摘要相符后开局。
4. 自备归档后设置 `RETROBOX_ARCADE_DIR`，执行 `cargo test -p retrobox-app --test lan_netplay open_arcade -- --ignored`。仅运行 `open_arcade_probe` 时可用 `RETROBOX_PROBE_SETS` 指定逗号分隔的游戏集名，设置 `RETROBOX_PROBE_MAME=1` 可单测 MAME。探测失败时检查 ROM 版本、文件完整性及核心是否支持该驱动。

## 街机父集、BIOS 与 CHD（2026-12-28）

从大厅选择子集或游戏本体的 ZIP / 7z。以下目录树列出三种放置示例。实际文件名和版本取决于驱动。

```text
街机/
  mpatrolut.7z
  mpatrol.7z
  kov.7z
  pgm.zip
  primrag2.7z
  coh1000w.zip
  primrag2/
    primrag2.chd
```

- [本地驱动索引](../crates/retrobox-emulator/src/core_process/arcade-deps.tsv)记录 FBNeo b59dfea 与 MAME 2003-Plus 457f5c7 的父集、主板名及磁盘名，只负责查找依赖。索引外的独立归档仍可检测。更换构建时先核对 ABI，再用[生成脚本](../prototype/scripts/arcade-dependencies.py)从受信任的对应核心重新导出。
- [隔离准备](../crates/retrobox-emulator/src/core_process/arcade.rs)对无磁盘的游戏先尝试直接加载，失败后再加入驱动声明且本地存在的父集和 BIOS，优先选择同目录同名 ZIP，其次为 7z。两个核心对同一游戏的依赖可能不同。MAME 在 macOS 可临时转换主归档及附加归档，其他平台使用 ZIP。
- 磁盘驱动按驱动声明的文件名先检查游戏集子目录，再查父集子目录，最后查同目录的同名 CHD。FBNeo 第一块磁盘也可在游戏集子目录以游戏集名命名。多盘按驱动顺序处理，缺盘停止。只把选中的文件复制到隔离目录，磁盘使用独立副本，差分文件留在临时会话内。大磁盘需预留副本空间，建房检测、开局和重开均有磁盘开销。
- [会话指纹](../crates/retrobox-netplay/src/compat.rs)保留 FBNeo Neo Geo 原有 BIOS 字段。其他父集、主板归档和 CHD 在复制时流式计算 SHA-256，将规范相对名长度、名称、内容摘要按固定顺序汇总为 `arcade-files-v1`。不传输文件或绝对路径。客机遵循房主选用的核心和附加文件模式，摘要不符可以重选。开局和重开重新复制并比对，之后仍需双方初始状态一致。旧版本无法匹配带新依赖字段的会话。
- 设置 `RETROBOX_ARCADE_DIR` 后可运行 `cargo test -p retrobox-app --test lan_netplay arcade_dependencies_lobby -- --ignored`，需自备 mpatrolut、mpatrol、bonzeadv、cchip、kov、pgm。CHD 实际兼容性还受核心支持的游戏版本和状态序列化能力限制。

### MAME PGM 联机时钟与冷启动检查

- MAME 2003-Plus 457f5c7 的 PGM 机台在锁存日历时读取主机本地时间。隔离联机进程在装载游戏后、预热前，通过该版本的 16 位程序空间处理接口为 CPU 0 的 `0xc00006–0xc00007` 注册[模拟日历](../crates/retrobox-emulator/src/libretro/pgm_clock.rs)。从 2000-01-01 零时开始，每 60 个已执行帧推进一秒。等待、暂停和宿主时区不影响时钟。不改变系统时间、单机模式或其他机台。时钟版本计入机台选项摘要，缺少接口时停止加载。
- 本地预检保留核心明确报告的缺件名称，最多显示六项，过滤路径。缺少 ROM 内部文件时仍要求使用完整匹配的归档，不补写占位内容。
- 运行 `RETROBOX_MEDIA_SETS=kov,orlegend,mpatrolut,bonzeadv cargo test -p retrobox-app --test lan_netplay arcade_media_cold_start -- --ignored` 可复测。先设置 `RETROBOX_ARCADE_DIR` 指向自备归档。每个样本在两次冷启动之间比较依赖摘要、预热后的状态和 SRAM，随后注入两端投币与开始输入，每 60 帧检查一次，持续 600 帧。也可指定有完整依赖的 CHD 游戏集名。

## v0.4 一级 `联机` 页签、跨端 mDNS 发现对齐与实机对战（2026-12-29）

- **单层弹框与页内下钻**：桌面端 [`NetplayPage`](../crates/retrobox-ui/ui/pages/netplay_page.slint) 与 Android [`MobileNetplayPage`](../crates/retrobox-android/src/mobile_netplay.slint) 将联机大厅提升至主导航第 3 个页签（`首页 | 游戏库 | 联机 | 收藏`），以页内 `hub -> create -> room` 三态替代模态建房弹窗；详情页与快捷抽屉先关闭抽屉再切换至 `联机`，游玩态查看房间先关闭暂停层再展示单层 `NetplayRoomOverlay`（始终 `<= 1` 层模态）。
- **自动扫描、推荐可联机游戏与单独指定 ROM**：进入 `联机` 页签立即后台扫描 `_retrobox._udp.local.` 并每 6 秒定时刷新；`create` 下钻自动推荐当前游戏库可联机条目并保留「单独指定 ROM…」文件/SAF 选择。两端通过共享 [`retrobox_netplay::lobby`](../crates/retrobox-netplay/src/lobby.rs)（`v=1`、`free=1`、`host`、`game`、`plat`、`core` 与仅用于 Path B 一键拨号的短期证书指纹 `fp`；绝不广播 ROM SHA-256 与邀请码）实现跨系统发现互通，Android [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 在浏览与建房期间申请 `WifiManager.MulticastLock`。
- **Android 离线二维码扫码**：[`retrobox_netplay::qr_decode`](../crates/retrobox-netplay/src/qr_decode.rs)（纯 Rust 自适应二值化、单应矫正、BCH 格式纠错与 Ver 1–16 Reed-Solomon 解码，`4 passed`）配合 [`QrScannerActivity.java`](../platforms/android/app/src/main/java/com/retrobox/QrScannerActivity.java)（`Camera2` `YUV_420_888` 紧凑 Y 平面 + 相册选图兜底）实现纯本地离线扫码加入。
- **Mac ↔ 小米 15 真实无线联机实测**：Mac（`192.168.1.4`）创建《最终幻想 1 - 黑暗篇》（`NES · FCEUmm`，SHA-256 `ffc36fcc05ba`）公开房，小米 15（`38a4fe3d` / `192.168.1.3`）经 `_retrobox._udp.local.` 自动发现并点击「加入」，双方核对 **Path B `SAS: 110555`** 批准后库内自动按摘要命中同一 ROM，RTT 探测 `p50 5.9 ms · p99 34.6 ms · D=2`，隔离对战实测推进至 **校验帧 `#9119`（`61.2 FPS`、零失步）** 并验证暂停查看房间与清洁离房。
