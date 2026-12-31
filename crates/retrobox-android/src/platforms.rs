//! Declarative registry of supported Android ARM64 cores and console profiles.

use retrobox_domain::platform::{profile_for, PlatformProfile, LAZY_ROM_LIMIT};

/// Touch control layout tier required by an Android core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub enum PadLayout {
    /// Classic D-pad + B/A + Select/Start (NES, GB/GBC, SMS, GG, Atari 2600, NGP).
    Classic = 0,
    /// Handheld with dedicated L/R shoulder triggers (GBA).
    Shoulders = 1,
    /// 4-face-button + L/R triggers (SNES, Mega Drive 6-button, PCE, WonderSwan, Arcade, NDS).
    Extended = 2,
    /// 3D handheld with L/R, virtual Left Analog / D-Pad toggle, and 4 face buttons (PSP).
    Handheld3D = 3,
    /// N64 console with L/Z/R, virtual Analog Stick / D-Pad toggle, C-Pad, B/A, and Start.
    ConsoleN64 = 4,
    /// PS1 console with L1/L2/R2/R1, virtual Left Analog / D-Pad toggle, PlayStation diamond, Select/Start.
    ConsolePS1 = 5,
    /// GameCube & 3DS console/handheld with L/ZL(Z)/ZR/R, Analog Stick / D-Pad toggle, Nintendo ABXY diamond.
    ConsoleNintendo3D = 6,
    /// Wii U / Switch Pro controller with asymmetric Left Stick + D-Pad, Nintendo X/Y/A/B + Right Stick, L/ZL/ZR/R, and L3/−/+/R3.
    SwitchPro = 7,
}

#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub struct MobilePlatform {
    pub id: &'static str,
    pub badge: &'static str,
    pub core_name: &'static str,
    pub core_lib: &'static str,
    pub default_ext: &'static str,
    pub extensions: &'static [&'static str],
    pub search_terms: &'static str,
    pub pad_layout: PadLayout,
}

