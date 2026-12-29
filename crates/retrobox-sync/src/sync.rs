use crate::crypto::EnvelopeKey;
pub mod battery;
mod rotation;
use reqwest::blocking::Client;
use retrobox_domain::save::hash_bytes;
pub use rotation::{rotation_pending, MANUAL_PENDING};
use std::{fs, io, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStatus {
    LocalOnly,
    Syncing,
    Synced,
    Conflict,
    Failed,
}

impl SyncStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::LocalOnly => "local-only",
            Self::Syncing => "syncing",
            Self::Synced => "synced",
            Self::Conflict => "conflict",
            Self::Failed => "failed",
        }
    }
}

// SaveArtifact 工件类型已下沉至领域层（retrobox-domain::save），此处重导出
// 保持 `sync::SaveArtifact` 引用路径不变。
pub use retrobox_domain::save::SaveArtifact;

#[derive(Debug)]
pub enum SyncError {
    Io(io::Error),
    Network(String),
    Crypto(String),
    Changed,
    Unauthorized,
}

impl From<io::Error> for SyncError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::Network(err) => write!(f, "{err}"),
            Self::Crypto(err) => write!(f, "{err}"),
            Self::Changed => write!(f, "save changed or missing strong ETag"),
            Self::Unauthorized => write!(f, "sync device is revoked or unauthorized"),
        }
    }
}

impl std::error::Error for SyncError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalSlotRef {
    pub game_id: String,
    pub slot: u32,
    pub updated_at: u64,
    pub size_bytes: u64,
    pub core_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupEntry {
    pub file_name: String,
    pub game_id: String,
    pub slot: u32,
    pub updated_at: u64,
    pub size_bytes: u64,
}

pub trait SyncProvider {
    fn read_local(&self, game_id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError>;
    /// 轻量存在性探测（只 stat 文件，不读内容/不校验哈希）。
    /// 用于列表页的存档计数展示，避免每次搜索都读+哈希全部存档。
    fn has_local(&self, _game_id: &str, _slot: u32) -> bool {
        false
    }
    /// 轻量读取槽位元数据与体积（不读存档字节）。
    fn local_slot_info(&self, _game_id: &str, _slot: u32) -> Option<LocalSlotRef> {
        None
    }
    fn delete_local(&self, _game_id: &str, _slot: u32) -> Result<bool, SyncError> {
        Ok(false)
    }
    fn list_local_slots(&self) -> Vec<LocalSlotRef> {
        Vec::new()
    }
    fn list_backups(&self) -> Vec<BackupEntry> {
        Vec::new()
    }
    fn restore_backup(&self, _file_name: &str) -> Result<SaveArtifact, SyncError> {
        Err(SyncError::Io(io::Error::new(
            io::ErrorKind::Unsupported,
            "backup restore unsupported",
        )))
    }
    fn read_remote(&self, game_id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError>;
    fn write_local(&self, artifact: &SaveArtifact) -> Result<(), SyncError>;
    fn write_remote(&self, artifact: &SaveArtifact) -> Result<(), SyncError>;
    fn backup_local(&self, artifact: &SaveArtifact) -> Result<(), SyncError>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RotationMigrationReport {
    pub migrated: usize,
    pub skipped_missing: usize,
    pub failed: usize,
}

/// 轮换配对密钥后，使用旧密钥解密已知云端槽位并用新密钥带 `If-Match` 原地重加密（SYNC-009）。
pub fn migrate_webdav_encryption(
    local_root: impl Into<PathBuf>,
    url: &str,
    username: String,
    password: String,
    old_passphrase: &str,
    new_passphrase: &str,
    slots: &[(String, u32)],
) -> Result<RotationMigrationReport, SyncError> {
    if new_passphrase.trim().is_empty() || new_passphrase == "prototype-change-me" {
        return Err(SyncError::Crypto(
            "invalid replacement encryption key".into(),
        ));
    }
    let provider = WebDavProvider::new(
        local_root,
        url,
        username,
        password,
        old_passphrase.to_owned(),
    )?;
    let new_key = EnvelopeKey::from_password(new_passphrase);
    let mut seen = std::collections::HashSet::new();
    let mut report = RotationMigrationReport::default();
    for (game_id, slot) in slots {
        if !seen.insert((game_id.clone(), *slot)) {
            continue;
        }
        match provider.reencrypt_remote_slot(game_id, *slot, &new_key) {
            Ok(true) => report.migrated += 1,
            Ok(false) => report.skipped_missing += 1,
            Err(_) => report.failed += 1,
        }
    }
    Ok(report)
}

#[derive(Clone, Debug)]
pub struct LocalFolderProvider {
    root: PathBuf,
    pub(super) battery_dir: Option<PathBuf>,
}

impl LocalFolderProvider {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, SyncError> {
        let provider = Self {
            root: root.into(),
            battery_dir: None,
        };
        fs::create_dir_all(provider.local_dir())?;
        fs::create_dir_all(provider.remote_dir())?;
        fs::create_dir_all(provider.backup_dir())?;
        Ok(provider)
    }

    fn local_dir(&self) -> PathBuf {
        self.root.join("local")
    }
    fn remote_dir(&self) -> PathBuf {
        self.root.join("remote")
    }
    fn backup_dir(&self) -> PathBuf {
        self.root.join("backups")
    }
    fn stem(game_id: &str, slot: u32) -> String {
        format!("{}_slot{}", game_id, slot)
    }
    fn read_from(
        &self,
        dir: PathBuf,
        game_id: &str,
        slot: u32,
    ) -> Result<Option<SaveArtifact>, SyncError> {
        let stem = Self::stem(game_id, slot);
        let _lock = Self::lock_dir(&dir)?;
        let data_path = dir.join(format!("{stem}.sav"));
        let meta_path = dir.join(format!("{stem}.meta"));
        if !data_path.exists() && !meta_path.exists() {
            return Ok(None);
        }
        let bytes = fs::read(data_path)?;
        Self::recover_metadata(&dir, &stem, &bytes)?;
        let meta = fs::read_to_string(meta_path)?;
        let fields = parse_metadata(&meta);
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid save or mismatched metadata",
            )
        };
        let field = |key: &str| fields.get(key).map(String::as_str).ok_or_else(invalid);
        if field("game_id")? != game_id || field("slot")? != slot.to_string() || bytes.is_empty() {
            return Err(invalid().into());
        }
        let mut artifact =
            SaveArtifact::new(game_id, field("platform")?, field("core_id")?, slot, bytes);
        if field("content_hash")? != artifact.content_hash {
            return Err(invalid().into());
        }
        artifact.updated_at = field("updated_at")?.parse().map_err(|_| invalid())?;
        Ok(Some(artifact))
    }
    // 调用方持目录锁。数据已发布但元数据未改名时，严格核对内容与目标文件名。
    fn recover_metadata(dir: &std::path::Path, stem: &str, bytes: &[u8]) -> io::Result<()> {
        let pending = dir.join(format!("{stem}.meta.tmp"));
        if !pending.is_file() || bytes.is_empty() || dir.join(format!("{stem}.sav.tmp")).exists() {
            return Ok(());
        }
        let text = fs::read_to_string(&pending)?;
        let fields = parse_metadata(&text);
        let (Some(game), Some(slot), Some(updated)) = (
            fields.get("game_id"),
            fields.get("slot").and_then(|s| s.parse::<u32>().ok()),
            fields.get("updated_at").and_then(|s| s.parse::<u64>().ok()),
        ) else {
            return Ok(());
        };
        let hash = hash_bytes(bytes);
        if (stem == Self::stem(game, slot) || stem == format!("{game}_{slot}_{updated}_{hash}"))
            && fields.get("content_hash") == Some(&hash)
            && fields.contains_key("platform")
            && fields.contains_key("core_id")
        {
            fs::rename(pending, dir.join(format!("{stem}.meta")))?;
        }
        Ok(())
    }

    fn recover_pending(dir: &std::path::Path, stem: &str) {
        if !dir.join(format!("{stem}.meta.tmp")).is_file() {
            return;
        }
        let Ok(_lock) = Self::lock_dir(dir) else {
            return;
        };
        if let Ok(bytes) = fs::read(dir.join(format!("{stem}.sav"))) {
            let _ = Self::recover_metadata(dir, stem, &bytes);
        }
    }

    // 正常列表只读元数据，遇到中断的发布才读取对应存档。使用集合避免改名后重复列出。
    fn metadata_paths(dir: &std::path::Path) -> std::collections::BTreeSet<PathBuf> {
        let mut paths = std::collections::BTreeSet::new();
        let Ok(entries) = fs::read_dir(dir) else {
            return paths;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(stem) = path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_suffix(".meta.tmp"))
            {
                Self::recover_pending(dir, stem);
                paths.insert(path.with_extension(""));
            } else if path.extension().is_some_and(|ext| ext == "meta") {
                paths.insert(path);
            }
        }
        paths
    }

