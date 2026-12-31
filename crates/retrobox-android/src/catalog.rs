//! One serial worker for provider reads, filesystem changes and startup recovery.
use super::{session::Host, BiosRow, GameRow, PlatformStat, StartupWindow};
use crate::home_index::HomeUpdate;
use crate::library::{self, AndroidBiosRow, Game, MobilePrefs};
use jni::{
    objects::{GlobalRef, JByteArray, JObject, JObjectArray, JString, JValue},
    JNIEnv,
};
use retrobox_domain::credentials::CredentialStore;
use retrobox_library::{
    catalog::GameEntry,
    metadata::{MetadataQueue, MetadataResult},
};
use slint::{ComponentHandle, Model, VecModel, Weak};
#[cfg(unix)]
use std::os::unix::io::FromRawFd;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs::File,
    io::{self, Cursor, Read},
    sync::{
        atomic::Ordering,
        mpsc, Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

pub enum Command {
    Scan,
    Preferences(MobilePrefs),
    Rename(usize, String, String, String),
    Inspect(String, String),
    Cloud(Option<(String, String, String)>),
    CloudAction(String),
    RemovePairedDevice(String),
    Prelaunch {
        index: usize,
        platform: String,
        hash: String,
        ext: String,
        slot: i32,
        title: String,
    },
    Favorite(usize, String, String, bool),
    Cover(usize, String, String),
    Import,
    ImportFolder,
    ImportBios(bool),
    RefreshBiosLocale(bool),
    RefreshCovers,
    Remove(usize, String, String),
    Erase(String, String),
    CleanLibrary,
    RemoveAllCovers,
    RemoveAllGames,
}

type Job = (Arc<Host>, Weak<StartupWindow>, Command);
static QUEUE: OnceLock<mpsc::SyncSender<Job>> = OnceLock::new();
static COVER_QUEUE: OnceLock<mpsc::SyncSender<(Arc<Host>, Weak<StartupWindow>, bool, bool)>> =
    OnceLock::new();

struct NoopCredentialStore;
impl CredentialStore for NoopCredentialStore {
    fn get(&self, _key: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn set(&self, _key: &str, _value: &str) -> Result<(), String> {
        Ok(())
    }
    fn delete(&self, _key: &str) -> Result<(), String> {
        Ok(())
    }
}

pub(super) fn slot_flags(root: &std::path::Path, platform: &str, hash: &str) -> Vec<bool> {
    let dir = root.join("saves").join(platform).join(hash);
    (0..10)
        .map(|i| {
            let p = dir.join(format!("slot-{i}"));
            p.is_file() || p.with_extension("prev").is_file()
        })
        .collect()
}

fn seed_freebios_once(host: &Host) {
    if host.root.join("bios7.bin").is_file() && host.root.join("bios9.bin").is_file() {
        return;
    }
    let Ok(mut env) = host.vm.attach_current_thread() else {
        return;
    };
    if let Ok(arg) = env.new_string(host.root.to_string_lossy().as_ref()) {
        let _ = env.call_method(
            host.activity.as_obj(),
            "copyFreebiosAssets",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&arg)],
        );
    }
    let _ = env.exception_clear();
}

pub fn submit(host: &Arc<Host>, w: &StartupWindow, cmd: Command) {
    let preferences = matches!(cmd, Command::Preferences(_));
    if !preferences && (w.get_busy() || w.get_running()) {
        return;
    }
    let tx = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Job>(2);
        thread::Builder::new()
            .name("retro-library".into())
            .spawn(move || {
                for (host, ui, cmd) in rx {
                    if let Command::Preferences(prefs) = cmd {
                        if library::save_prefs(&host.root, prefs).is_err() {
                            let _ = ui.upgrade_in_event_loop(|w| {
                                w.set_status("设置保存失败".into());
                            });
                        }
                        continue;
                    }
                    if host.destroyed.load(Ordering::Acquire) {
                        continue;
                    }
                    let inspect = match &cmd {
                        Command::Inspect(p, h) | Command::Cloud(Some((p, h, _))) => {
                            Some((p.clone(), h.clone()))
                        }
                        Command::Prelaunch { platform, hash, .. } => {
                            Some((platform.clone(), hash.clone()))
                        }
                        _ => None,
                    };
                    let mut backfill = None;
                    let mut result = match cmd {
                        Command::Preferences(_) => unreachable!(),
                        Command::Rename(i, platform, hash, title) => {
                            match super::cloud::prompt(&host, &ui, "rename", &title, &title, &[]) {
                                Ok(fields) => {
                                    library::rename(&host.root, &platform, &hash, &fields[0])
                                        .map(|t| Change::Renamed(i, t))
                                }
                                Err(_) => Ok(Change::Report(String::new())),
                            }
                        }
                        Command::Inspect(_, _) => Ok(Change::Report(String::new())),
                        Command::Scan => {
                            seed_freebios_once(&host);
                            library::cleanup_stale_sessions(&host.root);
                            super::cloud::refresh_presence_key(&host);
                            super::cloud::schedule_paired_probe(&host, &ui);
                            let prefs = library::load_prefs(&host.root);
                            host.set_landscape(prefs.landscape);
                            host.is_english.store(prefs.is_english, Ordering::Release);
                            retrobox_emulator::libretro::set_core_language_english(prefs.is_english);
                            let (bios_ok_req, bios_total_req, bios_summary) =
                                library::android_bios_summary_i18n(&host.root, prefs.is_english);
                            let bios_rows = library::inspect_android_bios_i18n(&host.root, prefs.is_english);
                            library::scan(&host.root)
                                .map(|entries| {
                                    let needs_backfill = entries.iter().any(|g| {
                                        library::cover(&host.root, &g.platform, &g.hash).is_none()
                                    });
                                    if needs_backfill {
                                        backfill = Some((prefs.cover_auto, false));
                                    }
                                    let mut eager_keys: HashSet<(String, String)> = HashSet::new();
                                    let mut sorted_by_recent: Vec<&crate::library::Game> =
                                        entries.iter().filter(|g| g.played > 0).collect();
                                    sorted_by_recent.sort_by(|a, b| b.played.cmp(&a.played));
                                    for g in sorted_by_recent
                                        .into_iter()
                                        .take(retrobox_domain::recent::HOME_RECENT_LIMIT)
                                    {
                                        eager_keys.insert((g.platform.clone(), g.hash.clone()));
                                    }
                                    let mut by_title: Vec<&crate::library::Game> =
                                        entries.iter().collect();
                                    by_title.sort_by(|a, b| {
                                        a.title
                                            .to_lowercase()
                                            .cmp(&b.title.to_lowercase())
                                            .then_with(|| a.hash.cmp(&b.hash))
                                    });
                                    for g in by_title.into_iter().take(24) {
                                        eager_keys.insert((g.platform.clone(), g.hash.clone()));
                                    }
                                    Change::Initial {
                                        prefs,
                                        bios_summary,
                                        bios_ok_req,
                                        bios_total_req,
                                        bios_rows,
                                        entries: entries
                                            .into_iter()
                                            .map(|g| {
                                                let eager = eager_keys.contains(&(
                                                    g.platform.clone(),
                                                    g.hash.clone(),
                                                ));
                                                let cover = if eager {
                                                    library::cover(
                                                        &host.root,
                                                        &g.platform,
                                                        &g.hash,
                                                    )
                                                    .map(cover_pixels)
                                                } else {
                                                    None
                                                };
                                                (g, cover)
                                            })
                                            .collect(),
                                    }
                                })
                                .map_err(|_| "无法读取游戏库".to_string())
                        }
                        Command::Cloud(target) => {
                            super::cloud::run(&host, &ui, target).map(Change::Report)
                        }
                        Command::CloudAction(action) => {
                            super::cloud::run_direct_action(&host, &ui, &action).map(Change::Report)
                        }
                        Command::RemovePairedDevice(device_id) => {
                            super::cloud::remove_paired_peer(&host, &ui, &device_id)
                                .map(Change::Report)
                        }
                        Command::Prelaunch {
                            index,
                            platform,
                            hash,
                            ext,
                            slot,
                            title,
                        } => match super::cloud::prelaunch_sync(&host, &platform, &hash, slot) {
                            Ok(note) => Ok(Change::Launch {
                                index,
                                platform,
                                hash,
                                ext,
                                slot,
                                title,
                                note,
                            }),
                            Err(msg) => Ok(Change::Report(msg)),
                        },
                        Command::Favorite(i, p, h, v) => library::favorite(&host.root, &p, &h, v)
                            .map(|_| Change::Favorite(i, v))
                            .map_err(|_| "收藏更新失败".into()),
                        Command::Cover(i, p, h) => pick(&host, Some((i, p, h))),
                        Command::Import => {
                            let res = pick(&host, None);
                            if matches!(res, Ok(Change::Added(_))) {
                                let prefs = library::load_prefs(&host.root);
                                backfill = Some((prefs.cover_auto, false));
                            }
                            res
                        }
                        Command::ImportFolder => {
                            let res = pick_folder_games(&host, &ui);
                            if let Ok(Change::Report(_)) = res {
                                let prefs = library::load_prefs(&host.root);
                                backfill = Some((prefs.cover_auto, false));
                            }
                            res
                        }
                        Command::ImportBios(folder) => pick_bios(&host, folder),
                        Command::RefreshBiosLocale(english) => {
                            let (ok_req, total_req, summary) =
                                library::android_bios_summary_i18n(&host.root, english);
                            let rows = library::inspect_android_bios_i18n(&host.root, english);
                            Ok(Change::Bios {
                                summary,
                                ok_req,
                                total_req,
                                rows,
                                report: String::new(),
                            })
                        }
                        Command::RefreshCovers => {
                            backfill = Some((true, true));
                            Ok(Change::Report("正在后台补全游戏封面…".into()))
                        }
                        Command::Erase(p, hash) => crate::saves::erase(&host.root, &p, &hash)
                            .map(|_| Change::Message("已清除存档，游戏仍在库中")),
                        Command::Remove(index, p, hash) => library::remove(&host.root, &p, &hash)
                            .map(|_| Change::Removed(index))
                            .map_err(|_| "移除失败，请重试".to_string()),
                        Command::CleanLibrary => library::clean_library(&host.root)
                            .map(Change::Cleaned)
                            .map_err(|e| format!("清理失败：{e}")),
                        Command::RemoveAllCovers => library::remove_all_covers(&host.root)
                            .map(Change::CoversCleared)
                            .map_err(|e| format!("移除封面失败：{e}")),
                        Command::RemoveAllGames => library::remove_all_games(&host.root)
                            .map(Change::GamesCleared)
                            .map_err(|e| format!("移除游戏失败：{e}")),
                    };
                    // The library worker owns mutations while busy. Live folder rows were
                    // already indexed as they arrived, including those before cancellation.
                    let update = {
                        let mut home = host.home_index.lock().unwrap();
                        match &result {
                            Ok(Change::Initial { entries, .. }) => {
                                home.reset();
                                for (g, _) in entries {
                                    home.append(g);
                                }
                            }
                            Ok(Change::Added(g)) => {
                                if !home.append(g) {
                                    result = Ok(Change::Message("游戏已在库中，未重复导入"));
                                }
                            }
                            Ok(Change::Renamed(i, title)) => home.rename(*i, title),
                            Ok(Change::Favorite(i, value)) => home.favorite(*i, *value),
                            Ok(Change::Removed(i)) => home.remove(*i),
                            Ok(Change::GamesCleared(_)) => home.reset(),
                            _ => {}
                        }
                        home.flush()
                    };
                    if let Some((online, announce)) = backfill {
                        schedule_cover_backfill(&host, &ui, online, announce);
                    }
                    if !host.destroyed.load(Ordering::Acquire) {
                        let sync_state = super::cloud::sync_state(&host);
                        let slots = inspect.map(|(p, h)| slot_flags(&host.root, &p, &h));
                        let host_for_ui = host.clone();
                        let _ = ui.upgrade_in_event_loop(move |w| {
                            w.set_sync_state(sync_state);
                            if let Some(s) = slots {
                                w.set_slots(std::rc::Rc::new(VecModel::from(s)).into());
                            }
                            apply(&host_for_ui, &w, result, update)
                        });
                    }
                }
            })
            .expect("library worker");
        tx
    });
    if preferences {
        if tx.try_send((host.clone(), w.as_weak(), cmd)).is_err() {
            w.set_status("设置未保存，请稍后重试".into());
        }
        return;
    }
    host.cancel.store(false, Ordering::Release);
    let importing = matches!(
        cmd,
        Command::Import | Command::ImportFolder | Command::ImportBios(_)
    );
    let status_text = match &cmd {
        Command::Cloud(_) | Command::CloudAction(_) => "正在处理同步…",
        Command::RemovePairedDevice(_) => "正在移除已配对设备并轮换密钥…",
        Command::Prelaunch { .. } => "正在检查云端存档…",
        Command::Import | Command::ImportFolder => "正在导入…",
        Command::ImportBios(_) => "正在扫描/导入 BIOS 固件…",
        Command::RefreshCovers => "正在启动封面补全…",
        Command::CleanLibrary => "正在清理失效条目与残留…",
        Command::RemoveAllCovers => "正在移除全部游戏封面…",
        Command::RemoveAllGames => "正在清空游戏库条目…",
        _ => "正在更新游戏库…",
    };
    w.set_importing(importing);
    if tx.try_send((host.clone(), w.as_weak(), cmd)).is_ok() {
        w.set_busy(true);
        w.set_status(status_text.into());
    } else {
        w.set_importing(false);
        w.set_status("游戏库正在忙，请稍后重试".into());
    }
}

