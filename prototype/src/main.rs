mod android_credentials;
mod bios;
mod credentials;
#[cfg(test)]
mod emulator;
mod graphics;
mod library;
mod libretro;
mod metadata;
mod pairing;
mod platforms;
mod runtime;
mod sim_thread;
mod sync;
mod ui_io;
mod view_model;
mod vulkan_context;
mod vulkan_frame;
mod vulkan_frontend;
mod vulkan_platform;

use bios::BiosReport;

use credentials::{default_store, CredentialStore, NativeCredentialStore};
use library::GameLibrary;
use libretro::{set_system_directory, LibretroCore};
use metadata::{MetadataQueue, MetadataResult};
use platforms::{PlatformProfile, PROFILES, SUPPORTED_EXTENSIONS};
use runtime::Runtime;
// view_model 的 UI 状态 helpers 经 glob 回到根作用域（graphics/ui_io 的
// use super::* 解析保持不变）
use view_model::*;
use retrobox_app::app_context::load_platform_core;
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};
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

// Slint 生成的类型（AppWindow/全局）已迁至 retrobox-ui（阶段 D 拆分）
use retrobox_ui::*;

type Engine = SyncEngine<Box<dyn SyncProvider + Send + Sync>>;

/// ROM 文件选择对话框（应用交互关切；rfd 不进入运行时 crate，阶段 D/ARC-003）。
fn choose_rom() -> Option<std::path::PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Supported ROM", SUPPORTED_EXTENSIONS)
        .pick_file()
}

// show_load_error/launch_error_text/status_name/display_game_title/
// recent_save_counts/GRID_WINDOW_ROWS/grid_window_start/now_hhmm/now_unix
// 已迁至 view_model.rs（阶段 D 拆分），经 `use view_model::*;` 保持根作用域可见。

thread_local! {
    static GRID_WINDOW_UPDATING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // 索引与扁平模型同时发布，后台封面回投无需逐项读取整个 Slint 模型。
    static GRID_INDEX: RefCell<std::collections::HashMap<String, usize>> = RefCell::default();
}

// 仅为视口构造行。扁平模型同时服务键盘、手柄和卡片。
fn apply_grid_window(ui: &AppWindow, focus_row: i32, force: bool) {
    let total = ui.get_grid_total_rows();
    let start = grid_window_start(total, focus_row);
    if (!force && ui.get_grid_window_start() == start as i32) || GRID_WINDOW_UPDATING.replace(true)
    {
        return;
    }
    let cols = ui.get_grid_cols().max(1) as usize;
    let model = ui.get_library_games();
    let end = (start + GRID_WINDOW_ROWS).min(total as usize);
    let rows = (start..end)
        .map(|row| {
            let games = (row * cols..((row + 1) * cols).min(model.row_count()))
                .filter_map(|i| model.row_data(i))
                .collect::<Vec<_>>();
            LibraryGameRow {
                row_index: row as i32,
                games: ModelRc::new(VecModel::from(games)),
            }
        })
        .collect::<Vec<_>>();
    ui.set_grid_window_start(start as i32);
    ui.set_grid_window_rows(ModelRc::new(VecModel::from(rows)));
    GRID_WINDOW_UPDATING.set(false);
}

fn bind_grid(ui: &AppWindow) {
    ui.on_grid_rechunk({
        let ui_handle = ui.as_weak();
        move |width| {
            if let Some(ui) = ui_handle.upgrade() {
                let cols = (width / 256.0).round().clamp(3.0, 12.0) as i32;
                if ui.get_grid_cols() == cols {
                    return;
                }
                ui.set_grid_cols(cols);
                rebuild_grid(&ui);
                if ui.get_ui_zone() == 2
                    && matches!(ui.get_current_page().as_str(), "library" | "favorites")
                {
                    ui.invoke_follow_grid();
                }
            }
        }
    });

    ui.on_grid_focus_row({
        let weak = ui.as_weak();
        move |row| {
            if let Some(ui) = weak.upgrade() {
                apply_grid_window(&ui, row, false);
            }
        }
    });
    ui.on_grid_viewport_changed({
        let weak = ui.as_weak();
        move |y| {
            if let Some(ui) = weak.upgrade() {
                apply_grid_window(&ui, (y / ui.get_grid_step()).floor() as i32, false);
            }
        }
    });
}

fn rebuild_grid(ui: &AppWindow) {
    let cols = ui.get_grid_cols().max(1) as usize;
    let total = ui.get_library_games().row_count().div_ceil(cols);
    ui.set_grid_total_rows(total as i32);
    apply_grid_window(
        ui,
        (-ui.get_grid_content_y() / ui.get_grid_step()).floor() as i32,
        true,
    );
}

/// 焦点行 / 滚动位置变化 → 重算窗口（仅 14 行模型重建，UI 线程 ~1ms）。

static REFRESH_IN_FLIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static REFRESH_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 封面解码缓存：按路径复用已解码缓冲（与 UI 模型共享同一份像素，无额外内存）。
static COVER_BUFFER_CACHE: OnceLock<
    Mutex<std::collections::HashMap<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>>,
