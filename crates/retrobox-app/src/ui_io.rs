//! 串行处理本地文件任务。独立核心的所有进程通信也在本线程串行执行。
use super::*;
use retrobox_domain::save::SaveArtifact;
use std::sync::mpsc;
use std::sync::atomic::{AtomicBool, Ordering};

type Completion = Box<dyn FnOnce(&AppWindow, &Rc<RefCell<Runtime>>) + Send>;
type Job = Box<dyn FnOnce() -> Completion + Send>;

#[derive(Clone)]
pub struct UiIo(mpsc::Sender<Job>);

impl UiIo {
    pub fn new(ui: &AppWindow, runtime: Rc<RefCell<Runtime>>) -> Self {
        let (jobs, queue) = mpsc::channel::<Job>();
        let (completed, replies) = mpsc::channel::<Completion>();
        let weak = ui.as_weak();
        let pending = Rc::new(RefCell::new(None::<Completion>));
        let retry_scheduled = Arc::new(AtomicBool::new(false));
        let pending_for_ui = Rc::clone(&pending);
        let retry_for_ui = Arc::clone(&retry_scheduled);
        let weak_for_retry = weak.clone();
        ui.on_complete_io(move || {
            let Some(ui) = weak.upgrade() else { return };
            let reply = pending_for_ui
                .borrow_mut()
                .take()
                .or_else(|| replies.try_recv().ok());
            let Some(reply) = reply else { return };
            // The 16ms display timer can be re-entered while a worker completion
            // is delivered. Never panic on a RefCell collision. Keep the reply
            // and retry after the timer callback releases Runtime.
            if runtime.try_borrow().is_err() {
                *pending_for_ui.borrow_mut() = Some(reply);
                if !retry_for_ui.swap(true, Ordering::AcqRel) {
                    let weak = weak_for_retry.clone();
                    let retry = Arc::clone(&retry_for_ui);
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        retry.store(false, Ordering::Release);
                        let _ = weak.upgrade_in_event_loop(|ui| ui.invoke_complete_io());
                    });
                }
                return;
            }
            reply(&ui, &runtime);
        });
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            for task in queue {
                if completed.send(task()).is_err()
                    || weak
                        .upgrade_in_event_loop(|ui| ui.invoke_complete_io())
                        .is_err()
                {
                    break;
                }
            }
        });
        Self(jobs)
    }

    pub fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        finish: impl FnOnce(&AppWindow, &Rc<RefCell<Runtime>>, T) + Send + 'static,
    ) {
        self.0
            .send(Box::new(move || {
                let result = work();
                Box::new(move |ui, rt| finish(ui, rt, result))
            }))
            .expect("local worker stopped");
    }
}

#[derive(Clone)]
pub struct Session {
    pub io: UiIo,
    pub library: Arc<Mutex<GameLibrary>>,
    pub engine: Arc<Mutex<Engine>>,
    pub sram_dir: PathBuf,
}

fn sram_file(dir: &Path, game_id: &str) -> PathBuf {
    let clean: String = game_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    dir.join(format!("{clean}.srm"))
}

fn write_sram_atomic(dir: &Path, game_id: &str, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let target = sram_file(dir, game_id);
    let tmp = dir.join(format!("{game_id}.srm.tmp.{}", std::process::id()));
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &target);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn restore(rt: &Runtime, state: SaveArtifact) -> Result<(), &'static str> {
    let expected_game = rt.active_game_id.as_deref().unwrap_or("");
    let identity = rt.identity();
    retrobox_save::validate_state_compatibility(
        &state,
        expected_game,
        &rt.platform,
        identity.as_deref(),
    )?;
    rt.load_state(&state.bytes).map_err(|_| "incompatible")?;
    rt.audio.flush();
    Ok(())
}

pub enum LaunchSource {
    Library(String),
    File(PathBuf),
}

fn restore_remote(
    remote: &runtime::core_process::Remote,
    id: &str,
    platform: &str,
    state: &SaveArtifact,
) -> Result<(), &'static str> {
    retrobox_save::validate_state_compatibility(state, id, platform, Some(&remote.identity))?;
    remote
        .restore(Some(&state.bytes))
        .map_err(|_| "incompatible")
}

