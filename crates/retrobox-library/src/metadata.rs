use crate::catalog::GameEntry;
use retrobox_domain::credentials::CredentialStore;
use md5::Md5;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex, OnceLock},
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
    /// 内置自动封面源（未配置自建元数据服务时的零配置模式）
    pub auto: Option<AutoCoverProvider>,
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
            auto: None,
        })
    }

    pub fn from_env(
        base_url: impl Into<String>,
        cache_dir: impl Into<PathBuf>,
        credentials: &dyn CredentialStore,
    ) -> Result<Self, String> {
        let mut client = Self::new(base_url)?;
        credentials.migrate_from_environment("token");
        credentials.migrate_from_environment("api_key");
        client.bearer_token = credentials
            .get("token")
            .ok()
            .flatten()
            .or_else(|| std::env::var("RETROBOX_METADATA_TOKEN").ok())
            .filter(|value| !value.is_empty());
        client.api_key = credentials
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
        // 自愈：旧版本自动模式生成的封面 URL 缺少 /master 分支段（404），视为过期
        if self.auto.is_some() {
            if let Some(url) = &envelope.record.as_ref()?.cover_url {
                if !url.contains("/master/") {
                    return None;
                }
            }
        }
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
        if let Some(provider) = &self.auto {
            // 零配置模式：URL 由平台与标题推导，随后经同一限速/重试通道下载
            let record = provider.record(entry)?;
            self.save_cache(entry, record.clone());
            return Ok(record);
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

/// 元数据工作线程上限：封堵“每游戏一线程”的线程爆炸（数百 ROM 扫描时）。
const MAX_METADATA_WORKERS: usize = 4;

#[derive(Clone)]
pub struct MetadataQueue {
    client: Arc<Mutex<Option<MetadataClient>>>,
    sender: mpsc::Sender<MetadataResult>,
    receiver: Arc<Mutex<mpsc::Receiver<MetadataResult>>>,
    entry_sender: mpsc::Sender<GameEntry>,
    entry_receiver: Arc<Mutex<mpsc::Receiver<GameEntry>>>,
    workers: Arc<std::sync::atomic::AtomicUsize>,
    cache_dir: PathBuf,
}

fn build_auto_client(cache_dir: &Path) -> Option<MetadataClient> {
    MetadataClient::new("auto://").ok().map(|mut client| {
        client.rate_interval = Duration::from_millis(
            std::env::var("RETROBOX_METADATA_RATE_MS")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(250),
        );
        client.cache_ttl = Duration::from_secs(7 * 24 * 3600);
        client.cache_dir = Some(cache_dir.to_path_buf());
        client.auto = Some(AutoCoverProvider::new(cache_dir.to_path_buf()));
        client
    })
}

impl MetadataQueue {
    pub fn from_env(cache_dir: impl Into<PathBuf>, credentials: &dyn CredentialStore) -> Self {
        let cache_dir = cache_dir.into();
        let client = match std::env::var("RETROBOX_METADATA_URL") {
            Ok(url) => MetadataClient::from_env(url, cache_dir.clone(), credentials).ok(),
            Err(_) => {
                // 零配置自动封面：RETROBOX_METADATA_AUTO=off 可关闭
                if std::env::var("RETROBOX_METADATA_AUTO").as_deref() == Ok("off") {
                    None
                } else {
                    build_auto_client(&cache_dir)
                }
            }
        };
        let (sender, receiver) = mpsc::channel();
        let (entry_sender, entry_receiver) = mpsc::channel();
        Self {
            client: Arc::new(Mutex::new(client)),
            sender,
            receiver: Arc::new(Mutex::new(receiver)),
            entry_sender,
            entry_receiver: Arc::new(Mutex::new(entry_receiver)),
            workers: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            cache_dir,
        }
    }

    /// 运行时切换封面模式（"off" / "auto" / "custom"）与自定义服务地址/凭据。
    pub fn reconfigure(&self, mode: &str, custom_url: &str, credentials: &dyn CredentialStore) {
        let next = match mode {
            "off" => None,
            "custom" if !custom_url.trim().is_empty() => {
                MetadataClient::from_env(custom_url.trim(), self.cache_dir.clone(), credentials)
                    .ok()
            }
            "auto" => build_auto_client(&self.cache_dir),
            _ => None,
        };
        *self.client.lock().unwrap() = next;
    }

    pub fn enabled(&self) -> bool {
        self.client.lock().unwrap().is_some()
    }

    pub fn enqueue(&self, entry: GameEntry) {
        let Some(client) = self.client.lock().unwrap().clone() else {
            return;
        };
        // 自动模式不覆盖用户已有的旁路封面
        if client.auto.is_some() && entry.cover_path.is_some() {
            return;
        }
        let _ = self.entry_sender.send(entry);
        // 懒生成工作线程，总数不超过 MAX_METADATA_WORKERS
        use std::sync::atomic::Ordering;
        if self.workers.fetch_add(1, Ordering::SeqCst) < MAX_METADATA_WORKERS {
            let client = client.clone();
            let sender = self.sender.clone();
            let cache_dir = self.cache_dir.clone();
            let entry_receiver = Arc::clone(&self.entry_receiver);
            let workers = Arc::clone(&self.workers);
            std::thread::spawn(move || {
                loop {
                    let entry = match entry_receiver
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(2))
                    {
                        Ok(entry) => entry,
                        Err(_) => break, // 空闲超时退出，线程数回落
                    };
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
                }
                workers.fetch_sub(1, Ordering::SeqCst);
            });
        } else {
            self.workers
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    pub fn drain(&self) -> Vec<MetadataResult> {
        self.drain_batch(usize::MAX)
    }

    pub fn drain_batch(&self, limit: usize) -> Vec<MetadataResult> {
        let receiver = self.receiver.lock().unwrap();
        std::iter::from_fn(|| receiver.try_recv().ok()).take(limit).collect()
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

// ───────── 内置自动封面源（零配置，公共 libretro 缩略图仓库） ─────────

const AUTO_MAME_XML_URL: &str = "https://raw.githubusercontent.com/libretro/libretro-database/master/metadat/mame/MAME%202003-Plus%20XML.xml";
const AUTO_THUMB_BASE: &str = "https://raw.githubusercontent.com/libretro-thumbnails";

/// libretro 缩略图仓库的平台子目录（"/" 在仓库名中写作 "_"）。
fn auto_thumbnail_repo(platform: &str) -> Option<&'static str> {
    match platform {
        "nes" => Some("Nintendo_-_Nintendo_Entertainment_System"),
        "gb" => Some("Nintendo_-_Game_Boy"),
        "gba" => Some("Nintendo_-_Game_Boy_Advance"),
        "snes" => Some("Nintendo_-_Super_Nintendo_Entertainment_System"),
        "nds" => Some("Nintendo_-_Nintendo_DS"),
        "megadrive" => Some("Sega_-_Mega_Drive_-_Genesis"),
        "pce" => Some("NEC_-_PC_Engine_-_TurboGrafx_16"),
        // 街机走 MAME rom 名 → 全名映射
        _ => None,
    }
}

/// GitHub raw 路径编码：保留字母数字与 .-_~，其余按字节百分号编码。
fn percent_encode_path(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'~' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// 解析 MAME dat XML（`<game name="rom">` + `<description>全名</description>`）。
fn parse_mame_titles(xml: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let needle = "<game name=\"";
    let mut cursor = 0;
    while let Some(offset) = xml[cursor..].find(needle) {
        let name_start = cursor + offset + needle.len();
        let Some(name_end) = xml[name_start..].find('"') else {
            break;
        };
        let name = &xml[name_start..name_start + name_end];
        let rest = &xml[name_start + name_end..];
        if let Some(desc_offset) = rest.find("<description>") {
            let value_start = desc_offset + "<description>".len();
            if let Some(desc_end) = rest[value_start..].find("</description>") {
                if !name.is_empty() {
                    map.insert(
                        name.to_owned(),
                        rest[value_start..value_start + desc_end].to_owned(),
                    );
                }
            }
        }
        cursor = name_start + name_end;
    }
    map
}

#[derive(Clone)]
pub struct AutoCoverProvider {
    mame_titles: Arc<OnceLock<HashMap<String, String>>>,
    nointro_titles: Arc<Mutex<HashMap<String, HashMap<String, String>>>>,
    xml_cache_dir: PathBuf,
    xml_url: String,
    thumb_base: String,
    client: Client,
}

impl AutoCoverProvider {
    pub fn new(xml_cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            mame_titles: Arc::new(OnceLock::new()),
            nointro_titles: Arc::new(Mutex::new(HashMap::new())),
            xml_cache_dir: xml_cache_dir.into(),
            xml_url: AUTO_MAME_XML_URL.to_owned(),
            thumb_base: AUTO_THUMB_BASE.to_owned(),
            client: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_else(|_| Client::new()),
        }
    }

    #[allow(dead_code)]
    pub fn with_test_bases(mut self, xml_url: String, thumb_base: String) -> Self {
        self.xml_url = xml_url;
        self.thumb_base = thumb_base;
        self
    }

    /// MAME rom 名 → 全名映射；首次使用时下载 XML 到数据目录并常驻内存。
    fn mame_map(&self) -> Result<&HashMap<String, String>, String> {
        // get_or_init 保证并发线程只下载/解析一次；失败缓存空映射（下次启动重试）
        let map = self.mame_titles.get_or_init(|| {
            let cache_path = self.xml_cache_dir.join("mame-titles.xml");
            let xml = match std::fs::read(&cache_path) {
                Ok(bytes) => bytes,
                Err(_) => {
                    let mut last_error = String::new();
                    let mut bytes = None;
                    for attempt in 0..3 {
                        match self.client.get(&self.xml_url).send() {
                            Ok(response) if response.status().is_success() => {
                                match response.bytes() {
                                    Ok(data) => {
                                        bytes = Some(data);
                                        break;
                                    }
                                    Err(error) => last_error = error.to_string(),
                                }
                            }
                            Ok(response) => {
                                last_error = format!("mame xml returned {}", response.status())
                            }
                            Err(error) => last_error = error.to_string(),
                        }
                        std::thread::sleep(Duration::from_millis(200 * (attempt as u64 + 1)));
                    }
                    let Some(bytes) = bytes else {
                        eprintln!("RetroBox auto covers: MAME title map unavailable: {last_error}");
                        return HashMap::new();
                    };
                    let _ = std::fs::create_dir_all(&self.xml_cache_dir);
                    let temp = cache_path.with_extension("tmp");
                    let _ = std::fs::write(&temp, &bytes)
                        .and_then(|_| std::fs::rename(&temp, &cache_path));
                    bytes.to_vec()
                }
            };
            parse_mame_titles(&String::from_utf8_lossy(&xml))
        });
        if map.is_empty() {
            return Err("mame title map unavailable (download failed offline?)".into());
        }
        Ok(map)
    }

    /// 推导一个游戏的封面 URL 与（街机）真实全名。
    fn record(&self, entry: &GameEntry) -> Result<Option<MetadataRecord>, String> {
        if entry.platform == "arcade" {
            let map = self.mame_map()?;
            let Some(description) = map.get(entry.title.as_str()) else {
                return Ok(None);
            };
            let url = format!(
                "{}/MAME/master/Named_Boxarts/{}.png",
                self.thumb_base,
                percent_encode_path(description)
            );
            return Ok(Some(MetadataRecord {
                title: Some(description.clone()),
                platform: None,
                cover_url: Some(url),
            }));
        }
        let Some(repo) = auto_thumbnail_repo(&entry.platform) else {
            return Ok(None);
        };
        let matched = self.nointro_title(&entry.platform, &entry.path);
        let title_for_thumb = matched.as_deref().unwrap_or(&entry.title);
        let url = format!(
            "{}/{}/master/Named_Boxarts/{}.png",
            self.thumb_base,
            repo,
            percent_encode_path(title_for_thumb)
        );
        Ok(Some(MetadataRecord {
            title: matched,
            platform: None,
            cover_url: Some(url),
        }))
    }
}

// ───────── 家用机 No-Intro DAT 哈希映射（md5 → 规范全名） ─────────

const AUTO_NOINTRO_BASE: &str =
    "https://raw.githubusercontent.com/libretro-database/master/metadat/no-intro";

/// 家用机平台的 No-Intro DAT（按 md5 把用户 ROM 映射到规范全名）。
/// gb 额外尝试 GBC DAT；nes 额外尝试 FDS。
fn auto_nointro_dats(platform: &str) -> &'static [&'static str] {
    match platform {
        "nes" => &[
            "Nintendo - Nintendo Entertainment System",
            "Nintendo - Family Computer Disk System",
        ],
        "gb" => &["Nintendo - Game Boy", "Nintendo - Game Boy Color"],
        "gba" => &["Nintendo - Game Boy Advance"],
        "snes" => &["Nintendo - Super Nintendo Entertainment System"],
        "nds" => &["Nintendo - Nintendo DS"],
        "megadrive" => &["Sega - Mega Drive - Genesis"],
        "pce" => &["NEC - PC Engine - TurboGrafx 16"],
        _ => &[],
    }
}

/// 解析 clrmamepro DAT：每个 game 的全名与其 rom 的 md5 → 全名映射。
fn parse_nointro_dat(xml: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let game_marker = "game (";
    let mut cursor = 0;
    while let Some(offset) = xml[cursor..].find(game_marker) {
        let block_start = cursor + offset;
        let Some(block_end) = xml[block_start..].find("\n)") else {
            break;
        };
        let block = &xml[block_start..block_start + block_end];
        cursor = block_start + block_end;
        // game 全名：`name "` 后到下一个 `"`
        let Some(name_offset) = block.find("name \"") else {
            continue;
        };
        let value_start = name_offset + "name \"".len();
        let Some(value_end) = block[value_start..].find('"') else {
            continue;
        };
        let game_name = block[value_start..value_start + value_end].to_owned();
        // 每个 rom 的 md5（32 位十六进制）→ 全名
        for segment in block.split(" md5 ") {
            let rest = segment.trim_start();
            let Some(hex) = rest.get(..32) else {
                continue;
            };
            if hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                map.insert(hex.to_ascii_lowercase(), game_name.clone());
            }
        }
    }
    map
}

/// 流式计算文件 MD5 小写十六进制摘要（恒定内存，不整读大镜像）。
fn md5_of_file(path: &Path) -> Option<String> {
    use md5::Digest as _;
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Md5::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Some(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl AutoCoverProvider {
    /// 下载（带本地缓存）并解析平台 DAT，返回 md5 → 全名映射。
    fn nointro_map(&self, dat_name: &str) -> Result<HashMap<String, String>, String> {
        if let Some(map) = self.nointro_titles.lock().unwrap().get(dat_name) {
            return Ok(map.clone());
        }
        let url = format!(
            "{}/{}.dat",
            AUTO_NOINTRO_BASE,
            percent_encode_path(dat_name)
        );
        let cache_path = self
            .xml_cache_dir
            .join(format!("nointro-{}.dat", percent_encode_path(dat_name)));
        let xml = match std::fs::read(&cache_path) {
            Ok(bytes) => bytes,
            Err(_) => {
                let mut last_error = String::new();
                let mut bytes = None;
                for attempt in 0..3 {
                    match self.client.get(&url).send() {
                        Ok(response) if response.status().is_success() => {
                            match response.bytes() {
                                Ok(data) => {
                                    bytes = Some(data);
                                    break;
                                }
                                Err(error) => last_error = error.to_string(),
                            }
                        }
                        Ok(response) => {
                            last_error = format!("nointro dat returned {}", response.status())
                        }
                        Err(error) => last_error = error.to_string(),
                    }
                    std::thread::sleep(Duration::from_millis(200 * (attempt as u64 + 1)));
                }
                let Some(bytes) = bytes else {
                    return Err(last_error);
                };
                let _ = std::fs::create_dir_all(&self.xml_cache_dir);
                let temp = cache_path.with_extension("tmp");
                let _ = std::fs::write(&temp, &bytes)
                    .and_then(|_| std::fs::rename(&temp, &cache_path));
                bytes.to_vec()
            }
        };
        let map = parse_nointro_dat(&String::from_utf8_lossy(&xml));
        self.nointro_titles
            .lock()
            .unwrap()
            .insert(dat_name.to_owned(), map.clone());
        Ok(map)
    }

    /// 哈希查找：依次尝试平台候选 DAT，命中返回规范全名。
    fn nointro_title(&self, platform: &str, path: &Path) -> Option<String> {
        let dat_names = auto_nointro_dats(platform);
        if dat_names.is_empty() {
            return None;
        }
        let md5 = md5_of_file(path)?;
        for dat_name in dat_names {
            if let Ok(map) = self.nointro_map(dat_name) {
                if let Some(name) = map.get(&md5).or_else(|| map.get(&md5.to_uppercase())) {
                    return Some(name.clone());
                }
            }
        }
        None
    }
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

    #[test]
    fn parses_mame_dat_xml_titles() {
        let xml = r#"<?xml version="1.0"?>
<game name="1943">
	<description>1943 - The Battle of Midway (US)</description>
</game>
<game name="mslug">
	<description>Metal Slug - Super Vehicle-001</description>
</game>"#;
        let map = parse_mame_titles(xml);
        assert_eq!(
            map.get("1943").map(String::as_str),
            Some("1943 - The Battle of Midway (US)")
        );
        assert_eq!(
            map.get("mslug").map(String::as_str),
            Some("Metal Slug - Super Vehicle-001")
        );
        assert!(map.get("missing").is_none());
    }

    #[test]
    fn percent_encodes_thumbnail_paths() {
        assert_eq!(
            percent_encode_path("Metal Slug - Super Vehicle-001"),
            "Metal%20Slug%20-%20Super%20Vehicle-001"
        );
        assert_eq!(percent_encode_path("1943 (US)"), "1943%20%28US%29");
    }

    #[test]
    fn auto_provider_maps_arcade_titles_and_console_urls() {
        let dir = std::env::temp_dir().join(format!("retrobox-auto-{}", std::process::id()));
        let provider = AutoCoverProvider::new(&dir)
            .with_test_bases("unused".into(), "https://thumbs.test".into());
        let map = parse_mame_titles(
            "<game name=\"1943\"><description>1943 - The Battle of Midway (US)</description></game>",
        );
        let _ = provider.mame_titles.set(map);

        let mut arcade = test_entry("auto-arcade");
        arcade.platform = "arcade".into();
        arcade.title = "1943".into();
        let record = provider.record(&arcade).unwrap().unwrap();
        assert_eq!(
            record.title.as_deref(),
            Some("1943 - The Battle of Midway (US)")
        );
        assert_eq!(
            record.cover_url.as_deref(),
            Some("https://thumbs.test/MAME/master/Named_Boxarts/1943%20-%20The%20Battle%20of%20Midway%20%28US%29.png")
        );

        let mut gba = test_entry("auto-gba");
        gba.platform = "gba".into();
        gba.title = "Test Game".into();
        let record = provider.record(&gba).unwrap().unwrap();
        assert_eq!(record.title, None);
        assert_eq!(
            record.cover_url.as_deref(),
            Some("https://thumbs.test/Nintendo_-_Game_Boy_Advance/master/Named_Boxarts/Test%20Game.png")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_nointro_dat_md5_to_names() {
        let dat = concat!(
            "clrmamepro (\n",
            "\tname \"Nintendo - Game Boy Advance\"\n",
            ")\n\n",
            "game (\n",
            "\tname \"Pok\u{e9}mon Emerald Version (Japan)\"\n",
            "\trom ( name \"Pokemon Emerald (Japan).gba\" size 16777216 crc 12345678 md5 ABCDEF0123456789ABCDEF0123456789 )\n",
            ")\n\n",
            "game (\n",
            "\tname \"Tetris (World)\"\n",
            "\trom ( name \"Tetris (World).gba\" size 1048576 crc 87654321 md5 0123456789abcdef0123456789ABCDEF )\n",
            ")"
        );
        let map = parse_nointro_dat(dat);
        assert_eq!(map.len(), 2);
        assert_eq!(
            map.get("abcdef0123456789abcdef0123456789").map(String::as_str),
            Some("Pok\u{e9}mon Emerald Version (Japan)")
        );
        assert_eq!(
            map.get("0123456789abcdef0123456789abcdef").map(String::as_str),
            Some("Tetris (World)")
        );
    }

    #[test]
    fn auto_provider_uses_cached_nointro_dat_for_console_title_and_cover() {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-auto-nointro-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let rom_path = dir.join("poke_cn.gba");
        std::fs::write(&rom_path, b"gba-emerald-rom-bytes").unwrap();
        let md5 = md5_of_file(&rom_path).unwrap();
        let dat = format!(
            "game (\n\tname \"Pok\u{e9}mon Emerald Version (Japan)\"\n\trom ( name \"poke.gba\" md5 {md5} )\n)\n"
        );
        let cache_name = format!(
            "nointro-{}.dat",
            percent_encode_path("Nintendo - Game Boy Advance")
        );
        std::fs::write(dir.join(cache_name), dat).unwrap();

        let provider = AutoCoverProvider::new(&dir)
            .with_test_bases("unused".into(), "https://thumbs.test".into());
        let mut entry = test_entry("auto-gba-hash");
        entry.platform = "gba".into();
        entry.title = "poke_cn".into();
        entry.path = rom_path;

        let record = provider.record(&entry).unwrap().unwrap();
        assert_eq!(
            record.title.as_deref(),
            Some("Pok\u{e9}mon Emerald Version (Japan)")
        );
        assert_eq!(
            record.cover_url.as_deref(),
            Some("https://thumbs.test/Nintendo_-_Game_Boy_Advance/master/Named_Boxarts/Pok%C3%A9mon%20Emerald%20Version%20%28Japan%29.png")
        );
        let _ = std::fs::remove_dir_all(dir);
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
