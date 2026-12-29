#![allow(dead_code)]

//! S 级平台多核心集成测试（EMU-004）。每个平台需要：
//! - 核心 dylib：环境变量 RETROBOX_<P>_CORE，或 platforms/macos/ 下的默认核心
//! - 合法 ROM：环境变量 RETROBOX_<P>_ROM（用户自备或开源 homebrew 测试 ROM）
//! 未设置环境时保持 ignored，与 nes/nds_runtime 的门控模式一致。

use retrobox_domain::platform::profile_for;
use retrobox_emulator::libretro::{self, LibretroCore};
use retrobox_platform::cores::resolve_core_path;
use std::{env, path::PathBuf, sync::Mutex};

/// Libretro 前端回调是进程级全局状态，同一时刻只能有一个活跃核心运行帧；
/// 集成测试必须串行执行。
static SERIAL: Mutex<()> = Mutex::new(());

/// 通用平台冒烟：加载核心与 ROM，校验 av_info 时序、帧输出、音频输出和
/// 即时存档往返。
fn run_platform_smoke(platform_id: &str, frames: usize) {
    run_platform_smoke_opts(platform_id, frames, true);
}

/// 同 [`run_platform_smoke`]，但可由调用方关闭即时存档往返（ruffle 等
/// 核心不实现 serialize_state，retro_serialize_size 返回 0）。
fn run_platform_smoke_opts(platform_id: &str, frames: usize, round_trip_state: bool) {
    let _serial_guard = SERIAL.lock().unwrap();
    let profile = profile_for(platform_id).expect("platform profile exists");
    let core_path = resolve_core_path(profile).unwrap_or_else(|| {
        panic!(
            "core missing: set {} or place {} in platforms/<os>/",
            profile.core_env_var,
            profile.default_core_filename()
        )
    });
    let rom_path = PathBuf::from(env::var(profile.rom_env_var).unwrap_or_else(|_| {
        panic!(
            "ROM missing: set {} to a legally owned {} ROM",
            profile.rom_env_var, profile.display_name
        )
    }));
    if let Some(dir) = env::var_os("RETROBOX_BIOS_DIR") {
        libretro::set_system_directory(dir).unwrap();
    }

    let mut core = unsafe { LibretroCore::load(core_path, profile) }.expect("load core");
    unsafe { core.load_rom(&rom_path) }.expect("load ROM");

    // retro_get_system_av_info 驱动采样率与帧率，不得缺失
    let av = core.av_info().expect("core reports retro_system_av_info");
    assert!(
        av.fps >= profile.expected_fps.0 && av.fps <= profile.expected_fps.1,
        "{} fps {} outside expected range {:?}",
        profile.id,
        av.fps,
        profile.expected_fps
    );
    // mame2003 等核心不通过 av_info 报采样率（返回 0），运行循环会用
    // 平台档案回退值，此处只拒绝明确的坏值
    assert!(
        av.sample_rate == 0.0 || av.sample_rate >= 8000.0,
        "implausible sample rate {}",
        av.sample_rate
    );
    assert!(av.base_width > 0 && av.base_height > 0, "empty geometry");

    let mut frames_seen = 0;
    let mut flash_video = [false; 2];
    if platform_id == "flash" {
        assert_eq!(av.fps, 60.0);
        assert!(matches!(av.sample_rate as u32, 44100 | 48000));
    }
    let mut audio_frames = 0usize;
    for i in 0..frames {
        core.set_input(if i == 0 { 1 << 3 } else { 0 }); // start 键触发标题画面推进
        let (frame, audio) = unsafe { core.run_frame() };
        if let Some(frame) = frame {
            assert!(frame.width > 0 && frame.height > 0);
            assert!(frame.pixels.len() >= frame.pitch * frame.height as usize);
            frames_seen += 1;
            if platform_id == "flash" {
                flash_video[usize::from(i >= frames / 2)] = true;
            }
        }
        if platform_id == "flash" {
            assert_eq!(audio.samples.len(), 2 * (av.sample_rate as usize / 60), "tick {i}");
        }
        audio_frames += audio.samples.len() / 2;
    }
    if platform_id == "flash" {
        // Ruffle only redraws at movie cadence, even with 60 audio ticks/s.
        assert_eq!(flash_video, [true, true], "movie must draw in both halves");
    } else {
        assert!(
            frames_seen >= frames / 2,
            "core produced too few frames: {frames_seen}/{frames}"
        );
    }
    assert!(audio_frames > 0, "core produced no audio");

    if round_trip_state {
        let state = unsafe { core.serialize_state() }.expect("serialize save state");
        assert!(!state.is_empty(), "empty save state");
        unsafe { core.unserialize_state(&state) }.expect("restore save state");
    }
    unsafe { core.unload_rom() };
}

