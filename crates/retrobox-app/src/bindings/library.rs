//! ROM 目录扫描、单文件直开、元数据补全与游戏库清理维护。

use super::*;

/// 无锁在后台扫描缺少有效封面的条目的内置图标（PSP/PSV/Wii U/Java），并写回库与持久化索引。
pub(super) fn backfill_embedded_covers(library: &Arc<Mutex<GameLibrary>>) -> Vec<(String, PathBuf)> {
    let (cache_dir, candidates) = {
        let guard = library.lock().unwrap();
        let cache_dir = guard.cache_dir();
        let candidates: Vec<(String, String, PathBuf, String)> = guard
            .metadata_candidates()
            .filter(|entry| {
                retrobox_library::cover_extract::supports_embedded_cover(&entry.platform)
                    && entry.cover_path.as_ref().is_none_or(|p| !p.exists())
            })
            .map(|entry| {
                (
                    entry.id.clone(),
                    entry.platform.clone(),
                    entry.path.clone(),
                    entry.sha256.clone(),
                )
            })
            .collect();
        (cache_dir, candidates)
    };
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut extracted = Vec::new();
    for (id, platform, path, sha) in candidates {
        if let Some(cover) = GameLibrary::extract_embedded_cover_to_cache(
            &cache_dir,
            &platform,
            &path,
            &sha,
        ) {
            extracted.push((id, cover));
        }
    }
    if !extracted.is_empty() {
        let mut guard = library.lock().unwrap();
        let changed = guard.apply_backfilled_covers(&extracted);
        extracted.retain(|(id, _)| !guard.cover_removed(id));
        if changed > 0 {
            let _ = guard.save();
        }
    }
    extracted
}

/// 后台逐张解码，限制已解码但尚未显示的封面数。窗口关闭时中止回投。
pub(super) fn publish_covers(weak: &slint::Weak<AppWindow>, covers: Vec<(String, PathBuf)>) {
    let (ack, received) = std::sync::mpsc::channel();
    for (index, (id, path)) in covers.into_iter().enumerate() {
        if index >= 4 && received.recv_timeout(std::time::Duration::from_secs(5)).is_err() {
            break;
        }
        let pixels = decode_cover_buffer(Some(&path));
        let bg = pixels.as_ref().map(|b| backdrop_cached(Some(&path), b));
        let ack = ack.clone();
        if weak.upgrade_in_event_loop(move |ui| {
            update_grid_cover_path(&id, path);
            apply_cover_update(&ui, &id, pixels, bg);
            let _ = ack.send(());
        }).is_err() {
            break;
        }
    }
}

fn format_panic_payload(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        (*msg).to_owned()
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg.clone()
    } else {
        "unknown panic".to_owned()
    }
}

#[cfg(test)]
mod panic_guard_tests {
    use super::format_panic_payload;
    use crate::bindings::should_suppress_startup_confirm;

