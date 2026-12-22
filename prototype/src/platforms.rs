#![allow(dead_code)]

//! 平台档案表：游戏库扫描、平台识别、核心路径解析和运行时能力的单一事实来源。
//! 新增 S 级平台时只需扩充 `PROFILES`，扫描、启动和核心加载自动跟随。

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

/// PSP：CSO 有 CISO 魔数，PBP 有 `\0PBP` 魔数，ISO 弱校验交给核心拒绝。
fn valid_psp_rom(rom: &[u8]) -> bool {
    if looks_like_archive(rom) {
        return false;
    }
    rom.starts_with(b"CISO") || rom.starts_with(b"\0PBP") || rom.len() >= 4096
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
        validator: valid_weak_rom,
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
];

/// 所有支持平台接受收集的 ROM 扩展名。
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "nes", "fds", "unf", "unif", "nds", "gb", "gbc", "gba", "smc", "sfc", "md", "gen", "pce",
    "zip", "7z", "cue", "img", "mdf", "ecm", "chd", "iso", "cso", "pbp", "elf", "3ds", "cci",
    "cxi",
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
    profile_for_extension(&extension)
}

pub fn profile_for_extension(extension: &str) -> Option<&'static PlatformProfile> {
    PROFILES
        .iter()
        .find(|profile| profile.extensions.contains(&extension))
}

/// 平台展示名；未知平台回退为大写原文。
pub fn display_for(platform: &str) -> String {
    profile_for(platform)
        .map(|profile| profile.display_name.to_owned())
        .unwrap_or_else(|| platform.to_ascii_uppercase())
}

/// 核心动态库解析顺序：环境变量 → 打包 App 的 Resources/ → 开发仓的 prototype/macos/。
pub fn resolve_core_path(profile: &PlatformProfile) -> Option<PathBuf> {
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
    let dev = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("macos")
        .join(profile.default_core_file);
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
        ] {
            assert!(profile_for(id).is_some(), "missing profile: {id}");
        }
        assert_eq!(PROFILES.len(), 11);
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

    #[test]
    fn core_resolution_prefers_env_over_bundled() {
        let profile = profile_for("gb").unwrap();
        // 环境变量优先，即使路径不存在也直接返回（交给加载器报错）
        std::env::set_var(profile.core_env_var, "/tmp/override-core.dylib");
        assert_eq!(
            resolve_core_path(profile).unwrap(),
            PathBuf::from("/tmp/override-core.dylib")
        );
        std::env::remove_var(profile.core_env_var);
        // 开发仓回退：prototype/macos/ 下存在捆绑核心时可用
        let dev = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("macos")
            .join(profile.default_core_file);
        if dev.exists() {
            assert_eq!(resolve_core_path(profile).unwrap(), dev);
        }
    }
}