    fn write_to(&self, dir: PathBuf, artifact: &SaveArtifact) -> Result<(), SyncError> {
        Self::write_pair(
            &dir,
            &Self::stem(&artifact.game_id, artifact.slot),
            artifact,
        )
    }

    fn lock_dir(dir: &std::path::Path) -> io::Result<fs::File> {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(".write.lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn write_pair(
        dir: &std::path::Path,
        stem: &str,
        artifact: &SaveArtifact,
    ) -> Result<(), SyncError> {
        fs::create_dir_all(dir)?;
        let _lock = Self::lock_dir(dir)?;
        if artifact.bytes.is_empty() || hash_bytes(&artifact.bytes) != artifact.content_hash {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid save").into());
        }
        let tmp_data = dir.join(format!("{stem}.sav.tmp"));
        let tmp_meta = dir.join(format!("{stem}.meta.tmp"));
        use std::io::Write;
        for (path, data) in [
            (&tmp_data, artifact.bytes.as_slice()),
            (&tmp_meta, artifact.metadata().as_bytes()),
        ] {
            let mut file = fs::File::create(path)?;
            file.write_all(data)?;
            file.sync_all()?;
        }
        fs::rename(tmp_data, dir.join(format!("{stem}.sav")))?;
        fs::rename(tmp_meta, dir.join(format!("{stem}.meta")))?;
        Ok(())
    }
}

impl SyncProvider for LocalFolderProvider {
    fn read_local(&self, game_id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError> {
        if slot == battery::BATTERY_SLOT {
            if let Some(dir) = &self.battery_dir {
                return battery::read(dir, game_id);
            }
        }
        self.read_from(self.local_dir(), game_id, slot)
    }
    fn has_local(&self, game_id: &str, slot: u32) -> bool {
        if slot == battery::BATTERY_SLOT {
            if let Some(dir) = &self.battery_dir {
                return battery::has(dir, game_id);
            }
        }
        let stem = Self::stem(game_id, slot);
        let dir = self.local_dir();
        Self::recover_pending(&dir, &stem);
        dir.join(format!("{stem}.sav")).exists() && dir.join(format!("{stem}.meta")).exists()
    }
    fn local_slot_info(&self, game_id: &str, slot: u32) -> Option<LocalSlotRef> {
        if slot == battery::BATTERY_SLOT {
            if let Some(dir) = &self.battery_dir {
                return battery::slot_info(dir, game_id);
            }
        }
        let stem = Self::stem(game_id, slot);
        let dir = self.local_dir();
        Self::recover_pending(&dir, &stem);
        let data_path = dir.join(format!("{stem}.sav"));
        let meta_path = dir.join(format!("{stem}.meta"));
        let size_bytes = fs::metadata(&data_path).ok()?.len();
        let meta = fs::read_to_string(&meta_path).ok()?;
        let fields = parse_metadata(&meta);
        Some(LocalSlotRef {
            game_id: fields.get("game_id")?.clone(),
            slot: fields.get("slot")?.parse().ok()?,
            updated_at: fields.get("updated_at")?.parse().ok()?,
            size_bytes,
            core_id: fields.get("core_id").cloned().unwrap_or_default(),
        })
    }
    fn delete_local(&self, game_id: &str, slot: u32) -> Result<bool, SyncError> {
        if slot == battery::BATTERY_SLOT {
            if let Some(dir) = &self.battery_dir {
                return battery::delete(dir, game_id);
            }
        }
        let stem = Self::stem(game_id, slot);
        let dir = self.local_dir();
        let _lock = Self::lock_dir(&dir)?;
        let mut removed = false;
        for ext in ["sav", "meta", "sav.tmp", "meta.tmp"] {
            let path = dir.join(format!("{stem}.{ext}"));
            if path.exists() {
                fs::remove_file(path)?;
                removed = true;
            }
        }
        Ok(removed)
    }
    fn list_local_slots(&self) -> Vec<LocalSlotRef> {
        let mut out = Vec::new();
        for path in Self::metadata_paths(&self.local_dir()) {
            let Ok(meta) = fs::read_to_string(&path) else {
                continue;
            };
            let fields = parse_metadata(&meta);
            let Some(game_id) = fields.get("game_id").cloned() else {
                continue;
            };
            let Ok(slot) = fields
                .get("slot")
                .map(String::as_str)
                .unwrap_or("")
                .parse::<u32>()
            else {
                continue;
            };
            let updated_at = fields
                .get("updated_at")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let size_bytes = fs::metadata(path.with_extension("sav"))
                .map(|m| m.len())
                .unwrap_or(0);
            let core_id = fields.get("core_id").cloned().unwrap_or_default();
            out.push(LocalSlotRef {
                game_id,
                slot,
                updated_at,
                size_bytes,
                core_id,
            });
        }
        out.sort_by(|a, b| {
            retrobox_domain::save::save_micros(b.updated_at)
                .cmp(&retrobox_domain::save::save_micros(a.updated_at))
        });
        out
    }
    fn list_backups(&self) -> Vec<BackupEntry> {
        let mut out = Vec::new();
        for path in Self::metadata_paths(&self.backup_dir()) {
            let Ok(meta) = fs::read_to_string(&path) else {
                continue;
            };
            let fields = parse_metadata(&meta);
            let Some(game_id) = fields.get("game_id").cloned() else {
                continue;
            };
            let Ok(slot) = fields
                .get("slot")
                .map(String::as_str)
                .unwrap_or("")
                .parse::<u32>()
            else {
                continue;
            };
            let updated_at = fields
                .get("updated_at")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let sav_path = path.with_extension("sav");
            if !sav_path.exists() {
                continue;
            }
            let size_bytes = fs::metadata(&sav_path).map(|m| m.len()).unwrap_or(0);
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            out.push(BackupEntry {
                file_name: stem.to_owned(),
                game_id,
                slot,
                updated_at,
                size_bytes,
            });
        }
        out.sort_by(|a, b| {
            retrobox_domain::save::save_micros(b.updated_at)
                .cmp(&retrobox_domain::save::save_micros(a.updated_at))
        });
        out
    }
    fn restore_backup(&self, file_name: &str) -> Result<SaveArtifact, SyncError> {
        let dir = self.backup_dir();
        if file_name.is_empty() || file_name.contains(['/', '\\', ':']) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid backup name").into());
        }
        let lock = Self::lock_dir(&dir)?;
        let sav_path = dir.join(format!("{file_name}.sav"));
        let meta_path = dir.join(format!("{file_name}.meta"));
        let bytes = fs::read(&sav_path)?;
        let meta = fs::read_to_string(&meta_path)?;
        let fields = parse_metadata(&meta);
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid backup save");
        let field = |k: &str| fields.get(k).map(String::as_str).ok_or_else(invalid);
        let game_id = field("game_id")?;
        let slot: u32 = field("slot")?.parse().map_err(|_| invalid())?;
        let mut artifact =
            SaveArtifact::new(game_id, field("platform")?, field("core_id")?, slot, bytes);
        if field("content_hash")? != artifact.content_hash {
            return Err(invalid().into());
        }
        artifact.updated_at = field("updated_at")?.parse().map_err(|_| invalid())?;
        drop(lock);
        // Desktop battery backups are written only when an explicit NES SRAM root is wired.
        if slot != battery::BATTERY_SLOT || self.battery_dir.is_some() {
            self.write_local(&artifact)?;
        }
        Ok(artifact)
    }
    fn read_remote(&self, game_id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError> {
        self.read_from(self.remote_dir(), game_id, slot)
    }
    fn write_local(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        if artifact.slot == battery::BATTERY_SLOT {
            if let Some(dir) = &self.battery_dir {
                return battery::replace(dir, artifact, self);
            }
        }
        if let Some(previous) = self.read_local(&artifact.game_id, artifact.slot)? {
            if previous.core_id != artifact.core_id && matches!(artifact.slot, 0..=9 | retrobox_domain::save::AUTO_SLOT) {
                // A rolling backup would lose the pre-upgrade save on the next exit.
                self.backup_local(&previous)?;
            } else if previous.content_hash != artifact.content_hash {
                // Keep one previous generation per slot, including its original metadata.
                self.write_to(self.backup_dir(), &previous)?;
            }
        }
        self.write_to(self.local_dir(), artifact)
    }
    fn write_remote(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        self.write_to(self.remote_dir(), artifact)
    }
    fn backup_local(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        let stem = format!(
            "{}_{}_{}_{}",
            artifact.game_id, artifact.slot, artifact.updated_at, artifact.content_hash
        );
        Self::write_pair(&self.backup_dir(), &stem, artifact)
    }
}

pub enum ConflictChoice {
    KeepLocal,
    UseRemote,
}

enum Revision {
    Missing,
    Present(reqwest::header::HeaderValue),
}
pub struct WebDavProvider {
    local: LocalFolderProvider,
    client: Client,
    base_url: String,
    username: String,
    password: String,
    revision: std::sync::Mutex<Option<(String, Revision)>>,
    encryption: EnvelopeKey,
}

impl WebDavProvider {
    pub fn new(
        local_root: impl Into<PathBuf>,
        base_url: impl Into<String>,
        username: String,
        password: String,
        encryption_password: String,
    ) -> Result<Self, SyncError> {
        let url = reqwest::Url::parse(&base_url.into())
            .map_err(|_| SyncError::Network("invalid URL".into()))?;
        let loopback = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
        if !(url.scheme() == "https" || (loopback && url.scheme() == "http"))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || encryption_password.trim().is_empty()
            || encryption_password == "prototype-change-me"
        {
            return Err(SyncError::Network("invalid WebDAV settings".into()));
        }
        let client = Client::builder();
        #[cfg(test)]
        let client = webdav_tests::fixture_client(client, &url);
        Ok(Self {
            revision: Default::default(),
            local: LocalFolderProvider::new(local_root)?,
            client: client
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .map_err(|e| SyncError::Network(e.to_string()))?,
            base_url: url.as_str().trim_end_matches('/').to_owned(),
            username,
            password,
            encryption: EnvelopeKey::from_password(encryption_password),
        })
    }
    /// Test-only trust anchor restricted to an isolated loopback endpoint.
    #[cfg(debug_assertions)]
    pub fn loopback_fixture(
        root: &std::path::Path,
        port: u16,
        ca: &[u8],
        secret: String,
    ) -> Result<Self, SyncError> {
        let mut dav = Self::new(
            root,
            format!("https://127.0.0.1:{port}/dav"),
            "fixture".into(),
            "fixture".into(),
            secret,
        )?;
        let cert = reqwest::Certificate::from_pem(ca)
            .map_err(|_| SyncError::Network("fixture CA".into()))?;
        dav.client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .add_root_certificate(cert)
            .build()
            .map_err(|e| SyncError::Network(e.to_string()))?;
        Ok(dav)
    }
    fn remote_url(&self, game_id: &str, slot: u32) -> String {
        format!("{}/{}_slot{}.sav", self.base_url, game_id, slot)
    }
    fn auth_request(
        &self,
        request: reqwest::blocking::RequestBuilder,
    ) -> Result<reqwest::blocking::RequestBuilder, SyncError> {
        if !self.username.is_empty() {
            Ok(request.basic_auth(&self.username, Some(&self.password)))
        } else {
            Ok(request)
        }
    }
    fn read_remote_http(
        &self,
        game_id: &str,
        slot: u32,
    ) -> Result<Option<SaveArtifact>, SyncError> {
        let url = self.remote_url(game_id, slot);
        *self.revision.lock().unwrap() = None;
        let response = self
            .auth_request(self.client.get(&url))?
            .send()
            .map_err(|e| SyncError::Network(e.to_string()))?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            *self.revision.lock().unwrap() = Some((url, Revision::Missing));
            return Ok(None);
        }
        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            || response.status() == reqwest::StatusCode::FORBIDDEN
        {
            return Err(SyncError::Unauthorized);
        }
        if !response.status().is_success() {
            return Err(SyncError::Network(format!(
                "WebDAV GET failed: {}",
                response.status()
            )));
        }
        let tag = response
            .headers()
            .get(reqwest::header::ETAG)
            .filter(|tag| {
                let bytes = tag.as_bytes();
                bytes.len() >= 2
                    && bytes.starts_with(b"\"")
                    && bytes.ends_with(b"\"")
                    && !bytes[1..bytes.len() - 1].contains(&b'"')
            })
            .cloned();
        const LIMIT: u64 = 128 * 1024 * 1024;
        use std::io::Read;
        let mut encrypted = Vec::new();
        response
            .take(LIMIT + 1)
            .read_to_end(&mut encrypted)
            .map_err(|_| SyncError::Network("download failed".into()))?;
        if encrypted.len() as u64 > LIMIT {
            return Err(SyncError::Network("save too large".into()));
        }
        let decoded = self
            .encryption
            .decrypt(&encrypted)
            .map_err(SyncError::Crypto)?;
        let artifact = decode_artifact(&decoded)?;
        if let Some(tag) = tag {
            *self.revision.lock().unwrap() = Some((url, Revision::Present(tag)));
        }
        Ok(Some(artifact))
    }
    fn write_encrypted_remote_http(
        &self,
        game_id: &str,
        slot: u32,
        encrypted: Vec<u8>,
    ) -> Result<(), SyncError> {
        if encrypted.len() > 128 * 1024 * 1024 {
            return Err(SyncError::Network("save too large".into()));
        }
        let url = self.remote_url(game_id, slot);
        let (_, revision) = self
            .revision
            .lock()
            .unwrap()
            .take()
            .filter(|(id, _)| id == &url)
            .ok_or(SyncError::Changed)?;
        let request = self.client.put(url).body(encrypted);
        let request = match revision {
            Revision::Missing => request.header(reqwest::header::IF_NONE_MATCH, "*"),
            Revision::Present(tag) => request.header(reqwest::header::IF_MATCH, tag),
        };
        let response = self
            .auth_request(request)?
            .send()
            .map_err(|e| SyncError::Network(e.to_string()))?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            || response.status() == reqwest::StatusCode::FORBIDDEN
        {
            return Err(SyncError::Unauthorized);
        }
        if response.status() == reqwest::StatusCode::PRECONDITION_FAILED {
            return Err(SyncError::Changed);
        }
        if !matches!(response.status().as_u16(), 200 | 201 | 204) {
            return Err(SyncError::Network(format!(
                "WebDAV PUT failed: {}",
                response.status()
            )));
        }
        Ok(())
    }

