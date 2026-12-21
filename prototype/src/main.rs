mod android_credentials;
mod bios;
mod credentials;
mod crypto;
#[cfg(test)]
mod emulator;
mod library;
mod libretro;
mod metadata;
mod pairing;
mod runtime;
mod sync;

use bios::BiosReport;

use credentials::{CredentialStore, NativeCredentialStore};
use library::GameLibrary;
use libretro::{set_system_directory, LibretroNesCore};
use metadata::{MetadataQueue, MetadataResult};
use runtime::{choose_nes_rom, AudioOutput, InputPoller, Runtime, WgpuVideo};
use slint::{Color, ComponentHandle, Image, ModelRc, SharedString, VecModel};
use std::{
    cell::RefCell,
    env,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};
use sync::{
    ConflictChoice, LocalFolderProvider, SaveArtifact, SyncEngine, SyncProvider, SyncStatus,
    WebDavProvider,
};

slint::include_modules!();

type Engine = SyncEngine<Box<dyn SyncProvider + Send + Sync>>;

fn status_name(status: SyncStatus) -> SharedString {
    status.as_str().into()
}

fn display_game_title(path: impl AsRef<std::path::Path>) -> String {
    path.as_ref()
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("Unknown Game")
        .to_owned()
}

fn library_items(entries: &[library::GameEntry]) -> Vec<LibraryGame> {
    entries
        .iter()
        .map(|entry| {
            let digest = entry.sha256.as_bytes();
            let cover = entry
                .cover_path
                .as_ref()
                .and_then(|path| Image::load_from_path(path).ok())
                .unwrap_or_default();
            LibraryGame {
                game_id: entry.id.clone().into(),
                title: entry.title.clone().into(),
                platform: entry.platform.to_uppercase().into(),
                art_color: Color::from_rgb_u8(digest[0], digest[1], digest[2]),
                cover,
                favorite: entry.favorite,
            }
        })
        .collect()
}

fn refresh_library(ui: &AppWindow, library: &Arc<Mutex<GameLibrary>>, query: &str) {
    let library_guard = library.lock().unwrap();
    let entries = library_guard.filter(
        query,
        Some(ui.get_library_platform().as_str()),
        ui.get_library_favorites_only(),
        ui.get_library_recent_first(),
    );
    ui.set_library_games(ModelRc::new(VecModel::from(library_items(&entries))));
    let recent = library_guard
        .filter("", None, false, true)
        .into_iter()
        .take(4)
        .collect::<Vec<_>>();
    ui.set_recent_games(ModelRc::new(VecModel::from(library_items(&recent))));
}

fn default_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join("Library/Application Support/RetroBox");
        }
    }
    env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".retrobox-data")
}

fn bundled_nes_core() -> Option<PathBuf> {
    if let Ok(path) = env::var("RETROBOX_NES_CORE") {
        return Some(PathBuf::from(path));
    }
    let executable = env::current_exe().ok()?;
    let resources = executable
        .parent()?
        .parent()?
        .join("Resources/fceumm_libretro.dylib");
    resources.exists().then_some(resources)
}

fn bundled_nds_core() -> Option<PathBuf> {
    if let Ok(path) = env::var("RETROBOX_NDS_CORE") {
        return Some(PathBuf::from(path));
    }
    let executable = env::current_exe().ok()?;
    let resources = executable
        .parent()?
        .parent()?
        .join("Resources/melonds_libretro.dylib");
    resources.exists().then_some(resources)
}

fn seed_bundled_bios(destination: &std::path::Path) {
    let Some(executable) = env::current_exe().ok() else {
        return;
    };
    let source = executable
        .parent()
        .and_then(|path| path.parent())
        .map(|path| path.join("Resources/bios"));
    let Some(source) = source else { return };
    for name in ["bios7.bin", "bios9.bin", "README.txt"] {
        let from = source.join(name);
        let to = destination.join(name);
        if !to.exists() {
            let _ = std::fs::copy(from, to);
        }
    }
}

const AUTO_SLOT: u32 = 99;

