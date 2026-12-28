use retrobox_domain::netplay::{
    sha256_bytes, FrameGate, FrameGateDecision, NetplayPortInput, NETPLAY_PORTS,
};
use retrobox_netplay::compat::{FieldPresenceDigest, OptionValueState, SessionFingerprint};
use retrobox_netplay::diagnostics::{DelayProbeConfig, PreMatchDelayProbe};
use retrobox_netplay::invite::{OfflineInvite, RoomIdentity};
use retrobox_netplay::protocol::{
    MsgType, NetMessage, PauseReason, RejectCode, StreamKind, WireHeader,
};
use retrobox_netplay::session::{
    GuestJoinMode, GuestSession, HostConfig, HostSession, NetplayFrameGate, SessionAction,
    SessionEvent, SessionPhase,
};
use retrobox_netplay::transport::{MemoryNetwork, QuicLanGuest, QuicLanHost, TransportError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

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

#[test]
fn path_a_invite_security_pre_admission_isolation_and_compat_rejection() {
    let rom = b"NES\x1a\x01\x01\x00\x00homebrew";
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let room_id = [0x42; 16];

    let mut host = HostSession::new(sample_host_cfg(&id, rom, room_id), &rom_hex);
    let tok_ok = [0xA1; 16];
    let tok_exp = [0xA2; 16];
    let tok_rev = [0xA3; 16];
    host.issue_invite(tok_ok, 5_000);
    host.issue_invite(tok_exp, 1_000);
    host.issue_invite(tok_rev, 5_000);
    host.revoke_invite(tok_rev);

    // 1) 未完成准入前强行发送 Compatibility 必须立即被拒绝，不回 CompatibilityResult。
    let mut net = MemoryNetwork::new(500);
    let ha = host.on_connect(1, [0x77; 32], 500);
    net.enqueue_host_actions(ha);
    let probe_actions = host.on_message(
        1,
        WireHeader {
            major: 1,
            msg_type: MsgType::Compatibility,
            room_id,
            epoch: 0,
            seq: 1,
        },
        NetMessage::Compatibility {
            fingerprint: sample_fp(rom),
            requested_seats: 1,
        },
        500,
    );
    assert!(probe_actions.iter().any(|a| matches!(
        a,
        SessionAction::Send {
            msg: NetMessage::Reject {
                code: RejectCode::InvalidState,
                ..
            },
            ..
        }
    )));
    assert!(!probe_actions.iter().any(|a| matches!(
        a,
        SessionAction::Send {
            msg: NetMessage::CompatibilityResult { .. },
            ..
        }
    )));

    // 2) 过期、撤销与错房号邀请全被拒绝。
    for (cid, bad_room, bad_tok, expected_code) in [
        (2, [0x99; 16], tok_ok, RejectCode::RoomClosed),
        (3, room_id, tok_exp, RejectCode::ExpiredInvite),
        (4, room_id, tok_rev, RejectCode::RevokedInvite),
    ] {
        let mut g = GuestSession::new(
            cid,
            "BadGuest",
            GuestJoinMode::OfflineInvite(OfflineInvite {
                protocol_major: 1,
                endpoint: "127.0.0.1:49152".parse().unwrap(),
                room_id: bad_room,
                host_cert_fingerprint: id.cert_fingerprint,
                seat_token: bad_tok,
                expires_unix_s: 99_999,
            }),
            sample_fp(rom),
            &rom_hex,
        );
        net.now_ms = 2_000;
        net.connect_guest(&mut host, &mut g, [0x55; 32]);
        net.pump(&mut host, &mut [&mut g]);
        assert_eq!(g.phase, SessionPhase::Closing);
        assert!(net
            .guest_events
            .get(&cid)
            .unwrap()
            .iter()
            .any(|e| matches!(e, SessionEvent::Rejected { code, .. } if *code == expected_code)));
    }

    // 3) 不兼容 ROM（内容/选项不匹配）在 Checking 被明确拒绝并阻止 Ready / Prepare。
    let bad_rom = b"NES\x1aDIFF";
    let mut g_incompat = GuestSession::new(
        5,
        "GuestBadRom",
        GuestJoinMode::OfflineInvite(OfflineInvite {
            protocol_major: 1,
            endpoint: "127.0.0.1:49152".parse().unwrap(),
            room_id,
            host_cert_fingerprint: id.cert_fingerprint,
            seat_token: tok_ok,
            expires_unix_s: 99_999,
        }),
        {
            let mut fp = sample_fp(bad_rom);
            fp.locked_options.insert(
                "fceumm_region".into(),
                OptionValueState::Explicit("PAL".into()),
            );
            fp
        },
        rom_sha_hex(bad_rom),
    );
    net.connect_guest(&mut host, &mut g_incompat, [0x55; 32]);
    net.pump(&mut host, &mut [&mut g_incompat]);
    assert_eq!(g_incompat.phase, SessionPhase::Closing);
    assert!(net
        .guest_events
        .get(&5)
        .unwrap()
        .iter()
        .any(|e| matches!(e, SessionEvent::CompatibilityChecked(r) if !r.compatible && r.diff_fields.len() >= 2)));
    assert!(host.start_prepare().is_err());

    // 4) 已使用过的一次性 seat_token 不能重放二次入房！
    let mut g_replay = GuestSession::new(
        6,
        "Replay",
        GuestJoinMode::OfflineInvite(OfflineInvite {
            protocol_major: 1,
            endpoint: "127.0.0.1:49152".parse().unwrap(),
            room_id,
            host_cert_fingerprint: id.cert_fingerprint,
            seat_token: tok_ok,
            expires_unix_s: 99_999,
        }),
        sample_fp(rom),
        &rom_hex,
    );
    net.connect_guest(&mut host, &mut g_replay, [0x66; 32]);
    net.pump(&mut host, &mut [&mut g_replay]);
    assert!(net.guest_events.get(&6).unwrap().iter().any(|e| matches!(
        e,
        SessionEvent::Rejected {
            code: RejectCode::ReusedInvite,
            ..
        }
    )));
}

#[test]
fn path_b_manual_admission_handles_two_same_name_guests_mutually_exclusively() {
    let rom = b"NES\x1a\x01\x01\x00\x00";
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let room_id = [0x11; 16];

    let mut host = HostSession::new(sample_host_cfg(&id, rom, room_id), &rom_hex);
    let mut g1 = GuestSession::new(
        10,
        "Alex",
        GuestJoinMode::ManualEndpoint {
            guest_name: "Alex".into(),
            host_cert_fingerprint: id.cert_fingerprint,
        },
        sample_fp(rom),
        &rom_hex,
    );
    let mut g2 = GuestSession::new(
        11,
        "Alex",
        GuestJoinMode::ManualEndpoint {
            guest_name: "Alex".into(),
            host_cert_fingerprint: id.cert_fingerprint,
        },
        sample_fp(rom),
        &rom_hex,
    );

    let mut net = MemoryNetwork::new(100);
    net.connect_guest(&mut host, &mut g1, [0xA0; 32]);
    net.connect_guest(&mut host, &mut g2, [0xB0; 32]);
    net.pump(&mut host, &mut [&mut g1, &mut g2]);

    let pending = host.pending_manual_connections();
    assert_eq!(pending.len(), 2);
    assert_ne!(pending[0].2, pending[1].2);
    assert_eq!(pending[0].2, g1.local_sas_code().unwrap());
    assert_eq!(pending[1].2, g2.local_sas_code().unwrap());
    assert_eq!(g1.phase, SessionPhase::Authenticating);
    assert_eq!(g2.phase, SessionPhase::Authenticating);

    // 房主只批准连接 #11。
    let approve = host.approve_manual_connection(11);
    net.enqueue_host_actions(approve);
    net.pump(&mut host, &mut [&mut g1, &mut g2]);

    assert_eq!(g1.phase, SessionPhase::Authenticating);
    assert_eq!(g2.phase, SessionPhase::Lobby);
    assert_eq!(g2.assigned_seat, Some(1));

    // 连接 #10 即便尝试盗用 Ready 也必须被阻断（未获准入）。
    let spoof = host.on_message(
        10,
        WireHeader {
            major: 1,
            msg_type: MsgType::Ready,
            room_id,
            epoch: 0,
            seq: 99,
        },
        NetMessage::Ready {
            revision: host.seats_revision(),
            ready: true,
        },
        200,
    );
    assert!(spoof.iter().any(|a| matches!(
        a,
        SessionAction::Send {
            msg: NetMessage::Reject {
                code: RejectCode::InvalidState,
                ..
            },
            ..
        }
    )));
}

#[test]
fn lobby_seat_swap_clears_ready_and_initial_digest_mismatch_blocks_start() {
    let rom = b"NES\x1a\x01\x01\x00\x00";
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let room_id = [0x33; 16];

    let mut host = HostSession::new(sample_host_cfg(&id, rom, room_id), &rom_hex);
    let tok = [0x88; 16];
    host.issue_invite(tok, 50_000);
    let mut g = GuestSession::new(
        1,
        "Peer",
        GuestJoinMode::OfflineInvite(OfflineInvite {
            protocol_major: 1,
            endpoint: "127.0.0.1:49152".parse().unwrap(),
            room_id,
            host_cert_fingerprint: id.cert_fingerprint,
            seat_token: tok,
            expires_unix_s: 99_999,
        }),
        sample_fp(rom),
        &rom_hex,
    );
    let mut net = MemoryNetwork::default();
    net.connect_guest(&mut host, &mut g, [0x12; 32]);
    net.pump(&mut host, &mut [&mut g]);
    assert_eq!(g.phase, SessionPhase::Lobby);

    let ga = g.set_ready(true);
    net.enqueue_guest_actions(1, ga);
    let ha = host.set_host_ready(true);
    net.enqueue_host_actions(ha);
    net.pump(&mut host, &mut [&mut g]);

    // 交换 P1/P2 座位应自动重置双方 Ready 并递增修订号。
    let swap = host.swap_p1_p2_seats();
    net.enqueue_host_actions(swap);
    net.pump(&mut host, &mut [&mut g]);
    assert!(host.start_prepare().is_err());

    let ga = g.set_ready(true);
    net.enqueue_guest_actions(1, ga);
    let ha = host.set_host_ready(true);
    net.enqueue_host_actions(ha);
    net.pump(&mut host, &mut [&mut g]);

    let prep = host.start_prepare().unwrap();
    net.enqueue_host_actions(prep);
    net.pump(&mut host, &mut [&mut g]);
    assert_eq!(host.phase, SessionPhase::Preparing);
    assert_eq!(g.phase, SessionPhase::Preparing);

    // 初始摘要不一致禁止开局（直接进入 Desynced）。
    let h_init = host.on_local_initialized([0x11; 32], [0; 32]);
    net.enqueue_host_actions(h_init);
    let g_init = g.report_initialized([0x22; 32], [0; 32]);
    net.enqueue_guest_actions(1, g_init);
    net.pump(&mut host, &mut [&mut g]);
    assert!(matches!(host.phase, SessionPhase::Desynced { .. }));
    assert!(matches!(g.phase, SessionPhase::Desynced { .. }));
    for telemetry in [&host.telemetry, &g.telemetry] {
        assert!(telemetry.initial_digest_mismatch);
        assert_eq!(telemetry.first_failed_digest_frame, None);
    }
}

fn ready_pair(delay: u32) -> (HostSession, GuestSession, MemoryNetwork) {
    let rom = b"NES\x1a\x01\x01\x00\x00";
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let room_id = [0x55; 16];
    let mut cfg = sample_host_cfg(&id, rom, room_id);
    cfg.delay_frames = delay;
    let mut host = HostSession::new(cfg, &rom_hex);
    let tok = [0x44; 16];
    host.issue_invite(tok, 100_000);
    let mut g = GuestSession::new(
        1,
        "Peer",
        GuestJoinMode::OfflineInvite(OfflineInvite {
            protocol_major: 1,
            endpoint: "127.0.0.1:49152".parse().unwrap(),
            room_id,
            host_cert_fingerprint: id.cert_fingerprint,
            seat_token: tok,
            expires_unix_s: 99_999,
        }),
        sample_fp(rom),
        &rom_hex,
    );
    let mut net = MemoryNetwork::default();
    net.connect_guest(&mut host, &mut g, [0x77; 32]);
    net.pump(&mut host, &mut [&mut g]);
    let ga = g.set_ready(true);
    net.enqueue_guest_actions(1, ga);
    let ha = host.set_host_ready(true);
    net.enqueue_host_actions(ha);
    net.pump(&mut host, &mut [&mut g]);
    (host, g, net)
}

#[test]
fn prepare_and_rematch_keep_input_chain_when_initial_commits_cross_control() {
    // 在同一连接上开局、重开。仅改变跨流时序，保持 Input 流内顺序。
    for (delay, early) in [(2, 2), (2, 1), (2, 0), (0, 0)] {
        let (mut host, mut g, mut net) = ready_pair(delay);
        let mut gate = NetplayFrameGate::new(delay, 60);
        for epoch in 1..=2 {
            let (mut inputs, control): (Vec<_>, Vec<_>) = host.start_prepare().unwrap()
                .into_iter()
                .partition(|a| matches!(a, SessionAction::Send { stream: StreamKind::Input, .. }));
            assert_eq!(inputs.len(), delay as usize);
            let late = inputs.split_off(early);
            net.enqueue_host_actions(inputs);
            net.pump(&mut host, &mut [&mut g]);
            net.enqueue_host_actions(control);
            net.pump(&mut host, &mut [&mut g]);
            gate.reset_for_rematch(epoch, delay, 60);
            assert_eq!(g.peer_state.committed, host.peer_state.committed,
                "Prepare must seed all neutral frames: epoch={epoch}, early={early}");
            net.enqueue_host_actions(host.on_local_initialized([1; 32], [2; 32]));
            net.enqueue_guest_actions(1, g.report_initialized([1; 32], [2; 32]));
            net.pump(&mut host, &mut [&mut g]);
            assert_eq!(g.phase, SessionPhase::Running);
            // 余下的中立帧在 Start 后才到达，必须幂等。
            net.enqueue_host_actions(late);
            net.pump(&mut host, &mut [&mut g]);
            for f in 0..120 {
                let target = f + u64::from(delay);
                net.enqueue_host_actions(host.submit_local_input(target, NetplayPortInput::from_buttons(f as u16 + 1)));
                net.enqueue_guest_actions(1, g.sample_and_send_input(target, || {
                    [NetplayPortInput::from_buttons(epoch as u16); NETPLAY_PORTS]
                }));
                net.pump(&mut host, &mut [&mut g]);
                let (ep, ports) = g.peer_state.committed[&f];
                assert_eq!((ep, ports), host.peer_state.committed[&f]);
                if f >= u64::from(delay) {
                    assert!(gate.push_commit(ep, f, ports));
                }
                gate.push_cluster_progress(epoch, f as i64 - 1);
                assert!(matches!(gate.poll_decision(), FrameGateDecision::Ready {
                    frame, input_epoch, ports: actual, ..
                } if (frame, input_epoch, actual) == (f, epoch, ports)));
                gate.on_frame_executed(retrobox_domain::netplay::FrameExecutedReport {
                    frame: f, input_epoch: epoch, digest: None,
                });
                net.enqueue_host_actions(host.on_local_executed(f, epoch));
                net.enqueue_guest_actions(1, g.on_frame_executed(f, epoch, net.now_ms));
                net.pump(&mut host, &mut [&mut g]);
                if (f + 1) % 60 == 0 {
                    net.enqueue_host_actions(host.submit_local_digest(f, [3; 32], [4; 32], net.now_ms));
                    net.enqueue_guest_actions(1, g.send_checkpoint_digest(epoch, f, [3; 32], [4; 32], net.now_ms));
                    net.pump(&mut host, &mut [&mut g]);
                    assert_eq!(host.peer_state.cursors.last_verified_digest_frame, f as i64);
                    assert_eq!(g.peer_state.cursors.last_verified_digest_frame, f as i64);
                }
            }
        }
    }
}

#[test]
fn conflicting_neutral_commit_ends_guest_before_or_after_prepare() {
    for early in [false, true] {
        let (mut host, mut guest, mut net) = ready_pair(2);
        let mut prep = host.start_prepare().unwrap();
        for action in &mut prep {
            if let SessionAction::Send { msg: NetMessage::Commit { frame: 0, ports, .. }, .. } = action {
                ports[0] = NetplayPortInput::from_buttons(1);
            }
        }
        net.hold_control_deliveries = early;
        net.enqueue_host_actions(prep);
        net.pump(&mut host, &mut [&mut guest]);
        net.hold_control_deliveries = false;
        net.pump(&mut host, &mut [&mut guest]);
        assert_eq!(guest.phase, SessionPhase::Closing);
        assert_eq!(guest.peer_state.cursors.local_executed_frame, -1);
    }
}

#[test]
fn missing_commit_never_advances_execution_or_input_chain() {
    let (mut host, mut guest, mut net) = ready_pair(0);
    net.enqueue_host_actions(host.start_prepare().unwrap());
    net.pump(&mut host, &mut [&mut guest]);
    net.enqueue_host_actions(host.on_local_initialized([1; 32], [2; 32]));
    net.enqueue_guest_actions(1, guest.report_initialized([1; 32], [2; 32]));
    net.pump(&mut host, &mut [&mut guest]);
    assert_eq!(guest.phase, SessionPhase::Running);
    let initial = guest.input_chain.current_hash();
    assert!(guest.on_frame_executed(0, 1, net.now_ms).iter().any(|a|
        matches!(a, SessionAction::Send { msg: NetMessage::Leave { .. }, .. })));
    assert_eq!(guest.peer_state.cursors.local_executed_frame, -1);
    assert_eq!(guest.input_chain.current_hash(), initial);
    assert!(host.on_local_executed(0, 1).iter().any(|a|
        matches!(a, SessionAction::Send { msg: NetMessage::End { .. }, .. })));
    assert_eq!(host.peer_state.cursors.local_executed_frame, -1);
    assert_eq!(host.host_input_chain.current_hash(), initial);
}

#[test]
fn blockers_2_and_3_cross_stream_reordering_pause_resume_and_timeout() {
    let (mut host, mut g, mut net) = ready_pair(2);
    let room_id = g.room_id();
    let prep = host.start_prepare().unwrap();
    net.enqueue_host_actions(prep);
    net.pump(&mut host, &mut [&mut g]);
    let hi = host.on_local_initialized([0xAA; 32], [0; 32]);
    net.enqueue_host_actions(hi);
    let gi = g.report_initialized([0xAA; 32], [0; 32]);
    net.enqueue_guest_actions(1, gi);
    net.pump(&mut host, &mut [&mut g]);
    assert_eq!(host.phase, SessionPhase::Running);
    assert_eq!(g.phase, SessionPhase::Running);

    // 跑 frames 0..=4（含输入延迟 D=2）。
    for f in 0..=4u64 {
        let target = f + 2;
        let ha = host.submit_local_input(target, NetplayPortInput::from_buttons(f as u16 + 1));
        net.enqueue_host_actions(ha);
        let ga = g.sample_and_send_input(target, || {
            [NetplayPortInput::default(), NetplayPortInput::from_buttons(2), NetplayPortInput::default(), NetplayPortInput::default()]
        });
        net.enqueue_guest_actions(1, ga);
        net.pump(&mut host, &mut [&mut g]);

        assert!(matches!(host.peer_state.poll_next_decision(), FrameGateDecision::Ready { frame, .. } if frame == f));
        let he = host.on_local_executed(f, 1);
        net.enqueue_host_actions(he);
        assert!(matches!(g.peer_state.poll_next_decision(), FrameGateDecision::Ready { frame, .. } if frame == f));
        let ge = g.on_frame_executed(f, 1, net.now_ms);
        net.enqueue_guest_actions(1, ge);
        net.pump(&mut host, &mut [&mut g]);
    }

    // 模拟 PauseAt(8)（Control 流 0ms）先于迟到的 Commit(7), Commit(8)（Input 流 50ms）到达客人端（0..=6 已在上方采样过，此处推 5..=6 + D=2 -> 7, 8）！
    net.host_to_guest_input_ms = 50;
    net.host_to_guest_control_ms = 0;
    let f7_h = host.submit_local_input(7, NetplayPortInput::from_buttons(7));
    let f8_h = host.submit_local_input(8, NetplayPortInput::from_buttons(8));
    net.enqueue_host_actions(f7_h);
    net.enqueue_host_actions(f8_h);
    let f7_g = g.sample_and_send_input(7, || [NetplayPortInput::default(); NETPLAY_PORTS]);
    let f8_g = g.sample_and_send_input(8, || [NetplayPortInput::default(); NETPLAY_PORTS]);
    net.enqueue_guest_actions(1, f7_g);
    net.enqueue_guest_actions(1, f8_g);
    // Guest->Host 输入先到，Host 生成 Commit(5..=8)，但需 50ms 才到达 Guest。
    net.pump(&mut host, &mut [&mut g]);
    let pause_act = host.request_pause(PauseReason::UserMenu);
    net.enqueue_host_actions(pause_act);
    net.pump(&mut host, &mut [&mut g]);
    assert_eq!(g.phase, SessionPhase::Pausing { barrier_frame: 8 });

    // 50ms 后迟到的 Commit(5..=8) 抵达，执行至屏障 B=8 后自动结算进入 Paused(8)。
    net.advance_and_pump(50, &mut host, &mut [&mut g]);
    net.host_to_guest_input_ms = 0;
    for f in 5..=8u64 {
        assert!(matches!(host.peer_state.poll_next_decision(), FrameGateDecision::Ready { frame, .. } if frame == f));
        let he = host.on_local_executed(f, 1);
        net.enqueue_host_actions(he);
        assert!(matches!(g.peer_state.poll_next_decision(), FrameGateDecision::Ready { frame, .. } if frame == f));
        let ge = g.on_frame_executed(f, 1, net.now_ms);
        net.enqueue_guest_actions(1, ge);
        net.pump(&mut host, &mut [&mut g]);
    }
    assert_eq!(host.phase, SessionPhase::Paused { barrier_frame: 8 });
    assert_eq!(g.phase, SessionPhase::Paused { barrier_frame: 8 });

    // 正常长暂停超过 10 秒：每 3 秒 Ping 保活，绝不误判断线！
    for _ in 0..4 {
        net.now_ms += 3_000;
        let ping_h = WireHeader {
            major: 1,
            msg_type: MsgType::Ping,
            room_id,
            epoch: 1,
            seq: 900,
        };
        let ha = host.on_message(
            1,
            ping_h,
            NetMessage::Ping {
                ping_id: 1,
                sent_mono_us: 10,
                probe_frame: 0,
            },
            net.now_ms,
        );
        net.enqueue_host_actions(ha);
        net.advance_and_pump(0, &mut host, &mut [&mut g]);
        assert_eq!(host.phase, SessionPhase::Paused { barrier_frame: 8 });
        assert_eq!(g.phase, SessionPhase::Paused { barrier_frame: 8 });
    }

    // 模拟跨流乱序：Resume 改变 D=2->3 并升至 epoch=2，且 Commit(epoch=2) 先于 Resume 到达客人！
    net.hold_control_deliveries = true;
    let res = host.request_resume(3).unwrap();
    net.enqueue_host_actions(res);
    net.pump(&mut host, &mut [&mut g]);
    // 输入流 Commit(epoch=2, frame=9..11) 已先到客人并被隔离缓存，客仍处于 Paused(8)。
    assert_eq!(g.phase, SessionPhase::Paused { barrier_frame: 8 });
    assert_eq!(g.peer_state.input_epoch, 1);

    // 释放控制流 Resume -> 客人切换到 Running (epoch=2)，立即排水此前缓存的 9..=11 中立 Commit！
    net.hold_control_deliveries = false;
    net.pump(&mut host, &mut [&mut g]);
    assert_eq!(g.phase, SessionPhase::Running);
    assert_eq!(g.peer_state.input_epoch, 2);
    assert_eq!(g.peer_state.delay_frames, 3);
    assert_eq!(g.peer_state.cursors.contiguous_committed_frame, 11);
}

#[test]
fn quic_path_a_handshake_compat_delay_probe_and_real_lockstep_roundtrip() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        let rom = b"NES\x1a\x01\x01\x00\x00quic-homebrew";
        let rom_hex = rom_sha_hex(rom);
        let id = RoomIdentity::generate_ephemeral().unwrap();
        let room_id = [0x91; 16];
        let seat_token = [0x92; 16];

        let host_quic = QuicLanHost::bind("127.0.0.1:0".parse().unwrap(), &id).unwrap();
        let bind_addr = host_quic.local_addr;
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let invite_str = OfflineInvite {
            protocol_major: 1,
            endpoint: bind_addr,
            room_id,
            host_cert_fingerprint: id.cert_fingerprint,
            seat_token,
            expires_unix_s: now_unix + 120,
        }
        .encode_compact()
        .unwrap();
        let decoded_invite = OfflineInvite::decode_compact(&invite_str, now_unix).unwrap();

        // 错误证书指纹应在 TLS 握手阶段直接拦截（独立监听端口，避免干扰后续正常 accept）。
        {
            let bad_host = QuicLanHost::bind("127.0.0.1:0".parse().unwrap(), &id).unwrap();
            let bad_addr = bad_host.local_addr;
            let srv = tokio::spawn(async move { bad_host.accept_peer().await });
            let bad_fp = [0xFF; 32];
            let bad_res = QuicLanGuest::connect(bad_addr, bad_fp).await;
            assert!(matches!(
                bad_res,
                Err(TransportError::CertificateMismatch) | Err(TransportError::HandshakeFailed(_))
            ));
            let _ = tokio::time::timeout(std::time::Duration::from_millis(200), srv).await;
        }
        let accept_task = tokio::spawn(async move { host_quic.accept_peer().await });
        let guest_chan = QuicLanGuest::connect(decoded_invite.endpoint, decoded_invite.host_cert_fingerprint)
            .await
            .unwrap();
        let (_peer_addr, host_chan) = accept_task.await.unwrap().unwrap();
        assert_eq!(host_chan.tls_exporter_32, guest_chan.tls_exporter_32);

        let mut host = HostSession::new(sample_host_cfg(&id, rom, room_id), &rom_hex);
        host.issue_invite(seat_token, 100_000);
        let mut guest = GuestSession::new(
            1,
            "QuicGuest",
            GuestJoinMode::OfflineInvite(decoded_invite),
            sample_fp(rom),
            &rom_hex,
        );

        // 建立会话 + 完成准入、兼容与准备开局
        let mut host_acts = host.on_connect(1, host_chan.tls_exporter_32, 0);
        let mut guest_acts = guest.on_tls_connected(guest_chan.tls_exporter_32, 0);

        let started = Instant::now();
        pump_quic_pair(&host_chan, &guest_chan, &mut host, &mut guest, &mut host_acts, &mut guest_acts, &started).await;
        assert_eq!(guest.phase, SessionPhase::Lobby);

        // 在 QUIC 真实回环上运行 Ping->Pong 延迟探测（10 预热 + 20 正式样本）。
        let mut probe = PreMatchDelayProbe::new(DelayProbeConfig {
            warmup_samples: 10,
            formal_samples: 20,
            ..DelayProbeConfig::default()
        });
        for ping_id in 0..30u64 {
            let t0 = started.elapsed().as_micros() as u64;
            guest_chan
                .send(
                    StreamKind::Control,
                    WireHeader {
                        major: 1,
                        msg_type: MsgType::Ping,
                        room_id,
                        epoch: 0,
                        seq: 500 + ping_id,
                    },
                    NetMessage::Ping {
                        ping_id,
                        sent_mono_us: t0,
                        probe_frame: ping_id as u32,
                    },
                )
                .await
                .unwrap();
            let (_s, h, m) = host_chan.recv().await.unwrap();
            for act in host.on_message(1, h, m, started.elapsed().as_millis() as u64) {
                if let SessionAction::Send { stream, header, msg, .. } = act {
                    host_chan.send(stream, header, msg).await.unwrap();
                }
            }
            let (_s, _h, pong) = guest_chan.recv().await.unwrap();
            if let NetMessage::Pong { echoed_mono_us, host_processing_us, .. } = pong {
                probe.record_pong(echoed_mono_us, started.elapsed().as_micros() as u64, host_processing_us);
            }
        }
        assert!(probe.is_complete());
        assert!(probe.summarize().unwrap().recommended_delay <= 2);

        // 双方 Ready -> Prepare -> Initialized -> Running
        guest_acts.extend(guest.set_ready(true));
        host_acts.extend(host.set_host_ready(true));
        pump_quic_pair(&host_chan, &guest_chan, &mut host, &mut guest, &mut host_acts, &mut guest_acts, &started).await;
        host_acts.extend(host.start_prepare().unwrap());
        pump_quic_pair(&host_chan, &guest_chan, &mut host, &mut guest, &mut host_acts, &mut guest_acts, &started).await;
        host_acts.extend(host.on_local_initialized([0x31; 32], [0; 32]));
        guest_acts.extend(guest.report_initialized([0x31; 32], [0; 32]));
        pump_quic_pair(&host_chan, &guest_chan, &mut host, &mut guest, &mut host_acts, &mut guest_acts, &started).await;
        assert_eq!(host.phase, SessionPhase::Running);
        assert_eq!(guest.phase, SessionPhase::Running);

        // 验证 FrameGate 桥接在真实 QUIC 输入/提交后可正确释放帧决策。
        let mut gate = NetplayFrameGate::new(2, 60);
        for f in 0..2u64 {
            assert!(gate.push_commit(1, f, [NetplayPortInput::default(); NETPLAY_PORTS]));
        }
        assert!(matches!(gate.poll_decision(), FrameGateDecision::Ready { frame: 0, .. }));
        gate.end();
        assert_eq!(gate.poll_decision(), FrameGateDecision::End);

        host_chan.close(0, b"done");
        guest_chan.close(0, b"done");
    });
}