type Pixels = slint::SharedPixelBuffer<slint::Rgb8Pixel>;
fn cover_pixels(bytes: Vec<u8>) -> Pixels {
    Pixels::clone_from_slice(&bytes, library::COVER_W, library::COVER_H)
}

const ANDROID_COVER_CACHE_LIMIT: usize = 96;

#[derive(Default)]
struct AndroidCoverLru {
    map: HashMap<(String, String), Pixels>,
    order: VecDeque<(String, String)>,
}

impl AndroidCoverLru {
    fn get(&mut self, key: &(String, String)) -> Option<Pixels> {
        let p = self.map.get(key)?.clone();
        self.order.retain(|k| k != key);
        self.order.push_back(key.clone());
        Some(p)
    }

    fn insert(&mut self, key: (String, String), val: Pixels) {
        if self.map.contains_key(&key) {
            self.map.insert(key.clone(), val);
            self.order.retain(|k| k != &key);
            self.order.push_back(key);
            return;
        }
        while self.order.len() >= ANDROID_COVER_CACHE_LIMIT {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, val);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

static ANDROID_COVER_LRU: OnceLock<Mutex<AndroidCoverLru>> = OnceLock::new();
static ATTACHED_GRID_COVERS: OnceLock<Mutex<VecDeque<(String, String)>>> = OnceLock::new();

fn android_cover_lru() -> &'static Mutex<AndroidCoverLru> {
    ANDROID_COVER_LRU.get_or_init(|| Mutex::new(AndroidCoverLru::default()))
}

fn attached_grid_covers() -> &'static Mutex<VecDeque<(String, String)>> {
    ATTACHED_GRID_COVERS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn record_attached_cover(w: &StartupWindow, platform: &str, hash: &str) {
    let key = (platform.to_owned(), hash.to_owned());
    let home_model = w.get_home_indices();
    let games = w.get_games();
    let mut home_keys = HashSet::new();
    for idx in 0..home_model.row_count() {
        if let Some(src_idx) = home_model.row_data(idx) {
            if let Some(row) = games.row_data(src_idx.max(0) as usize) {
                home_keys.insert((row.platform.to_string(), row.hash.to_string()));
            }
        }
    }
    let mut evict_keys = Vec::new();
    {
        let mut q = attached_grid_covers().lock().unwrap();
        q.retain(|k| k != &key);
        q.push_back(key);
        while q.len() > ANDROID_COVER_CACHE_LIMIT {
            if let Some(old) = q.pop_front() {
                if !home_keys.contains(&old) {
                    evict_keys.push(old);
                }
            }
        }
    }
    if evict_keys.is_empty() {
        return;
    }
    if let Some(model) = games.as_any().downcast_ref::<VecModel<GameRow>>() {
        for i in 0..model.row_count() {
            if let Some(mut g) = model.row_data(i) {
                if g.cover.size().width > 0
                    && evict_keys
                        .iter()
                        .any(|(p, h)| p == g.platform.as_str() && h == g.hash.as_str())
                {
                    g.cover = Default::default();
                    model.set_row_data(i, g);
                }
            }
        }
    }
}

pub(crate) fn trim_covers_for_gameplay(w: &StartupWindow) {
    android_cover_lru().lock().unwrap().clear();
    let home_model = w.get_home_indices();
    let mut home_indices = HashSet::new();
    for idx in 0..home_model.row_count() {
        if let Some(src_idx) = home_model.row_data(idx) {
            if src_idx >= 0 {
                home_indices.insert(src_idx as usize);
            }
        }
    }
    let games = w.get_games();
    if let Some(model) = games.as_any().downcast_ref::<VecModel<GameRow>>() {
        for i in 0..model.row_count() {
            if home_indices.contains(&i) {
                continue;
            }
            if let Some(mut g) = model.row_data(i) {
                if g.cover.size().width > 0 {
                    g.cover = Default::default();
                    model.set_row_data(i, g);
                }
            }
        }
    }
    attached_grid_covers().lock().unwrap().clear();
}

type VisibleCoverRequest = (Arc<Host>, Weak<StartupWindow>, Vec<(usize, String, String)>);
static VISIBLE_COVER_WORKER: OnceLock<mpsc::SyncSender<VisibleCoverRequest>> = OnceLock::new();

pub(crate) fn sync_visible_covers(host: &Arc<Host>, w: &StartupWindow, start: i32, end: i32) {
    let results = w.get_results();
    let total = results.row_count();
    if total == 0 {
        return;
    }
    let s = start.max(0) as usize;
    let e = (end.max(start).min(total as i32)) as usize;
    let games = w.get_games();
    let mut missing = Vec::new();
    for pos in s..e {
        let src_idx = w.invoke_source(pos as i32);
        if src_idx < 0 {
            continue;
        }
        let src_u = src_idx as usize;
        if let Some(g) = games.row_data(src_u) {
            if g.cover.size().width == 0 {
                missing.push((src_u, g.platform.to_string(), g.hash.to_string()));
            }
        }
    }
    if missing.is_empty() {
        return;
    }
    let tx = VISIBLE_COVER_WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<VisibleCoverRequest>(1);
        thread::Builder::new()
            .name("retro-vis-covers".into())
            .spawn(move || {
                while let Ok(mut next) = rx.recv() {
                    // 取最新滚动视口需求：队列里若还有 newer 视口任务，直接跳到最新的。
                    while let Ok(newer) = rx.try_recv() {
                        next = newer;
                    }
                    let (host, ui, items) = next;
                    let mut decoded = Vec::new();
                    for (src_idx, plat, hash) in items {
                        if host.destroyed.load(Ordering::Acquire) {
                            break;
                        }
                        let key = (plat.clone(), hash.clone());
                        let cached = android_cover_lru().lock().unwrap().get(&key);
                        let px = cached.or_else(|| {
                            library::cover(&host.root, &plat, &hash).map(|bytes| {
                                let p = cover_pixels(bytes);
                                android_cover_lru().lock().unwrap().insert(key.clone(), p.clone());
                                p
                            })
                        });
                        if let Some(p) = px {
                            decoded.push((src_idx, plat, hash, p));
                        }
                    }
                    if decoded.is_empty() || host.destroyed.load(Ordering::Acquire) {
                        continue;
                    }
                    let _ = ui.upgrade_in_event_loop(move |w| {
                        let games = w.get_games();
                        if let Some(model) = games.as_any().downcast_ref::<VecModel<GameRow>>() {
                            for (src_idx, plat, hash, p) in decoded {
                                if let Some(mut g) = model.row_data(src_idx) {
                                    if g.platform.as_str() == plat && g.hash.as_str() == hash {
                                        g.cover = slint::Image::from_rgb8(p);
                                        model.set_row_data(src_idx, g);
                                        record_attached_cover(&w, &plat, &hash);
                                    }
                                }
                            }
                        }
                    });
                }
            })
            .expect("visible cover worker");
        tx
    });
    let _ = tx.try_send((host.clone(), w.as_weak(), missing));
}

