#![allow(dead_code)]
#[path = "../src/platforms.rs"]
mod platforms;
#[path = "../src/libretro.rs"]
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
