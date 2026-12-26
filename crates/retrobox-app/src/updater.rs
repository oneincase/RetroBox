//! 桌面三端（macOS / Windows / Linux）软件内更新与事务性回滚引擎（OPS-002）。
//!
//! 关键不变量：
//! - 更新清单（`release-v1.json`）托管于 GitHub Releases（支持稳定版与 Beta 双通道及自定义 HTTPS 镜像），
//!   下载前强制校验 Ed25519 签名（Canonical JSON 序列化）与 HTTPS 传输约束；
//! - 分块断点续传落地至 `<data_dir>/updates/`，下载后按精确字节大小与 SHA-256 校验；
//! - 安装替换采用「旧版本备份 → 原子替换/安装 → 失败自动回滚」，绝不触碰用户 ROM、存档或配置文件；
//! - 绝不在 UI 线程执行网络 IO、哈希或磁盘解包。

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

pub fn select_artifact_for_target(
    manifest: &ReleaseManifest,
    target_os: &str,
    target_arch: &str,
    mode: DesktopPackageMode,
) -> Option<(String, ReleaseArtifact)> {
    let keys: Vec<String> = match (target_os, target_arch, mode) {
        ("macos", arch, _) => vec![
            format!("macos-{arch}-app-zip"),
            format!("macos-{arch}"),
        ],
        ("windows", arch, DesktopPackageMode::WindowsInstaller) => vec![
            format!("windows-{arch}-installer"),
            format!("windows-{arch}-portable"),
            format!("windows-{arch}"),
        ],
        ("windows", arch, _) => vec![
            format!("windows-{arch}-portable"),
            format!("windows-{arch}-installer"),
            format!("windows-{arch}"),
        ],
        ("linux", arch, DesktopPackageMode::LinuxAppImage) => vec![
            format!("linux-{arch}-appimage"),
            format!("linux-{arch}"),
            format!("linux-{arch}-tar"),
        ],
        ("linux", arch, _) => vec![
            format!("linux-{arch}-tar"),
            format!("linux-{arch}-appimage"),
            format!("linux-{arch}"),
        ],
        _ => Vec::new(),
    };
    for key in keys {
        if let Some(art) = manifest.artifacts.get(&key) {
            return Some((key, art.clone()));
        }
    }
    None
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

pub fn unpack_verified_archive(archive_path: &Path, kind: &str, dest_dir: &Path) -> Result<(), UpdateError> {
    if dest_dir.exists() {
        fs::remove_dir_all(dest_dir).map_err(|e| UpdateError::Io(e.to_string()))?;
    }
    fs::create_dir_all(dest_dir).map_err(|e| UpdateError::Io(e.to_string()))?;

    match kind {
        "app-tar-gz" | "tar-gz" => {
            let file = File::open(archive_path).map_err(|e| UpdateError::Io(e.to_string()))?;
            let gz = flate2::read::GzDecoder::new(file);
            let mut tar = tar::Archive::new(gz);
            tar.unpack(dest_dir)
                .map_err(|e| UpdateError::Io(format!("tar unpack failed: {e}")))?;
        }
        "app-zip" | "portable-zip" | "zip" => {
            let file = File::open(archive_path).map_err(|e| UpdateError::Io(e.to_string()))?;
            let mut zip =
                zip::ZipArchive::new(file).map_err(|e| UpdateError::Io(format!("zip open failed: {e}")))?;
            for idx in 0..zip.len() {
                let mut entry = zip
                    .by_index(idx)
                    .map_err(|e| UpdateError::Io(e.to_string()))?;
                let Some(rel) = entry.enclosed_name().map(PathBuf::from) else {
                    return Err(UpdateError::InvalidManifest("unsafe path inside archive".into()));
                };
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
        }
        other => {
            return Err(UpdateError::UnsupportedPlatform(format!(
                "archive kind {other} does not unpack"
            )));
        }
    }
    Ok(())
}

/// 事务性目录替换与自动回滚（保留 `preserve_names`，覆盖失败时自动还原 `backup_dir -> target_dir`）。
pub fn apply_tree_with_rollback(
    staged_dir: &Path,
    target_dir: &Path,
    backup_dir: &Path,
    preserve_names: &[&str],
    inject_fail_before_commit: bool,
) -> Result<(), UpdateError> {
    if !staged_dir.is_dir() {
        return Err(UpdateError::Io(format!(
            "staged dir missing: {}",
            staged_dir.display()
        )));
    }
    if backup_dir.exists() {
        let _ = fs::remove_dir_all(backup_dir);
    }
    if let Some(parent) = backup_dir.parent() {
        fs::create_dir_all(parent).map_err(|e| UpdateError::Io(e.to_string()))?;
    }

    if target_dir.exists() {
        fs::rename(target_dir, backup_dir).map_err(|e| UpdateError::Io(e.to_string()))?;
    }

    let apply_res: Result<(), UpdateError> = (|| {
        if inject_fail_before_commit {
            return Err(UpdateError::Io("injected swap failure before commit".into()));
        }
        fs::rename(staged_dir, target_dir).or_else(|_| copy_dir_recursive(staged_dir, target_dir))?;
        // 把便携目录等受保护的用户数据从备份迁回（绝不丢失 ROM/存档/配置）。
        for name in preserve_names {
            let old_item = backup_dir.join(name);
            let new_item = target_dir.join(name);
            if old_item.exists() && !new_item.exists() {
                if fs::rename(&old_item, &new_item).is_err() {
                    if old_item.is_dir() {
                        copy_dir_recursive(&old_item, &new_item)?;
                    } else {
                        fs::copy(&old_item, &new_item)
                            .map(|_| ())
                            .map_err(|e| UpdateError::Io(e.to_string()))?;
                    }
                }
            }
        }
        Ok(())
    })();

    if let Err(err) = apply_res {
        if target_dir.exists() {
            let _ = fs::remove_dir_all(target_dir);
        }
        if backup_dir.exists() {
            let _ = fs::rename(backup_dir, target_dir);
        }
        return Err(err);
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
    if !staged_file.is_file() {
        return Err(UpdateError::Io(format!(
            "staged binary missing: {}",
            staged_file.display()
        )));
    }
    if backup_file.exists() {
        let _ = fs::remove_file(backup_file);
    }
    if target_file.exists() {
        fs::rename(target_file, backup_file).map_err(|e| UpdateError::Io(e.to_string()))?;
    }
    let res: Result<(), UpdateError> = (|| {
        if inject_fail_before_commit {
            return Err(UpdateError::Io("injected file swap failure".into()));
        }
        fs::copy(staged_file, target_file)
            .map(|_| ())
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(target_file, fs::Permissions::from_mode(0o755))
                .map_err(|e| UpdateError::Io(e.to_string()))?;
        }
        Ok(())
    })();
    if let Err(err) = res {
        let _ = fs::remove_file(target_file);
        if backup_file.exists() {
            let _ = fs::rename(backup_file, target_file);
        }
        return Err(err);
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), UpdateError> {
    fs::create_dir_all(dst).map_err(|e| UpdateError::Io(e.to_string()))?;
    for entry in fs::read_dir(src).map_err(|e| UpdateError::Io(e.to_string()))? {
        let entry = entry.map_err(|e| UpdateError::Io(e.to_string()))?;
        let ty = entry.file_type().map_err(|e| UpdateError::Io(e.to_string()))?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if ty.is_symlink() {
            #[cfg(unix)]
            {
                let link_target =
                    fs::read_link(entry.path()).map_err(|e| UpdateError::Io(e.to_string()))?;
                let _ = std::os::unix::fs::symlink(link_target, target);
            }
        } else {
            fs::copy(entry.path(), &target).map_err(|e| UpdateError::Io(e.to_string()))?;
            #[cfg(unix)]
            if let Ok(meta) = fs::metadata(entry.path()) {
                let _ = fs::set_permissions(&target, meta.permissions());
            }
        }
    }
    Ok(())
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

fn has_linux_tree(dir: &Path) -> bool {
    dir.join("AppRun").is_file()
        || dir.join("usr/bin/retrobox").is_file()
        || dir.join("bin/retrobox").is_file()
}

pub(crate) fn find_linux_tar_root_in(root: &Path) -> Option<PathBuf> {
    if has_linux_tree(root) {
        return Some(root.to_path_buf());
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && has_linux_tree(&path) {
            return Some(path);
        }
    }
    None
}

fn prepare_linux_tar_apply(
    extracted_root: &Path,
    current_exe: Option<&Path>,
) -> Result<(PathBuf, PathBuf), UpdateError> {
    let staged_root = find_linux_tar_root_in(extracted_root).ok_or_else(|| {
        UpdateError::InvalidManifest("missing RetroBox Linux payload inside tarball".into())
    })?;
    let exe = current_exe.ok_or_else(|| {
        UpdateError::UnsupportedPlatform("unable to determine current Linux executable".into())
    })?;
    let exe_dir = exe.parent().ok_or_else(|| {
        UpdateError::UnsupportedPlatform("unable to determine Linux executable parent".into())
    })?;
    let parent2 = exe_dir.parent().ok_or_else(|| {
        UpdateError::UnsupportedPlatform("unable to determine Linux install root".into())
    })?;
    let parent3 = parent2.parent();

    // `package-linux.sh` lays out `RetroBox.AppDir/{AppRun, usr/bin/retrobox}` so
    // replacing the `.AppDir` keeps both `AppRun` and `usr/` atomic together.
    if let Some(appdir) = parent3.filter(|p| {
        p.join("AppRun").is_file()
            || p.extension().and_then(|e| e.to_str()) == Some("AppDir")
            || parent2.file_name().and_then(|n| n.to_str()) == Some("usr")
    }) {
        return Ok((staged_root, appdir.to_path_buf()));
    }

    // Fallback for `<prefix>/bin/retrobox` layout when tarball holds `<AppDir>/usr/...`.
    if !parent2.join("usr").exists() && staged_root.join("usr/bin/retrobox").is_file() {
        return Ok((staged_root.join("usr"), parent2.to_path_buf()));
    }
    Ok((staged_root, parent2.to_path_buf()))
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn build_windows_portable_apply_script(
    pid: u32,
    src_dir: &Path,
    dst_dir: &Path,
    backup_dir: &Path,
    exe_name: &str,
) -> String {
    format!(
        "@echo off\r\n\
         setlocal EnableExtensions\r\n\
         set /a _tries=0\r\n\
         :wait_pid\r\n\
         tasklist /NH /FI \"PID eq {pid}\" 2>nul | findstr /R /C:\" {pid} \" >nul\r\n\
         if not errorlevel 1 (\r\n\
           set /a _tries+=1\r\n\
           if %_tries% lss 60 (\r\n\
             ping 127.0.0.1 -n 2 >nul\r\n\
             goto wait_pid\r\n\
           )\r\n\
           exit /b 1\r\n\
         )\r\n\
         if exist \"{bak}\" rmdir /S /Q \"{bak}\" >nul 2>&1\r\n\
         mkdir \"{bak}\" >nul 2>&1\r\n\
         robocopy \"{dst}\" \"{bak}\" /E /XD data updates /XF portable.txt >nul\r\n\
         if errorlevel 8 goto rollback_abort\r\n\
         robocopy \"{src}\" \"{dst}\" /E /PURGE /R:5 /W:1 /XD data updates /XF portable.txt >nul\r\n\
         if errorlevel 8 goto do_rollback\r\n\
         if not exist \"{dst}\\{exe}\" goto do_rollback\r\n\
         if exist \"{bak}\" rmdir /S /Q \"{bak}\" >nul 2>&1\r\n\
         start \"\" \"{dst}\\{exe}\"\r\n\
         del \"%~f0\" >nul 2>&1\r\n\
         exit /b 0\r\n\
         :do_rollback\r\n\
         robocopy \"{bak}\" \"{dst}\" /E /R:5 /W:1 /XD data updates /XF portable.txt >nul\r\n\
         if not errorlevel 8 if exist \"{bak}\" rmdir /S /Q \"{bak}\" >nul 2>&1\r\n\
         :rollback_abort\r\n\
         start \"\" \"{dst}\\{exe}\"\r\n\
         del \"%~f0\" >nul 2>&1\r\n\
         exit /b 1\r\n",
        pid = pid,
        src = src_dir.display(),
        dst = dst_dir.display(),
        bak = backup_dir.display(),
        exe = exe_name
    )
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn build_windows_installer_wait_script(pid: u32, installer_path: &Path) -> String {
    format!(
        "@echo off\r\n\
         set /a _tries=0\r\n\
         :wait_pid\r\n\
         tasklist /NH /FI \"PID eq {pid}\" 2>nul | findstr /R /C:\" {pid} \" >nul\r\n\
         if not errorlevel 1 (\r\n\
           set /a _tries+=1\r\n\
           if %_tries% lss 60 (\r\n\
             ping 127.0.0.1 -n 2 >nul\r\n\
             goto wait_pid\r\n\
           )\r\n\
         )\r\n\
         start \"\" \"{installer}\"\r\n\
         del \"%~f0\" >nul 2>&1\r\n",
        pid = pid,
        installer = installer_path.display()
    )
}

/// 生成供应用退出前执行、失败自动回滚并重启新版本的本地计划。
pub fn apply_staged_package(
    data_dir: &Path,
    available: &UpdateAvailable,
    package_path: &Path,
    current_exe: Option<&Path>,
) -> Result<ApplyReport, UpdateError> {
    let stage_root = data_dir
        .join("updates")
        .join(sanitize_version_dir(&available.manifest.version));

    match available.package_mode {
        DesktopPackageMode::MacAppBundle => {
            let extracted = stage_root.join("extracted");
            unpack_verified_archive(package_path, &available.artifact.kind, &extracted)?;
            let staged_app = find_app_bundle_in(&extracted).ok_or_else(|| {
                UpdateError::InvalidManifest("missing RetroBox.app inside update archive".into())
            })?;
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
            let backup_app = stage_root.join("RetroBox.app.rollback");
            apply_tree_with_rollback(&staged_app, current_app, &backup_app, &[], false)?;
            Ok(ApplyReport {
                version: available.manifest.version.clone(),
                relaunch_target: Some(current_app.join("Contents/MacOS/retrobox")),
                requires_external_helper: false,
            })
        }
        DesktopPackageMode::LinuxAppImage => {
            let target = std::env::var_os("APPIMAGE")
                .map(PathBuf::from)
                .ok_or_else(|| UpdateError::UnsupportedPlatform("APPIMAGE env not set".into()))?;
            let backup = stage_root.join("RetroBox.AppImage.rollback");
            apply_single_file_with_rollback(package_path, &target, &backup, false)?;
            Ok(ApplyReport {
                version: available.manifest.version.clone(),
                relaunch_target: Some(target),
                requires_external_helper: false,
            })
        }
        DesktopPackageMode::LinuxTarball => {
            let extracted = stage_root.join("extracted");
            unpack_verified_archive(package_path, &available.artifact.kind, &extracted)?;
            let (mut staged_root, install_root) =
                prepare_linux_tar_apply(&extracted, current_exe)?;
            // If portable mode places `data/updates` inside `install_root`, keep staging/backup
            // outside `install_root` so atomic directory swap cannot rename a folder into itself.
            let external_root = std::env::temp_dir().join(format!(
                "retrobox-linux-upd-{}-{}",
                std::process::id(),
                sanitize_version_dir(&available.manifest.version)
            ));
            let backup = if stage_root.starts_with(&install_root) {
                let relocated = external_root.join("staged");
                if external_root.exists() {
                    let _ = fs::remove_dir_all(&external_root);
                }
                copy_dir_recursive(&staged_root, &relocated)?;
                staged_root = relocated;
                external_root.join("install.rollback")
            } else {
                stage_root.join("install.rollback")
            };
            apply_tree_with_rollback(
                &staged_root,
                &install_root,
                &backup,
                &["data", "portable.txt"],
                false,
            )?;
            let _ = fs::remove_dir_all(&external_root);
            let relaunch_target = if install_root.join("AppRun").is_file() {
                Some(install_root.join("AppRun"))
            } else {
                current_exe.map(Path::to_path_buf)
            };
            Ok(ApplyReport {
                version: available.manifest.version.clone(),
                relaunch_target,
                requires_external_helper: false,
            })
        }
        DesktopPackageMode::WindowsInstaller => {
            Ok(ApplyReport {
                version: available.manifest.version.clone(),
                relaunch_target: Some(package_path.to_path_buf()),
                requires_external_helper: true,
            })
        }
        DesktopPackageMode::WindowsPortable => {
            let extracted = stage_root.join("extracted");
            unpack_verified_archive(package_path, &available.artifact.kind, &extracted)?;
            let portable_root = find_portable_root_in(&extracted).ok_or_else(|| {
                UpdateError::InvalidManifest(
                    "missing RetroBox.exe inside Windows portable archive".into(),
                )
            })?;
            Ok(ApplyReport {
                version: available.manifest.version.clone(),
                relaunch_target: Some(portable_root),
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
    let Some(target) = report.relaunch_target.as_ref() else {
        return Ok(());
    };
    #[cfg(target_os = "windows")]
    if report.requires_external_helper {
        let pid = std::process::id();
        let temp_dir = std::env::temp_dir();
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if target.is_dir() {
            let install_dir = current_exe
                .and_then(|p| p.parent())
                .ok_or_else(|| UpdateError::Io("missing current exe parent".into()))?;
            let exe_name = current_exe
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("retrobox.exe");
            // 借助 %TEMP% 中的批处理等待主进程释放锁，完成备份 -> 同步替换 -> 失败回滚 -> 重启。
            let backup_dir = temp_dir.join(format!("retrobox-rollback-{pid}"));
            let script = temp_dir.join(format!("retrobox-apply-{pid}.cmd"));
            let body = build_windows_portable_apply_script(
                pid,
                target,
                install_dir,
                &backup_dir,
                exe_name,
            );
            fs::write(&script, body.as_bytes()).map_err(|e| UpdateError::Io(e.to_string()))?;
            std::process::Command::new("cmd")
                .args(["/C", &script.to_string_lossy()])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| UpdateError::Io(e.to_string()))?;
            return Ok(());
        } else {
            // NSIS 安装器：等待主进程退出释放文件锁后拉起安装向导
            let script = temp_dir.join(format!("retrobox-installer-{pid}.cmd"));
            let body = build_windows_installer_wait_script(pid, target);
            fs::write(&script, body.as_bytes()).map_err(|e| UpdateError::Io(e.to_string()))?;
            std::process::Command::new("cmd")
                .args(["/C", &script.to_string_lossy()])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| UpdateError::Io(e.to_string()))?;
            return Ok(());
        }
    }
    let _ = current_exe;
    #[cfg(target_os = "macos")]
    if let Some(app_dir) = target
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
    {
        std::process::Command::new("/usr/bin/open")
            .arg("-n")
            .arg(app_dir)
            .spawn()
            .map_err(|e| UpdateError::Io(e.to_string()))?;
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

        let _ = fs::remove_dir_all(&root);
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
                sha256: String::new(),
                size_bytes: 0,
                kind: "portable-zip".into(),
            },
            package_mode: DesktopPackageMode::WindowsPortable,
        };
        let win_data = root.join("win-data");
        let win_report = apply_staged_package(&win_data, &win_avail, &win_zip, None).unwrap();
        assert!(win_report.requires_external_helper);
        let staged_win_root = win_report.relaunch_target.unwrap();
        assert_eq!(staged_win_root.file_name().and_then(|s| s.to_str()), Some("RetroBox"));
        assert_eq!(fs::read(staged_win_root.join("RetroBox.exe")).unwrap(), b"MZ-new");

        let cmd = build_windows_portable_apply_script(
            4242,
            &staged_win_root,
            Path::new(r"C:\Apps\RetroBox"),
            Path::new(r"C:\Temp\bak"),
            "RetroBox.exe",
        );
        assert!(cmd.contains("PID eq 4242"));
        assert!(cmd.contains("findstr /R /C:\" 4242 \""));
        assert!(cmd.contains("do_rollback"));
        assert!(cmd.contains("/PURGE"));
        assert!(cmd.contains("/XD data updates"));
        assert!(cmd.contains("/XF portable.txt"));
        assert!(cmd.contains("if errorlevel 8"));

        let nsis_cmd = build_windows_installer_wait_script(4242, Path::new(r"C:\Temp\RetroBox-setup.exe"));
        assert!(nsis_cmd.contains("PID eq 4242"));
        assert!(nsis_cmd.contains("RetroBox-setup.exe"));

        // 2. Linux tarball with `RetroBox.AppDir/{AppRun, usr/bin/retrobox}` + portable `data/` inside AppDir
        let tar_path = root.join("linux.tar.gz");
        {
            let f = File::create(&tar_path).unwrap();
            let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
            let mut builder = tar::Builder::new(enc);
            for (rel, body, mode) in [
                ("RetroBox.AppDir/AppRun", b"#!/bin/sh\necho new\n".as_slice(), 0o755),
                ("RetroBox.AppDir/usr/bin/retrobox", b"ELF-new".as_slice(), 0o755),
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
        fs::write(appdir.join("AppRun"), b"#!/bin/sh\necho old\n").unwrap();
        fs::write(appdir.join("usr/bin/retrobox"), b"ELF-old").unwrap();
        fs::write(appdir.join("portable.txt"), b"keep").unwrap();
        fs::write(appdir.join("data/saves/sm64.srm"), b"SAVE_OK").unwrap();

        let linux_avail = UpdateAvailable {
            artifact: ReleaseArtifact {
                url: "https://example.invalid/linux.tar.gz".into(),
                sha256: String::new(),
                size_bytes: 0,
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
}
