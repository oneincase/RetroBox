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

fn lost_response_server(
    mut body: Vec<u8>,
    methods: &'static [&'static str],
) -> (String, thread::JoinHandle<Vec<u8>>) {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/dav", socket.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let inventory = br#"<D:multistatus xmlns:D="DAV:">
            <D:response><D:href>/dav/</D:href><D:propstat><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
            <D:response><D:href>/dav/remote-only_slot9.sav</D:href><D:propstat><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
        </D:multistatus>"#;
        for method in methods {
            let (mut stream, _) = socket.accept().unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut headers = String::new();
            while reader.read_line(&mut headers).unwrap() > 0 && !headers.ends_with("\r\n\r\n") {}
            let headers = headers.to_ascii_lowercase();
            assert!(headers.starts_with(*method));
            let mut payload = vec![
                0;
                headers
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .map(|v| v.parse::<usize>().unwrap())
                    .unwrap_or_default()
            ];
            reader.read_exact(&mut payload).unwrap();
            if *method == "put" {
                assert!(headers.contains("if-match: \"v1\""));
                body = payload;
                continue; // 已保存新密文，模拟响应到达客户端前断线
            }
            let (code, data): (u16, &[u8]) = if *method == "propfind" {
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
    (url, worker)
}

#[test]
fn manual_migration_does_not_stage_or_write_with_unreadable_later_slot() {
    let root = temp();
    let old = crate::pairing::new_key();
    let a = SaveArtifact::new("first", "nes", "core", 1, vec![3, 5]);
    let valid = EnvelopeKey::from_password(&old)
        .encrypt(&encode_artifact(&a))
        .unwrap();
    let listing = br#"<D:multistatus xmlns:D="DAV:">
        <D:response><D:href>/</D:href><D:status>HTTP/1.1 200 OK</D:status></D:response>
        <D:response><D:href>/first_slot1.sav</D:href><D:status>HTTP/1.1 200 OK</D:status></D:response>
        <D:response><D:href>/second_slot2.sav</D:href><D:status>HTTP/1.1 200 OK</D:status></D:response>
    </D:multistatus>"#;
    let (url, worker) = server(vec![
        ("propfind", 207, listing.to_vec()),
        ("get /first_slot1.sav", 200, valid),
        ("get /second_slot2.sav", 200, vec![0; 24]),
    ]);
    let dav = |pass| WebDavProvider::new(&root, &url, "user".into(), "pw".into(), pass).unwrap();
    let result = dav(old).migrate_passphrase(&dav(crate::pairing::new_key()), false, || {
        panic!("premature write")
    });
    assert!(result.unwrap_err().contains("无法验证"));
    worker.join().unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn manual_migration_resumes_after_conditional_put_and_verifies_new_ciphertext() {
    let root = temp();
    let a = SaveArtifact::new("remote-only", "nes", "core", 9, vec![3, 5]);
    let encoded = encode_artifact(&a);
    let old = crate::pairing::new_key();
    let next = crate::pairing::new_key();
    let body = EnvelopeKey::from_password(&old).encrypt(&encoded).unwrap();
    let (url, worker) = lost_response_server(
        body,
        &[
            "propfind", "get", "get", "put", "propfind", "get", "get", "get", "get", "propfind",
        ],
    );
    let dav = |pass| WebDavProvider::new(&root, &url, "user".into(), "pw".into(), pass).unwrap();
    let before = dav(old);
    let after = dav(next.clone());
    let mut staged = false;
    assert!(before
        .migrate_passphrase(&after, false, || {
            staged = true;
            Ok(())
        })
        .is_err());
    assert!(staged);
    before.migrate_passphrase(&after, true, || Ok(())).unwrap();
    let uploaded = worker.join().unwrap();
    assert_eq!(
        EnvelopeKey::from_password(next).decrypt(&uploaded).unwrap(),
        encoded
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rotation_retries_lost_put_response_for_remote_only_slot_without_replacing_old_key_early() {
    use retrobox_domain::credentials::CredentialStore;
    let root = temp();
    let store = TestStore::default();
    let original = crate::pairing::new_key();
    store.set(crate::pairing::KEY, &original).unwrap();
    let artifact = SaveArtifact::new("remote-only", "nes", "core", 9, vec![2, 7, 1]);
    let body = EnvelopeKey::from_password(&original)
        .encrypt(&encode_artifact(&artifact))
        .unwrap();
    let (url, worker) = lost_response_server(
        body,
        &[
            "propfind", "get", "put", "propfind", "get", "get", "propfind",
        ],
    );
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

/// 测试用凭据只保留到外层 TemporaryDirectory 关闭，模拟应用重启。
struct FixtureStore(PathBuf);
impl retrobox_domain::credentials::CredentialStore for FixtureStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        match fs::read_to_string(self.0.join(key)) {
            Ok(value) => Ok(Some(value)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        fs::create_dir_all(&self.0).map_err(|e| e.to_string())?;
        fs::write(self.0.join(key), value).map_err(|e| e.to_string())
    }
    fn delete(&self, key: &str) -> Result<(), String> {
        fs::remove_file(self.0.join(key)).map_err(|e| e.to_string())
    }
}

// 仅测试构建、指定回环端口使用临时 CA，仍校验证书链和主机名。
pub(super) fn fixture_client(
    builder: reqwest::blocking::ClientBuilder,
    url: &reqwest::Url,
) -> reqwest::blocking::ClientBuilder {
    let Some(dir) = std::env::var_os("RETROBOX_TEST_DAV_ROOT") else {
        return builder;
    };
    let Ok(port) = std::env::var("RETROBOX_TEST_DAV_PORT") else {
        return builder;
    };
    if url.as_str().trim_end_matches('/') != format!("https://127.0.0.1:{port}/dav") {
        return builder;
    }
    let ca = fs::read(PathBuf::from(dir).join("ca.pem")).unwrap();
    builder
        .no_proxy()
        .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
}

#[test]
#[ignore = "run python3 prototype/scripts/verify-webdav-https.py"]
fn https_rotation_restart() {
    use retrobox_domain::credentials::CredentialStore;
    let root = PathBuf::from(std::env::var_os("RETROBOX_TEST_DAV_ROOT").unwrap());
    let port: u16 = std::env::var("RETROBOX_TEST_DAV_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let url = format!("https://127.0.0.1:{port}/dav");
    let (a, b) = (FixtureStore(root.join("a")), FixtureStore(root.join("b")));
    let connect =
        |s: &FixtureStore| client(&s.0, &url, &s.get(crate::pairing::KEY).unwrap().unwrap());
    let rotate = || WebDavProvider::rotate_pairing_key(&a, &a.0, &url, "test".into(), "pw".into());
    let save = |id: &str, slot, v| SaveArtifact::new(id, "nes", "test", slot, vec![v; 256]);
    match std::env::var("RETROBOX_TEST_DAV_PHASE").unwrap().as_str() {
        "seed" => {
            crate::pairing::pair_loopback(&a, &b);
            let alice = connect(&a);
            let bob = connect(&b);
            alice.provider.test_connection().unwrap();
            alice.save_local(&save("home", 9, 1)).unwrap();
            assert_eq!(alice.sync("home", 9, None).unwrap(), SyncStatus::Synced);
            bob.sync("home", 9, None).unwrap();
            assert_eq!(
                bob.load_local("home", 9).unwrap().unwrap().bytes,
                vec![1; 256]
            );
            bob.save_local(&save("home", 9, 2)).unwrap();
            assert_eq!(bob.sync("home", 9, None).unwrap(), SyncStatus::Conflict);
            bob.sync("home", 9, Some(ConflictChoice::KeepLocal))
                .unwrap();
            let backup = bob
                .list_backups()
                .into_iter()
                .find(|s| s.file_name != "home_slot9")
                .unwrap();
            assert_eq!(
                bob.restore_backup(&backup.file_name).unwrap().bytes,
                vec![1; 256]
            );
            bob.save_local(&save("away", 99, 3)).unwrap();
            bob.sync("away", 99, None).unwrap();
            assert!(alice.load_local("away", 99).unwrap().is_none());
        }
        "interrupt" => {
            assert!(rotate().is_err());
            assert!(rotation_pending(&a).unwrap());
            assert!(a.get(crate::pairing::KEY).unwrap() == b.get(crate::pairing::KEY).unwrap());
        }
        "resume" => {
            assert!(rotation_pending(&a).unwrap());
            assert_eq!(rotate().unwrap(), 2);
            assert!(!rotation_pending(&a).unwrap());
            assert!(matches!(
                connect(&b).sync("home", 9, None),
                Err(SyncError::Crypto(_))
            ));
            crate::pairing::unpair(&b).unwrap();
            crate::pairing::pair_loopback(&a, &b);
            let bob = connect(&b);
            assert_eq!(bob.sync("home", 9, None).unwrap(), SyncStatus::Conflict);
            bob.sync("home", 9, Some(ConflictChoice::UseRemote))
                .unwrap();
            assert_eq!(
                bob.load_local("home", 9).unwrap().unwrap().bytes,
                vec![2; 256]
            );
            let alice = connect(&a);
            alice.sync("away", 99, None).unwrap();
            assert_eq!(
                alice.load_local("away", 99).unwrap().unwrap().bytes,
                vec![3; 256]
            );
        }
        _ => panic!("unknown fixture stage"),
    }
}

#[test]
fn latest_rechecks_after_412_and_preserves_local_progress() {
    let root = tempfile::tempdir().unwrap();
    let mut local = SaveArtifact::new("game", "nes", "core@new", 0, vec![2]);
    local.updated_at = 1_700_000_000_000_001;
    let remote = |v| {
        let mut state = SaveArtifact::new("game", "nes", "core@old", 0, vec![v]);
        state.updated_at = local.updated_at - 2 + u64::from(v);
        EnvelopeKey::from_password("shared")
            .encrypt(&encode_artifact(&state))
            .unwrap()
    };
    let (url, worker) = server(vec![
        ("get ", 200, remote(1)),
        ("if-match: \"v1\"", 412, vec![]),
        ("get ", 200, remote(3)),
    ]);
    let engine = client(root.path(), &url, "shared");
    engine.save_local(&local).unwrap();
    assert_eq!(engine.sync_latest("game", 0).unwrap(), SyncStatus::Synced);
    worker.join().unwrap();
    assert_eq!(engine.load_local("game", 0).unwrap().unwrap().bytes, [3]);
    assert!(engine
        .list_backups()
        .iter()
        .any(|b| b.updated_at == local.updated_at));
}

#[test]
fn latest_tie_is_stable_in_both_directions() {
    let mut a = SaveArtifact::new("game", "nes", "core@old", 0, vec![7]);
    let mut b = SaveArtifact::new("game", "nes", "core@new", 0, vec![8]);
    a.updated_at = 1_700_000_000;
    b.updated_at = 1_700_000_000_000_000;
    for (left, right) in [(&a, &b), (&b, &a)] {
        let dir = tempfile::tempdir().unwrap();
        let provider = LocalFolderProvider::new(dir.path()).unwrap();
        provider.write_local(left).unwrap();
        provider.write_remote(right).unwrap();
        let engine = SyncEngine::new(provider.clone());
        for _ in 0..3 {
            engine.sync_latest("game", 0).unwrap();
            let winner = provider.read_remote("game", 0).unwrap().unwrap();
            assert_eq!(
                winner.content_hash,
                a.content_hash.clone().max(b.content_hash.clone())
            );
            assert_eq!(
                provider.read_local("game", 0).unwrap().unwrap().bytes,
                winner.bytes
            );
        }
    }
}
