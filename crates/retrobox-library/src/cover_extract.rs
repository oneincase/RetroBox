//! 从 ROM 本身提取内嵌的游戏图标/封面（无需网络、无需旁路封面文件）。
//!
//! 当前支持：
//! - PSP：ISO9660 目录记录 `ICON0.PNG`（LBA×2048 起 size 字节，直接是 PNG，144×80）
//! - PS Vita：解包目录 `sce_sys/icon0.png` 或 `.vpk`/`.zip` 包内 `sce_sys/icon0.png`
//! - Wii U：Loadiine 目录（`meta/iconTex.png` 或 `meta/iconTex.tga` 转无损 PNG）及 `.wua` ZArchive 档案提取
//! - Java：`.jar`（zip）内 `icon.png` 或 `i.png`
//!
//! 其它平台返回 None（NDS 32×32 / 3DS 48×48 内嵌图标太小，被放大后太糊，已移除）。

use retrobox_domain::find_ci_child;
use retrobox_domain::platform::read_zarchive_footer;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// 从 ROM 提取封面，返回 PNG 字节。找不到内嵌图或解析失败返回 None。
///
/// 后台线程调用（会读文件）；不要放在 UI 线程。
pub fn extract_cover(platform: &str, rom: &Path) -> Option<Vec<u8>> {
    match platform {
        "psp" => extract_psp(rom),
        "psv" => extract_psv(rom),
        "wiiu" => extract_wiiu(rom),
        "java" => extract_java(rom),
        _ => None,
    }
}

/// PSP：ISO9660 目录记录 `ICON0.PNG`。扫描前若干 MB 找到该目录记录并读 LBA/size。
fn extract_psp(rom: &Path) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(rom).ok()?;
    let scan = 4 * 1024 * 1024usize;
    let mut buf = vec![0u8; scan];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    let needle = b"ICON0.PNG";
    let mut search_from = 0usize;
    while let Some(pos) = find_slice(&buf[search_from..], needle) {
        let name_abs = search_from + pos;
        let mut rec_start = None;
        if name_abs >= 33 {
            let rs = name_abs - 33;
            let len = buf[rs] as usize;
            if len >= 33 && rs + len > name_abs && buf[rs + 32] as usize == needle.len() {
                rec_start = Some(rs);
            }
        }
        if let Some(rs) = rec_start {
            let rec = &buf[rs..rs + buf[rs] as usize];
            let lba = u32::from_le_bytes(rec[2..6].try_into().ok()?) as u64;
            let size = u32::from_le_bytes(rec[10..14].try_into().ok()?) as usize;
            if size > 0 && size < 4 * 1024 * 1024 {
                let mut png = vec![0u8; size];
                f.seek(SeekFrom::Start(lba * 2048)).ok()?;
                f.read_exact(&mut png).ok()?;
                if png.starts_with(b"\x89PNG\r\n\x1a\n") {
                    return Some(png);
                }
            }
        }
        search_from = name_abs + 1;
    }
    None
}

/// PS Vita：从解包目录 `sce_sys/icon0.png`（`eboot.bin` 同级）或 `.vpk`/`.zip` 包内提取封面 PNG。
const MAX_EMBEDDED_ICON_BYTES: u64 = 16 * 1024 * 1024;

fn read_bounded_file(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let mut data = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= max_bytes).then_some(data)
}

/// PS Vita：支持 NoNpDrm 解包目录 `sce_sys/icon0.png`（不区分大小写）与 `.vpk`/`.zip` 归档内嵌（含子目录）`sce_sys/icon0.png`。
fn extract_psv(rom: &Path) -> Option<Vec<u8>> {
    let is_eboot = rom
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("eboot.bin"));
    if is_eboot {
        if let Some(dir) = rom.parent() {
            if let Some(sce_sys) = find_ci_child(dir, "sce_sys").filter(|p| p.is_dir()) {
                if let Some(icon) = find_ci_child(&sce_sys, "icon0.png").filter(|p| p.is_file()) {
                    if let Some(data) = read_bounded_file(&icon, MAX_EMBEDDED_ICON_BYTES) {
                        if data.starts_with(b"\x89PNG\r\n\x1a\n") {
                            return Some(data);
                        }
                    }
                }
            }
        }
        return None;
    }

    let file = std::fs::File::open(rom).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    for idx in 0..archive.len() {
        let Ok(entry) = archive.by_index(idx) else {
            continue;
        };
        if !entry.is_file() {
            continue;
        }
        let norm = entry.name().replace('\\', "/").to_ascii_lowercase();
        if norm != "sce_sys/icon0.png" && !norm.ends_with("/sce_sys/icon0.png") {
            continue;
        }
        let mut data = Vec::new();
        if entry
            .take(MAX_EMBEDDED_ICON_BYTES + 1)
            .read_to_end(&mut data)
            .is_ok()
            && data.len() <= MAX_EMBEDDED_ICON_BYTES as usize
            && data.starts_with(b"\x89PNG\r\n\x1a\n")
        {
            return Some(data);
        }
    }
    None
}

