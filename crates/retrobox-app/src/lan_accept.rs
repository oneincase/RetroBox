//! Desktop release check using the same isolated cores and QUIC runners as the lobby.
use crate::netplay_probe::{hex32, scripted_2p_input};
use crate::netplay_session::{
    inspect_lan_game, remote_worker_factory_with_handle, SpawnedWorkerHandle,
};
use retrobox_domain::netplay::{sha256_bytes, NES_FCEUMM_NETPLAY_PROFILE};
use retrobox_emulator::runtime::AudioOutput;
use retrobox_netplay::invite::{is_allowed_lan_ip, OfflineInvite, RoomIdentity};
use retrobox_netplay::live::{
    LiveCommand, LiveGuestLaunchConfig, LiveHostLaunchConfig, LiveMatchRunner, LiveStatusSnapshot,
};
use retrobox_netplay::session::{GuestJoinMode, HostConfig, SessionPhase};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufRead, Read, Write},
    net::IpAddr,
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod presentation;
use presentation::{Preview, Timing};

type Check<T> = Result<T, &'static str>;

pub fn run() -> i32 {
    if std::env::var_os("RETROBOX_LAN_RENDER").as_deref() == Some(std::ffi::OsStr::new("1")) {
        return presentation::run().unwrap_or_else(|e| {
            eprintln!("preview failed {e}");
            2
        });
    }
    collect(None)
}

fn collect(preview: Option<Preview>) -> i32 {
    let args: Vec<_> = std::env::args_os().skip(2).collect();
    let Some(report) = args.get(3) else {
        eprintln!("--lan-accept host|guest ROM FRAMES NEW_REPORT.json [HOST_BIND_IP]");
        return 2;
    };
    let Ok(mut file) = File::create_new(report) else {
        eprintln!("report file must be new");
        return 2;
    };
    let outcome = execute(&args, preview.as_ref());
    let ok = outcome.as_ref().is_ok_and(|v| v["error"].is_null());
    let value = outcome.unwrap_or_else(|reason| json!({"error":reason}));
    if serde_json::to_writer_pretty(&mut file, &value).is_err() || file.flush().is_err() {
        return 2;
    }
    if ok {
        0
    } else {
        eprintln!("acceptance failed {}", value["error"]);
        1
    }
}

fn wait(
    r: &LiveMatchRunner,
    seconds: u64,
    done: impl Fn(&LiveStatusSnapshot) -> bool,
) -> Check<LiveStatusSnapshot> {
    let start = Instant::now();
    loop {
        let s = r.snapshot();
        if done(&s) {
            return Ok(s);
        }
        check_phase(&s)?;
        if start.elapsed() >= Duration::from_secs(seconds) {
            return Err("session deadline");
        }
        thread::sleep(Duration::from_millis(3));
    }
}
fn check_phase(s: &LiveStatusSnapshot) -> Check<()> {
    match s.phase {
        Some(SessionPhase::Desynced { .. }) if s.telemetry.initial_digest_mismatch => {
            Err("initial digest mismatch")
        }
        Some(SessionPhase::Desynced { .. }) => Err("checkpoint mismatch"),
        Some(SessionPhase::Closing | SessionPhase::Ending | SessionPhase::Stalled) => {
            Err("connection ended")
        }
        _ if s.compat_report.as_ref().is_some_and(|r| !r.compatible) => {
            Err("incompatible game or core")
        }
        _ => Ok(()),
    }
}

