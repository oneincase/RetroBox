use super::*;

#[test]
fn unix_raise_nofile_limit_ensures_headroom_for_wiiu_nus() {
    #[cfg(unix)]
    {
        raise_nofile_limit();
        unsafe {
            let mut rl = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut rl), 0);
            let min_expected = if rl.rlim_max == libc::RLIM_INFINITY {
                4096
            } else {
                4096.min(rl.rlim_max)
            };
            assert!(
                rl.rlim_cur >= min_expected,
                "expected rlim_cur >= {min_expected}, got {}",
                rl.rlim_cur
            );
        }
    }
}

#[test]
fn worker_startup_error_and_eof_are_readable() {
    let mut msg = STARTUP_ERR_PREFIX.to_vec();
    msg.extend_from_slice("缺少 NES 核心".as_bytes());
    let err = decode_handshake_identity(msg).unwrap_err();
    assert_eq!(err.to_string(), "缺少 NES 核心");

    assert_eq!(
        decode_handshake_identity(b"FCEUmm 1.0".to_vec()).unwrap(),
        "FCEUmm 1.0"
    );

    let eof = map_handshake_io_error(io::Error::from(io::ErrorKind::UnexpectedEof));
    assert!(!eof.to_string().contains("failed to fill whole buffer"));
    assert!(eof.to_string().contains("Worker exited"));
}

#[test]
fn isolated_worker_routing_covers_all_desktop_platforms_with_override() {
    let expected_default = cfg!(any(
        target_os = "macos",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "windows"
    ));
    for profile in platforms::PROFILES {
        assert_eq!(uses_isolated_worker_with_override(profile.id, None), expected_default);
    }
    assert_eq!(
        uses_isolated_worker_with_override("nds", Some("1")),
        expected_default
    );
    assert_eq!(
        uses_isolated_worker_with_override("dreamcast", Some("1")),
        expected_default
    );
    assert_eq!(
        uses_isolated_worker_with_override("3ds", Some("1")),
        expected_default
    );
    assert!(!uses_isolated_worker_with_override("nes", Some("1")));
    assert!(!uses_isolated_worker_with_override("psp", Some("1")));
    assert!(!uses_isolated_worker_with_override("ps1", Some("1")));
    assert!(!uses_isolated_worker_with_override("", None));
}

#[test]
fn linux_dev_shm_budget_selects_full_compact_or_inline_fallback() {
    assert_eq!(select_shm_slot_bytes(None), Some(SHM_SLOT_BYTES));
    assert_eq!(
        select_shm_slot_bytes(Some(128 * 1024 * 1024)),
        Some(SHM_SLOT_BYTES)
    );
    // 容器默认 /dev/shm = 64 MiB：应优雅降级至双 16 MiB（1440p），不崩溃。
    assert_eq!(
        select_shm_slot_bytes(Some(64 * 1024 * 1024)),
        Some(SHM_COMPACT_SLOT_BYTES)
    );
    // 极端受限容器（< 36 MiB）：自动回退管道内联。
    assert_eq!(select_shm_slot_bytes(Some(24 * 1024 * 1024)), None);
}

#[test]
fn ipc_options_encode_decode_roundtrip() {
    let input = vec![CoreOptionEntry {
        key: "melonds_screen_layout".into(),
        desc: "Screen Layout".into(),
        desc_zh: "双屏排列布局".into(),
        info: "Choose DS screen layout".into(),
        info_zh: "切换上下或左右双屏".into(),
        values: vec![
            ("Top/Bottom".into(), "Top/Bottom".into()),
            ("Hybrid Top".into(), "Hybrid Top".into()),
        ],
        values_zh: vec!["上下排列".into(), "大屏主上 + 混合小屏".into()],
        default_value: "Top/Bottom".into(),
        current_value: "Hybrid Top".into(),
    }];
    let bytes = encode_options(&input);
    let decoded = decode_options(&bytes).unwrap();
    assert_eq!(decoded, input);
}

#[test]
fn display_opts_roundtrip_and_clamping() {
    let raw = encode_display_opts(DisplayOptions {
        internal: 4,
        anisotropy: 3,
        upscale: 2,
        msaa: 1,
        ..Default::default()
    });
    let parsed = decode_display_opts(&raw);
    assert_eq!((parsed.internal, parsed.anisotropy, parsed.upscale, parsed.msaa), (4, 3, 2, 1));
    let clamped = decode_display_opts("99,99,99,99");
    assert_eq!((clamped.internal, clamped.anisotropy, clamped.upscale, clamped.msaa), (8, 4, 4, 3));
}

