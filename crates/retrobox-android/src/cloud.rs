//! Explicit, single-slot sync from the library worker. No credentials in Slint properties.
use super::{session::Host, StartupWindow};
use crate::{
    saves::{Store, BATTERY},
    transfer::Mobile,
};
use jni::objects::JValue;
use retrobox_domain::{
    credentials::CredentialStore,
    save::{hash_file, AUTO_SLOT},
};
use retrobox_sync::{
    pairing,
    sync::{
        battery::{battery_game_id, supports_battery_platform},
        ConflictChoice, SyncEngine, SyncError, SyncStatus, WebDavProvider,
    },
};
use slint::{ModelRc, SharedString, VecModel, Weak};
use std::{
    path::Path,
    sync::{atomic::Ordering, mpsc},
};

const ACCOUNT: &str = "android-webdav-v1";
const LOCKED: &str = "安全存储不可用，请解锁设备后重试";
const CANCEL: &str = "已取消，同步未执行";

fn set_secure_window(host: &Host, secure: bool) {
    let Ok(mut env) = host.vm.attach_current_thread() else {
        return;
    };
    let _ = env.call_method(
        &host.activity,
        "setSecureWindow",
        "(Z)V",
        &[JValue::Bool(u8::from(secure))],
    );
    let _ = env.exception_clear();
}

pub(super) fn sync_state(host: &Host) -> i32 {
    if host.destroyed.load(Ordering::Acquire) {
        return 0;
    }
    let Ok(mut env) = host.vm.attach_current_thread() else {
        return 0;
    };
    let Ok(store) = retrobox_platform::credentials::default_store(&mut env, host.activity.as_obj())
    else {
        let _ = env.exception_clear();
        return 0;
    };
    if retrobox_sync::sync::rotation_pending(&store).unwrap_or(false) {
        return 3;
    }
    let Ok(Some(secret)) = store.get(pairing::KEY) else {
        return 0;
    };
    if secret.len() != 64 || !secret.bytes().all(|b| b.is_ascii_hexdigit()) {
        return 0;
    }
    match store.get(ACCOUNT) {
        Ok(Some(_)) => 2,
        _ => 1,
    }
}

pub(super) fn prompt(
    host: &Host,
    ui: &Weak<StartupWindow>,
    kind: &str,
    title: &str,
    detail: &str,
    backups: &[SharedString],
) -> Result<Vec<String>, String> {
    if host.destroyed.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    let (tx, rx) = mpsc::sync_channel::<Option<Vec<String>>>(1);
    *host.dialog_reply.lock().unwrap() = Some(tx);
    let sensitive = matches!(kind, "pair" | "account");
    if sensitive {
        set_secure_window(host, true);
    }
    let k: SharedString = kind.into();
    let t: SharedString = title.into();
    let d: SharedString = detail.into();
    let b: Vec<SharedString> = backups.to_vec();
    if ui
        .upgrade_in_event_loop(move |w| {
            w.set_dialog_title(t);
            w.set_dialog_detail(d);
            w.set_dialog_f1(if k == "rename" { w.get_dialog_detail() } else { "".into() });
            w.set_dialog_f2("".into());
            w.set_dialog_f3("".into());
            w.set_dialog_slot(BATTERY as i32);
            w.set_dialog_backups(ModelRc::new(VecModel::from(b)));
            w.set_dialog_kind(k);
        })
        .is_err()
    {
        host.dialog_reply.lock().unwrap().take();
        if sensitive {
            set_secure_window(host, false);
        }
        return Err(CANCEL.into());
    }
    let reply = rx.recv().ok().flatten();
    if sensitive {
        set_secure_window(host, false);
    }
    if host.destroyed.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    reply.filter(|v| !v.is_empty()).ok_or_else(|| CANCEL.into())
}

fn message(err: SyncError) -> String {
    match err {
        SyncError::Unauthorized => "账户未授权，请检查密码或设备权限",
        SyncError::Changed => "存档已变化，请重新同步",
        SyncError::Network(_) => "连接失败，请检查 HTTPS 地址和网络",
        SyncError::Crypto(_) => "无法解密：桌面可能已轮换密钥，请在同步管理更新配对码",
        SyncError::Io(_) => "存档不兼容或读写失败，原件已保留",
    }
    .into()
}

