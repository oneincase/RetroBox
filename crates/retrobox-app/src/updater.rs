//! 桌面三端（macOS / Windows / Linux）软件内更新与事务性回滚引擎（OPS-002）。
//!
//! 关键不变量：
//! - 更新清单（`release-v1.json`）托管于 GitHub Releases（支持稳定版与 Beta 双通道及自定义 HTTPS 镜像），
//!   下载前强制校验 Ed25519 签名（Canonical JSON 序列化）与 HTTPS 传输约束；
//! - 分块断点续传落地至 `<data_dir>/updates/`，下载后按精确字节大小与 SHA-256 校验；
//! - 安装替换采用「旧版本备份 → 原子替换/安装 → 失败自动回滚」，绝不触碰用户 ROM、存档或配置文件；
//! - 绝不在 UI 线程执行网络 IO、哈希或磁盘解包。

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod exchange;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use exchange::restore_update;
mod migration;
mod probe;
mod space;
pub use migration::migrate_rc1_data;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use ring::signature::{UnparsedPublicKey, ED25519};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const CURRENT_APP_VERSION: &str = match option_env!("RETROBOX_RELEASE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

/// Run against the staged executable before publishing. Never use runtime overrides here.
pub fn verify_release_build(version: &str, public_key: &str) -> bool {
    CURRENT_APP_VERSION == version
        && EMBEDDED_RELEASE_PUBKEY_B64 == public_key
        && !public_key.is_empty()
}

pub const DEFAULT_GITHUB_REPO: &str = "oneincase/RetroBox";

/// 发布流水线（`.github/workflows/release.yml`）签名私钥对应的 Ed25519 公钥（Base64，32 字节）。
/// 构建期可通过 `RETROBOX_UPDATE_PUBKEY_B64` 注入自有发行密钥。
const EMBEDDED_RELEASE_PUBKEY_B64: &str = match option_env!("RETROBOX_UPDATE_PUBKEY_B64") {
    Some(v) => v,
    None => "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateChannel {
    Stable,
    Beta,
}

impl UpdateChannel {
    pub fn parse(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("beta") {
            Self::Beta
        } else {
            Self::Stable
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Stable => Self::Beta,
            Self::Beta => Self::Stable,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseArtifact {
    pub kind: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub schema: u32,
    pub version: String,
    pub channel: String,
    #[serde(default)]
    pub published_at: String,
    #[serde(default)]
    pub notes_en: String,
    #[serde(default)]
    pub notes_zh: String,
    #[serde(default)]
    pub min_updater_version: String,
    pub artifacts: BTreeMap<String, ReleaseArtifact>,
    #[serde(default)]
    pub signature_ed25519: String,
}

#[derive(Serialize)]
struct UnsignedManifest<'a> {
    schema: u32,
    version: &'a str,
    channel: &'a str,
    published_at: &'a str,
    notes_en: &'a str,
    notes_zh: &'a str,
    min_updater_version: &'a str,
    artifacts: &'a BTreeMap<String, ReleaseArtifact>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    Network(String),
    InvalidManifest(String),
    SignatureInvalid(String),
    ChecksumMismatch { expected: String, actual: String },
    UnsupportedPlatform(String),
    Io(String),
    Cancelled,
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Network(m) => write!(f, "network error: {m}"),
            Self::InvalidManifest(m) => write!(f, "invalid manifest: {m}"),
            Self::SignatureInvalid(m) => write!(f, "signature verification failed: {m}"),
            Self::ChecksumMismatch { expected, actual } => {
                write!(f, "checksum mismatch: expected {expected}, got {actual}")
            }
            Self::UnsupportedPlatform(p) => write!(f, "unsupported update target: {p}"),
            Self::Io(m) => write!(f, "filesystem error: {m}"),
            Self::Cancelled => write!(f, "update cancelled"),
        }
    }
}

impl std::error::Error for UpdateError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopPackageMode {
    MacAppBundle,
    WindowsInstaller,
    WindowsPortable,
    LinuxAppImage,
    LinuxTarball,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateAvailable {
    pub manifest: ReleaseManifest,
    pub artifact_key: String,
    pub artifact: ReleaseArtifact,
    pub package_mode: DesktopPackageMode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate { current: String, latest: String },
    Available(UpdateAvailable),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyReport {
    pub version: String,
    pub relaunch_target: Option<PathBuf>,
    pub requires_external_helper: bool,
    // The previous tree must survive a failed process launch and subsequent retries.
    previous_install: Option<(PathBuf, PathBuf)>,
}

pub fn default_pubkey_bytes() -> Result<Vec<u8>, UpdateError> {
    let raw = std::env::var("RETROBOX_UPDATE_PUBKEY_B64")
        .unwrap_or_else(|_| EMBEDDED_RELEASE_PUBKEY_B64.to_owned());
    let decoded = B64
        .decode(raw.trim())
        .map_err(|e| UpdateError::SignatureInvalid(format!("bad base64 pubkey: {e}")))?;
    if decoded.len() != 32 {
        return Err(UpdateError::SignatureInvalid(format!(
            "pubkey must be 32 bytes, got {}",
            decoded.len()
        )));
    }
    Ok(decoded)
}

pub fn manifest_url_for(
    channel: UpdateChannel,
    custom_mirror: &str,
    allow_insecure_localhost: bool,
) -> Result<String, UpdateError> {
    if let Ok(override_url) = std::env::var("RETROBOX_UPDATE_MANIFEST_URL") {
        let trimmed = override_url.trim();
        if !trimmed.is_empty() {
            validate_transport_url(trimmed, true)?;
            return Ok(trimmed.to_owned());
        }
    }
    let mirror = custom_mirror.trim();
    if !mirror.is_empty() {
        validate_transport_url(mirror, allow_insecure_localhost)?;
        return Ok(mirror.to_owned());
    }
    let repo = std::env::var("RETROBOX_UPDATE_REPO")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_GITHUB_REPO.to_owned());
    let url = match channel {
        UpdateChannel::Stable => {
            format!("https://github.com/{repo}/releases/latest/download/release-v1.json")
        }
        UpdateChannel::Beta => {
            format!("https://github.com/{repo}/releases/download/beta-latest/release-v1.json")
        }
    };
    Ok(url)
}

pub fn validate_transport_url(url: &str, allow_insecure_localhost: bool) -> Result<(), UpdateError> {
    if url.starts_with("https://") {
        return Ok(());
    }
    if allow_insecure_localhost
        && (url.starts_with("http://127.0.0.1:")
            || url.starts_with("http://localhost:")
            || url.starts_with("http://[::1]:"))
    {
        return Ok(());
    }
    Err(UpdateError::InvalidManifest(format!(
        "refusing non-HTTPS update URL: {url}"
    )))
}

pub fn canonical_signing_bytes(manifest: &ReleaseManifest) -> Vec<u8> {
    let view = UnsignedManifest {
        schema: manifest.schema,
        version: &manifest.version,
        channel: &manifest.channel,
        published_at: &manifest.published_at,
        notes_en: &manifest.notes_en,
        notes_zh: &manifest.notes_zh,
        min_updater_version: &manifest.min_updater_version,
        artifacts: &manifest.artifacts,
    };
    serde_json::to_vec(&view).expect("manifest canonical JSON serialization cannot fail")
}

pub fn verify_manifest_signature(
    manifest: &ReleaseManifest,
    pubkey_bytes: &[u8],
) -> Result<(), UpdateError> {
    if manifest.schema != 1 {
        return Err(UpdateError::InvalidManifest(format!(
            "unsupported manifest schema {}",
            manifest.schema
        )));
    }
    if pubkey_bytes.len() != 32 {
        return Err(UpdateError::SignatureInvalid("invalid pubkey length".into()));
    }
    // 全零占位公钥（未注密开发态）明确拒绝假装通过任何外部发布更新签名。
    if pubkey_bytes.iter().all(|&b| b == 0) {
        return Err(UpdateError::SignatureInvalid(
            "release verification public key is not configured".into(),
        ));
    }
    let sig_bytes = B64
        .decode(manifest.signature_ed25519.trim())
        .map_err(|e| UpdateError::SignatureInvalid(format!("invalid base64 signature: {e}")))?;
    let payload = canonical_signing_bytes(manifest);
    UnparsedPublicKey::new(&ED25519, pubkey_bytes)
        .verify(&payload, &sig_bytes)
        .map_err(|_| UpdateError::SignatureInvalid("Ed25519 signature mismatch".into()))
}

pub fn is_newer_version(current: &str, candidate: &str) -> Result<bool, UpdateError> {
    let cur = Version::parse(current.trim().trim_start_matches('v'))
        .map_err(|e| UpdateError::InvalidManifest(format!("invalid current version: {e}")))?;
    let cand = Version::parse(candidate.trim().trim_start_matches('v'))
        .map_err(|e| UpdateError::InvalidManifest(format!("invalid candidate version: {e}")))?;
    Ok(cand.cmp_precedence(&cur).is_gt())
}

pub fn detect_package_mode(
    target_os: &str,
    exe_path: Option<&Path>,
    appimage_env: Option<&str>,
) -> DesktopPackageMode {
    match target_os {
        "macos" => DesktopPackageMode::MacAppBundle,
        "windows" => {
            let exe_dir = exe_path.and_then(|p| p.parent());
            let portable_marker = exe_dir.is_some_and(|d| d.join("portable.txt").is_file());
            let uninstaller_present = exe_dir.is_some_and(|d| {
                d.join("unins000.exe").is_file() || d.join("uninstall.exe").is_file()
            });
            let under_programs = exe_path.is_some_and(|p| {
                let norm = p.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
                norm.contains("\\program files\\")
                    || norm.contains("\\program files (x86)\\")
                    || norm.contains("\\appdata\\local\\programs\\")
            });
            if !portable_marker && (uninstaller_present || under_programs) {
                DesktopPackageMode::WindowsInstaller
            } else {
                DesktopPackageMode::WindowsPortable
            }
        }
        _ => {
            if appimage_env.is_some_and(|v| !v.trim().is_empty()) {
                DesktopPackageMode::LinuxAppImage
            } else {
                DesktopPackageMode::LinuxTarball
            }
        }
    }
}

impl DesktopPackageMode {
    fn artifact_spec(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::MacAppBundle => ("macos", "app-zip", "app-zip"),
            Self::WindowsInstaller => ("windows", "installer", "nsis-installer"),
            Self::WindowsPortable => ("windows", "portable", "portable-zip"),
            Self::LinuxAppImage => ("linux", "appimage", "appimage"),
            Self::LinuxTarball => ("linux", "tar", "tar-gz"),
        }
    }
}

pub fn select_artifact_for_target(
    manifest: &ReleaseManifest,
    target_os: &str,
    target_arch: &str,
    mode: DesktopPackageMode,
) -> Option<(String, ReleaseArtifact)> {
    let (os, suffix, kind) = mode.artifact_spec();
    if os != target_os {
        return None;
    }
    let legacy = format!("{os}-{target_arch}");
    let key = format!("{legacy}-{suffix}");
    let selected = if manifest.artifacts.contains_key(&key) {
        key
    } else {
        legacy
    };
    let artifact = manifest.artifacts.get(&selected)?;
    (artifact.kind == kind).then(|| (selected, artifact.clone()))
}

fn http_client() -> Result<reqwest::blocking::Client, UpdateError> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(12))
        .user_agent(format!("RetroBox/{CURRENT_APP_VERSION}"))
        .build()
        .map_err(|e| UpdateError::Network(e.to_string()))
}

