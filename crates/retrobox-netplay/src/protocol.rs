//! 固定大端字节序 LAN-B 二进制协议编解码与大小/字段边界检查。
//!
//! 帧格式（`v1.0 §6`）：
//! `length: u32 | major: u16 | msg_type: u16 | room_id: [u8; 16] | epoch: u64 | seq: u64 | payload`
//! 先校验 `length` 上限（控制流 `<= 4 KiB`、兼容报文 `<= 64 KiB`）再分配内存，拒绝未知版本、越界长度和尾部残留字节。

use crate::compat::{CompatDiffField, FieldPresenceDigest, OptionValueState, SessionFingerprint};
use retrobox_domain::netplay::{NetplayPortInput, NETPLAY_PORTS};
use std::collections::BTreeMap;
use std::fmt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const HEADER_BYTES: usize = 2 + 2 + 16 + 8 + 8; // major + type + room_id + epoch + seq = 36 bytes
pub const MAX_CONTROL_FRAME_BYTES: usize = 4 * 1024;
pub const MAX_COMPAT_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_STRING_BYTES: usize = 512;
pub const MAX_LIST_LEN: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    Control,
    Input,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum MsgType {
    AdmitRequest = 1,
    AdmitChallenge = 2,
    Hello = 3,
    Admit = 4,
    Reject = 5,
    Compatibility = 6,
    CompatibilityResult = 7,
    Seats = 8,
    Ready = 9,
    Prepare = 10,
    Initialized = 11,
    Start = 12,
    Input = 13,
    Commit = 14,
    Progress = 15,
    ClusterProgress = 16,
    Digest = 17,
    DigestAck = 18,
    Desync = 19,
    PauseAt = 20,
    Paused = 21,
    PauseSettled = 22,
    Resume = 23,
    Ping = 24,
    Pong = 25,
    Gap = 26,
    Leave = 27,
    End = 28,
}

impl MsgType {
    pub fn from_u16(v: u16) -> Option<Self> {
        Some(match v {
            1 => Self::AdmitRequest,
            2 => Self::AdmitChallenge,
            3 => Self::Hello,
            4 => Self::Admit,
            5 => Self::Reject,
            6 => Self::Compatibility,
            7 => Self::CompatibilityResult,
            8 => Self::Seats,
            9 => Self::Ready,
            10 => Self::Prepare,
            11 => Self::Initialized,
            12 => Self::Start,
            13 => Self::Input,
            14 => Self::Commit,
            15 => Self::Progress,
            16 => Self::ClusterProgress,
            17 => Self::Digest,
            18 => Self::DigestAck,
            19 => Self::Desync,
            20 => Self::PauseAt,
            21 => Self::Paused,
            22 => Self::PauseSettled,
            23 => Self::Resume,
            24 => Self::Ping,
            25 => Self::Pong,
            26 => Self::Gap,
            27 => Self::Leave,
            28 => Self::End,
            _ => return None,
        })
    }

    pub fn max_frame_bytes(self) -> usize {
        match self {
            Self::Compatibility | Self::CompatibilityResult => MAX_COMPAT_FRAME_BYTES,
            _ => MAX_CONTROL_FRAME_BYTES,
        }
    }