pub const PLATFORMS: &[MobilePlatform] = &[
    MobilePlatform {
        id: "nes",
        badge: "NES",
        core_name: "FCEUmm",
        core_lib: "libfceumm_libretro.so",
        default_ext: "nes",
        extensions: &["nes", "fds", "unf", "unif"],
        search_terms: "nes famicom fc fds",
        pad_layout: PadLayout::Classic,
    },
    MobilePlatform {
        id: "gb",
        badge: "GB",
        core_name: "Gambatte",
        core_lib: "libgambatte_libretro.so",
        default_ext: "gb",
        extensions: &["gb", "gbc"],
        search_terms: "gb gbc gameboy game boy color",
        pad_layout: PadLayout::Classic,
    },
    MobilePlatform {
        id: "gba",
        badge: "GBA",
        core_name: "mGBA",
        core_lib: "libmgba_libretro.so",
        default_ext: "gba",
        extensions: &["gba"],
        search_terms: "gba gameboy advance",
        pad_layout: PadLayout::Shoulders,
    },
    MobilePlatform {
        id: "snes",
        badge: "SNES",
        core_name: "Snes9x",
        core_lib: "libsnes9x_libretro.so",
        default_ext: "sfc",
        extensions: &["smc", "sfc"],
        search_terms: "snes sfc smc super nintendo famicom",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "megadrive",
        badge: "MD",
        core_name: "Genesis Plus GX",
        core_lib: "libgenesis_plus_gx_libretro.so",
        default_ext: "md",
        extensions: &["md", "gen"],
        search_terms: "md megadrive genesis sega 16bit",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "segacd",
        badge: "CD",
        core_name: "Genesis Plus GX",
        core_lib: "libgenesis_plus_gx_libretro.so",
        default_ext: "chd",
        extensions: &["cue", "ccd", "toc", "m3u", "chd"],
        search_terms: "segacd mega cd sega mcd",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "32x",
        badge: "32X",
        core_name: "PicoDrive",
        core_lib: "libpicodrive_libretro.so",
        default_ext: "32x",
        extensions: &["32x"],
        search_terms: "32x sega32x super32x picodrive",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "saturn",
        badge: "SATURN",
        core_name: "Beetle Saturn",
        core_lib: "libmednafen_saturn_libretro.so",
        default_ext: "chd",
        extensions: &["cue", "ccd", "toc", "m3u", "chd"],
        search_terms: "saturn sega ss",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "pcfx",
        badge: "PC-FX",
        core_name: "Beetle PC-FX",
        core_lib: "libmednafen_pcfx_libretro.so",
        default_ext: "chd",
        extensions: &["cue", "ccd", "toc", "m3u", "chd"],
        search_terms: "pcfx pc-fx nec",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "sms",
        badge: "SMS",
        core_name: "Genesis Plus GX",
        core_lib: "libgenesis_plus_gx_libretro.so",
        default_ext: "sms",
        extensions: &["sms"],
        search_terms: "sms master system sega mark iii",
        pad_layout: PadLayout::Classic,
    },
    MobilePlatform {
        id: "gg",
        badge: "GG",
        core_name: "Genesis Plus GX",
        core_lib: "libgenesis_plus_gx_libretro.so",
        default_ext: "gg",
        extensions: &["gg"],
        search_terms: "gg game gear sega handheld",
        pad_layout: PadLayout::Classic,
    },
    MobilePlatform {
        id: "pce",
        badge: "PCE",
        core_name: "Beetle PCE",
        core_lib: "libmednafen_pce_libretro.so",
        default_ext: "pce",
        extensions: &["pce"],
        search_terms: "pce pc engine turbografx tg16",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "atari2600",
        badge: "2600",
        core_name: "Stella 2014",
        core_lib: "libstella2014_libretro.so",
        default_ext: "a26",
        extensions: &["a26", "mvc"],
        search_terms: "2600 atari atari2600 vcs",
        pad_layout: PadLayout::Classic,
    },
    MobilePlatform {
        id: "wonderswan",
        badge: "WS",
        core_name: "Beetle Swan",
        core_lib: "libmednafen_wswan_libretro.so",
        default_ext: "ws",
        extensions: &["ws", "wsc", "pc2"],
        search_terms: "ws wsc wonderswan bandai",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "ngp",
        badge: "NGP",
        core_name: "Beetle NGP",
        core_lib: "libmednafen_ngp_libretro.so",
        default_ext: "ngp",
        extensions: &["ngp", "ngc", "ngpc", "npc"],
        search_terms: "ngp ngpc neo geo pocket snk",
        pad_layout: PadLayout::Classic,
    },
    MobilePlatform {
        id: "arcade",
        badge: "ARCADE",
        core_name: "FBNeo",
        core_lib: "libfbneo_libretro.so",
        default_ext: "zip",
        extensions: &["zip", "7z"],
        search_terms: "arcade fbneo fba cps neogeo mame",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "n64",
        badge: "N64",
        core_name: "Mupen64Plus-Next",
        core_lib: "libmupen64plus_next_libretro.so",
        default_ext: "z64",
        extensions: &["n64", "v64", "z64", "u1"],
        search_terms: "n64 nintendo 64 mupen64",
        pad_layout: PadLayout::ConsoleN64,
    },
    MobilePlatform {
        id: "ps1",
        badge: "PS1",
        core_name: "PCSX ReARMed",
        core_lib: "libpcsx_rearmed_libretro.so",
        default_ext: "chd",
        extensions: &["cue", "img", "mdf", "ecm", "chd"],
        search_terms: "ps1 psx playstation pcsx",
        pad_layout: PadLayout::ConsolePS1,
    },
    MobilePlatform {
        id: "psp",
        badge: "PSP",
        core_name: "PPSSPP",
        core_lib: "libppsspp_libretro.so",
        default_ext: "iso",
        extensions: &["iso", "cso", "pbp", "elf"],
        search_terms: "psp playstation portable ppsspp",
        pad_layout: PadLayout::Handheld3D,
    },
    MobilePlatform {
        id: "nds",
        badge: "NDS",
        core_name: "melonDS",
        core_lib: "libmelonds_libretro.so",
        default_ext: "nds",
        extensions: &["nds"],
        search_terms: "nds ds nintendo dual screen melonds",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "dreamcast",
        badge: "DC",
        core_name: "Flycast",
        core_lib: "libflycast_libretro.so",
        default_ext: "chd",
        extensions: &["gdi", "cdi", "lst", "cue", "chd", "m3u"],
        search_terms: "dc dreamcast sega flycast",
        pad_layout: PadLayout::Handheld3D,
    },
    MobilePlatform {
        id: "gc",
        badge: "GC",
        core_name: "Dolphin",
        core_lib: "libdolphin_libretro.so",
        default_ext: "rvz",
        extensions: &["iso", "gcm", "rvz", "ciso", "wia", "gcz", "wbfs", "tgc", "dol"],
        search_terms: "gc ngc gamecube nintendo dolphin",
        pad_layout: PadLayout::ConsoleNintendo3D,
    },
    MobilePlatform {
        id: "3ds",
        badge: "3DS",
        core_name: "Citra",
        core_lib: "libcitra_libretro.so",
        default_ext: "3ds",
        extensions: &["3ds", "cci", "cxi"],
        search_terms: "3ds n3ds nintendo citra",
        pad_layout: PadLayout::ConsoleNintendo3D,
    },
    MobilePlatform {
        id: "ps2",
        badge: "PS2",
        core_name: "PCSX2",
        core_lib: "libpcsx2_libretro.so",
        default_ext: "iso",
        extensions: &["iso"],
        search_terms: "ps2 playstation 2 sony pcsx2",
        pad_layout: PadLayout::ConsolePS1,
    },
    MobilePlatform {
        id: "wiiu",
        badge: "Wii U",
        core_name: "Cemu",
        core_lib: "libcemu_libretro.so",
        default_ext: "wua",
        extensions: &["wua", "wud", "wux", "iso", "rpx", "elf", "tmd"],
        search_terms: "wiiu wii u nintendo cemu",
        pad_layout: PadLayout::SwitchPro,
    },
    MobilePlatform {
        id: "psv",
        badge: "PSV",
        core_name: "Vita3K",
        core_lib: "libvita3k_libretro.so",
        default_ext: "vpk",
        extensions: &["vpk", "pkg", "zip"],
        search_terms: "psv ps vita sony vita3k",
        pad_layout: PadLayout::ConsolePS1,
    },
    MobilePlatform {
        id: "flash",
        badge: "Flash",
        core_name: "Ruffle",
        core_lib: "libruffle_libretro.so",
        default_ext: "swf",
        extensions: &["swf"],
        search_terms: "flash swf adobe ruffle",
        pad_layout: PadLayout::Extended,
    },
    MobilePlatform {
        id: "java",
        badge: "Java",
        core_name: "FreeJ2ME",
        core_lib: "libfreej2me_libretro.so",
        default_ext: "jar",
        extensions: &["jar"],
        search_terms: "java j2me midp freej2me",
        pad_layout: PadLayout::Extended,
    },
];

