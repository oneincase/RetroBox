//! 阶段 4：后台模拟线程（计划 §11）。
//!
//! UI 线程不再同步调用 `retro_run`：把一个已加载的核心交给 `SimThread`，
//! 它在一个专用线程里循环 `run_frame`（含 Vulkan 回读），把完成的帧
//! 通过**有界** frame queue 交给 UI 线程；UI 每 tick 只 `try_recv`。
//!
//! - frame queue：容量 2~4；满时丢弃最旧帧（不阻塞模拟线程）
//! - frame pacing：按核心报告的 fps 用 sleep 对齐（音频样本随帧发出）
//! - 输入通过 channel 送入（UI 线程不会被核心调用阻塞）

use crate::libretro::{
    ControllerInput, LibretroCore, PointerInput, SensorState, MAX_CONTROLLER_PORTS,
    NEUTRAL_SENSOR_STATE,
};
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// 两次核心采样之间只锁存新按下的数字键，轴和持续按键取最新值。
#[derive(Default)]
pub(crate) struct PortBuffer {
    latest: [ControllerInput; MAX_CONTROLLER_PORTS],
    pending: [u16; MAX_CONTROLLER_PORTS],
}

impl PortBuffer {
    pub(crate) fn update(&mut self, ports: [ControllerInput; MAX_CONTROLLER_PORTS]) {
        for (i, port) in ports.iter().enumerate() {
            self.pending[i] |= port.buttons & !self.latest[i].buttons;
        }
        self.latest = ports;
    }

    pub(crate) fn sample(&mut self) -> [ControllerInput; MAX_CONTROLLER_PORTS] {
        let mut ports = self.latest;
        for (port, pending) in ports.iter_mut().zip(&mut self.pending) {
            port.buttons |= std::mem::take(pending);
        }
        ports
    }

    /// 同时清空最新值与锁存短按（防止暂停前快点或菜单键泄露至恢复后的首个逻辑帧）。
    pub(crate) fn clear(&mut self) {
        self.latest = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
        self.pending = [0; MAX_CONTROLLER_PORTS];
    }
}

/// UI → 模拟线程的命令。
pub enum SimCmd {
    /// 在模拟线程帧边界取快照，不在核心锁内读写磁盘。
    Checkpoint(mpsc::SyncSender<Result<Checkpoint, String>>),
    Restore(Vec<u8>, mpsc::SyncSender<Result<(), String>>),
    Restart(mpsc::SyncSender<Result<(), String>>),
    ClearPorts,
    CancelTouch,
    /// 本帧的输入（全端口按键+双模拟摇杆、指针/触笔位置）。
    Inputs([ControllerInput; MAX_CONTROLLER_PORTS], Option<PointerInput>),
    /// 切换控制器端口设备类型（如 PS1 标准手柄 ↔ DualShock）。
    SetControllerPort(u32, u32),
    /// 全端口 6 轴体感数据（加速度计 + 陀螺仪）。
    Sensors([SensorState; MAX_CONTROLLER_PORTS]),
    /// 查询多碟光盘状态（当前盘序号, 总盘数）。
    DiscStatus(mpsc::SyncSender<Option<(u32, u32)>>),
    /// 在模拟线程帧边界安全切换多碟光盘索引。
    SetDiscIndex(u32, mpsc::SyncSender<Result<(u32, u32), String>>),
    /// 调节快进倍速（1× / 2× / 4×）。
    SetSpeed(u32),
    /// 向核心键盘回调发送按压/释放事件（用于 Ruffle Flash / FreeJ2ME 等核心）。
    Keyboard(bool, String),
    /// 请求退出模拟线程。
    Quit,
}

/// 模拟线程 → UI 的一帧（RGBA 已转好，或携带 macOS 跨进程 `IOSurface` 零拷贝 ID；音频随帧带过来）。
pub struct SimFrame {
    /// Host monotonic time at video enqueue, independent of simulated PTS.
    pub queued_at: Instant,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub io_surface_id: u32,
    pub ahb_ptr: usize,
    pub io_surface_lease: Option<Arc<retrobox_video::enhance::NativeSurfaceLease>>,
    pub aspect: f32,
    pub audio: Vec<i16>,
    pub sample_rate: f64,
    pub frame_seq: u64,
    pub pts_ns: u64,
    pub speed_multiplier: u32,
    /// 核心未产出新画面（`video_cb(NULL)` 或连续帧像素完全一致）时为 `true`，供直出帧率与呈现跳过复用。
    pub duped: bool,
}

pub struct Checkpoint {
    pub state: Vec<u8>,
    pub sram: Option<Vec<u8>>,
}

