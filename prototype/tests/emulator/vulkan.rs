//! Vulkan 前端阶段 1-4 的 macOS 验收检查（计划 §13）。
//!
//! 默认跑阶段 1 的纯探测项（无需 ROM）；阶段 2-4 的检查需要真实 PSP ROM
//! 与 PPSSPP assets，或对应的 3DS / GC 核心与 ROM，标 `#[ignore]` / 环境变量门控。

#![allow(dead_code)]

#[path = "../../src/libretro.rs"]
mod libretro;
#[path = "../../src/platforms.rs"]
mod platforms;
#[path = "../../src/runtime.rs"]
mod runtime;
#[path = "../../src/sim_thread.rs"]
mod sim_thread;
#[path = "../../src/vulkan_context.rs"]
mod vulkan_context;
#[path = "../../src/vulkan_frontend.rs"]
mod vulkan_frontend;
#[path = "../../src/vulkan_frame.rs"]
mod vulkan_frame;
#[path = "../../src/vulkan_platform/mod.rs"]
mod vulkan_platform;

use std::sync::Mutex;

/// 进程级 libretro / Vulkan 测试串行。
static SERIAL: Mutex<()> = Mutex::new(());

/// 同时拿 libretro 的 SERIAL 与 vulkan 测试的共享锁（vulkan_platform::TEST_LOCK）——
/// 本二进制里还编译了 vulkan_frontend 等的单元测试，它们用 TEST_LOCK。
fn accept_guard() -> (std::sync::MutexGuard<'static, ()>, std::sync::MutexGuard<'static, ()>) {
    let s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let v = vulkan_platform::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    (s, v)
}