pub fn all() -> &'static [MobilePlatform] {
    PLATFORMS
}

pub fn find(id: &str) -> Option<&'static MobilePlatform> {
    PLATFORMS.iter().find(|p| p.id == id)
}

pub fn by_extension(ext: &str) -> Option<&'static MobilePlatform> {
    let lower = ext.to_ascii_lowercase();
    if matches!(lower.as_str(), "chd" | "cue" | "ccd" | "toc" | "m3u") {
        return find("ps1");
    }
    if matches!(lower.as_str(), "gdi" | "cdi" | "lst") {
        return find("dreamcast");
    }
    PLATFORMS
        .iter()
        .find(|p| p.extensions.contains(&lower.as_str()))
}

pub fn display_badge(id: &str, ext: &str) -> &'static str {
    if id == "gb" && ext.eq_ignore_ascii_case("gbc") {
        "GBC"
    } else if id == "wonderswan" && ext.eq_ignore_ascii_case("wsc") {
        "WSC"
    } else if id == "ngp" && matches!(ext.to_ascii_lowercase().as_str(), "ngc" | "ngpc") {
        "NGPC"
    } else {
        find(id).map_or("NES", |p| p.badge)
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn icon_name(id: &str) -> &'static str {
    find(id).map_or("NES", |p| p.badge)
}

