#![allow(dead_code)]

use retrobox_domain::platform::profile_for;
use retrobox_emulator::libretro::{self, LibretroCore};
use retrobox_platform::cores::resolve_core_path;
use std::time::Instant;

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
    probe("gba", "/Volumes/bit2t/oldgame/gba/精灵宝可梦+绿宝石.gba");
    probe("nds", "/Volumes/bit2t/oldgame/nds/Z 炸弹人1(日)(ARPG).nds");
}

#[test]
#[ignore = "inspects real renderer option definitions registered by HW-capable cores"]
fn probe_hw_core_renderer_options() {
    if let Some(dir) = std::env::var_os("RETROBOX_BIOS_DIR") {
        libretro::set_system_directory(dir).unwrap();
    }
    for platform in ["gc", "ps2", "psp", "3ds", "n64", "nds", "dreamcast", "flash"] {
        let profile = profile_for(platform).unwrap();
        let Some(core_path) = resolve_core_path(profile) else {
            println!("=== {platform}: core missing ===");
            continue;
        };
        let _core = unsafe { LibretroCore::load(&core_path, profile) }
            .unwrap_or_else(|e| panic!("{platform}: load failed: {e}"));
        println!("=== {platform} ({}) ===", _core.identity);
        for entry in libretro::core_option_entries() {
            let k = entry.key.as_str();
            if k.contains("renderer")
                || k.contains("backend")
                || k.contains("graphics_api")
                || k.contains("rdp-plugin")
                || k.contains("rsp-plugin")
            {
                println!(
                    "  {k}: default={:?} current={:?} values={:?}",
                    entry.default_value, entry.current_value, entry.values
                );
            }
        }
    }
}