pub struct SimThread {
    cmd_tx: Sender<SimCmd>,
    /// 有界 frame queue（共享 VecDeque；见 `sim_loop` 的 capacity 逻辑）。
    frames: Arc<Mutex<VecDeque<SimFrame>>>,
    frame_ready: Arc<Condvar>,
    stopped: Arc<AtomicBool>,
    frame_wakeup: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    /// 模拟线程累计产出的非重复直出帧数（供直出帧率与诊断验收）。
    produced: Arc<AtomicU64>,
    /// 模拟线程累计的 retro_run 调用次数。
    ticks: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    pacing_offset_ns: Arc<AtomicI64>,
    worker_tid: Arc<AtomicI32>,
    core: Mutex<Option<Arc<Mutex<LibretroCore>>>>,
    done_rx: Mutex<Option<Receiver<()>>>,
    join: Mutex<Option<JoinHandle<()>>>,
}

/// Compute effective per-frame pacing duration with bounded audio-clock skew when `speed == 1`.
pub(crate) fn compute_paced_frame_duration(base_frame: Duration, speed: u32, offset_ns: i64) -> Duration {
    let base = base_frame / speed.max(1);
    if speed > 1 || offset_ns == 0 {
        return base;
    }
    // Normal DRC requests at most 1.2 ms. Citra can request a longer
    // drain interval after a burst, never more than a nominal frame.
    let max_delay = (base.as_nanos().min(12_000_000)) as i64;
    let clamped = offset_ns.clamp(-1_500_000, max_delay);
    let adjusted_ns = (base.as_nanos() as i128 + i128::from(clamped)).max(1_000_000) as u64;
    Duration::from_nanos(adjusted_ns)
}

impl SimThread {
    /// 启动模拟线程。`core` 是 UI 侧共享的同一份（`Arc<Mutex<..>>`），
    /// 模拟线程与 UI 线程通过这把锁互斥（UI 只在存档/读档/重启等短暂操作时拿它）。
    /// `frame_queue` 是 frame queue 的容量（>=1）。
    pub fn spawn(core: Arc<Mutex<LibretroCore>>, frame_queue: usize) -> Self {
        Self::spawn_with_pause(core, frame_queue, false)
    }

    /// Mobile sessions wait for focus and audio before allowing the first frame.
    pub fn spawn_with_pause(core: Arc<Mutex<LibretroCore>>, frame_queue: usize, initially_paused: bool) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<SimCmd>();
        let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
        let frames = Arc::new(Mutex::new(VecDeque::<SimFrame>::new()));
        let frame_ready = Arc::new(Condvar::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let frame_wakeup: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>> =
            Arc::new(Mutex::new(None));
        let capacity = frame_queue.max(1);
        let thread_frames = Arc::clone(&frames);
        let thread_ready = Arc::clone(&frame_ready);
        let thread_wakeup = Arc::clone(&frame_wakeup);
        let produced = Arc::new(AtomicU64::new(0));
        let thread_produced = Arc::clone(&produced);
        let ticks = Arc::new(AtomicU64::new(0));
        let thread_ticks = Arc::clone(&ticks);
        let paused = Arc::new(AtomicBool::new(initially_paused));
        let thread_paused = Arc::clone(&paused);
        let pacing_offset_ns = Arc::new(AtomicI64::new(0));
        let thread_pacing = Arc::clone(&pacing_offset_ns);
        let worker_tid = Arc::new(AtomicI32::new(0));
        let thread_tid = Arc::clone(&worker_tid);
        #[cfg(target_os = "android")]
        let (tid_tx, tid_rx) = mpsc::sync_channel::<()>(1);
        let retained_core = Arc::clone(&core);
        let join = thread::Builder::new()
            .name("retrobox-sim".to_owned())
            .spawn(move || {
                #[cfg(target_os = "android")]
                {
                    thread_tid.store(unsafe { libc::gettid() } as i32, Ordering::Release);
                    let _ = tid_tx.try_send(());
                }
                #[cfg(not(target_os = "android"))]
                let _ = &thread_tid;
                sim_loop(
                    core,
                    cmd_rx,
                    thread_frames,
                    thread_ready,
                    thread_wakeup,
                    thread_produced,
                    thread_ticks,
                    thread_paused,
                    thread_pacing,
                    capacity,
                );
                // Bionic/POSIX 线程退出前需解除 EGLCurrent，便于宿主线程接管析构而不触发 EGL_BAD_ACCESS；
                // 同时保持 SimThread 持有核心 Arc 直到线程彻底跑完 pthread_key 清理后再触发 dlclose。
                if crate::libretro::hw_render_is_gl() {
                    retrobox_video::gl_frontend::cgl_set(0);
                }
                let _ = done_tx.send(());
            })
            .expect("spawn sim thread");
        #[cfg(target_os = "android")]
        let _ = tid_rx.recv_timeout(Duration::from_millis(50));
        SimThread {
            cmd_tx,
            frames,
            frame_ready,
            stopped,
            frame_wakeup,
            produced,
            ticks,
            paused,
            pacing_offset_ns,
            worker_tid,
            core: Mutex::new(Some(retained_core)),
            done_rx: Mutex::new(Some(done_rx)),
            join: Mutex::new(Some(join)),
        }
    }

