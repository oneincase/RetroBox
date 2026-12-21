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
mod platforms;
mod runtime;
mod sync;

use bios::BiosReport;

use credentials::{CredentialStore, NativeCredentialStore};
use library::GameLibrary;
use libretro::{set_system_directory, LibretroCore};
use metadata::{MetadataQueue, MetadataResult};
use platforms::{PlatformProfile, PROFILES};
use runtime::{choose_rom, Runtime};
use slint::{Color, ComponentHandle, Image, Model, ModelRc, SharedString, VecModel};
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

fn library_items(
    entries: &[library::GameEntry],
    save_counts: &std::collections::HashMap<String, i32>,
) -> Vec<LibraryGame> {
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
                platform: platforms::display_for(&entry.platform).into(),
                art_color: Color::from_rgb_u8(digest[0], digest[1], digest[2]),
                cover,
                favorite: entry.favorite,
                last_played_at: entry.last_played_at as i32,
                save_count: save_counts.get(&entry.id).copied().unwrap_or(0),
            }
        })
        .collect()
}

fn recent_save_counts(
    engine: &Arc<Mutex<Engine>>,
    entries: &[library::GameEntry],
) -> std::collections::HashMap<String, i32> {
    let mut counts = std::collections::HashMap::new();
    for entry in entries.iter().take(8) {
        let mut count = 0;
        for slot in [0u32, 1, 2, AUTO_SLOT] {
            if engine
                .lock()
                .unwrap()
                .load_local(&entry.id, slot)
                .ok()
                .flatten()
                .is_some()
            {
                count += 1;
            }
        }
        counts.insert(entry.id.clone(), count);
    }
    counts
}

/// 已发布到 UI 的行数据镜像（library 网格 + 最近游玩）。
/// 封面到达时按 game_id 增量更新单行，避免全量重建模型卡顿 UI。
/// 仅在 UI 线程访问（drain 与 refresh 都在 UI 线程），故用 thread_local。
thread_local! {
    static PUBLISHED_LIBRARY: std::cell::RefCell<Vec<LibraryGame>> =
        std::cell::RefCell::new(Vec::new());
    static PUBLISHED_RECENT: std::cell::RefCell<Vec<LibraryGame>> =
        std::cell::RefCell::new(Vec::new());
}

fn refresh_library(
    ui: &AppWindow,
    library: &Arc<Mutex<GameLibrary>>,
    engine: &Arc<Mutex<Engine>>,
    query: &str,
) {
    let library_guard = library.lock().unwrap();
    let entries = library_guard.filter(
        query,
        Some(ui.get_library_platform().as_str()),
        ui.get_library_favorites_only(),
        false,
    );
    let recent = library_guard
        .filter("", None, false, true)
        .into_iter()
        .take(6)
        .collect::<Vec<_>>();
    let all = library_guard.entries().to_vec();
    drop(library_guard);
    let save_counts = recent_save_counts(engine, &recent);
    let games = library_items(&entries, &std::collections::HashMap::new());
    let recent_items = library_items(&recent, &save_counts);
    ui.set_library_games(ModelRc::new(VecModel::from(games.clone())));
    ui.set_recent_games(ModelRc::new(VecModel::from(recent_items.clone())));
    PUBLISHED_LIBRARY.with(|mirror| *mirror.borrow_mut() = games);
    PUBLISHED_RECENT.with(|mirror| *mirror.borrow_mut() = recent_items);
    // 首页“按平台进入”：真实平台与数量
    let cards: Vec<PlatformCard> = platforms::PROFILES
        .iter()
        .filter_map(|profile| {
            let count = all.iter().filter(|e| e.platform == profile.id).count() as i32;
            (count > 0).then(|| PlatformCard {
                id: profile.id.into(),
                label: profile.display_name.into(),
                count: count.into(),
            })
        })
        .collect();
    ui.set_platform_cards(ModelRc::new(VecModel::from(cards)));
}

