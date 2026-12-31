//! 游戏库异步刷新、虚拟网格窗口切片与单行增量更新。

use super::*;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Condvar, OnceLock,
    },
};

const EAGER_GRID_COVER_LIMIT: usize = 36;
const LAZY_COVER_MAX_QUEUE: usize = 96;
const LAZY_COVER_WORKERS: usize = 2;

static MISSING_BIOS_PLATFORMS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

static MISSING_CORE_PLATFORMS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn missing_bios_set() -> &'static Mutex<HashSet<String>> {
    MISSING_BIOS_PLATFORMS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn missing_core_set() -> &'static Mutex<HashSet<String>> {
    // 后台启动预热线程完成 inspect_cores() 后再回填，严禁阻塞 UI 线程初始化。
    MISSING_CORE_PLATFORMS.get_or_init(|| Mutex::new(HashSet::new()))
}

#[doc(hidden)]
pub fn update_bios_missing(report: &BiosReport) {
    let mut set = missing_bios_set().lock().unwrap();
    set.clear();
    for profile in platforms::PROFILES {
        if !report.is_platform_ready(profile.id) {
            set.insert(profile.id.to_owned());
        }
    }
}

#[doc(hidden)]
pub fn update_core_missing(cores: &[retrobox_platform::cores::CoreFileReport]) {
    let mut set = missing_core_set().lock().unwrap();
    *set = retrobox_platform::cores::missing_core_platforms(cores);
}

#[doc(hidden)]
pub fn is_platform_bios_missing(platform: &str) -> bool {
    missing_bios_set()
        .lock()
        .unwrap()
        .contains(&platform.to_ascii_lowercase())
}

#[doc(hidden)]
pub fn is_platform_core_missing(platform: &str) -> bool {
    missing_core_set()
        .lock()
        .unwrap()
        .contains(&platform.to_ascii_lowercase())
}

/// 后台核心探测完成后，增量同步 UI 芯片/卡片/可见游戏行上的缺失徽章，避免全量重建模型。
pub(crate) fn sync_core_missing_into_ui(ui: &AppWindow) {
    let chips = ui.get_platform_chips();
    for i in 0..chips.row_count() {
        if let Some(mut chip) = chips.row_data(i) {
            let missing = is_platform_core_missing(&chip.id);
            if chip.core_missing != missing {
                chip.core_missing = missing;
                chips.set_row_data(i, chip);
            }
        }
    }
    let cards = ui.get_platform_cards();
    for i in 0..cards.row_count() {
        if let Some(mut card) = cards.row_data(i) {
            let missing = is_platform_core_missing(&card.id);
            if card.core_missing != missing {
                card.core_missing = missing;
                cards.set_row_data(i, card);
            }
        }
    }
    let missing_by_display = |display: &str| {
        platforms::PROFILES
            .iter()
            .find(|p| p.display_name == display || p.id.eq_ignore_ascii_case(display))
            .is_some_and(|p| is_platform_core_missing(p.id))
    };
    for model in [ui.get_library_games(), ui.get_recent_games()] {
        for i in 0..model.row_count() {
            if let Some(mut game) = model.row_data(i) {
                let missing = missing_by_display(&game.platform);
                if game.core_missing != missing {
                    game.core_missing = missing;
                    model.set_row_data(i, game);
                }
            }
        }
    }
    let visible = ui.get_grid_window_rows();
    for r in 0..visible.row_count() {
        if let Some(row) = visible.row_data(r) {
            for c in 0..row.games.row_count() {
                if let Some(mut game) = row.games.row_data(c) {
                    let missing = missing_by_display(&game.platform);
                    if game.core_missing != missing {
                        game.core_missing = missing;
                        row.games.set_row_data(c, game);
                    }
                }
            }
        }
    }
}

/// 按 UI 展示名（`display_name`）英文字母顺序返回平台档案列表。
pub(crate) fn ordered_profiles_alphabetical() -> Vec<&'static platforms::PlatformProfile> {
    let mut list: Vec<&'static platforms::PlatformProfile> = platforms::PROFILES.iter().collect();
    list.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(b.id))
    });
    list
}

