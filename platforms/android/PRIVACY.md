# RetroBox Android 隐私声明、许可与兼容性说明

适用于 RetroBox Android ARM64（`com.retrobox` / `minSdk 26` / `targetSdk 35`）。

## 1. 数据收集与隐私边界

- **本地离线优先，无统计与广告**：RetroBox Android 版不包含广告 SDK、行为埋点、崩溃遥测上传或账户注册服务。所有游戏导入、游玩与存档管理均可完全离线完成。
- **用户文件与游戏内容**：通过系统文件选择器（SAF `OPEN_DOCUMENT`）选择的文件仅一次性流式复制到应用私有目录 `files/`，不申请全盘存储权限（无 `READ_EXTERNAL_STORAGE` / `MANAGE_EXTERNAL_STORAGE` 声明），不持久化来源 URI 授权，也不在未确认情况下自动扫描或上传外部目录。
- **ROM 与 BIOS 声明**：安装包不包含任何商业游戏 ROM 或主机 BIOS。ROM 文件与游戏封面始终仅保存在本机应用私有目录，**绝不上传至 WebDAV 或任何远端服务器**。
- **系统备份与设备迁移隔离**：`AndroidManifest.xml` 显式关闭 `android:allowBackup="false"`，并通过 `backup_rules.xml` 与 `data_extraction_rules.xml` 排除应用私有文件、数据库、偏好设置、设备保护存储与外部私有目录进入云备份或设备迁移。
- **安全凭据存储**：桌面配对密钥与 WebDAV 账户信息使用系统 `AndroidKeyStore`（AES-256-GCM）加密后存储在应用私有偏好中；相关敏感输入窗口通过 `FLAG_SECURE` 禁止系统截屏与近期任务缩略图泄漏，不保存表单缓存状态。
- **网络权限用途**：`android.permission.INTERNET`、`ACCESS_WIFI_STATE` 与 `CHANGE_WIFI_MULTICAST_STATE` 仅在用户主动触发「加入桌面配对」（局域网 SPAKE2，端口 47120）、「WebDAV 配置 / 存档同步」（仅接受用户明确提供的 `https://` 地址）或「局域网联机（LAN Netplay）」（mDNS `_retrobox._udp.local.` 与 QUIC 对等连接，枚举并仅绑定本机局域网接口）时使用；应用不会后台静默连接第三方服务器。

## 2. 兼容范围与支持说明