> = OnceLock::new();
fn cover_cache(
) -> &'static Mutex<std::collections::HashMap<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>>
{
    COVER_BUFFER_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// 单行数据（后台线程解码产物，SharedPixelBuffer 可跨线程）。
struct GameRowData {
    game_id: String,
    title: String,
    platform: String,
    rgb: [u8; 3],
    buffer: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    backdrop: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    favorite: bool,
    last_played_at: i32,
    save_count: i32,
    has_auto: bool,
}

// 只为首页轮播生成低分辨率背景，缩小后再柔化，避免在事件循环处理像素。
fn backdrop(
    cover: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
) -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
    let image =
        image::RgbaImage::from_raw(cover.width(), cover.height(), cover.as_bytes().to_vec())
            .unwrap();
    // 裁掉海报四周的印刷白边，背景统一为宽屏比例。
    let width = (image.width() * 92 / 100).max(1);
    let height = (image.height() * 92 / 100).max(1);
    let inner = image::imageops::crop_imm(
        &image,
        (image.width() - width) / 2,
        (image.height() - height) / 2,
        width,
        height,
    );
    let scaled = image::imageops::thumbnail(&inner.to_image(), 320, 192);
    let blurred = image::imageops::blur(&scaled, 1.7);
    slint::SharedPixelBuffer::clone_from_slice(blurred.as_raw(), 320, 192)
}

/// backdrop 模糊缓冲缓存：按 (封面路径, 修改时间戳) 缓存并限制上限（最多 64 条）。
/// 每次 refresh 都给 recent 6 条重算 320×192 高斯模糊曾占 ~265ms 固定成本。
const BACKDROP_CACHE_LIMIT: usize = 64;
static BACKDROP_CACHE: std::sync::OnceLock<
    std::sync::Mutex<
        std::collections::HashMap<(String, u64), slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    >,
> = std::sync::OnceLock::new();
fn backdrop_cache(
) -> &'static std::sync::Mutex<
    std::collections::HashMap<(String, u64), slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
> {
    BACKDROP_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn cover_mtime_secs(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// 带缓存的 backdrop：key 为 (cover path, mtime)（None 时直接生成）。
fn backdrop_cached(
    path: Option<&Path>,
    cover: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
) -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
    if let Some(path) = path {
        let key = (path.to_string_lossy().into_owned(), cover_mtime_secs(path));
        if let Some(hit) = backdrop_cache().lock().unwrap().get(&key) {
            return hit.clone();
        }
        let result = backdrop(cover);
        let mut cache = backdrop_cache().lock().unwrap();
        if cache.len() >= BACKDROP_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key, result.clone());
        return result;
    }
    backdrop(cover)
}

