# RetroBox Android 隐私声明、许可与兼容性说明

适用于 RetroBox Android ARM64（`com.retrobox` / `minSdk 26` / `targetSdk 35`）。

## 1. 数据收集与隐私边界

- **本地离线优先，无统计与广告**：RetroBox Android 版不包含广告 SDK、行为埋点、崩溃遥测上传或账户注册服务。所有游戏导入、游玩与存档管理均可完全离线完成。
- **用户文件与游戏内容**：通过系统文件选择器（SAF `OPEN_DOCUMENT`）选择的文件仅一次性流式复制到应用私有目录 `files/`，不申请全盘存储权限（无 `READ_EXTERNAL_STORAGE` / `MANAGE_EXTERNAL_STORAGE` 声明），不持久化来源 URI 授权，也不在未确认情况下自动扫描或上传外部目录。
- **ROM 与 BIOS 声明**：安装包不包含任何商业游戏 ROM 或主机 BIOS。ROM 文件与游戏封面始终仅保存在本机应用私有目录，**绝不上传至 WebDAV 或任何远端服务器**。
- **系统备份与设备迁移隔离**：`AndroidManifest.xml` 显式关闭 `android:allowBackup="false"`，并通过 `backup_rules.xml` 与 `data_extraction_rules.xml` 排除应用私有文件、数据库、偏好设置、设备保护存储与外部私有目录进入云备份或设备迁移。
- **安全凭据存储**：桌面配对密钥与 WebDAV 账户信息使用系统 `AndroidKeyStore`（AES-256-GCM）加密后存储在应用私有偏好中；相关输入弹窗设置 `FLAG_SECURE` 防止系统截屏与近期任务缩略图泄漏，并禁止输入法个性化学习与自动填充状态保存。
- **网络权限用途**：`android.permission.INTERNET` 仅在用户主动触发「加入桌面配对」（局域网 SPAKE2，端口 47120）或「WebDAV 配置 / 存档同步」（仅接受用户明确提供的 `https://` 地址）时使用；应用不会后台静默连接第三方服务器。

## 2. 兼容范围与支持说明

- **架构与系统要求**：仅提供 `arm64-v8a` 原生构建（通过 16 KiB 与 4 KiB 页对齐静态校验），要求 Android 8.0（API 26）及以上，推荐 Android 10–15 ARM64 设备。
- **本轮支持平台与核心**：
  - NES / Famicom（未压缩 `.nes`，iNES / NES 2.0，单文件上限 128 MiB）：内置 `libfceumm_libretro.so`（固定上游提交 [`e13f3b0210`](https://github.com/libretro/libretro-fceumm/tree/e13f3b02101e8e2a73633dd4f86c5a2ee2def8df)）。
  - 其余桌面核心与更高负载平台（GameCube、3DS、PS2、PS Vita、Wii U 等）暂不随本发行包提供。
- **已知验证与覆盖边界**：
  - 已在 API 35 ARM64 模拟器与本机工作区完成导入去重、横竖屏虚拟按键、P1 手柄输入、手动/自动/原生 SRAM 原子存取、HTTPS WebDAV 往返同步、Release 签名 APK/AAB 打包校验与版本覆盖升级验证。
  - 真机多型芯片组长时间 30 分钟热/功耗基线、实体蓝牙手柄热插拔与部分外部 16 KiB 设备验收持续跟进。

## 3. 开源许可与源码随附

- RetroBox 宿主与共享组件以 **GPL-3.0-only** 授权分发（完整文本随包位于 `assets/licenses/RetroBox-LICENSE`）。
- 随包内置核心 FCEUmm 以 **GPL-2.0** 授权分发，其上游许可、作者列表、Android 构建脚本及完全一致的源码压缩归档随包位于 `assets/licenses/fceumm/`（`Copying`、`Authors`、`build-fceumm-android.sh`、`source.tgz`）。
- 其余三方依赖组件清单随包位于 `assets/licenses/THIRD_PARTY.md`。
