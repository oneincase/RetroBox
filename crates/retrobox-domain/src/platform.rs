#![allow(dead_code)]

//! 平台档案表：游戏库扫描、平台识别、核心路径解析和运行时能力的单一事实来源。
//! 新增 S 级平台时只需扩充 `PROFILES`，扫描、启动和核心加载自动跟随。

use std::io::Read;
use std::path::{Path, PathBuf};

pub type RomValidator = fn(&[u8]) -> bool;

#[derive(Clone, Copy, Debug)]
pub struct PlatformProfile {
    /// 平台标识，与游戏库、存档元数据和 UI 筛选值一致（如 "nes"、"megadrive"）
    pub id: &'static str,
    /// UI 展示名（大写缩写，如 "MD"）
    pub display_name: &'static str,
    /// 该平台的 ROM 扩展名（小写）
    pub extensions: &'static [&'static str],
    /// 捆绑在 Resources/ 下的默认核心文件名
    pub default_core_file: &'static str,
    /// 核心路径环境变量（覆盖捆绑路径）
    pub core_env_var: &'static str,
    /// 启动时自动加载的 ROM 环境变量（可选）
    pub rom_env_var: &'static str,
    /// av_info 缺失时的音频采样率回退值
    pub fallback_sample_rate: f64,
    /// 集成测试期望的 fps 范围（含公差）
    pub expected_fps: (f64, f64),
    /// 运行前必须就绪 BIOS/固件（NDS 需要，其余核心可 HLE 启动）
    pub needs_bios: bool,
    /// 支持触摸输入（NDS 下屏）
    pub touch: bool,
    /// 卸载会崩溃的核心（melonDS）：退出游戏时驻留内存而不是 unload
    pub parked_unload: bool,
    /// ROM 头校验器；返回 false 的文件在扫描和加载时被拒绝
    pub validator: RomValidator,
}

/// NES iNES 魔数
fn valid_nes_rom(rom: &[u8]) -> bool {
    rom.len() >= 16 && &rom[..4] == b"NES\x1a"
}

/// GB/GBC 0x104 处的任天堂 logo（48 字节，Pan Docs 标准）
const GB_LOGO: [u8; 48] = [
    0xCE, 0xED, 0x66, 0x66, 0xCC, 0x0D, 0x00, 0x0B, 0x03, 0x73, 0x00, 0x83, 0x00, 0x0C, 0x00, 0x0D,
    0x00, 0x08, 0x11, 0x1F, 0x88, 0x89, 0x00, 0x0E, 0xDC, 0xCC, 0x6E, 0xE6, 0xDD, 0xDD, 0xD9, 0x99,
    0xBB, 0xBB, 0x67, 0x63, 0x6E, 0x0E, 0xEC, 0xCC, 0xDD, 0xDC, 0x99, 0x9F, 0xBB, 0xB9, 0x33, 0x3E,
];

fn valid_gb_rom(rom: &[u8]) -> bool {
    rom.len() >= 0x134 && rom[0x104..0x134] == GB_LOGO
}

/// 归档魔数（zip/7z）——家用机平台出现即说明是改名压缩包，不是 ROM。
fn looks_like_archive(rom: &[u8]) -> bool {
    rom.starts_with(&[0x50, 0x4B]) // "PK"
        || rom.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) // "7z¼¯'"
}

/// 弱校验：无可靠魔数的平台（GBA/SNES/MD/PCE）只排除明显不是 ROM 的文件
/// （过小、归档改名）。
fn valid_weak_rom(rom: &[u8]) -> bool {
    rom.len() >= 4096 && !looks_like_archive(rom)
}

/// 街机 ROM 是按 MAME 命名组织的 zip/7z 归档，具体游戏由核心按 CRC 匹配；
/// 这里只校验归档魔数，排除误扫的普通压缩包之外的文件。
fn valid_archive_rom(rom: &[u8]) -> bool {
    const ZIP_MAGIC: [u8; 4] = [0x50, 0x4B, 0x03, 0x04]; // "PK\x03\x04"
    const SEVENZIP_MAGIC: [u8; 6] = [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]; // "7z¼¯'"
    rom.len() >= 4096 && (rom.starts_with(&ZIP_MAGIC) || rom.starts_with(&SEVENZIP_MAGIC))
}

/// NDS 头校验复杂（扩展区偏移不定），沿用“不校验、交给核心拒绝”的既有行为。
fn valid_nds_rom(_rom: &[u8]) -> bool {
    true
}

/// PS1：cue 是小文本（引用 bin），chd 有 MComprHD 魔数；iso/img/mdf 弱校验
/// 交给核心拒绝。注意 `.bin` 无可靠归属（会被其他平台的镜像引用），不参与识别。
fn valid_psx_rom(rom: &[u8]) -> bool {
    if looks_like_archive(rom) {
        return false;
    }
    if rom.starts_with(b"MComprHD") {
        return true; // chd
    }
    let head = &rom[..rom.len().min(64)];
    let ascii = head.iter().all(|b| (0x20..=0x7e).contains(b) || matches!(b, b'\n' | b'\r' | b'\t'));
    if ascii && (head.windows(4).any(|w| w == b"FILE") || head.windows(5).any(|w| w == b"TRACK")) {
        return true; // cue
    }
    rom.len() >= 4096
}

