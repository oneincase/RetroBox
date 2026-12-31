//! Explicit, single-slot sync from the library worker. No credentials in Slint properties.
use super::{session::Host, StartupWindow};
use crate::{
    saves::{Store, BATTERY},
    transfer::Mobile,
};
use jni::objects::JValue;
use retrobox_domain::{
    credentials::CredentialStore,
    save::{hash_file, AUTO_SLOT, NATIVE_SAVE_SLOT},
};
use retrobox_sync::{
    pairing,
    sync::{battery::supports_battery_platform, SyncEngine, SyncError, SyncStatus, WebDavProvider},
};
use slint::{ModelRc, SharedString, VecModel, Weak};
use std::{
    path::Path,
    sync::{atomic::Ordering, mpsc, Mutex, OnceLock},
    time::Duration,
};
use super::PairedDeviceItem;

const ACCOUNT: &str = "android-webdav-v1";
const LOCKED: &str = "安全存储不可用，请解锁设备后重试";
const CANCEL: &str = "已取消，同步未执行";

static PRESENCE_SERVER: OnceLock<Mutex<Option<pairing::PresenceServer>>> = OnceLock::new();
static LOCAL_META: OnceLock<Mutex<Option<pairing::PeerMeta>>> = OnceLock::new();
static PROBE_QUEUE: OnceLock<mpsc::SyncSender<(std::sync::Arc<Host>, Weak<StartupWindow>)>> =
    OnceLock::new();

fn device_model_name(host: &Host) -> String {
    if let Ok(mut env) = host.vm.attach_current_thread() {
        if let Ok(val) = env.get_static_field("android/os/Build", "MODEL", "Ljava/lang/String;") {
            if let Ok(obj) = val.l() {
                if !obj.is_null() {
                    if let Ok(jstr) = env.get_string((&obj).into()) {
                        let s: String = jstr.into();
                        if !s.trim().is_empty() {
                            return s.trim().chars().take(40).collect();
                        }
                    }
                }
            }
        }
        let _ = env.exception_clear();
    }
    "RetroBox Android".to_owned()
}