fn execute(args: &[std::ffi::OsString], preview: Option<&Preview>) -> Check<Value> {
    let bind = match args[0].to_str() {
        Some("host") if args.len() == 5 => Some(
            args[4]
                .to_string_lossy()
                .parse::<IpAddr>()
                .ok()
                .filter(|ip| is_allowed_lan_ip(*ip))
                .ok_or("bind to a LAN IP")?,
        ),
        Some("guest") if args.len() == 4 => None,
        _ => return Err("expected host with bind IP or guest without IP"),
    };
    let goal = args[2]
        .to_string_lossy()
        .parse::<u64>()
        .ok()
        .filter(|n| (60..=5_184_000).contains(n) && n.is_multiple_of(60))
        .ok_or("frames must be a multiple of 60, up to 5184000")?;
    let rom = Path::new(&args[1]);
    if !rom
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("nes"))
    {
        return Err("NES only");
    }
    let bytes = std::fs::read(rom).map_err(|_| "game read failed")?;
    let exe = std::env::current_exe().map_err(|_| "executable unavailable")?;
    let fp = inspect_lan_game(&exe, rom, &bytes).map_err(|_| "NES core inspection failed")?;
    let core = fp.core_version.clone();
    let rom_sha256_hex = hex32(&sha256_bytes(&bytes));
    let slot = Arc::new(Mutex::new(None));
    let warmup_frames = NES_FCEUMM_NETPLAY_PROFILE.warmup_frames;
    let factory = remote_worker_factory_with_handle(
        exe,
        rom.into(),
        format!("accept-{:016x}", rand::random::<u64>()),
        warmup_frames,
        Default::default(),
        Some(slot.clone()),
        Some(fp.clone()),
    );
    // A private address on the same desktop is still a local test. Keep only
    // the result, never the guest's interface list. Unknown cannot pass desktop QA.
    let mut host_on_guest = None;
    let (runner, pair, loopback) = if let Some(ip) = bind {
        let identity = RoomIdentity::generate_ephemeral().map_err(|_| "identity unavailable")?;
        let host_cert_fingerprint = identity.cert_fingerprint;
        let (host, _) = LiveMatchRunner::start_host(
            LiveHostLaunchConfig {
                bind_addr: (ip, 0).into(),
                identity,
                host_cfg: HostConfig {
                    host_name: "accept".into(),
                    room_id: rand::random(),
                    host_cert_fingerprint,
                    fingerprint: fp,
                    delay_frames: 3,
                    warmup_frames,
                    checkpoint_interval: 60,
                    allow_manual_endpoints: false,
                    digest_timeout_ms: 5000,
                    liveness_timeout_ms: 10000,
                },
                rom_sha256_hex,
                record_trace: false,
            },
            factory,
        )
        .map_err(|_| "host bind failed")?;
        host.send(LiveCommand::IssueInvite {
            seat_token: rand::random(),
            ttl_secs: 120,
        })?;
        let invite = wait(&host, 5, |s| s.last_invite_code.is_some())?
            .last_invite_code
            .ok_or("invite missing")?;
        // stdout is a one-use handoff channel, never part of the report.
        writeln!(io::stdout().lock(), "{invite}").map_err(|_| "invite handoff failed")?;
        wait(&host, 120, |s| s.seats.len() == 2)?;
        (host, host_cert_fingerprint, ip.is_loopback())
    } else {
        let mut line = String::new();
        io::stdin()
            .lock()
            .take(1024)
            .read_line(&mut line)
            .map_err(|_| "invite read failed")?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "invalid clock")?
            .as_secs();
        let invite = OfflineInvite::decode_compact(line.trim(), now)
            .map_err(|_| "invalid or expired invite")?;
        let loopback = invite.endpoint.ip().is_loopback();
        host_on_guest = if_addrs::get_if_addrs().ok().map(|interfaces| {
            interfaces
                .iter()
                .any(|adapter| adapter.ip() == invite.endpoint.ip())
        });
        let expected_host_cert_fp = invite.host_cert_fingerprint;
        let (guest, _) = LiveMatchRunner::start_guest(
            LiveGuestLaunchConfig {
                server_addr: invite.endpoint,
                expected_host_cert_fp,
                guest_name: "peer".into(),
                join_mode: GuestJoinMode::OfflineInvite(invite),
                fingerprint: fp,
                rom_sha256_hex,
                record_trace: false,
            },
            factory,
        )
        .map_err(|_| "guest connect failed")?;
        wait(&guest, 15, |s| {
            s.compat_report.as_ref().is_some_and(|c| c.compatible)
        })?;
        (guest, expected_host_cert_fp, loopback)
    };
    let audio = AudioOutput::new();
    audio.set_muted(true);
    audio.set_netplay(true);
    audio.enable_playout_probe();
    runner.send(LiveCommand::SetReady(true))?;
    if bind.is_some() {
        wait(&runner, 15, |s| {
            s.seats.len() == 2 && s.seats.iter().all(|seat| seat.ready)
        })?;
        runner.send(LiveCommand::StartMatch)?;
    }
    wait(&runner, 70, |s| s.phase == Some(SessionPhase::Running))?;
    let handle = slot.lock().unwrap().take().ok_or("worker unavailable")?;
    handle.remote.attach_lan_audio(&audio, goal);
    let mut report = measure(&runner, &handle, &audio, goal, preview);
    report["role"] = json!(if bind.is_some() { "host" } else { "guest" });
    report["pair"] = json!(hex32(&sha256_bytes(&pair)));
    report["core"] = json!(core);
    report["loopback"] = json!(loopback);
    report["host_on_guest"] = json!(host_on_guest);
    report["debug_assertions"] = json!(cfg!(debug_assertions));
    report["os"] = json!(std::env::consts::OS);
    report["version"] = json!(env!("CARGO_PKG_VERSION"));
    audio.flush();
    // Permit the last DigestAck to reach the other process before closing.
    thread::sleep(Duration::from_millis(500));
    runner.shutdown("acceptance complete");
    Ok(report)
}

