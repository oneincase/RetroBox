> Android A0–A5 窗口、搜索、设置与手柄导航见[现行 v0.3](./slint-component-spec-v0.3.md)。
> 桌面游戏库与封面批量移除、最大化圆角、Wii U 图形包分组与超分、汉化包、Mod 管理、预热进度、双摇杆键盘映射、分设备重置、交换确认和平台选择请查阅[现行组件规格](./slint-component-spec-v0.3.md)。
> 当前手动槽与交互请查阅[现行组件规格](./slint-component-spec-v0.3.md)。下文保留历史布局。
> NDS 顶栏和暂停菜单的主/副屏快捷切换见[现行组件规格](./slint-component-spec-v0.3.md)。
>
> ⚠️ 本文描述 v0.2 旧版布局（左侧边栏 + 固定网格）。UI 已于 2026-12-22 重构为 Steam 大屏模式 v0.3（三段式壳层/虚拟化网格/手柄焦点引擎），现行结构以 [`kickoff-status-v1.0.md`](./kickoff-status-v1.0.md) 与 [`crates/retrobox-ui/ui/app.slint`](../crates/retrobox-ui/ui/app.slint) 为准，本文仅作历史参考。
>
> 当前实现补注（v0.4.1；后续已迁入 `crates/retrobox-ui/ui/`）：`components/` 定义主题、卡片、按钮与设置行，`app.slint` 管理焦点、页面、详情与暂停菜单。首页先选中横卡，再点击选中项启动。游戏库单击卡片启动，星标切换收藏，省略号打开详情。游戏库和收藏都用分区 2，焦点按扁平索引移动，刷新以游戏 ID 找回位置。Slint 的 `content-y` 向下滚动时为负。
>
> v0.4.2 桌面布局采用横向大卡、游戏信息与操作、平台入口的顺序。首页方向键依此顺序移动。1280×720 游戏库为五列两行，1000×620 为四列，滚动窗口与焦点共享 `grid-step`。设置页独立返回栏，配对区按本机、配对码、手动 IP、NDS 固件分组。

# v0.2 Slint 原型实现规格

## 1. 原型范围

当前工程位于 `prototype/`，目标是验证页面状态、双语切换、主流程和多端存档同步入口。它不包含真实模拟器核心、ROM 扫描、账号服务或云端传输，所有数据都是演示状态。

运行方式：

```bash
cd prototype
cargo run
```

构建验证：

```bash
cd prototype
cargo check
```

## 2. 组件树

```text
AppWindow
├── NavigationItem × 4
├── FocusButton
├── GameCard
├── HomePage
│   ├── ContinueCard
│   ├── StatusSummary
│   └── RecentGamesRow
├── LibraryPage
│   ├── FilterBar
│   ├── GameGrid
│   └── SelectedGamePanel
├── PlayingPage
│   ├── GameViewport
│   └── PauseOverlay
└── SettingsPage
    ├── PreferenceButtons
    └── SyncStatusCard
```

`crates/retrobox-ui/ui/app.slint` 已完成页面拆分（Phase 2）：组件位于 `crates/retrobox-ui/ui/components/`，页面与浮层位于 `crates/retrobox-ui/ui/pages/`，纯辅助函数位于 `crates/retrobox-ui/ui/state/helpers.slint`（见 [`project-structure-optimization-plan-v1.0.md`](./project-structure-optimization-plan-v1.0.md) Phase 2）。

## 3. 可复用组件契约

### FocusButton

属性：

- `label: string`
- `selected: bool`
- `compact: bool`

回调：

- `clicked`

实现约束：

- 所有主操作都使用该组件或具有相同焦点契约的组件。
- `selected` 同时影响背景、描边和尺寸，不能只改变颜色。
- 桌面最小高度 40 px，移动端触摸目标至少 44 pt。

### GameCard

属性：

- `title: string`
- `platform: string`
- `art-color: color`，正式版替换为图片源
- `selected: bool`

回调：

- `clicked`

实现约束：

