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
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use sync::{
    ConflictChoice, LocalFolderProvider, SaveArtifact, SyncEngine, SyncProvider, SyncStatus,
    WebDavProvider,
};

slint::include_modules!();

type Engine = SyncEngine<Box<dyn SyncProvider + Send + Sync>>;

static LOAD_ERROR_SINCE: OnceLock<Mutex<Option<std::time::Instant>>> = OnceLock::new();

/// 显示启动失败横幅（3 秒后由定时器自动清除）。
fn show_load_error(ui: &AppWindow, text: &str) {
    show_load_error(&ui, &text);
    *LOAD_ERROR_SINCE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap() = Some(std::time::Instant::now());
}

/// 启动失败的可读文案：文件不存在给出明确指引，其余透出核心错误。
fn launch_error_text(error: &str) -> String {
    if error.contains("No such file or directory") {
        "ROM 文件不存在，可能已被移动、删除或所在磁盘未挂载".to_owned()
    } else {
        error.to_owned()
    }
}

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
    static GRID_FLAT: std::cell::RefCell<Vec<LibraryGame>> =
        std::cell::RefCell::new(Vec::new());
    static FULL_GRID_ROWS: std::cell::RefCell<Vec<LibraryGameRow>> =
        std::cell::RefCell::new(Vec::new());
    static PUBLISHED_RECENT: std::cell::RefCell<Vec<LibraryGame>> =
        std::cell::RefCell::new(Vec::new());
}

const GRID_WINDOW_ROWS: usize = 14;

/// 计算并应用可见行窗口（绝对定位，窗口滑动无跳变）。
/// 窗口起点：把焦点行保持在窗口中部偏上，参数边界安全（可单测）。
fn grid_window_start(total: i32, focus_row: i32) -> usize {
    if total <= GRID_WINDOW_ROWS as i32 {
        return 0;
    }
    let max_start = total - GRID_WINDOW_ROWS as i32;
    (focus_row - 2).clamp(0, max_start) as usize
}

static GRID_WINDOW_UPDATING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn apply_grid_window(ui: &AppWindow, rows: &[LibraryGameRow], focus_row: i32) {
    use std::sync::atomic::Ordering;
    // 重入保护：set 模型会同步触发 content-y changed → 本函数；
    // 无此守卫会形成 apply → 重实例化 → changed → apply 的无限递归（栈溢出）
    if GRID_WINDOW_UPDATING.swap(true, Ordering::SeqCst) {
        return;
    }
    let total = rows.len() as i32;
    let start = grid_window_start(total, focus_row);
    let end = (start + GRID_WINDOW_ROWS).min(total as usize);
    let window: Vec<LibraryGameRow> = rows.get(start..end).unwrap_or(&[]).to_vec();

    // 内容与当前窗口一致时跳过模型替换（换模型 = 全部卡片重实例化）
    let current: Vec<String> = (0..ui.get_grid_window_rows().row_count())
        .filter_map(|i| ui.get_grid_window_rows().row_data(i))
        .map(|row| row.games.iter().map(|g| g.game_id.as_str().to_owned()).collect::<Vec<_>>())
        .flatten()
        .collect();
    let next: Vec<String> = window
        .iter()
        .flat_map(|row| row.games.iter().map(|g| g.game_id.as_str().to_owned()))
        .collect();
    if current != next {
        ui.set_grid_window_start(start as i32);
        ui.set_grid_window_rows(ModelRc::new(VecModel::from(window)));
    }
    GRID_WINDOW_UPDATING.store(false, Ordering::SeqCst);
}

#[test]
fn grid_window_start_is_always_in_bounds() {
    // 0 行 / 少于窗口 / 恰好一屏 / 超长列表 + 焦点越界，全部不得 panic 且界内
    for total in [0i32, 1, 3, 14, 15, 16, 522] {
        for focus in [-5i32, 0, 1, 2, 3, 10, 50, 1000] {
            let start = grid_window_start(total, focus);
            assert!(start <= (total - GRID_WINDOW_ROWS as i32).max(0) as usize);
        }
    }
    assert_eq!(grid_window_start(0, 0), 0);
    assert_eq!(grid_window_start(3, 2), 0);
    assert_eq!(grid_window_start(15, 0), 0);
    assert_eq!(grid_window_start(15, 14), 1);
    assert_eq!(grid_window_start(522, 0), 0);
    assert_eq!(grid_window_start(522, 100), 98);
}

