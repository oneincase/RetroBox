//! LAN-B 纯确定性主机/客机会话状态机与 `FrameGate` 桥接器。
//!
//! 覆盖规范与阻塞项闭环：
//! - 阻塞项一：Path A（离线邀请 + `room_id` + 一次性 `seat_token`）与 Path B（手动端点 `AdmitRequest` + 唯一 `conn_id` / SAS 审批 + `AdmitChallenge`）双路准入，双向准入前禁止交换兼容指纹；
//! - 阻塞项二：4 独立单调游标、`Progress` / `ClusterProgress` 独立反馈、检查点 `Digest` 与缺失超时分离；
//! - 阻塞项三：`Pausing(B)` 屏障（`B = -1` 允许起点暂停）、`input_epoch` 跨流隔离与乱序新代次有界缓存（2 秒）、恢复 `B+1..=B+D` 中立填充、正常暂停态保活校验与屏障断线立即退出；
//! - 零 UI/核心依赖：可注入假时钟 `now_ms` 与内存传输实现 100% 确定性测试。

use crate::compat::{compare_fingerprints, CompatibilityReport, SessionFingerprint};
use crate::diagnostics::MatchTelemetry;
use crate::invite::{derive_sas_code, OfflineInvite};
use crate::protocol::{
    MsgType, NetMessage, PauseReason, RejectCode, SeatAssignment, SeatOwner, StreamKind,
    WireHeader,
};
use crate::timeline::{InputIntakeOutcome, TimelineHostCollector};
use rand::RngCore;
use retrobox_domain::netplay::{
    FrameExecutedReport, FrameGate, FrameGateDecision, HostAdmissionGate, InputChainHasher,
    LocalSampleBuffer, LockstepPeerState, NetplayPortInput, NETPLAY_PORTS,
};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};

pub const DEFAULT_HANDSHAKE_TIMEOUT_MS: u64 = 10_000;
pub const DEFAULT_MANUAL_APPROVAL_TIMEOUT_MS: u64 = 180_000;
pub const DEFAULT_LIVENESS_TIMEOUT_MS: u64 = 10_000;
pub const DEFAULT_DIGEST_TIMEOUT_MS: u64 = 5_000;
pub const DEFAULT_EARLY_EPOCH_WAIT_MS: u64 = 2_000;
pub const MAX_UNAUTHENTICATED_CONNS: usize = 8;
pub const MAX_DELAY_FRAMES: u32 = 6;
pub const MAX_CHECKPOINT_INTERVAL: u32 = 600;
pub const MAX_PENDING_DIGESTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionPhase {
    Idle,
    Listening,
    Connecting,
    Authenticating,
    Checking,
    Lobby,
    Preparing,
    Countdown,
    Running,
    Pausing { barrier_frame: i64 },
    Paused { barrier_frame: i64 },
    Stalled,
    Desynced { checkpoint_frame: u64, last_verified_digest: i64 },
    Ending,
    Closing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    ManualApprovalRequested {
        conn_id: u64,
        guest_name: String,
        sas_code: u32,
    },
    Admitted {
        participant_id: u16,
        assigned_seat: u8,
    },
    Rejected {
        code: RejectCode,
        reason: String,
    },
    CompatibilityChecked(CompatibilityReport),
    SeatsUpdated {
        revision: u64,
        seats: Vec<SeatAssignment>,
    },
    PrepareMatch {
        epoch: u64,
        delay_frames: u32,
        warmup_frames: u32,
        checkpoint_interval: u32,
        seat_owners: [SeatOwner; NETPLAY_PORTS],
    },
    MatchStarted {
        epoch: u64,
    },
    PauseEntered {
        epoch: u64,
        barrier_frame: i64,
    },
    PauseSettled {
        epoch: u64,
        barrier_frame: i64,
    },
    Resumed {
        prev_epoch: u64,
        new_epoch: u64,
        barrier_frame: i64,
        new_delay: u32,
    },
    ProgressUpdated {
        epoch: u64,
        local_executed: i64,
        cluster_min_executed: i64,
        last_verified_digest: i64,
    },
    DesyncDetected {
        checkpoint_frame: u64,
        last_verified_digest: i64,
    },
    StalledDetected {
        reason: String,
    },
    Ended {
        final_consistent_frame: i64,
        reason: String,
    },
}

// Keep NetMessage unboxed inside SessionAction so protocol handlers can match directly.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionAction {
    Send {
        conn_id: u64,
        stream: StreamKind,
        header: WireHeader,
        msg: NetMessage,
    },
    Close {
        conn_id: u64,
        reject: Option<(RejectCode, String)>,
    },
    Event(SessionEvent),
}

// ---------------------------------------------------------------------------
// 共享 FrameGate 桥接器：供 emulator actor_loop 消费已提交帧并上报执行进度
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct FrameGateInner {
    peer_state: LockstepPeerState,
    ended: bool,
    waiting_since: Option<std::time::Instant>,
    waits: crate::diagnostics::GateWaitStats,
    executed_reports: VecDeque<FrameExecutedReport>,
}

/// 线程安全联机帧门控适配器：直接实现 `retrobox_domain::netplay::FrameGate`，不持锁阻塞网络。
#[derive(Clone, Debug)]
pub struct NetplayFrameGate {
    wake: crate::CoordinatorWake,
    inner: Arc<Mutex<FrameGateInner>>,
}

// Prepare 与 Commit 分属两条流。初始中立窗口由 Prepare 决定，不能依赖到包顺序。
fn prepared_peer(epoch: u64, delay: u32, interval: u32) -> LockstepPeerState {
    let mut peer = LockstepPeerState::new(delay, interval);
    peer.input_epoch = epoch;
    for frame in 0..u64::from(delay) {
        peer.on_commit(epoch, frame, [NetplayPortInput::default(); NETPLAY_PORTS]);
    }
    peer
}

impl NetplayFrameGate {
    pub(crate) fn bind_coordinator(&self) {
        self.wake.bind();
    }

    pub fn new(delay_frames: u32, checkpoint_interval: u32) -> Self {
        Self::new_for_epoch(1, delay_frames, checkpoint_interval)
    }

    pub fn new_for_epoch(epoch: u64, delay_frames: u32, checkpoint_interval: u32) -> Self {
        let peer_state = prepared_peer(epoch.max(1), delay_frames.min(MAX_DELAY_FRAMES), checkpoint_interval);
        Self {
            wake: Default::default(),
            inner: Arc::new(Mutex::new(FrameGateInner {
                peer_state,
                ended: false,
                waiting_since: None,
                waits: Default::default(),
                executed_reports: VecDeque::new(),
            })),
        }
    }

    pub fn push_commit(
        &self,
        epoch: u64,
        frame: u64,
        ports: [NetplayPortInput; NETPLAY_PORTS],
    ) -> bool {
        self.inner
            .lock()
            .unwrap()
            .peer_state
            .on_commit(epoch, frame, ports)
    }

    pub fn push_cluster_progress(&self, epoch: u64, cluster_min: i64) -> bool {
        self.inner
            .lock()
            .unwrap()
            .peer_state
            .on_cluster_progress(epoch, cluster_min)
    }

    pub fn enter_pause(&self, epoch: u64, barrier_frame: i64) {
        self.inner
            .lock()
            .unwrap()
            .peer_state
            .on_pause_at(epoch, barrier_frame);
    }

    pub fn resume_epoch(
        &self,
        prev_epoch: u64,
        new_epoch: u64,
        barrier_frame: i64,
        new_delay: u32,
        sample_buf: &mut LocalSampleBuffer,
    ) -> bool {
        let mut g = self.inner.lock().unwrap();
        let ok = g.peer_state.on_resume(
            prev_epoch,
            new_epoch,
            barrier_frame,
            new_delay,
            sample_buf,
        );
        if ok {
            g.waiting_since = None;
            for offset in 1..=u64::from(new_delay) {
                let fill_f = (barrier_frame + offset as i64).max(0) as u64;
                g.peer_state.on_commit(
                    new_epoch,
                    fill_f,
                    [NetplayPortInput::default(); NETPLAY_PORTS],
                );
            }
        }
        ok
    }

    pub fn mark_desync(&self, checkpoint_frame: u64) {
        self.inner
            .lock()
            .unwrap()
            .peer_state
            .on_digest_mismatch(checkpoint_frame);
    }

    pub fn is_ended(&self) -> bool {
        self.inner.lock().unwrap().ended
    }

    pub fn end(&self) {
        self.inner.lock().unwrap().ended = true;
    }

    pub fn reset_for_rematch(&self, epoch: u64, delay_frames: u32, checkpoint_interval: u32) {
        let mut g = self.inner.lock().unwrap();
        g.ended = false;
        g.executed_reports.clear();
        g.peer_state = prepared_peer(epoch, delay_frames.min(MAX_DELAY_FRAMES), checkpoint_interval);
    }

    pub(crate) fn metrics(&self) -> (usize, crate::diagnostics::GateWaitStats) {
        let g = self.inner.lock().unwrap();
        (g.peer_state.committed.len(), g.waits)
    }

    pub fn local_executed_frame(&self) -> i64 {
        self.inner.lock().unwrap().peer_state.cursors.local_executed_frame
    }

    pub fn drain_executed_reports(&self) -> Vec<FrameExecutedReport> {
        self.inner
            .lock()
            .unwrap()
            .executed_reports
            .drain(..)
            .collect()
    }
}

impl FrameGate for NetplayFrameGate {
    fn poll_decision(&mut self) -> FrameGateDecision {
        let mut g = self.inner.lock().unwrap();
        if g.ended {
            return FrameGateDecision::End;
        }
        let decision = g.peer_state.poll_next_decision();
        match &decision {
            FrameGateDecision::Waiting => {
                g.waiting_since.get_or_insert_with(std::time::Instant::now);
            }
            FrameGateDecision::Ready { .. } => {
                if let Some(start) = g.waiting_since.take() {
                    let us = start.elapsed().as_micros() as u64;
                    g.waits.record(us);
                }
            }
            _ => g.waiting_since = None,
        }
        decision
    }

    fn wants_checkpoint_digest(&self, frame: u64, input_epoch: u64) -> bool {
        let g = self.inner.lock().unwrap();
        if input_epoch != g.peer_state.input_epoch {
            return false;
        }
        let interval = u64::from(g.peer_state.checkpoint_interval.max(1));
        (frame + 1).is_multiple_of(interval)
    }

    fn on_frame_executed(&mut self, report: FrameExecutedReport) {
        let mut g = self.inner.lock().unwrap();
        g.peer_state.mark_executed(report.frame, report.input_epoch);
        // The session, not the gate, owns network DigestAck tracking.
        g.peer_state.pending_checkpoints.remove(&(report.input_epoch, report.frame));
        g.executed_reports.push_back(report);
        drop(g);
        self.wake.notify();
    }
}

// ---------------------------------------------------------------------------
// 房主状态机（HostSession）
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct InviteTicket {
    expires_ms: u64,
    revoked: bool,
    used: bool,
}

#[derive(Clone, Debug)]
enum HostPeerStage {
    ConnectedUnauth,
    PendingManual {
        guest_name: String,
        sas_code: u32,
        admission_token: Option<[u8; 16]>,
        assigned_seat: u8,
    },
    Admitted {
        participant_id: u16,
        guest_name: String,
        assigned_seat: u8,
        compat_ok: bool,
        ready: bool,
        initialized: bool,
        init_state: [u8; 32],
        init_sram: [u8; 32],
        last_executed_frame: i64,
        paused_acked_barrier: Option<(u64, i64)>,
    },
}

