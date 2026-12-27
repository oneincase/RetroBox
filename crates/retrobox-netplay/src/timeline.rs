//! 联机输入时间线、座位权属、幂等/冲突检测、600 帧诊断环与冷启动 `.trace` 序列化（`v1.0 §6`, `v1.1 §3.2`）。

use crate::protocol::SeatOwner;
use retrobox_domain::netplay::{NetplayPortInput, NETPLAY_PORTS};
use std::collections::{BTreeMap, VecDeque};

pub const MAX_INPUT_AHEAD_FRAMES: u64 = 12;
pub const MAX_DIAGNOSTIC_HISTORY_FRAMES: usize = 600;
const TRACE_MAGIC: &[u8; 8] = b"RBTRACE1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputIntakeOutcome {
    Accepted,
    DuplicateIdempotent,
    ConflictFrozen { frame: u64, seat: u8 },
    OutOfWindow { frame: u64, min_executed: i64 },
    UnauthorizedSeat { seat: u8 },
    InvalidEpoch { epoch: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineHostCollector {
    pub epoch: u64,
    pub seat_owners: [SeatOwner; NETPLAY_PORTS],
    pub next_commit_frame: u64,
    pending: BTreeMap<u64, [Option<NetplayPortInput>; NETPLAY_PORTS]>,
    committed: BTreeMap<u64, [NetplayPortInput; NETPLAY_PORTS]>,
    pub conflict_frozen: bool,
}

impl TimelineHostCollector {
    pub fn new(epoch: u64, seat_owners: [SeatOwner; NETPLAY_PORTS]) -> Self {
        Self {
            epoch,
            seat_owners,
            next_commit_frame: 0,
            pending: BTreeMap::new(),
            committed: BTreeMap::new(),
            conflict_frozen: false,
        }
    }

    pub fn reset_epoch(&mut self, new_epoch: u64, resume_from_frame: u64) {
        self.epoch = new_epoch;
        self.next_commit_frame = resume_from_frame;
        self.pending.clear();
        self.conflict_frozen = false;
    }

    fn is_seat_owned_by(&self, seat: u8, actor: SeatOwner) -> bool {
        let Some(expected) = self.seat_owners.get(seat as usize) else {
            return false;
        };
        *expected != SeatOwner::Empty && *expected == actor
    }

    /// 接入单个座位针对 `target_frame` 的输入；严格校验座位归属、代次、前瞻窗口、幂等与冲突冻结。
    pub fn push_input(
        &mut self,
        epoch: u64,
        target_frame: u64,
        seat: u8,
        actor: SeatOwner,
        input: NetplayPortInput,
        min_executed_frame: i64,
    ) -> InputIntakeOutcome {
        if self.conflict_frozen {
            return InputIntakeOutcome::ConflictFrozen {
                frame: target_frame,
                seat,
            };
        }
        if epoch != self.epoch {
            return InputIntakeOutcome::InvalidEpoch { epoch };
        }
        if !self.is_seat_owned_by(seat, actor) {
            return InputIntakeOutcome::UnauthorizedSeat { seat };
        }
        let window_ceil = if min_executed_frame < 0 {
            MAX_INPUT_AHEAD_FRAMES
        } else {
            min_executed_frame as u64 + MAX_INPUT_AHEAD_FRAMES
        };
        if target_frame > window_ceil {
            return InputIntakeOutcome::OutOfWindow {
                frame: target_frame,
                min_executed: min_executed_frame,
            };
        }

        if let Some(done) = self.committed.get(&target_frame) {
            let existing = done[seat as usize];
            if existing == input {
                return InputIntakeOutcome::DuplicateIdempotent;
            }
            self.conflict_frozen = true;
            return InputIntakeOutcome::ConflictFrozen {
                frame: target_frame,
                seat,
            };
        }

        let slots = self.pending.entry(target_frame).or_insert([None; NETPLAY_PORTS]);
        if let Some(prev) = slots[seat as usize] {
            if prev == input {
                return InputIntakeOutcome::DuplicateIdempotent;
            }
            self.conflict_frozen = true;
            return InputIntakeOutcome::ConflictFrozen {
                frame: target_frame,
                seat,
            };
        }
        slots[seat as usize] = Some(input);
        InputIntakeOutcome::Accepted
    }

    /// 连续构造已收齐所有占用座位输入的不可变 `Commit`（不会越过缺口）。
    pub fn drain_ready_commits(&mut self) -> Vec<(u64, [NetplayPortInput; NETPLAY_PORTS])> {
        if self.conflict_frozen {
            return Vec::new();
        }
        let mut ready = Vec::new();
        loop {
            let f = self.next_commit_frame;
            let Some(slots) = self.pending.get(&f) else {
                break;
            };
            let complete = (0..NETPLAY_PORTS).all(|idx| match self.seat_owners[idx] {
                SeatOwner::Empty => true,
                SeatOwner::Host | SeatOwner::Guest { .. } => slots[idx].is_some(),
            });
            if !complete {
                break;
            }
            let slots = self.pending.remove(&f).unwrap();
            let mut ports = [NetplayPortInput::default(); NETPLAY_PORTS];
            for idx in 0..NETPLAY_PORTS {
                ports[idx] = slots[idx].unwrap_or_default();
            }
            self.committed.insert(f, ports);
            self.next_commit_frame += 1;
            ready.push((f, ports));
        }
        ready
    }
}

/// 最近 600 帧受限诊断环形缓冲区（绝不包含完整个人路径或令牌）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticFrameRecord {
    pub epoch: u64,
    pub frame: u64,
    pub ports: [NetplayPortInput; NETPLAY_PORTS],
    pub input_chain_sha256: [u8; 32],
}

