//! 光盘镜像与压缩光盘归属嗅探（ISO9660 PVD、cue/ccd/toc、zip 中央目录等）。

use super::validators::{dir_entry_lba, playstation_pvd};
use std::io::Read;
use std::path::{Path, PathBuf};

/// 多个光盘平台共享的扩展名（ps1 也认领 cue/chd）。按内容消歧。
pub(super) fn shared_disc_extension(extension: &str) -> bool {
    matches!(extension, "cue" | "chd" | "ccd" | "toc" | "m3u")
}

/// 解析 CHD v3/v4/v5 头部的 `(version, hdr_len, meta_offset, unit_bytes)`。
/// 合成测试数据（如 `"MComprHDv5..."`）因头长度或版本号不匹配而返回 None，不触发误拦截。
pub(super) fn parse_chd_header(head: &[u8]) -> Option<(u32, u32, u64, Option<u32>)> {
    if head.len() < 16 || &head[..8] != b"MComprHD" {
        return None;
    }
    let hdr_len = u32::from_be_bytes(head[8..12].try_into().ok()?);
    let version = u32::from_be_bytes(head[12..16].try_into().ok()?);
    match (version, hdr_len) {
        (3, 120) | (4, 108) if head.len() >= 44 => {
            let meta_off = u64::from_be_bytes(head[36..44].try_into().ok()?);
            Some((version, hdr_len, meta_off, None))
        }
        (5, 124) if head.len() >= 64 => {
            let meta_off = u64::from_be_bytes(head[48..56].try_into().ok()?);
            let unit_bytes = u32::from_be_bytes(head[60..64].try_into().ok()?);
            Some((version, hdr_len, meta_off, Some(unit_bytes)))
        }
        _ => None,
    }
}

fn is_non_optical_chd_tag(tag: &[u8; 4]) -> bool {
    // HARD_DISK (GDDD/GDID), A/V LaserDisc (AVAV/AVLD), PCMCIA (PCMC) —— 均非家用机光盘镜像。
    matches!(tag, b"GDDD" | b"GDID" | b"AVAV" | b"AVLD" | b"PCMC")
}

fn is_optical_chd_tag(tag: &[u8; 4]) -> bool {
    matches!(tag, b"CHCD" | b"CHT2" | b"CHTR" | b"CHGT" | b"CHGD")
}

/// 仅凭内存切片检测是否为非光盘 CHD（用于 `valid_psx_rom` / `valid_disc_rom`）。
pub(super) fn chd_head_is_non_optical(rom: &[u8]) -> bool {
    let Some((version, hdr_len, mut off, unit_bytes)) = parse_chd_header(rom) else {
        return false;
    };
    let mut saw_optical = false;
    let mut steps = 0usize;
    while off >= hdr_len as u64 && steps < 32 {
        let Some(pos) = usize::try_from(off).ok() else {
            break;
        };
        if pos + 16 > rom.len() {
            break;
        }
        let tag: [u8; 4] = rom[pos..pos + 4].try_into().unwrap();
        if is_non_optical_chd_tag(&tag) {
            return true;
        }
        if is_optical_chd_tag(&tag) {
            saw_optical = true;
        }
        let next = u64::from_be_bytes(rom[pos + 8..pos + 16].try_into().unwrap());
        if next <= off {
            break;
        }
        off = next;
        steps += 1;
    }
    !saw_optical && version == 5 && matches!(unit_bytes, Some(u) if u > 0 && u <= 1024)
}

/// 读真实 CHD 文件头与元数据链表，识别 MAME 街机硬盘 / 激光影碟等非光盘 CHD（含 GDDD/GDID）。
pub(super) fn sniff_chd_is_non_optical(path: &Path) -> bool {
    use std::collections::HashSet;
    use std::io::{Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(file_len) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    let mut hdr = [0u8; 128];
    let mut hdr_read = 0usize;
    while hdr_read < hdr.len() {
        match file.read(&mut hdr[hdr_read..]) {
            Ok(0) => break,
            Ok(n) => hdr_read += n,
            Err(_) => return false,
        }
    }
    let Some((version, hdr_len, mut off, unit_bytes)) = parse_chd_header(&hdr[..hdr_read]) else {
        return false;
    };
    let mut saw_optical = false;
    let mut visited = HashSet::new();
    while off >= hdr_len as u64 && off + 16 <= file_len && visited.len() < 32 && visited.insert(off)
    {
        if file.seek(SeekFrom::Start(off)).is_err() {
            break;
        }
        let mut meta = [0u8; 16];
        if file.read_exact(&mut meta).is_err() {
            break;
        }
        let tag: [u8; 4] = meta[0..4].try_into().unwrap();
        if is_non_optical_chd_tag(&tag) {
            return true;
        }
        if is_optical_chd_tag(&tag) {
            saw_optical = true;
        }
        let next = u64::from_be_bytes(meta[8..16].try_into().unwrap());
        if next == 0 {
            break;
        }
        off = next;
    }
    !saw_optical && version == 5 && matches!(unit_bytes, Some(u) if u > 0 && u <= 1024)
}

fn dir_has_arcade_archive_for_stem(dir: &Path, stem: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(f_stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !f_stem.eq_ignore_ascii_case(stem) {
            continue;
        }
        let Some(ext) = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
        else {
            continue;
        };
        if ext == "7z"
            || (ext == "zip" && !matches!(sniff_zip_platform(&p), Some("ps1" | "psv" | "wiiu")))
        {
            return true;
        }
    }
    false
}

/// 识别 MAME / FBNeo 街机附属 CHD（如 `arcade/primrag2/primrag2.chd` 或 `arcade/sfiii3/cap-33s-2.chd`，
/// 旁含同名主 ROM 压缩包 `<dir>/<set>.7z` 或 `<dir>/<set>.zip`），避免被误收进 PS1。
pub(super) fn is_arcade_companion_chd(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if let (Some(set_dir), Some(grandparent)) = (
        parent.file_name().and_then(|n| n.to_str()),
        parent.parent(),
    ) {
        if dir_has_arcade_archive_for_stem(grandparent, set_dir) {
            return true;
        }
    }
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        if dir_has_arcade_archive_for_stem(parent, stem) {
            return true;
        }
    }
    false
}

pub(super) fn is_non_console_chd(path: &Path) -> bool {
    sniff_chd_is_non_optical(path) || is_arcade_companion_chd(path)
}

/// 检测 PS1/PS2 光盘镜像：ISO9660 PVD（offset 0x8000）的
/// system_identifier 以 "PLAYSTATION" 开头（PSP 镜像为 "PSP GAME"）。
/// 读不出或特征不匹配返回 false。
pub(super) fn sniff_playstation_iso(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 0x8030];
    if file.read_exact(&mut buf).is_err() {
        return false;
    }
    // ISO9660 PVD 布局：类型(1) + "CD001"(5) + 版本(1) + 保留(1) + system_id(32)，
    // "CD001" 在 0x8001、system_id 在 0x8008。v0.5.37 曾把 CD001 判定写在
    // 0x8000（读到类型字节），恒为 false，导致 PLAYSTATION 镜像兜底归 PSP。
    &buf[0x8001..0x8006] == b"CD001" && buf[0x8008..0x8013].starts_with(b"PLAYSTATION")
}