/// Wii U：Loadiine `code/*.rpx` 对应 `meta/iconTex.{png,tga}` 或 `.wua` ZArchive 内嵌图标，统一产出 PNG 字节。
fn extract_wiiu(rom: &Path) -> Option<Vec<u8>> {
    let ext = rom
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if ext == "rpx" {
        let mut candidates = Vec::new();
        if let Some(parent) = rom.parent() {
            if let Some(root) = parent.parent() {
                if let Some(meta) = find_ci_child(root, "meta").filter(|p| p.is_dir()) {
                    candidates.push(meta);
                }
            }
            if let Some(meta) = find_ci_child(parent, "meta").filter(|p| p.is_dir()) {
                candidates.push(meta);
            }
        }
        for meta_dir in candidates {
            if let Some(png_path) = find_ci_child(&meta_dir, "iconTex.png").filter(|p| p.is_file()) {
                if let Some(data) = read_bounded_file(&png_path, MAX_EMBEDDED_ICON_BYTES) {
                    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
                        return Some(data);
                    }
                }
            }
            if let Some(tga_path) = find_ci_child(&meta_dir, "iconTex.tga").filter(|p| p.is_file()) {
                if let Some(tga) = read_bounded_file(&tga_path, MAX_EMBEDDED_ICON_BYTES) {
                    if let Some(png) = tga_to_png(&tga) {
                        return Some(png);
                    }
                }
            }
        }
        return None;
    }

    if ext == "wua" {
        return extract_wua_icon_png(rom);
    }
    if ext == "zip" {
        return extract_wiiu_zip_icon_png(rom);
    }
    None
}

fn extract_wiiu_zip_icon_png(rom: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(rom).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut tga_candidate: Option<Vec<u8>> = None;
    for idx in 0..archive.len() {
        let Ok(entry) = archive.by_index(idx) else {
            continue;
        };
        if !entry.is_file() {
            continue;
        }
        let norm = entry
            .name()
            .replace('\\', "/")
            .trim_start_matches("./")
            .to_ascii_lowercase();
        if norm == "meta/icontex.png" || norm.ends_with("/meta/icontex.png") {
            let mut data = Vec::new();
            if entry
                .take(MAX_EMBEDDED_ICON_BYTES + 1)
                .read_to_end(&mut data)
                .is_ok()
                && data.len() <= MAX_EMBEDDED_ICON_BYTES as usize
                && data.starts_with(b"\x89PNG\r\n\x1a\n")
            {
                return Some(data);
            }
        } else if (norm == "meta/icontex.tga" || norm.ends_with("/meta/icontex.tga"))
            && tga_candidate.is_none()
        {
            let mut data = Vec::new();
            if entry
                .take(MAX_EMBEDDED_ICON_BYTES + 1)
                .read_to_end(&mut data)
                .is_ok()
                && data.len() <= MAX_EMBEDDED_ICON_BYTES as usize
        {
                tga_candidate = Some(data);
            }
        }
    }
    tga_candidate.and_then(|tga| tga_to_png(&tga))
}

/// Java .jar（zip）：取根目录 icon.png 或 i.png（deflate 压缩，用 zip crate 解）。
fn extract_java(rom: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(rom).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    for want in ["icon.png", "i.png"] {
        if let Ok(entry) = archive.by_name(want) {
            let mut data = Vec::new();
            entry
                .take(MAX_EMBEDDED_ICON_BYTES + 1)
                .read_to_end(&mut data)
                .ok()?;
            if data.len() <= MAX_EMBEDDED_ICON_BYTES as usize && data.starts_with(b"\x89PNG") {
                return Some(data);
            }
        }
    }
    None
}

