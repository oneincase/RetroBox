use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};

fn server(responses: Vec<(&'static str, u16, Vec<u8>)>) -> (String, thread::JoinHandle<Vec<u8>>) {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let mut uploaded = vec![];
        for (expected, status, body) in responses {
            let (mut stream, _) = socket.accept().unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut headers = String::new();
            while reader.read_line(&mut headers).unwrap() > 0 && !headers.ends_with("\r\n\r\n") {}
            let headers = headers.to_ascii_lowercase();
            assert!(headers.contains(expected), "{headers}");
            assert!(headers.contains("authorization: basic "));
            if let Some(size) = headers
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
            {
                uploaded.resize(size.parse().unwrap(), 0);
                reader.read_exact(&mut uploaded).unwrap();
            }
            write!(stream,"HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\nETag: \"v1\"\r\n\r\n",body.len()).unwrap();
            stream.write_all(&body).unwrap();
        }
        uploaded
    });
    (url, worker)
}
fn client(root: &std::path::Path, url: &str, key: &str) -> SyncEngine<WebDavProvider> {
    SyncEngine::new(WebDavProvider::new(root, url, "test".into(), "pw".into(), key.into()).unwrap())
}
fn temp() -> PathBuf {
    std::env::temp_dir().join(format!("rb-dav-{}", rand::random::<u64>()))
}