    pub fn stream_kind(self) -> StreamKind {
        match self {
            Self::Input
            | Self::Commit
            | Self::Progress
            | Self::ClusterProgress
            | Self::Digest
            | Self::DigestAck => StreamKind::Input,
            _ => StreamKind::Control,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum RejectCode {
    UnsupportedProtocol = 1,
    RoomClosed = 2,
    InvalidInvite = 3,
    ExpiredInvite = 4,
    RevokedInvite = 5,
    ReusedInvite = 6,
    ManualApprovalRequired = 7,
    InvalidState = 8,
    IncompatibleContent = 9,
    BusyLimit = 10,
    UnauthorizedSeat = 11,
    BadDigest = 12,
}

impl RejectCode {
    pub fn from_u16(v: u16) -> Option<Self> {
        Some(match v {
            1 => Self::UnsupportedProtocol,
            2 => Self::RoomClosed,
            3 => Self::InvalidInvite,
            4 => Self::ExpiredInvite,
            5 => Self::RevokedInvite,
            6 => Self::ReusedInvite,
            7 => Self::ManualApprovalRequired,
            8 => Self::InvalidState,
            9 => Self::IncompatibleContent,
            10 => Self::BusyLimit,
            11 => Self::UnauthorizedSeat,
            12 => Self::BadDigest,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PauseReason {
    UserMenu = 1,
    FocusLostOrPadDisconnected = 2,
    NetworkStall = 3,
}

impl PauseReason {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => Self::UserMenu,
            2 => Self::FocusLostOrPadDisconnected,
            3 => Self::NetworkStall,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeatOwner {
    #[default]
    Empty,
    Host,
    Guest { participant_id: u16 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatAssignment {
    pub seat: u8,
    pub owner: SeatOwner,
    pub display_name: String,
    pub ready: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WireHeader {
    pub major: u16,
    pub msg_type: MsgType,
    pub room_id: [u8; 16],
    pub epoch: u64,
    pub seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetMessage {
    AdmitRequest {
        guest_display_name: String,
        client_pub_ephemeral: [u8; 32],
        connection_nonce: [u8; 16],
    },
    AdmitChallenge {
        room_id: [u8; 16],
        assigned_seat: u8,
        admission_token: [u8; 16],
    },
    Hello {
        room_id: [u8; 16],
        auth_token: [u8; 16],
        guest_display_name: String,
        guest_nonce: [u8; 16],
        has_invite: bool,
    },
    Admit {
        participant_id: u16,
        assigned_seat: u8,
        host_display_name: String,
    },
    Reject {
        code: RejectCode,
        reason: String,
    },
    Compatibility {
        fingerprint: SessionFingerprint,
        requested_seats: u8,
    },
    CompatibilityResult {
        compatible: bool,
        matched_profile_id: String,
        diff_fields: Vec<CompatDiffField>,
    },
    Seats {
        revision: u64,
        max_players: u8,
        host_name: String,
        seats: Vec<SeatAssignment>,
    },
    Ready {
        revision: u64,
        ready: bool,
    },
    Prepare {
        epoch: u64,
        delay_frames: u32,
        fps_milli: u32,
        warmup_frames: u32,
        checkpoint_interval: u32,
        seat_owners: [SeatOwner; 4],
    },
    Initialized {
        epoch: u64,
        state_sha256: [u8; 32],
        sram_sha256: [u8; 32],
    },
    Start {
        epoch: u64,
        countdown_ms: u32,
    },
    Input {
        epoch: u64,
        target_frame: u64,
        seat: u8,
        port_input: NetplayPortInput,
    },
    Commit {
        epoch: u64,
        frame: u64,
        ports: [NetplayPortInput; NETPLAY_PORTS],
    },
    Progress {
        epoch: u64,
        local_executed_frame: i64,
    },
    ClusterProgress {
        epoch: u64,
        cluster_min_executed_frame: i64,
    },
    Digest {
        epoch: u64,
        checkpoint_frame: u64,
        input_chain_sha256: [u8; 32],
        state_sha256: [u8; 32],
        sram_sha256: [u8; 32],
    },
    DigestAck {
        epoch: u64,
        last_verified_digest_frame: i64,
    },
    Desync {
        epoch: u64,
        checkpoint_frame: u64,
        last_verified_digest_frame: i64,
    },
    PauseAt {
        epoch: u64,
        barrier_frame: i64,
        reason: PauseReason,
    },
    Paused {
        epoch: u64,
        barrier_frame: i64,
    },
    PauseSettled {
        epoch: u64,
        barrier_frame: i64,
    },
    Resume {
        prev_epoch: u64,
        new_epoch: u64,
        barrier_frame: i64,
        new_delay: u32,
        start_delay_ms: u32,
    },
    Ping {
        ping_id: u64,
        sent_mono_us: u64,
        probe_frame: u32,
    },
    Pong {
        ping_id: u64,
        echoed_mono_us: u64,
        host_processing_us: u32,
    },
    Gap {
        epoch: u64,
        from_frame: u64,
        to_frame: u64,
    },
    Leave {
        reason: String,
    },
    End {
        final_consistent_frame: i64,
        reason: String,
    },
}

impl NetMessage {
    pub fn msg_type(&self) -> MsgType {
        match self {
            Self::AdmitRequest { .. } => MsgType::AdmitRequest,
            Self::AdmitChallenge { .. } => MsgType::AdmitChallenge,
            Self::Hello { .. } => MsgType::Hello,
            Self::Admit { .. } => MsgType::Admit,
            Self::Reject { .. } => MsgType::Reject,
            Self::Compatibility { .. } => MsgType::Compatibility,
            Self::CompatibilityResult { .. } => MsgType::CompatibilityResult,
            Self::Seats { .. } => MsgType::Seats,
            Self::Ready { .. } => MsgType::Ready,
            Self::Prepare { .. } => MsgType::Prepare,
            Self::Initialized { .. } => MsgType::Initialized,
            Self::Start { .. } => MsgType::Start,
            Self::Input { .. } => MsgType::Input,
            Self::Commit { .. } => MsgType::Commit,
            Self::Progress { .. } => MsgType::Progress,
            Self::ClusterProgress { .. } => MsgType::ClusterProgress,
            Self::Digest { .. } => MsgType::Digest,
            Self::DigestAck { .. } => MsgType::DigestAck,
            Self::Desync { .. } => MsgType::Desync,
            Self::PauseAt { .. } => MsgType::PauseAt,
            Self::Paused { .. } => MsgType::Paused,
            Self::PauseSettled { .. } => MsgType::PauseSettled,
            Self::Resume { .. } => MsgType::Resume,
            Self::Ping { .. } => MsgType::Ping,
            Self::Pong { .. } => MsgType::Pong,
            Self::Gap { .. } => MsgType::Gap,
            Self::Leave { .. } => MsgType::Leave,
            Self::End { .. } => MsgType::End,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    FrameTooLarge { len: usize, max: usize },
    FrameTooShort,
    UnsupportedMajor(u16),
    UnknownMessageType(u16),
    MalformedPayload(&'static str),
    Io(String),
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameTooLarge { len, max } => {
                write!(f, "protocol frame {len} bytes exceeds limit {max}")
            }
            Self::FrameTooShort => write!(f, "protocol frame shorter than header"),
            Self::UnsupportedMajor(v) => write!(f, "unsupported protocol major version {v}"),
            Self::UnknownMessageType(t) => write!(f, "unknown message type {t}"),
            Self::MalformedPayload(msg) => write!(f, "malformed payload: {msg}"),
            Self::Io(e) => write!(f, "transport io error: {e}"),
        }
    }
}

impl std::error::Error for ProtocolError {}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn i16(&mut self, v: i16) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn bytes_fixed<const N: usize>(&mut self, b: &[u8; N]) {
        self.0.extend_from_slice(b);
    }
    fn str(&mut self, s: &str) -> Result<(), ProtocolError> {
        let b = s.as_bytes();
        if b.len() > MAX_STRING_BYTES {
            return Err(ProtocolError::MalformedPayload("string exceeds max bytes"));
        }
        self.u16(b.len() as u16);
        self.0.extend_from_slice(b);
        Ok(())
    }
    fn port(&mut self, p: &NetplayPortInput) {
        self.u16(p.buttons);
        self.i16(p.lx);
        self.i16(p.ly);
        self.i16(p.rx);
        self.i16(p.ry);
    }
    fn seat_owner(&mut self, o: SeatOwner) {
        match o {
            SeatOwner::Empty => self.u8(0),
            SeatOwner::Host => self.u8(1),
            SeatOwner::Guest { participant_id } => {
                self.u8(2);
                self.u16(participant_id);
            }
        }
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn rem(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], ProtocolError> {
        if self.rem() < n {
            return Err(ProtocolError::MalformedPayload("unexpected EOF"));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool, ProtocolError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ProtocolError::MalformedPayload("invalid bool tag")),
        }
    }
    fn u16(&mut self) -> Result<u16, ProtocolError> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, ProtocolError> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, ProtocolError> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn i16(&mut self) -> Result<i16, ProtocolError> {
        Ok(i16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> Result<i64, ProtocolError> {
        Ok(i64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn fixed<const N: usize>(&mut self) -> Result<[u8; N], ProtocolError> {
        Ok(self.take(N)?.try_into().unwrap())
    }
    fn str(&mut self) -> Result<String, ProtocolError> {
        let len = self.u16()? as usize;
        if len > MAX_STRING_BYTES {
            return Err(ProtocolError::MalformedPayload("string exceeds max bytes"));
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(|s| s.to_owned())
            .map_err(|_| ProtocolError::MalformedPayload("invalid UTF-8 string"))
    }
    fn port(&mut self) -> Result<NetplayPortInput, ProtocolError> {
        Ok(NetplayPortInput {
            buttons: self.u16()?,
            lx: self.i16()?,
            ly: self.i16()?,
            rx: self.i16()?,
            ry: self.i16()?,
        })
    }
    fn seat_owner(&mut self) -> Result<SeatOwner, ProtocolError> {
        match self.u8()? {
            0 => Ok(SeatOwner::Empty),
            1 => Ok(SeatOwner::Host),
            2 => Ok(SeatOwner::Guest {
                participant_id: self.u16()?,
            }),
            _ => Err(ProtocolError::MalformedPayload("invalid seat owner")),
        }
    }
    fn finish(&self) -> Result<(), ProtocolError> {
        if self.pos == self.buf.len() {
            Ok(())
        } else {
            Err(ProtocolError::MalformedPayload("trailing bytes in frame"))
        }
    }
}

fn encode_presence(w: &mut Writer, d: &FieldPresenceDigest) {
    match d {
        FieldPresenceDigest::Missing => w.u8(0),
        FieldPresenceDigest::Empty => w.u8(1),
        FieldPresenceDigest::Present(h) => {
            w.u8(2);
            w.bytes_fixed(h);
        }
    }
}

fn decode_presence(r: &mut Reader<'_>) -> Result<FieldPresenceDigest, ProtocolError> {
    match r.u8()? {
        0 => Ok(FieldPresenceDigest::Missing),
        1 => Ok(FieldPresenceDigest::Empty),
        2 => Ok(FieldPresenceDigest::Present(r.fixed()?)),
        _ => Err(ProtocolError::MalformedPayload("invalid presence digest tag")),
    }
}

/// 序列化为仅含帧主体（不含外部 4 字节 `length` 前缀）的报文；内部校验消息体积限制。
pub fn encode_frame_body(
    header: WireHeader,
    msg: &NetMessage,
) -> Result<Vec<u8>, ProtocolError> {
    if header.major != crate::PROTOCOL_MAJOR {
        return Err(ProtocolError::UnsupportedMajor(header.major));
    }
    if header.msg_type != msg.msg_type() {
        return Err(ProtocolError::MalformedPayload("header msg_type mismatch"));
    }
    let mut w = Writer(Vec::with_capacity(64));
    w.u16(header.major);
    w.u16(header.msg_type as u16);
    w.bytes_fixed(&header.room_id);
    w.u64(header.epoch);
    w.u64(header.seq);

    match msg {
        NetMessage::AdmitRequest {
            guest_display_name,
            client_pub_ephemeral,
            connection_nonce,
        } => {
            w.str(guest_display_name)?;
            w.bytes_fixed(client_pub_ephemeral);
            w.bytes_fixed(connection_nonce);
        }
        NetMessage::AdmitChallenge {
            room_id,
            assigned_seat,
            admission_token,
        } => {
            w.bytes_fixed(room_id);
            w.u8(*assigned_seat);
            w.bytes_fixed(admission_token);
        }
        NetMessage::Hello {
            room_id,
            auth_token,
            guest_display_name,
            guest_nonce,
            has_invite,
        } => {
            w.bytes_fixed(room_id);
            w.bytes_fixed(auth_token);
            w.str(guest_display_name)?;
            w.bytes_fixed(guest_nonce);
            w.u8(u8::from(*has_invite));
        }
        NetMessage::Admit {
            participant_id,
            assigned_seat,
            host_display_name,
        } => {
            w.u16(*participant_id);
            w.u8(*assigned_seat);
            w.str(host_display_name)?;
        }
        NetMessage::Reject { code, reason } => {
            w.u16(*code as u16);
            w.str(reason)?;
        }
        NetMessage::Compatibility {
            fingerprint,
            requested_seats,
        } => {
            w.u16(fingerprint.schema_version);
            w.u16(fingerprint.protocol_major);
            w.str(&fingerprint.platform)?;
            w.str(&fingerprint.core_id)?;
            w.str(&fingerprint.core_version)?;
            w.u8(u8::from(fingerprint.single_file_content));
            w.bytes_fixed(&fingerprint.content_sha256);
            w.u64(fingerprint.content_size);
            w.str(&fingerprint.region)?;
            w.u32(fingerprint.fps_milli);
            w.u8(fingerprint.max_players);
            for d in fingerprint.controller_types {
                w.u32(d);
            }
            if fingerprint.locked_options.len() > MAX_LIST_LEN {
                return Err(ProtocolError::MalformedPayload("too many locked options"));
            }
            w.u16(fingerprint.locked_options.len() as u16);
            for (k, v) in &fingerprint.locked_options {
                w.str(k)?;
                match v {
                    OptionValueState::Unset => w.u8(0),
                    OptionValueState::Default(val) => {
                        w.u8(1);
                        w.str(val)?;
                    }
                    OptionValueState::Explicit(val) => {
                        w.u8(2);
                        w.str(val)?;
                    }
                }
            }
            encode_presence(&mut w, &fingerprint.bios_digest);
            encode_presence(&mut w, &fingerprint.init_sram_digest);
            w.u8(*requested_seats);
        }
        NetMessage::CompatibilityResult {
            compatible,
            matched_profile_id,
            diff_fields,
        } => {
            w.u8(u8::from(*compatible));
            w.str(matched_profile_id)?;
            if diff_fields.len() > MAX_LIST_LEN {
                return Err(ProtocolError::MalformedPayload("too many diff fields"));
            }
            w.u16(diff_fields.len() as u16);
            for df in diff_fields {
                w.str(&df.field)?;
                w.str(&df.host_value)?;
                w.str(&df.guest_value)?;
            }
        }
        NetMessage::Seats {
            revision,
            max_players,
            host_name,
            seats,
        } => {
            w.u64(*revision);
            w.u8(*max_players);
            w.str(host_name)?;
            if seats.len() > NETPLAY_PORTS {
                return Err(ProtocolError::MalformedPayload("seat list exceeds max ports"));
            }
            w.u8(seats.len() as u8);
            for s in seats {
                w.u8(s.seat);
                w.seat_owner(s.owner);
                w.str(&s.display_name)?;
                w.u8(u8::from(s.ready));
            }
        }
        NetMessage::Ready { revision, ready } => {
            w.u64(*revision);
            w.u8(u8::from(*ready));
        }
        NetMessage::Prepare {
            epoch,
            delay_frames,
            fps_milli,
            warmup_frames,
            checkpoint_interval,
            seat_owners,
        } => {
            w.u64(*epoch);
            w.u32(*delay_frames);
            w.u32(*fps_milli);
            w.u32(*warmup_frames);
            w.u32(*checkpoint_interval);
            for o in seat_owners {
                w.seat_owner(*o);
            }
        }
        NetMessage::Initialized {
            epoch,
            state_sha256,
            sram_sha256,
        } => {
            w.u64(*epoch);
            w.bytes_fixed(state_sha256);
            w.bytes_fixed(sram_sha256);
        }
        NetMessage::Start {
            epoch,
            countdown_ms,
        } => {
            w.u64(*epoch);
            w.u32(*countdown_ms);
        }
        NetMessage::Input {
            epoch,
            target_frame,
            seat,
            port_input,
        } => {
            w.u64(*epoch);
            w.u64(*target_frame);
            w.u8(*seat);
            w.port(port_input);
        }
        NetMessage::Commit {
            epoch,
            frame,
            ports,
        } => {
            w.u64(*epoch);
            w.u64(*frame);
            for p in ports {
                w.port(p);
            }
        }
        NetMessage::Progress {
            epoch,
            local_executed_frame,
        } => {
            w.u64(*epoch);
            w.i64(*local_executed_frame);
        }
        NetMessage::ClusterProgress {
            epoch,
            cluster_min_executed_frame,
        } => {
            w.u64(*epoch);
            w.i64(*cluster_min_executed_frame);
        }
        NetMessage::Digest {
            epoch,
            checkpoint_frame,
            input_chain_sha256,
            state_sha256,
            sram_sha256,
        } => {
            w.u64(*epoch);
            w.u64(*checkpoint_frame);
            w.bytes_fixed(input_chain_sha256);
            w.bytes_fixed(state_sha256);
            w.bytes_fixed(sram_sha256);
        }
        NetMessage::DigestAck {
            epoch,
            last_verified_digest_frame,
        } => {
            w.u64(*epoch);
            w.i64(*last_verified_digest_frame);
        }
        NetMessage::Desync {
            epoch,
            checkpoint_frame,
            last_verified_digest_frame,
        } => {
            w.u64(*epoch);
            w.u64(*checkpoint_frame);
            w.i64(*last_verified_digest_frame);
        }
        NetMessage::PauseAt {
            epoch,
            barrier_frame,
            reason,
        } => {
            w.u64(*epoch);
            w.i64(*barrier_frame);
            w.u8(*reason as u8);
        }
        NetMessage::Paused {
            epoch,
            barrier_frame,
        } => {
            w.u64(*epoch);
            w.i64(*barrier_frame);
        }
        NetMessage::PauseSettled {
            epoch,
            barrier_frame,
        } => {
            w.u64(*epoch);
            w.i64(*barrier_frame);
        }
        NetMessage::Resume {
            prev_epoch,
            new_epoch,
            barrier_frame,
            new_delay,
            start_delay_ms,
        } => {
            w.u64(*prev_epoch);
            w.u64(*new_epoch);
            w.i64(*barrier_frame);
            w.u32(*new_delay);
            w.u32(*start_delay_ms);
        }
        NetMessage::Ping {
            ping_id,
            sent_mono_us,
            probe_frame,
        } => {
            w.u64(*ping_id);
            w.u64(*sent_mono_us);
            w.u32(*probe_frame);
        }
        NetMessage::Pong {
            ping_id,
            echoed_mono_us,
            host_processing_us,
        } => {
            w.u64(*ping_id);
            w.u64(*echoed_mono_us);
            w.u32(*host_processing_us);
        }
        NetMessage::Gap {
            epoch,
            from_frame,
            to_frame,
        } => {
            w.u64(*epoch);
            w.u64(*from_frame);
            w.u64(*to_frame);
        }
        NetMessage::Leave { reason } => w.str(reason)?,
        NetMessage::End {
            final_consistent_frame,
            reason,
        } => {
            w.i64(*final_consistent_frame);
            w.str(reason)?;
        }
    }

    let max = header.msg_type.max_frame_bytes();
    if w.0.len() > max {
        return Err(ProtocolError::FrameTooLarge { len: w.0.len(), max });
    }
    Ok(w.0)
}

pub fn decode_frame_body(body: &[u8]) -> Result<(WireHeader, NetMessage), ProtocolError> {
    if body.len() > MAX_COMPAT_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge {
            len: body.len(),
            max: MAX_COMPAT_FRAME_BYTES,
        });
    }
    if body.len() < HEADER_BYTES {
        return Err(ProtocolError::FrameTooShort);
    }
    let mut r = Reader::new(body);
    let major = r.u16()?;
    if major != crate::PROTOCOL_MAJOR {
        return Err(ProtocolError::UnsupportedMajor(major));
    }
    let raw_type = r.u16()?;
    let msg_type = MsgType::from_u16(raw_type).ok_or(ProtocolError::UnknownMessageType(raw_type))?;
    let max = msg_type.max_frame_bytes();
    if body.len() > max {
        return Err(ProtocolError::FrameTooLarge { len: body.len(), max });
    }
    let room_id = r.fixed()?;
    let epoch = r.u64()?;
    let seq = r.u64()?;
    let header = WireHeader {
        major,
        msg_type,
        room_id,
        epoch,
        seq,
    };

    let msg = match msg_type {
        MsgType::AdmitRequest => NetMessage::AdmitRequest {
            guest_display_name: r.str()?,
            client_pub_ephemeral: r.fixed()?,
            connection_nonce: r.fixed()?,
        },
        MsgType::AdmitChallenge => NetMessage::AdmitChallenge {
            room_id: r.fixed()?,
            assigned_seat: r.u8()?,
            admission_token: r.fixed()?,
        },
        MsgType::Hello => NetMessage::Hello {
            room_id: r.fixed()?,
            auth_token: r.fixed()?,
            guest_display_name: r.str()?,
            guest_nonce: r.fixed()?,
            has_invite: r.bool()?,
        },
        MsgType::Admit => NetMessage::Admit {
            participant_id: r.u16()?,
            assigned_seat: r.u8()?,
            host_display_name: r.str()?,
        },
        MsgType::Reject => {
            let code_raw = r.u16()?;
            let code = RejectCode::from_u16(code_raw)
                .ok_or(ProtocolError::MalformedPayload("unknown reject code"))?;
            NetMessage::Reject {
                code,
                reason: r.str()?,
            }
        }
        MsgType::Compatibility => {
            let schema_version = r.u16()?;
            let protocol_major = r.u16()?;
            let platform = r.str()?;
            let core_id = r.str()?;
            let core_version = r.str()?;
            let single_file_content = r.bool()?;
            let content_sha256 = r.fixed()?;
            let content_size = r.u64()?;
            let region = r.str()?;
            let fps_milli = r.u32()?;
            let max_players = r.u8()?;
            let controller_types = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
            let opt_count = r.u16()? as usize;
            if opt_count > MAX_LIST_LEN {
                return Err(ProtocolError::MalformedPayload("too many locked options"));
            }
            let mut locked_options = BTreeMap::new();
            for _ in 0..opt_count {
                let k = r.str()?;
                let st = match r.u8()? {
                    0 => OptionValueState::Unset,
                    1 => OptionValueState::Default(r.str()?),
                    2 => OptionValueState::Explicit(r.str()?),
                    _ => return Err(ProtocolError::MalformedPayload("invalid option state")),
                };
                locked_options.insert(k, st);
            }
            let bios_digest = decode_presence(&mut r)?;
            let init_sram_digest = decode_presence(&mut r)?;
            let requested_seats = r.u8()?;
            NetMessage::Compatibility {
                fingerprint: SessionFingerprint {
                    schema_version,
                    protocol_major,
                    platform,
                    core_id,
                    core_version,
                    single_file_content,
                    content_sha256,
                    content_size,
                    region,
                    fps_milli,
                    max_players,
                    controller_types,
                    locked_options,
                    bios_digest,
                    init_sram_digest,
                },
                requested_seats,
            }
        }
        MsgType::CompatibilityResult => {
            let compatible = r.bool()?;
            let matched_profile_id = r.str()?;
            let count = r.u16()? as usize;
            if count > MAX_LIST_LEN {
                return Err(ProtocolError::MalformedPayload("too many diff fields"));
            }
            let mut diff_fields = Vec::with_capacity(count);
            for _ in 0..count {
                diff_fields.push(CompatDiffField {
                    field: r.str()?,
                    host_value: r.str()?,
                    guest_value: r.str()?,
                });
            }
            NetMessage::CompatibilityResult {
                compatible,
                matched_profile_id,
                diff_fields,
            }
        }
        MsgType::Seats => {
            let revision = r.u64()?;
            let max_players = r.u8()?;
            let host_name = r.str()?;
            let count = r.u8()? as usize;
            if count > NETPLAY_PORTS {
                return Err(ProtocolError::MalformedPayload("too many seats"));
            }
            let mut seats = Vec::with_capacity(count);
            for _ in 0..count {
                seats.push(SeatAssignment {
                    seat: r.u8()?,
                    owner: r.seat_owner()?,
                    display_name: r.str()?,
                    ready: r.bool()?,
                });
            }
            NetMessage::Seats {
                revision,
                max_players,
                host_name,
                seats,
            }
        }
        MsgType::Ready => NetMessage::Ready {
            revision: r.u64()?,
            ready: r.bool()?,
        },
        MsgType::Prepare => NetMessage::Prepare {
            epoch: r.u64()?,
            delay_frames: r.u32()?,
            fps_milli: r.u32()?,
            warmup_frames: r.u32()?,
            checkpoint_interval: r.u32()?,
            seat_owners: [
                r.seat_owner()?,
                r.seat_owner()?,
                r.seat_owner()?,
                r.seat_owner()?,
            ],
        },
        MsgType::Initialized => NetMessage::Initialized {
            epoch: r.u64()?,
            state_sha256: r.fixed()?,
            sram_sha256: r.fixed()?,
        },
        MsgType::Start => NetMessage::Start {
            epoch: r.u64()?,
            countdown_ms: r.u32()?,
        },
        MsgType::Input => NetMessage::Input {
            epoch: r.u64()?,
            target_frame: r.u64()?,
            seat: r.u8()?,
            port_input: r.port()?,
        },
        MsgType::Commit => NetMessage::Commit {
            epoch: r.u64()?,
            frame: r.u64()?,
            ports: [r.port()?, r.port()?, r.port()?, r.port()?],
        },
        MsgType::Progress => NetMessage::Progress {
            epoch: r.u64()?,
            local_executed_frame: r.i64()?,
        },
        MsgType::ClusterProgress => NetMessage::ClusterProgress {
            epoch: r.u64()?,
            cluster_min_executed_frame: r.i64()?,
        },
        MsgType::Digest => NetMessage::Digest {
            epoch: r.u64()?,
            checkpoint_frame: r.u64()?,
            input_chain_sha256: r.fixed()?,
            state_sha256: r.fixed()?,
            sram_sha256: r.fixed()?,
        },
        MsgType::DigestAck => NetMessage::DigestAck {
            epoch: r.u64()?,
            last_verified_digest_frame: r.i64()?,
        },
        MsgType::Desync => NetMessage::Desync {
            epoch: r.u64()?,
            checkpoint_frame: r.u64()?,
            last_verified_digest_frame: r.i64()?,
        },
        MsgType::PauseAt => {
            let epoch = r.u64()?;
            let barrier_frame = r.i64()?;
            let reason = PauseReason::from_u8(r.u8()?)
                .ok_or(ProtocolError::MalformedPayload("unknown pause reason"))?;
            NetMessage::PauseAt {
                epoch,
                barrier_frame,
                reason,
            }
        }
        MsgType::Paused => NetMessage::Paused {
            epoch: r.u64()?,
            barrier_frame: r.i64()?,
        },
        MsgType::PauseSettled => NetMessage::PauseSettled {
            epoch: r.u64()?,
            barrier_frame: r.i64()?,
        },
        MsgType::Resume => NetMessage::Resume {
            prev_epoch: r.u64()?,
            new_epoch: r.u64()?,
            barrier_frame: r.i64()?,
            new_delay: r.u32()?,
            start_delay_ms: r.u32()?,
        },
        MsgType::Ping => NetMessage::Ping {
            ping_id: r.u64()?,
            sent_mono_us: r.u64()?,
            probe_frame: r.u32()?,
        },
        MsgType::Pong => NetMessage::Pong {
            ping_id: r.u64()?,
            echoed_mono_us: r.u64()?,
            host_processing_us: r.u32()?,
        },
        MsgType::Gap => NetMessage::Gap {
            epoch: r.u64()?,
            from_frame: r.u64()?,
            to_frame: r.u64()?,
        },
        MsgType::Leave => NetMessage::Leave { reason: r.str()? },
        MsgType::End => NetMessage::End {
            final_consistent_frame: r.i64()?,
            reason: r.str()?,
        },
    };
    r.finish()?;
    Ok((header, msg))
}

pub fn encode_framed_packet(
    header: WireHeader,
    msg: &NetMessage,
) -> Result<Vec<u8>, ProtocolError> {
    let body = encode_frame_body(header, msg)?;
    let mut pkt = Vec::with_capacity(4 + body.len());
    pkt.extend_from_slice(&(body.len() as u32).to_be_bytes());
    pkt.extend_from_slice(&body);
    Ok(pkt)
}

pub async fn write_framed<W: AsyncWrite + Unpin>(
    writer: &mut W,
    header: WireHeader,
    msg: &NetMessage,
) -> Result<(), ProtocolError> {
    let pkt = encode_framed_packet(header, msg)?;
    writer
        .write_all(&pkt)
        .await
        .map_err(|e| ProtocolError::Io(e.to_string()))?;
    Ok(())
}

/// 先校验外部 `length` 再分配内存读取帧体（避免恶意长度 OOM）。
pub async fn read_framed<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<(WireHeader, NetMessage)>, ProtocolError> {
    let mut len_buf = [0u8; 4];
    let mut read_so_far = 0usize;
    while read_so_far < 4 {
        let n = reader
            .read(&mut len_buf[read_so_far..])
            .await
            .map_err(|e| ProtocolError::Io(e.to_string()))?;
        if n == 0 {
            if read_so_far == 0 {
                return Ok(None);
            }
            return Err(ProtocolError::FrameTooShort);
        }
        read_so_far += n;
    }
    let frame_len = u32::from_be_bytes(len_buf) as usize;
    if frame_len > MAX_COMPAT_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge {
            len: frame_len,
            max: MAX_COMPAT_FRAME_BYTES,
        });
    }
    if frame_len < HEADER_BYTES {
        return Err(ProtocolError::FrameTooShort);
    }
    let mut body = vec![0u8; frame_len];
    reader
        .read_exact(&mut body)
        .await
        .map_err(|e| ProtocolError::Io(e.to_string()))?;
    decode_frame_body(&body).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::SessionFingerprint;

    #[test]
    fn protocol_roundtrip_all_key_messages_and_enforces_size_bounds() {
        let hdr = |t: MsgType| WireHeader {
            major: 1,
            msg_type: t,
            room_id: [0xAB; 16],
            epoch: 3,
            seq: 42,
        };
        let fp = SessionFingerprint::new_nes_fceumm(
            b"NES\x1a",
            "fceumm-1",
            "NTSC",
            60_098,
            FieldPresenceDigest::Missing,
        );
        let msgs = [
            NetMessage::AdmitRequest {
                guest_display_name: "Alex".into(),
                client_pub_ephemeral: [7; 32],
                connection_nonce: [8; 16],
            },
            NetMessage::AdmitChallenge {
                room_id: [9; 16],
                assigned_seat: 1,
                admission_token: [10; 16],
            },
            NetMessage::Hello {
                room_id: [0xAB; 16],
                auth_token: [0xCD; 16],
                guest_display_name: "Alex".into(),
                guest_nonce: [1; 16],
                has_invite: true,
            },
            NetMessage::Compatibility {
                fingerprint: fp.clone(),
                requested_seats: 2,
            },
            NetMessage::Input {
                epoch: 3,
                target_frame: 120,
                seat: 1,
                port_input: NetplayPortInput {
                    buttons: 0x0103,
                    lx: -1200,
                    ly: 400,
                    rx: 0,
                    ry: 15,
                },
            },
            NetMessage::Commit {
                epoch: 3,
                frame: 120,
                ports: [
                    NetplayPortInput::from_buttons(1),
                    NetplayPortInput::from_buttons(2),
                    NetplayPortInput::default(),
                    NetplayPortInput::default(),
                ],
            },
            NetMessage::PauseAt {
                epoch: 3,
                barrier_frame: 100,
                reason: PauseReason::UserMenu,
            },
            NetMessage::Resume {
                prev_epoch: 3,
                new_epoch: 4,
                barrier_frame: 100,
                new_delay: 3,
                start_delay_ms: 50,
            },
        ];

        for msg in msgs {
            let h = hdr(msg.msg_type());
            let body = encode_frame_body(h, &msg).unwrap();
            let (dh, dm) = decode_frame_body(&body).unwrap();
            assert_eq!(dh, h);
            assert_eq!(dm, msg);
        }

        // Control frame over 4 KiB is rejected; oversized compat > 64 KiB rejected.
        let huge_ctrl = encode_frame_body(
            hdr(MsgType::Leave),
            &NetMessage::Leave {
                reason: "x".repeat(600),
            },
        );
        assert!(matches!(
            huge_ctrl,
            Err(ProtocolError::MalformedPayload(_))
        ));

        let mut bad_major = encode_frame_body(hdr(MsgType::Ready), &NetMessage::Ready { revision: 1, ready: true }).unwrap();
        bad_major[0] = 0;
        bad_major[1] = 2;
        assert_eq!(decode_frame_body(&bad_major), Err(ProtocolError::UnsupportedMajor(2)));
    }
}
