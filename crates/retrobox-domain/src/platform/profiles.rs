//! 平台档案表及扩展名/路径查找接口。

use super::disc::{
    is_companion_iso_file, is_non_console_chd, is_vita_title_dir, is_wiiu_addon_or_system_path,
    shared_disc_extension, sniff_disc_platform, sniff_elf_platform, sniff_gamecube_iso,
    sniff_non_psp_disc_iso, sniff_playstation_iso, sniff_ps2_iso, sniff_wiiu_iso, sniff_wua_file,
    sniff_zip_platform,
};
use super::validators::*;
use std::path::Path;

pub type RomValidator = fn(&[u8]) -> bool;

#[derive(Clone, Copy, Debug)]
pub struct PlatformProfile {
    /// 平台标识，与游戏库、存档元数据和 UI 筛选值一致（如 "nes"、"megadrive"）
    pub id: &'static str,
    /// UI 展示名（大写缩写，如 "MD"）
    pub display_name: &'static str,
    /// 该平台的 ROM 扩展名（小写）
    pub extensions: &'static [&'static str],
    /// 不带动态库后缀的默认核心文件名（如 `"fceumm_libretro"`）；
    /// 运行时按平台自动拼接 `.dll` / `.so` / `.dylib`。
    pub default_core_stem: &'static str,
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
    /// 支持屏幕指针 / 触控与鼠标直接点击（NDS / 3DS / Flash / J2ME）
    pub touch: bool,
    /// 卸载会崩溃的核心（melonDS）：退出游戏时驻留内存而不是 unload
    pub parked_unload: bool,
    /// ROM 头校验器；返回 false 的文件在扫描和加载时被拒绝
    pub validator: RomValidator,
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
        default_core_stem: "fceumm_libretro",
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
        default_core_stem: "melonds_libretro",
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
        default_core_stem: "gambatte_libretro",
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
        default_core_stem: "mgba_libretro",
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
        default_core_stem: "snes9x_libretro",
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
        default_core_stem: "genesis_plus_gx_libretro",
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
        default_core_stem: "mednafen_pce_libretro",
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
        default_core_stem: "fbneo_libretro",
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
        default_core_stem: "pcsx_rearmed_libretro",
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
        default_core_stem: "ppsspp_libretro",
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
        default_core_stem: "citra_libretro",
        core_env_var: "RETROBOX_3DS_CORE",
        rom_env_var: "RETROBOX_3DS_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (25.0, 62.0),
        needs_bios: false,
        touch: true,
        parked_unload: false,
        validator: valid_weak_rom,
    },
    PlatformProfile {
        id: "sms",
        display_name: "SMS",
        extensions: &["sms"],
        default_core_stem: "genesis_plus_gx_libretro",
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
        default_core_stem: "genesis_plus_gx_libretro",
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
        default_core_stem: "stella2014_libretro",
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
        default_core_stem: "mednafen_wswan_libretro",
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
        default_core_stem: "mednafen_ngp_libretro",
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
        default_core_stem: "mednafen_pcfx_libretro",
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
        default_core_stem: "genesis_plus_gx_libretro",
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
        default_core_stem: "picodrive_libretro",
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
        default_core_stem: "mednafen_saturn_libretro",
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
        default_core_stem: "parallel_dc_libretro",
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
        default_core_stem: "mupen64plus_next_libretro",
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
        default_core_stem: "dolphin_libretro",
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
        default_core_stem: "pcsx2_libretro",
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
        default_core_stem: "ruffle_libretro",
        core_env_var: "RETROBOX_FLASH_CORE",
        rom_env_var: "RETROBOX_FLASH_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (12.0, 62.0),
        needs_bios: false,
        touch: true,
        parked_unload: false,
        validator: valid_swf_rom,
    },
    PlatformProfile {
        id: "java",
        display_name: "JAVA",
        extensions: &["jar"],
        default_core_stem: "freej2me_libretro",
        core_env_var: "RETROBOX_JAVA_CORE",
        rom_env_var: "RETROBOX_JAVA_ROM",
        fallback_sample_rate: 44100.0,
        expected_fps: (25.0, 62.0),
        needs_bios: false,
        touch: true,
        parked_unload: false,
        validator: valid_jar_rom,
    },
    PlatformProfile {
        id: "psv",
        display_name: "PSV",
        // `.zip` 与 arcade/ps1 共享（NoNpDrm 解密归档通过 zip 中央目录含 eboot.bin/param.sfo 消歧）；
        // 不列入裸 `.bin`/`.pup` 避免误扫 PS1/DC 音轨与索尼升级包。
        extensions: &["vpk", "pkg", "zip"],
        default_core_stem: "vita3k_libretro",
        core_env_var: "RETROBOX_PSV_CORE",
        rom_env_var: "RETROBOX_PSV_ROM",
        fallback_sample_rate: 48000.0,
        expected_fps: (28.0, 62.0),
        needs_bios: true,
        touch: true,
        parked_unload: false,
        validator: valid_psv_rom,
    },
    PlatformProfile {
        id: "wiiu",
        display_name: "WIIU",
        // `.iso` 与 GC/PS2/PSP 共用，`.elf` 与 PSP 共用（按 PowerPC BE 0x0014 消歧）；
        // `.tmd` 仅匹配目录内的 `title.tmd`（NUS/WUP 格式），不收录任意 `.tmd` 文件。
        extensions: &["wua", "wud", "wux", "iso", "rpx", "elf", "tmd"],
        default_core_stem: "cemu_libretro",
        core_env_var: "RETROBOX_WIIU_CORE",
        rom_env_var: "RETROBOX_WIIU_ROM",
        fallback_sample_rate: 48000.0,
        expected_fps: (28.0, 62.0),
        needs_bios: false,
        touch: true,
        parked_unload: false,
        validator: valid_wiiu_rom,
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
    // v0.3 PS Vita（Vita3K）与 Wii U（Cemu / parallel-gx2）
    "vpk", "pkg", "wua", "wud", "wux", "rpx", "tmd",
];