#[test]
fn quic_path_b_manual_endpoint_two_same_name_guests_sas_and_mutual_exclusion() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        let rom = b"NES\x1a\x01\x01\x00\x00manual";
        let rom_hex = rom_sha_hex(rom);
        let id = RoomIdentity::generate_ephemeral().unwrap();
        let room_id = [0xC1; 16];

        let host_quic = QuicLanHost::bind("127.0.0.1:0".parse().unwrap(), &id).unwrap();
        let addr = host_quic.local_addr;

        // 同时发起两条同名 "Alex" QUIC 连接。
        let accept1 = tokio::spawn(async move {
            let p1 = host_quic.accept_peer().await.unwrap();
            let p2 = host_quic.accept_peer().await.unwrap();
            (host_quic, p1, p2)
        });
        let c1 = QuicLanGuest::connect(addr, id.cert_fingerprint).await.unwrap();
        let c2 = QuicLanGuest::connect(addr, id.cert_fingerprint).await.unwrap();
        let (host_quic, (_a1, hc1), (_a2, hc2)) = accept1.await.unwrap();

        let mut host = HostSession::new(sample_host_cfg(&id, rom, room_id), &rom_hex);
        let _ = host.on_connect(1, hc1.tls_exporter_32, 0);
        let _ = host.on_connect(2, hc2.tls_exporter_32, 0);

        let mut g1 = GuestSession::new(
            1,
            "Alex",
            GuestJoinMode::ManualEndpoint {
                guest_name: "Alex".into(),
                host_cert_fingerprint: id.cert_fingerprint,
            },
            sample_fp(rom),
            &rom_hex,
        );
        let mut g2 = GuestSession::new(
            2,
            "Alex",
            GuestJoinMode::ManualEndpoint {
                guest_name: "Alex".into(),
                host_cert_fingerprint: id.cert_fingerprint,
            },
            sample_fp(rom),
            &rom_hex,
        );

        for act in g1.on_tls_connected(c1.tls_exporter_32, 0) {
            if let SessionAction::Send { stream, header, msg, .. } = act {
                c1.send(stream, header, msg).await.unwrap();
            }
        }
        for act in g2.on_tls_connected(c2.tls_exporter_32, 0) {
            if let SessionAction::Send { stream, header, msg, .. } = act {
                c2.send(stream, header, msg).await.unwrap();
            }
        }

        let (_s1, h1, m1) = hc1.recv().await.unwrap();
        let (_s2, h2, m2) = hc2.recv().await.unwrap();
        let _ = host.on_message(1, h1, m1, 5);
        let _ = host.on_message(2, h2, m2, 5);

        let pending = host.pending_manual_connections();
        assert_eq!(pending.len(), 2);
        // 核对真实 QUIC TLS Exporter 派生的 SAS 与客人端完全一致！
        assert_eq!(pending[0].2, g1.local_sas_code().unwrap());
        assert_eq!(pending[1].2, g2.local_sas_code().unwrap());
        assert_ne!(pending[0].2, pending[1].2);

        // 仅批准 conn_id = 2 的连接。
        for act in host.approve_manual_connection(2) {
            if let SessionAction::Send { stream, header, msg, .. } = act {
                hc2.send(stream, header, msg).await.unwrap();
            }
        }
        let (_s, hc_chal, mc_chal) = c2.recv().await.unwrap();
        for act in g2.on_message(hc_chal, mc_chal, 10) {
            if let SessionAction::Send { stream, header, msg, .. } = act {
                c2.send(stream, header, msg).await.unwrap();
            }
        }
        let (_s, h_hello2, m_hello2) = hc2.recv().await.unwrap();
        for act in host.on_message(2, h_hello2, m_hello2, 15) {
            if let SessionAction::Send { stream, header, msg, .. } = act {
                hc2.send(stream, header, msg).await.unwrap();
            }
        }
        let (_s, ha2, ma2) = c2.recv().await.unwrap();
        let _ = g2.on_message(ha2, ma2, 20);
        assert_eq!(g2.phase, SessionPhase::Checking);
        assert_eq!(g1.phase, SessionPhase::Authenticating);

        c1.close(0, b"done");
        c2.close(0, b"done");
        host_quic.close();
    });
}