fn find_slice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

// ============================================================================
// ZArchive (.wua) 最小只读解析：查找 <titleId_v*>/meta/iconTex.{png,tga}
// ============================================================================

const ZAR_BLOCK_LEN: usize = 65_536;
const ZAR_RECORD_LEN: u64 = 40;
const ZAR_NODE_LEN: usize = 16;
const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ICON_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
enum ZarNode {
    Dir {
        first_child: u32,
        count: u32,
    },
    File {
        offset: u64,
        size: u64,
    },
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn parse_zar_node(raw: &[u8], total_nodes: u32, stream_limit: u64) -> Option<(u32, ZarNode)> {
    if raw.len() < ZAR_NODE_LEN {
        return None;
    }
    let name_word = be32(&raw[0..4]);
    let name_off = name_word & 0x7FFF_FFFF;
    if (raw[0] & 0x80) != 0 {
        let hi = be32(&raw[12..16]);
        let offset = u64::from(be32(&raw[4..8])) | (u64::from(hi & 0xFFFF) << 32);
        let size = u64::from(be32(&raw[8..12])) | (u64::from(hi >> 16) << 32);
        if offset > stream_limit || size > stream_limit - offset {
            return None;
        }
        Some((name_off, ZarNode::File { offset, size }))
    } else {
        let first_child = be32(&raw[4..8]);
        let count = be32(&raw[8..12]);
        if first_child > total_nodes || count > total_nodes - first_child {
            return None;
        }
        Some((name_off, ZarNode::Dir { first_child, count }))
    }
}

fn read_zar_name(names: &[u8], name_off: u32) -> Option<&str> {
    if name_off == 0x7FFF_FFFF {
        return None;
    }
    let start = name_off as usize;
    let first = *names.get(start)?;
    let (hdr, len) = if (first & 0x80) != 0 {
        let second = *names.get(start + 1)?;
        (2usize, usize::from(first & 0x7F) | (usize::from(second) << 7))
    } else {
        (1usize, usize::from(first & 0x7F))
    };
    let slice = names.get(start + hdr..start + hdr + len)?;
    std::str::from_utf8(slice).ok()
}

fn find_zar_child<'a>(
    tree: &'a [u8],
    names: &'a [u8],
    total_nodes: u32,
    stream_limit: u64,
    first_child: u32,
    count: u32,
    target_lower: &str,
) -> Option<ZarNode> {
    for idx in first_child..first_child.saturating_add(count) {
        let off = idx as usize * ZAR_NODE_LEN;
        let (name_off, node) = parse_zar_node(tree.get(off..off + ZAR_NODE_LEN)?, total_nodes, stream_limit)?;
        if let Some(name) = read_zar_name(names, name_off) {
            if name.eq_ignore_ascii_case(target_lower) {
                return Some(node);
            }
        }
    }
    None
}

fn lookup_icon_in_dir(
    tree: &[u8],
    names: &[u8],
    total_nodes: u32,
    stream_limit: u64,
    first_child: u32,
    count: u32,
) -> Option<(u64, u64, bool)> {
    let ZarNode::Dir {
        first_child: meta_first,
        count: meta_count,
    } = find_zar_child(tree, names, total_nodes, stream_limit, first_child, count, "meta")?
    else {
        return None;
    };
    if let Some(ZarNode::File { offset, size }) = find_zar_child(
        tree,
        names,
        total_nodes,
        stream_limit,
        meta_first,
        meta_count,
        "icontex.png",
    ) {
        return Some((offset, size, true));
    }
    if let Some(ZarNode::File { offset, size }) = find_zar_child(
        tree,
        names,
        total_nodes,
        stream_limit,
        meta_first,
        meta_count,
        "icontex.tga",
    ) {
        return Some((offset, size, false));
    }
    None
}

struct ZarIndex {
    sec_off: [u64; 4],
    sec_size: [u64; 4],
    total_nodes: u32,
    total_blocks: u64,
    stream_limit: u64,
    names: Vec<u8>,
    tree: Vec<u8>,
    file: std::fs::File,
}