- 封面图不得包含界面文字。
- 选中卡片必须有明显外描边。
- 卡片点击只负责选择或发出启动意图，业务层决定是否启动。

### NavigationItem

属性：

- `label: string`
- `glyph: string`
- `active: bool`

回调：

- `clicked`

实现约束：

- active 状态不得只依赖颜色。
- 键盘和手柄焦点顺序与视觉顺序一致。

### SyncStatusCard

正式组件建议属性：

```text
status: enum { local-only, syncing, synced, conflict, failed }
last-sync-time: string
device-name: string
pending-count: int
```

回调：

- `sync-now`
- `open-conflicts`
- `use-local-only`

当前原型先使用 `sync-status: string` 模拟 `synced` 状态。

## 4. 页面状态机

### AppWindow 状态

```text
current-page = home | library | favorites | settings | playing
pause-open = false | true
language = en | zh
sync-status = synced | syncing | conflict | failed
```

### 首页

```text
home.empty
home.scanning
home.ready
home.scan-failed
```

当前原型展示 `home.ready`。正式接入游戏库后，首页必须根据扫描状态切换主卡片：

- `empty` 显示导入游戏
- `scanning` 显示进度和取消
- `ready` 显示继续游戏
- `scan-failed` 显示原因和重试

### 游戏运行

```text
playing.running
playing.paused
playing.save-confirm
playing.exit-confirm
```

暂停菜单不能直接销毁游戏会话。退出前要让业务层判断是否有未同步或未保存变化。

### 存档同步

```text
sync.local-only
sync.queued
sync.syncing
sync.synced
sync.conflict
sync.failed
```

用户在 `conflict` 状态下必须选择：保留本地、使用云端、另存副本。覆盖前先生成备份。

## 5. 页面交互流程

### 流程 A，首次启动

```text
启动
 → 检查本地库
 → 无库时进入 home.empty
 → 点击导入游戏
 → 授权文件夹
 → 显示 home.scanning
 → 完成后进入 home.ready
```

### 流程 B，继续游戏

```text
首页
 → 选中继续游戏
 → 检查本地存档和云端状态
 → 无冲突直接启动
 → 有云端新版本显示存档选择对话框
 → 进入 playing.running
```

### 流程 C，暂停和保存

```text
playing.running
 → 菜单键
 → playing.paused
 → 保存即时存档
 → 本地原子写入
 → 加入同步队列
 → 返回 playing.running
```

### 流程 D，同步冲突

```text
启动游戏
 → 发现云端与本地都更新
 → SaveConflictDialog
 → 保留本地 / 使用云端 / 另存副本
 → 生成备份
 → 更新 sync-status
 → 继续启动
```

### 流程 E，中英文切换

```text
任意页面
 → 点击语言按钮
 → is-english 切换
 → 所有 tx(en, zh) 文案立即刷新
 → 保留当前页面和焦点
```

正式版不建议在每个控件内手写 `tx()`。应由 Rust 提供当前语言和词条模型，Slint 只绑定已经本地化的字符串。

## 6. 双语实现方案

### 原型阶段

当前使用 Slint 函数：

```slint
function tx(en: string, zh: string) -> string {
    return is-english ? en : zh;
}
```

优点是无需引入外部资源即可验证布局和切换。缺点是文案与组件耦合，不能满足正式翻译流程。

### 正式实现

建议使用 Rust 侧词条表：

```rust
struct TranslationCatalog {
    language: Language,
    entries: HashMap<String, SharedString>,
}
```

组件只接收：

```slint
in property <string> title;
```

要求：

- 中文和英文都要有完整词条。
- 文案不得嵌入图片。
- 语言切换后保留页面、焦点和滚动位置。
- 字体由平台提供，必要时为中文设置字体回退链。
- 需要为长中文、英文长词和数字混排做最小宽度测试。

## 7. 多端同步在界面的落点

