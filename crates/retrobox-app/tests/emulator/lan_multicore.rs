use super::*;

// Original two-port test cartridges generated entirely in memory.
fn snes_input_cart() -> Vec<u8> {
    let mut rom = vec![0; 32768];
    let code = [
        0x78, 0xa9, 1, 0x8d, 0, 0x42, // SEI, enable automatic controller reads
        0xad, 0x19, 0x42, 0x18, 0x65, 0, 0x85, 0, // accumulate 1P high byte
        0xad, 0x1b, 0x42, 0x18, 0x65, 1, 0x85, 1, // accumulate 2P high byte
        0x80, 0xee,
    ];
    rom[..code.len()].copy_from_slice(&code);
    rom[0x7fc0..0x7fd5].copy_from_slice(b"RETROBOX TWO PAD TEST");
    rom[0x7fd5..0x7fda].copy_from_slice(&[0x20, 0, 5, 0, 1]);
    rom[0x7ffc..0x7ffe].copy_from_slice(&[0, 0x80]);
    let sum = rom.iter().fold(510u16, |v, &x| v.wrapping_add(x as u16));
    rom[0x7fdc..0x7fde].copy_from_slice(&(!sum).to_le_bytes());
    rom[0x7fde..0x7fe0].copy_from_slice(&sum.to_le_bytes());
    rom
}

fn pce_input_cart() -> Vec<u8> {
    let mut rom = vec![0; 32768];
    let code = [
        0x78, 0xd4, 0xa9, 0xff, 0x53, 1, 0xa9, 0xf8, 0x53, 2, // map I/O and RAM
        0xa9, 3, 0x8d, 0, 0x10, 0xa9, 1, 0x8d, 0, 0x10, // reset multitap
        0xad, 0, 0x10, 0x18, 0x65, 0, 0x85, 0, // accumulate 1P
        0x9c, 0, 0x10, 0xa9, 1, 0x8d, 0, 0x10, // advance
        0xad, 0, 0x10, 0x18, 0x65, 1, 0x85, 1, // accumulate 2P
        0x4c, 0x0a, 0xe0,
    ];
    rom[..code.len()].copy_from_slice(&code);
    rom[0x1ffe..0x2000].copy_from_slice(&[0, 0xe0]);
    rom
}
fn atari_input_cart() -> Vec<u8> {
    let mut rom = vec![0; 4096];
    let code = [
        0x78, 0xd8, 0xa9, 2, 0x85, 0, 0x85, 2, 0x85, 2, 0x85, 2, 0xa9, 0, 0x85, 0, 0xa2, 255, 0x85,
        2, 0xca, 0xd0, 0xfb, 0xad, 0x80, 2, 0x18, 0x65, 0x80, 0x85, 0x80, 0x4c, 2, 0xf0,
    ];
    rom[..code.len()].copy_from_slice(&code);
    rom[4092..4094].copy_from_slice(&[0, 0xf0]);
    rom
}

// A second cartridge exercises the video registers. A third integrates a
// rolling checksum of both players in work RAM across the entire run.
fn variants(ext: &str, base: Vec<u8>) -> [Vec<u8>; 3] {
    let mut video = base.clone();
    let mut mix = base.clone();
    for (rom, graphics) in [(&mut video, true), (&mut mix, false)] {
        let (offset, zp, jump): (usize, u8, &[u8]) = match ext {
            "sfc" => (22, 0, &[0x4c, 6, 0x80]),
            "pce" => (44, 0, &[0x4c, 10, 0xe0]),
            "a26" => (31, 0x80, &[0x4c, 2, 0xf0]),
            _ => unreachable!(),
        };
        assert_eq!(rom[offset], if ext == "sfc" { 0x80 } else { 0x4c });
        let mut code = if graphics {
            match ext {
                // Brightness, palette data, and background colour respectively.
                "sfc" => vec![0x45, 0, 0x29, 0x0f, 0x8d, 0, 0x21],
                "pce" => vec![0x45, 0, 0x8d, 4, 4, 0x8d, 5, 4],
                _ => vec![0x85, 9],
            }
        } else {
            vec![0x26, zp + 2, 0x45, zp + 2, 0x65, zp, 0x85, zp + 2]
        };
        code.extend_from_slice(jump);
        rom[offset..offset + code.len()].copy_from_slice(&code);
        if ext == "sfc" {
            rom[0x7fdc..0x7fe0].fill(0);
            let sum = rom.iter().fold(510u16, |v, &x| v.wrapping_add(x as u16));
            rom[0x7fdc..0x7fde].copy_from_slice(&(!sum).to_le_bytes());
            rom[0x7fde..0x7fe0].copy_from_slice(&sum.to_le_bytes());
        }
    }
    [base, video, mix]
}

