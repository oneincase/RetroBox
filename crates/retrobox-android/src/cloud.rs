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
    sync::{battery::nes_id, ConflictChoice, SyncEngine, SyncError, SyncStatus, WebDavProvider},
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
        SyncError::Crypto(_) => "无法解密，请检查配对或密钥轮换状态",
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
    target: Option<(String, String)>,
) -> Result<String, String> {
    let mut slot = 0;
    if let Some((hash, title)) = &target {
        let choice = prompt(host, ui, "slots", title, "", &[])?;
        slot = choice[0].parse::<u32>().map_err(|_| CANCEL)?;
        if choice.get(1).is_some_and(|s| s == "backup") {
            if !matches!(slot, 0..=9 | AUTO_SLOT | BATTERY) {
                return Err(CANCEL.into());
            }
            let (core, _) = super::session::probe_slot(
                &host.root,
                &crate::library::rom(&host.root, hash),
                slot == BATTERY,
            )?;
            let local = Store::open(&host.root, hash, &core)?;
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
                    "different" => "已配对其他设备，请先解除本机配对",
                    _ => "配对失败，请检查局域网地址和配对码",
                })?;
                key(&store)?;
                return Ok("已配对，请配置 WebDAV".into());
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
                let encoded = serde_json::to_string(&form).map_err(|_| LOCKED)?;
                provider(&root, form, secret)?
                    .test_connection()
                    .map_err(message)?;
                store.set(ACCOUNT, &encoded).map_err(|_| LOCKED)?;
                return Ok("连接成功，账户已安全保存".into());
            }
            "test" => {}
            _ => return Err(CANCEL.into()),
        }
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
    let Some((hash, title)) = target else {
        remote.test_connection().map_err(message)?;
        return Ok("WebDAV 连接成功".into());
    };

    sync_slot(&host.root, remote, &hash, slot, || {
        let choice = prompt(host, ui, "conflict", &title, &title, &[])?;
        match choice[0].as_str() {
            "remote" => Ok(ConflictChoice::UseRemote),
            "local" => Ok(ConflictChoice::KeepLocal),
            _ => Err(CANCEL.into()),
        }
    })
}

pub(super) fn sync_slot(
    root: &Path,
    remote: WebDavProvider,
    hash: &str,
    slot: u32,
    resolve: impl FnOnce() -> Result<ConflictChoice, String>,
) -> Result<String, String> {
    if !matches!(slot, 0..=9 | AUTO_SLOT | BATTERY) {
        return Err(CANCEL.into());
    }
    let id = nes_id(hash).ok_or("无效的游戏标识")?;
    let rom = crate::library::rom(root, hash);
    if hash_file(&rom).map_err(|_| "本地游戏不可用")? != hash {
        return Err("游戏内容已变化".into());
    }
    let (core, size) = super::session::probe_slot(root, &rom, slot == BATTERY)?;
    let local = Store::open(root, hash, &core)?;
    let engine = SyncEngine::new(Mobile {
        remote,
        local,
        game: hash.into(),
        core,
        slot,
        size,
    });
    let mut status = engine.sync(&id, slot, None).map_err(message)?;
    if status == SyncStatus::Conflict {
        status = engine.sync(&id, slot, Some(resolve()?)).map_err(message)?;
    }
    Ok(match status {
        SyncStatus::LocalOnly => "两端都没有该存档",
        SyncStatus::Synced if slot == BATTERY => "原生存档已同步",
        SyncStatus::Synced if slot == AUTO_SLOT => "自动档已同步",
        SyncStatus::Synced => "已同步，进入游戏后可从暂停页读档",
        _ => "同步未完成",
    }
    .into())
}
