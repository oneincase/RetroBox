# RetroBox UI 审计与整改记录 v0.3

## LAN-D Slint UI 与联机交互审计回归（2026-12-27）

- **回归环境**：macOS `TestingBackend` 无头回归 [`ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs)（`netplay_*` 2 项：`netplay-room-host-lobby`、`netplay-room-guest-path-b`、`netplay-hud-paused`、`netplay-hud-desynced`、`netplay-in-match-pause-overlay`）及真实 `fceumm_libretro.dylib` QUIC 双端点闭环 [`lan_netplay.rs`](../crates/retrobox-app/tests/emulator/lan_netplay.rs)（房主全流程 + 客机 Path B 手动/SAS 准入流程，共 8 项非 `100k` 实核测试通过）。
- **重点核验**：主菜单索引 5 与详情页索引 16 键盘/手柄触发正常；`text-edit-active` 置位时 `Esc/Back` 仅清输入焦点不误关房间窗口；`DetailPauseOverlay` 点击「请求全局暂停」(`netplay-sync-pause`) 自动收起本地 Pause 面板交由 `NetplayHudOverlay` 接管焦点；本地暂停浮层打开期间向远端发全中立端口而不单端停机；全部 NIC 过滤、ROM SHA-256、QR 渲染、QUIC 连接/清理与 `.trace` 导出均由 `UiIo::run` 卸载出 UI 线程。

## Wii U 汉化包与 Mod

`wiiu_mods_loading_blocks_stale_actions_but_allows_back` 验证加载时无法切换旧条目，返回可用，加载完成后确认键生效。扫描和冲突提示按请求版本回投，同名包按 ID 区分。

## Wii U 缓存预热

`wiiu_warmup_shows_progress_and_yields_to_pause` 覆盖未知总数、管线进度、暂停隐藏、恢复和结束。进度来自后台帧通道，UI 心跳只读内存快照，计数或秒数变化时才更新文本。

## 映射器交互回归

- Wii U 的 W 与方向键下曾与十字键共用输入。现通过 `wiiu_keyboard_moves_and_looks_without_sending_dpad_down` 从 Slint 发出组合键，检查左右摇杆、数字键和松开回中，并复查键盘视图可采集右摇杆下。核心回调层另测独立的十字键与双摇杆。
- `mapper_previews_swaps_before_saving_and_resets_only_the_selected_device` 使用真实绑定回调和内存保存计数，核对无效输入、重复绑定、取消交换、键盘交换后运行时输出、PS 符号预览、设备独立重置和体感与端口保留。
- `mapper_picker_and_paused_controls_are_navigable_without_mouse` 通过 Slint 模拟方向、确认和返回，覆盖平台选择、切换视图取消采集、暂停面板跳过锁定范围与重置确认。软件渲染截图另查 760×480 英文窄窗键帽和 1280×720 中文双列对照。

键盘改键回归用 D 作为向右、右箭头作为确认。暂停菜单长按 D 可换槽，右箭头重复事件不会触发确认。手柄模拟测试验证摇杆在死区边缘波动时不重复触发，摇杆回中与另一只手柄松键均不打断十字键连发。

## 分屏操作回归

NDS 快捷切屏与 3DS 共用入口。界面回归通过模拟鼠标点击游玩顶栏和暂停快捷栏，检查焦点 8 → 10 → 11 → 10 与确认动作。核心选项写入经后台串行队列处理，连续点击按上次完成的布局计算，已退出会话的回调不能覆盖当前角标。触笔移动只读取单项缓存。真实核心帧尺寸记录见[开工状态](./kickoff-status-v1.0.md)。

Linux CI 160459390980 在中文缺字时顶栏分屏按钮偏短，设置最小宽度，保留 3DS 实际点击和三次切换断言。

QA-003 在软件后端检查空库、千条及万条索引，逐步移动焦点到末行并连续输入搜索，确认只呈现最终搜索结果。时间数据见开工状态。

密钥轮换、配对与同步串行调度。跨设备写入仍需用户暂停，待真实 HTTPS 双机验收。

键盘、手柄和鼠标的连接测试与保存分别触发。验证只测试时保存回调次数为零。

内嵌封面逐张解码，单次补全最多保留 4 张等候显示。启动与退出阶段的磁盘工作移至后台。

回归检查第 10 槽与第 1 槽左右循环、重新打开游戏库后的元数据与删除。

核心选项分类按钮按语言固定宽度，跨字体回归按分类中心定位。

> 继承并演进自 [`ui-audit-and-optimization-v0.2.md`](./ui-audit-and-optimization-v0.2.md)（v0.2 历史原型规范保持不动，本文记录 v0.3.0 大屏架构的现网缺陷审计与 Batch 4A–4D 整改验收）。

## 一、v0.3.0 审计缺陷总览（基线 `5479e40`）

1. **P0 阻断与状态错乱（Batch 4A）**：
   - `PillButton` 根属性固定 `width: 120px` 锁死弹性布局，导致详情/暂停 3 按钮行溢出抽屉右边距、`GfxOverlay`/`SyncOverlays`/`SettingsPage` 多处双按钮缩左留白；
   - 设置页分类 3「局域网配对」折叠态下 `settings-activate` 未加 `manual-open` 守卫，导致「轮换加密密钥」「解除配对」键盘/手柄死代码并误聚焦隐藏输入框锁死导航；
   - 设置页分类 0/1/2 共 7 个 `TextInput` 缺少 `Key.Escape => focus-home()`（`keyboard-focus` 为兄弟节点），点击后永久劫持键盘；详情改名点击遮罩关闭亦未恢复焦点；
   - `GfxOverlay` 详情入口错绑全局作用域 `"*"`、编辑非运行作用域时 `Display::send` 未预览当前 `self.scope`、整行 `0.57`/`0.68` 比例判定导致点 `‹` 左箭头反而 `+1`、末行 Reset 按确认误提交关闭；
   - 同步冲突弹窗点「稍后处理 / Esc」未清理 Rust `pending_launch` 残留，「全部同步」遇冲突弹无后端支撑的死胡同弹窗；
   - 模态层叠视觉 Z 序与 `nav()` 拦截顺序倒挂（`ExitConfirmOverlay` 排在 `About`/`CoreOptions` 后，`SyncOverlays` 视觉垫底）；
   - 全局 `Toast` 在详情/暂停页被 `!pause-open && !detail-open` 屏蔽且固定 360px 溢出，并与可操作 `load-error` 横幅共用 4 秒自动清除计时器。
2. **P1 焦点滚随、手柄可达性、高危确认与响应式碰撞（Batch 4B / 4C）**：
   - 详情/暂停非即时存档平台（PSV/Wii U/Flash/Java）详情仍露槽位操作、暂停滚随公式按未映射行号计算致 `760×480` 滚白、底部扩展工具栏手柄不可达；
   - 删槽位/移出库/移除 ROM 目录/恢复备份/轮换密钥/解除配对/重置画质与键位/核心选项重置缺少二次确认；
   - 设置页分类 0/1/2/3/5 焦点无滚随、分类 5 焦点顺序错乱且手柄捕获提示误导按 `B` 取消、主音量鼠标无法调小、设置页误响应 `Q/E/C` 跳出、分类 0 重复关于行移除；
   - `CoreOptionsOverlay` 滚随视口错用窗口高度、`GfxOverlay` 缺焦点滚随；
   - Windows/Linux 顶栏 100px 标题三键与居中导航碰撞、同步胶囊英文截断、`HomePage` `760×480` 按钮与「按平台进入」重叠、`PlayingPage` `PerfHud` 与 `VirtualPad` 互遮、`ControllerMapper` 16 键芯片带溢出；
   - 游玩态退出取消未恢复 PSV 背触锁存、`VirtualPad` 缺 `N64/DC/SATURN/PC-FX` 扩展触发键、暂停时顶栏透过遮罩半透。
3. **P2 视觉打磨、全局按键帽一致性与双语收口（Batch 4D）**：
   - 全局 `key-prompt-style` 未贯通 `LT/RT`、空收藏提示、`GfxOverlay`、`VirtualPad` 与底栏提示；
   - 无封面卡片重复标题/平台名与告警角标叠压、`GameCard` 隐形按钮点击穿透、空搜索失焦跳动、首页 `Esc/B` 改为弹出退出确认、单游戏告警精准跳转核心或 BIOS 视图；
   - `launch_io_error`/备份标题/PSV & Wii U 存档文案双语与语义修正、后台静默更新在主界面齿轮与设置侧栏提供角标提醒。

## 二、整改批次与验收状态

| 批次 | 目标范围 | 状态 |
|---|---|---|
| **Batch 4A** | 全部 7 项 P0 阻断修复（`PillButton` 弹性契约、配对折叠态、7 输入框 `Esc`、画质单游戏作用域+实时预览+独立 `‹`/`›`+Reset 确认、冲突取消清理、模态 Z 序对齐、Toast 与错误横幅分离） | 已完成 |
| **Batch 4B** | 详情/暂停非即时存档收口与工具栏手柄可达、统一高危二次确认弹窗、设置页全分类滚随+分类 0 去重+分类 5 顺序重排+主音量步进、`CoreOptions`/`Gfx` 滚随与快捷键 | 已完成 |
| **Batch 4C** | `760×480` 及 Windows/Linux 顶栏防撞、同步药丸自适应、首页紧凑重排、`PerfHud` 紧凑避让、`VirtualPad` 平台补齐与 PSV 背触状态同步 | 已完成 |
| **Batch 4D** | 全站 `key-prompt-style` 贯通、卡片去重与防穿透、首页 `Esc/B` 弹出退出确认、双语错误/可读备份标题与更新提醒角标 | 已完成 |