/// 从光盘数据轨道的头部魔数判断平台（读首 4 KiB）。
/// - `SEGADISCSYSTEM` → segacd
/// - `SEGA SEGASATURN` → saturn
/// - `SEGA SEGAKATANA` → dreamcast
/// - `PC-FX:Hu_CD-ROM` → pcfx
/// - `PLAYSTATION` → ps1
pub(super) fn sniff_disc_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.windows(14).any(|w| w == b"SEGADISCSYSTEM") {
        Some("segacd")
    } else if bytes.windows(15).any(|w| w == b"SEGA SEGASATURN") {
        Some("saturn")
    } else if bytes.windows(15).any(|w| w == b"SEGA SEGAKATANA") {
        Some("dreamcast")
    } else if bytes.windows(15).any(|w| w == b"PC-FX:Hu_CD-ROM") {
        Some("pcfx")
    } else if bytes.windows(11).any(|w| w == b"PLAYSTATION") {
        Some("ps1")
    } else {
        None
    }
}

/// cue 的 TRACK 01 是否为 AUDIO（PCE-CD SuperCD 镜像的典型形态：
/// 音频轨在前、数据轨在后；PS1 镜像首轨为 MODE1/2352 数据）。
fn cue_first_track_is_audio(text: &str) -> bool {
    let track = text
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("TRACK 01") || l.starts_with("TRACK 1 "));
    track.is_some_and(|t| t.contains("AUDIO"))
}

/// 在文件前 `limit` 字节内分块搜索字节序列（控制内存；O(n) 短路比较）。
fn file_contains(path: &Path, needle: &[u8], limit: u64) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let chunk_size = 1024 * 1024usize;
    let mut pos: u64 = 0;
    let mut carry: Vec<u8> = Vec::new();
    while pos < limit {
        let mut chunk = vec![0u8; chunk_size];
        let n = match Read::read(&mut file, &mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        chunk.truncate(n);
        let mut hay = std::mem::take(&mut carry);
        hay.extend_from_slice(&chunk);
        if hay.windows(needle.len()).any(|w| w == needle) {
            return true;
        }
        // 保留跨块边界的尾部（needle 长度 - 1）
        let keep = needle.len().saturating_sub(1).min(hay.len());
        carry = hay.split_off(hay.len() - keep);
        pos += n as u64;
    }
    false
}

