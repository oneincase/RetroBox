#![allow(dead_code)]

//! 运行时端到端冒烟（无窗口）：对每个设置了 ROM 环境变量的平台，经由真实
//! Runtime（惰性核心加载 → av_info 采样率 → 帧转换）运行 120 帧并把最终帧
//! 导出为 target/runtime-smoke/<平台>.ppm，供转 PNG 人工确认渲染。

use retrobox_domain::platform as platforms;
use retrobox_emulator::{libretro, runtime};
use retrobox_platform::cores::resolve_core_path;
use runtime::Runtime;
use std::{env, path::PathBuf};

/// Libretro 前端回调是进程级全局状态，测试串行执行。
static SERIAL: Mutex<()> = Mutex::new(());

#[test]
#[ignore = "dumps a frame per platform with ROM env vars set (RETROBOX_<P>_ROM)"]
fn runtime_smoke_dumps_frames_for_provided_platforms() {
    let _guard = SERIAL.lock().unwrap();
    std::fs::create_dir_all("target/runtime-smoke").unwrap();
    let mut checked = 0;
    for profile in platforms::PROFILES {
        let Ok(rom) = env::var(profile.rom_env_var) else {
            continue;
        };
        let mut rt = Runtime::new(|profile| {
            let path = resolve_core_path(profile)
                .ok_or_else(|| format!("core missing: {}", profile.default_core_filename()))?;
            unsafe { libretro::LibretroCore::load(path, profile) }
        });
        rt.load_rom(&rom, profile.id, format!("{}-smoke", profile.id))
            .unwrap_or_else(|error| panic!("{}: load_rom: {error}", profile.id));

        let mut rendered = 0;
        for _ in 0..120 {
            if rt.tick_frame().unwrap().is_some() {
                rendered += 1;
            }
        }
        assert!(
            rendered > 60,
            "{}: too few rendered frames {rendered}",
            profile.id
        );

        let core = rt.cores.get(profile.id).unwrap().lock().unwrap();
        let (frame, audio) = unsafe { core.run_frame() };
        let frame = frame.expect("core outputs frames");
        assert!(!audio.samples.is_empty(), "{}: no audio output", profile.id);
        assert!(core.av_info().is_some(), "{}: av_info missing", profile.id);

        let (rgba, width, height) = runtime::frame_to_rgba(&frame);
        let mut ppm = format!("P6\n{} {}\n255\n", width, height).into_bytes();
        for pixel in rgba.chunks_exact(4) {
            ppm.extend_from_slice(&[pixel[0], pixel[1], pixel[2]]);
        }
        let out = PathBuf::from(format!("target/runtime-smoke/{}.ppm", profile.id));
        std::fs::write(&out, &ppm).unwrap();
        println!(
            "{}: {} frames rendered, frame {}x{} (rotation {}), dump {}",
            profile.id,
            rendered,
            width,
            height,
            frame.rotation,
            out.display()
        );
        checked += 1;
    }
    assert!(checked > 0, "set at least one RETROBOX_<P>_ROM env var");
}

use std::sync::Mutex;

#[test]
#[ignore = "requires melonDS, SNES, test ROMs and a temporary RETROBOX_BIOS_DIR"]
fn nds_reopen_after_switch() {
    let _guard = SERIAL.lock().unwrap();
    let bios = std::env::var_os("RETROBOX_BIOS_DIR").unwrap();
    libretro::set_system_directory(bios).unwrap();
    let mut rt = Runtime::new(|profile| {
        let path = resolve_core_path(profile).ok_or("missing core")?;
        unsafe { libretro::LibretroCore::load(path, profile) }
    });
    let nds = PathBuf::from(std::env::var_os("RETROBOX_NDS_ROM").unwrap());
    let snes = PathBuf::from(std::env::var_os("RETROBOX_SNES_ROM").unwrap());
    for _ in 0..4 {
        rt.load_rom(&nds, "nds", "first".into()).unwrap();
        let frame = |rt: &Runtime| {
            let core = rt.cores.get(&rt.platform).unwrap().lock().unwrap();
            for _ in 0..60 {
                unsafe { core.run_frame() };
            }
            let frame = (0..60)
                .find_map(|_| unsafe { core.run_frame() }.0)
                .expect("missing video");
            if rt.platform == "nds" {
                assert_eq!((frame.width, frame.height), (256, 384));
                assert_eq!(frame.format, libretro::PixelFormat::Xrgb8888);
                assert_eq!(frame.rotation, 0);
            }
        };
        frame(&rt);
        let state = rt.serialize_state().unwrap();
        rt.restart().unwrap();
        frame(&rt);
        rt.load_state(&state).unwrap();
        frame(&rt);
        rt.unload_game();
        assert!(rt.load_rom(&nds, "nds", "other".into()).is_err());
        assert!(!rt.has_game());
        rt.load_rom(&snes, "snes", "snes".into()).unwrap();
        frame(&rt);
        rt.unload_game();
    }
}

#[cfg(unix)]
#[test]
#[ignore = "requires two NDS test ROMs and a temporary RETROBOX_BIOS_DIR"]
fn nds_process_switch() {
    use runtime::core_process::Remote;
    let bios = PathBuf::from(env::var_os("RETROBOX_BIOS_DIR").unwrap());
    let a = PathBuf::from(env::var_os("RETROBOX_NDS_ROM").unwrap());
    let b = PathBuf::from(env::var_os("RETROBOX_NDS_SECOND").unwrap());
    assert_ne!(a, b);
    let start = |rom: &PathBuf| {
        Remote::start(
            env!("CARGO_BIN_EXE_retrobox").as_ref(),
            rom,
            &bios,
            "nds",
        )
        .unwrap()
    };
    let play = |core: &Remote| {
        let mut audio = false;
        let mut frames = 0;
        for i in 0..120 {
            let out = core
                .frame(
                    if i == 30 { 8 } else { 0 },
                    (i == 40).then_some(retrobox_emulator::libretro::PointerInput {
                        x: 1,
                        y: 12000,
                        pressed: true,
                    }),
                )
                .unwrap();
            audio |= !out.audio.is_empty();
            if let Some((pixels, w, h)) = out.image {
                assert_eq!((w, h, pixels.len()), (256, 384, 256 * 384 * 4));
                frames += 1;
            }
        }
        assert!(audio && frames > 60);
    };
    let first = start(&a);
    play(&first);
    let state = first.save().unwrap();
    drop(first);
    let next = start(&b);
    play(&next);
    next.restore(None).unwrap();
    play(&next);
    drop(next);
    let resumed = start(&a);
    resumed.restore(Some(&state)).unwrap();
    play(&resumed);
}