impl Session {
    pub fn remote_frame(&self, rt: &mut Runtime) {
        if rt.frame_pending {
            return;
        }
        let Some(remote) = rt.remote.clone() else {
            return;
        };
        let (buttons, point) = rt.next_input();
        rt.frame_pending = true;
        let session = self.clone();
        self.io.run(
            move || remote.frame(buttons, point),
            move |ui, runtime, result| {
                let mut rt = runtime.borrow_mut();
                rt.frame_pending = false;
                let Some(remote) = &rt.remote else { return };
                match result {
                    Ok(out) => {
                        rt.audio.push(&out.audio, remote.rate);
                        if out.aspect > 0.0 {
                            rt.display_aspect = out.aspect;
                        }
                        if out.image.is_some() {
                            rt.pending_picture = out.image;
                        }
                    }
                    Err(error) => {
                        let display = platforms::display_for(&rt.platform);
                        drop(rt);
                        eprintln!("{display} worker stopped: {error}");
                        session.leave(ui, runtime, false);
                        show_load_error(ui, &format!("{display} 核心已退出，原有即时存档保留"));
                    }
                }
            },
        );
    }

    pub fn launch(&self, ui: &AppWindow, rt: &Runtime, source: LaunchSource, slot: i32) {
        if ui.get_busy() || ui.get_current_page() == "playing" {
            return;
        }
        ui.set_busy(true);
        ui.set_load_error("".into());
        let catalog = self.library.clone();
        let engine = self.engine.clone();
        let session = self.clone();
        let load_psp = rt.psp_loader();
        let load_local = rt.local_loader();
        let imported = matches!(source, LaunchSource::File(_));
        let bios = PathBuf::from(ui.get_bios_path().as_str());
        let bootable = ui.get_bios_bootable();
        let sram_dir = self.sram_dir.clone();
        self.io.run(
            move || {
                let read = |path: &Path| {
                    std::fs::read(path).map_err(|e| launch_error_text(&e.to_string()))
                };
                let changed =
                    || "文件已变更，请重新扫描 / Game changed, rescan the folder".to_owned();
                // 大镜像（PSP/PS1/3DS，超过 LAZY_ROM_LIMIT）流式校验哈希、不整读进
                // 内存：bytes 为空时由 need_fullpath 核心按路径加载。
                let (entry, bytes) = match source {
                    LaunchSource::Library(id) => {
                        let entry = catalog
                            .lock()
                            .unwrap()
                            .entries()
                            .iter()
                            .find(|e| e.id == id)
                            .cloned()
                            .ok_or("Game missing")?;
                        let size = std::fs::metadata(&entry.path)
                            .map_err(|e| launch_error_text(&e.to_string()))?
                            .len();
                        let bytes = if size > platforms::LAZY_ROM_LIMIT {
                            let hash = GameLibrary::hash_file(&entry.path)
                                .map_err(|e| launch_error_text(&e.to_string()))?;
                            if hash != entry.sha256 {
                                return Err(changed());
                            }
                            Vec::new()
                        } else {
                            let bytes = read(&entry.path)?;
                            if library::hash_bytes(&bytes) != entry.sha256 {
                                return Err(changed());
                            }
                            bytes
                        };
                        (entry, bytes)
                    }
                    LaunchSource::File(path) => {
                        let size = std::fs::metadata(&path)
                            .map_err(|e| launch_error_text(&e.to_string()))?
                            .len();
                        if size > platforms::LAZY_ROM_LIMIT {
                            let entry = GameLibrary::build_entry(&path)
                                .ok_or("Invalid ROM / 无效的游戏文件")?;
                            (entry, Vec::new())
                        } else {
                            let bytes = read(&path)?;
                            let entry = GameLibrary::entry_from_bytes(&path, &bytes)
                                .ok_or("Invalid ROM / 无效的游戏文件")?;
                            (entry, bytes)
                        }
                    }
                };
                let state = retrobox_save::probe_launch_slot(
                    &engine.lock().unwrap(),
                    &entry.id,
                    slot,
                )?;
                let bios_missing = if entry.platform == "nds" {
                    !bootable
                } else {
                    is_platform_bios_missing(&entry.platform)
                };
                if platforms::profile_for(&entry.platform).is_some_and(|p| p.needs_bios)
                    && bios_missing
                {
                    return Err("请在设置中配置 BIOS / Configure BIOS in Settings".into());
                }
                let sram_bytes = std::fs::read(sram_file(&sram_dir, &entry.id)).ok();
                let remote = if runtime::core_process::uses_isolated_worker(&entry.platform) {
                    let exe = env::current_exe().map_err(|e| e.to_string())?;
                    #[cfg(test)]
                    let exe = env::var_os("RETROBOX_TEST_BINARY").map(PathBuf::from).unwrap_or(exe);
                    let display = platforms::display_for(&entry.platform);
                    let core = runtime::core_process::Remote::start(
                        &exe,
                        &entry.path,
                        &bios,
                        &entry.platform,
                    )
                    .map_err(|e| format!("{display} 核心启动失败：{e}"))?;
                    let restored = state
                        .as_ref()
                        .map(|s| restore_remote(&core, &entry.id, &entry.platform, s));
                    Some((Arc::new(core), restored))
                } else {
                    None
                };
                let mut bytes = bytes;
                let psp = if remote.is_none() && entry.platform == "psp" {
                    Some(load_psp(&entry.path, &entry.id, std::mem::take(&mut bytes))?)
                } else {
                    None
                };
                let local = if remote.is_none() && entry.platform != "psp" {
                    let prepared = load_local(
                        &entry.path,
                        &entry.platform,
                        entry.id.clone(),
                        std::mem::take(&mut bytes),
                    )?;
                    let restored = state.as_ref().map(|s| {
                        retrobox_save::validate_state_compatibility(
                            s,
                            &entry.id,
                            &entry.platform,
                            Some(&prepared.identity),
                        )?;
                        prepared
                            .unserialize_state(&s.bytes)
                            .map_err(|_| "incompatible")
                    });
                    if restored.is_none() {
                        if let Some(sram) = &sram_bytes {
                            let _ = prepared.restore_sram(sram);
                        }
                    }
                    Some((prepared, restored))
                } else {
                    None
                };
                Ok::<_, String>((entry, state, sram_bytes, remote, psp, local))
            },
            move |ui, runtime, result| {
                ui.set_busy(false);
                ui.set_detail_open(false);
                let result = result.and_then(|(entry, state, _sram_bytes, remote, psp, local)| {
                    let restored = if let Some((core, restored)) = remote {
                        let mut rt = runtime.borrow_mut();
                        rt.platform = entry.platform.clone();
                        rt.active_game_id = Some(entry.id.clone());
                        rt.remote = Some(core);
                        rt.frame_pending = false;
                        rt.bump_reset_epoch();
                        restored
                    } else if let Some(loaded) = psp {
                        runtime.borrow_mut().attach_psp(loaded, entry.id.clone());
                        state.map(|state| restore(&runtime.borrow(), state))
                    } else if let Some((prepared, restored)) = local {
                        let mut rt = runtime.borrow_mut();
                        rt.attach_local(prepared);
                        if matches!(restored, Some(Ok(()))) {
                            rt.audio.flush();
                        }
                        restored
                    } else {
                        None
                    };
                    Ok((entry, restored))
                });
                let (entry, restored) = match result {
                    Ok(pair) => pair,
                    Err(error) => {
                        show_load_error(ui, &error);
                        return;
                    }
                };
                ui.set_game_frame(slint::Image::default());
                ui.set_current_game_title(entry.title.clone().into());
                ui.set_current_game_platform(platforms::display_for(&entry.platform).into());
                ui.set_current_can_save_state(runtime.borrow().supports_save_state());
                if let Some((idx, total)) = retrobox_emulator::libretro::disc_status() {
                    ui.set_disc_index(idx as i32);
                    ui.set_disc_total(total as i32);
                } else {
                    ui.set_disc_index(0);
                    ui.set_disc_total(0);
                }
                inspect_slots_into_ui(ui, &session.engine, entry.id.clone());
                ui.set_return_page(ui.get_current_page());
                ui.set_current_page("playing".into());
                ui.set_sync_status("idle".into());
                ui.set_state_message("".into());
                // 阶段 4：本地核心走后台模拟线程（UI 线程不再同步 retro_run）。
                runtime.borrow_mut().start_sim();
                if let Some(result) = restored {
                    match result {
                        Ok(()) => ui.set_state_message(
                            if slot == AUTO_SLOT as i32 {
                                "auto-loaded"
                            } else {
                                "loaded"
                            }
                            .into(),
                        ),
                        Err(err) => {
                            ui.set_state_message(err.into());
                            ui.set_pause_open(true);
                        }
                    }
                }
                let library = session.library.clone();
                session.io.run(
                    move || {
                        let mut catalog = library.lock().unwrap();
                        let id = entry.id.clone();
                        if imported {
                            catalog.upsert_entry(entry);
                        }
                        catalog.mark_played(&id)
                    },
                    |ui, _, result| {
                        if result.is_err() {
                            show_load_error(ui, "无法保存游玩记录 / Library write failed");
                        }
                    },
                );
            },
        );
    }

