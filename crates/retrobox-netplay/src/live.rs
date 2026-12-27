//! LAN-C 实时联机房间调度器（独立后台线程 + `QuicPeerChannel` + `NetplayFrameGate` + `NetplayWorkerControl`）。
//!
//! 职责边界：
//! - 严格运行在独立后台协调线程与专属单线程 Tokio UDP reactor（绝不接触或阻塞 Slint UI 线程）；
//! - 兼容延迟探测（`Ping`/`Pong` 10 预热 + 60 正式样本）、按逻辑帧采样目标 `F + D` 并在浮层/失焦/断柄时自动发中立键、
//!   精确检查点 `ExecutedDigestSnapshot` 回报、跨流同步暂停/恢复、再来一局、>150ms 等待提示 / >2s 停顿告警 / 正常长暂停 >10s 心跳保活、以及失步冻结局势与 `.trace` 导出。

use crate::compat::{CompatibilityReport, SessionFingerprint};
use crate::diagnostics::{DelayProbeConfig, DelayProbeSummary, MatchTelemetry, PreMatchDelayProbe};
use crate::invite::{OfflineInvite, RoomIdentity};
use crate::protocol::{MsgType, NetMessage, PauseReason, SeatAssignment, SeatOwner, StreamKind, WireHeader};
use crate::session::{
    GuestJoinMode, GuestSession, HostConfig, HostSession, NetplayFrameGate, SessionAction,
    SessionEvent, SessionPhase,
};
use crate::timeline::OfflineTraceLog;
use crate::transport::{NetplayAsyncRuntime, QuicLanGuest, QuicLanHost, QuicPeerChannel, TransportError};
use retrobox_domain::netplay::{
    ExecutedDigestSnapshot, NetplayPortInput, NETPLAY_PORTS,
};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PING_KEEPALIVE_INTERVAL_MS: u64 = 2_500;
const LOOP_POLL_ACTIVE_MS: u64 = 1;
const LOOP_POLL_IDLE_MS: u64 = 8;
const MAX_PENDING_HANDSHAKES: usize = 16;
const ACCEPT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const DELAY_PROBE_PING_TIMEOUT: Duration = Duration::from_secs(2);

/// `retrobox-netplay` 向隔离模拟器进程发出的最小控制接口，避免引入 `retrobox-emulator` 依赖。
pub trait NetplayWorkerControl: Send {
    fn warmup_and_initial_digest(&mut self, warmup_frames: u32) -> Result<ExecutedDigestSnapshot, String>;
    fn start_gated(&mut self);
    fn set_paused(&mut self, paused: bool);
    fn set_epoch(&mut self, new_epoch: u64);
    fn clear_ports(&mut self);
    fn end_and_shutdown(&mut self);
}

pub type WorkerFactory =
    Box<dyn FnMut(NetplayFrameGate) -> Result<Box<dyn NetplayWorkerControl>, String> + Send>;

#[derive(Clone, Debug, Default)]
pub struct LiveStatusSnapshot {
    pub is_host: bool,
    pub local_addr: Option<SocketAddr>,
    pub cert_fingerprint: Option<[u8; 32]>,
    pub local_sas_code: Option<u32>,
    pub phase: Option<SessionPhase>,
    pub epoch: u64,
    pub delay_frames: u32,
    pub assigned_seat: Option<u8>,
    pub seat_owners: [SeatOwner; NETPLAY_PORTS],
    pub seats_revision: u64,
    pub seats: Vec<SeatAssignment>,
    pub pending_manual_requests: Vec<(u64, String, u32)>,
    pub compat_report: Option<CompatibilityReport>,
    pub probe_summary: Option<DelayProbeSummary>,
    pub waiting_notice: bool,
    pub stall_warning: bool,
    pub telemetry: MatchTelemetry,
    pub last_invite_code: Option<String>,
    pub last_invite_expires_unix_s: Option<u64>,
    pub last_error: Option<String>,
    pub exported_trace_bytes: Option<Arc<[u8]>>,
}

#[derive(Clone, Debug)]
pub enum LiveCommand {
    IssueInvite {
        seat_token: [u8; 16],
        ttl_secs: u64,
    },
    RevokeInvite {
        seat_token: [u8; 16],
    },
    ApproveManualConnection {
        conn_id: u64,
    },
    RejectManualConnection {
        conn_id: u64,
    },
    SwapSeats,
    SetReady(bool),
    RunDelayProbe(DelayProbeConfig),
    StartMatch,
    SetLocalInputs {
        ports: [NetplayPortInput; NETPLAY_PORTS],
        suppressed: bool,
    },
    RequestPause(PauseReason),
    RequestResume {
        new_delay: u32,
    },
    RequestRematch,
    UpdateAudioStats {
        underruns: u64,
    },
    Shutdown(String),
}

pub struct LiveHostLaunchConfig {
    pub bind_addr: SocketAddr,
    pub identity: RoomIdentity,
    pub host_cfg: HostConfig,
    pub rom_sha256_hex: String,
    pub record_trace: bool,
}

pub struct LiveGuestLaunchConfig {
    pub server_addr: SocketAddr,
    pub expected_host_cert_fp: [u8; 32],
    pub guest_name: String,
    pub join_mode: GuestJoinMode,
    pub fingerprint: SessionFingerprint,
    pub rom_sha256_hex: String,
    pub record_trace: bool,
}

pub struct LiveMatchRunner {
    cmd_tx: mpsc::SyncSender<LiveCommand>,
    status: Arc<Mutex<LiveStatusSnapshot>>,
    thread: Option<JoinHandle<()>>,
}

impl LiveMatchRunner {
    pub fn start_host(
        cfg: LiveHostLaunchConfig,
        worker_factory: WorkerFactory,
    ) -> Result<(Self, LiveStatusSnapshot), TransportError> {
        let async_rt = NetplayAsyncRuntime::start("netplay-host-io")?;
        let id_clone = cfg.identity.clone();
        let bind_addr = cfg.bind_addr;
        let host_quic =
            async_rt.run_blocking(async move { QuicLanHost::bind(bind_addr, &id_clone) })?;
        let actual_addr = host_quic.local_addr;
        let cert_fp = cfg.identity.cert_fingerprint;

        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<LiveCommand>(256);
        let init_status = LiveStatusSnapshot {
            is_host: true,
            local_addr: Some(actual_addr),
            cert_fingerprint: Some(cert_fp),
            phase: Some(SessionPhase::Listening),
            delay_frames: cfg.host_cfg.delay_frames,
            seat_owners: [
                SeatOwner::Host,
                SeatOwner::Empty,
                SeatOwner::Empty,
                SeatOwner::Empty,
            ],
            ..Default::default()
        };
        let status = Arc::new(Mutex::new(init_status.clone()));
        let status_bg = Arc::clone(&status);

        let thread = thread::Builder::new()
            .name("retrobox-netplay-host".into())
            .spawn(move || {
                run_host_loop(async_rt, host_quic, cfg, worker_factory, cmd_rx, status_bg);
            })
            .map_err(|e| TransportError::Io(e.to_string()))?;

        Ok((
            Self {
                cmd_tx,
                status,
                thread: Some(thread),
            },
            init_status,
        ))
    }

