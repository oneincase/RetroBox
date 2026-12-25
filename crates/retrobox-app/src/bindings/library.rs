//! ROM 目录扫描、单文件直开、元数据补全与游戏库清理维护。

use super::*;

fn run_folder_scan(
    ui: &AppWindow,
    session: &ui_io::Session,
    metadata: &MetadataQueue,
    prefs: &SharedPrefs,
    root: &Path,
    path: PathBuf,
) {
    if ui.get_scan_active() {
        return;
    }
    {
        let mut guard = prefs.lock().unwrap();
        guard.add_rom_folder(path.clone());
        publish_rom_folders(ui, &guard.rom_folders);
        guard.save_async(root.to_path_buf());
    }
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
    let (weak, session, metadata) = (ui.as_weak(), session.clone(), metadata.clone());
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
            let snapshot = session.library.lock().unwrap().entries().to_vec();
            let plan = retrobox_library::catalog::ReconcilePlan::compute(
                &snapshot,
                std::slice::from_ref(&path),
            );
            let reconciled = {
                let mut guard = session.library.lock().unwrap();
                let n = guard.apply_reconcile_plan(plan);
                guard.save()?;
                n
            };
            if metadata.enabled() {
                let entries = session.library.lock().unwrap().entries().to_vec();
                for entry in entries {
                    metadata.enqueue(entry);
                }
            }
            Ok((added, skipped, reconciled))
        })();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_scan_active(false);
            let message = match result {
                Ok((added, skipped, reconciled)) => {
                    refresh_library(
                        &ui,
                        &session.library,
                        &session.engine,
                        &ui.get_library_query(),
                    );
                    if ui.get_is_english() {
                        if reconciled > 0 {
                            format!("Added {added} · Cleaned {reconciled} · Skipped {skipped}")
                        } else {
                            format!("Added {added} games · Skipped {skipped}")
                        }
                    } else if reconciled > 0 {
                        format!("扫描完成 · 新增 {added} 款 · 清理 {reconciled} 条 · 跳过 {skipped} 款")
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

pub(super) fn bind_library_actions(
    ui: &AppWindow,
    session: &ui_io::Session,
    metadata_queue: &MetadataQueue,
    prefs: &SharedPrefs,
    root: &Path,
) {
    ui.on_scan_library({
        let weak = ui.as_weak();
        let session = session.clone();
        let metadata = metadata_queue.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_scan_active() {
                return;
            }
            let Some(path) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            run_folder_scan(&ui, &session, &metadata, &prefs, &root, path);
        }
    });

    ui.on_rescan_rom_folder({
        let weak = ui.as_weak();
        let session = session.clone();
        let metadata = metadata_queue.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |folder| {
            if let Some(ui) = weak.upgrade() {
                run_folder_scan(
                    &ui,
                    &session,
                    &metadata,
                    &prefs,
                    &root,
                    PathBuf::from(folder.as_str()),
                );
            }
        }
    });

    ui.on_remove_rom_folder({
        let weak = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |folder| {
            if let Some(ui) = weak.upgrade() {
                let mut guard = prefs.lock().unwrap();
                guard.remove_rom_folder(Path::new(folder.as_str()));
                publish_rom_folders(&ui, &guard.rom_folders);
                guard.save_async(root.clone());
            }
        }
    });

    ui.on_cycle_cover_mode({
        let weak = ui.as_weak();
        let metadata = metadata_queue.clone();
        let library = Arc::clone(&session.library);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |delta| {
            const MODES: [&str; 3] = ["auto", "custom", "off"];
            let Some(ui) = weak.upgrade() else { return };
            let cur = ui.get_cover_mode();
            let pos = MODES.iter().position(|m| *m == cur.as_str()).unwrap_or(0) as i32;
            let next = MODES[(pos + delta).rem_euclid(MODES.len() as i32) as usize];
            ui.set_cover_mode(next.into());
            let custom_url = {
                let mut guard = prefs.lock().unwrap();
                guard.cover_mode = next.to_owned();
                guard.save_async(root.clone());
                guard.metadata_url.clone()
            };
            let metadata = metadata.clone();
            let library = Arc::clone(&library);
            let mode = next.to_owned();
            std::thread::spawn(move || {
                metadata.reconfigure(&mode, &custom_url, &credentials::default_store());
                if metadata.enabled() {
                    let missing: Vec<_> = library
                        .lock()
                        .unwrap()
                        .entries()
                        .iter()
                        .filter(|e| e.cover_path.is_none())
                        .cloned()
                        .collect();
                    for entry in missing {
                        metadata.enqueue(entry);
                    }
                }
            });
        }
    });

    ui.on_apply_metadata_config({
        let weak = ui.as_weak();
        let metadata = metadata_queue.clone();
        let library = Arc::clone(&session.library);
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |url, token| {
            let Some(ui) = weak.upgrade() else { return };
            let url = url.trim().to_owned();
            let token = token.trim().to_owned();
            {
                let mut guard = prefs.lock().unwrap();
                guard.cover_mode = "custom".into();
                guard.metadata_url = url.clone();
                guard.save_async(root.clone());
            }
            ui.set_cover_mode("custom".into());
            let metadata = metadata.clone();
            let library = Arc::clone(&library);
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                let store = credentials::default_store();
                if token.is_empty() {
                    let _ = store.delete(SECRET_METADATA_TOKEN);
                } else {
                    let _ = store.set(SECRET_METADATA_TOKEN, &token);
                }
                metadata.reconfigure("custom", &url, &store);
                let ok = metadata.enabled();
                if ok {
                    let missing: Vec<_> = library
                        .lock()
                        .unwrap()
                        .entries()
                        .iter()
                        .filter(|e| e.cover_path.is_none())
                        .cloned()
                        .collect();
                    for entry in missing {
                        metadata.enqueue(entry);
                    }
                }
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_toast(
                        if ok {
                            if ui.get_is_english() {
                                "Metadata service configured"
                            } else {
                                "已应用自定义元数据服务"
                            }
                        } else if ui.get_is_english() {
                            "Invalid metadata URL"
                        } else {
                            "元数据服务地址无效"
                        }
                        .into(),
                    );
                });
            });
        }
    });

    ui.on_fetch_missing_covers({
        let weak = ui.as_weak();
        let metadata = metadata_queue.clone();
        let library = Arc::clone(&session.library);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if !metadata.enabled() {
                ui.set_toast(
                    if ui.get_is_english() {
                        "Enable Auto or Custom metadata mode first"
                    } else {
                        "请先开启自动或自定义封面模式"
                    }
                    .into(),
                );
                return;
            }
            let metadata = metadata.clone();
            let library = Arc::clone(&library);
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                let entries: Vec<_> = library
                    .lock()
                    .unwrap()
                    .entries()
                    .iter()
                    .filter(|e| e.cover_path.is_none())
                    .cloned()
                    .collect();
                let count = entries.len();
                for entry in entries {
                    metadata.enqueue(entry);
                }
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_toast(
                        if ui.get_is_english() {
                            format!("Queued {count} games for cover lookup")
                        } else {
                            format!("已将 {count} 款缺失封面的游戏加入补全队列")
                        }
                        .into(),
                    );
                });
            });
        }
    });

    ui.on_clean_library({
        let session = session.clone();
        move || {
            let session_work = session.clone();
            let session_done = session.clone();
            session.io.clone().run(
                move || {
                    let mut guard = session_work.library.lock().unwrap();
                    let removed = guard.prune_missing() + guard.prune_bios_entries();
                    let saved = guard.save().is_ok();
                    (removed, saved)
                },
                move |ui, _, (removed, saved)| {
                    if saved {
                        refresh_library(
                            ui,
                            &session_done.library,
                            &session_done.engine,
                            &ui.get_library_query(),
                        );
                        ui.set_toast(
                            if ui.get_is_english() {
                                format!("Cleaned {removed} invalid entries")
                            } else {
                                format!("已清理 {removed} 条失效或误扫条目")
                            }
                            .into(),
                        );
                    } else {
                        show_load_error(ui, "库清理保存失败 / Library save failed");
                    }
                },
            );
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

    bind_grid(ui);
    ui.on_sort_library({
        let weak = ui.as_weak();
        let session = session.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                let next = (ui.get_sort_mode() + 1).rem_euclid(3);
                ui.set_sort_mode(next);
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
        let library = Arc::clone(&session.library);
        let engine = Arc::clone(&session.engine);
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
                            || REFRESH_IN_FLIGHT.load(Ordering::SeqCst)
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
}

