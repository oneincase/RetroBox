# RetroBox Agent 工作规范

Rust + Slint 跨平台复古游戏模拟器。桌面应用与集成测试在 `crates/retrobox-app/`（其余服务 crate 在 `crates/`），核心/打包脚本在 `prototype/scripts/`，规划、设计与状态文档在 `docs/`。在本仓库工作时必须遵守以下规则。

## 提交规范

### 提交信息格式

```text
类型(范围): 中文主题

正文：说明动机、变更要点与验证结果
```

- 类型取值：`feat` / `fix` / `refactor` / `test` / `docs` / `chore` / `perf` / `build`
- 范围使用 backlog 模块名：`sync`、`ui`、`lib`、`emu`、`save`、`plat`、`qa`、`ops`、`crypto`、`credentials`、`metadata`、`pairing`
- 涉及 backlog 任务时在正文中引用任务 ID（如 `SYNC-009`）
- 示例：`feat(sync): SYNC-009 设备移除与密钥轮换`

### 提交粒度

- 一个 backlog 任务（或一个完整逻辑单元）对应一次提交，不把多个任务混入同一提交
- 代码变更与其对应的文档更新放在同一个提交内
- 提交前 `git status` 必须干净，不残留未跟踪产物

### 提交前验证

- 修改 `crates/` 或构建脚本后必须运行 `cargo test`，默认测试全部通过才可提交
- 提交信息正文记录实际验证结果（通过/失败/忽略数量）
- 需要指定环境的测试（NES/NDS 核心、macOS 钥匙串）保持 `ignored` 状态，不得为了凑通过数而删除或篡改
- 文档中引用的测试数字必须来自当次实际运行，不得照抄历史数字

### 版本控制边界（禁止入库）

- 任何 ROM、商业 BIOS、真实密钥、配对码、密码、令牌
- 构建产物：`target/`、`*.dmg`、`*.dylib`（已由 `.gitignore` 排除，不要用 `-f` 强制添加）
- 允许入库的二进制仅限：界面原型设计图（`docs/ui-prototype-*.png`）、README 应用展示截图（`docs/screenshots/*.png`）与 `platforms/macos/freebios/`（开源 BIOS，许可文本随附同目录）

## UI 线程纪律（硬性红线）

Slint 的 UI 线程只允许：属性读写、轻量逻辑、单条 UI 更新。以下操作**一律移入后台线程**，出现即视为缺陷：

- 同步磁盘批量 IO（扫描、哈希、全量 TSV 重写、批量图片读取/解码）
- 任何网络请求（封面抓取、元数据、同步）
- 全量模型重建的高频触发（结果驱动的更新必须**单行增量** `set_row_data`，并做防抖/在飞行合并）
- 无上限的线程生成（并发工作线程必须有池上限）

后台结果回 UI 一律走 `upgrade_in_event_loop` / 事件循环回投。涉及新功能时，先问"这个回调每次执行做多少 IO"再合并代码。

## 页面与弹框设计规范（硬性红线）

- **最多只能一层弹框（禁止多层嵌套弹框，可使用下钻设计）**：任何时候界面上最多只允许存在 1 层模态弹框/浮层，严禁在一个弹框之上再打开第二层模态框（如确认框、二次选择器、子表单弹框）。
- 多步骤创建、筛选、配对、二维码/直连/扫码加入与房间设置等流程优先放入一级页面（如独立导航页签）并用视图下钻（`返回` / 步进切换）承载；若必须以弹框触发（例如游玩态查看房间），打开新浮层前必须先关闭已有同级弹框，或在当前单层弹框内部通过状态切换/下钻完成交互。

## 文档同步规范

### 状态文档随代码演进

- `docs/kickoff-status-v1.0.md` 是唯一进度状态文档：每完成或验收一项能力，必须在同一次提交中更新它
- 完成项写入对应章节，新增待办写入"待完成"列表
- 能力描述必须有对应测试或验收记录支撑，禁止把未验证内容写成已完成（沿用计划文档"不能把原型描述为生产能力"的审计纪律）

### 变更与文档的对应关系

| 变更内容 | 必须同步更新的文档 |
|---|---|
| 新功能/新能力 | `docs/kickoff-status-v1.0.md` + `docs/final-development-plan-v1.0.md` 第 7 节差距表 |
| 结构拆分/重构推进 | `docs/kickoff-status-v1.0.md` + `docs/project-structure-optimization-plan-v1.0.md` |
| backlog 任务完成 | `docs/final-development-backlog-v1.0.md`（`.md` 与 `.csv` 两个版本同步改） |
| 同步/安全行为变化 | `docs/sync-design-v1.0.md` 的已实现章节 |
| 界面结构变化 | `docs/slint-component-spec-v0.4.md` / `docs/ui-audit-and-optimization-v0.4.md` |
| 核心接入或许可变化 | `prototype/CORES.md` / `prototype/NES_CORE.md` / `platforms/macos/THIRD_PARTY.md` |

### 文档版本纪律

- 文档文件名带版本号（如 v1.0、v0.2）；结构性修订时递增版本另存新文件，不覆写旧版本
- 新版本文档必须继承旧版本的全部仍有效的约束，只做增量修改

## 本地 AVD 验证规范（硬性要求）

- 启动本地 Android 模拟器（如 `ANDROID_AVD_HOME="$PWD/target/android-tools/avd"` 下的 `RetroBoxA0`）开展 UI、仪器或核心验证时，**必须显式传入 `-gpu host` 启用宿主硬件 GPU 渲染**（无桌面窗口后台运行使用 `-no-window -gpu host`），并在 AVD `config.ini` 保持 `hw.gpu.enabled = yes` 与 `hw.gpu.mode = host`。
- **禁止使用 `-gpu swiftshader_indirect`、`-gpu software`、`-gpu lavapipe` 等 CPU 软渲染模式**，避免模拟器启动和界面/核心帧呈现过慢。
