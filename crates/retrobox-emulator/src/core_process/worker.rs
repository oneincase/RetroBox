//! 子进程入口、父进程哨兵和 Libretro 会话。

use super::*;

// Only the worker owns this socket. Hand it to the GPU callback strictly
// during retro_run so progress and the final frame can never interleave.
static WARMUP_STREAM: Mutex<Option<Stream>> = Mutex::new(None);

pub(crate) fn report_warmup(stage: u32, done: u32, total: u32) {
    if let Ok(mut guard) = WARMUP_STREAM.lock() {
        if let Some(stream) = guard.as_mut() {
            let mut hdr = [0u8; 28];
            hdr[0] = FRAME_WARMUP;
            hdr[1] = stage as u8;
            hdr[4..8].copy_from_slice(&done.to_le_bytes());
            hdr[8..12].copy_from_slice(&total.to_le_bytes());
            let _ = stream.write_all(&hdr);
        }
    }
}

fn process_cpu_us() -> u64 {
    #[cfg(unix)]
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            let u = i64::from(usage.ru_utime.tv_sec) * 1_000_000 + i64::from(usage.ru_utime.tv_usec);
            let s = i64::from(usage.ru_stime.tv_sec) * 1_000_000 + i64::from(usage.ru_stime.tv_usec);
            return (u + s).max(0) as u64;
        }
    }
    #[cfg(windows)]
    {
        return win_backend::process_cpu_us();
    }
    #[cfg(not(windows))]
    0
}

fn current_hw_backend() -> u8 {
    if crate::libretro::hw_render_is_gl() {
        HW_BACKEND_GL
    } else if crate::libretro::hw_render_is_metal() {
        HW_BACKEND_METAL
    } else if crate::libretro::hw_render_requested() {
        HW_BACKEND_VULKAN
    } else {
        HW_BACKEND_SW
    }
}

#[cfg(unix)]
fn spawn_parent_watchdog() {
    let initial_ppid = unsafe { libc::getppid() };
    let _ = thread::Builder::new()
        .name("retrobox-parent-watch".to_owned())
        .spawn(move || loop {
            thread::sleep(Duration::from_millis(250));
            let now_ppid = unsafe { libc::getppid() };
            if now_ppid <= 1 || now_ppid != initial_ppid {
                exit_worker(0);
            }
        });
}

/// 提升当前进程的软文件描述符上限（macOS 经 Finder/Dock/`open` 启动默认仅 256，
/// 不足以同时打开 Wii U NUS 本体 + 大型更新包 + DLC 的数百个 `.app` 内容文件）。
pub fn raise_nofile_limit() {
    #[cfg(unix)]
    unsafe {
        let mut rl = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut rl) != 0 {
            return;
        }
        const TARGETS: &[libc::rlim_t] = &[65536, 16384, 10240, 4096];
        for &want in TARGETS {
            let capped = if rl.rlim_max == libc::RLIM_INFINITY {
                want
            } else {
                want.min(rl.rlim_max)
            };
            if capped <= rl.rlim_cur {
                return;
            }
            let next = libc::rlimit {
                rlim_cur: capped,
                rlim_max: rl.rlim_max,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &next) == 0 {
                return;
            }
        }
    }
}

#[cfg(unix)]
pub fn worker() -> io::Result<()> {
    use std::os::fd::AsFd;
    raise_nofile_limit();
    spawn_parent_watchdog();
    let s = if let Ok(raw_str) = std::env::var(ENV_IPC_FD) {
        let fd = raw_str.trim().parse::<i32>().map_err(|_| invalid())?;
        if fd < 3 {
            return Err(invalid());
        }
        unsafe { Stream::from(OwnedFd::from_raw_fd(fd)) }
    } else {
        Stream::from(io::stdin().as_fd().try_clone_to_owned()?)
    };
    let shm = std::env::var(ENV_SHM_FD)
        .ok()
        .and_then(|v| v.trim().parse::<i32>().ok())
        .and_then(ShmMapping::from_raw);
    run_worker_session(s, shm)
}

