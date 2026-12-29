# 多端存档同步设计 v1.0

## 目标

让同一用户在 Windows、macOS、Linux、Android 和 iOS 上使用相同的游戏存档，同时保留本地离线运行能力。同步只处理用户明确选择的存档和截图，不上传 ROM、BIOS 或游戏内容。

## 存档分层

| 层级 | 内容 | 默认行为 |
|---|---|---|
| 本地即时存档 | 暂停时生成的快速状态文件 | 默认保留在本机，可手动标记同步 |
| 持久存档 | 游戏本身的 SRAM/电池存档 | 建议自动同步 |
| 存档备份 | 用户手动保留的历史版本 | 保留最近 N 个版本，可恢复 |
| 截图 | 游戏截图和缩略图 | 默认不同步，用户可开启 |

## 同步流程

```text
本地写入
  → 计算文件哈希和元数据
  → 加密上传队列
  → 远端版本检查
  → 下载可用版本
  → 冲突判断
  → 自动合并或让用户选择
  → 原子替换本地文件
```

## 数据模型

```text
SaveArtifact
- game_id
- platform
- core_id
- rom_hash
- artifact_type
- slot
- local_revision
- remote_revision
- content_hash
- size
- created_at
- updated_at
- paired_device_id
```

`rom_hash` 用来避免把不同 ROM 的存档误合并。`core_id` 用来提示核心切换可能带来的兼容性问题。

## 冲突策略

### 自动处理

- 只有一个设备有新版本时，自动下载。
- 两边内容哈希相同但版本号不同，保留更新时间较新的元数据。
- 文件损坏或校验失败时，拒绝覆盖并保留本地文件。

### 需要用户选择

- 两台设备都产生了不同内容。
- 同一核心不同版本且两端存档内容不同。核心名称或平台不匹配时拒绝合并。
- ROM 哈希不同。

用户可选择：保留本地、使用云端、另存为副本。任何覆盖动作先生成备份。

## 服务边界

首版建议提供 `SyncProvider` 接口，不把业务绑定到某个云厂商：

```rust
trait SyncProvider {
    fn list(&self, game_id: &str) -> Result<Vec<SaveArtifact>>;
    fn upload(&self, artifact: SaveArtifact, bytes: &[u8]) -> Result<()>;
    fn download(&self, artifact: &SaveArtifact) -> Result<Vec<u8>>;
    fn delete(&self, artifact: &SaveArtifact) -> Result<()>;
}
```

实现顺序：

1. 本地文件夹同步，用于开发和回归
2. WebDAV，用于自托管用户
3. S3 兼容对象存储，作为后续可选 Provider

本项目不依赖真实账号服务。首次配对使用局域网配对码，macOS 双方通过 SPAKE2 建立临时会话，共享主机生成的随机存档密钥。

## 安全要求

- 默认端到端加密，服务端只保存密文。
- 配对码仅供临时会话认证。存档密钥保存在 macOS 钥匙串，配对码和密钥均不能写入日志。
- 配对码有效期为 5 分钟，只能使用一次。
- 移除设备后删除配对记录并轮换密钥。
- 上传前校验文件大小、哈希和游戏标识。
- 日志只记录同步结果、错误码和版本，不记录 ROM 内容。

## 界面要求

设置页新增“存档同步”卡片，显示：

- 当前状态：未配对、等待配对、同步中、已同步、存在冲突、同步失败
- 最近同步时间
- 当前设备名称
- 立即同步
- 查看冲突
- 仅使用本地存档

游戏详情页显示单游戏同步状态。启动游戏时若存在云端更新，提供“使用云端版本”“保留本地版本”“稍后处理”三个选项。

## 任务拆解