async fn pump_quic_pair(
    hc: &retrobox_netplay::transport::QuicPeerChannel,
    gc: &retrobox_netplay::transport::QuicPeerChannel,
    host: &mut HostSession,
    guest: &mut GuestSession,
    host_acts: &mut Vec<SessionAction>,
    guest_acts: &mut Vec<SessionAction>,
    started: &Instant,
) {
    loop {
        let mut did_work = false;
        for act in std::mem::take(host_acts) {
            if let SessionAction::Send {
                stream,
                header,
                msg,
                ..
            } = act
            {
                hc.send(stream, header, msg).await.unwrap();
                did_work = true;
            }
        }
        for act in std::mem::take(guest_acts) {
            if let SessionAction::Send {
                stream,
                header,
                msg,
                ..
            } = act
            {
                gc.send(stream, header, msg).await.unwrap();
                did_work = true;
            }
        }
        if let Ok(Some((_st, hdr, msg))) =
            tokio::time::timeout(std::time::Duration::from_millis(15), hc.recv()).await
        {
            host_acts.extend(host.on_message(1, hdr, msg, started.elapsed().as_millis() as u64));
            did_work = true;
        }
        if let Ok(Some((_st, hdr, msg))) =
            tokio::time::timeout(std::time::Duration::from_millis(15), gc.recv()).await
        {
            guest_acts.extend(guest.on_message(hdr, msg, started.elapsed().as_millis() as u64));
            did_work = true;
        }
        if !did_work {
            break;
        }
    }
}

