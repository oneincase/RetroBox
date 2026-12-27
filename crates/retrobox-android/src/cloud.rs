//! Explicit, single-slot sync from the library worker. No credentials in Slint properties.
use super::session::Host;
use crate::{
    saves::{Store, BATTERY},
    transfer::Mobile,
};
use jni::objects::{JString, JValue};
use retrobox_domain::{
    credentials::CredentialStore,
    save::{hash_file, AUTO_SLOT},
};
use retrobox_sync::{
    pairing,
    sync::{battery::nes_id, ConflictChoice, SyncEngine, SyncError, SyncStatus, WebDavProvider},
};
use std::{path::Path, sync::atomic::Ordering};

const ACCOUNT: &str = "android-webdav-v1";
const LOCKED: &str = "安全存储不可用，请解锁设备后重试";
const CANCEL: &str = "已取消，同步未执行";

pub(super) fn prompt(host: &Host, page: &str, detail: &str) -> Result<Vec<String>, String> {
    if host.destroyed.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    let mut env = host.vm.attach_current_thread().map_err(|_| CANCEL)?;
    let answer = env.with_local_frame(8, |env| -> jni::errors::Result<String> {
        let p = env.new_string(page)?;
        let d = env.new_string(detail)?;
        let raw = env
            .call_method(
                &host.activity,
                "syncPrompt",
                "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&p), JValue::Object(&d)],
            )?
            .l()?;
        let j = JString::from(raw);
        let s = String::from(env.get_string(&j)?);
        Ok(s)
    });
    if answer.is_err() {
        let _ = env.exception_clear();
    }
    let fields: Vec<String> =
        serde_json::from_str(&answer.map_err(|_| CANCEL)?).map_err(|_| CANCEL)?;
    if fields.is_empty() || host.destroyed.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    Ok(fields)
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

pub fn run(host: &Host, target: Option<(String, String)>) -> Result<String, String> {
    let mut slot = 0;
    if let Some((hash, title)) = &target {
        let choice = prompt(host, "slots", title)?;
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
                .map(|h| &h[..12])
                .collect::<Vec<_>>()
                .join(",");
            let selected = prompt(host, "backups", &labels)?;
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
        let paired = store.get(pairing::KEY).map_err(|_| LOCKED)?.is_some();
        let action = prompt(
            host,
            "settings",
            if paired {
                "同步设置 · 已配对"
            } else {
                "同步设置 · 未配对"
            },
        )?;
        match action[0].as_str() {
            "pair" => {
                let form = prompt(host, "pair", "")?;
                if form.len() != 3 {
                    return Err(CANCEL.into());
                }
                pairing::join(&form[0], &form[2], &store).map_err(|e| match e {
                    "storage" => LOCKED,
                    "different" => "已配对其他设备，请先解除本机配对",
                    _ => "配对失败，请检查局域网地址和配对码",
                })?;
                key(&store)?;
                return Ok("已配对，请配置 WebDAV".into());
            }
            "remove" => {
                prompt(host, "remove", "")?;
                store.delete(ACCOUNT).map_err(|_| LOCKED)?;
                pairing::unpair(&store).map_err(|_| LOCKED)?;
                return Ok("本机已解除配对，保留本地存档".into());
            }
            "account" => {
                let secret = key(&store)?;
                let form: [String; 3] = prompt(host, "account", "")?
                    .try_into()
                    .map_err(|_| CANCEL)?;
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
        let choice = prompt(host, "conflict", &title)?;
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
