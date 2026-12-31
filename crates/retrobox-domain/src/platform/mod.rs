//! 平台档案表：游戏库扫描、平台识别、核心路径解析和运行时能力的单一事实来源。
//! 新增 S 级平台时只需扩充 `PROFILES`，扫描、启动和核心加载自动跟随。

mod disc;
mod profiles;
mod resolve;
mod validators;

pub use disc::{
    find_zar_child, is_vita_title_dir, is_wiiu_loadiine_addon_dir, is_wiiu_loadiine_dir,
    is_wiiu_nus_dir, list_wua_titles, open_zar_index, open_zar_index_from, parse_zar_node,
    read_zar_name, read_zarchive_footer, read_zarchive_footer_from, resolve_wiiu_loadiine_info,
    resolve_wiiu_nus_info, sniff_zip_platform, wiiu_entry_priority, ZArchiveFooter, ZarIndex,
    ZarIndexOf, ZarNode, ZAR_BLOCK_LEN, ZAR_FOOTER_LEN, ZAR_MAGIC, ZAR_NODE_LEN, ZAR_RECORD_LEN,
    ZAR_VERSION,
};
pub use profiles::{
    core_filename_for_os, display_for, profile_for, profile_for_extension, profile_for_path,
    valid_lazy_rom_path, PlatformProfile, RomValidator, LAZY_ROM_LIMIT, PROFILES, ROM_HEAD_BYTES,
    SUPPORTED_EXTENSIONS,
};
pub use resolve::{
    core_dir_hint_for_os, dev_core_dir_for_workspace, dev_core_dir_for_workspace_with_env,
    dev_core_subdir, dev_freebios_dir_for_workspace, dev_freebios_dir_for_workspace_with_env,
    missing_core_message, resolve_core_path_in, resolve_core_path_with_exe,
    strip_windows_verbatim_prefix,
};