#[test]
#[ignore = "requires Snes9x, Mednafen PCE and Stella 2014; long deterministic probe"]
fn multicore_three_samples_100k() {
    let dir = TempDirGuard::new("lan-multicore");
    for (ext, base) in [
        ("sfc", snes_input_cart()),
        ("pce", pce_input_cart()),
        ("a26", atari_input_cart()),
    ] {
        for (i, sample) in variants(ext, base).into_iter().enumerate() {
            let path = dir.path().join(format!("case{i}.{ext}"));
            std::fs::write(&path, sample).unwrap();
            let mut cfg = ProbeConfig::for_rom(env!("CARGO_BIN_EXE_retrobox").into(), path);
            cfg.switch_control = i == 0;
            run_dual_process_probe(&cfg).unwrap();
        }
    }
}

fn check_ports(ext: &str, rom: Vec<u8>) {
    let dir = TempDirGuard::new(ext);
    let path = dir.path().join(format!("input.{ext}"));
    std::fs::write(&path, rom).unwrap();
    let mut cfg = ProbeConfig::for_rom(env!("CARGO_BIN_EXE_retrobox").into(), path);
    cfg.frames = 120;
    cfg.runs = 1;
    cfg.switch_control = false;
    run_dual_process_probe(&cfg).expect("matching inputs must stay in sync");
    for port in 0..2 {
        cfg.fault_injection_b = Some((17, port, retrobox_app::netplay_probe::BTN_RIGHT));
        let err = run_dual_process_probe(&cfg).expect_err("input change must affect the core");
        eprintln!("TEST {ext} port {port} {err}");
        assert_eq!(
            err.localization.unwrap().point,
            DivergencePoint::MatchFrame(17)
        );
    }
}

#[test]
#[ignore = "requires Snes9x"]
fn snes_two_ports() {
    check_ports("sfc", snes_input_cart());
}

#[test]
#[ignore = "requires Mednafen PCE"]
fn pce_two_ports() {
    check_ports("pce", pce_input_cart());
}

#[test]
#[ignore = "requires Stella"]
fn atari_two_ports() {
    check_ports("a26", atari_input_cart());
}

#[test]
#[ignore = "requires Snes9x"]
fn snes_lobby() {
    exercise_host_lobby("sfc", snes_input_cart());
    exercise_guest_lobby("sfc", snes_input_cart());
}

#[test]
#[ignore = "requires Mednafen PCE"]
fn pce_lobby() {
    exercise_host_lobby("pce", pce_input_cart());
    exercise_guest_lobby("pce", pce_input_cart());
}

#[test]
#[ignore = "requires Stella 2014"]
fn atari_lobby() {
    exercise_host_lobby("a26", atari_input_cart());
    exercise_guest_lobby("a26", atari_input_cart());
}

#[test]
fn only_supported_single_cartridges_select_lan_cores() {
    use retrobox_domain::netplay::cartridge_profile;
    for (file, id) in [
        ("game.nes", "nes"),
        ("game.SFC", "snes"),
        ("game.smc", "snes"),
        ("game.MD", "megadrive"),
        ("game.gen", "megadrive"),
        ("game.pce", "pce"),
        ("game.A26", "atari2600"),
    ] {
        let p = cartridge_profile(Path::new(file)).unwrap();
        assert_eq!(p.platform, id);
        assert_eq!(p.max_players, 2);
        assert_eq!(p.checkpoint_interval, 60);
    }
    for file in [
        "game.sms", "game.gg", "game.bin", "game.fds", "game.cue", "game.zip", "game.gba",
    ] {
        assert!(cartridge_profile(Path::new(file)).is_none());
    }
}

