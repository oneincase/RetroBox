#![allow(dead_code)]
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
#[path = "../../src/libretro.rs"]
mod libretro;

use libretro::LibretroCore;
use platforms::{profile_for, resolve_core_path};
use std::path::PathBuf;

#[test]
#[ignore = "probe: load fbneo first (app context), then every other core in sequence"]
fn app_context_load_all_cores() {
    let bios = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("bios");
    libretro::set_system_directory(bios).ok();
    let fb = profile_for("arcade").unwrap();
    let fb_path = resolve_core_path(fb).unwrap();
    eprintln!("[1] load fbneo");
    let mut fb = unsafe { LibretroCore::load(&fb_path, fb) }.unwrap();
    let rom = PathBuf::from("../.retrobox-test-roms/srs-demo.sfc");
    unsafe { fb.load_rom(&rom) }.ok();
    let _ = unsafe { fb.run_frame() };
    eprintln!("[2] fbneo running, identity={}", fb.identity);

    for id in ["gb", "gba", "snes", "nds", "nes", "megadrive", "pce"] {
        let profile = platforms::profile_for(id).unwrap();
        let path = resolve_core_path(profile).unwrap();
        eprintln!("[{}] loading {}", id, path.display());
        let core = unsafe { LibretroCore::load(&path, profile) };
        eprintln!("    -> {:?}", core.as_ref().map(|c| c.identity.clone()).map_err(|e| e.clone()));
    }
    eprintln!("[done] all cores loaded with fbneo alive");
}

#[test]
#[ignore = "requires SNES and FBNeo cores and RETROBOX_SNES_ROM / RETROBOX_ARCADE_ROM"]
fn snes_to_fbneo() {
    libretro::set_system_directory(std::env::current_dir().unwrap()).unwrap();
    let load = |id: &str| {
        let profile = profile_for(id).unwrap();
        let path = resolve_core_path(profile).expect("missing core");
        let mut core = unsafe { LibretroCore::load(path, profile) }.unwrap();
        let rom = std::env::var_os(profile.rom_env_var).expect("missing test ROM");
        unsafe { core.load_rom(rom) }.unwrap();
        assert!(
            (0..60).any(|_| unsafe { core.run_frame() }.0.is_some()),
            "{id}: no video"
        );
        core
    };
    let mut snes = load("snes");
    assert!(!unsafe { snes.serialize_state() }.unwrap().is_empty());
    unsafe { snes.unload_rom() };
    // 与应用一致，退出游戏后仍保留 SNES 核心。
    let _arcade = load("arcade");
}