#[cfg(windows)]
pub fn worker() -> io::Result<()> {
    win_backend::spawn_parent_watchdog();
    let pipe_name = std::env::var(win_backend::ENV_IPC_PIPE).map_err(|_| invalid())?;
    let s = Stream::connect(&pipe_name)?;
    let slot_bytes = std::env::var(win_backend::ENV_SHM_SLOT_BYTES)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= SHM_2D_SLOT_BYTES && *n <= SHM_SLOT_BYTES)
        .unwrap_or(SHM_SLOT_BYTES);
    let shm = std::env::var(win_backend::ENV_SHM_NAME)
        .ok()
        .and_then(|name| ShmMapping::open_named(&name, slot_bytes));
    run_worker_session(s, shm)
}

#[cfg(unix)]
struct WorkerDescendantGuard;

#[cfg(unix)]
impl Drop for WorkerDescendantGuard {
    fn drop(&mut self) {
        kill_worker_descendants();
    }
}

#[cfg(any(unix, windows))]
fn run_worker_session(mut s: Stream, mut shm: Option<ShmMapping>) -> io::Result<()> {
    #[cfg(unix)]
    let _descendant_guard = WorkerDescendantGuard;
    let mut shm_slot = 0usize;
    write_ipc_greeting(&mut s)?;

    let mut args = std::env::args_os().skip(2);
    let rom = args.next().ok_or_else(invalid)?;
    let bios_arg = args.next().ok_or_else(invalid)?;
    crate::libretro::set_system_directory(&bios_arg).map_err(io::Error::other)?;
    let netplay_isolated = std::env::var_os(ENV_NETPLAY_ISOLATED).is_some_and(|v| v == "1");
    let save_arg = if netplay_isolated {
        super::prioritize_lan_thread();
        let dir = std::env::var_os(ENV_SAVE_DIR)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "netplay isolated worker requires non-empty RETROBOX_SAVE_DIR",
                )
            })?;
        if retrobox_domain::netplay::paths_overlap(&dir, Path::new(&bios_arg)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "netplay RETROBOX_SAVE_DIR must not overlap system directory",
            ));
        }
        dir
    } else {
        std::env::var_os(ENV_SAVE_DIR)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&bios_arg))
    };
    crate::libretro::set_save_directory(save_arg.clone()).map_err(io::Error::other)?;
    let platform = args.next().ok_or_else(invalid)?;
    let platform = platform.to_string_lossy().into_owned();
    let profile = platforms::profile_for(&platform).ok_or_else(invalid)?;
    use retrobox_domain::netplay::{lan_arcade_set, LAN_CPS_SETS, LAN_MAME_STEM, LAN_MAME_BUILD, LAN_FBNEO_BUILD};
    let arcade_set = if netplay_isolated && platform == "arcade" {
        Some(lan_arcade_set(Path::new(&rom)).ok_or_else(invalid)?)
    } else { None };
    let mame = arcade_set.is_some()
        && std::env::var("RETROBOX_NETPLAY_CORE").as_deref() == Ok(LAN_MAME_STEM);
    let pgm_clock = mame && arcade_set.as_deref().is_some_and(super::arcade::mame_pgm);
    let mut selected = *profile;
    if mame {
        selected.default_core_stem = LAN_MAME_STEM;
        selected.core_env_var = "RETROBOX_MAME_CORE";
    }
    let profile = &selected;
    if cfg!(target_os = "macos")
        && profile.id == "3ds"
        && !crate::libretro::three_ds_vulkan_requested()
    {
        return Err(io::Error::other(
            "3DS 实验路径要求 Vulkan 后端；请移除 RETROBOX_3DS_BACKEND=opengl 后重试",
        ));
    }
    let mut packs = (platform == "wiiu" && !netplay_isolated)
        .then(|| super::graphic_packs::PackSettings::open(&save_arg, Path::new(&rom)));
    let display_opts = std::env::var(ENV_DISPLAY_OPTS)
        .map(|s| decode_display_opts(&s))
        .unwrap_or_default();
    let dev_core_dir = dev_core_dir();
    let ipc_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(s)));
    let hook_slot = std::sync::Arc::clone(&ipc_slot);
    crate::libretro::set_startup_progress_hook(Some(Box::new(move |step, pct, detail| {
        if let Ok(mut guard) = hook_slot.lock() {
            if let Some(stream) = guard.as_mut() {
                let clean = detail.replace('\n', " ");
                let msg = format!("{}{}:{}:{}", String::from_utf8_lossy(STARTUP_PROGRESS_PREFIX), step, pct, clean);
                let _ = send(stream, msg.as_bytes());
                let _ = stream.flush();
            }
        }
    })));
    let load_res = (|| -> io::Result<(
        std::mem::ManuallyDrop<crate::libretro::LibretroCore>,
        Option<Vec<u8>>,
        bool,
        bool,
        Option<u64>,
    )> {
        let path = retrobox_domain::platform::resolve_core_path_in(profile, &dev_core_dir)
            .ok_or_else(|| {
                io::Error::other(retrobox_domain::platform::missing_core_message(
                    profile,
                    std::env::consts::OS,
                ))
            })?;
        crate::libretro::set_core_language_english(
            std::env::var("RETROBOX_LANG_EN").as_deref() == Ok("1"),
        );
        // 无论正常退出还是协议错误都不能走不安全的卸卡/析构路径。
        let mut core = std::mem::ManuallyDrop::new(
            unsafe { crate::libretro::LibretroCore::load(path, profile) }
                .map_err(io::Error::other)?,
        );
        if let Some(Ok(settings)) = &packs {
            settings.seed();
        }
        if let Some(set) = arcade_set {
            let expected = if mame { LAN_MAME_BUILD } else { LAN_FBNEO_BUILD };
            if core.identity != expected {
                return Err(io::Error::other(format!("街机联机需要 {expected}，当前为 {}", core.identity)));
            }
            if !mame && !LAN_CPS_SETS.contains(&set.as_str()) {
                core.init_fbneo_netplay_clock().map_err(io::Error::other)?;
            }
        }
        if netplay_isolated && platform == "arcade" {
            let (result, missing) = crate::libretro::capture_arcade_load(|| unsafe {
                core.load_rom_with_display(rom, display_opts)
            });
            // FBNeo can present an error screen as a loaded game with no state.
            if !missing.is_empty() && (result.is_err() || !unsafe { core.supports_save_state() }) {
                return Err(io::Error::other(format!("游戏集缺少必要文件：{}", missing.join("、"))));
            }
            result.map_err(io::Error::other)?;
            if pgm_clock {
                core.install_pgm_netplay_clock().map_err(io::Error::other)?;
            }
        } else {
            unsafe { core.load_rom_with_display(rom, display_opts) }.map_err(io::Error::other)?;
        }
        let _ = crate::libretro::set_internal_resolution(profile.id, display_opts.internal);
        let _ = crate::libretro::set_anisotropic_filtering(profile.id, display_opts.anisotropy);
        let supports_save = unsafe { core.supports_save_state() };
        let supports_sram = unsafe { core.has_sram() };
        let boot = if !netplay_isolated && supports_save {
            unsafe { core.serialize_state() }
                .ok()
                .filter(|bytes| !bytes.is_empty())
        } else {
            None
        };
        let md_irq = if netplay_isolated && platform == "megadrive" {
            let irq = core.md_irq_address();
            let mut state = unsafe { core.serialize_state() }.map_err(io::Error::other)?;
            super::md_digest::normalize(&mut state, &core.identity, irq).map_err(io::Error::other)?;
            irq
        } else {
            None
        };
        Ok((core, boot, supports_save, supports_sram, md_irq))
    })();
    crate::libretro::set_startup_progress_hook(None);
    let mut s = ipc_slot.lock().unwrap().take().unwrap();
    let (mut core, boot, supports_save, supports_sram, md_irq) = match load_res {
        Ok(v) => v,
        Err(err) => {
            let mut payload = STARTUP_ERR_PREFIX.to_vec();
            payload.extend_from_slice(err.to_string().as_bytes());
            let _ = send(&mut s, &payload);
            let _ = s.flush();
            return Err(err);
        }
    };

    send(&mut s, core.identity.as_bytes())?;
    let rate = core
        .av_info()
        .map(|a| a.sample_rate)
        .filter(|r| *r >= 4000.)
        .unwrap_or(profile.fallback_sample_rate);
    s.write_all(&(rate as u32).to_le_bytes())?;
    let fps_milli = core
        .av_info()
        .map(|a| a.fps)
        .filter(|fps| *fps > 1.0 && *fps < 1000.0)
        .map(|fps| (fps * 1000.0).round() as u32)
        .unwrap_or(0);
    s.write_all(&fps_milli.to_le_bytes())?;
    let disc = crate::libretro::disc_status();
    let hw_backend = current_hw_backend();
    let caps_flags = (supports_save as u8) | ((supports_sram as u8) << 1);
    s.write_all(&[caps_flags, hw_backend, disc.is_some() as u8])?;
    if let Some((cur, total)) = disc {
        s.write_all(&cur.to_le_bytes())?;
        s.write_all(&total.to_le_bytes())?;
    }
    let init_opts = encode_options(&crate::libretro::core_option_entries());
    send(&mut s, &init_opts)?;
    let init_sensor_mask = crate::libretro::sensor_active_mask();
    let init_meta = encode_input_meta(
        init_sensor_mask,
        &crate::libretro::captured_input_descriptors(),
        &crate::libretro::captured_controller_info(),
    );
    send(&mut s, &init_meta)?;
    let _ = s.flush();

    let mut last_fps_milli = fps_milli;
    let mut last_rate_u32 = rate as u32;
    let mut last_extra_rumble = [(0u16, 0u16); MAX_CONTROLLER_PORTS - 1];
    let mut last_sensor_mask = init_sensor_mask;
    let mut telemetry_tick = 0u64;
    let mut exec_count = 0u64;
    let mut cached_cpu_us = process_cpu_us();
    let mut audio_buffer = Vec::new();
    let mut reply_buf: Vec<u8> = Vec::with_capacity(8192);
    loop {
        let mut op = [0];
        if s.read(&mut op)? == 0 {
            return Ok(());
        }
        match op[0] {
            QUIT => {
                // 对依赖宿主退卡回调落盘缓冲存档的核心（如 Cemu mlc01 / Vita3K ux0），在退出前刷盘卸载；
                // `core` 仍保持 `ManuallyDrop` 以绕过可能导致进程崩溃的 C++ 静态析构。
                if matches!(profile.id, "wiiu" | "psv") {
                    unsafe { core.unload_rom(); }
                }
                drop(s);
                return Ok(());
            }
            DIGEST => {
                let state_opt = unsafe { core.serialize_state() }
                    .ok()
                    .filter(|b| !b.is_empty());
                let sram_opt = unsafe { core.sram_snapshot() };
                let mut pkt = [0u8; 1 + 4 + 32 + 1 + 4 + 32 + 8];
                if let Some(mut state_bytes) = state_opt {
                    if md_irq.is_some() {
                        super::md_digest::normalize(&mut state_bytes, &core.identity, md_irq)
                            .map_err(io::Error::other)?;
                    }
                    pkt[0] = 1;
                    pkt[1..5].copy_from_slice(&(state_bytes.len() as u32).to_le_bytes());
                    let hash = retrobox_domain::netplay::sha256_bytes(&state_bytes);
                    pkt[5..37].copy_from_slice(&hash);
                }
                if let Some(ref sram_bytes) = sram_opt {
                    pkt[37] = 1;
                    pkt[38..42].copy_from_slice(&(sram_bytes.len() as u32).to_le_bytes());
                    let hash = retrobox_domain::netplay::sha256_bytes(sram_bytes);
                    pkt[42..74].copy_from_slice(&hash);
                }
                pkt[74..82].copy_from_slice(&exec_count.to_le_bytes());
                s.write_all(&pkt)?;
                let _ = s.flush();
            }
            WORKER_STATS => {
                s.write_all(&exec_count.to_le_bytes())?;
                let _ = s.flush();
            }
            SAVE => {
                if netplay_isolated {
                    send(&mut s, &[])?;
                } else {
                    send(
                        &mut s,
                        &unsafe { core.serialize_state() }.unwrap_or_default(),
                    )?;
                }
            }
            SRAM => {
                if netplay_isolated {
                    send(&mut s, &[])?;
                } else {
                    send(
                        &mut s,
                        &unsafe { core.sram_snapshot() }.unwrap_or_default(),
                    )?;
                }
            }
            RESTORE_SRAM => {
                let data = receive(&mut s, LIMIT)?;
                let ok = if netplay_isolated {
                    false
                } else {
                    unsafe { core.restore_sram(&data) }
                };
                s.write_all(&[ok as u8])?;
            }
            KEY_EVENT => {
                let mut down = [0u8; 1];
                s.read_exact(&mut down)?;
                let key = String::from_utf8(receive(&mut s, 256)?).unwrap_or_default();
                if netplay_isolated {
                    s.write_all(&[0])?;
                } else {
                    crate::libretro::send_keyboard_event(down[0] != 0, &key);
                    s.write_all(&[1])?;
                }
            }
            DISC_STATUS => {
                if let Some((cur, total)) = crate::libretro::disc_status() {
                    s.write_all(&[1])?;
                    s.write_all(&cur.to_le_bytes())?;
                    s.write_all(&total.to_le_bytes())?;
                } else {
                    s.write_all(&[0])?;
                }
            }
            DISC_SET => {
                let idx = number(&mut s)?;
                if netplay_isolated {
                    s.write_all(&[0])?;
                    send(&mut s, b"disc changes disabled in netplay mode")?;
                } else {
                    match crate::libretro::set_disc_index(idx) {
                        Ok(()) => {
                            let (cur, total) = crate::libretro::disc_status().unwrap_or((idx, idx + 1));
                            let mut payload = Vec::with_capacity(8);
                            payload.extend_from_slice(&cur.to_le_bytes());
                            payload.extend_from_slice(&total.to_le_bytes());
                            s.write_all(&[1])?;
                            send(&mut s, &payload)?;
                        }
                        Err(e) => {
                            s.write_all(&[0])?;
                            send(&mut s, e.as_bytes())?;
                        }
                    }
                }
            }
            OPTIONS_LIST => {
                let bytes = encode_options(&crate::libretro::core_option_entries());
                send(&mut s, &bytes)?;
            }
            OPTIONS_SET => {
                let key = String::from_utf8(receive(&mut s, 4096)?).map_err(|_| invalid())?;
                let val = String::from_utf8(receive(&mut s, 4096)?).map_err(|_| invalid())?;
                if netplay_isolated {
                    s.write_all(&[0])?;
                    send(&mut s, b"core option changes disabled in netplay mode")?;
                } else {
                    let save = match &mut packs {
                        Some(settings) if key.starts_with("cemu_zgp_") => settings.as_mut()
                            .map_err(|e| e.to_string())
                            .and_then(|p| p.change(&key, &val, &crate::libretro::core_option_entries())),
                        _ => Ok(()),
                    };
                    match save.and_then(|_| crate::libretro::set_core_option(&key, &val)) {
                        Ok(()) => {
                            let bytes = encode_options(&crate::libretro::core_option_entries());
                            s.write_all(&[1])?;
                            send(&mut s, &bytes)?;
                        }
                        Err(e) => {
                            s.write_all(&[0])?;
                            send(&mut s, e.as_bytes())?;
                        }
                    }
                }
            }
            OPTIONS_RESET => {
                if let Some(settings) = &mut packs {
                    if settings.as_mut().map_or(true, |p| p.reset().is_err()) {
                        send(&mut s, &[])?;
                        continue;
                    }
                }
                if !netplay_isolated {
                    crate::libretro::reset_core_options();
                }
                let bytes = encode_options(&crate::libretro::core_option_entries());
                send(&mut s, &bytes)?;
            }
            LOAD | RESET => {
                let data;
                let state = if op[0] == LOAD {
                    data = receive(&mut s, LIMIT)?;
                    Some(data.as_slice())
                } else {
                    boot.as_deref()
                };
                let ok = if netplay_isolated {
                    false
                } else {
                    state.is_some_and(|b| unsafe { core.unserialize_state(b) }.is_ok())
                };
                s.write_all(&[ok as u8])?;
            }
            SET_CONTROLLER_DEVICE => {
                let mut raw = [0u8; 8];
                s.read_exact(&mut raw)?;
                let port = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                let dev = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
                let ok = if netplay_isolated {
                    false
                } else {
                    core.set_controller_port_device(port, dev)
                };
                s.write_all(&[ok as u8])?;
            }
            SENSORS_SET => {
                let mut raw = [0u8; MAX_CONTROLLER_PORTS * 6 * 4];
                s.read_exact(&mut raw)?;
                if netplay_isolated {
                    s.write_all(&[0])?;
                } else {
                    let mut sensors = [NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS];
                    for (p_idx, port_chunk) in raw.chunks_exact(24).enumerate() {
                        for (c_idx, f_chunk) in port_chunk.chunks_exact(4).enumerate() {
                            sensors[p_idx][c_idx] = f32::from_le_bytes([
                                f_chunk[0], f_chunk[1], f_chunk[2], f_chunk[3],
                            ]);
                        }
                    }
                    core.set_sensors(&sensors);
                    s.write_all(&[1])?;
                }
            }
            FRAME => {
                let mut b = [0u8; 6 + PORTS_WIRE_LEN];
                s.read_exact(&mut b)?;
                let _port_count = b[0];
                let ptr_flag = if netplay_isolated { 0 } else { b[1] };
                let px = if netplay_isolated {
                    0
                } else {
                    i16::from_le_bytes([b[2], b[3]])
                };
                let py = if netplay_isolated {
                    0
                } else {
                    i16::from_le_bytes([b[4], b[5]])
                };
                let ports = decode_ports(&b[6..]);
                core.set_inputs(&ports);
                core.set_pointer((ptr_flag != 0).then(|| PointerInput {
                    x: px,
                    y: py,
                    pressed: ptr_flag == 1,
                }));
                if pgm_clock {
                    crate::libretro::pgm_clock::set_frame(exec_count);
                }
                exec_count = exec_count.saturating_add(1);
                let mut run = || unsafe {
                    core.run_frame_into_shm(std::mem::take(&mut audio_buffer), |need| {
                        shm.as_mut().and_then(|m| m.slot_mut(shm_slot, need))
                    })
                };
                let (worker_frame, audio) = if profile.id == "wiiu" {
                    *WARMUP_STREAM.lock().unwrap() = Some(s);
                    let result = run();
                    s = WARMUP_STREAM.lock().unwrap().take().unwrap();
                    result
                } else {
                    run()
                };
                let base_aspect = core.av_info().map_or(0., |info| info.aspect_ratio);
                let aspect_for_rot = |rot: u32| -> f32 {
                    if rot % 2 == 1 && base_aspect > 0. {
                        1. / base_aspect
                    } else {
                        base_aspect
                    }
                };
                let (used_slot, w, h, aspect, io_surface_id, inline_rgba) = match worker_frame {
                    crate::libretro::WorkerFrame::DirectShm {
                        width,
                        height,
                        rotation,
                    } => {
                        let used = shm_slot as u8;
                        shm_slot = (shm_slot + 1) % SHM_SLOTS;
                        (used, width, height, aspect_for_rot(rotation), 0u32, Vec::new())
                    }
                    crate::libretro::WorkerFrame::Duped {
                        width,
                        height,
                        rotation,
                    } => (
                        SHM_SLOT_DUPED,
                        width,
                        height,
                        aspect_for_rot(rotation),
                        0u32,
                        Vec::new(),
                    ),
                    crate::libretro::WorkerFrame::IoSurface {
                        id,
                        width,
                        height,
                        rotation,
                    } => (
                        SHM_SLOT_IOSURFACE_ID,
                        width,
                        height,
                        aspect_for_rot(rotation),
                        id,
                        Vec::new(),
                    ),
                    crate::libretro::WorkerFrame::Rgba {
                        pixels,
                        width,
                        height,
                        rotation,
                    } => {
                        let asp = aspect_for_rot(rotation);
                        if !pixels.is_empty() {
                            if let Some(m) = shm.as_mut() {
                                if m.write_slot(shm_slot, &pixels) {
                                    let used = shm_slot as u8;
                                    shm_slot = (shm_slot + 1) % SHM_SLOTS;
                                    (used, width, height, asp, 0u32, Vec::new())
                                } else {
                                    (u8::MAX, width, height, asp, 0u32, pixels)
                                }
                            } else {
                                (u8::MAX, width, height, asp, 0u32, pixels)
                            }
                        } else {
                            (u8::MAX, 0, 0, 0.0, 0u32, Vec::new())
                        }
                    }
                    crate::libretro::WorkerFrame::Empty => {
                        (u8::MAX, 0, 0, 0.0, 0u32, Vec::new())
                    }
                };
                let disc_now = crate::libretro::disc_status();
                let live_av = core.av_info();
                let cur_fps_milli = live_av
                    .map(|a| a.fps)
                    .filter(|f| *f > 1.0 && *f < 1000.0)
                    .map(|f| (f * 1000.0).round() as u32)
                    .unwrap_or(last_fps_milli);
                let cur_rate_u32 = live_av
                    .map(|a| a.sample_rate)
                    .filter(|r| *r >= 4000.0)
                    .map(|r| r.round() as u32)
                    .unwrap_or(last_rate_u32);
                let av_changed = cur_fps_milli != last_fps_milli || cur_rate_u32 != last_rate_u32;
                if av_changed {
                    last_fps_milli = cur_fps_milli;
                    last_rate_u32 = cur_rate_u32;
                }
                let lost = crate::libretro::core_lost();
                let shutdown = crate::libretro::core_shutdown_requested();
                let core_msg = crate::libretro::take_core_message()
                    .filter(|m| m.level >= 2 || lost || shutdown)
                    .map(|m| m.text);
                let all_rumbles = crate::libretro::port_rumble_states();
                let (rumble_strong, rumble_weak) = all_rumbles[0];
                let extra_now: [(u16, u16); MAX_CONTROLLER_PORTS - 1] =
                    [all_rumbles[1], all_rumbles[2], all_rumbles[3]];
                let extra_changed = extra_now != last_extra_rumble
                    || extra_now.iter().any(|&(st, wk)| st != 0 || wk != 0);
                last_extra_rumble = extra_now;
                let cur_sensor_mask = crate::libretro::sensor_active_mask();
                let sensor_changed = cur_sensor_mask != last_sensor_mask;
                last_sensor_mask = cur_sensor_mask;

                let status_flags = (u8::from(lost) * FRAME_STATUS_CORE_LOST)
                    | (u8::from(shutdown) * FRAME_STATUS_SHUTDOWN)
                    | (u8::from(core_msg.is_some()) * FRAME_STATUS_MESSAGE)
                    | (u8::from(av_changed) * FRAME_STATUS_AV_UPDATE)
                    | (u8::from(extra_changed) * FRAME_STATUS_MULTI_RUMBLE)
                    | (u8::from(sensor_changed) * FRAME_STATUS_SENSORS);
                let backend = current_hw_backend();
                if telemetry_tick == 0 || telemetry_tick % 15 == 0 {
                    cached_cpu_us = process_cpu_us();
                }
                telemetry_tick = telemetry_tick.wrapping_add(1);
                let cpu_us = cached_cpu_us;

                // 合并整帧响应至单块连续缓冲，一次 write_all 系统调用发完（原需 4-6 次）。
                reply_buf.clear();
                let mut hdr = [0u8; 36];
                hdr[0] = used_slot;
                hdr[1] = status_flags;
                hdr[2] = backend;
                hdr[3] = disc_now.is_some() as u8;
                hdr[4..8].copy_from_slice(&w.to_le_bytes());
                hdr[8..12].copy_from_slice(&h.to_le_bytes());
                hdr[12..16].copy_from_slice(&aspect.to_bits().to_le_bytes());
                hdr[16..24].copy_from_slice(&cpu_us.to_le_bytes());
                hdr[24..26].copy_from_slice(&rumble_strong.to_le_bytes());
                hdr[26..28].copy_from_slice(&rumble_weak.to_le_bytes());
                let hdr_len = if let Some((cur, total)) = disc_now {
                    hdr[28..32].copy_from_slice(&cur.to_le_bytes());
                    hdr[32..36].copy_from_slice(&total.to_le_bytes());
                    36
                } else {
                    28
                };
                reply_buf.extend_from_slice(&hdr[..hdr_len]);
                if io_surface_id != 0 {
                    reply_buf.extend_from_slice(&io_surface_id.to_le_bytes());
                } else if !inline_rgba.is_empty() && used_slot == u8::MAX {
                    reply_buf.extend_from_slice(&inline_rgba);
                }
                let audio_byte_len = audio.samples.len() * 2;
                if audio_byte_len > LIMIT {
                    return Err(invalid());
                }
                reply_buf.extend_from_slice(&(audio_byte_len as u32).to_le_bytes());
                extend_i16_le_bytes(&mut reply_buf, &audio.samples);
                audio_buffer = audio.samples;
                if let Some(msg_text) = core_msg {
                    let mb = msg_text.as_bytes();
                    if mb.len() > LIMIT {
                        return Err(invalid());
                    }
                    reply_buf.extend_from_slice(&(mb.len() as u32).to_le_bytes());
                    reply_buf.extend_from_slice(mb);
                }
                if av_changed {
                    reply_buf.extend_from_slice(&cur_fps_milli.to_le_bytes());
                    reply_buf.extend_from_slice(&cur_rate_u32.to_le_bytes());
                }
                if extra_changed {
                    for &(st, wk) in &extra_now {
                        reply_buf.extend_from_slice(&st.to_le_bytes());
                        reply_buf.extend_from_slice(&wk.to_le_bytes());
                    }
                }
                if sensor_changed {
                    reply_buf.push(cur_sensor_mask);
                }
                s.write_all(&reply_buf)?;
            }
            _ => return Err(invalid()),
        }
    }
}

#[cfg(not(any(unix, windows)))]
pub fn worker() -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