// Exact maximum and bounded 1 ms buckets. The overflow bucket reports the maximum.
struct Gaps {
    bins: [u64; 251],
    n: u64,
    max: u64,
}
impl Gaps {
    fn new() -> Self {
        Self {
            bins: [0; 251],
            n: 0,
            max: 0,
        }
    }
    fn record(&mut self, us: u64) {
        self.bins[us.div_ceil(1000).min(250) as usize] += 1;
        self.n += 1;
        self.max = self.max.max(us);
    }
    fn summary(&self) -> [u64; 4] {
        [
            self.percentile(50),
            self.percentile(95),
            self.percentile(99),
            self.max,
        ]
    }
    fn percentile(&self, p: u64) -> u64 {
        let mut left = (self.n * p).div_ceil(100);
        for (i, &n) in self.bins.iter().take(250).enumerate() {
            if left <= n {
                return (i as u64 * 1000).min(self.max);
            }
            left -= n;
        }
        self.max
    }
}

fn peak_rss_bytes() -> Option<u64> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let mut usage = std::mem::MaybeUninit::uninit();
        // SAFETY: the OS initializes rusage on success only.
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } == 0 {
            let scale = if cfg!(target_os = "linux") { 1024 } else { 1 };
            return Some(unsafe { usage.assume_init() }.ru_maxrss as u64 * scale);
        }
    }
    None
}