/// PCE：HuCard ROM（≥4KB 弱校验）或 PCE-CD 的 cue 文本。
/// PCE-CD 的 .cue 只有 1-2KB，不能套用 valid_weak_rom（会被判
/// "invalid ROM header"，2026-12-23 实测 Ys IV 的 cue 1365 字节）。
fn valid_pce_rom(rom: &[u8]) -> bool {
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

/// PSP：CSO 有 CISO 魔数，PBP 有 `\0PBP` 魔数，ISO 弱校验交给核心拒绝。
/// 检测 PS1/PS2 光盘镜像：ISO9660 PVD（offset 0x8000）的
/// system_identifier 以 "PLAYSTATION" 开头（PSP 镜像为 "PSP GAME"）。
/// 读不出或特征不匹配返回 false。
fn sniff_playstation_iso(path: &Path) -> bool {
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

fn valid_psp_rom(rom: &[u8]) -> bool {
    if looks_like_archive(rom) {
        return false;
    }
    rom.starts_with(b"CISO") || rom.starts_with(b"\0PBP") || rom.len() >= 4096
}

/// 光盘镜像通用弱校验（cue/chd/ccd/toc/m3u 等）：同 valid_psx_rom 的形态判定。
/// Saturn / PC-FX / Sega CD 这类光盘平台用。
fn valid_disc_rom(rom: &[u8]) -> bool {
    if looks_like_archive(rom) {
        return false;
    }
    if rom.starts_with(b"MComprHD") {
        return true; // chd
    }
    let head = &rom[..rom.len().min(64)];
    let ascii = head.iter().all(|b| (0x20..=0x7e).contains(b) || matches!(b, b'\n' | b'\r' | b'\t'));
    if ascii && (head.windows(4).any(|w| w == b"FILE") || head.windows(5).any(|w| w == b"TRACK")) {
        return true; // cue / toc
    }
    rom.len() >= 4096
}

/// N64：z64/v64/n64 的字节序魔数是同一组数字的排列（0x80371240 等）；
/// `.u1` 是 64DD 磁盘映像，弱校验。
fn valid_n64_rom(rom: &[u8]) -> bool {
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

/// Dreamcast：GDI 是文本（列出音轨），CDI 二进制，CHD 有 MComprHD 魔数。
/// 用通用光盘弱校验即可（交给核心拒绝）。
fn valid_dreamcast_rom(rom: &[u8]) -> bool {
    valid_disc_rom(rom)
}

/// GameCube 盘头魔数（Dolphin DiscUtils::GAMECUBE_DISC_MAGIC）：偏移 0x1C，大端 u32。
/// 也接受其它 GC 镜像格式（rvz/wia/gcz/wbfs/ciso/tgc/dol）的弱校验。
fn valid_gamecube_rom(rom: &[u8]) -> bool {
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
fn playstation_pvd(bytes: &[u8]) -> bool {
    bytes.len() >= 0x8013
        && bytes[0x8001..0x8006] == *b"CD001"
        && bytes[0x8008..0x8013].starts_with(b"PLAYSTATION")
}

/// ISO9660 目录记录遍历：在目录数据里按名字（不含 ";1" 版本号）找记录，
/// 返回其数据区 LBA。记录不跨扇区，首字节 0 表示本扇区余量已尽。
fn dir_entry_lba(dir: &[u8], name: &[u8]) -> Option<u64> {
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
fn valid_ps2_rom(rom: &[u8]) -> bool {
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
fn valid_swf_rom(rom: &[u8]) -> bool {
    rom.len() >= 8
        && rom[3] >= 1
        && matches!(rom[0], b'F' | b'C' | b'Z')
        && &rom[1..3] == b"WS"
}

/// J2ME（jar）：jar 即 zip 容器（PK\x03\x04）。MIDlet 套件远大于 4 KiB，
/// 用下限排除误扫的小文件；套件内部结构交 FreeJ2ME 核心裁决。
fn valid_jar_rom(rom: &[u8]) -> bool {
    rom.len() >= 4096 && rom.starts_with(&[0x50, 0x4B, 0x03, 0x04])
}

/// 光盘/卡带镜像平台（PSP、PS1、3DS）的懒读上限：超过则不整读进内存，
/// 哈希走流式校验、加载按 need_fullpath 只传路径（平台档案仍是单一事实来源）。
pub const LAZY_ROM_LIMIT: u64 = 128 * 1024 * 1024;

/// 校验头读取长度：各平台魔数（NES/GB 头、PBP/CISO/CHD/NCSD、cue 文本）都在文件头部。
pub const ROM_HEAD_BYTES: u64 = 1024 * 1024;

pub const PROFILES: &[PlatformProfile] = &[
    PlatformProfile {
        id: "nes",
        display_name: "NES",
        extensions: &["nes", "fds", "unf", "unif"],
        default_core_file: "fceumm_libretro.dylib",
        core_env_var: "RETROBOX_NES_CORE",
        rom_env_var: "RETROBOX_NES_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (59.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_nes_rom,
    },
    PlatformProfile {
        id: "nds",
        display_name: "NDS",
        extensions: &["nds"],
        default_core_file: "melonds_libretro.dylib",
        core_env_var: "RETROBOX_NDS_CORE",
        rom_env_var: "RETROBOX_NDS_ROM",
        fallback_sample_rate: 32768.0,
        expected_fps: (57.0, 62.0),
        needs_bios: true,
        touch: true,
        parked_unload: true,
        validator: valid_nds_rom,
    },
    PlatformProfile {
        id: "gb",
        display_name: "GB",
        extensions: &["gb", "gbc"],
        default_core_file: "gambatte_libretro.dylib",
        core_env_var: "RETROBOX_GB_CORE",
        rom_env_var: "RETROBOX_GB_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (59.0, 61.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_gb_rom,
    },
    PlatformProfile {
        id: "gba",
        display_name: "GBA",
        extensions: &["gba"],
        default_core_file: "mgba_libretro.dylib",
        core_env_var: "RETROBOX_GBA_CORE",
        rom_env_var: "RETROBOX_GBA_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (59.0, 61.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "snes",
        display_name: "SNES",
        extensions: &["smc", "sfc"],
        default_core_file: "snes9x_libretro.dylib",
        core_env_var: "RETROBOX_SNES_CORE",
        rom_env_var: "RETROBOX_SNES_ROM",
        fallback_sample_rate: 32000.0,
        expected_fps: (59.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "megadrive",
        display_name: "MD",
        extensions: &["md", "gen"],
        default_core_file: "genesis_plus_gx_libretro.dylib",
        core_env_var: "RETROBOX_MD_CORE",
        rom_env_var: "RETROBOX_MD_ROM",
        fallback_sample_rate: 53404.0,
        expected_fps: (59.0, 61.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "pce",
        display_name: "PCE",
        extensions: &["pce"],
        default_core_file: "mednafen_pce_libretro.dylib",
        core_env_var: "RETROBOX_PCE_CORE",
        rom_env_var: "RETROBOX_PCE_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (58.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_pce_rom,
    },
    PlatformProfile {
        id: "arcade",
        display_name: "ARCADE",
        extensions: &["zip", "7z"],
        default_core_file: "fbneo_libretro.dylib",
        core_env_var: "RETROBOX_ARCADE_CORE",
        rom_env_var: "RETROBOX_ARCADE_ROM",
        fallback_sample_rate: 48000.0,
        expected_fps: (53.0, 62.5),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_archive_rom,
    },
    PlatformProfile {
        id: "ps1",
        display_name: "PS1",
        // cue 引用的 bin 不单独入库；.iso 让给 PSP（PS1 光盘镜像请转 cue/chd）
        extensions: &["cue", "img", "mdf", "ecm", "chd"],
        default_core_file: "pcsx_rearmed_libretro.dylib",
        core_env_var: "RETROBOX_PS1_CORE",
        rom_env_var: "RETROBOX_PS1_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (58.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_psx_rom,
    },
    PlatformProfile {
        id: "psp",
        display_name: "PSP",
        extensions: &["iso", "cso", "pbp", "elf"],
        default_core_file: "ppsspp_libretro.dylib",
        core_env_var: "RETROBOX_PSP_CORE",
        rom_env_var: "RETROBOX_PSP_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (55.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_psp_rom,
    },
    PlatformProfile {
        id: "3ds",
        display_name: "3DS",
        // 实验性：libretro 官方不再分发 Citra 核心，需用户自备 fork（Azah/Lime3DS 等）
        extensions: &["3ds", "cci", "cxi"],
        default_core_file: "citra_libretro.dylib",
        core_env_var: "RETROBOX_3DS_CORE",
        rom_env_var: "RETROBOX_3DS_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (25.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "sms",
        display_name: "SMS",
        extensions: &["sms"],
        default_core_file: "genesis_plus_gx_libretro.dylib",
        core_env_var: "RETROBOX_SMS_CORE",
        rom_env_var: "RETROBOX_SMS_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (58.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "gg",
        display_name: "GG",
        extensions: &["gg"],
        default_core_file: "genesis_plus_gx_libretro.dylib",
        core_env_var: "RETROBOX_GG_CORE",
        rom_env_var: "RETROBOX_GG_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (58.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "atari2600",
        display_name: "2600",
        extensions: &["a26", "mvc"],
        default_core_file: "stella2014_libretro.dylib",
        core_env_var: "RETROBOX_ATARI2600_CORE",
        rom_env_var: "RETROBOX_ATARI2600_ROM",
        fallback_sample_rate: 31400.0,
        expected_fps: (55.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "wonderswan",
        display_name: "WS",
        extensions: &["ws", "wsc", "pc2"],
        default_core_file: "mednafen_wswan_libretro.dylib",
        core_env_var: "RETROBOX_WONDERSWAN_CORE",
        rom_env_var: "RETROBOX_WONDERSWAN_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (58.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "ngp",
        display_name: "NGP",
        extensions: &["ngp", "ngc", "ngpc", "npc"],
        default_core_file: "mednafen_ngp_libretro.dylib",
        core_env_var: "RETROBOX_NGP_CORE",
        rom_env_var: "RETROBOX_NGP_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (55.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "pcfx",
        display_name: "PC-FX",
        extensions: &["cue", "chd", "ccd", "toc", "m3u"],
        default_core_file: "mednafen_pcfx_libretro.dylib",
        core_env_var: "RETROBOX_PCFX_CORE",
        rom_env_var: "RETROBOX_PCFX_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (55.0, 62.0),
        needs_bios: true,
        touch: false,
        parked_unload: false,
        validator: valid_disc_rom,
    },
    PlatformProfile {
        id: "segacd",
        display_name: "CD",
        extensions: &["cue", "chd", "ccd", "toc", "m3u"],
        default_core_file: "genesis_plus_gx_libretro.dylib",
        core_env_var: "RETROBOX_SEGACD_CORE",
        rom_env_var: "RETROBOX_SEGACD_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (58.0, 62.0),
        needs_bios: true,
        touch: false,
        parked_unload: false,
        validator: valid_disc_rom,
    },
    PlatformProfile {
        id: "32x",
        display_name: "32X",
        extensions: &["32x"],
        default_core_file: "picodrive_libretro.dylib",
        core_env_var: "RETROBOX_32X_CORE",
        rom_env_var: "RETROBOX_32X_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (58.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "saturn",
        display_name: "SATURN",
        extensions: &["cue", "chd", "ccd", "toc", "m3u"],
        default_core_file: "mednafen_saturn_libretro.dylib",
        core_env_var: "RETROBOX_SATURN_CORE",
        rom_env_var: "RETROBOX_SATURN_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (55.0, 62.0),
        needs_bios: true,
        touch: false,
        parked_unload: false,
        validator: valid_disc_rom,
    },
    PlatformProfile {
        id: "dreamcast",
        display_name: "DC",
        extensions: &["gdi", "cdi", "lst", "cue", "chd", "m3u"],
        default_core_file: "parallel_dc_libretro.dylib",
        core_env_var: "RETROBOX_DREAMCAST_CORE",
        rom_env_var: "RETROBOX_DREAMCAST_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (55.0, 62.0),
        needs_bios: true,
        touch: false,
        // Flycast（C++）卸载/重载时全局状态不一致，进程内换游戏会以异常
        // 穿透 abort 整个 App（2026-12-23 实测）。桌面端与 NDS 同走
        // --retrobox-core-worker 独立进程：一次装卡一个进程，退出即回收，
        // 换游戏等于全新进程，进程内卸载路径不再触达（parked 保持 false）。
        parked_unload: false,
        validator: valid_dreamcast_rom,
    },
    PlatformProfile {
        id: "n64",
        display_name: "N64",
        extensions: &["n64", "v64", "z64", "u1"],
        default_core_file: "mupen64plus_next_libretro.dylib",
        core_env_var: "RETROBOX_N64_CORE",
        rom_env_var: "RETROBOX_N64_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (55.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_n64_rom,
    },
    PlatformProfile {
        id: "gc",
        display_name: "GC",
        // Dolphin 支持 GC 与 Wii；这里只注册 GameCube。`.iso` 与 PSP 冲突，见 profile_for_path 的魔数消歧。
        extensions: &["iso", "gcm", "rvz", "ciso", "wia", "gcz", "wbfs", "tgc", "dol"],
        default_core_file: "dolphin_libretro.dylib",
        core_env_var: "RETROBOX_GC_CORE",
        rom_env_var: "RETROBOX_GC_ROM",
        fallback_sample_rate: 48000.0,
        expected_fps: (55.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_gamecube_rom,
    },
    PlatformProfile {
        id: "ps2",
        display_name: "PS2",
        // `.iso` 与 PSP/GC 共用：profile_for_path 按盘内 BOOT2 消歧；
        // `.chd` 无廉价魔数维持 PS1 默认归属，PS2 镜像请用 iso 或 cue+bin。
        // PCSX2 无 BIOS 由核心自行拒绝加载；不能置 needs_bios=true——
        // 现有 BIOS 巡检（bios7/bios9）是 melonDS 专用，会误拦 PS2。
        extensions: &["iso"],
        default_core_file: "pcsx2_libretro.dylib",
        core_env_var: "RETROBOX_PS2_CORE",
        rom_env_var: "RETROBOX_PS2_ROM",
        fallback_sample_rate: 48000.0,
        expected_fps: (25.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_ps2_rom,
    },
    PlatformProfile {
        id: "flash",
        display_name: "FLASH",
        extensions: &["swf"],
        default_core_file: "ruffle_libretro.dylib",
        core_env_var: "RETROBOX_FLASH_CORE",
        rom_env_var: "RETROBOX_FLASH_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (12.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_swf_rom,
    },
    PlatformProfile {
        id: "java",
        display_name: "JAVA",
        extensions: &["jar"],
        default_core_file: "freej2me_libretro.dylib",
        core_env_var: "RETROBOX_JAVA_CORE",
        rom_env_var: "RETROBOX_JAVA_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (25.0, 62.0),
        needs_bios: false,
        touch: false,
        parked_unload: false,
        validator: valid_jar_rom,
    },
];

/// 所有支持平台接受收集的 ROM 扩展名。
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "nes", "fds", "unf", "unif", "nds", "gb", "gbc", "gba", "smc", "sfc", "md", "gen", "pce",
    "zip", "7z", "cue", "img", "mdf", "ecm", "chd", "iso", "cso", "pbp", "elf", "3ds", "cci",
    "cxi",
    // v0.5.8 新平台：SMS/GG/2600/WS/NGP/PC-FX/CD/32X/Saturn/DC/N64
    "sms", "gg", "a26", "mvc", "ws", "wsc", "pc2", "ngp", "ngc", "ngpc", "npc", "32x", "gdi",
    "cdi", "lst", "ccd", "toc", "m3u", "n64", "v64", "z64", "u1",
    // v0.5.9 GameCube（Dolphin）：.iso 与 PSP 共用（见消歧）
    "gcm", "rvz", "ciso", "wia", "gcz", "wbfs", "tgc", "dol",
    // v0.5.44 PS2（.iso 与 PSP/GC 共用，按 BOOT2 消歧）/ Flash（SWF）/ J2ME（jar）
    "swf", "jar",
];

pub fn profile_for(platform: &str) -> Option<&'static PlatformProfile> {
    PROFILES.iter().find(|profile| profile.id == platform)
}

/// 按文件扩展名识别平台。`.bin` 等无可靠归属的扩展名返回 None。
pub fn profile_for_path(path: &Path) -> Option<&'static PlatformProfile> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())?;
    // GameCube 的 .iso 与 PSP 共用扩展名：按 GC 盘头魔数（0x1C）消歧，不命中回退 PSP 归属。
    if extension == "iso" {
        if let Some(id) = sniff_gamecube_iso(path) {
            if let Some(profile) = profile_for(id) {
                return Some(profile);
            }
        }
        // PS2 光盘镜像（PLAYSTATION PVD + SYSTEM.CNF BOOT2）→ ps2；
        // PS1 光盘镜像（PLAYSTATION 但无 BOOT2）不受支持：不兜底归 PSP——
        // 实测 PS1/PS2 镜像（生化危机3/4.iso）被误归 PSP 后传给 PPSSPP，
        // 核心拒绝加载并触发上游 SEGV（2026-12-23 用户实测）。
        if sniff_ps2_iso(path) {
            return profile_for("ps2");
        }
        if sniff_playstation_iso(path) {
            return None;
        }
    }
    // zip 归档默认归街机（zip/7z 扩展在 arcade 档案）；但整盘打包的 PS1
    // 镜像常被压成 zip（内含 .cue/.bin，实测 生化危机3.zip）。有 .cue/.chd
    // 等光盘描述文件即识别为 PS1，不进街机核心。
    if extension == "zip" {
        if sniff_zip_disc(path) {
            return profile_for("ps1");
        }
    }
    // 光盘扩展名（cue/chd/ccd/toc/m3u）被多个光盘平台共享：先按盘内系统魔数消歧。
    if shared_disc_extension(&extension) {
        if let Some(id) = sniff_disc_platform(path) {
            if let Some(profile) = profile_for(id) {
                return Some(profile);
            }
        }
        // 无法读取或识别盘内数据时沿用 PS1 的历史默认归属，
        // 避免 PROFILES 顺序把普通 cue/chd 误判成 PC-FX。
        return profile_for("ps1");
    }
    profile_for_extension(&extension)
}

pub fn profile_for_extension(extension: &str) -> Option<&'static PlatformProfile> {
    PROFILES
        .iter()
        .find(|profile| profile.extensions.contains(&extension))
}

/// 多个光盘平台共享的扩展名（ps1 也认领 cue/chd）。按内容消歧。
fn shared_disc_extension(extension: &str) -> bool {
    matches!(extension, "cue" | "chd" | "ccd" | "toc" | "m3u")
}

/// 从光盘数据轨道的头部魔数判断平台（读首 4 KiB）。
/// - `SEGADISCSYSTEM` → segacd
/// - `SEGA SEGASATURN` → saturn
/// - `SEGA SEGAKATANA` → dreamcast
/// - `PLAYSTATION` → ps1
fn sniff_disc_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.windows(14).any(|w| w == b"SEGADISCSYSTEM") {
        Some("segacd")
    } else if bytes.windows(15).any(|w| w == b"SEGA SEGASATURN") {
        Some("saturn")
    } else if bytes.windows(15).any(|w| w == b"SEGA SEGAKATANA") {
        Some("dreamcast")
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
        let n = match std::io::Read::read(&mut file, &mut chunk) {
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

/// zip 中央目录里是否含光盘描述文件（.cue/.chd/.ccd/.toc/.m3u）。
/// 只读 EOCD + 中央目录的文件名区（不读数据、不依赖压缩库）：整盘 PS1
/// 镜像 zip 的典型特征是 .cue + .bin 两个条目。
fn sniff_zip_disc(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    if len < 22 {
        return false;
    }
    // EOCD 固定 22 字节 + 最多 65535 注释；从文件尾向前找 0x06054b50。
    let tail_len = (len.min(65536 + 22)) as usize;
    let mut tail = vec![0u8; tail_len];
    if file.seek(SeekFrom::Start(len - tail_len as u64)).is_err() {
        return false;
    }
    if file.read_exact(&mut tail).is_err() {
        return false;
    }
    let mut eocd = None;
    for i in (0..tail.len().saturating_sub(3)).rev() {
        if tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd = Some(i);
            break;
        }
    }
    let Some(i) = eocd else {
        return false;
    };
    let cd_size = u32::from_le_bytes([tail[i + 12], tail[i + 13], tail[i + 14], tail[i + 15]]) as usize;
    let cd_offset = u32::from_le_bytes([tail[i + 16], tail[i + 17], tail[i + 18], tail[i + 19]]) as u64;
    let total = u16::from_le_bytes([tail[i + 10], tail[i + 11]]);
    if cd_size == 0 || total == 0 {
        return false;
    }
    // 中央目录通常紧跟 EOCD 之前；直接读它（限制 4MB 防病态归档）。
    let read_len = cd_size.min(4 * 1024 * 1024);
    let mut cd = vec![0u8; read_len];
    if file.seek(SeekFrom::Start(cd_offset)).is_err() {
        return false;
    }
    if file.read_exact(&mut cd).is_err() {
        return false;
    }
    let mut pos = 0usize;
    let mut seen = 0u16;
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
        let name = String::from_utf8_lossy(&cd[pos + 46..name_end]).to_ascii_lowercase();
        if [".cue", ".chd", ".ccd", ".toc", ".m3u"].iter().any(|ext| name.ends_with(ext)) {
            return true;
        }
        pos = name_end + extra_len + comment_len;
        seen += 1;
    }
    false
}

fn sniff_disc_platform(path: &Path) -> Option<&'static str> {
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
            let file = parse_cue_first_file(&text)?;
            let child = dir.join(file);
            let mut buf = [0u8; 4096];
            let n = std::fs::File::open(&child).ok()?.read(&mut buf).ok()?;
            if let Some(id) = sniff_disc_magic(&buf[..n]) {
                return Some(id);
            }
            // PCE-CD SuperCD 镜像无 ISO9660 PVD（首轨为音频，系统卡数据在盘
            // 前部），特征为 "PC Engine CD-ROM SYSTEM" 字符串（实测 Ys IV，
            // 2026-12-23）。此前此类 cue 兜底归 PS1，PCSX 拒绝加载。
            if cue_first_track_is_audio(&text)
                && file_contains(&child, b"PC Engine CD-ROM SYSTEM", 16 * 1024 * 1024)
            {
                return Some("pce");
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

/// 读 .iso 盘头 0x20 字节：0x1C 处的 GameCube 魔数（大端 0xC2339F3D）命中 → "gc"。
fn sniff_gamecube_iso(path: &Path) -> Option<&'static str> {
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
fn sniff_ps2_iso(path: &Path) -> bool {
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

/// 从 cue/toc 文本里取第一个 `FILE "..."` 的文件名。
fn parse_cue_first_file(text: &str) -> Option<String> {
    for line in text.lines() {
        let t = line.trim_start();
        if t.len() > 5 && t[..4].eq_ignore_ascii_case("FILE") {
            let rest = t[4..].trim_start();
            if let Some(stripped) = rest.strip_prefix('"') {
                if let Some(end) = stripped.find('"') {
                    return Some(stripped[..end].to_owned());
                }
            }
        }
    }
    None
}

/// 平台展示名；未知平台回退为大写原文。
pub fn display_for(platform: &str) -> String {
    profile_for(platform)
        .map(|profile| profile.display_name.to_owned())
        .unwrap_or_else(|| platform.to_ascii_uppercase())
}

/// 核心动态库解析顺序：环境变量 → 打包 App 的 Resources/ → 调用方给定的
/// 开发目录。原为 prototype 的 `resolve_core_path`（CARGO_MANIFEST_DIR 锚定
/// prototype/macos）；拆分后由各调用方传入自己的开发目录锚点，纯路径逻辑
/// 下沉领域层（ARC-003 阶段拆分，行为逐行保留）。
pub fn resolve_core_path_in(
    profile: &PlatformProfile,
    dev_core_dir: &Path,
) -> Option<PathBuf> {
    if let Ok(path) = std::env::var(profile.core_env_var) {
        return Some(PathBuf::from(path));
    }
    if let Ok(executable) = std::env::current_exe() {
        let resources = executable
            .parent()?
            .parent()?
            .join("Resources")
            .join(profile.default_core_file);
        if resources.exists() {
            return Some(resources);
        }
    }
    let dev = dev_core_dir.join(profile.default_core_file);
    dev.exists().then_some(dev)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_cover_all_s_tier_platforms() {
        for id in [
            "nes",
            "nds",
            "gb",
            "gba",
            "snes",
            "megadrive",
            "pce",
            "arcade",
            "ps1",
            "psp",
            "3ds",
            "sms",
            "gg",
            "atari2600",
            "wonderswan",
            "ngp",
            "pcfx",
            "segacd",
            "32x",
            "saturn",
            "dreamcast",
            "n64",
            "gc",
            // v0.5.44：PS2 / Flash / J2ME
            "ps2",
            "flash",
            "java",
        ] {
            assert!(profile_for(id).is_some(), "missing profile: {id}");
        }
        assert_eq!(PROFILES.len(), 26);
    }

    #[test]
    fn new_platform_extensions_are_unique_and_default_cores_exist_in_dev() {
        for (name, id) in [
            ("x.sms", "sms"),
            ("x.gg", "gg"),
            ("x.a26", "atari2600"),
            ("x.ws", "wonderswan"),
            ("x.wsc", "wonderswan"),
            ("x.ngp", "ngp"),
            ("x.ngc", "ngp"),
            ("x.32x", "32x"),
            ("x.gdi", "dreamcast"),
            ("x.cdi", "dreamcast"),
            ("x.n64", "n64"),
            ("x.z64", "n64"),
            ("x.v64", "n64"),
        ] {
            let profile = profile_for_path(Path::new(name)).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(profile.id, id, "{name}");
        }
        // 扩展名 API 保持 PS1 作为共享光盘扩展名的默认归属
        assert_eq!(profile_for_extension("cue").unwrap().id, "ps1");
        let fallback = std::env::temp_dir().join(format!("retrobox-disc-fallback-{}.cue", std::process::id()));
        std::fs::write(&fallback, "FILE \"Missing.BIN\" BINARY\n").unwrap();
        assert_eq!(profile_for_path(&fallback).unwrap().id, "ps1");
        std::fs::remove_file(fallback).ok();
    }

    #[test]
    fn gamecube_extensions_and_iso_disambiguation() {
        for (name, id) in [
            ("x.gcm", "gc"),
            ("x.rvz", "gc"),
            ("x.ciso", "gc"),
            ("x.wia", "gc"),
            ("x.gcz", "gc"),
            ("x.wbfs", "gc"),
            ("x.tgc", "gc"),
        ] {
            let profile = profile_for_path(Path::new(name)).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(profile.id, id, "{name}");
        }
        // .iso 归属：GameCube 魔数命中→gc；否则维持 PSP 归属。
        let dir = std::env::temp_dir().join(format!("retrobox-gc-iso-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gc = dir.join("gc.iso");
        let mut header = vec![0u8; 0x20];
        header[0x1C..0x20].copy_from_slice(&[0xC2, 0x33, 0x9F, 0x3D]);
        header.resize(8192, 0);
        std::fs::write(&gc, &header).unwrap();
        assert_eq!(profile_for_path(&gc).unwrap().id, "gc");
        let psp = dir.join("psp.iso");
        let mut other = vec![0u8; 8192];
        other[..4].copy_from_slice(&[0x00, 0xFF, 0xFF, 0x01]);
        std::fs::write(&psp, &other).unwrap();
        assert_eq!(profile_for_path(&psp).unwrap().id, "psp");
        std::fs::remove_dir_all(&dir).ok();
        assert!(valid_gamecube_rom(&header));
        assert!(!valid_gamecube_rom(b"tiny"));
    }

    /// 构造最小 PS2/PS1 形态 ISO：PVD（0x8000）+ 根目录记录（LBA 18）→
    /// 根目录扇区含 `SYSTEM.CNF;1` 记录 → SYSTEM.CNF 数据扇区（LBA 由
    /// `cnf_lba` 控制）。真实重排镜像（实测生化危机4.iso）的 SYSTEM.CNF
    /// 数据在数百万 LBA 的盘尾，远超 1 MiB 校验头——测试用大 LBA 模拟。
    fn make_iso_with_system_cnf(boot_line: &[u8], cnf_lba: u32) -> Vec<u8> {
        const SECTOR: usize = 2048;
        let mut iso = vec![0u8; 31 * SECTOR.max(1) * (cnf_lba as usize + 2).max(31)];
        let pvd = 16 * SECTOR; // 0x8000
        // 真实 PVD 布局：类型(1) + "CD001"(5) + 版本(1) + 保留(1) + system_id
        iso[pvd] = 1;
        iso[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
        iso[pvd + 8..pvd + 19].copy_from_slice(b"PLAYSTATION");
        // PVD 里的根目录记录：LBA 18，size 2048
        let rec = pvd + 156;
        iso[rec] = 34;
        iso[rec + 2..rec + 6].copy_from_slice(&18u32.to_le_bytes());
        iso[rec + 10..rec + 14].copy_from_slice(&2048u32.to_le_bytes());
        // 根目录扇区：一条 SYSTEM.CNF;1 文件记录
        let root = 18 * SECTOR;
        let name = b"SYSTEM.CNF;1";
        iso[root] = (33 + name.len()) as u8;
        iso[root + 2..root + 6].copy_from_slice(&cnf_lba.to_le_bytes());
        iso[root + 10..root + 14].copy_from_slice(&(boot_line.len() as u32).to_le_bytes());
        iso[root + 32] = name.len() as u8;
        iso[root + 33..root + 33 + name.len()].copy_from_slice(name);
        // SYSTEM.CNF 数据
        let cnf = cnf_lba as usize * SECTOR;
        iso[cnf..cnf + boot_line.len()].copy_from_slice(boot_line);
        iso
    }

    #[test]
    fn playstation_iso_sniffs_ps2_and_still_rejects_ps1() {
        // PS2 镜像（PVD "PLAYSTATION…" + SYSTEM.CNF BOOT2）：归 ps2，
        // 不再兜底归 PSP——历史上误归 PSP 后传给 PPSSPP 触发上游 SEGV
        let dir = std::env::temp_dir().join(format!("retrobox-ps2-sniff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let boot2 = b"BOOT2 = cdrom0:\\SLPM_662.13;1\r\nVER = 1.02\r\nVMODE = NTSC\r\n";
        let boot1 = b"BOOT = cdrom:\\SCUS_941.63;1\r\nTMLD = 20001020\r\n";

        // 常规布局：SYSTEM.CNF 在盘前（LBA 30，1 MiB 校验头内）
        let ps2_path = dir.join("ps2game.iso");
        std::fs::write(&ps2_path, make_iso_with_system_cnf(boot2, 30)).unwrap();
        assert_eq!(
            profile_for_path(&ps2_path).map(|p| p.id),
            Some("ps2"),
            "常规布局 PS2 镜像应识别为 ps2"
        );

        // 重排布局（实测生化危机4.iso，SLPM_662.13）：SYSTEM.CNF 数据在
        // LBA 6000（≈12 MiB，远超 1 MiB 校验头，头部无 BOOT2 字符串），
        // 精确目录解析必须仍命中——此前头部窗口版在这里漏判
        let far_path = dir.join("ps2far.iso");
        std::fs::write(&far_path, make_iso_with_system_cnf(boot2, 6000)).unwrap();
        assert_eq!(
            profile_for_path(&far_path).map(|p| p.id),
            Some("ps2"),
            "SYSTEM.CNF 在盘尾的重排布局应识别为 ps2"
        );
        // 校验器对重排布局也放行（根目录扇区在头部内，可解析出记录名）
        assert!(valid_ps2_rom(&make_iso_with_system_cnf(boot2, 6000)[..1024 * 1024]));

        // PS1 镜像（PLAYSTATION PVD，SYSTEM.CNF 是 BOOT 无 BOOT2）：仍不支持，
        // 不得兜底归 PSP（PS1 光盘请转 cue/chd，见 ps1 档案注释）
        let ps1_path = dir.join("ps1game.iso");
        std::fs::write(&ps1_path, make_iso_with_system_cnf(boot1, 30)).unwrap();
        assert!(
            profile_for_path(&ps1_path).is_none(),
            "PS1 镜像仍不应识别为任何平台"
        );

        // PSP 镜像（system_id "PSP GAME"）：保持 PSP 归属
        let mut psp = vec![0u8; 0x8030];
        psp[0x8000] = 1;
        psp[0x8001..0x8006].copy_from_slice(b"CD001");
        psp[0x8008..0x8010].copy_from_slice(b"PSP GAME");
        let psp_path = dir.join("pspgame.iso");
        std::fs::write(&psp_path, &psp).unwrap();
        assert_eq!(profile_for_path(&psp_path).map(|p| p.id), Some("psp"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ps2_cue_bin_sniffed_by_boot2_marker() {
        // PS2 cue+bin：PVD/BOOT2 都在 4 KiB 之外，cue 嗅探需读盘前部
        let dir = std::env::temp_dir().join(format!("retrobox-ps2-cue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut bin = vec![0u8; 0x10000];
        // ISO9660 PVD（0x8000）+ SYSTEM.CNF 的 BOOT2 行，都在头部 4 KiB 之外
        bin[0x8000] = 1;
        bin[0x8001..0x8006].copy_from_slice(b"CD001");
        bin[0x8008..0x8013].copy_from_slice(b"PLAYSTATION");
        let boot = b"BOOT2 = cdrom0:\\X.ILB;1\n";
        bin[0x8100..0x8100 + boot.len()].copy_from_slice(boot);
        let bin_path = dir.join("track01.bin");
        std::fs::write(&bin_path, &bin).unwrap();
        let cue = dir.join("game.cue");
        std::fs::write(
            &cue,
            "FILE \"track01.bin\" BINARY\n  TRACK 01 MODE1/2352\n  INDEX 01 00:00:00\n",
        )
        .unwrap();
        assert_eq!(sniff_disc_platform(&cue), Some("ps2"));
        // 校验器对整读 bin 同样接受（cue 平台识别与 build_entry 校验一致）
        assert!(valid_ps2_rom(&bin));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ps2_flash_jar_validators_gate_junk() {
        // PS2：PVD + 头部特征（BOOT2/cdrom0:\）任一通过；
        // 只有 PVD 无任何特征与归档拒绝（入口归属嗅探已在 profile_for_path 先行）
        let mut ps2 = vec![0u8; 0x8030];
        ps2[0x8000] = 1;
        ps2[0x8001..0x8006].copy_from_slice(b"CD001");
        ps2[0x8008..0x8013].copy_from_slice(b"PLAYSTATION");
        assert!(!valid_ps2_rom(&ps2), "无 BOOT2 不是 PS2");
        ps2.extend_from_slice(b"BOOT2 = cdrom0:\\SLES_001.11;1\n");
        assert!(valid_ps2_rom(&ps2));
        ps2[..4].copy_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
        assert!(!valid_ps2_rom(&ps2), "改名 zip 拒绝");

        // Flash：FWS/CWS/ZWS 魔数 + 版本号；垃圾与短文件拒绝
        let mut fws = b"FWS".to_vec();
        fws.push(6);
        fws.resize(64, 0);
        assert!(valid_swf_rom(&fws));
        fws[0] = b'C';
        assert!(valid_swf_rom(&fws));
        fws[0] = b'Z';
        assert!(valid_swf_rom(&fws));
        fws[0] = b'X';
        assert!(!valid_swf_rom(&fws));
        assert!(!valid_swf_rom(b"CWS"));
        assert!(!valid_swf_rom(b"GWS\x06tail"));

        // J2ME：zip 容器（jar），小文件拒绝
        let mut jar = vec![0x50, 0x4B, 0x03, 0x04];
        jar.resize(8192, 0);
        assert!(valid_jar_rom(&jar));
        assert!(!valid_jar_rom(&jar[..4096 - 1]));
        let mut tiny = jar.clone();
        tiny.truncate(2048);
        assert!(!valid_jar_rom(&tiny));
    }

    #[test]
    fn pce_validator_accepts_hucard_and_pce_cd_cue() {
        // HuCard ROM：≥4KB 弱校验通过
        assert!(valid_pce_rom(&vec![0u8; 4096]));
        // PCE-CD 的 cue 只有 1-2KB（实测 Ys IV 1365 字节）：必须接受
        let cue = b"FILE \"game.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n";
        assert!(valid_pce_rom(cue));
        // 小垃圾仍拒绝
        assert!(!valid_pce_rom(b"tiny"));
        // 归档仍拒绝
        assert!(!valid_pce_rom(b"PK\x03\x04xxxxxxxx"));
    }

    #[test]
    fn ps1_zip_archive_is_classified_as_ps1() {
        // 用最小 zip 结构（local header + central directory + EOCD）验证
        // 中央目录文件名嗅探：含 .cue → PS1；普通 arcade zip 仍归 arcade。
        fn make_zip(name: &str) -> Vec<u8> {
            let nb = name.as_bytes();
            let mut local = vec![0x50, 0x4b, 0x03, 0x04];
            local.extend_from_slice(&20u16.to_le_bytes());
            local.extend_from_slice(&0u16.to_le_bytes());
            local.extend_from_slice(&0u16.to_le_bytes());
            local.extend_from_slice(&0u16.to_le_bytes());
            local.extend_from_slice(&0u16.to_le_bytes());
            local.extend_from_slice(&0u32.to_le_bytes());
            local.extend_from_slice(&0u32.to_le_bytes());
            local.extend_from_slice(&0u32.to_le_bytes());
            local.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            local.extend_from_slice(&0u16.to_le_bytes());
            local.extend_from_slice(nb);
            let cd_offset = local.len() as u32;
            let mut cd = vec![0x50, 0x4b, 0x01, 0x02];
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(nb);
            let mut eocd = vec![0x50, 0x4b, 0x05, 0x06];
            eocd.extend_from_slice(&0u16.to_le_bytes());
            eocd.extend_from_slice(&0u16.to_le_bytes());
            eocd.extend_from_slice(&1u16.to_le_bytes());
            eocd.extend_from_slice(&1u16.to_le_bytes());
            eocd.extend_from_slice(&(cd.len() as u32).to_le_bytes());
            eocd.extend_from_slice(&cd_offset.to_le_bytes());
            eocd.extend_from_slice(&0u16.to_le_bytes());
            let mut out = local;
            out.extend_from_slice(&cd);
            out.extend_from_slice(&eocd);
            out
        }
        let dir = std::env::temp_dir().join(format!("retrobox-zip-sniff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ps1_zip = dir.join("re3.zip");
        std::fs::write(&ps1_zip, make_zip("Biohazard 3.cue")).unwrap();
        assert_eq!(profile_for_path(&ps1_zip).map(|p| p.id), Some("ps1"));
        let arcade_zip = dir.join("mslug.zip");
        std::fs::write(&arcade_zip, make_zip("201-p1.bin")).unwrap();
        assert_eq!(profile_for_path(&arcade_zip).map(|p| p.id), Some("arcade"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn pce_cd_supercd_cue_identified_as_pce() {
        let dir = std::env::temp_dir().join(format!("retrobox-pce-sniff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // bin：首部音频区（无 magic）+ 16MB 内含 PCE 系统卡特征
        let mut bin = vec![0u8; 0x1000];
        let marker_off = 0x80e080usize.min(16 * 1024 * 1024 - 64);
        let mut bin2 = vec![0u8; marker_off + 64];
        bin2[..bin.len()].copy_from_slice(&bin);
        let marker = b"PC Engine CD-ROM SYSTEM";
        bin2[marker_off..marker_off + marker.len()].copy_from_slice(marker);
        let bin_path = dir.join("ys4.bin");
        std::fs::write(&bin_path, &bin2).unwrap();
        let cue = concat!(
            r#"FILE "ys4.bin" WAVE"#,
            "\n",
            r#"  TRACK 01 AUDIO"#,
            "\n",
            r#"    INDEX 01 00:02:00"#,
            "\n",
            r#"  TRACK 02 MODE1/2352"#,
            "\n",
            r#"    INDEX 01 00:49:65"#,
            "\n"
        );
        let cue_path = dir.join("ys4.cue");
        std::fs::write(&cue_path, cue).unwrap();
        assert_eq!(
            sniff_disc_platform(&cue_path),
            Some("pce"),
            "PCE-CD SuperCD 镜像应识别为 pce"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn shared_disc_extensions_sniff_platform_from_track_magic() {
        let dir = std::env::temp_dir().join(format!("retrobox-disc-sniff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (magic, expected) in [
            (&b"SEGADISCSYSTEM"[..], "segacd"),
            (&b"SEGA SEGASATURN"[..], "saturn"),
            (&b"SEGA SEGAKATANA"[..], "dreamcast"),
            (&b"PLAYSTATION"[..], "ps1"),
        ] {
            let bin = dir.join("track01.bin");
            let mut buf = vec![0u8; 4096];
            buf[..magic.len()].copy_from_slice(magic);
            std::fs::write(&bin, &buf).unwrap();
            let cue = dir.join("game.cue");
            std::fs::write(&cue, "FILE \"track01.bin\" BINARY\n  TRACK 01 MODE1/2352\n  INDEX 01 00:00:00\n").unwrap();
            let profile = profile_for_path(&cue).unwrap();
            assert_eq!(profile.id, expected, "sniff {:?}", String::from_utf8_lossy(magic));
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ccd_sniff_preserves_case_sensitive_track_filename() {
        let dir = std::env::temp_dir().join(format!("retrobox-ccd-sniff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = dir.join("Track01.BIN");
        let mut buf = vec![0u8; 4096];
        buf[..15].copy_from_slice(b"SEGA SEGASATURN");
        std::fs::write(&img, buf).unwrap();
        let ccd = dir.join("game.ccd");
        std::fs::write(&ccd, "FILE=Track01.BIN\n").unwrap();
        assert_eq!(profile_for_path(&ccd).unwrap().id, "saturn");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn n64_validator_accepts_magic_and_rejects_tiny_junk() {
        assert!(valid_n64_rom(&[0x80, 0x37, 0x12, 0x40, 0, 0, 0, 0]));
        assert!(valid_n64_rom(&[0x37, 0x80, 0x40, 0x12, 0, 0, 0, 0]));
        assert!(valid_n64_rom(&[0x40, 0x12, 0x37, 0x80, 0, 0, 0, 0]));
        assert!(!valid_n64_rom(b"tiny"));
        assert!(!valid_n64_rom(&vec![0u8; 4096][..]));
    }

    #[test]
    fn extension_detection_matches_profiles() {
        for (name, expected) in [
            ("游戏.nes", "nes"),
            ("游戏.GBC", "gb"),
            ("游戏.gba", "gba"),
            ("游戏.sfc", "snes"),
            ("游戏.smc", "snes"),
            ("游戏.gen", "megadrive"),
            ("游戏.pce", "pce"),
            ("19xx.7z", "arcade"),
            ("mslug.zip", "arcade"),
            ("游戏.cue", "ps1"),
            ("游戏.chd", "ps1"),
            ("游戏.iso", "psp"),
            ("游戏.cso", "psp"),
            ("游戏.pbp", "psp"),
            ("游戏.cci", "3ds"),
            ("游戏.swf", "flash"),
            ("游戏.jar", "java"),
            ("游戏.SWF", "flash"),
        ] {
            let profile = profile_for_path(Path::new(name)).expect(name);
            assert_eq!(profile.id, expected, "{name}");
        }
        // .bin 无可靠归属，不识别为任何平台；zip/7z 归属街机（见上）
        assert!(profile_for_path(Path::new("游戏.bin")).is_none());
        assert!(profile_for_path(Path::new("backup.rar")).is_none());
    }

    #[test]
    fn ps1_and_psp_validators_accept_images_reject_junk() {
        let cue = b"FILE \"game.bin\" BINARY\n  TRACK 01 MODE2/2352\n  INDEX 01 00:00:00\n";
        assert!(valid_psx_rom(cue));
        let mut chd = b"MComprHDv5".to_vec();
        chd.resize(4096, 0);
        assert!(valid_psx_rom(&chd));
        let mut iso = vec![0u8; 4096];
        iso[..11].copy_from_slice(b"PLAYSTATION");
        assert!(valid_psx_rom(&iso));
        assert!(!valid_psx_rom(&{
            let mut zip = vec![0x50, 0x4B, 0x03, 0x04];
            zip.resize(4096, 0);
            zip
        }));
        let mut cso = b"CISO".to_vec();
        cso.resize(4096, 0);
        assert!(valid_psp_rom(&cso));
        let mut pbp = b"\0PBP".to_vec();
        pbp.resize(4096, 0);
        assert!(valid_psp_rom(&pbp));
        assert!(!valid_psp_rom(b"tiny"));
    }

    #[test]
    fn nes_and_gb_validators_reject_garbage() {
        let mut rom = b"NES\x1a".to_vec();
        rom.resize(16 + 16 * 1024, 0);
        assert!(valid_nes_rom(&rom));
        assert!(!valid_nes_rom(b"bad"));

        let mut gb = vec![0u8; 0x150];
        gb[0x104..0x134].copy_from_slice(&GB_LOGO);
        assert!(valid_gb_rom(&gb));
        gb[0x104] = 0x00;
        assert!(!valid_gb_rom(&gb));
        assert!(!valid_gb_rom(vec![0u8; 16].as_slice()));

        assert!(!valid_weak_rom(&vec![0u8; 4096 - 1]));
        assert!(valid_weak_rom(&vec![0u8; 4096]));
        // 改名 zip 不再通过家用机弱校验
        let mut renamed_zip = b"PK\x03\x04".to_vec();
        renamed_zip.resize(8192, 0);
        assert!(!valid_weak_rom(&renamed_zip));

        // 街机归档：zip 与 7z 魔数有效，其余拒绝
        let mut zip = vec![0x50u8, 0x4B, 0x03, 0x04];
        zip.resize(4096, 0);
        assert!(valid_archive_rom(&zip));
        let mut sevenzip = vec![0x37u8, 0x7A, 0xBC, 0xAF, 0x27, 0x1C];
        sevenzip.resize(4096, 0);
        assert!(valid_archive_rom(&sevenzip));
        let mut not_archive = b"GIF89a".to_vec();
        not_archive.resize(4096, 0);
        assert!(!valid_archive_rom(&not_archive));
        assert!(!valid_archive_rom(&zip[..4096 - 1]));
    }
}
