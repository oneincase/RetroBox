# RetroBox 开工状态 v1.0

## v0.3.9 网格滚动视差修复（2026-12-22）

- 用户反馈滚动易"滚过头"出现空白：窗口行用（row-index - 窗口起点）
  相对定位，窗口起点跳变时行瞬移而滚动位置未补偿 → 视口对不上空白。
- 修复：行改**绝对行号定位**（row-index × 312），窗口滑动只填充新行
  不移动已有行；content-y 双向绑定（滚动状态由 Flickable 自管）；
  回调拆分——焦点移动（focus-grid-row）补窗+滚动跟随到焦点行，
  滚轮/触摸（grid-viewport-changed）仅补窗不抢占。
- cargo test 86 通过 0 失败。

## v0.4.0 全平台自动封面（2026-12-22）

- 家用机平台自动封面升级为**哈希匹配**：ROM 文件 md5 → libretro-database
  的 No-Intro DAT（按平台懒下载：GBA 1MB / NES 3.2MB / SNES 0.9MB /
  MD 0.8MB / PCE 0.1MB / NDS 约 20MB，本地缓存常驻）→ 规范全名 →
  libretro-thumbnails 盒图，并写回真实全名标题。gb 额外尝试 GBC DAT、
  nes 额外尝试 FDS DAT。
- 分层策略：哈希查 DAT（原版 dump 命中率高）→ 文件名直试 → 兜底卡带；
  未命中不写任何数据（下次启动重试）。md5 新增 md-5 crate。
- 已知边界：汉化/魔改 ROM 的哈希不在 No-Intro 原版 DAT 中（如实不命中，
  显示兜底卡带）；街机（MAME XML 映射）与哈希命中的原版家用机 ROM
  均自动获取。cargo test 86 通过 0 失败（+1 DAT 解析单测）。

## v0.3.8 自适应布局与收藏完善（2026-12-22）

- 窗口最小尺寸 1000×620（Window min-width/min-height）。
- 首页整体可垂直滚动；最近游玩轮播与「按平台进入」行可水平滚动
  （超出不再被裁死）。
- 游戏库/收藏网格列数自适应窗口宽度（3-12 列，changed width 回调
  grid-rechunk 重分块，焦点随扁平索引保持），行内卡片水平居中
  （margin 随列数与窗口宽计算）。
- 收藏功能收尾：独立页复用自适应网格、空态引导、卡片/首页/网格三处
  Y 键切换收藏、切换后单行增量刷新。
- cargo test 85 通过 0 失败。

## v0.3.7 melonDS 换卡崩溃防护（2026-12-22）

- 用户换 NDS ROM 后点击新游戏闪退，崩溃报告栈定位：
  NDSCart_SRAMManager::Setup→fwrite(NULL)——新卡带（不同 game_id）
  被重复加载进活着的 melonDS 核心，其内部存档文件句柄失效。
- 修复：Runtime 增加每平台已装载游戏追踪；parked_unload 核心
  （melonDS）已装载其它游戏时，换卡请求拒绝并以错误横幅提示
  （需重启应用再选其它 NDS 游戏），同游戏驻留续玩不受影响。
- 卸载时同步清装载记录（非驻留平台）。cargo test 85 通过 0 失败。
- 诚实的限制：melonDS 核心无法安全卸载/换卡是上游缺陷（进程内
  核心无法隔离崩溃），彻底解决需评估核心进程外化，已属后续架构项。

## v0.3.6 点击递归栈溢出修复（2026-12-22，macOS 崩溃报告定位）

- 用户点 GBA 闪退，macOS .ips 崩溃报告栈实锤：show_load_error 无限
  递归——点击卡片 → launch-library-game 失败 → set_load_error 属性
  同步级联 → 点击回调再次同步触发 → launch → 失败 → set……直至
  主线程栈溢出 abort。
- 修复：show_load_error 改为 invoke_from_event_loop 异步投递属性
  （同步 set 的属性级联不再嵌套在点击调用栈内，结构上杜绝递归）+
  同文本 1 秒幂等去重；横幅依旧 3 秒自动消失。
- cargo test 85 通过 0 失败。

## v0.3.5 栈溢出闪退修复（2026-12-22）

- 根因：窗口模型每次无条件 set 新 ModelRc → 触发卡片重实例化 →
  Flickable content-y 重赋值 → changed 回调同步嵌套回
  apply_grid_window → 无限同步递归 → 主线程栈溢出（NDS 会话中切
  游戏库时必现）。
- 修复三件套：窗口内容与当前一致时跳过模型替换（切断反馈）；
  GRID_WINDOW_UPDATING 重入守卫（递归入口直接返回）；移除
  content-y 单向绑定（Flickable 自管滚动位置）。
