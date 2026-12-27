# RetroBox UI 审计与整改记录 v0.3

## Android UI 全面打磨与模拟器复测（2026-12-28）

- **排查并修复三项实测缺陷**：
  1. **系统 Back 焦点丢失直退**：使用页内搜索或弹窗 `TextInput` 后隐藏输入框会使 Slint 焦点链脱离 `keys := FocusScope`，导致 `events.rs` `dispatch_event_with_result(Key.Back)` 返回 `Rejected` 进而退出事件循环。改由 [`events.rs`](../crates/retrobox-android/src/events.rs) 直调 [`StartupWindow::system-back`](../crates/retrobox-android/src/android.rs) 并在 `search-open`/`dialog-kind` 收起后恢复 `keys.focus()`；在 `RetroBoxA0` 实测使用 Gboard 搜索及弹窗设置后连按 `KEYCODE_BACK` 均稳定逐层返回且主界面保持存活。
  2. **IME 预编辑占位符重叠与设置文案微截断**：`LibraryShell` 搜索框与 `MobileDialogs` `DialogField` 占位文本增加 `preedit-text == ""` 条件，避免 Gboard 组合态（`Star`）与提示语重叠；`MobileSettings` 第 0 页第 3 行说明精简为 `"支持换封面与改名"` 后完整无省略号。
  3. **横屏右系统导航遮挡与游玩 HUD 越界**：`LibraryShell` 详情侧栏引入 `panel.pad-r` 对齐右侧安全区避让导航三键；[`android.rs`](../crates/retrobox-android/src/android.rs) 与 [`session.rs`](../crates/retrobox-android/src/session.rs) 收紧横屏游玩左上角帧率胶囊宽度与空格，在 `2160×1080` 实测完整显示 `"NES · 60.1 Hz · 123 帧"` 且与游戏画面零交叠。
- **全场景抓图与测试核验**：`RetroBoxA0` 实测通过标准仪器测试 `OK (10 tests)`、横屏 `GameInputInstrumentedTest#landscapeP1`（`-e playback 1`）`OK (1 test)`，以及空库/首页/游戏库/IME 搜索/`sync-hub`/`rename`/详情槽位圆点/竖横屏游玩与暂停菜单截图，并实装验证签名 Release APK（`0.3.1-ui.1`）关于页与 `pair` 弹窗 `FLAG_SECURE` 黑屏防护。

## LAN-D Slint UI 与联机交互审计回归（2026-12-27）

- **回归环境**：macOS `TestingBackend` 无头回归 [`ui_tests.rs`](../crates/retrobox-app/tests/ui/ui_tests.rs)（`netplay_*` 2 项：`netplay-room-host-lobby`、`netplay-room-guest-path-b`、`netplay-hud-paused`、`netplay-hud-desynced`、`netplay-in-match-pause-overlay`）及真实 `fceumm_libretro.dylib` QUIC 双端点闭环 [`lan_netplay.rs`](../crates/retrobox-app/tests/emulator/lan_netplay.rs)（房主全流程 + 客机 Path B 手动/SAS 准入流程，共 8 项非 `100k` 实核测试通过）。
- **重点核验**：主菜单索引 5 与详情页索引 16 键盘/手柄触发正常；`text-edit-active` 置位时 `Esc/Back` 仅清输入焦点不误关房间窗口；`DetailPauseOverlay` 点击「请求全局暂停」(`netplay-sync-pause`) 自动收起本地 Pause 面板交由 `NetplayHudOverlay` 接管焦点；本地暂停浮层打开期间向远端发全中立端口而不单端停机；全部 NIC 过滤、ROM SHA-256、QR 渲染、QUIC 连接/清理与 `.trace` 导出均由 `UiIo::run` 卸载出 UI 线程。

## Android A5 搜索与焦点复测

在 API 35 ARM64 模拟器中，五款本地游戏按名称与最近游玩切换后，检查摘要前缀搜索、进入详情、大小写混合改名、冷启动后小写搜索及收藏交集。测试后恢复原名。修正网格边缘焦点框裁切，横屏验证肩键切页、方向移动、X 详情、Y 收藏和暂停子菜单。按键大小调整后冷启动读回，随后恢复默认值。实体手柄、长列表性能和小屏输入法仍待真机验收。

## Android A5 桌面交互对齐

对照桌面首页、游戏库和详情截图，原安卓列表把管理操作与启动并排，缺少收藏与封面。已迁移到共享卡片和分区导航。API 35 模拟器用五款本地 NES 样本检查竖屏两列、横屏五列、首页缩略条、收藏、详情和手动读档。后续搜索、设置与手柄进展见上节。

## Android A5 同步

API 35 ARM64 模拟器已查看未配对设置与游戏槽位选择框。配对、离线、冲突分支和解绑由隔离仪器测试调用底层服务验证。真实局域网双端表单操作、输入法遮挡与小屏布局仍待实机验收。

## Android A4 存档与恢复

在 API 35 ARM64 模拟器上用真实 NES 游戏推进至不同场景并读回，检查暂停页、槽位和退出结果。通过临时禁止测试目录写入验证失败提示和原地重试。系统返回和手动继续分开处理。小屏、真机锁屏及真实写满待验收。

## Android A3 手机操作（历史记录）

API 35 ARM64 模拟器检查竖屏启动、转横屏、暂停、设置与退出确认。横屏三指事件验证右上与 A/B、单指释放、滑出和取消。Activity 统一采集输入，虚拟按键仅显示状态，避免重复发送。模拟断连和焦点回调通过，实体蓝牙手柄、小屏及异形屏需实测。

## Android A2 离线游戏库

在 API 35 ARM64 竖屏模拟器检查空库、选择取消、无效文件、重复提示、两条记录、最近标记、移除取消和确认。移走源文件并强停后，继续入口仍可启动私有副本。横屏、小屏和手柄导航待验证。

## Android A1 单核窗口（历史记录）

对照 ARM64 模拟器截图修正标题与平台标记交叠、画面只占原始像素大小的问题。按[设备检查流程](../platforms/android/README.md)分别验证缺样本提示、运行画面、暂停和卸载重载。游戏内输入和不同尺寸的真机布局待 A3 验收。

下方 A0 为先前触摸原型记录。

## Android A0 验证窗口

API 35 ARM64 模拟器竖屏检查发现首行标记和计数重叠，已固定首行起点并复核截图。通过[设备脚本](../platforms/android/smoke.py)检查触控、后台返回及退出重开。真机、小屏和横屏布局待复测。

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
