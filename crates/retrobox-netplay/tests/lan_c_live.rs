use retrobox_domain::netplay::{
    sha256_bytes, ExecutedDigestSnapshot, FrameExecutedReport, FrameGate, FrameGateDecision,
    NetplayPortInput, NETPLAY_PORTS,
};
use retrobox_netplay::compat::{FieldPresenceDigest, SessionFingerprint};
use retrobox_netplay::diagnostics::DelayProbeConfig;
use retrobox_netplay::invite::{OfflineInvite, RoomIdentity};
use retrobox_netplay::live::{
    LiveCommand, LiveGuestLaunchConfig, LiveHostLaunchConfig, LiveMatchRunner, LiveStatusSnapshot,
    NetplayWorkerControl, WorkerFactory,
};
use retrobox_netplay::protocol::{PauseReason, SeatOwner};
use retrobox_netplay::session::{GuestJoinMode, HostConfig, NetplayFrameGate, SessionPhase};
use retrobox_netplay::timeline::OfflineTraceLog;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn rom_sha_hex(rom: &[u8]) -> String {
    let h = sha256_bytes(rom);
    let mut s = String::with_capacity(64);
    for b in h {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn sample_fp(rom: &[u8]) -> SessionFingerprint {
    SessionFingerprint::new_nes_fceumm(
        rom,
        "fceumm-test-1",
        "NTSC",
        60_098,
        FieldPresenceDigest::Missing,
    )
}

fn sample_host_cfg(id: &RoomIdentity, rom: &[u8], room_id: [u8; 16]) -> HostConfig {
    HostConfig {
        host_name: "Host".into(),
        room_id,
        host_cert_fingerprint: id.cert_fingerprint,
        fingerprint: sample_fp(rom),
        delay_frames: 2,
        warmup_frames: 2,
        checkpoint_interval: 60,
        allow_manual_endpoints: true,
        digest_timeout_ms: 5_000,
        liveness_timeout_ms: 10_000,
    }
}

type CommittedFrame = (u64, u64, [NetplayPortInput; NETPLAY_PORTS]);

#[derive(Clone, Default)]
struct MockWorkerFaults {
    fast: bool,
    block_warmup: bool,
    warmup_failed: bool,
    initial_mismatch: bool,
    warming: Arc<AtomicBool>,
    lost: Arc<AtomicBool>,
    starts: Arc<AtomicU64>,
    shutdowns: Arc<AtomicU64>,
    corrupt_frame: Arc<AtomicU64>,
    stall_once_at_frame: Arc<AtomicU64>,
    stall_duration_ms: Arc<AtomicU64>,
    cleared_count: Arc<AtomicU64>,
    committed_log: Arc<Mutex<Vec<CommittedFrame>>>,
}

struct MockWorker {
    gate: NetplayFrameGate,
    state_hash: Arc<Mutex<[u8; 32]>>,
    started: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    faults: MockWorkerFaults,
    thread: Option<JoinHandle<()>>,
}

impl MockWorker {
    fn step_hash(prev: [u8; 32], frame: u64, epoch: u64, ports: &[NetplayPortInput; NETPLAY_PORTS]) -> [u8; 32] {
        let mut buf = Vec::with_capacity(32 + 16 + NETPLAY_PORTS * 16);
        buf.extend_from_slice(&prev);
        buf.extend_from_slice(&frame.to_le_bytes());
        buf.extend_from_slice(&epoch.to_le_bytes());
        for p in ports {
            buf.extend_from_slice(&p.buttons.to_le_bytes());
            buf.extend_from_slice(&p.lx.to_le_bytes());
            buf.extend_from_slice(&p.ly.to_le_bytes());
            buf.extend_from_slice(&p.rx.to_le_bytes());
            buf.extend_from_slice(&p.ry.to_le_bytes());
        }
        sha256_bytes(&buf)
    }

    fn spawn(gate: NetplayFrameGate, rom_hash: [u8; 32], faults: MockWorkerFaults) -> Self {
        let state_hash = Arc::new(Mutex::new(rom_hash));
        let started = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(1));

        let mut g = gate.clone();
        let sh = Arc::clone(&state_hash);
        let st = Arc::clone(&started);
        let pa = Arc::clone(&paused);
        let sp = Arc::clone(&stop);
        let ep_ref = Arc::clone(&epoch);
        let flt = faults.clone();
        let handle = thread::Builder::new()
            .name("mock-netplay-worker".into())
            .spawn(move || {
                let mut stalled_once = false;
                while !sp.load(Ordering::Acquire) {
                    if !st.load(Ordering::Acquire) || pa.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    match g.poll_decision() {
                        FrameGateDecision::Ready {
                            frame,
                            input_epoch,
                            ports,
                            ..
                        } => {
                            let expected_ep = ep_ref.load(Ordering::Acquire);
                            assert_eq!(
                                input_epoch, expected_ep,
                                "MockWorker received frame {frame} with epoch {input_epoch}, expected {expected_ep}"
                            );
                            if !stalled_once
                                && flt.stall_once_at_frame.load(Ordering::Acquire) == frame
                                && flt.stall_duration_ms.load(Ordering::Acquire) > 0
                            {
                                stalled_once = true;
                                thread::sleep(Duration::from_millis(
                                    flt.stall_duration_ms.load(Ordering::Acquire),
                                ));
                            }
                            if !flt.fast {
                                flt.committed_log.lock().unwrap().push((frame, input_epoch, ports));
                            }
                            let mut cur = sh.lock().unwrap();
                            *cur = Self::step_hash(*cur, frame, input_epoch, &ports);
                            let digest = if g.wants_checkpoint_digest(frame, input_epoch) {
                                let mut s_sha = *cur;
                                if flt.corrupt_frame.load(Ordering::Acquire) == frame {
                                    s_sha[0] ^= 0xFF;
                                }
                                Some(ExecutedDigestSnapshot {
                                    state_bytes: 2048,
                                    state_sha256: s_sha,
                                    has_sram: true,
                                    sram_bytes: 8192,
                                    sram_sha256: sha256_bytes(&s_sha),
                                    exec_count: frame + 1,
                                })
                            } else {
                                None
                            };
                            drop(cur);
                            g.on_frame_executed(FrameExecutedReport {
                                frame,
                                input_epoch,
                                digest,
                            });
                            if !flt.fast {
                                thread::sleep(Duration::from_millis(2));
                            }
                        }
                        FrameGateDecision::Waiting => thread::sleep(Duration::from_millis(1)),
                        FrameGateDecision::Paused | FrameGateDecision::End => {
                            thread::sleep(Duration::from_millis(4));
                        }
                    }
                }
            })
            .unwrap();

        Self {
            gate,
            state_hash,
            started,
            paused,
            stop,
            epoch,
            faults,
            thread: Some(handle),
        }
    }
}

impl NetplayWorkerControl for MockWorker {
    fn warmup_and_initial_digest(
        &mut self,
        warmup_frames: u32,
    ) -> Result<ExecutedDigestSnapshot, String> {
        self.faults.warming.store(true, Ordering::Release);
        if self.faults.warmup_failed {
            return Err("local warmup diagnostic".into());
        }
        if self.faults.block_warmup {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !self.gate.is_ended() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(2));
            }
        }
        let neutral = [NetplayPortInput::default(); NETPLAY_PORTS];
        let mut cur = *self.state_hash.lock().unwrap();
        for f in 0..u64::from(warmup_frames) {
            cur = Self::step_hash(cur, 10_000 + f, 0, &neutral);
        }
        if self.faults.initial_mismatch {
            cur[0] ^= 1;
        }
        *self.state_hash.lock().unwrap() = cur;
        Ok(ExecutedDigestSnapshot {
            state_bytes: 2048,
            state_sha256: cur,
            has_sram: true,
            sram_bytes: 8192,
            sram_sha256: sha256_bytes(&cur),
            exec_count: 0,
        })
    }

    fn core_lost(&self) -> bool {
        self.faults.lost.load(Ordering::Acquire)
    }

    fn start_gated(&mut self) {
        self.faults.starts.fetch_add(1, Ordering::AcqRel);
        self.paused.store(false, Ordering::Release);
        self.started.store(true, Ordering::Release);
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }

    fn set_epoch(&mut self, new_epoch: u64) {
        self.epoch.store(new_epoch, Ordering::Release);
    }

    fn clear_ports(&mut self) {
        self.faults.cleared_count.fetch_add(1, Ordering::AcqRel);
    }

    fn end_and_shutdown(&mut self) {
        self.gate.end();
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
            self.faults.shutdowns.fetch_add(1, Ordering::AcqRel);
        }
    }
}

