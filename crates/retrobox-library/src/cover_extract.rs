//! 从 ROM 本身提取内嵌的游戏图标/封面（无需网络、无需旁路封面文件）。
//!
//! 支持（2026-12-23 实测）：
//! - NDS：NDS 头 0x68 的 bannerOffset（u32 LE）→ banner 0x20 的 32×32 4bpp 图标
//!   + 0x220 的 16 色 16-bit 调色板（`Common::Color` 的 A1B5G5R5 布局：0x8000 表示不透明）
//! - 3DS：NCSD 头（0x100 处 NCSD magic）分区表 → 分区 0 NCCH → ExeFS 目录 `icon`
//!   → SMDH：0x2040 小图标 24×24 / 0x24C0 大图标 48×48（RGB565）
//! - PSP：ISO9660 目录记录 `ICON0.PNG`（LBA×2048 起 size 字节，直接是 PNG）
//! - Java：.jar（zip）内 `icon.png` 或 `i.png`（直接是 PNG）
//!
//! 其它平台（arcade/nes/snes/gba/n64/pce/dreamcast/ps1/ps2/gc …）的 ROM
//! 格式本身不含内嵌封面图，返回 None。

use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;

/// 从 ROM 提取封面，返回 PNG 字节。找不到内嵌图或解析失败返回 None。
///
/// 后台线程调用（会读文件）；不要放在 UI 线程。
pub fn extract_cover(platform: &str, rom: &Path) -> Option<Vec<u8>> {
    match platform {
        "nds" => extract_nds(rom),
        "3ds" => extract_3ds(rom),
        "psp" => extract_psp(rom),
        "java" => extract_java(rom),
        _ => None,
    }
}

/// 把 RGBA8 像素编码成 PNG 字节。
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(out)
}

fn rgba_from_rgb565(data: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    for i in 0..width * height {
        let v = if i * 2 + 1 < data.len() {
            u16::from_le_bytes([data[i * 2], data[i * 2 + 1]])
        } else {
            0
        };
        let r = ((v >> 11) & 0x1f) as u8;
        let g = ((v >> 5) & 0x3f) as u8;
        let b = (v & 0x1f) as u8;
        out[i * 4] = (r << 3) | (r >> 2);
        out[i * 4 + 1] = (g << 2) | (g >> 4);
        out[i * 4 + 2] = (b << 3) | (b >> 2);
        out[i * 4 + 3] = 255;
    }
    out
}

/// NDS：banner ics 32×32 4bpp + 16 色 palette；palette 为 A1B5G5R5（bit15 = alpha）。
fn extract_nds(rom: &Path) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(rom).ok()?;
    let mut head = [0u8; 0x70];
    f.read_exact(&mut head).ok()?;
    let banner_off = u32::from_le_bytes(head[0x68..0x6c].try_into().ok()?);
    if banner_off < 0x200 {
        return None;
    }
    let mut banner = [0u8; 0x240];
    f.seek(SeekFrom::Start(banner_off as u64)).ok()?;
    f.read_exact(&mut banner).ok()?;
    // 0x00: magic 0x000AF200 (00 f2 0a 00)；不强制要求，有些 ROM 被 trim 过魔数。
    let icon = &banner[0x20..0x220];
    let palette = &banner[0x220..0x240];
    // 普通 NDS 图标不带 alpha 位（palette bit15 全 0 时按惯例 index 0 = 透明）；
    // DSi 的 banner 会用 bit15 当 alpha → 只要有一个 bit15 置位就按 bit15 来。
    let uses_alpha_bit = (0..16).any(|i| {
        let c = u16::from_le_bytes([palette[i * 2], palette[i * 2 + 1]]);
        c & 0x8000 != 0
    });
    let mut out = vec![0u8; 32 * 32 * 4];
    for i in 0..32 * 32 {
        let byte = icon[i / 2];
        let index = if i % 2 == 0 { byte & 0x0f } else { byte >> 4 } as usize;
        let c = u16::from_le_bytes([palette[index * 2], palette[index * 2 + 1]]);
        let r = (c & 0x1f) as u8;
        let g = ((c >> 5) & 0x1f) as u8;
        let b = ((c >> 10) & 0x1f) as u8;
        let a = if uses_alpha_bit {
            if c & 0x8000 != 0 { 255 } else { 0 }
        } else if index == 0 {
            0
        } else {
            255
        };
        out[i * 4] = (r << 3) | (r >> 2);
        out[i * 4 + 1] = (g << 3) | (g >> 2);
        out[i * 4 + 2] = (b << 3) | (b >> 2);
        out[i * 4 + 3] = a;
    }
    encode_png(32, 32, &out)
}