#[test]
fn sidecar_vulkan_library_prefers_bundled_resources_and_dev_fallback() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("retrobox-mvk-test-{stamp}"));
    let macos = root.join("RetroBox.app/Contents/MacOS");
    let resources = root.join("RetroBox.app/Contents/Resources");
    let dev_dir = root.join("platforms/macos");
    std::fs::create_dir_all(&macos).unwrap();
    std::fs::create_dir_all(&resources).unwrap();
    std::fs::create_dir_all(&dev_dir).unwrap();

    let exe = macos.join("retrobox");
    std::fs::write(&exe, b"").unwrap();
    std::fs::write(dev_dir.join("libMoltenVK.dylib"), b"dev").unwrap();

    let three_ds = platforms::profile_for("3ds").unwrap();
    assert_eq!(
        resolve_sidecar_vulkan_library_in(&exe, three_ds, &dev_dir).as_deref(),
        Some(dev_dir.join("libMoltenVK.dylib").as_path())
    );

    let dc = platforms::profile_for("dreamcast").unwrap();
    std::fs::write(resources.join(dc.default_core_filename()), b"dc").unwrap();
    std::fs::write(resources.join("libMoltenVK.dylib"), b"res").unwrap();
    assert_eq!(
        resolve_sidecar_vulkan_library_in(&exe, dc, &dev_dir).as_deref(),
        Some(resources.join("libMoltenVK.dylib").as_path())
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn bundled_jre_lookup_covers_windows_linux_and_macos_layouts() {
    let root = std::env::temp_dir().join(format!(
        "retrobox-jre-lookup-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let win_bin = root.join("win/jre/bin");
    std::fs::create_dir_all(&win_bin).unwrap();
    let win_exe = root.join("win/retrobox.exe");
    std::fs::write(&win_exe, b"").unwrap();
    std::fs::write(win_bin.join("javaw.exe"), b"").unwrap();
    assert_eq!(resolve_bundled_jre_dir_in(&win_exe), Some(root.join("win/jre")));

    let linux_jre = root.join("appdir/usr/lib/retrobox/jre/bin");
    let linux_bin = root.join("appdir/usr/bin");
    std::fs::create_dir_all(&linux_jre).unwrap();
    std::fs::create_dir_all(&linux_bin).unwrap();
    let linux_exe = linux_bin.join("retrobox");
    std::fs::write(&linux_exe, b"").unwrap();
    std::fs::write(linux_jre.join("java"), b"").unwrap();
    assert_eq!(
        resolve_bundled_jre_dir_in(&linux_exe),
        Some(linux_bin.join("../lib/retrobox/jre"))
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn shm_mapping_roundtrip_and_nonblocking_actor_shutdown_while_worker_hangs() {
    let mut shm = ShmMapping::create().expect("posix shm_open available");
    let payload = vec![42u8; 4096];
    assert!(shm.write_slot(0, &payload));
    assert_eq!(shm.read_slot(0, payload.len()).unwrap(), payload);

    // 模拟子端读取彻底卡死（永不回包），验证 shutdown_async() + socket shutdown
    // 在毫秒级解除阻塞并立即释放句柄，绝不拖死 UI 或后台队列。
    let (s_parent, s_child) = Stream::pair().unwrap();
    let state = Arc::new(RemoteState {
        warmup: None,
        rate: 44100.0,
        fps: 60.0,
        live_fps_milli: AtomicU32::new(60_000),
        running: AtomicBool::new(true),
        pump_enabled: AtomicBool::new(true),
        paused: AtomicBool::new(false),
        ports: Mutex::default(),
        point: AtomicU64::new(0),
        tap_point: AtomicU64::new(0),
        speed: AtomicU32::new(1),
        ticks: AtomicU64::new(0),
        core_lost: AtomicBool::new(false),
        worker_cpu_us: AtomicU64::new(0),
        hw_backend: AtomicU8::new(0),
        disc_status: AtomicU64::new(0),
        rumble: AtomicU32::new(0),
        port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
        sensor_active_mask: AtomicU8::new(0),
        sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
        sensors_dirty: AtomicBool::new(false),
        pacing_offset_ns: AtomicI64::new(0),
        worker_lost: Mutex::new(None),
        cached_options: Mutex::new(Vec::new()),
        input_descriptors: Mutex::new(Vec::new()),
        controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
        frames: Mutex::new(VecDeque::new()),
        frame_wakeup: Mutex::new(None),
        lan_audio: Default::default(),
        key_events: Mutex::new(VecDeque::new()),
        frame_seq: AtomicU64::new(0),
        netplay: None,
    });
    let (ctrl_tx, ctrl_rx) = mpsc::channel();
    let shutdown_fd = s_parent.try_clone().ok();
    let actor_state = Arc::clone(&state);
    let actor = thread::spawn(move || actor_loop(s_parent, None, actor_state, ctrl_rx));

    // 等 actor 发出第一帧请求并阻塞在 socket read 上
    thread::sleep(Duration::from_millis(20));
    let remote = Remote {
        graphic_pack_paths: Default::default(),
        arcade_files: None,
        identity: "hung-test".into(),
        rate: 44100.0,
        fps: Some(60.0),
        supports_save_state: false,
        supports_sram: false,
        state,
        ctrl_tx,
        shutdown_fd: Mutex::new(shutdown_fd),
        actor: Mutex::new(Some(actor)),
        child: Mutex::new(None),
        reaper: Mutex::new(None),
        quit_grace: DEFAULT_QUIT_GRACE_WINDOW,
        save_dir: None,
        _shm: None,
    };
    let t0 = Instant::now();
    remote.shutdown_async();
    assert!(
        t0.elapsed() < Duration::from_millis(50),
        "shutdown_async blocked for {:?}",
        t0.elapsed()
    );
    drop(s_child);
}

#[cfg(unix)]
#[test]
fn reaper_kills_and_reaps_stuck_child_process_without_zombie() {
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    let mut cmd = Command::new("/bin/sleep");
    cmd.arg("30");
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
    let child = cmd.spawn().expect("spawn sleep child");
    let pid = child.id() as libc::pid_t;
    spawn_reaper(Some(SpawnedChild { child }), None);
    // reaper 会在 120ms 优雅窗口后发 kill(-pgid, SIGKILL) 并 wait() 回收，绝不遗留僵尸进程。
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut reaped = false;
    while Instant::now() < deadline {
        let alive = unsafe { libc::kill(pid, 0) == 0 };
        if !alive {
            reaped = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(reaped, "stuck child process {pid} was not killed and reaped");
}

#[cfg(unix)]
#[test]
fn reaper_kills_worker_grandchild_even_when_worker_exits_cleanly() {
    use std::io::Read as _;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let mut cmd = Command::new("/bin/sh");
    cmd.args([
        "-c",
        "sleep 30 </dev/null >/dev/null 2>&1 & echo $! >&2; exit 0",
    ]);
    cmd.stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().expect("spawn sh worker");
    let mut err_out = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err_out)
        .expect("read grandchild pid");
    let grandchild: libc::pid_t = err_out.trim().parse().expect("parse grandchild pid");
    assert!(grandchild > 1);
    assert_eq!(
        unsafe { libc::kill(grandchild, 0) },
        0,
        "grandchild {grandchild} should still be alive before reap"
    );

    reap_child_and_tree(Some(SpawnedChild { child }), None);

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut dead = false;
    while Instant::now() < deadline {
        if unsafe { libc::kill(grandchild, 0) != 0 } {
            dead = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        dead,
        "grandchild {grandchild} survived cleanly-exited worker shutdown"
    );
}

#[cfg(unix)]
#[test]
fn worker_self_cleanup_kills_direct_children_before_exit() {
    use std::io::Read as _;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", "sleep 30 </dev/null >/dev/null 2>&1 & echo $!; sleep 30"]);
    cmd.stdout(Stdio::piped());
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().expect("spawn helper");
    let mut line = [0u8; 32];
    let n = child.stdout.take().unwrap().read(&mut line).expect("read pid");
    let grandchild: libc::pid_t = std::str::from_utf8(&line[..n])
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // 验证 kill_worker_descendants 逻辑的等价进程树枚举（基于当前进程自身子孙集合）。
    let my_pid = unsafe { libc::getpid() };
    let my_pgid = unsafe { libc::getpgrp() };
    let direct_children = collect_unix_worker_descendants(my_pid, my_pgid);
    let worker_pid = child.id() as libc::pid_t;
    assert!(
        direct_children.contains(&worker_pid) && direct_children.contains(&grandchild),
        "expected worker {worker_pid} and grandchild {grandchild} in {direct_children:?}"
    );
    // 用 worker 进程组做最终清理，确认 grandchild 也同步消失。
    kill_process_tree(worker_pid as u32);
    let _ = child.wait();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut dead = false;
    while Instant::now() < deadline {
        if unsafe { libc::kill(grandchild, 0) != 0 } {
            dead = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(dead, "grandchild {grandchild} was not cleaned up");
}

fn headless_remote() -> Remote {
    let state = Arc::new(RemoteState {
        warmup: None,
        rate: 44100.0,
        fps: 60.0,
        live_fps_milli: AtomicU32::new(60_000),
        running: AtomicBool::new(false),
        pump_enabled: AtomicBool::new(false),
        paused: AtomicBool::new(false),
        ports: Mutex::default(),
        point: AtomicU64::new(0),
        tap_point: AtomicU64::new(0),
        speed: AtomicU32::new(1),
        ticks: AtomicU64::new(0),
        core_lost: AtomicBool::new(false),
        worker_cpu_us: AtomicU64::new(0),
        hw_backend: AtomicU8::new(0),
        disc_status: AtomicU64::new(0),
        rumble: AtomicU32::new(0),
        port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
        sensor_active_mask: AtomicU8::new(0),
        sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
        sensors_dirty: AtomicBool::new(false),
        pacing_offset_ns: AtomicI64::new(0),
        worker_lost: Mutex::new(None),
        cached_options: Mutex::new(Vec::new()),
        input_descriptors: Mutex::new(Vec::new()),
        controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
        frames: Mutex::new(VecDeque::new()),
        frame_wakeup: Mutex::new(None),
        lan_audio: Default::default(),
        key_events: Mutex::new(VecDeque::new()),
        frame_seq: AtomicU64::new(0),
        netplay: None,
    });
    let (ctrl_tx, _ctrl_rx) = mpsc::channel();
    Remote {
        graphic_pack_paths: Default::default(),
        arcade_files: None,
        identity: "fifo-test".into(),
        rate: 44100.0,
        fps: Some(60.0),
        supports_save_state: false,
        supports_sram: false,
        state,
        ctrl_tx,
        shutdown_fd: Mutex::new(None),
        actor: Mutex::new(None),
        child: Mutex::new(None),
        reaper: Mutex::new(None),
        quit_grace: DEFAULT_QUIT_GRACE_WINDOW,
        save_dir: None,
        #[cfg(any(unix, windows))]
        _shm: None,
    }
}

#[test]
fn clear_controls_releases_remote_keys_and_discards_unsampled_buttons() {
    let remote = Arc::new(headless_remote());
    let mut runtime = crate::runtime::Runtime::new_headless(|_| unreachable!());
    runtime.remote = Some(remote.clone());
    runtime.set_keyboard_key("p", true);
    let touch = Some(PointerInput { x: 10, y: 20, pressed: true });
    remote.send_input(1, touch);
    runtime.cancel_touch();
    assert_eq!(remote.state.point.load(Ordering::Acquire), 0);
    assert_eq!(remote.state.tap_point.load(Ordering::Acquire), 0);
    assert_eq!(remote.state.ports.lock().unwrap().sample()[0].buttons, 1);
    remote.send_input(2, touch);
    runtime.clear_controls();
    assert_eq!(remote.state.point.load(Ordering::Acquire), 0);
    assert_eq!(remote.state.tap_point.load(Ordering::Acquire), 0);
    assert_eq!(remote.state.ports.lock().unwrap().sample()[0].buttons, 0);
    let events = remote.state.key_events.lock().unwrap();
    assert_eq!(
        events.iter().cloned().collect::<Vec<_>>(),
        [(true, "p".into()), (false, "p".into())]
    );
}

#[test]
fn remote_try_frame_drains_in_strict_fifo_order() {
    let remote = headless_remote();
    {
        let mut q = remote.state.frames.lock().unwrap();
        for seq in 1..=3u64 {
            q.push_back(SimFrame {
                queued_at: Instant::now(),
                width: 1,
                height: 1,
                rgba: Arc::new(vec![seq as u8; 4]),
                io_surface_id: 0,
                ahb_ptr: 0,
                io_surface_lease: None,
                aspect: 1.0,
                audio: Vec::new(),
                sample_rate: 44100.0,
                frame_seq: seq,
                pts_ns: seq * 16_666_667,
                speed_multiplier: 1,
                duped: false,
            });
        }
    }
    assert_eq!(remote.try_frame().unwrap().frame_seq, 1);
    assert_eq!(remote.try_frame().unwrap().frame_seq, 2);
    assert_eq!(remote.try_frame().unwrap().frame_seq, 3);
    assert!(remote.try_frame().is_none());
}

#[test]
fn frame_ports_wire_encoding_roundtrips_all_four_ports_and_sticks() {
    let ports = [
        ControllerInput {
            buttons: 0xA55A,
            lx: 12_000,
            ly: -32_767,
            rx: -4_567,
            ry: 32_767,
        },
        ControllerInput {
            buttons: 1 << 3,
            lx: -100,
            ly: 200,
            rx: 300,
            ry: -400,
        },
        ControllerInput {
            buttons: 0x00FF,
            lx: 0,
            ly: 0,
            rx: 15_000,
            ry: -15_000,
        },
        ControllerInput {
            buttons: 0x8001,
            lx: -32_000,
            ly: 31_000,
            rx: 1,
            ry: -1,
        },
    ];
    let encoded = encode_ports(&ports);
    let decoded = decode_ports(&encoded);
    assert_eq!(decoded, ports);
}

#[cfg(windows)]
#[test]
fn windows_pipe_shm_and_nonblocking_shutdown_roundtrip() {
    let (mut shm, shm_name) =
        win_backend::ShmMapping::create_named(SHM_SLOT_BYTES).expect("win file mapping");
    let reopened =
        win_backend::ShmMapping::open_named(&shm_name, SHM_SLOT_BYTES).expect("reopen mapping");
    let payload = vec![0x5Au8; 4096];
    assert!(shm.write_slot(1, &payload));
    assert_eq!(reopened.read_slot(1, payload.len()).unwrap(), payload);

    let job = win_backend::WinJob::create().expect("win job object");
    let accept = win_backend::PendingPipeAccept::bind().expect("named pipe");
    let client_name = accept.pipe_name().to_owned();
    let client_thread = thread::spawn(move || {
        let mut pipe = Stream::connect(&client_name).expect("connect pipe");
        // 故意挂起读取模拟卡死核心，直到父端 CancelIoEx/Disconnect。
        let mut buf = [0u8; 8];
        let _ = pipe.read(&mut buf);
    });
    let current = std::process::Command::new("cmd")
        .args(["/C", "ping -n 30 127.0.0.1 >nul"])
        .spawn();
    if let Ok(child) = current {
        let _ = job.assign(&child);
        let parent = accept
            .accept(&child, Duration::from_secs(3))
            .expect("accept pipe");
        let shutdown_fd = Some(parent.shutdown_handle());
        let state = Arc::new(RemoteState {
            warmup: None,
            rate: 44100.0,
            fps: 60.0,
            live_fps_milli: AtomicU32::new(60_000),
            running: AtomicBool::new(true),
            pump_enabled: AtomicBool::new(true),
            paused: AtomicBool::new(false),
            ports: Mutex::default(),
            point: AtomicU64::new(0),
            tap_point: AtomicU64::new(0),
            speed: AtomicU32::new(1),
            ticks: AtomicU64::new(0),
            core_lost: AtomicBool::new(false),
            worker_cpu_us: AtomicU64::new(0),
            hw_backend: AtomicU8::new(0),
            disc_status: AtomicU64::new(0),
            rumble: AtomicU32::new(0),
            port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
            sensor_active_mask: AtomicU8::new(0),
            sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
            sensors_dirty: AtomicBool::new(false),
            pacing_offset_ns: AtomicI64::new(0),
            worker_lost: Mutex::new(None),
            cached_options: Mutex::new(Vec::new()),
            input_descriptors: Mutex::new(Vec::new()),
            controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
            frames: Mutex::new(VecDeque::new()),
            frame_wakeup: Mutex::new(None),
            lan_audio: Default::default(),
            key_events: Mutex::new(VecDeque::new()),
            frame_seq: AtomicU64::new(0),
            netplay: None,
        });
        let (ctrl_tx, ctrl_rx) = mpsc::channel();
        let actor_state = Arc::clone(&state);
        let actor = thread::spawn(move || actor_loop(parent, None, actor_state, ctrl_rx));
        thread::sleep(Duration::from_millis(20));
        let remote = Remote {
            graphic_pack_paths: Default::default(),
            arcade_files: None,
            identity: "win-hung-test".into(),
            rate: 44100.0,
            fps: Some(60.0),
            supports_save_state: false,
            supports_sram: false,
            state,
            ctrl_tx,
            shutdown_fd: Mutex::new(shutdown_fd),
            actor: Mutex::new(Some(actor)),
            child: Mutex::new(Some(SpawnedChild {
                child,
                job: Some(job),
            })),
            reaper: Mutex::new(None),
            quit_grace: DEFAULT_QUIT_GRACE_WINDOW,
            save_dir: None,
            _shm: None,
        };
        let t0 = Instant::now();
        remote.shutdown_async();
        assert!(t0.elapsed() < Duration::from_millis(80));
    }
    let _ = client_thread.join();
}

#[cfg(unix)]
#[test]
fn frame_rpc_decodes_zero_copy_iosurface_id_without_pixel_payload() {
    let (parent_sock, mut child_sock) =
        std::os::unix::net::UnixStream::pair().expect("unix stream pair");
    let server = thread::spawn(move || {
        let mut req = [0u8; 7 + PORTS_WIRE_LEN];
        child_sock.read_exact(&mut req).expect("read request");
        assert_eq!(req[0], FRAME);
        let mut hdr = Vec::with_capacity(32);
        hdr.push(SHM_SLOT_IOSURFACE_ID);
        hdr.push(0); // status_flags
        hdr.push(HW_BACKEND_METAL);
        hdr.push(0); // has_disc
        hdr.extend_from_slice(&1280u32.to_le_bytes());
        hdr.extend_from_slice(&720u32.to_le_bytes());
        hdr.extend_from_slice(&(16.0f32 / 9.0f32).to_bits().to_le_bytes());
        hdr.extend_from_slice(&123u64.to_le_bytes());
        hdr.extend_from_slice(&0u16.to_le_bytes());
        hdr.extend_from_slice(&0u16.to_le_bytes());
        child_sock.write_all(&hdr).expect("write hdr");
        child_sock
            .write_all(&0xDEAD_BEEFu32.to_le_bytes())
            .expect("write surface id");
        let audio_samples = [12i16, -34i16, 56, -78];
        let audio_bytes: Vec<u8> = audio_samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        send(&mut child_sock, &audio_bytes).expect("write audio");
    });

    let ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
    let mut parent_sock = BufferedStream::new(parent_sock);
    let reply = send_frame_rpc(
        &mut parent_sock,
        None,
        &ports,
        None,
        Duration::from_secs(2),
    )
    .expect("rpc reply");
    server.join().unwrap();

    assert!(reply.image.is_none());
    assert_eq!(reply.io_surface, Some((0xDEAD_BEEF, 1280, 720)));
    assert_eq!(reply.hw_backend, HW_BACKEND_METAL);
    assert_eq!(reply.audio, vec![12, -34, 56, -78]);
}

#[cfg(unix)]
#[test]
fn frame_rpc_decodes_av_update_dynamic_fps_and_sample_rate() {
    let (parent_sock, mut child_sock) =
        std::os::unix::net::UnixStream::pair().expect("unix stream pair");
    let server = thread::spawn(move || {
        let mut req = [0u8; 7 + PORTS_WIRE_LEN];
        child_sock.read_exact(&mut req).expect("read request");
        assert_eq!(req[0], FRAME);
        let mut hdr = Vec::with_capacity(28);
        hdr.push(u8::MAX); // shm_slot
        hdr.push(FRAME_STATUS_AV_UPDATE);
        hdr.push(0); // hw_backend
        hdr.push(0); // has_disc
        hdr.extend_from_slice(&0u32.to_le_bytes()); // w
        hdr.extend_from_slice(&0u32.to_le_bytes()); // h
        hdr.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
        hdr.extend_from_slice(&0u64.to_le_bytes());
        hdr.extend_from_slice(&0u16.to_le_bytes());
        hdr.extend_from_slice(&0u16.to_le_bytes());
        child_sock.write_all(&hdr).expect("write hdr");
        send(&mut child_sock, &[]).expect("write empty audio");
        child_sock
            .write_all(&59_940u32.to_le_bytes())
            .expect("write fps");
        child_sock
            .write_all(&44_100u32.to_le_bytes())
            .expect("write rate");
    });

    let ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
    let mut parent_sock = BufferedStream::new(parent_sock);
    let reply = send_frame_rpc(
        &mut parent_sock,
        None,
        &ports,
        None,
        Duration::from_secs(2),
    )
    .expect("rpc reply");
    server.join().unwrap();

    assert_eq!(reply.av_update, Some((Some(59.94), Some(44_100.0))));
}

#[test]
fn shm_slot_bytes_splits_2d_and_3d_profiles_and_degrades_gracefully() {
    assert_eq!(shm_slot_bytes_for_platform("nes"), SHM_2D_SLOT_BYTES);
    assert_eq!(shm_slot_bytes_for_platform("snes"), SHM_2D_SLOT_BYTES);
    assert_eq!(shm_slot_bytes_for_platform("gba"), SHM_2D_SLOT_BYTES);
    assert_eq!(shm_slot_bytes_for_platform("wiiu"), SHM_SLOT_BYTES);
    assert_eq!(shm_slot_bytes_for_platform("psv"), SHM_SLOT_BYTES);
    assert_eq!(shm_slot_bytes_for_platform("3ds"), SHM_SLOT_BYTES);
    assert_eq!(shm_slot_bytes_for_platform("nds"), SHM_SLOT_BYTES);

    assert_eq!(
        select_shm_slot_bytes_for_platform(Some(16 * 1024 * 1024), "nes"),
        Some(SHM_2D_SLOT_BYTES)
    );
    assert_eq!(
        select_shm_slot_bytes_for_platform(Some(16 * 1024 * 1024), "wiiu"),
        None
    );
    assert_eq!(
        select_shm_slot_bytes_for_platform(Some(64 * 1024 * 1024), "wiiu"),
        Some(SHM_COMPACT_SLOT_BYTES)
    );
}

#[test]
fn ipc_greeting_accepts_v1_and_rejects_bad_magic_or_version() {
    let mut ok_wire = Vec::new();
    write_ipc_greeting(&mut ok_wire).unwrap();
    assert_eq!(&ok_wire[..4], b"RBIP");
    assert!(read_ipc_greeting(&mut io::Cursor::new(ok_wire)).is_ok());

    let bad_magic = b"XXXX\x01\x00".to_vec();
    let err_magic = read_ipc_greeting(&mut io::Cursor::new(bad_magic)).unwrap_err();
    assert_eq!(err_magic.kind(), io::ErrorKind::InvalidData);
    assert!(err_magic.to_string().contains("magic"));

    let bad_ver = [b'R', b'B', b'I', b'P', 2, 0];
    let err_ver = read_ipc_greeting(&mut io::Cursor::new(bad_ver)).unwrap_err();
    assert_eq!(err_ver.kind(), io::ErrorKind::InvalidData);
    assert!(err_ver.to_string().contains("version"));
}

#[test]
fn quit_grace_window_extends_for_save_flushing_cores() {
    assert_eq!(
        quit_grace_window_for_platform("wiiu"),
        Duration::from_millis(2500)
    );
    assert_eq!(
        quit_grace_window_for_platform("psv"),
        Duration::from_millis(2500)
    );
    assert_eq!(
        quit_grace_window_for_platform("nes"),
        Duration::from_millis(120)
    );
    assert_eq!(
        startup_timeout_for("wiiu", Path::new("WIIUCH030.zip")),
        ZIP_EXTRACT_STARTUP_TIMEOUT
    );
    assert_eq!(
        startup_timeout_for("wiiu", Path::new("title.tmd")),
        STARTUP_TIMEOUT
    );
}

#[cfg(any(unix, windows))]
#[test]
fn launch_times_out_before_spawning_while_last_save_ticket_is_active() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let first = acquire_save_reaper_ticket(path);
    let last = acquire_save_reaper_ticket(&path.join("."));
    drop(first);
    let start = Instant::now();
    // The missing worker would produce a spawn error if launch passed the barrier.
    let err = Remote::start_with_dirs(
        &path.join("missing-worker"),
        &path.join("fixture.nes"),
        path,
        Some(path),
        "nes",
        DisplayOptions::default(),
    )
    .err()
    .expect("a pending save must block launch");
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert!(start.elapsed() >= Duration::from_secs(4));
    assert!(wait_for_active_save_reapers(
        &path.join("other"),
        Duration::ZERO
    ));
    drop(last);
    assert!(wait_for_active_save_reapers(path, Duration::ZERO));
    assert_eq!(std::fs::read_dir(path).unwrap().count(), 0);
}

#[test]
fn save_reaper_barrier_waits_until_ticket_dropped() {
    let dir = std::env::temp_dir().join(format!(
        "retrobox-save-barrier-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let ticket = acquire_save_reaper_ticket(&dir);
    assert!(!wait_for_active_save_reapers(&dir, Duration::from_millis(20)));
    let drop_thread = thread::spawn(move || {
        thread::sleep(Duration::from_millis(45));
        drop(ticket);
    });
    assert!(wait_for_active_save_reapers(&dir, Duration::from_secs(2)));
    drop_thread.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn step_frame_applies_av_update_and_telemetry_identically_to_actor_loop() {
    let (parent_sock, mut child_sock) =
        std::os::unix::net::UnixStream::pair().expect("unix stream pair");
    let server = thread::spawn(move || {
        let mut req = [0u8; 7 + PORTS_WIRE_LEN];
        child_sock.read_exact(&mut req).expect("read request");
        let mut hdr = Vec::with_capacity(28);
        hdr.push(u8::MAX);
        hdr.push(FRAME_STATUS_AV_UPDATE);
        hdr.push(HW_BACKEND_METAL);
        hdr.push(0);
        hdr.extend_from_slice(&0u32.to_le_bytes());
        hdr.extend_from_slice(&0u32.to_le_bytes());
        hdr.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
        hdr.extend_from_slice(&42u64.to_le_bytes());
        hdr.extend_from_slice(&100u16.to_le_bytes());
        hdr.extend_from_slice(&200u16.to_le_bytes());
        child_sock.write_all(&hdr).expect("write hdr");
        send(&mut child_sock, &[]).expect("write empty audio");
        child_sock
            .write_all(&59_940u32.to_le_bytes())
            .expect("write fps");
        child_sock
            .write_all(&44_100u32.to_le_bytes())
            .expect("write rate");
    });

    let state = Arc::new(RemoteState {
        warmup: None,
        rate: 48_000.0,
        fps: 60.0,
        live_fps_milli: AtomicU32::new(60_000),
        running: AtomicBool::new(true),
        pump_enabled: AtomicBool::new(false),
        paused: AtomicBool::new(false),
        ports: Mutex::default(),
        point: AtomicU64::new(0),
        tap_point: AtomicU64::new(0),
        speed: AtomicU32::new(1),
        ticks: AtomicU64::new(0),
        core_lost: AtomicBool::new(false),
        worker_cpu_us: AtomicU64::new(0),
        hw_backend: AtomicU8::new(0),
        disc_status: AtomicU64::new(0),
        rumble: AtomicU32::new(0),
        port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
        sensor_active_mask: AtomicU8::new(0),
        sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
        sensors_dirty: AtomicBool::new(false),
        pacing_offset_ns: AtomicI64::new(0),
        worker_lost: Mutex::new(None),
        cached_options: Mutex::new(Vec::new()),
        input_descriptors: Mutex::new(Vec::new()),
        controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
        frames: Mutex::new(VecDeque::new()),
        frame_wakeup: Mutex::new(None),
        lan_audio: Default::default(),
        key_events: Mutex::new(VecDeque::new()),
        frame_seq: AtomicU64::new(0),
        netplay: None,
    });
    let mut parent_sock = BufferedStream::new(parent_sock);
    let mut scratch = FrameScratch::default();
    let mut fps = 60.0;
    let mut rate = 48_000.0;
    let (tx, rx) = mpsc::sync_channel(1);
    assert!(handle_control(
        &mut parent_sock,
        None,
        &state,
        CtrlMsg::StepFrame {
            ports: [ControllerInput::default(); MAX_CONTROLLER_PORTS],
            point: None,
            reply: tx,
        },
        &mut scratch,
        &mut fps,
        &mut rate,
    ));
    rx.recv().unwrap().unwrap();
    server.join().unwrap();

    assert!((fps - 59.94).abs() < 0.01);
    assert_eq!(state.live_fps_milli.load(Ordering::Relaxed), 59_940);
    assert!((rate - 44_100.0).abs() < 0.1);
    assert_eq!(state.worker_cpu_us.load(Ordering::Relaxed), 42);
    assert_eq!(state.hw_backend.load(Ordering::Relaxed), HW_BACKEND_METAL);
    let packed_rumble = state.rumble.load(Ordering::Relaxed);
    assert_eq!(((packed_rumble >> 16) as u16, packed_rumble as u16), (100, 200));
}

#[test]
fn receive_into_rejects_oversized_payload_and_truncated_stream() {
    let mut oversized = Vec::new();
    oversized.extend_from_slice(&(LIMIT as u32 + 1).to_le_bytes());
    oversized.extend_from_slice(&[0u8; 8]);
    let mut buf = Vec::new();
    let err = receive_into(&mut io::Cursor::new(oversized), LIMIT, &mut buf).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Other);

    let mut truncated = Vec::new();
    truncated.extend_from_slice(&16u32.to_le_bytes());
    truncated.extend_from_slice(&[1, 2, 3]);
    let err_eof = receive_into(&mut io::Cursor::new(truncated), LIMIT, &mut buf).unwrap_err();
    assert_eq!(err_eof.kind(), io::ErrorKind::UnexpectedEof);
}

#[cfg(unix)]
#[test]
fn step_frame_handles_eof_and_truncated_av_update_without_hanging() {
    fn mk_state() -> Arc<RemoteState> {
        Arc::new(RemoteState {
            warmup: None,
            rate: 48_000.0,
            fps: 60.0,
            live_fps_milli: AtomicU32::new(60_000),
            running: AtomicBool::new(true),
            pump_enabled: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            ports: Mutex::default(),
            point: AtomicU64::new(0),
            tap_point: AtomicU64::new(0),
            speed: AtomicU32::new(1),
            ticks: AtomicU64::new(0),
            core_lost: AtomicBool::new(false),
            worker_cpu_us: AtomicU64::new(0),
            hw_backend: AtomicU8::new(0),
            disc_status: AtomicU64::new(0),
            rumble: AtomicU32::new(0),
            port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
            sensor_active_mask: AtomicU8::new(0),
            sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
            sensors_dirty: AtomicBool::new(false),
            pacing_offset_ns: AtomicI64::new(0),
            worker_lost: Mutex::new(None),
            cached_options: Mutex::new(Vec::new()),
            input_descriptors: Mutex::new(Vec::new()),
            controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
            frames: Mutex::new(VecDeque::new()),
            frame_wakeup: Mutex::new(None),
            lan_audio: Default::default(),
            key_events: Mutex::new(VecDeque::new()),
            frame_seq: AtomicU64::new(0),
            netplay: None,
        })
    }

    // Case 1: peer drops socket mid-reply during StepFrame
    let (parent_eof, mut child_eof) = std::os::unix::net::UnixStream::pair().unwrap();
    let mut parent_eof = BufferedStream::new(parent_eof);
    let peer_eof = thread::spawn(move || {
        let mut req = [0u8; 7 + PORTS_WIRE_LEN];
        child_eof.read_exact(&mut req).unwrap();
        child_eof.write_all(&[u8::MAX, 0, 0]).unwrap();
        drop(child_eof);
    });
    let state = mk_state();
    let mut scratch = FrameScratch::default();
    let (mut fps, mut rate) = (60.0, 48_000.0);
    let (tx, rx) = mpsc::sync_channel(1);
    assert!(handle_control(
        &mut parent_eof,
        None,
        &state,
        CtrlMsg::StepFrame {
            ports: [ControllerInput::default(); MAX_CONTROLLER_PORTS],
            point: None,
            reply: tx,
        },
        &mut scratch,
        &mut fps,
        &mut rate,
    ));
    assert!(rx.recv().unwrap().is_err());
    peer_eof.join().unwrap();

    // Case 2: worker claims FRAME_STATUS_AV_UPDATE but truncates fps/rate tail
    let (parent_trunc, mut child_trunc) = std::os::unix::net::UnixStream::pair().unwrap();
    let mut parent_trunc = BufferedStream::new(parent_trunc);
    let peer_trunc = thread::spawn(move || {
        let mut req = [0u8; 7 + PORTS_WIRE_LEN];
        child_trunc.read_exact(&mut req).unwrap();
        let mut hdr = Vec::with_capacity(28);
        hdr.push(u8::MAX);
        hdr.push(FRAME_STATUS_AV_UPDATE);
        hdr.push(HW_BACKEND_SW);
        hdr.push(0);
        hdr.extend_from_slice(&0u32.to_le_bytes());
        hdr.extend_from_slice(&0u32.to_le_bytes());
        hdr.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
        hdr.extend_from_slice(&0u64.to_le_bytes());
        hdr.extend_from_slice(&0u16.to_le_bytes());
        hdr.extend_from_slice(&0u16.to_le_bytes());
        child_trunc.write_all(&hdr).unwrap();
        send(&mut child_trunc, &[]).unwrap();
        child_trunc.write_all(&[1, 2]).unwrap();
        drop(child_trunc);
    });
    let state2 = mk_state();
    let (tx2, rx2) = mpsc::sync_channel(1);
    assert!(handle_control(
        &mut parent_trunc,
        None,
        &state2,
        CtrlMsg::StepFrame {
            ports: [ControllerInput::default(); MAX_CONTROLLER_PORTS],
            point: None,
            reply: tx2,
        },
        &mut scratch,
        &mut fps,
        &mut rate,
    ));
    assert!(rx2.recv().unwrap().is_err());
    peer_trunc.join().unwrap();
}

#[cfg(unix)]
#[test]
fn frame_rpc_reuses_arc_on_duped_slot_and_recycles_pixel_pool_without_realloc() {
    let (parent_sock, mut child_sock) =
        std::os::unix::net::UnixStream::pair().expect("unix stream pair");
    let mut shm_parent = ShmMapping::create_for_platform("nes").expect("shm");
    let shm_clone_fd = unsafe { libc::dup(shm_parent.raw_fd()) };
    let mut shm_child = ShmMapping::from_raw(shm_clone_fd).expect("shm child");
    let frame1 = vec![0xABu8; 16 * 16 * 4];
    let frame3 = vec![0xCDu8; 16 * 16 * 4];
    let f1_c = frame1.clone();
    let f3_c = frame3.clone();

    let server = thread::spawn(move || {
        let mut req = [0u8; 7 + PORTS_WIRE_LEN];
        for (round, slot) in [(0usize, 0u8), (1, SHM_SLOT_DUPED), (2, 1u8)] {
            child_sock.read_exact(&mut req).expect("read req");
            if round == 0 {
                assert!(shm_child.write_slot(0, &f1_c));
            } else if round == 2 {
                assert!(shm_child.write_slot(1, &f3_c));
            }
            let mut reply = Vec::with_capacity(64);
            reply.push(slot);
            reply.push(0);
            reply.push(HW_BACKEND_VULKAN);
            reply.push(0);
            reply.extend_from_slice(&16u32.to_le_bytes());
            reply.extend_from_slice(&16u32.to_le_bytes());
            reply.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
            reply.extend_from_slice(&0u64.to_le_bytes());
            reply.extend_from_slice(&0u16.to_le_bytes());
            reply.extend_from_slice(&0u16.to_le_bytes());
            let samples = [10i16, -20i16, 30i16, -40i16];
            reply.extend_from_slice(&((samples.len() * 2) as u32).to_le_bytes());
            extend_i16_le_bytes(&mut reply, &samples);
            child_sock.write_all(&reply).expect("write coalesced reply");
        }
    });

    let mut parent = BufferedStream::new(parent_sock);
    let mut scratch = FrameScratch::default();
    let ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
    let r1 = send_frame_rpc_with_scratch(
        &mut parent,
        Some(&shm_parent),
        &ports,
        None,
        Duration::from_secs(2),
        &mut scratch,
    )
    .expect("r1");
    let (img1, w1, h1) = r1.image.expect("img1");
    assert_eq!((w1, h1), (16, 16));
    assert_eq!(&*img1, &frame1);
    assert_eq!(r1.audio, vec![10, -20, 30, -40]);

    // Frame 2: SHM_SLOT_DUPED 必须零拷贝复用同一个 Arc 实例（O(1) ptr_eq）
    let r2 = send_frame_rpc_with_scratch(
        &mut parent,
        Some(&shm_parent),
        &ports,
        None,
        Duration::from_secs(2),
        &mut scratch,
    )
    .expect("r2");
    let (img2, w2, h2) = r2.image.expect("img2");
    assert_eq!((w2, h2), (16, 16));
    assert!(Arc::ptr_eq(&img1, &img2));

    // 释放外部持有后继续读入新帧，pixel_pool 应在容量上限内复用已分配槽位
    let img1_ptr = img1.as_ptr();
    drop(img1);
    drop(img2);
    // 清掉 last_frame 模拟下一轮新帧到来时所有外部引用均已释放
    scratch.last_frame = None;
    let r3 = send_frame_rpc_with_scratch(
        &mut parent,
        Some(&shm_parent),
        &ports,
        None,
        Duration::from_secs(2),
        &mut scratch,
    )
    .expect("r3");
    let (img3, _, _) = r3.image.expect("img3");
    assert_eq!(&*img3, &frame3);
    assert_eq!(img3.as_ptr(), img1_ptr, "pixel_pool must recycle buffer in-place");
    let _ = &mut shm_parent;
    server.join().unwrap();
}

#[test]
fn buffered_stream_handles_small_and_large_reads_accurately() {
    let mut data = Vec::with_capacity(20_000);
    for i in 0..20_000u32 {
        data.push((i % 251) as u8);
    }
    let mut bs = BufferedStream::new(io::Cursor::new(data.clone()));
    let mut head = [0u8; 28];
    bs.read_exact(&mut head).unwrap();
    assert_eq!(&head[..], &data[..28]);
    let mut mid = [0u8; 3200];
    bs.read_exact(&mut mid).unwrap();
    assert_eq!(&mid[..], &data[28..3228]);
    let mut tail = vec![0u8; data.len() - 3228];
    bs.read_exact(&mut tail).unwrap();
    assert_eq!(&tail[..], &data[3228..]);
}

#[test]
fn encode_and_decode_input_meta_roundtrips_descriptors_controller_info_and_sensors() {
    let descriptors = vec![
        CoreInputDescriptor {
            port: 0,
            device: 1,
            index: 0,
            id: 0,
            description: "Jump / Confirm".to_owned(),
        },
        CoreInputDescriptor {
            port: 1,
            device: 257,
            index: 0,
            id: 8,
            description: "Boost".to_owned(),
        },
    ];
    let mut controller_info: [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS] =
        std::array::from_fn(|_| Vec::new());
    controller_info[0] = vec![
        CoreControllerType {
            id: 1,
            desc: "Wii U GamePad".to_owned(),
        },
        CoreControllerType {
            id: 257,
            desc: "Wii U Pro Controller".to_owned(),
        },
    ];
    controller_info[1] = vec![CoreControllerType {
        id: 257,
        desc: "Wii U Pro Controller".to_owned(),
    }];
    let encoded = encode_input_meta(0b11, &descriptors, &controller_info);
    let (mask, dec_desc, dec_info) = decode_input_meta(&encoded).unwrap();
    assert_eq!(mask, 0b11);
    assert_eq!(dec_desc, descriptors);
    assert_eq!(dec_info, controller_info);
}

#[cfg(unix)]
#[test]
fn step_frame_reads_multi_rumble_and_sensor_status_tail() {
    let (parent_sock, mut child_sock) = Stream::pair().unwrap();
    let server = thread::spawn(move || {
        let mut req = [0u8; 7 + PORTS_WIRE_LEN];
        child_sock.read_exact(&mut req).expect("read frame req");
        let mut reply = Vec::new();
        reply.push(u8::MAX);
        reply.push(FRAME_STATUS_MULTI_RUMBLE | FRAME_STATUS_SENSORS);
        reply.push(HW_BACKEND_SW);
        reply.push(0);
        reply.extend_from_slice(&0u32.to_le_bytes());
        reply.extend_from_slice(&0u32.to_le_bytes());
        reply.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        reply.extend_from_slice(&0u64.to_le_bytes());
        reply.extend_from_slice(&111u16.to_le_bytes());
        reply.extend_from_slice(&222u16.to_le_bytes());
        reply.extend_from_slice(&0u32.to_le_bytes()); // audio bytes
        // extra rumble ports 1..3
        reply.extend_from_slice(&333u16.to_le_bytes());
        reply.extend_from_slice(&444u16.to_le_bytes());
        reply.extend_from_slice(&555u16.to_le_bytes());
        reply.extend_from_slice(&666u16.to_le_bytes());
        reply.extend_from_slice(&0u16.to_le_bytes());
        reply.extend_from_slice(&0u16.to_le_bytes());
        // sensor_active_mask
        reply.push(0b11);
        child_sock.write_all(&reply).expect("write multi rumble frame");
    });
    let state = Arc::new(RemoteState {
        warmup: None,
        rate: 48_000.0,
        fps: 60.0,
        live_fps_milli: AtomicU32::new(60_000),
        running: AtomicBool::new(true),
        pump_enabled: AtomicBool::new(false),
        paused: AtomicBool::new(false),
        ports: Mutex::default(),
        point: AtomicU64::new(0),
        tap_point: AtomicU64::new(0),
        speed: AtomicU32::new(1),
        ticks: AtomicU64::new(0),
        core_lost: AtomicBool::new(false),
        worker_cpu_us: AtomicU64::new(0),
        hw_backend: AtomicU8::new(0),
        disc_status: AtomicU64::new(0),
        rumble: AtomicU32::new(0),
        port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
        sensor_active_mask: AtomicU8::new(0),
        sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
        sensors_dirty: AtomicBool::new(false),
        pacing_offset_ns: AtomicI64::new(0),
        worker_lost: Mutex::new(None),
        cached_options: Mutex::new(Vec::new()),
        input_descriptors: Mutex::new(Vec::new()),
        controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
        frames: Mutex::new(VecDeque::new()),
        frame_wakeup: Mutex::new(None),
        lan_audio: Default::default(),
        key_events: Mutex::new(VecDeque::new()),
        frame_seq: AtomicU64::new(0),
        netplay: None,
    });
    let mut parent = BufferedStream::new(parent_sock);
    let mut scratch = FrameScratch::default();
    let mut fps = 60.0;
    let mut rate = 48_000.0;
    let (tx, rx) = mpsc::sync_channel(1);
    assert!(handle_control(
        &mut parent,
        None,
        &state,
        CtrlMsg::StepFrame {
            ports: [ControllerInput::default(); MAX_CONTROLLER_PORTS],
            point: None,
            reply: tx,
        },
        &mut scratch,
        &mut fps,
        &mut rate,
    ));
    rx.recv().unwrap().unwrap();
    server.join().unwrap();
    assert_eq!(unpack_rumble(state.port_rumble[0].load(Ordering::Relaxed)), (111, 222));
    assert_eq!(unpack_rumble(state.port_rumble[1].load(Ordering::Relaxed)), (333, 444));
    assert_eq!(unpack_rumble(state.port_rumble[2].load(Ordering::Relaxed)), (555, 666));
    assert_eq!(unpack_rumble(state.port_rumble[3].load(Ordering::Relaxed)), (0, 0));
    assert_eq!(state.sensor_active_mask.load(Ordering::Relaxed), 0b11);
}

#[test]
fn wiiu_warmup_allows_long_cache_loads_but_caps_a_stuck_frame() {
    let minute = Duration::from_secs(60);
    assert!(warmup_budget(Duration::ZERO).unwrap() > 16 * minute);
    assert_eq!(warmup_budget(16 * minute).unwrap(), 20 * minute);
    assert_eq!(warmup_budget(44 * minute).unwrap(), minute);
    assert_eq!(
        warmup_budget(45 * minute).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert_eq!(WARMUP_FRAME_TIMEOUT, Duration::from_secs(90));
    assert_eq!(STEADY_FRAME_TIMEOUT, Duration::from_secs(6));
}

#[cfg(unix)]
#[test]
fn wiiu_warmup_packets_precede_video_and_clear_on_reply_or_disconnect() {
    let (parent, mut child) = Stream::pair().unwrap();
    let slot = WarmupSlot::default();
    let observer = slot.clone();
    let server = thread::spawn(move || {
        let mut req = [0; 7 + PORTS_WIRE_LEN];
        child.read_exact(&mut req).unwrap();
        let mut started = None;
        for (stage, done, total) in [(0u8, 0u32, 0u32), (1, 5, 10), (2, 7, 13)] {
            if stage != 0 {
                let mut hdr = [0; 28];
                hdr[0] = FRAME_WARMUP;
                hdr[1] = stage;
                hdr[4..8].copy_from_slice(&done.to_le_bytes());
                hdr[8..12].copy_from_slice(&total.to_le_bytes());
                child.write_all(&hdr).unwrap();
            }
            let until = Instant::now() + Duration::from_secs(3);
            loop {
                let current = *observer.lock().unwrap();
                if let Some(p) = current.filter(|p| p.stage == stage) {
                    assert_eq!((p.done, p.total), (done, total));
                    assert_eq!(*started.get_or_insert(p.started), p.started);
                    break;
                }
                assert!(Instant::now() < until, "missing stage {stage}");
                thread::sleep(Duration::from_millis(1));
            }
        }
        let mut hdr = [0; 28];
        hdr[0] = SHM_SLOT_IOSURFACE_ID;
        hdr[4..8].copy_from_slice(&1280u32.to_le_bytes());
        hdr[8..12].copy_from_slice(&720u32.to_le_bytes());
        child.write_all(&hdr).unwrap();
        child.write_all(&77u32.to_le_bytes()).unwrap();
        send(&mut child, &[]).unwrap();
        child.read_exact(&mut req).unwrap();
    });
    let mut socket = BufferedStream::new(parent);
    let mut scratch = FrameScratch {
        warmup: Some(slot.clone()),
        ..Default::default()
    };
    let ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
    let reply = send_frame_rpc_with_scratch(
        &mut socket,
        None,
        &ports,
        None,
        WIIU_WARMUP_IDLE,
        &mut scratch,
    )
    .unwrap();
    assert_eq!(reply.io_surface, Some((77, 1280, 720)));
    assert!(slot.lock().unwrap().is_none());
    assert!(send_frame_rpc_with_scratch(
        &mut socket,
        None,
        &ports,
        None,
        STEADY_FRAME_TIMEOUT,
        &mut scratch,
    )
    .is_err());
    assert_eq!(scratch.last_timeout, Some(STEADY_FRAME_TIMEOUT));
    assert!(slot.lock().unwrap().is_none());
    server.join().unwrap();
}

#[cfg(unix)]
#[test]
fn netplay_command_layer_gate_rejects_unauthorized_steps_mutations_and_keeps_quit_responsive() {
    use retrobox_domain::netplay::{FrameExecutedReport, FrameGate, FrameGateDecision, NETPLAY_PORTS};

    let (parent_sock, mut child_sock) = Stream::pair().unwrap();
    let frame_calls = Arc::new(AtomicU32::new(0));
    let frame_calls_srv = Arc::clone(&frame_calls);

    let server = thread::spawn(move || loop {
        let mut op = [0u8; 1];
        if child_sock.read_exact(&mut op).is_err() {
            break;
        }
        match op[0] {
            QUIT => break,
            WORKER_STATS => {
                let cnt = u64::from(frame_calls_srv.load(Ordering::Acquire));
                child_sock.write_all(&cnt.to_le_bytes()).unwrap();
            }
            FRAME => {
                let mut req = [0u8; 6 + PORTS_WIRE_LEN];
                child_sock.read_exact(&mut req).unwrap();
                frame_calls_srv.fetch_add(1, Ordering::AcqRel);
                let mut reply = vec![u8::MAX, 0, HW_BACKEND_SW, 0];
                reply.extend_from_slice(&0u32.to_le_bytes());
                reply.extend_from_slice(&0u32.to_le_bytes());
                reply.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
                reply.extend_from_slice(&0u64.to_le_bytes());
                reply.extend_from_slice(&0u16.to_le_bytes());
                reply.extend_from_slice(&0u16.to_le_bytes());
                reply.extend_from_slice(&0u32.to_le_bytes());
                child_sock.write_all(&reply).unwrap();
            }
            other => panic!("unexpected op forwarded to worker in netplay mode: {other}"),
        }
    });

    struct MockGate {
        decision: Arc<Mutex<FrameGateDecision>>,
        executed: Arc<Mutex<Vec<FrameExecutedReport>>>,
    }
    impl FrameGate for MockGate {
        fn poll_decision(&mut self) -> FrameGateDecision {
            *self.decision.lock().unwrap()
        }
        fn on_frame_executed(&mut self, report: FrameExecutedReport) {
            self.executed.lock().unwrap().push(report);
        }
    }

    let decision = Arc::new(Mutex::new(FrameGateDecision::Waiting));
    let executed = Arc::new(Mutex::new(Vec::new()));
    let state = Arc::new(RemoteState {
        warmup: None,
        rate: 44_100.0,
        fps: 60.0,
        live_fps_milli: AtomicU32::new(60_000),
        running: AtomicBool::new(true),
        pump_enabled: AtomicBool::new(false),
        paused: AtomicBool::new(false),
        ports: Mutex::default(),
        point: AtomicU64::new(0),
        tap_point: AtomicU64::new(0),
        speed: AtomicU32::new(1),
        ticks: AtomicU64::new(0),
        core_lost: AtomicBool::new(false),
        worker_cpu_us: AtomicU64::new(0),
        hw_backend: AtomicU8::new(0),
        disc_status: AtomicU64::new(0),
        rumble: AtomicU32::new(0),
        port_rumble: std::array::from_fn(|_| AtomicU32::new(0)),
        sensor_active_mask: AtomicU8::new(0),
        sensors: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
        sensors_dirty: AtomicBool::new(false),
        pacing_offset_ns: AtomicI64::new(0),
        worker_lost: Mutex::new(None),
        cached_options: Mutex::new(Vec::new()),
        input_descriptors: Mutex::new(Vec::new()),
        controller_info: Mutex::new(std::array::from_fn(|_| Vec::new())),
        frames: Mutex::new(VecDeque::new()),
        frame_wakeup: Mutex::new(None),
        lan_audio: Default::default(),
        key_events: Mutex::new(VecDeque::new()),
        frame_seq: AtomicU64::new(0),
        netplay: Some(Mutex::new(NetplayController::new(
            2,
            Some(Box::new(MockGate {
                decision: Arc::clone(&decision),
                executed: Arc::clone(&executed),
            })),
        ))),
    });
    let (ctrl_tx, ctrl_rx) = mpsc::channel();
    let shutdown_fd = parent_sock.try_clone().ok();
    let actor_state = Arc::clone(&state);
    let actor = thread::spawn(move || actor_loop(parent_sock, None, actor_state, ctrl_rx));
    let remote = Remote {
        graphic_pack_paths: Default::default(),
        arcade_files: None,
        identity: "netplay-gate-test".into(),
        rate: 44_100.0,
        fps: Some(60.0),
        supports_save_state: true,
        supports_sram: true,
        state,
        ctrl_tx,
        shutdown_fd: Mutex::new(shutdown_fd),
        actor: Mutex::new(Some(actor)),
        child: Mutex::new(None),
        reaper: Mutex::new(None),
        quit_grace: DEFAULT_QUIT_GRACE_WINDOW,
        save_dir: None,
        _shm: None,
    };

    // Initially pump is off -> 0 executions.
    assert_eq!(remote.worker_exec_count().unwrap(), 0);
    // Direct StepFrame and all state-mutating commands must be rejected at handle_control.
    assert_eq!(
        remote.frame(1, None).err().map(|e| e.kind()),
        Some(io::ErrorKind::PermissionDenied)
    );
    assert!(remote.save().is_err());
    assert!(remote.restore(None).is_err());
    assert!(!remote.restore_sram(&[1, 2, 3]));
    assert!(remote.sram_snapshot().is_none());
    assert!(remote.set_core_option("k", "v").is_err());
    assert!(remote.reset_core_options().is_err());
    assert!(remote.set_disc_index(0).is_err());
    assert!(!remote.set_controller_port_device(0, 1));
    assert_eq!(remote.worker_exec_count().unwrap(), 0);

    // Match cannot start before profile warmup_frames (2) are executed.
    assert!(remote.begin_netplay_match().is_err());
    assert!(remote.netplay_warmup_step(false).is_ok());
    assert!(remote.begin_netplay_match().is_err());
    assert!(remote.netplay_warmup_step(false).is_ok());
    // Extra warmup beyond profile budget must fail.
    assert!(remote.netplay_warmup_step(false).is_err());
    assert_eq!(remote.worker_exec_count().unwrap(), 2);

    // Start match and enable pump while FrameGate returns Waiting -> exec count stays 2!
    remote.begin_netplay_match().unwrap();
    remote.start_sim();
    thread::sleep(Duration::from_millis(25));
    assert_eq!(remote.worker_exec_count().unwrap(), 2);

    // Grant frame 0 via FrameGate -> executes once; switch to Paused -> stays 3!
    *decision.lock().unwrap() = FrameGateDecision::Ready {
        frame: 0,
        input_epoch: 1,
        ports: [NetplayPortInput::default(); NETPLAY_PORTS],
        auth_token: 99,
    };
    let until = Instant::now() + Duration::from_secs(1);
    while executed.lock().unwrap().is_empty() && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
    *decision.lock().unwrap() = FrameGateDecision::Paused;
    assert_eq!(executed.lock().unwrap().len(), 1);
    assert_eq!(remote.worker_exec_count().unwrap(), 3);
    remote.set_netplay_paused(true);
    thread::sleep(Duration::from_millis(25));
    assert_eq!(remote.worker_exec_count().unwrap(), 3);

    // Quit must remain immediately responsive even while paused/waiting.
    let t0 = Instant::now();
    remote.shutdown_and_wait();
    assert!(t0.elapsed() < Duration::from_millis(500));
    server.join().unwrap();
}