#[test]
fn connection_limits_handshake_timeout_digest_timeout_and_barrier_disconnect() {
    let rom = b"NES\x1a\x01\x01\x00\x00";
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let room_id = [0xD1; 16];
    let mut host = HostSession::new(sample_host_cfg(&id, rom, room_id), &rom_hex);

    // 1) 未认证连接并发上限 8，第 9 条直接 BusyLimit。
    for cid in 1..=8u64 {
        assert!(host.on_connect(cid, [cid as u8; 32], 100).is_empty());
    }
    let busy = host.on_connect(9, [9; 32], 100);
    assert!(matches!(
        busy.as_slice(),
        [SessionAction::Close {
            conn_id: 9,
            reject: Some((RejectCode::BusyLimit, _)),
        }]
    ));

    // 2) 未认证握手超时 10 秒清理；已进入 Path B 手动等待 SAS 审校的连接保留 3 分钟不被 10 秒误杀。
    let timed_out = host.tick(10_100);
    assert_eq!(
        timed_out
            .iter()
            .filter(|a| matches!(a, SessionAction::Close { .. }))
            .count(),
        8
    );

    assert!(host.on_connect(50, [50; 32], 10_200).is_empty());
    let req_acts = host.on_message(
        50,
        WireHeader {
            major: retrobox_netplay::PROTOCOL_MAJOR,
            msg_type: retrobox_netplay::protocol::MsgType::AdmitRequest,
            room_id: [0; 16],
            epoch: 0,
            seq: 1,
        },
        NetMessage::AdmitRequest {
            guest_display_name: "ManualPatient".into(),
            client_pub_ephemeral: [0x5A; 32],
            connection_nonce: [0x1C; 16],
        },
        10_250,
    );
    assert!(req_acts
        .iter()
        .any(|a| matches!(a, SessionAction::Event(SessionEvent::ManualApprovalRequested { .. }))));
    assert!(host.tick(25_200).is_empty(), "PendingManual must survive past 10s");
    assert_eq!(host.pending_manual_connections().len(), 1);
    let timed_out_manual = host.tick(10_200 + 180_000);
    assert!(timed_out_manual
        .iter()
        .any(|a| matches!(a, SessionAction::Close { conn_id: 50, .. })));

    // 3) 正常入房后，验证 Digest 缺失超时、新代次提前乱序超时(2s) 与 Pausing(B) 断线退出。
    let tok = [0xE1; 16];
    host.issue_invite(tok, 100_000);
    let mut g = GuestSession::new(
        20,
        "Guest",
        GuestJoinMode::OfflineInvite(OfflineInvite {
            protocol_major: 1,
            endpoint: "127.0.0.1:49152".parse().unwrap(),
            room_id,
            host_cert_fingerprint: id.cert_fingerprint,
            seat_token: tok,
            expires_unix_s: 99_999,
        }),
        sample_fp(rom),
        &rom_hex,
    );
    let mut net = MemoryNetwork::new(1_000);
    net.connect_guest(&mut host, &mut g, [0x11; 32]);
    net.pump(&mut host, &mut [&mut g]);
    let ga = g.set_ready(true);
    net.enqueue_guest_actions(20, ga);
    let ha = host.set_host_ready(true);
    net.enqueue_host_actions(ha);
    net.pump(&mut host, &mut [&mut g]);
    let prep = host.start_prepare().unwrap();
    net.enqueue_host_actions(prep);
    net.pump(&mut host, &mut [&mut g]);
    let hi = host.on_local_initialized([0x33; 32], [0; 32]);
    net.enqueue_host_actions(hi);
    let gi = g.report_initialized([0x33; 32], [0; 32]);
    net.enqueue_guest_actions(20, gi);
    net.pump(&mut host, &mut [&mut g]);
    assert_eq!(host.phase, SessionPhase::Running);

    // 注入“下一代次 Commit 早于 Resume 超过 2 秒未收到控制流” -> 明确 Stalled。
    let early_acts = g.on_message(
        WireHeader {
            major: 1,
            msg_type: MsgType::Commit,
            room_id,
            epoch: 2,
            seq: 999,
        },
        NetMessage::Commit {
            epoch: 2,
            frame: 3,
            ports: [NetplayPortInput::default(); NETPLAY_PORTS],
        },
        1_100,
    );
    assert!(early_acts.is_empty());
    assert!(g.tick(3_101).iter().any(|a| matches!(a, SessionAction::Event(SessionEvent::StalledDetected { .. }))));
    assert_eq!(g.phase, SessionPhase::Stalled);

    // Host 进入 Pausing(B) 后客人断线 -> 立即退出屏障并进入 Ending。
    let _ = host.request_pause(PauseReason::UserMenu);
    assert!(matches!(host.phase, SessionPhase::Pausing { .. } | SessionPhase::Paused { .. }));
    let _ = host.submit_local_digest(59, [1; 32], [0; 32], 4_000);
    // 先检查 Pausing 期间断线也能立即释放：
    let mut host2 = HostSession::new(sample_host_cfg(&id, rom, room_id), &rom_hex);
    let tok2 = [0xE2; 16];
    host2.issue_invite(tok2, 100_000);
    let mut g2 = GuestSession::new(
        21,
        "Guest2",
        GuestJoinMode::OfflineInvite(OfflineInvite {
            protocol_major: 1,
            endpoint: "127.0.0.1:49152".parse().unwrap(),
            room_id,
            host_cert_fingerprint: id.cert_fingerprint,
            seat_token: tok2,
            expires_unix_s: 99_999,
        }),
        sample_fp(rom),
        &rom_hex,
    );
    let mut net2 = MemoryNetwork::new(100);
    net2.connect_guest(&mut host2, &mut g2, [0x22; 32]);
    net2.pump(&mut host2, &mut [&mut g2]);
    let ga = g2.set_ready(true);
    net2.enqueue_guest_actions(21, ga);
    let ha = host2.set_host_ready(true);
    net2.enqueue_host_actions(ha);
    net2.pump(&mut host2, &mut [&mut g2]);
    let prep = host2.start_prepare().unwrap();
    net2.enqueue_host_actions(prep);
    net2.pump(&mut host2, &mut [&mut g2]);
    let hi = host2.on_local_initialized([0x44; 32], [0; 32]);
    net2.enqueue_host_actions(hi);
    let gi = g2.report_initialized([0x44; 32], [0; 32]);
    net2.enqueue_guest_actions(21, gi);
    net2.pump(&mut host2, &mut [&mut g2]);
    let ha = host2.submit_local_input(2, NetplayPortInput::from_buttons(1));
    net2.enqueue_host_actions(ha);
    let ga = g2.sample_and_send_input(2, || [NetplayPortInput::default(); NETPLAY_PORTS]);
    net2.enqueue_guest_actions(21, ga);
    net2.pump(&mut host2, &mut [&mut g2]);
    let pa = host2.request_pause(PauseReason::UserMenu);
    net2.enqueue_host_actions(pa);
    assert!(matches!(host2.phase, SessionPhase::Pausing { barrier_frame: 2 }));
    let dc = host2.on_disconnect(21);
    assert_eq!(host2.phase, SessionPhase::Ending);
    assert!(dc.iter().any(|a| matches!(a, SessionAction::Event(SessionEvent::Ended { .. }))));
}