- 压测：60 秒自动页面轮换（715 行模型 + 封面抓取并行），0 溢出
  0 panic，切页 40-82µs，空闲 CPU 0.8%。
- 用户数据说明：GBA 启动失败系改名 zip（已见文件头 PK），换正确
  ROM 并重新扫描即可；启动失败走红色横幅不会闪退。

## v0.3.4 对齐/分类/启动修复（2026-12-22）

- 头部三区竖直居中重排（品牌/导航/状态行绝对定位与精确定宽），
  导航胶囊组水平精确居中；Rust 侧移除空标签的「全部」芯片条目
  （此前渲染出空白分类，静态「全部」芯片保留）。
- NDS/GBA 启动失败诊断（launch probe 复现真实链路）：均为数据问题
  而非核心问题——NDS 条目路径过期（外部盘目录已变 zip）、GBA 文件
  实为改名 zip（文件头 PK）。家用机弱校验新增归档魔数排除，改名
  压缩包不再入库；启动失败改为页面顶部红色横幅可见（文件不存在
  给出明确指引），不再静默吞掉。
- BIOS 播种 dev 回退：cargo run 无 Resources 目录时从
  prototype/macos/freebios 播种 bios7/bios9（此前开发模式 NDS 永远
  缺 BIOS）；BIOS 目录配置损坏（bio 截断）由播种兜底。
- cargo test 85 通过 0 失败（+7 平台校验/启动探针）。

## v0.3.3 崩溃修复（2026-12-22）

- 修复窗口化网格的 panic：行数 ≤ 窗口时 clamp 参数反转（min>max），
  进收藏空态/任何少行页面必崩。窗口起点抽为纯函数 grid_window_start
  并加边界回归测试（0/1/3/14/15/16/522 行 × 越界焦点全组合）。
- 回归验证：自动页面循环（含 0 行收藏态）跑满 30 秒零崩溃；
  cargo test 78 通过 0 失败。

## UI v0.3.2：虚拟化网格与切页性能根治（2026-12-22）

- 实测定位：切页 500ms（debug 属性求值慢）+ 进游戏库 8.6 秒（520 张
  卡片全量实例化 + UI 线程急切解码大图）。
- 游戏库网格改为【窗口化虚拟滚动】：Flickable + 仅实例化视口 ±2 行
  （14 行窗口模型），焦点移动/滚轮滚动经回调自动补窗，绝对定位无跳变。
- 封面解码移入后台线程（image crate，320 宽 SharedPixelBuffer 可跨
  线程），按路径全局缓存 + 4 路并行冷解码；UI 线程仅包装。
- 刷新请求在飞行合并 + 待处理补跑；内容未变化时跳过模型替换。
- dev 构建加 opt-level（依赖 3 档 / 本 crate 1 档）：切页 500ms →
  实测 40-74µs 处理耗时；游戏库后台构建冷 715ms / 热 36-52ms。
- cargo test 77 通过 0 失败。

## UI v0.3.1 交互缺陷修复（2026-12-22）

- 游戏库平台分类缺失（模型未填充）、切平台后空列表（收藏过滤残留）、
  点街机卡死（520 张 PNG 在 UI 线程急切解码）、导航胶囊跳动（字重
  变化回流）、窗口不可自适应（固定尺寸声明）——全部修复，详见提交
  5e4124f / fc7d488。
- 封面洪峰期卡死的根治：解码结果全局缓存（按路径只解码一次，与 UI
  模型共享同一份像素）+ 4 路并行冷解码 + 内容未变化时跳过模型替换
  （避免 500+ 卡片重实例化）+ 元数据工作线程池（上限 4）。
- UI 线程纪律写入 AGENTS.md 作为长期硬性红线。

## 自动在线封面（2026-12-22 完成）

- 零配置自动封面：未配置自建元数据服务时，默认启用内置公共源。街机经
  libretro-database 的 MAME 2003-Plus XML（4858 条 rom 名→全名映射，
  首次自动下载 19MB 到 cover-cache/mame-titles.xml 并常驻内存）取全名，
  从 libretro-thumbnails/MAME 抓盒图；七个家用机平台按文件名直试对应
  仓库；`RETROBOX_METADATA_AUTO=off` 关闭。
- 复用既有队列（后台线程/250ms 限速/重试/原子缓存/TTL）；自动模式跳过
  已有旁路封面的条目，不覆盖用户素材；街机全名标题随封面一并入库。
- 修复两个真实缺陷：522 并发线程竞速下载 XML（get_or_init 串行化）；
  封面 URL 缺 /master 分支段导致 404（含旧缓存自愈逻辑）。