fn validate_channel(channel: UpdateChannel, actual: &str, version: &str) -> Result<(), UpdateError> {
    let parsed = Version::parse(version)
        .map_err(|e| UpdateError::InvalidManifest(e.to_string()))?;
    if actual != channel.as_str() || parsed.pre.is_empty() != (channel == UpdateChannel::Stable) {
        return Err(UpdateError::InvalidManifest(format!(
            "expected {} release, got {actual} {version}", channel.as_str()
        )));
    }
    Ok(())
}

/// A beta subscription also receives stable promotions. Never bypass a custom mirror.
pub fn check_for_updates(
    channel: UpdateChannel,
    mirror: &str,
    allow_http: bool,
) -> Result<UpdateCheckOutcome, UpdateError> {
    let key = default_pubkey_bytes()?;
    let exe = std::env::current_exe().ok();
    let appimage = std::env::var("APPIMAGE").ok();
    let mode = detect_package_mode(std::env::consts::OS, exe.as_deref(), appimage.as_deref());
    let check = |selected| {
        let url = manifest_url_for(selected, mirror, allow_http)?;
        check_for_update_at(
            &url, selected, CURRENT_APP_VERSION, &key, std::env::consts::OS,
            std::env::consts::ARCH, mode, allow_http,
        )
    };
    let primary = check(channel);
    if channel == UpdateChannel::Stable || !mirror.trim().is_empty()
        || std::env::var("RETROBOX_UPDATE_MANIFEST_URL").is_ok_and(|v| !v.trim().is_empty())
    {
        return primary;
    }
    prefer_newer_release(primary, check(UpdateChannel::Stable))
}

fn prefer_newer_release(
    primary: Result<UpdateCheckOutcome, UpdateError>,
    stable: Result<UpdateCheckOutcome, UpdateError>,
) -> Result<UpdateCheckOutcome, UpdateError> {
    match (&primary, stable) {
        (Ok(UpdateCheckOutcome::Available(beta)), Ok(UpdateCheckOutcome::Available(stable)))
            if is_newer_version(&beta.manifest.version, &stable.manifest.version)? =>
                Ok(UpdateCheckOutcome::Available(stable)),
        (Ok(UpdateCheckOutcome::UpToDate { .. }) | Err(UpdateError::Network(_)),
            Ok(stable @ UpdateCheckOutcome::Available(_))) => Ok(stable),
        _ => primary,
    }
}

pub fn check_for_update_at(
    manifest_url: &str,
    channel: UpdateChannel,
    current_version: &str,
    pubkey_bytes: &[u8],
    target_os: &str,
    target_arch: &str,
    mode: DesktopPackageMode,
    allow_insecure_localhost: bool,
) -> Result<UpdateCheckOutcome, UpdateError> {
    validate_transport_url(manifest_url, allow_insecure_localhost)?;
    let client = http_client()?;
    let resp = client
        .get(manifest_url)
        .send()
        .map_err(|e| UpdateError::Network(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(UpdateError::Network(format!(
            "HTTP {} fetching release manifest",
            resp.status()
        )));
    }
    let manifest: ReleaseManifest = resp
        .json()
        .map_err(|e| UpdateError::InvalidManifest(e.to_string()))?;

    verify_manifest_signature(&manifest, pubkey_bytes)?;
    validate_channel(channel, &manifest.channel, &manifest.version)?;
    if !manifest.min_updater_version.trim().is_empty()
        && is_newer_version(current_version, &manifest.min_updater_version)?
    {
        return Err(UpdateError::InvalidManifest(format!(
            "requires minimum updater version {}",
            manifest.min_updater_version
        )));
    }
    if !is_newer_version(current_version, &manifest.version)? {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current_version.to_owned(),
            latest: manifest.version,
        });
    }
    let (artifact_key, artifact) = select_artifact_for_target(&manifest, target_os, target_arch, mode)
        .ok_or_else(|| UpdateError::UnsupportedPlatform(format!("{target_os}-{target_arch}")))?;
    validate_transport_url(&artifact.url, allow_insecure_localhost)?;
    if artifact.sha256.len() != 64 || !artifact.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(UpdateError::InvalidManifest("invalid artifact sha256".into()));
    }
    Ok(UpdateCheckOutcome::Available(UpdateAvailable {
        manifest,
        artifact_key,
        artifact,
        package_mode: mode,
    }))
}

pub fn sha256_file_hex(path: &Path) -> Result<(String, u64), UpdateError> {
    let mut file = File::open(path).map_err(|e| UpdateError::Io(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((format!("{:x}", hasher.finalize()), total))
}

/// 分块可恢复下载，并在落盘完成后校验大小与 SHA-256。
pub fn download_and_verify_artifact(
    data_dir: &Path,
    version: &str,
    artifact: &ReleaseArtifact,
    cancel: &AtomicBool,
    allow_insecure_localhost: bool,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, UpdateError> {
    validate_transport_url(&artifact.url, allow_insecure_localhost)?;
    let updates_dir = data_dir.join("updates").join(sanitize_version_dir(version));
    fs::create_dir_all(&updates_dir).map_err(|e| UpdateError::Io(e.to_string()))?;
    let final_path = updates_dir.join(format!("package.{}", artifact_extension(&artifact.kind)));
    if final_path.is_file() {
        if let Ok((hex, sz)) = sha256_file_hex(&final_path) {
            if hex.eq_ignore_ascii_case(&artifact.sha256)
                && (artifact.size_bytes == 0 || sz == artifact.size_bytes)
            {
                on_progress(sz, sz);
                return Ok(final_path);
            }
        }
        let _ = fs::remove_file(&final_path);
    }

    let part_path = updates_dir.join("download.part");
    let expected_marker = updates_dir.join("download.expected");
    let expected_sig = format!("{}:{}", artifact.sha256.to_ascii_lowercase(), artifact.size_bytes);
    if fs::read_to_string(&expected_marker).ok().as_deref() != Some(expected_sig.as_str()) {
        let _ = fs::remove_file(&part_path);
        fs::write(&expected_marker, expected_sig.as_bytes())
            .map_err(|e| UpdateError::Io(e.to_string()))?;
    }

    let existing_len = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    let client = http_client()?;
    let mut req = client.get(&artifact.url);
    let mut resume_from = 0u64;
    if existing_len > 0 && (artifact.size_bytes == 0 || existing_len < artifact.size_bytes) {
        req = req.header(reqwest::header::RANGE, format!("bytes={existing_len}-"));
        resume_from = existing_len;
    }

    let mut resp = req.send().map_err(|e| UpdateError::Network(e.to_string()))?;
    let status = resp.status();
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && existing_len > 0 {
        drop(resp);
        let (hex, sz) = sha256_file_hex(&part_path)?;
        if hex.eq_ignore_ascii_case(&artifact.sha256)
            && (artifact.size_bytes == 0 || sz == artifact.size_bytes)
        {
            fs::rename(&part_path, &final_path).map_err(|e| UpdateError::Io(e.to_string()))?;
            let _ = fs::remove_file(&expected_marker);
            return Ok(final_path);
        }
        let _ = fs::remove_file(&part_path);
        return Err(UpdateError::ChecksumMismatch {
            expected: artifact.sha256.to_ascii_lowercase(),
            actual: hex,
        });
    }
    if !status.is_success() {
        return Err(UpdateError::Network(format!(
            "HTTP {status} downloading update"
        )));
    }

    let append = status == reqwest::StatusCode::PARTIAL_CONTENT && resume_from > 0;
    let total_expected = if artifact.size_bytes > 0 {
        artifact.size_bytes
    } else if append {
        resume_from.saturating_add(resp.content_length().unwrap_or(0))
    } else {
        resp.content_length().unwrap_or(0)
    };

    let mut file = if append {
        let mut f = OpenOptions::new()
            .write(true)
            .open(&part_path)
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        f.seek(SeekFrom::End(0))
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        f
    } else {
        resume_from = 0;
        File::create(&part_path).map_err(|e| UpdateError::Io(e.to_string()))?
    };

    let mut downloaded = resume_from;
    let mut buf = [0u8; 64 * 1024];
    let mut last_emit = Instant::now();
    on_progress(downloaded, total_expected);
    loop {
        if cancel.load(Ordering::Acquire) {
            let _ = file.flush();
            return Err(UpdateError::Cancelled);
        }
        let n = resp
            .read(&mut buf)
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        downloaded = downloaded.saturating_add(n as u64);
        if last_emit.elapsed() >= Duration::from_millis(80) || downloaded >= total_expected {
            on_progress(downloaded, total_expected);
            last_emit = Instant::now();
        }
    }
    file.flush().map_err(|e| UpdateError::Io(e.to_string()))?;
    drop(file);

    let (actual_hex, actual_size) = sha256_file_hex(&part_path)?;
    if artifact.size_bytes > 0 && actual_size != artifact.size_bytes {
        let _ = fs::remove_file(&part_path);
        return Err(UpdateError::InvalidManifest(format!(
            "size mismatch: expected {}, got {actual_size}",
            artifact.size_bytes
        )));
    }
    if !actual_hex.eq_ignore_ascii_case(&artifact.sha256) {
        let _ = fs::remove_file(&part_path);
        return Err(UpdateError::ChecksumMismatch {
            expected: artifact.sha256.to_ascii_lowercase(),
            actual: actual_hex,
        });
    }
    on_progress(actual_size, actual_size);
    fs::rename(&part_path, &final_path).map_err(|e| UpdateError::Io(e.to_string()))?;
    let _ = fs::remove_file(&expected_marker);
    Ok(final_path)
}

fn sanitize_version_dir(version: &str) -> String {
    version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn artifact_extension(kind: &str) -> &'static str {
    match kind {
        "app-tar-gz" | "tar-gz" => "tar.gz",
        "nsis-installer" => "exe",
        "appimage" => "AppImage",
        _ => "zip",
    }
}

#[cfg(unix)]
fn validate_bundle_link(path: &Path, target: &Path) -> Result<(), UpdateError> {
    use std::path::Component;
    let invalid = || UpdateError::InvalidManifest("unsafe app bundle link".into());
    let rel = path.strip_prefix("RetroBox.app").map_err(|_| invalid())?;
    let parent = rel.parent().ok_or_else(invalid)?;
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) || target.as_os_str().is_empty() {
        return Err(invalid());
    }
    // Only leading parent steps are safe. A later '..' could follow another link.
    let mut depth = parent.components().count();
    let mut descended = false;
    for part in target.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(_) => descended = true,
            Component::ParentDir if !descended && depth > 0 => depth -= 1,
            _ => return Err(invalid()),
        }
    }
    Ok(())
}