pub fn core_filename_for_os(stem: &str, target_os: &str) -> String {
    let suffix = match target_os {
        "windows" => ".dll",
        "macos" | "ios" => ".dylib",
        _ => ".so",
    };
    format!("{stem}{suffix}")
}

impl PlatformProfile {
    /// 当前编译目标平台下的完整核心动态库文件名（`.dll` / `.so` / `.dylib`）。
    pub fn default_core_filename(&self) -> String {
        core_filename_for_os(self.default_core_stem, std::env::consts::OS)
    }
}

pub fn profile_for(platform: &str) -> Option<&'static PlatformProfile> {
    PROFILES.iter().find(|profile| profile.id == platform)
}

/// 按文件扩展名或目录上下文识别平台。裸 `.bin` 等无可靠归属的扩展名返回 None；
/// 若路径指向解密 PS Vita 目录下的 `eboot.bin`（旁含 `sce_sys/param.sfo`），识别为 `psv`。
pub fn profile_for_path(path: &Path) -> Option<&'static PlatformProfile> {
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("eboot.bin"))
        && path.parent().is_some_and(is_vita_title_dir)
    {
        return profile_for("psv");
    }
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())?;
    // GameCube 的 .iso 与 PSP 共用扩展名：先剔除 cue/toc/ccd 附属轨道与非 PSP 光盘镜像，再按魔数消歧。
    if extension == "iso" {
        if is_companion_iso_file(path) {
            return None;
        }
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
        if sniff_wiiu_iso(path) {
            return profile_for("wiiu");
        }
        if sniff_non_psp_disc_iso(path) {
            return None;
        }
    }
    if extension == "wua" {
        return (sniff_wua_file(path) && !is_wiiu_addon_or_system_path(path))
            .then(|| profile_for("wiiu"))
            .flatten();
    }
    if extension == "tmd" {
        return (path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
            && !is_wiiu_addon_or_system_path(path))
        .then(|| profile_for("wiiu"))
        .flatten();
    }
    if extension == "rpx" {
        if is_wiiu_addon_or_system_path(path) {
            return None;
        }
        return profile_for("wiiu");
    }
    if extension == "elf" {
        return sniff_elf_platform(path).and_then(profile_for);
    }
    // zip 归档默认归街机（zip/7z 扩展在 arcade 档案）：先按中央目录消歧 PS1 整盘 zip 與 Vita NoNpDrm zip。
    if extension == "zip" {
        if let Some(id) = sniff_zip_platform(path) {
            if id == "wiiu" && is_wiiu_addon_or_system_path(path) {
                return None;
            }
            if let Some(profile) = profile_for(id) {
                return Some(profile);
            }
        }
    }
    // 光盘扩展名（cue/chd/ccd/toc/m3u）被多个光盘平台共享：先排除 MAME/FBNeo 街机硬盘与附属 CHD，再按盘内系统魔数消歧。
    if shared_disc_extension(&extension) {
        if extension == "chd" && is_non_console_chd(path) {
            return None;
        }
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

/// 校验超过 `LAZY_ROM_LIMIT` 且 `need_fullpath` 的大文件或需按容器结构验真的 `.zip`：
/// 调用方仅读入文件前 `ROM_HEAD_BYTES`，对签名位于文件尾（`.wua` ZArchive）、
/// 固定整盘大小（`.wud`/`.iso`）或内含 Wii U/PS1 结构的 `.zip` 改查文件实体，
/// 避免在字节校验器里放行任意垃圾文件或改名归档。
pub fn valid_lazy_rom_path(profile: &PlatformProfile, path: &Path, head: &[u8]) -> bool {
    if let Some(ext) = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
    {
        if profile.id == "wiiu" {
            if is_wiiu_addon_or_system_path(path) {
                return false;
            }
            if ext == "wua" {
                return sniff_wua_file(path);
            }
            if ext == "wud" || ext == "iso" {
                return sniff_wiiu_iso(path);
            }
            if ext == "zip" {
                return sniff_zip_platform(path) == Some("wiiu");
            }
        }
        if matches!(profile.id, "ps1" | "saturn" | "segacd" | "dreamcast" | "pcfx") && ext == "zip" {
            return sniff_zip_platform(path) == Some(profile.id);
        }
        if ext == "chd" && is_non_console_chd(path) {
            return false;
        }
    }
    (profile.validator)(head)
}

/// 平台展示名；未知平台回退为大写原文。
pub fn display_for(platform: &str) -> String {
    profile_for(platform)
        .map(|profile| profile.display_name.to_owned())
        .unwrap_or_else(|| platform.to_ascii_uppercase())
}