fn measure(
    r: &LiveMatchRunner,
    worker: &SpawnedWorkerHandle,
    audio: &AudioOutput,
    goal: u64,
    preview: Option<&Preview>,
) -> Value {
    let mut timing = Timing::new();
    let remote = &worker.remote;
    let start = Instant::now();
    let initial_callbacks = audio.callback_frames();
    let mut last = None;
    let mut gaps = Gaps::new();
    let mut audio_queue = Gaps::new();
    let mut video_queue = Gaps::new();
    let mut audio_window = Gaps::new();
    let mut video_window = Gaps::new();
    let mut frames = 0;
    let mut seq = 0;
    let mut digest = Sha256::new();
    let mut pcm = Vec::with_capacity(4096);
    let mut high = [0; 3];
    let mut buffered_peak = 0;
    let mut next_sample = start;
    let mut minutes = Vec::new();
    let mut window = Gaps::new();
    let mut received = 0u64;
    let mut signal = false;
    let mut first_pixel = None;
    let mut moving = false;
    let result = (|| -> Check<()> {
        while seq < goal {
            if Instant::now() >= next_sample {
                let s = r.snapshot();
                check_phase(&s)?;
                for (m, v) in high.iter_mut().zip([
                    s.retained_commits,
                    s.retained_gate_commits,
                    s.retained_samples,
                ]) {
                    *m = (*m).max(v);
                }
                next_sample = Instant::now() + Duration::from_millis(100);
            }
            let Some(f) = remote.try_frame() else {
                if last.unwrap_or(start).elapsed() > Duration::from_secs(15) {
                    return Err("worker timeout");
                }
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            let now = Instant::now();
            if let Some(t) = last.replace(now) {
                let us = now.duration_since(t).as_micros() as u64;
                gaps.record(us);
                window.record(us);
            }
            if f.frame_seq <= seq {
                return Err("out of order frame");
            }
            if f.frame_seq > goal {
                return Err("last frame missing");
            }
            seq = f.frame_seq;
            frames += 1;
            if f.rgba.is_empty()
                || f.audio.is_empty()
                || !f.sample_rate.is_finite()
                || f.sample_rate <= 0.0
            {
                return Err("missing media");
            }
            timing.enqueue(seq, f.queued_at);
            if let Some(ui) = preview {
                ui.show(seq, &f.rgba, f.width, f.height)?;
            }
            timing.drain(audio, preview, false, goal);
            let buffered = audio.buffered_frames();
            buffered_peak = buffered_peak.max(buffered);
            let audio_us = (buffered as f64 * 1_000_000.0 / f.sample_rate).round() as u64;
            let video_us = now.saturating_duration_since(f.queued_at).as_micros() as u64;
            audio_queue.record(audio_us);
            video_queue.record(video_us);
            audio_window.record(audio_us);
            video_window.record(video_us);
            received += (f.audio.len() / 2) as u64;
            signal |= f.audio.iter().any(|&v| v != 0);
            moving |= first_pixel.get_or_insert_with(|| f.rgba.clone()) != &f.rgba;
            digest.update(seq.to_le_bytes());
            digest.update(f.width.to_le_bytes());
            digest.update(f.height.to_le_bytes());
            digest.update(&*f.rgba);
            digest.update(f.sample_rate.to_le_bytes());
            digest.update((f.audio.len() as u64).to_le_bytes());
            pcm.clear();
            pcm.extend(f.audio.into_iter().flat_map(i16::to_le_bytes));
            digest.update(&pcm);
            r.send(LiveCommand::SetLocalInputs {
                ports: scripted_2p_input(seq, 42),
                suppressed: false,
            })?;
            if seq / 3600 > minutes.len() as u64 || seq == goal {
                let telemetry = r.snapshot().telemetry;
                minutes.push(json!({
                    "seq": seq, "elapsed_ms": start.elapsed().as_millis(), "frames": frames,
                    "p99_us": window.percentile(99), "max_us": window.max,
                    "underruns": audio.underruns(), "overruns": audio.overruns(),
                    "starvation_events": audio.starvation_events(),
                    "audio_queue_us": audio_window.summary(), "video_queue_us": video_window.summary(),
                    "audio_received": received,
                    "audio_submitted": audio.submitted_frames(),
                    "callback_frames": audio.callback_frames() - initial_callbacks,
                    "verified": telemetry.last_verified_digest_frame,
                    "gate_wait_us": telemetry.gate_wait.total_us,
                    "peak_rss_bytes": peak_rss_bytes(), "cache_peaks": high
                }));
                window = Gaps::new();
                audio_window = Gaps::new();
                video_window = Gaps::new();
            }
        }
        Ok(())
    })();
    let elapsed = start.elapsed();
    let callbacks = audio.callback_frames() - initial_callbacks;
    let events = audio.starvation_events();
    let underruns = audio.underruns();
    let overruns = audio.overruns();
    let result = result.and_then(|_| {
        wait(r, 6, |s| {
            s.telemetry.last_verified_digest_frame >= goal as i64 - 1
        })
        .map(|_| ())
    });
    timing.drain(audio, preview, result.is_ok(), goal);
    let s = r.snapshot();
    let gate = s.telemetry.gate_wait;
    json!({
        "presentation": timing.report(preview.is_some()),
        "schema": 4, "goal": goal, "error": result.err(), "frames": frames,
        "seq": seq, "dropped": seq - frames, "duration_ms": elapsed.as_millis(),
        "av": hex32(&digest.finalize().into()), "moving": moving, "signal": signal,
        "audio_received": received, "nonzero_output_frames": audio.audible_frames(),
        "callback_frames": callbacks, "audio_submitted": audio.submitted_frames(),
        "underruns": underruns, "overruns": overruns, "starvation_events": events,
        "buffer_peak": buffered_peak, "verified": s.telemetry.last_verified_digest_frame,
        "failed": s.telemetry.first_failed_digest_frame, "waits": s.telemetry.wait_commit_count,
        "max_stall_ms": s.telemetry.max_stall_ms, "cache_peaks": high,
        "gate_wait": {"count": gate.count, "total_us": gate.total_us, "max_us": gate.max_us,
                      "p95_us": gate.percentile_us(95), "p99_us": gate.percentile_us(99)},
        "frame_gap_us": gaps.summary(),
        "audio_queue_us": audio_queue.summary(), "video_queue_us": video_queue.summary(),
        "windows": minutes
    })
}

#[test]
fn gaps_round_up_and_preserve_overflow() {
    let mut gaps = Gaps::new();
    assert_eq!(gaps.percentile(99), 0);
    for _ in 0..99 {
        gaps.record(16_001);
    }
    gaps.record(900_001);
    assert_eq!(gaps.percentile(99), 17_000);
    assert_eq!(gaps.percentile(100), 900_001);
}