impl Drop for MockWorker {
    fn drop(&mut self) {
        self.end_and_shutdown();
    }
}

fn mock_factory(rom_hash: [u8; 32], faults: MockWorkerFaults) -> WorkerFactory {
    Box::new(move |gate| Ok(Box::new(MockWorker::spawn(gate, rom_hash, faults.clone()))))
}

fn unix_now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn poll_until<F>(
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
            "timed out waiting for `{label}`; last snapshot: phase={:?} epoch={} err={:?} digest={} exec={}",
            snap.phase,
            snap.epoch,
            snap.last_error,
            snap.telemetry.last_verified_digest_frame,
            snap.telemetry.local_executed_frame,
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn live_runner_end_to_end_probe_checkpoints_overlay_pause_resume_and_rematch() {
    exercise_resume(false);
}

#[test]
fn both_traces_match_executed_inputs_across_delay_change() {
    exercise_resume(true);
}

fn exercise_resume(inject_after_resume: bool) {
    let rom = b"NES\x1a\x01\x01\x00\x00lan-c-live";
    let rom_hash = sha256_bytes(rom);
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let room_id = [0x91; 16];

    let host_faults = MockWorkerFaults {
        corrupt_frame: Arc::new(AtomicU64::new(u64::MAX)),
        stall_once_at_frame: Arc::new(AtomicU64::new(u64::MAX)),
        ..Default::default()
    };
    let guest_faults = MockWorkerFaults {
        corrupt_frame: Arc::new(AtomicU64::new(u64::MAX)),
        stall_once_at_frame: Arc::new(AtomicU64::new(u64::MAX)),
        ..Default::default()
    };

    let (host, h_init) = LiveMatchRunner::start_host(
        LiveHostLaunchConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity: id.clone(),
            host_cfg: sample_host_cfg(&id, rom, room_id),
            rom_sha256_hex: rom_hex.clone(),
            record_trace: inject_after_resume,
        },
        mock_factory(rom_hash, host_faults.clone()),
    )
    .unwrap();
    let host_addr = h_init.local_addr.unwrap();

    let seat_token = [0x44; 16];
    host.send(LiveCommand::IssueInvite {
        seat_token,
        ttl_secs: 60,
    })
    .unwrap();
    let h_inv = poll_until(&host, "invite issued", Duration::from_secs(2), |s| {
        s.last_invite_code.is_some()
    });
    let invite =
        OfflineInvite::decode_compact(h_inv.last_invite_code.as_deref().unwrap(), unix_now_s())
            .unwrap();

    let (guest, _g_init) = LiveMatchRunner::start_guest(
        LiveGuestLaunchConfig {
            server_addr: host_addr,
            expected_host_cert_fp: id.cert_fingerprint,
            guest_name: "PlayerTwo".into(),
            join_mode: GuestJoinMode::OfflineInvite(invite),
            fingerprint: sample_fp(rom),
            rom_sha256_hex: rom_hex,
            record_trace: inject_after_resume,
        },
        mock_factory(rom_hash, guest_faults.clone()),
    )
    .unwrap();

    // 1) 等入座并完成预检
    let admitted = poll_until(&host, "guest admitted in seats", Duration::from_secs(5), |s| {
        s.seat_owners[1] != SeatOwner::Empty
    });
    assert!(admitted.last_invite_code.is_none() && admitted.last_invite_expires_unix_s.is_none());
    poll_until(&guest, "guest compat ok", Duration::from_secs(5), |s| {
        s.compat_report.as_ref().is_some_and(|r| r.compatible)
    });

    // 2) 开局前延迟探测（2 warmup + 10 formal）
    let probe_cfg = DelayProbeConfig {
        warmup_samples: 2,
        formal_samples: 10,
        ..DelayProbeConfig::default()
    };
    host.send(LiveCommand::RunDelayProbe(probe_cfg)).unwrap();
    let h_probe = poll_until(&host, "host probe finished", Duration::from_secs(5), |s| {
        s.probe_summary.is_some()
    });
    assert_eq!(h_probe.probe_summary.unwrap().samples_collected, 10);

    // 3) 双方准备并开局
    host.send(LiveCommand::SetReady(true)).unwrap();
    guest.send(LiveCommand::SetReady(true)).unwrap();
    poll_until(&host, "both ready", Duration::from_secs(3), |s| {
        s.seats.len() >= 2 && s.seats.iter().all(|seat| seat.ready)
    });
    host.send(LiveCommand::StartMatch).unwrap();

    poll_until(&host, "host running", Duration::from_secs(5), |s| {
        s.phase == Some(SessionPhase::Running)
    });
    poll_until(&guest, "guest running", Duration::from_secs(5), |s| {
        s.phase == Some(SessionPhase::Running)
    });

    // 4) 主机侧触发局内输入，客机开浮层（suppressed=true 必须只发中立键且不让客机停机）
    let mut active_ports = [NetplayPortInput::default(); NETPLAY_PORTS];
    active_ports[0].buttons = 0b0000_0001;
    let mut overlay_ports = [NetplayPortInput::default(); NETPLAY_PORTS];
    overlay_ports[0].buttons = 0b1111_1111;
    host.send(LiveCommand::SetLocalInputs {
        ports: active_ports,
        suppressed: false,
    })
    .unwrap();
    guest
        .send(LiveCommand::SetLocalInputs {
            ports: overlay_ports,
            suppressed: true,
        })
        .unwrap();
    guest
        .send(LiveCommand::UpdateAudioStats { underruns: 2 })
        .unwrap();

    let h_chk = poll_until(
        &host,
        "host verified 3 checkpoints (59, 119, 179)",
        Duration::from_secs(8),
        |s| s.telemetry.last_verified_digest_frame >= 179,
    );
    assert_eq!(h_chk.telemetry.first_failed_digest_frame, None);
    assert_eq!(h_chk.epoch, 1);
    let g_chk = poll_until(
        &guest,
        "guest verified 3 checkpoints",
        Duration::from_secs(5),
        |s| s.telemetry.last_verified_digest_frame >= 179,
    );
    assert_eq!(g_chk.telemetry.audio_underruns, 2);
    // 验证客机开浮层期间 P2 端口未被写入非零按钮
    {
        let log = guest_faults.committed_log.lock().unwrap();
        assert!(log.len() >= 180);
        assert!(
            log.iter()
                .filter(|(f, ep, _)| *ep == 1 && *f >= 15 && *f <= 179)
                .all(|(_, _, ports)| ports[1].buttons == 0),
            "guest suppressed overlay input leaked non-zero buttons into committed stream"
        );
    }

    // 5) 联机同步暂停 -> 验证清口 -> 新 delay_frames=3 恢复到 epoch=2
    host.send(LiveCommand::RequestPause(PauseReason::UserMenu))
        .unwrap();
    let h_paused = poll_until(&host, "host paused", Duration::from_secs(5), |s| {
        matches!(s.phase, Some(SessionPhase::Paused { .. }))
    });
    let g_paused = poll_until(&guest, "guest paused", Duration::from_secs(5), |s| {
        matches!(s.phase, Some(SessionPhase::Paused { .. }))
    });
    assert_eq!(h_paused.phase, g_paused.phase);
    let clear_deadline = Instant::now() + Duration::from_secs(2);
    while host_faults.cleared_count.load(Ordering::Acquire) < 1
        || guest_faults.cleared_count.load(Ordering::Acquire) < 1
    {
        assert!(
            Instant::now() < clear_deadline,
            "timed out waiting for PauseSettled port clearing on host/guest: h={} g={}",
            host_faults.cleared_count.load(Ordering::Acquire),
            guest_faults.cleared_count.load(Ordering::Acquire)
        );
        thread::sleep(Duration::from_millis(5));
    }

    let pause_barrier = match h_paused.phase.unwrap() {
        SessionPhase::Paused { barrier_frame } => barrier_frame,
        other => unreachable!("{other:?}"),
    };
    let next_chk = (((pause_barrier.max(0) as u64) + 65) / 60 + 1) * 60 - 1;
    if inject_after_resume {
        guest_faults.corrupt_frame.store(next_chk, Ordering::Release);
    }
    host.send(LiveCommand::RequestResume { new_delay: 3 })
        .unwrap();
    poll_until(&host, "host resumed epoch 2", Duration::from_secs(5), |s| {
        s.phase == Some(SessionPhase::Running) && s.epoch == 2 && s.delay_frames == 3
    });
    poll_until(&guest, "guest resumed epoch 2", Duration::from_secs(5), |s| {
        s.phase == Some(SessionPhase::Running) && s.epoch == 2 && s.delay_frames == 3
    });

    if inject_after_resume {
        for runner in [&host, &guest] {
            let snap = poll_until(runner, "desync after resume", Duration::from_secs(5), |s| {
                matches!(s.phase, Some(SessionPhase::Desynced { .. })) && s.exported_trace_bytes.is_some()
            });
            let bytes = snap.exported_trace_bytes.unwrap();
            let decoded = OfflineTraceLog::decode(&bytes).unwrap();
            let log = host_faults.committed_log.lock().unwrap();
            assert_eq!(decoded.frames.len() as u64, next_chk + 1);
            for (idx, ports) in decoded.frames.iter().enumerate() {
                assert_eq!(log[idx].0, idx as u64);
                assert_eq!(&log[idx].2, ports);
            }
        }
        guest.shutdown("trace verified");
        host.shutdown("trace verified");
        return;
    }
    // 等恢复后跨过下一个 60 帧检查点
    poll_until(
        &host,
        "post-resume checkpoint verified",
        Duration::from_secs(8),
        |s| s.telemetry.last_verified_digest_frame >= next_chk as i64,
    );

    // 6) 再来一局（Rematch -> epoch 3，遥测需归零并真实执行/验证 >= 59）
    let h_faults_rematch = host_faults.clone();
    host.send(LiveCommand::RequestRematch).unwrap();
    let h_rematch_start = poll_until(&host, "rematch epoch 3 running", Duration::from_secs(5), |s| {
        s.phase == Some(SessionPhase::Running) && s.epoch == 3
    });
    assert!(
        h_rematch_start.telemetry.last_verified_digest_frame < 59
            || h_rematch_start.telemetry.local_executed_frame >= 59,
        "stale verified digest leaked across rematch without new-epoch execution: {:?}",
        h_rematch_start.telemetry
    );
    let g_rematch_start = poll_until(
        &guest,
        "guest rematch epoch 3 running",
        Duration::from_secs(5),
        |s| s.phase == Some(SessionPhase::Running) && s.epoch == 3,
    );
    assert_eq!(g_rematch_start.telemetry.audio_underruns, 0);
    let rematch_chk = poll_until(
        &host,
        "rematch checkpoints 59 and 119 verified",
        Duration::from_secs(8),
        |s| {
            s.epoch == 3
                && s.telemetry.local_executed_frame >= 119
                && s.telemetry.last_verified_digest_frame >= 119
        },
    );
    assert_eq!(rematch_chk.telemetry.first_failed_digest_frame, None);
    assert!(
        h_faults_rematch
            .committed_log
            .lock()
            .unwrap()
            .iter()
            .any(|(f, ep, _)| *ep == 3 && *f == 59),
        "MockWorker did not execute frame 59 in rematch epoch 3"
    );

    guest.shutdown("test complete");
    host.shutdown("test complete");
}

