//! Only the non-secret generation is published in prefs. A failed write cannot
//! pair an old URL with a newly staged password, including after restart.
use super::*;
use retrobox_domain::save::hash_bytes;
use retrobox_sync::sync::{rotation_pending, MANUAL_PENDING};
use std::sync::Mutex;

fn account_id(p: &AppPrefs) -> String {
    hash_bytes(
        &serde_json::to_vec(&(
            p.webdav_url.trim().trim_end_matches('/'),
            p.webdav_user.trim(),
        ))
        .unwrap(),
    )
}

fn names(p: &AppPrefs) -> [String; 2] {
    let suffix = format!(
        "{}.{}",
        account_id(p),
        p.webdav_generation.as_deref().unwrap()
    );
    [
        format!("{SECRET_WEBDAV_PASSWORD}.{suffix}"),
        format!("{SECRET_SYNC_PASSPHRASE}.{suffix}"),
    ]
}

pub(super) fn read_secrets(
    p: &AppPrefs,
    store: &dyn CredentialStore,
) -> Result<(String, Option<String>), String> {
    if p.webdav_generation.is_none() {
        return Ok((
            store.get(SECRET_WEBDAV_PASSWORD)?.unwrap_or_default(),
            store
                .get(SECRET_SYNC_PASSPHRASE)?
                .filter(|s| !s.trim().is_empty()),
        ));
    }
    let [pw, key] = names(p);
    let read = |k: &str| {
        store
            .get(k)?
            .and_then(|v| v.strip_prefix("v1:").map(str::to_owned))
            .ok_or_else(|| "账户凭据不完整，请检查系统密钥库".to_owned())
    };
    Ok((read(&pw)?, Some(read(&key)?).filter(|v| !v.is_empty())))
}

fn effective(store: &dyn CredentialStore, manual: Option<String>) -> Result<String, String> {
    if let Some(key) = manual {
        return Ok(key);
    }
    store
        .get(pairing::KEY)?
        .ok_or_else(|| "请填写存档口令或先配对设备".to_owned())
}

pub(crate) fn account_inputs(
    p: &AppPrefs,
    store: &dyn CredentialStore,
    same: bool,
    pw: String,
    key: String,
) -> Result<(String, String), String> {
    let (old_pw, old_key) = if same {
        read_secrets(p, store)?
    } else {
        Default::default()
    };
    let password = if pw.is_empty() { old_pw } else { pw };
    let manual = if key.trim().is_empty() {
        old_key
    } else {
        Some(key)
    };
    Ok((password, effective(store, manual)?))
}

fn publish(root: &Path, prefs: &Mutex<AppPrefs>, next: &AppPrefs) -> Result<(), String> {
    let _disk = PREFS_DISK.lock().map_err(|_| "prefs lock")?;
    let mut snapshot = prefs.lock().unwrap().clone();
    snapshot.copy_account(next);
    snapshot.write_snapshot(root)?;
    prefs.lock().unwrap().copy_account(next);
    Ok(())
}

fn stage(
    store: &dyn CredentialStore,
    next: &AppPrefs,
    pw: &str,
    manual: &str,
) -> Result<(), String> {
    let [password, key] = names(next);
    store.set(&password, &format!("v1:{pw}"))?;
    store.set(&key, &format!("v1:{manual}"))?;
    let (saved, phrase) = read_secrets(next, store)?;
    if saved != pw || phrase.as_deref().unwrap_or_default() != manual {
        return Err("密钥库写入校验失败".into());
    }
    Ok(())
}

fn discard(store: &dyn CredentialStore, p: &AppPrefs) {
    for name in names(p) {
        let _ = store.delete(&name);
    }
}