/// 扫 zip 中央目录（只读 EOCD / ZIP64 EOCD + 中央目录文件名区，不整包解压）消歧：
/// - 含 `eboot.bin` 或 `sce_sys/param.sfo` → `"psv"`（VPK 或 NoNpDrm Vita 归档）
/// - 含 Wii U NUS（同级 `title.tmd` + `title.tik`/`*.app`）、Loadiine（`code/*.rpx` + `meta/meta.xml`/`content/`）
///   或 `.wua`/`.wud`/`.wux` → `"wiiu"`
/// - 含 `.bin`/`.iso`/`.img` 时轻量解包前 64 KiB 识别光盘魔数（`saturn` / `segacd` / `dreamcast` / `pcfx` / `ps1`）
/// - 含 `.cue`/`.chd`/`.ccd`/`.toc`/`.m3u` 且魔数未命中时回退 `"ps1"`
/// - 否则 → None（交街机 archive 归属）
pub fn sniff_zip_platform(path: &Path) -> Option<&'static str> {
    use std::collections::HashSet;
    use std::io::{Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len < 22 {
        return None;
    }
    // EOCD 固定 22 字节 + 最多 65535 注释；从文件尾向前找 comment_len 自洽的 0x06054b50。
    let tail_len = (len.min(65536 + 22)) as usize;
    if tail_len < 22 {
        return None;
    }
    let mut tail = vec![0u8; tail_len];
    file.seek(SeekFrom::Start(len - tail_len as u64)).ok()?;
    file.read_exact(&mut tail).ok()?;
    let mut eocd = None;
    for i in (0..=tail.len() - 22).rev() {
        if tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            let comment_len = u16::from_le_bytes([tail[i + 20], tail[i + 21]]) as usize;
            if i + 22 + comment_len == tail.len() {
                eocd = Some(i);
                break;
            }
        }
    }
    let i = eocd?;
    let mut total = u16::from_le_bytes([tail[i + 10], tail[i + 11]]) as u64;
    let mut cd_size =
        u32::from_le_bytes([tail[i + 12], tail[i + 13], tail[i + 14], tail[i + 15]]) as u64;
    let mut cd_offset =
        u32::from_le_bytes([tail[i + 16], tail[i + 17], tail[i + 18], tail[i + 19]]) as u64;

    // ZIP64 归档（> 4 GiB，如 12 GB Wii U WUP 压缩包）：EOCD 前紧邻 20 字节 ZIP64 EOCD Locator (`PK\x06\x07`)。
    if (total == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF)
        && i >= 20
        && tail[i - 20..i - 16] == [0x50, 0x4b, 0x06, 0x07]
    {
        let z64_eocd_off = u64::from_le_bytes(tail[i - 12..i - 4].try_into().ok()?);
        if z64_eocd_off + 56 <= len {
            let mut z64 = [0u8; 56];
            file.seek(SeekFrom::Start(z64_eocd_off)).ok()?;
            file.read_exact(&mut z64).ok()?;
            if z64[0..4] == [0x50, 0x4b, 0x06, 0x06] {
                total = u64::from_le_bytes(z64[32..40].try_into().ok()?);
                cd_size = u64::from_le_bytes(z64[40..48].try_into().ok()?);
                cd_offset = u64::from_le_bytes(z64[48..56].try_into().ok()?);
            }
        }
    }

    if cd_size == 0 || total == 0 || cd_offset >= len {
        return None;
    }
    // 中央目录通常紧跟 EOCD 之前；直接读它（限制 4MB 防病态归档）。
    let read_len = cd_size.min(4 * 1024 * 1024).min(len - cd_offset) as usize;
    let mut cd = vec![0u8; read_len];
    file.seek(SeekFrom::Start(cd_offset)).ok()?;
    file.read_exact(&mut cd).ok()?;
    let mut pos = 0usize;
    let mut seen = 0u64;
    let mut looks_like_psv = false;
    let mut looks_like_wiiu = false;
    let mut has_disc_sheet = false;
    let mut disc_image_entries: Vec<(u16, u64, u64)> = Vec::new();
    let mut nus_tmd_dirs: HashSet<String> = HashSet::new();
    let mut nus_payload_dirs: HashSet<String> = HashSet::new();
    let mut loadiine_rpx_roots: HashSet<String> = HashSet::new();
    let mut loadiine_aux_roots: HashSet<String> = HashSet::new();
    while pos + 46 <= cd.len() && seen < total {
        if cd[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let method = u16::from_le_bytes([cd[pos + 10], cd[pos + 11]]);
        let comp_size = u32::from_le_bytes([cd[pos + 20], cd[pos + 21], cd[pos + 22], cd[pos + 23]]) as u64;
        let uncomp_size = u32::from_le_bytes([cd[pos + 24], cd[pos + 25], cd[pos + 26], cd[pos + 27]]) as u64;
        let name_len = u16::from_le_bytes([cd[pos + 28], cd[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[pos + 30], cd[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[pos + 32], cd[pos + 33]]) as usize;
        let local_offset = u32::from_le_bytes([cd[pos + 42], cd[pos + 43], cd[pos + 44], cd[pos + 45]]) as u64;
        let name_end = pos + 46 + name_len;
        if name_end > cd.len() {
            break;
        }
        let raw_name = String::from_utf8_lossy(&cd[pos + 46..name_end])
            .replace('\\', "/")
            .to_ascii_lowercase();
        let name = raw_name.trim_start_matches("./");
        let is_dir = name.ends_with('/');
        let trimmed = name.trim_end_matches('/');
        if !is_dir {
            if [".cue", ".chd", ".ccd", ".toc", ".m3u"]
                .iter()
                .any(|ext| trimmed.ends_with(ext))
            {
                has_disc_sheet = true;
            }
            if [".bin", ".iso", ".img"]
                .iter()
                .any(|ext| trimmed.ends_with(ext))
                && (uncomp_size == 0xFFFF_FFFF || uncomp_size >= 4096)
                && local_offset != 0xFFFF_FFFF
                && comp_size != 0xFFFF_FFFF
                && disc_image_entries.len() < 4
            {
                disc_image_entries.push((method, comp_size, local_offset));
            }
            let (parent, file_part) = match trimmed.rsplit_once('/') {
                Some((p, f)) => (p, f),
                None => ("", trimmed),
            };
            if file_part == "eboot.bin"
                || trimmed == "sce_sys/param.sfo"
                || trimmed.ends_with("/sce_sys/param.sfo")
            {
                looks_like_psv = true;
            }
            if [".wua", ".wud", ".wux"]
                .iter()
                .any(|ext| file_part.ends_with(ext))
            {
                looks_like_wiiu = true;
            }
            if file_part == "title.tmd" {
                nus_tmd_dirs.insert(parent.to_owned());
            } else if file_part == "title.tik" || file_part.ends_with(".app") {
                nus_payload_dirs.insert(parent.to_owned());
            }
            if file_part.ends_with(".rpx") || file_part == "app.xml" {
                if let Some((root, dir_name)) = parent.rsplit_once('/') {
                    if dir_name == "code" {
                        loadiine_rpx_roots.insert(root.to_owned());
                    }
                } else if parent == "code" {
                    loadiine_rpx_roots.insert(String::new());
                }
            } else if file_part == "meta.xml" {
                if let Some((root, dir_name)) = parent.rsplit_once('/') {
                    if dir_name == "meta" {
                        loadiine_aux_roots.insert(root.to_owned());
                    }
                } else if parent == "meta" {
                    loadiine_aux_roots.insert(String::new());
                }
            }
        }
        if let Some(root) = trimmed.strip_suffix("/content") {
            loadiine_aux_roots.insert(root.to_owned());
        } else if trimmed == "content" {
            loadiine_aux_roots.insert(String::new());
        } else if let Some((root, _)) = trimmed.split_once("/content/") {
            loadiine_aux_roots.insert(root.to_owned());
        } else if trimmed.starts_with("content/") {
            loadiine_aux_roots.insert(String::new());
        }
        pos = name_end + extra_len + comment_len;
        seen += 1;
    }
    if looks_like_psv {
        return Some("psv");
    }
    if looks_like_wiiu
        || nus_tmd_dirs.iter().any(|d| nus_payload_dirs.contains(d))
        || loadiine_rpx_roots
            .iter()
            .any(|r| loadiine_aux_roots.contains(r))
    {
        return Some("wiiu");
    }
    for (method, comp_size, local_offset) in disc_image_entries {
        if let Some(plat) = sniff_zip_disc_entry(&mut file, local_offset, method, comp_size) {
            return Some(plat);
        }
    }
    if has_disc_sheet {
        return Some("ps1");
    }
    None
}

fn sniff_zip_disc_entry(
    file: &mut std::fs::File,
    local_offset: u64,
    method: u16,
    comp_size: u64,
) -> Option<&'static str> {
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(local_offset)).ok()?;
    let mut lfh = [0u8; 30];
    file.read_exact(&mut lfh).ok()?;
    if lfh[0..4] != [0x50, 0x4b, 0x03, 0x04] {
        return None;
    }
    let name_len = u16::from_le_bytes([lfh[26], lfh[27]]) as i64;
    let extra_len = u16::from_le_bytes([lfh[28], lfh[29]]) as i64;
    file.seek(SeekFrom::Current(name_len + extra_len)).ok()?;
    let mut head = vec![0u8; 65536];
    let n = match method {
        0 => {
            let mut limited = file.by_ref().take(comp_size.min(head.len() as u64));
            read_up_to(&mut limited, &mut head)
        }
        8 => {
            let limited = file.by_ref().take(comp_size.min(256 * 1024));
            let mut decoder = flate2::read::DeflateDecoder::new(limited);
            read_up_to(&mut decoder, &mut head)
        }
        _ => return None,
    };
    sniff_disc_magic(&head[..n])
}

fn read_up_to(reader: &mut impl Read, buf: &mut [u8]) -> usize {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(k) => filled += k,
            Err(_) => break,
        }
    }
    filled
}