/// 单行增量更新：封面/标题到达时只替换受影响的一行（UI 线程 ~1ms）。
fn apply_metadata_to_models(
    ui: &AppWindow,
    game_id: &str,
    title: &Option<String>,
    cover_path: &Option<PathBuf>,
) {
    let update_row = |model: &ModelRc<LibraryGame>, mirror: &mut Vec<LibraryGame>| {
        if let Some(index) = mirror
            .iter()
            .position(|item| item.game_id.as_str() == game_id)
        {
            let mut row = mirror[index].clone();
            if let Some(new_title) = title {
                row.title = new_title.clone().into();
            }
            if let Some(path) = cover_path {
                row.cover = Image::load_from_path(path).unwrap_or_default();
            }
            mirror[index] = row.clone();
            model.set_row_data(index, row);
        }
    };
    PUBLISHED_LIBRARY.with(|mirror| {
        let library_model = ui.get_library_games();
        update_row(&library_model, &mut mirror.borrow_mut());
    });
    PUBLISHED_RECENT.with(|mirror| {
        let recent_model = ui.get_recent_games();
        update_row(&recent_model, &mut mirror.borrow_mut());
    });
}

fn apply_bios_report(ui: &AppWindow, report: &BiosReport) {
    ui.set_bios_status(report.summary().into());
    ui.set_bios_path(report.directory.to_string_lossy().into_owned().into());
    ui.set_bios_complete(report.is_complete());
    ui.set_bios_ok_count(
        report
            .files
            .iter()
            .filter(|f| matches!(f.status, bios::BiosFileStatus::Valid { .. }))
            .count() as i32,
    );
    let files: Vec<BiosFileInfo> = report
        .files
        .iter()
        .map(|file| {
            let (detail, ok) = match &file.status {
                bios::BiosFileStatus::Valid { sha256, bytes } => {
                    (format!("{} bytes · sha256 {}", bytes, &sha256[..16]), true)
                }
                bios::BiosFileStatus::Missing => ("missing".to_owned(), false),
                bios::BiosFileStatus::InvalidSize { actual, expected } => {
                    (format!("{actual} bytes · expected {expected:?}"), false)
                }
            };
            BiosFileInfo {
                name: file.name.into(),
                detail: detail.into(),
                ok,
            }
        })
        .collect();
    ui.set_bios_files(ModelRc::new(VecModel::from(files)));
}

fn now_hhmm() -> String {
    use chrono::Timelike;
    let now = chrono::Local::now();
    format!("{:02}:{:02}", now.hour(), now.minute())
}

fn now_unix() -> i32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i32)
        .unwrap_or(0)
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

