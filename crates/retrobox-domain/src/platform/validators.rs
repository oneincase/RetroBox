//! 各平台 ROM 头魔数与容器格式校验器。

use super::disc::{chd_head_is_non_optical, is_non_psp_iso_head};

/// NES iNES 魔数
pub(super) fn valid_nes_rom(rom: &[u8]) -> bool {
    rom.len() >= 16 && &rom[..4] == b"NES\x1a"
}

/// GB/GBC 0x104 处的任天堂 logo（48 字节，Pan Docs 标准）
pub(super) const GB_LOGO: [u8; 48] = [
    0xCE, 0xED, 0x66, 0x66, 0xCC, 0x0D, 0x00, 0x0B, 0x03, 0x73, 0x00, 0x83, 0x00, 0x0C, 0x00, 0x0D,
    0x00, 0x08, 0x11, 0x1F, 0x88, 0x89, 0x00, 0x0E, 0xDC, 0xCC, 0x6E, 0xE6, 0xDD, 0xDD, 0xD9, 0x99,
    0xBB, 0xBB, 0x67, 0x63, 0x6E, 0x0E, 0xEC, 0xCC, 0xDD, 0xDC, 0x99, 0x9F, 0xBB, 0xB9, 0x33, 0x3E,
];

pub(super) fn valid_gb_rom(rom: &[u8]) -> bool {
    rom.len() >= 0x134 && rom[0x104..0x134] == GB_LOGO
}

/// 归档魔数（zip/7z）——家用机平台出现即说明是改名压缩包，不是 ROM。
pub(super) fn looks_like_archive(rom: &[u8]) -> bool {
    rom.starts_with(&[0x50, 0x4B]) // "PK"
        || rom.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) // "7z¼¯'"
}

/// 弱校验：无可靠魔数的平台（GBA/SNES/MD/PCE）只排除明显不是 ROM 的文件
/// （过小、归档改名）。
pub(super) fn valid_weak_rom(rom: &[u8]) -> bool {
    rom.len() >= 4096 && !looks_like_archive(rom)
}

/// 街机 ROM 是按 MAME 命名组织的 zip/7z 归档，具体游戏由核心按 CRC 匹配；
/// 这里只校验归档魔数，排除误扫的普通压缩包之外的文件。
pub(super) fn valid_archive_rom(rom: &[u8]) -> bool {
    const ZIP_MAGIC: [u8; 4] = [0x50, 0x4B, 0x03, 0x04]; // "PK\x03\x04"
    const SEVENZIP_MAGIC: [u8; 6] = [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]; // "7z¼¯'"
    rom.len() >= 4096 && (rom.starts_with(&ZIP_MAGIC) || rom.starts_with(&SEVENZIP_MAGIC))
}

/// NDS 头校验复杂（扩展区偏移不定），沿用“不校验、交给核心拒绝”的既有行为。
pub(super) fn valid_nds_rom(_rom: &[u8]) -> bool {
    true
}

/// 判断是否为包含有效光盘条目扩展名的 `.m3u` 播放列表文本。
fn looks_like_m3u_playlist(rom: &[u8]) -> bool {
    if rom.is_empty() || rom.len() > 64 * 1024 {
        return false;
    }
    let Ok(text) = std::str::from_utf8(rom) else {
        return false;
    };
    let text = text.trim_start_matches('\u{feff}');
    text.lines().any(|line| {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return false;
        }
        let lower = trimmed.to_ascii_lowercase();
        [
            ".cue", ".chd", ".ccd", ".toc", ".iso", ".img", ".pbp", ".bin", ".mdf", ".ecm",
            ".gdi", ".cdi",
        ]
            .iter()
            .any(|ext| lower.ends_with(ext))
    })
}

