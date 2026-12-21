#![allow(dead_code)]

//! 运行时端到端冒烟（无窗口）：对每个设置了 ROM 环境变量的平台，经由真实
//! Runtime（惰性核心加载 → av_info 采样率 → 帧转换）运行 120 帧并把最终帧
//! 导出为 target/runtime-smoke/<平台>.ppm，供转 PNG 人工确认渲染。

#[path = "../src/libretro.rs"]
mod libretro;
#[path = "../src/platforms.rs"]
mod platforms;
#[path = "../src/runtime.rs"]
mod runtime;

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
            let path = platforms::resolve_core_path(profile)
                .ok_or_else(|| format!("core missing: {}", profile.default_core_file))?;
            unsafe { libretro::LibretroCore::load(path, profile) }
        });
        rt.load_rom(&rom, profile.id, format!("{}-smoke", profile.id))
            .unwrap_or_else(|error| panic!("{}: load_rom: {error}", profile.id));

        let mut rendered = 0;
        for _ in 0..120 {
            if rt.tick().unwrap().is_some() {
                rendered += 1;
            }
        }
        assert!(
            rendered > 60,
            "{}: too few rendered frames {rendered}",
            profile.id
        );

        let core = rt.cores.get(profile.id).unwrap();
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