fn provider(root: &Path, fields: [String; 3], key: String) -> Result<WebDavProvider, String> {
    let [url, user, password] = fields;
    if !url.starts_with("https://") || user.is_empty() || password.is_empty() {
        return Err("请填写 HTTPS 地址、用户名和密码".into());
    }
    WebDavProvider::new(root, url, user, password, key).map_err(message)
}

fn key(store: &dyn CredentialStore) -> Result<String, String> {
    store
        .get(pairing::KEY)
        .map_err(|_| LOCKED)?
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| "请先加入桌面配对".into())
}

pub fn run(
    host: &Host,
    ui: &Weak<StartupWindow>,
    target: Option<(String, String, String)>,
) -> Result<String, String> {
    let mut slot = 0;
    if let Some((platform, hash, title)) = &target {
        let choice = prompt(host, ui, "slots", title, "", &[])?;
        slot = choice[0].parse::<u32>().map_err(|_| CANCEL)?;
        if choice.get(1).is_some_and(|s| s == "delete") {
            if !matches!(slot, 0..=9 | AUTO_SLOT) {
                return Err("不支持删除该槽位".into());
            }
            let deleted = crate::saves::delete_slot(&host.root, platform, hash, slot)?;
            let updated_slots = super::catalog::slot_flags(&host.root, platform, hash);
            let _ = ui.upgrade_in_event_loop(move |w| {
                w.set_slots(std::rc::Rc::new(slint::VecModel::from(updated_slots)).into());
            });
            let en = host.is_english.load(Ordering::Acquire);
            return Ok(if deleted {
                if en {
                    format!("Deleted local save slot {slot}")
                } else {
                    format!("已删除本地槽位 {slot}")
                }
            } else if en {
                "No local save in that slot".to_owned()
            } else {
                "该槽位暂无本地存档".to_owned()
            });
        }
        if choice.get(1).is_some_and(|s| s == "backup") {
            if !matches!(slot, 0..=9 | AUTO_SLOT | BATTERY) {
                return Err(CANCEL.into());
            }
            let (core, _) = super::session::probe_slot(
                &host.root,
                platform,
                hash,
                slot == BATTERY,
            )?;
            let local = Store::open(&host.root, platform, hash, &core)?;
            let backups = local.conflicts(slot)?;
            if backups.is_empty() {
                return Err("该槽位没有冲突备份".into());
            }
            let labels = backups
                .iter()
                .map(|h| SharedString::from(&h[..h.len().min(12)]))
                .collect::<Vec<_>>();
            let selected = prompt(host, ui, "backups", title, "", &labels)?;
            let index = selected[0].parse::<usize>().map_err(|_| CANCEL)?;
            local.restore_conflict(slot, backups.get(index).ok_or(CANCEL)?)?;
            return Ok("已恢复本地冲突备份".into());
        }
    }
    let mut env = host.vm.attach_current_thread().map_err(|_| LOCKED)?;
    let store = retrobox_platform::credentials::default_store(&mut env, host.activity.as_obj())
        .map_err(|_| {
            let _ = env.exception_clear();
            LOCKED
        })?;
    let root = host.root.join("sync");
    if target.is_none() {
        let action = prompt(host, ui, "sync-hub", "", "", &[])?;
        match action[0].as_str() {
            "pair" => {
                let form = prompt(host, ui, "pair", "", "", &[])?;
                if form.len() != 3 {
                    return Err(CANCEL.into());
                }
                pairing::join(form[0].trim(), form[2].trim(), &store).map_err(|e| match e {
                    "storage" => LOCKED,
                    "different" => "已配对其他设备，请点击「更新桌面配对码」或先解除本机配对",
                    _ => "配对失败，请检查局域网地址和配对码",
                })?;
                key(&store)?;
                return Ok("已配对，请配置 WebDAV".into());
            }
            "rejoin" => {
                if retrobox_sync::sync::rotation_pending(&store).map_err(|_| LOCKED)? {
                    return Err("上次配对密钥轮换未完成，请先继续轮换或解除配对".into());
                }
                let form = prompt(host, ui, "pair", "", "", &[])?;
                if form.len() != 3 {
                    return Err(CANCEL.into());
                }
                #[derive(Default)]
                struct EphemeralStore(std::sync::Mutex<Option<String>>);
                impl CredentialStore for EphemeralStore {
                    fn get(&self, key: &str) -> Result<Option<String>, String> {
                        if key == pairing::KEY {
                            Ok(self.0.lock().unwrap().clone())
                        } else {
                            Ok(None)
                        }
                    }
                    fn set(&self, key: &str, value: &str) -> Result<(), String> {
                        if key == pairing::KEY {
                            *self.0.lock().unwrap() = Some(value.to_owned());
                        }
                        Ok(())
                    }
                    fn delete(&self, key: &str) -> Result<(), String> {
                        if key == pairing::KEY {
                            self.0.lock().unwrap().take();
                        }
                        Ok(())
                    }
                }
                let temp = EphemeralStore::default();
                pairing::join(form[0].trim(), form[2].trim(), &temp).map_err(|_| {
                    "更新配对失败，原配对密钥已保留，请检查地址与配对码"
                })?;
                let next_key = temp.get(pairing::KEY).map_err(|_| LOCKED)?.ok_or(LOCKED)?;
                pairing::unpair(&store).map_err(|_| LOCKED)?;
                store.set(pairing::KEY, &next_key).map_err(|_| LOCKED)?;
                return Ok("已更新桌面配对密钥".into());
            }
            "rotate" => {
                let _ = key(&store)?;
                let encoded = store
                    .get(ACCOUNT)
                    .map_err(|_| LOCKED)?
                    .ok_or("请先配置 WebDAV 后再轮换配对密钥")?;
                let [url, user, password]: [String; 3] =
                    serde_json::from_str(&encoded).map_err(|_| LOCKED)?;
                let count = WebDavProvider::rotate_pairing_key(&store, &root, &url, user, password)?;
                return Ok(format!("配对密钥轮换完成，已校验 {count} 份云存档"));
            }
            "remove" => {
                prompt(host, ui, "remove", "", "", &[])?;
                store.delete(ACCOUNT).map_err(|_| LOCKED)?;
                pairing::unpair(&store).map_err(|_| LOCKED)?;
                return Ok("本机已解除配对，保留本地存档".into());
            }
            "account" => {
                let secret = key(&store)?;
                let mut form: [String; 3] = prompt(host, ui, "account", "", "", &[])?
                    .try_into()
                    .map_err(|_| CANCEL)?;
                form[0] = form[0].trim().to_owned();
                if retrobox_sync::sync::rotation_pending(&store).map_err(|_| LOCKED)? {
                    if let Ok(Some(prev_raw)) = store.get(ACCOUNT) {
                        if let Ok([prev_url, prev_user, _]) =
                            serde_json::from_str::<[String; 3]>(&prev_raw)
                        {
                            if prev_url.trim_end_matches('/') != form[0].trim_end_matches('/')
                                || prev_user != form[1]
                            {
                                return Err("请先使用原 WebDAV 账户完成配对密钥轮换".into());
                            }
                        }
                    }
                }
                let encoded = serde_json::to_string(&form).map_err(|_| LOCKED)?;
                provider(&root, form, secret)?
                    .test_connection()
                    .map_err(message)?;
                store.set(ACCOUNT, &encoded).map_err(|_| LOCKED)?;
                return Ok("连接成功，账户已安全保存".into());
            }
            "test" => {}
            "all" => {
                return sync_all_games(host, &store, &root);
            }
            _ => return Err(CANCEL.into()),
        }
    }
    if retrobox_sync::sync::rotation_pending(&store).map_err(|_| LOCKED)? {
        return Err("上次配对密钥轮换未完成，请先在同步管理完成轮换".into());
    }
    let secret = key(&store)?;
    let encoded = store
        .get(ACCOUNT)
        .map_err(|_| LOCKED)?
        .ok_or("请先配置 WebDAV")?;
    let remote = provider(
        &root,
        serde_json::from_str(&encoded).map_err(|_| LOCKED)?,
        secret,
    )?;
    let Some((platform, hash, title)) = target else {
        remote.test_connection().map_err(message)?;
        return Ok("WebDAV 连接成功".into());
    };

    sync_slot(&host.root, remote, &platform, &hash, slot, || {
        let choice = prompt(host, ui, "conflict", &title, &title, &[])?;
        match choice[0].as_str() {
            "remote" => Ok(ConflictChoice::UseRemote),
            "local" => Ok(ConflictChoice::KeepLocal),
            _ => Err(CANCEL.into()),
        }
    })
}