    pub fn start_guest(
        cfg: LiveGuestLaunchConfig,
        worker_factory: WorkerFactory,
    ) -> Result<(Self, LiveStatusSnapshot), TransportError> {
        let async_rt = NetplayAsyncRuntime::start("netplay-guest-io")?;
        let srv = cfg.server_addr;
        let fp = cfg.expected_host_cert_fp;
        let guest_chan = async_rt.run_blocking(async move { QuicLanGuest::connect(srv, fp).await })?;

        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<LiveCommand>(256);
        let init_status = LiveStatusSnapshot {
            is_host: false,
            cert_fingerprint: Some(cfg.expected_host_cert_fp),
            phase: Some(SessionPhase::Connecting),
            ..Default::default()
        };
        let status = Arc::new(Mutex::new(init_status.clone()));
        let status_bg = Arc::clone(&status);

        let thread = thread::Builder::new()
            .name("retrobox-netplay-guest".into())
            .spawn(move || {
                run_guest_loop(async_rt, guest_chan, cfg, worker_factory, cmd_rx, status_bg);
            })
            .map_err(|e| TransportError::Io(e.to_string()))?;

        Ok((
            Self {
                cmd_tx,
                status,
                thread: Some(thread),
            },
            init_status,
        ))
    }

    pub fn send(&self, cmd: LiveCommand) -> Result<(), &'static str> {
        self.cmd_tx
            .try_send(cmd)
            .map_err(|_| "netplay control queue full or closed")
    }

    pub fn snapshot(&self) -> LiveStatusSnapshot {
        self.status.lock().unwrap().clone()
    }

    pub fn shutdown(mut self, reason: impl Into<String>) {
        let _ = self.cmd_tx.send(LiveCommand::Shutdown(reason.into()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for LiveMatchRunner {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(LiveCommand::Shutdown("runner dropped".into()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ---------------------------------------------------------------------------
// 内部辅助与 Host / Guest 后台事件循环
// ---------------------------------------------------------------------------

struct ActiveWorkerState {
    gate: NetplayFrameGate,
    worker: Box<dyn NetplayWorkerControl>,
    next_target_to_sample: u64,
    last_progress_at: Instant,
    in_wait_stall: bool,
    wait_started_at: Option<Instant>,
}

fn shutdown_active_worker(active: &mut Option<ActiveWorkerState>) {
    if let Some(mut st) = active.take() {
        st.gate.end();
        st.worker.end_and_shutdown();
    }
}

struct PendingDelayProbe {
    target_cid: u64,
    room_id: [u8; 16],
    seq_base: u64,
    probe: PreMatchDelayProbe,
    total: u32,
    next_id: u32,
    inflight: Option<(u64, Instant)>,
}

impl PendingDelayProbe {
    fn start(
        target_cid: u64,
        room_id: [u8; 16],
        seq_base: u64,
        cfg: DelayProbeConfig,
        chan: &QuicPeerChannel,
        started: &Instant,
    ) -> Result<Option<Self>, String> {
        let total = cfg.warmup_samples.saturating_add(cfg.formal_samples);
        let mut state = Self {
            target_cid,
            room_id,
            seq_base,
            probe: PreMatchDelayProbe::new(cfg),
            total,
            next_id: 0,
            inflight: None,
        };
        if state.send_next(chan, started)? {
            return Ok(None);
        }
        Ok(Some(state))
    }

    fn send_next(&mut self, chan: &QuicPeerChannel, started: &Instant) -> Result<bool, String> {
        if self.next_id >= self.total {
            return Ok(true);
        }
        let id = self.next_id;
        let ping_id = u64::from(id);
        let t0 = started.elapsed().as_micros() as u64;
        chan.try_send(
            StreamKind::Control,
            WireHeader {
                major: crate::PROTOCOL_MAJOR,
                msg_type: MsgType::Ping,
                room_id: self.room_id,
                epoch: 0,
                seq: self.seq_base + ping_id,
            },
            NetMessage::Ping {
                ping_id,
                sent_mono_us: t0,
                probe_frame: id,
            },
        )
        .map_err(|e| e.to_string())?;
        self.next_id += 1;
        self.inflight = Some((ping_id, Instant::now()));
        Ok(false)
    }

    fn on_pong(
        &mut self,
        ping_id: u64,
        echoed_mono_us: u64,
        host_processing_us: u32,
        chan: &QuicPeerChannel,
        started: &Instant,
    ) -> Option<Result<Option<DelayProbeSummary>, String>> {
        let (expected_id, _) = self.inflight?;
        if ping_id != expected_id {
            return None;
        }
        self.inflight = None;
        self.probe.record_pong(
            echoed_mono_us,
            started.elapsed().as_micros() as u64,
            host_processing_us,
        );
        match self.send_next(chan, started) {
            Ok(true) => Some(Ok(self.probe.summarize())),
            Ok(false) => None,
            Err(e) => Some(Err(e)),
        }
    }

    fn is_timed_out(&self) -> bool {
        self.inflight
            .is_some_and(|(_, sent_at)| sent_at.elapsed() >= DELAY_PROBE_PING_TIMEOUT)
    }
}

fn append_trace_commits(trace: &mut Option<OfflineTraceLog>, frame: u64, ports: [NetplayPortInput; NETPLAY_PORTS]) {
    let Some(t) = trace.as_mut() else {
        return;
    };
    if t.frames.len() == frame as usize {
        t.frames.push(ports);
    } else if (frame as usize) < t.frames.len() {
        t.frames[frame as usize] = ports;
    }
}

fn run_host_loop(
    async_rt: NetplayAsyncRuntime,
    host_quic: QuicLanHost,
    cfg: LiveHostLaunchConfig,
    mut worker_factory: WorkerFactory,
    cmd_rx: mpsc::Receiver<LiveCommand>,
    status: Arc<Mutex<LiveStatusSnapshot>>,
) {
    let bind_addr = host_quic.local_addr;
    let rom_hash_bytes = hex_to_32(&cfg.rom_sha256_hex);
    let mut trace_log = cfg.record_trace.then_some(OfflineTraceLog {
        rom_sha256: rom_hash_bytes,
        frames: Vec::new(),
    });
    let mut session = HostSession::new(cfg.host_cfg, &cfg.rom_sha256_hex);
    let mut channels: BTreeMap<u64, QuicPeerChannel> = BTreeMap::new();
    let (accept_tx, accept_rx) = mpsc::channel::<(u64, QuicPeerChannel)>();
    let host_ep = Arc::new(host_quic);
    let ep_bg = Arc::clone(&host_ep);
    let handshake_slots = Arc::new(tokio::sync::Semaphore::new(MAX_PENDING_HANDSHAKES));
    let next_cid = Arc::new(AtomicU64::new(1));
    async_rt.spawn(async move {
        loop {
            match ep_bg.accept_incoming().await {
                Ok(incoming) => {
                    let Ok(permit) = handshake_slots.clone().try_acquire_owned() else {
                        incoming.refuse();
                        continue;
                    };
                    let tx = accept_tx.clone();
                    let cid_gen = Arc::clone(&next_cid);
                    tokio::spawn(async move {
                        let _permit = permit;
                        if let Ok(Ok((_addr, chan))) =
                            tokio::time::timeout(ACCEPT_HANDSHAKE_TIMEOUT, QuicLanHost::finish_accept(incoming))
                                .await
                        {
                            let cid = cid_gen.fetch_add(1, Ordering::AcqRel);
                            let _ = tx.send((cid, chan));
                        }
                    });
                }
                Err(TransportError::Closed) => break,
                Err(_) => continue,
            }
        }
    });

    let started = Instant::now();
    let mut active: Option<ActiveWorkerState> = None;
    let mut active_probe: Option<PendingDelayProbe> = None;
    let mut latest_local_ports = [NetplayPortInput::default(); NETPLAY_PORTS];
    let mut local_suppressed = false;
    let mut compat_last: Option<CompatibilityReport> = None;
    let mut probe_last: Option<DelayProbeSummary> = None;
    let mut seats_last: Vec<SeatAssignment> = Vec::new();
    let mut last_invite: Option<String> = None;
    let mut last_invite_expires_unix_s: Option<u64> = None;
    let mut last_err: Option<String> = None;
    let mut last_ping_ms = 0u64;
    let mut audio_underruns = 0u64;

    loop {
        let now_ms = started.elapsed().as_millis() as u64;

        // 1. 接收新 QUIC 连接
        while let Ok((cid, chan)) = accept_rx.try_recv() {
            let exporter = chan.tls_exporter_32;
            channels.insert(cid, chan);
            let acts = session.on_connect(cid, exporter, now_ms);
            dispatch_host_actions(
                acts,
                &channels,
                &mut session,
                &mut worker_factory,
                &mut active,
                &mut trace_log,
                &mut compat_last,
                &mut seats_last,
                &mut last_err,
            );
        }

        // 2. 消费来自上层应用的非阻塞指令
        let mut should_exit = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                LiveCommand::IssueInvite {
                    seat_token,
                    ttl_secs,
                } => {
                    let unix_now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    session.issue_invite(seat_token, now_ms + ttl_secs * 1000);
                    let inv = OfflineInvite {
                        protocol_major: crate::PROTOCOL_MAJOR,
                        endpoint: bind_addr,
                        room_id: session.room_id(),
                        host_cert_fingerprint: cfg.identity.cert_fingerprint,
                        seat_token,
                        expires_unix_s: unix_now + ttl_secs,
                    };
                    if let Ok(code) = inv.encode_compact() {
                        last_invite = Some(code);
                        last_invite_expires_unix_s = Some(inv.expires_unix_s);
                    }
                }
                LiveCommand::RevokeInvite { seat_token } => {
                    session.revoke_invite(seat_token);
                    last_invite = None;
                    last_invite_expires_unix_s = None;
                }
                LiveCommand::ApproveManualConnection { conn_id } => {
                    let acts = session.approve_manual_connection(conn_id);
                    dispatch_host_actions(
                        acts,
                        &channels,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut trace_log,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
                LiveCommand::RejectManualConnection { conn_id } => {
                    let acts = session.reject_manual_connection(conn_id);
                    dispatch_host_actions(
                        acts,
                        &channels,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut trace_log,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
                LiveCommand::SwapSeats => {
                    let acts = session.swap_p1_p2_seats();
                    dispatch_host_actions(
                        acts,
                        &channels,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut trace_log,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
                LiveCommand::SetReady(ready) => {
                    let acts = session.set_host_ready(ready);
                    dispatch_host_actions(
                        acts,
                        &channels,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut trace_log,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
                LiveCommand::RunDelayProbe(probe_cfg) => {
                    if let Some(cid) = session.admitted_conn_ids().into_iter().next() {
                        if let Some(chan) = channels.get(&cid) {
                            match PendingDelayProbe::start(
                                cid,
                                session.room_id(),
                                10_000,
                                probe_cfg,
                                chan,
                                &started,
                            ) {
                                Ok(probe_state) => active_probe = probe_state,
                                Err(e) => {
                                    active_probe = None;
                                    last_err = Some(e);
                                }
                            }
                        } else {
                            last_err = Some("admitted guest channel missing".into());
                        }
                    } else {
                        last_err = Some("no admitted guest connected for delay probe".into());
                    }
                }
                LiveCommand::StartMatch | LiveCommand::RequestRematch => {
                    if matches!(cmd, LiveCommand::RequestRematch) {
                        shutdown_active_worker(&mut active);
                        if let Some(t) = trace_log.as_mut() {
                            t.frames.clear();
                        }
                    }
                    match session.start_prepare() {
                        Ok(acts) => {
                            dispatch_host_actions(
                                acts,
                                &channels,
                                &mut session,
                                &mut worker_factory,
                                &mut active,
                                &mut trace_log,
                                &mut compat_last,
                                &mut seats_last,
                                &mut last_err,
                            );
                        }
                        Err(e) => {
                            last_err = Some(e.to_owned());
                        }
                    }
                }
                LiveCommand::SetLocalInputs { ports, suppressed } => {
                    latest_local_ports = ports;
                    local_suppressed = suppressed;
                }
                LiveCommand::RequestPause(reason) => {
                    let acts = session.request_pause(reason);
                    dispatch_host_actions(
                        acts,
                        &channels,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut trace_log,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
                LiveCommand::RequestResume { new_delay } => {
                    match session.request_resume(new_delay) {
                        Ok(acts) => {
                            dispatch_host_actions(
                                acts,
                                &channels,
                                &mut session,
                                &mut worker_factory,
                                &mut active,
                                &mut trace_log,
                                &mut compat_last,
                                &mut seats_last,
                                &mut last_err,
                            );
                        }
                        Err(e) => last_err = Some(e.to_owned()),
                    }
                }
                LiveCommand::UpdateAudioStats { underruns } => {
                    audio_underruns = underruns;
                    session.telemetry.audio_underruns = underruns;
                }
                LiveCommand::Shutdown(reason) => {
                    let acts = session.close_room(&reason);
                    dispatch_host_actions(
                        acts,
                        &channels,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut trace_log,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                    should_exit = true;
                    break;
                }
            }
        }
        if should_exit {
            shutdown_active_worker(&mut active);
            thread::sleep(Duration::from_millis(25));
            for ch in channels.values() {
                ch.close(0, b"host shutdown");
            }
            thread::sleep(Duration::from_millis(25));
            host_ep.close();
            break;
        }

        // 3. 排空各路 QUIC 收包（Control + Input）与检测断线
        let cids: Vec<u64> = channels.keys().copied().collect();
        for cid in cids {
            loop {
                let next = channels.get(&cid).and_then(|c| c.try_recv());
                let Some((_st, hdr, msg)) = next else {
                    break;
                };
                if let NetMessage::Pong {
                    ping_id,
                    echoed_mono_us,
                    host_processing_us,
                } = msg
                {
                    if let (Some(probe), Some(chan)) = (active_probe.as_mut(), channels.get(&cid)) {
                        if probe.target_cid == cid {
                            if let Some(res) = probe.on_pong(
                                ping_id,
                                echoed_mono_us,
                                host_processing_us,
                                chan,
                                &started,
                            ) {
                                active_probe = None;
                                match res {
                                    Ok(sum) => {
                                        if let Some(s) = sum {
                                            probe_last = Some(s);
                                        }
                                    }
                                    Err(e) => last_err = Some(e),
                                }
                            }
                        }
                    }
                }
                let acts = session.on_message(cid, hdr, msg, started.elapsed().as_millis() as u64);
                dispatch_host_actions(
                    acts,
                    &channels,
                    &mut session,
                    &mut worker_factory,
                    &mut active,
                    &mut trace_log,
                    &mut compat_last,
                    &mut seats_last,
                    &mut last_err,
                );
            }
            if channels.get(&cid).is_some_and(QuicPeerChannel::is_closed) {
                channels.remove(&cid);
                if active_probe.as_ref().is_some_and(|p| p.target_cid == cid) {
                    active_probe = None;
                }
                let acts = session.on_disconnect(cid);
                dispatch_host_actions(
                    acts,
                    &channels,
                    &mut session,
                    &mut worker_factory,
                    &mut active,
                    &mut trace_log,
                    &mut compat_last,
                    &mut seats_last,
                    &mut last_err,
                );
            }
        }

        // 4. 消费 FrameGate 执行回执 + 精准检查点摘要
        if let Some(gate) = active.as_ref().map(|s| s.gate.clone()) {
            let reports = gate.drain_executed_reports();
            for rep in reports {
                if let Some(st) = active.as_mut() {
                    st.last_progress_at = Instant::now();
                    if let Some(ws) = st.wait_started_at.take() {
                        session
                            .telemetry
                            .record_stall(ws.elapsed().as_millis() as u64);
                    }
                    st.in_wait_stall = false;
                }
                if let Some((_, committed_ports)) = session.peer_state.committed.get(&rep.frame).copied() {
                    append_trace_commits(&mut trace_log, rep.frame, committed_ports);
                }
                let acts = session.on_local_executed(rep.frame, rep.input_epoch);
                dispatch_host_actions(
                    acts,
                    &channels,
                    &mut session,
                    &mut worker_factory,
                    &mut active,
                    &mut trace_log,
                    &mut compat_last,
                    &mut seats_last,
                    &mut last_err,
                );
                if let Some(dig) = rep.digest {
                    let d_acts = session.submit_local_digest(
                        rep.frame,
                        dig.state_sha256,
                        dig.sram_sha256,
                        started.elapsed().as_millis() as u64,
                    );
                    dispatch_host_actions(
                        d_acts,
                        &channels,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut trace_log,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
            }
        }

        // 5. 若处于 Running，按 D 窗单次采样本地输入并提交 HostSession
        if session.phase == SessionPhase::Running {
            if let Some((gate, mut next_target)) = active
                .as_ref()
                .map(|s| (s.gate.clone(), s.next_target_to_sample))
            {
                let ep = session.epoch();
                let local_exec = gate.local_executed_frame();
                let max_target =
                    (local_exec + 1 + i64::from(session.peer_state.delay_frames)).max(0) as u64;
                let effective_ports = if local_suppressed {
                    [NetplayPortInput::default(); NETPLAY_PORTS]
                } else {
                    latest_local_ports
                };
                let seat_idx = session.host_seat_index().unwrap_or(0) as usize;
                while next_target <= max_target {
                    let target = next_target;
                    let sampled = session
                        .host_sample_buf
                        .sample_once_for_target(ep, target, || effective_ports);
                    if let Some(ports) = sampled {
                        let acts = session.submit_local_input(target, ports[seat_idx]);
                        next_target += 1;
                        if let Some(st) = active.as_mut() {
                            st.next_target_to_sample = next_target;
                        }
                        dispatch_host_actions(
                            acts,
                            &channels,
                            &mut session,
                            &mut worker_factory,
                            &mut active,
                            &mut trace_log,
                            &mut compat_last,
                            &mut seats_last,
                            &mut last_err,
                        );
                    } else {
                        break;
                    }
                }
                if let Some(st) = active.as_mut() {
                    if st.last_progress_at.elapsed() >= Duration::from_millis(150)
                        && !st.in_wait_stall
                    {
                        st.in_wait_stall = true;
                        st.wait_started_at = Some(st.last_progress_at);
                    }
                }
            }
        }

        if active_probe
            .as_ref()
            .is_some_and(PendingDelayProbe::is_timed_out)
        {
            active_probe = None;
            last_err = Some("delay probe timed out".into());
        }

        // 6. 保活心跳（正常长暂停保持 Alive）与超时状态推进
        if active_probe
            .as_ref()
            .is_some_and(PendingDelayProbe::is_timed_out)
        {
            active_probe = None;
            last_err = Some("delay probe timed out".into());
        }

        if matches!(session.phase, SessionPhase::Paused { .. })
            && now_ms.saturating_sub(last_ping_ms) >= PING_KEEPALIVE_INTERVAL_MS
        {
            last_ping_ms = now_ms;
            for (&_cid, chan) in &channels {
                let _ = chan.try_send(
                    StreamKind::Control,
                    WireHeader {
                        major: crate::PROTOCOL_MAJOR,
                        msg_type: MsgType::Ping,
                        room_id: session.room_id(),
                        epoch: session.epoch(),
                        seq: 0,
                    },
                    NetMessage::Ping {
                        ping_id: now_ms,
                        sent_mono_us: now_ms * 1000,
                        probe_frame: 0,
                    },
                );
            }
        }
        let tick_acts = session.tick(now_ms);
        dispatch_host_actions(
            tick_acts,
            &channels,
            &mut session,
            &mut worker_factory,
            &mut active,
            &mut trace_log,
            &mut compat_last,
            &mut seats_last,
            &mut last_err,
        );

        // 7. 刷新无锁状态快照
        let waiting_ms = active
            .as_ref()
            .filter(|_| session.phase == SessionPhase::Running)
            .map(|s| s.last_progress_at.elapsed().as_millis() as u64)
            .unwrap_or(0);
        {
            let mut snap = status.lock().unwrap();
            snap.phase = Some(session.phase);
            snap.epoch = session.epoch();
            snap.delay_frames = session.peer_state.delay_frames;
            snap.assigned_seat = session.host_seat_index();
            snap.seat_owners = session.seat_owners();
            snap.seats_revision = session.seats_revision();
            if !seats_last.is_empty() {
                snap.seats = seats_last.clone();
            }
            snap.pending_manual_requests = session.pending_manual_connections();
            snap.compat_report = compat_last.clone();
            snap.probe_summary = probe_last.clone();
            snap.waiting_notice = waiting_ms >= 150;
            snap.stall_warning = waiting_ms >= 2_000;
            snap.telemetry = session.telemetry.clone();
            snap.telemetry.audio_underruns = audio_underruns;
            snap.telemetry.pre_match_probe_p99_us = probe_last.as_ref().map(|p| p.p99_us);
            snap.last_invite_code = last_invite.clone();
            snap.last_invite_expires_unix_s = last_invite_expires_unix_s;
            snap.last_error = last_err.clone();
            if matches!(session.phase, SessionPhase::Desynced { .. }) {
                if let Some(t) = &trace_log {
                    if snap.exported_trace_bytes.is_none() {
                        snap.exported_trace_bytes = Some(Arc::from(t.encode()));
                    }
                }
            } else if !matches!(session.phase, SessionPhase::Ending | SessionPhase::Closing) {
                snap.exported_trace_bytes = None;
            }
        }

        let sleep_ms = if session.phase == SessionPhase::Running || active_probe.is_some() {
            LOOP_POLL_ACTIVE_MS
        } else {
            LOOP_POLL_IDLE_MS
        };
        thread::sleep(Duration::from_millis(sleep_ms));
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_host_actions(
    actions: Vec<SessionAction>,
    channels: &BTreeMap<u64, QuicPeerChannel>,
    session: &mut HostSession,
    worker_factory: &mut WorkerFactory,
    active: &mut Option<ActiveWorkerState>,
    trace_log: &mut Option<OfflineTraceLog>,
    compat_last: &mut Option<CompatibilityReport>,
    seats_last: &mut Vec<SeatAssignment>,
    last_err: &mut Option<String>,
) {
    let mut deferred_host_acts = Vec::new();
    for act in actions {
        match act {
            SessionAction::Send {
                conn_id,
                stream,
                header,
                msg,
            } => {
                if let Some(st) = active.as_ref() {
                    match &msg {
                        NetMessage::Commit {
                            epoch,
                            frame,
                            ports,
                        } => {
                            st.gate.push_commit(*epoch, *frame, *ports);
                            append_trace_commits(trace_log, *frame, *ports);
                        }
                        NetMessage::ClusterProgress {
                            epoch,
                            cluster_min_executed_frame,
                        } => {
                            st.gate.push_cluster_progress(*epoch, *cluster_min_executed_frame);
                        }
                        _ => {}
                    }
                }
                if let Some(ch) = channels.get(&conn_id) {
                    let _ = ch.try_send(stream, header, msg);
                }
            }
            SessionAction::Close { conn_id, reject } => {
                if let Some(ch) = channels.get(&conn_id) {
                    if reject.is_some() {
                        ch.close_after_flush(0, b"rejected or closed");
                    } else {
                        ch.close(0, b"rejected or closed");
                    }
                }
            }
            SessionAction::Event(ev) => match ev {
                SessionEvent::CompatibilityChecked(rep) => *compat_last = Some(rep),
                SessionEvent::SeatsUpdated { seats, .. } => *seats_last = seats,
                SessionEvent::PrepareMatch {
                    epoch,
                    delay_frames,
                    warmup_frames,
                    checkpoint_interval,
                    seat_owners: _,
                } => {
                    shutdown_active_worker(active);
                    let gate = NetplayFrameGate::new_for_epoch(
                        epoch,
                        delay_frames,
                        checkpoint_interval,
                    );
                    for f in 0..u64::from(delay_frames) {
                        gate.push_commit(epoch, f, [NetplayPortInput::default(); NETPLAY_PORTS]);
                    }
                    match worker_factory(gate.clone()) {
                        Ok(mut worker) => match worker.warmup_and_initial_digest(warmup_frames) {
                            Ok(init) => {
                                worker.set_epoch(epoch);
                                deferred_host_acts.extend(
                                    session.on_local_initialized(init.state_sha256, init.sram_sha256),
                                );
                                *active = Some(ActiveWorkerState {
                                    gate,
                                    worker,
                                    next_target_to_sample: u64::from(delay_frames),
                                    last_progress_at: Instant::now(),
                                    in_wait_stall: false,
                                    wait_started_at: None,
                                });
                            }
                            Err(e) => {
                                *last_err = Some(e);
                                worker.end_and_shutdown();
                            }
                        },
                        Err(e) => *last_err = Some(e),
                    }
                }
                SessionEvent::MatchStarted { .. } => {
                    if let Some(st) = active.as_mut() {
                        st.last_progress_at = Instant::now();
                        st.worker.start_gated();
                    }
                }
                SessionEvent::PauseEntered {
                    epoch,
                    barrier_frame,
                } => {
                    if let Some(st) = active.as_ref() {
                        st.gate.enter_pause(epoch, barrier_frame);
                    }
                }
                SessionEvent::PauseSettled { .. } => {
                    if let Some(st) = active.as_mut() {
                        st.worker.set_paused(true);
                        st.worker.clear_ports();
                    }
                }
                SessionEvent::Resumed {
                    prev_epoch,
                    new_epoch,
                    barrier_frame,
                    new_delay,
                } => {
                    if let Some(st) = active.as_mut() {
                        let mut dummy = retrobox_domain::netplay::LocalSampleBuffer::new(new_epoch, new_delay);
                        st.gate
                            .resume_epoch(prev_epoch, new_epoch, barrier_frame, new_delay, &mut dummy);
                        st.worker.set_epoch(new_epoch);
                        st.worker.set_paused(false);
                        st.next_target_to_sample =
                            (barrier_frame + 1 + i64::from(new_delay)).max(0) as u64;
                        st.last_progress_at = Instant::now();
                        st.in_wait_stall = false;
                        st.wait_started_at = None;
                    }
                }
                SessionEvent::DesyncDetected { checkpoint_frame, .. } => {
                    *last_err = Some(format!("desync at checkpoint frame {checkpoint_frame}"));
                    if let Some(st) = active.as_mut() {
                        st.gate.mark_desync(checkpoint_frame);
                    }
                    shutdown_active_worker(active);
                }
                SessionEvent::StalledDetected { reason } | SessionEvent::Ended { reason, .. } => {
                    *last_err = Some(reason);
                    shutdown_active_worker(active);
                }
                _ => {}
            },
        }
    }
    if !deferred_host_acts.is_empty() {
        dispatch_host_actions(
            deferred_host_acts,
            channels,
            session,
            worker_factory,
            active,
            trace_log,
            compat_last,
            seats_last,
            last_err,
        );
    }
}

fn run_guest_loop(
    _async_rt: NetplayAsyncRuntime,
    chan: QuicPeerChannel,
    cfg: LiveGuestLaunchConfig,
    mut worker_factory: WorkerFactory,
    cmd_rx: mpsc::Receiver<LiveCommand>,
    status: Arc<Mutex<LiveStatusSnapshot>>,
) {
    let rom_hash_bytes = hex_to_32(&cfg.rom_sha256_hex);
    let mut trace_log = cfg.record_trace.then_some(OfflineTraceLog {
        rom_sha256: rom_hash_bytes,
        frames: Vec::new(),
    });
    let mut session = GuestSession::new(
        1,
        cfg.guest_name,
        cfg.join_mode,
        cfg.fingerprint,
        &cfg.rom_sha256_hex,
    );
    let started = Instant::now();
    let mut active: Option<ActiveWorkerState> = None;
    let mut active_probe: Option<PendingDelayProbe> = None;
    let mut latest_local_ports = [NetplayPortInput::default(); NETPLAY_PORTS];
    let mut local_suppressed = false;
    let mut compat_last: Option<CompatibilityReport> = None;
    let mut probe_last: Option<DelayProbeSummary> = None;
    let mut seats_last: Vec<SeatAssignment> = Vec::new();
    let mut last_err: Option<String> = None;
    let mut last_ping_ms = 0u64;
    let mut audio_underruns = 0u64;
    let mut pending_ready: Option<bool> = None;

    let init_acts = session.on_tls_connected(chan.tls_exporter_32, 0);
    dispatch_guest_actions(
        init_acts,
        &chan,
        &mut session,
        &mut worker_factory,
        &mut active,
        &mut compat_last,
        &mut seats_last,
        &mut last_err,
    );

    loop {
        let now_ms = started.elapsed().as_millis() as u64;
        let mut should_exit = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                LiveCommand::SetReady(ready) => {
                    if session.phase == SessionPhase::Lobby {
                        let acts = session.set_ready(ready);
                        dispatch_guest_actions(
                            acts,
                            &chan,
                            &mut session,
                            &mut worker_factory,
                            &mut active,
                            &mut compat_last,
                            &mut seats_last,
                            &mut last_err,
                        );
                    } else {
                        pending_ready = Some(ready);
                    }
                }
                LiveCommand::RunDelayProbe(probe_cfg) => {
                    if session.participant_id.is_some() {
                        match PendingDelayProbe::start(
                            0,
                            session.room_id(),
                            20_000,
                            probe_cfg,
                            &chan,
                            &started,
                        ) {
                            Ok(probe_state) => active_probe = probe_state,
                            Err(e) => {
                                active_probe = None;
                                last_err = Some(e);
                            }
                        }
                    } else {
                        last_err = Some("guest not admitted yet for delay probe".into());
                    }
                }
                LiveCommand::SetLocalInputs { ports, suppressed } => {
                    latest_local_ports = ports;
                    local_suppressed = suppressed;
                }
                LiveCommand::RequestPause(reason) => {
                    let acts = session.request_pause(reason);
                    dispatch_guest_actions(
                        acts,
                        &chan,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
                LiveCommand::RequestResume { new_delay } => {
                    let acts = session.request_resume(new_delay);
                    dispatch_guest_actions(
                        acts,
                        &chan,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
                LiveCommand::UpdateAudioStats { underruns } => {
                    audio_underruns = underruns;
                    session.telemetry.audio_underruns = underruns;
                }
                LiveCommand::Shutdown(reason) => {
                    let acts = session.leave(reason);
                    dispatch_guest_actions(
                        acts,
                        &chan,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                    should_exit = true;
                    break;
                }
                _ => {}
            }
        }
        if should_exit {
            shutdown_active_worker(&mut active);
            // 给底层 Tokio/Quinn reactor 留出发送 Leave 控制帧与 CONNECTION_CLOSE 的时间再销毁端点。
            thread::sleep(Duration::from_millis(25));
            chan.close(0, b"guest exit");
            thread::sleep(Duration::from_millis(25));
            break;
        }

        while let Some((_st, hdr, msg)) = chan.try_recv() {
            if let NetMessage::Ping {
                ping_id,
                sent_mono_us,
                ..
            } = msg
            {
                session.peer_state.last_liveness_ms = started.elapsed().as_millis() as u64;
                let _ = chan.try_send(
                    StreamKind::Control,
                    WireHeader {
                        major: crate::PROTOCOL_MAJOR,
                        msg_type: MsgType::Pong,
                        room_id: hdr.room_id,
                        epoch: hdr.epoch,
                        seq: 0,
                    },
                    NetMessage::Pong {
                        ping_id,
                        echoed_mono_us: sent_mono_us,
                        host_processing_us: 0,
                    },
                );
                continue;
            }
            if let NetMessage::Pong {
                ping_id,
                echoed_mono_us,
                host_processing_us,
            } = msg
            {
                if let Some(probe) = active_probe.as_mut() {
                    if let Some(res) = probe.on_pong(
                        ping_id,
                        echoed_mono_us,
                        host_processing_us,
                        &chan,
                        &started,
                    ) {
                        active_probe = None;
                        match res {
                            Ok(sum) => {
                                if let Some(s) = sum {
                                    probe_last = Some(s);
                                }
                            }
                            Err(e) => last_err = Some(e),
                        }
                    }
                }
            }
            if let Some(st) = active.as_ref() {
                match &msg {
                    NetMessage::Commit {
                        epoch,
                        frame,
                        ports,
                    } => {
                        if *epoch <= session.peer_state.input_epoch {
                            st.gate.push_commit(*epoch, *frame, *ports);
                            append_trace_commits(&mut trace_log, *frame, *ports);
                        }
                    }
                    NetMessage::ClusterProgress {
                        epoch,
                        cluster_min_executed_frame,
                    } => {
                        st.gate
                            .push_cluster_progress(*epoch, *cluster_min_executed_frame);
                    }
                    _ => {}
                }
            }
            let acts = session.on_message(hdr, msg, started.elapsed().as_millis() as u64);
            dispatch_guest_actions(
                acts,
                &chan,
                &mut session,
                &mut worker_factory,
                &mut active,
                &mut compat_last,
                &mut seats_last,
                &mut last_err,
            );
            if session.phase == SessionPhase::Lobby {
                if let Some(ready) = pending_ready.take() {
                    let r_acts = session.set_ready(ready);
                    dispatch_guest_actions(
                        r_acts,
                        &chan,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
            }
        }

        if chan.is_closed()
            && !matches!(
                session.phase,
                SessionPhase::Ending | SessionPhase::Closing | SessionPhase::Desynced { .. }
            )
        {
            let acts = session.on_disconnect();
            dispatch_guest_actions(
                acts,
                &chan,
                &mut session,
                &mut worker_factory,
                &mut active,
                &mut compat_last,
                &mut seats_last,
                &mut last_err,
            );
        }

        if let Some(gate) = active.as_ref().map(|s| s.gate.clone()) {
            let reports = gate.drain_executed_reports();
            for rep in reports {
                if let Some(st) = active.as_mut() {
                    st.last_progress_at = Instant::now();
                    if let Some(ws) = st.wait_started_at.take() {
                        session
                            .telemetry
                            .record_stall(ws.elapsed().as_millis() as u64);
                    }
                    st.in_wait_stall = false;
                }
                let acts = session.on_frame_executed(
                    rep.frame,
                    rep.input_epoch,
                    started.elapsed().as_millis() as u64,
                );
                dispatch_guest_actions(
                    acts,
                    &chan,
                    &mut session,
                    &mut worker_factory,
                    &mut active,
                    &mut compat_last,
                    &mut seats_last,
                    &mut last_err,
                );
                if let Some(dig) = rep.digest {
                    let d_acts = session.send_checkpoint_digest(
                        rep.input_epoch,
                        rep.frame,
                        dig.state_sha256,
                        dig.sram_sha256,
                        started.elapsed().as_millis() as u64,
                    );
                    dispatch_guest_actions(
                        d_acts,
                        &chan,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
            }
        }

        if session.phase == SessionPhase::Running {
            if let Some((gate, mut next_target)) = active
                .as_ref()
                .map(|s| (s.gate.clone(), s.next_target_to_sample))
            {
                let local_exec = gate.local_executed_frame();
                let max_target =
                    (local_exec + 1 + i64::from(session.peer_state.delay_frames)).max(0) as u64;
                let effective_ports = if local_suppressed {
                    [NetplayPortInput::default(); NETPLAY_PORTS]
                } else {
                    latest_local_ports
                };
                while next_target <= max_target {
                    let target = next_target;
                    let acts = session.sample_and_send_input(target, || effective_ports);
                    next_target += 1;
                    if let Some(st) = active.as_mut() {
                        st.next_target_to_sample = next_target;
                    }
                    dispatch_guest_actions(
                        acts,
                        &chan,
                        &mut session,
                        &mut worker_factory,
                        &mut active,
                        &mut compat_last,
                        &mut seats_last,
                        &mut last_err,
                    );
                }
                if let Some(st) = active.as_mut() {
                    if st.last_progress_at.elapsed() >= Duration::from_millis(150)
                        && !st.in_wait_stall
                    {
                        st.in_wait_stall = true;
                        st.wait_started_at = Some(st.last_progress_at);
                    }
                }
            }
        }

        if active_probe
            .as_ref()
            .is_some_and(PendingDelayProbe::is_timed_out)
        {
            active_probe = None;
            last_err = Some("delay probe timed out".into());
        }

        if matches!(session.phase, SessionPhase::Paused { .. })
            && now_ms.saturating_sub(last_ping_ms) >= PING_KEEPALIVE_INTERVAL_MS
        {
            last_ping_ms = now_ms;
            let _ = chan.try_send(
                StreamKind::Control,
                WireHeader {
                    major: crate::PROTOCOL_MAJOR,
                    msg_type: MsgType::Ping,
                    room_id: session.room_id(),
                    epoch: session.peer_state.input_epoch,
                    seq: 0,
                },
                NetMessage::Ping {
                    ping_id: now_ms,
                    sent_mono_us: now_ms * 1000,
                    probe_frame: 0,
                },
            );
        }

        let tick_acts = session.tick(now_ms);
        dispatch_guest_actions(
            tick_acts,
            &chan,
            &mut session,
            &mut worker_factory,
            &mut active,
            &mut compat_last,
            &mut seats_last,
            &mut last_err,
        );

        let waiting_ms = active
            .as_ref()
            .filter(|_| session.phase == SessionPhase::Running)
            .map(|s| s.last_progress_at.elapsed().as_millis() as u64)
            .unwrap_or(0);
        {
            let mut snap = status.lock().unwrap();
            snap.phase = Some(session.phase);
            snap.local_sas_code = session.local_sas_code();
            snap.epoch = session.peer_state.input_epoch;
            snap.delay_frames = session.peer_state.delay_frames;
            snap.assigned_seat = session.assigned_seat;
            snap.seat_owners = session.seat_owners;
            snap.seats_revision = session.seats_revision;
            if !seats_last.is_empty() {
                snap.seats = seats_last.clone();
            }
            snap.compat_report = compat_last.clone();
            snap.probe_summary = probe_last.clone();
            snap.waiting_notice = waiting_ms >= 150;
            snap.stall_warning = waiting_ms >= 2_000;
            snap.telemetry = session.telemetry.clone();
            snap.telemetry.audio_underruns = audio_underruns;
            snap.telemetry.pre_match_probe_p99_us = probe_last.as_ref().map(|p| p.p99_us);
            snap.last_error = last_err.clone();
            if matches!(session.phase, SessionPhase::Desynced { .. }) {
                if let Some(t) = &trace_log {
                    if snap.exported_trace_bytes.is_none() {
                        snap.exported_trace_bytes = Some(Arc::from(t.encode()));
                    }
                }
            } else if !matches!(session.phase, SessionPhase::Ending | SessionPhase::Closing) {
                snap.exported_trace_bytes = None;
            }
        }

        let sleep_ms = if session.phase == SessionPhase::Running || active_probe.is_some() {
            LOOP_POLL_ACTIVE_MS
        } else {
            LOOP_POLL_IDLE_MS
        };
        thread::sleep(Duration::from_millis(sleep_ms));
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_guest_actions(
    actions: Vec<SessionAction>,
    chan: &QuicPeerChannel,
    session: &mut GuestSession,
    worker_factory: &mut WorkerFactory,
    active: &mut Option<ActiveWorkerState>,
    compat_last: &mut Option<CompatibilityReport>,
    seats_last: &mut Vec<SeatAssignment>,
    last_err: &mut Option<String>,
) {
    let mut deferred_guest_acts = Vec::new();
    for act in actions {
        match act {
            SessionAction::Send {
                stream,
                header,
                msg,
                ..
            } => {
                let _ = chan.try_send(stream, header, msg);
            }
            SessionAction::Close { .. } => {
                chan.close(0, b"guest closing");
            }
            SessionAction::Event(ev) => match ev {
                SessionEvent::CompatibilityChecked(rep) => *compat_last = Some(rep),
                SessionEvent::SeatsUpdated { seats, .. } => *seats_last = seats,
                SessionEvent::PrepareMatch {
                    epoch,
                    delay_frames,
                    warmup_frames,
                    checkpoint_interval,
                    seat_owners: _,
                } => {
                    shutdown_active_worker(active);
                    let gate = NetplayFrameGate::new_for_epoch(
                        epoch,
                        delay_frames,
                        checkpoint_interval,
                    );
                    for f in 0..u64::from(delay_frames) {
                        gate.push_commit(epoch, f, [NetplayPortInput::default(); NETPLAY_PORTS]);
                    }
                    match worker_factory(gate.clone()) {
                        Ok(mut worker) => match worker.warmup_and_initial_digest(warmup_frames) {
                            Ok(init) => {
                                worker.set_epoch(epoch);
                                deferred_guest_acts.extend(
                                    session.report_initialized(init.state_sha256, init.sram_sha256),
                                );
                                *active = Some(ActiveWorkerState {
                                    gate,
                                    worker,
                                    next_target_to_sample: u64::from(delay_frames),
                                    last_progress_at: Instant::now(),
                                    in_wait_stall: false,
                                    wait_started_at: None,
                                });
                            }
                            Err(e) => {
                                *last_err = Some(e);
                                worker.end_and_shutdown();
                            }
                        },
                        Err(e) => *last_err = Some(e),
                    }
                }
                SessionEvent::MatchStarted { .. } => {
                    if let Some(st) = active.as_mut() {
                        st.last_progress_at = Instant::now();
                        st.worker.start_gated();
                    }
                }
                SessionEvent::PauseEntered {
                    epoch,
                    barrier_frame,
                } => {
                    if let Some(st) = active.as_ref() {
                        st.gate.enter_pause(epoch, barrier_frame);
                    }
                }
                SessionEvent::PauseSettled { .. } => {
                    if let Some(st) = active.as_mut() {
                        st.worker.set_paused(true);
                        st.worker.clear_ports();
                    }
                }
                SessionEvent::Resumed {
                    prev_epoch,
                    new_epoch,
                    barrier_frame,
                    new_delay,
                } => {
                    if let Some(st) = active.as_mut() {
                        let mut dummy =
                            retrobox_domain::netplay::LocalSampleBuffer::new(new_epoch, new_delay);
                        st.gate.resume_epoch(
                            prev_epoch,
                            new_epoch,
                            barrier_frame,
                            new_delay,
                            &mut dummy,
                        );
                        // 客人状态机可能已提前缓存好新代次先行 Commit，此处一并同步进 FrameGate。
                        for (&f, &(ep, ports)) in &session.peer_state.committed {
                            if ep == new_epoch {
                                st.gate.push_commit(ep, f, ports);
                            }
                        }
                        st.worker.set_epoch(new_epoch);
                        st.worker.set_paused(false);
                        st.next_target_to_sample =
                            (barrier_frame + 1 + i64::from(new_delay)).max(0) as u64;
                        st.last_progress_at = Instant::now();
                        st.in_wait_stall = false;
                        st.wait_started_at = None;
                    }
                }
                SessionEvent::DesyncDetected { checkpoint_frame, .. } => {
                    *last_err = Some(format!("desync at checkpoint frame {checkpoint_frame}"));
                    if let Some(st) = active.as_mut() {
                        st.gate.mark_desync(checkpoint_frame);
                    }
                    shutdown_active_worker(active);
                }
                SessionEvent::StalledDetected { reason }
                | SessionEvent::Ended { reason, .. } => {
                    *last_err = Some(reason);
                    shutdown_active_worker(active);
                }
                SessionEvent::Rejected { reason, .. } => {
                    *last_err = Some(reason);
                }
                _ => {}
            },
        }
    }
    if !deferred_guest_acts.is_empty() {
        dispatch_guest_actions(
            deferred_guest_acts,
            chan,
            session,
            worker_factory,
            active,
            compat_last,
            seats_last,
            last_err,
        );
    }
}

fn hex_to_32(hex: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    let bytes = hex.as_bytes();
    for (i, slot) in out.iter_mut().enumerate() {
        if i * 2 + 1 >= bytes.len() {
            break;
        }
        let nibble = |c: u8| match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => 0,
        };
        *slot = (nibble(bytes[i * 2]) << 4) | nibble(bytes[i * 2 + 1]);
    }
    out
}
