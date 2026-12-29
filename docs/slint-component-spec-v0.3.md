# RetroBox Slint UI 组件与外壳规格 v0.3

## 桌面游戏库与封面批量移除

「游戏库清理维护」下方依次显示「移除所有游戏」「移除所有封面」。两行使用独立确认对话框，默认取消。手柄焦点索引分别为 5 和 6，已添加目录从 7 开始。鼠标和手柄走相同确认流程。扫描期间提示等待。

## LAN-E9 桌面联机验收窗口

仅在联机验收命令启用 `--render` 时创建 [LanPreview](../crates/retrobox-app/src/lan_accept/presentation.rs)。房主和客机窗口标题区分角色，480 × 450 逻辑像素，等比像素化显示。后台准备 RGBA 像素并合并待显示帧，事件循环更新图片和序号，渲染完成时非阻塞回传序号与时间。

## Android 横/竖屏锁定 180° 同向自动反转（2026-12-29）

- [`AndroidManifest.xml`](../platforms/android/app/src/main/AndroidManifest.xml)、[`OrientationLockHelper.java`](../platforms/android/app/src/main/java/com/retrobox/OrientationLockHelper.java) 与 [`MainActivity.java`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java)：锁定横屏切换至 `SCREEN_ORIENTATION_SENSOR_LANDSCAPE`（Manifest 默认 `"sensorLandscape"`），锁定竖屏由 `OrientationEventListener`（`±35°` 锥角 / `180 ms` 去抖 / `350 ms` 冷却）驱动 `SCREEN_ORIENTATION_PORTRAIT` ↔ `SCREEN_ORIENTATION_REVERSE_PORTRAIT`（无传感器回退 `SENSOR_PORTRAIT`），配合 `DisplayManager.DisplayListener` 在 180° 翻转后清理在途触摸并 `requestApplyInsets()` 刷新挖孔/导航栏 `safe-area-insets`。
- [`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 将第 0 项「屏幕方向锁定 / Orientation Lock」描述更新为「锁定横或竖屏，反转手机时自动翻转」/「Keep H/V lock; flip 180° on turn」（控制窄屏单行完整可见）。

## Android 阶段 3 高负载 3D 布局、响应式联机浮层与 21 核心 UI（2026-12-28）

- **[`NesVirtualPad`](../crates/retrobox-ui/ui/components/virtual_pad.slint) `Layout 6`（`ConsoleNintendo3D`：`gc` / `3ds`）**：新增 `pad-layout == 6` 与 `gc-z-label` 属性，顶部五键肩条排布 `L` / `Z`（GameCube，或 `ZL` 3DS）/ `摇杆↔十字` 切换 / `ZR` / `R`，搭配 Switch 语义菱形动作键（`use-switch`）；3DS 复用游玩顶栏 `cycle-screen-mode()` 切屏与 `map_viewport_pointer` 多点触控笔穿透。
- **共享联机浮层响应式窄屏适配（[`NetplayRoomOverlay`](../crates/retrobox-ui/ui/pages/netplay_room_overlay.slint)、[`NetplayHudOverlay`](../crates/retrobox-ui/ui/pages/netplay_hud_overlay.slint)）**：新增 `top-inset`、`bottom-inset`、`side-inset` 安全区属性并全容器启用 `mouse-drag-pan-enabled: true`；`NetplayRoomOverlay` 新增 `room-card.narrow: self.width < 660px`（`content-height: 910px`，窄屏顶栏切换两行防止角色与关闭钮溢边），在移动端竖屏/窄屏下自动将左栏（房主/客机设置）与右栏（附近房间/玩家席位）纵向叠放，同时保持桌面端 `>= 660px` 双栏像素布局不变；补齐 `inv-input.preedit-text == ""` 防 IME preedit 重叠，并令 `active` 状态卡高度随 `max(112px, status-box.preferred-height + 20px)` 自适应折行后的「返回重填」按钮（同步补齐 [`CoreOptionsOverlay`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint) `filter-input.preedit-text == ""`）。
- **[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint)、[`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint)、[`MobileDialogs`](../crates/retrobox-android/src/mobile_dialogs.slint)、[`MainActivity`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 与 [`StartupWindow`](../crates/retrobox-android/src/android.rs)**：库过滤栏与引导页更新至 `21` ARM64 核心 / `23` 平台（补全 `DC`/`GC`/`3DS` 芯片与 `Flycast`/`Dolphin`/`Citra` 说明，补齐 `MobileSettings` `Cores 21/21` 与无截断 `23 平台 · 21 核心` 关于副标题，及 `MobileDialogs` `23 平台` 描述）；顶栏 `header-right-w` 动态绑定 `right-tools.width` 容纳入库后的 `LAN` 按钮，详情抽屉增加「LAN Netplay」建房入口；[`StartupWindow`](../crates/retrobox-android/src/android.rs) 挂载 `NetplayRoomOverlay`、`NetplayHudOverlay` 与联机暂停控制栏（与单机运行互斥）；[`MainActivity.dispatchKeyEvent`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 与 [`events.rs`](../crates/retrobox-android/src/events.rs) 新增 `nativeTextKey` 透传硬件/ADB `KeyEvent` 文本与编辑键到 Slint `TextInput`。

## Android 顶部居中单行性能监控栏（2026-12-28）

- **单行 PC `PerfHud` 风格玻璃态胶囊**：[`StartupWindow`](../crates/retrobox-android/src/android.rs) 移除旧版左上角静态 Hz/`帧` 截断气泡，新增 `perf-tone`/`perf-fps`/`perf-platform`/`perf-res` 专属属性并在 `menu == 0` 顶部居中渲染 `24px` 高度单行胶囊（背景线性渐变 `#070E1CD8 → #0F1D32C8`、`#FFFFFF26` 描边、`14px` 投影；`6px` 健康圆点 `#34D399`/`#FBBF24`/`#FB7185` + `10.5px` 实时 `FPS` + `10px` 平台徽章 + 实时渲染分辨率 + 倍速后缀）。横屏位于 `top-edge + 4px` 且钳位避让右上按钮群；竖屏置于右上控制带下方 `top-edge + 46px`（同步将竖屏 `view-y` 调至 `top-edge + 74px`）保证严密水平居中且不与 NDS「切屏」/「↻」/「暂停」碰撞；由 [`session.rs`](../crates/retrobox-android/src/session.rs) 与 [`platforms.rs`](../crates/retrobox-android/src/platforms.rs) `format_perf_pill` 每秒推送而不打扰库弹窗 `status`。

## Android 桌面视觉对齐、沉浸状态栏与共享 CoreOptionsOverlay（2026-12-28）

- **全应用沉浸态与安全区**：[`MainActivity`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 隐藏系统 `statusBars()` 并启用 `SHORT_EDGES`；[`StartupWindow`](../crates/retrobox-android/src/android.rs) 将 `top-edge` 设为横屏 `max(14px, safe-area-insets.top)`、竖屏 `max(18px, safe-area-insets.top)`，既保留异形挖孔保护又彻底移除顶部状态栏遮挡；[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 顶栏三页签居中胶囊在 `header-left-w`/`header-right-w` 之间钳位永不挤压右侧工具簇。
- **首页/库/详情/设置桌面 parity 改造**：[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 采用渐变封面虚化大底图、固定视口不可上下滚动的三段式首页（仅「最近游玩」轮播与带真实计数的 `PlatformStat` 平台卡可横向滑动，按 `compact-h` 自适应横竖屏比例）、40px 单条平台胶囊 + 排序药丸、`< 手动槽位 0N >` 矢量箭头步进详情抽屉；[`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 对齐 `SettingsPage` 双栏（白底+青色高亮条，`"gear"` 图标）与自适应防撞 `核心 14/14` / `BIOS 已接入` 顶部徽章。
- **游玩 Pause/Exit、共享 `CoreOptionsOverlay` 与 `GameCard` 触摸字幕修复**：`menu == 1` 改为桌面风格右抽屉并精缩行高确保横屏完整可见，`menu == 5` 直连桌面 [`CoreOptionsOverlay`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint)（已启 `mouse-drag-pan-enabled: true`）；[`GameCard`](../crates/retrobox-ui/ui/components/game_card.slint) 在 `touch-controls` 模式下将 `★` 与 `•••` 按钮收拢到封面左上角，底栏 `40px`/`46px` 专用于 `11.5px`/`12px` 左起顶部对齐双行完整书名展示（保持 PC 桌面非触控卡片行为不变）。

## Android 触摸滚动、锁定横竖屏、17 平台筛选栏、矢量按键与强制退出（2026-12-28）

- **全站触摸滑动契约（`mouse-drag-pan-enabled: true` + `changed track-*`）**：因桌面端/Android 触摸桥统一派发左键按压指针事件，Material `ListView`/`ScrollView` 默认 `mouse-drag-pan-enabled: false` 与单向绑定 `content-x`/`content-y` 会导致真机触摸滑不动；现将 [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint) 游戏网格从 `ListView` 替换为显式开启 `mouse-drag-pan-enabled: true` 的 `Flickable`，为 [`mobile_settings.slint`](../crates/retrobox-android/src/mobile_settings.slint)、[`mobile_dialogs.slint`](../crates/retrobox-android/src/mobile_dialogs.slint) 与 [`android.rs`](../crates/retrobox-android/src/android.rs) 所有可滚容器开启 `mouse-drag-pan-enabled: true`，并改用 `changed track-*` 回调驱动跳转位置；同步在 `tab != 0` 顶部植入对齐桌面 `LibraryPage` 的 17 平台可横向滚动筛选胶囊条。
- **锁定方向切换、实时扫描胶囊与强制退出**：[`Icon`](../crates/retrobox-ui/ui/components/icon.slint) 新增 `"rotate"` 矢量图标并挂接至主界面与游玩态右上角（调用 `toggle-landscape()` / `MainActivity.setLandscapeLocked`，不受重力感应切屏）；[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 解禁扫描期设置/搜索/切屏并底部悬浮显示当前扫描文件名与红色「取消」按钮；[`StartupWindow`](../crates/retrobox-android/src/android.rs) `menu == 2` 增加红色「强制退出（不保存）」（`save-action(4, 0)`）。
- **[`NesVirtualPad`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 矢量图标改造**：将十字方向键、`△□○×` 与 N64 C-Pad 方向统一改用纯 Slint `Path` 绘制，彻底消除 HyperOS 等定制 ROM 系统字体缺字导致的菱形/方框错乱。

## Android 阶段 1 UI（批量扫描·BIOS·云预检·暂停快控·核心选项，2026-12-28）

- **[`StartupWindow`](../crates/retrobox-android/src/android.rs) 暂停页扩容（`menu == 1`）、核心选项模态面板（`menu == 5`）与系统字体适配**：暂停菜单扩展 `核心选项`、`倍速 · 1×/2×/4×`、`音量 − / 静音 / +`、`屏幕截图`、`设为封面` 与条件显示的 `切换光盘 · 第 X/Y 张`（保持前 3 项位置兼容仪器测试 `menuState == 14` 断言），所有磁盘/PNG/MediaStore/封面写入均派发后台工作线程；`menu == 5` 展示 `CoreOptionItem`（全部/画面/音频/输入/系统筛选胶囊、`TextInput` 实时搜索、左右步进与恢复默认），并将 `shell` 及游玩浮层包裹进同一 `FocusScope` 确保软键盘焦点下的 `Key.Back` 返回流畅；新增 `ui-font` 属性并在启动时按系统字库绑定 `default-font-family`（小米澎湃 OS 选 `MiSans VF`、通用 Android 选 `Noto Sans CJK SC`）解决 `fontique` 回退到繁体字库产生的简体方块问题。
- **[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint)、[`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 与 [`MobileDialogs`](../crates/retrobox-android/src/mobile_dialogs.slint)**：顶栏目录图标与空库欢迎卡接入 `导入游戏` / `扫描目录` / `云同步` 三连操作及 `"import-mode"` / `"bios-mode"` 选择弹窗；设置第 0 页加入 `自动补全封面` 开关与 `立即补全`/`选目录`/`选文件` 入口，第 2 页首行加入实时状态汇总的 `导入 / 扫描系统 BIOS 与固件`；`sync-hub` 增加 `sync_state == 3`（轮换待续传）与 `整库同步存档`，并补充 `"prelaunch-conflict"`（含「跳过同步，仅本地启动」）。

## Android 经典扩容控制布局（PS1 DualShock·NDS 切屏/触控）与 14 核心界面（2026-12-28）

- **[`NesVirtualPad`](../crates/retrobox-ui/ui/components/virtual_pad.slint) `Layout 5`（ConsolePS1）与 `melonDS` 多点触控笔**：新增 `pad-layout == 5`（PS1：`L1` / `L2` / `摇杆↔十字` 切换 / `R2` / `R1` 顶部五键肩条 + PlayStation `△□○×` 菱形动作键），[`input.rs`](../crates/retrobox-android/src/input.rs) 按 `analog-mode` 同步切换端口 0 设备类型（DualShock `261` ↔ 标准手柄 `1`），[`events.rs`](../crates/retrobox-android/src/events.rs) 放行 `BUTTON_L2`/`BUTTON_R2` (`4096`/`8192`)；为 NDS（`melonDS`）在 [`android.rs`](../crates/retrobox-android/src/android.rs) 游玩顶栏增设 `切屏·上下/主屏/副屏/左右/大副` 轮换胶囊（调用 `cycle-screen-mode()` 切换 5 档核心选项）并在 `touch-screen` 启用时将游戏视口区域的多点触控独立路由为 `stylus_finger`，通过 `map_viewport_pointer` 线性映射至 `-32767..=32767` Libretro `RETRO_DEVICE_POINTER`（与虚拟按键并发不互相打断）。
- **[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 与 [`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint)**：首页「按平台进入」筛选胶囊扩展覆盖全部 16 平台（`NES`、`GB/C`、`GBA`、`SNES`、`MD`、`SMS`、`GG`、`PCE`、`2600`、`WS`、`NGP`、`ARCADE`、`N64`、`PS1`、`NDS`、`PSP`），精修空库欢迎卡副标题消除汉字中间断行；设置页「核心与 BIOS」完整展示 **14 款 ARM64 核心**及洁净开源 `freebios` / `PPSSPP` 资产状态并精简行描述消除省略号截断。

## 街机依赖匹配（2026-12-28）

大厅提示通过游戏归档启动，父集和 BIOS 与归档同目录，CHD 放在游戏集同名子目录。客机自动匹配时跳过依赖摘要不符的同名候选，仍可手选重试。探测错误展示驱动声明的依赖名称。若核心明确报出缺少的归档成员，保留最多六个不含路径的文件名。Slint 只处理状态和提示，磁盘读取、复制、摘要计算和核心预检均在后台执行。

## 街机联机核心切换（2026-12-28）

房主选中未收录的街机归档后，游戏卡显示实际核心和“实验性”。建房前可在选 ROM 按钮下切换 FBNeo 或 MAME。检测期间显示“检测中…”，失败保留原核心并提示原因。客机按房主要求自动匹配，不能独立切换。加载核心、读取文件、计算摘要及临时格式转换都在后台执行。

## Neo Geo 和 MAME 房间（2026-12-28）

街机详情统一进入游戏集检查。房间按游戏集显示 FBNeo · CPS1 / CPS2、FBNeo · Neo Geo 或 MAME 2003-Plus，客机缺游戏时显示所需核心和游戏集名。Neo Geo 检查游戏同目录的 neogeo.zip 或 neogeo.7z，缺少或不匹配时提示重选。所有文件检查、格式转换和摘要计算均在后台进行。

## Android 3D 多布局虚拟控制与 9 核心界面扩展（2026-12-28）

- **[`NesVirtualPad`](../crates/retrobox-ui/ui/components/virtual_pad.slint) `Layout 3 / Layout 4` 与模拟摇杆**：新增 `pad-layout == 3`（PSP：`L` / `摇杆↔十字` 切换 / `R` + 圆形摇杆底座与平滑跟随滑块 + `△□×○` 菱形动作键）与 `pad-layout == 4`（N64：`L` / `Z` / `摇杆↔十字` / `R` + 可切换左摇杆与十字键 + 右侧金色 `C-Pad` 上下左右 + `B/A` + 居中 `START`），由 [`input.rs`](../crates/retrobox-android/src/input.rs) 统一映射触摸坐标、`MainActivity` `AXIS_Z`/`AXIS_RZ` 右摇杆与 [`session.rs`](../crates/retrobox-android/src/session.rs) 完整双摇杆轴量透传，保持 `pad-layout == 0` 既有回归坐标与 R1 暂停兼容。
- **[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 与 [`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint)**：首页「按平台进入」筛选胶囊扩展 `N64`、`PSP`；空库引导更新 9 核心（含 `.z64/.n64/.v64/.iso/.cso/.pbp`）；设置页「核心与 BIOS」完整列明 **9 款 ARM64 核心**（新增 `N64 · Mupen64Plus-Next` GLES 3 / ParaLLEl-RDP 与 `PSP · PPSSPP` GLES / Vulkan）及开放随包资源说明。

## 桌面街机联机（2026-12-28）

街机详情提供 CPS1 / CPS2 游戏集检查。房主可以从库中选择或手选 ZIP / 7z，超出支持范围时列出允许的游戏集名。客机获准后按平台及归档摘要匹配，缺文件时显示 FBNeo 和所需游戏集名。在两端使用相同文件，保留原始游戏集名。房间显示 FBNeo 联机等级和默认投币、开始键。

## 桌面联机平台选择（2026-12-28）

房主从游戏详情建房或手选卡带，房间显示对应核心和联机等级。MD 对应 Genesis Plus GX，文件选择器接受 .md 与 .gen，复用该核心的 SMS、GG 和光盘格式不在联机范围。客机可直接加入。获准后根据房主平台与 SHA-256 查找本机卡带，缺失时显示所需平台和摘要前缀，允许在房内重选。选错文件不进入准备状态。文件读取、核心预检和网络操作都在后台执行。

## 桌面联机大厅增量（2026-12-28）

- 快捷菜单第六项为「局域网联机大厅」。客机左栏填写昵称，选择邀请码或地址直连，右栏列出附近公开房间。打开时搜索，每 8 秒刷新，也可点刷新。搜索合并在途请求，最多显示 32 个端点，按行增删改。点选端点清空旧指纹，仍需输入房主指纹或粘贴完整直连信息。
- 房主从游戏详情开房或手选本地文件，默认私有，可在创建前打开「附近可见」。房间有空位才发布。入房后双方看到座位和兼容状态。客机获准后按完整摘要后台匹配，没找到时显示目标摘要前缀和「选本地 ROM」，选错可在原房间重试，兼容通过后才能准备。

## Android 多平台载体、多布局虚拟按键与设置核心列表（2026-12-28）

- **[`NesVirtualPad`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 与 `pad-layout` 分级触控命中**：新增 `pad-layout` 属性与 `StartupWindow.pad-extra`（`0` 为经典双键 NES/GB/GBC/2600/NGP，零像素变动兼容已有回归；`1` 为 GBA 在方向键与 B/A 上方增设 `L`/`R` 42px 肩键条；`2` 为 PCE/WonderSwan 在 `L`/`R` 下方映射互不重叠的 `X/Y/B/A` 四键菱形），与 Rust [`input::hit_layout`](../crates/retrobox-android/src/input.rs) 精确坐标对齐；游玩过程中允许手柄 `L1`/`L2`/`R2`/`X`/`Y` 直接透传至核心（仅 `R1`/`MODE` 保留触发暂停）。
- **[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint)、[`PlatformIcon`](../crates/retrobox-ui/ui/components/platform_icon.slint) 与 [`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint)**：`GameRow` 扩展 `platform`、`badge`、`icon`、`core`、`ext` 字段；`PlatformIcon` 与 `CoverFallback` 新增 `GBC`、`WSC`、`NGPC` 变体映射；首页新增水平滚动「按平台进入」筛选胶囊条（点击平台名即刻切换至游戏库并筛选对应平台）；空库引导与设置「核心与 BIOS」列表完整展示内置 7 款 ARM64 核心及各自提交与许可。

## Android UI 全面升级（Slint 自绘弹窗、内嵌搜索与响应式精修，2026-12-28）

- **全 Slint 玻璃态弹窗 [`MobileDialogs`](../crates/retrobox-android/src/mobile_dialogs.slint)**：彻底移除原生 `SyncDialogs.java`，支持 `rename`、`sync-hub`（含 `sync-state` 状态横幅）、`pair`、`account`、`remove`、`slots`（含 `SRAM`/`AUTO` 与 `0–9` 网格）、`backups` 与 `conflict`；`DialogField` 通过 `input.text == "" && input.preedit-text == ""` 防止 IME 预编辑与占位符重叠，并在有输入框时上浮卡片避开软键盘；敏感表单由 Rust 经 JNI [`MainActivity.setSecureWindow`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) 开关 `FLAG_SECURE`。
- **[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 与 [`GameCard`](../crates/retrobox-ui/ui/components/game_card.slint)**：`GameCard` 新增默认 `false` 的 `hide-fallback-title` 消除首页主卡重复标题；首页重塑空库引导、去掉触控常驻白框 focus 边框并增加 `1 / N` 翻页胶囊；搜索改为页内 `TextInput`（`open-inline-search` 与预编辑占位隐藏）；详情抽屉采用全窗遮罩、`panel.pad-r` 避让横屏右侧系统导航栏，并提供 2×5 `0–9` 槽位圆点网格（`slots[0..9]` 在暂停存读及退出时同步刷新）。
- **[`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint)、返回路由与游玩 HUD**：设置页在窄屏改为单行横向可滚胶囊栏消除 `2×3` 空位，并新增实时云同步状态提示；[`StartupWindow::system-back`](../crates/retrobox-android/src/android.rs) 由 [`events.rs`](../crates/retrobox-android/src/events.rs) 直接分派，配合 `search-open`/`dialog-kind` 关闭时恢复 `keys.focus()` 修复 `TextInput` 失焦后按 Back 误退；游玩页横屏左上帧率胶囊限制在 `max(116px, min(196px, 3 * root.unit - 10px))`（单空格格式 `"NES · {:.1} Hz · {} 帧"`），彻底避让 NES 游戏画面区域。

## LAN-D 局域网联机房间与局中 HUD（2026-12-27）

- [`DrawerOverlay`](../crates/retrobox-ui/ui/pages/drawer_overlay.slint) 扩展为 6 项（索引 `5`：`LAN Netplay (Join / Host)`），[`DetailPauseOverlay`](../crates/retrobox-ui/ui/pages/detail_pause_overlay.slint) 在详情页扩展索引 `16`「LAN Netplay」并在联机局中 `pause-open && netplay-in-match` 时底部渲染同步暂停/HUD 开关/查看房间/房主重开控制条（[`app.slint`](../crates/retrobox-ui/ui/app.slint) Z 序与 `nav()` 纳入 `netplay-open` 及 `text-edit-active` 输入防误退约束）。
- 新增 [`NetplayRoomOverlay`](../crates/retrobox-ui/ui/pages/netplay_room_overlay.slint) 与 [`NetplayHudOverlay`](../crates/retrobox-ui/ui/pages/netplay_hud_overlay.slint)（配合 [`models.slint`](../crates/retrobox-ui/ui/models.slint) 的 `NetplaySeatInfo` / `NetplayRequestItem` 及 [`netplay_qr.rs`](../crates/retrobox-app/src/netplay_qr.rs) 纯 Rust 二维码 `Image`）：房主区提供 NIC 选择、`D=0..6` 延迟步进、紧凑不截断的 `rbnp1:` 二维码/文字预览/10 分钟过期提示/作废/直连指纹按钮组，并在顶部置顶横幅突出 Path B 6 位 SAS 同意/拒绝列表；客机区提供 Path A/B 切换、后台 OS 剪贴板一键「粘贴 / 智能粘贴」（`Cmd+V` 与按钮均自动识别 `rbnp1:` 邀请码或拆分 `IP:端口 | 指纹`）、NES 库直选/文件选择器挑选合法 ROM、L1 兼容差异、SAS 待审与断线一键重填；对局中右上 HUD 与全局暂停/失步冻结弹窗严格保持非阻塞与 `<= 4 Hz` 快照刷新，局后离房释放 `Remote` 与临时隔离沙盒。

### LAN-E6 联机音频计数

联机 HUD 的 AU 显示本局连续音频欠载事件数，零时隐藏。开局预缓冲及主动暂停不增加计数，重新缓冲只计一次，重开归零。

### LAN-E4 失步提示与轨迹导出

准备阶段初始摘要不一致时，房间错误栏和局内浮层提示核对核心版本、设置及初始状态。不把协议占位帧 0 作为已执行的故障帧显示。运行中失步先显示冻结状态，只有收到完整轨迹字节后才显示导出按钮并提示可导出。关闭记录、后台处理中和记录失败时不承诺可导出。

### LAN-E3 邀请状态

刷新或撤销成功入队时立即隐藏邀请码、二维码并将倒计时归零。仅显示房主已确认且仍有效的邀请。快速连续操作期间忽略旧快照，复制时再次确认。已使用、过期或房间满员的邀请不再展示。入队失败提示错误并保留原显示。

### LAN-E2 异常结束

- 对局中收到 Ending 或 Closing，桌面端解除当前联机视图与远端核心的绑定，清空画面和控制状态，关闭暂停层，返回主页并打开房间，保留结束原因。用户可以离房。失步仍保留既有诊断和导出入口。
- 核心创建、预热、进程回收、目录清理和传输重试均在后台执行。大厅指令入队失败显示错误，撤销失败保留可重试的邀请令牌。

## Android A5 搜索、设置与手柄导航

游戏库与收藏共用搜索条件及名称 / 最近游玩排序。点击计数标签编辑搜索，叉号清空。详情页铅笔只修改本机标题。顶栏依次放置搜索、同步、设置、导入。输入与同步继续使用带主题的原生对话框。

[移动设置](../crates/retrobox-android/src/mobile_settings.slint) 复用 SettingsCard、SettingsRow，横屏分类在左，窄屏分类在上。支持游戏库与封面、存档与云同步、核心与 BIOS、手柄与按键、关于与说明。排序与虚拟按键偏好跨进程保留；关于页通过 `version-label` 动态注入 `RETROBOX_ANDROID_VERSION_NAME`，并展示「隐私与开源许可」与「禁止系统备份」状态标识。

手柄焦点通过白色外框或白底显示。方向动作长按首延时 320 ms，随后间隔 120 ms。LB / RB 切分类，A 确认，B 返回，X 详情，Y 收藏，Select 搜索，Start 设置。游戏内 RB 暂停，Start 与 Select 保持 NES 语义。详情左右切槽。破坏性操作保留触屏确认。

## Android A5 桌面交互对齐

[LibraryShell](../crates/retrobox-android/src/library_shell.slint) 复用 Theme、GameCard、Icon 和 PillButton。「首页 / 游戏库 / 收藏」在宽屏与品牌同排，窄屏分行。点主卡启动，缩略条切换选中游戏，星标与更多操作在触控模式常显。详情从右侧打开，提供继续、跳过自动档、手动槽读取、同步、收藏、换封面与两项独立删除确认。返回逐层关闭。横屏暂停框靠右，竖屏居中，保留多点虚拟按键。

## Android A5 同步

顶部云朵图标打开 Android 原生对话框，显示配对状态，可加入桌面、配置账户、测试连接或确认解绑。配对和账户窗口禁止截图和表单状态保存。详情的「同步存档与冲突备份」默认选中原生存档，也可指定自动档或手动槽。冲突时可保留本机、使用云端或取消。通过「冲突备份」按摘要恢复本机副本。Slint 仅接收结果提示。

## Android A4 存档与恢复

暂停页新增「存档 / 读档」，点击槽位在 0–9 之间切换。读档后保持暂停，继续时从所选进度运行。切后台或锁屏后回到暂停页。退出确认改为「保存并退出」，失败时保留本局并可重试。游戏库移除副本默认保留存档，另有「清除存档」和独立确认。

## Android A3 手机操作（历史记录）

[NesVirtualPad](../crates/retrobox-ui/ui/components/virtual_pad.slint) 复用 VirtualPadButton。横屏两侧为方向与 A/B，中间显示画面，竖屏在画面下方操作。按安全区留边，底部保留 Select 和 Start。暂停页提供继续、虚拟按键、退出。大小、垂直位置、透明度各三档，保留到本次应用关闭。系统返回先收起设置或确认层，游玩时暂停，再次返回请求退出确认。

## Android A2 离线游戏库（历史记录）

[StartupWindow](../crates/retrobox-android/src/android.rs) 顶部显示条目数、导入和最近游玩入口。导入期间可取消。列表显示 NES 占位图、标题、大小及摘要前缀。点击条目打开单核窗口，首帧后更新最近记录。「继续游戏」重新启动最近的副本。移除需二次确认，保留源文件及存档。启动时初始化一次模型，后续按行增删或移动。

## Android A1 单核窗口（历史记录）

[StartupWindow](../crates/retrobox-android/src/lib.rs) 保留独立移动入口。标题下方为按比例显示的像素画面，底部显示核心标称刷新率、累计产帧和启动或退出按钮。没有样本时显示 files/a1.nes 提示。回调只切换控制状态，后台线程负责加载、音频、像素复制与退出。通过 upgrade_in_event_loop 更新单张图像。

下方 A0 为先前触摸原型记录。

## Android A0 验证窗口

[StartupWindow](../crates/retrobox-android/src/lib.rs) 为独立启动页，显示 ARM64 标记、RetroBox、点击计数与触控测试按钮。触摸只回调 Rust 更新计数。返回退出后重开清零，后台恢复保留计数。游戏库与虚拟手柄在后续阶段接入。

## 显示与详情交互

各平台出厂默认关闭滤镜，已保存的作用域设置优先。着色器预设合并清晰像素、柔和平滑与 13 种滤镜，调节采样、倍率和强度时保持所选预设。桌面插帧标明 Beta，选中时提示不建议开启。性能主卡及趋势只统计实际呈现的非生成帧，插帧开启时副卡报告包含生成帧的总输出。游戏详情仅展示匹配联机配置的入口。

## 桌面 Wii U 图形包

桌面 Wii U 暂停菜单 → 图形包 / 核心选项，默认进入图形包。按 Cemu 虚拟路径分组，点击或确认键切换展开，左右键收起或展开。搜索时显示命中的完整层级，清空后恢复折叠状态。LB/RB 循环六个分类，左右切换开关和预设。启用对应图形包后，重新启动游戏应用设置。核心上报的金手指带独立文字标识。没有匹配项时显示自定义包目录。恢复核心默认值也清除当前游戏的图形包选择。

## Wii U 汉化包与 Mod

详情与暂停菜单进入 Wii U 汉化包和 Mod 列表。上下键移动焦点，确认启用或关闭，左右键排序。运行中改动在下次启动生效，扫描中仍可返回。

## Wii U 缓存预热

游戏进入 playing 后，单帧等待满 1 秒才展示 `LaunchExitOverlay` 的 `warmup` 模式。按启动、着色器、图形管线分段，进度条对应当前阶段，显示已处理条目、总数及本次等待耗时。总数未知时使用流光，减少动态效果模式下静止。暂停和退出确认优先。

## 键盘与手柄映射

- Wii U 键盘视图单列三组方向控制，按上、左、下、右排列。移动（左摇杆）默认 W/A/S/D，视角（右摇杆）默认 ↑/←/↓/→，十字键默认 T/F/G/H。摇杆的八个方向可独立改键。实体手柄保留双轴输入，L3/R3 表示按下摇杆。
- 设置页「手柄与按键」的「应用于」可直接打开五列选择器，选中项用底色标记，焦点项用描边标记。方向键移动，确认选择，返回取消。原有左右切换保留。暂停面板锁定当前核心，跳过范围选择。
- 在动作上按左右切换手柄和键盘，确认后按新键，也可点击对照表中的设备列进入采集。按原键结束且不写入，Esc 取消。不支持的键会显示提示并继续等待。
- 主键冲突弹窗展示两个动作各自的新旧键位，默认焦点为取消。手柄按提示样式显示按钮。Esc 保留返回功能，不能交换给其他动作。显式界面键优先于 Space、F、Y 等备用快捷键。
- 重置只清除当前范围中所选设备类型的按键映射。PlayStation 的 ○ / × 互换也只操作当前设备类型，并经过同一交换确认。

菜单仅对映射后的方向动作接受键盘重复事件。手柄方向首次输入立即响应，按住 320 ms 后每 120 ms 重复一次，最近按下的方向优先。左摇杆触发阈值取配置死区与 20% 中的较大值，释放阈值为触发值的 70%。

## 游玩顶栏与分屏

游玩顶栏菜单和分屏按钮分别至少 72 和 76px，长文本可继续扩展。

NDS 共用 3DS 的顶栏布局按钮和暂停菜单“切换主/副屏”（焦点 10）。上下键从画面设置进入切屏，再到工具栏。按 Enter 或手柄确认键循环切换，保持暂停状态。角标显示当前布局，切换成功后同步刷新并显示提示。

- 快捷顺序为上下双屏 → 大上小下 → 主屏（上）→ 副屏（下）→ 左右双屏 → 上下双屏。按 melonDS 的 `melonds_screen_layout` 原始值匹配，跳过未提供的模式。反向布局仍可在核心选项中选择。
- 切换前释放触笔并清空待发送的点击。只显示上屏时屏蔽触控，其他模式向核心传递当前画面的归一化坐标。原 L2 映射保持不变。

配对密钥迁移时显示 `rotating`，上次操作中断时显示 `rotation-pending`。允许在原账户继续。

WebDAV 测试连接只做探测，保存配置写入凭据。切换地址或用户名需重新输入密码。

启动时显示忙碌态，后台装配完成后经 `startup-ready` 回投。槽位查询忽略过期结果，封面按游戏 ID 更新单行。

详情与暂停菜单共享手动槽数量。界面显示 01–10，左右循环切换，自动与原生槽独立。

核心选项分类按钮的中文宽度为 48px，英文宽度为 68px。

> 本文档对应 v0.5.96–v0.5.104 实施完成的 `crates/retrobox-ui/ui/` 新版无边框圆角窗口、macOS 左上角悬浮三大键、交互式手柄/键盘映射、多色半透明 `PerfHud` 与双语核心选项 UI 体系（与历史早期原型文档独立）。

## 1. 窗口外壳、应用图标与无菜单栏交互

- **应用与 Dock 图标（[`crates/retrobox-ui/assets/retrobox-icon.svg`](../crates/retrobox-ui/assets/retrobox-icon.svg)）**：
  - 统一采用 `1024×1024` 矢量 SVG（macOS squircle 比例 + 复古主机屏幕/十字键/四色动作键徽标），Slint `AppWindow.icon` 与 `AboutOverlay` 直接复用
  - macOS 原生桥接 [`crates/retrobox-app/src/macos_shell.m`](../crates/retrobox-app/src/macos_shell.m) 在运行时通过 `[NSApp setApplicationIconImage:]` 设置 Dock / Cmd+Tab 图标；[`build-macos.sh`](../prototype/scripts/build-macos.sh) 调用 `retrobox --export-icon-png` + `sips` + `iconutil` 生成 `RetroBox.icns` 并写入 `Info.plist` (`CFBundleIconFile=RetroBox`)
- `AppWindow`（[`crates/retrobox-ui/ui/app.slint`](../crates/retrobox-ui/ui/app.slint)）：
  - `no-frame: !root.native-frame`（默认 `false`，支持 `RETROBOX_WINDOW_DECORATED=1` 回退原生边框）、`background: transparent`、`resize-border-width: root.maximized || root.full-screen ? 0px : 6px`
  - 原生无边框最大化防护（[`crates/retrobox-app/src/window_shell.rs`](../crates/retrobox-app/src/window_shell.rs)）：Windows 通过 Win32 子类持续剥离 `WS_CAPTION`、按 `MONITORINFO.rcWork` 限制 `WM_GETMINMAXINFO` / `WM_NCCALCSIZE` 并屏蔽 `WM_NCACTIVATE` / `WM_NCPAINT` 非客户区重绘；Linux 在窗口建立与最大化切换时重申 `set_decorations(false)` 并写入 `_MOTIF_WM_HINTS` 与 `_GTK_HIDE_TITLEBAR_WHEN_MAXIMIZED`
  - 外壳剪裁圆角：普通和最大化无边框窗口共用 `rounded-window`，圆角 14px。独占全屏和系统原生边框关闭自绘圆角（`Theme.radius-window`），桌面建议尺寸 `1280×720`，最小尺寸 `760×480`；OpenGL 渲染时由 [`gl_corner_mask.rs`](../crates/retrobox-app/src/gl_corner_mask.rs) 在 `AfterRendering` 对四个 `14px` 圆角小方块执行 `GL_ZERO, GL_ONE_MINUS_SRC_ALPHA` SDF 裁剪并置位 `gl-corner-mask-active`，同时关闭外壳整窗 `clip` 避免每帧全屏离屏 FBO 拷贝开销且确保游玩页画面/浮层不覆盖四角圆角；软件渲染等非 GL 后端自动保持 `clip: true` 回退
  - 非游玩页顶栏（`64px`）与游玩页窗口态顶栏（非触控 `44px` / 触控 `32px`，悬停统一展开 `44px` 控制带；全屏收窄至 `12px`/`24px` 避免遮挡顶边操作）均挂载顶栏 `TouchArea` 拖拽手势（超过 `3px` 触发 `begin-window-drag` / `step-window-drag` / `end-window-drag`，保留 `double-clicked => root.maximized` 双击切换最大化）
  - **右上角已移除最大化与关闭按钮**；改由左上角 [`MacTrafficLights`](../crates/retrobox-ui/ui/components/mac_traffic_lights.slint) 承载 macOS 三大键（关闭触发 `request-app-exit()`、黄色最小化通过 `macos_shell::minimize_window` 补齐 `Miniaturizable` 掩码后 `miniaturize:`、绿色切换 macOS 独占全屏 `root.full-screen`）。非游玩页仅当鼠标悬浮在左上角热区（`x < 104px, y < 54px`）时平滑显现，并将顶栏左端品牌徽标 / 设置返回栏（避让至 `104px` 并保持悬浮稳定不回缩）平滑右移避让；游玩页顶部悬停控制带固定从 `x: 98px` 起排布并与 `MacTrafficLights`（`14..88px`）同带协同显隐、互不抢位
  - 游玩页顶栏（[`pages/playing_page.slint`](../crates/retrobox-ui/ui/pages/playing_page.slint)）右上角仅保留当前游戏 **快速保存并退出** 图标按钮（`save-exit`，带悬停文字提示，支持即时存档核心自动保存后退出，不支持核心直接退出），且标题区从左侧控制组右侧 `16px` 起排布不发生文字与按钮重叠

## 2. 主题令牌与辅助模块

- [`theme.slint`](../crates/retrobox-ui/ui/theme.slint)：`export global Theme` 定义暗色客厅色阶（`bg-canvas` / `bg-surface` / `bg-elevated` / `bg-input` / `accent` / `focus-ring` / 状态色）、字阶与无障碍动效开关 `reduce-motion`（启用后 `anim-fast = 0ms`、`anim-normal = 0ms`）。
- [`state/helpers.slint`](../crates/retrobox-ui/ui/state/helpers.slint)：
  - `UiText.sync-cloud-icon(sync-status)` 映射 5 种云图标（`cloud-idle` / `cloud-ok` / `cloud-sync` / `cloud-warn` / `cloud-err`）
  - `UiText.prompt-cap(style, pad-input, logical)` 按 `auto` / `xbox` / `ps` / `switch` / `keyboard` 输出全站统一按键帽标签（含 `lt`/`rt`：`1`/`2`、`L2`/`R2`、`ZL`/`ZR`、`LT`/`RT`，PlayStation 确认键统一采用全字体兼容的 `×`）与 `UiText.prompt-style-label` 本地化风格名
- [`components/platform_icon.slint`](../crates/retrobox-ui/ui/components/platform_icon.slint)：覆盖全 28 个支持平台（NES / SNES / MD / PCE / ARCADE / NDS / 3DS / GB / GBA / PS1 / PS2 / PSP / SMS / GG / 2600 / WS / NGP / PC-FX / CD / 32X / SATURN / DC / N64 / GC / PSV / WIIU / FLASH / JAVA）的 24×24 矢量轮廓图标。

## 3. 页面与浮层清单

| 文件 | 组件 | 核心职责 |
|---|---|---|
| `pages/home_page.slint` | `HomePage` | 最近游玩轮播、主操作区、平台分布横向卡片（含桌面 3/4 列适配与空库引导） |
| `pages/library_page.slint` | `LibraryPage` | 平台筛选条（含缺核心/BIOS 告警点与单平台告警条）+ 3 态排序 + 搜索栏分层共存 + 14 行虚拟网格与角标 |
| `pages/playing_page.slint` | `PlayingPage` | 全屏核心画面、NDS / 3DS / PSV / WIIU / Flash / J2ME 全画幅鼠标点击/悬停/触控热区、体感虚拟倾斜与 `Shake (F7)` / `R-Tilt (F8)` 快捷操控、`VirtualPad` 虚拟触控手柄、4 角可选 `PerfHud`、顶部隐藏拖拽与控制带（macOS 左避让三大键；Win/Linux 右上角紧凑三键 + `caption-hovered` 并在最大化/暂停/点击后清零防遮挡） |
| `pages/launch_exit_overlay.slint` | `LaunchExitOverlay` | 游戏启动（存档同步 → 归档解压实时百分比 → 核心初始化）与退出（写回原生存档/SRAM）沉浸式双态过渡页（虚化封面背景、3 步时间线、遵循 `reduce-motion`，不设取消启动按钮） |
| `components/game_card.slint` | `GameCard` | 游戏库卡片，含 Wii U / PSV `1:1` 内嵌图标封面（`is-square-art`：虚化 `backdrop` + 居中完整圆角图标，拒绝裁切） |
| `components/perf_hud.slint` | `PerfHud` | 半透明多色性能监控浮层：桌面大窗完整双帧率/32 柱趋势图/分辨率/CPU 卡片 + 小窗/触控态单行紧凑胶囊模式（`compact`） |
| `pages/detail_pause_overlay.slint` | `DetailPauseOverlay` | 详情页（槽位元数据、删槽位、画面、自定义封面、改名、打开目录、移出库；支持 `1:1` 图标暗底展示；**索引 `16` LAN 联机房主开房入口**）与暂停页（音量/静音、倍速、截图、当前画面设为封面 `capture-frame-as-cover`、核心选项入口、**独立按键与手柄快捷入口 `menu-index 18` → `PauseInputModal`**、多碟切换、**联机局中 `netplay-in-match` 同步暂停/HUD/查看房间/重开控制条**） |
| `pages/netplay_room_overlay.slint` | `NetplayRoomOverlay` | 局域网联机大厅弹窗：Host 开房（网卡过滤选择/延迟 `D` 步进/`rbnp1:` 二维码/作废/Path B SAS 审批）与 Guest 加入（Path A 邀请码 / Path B IP:端口+指纹、本地 NES ROM 选择与 L1 兼容差异、`1P/2P` 席位表、`Test Input` 本地输入闪灯、延迟探测、`Swap`/`Ready`/`Start`） |
| `pages/netplay_hud_overlay.slint` | `NetplayHudOverlay` | 局域网联机局中右上角轻量化状态 HUD，以及跨端同步全局暂停（可调恢复延迟 `D` / 房主再来一局 / 离房）与失步/断线冻结弹窗（后台写入脱敏 `.trace` 文件） |
| `components/confirm_dialog.slint` | `ConfirmDialog` | 统一高危操作二次确认弹窗（默认聚焦 Cancel，支持键盘/手柄 `← →` 与 `Esc/Enter`，覆盖删槽位/移出库/移除目录/恢复备份/轮换密钥/解绑/重置画质/重置键位/重置核心选项 9 项动作） |
| `pages/exit_confirm_overlay.slint` | `ExitConfirmOverlay` | 统一应用退出确认弹窗（空闲、扫描/同步进行中、游戏内保存退出、跳过存档退出及存档失败重试） |
| `pages/core_options_overlay.slint` | `CoreOptionsOverlay` | 动态核心选项双语（简体中文/英文）列表展示、244px 值选框步进切换、重置默认值与键盘/手柄导航 |
| `pages/about_overlay.slint` | `AboutOverlay` | 版本（动态 `app-version`）、多平台覆盖摘要与第三方 Libretro 核心开源归属 |
| `pages/settings_page.slint` | `SettingsPage` | 8 大分类完整设置（常规与音频含监控 4 角定位、更新通道与进度、库与封面、WebDAV 云同步、局域网配对、全平台核心动态库/BIOS 巡检切换清单与目录打开/状态刷新、全局/分平台手柄键盘映射、画面预设与一键重置、以及第 8 类「关于与说明」项目介绍与 `Start`/顶栏胶囊直达） |
| `components/controller_mapper.slint` | `ControllerMapper` | 高级感硬件交互映射器：支持 `"ui"` 前端界面与 28 个核心全独立作用域（不互相继承，未用按键自动柔和变暗）；Pro 手柄人体工学蓝图（16 可点热区、底部 16 实体手柄键芯片实时采集、`pad-bindings` 当前映射直显与摇杆死区实时可视化环）及 65% 机械键盘键帽视图（点按动作与键帽直绑、自动冲突互换）、核心语义说明与特性卡（体感模式/灵敏度/摇一摇/右摇杆体感、PS ○↔× 互换、键盘直通、`SET_CONTROLLER_INFO` 设备子类切换）、P1–P4 多手柄 UUID 分配与测振、双列调校卡；亦作为运行期暂停页 `PauseInputModal`（`scope-locked: true`）复用组件 |
| `components/mac_traffic_lights.slint` | `MacTrafficLights` | macOS 左上角三大键（关闭/最小化/独占全屏），仅左上角悬浮时显现 |
| `components/window_chrome.slint` | `WindowDragArea` / `WindowCaptionButtons` | 跨页面共享无边框窗口拖拽热区与 Win/Linux 紧凑窗口控制三键（消除 `AppWindow` / `PlayingPage` 重复实现） |
| `components/settings_row.slint` | `SettingsRow` | 统一自适应设置条目行组件（合入原 `InlineSettingsRow`，小窗 `<460px` 自动收紧徽章与按钮宽度，并支持双侧 `‹ / ›` 步进器模式 `stepper`） |
| `components/virtual_pad.slint` | `VirtualPad` | 虚拟触控手柄，覆盖 `PSV`/`WIIU`/`PS1`/`PS2`/`PSP`/`GC`/`3DS`/`N64`/`DC`/`SATURN`/`PC-FX` 扩展触发键 `L2/R2/L3/R3` 与 PS Vita「背部触控 (L2)」锁存按钮 |
| `pages/drawer_overlay.slint` | `DrawerOverlay` | 右侧快捷抽屉（6 项，含扫描、打开单个 ROM、切换语言、设置、关于与许可、以及 **LAN Netplay 联机入口**） |
| `pages/sync_overlays.slint` | `SyncOverlays` | 同步中提示及冲突三选一弹窗（键盘/手柄 `conflict-focus` 选择与确认） |
| `pages/gfx_overlay.slint` | `GfxOverlay` | 按游戏/平台/全局分层的画面滤镜、比例、缩放、超分辨率/锐化/插帧与 3D 渲染分辨率 / 各向异性过滤预览（桌面 PSP 18 行含 xBRZ/MSAA，PS2 / PSV 16 行支持动态各向异性过滤免重开生效；`panel-w` 自适应右栏并显示 PSP/PSV/Wii U/PS2 内部渲染重启生效提示） |

## 4. `760×480` 响应式收口、P0–P2 全批交互契约加固与 PSV / Wii U 增强（v0.3 Batch 3A / 4A–4D）

- **`760×480` 与三端无边框顶栏防撞（Batch 3A / 4C）**：
  - 顶栏按 `header-eff-width` 计入 Windows/Linux `WindowCaptionButtons`（`110px`）占位，居中页签胶囊自动在左右边界间光学避让且按英文宽度扩宽防 `"Favorites"` 省略，同步胶囊改为按文字自适应宽度防英文截断；底部提示栏消除设置页空占位双倍间距并新增 `<920px` 紧凑排版；
  - `HomePage` 修正 `760×480` 紧凑纵坐标使「开始游戏 / 详情」按钮与「按平台进入」标题留出清晰间距，平台横向滚动箭头改按 `sys-content-w > width + 2px` 显隐；`ControllerMapper` 自适应收窄 16 键芯片带防窄窗溢出并优化「透明度」读数避让；
  - `PerfHud` 新增单行紧凑胶囊模式（`<900px` 或 `<560px` 启用），与 `VirtualPad` 同时开启时自动居中顶栏下方实现零重叠；`PlayingPage` 暂停时隐藏顶栏防半透穿帮、全屏触控游戏空闲拖拽热区收窄至 `12px`、`DetailPauseOverlay` 空平台名不再输出孤立 `"/"`、`VirtualPad` 扩展触发键补齐 `N64`/`DC`/`SATURN`/`PC-FX`，并同步修复退出取消恢复与虚拟 `L2` 释放时的 PSV 背触（bit 12）锁存状态。
- **弹性按钮与表单焦点契约（Batch 4A）**：[`PillButton`](../crates/retrobox-ui/ui/components/pill_button.slint) 改为 `min-width: 0px; preferred-width: 120px;` 以完整支持 `HorizontalLayout` 的 `horizontal-stretch: 1`；设置页全部 `TextInput` 支持 `Esc` 恢复 `focus-home()` 与回车提交；分类 3 折叠态准确区分「轮换密钥 / 解除配对」与手动配对输入框并支持 `← →` 导航。
- **画质预览、冲突决策与浮层 Z 序契约（Batch 4A）**：详情页「画面」直接定位至该单游戏作用域，打开 `GfxOverlay` 时实时预览当前编辑的 `self.scope`（全局/平台/单游戏），`GfxOverlay` 与 `CoreOptionsOverlay` 采用独立 `‹` / `›` 步进热区；冲突弹窗取消经 `dismiss-conflict()` 清理待启动上下文，「全部同步」冲突走 `conflict-summary` 状态不弹无效单槽弹窗；全局 `nav()` 分发严格对齐视觉 Z 序（`ExitConfirm` → `ConfirmDialog` → `About` → `SyncOverlays` → `CoreOptions` → `Gfx` → `Detail/Pause`）；`Toast` 在详情/暂停页保持可见并自适应宽度，与可操作 `load-error` 横幅（需配置时常驻、普通错误 10s）独立计时。
- **焦点滚随、手柄可达性与统一二次确认（Batch 4B）**：
  - `DetailPauseOverlay` 针对 `PSV`/`WIIU`/`FLASH`/`JAVA` 隐藏详情页无意义槽位操作、统一 `visual-row`/`visible-row-count` 滚随公式并在重开时复位 `list-scroll-y`，全量开放底部扩展工具栏（详情 `10..15`、暂停 `10..17`）键盘/手柄导航与内联改名触发；
  - 新增 [`ConfirmDialog`](../crates/retrobox-ui/ui/components/confirm_dialog.slint) 保护全部 9 项高危破坏性操作（默认聚焦「取消」）；
  - `SettingsPage` 移除分类 0 重复的「关于与许可」行，为「监控位置 / 主音量 / 更新通道 / 在线封面」接入 `SettingsRow` 双侧 `‹ / ›` 步进器，为分类 0/1/2/3/4/5 补齐焦点自动滚随与 `preferred-height` 动态滚动高度，修复分类 4 视口高度、空态提示及 `1 → 2` 水平导航，阻止设置页响应 `Q/E/C` 意外跳转，分类 5 重排为自上而下视觉焦点顺序（`0` 视图切换 → `1` 重置 → `2` 作用域 → `3..18` 按键映射 → `19..23` 底部调校卡）并修复手柄捕获取消提示与未绑键帽误劫持；
  - `CoreOptionsOverlay` 修正 `modal-h - 178px` 滚随视口并补齐 `LB/RB` 切换分类与 `C` 聚焦搜索；`GfxOverlay` 补齐 `scroll-y` 与 `changed gfx-index` 自动滚随。
- **全站按键提示贯通、视觉打磨与双语收口（Batch 4D）**：
  - `LibraryPage` 筛选条 `LT/RT` 与空收藏提示、`GfxOverlay` 底部按钮、`SettingsPage` 配对/核心提示、`VirtualPad` 动作键与肩键、`ControllerMapper` 风格名与单键默认直显（消除 `L1 L1` 等重复字样）及全局底栏上下文提示（分区 0/3、分类 4 核心/BIOS 切换、步进项 `← → 调节`）全部贯通 `key-prompt-style`；
  - `CoverFallback` 新增 `show-title` 开关消除卡片底部重复标题及与 `No BIOS`/`No Core` 角标叠压；`GameCard` 网格底栏改 2 行书名消除重复平台字样，非焦点/非悬浮卡片禁用隐形收藏/更多点击热区并增加悬浮描边；
  - 首页按 `Esc / B` 改为触发 `request-app-exit()` 退出确认弹窗；空库首页支持 `← →` 切换「扫描文件夹」与「打开单个 ROM」；`LibraryPage` 通过 `search-bar-open` 保持空搜索栏稳定直至显式 `Esc`/清空防点击偏移，且 `follow-grid()` 计入单平台告警条高度；`open-bios-settings(show-cores)` 依当前游戏缺失项精准定位核心或 BIOS 选项卡；
  - `launch_io_error_localized` 与启动校验错误全面双语化，`format_backup_row_with_title` 将备份列表映射为可读游戏名与本地化槽位文案（含原生存档/自动存档），首页 Hero 与 `ExitConfirmOverlay` 修正 PSV/Wii U 原生存档语义；语言切换即时刷新已缓存更新日志与备份文案，顶栏齿轮与设置侧栏分类 0 在有新版本可用/就绪时展示提醒角标。
- **PSV / Wii U / 3DS / NDS 快捷交互与 `CoreOptionsOverlay` 筛选**：`PlayingPage` 窗口态保留完整顶栏拖拽捕获带（非触控 `44px` / 触控 `32px`），游玩页顶栏与暂停页（`menu-index 10`，键盘/手柄可达）统一支持 Wii U `cemu_screen_layout1` 与 3DS `citra_layout_option`（默认上下双屏 `Default Top-Bottom Screen` + `Top`）+ `citra_swap_screen` 一键主/副屏切换（`screen-view-mode` / `toggle-screen-view`，在 Wii U 纯 TV 视图与 3DS 仅上屏视图下自动屏蔽误触点击），支持 PSV `L2` 背部触控锁存；`CoreOptionsOverlay` 新增关键字搜索与 `All / Video / Audio / Input / System` 分类筛选。

## 5. 跨平台窗口兼容与设置页焦点扩展（v0.2.0–v0.3.0）

- **跨平台无边框壳**：Windows 持续剥离 `WS_CAPTION` 并按工作区限幅最大化；Linux 写入 `_MOTIF_WM_HINTS` / `_GTK_HIDE_TITLEBAR_WHEN_MAXIMIZED`、在 [`bindings.rs`](../crates/retrobox-app/src/bindings/mod.rs) 通过 `winit` `drag_window()` 适配 Wayland 原生拖拽、无混成器 X11 会话自动回退系统装饰避免黑边；[`build-linux.sh`](../prototype/scripts/build-linux.sh) 随包暂存 Noto CJK 字体与独立 `fonts.conf`。
- **设置页与控制器焦点可达性**：
  - 分类 0「常规与音频」移除重复「关于」入口后精简为 `ui-index 0..9`（`0` 语言、`1` 性能监控、`2` 监控位置、`3` 减少动效、`4` 主音量、`5` 静音、`6` 更新通道、`7` 软件更新、`8` 自动检查、`9` 镜像保存；更新可用/下载中追加 `10` 跳过/取消）；
  - 分类 2「存档与云同步」在 `WebDAV` 模式暴露 `Test`（`2`）与 `Save`（`3`）焦点并支持 `← →` 互切；
  - 分类 4「核心与 BIOS」支持 `X`/`F`（`secondary`）或 `→` 在 BIOS/Cores 视图间键盘/手柄切换，支持 `1 → 2` 水平切换与列表焦点 `firmware-scroll-y` / `cores-scroll-y` 自动跟随；
  - 分类 5「手柄与按键」自上而下排布 `0` 手柄/键盘视图切换、`1` 恢复默认/重置平台、`2` 平台作用域、`3..3+N-1` 动作映射（手柄视图按 `A`/Confirm 触发 `start-pad-capture`）、`3+N..7+N` 底部四项调校卡并支持自动滚随。

## 6. 移动端高 DPI 适配与阶段 3 触控/弹窗布局补记（v0.3 · 小米 15 实机校验）

- **`LibraryShell` 品牌槽宽与安全避让**：[`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint) 顶栏左区按 `max(116px, brand.preferred-width)` 自适应扩展 `header-left-w`，在 Android `520 dpi` 密度下确保 `"RETROBOX"` 徽标与居中分页条及 `[联机]` 按钮均不截断与不重叠。
- **`VirtualPad` Layout 5/6 肩键与 `[摇杆/十字]` 避让**：[`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 将 `PS1`/`GC`/`3DS` 横屏 `[摇杆/十字]` 切换开关定位于 `x: 2.16 * unit; width: 1.18 * unit` 并与 [`input.rs`](../crates/retrobox-android/src/input.rs) 命中范围保持严格同源，为中央游戏画面留出完整视区。

### GfxOverlay 色彩设置补充

「恢复继承」前依次显示饱和度、对比度和伽马。前两项范围 0%～200%，每步 5 个百分点，默认 100%。伽马范围 0.50～2.00，每步 0.05，默认 1.00。全局、平台、游戏均支持预览、取消和应用。按住原图对照键时停用手动调节，保留显示器色彩补偿。

桌面通常有 15 行，PSP 有 18 行，PS2 和 PSV 有 16 行。Android 通常有 12 行，PSP 有 15 行。恢复继承始终位于末行。
