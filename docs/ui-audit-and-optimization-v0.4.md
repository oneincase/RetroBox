# RetroBox UI 审计与整改记录 v0.4

> 继承 [`ui-audit-and-optimization-v0.3.md`](./ui-audit-and-optimization-v0.3.md) 全部有效审计结论，记录 v0.4 局域网联机一级页签改造与单层弹框规则落地。

## 1. 单层弹框硬性审计与整改

- **规则建立**：在 [`AGENTS.md`](../AGENTS.md) 与 [`slint-component-spec-v0.4.md`](./slint-component-spec-v0.4.md) 明确写入「**最多只能一层弹框（禁止多层嵌套弹框，可使用下钻设计）**」。
- **现状整改清单**：
  1. 原桌面端 `NetplayRoomOverlay` 与 Android 端全局联机浮层从“悬浮在首页/库之上全屏模态弹窗”降级清理为：日常建房/找房/扫码全部迁入顶栏第 3 个主导航页签 **`联机`**（模态层数 `0`），仅保留游玩态 Pause 菜单查看当前对局房间时以单层模态呈现（且打开前先收起 Pause，保持严格 `<= 1` 层）。
  2. 从详情抽屉（`DetailPauseOverlay` / `LibraryShell.detail`）点击「局域网联机」不再叠加开启联机弹框，改为关闭抽屉并跳转至 `联机` 页签的 `create` 下钻视图，同时预选中目标游戏。
  3. 从快捷抽屉（`DrawerOverlay`）点击「局域网联机大厅」同样关闭抽屉并导航至 `"netplay"` 页面。

## 2. 跨端发现互通与二维码扫码发现缺陷修复

- **修复 Android ↔ Mac mDNS 房间不可见缺陷**：原 [`crates/retrobox-android/src/netplay_lobby.rs`](../crates/retrobox-android/src/netplay_lobby.rs) 发布 `_retrobox._udp.local.` 时未携带 `v` 与 `free=1` 属性，导致桌面端 `browse()` 全量丢弃 Android 房间；且 Android 主界面未申请 `WifiManager.MulticastLock`，导致真机丢弃局域网 mDNS 组播包。现统一共享 TXT 编码/解析并补齐 `MulticastLock` 生命周期，两端房间互扫恢复正常，并在协议允许的非敏摘要字段中发布房主、游戏名、平台、核心与临时证书指纹以支撑卡片展示与 Path B 一键快速加入（仍强制 6 位 SAS 双向批准，绝不广播 ROM SHA-256、邀请码或 `room_id`）。
- **纯 Rust 离线二维码解码与原生 `Camera2` 扫码**：在不引入任何联网依赖的前提下，于 [`crates/retrobox-netplay/src/qr_decode.rs`](../crates/retrobox-netplay/src/qr_decode.rs)（配合编码模块 [`qr.rs`](../crates/retrobox-netplay/src/qr.rs)）实现支持自适应阈值、透视校正、Format/Version BCH 纠错与 GF(256) Reed-Solomon 纠错的纯 Rust 二维码解码器，并配齐 [`QrScannerActivity.java`](../platforms/android/app/src/main/java/com/retrobox/QrScannerActivity.java)（实时 `Camera2` 取景 + 闪光灯 + 相册选图回退，兼容 `pixelStride != 1` Y 平面紧凑拷贝）。

## 3. Android 与桌面端最新体验/优化对齐

