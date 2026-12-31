use retrobox_app::app_context::load_platform_core;
use retrobox_app::netplay_probe::{
    digests_equal, hex32, run_dual_process_probe, scripted_2p_input, DivergencePoint,
    HomebrewSample, ProbeConfig, BTN_A, BTN_START,
};
use retrobox_app::netplay_session::{
    build_nes_fingerprint_from_rom, format_live_hud_banner, remote_worker_factory,
    NetplayCoordinator,
};
use retrobox_app::ui_io::{self, LaunchSource};
use retrobox_app::Engine;
use retrobox_domain::netplay::{
    netplay_profile_for, sha256_bytes, ExecutedDigestSnapshot, FrameExecutedReport, FrameGate,
    FrameGateDecision, LanIsolationConfig, LocalSampleBuffer, NetplayPortInput,
    PersonalAccessAudit, NETPLAY_PORTS,
};
use retrobox_emulator::runtime::core_process::Remote;
use retrobox_emulator::runtime::Runtime;
use retrobox_library::catalog::GameLibrary;
use retrobox_netplay::compat::{FieldPresenceDigest, SessionFingerprint};
use retrobox_netplay::diagnostics::DelayProbeConfig;
use retrobox_netplay::invite::{OfflineInvite, RoomIdentity};
use retrobox_netplay::live::{
    LiveCommand, LiveGuestLaunchConfig, LiveHostLaunchConfig, LiveMatchRunner, LiveStatusSnapshot,
    NetplayWorkerControl, WorkerFactory,
};
use retrobox_netplay::protocol::{PauseReason, SeatOwner};
use retrobox_netplay::session::{
    GuestJoinMode, GuestSession, HostConfig, HostSession, NetplayFrameGate, SessionAction,
    SessionPhase,
};
use retrobox_netplay::timeline::OfflineTraceLog;
use retrobox_netplay::transport::{
    NetplayAsyncRuntime, QuicLanGuest, QuicLanHost, QuicPeerChannel,
};
use retrobox_save::save_local_slot;
use retrobox_sync::sync::LocalFolderProvider;
use retrobox_ui::AppWindow;
use retrobox_video::graphics::Options as DisplayOptions;
use slint::{ComponentHandle, Model};
use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 在单一专属测试线程上初始化并串行执行 Slint UI 集成测试，满足 `i-slint-backend-testing`
/// 的单线程事件循环亲和性（避免 `cargo test` 多线程并行触发跨线程初始化 panic）。
fn run_on_slint_thread(f: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send + 'static>;
    type DoneTx = std::sync::mpsc::SyncSender<std::thread::Result<()>>;
    static TX: OnceLock<std::sync::mpsc::Sender<(Job, DoneTx)>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<(Job, DoneTx)>();
        std::thread::Builder::new()
            .name("lan-slint-test-ui".into())
            .spawn(move || {
                i_slint_backend_testing::init_integration_test_with_system_time();
                while let Ok((job, done)) = rx.recv() {
                    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                    let _ = done.send(res);
                }
            })
            .unwrap();
        tx
    });
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
    tx.send((Box::new(f), done_tx)).unwrap();
    if let Err(payload) = done_rx.recv().unwrap() {
        std::panic::resume_unwind(payload);
    }
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "retrobox-test-{prefix}-{}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct EnvVarGuard {
    key: &'static str,
    prev: Option<std::ffi::OsString>,
}

