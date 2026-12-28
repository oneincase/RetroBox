//! 离线双进程联机确定性探针与自制 2P NES 基准 ROM 构建器（LAN-A 门禁验证）。
//!
//! 本模块提供：
//! 1. 3 个完全确定性的 2P 自制 iNES 测试 ROM（仅用于运行时离线基准与集成测试，不写入仓库）：
//!    - `joypad_echo`：读取 `$4016/$4017` 双端输入并驱动 OAM/调色板/滚屏；
//!    - `battery_sram_2p`：带电池记忆（`$6000-$6003`），不覆盖旧 SRAM 并按双端输入递推；
//!    - `apu_raster_2p`：驱动 APU Pulse 1/2 + Triangle 与 PPU 命名表/OAM/滚屏。
//! 2. 双独立进程 `Remote::start_netplay` 锁步驱动、`DIGEST` 巡检、无中间 `DIGEST` 对照组、
//!    以及 `[prev_ckpt+1 .. bad_ckpt]` 冷启动二分定位精确首发分叉帧。

use retrobox_domain::netplay::{
    sha256_bytes, InputChainHasher, LanIsolationConfig, NetplayPortInput, netplay_profile_for,
};
use retrobox_emulator::runtime::core_process::{NetplayFrameOutput, Remote, WorkerDigest};
use retrobox_video::graphics::Options as DisplayOptions;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const BTN_B: u16 = 1 << 0;
pub const BTN_Y: u16 = 1 << 1;
pub const BTN_SELECT: u16 = 1 << 2;
pub const BTN_START: u16 = 1 << 3;
pub const BTN_UP: u16 = 1 << 4;
pub const BTN_DOWN: u16 = 1 << 5;
pub const BTN_LEFT: u16 = 1 << 6;
pub const BTN_RIGHT: u16 = 1 << 7;
pub const BTN_A: u16 = 1 << 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomebrewSample {
    JoypadEcho,
    BatterySram2p,
    ApuRaster2p,
}

impl HomebrewSample {
    pub fn all() -> [Self; 3] {
        [Self::JoypadEcho, Self::BatterySram2p, Self::ApuRaster2p]
    }