    /// Blocking request for a background session worker only.
    pub fn checkpoint(&self) -> Result<Checkpoint, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.cmd_tx.send(SimCmd::Checkpoint(tx)).map_err(|_| "模拟已停止")?;
        rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "保存超时")?
    }

    /// The caller must pause playback and validate the slot before loading.
    pub fn restore_checkpoint(&self, bytes: Vec<u8>) -> Result<(), String> {
        if !self.paused.load(Ordering::Acquire) {
            return Err("请先暂停游戏".into());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.cmd_tx.send(SimCmd::Restore(bytes, tx)).map_err(|_| "模拟已停止")?;
        rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "读档超时")?
    }

    pub fn set_pacing_offset_ns(&self, offset_ns: i64) {
        self.pacing_offset_ns.store(offset_ns, Ordering::Relaxed);
    }

    /// 返回模拟线程内核 TID（Android 上用于注册 ADPF `APerformanceHintSession`）。
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn worker_tid(&self) -> Option<i32> {
        let tid = self.worker_tid.load(Ordering::Acquire);
        (tid > 0).then_some(tid)
    }

    pub fn send_input(&self, buttons: u16, point: Option<PointerInput>) {
        let mut ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
        ports[0].buttons = buttons;
        self.send_inputs(ports, point);
    }

    pub fn send_inputs(
        &self,
        ports: [ControllerInput; MAX_CONTROLLER_PORTS],
        point: Option<PointerInput>,
    ) {
        let _ = self.cmd_tx.send(SimCmd::Inputs(ports, point));
    }

    pub fn set_controller_port(&self, port: u32, device_id: u32) {
        let _ = self.cmd_tx.send(SimCmd::SetControllerPort(port, device_id));
    }

    pub(crate) fn cancel_touch(&self) {
        let _ = self.cmd_tx.send(SimCmd::CancelTouch);
    }

    pub fn clear_ports(&self) {
        let _ = self.cmd_tx.send(SimCmd::ClearPorts);
    }

    pub fn send_sensors(&self, sensors: [SensorState; MAX_CONTROLLER_PORTS]) {
        let _ = self.cmd_tx.send(SimCmd::Sensors(sensors));
    }

    pub fn set_speed(&self, speed: u32) {
        let _ = self.cmd_tx.send(SimCmd::SetSpeed(speed.clamp(1, 4)));
    }

    pub fn send_keyboard_event(&self, down: bool, key: &str) {
        let _ = self.cmd_tx.send(SimCmd::Keyboard(down, key.to_owned()));
    }

    pub fn disc_status(&self) -> Option<(u32, u32)> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.cmd_tx.send(SimCmd::DiscStatus(tx)).ok()?;
        rx.recv_timeout(Duration::from_secs(1)).ok().flatten()
    }

    pub fn set_disc_index(&self, index: u32) -> Result<(u32, u32), String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.cmd_tx
            .send(SimCmd::SetDiscIndex(index, tx))
            .map_err(|_| "模拟已停止".to_owned())?;
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|_| "换碟超时".to_owned())?
    }

    pub fn restart(&self) -> Result<(), String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.cmd_tx
            .send(SimCmd::Restart(tx))
            .map_err(|_| "模拟已停止".to_owned())?;
        rx.recv_timeout(Duration::from_secs(5))
            .map_err(|_| "重启核心超时".to_owned())?
    }

    /// 非阻塞暂停/恢复模拟循环，避免 UI 弹出关闭确认框时同步 `join()` 死等卡住核心。
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
        self.frame_ready.notify_all();
    }

    /// 注册或清除新帧入队后的事件唤醒回调（在锁外触发，供桌面 UI 事件循环零轮询滞后取帧）。
    pub fn set_frame_wakeup(&self, wakeup: Option<Arc<dyn Fn() + Send + Sync>>) {
        if let Ok(mut slot) = self.frame_wakeup.lock() {
            *slot = wakeup;
        }
    }

    /// UI tick 调用：按 FIFO 顺序非阻塞地取最早未消费的一帧（供 `while let` 逐帧排空、保序音画）。
    pub fn try_frame(&self) -> Option<SimFrame> {
        let mut q = self.frames.lock().ok()?;
        q.pop_front()
    }

    /// 阻塞等待下一帧（带超时），消除后台轮询线程固定 sleep 延迟与无效唤醒。
    pub fn wait_frame(&self, timeout: Duration) -> Option<SimFrame> {
        let mut q = self.frames.lock().ok()?;
        if let Some(frame) = q.pop_front() {
            return Some(frame);
        }
        if timeout.is_zero() || self.stopped.load(Ordering::Acquire) {
            return None;
        }
        let (mut q, _) = self
            .frame_ready
            .wait_timeout_while(q, timeout, |q| {
                q.is_empty() && !self.stopped.load(Ordering::Acquire)
            })
            .ok()?;
        q.pop_front()
    }

    /// 模拟线程累计产出的非重复视频帧数（与 PC 直出帧率口径一致）。
    #[allow(dead_code)] // 验收/诊断用（独立测试 crate 会读到）
    pub fn produced_frames(&self) -> u64 {
        self.produced.load(Ordering::Relaxed)
    }

    /// 累计 retro_run 调用次数。
    pub fn tick_count(&self) -> u64 {
        self.ticks.load(Ordering::Relaxed)
    }

    /// 停止模拟线程（有界等待，超时则转交后台线程回收，绝不在 UI 主线程无限死等卡死核心）。
    /// 返回是否已在超时前干净退出。
    pub fn stop(&self) -> bool {
        self.stop_with_timeout(Duration::from_millis(180))
    }

    pub fn stop_with_timeout(&self, timeout: Duration) -> bool {
        let (exited, core_ref) = self.stop_core_join(timeout);
        drop(core_ref);
        exited
    }

    /// 停止模拟线程、等待其完成 TLS 析构并卸载核心，但剥离动态库句柄交由调用方在所有使用过它的线程退出后再 `dlclose`。
    pub fn stop_and_unload_detaching(
        &self,
        timeout: Duration,
    ) -> Option<crate::libretro::DetachedCoreLibrary> {
        let (exited, core_ref) = self.stop_core_join(timeout);
        if !exited {
            return None;
        }
        let arc = core_ref?;
        let Ok(mut guard) = arc.lock() else {
            return None;
        };
        Some(unsafe { guard.unload_and_detach_library() })
    }

    fn stop_core_join(&self, timeout: Duration) -> (bool, Option<Arc<Mutex<LibretroCore>>>) {
        self.stopped.store(true, Ordering::Release);
        self.paused.store(true, Ordering::Release);
        self.frame_ready.notify_all();
        let _ = self.cmd_tx.send(SimCmd::Quit);
        let join = self.join.lock().ok().and_then(|mut g| g.take());
        let done_rx = self.done_rx.lock().ok().and_then(|mut g| g.take());
        let core_ref = self.core.lock().ok().and_then(|mut g| g.take());
        let Some(join) = join else {
            return (true, core_ref);
        };
        let exited = done_rx
            .map(|rx| rx.recv_timeout(timeout).is_ok())
            .unwrap_or(false);
        if exited {
            let _ = join.join();
            (true, core_ref)
        } else {
            // 核心仍卡在 retro_run() 中：在独立回收线程里等其退出后再释放 Arc，绝不提前卸载其代码页。
            let _ = thread::Builder::new()
                .name("retrobox-sim-reaper".to_owned())
                .spawn(move || {
                    let _ = join.join();
                    drop(core_ref);
                });
            (false, None)
        }
    }
}