pub(crate) fn save_account(
    root: &Path,
    prefs: &Mutex<AppPrefs>,
    store: &dyn CredentialStore,
    url: String,
    user: String,
    pw: String,
    key: String,
) -> Result<(), String> {
    if [
        "RETROBOX_WEBDAV_URL",
        "RETROBOX_WEBDAV_PASSWORD",
        "RETROBOX_SYNC_PASSWORD",
    ]
    .iter()
    .any(|name| env::var_os(name).is_some())
    {
        return Err("环境变量正在覆盖同步配置，请先移除覆盖再保存".into());
    }
    let current = prefs.lock().unwrap().clone();
    let mut next = current.clone();
    next.webdav_url = url;
    next.webdav_user = user;
    next.sync_mode = "webdav".into();
    let same = account_id(&next) == account_id(&current) && !current.webdav_url.trim().is_empty();
    let pending = store.get(MANUAL_PENDING)?;
    if pending.is_none() && rotation_pending(store)? {
        return Err("请先使用原账户完成配对密钥轮换".into());
    }
    let (old_pw, old_manual) = if same {
        read_secrets(&current, store)?
    } else {
        Default::default()
    };
    let (password, manual) = if let Some(marker) = &pending {
        let (scope, generation) = marker.split_once(':').ok_or("口令迁移记录损坏")?;
        if !same || scope != account_id(&current) {
            return Err("请先在原账户继续口令迁移".into());
        }
        next.webdav_generation = Some(generation.into());
        if next.webdav_generation == current.webdav_generation {
            store.delete(MANUAL_PENDING)?;
            return Err("上次迁移已完成，请重新保存配置".into());
        }
        let saved = read_secrets(&next, store)?;
        if (!pw.is_empty() && pw != saved.0) || (!key.is_empty() && Some(&key) != saved.1.as_ref())
        {
            return Err("请留空凭据或使用上次的凭据继续迁移".into());
        }
        saved
    } else {
        if !same && !current.webdav_url.is_empty() && pw.is_empty() && !next.webdav_user.is_empty()
        {
            return Err("更换账户请重新输入 WebDAV 密码".into());
        }
        next.webdav_generation = Some(format!("{:032x}", rand::random::<u128>()));
        (
            if pw.is_empty() { old_pw } else { pw },
            if key.trim().is_empty() {
                old_manual.clone()
            } else {
                Some(key)
            },
        )
    };
    let new_key = effective(store, manual.clone())?;
    let local = next.local_sync_dir.as_deref().unwrap_or(root);
    let provider = |phrase| {
        WebDavProvider::new(
            local,
            &next.webdav_url,
            next.webdav_user.clone(),
            password.clone(),
            phrase,
        )
        .map_err(|_| "WebDAV 地址或口令无效".to_string())
    };
    let dav = provider(new_key.clone())?;
    dav.test_connection()
        .map_err(|_| "WebDAV 连接验证失败，请检查地址和凭据")?;
    let old_key = match (same, old_manual) {
        (false, _) => None,
        (true, Some(key)) => Some(key),
        (true, None) => store.get(pairing::KEY)?,
    };
    let migrate = old_key.filter(|old| old != &new_key);
    if migrate.is_none() {
        if pending.is_some() {
            return Err("请恢复迁移前的密钥".into());
        }
        dav.verify_account()?;
    }
    let mut in_progress = pending.is_some();
    let result = (|| {
        if !in_progress {
            stage(store, &next, &password, manual.as_deref().unwrap_or(""))?;
        }
        if let Some(old) = migrate {
            // Fail before touching the server if the preference directory is unwritable.
            let _probe = tempfile::NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
            if AppPrefs::path(root).is_dir() {
                return Err("偏好配置路径不可写".into());
            }
            let marker = format!(
                "{}:{}",
                account_id(&next),
                next.webdav_generation.as_deref().unwrap()
            );
            provider(old)?.migrate_passphrase(&dav, in_progress, || {
                store.set(MANUAL_PENDING, &marker)?;
                in_progress = true;
                Ok(())
            })?;
        }
        publish(root, prefs, &next)?;
        if in_progress {
            store.delete(MANUAL_PENDING)?;
        }
        Ok(())
    })();
    if result.is_err() && !in_progress {
        discard(store, &next);
    } else if result.is_ok() && current.webdav_generation.is_some() {
        // Retire only the previous committed generation after the new one is durable.
        discard(store, &current);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Default)]
    struct Store {
        values: Mutex<BTreeMap<String, String>>,
        reject_key: AtomicBool,
    }
    impl CredentialStore for Store {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            Ok(self.values.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            if self.reject_key.load(Ordering::Relaxed) && key.starts_with("sync-passphrase.") {
                return Err("injected".into());
            }
            self.values.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), String> {
            self.values.lock().unwrap().remove(key);
            Ok(())
        }
    }

    fn empty_account() -> (String, std::thread::JoinHandle<()>) {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/dav", socket.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            for method in ["GET", "PROPFIND"] {
                let (mut conn, _) = socket.accept().unwrap();
                let mut reader = BufReader::new(&mut conn);
                let mut headers = String::new();
                while reader.read_line(&mut headers).unwrap() > 0 && !headers.ends_with("\r\n\r\n")
                {
                }
                assert!(headers.starts_with(method));
                let size = headers
                    .to_lowercase()
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("content-length: ")
                            .and_then(|s| s.parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                reader.read_exact(&mut vec![0; size]).unwrap();
                let (code, data) = if method == "GET" {
                    (404, "")
                } else {
                    (
                        207,
                        r#"<D:multistatus xmlns:D="DAV:"><D:response><D:href>/dav/</D:href><D:propstat><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>"#,
                    )
                };
                write!(
                    conn,
                    "HTTP/1.1 {code} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                    data.len()
                )
                .unwrap();
            }
        });
        (url, handle)
    }

    #[test]
    fn account_publication_survives_failed_second_secret_failed_prefs_and_stale_writes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = Store::default();
        let previous = AppPrefs {
            sync_mode: "webdav".into(),
            webdav_url: "https://example.invalid".into(),
            webdav_user: "first".into(),
            ..Default::default()
        };
        previous.save_atomic(root).unwrap();
        store.set(SECRET_WEBDAV_PASSWORD, "previous").unwrap();
        store.set(SECRET_SYNC_PASSPHRASE, "prior").unwrap();
        let prefs = Mutex::new(previous.clone());
        let change = || {
            let (url, server) = empty_account();
            let result = save_account(
                root,
                &prefs,
                &store,
                url,
                "second".into(),
                "next-auth-value".into(),
                "next-encryption-value".into(),
            );
            server.join().unwrap();
            result
        };
        store.reject_key.store(true, Ordering::Relaxed);
        assert_eq!(change().unwrap_err(), "injected");
        assert_eq!(store.values.lock().unwrap().len(), 2);
        assert_eq!(AppPrefs::load(root), previous);
        store.reject_key.store(false, Ordering::Relaxed);
        let target = AppPrefs::path(root);
        let backup = root.join("original");
        fs::rename(&target, &backup).unwrap();
        fs::create_dir(&target).unwrap();
        assert!(change().is_err());
        assert_eq!(*prefs.lock().unwrap(), previous);
        assert_eq!(store.values.lock().unwrap().len(), 2);
        fs::remove_dir(&target).unwrap();
        fs::rename(&backup, &target).unwrap();
        assert_eq!(
            read_secrets(&AppPrefs::load(root), &store).unwrap().0,
            "previous"
        );
        assert!(account_inputs(&previous, &store, false, String::new(), String::new()).is_err());
        change().unwrap();
        let committed = AppPrefs::load(root);
        assert_eq!(committed.webdav_user, "second");
        assert_eq!(
            resolve_webdav_params(root, &previous, &store).err(),
            Some("changed")
        );
        assert_eq!(
            resolve_webdav_params(root, &committed, &store)
                .unwrap()
                .unwrap()
                .username,
            "second"
        );
        assert_eq!(
            read_secrets(&committed, &store).unwrap(),
            (
                "next-auth-value".into(),
                Some("next-encryption-value".into())
            )
        );
        assert!(!fs::read_to_string(target).unwrap().contains("next-"));
        previous.save_atomic(root).unwrap();
        assert_eq!(AppPrefs::load(root), committed);
        store.set(MANUAL_PENDING, "other-account:pending").unwrap();
        assert_eq!(
            build_sync_provider(root, &committed, &store).err(),
            Some("changed")
        );
        assert!(save_account(
            root,
            &prefs,
            &store,
            previous.webdav_url.clone(),
            "first".into(),
            "pw".into(),
            "other".into()
        )
        .is_err());
        assert_eq!(AppPrefs::load(root), committed);
        store.delete(MANUAL_PENDING).unwrap();
        let mut wrong = committed.clone();
        wrong.webdav_user = "third".into();
        assert!(read_secrets(&wrong, &store).is_err());
        store.delete(&names(&committed)[1]).unwrap();
        assert!(read_secrets(&committed, &store).is_err());
    }
}