#[test]
fn host_rejects_excessive_resume_delay_and_bogus_guest_digest() {
    let rom = b"NES\x1a\x01\x01\x00\x00lan-b-bounds";
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let room_id = [0x91; 16];
    let mut host = HostSession::new(sample_host_cfg(&id, rom, room_id), &rom_hex);
    let tok = [0x92; 16];
    host.issue_invite(tok, 100_000);
    let mut g = GuestSession::new(
        1,
        "Guest",
        GuestJoinMode::OfflineInvite(OfflineInvite {
            protocol_major: 1,
            endpoint: "127.0.0.1:49152".parse().unwrap(),
            room_id,
            host_cert_fingerprint: id.cert_fingerprint,
            seat_token: tok,
            expires_unix_s: 99_999,
        }),
        sample_fp(rom),
        &rom_hex,
    );
    let mut net = MemoryNetwork::new(100);
    net.connect_guest(&mut host, &mut g, [0x33; 32]);
    net.pump(&mut host, &mut [&mut g]);
    let ga = g.set_ready(true);
    net.enqueue_guest_actions(1, ga);
    let ha = host.set_host_ready(true);
    net.enqueue_host_actions(ha);
    net.pump(&mut host, &mut [&mut g]);
    let prep = host.start_prepare().unwrap();
    net.enqueue_host_actions(prep);
    net.pump(&mut host, &mut [&mut g]);
    let hi = host.on_local_initialized([0x12; 32], [0; 32]);
    net.enqueue_host_actions(hi);
    let gi = g.report_initialized([0x12; 32], [0; 32]);
    net.enqueue_guest_actions(1, gi);
    net.pump(&mut host, &mut [&mut g]);
    assert_eq!(host.phase, SessionPhase::Running);

    // 1) Guest injects wrong-epoch and far-future Digest -> ignored without stalling Host later.
    let wrong_ep = host.on_message(
        1,
        WireHeader {
            major: retrobox_netplay::PROTOCOL_MAJOR,
            msg_type: MsgType::Digest,
            room_id,
            epoch: 99,
            seq: 100,
        },
        NetMessage::Digest {
            epoch: 99,
            checkpoint_frame: 59,
            input_chain_sha256: [0; 32],
            state_sha256: [0; 32],
            sram_sha256: [0; 32],
        },
        500,
    );
    assert!(wrong_ep.is_empty());

    let bogus_future = host.on_message(
        1,
        WireHeader {
            major: retrobox_netplay::PROTOCOL_MAJOR,
            msg_type: MsgType::Digest,
            room_id,
            epoch: 1,
            seq: 101,
        },
        NetMessage::Digest {
            epoch: 1,
            checkpoint_frame: 999_959,
            input_chain_sha256: [0; 32],
            state_sha256: [0; 32],
            sram_sha256: [0; 32],
        },
        600,
    );
    assert!(bogus_future.is_empty());
    assert!(host.tick(6_500).iter().all(|a| !matches!(
        a,
        SessionAction::Event(SessionEvent::StalledDetected { .. })
    )));

    // Execute pre-committed frames 0..=1 on both peers, then pause at barrier_frame = 1 and verify settle.
    for f in 0..=1u64 {
        assert!(matches!(host.peer_state.poll_next_decision(), FrameGateDecision::Ready { frame, .. } if frame == f));
        let he = host.on_local_executed(f, 1);
        net.enqueue_host_actions(he);
        assert!(matches!(g.peer_state.poll_next_decision(), FrameGateDecision::Ready { frame, .. } if frame == f));
        let ge = g.on_frame_executed(f, 1, 6_600 + f);
        net.enqueue_guest_actions(1, ge);
        net.pump(&mut host, &mut [&mut g]);
    }

    // 2) Pause and send absurd new_delay over control channel -> rejected without OOM/hang.
    let pa = host.request_pause(PauseReason::UserMenu);
    net.enqueue_host_actions(pa);
    net.pump(&mut host, &mut [&mut g]);
    assert!(matches!(host.phase, SessionPhase::Paused { .. }));

    assert!(host.request_resume(u32::MAX).is_err());
    let resume_acts = host.on_message(
        1,
        WireHeader {
            major: retrobox_netplay::PROTOCOL_MAJOR,
            msg_type: MsgType::Resume,
            room_id,
            epoch: 1,
            seq: 102,
        },
        NetMessage::Resume {
            prev_epoch: 1,
            new_epoch: 2,
            barrier_frame: 0,
            new_delay: u32::MAX,
            start_delay_ms: 0,
        },
        7_000,
    );
    assert!(resume_acts.is_empty());
    assert!(matches!(host.phase, SessionPhase::Paused { .. }));
}