/// 解码封面并在后台线程缩放到 320 宽，带全局缓存（同路径只解码一次）。
fn decode_cover_buffer(path: Option<&Path>) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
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
    let mut buffer =
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(rgba.width(), rgba.height());
    buffer.make_mut_bytes().copy_from_slice(rgba.as_raw());
    cover_cache().lock().unwrap().insert(key, buffer.clone());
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
    ui.set_library_loading(true);

    // UI 属性只能在 UI 线程读取，取值后移交后台线程
    let favorites_only = ui.get_library_favorites_only();
    let platform_filter = if favorites_only {
        "all".to_string()
    } else {
        ui.get_library_platform().to_string()
    };
    let query = if favorites_only {
        String::new()
    } else {
        query.to_owned()
    };
    let recent_sort = ui.get_recent_sort();
    let ui_handle = ui.as_weak();
    let library = Arc::clone(library);
    let engine = Arc::clone(engine);
    std::thread::spawn(move || {
        let build_started = std::time::Instant::now();
        let (rows, recent_rows, cards, fallback) = {
            let library_guard = library.lock().unwrap();
            let entries =
                library_guard.filter(&query, Some(&platform_filter), favorites_only, recent_sort);
            let recent = library_guard
                .filter("", None, false, true)
                .into_iter()
                .take(6)
                .collect::<Vec<_>>();
            // 平台计数直接借用 entries，不再 clone 整表（键用 owned 便于 drop）。
            let counts: std::collections::HashMap<String, i32> = {
                let mut m = std::collections::HashMap::new();
                for e in library_guard.entries() {
                    *m.entry(e.platform.clone()).or_insert(0) += 1;
                }
                m
            };
            drop(library_guard);
            let save_counts = recent_save_counts(&engine, &recent);
            let to_row = |entry: &library::GameEntry| {
                let (save_count, has_auto) =
                    save_counts.get(&entry.id).copied().unwrap_or_default();
                let digest = entry.sha256.as_bytes();
                let rgb = if digest.len() >= 3 {
                    [digest[0], digest[1], digest[2]]
                } else {
                    [0x3a, 0x4b, 0x62]
                };
                GameRowData {
                    game_id: entry.id.clone(),
                    title: entry.title.clone(),
                    platform: platforms::display_for(&entry.platform),
                    rgb,
                    buffer: decode_cover_buffer(entry.cover_path.as_deref()),
                    backdrop: None,
                    favorite: entry.favorite,
                    last_played_at: entry.last_played_at as i32,
                    save_count,
                    has_auto,
                }
            };
            // 4 路并行解码（冷缓存约 5-7 秒，命中缓存后毫秒级；全程不碰 UI 线程）
            let rows: Vec<GameRowData> = if entries.len() < 32 {
                entries.iter().map(|e| to_row(e)).collect()
            } else {
                use std::thread;
                let chunk_size = entries.len().div_ceil(4);
                thread::scope(|scope| {
                    let handles: Vec<_> = entries
                        .chunks(chunk_size)
                        .map(|chunk| {
                            scope.spawn(|| chunk.iter().map(|e| to_row(e)).collect::<Vec<_>>())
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
                    let mut row = to_row(e);
                    row.backdrop = row
                        .buffer
                        .as_ref()
                        .map(|b| backdrop_cached(e.cover_path.as_deref(), b));
                    row
                })
                .collect();
            let cards: Vec<PlatformCard> = platforms::PROFILES
                .iter()
                .filter_map(|profile| {
                    let count = counts.get(profile.id).copied().unwrap_or(0);
                    (count > 0).then(|| PlatformCard {
                        id: profile.id.into(),
                        label: profile.display_name.into(),
                        count: count.into(),
                    })
                })
                .collect();
            let fallback = recent_rows
                .iter()
                .find_map(|r| r.backdrop.clone())
                .or_else(|| {
                    entries.iter().zip(rows.iter()).find_map(|(e, r)| {
                        r.buffer
                            .as_ref()
                            .map(|b| backdrop_cached(e.cover_path.as_deref(), b))
                    })
                });
            (rows, recent_rows, cards, fallback)
        };
        eprintln!(
            "[nav-timing] background build done in {:?} ({} rows)",
            build_started.elapsed(),
            rows.len()
        );
        let indices = rows
            .iter()
            .enumerate()
            .map(|(i, row)| (row.game_id.clone(), i))
            .collect();
        let _ = ui_handle.upgrade_in_event_loop(move |ui| {
            if REFRESH_PENDING.swap(false, Ordering::SeqCst) {
                REFRESH_IN_FLIGHT.store(false, Ordering::SeqCst);
                refresh_library(&ui, &library, &engine, &ui.get_library_query());
                return;
            }
            let ui_started = std::time::Instant::now();
            fn to_item(row: &GameRowData) -> LibraryGame {
                LibraryGame {
                    game_id: row.game_id.clone().into(),
                    title: row.title.clone().into(),
                    platform: row.platform.clone().into(),
                    art_color: Color::from_rgb_u8(row.rgb[0], row.rgb[1], row.rgb[2]),
                    backdrop: row
                        .backdrop
                        .clone()
                        .map(slint::Image::from_rgba8)
                        .unwrap_or_default(),
                    cover: row
                        .buffer
                        .clone()
                        .map(slint::Image::from_rgba8)
                        .unwrap_or_default(),
                    favorite: row.favorite,
                    last_played_at: row.last_played_at,
                    save_count: row.save_count,
                    has_auto: row.has_auto,
                }
            }
            let items: Vec<LibraryGame> = rows.iter().map(to_item).collect();
            let recent_items: Vec<LibraryGame> = recent_rows.iter().map(to_item).collect();
            let old_index = ui.get_grid_index().max(0) as usize;
            let restoring = !ui.get_anchor_id().is_empty();
            let old_id = ui
                .get_library_games()
                .row_data(old_index)
                .map(|g| g.game_id)
                .unwrap_or_else(|| ui.get_anchor_id());
            let index = items
                .iter()
                .position(|g| g.game_id == old_id)
                .unwrap_or_else(|| old_index.min(items.len().saturating_sub(1)))
                as i32;
            ui.set_anchor_id("".into());
            ui.set_grid_index(index);
            if matches!(ui.get_current_page().as_str(), "library" | "favorites")
                && ui.get_ui_zone() == 2
            {
                ui.set_ui_index(index);
            }
            GRID_INDEX.replace(indices);
            ui.set_library_games(ModelRc::new(VecModel::from(items)));
            rebuild_grid(&ui);
            let hero = ui
                .get_recent_games()
                .row_data(ui.get_hero_index().max(0) as usize);
            let hero_index = hero
                .and_then(|game| recent_items.iter().position(|g| g.game_id == game.game_id))
                .unwrap_or(0) as i32;
            ui.set_hero_index(hero_index);
            if ui.get_current_page() == "home" && ui.get_ui_zone() == 1 {
                ui.set_ui_index(hero_index);
            }
            ui.set_recent_games(ModelRc::new(VecModel::from(recent_items)));
            ui.set_platform_cards(ModelRc::new(VecModel::from(cards)));
            if let Some(pixels) = fallback {
                ui.set_fallback_background(slint::Image::from_rgba8(pixels));
            }
            ui.set_library_loading(false);
            if (restoring || index as usize != old_index)
                && ui.get_ui_zone() == 2
                && matches!(ui.get_current_page().as_str(), "library" | "favorites")
            {
                ui.invoke_follow_grid();
            }
            eprintln!("[nav-timing] ui apply cost {:?}", ui_started.elapsed());
            use std::sync::atomic::Ordering;
            REFRESH_IN_FLIGHT.store(false, Ordering::SeqCst);
        });
    });
}

fn update_game(ui: &AppWindow, id: &str, update: impl Fn(&mut LibraryGame)) {
    for (grid, model) in [
        (true, ui.get_library_games()),
        (false, ui.get_recent_games()),
    ] {
        let index = if grid {
            GRID_INDEX.with_borrow(|map| map.get(id).copied())
        } else {
            model.iter().position(|item| item.game_id == id)
        };
        let Some(index) = index else {
            continue;
        };
        let Some(mut item) = model.row_data(index) else {
            continue;
        };
        if item.game_id != id {
            continue;
        }
        update(&mut item);
        model.set_row_data(index, item.clone());
        if grid {
            let cols = ui.get_grid_cols().max(1) as usize;
            let row = index / cols;
            if let Some(offset) = row.checked_sub(ui.get_grid_window_start() as usize) {
                if let Some(visible) = ui.get_grid_window_rows().row_data(offset) {
                    visible.games.set_row_data(index % cols, item);
                }
            }
        }
    }
    let mut detail = ui.get_detail();
    if ui.get_detail_open() && detail.game_id == id {
        update(&mut detail);
        ui.set_detail(detail);
    }
}

/// 进程累计 CPU 时间（秒）——性能监控浮层用 getrusage(RUSAGE_SELF)。
fn process_cpu_seconds() -> f64 {
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            usage.ru_utime.tv_sec as f64
                + usage.ru_utime.tv_usec as f64 / 1e6
                + usage.ru_stime.tv_sec as f64
                + usage.ru_stime.tv_usec as f64 / 1e6
        } else {
            0.0
        }
    }
}