#[cfg(test)]
mod tests {
    use super::disc::sniff_disc_platform;
    use super::validators::*;
    use super::*;
    use std::path::Path;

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
            // v0.3：PS Vita / Wii U
            "psv",
            "wiiu",
        ] {
            assert!(profile_for(id).is_some(), "missing profile: {id}");
        }
        assert_eq!(PROFILES.len(), 28);
        for id in ["nds", "3ds", "flash", "java", "psv", "wiiu"] {
            assert!(
                profile_for(id).unwrap().touch,
                "expected touch support enabled for {id}"
            );
        }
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
        let fallback =
            std::env::temp_dir().join(format!("retrobox-disc-fallback-{}.cue", std::process::id()));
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
        let bin = vec![0u8; 0x1000];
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
            (&b"PC-FX:Hu_CD-ROM"[..], "pcfx"),
            (&b"PLAYSTATION"[..], "ps1"),
        ] {
            let bin = dir.join("track01.bin");
            let mut buf = vec![0u8; 4096];
            buf[..magic.len()].copy_from_slice(magic);
            std::fs::write(&bin, &buf).unwrap();
            let cue = dir.join("game.cue");
            std::fs::write(
                &cue,
                "FILE \"track01.bin\" BINARY\n  TRACK 01 MODE1/2352\n  INDEX 01 00:00:00\n",
            )
            .unwrap();
            let profile = profile_for_path(&cue).unwrap();
            assert_eq!(
                profile.id,
                expected,
                "sniff {:?}",
                String::from_utf8_lossy(magic)
            );
        }
        // 多轨分文件与单文件混轨 PC-FX 镜像（Track 01 为音频，Track 02 为 PC-FX 数据轨）
        std::fs::write(dir.join("track01_audio.bin"), vec![0u8; 4096]).unwrap();
        let mut pcfx_track = vec![0u8; 4096];
        pcfx_track[..15].copy_from_slice(b"PC-FX:Hu_CD-ROM");
        std::fs::write(dir.join("track02_data.bin"), &pcfx_track).unwrap();
        let split_cue = dir.join("pcfx_split.cue");
        std::fs::write(
            &split_cue,
            "FILE \"track01_audio.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\nFILE \"track02_data.bin\" BINARY\n  TRACK 02 MODE1/2352\n    INDEX 01 00:00:00\n",
        )
        .unwrap();
        assert_eq!(profile_for_path(&split_cue).unwrap().id, "pcfx");

        let mut mixed_bin = vec![0u8; 8192];
        mixed_bin[4096..4096 + 15].copy_from_slice(b"PC-FX:Hu_CD-ROM");
        std::fs::write(dir.join("mixed.bin"), &mixed_bin).unwrap();
        let mixed_cue = dir.join("pcfx_mixed.cue");
        std::fs::write(
            &mixed_cue,
            "FILE \"mixed.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 MODE1/2352\n    INDEX 01 00:01:00\n",
        )
        .unwrap();
        assert_eq!(profile_for_path(&mixed_cue).unwrap().id, "pcfx");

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

    #[test]
    fn psv_vpk_pkg_zip_and_nonpdrm_dir_identification() {
        fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
            let mut out = Vec::new();
            let mut cd = Vec::new();
            for &(name, data) in entries {
                let offset = out.len() as u32;
                let nb = name.as_bytes();
                out.extend_from_slice(b"PK\x03\x04");
                out.extend_from_slice(&20u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
                out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(nb);
                out.extend_from_slice(data);

                cd.extend_from_slice(b"PK\x01\x02");
                cd.extend_from_slice(&20u16.to_le_bytes());
                cd.extend_from_slice(&20u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u32.to_le_bytes());
                cd.extend_from_slice(&0u32.to_le_bytes());
                cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
                cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
                cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u32.to_le_bytes());
                cd.extend_from_slice(&offset.to_le_bytes());
                cd.extend_from_slice(nb);
            }
            let cd_off = out.len() as u32;
            let cd_size = cd.len() as u32;
            out.extend_from_slice(&cd);
            out.extend_from_slice(b"PK\x05\x06");
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_off.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out
        }

        let dir = std::env::temp_dir().join(format!("retrobox-psv-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("PCSA00017/sce_sys")).unwrap();

        // 1) Extension-based .vpk / .pkg and NoNpDrm .zip disambiguation
        assert_eq!(profile_for_path(Path::new("game.vpk")).unwrap().id, "psv");
        assert_eq!(profile_for_path(Path::new("game.pkg")).unwrap().id, "psv");
        assert_eq!(profile_for_extension("zip").unwrap().id, "arcade");

        let vita_zip = dir.join("vita_game.zip");
        std::fs::write(&vita_zip, build_stored_zip(&[("eboot.bin", b"SCE\0")])).unwrap();
        assert_eq!(profile_for_path(&vita_zip).unwrap().id, "psv");

        let arcade_zip = dir.join("mslug.zip");
        std::fs::write(&arcade_zip, build_stored_zip(&[("201-p1.p1", b"rom")])).unwrap();
        assert_eq!(profile_for_path(&arcade_zip).unwrap().id, "arcade");

        // 2) Unlocked NoNpDrm directory (`eboot.bin` + `sce_sys/param.sfo`) vs plain `.bin`
        let eboot = dir.join("PCSA00017/eboot.bin");
        let sfo = dir.join("PCSA00017/sce_sys/param.sfo");
        let mut self_hdr = b"SCE\0".to_vec();
        self_hdr.resize(128, 0);
        std::fs::write(&eboot, &self_hdr).unwrap();
        std::fs::write(&sfo, b"\0PSF").unwrap();
        assert!(is_vita_title_dir(&dir.join("PCSA00017")));
        assert_eq!(profile_for_path(&eboot).unwrap().id, "psv");
        assert!(profile_for_path(Path::new("/tmp/other/eboot.bin")).is_none());

        // 3) PSV validators
        let mut vpk = b"PK\x03\x04".to_vec();
        vpk.resize(300, 0);
        assert!(valid_psv_rom(&vpk));
        let mut pkg = b"\x7FPKG".to_vec();
        pkg.resize(128, 0);
        assert!(valid_psv_rom(&pkg));
        assert!(valid_psv_rom(&self_hdr));
        assert!(!valid_psv_rom(b"bad"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wiiu_wua_wux_wud_iso_elf_rpx_tmd_identification() {
        let dir = std::env::temp_dir().join(format!("retrobox-wiiu-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("loadiine/code")).unwrap();
        std::fs::create_dir_all(dir.join("loadiine/content")).unwrap();
        std::fs::create_dir_all(dir.join("loadiine/meta")).unwrap();
        std::fs::create_dir_all(dir.join("nus")).unwrap();

        // 1) .wua (ZArchive 144B footer)
        let wua = dir.join("game.wua");
        let mut wua_bytes = vec![0u8; 256];
        let total = wua_bytes.len() as u64;
        wua_bytes[240..248].copy_from_slice(&total.to_be_bytes());
        wua_bytes[248..252].copy_from_slice(&0x61bf3a01u32.to_be_bytes());
        wua_bytes[252..256].copy_from_slice(&0x169f52d6u32.to_be_bytes());
        std::fs::write(&wua, &wua_bytes).unwrap();
        assert_eq!(profile_for_path(&wua).unwrap().id, "wiiu");
        assert!(valid_wiiu_rom(&wua_bytes));
        let bad_wua = dir.join("bad.wua");
        std::fs::write(&bad_wua, b"not a zarchive").unwrap();
        assert!(profile_for_path(&bad_wua).is_none());

        // 2) .wux & .wud & WUP- .iso (vs GC / PS1 / PSP .iso)
        let wux = dir.join("disc.wux");
        let mut wux_bytes = vec![0u8; 64];
        wux_bytes[..8].copy_from_slice(&[0x57, 0x55, 0x58, 0x30, 0x2E, 0xD0, 0x99, 0x10]);
        std::fs::write(&wux, &wux_bytes).unwrap();
        assert_eq!(profile_for_path(&wux).unwrap().id, "wiiu");
        assert!(valid_wiiu_rom(&wux_bytes));

        let wiiu_iso = dir.join("wiiu.iso");
        let mut wup = b"WUP-P-TEST".to_vec();
        wup.resize(64, 0);
        std::fs::write(&wiiu_iso, &wup).unwrap();
        assert_eq!(profile_for_path(&wiiu_iso).unwrap().id, "wiiu");
        assert!(valid_wiiu_rom(&wup));

        // 3) PowerPC .elf -> wiiu vs MIPS .elf -> psp
        let ppc_elf = dir.join("homebrew.elf");
        let mut ppc = vec![0u8; 64];
        ppc[..7].copy_from_slice(&[0x7F, b'E', b'L', b'F', 1, 2, 1]);
        ppc[18..20].copy_from_slice(&0x0014u16.to_be_bytes());
        std::fs::write(&ppc_elf, &ppc).unwrap();
        assert_eq!(profile_for_path(&ppc_elf).unwrap().id, "wiiu");
        assert!(valid_wiiu_rom(&ppc));

        let psp_elf = dir.join("psp.elf");
        let mut mips = vec![0u8; 64];
        mips[..7].copy_from_slice(&[0x7F, b'E', b'L', b'F', 1, 1, 1]);
        mips[18..20].copy_from_slice(&0x0008u16.to_le_bytes());
        std::fs::write(&psp_elf, &mips).unwrap();
        assert_eq!(profile_for_path(&psp_elf).unwrap().id, "psp");

        // 4) Loadiine & NUS directory boundaries
        let rpx = dir.join("loadiine/code/main.rpx");
        let mut rpx_bytes = vec![0u8; 64];
        rpx_bytes[..9].copy_from_slice(&[0x7F, b'E', b'L', b'F', 1, 2, 1, 0xCA, 0xFE]);
        std::fs::write(&rpx, &rpx_bytes).unwrap();
        std::fs::write(dir.join("loadiine/meta/meta.xml"), "<menu/>").unwrap();
        assert_eq!(is_wiiu_loadiine_dir(&dir.join("loadiine")), Some(rpx.clone()));
        assert_eq!(profile_for_path(&rpx).unwrap().id, "wiiu");

        let tmd = dir.join("nus/title.tmd");
        let mut tmd_bytes = vec![0u8; 512];
        tmd_bytes[..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x04]);
        std::fs::write(&tmd, &tmd_bytes).unwrap();
        std::fs::write(dir.join("nus/00000000.app"), [0u8; 16]).unwrap();
        assert_eq!(is_wiiu_nus_dir(&dir.join("nus")), Some(tmd.clone()));
        assert_eq!(profile_for_path(&tmd).unwrap().id, "wiiu");
        assert!(profile_for_path(&dir.join("nus/notes.tmd")).is_none());

        // 5) 非 PSP/Wii U 架构的 .elf 不得回落到 psp
        let x64_elf = dir.join("linux_x64.elf");
        let mut x64 = vec![0u8; 64];
        x64[..7].copy_from_slice(&[0x7F, b'E', b'L', b'F', 2, 1, 1]);
        x64[18..20].copy_from_slice(&0x003Eu16.to_le_bytes());
        std::fs::write(&x64_elf, &x64).unwrap();
        assert!(profile_for_path(&x64_elf).is_none());

        // 6) 截断/伪造 zip EOCD 不得越界 panic；伪造 1 MiB 垃圾块不得通过 valid_wiiu_rom / valid_lazy_rom_path
        let short_zip = dir.join("truncated_eocd.zip");
        std::fs::write(&short_zip, b"PK\x05\x06short").unwrap();
        assert_eq!(profile_for_path(&short_zip).map(|p| p.id), Some("arcade"));

        let junk_head = vec![0xA5u8; ROM_HEAD_BYTES as usize];
        assert!(!valid_wiiu_rom(&junk_head));
        let junk_wua = dir.join("junk_1m.wua");
        std::fs::write(&junk_wua, &junk_head).unwrap();
        assert!(!valid_lazy_rom_path(
            profile_for("wiiu").unwrap(),
            &junk_wua,
            &junk_head
        ));
        assert!(valid_lazy_rom_path(
            profile_for("wiiu").unwrap(),
            &wua,
            &wua_bytes[..64]
        ));

        // 7) ZIP64 EOCD + Wii U NUS/Loadiine/WUA zip 识别，避免误归 arcade
        let make_cd_zip = |entries: &[&str], zip64: bool| -> Vec<u8> {
            let mut buf = b"PK\x03\x04dummy".to_vec();
            let cd_off = buf.len() as u64;
            for name in entries {
                let nb = name.as_bytes();
                buf.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
                buf.extend_from_slice(&[0u8; 24]);
                buf.extend_from_slice(&(nb.len() as u16).to_le_bytes());
                buf.extend_from_slice(&0u16.to_le_bytes());
                buf.extend_from_slice(&0u16.to_le_bytes());
                buf.extend_from_slice(&[0u8; 12]);
                buf.extend_from_slice(nb);
            }
            let cd_size = (buf.len() as u64) - cd_off;
            let count = entries.len() as u64;
            if zip64 {
                let z64_off = buf.len() as u64;
                // ZIP64 EOCD (56 bytes)
                buf.extend_from_slice(&[0x50, 0x4b, 0x06, 0x06]);
                buf.extend_from_slice(&44u64.to_le_bytes());
                buf.extend_from_slice(&45u16.to_le_bytes());
                buf.extend_from_slice(&45u16.to_le_bytes());
                buf.extend_from_slice(&0u32.to_le_bytes());
                buf.extend_from_slice(&0u32.to_le_bytes());
                buf.extend_from_slice(&count.to_le_bytes());
                buf.extend_from_slice(&count.to_le_bytes());
                buf.extend_from_slice(&cd_size.to_le_bytes());
                buf.extend_from_slice(&cd_off.to_le_bytes());
                // ZIP64 EOCD Locator (20 bytes)
                buf.extend_from_slice(&[0x50, 0x4b, 0x06, 0x07]);
                buf.extend_from_slice(&0u32.to_le_bytes());
                buf.extend_from_slice(&z64_off.to_le_bytes());
                buf.extend_from_slice(&1u32.to_le_bytes());
                // Standard EOCD with 0xFFFFFFFF sentinel
                buf.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
                buf.extend_from_slice(&[0u8; 6]);
                buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
                buf.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
                buf.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
                buf.extend_from_slice(&0u16.to_le_bytes());
            } else {
                buf.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
                buf.extend_from_slice(&[0u8; 6]);
                buf.extend_from_slice(&(count as u16).to_le_bytes());
                buf.extend_from_slice(&(cd_size as u32).to_le_bytes());
                buf.extend_from_slice(&(cd_off as u32).to_le_bytes());
                buf.extend_from_slice(&0u16.to_le_bytes());
            }
            buf
        };

        let nus_z64 = dir.join("WIIUCH030.zip");
        std::fs::write(
            &nus_z64,
            make_cd_zip(
                &[
                    "WIIUCH030/Game [000500001014D200]/title.tmd",
                    "WIIUCH030/Game [000500001014D200]/00000000.app",
                ],
                true,
            ),
        )
        .unwrap();
        assert_eq!(profile_for_path(&nus_z64).map(|p| p.id), Some("wiiu"));
        assert!(valid_lazy_rom_path(
            profile_for("wiiu").unwrap(),
            &nus_z64,
            b"PK\x03\x04"
        ));

        let loadiine_zip = dir.join("loadiine_game.zip");
        std::fs::write(
            &loadiine_zip,
            make_cd_zip(&["Zelda/code/U-King.rpx", "Zelda/meta/meta.xml"], false),
        )
        .unwrap();
        assert_eq!(profile_for_path(&loadiine_zip).map(|p| p.id), Some("wiiu"));

        let wua_zip = dir.join("wrapped_wua.zip");
        std::fs::write(&wua_zip, make_cd_zip(&["folder/MK8.wua"], false)).unwrap();
        assert_eq!(profile_for_path(&wua_zip).map(|p| p.id), Some("wiiu"));

        let arcade_zip = dir.join("mslug.zip");
        std::fs::write(&arcade_zip, make_cd_zip(&["201-p1.p1", "201-c1.c1"], false)).unwrap();
        assert_eq!(profile_for_path(&arcade_zip).map(|p| p.id), Some("arcade"));
        assert!(!valid_lazy_rom_path(
            profile_for("wiiu").unwrap(),
            &arcade_zip,
            b"PK\x03\x04"
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn arcade_hard_disk_and_companion_chds_are_excluded_from_console_platforms() {
        let dir = std::env::temp_dir().join(format!("retrobox-chd-sniff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("arcade/primrag2")).unwrap();
        std::fs::create_dir_all(dir.join("arcade/sfiii3")).unwrap();
        std::fs::create_dir_all(dir.join("ps1")).unwrap();

        let make_chd_v5 = |unit_bytes: u32, meta_tag: &[u8; 4], meta_payload: &[u8]| -> Vec<u8> {
            let hdr_len = 124usize;
            let mut buf = vec![0u8; hdr_len + 16 + meta_payload.len()];
            buf[0..8].copy_from_slice(b"MComprHD");
            buf[8..12].copy_from_slice(&(hdr_len as u32).to_be_bytes());
            buf[12..16].copy_from_slice(&5u32.to_be_bytes());
            buf[48..56].copy_from_slice(&(hdr_len as u64).to_be_bytes()); // metaoffset
            buf[60..64].copy_from_slice(&unit_bytes.to_be_bytes());
            buf[hdr_len..hdr_len + 4].copy_from_slice(meta_tag);
            buf[hdr_len + 4..hdr_len + 8]
                .copy_from_slice(&(meta_payload.len() as u32).to_be_bytes());
            buf[hdr_len + 8..hdr_len + 16].copy_from_slice(&0u64.to_be_bytes());
            buf[hdr_len + 16..hdr_len + 16 + meta_payload.len()].copy_from_slice(meta_payload);
            buf
        };

        // 1. 街机硬盘 CHD（MAME GDDD 元数据 + 512B 扇区，如 primrag2.chd）：必须拒绝归入 PS1
        let hdd_chd = dir.join("arcade/primrag2/primrag2.chd");
        let hdd_bytes = make_chd_v5(512, b"GDDD", b"CYLS:2096,HEADS:16,SECS:63,BPS:512\0");
        std::fs::write(&hdd_chd, &hdd_bytes).unwrap();
        assert!(profile_for_path(&hdd_chd).is_none());
        assert!(!valid_psx_rom(&hdd_bytes));
        assert!(!valid_disc_rom(&hdd_bytes));
        assert!(!valid_lazy_rom_path(
            profile_for("ps1").unwrap(),
            &hdd_chd,
            &hdd_bytes
        ));

        // 2. 光盘级 CPS3/街机附属 CHD（CHTR + 同级存在街机 .7z）：同样不得混入 PS1
        let sf3_7z = dir.join("arcade/sfiii3.7z");
        let mut fake_7z = vec![0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C];
        fake_7z.resize(4096, 0);
        std::fs::write(&sf3_7z, &fake_7z).unwrap();
        let companion_cd = dir.join("arcade/sfiii3/cap-33s-2.chd");
        let cd_bytes = make_chd_v5(2448, b"CHTR", b"TRACK:1 TYPE:MODE1_RAW\0");
        std::fs::write(&companion_cd, &cd_bytes).unwrap();
        assert!(profile_for_path(&companion_cd).is_none());

        // 3. 真实 PS1 光盘 CHD（CHTR 元数据 + 2448B 扇区）：正常识别并放行
        let ps1_chd = dir.join("ps1/Biohazard.chd");
        std::fs::write(&ps1_chd, &cd_bytes).unwrap();
        assert_eq!(profile_for_path(&ps1_chd).map(|p| p.id), Some("ps1"));
        assert!(valid_psx_rom(&cd_bytes));
        assert!(valid_lazy_rom_path(
            profile_for("ps1").unwrap(),
            &ps1_chd,
            &cd_bytes
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wiiu_updates_and_dlc_are_excluded_from_game_profiles() {
        let dir = std::env::temp_dir().join(format!("retrobox-wiiu-addon-excl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mk_tmd = |tid: u64, ver: u16| -> Vec<u8> {
            let mut tmd = vec![0u8; 0x200];
            tmd[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
            tmd[0x18C..0x194].copy_from_slice(&tid.to_be_bytes());
            tmd[0x1DC..0x1DE].copy_from_slice(&ver.to_be_bytes());
            tmd
        };

        // 1. NUS Base (00050000), Update (0005000E), DLC (0005000C)
        let base_dir = dir.join("BOTW/Base [00050000101C9300]");
        let upd_dir = dir.join("BOTW/Update v208 [0005000E101C9300]");
        let dlc_dir = dir.join("BOTW/DLC [0005000C101C9300]");
        for d in [&base_dir, &upd_dir, &dlc_dir] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("00000000.app"), [0u8; 16]).unwrap();
        }
        std::fs::write(base_dir.join("title.tmd"), mk_tmd(0x0005_0000_101C_9300, 0)).unwrap();
        std::fs::write(upd_dir.join("title.tmd"), mk_tmd(0x0005_000E_101C_9300, 208)).unwrap();
        std::fs::write(dlc_dir.join("title.tmd"), mk_tmd(0x0005_000C_101C_9300, 80)).unwrap();

        assert_eq!(profile_for_path(&base_dir.join("title.tmd")).map(|p| p.id), Some("wiiu"));
        assert!(profile_for_path(&upd_dir.join("title.tmd")).is_none());
        assert!(profile_for_path(&dlc_dir.join("title.tmd")).is_none());

        // 2. Loadiine Update: meta.xml says 00050000, code/app.xml says 0005000E
        let load_upd = dir.join("LoadiineUpdate");
        std::fs::create_dir_all(load_upd.join("code")).unwrap();
        std::fs::create_dir_all(load_upd.join("content")).unwrap();
        std::fs::create_dir_all(load_upd.join("meta")).unwrap();
        let mut rpx = vec![0u8; 64];
        rpx[..9].copy_from_slice(&[0x7F, b'E', b'L', b'F', 1, 2, 1, 0xCA, 0xFE]);
        std::fs::write(load_upd.join("code/U-King.rpx"), &rpx).unwrap();
        std::fs::write(
            load_upd.join("code/app.xml"),
            "<app><title_id>0005000E101C9300</title_id><title_version>00D0</title_version></app>",
        )
        .unwrap();
        std::fs::write(
            load_upd.join("meta/meta.xml"),
            "<menu><title_id>00050000101C9300</title_id></menu>",
        )
        .unwrap();
        assert!(profile_for_path(&load_upd.join("code/U-King.rpx")).is_none());
        assert_eq!(is_wiiu_loadiine_addon_dir(&load_upd), Some(load_upd.clone()));

        // 3. Loadiine DLC without .rpx
        let load_dlc = dir.join("LoadiineDLC");
        std::fs::create_dir_all(load_dlc.join("code")).unwrap();
        std::fs::create_dir_all(load_dlc.join("content")).unwrap();
        std::fs::create_dir_all(load_dlc.join("meta")).unwrap();
        std::fs::write(
            load_dlc.join("code/app.xml"),
            "<app><title_id>0005000C101C9300</title_id><title_version>0050</title_version></app>",
        )
        .unwrap();
        std::fs::write(
            load_dlc.join("meta/meta.xml"),
            "<menu><title_id>0005000C101C9300</title_id></menu>",
        )
        .unwrap();
        assert_eq!(is_wiiu_loadiine_addon_dir(&load_dlc), Some(load_dlc.clone()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_disc_bin_only_sniffs_saturn_without_breaking_arcade_zip() {
        use flate2::{write::DeflateEncoder, Compression};
        use std::io::Write;

        // 构造极简单条目 Deflate ZIP（无需引入额外 dev-dependency）
        fn build_deflate_zip(entry_name: &str, payload: &[u8]) -> Vec<u8> {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(payload).unwrap();
            let comp = enc.finish().unwrap();
            let name_b = entry_name.as_bytes();
            let mut out = Vec::new();
            // Local file header
            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&8u16.to_le_bytes()); // deflate
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // crc
            out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_b);
            out.extend_from_slice(&comp);

            let cd_offset = out.len() as u32;
            // Central directory header
            out.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&8u16.to_le_bytes()); // deflate
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // local header offset = 0
            out.extend_from_slice(name_b);
            let cd_size = (out.len() as u32) - cd_offset;

            // EOCD
            out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_offset.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out
        }

        let dir = std::env::temp_dir().join(format!("retrobox-saturn-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut saturn_bin = vec![0u8; 8192];
        saturn_bin[..16].copy_from_slice(&[
            0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x02,
            0x00, 0x01,
        ]);
        saturn_bin[16..31].copy_from_slice(b"SEGA SEGASATURN");
        let saturn_zip = dir.join("shining3.bin.zip");
        std::fs::write(&saturn_zip, build_deflate_zip("game.bin", &saturn_bin)).unwrap();
        assert_eq!(sniff_zip_platform(&saturn_zip), Some("saturn"));
        assert_eq!(profile_for_path(&saturn_zip).map(|p| p.id), Some("saturn"));
        assert!(valid_lazy_rom_path(
            profile_for("saturn").unwrap(),
            &saturn_zip,
            &[]
        ));

        let pcfx_zip = dir.join("blox.bin.zip");
        let mut pcfx_bin = vec![0u8; 8192];
        pcfx_bin[..15].copy_from_slice(b"PC-FX:Hu_CD-ROM");
        std::fs::write(&pcfx_zip, build_deflate_zip("blox.bin", &pcfx_bin)).unwrap();
        assert_eq!(sniff_zip_platform(&pcfx_zip), Some("pcfx"));
        assert_eq!(profile_for_path(&pcfx_zip).map(|p| p.id), Some("pcfx"));
        assert!(valid_lazy_rom_path(
            profile_for("pcfx").unwrap(),
            &pcfx_zip,
            &[]
        ));

        let arcade_zip = dir.join("mslug.zip");
        std::fs::write(&arcade_zip, build_deflate_zip("201-p1.bin", &[0x55u8; 8192])).unwrap();
        assert_eq!(sniff_zip_platform(&arcade_zip), None);
        assert_eq!(profile_for_path(&arcade_zip).map(|p| p.id), Some("arcade"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cue_companion_iso_and_non_psp_iso_headers_are_excluded_from_psp() {
        let dir = std::env::temp_dir().join(format!("retrobox-non-psp-iso-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Sega CD .cue + .ISO（哪怕大小写不同且 ISO9660 sys_id 为 LINUX / SEGA_CD / 无 PVD）：
        // .cue 识别为 segacd，同目录 .ISO 作为附属轨道不得再入库为 psp。
        let scd_dir = dir.join("BadApple_SCD");
        std::fs::create_dir_all(&scd_dir).unwrap();
        let scd_iso = scd_dir.join("BADAPPLE.ISO");
        let mut scd_bytes = vec![0u8; 0x9000];
        scd_bytes[..14].copy_from_slice(b"SEGADISCSYSTEM");
        scd_bytes[0x8000] = 1;
        scd_bytes[0x8001..0x8006].copy_from_slice(b"CD001");
        scd_bytes[0x8008..0x8015].copy_from_slice(b"SEGA_CD      ");
        std::fs::write(&scd_iso, &scd_bytes).unwrap();
        let scd_cue = scd_dir.join("BADAPPLE.cue");
        std::fs::write(
            &scd_cue,
            "FILE \"BADAPPLE.ISO\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n",
        )
        .unwrap();
        assert_eq!(profile_for_path(&scd_cue).map(|p| p.id), Some("segacd"));
        assert!(profile_for_path(&scd_iso).is_none());

        // 2. 即使不存在 .cue，Sega CD / Linux / Saturn / Raw PS1 .iso 也绝不能落入 PSP，且被 valid_psp_rom 拒绝。
        let mut lone_scd = vec![0u8; 0x9000];
        lone_scd[..14].copy_from_slice(b"SEGADISCSYSTEM");
        let lone_scd_path = dir.join("Blackjack_solo.iso");
        std::fs::write(&lone_scd_path, &lone_scd).unwrap();
        assert!(profile_for_path(&lone_scd_path).is_none());
        assert!(!valid_psp_rom(&lone_scd));

        let mut linux_iso = vec![0u8; 0xA000];
        linux_iso[0x8000] = 1;
        linux_iso[0x8001..0x8006].copy_from_slice(b"CD001");
        linux_iso[0x8008..0x8015].copy_from_slice(b"LINUX        ");
        let linux_path = dir.join("emutos_solo.iso");
        std::fs::write(&linux_path, &linux_iso).unwrap();
        assert!(profile_for_path(&linux_path).is_none());
        assert!(!valid_psp_rom(&linux_iso));

        // 3. 标准 PSP UMD 与仅含 PSP_GAME 根目录的自制/改版 PSP ISO 仍保持归属 psp。
        let mut real_psp = vec![0u8; 0x9800];
        real_psp[0x8000] = 1;
        real_psp[0x8001..0x8006].copy_from_slice(b"CD001");
        real_psp[0x8008..0x8010].copy_from_slice(b"PSP GAME");
        let real_psp_path = dir.join("gow.iso");
        std::fs::write(&real_psp_path, &real_psp).unwrap();
        assert_eq!(profile_for_path(&real_psp_path).map(|p| p.id), Some("psp"));
        assert!(valid_psp_rom(&real_psp));

        let mut repacked_psp = vec![0u8; 0xA000];
        repacked_psp[0x8000] = 1;
        repacked_psp[0x8001..0x8006].copy_from_slice(b"CD001");
        repacked_psp[0x8008..0x8015].copy_from_slice(b"UMDGEN       ");
        let rec = 0x8000 + 156;
        repacked_psp[rec] = 34;
        repacked_psp[rec + 2..rec + 6].copy_from_slice(&18u32.to_le_bytes());
        repacked_psp[rec + 10..rec + 14].copy_from_slice(&2048u32.to_le_bytes());
        let root_dir = 18 * 2048;
        let name = b"PSP_GAME";
        repacked_psp[root_dir] = (33 + name.len()) as u8;
        repacked_psp[root_dir + 2..root_dir + 6].copy_from_slice(&20u32.to_le_bytes());
        repacked_psp[root_dir + 10..root_dir + 14].copy_from_slice(&2048u32.to_le_bytes());
        repacked_psp[root_dir + 32] = name.len() as u8;
        repacked_psp[root_dir + 33..root_dir + 33 + name.len()].copy_from_slice(name);
        let repacked_path = dir.join("mod_psp.iso");
        std::fs::write(&repacked_path, &repacked_psp).unwrap();
        assert_eq!(profile_for_path(&repacked_path).map(|p| p.id), Some("psp"));
        assert!(valid_psp_rom(&repacked_psp));

        // 4. 被其他 .cue 引用但文件名大小写不同、即使内容空洞的附属 .iso 也不得单独扫描
        let orphan_cue = dir.join("Disc.cue");
        let orphan_iso = dir.join("Disc.iso");
        std::fs::write(&orphan_iso, vec![0u8; 8192]).unwrap();
        std::fs::write(&orphan_cue, "FILE \"disc.ISO\" BINARY\n  TRACK 01 MODE1/2048\n").unwrap();
        assert!(profile_for_path(&orphan_iso).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