fn sync_all_games(
    host: &Host,
    store: &dyn CredentialStore,
    sync_root: &Path,
) -> Result<String, String> {
    if retrobox_sync::sync::rotation_pending(store).map_err(|_| LOCKED)? {
        return Err("上次配对密钥轮换未完成，请先完成轮换".into());
    }
    let secret = key(store)?;
    let encoded = store
        .get(ACCOUNT)
        .map_err(|_| LOCKED)?
        .ok_or("请先配置 WebDAV")?;
    let remote_creds: [String; 3] = serde_json::from_str(&encoded).map_err(|_| LOCKED)?;
    let _ = provider(sync_root, remote_creds.clone(), secret.clone())?;
    let games = crate::library::scan(&host.root).map_err(|_| "无法读取游戏库".to_owned())?;
    let mut synced = 0usize;
    let mut conflicts = 0usize;
    let mut skipped = 0usize;
    for game in games {
        if host.destroyed.load(Ordering::Acquire) {
            break;
        }
        let mut slots = Vec::new();
        if supports_battery_platform(&game.platform) {
            slots.push(BATTERY);
        }
        if !matches!(game.platform.as_str(), "psv" | "wiiu" | "flash" | "java") {
            slots.push(AUTO_SLOT);
        }
        for slot in slots {
            let Ok(remote) = provider(sync_root, remote_creds.clone(), secret.clone()) else {
                skipped += 1;
                continue;
            };
            let mut hit_conflict = false;
            match sync_slot_inner(&host.root, remote, &game.platform, &game.hash, slot, || {
                hit_conflict = true;
                Err("__conflict__".to_owned())
            }) {
                Ok(SyncStatus::Synced) => synced += 1,
                Ok(SyncStatus::LocalOnly) => {}
                Ok(_) => {}
                Err(_) if hit_conflict => conflicts += 1,
                Err(_) => skipped += 1,
            }
        }
    }
    Ok(format!(
        "整库同步完成：同步 {synced} 项，跳过冲突 {conflicts} 项，未就绪/跳过 {skipped} 项"
    ))
}

