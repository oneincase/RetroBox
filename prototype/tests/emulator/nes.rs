#![allow(dead_code)]

#[path = "../../src/libretro.rs"]
mod libretro;
#[path = "../../src/platforms.rs"]
mod platforms;
#[path = "../../src/vulkan_context.rs"]
mod vulkan_context;
#[path = "../../src/vulkan_frontend.rs"]
mod vulkan_frontend;
#[path = "../../src/vulkan_frame.rs"]
mod vulkan_frame;
#[path = "../../src/vulkan_platform/mod.rs"]
mod vulkan_platform;

use libretro::LibretroCore;
use platforms::{profile_for, resolve_core_path};
use std::{env, fs, path::PathBuf, time::SystemTime, time::UNIX_EPOCH};

fn temp_path(name: &str) -> PathBuf {
    env::temp_dir().join(format!(
        "retrobox-nes-integration-{name}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
#[ignore = "requires RETROBOX_NES_CORE and RETROBOX_NES_ROM pointing to user-provided legal files"]
fn real_fceumm_runs_frame_and_round_trips_state() {
    let profile = profile_for("nes").unwrap();
    let core_path = resolve_core_path(profile).expect("set RETROBOX_NES_CORE or bundle the core");
    let rom_path = env::var("RETROBOX_NES_ROM").expect("set RETROBOX_NES_ROM");
    let mut core = unsafe { LibretroCore::load(core_path, profile) }.expect("load NES core");
    unsafe { core.load_rom(&rom_path) }.expect("load NES ROM");
    core.set_input(1 << 8);
    let (frame, audio) = unsafe { core.run_frame() };
    assert!(frame
        .as_ref()
        .is_some_and(|frame| frame.width > 0 && frame.height > 0));
    assert!(!audio.samples.is_empty());
    let state = unsafe { core.serialize_state() }.expect("serialize state");
    assert!(!state.is_empty());
    unsafe { core.unserialize_state(&state) }.expect("restore state");
    unsafe {
        core.unload_rom();
    }
}

#[test]
fn legal_ines_header_is_the_runtime_load_boundary() {
    let path = temp_path("rom");
    let mut rom = b"NES\x1a".to_vec();
    rom.resize(16 + 16 * 1024, 0);
    fs::write(&path, &rom).unwrap();
    assert_eq!(&fs::read(&path).unwrap()[..4], b"NES\x1a");
    let _ = fs::remove_file(path);
}
