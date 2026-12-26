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
use retrobox_domain::platform::{
    find_zar_child, list_wua_titles, open_zar_index, open_zar_index_from, parse_zar_node,
    read_zar_name, ZarIndexOf, ZarNode, ZAR_BLOCK_LEN, ZAR_NODE_LEN, ZAR_RECORD_LEN,
};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// 当前平台是否支持从 ROM / 游戏包内直接提取高质量内置图标封面。
pub fn supports_embedded_cover(platform: &str) -> bool {
    matches!(platform, "psp" | "psv" | "wiiu" | "java")
}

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

fn read_ci_path(base: &Path, segments: &[&str]) -> Option<PathBuf> {
    let mut cur = base.to_path_buf();
    for (idx, seg) in segments.iter().enumerate() {
        let child = find_ci_child(&cur, seg)?;
        if idx + 1 < segments.len() && !child.is_dir() {
            return None;
        }
        cur = child;
    }
    cur.is_file().then_some(cur)
}

fn read_psv_dir_icon(sce_sys: &Path) -> Option<Vec<u8>> {
    for rel in [
        &["icon0.png"][..],
        &["livearea", "contents", "bg.png"],
        &["livearea", "contents", "startup.png"],
        &["pic0.png"],
    ] {
        if let Some(icon) = read_ci_path(sce_sys, rel) {
            if let Some(data) = read_bounded_file(&icon, MAX_EMBEDDED_ICON_BYTES) {
                if data.starts_with(b"\x89PNG\r\n\x1a\n") {
                    return Some(data);
                }
            }
        }
    }
    None
}

/// PS Vita：支持 NoNpDrm 解包目录 `sce_sys/icon0.png`（不区分大小写，兼容 `livearea` / 上级目录）
/// 与 `.vpk`/`.zip` 归档内嵌（含子目录）`sce_sys/icon0.png`。
fn extract_psv(rom: &Path) -> Option<Vec<u8>> {
    let is_eboot = rom
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("eboot.bin") || n.eq_ignore_ascii_case("param.sfo"));
    if is_eboot || rom.is_dir() {
        let start = if rom.is_dir() {
            Some(rom)
        } else {
            rom.parent()
        };
        let mut cur = start;
        for _ in 0..3 {
            let Some(dir) = cur else { break };
            if dir
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("sce_sys"))
                && dir.is_dir()
            {
                if let Some(png) = read_psv_dir_icon(dir) {
                    return Some(png);
                }
            }
            if let Some(sce_sys) = find_ci_child(dir, "sce_sys").filter(|p| p.is_dir()) {
                if let Some(png) = read_psv_dir_icon(&sce_sys) {
                    return Some(png);
                }
            }
            cur = dir.parent();
        }
        return None;
    }

    let file = std::fs::File::open(rom).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut best: Option<(u8, Vec<u8>)> = None;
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
        let rank = if norm == "sce_sys/icon0.png" || norm.ends_with("/sce_sys/icon0.png") {
            0u8
        } else if norm == "sce_sys/livearea/contents/bg.png"
            || norm.ends_with("/sce_sys/livearea/contents/bg.png")
        {
            1u8
        } else if norm == "sce_sys/livearea/contents/startup.png"
            || norm.ends_with("/sce_sys/livearea/contents/startup.png")
        {
            2u8
        } else if norm == "sce_sys/pic0.png" || norm.ends_with("/sce_sys/pic0.png") {
            3u8
        } else {
            continue;
        };
        if best.as_ref().is_some_and(|(best_rank, _)| *best_rank <= rank) {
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
            if rank == 0 {
                return Some(data);
            }
            best = Some((rank, data));
        }
    }
    best.map(|(_, data)| data)
}

fn read_wiiu_meta_dir_icon(meta_dir: &Path) -> Option<Vec<u8>> {
    for stem in ["iconTex", "bootTvTex"] {
        let png_name = format!("{stem}.png");
        if let Some(png_path) = find_ci_child(meta_dir, &png_name).filter(|p| p.is_file()) {
            if let Some(data) = read_bounded_file(&png_path, MAX_EMBEDDED_ICON_BYTES) {
                if data.starts_with(b"\x89PNG\r\n\x1a\n") {
                    return Some(data);
                }
            }
        }
        let tga_name = format!("{stem}.tga");
        if let Some(tga_path) = find_ci_child(meta_dir, &tga_name).filter(|p| p.is_file()) {
            if let Some(tga) = read_bounded_file(&tga_path, MAX_EMBEDDED_ICON_BYTES) {
                if let Some(png) = tga_to_png(&tga) {
                    return Some(png);
                }
            }
        }
    }
    None
}