/// 3DS：CCI 文件 0x100 处的 NCSD 头 → 分区 → NCCH → ExeFS 目录 → `icon` (SMDH)。
fn extract_3ds(rom: &Path) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(rom).ok()?;
    // NCSD header：部分 .cci 在 0x100 放 NCSD magic（标准 0x100 恒定）。
    let mut hdr = vec![0u8; 0x200];
    f.seek(SeekFrom::Start(0x100)).ok()?;
    f.read_exact(&mut hdr).ok()?;
    if &hdr[0..4] != b"NCSD" {
        return None;
    }
    // 分区表在 NCSD 头 +0x20 起，每项 8 字节：u32 offset(media units 0x200) + u32 size
    let part_off = u32::from_le_bytes(hdr[0x20..0x24].try_into().ok()?);
    if part_off == 0 {
        return None;
    }
    // 分区表 offset 是 media units（0x200）的绝对偏移（不带 0x100 基）。
    let ncch_off = part_off as u64 * 0x200;
    let mut ncch = vec![0u8; 0x200];
    f.seek(SeekFrom::Start(ncch_off)).ok()?;
    f.read_exact(&mut ncch).ok()?;
    // 注意：.cci 的 NCCH 头（或 exheader）不一定带 "NCCH" magic
    // （实测 DOA 的 0x4000 处头是 f636d11f…，其 exefs 字段仍有效）。
    // 用 ExeFS 目录内容（含 icon 项）做有效性校验而非魔数。
    let _ = &ncch[0..4];
    // NCCH 头：0x1A0 ExeFS offset（media units），0x1AC ExeFS size
    let exefs_off = u32::from_le_bytes(ncch[0x1a0..0x1a4].try_into().ok()?);
    if exefs_off == 0 {
        return None;
    }
    let exefs_base = ncch_off + exefs_off as u64 * 0x200;
    // ExeFS：前 0x200 是目录（8 项 × 16 字节：name[8] u32 offset u32 size），
    // 数据区紧跟其后（0x200 起）。
    let mut dir = vec![0u8; 0x200];
    f.seek(SeekFrom::Start(exefs_base)).ok()?;
    f.read_exact(&mut dir).ok()?;
    let mut icon_off: Option<u32> = None;
    let mut icon_size = 0u32;
    for i in 0..8 {
        let e = &dir[i * 16..(i + 1) * 16];
        let name = &e[..8];
        if name.starts_with(b"icon") {
            icon_off = Some(u32::from_le_bytes(e[8..12].try_into().ok()?));
            icon_size = u32::from_le_bytes(e[12..16].try_into().ok()?);
            break;
        }
    }
    let icon_off = icon_off?;
    if icon_size < 0x24C0 + 48 * 48 * 2 {
        // 也可能是旧格式 icon（无 SMDH）→ 放弃
    }
    let smdh_off = exefs_base + 0x200 + icon_off as u64;
    let mut smdh = vec![0u8; icon_size as usize];
    f.seek(SeekFrom::Start(smdh_off)).ok()?;
    f.read_exact(&mut smdh).ok()?;
    // SMDH：0x0 "SMDH"，0x2008 起是小图标区……标准位置：小图标 24×24 在 0x2040、
    // 大图标 48×48 在 0x24C0（都 RGB565）。
    if smdh.len() >= 0x24C0 + 48 * 48 * 2 && &smdh[0..4] == b"SMDH" {
        let rgba = rgba_from_rgb565(&smdh[0x24C0..0x24C0 + 48 * 48 * 2], 48, 48);
        return encode_png(48, 48, &rgba);
    }
    None
}

/// PSP：ISO9660 目录记录 `ICON0.PNG`。扫描前若干 MB 找到该目录记录并读 LBA/size。
fn extract_psp(rom: &Path) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(rom).ok()?;
    let scan = 4 * 1024 * 1024usize;
    let mut buf = vec![0u8; scan];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    // 找 "ICON0.PNG" 文件名出现（目录记录的名字在 record + 33）
    let needle = b"ICON0.PNG";
    let mut search_from = 0usize;
    while let Some(pos) = find_slice(&buf[search_from..], needle) {
        let name_abs = search_from + pos;
        // 目录记录向前找：record 头 33 字节前是记录起始（记录长度在第 0 字节）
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

/// Java .jar（zip）：取根目录 icon.png 或 i.png（deflate 压缩，用 zip crate 解）。
fn extract_java(rom: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(rom).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    for want in ["icon.png", "i.png"] {
        if let Ok(mut entry) = archive.by_name(want) {
            let mut data = Vec::new();
            entry.read_to_end(&mut data).ok()?;
            if data.starts_with(b"\x89PNG") {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_platform() {
        assert!(extract_cover("nes", Path::new("/nonexistent.nes")).is_none());
        assert!(extract_cover("arcade", Path::new("/nonexistent.zip")).is_none());
    }

    #[test]
    fn missing_file_returns_none() {
        assert!(extract_cover("nds", Path::new("/nonexistent/foo.nds")).is_none());
        assert!(extract_cover("3ds", Path::new("/nonexistent/foo.cci")).is_none());
        assert!(extract_cover("psp", Path::new("/nonexistent/foo.iso")).is_none());
        assert!(extract_cover("java", Path::new("/nonexistent/foo.jar")).is_none());
    }

    #[test]
    fn rgb565_conversion_corners() {
        let data = [0xff, 0xff, 0x00, 0x00];
        let rgba = rgba_from_rgb565(&data, 2, 1);
        assert_eq!(&rgba[0..4], &[255, 255, 255, 255]);
        assert_eq!(&rgba[4..8], &[0, 0, 0, 255]);
    }
}