- **架构与系统要求**：仅提供 `arm64-v8a` 原生构建（通过 16 KiB 与 4 KiB 页对齐静态校验），要求 Android 8.0（API 26）及以上，推荐 Android 10–15 ARM64 设备。
- **本轮支持平台与核心**：
  - 全包内置 **21 款 ARM64 核心**（覆盖 **23 大平台及变体**；除 Arcade / PS1 / NDS / PSP / Sega CD / Saturn / PC-FX / Dreamcast / GameCube / 3DS 支持最高 2–4 GiB 流式导入外单文件上限 128 MiB）：
    - NES / Famicom（`.nes/.fds/.unf/.unif`）：`libfceumm_libretro.so`（固定提交 `e13f3b0210`，GPL-2.0）
    - Game Boy / Game Boy Color（`.gb/.gbc`）：`libgambatte_libretro.so`（固定提交 `5ab5012179`，GPL-2.0）
    - Game Boy Advance（`.gba`）：`libmgba_libretro.so`（固定提交 `0756cfb071`，MPL-2.0）
    - Super Nintendo（`.sfc/.smc/.swc/.fig`）：`libsnes9x_libretro.so`（固定提交 `af870e0e46`，Snes9x 非商业开源自定义许可，在 RetroBox 非商业 GPL-3.0 定位下分发）
    - Mega Drive / Sega CD / Master System / Game Gear（`.md/.gen/.smd/.bin`、`.cue/.chd/.m3u`、`.sms`、`.gg`）：`libgenesis_plus_gx_libretro.so`（固定提交 `5d0164bc3f`，Genesis Plus GX 非商业开源自定义许可；Sega CD 需用户自备 BIOS）
    - Sega 32X（`.32x`）：`libpicodrive_libretro.so`（固定提交 `dbdec26359`，PicoDrive 非商业开源自定义许可）
    - Sega Saturn（`.cue/.chd/.ccd/.toc/.m3u`）：`libmednafen_saturn_libretro.so`（固定提交 `863e8760cc`，GPL-2.0；需用户自备 Saturn BIOS）
    - PC Engine（`.pce` HuCard）：`libmednafen_pce_libretro.so`（固定提交 `5cafa6cdf0`，GPL-2.0）
    - PC-FX（`.cue/.chd/.ccd/.toc/.m3u`）：`libmednafen_pcfx_libretro.so`（固定提交 `c1650bad5f`，GPL-2.0；需用户自备 `pcfx.rom`）
    - Atari 2600（`.a26/.mvc`）：`libstella2014_libretro.so`（固定提交 `7d1361e407`，GPL-2.0）
    - WonderSwan / Color（`.ws/.wsc/.pc2`）：`libmednafen_wswan_libretro.so`（固定提交 `77d26500ac`，GPL-2.0）
    - Neo Geo Pocket / Color（`.ngp/.ngc/.ngpc/.npc`）：`libmednafen_ngp_libretro.so`（固定提交 `a50d5ac288`，GPL-2.0）
    - Arcade 街机（`.zip/.7z`）：`libfbneo_libretro.so`（固定提交 `a559778bdc`，FBNeo 非商业开源自定义许可 + `fbneo-neomahjong-dip-offset.patch`）与 `libmame2003_plus_libretro.so`（固定提交 `d8f78d701e`，MAME 开源自定义许可，支持 CHD）
    - Nintendo 64（`.z64/.n64/.v64/.u1`）：`libmupen64plus_next_libretro.so`（固定提交 `8623e490a8`，GPL-2.0，GLES 3.0 硬件渲染 + HLE 启动）
    - PlayStation（`.cue/.img/.mdf/.ecm/.chd/.zip`）：`libpcsx_rearmed_libretro.so`（固定提交 `e18c574694`，GPL-3.0，ARM64 Dynarec + NEON + HLE BIOS）
    - Nintendo DS（`.nds/.dsi`）：`libmelonds_libretro.so`（固定提交 `e67278ed38`，GPL-3.0，ARM64 JIT + 双屏布局切换 + 触屏触控笔 + 随包洁净开源 BSD-2-Clause `freebios` `bios7.bin`/`bios9.bin`）
    - PlayStation Portable（`.iso/.cso/.pbp/.elf`）：`libppsspp_libretro.so`（固定提交 `7b4ddb426b`，GPL-2.0-or-later，GLES 3.0 / Vulkan 硬件渲染 + 随包开源 `PPSSPP/assets`）
    - Dreamcast（`.gdi/.cdi/.lst/.cue/.chd/.m3u`）：`libflycast_libretro.so`（固定提交 `b515623c6a`，GPL-2.0，GLES 3.0 / Vulkan 硬件渲染）
    - GameCube（`.iso/.gcm/.rvz/.ciso/.wia/.gcz/.wbfs/.tgc/.dol`）：`libdolphin_libretro.so`（固定提交 `d53ba41be2`，GPL-2.0-or-later，GLES 3.0 / Vulkan 硬件渲染 + 随包 `dolphin-emu/Sys/` 资源）
    - Nintendo 3DS（`.3ds/.cci/.cxi`）：`libcitra_libretro.so`（固定提交 `ffd1281b76`，GPL-2.0，GLES 3.0 / Vulkan 双屏硬件渲染 + 触控笔）
  - 其余桌面端独占的重度/外部运行库平台（PS2、PS Vita、Wii U、Flash、J2ME）暂不随本 Android 发行包提供。
- **已知验证与覆盖边界**：
  - 宿主与共享单元测试已通过 `arm64-v8a` NDK 静态链接、16 KiB `LOAD` 对齐与所有 21 枚核心 Libretro 符号导出检查，覆盖 23 大平台导入校验、虚拟按键多布局（含 `GC / 3DS` 五键肩条 `Layout 6`）、Android QUIC/mDNS 局域网联机进程内隔离与 `am instrument`；高负载 3D（Flycast / Dolphin / Citra）与跨机 LAN 联机真机实测将在小米 15 设备连接后接续签收。

## 3. 开源许可与源码随附

- RetroBox 宿主与共享组件以 **GPL-3.0-only** 授权分发（完整文本随包位于 `assets/licenses/RetroBox-LICENSE`），项目严格保持非商业开源分发定位。
- 随包内置的 21 款核心分别以 **GPL-2.0**（FCEUmm、Gambatte、Beetle PCE/WSwan/NGP/Saturn/PC-FX、Stella 2014、Mupen64Plus-Next、Flycast、Citra）、**GPL-2.0-or-later**（PPSSPP、Dolphin）、**GPL-3.0**（PCSX ReARMed、melonDS）、**MPL-2.0**（mGBA）与开源非商业自定义许可（Snes9x、Genesis Plus GX、PicoDrive、FBNeo、MAME 2003-Plus）授权分发；各自上游许可文件、补丁、构建脚本（`build-fceumm-android.sh` / `build-cores-android.sh`）及完整对应构建源码归档 `source.tgz` 随包位于 `assets/licenses/<core>/`（含 21 个核心子目录），Clean-room NDS `freebios` 许可位于 `assets/licenses/freebios-README.txt`。
- 其余三方依赖及构建文档清单随包位于 `assets/licenses/THIRD_PARTY.md`、`NES_CORE.md` 与 `CORES.md`。