// Original 68000 loop. All three variants poll both pads with TH high.
fn md_input_cart(variant: u8) -> Vec<u8> {
    let mut rom = vec![0u8; 65536];
    rom[..8].copy_from_slice(&[0, 0xff, 0xff, 0, 0, 0, 2, 0]);
    rom[0x100..0x200].fill(b' ');
    rom[0x100..0x110].copy_from_slice(b"SEGA MEGA DRIVE ");
    rom[0x190] = b'J';
    rom[0x1a0..0x1b0]
        .copy_from_slice(&[0, 0, 0, 0, 0, 0, 255, 255, 0, 255, 0, 0, 0, 255, 255, 255]);
    rom[0x1f0] = b'U';
    let mut code = vec![0x46, 0xfc, 0x27, 0, 0x41, 0xf9, 0, 0xa1, 0, 3];
    for offset in [6, 8, 0, 2] {
        code.extend([0x11, 0x7c, 0, 0x40, 0, offset]);
    }
    if variant == 2 {
        // Request the sound bus, release reset and select FM algorithm 5.
        for reg in [0x11, 0x12] {
            code.extend([0x33, 0xfc, 1, 0, 0, 0xa1, reg, 0]);
        }
        for (reg, value) in [(0xb0, 5), (0x30, 0x31)] {
            for (port, byte) in [(0, reg), (1, value)] {
                code.extend([0x13, 0xfc, 0, byte, 0, 0xa0, 0x40, port]);
            }
        }
    }
    let start = code.len();
    code.extend([0xd0, 0x10, 0xd2, 0x28, 0, 2]);
    if variant == 1 {
        // Accumulate both players in work RAM.
        code.extend([0xd1, 0x39, 0, 0xff, 0, 0, 0xd3, 0x39, 0, 0xff, 0, 1]);
    }
    code.extend([0x60, (start as isize - code.len() as isize - 2) as u8]);
    rom[0x200..0x200 + code.len()].copy_from_slice(&code);
    let sum = rom[0x200..].chunks_exact(2).fold(0u16, |sum, w| {
        sum.wrapping_add(u16::from_be_bytes([w[0], w[1]]))
    });
    rom[0x18e..0x190].copy_from_slice(&sum.to_be_bytes());
    rom
}

#[test]
#[ignore = "requires Genesis Plus GX 51348f6"]
fn md_two_ports() {
    check_ports("md", md_input_cart(0));
}

#[test]
#[ignore = "requires Genesis Plus GX 51348f6"]
fn md_lobby() {
    exercise_host_lobby("md", md_input_cart(1));
    exercise_guest_lobby("gen", md_input_cart(0));
}

#[test]
#[ignore = "requires Genesis Plus GX 51348f6; long deterministic probe"]
fn md_three_samples_100k() {
    let dir = TempDirGuard::new("lan-md");
    for i in 0..3 {
        let path = dir.path().join(format!("md{i}.md"));
        std::fs::write(&path, md_input_cart(i)).unwrap();
        let mut cfg = ProbeConfig::for_rom(env!("CARGO_BIN_EXE_retrobox").into(), path);
        cfg.switch_control = i == 0;
        run_dual_process_probe(&cfg).unwrap();
    }
}

fn cps_sample(set: &str) -> PathBuf {
    let dir = PathBuf::from(std::env::var_os("RETROBOX_CPS_DIR").expect("set RETROBOX_CPS_DIR"));
    ["7z", "zip"]
        .iter()
        .map(|ext| dir.join(format!("{set}.{ext}")))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("missing {set} archive"))
}