| ID | 优先级 | 任务 | 负责人 | 依赖 | 工期 | 验收标准 |
|---|---|---|---|---|---:|---|
| SYNC-001 | P0 | 定义 SaveArtifact 和版本元数据 | BE, TL | SAVE-001, LIB-001 | 3 天 | 可唯一识别游戏、核心、槽位和版本 |
| SYNC-002 | P0 | 实现本地同步队列和哈希校验 | BE | SYNC-001, SAVE-002 | 5 天 | 离线写入可排队，重启后队列不丢失 |
| SYNC-003 | P1 | 实现 SyncProvider 抽象 | BE, TL | SYNC-001 | 3 天 | 本地文件夹 provider 可替换，业务层不依赖云厂商 |
| SYNC-004 | P1 | 实现冲突检测和备份恢复 | BE, QA | SYNC-002, SYNC-003 | 6 天 | 双设备冲突不自动覆盖，三种用户选择均可恢复 |
| SYNC-005 | P1 | 实现同步设置和状态组件 | UI, BE | UI-008, SYNC-002 | 5 天 | 设置页显示状态、时间、设备和手动同步按钮 |
| SYNC-006 | P1 | 实现启动前云端存档提示 | UI, BE | SYNC-004, UI-010 | 4 天 | 云端较新时能选择云端、本地或稍后处理 |
| SYNC-007 | P2 | 接入 WebDAV provider | BE, PLAT | SYNC-003, LEGAL-002 | 8 天 | 自托管 WebDAV 可完成上传、下载和恢复 |
| SYNC-008 | P1 | 实现首次配对码和共享密钥派生 | BE, UI | SYNC-003, SYNC-005 | 5 天 | 6 位配对码有效期 5 分钟，配对后双方生成相同密钥 |
| SYNC-009 | P1 | 实现设备移除和密钥轮换 | BE, UI, QA | SYNC-008 | 5 天 | 移除设备后旧密钥不可继续同步，新配对可生成新密钥 |
| SYNC-010 | P2 | 接入 S3 provider | BE, OPS | SYNC-003 | 8 天 | S3 兼容服务可完成加密对象存储流程 |

## 版本建议

当前原型已经实现本地文件夹 Provider、WebDAV Provider、SHA-256 哈希、原子写入、冲突检测、备份、加密和中英文冲突弹窗。首次配对码已经接入原型，桌面凭据已接入系统安全存储。S3 与服务端撤销其他设备仍待实现。

## 已实现的网络与安全原型

即时存档槽 0–9 和自动槽 99 保留完整的库名与版本元数据。对形如 `库名@版本` 的标识，允许同名库的不同构建尝试恢复，最终由核心反序列化验证。两端内容不同时仍走冲突处理。桌面本地写回不同核心标识的即时档前，按原档时间和摘要单独备份，普通同版本写入继续保留上一代。原生目录槽 100、电池槽 101 与联机的版本校验保持原规则。

Android A2 保持 allowBackup=false，并在 [旧版备份](../platforms/android/app/src/main/res/xml/backup_rules.xml)、[云备份及设备迁移](../platforms/android/app/src/main/res/xml/data_extraction_rules.xml)中排除应用文件、数据库、偏好、设备保护存储和应用外部目录。系统选择器只用于一次性读取，来源 URI 不写入索引。API 35 模拟器拒绝备份，旧版系统恢复与实际设备迁移仍待验证。尚未接入存档网络同步。

Android A4 仅在应用私有目录离线保存。使用完整 ROM SHA-256 隔离目录，手动槽 0–9、自动槽 99、独立电池数据使用本地标记 101。文件封装 SaveArtifact 元数据与原始负载，按平台、游戏哈希、核心名称、槽位和负载摘要检查，保留构建版本信息。SRAM 单独核对游戏和核心实际容量。提交前校验临时文件，保留上一份并原子替换。此本地封装和标记不定义同步协议。A5 仅同步显式选定的槽位，排除 ROM、临时文件、备份和隔离文件。

### Android A5 已实现