impl EnvVarGuard {
    fn set(key: &'static str, val: &std::ffi::OsStr) -> Self {
        let prev = std::env::var_os(key);
        unsafe {
            std::env::set_var(key, val);
        }
        Self { key, prev }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.prev {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

fn snapshot_tree_files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut items: Vec<_> = entries.filter_map(Result::ok).collect();
        items.sort_by_key(|e| e.path());
        for entry in items {
            let p = entry.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else if p.is_file() {
                let rel = p.strip_prefix(base).unwrap_or(&p).to_path_buf();
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

fn run_slint_until<F>(mut done: F, timeout: Duration, label: &str)
where
    F: FnMut() -> bool + 'static,
{
    let started = Instant::now();
    let timer = slint::Timer::default();
    let finished = Rc::new(RefCell::new(false));
    let finished_cb = Rc::clone(&finished);
    let label = label.to_owned();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(10), move || {
        if started.elapsed() > timeout {
            panic!("timed out waiting for Slint test condition: {label}");
        }
        if !*finished_cb.borrow() && done() {
            *finished_cb.borrow_mut() = true;
            let _ = slint::quit_event_loop();
        }
    });
    slint::run_event_loop().unwrap();
    timer.stop();
}

#[test]
fn homebrew_samples_match_nes_netplay_profile_and_distinct_hashes() {
    let profile = netplay_profile_for("nes").expect("nes netplay profile must exist");
    assert_eq!(profile.max_players, 2);
    assert_eq!(profile.warmup_frames, 2);
    assert_eq!(profile.checkpoint_interval, 60);
    assert!(profile.requires_isolated_save_dir);
    assert!(!profile.allow_pointer);
    assert!(!profile.allow_sensors);
    assert!(!profile.allow_keyboard_callback);

    let dir = TempDirGuard::new("rom-meta");
    let mut hashes = HashSet::new();
    for sample in HomebrewSample::all() {
        let bytes = sample.build_ines_rom();
        assert_eq!(bytes.len(), 16 + 16384 + 8192);
        assert_eq!(&bytes[..4], b"NES\x1a");
        assert_eq!(bytes[6] & 0x02 != 0, sample.has_battery());
        let p = dir.path().join(format!("{}.nes", sample.id()));
        std::fs::write(&p, &bytes).unwrap();
        let entry = GameLibrary::entry_from_bytes(&p, &bytes).expect("library recognizes .nes");
        assert_eq!(entry.platform, "nes");
        assert!(hashes.insert(entry.sha256));
    }
    assert_eq!(hashes.len(), 3);
}

#[cfg(unix)]
#[test]
fn worker_refuses_netplay_isolated_without_valid_save_dir() {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    let tmp = TempDirGuard::new("worker-guard");
    let rom = tmp.path().join("joypad.nes");
    let bios = tmp.path().join("bios");
    std::fs::create_dir_all(&bios).unwrap();
    std::fs::write(&rom, HomebrewSample::JoypadEcho.build_ines_rom()).unwrap();
    let bin = env!("CARGO_BIN_EXE_retrobox");

    let cases: [(&str, Option<PathBuf>); 4] = [
        ("missing", None),
        ("empty", Some(PathBuf::new())),
        ("same_as_bios", Some(bios.clone())),
        ("inside_bios", Some(bios.join("sub_sram"))),
    ];

    for (label, save_dir) in cases {
        if let Some(p) = save_dir.as_ref().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(p).unwrap();
        }
        let (parent_sock, child_sock) = UnixStream::pair().unwrap();
        let _ = parent_sock.set_read_timeout(Some(Duration::from_secs(5)));

        let mut cmd = Command::new(bin);
        cmd.args([
            "--retrobox-core-worker",
            &rom.to_string_lossy(),
            &bios.to_string_lossy(),
            "nes",
        ])
        .env("RETROBOX_NETPLAY_ISOLATED", "1")
        .stdin(Stdio::from(OwnedFd::from(child_sock)))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        match &save_dir {
            Some(p) => {
                cmd.env("RETROBOX_SAVE_DIR", p);
            }
            None => {
                cmd.env_remove("RETROBOX_SAVE_DIR");
            }
        }
        let child = cmd.spawn().expect("spawn worker process");
        let out = child.wait_with_output().expect("wait worker");
        drop(parent_sock);
        assert!(
            !out.status.success(),
            "worker should reject invalid save dir case `{label}`, stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("RETROBOX_SAVE_DIR"),
            "case `{label}` expected explicit RETROBOX_SAVE_DIR rejection, got: {stderr}"
        );
    }
}

#[test]
fn lan_launch_rejects_missing_and_overlapping_isolation_before_reading_personal_saves() {
    run_on_slint_thread(|| {
    let root = TempDirGuard::new("lan-reject");
    let rom_path = root.path().join("battery_sram_2p.nes");
    std::fs::write(&rom_path, HomebrewSample::BatterySram2p.build_ines_rom()).unwrap();

    let sram_dir = root.path().join("sram");
    let core_nes_dir = sram_dir.join("nes");
    let bios_dir = root.path().join("bios");
    let sync_root = root.path().join("sync");
    std::fs::create_dir_all(&core_nes_dir).unwrap();
    std::fs::create_dir_all(&bios_dir).unwrap();
    std::fs::create_dir_all(&sync_root).unwrap();

    let lib_path = root.path().join("library.tsv");
    let mut lib = GameLibrary::open(&lib_path).unwrap();
    let mut entry = GameLibrary::build_entry(&rom_path).unwrap();
    entry.last_played_at = 777;
    let game_id = entry.id.clone();
    lib.upsert_entry(entry);
    lib.save().unwrap();

    std::fs::write(sram_dir.join(format!("{game_id}.srm")), vec![0xAA; 8192]).unwrap();
    std::fs::write(core_nes_dir.join("battery_sram_2p.srm"), vec![0xBB; 8192]).unwrap();
    std::fs::write(bios_dir.join("nes.pal"), vec![0x55; 192]).unwrap();

    let provider = LocalFolderProvider::new(&sync_root).unwrap();
    let engine = Engine::new(Box::new(provider));
    save_local_slot(
        &engine,
        &game_id,
        "nes",
        "fceumm",
        0,
        b"PERSONAL_SAVE_STATE".to_vec(),
    )
    .unwrap();

    let before_sram = snapshot_tree_files(&sram_dir);
    let before_sync = snapshot_tree_files(&sync_root);
    let before_bios = snapshot_tree_files(&bios_dir);
    let before_lib = std::fs::read(&lib_path).unwrap();

    let ui = AppWindow::new().unwrap();
    ui.set_bios_path(bios_dir.to_string_lossy().into_owned().into());
    ui.set_bios_bootable(true);
    let rt = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let session = ui_io::Session {
        io: ui_io::UiIo::new(&ui, rt.clone()),
        library: Arc::new(Mutex::new(lib)),
        engine: Arc::new(Mutex::new(engine)),
        sram_dir: sram_dir.clone(),
    };

    let valid_base = LanIsolationConfig::create_under_temp("reject-base", 2).unwrap();
    let mut invalid_cases = Vec::new();
    // 1. 缺少 session_id 与路径
    let mut empty_iso = valid_base.clone();
    empty_iso.session_id.clear();
    invalid_cases.push(("empty_session_id", empty_iso));
    // 2. isolated save_dir 与个人 core_saves 目录重叠
    let mut overlap_sram = valid_base.clone();
    overlap_sram.save_dir = core_nes_dir.join("nested");
    invalid_cases.push(("overlap_core_sram", overlap_sram));
    // 3. isolated system_dir 与个人 bios 目录重叠
    let mut overlap_bios = valid_base.clone();
    overlap_bios.system_dir = bios_dir.clone();
    invalid_cases.push(("overlap_bios", overlap_bios));

    for (label, bad_iso) in invalid_cases {
        ui.set_load_error("".into());
        let audit = Arc::new(PersonalAccessAudit::new());
        session.launch_lan_match(
            &ui,
            &rt.borrow(),
            LaunchSource::Library(game_id.clone()),
            bad_iso,
            Arc::clone(&audit),
        );
        let ui_c = ui.clone_strong();
        run_slint_until(
            move || !ui_c.get_busy() && !ui_c.get_load_error().is_empty(),
            Duration::from_secs(5),
            label,
        );
        assert!(
            audit.is_clean(),
            "case `{label}` touched personal paths on rejected LAN launch: {:?}",
            audit.snapshot()
        );
        assert!(rt.borrow().remote.is_none());
        assert!(!rt.borrow().is_lan_match());
    }
    let _ = valid_base.cleanup();

    assert_eq!(snapshot_tree_files(&sram_dir), before_sram);
    assert_eq!(snapshot_tree_files(&sync_root), before_sync);
    assert_eq!(snapshot_tree_files(&bios_dir), before_bios);
    assert_eq!(std::fs::read(&lib_path).unwrap(), before_lib);
    });
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/"]
fn fceumm_lan_session_isolates_two_different_personal_saves_and_matches_initial_digest() {
    run_on_slint_thread(|| {
    let _env_bin = EnvVarGuard::set(
        "RETROBOX_TEST_BINARY",
        std::ffi::OsStr::new(env!("CARGO_BIN_EXE_retrobox")),
    );

    let root = TempDirGuard::new("lan-session-iso");
    let rom_path = root.path().join("battery_sram_2p.nes");
    std::fs::write(&rom_path, HomebrewSample::BatterySram2p.build_ines_rom()).unwrap();
    let profile = netplay_profile_for("nes").unwrap();

    struct PeerOutcome {
        init_digest: retrobox_emulator::runtime::core_process::WorkerDigest,
        after_digest: retrobox_emulator::runtime::core_process::WorkerDigest,
        before_sram: Vec<(PathBuf, Vec<u8>)>,
        after_sram: Vec<(PathBuf, Vec<u8>)>,
        before_sync: Vec<(PathBuf, Vec<u8>)>,
        after_sync: Vec<(PathBuf, Vec<u8>)>,
        before_bios: Vec<(PathBuf, Vec<u8>)>,
        after_bios: Vec<(PathBuf, Vec<u8>)>,
        before_lib: Vec<u8>,
        after_lib: Vec<u8>,
        audit_clean: bool,
        iso_root_gone: bool,
    }

    let run_peer = |peer_name: &str, fill_byte: u8, last_played_at: u64| -> PeerOutcome {
        let peer_dir = root.path().join(peer_name);
        let sram_dir = peer_dir.join("sram");
        let core_nes_dir = sram_dir.join("nes");
        let bios_dir = peer_dir.join("bios");
        let sync_root = peer_dir.join("sync");
        std::fs::create_dir_all(&core_nes_dir).unwrap();
        std::fs::create_dir_all(&bios_dir).unwrap();
        std::fs::create_dir_all(&sync_root).unwrap();

        let lib_path = peer_dir.join("library.tsv");
        let mut lib = GameLibrary::open(&lib_path).unwrap();
        let mut entry = GameLibrary::build_entry(&rom_path).unwrap();
        entry.last_played_at = last_played_at;
        let game_id = entry.id.clone();
        lib.upsert_entry(entry);
        lib.save().unwrap();

        std::fs::write(sram_dir.join(format!("{game_id}.srm")), vec![fill_byte; 8192]).unwrap();
        std::fs::write(core_nes_dir.join("battery_sram_2p.srm"), vec![fill_byte; 8192]).unwrap();
        std::fs::write(bios_dir.join("nes.pal"), vec![fill_byte; 192]).unwrap();

        let provider = LocalFolderProvider::new(&sync_root).unwrap();
        let engine = Engine::new(Box::new(provider));
        save_local_slot(
            &engine,
            &game_id,
            "nes",
            "fceumm",
            0,
            format!("PERSONAL_{peer_name}_{fill_byte:02x}").into_bytes(),
        )
        .unwrap();

        let before_sram = snapshot_tree_files(&sram_dir);
        let before_sync = snapshot_tree_files(&sync_root);
        let before_bios = snapshot_tree_files(&bios_dir);
        let before_lib = std::fs::read(&lib_path).unwrap();

        let ui = AppWindow::new().unwrap();
        ui.set_bios_path(bios_dir.to_string_lossy().into_owned().into());
        ui.set_bios_bootable(true);
        let rt = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
        let session = ui_io::Session {
            io: ui_io::UiIo::new(&ui, rt.clone()),
            library: Arc::new(Mutex::new(lib)),
            engine: Arc::new(Mutex::new(engine)),
            sram_dir: sram_dir.clone(),
        };

        let iso = LanIsolationConfig::create_under_temp(
            &format!("peer-{peer_name}-{}", std::process::id()),
            profile.warmup_frames,
        )
        .unwrap();
        let iso_root = iso.isolated_root.clone();
        let audit = Arc::new(PersonalAccessAudit::new());

        session.launch_lan_match(
            &ui,
            &rt.borrow(),
            LaunchSource::Library(game_id),
            iso,
            Arc::clone(&audit),
        );
        let rt_c = Rc::clone(&rt);
        let ui_c = ui.clone_strong();
        run_slint_until(
            move || !ui_c.get_busy() && (rt_c.borrow().remote.is_some() || !ui_c.get_load_error().is_empty()),
            Duration::from_secs(15),
            &format!("launch {peer_name}"),
        );
        assert!(
            ui.get_load_error().is_empty(),
            "LAN launch error for {peer_name}: {}",
            ui.get_load_error()
        );
        assert!(rt.borrow().is_lan_match());
        assert!(!ui.get_current_can_save_state());
        assert!(!ui.get_current_game_touch());

        // 验证 LanMatch 下个人保存/读档入口均被硬拒绝且不生成存档。
        session.save(&ui, &rt.borrow(), false);
        assert_eq!(ui.get_state_message().as_str(), "disabled");
        ui.set_state_message("".into());
        session.load(&ui, &rt.borrow(), false);
        assert_eq!(ui.get_state_message().as_str(), "disabled");

        let remote = rt.borrow().remote.clone().expect("remote worker present");
        assert_eq!(remote.worker_exec_count().unwrap(), 0);
        for _ in 0..profile.warmup_frames {
            remote.netplay_warmup_step(false).unwrap();
        }
        remote.begin_netplay_match().unwrap();
        let init_digest = remote.digest().unwrap();

        for f in 0..12u64 {
            let ports = scripted_2p_input(f, 0xCAFE_BABE);
            remote.step_netplay_frame(f, 1, &ports, false).unwrap();
        }
        let after_digest = remote.digest().unwrap();

        session.leave(&ui, &rt, false);
        let rt_c = Rc::clone(&rt);
        let ui_c = ui.clone_strong();
        let iso_c = iso_root.clone();
        run_slint_until(
            move || !ui_c.get_busy() && rt_c.borrow().remote.is_none() && !iso_c.exists(),
            Duration::from_secs(15),
            &format!("leave {peer_name}"),
        );

        PeerOutcome {
            init_digest,
            after_digest,
            before_sram,
            after_sram: snapshot_tree_files(&sram_dir),
            before_sync,
            after_sync: snapshot_tree_files(&sync_root),
            before_bios,
            after_bios: snapshot_tree_files(&bios_dir),
            before_lib,
            after_lib: std::fs::read(&lib_path).unwrap(),
            audit_clean: audit.is_clean(),
            iso_root_gone: !iso_root.exists(),
        }
    };

    let a = run_peer("alpha", 0xAA, 1111);
    let b = run_peer("beta", 0xBB, 2222);

    assert!(a.audit_clean && b.audit_clean, "PersonalAccessAudit recorded non-zero activity");
    assert!(a.iso_root_gone && b.iso_root_gone, "isolated temp dir leaked after leave");
    assert_eq!(a.after_sram, a.before_sram);
    assert_eq!(b.after_sram, b.before_sram);
    assert_eq!(a.after_sync, a.before_sync);
    assert_eq!(b.after_sync, b.before_sync);
    assert_eq!(a.after_bios, a.before_bios);
    assert_eq!(b.after_bios, b.before_bios);
    assert_eq!(a.after_lib, a.before_lib);
    assert_eq!(b.after_lib, b.before_lib);

    assert!(a.init_digest.has_sram && b.init_digest.has_sram);
    assert!(
        digests_equal(&a.init_digest, &b.init_digest),
        "initial digests differ across peers with distinct personal saves: A={:?}, B={:?}",
        &hex32(&a.init_digest.sram_sha256)[..16],
        &hex32(&b.init_digest.sram_sha256)[..16]
    );
    assert_ne!(
        a.after_digest.sram_sha256, a.init_digest.sram_sha256,
        "battery_sram_2p should mutate $6000 SRAM during gameplay"
    );
    assert!(
        digests_equal(&a.after_digest, &b.after_digest),
        "post-gameplay digests differ across peers: A={}, B={}",
        &hex32(&a.after_digest.sram_sha256)[..16],
        &hex32(&b.after_digest.sram_sha256)[..16]
    );
    });
}

#[derive(Default)]
struct TestGateState {
    queue: VecDeque<FrameGateDecision>,
    executed: Vec<FrameExecutedReport>,
    ended: bool,
}

struct SharedTestGate {
    state: Arc<Mutex<TestGateState>>,
}

impl FrameGate for SharedTestGate {
    fn poll_decision(&mut self) -> FrameGateDecision {
        let mut guard = self.state.lock().unwrap();
        if guard.ended {
            return FrameGateDecision::End;
        }
        guard.queue.pop_front().unwrap_or(FrameGateDecision::Waiting)
    }

    fn on_frame_executed(&mut self, report: FrameExecutedReport) {
        self.state.lock().unwrap().executed.push(report);
    }
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/"]
fn fceumm_frame_gate_controls_warmup_wait_pause_and_quit() {
    let dir = TempDirGuard::new("fceumm-gate");
    let rom_path = dir.path().join("joypad.nes");
    std::fs::write(&rom_path, HomebrewSample::JoypadEcho.build_ines_rom()).unwrap();
    let profile = netplay_profile_for("nes").unwrap();
    let iso = LanIsolationConfig::create_under_temp("fceumm-gate", profile.warmup_frames).unwrap();
    let iso_root = iso.isolated_root.clone();

    let gate_state = Arc::new(Mutex::new(TestGateState::default()));
    let gate = SharedTestGate {
        state: Arc::clone(&gate_state),
    };

    let remote = Remote::start_netplay(
        Path::new(env!("CARGO_BIN_EXE_retrobox")),
        &rom_path,
        &iso,
        "nes",
        DisplayOptions::default(),
        Some(Box::new(gate)),
    )
    .expect("start_netplay with FCEUmm");

    // 即使调用 start_sim()，PreStart 阶段绝不自转推帧。
    remote.start_sim();
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(remote.worker_exec_count().unwrap(), 0);

    // 仅允许档案指定的 warmup_frames 次预热。
    for _ in 0..profile.warmup_frames {
        remote.netplay_warmup_step(false).unwrap();
    }
    assert_eq!(
        remote.worker_exec_count().unwrap(),
        profile.warmup_frames as u64
    );
    assert!(remote.netplay_warmup_step(false).is_err(), "extra warmup must fail");

    // 联机期拒绝未授权 StepFrame 与所有本地状态变更。
    assert!(remote.frame(BTN_A, None).is_err());
    assert!(remote.save().is_err());
    assert!(remote.restore(None).is_err());
    assert!(!remote.restore_sram(&[1, 2, 3]));
    assert!(remote.set_core_option("nes_palette", "raw").is_err());
    assert_eq!(
        remote.worker_exec_count().unwrap(),
        profile.warmup_frames as u64
    );

    // 开局进入 Running，但 Waiting 期间保持执行计数严格不变。
    remote.begin_netplay_match().unwrap();
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(
        remote.worker_exec_count().unwrap(),
        profile.warmup_frames as u64
    );

    // 授权 frame 0 与 frame 1 (epoch 1)。
    let p_a = [NetplayPortInput::from_buttons(BTN_A), NetplayPortInput::default(), NetplayPortInput::default(), NetplayPortInput::default()];
    {
        let mut g = gate_state.lock().unwrap();
        g.queue.push_back(FrameGateDecision::Ready {
            frame: 0,
            input_epoch: 1,
            ports: p_a,
            auth_token: 100,
        });
        g.queue.push_back(FrameGateDecision::Ready {
            frame: 1,
            input_epoch: 1,
            ports: p_a,
            auth_token: 101,
        });
    }
    let wait_start = Instant::now();
    while gate_state.lock().unwrap().executed.len() < 2 {
        assert!(wait_start.elapsed() < Duration::from_secs(3), "timed out waiting for frames 0..1");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        remote.worker_exec_count().unwrap(),
        profile.warmup_frames as u64 + 2
    );

    // Paused 期间禁止推进帧，即便队列里有未处理指令也不会执行。
    remote.set_netplay_paused(true);
    {
        let mut g = gate_state.lock().unwrap();
        g.queue.push_back(FrameGateDecision::Ready {
            frame: 2,
            input_epoch: 1,
            ports: p_a,
            auth_token: 102,
        });
    }
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(
        remote.worker_exec_count().unwrap(),
        profile.warmup_frames as u64 + 2
    );

    // 验证暂停菜单按键 + Runtime/InputPoller/LocalSampleBuffer 清零与新代次恢复不串键。
    let mut local_rt = Runtime::new_headless(load_platform_core);
    local_rt.input.set_suppress_keyboard_callback(true);
    local_rt.input.set_keyboard_key_for("nes", "j", true); // 暂停前按住 A
    local_rt.input.set_keyboard_key_for("nes", "k", true); // 暂停菜单按键
    assert_ne!(local_rt.input.netplay_port_inputs("nes")[0].buttons, 0);
    remote.clear_ports();
    local_rt.input.clear_for_netplay_resume();
    assert_eq!(
        local_rt.input.netplay_port_inputs("nes"),
        [NetplayPortInput::default(); 4]
    );

    let mut sample_buf = LocalSampleBuffer::new(1, 0);
    let held = [NetplayPortInput::from_buttons(BTN_A), NetplayPortInput::default(), NetplayPortInput::default(), NetplayPortInput::default()];
    let _ = sample_buf.sample_once_for_target(1, 1, || held).unwrap();
    // 等待 Retry 不得重复采样。
    let retried = sample_buf
        .sample_once_for_target(1, 1, || [NetplayPortInput::from_buttons(BTN_START); 4])
        .unwrap();
    assert_eq!(retried, held);
    // 暂停后从 B=1, D=2 恢复到 epoch=2。
    sample_buf.reset_for_resume(2, Some(1), 2);
    assert_eq!(
        sample_buf
            .sample_once_for_target(2, 2, || [NetplayPortInput::from_buttons(BTN_START); 4])
            .unwrap(),
        [NetplayPortInput::default(); 4]
    );
    assert_eq!(
        sample_buf
            .sample_once_for_target(2, 3, || [NetplayPortInput::from_buttons(BTN_START); 4])
            .unwrap(),
        [NetplayPortInput::default(); 4]
    );
    assert_eq!(
        sample_buf
            .sample_once_for_target(2, 4, || local_rt.input.netplay_port_inputs("nes"))
            .unwrap(),
        [NetplayPortInput::default(); 4]
    );

    // 切 epoch=2 并恢复，旧 epoch=1 的帧应被丢弃，仅 epoch=2 且 B+1..=B+2 填充后执行 frame 2。
    remote.set_netplay_epoch(2);
    remote.set_netplay_paused(false);
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(
        remote.worker_exec_count().unwrap(),
        profile.warmup_frames as u64 + 2
    );

    gate_state.lock().unwrap().queue.push_back(FrameGateDecision::Ready {
        frame: 2,
        input_epoch: 2,
        ports: [NetplayPortInput::default(); 4],
        auth_token: 103,
    });
    let wait_e2 = Instant::now();
    while gate_state.lock().unwrap().executed.len() < 3 {
        assert!(wait_e2.elapsed() < Duration::from_secs(3), "timed out waiting for epoch 2 frame");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        remote.worker_exec_count().unwrap(),
        profile.warmup_frames as u64 + 3
    );

    let quit_start = Instant::now();
    gate_state.lock().unwrap().ended = true;
    remote.end_netplay();
    remote.shutdown_and_wait();
    assert!(quit_start.elapsed() < Duration::from_secs(3), "Quit took too long");

    let _ = iso.cleanup();
    assert!(!iso_root.exists());
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/"]
fn fceumm_dual_process_probe_switch_control_display_diff_and_localization() {
    let dir = TempDirGuard::new("fceumm-probe-unit");
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_retrobox"));

    // 1. 相同 Display 配置 + BatterySram2p + 双冷启动 + 无中间 DIGEST 对照组。
    let sram_rom = dir.path().join("battery_sram_2p.nes");
    std::fs::write(&sram_rom, HomebrewSample::BatterySram2p.build_ines_rom()).unwrap();
    let mut cfg = ProbeConfig::for_rom(exe.clone(), sram_rom);
    cfg.frames = 240;
    cfg.runs = 2;
    cfg.checkpoint_interval = 60;
    cfg.hash_av_interval = 1;
    cfg.switch_control = true;
    let rep = run_dual_process_probe(&cfg).expect("BatterySram2p probe must pass");
    assert_eq!(rep.runs.len(), 2);
    assert!(rep.switch_control_final_digest.is_some());
    assert_ne!(
        rep.runs[0].initial_digest.sram_sha256,
        rep.runs[0].final_digest.sram_sha256
    );

    // 2. 双端不同 DisplayOptions（如内部分辨率与各向异性设置不同）时核心状态/SRAM 仍保持一致。
    let apu_rom = dir.path().join("apu_raster_2p.nes");
    std::fs::write(&apu_rom, HomebrewSample::ApuRaster2p.build_ines_rom()).unwrap();
    let mut disp_cfg = ProbeConfig::for_rom(exe.clone(), apu_rom);
    disp_cfg.frames = 240;
    disp_cfg.runs = 1;
    disp_cfg.checkpoint_interval = 60;
    disp_cfg.hash_av_interval = 60;
    disp_cfg.switch_control = true;
    disp_cfg.display_a = DisplayOptions {
        internal: 1,
        anisotropy: 0,
        upscale: 0,
        msaa: 0,
        ..Default::default()
    };
    disp_cfg.display_b = DisplayOptions {
        internal: 2,
        anisotropy: 4,
        upscale: 1,
        msaa: 2,
        ..Default::default()
    };
    let disp_rep = run_dual_process_probe(&disp_cfg)
        .expect("different DisplayOptions should keep identical NES core simulation/AV hashes");
    assert!(disp_rep.switch_control_final_digest.is_some());

    // 3. 单帧 P2 输入篡改应精确二分定位到注入帧 137。
    let joy_rom = dir.path().join("joypad_echo.nes");
    std::fs::write(&joy_rom, HomebrewSample::JoypadEcho.build_ines_rom()).unwrap();
    let mut fault_cfg = ProbeConfig::for_rom(exe, joy_rom);
    fault_cfg.frames = 240;
    fault_cfg.runs = 1;
    fault_cfg.checkpoint_interval = 60;
    fault_cfg.hash_av_interval = 60;
    fault_cfg.switch_control = false;
    fault_cfg.fault_injection_b = Some((137, 1, BTN_A));
    let err = run_dual_process_probe(&fault_cfg).expect_err("fault at frame 137 must diverge");
    let loc = err.localization.expect("expected exact localization");
    assert_eq!(loc.point, DivergencePoint::MatchFrame(137));
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/ and runs 3 samples x 3 cold starts x 100k frames"]
fn fceumm_three_samples_three_cold_starts_100k_frames_probe() {
    let dir = TempDirGuard::new("fceumm-100k");
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_retrobox"));

    for sample in HomebrewSample::all() {
        let rom = dir.path().join(format!("{}.nes", sample.id()));
        std::fs::write(&rom, sample.build_ines_rom()).unwrap();
        let mut cfg = ProbeConfig::for_rom(exe.clone(), rom);
        cfg.frames = 100_000;
        cfg.runs = 3;
        cfg.checkpoint_interval = 60;
        cfg.hash_av_interval = 60;
        cfg.switch_control = true;

        let report = run_dual_process_probe(&cfg)
            .unwrap_or_else(|e| panic!("100k probe failed for {}: {e}", sample.id()));
        assert_eq!(report.runs.len(), 3);
        assert!(report.switch_control_final_digest.is_some());
        println!(
            "[100k] sample={} total_ms={} state={} sram={} video={} audio={}",
            sample.id(),
            report.total_elapsed_ms,
            &hex32(&report.runs[0].final_digest.state_sha256)[..16],
            &hex32(&report.runs[0].final_digest.sram_sha256)[..16],
            &hex32(&report.runs[0].final_video_sha256)[..16],
            &hex32(&report.runs[0].final_audio_sha256)[..16],
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn drain_and_route_pair_sync(
    hc: &QuicPeerChannel,
    gc: &QuicPeerChannel,
    host: &mut HostSession,
    guest: &mut GuestSession,
    hg: &NetplayFrameGate,
    gg: &NetplayFrameGate,
    h_acts: &mut Vec<SessionAction>,
    g_acts: &mut Vec<SessionAction>,
    settle_ms: u64,
) {
    let deadline = Instant::now() + Duration::from_millis(settle_ms);
    loop {
        let mut worked = false;
        for act in std::mem::take(h_acts) {
            if let SessionAction::Send {
                stream,
                header,
                msg,
                ..
            } = act
            {
                match &msg {
                    retrobox_netplay::protocol::NetMessage::Commit {
                        epoch,
                        frame,
                        ports,
                    } => {
                        hg.push_commit(*epoch, *frame, *ports);
                    }
                    retrobox_netplay::protocol::NetMessage::ClusterProgress {
                        epoch,
                        cluster_min_executed_frame,
                    } => {
                        hg.push_cluster_progress(*epoch, *cluster_min_executed_frame);
                    }
                    _ => {}
                }
                hc.try_send(stream, header, msg).unwrap();
                worked = true;
            }
        }
        for act in std::mem::take(g_acts) {
            if let SessionAction::Send {
                stream,
                header,
                msg,
                ..
            } = act
            {
                gc.try_send(stream, header, msg).unwrap();
                worked = true;
            }
        }
        while let Some((_st, hdr, msg)) = hc.try_recv() {
            h_acts.extend(host.on_message(1, hdr, msg, 100));
            worked = true;
        }
        while let Some((_st, hdr, msg)) = gc.try_recv() {
            if let retrobox_netplay::protocol::NetMessage::Commit {
                epoch,
                frame,
                ports,
            } = &msg
            {
                gg.push_commit(*epoch, *frame, *ports);
            } else if let retrobox_netplay::protocol::NetMessage::ClusterProgress {
                epoch,
                cluster_min_executed_frame,
            } = &msg
            {
                gg.push_cluster_progress(*epoch, *cluster_min_executed_frame);
            }
            g_acts.extend(guest.on_message(hdr, msg, 100));
            worked = true;
        }
        if worked {
            continue;
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/"]
fn fceumm_lan_b_quic_room_drives_two_real_workers_through_checkpoint_pause_and_resume() {
    let dir = TempDirGuard::new("fceumm-lanb-quic");
    let rom_bytes = HomebrewSample::BatterySram2p.build_ines_rom();
    let rom_path = dir.path().join("battery_sram_2p.nes");
    std::fs::write(&rom_path, &rom_bytes).unwrap();
    let rom_hex = HomebrewSample::BatterySram2p.rom_sha256_hex();
    let profile = netplay_profile_for("nes").unwrap();
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_retrobox"));

    let host_rt = NetplayAsyncRuntime::start("host-quic").unwrap();
    let guest_rt = NetplayAsyncRuntime::start("guest-quic").unwrap();

    let id = RoomIdentity::generate_ephemeral().unwrap();
    let room_id = [0x7A; 16];
    let seat_token = [0x7B; 16];
    let id_host = id.clone();
    let host_quic = host_rt.run_blocking(async move {
        QuicLanHost::bind("127.0.0.1:0".parse().unwrap(), &id_host).unwrap()
    });
    let bind_addr = host_quic.local_addr;
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let invite_code = OfflineInvite {
        protocol_major: 1,
        endpoint: bind_addr,
        room_id,
        host_cert_fingerprint: id.cert_fingerprint,
        seat_token,
        expires_unix_s: now_unix + 120,
    }
    .encode_compact()
    .unwrap();
    let decoded_invite = OfflineInvite::decode_compact(&invite_code, now_unix).unwrap();

    let (accept_tx, accept_rx) = std::sync::mpsc::sync_channel(1);
    host_rt.spawn(async move {
        let res = host_quic.accept_peer().await;
        let _ = accept_tx.send(res);
    });
    let dial_addr = decoded_invite.endpoint;
    let dial_fp = decoded_invite.host_cert_fingerprint;
    let guest_chan = guest_rt
        .run_blocking(async move { QuicLanGuest::connect(dial_addr, dial_fp).await })
        .unwrap();
    let (_peer_addr, host_chan) = accept_rx.recv().unwrap().unwrap();

    let mut fp = SessionFingerprint::new_nes_fceumm(
        &rom_bytes,
        "fceumm-0.3",
        "NTSC",
        60_098,
        FieldPresenceDigest::Missing,
    );
    fp.max_players = profile.max_players;
    let mut host = HostSession::new(
        HostConfig {
            host_name: "MacHost".into(),
            room_id,
            host_cert_fingerprint: id.cert_fingerprint,
            fingerprint: fp.clone(),
            delay_frames: 2,
            warmup_frames: profile.warmup_frames,
            checkpoint_interval: 60,
            allow_manual_endpoints: false,
            digest_timeout_ms: 5_000,
            liveness_timeout_ms: 10_000,
        },
        &rom_hex,
    );
    host.issue_invite(seat_token, 120_000);
    let mut guest = GuestSession::new(
        1,
        "MacGuest",
        GuestJoinMode::OfflineInvite(decoded_invite),
        fp,
        &rom_hex,
    );

    let host_gate = NetplayFrameGate::new(2, 60);
    let guest_gate = NetplayFrameGate::new(2, 60);

    let mut h_acts = host.on_connect(1, host_chan.tls_exporter_32, 0);
    let mut g_acts = guest.on_tls_connected(guest_chan.tls_exporter_32, 0);
    drain_and_route_pair_sync(
        &host_chan,
        &guest_chan,
        &mut host,
        &mut guest,
        &host_gate,
        &guest_gate,
        &mut h_acts,
        &mut g_acts,
        25,
    );
    assert_eq!(guest.phase, SessionPhase::Lobby);

    g_acts.extend(guest.set_ready(true));
    h_acts.extend(host.set_host_ready(true));
    drain_and_route_pair_sync(
        &host_chan,
        &guest_chan,
        &mut host,
        &mut guest,
        &host_gate,
        &guest_gate,
        &mut h_acts,
        &mut g_acts,
        25,
    );
    h_acts.extend(host.start_prepare().unwrap());
    drain_and_route_pair_sync(
        &host_chan,
        &guest_chan,
        &mut host,
        &mut guest,
        &host_gate,
        &guest_gate,
        &mut h_acts,
        &mut g_acts,
        25,
    );
    assert_eq!(guest.phase, SessionPhase::Preparing);

    let iso_h = LanIsolationConfig::create_under_temp("lanb-host", profile.warmup_frames).unwrap();
    let iso_g = LanIsolationConfig::create_under_temp("lanb-guest", profile.warmup_frames).unwrap();
    let iso_h_root = iso_h.isolated_root.clone();
    let iso_g_root = iso_g.isolated_root.clone();
    let rem_h = Remote::start_netplay(
        &bin,
        &rom_path,
        &iso_h,
        "nes",
        DisplayOptions::default(),
        Some(Box::new(host_gate.clone())),
    )
    .unwrap();
    let rem_g = Remote::start_netplay(
        &bin,
        &rom_path,
        &iso_g,
        "nes",
        DisplayOptions::default(),
        Some(Box::new(guest_gate.clone())),
    )
    .unwrap();
    rem_h.start_sim();
    rem_g.start_sim();
    for _ in 0..profile.warmup_frames {
        rem_h.netplay_warmup_step(false).unwrap();
        rem_g.netplay_warmup_step(false).unwrap();
    }
    rem_h.begin_netplay_match().unwrap();
    rem_g.begin_netplay_match().unwrap();
    for f in 0..2u64 {
        host_gate.push_commit(1, f, [NetplayPortInput::default(); 4]);
        guest_gate.push_commit(1, f, [NetplayPortInput::default(); 4]);
    }

    let init_h = rem_h.digest().unwrap();
    let init_g = rem_g.digest().unwrap();
    assert!(digests_equal(&init_h, &init_g));
    h_acts.extend(host.on_local_initialized(init_h.state_sha256, init_h.sram_sha256));
    g_acts.extend(guest.report_initialized(init_g.state_sha256, init_g.sram_sha256));
    drain_and_route_pair_sync(
        &host_chan,
        &guest_chan,
        &mut host,
        &mut guest,
        &host_gate,
        &guest_gate,
        &mut h_acts,
        &mut g_acts,
        25,
    );
    assert_eq!(host.phase, SessionPhase::Running);
    assert_eq!(guest.phase, SessionPhase::Running);

    for f in 0..60u64 {
        let target = f + 2;
        if target <= 59 {
            let ports = scripted_2p_input(target, 0xBEEF);
            h_acts.extend(host.submit_local_input(target, ports[0]));
            g_acts.extend(guest.sample_and_send_input(target, || ports));
        }
        drain_and_route_pair_sync(
            &host_chan,
            &guest_chan,
            &mut host,
            &mut guest,
            &host_gate,
            &guest_gate,
            &mut h_acts,
            &mut g_acts,
            2,
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        while host_gate.local_executed_frame() < f as i64 || guest_gate.local_executed_frame() < f as i64 {
            assert!(Instant::now() < deadline, "timed out waiting for FCEUmm frame {f}");
            for rep in host_gate.drain_executed_reports() {
                h_acts.extend(host.on_local_executed(rep.frame, rep.input_epoch));
            }
            for rep in guest_gate.drain_executed_reports() {
                g_acts.extend(guest.on_frame_executed(rep.frame, rep.input_epoch, 200));
            }
            drain_and_route_pair_sync(
                &host_chan,
                &guest_chan,
                &mut host,
                &mut guest,
                &host_gate,
                &guest_gate,
                &mut h_acts,
                &mut g_acts,
                2,
            );
        }
        for rep in host_gate.drain_executed_reports() {
            h_acts.extend(host.on_local_executed(rep.frame, rep.input_epoch));
        }
        for rep in guest_gate.drain_executed_reports() {
            g_acts.extend(guest.on_frame_executed(rep.frame, rep.input_epoch, 200));
        }
    }

    let ckpt_h = rem_h.digest().unwrap();
    let ckpt_g = rem_g.digest().unwrap();
    assert_eq!(ckpt_h.exec_count, profile.warmup_frames as u64 + 60);
    assert!(digests_equal(&ckpt_h, &ckpt_g));
    h_acts.extend(host.submit_local_digest(59, ckpt_h.state_sha256, ckpt_h.sram_sha256, 300));
    g_acts.extend(guest.send_checkpoint_digest(1, 59, ckpt_g.state_sha256, ckpt_g.sram_sha256, 300));
    drain_and_route_pair_sync(
        &host_chan,
        &guest_chan,
        &mut host,
        &mut guest,
        &host_gate,
        &guest_gate,
        &mut h_acts,
        &mut g_acts,
        25,
    );
    assert_eq!(host.peer_state.cursors.last_verified_digest_frame, 59);
    assert_eq!(guest.peer_state.cursors.last_verified_digest_frame, 59);

    h_acts.extend(host.request_pause(PauseReason::UserMenu));
    rem_h.set_netplay_paused(true);
    rem_g.set_netplay_paused(true);
    rem_h.clear_ports();
    rem_g.clear_ports();
    host_gate.enter_pause(1, 59);
    guest_gate.enter_pause(1, 59);
    drain_and_route_pair_sync(
        &host_chan,
        &guest_chan,
        &mut host,
        &mut guest,
        &host_gate,
        &guest_gate,
        &mut h_acts,
        &mut g_acts,
        25,
    );
    assert_eq!(host.phase, SessionPhase::Paused { barrier_frame: 59 });
    assert_eq!(guest.phase, SessionPhase::Paused { barrier_frame: 59 });

    h_acts.extend(host.request_resume(3).unwrap());
    let mut h_buf_dummy = LocalSampleBuffer::new(1, 2);
    let mut g_buf_dummy = LocalSampleBuffer::new(1, 2);
    host_gate.resume_epoch(1, 2, 59, 3, &mut h_buf_dummy);
    guest_gate.resume_epoch(1, 2, 59, 3, &mut g_buf_dummy);
    rem_h.set_netplay_epoch(2);
    rem_g.set_netplay_epoch(2);
    rem_h.set_netplay_paused(false);
    rem_g.set_netplay_paused(false);
    drain_and_route_pair_sync(
        &host_chan,
        &guest_chan,
        &mut host,
        &mut guest,
        &host_gate,
        &guest_gate,
        &mut h_acts,
        &mut g_acts,
        25,
    );
    assert_eq!(host.phase, SessionPhase::Running);
    assert_eq!(guest.phase, SessionPhase::Running);

    for f in 60..=64u64 {
        if f >= 63 {
            let ports = scripted_2p_input(f, 0xCAFE);
            h_acts.extend(host.submit_local_input(f, ports[0]));
            g_acts.extend(guest.sample_and_send_input(f, || ports));
        }
        drain_and_route_pair_sync(
            &host_chan,
            &guest_chan,
            &mut host,
            &mut guest,
            &host_gate,
            &guest_gate,
            &mut h_acts,
            &mut g_acts,
            2,
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        while host_gate.local_executed_frame() < f as i64 || guest_gate.local_executed_frame() < f as i64 {
            assert!(Instant::now() < deadline, "timed out waiting for resumed frame {f}");
            for rep in host_gate.drain_executed_reports() {
                h_acts.extend(host.on_local_executed(rep.frame, rep.input_epoch));
            }
            for rep in guest_gate.drain_executed_reports() {
                g_acts.extend(guest.on_frame_executed(rep.frame, rep.input_epoch, 400));
            }
            drain_and_route_pair_sync(
                &host_chan,
                &guest_chan,
                &mut host,
                &mut guest,
                &host_gate,
                &guest_gate,
                &mut h_acts,
                &mut g_acts,
                2,
            );
        }
        for rep in host_gate.drain_executed_reports() {
            h_acts.extend(host.on_local_executed(rep.frame, rep.input_epoch));
        }
        for rep in guest_gate.drain_executed_reports() {
            g_acts.extend(guest.on_frame_executed(rep.frame, rep.input_epoch, 400));
        }
    }

    let final_h = rem_h.digest().unwrap();
    let final_g = rem_g.digest().unwrap();
    assert_eq!(final_h.exec_count, profile.warmup_frames as u64 + 65);
    assert_ne!(final_h.sram_sha256, init_h.sram_sha256);
    assert!(
        digests_equal(&final_h, &final_g),
        "QUIC + FCEUmm post-resume digests mismatch: host={} guest={}",
        &hex32(&final_h.state_sha256)[..12],
        &hex32(&final_g.state_sha256)[..12]
    );

    host_gate.end();
    guest_gate.end();
    rem_h.end_netplay();
    rem_g.end_netplay();
    rem_h.shutdown_and_wait();
    rem_g.shutdown_and_wait();
    host_chan.close(0, b"done");
    guest_chan.close(0, b"done");
    let _ = iso_h.cleanup();
    let _ = iso_g.cleanup();
    assert!(!iso_h_root.exists() && !iso_g_root.exists());
}

fn poll_live_until<F>(
    runner: &LiveMatchRunner,
    label: &str,
    timeout: Duration,
    mut pred: F,
) -> LiveStatusSnapshot
where
    F: FnMut(&LiveStatusSnapshot) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let snap = runner.snapshot();
        if pred(&snap) {
            return snap;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for `{label}`; snapshot: phase={:?} epoch={} delay={} err={:?} digest={} exec={} cluster={}",
            snap.phase,
            snap.epoch,
            snap.delay_frames,
            snap.last_error,
            snap.telemetry.last_verified_digest_frame,
            snap.telemetry.local_executed_frame,
            snap.telemetry.cluster_min_executed_frame,
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn assert_no_temp_isolation_dirs_with_prefix(prefix: &str) {
    let base = std::env::temp_dir().join("retrobox-lan-sessions");
    let Ok(entries) = std::fs::read_dir(&base) else {
        return;
    };
    let pid_suffix = format!("-{}", std::process::id());
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        assert!(
            !(name.starts_with(prefix) && name.ends_with(&pid_suffix)),
            "leaked LAN isolation sandbox dir: {}",
            entry.path().display()
        );
    }
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/"]
fn fceumm_lan_c_live_quic_match_with_probe_overlay_audio_pause_resume_and_rematch() {
    let dir = TempDirGuard::new("fceumm-lanc-live");
    let rom_bytes = HomebrewSample::BatterySram2p.build_ines_rom();
    let rom_path = dir.path().join("battery_sram_2p.nes");
    std::fs::write(&rom_path, &rom_bytes).unwrap();
    let rom_hex = HomebrewSample::BatterySram2p.rom_sha256_hex();
    let profile = netplay_profile_for("nes").unwrap();
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_retrobox"));

    let id = RoomIdentity::generate_ephemeral().unwrap();
    let mut fp = build_nes_fingerprint_from_rom(
        &rom_bytes,
        "fceumm-0.3",
        "NTSC",
        60_098,
        FieldPresenceDigest::Missing,
    );
    fp.max_players = profile.max_players;
    let room_id = [0xC1; 16];
    let seat_token = [0xC2; 16];

    let host_prefix = format!("lan-c-host-{}", std::process::id());
    let guest_prefix = format!("lan-c-guest-{}", std::process::id());

    let (host, h_init) = LiveMatchRunner::start_host(
        LiveHostLaunchConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity: id.clone(),
            host_cfg: HostConfig {
                host_name: "MacHost".into(),
                room_id,
                host_cert_fingerprint: id.cert_fingerprint,
                fingerprint: fp.clone(),
                delay_frames: 2,
                warmup_frames: profile.warmup_frames,
                checkpoint_interval: 60,
                allow_manual_endpoints: false,
                digest_timeout_ms: 5_000,
                liveness_timeout_ms: 10_000,
            },
            rom_sha256_hex: rom_hex.clone(),
            record_trace: false,
        },
        remote_worker_factory(
            bin.clone(),
            rom_path.clone(),
            host_prefix.clone(),
            profile.warmup_frames,
            DisplayOptions::default(),
        ),
    )
    .unwrap();

    host.send(LiveCommand::IssueInvite {
        seat_token,
        ttl_secs: 120,
    })
    .unwrap();
    let h_inv = poll_live_until(&host, "invite issued", Duration::from_secs(3), |s| {
        s.last_invite_code.is_some()
    });
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let invite = OfflineInvite::decode_compact(
        h_inv.last_invite_code.as_deref().unwrap(),
        now_unix,
    )
    .unwrap();

    let (guest, _g_init) = LiveMatchRunner::start_guest(
        LiveGuestLaunchConfig {
            server_addr: h_init.local_addr.unwrap(),
            expected_host_cert_fp: id.cert_fingerprint,
            guest_name: "MacGuest".into(),
            join_mode: GuestJoinMode::OfflineInvite(invite),
            fingerprint: fp,
            rom_sha256_hex: rom_hex,
            record_trace: false,
        },
        remote_worker_factory(
            bin,
            rom_path,
            guest_prefix.clone(),
            profile.warmup_frames,
            DisplayOptions::default(),
        ),
    )
    .unwrap();

    poll_live_until(&host, "guest admitted", Duration::from_secs(5), |s| {
        s.seat_owners[1] != SeatOwner::Empty
    });
    poll_live_until(&guest, "guest compat ok", Duration::from_secs(5), |s| {
        s.compat_report.as_ref().is_some_and(|r| r.compatible)
    });

    // 1) 开局前延迟探测
    host.send(LiveCommand::RunDelayProbe(DelayProbeConfig {
        warmup_samples: 4,
        formal_samples: 12,
        ..DelayProbeConfig::default()
    }))
    .unwrap();
    let h_probe = poll_live_until(&host, "delay probe complete", Duration::from_secs(5), |s| {
        s.probe_summary.is_some()
    });
    assert_eq!(h_probe.probe_summary.unwrap().samples_collected, 12);

    // 2) 准备并开局 -> 真实 FCEUmm 预热 + 初始状态签名校验 + QUIC 实时锁步推进
    host.send(LiveCommand::SetReady(true)).unwrap();
    guest.send(LiveCommand::SetReady(true)).unwrap();
    poll_live_until(&host, "both ready", Duration::from_secs(5), |s| {
        s.seats.len() >= 2 && s.seats.iter().all(|seat| seat.ready)
    });
    host.send(LiveCommand::StartMatch).unwrap();
    poll_live_until(&host, "host FCEUmm running", Duration::from_secs(10), |s| {
        s.phase == Some(SessionPhase::Running)
    });
    poll_live_until(&guest, "guest FCEUmm running", Duration::from_secs(10), |s| {
        s.phase == Some(SessionPhase::Running)
    });

    // 3) 用 NetplayCoordinator + Headless Runtime 验证主动输入 + 浮层/失焦中立屏蔽 + AudioOutput 统计
    let mut rt = Runtime::new_headless(|_| Err("headless test".into()));
    rt.audio.push(&vec![320i16; 735 * 2], 44_100.0);
    assert!(rt.audio.buffered_frames() > 0);
    rt.input.set_keyboard_key_for("nes", "a", true);
    let mut coord = NetplayCoordinator::new();
    let _ = coord.attach(host, h_init, Some(Arc::new(PersonalAccessAudit::default())));

    let mut overlay_ports = [NetplayPortInput::default(); NETPLAY_PORTS];
    overlay_ports[0].buttons = BTN_A | BTN_START;
    guest
        .send(LiveCommand::SetLocalInputs {
            ports: overlay_ports,
            suppressed: true,
        })
        .unwrap();

    let mut saw_throttled = false;
    for step in 0..8 {
        let overlay = step >= 4;
        let tick_res = coord.tick_main_loop(&mut rt, overlay, true);
        if step == 0 {
            assert!(tick_res.is_some());
        } else if step < 3 {
            saw_throttled |= tick_res.is_none();
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    assert!(saw_throttled, "coord must throttle HUD updates to <= 4 Hz");

    let mut p1_ports = [NetplayPortInput::default(); NETPLAY_PORTS];
    p1_ports[0].buttons = BTN_A;
    coord
        .send(LiveCommand::SetLocalInputs {
            ports: p1_ports,
            suppressed: false,
        })
        .unwrap();

    // 等双端真实 FCEUmm 跨过 2 个自动检查点（59, 119）
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let snap = coord.refresh_snapshot_now().unwrap();
        if snap.telemetry.last_verified_digest_frame >= 119 {
            assert_eq!(snap.telemetry.first_failed_digest_frame, None);
            assert!(format_live_hud_banner(&snap, true).is_none());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for FCEUmm checkpoints 59 & 119; snap={:?} err={:?}",
            snap.phase,
            snap.last_error
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let g_ckpt = poll_live_until(
        &guest,
        "guest FCEUmm reached checkpoint 119",
        Duration::from_secs(6),
        |s| s.telemetry.last_verified_digest_frame >= 119,
    );
    assert_eq!(g_ckpt.telemetry.first_failed_digest_frame, None);

    // 4) 同步暂停（真实清口）+ 改 D=3 恢复到 epoch 2，跨过下一个检查点
    coord.send(LiveCommand::RequestPause(PauseReason::UserMenu)).unwrap();
    let pause_deadline = Instant::now() + Duration::from_secs(6);
    let paused_barrier = loop {
        let snap = coord.refresh_snapshot_now().unwrap();
        if let Some(SessionPhase::Paused { barrier_frame }) = snap.phase {
            assert!(
                format_live_hud_banner(&snap, false)
                    .as_deref()
                    .unwrap()
                    .contains("暂停")
            );
            break barrier_frame;
        }
        assert!(Instant::now() < pause_deadline, "timed out waiting for FCEUmm pause");
        std::thread::sleep(Duration::from_millis(15));
    };
    poll_live_until(&guest, "guest paused at identical barrier", Duration::from_secs(5), |s| {
        s.phase == Some(SessionPhase::Paused { barrier_frame: paused_barrier })
    });

    coord.send(LiveCommand::RequestResume { new_delay: 3 }).unwrap();
    let next_chk = (((paused_barrier.max(0) as u64) + 65) / 60 + 1) * 60 - 1;
    let res_deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let snap = coord.refresh_snapshot_now().unwrap();
        if snap.epoch == 2
            && snap.delay_frames == 3
            && snap.telemetry.last_verified_digest_frame >= next_chk as i64
        {
            assert_eq!(snap.telemetry.first_failed_digest_frame, None);
            break;
        }
        assert!(
            Instant::now() < res_deadline,
            "timed out waiting for post-resume checkpoint {next_chk}; snap: epoch={} delay={} digest={}",
            snap.epoch,
            snap.delay_frames,
            snap.telemetry.last_verified_digest_frame,
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    // 5) 再来一局（Rematch -> epoch 3，重生成全新 FCEUmm 隔离进程与空存档，且遥测清零后真推进到 >= 59）
    coord.send(LiveCommand::RequestRematch).unwrap();
    let rematch_deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let snap = coord.refresh_snapshot_now().unwrap();
        if snap.epoch == 3
            && snap.telemetry.local_executed_frame >= 59
            && snap.telemetry.last_verified_digest_frame >= 59
        {
            assert_eq!(snap.telemetry.first_failed_digest_frame, None);
            break;
        }
        assert!(
            Instant::now() < rematch_deadline,
            "timed out waiting for FCEUmm rematch epoch 3 checkpoint 59; phase={:?} epoch={} exec={} digest={} err={:?}",
            snap.phase,
            snap.epoch,
            snap.telemetry.local_executed_frame,
            snap.telemetry.last_verified_digest_frame,
            snap.last_error,
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    guest.shutdown("lan-c complete");
    coord.shutdown("lan-c complete");
    assert_no_temp_isolation_dirs_with_prefix(&host_prefix);
    assert_no_temp_isolation_dirs_with_prefix(&guest_prefix);
}

struct CorruptAtFrameGate {
    inner: NetplayFrameGate,
    corrupt_frame: u64,
}

impl FrameGate for CorruptAtFrameGate {
    fn poll_decision(&mut self) -> FrameGateDecision {
        self.inner.poll_decision()
    }

    fn wants_checkpoint_digest(&self, frame: u64, input_epoch: u64) -> bool {
        self.inner.wants_checkpoint_digest(frame, input_epoch)
    }

    fn on_frame_executed(&mut self, mut report: FrameExecutedReport) {
        if report.frame == self.corrupt_frame {
            if let Some(d) = report.digest.as_mut() {
                d.state_sha256[0] ^= 0x5A;
            }
        }
        self.inner.on_frame_executed(report);
    }
}

struct FaultInjectingWorker {
    remote: Option<Remote>,
    isolation: Option<LanIsolationConfig>,
}

impl NetplayWorkerControl for FaultInjectingWorker {
    fn warmup_and_initial_digest(
        &mut self,
        warmup_frames: u32,
    ) -> Result<ExecutedDigestSnapshot, String> {
        let Some(remote) = self.remote.as_ref() else {
            return Err("closed".into());
        };
        for _ in 0..warmup_frames {
            remote.netplay_warmup_step(false).map_err(|e| e.to_string())?;
        }
        let d = remote.digest().map_err(|e| e.to_string())?;
        Ok(ExecutedDigestSnapshot {
            state_bytes: d.state_bytes,
            state_sha256: d.state_sha256,
            has_sram: d.has_sram,
            sram_bytes: d.sram_bytes,
            sram_sha256: d.sram_sha256,
            exec_count: d.exec_count,
        })
    }

    fn start_gated(&mut self) {
        if let Some(r) = self.remote.as_ref() {
            let _ = r.begin_netplay_match();
            r.start_sim();
        }
    }

    fn set_paused(&mut self, paused: bool) {
        if let Some(r) = self.remote.as_ref() {
            r.set_netplay_paused(paused);
        }
    }

    fn set_epoch(&mut self, new_epoch: u64) {
        if let Some(r) = self.remote.as_ref() {
            r.set_netplay_epoch(new_epoch);
        }
    }

    fn clear_ports(&mut self) {
        if let Some(r) = self.remote.as_ref() {
            r.clear_ports();
        }
    }

    fn end_and_shutdown(&mut self) {
        if let Some(r) = self.remote.take() {
            r.end_netplay();
            r.shutdown_and_wait();
        }
        if let Some(iso) = self.isolation.take() {
            let _ = iso.cleanup();
        }
    }
}

impl Drop for FaultInjectingWorker {
    fn drop(&mut self) {
        self.end_and_shutdown();
    }
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/"]
fn fceumm_lan_c_injected_desync_halts_cleanly_and_exports_trace() {
    let dir = TempDirGuard::new("fceumm-lanc-desync");
    let rom_bytes = HomebrewSample::BatterySram2p.build_ines_rom();
    let rom_hash = sha256_bytes(&rom_bytes);
    let rom_path = dir.path().join("battery_sram_2p.nes");
    std::fs::write(&rom_path, &rom_bytes).unwrap();
    let rom_hex = HomebrewSample::BatterySram2p.rom_sha256_hex();
    let profile = netplay_profile_for("nes").unwrap();
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_retrobox"));

    let id = RoomIdentity::generate_ephemeral().unwrap();
    let mut fp = build_nes_fingerprint_from_rom(
        &rom_bytes,
        "fceumm-0.3",
        "NTSC",
        60_098,
        FieldPresenceDigest::Missing,
    );
    fp.max_players = profile.max_players;
    let room_id = [0xD1; 16];
    let seat_token = [0xD2; 16];

    let host_prefix = format!("lan-c-dhost-{}", std::process::id());
    let guest_prefix = format!("lan-c-dguest-{}", std::process::id());

    let (host, h_init) = LiveMatchRunner::start_host(
        LiveHostLaunchConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity: id.clone(),
            host_cfg: HostConfig {
                host_name: "DesyncHost".into(),
                room_id,
                host_cert_fingerprint: id.cert_fingerprint,
                fingerprint: fp.clone(),
                delay_frames: 2,
                warmup_frames: profile.warmup_frames,
                checkpoint_interval: 60,
                allow_manual_endpoints: false,
                digest_timeout_ms: 5_000,
                liveness_timeout_ms: 10_000,
            },
            rom_sha256_hex: rom_hex.clone(),
            record_trace: true,
        },
        remote_worker_factory(
            bin.clone(),
            rom_path.clone(),
            host_prefix.clone(),
            profile.warmup_frames,
            DisplayOptions::default(),
        ),
    )
    .unwrap();

    host.send(LiveCommand::IssueInvite {
        seat_token,
        ttl_secs: 120,
    })
    .unwrap();
    let h_inv = poll_live_until(&host, "invite issued", Duration::from_secs(3), |s| {
        s.last_invite_code.is_some()
    });
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let invite = OfflineInvite::decode_compact(
        h_inv.last_invite_code.as_deref().unwrap(),
        now_unix,
    )
    .unwrap();

    let gp = guest_prefix.clone();
    let r_path_g = rom_path.clone();
    let fault_factory: WorkerFactory = Box::new(move |gate| {
        let iso = LanIsolationConfig::create_under_temp(&format!("{gp}-ep1"), profile.warmup_frames)
            .map_err(|e| e.to_string())?;
        let wrapped_gate = CorruptAtFrameGate {
            inner: gate,
            corrupt_frame: 59,
        };
        let remote = Remote::start_netplay(
            &bin,
            &r_path_g,
            &iso,
            "nes",
            DisplayOptions::default(),
            Some(Box::new(wrapped_gate)),
        )
        .map_err(|e| {
            let _ = iso.cleanup();
            e.to_string()
        })?;
        Ok(Box::new(FaultInjectingWorker {
            remote: Some(remote),
            isolation: Some(iso),
        }))
    });

    let (guest, _) = LiveMatchRunner::start_guest(
        LiveGuestLaunchConfig {
            server_addr: h_init.local_addr.unwrap(),
            expected_host_cert_fp: id.cert_fingerprint,
            guest_name: "DesyncGuest".into(),
            join_mode: GuestJoinMode::OfflineInvite(invite),
            fingerprint: fp,
            rom_sha256_hex: rom_hex,
            record_trace: false,
        },
        fault_factory,
    )
    .unwrap();

    poll_live_until(&host, "guest admitted", Duration::from_secs(5), |s| {
        s.seat_owners[1] != SeatOwner::Empty
    });
    host.send(LiveCommand::SetReady(true)).unwrap();
    guest.send(LiveCommand::SetReady(true)).unwrap();
    poll_live_until(&host, "both ready", Duration::from_secs(5), |s| {
        s.seats.len() >= 2 && s.seats.iter().all(|seat| seat.ready)
    });
    host.send(LiveCommand::StartMatch).unwrap();
    poll_live_until(&host, "running", Duration::from_secs(10), |s| {
        s.phase == Some(SessionPhase::Running)
    });

    // 等待第 59 帧检查点触发失步检测与局势冻结
    let h_desync = poll_live_until(&host, "desync detected at 59", Duration::from_secs(12), |s| {
        matches!(s.phase, Some(SessionPhase::Desynced { .. })) && s.exported_trace_bytes.is_some()
    });
    assert!(matches!(
        h_desync.phase,
        Some(SessionPhase::Desynced {
            checkpoint_frame: 59,
            ..
        })
    ));
    assert!(format_live_hud_banner(&h_desync, true)
        .unwrap()
        .contains(".trace"));

    let g_desync = poll_live_until(&guest, "guest entered Desynced", Duration::from_secs(5), |s| {
        matches!(s.phase, Some(SessionPhase::Desynced { .. }))
    });
    assert!(matches!(
        g_desync.phase,
        Some(SessionPhase::Desynced {
            checkpoint_frame: 59,
            ..
        })
    ));

    assert!(g_desync.exported_trace_bytes.is_none());
    assert!(!format_live_hud_banner(&g_desync, true).unwrap().contains(".trace"));

    // 通过 NetplayCoordinator 写出脱敏 .trace 文件并验证其离线结构
    let trace_dir = dir.path().join("traces");
    let mut coord = NetplayCoordinator::new();
    let _ = coord.attach(host, h_desync, None);
    let trace_path = coord
        .export_desync_trace(&trace_dir)
        .unwrap()
        .expect("exported trace file");
    let raw_trace = std::fs::read(&trace_path).unwrap();
    let decoded = OfflineTraceLog::decode(&raw_trace).unwrap();
    assert_eq!(decoded.rom_sha256, rom_hash);
    assert!(decoded.frames.len() >= 59);

    guest.shutdown("desync cleanup");
    coord.shutdown("desync cleanup");
    assert_no_temp_isolation_dirs_with_prefix(&host_prefix);
    assert_no_temp_isolation_dirs_with_prefix(&guest_prefix);
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/"]
fn fceumm_lan_d_slint_host_ui_to_quic_guest_full_open_play_pause_rematch_leave_loop() {
    exercise_host_lobby("nes", HomebrewSample::BatterySram2p.build_ines_rom());
}

fn peer_fingerprint(path: &Path, bytes: &[u8]) -> SessionFingerprint {
    let profile = retrobox_domain::netplay::lan_game_profile(path).unwrap();
    if profile.platform == "arcade" {
        return retrobox_app::netplay_session::inspect_lan_game(
            Path::new(env!("CARGO_BIN_EXE_retrobox")), path, bytes,
        ).unwrap();
    }
    let core = load_platform_core(retrobox_domain::platform::profile_for(profile.platform).unwrap()).unwrap();
    let fps = match profile.platform {
        "nes" => 60_098,
        "snes" => 60_099,
        "megadrive" => 59_923,
        "pce" => 59_826,
        "atari2600" => 59_920,
        _ => unreachable!(),
    };
    SessionFingerprint::for_profile(
        profile, bytes, core.identity.clone(), "NTSC", fps, FieldPresenceDigest::Missing,
    )
}

fn exercise_host_lobby(ext: &'static str, rom_bytes: Vec<u8>) {
    exercise_host_file(format!("test.{ext}"), rom_bytes);
}

fn exercise_host_file(name: String, rom_bytes: Vec<u8>) {
    exercise_host_route(name, rom_bytes, None);
}

fn exercise_host_route(name: String, rom_bytes: Vec<u8>, route: Option<retrobox_domain::netplay::ArcadeRoute>) {
    run_on_slint_thread(move || {
    let dir = TempDirGuard::new("land-host-ui");
    let rom_path = dir.path().join(name);
    std::fs::write(&rom_path, &rom_bytes).unwrap();
    let rom_hex = hex32(&sha256_bytes(&rom_bytes));
    lan_multicore::stage_test_bios(&rom_path);
    let platform = retrobox_domain::netplay::lan_game_profile(&rom_path).unwrap().platform;
    let sram_dir = dir.path().join("sram");
    std::fs::create_dir_all(&sram_dir).unwrap();
    let lib_root = dir.path().join("library");
    std::fs::create_dir_all(&lib_root).unwrap();
    let sync_root = dir.path().join("sync");
    std::fs::create_dir_all(&sync_root).unwrap();

    let mut lib = GameLibrary::open(dir.path().join("library.tsv")).unwrap();
    let entry = GameLibrary::build_entry(&rom_path).unwrap();
    lib.upsert_entry(entry.clone());
    lib.save().unwrap();
    let personal_sram_file = sram_dir.join(format!("{}.srm", entry.id));
    let sentinel_sram = vec![0x4Au8; 8192];
    std::fs::write(&personal_sram_file, &sentinel_sram).unwrap();
    let sram_before = snapshot_tree_files(&sram_dir);
    let sync_before = snapshot_tree_files(&sync_root);

    let library = Arc::new(Mutex::new(lib));
    let engine = Arc::new(Mutex::new(Engine::new(Box::new(
        LocalFolderProvider::new(&sync_root).unwrap(),
    ))));
    let runtime = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let ui = AppWindow::new().unwrap();
    let io = ui_io::UiIo::new(&ui, runtime.clone());
    let display = retrobox_app::graphics::bind(&ui, &io, runtime.clone(), dir.path().join("display.json"));
    let session = ui_io::Session {
        io: io.clone(),
        library: library.clone(),
        engine,
        sram_dir: sram_dir.clone(),
    };
    let netplay = Arc::new(Mutex::new(retrobox_app::bindings::netplay::NetplayUiState::new()));
    retrobox_app::bindings::netplay::bind_netplay_actions(&ui, &runtime, &session, &io, &netplay);

    // 1) 在详情页打开 LAN Netplay 并点击创建房间（全程后台异步，不阻塞 UI）
    let detail_card = retrobox_ui::LibraryGame {
        game_id: entry.id.clone().into(),
        title: entry.title.clone().into(),
        platform: retrobox_domain::platform::display_for(platform).into(),
        ..Default::default()
    };
    ui.set_detail(detail_card);
    ui.set_detail_open(true);
    ui.invoke_open_netplay_for_detail();

    let pump_ui_once = {
        let ui_ref = &ui;
        let rt_ref = &runtime;
        let np_ref = &netplay;
        let io_ref = &io;
        let disp_ref = &display;
        move || {
            let overlay_open = ui_ref.get_pause_open() || ui_ref.get_app_exit_confirm_open();
            {
                let mut st = np_ref.lock().unwrap();
                retrobox_app::bindings::netplay::drive_netplay_main_loop(
                    ui_ref,
                    rt_ref,
                    &mut st,
                    io_ref,
                    overlay_open,
                );
            }
            if ui_ref.get_current_page() == "playing" && !ui_ref.get_busy() {
                let mut rt = rt_ref.borrow_mut();
                rt.ensure_sim();
                if let Ok(Some(delivered)) = rt.tick_delivered() {
                    match delivered {
                        retrobox_emulator::runtime::DeliveredFrame::Rgba(rgba, w, h) => {
                            rt.pending_io_surface = None;
                            rt.pending_picture = Some((rgba, w, h));
                        }
                        retrobox_emulator::runtime::DeliveredFrame::NativeIOSurface {
                            surface_id,
                            width,
                            height,
                            lease,
                        } => {
                            rt.pending_picture = None;
                            rt.pending_io_surface = Some((surface_id, width, height, lease));
                        }
                        retrobox_emulator::runtime::DeliveredFrame::NativeAhb { .. } => {}
                    }
                }
            }
            disp_ref.borrow_mut().update(ui_ref, &mut rt_ref.borrow_mut());
        }
    };

    // 用 Slint Timer 推进事件循环，验证完整房主 UI <-> 真实 QUIC 客机闭环
    let stage = Rc::new(RefCell::new(0u32));
    let guest_holder: Rc<RefCell<Option<LiveMatchRunner>>> = Rc::new(RefCell::new(None));
    let guest_prefix = format!("lan-d-guest-{}", std::process::id());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_retrobox"));
    let profile = netplay_profile_for(platform).unwrap();
    let fp_guest = if let Some(route) = route {
        retrobox_app::netplay_session::inspect_lan_game_with_route(
            Path::new(env!("CARGO_BIN_EXE_retrobox")), &rom_path, &rom_bytes, Some(route),
        ).unwrap()
    } else {
        peer_fingerprint(&rom_path, &rom_bytes)
    };
    let pause_check_exec = Rc::new(RefCell::new(-1i32));
    let ui_weak = ui.as_weak();
    let guest_cell = Rc::clone(&guest_holder);
    let stage_cell = Rc::clone(&stage);
    let exec_cell = Rc::clone(&pause_check_exec);
    let started = Instant::now();
    let rom_path_g = rom_path.clone();
    let rom_hex_g = rom_hex.clone();
    let fp_g = fp_guest.clone();
    let gp = guest_prefix.clone();

    let finish_flag = Rc::new(RefCell::new(false));
    let ff = Rc::clone(&finish_flag);

    // 显式手动分步循环：每次运行短计时器（10ms），配合 pump_ui_once() 绝对安全、无生命周期复杂度！
    let step_event_loop = |ms: u64| {
        let quit_timer = slint::Timer::default();
        quit_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), || {
            let _ = slint::quit_event_loop();
        });
        slint::run_event_loop().unwrap();
        quit_timer.stop();
        pump_ui_once();
    };

    let mut did_switch = false;
    let mut did_create = false;
    let mut did_spawn_guest = false;
    let mut replaced_invite = None;
    let mut did_probe = false;
    let mut did_start = false;
    let mut opened_pause = false;
    let mut did_sync_pause = false;
    let mut did_resume = false;
    let mut did_rematch = false;
    let mut did_leave = false;

    while !*ff.borrow() {
        assert!(
            started.elapsed() < Duration::from_secs(40),
            "LAN-D UI + {platform} close-loop timed out at flags: create={did_create} guest={did_spawn_guest} probe={did_probe} start={did_start} pause={opened_pause} sync_pause={did_sync_pause} resume={did_resume} rematch={did_rematch} leave={did_leave} page={} phase={} err={}",
            ui.get_current_page(),
            ui.get_netplay_phase(),
            ui.get_netplay_error_message(),
        );
        step_event_loop(10);

        if !did_create && ui.get_netplay_game_supported() && ui.get_netplay_interfaces().row_count() > 0 {
            if route == Some(retrobox_domain::netplay::ArcadeRoute::Mame) {
                if !did_switch {
                    assert_eq!(ui.get_netplay_next_core(), "MAME");
                    ui.invoke_netplay_switch_arcade();
                    did_switch = true;
                    continue;
                }
                if ui.get_netplay_next_core() == "..." { continue; }
                assert!(ui.get_netplay_arcade_label().starts_with("MAME"), "{}", ui.get_netplay_error_message());
            }
            let ifaces = ui.get_netplay_interfaces();
            let lo_idx = (0..ifaces.row_count())
                .find(|&idx| ifaces.row_data(idx).unwrap().contains("127.0.0.1"))
                .unwrap_or(0);
            ui.set_netplay_iface_index(lo_idx as i32);
            ui.set_netplay_nickname("MacHostUi".into());
            ui.invoke_netplay_create_room();
            did_create = true;
            continue;
        }
        if did_create && !did_spawn_guest && ui.get_netplay_active() && !ui.get_netplay_invite_code().is_empty() {
            assert!(ui.get_netplay_invite_qr().size().width >= 45);
            if platform == "nes" {
                if let Some(old) = &replaced_invite {
                    assert_ne!(old, &ui.get_netplay_invite_code());
                    assert!(ui.get_netplay_invite_seconds_left() > 0);
                } else {
                    replaced_invite = Some(ui.get_netplay_invite_code());
                    ui.invoke_netplay_refresh_invite();
                    ui.invoke_netplay_revoke_invite();
                    ui.invoke_netplay_refresh_invite();
                    assert!(ui.get_netplay_invite_code().is_empty());
                    assert_eq!(ui.get_netplay_invite_qr().size().width, 0);
                    assert_eq!(ui.get_netplay_invite_seconds_left(), 0);
                    continue;
                }
            }
            let inv = OfflineInvite::decode_compact(
                ui.get_netplay_invite_code().as_str(),
                SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs(),
            )
            .unwrap();
            let mut fp = fp_g.clone();
            fp.max_players = profile.max_players;
            let (g, _) = LiveMatchRunner::start_guest(
                LiveGuestLaunchConfig {
                    server_addr: inv.endpoint,
                    expected_host_cert_fp: inv.host_cert_fingerprint,
                    guest_name: "MacGuest".into(),
                    join_mode: GuestJoinMode::OfflineInvite(inv),
                    fingerprint: fp,
                    rom_sha256_hex: rom_hex_g.clone(),
                    record_trace: false,
                },
                retrobox_app::netplay_session::remote_worker_factory_with_handle(
                    bin.clone(),
                    rom_path_g.clone(),
                    gp.clone(),
                    profile.warmup_frames,
                    DisplayOptions::default(), None, Some(fp_g.clone()),
                ),
            )
            .unwrap();
            *guest_cell.borrow_mut() = Some(g);
            did_spawn_guest = true;
            continue;
        }
        if did_spawn_guest && !did_probe && ui.get_netplay_phase() == "lobby" {
            assert!(ui.get_netplay_invite_code().is_empty());
            assert_eq!(ui.get_netplay_invite_qr().size().width, 0);
            assert_eq!(ui.get_netplay_invite_seconds_left(), 0);
            if let Some(g) = guest_cell.borrow().as_ref() {
                let _ = g.send(LiveCommand::SetReady(true));
            }
            ui.invoke_netplay_run_probe();
            did_probe = true;
            continue;
        }
        if did_probe && !did_start && ui.get_netplay_probe_status() == "done" && ui.get_netplay_can_ready() {
            if !ui.get_netplay_local_ready() {
                ui.invoke_netplay_toggle_ready();
            }
            if ui.get_netplay_can_start() {
                ui.invoke_netplay_start_match();
                did_start = true;
            }
            continue;
        }
        if did_start
            && !opened_pause
            && ui.get_current_page() == "playing"
            && ui.get_netplay_in_match()
            && ui.get_netplay_verified_frame() >= 59
            && ui.get_game_frame().size().width > 0
        {
            // 打开本地暂停浮层（浮层本身不让单端停机：验证执行帧继续向前推进！）
            ui.set_pause_open(true);
            *exec_cell.borrow_mut() = ui.get_netplay_executed_frame();
            opened_pause = true;
            continue;
        }
        if opened_pause
            && !did_sync_pause
            && ui.get_pause_open()
            && ui.get_netplay_executed_frame() > *exec_cell.borrow() + 10
        {
            ui.set_pause_open(false);
            ui.invoke_netplay_request_pause();
            did_sync_pause = true;
            continue;
        }
        if did_sync_pause && !did_resume && ui.get_netplay_phase() == "paused" {
            ui.invoke_netplay_request_resume(3);
            did_resume = true;
            continue;
        }
        if did_resume
            && !did_rematch
            && ui.get_netplay_phase() == "running"
            && ui.get_netplay_epoch() == 2
        {
            ui.invoke_netplay_request_rematch();
            did_rematch = true;
            continue;
        }
        if did_rematch
            && !did_leave
            && ui.get_netplay_phase() == "running"
            && ui.get_netplay_epoch() == 3
            && ui.get_netplay_executed_frame() >= 59
            && ui.get_netplay_verified_frame() >= 59
        {
            ui.invoke_netplay_leave_room();
            did_leave = true;
            continue;
        }
        if ui.get_netplay_in_match() {
            assert_eq!(runtime.borrow().platform, platform);
            assert_eq!(ui.get_current_game_platform().as_str(), retrobox_domain::platform::display_for(platform));
        }
        if did_leave && !ui.get_netplay_in_match() && !ui.get_netplay_active() {
            *ff.borrow_mut() = true;
        }
    }

    let _ = (ui_weak, stage_cell);
    // 让后台 io 线程完成核心与临时沙盒清理
    for _ in 0..30 {
        step_event_loop(10);
    }
    if let Some(g) = guest_cell.borrow_mut().take() {
        g.shutdown("lan-d ui test complete");
    }

    assert_eq!(snapshot_tree_files(&sram_dir), sram_before);
    assert_eq!(snapshot_tree_files(&sync_root), sync_before);
    assert_no_temp_isolation_dirs_with_prefix(&guest_prefix);
    assert_no_temp_isolation_dirs_with_prefix(&format!("lan-host-{}", std::process::id()));
    });
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/"]
fn fceumm_lan_d_slint_guest_ui_path_b_manual_sas_approval_start_and_leave_loop() {
    exercise_guest_lobby("nes", HomebrewSample::BatterySram2p.build_ines_rom());
}

fn exercise_guest_lobby(ext: &'static str, rom_bytes: Vec<u8>) {
    exercise_guest_file(format!("test.{ext}"), rom_bytes);
}

fn exercise_guest_file(name: String, rom_bytes: Vec<u8>) {
    exercise_guest_route(name, rom_bytes, None);
}

fn exercise_guest_route(name: String, rom_bytes: Vec<u8>, route: Option<retrobox_domain::netplay::ArcadeRoute>) {
    exercise_guest_exit(name, rom_bytes, route, false);
}

#[test]
#[ignore = "needs fceumm_libretro in platforms/"]
fn fceumm_guest_detaches_after_host_disconnect_before_leaving_room() {
    exercise_guest_exit("test.nes".into(), HomebrewSample::BatterySram2p.build_ines_rom(), None, true);
}

fn exercise_guest_exit(
    name: String, rom_bytes: Vec<u8>,
    route: Option<retrobox_domain::netplay::ArcadeRoute>, disconnect: bool,
) {
    run_on_slint_thread(move || {
    let dir = TempDirGuard::new("land-guest-ui");
    let rom_path = dir.path().join(name);
    std::fs::write(&rom_path, &rom_bytes).unwrap();
    let rom_hex = hex32(&sha256_bytes(&rom_bytes));
    lan_multicore::stage_test_bios(&rom_path);
    let platform = retrobox_domain::netplay::lan_game_profile(&rom_path).unwrap().platform;
    let sram_dir = dir.path().join("sram");
    std::fs::create_dir_all(&sram_dir).unwrap();
    let sync_root = dir.path().join("sync");
    std::fs::create_dir_all(&sync_root).unwrap();

    let mut lib = GameLibrary::open(dir.path().join("library.tsv")).unwrap();
    let other = dir.path().join("aaa_other_game.nes");
    std::fs::write(&other, HomebrewSample::JoypadEcho.build_ines_rom()).unwrap();
    lib.upsert_entry(GameLibrary::build_entry(&other).unwrap());
    let entry = GameLibrary::build_entry(&rom_path).unwrap();
    lib.upsert_entry(entry.clone());
    lib.save().unwrap();
    std::fs::write(sram_dir.join(format!("{}.srm", entry.id)), vec![0x3Cu8; 8192]).unwrap();
    let sram_before = snapshot_tree_files(&sram_dir);
    let sync_before = snapshot_tree_files(&sync_root);

    // 1) 启动真实核心房主作为远端对端（允许 Path B 手动直连 + SAS 审校）
    let profile = netplay_profile_for(platform).unwrap();
    let fp_host = if let Some(route) = route {
        retrobox_app::netplay_session::inspect_lan_game_with_route(
            Path::new(env!("CARGO_BIN_EXE_retrobox")), &rom_path, &rom_bytes, Some(route),
        ).unwrap()
    } else {
        peer_fingerprint(&rom_path, &rom_bytes)
    };
    let id = retrobox_netplay::invite::RoomIdentity::generate_ephemeral().unwrap();
    let host_prefix = format!("lan-d-pathb-host-{}", std::process::id());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_retrobox"));
    let (host, h_init) = LiveMatchRunner::start_host(
        LiveHostLaunchConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity: id.clone(),
            host_cfg: HostConfig {
                host_name: "PathBHost".into(),
                room_id: [0x55; 16],
                host_cert_fingerprint: id.cert_fingerprint,
                fingerprint: fp_host.clone(),
                delay_frames: 1,
                warmup_frames: profile.warmup_frames,
                checkpoint_interval: profile.checkpoint_interval,
                allow_manual_endpoints: true,
                digest_timeout_ms: 5_000,
                liveness_timeout_ms: 10_000,
            },
            rom_sha256_hex: rom_hex,
            record_trace: false,
        },
        retrobox_app::netplay_session::remote_worker_factory_with_handle(
            bin,
            rom_path.clone(),
            host_prefix.clone(),
            profile.warmup_frames,
            DisplayOptions::default(), None, Some(fp_host.clone()),
        ),
    )
    .unwrap();
    let host_addr = h_init.local_addr.unwrap();
    let host_fp_str = retrobox_netplay::invite::format_fingerprint(&id.cert_fingerprint);

    // 2) 初始化 Guest Slint AppWindow 与绑定
    let library = Arc::new(Mutex::new(lib));
    let engine = Arc::new(Mutex::new(Engine::new(Box::new(
        LocalFolderProvider::new(&sync_root).unwrap(),
    ))));
    let runtime = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let ui = AppWindow::new().unwrap();
    let io = ui_io::UiIo::new(&ui, runtime.clone());
    let display =
        retrobox_app::graphics::bind(&ui, &io, runtime.clone(), dir.path().join("display.json"));
    let session = ui_io::Session {
        io: io.clone(),
        library: library.clone(),
        engine,
        sram_dir: sram_dir.clone(),
    };
    let netplay = Arc::new(Mutex::new(retrobox_app::bindings::netplay::NetplayUiState::new()));
    retrobox_app::bindings::netplay::bind_netplay_actions(&ui, &runtime, &session, &io, &netplay);

    ui.invoke_open_netplay_join();

    let pump_ui_once = || {
        let overlay_open = ui.get_pause_open() || ui.get_app_exit_confirm_open();
        {
            let mut st = netplay.lock().unwrap();
            retrobox_app::bindings::netplay::drive_netplay_main_loop(
                &ui,
                &runtime,
                &mut st,
                &io,
                overlay_open,
            );
        }
        if ui.get_current_page() == "playing" && !ui.get_busy() {
            let mut rt = runtime.borrow_mut();
            rt.ensure_sim();
            if let Ok(Some(delivered)) = rt.tick_delivered() {
                match delivered {
                    retrobox_emulator::runtime::DeliveredFrame::Rgba(rgba, w, h) => {
                        rt.pending_io_surface = None;
                        rt.pending_picture = Some((rgba, w, h));
                    }
                    retrobox_emulator::runtime::DeliveredFrame::NativeIOSurface {
                        surface_id,
                        width,
                        height,
                        lease,
                    } => {
                        rt.pending_picture = None;
                        rt.pending_io_surface = Some((surface_id, width, height, lease));
                    }
                    retrobox_emulator::runtime::DeliveredFrame::NativeAhb { .. } => {}
                }
            }
        }
        display.borrow_mut().update(&ui, &mut runtime.borrow_mut());
    };

    let step_event_loop = |ms: u64| {
        let quit_timer = slint::Timer::default();
        quit_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), || {
            let _ = slint::quit_event_loop();
        });
        slint::run_event_loop().unwrap();
        quit_timer.stop();
        pump_ui_once();
    };

    let started = Instant::now();
    let mut did_join = false;
    let mut did_approve_sas = false;
    let mut did_ready = false;
    let mut did_host_start = false;
    let mut did_leave = false;
    let mut disconnected = false;
    let mut finished = false;

    while !finished {
        assert!(
            started.elapsed() < Duration::from_secs(35),
            "Guest Path B Slint UI close-loop timed out at flags: join={did_join} sas={did_approve_sas} ready={did_ready} start={did_host_start} leave={did_leave} page={} phase={} err={}",
            ui.get_current_page(),
            ui.get_netplay_phase(),
            ui.get_netplay_error_message(),
        );
        step_event_loop(10);

        if !did_join {
            assert!(!ui.get_netplay_game_supported(), "joining must not require a preselected ROM");
            ui.set_netplay_role("guest".into());
            ui.set_netplay_join_mode("manual".into());
            ui.set_netplay_nickname("MacGuestUi".into());
            ui.set_netplay_join_addr_input(host_addr.to_string().into());
            ui.set_netplay_join_fp_input(host_fp_str.clone().into());
            ui.invoke_netplay_join_room();
            did_join = true;
            continue;
        }
        if did_join && !did_approve_sas {
            let h_snap = host.snapshot();
            let g_sas = ui.get_netplay_sas_code();
            if let Some(&(conn_id, _, sas)) = h_snap.pending_manual_requests.first() {
                if !g_sas.is_empty() {
                    assert_eq!(format!("{sas:06}"), g_sas.as_str(), "Host & Guest SAS must match");
                    host.send(LiveCommand::ApproveManualConnection { conn_id })
                        .unwrap();
                    did_approve_sas = true;
                    continue;
                }
            }
        }
        if did_approve_sas && !did_ready && ui.get_netplay_phase() == "lobby" {
            assert_eq!(ui.get_netplay_game().game_id.as_str(), entry.id);
            assert!(!ui.get_netplay_needs_game());
            if !ui.get_netplay_local_ready() {
                ui.invoke_netplay_toggle_ready();
            }
            let _ = host.send(LiveCommand::SetReady(true));
            did_ready = true;
            continue;
        }
        if did_ready && !did_host_start {
            let h_snap = host.snapshot();
            let all_ready = h_snap.seats.len() == 2 && h_snap.seats.iter().all(|s| s.ready);
            if h_snap.phase == Some(SessionPhase::Lobby) && all_ready && ui.get_netplay_compat_ok() {
                host.send(LiveCommand::StartMatch).unwrap();
                did_host_start = true;
                continue;
            }
        }
        if did_host_start
            && !did_leave
            && ui.get_current_page() == "playing"
            && ui.get_netplay_in_match()
            && ui.get_netplay_verified_frame() >= 30
            && ui.get_game_frame().size().width > 0
        {
            if disconnect {
                if !disconnected {
                    host.send(LiveCommand::Shutdown("host left".into())).unwrap();
                    disconnected = true;
                }
                continue;
            }
            // Withhold video consumption beyond the six-frame queue capacity.
            // The authorized simulation thread must continue to supply PCM.
            let before = runtime.borrow().audio.submitted_frames();
            assert!(runtime.borrow().remote.as_ref().unwrap().has_lan_audio());
            let deadline = Instant::now() + Duration::from_secs(2);
            while runtime.borrow().audio.submitted_frames() < before + 8000 {
                assert!(Instant::now() < deadline, "audio blocked behind the Slint consumer");
                std::thread::sleep(Duration::from_millis(5));
            }
            ui.invoke_netplay_leave_room();
            did_leave = true;
            continue;
        }
        if disconnected && !did_leave && ui.get_netplay_phase() == "ended" {
            assert_eq!(ui.get_current_page(), "netplay");
            assert_eq!(ui.get_netplay_subview(), "room");
            assert!(!ui.get_netplay_open());
            assert!(!ui.get_netplay_in_match());
            assert!(!ui.get_netplay_error_message().is_empty());
            assert!(!runtime.borrow().is_lan_match());
            assert!(runtime.borrow().remote.is_none());
            assert!(!runtime.borrow().has_game());
            ui.invoke_netplay_leave_room();
            did_leave = true;
        }
        if ui.get_netplay_in_match() {
            assert_eq!(runtime.borrow().platform, platform);
            assert_eq!(ui.get_current_game_platform().as_str(), retrobox_domain::platform::display_for(platform));
        }
        if did_leave && !ui.get_netplay_in_match() && !ui.get_netplay_active() {
            finished = true;
        }
    }

    for _ in 0..30 {
        step_event_loop(10);
    }
    host.shutdown("lan-d guest path-b ui test complete");

    assert_eq!(snapshot_tree_files(&sram_dir), sram_before);
    assert_eq!(snapshot_tree_files(&sync_root), sync_before);
    assert_no_temp_isolation_dirs_with_prefix(&host_prefix);
    assert_no_temp_isolation_dirs_with_prefix(&format!("lan-guest-{}", std::process::id()));
    });
}

mod lan_multicore;
#[test]
#[ignore = "requires RETROBOX_LAN_NES_ROM and the pinned FCEUmm release core"]
fn lan_e5_real_game_quic_av_continuity() {
    use retrobox_app::netplay_session::{inspect_lan_game, remote_worker_factory_with_handle};
    let rom =
        PathBuf::from(std::env::var_os("RETROBOX_LAN_NES_ROM").expect("supply a local NES game"));
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_retrobox"));
    let bytes = std::fs::read(&rom).unwrap();
    let fp = inspect_lan_game(&exe, &rom, &bytes).unwrap();
    assert_eq!(fp.platform, "nes");
    assert_eq!(fp, inspect_lan_game(&exe, &rom, &bytes).unwrap());
    let rom_hex = hex32(&sha256_bytes(&bytes));
    let warmup = netplay_profile_for("nes").unwrap().warmup_frames;
    let slots = [Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None))];
    let factory = |index: usize| {
        remote_worker_factory_with_handle(
            exe.clone(),
            rom.clone(),
            format!("e5-{}-{index}", std::process::id()),
            warmup,
            DisplayOptions::default(),
            Some(slots[index].clone()),
            Some(fp.clone()),
        )
    };
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let (host, init) = LiveMatchRunner::start_host(
        LiveHostLaunchConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity: id.clone(),
            host_cfg: HostConfig {
                host_name: "host".into(),
                room_id: rand::random(),
                host_cert_fingerprint: id.cert_fingerprint,
                fingerprint: fp.clone(),
                delay_frames: 3,
                warmup_frames: warmup,
                checkpoint_interval: 60,
                allow_manual_endpoints: false,
                digest_timeout_ms: 5000,
                liveness_timeout_ms: 10000,
            },
            rom_sha256_hex: rom_hex.clone(),
            record_trace: true,
        },
        factory(0),
    )
    .unwrap();
    host.send(LiveCommand::IssueInvite {
        seat_token: rand::random(),
        ttl_secs: 120,
    })
    .unwrap();
    let snapshot = poll_live_until(&host, "invite", Duration::from_secs(5), |s| {
        s.last_invite_code.is_some()
    });
    let invitation = OfflineInvite::decode_compact(
        snapshot.last_invite_code.as_deref().unwrap(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap();
    let (guest, _) = LiveMatchRunner::start_guest(
        LiveGuestLaunchConfig {
            server_addr: init.local_addr.unwrap(),
            expected_host_cert_fp: id.cert_fingerprint,
            guest_name: "guest".into(),
            join_mode: GuestJoinMode::OfflineInvite(invitation),
            fingerprint: fp.clone(),
            rom_sha256_hex: rom_hex,
            record_trace: true,
        },
        factory(1),
    )
    .unwrap();
    poll_live_until(&guest, "compatibility", Duration::from_secs(5), |s| {
        s.compat_report.as_ref().is_some_and(|r| r.compatible)
    });
    for peer in [&host, &guest] {
        peer.send(LiveCommand::SetReady(true)).unwrap();
    }
    poll_live_until(&host, "ready", Duration::from_secs(5), |s| {
        s.seats.len() == 2 && s.seats.iter().all(|seat| seat.ready)
    });
    host.send(LiveCommand::StartMatch).unwrap();
    for peer in [&host, &guest] {
        poll_live_until(peer, "running", Duration::from_secs(10), |s| {
            s.phase == Some(SessionPhase::Running)
        });
    }
    let workers = slots.map(|s| s.lock().unwrap().take().unwrap().remote);
    let frames = std::env::var("RETROBOX_LAN_FRAMES").map_or(3600, |v| v.parse::<u64>().unwrap());
    assert!(frames >= 60 && frames.is_multiple_of(60));
    let start = Instant::now();
    let mut samples = 0;
    let mut audible = false;
    let mut changed = false;
    let mut previous = None;
    let mut gaps = Vec::new();
    let mut last = start;
    for seq in 1..=frames {
        let ports = scripted_2p_input(seq, 42);
        for peer in [&host, &guest] {
            peer.send(LiveCommand::SetLocalInputs {
                ports,
                suppressed: false,
            })
            .unwrap();
        }
        let [a, b] = workers.each_ref().map(|remote| loop {
            if let Some(frame) = remote.try_frame() {
                break frame;
            }
            assert!(last.elapsed() < Duration::from_secs(5), "stalled at {seq}");
            std::thread::sleep(Duration::from_millis(1));
        });
        gaps.push(last.elapsed().as_micros());
        last = Instant::now();
        assert_eq!((a.frame_seq, b.frame_seq), (seq, seq));
        assert_eq!((a.width, a.height), (b.width, b.height));
        assert!(!a.rgba.is_empty() && a.rgba == b.rgba, "video at {seq}");
        assert!(a.sample_rate > 0.0 && a.sample_rate == b.sample_rate);
        assert!(!a.audio.is_empty() && a.audio == b.audio, "audio at {seq}");
        samples += a.audio.len() / 2;
        audible |= a.audio.iter().any(|&v| v != 0);
        if let Some(old) = previous.replace(a.rgba) {
            changed |= old != b.rgba;
        }
    }
    assert!(
        changed && audible,
        "game must output changing video and non-silent audio"
    );
    gaps.sort_unstable();
    eprintln!(
        "frames={frames} samples={samples} elapsed={:?} pair_p99_us={} max_us={}",
        start.elapsed(),
        gaps[gaps.len() * 99 / 100],
        gaps.last().unwrap()
    );
    for peer in [&host, &guest] {
        let snap = poll_live_until(peer, "final checkpoint", Duration::from_secs(5), |s| {
            s.telemetry.last_verified_digest_frame >= frames as i64 - 1
        });
        assert_eq!(snap.telemetry.first_failed_digest_frame, None);
    }
    guest.shutdown("finished");
    host.shutdown("finished");
}