/// Wii U：Loadiine `code/*.rpx` / 目录 `meta/iconTex.{png,tga}`、`.wua` ZArchive 或 `.zip` 归档（含内嵌 `.wua`）提取图标。
fn extract_wiiu(rom: &Path) -> Option<Vec<u8>> {
    if rom.is_dir() {
        if let Some(meta) = find_ci_child(rom, "meta").filter(|p| p.is_dir()) {
            return read_wiiu_meta_dir_icon(&meta);
        }
        return None;
    }
    let ext = rom
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let is_tmd = rom
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"));

    if ext == "rpx" || is_tmd {
        let mut cur = rom.parent();
        for _ in 0..3 {
            let Some(dir) = cur else { break };
            if let Some(meta) = find_ci_child(dir, "meta").filter(|p| p.is_dir()) {
                if let Some(png) = read_wiiu_meta_dir_icon(&meta) {
                    return Some(png);
                }
            }
            cur = dir.parent();
        }
        if is_tmd {
            return extract_wiiu_nus_icon_png(rom);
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

struct SubSliceReader<R> {
    inner: R,
    start: u64,
    len: u64,
    pos: u64,
}

impl<R: Read + Seek> SubSliceReader<R> {
    fn new(mut inner: R, start: u64, len: u64) -> std::io::Result<Self> {
        inner.seek(SeekFrom::Start(start))?;
        Ok(Self {
            inner,
            start,
            len,
            pos: 0,
        })
    }
}

impl<R: Read + Seek> Read for SubSliceReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.len {
            return Ok(0);
        }
        let avail = (self.len - self.pos).min(buf.len() as u64) as usize;
        let n = self.inner.read(&mut buf[..avail])?;
        self.pos = self.pos.saturating_add(n as u64);
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for SubSliceReader<R> {
    fn seek(&mut self, style: SeekFrom) -> std::io::Result<u64> {
        let target: i128 = match style {
            SeekFrom::Start(v) => i128::from(v),
            SeekFrom::End(v) => i128::from(self.len) + i128::from(v),
            SeekFrom::Current(v) => i128::from(self.pos) + i128::from(v),
        };
        if target < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seek before slice start",
            ));
        }
        let clamped = u64::try_from(target).unwrap_or(self.len).min(self.len);
        self.inner.seek(SeekFrom::Start(self.start + clamped))?;
        self.pos = clamped;
        Ok(self.pos)
    }
}

fn extract_wiiu_zip_icon_png(rom: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(rom).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut best_raw: Option<(u8, bool, Vec<u8>)> = None; // (rank: (addon*4 + kind), is_png, bytes)
    let mut stored_wua: Option<(u64, u64)> = None;
    let mut small_compressed_wua_idx: Option<usize> = None;
    const MAX_MEM_WUA_BYTES: u64 = 16 * 1024 * 1024;
    let path_is_addon = |norm: &str| {
        norm.split('/').any(|seg| {
            retrobox_domain::save::extract_title_id_hint("wiiu", seg)
                .is_some_and(|tid| retrobox_domain::save::wiiu_is_addon_or_system_title_id(&tid))
        })
    };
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
        if norm.ends_with(".wua") {
            if entry.compression() == zip::CompressionMethod::Stored && stored_wua.is_none() {
                stored_wua = Some((entry.data_start(), entry.compressed_size()));
            } else if entry.size() <= MAX_MEM_WUA_BYTES && small_compressed_wua_idx.is_none() {
                small_compressed_wua_idx = Some(idx);
            }
            continue;
        }
        let is_addon = path_is_addon(&norm);
        let (kind_rank, is_png) = if norm == "meta/icontex.png" || norm.ends_with("/meta/icontex.png") {
            (0u8, true)
        } else if norm == "meta/icontex.tga" || norm.ends_with("/meta/icontex.tga") {
            (1u8, false)
        } else if norm == "meta/boottvtex.png" || norm.ends_with("/meta/boottvtex.png") {
            (2u8, true)
        } else if norm == "meta/boottvtex.tga" || norm.ends_with("/meta/boottvtex.tga") {
            (3u8, false)
        } else {
            continue;
        };
        let rank = u8::from(is_addon) * 4 + kind_rank;
        if best_raw.as_ref().is_some_and(|(r, _, _)| *r <= rank) {
            continue;
        }
        let mut data = Vec::new();
        if entry
            .take(MAX_EMBEDDED_ICON_BYTES + 1)
            .read_to_end(&mut data)
            .is_ok()
            && data.len() <= MAX_EMBEDDED_ICON_BYTES as usize
        {
            if is_png && !data.starts_with(b"\x89PNG\r\n\x1a\n") {
                continue;
            }
            if rank == 0 {
                return Some(data);
            }
            best_raw = Some((rank, is_png, data));
        }
    }
    if let Some((_, is_png, data)) = best_raw {
        return if is_png { Some(data) } else { tga_to_png(&data) };
    }
    if let Some((start, len)) = stored_wua {
        if let Ok(raw_file) = std::fs::File::open(rom) {
            if let Ok(slice) = SubSliceReader::new(raw_file, start, len) {
                if let Some(zar) = open_zar_index_from(slice, len) {
                    if let Some(png) = extract_wua_icon_from_zar(zar) {
                        return Some(png);
                    }
                }
            }
        }
    }
    if let Some(idx) = small_compressed_wua_idx {
        if let Ok(entry) = archive.by_index(idx) {
            let mut wua_bytes = Vec::new();
            if entry
                .take(MAX_MEM_WUA_BYTES + 1)
                .read_to_end(&mut wua_bytes)
                .is_ok()
                && wua_bytes.len() as u64 <= MAX_MEM_WUA_BYTES
            {
                let len = wua_bytes.len() as u64;
                if let Some(zar) = open_zar_index_from(Cursor::new(wua_bytes), len) {
                    return extract_wua_icon_from_zar(zar);
                }
            }
        }
    }
    None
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
// Wii U WUP/NUS (title.tmd + title.tik + 00000000.app FST) 内嵌图标提取
// ============================================================================

const WIIU_COMMON_KEY: [u8; 16] = [
    0xD7, 0xB0, 0x04, 0x02, 0x65, 0x9B, 0xA2, 0xAB,
    0xD2, 0xCB, 0x0D, 0xB2, 0x7F, 0xA2, 0xB6, 0x56,
];

const AES_SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const AES_INV_SBOX: [u8; 256] = [
    0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
    0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
    0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
    0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
    0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
    0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
    0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
    0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
    0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
    0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
    0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
    0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
    0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
    0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
    0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
    0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
];

