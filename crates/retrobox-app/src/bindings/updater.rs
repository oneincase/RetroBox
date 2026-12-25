//! 软件内检查更新、校验下载与触发重启替换协调器。

use super::*;


#[derive(Default)]
pub(super) struct UpdaterCoordinator {
    in_flight: bool,
    available: Option<crate::updater::UpdateAvailable>,
    staged_package: Option<PathBuf>,
}

/// 切换界面语言时同步刷新已缓存的软件更新状态与双语更新日志。
pub(super) fn refresh_updater_language(ui: &AppWindow, state: &Arc<Mutex<UpdaterCoordinator>>) {
    let en = ui.get_is_english();
    let ui_state = ui.get_update_state().to_string();
    match ui_state.as_str() {
        "available" => {
            if let Ok(guard) = state.lock() {
                if let Some(avail) = &guard.available {
                    let v = &avail.manifest.version;
                    let note = if en {
                        avail.manifest.notes_en.trim()
                    } else {
                        avail.manifest.notes_zh.trim()
                    };
                    ui.set_update_notes(note.into());
                    ui.set_update_status_text(
                        if note.is_empty() {
                            if en {
                                format!("New release v{v} available")
                            } else {
                                format!("发现新版本 v{v}，可立即下载")
                            }
                        } else {
                            format!("v{v} · {note}")
                        }
                        .into(),
                    );
                }
            }
        }
        "ready" => {
            ui.set_update_status_text(
                if en {
                    "Verified SHA-256 · Ready to install and relaunch"
                } else {
                    "SHA-256 校验通过 · 点击安装重启即可升级"
                }
                .into(),
            );
        }
        "up-to-date" => {
            let cur = ui.get_update_latest_version();
            if !cur.is_empty() {
                ui.set_update_status_text(
                    if en {
                        format!("Already on latest version (v{cur})")
                    } else {
                        format!("已是最新版本 (v{cur})")
                    }
                    .into(),
                );
            }
        }
        _ => {}
    }
}

