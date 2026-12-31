//! 启动前云同步校验、冲突决策、WebDAV/本地备份恢复、局域网配对与动态心跳主循环。

use super::*;
use retrobox_sync::sync;

fn warmup_detail(done: u32, total: u32, seconds: u64, en: bool) -> (i32, String) {
    let elapsed = format!("{:02}:{:02}", seconds / 60, seconds % 60);
    if total > 0 && done <= total {
        let percent = u64::from(done) * 100 / u64::from(total);
        (
            percent as i32,
            format!("{done} / {total}    ·    {elapsed}"),
        )
    } else if en {
        (
            -1,
            format!("Large caches can take several minutes    ·    {elapsed}"),
        )
    } else {
        (-1, format!("大型缓存可能需要十几分钟    ·    {elapsed}"))
    }
}

#[test]
fn wiiu_warmup_uses_stage_counts_and_elapsed_time() {
    assert_eq!(
        warmup_detail(6500, 10000, 632, false),
        (65, "6500 / 10000    ·    10:32".into())
    );
    assert_eq!(warmup_detail(0, 0, 632, true).0, -1);
    assert_eq!(warmup_detail(8, 7, 632, false).0, -1);
    assert_eq!(warmup_detail(u32::MAX - 1, u32::MAX, 2, true).0, 99);
}

fn format_last_seen(unix_s: u64, en: bool) -> String {
    if unix_s == 0 {
        return if en { "Just paired".into() } else { "刚刚配对".into() };
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let delta = now.saturating_sub(unix_s);
    if delta < 45 {
        if en { "Just now".into() } else { "刚刚".into() }
    } else if delta < 3_600 {
        let m = (delta / 60).max(1);
        if en { format!("{m}m ago") } else { format!("{m} 分钟前") }
    } else if delta < 86_400 {
        let h = (delta / 3_600).max(1);
        if en { format!("{h}h ago") } else { format!("{h} 小时前") }
    } else {
        let d = (delta / 86_400).max(1);
        if en { format!("{d}d ago") } else { format!("{d} 天前") }
    }
}

fn format_paired_device_item(st: &pairing::PairedDeviceStatus, en: bool) -> PairedDeviceItem {
    let status_text = if st.online {
        match st.rtt_ms {
            Some(ms) => if en { format!("Online · {ms} ms") } else { format!("在线 · {ms} ms") },
            None => if en { "Online".into() } else { "在线".into() },
        }
    } else if en {
        "Offline".into()
    } else {
        "离线".into()
    };
    let ip_part = if st.record.last_ip.is_empty() {
        if en { "LAN".into() } else { "局域网".into() }
    } else {
        st.record.last_ip.clone()
    };
    let detail_text = format!(
        "{ip_part} · {} {}",
        if en { "Last seen" } else { "活跃" },
        format_last_seen(st.record.last_seen_unix_s, en)
    );
    PairedDeviceItem {
        device_id: st.record.device_id.clone().into(),
        device_name: st.record.device_name.clone().into(),
        platform: st.record.platform.clone().into(),
        last_ip: st.record.last_ip.clone().into(),
        role: st.record.role.clone().into(),
        status_text: status_text.into(),
        detail_text: detail_text.into(),
        online: st.online,
        rtt_ms: st.rtt_ms.map(|v| v as i32).unwrap_or(-1),
    }
}

#[doc(hidden)]
pub fn format_backup_row_with_title(
    b: &sync::BackupEntry,
    title: Option<&str>,
    en: bool,
) -> SyncBackupItem {
    let time = chrono::DateTime::from_timestamp_micros(retrobox_domain::save::save_micros(
        b.updated_at,
    ) as i64)
    .map(|dt| {
        dt.with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    })
    .unwrap_or_default();
    let kb = (b.size_bytes / 1024).max(1);
    let display = title.filter(|t| !t.trim().is_empty()).unwrap_or(&b.game_id);
    let slot_label = if b.slot == retrobox_domain::save::NATIVE_SAVE_SLOT {
        if en {
            "Native save".to_owned()
        } else {
            "原生存档".to_owned()
        }
    } else if b.slot == retrobox_domain::save::AUTO_SLOT {
        if en {
            "Auto save".to_owned()
        } else {
            "自动存档".to_owned()
        }
    } else if en {
        format!("Slot {:02}", b.slot + 1)
    } else {
        format!("槽位 {:02}", b.slot + 1)
    };
    SyncBackupItem {
        file_name: b.file_name.clone().into(),
        label: format!("{display} · {slot_label}").into(),
        detail: format!("{time} · {kb} KB").into(),
    }
}

pub(crate) fn refresh_backups_into_ui(
    ui: &AppWindow,
    engine: &Arc<Mutex<Engine>>,
    library: &Arc<Mutex<GameLibrary>>,
) {
    let weak = ui.as_weak();
    let en = ui.get_is_english();
    let engine = Arc::clone(engine);
    let library = Arc::clone(library);
    submit(Task::Backups, move || {
        let titles: std::collections::HashMap<String, String> = library
            .lock()
            .unwrap()
            .entries()
            .iter()
            .map(|e| (e.id.clone(), e.title.clone()))
            .collect();
        let items: Vec<SyncBackupItem> = engine
            .lock()
            .unwrap()
            .list_backups()
            .into_iter()
            .take(12)
            .map(|b| {
                let title = titles.get(&b.game_id).map(String::as_str);
                format_backup_row_with_title(&b, title, en)
            })
            .collect();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_sync_backups(ModelRc::new(VecModel::from(items)));
        });
    });
}

/// 进程累计 CPU 时间（秒）——Unix 用 `getrusage(RUSAGE_SELF)`，Windows 用 `GetProcessTimes`。

pub(crate) struct PendingLaunch {
    source: ui_io::LaunchSource,
    slot: i32,
    sync_slot: u32,
    game_id: String,
    engine: Engine,
}

pub(crate) type PendingLaunchSlot = Arc<Mutex<Option<PendingLaunch>>>;