- 实测：真实游戏库（522 条）后台抓取正常，封面 PNG（512×732）与全名
  标题持续入库；默认 cargo test 77 通过 0 失败（+3 自动封面单测）。

## UI v0.3：Steam 大屏模式重构（2026-12-22 完成）

- 壳层改为 64px 顶部导航 + 全屏内容 + 44px 底部按键提示的三段式布局，
  移除左侧常驻边栏；Design Tokens 收敛到 Slint Theme 全局。
- 键盘与手柄（gilrs UI 通道，180ms 连发）共用 nav() 分发：方向移动、
  A 确认、B 返回、X/Y 快捷、LB/RB(Q/E) 切页、LT/RT(1/2) 平台、
  M 菜单抽屉；文本编辑态仅 Esc 退出，避免劫持输入。
- 首页轮播 + Hero 绑定真实字段（上次游玩时间、探测所得即时存档数）、
  按平台进入（真实计数）；无封面游戏渲染平台渐变 + 卡带/基板轮廓兜底。
- 游戏库平台芯片动态读取 platforms::PROFILES（含 PCE/ARCADE），
  扫描进度徽章（扫描中 N / M）；收藏升为一级页。
- 设置改为 6 分类双栏；配对码与 IP 配对拆卡修复重叠；BIOS 一行状态 +
  可展开逐文件字节数/SHA-256 校验详情。
- 全部既有回调（启动/存档/同步/配对/BIOS 目录/双语切换）保留；
  cargo test 74 通过 0 失败。

## 街机核心支持（2026-12-22 完成）

- **画面旋转已支持**：竖屏街机游戏经 SET_ROTATION（命令号 1，逆时针 90 度步进）
  转正显示（1943/19XX 竖屏、WOF 横屏实测方向全部正确）。
- 平台从七个扩展到八个：新增 `arcade`（FBNeo 默认核心 + mame2003_plus 备选）。
- 街机 ROM 为 MAME 命名 zip/7z 归档，平台表归档校验器识别两种魔数；用户 772 个
  .7z 游戏集（/Volumes/bit2t/oldgame/街机）经 FBNeo 实测 19xx/altbeast/3wonders/
  wof 四个游戏全链路通过（加载→av_info→帧→音频→即时存档往返）。
- 修复前端三个真实缺陷（全部为多核心通用问题）：
  1. **Libretro 命令号错误**：GET_VARIABLE_UPDATE/SET_CORE_OPTIONS/GET_CORE_OPTIONS_VERSION
     等常量与 libretro.h 权威值不符（34→17、55→53、58→52、98→67）。旧代码把
     34 号命令误当 GET_VARIABLE_UPDATE 回写，实际写入了另一个命令的只读指针
     （snes9x SIGBUS 的真正根因）；GET_CAN_DUPE 恢复写 true（Gambatte 视为硬性要求）。
  2. **核心选项框架缺失**：实现 GET_CORE_OPTIONS_VERSION + SET_CORE_OPTIONS_V2/V1
     注册应答（存默认值供 GET_VARIABLE），mame2003 等把全部行为参数挂在核心选项
     上的核心不再零初始化（修复其 sample_rate=0 无声）。
  3. **日志接口缺失**：mame2003 存在不带判空的 log_cb 调用，GET_LOG_INTERFACE
     返回 false 会跳空指针崩溃。新增 C shim（src/log_shim.c + build.rs，Rust 无法
     定义可变参数 extern 函数），核心日志现输出到 stderr 便于调试。
- mame2003_plus_libretro.dylib 构建成功（zip-only，作 .zip romset 备选核心）；
  FBNeo 构建成功（zip+7z，默认核心）。
- 验证：默认 cargo test 72 通过 / 0 失败；八平台真实核心集成测试全绿
  （含 NES 回归与街机双核心）；GB/GBA/SNES/MD/PCE 开源 ROM 回归通过。

## 多核心适配（EMU-004，2026-12-21 完成）

- 平台从 NES、NDS 扩展到七个 S 级平台：新增 GB/GBC（Gambatte）、GBA（mGBA）、
  SNES（Snes9x）、Mega Drive（Genesis Plus GX）、PC Engine（Beetle PCE）。
- 平台差异收敛到 `src/platforms.rs` 平台档案表：扩展名、默认核心、环境变量、
  ROM 头校验、采样率回退和能力标志的单一事实来源。
- 适配器平台无关化并接入 `retro_get_system_av_info`：音频采样率不再硬编码，
  帧格式支持 XRGB8888 与 RGB565（snes9x 实际输出 RGB565）。
- 核心改为惰性加载（环境变量 → App Resources → 开发仓 prototype/macos/），
  启动时缺失核心不再阻断。