/// 仅凭中央目录路径线索检测 `.zip` 是否显式仅包含 Wii U 更新档 / DLC / 系统数据（不含本体或镜像）。
pub(super) fn zip_is_explicit_wiiu_addon_only(path: &Path) -> bool {
    use std::collections::HashSet;
    use std::io::{Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    if len < 22 {
        return false;
    }
    let tail_len = (len.min(65536 + 22)) as usize;
    let mut tail = vec![0u8; tail_len];
    if file.seek(SeekFrom::Start(len - tail_len as u64)).is_err()
        || file.read_exact(&mut tail).is_err()
    {
        return false;
    }
    let mut eocd = None;
    for i in (0..=tail.len() - 22).rev() {
        if tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            let comment_len = u16::from_le_bytes([tail[i + 20], tail[i + 21]]) as usize;
            if i + 22 + comment_len == tail.len() {
                eocd = Some(i);
                break;
            }
        }
    }
    let Some(i) = eocd else { return false };
    let mut total = u16::from_le_bytes([tail[i + 10], tail[i + 11]]) as u64;
    let mut cd_size =
        u32::from_le_bytes([tail[i + 12], tail[i + 13], tail[i + 14], tail[i + 15]]) as u64;
    let mut cd_offset =
        u32::from_le_bytes([tail[i + 16], tail[i + 17], tail[i + 18], tail[i + 19]]) as u64;
    if (total == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF)
        && i >= 20
        && tail[i - 20..i - 16] == [0x50, 0x4b, 0x06, 0x07]
    {
        let z64_eocd_off = u64::from_le_bytes(tail[i - 12..i - 4].try_into().unwrap_or([0; 8]));
        if z64_eocd_off + 56 <= len {
            let mut z64 = [0u8; 56];
            if file.seek(SeekFrom::Start(z64_eocd_off)).is_ok()
                && file.read_exact(&mut z64).is_ok()
                && z64[0..4] == [0x50, 0x4b, 0x06, 0x06]
            {
                total = u64::from_le_bytes(z64[32..40].try_into().unwrap_or([0; 8]));
                cd_size = u64::from_le_bytes(z64[40..48].try_into().unwrap_or([0; 8]));
                cd_offset = u64::from_le_bytes(z64[48..56].try_into().unwrap_or([0; 8]));
            }
        }
    }
    if cd_size == 0 || total == 0 || cd_offset >= len {
        return false;
    }
    let read_len = cd_size.min(4 * 1024 * 1024).min(len - cd_offset) as usize;
    let mut cd = vec![0u8; read_len];
    if file.seek(SeekFrom::Start(cd_offset)).is_err() || file.read_exact(&mut cd).is_err() {
        return false;
    }
    let mut pos = 0usize;
    let mut seen = 0u64;
    let mut nus_tmd_dirs: HashSet<String> = HashSet::new();
    let mut nus_payload_dirs: HashSet<String> = HashSet::new();
    let mut loadiine_code_roots: HashSet<String> = HashSet::new();
    let mut loadiine_aux_roots: HashSet<String> = HashSet::new();
    while pos + 46 <= cd.len() && seen < total {
        if cd[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let name_len = u16::from_le_bytes([cd[pos + 28], cd[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[pos + 30], cd[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[pos + 32], cd[pos + 33]]) as usize;
        let name_end = pos + 46 + name_len;
        if name_end > cd.len() {
            break;
        }
        let raw_name = String::from_utf8_lossy(&cd[pos + 46..name_end])
            .replace('\\', "/")
            .to_ascii_lowercase();
        let trimmed = raw_name.trim_start_matches("./").trim_end_matches('/');
        if !raw_name.ends_with('/') {
            let (parent, file_part) = match trimmed.rsplit_once('/') {
                Some((p, f)) => (p, f),
                None => ("", trimmed),
            };
            if [".wua", ".wud", ".wux"]
                .iter()
                .any(|ext| file_part.ends_with(ext))
            {
                return false;
            }
            if file_part == "title.tmd" {
                nus_tmd_dirs.insert(parent.to_owned());
            } else if file_part == "title.tik" || file_part.ends_with(".app") {
                nus_payload_dirs.insert(parent.to_owned());
            }
            if file_part.ends_with(".rpx") || file_part == "app.xml" {
                if let Some((root, dir_name)) = parent.rsplit_once('/') {
                    if dir_name == "code" {
                        loadiine_code_roots.insert(root.to_owned());
                    }
                } else if parent == "code" {
                    loadiine_code_roots.insert(String::new());
                }
            } else if file_part == "meta.xml" {
                if let Some((root, dir_name)) = parent.rsplit_once('/') {
                    if dir_name == "meta" {
                        loadiine_aux_roots.insert(root.to_owned());
                    }
                } else if parent == "meta" {
                    loadiine_aux_roots.insert(String::new());
                }
            }
        }
        if let Some(root) = trimmed.strip_suffix("/content") {
            loadiine_aux_roots.insert(root.to_owned());
        } else if trimmed == "content" {
            loadiine_aux_roots.insert(String::new());
        } else if let Some((root, _)) = trimmed.split_once("/content/") {
            loadiine_aux_roots.insert(root.to_owned());
        } else if trimmed.starts_with("content/") {
            loadiine_aux_roots.insert(String::new());
        }
        pos = name_end + extra_len + comment_len;
        seen += 1;
    }
    let mut dirs: Vec<String> = nus_tmd_dirs
        .into_iter()
        .filter(|d| nus_payload_dirs.contains(d))
        .collect();
    for r in loadiine_code_roots {
        if loadiine_aux_roots.contains(&r) {
            dirs.push(r);
        }
    }
    if dirs.is_empty() {
        return false;
    }
    let zip_hint = path
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| crate::save::extract_title_id_hint("wiiu", s));
    dirs.into_iter().all(|dir| {
        let hint = crate::save::extract_title_id_hint("wiiu", &dir).or_else(|| zip_hint.clone());
        hint.is_some_and(|tid| crate::save::wiiu_is_addon_or_system_title_id(&tid))
    })
}

/// 判定目录是否为已解密的 PS Vita 游戏目录（含 `eboot.bin` + `sce_sys/param.sfo`）。
pub fn is_vita_title_dir(dir: &Path) -> bool {
    let find_ci = |parent: &Path, target: &str| -> bool {
        let direct = parent.join(target);
        if direct.exists() {
            return true;
        }
        std::fs::read_dir(parent)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(target))
            })
    };
    if !dir.is_dir() || !find_ci(dir, "eboot.bin") {
        return false;
    }
    let sce_sys = std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.eq_ignore_ascii_case("sce_sys"))
                && e.path().is_dir()
        })
        .map(|e| e.path());
    sce_sys.is_some_and(|p| find_ci(&p, "param.sfo"))
}