enum Change {
    Favorite(usize, bool),
    Cover(usize, Pixels),
    Report(String),
    Bios {
        summary: String,
        ok_req: usize,
        total_req: usize,
        rows: Vec<AndroidBiosRow>,
        report: String,
    },
    Renamed(usize, String),
    Initial {
        prefs: MobilePrefs,
        bios_summary: String,
        bios_ok_req: usize,
        bios_total_req: usize,
        bios_rows: Vec<AndroidBiosRow>,
        entries: Vec<(Game, Option<Pixels>)>,
    },
    Added(Game),
    Launch {
        index: usize,
        platform: String,
        hash: String,
        ext: String,
        slot: i32,
        title: String,
        note: Option<String>,
    },
    Removed(usize),
    Cleaned(usize),
    CoversCleared(usize),
    GamesCleared(usize),
    Message(&'static str),
}

pub fn filtered_bios_rows(rows: &[AndroidBiosRow], mode: i32) -> Vec<BiosRow> {
    rows.iter()
        .filter(|r| match mode {
            1 => !r.ready || r.invalid_size,
            2 => r.ready,
            _ => true,
        })
        .map(|r| BiosRow {
            platform_id: r.platform.into(),
            platform: r.platform_name.into(),
            name: r.name.into(),
            detail: r.detail.clone().into(),
            ready: r.ready,
            required: r.required,
            invalid: r.invalid_size,
        })
        .collect()
}

fn platform_art_color(platform: &str) -> slint::Color {
    let (r, g, b) = match platform {
        "nes" => (108, 42, 56),
        "snes" => (78, 56, 114),
        "megadrive" => (32, 64, 102),
        "segacd" => (46, 76, 118),
        "32x" => (84, 52, 92),
        "saturn" => (44, 84, 112),
        "pcfx" => (102, 54, 72),
        "sms" => (46, 78, 104),
        "gg" => (40, 82, 86),
        "gb" => (64, 92, 54),
        "gba" => (56, 62, 116),
        "pce" => (106, 68, 40),
        "atari2600" => (96, 60, 40),
        "wonderswan" => (42, 84, 92),
        "ngp" => (48, 72, 108),
        "arcade" => (116, 52, 42),
        "n64" => (34, 86, 68),
        "ps1" => (44, 68, 108),
        "nds" => (36, 82, 108),
        "psp" => (36, 72, 122),
        "dreamcast" => (46, 86, 128),
        "gc" => (76, 56, 124),
        "3ds" => (116, 46, 74),
        "ps2" => (40, 56, 118),
        "wiiu" => (32, 108, 134),
        "psv" => (42, 74, 126),
        "flash" => (132, 48, 48),
        "java" => (126, 74, 42),
        _ => (58, 75, 98),
    };
    slint::Color::from_rgb_u8(r, g, b)
}

fn apply_home(w: &StartupWindow, update: HomeUpdate) {
    if let Some(counts) = update.counts {
        sync_platform_cards(w, counts);
    }
    super::netplay::apply_recommendations(w, update.recommended);
    let home = w.get_home_indices();
    let model = home.as_any().downcast_ref::<VecModel<i32>>().unwrap();
    patch_rows(model, update.recent);
}

pub(super) fn patch_rows<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
    for (i, row) in rows.into_iter().enumerate() {
        match model.row_data(i) {
            None => model.push(row),
            Some(old) if old != row => model.set_row_data(i, row),
            _ => {}
        }
    }
}

pub fn sync_platform_cards(w: &StartupWindow, counts: HashMap<String, i32>) {
    let ordered = crate::platforms::ordered_platforms_pc();
    let active: Vec<PlatformStat> = ordered
        .iter()
        .filter_map(|p| {
            let count = counts.get(p.id).copied().unwrap_or(0);
            (count > 0).then(|| PlatformStat {
                id: p.id.into(),
                label: crate::platforms::display_label_pc(p.id).into(),
                icon: crate::platforms::icon_name(p.id).into(),
                count,
            })
        })
        .collect();
    let all_ordered = || -> Vec<PlatformStat> {
        ordered
            .iter()
            .map(|p| PlatformStat {
                id: p.id.into(),
                label: crate::platforms::display_label_pc(p.id).into(),
                icon: crate::platforms::icon_name(p.id).into(),
                count: counts.get(p.id).copied().unwrap_or(0),
            })
            .collect()
    };
    let cards = if active.is_empty() {
        all_ordered()
    } else {
        active.clone()
    };
    let chips = if active.is_empty() {
        all_ordered()
    } else {
        active
    };
    let selected = w.get_selected_platform().to_string();
    if !selected.is_empty() && counts.get(&selected).copied().unwrap_or(0) == 0 {
        w.set_selected_platform("".into());
    }
    if let Some(model) = w.get_platform_cards().as_any().downcast_ref::<VecModel<PlatformStat>>() {
        patch_rows(model, cards);
    } else {
        w.set_platform_cards(std::rc::Rc::new(VecModel::from(cards)).into());
    }
    if let Some(model) = w.get_platform_chips().as_any().downcast_ref::<VecModel<PlatformStat>>() {
        patch_rows(model, chips);
    } else {
        w.set_platform_chips(std::rc::Rc::new(VecModel::from(chips)).into());
    }
}

fn missing_bios_for(rows: &[AndroidBiosRow], platform: &str) -> bool {
    rows.iter()
        .any(|r| r.platform == platform && r.required && !r.ready)
}

fn row(g: Game, bios_missing: bool) -> GameRow {
    let badge = crate::platforms::display_badge(&g.platform, &g.ext);
    let icon = crate::platforms::icon_name(&g.platform);
    let core = crate::platforms::find(&g.platform).map_or("RetroBox", |p| p.core_name);
    let art_color = platform_art_color(&g.platform);
    let lan_supported = crate::home_index::is_lan_eligible_ext(
        &g.platform,
        &g.ext.to_ascii_lowercase(),
    );
    let detail = format!("{badge}   ·   {} KiB   ·   {}", g.bytes.div_ceil(1024), &g.hash[..8]);
    GameRow {
        key: g.title.to_lowercase().into(),
        last: format!("{:039}", g.played).into(),
        title: g.title.into(),
        platform: g.platform.into(),
        badge: badge.into(),
        icon: icon.into(),
        core: core.into(),
        ext: g.ext.into(),
        favorite: g.favorite,
        lan_supported,
        bios_missing,
        art_color,
        cover: Default::default(),
        detail: detail.into(),
        hash: g.hash.into(),
        played: g.played > 0,
    }
}

