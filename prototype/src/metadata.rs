use crate::{
    credentials::{default_store, CredentialStore},
    library::GameEntry,
};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataRecord {
    pub title: Option<String>,
    pub platform: Option<String>,
    pub cover_url: Option<String>,
}

#[allow(dead_code)]
pub trait MetadataAdapter: Send + Sync {
    fn lookup(&self, entry: &GameEntry) -> Result<Option<MetadataRecord>, String>;
}

#[derive(Clone)]
pub struct MetadataClient {
    base_url: String,
    client: Client,
    retries: usize,
    bearer_token: Option<String>,
    api_key: Option<String>,
    rate_interval: Duration,
    next_request: Arc<Mutex<Instant>>,
    cache_dir: Option<PathBuf>,
    cache_ttl: Duration,
}

impl MetadataClient {
    pub fn new(base_url: impl Into<String>) -> Result<Self, String> {
        Ok(Self {
            base_url: base_url.into(),
            client: Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .map_err(|e| e.to_string())?,
            retries: 3,
            bearer_token: None,
            api_key: None,
            rate_interval: Duration::ZERO,
            next_request: Arc::new(Mutex::new(Instant::now())),
            cache_dir: None,
            cache_ttl: Duration::from_secs(7 * 24 * 3600),
        })
    }