#[test]
#[ignore = "requires RETROBOX_CPS_DIR with standalone sf2 and sfa2 archives and FBNeo b59dfea"]
fn fbneo_cps_lobby() {
    for set in ["sf2", "sfa2"] {
        let path = cps_sample(set);
        let bytes = std::fs::read(&path).unwrap();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        exercise_host_file(name.clone(), bytes.clone());
        exercise_guest_file(name, bytes);
    }
}

#[test]
#[ignore = "requires RETROBOX_CPS_DIR with CPS1/CPS2 archives and FBNeo b59dfea"]
fn fbneo_cps_two_ports() {
    for set in retrobox_domain::netplay::LAN_CPS_SETS {
        let mut cfg = ProbeConfig::for_rom(env!("CARGO_BIN_EXE_retrobox").into(), cps_sample(set));
        cfg.frames = 720;
        cfg.runs = 1;
        cfg.switch_control = false;
        run_dual_process_probe(&cfg).unwrap();
        for port in 0..2 {
            use retrobox_app::netplay_probe::{BTN_B, BTN_RIGHT};
            cfg.fault_injection_b = Some((568, port, BTN_RIGHT | BTN_B));
            let err = run_dual_process_probe(&cfg).expect_err("pad must affect game");
            assert_eq!(
                err.localization.unwrap().point,
                DivergencePoint::MatchFrame(568),
                "{set} {port}"
            );
        }
    }
}

#[test]
#[ignore = "requires RETROBOX_CPS_DIR with sf2, dino, sfa2 and FBNeo b59dfea"]
fn fbneo_cps_three_samples_100k() {
    for set in ["sf2", "sfa2", "dino"] {
        let mut cfg = ProbeConfig::for_rom(env!("CARGO_BIN_EXE_retrobox").into(), cps_sample(set));
        cfg.switch_control = set != "dino";
        run_dual_process_probe(&cfg).unwrap();
    }
}

#[test]
fn arcade_archives_allow_driver_names_beyond_verified_sets() {
    use retrobox_domain::netplay::{lan_game_profile, LAN_CPS_SETS};
    for set in LAN_CPS_SETS {
        for ext in ["ZIP", "7z"] {
            let profile = lan_game_profile(Path::new(&format!("{set}.{ext}"))).unwrap();
            assert_eq!(profile.core_stem, "fbneo_libretro");
            assert_eq!(profile.max_players, 2);
        }
    }
    for file in ["kof97hack.7z", "sf2j.zip", "1942.zip", "mslug3.7z"] {
        assert!(lan_game_profile(Path::new(file)).is_some());
    }
    for file in [
        "Bad Name.zip",
        "sf2.zip.7z",
        "neogeo.zip",
        "dino.rar",
        "bios.zip",
        "sf2.7z.bak",
    ] {
        assert!(lan_game_profile(Path::new(file)).is_none());
    }
}

fn arcade_sample(set: &str) -> PathBuf {
    let dir =
        PathBuf::from(std::env::var_os("RETROBOX_ARCADE_DIR").expect("set RETROBOX_ARCADE_DIR"));
    ["zip", "7z"]
        .iter()
        .map(|ext| dir.join(format!("{set}.{ext}")))
        .find(|p| p.is_file() && retrobox_domain::netplay::lan_arcade_set(p).is_some())
        .unwrap_or_else(|| panic!("missing archive for {set}"))
}

pub(super) fn stage_test_bios(path: &Path) {
    use retrobox_domain::netplay::{lan_arcade_set, neo_geo_bios, LAN_NEO_GEO_SETS};
    let dep = match lan_arcade_set(path).as_deref() {
        Some("mpatrolut") => Some("mpatrol"),
        Some("bonzeadv") => Some("cchip"),
        Some("kov") => Some("pgm"),
        _ => None,
    };
    if let Some(name) = dep {
        let folder = PathBuf::from(std::env::var_os("RETROBOX_ARCADE_DIR").unwrap());
        let src = ["zip", "7z"]
            .iter()
            .map(|ext| folder.join(format!("{name}.{ext}")))
            .find(|p| p.is_file())
            .unwrap();
        std::fs::copy(&src, path.with_file_name(src.file_name().unwrap())).unwrap();
    }
    if let Some(set) = lan_arcade_set(path)
        .as_deref()
        .filter(|s| LAN_NEO_GEO_SETS.contains(s) || *s == "mslug3")
    {
        let bios = neo_geo_bios(&arcade_sample(set)).unwrap();
        std::fs::copy(&bios, path.with_file_name(bios.file_name().unwrap())).unwrap();
    }
}