fn apply(
    host: &Arc<Host>,
    w: &StartupWindow,
    change: Result<Change, String>,
    update: Option<HomeUpdate>,
) {
    let games = w.get_games();
    let model = games.as_any().downcast_ref::<VecModel<GameRow>>().unwrap();
    let msg: String = match change {
        Ok(Change::Renamed(i, title)) => {
            if let Some(mut g) = model.row_data(i) {
                g.key = title.to_lowercase().into();
                g.title = title.into();
                model.set_row_data(i, g);
            }
            "游戏已改名".into()
        }
        Ok(Change::Initial {
            prefs,
            bios_summary,
            bios_ok_req,
            bios_total_req,
            bios_rows,
            entries,
        }) => {
            w.set_size_index(prefs.size_index.into());
            w.set_position_index(prefs.position_index.into());
            w.set_opacity_index(prefs.opacity_index.into());
            w.set_arcade_core(prefs.arcade_core.into());
            w.set_prompt_style(prefs.prompt_style.into());
            w.set_deadzone_pct(prefs.deadzone_pct.into());
            w.set_ps_swap(prefs.ps_swap);
            w.set_rumble_enabled(prefs.rumble_enabled);
            w.set_motion_enabled(prefs.motion_enabled);
            w.set_stick_motion(prefs.stick_motion);
            w.set_is_english(prefs.is_english);
            w.set_recent(prefs.recent);
            w.set_cover_auto(prefs.cover_auto);
            w.set_landscape(prefs.landscape);
            w.set_fullscreen_overlay(prefs.fullscreen_overlay);
            w.set_avoid_cutout(prefs.avoid_cutout);
            w.set_auto_hide_pad(prefs.auto_hide_pad);
            w.set_screen_fill_mode(prefs.screen_fill_mode.into());
            w.set_floating_stick(prefs.floating_stick);
            w.set_claw_shoulders(prefs.claw_shoulders);
            w.set_chord_bridge(prefs.chord_bridge);
            w.set_haptic_level(prefs.haptic_level.into());
            w.set_idle_fade(prefs.idle_fade);
            w.set_pad_theme(prefs.pad_theme.into());
            w.set_diagonal_bias(prefs.diagonal_bias.into());
            w.set_perf_enabled(prefs.perf_enabled);
            w.set_reduce_motion(prefs.reduce_motion);
            w.set_audio_volume(prefs.volume.min(100) as i32);
            w.set_audio_muted(prefs.muted);
            let mode = w.get_bios_filter_mode();
            let bios_ui_rows = filtered_bios_rows(&bios_rows, mode);
            w.set_bios_summary(bios_summary.into());
            w.set_bios_ok_req(bios_ok_req as i32);
            w.set_bios_total_req(bios_total_req as i32);
            let rows = entries
                .into_iter()
                .map(|(g, p)| {
                    let miss = missing_bios_for(&bios_rows, &g.platform);
                    let mut r = row(g, miss);
                    if let Some(p) = p {
                        r.cover = slint::Image::from_rgb8(p);
                    }
                    r
                })
                .collect::<Vec<_>>();
            *host.bios_rows_cache.lock().unwrap() = bios_rows;
            w.set_bios_rows(std::rc::Rc::new(VecModel::from(bios_ui_rows)).into());
            host.set_volume(prefs.volume.min(100).into());
            host.set_muted(prefs.muted);
            host.perf_enabled.store(prefs.perf_enabled, Ordering::Release);
            model.set_vec(rows);
            String::new()
        }
        Ok(Change::Bios {
            summary,
            ok_req,
            total_req,
            rows,
            report,
        }) => {
            let mode = w.get_bios_filter_mode();
            let bios_ui_rows = filtered_bios_rows(&rows, mode);
            w.set_bios_summary(summary.into());
            w.set_bios_ok_req(ok_req as i32);
            w.set_bios_total_req(total_req as i32);
            for i in 0..model.row_count() {
                if let Some(mut g) = model.row_data(i) {
                    let miss = missing_bios_for(&rows, g.platform.as_str());
                    if g.bios_missing != miss {
                        g.bios_missing = miss;
                        model.set_row_data(i, g);
                    }
                }
            }
            *host.bios_rows_cache.lock().unwrap() = rows;
            w.set_bios_rows(std::rc::Rc::new(VecModel::from(bios_ui_rows)).into());
            report
        }
        Ok(Change::Favorite(i, v)) => {
            if let Some(mut g) = model.row_data(i) {
                g.favorite = v;
                model.set_row_data(i, g);
            }
            if v {
                "已加入收藏"
            } else {
                "已取消收藏"
            }
            .into()
        }
        Ok(Change::Cover(i, p)) => {
            if let Some(mut g) = model.row_data(i) {
                g.cover = slint::Image::from_rgb8(p);
                model.set_row_data(i, g);
            }
            "已更换封面".into()
        }
        Ok(Change::Added(game)) => {
            push_game(w, game);
            "已导入本地副本".into()
        }
        Ok(Change::Launch {
            index,
            platform,
            hash,
            ext,
            slot,
            title,
            note,
        }) => {
            w.set_busy(false);
            w.set_importing(false);
            let en = w.get_is_english();
            if w.get_transition_mode() == "launching" {
                w.set_transition_step(1);
                w.set_transition_phase(
                    if en {
                        "Preparing core & assets…"
                    } else {
                        "正在准备核心与运行资源…"
                    }
                    .into(),
                );
            }
            let badge = crate::platforms::display_badge(&platform, &ext);
            match host.start(w.as_weak(), platform.clone(), hash.clone(), ext, index, slot) {
                Ok(()) => {
                    trim_covers_for_gameplay(w);
                    w.set_menu(0);
                    w.set_can_savestate(!matches!(
                        platform.as_str(),
                        "psv" | "wiiu" | "flash" | "java"
                    ));
                    w.set_active_index(index as i32);
                    w.set_active_platform(platform.into());
                    w.set_active_hash(hash.into());
                    w.set_active_title(title.into());
                    crate::android::reset_perf_hud(&w, badge, "");
                    w.set_waiting(true);
                    w.set_running(true);
                    let notice = note.unwrap_or_default();
                    w.set_notice(notice.clone().into());
                    w.set_status("正在启动核心…".into());
                    if !notice.is_empty() {
                        println!("RetroBox A5 prelaunch {notice}");
                    }
                    return;
                }
                Err(e) => {
                    crate::android::clear_transition(w);
                    e
                }
            }
        }
        Ok(Change::Removed(index)) => {
            // While busy, neither playback nor another mutation can reorder rows.
            model.remove(index);
            "已移除副本，保留存档".into()
        }
        Ok(Change::Cleaned(n)) => {
            let en = w.get_is_english();
            if en {
                if n == 0 {
                    "Library already clean".into()
                } else {
                    format!("Cleaned {n} invalid/temp entries")
                }
            } else if n == 0 {
                "游戏库已清洁，未发现残留条目".into()
            } else {
                format!("已清理 {n} 项失效或残留条目")
            }
        }
        Ok(Change::CoversCleared(n)) => {
            for i in 0..model.row_count() {
                if let Some(mut g) = model.row_data(i) {
                    if g.cover.size().width > 0 {
                        g.cover = Default::default();
                        model.set_row_data(i, g);
                    }
                }
            }
            let en = w.get_is_english();
            if en {
                format!("Removed {n} cached covers")
            } else {
                format!("已移除 {n} 张缓存封面（保留 ROM 与存档）")
            }
        }
        Ok(Change::GamesCleared(n)) => {
            w.set_detail(-1);
            w.set_confirm(0);
            model.set_vec(Vec::new());
            let en = w.get_is_english();
            if en {
                format!("Removed {n} games from library")
            } else {
                format!("已从库内移除 {n} 款游戏（保留存档与 BIOS）")
            }
        }
        Ok(Change::Report(s)) => s,
        Ok(Change::Message(s)) => s.into(),
        Err(s) => s,
    };
    if let Some(update) = update {
        apply_home(w, update);
    }
    println!("RetroBox A2 library={} {msg}", model.row_count());
    if matches!(w.get_transition_mode().as_str(), "launching" | "warmup") {
        crate::android::clear_transition(w);
    }
    w.set_status(msg.into());
    w.set_busy(false);
    w.set_importing(false);
}

fn push_game(w: &StartupWindow, game: Game) {
    let games = w.get_games();
    if let Some(model) = games.as_any().downcast_ref::<VecModel<GameRow>>() {
        let bios_cache = w.get_bios_rows();
        let miss = (0..bios_cache.row_count()).any(|bi| {
            bios_cache
                .row_data(bi)
                .is_some_and(|b| b.platform_id.as_str() == game.platform && b.required && !b.ready)
        });
        model.push(row(game, miss));
    }
}

pub fn update_cover_by_key(w: &StartupWindow, platform: &str, hash: &str, bytes: Vec<u8>) {
    let pixels = cover_pixels(bytes);
    let games = w.get_games();
    if let Some(model) = games.as_any().downcast_ref::<VecModel<GameRow>>() {
        for i in 0..model.row_count() {
            if let Some(mut g) = model.row_data(i) {
                if g.platform.as_str() == platform && g.hash.as_str() == hash {
                    g.cover = slint::Image::from_rgb8(pixels);
                    model.set_row_data(i, g);
                    super::netplay::refresh_recommended_games(w);
                    break;
                }
            }
        }
    }
}

pub fn played(w: &StartupWindow, index: usize, stamp: u128, update: Option<HomeUpdate>) {
    let games = w.get_games();
    let model = games.as_any().downcast_ref::<VecModel<GameRow>>().unwrap();
    if let Some(mut game) = model.row_data(index) {
        game.played = true;
        game.last = format!("{stamp:039}").into();
        if index == 0 {
            model.set_row_data(0, game);
        } else {
            model.remove(index);
            model.insert(0, game);
        }
        if let Some(update) = update {
            apply_home(w, update);
        }
    }
}

fn schedule_cover_backfill(
    host: &Arc<Host>,
    ui: &Weak<StartupWindow>,
    online_allowed: bool,
    announce: bool,
) {
    let tx = COVER_QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<(Arc<Host>, Weak<StartupWindow>, bool, bool)>(1);
        thread::Builder::new()
            .name("retro-covers".into())
            .spawn(move || {
                for (host, ui, online, announce) in rx {
                    if host.destroyed.load(Ordering::Acquire) {
                        continue;
                    }
                    run_cover_backfill(&host, &ui, online, announce);
                }
            })
            .expect("cover worker");
        tx
    });
    let _ = tx.try_send((host.clone(), ui.clone(), online_allowed, announce));
}

