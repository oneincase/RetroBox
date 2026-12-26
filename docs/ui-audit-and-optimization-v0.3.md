# RetroBox UI 审计与整改记录 v0.3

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
