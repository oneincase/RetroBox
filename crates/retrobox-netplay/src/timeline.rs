//! 联机输入时间线、座位权属、幂等/冲突检测、600 帧诊断环与冷启动 `.trace` 序列化（`v1.0 §6`, `v1.1 §3.2`）。

use crate::protocol::SeatOwner;
use retrobox_domain::netplay::{NetplayPortInput, NETPLAY_PORTS};
use std::collections::{BTreeMap, VecDeque};

pub const MAX_INPUT_AHEAD_FRAMES: u64 = 12;
pub use retrobox_domain::netplay::NETPLAY_HISTORY_FRAMES as MAX_DIAGNOSTIC_HISTORY_FRAMES;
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
        self.committed.clear();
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

        if target_frame < self.next_commit_frame
            || target_frame
                > self
                    .next_commit_frame
                    .saturating_add(MAX_INPUT_AHEAD_FRAMES)
        {
            return InputIntakeOutcome::OutOfWindow {
                frame: target_frame,
                min_executed: min_executed_frame,
            };
        }
        let slots = self
            .pending
            .entry(target_frame)
            .or_insert([None; NETPLAY_PORTS]);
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
            if self.committed.len() > MAX_DIAGNOSTIC_HISTORY_FRAMES {
                self.committed.pop_first();
            }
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
            out.extend_from_slice(&trace_frame(ports));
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

// Only this thread may touch the temporary file, including flush on Drop.
// A cancelled room retains its permit until any pending disk operation returns.
static TRACE_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
const TRACE_BATCH: usize = 128;
const QUEUED_BATCHES: usize = 32;
type FrozenTrace = std::sync::Arc<[u8]>;
type TraceResult = Result<FrozenTrace, &'static str>;

enum TraceJob {
    Append(Vec<u8>),
    #[cfg(test)]
    Barrier(std::sync::mpsc::Sender<()>),
    Finish {
        checkpoint: u64,
        tail: Vec<u8>,
    },
}

struct TraceWriter {
    jobs: std::sync::mpsc::SyncSender<TraceJob>,
    result: std::sync::mpsc::Receiver<TraceResult>,
}

impl TraceWriter {
    fn start(
        hash: [u8; 32],
        open: impl FnOnce() -> std::io::Result<std::fs::File> + Send + 'static,
    ) -> Result<Self, &'static str> {
        use std::io::Write;
        let permit = TRACE_SLOTS
            .try_acquire()
            .map_err(|_| "trace writers busy")?;
        let (jobs, rx) = std::sync::mpsc::sync_channel(QUEUED_BATCHES);
        let (tx, result) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("retrobox-trace".into())
            .spawn(move || {
                let _permit = permit;
                let run = || {
                    let file = open().map_err(|_| "trace temporary file unavailable")?;
                    let mut buf = std::io::BufWriter::with_capacity(32 * 1024, file);
                    while let Ok(job) = rx.recv() {
                        let bytes = match &job {
                            #[cfg(test)]
                            TraceJob::Barrier(done) => {
                                let _ = done.send(());
                                continue;
                            }
                            TraceJob::Append(bytes) | TraceJob::Finish { tail: bytes, .. } => bytes,
                        };
                        buf.write_all(bytes).map_err(|_| "trace write failed")?;
                        if let TraceJob::Finish { checkpoint, .. } = job {
                            return read_prefix(buf, hash, checkpoint);
                        }
                    }
                    Err("trace cancelled")
                };
                let _ = tx.send(run());
            })
            .map_err(|_| "trace writer unavailable")?;
        Ok(Self { jobs, result })
    }
}

pub(crate) struct TraceRecorder {
    pub rom_sha256: [u8; 32],
    frames: u64,
    batch: Vec<u8>,
    writer: Option<TraceWriter>,
    finishing: bool,
    result: Option<TraceResult>,
}

impl TraceRecorder {
    pub fn new(rom_sha256: [u8; 32]) -> Self {
        Self {
            rom_sha256,
            frames: 0,
            batch: Vec::new(),
            writer: None,
            finishing: false,
            result: None,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.rom_sha256);
    }