fn map_sync_error_code(err: &sync::SyncError) -> &'static str {
    match err {
        sync::SyncError::Unauthorized => "auth",
        sync::SyncError::Crypto(_) => "decrypt",
        sync::SyncError::Network(_) => "network",
        sync::SyncError::Changed => "changed",
        sync::SyncError::Io(_) => "failed",
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn launch_game_with_sync_check(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    session: &ui_io::Session,
    prefs: &SharedPrefs,
    store: &credentials::NativeCredentialStore,
    root: &Path,
    pending_launch: &PendingLaunchSlot,
    source: ui_io::LaunchSource,
    slot: i32,
) {
    let snapshot = prefs.lock().unwrap().clone();
    let is_webdav = snapshot.sync_mode == "webdav" || env::var_os("RETROBOX_WEBDAV_URL").is_some();
    if !is_webdav {
        session.launch(ui, &runtime.borrow(), source, slot);
        return;
    }
    let en = ui.get_is_english();
    let store_bg = store.clone();
    let root_bg = root.to_path_buf();
    let precheck: ui_io::PreLaunchSyncHook = Box::new(move |game_id, target_slot| {
        let Ok(_guard) = crate::prefs::cloud_gate() else {
            return ui_io::PreLaunchSyncResult::Proceed(Some(
                if en { "Cloud busy — launched locally" } else { "云同步正在进行，已使用本地存档启动" }.into()
            ));
        };
        let provider = match build_sync_provider(&root_bg, &snapshot, &store_bg) {
            Ok(p) => p,
            Err(_) => {
                return ui_io::PreLaunchSyncResult::Proceed(Some(
                    if en {
                        "Cloud sync unconfigured — launched locally"
                    } else {
                        "云同步未配置完整，已使用本地存档启动"
                    }
                    .into(),
                ));
            }
        };
        let sync_eng = Engine::new(provider);
        match retrobox_save::sync_latest(&sync_eng, game_id, target_slot) {
            Ok(SyncStatus::Conflict) => ui_io::PreLaunchSyncResult::Conflict(sync_eng),
            Ok(SyncStatus::Synced) | Ok(SyncStatus::LocalOnly) => {
                ui_io::PreLaunchSyncResult::Proceed(None)
            }
            Ok(SyncStatus::Syncing) | Ok(SyncStatus::Failed) => {
                ui_io::PreLaunchSyncResult::Proceed(None)
            }
            Err(sync::SyncError::Network(_)) => ui_io::PreLaunchSyncResult::Proceed(Some(
                if en {
                    "Cloud offline — launched with local save"
                } else {
                    "云端离线，已使用本地存档启动"
                }
                .into(),
            )),
            Err(_) => ui_io::PreLaunchSyncResult::Proceed(Some(
                if en {
                    "Cloud save unavailable — launched with local save"
                } else {
                    "云同步暂不可用，已使用本地存档启动"
                }
                .into(),
            )),
        }
    });
    let pending_on_conflict = Arc::clone(pending_launch);
    session.launch_with_precheck(
        ui,
        &runtime.borrow(),
        source,
        slot,
        Some(precheck),
        Box::new(move |ui, eng, game_id, source, slot, sync_slot| {
            *pending_on_conflict.lock().unwrap() = Some(PendingLaunch {
                source,
                slot,
                sync_slot,
                game_id,
                engine: eng,
            });
            ui.set_sync_status("conflict".into());
        }),
    );
}


pub(super) fn bind_sync_and_pairing(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    engine: &Arc<Mutex<Engine>>,
    store: &credentials::NativeCredentialStore,
    root: &Path,
    prefs: &SharedPrefs,
    pairing_deadline: &Arc<Mutex<Option<std::time::Instant>>>,
    session: &ui_io::Session,
    pending_launch: &PendingLaunchSlot,
) {
    let pending_slot_engine = Arc::new(Mutex::new(None::<Engine>));
    let sync_slot = {
        let weak = ui.as_weak();
        let runtime = runtime.clone();
        let store = store.clone();
        let root = root.to_path_buf();
        let prefs = Arc::clone(prefs);
        let session_sync = session.clone();
        let pending = Arc::clone(&pending_slot_engine);
        move |decision: Option<ConflictChoice>| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_sync_status() == "syncing" {
                return;
            }
            let (Some(id), platform, supports_save_state) = ({
                let rt = runtime.borrow();
                if rt.is_lan_match() {
                    ui.set_sync_status("disabled".into());
                    return;
                }
                (
                    rt.active_game_id.clone(),
                    rt.platform.clone(),
                    rt.supports_save_state(),
                )
            }) else {
                ui.set_sync_status("no-game".into());
                return;
            };
            let use_scoped = !supports_save_state && retrobox_save::uses_scoped_save_dir(&platform);
            let slot = if use_scoped {
                retrobox_domain::save::NATIVE_SAVE_SLOT
            } else {
                ui.get_slot() as u32
            };
            ui.set_sync_status(status_name(SyncStatus::Syncing));
            let prefs_snapshot = prefs.lock().unwrap().clone();
            let (weak, store, root, pending, session_sync) = (
                weak.clone(),
                store.clone(),
                root.clone(),
                pending.clone(),
                session_sync.clone(),
            );
            submit(Task::SyncSlot, move || {
                let result = (|| {
                    if decision.is_none() && use_scoped {
                        if let Some((rom_path, hint)) =
                            ui_io::resolve_active_scoped_target(&session_sync.library, &id, &platform)
                        {
                            let platform_save_dir =
                                ui_io::core_save_dir_for(&session_sync.sram_dir, &platform);
                            retrobox_save::flush_disk_scoped_save_to_engine(
                                &session_sync.engine.lock().unwrap(),
                                &platform_save_dir,
                                &platform,
                                &rom_path,
                                hint.as_deref(),
                                &id,
                                ui_io::scoped_core_id(&platform),
                            )
                            .map_err(|_| "failed")?;
                        }
                    }
                    let engine = if decision.is_some() {
                        pending.lock().unwrap().take().ok_or("changed")?
                    } else {
                        *pending.lock().unwrap() = None;
                        let provider = build_sync_provider(&root, &prefs_snapshot, &store)?;
                        Engine::new(provider)
                    };
                    let status = retrobox_save::sync_latest(&engine, &id, slot)
                        .map_err(|err| map_sync_error_code(&err))?;
                    if status == SyncStatus::Conflict {
                        *pending.lock().unwrap() = Some(engine);
                    }
                    Ok::<_, &'static str>(status.as_str())
                })()
                .unwrap_or_else(|err| err);
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_sync_status(result.into());
                    if result == "synced" {
                        refresh_backups_into_ui(&ui, &session_sync.engine, &session_sync.library);
                    }
                });
            });
        }
    };
    ui.on_dismiss_conflict({
        let pending_launch = Arc::clone(pending_launch);
        let pending_slot = Arc::clone(&pending_slot_engine);
        move || {
            *pending_launch.lock().unwrap() = None;
            *pending_slot.lock().unwrap() = None;
        }
    });
    let sync_now = sync_slot.clone();
    ui.on_sync_now(move || sync_now(None));
    ui.on_resolve_conflict({
        let weak = ui.as_weak();
        let pending_launch = Arc::clone(pending_launch);
        let pending_slot = Arc::clone(&pending_slot_engine);
        let session = session.clone();
        move |choice| {
            let conflict_choice = if choice == "local" {
                ConflictChoice::KeepLocal
            } else {
                ConflictChoice::UseRemote
            };
            if let Some(pending) = pending_launch.lock().unwrap().take() {
                let Some(ui) = weak.upgrade() else { return };
                ui.set_sync_status(status_name(SyncStatus::Syncing));
                let weak_done = weak.clone();
                let session_done = session.clone();
                submit(Task::Resolve, move || {
                    let res = retrobox_save::sync_latest(
                        &pending.engine,
                        &pending.game_id,
                        pending.sync_slot,
                    )
                    .map(|s| s.as_str())
                    .map_err(|err| map_sync_error_code(&err));
                    match res {
                        Ok(status) => {
                            let session_launch = session_done.clone();
                            let source = pending.source;
                            let slot = pending.slot;
                            session_done.io.run(
                                || (),
                                move |ui, rt, ()| {
                                    ui.set_sync_status(status.into());
                                    session_launch.launch(ui, &rt.borrow(), source, slot);
                                },
                            );
                        }
                        Err(err) => {
                            let _ = weak_done.upgrade_in_event_loop(move |ui| {
                                ui.set_sync_status(err.into());
                            });
                        }
                    }
                });
                return;
            }
            if pending_slot.lock().unwrap().is_none() {
                if let Some(ui) = weak.upgrade() {
                    ui.set_sync_status("idle".into());
                    ui.set_toast(
                        if ui.get_is_english() {
                            "No active conflict to resolve; launch the game to resolve"
                        } else {
                            "当前无可决策的单槽冲突，请启动对应游戏处理冲突"
                        }
                        .into(),
                    );
                }
                return;
            }
            sync_slot(Some(conflict_choice));
        }
    });

    ui.on_toggle_sync_mode({
        let weak = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let next = if ui.get_sync_mode() == "webdav" {
                "local"
            } else {
                "webdav"
            };
            ui.set_sync_mode(next.into());
            ui.set_webdav(next == "webdav" || env::var_os("RETROBOX_WEBDAV_URL").is_some());
            let mut guard = prefs.lock().unwrap();
            guard.sync_mode = next.to_owned();
            guard.save_async(root.clone());
        }
    });

    ui.on_choose_local_sync_dir({
        let weak = ui.as_weak();
        let engine = Arc::clone(engine);
        let library_local = Arc::clone(&session.library);
        let sram_dir = session.sram_dir.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let title = if ui.get_is_english() {
                "Select Local Sync Folder"
            } else {
                "选择本机同步根目录"
            };
            let initial = prefs.lock().unwrap().local_sync_dir.clone();
            let engine = Arc::clone(&engine);
            let library_local = Arc::clone(&library_local);
            let sram_dir = sram_dir.clone();
            let prefs = Arc::clone(&prefs);
            let root = root.clone();
            pick_folder_async(&ui, initial.as_deref(), title, move |ui, dir| {
                {
                    let mut guard = prefs.lock().unwrap();
                    guard.local_sync_dir = Some(dir.clone());
                    guard.save_async(root.clone());
                }
                ui.set_local_sync_dir(dir.to_string_lossy().into_owned().into());
                let engine = Arc::clone(&engine);
                let library_local = Arc::clone(&library_local);
                let sram_dir = sram_dir.clone();
                let weak = ui.as_weak();
                submit(Task::LocalDir, move || {
                    match LocalFolderProvider::new(&dir) {
                        Ok(provider) => {
                            *engine.lock().unwrap() =
                                Engine::new(Box::new(provider.with_nes_battery(sram_dir)));
                            let _ = weak.upgrade_in_event_loop(move |ui| {
                                refresh_backups_into_ui(&ui, &engine, &library_local);
                                ui.set_toast(
                                    if ui.get_is_english() {
                                        "Local sync directory updated"
                                    } else {
                                        "已更新本机同步根目录"
                                    }
                                    .into(),
                                );
                            });
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            let _ = weak.upgrade_in_event_loop(move |ui| show_load_error(&ui, &msg));
                        }
                    }
                });
            });
        }
    });

    ui.on_save_webdav_config({
        let weak = ui.as_weak();
        let store = store.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |url, user, password, passphrase| {
            let Some(ui) = weak.upgrade() else { return };
            if matches!(ui.get_sync_status().as_str(), "syncing" | "conflict")
                || matches!(
                    ui.get_pairing_status().as_str(),
                    "waiting" | "joining" | "rotating"
                )
            {
                ui.set_toast(
                    if ui.get_is_english() {
                        "Finish syncing or pairing first"
                    } else {
                        "请先完成同步或配对"
                    }
                    .into(),
                );
                return;
            }
            let url = url.trim().to_owned();
            let user = user.trim().to_owned();
            if url.is_empty() {
                ui.set_toast(if ui.get_is_english() { "Enter WebDAV URL" } else { "请输入 WebDAV HTTPS 地址" }.into());
                return;
            }
            let prefs = Arc::clone(&prefs);
            let root = root.clone();
            let store = store.clone();
            let password = password.to_string();
            let passphrase = passphrase.to_string();
            let weak = ui.as_weak();
            submit(Task::SaveDav, move || {
                let result = (|| -> Result<(), String> {
                    let _guard = crate::prefs::cloud_gate()?;
                    crate::prefs::save_account(
                        &root, &prefs, &store, url, user, password, passphrase,
                    )
                })();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    if let Err(e) = result {
                        return show_load_error(&ui, &e);
                    }
                    ui.set_webdav_password("".into());
                    ui.set_sync_passphrase("".into());
                    ui.set_sync_mode("webdav".into());
                    ui.set_webdav(true);
                    ui.set_toast(if ui.get_is_english() {
                        "WebDAV settings saved"
                    } else {
                        "已保存 WebDAV 与密钥库配置"
                    }.into());
                });
            });
        }
    });

    ui.on_test_webdav({
        let weak = ui.as_weak();
        let store = store.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut snapshot = prefs.lock().unwrap().clone();
            let same_account = snapshot.webdav_url.trim_end_matches('/') == ui.get_webdav_url().trim().trim_end_matches('/')
                && snapshot.webdav_user == ui.get_webdav_user().trim();
            snapshot.sync_mode = "webdav".into();
            snapshot.webdav_url = ui.get_webdav_url().trim().to_owned();
            snapshot.webdav_user = ui.get_webdav_user().trim().to_owned();
            let pw_in = ui.get_webdav_password().to_string();
            let pp_in = ui.get_sync_passphrase().to_string();
            let store = store.clone();
            let root = root.clone();
            let weak = ui.as_weak();
            submit(Task::TestDav, move || {
                let res = (|| -> Result<(), String> {
                    let (pass, key) = crate::prefs::account_inputs(
                        &snapshot,
                        &store,
                        same_account,
                        pw_in,
                        pp_in,
                    )?;
                    let dav = WebDavProvider::new(
                        snapshot.local_sync_dir.as_deref().unwrap_or(&root),
                        &snapshot.webdav_url,
                        snapshot.webdav_user,
                        pass,
                        key,
                    )
                    .map_err(|e| e.to_string())?;
                    dav.test_connection().map_err(|e| e.to_string())
                })();
                let _ = weak.upgrade_in_event_loop(move |ui| match res {
                    Ok(()) => ui.set_toast(
                        if ui.get_is_english() {
                            "WebDAV connection succeeded"
                        } else {
                            "WebDAV 连接测试通过"
                        }
                        .into(),
                    ),
                    Err(e) => show_load_error(&ui, &e),
                });
            });
        }
    });

    ui.on_sync_all_saves({
        let weak = ui.as_weak();
        let engine = Arc::clone(engine);
        let library_all = Arc::clone(&session.library);
        let store = store.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_sync_status() == "syncing" {
                return;
            }
            ui.set_sync_status(status_name(SyncStatus::Syncing));
            let snapshot = prefs.lock().unwrap().clone();
            let (weak, engine, library_all, store, root) = (
                ui.as_weak(),
                Arc::clone(&engine),
                Arc::clone(&library_all),
                store.clone(),
                root.clone(),
            );
            submit(Task::SyncAll, move || {
                // Include devices with an empty save library. Never hold the catalog
                // lock across network requests or scan unrelated SRAM directories.
                let games: Vec<_> = library_all
                    .lock()
                    .unwrap()
                    .entries()
                    .iter()
                    .map(|e| {
                        (
                            e.id.clone(),
                            e.platform.clone(),
                            e.sha256.clone(),
                            e.path.clone(),
                        )
                    })
                    .collect();
                let mut slots: std::collections::BTreeSet<_> = engine
                    .lock()
                    .unwrap()
                    .list_local_slots()
                    .into_iter()
                    .map(|s| (s.game_id, s.slot))
                    .collect();
                let mut ok = 0usize;
                let mut failed = 0usize;
                for (id, platform, hash, path) in games {
                    if retrobox_save::uses_scoped_save_dir(&platform) {
                        let hint =
                            retrobox_library::catalog::extract_scoped_title_id(&path, &platform);
                        let dir = ui_io::core_save_dir_for(&root.join("sram"), &platform);
                        let key = (id.clone(), retrobox_domain::save::NATIVE_SAVE_SLOT);
                        if retrobox_save::flush_disk_scoped_save_to_engine(
                            &engine.lock().unwrap(),
                            &dir,
                            &platform,
                            &path,
                            hint.as_deref(),
                            &id,
                            ui_io::scoped_core_id(&platform),
                        )
                        .is_err()
                        {
                            slots.remove(&key);
                            failed += 1;
                        } else {
                            slots.insert(key);
                        }
                    } else if sync::battery::battery_game_id(&platform, &hash).as_deref()
                        == Some(&id)
                    {
                        slots.insert((id.clone(), sync::battery::BATTERY_SLOT));
                    }
                    if !matches!(platform.as_str(), "psv" | "wiiu" | "java" | "flash") {
                        slots.extend(retrobox_save::ALL_SLOTS.map(|slot| (id.clone(), slot)));
                    }
                }
                match build_sync_provider(&root, &snapshot, &store) {
                    Ok(provider) => {
                        let sync_eng = Engine::new(provider);
                        for (id, slot) in slots {
                            match retrobox_save::sync_latest(&sync_eng, &id, slot) {
                                Ok(SyncStatus::Synced) => ok += 1,
                                Ok(SyncStatus::LocalOnly) => {}
                                Err(
                                    sync::SyncError::Network(_) | sync::SyncError::Unauthorized,
                                ) => {
                                    failed += 1;
                                    break;
                                }
                                _ => failed += 1,
                            }
                        }
                    }
                    Err(_) => failed += 1,
                }
                let status_str = if failed > 0 {
                    "failed"
                } else if ok == 0 {
                    "idle"
                } else {
                    "synced"
                };
                let summary_en = format!("{ok} synced · {failed} failed");
                let summary_zh = format!("同步成功 {ok} 项，失败 {failed} 项");
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_sync_status(status_str.into());
                    let en = ui.get_is_english();
                    ui.set_batch_sync_summary(if en { summary_en } else { summary_zh }.into());
                    refresh_backups_into_ui(&ui, &engine, &library_all);
                });
            });
        }
    });

    ui.on_restore_backup({
        let weak = ui.as_weak();
        let engine = Arc::clone(engine);
        let session_restore = session.clone();
        move |file_name| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_busy() { return; }
            ui.set_busy(true);
            let engine = Arc::clone(&engine);
            let session_restore = session_restore.clone();
            let file_name = file_name.to_string();
            let weak = ui.as_weak();
            submit(Task::Restore, move || {
                let res = engine.lock().unwrap().restore_backup(&file_name);
                let res = res.map_err(|e| e.to_string()).and_then(|artifact| {
                    if artifact.slot == retrobox_domain::save::NATIVE_SAVE_SLOT
                        && retrobox_save::uses_scoped_save_dir(&artifact.platform)
                    {
                        if let Some((rom_path, hint)) = ui_io::resolve_active_scoped_target(
                            &session_restore.library,
                            &artifact.game_id,
                            &artifact.platform,
                        ) {
                            let platform_save_dir = ui_io::core_save_dir_for(
                                &session_restore.sram_dir,
                                &artifact.platform,
                            );
                            retrobox_save::restore_scoped_save_dir(
                                &platform_save_dir,
                                &rom_path,
                                hint.as_deref(),
                                &artifact,
                            ).map_err(|e| format!("原生槽位已恢复，写入游戏目录失败 {e}"))?;
                        } else {
                            return Err("原生槽位已恢复，找不到对应游戏目录".into());
                        }
                    }
                    Ok(artifact)
                });
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_busy(false);
                    refresh_backups_into_ui(&ui, &engine, &session_restore.library);
                    match res {
                        Ok(artifact) => {
                            let msg = if artifact.slot == retrobox_domain::save::NATIVE_SAVE_SLOT {
                                if ui.get_is_english() {
                                    "Restored native save backup".to_owned()
                                } else {
                                    "已恢复原生存档备份".to_owned()
                                }
                            } else if artifact.slot == retrobox_sync::sync::battery::BATTERY_SLOT {
                                if ui.get_is_english() {
                                    "Restored cartridge battery backup".to_owned()
                                } else {
                                    "已恢复电池存档备份".to_owned()
                                }
                            } else if artifact.slot == retrobox_domain::save::AUTO_SLOT {
                                if ui.get_is_english() { "Restored auto save".to_owned() }
                                else { "已恢复自动存档".to_owned() }
                            } else if ui.get_is_english() {
                                format!("Restored backup to Slot {:02}", artifact.slot + 1)
                            } else {
                                format!("已恢复备份至槽位 {:02}", artifact.slot + 1)
                            };
                            ui.set_toast(msg.into());
                        }
                        Err(e) => show_load_error(&ui, &e),
                    }
                });
            });
        }
    });

    let presence_server: Arc<Mutex<Option<pairing::PresenceServer>>> =
        Arc::new(Mutex::new(None));
    let local_peer_meta: Arc<Mutex<Option<pairing::PeerMeta>>> = Arc::new(Mutex::new(None));
    let refresh_paired = {
        let weak = ui.as_weak();
        let store = store.clone();
        let root = root.to_path_buf();
        let presence_server = Arc::clone(&presence_server);
        let local_peer_meta = Arc::clone(&local_peer_meta);
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_paired_devices_probing(true);
            }
            let weak = weak.clone();
            let store = store.clone();
            let root = root.clone();
            let presence_server = Arc::clone(&presence_server);
            let local_peer_meta = Arc::clone(&local_peer_meta);
            submit(Task::PairedDevices, move || {
                let mut meta_guard = local_peer_meta.lock().unwrap();
                let mut srv_guard = presence_server.lock().unwrap();
                let active_key = store.get(pairing::KEY).ok().flatten();
                if srv_guard.is_none() {
                    let seed = pairing::ensure_local_identity(
                        &root,
                        &pairing::default_device_name(),
                        pairing::current_platform_tag(),
                        pairing::PRESENCE_PORT,
                    );
                    if let Some(srv) = pairing::PresenceServer::start(
                        seed.clone(),
                        active_key.clone(),
                        pairing::PRESENCE_PORT,
                    ) {
                        *meta_guard = Some(pairing::PeerMeta {
                            presence_port: srv.port(),
                            ..seed
                        });
                        *srv_guard = Some(srv);
                    } else {
                        *meta_guard = Some(seed);
                    }
                } else if let Some(srv) = srv_guard.as_ref() {
                    srv.update_key(active_key.clone());
                }
                let local_id = meta_guard
                    .as_ref()
                    .map(|m| m.device_id.clone())
                    .unwrap_or_default();
                drop(srv_guard);
                drop(meta_guard);

                let mut records = pairing::load_paired_devices(&root);
                let statuses = pairing::probe_paired_devices(
                    &local_id,
                    active_key.as_deref(),
                    &mut records,
                    Duration::from_millis(380),
                );
                if statuses.iter().any(|s| s.online) {
                    let _ = pairing::save_paired_devices(&root, &records);
                }
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    let en = ui.get_is_english();
                    let items: Vec<PairedDeviceItem> = statuses
                        .iter()
                        .map(|s| format_paired_device_item(s, en))
                        .collect();
                    let current_sel = ui.get_selected_paired_device_id().to_string();
                    let keep_sel = items.iter().any(|i| i.device_id.as_str() == current_sel);
                    if !keep_sel {
                        let next_sel = items
                            .first()
                            .map(|i| i.device_id.clone())
                            .unwrap_or_default();
                        ui.set_selected_paired_device_id(next_sel);
                    }
                    ui.set_paired_devices(ModelRc::new(VecModel::from(items)));
                    ui.set_paired_devices_probing(false);
                });
            });
        }
    };
    refresh_paired();
    ui.on_refresh_paired_devices({
        let refresh_paired = refresh_paired.clone();
        move || refresh_paired()
    });
    ui.on_select_paired_device({
        let weak = ui.as_weak();
        move |device_id| {
            if let Some(ui) = weak.upgrade() {
                ui.set_selected_paired_device_id(device_id);
            }
        }
    });
    ui.on_remove_paired_device({
        let weak = ui.as_weak();
        let store = store.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        let presence_server = Arc::clone(&presence_server);
        let refresh_paired = refresh_paired.clone();
        move |device_id| {
            let Some(ui) = weak.upgrade() else { return };
            let target_id = device_id.to_string();
            if target_id.is_empty()
                || matches!(ui.get_pairing_status().as_str(), "waiting" | "joining" | "rotating")
                || matches!(ui.get_sync_status().as_str(), "syncing" | "conflict")
            {
                return;
            }
            ui.set_pairing_status("rotating".into());
            let store = store.clone();
            let weak = weak.clone();
            let snapshot = prefs.lock().unwrap().clone();
            let root = root.clone();
            let presence_server = Arc::clone(&presence_server);
            let refresh_paired = refresh_paired.clone();
            submit(Task::Rotate, move || {
                let result = (|| -> Result<(String, usize), String> {
                    let _guard = crate::prefs::cloud_gate()?;
                    let (removed, _remaining) = pairing::remove_paired_device(&root, &target_id)?;
                    let removed_name = removed
                        .as_ref()
                        .map(|d| d.device_name.clone())
                        .unwrap_or_else(|| target_id.clone());
                    let params = resolve_webdav_params(&root, &snapshot, &store)
                        .map_err(|_| "请检查 WebDAV 与密钥库配置后重试")?;
                    let rotated_saves = if let Some(p) = params.filter(|p| p.uses_pairing_key) {
                        WebDavProvider::rotate_pairing_key(
                            &store, &p.local_root, &p.url, p.username, p.password,
                        )?
                    } else if sync::rotation_pending(&store)? {
                        return Err("请恢复原 WebDAV 配置并继续上次轮换".into());
                    } else if store.get(pairing::KEY)?.is_some() {
                        pairing::rotate_key(&store)?;
                        0
                    } else {
                        0
                    };
                    if let Some(srv) = presence_server.lock().unwrap().as_ref() {
                        srv.update_key(store.get(pairing::KEY).ok().flatten());
                    }
                    Ok((removed_name, rotated_saves))
                })();
                let paused = sync::rotation_pending(&store).unwrap_or(true);
                let _ = weak.upgrade_in_event_loop(move |ui| match result {
                    Ok((removed_name, count)) => {
                        ui.set_selected_paired_device_id("".into());
                        ui.set_pairing_status("rotated".into());
                        ui.set_toast(if ui.get_is_english() {
                            format!("Removed {removed_name} · key rotated ({count} cloud saves verified)")
                        } else {
                            format!("已移除「{removed_name}」并轮换密钥（已核验 {count} 份云存档）")
                        }.into());
                        refresh_paired();
                    }
                    Err(e) => {
                        ui.set_pairing_status(if paused { "rotation-pending" } else { "storage" }.into());
                        show_load_error(&ui, &e);
                        refresh_paired();
                    }
                });
            });
        }
    });

    ui.on_rotate_pairing_key({
        let weak = ui.as_weak();
        let store = store.clone();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        let presence_server = Arc::clone(&presence_server);
        let refresh_paired = refresh_paired.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if matches!(ui.get_pairing_status().as_str(), "waiting" | "joining" | "rotating")
                || matches!(ui.get_sync_status().as_str(), "syncing" | "conflict") {
                return;
            }
            ui.set_pairing_status("rotating".into());
            let store = store.clone();
            let weak = weak.clone();
            let snapshot = prefs.lock().unwrap().clone();
            let root = root.clone();
            let presence_server = Arc::clone(&presence_server);
            let refresh_paired = refresh_paired.clone();
            submit(Task::Rotate, move || {
                let result = (|| -> Result<usize, String> {
                    let _guard = crate::prefs::cloud_gate()?;
                    let params = resolve_webdav_params(&root, &snapshot, &store)
                        .map_err(|_| "请检查 WebDAV 与密钥库配置后重试")?;
                    let res = if let Some(p) = params.filter(|p| p.uses_pairing_key) {
                        WebDavProvider::rotate_pairing_key(
                            &store, &p.local_root, &p.url, p.username, p.password,
                        )
                    } else if sync::rotation_pending(&store)? {
                        Err("请恢复原 WebDAV 配置并继续上次轮换".into())
                    } else {
                        pairing::rotate_key(&store).map(|_| 0)
                    };
                    if res.is_ok() {
                        if let Some(srv) = presence_server.lock().unwrap().as_ref() {
                            srv.update_key(store.get(pairing::KEY).ok().flatten());
                        }
                    }
                    res
                })();
                let paused = sync::rotation_pending(&store).unwrap_or(true);
                let _ = weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(count) => {
                        ui.set_pairing_status("rotated".into());
                        ui.set_toast(if ui.get_is_english() {
                            format!("Pairing key rotated · {count} cloud saves verified")
                        } else {
                            format!("配对密钥已轮换，已验证 {count} 份云存档")
                        }.into());
                        refresh_paired();
                    }
                    Err(e) => {
                        ui.set_pairing_status(if paused { "rotation-pending" } else { "storage" }.into());
                        show_load_error(&ui, &e);
                    }
                });
            });
        }
    });

    ui.on_unpair_device({
        let weak = ui.as_weak();
        let store = store.clone();
        let root = root.to_path_buf();
        let presence_server = Arc::clone(&presence_server);
        let refresh_paired = refresh_paired.clone();
        move || {
            let store = store.clone();
            let weak = weak.clone();
            let root = root.clone();
            let presence_server = Arc::clone(&presence_server);
            let refresh_paired = refresh_paired.clone();
            submit(Task::Unpair, move || {
                let res = sync::rotation_pending(&store).and_then(|pending| {
                    if pending {
                        Err("请先完成密钥轮换".to_owned())
                    } else {
                        pairing::unpair(&store)?;
                        let _ = pairing::clear_paired_devices(&root);
                        if let Some(srv) = presence_server.lock().unwrap().as_ref() {
                            srv.update_key(None);
                        }
                        Ok(())
                    }
                });
                let _ = weak.upgrade_in_event_loop(move |ui| match res {
                    Ok(()) => {
                        ui.set_selected_paired_device_id("".into());
                        ui.set_pairing_status("unpaired".into());
                        ui.set_toast(
                            if ui.get_is_english() {
                                "Device unpaired"
                            } else {
                                "已解除本机配对"
                            }
                            .into(),
                        );
                        refresh_paired();
                    }
                    Err(e) => show_load_error(&ui, &e),
                });
            });
        }
    });

    let pairing_interfaces: Arc<Mutex<Vec<(String, std::net::Ipv4Addr)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let nic_refresh_in_flight = Arc::new(AtomicBool::new(false));
    let refresh_nics = {
        let weak = ui.as_weak();
        let nics = Arc::clone(&pairing_interfaces);
        let in_flight = Arc::clone(&nic_refresh_in_flight);
        move || {
            if in_flight
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return;
            }
            let weak = weak.clone();
            let nics = Arc::clone(&nics);
            let in_flight = Arc::clone(&in_flight);
            let _ = std::thread::Builder::new()
                .name("retrobox-pair-nics".into())
                .spawn(move || {
                    let list = crate::netplay_session::list_lan_ipv4_candidates();
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        let prev_ip = {
                            let guard = nics.lock().unwrap();
                            let idx = ui.get_pairing_iface_index();
                            if idx >= 0 {
                                guard.get(idx as usize).map(|(_, ip)| *ip)
                            } else {
                                None
                            }
                        };
                        let next_idx = prev_ip
                            .and_then(|ip| list.iter().position(|(_, cand)| *cand == ip))
                            .unwrap_or(0) as i32;
                        let labels: Vec<SharedString> =
                            list.iter().map(|(lbl, _)| SharedString::from(lbl)).collect();
                        *nics.lock().unwrap() = list;
                        ui.set_pairing_interfaces(ModelRc::new(VecModel::from(labels)));
                        ui.set_pairing_iface_index(next_idx);
                    });
                    in_flight.store(false, Ordering::Release);
                });
        }
    };
    refresh_nics();
    ui.on_refresh_pairing_interfaces({
        let weak = ui.as_weak();
        let refresh_nics = refresh_nics.clone();
        move || {
            if let Some(ui) = weak.upgrade() {
                if ui.get_pairing_status().as_str() == "waiting" {
                    ui.set_toast(
                        if ui.get_is_english() {
                            "Cancel the active pairing code before refreshing NICs"
                        } else {
                            "请先取消当前配对码再刷新网卡列表"
                        }
                        .into(),
                    );
                    return;
                }
            }
            refresh_nics();
        }
    });
    ui.on_cycle_pairing_iface({
        let weak = ui.as_weak();
        let nics = Arc::clone(&pairing_interfaces);
        move |delta| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_pairing_status().as_str() == "waiting" {
                ui.set_toast(
                    if ui.get_is_english() {
                        "Cancel the active pairing code before switching NIC"
                    } else {
                        "请先取消当前配对码再切换网卡"
                    }
                    .into(),
                );
                return;
            }
            let len = nics.lock().unwrap().len() as i32;
            if len > 0 {
                let next = (ui.get_pairing_iface_index() + delta).rem_euclid(len);
                ui.set_pairing_iface_index(next);
            }
        }
    });

    let cancel = Rc::new(RefCell::new(None::<Arc<AtomicBool>>));
    ui.on_cancel_pairing({
        let cancel = cancel.clone();
        move || {
            if let Some(flag) = cancel.borrow().as_ref() {
                flag.store(true, Ordering::Release);
            }
        }
    });
    let start_pairing = {
        let weak = ui.as_weak();
        let store = store.clone();
        let pairing_deadline = Arc::clone(pairing_deadline);
        let nics = Arc::clone(&pairing_interfaces);
        let root_buf = root.to_path_buf();
        let presence_server = Arc::clone(&presence_server);
        let local_peer_meta = Arc::clone(&local_peer_meta);
        let refresh_paired = refresh_paired.clone();
        move |peer: Option<(String, String)>| {
            let Some(ui) = weak.upgrade() else { return };
            if matches!(ui.get_pairing_status().as_str(), "waiting" | "joining") {
                return;
            }
            if let Some((ref address, ref code)) = peer {
                let valid_ip = address.trim().parse::<std::net::Ipv4Addr>().is_ok();
                let trimmed_code = code.trim();
                let valid_code =
                    trimmed_code.len() == 6 && trimmed_code.bytes().all(|b| b.is_ascii_digit());
                if !valid_ip || !valid_code {
                    ui.set_pairing_status("invalid".into());
                    ui.set_toast(
                        if ui.get_is_english() {
                            "Enter a valid LAN IPv4 and 6-digit code"
                        } else {
                            "请输入有效的局域网 IPv4 和 6 位数字配对码"
                        }
                        .into(),
                    );
                    return;
                }
            }
            if env::var_os("RETROBOX_SYNC_PASSWORD").is_some() {
                ui.set_pairing_status("override".into());
                return;
            }
            let selected_ip = if peer.is_none() {
                let guard = nics.lock().unwrap();
                let idx = ui.get_pairing_iface_index();
                if idx >= 0 {
                    guard.get(idx as usize).map(|(_, ip)| *ip)
                } else {
                    None
                }
            } else {
                None
            };
            let cancelled = Arc::new(AtomicBool::new(false));
            *cancel.borrow_mut() = Some(cancelled.clone());
            ui.set_pairing_status(if peer.is_none() { "waiting" } else { "joining" }.into());
            let (weak, store, pairing_deadline, root, presence_server, local_peer_meta, refresh_paired) = (
                weak.clone(),
                store.clone(),
                Arc::clone(&pairing_deadline),
                root_buf.clone(),
                Arc::clone(&presence_server),
                Arc::clone(&local_peer_meta),
                refresh_paired.clone(),
            );
            submit(Task::Pair, move || {
                let result = (|| {
                    if !store.is_native_keyring_available() || sync::rotation_pending(&store).unwrap_or(true) {
                        return Err("storage");
                    }
                    if cancelled.load(Ordering::Acquire) { return Err("cancelled"); }
                    let local_meta = {
                        let mut guard = local_peer_meta.lock().unwrap();
                        if let Some(ref existing) = *guard {
                            existing.clone()
                        } else {
                            let port = presence_server
                                .lock()
                                .unwrap()
                                .as_ref()
                                .map(|s| s.port())
                                .unwrap_or(pairing::PRESENCE_PORT);
                            let created = pairing::ensure_local_identity(
                                &root,
                                &pairing::default_device_name(),
                                pairing::current_platform_tag(),
                                port,
                            );
                            *guard = Some(created.clone());
                            created
                        }
                    };
                    let peer_rec = if let Some((address, code)) = peer {
                        pairing::join_with_meta(&address, &code, &store, &local_meta)?
                    } else {
                        let mut invite = match selected_ip {
                            Some(ip) => pairing::Invitation::bind_ip(ip)?,
                            None => pairing::Invitation::new()?,
                        };
                        invite.cancelled = cancelled;
                        let address = invite.address.clone();
                        let code = invite.code.clone();
                        *pairing_deadline.lock().unwrap() = Some(std::time::Instant::now() + Duration::from_secs(300));
                        weak.upgrade_in_event_loop(move |ui| {
                            ui.set_pairing_seconds_left(300);
                            ui.set_local_address(address.into());
                            ui.set_pairing_code(code.into());
                        }).map_err(|_| "cancelled")?;
                        invite.serve_with_meta(&store, &local_meta)?
                    };
                    if let Some(rec) = peer_rec {
                        let _ = pairing::upsert_paired_device(&root, rec);
                    }
                    if let Some(srv) = presence_server.lock().unwrap().as_ref() {
                        srv.update_key(store.get(pairing::KEY).ok().flatten());
                    }
                    Ok(())
                })();
                let paired_ok = result.is_ok();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    *pairing_deadline.lock().unwrap() = None;
                    ui.set_pairing_seconds_left(0);
                    ui.set_local_address("".into());
                    ui.set_pairing_code("".into());
                    ui.set_pairing_status(result.err().unwrap_or("paired").into());
                    if paired_ok {
                        refresh_paired();
                    }
                });
            });
        }
    };
    let create = start_pairing.clone();
    ui.on_create_pairing(move || create(None));
    ui.on_accept_pairing(move |address, code| {
        start_pairing(Some((address.to_string(), code.to_string())))
    });
}