fn open_zar_index(path: &Path) -> Option<ZarIndex> {
    let (_, footer) = read_zarchive_footer(path)?;
    let mut f = std::fs::File::open(path).ok()?;
    let sec_off = footer.section_offsets;
    let sec_size = footer.section_sizes;
    if sec_size[1] % ZAR_RECORD_LEN != 0
        || sec_size[2] > MAX_INDEX_BYTES
        || sec_size[3] == 0
        || sec_size[3] > MAX_INDEX_BYTES
        || sec_size[3] % ZAR_NODE_LEN as u64 != 0
    {
        return None;
    }

    let total_nodes = u32::try_from(sec_size[3] / ZAR_NODE_LEN as u64).ok()?;
    let total_blocks = (sec_size[1] / ZAR_RECORD_LEN).saturating_mul(16);
    let stream_limit = total_blocks.saturating_mul(ZAR_BLOCK_LEN as u64);

    let mut names = vec![0u8; sec_size[2] as usize];
    f.seek(SeekFrom::Start(sec_off[2])).ok()?;
    f.read_exact(&mut names).ok()?;

    let mut tree = vec![0u8; sec_size[3] as usize];
    f.seek(SeekFrom::Start(sec_off[3])).ok()?;
    f.read_exact(&mut tree).ok()?;

    Some(ZarIndex {
        sec_off,
        sec_size,
        total_nodes,
        total_blocks,
        stream_limit,
        names,
        tree,
        file: f,
    })
}

/// 从 `.wua` ZArchive 目录根提取 Wii U 16 位十六进制标题 ID（优先基础游戏 `00050000xxxxxxxx`）。
pub(crate) fn extract_wua_title_id(path: &Path) -> Option<String> {
    let idx = open_zar_index(path)?;
    let (_, ZarNode::Dir { first_child, count }) =
        parse_zar_node(idx.tree.get(0..ZAR_NODE_LEN)?, idx.total_nodes, idx.stream_limit)?
    else {
        return None;
    };
    let mut fallback = None;
    for child in first_child..first_child.saturating_add(count) {
        let off = child as usize * ZAR_NODE_LEN;
        if let Some((name_off, ZarNode::Dir { .. })) = idx
            .tree
            .get(off..off + ZAR_NODE_LEN)
            .and_then(|n| parse_zar_node(n, idx.total_nodes, idx.stream_limit))
        {
            if let Some(raw_name) = read_zar_name(&idx.names, name_off) {
                if let Some(tid) = retrobox_domain::save::normalize_wiiu_title_id(raw_name) {
                    if tid.starts_with("00050000") {
                        return Some(tid);
                    }
                    if fallback.is_none() && tid.starts_with("0005000") {
                        fallback = Some(tid);
                    }
                }
            }
        }
    }
    fallback
}

fn extract_wua_icon_png(path: &Path) -> Option<Vec<u8>> {
    let mut zar = open_zar_index(path)?;
    let (_, ZarNode::Dir { first_child, count }) =
        parse_zar_node(zar.tree.get(0..ZAR_NODE_LEN)?, zar.total_nodes, zar.stream_limit)?
    else {
        return None;
    };

    let mut found = lookup_icon_in_dir(
        &zar.tree,
        &zar.names,
        zar.total_nodes,
        zar.stream_limit,
        first_child,
        count,
    );
    if found.is_none() {
        let mut subdirs: Vec<(bool, u32, u32)> = Vec::new();
        for idx in first_child..first_child.saturating_add(count) {
            let off = idx as usize * ZAR_NODE_LEN;
            if let Some((name_off, ZarNode::Dir { first_child: sf, count: sc })) =
                zar.tree
                    .get(off..off + ZAR_NODE_LEN)
                    .and_then(|n| parse_zar_node(n, zar.total_nodes, zar.stream_limit))
            {
                let is_base = read_zar_name(&zar.names, name_off)
                    .is_some_and(|n| n.starts_with("00050000"));
                subdirs.push((is_base, sf, sc));
            }
        }
        subdirs.sort_by_key(|(is_base, _, _)| !*is_base);
        for (_, sf, sc) in subdirs {
            if let Some(hit) = lookup_icon_in_dir(
                &zar.tree,
                &zar.names,
                zar.total_nodes,
                zar.stream_limit,
                sf,
                sc,
            ) {
                found = Some(hit);
                break;
            }
        }
    }
    let (file_off, file_size, is_png) = found?;
    if file_size == 0 || file_size > MAX_ICON_BYTES {
        return None;
    }

    let raw = read_zar_stream_range(
        &mut zar.file,
        zar.sec_off[0],
        zar.sec_size[0],
        zar.sec_off[1],
        zar.total_blocks,
        file_off,
        file_size as usize,
    )?;
    if is_png {
        raw.starts_with(b"\x89PNG\r\n\x1a\n").then_some(raw)
    } else {
        tga_to_png(&raw)
    }
}