thread_local! {
    static GRID_WINDOW_UPDATING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // 索引与扁平模型同时发布，后台封面回投无需逐项读取整个 Slint 模型。
    #[doc(hidden)]
    pub static GRID_INDEX: RefCell<HashMap<String, usize>> = RefCell::default();
    static GRID_COVER_PATHS: RefCell<HashMap<String, PathBuf>> = RefCell::default();
}

#[derive(Default)]
struct LazyCoverQueue {
    tasks: Vec<(String, PathBuf)>,
    queued: HashSet<String>,
    ui: Option<slint::Weak<AppWindow>>,
}

struct LazyCoverPool {
    state: Mutex<LazyCoverQueue>,
    cv: Condvar,
}

static LAZY_COVER_POOL: OnceLock<LazyCoverPool> = OnceLock::new();

fn lazy_cover_pool() -> &'static LazyCoverPool {
    LAZY_COVER_POOL.get_or_init(|| {
        let pool = LazyCoverPool {
            state: Mutex::new(LazyCoverQueue::default()),
            cv: Condvar::new(),
        };
        for idx in 0..LAZY_COVER_WORKERS {
            let _ = std::thread::Builder::new()
                .name(format!("retrobox-cover-lazy-{idx}"))
                .spawn(|| loop {
                    let pool = lazy_cover_pool();
                    let next = {
                        let mut q = pool.state.lock().unwrap();
                        while q.tasks.is_empty() {
                            q = pool.cv.wait(q).unwrap();
                        }
                        let (id, path) = q.tasks.pop().unwrap();
                        q.queued.remove(&id);
                        (id, path, q.ui.clone())
                    };
                    let (id, path, Some(weak)) = next else {
                        continue;
                    };
                    if let Some(pixels) = decode_cover_buffer(Some(&path)) {
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            apply_cover_update(&ui, &id, Some(pixels), None);
                        });
                    }
                });
        }
        pool
    })
}

fn enqueue_visible_covers(ui: &AppWindow, batch: Vec<(String, PathBuf)>) {
    if batch.is_empty() {
        return;
    }
    let pool = lazy_cover_pool();
    let mut q = pool.state.lock().unwrap();
    q.ui = Some(ui.as_weak());
    if q.tasks.len() > LAZY_COVER_MAX_QUEUE {
        let drop_n = q.tasks.len() - LAZY_COVER_MAX_QUEUE / 2;
        let dropped: Vec<String> = q.tasks.drain(..drop_n).map(|(id, _)| id).collect();
        for old_id in dropped {
            q.queued.remove(&old_id);
        }
    }
    for (id, path) in batch {
        if q.queued.insert(id.clone()) {
            q.tasks.push((id, path));
        }
    }
    pool.cv.notify_all();
}

fn schedule_visible_cover_decodes(ui: &AppWindow, start: usize, end: usize, cols: usize) {
    let model = ui.get_library_games();
    let mut pending = Vec::new();
    GRID_COVER_PATHS.with_borrow(|paths| {
        if paths.is_empty() {
            return;
        }
        for i in (start * cols)..(end * cols).min(model.row_count()) {
            let Some(game) = model.row_data(i) else {
                continue;
            };
            if game.cover.size().width == 0 {
                let id = game.game_id.to_string();
                if let Some(path) = paths.get(&id) {
                    pending.push((id, path.clone()));
                }
            }
        }
    });
    enqueue_visible_covers(ui, pending);
}

pub(crate) static REFRESH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
pub(crate) static REFRESH_PENDING: AtomicBool = AtomicBool::new(false);

/// 仅为视口构造行（扁平模型同时服务键盘、手柄和卡片）。
pub(crate) fn apply_grid_window(ui: &AppWindow, focus_row: i32, force: bool) {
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
    schedule_visible_cover_decodes(ui, start, end, cols);
}