    pub fn error(&self) -> Option<&'static str> {
        self.result.as_ref().and_then(|r| r.as_ref().err().copied())
    }

    fn finish(&mut self, result: TraceResult) {
        self.result = Some(result);
        self.writer = None;
    }

    fn enqueue(&mut self, job: TraceJob) {
        use std::sync::mpsc::TrySendError;
        if self.writer.is_none() {
            match TraceWriter::start(self.rom_sha256, tempfile::tempfile) {
                Ok(writer) => self.writer = Some(writer),
                Err(e) => return self.finish(Err(e)),
            }
        }
        let writer = self.writer.as_ref().unwrap();
        match writer.jobs.try_send(job) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => self.finish(Err("trace incomplete: disk queue full")),
            Err(TrySendError::Disconnected(_)) => {
                let result = writer
                    .result
                    .try_recv()
                    .unwrap_or(Err("trace writer stopped"));
                self.finish(result);
            }
        }
    }

    pub fn record(&mut self, frame: u64, ports: [NetplayPortInput; NETPLAY_PORTS]) {
        if self.result.is_some() || self.finishing {
            return;
        }
        if frame != self.frames {
            return self.finish(Err("trace incomplete: non-contiguous execution"));
        }
        self.batch.extend_from_slice(&trace_frame(&ports));
        self.frames += 1;
        if self.batch.len() == TRACE_BATCH * 40 {
            let batch = std::mem::take(&mut self.batch);
            self.enqueue(TraceJob::Append(batch));
        }
    }

    pub fn freeze(&mut self, checkpoint: u64) -> Option<TraceResult> {
        use std::sync::mpsc::TryRecvError;
        if self.result.is_none() && !self.finishing {
            if checkpoint >= self.frames {
                self.finish(Err("trace incomplete: checkpoint not executed"));
            } else {
                self.finishing = true;
                let tail = std::mem::take(&mut self.batch);
                self.enqueue(TraceJob::Finish { checkpoint, tail });
            }
        }
        if let Some(writer) = &self.writer {
            match writer.result.try_recv() {
                Ok(result) => self.finish(result),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => self.finish(Err("trace writer stopped")),
            }
        }
        self.result.clone()
    }
}

fn read_prefix(
    mut buf: std::io::BufWriter<std::fs::File>,
    hash: [u8; 32],
    checkpoint: u64,
) -> TraceResult {
    use std::io::{Read, Seek, Write};
    let count = checkpoint + 1;
    let len = usize::try_from(count)
        .ok()
        .and_then(|n| n.checked_mul(40))
        .and_then(|n| n.checked_add(48))
        .ok_or("trace length overflow")?;
    buf.flush().map_err(|_| "trace flush failed")?;
    let file = buf.get_mut();
    file.rewind().map_err(|_| "trace seek failed")?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| "trace too large")?;
    bytes.extend_from_slice(TRACE_MAGIC);
    bytes.extend_from_slice(&hash);
    bytes.extend_from_slice(&count.to_be_bytes());
    bytes.resize(len, 0);
    file.read_exact(&mut bytes[48..])
        .map_err(|_| "trace read failed")?;
    Ok(std::sync::Arc::<[u8]>::from(bytes))
}

