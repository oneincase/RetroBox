# ROM 内嵌封面提取调查（macOS 库，2026-12-23）

数据源：`~/Library/Application Support/RetroBox/library.tsv`（769 条）。
其中 304 条已有封面（online 缓存 cover-cache/*.png），465 条无封面。

## 结论：可提取的平台

| 平台 | 无封面数 | 可提取 | 来源 | 尺寸 | 已实测 |
|---|---:|---:|---|---|---|
| **nds** | 33 | **33/33** | NDS banner（header 0x68 → bannerOffset，banner+0x20 icon 4bpp、+0x220 palette 16×u16、+0x240 title）| 32×32 | ✅ 解出 `Z 炸弹人1` 图标 |
| **3ds** | 2 | **2/2** | NCCH ExeFS `icon` → SMDH（0x2040 small 24×24 / 0x24C0 large 48×48，RGB565）| 24 / 48 | ✅ 解出 DOA 的 SMDH 图标 |
| **psp** | 2 | **2/2** | ISO9660 目录记录 `ICON0.PNG`（LBA×2048 读 size 字节）| 144×80 | ✅ 两款（奥特曼、战神）都解出 |
| **java** | 3 | **3/3**（2 个有 icon.png，1 个 i.png）| jar 内 `icon.png`（42×42）/`i.png`（24×24）| 42×42 / 24×24 | ✅ 提取成功 |
| **flash** | 1 | 待定 | SWF 有 10 个 DefineBitsLossless2 + 数千 defined bitmap（全是游戏素材，无明确"封面"）| — | ⚠️ 有图但难判定哪个是封面 |

## 不可提取（格式本身无内嵌封面）

| 平台 | 无封面数 | 说明 |
|---|---:|---|
| arcade | 399 | FBNeo romset（zip 内只有 rom 文件，无封面图）|
| dreamcast | 6 | GDI/CDI 无图标 |
| nes | 5 | iNES 无图 |
| pce | 4 | 无 |
| n64 | 4 | N64 无 icon 概念 |
| ps1 | 2 | 无（zip 内只有 bin/cue）|
| snes | 1 | 无 |
| gba | 1 | GBA 头无图（已抽样确认）|
| gc | 1 | 有 opening.bnr (BNR1) 概念，但该 ISO FST 里没找到 / 未解出（FST 遍历尚未做实）|
| ps2 | 1 | ISO 只有游戏内 icon/*.ico 资源，非封面 |
| ps2/3ds等 | — | — |

## 小计

- 可提取：**nds 33 + 3ds 2 + psp 2 + java 3 = 40 个**（无封面 40 条）
- 其它 425 条无封面不可从 ROM 提取（arcade 399 等）

## 实现提示（若要落代码）

- 统一 API：`extract_cover(platform, rom_path) -> Option<Vec<u8>>`（PNG 编码输出），
  在 `catalog.rs` 的封面解析链（`find_cover` → online 缓存 → 内嵌提取）加一级；
- NDS：读 header 0x68 的 banner offset（u32 LE），banner+0x20 4bpp 32×32 + 0x220 16 色，解 RGBA，写 PNG；
- 3DS：NCSD header（偏移 0x100）→ 分区0（media units 0x200）→ NCCH → ExeFS 目录（0x200 偏移处 8 项×16B）→ `icon` → SMDH（0x2040 small / 0x24C0 large，RGB565）；
- PSP：ISO9660 扫 `ICON0.PNG` 目录记录 → LBA×2048 读 size → PNG 直接用；
- Java：jar（zip）内 `icon.png` / `i.png` → PNG 直接用。

---

## 落地实现（2026-12-23，v0.5.80）

- 新模块 `crates/retrobox-library/src/cover_extract.rs`：
  `extract_cover(platform, path) -> Option<Vec<u8>>`（PNG 字节）支持 nds/3ds/psp/java。
- `catalog.rs::upsert_entry` 在无封面（旁路文件/在线缓存都没有）时调用
  `extract_embedded_cover`：结果写入 `<root>/cover-cache/<sha>.embedded.png`，
  记入 entry.cover_path（幂等，已存在直接复用）；旧的 cover_path 文件已
  不存在时视同 None 重新提取。
- 依赖：retrobox-library 增 `png = "0.18"`、`zip = "4"`（deflate）。
- 修复要点（实测踩坑）：NDS banner 偏移在 header 0x68 是 **指针**；
  3DS .cci 的 NCSD 分区 offset 是 media units 绝对偏移（不加 0x100），
  NCCH 头无 "NCCH" magic（用 ExeFS 目录含 icon 验证）；NDS 图标 alpha：
  palette bit15 全 0 时按惯例 index 0 = 透明；Java jar 的 icon.png 是
  deflate 压缩（需 zip crate 解）。
- 实测：对库内 40 个无封面候选（nds 33 / 3ds 2 / psp 2 / java 3）全部提取
  成功（40/40）；已写入 cover-cache，library.tsv 的封面 304 → 344。
- 验证：`cargo test` 127 通过 / 0 失败 / 38 忽略（cover_extract 新增 3 测）。