- `scripts/build-cores.sh` 可从上游源码编译全部核心（含 zlib 与新版 clang 的
  兼容补丁）；`build-macos.sh` 打包全部核心；许可证矩阵入册 THIRD_PARTY.md。
- 项目以 GPL-3.0 开源（根目录 LICENSE、README），定位非商业：应用源码不含
  核心代码，核心由用户从上游自行构建；Snes9x 与 Genesis Plus GX 的非商业
  许可允许本项目分发（LEGAL-001 已按非商业定位解决，商业发行需换核心）。
- 验证：默认 `cargo test` 72 通过 / 0 失败；GB/GBA/SNES/MD/PCE 五个新平台以
  开源 homebrew ROM（240p/144p Test Suite、Space Rescue Squad Demo、gentest、
  PCEngine_TestRoms）跑通真实核心集成测试并导出渲染帧人工确认；NES 以开源
  MDFourier ROM 回归通过；六平台画面几何全部正确（GB 160×144、GBA 240×160、
  SNES 256×224 等），无花屏。melonDS 真机回归待用户 ROM 就位后执行
  （need_fullpath 改为按 ABI 规范只传路径）。

## 已完成的第一条垂直切片

- 新增 `EmulatorCore` 统一接口
- 新增 `DemoCore` 原型核心
- 当前保存即时存档改为调用 `serialize_state()`
- 增加核心状态恢复测试
- 保留本地存档、WebDAV、加密、配对和双语界面
- 已加入真实 Libretro NES 动态核心适配器，支持合法 iNES ROM 加载、XRGB8888 视频帧、双声道 int16 音频、Joypad 输入和核心即时存档。核心动态库由用户通过环境变量提供。
- 已接入 wgpu 纹理上传、cpal 音频输出、rfd ROM 文件选择器、16ms 运行循环和 gilrs 手柄轮询。运行时可只配置核心路径，再从游戏库选择合法 ROM。
- 已完成 NES ROM 扫描、SHA-256 游戏库索引、真实启动/退出、即时存档读取，并新增真实 FCEUmm 集成测试。
- 已将索引接入 Slint 可滚动游戏卡片，支持搜索、封面旁车文件和按 `game_id` 启动。
- 已增加封面缓存、NES 平台识别、收藏切换、最近游玩时间、平台筛选和最近排序，并有单元测试与目录集成测试。
- 已接入可配置在线元数据客户端和后台封面下载队列，支持重试、原子缓存、离线回退，主页最近游戏改为真实动态数据。
- 已补充 `MetadataAdapter` 服务适配器接口、Bearer/API-Key 鉴权、请求间隔限流和 TTL 元数据缓存，并增加过期刷新测试。
- 已加入 Android Keystore JNI 桥接、AES-GCM Java 实现、APK 接入说明和 Android instrumentation 测试骨架。
- 已补齐最小 Android Gradle APK 宿主、MainActivity、Manifest、JNI bridge 打包路径和三项 instrumentation 测试。
- 已新增跨平台 `CredentialStore`，接入 keyring 系统后端和环境变量迁移逻辑，覆盖桌面安全存储并为 Android Keystore、iOS Keychain 保留同一接口。

## macOS 同步与游戏回归

- 默认测试通过 34 项，另有 4 项需要指定环境。单独执行了 macOS 钥匙串读写删除、双钥匙串条目配对和 NDS 运行时测试。
- SYNC-007 已用本机 HTTP 测试服务验证两个独立数据目录的加密传输、错误密钥、401、离线、冲突备份和 412 并发更新。实际自托管 HTTPS WebDAV 服务待验收。
- SYNC-008 已接入 macOS 手动 IPv4 地址和六位码配对，验证了回环连接、过期、取消、错误码和单次使用。两台物理设备互联待验收。
- 《炸弹人1》和《王国之心 358/2 天》的存档分别完成加密传输和字节比对。使用原始存档恢复后各运行 300 帧，音频峰值分别为 15424 和 14240。最新版 GUI 截图确认《炸弹人1》进入标题画面。

## 待完成

1. 在两台实体 Mac 上完成局域网配对、真实 WebDAV 同步和冲突恢复验收。
2. 实现 SYNC-009 设备移除与密钥轮换，并提供旧密文迁移流程。
3. 补充移动平台凭据存储、配对和运行时真机验收。
4. 完善手柄映射和运行循环时钟（音频时钟驱动 pacing，AUDIO-003），继续拆分 Slint 页面组件。
5. SRAM 电池存档（retro_get_memory，建议新增 SAVE-004）：GB/GBA 用户预期卡带存档持久化，当前只有即时存档。
6. melonDS 真机回归（适配器 need_fullpath 行为变更后，用用户自有 NDS ROM 复跑 nds_runtime）。