Android 通过应用上下文和类加载器取得 JNI 全局引用，在库工作线程使用 AndroidKeyStore。缺失返回空值，异常和持久化失败返回错误。写入前检查原记录可读性，提交失败尝试回滚，保留密文时禁止静默重建密钥。配对与 WebDAV 账户分开保存，账户通过连接测试后才写入。解除配对清除本机账户与共享密钥，保留游戏和进度。服务端撤权与桌面轮换仍需单独执行。

移动端重新核对 ROM 全量摘要，以 nes- 加 SHA-256 前 16 位十六进制字符匹配桌面 ID。即时档要求核心库名和长度一致，同名库允许版本不同。槽 101 使用 nes-battery-v1，移动端核对核心返回的容量，桌面端（`WebDavProvider` 与 `LocalFolderProvider` 统一经 `.with_nes_battery`）映射到 `sram/` 下对应的 `.srm` 文件，支持 `read_local` / `has_local` / `local_slot_info` / `delete_local` / `write_local` / `restore_backup` 并在当前同步根目录保留上一代备份（不枚举 `sram/`）。桌面普通 NES 启动走原生存档预检，指定即时槽保持原流程。安卓导入原生存档后防止旧自动档覆盖新进度。

复用加密 WebDAV 与条件写入。两端不同需显式选择，变更后重新检测冲突。移动端在替换前按槽和完整摘要保留被替换版本，允许离线恢复。测试专用回环 CA 只在调试路径使用。

桌面应用更新与存档同步使用独立密钥。更新器先验证 Ed25519 清单签名，再核对频道和 SemVer 预发布标识。默认 Beta 订阅同时检查正式版，稳定频道只接受正式版，自定义镜像只访问指定清单。发布脚本校验签名私钥与内置公钥匹配，六包摘要含 DMG。真实三端发布与回滚验收见[发布计划](./desktop-release-readiness-v1.0.md)。

### HTTPS 断线与重启回归

运行 `python3 prototype/scripts/verify-webdav-https.py`，需要 Python 3、OpenSSL 及 Cargo。脚本使用临时目录创建一次性 CA 和服务端证书，服务只监听 127.0.0.1 的随机端口。仅测试构建为该地址信任临时 CA，仍校验证书与主机名，无需改动系统信任或钥匙串。

在三个独立测试进程中依次完成回环配对和冲突备份、写入成功但断开响应、重启后继续迁移与重新配对。远端共 2 个对象，其中 1 个只在另一客户端本地存在。验证已迁移对象不被重复写入、旧密钥无法读取、重新配对后两份内容一致。凭据使用临时文件模拟持久化。此项覆盖测试服务器的 HTTPS 与客户端重启，跨物理设备、系统凭据服务与部署环境仍需独立验收。

- 迁移中断时暂停普通 WebDAV 同步、解绑及重新配对。在原账户再次点击轮换可继续。遇到已迁移对象会用候选密钥验证，不要求重复上传。提交后清理记录前退出也可重试。使用独立手动加密口令的云存档不随配对密钥轮换。

- SYNC-005。测试连接只读取表单与凭据，地址或用户变化时不复用旧 WebDAV 密码。保存配置在后台写凭据，失败时反馈错误。读取手动加密口令失败时停止构建后端，避免误用配对密钥。

- 远端清单上限 8 MiB，单份密文上限 64 MiB。需要完整的 DAV 清单与条件写入支持。请在轮换期间暂停其他设备同步，清单比对无法检测最后一次校验后发生的同名对象替换。本机解绑不撤销服务端登录权限。

- SYNC-009。使用配对密钥的 WebDAV 由 `WebDavProvider::rotate_pairing_key` 执行。以 Depth 1 PROPFIND 盘点远端，包含仅存在于云端的槽位。候选密钥只写系统凭据库，记录绑定服务地址、用户名与原密钥摘要。对旧密文以强 ETag 和 If-Match 条件写入，逐个用候选密钥读回核对。再次比对对象名清单和本机活动密钥后才提交并移除待处理记录。

