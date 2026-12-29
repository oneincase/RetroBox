# RetroBox UI 审计与整改记录 v0.3

## 桌面游戏库与封面批量移除

Slint 测试后端在 1280×720 下验证两项默认取消、右移确认和下移至首个 ROM 目录重扫。已检查滚动至首个目录的截图，两行移除操作和目录按钮均完整可见。数据验证使用临时库。

## 桌面最大化圆角复测（2026-12-29）

Slint 裁剪、外框描边和 OpenGL 渲染后的遮罩共用窗口状态。游玩页快照测试逐角检查普通、最大化、暂停和画面菜单状态的透明度，独占全屏检查四角不透明，退出全屏后再次检查圆角。原生边框交由系统处理。

## LAN-E9 桌面联机验收窗口

联机验收时保持两个窗口可见，检查渲染间隔、同帧匹配率和预计音画差。重复重绘只计一次，覆盖待显示帧会降低匹配率。窗口遮挡、最小化和显示器刷新率可能影响结果。正式游戏界面的滤镜、浮层和屏幕输出仍需单独复验。

## Android 横/竖屏锁定 180° 自动反转复审（2026-12-29）

- **`RetroBoxA0`（`-no-window -gpu host` · Android 15 · `1080×2160`）实测**：
  1. **方向锁定支持 180° 反转而不切换横竖状态**：横屏锁定时，系统自动旋转关闭（`accelerometer_rotation=0`）下实测 `ROTATION_90 ↔ ROTATION_270` 随手机倒置自动反转，竖立 `0°`/`180°` 仍保持 `2160×1080`；竖屏锁定时（`mAllowAllRotations=false`），实测 `ROTATION_0 ↔ ROTATION_180` 随手机倒置自动反转，左右侧倾 `90°`/`270°` 仍保持 `1080×2160`；库界面、设置、游玩态与冷启均同步抓图核验安全区避让。
  2. **设置窄屏文案截断修正**：首版 `"锁定横/竖屏；反转手机时自动翻转同向"` 在 `1080×2160` 竖屏设置行尾部省略号截断，精简为 `"锁定横或竖屏，反转手机时自动翻转"` / `"Keep H/V lock; flip 180° on turn"` 后截屏核验无截断。
  3. **仪器与构建复验**：`am instrument` **`OK (15 tests)`**（`0.189s`），`app-debug.apk`（`835,702,703 B`）通过 105 项校验，`cargo test --offline --locked --workspace --lib --no-fail-fast` `447 passed, 0 failed, 13 ignored`（真机小米 15 待下次接机复核）。

## Android 阶段 3 UI 对齐、共享联机浮层与桌面兼容性复审（2026-12-28）