/// PS1：cue 是小文本（引用 bin），chd 有 MComprHD 魔数；iso/img/mdf 弱校验
/// 交给核心拒绝。注意 `.bin` 无可靠归属（会被其他平台的镜像引用），不参与识别。
pub(super) fn valid_psx_rom(rom: &[u8]) -> bool {
    if looks_like_archive(rom) {
        return false;
    }
    if rom.starts_with(b"MComprHD") {
        return !chd_head_is_non_optical(rom); // 排除 GDDD/GDID 街机硬盘等非光盘 CHD
    }
    if looks_like_m3u_playlist(rom) {
        return true;
    }
    let head = &rom[..rom.len().min(64)];
    let ascii = head
        .iter()
        .all(|b| (0x20..=0x7e).contains(b) || matches!(b, b'\n' | b'\r' | b'\t'));
    if ascii && (head.windows(4).any(|w| w == b"FILE") || head.windows(5).any(|w| w == b"TRACK")) {
        return true; // cue
    }
    rom.len() >= 4096
}

/// PCE：HuCard ROM（≥4KB 弱校验）或 PCE-CD 的 cue 文本。
/// PCE-CD 的 .cue 只有 1-2KB，不能套用 valid_weak_rom（会被判
/// "invalid ROM header"，2026-12-23 实测 Ys IV 的 cue 1365 字节）。
pub(super) fn valid_pce_rom(rom: &[u8]) -> bool {
    if valid_weak_rom(rom) {
        return true;
    }
    if looks_like_archive(rom) {
        return false;
    }
    let head = &rom[..rom.len().min(64)];
    let ascii = head
        .iter()
        .all(|b| (0x20..=0x7e).contains(b) || matches!(b, b'\n' | b'\r' | b'\t'));
    ascii && (head.windows(4).any(|w| w == b"FILE") || head.windows(5).any(|w| w == b"TRACK"))
}

pub(super) fn valid_psp_rom(rom: &[u8]) -> bool {
    if looks_like_archive(rom) {
        return false;
    }
    if rom.starts_with(b"CISO") || rom.starts_with(b"\0PBP") {
        return true;
    }
    rom.len() >= 4096 && !is_non_psp_iso_head(rom, None)
}

/// 光盘镜像通用弱校验（cue/chd/ccd/toc/m3u 等）：同 valid_psx_rom 的形态判定。
/// Saturn / PC-FX / Sega CD 这类光盘平台用。
pub(super) fn valid_disc_rom(rom: &[u8]) -> bool {
    if looks_like_archive(rom) {
        return false;
    }
    if rom.starts_with(b"MComprHD") {
        return !chd_head_is_non_optical(rom); // 排除非光盘 CHD
    }
    if looks_like_m3u_playlist(rom) {
        return true;
    }
    let head = &rom[..rom.len().min(64)];
    let ascii = head
        .iter()
        .all(|b| (0x20..=0x7e).contains(b) || matches!(b, b'\n' | b'\r' | b'\t'));
    if ascii && (head.windows(4).any(|w| w == b"FILE") || head.windows(5).any(|w| w == b"TRACK")) {
        return true; // cue / toc
    }
    rom.len() >= 4096
}

/// N64：z64/v64/n64 的字节序魔数是同一组数字的排列（0x80371240 等）；
/// `.u1` 是 64DD 磁盘映像，弱校验。
pub(super) fn valid_n64_rom(rom: &[u8]) -> bool {
    if looks_like_archive(rom) {
        return false;
    }
    matches!(
        rom.get(..4),
        Some([0x80, 0x37, 0x12, 0x40])
            | Some([0x37, 0x80, 0x40, 0x12])
            | Some([0x40, 0x12, 0x37, 0x80])
    )
}

fn looks_like_gdi_descriptor(rom: &[u8]) -> bool {
    if rom.is_empty() || rom.len() > 64 * 1024 {
        return false;
    }
    let Ok(text) = std::str::from_utf8(rom) else {
        return false;
    };
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let Some(first) = lines.next() else {
        return false;
    };
    let Ok(track_count) = first.parse::<u16>() else {
        return false;
    };
    if track_count == 0 || track_count > 99 {
        return false;
    }
    lines.any(|line| {
        let mut cols = line.split_whitespace();
        matches!(
            (cols.next(), cols.next(), cols.next(), cols.next(), cols.next()),
            (Some(a), Some(b), Some(c), Some(d), Some(_))
                if a.chars().all(|ch| ch.is_ascii_digit())
                    && b.chars().all(|ch| ch.is_ascii_digit())
                    && c.chars().all(|ch| ch.is_ascii_digit())
                    && d.chars().all(|ch| ch.is_ascii_digit())
        )
    })
}