pub fn unpack_verified_archive(archive_path: &Path, kind: &str, dest_dir: &Path) -> Result<(), UpdateError> {
    if dest_dir.exists() {
        fs::remove_dir_all(dest_dir).map_err(|e| UpdateError::Io(e.to_string()))?;
    }
    fs::create_dir_all(dest_dir).map_err(|e| UpdateError::Io(e.to_string()))?;

    match kind {
        "app-tar-gz" | "tar-gz" => {
            let file = File::open(archive_path).map_err(|e| UpdateError::Io(e.to_string()))?;
            let mut check = tar::Archive::new(flate2::read::GzDecoder::new(file));
            let mut bytes = 0u64;
            for item in check.entries().map_err(install_io)? {
                bytes = bytes.saturating_add(item.map_err(install_io)?.size());
            }
            space::require(dest_dir, bytes).map_err(install_io)?;
            let file = File::open(archive_path).map_err(install_io)?;
            let gz = flate2::read::GzDecoder::new(file);
            let mut tar = tar::Archive::new(gz);
            tar.unpack(dest_dir)
                .map_err(|e| UpdateError::Io(format!("tar unpack failed: {e}")))?;
        }
        "app-zip" | "portable-zip" | "zip" => {
            let file = File::open(archive_path).map_err(|e| UpdateError::Io(e.to_string()))?;
            let mut zip =
                zip::ZipArchive::new(file).map_err(|e| UpdateError::Io(format!("zip open failed: {e}")))?;
            let mut bytes = 0u64;
            for idx in 0..zip.len() {
                let entry = zip.by_index_raw(idx).map_err(|e| UpdateError::Io(e.to_string()))?;
                bytes = bytes.saturating_add(entry.size());
            }
            space::require(dest_dir, bytes).map_err(install_io)?;
            #[cfg(unix)]
            let mut links = Vec::new();
            for idx in 0..zip.len() {
                let mut entry = zip
                    .by_index(idx)
                    .map_err(|e| UpdateError::Io(e.to_string()))?;
                let Some(rel) = entry.enclosed_name().map(PathBuf::from) else {
                    return Err(UpdateError::InvalidManifest("unsafe path inside archive".into()));
                };
                if entry.is_symlink() {
                    #[cfg(not(unix))]
                    return Err(UpdateError::InvalidManifest("unexpected ZIP link".into()));
                    #[cfg(unix)]
                    {
                        if kind != "app-zip" || entry.size() > 4096 {
                            return Err(UpdateError::InvalidManifest("unexpected ZIP link".into()));
                        }
                        let mut target = String::new();
                        entry.take(4097).read_to_string(&mut target).map_err(install_io)?;
                        let target = PathBuf::from(target);
                        validate_bundle_link(&rel, &target)?;
                        let path = dest_dir.join(rel);
                        fs::create_dir_all(path.parent().unwrap()).map_err(install_io)?;
                        links.push((path, target));
                        continue;
                    }
                }
                let out_path = dest_dir.join(rel);
                if entry.is_dir() {
                    fs::create_dir_all(&out_path).map_err(|e| UpdateError::Io(e.to_string()))?;
                } else {
                    if let Some(parent) = out_path.parent() {
                        fs::create_dir_all(parent).map_err(|e| UpdateError::Io(e.to_string()))?;
                    }
                    let mut out =
                        File::create(&out_path).map_err(|e| UpdateError::Io(e.to_string()))?;
                    io::copy(&mut entry, &mut out).map_err(|e| UpdateError::Io(e.to_string()))?;
                    #[cfg(unix)]
                    if let Some(mode) = entry.unix_mode() {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(mode));
                    }
                }
            }
            // Create links last so no archive entry can write through them.
            #[cfg(unix)]
            if !links.is_empty() {
                let bundle = dest_dir.join("RetroBox.app").canonicalize().map_err(install_io)?;
                for (path, target) in &links {
                    std::os::unix::fs::symlink(target, path).map_err(install_io)?;
                }
                for (path, _) in links {
                    if !path.canonicalize().map_err(install_io)?.starts_with(&bundle) {
                        return Err(UpdateError::InvalidManifest("link escapes app bundle".into()));
                    }
                }
            }
        }
        other => {
            return Err(UpdateError::UnsupportedPlatform(format!(
                "archive kind {other} does not unpack"
            )));
        }
    }
    Ok(())
}

fn install_io(err: io::Error) -> UpdateError {
    UpdateError::Io(err.to_string())
}

/// Copy user files into the unpublished tree. Never move a save out of the rollback copy.
fn copy_preserved(src: &Path, dest: &Path) -> Result<(), UpdateError> {
    let meta = fs::symlink_metadata(src).map_err(install_io)?;
    if meta.is_dir() {
        fs::create_dir(dest).map_err(install_io)?;
        for child in fs::read_dir(src).map_err(install_io)? {
            let child = child.map_err(install_io)?;
            copy_preserved(&child.path(), &dest.join(child.file_name()))?;
        }
        fs::set_permissions(dest, meta.permissions()).map_err(install_io)?;
    } else if meta.is_file() {
        let mut input = File::open(src).map_err(install_io)?;
        let mut output = File::create_new(dest).map_err(install_io)?;
        io::copy(&mut input, &mut output).map_err(install_io)?;
        output
            .set_permissions(meta.permissions())
            .map_err(install_io)?;
        output
            .set_modified(meta.modified().map_err(install_io)?)
            .map_err(install_io)?;
        output.sync_all().map_err(install_io)?;
        if sha256_file_hex(src)? != sha256_file_hex(dest)? {
            return Err(UpdateError::Io(format!(
                "data changed while copying {}",
                src.display()
            )));
        }
    } else {
        return Err(UpdateError::UnsupportedPlatform(format!(
            "linked or special portable data requires manual migration: {}",
            src.display()
        )));
    }
    Ok(())
}

pub fn apply_tree_with_rollback(
    staged_dir: &Path,
    target_dir: &Path,
    backup_dir: &Path,
    preserve_names: &[&str],
    inject_fail_before_commit: bool,
) -> Result<(), UpdateError> {
    if !staged_dir.is_dir() || !target_dir.is_dir() || backup_dir.symlink_metadata().is_ok() {
        return Err(UpdateError::Io(
            "missing update tree or rollback path already occupied".into(),
        ));
    }
    let mut bytes = 0u64;
    for name in preserve_names {
        let path = target_dir.join(name);
        match space::size(&path) {
            Ok(n) => bytes = bytes.saturating_add(n),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(install_io(e)),
        }
    }
    space::require(staged_dir, bytes).map_err(install_io)?;
    for name in preserve_names {
        let src = target_dir.join(name);
        let dest = staged_dir.join(name);
        if dest.symlink_metadata().is_ok() {
            return Err(UpdateError::InvalidManifest(format!(
                "payload contains user path {name}"
            )));
        }
        match src.symlink_metadata() {
            Ok(_) => copy_preserved(&src, &dest)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(install_io(e)),
        }
    }
    swap_with_backup(
        staged_dir,
        target_dir,
        backup_dir,
        inject_fail_before_commit,
    )
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn swap_with_backup(
    stage: &Path,
    current: &Path,
    previous: &Path,
    inject_fail_before_commit: bool,
) -> Result<(), UpdateError> {
    if inject_fail_before_commit {
        return Err(UpdateError::Io("injected swap failure before commit".into()));
    }
    exchange::install(stage, current, previous).map_err(install_io)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn swap_with_backup(
    staged_dir: &Path,
    target_dir: &Path,
    backup_dir: &Path,
    inject_fail_before_commit: bool,
) -> Result<(), UpdateError> {
    fs::rename(target_dir, backup_dir).map_err(install_io)?;
    let commit = if inject_fail_before_commit {
        Err(io::Error::other("injected swap failure before commit"))
    } else {
        fs::rename(staged_dir, target_dir)
    };
    if let Err(error) = commit {
        fs::rename(backup_dir, target_dir).map_err(|restore| {
            UpdateError::Io(format!(
                "{error}; rollback failed ({restore}); original preserved at {}",
                backup_dir.display()
            ))
        })?;
        return Err(install_io(error));
    }
    Ok(())
}

/// 单文件原子替换（Linux `AppImage`），失败时自动回滚 `.rollback -> target`。
pub fn apply_single_file_with_rollback(
    staged_file: &Path,
    target_file: &Path,
    backup_file: &Path,
    inject_fail_before_commit: bool,
) -> Result<(), UpdateError> {
    if !target_file.symlink_metadata().is_ok_and(|m| m.is_file())
        || !staged_file
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
        || backup_file.symlink_metadata().is_ok()
    {
        return Err(UpdateError::Io(
            "invalid AppImage or occupied rollback path".into(),
        ));
    }
    let parent = target_file
        .parent()
        .ok_or_else(|| UpdateError::Io("missing install parent".into()))?;
    let stage = tempfile::Builder::new()
        .prefix(".retrobox-stage-")
        .tempdir_in(parent)
        .map_err(install_io)?;
    space::require(parent, fs::metadata(staged_file).map_err(install_io)?.len()).map_err(install_io)?;
    let staged = stage.path().join("new.AppImage");
    copy_preserved(staged_file, &staged)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).map_err(install_io)?;
    }
    swap_with_backup(&staged, target_file, backup_file, inject_fail_before_commit)
}

fn find_app_bundle_in(root: &Path) -> Option<PathBuf> {
    let direct = root.join("RetroBox.app");
    if direct.join("Contents/MacOS/retrobox").is_file() {
        return Some(direct);
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("app")
            && path.join("Contents/MacOS/retrobox").is_file()
        {
            return Some(path);
        }
    }
    None
}

fn has_windows_exe(dir: &Path) -> bool {
    dir.join("RetroBox.exe").is_file() || dir.join("retrobox.exe").is_file()
}

pub(crate) fn find_portable_root_in(root: &Path) -> Option<PathBuf> {
    if has_windows_exe(root) {
        return Some(root.to_path_buf());
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && has_windows_exe(&path) {
            return Some(path);
        }
    }
    None
}

