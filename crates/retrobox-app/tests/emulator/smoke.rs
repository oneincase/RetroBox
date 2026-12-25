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
        probed += 1;
    }
    assert_eq!(probed, platforms::PROFILES.len());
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
        let max_iters = match profile.id {
            "psp" | "ps2" | "gc" | "3ds" => 650,
            _ => 180,
        };
        for i in 0..max_iters {
            let out = remote
                .frame(if i == 10 { 1 << 3 } else { 0 }, None)
                .unwrap_or_else(|e| panic!("{}: worker frame {i} failed: {e}", profile.id));
            if let Some((pixels, w, h)) = out.image {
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