    pub fn load(&self, ui: &AppWindow, runtime: &Runtime, auto: bool) {
        if ui.get_busy() {
            return;
        }
        if !runtime.supports_save_state() {
            ui.set_state_message("unsupported".into());
            return;
        }
        let Some(id) = runtime.active_game_id.clone() else {
            return;
        };
        let remote = runtime.remote.clone();
        let platform = runtime.platform.clone();
        let slot = retrobox_save::resolve_slot(auto, ui.get_slot());
        let engine = self.engine.clone();
        ui.set_busy(true);
        self.io.run(
            move || {
                let state = retrobox_save::load_local_slot(&engine.lock().unwrap(), &id, slot)?;
                if let Some(core) = remote {
                    restore_remote(&core, &id, &platform, &state)?;
                    Ok(None)
                } else {
                    Ok(Some(state))
                }
            },
            move |ui, rt, result| {
                ui.set_busy(false);
                match result.and_then(|s| s.map_or(Ok(()), |state| restore(&rt.borrow(), state))) {
                    Ok(()) => {
                        let rt_b = rt.borrow();
                        rt_b.audio.flush();
                        rt_b.bump_reset_epoch();
                        let msg = if auto { "auto-loaded" } else { "loaded" };
                        ui.set_state_message(msg.into());
                        ui.set_toast(
                            match (ui.get_is_english(), auto) {
                                (true, true) => "Auto save restored",
                                (true, false) => "State restored",
                                (false, true) => "已恢复退出时的进度",
                                (false, false) => "已读取即时存档",
                            }
                            .into(),
                        );
                        ui.set_pause_open(false);
                    }
                    Err(e) => ui.set_state_message(e.into()),
                }
            },
        );
    }