    pub fn id(&self) -> &'static str {
        match self {
            Self::JoypadEcho => "joypad_echo",
            Self::BatterySram2p => "battery_sram_2p",
            Self::ApuRaster2p => "apu_raster_2p",
        }
    }

    pub fn has_battery(&self) -> bool {
        matches!(self, Self::BatterySram2p)
    }

    pub fn from_arg(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "1" | "joypad" | "joypad_echo" => Some(Self::JoypadEcho),
            "2" | "sram" | "battery" | "battery_sram" | "battery_sram_2p" => {
                Some(Self::BatterySram2p)
            }
            "3" | "apu" | "raster" | "apu_raster" | "apu_raster_2p" => Some(Self::ApuRaster2p),
            _ => None,
        }
    }

    pub fn rom_sha256_hex(&self) -> String {
        hex32(&sha256_bytes(&self.build_ines_rom()))
    }

    pub fn build_ines_rom(&self) -> Vec<u8> {
        build_homebrew_ines(*self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DivergencePoint {
    InitialPostWarmup,
    MatchFrame(u64),
}

#[derive(Clone, Debug)]
pub struct MismatchLocalization {
    pub point: DivergencePoint,
    pub kind: &'static str,
    pub digest_a: WorkerDigest,
    pub digest_b: WorkerDigest,
    pub video_a: [u8; 32],
    pub video_b: [u8; 32],
    pub audio_a: [u8; 32],
    pub audio_b: [u8; 32],
}

#[derive(Clone, Debug)]
pub struct ProbeError {
    pub message: String,
    pub localization: Option<MismatchLocalization>,
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)?;
        if let Some(loc) = &self.localization {
            write!(
                f,
                " [point={:?}, kind={}, state_a={}, state_b={}, sram_a={}, sram_b={}]",
                loc.point,
                loc.kind,
                &hex32(&loc.digest_a.state_sha256)[..12],
                &hex32(&loc.digest_b.state_sha256)[..12],
                &hex32(&loc.digest_a.sram_sha256)[..12],
                &hex32(&loc.digest_b.sram_sha256)[..12],
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for ProbeError {}

impl ProbeError {
    fn msg(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            localization: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProbeRunSummary {
    pub run_index: u32,
    pub frames: u64,
    pub elapsed_ms: u128,
    pub initial_digest: WorkerDigest,
    pub final_digest: WorkerDigest,
    pub final_video_sha256: [u8; 32],
    pub final_audio_sha256: [u8; 32],
    pub final_input_chain_sha256: [u8; 32],
    pub checkpoint_count: u64,
}

#[derive(Clone, Debug)]
pub struct ProbeReport {
    pub rom_sha256: String,
    pub runs: Vec<ProbeRunSummary>,
    pub switch_control_final_digest: Option<WorkerDigest>,
    pub switch_control_final_video_sha256: Option<[u8; 32]>,
    pub switch_control_final_audio_sha256: Option<[u8; 32]>,
    pub total_elapsed_ms: u128,
}

#[derive(Clone, Debug)]
pub struct ProbeConfig {
    pub exe_path: PathBuf,
    pub rom_path: PathBuf,
    pub platform: String,
    pub frames: u64,
    pub runs: u32,
    pub checkpoint_interval: u64,
    pub hash_av_interval: u64,
    pub switch_control: bool,
    pub check_av_equality: bool,
    pub trace_seed: u64,
    /// 可选单帧 B 端故障注入：`(match_frame, port_idx, xor_buttons)`，用于校验精确分叉帧定位。
    pub fault_injection_b: Option<(u64, usize, u16)>,
    pub display_a: DisplayOptions,
    pub display_b: DisplayOptions,
}

impl ProbeConfig {
    pub fn for_rom(exe_path: PathBuf, rom_path: PathBuf) -> Self {
        Self {
            exe_path,
            platform: retrobox_domain::netplay::lan_game_profile(&rom_path)
                .map_or("unknown", |p| p.platform).to_owned(),
            rom_path,
            frames: 100_000,
            runs: 3,
            checkpoint_interval: 60,
            hash_av_interval: 60,
            switch_control: true,
            check_av_equality: true,
            trace_seed: 0x2026_1227_cafe_babe,
            fault_injection_b: None,
            display_a: DisplayOptions::default(),
            display_b: DisplayOptions::default(),
        }
    }
}

pub fn hex32(bytes: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in bytes {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn digests_equal(a: &WorkerDigest, b: &WorkerDigest) -> bool {
    a.supported == b.supported
        && a.state_bytes == b.state_bytes
        && a.state_sha256 == b.state_sha256
        && a.has_sram == b.has_sram
        && a.sram_bytes == b.sram_bytes
        && a.sram_sha256 == b.sram_sha256
        && a.exec_count == b.exec_count
}

fn nes_button_mask_from_seed(v: u64) -> u16 {
    let mut out = 0u16;
    if v & 0b0000_0001 != 0 {
        out |= BTN_A;
    }
    if v & 0b0000_0010 != 0 {
        out |= BTN_B;
    }
    if v & 0b0000_0100 != 0 {
        out |= BTN_LEFT;
    } else if v & 0b0000_1000 != 0 {
        out |= BTN_RIGHT;
    }
    if v & 0b0001_0000 != 0 {
        out |= BTN_UP;
    } else if v & 0b0010_0000 != 0 {
        out |= BTN_DOWN;
    }
    if (v & 0b1111_0000_0000) == 0b1010_0000_0000 {
        out |= BTN_START;
    }
    if (v & 0b1111_0000_0000_0000) == 0b0101_0000_0000_0000 {
        out |= BTN_SELECT;
    }
    out
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// 为第 `frame` 帧（0 起始）生成确定性 2P 输入轨迹，覆盖单帧点按、连按保持、双端并发与空窗期。
pub fn scripted_2p_input(frame: u64, seed: u64) -> [NetplayPortInput; 4] {
    let phase = frame % 120;
    if phase >= 100 {
        // 周期性空窗 20 帧，验证松键与中立窗口确定性。
        return [NetplayPortInput::default(); 4];
    }
    let bucket_a = if phase < 40 { frame / 8 } else { frame };
    let bucket_b = if phase < 50 { frame / 10 } else { frame ^ 0x55 };
    let m1 = splitmix64(seed ^ bucket_a ^ 0x1111_2222_3333_4444);
    let m2 = splitmix64(seed ^ bucket_b ^ 0xAAAA_BBBB_CCCC_DDDD);
    [
        NetplayPortInput::from_buttons(nes_button_mask_from_seed(m1)),
        NetplayPortInput::from_buttons(nes_button_mask_from_seed(m2)),
        NetplayPortInput::default(),
        NetplayPortInput::default(),
    ]
}

fn probe_input(cfg: &ProbeConfig, frame: u64) -> [NetplayPortInput; 4] {
    if cfg.platform == "arcade" && frame < 620 {
        let buttons = match frame {
            220..=229 | 260..=269 | 300..=309 | 340..=349 => BTN_SELECT,
            380..=389 | 440..=449 | 520..=529 => BTN_START,
            _ => 0,
        };
        let pad = NetplayPortInput::from_buttons(buttons);
        return [pad, pad, Default::default(), Default::default()];
    }
    scripted_2p_input(frame, cfg.trace_seed)
}

fn apply_fault_injection(
    mut ports: [NetplayPortInput; 4],
    frame: u64,
    fault: Option<(u64, usize, u16)>,
) -> [NetplayPortInput; 4] {
    if let Some((target_frame, port_idx, xor_buttons)) = fault {
        if frame == target_frame && port_idx < ports.len() {
            ports[port_idx].buttons ^= xor_buttons;
        }
    }
    ports
}

struct IsolationPair {
    a: LanIsolationConfig,
    b: LanIsolationConfig,
}

impl Drop for IsolationPair {
    fn drop(&mut self) {
        let _ = self.a.cleanup();
        let _ = self.b.cleanup();
    }
}

fn unique_probe_tag(label: &str) -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("probe-{label}-{}-{nanos}-{n}", std::process::id())
}

fn spawn_pair(
    cfg: &ProbeConfig,
    warmup_frames: u32,
    tag: &str,
) -> Result<(IsolationPair, Remote, Remote), ProbeError> {
    let iso_a = LanIsolationConfig::create_under_temp(&format!("{tag}-a"), warmup_frames)
        .map_err(|e| ProbeError::msg(format!("create isolation A failed: {e}")))?;
    let iso_b = LanIsolationConfig::create_under_temp(&format!("{tag}-b"), warmup_frames)
        .map_err(|e| {
            let _ = iso_a.cleanup();
            ProbeError::msg(format!("create isolation B failed: {e}"))
        })?;
    let pair = IsolationPair { a: iso_a, b: iso_b };

    let (res_a, res_b) = std::thread::scope(|s| {
        let a = s.spawn(|| {
            Remote::start_netplay(
                &cfg.exe_path,
                &cfg.rom_path,
                &pair.a,
                &cfg.platform,
                cfg.display_a,
                None,
            )
        });
        let b = s.spawn(|| {
            Remote::start_netplay(
                &cfg.exe_path,
                &cfg.rom_path,
                &pair.b,
                &cfg.platform,
                cfg.display_b,
                None,
            )
        });
        (a.join(), b.join())
    });

    let remote_a = res_a
        .map_err(|_| ProbeError::msg("spawn worker A thread panicked"))?
        .map_err(|e| ProbeError::msg(format!("start_netplay A failed: {e}")))?;
    let remote_b = res_b
        .map_err(|_| ProbeError::msg("spawn worker B thread panicked"))?
        .map_err(|e| {
            remote_a.shutdown_and_wait();
            ProbeError::msg(format!("start_netplay B failed: {e}"))
        })?;

    Ok((pair, remote_a, remote_b))
}

fn query_digests(a: &Remote, b: &Remote) -> Result<(WorkerDigest, WorkerDigest), ProbeError> {
    let (ra, rb) = std::thread::scope(|s| {
        let ja = s.spawn(|| a.digest());
        let jb = s.spawn(|| b.digest());
        (ja.join(), jb.join())
    });
    let da = ra
        .map_err(|_| ProbeError::msg("digest A thread panicked"))?
        .map_err(|e| ProbeError::msg(format!("digest A failed: {e}")))?;
    let db = rb
        .map_err(|_| ProbeError::msg("digest B thread panicked"))?
        .map_err(|e| ProbeError::msg(format!("digest B failed: {e}")))?;
    Ok((da, db))
}

fn step_both(
    a: &Remote,
    b: &Remote,
    frame: u64,
    epoch: u64,
    ports_a: &[NetplayPortInput; 4],
    ports_b: &[NetplayPortInput; 4],
    hash_av: bool,
) -> Result<(NetplayFrameOutput, NetplayFrameOutput), ProbeError> {
    let (ra, rb) = std::thread::scope(|s| {
        let ja = s.spawn(|| a.step_netplay_frame(frame, epoch, ports_a, hash_av));
        let jb = s.spawn(|| b.step_netplay_frame(frame, epoch, ports_b, hash_av));
        (ja.join(), jb.join())
    });
    let oa = ra
        .map_err(|_| ProbeError::msg("step A thread panicked"))?
        .map_err(|e| ProbeError::msg(format!("step A frame {frame} failed: {e}")))?;
    let ob = rb
        .map_err(|_| ProbeError::msg("step B thread panicked"))?
        .map_err(|e| ProbeError::msg(format!("step B frame {frame} failed: {e}")))?;
    Ok((oa, ob))
}

fn warmup_and_begin(
    a: &Remote,
    b: &Remote,
    warmup_frames: u32,
) -> Result<(WorkerDigest, WorkerDigest), ProbeError> {
    let exec_pre_a = a
        .worker_exec_count()
        .map_err(|e| ProbeError::msg(format!("worker_exec_count A failed: {e}")))?;
    let exec_pre_b = b
        .worker_exec_count()
        .map_err(|e| ProbeError::msg(format!("worker_exec_count B failed: {e}")))?;
    if exec_pre_a != 0 || exec_pre_b != 0 {
        return Err(ProbeError::msg(format!(
            "pre-warmup exec_count non-zero: A={exec_pre_a}, B={exec_pre_b}"
        )));
    }
    for w in 0..warmup_frames {
        let (ra, rb) = std::thread::scope(|s| {
            let ja = s.spawn(|| a.netplay_warmup_step(false));
            let jb = s.spawn(|| b.netplay_warmup_step(false));
            (ja.join(), jb.join())
        });
        ra.map_err(|_| ProbeError::msg("warmup A panicked"))?
            .map_err(|e| ProbeError::msg(format!("warmup A step {w} failed: {e}")))?;
        rb.map_err(|_| ProbeError::msg("warmup B panicked"))?
            .map_err(|e| ProbeError::msg(format!("warmup B step {w} failed: {e}")))?;
    }
    a.begin_netplay_match()
        .map_err(|e| ProbeError::msg(format!("begin_netplay_match A failed: {e}")))?;
    b.begin_netplay_match()
        .map_err(|e| ProbeError::msg(format!("begin_netplay_match B failed: {e}")))?;
    let (da, db) = query_digests(a, b)?;
    if da.exec_count != warmup_frames as u64 || db.exec_count != warmup_frames as u64 {
        return Err(ProbeError::msg(format!(
            "post-warmup exec_count mismatch: expected {warmup_frames}, got A={}, B={}",
            da.exec_count, db.exec_count
        )));
    }
    Ok((da, db))
}

fn shutdown_pair(a: Remote, b: Remote, _pair: IsolationPair) {
    a.shutdown_and_wait();
    b.shutdown_and_wait();
}

/// 在已发现分叉区间 `[lo..=hi]` 上用冷启动二分定位最早分叉帧（同时检查状态、SRAM 与音视频输出）。
pub fn localize_first_diverging_frame(
    cfg: &ProbeConfig,
    warmup_frames: u32,
    lo_frame: u64,
    hi_frame: u64,
) -> Result<MismatchLocalization, ProbeError> {
    let mut lo = lo_frame;
    let mut hi = hi_frame;
    let mut best: Option<MismatchLocalization> = None;

    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let (pair, ra, rb) = spawn_pair(cfg, warmup_frames, &unique_probe_tag("bisect"))?;
        let res = (|| -> Result<Option<MismatchLocalization>, ProbeError> {
            let (init_a, init_b) = warmup_and_begin(&ra, &rb, warmup_frames)?;
            if !digests_equal(&init_a, &init_b) {
                return Ok(Some(MismatchLocalization {
                    point: DivergencePoint::InitialPostWarmup,
                    kind: "initial_digest",
                    digest_a: init_a,
                    digest_b: init_b,
                    video_a: [0; 32],
                    video_b: [0; 32],
                    audio_a: [0; 32],
                    audio_b: [0; 32],
                }));
            }
            for f in 0..=mid {
                let ports_a = probe_input(cfg, f);
                let ports_b = apply_fault_injection(ports_a, f, cfg.fault_injection_b);
                let need_av = cfg.check_av_equality && f >= lo;
                let (oa, ob) = step_both(&ra, &rb, f, 1, &ports_a, &ports_b, need_av)?;
                if need_av
                    && (oa.video_sha256 != ob.video_sha256 || oa.audio_sha256 != ob.audio_sha256)
                {
                    let (da, db) = query_digests(&ra, &rb)?;
                    let kind = if !digests_equal(&da, &db) {
                        "state_and_av"
                    } else {
                        "av_output"
                    };
                    return Ok(Some(MismatchLocalization {
                        point: DivergencePoint::MatchFrame(f),
                        kind,
                        digest_a: da,
                        digest_b: db,
                        video_a: oa.video_sha256,
                        video_b: ob.video_sha256,
                        audio_a: oa.audio_sha256,
                        audio_b: ob.audio_sha256,
                    }));
                }
            }
            let (da, db) = query_digests(&ra, &rb)?;
            if !digests_equal(&da, &db) {
                return Ok(Some(MismatchLocalization {
                    point: DivergencePoint::MatchFrame(mid),
                    kind: "state_or_sram",
                    digest_a: da,
                    digest_b: db,
                    video_a: [0; 32],
                    video_b: [0; 32],
                    audio_a: [0; 32],
                    audio_b: [0; 32],
                }));
            }
            Ok(None)
        })();
        shutdown_pair(ra, rb, pair);
        match res? {
            Some(loc) => match loc.point {
                DivergencePoint::InitialPostWarmup => return Ok(loc),
                DivergencePoint::MatchFrame(f) => {
                    best = Some(loc);
                    if f == 0 {
                        break;
                    }
                    hi = f - 1;
                }
            },
            None => {
                lo = mid + 1;
            }
        }
    }

    best.ok_or_else(|| ProbeError::msg("bisect could not reproduce divergence"))
}

fn run_single_pair(
    cfg: &ProbeConfig,
    rom_sha256: &str,
    warmup_frames: u32,
    run_index: u32,
    checkpoint_interval: u64,
    hash_av_interval: u64,
    tag: &str,
) -> Result<ProbeRunSummary, ProbeError> {
    if cfg.frames == 0 {
        return Err(ProbeError::msg("frames must be >= 1"));
    }
    let started = Instant::now();
    let (pair, ra, rb) = spawn_pair(cfg, warmup_frames, tag)?;
    let run_res = (|| -> Result<ProbeRunSummary, ProbeError> {
        let (initial_a, initial_b) = warmup_and_begin(&ra, &rb, warmup_frames)?;
        if !initial_a.supported || !digests_equal(&initial_a, &initial_b) {
            return Err(ProbeError {
                message: "initial post-warmup digests differ".to_owned(),
                localization: Some(MismatchLocalization {
                    point: DivergencePoint::InitialPostWarmup,
                    kind: "initial_digest",
                    digest_a: initial_a,
                    digest_b: initial_b,
                    video_a: [0; 32],
                    video_b: [0; 32],
                    audio_a: [0; 32],
                    audio_b: [0; 32],
                }),
            });
        }

        let mut chain = InputChainHasher::new(rom_sha256, 1);
        let mut last_ok_frame: Option<u64> = None;
        let mut checkpoint_count = 0u64;
        let mut final_digest = initial_a.clone();
        let mut final_video = [0u8; 32];
        let mut final_audio = [0u8; 32];

        for f in 0..cfg.frames {
            let ports_a = probe_input(cfg, f);
            let ports_b = apply_fault_injection(ports_a, f, cfg.fault_injection_b);
            let _ = chain.advance(f, 1, &ports_a);
            let is_last = f + 1 == cfg.frames;
            let is_ckpt = checkpoint_interval > 0 && ((f + 1) % checkpoint_interval == 0);
            let hash_av =
                is_last || (hash_av_interval > 0 && ((f + 1) % hash_av_interval == 0)) || is_ckpt;

            let (oa, ob) = step_both(&ra, &rb, f, 1, &ports_a, &ports_b, hash_av)?;
            if is_last {
                final_video = oa.video_sha256;
                final_audio = oa.audio_sha256;
            }
            if hash_av
                && cfg.check_av_equality
                && (oa.video_sha256 != ob.video_sha256 || oa.audio_sha256 != ob.audio_sha256)
            {
                return Err(ProbeError {
                    message: format!(
                        "AV mismatch detected after ok frame {:?} at frame {f}; localizing",
                        last_ok_frame
                    ),
                    localization: Some(MismatchLocalization {
                        point: DivergencePoint::MatchFrame(f),
                        kind: "av_mismatch_window",
                        digest_a: initial_a.clone(),
                        digest_b: initial_b.clone(),
                        video_a: oa.video_sha256,
                        video_b: ob.video_sha256,
                        audio_a: oa.audio_sha256,
                        audio_b: ob.audio_sha256,
                    }),
                });
            }

            if is_ckpt || is_last {
                let (da, db) = query_digests(&ra, &rb)?;
                checkpoint_count += 1;
                if !digests_equal(&da, &db) {
                    return Err(ProbeError {
                        message: format!("worker digest mismatch at frame {f}; localizing"),
                        localization: Some(MismatchLocalization {
                            point: DivergencePoint::MatchFrame(f),
                            kind: "digest_mismatch_window",
                            digest_a: da,
                            digest_b: db,
                            video_a: oa.video_sha256,
                            video_b: ob.video_sha256,
                            audio_a: oa.audio_sha256,
                            audio_b: ob.audio_sha256,
                        }),
                    });
                }
                last_ok_frame = Some(f);
                if is_last {
                    final_digest = da;
                }
            }
        }

        Ok(ProbeRunSummary {
            run_index,
            frames: cfg.frames,
            elapsed_ms: started.elapsed().as_millis(),
            initial_digest: initial_a,
            final_digest,
            final_video_sha256: final_video,
            final_audio_sha256: final_audio,
            final_input_chain_sha256: chain.current_hash(),
            checkpoint_count,
        })
    })();
    shutdown_pair(ra, rb, pair);

    match run_res {
        Ok(ok) => Ok(ok),
        Err(mut err) => {
            if let Some(loc) = &err.localization {
                if let DivergencePoint::MatchFrame(bad_f) = loc.point {
                    let window_lo = if bad_f == 0 {
                        0
                    } else if checkpoint_interval > 0 {
                        let prev = (bad_f / checkpoint_interval) * checkpoint_interval;
                        prev.saturating_sub(checkpoint_interval)
                    } else {
                        0
                    };
                    if let Ok(exact) =
                        localize_first_diverging_frame(cfg, warmup_frames, window_lo, bad_f)
                    {
                        err.message = format!(
                            "mismatch first localized at {:?} ({})",
                            exact.point, exact.kind
                        );
                        err.localization = Some(exact);
                    }
                }
            }
            Err(err)
        }
    }
}

/// 执行完整的双进程离线确定性探针（多冷启动对比 + 可选无中间 DIGEST 对照组 + 失败二分定位）。
pub fn run_dual_process_probe(cfg: &ProbeConfig) -> Result<ProbeReport, ProbeError> {
    let profile = netplay_profile_for(&cfg.platform).ok_or_else(|| {
        ProbeError::msg(format!("unsupported netplay platform: {}", cfg.platform))
    })?;
    let rom_bytes = std::fs::read(&cfg.rom_path)
        .map_err(|e| ProbeError::msg(format!("read ROM {} failed: {e}", cfg.rom_path.display())))?;
    let rom_sha256 = hex32(&sha256_bytes(&rom_bytes));
    let total_started = Instant::now();

    let mut runs: Vec<ProbeRunSummary> = Vec::with_capacity(cfg.runs as usize);
    for r in 0..cfg.runs.max(1) {
        let summary = run_single_pair(
            cfg,
            &rom_sha256,
            profile.warmup_frames,
            r,
            cfg.checkpoint_interval,
            cfg.hash_av_interval,
            &unique_probe_tag(&format!("run{r}")),
        )?;
        if let Some(baseline) = runs.first() {
            if !digests_equal(&baseline.initial_digest, &summary.initial_digest) {
                return Err(ProbeError::msg(format!(
                    "cold-start run {r} initial digest diverged from run 0"
                )));
            }
            if !digests_equal(&baseline.final_digest, &summary.final_digest) {
                return Err(ProbeError::msg(format!(
                    "cold-start run {r} final digest diverged from run 0"
                )));
            }
            if baseline.final_video_sha256 != summary.final_video_sha256
                || baseline.final_audio_sha256 != summary.final_audio_sha256
            {
                return Err(ProbeError::msg(format!(
                    "cold-start run {r} final A/V digest diverged from run 0"
                )));
            }
        }
        runs.push(summary);
    }

    let (switch_digest, switch_video, switch_audio) = if cfg.switch_control {
        let baseline = &runs[0];
        let ctrl = run_single_pair(
            cfg,
            &rom_sha256,
            profile.warmup_frames,
            cfg.runs,
            0,
            0,
            &unique_probe_tag("switchctl"),
        )?;
        if !digests_equal(&baseline.final_digest, &ctrl.final_digest) {
            return Err(ProbeError::msg(
                "switch-control (no intermediate DIGEST) final digest diverged from checkpointed baseline",
            ));
        }
        if baseline.final_video_sha256 != ctrl.final_video_sha256
            || baseline.final_audio_sha256 != ctrl.final_audio_sha256
        {
            return Err(ProbeError::msg(
                "switch-control (no intermediate DIGEST) final A/V digest diverged from checkpointed baseline",
            ));
        }
        (
            Some(ctrl.final_digest),
            Some(ctrl.final_video_sha256),
            Some(ctrl.final_audio_sha256),
        )
    } else {
        (None, None, None)
    };

    Ok(ProbeReport {
        rom_sha256,
        runs,
        switch_control_final_digest: switch_digest,
        switch_control_final_video_sha256: switch_video,
        switch_control_final_audio_sha256: switch_audio,
        total_elapsed_ms: total_started.elapsed().as_millis(),
    })
}

/// CLI 入口：`retrobox --netplay-probe [--sample 1|2|3|all] [--rom <path>] [--frames N] [--runs R] [--checkpoint C] [--av-interval A] [--no-switch-control] [--verify-localize]`
pub fn run_cli(args: &[OsString]) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("netplay-probe: current_exe failed: {e}");
            return 2;
        }
    };

    let mut rom_path: Option<PathBuf> = None;
    let mut samples = vec![HomebrewSample::JoypadEcho];
    let mut frames = 100_000u64;
    let mut runs = 3u32;
    let mut checkpoint = 60u64;
    let mut av_interval = 60u64;
    let mut switch_control = true;
    let mut verify_localize = false;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].to_string_lossy();
        match arg.as_ref() {
            "--rom" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("netplay-probe: --rom requires a path");
                    return 2;
                }
                rom_path = Some(PathBuf::from(&args[i]));
            }
            "--sample" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("netplay-probe: --sample requires 1|2|3|all");
                    return 2;
                }
                let val = args[i].to_string_lossy();
                if val.eq_ignore_ascii_case("all") {
                    samples = HomebrewSample::all().to_vec();
                } else if let Some(s) = HomebrewSample::from_arg(&val) {
                    samples = vec![s];
                } else {
                    eprintln!("netplay-probe: unknown sample `{val}`");
                    return 2;
                }
            }
            "--frames" => {
                i += 1;
                frames = args.get(i).and_then(|s| s.to_string_lossy().parse().ok()).unwrap_or(0);
                if frames == 0 {
                    eprintln!("netplay-probe: invalid --frames");
                    return 2;
                }
            }
            "--runs" => {
                i += 1;
                runs = args.get(i).and_then(|s| s.to_string_lossy().parse().ok()).unwrap_or(0);
                if runs == 0 {
                    eprintln!("netplay-probe: invalid --runs");
                    return 2;
                }
            }
            "--checkpoint" => {
                i += 1;
                checkpoint = args
                    .get(i)
                    .and_then(|s| s.to_string_lossy().parse().ok())
                    .unwrap_or(60);
            }
            "--av-interval" => {
                i += 1;
                av_interval = args
                    .get(i)
                    .and_then(|s| s.to_string_lossy().parse().ok())
                    .unwrap_or(60);
            }
            "--no-switch-control" => switch_control = false,
            "--verify-localize" => verify_localize = true,
            other => {
                eprintln!("netplay-probe: unknown flag `{other}`");
                return 2;
            }
        }
        i += 1;
    }

    if let Some(rom) = rom_path {
        let mut cfg = ProbeConfig::for_rom(exe, rom);
        cfg.frames = frames;
        cfg.runs = runs;
        cfg.checkpoint_interval = checkpoint;
        cfg.hash_av_interval = av_interval;
        cfg.switch_control = switch_control;
        return match run_and_print("custom-rom", &cfg, verify_localize) {
            Ok(()) => 0,
            Err(code) => code,
        };
    }

    let tmp_dir = std::env::temp_dir().join(unique_probe_tag("roms"));
    if let Err(e) = std::fs::create_dir_all(&tmp_dir) {
        eprintln!("netplay-probe: failed to create temp ROM dir: {e}");
        return 1;
    }
    let mut exit_code = 0i32;
    for sample in samples {
        let rom_file = tmp_dir.join(format!("{}.nes", sample.id()));
        if let Err(e) = std::fs::write(&rom_file, sample.build_ines_rom()) {
            eprintln!("netplay-probe: write sample failed: {e}");
            exit_code = 1;
            break;
        }
        let mut cfg = ProbeConfig::for_rom(exe.clone(), rom_file);
        cfg.frames = frames;
        cfg.runs = runs;
        cfg.checkpoint_interval = checkpoint;
        cfg.hash_av_interval = av_interval;
        cfg.switch_control = switch_control;
        if let Err(code) = run_and_print(sample.id(), &cfg, verify_localize) {
            exit_code = code;
            break;
        }
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
    exit_code
}