#[derive(Clone, Debug)]
struct HostConn {
    tls_exporter_32: [u8; 32],
    connected_ms: u64,
    last_liveness_ms: u64,
    stage: HostPeerStage,
}

type DigestTriple = ([u8; 32], [u8; 32], [u8; 32]);

#[derive(Clone, Debug)]
struct CheckpointBucket {
    created_ms: u64,
    host_digest: Option<DigestTriple>,
    guest_digests: BTreeMap<u16, DigestTriple>,
}

#[derive(Clone, Debug)]
pub struct HostConfig {
    pub host_name: String,
    pub room_id: [u8; 16],
    pub host_cert_fingerprint: [u8; 32],
    pub fingerprint: SessionFingerprint,
    pub delay_frames: u32,
    pub warmup_frames: u32,
    pub checkpoint_interval: u32,
    pub allow_manual_endpoints: bool,
    pub digest_timeout_ms: u64,
    pub liveness_timeout_ms: u64,
}

pub struct HostSession {
    cfg: HostConfig,
    pub phase: SessionPhase,
    seq: u64,
    epoch: u64,
    seats_revision: u64,
    next_participant_id: u16,
    seat_owners: [SeatOwner; NETPLAY_PORTS],
    host_ready: bool,
    conns: BTreeMap<u64, HostConn>,
    invites: HashMap<[u8; 16], InviteTicket>,
    admission_gate: HostAdmissionGate,
    pub allow_new_joins: bool,
    timeline: TimelineHostCollector,
    pub peer_state: LockstepPeerState,
    pub host_sample_buf: LocalSampleBuffer,
    pub host_input_chain: InputChainHasher,
    host_local_init_digest: Option<(u64, [u8; 32], [u8; 32])>,
    rom_sha256_hex: String,
    pending_digests: BTreeMap<(u64, u64), CheckpointBucket>,
    host_paused_acked: Option<(u64, i64)>,
    pub telemetry: MatchTelemetry,
}

impl HostSession {
    pub fn new(cfg: HostConfig, rom_sha256_hex: impl Into<String>) -> Self {
        let mut seat_owners = [SeatOwner::Empty; NETPLAY_PORTS];
        seat_owners[0] = SeatOwner::Host;
        let delay = cfg.delay_frames.min(MAX_DELAY_FRAMES);
        let ckpt = cfg.checkpoint_interval.clamp(1, MAX_CHECKPOINT_INTERVAL);
        let room_id = cfg.room_id;
        let rom_hex = rom_sha256_hex.into();
        Self {
            cfg,
            phase: SessionPhase::Listening,
            seq: 1,
            epoch: 0,
            seats_revision: 1,
            next_participant_id: 2,
            seat_owners,
            host_ready: false,
            conns: BTreeMap::new(),
            invites: HashMap::new(),
            admission_gate: HostAdmissionGate::new(room_id),
            allow_new_joins: true,
            timeline: TimelineHostCollector::new(1, seat_owners),
            peer_state: LockstepPeerState::new(delay, ckpt),
            host_sample_buf: LocalSampleBuffer::new(1, delay),
            host_input_chain: InputChainHasher::new(&rom_hex, 1),
            host_local_init_digest: None,
            rom_sha256_hex: rom_hex,
            pending_digests: BTreeMap::new(),
            host_paused_acked: None,
            telemetry: MatchTelemetry::default(),
        }
    }

    pub fn room_id(&self) -> [u8; 16] {
        self.cfg.room_id
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn seats_revision(&self) -> u64 {
        self.seats_revision
    }

    pub fn seat_owners(&self) -> [SeatOwner; NETPLAY_PORTS] {
        self.seat_owners
    }

    pub fn host_seat_index(&self) -> Option<u8> {
        self.seat_owners
            .iter()
            .position(|o| *o == SeatOwner::Host)
            .map(|i| i as u8)
    }

    fn next_hdr(&mut self, msg_type: MsgType, epoch: u64) -> WireHeader {
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1).max(1);
        WireHeader {
            major: crate::PROTOCOL_MAJOR,
            msg_type,
            room_id: self.cfg.room_id,
            epoch,
            seq,
        }
    }

    fn send(&mut self, conn_id: u64, msg: NetMessage) -> SessionAction {
        let stream = msg.msg_type().stream_kind();
        let header = self.next_hdr(msg.msg_type(), self.epoch);
        SessionAction::Send {
            conn_id,
            stream,
            header,
            msg,
        }
    }

    fn reject_and_close(
        &mut self,
        conn_id: u64,
        code: RejectCode,
        reason: impl Into<String>,
    ) -> Vec<SessionAction> {
        let reason_str = reason.into();
        let msg = NetMessage::Reject {
            code,
            reason: reason_str.clone(),
        };
        let mut actions = vec![self.send(conn_id, msg)];
        actions.extend(self.on_disconnect(conn_id));
        actions.push(SessionAction::Close {
            conn_id,
            reject: Some((code, reason_str)),
        });
        actions
    }

    pub fn admitted_conn_ids(&self) -> Vec<u64> {
        self.conns
            .iter()
            .filter_map(|(&id, c)| matches!(c.stage, HostPeerStage::Admitted { .. }).then_some(id))
            .collect()
    }

    fn broadcast_admitted(&mut self, msg: NetMessage) -> Vec<SessionAction> {
        self.admitted_conn_ids()
            .into_iter()
            .map(|id| self.send(id, msg.clone()))
            .collect()
    }

    fn free_guest_seat(&self) -> Option<u8> {
        let limit = (self.cfg.fingerprint.max_players as usize).min(NETPLAY_PORTS);
        (0..limit)
            .find(|&idx| self.seat_owners[idx] == SeatOwner::Empty)
            .map(|i| i as u8)
    }

    fn build_seats_message(&self) -> NetMessage {
        let limit = (self.cfg.fingerprint.max_players as usize).min(NETPLAY_PORTS);
        let mut seats = Vec::with_capacity(limit);
        for (idx, &owner) in self.seat_owners[..limit].iter().enumerate() {
            let (display_name, ready) = match owner {
                SeatOwner::Empty => (String::new(), false),
                SeatOwner::Host => (self.cfg.host_name.clone(), self.host_ready),
                SeatOwner::Guest { participant_id } => self
                    .conns
                    .values()
                    .find_map(|c| match &c.stage {
                        HostPeerStage::Admitted {
                            participant_id: pid,
                            guest_name,
                            ready,
                            ..
                        } if *pid == participant_id => Some((guest_name.clone(), *ready)),
                        _ => None,
                    })
                    .unwrap_or_default(),
            };
            seats.push(SeatAssignment {
                seat: idx as u8,
                owner,
                display_name,
                ready,
            });
        }
        NetMessage::Seats {
            revision: self.seats_revision,
            max_players: self.cfg.fingerprint.max_players,
            host_name: self.cfg.host_name.clone(),
            seats,
        }
    }

    pub(crate) fn can_issue_invite(&self, token: [u8; 16]) -> bool {
        self.allow_new_joins && self.free_guest_seat().is_some() && !self.invites.contains_key(&token)
    }

    pub(crate) fn invite_active(&self, token: [u8; 16], now_ms: u64) -> bool {
        self.allow_new_joins && self.free_guest_seat().is_some()
            && self.invites.get(&token).is_some_and(|t| !t.used && !t.revoked && now_ms < t.expires_ms)
    }

    pub(crate) fn prune_expired_invites(&mut self, now_ms: u64) {
        self.invites.retain(|&token, t| {
            if now_ms < t.expires_ms {
                return true;
            }
            self.admission_gate.forget_expired_invite(token);
            false
        });
    }

    pub fn issue_invite(&mut self, token: [u8; 16], expires_ms: u64) {
        self.invites.insert(
            token,
            InviteTicket {
                expires_ms,
                revoked: false,
                used: false,
            },
        );
        self.admission_gate.issue_invite(token);
    }

    pub fn revoke_invite(&mut self, token: [u8; 16]) {
        if let Some(t) = self.invites.get_mut(&token) {
            if !t.used {
                t.revoked = true;
                self.admission_gate.revoke_invite(token);
            }
        }
    }

    pub fn on_connect(
        &mut self,
        conn_id: u64,
        tls_exporter_32: [u8; 32],
        now_ms: u64,
    ) -> Vec<SessionAction> {
        if !self.allow_new_joins || self.phase == SessionPhase::Closing {
            return vec![SessionAction::Close {
                conn_id,
                reject: Some((RejectCode::RoomClosed, "room is closed".into())),
            }];
        }
        let unauth_count = self
            .conns
            .values()
            .filter(|c| !matches!(c.stage, HostPeerStage::Admitted { .. }))
            .count();
        if unauth_count >= MAX_UNAUTHENTICATED_CONNS {
            return vec![SessionAction::Close {
                conn_id,
                reject: Some((RejectCode::BusyLimit, "too many pending connections".into())),
            }];
        }
        self.conns.insert(
            conn_id,
            HostConn {
                tls_exporter_32,
                connected_ms: now_ms,
                last_liveness_ms: now_ms,
                stage: HostPeerStage::ConnectedUnauth,
            },
        );
        Vec::new()
    }

    pub fn pending_manual_connections(&self) -> Vec<(u64, String, u32)> {
        self.conns
            .iter()
            .filter_map(|(&id, c)| match &c.stage {
                HostPeerStage::PendingManual {
                    guest_name,
                    sas_code,
                    ..
                } => Some((id, guest_name.clone(), *sas_code)),
                _ => None,
            })
            .collect()
    }