#[doc(hidden)]
pub fn bind_grid(ui: &AppWindow) {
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

/// 焦点行 / 滚动位置变化 → 重算窗口（仅 14 行模型重建，UI 线程 ~1ms）。
#[doc(hidden)]
pub fn rebuild_grid(ui: &AppWindow) {
    let cols = ui.get_grid_cols().max(1) as usize;
    let total = ui.get_library_games().row_count().div_ceil(cols);
    ui.set_grid_total_rows(total as i32);
    apply_grid_window(
        ui,
        (-ui.get_grid_content_y() / ui.get_grid_step()).floor() as i32,
        true,
    );
}

fn to_library_item(row: &GameRowData) -> LibraryGame {
    LibraryGame {
        game_id: row.game_id.clone().into(),
        lan_supported: row.lan_supported,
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
        bios_missing: row.bios_missing,
        core_missing: row.core_missing,
    }
}

fn format_slot_detail(updated_at: u64, size_bytes: u64, core_id: &str) -> String {
    let time = chrono::DateTime::from_timestamp_micros(retrobox_domain::save::save_micros(
        updated_at,
    ) as i64)
    .map(|dt| {
        dt.with_timezone(&chrono::Local)
            .format("%m-%d %H:%M")
            .to_string()
    })
    .unwrap_or_default();
    let size = if size_bytes >= 1024 * 1024 {
        format!("{:.1} MB", size_bytes as f64 / (1024.0 * 1024.0))
    } else if size_bytes >= 1024 {
        format!("{} KB", size_bytes / 1024)
    } else {
        format!("{size_bytes} B")
    };
    if core_id.is_empty() {
        format!("{time} · {size}")
    } else {
        format!("{time} · {size} · {core_id}")
    }
}

pub(crate) fn inspect_slots_into_ui(
    ui: &AppWindow,
    engine: &Arc<Mutex<Engine>>,
    game_id: String,
) {
    let weak = ui.as_weak();
    let engine = Arc::clone(engine);
    static LAST_REQUEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let request = LAST_REQUEST.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    crate::background::submit(crate::background::Task::InspectSlots, move || {
        let details = {
            let guard = engine.lock().unwrap();
            retrobox_save::inspect_game_slots(&*guard, &game_id)
        };
        let slots: Vec<SaveSlotInfo> = retrobox_save::MANUAL_SLOTS.into_iter()
            .map(|idx| {
                let d = details.iter().find(|s| s.slot == idx);
                match d {
                    Some(info) if info.exists => SaveSlotInfo {
                        slot: idx as i32,
                        label: format!("Slot {:02}", idx + 1).into(),
                        exists: true,
                        detail: format_slot_detail(info.updated_at, info.size_bytes, &info.core_id)
                            .into(),
                        core_id: info.core_id.clone().into(),
                    },
                    _ => SaveSlotInfo {
                        slot: idx as i32,
                        label: format!("Slot {:02}", idx + 1).into(),
                        exists: false,
                        detail: "".into(),
                        core_id: "".into(),
                    },
                }
            })
            .collect();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if request == LAST_REQUEST.load(Ordering::Relaxed) {
                ui.set_save_slots(ModelRc::new(VecModel::from(slots)));
            }
        });
    });
}

pub(crate) fn refresh_library(
    ui: &AppWindow,
    library: &Arc<Mutex<GameLibrary>>,
    engine: &Arc<Mutex<Engine>>,
    query: &str,
) {
    enqueue_library_refresh(ui, library, engine, query, false);
}

/// 轻量筛选/排序刷新：仅重算 `library_games` 视图与网格切片，跳过推荐联机封面解码与近期存档查询。
pub(crate) fn refresh_library_filter(
    ui: &AppWindow,
    library: &Arc<Mutex<GameLibrary>>,
    engine: &Arc<Mutex<Engine>>,
    query: &str,
) {
    enqueue_library_refresh(ui, library, engine, query, true);
}