fn run_and_print(name: &str, cfg: &ProbeConfig, verify_localize: bool) -> Result<(), i32> {
    match run_dual_process_probe(cfg) {
        Ok(rep) => {
            let r0 = &rep.runs[0];
            println!(
                "PASS sample={} rom_sha256={} frames={} runs={} ckpts={} total_ms={} state_sha256={} sram_sha256={} video_sha256={} audio_sha256={} switch_control={}",
                name,
                &rep.rom_sha256[..16],
                cfg.frames,
                rep.runs.len(),
                r0.checkpoint_count,
                rep.total_elapsed_ms,
                &hex32(&r0.final_digest.state_sha256)[..16],
                &hex32(&r0.final_digest.sram_sha256)[..16],
                &hex32(&r0.final_video_sha256)[..16],
                &hex32(&r0.final_audio_sha256)[..16],
                rep.switch_control_final_digest.is_some(),
            );
            for r in &rep.runs {
                println!(
                    "  run={} ms={} init_state={} final_state={} final_sram={}",
                    r.run_index,
                    r.elapsed_ms,
                    &hex32(&r.initial_digest.state_sha256)[..12],
                    &hex32(&r.final_digest.state_sha256)[..12],
                    &hex32(&r.final_digest.sram_sha256)[..12],
                );
            }
            if verify_localize {
                let target_f = if cfg.platform == "arcade" { 568 } else { (cfg.frames / 2).min(137) };
                let mut bad_cfg = cfg.clone();
                bad_cfg.frames = target_f + 40;
                bad_cfg.runs = 1;
                bad_cfg.switch_control = false;
                let button = match cfg.platform.as_str() {
                    "nes" => BTN_A,
                    "arcade" => BTN_RIGHT | BTN_B,
                    _ => BTN_RIGHT,
                };
                bad_cfg.fault_injection_b = Some((target_f, 1, button));
                match run_dual_process_probe(&bad_cfg) {
                    Ok(_) => {
                        eprintln!("FAIL verify_localize: injected fault at frame {target_f} did not trigger mismatch");
                        return Err(1);
                    }
                    Err(err) => {
                        if let Some(loc) = err.localization {
                            if loc.point != DivergencePoint::MatchFrame(target_f) {
                                eprintln!(
                                    "FAIL verify_localize: expected frame {target_f}, localized {:?}",
                                    loc.point
                                );
                                return Err(1);
                            }
                            println!(
                                "PASS verify_localize sample={} injected_frame={} localized={:?} kind={}",
                                name, target_f, loc.point, loc.kind
                            );
                        } else {
                            eprintln!("FAIL verify_localize: missing localization: {err}");
                            return Err(1);
                        }
                    }
                }
            }
            Ok(())
        }
        Err(err) => {
            eprintln!("FAIL sample={name}: {err}");
            Err(1)
        }
    }
}

