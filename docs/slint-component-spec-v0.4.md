# RetroBox Slint UI 组件与外壳规格 v0.4

> 继承 [`slint-component-spec-v0.3.md`](./slint-component-spec-v0.3.md) 及其前序版本中的全部有效组件契约、安全区约束、触摸滚动契约（`mouse-drag-pan-enabled: true` + `changed track-*`）与虚拟手柄多布局规格。

## 1. 页面与弹框层级硬性规则（v0.4 新增）

- **最多只能一层弹框（禁止多层嵌套弹框，可使用下钻设计）**：
  1. 应用级核心页面通过顶栏主导航页签切换，直接平铺于主视口，不作为全屏弹框存在。
  2. 复杂工作流（创建房间、选择已入库可联机游戏、单独指定 ROM、扫码/粘贴加入、查看房间与 SAS 审批）采用**页内下钻视图**（`hub -> create / room`）或在**唯一一层模态浮层**内部通过 `kind` / 步骤切换完成，禁止出现「弹框之上再弹框」。
  3. 从详情抽屉（`DetailPauseOverlay` / `LibraryShell.detail`）或快捷抽屉（`DrawerOverlay`）触发「局域网联机 / LAN Netplay」时，先行关闭原抽屉并直接导航至主导航 `联机` 页签，不叠加额外模态浮层；游玩态开启「查看房间」时先关闭暂停菜单（`pause-open = false` / `menu = 0`）再显示单层 `NetplayRoomOverlay`。
  4. 调用系统原生 Activity / FileChooser / QR Scanner（如桌面 `NSOpenPanel`、Android `SAF` / `QrScannerActivity`）属于操作系统托管界面，触发前不额外叠加 Slint 确认弹窗。

## 2. 顶栏导航栏（桌面端与 Android 同步）

- 主导航固定为四项顺序：**`首页 | 游戏库 | 联机 | 收藏`**（`Home | Library | Netplay | Favorites`）：
  - **桌面端** [`app.slint`](../crates/retrobox-ui/ui/app.slint)：`current-page` 为 `"home"` / `"library"` / `"netplay"` / `"favorites"`（外加 `"playing"` 与 `"settings"`），`HeaderPill` 轨道同步扩容至 4 项，`zone == 0` 焦点索引顺序为 `0..=3`（四页签）与 `4..=7`（搜索、云同步、手柄、设置）。
  - **Android 端** [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint)：顶部居中分段胶囊扩容至 4 项（`tab == 0` 首页、`tab == 1` 游戏库、`tab == 2` 联机、`tab == 3` 收藏），移除顶栏右侧冗余的独立 `LAN` 按钮以保证横竖屏与胶囊条间距充裕；游戏收藏过滤条件统一绑定至 `tab == 3`。

## 3. 局域网联机一级页面与页内下钻（`NetplayPage` / `MobileNetplayPage`）

- 桌面端 [`NetplayPage`](../crates/retrobox-ui/ui/pages/netplay_page.slint) 与 Android 端 [`MobileNetplayPage`](../crates/retrobox-android/src/mobile_netplay.slint) 对齐三态页内下钻结构（`subview`: `"hub"` / `"create"` / `"room"`，无嵌套弹框）：
  1. **`hub`（大厅与快速加入）**：
     - 切换至 `联机` 页签立即自动触发后台 mDNS `_retrobox._udp.local.` 扫描，并在停留期间每 6 秒自动增量刷新房间列表（离开页签即停止周期触发）。
     - 房间卡片 `NetplayRoomCard` 展示房主昵称、游戏名、平台徽章、核心名称与直连端点（`IP:端口`）及证书短指纹；点击**「快速加入」**即自动填入端点与发布指纹，经 QUIC TLS 1.3 + Path B 6 位 SAS 双向确认加入房间并下钻至 `room` 视图。
     - 同屏提供「邀请码加入（`rbnp1:` + 剪贴板粘贴）」与「地址直连（Path B）」切换；Android 端额外提供**「扫码便捷加入」**按钮直启原生 `Camera2` / 相册二维码扫描器，识别后自动填入并发起入房。
  2. **`create`（创建房间下钻页）**：
     - 顶部提供 `← 返回大厅` 导航与昵称、延迟 `D=0..6`、网卡选择、「附近可见（默认随私网网卡开启）」与**「创建房间」**操作。
     - 下方自动展示从当前游戏库筛选出的**「推荐可联机游戏」**（`NetplayRecommendGame`，实时同步 `lan-supported` 条目，优先按近期游玩/平台排序），并紧邻提供**「单独指定 ROM…」**入口调用文件选择器导入单卡带，选中任意条目立即后台校验 SHA-256 与运行档案并更新顶部摘要。
  3. **`room`（在房大厅下钻页）**：
     - 房主与客机复用现有完整配对、QR 二维码、10 分钟有效期倒计时、Path B 待审 6 位 SAS 置顶横幅、客机库自动匹配/缺失 ROM 补选、`1P/2P` 席位、测输入/换座/RTT 测速/准备与开始联机对战功能（移动端竖屏 `room` 席位卡片区增高至 `436px` 以兼容多席位按钮不裁切）。