struct LibraryRefreshTask {
    ui: slint::Weak<AppWindow>,
    library: Arc<Mutex<GameLibrary>>,
    engine: Arc<Mutex<Engine>>,
    query: String,
    platform_filter: String,
    favorites_only: bool,
    sort_mode: i32,
    missing_bios: HashSet<String>,
    filter_only: bool,
}

static LAST_SAVE_COUNTS: OnceLock<Mutex<HashMap<String, (i32, bool)>>> = OnceLock::new();

fn last_save_counts() -> &'static Mutex<HashMap<String, (i32, bool)>> {
    LAST_SAVE_COUNTS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct LibraryRefreshState {
    pending: Option<LibraryRefreshTask>,
    in_flight: bool,
}

struct LibraryRefreshWorker {
    state: Mutex<LibraryRefreshState>,
    cv: Condvar,
}

static LIBRARY_REFRESH_WORKER: OnceLock<LibraryRefreshWorker> = OnceLock::new();

fn library_refresh_worker() -> &'static LibraryRefreshWorker {
    LIBRARY_REFRESH_WORKER.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("retrobox-library-refresh".to_owned())
            .spawn(|| loop {
                let task = {
                    let w = library_refresh_worker();
                    let mut guard = w.state.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if guard.in_flight {
                            if let Some(t) = guard.pending.take() {
                                break t;
                            }
                        }
                        guard = w.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                    }
                };
                execute_library_refresh_task(task);
            });
        LibraryRefreshWorker {
            state: Mutex::new(LibraryRefreshState {
                pending: None,
                in_flight: false,
            }),
            cv: Condvar::new(),
        }
    })
}