fn run_cover_backfill(
    host: &Arc<Host>,
    ui: &Weak<StartupWindow>,
    online_allowed: bool,
    announce: bool,
) {
    let Ok(entries) = library::scan(&host.root) else {
        return;
    };
    let mut updated = 0usize;
    let mut need_online = Vec::new();
    for g in entries {
        if host.destroyed.load(Ordering::Acquire) {
            return;
        }
        if library::cover(&host.root, &g.platform, &g.hash).is_some() {
            continue;
        }
        if let Some(bytes) = library::extract_embedded_cover(&host.root, &g.platform, &g.hash) {
            updated += 1;
            let plat = g.platform.clone();
            let hash = g.hash.clone();
            let _ = ui.upgrade_in_event_loop(move |w| update_cover_by_key(&w, &plat, &hash, bytes));
        } else if online_allowed {
            need_online.push(g);
        }
    }

    if online_allowed && !need_online.is_empty() && !host.destroyed.load(Ordering::Acquire) {
        let queue = MetadataQueue::from_env(host.root.join("cover-cache"), &NoopCredentialStore);
        queue.reconfigure("auto", "", &NoopCredentialStore);
        for g in &need_online {
            let title = if g.platform == "arcade" {
                library::setname_for(&host.root, &g.platform, &g.hash)
                    .unwrap_or_else(|| g.title.clone())
            } else {
                g.title.clone()
            };
            queue.enqueue(GameEntry {
                id: format!("{}\t{}", g.platform, g.hash),
                title,
                platform: g.platform.clone(),
                path: library::rom_for(&host.root, &g.platform, &g.hash),
                sha256: g.hash.clone(),
                size: g.bytes,
                modified_at: 0,
                cover_path: None,
                favorite: g.favorite,
                last_played_at: (g.played / 1_000_000_000).min(u64::MAX as u128) as u64,
            });
        }
        let deadline = Instant::now() + Duration::from_secs(35);
        while Instant::now() < deadline && !host.destroyed.load(Ordering::Acquire) {
            for item in queue.drain() {
                if let MetadataResult::Applied {
                    game_id,
                    cover_path: Some(cover_file),
                    ..
                } = item
                {
                    if let Some((plat, hash)) = game_id.split_once('\t') {
                        if library::cover(&host.root, plat, hash).is_none() {
                            if let Ok(file) = File::open(&cover_file) {
                                if let Ok(bytes) = library::set_cover(&host.root, plat, hash, file) {
                                    updated += 1;
                                    let plat_s = plat.to_owned();
                                    let hash_s = hash.to_owned();
                                    let _ = ui.upgrade_in_event_loop(move |w| {
                                        update_cover_by_key(&w, &plat_s, &hash_s, bytes);
                                    });
                                }
                            }
                        }
                    }
                }
            }
            if !queue.has_pending() {
                break;
            }
            thread::sleep(Duration::from_millis(120));
        }
    }

    if announce && !host.destroyed.load(Ordering::Acquire) {
        let _ = ui.upgrade_in_event_loop(move |w| {
            let msg = if updated > 0 {
                format!("封面补全完成：新增 {updated} 款封面")
            } else {
                "暂无新封面可更新（已提取/检索完毕）".into()
            };
            w.set_status(msg.into());
        });
    }
}

pub(super) struct Document<'a, 'j> {
    env: &'a mut JNIEnv<'j>,
    activity: &'a JObject<'static>,
    buffer: JByteArray<'j>,
}

impl Read for Document<'_, '_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = self
            .env
            .call_method(
                self.activity,
                "readNes",
                "([BI)I",
                &[
                    JValue::Object(&self.buffer),
                    JValue::Int(bytes.len().min(1_048_576) as i32),
                ],
            )
            .and_then(|v| v.i())
            .map_err(io::Error::other)?;
        if n == -1 {
            return Ok(0);
        }
        if n <= 0 || n as usize > bytes.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // JNI jbyte and u8 have the same size and alignment.
        let signed =
            unsafe { std::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast::<i8>(), n as usize) };
        self.env
            .get_byte_array_region(&self.buffer, 0, signed)
            .map_err(io::Error::other)?;
        Ok(n as usize)
    }
}

pub(super) enum PickedReader<'a, 'j> {
    #[cfg(unix)]
    Fd(File),
    Stream(Document<'a, 'j>),
}

impl Read for PickedReader<'_, '_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            #[cfg(unix)]
            Self::Fd(f) => f.read(bytes),
            Self::Stream(d) => d.read(bytes),
        }
    }
}

/// 优先零拷贝接管 Android `ParcelFileDescriptor`，不可用时自动回退 JNI `readNes` 流。
pub(super) fn open_picked_reader<'a, 'j>(
    env: &'a mut JNIEnv<'j>,
    activity: &'a JObject<'static>,
) -> Result<PickedReader<'a, 'j>, String> {
    #[cfg(unix)]
    {
        let fd = env
            .call_method(activity, "takePickedFd", "()I", &[])
            .and_then(|v| v.i())
            .unwrap_or(-1);
        let _ = env.exception_clear();
        if fd >= 0 {
            return Ok(PickedReader::Fd(unsafe { File::from_raw_fd(fd) }));
        }
    }
    let buffer = env
        .new_byte_array(65536)
        .map_err(|_| "无法创建文件缓冲区".to_owned())?;
    Ok(PickedReader::Stream(Document {
        env,
        activity,
        buffer,
    }))
}

enum LazySource {
    Inline(Cursor<Vec<u8>>),
    #[cfg(unix)]
    Fd(File),
    Uri {
        host: Arc<Host>,
        uri: String,
        buffer: Arc<GlobalRef>,
        opened: bool,
        eof: bool,
    },
}

impl LazySource {
    fn uri(host: Arc<Host>, uri: String, buffer: Arc<GlobalRef>) -> Self {
        Self::Uri {
            host,
            uri,
            buffer,
            opened: false,
            eof: false,
        }
    }

    fn close_stream(&self) {
        if let Ok(mut env) = self.host_ref().and_then(|h| h.vm.attach_current_thread()) {
            let _ = env.call_method(self.host_activity(), "closeNes", "()V", &[]);
            let _ = env.exception_clear();
        }
    }

    fn host_ref(&self) -> Result<&Host, jni::errors::Error> {
        match self {
            Self::Uri { host, .. } => Ok(host),
            Self::Inline(_) => unreachable!(),
            #[cfg(unix)]
            Self::Fd(_) => unreachable!(),
        }
    }

    fn host_activity(&self) -> &JObject<'static> {
        match self {
            Self::Uri { host, .. } => host.activity.as_obj(),
            Self::Inline(_) => unreachable!(),
            #[cfg(unix)]
            Self::Fd(_) => unreachable!(),
        }
    }
}

impl Drop for LazySource {
    fn drop(&mut self) {
        if let Self::Uri { opened: true, .. } = self {
            self.close_stream();
        }
    }
}

impl Read for LazySource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Inline(cursor) => cursor.read(out),
            #[cfg(unix)]
            Self::Fd(file) => file.read(out),
            Self::Uri {
                host,
                uri,
                buffer,
                opened,
                eof,
            } => {
                if *eof {
                    return Ok(0);
                }
                let mut env = host.vm.attach_current_thread().map_err(io::Error::other)?;
                let activity = host.activity.as_obj();
                if !*opened {
                    #[cfg(unix)]
                    {
                        let fd = env
                            .with_local_frame(8, |env| -> Result<i32, jni::errors::Error> {
                                let arg = env.new_string(uri.as_str())?;
                                env.call_method(
                                    activity,
                                    "detachReadableFd",
                                    "(Ljava/lang/String;)I",
                                    &[JValue::Object(&arg)],
                                )?
                                .i()
                            })
                            .unwrap_or(-1);
                        let _ = env.exception_clear();
                        if fd >= 0 {
                            let file = unsafe { File::from_raw_fd(fd) };
                            drop(env);
                            *self = Self::Fd(file);
                            return self.read(out);
                        }
                    }
                    env.with_local_frame(8, |env| -> Result<(), jni::errors::Error> {
                        let arg = env.new_string(uri.as_str())?;
                        env.call_method(
                            activity,
                            "openTreeDocument",
                            "(Ljava/lang/String;)V",
                            &[JValue::Object(&arg)],
                        )?;
                        Ok(())
                    })
                    .map_err(|e| {
                        let _ = env.exception_clear();
                        io::Error::other(e)
                    })?;
                    *opened = true;
                }
                let n = env
                    .with_local_frame(8, |env| -> Result<i32, jni::errors::Error> {
                        let local_buf = env.new_local_ref(buffer.as_obj())?;
                        let arr = JByteArray::from(local_buf);
                        env.call_method(
                            activity,
                            "readNes",
                            "([BI)I",
                            &[
                                JValue::Object(&arr),
                                JValue::Int(out.len().min(1_048_576) as i32),
                            ],
                        )?
                        .i()
                    })
                    .map_err(|e| {
                        let _ = env.exception_clear();
                        io::Error::other(e)
                    })?;
                if n == -1 {
                    *eof = true;
                    let _ = env.call_method(activity, "closeNes", "()V", &[]);
                    let _ = env.exception_clear();
                    return Ok(0);
                }
                if n <= 0 || n as usize > out.len() {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let copy_res = env.with_local_frame(8, |env| -> Result<(), jni::errors::Error> {
                    let local_buf = env.new_local_ref(buffer.as_obj())?;
                    let arr = JByteArray::from(local_buf);
                    // JNI jbyte and u8 share identical size and alignment.
                    let signed = unsafe {
                        std::slice::from_raw_parts_mut(out.as_mut_ptr().cast::<i8>(), n as usize)
                    };
                    env.get_byte_array_region(&arr, 0, signed)
                });
                copy_res.map_err(io::Error::other)?;
                Ok(n as usize)
            }
        }
    }
}

fn read_uri_bytes(
    host: &Arc<Host>,
    buffer: &Arc<GlobalRef>,
    uri: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut reader = LazySource::uri(host.clone(), uri.to_owned(), buffer.clone());
    let mut data = Vec::new();
    (&mut reader)
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("读取文件失败: {e}"))?;
    if data.len() > max_bytes {
        return Err("配置文件过大".into());
    }
    Ok(data)
}