#[inline]
fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            p ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    p
}

fn aes128_expand_key(key: &[u8; 16]) -> [[u8; 16]; 11] {
    const RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];
    let mut rk = [[0u8; 16]; 11];
    rk[0] = *key;
    for r in 1..=10 {
        let prev = rk[r - 1];
        let mut t = [
            AES_SBOX[prev[13] as usize] ^ RCON[r - 1],
            AES_SBOX[prev[14] as usize],
            AES_SBOX[prev[15] as usize],
            AES_SBOX[prev[12] as usize],
        ];
        for i in 0..4 {
            t[i] ^= prev[i];
            rk[r][i] = t[i];
        }
        for col in 1..4 {
            let base = col * 4;
            for i in 0..4 {
                t[i] ^= prev[base + i];
                rk[r][base + i] = t[i];
            }
        }
    }
    rk
}

fn aes128_decrypt_block(rk: &[[u8; 16]; 11], block: &[u8; 16]) -> [u8; 16] {
    let mut s = *block;
    for i in 0..16 {
        s[i] ^= rk[10][i];
    }
    for round in (1..10).rev() {
        // InvShiftRows
        let t = s;
        s[1] = t[13];
        s[5] = t[1];
        s[9] = t[5];
        s[13] = t[9];
        s[2] = t[10];
        s[6] = t[14];
        s[10] = t[2];
        s[14] = t[6];
        s[3] = t[7];
        s[7] = t[11];
        s[11] = t[15];
        s[15] = t[3];
        // InvSubBytes + AddRoundKey
        for i in 0..16 {
            s[i] = AES_INV_SBOX[s[i] as usize] ^ rk[round][i];
        }
        // InvMixColumns
        for col in 0..4 {
            let b = col * 4;
            let (s0, s1, s2, s3) = (s[b], s[b + 1], s[b + 2], s[b + 3]);
            s[b] = gf_mul(s0, 14) ^ gf_mul(s1, 11) ^ gf_mul(s2, 13) ^ gf_mul(s3, 9);
            s[b + 1] = gf_mul(s0, 9) ^ gf_mul(s1, 14) ^ gf_mul(s2, 11) ^ gf_mul(s3, 13);
            s[b + 2] = gf_mul(s0, 13) ^ gf_mul(s1, 9) ^ gf_mul(s2, 14) ^ gf_mul(s3, 11);
            s[b + 3] = gf_mul(s0, 11) ^ gf_mul(s1, 13) ^ gf_mul(s2, 9) ^ gf_mul(s3, 14);
        }
    }
    // Final round: InvShiftRows + InvSubBytes + AddRoundKey(0)
    let t = s;
    s[1] = t[13];
    s[5] = t[1];
    s[9] = t[5];
    s[13] = t[9];
    s[2] = t[10];
    s[6] = t[14];
    s[10] = t[2];
    s[14] = t[6];
    s[3] = t[7];
    s[7] = t[11];
    s[11] = t[15];
    s[15] = t[3];
    for i in 0..16 {
        s[i] = AES_INV_SBOX[s[i] as usize] ^ rk[0][i];
    }
    s
}

fn aes128_cbc_decrypt_in_place(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    let rk = aes128_expand_key(key);
    let mut prev = *iv;
    for chunk in data.chunks_exact_mut(16) {
        let ct: [u8; 16] = chunk.try_into().unwrap();
        let mut pt = aes128_decrypt_block(&rk, &ct);
        for i in 0..16 {
            pt[i] ^= prev[i];
        }
        chunk.copy_from_slice(&pt);
        prev = ct;
    }
}

struct NusTmdContent {
    cid: u32,
    index: u16,
    ctype: u16,
}

fn parse_nus_tmd_contents(tmd: &[u8]) -> Option<Vec<NusTmdContent>> {
    if tmd.len() < 4 {
        return None;
    }
    let sig_type = u32::from_be_bytes([tmd[0], tmd[1], tmd[2], tmd[3]]);
    let header_off = match sig_type {
        0x0001_0003 => 0x240usize,
        0x0001_0004 => 0x140usize,
        0x0001_0005 => 0x080usize,
        _ => return None,
    };
    let cnt_slice = tmd.get(header_off + 0x9E..header_off + 0xA0)?;
    let count = u16::from_be_bytes([cnt_slice[0], cnt_slice[1]]) as usize;
    let table_off = header_off + 0xC4 + 64 * 36;
    if count == 0 || tmd.len() < table_off + count * 48 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let rec = &tmd[table_off + i * 48..table_off + (i + 1) * 48];
        out.push(NusTmdContent {
            cid: u32::from_be_bytes([rec[0], rec[1], rec[2], rec[3]]),
            index: u16::from_be_bytes([rec[4], rec[5]]),
            ctype: u16::from_be_bytes([rec[6], rec[7]]),
        });
    }
    Some(out)
}

fn decrypt_nus_title_key(tik: &[u8]) -> Option<[u8; 16]> {
    if tik.len() < 0x220 {
        return None;
    }
    let tid = &tik[0x1DC..0x1E4];
    if tid[0] != 0x00 || tid[1] != 0x05 {
        return None;
    }
    let mut iv = [0u8; 16];
    iv[..8].copy_from_slice(tid);
    let mut key = [0u8; 16];
    key.copy_from_slice(&tik[0x1BF..0x1CF]);
    aes128_cbc_decrypt_in_place(&WIIU_COMMON_KEY, &iv, &mut key);
    Some(key)
}

