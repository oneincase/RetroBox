//! 从 ROM 本身提取内嵌的游戏图标/封面（无需网络、无需旁路封面文件）。
//!
//! 仅支持（2026-12-23 实测；用户裁决：只保留 PSP 和 Java）：
//! - PSP：ISO9660 目录记录 `ICON0.PNG`（LBA×2048 起 size 字节，直接是 PNG，144×80）
//! - Java：.jar（zip）内 `icon.png` 或 `i.png`（直接是 PNG，42×42 / 24×24）
//!
//! 其它平台返回 None（NDS 32×32 / 3DS 48×48 内嵌图标太小，被放大后太糊，已移除）。

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// 从 ROM 提取封面，返回 PNG 字节。找不到内嵌图或解析失败返回 None。
///
/// 后台线程调用（会读文件）；不要放在 UI 线程。
pub fn extract_cover(platform: &str, rom: &Path) -> Option<Vec<u8>> {
    match platform {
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
        assert!(extract_cover("psp", Path::new("/nonexistent/foo.iso")).is_none());
        assert!(extract_cover("java", Path::new("/nonexistent/foo.jar")).is_none());
    }

    #[test]
    fn nds_and_3ds_are_not_extracted() {
        // 用户裁决：只保留 PSP / Java 的内嵌封面（NDS 32×32、3DS 48×48 放大后太糊）。
        assert!(extract_cover("nds", Path::new("/nonexistent/foo.nds")).is_none());
        assert!(extract_cover("3ds", Path::new("/nonexistent/foo.cci")).is_none());
    }
}