- **跨端 `Flickable` 顶边对齐与矢量切网卡箭头约束**：
  - 移动端/桌面端 `NetplayPage`、`MobileNetplayPage` 的可滚动面板内层包装节点须显式绑定 `x: 0px; y: 0px; width: <scroll>.content-width; height: <scroll>.content-height;`（避免 Slint `Flickable` 默认居中造成顶部大段空白）；移动端 `two-row-hdr` 仅在 `!root.wide && root.eff-view == "hub"` 时启用 `80px` 双行头，其余子视图保持 `40px` 紧凑单行头。
  - [`PillButton`](../crates/retrobox-ui/ui/components/pill_button.slint) 新增可选 `icon` 属性；联机建房页网卡左右切换钮统一使用 `"chevron-left"` / `"chevron-right"` 矢量路径图标替代易在移动精简字库缺失的 `◀` / `▶`。

## 4. Android 对齐细节与单层交互补充

- **`GameRow` 与详情抽屉**：[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 中的 `GameRow` 与桌面端对齐新增 `lan-supported` 与 `bios-missing`：`局域网联机建房` 入口仅在 `lan-supported` 为真时展示；若所属平台缺失必需 BIOS，详情抽屉显示警告胶囊并一键关闭抽屉跳转 `MobileSettings` `section = 3`（保持零多层弹窗）。
- **核心选项与画面设置复用**：[`CoreOptionsOverlay`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint) 在 Android 端绑定 `wiiu: root.active-platform == "wiiu"` 与 `cemu_zgp_*` 折叠树；[`GfxOverlay`](../crates/retrobox-ui/ui/pages/gfx_overlay.slint) 对 `ps2`/`psv` 自动识别 13 行（含 `各向异性过滤` + 3 项色彩调节）渲染 `1` 项平台附加参数。
- **暂停抽屉与移动端设置扩充**：[`android.rs`](../crates/retrobox-android/src/android.rs) 暂停抽屉新增单机 `重新开始`、Wii U `图形包与核心` 标题与 PSV `背部触控 (L2)` 开关；[`MobileDialogs`](../crates/retrobox-android/src/mobile_dialogs.slint) 的单层 `slots` 弹窗支持删除选中本地手动/自动槽位；[`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 常规区新增音量/静音调节、游戏库区新增二步确认「清理失效 / 清空封面 / 清空游戏」（无需二次弹窗）、BIOS 区新增「全部 / 缺失 / 已有」筛选行与 `BiosRow.platform-id` 精确匹配。

## 5. Android 遥测胶囊、Wii U Switch Pro 按键与紧凑 Mod 浮层（2026-12-29 增补）

- **顶栏紧凑性能监控胶囊（[`android.rs`](../crates/retrobox-android/src/android.rs#L718-L798)）**：
  - 主指标区沿用与桌面端一致的直出核心帧率口径（`perf-fps` 与 `94%/76%` 健康色调 `perf-tone`）、`perf-platform`、`perf-res` 与 `fast-forward` 倍速徽标。
  - 追加 Android 系统遥测三段（`perf-cpu` 含热态 `perf-thermal-warn` >= `Moderate` 变红并追加 `·热`、`perf-gpu` 负载百分比或 GPU 热敏温度°C、`perf-power` 电池功耗 `W` 及 `perf-power-charging` 充电蓝色标识）。
  - 横屏保持 `24px` 单行居中；竖屏含遥测文本时切换 `40px` 双行胶囊（主行帧率/平台/分辨率，副行 `CPU · GPU · 功耗`），并将画面区起点 [`view-y`](../crates/retrobox-android/src/android.rs#L171) 自动让位至 `top-edge + 90px` 防止遮挡游戏内容。
- **Wii U Switch Pro 虚拟手柄（[`NesVirtualPad`](../crates/retrobox-ui/ui/components/virtual_pad.slint#L358-L476) `Layout 7`）**：
  - 对应 `PadLayout::SwitchPro = 7`（[`platforms.rs`](../crates/retrobox-android/src/platforms.rs#L23-L25)），面向 `wiiu` 默认启用：顶部四角 `L / ZL / ZR / R`，左区非对称左上 `L-Stick` + 左下十字键，右区右上任天堂 `X / Y / A / B` + 右下 `R-Stick`，底部 `L3 / − / + / R3` 功能栏，`use-switch` 自动切换 Nintendo 键标并保留 `切屏·电视 / GamePad` 入口。
- **单层 [`WiiuModsOverlay`](../crates/retrobox-ui/ui/pages/wiiu_mods_overlay.slint#L7-L94)（Android `menu == 8`）**：
  - 详情抽屉与游玩暂停抽屉触发 `open-wiiu-mods` 时均先收起原抽屉（`detail-index = -1` / `menu = 0 -> 8`），严格遵守最多一层弹框原则；Android 隐藏桌面本地文件选择器（`show-external-pickers: false`），专注启用/禁用、优先级上移/下移、覆盖冲突摘要与重新扫描。
  - 新增 `short: self.height < 460px` 横屏矮视口布局（忽略顶部安全区额外留白并收紧表头至 `52px`、缩减列表行与间距），保证小米 15（`2670×1200`）横屏下摘要条、Mod 列表项与底部「重新扫描 / 完成」全量完整显示无裁切。

## 6. 主页「最近游玩」上限 20 与同游戏去重契约（2026-12-30 增补）

- **跨端统一上限与去重策略（[`recent.rs`](../crates/retrobox-domain/src/recent.rs)）**：桌面 [`HomePage`](../crates/retrobox-ui/ui/pages/home_page.slint)（`recent-games` 由 [`library_presenter.rs`](../crates/retrobox-app/src/library_presenter.rs) 调用 `home_recent_entries(HOME_RECENT_LIMIT)` 生成）与 Android [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 首页轮播均严格限制最多显示 **`20`** 项（`HOME_RECENT_LIMIT = 20`），且同一平台下同一游戏（经 `canonical_game_title` 归一化版本/地区/分盘后缀）仅保留游玩时间戳最新的一条记录，完整副本仍保留于「游戏库」与「收藏」视图。
- **Android 零拷贝索引映射（[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) `home-indices`）**：`LibraryShell` 首页改为按 `home-indices: [int]` 下标遍历并映射至 `root.games[src-idx]`，在保持封面/收藏/改名实时联动的前提下避免复制整行结构或图像缓冲，所有首页启动、详情与手柄导航操作统一换算回原 `root.games` 下标。
- **批量导入** 逐条追加游戏行。后台 [HomeIndex](../crates/retrobox-android/src/home_index.rs) 在本次导入结束或取消时合并计算，UI 按差异更新首页索引、平台计数及最多 36 条联机推荐。标题仅移除已知的地区、语言、版本、分盘与副本编号后缀，保留 `(Part I)`、`(Part II)` 等章节。

## 7. 桌面端单层弹框遮蔽、Flash 键盘直连与组件健壮性增补（2026-12-30 增补）

- **单层弹框可视化遮蔽契约（[`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint)）**：
  - `AppWindow` 按事件优先级定义 `modal-top-*` 布尔链，确保任意时刻至多渲染 1 层模态浮层与 1 层 `Theme.scrim`（高层激活时仅视觉隐藏底层并保留其打开状态，关闭高层即自动复现）。
  - `DetailPauseOverlay` 的 `pending-action >= 0` 二次确认以内联下钻视图直接替代暂停列表渲染于 400px 抽屉内部，不再叠加全屏居中二次弹窗；联机对局控制条按 `has-plat-quick` 动态预留 `286px / 248px` 底距杜绝与快捷栏重叠。
- **Flash 默认键盘直连与全键路由契约（[`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) / [`controller_mapper.slint`](../crates/retrobox-ui/ui/components/controller_mapper.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - `app.slint` `game-key()` 扩展规范化 `Shift/Control/Alt/CapsLock/Delete/Insert/Home/End/PageUp/PageDown/F1–F12` 供 `keyboard-input` 透传至支持键盘回调的核心（Flash 默认 `keyboard-passthrough: true`，直连态跳过 `F7/F8` 体感热键劫持）。
  - `PlayingPage` 在 `scope-supports-kb-callback == true` 时在顶部控制带展示实时「键盘直连: 开/关」胶囊，并在窄窗 `avail-w < 64px` 时自动隐藏居中标题；`ControllerMapper` 键盘视图同步展示直连态提示横幅、按平台原生语义渲染按键徽标、修复菱形四键方位与单摇杆 3D 摇杆栏展示，多手柄头部在 `stage-w < 620px` 自动切换双行布局。
- **首页/设置页/通用弹窗健壮性契约**：
  - [`HomePage`](../crates/retrobox-ui/ui/pages/home_page.slint) 英雄区基于 `carousel-y + carousel-h` 相对锚定并补齐 `recent-scroll-x` 与左右滚动箭标；[`SettingsPage`](../crates/retrobox-ui/ui/pages/settings_page.slint) 分类 3 独占 `pairing-scroll-y`，分类 4 右上双胶囊采用动态 `preferred-width` + `title-reserve`，全部文本输入占位符统一增加 `preedit-text == ""` 守卫；[`ConfirmDialog`](../crates/retrobox-ui/ui/components/confirm_dialog.slint) 与 [`ExitConfirmOverlay`](../crates/retrobox-ui/ui/pages/exit_confirm_overlay.slint) 按正文 `preferred-height` 自适应卡片高度并限宽。

## 8. Android 数据驱动 `MobilePadControl` 与单层分组布局编辑器（2026-12-30 增补）

- **数据驱动虚拟手柄组件（[`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) `MobilePadControl` / `NesVirtualPad`）**：
  - 保留桌面端 `VirtualPad` 不变；Android 运行态由 [`events.rs::sync_pad_layout`](../crates/retrobox-android/src/events.rs) / `sync_pad_visuals` 通过 [`pad_spec::solve_layout`](../crates/retrobox-android/src/pad_spec.rs) 计算并增量刷新 `pad-controls: [MobilePadControl]` 模型（支持十字键 `CrossDpad`、圆形/浮动摇杆环 `JoystickRing`/`OctagonStick`、圆钮 `Circle`、胶囊肩键/功能键 `Pill`、腰果面键 `KidneyBean`、手机九宫/软键 `PhoneKey` 几何类型），叠加 `pad-theme`（高透/极简轮廓/实心）、`pad-idle-faded`（3 秒静止平滑动画降为 `45%` 不透明度）与编辑选中高亮框（`editor-mode && c.group == editor-group`）。
- **单层安全区画布与快调/编辑器契约（[`android.rs`](../crates/retrobox-android/src/android.rs) / [`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint)）**：
  - `StartupWindow` 提供 `inset-left/right/top/bottom` 四边独立安全区与横屏 `fullscreen-overlay` / `avoid-cutout`（紧凑右下/右上悬浮态 + `<= 4%` HUD 条），竖屏锁定上部画面 + `36px` 中间状态切换带（`view-y + view-h` 与 `portrait-pad-top-val` 间）+ 底部操控区；`MobileSettings` 常规页增补满屏策略、外观皮肤、肩键姿势、摇杆模式、连滑桥接、震动分级、自动隐触与 3s 淡出控制行。
  - `menu == 3`（虚拟按键调整）复用右侧边栏抽屉契约（横屏全高 `318px` 内容区零裁剪，竖屏最高 `432px`）；点击「自定义分组布局」切换 `menu = 9`（同步关闭 `menu = 3` 保持严格单层），仅在顶部放置浮动分组选择器（`◀ 组名 ▶` / `−/+` 缩放 / 显隐 / 组透明 / 皮肤 / 重置 / 保存并继续），全屏画布 `drag-layer` 支持点击选组与实时拖拽偏移动画。

## 9. 桌面端局域网配对多网卡切换控件（2026-12-31 增补）

- **`SettingsPage` 第 3 类配对卡片扩充（[`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：
  - 新增 `pairing-interfaces: [string]`、`pairing-iface-index: int` 及 `cycle-pairing-iface(int)` / `refresh-pairing-interfaces()`；状态卡收紧至 `96px / 108px`，「本机配对码」卡片（`158px`）底部内嵌「监听网卡」居中控制带（网格图标 + 标签 + 左右箭头 + 刷新钮）。
  - `detail-focus-count()` 在 `settings-category == 3` 增至 `5`（收起态末尾索引 `4`）/ `8`（展开态末尾索引 `7`），进入分类 3 时自动触发后台网卡刷新，且在 `settings-stepper` 与底栏提示中纳入网卡步进（`← / → 切换网卡`）的同时兼容既往 `0..=6` 索引契约。

## 10. 性能监控延迟、已配对设备列表、半透明卡片与移动端转场对齐（2026-12-31 增补）

- **`PerfHud` 与 Android 游玩期 HUD（[`perf_hud.slint`](../crates/retrobox-ui/ui/components/perf_hud.slint) / [`android.rs`](../crates/retrobox-android/src/android.rs)）**：
  - 新增 `perf-netplay-rtt-ms: int`（默认 `-1`）；`>= 0` 时分别在桌面完整头栏与紧凑行及 Android 横/竖屏 HUD 胶囊仅输出 `"{n} ms"` 延迟标签，受 `perf-enabled`（桌面/Android 持久化设置）统一控制。
- **已配对设备契约（[`models.slint`](../crates/retrobox-ui/ui/models.slint) `PairedDeviceItem` / [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint)）**：
  - 导出 `paired-devices: [PairedDeviceItem]`、`selected-paired-device-id: string`、`paired-devices-probing: bool` 与 `refresh-paired-devices()` / `remove-paired-device(string)`；两套设置 UI 在行内采用选中高亮框与二次确认按钮触发单设备撤销与密钥轮换，避免多层弹框。
- **`GameCard`、`LibraryShell` 与 `LaunchExitOverlay` 跨端对齐（[`game_card.slint`](../crates/retrobox-ui/ui/components/game_card.slint) / [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint) / [`launch_exit_overlay.slint`](../crates/retrobox-ui/ui/pages/launch_exit_overlay.slint)）**：
  - `GameCard` 在 `touch-controls == true` 模式下使艺术区域铺满全卡并使用半透明渐变底部标题区；
  - `LibraryShell` 绑定动态 `platform-chips: [PlatformStat]` 与 PC 同序排列并采用居中胶囊带；
  - `LaunchExitOverlay` 新增 `compact: root.height < 520px || root.width < 420px` 紧凑比例并在 `StartupWindow` 受 `menu == 0 && dialog-kind == ""` 保护驱动启/预热/退出转场，配合 `MobileSettings` 第 0/2 类对齐选项及 `open-gfx(-2)` 全局入口保持单一弹窗层次。