// ---------------------------------------------------------------------------
// 极简 6502 双遍汇编器与 3 个确定性 2P NES 测试 ROM 构建
// ---------------------------------------------------------------------------

enum FixupKind {
    Abs(String),
    Rel(String),
}

struct Fixup {
    offset: usize,
    pc_after: u16,
    kind: FixupKind,
}

struct Asm6502 {
    base: u16,
    buf: Vec<u8>,
    labels: HashMap<String, u16>,
    fixups: Vec<Fixup>,
}

impl Asm6502 {
    fn new(base: u16) -> Self {
        Self {
            base,
            buf: Vec::new(),
            labels: HashMap::new(),
            fixups: Vec::new(),
        }
    }

    fn pc(&self) -> u16 {
        self.base + self.buf.len() as u16
    }

    fn label(&mut self, name: &str) {
        let addr = self.pc();
        self.labels.insert(name.to_owned(), addr);
    }

    fn emit(&mut self, b: u8) {
        self.buf.push(b);
    }

    fn emit_u16_label(&mut self, label: &str) {
        let offset = self.buf.len();
        self.buf.extend_from_slice(&[0, 0]);
        self.fixups.push(Fixup {
            offset,
            pc_after: self.pc(),
            kind: FixupKind::Abs(label.to_owned()),
        });
    }