fn arm_pace_timer(
    pace_timer: &Rc<slint::Timer>,
    display: &Rc<RefCell<graphics::Display>>,
    ui_handle: &slint::Weak<AppWindow>,
) {
    loop {
        let due = match display.try_borrow() {
            Ok(disp) => disp.next_paced_due(),
            Err(_) => return,
        };
        let Some(due) = due else {
            pace_timer.stop();
            return;
        };
        let now = std::time::Instant::now();
        if due <= now {
            if let (Some(ui), Ok(mut disp)) = (ui_handle.upgrade(), display.try_borrow_mut()) {
                if !disp.pump_paced_frame(&ui) {
                    return;
                }
            } else {
                return;
            }
            continue;
        }
        let delay = due.saturating_duration_since(now);
        let pt = Rc::clone(pace_timer);
        let disp = Rc::clone(display);
        let uh = ui_handle.clone();
        pace_timer.start(slint::TimerMode::SingleShot, delay, move || {
            if let (Some(ui), Ok(mut d)) = (uh.upgrade(), disp.try_borrow_mut()) {
                d.pump_paced_frame(&ui);
            }
            arm_pace_timer(&pt, &disp, &uh);
        });
        return;
    }
}

pub(super) fn start_main_loop(
    ui: &AppWindow,
    runtime: Rc<RefCell<Runtime>>,
    library: Arc<Mutex<GameLibrary>>,
    library_save_dirty: Arc<AtomicBool>,
    metadata_queue: MetadataQueue,
    session: ui_io::Session,
    io: ui_io::UiIo,
    display: Rc<RefCell<graphics::Display>>,
    pairing_deadline: Arc<Mutex<Option<std::time::Instant>>>,
    netplay: super::netplay::SharedNetplayUi,
) -> Rc<slint::Timer> {
    let timer = Rc::new(slint::Timer::default());
    let pace_timer = Rc::new(slint::Timer::default());
    let timer_weak = Rc::downgrade(&timer);
    let mut current_interval_ms = 16u64;
    let metadata_dirty_batches = Arc::new(AtomicU32::new(0));
    let runtime_wake_pending = Arc::new(AtomicBool::new(false));
    {
        let uh = ui.as_weak();
        let wake_flag = Arc::clone(&runtime_wake_pending);
        runtime.borrow_mut().set_frame_wakeup(Some(Arc::new(move || {
            if !wake_flag.swap(true, Ordering::AcqRel) {
                let flag = Arc::clone(&wake_flag);
                let _ = uh.upgrade_in_event_loop(move |ui| {
                    flag.store(false, Ordering::Release);
                    ui.invoke_flush_runtime();
                });
            }
        })));
    }
    {
        let uh = ui.as_weak();
        let rt_rc = Rc::clone(&runtime);
        let disp = Rc::clone(&display);
        let wake_flag = Arc::clone(&runtime_wake_pending);
        ui.on_flush_runtime(move || {
            wake_flag.store(false, Ordering::Release);
            let Some(ui) = uh.upgrade() else { return };
            let overlay_open = ui.get_pause_open() || ui.get_app_exit_confirm_open();
            let is_playing = ui.get_current_page() == "playing" && !ui.get_busy();
            if !is_playing {
                return;
            }
            let Ok(mut rt) = rt_rc.try_borrow_mut() else {
                return;
            };
            if !(rt.is_lan_match() || !overlay_open) {
                return;
            }
            if let Some(delivered) = rt.drain_delivered() {
                match delivered {
                    retrobox_emulator::runtime::DeliveredFrame::Rgba(rgba, w, h) => {
                        rt.pending_io_surface = None;
                        rt.pending_picture = Some((rgba, w, h));
                    }
                    retrobox_emulator::runtime::DeliveredFrame::NativeIOSurface {
                        surface_id,
                        width,
                        height,
                        lease,
                    } => {
                        rt.pending_picture = None;
                        rt.pending_io_surface = Some((surface_id, width, height, lease));
                    }
                    retrobox_emulator::runtime::DeliveredFrame::NativeAhb { .. } => {}
                }
                if let Ok(mut d) = disp.try_borrow_mut() {
                    d.update(&ui, &mut rt);
                }
            }
        });
    }
    {
        let uh = ui.as_weak();
        let disp = Rc::clone(&display);
        let pt = Rc::clone(&pace_timer);
        ui.on_flush_display(move || {
            if let (Some(ui), Ok(mut d)) = (uh.upgrade(), disp.try_borrow_mut()) {
                d.drain_and_show_enhanced(&ui);
            }
            arm_pace_timer(&pt, &disp, &uh);
        });
    }
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(16), {
        let ui_handle = ui.as_weak();
        let mut last_clock_at = std::time::Instant::now() - Duration::from_secs(2);
        let mut last_clock_text = SharedString::default();
        let mut last_pairing_at = std::time::Instant::now();
        let mut last_metadata_at = std::time::Instant::now();
        let mut last_auto_cycle_at = std::time::Instant::now();
        let mut last_toast = SharedString::default();
        let mut toast_shown = std::time::Instant::now();
        let mut last_error = SharedString::default();
        let mut error_shown = std::time::Instant::now();
        let mut perf_at = std::time::Instant::now();
        let mut perf_frames: Option<u64> = None;
        let mut perf_presented: Option<u64> = None;
        let mut perf_cpu = process_cpu_seconds();
        let mut last_warmup = None;
        let mut perf_shown = String::new();
        let mut perf_game_key: Option<String> = None;
        let mut perf_fps_window: VecDeque<f64> = VecDeque::with_capacity(PERF_HISTORY_LEN);
        let mut perf_samples: VecDeque<PerfSample> = VecDeque::from(vec![
            PerfSample {
                ratio: 0.0,
                interp_ratio: 0.0,
                tone: 0,
            };
            PERF_HISTORY_LEN
        ]);
        let perf_history_model = Rc::new(VecModel::from(
            perf_samples.iter().cloned().collect::<Vec<_>>(),
        ));
        ui.set_perf_history(ModelRc::from(perf_history_model.clone()));
        let metadata_active = Arc::new(AtomicBool::new(false));
        move || {
            if runtime.try_borrow().is_err() {
                return;
            }
            let ui = ui_handle.upgrade().unwrap();
            let cur_toast = ui.get_toast();
            if cur_toast != last_toast {
                last_toast = cur_toast;
                toast_shown = std::time::Instant::now();
            }
            if !last_toast.is_empty() && toast_shown.elapsed() > Duration::from_secs(4) {
                ui.set_toast("".into());
                last_toast = SharedString::default();
            }
            let cur_error = ui.get_load_error();
            if cur_error != last_error {
                last_error = cur_error;
                error_shown = std::time::Instant::now();
            }
            let error_sticky = ui.get_load_error_needs_setup();
            if !last_error.is_empty()
                && !error_sticky
                && error_shown.elapsed() > Duration::from_secs(10)
            {
                ui.set_load_error("".into());
                ui.set_load_error_needs_setup(false);
                last_error = SharedString::default();
            }
            let gamepad_known = ui.get_gamepad_connected();
            let capturing_pad = !ui.get_capturing_action().is_empty()
                && ui.get_capturing_target() == "pad";
            let clock_due = last_clock_at.elapsed() >= Duration::from_secs(1);
            if ui.get_current_page() != "playing"
                || ui.get_pause_open()
                || ui.get_pause_input_open()
                || ui.get_app_exit_confirm_open()
            {
                if gamepad_known || capturing_pad || clock_due {
                    let mut rt = runtime.borrow_mut();
                    if (ui.get_current_page() == "settings" || ui.get_pause_input_open())
                        && capturing_pad
                    {
                        if let Some(code) = rt.input.poll_captured_gamepad_button() {
                            drop(rt);
                            ui.invoke_capture_pad_button(code.into());
                        }
                    } else {
                        // 无已知设备时也要在时钟周期消费 Connected 事件。
                        let actions: Vec<&'static str> = rt.input.ui_gamepad_actions();
                        drop(rt);
                        for action in actions {
                            if super::should_suppress_startup_confirm(
                                ui.get_startup_confirm_guard(),
                                action,
                            ) {
                                continue;
                            }
                            ui.invoke_ui_action(action.into());
                        }
                    }
                }
            }
            let auto_cycle = *AUTO_CYCLE_ENABLED
                .get_or_init(|| std::env::var("RETROBOX_UI_AUTO_CYCLE").as_deref() == Ok("1"));
            if auto_cycle && last_auto_cycle_at.elapsed() >= Duration::from_secs(5) {
                last_auto_cycle_at = std::time::Instant::now();
                let next = match ui.get_current_page().as_str() {
                    "home" => "library",
                    "library" => "favorites",
                    "favorites" => "settings",
                    _ => "home",
                };
                eprintln!("[nav-timing] auto-cycle -> {next}");
                ui.invoke_navigate(next.into());
            }
            if clock_due {
                last_clock_at = std::time::Instant::now();
                let next_clock: SharedString = now_hhmm().into();
                if next_clock != last_clock_text {
                    last_clock_text = next_clock.clone();
                    ui.set_clock_text(next_clock);
                }
                if ui.get_current_page() != "playing" {
                    ui.set_now_unix(now_unix());
                }
                let mut rt = runtime.borrow_mut();
                ui.set_gamepad_connected(rt.input.has_gamepad());
                ui.set_gamepad_name(rt.input.gamepad_name().unwrap_or_default().into());
                if (ui.get_current_page() == "settings" && ui.get_settings_category() == 5)
                    || ui.get_pause_input_open()
                {
                    publish_connected_pads(&ui, &mut rt);
                }
                if ui.get_current_page() == "playing" {
                    let runtime_motion = retrobox_emulator::keymap::core_profile(&rt.platform)
                        .supports_motion
                        || rt.sensor_active_mask() != 0;
                    if ui.get_core_has_motion() != runtime_motion {
                        ui.set_core_has_motion(runtime_motion);
                    }
                }
            }
            if ui.get_pairing_status() == "waiting"
                && last_pairing_at.elapsed() >= Duration::from_millis(250)
            {
                last_pairing_at = std::time::Instant::now();
                if let Some(deadline) = *pairing_deadline.lock().unwrap() {
                    let left = deadline
                        .saturating_duration_since(std::time::Instant::now())
                        .as_secs() as i32;
                    if ui.get_pairing_seconds_left() != left {
                        ui.set_pairing_seconds_left(left);
                    }
                }
            }
            if last_metadata_at.elapsed() >= Duration::from_millis(190)
                && !metadata_active.load(Ordering::SeqCst)
                && !REFRESH_IN_FLIGHT.load(Ordering::SeqCst)
            {
                last_metadata_at = std::time::Instant::now();
                let results = metadata_queue.drain_batch(12);
                if !results.is_empty() {
                    let (library, active, dirty_flag, batch_counter, m_queue) = (
                        library.clone(),
                        metadata_active.clone(),
                        Arc::clone(&library_save_dirty),
                        Arc::clone(&metadata_dirty_batches),
                        metadata_queue.clone(),
                    );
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
                            let saved = if changes.is_empty() {
                                true
                            } else {
                                let count = batch_counter.fetch_add(1, Ordering::AcqRel) + 1;
                                if count >= 16 || !m_queue.has_pending() {
                                    batch_counter.store(0, Ordering::Release);
                                    dirty_flag.store(false, Ordering::Release);
                                    library.lock().unwrap().save().is_ok()
                                } else {
                                    dirty_flag.store(true, Ordering::Release);
                                    true
                                }
                            };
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
                } else if !metadata_queue.has_pending()
                    && library_save_dirty.swap(false, Ordering::AcqRel)
                {
                    metadata_dirty_batches.store(0, Ordering::Release);
                    let library = library.clone();
                    let active = metadata_active.clone();
                    active.store(true, Ordering::SeqCst);
                    io.run(
                        move || library.lock().unwrap().save().is_ok(),
                        move |ui, _, saved| {
                            active.store(false, Ordering::SeqCst);
                            if !saved {
                                show_load_error(ui, "封面索引保存失败 / Index write failed");
                            }
                        },
                    );
                }
            }
            let overlay_open = ui.get_pause_open() || ui.get_app_exit_confirm_open();
            let netplay_active = {
                let mut np = netplay.lock().unwrap();
                super::netplay::drive_netplay_main_loop(&ui, &runtime, &mut np, &io, overlay_open);
                np.coordinator.is_active()
            };
            let is_playing = ui.get_current_page() == "playing" && !ui.get_busy();
            let is_lan = runtime.borrow().is_lan_match();
            if is_playing && (is_lan || !overlay_open) {
                let mut rt = runtime.borrow_mut();
                rt.ensure_sim();
                if ui.get_current_game_platform() == "WIIU" {
                    let progress = rt.remote.as_ref().and_then(|r| r.warmup_progress());
                    if let Some(p) = progress.filter(|p| p.started.elapsed().as_secs() >= 1) {
                        let seconds = p.started.elapsed().as_secs();
                        let key = (p.started, p.stage, p.done, p.total, seconds, ui.get_is_english());
                        if last_warmup != Some(key) || ui.get_warmup_stage() < 0 {
                            last_warmup = Some(key);
                            let (percent, detail) =
                                warmup_detail(p.done, p.total, seconds, ui.get_is_english());
                            ui.set_warmup_stage(i32::from(p.stage));
                            ui.set_warmup_percent(percent);
                            ui.set_warmup_detail(detail.into());
                        }
                    } else if ui.get_warmup_stage() >= 0 {
                        ui.set_warmup_stage(-1);
                    }
                }
                let delivered = rt.tick_delivered().ok().flatten();
                let pause = rt.input.take_pause_request();
                match delivered {
                    Some(retrobox_emulator::runtime::DeliveredFrame::Rgba(rgba, w, h)) => {
                        rt.pending_io_surface = None;
                        rt.pending_picture = Some((rgba, w, h));
                    }
                    Some(retrobox_emulator::runtime::DeliveredFrame::NativeIOSurface {
                        surface_id,
                        width,
                        height,
                        lease,
                    }) => {
                        rt.pending_picture = None;
                        rt.pending_io_surface = Some((surface_id, width, height, lease));
                    }
                    Some(retrobox_emulator::runtime::DeliveredFrame::NativeAhb { .. }) => {}
                    None => {}
                }
                drop(rt);
                if pause && !overlay_open {
                    ui.invoke_toggle_pause();
                }
            }
            if ui.get_current_page() == "playing" && !ui.get_busy() {
                let worker_lost = {
                    let rt = runtime.borrow();
                    rt.take_worker_lost().map(|reason| {
                        (reason, rt.platform.clone(), rt.supports_save_state())
                    })
                };
                if let Some((reason, platform, can_save_state)) = worker_lost {
                    let display_name = platforms::display_for(&platform);
                    eprintln!("{display_name} worker stopped: {reason}");
                    let detail: String = reason
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(160)
                        .collect();
                    let en = ui.get_is_english();
                    session.leave(&ui, &runtime, false);
                    let msg = match (en, can_save_state, detail.is_empty()) {
                        (true, true, false) => format!(
                            "{display_name} core stopped unexpectedly ({detail}). Existing save states preserved."
                        ),
                        (true, true, true) => format!(
                            "{display_name} core became unresponsive or exited unexpectedly. Existing save states preserved."
                        ),
                        (true, false, false) => format!(
                            "{display_name} core stopped unexpectedly ({detail})."
                        ),
                        (true, false, true) => format!(
                            "{display_name} core became unresponsive or exited unexpectedly."
                        ),
                        (false, true, false) => format!(
                            "{display_name} 核心异常退出（{detail}），原有即时存档保留"
                        ),
                        (false, true, true) => format!(
                            "{display_name} 核心无响应或已意外退出，原有即时存档保留"
                        ),
                        (false, false, false) => format!(
                            "{display_name} 核心异常退出（{detail}）"
                        ),
                        (false, false, true) => format!(
                            "{display_name} 核心无响应或已意外退出"
                        ),
                    };
                    show_load_error(&ui, &msg);
                }
            }
            display.borrow_mut().update(&ui, &mut runtime.borrow_mut());
            let playing_unpaused = is_playing && (is_lan || !overlay_open);
            let active_ui = ui.get_gamepad_connected()
                || capturing_pad
                || ui.get_pairing_status() == "waiting"
                || !last_toast.is_empty()
                || (!last_error.is_empty() && !error_sticky)
                || metadata_active.load(Ordering::Acquire)
                || metadata_queue.has_pending()
                || library_save_dirty.load(Ordering::Acquire)
                || ui.get_scan_active()
                || netplay_active
                || auto_cycle;
            let (loop_interval_ms, continuous_vsync) = if playing_unpaused {
                let disp = display.borrow();
                // 新帧已由 `frame_wakeup` + `flush_display` + `pace_timer` 事件唤醒，主轮询稳守 16 ms 兜底输入与遥测。
                (compute_loop_interval_ms(true, 16, active_ui), disp.wants_continuous_vsync())
            } else {
                (compute_loop_interval_ms(false, 16, active_ui), false)
            };
            if playing_unpaused && continuous_vsync {
                if !pace_timer.running() {
                    arm_pace_timer(&pace_timer, &display, &ui_handle);
                }
            } else {
                pace_timer.stop();
            }
            if loop_interval_ms != current_interval_ms {
                current_interval_ms = loop_interval_ms;
                if let Some(t) = timer_weak.upgrade() {
                    t.set_interval(Duration::from_millis(loop_interval_ms));
                }
            }
            if runtime.borrow().core_lost()
                && ui.get_current_page() == "playing"
                && !ui.get_pause_open()
                && !ui.get_busy()
            {
                ui.set_state_message("core-lost".into());
                ui.invoke_toggle_pause();
            }
            let active_session_key = {
                let rt = runtime.borrow();
                rt.has_game()
                    .then(|| format!("{}:{}", rt.platform, rt.active_game_id.as_deref().unwrap_or("")))
            };
            let reset_perf_hud_state = ui.get_current_page() != "playing"
                || !ui.get_perf_enabled()
                || active_session_key.is_none()
                || (perf_game_key.is_some() && perf_game_key != active_session_key);
            if reset_perf_hud_state {
                if perf_game_key.is_some() || perf_frames.is_some() || !perf_fps_window.is_empty() {
                    perf_game_key = None;
                    perf_frames = None;
                    perf_presented = None;
                    perf_fps_window.clear();
                    perf_shown.clear();
                    for item in perf_samples.iter_mut() {
                        *item = PerfSample {
                            ratio: 0.0,
                            interp_ratio: 0.0,
                            tone: 0,
                        };
                    }
                    for (idx, item) in perf_samples.iter().enumerate() {
                        perf_history_model.set_row_data(idx, item.clone());
                    }
                    clear_perf_hud(&ui);
                }
                perf_at = std::time::Instant::now();
                perf_cpu = process_cpu_seconds() + runtime.borrow().worker_cpu_seconds();
            } else if ui.get_current_page() == "playing"
                && !ui.get_pause_open()
                && !ui.get_app_exit_confirm_open()
                && !ui.get_busy()
            {
                let en = ui.get_is_english();
                let now = std::time::Instant::now();
                let elapsed = now.duration_since(perf_at).as_secs_f64();
                let (frames, core_fps, speed, info, cpu_total) = {
                    let rt = runtime.borrow();
                    let info = display.borrow().perf_info(&rt, en);
                    let cpu_total = process_cpu_seconds() + rt.worker_cpu_seconds();
                    (info.direct_frames, rt.core_fps(), rt.speed().max(1), info, cpu_total)
                };
                if perf_game_key != active_session_key {
                    perf_game_key = active_session_key;
                }
                if info.render_res != "--" || ui.get_perf_render_res().as_str() != info.render_res {
                    ui.set_perf_render_res(info.render_res.clone().into());
                    ui.set_perf_upscale_res(info.upscale_res.clone().into());
                    ui.set_perf_sr_badge(info.sr_badge.clone().into());
                    ui.set_perf_sr_active(info.sr_active);
                    ui.set_perf_fg_active(info.fg_active);
                    ui.set_perf_renderer_badge(info.renderer_badge.clone().into());
                    ui.set_perf_speed_badge(format!("{speed}×").into());
                }
                if perf_frames.is_none() {
                    if ui.get_perf_fps_value().is_empty() {
                        ui.set_perf_fps_value("--".into());
                        ui.set_perf_fps_tone(0);
                        ui.set_perf_fps_meta("-- ms".into());
                        ui.set_perf_interp_value(if en { "Off" } else { "未开启" }.into());
                        ui.set_perf_interp_meta(
                            if info.fg_active {
                                format!("{}× · {:.0}Hz", info.interp_factor, info.display_max_hz)
                            } else if en {
                                "Sampling...".into()
                            } else {
                                "采样中...".into()
                            }
                            .into(),
                        );
                    }
                    perf_frames = Some(frames);
                    perf_presented = Some(info.presented_frames);
                    perf_at = now;
                    perf_cpu = cpu_total;
                } else if elapsed >= 0.35 {
                    let prev = perf_frames.unwrap_or(frames);
                    let prev_pres = perf_presented.unwrap_or(info.presented_frames);
                    let cpu_now = cpu_total;
                    let fps = frames.saturating_sub(prev) as f64 / elapsed;
                    let out_fps = info.presented_frames.saturating_sub(prev_pres) as f64 / elapsed;
                    let cpu = ((cpu_now - perf_cpu) / elapsed * 100.0).max(0.0);
                    let nominal = core_fps.unwrap_or(60.0).max(1.0);
                    let pct = fps / nominal * 100.0;
                    let tone = if fps < 0.5 {
                        0
                    } else if pct >= 94.0 {
                        1
                    } else if pct >= 76.0 {
                        2
                    } else {
                        3
                    };
                    let fps_text = if fps > 0.0 {
                        format!("{fps:.1}")
                    } else {
                        "--".to_owned()
                    };
                    let fps_meta = if fps > 0.0 {
                        let ms = 1000.0 / fps;
                        format!("{ms:.1} ms")
                    } else {
                        "-- ms".to_owned()
                    };
                    let (interp_val, interp_meta) = if info.fg_active {
                        let shown_interp = out_fps;
                        let fg_tag = if info.fg_badge.is_empty() {
                            if en { "FG" } else { "插帧" }
                        } else {
                            info.fg_badge.as_str()
                        };
                        (
                            format!("{shown_interp:.1}"),
                            format!(
                                "{}× {} · {:.0}Hz",
                                info.interp_factor, fg_tag, info.display_max_hz
                            ),
                        )
                    } else if info.fg_throttled {
                        (
                            if en { "Throttled" } else { "高负载降档" }.to_owned(),
                            if out_fps >= 1.0 {
                                if en {
                                    format!("{out_fps:.1} FPS · Budget")
                                } else {
                                    format!("{out_fps:.1} FPS · 预算保护")
                                }
                            } else if en {
                                "Budget cap".to_owned()
                            } else {
                                "预算保护降档".to_owned()
                            },
                        )
                    } else {
                        (
                            if en { "Off" } else { "未开启" }.to_owned(),
                            if en { "Beta · Not advised" } else { "Beta · 不建议开启" }.to_owned(),
                        )
                    };
                    let cpu_text = if info.thermal_throttled {
                        if en {
                            format!("CPU {cpu:.0}% · Warm")
                        } else {
                            format!("CPU {cpu:.0}% · 温控")
                        }
                    } else {
                        format!("CPU {cpu:.0}%")
                    };
                    if fps > 0.1 {
                        if perf_fps_window.len() >= PERF_HISTORY_LEN {
                            perf_fps_window.pop_front();
                        }
                        perf_fps_window.push_back(fps);
                    }
                    let chart_summary = if perf_fps_window.is_empty() {
                        String::new()
                    } else {
                        let min_v = perf_fps_window.iter().copied().fold(f64::INFINITY, f64::min);
                        let max_v = perf_fps_window.iter().copied().fold(0.0f64, f64::max);
                        let avg_v = perf_fps_window.iter().sum::<f64>() / perf_fps_window.len() as f64;
                        if en {
                            format!("Min {min_v:.0} · Avg {avg_v:.0} · Max {max_v:.0}")
                        } else {
                            format!("最低 {min_v:.0} · 均 {avg_v:.0} · 最高 {max_v:.0}")
                        }
                    };
                    let scale_ceil = if info.fg_active {
                        (nominal * (info.interp_factor.max(2) as f64) * 1.12).max(nominal * 2.15)
                    } else {
                        let max_seen = perf_fps_window.iter().copied().fold(nominal, f64::max);
                        (max_seen * 1.12).max(nominal * 1.38)
                    };
                    let target_ratio = (nominal / scale_ceil).clamp(0.15, 0.92) as f32;
                    let sample = PerfSample {
                        ratio: (fps / scale_ceil).clamp(0.0, 1.0) as f32,
                        interp_ratio: if info.fg_active {
                            (out_fps / scale_ceil).clamp(0.0, 1.0) as f32
                        } else {
                            0.0
                        },
                        tone,
                    };
                    if perf_samples.len() >= PERF_HISTORY_LEN {
                        perf_samples.pop_front();
                    }
                    perf_samples.push_back(sample);
                    for (idx, item) in perf_samples.iter().enumerate() {
                        perf_history_model.set_row_data(idx, item.clone());
                    }

                    ui.set_perf_fg_active(info.fg_active);
                    ui.set_perf_fps_tone(tone);
                    ui.set_perf_fps_value(fps_text.into());
                    ui.set_perf_fps_meta(fps_meta.into());
                    ui.set_perf_interp_value(interp_val.into());
                    ui.set_perf_interp_meta(interp_meta.into());
                    ui.set_perf_render_res(info.render_res.clone().into());
                    ui.set_perf_upscale_res(info.upscale_res.clone().into());
                    ui.set_perf_sr_badge(info.sr_badge.clone().into());
                    ui.set_perf_sr_active(info.sr_active);
                    ui.set_perf_cpu_text(cpu_text.into());
                    ui.set_perf_speed_badge(format!("{speed}×").into());
                    ui.set_perf_renderer_badge(info.renderer_badge.into());
                    ui.set_perf_chart_summary(chart_summary.into());
                    ui.set_perf_target_ratio(target_ratio);

                    let mut text = if fps > 0.0 {
                        format!("{fps:.1} FPS · {:.1} ms · {} · {}", 1000.0 / fps, info.render_res, info.upscale_res)
                    } else {
                        "0 FPS · -- ms".to_owned()
                    };
                    if info.fg_active {
                        text.push_str(&format!(" · FG {:.1}", out_fps));
                    }
                    if text != perf_shown {
                        perf_shown = text.clone();
                        ui.set_perf_text(text.into());
                    }
                    perf_frames = Some(frames);
                    perf_presented = Some(info.presented_frames);
                    perf_at = now;
                    perf_cpu = cpu_now;
                }
            } else {
                // 暂停、退出确认或繁忙态仅重新锚定采样窗口，不擦除历史柱状趋势图。
                perf_at = std::time::Instant::now();
                perf_frames = None;
                perf_presented = None;
                perf_cpu = process_cpu_seconds() + runtime.borrow().worker_cpu_seconds();
            }
        }
    });
    timer
}