/// Pre-launch cloud sync check (`SYNC-006`): checks WebDAV when configured; never blocks offline play.
pub(super) fn prelaunch_sync(
    host: &Host,
    ui: &Weak<StartupWindow>,
    platform: &str,
    hash: &str,
    title: &str,
    launch_slot: i32,
) -> Result<Option<String>, String> {
    let Ok(mut env) = host.vm.attach_current_thread() else {
        return Ok(None);
    };
    let Ok(store) = retrobox_platform::credentials::default_store(&mut env, host.activity.as_obj())
    else {
        let _ = env.exception_clear();
        return Ok(None);
    };
    if retrobox_sync::sync::rotation_pending(&store).unwrap_or(false) {
        return Ok(Some("配对密钥轮换未完成，已使用本地存档启动".into()));
    }
    let Ok(Some(secret)) = store.get(pairing::KEY) else {
        return Ok(None);
    };
    if secret.len() != 64 || !secret.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let Ok(Some(encoded)) = store.get(ACCOUNT) else {
        return Ok(None);
    };
    let Ok(creds) = serde_json::from_str::<[String; 3]>(&encoded) else {
        return Ok(None);
    };
    let sync_root = host.root.join("sync");
    if provider(&sync_root, creds.clone(), secret.clone()).is_err() {
        return Ok(None);
    }

    let mut targets = Vec::new();
    if (0..=9).contains(&launch_slot) {
        targets.push(launch_slot as u32);
    } else if launch_slot == -2 {
        if supports_battery_platform(platform) {
            targets.push(BATTERY);
        }
    } else {
        if supports_battery_platform(platform) {
            targets.push(BATTERY);
        }
        if !matches!(platform, "psv" | "wiiu" | "flash" | "java") {
            targets.push(AUTO_SLOT);
        }
    }

    let mut synced_any = false;
    for slot in targets {
        let mut skip_local = false;
        let mut conflict_cancelled = false;
        let res = (|| -> Result<SyncStatus, SyncError> {
            let Some(id) = battery_game_id(platform, hash) else {
                return Ok(SyncStatus::LocalOnly);
            };
            let rom = crate::library::rom_for(&host.root, platform, hash);
            if hash_file(&rom).map_err(|_| SyncError::Io(std::io::Error::other("missing rom")))? != hash {
                return Err(SyncError::Changed);
            }
            let Ok((core, size)) =
                super::session::probe_slot_cached(&host.root, platform, hash, slot == BATTERY)
            else {
                return Ok(SyncStatus::LocalOnly);
            };
            let local = Store::open(&host.root, platform, hash, &core)
                .map_err(|e| SyncError::Io(std::io::Error::other(e)))?;
            let remote = provider(&sync_root, creds.clone(), secret.clone())
                .map_err(|e| SyncError::Io(std::io::Error::other(e)))?;
            let engine = SyncEngine::new(Mobile {
                remote,
                local,
                platform: platform.into(),
                game: hash.into(),
                core,
                slot,
                size,
            });
            let mut status = engine.sync(&id, slot, None)?;
            if status == SyncStatus::Conflict {
                let choice = match prompt(host, ui, "prelaunch-conflict", title, title, &[]) {
                    Ok(c) => match c[0].as_str() {
                        "remote" => ConflictChoice::UseRemote,
                        "local" => ConflictChoice::KeepLocal,
                        "skip" => {
                            skip_local = true;
                            return Ok(SyncStatus::LocalOnly);
                        }
                        _ => {
                            conflict_cancelled = true;
                            return Ok(SyncStatus::Failed);
                        }
                    },
                    Err(_) => {
                        conflict_cancelled = true;
                        return Ok(SyncStatus::Failed);
                    }
                };
                status = engine.sync(&id, slot, Some(choice))?;
            }
            Ok(status)
        })();
        if conflict_cancelled {
            return Err("已取消启动".into());
        }
        if skip_local {
            return Ok(Some("已跳过云同步，使用本地存档启动".into()));
        }
        match res {
            Ok(SyncStatus::Synced) => synced_any = true,
            Ok(SyncStatus::LocalOnly) => {}
            Ok(_) => {}
            Err(SyncError::Network(_)) => {
                return Ok(Some("云端离线，已使用本地存档启动".into()));
            }
            Err(e) => {
                return Ok(Some(format!("{}，已使用本地存档启动", message(e))));
            }
        }
    }
    Ok(synced_any.then(|| "已同步云端最新存档".to_owned()))
}