fn decode_zstd_block_if_available(compressed: &[u8]) -> Option<Vec<u8>> {
    crate::zstd_pure::decompress_zstd(compressed, ZAR_BLOCK_LEN)
        .ok()
        .filter(|out| out.len() == ZAR_BLOCK_LEN)
}

fn read_zar_stream_range(
    f: &mut std::fs::File,
    blocks_off: u64,
    blocks_size: u64,
    records_off: u64,
    total_blocks: u64,
    stream_off: u64,
    len: usize,
) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(len);
    let mut done = 0usize;
    let mut cached_block_idx = u64::MAX;
    let mut cached_block = Vec::new();
    let mut packed_buf = vec![0u8; ZAR_BLOCK_LEN];

    while done < len {
        let pos = stream_off.saturating_add(done as u64);
        let block_idx = pos / ZAR_BLOCK_LEN as u64;
        if block_idx >= total_blocks {
            return None;
        }
        let within = (pos % ZAR_BLOCK_LEN as u64) as usize;
        let step = (ZAR_BLOCK_LEN - within).min(len - done);

        if cached_block_idx != block_idx {
            let mut rec = [0u8; ZAR_RECORD_LEN as usize];
            f.seek(SeekFrom::Start(records_off + (block_idx / 16) * ZAR_RECORD_LEN))
                .ok()?;
            f.read_exact(&mut rec).ok()?;
            let base = be64(&rec[0..8]);
            let sub = (block_idx % 16) as usize;
            let mut prefix = 0u64;
            for i in 0..sub {
                let sz = u64::from(u16::from_be_bytes([rec[8 + i * 2], rec[9 + i * 2]])) + 1;
                prefix = prefix.saturating_add(sz);
            }
            let stored =
                usize::from(u16::from_be_bytes([rec[8 + sub * 2], rec[9 + sub * 2]])) + 1;
            if base > blocks_size || prefix + stored as u64 > blocks_size - base {
                return None;
            }
            let raw_pos = blocks_off + base + prefix;
            f.seek(SeekFrom::Start(raw_pos)).ok()?;
            if stored == ZAR_BLOCK_LEN {
                cached_block.resize(ZAR_BLOCK_LEN, 0);
                f.read_exact(&mut cached_block).ok()?;
            } else {
                let slice = &mut packed_buf[..stored];
                f.read_exact(slice).ok()?;
                cached_block = decode_zstd_block_if_available(slice)?;
            }
            cached_block_idx = block_idx;
        }
        out.extend_from_slice(cached_block.get(within..within + step)?);
        done += step;
    }
    Some(out)
}

// ============================================================================
// TGA -> 无损 PNG 解码与编码（不增加 Cargo 依赖，兼容 cargo --locked）
// ============================================================================

fn tga_to_png(raw: &[u8]) -> Option<Vec<u8>> {
    let (w, h, rgba) = decode_tga_to_rgba(raw)?;
    Some(encode_rgba_png(w, h, &rgba))
}