    pub fn save(&self, ui: &AppWindow, rt: &Runtime, exit: bool) {
        self.save_with(ui, rt, exit, false, None);
    }

    /// 退出整个应用前的自动存档（复用后台存档链路，避免与退出游戏逻辑重复）。
    pub fn save_for_app_exit(
        &self,
        ui: &AppWindow,
        rt: &Runtime,
        done: impl FnOnce(&AppWindow, &Rc<RefCell<Runtime>>, bool) + Send + 'static,
    ) {
        self.save_with(ui, rt, true, true, Some(Box::new(done)));
    }

    fn save_with(
        &self,
        ui: &AppWindow,
        rt: &Runtime,
        exit: bool,
        quit_app: bool,
        on_done: Option<Box<dyn FnOnce(&AppWindow, &Rc<RefCell<Runtime>>, bool) + Send>>,
    ) {
        if ui.get_busy() {
            return;
        }
        // 核心不支持即时存档（retro_serialize_size == 0，如 ruffle / FreeJ2ME）：
        // 退出由 on_exit_game 直接 leave，不产生 exit-error 阻塞；手动存档提示。
        if !rt.supports_save_state() {
            if !exit && !quit_app {
                ui.set_state_message("unsupported".into());
            }
            return;
        }
        let slot = retrobox_save::resolve_slot(exit, ui.get_slot());
        let failure = if exit { "exit-error" } else { "save-error" };
        let (Some(id), Some(core)) = (rt.active_game_id.clone(), rt.identity()) else {
            if !quit_app {
                ui.set_state_message(failure.into());
            }
            return;
        };
        let remote = rt.remote.clone();
        let local = remote
            .is_none()
            .then(|| rt.serialize_state().ok())
            .flatten();
        let (platform, core) = (rt.platform.clone(), core.to_owned());
        let engine = self.engine.clone();
        let session = self.clone();
        ui.set_busy(true);
        self.io.run(
            move || {
                let Some(bytes) = local.or_else(|| remote?.save().ok()) else {
                    return None;
                };
                retrobox_save::save_local_slot(
                    &engine.lock().unwrap(),
                    &id,
                    &platform,
                    &core,
                    slot,
                    bytes,
                )
                .map(|_| id)
                .ok()
            },
            move |ui, runtime, saved_id| {
                ui.set_busy(false);
                let saved = saved_id.is_some();
                if let Some(cb) = on_done {
                    cb(ui, runtime, saved);
                    return;
                }
                if !saved {
                    ui.set_state_message(failure.into());
                    ui.set_sync_status(status_name(SyncStatus::Failed));
                    if exit && !ui.get_pause_open() {
                        ui.set_pause_open(true);
                    }
                } else if exit {
                    session.leave(ui, runtime, true);
                } else {
                    if let Some(id) = saved_id {
                        inspect_slots_into_ui(ui, &session.engine, id);
                    }
                    ui.set_state_message("saved".into());
                    ui.set_sync_status(status_name(SyncStatus::LocalOnly));
                }
            },
        );
    }