- SAVE-002、SYNC-004。按目录加锁，分别写入并同步 `.sav.tmp` 和 `.meta.tmp`，再依次改名。如果只完成数据改名，读取或列举时核对目标文件名、槽位、时间和内容哈希，再补交元数据。保留本地前先把远端工件连同元数据写入备份目录。已有本地上一代备份使用不同名称。缺少可信元数据的历史文件保留原样。

当前原型已经加入：

- `WebDavProvider`，支持 HTTP Basic Auth
- WebDAV 通过局域网 IP 工作，因此可在同一 Wi-Fi 网络中使用
- Argon2id 密码派生
- ChaCha20-Poly1305 加密存档封装
- 服务端只保存加密后的对象内容
- `PairingManager` 生成、校验和过期配对码（含 UI 5 分钟倒计时及手动 IPv4 + 6 位数字 PIN 校验）
- 配对码派生的共享加密密钥
- WebDAV Provider 的加密编码路径、配对和冲突回归测试
- v0.5.96 新增：`WebDavProvider::test_connection` 与设置页 HTTPS WebDAV 表单配置（密码与加密口令入系统钥匙串，不落明文 JSON）、`SyncEngine::{list_local_slots, list_backups, restore_backup}` 支持设置页全库批量同步与备份列表恢复、`pairing::{unpair, rotate_key}`（SYNC-009）支持本机设备移除与密钥轮换及冲突弹窗三选一键盘/手柄焦点操作
- v0.2.0 新增：**启动前云端存档检查（SYNC-006）**：WebDAV 启用且选中槽位时，在核心启动前先在后台探测远端存档，自动拉取无冲突更新、网络离线不阻断本地游玩，发现差异时暂停启动并在 `SyncOverlays` 提供冲突三选一自动续传；**密钥轮换迁移（SYNC-009）**：`WebDavProvider::reencrypt_remote_slot` 与 `migrate_webdav_encryption` 结合 `rotate_key` 曾用于已知槽位的原地重加密。当前设置页使用上文的可重试迁移流程
- v0.3.0 Batch 3C 新增：**PSV / Wii U 作用域目录原生存档同步（`NATIVE_SAVE_SLOT = 100`）**：通过 `retrobox-save::scoped_dir` 将 PSV `ux0/user/00/savedata/<TITLE_ID>` 与 Wii U `mlc01/usr/save/<high8>/<low8>`（严格排除升级包 `usr/title`、`shaderCache`、`addcont`、临时文件与符号链接，禁止路径穿越）打包为确定性 `RBDS` v1 工件无缝复用 `SyncEngine`、`WebDavProvider` 加密传输、启动前冲突检测、退出自动捕获、备份列表恢复与密钥轮换重加密；游戏详情页对无即时存档平台明确区分显示原生存档同步状态
- Android 阶段 1 新增（2026-12-28）：Android 端在 [`cloud.rs`](../crates/retrobox-android/src/cloud.rs) 与 [`session.rs`](../crates/retrobox-android/src/session.rs) 补齐 `prelaunch_sync`（`SYNC-006` 启动前云检，借助 `<root>/saves/<platform>/<hash>/probe.meta` 避免每次启动重复加载核心、冲突弹窗三选一支持「跳过同步，仅本地启动」，网络离线自动回退本地游玩）、`sync_state == 3`（密钥轮换待续传校验提示与原账户继续轮换 `WebDavProvider::rotate_pairing_key`）及 `sync-hub` `all` 整库批量同步；上述逻辑已通过桌面 `retrobox-sync` 21 项单元测试及真机 `CloudInstrumentedTest` / `CredentialBridgeInstrumentedTest` 验证，真实 HTTPS 双机跨设备轮换仍在待验清单。

当前方案不依赖真实账号服务。两台物理设备的实机配对互联与自托管 HTTPS WebDAV 长期回归仍待实机验收。