    fn write_remote_http(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        let encrypted = self
            .encryption
            .encrypt(&encode_artifact(artifact))
            .map_err(SyncError::Crypto)?;
        self.write_encrypted_remote_http(&artifact.game_id, artifact.slot, encrypted)
    }

    /// 用新密钥重加密远端已有槽位（依赖前置 GET 拿到的强 ETag，避免盲覆盖）。
    pub fn reencrypt_remote_slot(
        &self,
        game_id: &str,
        slot: u32,
        new_key: &EnvelopeKey,
    ) -> Result<bool, SyncError> {
        let Some(artifact) = self.read_remote_http(game_id, slot)? else {
            return Ok(false);
        };
        let encrypted = new_key
            .encrypt(&encode_artifact(&artifact))
            .map_err(SyncError::Crypto)?;
        self.write_encrypted_remote_http(game_id, slot, encrypted)?;
        Ok(true)
    }

    pub fn test_connection(&self) -> Result<(), SyncError> {
        let probe = format!("{}/.retrobox_probe_missing", self.base_url);
        let response = self
            .auth_request(self.client.get(&probe))?
            .send()
            .map_err(|e| SyncError::Network(e.to_string()))?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            || response.status() == reqwest::StatusCode::FORBIDDEN
        {
            return Err(SyncError::Unauthorized);
        }
        if response.status().is_success() || response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        Err(SyncError::Network(format!(
            "WebDAV returned {}",
            response.status()
        )))
    }
}

impl SyncProvider for WebDavProvider {
    fn read_local(&self, game_id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError> {
        self.local.read_local(game_id, slot)
    }
    fn has_local(&self, game_id: &str, slot: u32) -> bool {
        self.local.has_local(game_id, slot)
    }
    fn local_slot_info(&self, game_id: &str, slot: u32) -> Option<LocalSlotRef> {
        self.local.local_slot_info(game_id, slot)
    }
    fn delete_local(&self, game_id: &str, slot: u32) -> Result<bool, SyncError> {
        self.local.delete_local(game_id, slot)
    }
    fn list_local_slots(&self) -> Vec<LocalSlotRef> {
        self.local.list_local_slots()
    }
    fn list_backups(&self) -> Vec<BackupEntry> {
        self.local.list_backups()
    }
    fn restore_backup(&self, file_name: &str) -> Result<SaveArtifact, SyncError> {
        self.local.restore_backup(file_name)
    }
    fn read_remote(&self, game_id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError> {
        self.read_remote_http(game_id, slot)
    }
    fn write_local(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        self.local.write_local(artifact)
    }
    fn write_remote(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        self.write_remote_http(artifact)
    }
    fn backup_local(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        self.local.backup_local(artifact)
    }
}

impl<T: SyncProvider + ?Sized> SyncProvider for Box<T> {
    fn read_local(&self, game_id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError> {
        (**self).read_local(game_id, slot)
    }
    fn has_local(&self, game_id: &str, slot: u32) -> bool {
        (**self).has_local(game_id, slot)
    }
    fn local_slot_info(&self, game_id: &str, slot: u32) -> Option<LocalSlotRef> {
        (**self).local_slot_info(game_id, slot)
    }
    fn delete_local(&self, game_id: &str, slot: u32) -> Result<bool, SyncError> {
        (**self).delete_local(game_id, slot)
    }
    fn list_local_slots(&self) -> Vec<LocalSlotRef> {
        (**self).list_local_slots()
    }
    fn list_backups(&self) -> Vec<BackupEntry> {
        (**self).list_backups()
    }
    fn restore_backup(&self, file_name: &str) -> Result<SaveArtifact, SyncError> {
        (**self).restore_backup(file_name)
    }
    fn read_remote(&self, game_id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError> {
        (**self).read_remote(game_id, slot)
    }
    fn write_local(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        (**self).write_local(artifact)
    }
    fn write_remote(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        (**self).write_remote(artifact)
    }
    fn backup_local(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        (**self).backup_local(artifact)
    }
}

fn encode_artifact(artifact: &SaveArtifact) -> Vec<u8> {
    let header = format!(
        "{}\n{}\n{}\n{}\n{}\n",
        artifact.game_id, artifact.platform, artifact.core_id, artifact.slot, artifact.updated_at
    );
    let mut bytes = header.into_bytes();
    bytes.extend_from_slice(&artifact.bytes);
    bytes
}

fn decode_artifact(bytes: &[u8]) -> Result<SaveArtifact, SyncError> {
    let mut split = bytes.splitn(6, |byte| *byte == b'\n');
    let text = |part: Option<&[u8]>| {
        part.ok_or_else(|| SyncError::Crypto("invalid artifact".into()))
            .and_then(|v| {
                String::from_utf8(v.to_vec())
                    .map_err(|_| SyncError::Crypto("invalid artifact text".into()))
            })
    };
    let game_id = text(split.next())?;
    let platform = text(split.next())?;
    let core_id = text(split.next())?;
    let slot = text(split.next())?
        .parse()
        .map_err(|_| SyncError::Crypto("invalid slot".into()))?;
    let updated_at = text(split.next())?
        .parse()
        .map_err(|_| SyncError::Crypto("invalid timestamp".into()))?;
    let payload = split.next().unwrap_or_default().to_vec();
    Ok(SaveArtifact {
        game_id,
        platform,
        core_id,
        slot,
        content_hash: hash_bytes(&payload),
        updated_at,
        bytes: payload,
    })
}

pub struct SyncEngine<P: SyncProvider> {
    provider: P,
    conflict: std::sync::Mutex<Option<(String, u32, String, String)>>,
}

impl<P: SyncProvider> SyncEngine<P> {
    pub fn new(provider: P) -> Self {
        Self {
            provider,
            conflict: Default::default(),
        }
    }
    pub fn save_local(&self, artifact: &SaveArtifact) -> Result<(), SyncError> {
        self.provider.write_local(artifact)
    }

    pub fn load_local(&self, game_id: &str, slot: u32) -> Result<Option<SaveArtifact>, SyncError> {
        self.provider.read_local(game_id, slot)
    }
    /// 列表计数只探测文件，发现上次写入中断时才读取存档以校验元数据。
    pub fn has_local(&self, game_id: &str, slot: u32) -> bool {
        self.provider.has_local(game_id, slot)
    }
    pub fn local_slot_info(&self, game_id: &str, slot: u32) -> Option<LocalSlotRef> {
        self.provider.local_slot_info(game_id, slot)
    }
    pub fn delete_local(&self, game_id: &str, slot: u32) -> Result<bool, SyncError> {
        self.provider.delete_local(game_id, slot)
    }
    pub fn list_local_slots(&self) -> Vec<LocalSlotRef> {
        self.provider.list_local_slots()
    }
    pub fn list_backups(&self) -> Vec<BackupEntry> {
        self.provider.list_backups()
    }
    pub fn restore_backup(&self, file_name: &str) -> Result<SaveArtifact, SyncError> {
        self.provider.restore_backup(file_name)
    }
    /// App policy. Keep the explicit conflict API for manual recovery and legacy callers.
    pub fn sync_latest(&self, game: &str, slot: u32) -> Result<SyncStatus, SyncError> {
        self.sync_latest_checked(game, slot, |_| Ok(()))
    }

    pub fn sync_latest_checked(
        &self,
        game: &str,
        slot: u32,
        validate: impl Fn(&SaveArtifact) -> Result<(), SyncError>,
    ) -> Result<SyncStatus, SyncError> {
        use retrobox_domain::save::{matches_save_core, save_micros};
        for _ in 0..3 {
            // Observe a save made while the GET was in flight before choosing a winner.
            let remote = self.provider.read_remote(game, slot)?;
            let local = self.provider.read_local(game, slot)?;
            for a in local.iter().chain(remote.iter()) {
                if a.game_id != game
                    || a.slot != slot
                    || a.bytes.is_empty()
                    || a.content_hash != hash_bytes(&a.bytes)
                    || game.rsplit_once('-').is_some_and(|(platform, suffix)| {
                        suffix.len() == 16 && platform != a.platform
                    })
                {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid save").into());
                }
                validate(a)?;
            }
            let result = match (&local, &remote) {
                (None, None) => return Ok(SyncStatus::LocalOnly),
                (Some(a), None) => self.provider.write_remote(a),
                (None, Some(b)) => self.provider.write_local(b),
                (Some(a), Some(b)) => {
                    if a.platform != b.platform || !matches_save_core(slot, &a.core_id, &b.core_id)
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "incompatible save",
                        )
                        .into());
                    }
                    let left = (save_micros(a.updated_at), &a.content_hash);
                    let right = (save_micros(b.updated_at), &b.content_hash);
                    if left == right {
                        return Ok(SyncStatus::Synced);
                    }
                    let (winner, loser) = if left > right { (a, b) } else { (b, a) };
                    if winner.content_hash != loser.content_hash {
                        self.provider.backup_local(loser)?;
                    }
                    if left > right {
                        self.provider.write_remote(a)
                    } else {
                        self.provider.write_local(b)
                    }
                }
            };
            match result {
                Err(SyncError::Changed) => continue, // WebDAV 412: re-read both sides and compare again.
                other => return other.map(|_| SyncStatus::Synced),
            }
        }
        Err(SyncError::Changed)
    }

    pub fn sync(
        &self,
        game_id: &str,
        slot: u32,
        choice: Option<ConflictChoice>,
    ) -> Result<SyncStatus, SyncError> {
        let previous = self.conflict.lock().unwrap().take();
        let local = self.provider.read_local(game_id, slot)?;
        let remote = self.provider.read_remote(game_id, slot)?;
        if let Some(r) = &remote {
            if r.game_id != game_id
                || r.slot != slot
                || r.bytes.is_empty()
                || local
                    .as_ref()
                    .is_some_and(|l| l.platform != r.platform ||
                        !retrobox_domain::save::matches_save_core(slot, &l.core_id, &r.core_id))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "incompatible remote state",
                )
                .into());
            }
        }
        let snapshot = local.as_ref().zip(remote.as_ref()).map(|(l, r)| {
            (
                game_id.to_owned(),
                slot,
                l.content_hash.clone(),
                r.content_hash.clone(),
            )
        });
        if choice.is_some() && (previous.is_none() || previous != snapshot) {
            return Err(SyncError::Changed);
        }
        match (local, remote) {
            (None, None) => Ok(SyncStatus::LocalOnly),
            (Some(local), None) => {
                self.provider.write_remote(&local)?;
                Ok(SyncStatus::Synced)
            }
            (None, Some(remote)) => {
                self.provider.write_local(&remote)?;
                Ok(SyncStatus::Synced)
            }
            (Some(local), Some(remote)) if local.content_hash == remote.content_hash => {
                Ok(SyncStatus::Synced)
            }
            (Some(local), Some(remote)) => match choice {
                None => {
                    *self.conflict.lock().unwrap() = snapshot;
                    Ok(SyncStatus::Conflict)
                }
                Some(ConflictChoice::KeepLocal) => {
                    self.provider.backup_local(&remote)?;
                    self.provider.write_remote(&local)?;
                    Ok(SyncStatus::Synced)
                }
                Some(ConflictChoice::UseRemote) => {
                    self.provider.write_local(&remote)?;
                    Ok(SyncStatus::Synced)
                }
            },
        }
    }
}