#[test]
#[ignore = "requires RETROBOX_ARCADE_DIR with mslug, neogeo BIOS and snowbros"]
fn neo_geo_and_mame_lobby() {
    for set in ["mslug", "snowbros"] {
        let path = arcade_sample(set);
        let bytes = std::fs::read(&path).unwrap();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        exercise_host_file(name.clone(), bytes.clone());
        exercise_guest_file(name, bytes);
    }
}

#[test]
#[ignore = "requires RETROBOX_ARCADE_DIR with all verified Neo Geo and MAME sets"]
fn neo_geo_and_mame_inputs() {
    use retrobox_domain::netplay::{LAN_MAME_SETS, LAN_NEO_GEO_SETS};
    for &set in LAN_NEO_GEO_SETS.iter().chain(LAN_MAME_SETS) {
        check_arcade_ports(set, None);
    }
}

#[test]
#[ignore = "requires RETROBOX_ARCADE_DIR with 1944, mslug3, Neo Geo BIOS and arcade cores"]
fn open_arcade_inputs() {
    use retrobox_domain::netplay::ArcadeRoute;
    check_arcade_ports("1944", Some(ArcadeRoute::FbNeo));
    check_arcade_ports("1944", Some(ArcadeRoute::Mame));
    check_arcade_ports("mslug3", Some(ArcadeRoute::NeoGeo));
}

fn check_arcade_ports(set: &str, route: Option<retrobox_domain::netplay::ArcadeRoute>) {
    use retrobox_app::netplay_probe::{BTN_B, BTN_RIGHT, BTN_SELECT, BTN_START};
    let path = arcade_sample(set);
    let fingerprint = retrobox_app::netplay_session::inspect_lan_game_with_route(
        Path::new(env!("CARGO_BIN_EXE_retrobox")),
        &path,
        &std::fs::read(&path).unwrap(),
        route,
    )
    .unwrap();
    eprintln!(
        "checking {set} {} {}",
        fingerprint.core_version, fingerprint.fps_milli
    );
    assert_eq!(fingerprint.arcade_set(), Some(set));
    assert!(retrobox_netplay::compat::compare_fingerprints(&fingerprint, &fingerprint).compatible);
    let mut outputs = Vec::new();
    for changed in [None, Some(0), Some(1)] {
        let iso = LanIsolationConfig::create_under_temp(&format!("arcade-input-{set}"), 2).unwrap();
        let remote = Remote::start_netplay_with_files(
            Path::new(env!("CARGO_BIN_EXE_retrobox")),
            &path,
            &iso,
            "arcade",
            DisplayOptions::default(),
            None,
            fingerprint.arcade_route(),
            fingerprint.arcade_files().is_some(),
        )
        .unwrap();
        for _ in 0..2 {
            remote.netplay_warmup_step(false).unwrap();
        }
        remote.begin_netplay_match().unwrap();
        for frame in 0..568 {
            let btn = match frame {
                220..=229 | 260..=269 | 300..=309 | 340..=349 => BTN_SELECT,
                380..=389 | 440..=449 | 520..=529 => BTN_START,
                _ => 0,
            };
            let pad = NetplayPortInput::from_buttons(btn);
            remote
                .step_netplay_frame(
                    frame,
                    1,
                    &[pad, pad, Default::default(), Default::default()],
                    false,
                )
                .unwrap();
        }
        let before = remote.digest().unwrap();
        let mut ports = [NetplayPortInput::default(); 4];
        if let Some(p) = changed {
            ports[p] = NetplayPortInput::from_buttons(BTN_RIGHT | BTN_B);
        }
        remote.step_netplay_frame(568, 1, &ports, false).unwrap();
        let after = remote.digest().unwrap();
        remote.shutdown_and_wait();
        iso.cleanup().unwrap();
        assert!(before.supported && after.supported);
        outputs.push((before, after));
    }
    for port in 1..=2 {
        assert!(
            digests_equal(&outputs[0].0, &outputs[port].0),
            "{set} baseline"
        );
        assert!(
            !digests_equal(&outputs[0].1, &outputs[port].1),
            "{set} {port}P"
        );
    }
}