/// 惰性核心加载器：按平台档案解析核心路径（环境变量 → App Resources → 开发仓
/// prototype/macos/），首次用到该平台时才加载，缺失不再阻断启动。
fn load_platform_core(profile: &PlatformProfile) -> Result<LibretroCore, String> {
    let path = platforms::resolve_core_path(profile)
        .ok_or_else(|| format!("core dylib not found: {}", profile.default_core_file))?;
    unsafe { LibretroCore::load(path, profile) }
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
    let runtime = Rc::new(RefCell::new(Runtime::new(load_platform_core)));
    // 启动环境引导：按平台档案遍历 RETROBOX_<PLATFORM>_ROM，加载失败不阻断启动
    let mut boot_rom_path: Option<String> = None;
    for profile in PROFILES {
        let Ok(rom_path) = env::var(profile.rom_env_var) else {
            continue;
        };
        if profile.needs_bios && !bios_report.is_bootable() {
            ui.set_library_status(
                format!("{} BIOS/固件缺失，请先到设置页配置", profile.display_name).into(),
            );
            continue;
        }
        let hash = GameLibrary::hash_file(&rom_path)
            .unwrap_or_else(|error| panic!("cannot hash {}: {error}", profile.rom_env_var));
        let result = runtime.borrow_mut().load_rom(
            &rom_path,
            profile.id,
            format!("{}-{:.16}", profile.id, hash),
        );
        match result {
            Ok(()) => {
                boot_rom_path = Some(rom_path.clone());
                ui.set_current_game_title(display_game_title(&rom_path).into());
                ui.set_current_game_platform(profile.display_name.into());
                ui.set_state_message("".into());
                ui.set_sync_status("idle".into());
                ui.set_current_page("playing".into());
                break;
            }
            Err(error) => {
                ui.set_library_status(format!("Load failed: {error}").into());
            }
        }
    }
    if let (Some(id), Some(path)) = (
        runtime.borrow().active_game_id.as_ref(),
        boot_rom_path.as_deref(),
    ) {
        let mut catalog = library.lock().unwrap();
        let _ = catalog.scan_and_upsert(path);
        let _ = catalog.mark_played(id);
    }
    let chips: Vec<PlatformChip> = std::iter::once(PlatformChip {
        id: "all".into(),
        label: "".into(), // slint 侧按 id 渲染双语「全部」
    })
    .chain(platforms::PROFILES.iter().map(|profile| PlatformChip {
        id: profile.id.into(),
        label: profile.display_name.into(),
    }))
    .collect();
    ui.set_platform_chips(ModelRc::new(VecModel::from(chips)));
    ui.set_pairing_status(if store.get(pairing::KEY).ok().flatten().is_some() {
        "paired".into()
    } else {
        "unpaired".into()
    });
    apply_bios_report(&ui, &bios_report);
    ui.set_cover_mode(if std::env::var("RETROBOX_METADATA_URL").is_ok() {
        "custom".into()
    } else if std::env::var("RETROBOX_METADATA_AUTO").as_deref() == Ok("off") {
        "off".into()
    } else {
        "auto".into()
    });
    refresh_library(&ui, &library, &engine, "");
    if !runtime.borrow().has_game() {
        if let Some(entry) = library
            .lock()
            .unwrap()
            .filter("", None, false, true)
            .into_iter()
            .next()
        {
            ui.set_current_game_title(entry.title.into());
            ui.set_current_game_platform(platforms::display_for(&entry.platform).into());
        }
    }

    ui.on_navigate({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        let engine = Arc::clone(&engine);
        move |page| {
            if let Some(ui) = ui_handle.upgrade() {
                match page.as_str() {
                    "favorites" => {
                        ui.set_library_favorites_only(true);
                        ui.set_library_platform("all".into());
                    }
                    "library" => {
                        ui.set_library_favorites_only(false);
                    }
                    _ => {}
                }
                ui.set_current_page(page);
                ui.set_pause_open(false);
                refresh_library(&ui, &library, &engine, &ui.get_library_query());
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
        let engine = Arc::clone(&engine);
        move || {
            let Some(path) = choose_rom() else {
                return;
            };
            let result = match platforms::profile_for_path(&path) {
                Some(profile) => GameLibrary::hash_file(&path).and_then(|hash| {
                    if profile.needs_bios && !BiosReport::inspect(&bios_dir).is_bootable() {
                        return Err(std::io::Error::other(format!(
                            "{} BIOS/firmware missing. Configure it in Settings first",
                            profile.display_name
                        )));
                    }
                    runtime
                        .borrow_mut()
                        .load_rom(&path, profile.id, format!("{}-{:.16}", profile.id, hash))
                        .map_err(std::io::Error::other)
                }),
                None => Err(std::io::Error::other("unsupported ROM file type")),
            };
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
                    ui.set_current_game_platform(
                        platforms::display_for(&runtime.borrow().platform).into(),
                    );
                    refresh_library(&ui, &library, &engine, &ui.get_library_query());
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
                    apply_bios_report(&ui, &report);
                }
            }
        }
    });

    ui.on_scan_library({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        let metadata_queue_for_scan = metadata_queue.clone();
        let engine = Arc::clone(&engine);
        move || {
            // 文件对话框在 UI 线程弹出；读盘与哈希移入后台线程，
            // 库锁按文件短暂持有，界面保持可交互并显示进度
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_library_status("scanning-0".into());
                ui.set_scan_active(true);
                ui.set_scan_done(0);
                ui.set_scan_total(0);
            }
            let ui_handle = ui_handle.clone();
            let library_for_scan = Arc::clone(&library);
            let engine_for_scan = Arc::clone(&engine);
            let metadata_queue_for_scan = metadata_queue_for_scan.clone();
            std::thread::spawn(move || {
                let files = GameLibrary::collect_rom_paths(&path);
                let total = files.len();
                let mut added = 0;
                for (index, file) in files.iter().enumerate() {
                    let Some(entry) = GameLibrary::build_entry(file) else {
                        continue;
                    };
                    if library_for_scan.lock().unwrap().upsert_entry(entry) {
                        added += 1;
                    }
                    let done = index + 1;
                    if done % 20 == 0 || done == total {
                        let _ = ui_handle.upgrade_in_event_loop(move |ui| {
                            ui.set_library_status(format!("scanning-{done}-{total}").into());
                            ui.set_scan_done(done as i32);
                            ui.set_scan_total(total as i32);
                        });
                    }
                }
                let _ = library_for_scan.lock().unwrap().save();
                if metadata_queue_for_scan.enabled() {
                    for entry in library_for_scan.lock().unwrap().entries().iter().cloned() {
                        metadata_queue_for_scan.enqueue(entry);
                    }
                }
                let _ = ui_handle.upgrade_in_event_loop(move |ui| {
                    ui.set_library_status(format!("scanned-{added}").into());
                    refresh_library(
                        &ui,
                        &library_for_scan,
                        &engine_for_scan,
                        &ui.get_library_query(),
                    );
                });
            });
        }
    });

    ui.on_search_library({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        let engine = Arc::clone(&engine);
        move |query| {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_library_query(query.clone());
                refresh_library(&ui, &library, &engine, query.as_str());
            }
        }
    });

    ui.on_set_library_platform({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        let engine = Arc::clone(&engine);
        move |platform| {
            if let Some(ui) = ui_handle.upgrade() {
                ui.set_library_platform(platform.clone());
                refresh_library(&ui, &library, &engine, &ui.get_library_query());
            }
        }
    });

    ui.on_toggle_library_favorite({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        let engine = Arc::clone(&engine);
        move |game_id| {
            let _ = library.lock().unwrap().toggle_favorite(game_id.as_str());
            if let Some(ui) = ui_handle.upgrade() {
                refresh_library(&ui, &library, &engine, &ui.get_library_query());
            }
        }
    });

    ui.on_launch_library_game({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(&runtime);
        let library = Arc::clone(&library);
        let engine = Arc::clone(&engine);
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
                let load_result = match platforms::profile_for(&entry.platform) {
                    Some(profile) => {
                        runtime
                            .borrow_mut()
                            .load_rom(&entry.path, profile.id, game_id.clone())
                    }
                    None => Err(format!("unsupported platform: {}", entry.platform)),
                };
                let loaded = load_result.is_ok();
                if loaded {
                    if let Some(ui) = ui_handle.upgrade() {
                        ui.set_current_game_title(entry.title.clone().into());
                        ui.set_current_game_platform(
                            platforms::display_for(&entry.platform).into(),
                        );
                    }
                    let _ = library.lock().unwrap().mark_played(&game_id);
                    refresh_library(&ui_handle.upgrade().unwrap(), &library, &engine, "");
                }
                if loaded {
                    if let Some(ui) = ui_handle.upgrade() {
                        refresh_library(&ui, &library, &engine, &ui.get_library_query());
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
        let mut frame: u64 = 0;
        move || {
            frame += 1;
            let ui = ui_handle.upgrade().unwrap();
            if ui.get_current_page() != "playing" && !ui.get_pause_open() {
                // 手柄驱动界面导航（游戏页由运行循环消费手柄事件，避免双触发）
                let actions: Vec<&'static str> = runtime.borrow_mut().input.ui_gamepad_actions();
                for action in actions {
                    ui.invoke_ui_action(action.into());
                }
            }
            if frame % 64 == 0 {
                // 每秒：时钟 / 手柄连接状态 / 相对时间基准
                ui.set_clock_text(now_hhmm().into());
                ui.set_now_unix(now_unix());
                ui.set_gamepad_connected(runtime.borrow().input.has_gamepad());
            }
            let mut save_needed = false;
            let mut applied: Vec<(String, Option<String>, Option<PathBuf>)> = Vec::new();
            for result in metadata_queue.drain() {
                match result {
                    MetadataResult::Applied {
                        game_id,
                        title,
                        platform,
                        cover_path,
                    } => {
                        // apply_metadata 不落盘；本轮结束后一次性保存
                        let changed = library.lock().unwrap().apply_metadata(
                            &game_id,
                            title.clone(),
                            platform,
                            cover_path.clone(),
                        );
                        if changed {
                            save_needed = true;
                            applied.push((game_id, title, cover_path));
                        }
                    }
                    MetadataResult::Failed {
                        game_id: _,
                        error: _,
                    } => {}
                }
            }
            if save_needed {
                let _ = library.lock().unwrap().save();
                // 单行增量更新（每个封面 ~1ms），不做全量模型重建
                for (game_id, title, cover_path) in applied {
                    apply_metadata_to_models(&ui, &game_id, &title, &cover_path);
                }
            }
            if ui.get_current_page() == "playing" && !ui.get_pause_open() {
                let image = runtime.borrow_mut().tick().ok().flatten();
                if let Some(image) = image {
                    ui.set_game_frame(image);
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