#[derive(Clone, Debug, Default)]
pub struct DiagnosticRingBuffer {
    records: VecDeque<DiagnosticFrameRecord>,
}

impl DiagnosticRingBuffer {
    pub fn push(&mut self, rec: DiagnosticFrameRecord) {
        if self.records.len() >= MAX_DIAGNOSTIC_HISTORY_FRAMES {
            self.records.pop_front();
        }
        self.records.push_back(rec);
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn items(&self) -> &VecDeque<DiagnosticFrameRecord> {
        &self.records
    }
}

/// 离线全量 `.trace` 输入记录：从冷启动帧 0 起顺序记录，用于 `v1.1 §3.2` 二分定位首个分叉帧。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfflineTraceLog {
    pub rom_sha256: [u8; 32],
    pub frames: Vec<[NetplayPortInput; NETPLAY_PORTS]>,
}

impl OfflineTraceLog {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + 32 + 8 + self.frames.len() * 40);
        out.extend_from_slice(TRACE_MAGIC);
        out.extend_from_slice(&self.rom_sha256);
        out.extend_from_slice(&(self.frames.len() as u64).to_be_bytes());
        for ports in &self.frames {
            for p in ports {
                out.extend_from_slice(&p.buttons.to_be_bytes());
                out.extend_from_slice(&p.lx.to_be_bytes());
                out.extend_from_slice(&p.ly.to_be_bytes());
                out.extend_from_slice(&p.rx.to_be_bytes());
                out.extend_from_slice(&p.ry.to_be_bytes());
            }
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() < 48 || &bytes[..8] != TRACE_MAGIC {
            return Err("invalid trace header");
        }
        let rom_sha256: [u8; 32] = bytes[8..40].try_into().unwrap();
        let count = u64::from_be_bytes(bytes[40..48].try_into().unwrap()) as usize;
        let expected_len = 48usize
            .checked_add(count.checked_mul(40).ok_or("trace length overflow")?)
            .ok_or("trace length overflow")?;
        if bytes.len() != expected_len {
            return Err("trace length mismatch");
        }
        let mut frames = Vec::with_capacity(count);
        let mut off = 48usize;
        for _ in 0..count {
            let mut ports = [NetplayPortInput::default(); NETPLAY_PORTS];
            for p in &mut ports {
                p.buttons = u16::from_be_bytes([bytes[off], bytes[off + 1]]);
                p.lx = i16::from_be_bytes([bytes[off + 2], bytes[off + 3]]);
                p.ly = i16::from_be_bytes([bytes[off + 4], bytes[off + 5]]);
                p.rx = i16::from_be_bytes([bytes[off + 6], bytes[off + 7]]);
                p.ry = i16::from_be_bytes([bytes[off + 8], bytes[off + 9]]);
                off += 10;
            }
            frames.push(ports);
        }
        Ok(Self { rom_sha256, frames })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collector_enforces_seat_ownership_idempotency_window_and_conflict_freeze() {
        let mut col = TimelineHostCollector::new(
            1,
            [
                SeatOwner::Host,
                SeatOwner::Guest { participant_id: 2 },
                SeatOwner::Empty,
                SeatOwner::Empty,
            ],
        );
        // Unauthorized guest trying to write host seat 0 is rejected.
        assert_eq!(
            col.push_input(1, 0, 0, SeatOwner::Guest { participant_id: 2 }, NetplayPortInput::from_buttons(1), -1),
            InputIntakeOutcome::UnauthorizedSeat { seat: 0 }
        );
        assert_eq!(
            col.push_input(1, 0, 0, SeatOwner::Host, NetplayPortInput::from_buttons(1), -1),
            InputIntakeOutcome::Accepted
        );
        assert!(col.drain_ready_commits().is_empty()); // waiting for seat 1

        // Identical duplicate packet is idempotent.
        assert_eq!(
            col.push_input(1, 0, 0, SeatOwner::Host, NetplayPortInput::from_buttons(1), -1),
            InputIntakeOutcome::DuplicateIdempotent
        );
        assert_eq!(
            col.push_input(1, 0, 1, SeatOwner::Guest { participant_id: 2 }, NetplayPortInput::from_buttons(4), -1),
            InputIntakeOutcome::Accepted
        );
        let ready = col.drain_ready_commits();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].0, 0);
        assert_eq!(ready[0].1[0].buttons, 1);
        assert_eq!(ready[0].1[1].buttons, 4);

        // Out of MAX_INPUT_AHEAD_FRAMES window (12) is rejected.
        assert_eq!(
            col.push_input(1, 14, 0, SeatOwner::Host, NetplayPortInput::from_buttons(0), 0),
            InputIntakeOutcome::OutOfWindow {
                frame: 14,
                min_executed: 0,
            }
        );

        // Conflicting input for already committed frame 0 freezes timeline.
        assert_eq!(
            col.push_input(1, 0, 1, SeatOwner::Guest { participant_id: 2 }, NetplayPortInput::from_buttons(9), 0),
            InputIntakeOutcome::ConflictFrozen { frame: 0, seat: 1 }
        );
        assert!(col.conflict_frozen);
    }

    #[test]
    fn offline_trace_and_ring_buffer_are_bounded_and_roundtrip() {
        let mut ring = DiagnosticRingBuffer::default();
        for f in 0..700u64 {
            ring.push(DiagnosticFrameRecord {
                epoch: 1,
                frame: f,
                ports: [NetplayPortInput::from_buttons(f as u16); NETPLAY_PORTS],
                input_chain_sha256: [f as u8; 32],
            });
        }
        assert_eq!(ring.len(), 600);
        assert_eq!(ring.items().front().unwrap().frame, 100);

        let log = OfflineTraceLog {
            rom_sha256: [0x55; 32],
            frames: vec![[NetplayPortInput::from_buttons(0x0101); NETPLAY_PORTS]; 5],
        };
        let decoded = OfflineTraceLog::decode(&log.encode()).unwrap();
        assert_eq!(decoded, log);
    }
}