    fn branch(&mut self, op: u8, label: &str) {
        self.emit(op);
        let offset = self.buf.len();
        self.emit(0);
        self.fixups.push(Fixup {
            offset,
            pc_after: self.pc(),
            kind: FixupKind::Rel(label.to_owned()),
        });
    }

    fn op_u8(&mut self, op: u8, v: u8) {
        self.emit(op);
        self.emit(v);
    }

    fn op_u16(&mut self, op: u8, addr: u16) {
        self.emit(op);
        self.emit((addr & 0xFF) as u8);
        self.emit((addr >> 8) as u8);
    }

    fn sei(&mut self) { self.emit(0x78); }
    fn cld(&mut self) { self.emit(0xD8); }
    fn clc(&mut self) { self.emit(0x18); }
    fn txs(&mut self) { self.emit(0x9A); }
    fn inx(&mut self) { self.emit(0xE8); }
    fn dex(&mut self) { self.emit(0xCA); }
    fn dey(&mut self) { self.emit(0x88); }
    fn pha(&mut self) { self.emit(0x48); }
    fn pla(&mut self) { self.emit(0x68); }
    fn txa(&mut self) { self.emit(0x8A); }
    fn tya(&mut self) { self.emit(0x98); }
    fn tax(&mut self) { self.emit(0xAA); }
    fn tay(&mut self) { self.emit(0xA8); }
    fn asl_a(&mut self) { self.emit(0x0A); }
    fn lsr_a(&mut self) { self.emit(0x4A); }
    fn rti(&mut self) { self.emit(0x40); }
    fn rts(&mut self) { self.emit(0x60); }