/// 与 PC 端 `PlatformProfile::display_name` 完全一致的平台显示标签。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn display_label_pc(id: &str) -> &'static str {
    domain_profile(id)
        .map(|p| p.display_name)
        .unwrap_or_else(|| find(id).map_or("NES", |p| p.badge))
}

/// 按 PC 端 `ordered_profiles_alphabetical` 完全一致的顺序返回全部平台定义。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn ordered_platforms_pc() -> Vec<&'static MobilePlatform> {
    let mut list: Vec<&'static MobilePlatform> = PLATFORMS.iter().collect();
    list.sort_by(|a, b| {
        display_label_pc(a.id)
            .to_ascii_lowercase()
            .cmp(&display_label_pc(b.id).to_ascii_lowercase())
            .then_with(|| a.id.cmp(b.id))
    });
    list
}

pub fn domain_profile(id: &str) -> Option<&'static PlatformProfile> {
    find(id)?;
    profile_for(id)
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn display_for(id: &str) -> &'static str {
    domain_profile(id)
        .map(|p| p.display_name)
        .or_else(|| find(id).map(|p| p.badge))
        .unwrap_or("NES")
}

pub const PSP_ROM_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
pub const FOUR_GIB_ROM_LIMIT: u64 = 4 * 1024 * 1024 * 1024;
pub const EIGHT_GIB_ROM_LIMIT: u64 = 8 * 1024 * 1024 * 1024;
pub const THIRTY_TWO_GIB_ROM_LIMIT: u64 = 32 * 1024 * 1024 * 1024;

pub fn max_rom_bytes(id: &str) -> u64 {
    if id == "wiiu" {
        THIRTY_TWO_GIB_ROM_LIMIT
    } else if matches!(id, "ps2" | "psv") {
        EIGHT_GIB_ROM_LIMIT
    } else if id == "3ds" {
        FOUR_GIB_ROM_LIMIT
    } else if matches!(
        id,
        "psp" | "ps1" | "segacd" | "saturn" | "pcfx" | "nds" | "arcade" | "dreamcast" | "gc"
    ) {
        PSP_ROM_LIMIT
    } else {
        LAZY_ROM_LIMIT
    }
}

/// 按街机游戏 setname 与用户核心偏好（`0 = 自动 / FBNeo 优先`、`1 = 强制 FBNeo`、`2 = MAME 2003-Plus`）选择核心。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn arcade_core_for_mode(setname: Option<&str>, mode: u8) -> (&'static str, &'static str) {
    if mode == 2 {
        return ("MAME 2003-Plus", "libmame2003_plus_libretro.so");
    }
    if mode == 0 {
        if let Some(set) = setname.map(str::trim).filter(|s| !s.is_empty()) {
            let mut in_fb = false;
            let mut in_ma = false;
            for row in include_str!("../../retrobox-emulator/src/core_process/arcade-deps.tsv")
                .lines()
                .skip(1)
            {
                let mut fields = row.split('\t');
                let Some(tag) = fields.next() else {
                    continue;
                };
                let _parents = fields.next();
                let _bios = fields.next();
                let _disks = fields.next();
                let Some(sets) = fields.next() else {
                    continue;
                };
                if sets.split(',').any(|id| id == set) {
                    if tag == "fb" {
                        in_fb = true;
                    } else if tag == "ma" {
                        in_ma = true;
                    }
                }
            }
            if in_ma && !in_fb {
                return ("MAME 2003-Plus", "libmame2003_plus_libretro.so");
            }
        }
    }
    ("FBNeo", "libfbneo_libretro.so")
}