- **全仓文案与核心列表一致性审查**：自审发现 `MobileSettings`「核心与 BIOS」及关于页仍停留阶段 2 的 `18/18` 核心与 `20` 平台、`MobileDialogs` 导入引导仍写 `20` 平台，随即补全 `Dreamcast · Flycast`、`GameCube · Dolphin` 与 `3DS · Citra` 三行核心规格及双语 `21/21` 核心 / `23` 平台标识，确保与 [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 及 [`platforms.rs`](../crates/retrobox-android/src/platforms.rs) 完全一致。
- **本机 `RetroBoxA0`（`-gpu host`）模拟器实机复审与闭环修复（2026-12-28）**：
  1. **横屏顶栏 `[联机]` 挤碰 `[收藏]`**：[`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) `header-right-w` 此前写死 `314px`，加入 `[联机]` 后与居中胶囊 `[收藏]` 碰撞；改绑 `right-tools.width` 并收紧按钮间距后实拍复核间隙清晰。
  2. **窄屏竖屏（`1080×2160`）联机浮层顶栏裁切与关于页副标题截断**：[`NetplayRoomOverlay`](../crates/retrobox-ui/ui/pages/netplay_room_overlay.slint) `room-card.narrow`（`< 660px`）改为两行顶栏防止「加入房间/关闭」切出画外并精简延迟提示；[`MobileSettings`](../crates/retrobox-android/src/mobile_settings.slint) 调整关于页副标题为 `· GPL-3.0 · 23 平台 · 21 核心` 完整可见。
  3. **外接键盘 / `adb input` 文本按键丢失、IME preedit 占位重叠与 `ended` 卡片溢出**：定位到 [`MainActivity`](../platforms/android/app/src/main/java/com/retrobox/MainActivity.java) `takeInputQueue(null)` 使非手柄键位未进 `WindowEvent::KeyPressed`，新增 `nativeTextKey`（[`events.rs`](../crates/retrobox-android/src/events.rs)）转发字符与退格/回车/Escape 等控制键；为 [`NetplayRoomOverlay`](../crates/retrobox-ui/ui/pages/netplay_room_overlay.slint) `inv-input` 与 [`CoreOptionsOverlay`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint) `filter-input` 补充 `preedit-text == ""` 条件消除安卓软键盘拼音/组合输入与占位符叠字，并将 `ended` 提示卡固定高度改为 `max(112px, status-box.preferred-height + 20px)` 防止「返回重填」底边溢出。
  4. **模拟器实拍与最终验证**：完成 21/21 ARM64 核心 ABI 加载、SAF 7 ROM/8 BIOS 导入、6 核心 `~60 FPS` 实玩与阶段 2 面板抓图，以及 `Mac Host (127.0.0.1)` ↔ `RetroBoxA0 APK Guest (10.0.2.2)` Path B QUIC 实时匹配（SAS `366734`、`300/300` 帧、HUD `60.1 FPS`）；最终定版代码复跑全工作区 `--lib` `432 通过 / 13 忽略`、`ui_tests` `53 通过 / 2 忽略`、`cargo ndk check` 零告警、`app-debug.apk` `809,085,568 B` 与 `RetroBoxA0` `am instrument OK (10 tests)`（`0.143s`）；小米 15 真机商业 3D 游戏与实体 Wi-Fi 联机待下次连接设备签收。

## Android PSP 真机性能、音频连续性与顶部居中性能监控复审（2026-12-28）

- **小米 15（`24129PN74C`）实机复测定位与修复**：
  1. **左上角监控栏截断与布局不统一**：旧版左上角气泡仅显示静态 `59.9 Hz` 且被截断为 `PSP · 59.9 Hz ·...`。改用 [`StartupWindow`](../crates/retrobox-android/src/android.rs) 顶部居中单行 `24px` 玻璃态小字胶囊，实时反映 `1Hz` 测量帧率、绿/橙/红状态圆点、平台与输出分辨率（`480×272`）；横竖屏实拍均居中显示且完全避让右上「↻」/「暂停」与前置挖孔安全区。
  2. **PSP《战神：斯巴达之魂》帧率卡顿与声音断续**：对比前后真机探针日志确认旧版音频 99% 被 `core.rs` 每帧清空丢失（`underruns` 每 10 秒 +44 万）、`-O0` 调试 UI/音频占用 `120%+` CPU 导致 UI 仅 ~54 FPS，以及 15 秒一次的 40 MB `slot-99` 自动保存停顿。完成异步音频有界队列保留、`ppsspp_audio_latency=medium`、Android 音频上限 `rate/4`、`[profile.mobile]` `opt-level = 2` 及重型核心 `60s` 自动存盘后，复测达到 `60.x FPS` 零丢帧（`frames = ui`）、连续音频（`t=20..50` `0` 新增溢流、仅 `93` 帧轻微欠载）与 `am instrument` `OK (10 tests)` 全通过。

## Android 桌面级 UI 改版与系统状态栏隐藏真机审视（2026-12-28）

- **真机实拍审视与闭环修复（小米 15 `24129PN74C`，`2670×1200` / `1200×2670`）**：
  1. **系统自带状态栏丑陋遮挡**：在 `styles.xml` 与 `MainActivity.applyImmersiveStatusBar()` 隐藏 `statusBars()` 并开启 `LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES`，实测冷启、横/竖屏切屏与游玩全场景彻底隐藏时钟/电量/5G 状态栏，同时按 `safe-area-insets` 避让前置相机挖孔。
  2. **顶栏工具簇与居中页签重叠**：横屏实拍发现右侧 `[↻ 横]` 挤压「收藏」胶囊，现通过 `header-left-w`/`header-right-w` 钳位居中胶囊 `x` 并收紧按钮间距彻底留出安全空隙；同步在紧凑横屏收紧 `home-track` 使「最近游玩 / Hero / 按平台进入」三段一屏完整呈现。
  3. **首页误上下滚动与卡片标题过短看不清**：实拍复测发现外层 `Flickable` 在首页触发了约 50dp 的多余上下滚动，且底栏 `•••` 按钮占去卡片右半宽度致使游戏名只显示 3–6 个字。现将 [`LibraryShell`](../crates/retrobox-android/src/library_shell.slint) 首页改为固定全屏视口 `Rectangle`（经上下滑动截图对比确认零位移），同时在 [`GameCard`](../crates/retrobox-ui/ui/components/game_card.slint) `touch-controls` 模式下将 `★` 与 `•••` 按钮紧凑移至左上角、底栏改用 `11.5px`/`12px` 左起顶部对齐双行展示，`2410 - 战神-斯巴达之魂` / `Biohazard 3 - Last Escape` 等全称清晰完整可读。
  4. **暂停抽屉底行截断、设置首栏缺图标与竖屏徽章防撞**：收紧横屏 Pause 抽屉 `body-y` 与 `PillButton` 行高使「退出游戏」整钮露于安全区之内；修正 `mobile_settings.slint` 首行图标名 `"settings"` -> `"gear"` 并收窄 `!split` 模式 `核心 14/14` / `BIOS 已接入` 徽章间距；复核共享 [`CoreOptionsOverlay`](../crates/retrobox-ui/ui/pages/core_options_overlay.slint) 触控滚动、《战神》游玩、保存退出与 `am instrument` `OK (10 tests)`（`0.622s`）。

## Android 小米 15 真机界面与体现实测审计（`24129PN74C`，2026-12-28）

- **真机实测暴露并闭环修复的问题**：
  1. **方向未默认锁定横屏且缺快捷锁定切换**：补齐 Manifest 默认 `landscape` + `MainActivity.setLandscapeLocked(boolean)` 与顶栏右上角「横/竖屏锁定」按钮，实测从 `2670×1200`（`SCREEN_ORIENTATION_LANDSCAPE`）一键切换锁定 `1200×2670`（`SCREEN_ORIENTATION_PORTRAIT`）与「已锁定竖屏」提示并切回。
  2. **SAF 大目录扫描无进度、锁死设置且需重启才可见**：改用悬浮进度胶囊+红色取消键，开放扫描期间设置访问，并用 `push_game_if_missing` 实测导入 PSP 文件夹后库数量由 `23 -> 25` 实时显现（含内嵌 `ICON0.PNG` 封面）。
  3. **全站页面无法触摸滚动 & 缺游戏库平台筛选栏**：定位为 `ListView`/`Flickable` 缺 `mouse-drag-pan-enabled: true` 及单向 `content-x`/`content-y` 属性锁死回弹；修复后在游戏库 17 平台筛选条、游戏网格、设置页、详情抽屉与暂停菜单均抓图复核手势滑动顺畅。
  4. **虚拟按键左/右箭头显示异常**：Python `cmap` 检查确认小米 `MiSansVF.ttf` 缺少 `U+25C0`/`U+25B6`，改为纯矢量 `Path` 后 `▲▼◀▶` 与 PS `△□○×` 全部锐利对称。
  5. **异常 ROM 退出受阻与 PSP 实机亮度/启动耗时隐患**：新增「强制退出（不保存）」直接终止会话并区分退出文案；另实测《战神：斯巴达之魂》揭出 Adreno 830 OpenGL 读回 `A < 255` 叠加黑底变暗与 `[profile.mobile]` `opt-level = 0` / 开局复算 1.7 GB 哈希致启动 `~83s` 两项深层问题，修复后实测开局缩短至 `0.20s` 且标题选单与角色细节以满亮度 60 FPS 呈现，仪器测试 `OK (10 tests)`（`0.645s`）全过。

## LAN-E7 联机音频连续性

[客机 Slint 实核回归](../crates/retrobox-app/tests/emulator/lan_netplay.rs)在检查点通过后暂时停止界面取帧，要求播放队列累计提交量继续增加至少 8000 个立体声采样帧。验证范围为核心到队列，真实扬声器听感另验。

## LAN-E6 联机音频计数

[音频队列测试](../crates/retrobox-emulator/src/runtime/audio.rs)覆盖欠载衰减、重新缓冲和计数重置。[双端回归](../crates/retrobox-netplay/tests/lan_c_live.rs)核对客机重开后 AU 归零。报告中的缺失采样帧数与 HUD 的欠载事件数分别记录。

## LAN-E4 诊断提示复核

初始摘要不一致曾被“检查点未执行”覆盖。现以[双方初始状态回归](../crates/retrobox-netplay/tests/lan_c_live.rs)验证无伪轨迹，以[HUD 单测](../crates/retrobox-app/src/netplay_session.rs)区分开局失败、冻结等待及可导出状态。[桌面 FCEUmm 测试](../crates/retrobox-app/tests/emulator/lan_netplay.rs)在第 59 帧注入失步，房主取得完整轨迹，关闭记录的客机不显示可导出提示。双机探针未运行 Slint 页面。

## LAN-E3 邀请刷新复核

[本机 FCEUmm 房主流程](../crates/retrobox-app/tests/emulator/lan_netplay.rs)连续执行刷新、撤销、刷新。等待期间邀请码为空、二维码宽度和倒计时归零。确认后新码与旧码不同，客机使用新码入座后这三项再次清空。另在回环 QUIC 测试中验证旧码拒绝、过期、刷新失败保留旧码与迟到撤销。

## LAN-E2 异常退出复核

[桌面实核测试](../crates/retrobox-app/tests/emulator/lan_netplay.rs)在客机出现有效画面且检查点通过后让房主退出。客机主动离房前已显示结束原因、返回房间、解除核心绑定并退出联机运行模式。离房后复核个人 SRAM 和同步目录快照，检查两端隔离目录无残留。该场景使用本机回环 QUIC 与 FCEUmm。

## Android 小米 15 真机阶段 2/3 界面视觉与触控审计（2026-12-28）

- **已修复并复核截图通过的 2 项真机界面缺陷**：
  1. **顶栏 `RETROBOX` 品牌胶囊裁切**：在 `520 dpi`（`2670×1200`）真机顶栏左侧原定宽标签出现末字略挤，于 [`library_shell.slint`](../crates/retrobox-android/src/library_shell.slint) 改按 `max(116px, self.preferred-width)` 并联动 `header-left-w` 后完整清晰、与居中三页签胶囊零碰撞。
  2. **Layout 5/6 `[摇杆/十字]` 切换胶囊遮挡 3D 视口**：GC《风之杖》、PS1《Magic Castle》与 3DS《死或生》横屏下切换胶囊原靠中遮压画面；于 [`virtual_pad.slint`](../crates/retrobox-ui/ui/components/virtual_pad.slint) 与 [`input.rs`](../crates/retrobox-android/src/input.rs) 移至 `2.16 * unit..=3.34 * unit` 并排 `Z/ZL` 右侧，真机实拍主视野零遮挡。
- **阶段 2/3 新增浮层实机抓图与待细节打磨观察**：
  - 实机核验 SAF 全目录增量扫描底部不阻塞进度条（`library=75`）、`CoreOptionsOverlay` 中文核心选项/分类/搜索、`GfxOverlay` 着色器预览、`MobileInputOverlay` 手柄路由与死区控制、`NetplayRoomOverlay` QR 二维码建房/邀请码入房与 `NetplayHudOverlay`（`LAN P2 · Ep1 · D=3 · 校验 #179 / 执行 #209 · AU=2`）均显示清晰可触控。
  - **遗留观察（不阻断主流程）**：设置「核心与 BIOS」的 `< MAME 2... >` 步进器值略微省略，联机「绑定网卡」两侧步进图标在小米真机字体下偶现 `▯` 缺失字形回退，后续 UI 微调可替换为 Slint 矢量 `Icon`。

## Android 阶段 1 真机界面审计（小米 15 `24129PN74C`，2026-12-28）

- **真机截图暴露并闭环修复的问题**：
  1. **HyperOS 简体中文方块字（Tofu）**：首次在 `24129PN74C`（SDK 37）冷启动截图发现「页/戏/库/开/单/导」等简体专有字形显示为 `▯`。定位为 Slint `fontique` 后端未给 `zh-Hans` 写入 `Script::Hani` 回退而由 `zh-Hant`（`MiSansTCVF.ttf`）抢占 `Hani`。在 [`android.rs`](../crates/retrobox-android/src/android.rs) 通过 `StartupWindow` `default-font-family: root.ui-font` 自动选定 `MiSans VF`（校验字形覆盖率 `80/80` 唯一字形，无缺失）并回退 `Noto Sans CJK SC`，重装截屏确认首屏汉字全部清晰无缺字。
  2. **欢迎卡三按钮窄屏省略号截断**：真机 393dp 竖屏下三按钮宽度过大导致文字挤压截断，改用等宽三列与简洁文案（`导入游戏` / `扫描目录` / `云同步`）后无省略号无溢出；同步复测 `am instrument` 全通过（`OK (10 tests)`）。

## Android 14 核心 / 16 平台与 PS1·NDS 界面实测（2026-12-28）

- **实机抓图复测（`RetroBoxA0` `-gpu host`）**：
  1. **经典扩容 7 平台卡带/街机/光盘/双屏实机呈像与控制**：通测 SAF 真实导入及运行 `arcade`（`FBNeo` `dotrikun`、`256x192`、`60.0 Hz`）、`snes`（`Snes9x`、`256x224`、`60.1 Hz`）、`megadrive`（`Genesis Plus GX`、`256x192`、`59.9 Hz`）、`sms`（`256x192`）、`gg`（`160x144`）、`ps1`（`PCSX ReARMed`、`256x240`、`60.0 Hz`，`L1/L2/[十字]/R2/R1` + `△□○×` 与 `131,072 B` SRAM 自动保存）及 `nds`（`melonDS`、`256x384`、`59.9 Hz`）。
  2. **NDS 顶栏 `切屏`、多点触控笔与 UI 排版收口**：验证 `切屏·上下` → `切屏·主屏` → `切屏·副屏` 与两次冷重启自动续玩，通过合成 ARM7 `EXTKEYIN` 测例抓图实证 `08_nds_gold_idle`（纯金底屏）→ 长按底屏 `08b_nds_magenta_touch`（即时变品红）→ 松手恢复 `08f_nds_gold_released`（回纯金）；修复空库欢迎卡副标题折行及设置「核心与 BIOS」行文案省略号后，复测标准仪器测试 `OK (10 tests)` 与签名 Release APK（`0.3.1-a6-rc.1`，`119ms` 冷启动）空库欢迎页均视觉无缺陷。

## 父集和主板 BIOS 实测（2026-12-28）

mpatrolut + mpatrol、bonzeadv + cchip、kov + pgm 已跑通本机 Slint + QUIC 主客机流程。primrag2 实核日志确认 MAME 打开 CHD 和差分文件，缺 at28c16 导致游戏集装载失败，未完成磁盘游戏的双端开局。

## 街机实验性联机复核（2026-12-28）

本机 Slint + QUIC 实测 1944 分别使用 FBNeo 和 MAME、mslug3 使用 FBNeo 并携带 Neo Geo BIOS，覆盖房主和客机流程。1944 房主在大厅主动切换至 MAME，客机按房主核心加载。未覆盖两台物理设备和不同操作系统组合。

## Neo Geo 和 MAME 大厅复核（2026-12-28）

用 mslug 和 snowbros 分别以房主和客机身份跑通 Slint + QUIC 本机双端实核流程，覆盖自动匹配、开局、暂停恢复、重开与退出。街机按键沿用 5 / Select 投币、Enter / Start 开始。双机网络及手柄实测仍待完成。

## Android 3D 控制布局（N64 · PSP）与 9 核心界面实测（2026-12-28）

- **实机抓图复测（`RetroBoxA0` `-gpu host`）**：
  1. **N64（`Layout 4`）与 PSP（`Layout 3`）竖屏游玩层**：顶部仅保留 `N64 · 60.0 Hz · N 帧` / `PSP · 59.9 Hz · N 帧` 状态胶囊与 `暂停` 按钮；下方肩键条精排 `L`/`Z`/`摇杆↔十字`/`R`，实机触控点击可即时在左模拟摇杆圆环与十字方向键间切换，N64 右侧 `C-Pad`（金色方向菱形）与 `B/A`、PSP `△□×○` 均无重叠与越界，16:9 / 4:3 GLES3 画面居于视口中心。
  2. **暂停弹窗、存档进度提示与 9 核心设置列表**：修复 PPSSPP 72 MiB 状态触发 `存档尺寸异常` 后，暂停弹窗完整显示 `PSP · 59.9 Hz · 125 帧`，确认「保存并退出」展示 `正在处理...` 并在落盘后返回游戏库；设置「核心与 BIOS」向下滚动完整展示全部 9 款核心（含 `N64 · Mupen64Plus-Next`、`PSP · PPSSPP`）与「系统 BIOS · 无需」徽标，标准 `am instrument`（`OK (10 tests)`）与 Release APK 冷启动界面（9 核心引导页）均抓图核验通过。

## FBNeo 联机复核（2026-12-28）

使用 `sf2` 和 `sfa2` 分别跑通主客机 Slint 与 QUIC 实核流程。检查自动匹配、暂停恢复、重开、退出及个人存档隔离。客机本地默认键盘位于第一个端口，联机座位通常是 2P。街机模式将本地数字输入用于唯一获分配的网络座位，屏蔽服务和测试开关。两台物理设备上的手柄体验待验收。

## 桌面多核心联机复核（2026-12-28）

Slint 渲染用例覆盖四种新增平台的房主页面和客机缺少 SNES 卡带的提示。Snes9x、Genesis Plus GX（房主 .md、客机 .gen 分别验收）、Beetle PCE 与 Stella 2014 均通过本机双端大厅实核测试，覆盖建房、匹配、开局、暂停恢复、再来一局和退出。跨设备显示、手柄映射与音画体验待实机验收。

## 桌面联机大厅复核（2026-12-28）

- 使用软件渲染器检查空大厅、附近房间列表、缺少本地文件及房主开房状态。调整邀请码提示和输入框间距，保持「加入房间」与输入区相邻。列表使用测试端点，网络发现另行实测。
- `ui_tests netplay` 3 项通过。真实 FCEUmm 客机用例在库中额外放入另一款 NES 游戏，断言入房前没有预选游戏，房主批准后命中正确游戏 ID，并完成双方准备、开局和离房。

## Android 多核心 UI、多布局虚拟按键与横竖屏复测（2026-12-28）

- **全 7 核心多平台界面与触控布局逐帧实测**：在 `RetroBoxA0` 写入横跨 NES/GB/GBC/GBA/PCE/Atari 2600/WS/NGP 的 8 款合成游戏后核验：
  1. **多平台图标与卡片变体**：游戏库卡片、首页缩略条、「按平台进入」胶囊与详情抽屉均准确展示 `NES`、`GB`、`GBC`、`GBA`、`PCE`、`2600`、`WSC`、`NGPC` 矢量轮廓及徽标，`GB/C` 胶囊点击过滤、详情抽屉核心名（如 `mGBA`、`Beetle PCE`）与设置「核心与 BIOS」7 核心滚动清单无遮挡无省略号。
  2. **多布局肩键与菱形键排布校核**：将 `Layout 2`（PCE/WS）右动作菱形圆心收紧至 `cx = width - 1.35 * unit`、`r = 0.75 * unit`，保证最窄 `5.8 * unit` 竖屏下西侧 `Y` 键与十字键之间仍有 `≥ 0.2 * unit` 安全间隙；实测 GBA（`L`/`R`）与 PCE/WSC（`L`/`R` + `X/Y/B/A`）在横屏 `2160×1080` 与竖屏 `1080×2160` 均清晰显示于视口下方，与顶部状态胶囊及游戏画面零交叠，且标准 `landscapeP1` 仪器回归零影响（`OK (1 test)`）。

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

## 桌面 Wii U 图形包

图形包滚动区与页脚分离，列表收缩时校正滚动量，页脚展示当前选项。760×480 回归覆盖末行及收起后首行点击。着色器和预设合并，插帧提示 Beta，不支持联机的游戏跳过详情联机行。Wii U 暂停入口显示「图形包 / 核心选项」，直接打开当前游戏的折叠树。启动工作线程读取分组，展开和搜索不访问磁盘。Wii U 性能面板只列实际核心帧尺寸，超分单独显示。仅 Wii U 创建第六个分类按钮，避免隐藏按钮占用其他平台的搜索栏空间。回归覆盖鼠标命中音频分类、手柄从全部向左进入图形包再向右返回。调节期间合并重复输入，工作线程保存后只更新对应行。待实机复测长预设名称及自定义图形包覆盖效果。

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

### 画面面板色彩回归

新增三行颜色控制。检查插帧提示随插帧行显示，PSP 和 PS2 / PSV 特有设置保持原顺序。键盘或手柄从末行返回前两行时，滚动区回到顶部，确保着色器预设左右按钮仍可点击。桌面测试覆盖三项调节与应用、PSP 末行重置后鼠标切换预设。移动端测试覆盖普通与 PSP 行映射、原图保护和恢复继承。