/// Dreamcast：GDI 是文本（列出音轨），CDI 二进制，CHD 有 MComprHD 魔数。
/// 用通用光盘弱校验即可（交给核心拒绝）。
pub(super) fn valid_dreamcast_rom(rom: &[u8]) -> bool {
    valid_disc_rom(rom) || looks_like_gdi_descriptor(rom)
}

/// GameCube 盘头魔数（Dolphin DiscUtils::GAMECUBE_DISC_MAGIC）：偏移 0x1C，大端 u32。
/// 也接受其它 GC 镜像格式（rvz/wia/gcz/wbfs/ciso/tgc/dol）的弱校验。
pub(super) fn valid_gamecube_rom(rom: &[u8]) -> bool {
    if looks_like_archive(rom) {
        return false;
    }
    if rom.len() >= 0x20 && rom[0x1C..0x20] == [0xC2, 0x33, 0x9F, 0x3D] {
        return true; // GameCube GCM/ISO
    }
    valid_weak_rom(rom)
}

/// ISO9660 PVD（0x8000）的 system_identifier 以 "PLAYSTATION" 开头。
/// PS1/PS2 共同特征（PSP 镜像为 "PSP GAME"），只证明是 PlayStation 光盘。
pub(super) fn playstation_pvd(bytes: &[u8]) -> bool {
    bytes.len() >= 0x8013
        && bytes[0x8001..0x8006] == *b"CD001"
        && bytes[0x8008..0x8013].starts_with(b"PLAYSTATION")
}

/// ISO9660 目录记录遍历：在目录数据里按名字（不含 ";1" 版本号）找记录，
/// 返回其数据区 LBA。记录不跨扇区，首字节 0 表示本扇区余量已尽。
pub(super) fn dir_entry_lba(dir: &[u8], name: &[u8]) -> Option<u64> {
    const SECTOR: usize = 2048;
    let mut pos = 0usize;
    while pos < dir.len() {
        let len = dir[pos] as usize;
        if len == 0 {
            let next = (pos / SECTOR + 1) * SECTOR;
            if next >= dir.len() {
                break;
            }
            pos = next;
            continue;
        }
        if pos + len > dir.len() {
            break;
        }
        let name_len = dir[pos + 32] as usize;
        if name_len > 0 && pos + 33 + name_len <= pos + len {
            let entry = &dir[pos + 33..pos + 33 + name_len];
            let base = entry.split(|&b| b == b';').next().unwrap_or(entry);
            if base.eq_ignore_ascii_case(name) {
                return Some(u32::from_le_bytes([
                    dir[pos + 2],
                    dir[pos + 3],
                    dir[pos + 4],
                    dir[pos + 5],
                ]) as u64);
            }
        }
        pos += len;
    }
    None
}

/// PS2 校验器：PVD 必须是 PLAYSTATION，且头部窗口内出现任一 PS2 特征。
/// 头部窗口（ROM_HEAD_BYTES = 1 MiB）无法保证覆盖 SYSTEM.CNF 数据（实测
/// 生化危机4.iso 的 SYSTEM.CNF 在盘尾，重排布局），所以校验接受三个特征
/// 之一，与归属嗅探（精确解析）互补，避免"嗅探判 ps2、校验拒绝"的不一致：
/// a) "BOOT2" 字符串——常规布局 SYSTEM.CNF 就在头部；
/// b) 根目录扇区落在头部内且能解析出 SYSTEM.CNF 记录名（数据区虽远，
///    但根目录紧跟 PVD，通常 LBA < 300）；
/// c) "cdrom0:\" 路径特征——PS2 独有（PS1 用 "cdrom:"）。
/// 改名压缩包仍拒绝。
pub(super) fn valid_ps2_rom(rom: &[u8]) -> bool {
    if looks_like_archive(rom) || !playstation_pvd(rom) {
        return false;
    }
    if rom.windows(5).any(|w| w == b"BOOT2") {
        return true;
    }
    if head_root_has_system_cnf(rom) {
        return true;
    }
    rom.windows(8).any(|w| w == b"cdrom0:\\")
}