fn read_pairing_key_hex(host: &Host) -> Option<String> {
    let mut env = host.vm.attach_current_thread().ok()?;
    let store = match retrobox_platform::credentials::default_store(&mut env, host.activity.as_obj()) {
        Ok(s) => s,
        Err(_) => {
            let _ = env.exception_clear();
            return None;
        }
    };
    store
        .get(pairing::KEY)
        .ok()
        .flatten()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn ensure_presence_and_meta(host: &Host) -> (pairing::PeerMeta, Option<String>) {
    let active_key = read_pairing_key_hex(host);
    let sync_dir = host.root.join("sync");
    let srv_lock = PRESENCE_SERVER.get_or_init(|| Mutex::new(None));
    let meta_lock = LOCAL_META.get_or_init(|| Mutex::new(None));
    let mut srv_guard = srv_lock.lock().unwrap();
    let mut meta_guard = meta_lock.lock().unwrap();
    if srv_guard.is_none() {
        let model = device_model_name(host);
        let seed = pairing::ensure_local_identity(
            &sync_dir,
            &model,
            "Android",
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
    let meta = meta_guard.clone().unwrap_or_else(|| {
        pairing::ensure_local_identity(&sync_dir, "RetroBox Android", "Android", pairing::PRESENCE_PORT)
    });
    (meta, active_key)
}

pub(super) fn refresh_presence_key(host: &Host) {
    let _ = ensure_presence_and_meta(host);
}

fn format_last_seen_mobile(unix_s: u64, en: bool) -> String {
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

pub(super) fn publish_paired_devices_blocking(host: &Host, ui: &Weak<StartupWindow>) {
    let sync_dir = host.root.join("sync");
    let (meta, active_key) = ensure_presence_and_meta(host);
    let mut records = pairing::load_paired_devices(&sync_dir);
    let statuses = pairing::probe_paired_devices(
        &meta.device_id,
        active_key.as_deref(),
        &mut records,
        Duration::from_millis(380),
    );
    if statuses.iter().any(|s| s.online) {
        let _ = pairing::save_paired_devices(&sync_dir, &records);
    }
    let _ = ui.upgrade_in_event_loop(move |w| {
        let en = w.get_is_english();
        let items: Vec<PairedDeviceItem> = statuses
            .iter()
            .map(|st| {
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
                let ip = if st.record.last_ip.is_empty() {
                    if en { "LAN".into() } else { "局域网".into() }
                } else {
                    st.record.last_ip.clone()
                };
                let detail_text = format!(
                    "{ip} · {} {}",
                    if en { "Active" } else { "活跃" },
                    format_last_seen_mobile(st.record.last_seen_unix_s, en)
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
            })
            .collect();
        let sel = w.get_selected_paired_device_id().to_string();
        if !items.iter().any(|i| i.device_id.as_str() == sel) {
            w.set_selected_paired_device_id(
                items.first().map(|i| i.device_id.clone()).unwrap_or_default(),
            );
        }
        w.set_paired_devices(ModelRc::new(VecModel::from(items)));
        w.set_paired_devices_probing(false);
    });
}

pub(super) fn schedule_paired_probe(host: &std::sync::Arc<Host>, ui: &Weak<StartupWindow>) {
    let tx = PROBE_QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<(std::sync::Arc<Host>, Weak<StartupWindow>)>(1);
        let _ = std::thread::Builder::new()
            .name("retro-pair-probe".into())
            .spawn(move || {
                for (h, w) in rx {
                    if h.destroyed.load(Ordering::Acquire) {
                        continue;
                    }
                    publish_paired_devices_blocking(&h, &w);
                }
            });
        tx
    });
    let _ = tx.try_send((host.clone(), ui.clone()));
}

pub(super) fn remove_paired_peer(
    host: &Host,
    ui: &Weak<StartupWindow>,
    device_id: &str,
) -> Result<String, String> {
    let mut env = host.vm.attach_current_thread().map_err(|_| LOCKED)?;
    let store = retrobox_platform::credentials::default_store(&mut env, host.activity.as_obj())
        .map_err(|_| {
            let _ = env.exception_clear();
            LOCKED
        })?;
    let root = host.root.join("sync");
    let (removed, _remaining) = pairing::remove_paired_device(&root, device_id)?;
    let name = removed
        .as_ref()
        .map(|d| d.device_name.clone())
        .unwrap_or_else(|| device_id.to_owned());
    let mut rotated_saves = None;
    if store.get(pairing::KEY).ok().flatten().is_some() {
        if let Ok(Some(encoded)) = store.get(ACCOUNT) {
            if let Ok([url, user, password]) = serde_json::from_str::<[String; 3]>(&encoded) {
                rotated_saves = Some(WebDavProvider::rotate_pairing_key(
                    &store, &root, &url, user, password,
                )?);
            }
        }
        if rotated_saves.is_none() {
            if retrobox_sync::sync::rotation_pending(&store).map_err(|_| LOCKED)? {
                return Err("请先配置原 WebDAV 并完成密钥轮换".into());
            }
            pairing::rotate_key(&store)?;
        }
    }
    publish_paired_devices_blocking(host, ui);
    let en = host.is_english.load(Ordering::Acquire);
    Ok(match rotated_saves {
        Some(n) => {
            if en {
                format!("Removed {name} · key rotated ({n} cloud saves verified)")
            } else {
                format!("已移除「{name}」并轮换密钥（已校验 {n} 份云存档）")
            }
        }
        None => {
            if en {
                format!("Removed {name} · sync key rotated")
            } else {
                format!("已移除「{name}」并轮换同步密钥")
            }
        }
    })
}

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
    run_with_action(host, ui, target, None)
}

pub(super) fn run_direct_action(
    host: &Host,
    ui: &Weak<StartupWindow>,
    action: &str,
) -> Result<String, String> {
    run_with_action(host, ui, None, Some(action))
}

fn run_with_action(
    host: &Host,
    ui: &Weak<StartupWindow>,
    target: Option<(String, String, String)>,
    direct_action: Option<&str>,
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
        let action_choice = match direct_action {
            Some(act) => act.to_owned(),
            None => prompt(host, ui, "sync-hub", "", "", &[])?
                .into_iter()
                .next()
                .unwrap_or_default(),
        };
        let (local_meta, _) = ensure_presence_and_meta(host);
        match action_choice.as_str() {
            "pair" => {
                let form = prompt(host, ui, "pair", "", "", &[])?;
                if form.len() != 3 {
                    return Err(CANCEL.into());
                }
                let rec = pairing::join_with_meta(form[0].trim(), form[2].trim(), &store, &local_meta)
                    .map_err(|e| match e {
                        "storage" => LOCKED,
                        "different" => "已配对其他设备，请点击「更新桌面配对码」或先解除本机配对",
                        _ => "配对失败，请检查局域网地址和配对码",
                    })?;
                key(&store)?;
                if let Some(rec) = rec {
                    let _ = pairing::upsert_paired_device(&root, rec);
                }
                publish_paired_devices_blocking(host, ui);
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
                let rec = pairing::join_with_meta(form[0].trim(), form[2].trim(), &temp, &local_meta)
                    .map_err(|_| "更新配对失败，原配对密钥已保留，请检查地址与配对码")?;
                let next_key = temp.get(pairing::KEY).map_err(|_| LOCKED)?.ok_or(LOCKED)?;
                pairing::unpair(&store).map_err(|_| LOCKED)?;
                store.set(pairing::KEY, &next_key).map_err(|_| LOCKED)?;
                let _ = pairing::clear_paired_devices(&root);
                if let Some(rec) = rec {
                    let _ = pairing::upsert_paired_device(&root, rec);
                }
                publish_paired_devices_blocking(host, ui);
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
                publish_paired_devices_blocking(host, ui);
                return Ok(format!("配对密钥轮换完成，已校验 {count} 份云存档"));
            }
            "remove" => {
                prompt(host, ui, "remove", "", "", &[])?;
                store.delete(ACCOUNT).map_err(|_| LOCKED)?;
                pairing::unpair(&store).map_err(|_| LOCKED)?;
                let _ = pairing::clear_paired_devices(&root);
                publish_paired_devices_blocking(host, ui);
                return Ok("本机已解除配对，保留本地存档".into());
            }
            "remove-now" => {
                store.delete(ACCOUNT).map_err(|_| LOCKED)?;
                pairing::unpair(&store).map_err(|_| LOCKED)?;
                let _ = pairing::clear_paired_devices(&root);
                publish_paired_devices_blocking(host, ui);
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
    let Some((platform, hash, _)) = target else {
        remote.test_connection().map_err(message)?;
        return Ok("WebDAV 连接成功".into());
    };

    sync_slot(&host.root, remote, &platform, &hash, slot)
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
    let mut skipped = 0usize;
    for game in games {
        if host.destroyed.load(Ordering::Acquire) {
            break;
        }
        let rom = crate::library::rom_for(&host.root, &game.platform, &game.hash);
        if hash_file(&rom).ok().as_deref() != Some(&game.hash) {
            skipped += 1;
            continue;
        }
        let mut slots = Vec::new();
        if retrobox_save::uses_scoped_save_dir(&game.platform) {
            slots.push(NATIVE_SAVE_SLOT);
        } else if supports_battery_platform(&game.platform) {
            slots.push(BATTERY);
        }
        if !matches!(game.platform.as_str(), "psv" | "wiiu" | "flash" | "java") {
            slots.extend(0..=9);
            slots.push(AUTO_SLOT);
        }
        for slot in slots {
            if host.destroyed.load(Ordering::Acquire) {
                break;
            }
            let Ok(remote) = provider(sync_root, remote_creds.clone(), secret.clone()) else {
                skipped += 1;
                continue;
            };
            match sync_verified_slot(&host.root, remote, &game.platform, &game.hash, slot, &rom) {
                Ok(SyncStatus::Synced) => synced += 1,
                Ok(SyncStatus::LocalOnly) => {}
                Ok(_) => {}
                Err(e @ (SyncError::Network(_) | SyncError::Unauthorized)) => {
                    return Err(message(e))
                }
                Err(_) => skipped += 1,
            }
        }
    }
    Ok(format!(
        "整库同步完成：同步 {synced} 项，未就绪/跳过 {skipped} 项"
    ))
}

/// Pre-launch cloud sync check (`SYNC-006`): checks WebDAV when configured; never blocks offline play.
pub(super) fn prelaunch_sync(
    host: &Host,
    platform: &str,
    hash: &str,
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
    } else if retrobox_save::uses_scoped_save_dir(platform) {
        targets.push(NATIVE_SAVE_SLOT);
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

    if targets.is_empty() {
        return Ok(None);
    }
    let rom = crate::library::rom_for(&host.root, platform, hash);
    if hash_file(&rom).map_err(|_| "无法校验本地副本")? != hash {
        return Err("游戏内容已变化，请重新导入".into());
    }
    let mut synced_any = false;
    for slot in targets {
        let remote = provider(&sync_root, creds.clone(), secret.clone())?;
        match sync_verified_slot(&host.root, remote, platform, hash, slot, &rom) {
            Ok(SyncStatus::Synced) => synced_any = true,
            Ok(_) => {}
            Err(SyncError::Network(_)) => return Ok(Some("云端离线，已使用本地存档启动".into())),
            Err(e) => return Err(message(e)),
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
) -> Result<String, String> {
    let status = sync_slot_inner(root, remote, platform, hash, slot).map_err(message)?;
    Ok(match status {
        SyncStatus::LocalOnly => "两端都没有该存档",
        SyncStatus::Synced if matches!(slot, BATTERY | NATIVE_SAVE_SLOT) => "原生存档已同步",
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
) -> Result<SyncStatus, SyncError> {
    let invalid = || SyncError::Io(std::io::Error::other("unsupported save"));
    let rom = crate::library::rom_for(root, platform, hash);
    if hash_file(&rom).map_err(|_| invalid())? != hash {
        return Err(SyncError::Changed);
    }
    sync_verified_slot(root, remote, platform, hash, slot, &rom)
}

fn sync_verified_slot(
    root: &Path,
    remote: WebDavProvider,
    platform: &str,
    hash: &str,
    slot: u32,
    rom: &Path,
) -> Result<SyncStatus, SyncError> {
    let invalid = || SyncError::Io(std::io::Error::other("unsupported save"));
    let id = crate::transfer::game_id(platform, hash).ok_or_else(invalid)?;
    if slot == NATIVE_SAVE_SLOT
        || (slot == BATTERY && retrobox_save::uses_scoped_save_dir(platform))
    {
        return crate::transfer::sync_native(root, rom, platform, hash, remote);
    }
    if !matches!(slot, 0..=9 | AUTO_SLOT | BATTERY)
        || (slot == BATTERY && !supports_battery_platform(platform))
    {
        return Err(invalid());
    }
    let (core, size) =
        match super::session::probe_slot_cached(root, platform, hash, slot == BATTERY) {
            Ok(probe) => probe,
            Err(_) if slot == BATTERY || slot == AUTO_SLOT => return Ok(SyncStatus::LocalOnly),
            Err(_) => return Err(invalid()),
        };
    let local = Store::open(root, platform, hash, &core)
        .map_err(|e| SyncError::Io(std::io::Error::other(e)))?;
    SyncEngine::new(Mobile {
        remote,
        local,
        platform: platform.into(),
        game: hash.into(),
        core,
        slot,
        size,
    })
    .sync_latest(&id, slot)
}