#[test]
fn live_runner_stall_indicators_desync_freeze_and_trace_export() {
    exercise_trace_and_rematch(119);
}

#[test]
#[ignore = "100k frame loopback QUIC soak with two mock workers"]
fn live_100k_trace_and_rematch() {
    exercise_trace_and_rematch(100_019);
}

fn exercise_trace_and_rematch(checkpoint: u64) {
    let fast = checkpoint > 1000;
    let rom = b"NES\x1a\x01\x01\x00\x00lan-c-desync";
    let rom_hash = sha256_bytes(rom);
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();

    let host_faults = MockWorkerFaults {
        fast,
        corrupt_frame: Arc::new(AtomicU64::new(u64::MAX)),
        stall_once_at_frame: Arc::new(AtomicU64::new(u64::MAX)),
        ..Default::default()
    };
    let guest_faults = MockWorkerFaults {
        fast,
        corrupt_frame: Arc::new(AtomicU64::new(checkpoint)),
        stall_once_at_frame: Arc::new(AtomicU64::new(20)),
        stall_duration_ms: Arc::new(AtomicU64::new(260)),
        ..Default::default()
    };

    let mut cfg = sample_host_cfg(&id, rom, [0x77; 16]);
    cfg.delay_frames = 1;
    let (host, h_init) = LiveMatchRunner::start_host(
        LiveHostLaunchConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity: id.clone(),
            host_cfg: cfg,
            rom_sha256_hex: rom_hex.clone(),
            record_trace: true,
        },
        mock_factory(rom_hash, host_faults),
    )
    .unwrap();
    let seat_token = [0x88; 16];
    host.send(LiveCommand::IssueInvite {
        seat_token,
        ttl_secs: 60,
    })
    .unwrap();
    let h_inv = poll_until(&host, "invite issued", Duration::from_secs(2), |s| {
        s.last_invite_code.is_some()
    });
    let invite =
        OfflineInvite::decode_compact(h_inv.last_invite_code.as_deref().unwrap(), unix_now_s()).unwrap();

    let (guest, _) = LiveMatchRunner::start_guest(
        LiveGuestLaunchConfig {
            server_addr: h_init.local_addr.unwrap(),
            expected_host_cert_fp: id.cert_fingerprint,
            guest_name: "DesyncGuest".into(),
            join_mode: GuestJoinMode::OfflineInvite(invite),
            fingerprint: sample_fp(rom),
            rom_sha256_hex: rom_hex,
            record_trace: true,
        },
        mock_factory(rom_hash, guest_faults.clone()),
    )
    .unwrap();

    poll_until(&host, "admitted", Duration::from_secs(5), |s| {
        s.seat_owners[1] != SeatOwner::Empty
    });
    host.send(LiveCommand::SetReady(true)).unwrap();
    guest.send(LiveCommand::SetReady(true)).unwrap();
    poll_until(&host, "ready", Duration::from_secs(3), |s| {
        s.seats.len() >= 2 && s.seats.iter().all(|seat| seat.ready)
    });
    host.send(LiveCommand::StartMatch).unwrap();

    // 在第 20 帧客机卡顿 260ms，必然触发 `>150ms` waiting_notice 而不停机断连，随后在 119 帧失步
    poll_until(
        &guest,
        "waiting notice raised during stall",
        Duration::from_secs(5),
        |s| s.waiting_notice,
    );

    let mut peaks = [[0usize; 3]; 2];
    let mut max_poll = Duration::ZERO;
    let deadline = Instant::now() + Duration::from_secs(if fast { 420 } else { 8 });
    loop {
        for (peak, runner) in peaks.iter_mut().zip([&host, &guest]) {
            let before = Instant::now();
            let snap = runner.snapshot();
            max_poll = max_poll.max(before.elapsed());
            for (max, count) in peak.iter_mut().zip([
                snap.retained_commits,
                snap.retained_gate_commits,
                snap.retained_samples,
            ]) {
                *max = (*max).max(count);
            }
            assert!(peak[0] <= 613 && peak[1] <= 613 && peak[2] <= 13);
        }
        if matches!(host.snapshot().phase, Some(SessionPhase::Desynced { .. })) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out at {:?}",
            host.snapshot().telemetry
        );
        thread::sleep(Duration::from_millis(10));
    }
    eprintln!("sampled peaks [session, gate, samples] {peaks:?}, max snapshot {max_poll:?}");
    for (epoch, expected) in [(1, checkpoint), (2, 59)] {
        if epoch == 2 {
            guest_faults.corrupt_frame.store(expected, Ordering::Release);
            guest_faults
                .stall_once_at_frame
                .store(u64::MAX, Ordering::Release);
            host.send(LiveCommand::RequestRematch).unwrap();
        }
        let mut traces = Vec::new();
        for runner in [&host, &guest] {
            let snap = poll_until(runner, "desync at injected frame", Duration::from_secs(5), |s| {
                s.epoch == epoch && matches!(s.phase, Some(SessionPhase::Desynced { .. }))
                    && s.exported_trace_bytes.is_some()
            });
            assert!(
                matches!(snap.phase, Some(SessionPhase::Desynced { checkpoint_frame, .. })
                if checkpoint_frame == expected)
            );
            let bytes = snap.exported_trace_bytes.expect("missing trace");
            let decoded = OfflineTraceLog::decode(&bytes).unwrap();
            assert_eq!(decoded.rom_sha256, rom_hash);
            assert_eq!(decoded.frames.len() as u64, expected + 1);
            traces.push(bytes);
        }
        assert!(traces[0] == traces[1], "trace mismatch at epoch {epoch}");
    }

    guest.shutdown("desync cleanup");
    host.shutdown("desync cleanup");
}