    fn lda_imm(&mut self, v: u8) { self.op_u8(0xA9, v); }
    fn ldx_imm(&mut self, v: u8) { self.op_u8(0xA2, v); }
    fn ldy_imm(&mut self, v: u8) { self.op_u8(0xA0, v); }
    fn lda_zp(&mut self, zp: u8) { self.op_u8(0xA5, zp); }
    fn sta_zp(&mut self, zp: u8) { self.op_u8(0x85, zp); }
    fn sta_zp_x(&mut self, zp: u8) { self.op_u8(0x95, zp); }
    fn lda_abs(&mut self, addr: u16) { self.op_u16(0xAD, addr); }
    fn sta_abs(&mut self, addr: u16) { self.op_u16(0x8D, addr); }
    fn sta_abs_x(&mut self, addr: u16) { self.op_u16(0x9D, addr); }
    fn stx_abs(&mut self, addr: u16) { self.op_u16(0x8E, addr); }
    fn inc_zp(&mut self, zp: u8) { self.op_u8(0xE6, zp); }
    fn inc_abs(&mut self, addr: u16) { self.op_u16(0xEE, addr); }
    fn rol_zp(&mut self, zp: u8) { self.op_u8(0x26, zp); }
    fn adc_imm(&mut self, v: u8) { self.op_u8(0x69, v); }
    fn adc_zp(&mut self, zp: u8) { self.op_u8(0x65, zp); }
    fn eor_imm(&mut self, v: u8) { self.op_u8(0x49, v); }
    fn eor_zp(&mut self, zp: u8) { self.op_u8(0x45, zp); }
    fn eor_abs(&mut self, addr: u16) { self.op_u16(0x4D, addr); }
    fn and_imm(&mut self, v: u8) { self.op_u8(0x29, v); }
    fn ora_imm(&mut self, v: u8) { self.op_u8(0x09, v); }
    fn bit_abs(&mut self, addr: u16) { self.op_u16(0x2C, addr); }
    fn cmp_imm(&mut self, v: u8) { self.op_u8(0xC9, v); }
    fn bpl(&mut self, label: &str) { self.branch(0x10, label); }
    fn bne(&mut self, label: &str) { self.branch(0xD0, label); }
    fn bcc(&mut self, label: &str) { self.branch(0x90, label); }
    fn jmp(&mut self, label: &str) {
        self.emit(0x4C);
        self.emit_u16_label(label);
    }
    fn jsr(&mut self, label: &str) {
        self.emit(0x20);
        self.emit_u16_label(label);
    }