fn apply_bios_report(ui: &AppWindow, report: &BiosReport) {
    ui.set_bios_status(report.summary().into());
    ui.set_bios_path(report.directory.to_string_lossy().into_owned().into());
    let (ok, total) = report.required_counts();
    ui.set_bios_complete(report.is_complete());
    ui.set_bios_bootable(report.is_platform_ready("nds"));
    ui.set_bios_ok_count(ok as i32);
    ui.set_bios_total(total as i32);
    let files: Vec<BiosFileInfo> = report
        .files
        .iter()
        .map(|file| {
            let (detail, ok) = match &file.status {
                bios::BiosFileStatus::Valid { sha256, bytes } => {
                    if sha256.is_empty() {
                        (format!("{bytes} items · folder"), true)
                    } else {
                        (
                            format!(
                                "{} bytes · sha256 {}",
                                bytes,
                                &sha256[..16.min(sha256.len())]
                            ),
                            true,
                        )
                    }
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
                platform: file.display_name.into(),
                required: file.required,
            }
        })
        .collect();
    ui.set_bios_files(ModelRc::new(VecModel::from(files)));
}

// default_data_dir/load_platform_core/seed_bundled_bios 已迁至
// retrobox-app::app_context（组合根，阶段 D 拆分）。

// 自动存档槽位号已下沉领域层（retrobox-domain::save）
use retrobox_domain::save::AUTO_SLOT;

fn main() -> Result<(), slint::PlatformError> {
    #[cfg(unix)]
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(runtime::core_process::FLAG)) {
        if let Err(error) = runtime::core_process::worker() {
            eprintln!("core worker: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let ui = AppWindow::new()?;
    // 阶段 1：启动时探测 Vulkan loader / instance / 物理设备并写诊断日志。
    // 没有 Vulkan 时返回 "Vulkan unavailable"，应用仍正常启动（软件回退）。
    let _vulkan_status = vulkan_frontend::startup_probe();
        // 服务装配（数据目录/BIOS/凭据/引擎/库/元数据队列/运行时）已收编至
    // retrobox-app::AppContext::assemble（组合根，阶段 D 拆分）。
    let retrobox_app::AppContext {
        root,
        bios_dir,
        bios_config,
        bios_report,
        store,
        engine,
        library,
        metadata_queue,
        runtime,
    } = retrobox_app::AppContext::assemble();
    ui.set_webdav(env::var_os("RETROBOX_WEBDAV_URL").is_some());
    let provider: Box<dyn SyncProvider + Send + Sync> =
        Box::new(LocalFolderProvider::new(&root).expect("cannot initialize local save provider"));
    let engine = Arc::new(Mutex::new(Engine::new(provider)));
    let library = Arc::new(Mutex::new(
        GameLibrary::open(root.join("library.tsv")).expect("cannot open game library"),
    ));
    // 凭据经 CredentialStore 端口注入元数据服务（实现留 prototype，后续迁 retrobox-platform）
    let metadata_queue = MetadataQueue::from_env(root.join("cover-cache"), &default_store());
    if metadata_queue.enabled() {
        for entry in library.lock().unwrap().entries().iter().cloned() {
            metadata_queue.enqueue(entry);
        }
    }
    let runtime = Rc::new(RefCell::new(Runtime::new(load_platform_core)));
    // 启动环境引导：按平台档案遍历 RETROBOX_<PLATFORM>_ROM，加载失败不阻断启动
    let mut boot_rom_path: Option<String> = None;
    let mut isolated_boot = None;
    for profile in PROFILES {
        let Ok(rom_path) = env::var(profile.rom_env_var) else {
            continue;
        };
        if profile.needs_bios && !bios_report.is_platform_ready(profile.id) {
            ui.set_library_status(
                format!("{} BIOS/固件缺失，请先到设置页配置", profile.display_name).into(),
            );
            continue;
        }
        if (cfg!(unix) && matches!(profile.id, "nds" | "dreamcast")) || profile.id == "psp" {
            isolated_boot = Some(PathBuf::from(rom_path));
            break;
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
                // 阶段 4：env 引导启动后进入后台模拟线程。
                runtime.borrow_mut().start_sim();
                break;
            }
            Err(error) => {
                ui.set_library_status(format!("Load failed: {error}").into());
            }
        }
    }
    // 大型引导镜像的哈希和目录写入必须离开 UI 线程。这里先保存任务参数，
    // 等 UiIo 建立后异步更新库，避免启动时同步扫描整个 ISO 导致界面卡死或崩溃。
    let boot_catalog_update = runtime
        .borrow()
        .active_game_id
        .clone()
        .zip(boot_rom_path.clone());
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

    let io = ui_io::UiIo::new(&ui, runtime.clone());
    let display = graphics::bind(&ui, &io, runtime.clone(), root.join("display-v1.json"));
    // 性能监控开关持久化：<root>/performance-monitor.txt（"1"/"0"），默认关闭。
    let perf_config = root.join("performance-monitor.txt");
    ui.set_perf_enabled(
        std::fs::read_to_string(&perf_config)
            .map(|v| v.trim() == "1")
            .unwrap_or(false),
    );
    let session = ui_io::Session {
        io: io.clone(),
        library: library.clone(),
        engine: engine.clone(),
    };
    if let Some((id, path)) = boot_catalog_update {
        let library = library.clone();
        io.run(
            move || {
                let mut catalog = library.lock().unwrap();
                let _ = catalog.scan_and_upsert(&path);
                let _ = catalog.mark_played(&id);
            },
            |_, _, _| {},
        );
    }
    if let Some(path) = isolated_boot {
        session.launch(&ui, &runtime.borrow(), ui_io::LaunchSource::File(path), -1);
    }
    ui.on_navigate({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        let engine = Arc::clone(&engine);
        move |page| {
            if let Some(ui) = ui_handle.upgrade() {
                if page == "settings" && ui.get_current_page() != "settings" {
                    ui.set_before_settings(ui.get_current_page());
                }
                let favorites = page == "favorites";
                let refresh = matches!(page.as_str(), "favorites" | "library")
                    && favorites != ui.get_library_favorites_only();
                if refresh {
                    ui.set_library_favorites_only(favorites);
                    let previous = ui.get_grid_index();
                    let y = ui.get_grid_content_y();
                    let id = ui
                        .get_library_games()
                        .row_data(previous.max(0) as usize)
                        .map(|g| g.game_id)
                        .unwrap_or_else(|| ui.get_anchor_id());
                    ui.set_grid_index(ui.get_other_grid_index());
                    ui.set_grid_content_y(ui.get_other_grid_y());
                    ui.set_anchor_id(ui.get_other_anchor_id());
                    ui.set_other_anchor_id(id);
                    ui.set_other_grid_index(previous);
                    ui.set_other_grid_y(y);
                    GRID_INDEX.with_borrow_mut(|map| map.clear());
                    ui.set_library_games(ModelRc::default());
                    rebuild_grid(&ui);
                }
                let nav_started = std::time::Instant::now();
                ui.set_current_page(page.clone());
                ui.set_pause_open(false);
                if refresh {
                    refresh_library(&ui, &library, &engine, &ui.get_library_query());
                }
                eprintln!(
                    "[nav-timing] navigate to {page} handler cost {:?}",
                    nav_started.elapsed()
                );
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

    ui.on_toggle_perf({
        let ui_handle = ui.as_weak();
        let path = perf_config.clone();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let on = !ui.get_perf_enabled();
                ui.set_perf_enabled(on);
                // 一行开关文件（轻量，点击时直写）；读取在启动时一次。
                let _ = std::fs::write(&path, if on { "1" } else { "0" });
                if !on {
                    ui.set_perf_text("".into());
                }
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
            runtime.borrow_mut().set_keyboard_key(key.as_str(), pressed);
        }
    });

    ui.on_start_game({
        let runtime = runtime.clone();
        let weak = ui.as_weak();
        let session = session.clone();
        move |id, slot| {
            if let Some(ui) = weak.upgrade() {
                session.launch(&ui, &runtime.borrow(), ui_io::LaunchSource::Library(id.to_string()), slot);
            }
        }
    });
    ui.on_choose_rom({
        let runtime = runtime.clone();
        let weak = ui.as_weak();
        let session = session.clone();
        move || {
            if let (Some(ui), Some(path)) = (weak.upgrade(), choose_rom()) {
                session.launch(&ui, &runtime.borrow(), ui_io::LaunchSource::File(path), -1);
            }
        }
    });

    ui.on_choose_bios({
        let io = io.clone();
        move || {
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            let config = bios_config.clone();
            io.run(
                move || {
                    // 自动搜索匹配：在所选文件夹（含子目录）里按名字+大小找
                    // bios7.bin / bios9.bin / firmware.bin，取匹配最多的目录，
                    // 并把该目录写回 bios-directory.txt。
                    let report = BiosReport::search(&path);
                    std::fs::write(&config, report.directory.to_string_lossy().as_bytes()).ok()?;
                    Some(report)
                },
                |ui, _, result| match result {
                    Some(report) if set_system_directory(&report.directory).is_ok() => {
                        apply_bios_report(ui, &report)
                    }
                    _ => show_load_error(ui, "BIOS 目录配置失败 / BIOS configuration failed"),
                },
            );
        }
    });

    ui.on_scan_library({
        let weak = ui.as_weak();
        let session = session.clone();
        let metadata = metadata_queue.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_scan_active() {
                return;
            }
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            ui.set_scan_active(true);
            ui.set_scan_done(0);
            ui.set_scan_total(0);
            ui.set_library_status(
                if ui.get_is_english() {
                    "Scanning…"
                } else {
                    "正在扫描…"
                }
                .into(),
            );
            let (weak, session, metadata) = (weak.clone(), session.clone(), metadata.clone());
            std::thread::spawn(move || {
                let result = (|| -> std::io::Result<_> {
                    let files = GameLibrary::try_collect_rom_paths(&path)?;
                    let total = files.len();
                    let (mut added, mut skipped) = (0, 0);
                    for (index, file) in files.iter().enumerate() {
                        if let Some(entry) = GameLibrary::build_entry(file) {
                            if session.library.lock().unwrap().upsert_entry(entry) {
                                added += 1;
                            }
                        } else {
                            skipped += 1;
                        }
                        let done = index + 1;
                        if done % 20 == 0 || done == total {
                            let _ = weak.upgrade_in_event_loop(move |ui| {
                                ui.set_scan_done(done as i32);
                                ui.set_scan_total(total as i32);
                            });
                        }
                    }
                    session.library.lock().unwrap().save()?;
                    if metadata.enabled() {
                        let entries = session.library.lock().unwrap().entries().to_vec();
                        for entry in entries {
                            metadata.enqueue(entry);
                        }
                    }
                    Ok((added, skipped))
                })();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_scan_active(false);
                    let message = match result {
                        Ok((added, skipped)) => {
                            refresh_library(
                                &ui,
                                &session.library,
                                &session.engine,
                                &ui.get_library_query(),
                            );
                            if ui.get_is_english() {
                                format!("Added {added} games · Skipped {skipped}")
                            } else {
                                format!("扫描完成 · 新增 {added} 款 · 跳过 {skipped} 款")
                            }
                        }
                        Err(err) => {
                            let text = if ui.get_is_english() {
                                format!("Scan failed · Retry: {err}")
                            } else {
                                format!("扫描失败，请重试 · {err}")
                            };
                            show_load_error(&ui, &text);
                            text
                        }
                    };
                    ui.set_library_status(message.clone().into());
                    ui.set_toast(message.into());
                });
            });
        }
    });

    ui.on_search_library({
        let weak = ui.as_weak();
        let session = session.clone();
        let debounce = slint::Timer::default();
        move |query| {
            if let Some(ui) = weak.upgrade() {
                ui.set_library_loading(true);
                ui.set_library_query(query);
                ui.invoke_reset_grid();
                let (weak, session) = (weak.clone(), session.clone());
                debounce.start(
                    slint::TimerMode::SingleShot,
                    Duration::from_millis(160),
                    move || {
                        if let Some(ui) = weak.upgrade() {
                            refresh_library(
                                &ui,
                                &session.library,
                                &session.engine,
                                &ui.get_library_query(),
                            );
                        }
                    },
                );
            }
        }
    });

    bind_grid(&ui);
    ui.on_sort_library({
        let weak = ui.as_weak();
        let session = session.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_recent_sort(!ui.get_recent_sort());
                ui.invoke_reset_grid();
                refresh_library(
                    &ui,
                    &session.library,
                    &session.engine,
                    &ui.get_library_query(),
                );
            }
        }
    });

    ui.on_set_library_platform({
        let ui_handle = ui.as_weak();
        let library = Arc::clone(&library);
        let engine = Arc::clone(&engine);
        move |platform| {
            if let Some(ui) = ui_handle.upgrade() {
                ui.invoke_reset_grid();
                ui.set_chip_index(
                    ui.get_platform_chips()
                        .iter()
                        .position(|chip| chip.id == platform)
                        .map_or(0, |i| i as i32 + 1),
                );
                ui.set_library_platform(platform.clone());
                refresh_library(&ui, &library, &engine, &ui.get_library_query());
            }
        }
    });

    ui.on_toggle_library_favorite({
        let session = session.clone();
        move |id| {
            let (catalog, session) = (session.library.clone(), session.clone());
            let id = id.to_string();
            session.io.clone().run(
                {
                    let id = id.clone();
                    move || catalog.lock().unwrap().toggle_favorite(&id)
                },
                move |ui, _, result| match result {
                    Ok(favorite) => {
                        update_game(ui, &id, |game| game.favorite = favorite);
                        ui.set_toast(
                            match (ui.get_is_english(), favorite) {
                                (true, true) => "Added to favorites",
                                (true, false) => "Removed from favorites",
                                (false, true) => "已加入收藏",
                                (false, false) => "已取消收藏",
                            }
                            .into(),
                        );
                        if ui.get_library_favorites_only()
                            || REFRESH_IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst)
                        {
                            refresh_library(
                                ui,
                                &session.library,
                                &session.engine,
                                &ui.get_library_query(),
                            );
                        }
                    }
                    Err(_) => show_load_error(ui, "收藏保存失败 / Favorite write failed"),
                },
            );
        }
    });

    ui.on_toggle_pause({
        let runtime = runtime.clone();
        let ui_handle = ui.as_weak();
        move || {
            if let Some(ui) = ui_handle.upgrade() {
                let opening = !ui.get_pause_open();
                if opening {
                    let rt = runtime.borrow();
                    rt.audio.flush();
                    eprintln!(
                        "Paused {:?}, non-silent CPAL output frames: {}",
                        rt.active_game_id,
                        rt.audio.audible_frames()
                    );
                    drop(rt);
                    // 阶段 4：暂停 → 停后台模拟线程（UI 线程不再驱动 retro_run）。
                    runtime.borrow_mut().stop_sim();
                } else {
                    // 恢复 → 重新起后台模拟线程。
                    runtime.borrow_mut().start_sim();
                }
                // core-lost：核心异常失效触发的自动暂停要保留提示文案，
                // 不能被暂停回调清掉（v0.5.75 实测：暂停后看不到提示）。
                if ui.get_state_message() != "core-lost" {
                    ui.set_state_message("".into());
                }
                ui.set_pause_open(opening);
            }
        }
    });

    ui.on_save_state({
        let (weak, runtime, session) = (ui.as_weak(), runtime.clone(), session.clone());
        move || {
            if let Some(ui) = weak.upgrade() {
                session.save(&ui, &runtime.borrow(), false);
            }
        }
    });
    ui.on_load_state({
        let (weak, runtime, session) = (ui.as_weak(), runtime.clone(), session.clone());
        move |auto| {
            if let Some(ui) = weak.upgrade() {
                session.load(&ui, &runtime.borrow(), auto);
            }
        }
    });
    ui.on_restart_game({
        let io = io.clone();
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                if ui.get_busy() { return; }
                if let Some(remote) = runtime.borrow().remote.clone() {
                    ui.set_busy(true);
                    io.run(move || remote.restore(None), |ui, rt, result| {
                        ui.set_busy(false);
                        if result.is_ok() {
                            rt.borrow().audio.flush();
                            rt.borrow_mut().input.clear_desktop();
                            ui.set_pause_open(false);
                            ui.set_state_message("".into());
                        } else {
                            ui.set_state_message("incompatible".into());
                        }
                    });
                    return;
                }
                if let Err(error) = runtime.borrow_mut().restart() {
                    ui.set_state_message(error.into());
                    return;
                }
                ui.set_pause_open(false);
                ui.set_state_message("".into());
            }
        }
    });
    ui.on_exit_game({
        let (weak, runtime, session) = (ui.as_weak(), runtime.clone(), session.clone());
        move |skip_save| {
            if let Some(ui) = weak.upgrade() {
                let supported = runtime.borrow().supports_save_state();
                if skip_save || !supported {
                    // 显式放弃存档，或核心不支持即时存档（ruffle / FreeJ2ME）：
                    // 直接退出，不显示 exit-error、不阻塞在暂停页。
                    session.leave(&ui, &runtime, false);
                } else {
                    session.save(&ui, &runtime.borrow(), true);
                }
            }
        }
    });

    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(16), {
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(&runtime);
        let library = Arc::clone(&library);
        let metadata_queue = metadata_queue.clone();
        let session = session.clone();
        let mut frame: u64 = 0;
        let mut notice = (SharedString::default(), SharedString::default());
        let mut shown = std::time::Instant::now();
        // 性能监控采样状态：每 ~0.5s 刷新一次左上角浮层文字。
        let mut perf_at = std::time::Instant::now();
        let mut perf_frames: Option<u64> = None;
        let mut perf_cpu = process_cpu_seconds();
        let mut perf_delivered = 0u64;
        let mut perf_shown = String::new();
        let metadata_active = Arc::new(std::sync::atomic::AtomicBool::new(false));
        move || {
            // 重入保护：另一个 UI 回调可能仍持有 Runtime 的 RefCell 借用
            // （如 Dolphin 等大核心加载/序列化在完成回调里持有 borrow_mut
            // 期间，16ms tick 被重入）。跳过本轮，下一轮再试，避免
            // "RefCell already borrowed" panic（2026-12-23 实测）。
            if runtime.try_borrow().is_err() {
                return;
            }
            frame += 1;
            let ui = ui_handle.upgrade().unwrap();
            let current = (ui.get_load_error(), ui.get_toast());
            if current != notice {
                notice = current;
                shown = std::time::Instant::now();
            }
            if shown.elapsed() > Duration::from_secs(4)
                && (!notice.0.is_empty() || !notice.1.is_empty())
            {
                ui.set_load_error("".into());
                ui.set_toast("".into());
            }
            if ui.get_current_page() != "playing" || ui.get_pause_open() {
                // 手柄驱动界面导航（游戏页由运行循环消费手柄事件，避免双触发）
                let actions: Vec<&'static str> = runtime.borrow_mut().input.ui_gamepad_actions();
                for action in actions {
                    ui.invoke_ui_action(action.into());
                }
            }
            if std::env::var("RETROBOX_UI_AUTO_CYCLE").as_deref() == Ok("1") && frame % 300 == 0 {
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
            use std::sync::atomic::Ordering;
            if frame % 12 == 0
                && !metadata_active.load(Ordering::SeqCst)
                && !REFRESH_IN_FLIGHT.load(Ordering::SeqCst)
            {
                let results = metadata_queue.drain_batch(12);
                if !results.is_empty() {
                    let (library, active) = (library.clone(), metadata_active.clone());
                    active.store(true, Ordering::SeqCst);
                    io.run(
                        move || {
                            let mut changes = Vec::new();
                            for result in results {
                                if let MetadataResult::Applied {
                                    game_id,
                                    title,
                                    platform,
                                    cover_path,
                                } = result
                                {
                                    if library.lock().unwrap().apply_metadata(
                                        &game_id,
                                        title.clone(),
                                        platform.clone(),
                                        cover_path.clone(),
                                    ) {
                                        let pixels = decode_cover_buffer(cover_path.as_deref());
                                        let background = pixels.as_ref().map(backdrop);
                                        changes
                                            .push((game_id, title, platform, pixels, background));
                                    }
                                }
                            }
                            let saved =
                                changes.is_empty() || library.lock().unwrap().save().is_ok();
                            (changes, saved)
                        },
                        move |ui, _, (changes, saved)| {
                            active.store(false, Ordering::SeqCst);
                            if !saved {
                                show_load_error(ui, "封面索引保存失败 / Index write failed");
                            }
                            if !changes.is_empty() && REFRESH_IN_FLIGHT.load(Ordering::SeqCst) {
                                REFRESH_PENDING.store(true, Ordering::SeqCst);
                            }
                            for (id, title, platform, pixels, background) in changes {
                                let background = background.map(slint::Image::from_rgba8);
                                if ui.get_fallback_background().size().width == 0 {
                                    if let Some(image) = &background {
                                        ui.set_fallback_background(image.clone());
                                    }
                                }
                                let image = pixels.map(slint::Image::from_rgba8);
                                update_game(ui, &id, |item| {
                                    if let Some(title) = &title {
                                        item.title = title.clone().into();
                                    }
                                    if let Some(platform) = &platform {
                                        item.platform = platforms::display_for(platform).into();
                                    }
                                    if let Some(image) = &image {
                                        item.cover = image.clone();
                                    }
                                    if let Some(background) = &background {
                                        item.backdrop = background.clone();
                                    }
                                });
                            }
                        },
                    );
                }
            }
            if ui.get_current_page() == "playing" && !ui.get_pause_open() && !ui.get_busy() {
                runtime.borrow_mut().ensure_sim();
                let image = if runtime.borrow().remote.is_some() {
                    session.remote_frame(&mut runtime.borrow_mut());
                    None
                } else {
                    runtime.borrow_mut().tick_raw().ok().flatten()
                };
                let pause = runtime.borrow_mut().input.take_pause_request();
                if pause {
                    ui.invoke_toggle_pause();
                }
                if image.is_some() && runtime.borrow().sim.is_none() {
                    perf_delivered += 1;
                }
                if let Some(image) = image {
                    runtime.borrow_mut().pending_picture = Some(image);
                }
            }
            // 远程核心（NDS/DC worker）帧经回调写入 pending_picture；在 display
            // 取走前计数（本地 sim 用 sim.produced_frames，不看这里）。
            if runtime.borrow().remote.is_some() && runtime.borrow().pending_picture.is_some() {
                perf_delivered += 1;
            }
            display.borrow_mut().update(&ui, &mut runtime.borrow_mut());
            // 核心异常失效（C++ 异常被 run_guard 捕获，如 3DS Vulkan device lost）：
            // 自动暂停并提示，而不是整个 App 闪退（2026-12-23 DOA 实测 SIGABRT）。
            if runtime.borrow().core_lost()
                && ui.get_current_page() == "playing"
                && !ui.get_pause_open()
                && !ui.get_busy()
            {
                ui.set_state_message("core-lost".into());
                ui.invoke_toggle_pause();
            }
            // ── 性能监控浮层（设置 › 常规与语言 › 性能监控） ──
            if ui.get_perf_enabled()
                && ui.get_current_page() == "playing"
                && !ui.get_pause_open()
                && !ui.get_busy()
            {
                let now = std::time::Instant::now();
                let elapsed = now.duration_since(perf_at).as_secs_f64();
                if elapsed >= 0.5 {
                    let (frames, core_fps) = {
                        let rt = runtime.borrow();
                        let frames = match &rt.sim {
                            Some(sim) => sim.tick_count(),
                            None => perf_delivered,
                        };
                        (frames, rt.core_fps())
                    };
                    let cpu_now = process_cpu_seconds();
                    if let Some(prev) = perf_frames {
                        let fps = frames.saturating_sub(prev) as f64 / elapsed;
                        let cpu = ((cpu_now - perf_cpu) / elapsed * 100.0).max(0.0);
                        let mut text = if fps > 0.0 {
                            format!("{fps:.1} FPS · {:.1} ms", 1000.0 / fps)
                        } else {
                            "0 FPS · -- ms".to_owned()
                        };
                        if let Some(nominal) = core_fps {
                            text.push_str(&format!(" · {:.0}%", fps / nominal * 100.0));
                        }
                        text.push_str(&format!(" · CPU {cpu:.0}%"));
                        if text != perf_shown {
                            perf_shown = text.clone();
                            ui.set_perf_text(text.into());
                        }
                    }
                    perf_frames = Some(frames);
                    perf_at = now;
                    perf_cpu = cpu_now;
                }
            } else {
                // 不在游戏中/暂停：重置采样基线，避免把暂停时间算进 FPS 窗口。
                perf_at = std::time::Instant::now();
                perf_frames = None;
                perf_cpu = process_cpu_seconds();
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
                ui.set_local_address(invite.address.to_string().into());
                ui.set_pairing_code(invite.code.to_string().into());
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
                    ui.set_local_address("".into());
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

#[cfg(test)]
mod ui_tests;

