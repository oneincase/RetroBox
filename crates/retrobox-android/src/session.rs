use super::{
    progress::{Command, Progress},
    StartupWindow,
};
use jni::{
    objects::{GlobalRef, JObject},
    JavaVM,
};
use retrobox_domain::platform::profile_for;
use retrobox_domain::save::AUTO_SLOT;
use retrobox_emulator::{
    libretro::{set_save_directory, set_system_directory, LibretroCore},
    runtime::AudioOutput,
    sim_thread::SimThread,
};
use slint::{android::AndroidApp, Image, Rgba8Pixel, SharedPixelBuffer, Weak};
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(debug_assertions)]
static TEST_MASK: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

#[cfg(debug_assertions)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_retrobox_GameInputInstrumentedTest_sentMask(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JClass<'_>,
) -> i32 {
    TEST_MASK.load(Ordering::Acquire).into()
}

const LIBRARY: &str = "libfceumm_libretro.so";
// Libretro callbacks are process-global, including across Activity recreation.
static POISONED: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);

pub struct Host {
    pub(super) root: PathBuf,
    pub(super) vm: JavaVM,
    pub(super) activity: GlobalRef,
    pub cancel: AtomicBool,
    pub destroyed: AtomicBool,
    pub foreground: AtomicBool,
    pub stop: AtomicBool,
    pub paused: AtomicBool,
    pub ready: AtomicBool,
    pub operation: Mutex<Option<Command>>,
    pub input: Mutex<crate::input::Snapshot>,
    pub dialog_reply: Mutex<Option<std::sync::mpsc::SyncSender<Option<Vec<String>>>>>,
}

impl Host {
    pub fn new(app: &AndroidApp) -> Result<Arc<Self>, String> {
        // Borrow AndroidApp's global only long enough to create our own reference.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.map_err(|e| e.to_string())?;
        let activity = {
            let env = vm.attach_current_thread().map_err(|e| e.to_string())?;
            let raw = app.activity_as_ptr() as jni::sys::jobject;
            let borrowed = unsafe { JObject::from_raw(raw) };
            env.new_global_ref(&borrowed).map_err(|e| e.to_string())?
        };
        Ok(Arc::new(Self {
            root: app.internal_data_path().ok_or("无法访问应用私有目录")?,
            vm,
            activity,
            cancel: AtomicBool::new(false),
            destroyed: AtomicBool::new(false),
            foreground: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            operation: Mutex::default(),
            input: Mutex::default(),
            dialog_reply: Mutex::default(),
        }))
    }

    pub fn start(
        self: &Arc<Self>,
        ui: Weak<StartupWindow>,
        hash: String,
        index: usize,
        slot: i32,
    ) -> Result<(), String> {
        if BUSY.swap(true, Ordering::AcqRel) {
            return Err("上一局正在关闭，请稍后重试".into());
        }
        if POISONED.load(Ordering::Acquire) {
            BUSY.store(false, Ordering::Release);
            return Err("核心关闭超时，请重启应用".into());
        }
        self.operation.lock().unwrap().take();
        self.paused.store(false, Ordering::Release);
        self.stop.store(false, Ordering::Release);
        let host = self.clone();
        thread::Builder::new()
            .name("nes-session".into())
            .spawn(move || {
                let result = host.run(&ui, &hash, index, slot);
                host.ready.store(false, Ordering::Release);
                BUSY.store(false, Ordering::Release);
                let message = result
                    .err()
                    .unwrap_or_else(|| "已退出游戏，进度已保存".into());
                println!("RetroBox A1 closed {message}");
                let _ = ui.upgrade_in_event_loop(move |w| {
                    w.invoke_raw(8, 0, 0., 0.);
                    w.set_saving(false);
                    w.set_waiting(false);
                    w.set_running(false);
                    w.set_frame(Image::default());
                    w.set_status(message.into());
                });
            })
            .map_err(|e| {
                BUSY.store(false, Ordering::Release);
                e.to_string()
            })?;
        Ok(())
    }