    fn finish_nrom128(mut self, nmi: &str, reset: &str, irq: &str) -> Vec<u8> {
        let mut prg = vec![0xEAu8; 16384];
        for fix in &self.fixups {
            match &fix.kind {
                FixupKind::Abs(lbl) => {
                    let addr = *self
                        .labels
                        .get(lbl)
                        .unwrap_or_else(|| panic!("missing 6502 label {lbl}"));
                    self.buf[fix.offset] = (addr & 0xFF) as u8;
                    self.buf[fix.offset + 1] = (addr >> 8) as u8;
                }
                FixupKind::Rel(lbl) => {
                    let addr = *self
                        .labels
                        .get(lbl)
                        .unwrap_or_else(|| panic!("missing 6502 label {lbl}"));
                    let diff = addr as i32 - fix.pc_after as i32;
                    assert!(
                        (-128..=127).contains(&diff),
                        "6502 branch `{lbl}` out of range: {diff}"
                    );
                    self.buf[fix.offset] = (diff as i8) as u8;
                }
            }
        }
        assert!(self.buf.len() <= 0x3FFA, "PRG code overflow");
        prg[..self.buf.len()].copy_from_slice(&self.buf);

        let nmi_addr = self.labels[nmi];
        let reset_addr = self.labels[reset];
        let irq_addr = self.labels[irq];
        prg[0x3FFA..0x3FFC].copy_from_slice(&nmi_addr.to_le_bytes());
        prg[0x3FFC..0x3FFE].copy_from_slice(&reset_addr.to_le_bytes());
        prg[0x3FFE..0x4000].copy_from_slice(&irq_addr.to_le_bytes());
        prg
    }
}

fn build_chr_rom_8k() -> Vec<u8> {
    let mut chr = vec![0u8; 8192];
    // Tile 1: solid color 1 (plane 0 = 0xFF, plane 1 = 0x00)
    chr[16..24].fill(0xFF);
    // Tile 2: checkerboard (sprite P1)
    for row in 0..8 {
        chr[32 + row] = if row % 2 == 0 { 0xAA } else { 0x55 };
        chr[32 + 8 + row] = if row % 2 == 0 { 0x55 } else { 0xAA };
    }
    // Tile 3: border box (sprite P2)
    for row in 0..8 {
        let p = if row == 0 || row == 7 { 0xFF } else { 0x81 };
        chr[48 + row] = p;
        chr[48 + 8 + row] = p;
    }
    chr
}