    #[test]
    fn startup_confirm_guard_and_panic_payload_behave_as_expected() {
        assert!(should_suppress_startup_confirm(true, "confirm"));
        assert!(!should_suppress_startup_confirm(true, "down"));
        assert!(!should_suppress_startup_confirm(false, "confirm"));

        let s_ref: Box<dyn std::any::Any + Send> = Box::new("walkdir failed");
        assert_eq!(format_panic_payload(s_ref.as_ref()), "walkdir failed");

        let s_owned: Box<dyn std::any::Any + Send> = Box::new(String::from("permission panic"));
        assert_eq!(format_panic_payload(s_owned.as_ref()), "permission panic");

        let non_str: Box<dyn std::any::Any + Send> = Box::new(42i32);
        assert_eq!(format_panic_payload(non_str.as_ref()), "unknown panic");
    }
}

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
    let (weak, session, metadata, prefs, root, path_for_bg) = (
        ui.as_weak(),
        session.clone(),
        metadata.clone(),
        prefs.clone(),
        root.to_path_buf(),
        path.clone(),
    );
    std::thread::spawn(move || {
        let normalized_folder = crate::prefs::canonicalize_clean(&path_for_bg);
        let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || -> std::io::Result<_> {
                let (files, wiiu_addons) =
                    GameLibrary::try_collect_rom_paths_with_wiiu_addons(&path)?;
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
                let snapshot = {
                    let mut guard = session.library.lock().unwrap();
                    guard.replace_wiiu_addons_under(&path, wiiu_addons);
                    guard.entries().to_vec()
                };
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
                let _ = backfill_embedded_covers(&session.library);
                if metadata.enabled() {
                    let entries: Vec<_> = session.library.lock().unwrap()
                        .metadata_candidates().cloned().collect();
                    for entry in entries {
                        metadata.enqueue(entry);
                    }
                }
                Ok((normalized_folder, added, skipped, reconciled))
            },
        )) {
            Ok(inner) => inner,
            Err(payload) => {
                let detail = format_panic_payload(payload.as_ref());
                eprintln!("[RetroBox] ROM folder scan panicked: {detail}");
                Err(std::io::Error::other(format!(
                    "扫描过程发生内部异常：{detail}"
                )))
            }
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_scan_active(false);
            let message = match result {
                Ok((normalized_folder, added, skipped, reconciled)) => {
                    let mut guard = prefs.lock().unwrap();
                    guard.add_rom_folder_normalized(normalized_folder);
                    publish_rom_folders(&ui, &guard.rom_folders);
                    guard.save_async(root);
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
            let title = if ui.get_is_english() {
                "Select ROM Folder"
            } else {
                "选择存放游戏 ROM 的文件夹"
            };
            let session = session.clone();
            let metadata = metadata.clone();
            let prefs = Arc::clone(&prefs);
            let root = root.clone();
            pick_folder_async(&ui, None, title, move |ui, path| {
                if !ui.get_scan_active() {
                    run_folder_scan(ui, &session, &metadata, &prefs, &root, path);
                }
            });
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
            submit(Task::CoverMode, move || {
                metadata.reconfigure(&mode, &custom_url, &credentials::default_store());
                if metadata.enabled() {
                    let missing: Vec<_> = library
                        .lock()
                        .unwrap()
                        .metadata_candidates()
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
            submit(Task::Metadata, move || {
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
                        .metadata_candidates()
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
            let metadata_enabled = metadata.enabled();
            let metadata = metadata.clone();
            let library = Arc::clone(&library);
            let weak = ui.as_weak();
            submit(Task::Covers, move || {
                if !metadata_enabled {
                    let entries = library.lock().unwrap().entries().to_vec();
                    if !entries.iter().any(|e| {
                        retrobox_library::cover_extract::supports_embedded_cover(&e.platform)
                            && e.cover_path.as_ref().is_none_or(|p| !p.exists())
                    }) {
                        let _ = weak.upgrade_in_event_loop(|ui| ui.set_toast(
                            if ui.get_is_english() { "Enable Auto or Custom metadata mode first" }
                            else { "请先开启自动或自定义封面模式" }.into()
                        ));
                        return;
                    }
                }
                if let Err(err) = library.lock().unwrap().resume_cover_fetch() {
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        show_load_error(&ui, &format!("恢复封面补全失败 / Cover lookup failed: {err}"));
                    });
                    return;
                }
                // 先在本地无锁提取 Wii U / PSV / PSP / Java 内嵌封面（离线/关闭在线抓图也可用）
                let backfilled = backfill_embedded_covers(&library);
                let embedded_count = backfilled.len();
                publish_covers(&weak, backfilled);
                let queued_count = if metadata_enabled {
                    let entries: Vec<_> = library
                        .lock()
                        .unwrap()
                        .metadata_candidates()
                        .filter(|e| e.cover_path.as_ref().is_none_or(|p| !p.exists()))
                        .cloned()
                        .collect();
                    let n = entries.len();
                    for entry in entries {
                        metadata.enqueue(entry);
                    }
                    n
                } else {
                    0
                };
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    let msg = match (ui.get_is_english(), embedded_count, queued_count) {
                        (true, e, q) if e > 0 && q > 0 => {
                            format!("Extracted {e} built-in covers · Queued {q} for lookup")
                        }
                        (true, e, _) if e > 0 => format!("Extracted {e} built-in covers"),
                        (true, _, q) => format!("Queued {q} games for cover lookup"),
                        (false, e, q) if e > 0 && q > 0 => {
                            format!("已提取 {e} 份内置封面 · 另 {q} 款加入在线补全")
                        }
                        (false, e, _) if e > 0 => format!("已从游戏包提取 {e} 份内置封面"),
                        (false, _, q) => format!("已将 {q} 款缺失封面的游戏加入补全队列"),
                    };
                    ui.set_toast(msg.into());
                });
            });
        }
    });

    let remove_all = |covers: bool| {
        let queue = metadata_queue.clone();
        let weak = ui.as_weak();
        let session = session.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_busy() || ui.get_scan_active() {
                ui.set_toast(if ui.get_is_english() {
                    "Wait for the current operation to finish"
                } else {
                    "请等待当前操作完成后再移除"
                }.into());
                return;
            }
            ui.set_busy(true);
            let library = Arc::clone(&session.library);
            let done = session.clone();
            let queue = queue.clone();
            session.io.run(
                move || -> std::io::Result<_> {
                    let mut lib = library.lock().unwrap();
                    let count = if covers {
                        lib.remove_all_covers()?
                    } else {
                        lib.remove_all_games()?
                    };
                    queue.cancel_pending();
                    let cleaned = if covers { lib.clear_cover_files() } else { Ok(()) };
                    drop(lib);
                    crate::cover_cache::clear_cover_cache();
                    Ok((count, cleaned))
                },
                move |ui, _, result| {
                    ui.set_busy(false);
                    match result {
                        Ok((count, cleaned)) => {
                            ui.set_fallback_background(Default::default());
                            ui.set_detail(Default::default());
                            refresh_library(ui, &done.library, &done.engine, &ui.get_library_query());
                            let msg = match (ui.get_is_english(), covers) {
                                (true, true) => format!("Removed {count} covers"),
                                (true, false) => format!("Removed {count} games from library"),
                                (false, true) => format!("已移除 {count} 张封面"),
                                (false, false) => format!("已移除 {count} 款游戏"),
                            };
                            ui.set_toast(msg.into());
                            if let Err(err) = cleaned {
                                show_load_error(ui, &format!("封面已移除，缓存未清理完 / Cache cleanup incomplete: {err}"));
                            }
                        }
                        Err(err) => show_load_error(ui, &format!("移除失败 / Removal failed: {err}")),
                    }
                },
            );
        }
    };
    ui.on_remove_all_games(remove_all(false));
    ui.on_remove_all_covers(remove_all(true));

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
                            refresh_library_filter(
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
                refresh_library_filter(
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
                refresh_library_filter(&ui, &library, &engine, &ui.get_library_query());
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