fn list_tree_entries(host: &Host) -> Result<Option<Vec<(String, String, String)>>, String> {
    let mut env = host.vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity = host.activity.as_obj();
    let res = (|| {
        let tree_obj = env
            .call_method(activity, "pickTree", "()Ljava/lang/String;", &[])
            .and_then(|v| v.l())
            .map_err(|_| "无法打开文件夹选择器，请检查权限".to_owned())?;
        if tree_obj.is_null() {
            return Ok(None);
        }
        let tree_jstr = JString::from(tree_obj);
        let list_obj = env
            .call_method(
                activity,
                "listTreeFiles",
                "(Ljava/lang/String;)[Ljava/lang/String;",
                &[JValue::Object(&tree_jstr)],
            )
            .and_then(|v| v.l())
            .map_err(|_| "读取目录内容失败".to_owned())?;
        if list_obj.is_null() {
            return Ok(Some(Vec::new()));
        }
        let arr = JObjectArray::from(list_obj);
        let len = env
            .get_array_length(&arr)
            .map_err(|_| "无法获取文件数量".to_owned())?;
        let mut entries = Vec::with_capacity(len.max(0) as usize);
        for i in 0..len {
            let line = env
                .with_local_frame(8, |env| -> Result<Option<String>, jni::errors::Error> {
                    let elem = env.get_object_array_element(&arr, i)?;
                    if elem.is_null() {
                        return Ok(None);
                    }
                    let jstr = JString::from(elem);
                    let text = String::from(env.get_string(&jstr)?);
                    Ok(Some(text))
                })
                .map_err(|e| format!("读取文件名失败: {e}"))?;
            if let Some(line) = line {
                let mut parts = line.splitn(3, '\t');
                if let (Some(rel_dir), Some(name), Some(uri)) =
                    (parts.next(), parts.next(), parts.next())
                {
                    entries.push((rel_dir.to_owned(), name.to_owned(), uri.to_owned()));
                }
            }
        }
        Ok(Some(entries))
    })();
    let _ = env.exception_clear();
    res
}

fn new_shared_transfer_buf(host: &Host) -> Result<Arc<GlobalRef>, String> {
    let env = host.vm.attach_current_thread().map_err(|e| e.to_string())?;
    let arr = env
        .new_byte_array(1_048_576)
        .map_err(|_| "无法创建文件缓冲区".to_owned())?;
    let global = env
        .new_global_ref(&arr)
        .map_err(|_| "无法固定文件缓冲区".to_owned())?;
    Ok(Arc::new(global))
}

fn supported_scan_ext(ext: &str) -> bool {
    matches!(
        ext,
        "nes"
            | "fds"
            | "unf"
            | "unif"
            | "gb"
            | "gbc"
            | "gba"
            | "nds"
            | "z64"
            | "n64"
            | "v64"
            | "u1"
            | "cso"
            | "iso"
            | "pbp"
            | "elf"
            | "chd"
            | "img"
            | "mdf"
            | "ecm"
            | "sfc"
            | "smc"
            | "md"
            | "gen"
            | "smd"
            | "32x"
            | "sms"
            | "gg"
            | "zip"
            | "7z"
            | "pce"
            | "ngp"
            | "ngc"
            | "ngpc"
            | "npc"
            | "a26"
            | "mvc"
            | "ws"
            | "wsc"
            | "pc2"
            | "cdi"
            | "lst"
            | "gcm"
            | "rvz"
            | "ciso"
            | "wia"
            | "gcz"
            | "wbfs"
            | "tgc"
            | "dol"
            | "3ds"
            | "cci"
            | "cxi"
            | "wua"
            | "wud"
            | "wux"
            | "rpx"
            | "vpk"
            | "pkg"
            | "swf"
            | "jar"
    )
}

fn resolve_tree_member(
    by_key: &HashMap<(String, String), (String, String)>,
    rel_dir: &str,
    member: &str,
) -> Option<((String, String), String, String)> {
    let clean = member.trim().replace('\\', "/");
    let fname_lower = clean
        .rsplit('/')
        .next()
        .unwrap_or(&clean)
        .trim()
        .to_ascii_lowercase();
    if fname_lower.is_empty() {
        return None;
    }
    let sub_prefix = clean.rsplit_once('/').map(|(p, _)| p.trim_matches('/'));
    if let Some(sub) = sub_prefix.filter(|s| !s.is_empty() && !s.contains("..")) {
        let joined = if rel_dir.is_empty() {
            sub.to_owned()
        } else {
            format!("{rel_dir}/{sub}")
        };
        let key = (joined, fname_lower.clone());
        if let Some((orig, uri)) = by_key.get(&key) {
            return Some((key, orig.clone(), uri.clone()));
        }
    }
    let key = (rel_dir.to_owned(), fname_lower);
    by_key
        .get(&key)
        .map(|(orig, uri)| (key, orig.clone(), uri.clone()))
}