#[test]
#[ignore = "requires RETROBOX_ARCADE_DIR and both arcade cores"]
fn neo_geo_and_mame_100k() {
    for set in [
        "mslug", "mslug2", "kof97", "snowbros", "ssriders", "gunbird",
    ] {
        let mut cfg =
            ProbeConfig::for_rom(env!("CARGO_BIN_EXE_retrobox").into(), arcade_sample(set));
        cfg.switch_control = matches!(set, "mslug" | "snowbros");
        run_dual_process_probe(&cfg).unwrap();
    }
}

#[test]
fn arcade_core_selection_depends_on_the_verified_set() {
    use retrobox_domain::netplay::*;
    for &set in LAN_NEO_GEO_SETS.iter().chain(LAN_MAME_SETS) {
        let path = PathBuf::from(format!("{}.ZIP", set.to_ascii_uppercase()));
        let profile = lan_game_profile(&path).unwrap();
        let mame = LAN_MAME_SETS.contains(&set);
        assert_eq!(
            profile.core_stem,
            if mame {
                LAN_MAME_STEM
            } else {
                "fbneo_libretro"
            }
        );
        assert_eq!(lan_arcade_set(&path).as_deref(), Some(set));
        assert_eq!(profile.max_players, 2);
    }
    assert_eq!(arcade_fps_milli("snowbros"), Some(57_500));
    assert_eq!(arcade_fps_milli("kof97"), Some(59_180));
    assert_eq!(arcade_fps_milli("mk2"), Some(53_205));
    assert_eq!(arcade_fps_milli("unverified"), None);
}