    /// 房主显式批准指定 `conn_id`（Path B），并发放绑定该连接的 `AdmitChallenge`。
    pub fn approve_manual_connection(&mut self, conn_id: u64) -> Vec<SessionAction> {
        if self.phase == SessionPhase::Closing || !self.allow_new_joins {
            return Vec::new();
        }
        let Some(conn) = self.conns.get(&conn_id) else {
            return Vec::new();
        };
        let HostPeerStage::PendingManual { assigned_seat, .. } = &conn.stage else {
            return Vec::new();
        };
        let seat = *assigned_seat;
        if self.seat_owners[seat as usize] != SeatOwner::Empty {
            return self.reject_and_close(conn_id, RejectCode::BusyLimit, "no free guest seat");
        }
        let mut token = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut token);
        if let Some(c) = self.conns.get_mut(&conn_id) {
            if let HostPeerStage::PendingManual {
                admission_token, ..
            } = &mut c.stage
            {
                *admission_token = Some(token);
            }
        }
        self.admission_gate.approve_connection(conn_id);
        let msg = NetMessage::AdmitChallenge {
            room_id: self.cfg.room_id,
            assigned_seat: seat,
            admission_token: token,
        };
        vec![self.send(conn_id, msg)]
    }

    /// 房主显式拒绝并关闭待审批连接（Path B）。
    pub fn reject_manual_connection(&mut self, conn_id: u64) -> Vec<SessionAction> {
        let Some(conn) = self.conns.get(&conn_id) else {
            return Vec::new();
        };
        if !matches!(conn.stage, HostPeerStage::PendingManual { .. }) {
            return Vec::new();
        }
        self.reject_and_close(
            conn_id,
            RejectCode::ManualApprovalRequired,
            "host rejected manual connection request",
        )
    }

    pub fn set_host_ready(&mut self, ready: bool) -> Vec<SessionAction> {
        self.host_ready = ready;
        let msg = self.build_seats_message();
        let mut actions = self.broadcast_admitted(msg);
        actions.push(self.emit_seats_event());
        actions
    }

    fn emit_seats_event(&self) -> SessionAction {
        let NetMessage::Seats { revision, seats, .. } = self.build_seats_message() else {
            unreachable!();
        };
        SessionAction::Event(SessionEvent::SeatsUpdated { revision, seats })
    }

    pub fn swap_p1_p2_seats(&mut self) -> Vec<SessionAction> {
        if self.cfg.fingerprint.max_players < 2 {
            return Vec::new();
        }
        self.seat_owners.swap(0, 1);
        for (seat_idx, owner) in self.seat_owners.iter().enumerate() {
            if let SeatOwner::Guest { participant_id } = *owner {
                for c in self.conns.values_mut() {
                    if let HostPeerStage::Admitted {
                        participant_id: pid,
                        assigned_seat,
                        ready,
                        ..
                    } = &mut c.stage
                    {
                        if *pid == participant_id {
                            *assigned_seat = seat_idx as u8;
                            *ready = false;
                        }
                    }
                }
            }
        }
        // 规则或座位变更清空全员准备状态（v1.0 §2.1 / §6）。
        self.host_ready = false;
        for c in self.conns.values_mut() {
            if let HostPeerStage::Admitted { ready, .. } = &mut c.stage {
                *ready = false;
            }
        }
        self.seats_revision += 1;
        let msg = self.build_seats_message();
        let mut actions = self.broadcast_admitted(msg);
        actions.push(self.emit_seats_event());
        actions
    }

    /// 当房主与所有已就座客人均为 `compat_ok && ready` 时进入 `Prepare`。
    pub fn start_prepare(&mut self) -> Result<Vec<SessionAction>, &'static str> {
        if !self.host_ready {
            return Err("host is not ready");
        }
        let mut guest_count = 0usize;
        for c in self.conns.values() {
            if let HostPeerStage::Admitted {
                compat_ok,
                ready,
                ..
            } = &c.stage
            {
                if !compat_ok {
                    return Err("guest compatibility check incomplete");
                }
                if !ready {
                    return Err("guest is not ready");
                }
                guest_count += 1;
            }
        }
        if guest_count == 0 {
            return Err("at least one guest must be admitted");
        }

        self.epoch = self.epoch.saturating_add(1).max(1);
        self.cfg.delay_frames = self.cfg.delay_frames.min(MAX_DELAY_FRAMES);
        self.cfg.checkpoint_interval = self.cfg.checkpoint_interval.clamp(1, MAX_CHECKPOINT_INTERVAL);
        self.allow_new_joins = false;
        self.phase = SessionPhase::Preparing;
        self.pending_digests.clear();
        self.host_paused_acked = None;
        self.host_local_init_digest = None;
        self.telemetry.reset_for_new_match();
        self.timeline = TimelineHostCollector::new(self.epoch, self.seat_owners);
        self.peer_state = prepared_peer(self.epoch, self.cfg.delay_frames, self.cfg.checkpoint_interval);
        self.host_sample_buf = LocalSampleBuffer::new(self.epoch, self.cfg.delay_frames);
        self.host_input_chain = InputChainHasher::new(&self.rom_sha256_hex, self.epoch);

        self.timeline.reset_epoch(self.epoch, u64::from(self.cfg.delay_frames));

        for c in self.conns.values_mut() {
            if let HostPeerStage::Admitted {
                initialized,
                last_executed_frame,
                paused_acked_barrier,
                ..
            } = &mut c.stage
            {
                *initialized = false;
                *last_executed_frame = -1;
                *paused_acked_barrier = None;
            }
        }

        let prep = NetMessage::Prepare {
            epoch: self.epoch,
            delay_frames: self.cfg.delay_frames,
            fps_milli: self.cfg.fingerprint.fps_milli,
            warmup_frames: self.cfg.warmup_frames,
            checkpoint_interval: self.cfg.checkpoint_interval.max(1),
            seat_owners: self.seat_owners,
        };
        let mut actions = self.broadcast_admitted(prep);
        for f in 0..u64::from(self.cfg.delay_frames) {
            let commit = NetMessage::Commit {
                epoch: self.epoch,
                frame: f,
                ports: [NetplayPortInput::default(); NETPLAY_PORTS],
            };
            actions.extend(self.broadcast_admitted(commit));
        }
        actions.push(SessionAction::Event(SessionEvent::PrepareMatch {
            epoch: self.epoch,
            delay_frames: self.cfg.delay_frames,
            warmup_frames: self.cfg.warmup_frames,
            checkpoint_interval: self.cfg.checkpoint_interval.max(1),
            seat_owners: self.seat_owners,
        }));
        Ok(actions)
    }

    pub fn on_local_initialized(
        &mut self,
        state_sha256: [u8; 32],
        sram_sha256: [u8; 32],
    ) -> Vec<SessionAction> {
        if self.phase != SessionPhase::Preparing {
            return Vec::new();
        }
        self.host_local_init_digest = Some((self.epoch, state_sha256, sram_sha256));
        self.try_finalize_prepare()
    }

    fn try_finalize_prepare(&mut self) -> Vec<SessionAction> {
        let Some((init_epoch, host_st, host_sr)) = self.host_local_init_digest else {
            return Vec::new();
        };
        if init_epoch != self.epoch {
            return Vec::new();
        }
        let mut all_ready = true;
        for c in self.conns.values() {
            if let HostPeerStage::Admitted {
                initialized,
                init_state,
                init_sram,
                ..
            } = &c.stage
            {
                if !initialized {
                    all_ready = false;
                    break;
                }
                if *init_state != host_st || *init_sram != host_sr {
                    self.telemetry.initial_digest_mismatch = true;
                    self.phase = SessionPhase::Desynced {
                        checkpoint_frame: 0,
                        last_verified_digest: -1,
                    };
                    let mut out = self.broadcast_admitted(NetMessage::Desync {
                        epoch: self.epoch,
                        checkpoint_frame: 0,
                        last_verified_digest_frame: -1,
                    });
                    out.push(SessionAction::Event(SessionEvent::DesyncDetected {
                        checkpoint_frame: 0,
                        last_verified_digest: -1,
                    }));
                    return out;
                }
            }
        }
        if !all_ready {
            return Vec::new();
        }
        self.phase = SessionPhase::Running;
        let mut actions = self.broadcast_admitted(NetMessage::Start {
            epoch: self.epoch,
            countdown_ms: 0,
        });
        actions.push(SessionAction::Event(SessionEvent::MatchStarted {
            epoch: self.epoch,
        }));
        actions
    }

    pub fn submit_local_input(
        &mut self,
        target_frame: u64,
        port_input: NetplayPortInput,
    ) -> Vec<SessionAction> {
        if self.phase != SessionPhase::Running {
            return Vec::new();
        }
        let Some(seat) = self.host_seat_index() else {
            return Vec::new();
        };
        let min_exec = self.peer_state.cursors.cluster_min_executed_frame;
        match self.timeline.push_input(
            self.epoch,
            target_frame,
            seat,
            SeatOwner::Host,
            port_input,
            min_exec,
        ) {
            InputIntakeOutcome::ConflictFrozen { frame, .. } => {
                self.freeze_desync(frame);
                return self.emit_desync_actions(frame);
            }
            InputIntakeOutcome::Accepted | InputIntakeOutcome::DuplicateIdempotent => {}
            _ => return Vec::new(),
        }
        self.drain_and_broadcast_commits()
    }

    fn drain_and_broadcast_commits(&mut self) -> Vec<SessionAction> {
        if !matches!(self.phase, SessionPhase::Running) {
            return Vec::new();
        }
        let ready = self.timeline.drain_ready_commits();
        let mut actions = Vec::new();
        let epoch = self.epoch;
        for (f, ports) in ready {
            let _ = self.peer_state.on_commit(epoch, f, ports);
            actions.extend(self.broadcast_admitted(NetMessage::Commit {
                epoch,
                frame: f,
                ports,
            }));
        }
        actions
    }

    pub fn on_local_executed(&mut self, frame: u64, epoch: u64) -> Vec<SessionAction> {
        if epoch != self.epoch {
            return Vec::new();
        }
        let Some(&(_, ports)) = self.peer_state.committed.get(&frame).filter(|(ep, _)| *ep == epoch) else {
            let reason = "executed frame missing Commit";
            let mut actions = self.close_room(reason);
            actions.push(SessionAction::Event(SessionEvent::Ended {
                final_consistent_frame: self.peer_state.cursors.last_verified_digest_frame,
                reason: reason.into(),
            }));
            return actions;
        };
        self.host_input_chain.advance(frame, epoch, &ports);
        self.host_sample_buf.retire_executed(epoch, frame);
        self.peer_state.mark_executed(frame, epoch);
        self.telemetry.local_executed_frame = self.peer_state.cursors.local_executed_frame;
        let mut actions = self.recompute_cluster_min_executed();
        if matches!(self.phase, SessionPhase::Pausing { .. }) {
            actions.extend(self.try_settle_pause());
        }
        actions
    }

    pub fn submit_local_digest(
        &mut self,
        checkpoint_frame: u64,
        state_sha256: [u8; 32],
        sram_sha256: [u8; 32],
        now_ms: u64,
    ) -> Vec<SessionAction> {
        let key = (self.epoch, checkpoint_frame);
        let chain = self.host_input_chain.current_hash();
        let bucket = self
            .pending_digests
            .entry(key)
            .or_insert_with(|| CheckpointBucket {
                created_ms: now_ms,
                host_digest: None,
                guest_digests: BTreeMap::new(),
            });
        bucket.host_digest = Some((chain, state_sha256, sram_sha256));
        self.evaluate_digest_bucket(self.epoch, checkpoint_frame)
    }

    fn evaluate_digest_bucket(&mut self, epoch: u64, checkpoint_frame: u64) -> Vec<SessionAction> {
        let expected_guests: Vec<u16> = self
            .conns
            .values()
            .filter_map(|c| match &c.stage {
                HostPeerStage::Admitted { participant_id, .. } => Some(*participant_id),
                _ => None,
            })
            .collect();
        let Some(bucket) = self.pending_digests.get(&(epoch, checkpoint_frame)) else {
            return Vec::new();
        };
        let Some(host_d) = bucket.host_digest else {
            return Vec::new();
        };
        // Check early mismatch against any submitted guest immediately.
        for (&pid, gd) in &bucket.guest_digests {
            let _ = pid;
            if *gd != host_d {
                self.pending_digests.remove(&(epoch, checkpoint_frame));
                self.freeze_desync(checkpoint_frame);
                return self.emit_desync_actions(checkpoint_frame);
            }
        }
        if !expected_guests
            .iter()
            .all(|pid| bucket.guest_digests.contains_key(pid))
        {
            return Vec::new();
        }
        self.pending_digests.remove(&(epoch, checkpoint_frame));
        self.peer_state.on_digest_ack(epoch, checkpoint_frame);
        self.telemetry.last_verified_digest_frame = self.peer_state.cursors.last_verified_digest_frame;
        let mut actions = self.broadcast_admitted(NetMessage::DigestAck {
            epoch,
            last_verified_digest_frame: self.peer_state.cursors.last_verified_digest_frame,
        });
        actions.push(SessionAction::Event(SessionEvent::ProgressUpdated {
            epoch,
            local_executed: self.peer_state.cursors.local_executed_frame,
            cluster_min_executed: self.peer_state.cursors.cluster_min_executed_frame,
            last_verified_digest: self.peer_state.cursors.last_verified_digest_frame,
        }));
        actions
    }

    fn freeze_desync(&mut self, checkpoint_frame: u64) {
        self.timeline.conflict_frozen = true;
        self.peer_state.on_digest_mismatch(checkpoint_frame);
        self.telemetry
            .first_failed_digest_frame
            .get_or_insert(checkpoint_frame);
        self.phase = SessionPhase::Desynced {
            checkpoint_frame,
            last_verified_digest: self.peer_state.cursors.last_verified_digest_frame,
        };
    }

    fn emit_desync_actions(&mut self, checkpoint_frame: u64) -> Vec<SessionAction> {
        let last_ok = self.peer_state.cursors.last_verified_digest_frame;
        let mut out = self.broadcast_admitted(NetMessage::Desync {
            epoch: self.epoch,
            checkpoint_frame,
            last_verified_digest_frame: last_ok,
        });
        out.push(SessionAction::Event(SessionEvent::DesyncDetected {
            checkpoint_frame,
            last_verified_digest: last_ok,
        }));
        out
    }

    fn recompute_cluster_min_executed(&mut self) -> Vec<SessionAction> {
        let mut min_f = self.peer_state.cursors.local_executed_frame;
        for c in self.conns.values() {
            if let HostPeerStage::Admitted {
                last_executed_frame,
                ..
            } = &c.stage
            {
                min_f = min_f.min(*last_executed_frame);
            }
        }
        if min_f > self.peer_state.cursors.cluster_min_executed_frame {
            self.peer_state.on_cluster_progress(self.epoch, min_f);
            self.telemetry.cluster_min_executed_frame = min_f;
            let mut actions = self.broadcast_admitted(NetMessage::ClusterProgress {
                epoch: self.epoch,
                cluster_min_executed_frame: min_f,
            });
            actions.push(SessionAction::Event(SessionEvent::ProgressUpdated {
                epoch: self.epoch,
                local_executed: self.peer_state.cursors.local_executed_frame,
                cluster_min_executed: min_f,
                last_verified_digest: self.peer_state.cursors.last_verified_digest_frame,
            }));
            return actions;
        }
        Vec::new()
    }

    /// 房主请求进入暂停屏障 `Pausing(B)`（`B = next_commit_frame - 1`；开局无提交时 `B = -1`）。
    pub fn request_pause(&mut self, reason: PauseReason) -> Vec<SessionAction> {
        if !matches!(self.phase, SessionPhase::Running) {
            return Vec::new();
        }
        let barrier = self.timeline.next_commit_frame as i64 - 1;
        self.phase = SessionPhase::Pausing {
            barrier_frame: barrier,
        };
        self.host_paused_acked = None;
        for c in self.conns.values_mut() {
            if let HostPeerStage::Admitted {
                paused_acked_barrier,
                ..
            } = &mut c.stage
            {
                *paused_acked_barrier = None;
            }
        }
        self.peer_state.on_pause_at(self.epoch, barrier);
        if barrier < 0 || self.peer_state.cursors.local_executed_frame >= barrier {
            self.host_paused_acked = Some((self.epoch, barrier));
        }
        let mut actions = self.broadcast_admitted(NetMessage::PauseAt {
            epoch: self.epoch,
            barrier_frame: barrier,
            reason,
        });
        actions.push(SessionAction::Event(SessionEvent::PauseEntered {
            epoch: self.epoch,
            barrier_frame: barrier,
        }));
        actions.extend(self.try_settle_pause());
        actions
    }

    fn try_settle_pause(&mut self) -> Vec<SessionAction> {
        let SessionPhase::Pausing { barrier_frame } = self.phase else {
            return Vec::new();
        };
        if barrier_frame < 0 || self.peer_state.cursors.local_executed_frame >= barrier_frame {
            self.host_paused_acked = Some((self.epoch, barrier_frame));
        }
        if self.host_paused_acked != Some((self.epoch, barrier_frame)) {
            return Vec::new();
        }
        let all_guests = self.conns.values().all(|c| match &c.stage {
            HostPeerStage::Admitted {
                paused_acked_barrier,
                ..
            } => *paused_acked_barrier == Some((self.epoch, barrier_frame)),
            _ => true,
        });
        if !all_guests {
            return Vec::new();
        }
        self.phase = SessionPhase::Paused { barrier_frame };
        let mut actions = self.broadcast_admitted(NetMessage::PauseSettled {
            epoch: self.epoch,
            barrier_frame,
        });
        actions.push(SessionAction::Event(SessionEvent::PauseSettled {
            epoch: self.epoch,
            barrier_frame,
        }));
        actions
    }

    pub fn request_resume(&mut self, new_delay: u32) -> Result<Vec<SessionAction>, &'static str> {
        if new_delay > MAX_DELAY_FRAMES {
            return Err("delay_frames exceeds maximum");
        }
        let SessionPhase::Paused { barrier_frame } = self.phase else {
            return Err("not in Paused phase");
        };
        let prev_epoch = self.epoch;
        let new_epoch = prev_epoch + 1;
        let mut actions = Vec::new();
        if !self.peer_state.on_resume(
            prev_epoch,
            new_epoch,
            barrier_frame,
            new_delay,
            &mut self.host_sample_buf,
        ) {
            return Err("lockstep state failed to resume");
        }
        self.epoch = new_epoch;
        self.cfg.delay_frames = new_delay;
        self.phase = SessionPhase::Running;
        let first_real_frame = (barrier_frame + 1 + i64::from(new_delay)).max(0) as u64;
        self.timeline.reset_epoch(new_epoch, first_real_frame);

        actions.extend(self.broadcast_admitted(NetMessage::Resume {
            prev_epoch,
            new_epoch,
            barrier_frame,
            new_delay,
            start_delay_ms: 0,
        }));
        // 为 B+1..=B+D 中立填充生成确定性 Commit，更新 peer_state（输入链将在实际执行帧时同步推进）。
        for off in 1..=u64::from(new_delay) {
            let f = (barrier_frame + off as i64).max(0) as u64;
            let neutral = [NetplayPortInput::default(); NETPLAY_PORTS];
            let _ = self.peer_state.on_commit(new_epoch, f, neutral);
            actions.extend(self.broadcast_admitted(NetMessage::Commit {
                epoch: new_epoch,
                frame: f,
                ports: neutral,
            }));
        }
        actions.push(SessionAction::Event(SessionEvent::Resumed {
            prev_epoch,
            new_epoch,
            barrier_frame,
            new_delay,
        }));
        Ok(actions)
    }

    pub fn on_disconnect(&mut self, conn_id: u64) -> Vec<SessionAction> {
        let Some(removed) = self.conns.remove(&conn_id) else {
            return Vec::new();
        };
        self.admission_gate.forget_connection(conn_id);
        let was_admitted = matches!(removed.stage, HostPeerStage::Admitted { .. });
        if !was_admitted {
            return Vec::new();
        }
        let mut actions = Vec::new();
        if matches!(self.phase, SessionPhase::Pausing { .. }) {
            // `Pausing(B)` 期间断线绝不无限等屏障，立即退出。
            self.peer_state.on_barrier_peer_disconnected();
            self.phase = SessionPhase::Ending;
            actions.extend(self.broadcast_admitted(NetMessage::End {
                final_consistent_frame: self.peer_state.cursors.last_verified_digest_frame,
                reason: "peer disconnected during pause barrier".into(),
            }));
            actions.push(SessionAction::Event(SessionEvent::Ended {
                final_consistent_frame: self.peer_state.cursors.last_verified_digest_frame,
                reason: "peer disconnected during pause barrier".into(),
            }));
            return actions;
        }
        if matches!(self.phase, SessionPhase::Running | SessionPhase::Paused { .. } | SessionPhase::Preparing) {
            self.phase = SessionPhase::Ending;
            actions.extend(self.broadcast_admitted(NetMessage::End {
                final_consistent_frame: self.peer_state.cursors.last_verified_digest_frame,
                reason: "guest disconnected".into(),
            }));
            actions.push(SessionAction::Event(SessionEvent::Ended {
                final_consistent_frame: self.peer_state.cursors.last_verified_digest_frame,
                reason: "guest disconnected".into(),
            }));
        } else {
            if let HostPeerStage::Admitted { participant_id, .. } = removed.stage {
                for o in &mut self.seat_owners {
                    if *o == (SeatOwner::Guest { participant_id }) {
                        *o = SeatOwner::Empty;
                    }
                }
                if self.epoch == 0 && self.admitted_conn_ids().is_empty() {
                    self.phase = SessionPhase::Listening;
                    self.host_ready = false;
                }
                self.seats_revision += 1;
                let msg = self.build_seats_message();
                actions.extend(self.broadcast_admitted(msg));
                actions.push(self.emit_seats_event());
            }
        }
        actions
    }

    pub fn tick(&mut self, now_ms: u64) -> Vec<SessionAction> {
        let mut actions = Vec::new();
        let expired_unauth: Vec<u64> = self
            .conns
            .iter()
            .filter_map(|(&id, c)| {
                let limit_ms = match c.stage {
                    HostPeerStage::ConnectedUnauth => DEFAULT_HANDSHAKE_TIMEOUT_MS,
                    HostPeerStage::PendingManual { .. } => DEFAULT_MANUAL_APPROVAL_TIMEOUT_MS,
                    HostPeerStage::Admitted { .. } => return None,
                };
                (now_ms.saturating_sub(c.connected_ms) >= limit_ms).then_some(id)
            })
            .collect();
        for id in expired_unauth {
            actions.extend(self.reject_and_close(id, RejectCode::InvalidState, "handshake timeout"));
        }

        if matches!(self.phase, SessionPhase::Running | SessionPhase::Pausing { .. }) {
            let timed_out_digest = self
                .pending_digests
                .values()
                .any(|b| now_ms.saturating_sub(b.created_ms) > self.cfg.digest_timeout_ms);
            if timed_out_digest {
                self.peer_state.on_digest_timeout();
                self.phase = SessionPhase::Stalled;
                let reason = "checkpoint digest timeout".to_owned();
                actions.extend(self.broadcast_admitted(NetMessage::End {
                    final_consistent_frame: self.peer_state.cursors.last_verified_digest_frame,
                    reason: reason.clone(),
                }));
                actions.push(SessionAction::Event(SessionEvent::StalledDetected { reason }));
                return actions;
            }
        }

        // Liveness check for admitted guests (applies strictly to link liveness in BOTH Running and Paused).
        if matches!(
            self.phase,
            SessionPhase::Running | SessionPhase::Paused { .. } | SessionPhase::Pausing { .. }
        ) {
            let dead: Vec<u64> = self
                .conns
                .iter()
                .filter_map(|(&id, c)| {
                    (matches!(c.stage, HostPeerStage::Admitted { .. })
                        && now_ms.saturating_sub(c.last_liveness_ms) > self.cfg.liveness_timeout_ms)
                        .then_some(id)
                })
                .collect();
            for id in dead {
                actions.extend(self.on_disconnect(id));
                actions.push(SessionAction::Close {
                    conn_id: id,
                    reject: None,
                });
            }
        }

        actions
    }

    pub fn close_room(&mut self, reason: &str) -> Vec<SessionAction> {
        self.phase = SessionPhase::Closing;
        self.allow_new_joins = false;
        self.invites.clear();
        self.admission_gate = HostAdmissionGate::new(self.cfg.room_id);
        let mut actions = self.broadcast_admitted(NetMessage::End {
            final_consistent_frame: self.peer_state.cursors.last_verified_digest_frame,
            reason: reason.to_owned(),
        });
        let ids: Vec<u64> = self.conns.keys().copied().collect();
        self.conns.clear();
        for id in ids {
            actions.push(SessionAction::Close {
                conn_id: id,
                reject: None,
            });
        }
        actions
    }

    pub fn on_message(
        &mut self,
        conn_id: u64,
        hdr: WireHeader,
        msg: NetMessage,
        now_ms: u64,
    ) -> Vec<SessionAction> {
        if let Some(c) = self.conns.get_mut(&conn_id) {
            c.last_liveness_ms = now_ms;
        } else {
            return vec![SessionAction::Close {
                conn_id,
                reject: Some((RejectCode::InvalidState, "unknown connection".into())),
            }];
        }

        if let NetMessage::Ping {
            ping_id,
            sent_mono_us,
            probe_frame: _,
        } = msg
        {
            return vec![self.send(
                conn_id,
                NetMessage::Pong {
                    ping_id,
                    echoed_mono_us: sent_mono_us,
                    host_processing_us: 0,
                },
            )];
        }

        match msg {
            NetMessage::AdmitRequest {
                guest_display_name,
                client_pub_ephemeral,
                connection_nonce,
            } => {
                if !self.cfg.allow_manual_endpoints || !self.allow_new_joins {
                    return self.reject_and_close(
                        conn_id,
                        RejectCode::ManualApprovalRequired,
                        "manual join disabled or room not accepting joins",
                    );
                }
                let conn = self.conns.get(&conn_id).unwrap();
                if !matches!(conn.stage, HostPeerStage::ConnectedUnauth) {
                    return self.reject_and_close(conn_id, RejectCode::InvalidState, "duplicate admit request");
                }
                let Some(seat) = self.free_guest_seat() else {
                    return self.reject_and_close(conn_id, RejectCode::BusyLimit, "no free seat");
                };
                let sas_code = derive_sas_code(
                    &conn.tls_exporter_32,
                    &connection_nonce,
                    &client_pub_ephemeral,
                    &self.cfg.host_cert_fingerprint,
                );
                self.admission_gate
                    .submit_manual_request(conn_id, &guest_display_name, u64::from(sas_code));
                self.conns.get_mut(&conn_id).unwrap().stage = HostPeerStage::PendingManual {
                    guest_name: guest_display_name.clone(),
                    sas_code,
                    admission_token: None,
                    assigned_seat: seat,
                };
                vec![SessionAction::Event(SessionEvent::ManualApprovalRequested {
                    conn_id,
                    guest_name: guest_display_name,
                    sas_code,
                })]
            }
            NetMessage::Hello {
                room_id,
                auth_token,
                guest_display_name,
                guest_nonce: _,
                has_invite,
            } => {
                if room_id != self.cfg.room_id || !self.allow_new_joins || self.phase == SessionPhase::Closing {
                    return self.reject_and_close(conn_id, RejectCode::RoomClosed, "invalid or closed room");
                }
                let current_stage = self.conns.get(&conn_id).unwrap().stage.clone();
                let (assigned_seat, final_name) = if has_invite {
                    if !matches!(current_stage, HostPeerStage::ConnectedUnauth) {
                        return self.reject_and_close(conn_id, RejectCode::InvalidState, "unexpected Hello");
                    }
                    let Some(ticket) = self.invites.get_mut(&auth_token) else {
                        return self.reject_and_close(conn_id, RejectCode::InvalidInvite, "unknown invite token");
                    };
                    if ticket.revoked {
                        return self.reject_and_close(conn_id, RejectCode::RevokedInvite, "invite revoked");
                    }
                    if ticket.used {
                        return self.reject_and_close(conn_id, RejectCode::ReusedInvite, "invite already redeemed");
                    }
                    if now_ms >= ticket.expires_ms {
                        return self.reject_and_close(conn_id, RejectCode::ExpiredInvite, "invite expired");
                    }
                    let stage_check = self.admission_gate.admit_with_invite(room_id, auth_token, false);
                    if stage_check != retrobox_domain::netplay::AdmissionStage::Checking {
                        return self.reject_and_close(conn_id, RejectCode::InvalidInvite, "admission gate rejected");
                    }
                    ticket.used = true;
                    let Some(seat) = self.free_guest_seat() else {
                        return self.reject_and_close(conn_id, RejectCode::BusyLimit, "no free seat");
                    };
                    (seat, guest_display_name)
                } else {
                    match current_stage {
                        HostPeerStage::PendingManual {
                            guest_name,
                            admission_token: Some(expected),
                            assigned_seat,
                            ..
                        } if expected == auth_token => {
                            if self.seat_owners[assigned_seat as usize] != SeatOwner::Empty {
                                return self.reject_and_close(conn_id, RejectCode::BusyLimit, "seat occupied");
                            }
                            (assigned_seat, guest_name)
                        }
                        HostPeerStage::PendingManual {
                            admission_token: None,
                            ..
                        } => {
                            return self.reject_and_close(
                                conn_id,
                                RejectCode::ManualApprovalRequired,
                                "host approval not granted yet",
                            );
                        }
                        _ => {
                            return self.reject_and_close(conn_id, RejectCode::InvalidInvite, "invalid admission token");
                        }
                    }
                };

                let pid = self.next_participant_id;
                self.next_participant_id = self.next_participant_id.saturating_add(1);
                self.seat_owners[assigned_seat as usize] = SeatOwner::Guest { participant_id: pid };
                self.conns.get_mut(&conn_id).unwrap().stage = HostPeerStage::Admitted {
                    participant_id: pid,
                    guest_name: final_name,
                    assigned_seat,
                    compat_ok: false,
                    ready: false,
                    initialized: false,
                    init_state: [0; 32],
                    init_sram: [0; 32],
                    last_executed_frame: -1,
                    paused_acked_barrier: None,
                };
                if matches!(self.phase, SessionPhase::Listening) {
                    self.phase = SessionPhase::Checking;
                }
                let mut actions = vec![self.send(
                    conn_id,
                    NetMessage::Admit {
                        participant_id: pid,
                        assigned_seat,
                        host_display_name: self.cfg.host_name.clone(),
                    },
                )];
                // Only an admitted peer may learn the required game. Zero seats denotes a host offer.
                actions.push(self.send(conn_id, NetMessage::Compatibility {
                    fingerprint: self.cfg.fingerprint.clone(),
                    requested_seats: 0,
                }));
                self.seats_revision += 1;
                let seats_msg = self.build_seats_message();
                actions.extend(self.broadcast_admitted(seats_msg));
                actions.push(SessionAction::Event(SessionEvent::Admitted {
                    participant_id: pid,
                    assigned_seat,
                }));
                actions.push(self.emit_seats_event());
                actions
            }
            other => {
                // 双向准入完成前严禁接受 Compatibility、Ready、Input 或任何局内控制消息！
                if hdr.room_id != self.cfg.room_id {
                    return self.reject_and_close(conn_id, RejectCode::RoomClosed, "wrong room_id");
                }
                let Some((pid, seat, compat_ok)) = (match &self.conns.get(&conn_id).unwrap().stage {
                    HostPeerStage::Admitted {
                        participant_id,
                        assigned_seat,
                        compat_ok,
                        ..
                    } => Some((*participant_id, *assigned_seat, *compat_ok)),
                    _ => None,
                }) else {
                    return self.reject_and_close(
                        conn_id,
                        RejectCode::InvalidState,
                        "message rejected before mutual admission completes",
                    );
                };

                match other {
                    NetMessage::Compatibility {
                        fingerprint,
                        requested_seats: _,
                    } => {
                        let rep = compare_fingerprints(&self.cfg.fingerprint, &fingerprint);
                        if let Some(c) = self.conns.get_mut(&conn_id) {
                            if let HostPeerStage::Admitted {
                                compat_ok,
                                ready,
                                ..
                            } = &mut c.stage
                            {
                                *compat_ok = rep.compatible;
                                if !rep.compatible {
                                    *ready = false;
                                }
                            }
                        }
                        if rep.compatible && matches!(self.phase, SessionPhase::Checking) {
                            self.phase = SessionPhase::Lobby;
                        }
                        let mut actions = vec![self.send(
                            conn_id,
                            NetMessage::CompatibilityResult {
                                compatible: rep.compatible,
                                matched_profile_id: rep.matched_profile_id.clone(),
                                diff_fields: rep.diff_fields.clone(),
                            },
                        )];
                        if !rep.compatible {
                            actions.push(self.send(
                                conn_id,
                                NetMessage::Reject {
                                    code: RejectCode::IncompatibleContent,
                                    reason: "compatibility check failed".into(),
                                },
                            ));
                        }
                        actions.push(SessionAction::Event(SessionEvent::CompatibilityChecked(rep)));
                        actions
                    }
                    NetMessage::Ready { revision, ready } => {
                        if !compat_ok || revision != self.seats_revision {
                            return Vec::new();
                        }
                        if let Some(c) = self.conns.get_mut(&conn_id) {
                            if let HostPeerStage::Admitted { ready: r, .. } = &mut c.stage {
                                *r = ready;
                            }
                        }
                        let msg = self.build_seats_message();
                        let mut actions = self.broadcast_admitted(msg);
                        actions.push(self.emit_seats_event());
                        actions
                    }
                    NetMessage::Initialized {
                        epoch,
                        state_sha256,
                        sram_sha256,
                    } => {
                        if self.phase != SessionPhase::Preparing || epoch != self.epoch {
                            return Vec::new();
                        }
                        if let Some(c) = self.conns.get_mut(&conn_id) {
                            if let HostPeerStage::Admitted {
                                initialized,
                                init_state,
                                init_sram,
                                ..
                            } = &mut c.stage
                            {
                                *initialized = true;
                                *init_state = state_sha256;
                                *init_sram = sram_sha256;
                            }
                        }
                        self.try_finalize_prepare()
                    }
                    NetMessage::Input {
                        epoch,
                        target_frame,
                        seat: claimed_seat,
                        port_input,
                    } => {
                        if self.phase != SessionPhase::Running {
                            return Vec::new();
                        }
                        if claimed_seat != seat {
                            return self.reject_and_close(
                                conn_id,
                                RejectCode::UnauthorizedSeat,
                                "guest wrote unauthorized seat",
                            );
                        }
                        let min_exec = self.peer_state.cursors.cluster_min_executed_frame;
                        match self.timeline.push_input(
                            epoch,
                            target_frame,
                            seat,
                            SeatOwner::Guest { participant_id: pid },
                            port_input,
                            min_exec,
                        ) {
                            InputIntakeOutcome::ConflictFrozen { frame, .. } => {
                                self.freeze_desync(frame);
                                return self.emit_desync_actions(frame);
                            }
                            InputIntakeOutcome::UnauthorizedSeat { .. } => {
                                return self.reject_and_close(
                                    conn_id,
                                    RejectCode::UnauthorizedSeat,
                                    "unauthorized seat",
                                );
                            }
                            InputIntakeOutcome::Accepted
                            | InputIntakeOutcome::DuplicateIdempotent => {}
                            _ => return Vec::new(),
                        }
                        self.drain_and_broadcast_commits()
                    }
                    NetMessage::Progress {
                        epoch,
                        local_executed_frame,
                    } => {
                        if epoch != self.epoch {
                            return Vec::new();
                        }
                        if let Some(c) = self.conns.get_mut(&conn_id) {
                            if let HostPeerStage::Admitted {
                                last_executed_frame,
                                ..
                            } = &mut c.stage
                            {
                                if local_executed_frame > *last_executed_frame {
                                    *last_executed_frame = local_executed_frame;
                                }
                            }
                        }
                        self.recompute_cluster_min_executed()
                    }
                    NetMessage::Digest {
                        epoch,
                        checkpoint_frame,
                        input_chain_sha256,
                        state_sha256,
                        sram_sha256,
                    } => {
                        let ckpt_interval = u64::from(self.cfg.checkpoint_interval.max(1));
                        let max_future_frame = (self.peer_state.cursors.local_executed_frame.max(0) as u64)
                            .saturating_add(ckpt_interval.saturating_mul(4));
                        let valid_epoch = epoch == self.epoch
                            || self.peer_state.pending_checkpoints.contains(&(epoch, checkpoint_frame));
                        let valid_phase = matches!(
                            self.phase,
                            SessionPhase::Running | SessionPhase::Pausing { .. } | SessionPhase::Paused { .. }
                        );
                        let valid_ckpt = (checkpoint_frame + 1).is_multiple_of(ckpt_interval)
                            && (checkpoint_frame as i64) > self.peer_state.cursors.last_verified_digest_frame
                            && checkpoint_frame <= max_future_frame;
                        let key = (epoch, checkpoint_frame);
                        let has_capacity = self.pending_digests.contains_key(&key)
                            || self.pending_digests.len() < MAX_PENDING_DIGESTS;
                        if !(valid_phase && valid_epoch && valid_ckpt && has_capacity) {
                            return Vec::new();
                        }
                        let bucket = self
                            .pending_digests
                            .entry(key)
                            .or_insert_with(|| CheckpointBucket {
                                created_ms: now_ms,
                                host_digest: None,
                                guest_digests: BTreeMap::new(),
                            });
                        bucket
                            .guest_digests
                            .insert(pid, (input_chain_sha256, state_sha256, sram_sha256));
                        self.evaluate_digest_bucket(epoch, checkpoint_frame)
                    }
                    NetMessage::Paused {
                        epoch,
                        barrier_frame,
                    } => {
                        if epoch != self.epoch {
                            return Vec::new();
                        }
                        if let Some(c) = self.conns.get_mut(&conn_id) {
                            if let HostPeerStage::Admitted {
                                paused_acked_barrier,
                                ..
                            } = &mut c.stage
                            {
                                *paused_acked_barrier = Some((epoch, barrier_frame));
                            }
                        }
                        self.try_settle_pause()
                    }
                    NetMessage::PauseAt { reason, .. } => {
                        if matches!(self.phase, SessionPhase::Running) {
                            self.request_pause(reason)
                        } else {
                            Vec::new()
                        }
                    }
                    NetMessage::Resume { new_delay, .. } => {
                        if matches!(self.phase, SessionPhase::Paused { .. }) {
                            self.request_resume(new_delay).unwrap_or_default()
                        } else {
                            Vec::new()
                        }
                    }
                    NetMessage::Leave { reason } => {
                        let mut actions = self.on_disconnect(conn_id);
                        actions.push(SessionAction::Close {
                            conn_id,
                            reject: None,
                        });
                        let _ = reason;
                        actions
                    }
                    _ => Vec::new(),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 客人状态机（GuestSession）
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum GuestJoinMode {
    OfflineInvite(OfflineInvite),
    ManualEndpoint {
        guest_name: String,
        host_cert_fingerprint: [u8; 32],
    },
}

pub struct GuestSession {
    pub conn_id: u64,
    guest_name: String,
    join_mode: GuestJoinMode,
    fingerprint: Option<SessionFingerprint>,
    pub required_game: Option<[u8; 32]>,
    pub required_platform: Option<String>,
    pub required_arcade_set: Option<String>,
    pub required_files: Option<String>,
    pub required_route: Option<retrobox_domain::netplay::ArcadeRoute>,
    pub required_bios: Option<[u8; 32]>,
    waiting_offer_since: Option<u64>,
    rom_sha256_hex: String,
    pub phase: SessionPhase,
    room_id: [u8; 16],
    seq: u64,
    pub participant_id: Option<u16>,
    pub assigned_seat: Option<u8>,
    pub seat_owners: [SeatOwner; NETPLAY_PORTS],
    pub seats_revision: u64,
    client_pub_ephemeral: [u8; 32],
    connection_nonce: [u8; 16],
    tls_exporter_32: [u8; 32],
    pub peer_state: LockstepPeerState,
    pub sample_buf: LocalSampleBuffer,
    pub input_chain: InputChainHasher,
    pub telemetry: MatchTelemetry,
    warmup_frames: u32,
    initialized: bool,
    early_epoch_commits: BTreeMap<(u64, u64), [NetplayPortInput; NETPLAY_PORTS]>,
    early_epoch_since_ms: Option<u64>,
    digest_timeout_ms: u64,
    liveness_timeout_ms: u64,
    pending_digests_local: BTreeMap<(u64, u64), u64>,
}

impl GuestSession {
    pub fn new(
        conn_id: u64,
        guest_name: impl Into<String>,
        join_mode: GuestJoinMode,
        fingerprint: impl Into<Option<SessionFingerprint>>,
        rom_sha256_hex: impl Into<String>,
    ) -> Self {
        let mut client_pub = [0u8; 32];
        let mut nonce = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut client_pub);
        rand::thread_rng().fill_bytes(&mut nonce);
        let rom_hex = rom_sha256_hex.into();
        let initial_room = match &join_mode {
            GuestJoinMode::OfflineInvite(inv) => inv.room_id,
            GuestJoinMode::ManualEndpoint { .. } => [0u8; 16],
        };
        Self {
            conn_id,
            guest_name: guest_name.into(),
            join_mode,
            fingerprint: fingerprint.into(),
            required_game: None,
            required_platform: None,
            required_arcade_set: None,
            required_files: None,
            required_route: None,
            required_bios: None,
            waiting_offer_since: None,
            rom_sha256_hex: rom_hex.clone(),
            phase: SessionPhase::Connecting,
            room_id: initial_room,
            seq: 1,
            participant_id: None,
            assigned_seat: None,
            seat_owners: [SeatOwner::Empty; NETPLAY_PORTS],
            seats_revision: 0,
            client_pub_ephemeral: client_pub,
            connection_nonce: nonce,
            tls_exporter_32: [0u8; 32],
            peer_state: LockstepPeerState::new(2, 60),
            sample_buf: LocalSampleBuffer::new(1, 2),
            input_chain: InputChainHasher::new(&rom_hex, 1),
            telemetry: MatchTelemetry::default(),
            warmup_frames: 2,
            initialized: false,
            early_epoch_commits: BTreeMap::new(),
            early_epoch_since_ms: None,
            digest_timeout_ms: DEFAULT_DIGEST_TIMEOUT_MS,
            liveness_timeout_ms: DEFAULT_LIVENESS_TIMEOUT_MS,
            pending_digests_local: BTreeMap::new(),
        }
    }

    fn next_hdr(&mut self, msg_type: MsgType, epoch: u64) -> WireHeader {
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1).max(1);
        WireHeader {
            major: crate::PROTOCOL_MAJOR,
            msg_type,
            room_id: self.room_id,
            epoch,
            seq,
        }
    }

    fn send(&mut self, msg: NetMessage, epoch: u64) -> SessionAction {
        let stream = msg.msg_type().stream_kind();
        let header = self.next_hdr(msg.msg_type(), epoch);
        SessionAction::Send {
            conn_id: self.conn_id,
            stream,
            header,
            msg,
        }
    }

    /// 校验并完成 TLS 握手（证书指纹锁定已在传输层完成）后发起准入：Path A 发 Hello，Path B 只发 AdmitRequest。
    pub fn on_tls_connected(
        &mut self,
        tls_exporter_32: [u8; 32],
        now_ms: u64,
    ) -> Vec<SessionAction> {
        self.tls_exporter_32 = tls_exporter_32;
        self.peer_state.last_liveness_ms = now_ms;
        self.phase = SessionPhase::Authenticating;
        match &self.join_mode {
            GuestJoinMode::OfflineInvite(inv) => {
                self.room_id = inv.room_id;
                let msg = NetMessage::Hello {
                    room_id: inv.room_id,
                    auth_token: inv.seat_token,
                    guest_display_name: self.guest_name.clone(),
                    guest_nonce: self.connection_nonce,
                    has_invite: true,
                };
                vec![self.send(msg, 0)]
            }
            GuestJoinMode::ManualEndpoint { guest_name, .. } => {
                let msg = NetMessage::AdmitRequest {
                    guest_display_name: guest_name.clone(),
                    client_pub_ephemeral: self.client_pub_ephemeral,
                    connection_nonce: self.connection_nonce,
                };
                vec![self.send(msg, 0)]
            }
        }
    }

    pub fn room_id(&self) -> [u8; 16] {
        self.room_id
    }

    pub fn leave(&mut self, reason: impl Into<String>) -> Vec<SessionAction> {
        self.phase = SessionPhase::Closing;
        vec![self.send(
            NetMessage::Leave {
                reason: reason.into(),
            },
            self.peer_state.input_epoch,
        )]
    }

    pub fn request_pause(&mut self, reason: PauseReason) -> Vec<SessionAction> {
        if self.phase != SessionPhase::Running {
            return Vec::new();
        }
        let ep = self.peer_state.input_epoch;
        vec![self.send(
            NetMessage::PauseAt {
                epoch: ep,
                barrier_frame: self.peer_state.cursors.local_executed_frame,
                reason,
            },
            ep,
        )]
    }

    pub fn request_resume(&mut self, new_delay: u32) -> Vec<SessionAction> {
        if !matches!(self.phase, SessionPhase::Paused { .. }) {
            return Vec::new();
        }
        let ep = self.peer_state.input_epoch;
        vec![self.send(
            NetMessage::Resume {
                prev_epoch: ep,
                new_epoch: ep + 1,
                barrier_frame: self.peer_state.cursors.local_executed_frame,
                new_delay,
                start_delay_ms: 0,
            },
            ep,
        )]
    }

    pub fn local_sas_code(&self) -> Option<u32> {
        match &self.join_mode {
            GuestJoinMode::ManualEndpoint {
                host_cert_fingerprint,
                ..
            } => Some(derive_sas_code(
                &self.tls_exporter_32,
                &self.connection_nonce,
                &self.client_pub_ephemeral,
                host_cert_fingerprint,
            )),
            GuestJoinMode::OfflineInvite(_) => None,
        }
    }

    pub fn select_game(&mut self, fp: SessionFingerprint) -> Vec<SessionAction> {
        if self.phase != SessionPhase::Checking || self.fingerprint.is_some()
            || self.required_game != Some(fp.content_sha256)
            || self.required_platform.as_deref() != Some(fp.platform.as_str())
            || self.required_files.as_deref() != fp.arcade_files()
            || self.required_route != fp.arcade_route()
            || self.required_arcade_set.as_deref() != fp.arcade_set()
            || self.required_bios.is_some_and(|hash| fp.bios_digest != crate::compat::FieldPresenceDigest::Present(hash))
        {
            return Vec::new();
        }
        self.rom_sha256_hex = fp.content_sha256.iter().map(|b| format!("{b:02x}")).collect();
        self.fingerprint = Some(fp.clone());
        vec![self.send(NetMessage::Compatibility { fingerprint: fp, requested_seats: 1 }, 0)]
    }

    pub fn set_ready(&mut self, ready: bool) -> Vec<SessionAction> {
        if self.phase != SessionPhase::Lobby {
            return Vec::new();
        }
        vec![self.send(
            NetMessage::Ready {
                revision: self.seats_revision,
                ready,
            },
            0,
        )]
    }

    pub fn report_initialized(
        &mut self,
        state_sha256: [u8; 32],
        sram_sha256: [u8; 32],
    ) -> Vec<SessionAction> {
        if self.phase != SessionPhase::Preparing {
            return Vec::new();
        }
        self.initialized = true;
        let ep = self.peer_state.input_epoch;
        vec![self.send(
            NetMessage::Initialized {
                epoch: ep,
                state_sha256,
                sram_sha256,
            },
            ep,
        )]
    }

    pub fn sample_and_send_input<F>(&mut self, target_frame: u64, sampler: F) -> Vec<SessionAction>
    where
        F: FnOnce() -> [NetplayPortInput; NETPLAY_PORTS],
    {
        if self.phase != SessionPhase::Running {
            return Vec::new();
        }
        let Some(seat) = self.assigned_seat else {
            return Vec::new();
        };
        let ep = self.peer_state.input_epoch;
        // 重试等待 Commit 时不会二次调用 sampler，也不在 B+1..=B+D 填充窗内发送用户输入。
        let Some(ports) = self.sample_buf.sample_once_for_target(ep, target_frame, sampler) else {
            return Vec::new();
        };
        vec![self.send(
            NetMessage::Input {
                epoch: ep,
                target_frame,
                seat,
                port_input: ports[seat as usize],
            },
            ep,
        )]
    }

    fn input_fault(&mut self, reason: &str) -> Vec<SessionAction> {
        let mut actions = self.leave(reason);
        actions.push(SessionAction::Event(SessionEvent::Ended {
            final_consistent_frame: self.peer_state.cursors.last_verified_digest_frame,
            reason: reason.into(),
        }));
        actions
    }

    pub fn on_frame_executed(&mut self, frame: u64, epoch: u64, now_ms: u64) -> Vec<SessionAction> {
        if epoch != self.peer_state.input_epoch {
            return Vec::new();
        }
        let Some(&(_, ports)) = self.peer_state.committed.get(&frame).filter(|(ep, _)| *ep == epoch) else {
            return self.input_fault("executed frame missing Commit");
        };
        self.input_chain.advance(frame, epoch, &ports);
        self.sample_buf.retire_executed(epoch, frame);
        self.peer_state.mark_executed(frame, epoch);
        self.telemetry.local_executed_frame = self.peer_state.cursors.local_executed_frame;
        let mut actions = vec![self.send(
            NetMessage::Progress {
                epoch,
                local_executed_frame: frame as i64,
            },
            epoch,
        )];
        if (frame + 1).is_multiple_of(u64::from(self.peer_state.checkpoint_interval)) {
            self.pending_digests_local.entry((epoch, frame)).or_insert(now_ms);
        }
        if let retrobox_domain::netplay::PausePhase::Paused { barrier_frame } = self.peer_state.phase {
            if matches!(self.phase, SessionPhase::Pausing { .. }) {
                self.phase = SessionPhase::Paused { barrier_frame };
                actions.push(self.send(
                    NetMessage::Paused {
                        epoch,
                        barrier_frame,
                    },
                    epoch,
                ));
            }
        }
        actions
    }

    pub fn send_checkpoint_digest(
        &mut self,
        epoch: u64,
        checkpoint_frame: u64,
        state_sha256: [u8; 32],
        sram_sha256: [u8; 32],
        now_ms: u64,
    ) -> Vec<SessionAction> {
        self.pending_digests_local.entry((epoch, checkpoint_frame)).or_insert(now_ms);
        vec![self.send(
            NetMessage::Digest {
                epoch,
                checkpoint_frame,
                input_chain_sha256: self.input_chain.current_hash(),
                state_sha256,
                sram_sha256,
            },
            epoch,
        )]
    }

    pub fn tick(&mut self, now_ms: u64) -> Vec<SessionAction> {
        // Pending ACKs cannot arrive after a frozen match or a link teardown.
        if matches!(self.phase, SessionPhase::Desynced { .. } | SessionPhase::Ending
            | SessionPhase::Closing | SessionPhase::Stalled)
        {
            return Vec::new();
        }
        if self.phase == SessionPhase::Checking && self.waiting_offer_since
            .is_some_and(|start| now_ms.saturating_sub(start) >= DEFAULT_HANDSHAKE_TIMEOUT_MS)
        {
            self.phase = SessionPhase::Closing;
            return vec![
                SessionAction::Event(SessionEvent::Rejected {
                    code: RejectCode::InvalidState,
                    reason: "未收到房间游戏信息，请确认房主已更新至支持联机大厅的版本".into(),
                }),
                SessionAction::Close { conn_id: self.conn_id, reject: None },
            ];
        }
        if let Some(since) = self.early_epoch_since_ms {
            if now_ms.saturating_sub(since) > DEFAULT_EARLY_EPOCH_WAIT_MS {
                self.early_epoch_commits.clear();
                self.early_epoch_since_ms = None;
                self.phase = SessionPhase::Stalled;
                return vec![SessionAction::Event(SessionEvent::StalledDetected {
                    reason: "Commit arrived before control-stream Prepare/Resume (2s timeout)"
                        .into(),
                })];
            }
        }
        // A slow but advancing link can have overlapping checkpoints for minutes.
        // Only a still-unacknowledged checkpoint may expire.
        if self.pending_digests_local.values().any(|&since|
            now_ms.saturating_sub(since) > self.digest_timeout_ms)
        {
            self.peer_state.on_digest_timeout();
            self.phase = SessionPhase::Stalled;
            return vec![SessionAction::Event(SessionEvent::StalledDetected {
                reason: "checkpoint digest ACK deadline exceeded".into(),
            })];
        }
        if matches!(
            self.phase,
            SessionPhase::Running | SessionPhase::Paused { .. } | SessionPhase::Pausing { .. }
        ) && !self.peer_state.check_liveness(now_ms, self.liveness_timeout_ms)
        {
            self.phase = SessionPhase::Ending;
            return vec![SessionAction::Event(SessionEvent::Ended {
                final_consistent_frame: self.peer_state.cursors.last_verified_digest_frame,
                reason: "host link liveness timeout".into(),
            })];
        }
        Vec::new()
    }

    pub fn on_disconnect(&mut self) -> Vec<SessionAction> {
        if matches!(self.phase, SessionPhase::Pausing { .. }) {
            self.peer_state.on_barrier_peer_disconnected();
        }
        self.phase = SessionPhase::Ending;
        vec![SessionAction::Event(SessionEvent::Ended {
            final_consistent_frame: self.peer_state.cursors.last_verified_digest_frame,
            reason: "host connection lost".into(),
        })]
    }

    pub fn on_message(
        &mut self,
        hdr: WireHeader,
        msg: NetMessage,
        now_ms: u64,
    ) -> Vec<SessionAction> {
        self.peer_state.last_liveness_ms = now_ms;
        match msg {
            NetMessage::AdmitChallenge {
                room_id,
                assigned_seat,
                admission_token,
            } => {
                if self.phase != SessionPhase::Authenticating {
                    return Vec::new();
                }
                self.room_id = room_id;
                self.assigned_seat = Some(assigned_seat);
                let hello = NetMessage::Hello {
                    room_id,
                    auth_token: admission_token,
                    guest_display_name: self.guest_name.clone(),
                    guest_nonce: self.connection_nonce,
                    has_invite: false,
                };
                vec![self.send(hello, 0)]
            }
            NetMessage::Admit {
                participant_id,
                assigned_seat,
                host_display_name: _,
            } => {
                if self.phase != SessionPhase::Authenticating || hdr.room_id != self.room_id {
                    return Vec::new();
                }
                self.participant_id = Some(participant_id);
                self.assigned_seat = Some(assigned_seat);
                self.phase = SessionPhase::Checking;
                let mut actions = vec![SessionAction::Event(SessionEvent::Admitted {
                    participant_id, assigned_seat,
                })];
                if self.fingerprint.is_none() {
                    self.waiting_offer_since = Some(now_ms);
                }
                if let Some(fingerprint) = self.fingerprint.clone() {
                    actions.push(self.send(NetMessage::Compatibility { fingerprint, requested_seats: 1 }, 0));
                }
                actions
            }
            NetMessage::Compatibility { fingerprint, requested_seats: 0 }
                if self.phase == SessionPhase::Checking && self.fingerprint.is_none()
                    && self.required_game.is_none() && hdr.room_id == self.room_id =>
            {
                self.waiting_offer_since = None;
                if !fingerprint.profile()
                    .is_some_and(|p| p.core_stem == fingerprint.core_id)
                    || (fingerprint.platform == "arcade" && !fingerprint.valid_arcade_profile())
                {
                    self.phase = SessionPhase::Closing;
                    return vec![
                        SessionAction::Event(SessionEvent::Rejected {
                            code: RejectCode::IncompatibleContent,
                            reason: "当前版本不支持该联机核心".into(),
                        }),
                        SessionAction::Close { conn_id: self.conn_id, reject: None },
                    ];
                }
                if let crate::compat::FieldPresenceDigest::Present(hash) = fingerprint.bios_digest {
                    self.required_bios = Some(hash);
                }
                self.required_files = fingerprint.arcade_files().map(str::to_owned);
                self.required_route = fingerprint.arcade_route();
                self.required_arcade_set = fingerprint.arcade_set().map(str::to_owned);
                self.required_platform = Some(fingerprint.platform);
                self.required_game = Some(fingerprint.content_sha256);
                Vec::new()
            }
            NetMessage::Reject { code, reason } => {
                self.phase = SessionPhase::Closing;
                vec![
                    SessionAction::Event(SessionEvent::Rejected { code, reason }),
                    SessionAction::Close {
                        conn_id: self.conn_id,
                        reject: None,
                    },
                ]
            }
            NetMessage::CompatibilityResult {
                compatible,
                matched_profile_id,
                diff_fields,
            } => {
                let rep = CompatibilityReport {
                    compatible,
                    matched_profile_id,
                    diff_fields,
                };
                if self.phase != SessionPhase::Checking || self.fingerprint.is_none() {
                    return Vec::new();
                }
                if compatible {
                    self.phase = SessionPhase::Lobby;
                } else {
                    self.phase = SessionPhase::Closing;
                }
                vec![SessionAction::Event(SessionEvent::CompatibilityChecked(rep))]
            }
            NetMessage::Seats {
                revision,
                max_players: _,
                host_name: _,
                seats,
            } => {
                self.seats_revision = revision;
                for s in &seats {
                    if let Some(pid) = self.participant_id {
                        if s.owner == (SeatOwner::Guest { participant_id: pid }) {
                            self.assigned_seat = Some(s.seat);
                        }
                    }
                    if usize::from(s.seat) < NETPLAY_PORTS {
                        self.seat_owners[usize::from(s.seat)] = s.owner;
                    }
                }
                vec![SessionAction::Event(SessionEvent::SeatsUpdated {
                    revision,
                    seats,
                })]
            }
            NetMessage::Prepare {
                epoch,
                delay_frames,
                fps_milli: _,
                warmup_frames,
                checkpoint_interval,
                seat_owners,
            } => {
                if self.fingerprint.is_none() || epoch == 0
                    || delay_frames > MAX_DELAY_FRAMES
                    || checkpoint_interval == 0
                    || checkpoint_interval > MAX_CHECKPOINT_INTERVAL
                {
                    self.phase = SessionPhase::Closing;
                    return vec![SessionAction::Event(SessionEvent::Rejected {
                        code: RejectCode::InvalidState,
                        reason: "invalid Prepare parameters".into(),
                    })];
                }
                let peer = prepared_peer(epoch, delay_frames, checkpoint_interval);
                // 开局前房主只会发中立窗口。不能用重建状态掩盖先到的冲突。
                if self.early_epoch_commits.iter().any(|(&(ep, frame), ports)| {
                    ep == epoch && peer.committed.get(&frame) != Some(&(epoch, *ports))
                }) {
                    return self.input_fault("invalid initial Commit");
                }
                self.phase = SessionPhase::Preparing;
                self.initialized = false;
                self.warmup_frames = warmup_frames;
                self.seat_owners = seat_owners;
                self.pending_digests_local.clear();
                self.early_epoch_commits.clear();
                self.early_epoch_since_ms = None;
                self.telemetry.reset_for_new_match();
                self.peer_state = peer;
                self.peer_state.last_liveness_ms = now_ms;
                self.sample_buf = LocalSampleBuffer::new(epoch, delay_frames);
                self.input_chain = InputChainHasher::new(&self.rom_sha256_hex, epoch);
                vec![SessionAction::Event(SessionEvent::PrepareMatch {
                    epoch,
                    delay_frames,
                    warmup_frames,
                    checkpoint_interval,
                    seat_owners,
                })]
            }
            NetMessage::Start {
                epoch,
                countdown_ms: _,
            } => {
                if self.phase == SessionPhase::Preparing && self.initialized && epoch == self.peer_state.input_epoch {
                    self.phase = SessionPhase::Running;
                    vec![SessionAction::Event(SessionEvent::MatchStarted { epoch })]
                } else {
                    Vec::new()
                }
            }
            NetMessage::Commit {
                epoch,
                frame,
                ports,
            } => {
                // 首局 Lobby 的占位代次也是 1。先到的输入不能写入占位状态。
                if epoch > self.peer_state.input_epoch || self.phase == SessionPhase::Lobby {
                    if self.early_epoch_commits.insert((epoch, frame), ports)
                        .is_some_and(|prev| prev != ports)
                    {
                        return self.input_fault("conflicting early Commit");
                    }
                    if self.early_epoch_commits.len() > crate::timeline::MAX_INPUT_AHEAD_FRAMES as usize {
                        return self.input_fault("too many early Commits");
                    }
                    self.early_epoch_since_ms.get_or_insert(now_ms);
                    return Vec::new();
                }
                if !self.peer_state.on_commit(epoch, frame, ports)
                    && self.peer_state.phase == retrobox_domain::netplay::PausePhase::Faulted
                    && matches!(self.phase, SessionPhase::Preparing | SessionPhase::Running
                        | SessionPhase::Pausing { .. } | SessionPhase::Paused { .. })
                {
                    return self.input_fault("conflicting Commit");
                }
                Vec::new()
            }
            NetMessage::ClusterProgress {
                epoch,
                cluster_min_executed_frame,
            } => {
                if self.peer_state.on_cluster_progress(epoch, cluster_min_executed_frame) {
                    self.telemetry.cluster_min_executed_frame =
                        self.peer_state.cursors.cluster_min_executed_frame;
                    return vec![SessionAction::Event(SessionEvent::ProgressUpdated {
                        epoch,
                        local_executed: self.peer_state.cursors.local_executed_frame,
                        cluster_min_executed: self.peer_state.cursors.cluster_min_executed_frame,
                        last_verified_digest: self.peer_state.cursors.last_verified_digest_frame,
                    })];
                }
                Vec::new()
            }
            NetMessage::DigestAck {
                epoch,
                last_verified_digest_frame,
            } => {
                let cf = last_verified_digest_frame as u64;
                if last_verified_digest_frame >= 0 && self.pending_digests_local.remove(&(epoch, cf)).is_some() {
                    self.peer_state.on_digest_ack(epoch, cf);
                    self.telemetry.last_verified_digest_frame =
                        self.peer_state.cursors.last_verified_digest_frame;
                    return vec![SessionAction::Event(SessionEvent::ProgressUpdated {
                        epoch: self.peer_state.input_epoch,
                        local_executed: self.peer_state.cursors.local_executed_frame,
                        cluster_min_executed: self.peer_state.cursors.cluster_min_executed_frame,
                        last_verified_digest: self.peer_state.cursors.last_verified_digest_frame,
                    })];
                }
                Vec::new()
            }
            NetMessage::Desync {
                epoch,
                checkpoint_frame,
                last_verified_digest_frame,
            } => {
                if epoch != self.peer_state.input_epoch {
                    return Vec::new();
                }
                if self.phase == SessionPhase::Preparing {
                    self.telemetry.initial_digest_mismatch = true;
                } else {
                    self.peer_state.on_digest_mismatch(checkpoint_frame);
                    self.telemetry.first_failed_digest_frame.get_or_insert(checkpoint_frame);
                }
                self.phase = SessionPhase::Desynced {
                    checkpoint_frame,
                    last_verified_digest: last_verified_digest_frame,
                };
                vec![SessionAction::Event(SessionEvent::DesyncDetected {
                    checkpoint_frame,
                    last_verified_digest: last_verified_digest_frame,
                })]
            }
            NetMessage::PauseAt {
                epoch,
                barrier_frame,
                reason: _,
            } => {
                if epoch != self.peer_state.input_epoch {
                    return Vec::new();
                }
                self.peer_state.on_pause_at(epoch, barrier_frame);
                self.sample_buf
                    .discard_uncommitted_after(epoch, Some(barrier_frame));
                let mut actions = vec![SessionAction::Event(SessionEvent::PauseEntered {
                    epoch,
                    barrier_frame,
                })];
                if let retrobox_domain::netplay::PausePhase::Paused { .. } = self.peer_state.phase {
                    self.phase = SessionPhase::Paused { barrier_frame };
                    actions.push(self.send(
                        NetMessage::Paused {
                            epoch,
                            barrier_frame,
                        },
                        epoch,
                    ));
                } else {
                    self.phase = SessionPhase::Pausing { barrier_frame };
                }
                actions
            }
            NetMessage::PauseSettled {
                epoch,
                barrier_frame,
            } => {
                if epoch == self.peer_state.input_epoch {
                    self.phase = SessionPhase::Paused { barrier_frame };
                    return vec![SessionAction::Event(SessionEvent::PauseSettled {
                        epoch,
                        barrier_frame,
                    })];
                }
                Vec::new()
            }
            NetMessage::Resume {
                prev_epoch,
                new_epoch,
                barrier_frame,
                new_delay,
                start_delay_ms: _,
            } => {
                if new_delay > MAX_DELAY_FRAMES {
                    return Vec::new();
                }
                if !self.peer_state.on_resume(
                    prev_epoch,
                    new_epoch,
                    barrier_frame,
                    new_delay,
                    &mut self.sample_buf,
                ) {
                    return Vec::new();
                }
                self.phase = SessionPhase::Running;
                // 与执行门控一致，Resume 先到时也能立即计算中立帧的输入链。
                for offset in 1..=i64::from(new_delay) {
                    self.peer_state.on_commit(new_epoch, (barrier_frame + offset) as u64,
                        [NetplayPortInput::default(); NETPLAY_PORTS]);
                }
                // 排水早先在输入流先到的属于 new_epoch 的 Commit，并拒绝更早过期缓存。
                let to_apply: Vec<(u64, [NetplayPortInput; NETPLAY_PORTS])> = self
                    .early_epoch_commits
                    .iter()
                    .filter(|(&(ep, _), _)| ep == new_epoch)
                    .map(|(&(_, f), &ports)| (f, ports))
                    .collect();
                self.early_epoch_commits.retain(|&(ep, _), _| ep > new_epoch);
                if self.early_epoch_commits.is_empty() {
                    self.early_epoch_since_ms = None;
                }
                for (f, ports) in to_apply {
                    if !self.peer_state.on_commit(new_epoch, f, ports) {
                        return self.input_fault("conflicting resume Commit");
                    }
                }
                vec![SessionAction::Event(SessionEvent::Resumed {
                    prev_epoch,
                    new_epoch,
                    barrier_frame,
                    new_delay,
                })]
            }
            NetMessage::End {
                final_consistent_frame,
                reason,
            } => {
                self.phase = SessionPhase::Ending;
                vec![SessionAction::Event(SessionEvent::Ended {
                    final_consistent_frame,
                    reason,
                })]
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod long_gate_tests {
    use super::*;

    #[test]
    fn repeated_polls_count_as_one_completed_gate_wait() {
        let mut gate = NetplayFrameGate::new(0, 60);
        for _ in 0..3 {
            assert_eq!(gate.poll_decision(), FrameGateDecision::Waiting);
        }
        assert_eq!(gate.metrics().1.count, 0);
        assert!(gate.push_commit(1, 0, [NetplayPortInput::default(); NETPLAY_PORTS]));
        assert!(matches!(gate.poll_decision(), FrameGateDecision::Ready { .. }));
        let stats = gate.metrics().1;
        assert_eq!(stats.count, 1);
        assert_eq!(stats.total_us, stats.max_us);
    }

    #[test]
    fn gate_keeps_only_recent_commits_and_hands_checkpoints_to_session() {
        let mut gate = NetplayFrameGate::new(0, 60);
        for frame in 0..100_000 {
            assert!(gate.push_commit(1, frame, [NetplayPortInput::default(); NETPLAY_PORTS]));
            gate.push_cluster_progress(1, frame as i64 - 1);
            assert!(matches!(gate.poll_decision(), FrameGateDecision::Ready { frame: f, .. } if f == frame));
            gate.on_frame_executed(FrameExecutedReport {
                frame,
                input_epoch: 1,
                digest: None,
            });
            assert_eq!(gate.drain_executed_reports().len(), 1);
            let g = gate.inner.lock().unwrap();
            assert!(g.peer_state.committed.len() <= crate::timeline::MAX_DIAGNOSTIC_HISTORY_FRAMES);
            assert!(g.peer_state.pending_checkpoints.is_empty());
        }
    }
}