fn finish_library_refresh_cycle(check_pending: bool) {
    let worker = library_refresh_worker();
    let mut guard = worker.state.lock().unwrap_or_else(|e| e.into_inner());
    if check_pending && guard.pending.is_some() {
        REFRESH_PENDING.store(false, Ordering::SeqCst);
        REFRESH_IN_FLIGHT.store(true, Ordering::SeqCst);
        guard.in_flight = true;
        worker.cv.notify_one();
    } else {
        guard.in_flight = false;
        REFRESH_PENDING.store(false, Ordering::SeqCst);
        REFRESH_IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

fn enqueue_library_refresh(
    ui: &AppWindow,
    library: &Arc<Mutex<GameLibrary>>,
    engine: &Arc<Mutex<Engine>>,
    query: &str,
    filter_only: bool,
) {
    ui.set_library_loading(true);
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
    let sort_mode = ui.get_sort_mode();
    let missing_bios = missing_bios_set()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let task = LibraryRefreshTask {
        ui: ui.as_weak(),
        library: Arc::clone(library),
        engine: Arc::clone(engine),
        query,
        platform_filter,
        favorites_only,
        sort_mode,
        missing_bios,
        filter_only,
    };

    let worker = library_refresh_worker();
    let mut guard = worker.state.lock().unwrap_or_else(|e| e.into_inner());
    let merged_filter_only = guard
        .pending
        .as_ref()
        .map_or(task.filter_only, |prev| prev.filter_only && task.filter_only);
    guard.pending = Some(LibraryRefreshTask {
        filter_only: merged_filter_only,
        ..task
    });
    if guard.in_flight {
        REFRESH_PENDING.store(true, Ordering::SeqCst);
        return;
    }
    guard.in_flight = true;
    REFRESH_IN_FLIGHT.store(true, Ordering::SeqCst);
    worker.cv.notify_one();
}

fn execute_library_refresh_task(task: LibraryRefreshTask) {
    let LibraryRefreshTask {
        ui: ui_handle,
        library,
        engine,
        query,
        platform_filter,
        favorites_only,
        sort_mode,
        missing_bios,
        filter_only,
    } = task;
    struct RefreshGuard {
        ui: slint::Weak<AppWindow>,
        completed: bool,
    }
    impl Drop for RefreshGuard {
        fn drop(&mut self) {
            if !self.completed {
                finish_library_refresh_cycle(false);
                let _ = self.ui.upgrade_in_event_loop(|ui| ui.set_library_loading(false));
            }
        }
    }
    let guard = RefreshGuard {
        ui: ui_handle.clone(),
        completed: false,
    };
    let build_started = std::time::Instant::now();
    let work_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let library_guard = library.lock().unwrap_or_else(|e| e.into_inner());
        let mut entries =
            library_guard.filter(&query, Some(&platform_filter), favorites_only, sort_mode == 1);
        if sort_mode == 2 {
            entries.sort_by(|a, b| {
                a.platform
                    .cmp(&b.platform)
                    .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            });
        }
        let (recent, counts, recommended_rows) = if filter_only {
            drop(library_guard);
            (Vec::new(), HashMap::new(), Vec::new())
        } else {
            let recent =
                library_guard.home_recent_entries(retrobox_domain::recent::HOME_RECENT_LIMIT);
            // 平台计数直接借用 entries，不再 clone 整表（键用 owned 便于 drop）。
            let counts: HashMap<String, i32> = {
                let mut m = HashMap::new();
                for e in library_guard.entries() {
                    *m.entry(e.platform.clone()).or_insert(0) += 1;
                }
                m
            };
            // 推荐的可联机游戏（后台按近期游玩 / 收藏排序并解算封面，零阻塞 UI 线程）
            let mut rec_entries: Vec<retrobox_library::catalog::GameEntry> = library_guard
                .entries()
                .iter()
                .filter(|e| {
                    retrobox_domain::netplay::lan_game_profile(&e.path)
                        .is_some_and(|profile| profile.platform == e.platform)
                })
                .cloned()
                .collect();
            drop(library_guard);
            rec_entries.sort_by(|a, b| {
                b.last_played_at
                    .cmp(&a.last_played_at)
                    .then_with(|| b.favorite.cmp(&a.favorite))
                    .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            });
            rec_entries.truncate(36);
            let recommended_rows: Vec<(
                String,
                String,
                String,
                String,
                [u8; 3],
                Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
            )> = rec_entries
                .into_iter()
                .map(|entry| {
                    let digest = entry.sha256.as_bytes();
                    let rgb = if digest.len() >= 3 {
                        [digest[0], digest[1], digest[2]]
                    } else {
                        [0x3a, 0x4b, 0x62]
                    };
                    let plat_disp = platforms::display_for(&entry.platform).to_owned();
                    let core_label = retrobox_domain::netplay::lan_game_profile(&entry.path)
                        .map(|p| p.library_name.to_owned())
                        .unwrap_or_default();
                    let buf = decode_cover_buffer(entry.cover_path.as_deref());
                    (entry.id, entry.title, plat_disp, core_label, rgb, buf)
                })
                .collect();
            (recent, counts, recommended_rows)
        };
        let save_counts = if filter_only {
            last_save_counts().lock().unwrap_or_else(|e| e.into_inner()).clone()
        } else {
            let sc = recent_save_counts(&engine, &recent);
            *last_save_counts().lock().unwrap_or_else(|e| e.into_inner()) = sc.clone();
            sc
        };
        let cover_paths: HashMap<String, PathBuf> = entries
            .iter()
            .filter_map(|e| e.cover_path.clone().map(|p| (e.id.clone(), p)))
            .collect();
        let to_row = |entry: &library::GameEntry, eager_decode: bool| {
            let (save_count, has_auto) = save_counts.get(&entry.id).copied().unwrap_or_default();
            let digest = entry.sha256.as_bytes();
            let rgb = if digest.len() >= 3 {
                [digest[0], digest[1], digest[2]]
            } else {
                [0x3a, 0x4b, 0x62]
            };
            let buffer = if eager_decode {
                decode_cover_buffer(entry.cover_path.as_deref())
            } else {
                peek_cached_cover_buffer(entry.cover_path.as_deref())
            };
            GameRowData {
                game_id: entry.id.clone(),
                lan_supported: retrobox_domain::netplay::lan_game_profile(&entry.path)
                    .is_some_and(|profile| profile.platform == entry.platform),
                title: entry.title.clone(),
                platform: platforms::display_for(&entry.platform),
                rgb,
                buffer,
                backdrop: None,
                favorite: entry.favorite,
                last_played_at: entry.last_played_at as i32,
                save_count,
                has_auto,
                bios_missing: missing_bios.contains(&entry.platform),
                core_missing: is_platform_core_missing(&entry.platform),
            }
        };
        // 首屏前 36 条热解码，其余条仅命中内存 LRU 缓存并在视口滚动时懒加载解码。
        let indexed_entries: Vec<(usize, &library::GameEntry)> =
            entries.iter().enumerate().collect();
        let rows: Vec<GameRowData> = if indexed_entries.len() < 32 {
            indexed_entries
                .iter()
                .map(|(i, e)| to_row(e, *i < EAGER_GRID_COVER_LIMIT))
                .collect()
        } else {
            let chunk_size = indexed_entries.len().div_ceil(4);
            std::thread::scope(|scope| {
                let handles: Vec<_> = indexed_entries
                    .chunks(chunk_size)
                    .map(|chunk| {
                        scope.spawn(|| {
                            chunk
                                .iter()
                                .map(|(i, e)| to_row(e, *i < EAGER_GRID_COVER_LIMIT))
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .flat_map(|handle| handle.join().unwrap())
                    .collect()
            })
        };
        let (recent_rows, cards, chips, fallback) = if filter_only {
            (Vec::new(), Vec::new(), Vec::new(), None)
        } else {
            let recent_rows: Vec<GameRowData> = recent
                .iter()
                .map(|e| {
                    let mut row = to_row(e, true);
                    row.backdrop = row
                        .buffer
                        .as_ref()
                        .map(|b| backdrop_cached(e.cover_path.as_deref(), b));
                    row
                })
                .collect();
            let ordered_profiles = ordered_profiles_alphabetical();
            let cards: Vec<PlatformCard> = ordered_profiles
                .iter()
                .filter_map(|profile| {
                    let count = counts.get(profile.id).copied().unwrap_or(0);
                    (count > 0).then(|| PlatformCard {
                        id: profile.id.into(),
                        label: profile.display_name.into(),
                        count: count.into(),
                        bios_missing: missing_bios.contains(profile.id),
                        core_missing: is_platform_core_missing(profile.id),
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
            let chips: Vec<PlatformChip> = {
                let active: Vec<PlatformChip> = ordered_profiles
                    .iter()
                    .filter(|profile| counts.get(profile.id).copied().unwrap_or(0) > 0)
                    .map(|profile| PlatformChip {
                        id: profile.id.into(),
                        label: profile.display_name.into(),
                        bios_missing: missing_bios.contains(profile.id),
                        core_missing: is_platform_core_missing(profile.id),
                    })
                    .collect();
                if active.is_empty() {
                    ordered_profiles
                        .iter()
                        .map(|profile| PlatformChip {
                            id: profile.id.into(),
                            label: profile.display_name.into(),
                            bios_missing: missing_bios.contains(profile.id),
                            core_missing: is_platform_core_missing(profile.id),
                        })
                        .collect()
                } else {
                    active
                }
            };
            (recent_rows, cards, chips, fallback)
        };
        (
            rows,
            recent_rows,
            cards,
            chips,
            fallback,
            cover_paths,
            recommended_rows,
        )
    }));
    let Ok((rows, recent_rows, cards, chips, fallback, cover_paths, recommended_rows)) = work_res
    else {
        eprintln!("[library-presenter] refresh_library worker panicked; cleared in-flight flag");
        return;
    };
    eprintln!(
        "[nav-timing] background build done in {:?} ({} rows, filter_only={})",
        build_started.elapsed(),
        rows.len(),
        filter_only
    );
    let indices = rows
        .iter()
        .enumerate()
        .map(|(i, row)| (row.game_id.clone(), i))
        .collect();
    let _ = ui_handle.upgrade_in_event_loop(move |ui| {
        let mut guard = guard;
        if REFRESH_PENDING.swap(false, Ordering::SeqCst) {
            let worker = library_refresh_worker();
            let has_pending = worker.state.lock().unwrap_or_else(|e| e.into_inner()).pending.is_some();
            if has_pending {
                guard.completed = true;
                finish_library_refresh_cycle(true);
                return;
            }
        }
        let ui_started = std::time::Instant::now();
        let items: Vec<LibraryGame> = rows.iter().map(to_library_item).collect();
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
        GRID_COVER_PATHS.replace(cover_paths);
        ui.set_library_games(ModelRc::new(VecModel::from(items)));
        rebuild_grid(&ui);
        if !filter_only {
            let recent_items: Vec<LibraryGame> = recent_rows.iter().map(to_library_item).collect();
            let rec_items: Vec<NetplayRecommendGame> = recommended_rows
                .into_iter()
                .map(|(game_id, title, plat_disp, core_label, rgb, buf)| NetplayRecommendGame {
                    game_id: game_id.into(),
                    library_index: -1,
                    title: title.into(),
                    platform: plat_disp.clone().into(),
                    badge: plat_disp.into(),
                    core_label: core_label.into(),
                    art_color: Color::from_rgb_u8(rgb[0], rgb[1], rgb[2]),
                    cover: buf.map(slint::Image::from_rgba8).unwrap_or_default(),
                })
                .collect();
            ui.set_netplay_recommended(ModelRc::new(VecModel::from(rec_items)));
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
            let active_plat = ui.get_library_platform();
            let chip_pos = chips
                .iter()
                .position(|c| c.id == active_plat)
                .map_or(0, |i| i as i32 + 1);
            ui.set_platform_chips(ModelRc::new(VecModel::from(chips)));
            ui.set_chip_index(chip_pos);
            if let Some(pixels) = fallback {
                ui.set_fallback_background(slint::Image::from_rgba8(pixels));
            }
        }
        ui.set_library_loading(false);
        if (restoring || index as usize != old_index)
            && ui.get_ui_zone() == 2
            && matches!(ui.get_current_page().as_str(), "library" | "favorites")
        {
            ui.invoke_follow_grid();
        }
        eprintln!("[nav-timing] ui apply cost {:?}", ui_started.elapsed());
        guard.completed = true;
        finish_library_refresh_cycle(true);
    });
}

#[doc(hidden)]
pub fn update_game(ui: &AppWindow, id: &str, update: impl Fn(&mut LibraryGame)) {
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

pub(crate) fn update_grid_cover_path(id: &str, path: PathBuf) {
    GRID_COVER_PATHS.with_borrow_mut(|paths| {
        paths.insert(id.to_owned(), path);
    });
}

pub(crate) fn apply_cover_update(
    ui: &AppWindow,
    id: &str,
    pixels: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    bg: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
) {
    let cover_img = pixels.map(slint::Image::from_rgba8);
    let bg_img = bg.map(slint::Image::from_rgba8);
    update_game(ui, id, |item| {
        if let Some(img) = &cover_img {
            item.cover = img.clone();
        }
        if let Some(b) = &bg_img {
            item.backdrop = b.clone();
        }
    });
    if let Some(b) = bg_img {
        if ui.get_fallback_background().size().width == 0 {
            ui.set_fallback_background(b);
        }
    }
}

#[cfg(test)]
mod scale_tests;

#[cfg(test)]
mod order_tests {
    use super::ordered_profiles_alphabetical;

    #[test]
    fn ordered_profiles_are_strictly_alphabetical_by_display_name() {
        let list = ordered_profiles_alphabetical();
        assert_eq!(list.len(), retrobox_domain::platform::PROFILES.len());
        for pair in list.windows(2) {
            let a = pair[0].display_name.to_ascii_lowercase();
            let b = pair[1].display_name.to_ascii_lowercase();
            assert!(a <= b, "expected {a} <= {b}");
        }
    }
}