fn save_progress(rt: &Runtime, engine: &Engine, slot: u32) -> Result<(), &'static str> {
    let id = rt.active_game_id.as_deref().ok_or("no-game")?;
    let bytes = rt.serialize_state().map_err(|_| "save-error")?;
    let artifact = SaveArtifact::new(
        id,
        &rt.platform,
        rt.identity().ok_or("no-game")?,
        slot,
        bytes,
    );
    engine.save_local(&artifact).map_err(|_| "save-error")
}

fn restore_progress(rt: &Runtime, engine: &Engine, slot: u32) -> Result<(), &'static str> {
    let id = rt.active_game_id.as_deref().ok_or("no-game")?;
    let state = engine
        .load_local(id, slot)
        .map_err(|_| "invalid")?
        .ok_or("empty")?;
    if state.platform != rt.platform
        || (state.core_id != "libretro-core" && Some(state.core_id.as_str()) != rt.identity())
    {
        return Err("incompatible");
    }
    rt.load_state(&state.bytes).map_err(|_| "incompatible")?;
    rt.audio.flush();
    Ok(())
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let root = env::var("RETROBOX_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| default_data_dir());
    let bios_config = root.join("bios-directory.txt");
    let bios_dir = env::var("RETROBOX_BIOS_DIR")
        .map(PathBuf::from)
        .or_else(|_| {
            std::fs::read_to_string(&bios_config)
                .ok()
                .map(|path| PathBuf::from(path.trim()))
                .ok_or(())
        })
        .unwrap_or_else(|_| root.join("bios"));
    std::fs::create_dir_all(&bios_dir).expect("cannot create BIOS directory");
    seed_bundled_bios(&bios_dir);
    let _ = std::fs::write(&bios_config, bios_dir.to_string_lossy().as_bytes());
    set_system_directory(&bios_dir).expect("cannot configure BIOS directory");
    let bios_report = BiosReport::inspect(&bios_dir);
    let store = NativeCredentialStore::new(
        "com.retrobox.sync",
        env::var("RETROBOX_DEVICE_ID").unwrap_or_else(|_| root.to_string_lossy().into_owned()),
    );
    ui.set_webdav(env::var_os("RETROBOX_WEBDAV_URL").is_some());
    let provider: Box<dyn SyncProvider + Send + Sync> =
        Box::new(LocalFolderProvider::new(&root).expect("cannot initialize local save provider"));
    let engine = Arc::new(Mutex::new(Engine::new(provider)));
    let library = Arc::new(Mutex::new(
        GameLibrary::open(root.join("library.tsv")).expect("cannot open game library"),
    ));
    let metadata_queue = MetadataQueue::from_env(root.join("cover-cache"));
    if metadata_queue.enabled() {
        for entry in library.lock().unwrap().entries().iter().cloned() {
            metadata_queue.enqueue(entry);
        }
    }
    let runtime = Rc::new(RefCell::new(Runtime {
        video: WgpuVideo::new().ok(),
        audio: AudioOutput::new(),
        input: InputPoller::new(),
        active_game_id: None,
        parked_nds: None,
        platform: "nes".into(),
        nes_core: bundled_nes_core()
            .map(|path| unsafe { LibretroNesCore::load(path).expect("cannot load NES core") }),
        nds_core: bundled_nds_core()
            .map(|path| unsafe { LibretroNesCore::load_nds(path).expect("cannot load NDS core") }),
    }));
    if let Ok(rom_path) = env::var("RETROBOX_NDS_ROM") {
        if bios_report.is_bootable() {
            let hash = GameLibrary::hash_file(&rom_path).expect("cannot hash RETROBOX_NDS_ROM");
            runtime
                .borrow_mut()
                .load_nds_rom(&rom_path, format!("nds-{:.16}", hash))
                .expect("cannot load RETROBOX_NDS_ROM");
            ui.set_current_game_title(display_game_title(&rom_path).into());
            ui.set_current_game_platform("NDS".into());
            ui.set_state_message("".into());
            ui.set_sync_status("idle".into());
            ui.set_current_page("playing".into());
        } else {
            ui.set_library_status("NDS BIOS/固件缺失，请先到设置页配置".into());
        }
    } else if let Ok(rom_path) = env::var("RETROBOX_NES_ROM") {
        let hash = GameLibrary::hash_file(&rom_path).expect("cannot hash RETROBOX_NES_ROM");
        runtime
            .borrow_mut()
            .load_rom(&rom_path, format!("nes-{:.16}", hash))
            .expect("cannot load RETROBOX_NES_ROM");
        ui.set_current_game_title(display_game_title(&rom_path).into());
        ui.set_current_game_platform("NES".into());
        ui.set_state_message("".into());
        ui.set_sync_status("idle".into());
        ui.set_current_page("playing".into());
    }
    if let Some(id) = runtime.borrow().active_game_id.as_ref() {
        if let Ok(path) = env::var("RETROBOX_NDS_ROM").or_else(|_| env::var("RETROBOX_NES_ROM")) {
            let mut catalog = library.lock().unwrap();
            let _ = catalog.scan_and_upsert(path);
            let _ = catalog.mark_played(id);
        }
    }
    ui.set_pairing_status(if store.get(pairing::KEY).ok().flatten().is_some() {
        "paired".into()
    } else {
        "unpaired".into()
    });
    ui.set_bios_status(bios_report.summary().into());
    ui.set_bios_detail(bios_report.details().into());
    refresh_library(&ui, &library, "");
    if !runtime.borrow().has_game() {
        if let Some(entry) = library
            .lock()
            .unwrap()
            .filter("", None, false, true)
            .into_iter()
            .next()
        {
            ui.set_current_game_title(entry.title.into());
            ui.set_current_game_platform(entry.platform.to_uppercase().into());
        }
    }

    ui.on_navigate({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        move |page| {
            if let Some(ui) = ui_handle.upgrade() {
                if page == "favorites" {
                    ui.set_library_favorites_only(true);
                    ui.set_current_page("library".into());
                    refresh_library(&ui, &library, &ui.get_library_query());
                } else {
                    ui.set_current_page(page);
                }
                ui.set_pause_open(false);
            }
        }
    });

    ui.on_toggle_language({
        let ui_handle = ui.as_weak();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_is_english(!ui.get_is_english());
            }
        }
    });

    ui.on_stylus({
        let runtime = Rc::clone(&runtime);
        move |x, y, down| runtime.borrow_mut().input.touch(x, y, down)
    });
    ui.on_clear_controls({
        let runtime = Rc::clone(&runtime);
        move || runtime.borrow_mut().input.clear_desktop()
    });
    ui.on_keyboard_input({
        let runtime = Rc::clone(&runtime);
        move |key, pressed| {
            runtime
                .borrow_mut()
                .input
                .set_keyboard_key(key.as_str(), pressed);
        }
    });

    ui.on_launch_game({
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        let library = library.clone();
        let engine = engine.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                if runtime.borrow().has_game() {
                    ui.set_current_page("playing".into());
                    return;
                }
                let latest = library
                    .lock()
                    .unwrap()
                    .filter("", None, false, true)
                    .into_iter()
                    .next();
                ui.set_current_page("library".into());
                if let Some(entry) = latest {
                    ui.invoke_launch_library_game(entry.id.into());
                    if runtime.borrow().has_game() {
                        match restore_progress(
                            &runtime.borrow(),
                            &engine.lock().unwrap(),
                            AUTO_SLOT,
                        ) {
                            Ok(()) => ui.set_state_message("auto-loaded".into()),
                            Err("empty") => (),
                            Err(err) => {
                                ui.set_state_message(err.into());
                                ui.set_pause_open(true);
                            }
                        }
                    }
                }
            }
        }
    });

    ui.on_choose_rom({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(&runtime);
        let library = Arc::clone(&library);
        let bios_dir = bios_dir.clone();
        move || {
            let Some(path) = choose_nes_rom() else {
                return;
            };
            let is_nds = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("nds"));
            let result = GameLibrary::hash_file(&path).and_then(|hash| {
                if is_nds && !BiosReport::inspect(&bios_dir).is_bootable() {
                    return Err(std::io::Error::other(
                        "NDS BIOS/firmware missing. Configure it in Settings first",
                    ));
                }
                let game_id = format!("{}-{:.16}", if is_nds { "nds" } else { "nes" }, hash);
                let result = if is_nds {
                    runtime.borrow_mut().load_nds_rom(&path, game_id)
                } else {
                    runtime.borrow_mut().load_rom(&path, game_id)
                };
                result.map_err(std::io::Error::other)
            });
            if result.is_ok() {
                let mut catalog = library.lock().unwrap();
                let _ = catalog.scan_and_upsert(&path);
                if let Some(id) = runtime.borrow().active_game_id.as_ref() {
                    let _ = catalog.mark_played(id);
                }
            }
            if let Some(ui) = ui_handle.upgrade() {
                if result.is_ok() {
                    ui.set_current_game_title(display_game_title(&path).into());
                    ui.set_current_game_platform(if is_nds { "NDS" } else { "NES" }.into());
                    refresh_library(&ui, &library, &ui.get_library_query());
                    ui.set_state_message("".into());
                    ui.set_sync_status("idle".into());
                    ui.set_current_page("playing".into());
                } else if let Err(error) = result {
                    ui.set_library_status(format!("Load failed: {error}").into());
                }
            }
        }
    });

    ui.on_choose_bios({
        let ui_handle = ui.as_weak();
        let bios_config = bios_config.clone();
        move || {
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            if std::fs::create_dir_all(&path).is_ok()
                && std::fs::write(&bios_config, path.to_string_lossy().as_bytes()).is_ok()
                && set_system_directory(&path).is_ok()
            {
                let report = BiosReport::inspect(&path);
                if let Some(ui) = ui_handle.upgrade() {
                    ui.set_bios_status(report.summary().into());
                    ui.set_bios_detail(report.details().into());
                }
            }
        }
    });

    ui.on_scan_library({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        let metadata_queue_for_scan = metadata_queue.clone();
        move || {
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            let scan_result = library.lock().unwrap().scan_and_upsert(path);
            let status = scan_result.map(|count| {
                if metadata_queue_for_scan.enabled() {
                    for entry in library.lock().unwrap().entries().iter().cloned() {
                        metadata_queue_for_scan.enqueue(entry);
                    }
                }
                format!("scanned-{count}")
            });
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_library_status(status.unwrap_or_else(|_| "scan-failed".into()).into());
                refresh_library(&ui, &library, &ui.get_library_query());
            }
        }
    });

    ui.on_search_library({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        move |query| {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_library_query(query.clone());
                refresh_library(&ui, &library, query.as_str());
            }
        }
    });

    ui.on_set_library_platform({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        move |platform| {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_library_platform(platform.clone());
                refresh_library(&ui, &library, &ui.get_library_query());
            }
        }
    });

    ui.on_toggle_library_favorites({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_library_favorites_only(!ui.get_library_favorites_only());
                refresh_library(&ui, &library, &ui.get_library_query());
            }
        }
    });

    ui.on_toggle_library_recent({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_library_recent_first(!ui.get_library_recent_first());
                refresh_library(&ui, &library, &ui.get_library_query());
            }
        }
    });

    ui.on_toggle_library_favorite({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        move |game_id| {
            let _ = library.lock().unwrap().toggle_favorite(game_id.as_str());
            if let Some(ui) = ui_handle.upgrade() {
                refresh_library(&ui, &library, &ui.get_library_query());
            }
        }
    });

    ui.on_launch_library_game({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(&runtime);
        let library = Arc::clone(&library);
        move |game_id| {
            let entry = library
                .lock()
                .unwrap()
                .entries()
                .iter()
                .find(|entry| entry.id == game_id.as_str())
                .cloned();
            if let Some(entry) = entry {
                let game_id = entry.id.clone();
                let load_result = if entry.platform == "nds" {
                    runtime
                        .borrow_mut()
                        .load_nds_rom(&entry.path, game_id.clone())
                } else {
                    runtime.borrow_mut().load_rom(&entry.path, game_id.clone())
                };
                let loaded = load_result.is_ok();
                if loaded {
                    if let Some(ui) = ui_handle.upgrade() {
                        ui.set_current_game_title(entry.title.clone().into());
                        ui.set_current_game_platform(entry.platform.to_uppercase().into());
                    }
                    let _ = library.lock().unwrap().mark_played(&game_id);
                    refresh_library(&ui_handle.upgrade().unwrap(), &library, "");
                }
                if loaded {
                    if let Some(ui) = ui_handle.upgrade() {
                        refresh_library(&ui, &library, &ui.get_library_query());
                        ui.set_state_message("".into());
                        ui.set_sync_status("idle".into());
                        ui.set_current_page("playing".into());
                    }
                } else if let (Some(ui), Err(error)) = (ui_handle.upgrade(), load_result) {
                    ui.set_library_status(format!("Load failed: {error}").into());
                }
            }
        }
    });

    ui.on_toggle_pause({
        let runtime = runtime.clone();
        let ui_handle = ui.as_weak();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                if !ui.get_pause_open() {
                    let rt = runtime.borrow();
                    rt.audio.flush();
                    eprintln!(
                        "Paused {:?}, non-silent CPAL output frames: {}",
                        rt.active_game_id,
                        rt.audio.audible_frames()
                    );
                }
                ui.set_state_message("".into());
                ui.set_pause_open(!ui.get_pause_open());
            }
        }
    });

    ui.on_save_state({
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        let engine = engine.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                let slot = ui.get_slot() as u32;
                let result = save_progress(&runtime.borrow(), &engine.lock().unwrap(), slot);
                ui.set_state_message(result.err().unwrap_or("saved").into());
                ui.set_sync_status(status_name(if result.is_ok() {
                    SyncStatus::LocalOnly
                } else {
                    SyncStatus::Failed
                }));
            }
        }
    });
    ui.on_load_state({
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        let engine = engine.clone();
        move |auto| {
            if let Some(ui) = weak.upgrade() {
                let slot = if auto {
                    AUTO_SLOT
                } else {
                    ui.get_slot() as u32
                };
                let result = restore_progress(&runtime.borrow(), &engine.lock().unwrap(), slot);
                ui.set_state_message(
                    result
                        .err()
                        .unwrap_or(if auto { "auto-loaded" } else { "loaded" })
                        .into(),
                );
                if result.is_ok() {
                    ui.set_pause_open(false);
                }
            }
        }
    });
    ui.on_restart_game({
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                runtime.borrow_mut().restart();
                ui.set_pause_open(false);
                ui.set_state_message("".into());
            }
        }
    });
    ui.on_exit_game({
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        let engine = engine.clone();
        move |skip_save| {
            if let Some(ui) = weak.upgrade() {
                if !skip_save
                    && save_progress(&runtime.borrow(), &engine.lock().unwrap(), AUTO_SLOT).is_err()
                {
                    ui.set_state_message("exit-error".into());
                    return;
                }
                runtime.borrow_mut().unload_game();
                ui.set_pause_open(false);
                ui.set_current_page("home".into());
                ui.set_sync_status("idle".into());
                ui.set_state_message(if skip_save { "" } else { "auto-saved" }.into());
            }
        }
    });

    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(16), {
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(&runtime);
        let library = Arc::clone(&library);
        let metadata_queue = metadata_queue.clone();
        move || {
            let mut metadata_changed = false;
            for result in metadata_queue.drain() {
                match result {
                    MetadataResult::Applied {
                        game_id,
                        title,
                        platform,
                        cover_path,
                    } => {
                        let _ = library
                            .lock()
                            .unwrap()
                            .apply_metadata(&game_id, title, platform, cover_path);
                        metadata_changed = true;
                    }
                    MetadataResult::Failed {
                        game_id: _,
                        error: _,
                    } => {}
                }
            }
            if let Some(ui) = ui_handle.upgrade() {
                if ui.get_current_page() == "playing" && !ui.get_pause_open() {
                    let image = runtime.borrow_mut().tick().ok().flatten();
                    if let Some(image) = image {
                        ui.set_game_frame(image);
                    }
                }
                if metadata_changed {
                    refresh_library(&ui, &library, &ui.get_library_query());
                }
            }
        }
    });

    let sync_slot = {
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        let store = store.clone();
        let pending = Arc::new(Mutex::new(None::<Engine>));
        move |decision: Option<ConflictChoice>| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_sync_status() == "syncing" {
                return;
            }
            let Some(id) = runtime.borrow().active_game_id.clone() else {
                ui.set_sync_status("no-game".into());
                return;
            };
            let slot = ui.get_slot() as u32;
            ui.set_sync_status(status_name(SyncStatus::Syncing));
            let (weak, store, root, pending) =
                (weak.clone(), store.clone(), root.clone(), pending.clone());
            std::thread::spawn(move || {
                let result = (|| {
                    let mut pending = pending.lock().unwrap();
                    let engine = if decision.is_some() {
                        pending.take().ok_or("changed")?
                    } else {
                        *pending = None;
                        let provider: Box<dyn SyncProvider + Send + Sync> =
                            if let Ok(url) = env::var("RETROBOX_WEBDAV_URL") {
                                let password = match env::var("RETROBOX_SYNC_PASSWORD") {
                                    Ok(v) => v,
                                    Err(_) => store
                                        .get(pairing::KEY)
                                        .map_err(|_| "storage")?
                                        .ok_or("key")?,
                                };
                                Box::new(
                                    WebDavProvider::new(
                                        root,
                                        url,
                                        env::var("RETROBOX_WEBDAV_USER").unwrap_or_default(),
                                        env::var("RETROBOX_WEBDAV_PASSWORD").unwrap_or_default(),
                                        password,
                                    )
                                    .map_err(|_| "config")?,
                                )
                            } else {
                                Box::new(LocalFolderProvider::new(root).map_err(|_| "failed")?)
                            };
                        Engine::new(provider)
                    };
                    let status = engine.sync(&id, slot, decision).map_err(|err| match err {
                        sync::SyncError::Unauthorized => "auth",
                        sync::SyncError::Crypto(_) => "decrypt",
                        sync::SyncError::Network(_) => "network",
                        sync::SyncError::Changed => "changed",
                        sync::SyncError::Io(_) => "failed",
                    })?;
                    if status == SyncStatus::Conflict {
                        *pending = Some(engine);
                    }
                    Ok::<_, &'static str>(status.as_str())
                })()
                .unwrap_or_else(|err| err);
                let _ = weak.upgrade_in_event_loop(move |ui| ui.set_sync_status(result.into()));
            });
        }
    };
    let sync_now = sync_slot.clone();
    ui.on_sync_now(move || sync_now(None));
    ui.on_resolve_conflict(move |choice| {
        sync_slot(Some(if choice == "local" {
            ConflictChoice::KeepLocal
        } else {
            ConflictChoice::UseRemote
        }))
    });

    let cancel = Rc::new(RefCell::new(None::<Arc<std::sync::atomic::AtomicBool>>));
    ui.on_cancel_pairing({
        let cancel = cancel.clone();
        move || {
            if let Some(flag) = cancel.borrow().as_ref() {
                flag.store(true, std::sync::atomic::Ordering::Release);
            }
        }
    });
    let start_pairing = {
        let weak = ui.as_weak();
        move |peer: Option<(String, String)>| {
            let Some(ui) = weak.upgrade() else { return };
            if matches!(ui.get_pairing_status().as_str(), "waiting" | "joining") {
                return;
            }
            if env::var_os("RETROBOX_SYNC_PASSWORD").is_some() {
                ui.set_pairing_status("override".into());
                return;
            }
            if !cfg!(target_os = "macos") {
                ui.set_pairing_status("storage".into());
                return;
            }
            let invite = if peer.is_none() {
                let Ok(invite) = pairing::Invitation::new() else {
                    ui.set_pairing_status("network".into());
                    return;
                };
                *cancel.borrow_mut() = Some(invite.cancelled.clone());
                ui.set_pairing_code(format!("{}   ·   {}", invite.address, invite.code).into());
                ui.set_pairing_status("waiting".into());
                Some(invite)
            } else {
                ui.set_pairing_status("joining".into());
                None
            };
            let (weak, store) = (weak.clone(), store.clone());
            std::thread::spawn(move || {
                let result = match (invite, peer) {
                    (Some(invite), _) => invite.serve(&store),
                    (_, Some((address, code))) => pairing::join(&address, &code, &store),
                    _ => Err("invalid"),
                };
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_pairing_code("".into());
                    ui.set_pairing_status(result.err().unwrap_or("paired").into());
                });
            });
        }
    };
    let create = start_pairing.clone();
    ui.on_create_pairing(move || create(None));
    ui.on_accept_pairing(move |address, code| {
        start_pairing(Some((address.to_string(), code.to_string())))
    });

    ui.run()
}