    pub fn from_env(
        base_url: impl Into<String>,
        cache_dir: impl Into<PathBuf>,
    ) -> Result<Self, String> {
        let mut client = Self::new(base_url)?;
        let secure_store = default_store();
        secure_store.migrate_from_environment("token");
        secure_store.migrate_from_environment("api_key");
        client.bearer_token = secure_store
            .get("token")
            .ok()
            .flatten()
            .or_else(|| std::env::var("RETROBOX_METADATA_TOKEN").ok())
            .filter(|value| !value.is_empty());
        client.api_key = secure_store
            .get("api_key")
            .ok()
            .flatten()
            .or_else(|| std::env::var("RETROBOX_METADATA_API_KEY").ok())
            .filter(|value| !value.is_empty());
        let rate_ms = std::env::var("RETROBOX_METADATA_RATE_MS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(250);
        let ttl_secs = std::env::var("RETROBOX_METADATA_TTL_SECS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(7 * 24 * 3600);
        client.rate_interval = Duration::from_millis(rate_ms);
        client.cache_ttl = Duration::from_secs(ttl_secs);
        client.cache_dir = Some(cache_dir.into());
        Ok(client)
    }

    #[allow(dead_code)]
    pub fn with_bearer_token(mut self, token: impl Into<String>) -> Self {
        self.bearer_token = Some(token.into());
        self
    }
    #[allow(dead_code)]
    pub fn with_rate_limit(mut self, interval: Duration) -> Self {
        self.rate_interval = interval;
        self
    }
    #[allow(dead_code)]
    pub fn with_cache(mut self, directory: impl Into<PathBuf>, ttl: Duration) -> Self {
        self.cache_dir = Some(directory.into());
        self.cache_ttl = ttl;
        self
    }

    fn cached(&self, entry: &GameEntry) -> Option<Option<MetadataRecord>> {
        let path = self
            .cache_dir
            .as_ref()?
            .join(format!("metadata-{}.json", entry.sha256));
        let envelope: CacheEnvelope = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let age = now_seconds().saturating_sub(envelope.fetched_at);
        (age <= self.cache_ttl.as_secs()).then_some(envelope.record)
    }

    fn save_cache(&self, entry: &GameEntry, record: Option<MetadataRecord>) {
        let Some(directory) = &self.cache_dir else {
            return;
        };
        if std::fs::create_dir_all(directory).is_err() {
            return;
        }
        let path = directory.join(format!("metadata-{}.json", entry.sha256));
        let temp = path.with_extension("tmp");
        let envelope = CacheEnvelope {
            fetched_at: now_seconds(),
            record,
        };
        if let Ok(bytes) = serde_json::to_vec(&envelope) {
            let _ = std::fs::write(&temp, bytes).and_then(|_| std::fs::rename(temp, path));
        }
    }

    fn wait_for_rate_limit(&self) {
        let mut next = self.next_request.lock().unwrap();
        let now = Instant::now();
        if *next > now {
            std::thread::sleep(*next - now);
        }
        *next = Instant::now() + self.rate_interval;
    }

    pub fn lookup(&self, entry: &GameEntry) -> Result<Option<MetadataRecord>, String> {
        if let Some(cached) = self.cached(entry) {
            return Ok(cached);
        }
        let mut last_error = String::new();
        for attempt in 0..self.retries {
            self.wait_for_rate_limit();
            let mut request = self.client.get(&self.base_url).query(&[
                ("title", entry.title.as_str()),
                ("platform", entry.platform.as_str()),
                ("sha256", entry.sha256.as_str()),
            ]);
            if let Some(token) = &self.bearer_token {
                request = request.bearer_auth(token);
            }
            if let Some(key) = &self.api_key {
                request = request.header("X-API-Key", key);
            }
            let response = request.send();
            match response {
                Ok(response) if response.status().is_success() => {
                    let value: Value = response.json().map_err(|e| e.to_string())?;
                    let record = parse_record(&value);
                    self.save_cache(entry, record.clone());
                    return Ok(record);
                }
                Ok(response) => {
                    last_error = format!("metadata service returned {}", response.status())
                }
                Err(error) => last_error = error.to_string(),
            }
            if attempt + 1 < self.retries {
                std::thread::sleep(Duration::from_millis(20 * (attempt as u64 + 1)));
            }
        }
        Err(last_error)
    }
}

impl MetadataAdapter for MetadataClient {
    fn lookup(&self, entry: &GameEntry) -> Result<Option<MetadataRecord>, String> {
        self.lookup(entry)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CacheEnvelope {
    fetched_at: u64,
    record: Option<MetadataRecord>,
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum MetadataResult {
    Applied {
        game_id: String,
        title: Option<String>,
        platform: Option<String>,
        cover_path: Option<PathBuf>,
    },
    Failed {
        game_id: String,
        error: String,
    },
}

#[derive(Clone)]
pub struct MetadataQueue {
    client: Option<MetadataClient>,
    sender: mpsc::Sender<MetadataResult>,
    receiver: Arc<Mutex<mpsc::Receiver<MetadataResult>>>,
    cache_dir: PathBuf,
}

impl MetadataQueue {
    pub fn from_env(cache_dir: impl Into<PathBuf>) -> Self {
        let cache_dir = cache_dir.into();
        let client = std::env::var("RETROBOX_METADATA_URL")
            .ok()
            .and_then(|url| MetadataClient::from_env(url, cache_dir.clone()).ok());
        let (sender, receiver) = mpsc::channel();
        Self {
            client,
            sender,
            receiver: Arc::new(Mutex::new(receiver)),
            cache_dir,
        }
    }

    pub fn enabled(&self) -> bool {
        self.client.is_some()
    }

    pub fn enqueue(&self, entry: GameEntry) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let sender = self.sender.clone();
        let cache_dir = self.cache_dir.clone();
        std::thread::spawn(move || {
            let result = match client.lookup(&entry) {
                Ok(Some(record)) => {
                    let cover_path = record.cover_url.as_deref().and_then(|url| {
                        download_cover(&client, url, &cache_dir, &entry.sha256).ok()
                    });
                    MetadataResult::Applied {
                        game_id: entry.id,
                        title: record.title,
                        platform: record.platform,
                        cover_path,
                    }
                }
                Ok(None) => MetadataResult::Applied {
                    game_id: entry.id,
                    title: None,
                    platform: None,
                    cover_path: None,
                },
                Err(error) => MetadataResult::Failed {
                    game_id: entry.id,
                    error,
                },
            };
            let _ = sender.send(result);
        });
    }

    pub fn drain(&self) -> Vec<MetadataResult> {
        let receiver = self.receiver.lock().unwrap();
        std::iter::from_fn(|| receiver.try_recv().ok()).collect()
    }
}

fn download_cover(
    client: &MetadataClient,
    url: &str,
    cache_dir: &Path,
    hash: &str,
) -> Result<PathBuf, String> {
    let extension = url
        .split('?')
        .next()
        .and_then(|value| Path::new(value).extension())
        .and_then(|value| value.to_str())
        .unwrap_or("jpg");
    std::fs::create_dir_all(cache_dir).map_err(|e| e.to_string())?;
    let target = cache_dir.join(format!("{hash}.online.{extension}"));
    if target.exists() {
        return Ok(target);
    }
    let mut last_error = String::new();
    for attempt in 0..client.retries {
        client.wait_for_rate_limit();
        let mut request = client.client.get(url);
        if let Some(token) = &client.bearer_token {
            request = request.bearer_auth(token);
        }
        if let Some(key) = &client.api_key {
            request = request.header("X-API-Key", key);
        }
        match request.send() {
            Ok(response) if response.status().is_success() => {
                let bytes = response.bytes().map_err(|e| e.to_string())?;
                let temp = target.with_extension("tmp");
                std::fs::write(&temp, &bytes).map_err(|e| e.to_string())?;
                std::fs::rename(&temp, &target).map_err(|e| e.to_string())?;
                return Ok(target);
            }
            Ok(response) => last_error = format!("cover service returned {}", response.status()),
            Err(error) => last_error = error.to_string(),
        }
        if attempt + 1 < client.retries {
            std::thread::sleep(Duration::from_millis(20 * (attempt as u64 + 1)));
        }
    }
    Err(last_error)
}

fn parse_record(value: &Value) -> Option<MetadataRecord> {
    let object = value
        .as_array()
        .and_then(|items| items.first())
        .or_else(|| {
            value
                .get("items")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
        })
        .or_else(|| value.as_object().map(|_| value))?;
    let title = object
        .get("title")
        .or_else(|| object.get("name"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let platform = object
        .get("platform")
        .or_else(|| object.get("system"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let cover_url = object
        .get("cover_url")
        .or_else(|| object.get("cover"))
        .or_else(|| object.get("image"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(MetadataRecord {
        title,
        platform,
        cover_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn parses_common_metadata_shapes() {
        let value = serde_json::json!({"items": [{"name": "Super Mario", "system": "nes", "cover": "http://example/cover.png"}]});
        assert_eq!(
            parse_record(&value),
            Some(MetadataRecord {
                title: Some("Super Mario".into()),
                platform: Some("nes".into()),
                cover_url: Some("http://example/cover.png".into())
            })
        );
    }

    #[test]
    fn retries_failed_metadata_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let mut count = 0;
            for stream in listener.incoming().take(3) {
                count += 1;
                let mut stream = stream.unwrap();
                let mut request = [0; 512];
                let _ = stream.read(&mut request);
                stream
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
            }
            count
        });
        let client = MetadataClient::new(format!("http://{address}")).unwrap();
        let entry = GameEntry {
            id: "nes-test".into(),
            title: "Test".into(),
            platform: "nes".into(),
            path: "test.nes".into(),
            sha256: "abc".into(),
            size: 1,
            modified_at: 0,
            cover_path: None,
            favorite: false,
            last_played_at: 0,
        };
        assert!(client.lookup(&entry).is_err());
        assert_eq!(worker.join().unwrap(), 3);
    }

    #[test]
    fn cover_download_is_cached_and_reused() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 512];
            let _ = stream.read(&mut request);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\ncover")
                .unwrap();
        });
        let client = MetadataClient::new(format!("http://{address}")).unwrap();
        let cache =
            std::env::temp_dir().join(format!("retrobox-cover-cache-{}", std::process::id()));
        let path =
            download_cover(&client, &format!("http://{address}/box.png"), &cache, "abc").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"cover");
        let reused =
            download_cover(&client, &format!("http://{address}/box.png"), &cache, "abc").unwrap();
        assert_eq!(path, reused);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(cache);
    }

    #[test]
    fn offline_failure_keeps_local_metadata_unchanged() {
        let client = MetadataClient::new("http://127.0.0.1:1").unwrap();
        let local_cover = std::env::temp_dir().join("retrobox-local-cover.png");
        std::fs::write(&local_cover, b"local").unwrap();
        let entry = GameEntry {
            id: "nes-local".into(),
            title: "Local Title".into(),
            platform: "nes".into(),
            path: "local.nes".into(),
            sha256: "local-hash".into(),
            size: 10,
            modified_at: 0,
            cover_path: Some(local_cover.clone()),
            favorite: true,
            last_played_at: 42,
        };
        assert!(client.lookup(&entry).is_err());
        assert_eq!(entry.title, "Local Title");
        assert_eq!(entry.cover_path, Some(local_cover.clone()));
        let _ = std::fs::remove_file(local_cover);
    }

    #[test]
    fn sends_bearer_and_api_key_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            let size = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..size]);
            assert!(
                request.contains("authorization: Bearer secret")
                    || request.contains("Authorization: Bearer secret")
            );
            assert!(request.contains("x-api-key: key") || request.contains("X-API-Key: key"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .unwrap();
        });
        let client = MetadataClient::new(format!("http://{address}"))
            .unwrap()
            .with_bearer_token("secret");
        let client = MetadataClient {
            api_key: Some("key".into()),
            ..client
        };
        let entry = test_entry("auth");
        assert_eq!(client.lookup(&entry).unwrap().unwrap().title, None);
        worker.join().unwrap();
    }

    #[test]
    fn authentication_failure_does_not_create_metadata_cache() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 512];
                let _ = stream.read(&mut request);
                stream
                    .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
            }
        });
        let cache =
            std::env::temp_dir().join(format!("retrobox-auth-cache-{}", std::process::id()));
        let client = MetadataClient::new(format!("http://{address}"))
            .unwrap()
            .with_cache(&cache, Duration::from_secs(3600))
            .with_bearer_token("bad");
        assert!(client.lookup(&test_entry("auth-fail")).is_err());
        assert!(!cache.join("metadata-auth-fail.json").exists());
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(cache);
    }

    #[test]
    fn metadata_cache_avoids_second_network_request_until_expired() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 512];
            let _ = stream.read(&mut request);
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 35\r\n\r\n{\"title\":\"Cached\",\"platform\":\"nes\"}").unwrap();
        });
        let cache =
            std::env::temp_dir().join(format!("retrobox-meta-cache-{}", std::process::id()));
        let client = MetadataClient::new(format!("http://{address}"))
            .unwrap()
            .with_cache(&cache, Duration::from_secs(3600));
        let entry = test_entry("cache");
        assert_eq!(
            client.lookup(&entry).unwrap().unwrap().title.as_deref(),
            Some("Cached")
        );
        assert_eq!(
            client.lookup(&entry).unwrap().unwrap().title.as_deref(),
            Some("Cached")
        );
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(cache);
    }

    #[test]
    fn expired_metadata_cache_is_refreshed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = thread::spawn(move || {
            for title in ["Old", "New"] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 512];
                let _ = stream.read(&mut request);
                let body = format!("{{\"title\":\"{title}\"}}");
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        let cache =
            std::env::temp_dir().join(format!("retrobox-meta-expiry-{}", std::process::id()));
        let client = MetadataClient::new(format!("http://{address}"))
            .unwrap()
            .with_cache(&cache, Duration::from_secs(3600));
        let entry = test_entry("expiry");
        assert_eq!(
            client.lookup(&entry).unwrap().unwrap().title.as_deref(),
            Some("Old")
        );
        let cache_file = cache.join("metadata-expiry.json");
        let stale = CacheEnvelope {
            fetched_at: 0,
            record: Some(MetadataRecord {
                title: Some("Stale".into()),
                platform: None,
                cover_url: None,
            }),
        };
        std::fs::write(cache_file, serde_json::to_vec(&stale).unwrap()).unwrap();
        let expired_client = client.with_cache(&cache, Duration::from_secs(1));
        assert_eq!(
            expired_client
                .lookup(&entry)
                .unwrap()
                .unwrap()
                .title
                .as_deref(),
            Some("New")
        );
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(cache);
    }

    #[test]
    fn rate_limit_delays_consecutive_requests() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 512];
                let _ = stream.read(&mut request);
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                    .unwrap();
            }
        });
        let client = MetadataClient::new(format!("http://{address}"))
            .unwrap()
            .with_rate_limit(Duration::from_millis(30));
        let first = test_entry("rate-a");
        let second = test_entry("rate-b");
        let started = Instant::now();
        let _ = client.lookup(&first);
        let _ = client.lookup(&second);
        assert!(started.elapsed() >= Duration::from_millis(20));
        worker.join().unwrap();
    }

    fn test_entry(id: &str) -> GameEntry {
        GameEntry {
            id: id.into(),
            title: "Test".into(),
            platform: "nes".into(),
            path: "test.nes".into(),
            sha256: id.into(),
            size: 1,
            modified_at: 0,
            cover_path: None,
            favorite: false,
            last_played_at: 0,
        }
    }
}