fn pick_folder_games(host: &Arc<Host>, ui: &Weak<StartupWindow>) -> Result<Change, String> {
    let Some(entries) = list_tree_entries(host)? else {
        return Ok(Change::Message("已取消扫描"));
    };
    if entries.is_empty() {
        return Ok(Change::Message("所选文件夹为空"));
    }
    let buf = new_shared_transfer_buf(host)?;
    let mut by_dir: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut by_key: HashMap<(String, String), (String, String)> = HashMap::new();
    for (rel_dir, name, uri) in entries {
        by_key.insert(
            (rel_dir.clone(), name.to_ascii_lowercase()),
            (name.clone(), uri.clone()),
        );
        by_dir.entry(rel_dir).or_default().push((name, uri));
    }
    for files in by_dir.values_mut() {
        files.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
    }

    let cancelled = || host.cancel.load(Ordering::Acquire) || host.destroyed.load(Ordering::Acquire);
    let mut consumed: HashSet<(String, String)> = HashSet::new();
    let mut added_count = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut step = 0usize;

    let report_progress = |name: &str, count: usize| {
        let text = format!("正在扫描导入 ({count})：{name}");
        let _ = ui.upgrade_in_event_loop(move |w| w.set_status(text.into()));
    };
    let push_live_game = |game: Game| {
        if host.home_index.lock().unwrap().append(&game) {
            let _ = ui.upgrade_in_event_loop(move |w| push_game(&w, game));
        }
    };

    let collect_subtree_bundle = |root_dir: &str| {
        let prefix = if root_dir.is_empty() {
            String::new()
        } else {
            format!("{root_dir}/")
        };
        let mut keys = Vec::new();
        let mut bundle: Vec<(String, LazySource)> = Vec::new();
        for (rel_dir, files) in &by_dir {
            let sub_dir = if root_dir.is_empty() {
                rel_dir.as_str()
            } else if rel_dir == root_dir {
                ""
            } else if let Some(rest) = rel_dir.strip_prefix(&prefix) {
                rest
            } else {
                continue;
            };
            for (fname, furi) in files {
                let rel_path = if sub_dir.is_empty() {
                    fname.clone()
                } else {
                    format!("{sub_dir}/{fname}")
                };
                keys.push((rel_dir.clone(), fname.to_ascii_lowercase()));
                bundle.push((rel_path, LazySource::uri(host.clone(), furi.clone(), buf.clone())));
            }
        }
        (keys, bundle)
    };
    let ci_dir_member = |dir: &str, want: &str| -> Option<String> {
        by_key
            .get(&(dir.to_owned(), want.to_ascii_lowercase()))
            .map(|(_, uri)| uri.clone())
    };
    let ci_subdir = |parent: &str, child_want: &str| -> Option<String> {
        let prefix = if parent.is_empty() {
            String::new()
        } else {
            format!("{parent}/")
        };
        by_dir.keys().find_map(|d| {
            let name = if parent.is_empty() {
                d.as_str()
            } else {
                d.strip_prefix(&prefix)?
            };
            if !name.contains('/') && name.eq_ignore_ascii_case(child_want) {
                Some(d.clone())
            } else {
                None
            }
        })
    };

    // Pass 0a: PS Vita decrypted title directories (`eboot.bin` + `sce_sys/param.sfo`)
    let dir_keys: Vec<String> = by_dir.keys().cloned().collect();
    for root_dir in &dir_keys {
        if cancelled() {
            break;
        }
        let eboot_key = (root_dir.clone(), "eboot.bin".to_owned());
        if consumed.contains(&eboot_key) || !by_key.contains_key(&eboot_key) {
            continue;
        }
        let Some(sce_sys_dir) = ci_subdir(root_dir, "sce_sys") else {
            continue;
        };
        let Some(sfo_uri) = ci_dir_member(&sce_sys_dir, "param.sfo") else {
            continue;
        };
        let title = read_uri_bytes(host, &buf, &sfo_uri, 1024 * 1024)
            .ok()
            .and_then(|sfo| retrobox_domain::save::parse_param_sfo_field(&sfo, &["TITLE", "STITLE"]))
            .map(|s| s.trim().replace('\n', " "))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                root_dir
                    .rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| "PS Vita Game".to_owned());
        step += 1;
        report_progress(&title, step);
        let (keys, bundle) = collect_subtree_bundle(root_dir);
        for k in keys {
            consumed.insert(k);
        }
        match library::import_title_bundle(&host.root, "psv", &title, "eboot.bin", bundle, cancelled) {
            Ok((game, true)) => {
                added_count += 1;
                push_live_game(game);
            }
            Ok((_, false)) => skipped += 1,
            Err(_) => failed += 1,
        }
    }

    // Pass 0b: Wii U NUS (`title.tmd`) & Loadiine (`code/*.rpx` + `content`/`meta`) directories
    for root_dir in &dir_keys {
        if cancelled() {
            break;
        }
        let lower_dir = root_dir.to_ascii_lowercase();
        let skip_hint = lower_dir.contains("汉化")
            || lower_dir.split('/').any(|s| s == "mods" || s.starts_with("patch"));
        if let Some(tmd_uri) = ci_dir_member(root_dir, "title.tmd") {
            let tmd_key = (root_dir.clone(), "title.tmd".to_owned());
            if consumed.contains(&tmd_key) {
                continue;
            }
            let (keys, bundle) = collect_subtree_bundle(root_dir);
            let is_addon = skip_hint
                || read_uri_bytes(host, &buf, &tmd_uri, 1024 * 1024)
                    .ok()
                    .and_then(|b| retrobox_domain::save::parse_tmd_info(&b))
                    .is_some_and(|(tid, _)| {
                        matches!(
                            retrobox_domain::save::classify_wiiu_title_id(&tid),
                            retrobox_domain::save::WiiuTitleKind::Update
                                | retrobox_domain::save::WiiuTitleKind::Dlc
                        )
                    });
            for k in keys {
                consumed.insert(k);
            }
            if is_addon {
                continue;
            }
            let title = ci_subdir(root_dir, "meta")
                .and_then(|md| ci_dir_member(&md, "meta.xml"))
                .and_then(|u| read_uri_bytes(host, &buf, &u, 512 * 1024).ok())
                .and_then(|xml_bytes| {
                    let xml = String::from_utf8_lossy(&xml_bytes);
                    retrobox_domain::save::parse_meta_xml_tag(
                        &xml,
                        &[
                            "longname_zhs",
                            "longname_zht",
                            "longname_en",
                            "longname_ja",
                            "shortname_en",
                            "shortname_ja",
                        ],
                    )
                })
                .map(|s| s.trim().replace('\n', " "))
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    root_dir
                        .rsplit('/')
                        .next()
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                })
                .unwrap_or_else(|| "Wii U Game".to_owned());
            step += 1;
            report_progress(&title, step);
            match library::import_title_bundle(&host.root, "wiiu", &title, "title.tmd", bundle, cancelled) {
                Ok((game, true)) => {
                    added_count += 1;
                    push_live_game(game);
                }
                Ok((_, false)) => skipped += 1,
                Err(_) => failed += 1,
            }
            continue;
        }
        let Some(code_dir) = ci_subdir(root_dir, "code") else {
            continue;
        };
        if ci_subdir(root_dir, "content").is_none() && ci_subdir(root_dir, "meta").is_none() {
            continue;
        }
        let Some(rpx_name) = by_dir.get(&code_dir).and_then(|files| {
            files
                .iter()
                .find(|(n, _)| n.to_ascii_lowercase().ends_with(".rpx"))
                .map(|(n, _)| n.clone())
        }) else {
            continue;
        };
        let rpx_key = (code_dir.clone(), rpx_name.to_ascii_lowercase());
        if consumed.contains(&rpx_key) {
            continue;
        }
        let meta_xml_str = ci_subdir(root_dir, "meta")
            .and_then(|md| ci_dir_member(&md, "meta.xml"))
            .and_then(|u| read_uri_bytes(host, &buf, &u, 512 * 1024).ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned());
        let is_addon = skip_hint
            || meta_xml_str
                .as_deref()
                .and_then(|xml| retrobox_domain::save::parse_wiiu_meta_xml(xml).0)
                .is_some_and(|tid| {
                    matches!(
                        retrobox_domain::save::classify_wiiu_title_id(&tid),
                        retrobox_domain::save::WiiuTitleKind::Update
                            | retrobox_domain::save::WiiuTitleKind::Dlc
                    )
                });
        let (keys, bundle) = collect_subtree_bundle(root_dir);
        for k in keys {
            consumed.insert(k);
        }
        if is_addon {
            continue;
        }
        let title = meta_xml_str
            .as_deref()
            .and_then(|xml| {
                retrobox_domain::save::parse_meta_xml_tag(
                    xml,
                    &[
                        "longname_zhs",
                        "longname_zht",
                        "longname_en",
                        "longname_ja",
                        "shortname_en",
                        "shortname_ja",
                    ],
                )
            })
            .map(|s| s.trim().replace('\n', " "))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                root_dir
                    .rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| rpx_name.trim_end_matches(".rpx").to_owned());
        let code_seg = code_dir.rsplit('/').next().unwrap_or("code");
        let entry_rel = format!("{code_seg}/{rpx_name}");
        step += 1;
        report_progress(&title, step);
        match library::import_title_bundle(&host.root, "wiiu", &title, &entry_rel, bundle, cancelled) {
            Ok((game, true)) => {
                added_count += 1;
                push_live_game(game);
            }
            Ok((_, false)) => skipped += 1,
            Err(_) => failed += 1,
        }
    }

    // Pass 1: `.m3u` multi-disc playlists
    for (rel_dir, files) in &by_dir {
        for (name, uri) in files {
            if cancelled() {
                break;
            }
            if !name.to_ascii_lowercase().ends_with(".m3u") {
                continue;
            }
            let key = (rel_dir.clone(), name.to_ascii_lowercase());
            if consumed.contains(&key) {
                continue;
            }
            step += 1;
            report_progress(name, step);
            let Ok(m3u_bytes) = read_uri_bytes(host, &buf, uri, 256 * 1024) else {
                failed += 1;
                continue;
            };
            let m3u_text = String::from_utf8_lossy(&m3u_bytes).into_owned();
            let refs = library::parse_m3u_entries(&m3u_text);
            if refs.is_empty() {
                failed += 1;
                continue;
            }
            let mut bundle: Vec<(String, LazySource)> =
                vec![(name.clone(), LazySource::Inline(Cursor::new(m3u_bytes)))];
            let mut keys = vec![key];
            let mut missing_member = false;
            for entry_ref in refs {
                let Some((m_key, m_name, m_uri)) = resolve_tree_member(&by_key, rel_dir, &entry_ref)
                else {
                    missing_member = true;
                    break;
                };
                keys.push(m_key.clone());
                if m_name.to_ascii_lowercase().ends_with(".cue") {
                    let Ok(cue_bytes) = read_uri_bytes(host, &buf, &m_uri, 256 * 1024) else {
                        missing_member = true;
                        break;
                    };
                    let cue_text = String::from_utf8_lossy(&cue_bytes).into_owned();
                    let cue_dir = m_key.0;
                    for track_ref in library::parse_cue_referenced_files(&cue_text) {
                        if let Some((t_key, t_name, t_uri)) =
                            resolve_tree_member(&by_key, &cue_dir, &track_ref)
                        {
                            keys.push(t_key);
                            bundle.push((t_name, LazySource::uri(host.clone(), t_uri, buf.clone())));
                        } else {
                            missing_member = true;
                            break;
                        }
                    }
                    if missing_member {
                        break;
                    }
                    bundle.push((m_name, LazySource::Inline(Cursor::new(cue_bytes))));
                } else {
                    bundle.push((m_name, LazySource::uri(host.clone(), m_uri, buf.clone())));
                }
            }
            if missing_member {
                failed += 1;
                continue;
            }
            for k in keys {
                consumed.insert(k);
            }
            match library::import_disc_set(&host.root, name, bundle, cancelled) {
                Ok((game, true)) => {
                    added_count += 1;
                    push_live_game(game);
                }
                Ok((_, false)) => skipped += 1,
                Err(_) => failed += 1,
            }
        }
    }

    // Pass 2: single-disc `.cue` / `.toc` / `.ccd` + track files not claimed by `.m3u`
    for (rel_dir, files) in &by_dir {
        for (name, uri) in files {
            if cancelled() {
                break;
            }
            let lower_name = name.to_ascii_lowercase();
            let disc_kind = if lower_name.ends_with(".cue") || lower_name.ends_with(".toc") {
                0
            } else if lower_name.ends_with(".ccd") {
                1
            } else if lower_name.ends_with(".gdi") {
                2
            } else {
                continue;
            };
            let key = (rel_dir.clone(), lower_name.clone());
            if consumed.contains(&key) {
                continue;
            }
            step += 1;
            report_progress(name, step);
            let Ok(desc_bytes) = read_uri_bytes(host, &buf, uri, 256 * 1024) else {
                failed += 1;
                continue;
            };
            let mut bundle: Vec<(String, LazySource)> =
                vec![(name.clone(), LazySource::Inline(Cursor::new(desc_bytes.clone())))];
            let mut keys = vec![key];
            let mut complete = true;
            if disc_kind == 0 || disc_kind == 2 {
                let desc_text = String::from_utf8_lossy(&desc_bytes).into_owned();
                let refs = if disc_kind == 2 {
                    library::parse_gdi_referenced_files(&desc_text)
                } else {
                    library::parse_cue_referenced_files(&desc_text)
                };
                if refs.is_empty() {
                    failed += 1;
                    continue;
                }
                for track_ref in refs {
                    if let Some((t_key, t_name, t_uri)) =
                        resolve_tree_member(&by_key, rel_dir, &track_ref)
                    {
                        keys.push(t_key);
                        bundle.push((t_name, LazySource::uri(host.clone(), t_uri, buf.clone())));
                    } else {
                        complete = false;
                        break;
                    }
                }
            } else {
                let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
                let mut found_img = false;
                for ext_cand in ["img", "bin", "iso"] {
                    let cand = format!("{stem}.{ext_cand}");
                    if let Some((t_key, t_name, t_uri)) =
                        resolve_tree_member(&by_key, rel_dir, &cand)
                    {
                        keys.push(t_key);
                        bundle.push((t_name, LazySource::uri(host.clone(), t_uri, buf.clone())));
                        found_img = true;
                        break;
                    }
                }
                for aux_ext in ["sub"] {
                    let cand = format!("{stem}.{aux_ext}");
                    if let Some((t_key, t_name, t_uri)) =
                        resolve_tree_member(&by_key, rel_dir, &cand)
                    {
                        keys.push(t_key);
                        bundle.push((t_name, LazySource::uri(host.clone(), t_uri, buf.clone())));
                    }
                }
                if !found_img {
                    complete = false;
                }
            }
            if !complete {
                failed += 1;
                continue;
            }
            for k in keys {
                consumed.insert(k);
            }
            match library::import_disc_set(&host.root, name, bundle, cancelled) {
                Ok((game, true)) => {
                    added_count += 1;
                    push_live_game(game);
                }
                Ok((_, false)) => skipped += 1,
                Err(_) => failed += 1,
            }
        }
    }

    // Pass 3: standalone ROMs & archives (archives first so arcade companion CHDs are claimed before optical CHDs)
    let mut subdirs_ci: HashMap<String, String> = HashMap::new();
    for dir_key in by_dir.keys() {
        subdirs_ci.insert(dir_key.to_ascii_lowercase(), dir_key.clone());
    }
    for pass_chd in [false, true] {
        for (rel_dir, files) in &by_dir {
            for (name, uri) in files {
                if cancelled() {
                    break;
                }
                let key = (rel_dir.clone(), name.to_ascii_lowercase());
                if consumed.contains(&key) || library::is_known_bios_filename(name) {
                    continue;
                }
                let Some((stem, ext)) = name.rsplit_once('.') else {
                    continue;
                };
                let ext_lower = ext.to_ascii_lowercase();
                if (ext_lower == "chd") != pass_chd || !supported_scan_ext(&ext_lower) {
                    continue;
                }
                step += 1;
                report_progress(name, step);
                let reader = LazySource::uri(host.clone(), uri.clone(), buf.clone());
                match library::import(&host.root, name, reader, cancelled) {
                    Ok((game, is_new)) => {
                        if is_new {
                            added_count += 1;
                        } else {
                            skipped += 1;
                        }
                        if game.platform == "arcade" && matches!(ext_lower.as_str(), "zip" | "7z") {
                            let target_sub = if rel_dir.is_empty() {
                                stem.to_ascii_lowercase()
                            } else {
                                format!("{}/{}", rel_dir.to_ascii_lowercase(), stem.to_ascii_lowercase())
                            };
                            if let Some(real_sub) = subdirs_ci.get(&target_sub) {
                                if let Some(chd_files) = by_dir.get(real_sub) {
                                    for (chd_name, chd_uri) in chd_files {
                                        if chd_name.to_ascii_lowercase().ends_with(".chd") {
                                            consumed.insert((
                                                real_sub.clone(),
                                                chd_name.to_ascii_lowercase(),
                                            ));
                                            let r = LazySource::uri(
                                                host.clone(),
                                                chd_uri.clone(),
                                                buf.clone(),
                                            );
                                            let _ = library::attach_arcade_chd(
                                                &host.root,
                                                &game.hash,
                                                chd_name,
                                                r,
                                                cancelled,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        if is_new {
                            push_live_game(game);
                        }
                    }
                    Err(_) => failed += 1,
                }
            }
        }
    }

    let summary = if added_count == 0 && skipped == 0 && failed == 0 {
        "未在所选文件夹发现受支持的游戏文件".to_owned()
    } else if cancelled() {
        format!("已取消扫描：此前已入库 {added_count} 款，跳过 {skipped} 款")
    } else {
        format!(
            "文件夹扫描完成：新增 {added_count} 款，已在库 {skipped} 款，跳过/不支持 {failed} 项"
        )
    };
    Ok(Change::Report(summary))
}

fn pick_bios(host: &Arc<Host>, folder: bool) -> Result<Change, String> {
    if !folder {
        let mut env = host.vm.attach_current_thread().map_err(|e| e.to_string())?;
        let activity = host.activity.as_obj();
        let res = (|| {
            let name_obj = env
                .call_method(
                    activity,
                    "pickNes",
                    "(Z)Ljava/lang/String;",
                    &[JValue::Bool(0)],
                )
                .and_then(|v| v.l())
                .map_err(|_| "无法打开文件选择器".to_owned())?;
            if name_obj.is_null() {
                return Ok(Change::Message("已取消导入 BIOS"));
            }
            let jname = JString::from(name_obj);
            let name = String::from(env.get_string(&jname).map_err(|_| "无法读取文件名")?);
            let stream = open_picked_reader(&mut env, activity)?;
            match library::import_bios_file(&host.root, &name, stream)? {
                Some(canonical) => {
                    let en = host.is_english.load(Ordering::Acquire);
                    let (ok_req, total_req, summary) =
                        library::android_bios_summary_i18n(&host.root, en);
                    let rows = library::inspect_android_bios_i18n(&host.root, en);
                    Ok(Change::Bios {
                        summary,
                        ok_req,
                        total_req,
                        rows,
                        report: if en {
                            format!("Imported firmware {canonical}")
                        } else {
                            format!("已导入固件 {canonical}")
                        },
                    })
                }
                None => Err(format!(
                    "未识别为受支持的 BIOS 文件（如 scph5501.bin / bios7.bin / sega_101.bin / pcfx.rom / neogeo.zip）：{name}"
                )),
            }
        })();
        let _ = env.exception_clear();
        let _ = env.call_method(activity, "closeNes", "()V", &[]);
        let _ = env.exception_clear();
        return res;
    }

    let Some(entries) = list_tree_entries(host)? else {
        return Ok(Change::Message("已取消扫描 BIOS"));
    };
    let buf = new_shared_transfer_buf(host)?;
    let mut imported = Vec::new();
    let mut errors = Vec::new();
    for (rel_dir, name, uri) in entries {
        if host.cancel.load(Ordering::Acquire) || host.destroyed.load(Ordering::Acquire) {
            break;
        }
        let in_ps2_dir = rel_dir
            .trim()
            .replace('\\', "/")
            .to_ascii_lowercase()
            .ends_with("pcsx2/bios");
        if !library::is_known_bios_filename(&name) && !in_ps2_dir {
            continue;
        }
        let reader = LazySource::uri(host.clone(), uri, buf.clone());
        match library::import_bios_in_dir(&host.root, &rel_dir, &name, reader) {
            Ok(Some(canonical)) => imported.push(canonical),
            Ok(None) => {}
            Err(e) => errors.push(e),
        }
    }
    let en = host.is_english.load(Ordering::Acquire);
    let (ok_req, total_req, summary) = library::android_bios_summary_i18n(&host.root, en);
    let rows = library::inspect_android_bios_i18n(&host.root, en);
    let msg = if imported.is_empty() && errors.is_empty() {
        if en {
            "No supported BIOS / firmware files found in folder"
        } else {
            "未在文件夹中发现受支持的 BIOS / 固件文件"
        }
        .to_owned()
    } else if errors.is_empty() {
        if en {
            format!("BIOS scan done: imported {} ({})", imported.len(), imported.join(", "))
        } else {
            format!("BIOS 扫描完成：已导入 {} 项（{}）", imported.len(), imported.join("、"))
        }
    } else if en {
        format!(
            "Imported {} BIOS, {} failed verification: {}",
            imported.len(),
            errors.len(),
            errors[0]
        )
    } else {
        format!(
            "BIOS 导入 {} 项，{} 项校验失败：{}",
            imported.len(),
            errors.len(),
            errors[0]
        )
    };
    Ok(Change::Bios {
        summary,
        ok_req,
        total_req,
        rows,
        report: msg,
    })
}

fn pick(host: &Arc<Host>, cover: Option<(usize, String, String)>) -> Result<Change, String> {
    let mut env = host.vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity = host.activity.as_obj();
    let result = (|| {
        let name = env
            .call_method(
                activity,
                "pickNes",
                "(Z)Ljava/lang/String;",
                &[JValue::Bool(cover.is_some() as u8)],
            )
            .and_then(|v| v.l())
            .map_err(|_| "无法打开文件，请检查读取权限")?;
        if name.is_null() {
            return Ok(Change::Message("已取消导入"));
        }
        let name = JString::from(name);
        let name = String::from(env.get_string(&name).map_err(|_| "无法读取文件名")?);
        let stream = open_picked_reader(&mut env, activity)?;
        if let Some((index, platform, hash)) = cover {
            return library::set_cover(&host.root, &platform, &hash, stream)
                .map(|pixels| Change::Cover(index, cover_pixels(pixels)));
        }
        if name.to_ascii_lowercase().ends_with(".cue")
            || name.to_ascii_lowercase().ends_with(".m3u")
        {
            return Err("多文件 .cue/.m3u 光盘请使用“扫描文件夹导入”以一并读取音轨文件".into());
        }
        let (game, added) = library::import(&host.root, &name, stream, || {
            host.cancel.load(Ordering::Acquire) || host.destroyed.load(Ordering::Acquire)
        })?;
        Ok(if added {
            Change::Added(game)
        } else {
            Change::Message("游戏已在库中，未重复导入")
        })
    })();
    let _ = env.exception_clear();
    let _ = env.call_method(activity, "closeNes", "()V", &[]);
    let _ = env.exception_clear();
    result
}