pub(super) fn bind_software_updater(
    ui: &AppWindow,
    runtime: &Rc<RefCell<Runtime>>,
    root: &Path,
    prefs: &Arc<Mutex<AppPrefs>>,
    state: Arc<Mutex<UpdaterCoordinator>>,
) {
    use std::sync::atomic::AtomicBool;
    let cancel = Arc::new(AtomicBool::new(false));

    ui.on_cancel_update_download({
        let ui_handle = ui.as_weak();
        let cancel = Arc::clone(&cancel);
        move || {
            cancel.store(true, Ordering::Release);
            if let Some(ui) = ui_handle.upgrade() {
                let en = ui.get_is_english();
                ui.set_update_status_text(
                    if en {
                        "Cancelling download..."
                    } else {
                        "正在取消下载..."
                    }
                    .into(),
                );
            }
        }
    });

    ui.on_skip_update_version({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let ver = ui.get_update_latest_version().to_string();
            if ver.trim().is_empty() {
                return;
            }
            {
                let mut g = prefs.lock().unwrap();
                g.skipped_update_version = ver.clone();
                g.save_async(root.clone());
            }
            if let Ok(mut s) = state.lock() {
                if !s.in_flight {
                    s.available = None;
                    s.staged_package = None;
                }
            }
            let en = ui.get_is_english();
            ui.set_update_skipped_version(ver.clone().into());
            ui.set_update_state("idle".into());
            ui.set_update_progress(0);
            ui.set_update_latest_version("".into());
            ui.set_update_notes("".into());
            ui.set_update_status_text(
                if en {
                    format!("Skipped v{ver}; press Check anytime to inspect manually")
                } else {
                    format!("已跳过 v{ver}；随时点击“检查更新”可重新拉取")
                }
                .into(),
            );
        }
    });

    ui.on_toggle_auto_check_updates({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let next = !ui.get_update_auto_check();
            ui.set_update_auto_check(next);
            let mut g = prefs.lock().unwrap();
            g.auto_check_updates = next;
            g.save_async(root.clone());
        }
    });

    ui.on_save_update_mirror({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let root = root.to_path_buf();
        move |raw_url| {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let trimmed = raw_url.trim().to_owned();
            let en = ui.get_is_english();
            let allow_http = env::var("RETROBOX_UPDATE_ALLOW_HTTP").as_deref() == Ok("1");
            if !trimmed.is_empty() {
                if let Err(err) = crate::updater::validate_transport_url(&trimmed, allow_http) {
                    ui.set_update_state("error".into());
                    ui.set_update_status_text(
                        if en {
                            format!("Invalid mirror URL: {err}")
                        } else {
                            format!("镜像地址无效：{err}")
                        }
                        .into(),
                    );
                    return;
                }
            }
            ui.set_update_mirror_url(trimmed.clone().into());
            {
                let mut g = prefs.lock().unwrap();
                g.update_mirror_url = trimmed.clone();
                g.save_async(root.clone());
            }
            ui.set_update_status_text(
                if trimmed.is_empty() {
                    if en {
                        "Using official GitHub Releases mirror"
                    } else {
                        "已恢复默认 GitHub Releases 官方更新源"
                    }
                } else if en {
                    "Saved custom HTTPS update mirror"
                } else {
                    "已保存自定义 HTTPS 更新镜像源"
                }
                .into(),
            );
        }
    });

    ui.on_cycle_update_channel({
        let ui_handle = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let root = root.to_path_buf();
        move |_delta| {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let current = crate::updater::UpdateChannel::parse(ui.get_update_channel().as_str());
            let next = current.toggle();
            ui.set_update_channel(next.as_str().into());
            if let Ok(mut s) = state.lock() {
                if !s.in_flight {
                    s.available = None;
                    s.staged_package = None;
                    ui.set_update_state("idle".into());
                    ui.set_update_status_text("".into());
                    ui.set_update_progress(0);
                    ui.set_update_latest_version("".into());
                }
            }
            let mut guard = prefs.lock().unwrap();
            guard.update_channel = next.as_str().to_owned();
            guard.save_async(root.clone());
        }
    });

    ui.on_check_or_apply_update({
        let ui_handle = ui.as_weak();
        let runtime = Rc::clone(runtime);
        let prefs = Arc::clone(prefs);
        let state = Arc::clone(&state);
        let cancel = Arc::clone(&cancel);
        let root = root.to_path_buf();
        move || {
            let Some(ui) = ui_handle.upgrade() else {
                return;
            };
            let en = ui.get_is_english();
            let ui_state = ui.get_update_state().to_string();

            if ui_state == "ready" {
                if runtime.borrow().has_game() {
                    ui.set_update_status_text(
                        if en {
                            "Exit the current game before installing the update"
                        } else {
                            "更新包已验签就绪，请先退出当前游戏后再安装重启"
                        }
                        .into(),
                    );
                    return;
                }
                let (avail, pkg) = {
                    let mut guard = state.lock().unwrap();
                    if guard.in_flight {
                        return;
                    }
                    let Some(avail) = guard.available.clone() else {
                        return;
                    };
                    let Some(pkg) = guard.staged_package.clone() else {
                        return;
                    };
                    guard.in_flight = true;
                    (avail, pkg)
                };
                ui.set_update_state("checking".into());
                ui.set_update_status_text(
                    if en {
                        "Installing verified update..."
                    } else {
                        "正在应用已验签更新..."
                    }
                    .into(),
                );
                let weak = ui_handle.clone();
                let state_done = Arc::clone(&state);
                let data_dir = root.clone();
                let _ = std::thread::Builder::new()
                    .name("retrobox-updater-apply".into())
                    .spawn(move || {
                        let exe = env::current_exe().ok();
                        let res = crate::updater::apply_staged_package(
                            &data_dir,
                            &avail,
                            &pkg,
                            exe.as_deref(),
                        )
                        .and_then(|report| {
                            crate::updater::spawn_relaunch_or_helper(&report, exe.as_deref())
                        });
                        if let Ok(mut guard) = state_done.lock() {
                            guard.in_flight = false;
                        }
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            let en = ui.get_is_english();
                            match res {
                                Ok(()) => {
                                    let _ = slint::quit_event_loop();
                                }
                                Err(err) => {
                                    ui.set_update_state("error".into());
                                    ui.set_update_status_text(
                                        if en {
                                            format!("Install rolled back cleanly: {err}")
                                        } else {
                                            format!("安装已安全回滚：{err}")
                                        }
                                        .into(),
                                    );
                                }
                            }
                        });
                    });
                return;
            }

            if ui_state == "available" {
                let avail = {
                    let mut guard = state.lock().unwrap();
                    if guard.in_flight {
                        return;
                    }
                    let Some(avail) = guard.available.clone() else {
                        return;
                    };
                    guard.in_flight = true;
                    avail
                };
                cancel.store(false, std::sync::atomic::Ordering::Release);
                ui.set_update_state("downloading".into());
                ui.set_update_progress(0);
                ui.set_update_status_text(
                    if en {
                        format!("Downloading v{}...", avail.manifest.version)
                    } else {
                        format!("正在下载 v{}...", avail.manifest.version)
                    }
                    .into(),
                );
                let weak = ui_handle.clone();
                let state_done = Arc::clone(&state);
                let cancel_flag = Arc::clone(&cancel);
                let data_dir = root.clone();
                let allow_http = env::var("RETROBOX_UPDATE_ALLOW_HTTP").as_deref() == Ok("1");
                let _ = std::thread::Builder::new()
                    .name("retrobox-updater-dl".into())
                    .spawn(move || {
                        let weak_prog = weak.clone();
                        let version = avail.manifest.version.clone();
                        let ver_for_cb = version.clone();
                        let res = crate::updater::download_and_verify_artifact(
                            &data_dir,
                            &version,
                            &avail.artifact,
                            &cancel_flag,
                            allow_http,
                            move |got, total| {
                                let pct = if total > 0 {
                                    ((got.saturating_mul(100)) / total).min(100) as i32
                                } else {
                                    0
                                };
                                let got_mb = got as f64 / (1024.0 * 1024.0);
                                let tot_mb = total as f64 / (1024.0 * 1024.0);
                                let ver = ver_for_cb.clone();
                                let _ = weak_prog.upgrade_in_event_loop(move |ui| {
                                    let en = ui.get_is_english();
                                    ui.set_update_progress(pct);
                                    ui.set_update_status_text(
                                        if en {
                                            format!(
                                                "Downloading v{ver} · {pct}% ({got_mb:.1}/{tot_mb:.1} MB)"
                                            )
                                        } else {
                                            format!(
                                                "正在下载 v{ver} · {pct}% ({got_mb:.1}/{tot_mb:.1} MB)"
                                            )
                                        }
                                        .into(),
                                    );
                                });
                            },
                        );
                        let mut pkg_ok = None;
                        if let Ok(ref p) = res {
                            pkg_ok = Some(p.clone());
                        }
                        if let Ok(mut guard) = state_done.lock() {
                            guard.in_flight = false;
                            guard.staged_package = pkg_ok;
                        }
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            let en = ui.get_is_english();
                            match res {
                                Ok(_) => {
                                    ui.set_update_state("ready".into());
                                    ui.set_update_progress(100);
                                    ui.set_update_status_text(
                                        if en {
                                            "Verified SHA-256 · Ready to install and relaunch"
                                        } else {
                                            "SHA-256 校验通过 · 点击安装重启即可升级"
                                        }
                                        .into(),
                                    );
                                }
                                Err(err) => {
                                    if matches!(err, crate::updater::UpdateError::Cancelled) {
                                        ui.set_update_state("available".into());
                                        ui.set_update_progress(0);
                                        ui.set_update_status_text(
                                            if en {
                                                "Download cancelled (partial file kept for resume)"
                                            } else {
                                                "已取消下载（已保留断点分片，可稍后继续）"
                                            }
                                            .into(),
                                        );
                                    } else {
                                        ui.set_update_state("error".into());
                                        ui.set_update_progress(0);
                                        ui.set_update_status_text(err.to_string().into());
                                    }
                                }
                            }
                        });
                    });
                return;
            }

            // 检查最新 release-v1.json 清单并校验证书签名
            {
                let mut guard = state.lock().unwrap();
                if guard.in_flight {
                    return;
                }
                guard.in_flight = true;
                guard.available = None;
                guard.staged_package = None;
            }
            let (channel, mirror) = {
                let g = prefs.lock().unwrap();
                (
                    crate::updater::UpdateChannel::parse(&g.update_channel),
                    g.update_mirror_url.clone(),
                )
            };
            ui.set_update_state("checking".into());
            ui.set_update_progress(0);
            ui.set_update_status_text(
                if en {
                    "Checking GitHub Releases..."
                } else {
                    "正在连接 GitHub Releases 检查更新..."
                }
                .into(),
            );
            let weak = ui_handle.clone();
            let state_done = Arc::clone(&state);
            let allow_http = env::var("RETROBOX_UPDATE_ALLOW_HTTP").as_deref() == Ok("1");
            let _ = std::thread::Builder::new()
                .name("retrobox-updater-check".into())
                .spawn(move || {
                    let result = (|| -> Result<crate::updater::UpdateCheckOutcome, crate::updater::UpdateError> {
                        let url = crate::updater::manifest_url_for(channel, &mirror, allow_http)?;
                        let pubkey = crate::updater::default_pubkey_bytes()?;
                        let exe = env::current_exe().ok();
                        let appimage = env::var("APPIMAGE").ok();
                        let mode = crate::updater::detect_package_mode(
                            env::consts::OS,
                            exe.as_deref(),
                            appimage.as_deref(),
                        );
                        crate::updater::check_for_update_at(
                            &url,
                            crate::updater::CURRENT_APP_VERSION,
                            &pubkey,
                            env::consts::OS,
                            env::consts::ARCH,
                            mode,
                            allow_http,
                        )
                    })();
                    if let Ok(mut guard) = state_done.lock() {
                        guard.in_flight = false;
                        if let Ok(crate::updater::UpdateCheckOutcome::Available(ref avail)) = result {
                            guard.available = Some(avail.clone());
                        }
                    }
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        let en = ui.get_is_english();
                        match result {
                            Ok(crate::updater::UpdateCheckOutcome::UpToDate { current, .. }) => {
                                ui.set_update_state("up-to-date".into());
                                ui.set_update_latest_version(current.clone().into());
                                ui.set_update_status_text(
                                    if en {
                                        format!("Already on latest version (v{current})")
                                    } else {
                                        format!("已是最新版本 (v{current})")
                                    }
                                    .into(),
                                );
                            }
                            Ok(crate::updater::UpdateCheckOutcome::Available(avail)) => {
                                let v = avail.manifest.version.clone();
                                let note = if en {
                                    avail.manifest.notes_en.clone()
                                } else {
                                    avail.manifest.notes_zh.clone()
                                };
                                ui.set_update_state("available".into());
                                ui.set_update_latest_version(v.clone().into());
                                ui.set_update_notes(note.trim().into());
                                ui.set_update_status_text(
                                    if note.trim().is_empty() {
                                        if en {
                                            format!("New release v{v} available")
                                        } else {
                                            format!("发现新版本 v{v}，可立即下载")
                                        }
                                    } else {
                                        format!("v{v} · {}", note.trim())
                                    }
                                    .into(),
                                );
                            }
                            Err(err) => {
                                ui.set_update_state("error".into());
                                ui.set_update_notes("".into());
                                ui.set_update_status_text(err.to_string().into());
                            }
                        }
                    });
                });
        }
    });

    // 启动后 3 秒静默后台检查更新（尊重 auto_check_updates、跳过版本与离线静默不报错）
    if env::var("RETROBOX_NO_AUTO_UPDATE").as_deref() != Ok("1") {
        let weak = ui.as_weak();
        let prefs = Arc::clone(prefs);
        let state_bg = Arc::clone(&state);
        let allow_http = env::var("RETROBOX_UPDATE_ALLOW_HTTP").as_deref() == Ok("1");
        let _ = std::thread::Builder::new()
            .name("retrobox-updater-autocheck".into())
            .spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                let (auto_on, channel, mirror, skipped) = {
                    let g = prefs.lock().unwrap();
                    (
                        g.auto_check_updates,
                        crate::updater::UpdateChannel::parse(&g.update_channel),
                        g.update_mirror_url.clone(),
                        g.skipped_update_version.clone(),
                    )
                };
                if !auto_on {
                    return;
                }
                let Ok(pubkey) = crate::updater::default_pubkey_bytes() else {
                    return;
                };
                let Ok(url) = crate::updater::manifest_url_for(channel, &mirror, allow_http) else {
                    return;
                };
                let exe = env::current_exe().ok();
                let appimage = env::var("APPIMAGE").ok();
                let mode = crate::updater::detect_package_mode(
                    env::consts::OS,
                    exe.as_deref(),
                    appimage.as_deref(),
                );
                let Ok(crate::updater::UpdateCheckOutcome::Available(avail)) =
                    crate::updater::check_for_update_at(
                        &url,
                        crate::updater::CURRENT_APP_VERSION,
                        &pubkey,
                        env::consts::OS,
                        env::consts::ARCH,
                        mode,
                        allow_http,
                    )
                else {
                    return;
                };
                if !skipped.is_empty() && avail.manifest.version == skipped {
                    return;
                }
                if let Ok(mut guard) = state_bg.lock() {
                    if guard.in_flight || guard.available.is_some() {
                        return;
                    }
                    guard.available = Some(avail.clone());
                }
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    if ui.get_update_state() != "idle" {
                        return;
                    }
                    let en = ui.get_is_english();
                    let v = avail.manifest.version.clone();
                    let note = if en {
                        avail.manifest.notes_en.clone()
                    } else {
                        avail.manifest.notes_zh.clone()
                    };
                    ui.set_update_state("available".into());
                    ui.set_update_latest_version(v.clone().into());
                    ui.set_update_notes(note.trim().into());
                    ui.set_update_status_text(
                        if note.trim().is_empty() {
                            if en {
                                format!("New release v{v} available")
                            } else {
                                format!("发现新版本 v{v}，可立即下载")
                            }
                        } else {
                            format!("v{v} · {}", note.trim())
                        }
                        .into(),
                    );
                });
            });
    }
}