| 位置 | 展示内容 | 操作 |
|---|---|---|
| 首页顶部状态 | 云端已同步、同步中、存在冲突 | 点击进入同步设置 |
| 游戏详情 | 单游戏存档状态和最近同步时间 | 立即同步、查看冲突 |
| 启动前 | 云端版本较新或冲突 | 使用云端、保留本地、稍后处理 |
| 暂停菜单 | 当前存档槽位和同步队列状态 | 保存并同步 |
| 设置页 | 账号、设备、最近同步、同步方式 | 立即同步、仅本地、设备管理 |

## 8. 直接实现顺序

1. ~~把 `crates/retrobox-ui/ui/app.slint` 拆成 `components/` 和 `pages/`~~（已在 Phase 2 完成：拆出 `pages/` 与 `state/helpers.slint`）。
2. 先完成 UI-006、UI-007、UI-008，再接入真实游戏库。
3. 把首页四种状态接到 `GameLibraryState`。
4. 把 `sync-status` 字符串替换为枚举和 `SyncStatusCard`。
5. 添加 `SaveConflictDialog`，再实现本地文件夹 provider。
6. 将 `tx()` 替换成 Rust 词条表。
7. 为 1280×720 桌面和移动横屏分别建立截图回归。

## 9. 当前原型的明确限制

- 游戏封面使用颜色块和符号占位，不接真实图片。
- 模拟器画面已接入统一显示管线（见 kickoff-status v0.5.0）：游戏页画面矩形由 Rust 侧几何计算（`display-w`/`display-h` 属性），暂停菜单「画面与着色器」面板提供应用范围、预设、比例、倍率、采样、滤镜强度、裁剪与恢复继承，按住 X 对照原图；wgpu compute 离屏处理 + CPU 回退双路径。
- “立即同步”只改变本地演示状态，不执行网络操作。
- 收藏页和搜索按钮是交互占位，尚未实现数据过滤。
- 当前工程只用 `cargo check` 验证编译，尚未接入 CI 和真实设备构建。

## 10. 平台筛选条横向滚动布局（v0.5.56，取代 v0.5.10 收纳布局）

- `HeaderPill` 只保留统一胶囊形态：平台标签始终使用 17px 完整文字，不再有 `compact` 小字状态；仅在极端超长文本时以省略号兜底。
- `AppWindow` 的平台筛选条为单行横向 `Flickable`：圆角外条随窗口宽度伸缩，「全部」宽 104px、平台标签等宽 88px、间距 8px，两端为 LT/RT 徽标与右侧「名称 · N」排序入口留出空间，互不重叠。
- `chip-index` 指向的焦点标签通过 `scroll-to` 滚入可视区并尽量居中（贴近首尾时收敛到边界）。首次创建游戏库筛选条、已选平台时重新进入游戏库以及窗口尺寸变化，都会重新定位到该标签。
- 还有隐藏标签的一侧显示渐隐提示，提示条可继续滚动；标签区支持鼠标拖拽、触摸横滑与滚轮/触控板横向滚动。点击标签、LT/RT 切换以及键盘/手柄左右移动焦点的原有索引行为保持不变。

## PSP 画面设置补充（v0.5.47）

PSP 平台或 PSP 单游戏范围在内部渲染与恢复继承之间插入各向异性过滤、纹理放大及 MSAA。面板行数驱动方向键边界、鼠标操作与行高。核心设置保存为草稿，应用后下次打开游戏生效。顶部展示当前后端、实际源帧宽高和显示倍率。显示区域仍用逻辑尺寸，PSP 帧处理保留 Retina 像素密度上限内的源图细节。

### GfxOverlay 色彩设置补充

「恢复继承」前依次显示饱和度、对比度和伽马。前两项范围 0%～200%，每步 5 个百分点，默认 100%。伽马范围 0.50～2.00，每步 0.05，默认 1.00。全局、平台、游戏均支持预览、取消和应用。按住原图对照键时停用手动调节，保留显示器色彩补偿。

桌面通常有 15 行，PSP 有 18 行，PS2 和 PSV 有 16 行。Android 通常有 12 行，PSP 有 15 行。恢复继承始终位于末行。