fn trace_frame(ports: &[NetplayPortInput; NETPLAY_PORTS]) -> [u8; 40] {
    let mut out = [0; 40];
    for (bytes, port) in out.chunks_exact_mut(10).zip(ports) {
        bytes[..2].copy_from_slice(&port.buttons.to_be_bytes());
        for (dst, axis) in bytes[2..]
            .chunks_exact_mut(2)
            .zip([port.lx, port.ly, port.rx, port.ry])
        {
            dst.copy_from_slice(&axis.to_be_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_inputs_cannot_repopulate_history_or_survive_resume() {
        let mut seats = [SeatOwner::Empty; NETPLAY_PORTS];
        seats[0] = SeatOwner::Host;
        let mut timeline = TimelineHostCollector::new(1, seats);
        let input = NetplayPortInput::from_buttons(1);
        for frame in 0..100_000 {
            assert_eq!(
                timeline.push_input(1, frame, 0, SeatOwner::Host, input, frame as i64 - 1),
                InputIntakeOutcome::Accepted
            );
            assert_eq!(timeline.drain_ready_commits().len(), 1);
            assert!(timeline.committed.len() <= MAX_DIAGNOSTIC_HISTORY_FRAMES);
        }
        assert!(matches!(
            timeline.push_input(1, 1, 0, SeatOwner::Host, input, 99_999),
            InputIntakeOutcome::OutOfWindow { .. }
        ));
        assert!(timeline.pending.is_empty());
        assert_eq!(
            timeline.push_input(1, 99_999, 0, SeatOwner::Host, input, 99_999),
            InputIntakeOutcome::DuplicateIdempotent
        );
        timeline.reset_epoch(2, 100_003);
        assert!(timeline.committed.is_empty());
    }

    fn await_trace(trace: &mut TraceRecorder, checkpoint: u64) -> TraceResult {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(result) = trace.freeze(checkpoint) {
                return result;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn blocked_trace_disk_is_bounded_and_does_not_hold_up_rematch() {
        let mut trace = TraceRecorder::new([7; 32]);
        let (release, blocked) = std::sync::mpsc::channel();
        trace.writer = Some(
            TraceWriter::start(trace.rom_sha256, move || {
                let _ = blocked.recv_timeout(std::time::Duration::from_secs(5));
                tempfile::tempfile()
            })
            .unwrap(),
        );
        let ports = [NetplayPortInput::default(); NETPLAY_PORTS];
        for frame in 0..(TRACE_BATCH * (QUEUED_BATCHES + 1)) as u64 {
            trace.record(frame, ports);
        }
        assert_eq!(trace.error(), Some("trace incomplete: disk queue full"));
        assert_eq!(
            trace.freeze(59),
            Some(Err("trace incomplete: disk queue full"))
        );
        trace.reset();
        trace.record(0, ports);
        let bytes = await_trace(&mut trace, 0).unwrap();
        assert_eq!(OfflineTraceLog::decode(&bytes).unwrap().frames, vec![ports]);
        release.send(()).unwrap();
        assert_eq!(trace.freeze(0), Some(Ok(bytes)));
    }

    #[test]
    fn slow_disk_freeze_polls_without_blocking_and_reports_io_failure() {
        let mut trace = TraceRecorder::new([7; 32]);
        let (release, blocked) = std::sync::mpsc::channel();
        trace.writer = Some(
            TraceWriter::start(trace.rom_sha256, move || {
                blocked
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                Err(std::io::Error::other("simulated slow disk error"))
            })
            .unwrap(),
        );
        trace.record(0, [NetplayPortInput::default(); NETPLAY_PORTS]);
        assert!(trace.freeze(0).is_none());
        release.send(()).unwrap();
        assert_eq!(
            await_trace(&mut trace, 0),
            Err("trace temporary file unavailable")
        );
    }

    #[test]
    fn trace_spools_long_match_trims_tail_and_refuses_gaps() {
        let mut trace = TraceRecorder::new([1; 32]);
        let mut expected = OfflineTraceLog {
            rom_sha256: [1; 32],
            frames: Vec::new(),
        };
        for frame in 0..100_000 {
            let ports = [NetplayPortInput {
                buttons: frame as u16,
                lx: -32768,
                ly: -42,
                rx: 3,
                ry: 32767,
            }; NETPLAY_PORTS];
            trace.record(frame, ports);
            // This CPU-only producer can generate 100k frames in milliseconds.
            // Synchronize with the writer independently of scheduler speed.
            // The blocked-disk case above exercises the real saturation policy.
            if (frame + 1).is_multiple_of((TRACE_BATCH * QUEUED_BATCHES / 2) as u64) {
                let (tx, rx) = std::sync::mpsc::channel();
                trace.enqueue(TraceJob::Barrier(tx));
                rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            }
            if frame <= 99_959 {
                expected.frames.push(ports);
            }
        }
        assert!(trace.batch.len() < TRACE_BATCH * 40);
        assert_eq!(
            &*await_trace(&mut trace, 99_959).unwrap(),
            expected.encode()
        );
        trace.reset();
        trace.record(0, [NetplayPortInput::default(); NETPLAY_PORTS]);
        assert_eq!(
            OfflineTraceLog::decode(&await_trace(&mut trace, 0).unwrap())
                .unwrap()
                .frames
                .len(),
            1
        );
        trace.reset();
        trace.record(1, [NetplayPortInput::default(); NETPLAY_PORTS]);
        assert!(await_trace(&mut trace, 1).is_err());
        trace.reset();
        assert!(await_trace(&mut trace, 0).is_err());
    }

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
            col.push_input(
                1,
                0,
                0,
                SeatOwner::Guest { participant_id: 2 },
                NetplayPortInput::from_buttons(1),
                -1
            ),
            InputIntakeOutcome::UnauthorizedSeat { seat: 0 }
        );
        assert_eq!(
            col.push_input(
                1,
                0,
                0,
                SeatOwner::Host,
                NetplayPortInput::from_buttons(1),
                -1
            ),
            InputIntakeOutcome::Accepted
        );
        assert!(col.drain_ready_commits().is_empty()); // waiting for seat 1

        // Identical duplicate packet is idempotent.
        assert_eq!(
            col.push_input(
                1,
                0,
                0,
                SeatOwner::Host,
                NetplayPortInput::from_buttons(1),
                -1
            ),
            InputIntakeOutcome::DuplicateIdempotent
        );
        assert_eq!(
            col.push_input(
                1,
                0,
                1,
                SeatOwner::Guest { participant_id: 2 },
                NetplayPortInput::from_buttons(4),
                -1
            ),
            InputIntakeOutcome::Accepted
        );
        let ready = col.drain_ready_commits();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].0, 0);
        assert_eq!(ready[0].1[0].buttons, 1);
        assert_eq!(ready[0].1[1].buttons, 4);

        // Out of MAX_INPUT_AHEAD_FRAMES window (12) is rejected.
        assert_eq!(
            col.push_input(
                1,
                14,
                0,
                SeatOwner::Host,
                NetplayPortInput::from_buttons(0),
                0
            ),
            InputIntakeOutcome::OutOfWindow {
                frame: 14,
                min_executed: 0,
            }
        );

        // Conflicting input for already committed frame 0 freezes timeline.
        assert_eq!(
            col.push_input(
                1,
                0,
                1,
                SeatOwner::Guest { participant_id: 2 },
                NetplayPortInput::from_buttons(9),
                0
            ),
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