#[test]
fn live_runner_manual_path_b_sas_and_peer_disconnect_ends_match() {
    manual_match(None);
}

#[test]
fn failed_core_launch_ends_preparation_on_both_peers() {
    manual_match(Some("host"));
    manual_match(Some("guest"));
}

#[test]
fn initialization_deadline_covers_local_and_remote_wait_and_late_results() {
    for scenario in [
        "loader timeout",
        "warmup timeout",
        "peer timeout",
        "cancel",
        "core lost",
        "warmup error",
    ] {
        manual_match(Some(scenario));
    }
    manual_match(None);
}

fn await_flag(condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "worker lifecycle condition not reached"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn incompatible_initial_states_do_not_offer_a_frame_zero_trace() {
    manual_match(Some("initial mismatch"));
}

#[test]
fn quic_packet_loss_then_blackout_releases_workers_and_allows_rebuild() {
    manual_match(Some("blackout"));
    manual_match(None);
}

// A single loopback relay confines packet loss to this room. Keep the socket
// open during the outage so neither QUIC peer receives an explicit close.
struct Relay {
    addr: std::net::SocketAddr,
    blackout: Arc<AtomicBool>,
    lost: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    task: Option<JoinHandle<()>>,
}

impl Relay {
    fn start(host: std::net::SocketAddr) -> Self {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        let addr = socket.local_addr().unwrap();
        let blackout = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let lost = Arc::new(AtomicU64::new(0));
        let (drop_all, done, count) = (blackout.clone(), stop.clone(), lost.clone());
        let task = thread::spawn(move || {
            let mut packet = [0u8; 65536];
            let mut guest = None;
            let mut packets = 0u64;
            while !done.load(Ordering::Acquire) {
                let (n, from) = match socket.recv_from(&mut packet) {
                    Ok(v) => v,
                    Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => continue,
                    Err(e) => panic!("relay recv: {e}"),
                };
                let to = if from == host {
                    guest.unwrap()
                } else {
                    assert_eq!(*guest.get_or_insert(from), from);
                    host
                };
                packets += 1;
                if drop_all.load(Ordering::Acquire) || packets.is_multiple_of(47) {
                    count.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                socket.send_to(&packet[..n], to).unwrap();
            }
        });
        Self { addr, blackout, lost, stop, task: Some(task) }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.task.take().unwrap().join().unwrap();
    }
}

fn manual_match(fail: Option<&str>) {
    let rom = b"NES\x1a\x01\x01\x00\x00lan-c-path-b";
    let rom_hash = sha256_bytes(rom);
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();

    let host_faults = MockWorkerFaults {
        corrupt_frame: Arc::new(AtomicU64::new(u64::MAX)),
        stall_once_at_frame: Arc::new(AtomicU64::new(u64::MAX)),
        ..Default::default()
    };
    let guest_faults = MockWorkerFaults {
        block_warmup: matches!(fail, Some("warmup timeout" | "peer timeout" | "cancel")),
        warmup_failed: fail == Some("warmup error"),
        initial_mismatch: fail == Some("initial mismatch"),
        corrupt_frame: Arc::new(AtomicU64::new(u64::MAX)),
        stall_once_at_frame: Arc::new(AtomicU64::new(u64::MAX)),
        ..Default::default()
    };

    let host_probe = host_faults.clone();
    let guest_probe = guest_faults.clone();
    let short = Duration::from_millis(300);
    let normal = Duration::from_secs(10);
    let (host, h_init) = LiveMatchRunner::start_host_with_prepare_timeout(
        LiveHostLaunchConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity: id.clone(),
            host_cfg: sample_host_cfg(&id, rom, [0x55; 16]),
            rom_sha256_hex: rom_hex.clone(),
            record_trace: fail == Some("initial mismatch"),
        },
        if fail == Some("host") {
            Box::new(|_| Err("local loader diagnostic".into()))
        } else {
            let mut factory = mock_factory(rom_hash, host_faults);
            let blocked = fail == Some("loader timeout");
            Box::new(move |gate| {
                if blocked {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while !gate.is_ended() && Instant::now() < deadline {
                        thread::sleep(Duration::from_millis(2));
                    }
                }
                factory(gate)
            })
        },
        if matches!(fail, Some("loader timeout" | "peer timeout")) {
            short
        } else {
            normal
        },
    )
    .unwrap();

    let server = h_init.local_addr.unwrap();
    let relay = (fail == Some("blackout")).then(|| Relay::start(server));
    let (guest, _) = LiveMatchRunner::start_guest_with_prepare_timeout(
        LiveGuestLaunchConfig {
            server_addr: relay.as_ref().map_or(server, |r| r.addr),
            expected_host_cert_fp: id.cert_fingerprint,
            guest_name: "ManualGuest".into(),
            join_mode: GuestJoinMode::ManualEndpoint {
                guest_name: "ManualGuest".into(),
                host_cert_fingerprint: id.cert_fingerprint,
            },
            fingerprint: sample_fp(rom),
            rom_sha256_hex: rom_hex,
            record_trace: fail == Some("initial mismatch"),
        },
        if fail == Some("guest") {
            Box::new(|_| Err("local loader diagnostic".into()))
        } else {
            mock_factory(rom_hash, guest_faults)
        },
        if fail == Some("warmup timeout") {
            short
        } else {
            normal
        },
    )
    .unwrap();

    let h_req = poll_until(&host, "manual request received", Duration::from_secs(5), |s| {
        !s.pending_manual_requests.is_empty()
    });
    let (conn_id, name, host_sas) = h_req.pending_manual_requests[0].clone();
    assert_eq!(name, "ManualGuest");
    let g_sas = poll_until(&guest, "guest sas populated", Duration::from_secs(5), |s| {
        s.local_sas_code.is_some()
    });
    assert_eq!(g_sas.local_sas_code, Some(host_sas));

    host.send(LiveCommand::ApproveManualConnection { conn_id })
        .unwrap();
    poll_until(
        &host,
        "guest admitted after approval",
        Duration::from_secs(5),
        |s| s.seat_owners[1] != SeatOwner::Empty,
    );
    host.send(LiveCommand::SetReady(true)).unwrap();
    guest.send(LiveCommand::SetReady(true)).unwrap();
    poll_until(&host, "both ready", Duration::from_secs(3), |s| {
        s.seats.len() >= 2 && s.seats.iter().all(|seat| seat.ready)
    });
    host.send(LiveCommand::StartMatch).unwrap();
    if let Some(relay) = &relay {
        for runner in [&host, &guest] {
            poll_until(runner, "lossy checkpoint", Duration::from_secs(8), |s| {
                s.telemetry.last_verified_digest_frame >= 119
            });
        }
        assert!(relay.lost.load(Ordering::Relaxed) > 0);
        relay.blackout.store(true, Ordering::Release);
        for runner in [&host, &guest] {
            let snap = poll_until(runner, "link timeout", Duration::from_secs(14), |s| {
                matches!(s.phase, Some(SessionPhase::Ending | SessionPhase::Stalled))
            });
            assert_eq!(snap.telemetry.first_failed_digest_frame, None);
            assert!(snap.last_error.is_some());
        }
        for probe in [&host_probe, &guest_probe] {
            assert_eq!(probe.shutdowns.load(Ordering::Acquire), 1);
        }
        guest.shutdown("blackout");
        host.shutdown("blackout");
        return;
    }
    if fail == Some("initial mismatch") {
        for runner in [&host, &guest] {
            let snap = poll_until(runner, "initial mismatch", Duration::from_secs(4), |s| {
                matches!(s.phase, Some(SessionPhase::Desynced { .. }))
            });
            assert!(snap.telemetry.initial_digest_mismatch);
            assert!(snap.exported_trace_bytes.is_none());
            assert_eq!(snap.last_error.as_deref(), Some("initial state or SRAM mismatch before frame 0"));
        }
        guest.shutdown("initial mismatch");
        host.shutdown("initial mismatch");
        return;
    }
    if fail == Some("cancel") {
        await_flag(|| guest_probe.warming.load(Ordering::Acquire));
        guest.shutdown("cancel during warmup");
        poll_until(&host, "disconnect during prepare", Duration::from_secs(2), |s| {
            s.phase == Some(SessionPhase::Ending)
        });
        host.shutdown("cleanup");
        await_flag(|| guest_probe.shutdowns.load(Ordering::Acquire) == 1);
        assert_eq!(guest_probe.starts.load(Ordering::Acquire), 0);
        return;
    }
    if fail == Some("core lost") {
        poll_until(&guest, "guest running", Duration::from_secs(2), |s| {
            s.phase == Some(SessionPhase::Running)
        });
        guest_probe.lost.store(true, Ordering::Release);
    }
    if let Some(side) = fail {
        for (name, runner) in [("host", &host), ("guest", &guest)] {
            let snap = poll_until(runner, "preparation aborted", Duration::from_secs(4), |s| {
                matches!(s.phase, Some(SessionPhase::Closing | SessionPhase::Ending))
            });
            let error = snap.last_error.as_deref().unwrap();
            assert_eq!(error == "local loader diagnostic", side == name);
            assert_eq!(
                error == "local warmup diagnostic",
                side == "warmup error" && name == "guest"
            );
            if side.ends_with("timeout") && (name == "guest") == (side == "warmup timeout") {
                assert_eq!(error, "core initialization timed out");
            }
        }
        guest.shutdown("cleanup");
        host.shutdown("cleanup");
        if !matches!(side, "host" | "guest") {
            for probe in [&host_probe, &guest_probe] {
                await_flag(|| probe.shutdowns.load(Ordering::Acquire) == 1);
                assert_eq!(
                    probe.starts.load(Ordering::Acquire),
                    u64::from(side == "core lost")
                );
            }
        }
        return;
    }
    poll_until(&host, "running", Duration::from_secs(5), |s| {
        s.phase == Some(SessionPhase::Running)
    });

    // 客机主动退出 -> 房主立即进入 Ending，绝不卡死
    guest.shutdown("user left match");
    let h_ended = poll_until(
        &host,
        "host transitioned to Ending on guest leave",
        Duration::from_secs(5),
        |s| matches!(s.phase, Some(SessionPhase::Ending)),
    );
    assert!(h_ended.last_error.is_some());

    host.shutdown("cleanup");
}

#[test]
fn live_invite_rotation_revocation_and_expiry_follow_host_ack() {
    let rom = b"NES\x1a\x01\x01\x00\x00invite";
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let (host, init) = LiveMatchRunner::start_host(
        LiveHostLaunchConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity: id.clone(),
            host_cfg: sample_host_cfg(&id, rom, [0x91; 16]),
            rom_sha256_hex: rom_sha_hex(rom),
            record_trace: false,
        },
        Box::new(|_| panic!("invite test must not start a worker")),
    )
    .unwrap();
    let issue = |n, ttl| {
        host.send(LiveCommand::IssueInvite {
            seat_token: [n; 16],
            ttl_secs: ttl,
        })
        .unwrap()
    };
    let ack = |revision| {
        poll_until(&host, "invite ack", Duration::from_secs(3), |s| {
            s.invite_revision == revision
        })
    };
    let reject = |code: &str| {
        let invite = OfflineInvite::decode_compact(code, unix_now_s()).unwrap();
        let (guest, _) = LiveMatchRunner::start_guest(
            LiveGuestLaunchConfig {
                server_addr: init.local_addr.unwrap(),
                expected_host_cert_fp: id.cert_fingerprint,
                guest_name: "OldInvite".into(),
                join_mode: GuestJoinMode::OfflineInvite(invite),
                fingerprint: sample_fp(rom),
                rom_sha256_hex: rom_sha_hex(rom),
                record_trace: false,
            },
            Box::new(|_| panic!("invalid invite started a worker")),
        )
        .unwrap();
        poll_until(&guest, "obsolete invite rejected", Duration::from_secs(3), |s| {
            matches!(s.phase, Some(SessionPhase::Closing | SessionPhase::Ending))
        });
        assert_eq!(host.snapshot().seat_owners[1], SeatOwner::Empty);
        guest.shutdown("rejected");
    };
    issue(1, 60);
    let first = ack(1).last_invite_code.unwrap();
    issue(2, 0);
    let failed = ack(2);
    assert!(failed.last_error.is_some());
    assert_eq!(failed.last_invite_code.as_ref(), Some(&first));
    issue(3, 60);
    host.send(LiveCommand::RevokeInvite { seat_token: [1; 16] })
        .unwrap();
    let current = ack(4).last_invite_code.unwrap();
    assert_ne!(current, first);
    reject(&first);
    assert_eq!(host.snapshot().last_invite_code.as_ref(), Some(&current));
    host.send(LiveCommand::RevokeCurrentInvite).unwrap();
    let revoked = ack(5);
    assert!(revoked.last_invite_code.is_none() && revoked.last_invite_expires_unix_s.is_none());
    reject(&current);
    issue(4, 2);
    assert!(ack(6).last_invite_code.is_some());
    poll_until(&host, "expiry cleared", Duration::from_secs(3), |s| {
        s.last_invite_code.is_none() && s.last_invite_expires_unix_s.is_none()
    });
    host.shutdown("done");
}
