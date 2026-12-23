# RetroBox Slint UI 组件与外壳规格 v0.3

> 本文档对应 v0.5.96–v0.5.97 实施完成的 `crates/retrobox-ui/ui/` 新版无边框圆角与极简双键 UI 体系（与历史早期原型文档独立）。

## 1. 窗口外壳与无菜单栏交互

- `AppWindow`（[`crates/retrobox-ui/ui/app.slint`](../crates/retrobox-ui/ui/app.slint)）：
  - `no-frame: true`、`background: transparent`、`resize-border-width: root.maximized || root.full-screen ? 0px : 6px`
  - 外壳剪裁圆角：`root.maximized || root.full-screen ? 0px : 14px`，桌面建议尺寸 `1280×720`，最小尺寸 `760×480`；游玩页激活时关闭外壳与内容区 `clip`，避免全屏离屏 FBO 层开销
  - 非游玩页顶栏（`64px`）与游玩页隐藏悬停带（`32px` → 悬停 `44px`）均挂载顶栏 `TouchArea` 拖拽手势（超过 `3px` 触发 `begin-window-drag` / `step-window-drag` / `end-window-drag`，保留 `double-clicked => root.maximized` 双击切换最大化）
  - 非游玩页右上角固定极简 **2 键**：**最大化/还原**（`win-maximize` / `win-restore`）与 **退出确认**（`win-close` → `request-app-exit()`），不设置最小化按钮
  - 游玩页顶栏（[`pages/playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint)）右上角在 **最大化/还原** 与 **退出确认** 左侧（`1px` 分隔线隔开）增设当前游戏 **快速保存并退出** 图标按钮（`save-exit`，带悬停文字提示，支持即时存档核心自动保存后退出，不支持核心直接退出）

## 2. 主题令牌与辅助模块

- [`theme.slint`](../crates/retrobox-ui/ui/theme.slint)：`export global Theme` 定义暗色客厅色阶（`bg-canvas` / `bg-surface` / `bg-elevated` / `bg-input` / `accent` / `focus-ring` / 状态色）、字阶与无障碍动效开关 `reduce-motion`（启用后 `anim-fast = 0ms`、`anim-normal = 0ms`）。
- [`state/helpers.slint`](../crates/retrobox-ui/ui/state/helpers.slint)：
  - `UiText.sync-cloud-icon(sync-status)` 映射 5 种云图标（`cloud-idle` / `cloud-ok` / `cloud-sync` / `cloud-warn` / `cloud-err`）
  - `UiText.prompt-cap(style, pad-input, logical)` 按 `auto` / `xbox` / `ps` / `switch` / `keyboard` 输出自适应按键帽标签
- [`components/platform_icon.slint`](../crates/retrobox-ui/ui/components/platform_icon.slint)：覆盖全 26 个支持平台（NES / SNES / MD / PCE / ARCADE / NDS / 3DS / GB / GBA / PS1 / PS2 / PSP / SMS / GG / 2600 / WS / NGP / PC-FX / CD / 32X / SATURN / DC / N64 / GC / FLASH / JAVA）的 24×24 矢量轮廓图标。

## 3. 页面与浮层清单

| 文件 | 组件 | 核心职责 |
|---|---|---|
| `pages/home_page.slint` | `HomePage` | 最近游玩轮播、主操作区、平台分布横向卡片（含桌面 3/4 列适配与空库引导） |
| `pages/library_page.slint` | `LibraryPage` | 平台筛选条 + 3 态排序（名称/最近/平台）+ 搜索栏分层不遮挡共存 + 14 行虚拟网格与缺失 BIOS 角标 |
| `pages/playing_page.slint` | `PlayingPage` | 全屏核心画面、NDS 触控屏、`VirtualPad` 虚拟触控手柄、FPS 浮层、顶部隐藏拖拽与控制带 |
| `pages/detail_pause_overlay.slint` | `DetailPauseOverlay` | 详情页（槽位元数据、删槽位、画面、自定义封面、改名、打开目录、移出库）与暂停页（音量/静音、倍速、截图、核心选项入口、多碟切换） |
| `pages/exit_confirm_overlay.slint` | `ExitConfirmOverlay` | 统一应用退出确认弹窗（空闲、扫描/同步进行中、游戏内保存退出、跳过存档退出及存档失败重试） |
| `pages/core_options_overlay.slint` | `CoreOptionsOverlay` | 动态核心选项列表展示、步进切换、重置默认值与键盘/手柄导航 |
| `pages/about_overlay.slint` | `AboutOverlay` | 版本、多平台覆盖摘要与第三方 Libretro 核心开源归属 |
| `pages/settings_page.slint` | `SettingsPage` | 7 大分类完整设置（常规与音频、库与封面/记忆目录、WebDAV 云同步与备份恢复、局域网配对与密钥安全、全平台 BIOS 巡检与筛选、手柄/触控与键盘改键捕获、画面预设与一键重置） |
| `pages/drawer_overlay.slint` | `DrawerOverlay` | 右侧快捷抽屉（5 项，含扫描、打开单个 ROM、切换语言、设置、关于与许可） |
| `pages/sync_overlays.slint` | `SyncOverlays` | 同步中提示及冲突三选一弹窗（键盘/手柄 `conflict-focus` 选择与确认） |
| `pages/gfx_overlay.slint` | `GfxOverlay` | 按游戏/平台/全局分层的画面滤镜、比例、缩放、超分辨率/锐化/插帧与 3D 渲染分辨率预览（非 PSP 13 行 / PSP 16 行） |