#[test]
#[ignore = "requires RETROBOX_ARCADE_DIR and local arcade cores"]
fn open_arcade_probe() {
    use retrobox_app::netplay_session::inspect_lan_game_with_route;
    use retrobox_domain::netplay::ArcadeRoute;
    let exe = Path::new(env!("CARGO_BIN_EXE_retrobox"));
    let sets = std::env::var("RETROBOX_PROBE_SETS").unwrap_or_else(|_| "1944,mslug3,contra".into());
    let mut failures = Vec::new();
    for set in sets.split(',') {
        let path = arcade_sample(set);
        let bytes = std::fs::read(&path).unwrap();
        let force = std::env::var_os("RETROBOX_PROBE_MAME").map(|_| ArcadeRoute::Mame);
        let result = inspect_lan_game_with_route(exe, &path, &bytes, force);
        let host = match result {
            Ok(fp) => fp,
            Err(e) => {
                eprintln!("PROBE {set} failed {e}");
                failures.push(set);
                continue;
            }
        };
        let route = host.arcade_route().unwrap();
        let guest = inspect_lan_game_with_route(exe, &path, &bytes, Some(route)).unwrap();
        assert!(retrobox_netplay::compat::compare_fingerprints(&host, &guest).compatible);
        eprintln!(
            "PROBE {set} {route:?} {} dependencies={}",
            host.fps_milli,
            host.arcade_files().is_some()
        );
        if set == "mslug3" {
            assert_eq!(route, ArcadeRoute::NeoGeo);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
#[ignore = "requires RETROBOX_ARCADE_DIR with 1944, mslug3, Neo Geo BIOS and arcade cores"]
fn open_arcade_lobby() {
    use retrobox_domain::netplay::ArcadeRoute;
    for (set, route) in [
        ("1944", ArcadeRoute::FbNeo),
        ("1944", ArcadeRoute::Mame),
        ("mslug3", ArcadeRoute::NeoGeo),
    ] {
        let path = arcade_sample(set);
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let bytes = std::fs::read(path).unwrap();
        exercise_host_route(name.clone(), bytes.clone(), Some(route));
        exercise_guest_route(name, bytes, Some(route));
    }
}

#[test]
#[ignore = "requires FBNeo and MAME 2003-Plus cores"]
fn open_arcade_rejects_unloadable_archive() {
    let dir = TempDirGuard::new("invalid-arcade");
    let path = dir.path().join("rbmissinggame.zip");
    let bytes = b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
    std::fs::write(&path, bytes).unwrap();
    let err = retrobox_app::netplay_session::inspect_lan_game(
        Path::new(env!("CARGO_BIN_EXE_retrobox")),
        &path,
        bytes,
    )
    .unwrap_err();
    assert!(err.contains("FBNeo") && err.contains("MAME"), "{err}");
}

#[test]
#[ignore = "requires RETROBOX_ARCADE_DIR with mpatrolut, mpatrol, bonzeadv, cchip, kov, pgm"]
fn arcade_dependencies_lobby() {
    for set in ["mpatrolut", "bonzeadv", "kov"] {
        let path = arcade_sample(set);
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let bytes = std::fs::read(&path).unwrap();
        let fp = peer_fingerprint(&path, &bytes);
        assert!(fp.arcade_files().is_some(), "{set} must use split files");
        exercise_host_file(name.clone(), bytes.clone());
        exercise_guest_file(name, bytes);
    }
}

#[test]
#[ignore = "requires local arcade archives with dependencies, optional RETROBOX_MEDIA_SETS"]
fn arcade_media_cold_start() {
    use retrobox_app::netplay_probe::{BTN_SELECT, BTN_START};
    let sets = std::env::var("RETROBOX_MEDIA_SETS")
        .unwrap_or_else(|_| "mpatrolut,bonzeadv,kov".to_string());
    for set in sets.split(',') {
        let path = arcade_sample(set);
        let fp = peer_fingerprint(&path, &std::fs::read(&path).unwrap());
        assert!(fp.arcade_files().is_some(), "{set} has no additional media");
        let mut baseline = Vec::new();
        for run in 0..2 {
            let iso = LanIsolationConfig::create_under_temp("test-arcade-media", 2).unwrap();
            let remote = Remote::start_netplay_with_files(
                Path::new(env!("CARGO_BIN_EXE_retrobox")),
                &path,
                &iso,
                "arcade",
                DisplayOptions::default(),
                None,
                fp.arcade_route(),
                true,
            )
            .unwrap();
            let mut actual = fp.clone();
            actual.bind_arcade_files(remote.arcade_files);
            assert_eq!(actual.arcade_files(), fp.arcade_files());
            for _ in 0..2 {
                remote.netplay_warmup_step(false).unwrap();
            }
            remote.begin_netplay_match().unwrap();
            let mut checkpoints = vec![remote.digest().unwrap()];
            for frame in 0..600 {
                let mut ports = [NetplayPortInput::default(); 4];
                for (i, port) in ports.iter_mut().take(2).enumerate() {
                    *port = NetplayPortInput::from_buttons(match frame - i as i64 {
                        200..=209 | 240..=249 => BTN_SELECT,
                        320..=329 | 400..=409 => BTN_START,
                        _ => 0,
                    });
                }
                remote
                    .step_netplay_frame(frame as u64, 1, &ports, false)
                    .unwrap();
                if frame % 60 == 59 {
                    checkpoints.push(remote.digest().unwrap());
                }
            }
            remote.shutdown_and_wait();
            iso.cleanup().unwrap();
            assert!(checkpoints.iter().all(|d| d.supported && d.state_bytes > 0));
            if run == 0 {
                baseline = checkpoints;
            } else {
                for (i, (a, b)) in baseline.iter().zip(&checkpoints).enumerate() {
                    assert!(digests_equal(a, b), "{set} checkpoint {i}");
                }
            }
        }
    }
}