    pub fn leave(&self, ui: &AppWindow, runtime: &Rc<RefCell<Runtime>>, saved: bool) {
        if ui.get_busy() {
            return;
        }
        let remote = runtime.borrow_mut().remote.take();
        if let Some(core) = remote {
            ui.set_busy(true);
            let session = self.clone();
            self.io.run(
                move || drop(core),
                move |ui, runtime, ()| {
                    ui.set_busy(false);
                    session.finish_leave(ui, runtime, saved);
                },
            );
        } else {
            self.finish_leave(ui, runtime, saved);
        }
    }

    /// 退出整个 App 前的安全核心卸载（保存电池 SRAM、回收子进程并停止模拟线程）。
    pub fn shutdown_active_game(
        &self,
        ui: &AppWindow,
        runtime: &Rc<RefCell<Runtime>>,
        done: impl FnOnce(&AppWindow) + Send + 'static,
    ) {
        let sram_pair = {
            let rt_b = runtime.borrow();
            rt_b.active_game_id.clone().zip(rt_b.sram_snapshot())
        };
        let remote = runtime.borrow_mut().remote.take();
        let sram_dir = self.sram_dir.clone();
        if let Some(core) = remote {
            ui.set_busy(true);
            self.io.run(
                move || {
                    if let Some((id, bytes)) = sram_pair {
                        write_sram_atomic(&sram_dir, &id, &bytes);
                    }
                    drop(core);
                },
                move |ui, runtime, ()| {
                    ui.set_busy(false);
                    runtime.borrow_mut().unload_game();
                    runtime.borrow_mut().input.clear_desktop();
                    runtime.borrow().audio.flush();
                    done(ui);
                },
            );
        } else {
            if let Some((id, bytes)) = sram_pair {
                self.io.run(
                    move || write_sram_atomic(&sram_dir, &id, &bytes),
                    move |ui, runtime, ()| {
                        runtime.borrow_mut().unload_game();
                        runtime.borrow_mut().input.clear_desktop();
                        runtime.borrow().audio.flush();
                        done(ui);
                    },
                );
                return;
            }
            runtime.borrow_mut().unload_game();
            runtime.borrow_mut().input.clear_desktop();
            runtime.borrow().audio.flush();
            done(ui);
        }
    }

    fn finish_leave(&self, ui: &AppWindow, runtime: &Rc<RefCell<Runtime>>, saved: bool) {
        let sram_pair = {
            let rt_b = runtime.borrow();
            rt_b.active_game_id.clone().zip(rt_b.sram_snapshot())
        };
        let sram_dir = self.sram_dir.clone();
        if let Some((id, bytes)) = sram_pair {
            self.io.run(move || write_sram_atomic(&sram_dir, &id, &bytes), |_, _, _| {});
        }
        runtime.borrow_mut().unload_game();
        runtime.borrow_mut().input.clear_desktop();
        runtime.borrow().audio.flush();
        ui.set_game_frame(slint::Image::default());
        ui.set_current_can_save_state(true);
        ui.set_disc_index(0);
        ui.set_disc_total(0);
        ui.set_pause_open(false);
        ui.set_current_page(ui.get_return_page());
        ui.set_sync_status("idle".into());
        ui.set_state_message(if saved { "auto-saved" } else { "" }.into());
        if saved {
            ui.set_toast(
                if ui.get_is_english() {
                    "Auto saved"
                } else {
                    "已自动存档"
                }
                .into(),
            );
        }
        refresh_library(ui, &self.library, &self.engine, &ui.get_library_query());
    }
}
