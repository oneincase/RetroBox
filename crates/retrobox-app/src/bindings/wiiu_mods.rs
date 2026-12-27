//! Wii U 汉化包 / Mod 管理弹层与详情页/暂停菜单状态绑定。
//!
//! 遵循 UI 线程纪律：所有磁盘扫描、压缩包窥视与 `AppPrefs` 落盘均在后台线程执行，
//! 完成后经 `UiIo` 回投 Slint 事件循环更新模型。

use super::*;
use crate::prefs::WiiuGameModPrefs;
use crate::ui_io::{
    active_wiiu_mounted_mod_ids, active_wiiu_mounted_mod_names, wiiu_mod_prefs_key,
};
use retrobox_emulator::wiiu_mods::{
    detect_mod_conflicts, discover_wiiu_mods, resolve_effective_enabled, WiiuModEntry,
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct WiiuModsUiState {
    scan_generation: u64,
    game_id: String,
    game_title: String,
    rom_path: PathBuf,
    mod_key: String,
    in_session: bool,
    discovered: Arc<Vec<WiiuModEntry>>,
    revision: Arc<std::sync::atomic::AtomicU64>,
}

type SharedModsState = Arc<Mutex<WiiuModsUiState>>;

/// 详情页打开 Wii U 游戏时在后台异步刷新 Mod 数量与启用摘要。
pub(super) fn refresh_detail_summary(
    ui: &AppWindow,
    session: &ui_io::Session,
    prefs: &SharedPrefs,
    game_id: &str,
) {
    let entry_opt = session
        .library
        .lock()
        .unwrap()
        .entries()
        .iter()
        .find(|e| e.id == game_id)
        .filter(|e| e.platform == "wiiu")
        .map(|e| (e.id.clone(), e.path.clone()));

    let Some((gid, rom_path)) = entry_opt else {
        ui.set_detail_wiiu_mods_count(0);
        ui.set_detail_wiiu_mods_enabled_count(0);
        ui.set_detail_wiiu_mods_summary("".into());
        return;
    };

    ui.set_detail_wiiu_mods_count(0);
    ui.set_detail_wiiu_mods_enabled_count(0);
    ui.set_detail_wiiu_mods_summary("".into());

    let prefs_bg = Arc::clone(prefs);
    let expected_gid = gid.clone();
    session.io.run(
        move || {
            let mod_key = wiiu_mod_prefs_key(&rom_path, &gid);
            let (saved_enabled, extra_paths) = {
                let guard = prefs_bg.lock().unwrap();
                let mp = guard
                    .wiiu_game_mods
                    .get(&mod_key)
                    .or_else(|| guard.wiiu_game_mods.get(&gid));
                (
                    mp.and_then(|p| p.enabled.clone()),
                    mp.map(|p| p.extra_paths.clone()).unwrap_or_default(),
                )
            };
            let discovered = discover_wiiu_mods(&rom_path, &extra_paths);
            let enabled_ids = resolve_effective_enabled(&discovered, saved_enabled.as_deref());
            (discovered, enabled_ids)
        },
        move |ui, _, (discovered, enabled_ids)| {
            if ui.get_detail().game_id.as_str() != expected_gid.as_str() {
                return;
            }
            apply_detail_summary(ui, &discovered, &enabled_ids);
        },
    );
}

fn apply_detail_summary(ui: &AppWindow, discovered: &[WiiuModEntry], enabled_ids: &[String]) {
    let en = ui.get_is_english();
    ui.set_detail_wiiu_mods_count(discovered.len() as i32);
    ui.set_detail_wiiu_mods_enabled_count(enabled_ids.len() as i32);
    let summary = format_detail_summary(en, discovered, enabled_ids);
    ui.set_detail_wiiu_mods_summary(summary.into());
}

fn format_detail_summary(en: bool, discovered: &[WiiuModEntry], enabled_ids: &[String]) -> String {
    if discovered.is_empty() {
        return String::new();
    }
    if enabled_ids.is_empty() {
        return if en {
            format!("Mods: OFF ({} available)", discovered.len())
        } else {
            format!("汉化/Mod: 未启用（检测到 {} 项）", discovered.len())
        };
    }
    let first_name = discovered
        .iter()
        .find(|m| m.id == enabled_ids[0])
        .map(|m| m.name.as_str())
        .unwrap_or("Mod");
    if enabled_ids.len() == 1 {
        if en {
            format!("Mod: {first_name}")
        } else {
            format!("汉化/Mod: {first_name}")
        }
    } else if en {
        format!("Mods: {first_name} (+{})", enabled_ids.len() - 1)
    } else {
        format!("汉化/Mod: {first_name} (+{})", enabled_ids.len() - 1)
    }
}

fn publish_overlay_state(
    ui: &AppWindow,
    state: &WiiuModsUiState,
    prefs: &SharedPrefs,
    keep_focus_id: Option<&str>,
) {
    let en = ui.get_is_english();
    let saved_enabled = {
        let guard = prefs.lock().unwrap();
        guard
            .wiiu_game_mods
            .get(&state.mod_key)
            .or_else(|| guard.wiiu_game_mods.get(&state.game_id))
            .and_then(|p| p.enabled.clone())
    };
    let enabled_ids = resolve_effective_enabled(&state.discovered, saved_enabled.as_deref());

    let active_ids: HashSet<String> = if state.in_session {
        active_wiiu_mounted_mod_ids().into_iter().collect()
    } else {
        HashSet::new()
    };

    // 排序：已启用的按优先级顺序排在前面，未启用的按原顺序排在后面
    let enabled_rank: HashMap<&str, usize> = enabled_ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let mut ordered: Vec<_> = state.discovered.iter().collect();
    ordered.sort_by_key(|m| {
        enabled_rank
            .get(m.id.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });
    let mut rows: Vec<WiiuModItem> = Vec::with_capacity(ordered.len());
    let mut touches_jpja = false;
    for m in &ordered {
        let rank = enabled_rank.get(m.id.as_str()).copied();
        let enabled = rank.is_some();
        if enabled && m.touches_jpja {
            touches_jpja = true;
        }
        let priority_label = match rank {
            Some(r) => format!("#{}", r + 1),
            None => String::new(),
        };
        let path_hint = m
            .source_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        rows.push(WiiuModItem {
            id: m.id.clone().into(),
            name: m.name.clone().into(),
            format_badge: m.format.badge(en).into(),
            summary: m.summary.clone().into(),
            path_hint: path_hint.into(),
            enabled,
            external: m.external,
            active_now: active_ids.contains(&m.id),
            priority_label: priority_label.into(),
            conflict_note: Default::default(),
        });
    }

    let jpja_hint = if touches_jpja {
        if en {
            "This pack overrides Japanese resources (JPja); keep Wii U Console Language on Japanese/default."
                .to_owned()
        } else {
            "提示：当前汉化包替换日版资源 (JPja)，建议保持 Cemu 主机语言为默认/日语。".to_owned()
        }
    } else {
        String::new()
    };

    let session_summary = if state.in_session {
        let mounted = active_wiiu_mounted_mod_names();
        if mounted.is_empty() {
            if en {
                "No mods mounted in current session · Changes apply on next launch".to_owned()
            } else {
                "当前会话未挂载 Mod · 勾选或排序修改将于重新进入游戏后生效".to_owned()
            }
        } else if en {
            format!(
                "Mounted in session ({}): {} · Changes apply on next launch",
                mounted.len(),
                mounted.join(", ")
            )
        } else {
            format!(
                "当前会话已挂载 {} 项：{} · 修改将于重新进入游戏后生效",
                mounted.len(),
                mounted.join("、")
            )
        }
    } else {
        String::new()
    };

    let new_idx = if let Some(target_id) = keep_focus_id {
        rows.iter()
            .position(|r| r.id.as_str() == target_id)
            .map(|i| i as i32)
            .unwrap_or(0)
    } else {
        let prev = ui.get_wiiu_mods_index();
        if rows.is_empty() {
            0
        } else {
            prev.clamp(0, rows.len() as i32 - 1)
        }
    };

    let model = ui.get_wiiu_mods();
    if model.row_count() == rows.len() {
        for (index, row) in rows.into_iter().enumerate() {
            if model.row_data(index).as_ref() != Some(&row) {
                model.set_row_data(index, row);
            }
        }
    } else {
        ui.set_wiiu_mods(ModelRc::new(VecModel::from(rows)));
    }
    ui.set_wiiu_mods_index(new_idx);
    ui.set_wiiu_mods_session_summary(session_summary.into());
    ui.set_wiiu_mods_conflict_summary(Default::default());
    ui.set_wiiu_mods_jpja_hint(jpja_hint.into());

    if ui.get_detail().game_id.as_str() == state.game_id.as_str() {
        apply_detail_summary(ui, &state.discovered, &enabled_ids);
    }
    use std::sync::atomic::Ordering;
    let revision = Arc::clone(&state.revision);
    let expected = revision.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if enabled_ids.len() < 2 {
        return;
    }
    let discovered = Arc::clone(&state.discovered);
    let weak = ui.as_weak();
    submit(Task::ModConflicts, move || {
        let conflicts = detect_mod_conflicts(&discovered, &enabled_ids);
        // 整理每个 Mod 的冲突提示
        let mut notes: HashMap<String, String> = HashMap::new();
        for c in &conflicts {
            for shadowed in &c.shadowed_ids {
                notes.entry(shadowed.clone()).or_insert_with(|| {
                    if en {
                        format!("Overridden by {} ({})", c.winner_name, c.relative_path)
                    } else {
                        format!(
                            "同名文件将被「{}」覆盖（{}）",
                            c.winner_name, c.relative_path
                        )
                    }
                });
            }
        }

        let conflict_summary = if conflicts.is_empty() {
            String::new()
        } else {
            let first = &conflicts[0];
            if en {
                format!(
                    "{} file override conflict(s): {} → {} wins (higher priority)",
                    conflicts.len(),
                    first.relative_path,
                    first.winner_name
                )
            } else {
                format!(
                    "检测到 {} 处同名文件覆盖（靠后项优先）：{} → 「{}」生效",
                    conflicts.len(),
                    first.relative_path,
                    first.winner_name
                )
            }
        };

        let _ = weak.upgrade_in_event_loop(move |ui| {
            if !ui.get_wiiu_mods_open()
                || ui.get_wiiu_mods_loading()
                || revision.load(Ordering::Relaxed) != expected
            {
                return;
            }
            ui.set_wiiu_mods_conflict_summary(conflict_summary.into());
            let model = ui.get_wiiu_mods();
            for i in 0..model.row_count() {
                if let Some(mut row) = model.row_data(i) {
                    if let Some(note) = notes.remove(row.id.as_str()) {
                        row.conflict_note = note.into();
                        model.set_row_data(i, row);
                    }
                }
            }
        });
    });
}

fn run_mod_scan_into_overlay(
    ui: &AppWindow,
    session: &ui_io::Session,
    prefs: &SharedPrefs,
    state: &SharedModsState,
    game_id: String,
    game_title: String,
    rom_path: PathBuf,
    in_session: bool,
) {
    let generation = {
        let mut st = state.lock().unwrap();
        st.scan_generation = st.scan_generation.wrapping_add(1);
        st.scan_generation
    };
    ui.set_wiiu_mods(ModelRc::default());
    ui.set_wiiu_mods_conflict_summary(Default::default());
    ui.set_wiiu_mods_session_summary(Default::default());
    ui.set_wiiu_mods_jpja_hint(Default::default());
    ui.set_wiiu_mods_index(0);
    ui.set_wiiu_mods_game_title(game_title.clone().into());
    ui.set_wiiu_mods_in_session(in_session);
    ui.set_wiiu_mods_loading(true);
    ui.set_wiiu_mods_open(true);

    let prefs_bg = Arc::clone(prefs);
    let state_done = Arc::clone(state);
    let prefs_done = Arc::clone(prefs);
    session.io.run(
        move || {
            let mod_key = wiiu_mod_prefs_key(&rom_path, &game_id);
            let extra_paths = {
                let guard = prefs_bg.lock().unwrap();
                guard
                    .wiiu_game_mods
                    .get(&mod_key)
                    .or_else(|| guard.wiiu_game_mods.get(&game_id))
                    .map(|p| p.extra_paths.clone())
                    .unwrap_or_default()
            };
            let discovered = discover_wiiu_mods(&rom_path, &extra_paths);
            (
                game_id, game_title, rom_path, mod_key, in_session, discovered,
            )
        },
        move |ui, _, (game_id, game_title, rom_path, mod_key, in_session, discovered)| {
            let mut st = state_done.lock().unwrap();
            if st.scan_generation != generation || !ui.get_wiiu_mods_open() {
                return;
            }
            {
                let mut guard = prefs_done.lock().unwrap();
                if !guard.wiiu_game_mods.contains_key(&mod_key) {
                    if let Some(legacy) = guard.wiiu_game_mods.get(&game_id).cloned() {
                        guard.wiiu_game_mods.insert(mod_key.clone(), legacy);
                    }
                }
            }
            st.game_id = game_id;
            st.game_title = game_title;
            st.rom_path = rom_path;
            st.mod_key = mod_key;
            st.in_session = in_session;
            st.discovered = Arc::new(discovered);
            ui.set_wiiu_mods_loading(false);
            publish_overlay_state(ui, &st, &prefs_done, None);
        },
    );
}

/// 装配 Wii U 汉化包 / Mod 管理弹层的全部回调。
pub(super) fn bind_wiiu_mods_actions(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    session: &ui_io::Session,
    prefs: &SharedPrefs,
    root: &Path,
) {
    let state: SharedModsState = Arc::new(Mutex::new(WiiuModsUiState::default()));

    // 打开 Mod 管理弹层（同时支持从游戏详情抽屉与运行中暂停菜单打开）
    ui.on_open_wiiu_mods({
        let weak = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let session = session.clone();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let in_session = ui.get_pause_open();
            let target_id = if in_session {
                runtime.borrow().active_game_id.clone().unwrap_or_default()
            } else {
                ui.get_detail().game_id.to_string()
            };
            let entry_opt = session
                .library
                .lock()
                .unwrap()
                .entries()
                .iter()
                .find(|e| e.id == target_id)
                .filter(|e| e.platform == "wiiu")
                .map(|e| (e.id.clone(), e.title.clone(), e.path.clone()));
            let Some((gid, title, rom_path)) = entry_opt else {
                return;
            };
            run_mod_scan_into_overlay(
                &ui, &session, &prefs, &state, gid, title, rom_path, in_session,
            );
        }
    });

    // 切换单个 Mod 开关
    ui.on_toggle_wiiu_mod({
        let weak = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let root = root.to_path_buf();
        move |mod_id| {
            let Some(ui) = weak.upgrade() else { return };
            let target = mod_id.to_string();
            let st = state.lock().unwrap();
            if ui.get_wiiu_mods_loading() || st.mod_key.is_empty() {
                return;
            }
            {
                let mut guard = prefs.lock().unwrap();
                let current_saved = guard
                    .wiiu_game_mods
                    .get(&st.mod_key)
                    .and_then(|p| p.enabled.clone());
                let mut effective =
                    resolve_effective_enabled(&st.discovered, current_saved.as_deref());
                if let Some(pos) = effective.iter().position(|id| id == &target) {
                    effective.remove(pos);
                } else if st.discovered.iter().any(|m| m.id == target) {
                    effective.push(target.clone());
                }
                let entry = guard
                    .wiiu_game_mods
                    .entry(st.mod_key.clone())
                    .or_insert_with(WiiuGameModPrefs::default);
                entry.enabled = Some(effective);
            }
            prefs.lock().unwrap().save_async(root.clone());
            publish_overlay_state(&ui, &st, &prefs, Some(&target));
        }
    });

    // 调整已启用 Mod 的覆盖优先级（delta < 0 上移，delta > 0 下移）
    ui.on_move_wiiu_mod({
        let weak = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let root = root.to_path_buf();
        move |mod_id, delta| {
            let Some(ui) = weak.upgrade() else { return };
            let target = mod_id.to_string();
            let st = state.lock().unwrap();
            if ui.get_wiiu_mods_loading() || st.mod_key.is_empty() {
                return;
            }
            let mut moved = false;
            {
                let mut guard = prefs.lock().unwrap();
                let current_saved = guard
                    .wiiu_game_mods
                    .get(&st.mod_key)
                    .and_then(|p| p.enabled.clone());
                let mut effective =
                    resolve_effective_enabled(&st.discovered, current_saved.as_deref());
                if let Some(pos) = effective.iter().position(|id| id == &target) {
                    let target_pos = if delta < 0 {
                        pos.saturating_sub(1)
                    } else {
                        (pos + 1).min(effective.len().saturating_sub(1))
                    };
                    if target_pos != pos {
                        effective.swap(pos, target_pos);
                        let entry = guard
                            .wiiu_game_mods
                            .entry(st.mod_key.clone())
                            .or_insert_with(WiiuGameModPrefs::default);
                        entry.enabled = Some(effective);
                        moved = true;
                    }
                }
            }
            if moved {
                prefs.lock().unwrap().save_async(root.clone());
                publish_overlay_state(&ui, &st, &prefs, Some(&target));
            }
        }
    });

    // 手动添加外部 Mod 目录
    ui.on_add_wiiu_mod_folder({
        let weak = ui.as_weak();
        let session = session.clone();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_wiiu_mods_loading() {
                return;
            }
            let title = if ui.get_is_english() {
                "Select Wii U Mod Folder"
            } else {
                "选择 Wii U Mod 文件夹"
            };
            let session = session.clone();
            let prefs = Arc::clone(&prefs);
            let state = Arc::clone(&state);
            let root = root.clone();
            pick_folder_async(&ui, None, title, move |ui, path| {
                if !ui.get_wiiu_mods_loading() {
                    add_external_mod_path(ui, &session, &prefs, &state, &root, path);
                }
            });
        }
    });

    // 手动添加外部 Mod .zip 压缩包
    ui.on_add_wiiu_mod_zip({
        let weak = ui.as_weak();
        let session = session.clone();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_wiiu_mods_loading() {
                return;
            }
            let title = if ui.get_is_english() {
                "Select Wii U Mod ZIP Archive"
            } else {
                "选择 Wii U Mod 压缩包"
            };
            let session = session.clone();
            let prefs = Arc::clone(&prefs);
            let state = Arc::clone(&state);
            let root = root.clone();
            pick_file_async(
                &ui,
                "ZIP Mod Archive",
                &["zip"],
                None,
                title,
                move |ui, path| {
                    if !ui.get_wiiu_mods_loading() {
                        add_external_mod_path(ui, &session, &prefs, &state, &root, path);
                    }
                },
            );
        }
    });

    // 移除用户手动添加的外部 Mod
    ui.on_remove_wiiu_mod_external({
        let weak = ui.as_weak();
        let session = session.clone();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let root = root.to_path_buf();
        move |mod_id| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_wiiu_mods_loading() {
                return;
            }
            let target = mod_id.to_string();
            let (gid, title, rom_path, in_session, mod_key, remove_source) = {
                let st = state.lock().unwrap();
                let src = st
                    .discovered
                    .iter()
                    .find(|m| m.id == target && m.external)
                    .map(|m| m.source_path.clone());
                (
                    st.game_id.clone(),
                    st.game_title.clone(),
                    st.rom_path.clone(),
                    st.in_session,
                    st.mod_key.clone(),
                    src,
                )
            };
            let Some(src_path) = remove_source else {
                return;
            };
            {
                let mut guard = prefs.lock().unwrap();
                if let Some(entry) = guard.wiiu_game_mods.get_mut(&mod_key) {
                    // 扫描时保留了用户选择的路径，只移除最具体的关联目录。
                    let matched = entry
                        .extra_paths
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| src_path.starts_with(p))
                        .max_by_key(|(_, p)| p.components().count())
                        .map(|(index, _)| index);
                    if let Some(index) = matched {
                        entry.extra_paths.remove(index);
                    }
                    if let Some(enabled) = &mut entry.enabled {
                        enabled.retain(|id| id != &target);
                    }
                }
            }
            prefs.lock().unwrap().save_async(root.clone());
            run_mod_scan_into_overlay(
                &ui, &session, &prefs, &state, gid, title, rom_path, in_session,
            );
        }
    });

    // 重新扫描当前游戏目录与外部路径
    ui.on_rescan_wiiu_mods({
        let weak = ui.as_weak();
        let session = session.clone();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_wiiu_mods_loading() {
                return;
            }
            let (gid, title, rom_path, in_session) = {
                let st = state.lock().unwrap();
                if st.game_id.is_empty() {
                    return;
                }
                (
                    st.game_id.clone(),
                    st.game_title.clone(),
                    st.rom_path.clone(),
                    st.in_session,
                )
            };
            run_mod_scan_into_overlay(
                &ui, &session, &prefs, &state, gid, title, rom_path, in_session,
            );
        }
    });
}

fn add_external_mod_path(
    ui: &AppWindow,
    session: &ui_io::Session,
    prefs: &SharedPrefs,
    state: &SharedModsState,
    root: &Path,
    path: PathBuf,
) {
    let (gid, title, rom_path, in_session, mod_key) = {
        let st = state.lock().unwrap();
        if st.mod_key.is_empty() {
            return;
        }
        (
            st.game_id.clone(),
            st.game_title.clone(),
            st.rom_path.clone(),
            st.in_session,
            st.mod_key.clone(),
        )
    };
    {
        let mut guard = prefs.lock().unwrap();
        let entry = guard
            .wiiu_game_mods
            .entry(mod_key)
            .or_insert_with(WiiuGameModPrefs::default);
        if !entry.extra_paths.contains(&path) {
            entry.extra_paths.push(path);
        }
    }
    prefs.lock().unwrap().save_async(root.to_path_buf());
    run_mod_scan_into_overlay(ui, session, prefs, state, gid, title, rom_path, in_session);
}