/// head 覆盖根目录首扇区时，解析其中是否含 SYSTEM.CNF 记录名。
fn head_root_has_system_cnf(bytes: &[u8]) -> bool {
    const PVD: usize = 0x8000;
    let Some(rec) = bytes.get(PVD + 156..PVD + 156 + 34) else {
        return false;
    };
    let root_lba = u32::from_le_bytes([rec[2], rec[3], rec[4], rec[5]]) as usize;
    let root_size = u32::from_le_bytes([rec[10], rec[11], rec[12], rec[13]]) as usize;
    if root_lba == 0 || root_size == 0 {
        return false;
    }
    let start = root_lba * 2048;
    if start >= bytes.len() {
        return false;
    }
    let len = root_size.min(bytes.len() - start).min(2048 * 8);
    dir_entry_lba(&bytes[start..start + len], b"SYSTEM.CNF").is_some()
}

/// Flash（SWF）：FWS 未压缩 / CWS zlib / ZWS LZMA，第 4 字节是版本号。
/// SWF 可以只有几百字节（小动画），不适用 4 KiB 下限。
pub(super) fn valid_swf_rom(rom: &[u8]) -> bool {
    rom.len() >= 8
        && rom[3] >= 1
        && matches!(rom[0], b'F' | b'C' | b'Z')
        && &rom[1..3] == b"WS"
}

/// J2ME（jar）：jar 即 zip 容器（PK\x03\x04）。MIDlet 套件远大于 4 KiB，
/// 用下限排除误扫的小文件；套件内部结构交 FreeJ2ME 核心裁决。
pub(super) fn valid_jar_rom(rom: &[u8]) -> bool {
    rom.len() >= 4096 && rom.starts_with(&[0x50, 0x4B, 0x03, 0x04])
}

/// PS Vita（`.vpk`/NoNpDrm `.zip`、`.pkg`、已解密 `eboot.bin`）：
/// 放宽自制程序最小体积下限至 256 字节，避免极简自制 `.vpk` 被拒。
pub(super) fn valid_psv_rom(rom: &[u8]) -> bool {
    if rom.len() >= 256 && rom.starts_with(&[0x50, 0x4B, 0x03, 0x04]) {
        return true; // .vpk / NoNpDrm .zip
    }
    if rom.len() >= 128 && rom.starts_with(b"\x7FPKG") {
        return true; // Sony .pkg
    }
    rom.len() >= 64 && (rom.starts_with(b"SCE\0") || rom.starts_with(b"\x7FELF"))
}

/// Wii U（`.wua`/`.wux`/`.wud`/`.iso`/`.rpx`/`.elf`/`title.tmd`）：
/// 大文件（> LAZY_ROM_LIMIT）经 `profile_for_path` 确认容器签名后仅传 1 MiB 校验头；
/// 小文件严格检查 ZArchive / WUX0 / ELF(PPC RPX/ELF) / WUD("WUP-") / TMD 头。
pub(super) fn valid_wiiu_rom(rom: &[u8]) -> bool {
    if rom.len() < 32 || looks_like_archive(rom) {
        return false;
    }
    if rom.starts_with(&[0x57, 0x55, 0x58, 0x30, 0x2E, 0xD0, 0x99, 0x10]) {
        return true;
    }
    // RPX (ELF32 big-endian OSABI 0xCAFE) 或 PowerPC ELF32（e_machine = 0x0014）
    if rom.starts_with(b"\x7FELF")
        && rom[4] == 1
        && rom[5] == 2
        && (rom[6..9] == [1, 0xCA, 0xFE] || rom[18..20] == [0x00, 0x14])
    {
        return true;
    }
    if rom.starts_with(b"WUP-") {
        return true;
    }
    if rom.len() >= 144
        && rom[rom.len() - 8..] == [0x61, 0xBF, 0x3A, 0x01, 0x16, 0x9F, 0x52, 0xD6]
    {
        return true;
    }
    if rom.len() >= 484 && rom.starts_with(&[0x00, 0x01, 0x00]) {
        return true;
    }
    false
}