#[test]
#[ignore = "requires RETROBOX_GB_ROM (e.g. open-source homebrew); core resolves from platforms/macos"]
fn gambatte_boots_gb_and_round_trips_state() {
    run_platform_smoke("gb", 120);
}

#[test]
#[ignore = "requires RETROBOX_GBA_ROM (e.g. open-source homebrew); core resolves from platforms/macos"]
fn mgba_boots_gba_and_round_trips_state() {
    run_platform_smoke("gba", 120);
}

#[test]
#[ignore = "requires RETROBOX_SNES_ROM (e.g. open-source homebrew); core resolves from platforms/macos"]
fn snes9x_boots_snes_and_round_trips_state() {
    run_platform_smoke("snes", 120);
}

#[test]
#[ignore = "requires RETROBOX_MD_ROM (e.g. open-source homebrew); core resolves from platforms/macos"]
fn genesis_plus_gx_boots_megadrive_and_round_trips_state() {
    run_platform_smoke("megadrive", 120);
}

#[test]
#[ignore = "requires RETROBOX_PCE_ROM (e.g. open-source homebrew); core resolves from platforms/macos"]
fn beetle_pce_boots_pce_and_round_trips_state() {
    run_platform_smoke("pce", 120);
}

#[test]
#[ignore = "requires RETROBOX_ARCADE_ROM (MAME-named zip/7z owned by the user); core resolves from platforms/macos"]
fn fbneo_boots_arcade_and_round_trips_state() {
    run_platform_smoke("arcade", 180);
}

#[test]
#[ignore = "requires RETROBOX_PS1_ROM (.cue/.chd owned by the user); core resolves from platforms/macos"]
fn pcsx_rearmed_boots_ps1_and_round_trips_state() {
    run_platform_smoke("ps1", 120);
}

#[test]
#[ignore = "requires RETROBOX_PSP_ROM (.iso/.cso/.pbp owned by the user) and PPSSPP assets in the BIOS dir; core resolves from platforms/macos"]
fn ppsspp_boots_psp_and_round_trips_state() {
    // Vulkan backend 下 PPSSPP 要走过 shader cache 后台编译（BootState::Booting），
    // 120 帧内到不了完整出图；600 帧足够完成启动并跑一段游戏帧（实测 529 帧出图）。
    run_platform_smoke("psp", 600);
}

#[test]
#[ignore = "requires RETROBOX_3DS_ROM and a user-supplied Citra-fork core (libretro no longer distributes one)"]
fn citra_fork_boots_3ds_and_round_trips_state() {
    run_platform_smoke("3ds", 120);
}

#[test]
#[ignore = "requires RETROBOX_PS2_ROM (.iso owned by the user) and a PS2 BIOS in the core's system dir; core resolves from platforms/macos"]
fn pcsx2_boots_ps2_and_round_trips_state() {
    // PCSX2 硬件后端要走编译管线，600 帧与 PSP 同级容忍启动耗时
    run_platform_smoke("ps2", 600);
}

#[test]
#[ignore = "requires RETROBOX_FLASH_ROM (.swf owned by the user); core resolves from platforms/macos"]
fn ruffle_boots_flash_and_round_trips_state() {
    // ruffle 没有实现 retro_serialize_size（返回 0）→ 不做存档往返
    run_platform_smoke_opts("flash", 120, false);
}

#[test]
#[ignore = "requires RETROBOX_JAVA_ROM (.jar owned by the user) and a system JDK runtime for FreeJ2ME; core resolves from platforms/macos"]
fn freej2me_boots_java_and_round_trips_state() {
    run_platform_smoke("java", 120);
}
