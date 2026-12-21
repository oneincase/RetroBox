#![allow(dead_code)]
#[path = "../src/platforms.rs"]
mod platforms;
#[path = "../src/libretro.rs"]
mod libretro;

use libretro::LibretroCore;
use platforms::{profile_for, resolve_core_path};
use std::{path::PathBuf, time::Instant};

fn probe(platform: &str, rom: &str) {
    println!("=== {platform}: {rom}");
    let profile = profile_for(platform).unwrap();
    let Some(core_path) = resolve_core_path(profile) else {
        println!("  core not found");
        return;
    };
    println!("  core: {}", core_path.display());
    let started = Instant::now();
    let core = unsafe { LibretroCore::load(&core_path, profile) };
    match core {
        Err(e) => { println!("  FAIL load core: {e}"); return; }
        Ok(mut core) => {
            println!("  OK core: {} ({:?})", core.identity, started.elapsed());
            let started = Instant::now();
            match unsafe { core.load_rom(rom) } {
                Err(e) => { println!("  FAIL load rom: {e}"); return; }
                Ok(()) => {
                    println!("  OK rom loaded ({:?})", started.elapsed());
                    println!("  av_info: {:?}", core.av_info());
                    let (frame, audio) = unsafe { core.run_frame() };
                    println!("  first frame: {:?} audio bytes: {}", frame.as_ref().map(|f| (f.width, f.height, f.format)), audio.samples.len());
                }
            }
        }
    }
}

#[test]
#[ignore = "probe user library"]
fn probe_user_launches() {
    if let Some(dir) = std::env::var_os("RETROBOX_BIOS_DIR") {
        libretro::set_system_directory(dir).unwrap();
    }
    probe("gba", "/Volumes/bit2t/oldgame/gba/宝可梦 绿宝石.gba");
    probe("nds", "/Volumes/bit2t/02 动作角色扮演ARPG(Action RPG)/Z 炸弹人1(日)(ARPG).nds");
}