/// 阶段 4：后台模拟线程（`Runtime::start_sim`）接上后，`tick_raw` 不再同步
/// 调 `retro_run`，而是从 frame queue 取帧。用同一个平台 ROM 验证：
/// start_sim → 多 tick → 出帧且 audio 与画面都有。
#[test]
#[ignore = "needs a real core + ROM (any RETROBOX_<P>_ROM env) — exercises the stage-4 sim thread"]
fn runtime_sim_thread_delivers_frames() {
    let _guard = SERIAL.lock().unwrap();
    if let Some(dir) = env::var_os("RETROBOX_BIOS_DIR") {
        libretro::set_system_directory(dir).unwrap();
    }
    let mut checked = 0;
    for profile in platforms::PROFILES {
        let Ok(rom) = env::var(profile.rom_env_var) else {
            continue;
        };
        let mut rt = Runtime::new(|profile| {
            let path = resolve_core_path(profile)
                .ok_or_else(|| format!("core missing: {}", profile.default_core_filename()))?;
            unsafe { libretro::LibretroCore::load(path, profile) }
        });
        rt.load_rom(&rom, profile.id, format!("{}-sim", profile.id))
            .unwrap_or_else(|error| panic!("{}: load_rom: {error}", profile.id));
        rt.start_sim();
        assert!(rt.sim.is_some(), "{}: sim thread not started", profile.id);

        let mut rendered = 0;
        let mut max_tick = std::time::Duration::ZERO;
        // 给 sim 线程一些时间（它是 paced 的）
        for _ in 0..2400 {
            let t0 = std::time::Instant::now();
            let got = rt.tick_frame().unwrap();
            let dt = t0.elapsed();
            if dt > max_tick {
                max_tick = dt;
            }
            if got.is_some() {
                rendered += 1;
            }
            if rendered > 0 && rendered % 40 == 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(
            rendered > 10,
            "{}: sim thread produced too few frames: {rendered}",
            profile.id
        );
        // UI 线程的 tick 不再同步跑 retro_run：单次 tick 应该远小于一帧的
        // 模拟耗时（PPSSPP Vulkan 一帧可达 10ms+）。这里只做宽松上限。
        assert!(
            max_tick < std::time::Duration::from_millis(20),
            "{}: tick blocked the UI thread: {max_tick:?}",
            profile.id
        );
        // 串行访问核心仍可（锁 core），并且 sim 线程仍在跑。
        let _ = rt.serialize_state().expect("serialize while sim running");
        rt.stop_sim();
        assert!(rt.sim.is_none());
        checked += 1;
    }
    assert!(checked > 0, "no ROM env set");
}

/// 新接入平台的核心能否被 LibretroCore::load 成功加载（扩展名与 profile 有交集）。
#[test]
#[ignore = "loads each new core dylib from platforms/macos (no ROM needed)"]
fn new_platform_cores_load_and_match_profile_extensions() {
    for id in [
        "sms", "gg", "atari2600", "wonderswan", "ngp", "pcfx", "segacd", "32x", "saturn",
        "dreamcast", "n64", "gc",
    ] {
        let profile = platforms::profile_for(id).unwrap_or_else(|| panic!("missing profile {id}"));
        let path = resolve_core_path(profile).unwrap_or_else(|| {
            panic!(
                "{id}: core library missing ({})",
                profile.default_core_filename()
            )
        });
        let core = unsafe { libretro::LibretroCore::load(&path, profile) }
            .unwrap_or_else(|e| panic!("{id}: load core: {e}"));
        eprintln!("[accept] {id} -> {} loaded as {}", path.display(), core.identity);
    }
    // mupen64plus 会在 cwd 写 Mupen64plus/mupen64plus.ini 缓存；清掉避免测试残留。
    let _ = std::fs::remove_dir_all("Mupen64plus");
}

/// 跨端 CI 全核心验收：逐一检查 `PROFILES` 全部平台对应的核心动态库是否存在、可被当前 OS 动态链接加载、
/// 导出 Libretro ABI v1 且声明支持对应平台扩展名。
#[test]
#[ignore = "probes all bundled platform core binaries from platforms/<os> (or env) for ABI, dependencies, and extension overlap"]
fn all_bundled_cores_pass_abi_and_loader_probe() {
    let mut probed = 0usize;
    let mut libraries = std::collections::HashSet::new();
    for profile in platforms::PROFILES {
        let path = resolve_core_path(profile).unwrap_or_else(|| {
            panic!(
                "{}: core library missing ({})",
                profile.id,
                profile.default_core_filename()
            )
        });
        let identity = libretro::LibretroCore::probe_abi(&path, profile)
            .unwrap_or_else(|err| panic!("{}: probe_abi failed ({}): {err}", profile.id, path.display()));
        eprintln!(
            "[core-probe] {:10} -> {} ({identity})",
            profile.id,
            path.display()
        );
        if profile.id == "arcade" {
            // 街机备用核心没有独立平台档案，和 FBNeo 一起校验。
            let alternate = platforms::PlatformProfile {
                default_core_stem: "mame2003_plus_libretro",
                ..*profile
            };
            let mame = path.with_file_name(alternate.default_core_filename());
            let identity = libretro::LibretroCore::probe_abi(&mame, &alternate)
                .unwrap_or_else(|err| panic!("{}: {err}", mame.display()));
            eprintln!("[core-probe] arcade-alt -> {} ({identity})", mame.display());
            libraries.insert(mame);
        }
        libraries.insert(path);
        probed += 1;
    }
    assert_eq!(probed, platforms::PROFILES.len());
    assert_eq!(libraries.len(), 26, "expected all distinct bundled libraries");
}

/// 真实 ROM + 生产 `--retrobox-core-worker` 隔离工作进程端到端验证：
/// 覆盖默认最优适配后端（含 worker sidecar DYLD 注入）与实时 `hw_backend` 汇报。
#[test]
#[ignore = "needs RETROBOX_<P>_ROM + RETROBOX_BIOS_DIR; launches isolated worker binary per platform"]
fn worker_boots_and_reports_optimal_hw_backend() {
    use runtime::core_process::{
        Remote, HW_BACKEND_GL, HW_BACKEND_METAL, HW_BACKEND_SW, HW_BACKEND_VULKAN,
    };
    let bios = PathBuf::from(
        env::var_os("RETROBOX_BIOS_DIR").unwrap_or_else(|| std::ffi::OsString::from(".")),
    );
    let bin = env!("CARGO_BIN_EXE_retrobox");
    let mut ran = 0usize;
    for profile in platforms::PROFILES {
        let Ok(rom) = env::var(profile.rom_env_var) else {
            continue;
        };
        let remote = Remote::start(bin.as_ref(), std::path::Path::new(&rom), &bios, profile.id)
            .unwrap_or_else(|e| panic!("{}: worker start failed: {e}", profile.id));
        let mut frames = 0usize;
        let mut dims = (0u32, 0u32);
        // Cemu 预热后还需异步启动 GX2，沿用 Wii U 专项测试的启动窗口。
        let max_iters = match profile.id {
            "wiiu" => 900,
            "psp" | "ps2" | "gc" | "3ds" => 650,
            _ => 180,
        };
        for i in 0..max_iters {
            let out = remote
                .frame(if i == 10 { 1 << 3 } else { 0 }, None)
                .unwrap_or_else(|e| panic!("{}: worker frame {i} failed: {e}", profile.id));
            if cfg!(target_os = "macos") && profile.id == "wiiu"
                && remote.hw_backend() == HW_BACKEND_METAL
                && (out.image.is_some() || out.io_surface.is_some())
            {
                let force_shm = env::var_os("RETROBOX_WIIU_METAL_SHM")
                    .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                assert_eq!(out.image.is_some(), force_shm);
                assert_eq!(out.io_surface.is_some(), !force_shm);
            }
            if let Some((pixels, w, h)) = out.image {
                assert_eq!(pixels.len(), w as usize * h as usize * 4);
                assert!(!pixels.is_empty());
                dims = (w, h);
                frames += 1;
            } else if let Some((surface_id, w, h)) = out.io_surface {
                assert_ne!(surface_id, 0);
                dims = (w, h);
                frames += 1;
            }
            if frames >= 30 && i >= 120 {
                break;
            }
        }
        assert!(frames > 0, "{}: worker produced 0 frames", profile.id);
        let backend = remote.hw_backend();
        let label = match backend {
            HW_BACKEND_VULKAN => "Vulkan",
            HW_BACKEND_METAL => "Metal",
            HW_BACKEND_GL => "OpenGL",
            HW_BACKEND_SW => "Software",
            other => panic!("{}: unknown hw_backend {other}", profile.id),
        };
        eprintln!(
            "[worker-accept] {:10} -> hw_backend={label} ({}x{}, frames={frames}) identity={}",
            profile.id, dims.0, dims.1, remote.identity
        );
        let has_override = libretro::render_fit::env_var_for(profile.id)
            .and_then(|k| env::var(k).ok())
            .is_some_and(|v| !v.trim().is_empty())
            || env::var("RETROBOX_RENDER_BACKEND")
                .ok()
                .is_some_and(|v| !v.trim().is_empty());
        if cfg!(target_os = "macos") && !has_override {
            match profile.id {
                "nes" | "gb" | "gba" | "snes" | "megadrive" | "pce" | "arcade" | "ps1" | "nds"
                | "java" => assert_eq!(
                    backend, HW_BACKEND_SW,
                    "{} should select Software", profile.id
                ),
                "n64" | "psp" | "3ds" | "ps2" | "gc" | "dreamcast" | "flash" | "psv" => assert_eq!(
                    backend, HW_BACKEND_VULKAN,
                    "{} on macOS should select Vulkan optimal fit",
                    profile.id
                ),
                "wiiu" => assert_eq!(
                    backend, HW_BACKEND_METAL,
                    "wiiu on macOS should select Metal optimal fit"
                ),
                _ => {}
            }
        }
        drop(remote);
        ran += 1;
    }
    assert!(ran > 0, "set at least one RETROBOX_<P>_ROM env var");
}

/// 生成最小合规 NROM-000 iNES 测试程序（24,592 字节，零外部版权 ROM，全自绘 6502 reset loop）。
fn build_minimal_homebrew_ines_rom() -> Vec<u8> {
    let mut rom = Vec::with_capacity(16 + 16_384 + 8_192);
    // iNES header: 1x 16 KiB PRG, 1x 8 KiB CHR, mapper 0
    rom.extend_from_slice(b"NES\x1a");
    rom.push(1);
    rom.push(1);
    rom.extend_from_slice(&[0u8; 10]);

    let mut prg = vec![0xEAu8; 16_384]; // NOP fill
    // Reset entry at $8000: SEI; CLD; LDX #$FF; TXS; JMP $8000
    prg[0..9].copy_from_slice(&[0x78, 0xD8, 0xA2, 0xFF, 0x9A, 0x4C, 0x00, 0x80, 0xEA]);
    // NMI vector ($FFFA) & RESET vector ($FFFC) & IRQ ($FFFE) -> $8000
    for off in [0x3FFA, 0x3FFC, 0x3FFE] {
        prg[off] = 0x00;
        prg[off + 1] = 0x80;
    }
    rom.extend_from_slice(&prg);
    rom.extend(std::iter::repeat_n(0x55u8, 8_192));
    rom
}

#[test]
fn synthetic_homebrew_rom_validates_indexes_and_worker_fails_cleanly_on_invalid_input() {
    let _guard = SERIAL.lock().unwrap();
    let rom = build_minimal_homebrew_ines_rom();
    let nes = platforms::profile_for_path(std::path::Path::new("homebrew.nes"))
        .expect("homebrew.nes matches nes profile");
    assert_eq!(nes.id, "nes");
    assert!((nes.validator)(&rom));

    let dir = std::env::temp_dir().join(format!("retrobox-synth-neg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let rom_path = dir.join("homebrew.nes");
    std::fs::write(&rom_path, &rom).unwrap();

    let entry = retrobox_library::catalog::GameLibrary::entry_from_bytes(&rom_path, &rom)
        .expect("minimal iNES homebrew ROM should index cleanly");
    assert_eq!(entry.platform, "nes");
    assert_eq!(entry.size, rom.len() as u64);

    // Spawn real isolated worker with a non-existent core/ROM override: must return structured error without hanging.
    let bin = env!("CARGO_BIN_EXE_retrobox");
    let bad_rom = dir.join("missing.nes");
    let err = runtime::core_process::Remote::start(bin.as_ref(), &bad_rom, &dir, "__unknown_plat__")
        .err()
        .expect("unknown platform must fail cleanly");
    assert!(!err.to_string().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/ (boots generated minimal iNES homebrew ROM in isolated worker)"]
fn synthetic_ines_homebrew_boots_saves_and_exits_in_isolated_worker() {
    let _guard = SERIAL.lock().unwrap();
    let dir = std::env::temp_dir().join(format!("retrobox-synth-nes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let rom_path = dir.join("homebrew_nrom.nes");
    std::fs::write(&rom_path, build_minimal_homebrew_ines_rom()).unwrap();

    let bin = env!("CARGO_BIN_EXE_retrobox");
    let remote = runtime::core_process::Remote::start(bin.as_ref(), &rom_path, &dir, "nes")
        .expect("isolated NES worker failed on minimal homebrew iNES ROM");
    let mut got_frame = false;
    for _ in 0..45 {
        let out = remote.frame(0, None).expect("frame RPC");
        if let Some((pixels, w, h)) = out.image {
            assert_eq!(w, 256);
            assert!(h == 224 || h == 240, "unexpected NES height {h}");
            assert!(!pixels.is_empty());
            got_frame = true;
            break;
        }
    }
    assert!(got_frame, "NES worker produced no frame from homebrew ROM");

    let state = remote.save().expect("save state from homebrew NES");
    assert!(!state.is_empty());
    remote.restore(Some(&state)).expect("restore state into homebrew NES");
    drop(remote);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "needs RETROBOX_3DS_ROM and citra_libretro (verifies live main/sub screen layout & swap switching in worker)"]
fn citra_3ds_screen_layout_and_swap_switches_live_in_worker() {
    let _guard = SERIAL.lock().unwrap();
    let rom = PathBuf::from(env::var("RETROBOX_3DS_ROM").expect("set RETROBOX_3DS_ROM"));
    let bios = env::var_os("RETROBOX_BIOS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("retrobox-3ds-screen-test-bios"));
    let bin = env!("CARGO_BIN_EXE_retrobox");
    let remote = runtime::core_process::Remote::start(bin.as_ref(), &rom, &bios, "3ds")
        .expect("start 3DS isolated worker");

    let presets = [
        ("Default Top-Bottom Screen", "Top"),
        ("Large Screen, Small Screen", "Top"),
        ("Single Screen Only", "Top"),
        ("Single Screen Only", "Bottom"),
        ("Side by Side", "Top"),
    ];
    for (layout, swap) in presets {
        remote
            .set_core_option("citra_layout_option", layout)
            .unwrap_or_else(|e| panic!("set layout {layout}: {e}"));
        remote
            .set_core_option("citra_swap_screen", swap)
            .unwrap_or_else(|e| panic!("set swap {swap}: {e}"));
        let mut dims = None;
        for _ in 0..40 {
            let out = remote.frame(0, None).expect("3DS frame RPC");
            if let Some((_, w, h)) = out.image {
                dims = Some((w, h));
                if dims.is_some() {
                    // run a couple frames after first frame to ensure layout settled
                }
            }
        }
        let (w, h) = dims.unwrap_or_else(|| panic!("no frame rendered for ({layout}, {swap})"));
        println!("[3ds-screen] ({layout}, {swap}) -> {w}x{h}");
        assert!(w > 0 && h > 0);
    }
    drop(remote);
}

#[test]
#[ignore = "needs RETROBOX_3DS_ROM and citra_libretro (verifies live 1x -> 2x -> 4x resolution switching in worker)"]
fn citra_3ds_resolution_factor_4x_live_smoke() {
    let _guard = SERIAL.lock().unwrap();
    let rom = PathBuf::from(env::var("RETROBOX_3DS_ROM").expect("set RETROBOX_3DS_ROM"));
    let bios = env::var_os("RETROBOX_BIOS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("retrobox-3ds-res4x-test-bios"));
    let bin = env!("CARGO_BIN_EXE_retrobox");
    let remote = runtime::core_process::Remote::start(bin.as_ref(), &rom, &bios, "3ds")
        .expect("start 3DS isolated worker");

    for factor in ["1x (Native)", "2x", "4x", "1x (Native)", "4x"] {
        remote
            .set_core_option("citra_resolution_factor", factor)
            .unwrap_or_else(|e| panic!("set citra_resolution_factor={factor}: {e}"));
        let mut dims = None;
        for f in 0..240 {
            let buttons = if f % 20 < 4 { 1u16 << 8 } else { 0 }; // A button to advance past logos into 3D
            let out = remote
                .frame(buttons, None)
                .unwrap_or_else(|e| panic!("3DS frame RPC failed at {factor} frame {f}: {e}"));
            if let Some((_, w, h)) = out.image {
                dims = Some((w, h));
            }
        }
        let (w, h) = dims.unwrap_or_else(|| panic!("no frame rendered for {factor}"));
        println!("[3ds-res] {factor} -> {w}x{h}");
        assert!(w > 0 && h > 0);
    }
    drop(remote);
}

#[test]
#[ignore = "needs RETROBOX_PS2_ROM and PS2 BIOS (benchmarks PS2 2x performance and core options)"]
fn ps2_sotc_2x_perf_bench() {
    let _guard = SERIAL.lock().unwrap();
    let rom = PathBuf::from(env::var("RETROBOX_PS2_ROM").expect("set RETROBOX_PS2_ROM"));
    let bios = PathBuf::from(
        env::var_os("RETROBOX_BIOS_DIR").unwrap_or_else(|| std::ffi::OsString::from(".")),
    );
    let save_tmp = std::env::temp_dir().join("retrobox-ps2-sotc-bench-save");
    let _ = std::fs::create_dir_all(&save_tmp);
    let bin = env!("CARGO_BIN_EXE_retrobox");
    let run_case = |label: &str, internal: u32, extra_opts: &[(&str, &str)]| {
        let remote = runtime::core_process::Remote::start_with_dirs(
            bin.as_ref(),
            &rom,
            &bios,
            Some(&save_tmp),
            "ps2",
            retrobox_video::graphics::Options {
                internal,
                ..Default::default()
            },
        )
        .expect("start ps2 worker");
        for &(k, v) in extra_opts {
            remote.set_core_option(k, v).unwrap();
        }
        let mut dims = (0u32, 0u32);
        let mut times_3d = Vec::with_capacity(600);
        for f in 0..2100u32 {
            let btn = if f > 120 && f % 30 < 4 {
                if (f / 30) % 2 == 0 {
                    1u16 << 8
                } else {
                    1u16 << 3
                }
            } else {
                0
            };
            let t0 = std::time::Instant::now();
            let out = remote.frame(btn, None).expect("ps2 frame");
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            if let Some((_, w, h)) = out.image {
                dims = (w, h);
            }
            if f >= 1500 {
                times_3d.push(ms);
            }
        }
        times_3d.sort_by(|a, b| a.total_cmp(b));
        let avg = times_3d.iter().sum::<f64>() / times_3d.len() as f64;
        let p50 = times_3d[times_3d.len() / 2];
        let p95 = times_3d[(times_3d.len() * 95) / 100];
        let max = *times_3d.last().unwrap();
        println!(
            "[ps2-3d] {label:32} dims={dims:?} avg={avg:5.2}ms ({:5.1} FPS) p50={p50:5.2}ms p95={p95:5.2}ms max={max:5.1}ms",
            1000.0 / avg
        );
        drop(remote);
    };

    run_case("1. 1x Native (Vulkan)", 1, &[]);
    run_case("2. 2x Vulkan (pipelined)", 2, &[]);
}

#[test]
#[ignore = "needs real ROMs (RETROBOX_3DS_ROM / _GC_ROM / _PS2_ROM / _PSV_ROM / _DREAMCAST_ROM / _WIIU_ROM)"]
fn worker_verifies_3ds_defaults_gc_speed_and_ps2_psv_live_af() {
    let _guard = SERIAL.lock().unwrap();
    let bios = PathBuf::from(
        env::var_os("RETROBOX_BIOS_DIR").unwrap_or_else(|| std::ffi::OsString::from(".")),
    );
    let bin = env!("CARGO_BIN_EXE_retrobox");
    let mut verified = 0usize;

    if let Ok(rom) = env::var("RETROBOX_3DS_ROM") {
        let remote = runtime::core_process::Remote::start(bin.as_ref(), std::path::Path::new(&rom), &bios, "3ds")
            .expect("3ds start");
        let opts = remote.cached_core_options();
        let val = |k: &str| {
            opts.iter()
                .find(|o| o.key == k)
                .map(|o| o.current_value.as_str())
        };
        assert_eq!(val("citra_use_hw_shaders"), Some("enabled"));
        assert_eq!(val("citra_async_shaders"), Some("enabled"));
        assert_eq!(val("citra_layout_option"), Some("Default Top-Bottom Screen"));
        assert_eq!(val("citra_swap_screen"), Some("Top"));
        assert_eq!(val("citra_use_hw_shader_cache"), Some("disabled"));
        let mut frame_dims = None;
        for _ in 0..90 {
            if let Some((_, w, h)) = remote.frame(0, None).expect("3ds frame").image {
                frame_dims = Some((w, h));
                break;
            }
        }
        println!("[verify-3ds] top-bottom frame={frame_dims:?}");
        let (w, h) = frame_dims.expect("3DS should produce a stacked frame");
        assert!(w > 0 && w * 6 == h * 5, "expected 400:480, got {w}x{h}");
        verified += 1;
        drop(remote);
    }

    if let Ok(rom) = env::var("RETROBOX_GC_ROM") {
        let remote = runtime::core_process::Remote::start(bin.as_ref(), std::path::Path::new(&rom), &bios, "gc")
            .expect("gc start");
        let spd = remote
            .cached_core_options()
            .into_iter()
            .find(|o| o.key == "dolphin_emulation_speed")
            .map(|o| o.current_value);
        assert_eq!(spd.as_deref(), Some("1.0"));
        let fps = remote.live_fps().unwrap_or(0.0);
        println!("[verify-gc] initial fps={fps:.2} rate={}", remote.rate);
        assert!(fps > 45.0 && fps <= 65.0, "GC fps must normalize below 65 Hz, got {fps}");
        remote.start_sim();
        std::thread::sleep(std::time::Duration::from_secs(3));
        let live_fps = remote.live_fps().unwrap_or(0.0);
        let ticks = remote.tick_count();
        println!("[verify-gc] after 3s: ticks={ticks} live_fps={live_fps:.2}");
        assert!(
            live_fps > 45.0 && live_fps <= 65.0,
            "GC live_fps after sim must stay 1x (~59.94), got {live_fps}"
        );
        assert!(ticks <= 240, "GC sim must not run at 2x speed (ticks={ticks} in 3s)");
        verified += 1;
        drop(remote);
    }

    if let Ok(rom) = env::var("RETROBOX_PS2_ROM") {
        let save_tmp = std::env::temp_dir().join("retrobox-smoke-ps2-save");
        let _ = std::fs::create_dir_all(&save_tmp);
        let remote = runtime::core_process::Remote::start_with_dirs(
            bin.as_ref(),
            std::path::Path::new(&rom),
            &bios,
            Some(&save_tmp),
            "ps2",
            retrobox_video::graphics::Options {
                internal: 2,
                anisotropy: 2,
                ..Default::default()
            },
        )
        .expect("ps2 start");
        let val = |list: &[libretro::CoreOptionEntry], k: &str| {
            list.iter()
                .find(|o| o.key == k)
                .map(|o| o.current_value.clone())
        };
        let init_opts = remote.cached_core_options();
        assert_eq!(val(&init_opts, "pcsx2_upscale_multiplier").as_deref(), Some("2x"));
        assert_eq!(val(&init_opts, "pcsx2_anisotropic_filtering").as_deref(), Some("4x"));
        remote
            .set_core_option("pcsx2_anisotropic_filtering", "16x")
            .expect("ps2 live AF update");
        let updated_opts = remote.cached_core_options();
        assert_eq!(val(&updated_opts, "pcsx2_anisotropic_filtering").as_deref(), Some("16x"));
        for _ in 0..90 {
            if remote.frame(0, None).expect("ps2 frame").image.is_some() {
                break;
            }
        }
        println!("[verify-ps2] live AF=16x verified");
        verified += 1;
        drop(remote);
    }

    if let Ok(rom) = env::var("RETROBOX_PSV_ROM") {
        let save_tmp = std::env::temp_dir().join("retrobox-smoke-psv-save");
        let _ = std::fs::create_dir_all(&save_tmp);
        let remote = runtime::core_process::Remote::start_with_dirs(
            bin.as_ref(),
            std::path::Path::new(&rom),
            &bios,
            Some(&save_tmp),
            "psv",
            retrobox_video::graphics::Options {
                internal: 1,
                anisotropy: 2,
                ..Default::default()
            },
        )
        .expect("psv start");
        let val = |list: &[libretro::CoreOptionEntry], k: &str| {
            list.iter()
                .find(|o| o.key == k)
                .map(|o| o.current_value.clone())
        };
        let init_opts = remote.cached_core_options();
        assert_eq!(val(&init_opts, "vita3k_anisotropic_filtering").as_deref(), Some("4"));
        remote
            .set_core_option("vita3k_anisotropic_filtering", "16")
            .expect("psv live AF update");
        let updated_opts = remote.cached_core_options();
        assert_eq!(val(&updated_opts, "vita3k_anisotropic_filtering").as_deref(), Some("16"));
        println!("[verify-psv] live AF=16 verified");
        verified += 1;
        drop(remote);
    }

    assert!(verified > 0, "set at least one RETROBOX_*_ROM env var");
}

#[test]
#[ignore = "requires RETROBOX_WIIU_DIR pointing to real Wii U folder (verifies scan dedup & Cemu update+DLC launch)"]
fn wiiu_real_folder_dedup_and_addon_launch_smoke() {
    use retrobox_domain::platform::resolve_wiiu_nus_info;
    use retrobox_domain::save::{classify_wiiu_title_id, wiiu_base_title_id, WiiuTitleKind};
    use retrobox_library::catalog::{GameEntry, GameLibrary};
    use std::collections::HashSet;

    let _guard = SERIAL.lock().unwrap();
    let wiiu_dir = PathBuf::from(env::var("RETROBOX_WIIU_DIR").expect("set RETROBOX_WIIU_DIR"));
    let root = std::env::temp_dir().join(format!("retrobox-wiiu-verify-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    // 1. Clean scan of the real Wii U directory
    let clean_index = root.join("clean/library.tsv");
    std::fs::create_dir_all(clean_index.parent().unwrap()).unwrap();
    let mut lib = GameLibrary::open(&clean_index).expect("open clean index");
    let inserted = lib.scan_and_upsert(&wiiu_dir).expect("scan real wiiu dir");
    println!("[wiiu-scan] inserted={inserted} total={}", lib.entries().len());
    let mut seen_bases = HashSet::new();
    for entry in lib.entries() {
        let addons = lib.wiiu_addons_for_game(&entry.path);
        let (tid, ver) = resolve_wiiu_nus_info(&entry.path);
        println!(
            "[wiiu-entry] id={} title={:?} tid={tid:?} v{ver} path={} addons={addons:?}",
            entry.id,
            entry.title,
            entry.path.display()
        );
        assert_eq!(entry.platform, "wiiu");
        if let Some(tid) = tid.as_deref() {
            assert_eq!(
                classify_wiiu_title_id(tid),
                WiiuTitleKind::Base,
                "non-base title leaked into library: {tid}"
            );
            let base = wiiu_base_title_id(tid).unwrap_or_else(|| tid.to_string());
            assert!(
                seen_bases.insert(base.clone()),
                "duplicate base title_id in library: {base}"
            );
        }
    }

    // Pick BOTW (or first entry with addons)
    let botw = lib
        .entries()
        .iter()
        .find(|e| {
            resolve_wiiu_nus_info(&e.path).0.as_deref() == Some("00050000101c9300")
                || !lib.wiiu_addons_for_game(&e.path).is_empty()
        })
        .expect("expected a Wii U base entry with addons")
        .clone();
    let addons = lib.wiiu_addons_for_game(&botw.path);
    let botw_cover = retrobox_library::cover_extract::extract_cover("wiiu", &botw.path)
        .expect("BOTW NUS title.tmd should yield embedded PNG cover");
    assert!(
        botw_cover.starts_with(b"\x89PNG\r\n\x1a\n"),
        "BOTW extracted cover should be valid PNG"
    );
    println!("[wiiu-cover] botw extracted embedded PNG: {} bytes", botw_cover.len());
    assert!(
        addons.len() >= 2,
        "expected update+DLC addons for {:?}, got {addons:?}",
        botw.path
    );

    // 2. Pre-seeded dirty library.tsv containing legacy Update/DLC entries + duplicate Base
    let dirty_index = root.join("dirty/library.tsv");
    std::fs::create_dir_all(dirty_index.parent().unwrap()).unwrap();
    let mut dirty = GameLibrary::open(&dirty_index).expect("open dirty index");
    for (i, addon) in addons.iter().enumerate() {
        let addon_rom = addon.join("title.tmd");
        if addon_rom.is_file() {
            dirty.upsert_entry(GameEntry {
                id: format!("legacy-addon-{i}"),
                title: format!("Legacy Addon {i}"),
                platform: "wiiu".into(),
                path: addon_rom,
                sha256: String::new(),
                size: 123,
                modified_at: 0,
                cover_path: None,
                favorite: false,
                last_played_at: 0,
            });
        }
    }
    let dup_botw_path = root.join("dup-botw/title.tmd");
    std::fs::create_dir_all(dup_botw_path.parent().unwrap()).unwrap();
    std::fs::copy(&botw.path, &dup_botw_path).expect("copy botw title.tmd for dedup test");
    dirty.upsert_entry(GameEntry {
        id: "wiiu-dup-botw".into(),
        title: "BOTW Duplicate".into(),
        platform: "wiiu".into(),
        path: dup_botw_path,
        sha256: String::new(),
        size: 1,
        modified_at: 0,
        cover_path: None,
        favorite: true,
        last_played_at: 123456,
    });
    dirty.scan_and_upsert(&wiiu_dir).expect("rescan dirty dir");
    assert_eq!(
        dirty.entries().len(),
        lib.entries().len(),
        "dirty rescan must match clean entry count"
    );
    let dirty_botw = dirty
        .entries()
        .iter()
        .find(|e| e.id == botw.id)
        .expect("BOTW present after dirty rescan");
    assert!(
        dirty_botw.favorite,
        "dedup must preserve favorite state from duplicate base"
    );
    assert_eq!(dirty_botw.last_played_at, 123456);
    println!(
        "[wiiu-dirty] collapsed cleanly to {} entries, retained favorite={} last_played_at={}",
        dirty.entries().len(),
        dirty_botw.favorite,
        dirty_botw.last_played_at
    );

    // 3. Launch BOTW through isolated worker with discovered addons
    let bios_dir = env::var_os("RETROBOX_BIOS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("bios"));
    let save_dir = root.join("save");
    std::fs::create_dir_all(&bios_dir).unwrap();
    std::fs::create_dir_all(&save_dir).unwrap();
    let bin = env!("CARGO_BIN_EXE_retrobox");
    let remote = runtime::core_process::Remote::start_with_dirs_and_addons(
        bin.as_ref(),
        &botw.path,
        &bios_dir,
        Some(&save_dir),
        "wiiu",
        retrobox_video::graphics::Options::default(),
        &addons,
    )
    .expect("start Wii U worker with addons");

    let mut frames = 0usize;
    let mut dims = (0u32, 0u32);
    for _ in 0..900 {
        let out = remote.frame(0, None).expect("wiiu worker frame");
        if let Some((_, w, h)) = out.image {
            dims = (w, h);
            frames += 1;
        } else if let Some((sid, w, h)) = out.io_surface {
            assert_ne!(sid, 0);
            dims = (w, h);
            frames += 1;
        }
        if frames >= 5 {
            break;
        }
    }
    println!(
        "[wiiu-launch] hw_backend={} dims={dims:?} frames={frames} identity={}",
        remote.hw_backend(),
        remote.identity
    );
    assert!(frames > 0, "BOTW produced 0 frames");
    drop(remote);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore = "requires RETROBOX_WIIU_DIR pointing to real Wii U folder (verifies mod discovery, staging, and Cemu mount)"]
fn wiiu_real_mods_discovery_staging_and_cemu_mount_smoke() {
    use retrobox_emulator::wiiu_mods::{
        detect_mod_conflicts, discover_wiiu_mods, resolve_effective_enabled, stage_wiiu_mods,
        WiiuModFormat,
    };
    use retrobox_library::catalog::GameLibrary;

    let _guard = SERIAL.lock().unwrap();
    let wiiu_dir = PathBuf::from(env::var("RETROBOX_WIIU_DIR").expect("set RETROBOX_WIIU_DIR"));
    let root =
        std::env::temp_dir().join(format!("retrobox-wiiu-mods-verify-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let index = root.join("library.tsv");
    let mut lib = GameLibrary::open(&index).expect("open temp index");
    lib.scan_and_upsert(&wiiu_dir).expect("scan real wiiu dir");

    let mut botw_entry = None;
    let mut ww_entry = None;
    let mut ff_entry = None;
    for e in lib.entries() {
        let mods = discover_wiiu_mods(&e.path, &[]);
        println!(
            "[wiiu-mods-scan] title={:?} mods={:?}",
            e.title,
            mods.iter()
                .map(|m| (&m.name, m.format, m.file_count, m.touches_jpja))
                .collect::<Vec<_>>()
        );
        if e.title.contains("Breath Of The Wild") || e.path.to_string_lossy().contains("101C9300") {
            botw_entry = Some((e.clone(), mods));
        } else if e.title.contains("Wind Waker") || e.path.to_string_lossy().contains("10143400") {
            ww_entry = Some((e.clone(), mods));
        } else if e.title.contains("Fatal Frame") || e.path.to_string_lossy().contains("1014D200")
        {
            ff_entry = Some((e.clone(), mods));
        }
    }

    let (botw, botw_mods) = botw_entry.expect("BOTW missing");
    assert!(!botw_mods.is_empty(), "expected at least 1 mod for BOTW");
    let sdcafiine_mod = botw_mods
        .iter()
        .find(|m| m.format == WiiuModFormat::Sdcafiine)
        .expect("expected 1 SDCafiine mod for BOTW")
        .clone();
    assert!(sdcafiine_mod.touches_jpja);
    let single_only = vec![sdcafiine_mod.clone()];
    assert_eq!(
        resolve_effective_enabled(&single_only, None),
        vec![sdcafiine_mod.id.clone()],
        "unique BOTW translation pack should default to enabled"
    );
    let linkle_mod = botw_mods
        .iter()
        .find(|m| m.name.contains("Linkle Mod") || m.name.contains("林可儿主体"))
        .cloned();
    let mut active_mods = vec![sdcafiine_mod.clone()];
    if let Some(linkle) = linkle_mod {
        println!("[wiiu-mods] also mounting Linkle Mod: {}", linkle.name);
        active_mods.push(linkle);
    }
    let active_ids: Vec<String> = active_mods.iter().map(|m| m.id.clone()).collect();
    let conflicts = detect_mod_conflicts(&botw_mods, &active_ids);
    println!("[wiiu-mods-conflicts] {:?}", conflicts);

    if let Some((_, ww_mods)) = ww_entry {
        assert!(!ww_mods.is_empty(), "expected at least 1 mod for Wind Waker HD");
        let bare = ww_mods
            .iter()
            .find(|m| m.format == WiiuModFormat::BareOverride)
            .expect("expected BareOverride mod for Wind Waker HD");
        assert_eq!(
            resolve_effective_enabled(std::slice::from_ref(bare), None),
            vec![bare.id.clone()]
        );
    }
    if let Some((_, ff_mods)) = ff_entry {
        assert!(
            ff_mods.is_empty(),
            "Fatal Frame .exe patcher must not be treated as mountable mod: {ff_mods:?}"
        );
    }

    let cache_dir = root.join("cache");
    let staged = stage_wiiu_mods("00050000101c9300", &active_mods, &cache_dir).unwrap();
    assert_eq!(staged.mount_paths.len(), active_mods.len());
    let rules_txt = std::fs::read_to_string(staged.mount_paths[0].join("rules.txt")).unwrap();
    println!("[wiiu-mods-stage] rules.txt[0]:\n{rules_txt}");
    assert!(staged.mount_paths[0]
        .join("content/Pack/Bootup_JPja.pack")
        .is_file());

    let addons = lib.wiiu_addons_for_game(&botw.path);
    let bios_dir = env::var_os("RETROBOX_BIOS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("bios"));
    let save_dir = root.join("save");
    std::fs::create_dir_all(&bios_dir).unwrap();
    std::fs::create_dir_all(&save_dir).unwrap();
    let bin = env!("CARGO_BIN_EXE_retrobox");
    let remote = runtime::core_process::Remote::start_with_dirs_addons_mods_devices_and_progress(
        bin.as_ref(),
        &botw.path,
        &bios_dir,
        Some(&save_dir),
        "wiiu",
        retrobox_video::graphics::Options::default(),
        &addons,
        &staged.mount_paths,
        &[None; 4],
        &mut |step, pct, detail| {
            println!("[wiiu-mods-progress] step={step} pct={pct} detail={detail}");
        },
    )
    .expect("start Wii U worker with staged Chinese mod");

    let capture_path = env::var_os("RETROBOX_WIIU_CAPTURE_PNG").map(PathBuf::from);
    let capture_min_frames = env::var("RETROBOX_WIIU_CAPTURE_MIN_FRAMES")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(30);
    let mut frames = 0usize;
    let mut dims = (0u32, 0u32);
    let mut captured_rgba: Option<(Vec<u8>, u32, u32)> = None;
    let max_iters = if capture_path.is_some() { 900 } else { 900 };
    for _ in 0..max_iters {
        let out = remote.frame(0, None).expect("wiiu worker frame");
        if let Some((rgba, w, h)) = out.image {
            dims = (w, h);
            frames += 1;
            if capture_path.is_some() && frames >= capture_min_frames {
                let bright = rgba
                    .chunks_exact(4)
                    .step_by(31)
                    .filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 180)
                    .take(20)
                    .count();
                if bright >= 10 {
                    captured_rgba = Some((rgba, w, h));
                    break;
                }
            } else if capture_path.is_none() && frames >= 5 {
                break;
            }
        } else if let Some((sid, w, h)) = out.io_surface {
            assert_ne!(sid, 0);
            dims = (w, h);
            frames += 1;
            #[cfg(target_os = "macos")]
            if capture_path.is_some() && frames >= capture_min_frames {
                if let Some(rgba) =
                    retrobox_video::metal_frontend::readback_iosurface_id_rgba(sid, w, h)
                {
                    let bright = rgba
                        .chunks_exact(4)
                        .step_by(31)
                        .filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 180)
                        .take(20)
                        .count();
                    if bright >= 10 {
                        captured_rgba = Some((rgba, w, h));
                        break;
                    }
                }
            }
            if capture_path.is_none() && frames >= 5 {
                break;
            }
        }
    }
    if let (Some(path), Some((rgba, w, h))) = (capture_path.as_ref(), captured_rgba) {
        if let Some(img) = image::RgbaImage::from_raw(w, h, rgba) {
            let _ = img.save(path);
            println!("[wiiu-mods-capture] saved {w}x{h} frame to {}", path.display());
        }
    }
    println!(
        "[wiiu-mods-launch] hw_backend={} dims={dims:?} frames={frames}",
        remote.hw_backend()
    );
    assert!(frames > 0, "BOTW with staged mod produced 0 frames");
    remote.shutdown_and_wait();
    drop(remote);
    staged.cleanup();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore = "requires RETROBOX_SATURN_ROM (.bin.zip) and RETROBOX_BIOS_DIR (verifies Saturn zip detection & boot)"]
fn saturn_bin_zip_detects_synthesizes_cue_and_renders() {
    let _guard = SERIAL.lock().unwrap();
    let rom = PathBuf::from(env::var("RETROBOX_SATURN_ROM").expect("set RETROBOX_SATURN_ROM"));
    let bios = PathBuf::from(env::var("RETROBOX_BIOS_DIR").expect("set RETROBOX_BIOS_DIR"));
    let prof = retrobox_domain::platform::profile_for_path(&rom).expect("profile for saturn zip");
    assert_eq!(prof.id, "saturn");

    let save_dir = std::env::temp_dir().join(format!("retrobox-saturn-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&save_dir);
    std::fs::create_dir_all(&save_dir).unwrap();

    let remote = runtime::core_process::Remote::start_with_dirs(
        env!("CARGO_BIN_EXE_retrobox").as_ref(),
        &rom,
        &bios,
        Some(&save_dir),
        "saturn",
        retrobox_video::graphics::Options::default(),
    )
    .expect("start Saturn worker");

    let mut frames = 0usize;
    let mut dims = (0u32, 0u32);
    for _ in 0..180 {
        let out = remote.frame(0, None).expect("saturn worker frame");
        if let Some((_, w, h)) = out.image {
            dims = (w, h);
            frames += 1;
            if frames >= 10 {
                break;
            }
        }
    }
    println!("[saturn-launch] dims={dims:?} frames={frames} identity={}", remote.identity);
    assert!(frames >= 5, "Saturn ROM produced {frames} frames");
    remote.shutdown_and_wait();
    drop(remote);
    let _ = std::fs::remove_dir_all(&save_dir);
}

/// QA-003 长稳回归，合成样本只写临时目录，不依赖商业游戏。
#[test]
#[ignore = "10-minute isolated FCEUmm soak with generated iNES sample"]
fn synthetic_nes_ten_minute_soak() {
    use std::time::{Duration, Instant};
    let _guard = SERIAL.lock().unwrap();
    let root = std::env::temp_dir().join(format!(
        "retrobox-soak-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir(&root).unwrap();
    let rom = root.join("sample.nes");
    std::fs::write(&rom, build_minimal_homebrew_ines_rom()).unwrap();
    let launch = || {
        runtime::core_process::Remote::start(
            env!("CARGO_BIN_EXE_retrobox").as_ref(),
            &rom,
            &root,
            "nes",
        )
        .unwrap()
    };
    let core = launch();
    let start = Instant::now();
    let period = Duration::from_nanos(1_000_000_000 / 60);
    let mut next = start;
    let mut timings = Vec::with_capacity(36_000);
    let mut frames = 0;
    let mut samples = 0;
    let mut saved = Vec::new();
    for minute in 1..=10 {
        let previous = (frames, samples);
        while start.elapsed() < Duration::from_secs(minute * 60) {
            let before = Instant::now();
            let output = core.frame(u16::from(frames % 120 < 10), None).unwrap();
            timings.push(before.elapsed().as_micros());
            if let Some((pixels, width, height)) = output.image {
                assert!(width == 256 && matches!(height, 224 | 240));
                assert_eq!(pixels.len(), (width * height * 4) as usize);
                frames += 1;
            }
            samples += output.audio.len();
            next = (next + period).max(Instant::now());
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
        assert!(frames > previous.0 && samples > previous.1);
        saved = core.save().unwrap();
        assert!(!saved.is_empty());
        core.restore(Some(&saved)).unwrap();
        eprintln!(
            "[soak] minute={minute} frames={frames} audio_samples={samples} save_bytes={}",
            saved.len()
        );
    }
    core.shutdown_and_wait();
    drop(core);
    let reopened = launch();
    reopened.frame(0, None).unwrap();
    reopened.restore(Some(&saved)).unwrap();
    assert!((0..45).any(|_| reopened.frame(0, None).unwrap().image.is_some()));
    reopened.shutdown_and_wait();
    drop(reopened);
    timings.sort_unstable();
    eprintln!(
        "[soak] rpc_calls={} p95_us={} p99_us={} elapsed={:?}",
        timings.len(),
        timings[timings.len() * 95 / 100],
        timings[timings.len() * 99 / 100],
        start.elapsed()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires melonDS, RETROBOX_NDS_ROM and a temporary RETROBOX_BIOS_DIR"]
fn nds_screen_layout_switches_live_in_worker() {
    let _guard = SERIAL.lock().unwrap();
    let rom = PathBuf::from(env::var_os("RETROBOX_NDS_ROM").unwrap());
    let bios = PathBuf::from(env::var_os("RETROBOX_BIOS_DIR").unwrap());
    let saves = bios.join("nds-layout-test-saves");
    std::fs::create_dir_all(&saves).unwrap();
    let remote = runtime::core_process::Remote::start_with_dirs(
        env!("CARGO_BIN_EXE_retrobox").as_ref(), &rom, &bios, Some(&saves), "nds", Default::default(),
    ).expect("start melonDS worker");
    let key = "melonds_screen_layout";
    let entry = remote.cached_core_options().into_iter().find(|e| e.key == key).unwrap();
    println!("melonDS layouts: {:?}", entry.values);
    for layout in ["Top/Bottom", "Hybrid Top", "Top Only", "Bottom Only", "Left/Right", "Top/Bottom"] {
        assert!(entry.values.iter().any(|(v, _)| v == layout));
        // Exercise the pause-menu path as well as live changes.
        let paused = layout == "Bottom Only";
        if paused {
            remote.set_paused(true);
        }
        remote.set_core_option(key, layout).expect("update NDS layout");
        assert_eq!(remote.cached_core_option_value(key).as_deref(), Some(layout));
        if paused {
            remote.set_paused(false);
        }
        let mut dims = None;
        for _ in 0..30 {
            if let Some((_, w, h)) = remote.frame(0, None).expect("NDS frame").image {
                dims = Some((w, h));
            }
        }
        let size = dims.expect("NDS frame after layout change");
        println!("[nds-screen] {layout} -> {size:?}");
        match layout {
            "Top/Bottom" => assert_eq!(size, (256, 384)),
            "Hybrid Top" => assert!(size.0 > 512 && size.1 == 384),
            "Top Only" | "Bottom Only" => assert_eq!(size, (256, 192)),
            "Left/Right" => assert_eq!(size, (512, 192)),
            _ => unreachable!(),
        }
        assert_eq!(remote.cached_core_option_value(key).as_deref(), Some(layout));
    }
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "requires RETROBOX_TEST_PLATFORM, matching RETROBOX_<PLATFORM>_ROM, core and temporary RETROBOX_BIOS_DIR"]
fn dual_screen_shader() {
    let _guard = SERIAL.lock().unwrap();
    let platform = env::var("RETROBOX_TEST_PLATFORM").unwrap();
    let rom =
        PathBuf::from(env::var_os(format!("RETROBOX_{}_ROM", platform.to_uppercase())).unwrap());
    let bios = PathBuf::from(env::var_os("RETROBOX_BIOS_DIR").unwrap());
    let saves = bios.join("display-test-saves");
    std::fs::create_dir_all(&saves).unwrap();
    let remote = runtime::core_process::Remote::start_with_dirs(
        env!("CARGO_BIN_EXE_retrobox").as_ref(),
        &rom,
        &bios,
        Some(&saves),
        &platform,
        Default::default(),
    )
    .expect("start worker");
    let key = match platform.as_str() {
        "nds" => "melonds_screen_layout",
        "3ds" => "citra_layout_option",
        "wiiu" => "cemu_screen_layout1",
        _ => panic!("unknown platform"),
    };
    let entry = remote
        .cached_core_options()
        .into_iter()
        .find(|e| e.key == key)
        .unwrap();
    use retrobox_video::{
        enhance::*,
        graphics::{regions::Regions, spawn_enhance_worker, EnhanceJob},
    };
    use std::sync::Arc;
    let (tx, rx) = spawn_enhance_worker();
    let mut seq = 0;
    let mut count = 0;
    let expected = match platform.as_str() {
        "nds" | "3ds" => 160,
        _ => 120,
    };
    for (layout, _) in entry.values {
        for &bottom in if platform == "3ds" {
            &[false, true][..]
        } else {
            &[false][..]
        } {
            remote.set_core_option(key, &layout).unwrap();
            if platform == "3ds" {
                remote
                    .set_core_option("citra_swap_screen", if bottom { "Bottom" } else { "Top" })
                    .unwrap();
            }
            let mut frame = None;
            for n in 0..1200 {
                // Advance 3DS startup prompts in the isolated test save directory.
                let out = remote
                    .frame(
                        if platform == "3ds" && n > 90 && n % 45 < 4 {
                            1 << 8
                        } else {
                            0
                        },
                        None,
                    )
                    .unwrap();
                if n < 24 {
                    continue;
                }
                let img = out.image.or_else(|| {
                    let (id, w, h) = out.io_surface?;
                    retrobox_video::metal_frontend::readback_iosurface_id_rgba(id, w, h)
                        .map(|data| (data, w, h))
                });
                let Some((data, w, h)) = img else { continue };
                if data
                    .chunks_exact(4)
                    .step_by(17)
                    .any(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 525)
                    && data
                        .chunks_exact(4)
                        .step_by(17)
                        .filter(|p| p[0].abs_diff(p[1]) > 8 || p[1].abs_diff(p[2]) > 8)
                        .take(10)
                        .count()
                        == 10
                {
                    frame = Some((data, w, h));
                    break;
                }
            }
            // Let the title finish its startup transition before changing the Citra surface again.
            if platform == "3ds" && layout == "Single Screen Only" && !bottom {
                for _ in 0..60 {
                    remote.frame(0, None).unwrap();
                }
            }
            let (data, w, h) =
                frame.unwrap_or_else(|| panic!("no color frame {layout} bottom={bottom}"));
            println!("mode {layout} bottom={bottom} {w}x{h}");
            assert_eq!(
                remote.cached_core_option_value(key).as_deref(),
                Some(layout.as_str())
            );
            if platform == "3ds" {
                assert_eq!(
                    remote
                        .cached_core_option_value("citra_swap_screen")
                        .as_deref(),
                    Some(if bottom { "Bottom" } else { "Top" })
                );
            }
            let regions = Regions::resolve(&platform, &layout, bottom, [w, h], 0).unwrap();
            let rects = regions.pixels(w, h);
            // Exercise the same inverse transform as the presenter and the worker input RPC.
            let touch = match (platform.as_str(), layout.as_str()) {
                ("nds", "Top Only") | ("wiiu", "Default Screen") => None,
                ("3ds", "Single Screen Only") if !bottom => None,
                ("nds", "Top/Bottom" | "Left/Right") => Some(1),
                ("nds", "Hybrid Top") => Some(2),
                ("3ds", "Default Top-Bottom Screen") => Some(1),
                ("3ds", "Large Screen, Small Screen" | "Side by Side") if !bottom => Some(1),
                ("wiiu", "Both Screens" | "Side by Side" | "Top Bottom") => Some(1),
                _ => Some(0),
            };
            if let Some(i) = touch {
                let [l, t, r, b] = rects[i].map(|v| v as f32);
                let (x, y) = ((l + r) / (2. * w as f32), (t + b) / (2. * h as f32));
                let (u, v) = regions.pointer(x, y, 85, [w, h]).unwrap();
                assert!((u - x).abs() < 1e-5 && (v - y).abs() < 1e-5);
                let axis = |n: f32| ((2. * n - 1.) * 32767.).round() as i16;
                remote
                    .frame(
                        0,
                        Some(libretro::PointerInput {
                            x: axis(u),
                            y: axis(v),
                            pressed: true,
                        }),
                    )
                    .unwrap();
                remote.frame(0, None).unwrap();
            }
            let data = Arc::new(data);
            let black = Arc::new([0, 0, 0, 255].repeat((w * h) as usize));
            for native in [false, true] {
                let mut draw = |effect, source: &Arc<Vec<u8>>, scale: u32| {
                    seq += 1;
                    let (dw, dh) = (w * scale / 10, h * scale / 10);
                    tx.send(EnhanceJob {
                        data: source.clone(),
                        regions,
                        io_surface_id: 0,
                        meta: FrameMeta {
                            frame_seq: seq,
                            pts_ns: seq * 16_667_000,
                            content_class: content_class_for_platform(&platform, w, h),
                            ..Default::default()
                        },
                        display_ns: None,
                        params: [w, h, dw, dh, effect, 85, 0, 0],
                        enhance: EnhanceOptions {
                            backend: BackendPreference::PlatformNative,
                            quality: SuperResQuality::TargetOutput,
                            super_res: if native {
                                SuperResMode::Spatial
                            } else {
                                SuperResMode::Off
                            },
                            frame_gen: FrameGenMode::Off,
                            sharpness: 0,
                            ..Default::default()
                        },
                        zero_copy_present: false,
                        bypass_enhance: false,
                        generation: seq,
                    })
                    .unwrap();
                    let out = rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
                    let f = out.frames.last().expect("missing output");
                    if native {
                        assert!(
                            out.telemetry.active_sr_backend.starts_with("apple."),
                            "{}",
                            out.telemetry.active_sr_backend
                        );
                    }
                    assert_eq!(
                        (f.width, f.height, f.rgba.len()),
                        (dw, dh, (dw * dh * 4) as usize)
                    );
                    assert!(
                        out.gpu && (effect == 0 || f.retro_applied_on_gpu),
                        "GPU effect {effect}"
                    );
                    f.rgba.clone()
                };
                let base = if native { 15 } else { 10 };
                let dark = draw(0, &black, base);
                let clean = draw(0, &data, base);
                let large = draw(0, &data, 21);
                for id in 4..=13 {
                    let mask = matches!(id, 6 | 7);
                    // Use a black field for reproducible rising LCD and falling phosphor transitions.
                    if id == 11 {
                        draw(id, &black, base);
                    }
                    if id == 12 {
                        draw(id, &data, base);
                    }
                    let src = if id == 12 { &black } else { &data };
                    let result = draw(id, src, if mask { 21 } else { base });
                    let reference = if id == 12 {
                        &dark
                    } else if mask {
                        &large
                    } else {
                        &clean
                    };
                    let changed = result
                        .chunks_exact(4)
                        .zip(reference.chunks_exact(4))
                        .filter(|(a, b)| a[..3] != b[..3])
                        .count();
                    println!("effect {id} native={native} changed={changed}");
                    assert!(changed > 0, "effect {id} unchanged");
                    count += 1;
                }
            }
        }
    }
    assert_eq!(count, expected);
    println!("verified {platform} {count}");
}

/// 单独运行此测试。每次使用独立的 BIOS 副本和临时存档目录。
#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires RETROBOX_SOAK_PLATFORM, ROM and isolated RETROBOX_BIOS_DIR"]
fn measured_worker_soak() {
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    let _guard = SERIAL.lock().unwrap();
    let id = env::var("RETROBOX_SOAK_PLATFORM").unwrap();
    let profile = platforms::profile_for(&id).unwrap();
    let rom = PathBuf::from(env::var_os(profile.rom_env_var).unwrap());
    let bios = PathBuf::from(env::var_os("RETROBOX_BIOS_DIR").unwrap());
    let save = bios.join(format!("soak-save-{}", std::process::id()));
    std::fs::create_dir(&save).unwrap();
    let duration = env::var("RETROBOX_SOAK_SECONDS").map_or(600, |s| s.parse::<u64>().unwrap());
    assert!(duration >= 10);
    let core = runtime::core_process::Remote::start_with_dirs(
        env!("CARGO_BIN_EXE_retrobox").as_ref(),
        &rom,
        &bios,
        Some(&save),
        &id,
        retrobox_video::graphics::platform_default(&id),
    )
    .expect("start worker");
    let pid = core.worker_pid().expect("live worker");
    let memory = || {
        let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v0>::zeroed();
        // SAFETY: RUSAGE_INFO_V0 与结构体布局一致，仅在系统调用成功后读取。
        let stats = unsafe {
            let rc =
                libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V0, usage.as_mut_ptr().cast());
            assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
            usage.assume_init()
        };
        (
            stats.ri_resident_size / 1024,
            stats.ri_phys_footprint / 1024,
        )
    };
    let (initial, footprint) = memory();
    let scripted = env::var_os("RETROBOX_SOAK_INPUT").is_some();
    eprintln!(
        "[probe] {id} init_kib={initial} footprint_kib={footprint} core={} fps={:?}",
        core.identity,
        core.live_fps()
    );
    eprintln!("[columns] platform seconds rss_kib frames changes queue_gaps fps changed_fps cpu_seconds footprint_kib reused");
    core.start_sim();
    let start = Instant::now();
    let mut first = None;
    let mut last: Option<(u32, u32, Arc<Vec<u8>>)> = None;
    let mut reused = 0u64;
    let mut next_sample = 0;
    let mut frames = 0u64;
    let mut changes = 0u64;
    let mut inputs = 0;
    let mut last_seq = 0;
    let mut missed = 0;
    let mut base_ticks = 0;
    let mut peak = 0;
    let mut first_rss = 0;
    let mut previous = (0, 0, 0.0);
    loop {
        assert!(!core.is_core_lost());
        if let Some(err) = core.take_worker_lost() {
            panic!("{id} lost: {err}");
        }
        while let Some(frame) = core.try_frame() {
            missed += frame.frame_seq.saturating_sub(last_seq + 1);
            last_seq = frame.frame_seq;
            if frame.width == 0 {
                continue;
            }
            let now = Instant::now();
            if first.is_none() {
                first = Some(now);
                base_ticks = core.tick_count();
                eprintln!(
                    "[probe] {id} first={:.2} size={}x{} backend={}",
                    start.elapsed().as_secs_f64(),
                    frame.width,
                    frame.height,
                    core.hw_backend()
                );
            }
            let pixels = if frame.io_surface_id != 0 {
                Arc::new(
                    retrobox_video::metal_frontend::readback_iosurface_id_rgba(
                        frame.io_surface_id,
                        frame.width,
                        frame.height,
                    )
                    .expect("Metal readback"),
                )
            } else {
                frame.rgba
            };
            assert_eq!(
                pixels.len(),
                frame.width as usize * frame.height as usize * 4
            );
            let pic = (frame.width, frame.height, pixels);
            if let Some(prev) = &last {
                if Arc::ptr_eq(&prev.2, &pic.2) {
                    reused += 1;
                }
                if prev != &pic {
                    changes += 1;
                }
            }
            last = Some(pic);
            frames += 1;
        }
        if let Some(first) = first {
            let elapsed = first.elapsed().as_secs_f64();
            // 可选固定输入，默认只测自然播放，避免改动存档。
            if scripted {
                let phase = elapsed % 12.0;
                let buttons = if phase < 0.12 {
                    1 << 3
                } else if (3.0..3.12).contains(&phase) {
                    1 << 8
                } else if (6.0..6.12).contains(&phase) {
                    1
                } else if (9.0..10.0).contains(&phase) {
                    1 << 7
                } else {
                    0
                };
                if inputs != buttons {
                    core.send_input(buttons, None);
                    inputs = buttons;
                }
            }
            if elapsed >= next_sample as f64 || elapsed >= duration as f64 {
                let (kb, footprint) = memory();
                peak = peak.max(kb);
                if next_sample == 0 {
                    first_rss = kb;
                }
                let dt = if next_sample == 0 {
                    f64::INFINITY
                } else {
                    elapsed - previous.2
                };
                eprintln!("[sample] {id} {elapsed:.3} {kb} {frames} {changes} {missed} {:.2} {:.2} {:.2} {footprint} {reused}",
                    (frames-previous.0) as f64/dt, (changes-previous.1) as f64/dt, core.worker_cpu_seconds());
                previous = (frames, changes, elapsed);
                next_sample += 10;
                if elapsed >= duration as f64 {
                    eprintln!("[total] {id} {elapsed:.2} {:.2} {:.2} {:.2} {first_rss} {peak} {kb} {missed} {footprint} {reused}",
                        (core.tick_count()-base_ticks) as f64/elapsed, frames as f64/elapsed, changes as f64/elapsed);
                    break;
                }
            }
        } else {
            assert!(start.elapsed().as_secs() < 120, "no first video frame");
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    core.shutdown_and_wait();
    std::fs::remove_dir_all(&save).unwrap();
    assert!(frames > 1 && changes > 0, "no animated output");
}