pub(super) fn sniff_disc_platform(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())?;
    let dir = path.parent().unwrap_or(Path::new("."));
    match ext.as_str() {
        "m3u" => {
            let text = std::fs::read_to_string(path).ok()?;
            let first = text.lines().map(str::trim).find(|l| !l.is_empty())?;
            let child = dir.join(first);
            if child.extension().is_some() {
                return sniff_disc_platform(&child);
            }
            None
        }
        "cue" => {
            let text = std::fs::read_to_string(path).ok()?;
            let files = parse_cue_files(&text);
            let first = files.first()?;
            let mut buf = [0u8; 4096];
            // 多轨分文件镜像（如 Redump PC-FX 音轨 1 在前、数据轨 2 在后）依次查前几个 FILE 的首 4 KiB。
            for file in files.iter().take(8) {
                let child = dir.join(file);
                if let Ok(mut f) = std::fs::File::open(&child) {
                    if let Ok(n) = f.read(&mut buf) {
                        if let Some(id) = sniff_disc_magic(&buf[..n]) {
                            return Some(id);
                        }
                    }
                }
            }
            let child = dir.join(first);
            if cue_first_track_is_audio(&text) {
                // PCE-CD SuperCD 镜像无 ISO9660 PVD（首轨为音频，系统卡数据在盘
                // 前部），特征为 "PC Engine CD-ROM SYSTEM" 字符串（实测 Ys IV，
                // 2026-12-23）。此前此类 cue 兜底归 PS1，PCSX 拒绝加载。
                if file_contains(&child, b"PC Engine CD-ROM SYSTEM", 16 * 1024 * 1024) {
                    return Some("pce");
                }
                // 单 bin 多轨混合模式的 PC-FX 镜像（首轨为音频警告轨，数据轨紧随其后）。
                if file_contains(&child, b"PC-FX:Hu_CD-ROM", 16 * 1024 * 1024) {
                    return Some("pcfx");
                }
            }
            // PS2 光盘（cue+bin）：PVD 与 SYSTEM.CNF 都在头部 4 KiB 之外，
            // 用盘前部（16 MiB 内）的 BOOT2 引导行识别（PS1 的 SYSTEM.CNF
            // 是 "BOOT ="，不会命中）。
            if file_contains(&child, b"BOOT2", 16 * 1024 * 1024) {
                return Some("ps2");
            }
            None
        }
        "ccd" => {
            // CloneCD .ccd 文本里有 File= 指向 .img/.bin
            let text = std::fs::read_to_string(path).ok()?;
            let file = text.lines().find_map(|l| {
                let trimmed = l.trim();
                let lower = trimmed.to_ascii_lowercase();
                let value = if lower.starts_with("file=") {
                    &trimmed[5..]
                } else if lower.starts_with("image=") {
                    &trimmed[6..]
                } else {
                    return None;
                };
                Some(value.trim().trim_matches('"').to_owned())
            })?;
            let child = dir.join(file);
            let mut buf = [0u8; 4096];
            let n = std::fs::File::open(&child).ok()?.read(&mut buf).ok()?;
            sniff_disc_magic(&buf[..n])
        }
        "toc" => {
            let text = std::fs::read_to_string(path).ok()?;
            // cdrdao .toc: `FILE "xxx.bin" ...`（大多）或 `TRACK ...`
            let file = parse_cue_first_file(&text)?;
            let child = dir.join(file);
            let mut buf = [0u8; 4096];
            let n = std::fs::File::open(&child).ok()?.read(&mut buf).ok()?;
            sniff_disc_magic(&buf[..n])
        }
        // GameCube（Dolphin）盘镜像：.iso 靠魔数，其余 GC 专有格式直接归 gc。
        "iso" => sniff_gamecube_iso(path),
        "gcm" | "rvz" | "ciso" | "wia" | "gcz" | "wbfs" | "tgc" | "dol" => Some("gc"),
        _ => None, // chd: 无廉价魔数
    }
}

pub const ZAR_FOOTER_LEN: usize = 144;
pub const ZAR_MAGIC: u32 = 0x169F_52D6;
pub const ZAR_VERSION: u32 = 0x61BF_3A01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZArchiveFooter {
    pub section_offsets: [u64; 4],
    pub section_sizes: [u64; 4],
    pub declared_size: u64,
    pub version: u32,
    pub magic: u32,
}

/// 读取并校验 Wii U `.wua`（ZArchive）末尾 144 字节页脚（供平台识别与封面提取共享）。
pub fn read_zarchive_footer(path: &Path) -> Option<(u64, ZArchiveFooter)> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    read_zarchive_footer_from(&mut file, len)
}

/// 从任意可定位读取器读取并校验 ZArchive 末尾 144 字节页脚（支持文件与 zip 存储切片）。
pub fn read_zarchive_footer_from<R: Read + std::io::Seek>(
    reader: &mut R,
    len: u64,
) -> Option<(u64, ZArchiveFooter)> {
    use std::io::SeekFrom;
    if len < ZAR_FOOTER_LEN as u64
        || reader.seek(SeekFrom::Start(len - ZAR_FOOTER_LEN as u64)).is_err()
    {
        return None;
    }
    let mut footer = [0u8; ZAR_FOOTER_LEN];
    reader.read_exact(&mut footer).ok()?;
    let mut section_offsets = [0u64; 4];
    let mut section_sizes = [0u64; 4];
    for i in 0..4 {
        let off = u64::from_be_bytes(footer[i * 16..i * 16 + 8].try_into().ok()?);
        let size = u64::from_be_bytes(footer[i * 16 + 8..i * 16 + 16].try_into().ok()?);
        if off > len || size > len - off {
            return None;
        }
        section_offsets[i] = off;
        section_sizes[i] = size;
    }
    let declared_size = u64::from_be_bytes(footer[128..136].try_into().ok()?);
    let version = u32::from_be_bytes(footer[136..140].try_into().ok()?);
    let magic = u32::from_be_bytes(footer[140..144].try_into().ok()?);
    if declared_size != len || version != ZAR_VERSION || magic != ZAR_MAGIC {
        return None;
    }
    Some((
        len,
        ZArchiveFooter {
            section_offsets,
            section_sizes,
            declared_size,
            version,
            magic,
        },
    ))
}

/// 验证 Wii U `.wua`（ZArchive）末尾 144 字节页脚：version `0x61bf3a01`、magic `0x169f52d6` 与匹配的文件长度。
pub(super) fn sniff_wua_file(path: &Path) -> bool {
    read_zarchive_footer(path).is_some()
}

pub const ZAR_BLOCK_LEN: usize = 65_536;
pub const ZAR_RECORD_LEN: u64 = 40;
pub const ZAR_NODE_LEN: usize = 16;
const ZAR_MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub enum ZarNode {
    Dir {
        first_child: u32,
        count: u32,
    },
    File {
        offset: u64,
        size: u64,
    },
}

pub struct ZarIndexOf<R> {
    pub sec_off: [u64; 4],
    pub sec_size: [u64; 4],
    pub total_nodes: u32,
    pub total_blocks: u64,
    pub stream_limit: u64,
    pub names: Vec<u8>,
    pub tree: Vec<u8>,
    pub file: R,
}

pub type ZarIndex = ZarIndexOf<std::fs::File>;

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