pub(super) fn sync_slot(
    root: &Path,
    remote: WebDavProvider,
    platform: &str,
    hash: &str,
    slot: u32,
    resolve: impl FnOnce() -> Result<ConflictChoice, String>,
) -> Result<String, String> {
    let status = sync_slot_inner(root, remote, platform, hash, slot, resolve)?;
    Ok(match status {
        SyncStatus::LocalOnly => "两端都没有该存档",
        SyncStatus::Synced if slot == BATTERY => "原生存档已同步",
        SyncStatus::Synced if slot == AUTO_SLOT => "自动档已同步",
        SyncStatus::Synced => "已同步，进入游戏后可从暂停页读档",
        _ => "同步未完成",
    }
    .into())
}

fn sync_slot_inner(
    root: &Path,
    remote: WebDavProvider,
    platform: &str,
    hash: &str,
    slot: u32,
    resolve: impl FnOnce() -> Result<ConflictChoice, String>,
) -> Result<SyncStatus, String> {
    if !matches!(slot, 0..=9 | AUTO_SLOT | BATTERY) {
        return Err(CANCEL.into());
    }
    if slot == BATTERY && !supports_battery_platform(platform) {
        return Err("该平台暂不支持原生存档同步".into());
    }
    let id = battery_game_id(platform, hash).ok_or("该平台暂不支持云同步")?;
    let rom = crate::library::rom_for(root, platform, hash);
    if hash_file(&rom).map_err(|_| "本地游戏不可用")? != hash {
        return Err("游戏内容已变化".into());
    }
    let (core, size) = super::session::probe_slot_cached(root, platform, hash, slot == BATTERY)?;
    let local = Store::open(root, platform, hash, &core)?;
    let engine = SyncEngine::new(Mobile {
        remote,
        local,
        platform: platform.into(),
        game: hash.into(),
        core,
        slot,
        size,
    });
    let mut status = engine.sync(&id, slot, None).map_err(message)?;
    if status == SyncStatus::Conflict {
        status = engine.sync(&id, slot, Some(resolve()?)).map_err(message)?;
    }
    Ok(status)
}