fn parse_metadata(text: &str) -> std::collections::HashMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root() -> PathBuf {
        // 纳秒时间戳在 macOS 上可能同刻起跑撞名（两测试互删目录导致
        // 偶发 NotFound），追加分内递增序号保证唯一。
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "retrobox-sync-test-{}-{seq}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn previous_generation_and_slots_are_independent() {
        let root = temp_root();
        let p = LocalFolderProvider::new(&root).unwrap();
        for (slot, byte) in [(0, 1), (1, 2), (99, 3), (0, 4)] {
            p.write_local(&SaveArtifact::new(
                "nds-test",
                "nds",
                "core",
                slot,
                vec![byte],
            ))
            .unwrap();
        }
        for (slot, byte) in [(0, 4), (1, 2), (99, 3)] {
            assert_eq!(
                p.read_local("nds-test", slot).unwrap().unwrap().bytes,
                [byte]
            );
        }
        assert_eq!(
            p.read_from(p.backup_dir(), "nds-test", 0)
                .unwrap()
                .unwrap()
                .bytes,
            [1]
        );
        assert!(p.read_local("nds-other", 0).unwrap().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn build_change_preserves_original_and_still_requires_conflict_resolution() {
        let root = temp_root();
        let engine = SyncEngine::new(LocalFolderProvider::new(&root).unwrap());
        let state = |core, b| SaveArtifact::new("g", "nes", core, 99, vec![b]);
        engine.save_local(&state("a@old", 1)).unwrap();
        engine.provider.write_remote(&state("b@new", 2)).unwrap();
        assert!(engine.sync("g", 99, None).is_err());
        engine.provider.write_remote(&state("a@new", 2)).unwrap();
        assert_eq!(engine.sync("g", 99, None).unwrap(), SyncStatus::Conflict);
        assert_eq!(engine.load_local("g", 99).unwrap().unwrap().bytes, [1]);
        engine.sync("g", 99, Some(ConflictChoice::UseRemote)).unwrap();
        let original = engine.list_backups().pop().unwrap();
        engine.save_local(&state("a@new", 3)).unwrap();
        let restored = engine.restore_backup(&original.file_name).unwrap();
        assert_eq!(restored.bytes, [1]);
        assert_eq!(restored.core_id, "a@old");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn corruption_blocks_load_overwrite_and_upload() {
        let root = temp_root();
        let engine = SyncEngine::new(LocalFolderProvider::new(&root).unwrap());
        let a = SaveArtifact::new("nds-test", "nds", "core", 2, vec![1]);
        engine.save_local(&a).unwrap();
        fs::write(root.join("local/nds-test_slot2.sav"), [2]).unwrap();
        assert!(engine.load_local("nds-test", 2).is_err());
        assert!(engine.save_local(&a).is_err());
        assert!(engine.sync("nds-test", 2, None).is_err());
        assert!(engine
            .provider
            .read_remote("nds-test", 2)
            .unwrap()
            .is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_save_uploads_to_remote() {
        let root = temp_root();
        let provider = LocalFolderProvider::new(&root).unwrap();
        let engine = SyncEngine::new(provider);
        let artifact = SaveArtifact::new("test-game", "snes", "test-core", 0, b"local".to_vec());
        engine.save_local(&artifact).unwrap();
        assert_eq!(
            engine.sync("test-game", 0, None).unwrap(),
            SyncStatus::Synced
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn divergent_versions_require_choice() {
        let root = temp_root();
        let provider = LocalFolderProvider::new(&root).unwrap();
        let engine = SyncEngine::new(provider);
        let local = SaveArtifact::new("test-game", "snes", "test-core", 0, b"local".to_vec());
        let remote = SaveArtifact::new("test-game", "snes", "test-core", 0, b"remote".to_vec());
        engine.save_local(&local).unwrap();
        engine.provider.write_remote(&remote).unwrap();
        assert_eq!(
            engine.sync("test-game", 0, None).unwrap(),
            SyncStatus::Conflict
        );
        assert_eq!(
            engine
                .sync("test-game", 0, Some(ConflictChoice::KeepLocal))
                .unwrap(),
            SyncStatus::Synced
        );
        let backup = engine.list_backups().pop().unwrap();
        let meta = root
            .join("backups")
            .join(format!("{}.meta", backup.file_name));
        fs::rename(&meta, meta.with_extension("meta.tmp")).unwrap();
        let backups = engine.list_backups();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            engine.restore_backup(&backups[0].file_name).unwrap().bytes,
            remote.bytes
        );
        assert_eq!(
            engine.load_local("test-game", 0).unwrap().unwrap().bytes,
            remote.bytes
        );
        assert_eq!(engine.list_backups().len(), 2);
        assert_eq!(
            engine.restore_backup("test-game_slot0").unwrap().bytes,
            local.bytes
        );
        assert!(engine.restore_backup("../local/test-game_slot0").is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn interrupted_publish_recovers_only_matching_metadata_for_all_slots() {
        let root = temp_root();
        let p = LocalFolderProvider::new(&root).unwrap();
        for slot in (0..10).chain([99, 100]) {
            let a = SaveArtifact::new("test", "nes", "core", slot, vec![slot as u8]);
            p.write_local(&a).unwrap();
            let meta = root.join(format!("local/test_slot{slot}.meta"));
            let tmp = meta.with_extension("meta.tmp");
            fs::rename(&meta, &tmp).unwrap();
            if slot == 9 {
                assert!(p.has_local("test", slot));
            } else if slot == 100 {
                assert!(p.list_local_slots().iter().any(|s| s.slot == slot));
            }
            assert_eq!(p.read_local("test", slot).unwrap().unwrap().bytes, a.bytes);
            assert!(meta.exists() && !tmp.exists());
            fs::write(&tmp, a.metadata().replace("game_id=test", "game_id=other")).unwrap();
            fs::remove_file(&meta).unwrap();
            assert!(p.read_local("test", slot).is_err());
            assert!(!meta.exists());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn has_local_forwards_through_boxed_provider_and_requires_sav_and_meta() {
        let root = temp_root();
        let provider: Box<dyn SyncProvider + Send + Sync> =
            Box::new(LocalFolderProvider::new(&root).unwrap());
        let engine = SyncEngine::new(provider);
        assert!(!engine.has_local("nds-test", 0));

        // 只有孤立 .sav（缺少 .meta）时 read_local 会失败，has_local 同样不应误判为存在。
        fs::write(root.join("local/nds-test_slot2.sav"), [1]).unwrap();
        assert!(!engine.has_local("nds-test", 2));

        engine
            .save_local(&SaveArtifact::new("nds-test", "nds", "core", 0, vec![1]))
            .unwrap();
        engine
            .save_local(&SaveArtifact::new("nds-test", "nds", "core", 99, vec![2]))
            .unwrap();
        assert!(engine.has_local("nds-test", 0));
        assert!(engine.has_local("nds-test", 99));
        assert!(!engine.has_local("nds-test", 1));
        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(test)]
#[path = "webdav_tests.rs"]
mod webdav_tests;