/// 焦点行 / 滚动位置变化 → 重算窗口（仅 14 行模型重建，UI 线程 ~1ms）。
fn grid_window_changed(ui: &AppWindow, focus_row: i32) {
    use std::sync::atomic::Ordering;
    if GRID_WINDOW_UPDATING.load(Ordering::SeqCst) {
        return;
    }
    let rows = FULL_GRID_ROWS.with(|mirror| mirror.borrow().clone());
    apply_grid_window(ui, &rows, focus_row);
}

/// 把扁平条目按每行 cols 个分块（列数随窗口宽度自适应）。
fn chunk_rows_n(items: Vec<LibraryGame>, cols: usize) -> Vec<LibraryGameRow> {
    let cols = cols.max(1);
    items
        .chunks(cols)
        .enumerate()
        .map(|(row_index, chunk)| LibraryGameRow {
            row_index: row_index as i32,
            games: ModelRc::new(VecModel::from(chunk.to_vec())),
        })
        .collect()
}

fn chunk_rows(items: Vec<LibraryGame>) -> Vec<LibraryGameRow> {
    chunk_rows_n(items, 5)
}

static REFRESH_IN_FLIGHT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static REFRESH_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 封面解码缓存：按路径复用已解码缓冲（与 UI 模型共享同一份像素，无额外内存）。
static COVER_BUFFER_CACHE: OnceLock<Mutex<std::collections::HashMap<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>>> =
    OnceLock::new();
fn cover_cache() -> &'static Mutex<std::collections::HashMap<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>> {
    COVER_BUFFER_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// 单行数据（后台线程解码产物，SharedPixelBuffer 可跨线程）。
struct GameRowData {
    game_id: String,
    title: String,
    platform: String,
    rgb: [u8; 3],
    buffer: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    favorite: bool,
    last_played_at: i32,
    save_count: i32,
}