    fn run(
        &self,
        ui: &Weak<StartupWindow>,
        hash: &str,
        index: usize,
        slot: i32,
    ) -> Result<(), String> {
        let profile = profile_for("nes").ok_or("缺少 NES 档案")?;
        let identity = LibretroCore::probe_abi(LIBRARY, profile)?;
        println!("RetroBox A1 ABI {identity}");
        let rom = crate::library::rom(&self.root, hash);
        let size = fs::metadata(&rom)
            .map_err(|_| "本地副本不可用，请重新导入")?
            .len();
        if !(16..=128 * 1024 * 1024).contains(&size) {
            return Err("NES 文件大小无效".into());
        }
        if retrobox_domain::save::hash_file(&rom).map_err(|_| "无法校验本地副本")? != hash {
            return Err("游戏内容已变化，请重新导入".into());
        }
        let saves = self.root.join("core-saves/nes").join(hash);
        fs::create_dir_all(&saves).map_err(|e| e.to_string())?;
        set_system_directory(&self.root)?;
        set_save_directory(saves)?;
        // Only the pinned APK library is loaded. SimThread owns the core until stop.
        let mut core = unsafe { LibretroCore::load(LIBRARY, profile)? };
        unsafe { core.load_rom(&rom)? };
        let (mut progress, warning) = Progress::open(&self.root, hash, &identity, &core, slot)?;
        if let Some(message) = warning {
            self.paused.store(true, Ordering::Release);
            let _ = ui.upgrade_in_event_loop(move |w| {
                w.set_menu(1);
                w.set_notice(message.into());
            });
        }
        let av = core.av_info().ok_or("核心未报告音画参数")?;
        println!(
            "RetroBox A1 loaded {}x{} fps={} rate={}",
            av.base_width, av.base_height, av.fps, av.sample_rate
        );
        let mut env = self.vm.attach_current_thread().map_err(|e| e.to_string())?;
        let sim = SimThread::spawn_with_pause(Arc::new(Mutex::new(core)), 4, true);
        let pending = Arc::new(AtomicBool::new(false));
        let delivered = Arc::new(AtomicU64::new(0));
        let mut last_frame = Instant::now();
        let mut first = true;
        let mut audio: Option<AudioOutput> = None;
        let mut focus = false;
        let mut paused = false;
        let mut start = Instant::now();
        let mut report = 0;
        let mut baseline = None;
        let mut next_focus = start;
        let mut health_check = start;
        let mut last_callbacks = 0;
        let mut recovered = false;
        let mut last_mask = 0;
        let mut periodic = Instant::now() + Duration::from_secs(15);
        let mut played = false;
        let result = (|| -> Result<(), String> {
            while !self.stop.load(Ordering::Acquire) {
                let foreground =
                    self.foreground.load(Ordering::Acquire) && !self.paused.load(Ordering::Acquire);
                if Instant::now() >= next_focus || !foreground {
                    next_focus = Instant::now() + Duration::from_millis(80);
                    if !foreground && focus {
                        env.call_method(&self.activity, "endGameAudio", "()V", &[])
                            .map_err(|e| e.to_string())?;
                        focus = false;
                    }
                    let active = if foreground {
                        let method = if focus {
                            "gameAudioActive"
                        } else {
                            "beginGameAudio"
                        };
                        focus = true;
                        env.call_method(&self.activity, method, "()Z", &[])
                            .and_then(|v| v.z())
                            .map_err(|e| e.to_string())?
                    } else {
                        false
                    };
                    if !active && !paused {
                        let was_active = self.ready.swap(false, Ordering::AcqRel);
                        if was_active {
                            self.paused.store(true, Ordering::Release);
                        }
                        sim.set_paused(true);
                        sim.clear_ports();
                        last_mask = 0;
                        #[cfg(debug_assertions)]
                        TEST_MASK.store(0, Ordering::Release);
                        audio.take();
                        paused = true;
                        println!("RetroBox A1 paused");
                        let _ = ui.upgrade_in_event_loop(move |w| {
                            w.invoke_raw(8, 0, 0., 0.);
                            if w.get_menu() == 0 && was_active {
                                w.set_menu(1);
                            }
                            w.set_waiting(!was_active);
                        });
                        if was_active && played {
                            let result = progress.save(&sim, AUTO_SLOT);
                            let _ = ui.upgrade_in_event_loop(move |w| {
                                w.set_notice(
                                    result
                                        .map(|_| "已自动保存".to_string())
                                        .unwrap_or_else(|e| e)
                                        .into(),
                                );
                            });
                        }
                    }
                    if active && audio.is_none() && !self.paused.load(Ordering::Acquire) {
                        audio = Some(AudioOutput::new());
                        while sim.try_frame().is_some() {}
                        periodic = Instant::now() + Duration::from_secs(15);
                        self.ready.store(true, Ordering::Release);
                        sim.set_paused(false);
                        paused = false;
                        start = Instant::now();
                        last_callbacks = 0;
                        health_check = start + Duration::from_secs(2);
                        last_frame = start;
                        report = 0;
                        baseline = Some((start, sim.tick_count()));
                        let _ = ui.upgrade_in_event_loop(|w| w.set_waiting(false));
                        println!("RetroBox A1 active");
                    }
                }
                if paused {
                    let command = self.operation.lock().unwrap().take();
                    if let Some(command) = command {
                        let exiting = matches!(command, Command::Exit);
                        let saved = matches!(command, Command::Save(_));
                        let result = progress.execute(&sim, command);
                        if exiting && result.is_ok() {
                            break;
                        }
                        let updated_slots = (saved && result.is_ok())
                            .then(|| super::catalog::slot_flags(&self.root, hash));
                        let _ = ui.upgrade_in_event_loop(move |w| {
                            w.set_saving(false);
                            if let Some(s) = updated_slots {
                                w.set_slots(std::rc::Rc::new(slint::VecModel::from(s)).into());
                            }
                            w.set_notice(result.unwrap_or_else(|e| e).into());
                            if exiting {
                                w.set_menu(2);
                            }
                        });
                    }
                }
                let Some(output) = &audio else {
                    thread::sleep(Duration::from_millis(12));
                    continue;
                };
                let (reset, tap, held) = self.input.lock().unwrap().take();
                if reset {
                    sim.clear_ports();
                }
                if tap & !held != 0 {
                    sim.send_input(tap | held, None);
                }
                if reset || last_mask != held || tap != 0 {
                    sim.send_input(held, None);
                    last_mask = held;
                    #[cfg(debug_assertions)]
                    TEST_MASK.store(held, Ordering::Release);
                }
                if Instant::now() >= health_check {
                    health_check = Instant::now() + Duration::from_secs(2);
                    let callbacks = output.callback_frames();
                    if callbacks == last_callbacks {
                        if recovered {
                            return Err("音频设备不可用，请重新连接后重试".into());
                        }
                        // Oboe streams can disconnect when the output route changes.
                        recovered = true;
                        sim.set_paused(true);
                        audio.take();
                        println!("RetroBox A1 reopening audio");
                        continue;
                    }
                    recovered = false;
                    last_callbacks = callbacks;
                }
                let Some(frame) = sim.try_frame() else {
                    if last_frame.elapsed() > Duration::from_secs(5) {
                        return Err("核心已停止输出，请重试".into());
                    }
                    thread::sleep(Duration::from_millis(2));
                    continue;
                };
                played = true;
                if Instant::now() >= periodic {
                    periodic = Instant::now() + Duration::from_secs(15);
                    if let Err(e) = progress.save(&sim, AUTO_SLOT) {
                        let _ = ui.upgrade_in_event_loop(move |w| w.set_notice(e.into()));
                    }
                }
                last_frame = Instant::now();
                output.push(&frame.audio, frame.sample_rate);
                sim.set_pacing_offset_ns(output.pacing_offset_ns());
                if let Some((since, ticks)) = baseline {
                    if since.elapsed() >= Duration::from_secs(1) {
                        let now = Instant::now();
                        let count = sim.tick_count();
                        let fps = (count - ticks) as f64 / now.duration_since(since).as_secs_f64();
                        println!("RetroBox A4 measured={fps:.2} target={:.2}", av.fps);
                        baseline = Some((now, count));
                    }
                }
                let elapsed = start.elapsed().as_secs();
                if elapsed >= report {
                    let audible = output.audible_frames();
                    let frames = sim.produced_frames();
                    let shown = delivered.load(Ordering::Relaxed);
                    println!(
                        "RetroBox A1 t={elapsed} frames={frames} ui={shown} submitted={} callbacks={} audible={audible} underruns={} overruns={}",
                        output.submitted_frames(), output.callback_frames(), output.underruns(), output.overruns()
                    );
                    let status = format!("NES · {:.1} Hz · {} 帧", av.fps, frames);
                    let _ = ui.upgrade_in_event_loop(move |w| w.set_status(status.into()));
                    report = if elapsed < 2 {
                        elapsed + 1
                    } else {
                        (elapsed / 10 + 1) * 10
                    };
                }
                if frame.width == 0 || frame.height == 0 || pending.swap(true, Ordering::AcqRel) {
                    continue;
                }
                if first {
                    first = false;
                    if crate::library::mark_played(&self.root, hash).is_ok() {
                        let _ =
                            ui.upgrade_in_event_loop(move |w| super::catalog::played(&w, index));
                    } else {
                        eprintln!("RetroBox A2 failed to persist recent game");
                    }
                }
                let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    frame.rgba.as_slice(),
                    frame.width,
                    frame.height,
                );
                let flag = pending.clone();
                let count = delivered.clone();
                if ui
                    .upgrade_in_event_loop(move |w| {
                        w.set_frame(Image::from_rgba8(pixels));
                        count.fetch_add(1, Ordering::Relaxed);
                        flag.store(false, Ordering::Release);
                    })
                    .is_err()
                {
                    break;
                }
            }
            Ok(())
        })();
        #[cfg(debug_assertions)]
        TEST_MASK.store(0, Ordering::Release);
        drop(audio);
        if focus {
            let _ = env.call_method(&self.activity, "endGameAudio", "()V", &[]);
        }
        if self.destroyed.load(Ordering::Acquire) && played && !paused {
            sim.set_paused(true);
            let _ = progress.save(&sim, AUTO_SLOT);
        }
        if !sim.stop_with_timeout(Duration::from_secs(2)) {
            POISONED.store(true, Ordering::Release);
            return Err("核心关闭超时，请重启应用".into());
        }
        result
    }
}

// Probe only the packaged core, without running a frame or using personal save directories.
pub(super) fn probe_slot(
    root: &std::path::Path,
    rom: &std::path::Path,
    battery: bool,
) -> Result<(String, usize), String> {
    if POISONED.load(Ordering::Acquire) || BUSY.swap(true, Ordering::AcqRel) {
        return Err("请先退出游戏".into());
    }
    let result = (|| {
        let profile = profile_for("nes").ok_or("缺少 NES 档案")?;
        let scratch = tempfile::tempdir_in(root).map_err(|_| "无法创建临时目录")?;
        set_system_directory(root)?;
        set_save_directory(scratch.path())?;
        unsafe {
            let mut core = LibretroCore::load(LIBRARY, profile)?;
            core.load_rom(rom)?;
            let size = if battery {
                core.sram_snapshot().ok_or("该游戏不支持原生存档")?.len()
            } else {
                core.serialize_state()?.len()
            };
            Ok((core.identity.clone(), size))
        }
    })();
    BUSY.store(false, Ordering::Release);
    result.map_err(|_: String| "核心不可用或该游戏不支持此类存档".into())
}