const LINUX_USER_PATHS: &[&str] = &[
    "data",
    "portable.txt",
    "usr/bin/data",
    "usr/bin/portable.txt",
];

fn check_linux_appdir(root: &Path) -> Result<(), UpdateError> {
    let unsupported = || {
        UpdateError::UnsupportedPlatform(
            "only an intact, dedicated RetroBox.AppDir can update in place".into(),
        )
    };
    if root.file_name() != Some(std::ffi::OsStr::new("RetroBox.AppDir")) {
        return Err(unsupported());
    }
    for dir in ["", "usr", "usr/bin"] {
        let path = if dir.is_empty() {
            root.to_owned()
        } else {
            root.join(dir)
        };
        if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(unsupported());
        }
    }
    for name in ["AppRun", "usr/bin/retrobox", "retrobox.desktop"] {
        if !root
            .join(name)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
        {
            return Err(unsupported());
        }
    }
    let desktop = fs::read_to_string(root.join("retrobox.desktop")).map_err(install_io)?;
    if !desktop.lines().any(|l| l == "Name=RetroBox")
        || !desktop.lines().any(|l| l == "Exec=retrobox %F")
    {
        return Err(unsupported());
    }
    Ok(())
}

fn linux_install_root(exe: Option<&Path>, data: &Path) -> Result<PathBuf, UpdateError> {
    let unsupported = || {
        UpdateError::UnsupportedPlatform(
            "unknown Linux installation or embedded custom data directory; migrate manually".into(),
        )
    };
    let exe = exe.ok_or_else(unsupported)?;
    let root = exe.ancestors().nth(3).ok_or_else(unsupported)?;
    if !root.is_absolute() || exe != root.join("usr/bin/retrobox") {
        return Err(unsupported());
    }
    check_linux_appdir(root)?;
    let canonical = root.canonicalize().map_err(install_io)?;
    let data = data.canonicalize().map_err(install_io)?;
    if let Ok(relative) = data.strip_prefix(&canonical) {
        if !relative.starts_with("data") && !relative.starts_with("usr/bin/data") {
            return Err(unsupported());
        }
    }
    Ok(root.to_owned())
}

/// Reserve a unique rollback directory on the installation volume. It must not
/// be cleaned by TempDir::drop if this process exits midway through the swap.
fn install_tree(
    staged: &Path,
    current: &Path,
    preserve: &[&str],
) -> Result<(PathBuf, PathBuf), UpdateError> {
    reserve_and_install(current, |backup| {
        apply_tree_with_rollback(staged, current, backup, preserve, false)
    })
}