/// 解码封面并在后台线程缩放到 320 宽，带全局缓存（同路径只解码一次）。
fn decode_cover_buffer(path: Option<&Path>) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    use image::GenericImageView;
    let path = path?;
    let key = path.to_string_lossy().into_owned();
    if let Some(buffer) = cover_cache().lock().unwrap().get(&key) {
        return Some(buffer.clone());
    }
    let img = image::open(path).ok()?;
    let img = if img.width() > 320 {
        img.resize(320, u32::MAX, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(rgba.width(), rgba.height());
    buffer.make_mut_bytes().copy_from_slice(rgba.as_raw());
    cover_cache()
        .lock()
        .unwrap()
        .insert(key, buffer.clone());
    Some(buffer)
}

fn refresh_library(
    ui: &AppWindow,
    library: &Arc<Mutex<GameLibrary>>,
    engine: &Arc<Mutex<Engine>>,
    query: &str,
) {
    use std::sync::atomic::Ordering;
    if REFRESH_IN_FLIGHT.load(Ordering::SeqCst) {
        REFRESH_PENDING.store(true, Ordering::SeqCst);
        return;
    }
    REFRESH_IN_FLIGHT.store(true, Ordering::SeqCst);

    // UI 属性只能在 UI 线程读取，取值后移交后台线程
    let platform_filter = ui.get_library_platform().to_string();
    let favorites_only = ui.get_library_favorites_only();
    let query = query.to_owned();
    let focus_row = if ui.get_current_page().as_str() == "library"
        || ui.get_current_page().as_str() == "favorites"
    {
        ui.get_grid_window_start() + 2
    } else {
        0
    };
    let ui_handle = ui.as_weak();
    let library = Arc::clone(library);
    let engine = Arc::clone(engine);
    std::thread::spawn(move || {
        let build_started = std::time::Instant::now();
        let (rows, recent_rows, cards) = {
            let library_guard = library.lock().unwrap();
            let entries =
                library_guard.filter(&query, Some(&platform_filter), favorites_only, false);
            let recent = library_guard
                .filter("", None, false, true)
                .into_iter()
                .take(6)
                .collect::<Vec<_>>();
            let all = library_guard.entries().to_vec();
            drop(library_guard);
            let save_counts = recent_save_counts(&engine, &recent);
            let to_row = |entry: &library::GameEntry, save_count: i32| {
                let digest = entry.sha256.as_bytes();
                GameRowData {
                    game_id: entry.id.clone(),
                    title: entry.title.clone(),
                    platform: platforms::display_for(&entry.platform),
                    rgb: [digest[0], digest[1], digest[2]],
                    buffer: decode_cover_buffer(entry.cover_path.as_deref()),
                    favorite: entry.favorite,
                    last_played_at: entry.last_played_at as i32,
                    save_count,
                }
            };
            // 4 路并行解码（冷缓存约 5-7 秒，命中缓存后毫秒级；全程不碰 UI 线程）
            let rows: Vec<GameRowData> = if entries.len() < 32 {
                entries.iter().map(|e| to_row(e, 0)).collect()
            } else {
                use std::thread;
                let chunk_size = entries.len().div_ceil(4);
                thread::scope(|scope| {
                    let handles: Vec<_> = entries
                        .chunks(chunk_size)
                        .map(|chunk| {
                            scope
                                .spawn(|| chunk.iter().map(|e| to_row(e, 0)).collect::<Vec<_>>())
                        })
                        .collect();
                    handles
                        .into_iter()
                        .flat_map(|handle| handle.join().unwrap())
                        .collect()
                })
            };
            let recent_rows: Vec<GameRowData> = recent
                .iter()
                .map(|e| {
                    let count = save_counts.get(&e.id).copied().unwrap_or(0);
                    to_row(e, count)
                })
                .collect();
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
            (rows, recent_rows, cards)
        };
        eprintln!(
            "[nav-timing] background build done in {:?} ({} rows)",
            build_started.elapsed(),
            rows.len()
        );
        let _ = ui_handle.upgrade_in_event_loop(move |ui| {
            let ui_started = std::time::Instant::now();
            fn to_item(row: &GameRowData) -> LibraryGame {
                LibraryGame {
                    game_id: row.game_id.clone().into(),
                    title: row.title.clone().into(),
                    platform: row.platform.clone().into(),
                    art_color: Color::from_rgb_u8(row.rgb[0], row.rgb[1], row.rgb[2]),
                    cover: row
                        .buffer
                        .clone()
                        .map(slint::Image::from_rgba8)
                        .unwrap_or_default(),
                    favorite: row.favorite,
                    last_played_at: row.last_played_at,
                    save_count: row.save_count,
                }
            }
            let items: Vec<LibraryGame> = rows.iter().map(to_item).collect();
            let recent_items: Vec<LibraryGame> = recent_rows.iter().map(to_item).collect();
            let cols = ui.get_grid_cols().max(1) as usize;
            let game_rows = chunk_rows_n(items.clone(), cols);
            GRID_FLAT.with(|mirror| *mirror.borrow_mut() = items);
            ui.set_grid_total_rows(game_rows.len() as i32);
            apply_grid_window(&ui, &game_rows, focus_row);
            FULL_GRID_ROWS.with(|mirror| *mirror.borrow_mut() = game_rows);
            ui.set_recent_games(ModelRc::new(VecModel::from(recent_items.clone())));
            PUBLISHED_RECENT.with(|mirror| *mirror.borrow_mut() = recent_items);
            ui.set_platform_cards(ModelRc::new(VecModel::from(cards)));
            eprintln!(
                "[nav-timing] ui apply cost {:?}",
                ui_started.elapsed()
            );
            use std::sync::atomic::Ordering;
            REFRESH_IN_FLIGHT.store(false, Ordering::SeqCst);
            // 进行中又有新请求（如封面批量到达）：UI 线程补跑一次
            if REFRESH_PENDING.swap(false, Ordering::SeqCst) {
                let library = Arc::clone(&library);
                let engine = Arc::clone(&engine);
                refresh_library(&ui, &library, &engine, &ui.get_library_query());
            }
        });
    });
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
    FULL_GRID_ROWS.with(|full| {
        let rows_model = ui.get_grid_window_rows();
        let mut rows_mirror = full.borrow().clone();
        let window_start = ui.get_grid_window_start();
        if let Some(index) = rows_mirror
            .iter()
            .position(|row| row.games.iter().any(|item| item.game_id.as_str() == game_id))
        {
            let mut row = rows_mirror[index].clone();
            let model = row.games.clone();
            let mut games: Vec<LibraryGame> = (0..model.row_count())
                .filter_map(|i| model.row_data(i))
                .collect();
            if let Some(game_index) = games
                .iter()
                .position(|item| item.game_id.as_str() == game_id)
            {
                let mut game = games[game_index].clone();
                if let Some(new_title) = title {
                    game.title = new_title.clone().into();
                }
                if let Some(path) = cover_path {
                    game.cover = Image::load_from_path(path).unwrap_or_default();
                }
                games[game_index] = game;
                row.games = ModelRc::new(VecModel::from(games));
                rows_mirror[index] = row.clone();
                // 行在当前窗口内 → 增量刷新该行
                let window_start_us = window_start.max(0) as usize;
                if (index as usize) >= window_start_us && (index as usize) < window_start_us + GRID_WINDOW_ROWS {
                    rows_model.set_row_data(index as usize - window_start_us, row);
                }
            }
        }
        *full.borrow_mut() = rows_mirror;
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
    // 源优先级：打包 App 的 Resources/bios → 开发仓 prototype/macos/freebios
    // （cargo run 没有 Resources 目录，此前开发模式永远不播种，NDS 无法启动）
    let mut source = None;
    if let Ok(executable) = env::current_exe() {
        let candidate = executable
            .parent()
            .and_then(|path| path.parent())
            .map(|path| path.join("Resources/bios"));
        if let Some(candidate) = candidate {
            if candidate.exists() {
                source = Some(candidate);
            }
        }
    }
    let source = source.unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("macos/freebios")
    });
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
    // 「全部」由 slint 静态芯片渲染，模型只含真实平台（此前空标签条目
    // 会渲染出空白芯片）
    let chips: Vec<PlatformChip> = platforms::PROFILES
        .iter()
        .map(|profile| PlatformChip {
            id: profile.id.into(),
            label: profile.display_name.into(),
        })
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
                let nav_started = std::time::Instant::now();
                ui.set_current_page(page.clone());
                ui.set_pause_open(false);
                refresh_library(&ui, &library, &engine, &ui.get_library_query());
                eprintln!("[nav-timing] navigate to {page} handler cost {:?}", nav_started.elapsed());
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
                    ui.set_load_error("".into());
                    ui.set_current_game_title(display_game_title(&path).into());
                    ui.set_current_game_platform(
                        platforms::display_for(&runtime.borrow().platform).into(),
                    );
                    refresh_library(&ui, &library, &engine, &ui.get_library_query());
                    ui.set_state_message("".into());
                    ui.set_sync_status("idle".into());
                    ui.set_current_page("playing".into());
                } else if let Err(error) = result {
                    let text = launch_error_text(&error.to_string());
                    show_load_error(&ui, &text);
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

    ui.on_grid_rechunk({
        let ui_handle = ui.as_weak();
        move |width| {
            if let Some(ui) = ui_handle.upgrade() {
                let cols = ((width - 64.0 + 12.0) / 224.0).floor().clamp(3.0, 12.0) as i32;
                if ui.get_grid_cols() == cols {
                    return;
                }
                ui.set_grid_cols(cols);
                let flat = GRID_FLAT.with(|mirror| mirror.borrow().clone());
                let rows = chunk_rows_n(flat.clone(), cols as usize);
                ui.set_grid_total_rows(rows.len() as i32);
                let focus_row = if flat.is_empty() {
                    0
                } else {
                    (ui.get_grid_window_start() + 2).min(flat.len() as i32 - 1)
                };
                apply_grid_window(&ui, &rows, focus_row);
                FULL_GRID_ROWS.with(|mirror| *mirror.borrow_mut() = rows);
            }
        }
    });

    ui.on_grid_focus_row({
        let ui_handle = ui.as_weak();
        move |row| {
            if let Some(ui) = ui_handle.upgrade() {
                grid_window_changed(&ui, row);
            }
        }
    });
    ui.on_grid_viewport_changed({
        let ui_handle = ui.as_weak();
        move |content_y| {
            if let Some(ui) = ui_handle.upgrade() {
                let first_row = (content_y / 312.0).floor() as i32;
                grid_window_changed(&ui, first_row);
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
                    let text = launch_error_text(&error);
                    show_load_error(&ui, &text);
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
            if std::env::var("RETROBOX_UI_AUTO_CYCLE").as_deref() == Ok("1")
                && frame % 300 == 0
            {
                let next = match ui.get_current_page().as_str() {
                    "home" => "library",
                    "library" => "favorites",
                    "favorites" => "settings",
                    _ => "home",
                };
                eprintln!("[nav-timing] auto-cycle -> {next}");
                ui.invoke_navigate(next.into());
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