fn extract_wiiu_nus_icon_png(tmd_path: &Path) -> Option<Vec<u8>> {
    let dir = tmd_path.parent()?;
    let tik_path = find_ci_child(dir, "title.tik").filter(|p| p.is_file())?;
    let tik = read_bounded_file(&tik_path, 64 * 1024)?;
    let title_key = decrypt_nus_title_key(&tik)?;

    let tmd = read_bounded_file(tmd_path, 4 * 1024 * 1024)?;
    let contents = parse_nus_tmd_contents(&tmd)?;
    let fst_content = contents.iter().find(|c| c.index == 0)?;
    let fst_path = find_ci_child(dir, &format!("{:08x}.app", fst_content.cid))
        .filter(|p| p.is_file())?;
    let mut fst = read_bounded_file(&fst_path, MAX_EMBEDDED_ICON_BYTES)?;
    let aligned_fst_len = fst.len() & !15;
    if aligned_fst_len < 0x40 {
        return None;
    }
    fst.truncate(aligned_fst_len);
    aes128_cbc_decrypt_in_place(&title_key, &[0u8; 16], &mut fst);
    if &fst[0..4] != b"FST\0" {
        return None;
    }
    let offset_factor = u32::from_be_bytes([fst[4], fst[5], fst[6], fst[7]]) as u64;
    let cluster_count = u32::from_be_bytes([fst[8], fst[9], fst[10], fst[11]]) as usize;
    if offset_factor == 0 || cluster_count == 0 || cluster_count >= 0x1000 {
        return None;
    }
    let entries_off = 0x20usize.checked_add(cluster_count.checked_mul(0x20)?)?;
    if entries_off + 16 > fst.len() || (fst[entries_off] & 1) == 0 {
        return None;
    }
    let entry_count = u32::from_be_bytes([
        fst[entries_off + 8],
        fst[entries_off + 9],
        fst[entries_off + 10],
        fst[entries_off + 11],
    ]) as usize;
    let names_off = entries_off.checked_add(entry_count.checked_mul(16)?)?;
    if entry_count == 0 || names_off >= fst.len() {
        return None;
    }
    let names = &fst[names_off..];

    // 遍历 FST 寻找根目录 `meta/` 下的 `iconTex.{png,tga}` 或 `bootTvTex.{png,tga}`
    let mut dir_stack: Vec<(usize, bool)> = vec![(entry_count, false)]; // (end_idx, is_meta_dir)
    let mut best: Option<(u8, bool, u64, usize, u16)> = None; // (rank, is_png, offset, size, cluster)
    for i in 1..entry_count {
        while dir_stack.len() > 1 && i >= dir_stack.last().unwrap().0 {
            dir_stack.pop();
        }
        let e = &fst[entries_off + i * 16..entries_off + (i + 1) * 16];
        let type_name = u32::from_be_bytes([e[0], e[1], e[2], e[3]]);
        let flags = (type_name >> 24) as u8;
        let name_off = (type_name & 0x00FF_FFFF) as usize;
        let name_bytes = names.get(name_off..)?;
        let nul = name_bytes.iter().position(|&b| b == 0)?;
        let name = std::str::from_utf8(&name_bytes[..nul]).ok()?;
        let is_dir = (flags & 1) != 0;
        let is_link = (flags & 0x80) != 0;
        if is_dir {
            let end_idx = u32::from_be_bytes([e[8], e[9], e[10], e[11]]) as usize;
            let is_meta = dir_stack.len() == 1 && name.eq_ignore_ascii_case("meta");
            dir_stack.push((end_idx.min(entry_count), is_meta));
            continue;
        }
        if is_link || !dir_stack.last().is_some_and(|&(_, in_meta)| in_meta) {
            continue;
        }
        let (rank, is_png) = if name.eq_ignore_ascii_case("iconTex.png") {
            (0u8, true)
        } else if name.eq_ignore_ascii_case("iconTex.tga") {
            (1u8, false)
        } else if name.eq_ignore_ascii_case("bootTvTex.png") {
            (2u8, true)
        } else if name.eq_ignore_ascii_case("bootTvTex.tga") {
            (3u8, false)
        } else {
            continue;
        };
        let file_off = u32::from_be_bytes([e[4], e[5], e[6], e[7]]) as u64 * offset_factor;
        let file_size = u32::from_be_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let cluster = u16::from_be_bytes([e[14], e[15]]);
        if file_size == 0 || file_size as u64 > MAX_EMBEDDED_ICON_BYTES || usize::from(cluster) >= cluster_count {
            continue;
        }
        if best.as_ref().is_none_or(|(br, ..)| rank < *br) {
            best = Some((rank, is_png, file_off, file_size, cluster));
        }
    }

    let (_, is_png, file_off, file_size, cluster) = best?;
    let hash_mode = fst[0x20 + usize::from(cluster) * 0x20 + 0x14];
    let content = contents.iter().find(|c| c.index == cluster)?;
    let app_path =
        find_ci_child(dir, &format!("{:08x}.app", content.cid)).filter(|p| p.is_file())?;
    let mut file = std::fs::File::open(&app_path).ok()?;
    let hashed = hash_mode == 2 || (content.ctype & 2) != 0;

    let raw = if hashed {
        const HASHED_BLOCK: u64 = 0x10000;
        const HASH_HEADER: usize = 0x400;
        const HASHED_DATA: usize = 0xFC00;
        let mut out = Vec::with_capacity(file_size);
        let mut hash_buf = vec![0u8; HASH_HEADER];
        let mut data_buf = vec![0u8; HASHED_DATA];
        while out.len() < file_size {
            let pos = file_off.checked_add(out.len() as u64)?;
            let blk = pos / HASHED_DATA as u64;
            let within = (pos % HASHED_DATA as u64) as usize;
            file.seek(SeekFrom::Start(blk.checked_mul(HASHED_BLOCK)?)).ok()?;
            file.read_exact(&mut hash_buf).ok()?;
            file.read_exact(&mut data_buf).ok()?;
            aes128_cbc_decrypt_in_place(&title_key, &[0u8; 16], &mut hash_buf);
            let h0_off = ((blk % 16) as usize) * 20;
            let data_iv: [u8; 16] = hash_buf[h0_off..h0_off + 16].try_into().ok()?;
            aes128_cbc_decrypt_in_place(&title_key, &data_iv, &mut data_buf);
            let take = (HASHED_DATA - within).min(file_size - out.len());
            out.extend_from_slice(&data_buf[within..within + take]);
        }
        out
    } else {
        let aligned_start = file_off & !15;
        let delta = (file_off - aligned_start) as usize;
        let aligned_len = (delta + file_size + 15) & !15;
        let mut iv = [0u8; 16];
        if aligned_start == 0 {
            iv[0] = (cluster >> 8) as u8;
            iv[1] = cluster as u8;
        } else {
            file.seek(SeekFrom::Start(aligned_start - 16)).ok()?;
            file.read_exact(&mut iv).ok()?;
        }
        let mut buf = vec![0u8; aligned_len];
        file.seek(SeekFrom::Start(aligned_start)).ok()?;
        file.read_exact(&mut buf).ok()?;
        aes128_cbc_decrypt_in_place(&title_key, &iv, &mut buf);
        buf[delta..delta + file_size].to_vec()
    };

    if is_png {
        raw.starts_with(b"\x89PNG\r\n\x1a\n").then_some(raw)
    } else {
        tga_to_png(&raw)
    }
}

