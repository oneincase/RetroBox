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
                            flt.committed_log
                                .lock()
                                .unwrap()
                                .push((frame, input_epoch, ports));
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
                            thread::sleep(Duration::from_millis(2));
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
        let neutral = [NetplayPortInput::default(); NETPLAY_PORTS];
        let mut cur = *self.state_hash.lock().unwrap();
        for f in 0..u64::from(warmup_frames) {
            cur = Self::step_hash(cur, 10_000 + f, 0, &neutral);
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

    fn start_gated(&mut self) {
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
            record_trace: false,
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
            record_trace: false,
        },
        mock_factory(rom_hash, guest_faults.clone()),
    )
    .unwrap();

    // 1) 等入座并完成预检
    poll_until(&host, "guest admitted in seats", Duration::from_secs(5), |s| {
        s.seat_owners[1] != SeatOwner::Empty
    });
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
    host.send(LiveCommand::RequestResume { new_delay: 3 })
        .unwrap();
    poll_until(&host, "host resumed epoch 2", Duration::from_secs(5), |s| {
        s.phase == Some(SessionPhase::Running) && s.epoch == 2 && s.delay_frames == 3
    });
    poll_until(&guest, "guest resumed epoch 2", Duration::from_secs(5), |s| {
        s.phase == Some(SessionPhase::Running) && s.epoch == 2 && s.delay_frames == 3
    });

    // 等恢复后跨过下一个 60 帧检查点
    let next_chk = (((pause_barrier.max(0) as u64) + 65) / 60 + 1) * 60 - 1;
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
    poll_until(
        &guest,
        "guest rematch epoch 3 running",
        Duration::from_secs(5),
        |s| s.phase == Some(SessionPhase::Running) && s.epoch == 3,
    );
    let rematch_chk = poll_until(
        &host,
        "rematch checkpoint 59 verified",
        Duration::from_secs(8),
        |s| {
            s.epoch == 3
                && s.telemetry.local_executed_frame >= 59
                && s.telemetry.last_verified_digest_frame >= 59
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
    let rom = b"NES\x1a\x01\x01\x00\x00lan-c-desync";
    let rom_hash = sha256_bytes(rom);
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();

    let host_faults = MockWorkerFaults {
        corrupt_frame: Arc::new(AtomicU64::new(u64::MAX)),
        stall_once_at_frame: Arc::new(AtomicU64::new(u64::MAX)),
        ..Default::default()
    };
    let guest_faults = MockWorkerFaults {
        corrupt_frame: Arc::new(AtomicU64::new(119)),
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
        OfflineInvite::decode_compact(h_inv.last_invite_code.as_deref().unwrap(), unix_now_s())
            .unwrap();

    let (guest, _) = LiveMatchRunner::start_guest(
        LiveGuestLaunchConfig {
            server_addr: h_init.local_addr.unwrap(),
            expected_host_cert_fp: id.cert_fingerprint,
            guest_name: "DesyncGuest".into(),
            join_mode: GuestJoinMode::OfflineInvite(invite),
            fingerprint: sample_fp(rom),
            rom_sha256_hex: rom_hex,
            record_trace: false,
        },
        mock_factory(rom_hash, guest_faults),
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
    poll_until(&guest, "waiting notice raised during stall", Duration::from_secs(5), |s| {
        s.waiting_notice
    });

    let h_desync = poll_until(&host, "host detected desync at 119", Duration::from_secs(8), |s| {
        matches!(s.phase, Some(SessionPhase::Desynced { .. }))
    });
    assert!(matches!(
        h_desync.phase,
        Some(SessionPhase::Desynced {
            checkpoint_frame: 119,
            ..
        })
    ));
    let trace_bytes = h_desync
        .exported_trace_bytes
        .as_deref()
        .expect("desync should export .trace bytes");
    let decoded = OfflineTraceLog::decode(trace_bytes).expect("valid trace encoding");
    assert_eq!(decoded.rom_sha256, rom_hash);
    assert!(decoded.frames.len() >= 119);

    let g_desync = poll_until(&guest, "guest entered desync", Duration::from_secs(5), |s| {
        matches!(s.phase, Some(SessionPhase::Desynced { .. }))
    });
    assert!(matches!(
        g_desync.phase,
        Some(SessionPhase::Desynced {
            checkpoint_frame: 119,
            ..
        })
    ));

    guest.shutdown("desync cleanup");
    host.shutdown("desync cleanup");
}

#[test]
fn live_runner_manual_path_b_sas_and_peer_disconnect_ends_match() {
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
        corrupt_frame: Arc::new(AtomicU64::new(u64::MAX)),
        stall_once_at_frame: Arc::new(AtomicU64::new(u64::MAX)),
        ..Default::default()
    };

    let (host, h_init) = LiveMatchRunner::start_host(
        LiveHostLaunchConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity: id.clone(),
            host_cfg: sample_host_cfg(&id, rom, [0x55; 16]),
            rom_sha256_hex: rom_hex.clone(),
            record_trace: false,
        },
        mock_factory(rom_hash, host_faults),
    )
    .unwrap();

    let (guest, _) = LiveMatchRunner::start_guest(
        LiveGuestLaunchConfig {
            server_addr: h_init.local_addr.unwrap(),
            expected_host_cert_fp: id.cert_fingerprint,
            guest_name: "ManualGuest".into(),
            join_mode: GuestJoinMode::ManualEndpoint {
                guest_name: "ManualGuest".into(),
                host_cert_fingerprint: id.cert_fingerprint,
            },
            fingerprint: sample_fp(rom),
            rom_sha256_hex: rom_hex,
            record_trace: false,
        },
        mock_factory(rom_hash, guest_faults),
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
    poll_until(&host, "guest admitted after approval", Duration::from_secs(5), |s| {
        s.seat_owners[1] != SeatOwner::Empty
    });
    host.send(LiveCommand::SetReady(true)).unwrap();
    guest.send(LiveCommand::SetReady(true)).unwrap();
    poll_until(&host, "both ready", Duration::from_secs(3), |s| {
        s.seats.len() >= 2 && s.seats.iter().all(|seat| seat.ready)
    });
    host.send(LiveCommand::StartMatch).unwrap();
    poll_until(&host, "running", Duration::from_secs(5), |s| {
        s.phase == Some(SessionPhase::Running)
    });

    // 客机主动退出 -> 房主立即进入 Ending，绝不卡死
    guest.shutdown("user left match");
    let h_ended = poll_until(&host, "host transitioned to Ending on guest leave", Duration::from_secs(5), |s| {
        matches!(s.phase, Some(SessionPhase::Ending))
    });
    assert!(h_ended.last_error.is_some());

    host.shutdown("cleanup");
}