impl Drop for SimThread {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// 模拟线程主循环：收输入 → run_frame → 回读 → 有界入队 → pacing。
fn sim_loop(
    core: Arc<Mutex<LibretroCore>>,
    cmd_rx: Receiver<SimCmd>,
    frames: Arc<Mutex<VecDeque<SimFrame>>>,
    frame_ready: Arc<Condvar>,
    frame_wakeup: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    produced: Arc<AtomicU64>,
    ticks: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    pacing_offset_ns: Arc<AtomicI64>,
    capacity: usize,
) {
    let pacer = crate::pacing::FramePacer::new();
    let av = core.lock().ok().and_then(|c| c.av_info());
    let mut fps = av
        .map(|a| a.fps)
        .filter(|f| *f > 1.0 && *f < 1000.0)
        .unwrap_or(60.0);
    let mut rate = av
        .map(|a| a.sample_rate)
        .filter(|r| *r >= 4000.0)
        .unwrap_or(44100.0);
    let aspect = av.map_or(0.0, |a| a.aspect_ratio);
    let mut frame_time = Duration::from_secs_f64(1.0 / fps);

    let mut ports = PortBuffer::default();
    let mut point: Option<PointerInput> = None;
    let mut latched_tap: Option<PointerInput> = None;
    let mut sensors = [NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS];
    let mut speed: u32 = 1;
    let mut frame_seq: u64 = 0;
    let mut was_paused = false;
    let mut next_deadline = Instant::now();

    loop {
        // 1) 收命令（非阻塞）：拿到最新输入；保留本批次内刚按下的 tap 避免快速点击丢失。
        loop {
            match cmd_rx.try_recv() {
                Ok(SimCmd::Checkpoint(reply)) => {
                    let core = core.lock().unwrap();
                    let snapshot = unsafe {
                        core.serialize_state().map(|state| Checkpoint {
                            state,
                            sram: core.sram_snapshot(),
                        })
                    };
                    let _ = reply.send(snapshot);
                }
                Ok(SimCmd::Restore(bytes, reply)) => {
                    let core = core.lock().unwrap();
                    let result = unsafe {
                        core.serialize_state().and_then(|original| {
                            if core.unserialize_state(&bytes).is_err() {
                                core.unserialize_state(&original)?;
                                return Err("核心拒绝读档".into());
                            }
                            Ok(())
                        })
                    };
                    ports.clear();
                    point = None;
                    latched_tap = None;
                    frames.lock().unwrap().clear();
                    let _ = reply.send(result);
                }
                Ok(SimCmd::Restart(reply)) => {
                    let core = core.lock().unwrap();
                    unsafe {
                        core.restart();
                    }
                    crate::libretro::clear_audio_samples();
                    ports.clear();
                    point = None;
                    latched_tap = None;
                    frames.lock().unwrap().clear();
                    next_deadline = Instant::now();
                    let _ = reply.send(Ok(()));
                }
                Ok(SimCmd::Inputs(p_in, p)) => {
                    ports.update(p_in);
                    if let Some(next) = p {
                        if next.pressed && !point.is_some_and(|prev| prev.pressed) {
                            latched_tap = Some(next);
                        }
                    }
                    point = p;
                }
                Ok(cmd @ (SimCmd::ClearPorts | SimCmd::CancelTouch)) => {
                    if matches!(cmd, SimCmd::ClearPorts) {
                        ports.clear();
                    }
                    point = None;
                    latched_tap = None;
                }
                Ok(SimCmd::SetControllerPort(port, device_id)) => {
                    let _ = core.lock().unwrap().set_controller_port_device(port, device_id);
                }
                Ok(SimCmd::Sensors(s_in)) => {
                    sensors = s_in;
                }
                Ok(SimCmd::DiscStatus(reply)) => {
                    let _core = core.lock().unwrap();
                    let _ = reply.send(crate::libretro::disc_status());
                }
                Ok(SimCmd::SetDiscIndex(idx, reply)) => {
                    let _core = core.lock().unwrap();
                    let res = crate::libretro::set_disc_index(idx).map(|()| {
                        crate::libretro::disc_status().unwrap_or((idx, idx.saturating_add(1)))
                    });
                    next_deadline = Instant::now();
                    let _ = reply.send(res);
                }
                Ok(SimCmd::SetSpeed(s)) => {
                    speed = s.clamp(1, 4);
                }
                Ok(SimCmd::Keyboard(down, key)) => {
                    crate::libretro::send_keyboard_event(down, &key);
                }
                Ok(SimCmd::Quit) => return,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }

        if paused.load(Ordering::Acquire) {
            was_paused = true;
            next_deadline = Instant::now();
            thread::sleep(Duration::from_millis(4));
            continue;
        }
        if was_paused {
            was_paused = false;
            crate::libretro::clear_audio_samples();
            next_deadline = Instant::now();
        }

        // 2) 跑一帧（含 Vulkan 回读）。
        let tick_idx = ticks.fetch_add(1, Ordering::Relaxed) + 1;
        let frame_point = latched_tap.take().or(point);
        let (frame_opt, audio, live_aspect, live_rate, live_fps) = {
            let core = core.lock().unwrap();
            core.set_inputs(&ports.sample());
            core.set_sensors(&sensors);
            core.set_pointer(frame_point);
            let (vf, au) = unsafe { core.run_local_frame() };
            let av_now = core.av_info();
            let live_aspect = av_now.map_or(aspect, |a| a.aspect_ratio);
            let live_rate = av_now
                .map(|a| a.sample_rate)
                .filter(|r| *r >= 4000.0)
                .unwrap_or(rate);
            let live_fps = av_now
                .map(|a| a.fps)
                .filter(|f| *f > 1.0 && *f < 1000.0)
                .unwrap_or(fps);
            (vf, au, live_aspect, live_rate, live_fps)
        };
        rate = live_rate;
        if (live_fps - fps).abs() > 0.01 {
            fps = live_fps;
            frame_time = Duration::from_secs_f64(1.0 / fps);
        }
        let pts_ns = ((tick_idx as f64) * (1_000_000_000.0 / fps)) as u64;
        let mut frame_published = false;
        if let Some(vf) = frame_opt {
            let duped = vf.is_duped();
            if !duped {
                produced.fetch_add(1, Ordering::Relaxed);
                frame_seq = frame_seq.wrapping_add(1);
            }
            let (delivered, rot) = crate::runtime::deliver_local_frame(vf);
            let (rgba, w, h, io_surface_id, ahb_ptr, io_surface_lease) = match delivered {
                crate::runtime::DeliveredFrame::Rgba(pixels, w, h) => (pixels, w, h, 0, 0, None),
                crate::runtime::DeliveredFrame::NativeIOSurface {
                    surface_id, width, height, lease,
                } => (Arc::new(Vec::new()), width, height, surface_id, 0, lease),
                crate::runtime::DeliveredFrame::NativeAhb {
                    ahb_ptr, width, height, lease,
                } => (Arc::new(Vec::new()), width, height, 0, ahb_ptr, Some(lease)),
            };
            let mut q = frames.lock().unwrap();
            push_bounded(&mut q, SimFrame {
                queued_at: Instant::now(),
                width: w,
                height: h,
                rgba,
                io_surface_id,
                ahb_ptr,
                io_surface_lease,
                aspect: if rot % 2 == 1 && live_aspect > 0.0 {
                    1.0 / live_aspect
                } else {
                    live_aspect
                },
                audio: audio.samples,
                sample_rate: live_rate,
                frame_seq,
                pts_ns,
                speed_multiplier: speed,
                duped,
            }, capacity);
            frame_published = true;
        } else if !audio.samples.is_empty() {
            // 无新视频帧（PCSX-ReARMed 等核心用 video_cb(NULL) 表示重复帧 /
            // duped frame）：这一轮的音频仍要送给 UI。之前只在 Some(frame) 时
            // 附带 audio → 重复帧的音频被丢掉 → PS1 爆音（2026-12-23 实测
            // 标题画面 60 calls/s 只有 0~1 个 video frame，44100 帧/秒音频全丢）。
            // width/height=0 表示音频专用帧；tick_raw 不把它当画面。
            let mut q = frames.lock().unwrap();
            push_bounded(&mut q, SimFrame {
                queued_at: Instant::now(),
                width: 0,
                height: 0,
                rgba: Arc::new(Vec::new()),
                io_surface_id: 0,
                ahb_ptr: 0,
                io_surface_lease: None,
                aspect: live_aspect,
                audio: audio.samples,
                sample_rate: live_rate,
                frame_seq,
                pts_ns,
                speed_multiplier: speed,
                duped: true,
            }, capacity);
            frame_published = true;
        }
        if frame_published {
            frame_ready.notify_one();
            let cb = frame_wakeup.lock().ok().and_then(|g| g.clone());
            if let Some(wake) = cb {
                wake();
            }
        }

        // 3) frame pacing：按音频时钟偏移 + deadline 排程（支持 1×/2×/4× 快进；Windows 使用高精度 waitable timer）。
        next_deadline += compute_paced_frame_duration(
            frame_time,
            speed,
            pacing_offset_ns.load(Ordering::Relaxed),
        );
        if !pacer.sleep_until(next_deadline, crate::pacing::DEFAULT_SPIN) {
            // 落后了：重置 deadline，不追帧（不要累积积压），并让出时间片避免饥饿 UI/主线程等 core 锁。
            next_deadline = Instant::now();
            thread::yield_now();
        }
    }
}

/// 有界 frame queue 入队：超过 capacity 丢最旧的帧。
fn push_bounded(queue: &mut VecDeque<SimFrame>, frame: SimFrame, capacity: usize) {
    queue.push_back(frame);
    trim_local_frames(queue, capacity);
}

/// Video may skip ahead while the consumer is busy. Carry at most 50 ms
/// of stereo PCM in the oldest remaining frame, never across rate/speed changes.
pub(crate) fn trim_local_frames(queue: &mut VecDeque<SimFrame>, capacity: usize) {
    while queue.len() > capacity {
        let mut old = queue.pop_front().unwrap();
        let Some(next) = queue.front_mut() else { break };
        if old.audio.is_empty()
            || old.speed_multiplier != 1
            || next.speed_multiplier != 1
            || old.sample_rate != next.sample_rate
        {
            continue;
        }
        let limit = (next.sample_rate.clamp(0.0, 192_000.0) * 0.050) as usize * 2;
        let keep = limit.saturating_sub(next.audio.len()).min(old.audio.len()) & !1;
        if keep > 0 {
            old.audio.drain(..old.audio.len() - keep);
            old.audio.extend_from_slice(&next.audio);
            next.audio = old.audio;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(tag: u32) -> SimFrame {
        SimFrame {
            queued_at: Instant::now(),
            width: 1,
            height: 1,
            rgba: Arc::new(vec![tag as u8; 4]),
            io_surface_id: 0,
            ahb_ptr: 0,
            io_surface_lease: None,
            aspect: 1.0,
            audio: vec![],
            sample_rate: 44100.0,
            frame_seq: u64::from(tag),
            pts_ns: u64::from(tag) * 16_666_667,
            speed_multiplier: 1,
            duped: false,
        }
    }

    #[test]
    fn frame_queue_is_capped_and_drops_oldest() {
        let mut q = VecDeque::new();
        for i in 0..5 {
            push_bounded(&mut q, frame(i), 3);
        }
        assert_eq!(q.len(), 3);
        // 最旧的 0/1 被丢弃，剩 2,3,4
        assert_eq!(q.front().unwrap().rgba[0], 2);
        assert_eq!(q.back().unwrap().rgba[0], 4);
    }

    #[test]
    fn dropped_video_preserves_recent_pcm_in_order_at_normal_speed() {
        let mut q = VecDeque::new();
        for i in 1..=6 {
            let mut f = frame(i);
            f.audio = vec![i as i16; 735 * 2];
            push_bounded(&mut q, f, 2);
        }
        assert_eq!(q.len(), 2);
        let pcm = &q[0].audio;
        assert_eq!(pcm.len(), 2205 * 2);
        assert_eq!([pcm[0], pcm[1470], pcm[2940]], [3, 4, 5]);
        assert_eq!(q[1].audio, vec![6; 1470]);
        let mut changed = frame(7);
        changed.sample_rate = 48000.0;
        changed.audio = vec![7; 1600];
        push_bounded(&mut q, changed, 1);
        assert_eq!(q[0].audio, vec![7; 1600]);
        let mut fast = frame(8);
        fast.sample_rate = 48000.0;
        fast.speed_multiplier = 2;
        push_bounded(&mut q, fast, 1);
        assert!(q[0].audio.is_empty());
    }

    #[test]
    fn frame_queue_keeps_all_below_capacity() {
        let mut q = VecDeque::new();
        push_bounded(&mut q, frame(7), 4);
        push_bounded(&mut q, frame(8), 4);
        assert_eq!(q.len(), 2);
    }

    #[test]
    fn stop_with_timeout_detaches_without_blocking_caller_when_sim_stuck() {
        let (cmd_tx, cmd_rx) = mpsc::channel::<SimCmd>();
        let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
        let (release, gate) = mpsc::channel();
        let (finished, observed) = mpsc::channel();
        let watchdog = Duration::from_secs(5);
        let join = thread::spawn(move || {
            // Only the caller can release the simulated core. A blocking join
            // trips the watchdog and disconnects the gate before release.
            let released = gate.recv_timeout(watchdog).is_ok();
            let _ = done_tx.send(());
            let _ = finished.send(released);
        });
        let sim = SimThread {
            cmd_tx,
            frames: Arc::new(Mutex::new(VecDeque::new())),
            frame_ready: Arc::new(Condvar::new()),
            stopped: Arc::new(AtomicBool::new(false)),
            frame_wakeup: Arc::new(Mutex::new(None)),
            produced: Arc::new(AtomicU64::new(0)),
            ticks: Arc::new(AtomicU64::new(0)),
            paused: Arc::new(AtomicBool::new(false)),
            pacing_offset_ns: Arc::new(AtomicI64::new(0)),
            worker_tid: Arc::new(AtomicI32::new(0)),
            core: Mutex::new(None),
            done_rx: Mutex::new(Some(done_rx)),
            join: Mutex::new(Some(join)),
        };
        let timeout = Duration::from_millis(30);
        let start = Instant::now();
        assert!(!sim.stop_with_timeout(timeout));
        assert!(start.elapsed() >= timeout, "stop skipped its grace period");
        assert!(matches!(cmd_rx.try_recv(), Ok(SimCmd::Quit)));
        assert!(sim.join.lock().unwrap().is_none());
        release.send(()).expect("stop waited for the stuck core");
        assert!(observed.recv_timeout(watchdog).unwrap());
    }

    #[test]
    fn audio_clock_pacing_bounds_apply_only_at_1x_speed() {
        let base = Duration::from_nanos(16_666_667);
        assert_eq!(compute_paced_frame_duration(base, 1, 0), base);
        assert_eq!(
            compute_paced_frame_duration(base, 1, 500_000),
            Duration::from_nanos(17_166_667)
        );
        assert_eq!(
            compute_paced_frame_duration(base, 1, -9_000_000),
            Duration::from_nanos(15_166_667)
        );
        // Fast-forward speed ignores audio-clock offset and runs strictly accelerated.
        assert_eq!(compute_paced_frame_duration(base, 2, 1_000_000), base / 2);
    }

    #[test]
    fn try_frame_drains_in_strict_fifo_order() {
        let (cmd_tx, _cmd_rx) = mpsc::channel::<SimCmd>();
        let frames = Arc::new(Mutex::new(VecDeque::new()));
        {
            let mut q = frames.lock().unwrap();
            push_bounded(&mut q, frame(1), 3);
            push_bounded(&mut q, frame(2), 3);
            push_bounded(&mut q, frame(3), 3);
        }
        let sim = SimThread {
            cmd_tx,
            frames,
            frame_ready: Arc::new(Condvar::new()),
            stopped: Arc::new(AtomicBool::new(false)),
            frame_wakeup: Arc::new(Mutex::new(None)),
            produced: Arc::new(AtomicU64::new(3)),
            ticks: Arc::new(AtomicU64::new(3)),
            paused: Arc::new(AtomicBool::new(false)),
            pacing_offset_ns: Arc::new(AtomicI64::new(0)),
            worker_tid: Arc::new(AtomicI32::new(0)),
            core: Mutex::new(None),
            done_rx: Mutex::new(None),
            join: Mutex::new(None),
        };
        assert_eq!(sim.try_frame().unwrap().frame_seq, 1);
        assert_eq!(sim.try_frame().unwrap().frame_seq, 2);
        assert_eq!(sim.try_frame().unwrap().frame_seq, 3);
        assert!(sim.try_frame().is_none());
    }

    #[test]
    fn wait_frame_wakes_immediately_on_condvar_push() {
        let (cmd_tx, _cmd_rx) = mpsc::channel::<SimCmd>();
        let frames = Arc::new(Mutex::new(VecDeque::new()));
        let frame_ready = Arc::new(Condvar::new());
        let sim = SimThread {
            cmd_tx,
            frames: Arc::clone(&frames),
            frame_ready: Arc::clone(&frame_ready),
            stopped: Arc::new(AtomicBool::new(false)),
            frame_wakeup: Arc::new(Mutex::new(None)),
            produced: Arc::new(AtomicU64::new(0)),
            ticks: Arc::new(AtomicU64::new(0)),
            paused: Arc::new(AtomicBool::new(false)),
            pacing_offset_ns: Arc::new(AtomicI64::new(0)),
            worker_tid: Arc::new(AtomicI32::new(0)),
            core: Mutex::new(None),
            done_rx: Mutex::new(None),
            join: Mutex::new(None),
        };
        let pusher = thread::spawn(move || {
            thread::sleep(Duration::from_millis(5));
            push_bounded(&mut frames.lock().unwrap(), frame(42), 3);
            frame_ready.notify_one();
        });
        let got = sim.wait_frame(Duration::from_millis(500)).unwrap();
        assert_eq!(got.frame_seq, 42);
        pusher.join().unwrap();
    }

    #[test]
    fn port_buffer_clear_drops_latched_pending_tap_and_resume_stays_clean() {
        use retrobox_domain::netplay::{LocalSampleBuffer, NetplayPortInput, NETPLAY_PORTS};

        let mut buf = PortBuffer::default();
        let mut tap = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
        tap[0].buttons = 1 << 8;
        buf.update(tap);
        // Updating latest to neutral does NOT clear latched `pending`.
        buf.update([ControllerInput::default(); MAX_CONTROLLER_PORTS]);

        // Clearing on pause must zero both `latest` AND `pending`.
        buf.clear();
        assert_eq!(buf.sample()[0].buttons, 0);

        // Simulate tap before pause -> menu button press -> pause/resume clear -> waiting retry.
        tap[0].buttons = 1 << 3;
        buf.update(tap);
        buf.update([ControllerInput::default(); MAX_CONTROLLER_PORTS]);

        let mut net_samples = LocalSampleBuffer::new(1, 2);
        let to_netplay = |ports: [ControllerInput; MAX_CONTROLLER_PORTS]| -> [NetplayPortInput; NETPLAY_PORTS] {
            std::array::from_fn(|i| NetplayPortInput {
                buttons: ports[i].buttons,
                lx: ports[i].lx,
                ly: ports[i].ly,
                rx: ports[i].rx,
                ry: ports[i].ry,
            })
        };
        // Pre-pause uncommitted target sample (frame 101 in epoch 1)
        let pre = net_samples.sample_once_for_target(1, 101, || to_netplay(buf.sample())).unwrap();
        assert_eq!(pre[0].buttons, 1 << 3);

        // Pause menu reuses same key before resume clear:
        tap[0].buttons = 1 << 3;
        buf.update(tap);
        buf.update([ControllerInput::default(); MAX_CONTROLLER_PORTS]);

        // Resume to epoch 2 at barrier B=100, D=2: clear PortBuffer and reset LocalSampleBuffer.
        buf.clear();
        net_samples.reset_for_resume(2, Some(100), 2);
        for fill in 101..=102 {
            let p = net_samples
                .sample_once_for_target(2, fill, || to_netplay(buf.sample()))
                .unwrap();
            assert_eq!(p[0].buttons, 0);
        }
        // First non-fill frame (103) must see zero leaked buttons from pre-pause or menu usage.
        let first_non_fill = net_samples
            .sample_once_for_target(2, 103, || to_netplay(buf.sample()))
            .unwrap();
        assert_eq!(first_non_fill[0].buttons, 0);

        // Now press button A for frame 104 and ensure waiting retry does NOT re-consume PortBuffer.
        tap[0].buttons = 1 << 8;
        buf.update(tap);
        buf.update([ControllerInput::default(); MAX_CONTROLLER_PORTS]);
        let s104 = net_samples
            .sample_once_for_target(2, 104, || to_netplay(buf.sample()))
            .unwrap();
        let s104_retry = net_samples
            .sample_once_for_target(2, 104, || to_netplay(buf.sample()))
            .unwrap();
        assert_eq!(s104[0].buttons, 1 << 8);
        assert_eq!(s104_retry, s104);
        assert_eq!(buf.sample()[0].buttons, 0);
    }

    #[test]
    fn duped_frames_preserve_audio_without_counting_as_direct_output() {
        let mut q = VecDeque::new();
        let mut f1 = frame(1);
        f1.duped = false;
        f1.audio = vec![10, 20];
        let mut f2 = frame(2);
        f2.duped = true;
        f2.audio = vec![30, 40];
        push_bounded(&mut q, f1, 4);
        push_bounded(&mut q, f2, 4);
        assert_eq!(q.len(), 2);
        assert!(!q[0].duped);
        assert!(q[1].duped);
        assert_eq!(q[1].audio, vec![30, 40]);
    }
}