// ============================================================================
// ZArchive (.wua) 最小只读解析：查找 <titleId_v*>/meta/iconTex.{png,tga}
// ============================================================================

const MAX_ICON_BYTES: u64 = 16 * 1024 * 1024;

fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn lookup_icon_in_meta_dir(
    tree: &[u8],
    names: &[u8],
    total_nodes: u32,
    stream_limit: u64,
    first_child: u32,
    count: u32,
) -> Option<(u8, u64, u64, bool)> {
    for (rank, (name, is_png)) in [
        ("icontex.png", true),
        ("icontex.tga", false),
        ("boottvtex.png", true),
        ("boottvtex.tga", false),
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(ZarNode::File { offset, size }) = find_zar_child(
            tree,
            names,
            total_nodes,
            stream_limit,
            first_child,
            count,
            name,
        ) {
            return Some((rank as u8, offset, size, is_png));
        }
    }
    None
}

/// 从 `.wua` ZArchive 目录根提取 Wii U 16 位十六进制标题 ID（优先基础游戏 `00050000xxxxxxxx`）。
pub(crate) fn extract_wua_title_id(path: &Path) -> Option<String> {
    let titles = list_wua_titles(path);
    titles
        .iter()
        .find(|(tid, _)| tid.starts_with("00050000"))
        .or_else(|| titles.first())
        .map(|(tid, _)| tid.clone())
}

fn extract_wua_icon_png(path: &Path) -> Option<Vec<u8>> {
    extract_wua_icon_from_zar(open_zar_index(path)?)
}

fn extract_wua_icon_from_zar<R: Read + Seek>(mut zar: ZarIndexOf<R>) -> Option<Vec<u8>> {
    let (_, ZarNode::Dir { first_child, count }) =
        parse_zar_node(zar.tree.get(0..ZAR_NODE_LEN)?, zar.total_nodes, zar.stream_limit)?
    else {
        return None;
    };

    // 遍历整个目录树，优先基础游戏 `00050000*` 与 `iconTex.{png,tga}`，兼顾嵌套目录与 `bootTvTex` 兜底。
    let mut visited = vec![false; zar.total_nodes as usize];
    if !visited.is_empty() {
        visited[0] = true;
    }
    let mut stack: Vec<(u32, u32, bool, u8)> = vec![(first_child, count, false, 0)];
    let mut best: Option<((bool, u8, u8), u64, u64, bool)> = None;

    while let Some((fc, cnt, is_addon_branch, depth)) = stack.pop() {
        for idx in fc..fc.saturating_add(cnt) {
            if visited.get(idx as usize).copied().unwrap_or(true) {
                continue;
            }
            visited[idx as usize] = true;
            let off = idx as usize * ZAR_NODE_LEN;
            let Some((name_off, ZarNode::Dir { first_child: sf, count: sc })) = zar
                .tree
                .get(off..off + ZAR_NODE_LEN)
                .and_then(|n| parse_zar_node(n, zar.total_nodes, zar.stream_limit))
            else {
                continue;
            };
            let dir_name = read_zar_name(&zar.names, name_off).unwrap_or_default();
            if dir_name.eq_ignore_ascii_case("meta") {
                if let Some((kind_rank, foff, fsize, is_png)) = lookup_icon_in_meta_dir(
                    &zar.tree,
                    &zar.names,
                    zar.total_nodes,
                    zar.stream_limit,
                    sf,
                    sc,
                ) {
                    let score = (is_addon_branch, kind_rank, depth);
                    if best.as_ref().is_none_or(|(bscore, _, _, _)| score < *bscore) {
                        best = Some((score, foff, fsize, is_png));
                    }
                }
            } else if depth < 6 {
                let addon = is_addon_branch
                    || retrobox_domain::save::extract_title_id_hint("wiiu", dir_name)
                        .is_some_and(|tid| {
                            retrobox_domain::save::wiiu_is_addon_or_system_title_id(&tid)
                        });
                stack.push((sf, sc, addon, depth + 1));
            }
        }
    }

    let (_, file_off, file_size, is_png) = best?;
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
        .filter(|out| !out.is_empty() && out.len() <= ZAR_BLOCK_LEN)
}