pub fn parse_zar_node(raw: &[u8], total_nodes: u32, stream_limit: u64) -> Option<(u32, ZarNode)> {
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

pub fn read_zar_name(names: &[u8], name_off: u32) -> Option<&str> {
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

pub fn find_zar_child(
    tree: &[u8],
    names: &[u8],
    total_nodes: u32,
    stream_limit: u64,
    first_child: u32,
    count: u32,
    target_lower: &str,
) -> Option<ZarNode> {
    for idx in first_child..first_child.saturating_add(count) {
        let off = idx as usize * ZAR_NODE_LEN;
        let (name_off, node) =
            parse_zar_node(tree.get(off..off + ZAR_NODE_LEN)?, total_nodes, stream_limit)?;
        if let Some(name) = read_zar_name(names, name_off) {
            if name.eq_ignore_ascii_case(target_lower) {
                return Some(node);
            }
        }
    }
    None
}

pub fn open_zar_index_from<R: Read + std::io::Seek>(
    mut reader: R,
    len: u64,
) -> Option<ZarIndexOf<R>> {
    use std::io::SeekFrom;
    let (_, footer) = read_zarchive_footer_from(&mut reader, len)?;
    let sec_off = footer.section_offsets;
    let sec_size = footer.section_sizes;
    if sec_size[1] % ZAR_RECORD_LEN != 0
        || sec_size[2] > ZAR_MAX_INDEX_BYTES
        || sec_size[3] == 0
        || sec_size[3] > ZAR_MAX_INDEX_BYTES
        || sec_size[3] % ZAR_NODE_LEN as u64 != 0
    {
        return None;
    }
    let total_nodes = u32::try_from(sec_size[3] / ZAR_NODE_LEN as u64).ok()?;
    let total_blocks = (sec_size[1] / ZAR_RECORD_LEN).saturating_mul(16);
    let stream_limit = total_blocks.saturating_mul(ZAR_BLOCK_LEN as u64);

    let mut names = vec![0u8; sec_size[2] as usize];
    reader.seek(SeekFrom::Start(sec_off[2])).ok()?;
    reader.read_exact(&mut names).ok()?;

    let mut tree = vec![0u8; sec_size[3] as usize];
    reader.seek(SeekFrom::Start(sec_off[3])).ok()?;
    reader.read_exact(&mut tree).ok()?;

    Some(ZarIndexOf {
        sec_off,
        sec_size,
        total_nodes,
        total_blocks,
        stream_limit,
        names,
        tree,
        file: reader,
    })
}

pub fn open_zar_index(path: &Path) -> Option<ZarIndex> {
    let f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    open_zar_index_from(f, len)
}

fn parse_wua_folder_version(raw: &str) -> u16 {
    raw.split_once("_v")
        .and_then(|(_, v)| v.parse::<u16>().ok())
        .unwrap_or(0)
}

/// 列出 `.wua` ZArchive 根目录中的 `(规范化标题 ID, 版本号)` 清单。
pub fn list_wua_titles(path: &Path) -> Vec<(String, u16)> {
    let Some(idx) = open_zar_index(path) else {
        return Vec::new();
    };
    let Some((_, ZarNode::Dir { first_child, count })) =
        parse_zar_node(idx.tree.get(0..ZAR_NODE_LEN).unwrap_or(&[]), idx.total_nodes, idx.stream_limit)
    else {
        return Vec::new();
    };
    let mut titles = Vec::new();
    for child in first_child..first_child.saturating_add(count) {
        let off = child as usize * ZAR_NODE_LEN;
        let Some((name_off, ZarNode::Dir { .. })) = idx
            .tree
            .get(off..off + ZAR_NODE_LEN)
            .and_then(|n| parse_zar_node(n, idx.total_nodes, idx.stream_limit))
        else {
            continue;
        };
        if let Some(raw_name) = read_zar_name(&idx.names, name_off) {
            if let Some(tid) = crate::save::normalize_wiiu_title_id(raw_name) {
                if tid.starts_with("0005000") {
                    titles.push((tid, parse_wua_folder_version(raw_name)));
                }
            }
        }
    }
    titles
}

/// 检测 Wii U 原始盘镜像（`.iso` 消歧，排在 GC / PS2 / PS1 之后、PSP 之前）：
/// 排除 ISO9660 `CD001` 后，匹配 `"WUP-"` 盘头或标准 23.3 GiB WUD 字节尺（25_025_314_816）。
pub(super) fn sniff_wiiu_iso(path: &Path) -> bool {
    use std::io::{Seek, SeekFrom};
    const WUD_EXACT_BYTES: u64 = 25_025_314_816;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    if len == WUD_EXACT_BYTES {
        return true;
    }
    let mut head = [0u8; 4];
    if file.read_exact(&mut head).is_err() || &head != b"WUP-" {
        return false;
    }
    if len >= 0x8006 && file.seek(SeekFrom::Start(0x8001)).is_ok() {
        let mut cd = [0u8; 5];
        if file.read_exact(&mut cd).is_ok() && &cd == b"CD001" {
            return false;
        }
    }
    true
}

/// `.elf` 与 PSP 共享扩展名：按 ELF32 e_machine 消歧（BE `0x0014` PPC → `wiiu`，LE `0x0008` MIPS → `psp`）。
pub(super) fn sniff_elf_platform(path: &Path) -> Option<&'static str> {
    let mut head = [0u8; 20];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    if n < 20 || &head[..4] != b"\x7FELF" {
        return None;
    }
    if head[4] == 1 && head[5] == 2 && u16::from_be_bytes([head[18], head[19]]) == 0x0014 {
        Some("wiiu")
    } else if head[5] == 1 && u16::from_le_bytes([head[18], head[19]]) == 0x0008 {
        Some("psp")
    } else {
        None
    }
}

/// 检测 Wii U Loadiine 解包游戏目录（含 `content/` + `meta/meta.xml` + `code/*.rpx`），返回首个主 `.rpx` 路径。
pub fn is_wiiu_loadiine_dir(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let find_ci = |parent: &Path, target: &str| -> Option<PathBuf> {
        let direct = parent.join(target);
        if direct.exists() {
            return Some(direct);
        }
        std::fs::read_dir(parent)
            .ok()?
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(target))
            })
            .map(|e| e.path())
    };
    let content_dir = find_ci(dir, "content")?;
    if !content_dir.is_dir() {
        return None;
    }
    let meta_dir = find_ci(dir, "meta")?;
    if !meta_dir.is_dir() || !find_ci(&meta_dir, "meta.xml")?.is_file() {
        return None;
    }
    let code_dir = find_ci(dir, "code")?;
    if !code_dir.is_dir() {
        return None;
    }
    let mut rpxs: Vec<PathBuf> = std::fs::read_dir(&code_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("rpx"))
        })
        .collect();
    rpxs.sort();
    rpxs.into_iter().next()
}

/// 检测 Wii U NUS/WUP 解包目录（含 `title.tmd` 且同级存在 `.app` 或 `title.tik`），返回 `title.tmd` 路径。
pub fn is_wiiu_nus_dir(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let mut tmd = None;
    let mut has_payload = false;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name == "title.tmd" {
            tmd = Some(p);
        } else if name == "title.tik" || name.ends_with(".app") {
            has_payload = true;
        }
    }
    if has_payload {
        tmd
    } else {
        None
    }
}

/// 解析 Loadiine 目录（`code/` + `meta/` + `content/`）的 `(title_id, title_version)`。
/// 优先读 `code/app.xml`（更新档的 `meta.xml` 常记录本体 Title ID，仅 `app.xml` 携带 `0005000e`），
/// 其次 `meta/meta.xml`，最后回退目录名中的 Title ID 提示。
pub fn resolve_wiiu_loadiine_info(root_dir: &Path) -> (Option<String>, u16) {
    let mut tid: Option<String> = None;
    let mut ver: Option<u16> = None;
    if let Some(code_dir) = crate::find_ci_child(root_dir, "code").filter(|p| p.is_dir()) {
        if let Some(app_xml) = crate::find_ci_child(&code_dir, "app.xml").filter(|p| p.is_file()) {
            if let Ok(xml) = std::fs::read_to_string(&app_xml) {
                let (t, v) = crate::save::parse_wiiu_app_xml(&xml);
                tid = t;
                ver = v;
            }
        }
    }
    if tid.is_none() || ver.is_none() {
        if let Some(meta_dir) = crate::find_ci_child(root_dir, "meta").filter(|p| p.is_dir()) {
            if let Some(meta_xml) =
                crate::find_ci_child(&meta_dir, "meta.xml").filter(|p| p.is_file())
            {
                if let Ok(xml) = std::fs::read_to_string(&meta_xml) {
                    let (t, v) = crate::save::parse_wiiu_meta_xml(&xml);
                    if tid.is_none() {
                        tid = t;
                    }
                    if ver.is_none() {
                        ver = v;
                    }
                }
            }
        }
    }
    if tid.is_none() {
        if let Some(dir_name) = root_dir.file_name().and_then(|n| n.to_str()) {
            tid = crate::save::extract_title_id_hint("wiiu", dir_name);
        }
    }
    (tid, ver.unwrap_or(0))
}