fn decode_tga_to_rgba(raw: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if raw.len() < 18 {
        return None;
    }
    let id_len = usize::from(raw[0]);
    let color_map_type = raw[1];
    let image_type = raw[2];
    let width = u32::from(u16::from_le_bytes([raw[12], raw[13]]));
    let height = u32::from(u16::from_le_bytes([raw[14], raw[15]]));
    let bpp = raw[16];
    let descriptor = raw[17];

    if color_map_type != 0 || width == 0 || height == 0 || width > 2048 || height > 2048 {
        return None;
    }
    let bytes_per_px = match (image_type, bpp) {
        (2 | 10, 24) => 3usize,
        (2 | 10, 32) => 4usize,
        (3 | 11, 8) => 1usize,
        _ => return None,
    };

    let pixel_count = (width as usize).checked_mul(height as usize)?;
    let expected_bytes = pixel_count.checked_mul(bytes_per_px)?;
    let data = raw.get(18 + id_len..)?;
    let mut pixels = vec![0u8; expected_bytes];
    if image_type == 2 || image_type == 3 {
        if data.len() < expected_bytes {
            return None;
        }
        pixels.copy_from_slice(&data[..expected_bytes]);
    } else {
        // RLE（image_type 10 或 11）
        let mut src = 0usize;
        let mut dst_px = 0usize;
        while dst_px < pixel_count {
            let hdr = *data.get(src)?;
            src += 1;
            let run = usize::from(hdr & 0x7F) + 1;
            if dst_px + run > pixel_count {
                return None;
            }
            if (hdr & 0x80) != 0 {
                let sample = data.get(src..src + bytes_per_px)?;
                src += bytes_per_px;
                for i in 0..run {
                    let off = (dst_px + i) * bytes_per_px;
                    pixels[off..off + bytes_per_px].copy_from_slice(sample);
                }
            } else {
                let byte_len = run * bytes_per_px;
                let chunk = data.get(src..src + byte_len)?;
                src += byte_len;
                let off = dst_px * bytes_per_px;
                pixels[off..off + byte_len].copy_from_slice(chunk);
            }
            dst_px += run;
        }
    }

    let top_down = (descriptor & 0x20) != 0;
    let mut rgba = vec![0u8; pixel_count * 4];
    for dst_y in 0..height as usize {
        let src_y = if top_down { dst_y } else { height as usize - 1 - dst_y };
        for x in 0..width as usize {
            let sp = (src_y * width as usize + x) * bytes_per_px;
            let dp = (dst_y * width as usize + x) * 4;
            match bytes_per_px {
                4 => {
                    rgba[dp] = pixels[sp + 2];
                    rgba[dp + 1] = pixels[sp + 1];
                    rgba[dp + 2] = pixels[sp];
                    rgba[dp + 3] = pixels[sp + 3];
                }
                3 => {
                    rgba[dp] = pixels[sp + 2];
                    rgba[dp + 1] = pixels[sp + 1];
                    rgba[dp + 2] = pixels[sp];
                    rgba[dp + 3] = 255;
                }
                1 => {
                    let g = pixels[sp];
                    rgba[dp] = g;
                    rgba[dp + 1] = g;
                    rgba[dp + 2] = g;
                    rgba[dp + 3] = 255;
                }
                _ => return None,
            }
        }
    }
    Some((width, height, rgba))
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(body);
    let crc = crc32_ieee(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = width as usize * 4;
    let raw_len = height as usize * (1 + stride);
    let mut raw = Vec::with_capacity(raw_len);
    for y in 0..height as usize {
        raw.push(0); // PNG filter type 0 (None)
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }

    // Adler-32
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in &raw {
        s1 = (s1 + u32::from(b)) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    let adler = (s2 << 16) | s1;

    // Zlib stored deflate stream（不依赖外部压缩 crate）
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let mut pos = 0usize;
    while pos < raw.len() {
        let take = (raw.len() - pos).min(65_535);
        let is_final = u8::from(pos + take == raw.len());
        zlib.push(is_final);
        let len16 = take as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        zlib.extend_from_slice(&raw[pos..pos + take]);
        pos += take;
    }
    if raw.is_empty() {
        zlib.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    zlib.extend_from_slice(&adler.to_be_bytes());

    let mut png = Vec::with_capacity(64 + zlib.len());
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // RGBA
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_domain::platform::{ZAR_FOOTER_LEN, ZAR_MAGIC, ZAR_VERSION};
    use std::io::Write;

    fn make_tga_32(w: u16, h: u16, top_down: bool, rgba_pixels: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; 18 + rgba_pixels.len()];
        out[2] = 2; // uncompressed true-color
        out[12..14].copy_from_slice(&w.to_le_bytes());
        out[14..16].copy_from_slice(&h.to_le_bytes());
        out[16] = 32;
        out[17] = if top_down { 0x20 } else { 0x00 };
        for i in (0..rgba_pixels.len()).step_by(4) {
            out[18 + i] = rgba_pixels[i + 2];
            out[18 + i + 1] = rgba_pixels[i + 1];
            out[18 + i + 2] = rgba_pixels[i];
            out[18 + i + 3] = rgba_pixels[i + 3];
        }
        out
    }

    fn make_test_wua_with_tga(tga_bytes: &[u8]) -> Vec<u8> {
        let mut blocks = vec![0u8; ZAR_BLOCK_LEN];
        blocks[..tga_bytes.len()].copy_from_slice(tga_bytes);

        let mut records = vec![0u8; ZAR_RECORD_LEN as usize];
        records[0..8].copy_from_slice(&0u64.to_be_bytes());
        records[8..10].copy_from_slice(&((ZAR_BLOCK_LEN - 1) as u16).to_be_bytes());

        let mut names = Vec::new();
        let push_name = |buf: &mut Vec<u8>, s: &str| -> u32 {
            let off = buf.len() as u32;
            buf.push(s.len() as u8);
            buf.extend_from_slice(s.as_bytes());
            off
        };
        let n_title = push_name(&mut names, "00050000101c9400_v0");
        let n_meta = push_name(&mut names, "meta");
        let n_icon = push_name(&mut names, "iconTex.tga");

        let mut tree = Vec::new();
        let mut push_dir = |name_word: u32, first_child: u32, count: u32| {
            tree.extend_from_slice(&name_word.to_be_bytes());
            tree.extend_from_slice(&first_child.to_be_bytes());
            tree.extend_from_slice(&count.to_be_bytes());
            tree.extend_from_slice(&0u32.to_be_bytes());
        };
        // Node 0: root -> child 1
        push_dir(0x7FFF_FFFF, 1, 1);
        // Node 1: 00050000101c9400_v0 -> child 2
        push_dir(n_title, 2, 1);
        // Node 2: meta -> child 3
        push_dir(n_meta, 3, 1);
        // Node 3: iconTex.tga (file)
        tree.extend_from_slice(&(0x8000_0000u32 | n_icon).to_be_bytes());
        tree.extend_from_slice(&0u32.to_be_bytes());
        tree.extend_from_slice(&(tga_bytes.len() as u32).to_be_bytes());
        tree.extend_from_slice(&0u32.to_be_bytes());

        let mut file = Vec::new();
        let blocks_off = 0u64;
        file.extend_from_slice(&blocks);
        let records_off = file.len() as u64;
        file.extend_from_slice(&records);
        let names_off = file.len() as u64;
        file.extend_from_slice(&names);
        let tree_off = file.len() as u64;
        file.extend_from_slice(&tree);
        let total_size = file.len() as u64 + ZAR_FOOTER_LEN as u64;

        let mut footer = vec![0u8; ZAR_FOOTER_LEN];
        let secs = [
            (blocks_off, blocks.len() as u64),
            (records_off, records.len() as u64),
            (names_off, names.len() as u64),
            (tree_off, tree.len() as u64),
            (total_size - ZAR_FOOTER_LEN as u64, 0u64),
            (total_size - ZAR_FOOTER_LEN as u64, 0u64),
        ];
        for (i, (off, sz)) in secs.iter().enumerate() {
            footer[i * 16..i * 16 + 8].copy_from_slice(&off.to_be_bytes());
            footer[i * 16 + 8..i * 16 + 16].copy_from_slice(&sz.to_be_bytes());
        }
        footer[128..136].copy_from_slice(&total_size.to_be_bytes());
        footer[136..140].copy_from_slice(&ZAR_VERSION.to_be_bytes());
        footer[140..144].copy_from_slice(&ZAR_MAGIC.to_be_bytes());
        file.extend_from_slice(&footer);
        file
    }

    #[test]
    fn rejects_unknown_platform() {
        assert!(extract_cover("nes", Path::new("/nonexistent.nes")).is_none());
        assert!(extract_cover("arcade", Path::new("/nonexistent.zip")).is_none());
    }

    #[test]
    fn missing_file_returns_none() {
        assert!(extract_cover("psp", Path::new("/nonexistent/foo.iso")).is_none());
        assert!(extract_cover("java", Path::new("/nonexistent/foo.jar")).is_none());
    }

    #[test]
    fn nds_and_3ds_are_not_extracted() {
        // 用户裁决：仅开放需自包含高质量图标的 PSP / PSV / Wii U / Java 内嵌封面。
        assert!(extract_cover("nds", Path::new("/nonexistent/foo.nds")).is_none());
        assert!(extract_cover("3ds", Path::new("/nonexistent/foo.cci")).is_none());
    }

    #[test]
    fn psv_extracts_icon0_from_unpacked_dir_and_vpk() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrobox_psv_cover_{nonce}"));
        let dir_title = root.join("PCSA00017");
        std::fs::create_dir_all(dir_title.join("sce_sys")).unwrap();
        let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRfake_psv_icon";
        std::fs::write(dir_title.join("eboot.bin"), b"SCE\0dummy").unwrap();
        std::fs::write(dir_title.join("sce_sys/icon0.png"), png).unwrap();

        assert_eq!(
            extract_cover("psv", &dir_title.join("eboot.bin")).as_deref(),
            Some(png.as_slice())
        );

        let vpk = root.join("game.vpk");
        let file = std::fs::File::create(&vpk).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("sce_sys/icon0.png", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(png).unwrap();
        zip.finish().unwrap();
        assert_eq!(extract_cover("psv", &vpk).as_deref(), Some(png.as_slice()));

        // Nested NoNpDrm ZIP with mixed casing (must match without matching sibling folders)
        let mixed_zip = root.join("nested_nonpdrm.zip");
        {
            let file = std::fs::File::create(&mixed_zip).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            zip.start_file("app/PCSA00017/Sce_Sys/Icon0.Png", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(png).unwrap();
            zip.finish().unwrap();
        }
        assert_eq!(extract_cover("psv", &mixed_zip).as_deref(), Some(png.as_slice()));

        let mixed_dir = root.join("PCSA00018");
        std::fs::create_dir_all(mixed_dir.join("Sce_Sys")).unwrap();
        std::fs::write(mixed_dir.join("EBOOT.BIN"), b"SCE\0dummy").unwrap();
        std::fs::write(mixed_dir.join("Sce_Sys/Icon0.Png"), png).unwrap();
        assert_eq!(
            extract_cover("psv", &mixed_dir.join("EBOOT.BIN")).as_deref(),
            Some(png.as_slice())
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wiiu_extracts_loadiine_and_wua_tga_to_png() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrobox_wiiu_cover_{nonce}"));
        let title_dir = root.join("SampleGame");
        std::fs::create_dir_all(title_dir.join("code")).unwrap();
        std::fs::create_dir_all(title_dir.join("meta")).unwrap();
        let rpx = title_dir.join("code/app.rpx");
        std::fs::write(&rpx, b"\x7FELF\x01\x02\x01\xCA").unwrap();

        let rgba = [
            255u8, 0, 0, 255, // top-left (in top-down TGA) -> red
            0, 255, 0, 255,
            0, 0, 255, 255,
            255, 255, 0, 255,
        ];
        // Loadiine: bottom-up 2x2 RGBA TGA -> swapped Y inside decoder -> valid PNG
        let tga = make_tga_32(2, 2, false, &rgba);
        std::fs::write(title_dir.join("meta/iconTex.tga"), &tga).unwrap();
        let png = extract_cover("wiiu", &rpx).expect("loadiine iconTex.tga -> PNG");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(&png[16..24], &[0, 0, 0, 2, 0, 0, 0, 2]); // 2x2 IHDR

        // WUA ZArchive containing 00050000101c9400_v0/meta/iconTex.tga
        let wua = root.join("sample.wua");
        std::fs::write(&wua, make_test_wua_with_tga(&tga)).unwrap();
        let wua_png = extract_cover("wiiu", &wua).expect("wua ZArchive iconTex.tga -> PNG");
        assert!(wua_png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(&wua_png[16..24], &[0, 0, 0, 2, 0, 0, 0, 2]);

        let _ = std::fs::remove_dir_all(&root);
    }
}