- **画面选项与各向异性过滤对齐**：[`crates/retrobox-android/src/graphics.rs`](../crates/retrobox-android/src/graphics.rs) 对 `ps2`/`psv` 开放 `13` 行 `GfxOverlay` 展示与 `PSP_AF` 各向异性过滤（`1x–16x`）调节，并与 `psp` 一并接入运行期 `set_anisotropic_filtering` 热更新（同时保留所有 28 平台无初始显示滤镜、`3DS` 默认上下双屏及 SDR 色彩 `饱和度/对比度/伽马` 调节）。
- **Wii U 图形包按标题持久化与折叠分组树**：抽取桌面端 [`PackSettings`](../crates/retrobox-emulator/src/wiiu_packs.rs) 与 `build_pack_tree_rows` 至共享 [`wiiu_packs`](../crates/retrobox-emulator/src/wiiu_packs.rs)，Android [`session.rs`](../crates/retrobox-android/src/session.rs) 在装载 `wiiu` 标题前预写入 `<root>/core-saves/wiiu/graphic-pack-options/<title_id>.tsv` 并于后台加载后缓存目录映射；[`android.rs`](../crates/retrobox-android/src/android.rs) 接入 `CoreOptionsOverlay` `wiiu` 模式、`packs` 分类标签（含手柄 L1/R1 轮切与搜索框自动展开）及后台串行落盘；[`callbacks.rs`](../crates/retrobox-emulator/src/libretro/callbacks.rs)/[`env.rs`](../crates/retrobox-emulator/src/libretro/env.rs) 开放通用 `set_warmup_progress_hook`，协同 `set_startup_progress_hook` 将 Wii U 解包与着色器预热进度非阻塞回传至移动端加载状态条。
- **多屏预设、PSV 背触与详情/暂停/设置对齐**：[`session.rs`](../crates/retrobox-android/src/session.rs) 与 [`input.rs`](../crates/retrobox-android/src/input.rs) 将 3DS 切屏对齐至 5 档 `(citra_layout_option, citra_swap_screen)` 预设（含单上屏/单下屏），并对齐 NDS `Top Only` / 3DS 单上屏 / Wii U 仅 TV 模式下的误触屏蔽（`stylus_allowed_for_layout`）；暂停抽屉新增 `Restart`（复用 [`SimThread::restart`](../crates/retrobox-emulator/src/sim_thread.rs)）、Wii U `图形包与核心` 文案、PSV `背部触控 (L2)` 开关；[`MobileDialogs`](../crates/retrobox-android/src/mobile_dialogs.slint)/[`cloud.rs`](../crates/retrobox-android/src/cloud.rs)/[`saves.rs`](../crates/retrobox-android/src/saves.rs) 支持单槽位本地删除；[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint)/[`catalog.rs`](../crates/retrobox-android/src/catalog.rs) 对 `GameRow` 增加 `lan-supported` 门控与 `bios-missing` 一键跳转设置；[`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 增补常规页音量步进/静音、游戏库页二步确认「清理失效条目 / 移除所有封面 / 移除全部游戏」、以及核心/BIOS 页「全部 / 缺失 / 已有」无闪烁筛选；[`android.rs`](../crates/retrobox-android/src/android.rs) 修复 `联机` 页签 `create -> hub` 返回路径受 `query != ""` 抢占问题。

## 4. 真机视觉复检与布局细调（2026-12-29）

- **修复 Slint `Flickable` 子树居中留白与 Android 字体缺字问题**：实拍小米 15 横竖屏联机页签后定位 `Flickable` 内包装容器未绑定 `content-width/content-height` 导致的顶部偏移、竖屏 `create` 子页顶栏冗余高度，以及嵌入字体缺少 `◀`/`▶` 方框缺字；随后在 [`PillButton`](../crates/retrobox-ui/ui/components/pill_button.slint) 增加 `icon` 属性并以矢量 `chevron-left` / `chevron-right` 替换、收紧 [`MobileNetplayPage`](../crates/retrobox-android/src/mobile_netplay.slint) `create` 卡片与单行头并重新打包上机核验，横屏（`2670×1200`）与竖屏（`1200×2670`）界面及 Mac 联机大厅实机视觉通过。

## 5. 游玩遥测、Switch Pro 按键与 Wii U Mod 横屏紧凑审计（2026-12-29）

- **Android 遥测胶囊防遮挡审计**：将 [`telemetry.rs`](../crates/retrobox-android/src/telemetry.rs) + [`MainActivity.samplePerfMetrics`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java#L935-L1040) 的 CPU / GPU / 电池净功耗 / 热警告并入游玩顶栏紧凑胶囊，竖屏自动转为 `40px` 双行并将游戏视口 [`view-y`](../crates/retrobox-android/src/android.rs#L171) 下移至 `top-edge + 90px`，避免竖屏顶部信息重影或裁切；高通/OEM 负号充电电流由 `batteryChargeSign` 依充放电工况自动校准方向，零值平稳回落 `--W`。
- **Wii U 虚拟手柄升级 Switch Pro 布局（`PadLayout::SwitchPro = 7`）**：在 [`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint#L358-L476) 为 `wiiu` 提供左摇杆上置/右摇杆下置的非对称双摇杆布局（`L/ZL/ZR/R` + Nintendo `X/Y/A/B` + `L3/−/+/R3`），解决原 `ConsoleNintendo3D` 单摇杆无法同时控制移动与视角的问题。
- **`WiiuModsOverlay` 横屏矮视口适配**：真机横屏（`2670×1200`，逻辑高度 `< 460px`）实拍发现按 `580px` 桌面比例居中加安全区留白会压扁或裁切列表与底部按钮；于 [`WiiuModsOverlay`](../crates/retrobox-ui/ui/pages/wiiu_mods_overlay.slint#L22-L94) 引入 `short: self.height < 460px` 条件收紧内边距与顶底距，复测小米 15 横屏暂停 →「汉化包与 Mod」（单层 `menu == 8`）后，已挂载摘要、4 处覆盖冲突提示、优先级列表及底部「重新扫描 / 完成」全数清晰居中无截断。

## 6. 主页「最近游玩」无限制与同游戏重复条目缺陷修复（2026-12-30）

- **缺陷定位**：
  1. Android [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 首页轮播原直接循环全量 `root.games`，库内有多少款游戏便平铺多少张卡片（无上限）；桌面端 [`library_presenter.rs`](../crates/retrobox-app/src/library_presenter.rs) 原硬编码上限 `6` 且 [`recent_save_counts`](../crates/retrobox-app/src/view_model.rs) 仅探查前 `8` 项存档。
  2. 两端最近游玩列表均未按「同一游戏」归并，导致多版本/地区/分盘/重复导入副本会在首页同时出现多张卡片。
- **整改措施**：抽离共用领域逻辑 [`retrobox-domain::recent`](../crates/retrobox-domain/src/recent.rs)，两端首页统一限制最多 `20` 项且同一游戏只保留最新一条；Android 端新增 `home-indices` 映射（在 `Initial`/`Added`/`Removed`/`Renamed`/`GamesCleared`/`played` 时实时同步），桌面端补齐 20 项存档徽章统计。
- **批量导入回归** 每次新增都会触发整库标题归一化、排序与模型重建。现由后台按导入批次计算，保留逐行入库反馈，完成或取消时仅回投一次索引结果。回归测试覆盖 2,000 条记录及索引重排，标题测试覆盖同名不同章节。

## 7. PC 键鼠/手柄映射升级与桌面端 UI 缺陷全量审计整改（2026-12-30）

- **单层弹框与叠加蒙版整改**：
  1. **暂停抽屉内联下钻确认（[`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint)）**：原 `pending-action >= 0` 在 400px 暂停抽屉之上再叠一层居中 `470×176` 弹窗与全屏 `Theme.scrim`（双层弹框、双倍压暗），现改为在单层抽屉内部切换为琥珀描边内联确认视图（支持 `Esc/B` 取消与 `Enter/A` 确认），消除嵌套弹窗。
  2. **全应用高层弹框自动遮蔽底层浮层（[`app.slint`](../crates/retrobox-ui/ui/app.slint)）**：新增 `modal-top-*` 可视化裁决链，对 `DetailPauseOverlay`（`occluded`）、`DrawerOverlay`、`GfxOverlay`、`CoreOptionsOverlay`、`WiiuModsOverlay`、`NetplayRoomOverlay`、`pause-input-open`、`picker-index`、`SyncOverlays`、`AboutOverlay`、`ConfirmDialog` 实施自顶向下单层可见性控制，关闭高层后自动恢复底层视图，彻底消除双层蒙版。
- **`ControllerMapper` 与游玩顶栏缺陷修复**：
  1. 修复 [`controller_mapper.slint`](../crates/retrobox-ui/ui/components/controller_mapper.slint) Pro 手柄蓝图右侧四键（北/西/东/南）与 RetroPad/UI 动作位错配问题，按作用域切换原生键标（PS `×/○/□/△`、街机 `LP/MP/HP/LK/MK/HK`、世嘉 `A/B/C/X/Y/Z`、PCE `I–VI`、N64 `Z/C↑↓←→`、Flash `SPC/Z/X/C/A/S/ENT/P`）。
  2. 修复单摇杆 3D 平台（`psp`/`dreamcast`）缺失快捷摇杆条与空列表误显摇杆条问题；为 Flash 新增青色「键盘直连已开启」提示胶囊与「键盘直连：已开/关闭」切换；将体感控制条拆为双行、多手柄顶栏在 `< 620px` 响应式换行、修复键盘聚焦滚动总高。
  3. [`playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint) 在支持键盘回调的核心（如 Flash）顶栏新增一键「键盘直连: 开/关」开关，并修正窄窗标题 `avail-w < 64px` 自动隐去避免与保存退出键及窗口按钮碰撞。
- **页面布局、滚动隔离、IME 与焦点导航缺陷修复**：
  1. [`detail_pause_overlay.slint`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint)：修正联机暂停条 `94px` 子项塞入 `84px` 容器并与底部快捷工具栏重叠问题；详情内联改名增加标题提示与显式「取消」按钮。
  2. [`home_page.slint`](../crates/retrobox-ui/ui/pages/home_page.slint)：改用基于轮播底边 `hero-y` 相对锚定与 `compact-h < 480px` 消除中等高度窗体组件碰撞；将「最近游玩」改为双向绑定 `recent-scroll-x` 并补齐左右浮动翻页箭标。
  3. [`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint)：为分类 3（局域网配对）独立出 `pairing-scroll-y` 防止隐藏面板与其他分类共享 `cat-scroll-y` 冲突；分类 4（核心与 BIOS）右上双胶囊改为动态宽与动态 `title-reserve`；全页 9 处 `TextInput` 及 [`app.slint`](../crates/retrobox-ui/ui/app.slint) 搜索框补齐 `preedit-text == ""` 防止中文输入法占位重叠。
  4. [`confirm_dialog.slint`](../crates/retrobox-ui/ui/components/confirm_dialog.slint) 与 [`exit_confirm_overlay.slint`](../crates/retrobox-ui/ui/pages/exit_confirm_overlay.slint) 升级为正文自适应高度与窄窗限宽弹性按钮。
  5. [`app.slint`](../crates/retrobox-ui/ui/app.slint)：修复收藏页顶行按 `Up` 错落至第 2 号联机页签（应为第 3 号收藏页签）、联机页默认落入无项区与 `create -> hub` 返回路径、`Backspace` 返回别名、以及窄窗顶栏 `zone == 0` 自动跳过隐藏的同步/手柄图标。

## 8. Android 全屏渲染、人体工学虚拟手柄与布局编辑器审计整改（2026-12-30）

- **全屏视口与非对称安全区（[`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) / [`graphics.rs`](../crates/retrobox-android/src/graphics.rs) / [`android.rs`](../crates/retrobox-android/src/android.rs)）**：
  - 将原 `LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES` 与双边对称预留替换为 API 30+ `ALWAYS` + 左右上下独立安全区（`inset-left/right/top/bottom`），避免单侧挖孔造成对称面积浪费；游玩态隐藏双系统栏并动态下发左主控系统手势豁免区；新增 4 档填充模式（`智能满屏` 对 4:3 等比 `100% H`、宽屏 `>=1.48` 全屏叠加并修复 `gb` 历史缩小比例），竖屏保持「上画面 + 36px 控制条 + 下手柄台」零遮挡三段式。
- **28 平台数据驱动虚拟手柄与多指交互（[`pad_spec.rs`](../crates/retrobox-android/src/pad_spec.rs) / [`pad_engine.rs`](../crates/retrobox-android/src/pad_engine.rs) / [`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint)）**：
  - 以 15 模板数据驱动模型取代静态手写定位，默认使用「极简轮廓 + 3s 无操作自动淡出 `45%` + 拇指友好弧位肩键（可切 4 指爪式）」；3D 平台横屏同屏提供左摇杆与十字键；10 指状态机补充 D-Pad 极坐标斜角连续滑移、浮动圆心摇杆、相邻面键弦桥接与锁存肩键；针对零刘海 `2160×1080` 与真机刘海屏共同校准 D-Pad 捕获边界（`0.56 * w`）并收窄桥接中心谷区（`t in [0.35, 0.65]`）避免边界误并键。
- **`Menu 3` 抽屉视口裁切修复与 `Menu 9` 单层所见即所得编辑器（[`android.rs`](../crates/retrobox-android/src/android.rs)）**：
  - `RetroBoxA0` 截图复核发现早期 `Menu 3` 高度固定 `304px` 会截断底部开关及「完成返回」按钮；随即改为横屏随 Pause 抽屉同高右侧边栏（`is-drawer`）、行高收紧至 `33px`（`content-height: 318px`）实现全 8 行一屏无滚动完整展示；「自定义分组布局」切入透明单层画布 `menu == 9`（遵循 `<= 1` 层模态规范），实拍确认组框高亮、拖拽移动与 `+` 实时缩放（`100% -> 105%`）顺畅生效。

## 9. 局域网配对页面监听网卡选择（2026-12-31）

- **桌面端「局域网配对」卡片补充多网卡切换（[`settings_page.slint`](../crates/retrobox-ui/ui/pages/settings_page.slint) / [`app.slint`](../crates/retrobox-ui/ui/app.slint) / [`sync.rs`](../crates/retrobox-app/src/bindings/sync.rs)）**：
  - 在设置第 3 类「本机配对码」卡片下缘增设对称对齐的「监听网卡」选择行（`◀` / 当前网卡与 IPv4 / `▶` / `↻` 刷新），状态概览卡同步收紧为简洁状态提示（扩展与收起态总高更紧凑，不触发窄窗或 `manual-open` 按钮遮挡）；后台线程增量枚举局域网 IPv4（排除 `utun`/`bridge` 等虚拟通道），配对码处于 `waiting` 监听期时对切换与刷新显式提示退订后再换网卡，并与键盘/手柄焦点步进对齐。

## 10. 联机延迟监控、已配对设备在线管理与 Android 端视觉/设置/转场对齐（2026-12-31）

- **联机延迟毫秒数收敛至性能监控 HUD + Android 全局性能开关**：桌面 [`PerfHud`](../crates/retrobox-ui/ui/components/perf_hud.slint)（完整卡片右上区与紧凑单行模式）及 Android 游玩页横/竖屏性能监控胶囊均仅以纯净毫秒数值胶囊（`14 ms`，按 `<40 / 40..89 / >=90 ms` 绿/琥珀/红阶色标识）呈现对局实时往返延迟，不增加多余状态冗余；Android 新增 `perf-enabled` 全局开关与偏好持久化控制整局性能胶囊显隐。
- **Android 游戏库平台筛选排序、半透明标题框、设置对齐与启退加载页面**：
  - [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint) 游戏库平台筛选条与首页「按平台进入」卡片统一消费由 `catalog.rs` 按桌面 `display_name` 字母序排序发布的动态 `platform-chips` / `platform-cards`；
  - [`game_card.slint`](../crates/retrobox-ui/ui/components/game_card.slint) 在移动端（`touch-controls: true`）将封面拉通至卡片全高，使首页轮播非展开卡与游戏库/收藏网格卡的底部标题容器呈现细腻半透明磨砂渐变（`@linear-gradient(180deg, #0810204A 0%, #0A132499 100%)`）；
  - [`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint) 在保留移动端全部视口/触控专属项的基础上补全 `全局性能监控`、`减少动效`、`右摇杆体感倾斜`、`全局画面与着色器（open-gfx)`、第 2 类完整 `配对 / WebDAV / 整库同步 / 密钥轮换 / 解除配对 / 已配对设备在线状态与单设备移除` 卡片；桌面与移动端配对移除均在设置列表内 inline 二次确认，严格遵守单层弹框纪律；
  - [`LaunchExitOverlay`](../crates/retrobox-ui/ui/pages/launch_exit_overlay.slint) 接入移动端紧凑断点并挂入 Android [`StartupWindow`](../crates/retrobox-android/src/android.rs) 顶层，覆盖游戏启动环境校验、压缩包解压进度、Wii U 着色器预热、安全退出写盘与资源释放全周期，同时受 `menu == 0 && dialog-kind == ""` 保护防止遮挡警告或系统弹窗。
