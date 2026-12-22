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
use std::env;

#[test]
#[ignore = "requires RETROBOX_NDS_ROM pointing to a legal NDS file (core resolves from prototype/macos)"]
fn real_melonds_runs_video_audio_and_state() {
    let profile = profile_for("nds").unwrap();
    let core_path = resolve_core_path(profile).expect("set RETROBOX_NDS_CORE or bundle the core");
    let rom_path = env::var("RETROBOX_NDS_ROM").expect("set RETROBOX_NDS_ROM");
    if let Some(dir) = env::var_os("RETROBOX_BIOS_DIR") {
        libretro::set_system_directory(dir).unwrap();
    }
    let mut core = unsafe { LibretroCore::load(core_path, profile) }.expect("load NDS core");
    unsafe { core.load_rom(&rom_path) }.expect("load NDS ROM");

    let mut first = None;
    let mut changed = false;
    let mut audio_seen = false;
    for i in 0..900 {
        let (frame, audio) = unsafe { core.run_frame() };
        audio_seen |= !audio.samples.is_empty();
        if let Some(frame) = frame {
            assert_eq!((frame.width, frame.height), (256, 384));
            if i % 10 != 0 {
                continue;
            }
            // Compare visible RGB only. Ignore X bytes and row padding.
            let rgb: Vec<_> = frame
                .pixels
                .chunks_exact(frame.pitch)
                .flat_map(|row| row[..1024].chunks_exact(4))
                .map(|p| [p[0], p[1], p[2]])
                .collect();
            if rgb.iter().any(|pixel| *pixel != rgb[0]) {
                if first.get_or_insert_with(|| rgb.clone()) != &rgb {
                    changed = true;
                    break;
                }
            }
        }
    }
    assert!(
        changed,
        "No change between two non-uniform RGB frames in 900 frames"
    );
    assert!(audio_seen, "melonDS did not emit audio");

    if let Some(path) = env::var_os("RETROBOX_TEST_STATE") {
        let bytes = std::fs::read(path).unwrap();
        unsafe { core.unserialize_state(&bytes) }.expect("restore GUI save");
        let mut baseline = None;
        let mut progressed = false;
        let mut peak = 0;
        let mut frames = 0;
        for i in 0..300 {
            core.set_input(if (20..40).contains(&i) { 1 << 8 } else { 0 });
            let (video, audio) = unsafe { core.run_frame() };
            frames += usize::from(video.is_some());
            if let Some(frame) = video {
                if i % 10 == 0 {
                    let pixels = frame
                        .pixels
                        .chunks_exact(4)
                        .map(|p| [p[0], p[1], p[2]])
                        .collect::<Vec<_>>();
                    if pixels.iter().any(|p| *p != pixels[0]) {
                        progressed |= *baseline.get_or_insert_with(|| pixels.clone()) != pixels;
                    }
                }
            }
            peak = peak.max(
                audio
                    .samples
                    .iter()
                    .map(|v| v.unsigned_abs())
                    .max()
                    .unwrap_or(0),
            );
        }
        eprintln!("Restored GUI state, frames={frames}, peak={peak}");
        assert!(progressed && frames > 0 && peak > 0);
    }
    let state = unsafe { core.serialize_state() }.expect("serialize NDS state");
    assert!(!state.is_empty());
    unsafe { core.unserialize_state(&state) }.expect("restore NDS state");
    unsafe { core.unload_rom() };
}