/// 解析 NUS `title.tmd` 的 `(title_id, title_version)`，无明文 Title ID 时回退目录名线索。
pub fn resolve_wiiu_nus_info(tmd_path: &Path) -> (Option<String>, u16) {
    if let Ok(file) = std::fs::File::open(tmd_path) {
        let mut buf = Vec::new();
        if file.take(4096).read_to_end(&mut buf).is_ok() {
            if let Some((tid, ver)) = crate::save::parse_tmd_info(&buf) {
                return (Some(tid), ver);
            }
        }
    }
    let hint = tmd_path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .and_then(|name| crate::save::extract_title_id_hint("wiiu", name));
    (hint, 0)
}

/// 检测目录是否为 Loadiine 形态的 Wii U 更新档或 DLC（含 `content/` + `meta/meta.xml` + `code/`，
/// 且 `code/app.xml` / `meta/meta.xml` / 目录名表明为 `0005000e` 或 `0005000c`；DLC 可不含 `.rpx`）。
pub fn is_wiiu_loadiine_addon_dir(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let content_dir = crate::find_ci_child(dir, "content").filter(|p| p.is_dir())?;
    let _ = content_dir;
    let meta_dir = crate::find_ci_child(dir, "meta").filter(|p| p.is_dir())?;
    crate::find_ci_child(&meta_dir, "meta.xml").filter(|p| p.is_file())?;
    let code_dir = crate::find_ci_child(dir, "code").filter(|p| p.is_dir())?;
    let has_app_or_rpx = crate::find_ci_child(&code_dir, "app.xml")
        .is_some_and(|p| p.is_file())
        || std::fs::read_dir(&code_dir).ok()?.flatten().any(|e| {
            let p = e.path();
            p.is_file()
                && p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("rpx"))
        });
    if !has_app_or_rpx {
        return None;
    }
    let (tid, _) = resolve_wiiu_loadiine_info(dir);
    let tid = tid?;
    matches!(
        crate::save::classify_wiiu_title_id(&tid),
        crate::save::WiiuTitleKind::Update | crate::save::WiiuTitleKind::Dlc
    )
    .then(|| dir.to_path_buf())
}

/// 判断已知磁盘 Wii U 路径是否明确为更新档 / DLC / 系统数据（不应作为游戏本体入库）。
pub(super) fn is_wiiu_addon_or_system_path(path: &Path) -> bool {
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
    {
        if let (Some(tid), _) = resolve_wiiu_nus_info(path) {
            return crate::save::wiiu_is_addon_or_system_title_id(&tid);
        }
        return false;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext == "rpx" {
        if path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("code"))
        {
            if let Some(root) = path.parent().and_then(|p| p.parent()) {
                if let (Some(tid), _) = resolve_wiiu_loadiine_info(root) {
                    return crate::save::wiiu_is_addon_or_system_title_id(&tid);
                }
            }
        }
        return false;
    }
    if ext == "wua" {
        let titles = list_wua_titles(path);
        if !titles.is_empty() {
            return titles
                .iter()
                .all(|(tid, _)| crate::save::wiiu_is_addon_or_system_title_id(tid));
        }
        return false;
    }
    if ext == "zip" {
        return zip_is_explicit_wiiu_addon_only(path);
    }
    false
}

/// 为 Wii U 游戏条目（同一基础 Title ID 去重）计算确定性优先级元组：越小越优。
/// 格式优先级：`.wua` < Loadiine (`code/*.rpx`) < 盘镜像/独立可执行文件 < 完整 NUS (`title.tik`) < 缺票 NUS < `.zip`。
pub fn wiiu_entry_priority(path: &Path) -> (u8, u8, usize, String) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let format_tier = if ext == "wua" {
        0
    } else if ext == "rpx"
        && path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("code"))
    {
        1
    } else if matches!(ext.as_str(), "wud" | "wux" | "iso" | "elf" | "rpx") {
        2
    } else if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
    {
        let has_tik = path
            .parent()
            .and_then(|dir| crate::find_ci_child(dir, "title.tik"))
            .is_some_and(|p| p.is_file());
        if has_tik { 3 } else { 4 }
    } else if ext == "zip" {
        5
    } else {
        6
    };
    let has_dup_suffix = |s: &str| -> bool {
        let Some(inner) = s.strip_suffix(')') else {
            return false;
        };
        let Some((_, digits)) = inner.rsplit_once('(') else {
            return false;
        };
        (1..=2).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit())
    };
    let is_numbered = path
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(has_dup_suffix)
        || path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .is_some_and(has_dup_suffix);
    let path_str = path.to_string_lossy().into_owned();
    (format_tier, u8::from(is_numbered), path_str.len(), path_str)
}

/// 读 .iso 盘头 0x20 字节：0x1C 处的 GameCube 魔数（大端 0xC2339F3D）命中 → "gc"。
pub(super) fn sniff_gamecube_iso(path: &Path) -> Option<&'static str> {
    let mut buf = [0u8; 0x20];
    let n = std::fs::File::open(path).ok()?.read(&mut buf).ok()?;
    if n >= 0x20 && buf[0x1C..0x20] == [0xC2, 0x33, 0x9F, 0x3D] {
        Some("gc")
    } else {
        None
    }
}

/// 读 .iso 精确判定 PS2（三步 seek，每步 ≤ 16 KiB，与镜像布局无关）：
/// PVD `PLAYSTATION` → 根目录记录遍历找 `SYSTEM.CNF` → 内容含 `BOOT2`。
/// 不能再用头部窗口找 BOOT2：实测生化危机4.iso（SLPM_662.13，重排布局）
/// 的 SYSTEM.CNF 数据在盘尾 LBA 2151788（≈4.1 GiB），头部 1 MiB 内没有
/// BOOT2 字符串（2026-12-23 用户实测）。PS1 的 SYSTEM.CNF 是 "BOOT ="，
/// 不会命中，仍被 sniff_playstation_iso 拒绝兜底。
pub(super) fn sniff_ps2_iso(path: &Path) -> bool {
    use std::io::{Seek, SeekFrom};
    const PVD: usize = 0x8000;
    const SECTOR: u64 = 2048;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut pvd = [0u8; PVD + 190]; // PVD 到根目录记录（offset 156+34）为止
    if file.read_exact(&mut pvd).is_err() {
        return false;
    }
    if !playstation_pvd(&pvd) {
        return false;
    }
    let rec = &pvd[PVD + 156..PVD + 156 + 34];
    let root_lba = u32::from_le_bytes([rec[2], rec[3], rec[4], rec[5]]) as u64;
    let root_size = u32::from_le_bytes([rec[10], rec[11], rec[12], rec[13]]) as usize;
    if root_lba == 0 || root_size == 0 {
        return false;
    }
    // 根目录通常 1-2 扇区；读前 8 扇区，SYSTEM.CNF 记录总在其内
    let dir_len = root_size.clamp(SECTOR as usize, 8 * SECTOR as usize);
    let mut dir = vec![0u8; dir_len];
    if file.seek(SeekFrom::Start(root_lba * SECTOR)).is_err() {
        return false;
    }
    if file.read(&mut dir).is_err() {
        return false;
    }
    let Some(cnf_lba) = dir_entry_lba(&dir, b"SYSTEM.CNF") else {
        return false;
    };
    let mut cnf = [0u8; 512];
    if file.seek(SeekFrom::Start(cnf_lba * SECTOR)).is_err() {
        return false;
    }
    let n = file.read(&mut cnf).unwrap_or(0);
    cnf[..n].windows(5).any(|w| w == b"BOOT2")
}