fn read_zar_stream_range<R: Read + Seek>(
    f: &mut R,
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

fn expand_tga_16(lo: u8, hi: u8, has_alpha_bit: bool) -> [u8; 4] {
    let val = u16::from_le_bytes([lo, hi]);
    let r5 = ((val >> 10) & 0x1F) as u8;
    let g5 = ((val >> 5) & 0x1F) as u8;
    let b5 = (val & 0x1F) as u8;
    let r = (r5 << 3) | (r5 >> 2);
    let g = (g5 << 3) | (g5 >> 2);
    let b = (b5 << 3) | (b5 >> 2);
    let a = if has_alpha_bit {
        if (val & 0x8000) != 0 { 255 } else { 0 }
    } else {
        255
    };
    [r, g, b, a]
}

fn decode_tga_to_rgba(raw: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if raw.len() < 18 {
        return None;
    }
    let id_len = usize::from(raw[0]);
    let color_map_type = raw[1];
    let image_type = raw[2];
    let cmap_first = usize::from(u16::from_le_bytes([raw[3], raw[4]]));
    let cmap_len = usize::from(u16::from_le_bytes([raw[5], raw[6]]));
    let cmap_bpp = raw[7];
    let width = u32::from(u16::from_le_bytes([raw[12], raw[13]]));
    let height = u32::from(u16::from_le_bytes([raw[14], raw[15]]));
    let bpp = raw[16];
    let descriptor = raw[17];

    if width == 0 || height == 0 || width > 2048 || height > 2048 {
        return None;
    }
    let is_colormapped = matches!(image_type, 1 | 9);
    if is_colormapped && color_map_type != 1 {
        return None;
    }
    if !is_colormapped && color_map_type != 0 {
        return None;
    }

    let cmap_entry_bytes = if color_map_type == 1 {
        match cmap_bpp {
            15 | 16 => 2usize,
            24 => 3usize,
            32 => 4usize,
            _ => return None,
        }
    } else {
        0usize
    };
    let cmap_bytes_len = cmap_len.checked_mul(cmap_entry_bytes)?;
    let cmap_start = 18usize.checked_add(id_len)?;
    let data_start = cmap_start.checked_add(cmap_bytes_len)?;
    let cmap_raw = raw.get(cmap_start..data_start)?;
    let data = raw.get(data_start..)?;

    let bytes_per_px = match (image_type, bpp) {
        (1 | 9, 8) => 1usize,
        (1 | 9, 16) => 2usize,
        (2 | 10, 15 | 16) => 2usize,
        (2 | 10, 24) => 3usize,
        (2 | 10, 32) => 4usize,
        (3 | 11, 8) => 1usize,
        _ => return None,
    };

    let pixel_count = (width as usize).checked_mul(height as usize)?;
    let expected_bytes = pixel_count.checked_mul(bytes_per_px)?;
    let mut pixels = vec![0u8; expected_bytes];
    if matches!(image_type, 1 | 2 | 3) {
        if data.len() < expected_bytes {
            return None;
        }
        pixels.copy_from_slice(&data[..expected_bytes]);
    } else {
        // RLE（image_type 9, 10 或 11）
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
    let alpha_bits_16 = (descriptor & 0x0F) > 0;
    let mut rgba = vec![0u8; pixel_count * 4];
    for dst_y in 0..height as usize {
        let src_y = if top_down { dst_y } else { height as usize - 1 - dst_y };
        for x in 0..width as usize {
            let sp = (src_y * width as usize + x) * bytes_per_px;
            let dp = (dst_y * width as usize + x) * 4;
            if is_colormapped {
                let raw_idx = if bytes_per_px == 1 {
                    usize::from(pixels[sp])
                } else {
                    usize::from(u16::from_le_bytes([pixels[sp], pixels[sp + 1]]))
                };
                let pal_idx = raw_idx.checked_sub(cmap_first)?;
                if pal_idx >= cmap_len {
                    return None;
                }
                let cp = pal_idx * cmap_entry_bytes;
                match cmap_entry_bytes {
                    4 => {
                        rgba[dp] = cmap_raw[cp + 2];
                        rgba[dp + 1] = cmap_raw[cp + 1];
                        rgba[dp + 2] = cmap_raw[cp];
                        rgba[dp + 3] = cmap_raw[cp + 3];
                    }
                    3 => {
                        rgba[dp] = cmap_raw[cp + 2];
                        rgba[dp + 1] = cmap_raw[cp + 1];
                        rgba[dp + 2] = cmap_raw[cp];
                        rgba[dp + 3] = 255;
                    }
                    2 => {
                        let px = expand_tga_16(cmap_raw[cp], cmap_raw[cp + 1], alpha_bits_16);
                        rgba[dp..dp + 4].copy_from_slice(&px);
                    }
                    _ => return None,
                }
                continue;
            }
            match (image_type, bytes_per_px) {
                (_, 4) => {
                    rgba[dp] = pixels[sp + 2];
                    rgba[dp + 1] = pixels[sp + 1];
                    rgba[dp + 2] = pixels[sp];
                    rgba[dp + 3] = pixels[sp + 3];
                }
                (_, 3) => {
                    rgba[dp] = pixels[sp + 2];
                    rgba[dp + 1] = pixels[sp + 1];
                    rgba[dp + 2] = pixels[sp];
                    rgba[dp + 3] = 255;
                }
                (_, 2) => {
                    let px = expand_tga_16(pixels[sp], pixels[sp + 1], alpha_bits_16);
                    rgba[dp..dp + 4].copy_from_slice(&px);
                }
                (_, 1) => {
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
        let wua_bytes = make_test_wua_with_tga(&tga);
        std::fs::write(&wua, &wua_bytes).unwrap();
        let wua_png = extract_cover("wiiu", &wua).expect("wua ZArchive iconTex.tga -> PNG");
        assert!(wua_png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(&wua_png[16..24], &[0, 0, 0, 2, 0, 0, 0, 2]);

        // Stored .wua nested inside .zip (covers single-image Wii U zip packages)
        let wua_zip = root.join("wrapped_wua.zip");
        {
            let file = std::fs::File::create(&wua_zip).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            zip.start_file(
                "Sample.wua",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            std::io::Write::write_all(&mut zip, &wua_bytes).unwrap();
            zip.finish().unwrap();
        }
        let zip_wua_png =
            extract_cover("wiiu", &wua_zip).expect("stored wua inside zip -> PNG");
        assert_eq!(zip_wua_png, wua_png);

        // 16-bit TGA (RGB555/ARGB1555)
        let mut tga16 = vec![0u8; 18 + 8];
        tga16[2] = 2;
        tga16[12..14].copy_from_slice(&2u16.to_le_bytes());
        tga16[14..16].copy_from_slice(&2u16.to_le_bytes());
        tga16[16] = 16;
        tga16[17] = 0x21; // top-down, 1-bit alpha
        tga16[18..20].copy_from_slice(&(0x8000u16 | (31 << 10)).to_le_bytes()); // opaque red
        tga16[20..22].copy_from_slice(&(0x8000u16 | (31 << 5)).to_le_bytes());  // opaque green
        tga16[22..24].copy_from_slice(&(0x8000u16 | 31).to_le_bytes());         // opaque blue
        tga16[24..26].copy_from_slice(&0x0000u16.to_le_bytes());                // transparent
        let (_w16, _h16, rgba16) = decode_tga_to_rgba(&tga16).expect("16-bit TGA");
        assert_eq!(&rgba16[0..4], &[255, 0, 0, 255]);
        assert_eq!(&rgba16[12..16], &[0, 0, 0, 0]);

        let _ = std::fs::remove_dir_all(&root);
    }

    fn aes128_encrypt_block(rk: &[[u8; 16]; 11], block: &[u8; 16]) -> [u8; 16] {
        let mut s = *block;
        for i in 0..16 {
            s[i] ^= rk[0][i];
        }
        for round in 1..10 {
            for b in &mut s {
                *b = AES_SBOX[*b as usize];
            }
            let t = s;
            s[1] = t[5];
            s[5] = t[9];
            s[9] = t[13];
            s[13] = t[1];
            s[2] = t[10];
            s[6] = t[14];
            s[10] = t[2];
            s[14] = t[6];
            s[3] = t[15];
            s[7] = t[3];
            s[11] = t[7];
            s[15] = t[11];
            for col in 0..4 {
                let b = col * 4;
                let (s0, s1, s2, s3) = (s[b], s[b + 1], s[b + 2], s[b + 3]);
                s[b] = gf_mul(s0, 2) ^ gf_mul(s1, 3) ^ s2 ^ s3;
                s[b + 1] = s0 ^ gf_mul(s1, 2) ^ gf_mul(s2, 3) ^ s3;
                s[b + 2] = s0 ^ s1 ^ gf_mul(s2, 2) ^ gf_mul(s3, 3);
                s[b + 3] = gf_mul(s0, 3) ^ s1 ^ s2 ^ gf_mul(s3, 2);
            }
            for i in 0..16 {
                s[i] ^= rk[round][i];
            }
        }
        for b in &mut s {
            *b = AES_SBOX[*b as usize];
        }
        let t = s;
        s[1] = t[5];
        s[5] = t[9];
        s[9] = t[13];
        s[13] = t[1];
        s[2] = t[10];
        s[6] = t[14];
        s[10] = t[2];
        s[14] = t[6];
        s[3] = t[15];
        s[7] = t[3];
        s[11] = t[7];
        s[15] = t[11];
        for i in 0..16 {
            s[i] ^= rk[10][i];
        }
        s
    }

    fn aes128_cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], plain: &[u8]) -> Vec<u8> {
        let rk = aes128_expand_key(key);
        let padded_len = (plain.len() + 15) & !15;
        let mut buf = vec![0u8; padded_len];
        buf[..plain.len()].copy_from_slice(plain);
        let mut prev = *iv;
        for chunk in buf.chunks_exact_mut(16) {
            let mut blk = [0u8; 16];
            for i in 0..16 {
                blk[i] = chunk[i] ^ prev[i];
            }
            let ct = aes128_encrypt_block(&rk, &blk);
            chunk.copy_from_slice(&ct);
            prev = ct;
        }
        buf
    }

    #[test]
    fn wiiu_nus_title_tmd_extracts_encrypted_icon_tga_to_png() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrobox_wiiu_nus_{nonce}"));
        std::fs::create_dir_all(&root).unwrap();

        let title_id: [u8; 8] = [0x00, 0x05, 0x00, 0x00, 0x10, 0x1c, 0x93, 0x00];
        let title_key: [u8; 16] = *b"0123456789abcdef";

        // 1. title.tik
        let mut tik = vec![0u8; 0x220];
        tik[0x1DC..0x1E4].copy_from_slice(&title_id);
        let mut tik_iv = [0u8; 16];
        tik_iv[..8].copy_from_slice(&title_id);
        let enc_key = aes128_cbc_encrypt(&WIIU_COMMON_KEY, &tik_iv, &title_key);
        tik[0x1BF..0x1CF].copy_from_slice(&enc_key[..16]);
        std::fs::write(root.join("title.tik"), &tik).unwrap();

        // 2. 2x2 TGA payload in cluster 1 (raw mode)
        let rgba = [
            255u8, 0, 0, 255,
            0, 255, 0, 255,
            0, 0, 255, 255,
            255, 255, 0, 255,
        ];
        let tga = make_tga_32(2, 2, true, &rgba);
        let mut cluster1_iv = [0u8; 16];
        cluster1_iv[1] = 1;
        let enc_app1 = aes128_cbc_encrypt(&title_key, &cluster1_iv, &tga);
        std::fs::write(root.join("00000001.app"), &enc_app1).unwrap();

        // 3. FST (cluster 0: FST, cluster 1: raw meta content)
        let mut fst = Vec::new();
        // Header (0x20)
        fst.extend_from_slice(b"FST\0");
        fst.extend_from_slice(&1u32.to_be_bytes()); // offset_factor = 1
        fst.extend_from_slice(&2u32.to_be_bytes()); // 2 clusters
        fst.extend_from_slice(&[0u8; 20]);
        // Cluster 0 + Cluster 1 (each 0x20 bytes, hash_mode = 0)
        fst.extend_from_slice(&[0u8; 0x40]);
        // Entries (3 entries: 0=root, 1=meta, 2=iconTex.tga)
        let mut names = vec![0u8]; // offset 0 = ""
        let meta_name_off = names.len() as u32;
        names.extend_from_slice(b"meta\0");
        let icon_name_off = names.len() as u32;
        names.extend_from_slice(b"iconTex.tga\0");
        // Entry 0: root dir (end=3)
        fst.extend_from_slice(&((1u32 << 24) | 0).to_be_bytes());
        fst.extend_from_slice(&0u32.to_be_bytes());
        fst.extend_from_slice(&3u32.to_be_bytes());
        fst.extend_from_slice(&0u32.to_be_bytes());
        // Entry 1: meta dir (parent=0, end=3)
        fst.extend_from_slice(&((1u32 << 24) | meta_name_off).to_be_bytes());
        fst.extend_from_slice(&0u32.to_be_bytes());
        fst.extend_from_slice(&3u32.to_be_bytes());
        fst.extend_from_slice(&0u32.to_be_bytes());
        // Entry 2: iconTex.tga (file, offset=0, size=tga.len(), cluster=1)
        fst.extend_from_slice(&icon_name_off.to_be_bytes());
        fst.extend_from_slice(&0u32.to_be_bytes());
        fst.extend_from_slice(&(tga.len() as u32).to_be_bytes());
        fst.extend_from_slice(&0u16.to_be_bytes());
        fst.extend_from_slice(&1u16.to_be_bytes());
        fst.extend_from_slice(&names);
        let enc_fst = aes128_cbc_encrypt(&title_key, &[0u8; 16], &fst);
        std::fs::write(root.join("00000000.app"), &enc_fst).unwrap();

        // 4. title.tmd (sig_type=0x00010004, 2 contents)
        let mut tmd = vec![0u8; 0xB04 + 2 * 48];
        tmd[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
        tmd[0x18C..0x194].copy_from_slice(&title_id);
        tmd[0x1DE..0x1E0].copy_from_slice(&2u16.to_be_bytes());
        // Content 0: cid=0, index=0, type=1
        tmd[0xB04..0xB08].copy_from_slice(&0u32.to_be_bytes());
        tmd[0xB08..0xB0A].copy_from_slice(&0u16.to_be_bytes());
        tmd[0xB0A..0xB0C].copy_from_slice(&1u16.to_be_bytes());
        tmd[0xB0C..0xB14].copy_from_slice(&(enc_fst.len() as u64).to_be_bytes());
        // Content 1: cid=1, index=1, type=1
        tmd[0xB34..0xB38].copy_from_slice(&1u32.to_be_bytes());
        tmd[0xB38..0xB3A].copy_from_slice(&1u16.to_be_bytes());
        tmd[0xB3A..0xB3C].copy_from_slice(&1u16.to_be_bytes());
        tmd[0xB3C..0xB44].copy_from_slice(&(enc_app1.len() as u64).to_be_bytes());
        let tmd_path = root.join("title.tmd");
        std::fs::write(&tmd_path, &tmd).unwrap();

        let png = extract_cover("wiiu", &tmd_path).expect("NUS title.tmd iconTex.tga -> PNG");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(&png[16..24], &[0, 0, 0, 2, 0, 0, 0, 2]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn psv_livearea_fallback_works_when_icon0_absent() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrobox_psv_fallback_{nonce}"));
        let dir_title = root.join("PCSA99999");
        std::fs::create_dir_all(dir_title.join("sce_sys/livearea/contents")).unwrap();
        let bg = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRfake_bg";
        std::fs::write(dir_title.join("eboot.bin"), b"SCE\0dummy").unwrap();
        std::fs::write(dir_title.join("sce_sys/livearea/contents/bg.png"), bg).unwrap();
        assert_eq!(
            extract_cover("psv", &dir_title.join("eboot.bin")).as_deref(),
            Some(bg.as_slice())
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