fn reserve_and_install(
    current: &Path,
    install: impl FnOnce(&Path) -> Result<(), UpdateError>,
) -> Result<(PathBuf, PathBuf), UpdateError> {
    let parent = current
        .parent()
        .ok_or_else(|| UpdateError::Io("missing install parent".into()))?;
    let recovery = tempfile::Builder::new()
        .prefix(".retrobox-rollback-")
        .tempdir_in(parent)
        .map_err(install_io)?
        .keep();
    let backup = recovery.join("previous");
    if let Err(e) = install(&backup) {
        // Only remove an empty reservation. A failed restore must keep its contents.
        let _ = fs::remove_dir(recovery);
        return Err(e);
    }
    Ok((current.to_owned(), backup))
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn windows_wait_script(pid: u32, portable: bool) -> String {
    let action = if portable {
        r#""%RB_SRC%\install-helper.exe" portable "%RB_DST%" "%RB_VERSION%"
if errorlevel 1 exit /b 1
exit /b 0"#
    } else {
        r#"start "" "%RB_SRC%""#
    };
    format!(
        r#"@echo off
setlocal EnableExtensions DisableDelayedExpansion
set /a _tries=0
:wait_pid
tasklist /NH /FI "PID eq {pid}" >process.txt 2>nul || exit /b 1
findstr /R /C:" {pid} " process.txt >nul
if errorlevel 2 exit /b 1
if not errorlevel 1 (
  set /a _tries+=1
  if %_tries% lss 60 (
    ping 127.0.0.1 -n 2 >nul
    goto wait_pid
  )
  exit /b 1
)
{action}
"#).replace('\n', "\r\n")
}

fn check_windows_portable(dir: &Path) -> Result<(), UpdateError> {
    if !has_windows_exe(dir)
        || !dir
            .join("portable.txt")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
        || dir.join("uninstall.exe").exists()
        || dir.join("unins000.exe").exists()
    {
        return Err(UpdateError::UnsupportedPlatform(
            "unrecognized Windows portable layout, install manually".into(),
        ));
    }
    Ok(())
}

/// 生成供应用退出前执行、失败自动回滚并重启新版本的本地计划。
pub fn apply_staged_package(
    data_dir: &Path,
    available: &UpdateAvailable,
    package_path: &Path,
    current_exe: Option<&Path>,
) -> Result<ApplyReport, UpdateError> {
    if available.artifact.kind != available.package_mode.artifact_spec().2 {
        return Err(UpdateError::InvalidManifest(
            "artifact kind does not match installation mode".into(),
        ));
    }
    // The download may have been replaced since verification, including after a restart.
    let (digest, size) = sha256_file_hex(package_path)?;
    if !digest.eq_ignore_ascii_case(&available.artifact.sha256)
        || size != available.artifact.size_bytes
        || !package_path.symlink_metadata().is_ok_and(|m| m.is_file())
    {
        return Err(UpdateError::InvalidManifest("staged package changed, download again".into()));
    }
    let stage_root = data_dir
        .join("updates")
        .join(sanitize_version_dir(&available.manifest.version));

    match available.package_mode {
        DesktopPackageMode::MacAppBundle => {
            let current_app = current_exe
                .and_then(|exe| exe.parent())
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
                .ok_or_else(|| {
                    UpdateError::UnsupportedPlatform(
                        "current executable is not running inside a .app bundle".into(),
                    )
                })?;
            let parent = current_app
                .parent()
                .ok_or_else(|| UpdateError::Io("missing app parent".into()))?;
            let stage = tempfile::Builder::new()
                .prefix(".retrobox-stage-")
                .tempdir_in(parent)
                .map_err(install_io)?;
            let extracted = stage.path().join("extracted");
            unpack_verified_archive(package_path, &available.artifact.kind, &extracted)?;
            let staged_app = find_app_bundle_in(&extracted).ok_or_else(|| {
                UpdateError::InvalidManifest("missing RetroBox.app inside update archive".into())
            })?;
            let previous = install_tree(&staged_app, current_app, &[])?;
            Ok(ApplyReport {
                version: available.manifest.version.clone(),
                relaunch_target: Some(current_app.join("Contents/MacOS/retrobox")),
                previous_install: Some(previous),
                requires_external_helper: false,
            })
        }
        DesktopPackageMode::LinuxAppImage => {
            let target = std::env::var_os("APPIMAGE")
                .map(PathBuf::from)
                .ok_or_else(|| UpdateError::UnsupportedPlatform("APPIMAGE env not set".into()))?;
            let previous = reserve_and_install(&target, |backup| {
                apply_single_file_with_rollback(package_path, &target, backup, false)
            })?;
            Ok(ApplyReport {
                version: available.manifest.version.clone(),
                relaunch_target: Some(target),
                previous_install: Some(previous),
                requires_external_helper: false,
            })
        }
        DesktopPackageMode::LinuxTarball => {
            let root = linux_install_root(current_exe, data_dir)?;
            let stage = tempfile::Builder::new()
                .prefix(".retrobox-stage-")
                .tempdir_in(root.parent().unwrap())
                .map_err(install_io)?;
            let extracted = stage.path().join("extracted");
            unpack_verified_archive(package_path, &available.artifact.kind, &extracted)?;
            let payload = extracted.join("RetroBox.AppDir");
            check_linux_appdir(&payload)?;
            let previous = install_tree(&payload, &root, LINUX_USER_PATHS)?;
            Ok(ApplyReport {
                version: available.manifest.version.clone(),
                relaunch_target: Some(root.join("AppRun")),
                previous_install: Some(previous),
                requires_external_helper: false,
            })
        }
        DesktopPackageMode::WindowsInstaller => {
            let dir = current_exe.and_then(Path::parent).ok_or_else(|| {
                UpdateError::UnsupportedPlatform("missing installation".into())
            })?;
            if !has_windows_exe(dir) || !dir.join("uninstall.exe").is_file()
                || dir.join("portable.txt").exists() || dir.join("unins000.exe").exists()
            {
                return Err(UpdateError::UnsupportedPlatform("unknown installer layout".into()));
            }
            Ok(ApplyReport {
                version: available.manifest.version.clone(),
                relaunch_target: Some(package_path.to_path_buf()),
                previous_install: None,
                requires_external_helper: true,
            })
        }
        DesktopPackageMode::WindowsPortable => {
            let install = current_exe.and_then(Path::parent).ok_or_else(|| {
                UpdateError::UnsupportedPlatform("missing portable installation".into())
            })?;
            check_windows_portable(install)?;
            fs::create_dir_all(&stage_root).map_err(install_io)?;
            let stage = tempfile::Builder::new().prefix("portable-")
                .tempdir_in(&stage_root).map_err(install_io)?;
            let extracted = stage.path().join("extracted");
            unpack_verified_archive(package_path, &available.artifact.kind, &extracted)?;
            let portable_root = find_portable_root_in(&extracted).ok_or_else(|| {
                UpdateError::InvalidManifest(
                    "missing RetroBox.exe inside Windows portable archive".into(),
                )
            })?;
            check_windows_portable(&portable_root)?;
            if !portable_root.join("install-helper.exe").is_file() {
                return Err(UpdateError::InvalidManifest("missing portable installer".into()));
            }
            let _ = stage.keep();
            Ok(ApplyReport {
                version: available.manifest.version.clone(),
                relaunch_target: Some(portable_root),
                previous_install: None,
                requires_external_helper: true,
            })
        }
    }
}

/// 启动 Windows 便携更新 / 安装包外部助手后立即让主进程退出，防止运行中 EXE/DLL 锁冲突。
pub fn spawn_relaunch_or_helper(
    report: &ApplyReport,
    current_exe: Option<&Path>,
) -> Result<(), UpdateError> {
    let result = (|| {
        if let Some((_, previous)) = &report.previous_install {
            let path = previous.with_file_name("phase");
            fs::write(&path, "checking-ui").map_err(install_io)?;
            let target = report.relaunch_target.as_deref()
                .ok_or_else(|| UpdateError::Io("missing launch target".into()))?;
            probe::verify(target, &report.version).map_err(install_io)?;
            fs::write(path, "ui-verified").map_err(install_io)?;
        }
        launch_installed(report, current_exe)
    })();
    if let (Err(error), Some((current, previous))) = (&result, &report.previous_install) {
        let _ = fs::write(previous.with_file_name("phase"), "restoring");
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let restore = restore_update(current, previous.parent().unwrap());
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let restore = fs::rename(current, previous.with_file_name("failed-launch"))
            .and_then(|_| fs::rename(previous, current));
        restore
            .map_err(|restore| {
                UpdateError::Io(format!(
                    "{error}; rollback failed ({restore}); original preserved at {}",
                    previous.display()
                ))
            })?;
        let _ = fs::write(previous.with_file_name("phase"), "restored");
    }
    result
}

fn launch_installed(report: &ApplyReport, current_exe: Option<&Path>) -> Result<(), UpdateError> {
    let Some(target) = report.relaunch_target.as_ref() else {
        return Ok(());
    };
    #[cfg(target_os = "windows")]
    if report.requires_external_helper {
        use std::os::windows::process::CommandExt;
        let install = current_exe.and_then(Path::parent)
            .ok_or_else(|| UpdateError::Io("missing current exe parent".into()))?;
        let portable = target.is_dir();
        if portable {
            check_windows_portable(install)?;
            check_windows_portable(target)?;
        }
        let work = tempfile::Builder::new().prefix("retrobox-install-")
            .tempdir().map_err(install_io)?;
        fs::write(work.path().join("apply.cmd"),
            windows_wait_script(std::process::id(), portable)).map_err(install_io)?;
        std::process::Command::new("cmd")
            .args(["/D", "/C", "apply.cmd"])
            .current_dir(work.path())
            .env("RB_SRC", target)
            .env("RB_DST", install)
            .env("RB_VERSION", &report.version)
            .creation_flags(0x0800_0000)
            .spawn().map_err(install_io)?;
        let _ = work.keep();
        return Ok(());
    }
    let _ = current_exe;
    #[cfg(target_os = "macos")]
    if let Some(app_dir) = target
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
    {
        let status = std::process::Command::new("/usr/bin/open")
            .arg("-n")
            .arg(app_dir)
            .status()
            .map_err(install_io)?;
        if !status.success() {
            return Err(UpdateError::Io(format!("open failed ({status})")));
        }
        return Ok(());
    }
    std::process::Command::new(target)
        .spawn()
        .map_err(|e| UpdateError::Io(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;

    fn sign_manifest(manifest: &mut ReleaseManifest, key_pair: &Ed25519KeyPair) {
        let payload = canonical_signing_bytes(manifest);
        let sig = key_pair.sign(&payload);
        manifest.signature_ed25519 = B64.encode(sig.as_ref());
    }

    #[cfg(unix)]
    #[test]
    fn zip_rejects_links_outside_the_bundle_and_portable_links() {
        for (kind, target) in [
            ("app-zip", "../../../outside"),
            ("app-zip", "/tmp/outside"),
            ("app-zip", "other/../outside"),
            ("portable-zip", "local"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let zip = dir.path().join("update.zip");
            let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
            writer.add_symlink(
                "RetroBox.app/Contents/Resources/lib",
                target,
                zip::write::SimpleFileOptions::default(),
            ).unwrap();
            writer.finish().unwrap();
            assert!(matches!(
                unpack_verified_archive(&zip, kind, &dir.path().join("stage")),
                Err(UpdateError::InvalidManifest(_))
            ));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ditto_zip_preserves_moltenvk_link() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("RetroBox.app");
        let library = "Contents/Frameworks/libMoltenVK.dylib";
        let link = "Contents/Resources/libMoltenVK.dylib";
        let target = Path::new("../Frameworks/libMoltenVK.dylib");
        fs::create_dir_all(app.join("Contents/Frameworks")).unwrap();
        fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        fs::write(app.join(library), b"library").unwrap();
        std::os::unix::fs::symlink(target, app.join(link)).unwrap();
        let zip = dir.path().join("update.zip");
        assert!(std::process::Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(&app)
            .arg(&zip)
            .status().unwrap().success());
        let stage = dir.path().join("stage");
        unpack_verified_archive(&zip, "app-zip", &stage).unwrap();
        let restored = stage.join("RetroBox.app").join(link);
        assert_eq!(fs::read_link(&restored).unwrap(), target);
        assert_eq!(fs::read(restored).unwrap(), b"library");
    }

    fn build_mock_app_zip(version: &str) -> Vec<u8> {
        let mut cursor = io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("RetroBox.app/Contents/MacOS/retrobox", opts)
                .unwrap();
            zw.write_all(format!("#!/bin/sh\necho RetroBox {version}\n").as_bytes())
                .unwrap();
            zw.start_file("RetroBox.app/Contents/Resources/version.txt", opts)
                .unwrap();
            zw.write_all(version.as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn spawn_mock_update_server(
        manifest_json: Vec<u8>,
        artifact_bytes: Vec<u8>,
        max_requests: usize,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let manifest_json = Arc::new(manifest_json);
        let artifact_bytes = Arc::new(artifact_bytes);
        std::thread::spawn(move || {
            for stream in listener.incoming().take(max_requests).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() {
                    continue;
                }
                let mut range_start: Option<u64> = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(rest) = line.strip_prefix("Range: bytes=") {
                        if let Some((start_str, _)) = rest.trim().split_once('-') {
                            range_start = start_str.parse::<u64>().ok();
                        }
                    }
                }
                let mut writer = stream;
                if req_line.contains("/release-v1.json") {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        manifest_json.len()
                    );
                    let _ = writer.write_all(hdr.as_bytes());
                    let _ = writer.write_all(&manifest_json);
                } else if req_line.contains("/artifact.zip") {
                    if let Some(start) = range_start {
                        let start_idx = start as usize;
                        if start_idx >= artifact_bytes.len() {
                            let _ = writer.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        } else {
                            let slice = &artifact_bytes[start_idx..];
                            let hdr = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                start_idx,
                                artifact_bytes.len() - 1,
                                artifact_bytes.len(),
                                slice.len()
                            );
                            let _ = writer.write_all(hdr.as_bytes());
                            let _ = writer.write_all(slice);
                        }
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            artifact_bytes.len()
                        );
                        let _ = writer.write_all(hdr.as_bytes());
                        let _ = writer.write_all(&artifact_bytes);
                    }
                }
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn signed_manifest_check_resumable_download_and_rollback_preserve_user_data() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pubkey = kp.public_key().as_ref().to_vec();

        let archive = build_mock_app_zip("0.2.5");
        let sha_hex = format!("{:x}", Sha256::digest(&archive));

        let root = std::env::temp_dir().join(format!("retrobox-upd-test-{}", rand::random::<u64>()));
        let data_dir = root.join("data");
        fs::create_dir_all(data_dir.join("saves")).unwrap();
        fs::write(data_dir.join("saves/zelda.srm"), b"USER_SRAM_DATA").unwrap();
        fs::write(data_dir.join("library-v1.tsv"), b"zelda\tnes\n").unwrap();

        let mut placeholder_manifest = ReleaseManifest {
            schema: 1,
            version: "0.2.5".into(),
            channel: "stable".into(),
            published_at: "2026-12-24T00:00:00Z".into(),
            notes_en: "Desktop adapters".into(),
            notes_zh: "桌面三端适配".into(),
            min_updater_version: "0.2.0".into(),
            artifacts: BTreeMap::new(),
            signature_ed25519: String::new(),
        };
        let tmp_json = serde_json::to_vec(&placeholder_manifest).unwrap();
        let base_url = spawn_mock_update_server(tmp_json, archive.clone(), 1);
        drop(base_url);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let server_url_hint = format!("http://{addr}");
        let _ = server_url_hint;

        placeholder_manifest.artifacts.insert(
            "macos-aarch64".into(),
            ReleaseArtifact {
                kind: "app-zip".into(),
                url: "https://example.invalid/unused".into(),
                sha256: sha_hex.clone(),
                size_bytes: archive.len() as u64,
            },
        );
        // 测试真实本地环回 HTTP 服务端 + 断点续传：动态绑定真实端口后签发 manifest。
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let real_addr = listener.local_addr().unwrap();
        drop(listener);
        let base = format!("http://{real_addr}");
        // 用 spawn_mock_update_server 在任意端口启服务，并回签真正端口。
        let pre_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = pre_listener.local_addr().unwrap().port();
        drop(pre_listener);
        let _ = (base, port);

        // 先启动正式服务端：manifest 下载 + 断点续传 + 全量校验。
        let mut signed_manifest = ReleaseManifest {
            schema: 1,
            version: "0.2.5".into(),
            channel: "stable".into(),
            published_at: "2026-12-24T00:00:00Z".into(),
            notes_en: "v0.2.5".into(),
            notes_zh: "v0.2.5 更新".into(),
            min_updater_version: "0.2.0".into(),
            artifacts: BTreeMap::from([(
                "macos-aarch64".into(),
                ReleaseArtifact {
                    kind: "app-zip".into(),
                    url: String::new(),
                    sha256: sha_hex.clone(),
                    size_bytes: archive.len() as u64,
                },
            )]),
            signature_ed25519: String::new(),
        };
        let manifest_bytes_for_bad = serde_json::to_vec(&signed_manifest).unwrap();
        let bad_srv = spawn_mock_update_server(manifest_bytes_for_bad, archive.clone(), 2);
        // 伪造/空签名必须被拦截：
        let bad_res = check_for_update_at(
            &format!("{bad_srv}/release-v1.json"),
            UpdateChannel::Stable,
            "0.2.0",
            &pubkey,
            "macos",
            "aarch64",
            DesktopPackageMode::MacAppBundle,
            true,
        );
        assert!(matches!(bad_res, Err(UpdateError::SignatureInvalid(_))));

        // 用真实下载服务端验证：先让服务端绑定，然后写入准确 URL 并以私钥签名。
        let srv_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let srv_addr = srv_listener.local_addr().unwrap();
        signed_manifest
            .artifacts
            .get_mut("macos-aarch64")
            .unwrap()
            .url = format!("http://{srv_addr}/artifact.zip");
        sign_manifest(&mut signed_manifest, &kp);
        let good_manifest_bytes = Arc::new(serde_json::to_vec(&signed_manifest).unwrap());
        let good_archive = Arc::new(archive.clone());
        std::thread::spawn(move || {
            for stream in srv_listener.incoming().take(3).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() {
                    continue;
                }
                let mut range_start: Option<u64> = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(rest) = line.strip_prefix("Range: bytes=") {
                        if let Some((s, _)) = rest.trim().split_once('-') {
                            range_start = s.parse::<u64>().ok();
                        }
                    }
                }
                let mut writer = stream;
                if req_line.contains("/release-v1.json") {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        good_manifest_bytes.len()
                    );
                    let _ = writer.write_all(hdr.as_bytes());
                    let _ = writer.write_all(&good_manifest_bytes);
                } else if req_line.contains("/artifact.zip") {
                    let slice_start = range_start.unwrap_or(0) as usize;
                    let slice = &good_archive[slice_start..];
                    let hdr = if range_start.is_some() {
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice_start,
                            good_archive.len() - 1,
                            good_archive.len(),
                            slice.len()
                        )
                    } else {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        )
                    };
                    let _ = writer.write_all(hdr.as_bytes());
                    let _ = writer.write_all(slice);
                }
            }
        });

        let found = check_for_update_at(
            &format!("http://{srv_addr}/release-v1.json"),
            UpdateChannel::Stable,
            "0.2.0",
            &pubkey,
            "macos",
            "aarch64",
            DesktopPackageMode::MacAppBundle,
            true,
        )
        .unwrap();
        let UpdateCheckOutcome::Available(avail) = found else {
            panic!("expected Available");
        };

        // 验证签名后若篡改 URL / notes，必失败（Canonical 验签拦截）：
        let mut tampered = avail.manifest.clone();
        tampered.notes_en = "evil notes".into();
        assert!(matches!(
            verify_manifest_signature(&tampered, &pubkey),
            Err(UpdateError::SignatureInvalid(_))
        ));

        // 预写入前半部分下载缓存，验证断点续传 + SHA-256 验证通过：
        let stage_dir = data_dir.join("updates").join("0.2.5");
        fs::create_dir_all(&stage_dir).unwrap();
        let half = archive.len() / 2;
        fs::write(stage_dir.join("download.part"), &archive[..half]).unwrap();
        fs::write(
            stage_dir.join("download.expected"),
            format!("{}:{}", sha_hex, archive.len()),
        )
        .unwrap();

        let cancel = AtomicBool::new(false);
        let mut progress_hits = 0usize;
        let downloaded_pkg = download_and_verify_artifact(
            &data_dir,
            "0.2.5",
            &avail.artifact,
            &cancel,
            true,
            |_got, _total| progress_hits += 1,
        )
        .unwrap();
        assert!(progress_hits >= 1);
        assert_eq!(fs::read(&downloaded_pkg).unwrap(), archive);

        // 验证解包 + 故障注入自动回滚 + 用户数据目录零丢失：
        let old_app = root.join("RetroBox.app");
        fs::create_dir_all(old_app.join("Contents/MacOS")).unwrap();
        fs::create_dir_all(old_app.join("Contents/Resources")).unwrap();
        fs::write(old_app.join("Contents/MacOS/retrobox"), b"old-0.2.0").unwrap();
        fs::write(old_app.join("Contents/Resources/version.txt"), b"0.2.0").unwrap();

        let unpacked = stage_dir.join("unpacked");
        unpack_verified_archive(&downloaded_pkg, "app-zip", &unpacked).unwrap();
        let new_app = find_app_bundle_in(&unpacked).unwrap();
        let backup_app = stage_dir.join("RetroBox.app.rollback");

        let rollback_err =
            apply_tree_with_rollback(&new_app, &old_app, &backup_app, &[], true);
        assert!(rollback_err.is_err());
        assert_eq!(
            fs::read(old_app.join("Contents/Resources/version.txt")).unwrap(),
            b"0.2.0",
            "failed apply must restore old version intact"
        );

        // 正常执行替换，再验证跨便携模式保留用户 data/ 与存档：
        apply_tree_with_rollback(&new_app, &old_app, &backup_app, &[], false).unwrap();
        assert_eq!(
            fs::read(old_app.join("Contents/Resources/version.txt")).unwrap(),
            b"0.2.5"
        );

        // 验证用户数据目录（独立于 app bundle）完全未受触动：
        assert_eq!(
            fs::read(data_dir.join("saves/zelda.srm")).unwrap(),
            b"USER_SRAM_DATA"
        );
        assert_eq!(
            fs::read(data_dir.join("library-v1.tsv")).unwrap(),
            b"zelda\tnes\n"
        );

        // 验证非 HTTPS 外部 URL 被拒绝（MITM/降级防护）：
        assert!(matches!(
            validate_transport_url("http://evil.example.com/release-v1.json", false),
            Err(UpdateError::InvalidManifest(_))
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn signed_beta_and_stable_feeds_select_the_newest_available_build() {
        let seed = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(seed.as_ref()).unwrap();
        let check = |version: &str, actual: &str, expected: UpdateChannel| {
            let mut manifest = ReleaseManifest {
                schema: 1,
                version: version.into(),
                channel: actual.into(),
                published_at: String::new(),
                notes_en: String::new(),
                notes_zh: String::new(),
                min_updater_version: String::new(),
                artifacts: BTreeMap::from([("macos-aarch64-app-zip".into(), ReleaseArtifact {
                    kind: "app-zip".into(),
                    url: "https://example.invalid/update.zip".into(),
                    sha256: "a".repeat(64),
                    size_bytes: 1,
                })]),
                signature_ed25519: String::new(),
            };
            sign_manifest(&mut manifest, &pair);
            let url = spawn_mock_update_server(serde_json::to_vec(&manifest).unwrap(), vec![], 1);
            check_for_update_at(
                &format!("{url}/release-v1.json"), expected, "0.3.1-beta.1",
                pair.public_key().as_ref(), "macos", "aarch64", DesktopPackageMode::MacAppBundle, true,
            )
        };
        use UpdateChannel::{Beta, Stable};
        assert!(matches!(check("0.3.1-beta.2", "beta", Stable), Err(UpdateError::InvalidManifest(_))));
        let stable = || check("0.3.1", "stable", Stable);
        for (beta, expected) in [
            ("0.3.1-beta.1", "0.3.1"),
            ("0.3.1-rc.1", "0.3.1"),
            ("0.3.2-beta.1", "0.3.2-beta.1"),
        ] {
            let result = prefer_newer_release(check(beta, "beta", Beta), stable()).unwrap();
            let UpdateCheckOutcome::Available(update) = result else { panic!("expected update") };
            assert_eq!(update.manifest.version, expected);
        }
    }

    #[test]
    fn beta_promotes_to_stable_without_cross_channel_or_metadata_updates() {
        use UpdateChannel::{Beta, Stable};
        assert!(validate_channel(Beta, "beta", "0.3.1-rc.1").is_ok());
        assert!(validate_channel(Stable, "stable", "0.3.1").is_ok());
        assert!(validate_channel(Stable, "beta", "0.3.1-beta.1").is_err());
        assert!(validate_channel(Stable, "stable", "0.3.1-beta.1").is_err());
        assert!(validate_channel(Beta, "beta", "0.3.1").is_err());
        assert!(is_newer_version("0.3.0", "0.3.1-beta.1").unwrap());
        assert!(is_newer_version("0.3.1-beta.2", "0.3.1-beta.10").unwrap());
        assert!(is_newer_version("0.3.1-rc.1", "0.3.1").unwrap());
        assert!(!is_newer_version("0.3.1", "0.3.1+build").unwrap());
        assert!(!is_newer_version("0.3.1", "0.3.1-beta.1").unwrap());
    }

    #[test]
    fn portable_and_linux_appimage_rollback_and_version_detection() {
        assert!(is_newer_version("0.2.0", "0.2.1").unwrap());
        assert!(is_newer_version("0.2.1-beta.1", "0.2.1").unwrap());
        assert!(!is_newer_version("0.2.5", "0.2.5").unwrap());
        assert!(!is_newer_version("0.2.5", "0.2.0").unwrap());

        let win_portable = Path::new(r"C:\Games\RetroBox\retrobox.exe");
        assert_eq!(
            detect_package_mode("windows", Some(win_portable), None),
            DesktopPackageMode::WindowsPortable
        );
        let win_prog = Path::new(r"C:\Program Files\RetroBox\retrobox.exe");
        assert_eq!(
            detect_package_mode("windows", Some(win_prog), None),
            DesktopPackageMode::WindowsInstaller
        );
        assert_eq!(
            detect_package_mode("linux", None, Some("/tmp/RetroBox.AppImage")),
            DesktopPackageMode::LinuxAppImage
        );
        assert_eq!(
            detect_package_mode("linux", None, None),
            DesktopPackageMode::LinuxTarball
        );

        let root = std::env::temp_dir().join(format!("retrobox-portable-upd-{}", rand::random::<u64>()));
        let staged = root.join("staged");
        let target = root.join("install");
        let backup = root.join("backup");
        fs::create_dir_all(&staged).unwrap();
        fs::create_dir_all(target.join("data/saves")).unwrap();
        fs::write(target.join("retrobox.exe"), b"old-exe").unwrap();
        fs::write(target.join("portable.txt"), b"").unwrap();
        fs::write(target.join("data/saves/ff7.srm"), b"KEEP_ME").unwrap();
        fs::write(staged.join("retrobox.exe"), b"new-exe").unwrap();

        // 故障注入回滚：旧程序与用户便携数据必须全部完好
        assert!(apply_tree_with_rollback(
            &staged,
            &target,
            &backup,
            &["data", "portable.txt"],
            true,
        )
        .is_err());
        assert_eq!(fs::read(target.join("retrobox.exe")).unwrap(), b"old-exe");
        assert_eq!(fs::read(target.join("data/saves/ff7.srm")).unwrap(), b"KEEP_ME");

        // A fresh extraction is used on retry. The failed staging tree is disposable.
        fs::remove_dir_all(staged.join("data")).unwrap();
        fs::remove_file(staged.join("portable.txt")).unwrap();
        // 正常提交：替换二进制，保留 portable.txt 与 data/
        apply_tree_with_rollback(&staged, &target, &backup, &["data", "portable.txt"], false)
            .unwrap();
        assert_eq!(fs::read(target.join("retrobox.exe")).unwrap(), b"new-exe");
        assert!(target.join("portable.txt").is_file());
        assert_eq!(fs::read(target.join("data/saves/ff7.srm")).unwrap(), b"KEEP_ME");

        // Linux AppImage 单文件回滚验证
        let img_staged = root.join("RetroBox-0.2.5.AppImage");
        let img_target = root.join("RetroBox.AppImage");
        let img_backup = root.join("RetroBox.AppImage.bak");
        fs::write(&img_staged, b"new-appimage").unwrap();
        fs::write(&img_target, b"old-appimage").unwrap();
        assert!(apply_single_file_with_rollback(&img_staged, &img_target, &img_backup, true).is_err());
        assert_eq!(fs::read(&img_target).unwrap(), b"old-appimage");
        apply_single_file_with_rollback(&img_staged, &img_target, &img_backup, false).unwrap();
        assert_eq!(fs::read(&img_target).unwrap(), b"new-appimage");
        assert!(
            apply_single_file_with_rollback(&img_staged, &img_target, &img_backup, false).is_err()
        );
        assert_eq!(fs::read(&img_backup).unwrap(), b"old-appimage");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mac_bundle_swap_keeps_sibling_backup_and_restores_on_launch_error() {
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let (_, _, mut available) = linux_fixture(dir.path());
        available.package_mode = DesktopPackageMode::MacAppBundle;
        available.artifact.kind = "app-zip".into();
        let package = data.path().join("update.zip");
        fs::write(&package, build_mock_app_zip("new")).unwrap();
        (available.artifact.sha256, available.artifact.size_bytes) = sha256_file_hex(&package).unwrap();
        let app = dir.path().join("RetroBox.app");
        let binary = app.join("Contents/MacOS/retrobox");
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&binary, b"original").unwrap();
        let mut report =
            apply_staged_package(data.path(), &available, &package, Some(&binary)).unwrap();
        let backup = &report.previous_install.as_ref().unwrap().1;
        assert_eq!(backup.ancestors().nth(2), Some(dir.path()));
        assert_eq!(
            fs::read(backup.join("Contents/MacOS/retrobox")).unwrap(),
            b"original"
        );
        assert_ne!(fs::read(&binary).unwrap(), b"original");
        report.relaunch_target = Some(dir.path().join("missing-launcher"));
        assert!(spawn_relaunch_or_helper(&report, None).is_err());
        assert_eq!(fs::read(&binary).unwrap(), b"original");
    }

    #[cfg(windows)]
    #[test]
    fn portable_helper_preserves_user_files_and_restores_on_launch_error() {
        for failure in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("更新 包");
            let dst = dir.path().join("便携 游戏");

            for root in [&src, &dst] {
                fs::create_dir_all(root.join("data")).unwrap();
                fs::write(root.join("portable.txt"), b"").unwrap();
            }
            fs::write(src.join("RetroBox.exe"), b"new").unwrap();
            fs::write(dst.join("RetroBox.exe"), b"previous version").unwrap();
            fs::write(src.join("data/save"), b"bad").unwrap();
            fs::write(dst.join("data/save"), b"latest").unwrap();
            fs::write(dst.join("extra.rom"), b"user").unwrap();
            // Run the packaged transaction helper with a real Windows child process.
            let helper = src.join("install-helper.exe");
            let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../prototype/scripts/windows_install.rs");
            assert!(std::process::Command::new("rustc").args(["--edition", "2021"]).arg(source)
                .arg("-o").arg(&helper).status().unwrap().success());
            let probe = dir.path().join("stub.rs");
            fs::write(&probe, format!("fn main() {{ std::process::exit({}); }}", if failure { 1 } else { 42 })).unwrap();
            assert!(std::process::Command::new("rustc").arg(&probe).arg("-o").arg(src.join("RetroBox.exe"))
                .status().unwrap().success());
            fs::remove_dir_all(src.join("data")).unwrap();
            for file in ["install-helper.pdb", "RetroBox.pdb"] {
                let _ = fs::remove_file(src.join(file));
            }
            let script = windows_wait_script(999999, true);
            fs::write(dir.path().join("apply.cmd"), script).unwrap();
            let status = std::process::Command::new("cmd")
                .args(["/D", "/C", "apply.cmd"])
                .current_dir(dir.path())
                .env("RB_SRC", &src)
                .env("RB_DST", &dst)
                .env("RB_VERSION", "0.3.1")
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(i32::from(failure)));
            let backup = fs::read_dir(dir.path()).unwrap().flatten()
                .find(|e| e.file_name().to_string_lossy().starts_with(".retrobox-rollback-"))
                .unwrap().path().join("previous");
            let new = fs::read(src.join("RetroBox.exe")).unwrap();
            let expected: &[u8] = if failure { b"previous version" } else { &new };
            assert_eq!(fs::read(dst.join("RetroBox.exe")).unwrap(), expected);
            assert_eq!(
                fs::read(backup.join("RetroBox.exe")).unwrap(),
                b"previous version"
            );
            assert_eq!(fs::read(dst.join("extra.rom")).unwrap(), b"user");
            assert_eq!(fs::read(dst.join("data/save")).unwrap(), b"latest");
        }
    }

    #[test]
    fn packaged_windows_portable_zip_and_linux_tarball_unwrap_cleanly() {
        let root = std::env::temp_dir().join(format!("retrobox-pkg-unwrap-{}", rand::random::<u64>()));
        fs::create_dir_all(&root).unwrap();

        // 1. Windows portable zip with wrapper `RetroBox/` directory (as produced by package-windows.ps1)
        let win_zip = root.join("win-portable.zip");
        {
            let f = File::create(&win_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("RetroBox/RetroBox.exe", opts).unwrap();
            zw.write_all(b"MZ-new").unwrap();
            zw.start_file("RetroBox/install-helper.exe", opts).unwrap();
            zw.write_all(b"helper").unwrap();
            zw.start_file("RetroBox/portable.txt", opts).unwrap();
            zw.write_all(b"portable").unwrap();
            zw.finish().unwrap();
        }
        let win_avail = UpdateAvailable {
            manifest: ReleaseManifest {
                schema: 1,
                version: "0.2.5".into(),
                channel: "stable".into(),
                published_at: "2026-12-25T00:00:00Z".into(),
                notes_en: "notes".into(),
                notes_zh: "更新说明".into(),
                min_updater_version: String::new(),
                artifacts: BTreeMap::new(),
                signature_ed25519: String::new(),
            },
            artifact_key: "windows-x86_64-portable".into(),
            artifact: ReleaseArtifact {
                url: "https://example.invalid/win.zip".into(),
                sha256: sha256_file_hex(&win_zip).unwrap().0,
                size_bytes: fs::metadata(&win_zip).unwrap().len(),
                kind: "portable-zip".into(),
            },
            package_mode: DesktopPackageMode::WindowsPortable,
        };
        let win_data = root.join("win-data");
        let install = win_data.join("便携 游戏");
        fs::create_dir_all(&install).unwrap();
        let exe = install.join("RetroBox.exe");
        fs::write(&exe, b"old").unwrap();
        fs::write(install.join("extra.rom"), b"user").unwrap();
        let apply = || apply_staged_package(&win_data, &win_avail, &win_zip, Some(&exe));
        assert!(matches!(apply(), Err(UpdateError::UnsupportedPlatform(_))));
        fs::write(install.join("portable.txt"), b"").unwrap();
        fs::write(install.join("uninstall.exe"), b"installer").unwrap();
        assert!(matches!(apply(), Err(UpdateError::UnsupportedPlatform(_))));
        fs::remove_file(install.join("uninstall.exe")).unwrap();
        let win_report = apply().unwrap();
        assert_eq!(fs::read(install.join("extra.rom")).unwrap(), b"user");
        assert!(win_report.requires_external_helper);
        let staged_win_root = win_report.relaunch_target.unwrap();
        assert_eq!(staged_win_root.file_name().and_then(|s| s.to_str()), Some("RetroBox"));
        assert_eq!(fs::read(staged_win_root.join("RetroBox.exe")).unwrap(), b"MZ-new");

        let cmd = windows_wait_script(4242, true);
        assert!(cmd.contains("PID eq 4242"));
        assert!(cmd.contains("install-helper.exe"));
        assert!(cmd.contains("exit /b 1"));
        assert!(cmd.is_ascii());
        assert!(!cmd.contains("robocopy"));
        let nsis_cmd = windows_wait_script(4242, false);
        assert!(nsis_cmd.contains("PID eq 4242"));
        assert!(nsis_cmd.contains("%RB_SRC%"));
        assert!(nsis_cmd.contains("DisableDelayedExpansion"));

        // 2. Linux tarball with `RetroBox.AppDir/{AppRun, usr/bin/retrobox}` + portable `data/` inside AppDir
        let tar_path = root.join("linux.tar.gz");
        {
            let f = File::create(&tar_path).unwrap();
            let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
            let mut builder = tar::Builder::new(enc);
            for (rel, body, mode) in [
                (
                    "RetroBox.AppDir/retrobox.desktop",
                    include_bytes!("../../../platforms/linux/retrobox.desktop").as_slice(),
                    0o644,
                ),
                (
                    "RetroBox.AppDir/AppRun",
                    b"#!/bin/sh\necho new\n".as_slice(),
                    0o755,
                ),
                (
                    "RetroBox.AppDir/usr/bin/retrobox",
                    b"ELF-new".as_slice(),
                    0o755,
                ),
            ] {
                let mut hdr = tar::Header::new_gnu();
                hdr.set_size(body.len() as u64);
                hdr.set_mode(mode);
                hdr.set_cksum();
                builder.append_data(&mut hdr, rel, body).unwrap();
            }
            builder.finish().unwrap();
        }
        let appdir = root.join("RetroBox.AppDir");
        fs::create_dir_all(appdir.join("usr/bin")).unwrap();
        fs::create_dir_all(appdir.join("data/saves")).unwrap();
        fs::write(
            appdir.join("retrobox.desktop"),
            include_bytes!("../../../platforms/linux/retrobox.desktop"),
        )
        .unwrap();
        fs::write(appdir.join("AppRun"), b"#!/bin/sh\necho old\n").unwrap();
        fs::write(appdir.join("usr/bin/retrobox"), b"ELF-old").unwrap();
        fs::write(appdir.join("portable.txt"), b"keep").unwrap();
        fs::write(appdir.join("data/saves/sm64.srm"), b"SAVE_OK").unwrap();

        let linux_avail = UpdateAvailable {
            artifact: ReleaseArtifact {
                url: "https://example.invalid/linux.tar.gz".into(),
                sha256: sha256_file_hex(&tar_path).unwrap().0,
                size_bytes: fs::metadata(&tar_path).unwrap().len(),
                kind: "tar-gz".into(),
            },
            package_mode: DesktopPackageMode::LinuxTarball,
            ..win_avail
        };
        let linux_report = apply_staged_package(
            &appdir.join("data"),
            &linux_avail,
            &tar_path,
            Some(&appdir.join("usr/bin/retrobox")),
        )
        .unwrap();
        assert!(!linux_report.requires_external_helper);
        assert_eq!(linux_report.relaunch_target, Some(appdir.join("AppRun")));
        assert_eq!(fs::read(appdir.join("usr/bin/retrobox")).unwrap(), b"ELF-new");
        assert_eq!(fs::read(appdir.join("data/saves/sm64.srm")).unwrap(), b"SAVE_OK");
        assert!(appdir.join("portable.txt").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    fn linux_fixture(parent: &Path) -> (PathBuf, PathBuf, UpdateAvailable) {
        let root = parent.join("RetroBox.AppDir");
        let exe = root.join("usr/bin/retrobox");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"old").unwrap();
        fs::write(root.join("AppRun"), b"old launcher").unwrap();
        fs::write(
            root.join("retrobox.desktop"),
            include_bytes!("../../../platforms/linux/retrobox.desktop"),
        )
        .unwrap();
        let archive = parent.join("release.tar.gz");
        let gz = flate2::write::GzEncoder::new(
            File::create(&archive).unwrap(),
            flate2::Compression::default(),
        );
        let mut tar = tar::Builder::new(gz);
        fs::write(&exe, b"new").unwrap();
        tar.append_dir_all("RetroBox.AppDir", &root).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        fs::write(&exe, b"old").unwrap();
        let available = UpdateAvailable {
            manifest: ReleaseManifest {
                schema: 1,
                version: "0.3.1".into(),
                channel: "stable".into(),
                published_at: String::new(),
                notes_en: String::new(),
                notes_zh: String::new(),
                min_updater_version: String::new(),
                artifacts: BTreeMap::new(),
                signature_ed25519: String::new(),
            },
            artifact_key: "linux-x86_64-tar".into(),
            artifact: ReleaseArtifact {
                url: "https://example.invalid/linux.tar.gz".into(),
                sha256: sha256_file_hex(&archive).unwrap().0,
                size_bytes: fs::metadata(&archive).unwrap().len(),
                kind: "tar-gz".into(),
            },
            package_mode: DesktopPackageMode::LinuxTarball,
        };
        (root, archive, available)
    }

    #[test]
    fn update_requires_matching_platform_mode_and_kind_before_staging() {
        use DesktopPackageMode::*;
        let dir = tempfile::tempdir().unwrap();
        let (_, archive, mut update) = linux_fixture(dir.path());
        for (os, suffix, kind, mode, other) in [
            ("linux", "tar", "tar-gz", LinuxTarball, LinuxAppImage),
            ("linux", "appimage", "appimage", LinuxAppImage, LinuxTarball),
            ("windows", "installer", "nsis-installer", WindowsInstaller, WindowsPortable),
            ("windows", "portable", "portable-zip", WindowsPortable, WindowsInstaller),
            ("macos", "app-zip", "app-zip", MacAppBundle, WindowsPortable),
        ] {
            let mut manifest = update.manifest.clone();
            manifest.artifacts.clear();
            let mut art = update.artifact.clone();
            art.kind = kind.into();
            let key = format!("{os}-x86_64-{suffix}");
            manifest.artifacts.insert(key.clone(), art.clone());
            let select = |m: &ReleaseManifest, mode| select_artifact_for_target(m, os, "x86_64", mode);
            assert_eq!(select(&manifest, mode).unwrap().0, key);
            assert!(select(&manifest, other).is_none());
            manifest.artifacts.insert(format!("{os}-x86_64"), art);
            assert!(select(&manifest, other).is_none());
            manifest.artifacts.get_mut(&key).unwrap().kind = "wrong".into();
            assert!(select(&manifest, mode).is_none());
            manifest.artifacts.remove(&key);
            assert!(select(&manifest, mode).is_some());
        }
        update.package_mode = WindowsInstaller;
        assert!(matches!(
            apply_staged_package(dir.path(), &update, &archive, None),
            Err(UpdateError::InvalidManifest(_))
        ));
        assert!(!dir.path().join("updates").exists());
    }

    #[test]
    fn linux_rejects_shared_prefix_and_custom_embedded_root_before_unpacking() {
        let dir = tempfile::tempdir().unwrap();
        let (root, archive, update) = linux_fixture(dir.path());
        let data = dir.path().join("xdg");
        fs::create_dir(&data).unwrap();
        for layout in [
            "custom/bin/retrobox",
            "custom/usr/bin/retrobox",
            "custom/RetroBox.AppDir/usr/bin/retrobox",
        ] {
            let exe = dir.path().join(layout);
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::write(&exe, b"old").unwrap();
            let neighbor = dir.path().join("custom/other-app");
            fs::write(&neighbor, b"untouched").unwrap();
            assert!(matches!(
                apply_staged_package(&data, &update, &archive, Some(&exe)),
                Err(UpdateError::UnsupportedPlatform(_))
            ));
            assert_eq!(fs::read(&neighbor).unwrap(), b"untouched");
            assert_eq!(fs::read(exe).unwrap(), b"old");
        }
        let custom = root.join("usr/private");
        fs::create_dir(&custom).unwrap();
        fs::write(custom.join("slot"), b"user").unwrap();
        let exe = root.join("usr/bin/retrobox");
        for path in [&custom, &root] {
            assert!(apply_staged_package(path, &update, &archive, Some(&exe)).is_err());
        }
        assert_eq!(fs::read(exe).unwrap(), b"old");
        assert_eq!(fs::read(custom.join("slot")).unwrap(), b"user");
        assert!(!data.join("updates").exists());
        assert!(!custom.join("updates").exists());
    }

    #[test]
    fn linux_real_portable_layout_survives_repeat_update_and_launch_failure() {
        let dir = tempfile::tempdir().unwrap();
        let (root, archive, update) = linux_fixture(dir.path());
        let bin = root.join("usr/bin");
        let exe = bin.join("retrobox");
        let data = bin.join("data");
        fs::create_dir_all(data.join("updates/0.3.1")).unwrap();
        fs::create_dir_all(data.join("saves")).unwrap();
        let package = data.join("updates/0.3.1/package.tar.gz");
        fs::rename(archive, &package).unwrap();
        fs::write(bin.join("portable.txt"), b"portable").unwrap();
        for name in ["saves/slot-7", "library-v1.tsv", "prefs.tsv"] {
            fs::write(data.join(name), name).unwrap();
        }
        let run = || apply_staged_package(&data, &update, &package, Some(&exe)).unwrap();
        let report = run();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        let backup = &report.previous_install.as_ref().unwrap().1;
        assert_eq!(fs::read(backup.join("usr/bin/retrobox")).unwrap(), b"old");
        for tree in [&root, backup] {
            assert_eq!(
                fs::read(tree.join("usr/bin/portable.txt")).unwrap(),
                b"portable"
            );
            for name in ["saves/slot-7", "library-v1.tsv", "prefs.tsv"] {
                assert_eq!(
                    fs::read(tree.join("usr/bin/data").join(name)).unwrap(),
                    name.as_bytes()
                );
            }
        }
        fs::remove_file(root.join("AppRun")).unwrap();
        assert!(spawn_relaunch_or_helper(&report, Some(&exe)).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        assert_eq!(
            fs::read(data.join("saves/slot-7")).unwrap(),
            b"saves/slot-7"
        );
        let retry = run();
        let previous = &retry.previous_install.as_ref().unwrap().1;
        assert_ne!(previous, backup);
        assert_eq!(fs::read(previous.join("usr/bin/retrobox")).unwrap(), b"old");
        assert_eq!(fs::read(exe).unwrap(), b"new");
    }

    #[test]
    fn changed_download_is_rejected_before_install() {
        let dir = tempfile::tempdir().unwrap();
        let (root, archive, update) = linux_fixture(dir.path());
        let exe = root.join("usr/bin/retrobox");
        let mut changed = fs::read(&archive).unwrap();
        changed[0] ^= 1;
        fs::write(&archive, changed).unwrap();
        assert!(matches!(apply_staged_package(dir.path(), &update, &archive, Some(&exe)),
            Err(UpdateError::InvalidManifest(_))));
        assert_eq!(fs::read(exe).unwrap(), b"old");
    }

    #[cfg(unix)]
    #[test]
    fn successful_spawn_without_ui_receipt_restores_previous_install() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (root, archive, update) = linux_fixture(dir.path());
        let exe = root.join("usr/bin/retrobox");
        let report = apply_staged_package(dir.path(), &update, &archive, Some(&exe)).unwrap();
        let script = root.join("AppRun");
        fs::write(&script, b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let err = spawn_relaunch_or_helper(&report, None).unwrap_err();
        assert!(err.to_string().contains("UI probe failed"));
        assert_eq!(fs::read(exe).unwrap(), b"old");
        let phase = report.previous_install.unwrap().1.with_file_name("phase");
        assert_eq!(fs::read_to_string(phase).unwrap(), "restored");
    }

    #[test]
    fn linux_external_data_is_not_part_of_the_swap() {
        let dir = tempfile::tempdir().unwrap();
        let (root, archive, update) = linux_fixture(dir.path());
        let xdg = tempfile::tempdir().unwrap();
        let slot = xdg.path().join("save");
        fs::write(&slot, b"original").unwrap();
        let exe = root.join("usr/bin/retrobox");
        apply_staged_package(xdg.path(), &update, &archive, Some(&exe)).unwrap();
        assert_eq!(fs::read(exe).unwrap(), b"new");
        assert_eq!(fs::read(slot).unwrap(), b"original");
        assert!(!root.join("data").exists());
    }

    #[test]
    fn late_portable_collision_cannot_remove_first_save_or_existing_backup() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old");
        let stage = dir.path().join("stage");
        let backup = dir.path().join("backup");
        fs::create_dir_all(old.join("data")).unwrap();
        fs::create_dir(&stage).unwrap();
        fs::write(old.join("data/save"), b"saved").unwrap();
        fs::write(old.join("portable.txt"), b"user").unwrap();
        fs::write(stage.join("portable.txt"), b"collision").unwrap();
        assert!(apply_tree_with_rollback(&stage, &old, &backup, LINUX_USER_PATHS, false).is_err());
        assert_eq!(fs::read(old.join("data/save")).unwrap(), b"saved");
        assert_eq!(fs::read(old.join("portable.txt")).unwrap(), b"user");
        assert!(!backup.exists());
        fs::create_dir(&backup).unwrap();
        fs::write(backup.join("previous"), b"keep").unwrap();
        assert!(apply_tree_with_rollback(&stage, &old, &backup, &[], false).is_err());
        assert_eq!(fs::read(backup.join("previous")).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn linux_refuses_symlinked_data_and_executable() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let (root, archive, update) = linux_fixture(dir.path());
        let external = dir.path().join("external");
        fs::create_dir(&external).unwrap();
        let exe = root.join("usr/bin/retrobox");
        symlink(&external, root.join("data")).unwrap();
        assert!(apply_staged_package(&external, &update, &archive, Some(&exe)).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        fs::remove_file(root.join("data")).unwrap();
        fs::rename(&exe, external.join("binary")).unwrap();
        symlink(external.join("binary"), &exe).unwrap();
        assert!(apply_staged_package(&external, &update, &archive, Some(&exe)).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"old");
    }
}