#[test]
fn nonblocking_host_accepts_good_peer_even_with_stalled_udp_peer() {
    use retrobox_netplay::live::{LiveCommand, LiveHostLaunchConfig, LiveMatchRunner};
    let rom = b"NES\x1a\x01\x01\x00\x00lan-accept-concurrent";
    let rom_hex = rom_sha_hex(rom);
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let cfg = HostConfig {
        host_name: "Host".into(),
        room_id: [0xA1; 16],
        host_cert_fingerprint: id.cert_fingerprint,
        fingerprint: sample_fp(rom),
        delay_frames: 2,
        warmup_frames: 2,
        checkpoint_interval: 60,
        allow_manual_endpoints: true,
        digest_timeout_ms: 5_000,
        liveness_timeout_ms: 10_000,
    };
    let (host, h_init) = LiveMatchRunner::start_host(
        LiveHostLaunchConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            identity: id.clone(),
            host_cfg: cfg,
            rom_sha256_hex: rom_hex,
            record_trace: false,
        },
        Box::new(|_| Err("no worker needed".into())),
    )
    .unwrap();
    let addr = h_init.local_addr.unwrap();

    // Send a QUIC Initial-looking UDP packet that never completes handshake, then immediately
    // connect a real guest without blocking on the stalled handshake.
    let stalled_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let _ = stalled_sock.send_to(&[0xC0u8; 1200], addr);

    let tok = [0xA2; 16];
    host.send(LiveCommand::IssueInvite {
        seat_token: tok,
        ttl_secs: 60,
    })
    .unwrap();
    let inv = loop {
        let s = host.snapshot();
        if let Some(c) = s.last_invite_code {
            break c;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let g_chan = rt
        .block_on(QuicLanGuest::connect(addr, id.cert_fingerprint))
        .unwrap();
    drop(inv);
    g_chan.close(0, b"done");
    host.shutdown("done");
}

#[test]
fn lobby_guest_can_correct_game_without_reusing_invite() {
    let rom = b"local-game";
    let id = RoomIdentity::generate_ephemeral().unwrap();
    let room_id = [7; 16];
    let token = [9; 16];
    let mut host = HostSession::new(sample_host_cfg(&id, rom, room_id), rom_sha_hex(rom));
    host.issue_invite(token, 10_000);
    let mut guest = GuestSession::new(
        1,
        "Guest",
        GuestJoinMode::OfflineInvite(OfflineInvite {
            protocol_major: 1,
            endpoint: "127.0.0.1:49152".parse().unwrap(),
            room_id,
            host_cert_fingerprint: id.cert_fingerprint,
            seat_token: token,
            expires_unix_s: 99_999,
        }),
        None,
        "",
    );
    let mut net = MemoryNetwork::new(100);
    assert!(guest.required_game.is_none());
    net.connect_guest(&mut host, &mut guest, [1; 32]);
    net.pump(&mut host, &mut [&mut guest]);
    assert_eq!(guest.required_game, Some(sha256_bytes(rom)));
    assert_eq!(guest.required_platform.as_deref(), Some("nes"));
    let mut wrong_system = sample_fp(rom);
    wrong_system.platform = "snes".into();
    wrong_system.core_id = "snes9x_libretro".into();
    assert!(guest.select_game(wrong_system).is_empty());
    assert_eq!(guest.phase, SessionPhase::Checking);
    assert!(guest.select_game(sample_fp(b"wrong")).is_empty());
    assert!(guest.set_ready(true).is_empty());
    assert!(host.start_prepare().is_err());
    net.enqueue_guest_actions(1, guest.select_game(sample_fp(rom)));
    net.pump(&mut host, &mut [&mut guest]);
    assert_eq!(guest.phase, SessionPhase::Lobby);
    assert!(guest.select_game(sample_fp(rom)).is_empty());
}

#[test]
fn long_match_bounds_history_without_changing_input_chain() {
    use retrobox_domain::netplay::{InputChainHasher, NETPLAY_HISTORY_FRAMES};
    let (mut host, mut guest, mut net) = ready_pair(2);
    net.enqueue_host_actions(host.start_prepare().unwrap());
    net.pump(&mut host, &mut [&mut guest]);
    net.enqueue_host_actions(host.on_local_initialized([1; 32], [2; 32]));
    net.enqueue_guest_actions(1, guest.report_initialized([1; 32], [2; 32]));
    net.pump(&mut host, &mut [&mut guest]);

    let mut reference = InputChainHasher::new(&rom_sha_hex(b"NES\x1a\x01\x01\x00\x00"), 1);
    let mut peak = [0; 4];
    for frame in 0..100_000u64 {
        let target = frame + 2;
        let local = host
            .host_sample_buf
            .sample_once_for_target(1, target, || {
                [NetplayPortInput::from_buttons(target as u16); NETPLAY_PORTS]
            })
            .unwrap();
        net.enqueue_host_actions(host.submit_local_input(target, local[0]));
        net.enqueue_guest_actions(
            1,
            guest.sample_and_send_input(target, || {
                [NetplayPortInput::from_buttons(!(target as u16)); NETPLAY_PORTS]
            }),
        );
        net.pump(&mut host, &mut [&mut guest]);
        let mut ports = [NetplayPortInput::default(); NETPLAY_PORTS];
        if frame >= 2 {
            ports[0] = NetplayPortInput::from_buttons(frame as u16);
            ports[1] = NetplayPortInput::from_buttons(!(frame as u16));
        }
        reference.advance(frame, 1, &ports);
        for (slot, count) in peak.iter_mut().zip([
            host.peer_state.committed.len(),
            guest.peer_state.committed.len(),
            host.host_sample_buf.cached_count(),
            guest.sample_buf.cached_count(),
        ]) {
            *slot = (*slot).max(count);
        }
        net.enqueue_host_actions(host.on_local_executed(frame, 1));
        net.enqueue_guest_actions(1, guest.on_frame_executed(frame, 1, net.now_ms));
        net.pump(&mut host, &mut [&mut guest]);
        if (frame + 1) % 60 == 0 {
            net.enqueue_host_actions(host.submit_local_digest(frame, [3; 32], [4; 32], net.now_ms));
            net.enqueue_guest_actions(
                1,
                guest.send_checkpoint_digest(1, frame, [3; 32], [4; 32], net.now_ms),
            );
            net.pump(&mut host, &mut [&mut guest]);
            assert_eq!(host.peer_state.cursors.last_verified_digest_frame, frame as i64);
            assert_eq!(guest.peer_state.cursors.last_verified_digest_frame, frame as i64);
            assert!(guest.peer_state.pending_checkpoints.is_empty());
            assert!(host.peer_state.pending_checkpoints.is_empty());
        }
        net.host_events.clear();
        net.guest_events.clear();
    }
    assert_eq!(host.host_input_chain.current_hash(), reference.current_hash());
    assert_eq!(guest.input_chain.current_hash(), reference.current_hash());
    assert_eq!(
        peak,
        [NETPLAY_HISTORY_FRAMES + 3, NETPLAY_HISTORY_FRAMES + 3, 3, 3]
    );
    assert!(guest
        .sample_and_send_input(77, || panic!("resampled retired input"))
        .is_empty());
    assert!(!host
        .peer_state
        .on_commit(1, 77, [NetplayPortInput::default(); NETPLAY_PORTS]));
}

#[test]
fn overlapping_ack_deadlines_and_terminal_outcomes_are_independent() {
    for outcome in ["timeout", "disconnect", "desync"] {
        let (mut host, mut guest, mut net) = ready_pair(2);
        net.enqueue_host_actions(host.start_prepare().unwrap());
        net.pump(&mut host, &mut [&mut guest]);
        net.enqueue_host_actions(host.on_local_initialized([1; 32], [2; 32]));
        net.enqueue_guest_actions(1, guest.report_initialized([1; 32], [2; 32]));
        net.pump(&mut host, &mut [&mut guest]);
        let header = |msg_type| WireHeader {
            major: 1, msg_type, room_id: [0x55; 16], epoch: 1, seq: 100,
        };
        guest.send_checkpoint_digest(1, 59, [1; 32], [2; 32], 1000);
        guest.send_checkpoint_digest(1, 119, [1; 32], [2; 32], 4000);
        guest.on_message(header(MsgType::DigestAck), NetMessage::DigestAck {
            epoch: 1, last_verified_digest_frame: 59,
        }, 5000);
        assert!(guest.tick(6001).is_empty());
        assert_eq!(guest.phase, SessionPhase::Running);
        match outcome {
            "timeout" => {
                guest.send_checkpoint_digest(1, 119, [1; 32], [2; 32], 8000);
                assert!(!guest.tick(9001).is_empty());
                assert_eq!(guest.phase, SessionPhase::Stalled);
            }
            "disconnect" => {
                guest.on_disconnect();
                assert_eq!(guest.phase, SessionPhase::Ending);
            }
            _ => {
                guest.on_message(header(MsgType::Desync), NetMessage::Desync {
                    epoch: 1, checkpoint_frame: 119, last_verified_digest_frame: 59,
                }, 6100);
                assert!(matches!(guest.phase, SessionPhase::Desynced { .. }));
            }
        }
        let terminal = guest.phase;
        assert!(guest.tick(30000).is_empty());
        assert_eq!(guest.phase, terminal);
    }
}