fn build_homebrew_ines(sample: HomebrewSample) -> Vec<u8> {
    let mut a = Asm6502::new(0xC000);

    a.label("reset");
    a.sei();
    a.cld();
    a.lda_imm(0x40);
    a.sta_abs(0x4017); // disable APU frame IRQ
    a.ldx_imm(0xFF);
    a.txs();
    a.inx(); // X = 0
    a.stx_abs(0x2000); // NMI off
    a.stx_abs(0x2001); // rendering off
    a.stx_abs(0x4010); // DMC IRQ off

    a.bit_abs(0x2002);
    a.label("vwait1");
    a.bit_abs(0x2002);
    a.bpl("vwait1");

    // Clear ZP ($00..$FF) and initialize OAM shadow ($0200..$02FF) hidden at Y=$FE
    a.ldx_imm(0x00);
    a.label("clear_mem");
    a.lda_imm(0x00);
    a.sta_zp_x(0x00);
    a.lda_imm(0xFE);
    a.sta_abs_x(0x0200);
    a.inx();
    a.bne("clear_mem");

    // Two controllable sprites: OAM[0] (P1) and OAM[1] (P2)
    a.lda_imm(0x40);
    a.sta_abs(0x0200);
    a.lda_imm(0x02);
    a.sta_abs(0x0201);
    a.lda_imm(0x00);
    a.sta_abs(0x0202);
    a.lda_imm(0x50);
    a.sta_abs(0x0203);

    a.lda_imm(0x80);
    a.sta_abs(0x0204);
    a.lda_imm(0x03);
    a.sta_abs(0x0205);
    a.lda_imm(0x01);
    a.sta_abs(0x0206);
    a.lda_imm(0xA0);
    a.sta_abs(0x0207);

    a.label("vwait2");
    a.bit_abs(0x2002);
    a.bpl("vwait2");

    // Palette $3F00..$3F17 (visible BG + Sprite colors)
    a.bit_abs(0x2002);
    a.lda_imm(0x3F);
    a.sta_abs(0x2006);
    a.lda_imm(0x00);
    a.sta_abs(0x2006);
    for color in [0x0F, 0x11, 0x21, 0x30, 0x0F, 0x16, 0x27, 0x37] {
        a.lda_imm(color);
        a.sta_abs(0x2007);
    }
    a.bit_abs(0x2002);
    a.lda_imm(0x3F);
    a.sta_abs(0x2006);
    a.lda_imm(0x10);
    a.sta_abs(0x2006);
    for color in [0x0F, 0x1A, 0x2A, 0x30, 0x0F, 0x14, 0x24, 0x34] {
        a.lda_imm(color);
        a.sta_abs(0x2007);
    }

    // Seed visible BG tiles in nametable $2000..$20BF
    a.bit_abs(0x2002);
    a.lda_imm(0x20);
    a.sta_abs(0x2006);
    a.lda_imm(0x40);
    a.sta_abs(0x2006);
    a.ldx_imm(0x80);
    a.label("fill_nt");
    a.txa();
    a.and_imm(0x03);
    a.sta_abs(0x2007);
    a.dex();
    a.bne("fill_nt");

    if sample == HomebrewSample::ApuRaster2p {
        a.lda_imm(0x07);
        a.sta_abs(0x4015); // Enable Pulse1 + Pulse2 + Triangle
        a.lda_imm(0x8F);
        a.sta_abs(0x4000);
        a.lda_imm(0x08);
        a.sta_abs(0x4001);
        a.lda_imm(0x4F);
        a.sta_abs(0x4004);
        a.lda_imm(0x08);
        a.sta_abs(0x4005);
        a.lda_imm(0xFF);
        a.sta_abs(0x4008);
    }

    a.lda_imm(0x00);
    a.sta_abs(0x2005);
    a.sta_abs(0x2005);
    a.lda_imm(0x80);
    a.sta_abs(0x2000); // Enable NMI
    a.lda_imm(0x1E);
    a.sta_abs(0x2001); // Show BG + Sprites

    a.label("forever");
    a.jmp("forever");

    // Subroutine: read P1 ($4016 -> $10) and P2 ($4017 -> $11)
    a.label("read_controllers");
    a.lda_imm(0x01);
    a.sta_abs(0x4016);
    a.lda_imm(0x00);
    a.sta_abs(0x4016);
    a.ldx_imm(0x08);
    a.label("rc_loop");
    a.lda_abs(0x4016);
    a.lsr_a();
    a.rol_zp(0x10);
    a.lda_abs(0x4017);
    a.lsr_a();
    a.rol_zp(0x11);
    a.dex();
    a.bne("rc_loop");
    a.rts();

    // NMI handler: PPU vblank writes first, then controller polling + game state progression.
    a.label("nmi");
    a.pha();
    a.txa();
    a.pha();
    a.tya();
    a.pha();

    // 1. OAM DMA ($0200)
    a.lda_imm(0x00);
    a.sta_abs(0x2003);
    a.lda_imm(0x02);
    a.sta_abs(0x4014);

    // 2. Update BG color #1 from $12 to reflect controller/state visibly in video pixels
    a.bit_abs(0x2002);
    a.lda_imm(0x3F);
    a.sta_abs(0x2006);
    a.lda_imm(0x01);
    a.sta_abs(0x2006);
    a.lda_zp(0x12);
    a.and_imm(0x3F);
    a.cmp_imm(0x0D);
    a.bne("pal_ok");
    a.lda_imm(0x1D);
    a.label("pal_ok");
    a.sta_abs(0x2007);

    // 3. Optional nametable tile write for APU+Raster sample before setting scroll
    if sample == HomebrewSample::ApuRaster2p {
        a.bit_abs(0x2002);
        a.lda_imm(0x21);
        a.sta_abs(0x2006);
        a.lda_zp(0x14);
        a.and_imm(0x1F);
        a.clc();
        a.adc_imm(0x20);
        a.sta_abs(0x2006);
        a.lda_zp(0x12);
        a.and_imm(0x03);
        a.sta_abs(0x2007);
    }

    // 4. Reset scroll from state $12 / $13
    a.bit_abs(0x2002);
    a.lda_zp(0x12);
    a.sta_abs(0x2005);
    a.lda_zp(0x13);
    a.and_imm(0x3F);
    a.sta_abs(0x2005);
    a.lda_imm(0x80);
    a.sta_abs(0x2000);

    // 5. Read P1 ($4016 -> $10) & P2 ($4017 -> $11)
    a.jsr("read_controllers");
    a.inc_zp(0x14);

    // Update 16-bit ZP accumulator/LFSR ($12, $13) using both P1 and P2 inputs
    a.lda_zp(0x12);
    a.asl_a();
    a.rol_zp(0x13);
    a.bcc("lfsr_nocap");
    a.eor_imm(0x1D);
    a.label("lfsr_nocap");
    a.clc();
    a.adc_zp(0x10);
    a.eor_zp(0x11);
    a.clc();
    a.adc_imm(0x01);
    a.sta_zp(0x12);

    // Move Sprite 0 from P1 (X = $0203, Y = $0200) and Sprite 1 from P2 (X = $0207, Y = $0204)
    a.lda_abs(0x0203);
    a.clc();
    a.adc_zp(0x10);
    a.and_imm(0x7F);
    a.clc();
    a.adc_imm(0x20);
    a.sta_abs(0x0203);

    a.lda_abs(0x0207);
    a.clc();
    a.adc_zp(0x11);
    a.and_imm(0x7F);
    a.clc();
    a.adc_imm(0x40);
    a.sta_abs(0x0207);

    match sample {
        HomebrewSample::JoypadEcho => {
            a.lda_zp(0x13);
            a.and_imm(0x3F);
            a.clc();
            a.adc_imm(0x30);
            a.sta_abs(0x0200);
        }
        HomebrewSample::BatterySram2p => {
            // 绝不擦除原有 $6000-$6003：任何遗留个人 .srm 都会立即导致初始或后续摘要失配。
            a.inc_abs(0x6000);
            a.lda_abs(0x6001);
            a.clc();
            a.adc_zp(0x10);
            a.eor_imm(0x5A);
            a.sta_abs(0x6001);

            a.lda_abs(0x6002);
            a.clc();
            a.adc_zp(0x11);
            a.eor_imm(0xA5);
            a.sta_abs(0x6002);

            a.lda_abs(0x6003);
            a.asl_a();
            a.adc_imm(0x01);
            a.eor_abs(0x6001);
            a.eor_abs(0x6002);
            a.sta_abs(0x6003);

            a.lda_abs(0x6003);
            a.sta_zp(0x12);
        }
        HomebrewSample::ApuRaster2p => {
            // Modulate APU Pulse 1 ($4002/$4003), Pulse 2 ($4006/$4007), Triangle ($400A/$400B)
            a.lda_zp(0x10);
            a.ora_imm(0x40);
            a.sta_abs(0x4002);
            a.lda_zp(0x11);
            a.ora_imm(0x60);
            a.sta_abs(0x4006);
            a.lda_zp(0x12);
            a.ora_imm(0x28);
            a.sta_abs(0x400A);

            a.lda_zp(0x14);
            a.and_imm(0x07);
            a.bne("skip_len_reload");
            a.lda_zp(0x12);
            a.and_imm(0x03);
            a.ora_imm(0x08);
            a.sta_abs(0x4003);
            a.sta_abs(0x4007);
            a.sta_abs(0x400B);
            a.label("skip_len_reload");

            // Deterministic short cycle-timed delay inside NMI
            a.ldy_imm(0x18);
            a.label("raster_spin");
            a.dey();
            a.bne("raster_spin");
        }
    }

    a.pla();
    a.tay();
    a.pla();
    a.tax();
    a.pla();
    a.rti();

    a.label("irq");
    a.rti();

    let prg = a.finish_nrom128("nmi", "reset", "irq");
    let chr = build_chr_rom_8k();
    let flags6 = if sample.has_battery() { 0x02 } else { 0x00 };

    let mut rom = Vec::with_capacity(16 + prg.len() + chr.len());
    rom.extend_from_slice(&[
        b'N', b'E', b'S', 0x1A, // iNES magic
        0x01, // 1 * 16 KiB PRG
        0x01, // 1 * 8 KiB CHR
        flags6,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ]);
    rom.extend_from_slice(&prg);
    rom.extend_from_slice(&chr);
    rom
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn homebrew_rom_builders_produce_valid_distinct_ines_images() {
        let mut hashes = HashSet::new();
        for sample in HomebrewSample::all() {
            let bytes = sample.build_ines_rom();
            assert_eq!(bytes.len(), 16 + 16384 + 8192);
            assert_eq!(&bytes[..4], b"NES\x1a");
            assert_eq!(bytes[6] & 0x02 != 0, sample.has_battery());
            assert!(hashes.insert(sha256_bytes(&bytes)));
        }
        assert_eq!(hashes.len(), 3);
    }

    #[test]
    fn scripted_2p_input_is_deterministic_and_covers_p1_p2_and_idle() {
        let mut any_p1 = false;
        let mut any_p2 = false;
        let mut any_idle = false;
        for f in 0..240u64 {
            let a = scripted_2p_input(f, 0x1234);
            let b = scripted_2p_input(f, 0x1234);
            assert_eq!(a, b);
            any_p1 |= a[0].buttons != 0;
            any_p2 |= a[1].buttons != 0;
            any_idle |= a[0].buttons == 0 && a[1].buttons == 0;
            assert_eq!(a[2], NetplayPortInput::default());
            assert_eq!(a[3], NetplayPortInput::default());
        }
        assert!(any_p1 && any_p2 && any_idle);
    }
}
