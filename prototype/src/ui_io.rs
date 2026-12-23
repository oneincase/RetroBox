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
}

fn restore(rt: &Runtime, state: SaveArtifact) -> Result<(), &'static str> {
    if rt.active_game_id.as_ref() != Some(&state.game_id)
        || state.platform != rt.platform
        || (state.core_id != "libretro-core" && Some(state.core_id.as_str()) != rt.identity().as_deref())
    {
        return Err("incompatible");
    }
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
    state: &SaveArtifact,
) -> Result<(), &'static str> {
    if state.game_id != id
        || state.platform != "nds"
        || (state.core_id != "libretro-core" && state.core_id != remote.identity)
    {
        return Err("incompatible");
    }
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
                        if out.image.is_some() {
                            rt.pending_picture = out.image;
                        }
                    }
                    Err(error) => {
                        drop(rt);
                        eprintln!("NDS worker stopped: {error}");
                        session.leave(ui, runtime, false);
                        show_load_error(ui, "NDS 核心已退出，原有即时存档保留");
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
        let imported = matches!(source, LaunchSource::File(_));
        let bios = PathBuf::from(ui.get_bios_path().as_str());
        let bootable = ui.get_bios_bootable();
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
                let state = if slot < 0 {
                    None
                } else {
                    engine
                        .lock()
                        .unwrap()
                        .load_local(&entry.id, slot as u32)
                        .map_err(|_| "Cannot read save / 无法读取存档")?
                };
                if (0..3).contains(&slot) && state.is_none() {
                    return Err("Empty slot / 此槽位暂无存档".to_owned());
                }
                if platforms::profile_for(&entry.platform).is_some_and(|p| p.needs_bios)
                    && !bootable
                {
                    return Err("请在设置中配置 BIOS / Configure BIOS in Settings".into());
                }
                let remote = if cfg!(unix)
                    && matches!(entry.platform.as_str(), "nds" | "dreamcast")
                {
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
                    let restored = state.as_ref().map(|s| restore_remote(&core, &entry.id, s));
                    Some((Arc::new(core), restored))
                } else {
                    None
                };
                let mut bytes = bytes;
                let psp = if entry.platform == "psp" {
                    Some(load_psp(&entry.path, &entry.id, std::mem::take(&mut bytes))?)
                } else {
                    None
                };
                Ok::<_, String>((entry, bytes, state, remote, psp))
            },
            move |ui, runtime, result| {
                ui.set_busy(false);
                ui.set_detail_open(false);
                let result = result.and_then(|(entry, bytes, state, remote, psp)| {
                    let restored = if let Some((core, restored)) = remote {
                        let mut rt = runtime.borrow_mut();
                        rt.platform = entry.platform.clone();
                        rt.active_game_id = Some(entry.id.clone());
                        rt.remote = Some(core);
                        rt.frame_pending = false;
                        restored
                    } else if let Some(loaded) = psp {
                        runtime.borrow_mut().attach_psp(loaded, entry.id.clone());
                        state.map(|state| restore(&runtime.borrow(), state))
                    } else {
                        runtime.borrow_mut().load_prepared(
                            &entry.path,
                            &entry.platform,
                            entry.id.clone(),
                            bytes,
                        )?;
                        state.map(|state| restore(&runtime.borrow(), state))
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
        let slot = if auto {
            AUTO_SLOT
        } else {
            ui.get_slot() as u32
        };
        let engine = self.engine.clone();
        ui.set_busy(true);
        self.io.run(
            move || {
                engine
                    .lock()
                    .unwrap()
                    .load_local(&id, slot)
                    .map_err(|_| "invalid")
                    .and_then(|s| s.ok_or("empty"))
                    .and_then(|state| {
                        if let Some(core) = remote {
                            restore_remote(&core, &id, &state)?;
                            Ok(None)
                        } else {
                            Ok(Some(state))
                        }
                    })
            },
            move |ui, rt, result| {
                ui.set_busy(false);
                match result.and_then(|s| s.map_or(Ok(()), |state| restore(&rt.borrow(), state))) {
                    Ok(()) => {
                        rt.borrow().audio.flush();
                        ui.set_state_message(if auto { "auto-loaded" } else { "loaded" }.into());
                        ui.set_pause_open(false);
                    }
                    Err(e) => ui.set_state_message(e.into()),
                }
            },
        );
    }

    pub fn save(&self, ui: &AppWindow, rt: &Runtime, exit: bool) {
        if ui.get_busy() {
            return;
        }
        // 核心不支持即时存档（retro_serialize_size == 0，如 ruffle / FreeJ2ME）：
        // 退出由 on_exit_game 直接 leave，不产生 exit-error 阻塞；手动存档提示。
        if !rt.supports_save_state() {
            if !exit {
                ui.set_state_message("unsupported".into());
            }
            return;
        }
        let slot = if exit {
            AUTO_SLOT
        } else {
            ui.get_slot() as u32
        };
        let failure = if exit { "exit-error" } else { "save-error" };
        let (Some(id), Some(core)) = (rt.active_game_id.clone(), rt.identity()) else {
            ui.set_state_message(failure.into());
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
                    return false;
                };
                let artifact = SaveArtifact::new(&id, &platform, &core, slot, bytes);
                engine.lock().unwrap().save_local(&artifact).is_ok()
            },
            move |ui, runtime, saved| {
                ui.set_busy(false);
                if !saved {
                    ui.set_state_message(failure.into());
                    ui.set_sync_status(status_name(SyncStatus::Failed));
                } else if exit {
                    session.leave(ui, runtime, true);
                } else {
                    ui.set_state_message("saved".into());
                    ui.set_sync_status(status_name(SyncStatus::LocalOnly));
                }
            },
        );
    }

    pub fn leave(&self, ui: &AppWindow, runtime: &Rc<RefCell<Runtime>>, saved: bool) {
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

    fn finish_leave(&self, ui: &AppWindow, runtime: &Rc<RefCell<Runtime>>, saved: bool) {
        runtime.borrow_mut().unload_game();
        runtime.borrow_mut().input.clear_desktop();
        runtime.borrow().audio.flush();
        ui.set_game_frame(slint::Image::default());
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