/// 仅凭已知头缓冲区判定 `.iso` 是否明确属于非 PSP 镜像或数据/操作系统光盘。
/// （对全 0 合成测试镜像及未命中 ISO9660/非 PSP 魔数的切片保持 `false`，保留历史合成测试兼容。）
pub(super) fn is_non_psp_iso_head(head: &[u8], file: Option<&mut std::fs::File>) -> bool {
    use std::io::{Seek, SeekFrom};
    const PVD: usize = 0x8000;
    const SECTOR: u64 = 2048;

    let scan_len = head.len().min(64 * 1024);
    let prefix = &head[..scan_len];
    if sniff_disc_magic(prefix).is_some()
        || prefix.windows(24).any(|w| w == b"PC Engine CD-ROM SYSTEM")
        || prefix.starts_with(b"\x01ZZZZZ\x01")
        || prefix.windows(7).any(|w| w == b"CD-RTOS")
    {
        return true;
    }

    if head.len() < PVD + 190 || &head[PVD + 1..PVD + 6] != b"CD001" {
        return false;
    }
    let sys_id_raw = &head[PVD + 8..PVD + 40];
    let sys_end = sys_id_raw
        .iter()
        .rposition(|&b| b != b' ' && b != 0)
        .map_or(0, |i| i + 1);
    let sys_id = &sys_id_raw[..sys_end];
    if sys_id.starts_with(b"PSP GAME") {
        return false;
    }
    if sys_id.is_empty() {
        return false;
    }

    // 有非 PSP system_identifier（如 LINUX / SEGA_CD / WIN32 等）时，复核根目录是否存在 PSP_GAME 或 UMD_DATA.BIN
    let rec = &head[PVD + 156..PVD + 156 + 34];
    let root_lba = u32::from_le_bytes([rec[2], rec[3], rec[4], rec[5]]) as u64;
    let root_size = u32::from_le_bytes([rec[10], rec[11], rec[12], rec[13]]) as usize;
    if root_lba == 0 || root_size == 0 {
        return true;
    }
    let dir_len = root_size.clamp(SECTOR as usize, 8 * SECTOR as usize);
    let off = (root_lba * SECTOR) as usize;
    let mut owned_dir = Vec::new();
    let dir_slice: &[u8] = if off < head.len() && off + dir_len <= head.len() {
        &head[off..off + dir_len]
    } else if let Some(f) = file {
        owned_dir.resize(dir_len, 0);
        if f.seek(SeekFrom::Start(root_lba * SECTOR)).is_err() {
            return true;
        }
        let n = f.read(&mut owned_dir).unwrap_or(0);
        &owned_dir[..n]
    } else {
        return true;
    };
    dir_entry_lba(dir_slice, b"PSP_GAME").is_none()
        && dir_entry_lba(dir_slice, b"UMD_DATA.BIN").is_none()
}

/// 检测同目录下是否由 `.cue` / `.toc` / `.ccd` 光盘清单引用该 `.iso` 作为音视频/数据轨道，
/// 防止将多轨光盘（如 Sega CD `.cue + .iso`）重复或误归类为 PSP。
pub(super) fn is_companion_iso_file(path: &Path) -> bool {
    if !path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("iso"))
        || !path.is_file()
    {
        return false;
    }
    let Some(target_name) = path.file_name().and_then(|n| n.to_str()).map(str::to_ascii_lowercase)
    else {
        return false;
    };
    let target_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let Some(parent) = path.parent() else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return false;
    };
    let matches_name = |raw: &str| -> bool {
        let leaf = raw
            .trim()
            .trim_matches('"')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("");
        !leaf.is_empty() && leaf.to_ascii_lowercase() == target_name
    };
    for entry in entries.flatten() {
        let sibling = entry.path();
        let Some(ext) = sibling
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
        else {
            continue;
        };
        if !matches!(ext.as_str(), "cue" | "toc" | "ccd") {
            continue;
        }
        if ext == "ccd"
            && sibling
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.to_ascii_lowercase() == target_stem)
        {
            return true;
        }
        if entry.metadata().is_ok_and(|m| m.len() <= 256 * 1024) {
            if let Ok(text) = std::fs::read_to_string(&sibling) {
                if ext == "ccd" {
                    if text.lines().any(|l| {
                        let t = l.trim();
                        let lower = t.to_ascii_lowercase();
                        (lower.starts_with("file=") || lower.starts_with("image="))
                            && t.split_once('=').is_some_and(|(_, v)| matches_name(v))
                    }) {
                        return true;
                    }
                } else if parse_cue_files(&text).iter().any(|f| matches_name(f)) {
                    return true;
                }
            }
        }
    }
    false
}

/// 读取首 64 KiB 检测 `.iso` 是否属于 Sega CD / Saturn / Dreamcast / PC-FX / PCE-CD /
/// raw PS1 / Linux 等非 PSP 光盘。
pub(super) fn sniff_non_psp_disc_iso(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = vec![0u8; 64 * 1024];
    let n = read_up_to(&mut file, &mut head);
    if n == 0 {
        return false;
    }
    is_non_psp_iso_head(&head[..n], Some(&mut file))
}

/// 从 cue/toc 文本里按出现顺序提取去重后的 `FILE "..."` 文件名。
fn parse_cue_files(text: &str) -> Vec<String> {
    let mut files = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        if t.len() > 5 && t[..4].eq_ignore_ascii_case("FILE") {
            let rest = t[4..].trim_start();
            if let Some(stripped) = rest.strip_prefix('"') {
                if let Some(end) = stripped.find('"') {
                    let name = stripped[..end].to_owned();
                    if !files.contains(&name) {
                        files.push(name);
                    }
                }
            }
        }
    }
    files
}

/// 从 cue/toc 文本里取第一个 `FILE "..."` 的文件名。
fn parse_cue_first_file(text: &str) -> Option<String> {
    parse_cue_files(text).into_iter().next()
}
