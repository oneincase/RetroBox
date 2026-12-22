# Libretro 核心接入（多平台）

原型提供平台无关的 Libretro ABI 适配器（`src/libretro.rs`）。平台差异集中在
`src/platforms.rs` 的 `PlatformProfile` 表：扩展名、默认核心文件、环境变量、
ROM 头校验、采样率回退和能力标志（触摸、驻留卸载）都在这里维护。

## 首发核心矩阵

| 平台 | id | 核心 dylib | 环境变量 | 许可证 |
|---|---|---|---|---|
| NES / FDS | `nes` | fceumm_libretro.dylib | `RETROBOX_NES_CORE` | GPL-2.0 |
| NDS | `nds` | melonds_libretro.dylib | `RETROBOX_NDS_CORE` | GPL-3.0 |
| GB / GBC | `gb` | gambatte_libretro.dylib | `RETROBOX_GB_CORE` | GPL-2.0 |
| GBA | `gba` | mgba_libretro.dylib | `RETROBOX_GBA_CORE` | MPL-2.0 |
| SNES | `snes` | snes9x_libretro.dylib | `RETROBOX_SNES_CORE` | 非商业自定义（本项目非商用，允许分发） |
| Mega Drive | `megadrive` | genesis_plus_gx_libretro.dylib | `RETROBOX_MD_CORE` | 非商业自定义（本项目非商用，允许分发） |
| PC Engine | `pce` | mednafen_pce_libretro.dylib | `RETROBOX_PCE_CORE` | GPL-2.0 |
| 街机 | `arcade` | fbneo_libretro.dylib | `RETROBOX_ARCADE_CORE` | FBNeo 自有许可（非商业） |

街机平台说明：
- ROM 为 MAME 命名的 zip/7z 归档（如 `19xx.7z`），具体游戏由核心按 CRC 匹配，
  无法识别的归档会在启动时被核心拒绝。
- 默认核心 FBNeo 支持 zip 与 7z；备选核心 mame2003_plus（`macos/mame2003_plus_libretro.dylib`，
  覆盖更全的老 MAME 0.78 romset）**仅支持 zip**，用
  `RETROBOX_ARCADE_CORE=/path/to/mame2003_plus_libretro.dylib` 切换。
- Neo Geo 游戏需要 `neogeo.zip` BIOS 集：放入游戏目录或 BIOS 目录。
- 核心选项默认值（采样率、跳帧等）由前端自动注册应答，无需手动配置。

核心动态库由用户自行构建或提供，应用不内置 ROM，也不下载未经授权的游戏文件。
核心路径解析顺序：环境变量 → 打包 App 的 `Resources/` → 开发仓 `prototype/macos/`。

## 从源码构建核心

```bash
./scripts/build-cores.sh            # 全部平台
./scripts/build-cores.sh gambatte   # 单个平台
```

脚本克隆上游仓库到仓库根目录 `cores-src/`（不入库），编译 macOS arm64 动态库并
复制到 `prototype/macos/`。beetle_pce 构建时会自动修补捆绑 zlib 与新版 Xcode clang
的 K&R/fdopen 兼容问题；mgba 使用 CMake `-DBUILD_LIBRETRO=ON` 构建。

## 启动真实核心

准备合法 ROM 后，在 `prototype` 目录执行：

```bash
RETROBOX_GB_CORE=/path/to/gambatte_libretro.dylib \
RETROBOX_GB_ROM=/path/to/owned-game.gb \
cargo run
```

只设置 `RETROBOX_<平台>_ROM` 而核心已在 `prototype/macos/` 或 App Resources 中时，
无需设置核心环境变量。加载失败只显示状态信息，不再阻断应用启动。

启动时应用按平台档案校验 ROM（NES iNES 魔数、GB 任天堂 logo，其余弱校验后交核心
判定），读取 `retro_get_system_av_info` 驱动音频采样率，核心可用 RGB565 或 XRGB8888
帧格式。点击即时存档时调用 `retro_serialize`。

## 集成测试

`tests/multicore_runtime.rs` 对每个平台做真实核心冒烟（加载 → av_info → 帧 →
音频 → 即时存档往返），环境变量 `RETROBOX_<P>_ROM` 门控；`tests/runtime_smoke.rs`
经真实 Runtime 全链路运行并导出画面帧。开源测试 ROM 来源见仓库文档（240p/144p
Test Suite 等），自有游戏 ROM 由用户提供。

## 合法使用边界

各核心均为独立开源模拟器核心（许可证见 `macos/THIRD_PARTY.md`）。用户需自行确认
ROM、BIOS（若核心需要）和相关内容的合法来源。项目只提供加载用户指定文件的接口。

## NDS 桌面会话

macOS 桌面端启动同一可执行文件的 `--retrobox-core-worker` 模式，通过继承的本地套接字传输按键、触摸、画面、音频和即时存档。该模式由前端管理。自动即时存档成功或用户确认放弃后才回收子进程，下一款游戏重新初始化。保存失败可在暂停页重试。进程内运行时仍禁止 melonDS 换卡。卡带 SRAM 持久化与即时存档是两条独立路径。