fn psp_rom() -> Option<String> {
    std::env::var("RETROBOX_PSP_ROM").ok().filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// 阶段 1：loader 和能力探测
// ---------------------------------------------------------------------------

/// 阶段 1 验收：macOS 能识别 MoltenVK（loader 路径含 MoltenVK，且有 physical device）。
#[test]
#[ignore = "requires macOS MoltenVK and a physical Vulkan device"]
fn stage1_macos_detects_moltenvk() {
    let _g = accept_guard();
    let probe = match vulkan_frontend::probe() {
        Ok(p) => p,
        Err(e) => panic!("macOS should provide Vulkan via MoltenVK: {e}"),
    };
    eprintln!("[accept] loader: {}", probe.loader_path);
    eprintln!("[accept] instance api: {}", probe.instance_api_version);
    assert!(
        probe.loader_path.to_lowercase().contains("moltenvk"),
        "loader path should be MoltenVK: {}",
        probe.loader_path
    );
    assert!(!probe.devices.is_empty(), "no physical device");
    let dev = &probe.devices[0];
    eprintln!(
        "[accept] device: {} vendor=0x{:04x} api={} queue={:?} compute={} transfer={}",
        dev.name, dev.vendor_id, dev.api_version, dev.graphics_queue_family,
        dev.supports_compute, dev.supports_transfer
    );
    assert!(dev.graphics_queue_family.is_some());
    assert!(dev.supports_compute && dev.supports_transfer);
}

/// 阶段 1 验收：无 Vulkan 时应用仍可启动 —— 指向不存在的 loader 只返回干净
/// 的错误（不 panic），`vulkan_usable()` 为 false。
#[test]
fn stage1_missing_vulkan_is_a_clean_error() {
    let _g = accept_guard();
    let saved = std::env::var_os("RETROBOX_VULKAN_LIBRARY");
    // 环境变量优先于一切候选：指向不存在的路径 → 加载失败（干净 Err）。
    std::env::set_var("RETROBOX_VULKAN_LIBRARY", "/nonexistent/libvulkan_missing.dylib");
    let result = vulkan_frontend::probe();
    if let Some(v) = saved {
        std::env::set_var("RETROBOX_VULKAN_LIBRARY", v);
    } else {
        std::env::remove_var("RETROBOX_VULKAN_LIBRARY");
    }
    match result {
        Ok(_) => panic!("probe should fail for a missing loader path"),
        Err(e) => {
            eprintln!("[accept] missing loader -> clean error: {e}");
            assert_eq!(e.stage, "loader");
        }
    }
}

// ---------------------------------------------------------------------------
// 阶段 2：libretro Vulkan ABI
// ---------------------------------------------------------------------------

/// 阶段 2 验收：PPSSPP 能请求 Vulkan context；核心能取得 device、queue 和
/// proc address；context reset 和 destroy 不崩溃（load → context_reset →
/// 帧 → unload → context 清理返回）。
#[test]
#[ignore = "needs RETROBOX_PSP_ROM + RETROBOX_BIOS_DIR (PPSSPP assets)"]
fn stage2_ppsspp_vulkan_context_lifecycle() {
    let _g = accept_guard();
    let Some(rom) = psp_rom() else {
        panic!("RETROBOX_PSP_ROM not set");
    };
    if let Some(dir) = std::env::var_os("RETROBOX_BIOS_DIR") {
        libretro::set_system_directory(dir).unwrap();
    }
    let profile = platforms::profile_for("psp").unwrap();
    let core_path = platforms::resolve_core_path(profile).expect("ppsspp core present");
    let mut core = unsafe { libretro::LibretroCore::load(core_path, profile) }.expect("load core");
    unsafe { core.load_rom(&rom) }.expect("load rom");

    // 核心应已请求 Vulkan context；接口 ready 且字段齐全。
    assert!(libretro::hw_render_requested(), "PPSSPP did not request a Vulkan context");
    let ptr = vulkan_frontend::interface_pointer().expect("vulkan interface installed");
    let iface = unsafe { &*(ptr as *const vulkan_context::RetroHwRenderInterfaceVulkan) };
    assert_eq!(iface.interface_version, vulkan_context::RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION);
    assert_ne!(iface.device, ash::vk::Device::null());
    assert_ne!(iface.instance, ash::vk::Instance::null());
    assert_ne!(iface.queue, ash::vk::Queue::null());
    assert!(iface.get_device_proc_addr.is_some());
    assert!(iface.get_instance_proc_addr.is_some());
    eprintln!(
        "[accept] ppsspp vulkan interface: device={:?} queue={:?}",
        iface.device, iface.queue
    );

    // 跑一些帧（context_reset 已发生）然后卸载 → context destroy 不崩。
    for _ in 0..120 {
        let _ = unsafe { core.run_frame() };
    }
    unsafe { core.unload_rom() };
    drop(core);
    eprintln!("[accept] context reset + destroy ok");
}

// ---------------------------------------------------------------------------
// 阶段 3：Vulkan image 回读
// ---------------------------------------------------------------------------

/// 阶段 3 验收：PPSSPP Vulkan 画面正确显示 —— 回读帧非空、非单色（有真实画面）。
#[test]
#[ignore = "needs RETROBOX_PSP_ROM + RETROBOX_BIOS_DIR (PPSSPP assets)"]
fn stage3_readback_produces_a_real_picture() {
    use std::collections::HashSet;
    let _g = accept_guard();
    let Some(rom) = psp_rom() else {
        panic!("RETROBOX_PSP_ROM not set");
    };
    if let Some(dir) = std::env::var_os("RETROBOX_BIOS_DIR") {
        libretro::set_system_directory(dir).unwrap();
    }
    let profile = platforms::profile_for("psp").unwrap();
    let core_path = platforms::resolve_core_path(profile).expect("ppsspp core present");
    let mut core = unsafe { libretro::LibretroCore::load(core_path, profile) }.expect("load core");
    unsafe { core.load_rom(&rom) }.expect("load rom");

    let mut got = 0usize;
    let mut audio_frames = 0usize;
    let mut last: Option<libretro::VideoFrame> = None;
    for _ in 0..600 {
        let (frame, audio) = unsafe { core.run_frame() };
        audio_frames += audio.samples.len() / 2;
        if let Some(frame) = frame {
            got += 1;
            last = Some(frame);
        }
    }
    eprintln!("[accept] queue: {:?}", vulkan_frontend::queue_stats());
    eprintln!("[accept] frames={got}/600 audio_samples={audio_frames}");
    assert!(got > 100, "too few readback frames: {got}/600");
    assert!(audio_frames > 0, "no audio produced in 600 frames");
    let frame = last.expect("a readback frame");
    eprintln!("[accept] readback frame: {}x{} fmt={:?} bytes={}", frame.width, frame.height, frame.format, frame.pixels.len());
    // 不是空白/单色：统计颜色种类数。
    let colors: HashSet<[u8; 3]> = frame
        .pixels
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    eprintln!("[accept] distinct colors: {}", colors.len());
    assert!(colors.len() > 50, "frame looks blank ({} colors)", colors.len());
    // 全帧 alpha 应为 255（显示层要求不透明）。
    assert!(frame.pixels.chunks_exact(4).all(|p| p[3] == 255), "non-opaque alpha");
    assert_eq!(frame.format, libretro::PixelFormat::Rgba8);
    unsafe { core.unload_rom() };
}

// ---------------------------------------------------------------------------
// 阶段 4：后台模拟线程
// ---------------------------------------------------------------------------

/// 阶段 4 验收：UI 线程不执行同步 retro_run；UI tick 不被高负载阻塞。
#[test]
#[ignore = "needs RETROBOX_PSP_ROM + RETROBOX_BIOS_DIR (PPSSPP assets)"]
fn stage4_ui_thread_never_runs_retro_run_sync() {
    let _g = accept_guard();
    let Some(rom) = psp_rom() else { panic!("RETROBOX_PSP_ROM not set") };
    if let Some(dir) = std::env::var_os("RETROBOX_BIOS_DIR") {
        libretro::set_system_directory(dir).unwrap();
    }
    let mut rt = runtime::Runtime::new(|profile| {
        let path = platforms::resolve_core_path(profile).ok_or_else(|| "core missing".to_string())?;
        unsafe { libretro::LibretroCore::load(path, profile) }
    });
    rt.load_rom(&rom, "psp", "accept-stage4".to_string()).expect("load");
    rt.start_sim();
    assert!(rt.sim.is_some());

    let mut rendered = 0usize;
    let mut max_tick = std::time::Duration::ZERO;
    for _ in 0..4000 {
        let t0 = std::time::Instant::now();
        let got = rt.tick_frame().unwrap();
        let dt = t0.elapsed();
        if dt > max_tick { max_tick = dt; }
        if got.is_some() { rendered += 1; }
        if rendered >= 200 { break; }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    eprintln!("[accept] stage4 ticks -> rendered={rendered}, max_tick={max_tick:?}");
    assert!(rendered >= 200, "sim thread produced too few frames: {rendered}");
    assert!(max_tick < std::time::Duration::from_millis(50), "UI tick blocked: {max_tick:?}");
    rt.stop_sim();
    assert!(rt.sim.is_none());
}


/// 每个平台单独启动一个进程，持续 600 秒。
#[test]
#[ignore = "10-minute soak; needs RETROBOX_PSP_ROM + RETROBOX_BIOS_DIR"]
fn stage4_soak_10min_stability() {
    soak("psp", 55.0, 45.0);
}

#[test]
#[ignore = "10-minute soak; needs Citra, 3DS ROM and system files"]
fn citra_video_soak_10min() {
    soak("3ds", 15.0, 15.0);
}

#[test]
#[ignore = "10-minute soak; needs Dolphin, GC ROM and system files"]
fn dolphin_soak_10min() {
    soak("gc", 15.0, 15.0);
}

// 3DS / GC 可能只发布部分模拟帧。下限只检测持续出帧，不代表满速。
fn soak(platform: &str, min_produced: f64, min_rendered: f64) {
    let _g = accept_guard();
    let profile = platforms::profile_for(platform).unwrap();
    let rom = std::env::var_os(profile.rom_env_var).expect(profile.rom_env_var);
    if let Some(dir) = std::env::var_os("RETROBOX_BIOS_DIR") {
        libretro::set_system_directory(dir).unwrap();
    }
    let mut rt = runtime::Runtime::new(|profile| {
        let path = platforms::resolve_core_path(profile).ok_or_else(|| "core missing".to_string())?;
        unsafe { libretro::LibretroCore::load(path, profile) }
    });
    rt.load_rom(&rom, platform, format!("accept-soak-{platform}")).expect("load");
    assert!(vulkan_frontend::vulkan_available(), "soak requires Vulkan");
    // 可选的竞争线程，不提交 GPU 工作，在模拟线程之外占用同一队列。在启动模拟线程
    // 前复制接口，直到 stop_sim 和核心卸载前一直有效。
    let contend = std::env::var("RETROBOX_SOAK_CONTEND").as_deref() == Ok("1");
    let ptr = vulkan_frontend::interface_pointer().unwrap();
    let iface = unsafe { *ptr.cast::<vulkan_context::RetroHwRenderInterfaceVulkan>() };
    let lock = iface.lock_queue.unwrap();
    let unlock = iface.unlock_queue.unwrap();
    let mut injected = 0u64;
    rt.start_sim();

    let total = std::time::Duration::from_secs(600);
    let start = std::time::Instant::now();
    let mut rendered = 0usize;
    let mut max_tick = std::time::Duration::ZERO;
    let mut tick_count = 0usize;
    let mut last_frame_at = std::time::Instant::now();
    let mut max_gap = std::time::Duration::ZERO;
    let rss_start = rss_kb();
    let mut first_size = None;
    let mut last_sample = Vec::new();
    let mut changed_samples = 0;
    let mut non_uniform = false;
    let mut max_poll = std::time::Duration::ZERO;

    // 模拟 UI 的 60Hz 计时器：按 deadline 排程（sleep 到下一 tick 的目标时刻），
    // 避免 sleep(16ms) 实际 ~19ms 造成的假性低帧率。
    let period = std::time::Duration::from_micros(16_667);
    let mut next_deadline = std::time::Instant::now() + period;
    let mut last_log = std::time::Instant::now();
    while start.elapsed() < total {
        let t0 = std::time::Instant::now();
        let got = rt.tick_frame().unwrap();
        max_poll = max_poll.max(t0.elapsed());
        if contend && tick_count % 3 == 0 {
            unsafe { lock(iface.handle) };
            std::thread::sleep(std::time::Duration::from_micros(500));
            unsafe { unlock(iface.handle) };
            injected += 1;
        }
        let dt = t0.elapsed();
        max_tick = max_tick.max(dt);
        tick_count += 1;
        if let Some(frame) = got {
            if rendered == 0 && platform != "psp" {
                eprintln!("[soak] {platform} first frame after {:?}", start.elapsed());
                assert!(start.elapsed().as_secs() < 30, "startup too slow");
                last_frame_at = std::time::Instant::now();
            }
            first_size.get_or_insert((frame.width, frame.height));
            if platform != "psp" && rendered % 30 == 0 {
                // 每 30 帧稀疏取 RGB，排除纯色输出和全程重复同一帧。
                let sample: Vec<_> = frame.rgba.chunks_exact(4).step_by(251)
                    .map(|px| [px[0], px[1], px[2]])
                    .collect();
                non_uniform = sample.windows(2).any(|pair| pair[0] != pair[1]);
                if !last_sample.is_empty() && sample != last_sample {
                    changed_samples += 1;
                }
                last_sample = sample;
            }
            rendered += 1;
            let gap = last_frame_at.elapsed();
            if gap > max_gap { max_gap = gap; }
            last_frame_at = std::time::Instant::now();
        }
        let now = std::time::Instant::now();
        if next_deadline > now {
            std::thread::sleep(next_deadline - now);
        }
        next_deadline += period;
        if last_log.elapsed() >= std::time::Duration::from_secs(60) {
            last_log = std::time::Instant::now();
            eprintln!("[soak] size={first_size:?} max_poll={max_poll:?} changes={changed_samples} non_uniform={non_uniform} queue={:?} rss={} KB max_gap={max_gap:?}",
                      vulkan_frontend::queue_stats(), rss_kb());
            eprintln!(
                "[soak] t={:.0}s rendered={rendered} produced={} max_tick={max_tick:?} audible={}",
                start.elapsed().as_secs_f64(),
                rt.sim.as_ref().map_or(0, |s| s.produced_frames()),
                rt.audio.audible_frames()
            );
        }
    }
    max_gap = max_gap.max(last_frame_at.elapsed());
    let rss_end = rss_kb();
    let stats = vulkan_frontend::queue_stats().expect("Vulkan frontend still installed");
    eprintln!("[accept] size={first_size:?} max_poll={max_poll:?} changes={changed_samples} non_uniform={non_uniform} queue={stats:?} injected={injected}");
    let audio_submitted = rt.audio.submitted_frames();
    let audio_frames = rt.audio.audible_frames();
    let produced = rt.sim.as_ref().map_or(0, |s| s.produced_frames());
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "[accept] soak: produced={produced} ({} fps), rendered={rendered} ({} fps), {elapsed:.1}s, tick_count={tick_count}, max_tick={max_tick:?}, max_gap={max_gap:?}, audio_submitted={audio_submitted}, audio_audible={audio_frames}, rss {rss_start}->{rss_end} KB",
        produced as f64 / elapsed,
        rendered as f64 / elapsed
    );
    rt.stop_sim();
    rt.unload_game();
    assert!(!vulkan_frontend::vulkan_available());
    if platform != "psp" {
        assert!(non_uniform && changed_samples > 0, "empty or repeated video output");
    }
    assert!(produced as f64 / elapsed > min_produced, "sim produced fps too low: {}", produced as f64 / elapsed);
    assert!(rendered as f64 / elapsed > min_rendered, "rendered fps too low: {}", rendered as f64 / elapsed);
    assert!(max_tick < std::time::Duration::from_millis(50), "tick blocked: {max_tick:?}");
    assert!(max_gap < std::time::Duration::from_secs(2), "frame gap too long: {max_gap:?}");
    if std::env::var("RETROBOX_SOAK_REQUIRE_AUDIO").as_deref() == Ok("1") {
        assert!(audio_submitted > 0, "core submitted no audio during soak");
    }
    if platform != "3ds" {
        assert!(audio_submitted > 0, "core submitted no audio during soak");
    }
    assert!(stats.core_locks > injected && stats.readback_locks > 0, "missing queue traffic: {stats:?}");
    if contend {
        assert!(stats.readback_waits > 0, "readback never contended");
    }
}

fn rss_kb() -> u64 {
    // macOS: ps -o rss= -p <pid>
    let pid = std::process::id();
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok();
    out.and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

#[test]
#[ignore = "needs RETROBOX_PSP_ROM, BIOS assets and Vulkan; no resolution override"]
fn psp_reopen_uses_saved_quality_and_actual_output_size() {
    use retrobox_video::graphics::Options;
    use std::sync::Arc;
    let _g = accept_guard();
    let rom = psp_rom().expect("RETROBOX_PSP_ROM");
    libretro::set_system_directory(std::env::var_os("RETROBOX_BIOS_DIR").unwrap()).unwrap();
    let mut rt = runtime::Runtime::new(|profile| {
        let path = platforms::resolve_core_path(profile).ok_or("missing core")?;
        unsafe { libretro::LibretroCore::load(path, profile) }
    });
    let game = "psp-quality";
    Arc::make_mut(&mut rt.display_profiles).entries.insert(
        "psp".into(), Options { internal: 8, ..Default::default() },
    );
    for scale in [8, 2] {
        let load = rt.psp_loader();
        let path = std::path::PathBuf::from(&rom);
        let loaded = std::thread::spawn(move || load(&path, game, vec![])).join().unwrap().unwrap();
        rt.attach_psp(loaded, game.into());
        assert!(vulkan_frontend::vulkan_available());
        rt.start_sim();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut count = 0;
        while count < 120 && std::time::Instant::now() < until {
            if let Some(frame) = rt.tick_frame().unwrap() {
                assert_eq!(frame.width, 480 * scale);
                assert!([270 * scale, 272 * scale].contains(&frame.height));
                count += 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(count, 120);
        rt.stop_sim();
        let key = format!("game/psp/{}/{game}", rt.identity().unwrap());
        rt.unload_game();
        Arc::make_mut(&mut rt.display_profiles).entries.insert(
            key, Options { internal: 2, anisotropy: 3, upscale: 1, msaa: 1, ..Default::default() },
        );
    }
}

/// Verify that a negotiated core really invokes the paired queue callbacks.
/// Run one platform per process since libretro callbacks are global.
#[test]
#[ignore = "needs RETROBOX_QUEUE_PLATFORM, a Vulkan libretro core, assets and a user ROM"]
fn negotiated_core_uses_shared_queue_lock() {
    let _g = accept_guard();
    let platform = std::env::var("RETROBOX_QUEUE_PLATFORM").unwrap();
    let profile = platforms::profile_for(&platform).unwrap();
    let path = platforms::resolve_core_path(profile).unwrap();
    let rom = std::env::var_os(profile.rom_env_var).unwrap();
    libretro::set_system_directory(std::env::var_os("RETROBOX_BIOS_DIR").unwrap()).unwrap();
    let mut core = unsafe { libretro::LibretroCore::load(path, profile) }.unwrap();
    unsafe { core.load_rom(rom) }.unwrap();
    let mut frames = 0;
    let mut audio_frames = 0;
    let mut size = None;
    for _ in 0..180 {
        let (frame, audio) = unsafe { core.run_frame() };
        audio_frames += audio.samples.len() / 2;
        if let Some(frame) = frame {
            frames += 1;
            size = Some((frame.width, frame.height));
        }
    }
    let stats = vulkan_frontend::queue_stats().expect("Vulkan backend");
    eprintln!(
        "[accept] {platform} frames={frames} audio_frames={audio_frames} size={size:?} queue={stats:?}"
    );
    unsafe { core.unload_rom() };
    assert!(!vulkan_frontend::vulkan_available());
    assert!(frames > 0 && stats.core_locks > 0 && stats.readback_locks > 0);
}