/// 大内存/光盘核心（如 PSP ~40MB 即时档）降低后台自动存盘频率（60s），避免频繁冻结模拟线程；暂停与退出时仍即时存盘。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn autosave_interval_secs(id: &str) -> u64 {
    if matches!(
        id,
        "psp" | "nds" | "ps1" | "n64" | "3ds" | "ps2" | "psv" | "wiiu" | "dc" | "dreamcast" | "gc" | "saturn"
    ) {
        60
    } else {
        15
    }
}

/// 计算顶栏紧凑性能监控胶囊的健康色调（0 采样中 / 1 满速绿 / 2 轻降橙 / 3 卡顿红）、FPS 文案与分辨率文本。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn format_perf_pill(
    measured_fps: f64,
    target_fps: f64,
    speed: u32,
    width: u32,
    height: u32,
) -> (i32, String, String) {
    let nominal = target_fps.max(1.0) * f64::from(speed.max(1));
    let pct = measured_fps / nominal * 100.0;
    let tone = if measured_fps < 0.5 {
        0
    } else if pct >= 94.0 {
        1
    } else if pct >= 76.0 {
        2
    } else {
        3
    };
    let fps_text = if measured_fps >= 0.5 {
        format!("{measured_fps:.1} FPS")
    } else {
        "-- FPS".to_owned()
    };
    let res_text = if width > 0 && height > 0 {
        format!("{width}×{height}")
    } else {
        String::new()
    };
    (tone, fps_text, res_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_registry_aligns_with_domain_profiles() {
        assert_eq!(all().len(), 28);
        for p in all() {
            let dp = domain_profile(p.id).expect("missing domain profile");
            let expected_lib = if p.id == "dreamcast" {
                "libflycast_libretro.so".to_owned()
            } else {
                format!("lib{}.so", dp.default_core_stem)
            };
            assert_eq!(p.core_lib, expected_lib);
            for ext in p.extensions {
                assert!(dp.extensions.contains(ext), "{} missing .{ext}", p.id);
                if matches!(*ext, "cue" | "ccd" | "toc" | "m3u" | "chd") {
                    assert!(by_extension(ext).is_some());
                } else if *ext == "iso" {
                    assert!(matches!(by_extension(ext).unwrap().id, "psp" | "gc" | "ps2" | "wiiu"));
                } else if matches!(*ext, "zip" | "elf") {
                    assert!(by_extension(ext).is_some());
                } else {
                    assert_eq!(by_extension(ext).unwrap().id, p.id);
                }
            }
        }
        assert_eq!(display_badge("gb", "gbc"), "GBC");
        assert_eq!(display_badge("gba", "gba"), "GBA");
        assert_eq!(max_rom_bytes("snes"), LAZY_ROM_LIMIT);
        assert_eq!(max_rom_bytes("32x"), LAZY_ROM_LIMIT);
        assert_eq!(max_rom_bytes("n64"), LAZY_ROM_LIMIT);
        assert_eq!(max_rom_bytes("flash"), LAZY_ROM_LIMIT);
        assert_eq!(max_rom_bytes("java"), LAZY_ROM_LIMIT);
        assert_eq!(max_rom_bytes("psp"), PSP_ROM_LIMIT);
        assert_eq!(max_rom_bytes("ps1"), PSP_ROM_LIMIT);
        assert_eq!(max_rom_bytes("segacd"), PSP_ROM_LIMIT);
        assert_eq!(max_rom_bytes("saturn"), PSP_ROM_LIMIT);
        assert_eq!(max_rom_bytes("pcfx"), PSP_ROM_LIMIT);
        assert_eq!(max_rom_bytes("nds"), PSP_ROM_LIMIT);
        assert_eq!(max_rom_bytes("arcade"), PSP_ROM_LIMIT);
        assert_eq!(max_rom_bytes("dreamcast"), PSP_ROM_LIMIT);
        assert_eq!(max_rom_bytes("gc"), PSP_ROM_LIMIT);
        assert_eq!(max_rom_bytes("3ds"), FOUR_GIB_ROM_LIMIT);
        assert_eq!(max_rom_bytes("ps2"), EIGHT_GIB_ROM_LIMIT);
        assert_eq!(max_rom_bytes("psv"), EIGHT_GIB_ROM_LIMIT);
        assert_eq!(max_rom_bytes("wiiu"), THIRTY_TWO_GIB_ROM_LIMIT);
        assert_eq!(by_extension("pbp").unwrap().id, "psp");
        assert_eq!(by_extension("chd").unwrap().id, "ps1");
        assert_eq!(by_extension("gdi").unwrap().id, "dreamcast");
        assert_eq!(by_extension("rvz").unwrap().id, "gc");
        assert_eq!(by_extension("3ds").unwrap().id, "3ds");
        assert_eq!(by_extension("wua").unwrap().id, "wiiu");
        assert_eq!(by_extension("vpk").unwrap().id, "psv");
        assert_eq!(by_extension("swf").unwrap().id, "flash");
        assert_eq!(by_extension("jar").unwrap().id, "java");
        assert_eq!(by_extension("cue").unwrap().id, "ps1");
        assert_eq!(by_extension("32x").unwrap().id, "32x");
        assert_eq!(by_extension("zip").unwrap().id, "arcade");
        assert_eq!(arcade_core_for_mode(Some("mslug"), 0).0, "FBNeo");
        assert_eq!(arcade_core_for_mode(Some("cryptklr"), 0).0, "MAME 2003-Plus");
        assert_eq!(arcade_core_for_mode(Some("mslug"), 2).0, "MAME 2003-Plus");
    }

    #[test]
    fn perf_pill_and_autosave_helpers_cover_heavy_and_light_platforms() {
        assert_eq!(autosave_interval_secs("psp"), 60);
        assert_eq!(autosave_interval_secs("nds"), 60);
        assert_eq!(autosave_interval_secs("nes"), 15);
        assert_eq!(autosave_interval_secs("gba"), 15);

        assert_eq!(
            format_perf_pill(59.8, 59.94, 1, 480, 272),
            (1, "59.8 FPS".to_owned(), "480×272".to_owned())
        );
        assert_eq!(
            format_perf_pill(48.0, 59.94, 1, 960, 544),
            (2, "48.0 FPS".to_owned(), "960×544".to_owned())
        );
        assert_eq!(
            format_perf_pill(30.0, 59.94, 1, 480, 272),
            (3, "30.0 FPS".to_owned(), "480×272".to_owned())
        );
        assert_eq!(
            format_perf_pill(119.5, 59.94, 2, 0, 0),
            (1, "119.5 FPS".to_owned(), String::new())
        );
        assert_eq!(
            format_perf_pill(0.0, 59.94, 1, 256, 240),
            (0, "-- FPS".to_owned(), "256×240".to_owned())
        );
    }

    #[test]
    fn ordered_platforms_pc_matches_alphabetical_domain_order() {
        let ordered = ordered_platforms_pc();
        assert_eq!(ordered.len(), 28);
        let labels: Vec<&str> = ordered.iter().map(|p| display_label_pc(p.id)).collect();
        let mut domain_sorted: Vec<&str> = retrobox_domain::platform::PROFILES
            .iter()
            .map(|p| p.display_name)
            .collect();
        domain_sorted.sort_by_key(|s| s.to_ascii_lowercase());
        assert_eq!(labels, domain_sorted);
        assert_eq!(labels.first().copied(), Some("2600"));
        assert_eq!(labels.last().copied(), Some("WS"));
    }
}