#[test]
fn two_clients_transfer_encrypted_save() {
    let root = temp();
    let data = std::env::var_os("RETROBOX_SYNC_FIXTURE")
        .map(|p| fs::read(p).unwrap())
        .unwrap_or_else(|| b"private\nsave\0payload".to_vec());
    let a = SaveArtifact::new("nds-test", "nds", "core", 0, data);
    let (url, worker) = server(vec![
        ("get /nds-test_slot0.sav", 404, vec![]),
        ("if-none-match: *", 201, vec![]),
    ]);
    let host = client(&root.join("a"), &url, "shared");
    host.save_local(&a).unwrap();
    assert_eq!(host.sync("nds-test", 0, None).unwrap(), SyncStatus::Synced);
    let body = worker.join().unwrap();
    assert!(body.starts_with(b"RBX1"));
    assert!(!body.windows(12).any(|w| w == b"private\nsave"));
    let (url, worker) = server(vec![("get ", 200, body.clone()), ("get ", 200, body)]);
    let peer = root.join("b");
    assert!(matches!(
        client(&peer, &url, "wrong").sync("nds-test", 0, None),
        Err(SyncError::Crypto(_))
    ));
    let peer = client(&peer, &url, "shared");
    assert!(peer.load_local("nds-test", 0).unwrap().is_none());
    assert_eq!(peer.sync("nds-test", 0, None).unwrap(), SyncStatus::Synced);
    assert_eq!(
        peer.load_local("nds-test", 0).unwrap().unwrap().bytes,
        a.bytes
    );
    worker.join().unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_decision_auth_failure_and_offline_preserve_local() {
    let root = temp();
    let remote = |v| {
        EnvelopeKey::from_password("shared")
            .encrypt(&encode_artifact(&SaveArtifact::new(
                "game",
                "nds",
                "core",
                0,
                vec![v],
            )))
            .unwrap()
    };
    let (url, worker) = server(vec![
        ("get ", 401, vec![]),
        ("get ", 200, remote(2)),
        ("get ", 200, remote(3)),
        ("get ", 200, remote(3)),
        ("get ", 200, remote(3)),
        ("if-match: \"v1\"", 412, vec![]),
        ("get ", 200, remote(3)),
        ("get ", 200, remote(3)),
    ]);
    let engine = client(&root, &url, "shared");
    engine
        .save_local(&SaveArtifact::new("game", "nds", "core", 0, vec![1]))
        .unwrap();
    let run = |choice| engine.sync("game", 0, choice);
    assert!(matches!(run(None), Err(SyncError::Unauthorized)));
    for _ in 0..2 {
        assert_eq!(run(None).unwrap(), SyncStatus::Conflict);
        assert!(matches!(
            run(Some(ConflictChoice::KeepLocal)),
            Err(SyncError::Changed)
        ));
        assert_eq!(engine.load_local("game", 0).unwrap().unwrap().bytes, [1]);
    }
    assert_eq!(run(None).unwrap(), SyncStatus::Conflict);
    assert_eq!(
        run(Some(ConflictChoice::UseRemote)).unwrap(),
        SyncStatus::Synced
    );
    worker.join().unwrap();
    assert!(matches!(run(None), Err(SyncError::Network(_))));
    assert_eq!(engine.load_local("game", 0).unwrap().unwrap().bytes, [3]);
    assert_eq!(fs::read(root.join("backups/game_slot0.sav")).unwrap(), [1]);
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn unsafe_settings_rejected() {
    for (url, key) in [
        ("http://192.168.1.12", "x"),
        ("https://example.com", ""),
        ("https://example.com", "prototype-change-me"),
    ] {
        assert!(
            WebDavProvider::new(temp(), url, String::new(), String::new(), key.into()).is_err()
        );
    }
}

#[test]
fn webdav_has_local_forwards_without_network_through_box() {
    let root = temp();
    // 使用不可达本地端口：验证 has_local 仅 stat 本地文件而不发起 HTTP 请求。
    let provider: Box<dyn SyncProvider + Send + Sync> = Box::new(
        WebDavProvider::new(
            &root,
            "https://127.0.0.1:1",
            String::new(),
            String::new(),
            "shared".into(),
        )
        .unwrap(),
    );
    let engine = SyncEngine::new(provider);
    assert!(!engine.has_local("nds-test", 0));
    engine
        .save_local(&SaveArtifact::new("nds-test", "nds", "core", 0, vec![1]))
        .unwrap();
    assert!(engine.has_local("nds-test", 0));
    assert!(!engine.has_local("nds-test", 1));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rotate_encryption_reencrypts_webdav_save_end_to_end() {
    let root = temp();
    let old_key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let new_key = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    let artifact = SaveArtifact::new("g1", "snes", "snes9x", 0, b"ROTATED_PAYLOAD".to_vec());
    let old_ciphertext = EnvelopeKey::from_password(old_key)
        .encrypt(&encode_artifact(&artifact))
        .unwrap();

    // Server expects: GET (returns old ciphertext + ETag "v1"), PUT with If-Match: "v1" (captures new ciphertext),
    // then GET (serves captured new ciphertext) when verified by a peer.
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let expected_old = old_ciphertext.clone();
    let srv = thread::spawn(move || {
        let mut stored = expected_old;
        for step in 0..3 {
            let (mut stream, _) = socket.accept().unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut headers = String::new();
            while reader.read_line(&mut headers).unwrap() > 0 && !headers.ends_with("\r\n\r\n") {}
            let lower = headers.to_ascii_lowercase();
            if step == 0 || step == 2 {
                assert!(lower.starts_with("get /g1_slot0.sav"), "{headers}");
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\nETag: \"v1\"\r\n\r\n",
                    stored.len()
                )
                .unwrap();
                stream.write_all(&stored).unwrap();
            } else {
                assert!(lower.starts_with("put /g1_slot0.sav"), "{headers}");
                assert!(lower.contains("if-match: \"v1\""), "{headers}");
                let len: usize = lower
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                stored.resize(len, 0);
                reader.read_exact(&mut stored).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\nETag: \"v2\"\r\n\r\n"
                )
                .unwrap();
            }
        }
        stored
    });

    let report = migrate_webdav_encryption(
        &root,
        &url,
        "alice".into(),
        "pw".into(),
        old_key,
        new_key,
        &[("g1".into(), 0), ("g1".into(), 0)],
    )
    .unwrap();
    assert_eq!(
        report,
        RotationMigrationReport {
            migrated: 1,
            skipped_missing: 0,
            failed: 0,
        }
    );

    // Peer using new key decrypts rotated remote save cleanly; old key no longer decrypts it.
    let peer = client(&root.join("peer"), &url, new_key);
    assert_eq!(peer.sync("g1", 0, None).unwrap(), SyncStatus::Synced);
    assert_eq!(
        peer.load_local("g1", 0).unwrap().unwrap().bytes,
        b"ROTATED_PAYLOAD"
    );
    let body = srv.join().unwrap();
    assert!(EnvelopeKey::from_password(old_key).decrypt(&body).is_err());
    let _ = fs::remove_dir_all(root);
}

#[derive(Default)]
struct TestStore(std::sync::Mutex<std::collections::HashMap<String, String>>);
impl retrobox_domain::credentials::CredentialStore for TestStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

#[test]
fn rotation_retries_lost_put_response_for_remote_only_slot_without_replacing_old_key_early() {
    use retrobox_domain::credentials::CredentialStore;
    let root = temp();
    let store = TestStore::default();
    let original = crate::pairing::new_key();
    store.set(crate::pairing::KEY, &original).unwrap();
    let artifact = SaveArtifact::new("remote-only", "nes", "core", 9, vec![2, 7, 1]);
    let mut body = EnvelopeKey::from_password(&original)
        .encrypt(&encode_artifact(&artifact))
        .unwrap();
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/dav", socket.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let inventory = br#"<D:multistatus xmlns:D="DAV:">
            <D:response><D:href>/dav/</D:href><D:propstat><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
            <D:response><D:href>/dav/remote-only_slot9.sav</D:href><D:propstat><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
        </D:multistatus>"#;
        for method in [
            "propfind", "get", "put", "propfind", "get", "get", "propfind",
        ] {
            let (mut stream, _) = socket.accept().unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut headers = String::new();
            while reader.read_line(&mut headers).unwrap() > 0 && !headers.ends_with("\r\n\r\n") {}
            let headers = headers.to_ascii_lowercase();
            assert!(headers.starts_with(method));
            let mut payload = vec![
                0;
                headers
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .map(|v| v.parse::<usize>().unwrap())
                    .unwrap_or_default()
            ];
            reader.read_exact(&mut payload).unwrap();
            if method == "put" {
                assert!(headers.contains("if-match: \"v1\""));
                body = payload;
                continue; // 已保存新密文，模拟响应到达客户端前断线
            }
            let (code, data): (u16, &[u8]) = if method == "propfind" {
                assert!(headers.contains("depth: 1"));
                (207, inventory)
            } else {
                assert!(headers.starts_with("get /dav/remote-only_slot9.sav "));
                (200, &body)
            };
            write!(stream,"HTTP/1.1 {code} OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",data.len()).unwrap();
            stream.write_all(data).unwrap();
        }
        body
    });
    let rotate =
        || WebDavProvider::rotate_pairing_key(&store, &root, &url, "user".into(), "pw".into());
    assert!(rotate().is_err());
    assert!(rotation_pending(&store).unwrap());
    assert_eq!(store.get(crate::pairing::KEY).unwrap().unwrap(), original);
    assert!(
        WebDavProvider::rotate_pairing_key(&store, &root, &url, "other".into(), "pw".into())
            .is_err()
    );
    assert_eq!(rotate().unwrap(), 1);
    assert!(!rotation_pending(&store).unwrap());
    let current = store.get(crate::pairing::KEY).unwrap().unwrap();
    assert_ne!(current, original);
    let decrypted = EnvelopeKey::from_password(current)
        .decrypt(&worker.join().unwrap())
        .unwrap();
    assert_eq!(decrypted, encode_artifact(&artifact));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rotation_refuses_incomplete_webdav_inventory_before_staging() {
    use retrobox_domain::credentials::CredentialStore;
    let root = temp();
    let store = TestStore::default();
    let original = crate::pairing::new_key();
    store.set(crate::pairing::KEY, &original).unwrap();
    let (url, worker) = server(vec![("propfind", 207, b"<multistatus/>".to_vec())]);
    assert!(
        WebDavProvider::rotate_pairing_key(&store, &root, &url, "a".into(), "b".into()).is_err()
    );
    assert_eq!(store.get(crate::pairing::KEY).unwrap().unwrap(), original);
    assert!(!rotation_pending(&store).unwrap());
    worker.join().unwrap();
    fs::remove_dir_all(root).unwrap();
}
