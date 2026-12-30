//! PSV (`ux0/user/00/savedata/<tid>`) 与 Wii U (`mlc01/usr/save/<high>/<low>`) 原生目录存档作用域快照与同步支持。
//!
//! 只收集当前标题所属原生存档文件（严格排除升级包/DLC/着色器缓存/临时锁文件），并封装为 `SaveArtifact`
//! （`slot = NATIVE_SAVE_SLOT`）复用 `retrobox-sync` 加密与云端/本机备份管线。

use retrobox_domain::find_ci_child;
use retrobox_domain::save::{
    extract_title_id_hint, hash_bytes, normalize_psv_title_id, normalize_wiiu_title_id,
    parse_meta_xml_tag, parse_param_sfo_field, parse_tmd_title_id, SaveArtifact, NATIVE_SAVE_SLOT,
};
use retrobox_sync::sync::{SyncEngine, SyncError, SyncProvider};
use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const RBDS_MAGIC: &[u8; 4] = b"RBDS";
const RBDS_VERSION: u16 = 1;
const MAX_ENTRIES: usize = 4096;
const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const MAX_META_BYTES: u64 = 2 * 1024 * 1024;

static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum ScopedSaveError {
    InvalidArchive(&'static str),
    MissingTitleId,
    LimitExceeded(&'static str),
    Io(io::Error),
    Sync(SyncError),
}

impl std::fmt::Display for ScopedSaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArchive(msg) => write!(f, "invalid scoped save archive: {msg}"),
            Self::MissingTitleId => write!(f, "unable to determine title ID for scoped save"),
            Self::LimitExceeded(msg) => write!(f, "scoped save size limit exceeded: {msg}"),
            Self::Io(err) => write!(f, "scoped save I/O error: {err}"),
            Self::Sync(err) => write!(f, "scoped save sync error: {err}"),
        }
    }
}

impl std::error::Error for ScopedSaveError {}

impl From<io::Error> for ScopedSaveError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<SyncError> for ScopedSaveError {
    fn from(value: SyncError) -> Self {
        Self::Sync(value)
    }
}

/// 该平台是否采用按标题作用域隔离的原生存档目录同步（而非单文件 SRAM / 即时存档）。
pub fn uses_scoped_save_dir(platform: &str) -> bool {
    matches!(platform, "psv" | "wiiu")
}

/// 提取 PSV（9 位字母数字 `PCSA00017`）或 Wii U（16 位十六进制 `00050000101c9400`）标题编号。
pub fn resolve_scoped_title_id(
    platform: &str,
    rom_path: &Path,
    container_hint: Option<&str>,
) -> Option<String> {
    match platform {
        "psv" => {
            if let Some(hint) = container_hint.and_then(normalize_psv_title_id) {
                return Some(hint);
            }
            if rom_path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("eboot.bin"))
            {
                if let Some(dir) = rom_path.parent() {
                    if let Some(sce_sys) = find_ci_child(dir, "sce_sys").filter(|p| p.is_dir()) {
                        if let Some(sfo_path) =
                            find_ci_child(&sce_sys, "param.sfo").filter(|p| p.is_file())
                        {
                            if let Ok(file) = fs::File::open(&sfo_path) {
                                use io::Read;
                                let mut sfo = Vec::new();
                                if file.take(MAX_META_BYTES).read_to_end(&mut sfo).is_ok() {
                                    if let Some(tid) = parse_param_sfo_field(&sfo, &["TITLE_ID"])
                                        .and_then(|raw| normalize_psv_title_id(&raw))
                                    {
                                        return Some(tid);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            extract_path_title_hint("psv", rom_path)
        }
        "wiiu" => {
            if let Some(hint) = container_hint.and_then(normalize_wiiu_title_id) {
                return Some(hint);
            }
            if rom_path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
            {
                if let Ok(file) = fs::File::open(rom_path) {
                    use io::Read;
                    let mut buf = Vec::new();
                    if file.take(4096).read_to_end(&mut buf).is_ok() {
                        if let Some(tid) = parse_tmd_title_id(&buf) {
                            return Some(tid);
                        }
                    }
                }
            }
            let in_code_dir = rom_path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("code"));
            if in_code_dir {
                if let Some(title_root) = rom_path.parent().and_then(|p| p.parent()) {
                    if let Some(meta_dir) =
                        find_ci_child(title_root, "meta").filter(|p| p.is_dir())
                    {
                        if let Some(meta_xml) =
                            find_ci_child(&meta_dir, "meta.xml").filter(|p| p.is_file())
                        {
                            if let Ok(file) = fs::File::open(&meta_xml) {
                                use io::Read;
                                let mut xml = String::new();
                                if file.take(MAX_META_BYTES).read_to_string(&mut xml).is_ok() {
                                    if let Some(tid) = parse_meta_xml_tag(&xml, &["title_id"])
                                        .and_then(|raw| normalize_wiiu_title_id(&raw))
                                    {
                                        return Some(tid);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            extract_path_title_hint("wiiu", rom_path)
        }
        _ => None,
    }
}

fn extract_path_title_hint(platform: &str, rom_path: &Path) -> Option<String> {
    if let Some(name) = rom_path.file_name().and_then(|n| n.to_str()) {
        if let Some(tid) = extract_title_id_hint(platform, name) {
            return Some(tid);
        }
    }
    let mut cur = rom_path.parent();
    for _ in 0..3 {
        let Some(dir) = cur else { break };
        if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
            if let Some(tid) = extract_title_id_hint(platform, name) {
                return Some(tid);
            }
        }
        cur = dir.parent();
    }
    None
}

/// 定位当前游戏作用域内的原生存档根目录（`ux0/user/00/savedata/<tid>` 或 `mlc01/usr/save/<h>/<l>`）。
pub fn scoped_save_dir(core_save_dir: &Path, platform: &str, title_id: &str) -> Option<PathBuf> {
    match platform {
        "psv" => {
            let tid = normalize_psv_title_id(title_id)?;
            let primary = core_save_dir
                .join("vita3k/ux0/user/00/savedata")
                .join(&tid);
            let compat = core_save_dir.join("ux0/user/00/savedata").join(&tid);
            if compat.is_dir() && !primary.exists() && !core_save_dir.join("vita3k").exists() {
                Some(compat)
            } else {
                Some(primary)
            }
        }
        "wiiu" => {
            let tid = normalize_wiiu_title_id(title_id)?;
            let (high, low) = tid.split_at(8);
            let primary = core_save_dir
                .join("Cemu/mlc01/usr/save")
                .join(high)
                .join(low);
            let compat = core_save_dir.join("mlc01/usr/save").join(high).join(low);
            if compat.is_dir() && !primary.exists() && !core_save_dir.join("Cemu").exists() {
                Some(compat)
            } else {
                Some(primary)
            }
        }
        _ => None,
    }
}

fn is_excluded_component(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".ds_store"
            | "shadercache"
            | "shaderlog"
            | "transferable"
            | "precompiled"
            | "vkpipeline"
            | "addcont"
            | "titles"
            | "update"
            | "dlc"
            | "bgdl"
            | "cache"
            | "log.txt"
    ) || lower.ends_with(".tmp")
        || lower.ends_with(".lock")
        || lower.starts_with(".rb_staging.")
        || lower.starts_with(".rb_old.")
}

fn validate_rel_posix_path(rel: &str) -> Result<(), ScopedSaveError> {
    if rel.is_empty() || rel.contains('\0') || rel.contains('\\') || rel.contains(':') {
        return Err(ScopedSaveError::InvalidArchive("illegal path character"));
    }
    if rel.starts_with('/') || rel.ends_with('/') {
        return Err(ScopedSaveError::InvalidArchive("non-relative path"));
    }
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || is_excluded_component(seg) {
            return Err(ScopedSaveError::InvalidArchive("unsafe or excluded segment"));
        }
    }
    Ok(())
}

fn collect_scoped_files(
    root: &Path,
    cur: &Path,
    files: &mut Vec<(String, Vec<u8>)>,
    total_bytes: &mut usize,
    latest: &mut u64,
) -> Result<(), ScopedSaveError> {
    let entries = fs::read_dir(cur)?;
    let mut children = Vec::new();
    for entry in entries {
        children.push(entry?);
    }
    children.sort_by_key(|e| e.file_name());

    for entry in children {
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if is_excluded_component(name) {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            collect_scoped_files(root, &path, files, total_bytes, latest)?;
        } else if ft.is_file() {
            if files.len() >= MAX_ENTRIES {
                return Err(ScopedSaveError::LimitExceeded("too many files"));
            }
            let meta = entry.metadata()?;
            *latest = (*latest).max(retrobox_domain::save::save_time(meta.modified()?));
            if meta.len() > MAX_FILE_BYTES as u64 {
                return Err(ScopedSaveError::LimitExceeded("single file exceeds 32 MiB"));
            }
            let bytes = fs::read(&path)?;
            if bytes.len() > MAX_FILE_BYTES {
                return Err(ScopedSaveError::LimitExceeded("single file exceeds 32 MiB"));
            }
            *total_bytes = total_bytes
                .checked_add(bytes.len())
                .filter(|&sum| sum <= MAX_TOTAL_BYTES)
                .ok_or(ScopedSaveError::LimitExceeded("total snapshot exceeds 64 MiB"))?;

            let rel = path
                .strip_prefix(root)
                .map_err(|_| ScopedSaveError::InvalidArchive("prefix strip failed"))?;
            let rel_posix = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            validate_rel_posix_path(&rel_posix)?;
            files.push((rel_posix, bytes));
        }
    }
    Ok(())
}

/// 将作用域目录确定性打包为 `RBDS` v1 二进制块（目录不存在或无有效存档文件时返回 `Ok(None)`）。
pub fn encode_scoped_dir(dir: &Path) -> Result<Option<Vec<u8>>, ScopedSaveError> {
    encode_with_time(dir, &mut 0)
}

fn encode_with_time(dir: &Path, latest: &mut u64) -> Result<Option<Vec<u8>>, ScopedSaveError> {
    if !dir.try_exists()? {
        return Ok(None);
    }
    let mut files = Vec::new();
    let mut total_bytes = 0usize;
    collect_scoped_files(dir, dir, &mut files, &mut total_bytes, latest)?;
    if files.is_empty() {
        return Ok(None);
    }
    files.sort_by(|(a, _), (b, _)| a.cmp(b));

    let approx = 10 + files.iter().map(|(p, b)| 6 + p.len() + b.len()).sum::<usize>();
    let mut out = Vec::with_capacity(approx);
    out.extend_from_slice(RBDS_MAGIC);
    out.extend_from_slice(&RBDS_VERSION.to_le_bytes());
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (rel, data) in files {
        let path_bytes = rel.as_bytes();
        let path_len = u16::try_from(path_bytes.len())
            .map_err(|_| ScopedSaveError::InvalidArchive("path too long"))?;
        out.extend_from_slice(&path_len.to_le_bytes());
        out.extend_from_slice(path_bytes);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
    }
    Ok(Some(out))
}

/// 解包并严格校验 `RBDS` v1 作用域存档，防止路径逃逸与损坏截断。
pub fn decode_scoped_dir(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ScopedSaveError> {
    if bytes.len() < 10 || &bytes[..4] != RBDS_MAGIC {
        return Err(ScopedSaveError::InvalidArchive("bad magic or truncated header"));
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != RBDS_VERSION {
        return Err(ScopedSaveError::InvalidArchive("unsupported RBDS version"));
    }
    let count = u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]) as usize;
    if count > MAX_ENTRIES {
        return Err(ScopedSaveError::LimitExceeded("entry count exceeds cap"));
    }

    let mut pos = 10usize;
    let mut total_bytes = 0usize;
    let mut seen = HashSet::with_capacity(count);
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if pos + 2 > bytes.len() {
            return Err(ScopedSaveError::InvalidArchive("truncated path len"));
        }
        let path_len = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        pos += 2;
        if pos + path_len + 4 > bytes.len() {
            return Err(ScopedSaveError::InvalidArchive("truncated entry header"));
        }
        let rel = std::str::from_utf8(&bytes[pos..pos + path_len])
            .map_err(|_| ScopedSaveError::InvalidArchive("non-utf8 path"))?
            .to_owned();
        pos += path_len;
        validate_rel_posix_path(&rel)?;
        if !seen.insert(rel.clone()) {
            return Err(ScopedSaveError::InvalidArchive("duplicate relative path"));
        }
        let data_len =
            u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                as usize;
        pos += 4;
        if data_len > MAX_FILE_BYTES {
            return Err(ScopedSaveError::LimitExceeded("file entry exceeds 32 MiB"));
        }
        if pos + data_len > bytes.len() {
            return Err(ScopedSaveError::InvalidArchive("truncated file payload"));
        }
        total_bytes = total_bytes
            .checked_add(data_len)
            .filter(|&sum| sum <= MAX_TOTAL_BYTES)
            .ok_or(ScopedSaveError::LimitExceeded("archive payload exceeds 64 MiB"))?;
        entries.push((rel, bytes[pos..pos + data_len].to_vec()));
        pos += data_len;
    }
    if pos != bytes.len() {
        return Err(ScopedSaveError::InvalidArchive("trailing bytes after archive"));
    }
    Ok(entries)
}

/// 为 PSV / Wii U 游戏构建作用域原生存档工件（`slot = NATIVE_SAVE_SLOT`）。
pub fn snapshot_scoped_save_dir(
    core_save_dir: &Path,
    platform: &str,
    rom_path: &Path,
    container_hint: Option<&str>,
    game_id: &str,
    core_id: &str,
) -> Result<Option<SaveArtifact>, ScopedSaveError> {
    if !uses_scoped_save_dir(platform) {
        return Ok(None);
    }
    let Some(title_id) = resolve_scoped_title_id(platform, rom_path, container_hint) else {
        return Ok(None);
    };
    let Some(save_dir) = scoped_save_dir(core_save_dir, platform, &title_id) else {
        return Ok(None);
    };
    let mut latest = 0;
    let Some(bytes) = encode_with_time(&save_dir, &mut latest)? else {
        return Ok(None);
    };
    let mut artifact = SaveArtifact::new(game_id, platform, core_id, NATIVE_SAVE_SLOT, bytes);
    artifact.updated_at = latest;
    Ok(Some(artifact))
}

/// 将 `SaveArtifact` 原生存档快照原子恢复回作用域目录（先写临时目录再替换，失败回滚）。
pub fn restore_scoped_save_dir(
    core_save_dir: &Path,
    rom_path: &Path,
    container_hint: Option<&str>,
    artifact: &SaveArtifact,
) -> Result<usize, ScopedSaveError> {
    if artifact.slot != NATIVE_SAVE_SLOT
        || !uses_scoped_save_dir(&artifact.platform)
        || hash_bytes(&artifact.bytes) != artifact.content_hash
    {
        return Err(ScopedSaveError::InvalidArchive("mismatched artifact metadata"));
    }
    let title_id = resolve_scoped_title_id(&artifact.platform, rom_path, container_hint)
        .ok_or(ScopedSaveError::MissingTitleId)?;
    let target = scoped_save_dir(core_save_dir, &artifact.platform, &title_id)
        .ok_or(ScopedSaveError::MissingTitleId)?;
    let files = decode_scoped_dir(&artifact.bytes)?;
    if files.is_empty() {
        return Err(ScopedSaveError::InvalidArchive("empty native snapshot"));
    }

    let parent = target
        .parent()
        .ok_or(ScopedSaveError::InvalidArchive("missing save parent directory"))?;
    fs::create_dir_all(parent)?;
    let dir_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(ScopedSaveError::InvalidArchive("invalid target folder"))?;
    let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let staging = parent.join(format!(".rb_staging.{dir_name}.{pid}.{seq}"));
    let backup = parent.join(format!(".rb_old.{dir_name}.{pid}.{seq}"));
    // PIDs can be reused after a crash. Never remove an older recovery copy.
    let had_existing = match target.symlink_metadata() {
        Ok(meta) if meta.is_dir() => true,
        Ok(_) => return Err(ScopedSaveError::InvalidArchive("invalid existing native directory")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => false,
        Err(err) => return Err(err.into()),
    };
    if backup.symlink_metadata().is_ok() {
        return Err(ScopedSaveError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("recovery copy exists: {}", backup.display()),
        )));
    }
    fs::create_dir(&staging)?;
    let write_res = (|| -> io::Result<()> {
        for (rel, data) in &files {
            let mut dest = staging.clone();
            for seg in rel.split('/') {
                dest.push(seg);
            }
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p)?;
            }
            let mut file = fs::File::create_new(dest)?;
            file.write_all(data)?;
            file.sync_all()?;
        }
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_dir_all(&staging);
        return Err(ScopedSaveError::Io(err));
    }

    if had_existing {
        if let Err(err) = fs::rename(&target, &backup) {
            let _ = fs::remove_dir_all(&staging);
            return Err(ScopedSaveError::Io(err));
        }
    }
    let rollback_error = |original: &io::Error, restore: io::Error| {
        ScopedSaveError::Io(io::Error::other(format!(
            "{original}; restore failed ({restore}); check {} and {}",
            target.display(), backup.display()
        )))
    };
    if let Err(err) = fs::rename(&staging, &target) {
        if had_existing {
            fs::rename(&backup, &target).map_err(|e| rollback_error(&err, e))?;
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(ScopedSaveError::Io(err));
    }
    // A failed marker commit must not leave new data associated with the old hash.
    if let Err(err) = write_marker(core_save_dir, &artifact.game_id, &artifact.content_hash) {
        fs::rename(&target, &staging).map_err(|e| rollback_error(&err, e))?;
        if had_existing {
            fs::rename(&backup, &target).map_err(|e| rollback_error(&err, e))?;
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(ScopedSaveError::Io(err));
    }
    if had_existing {
        let _ = fs::remove_dir_all(&backup);
    }
    Ok(files.len())
}

fn marker_path(core_save_dir: &Path, game_id: &str) -> PathBuf {
    let clean: String = game_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    core_save_dir
        .join(".rb_scoped_state")
        .join(format!("{clean}.sha256"))
}

fn read_marker(core_save_dir: &Path, game_id: &str) -> Option<String> {
    fs::read_to_string(marker_path(core_save_dir, game_id))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn write_marker(core_save_dir: &Path, game_id: &str, hash: &str) -> io::Result<()> {
    let path = marker_path(core_save_dir, game_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{seq}", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = file.write_all(hash.as_bytes()).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

/// 将磁盘作用域目录中的增量修改刷新到 `SyncEngine`（供云同步预检使用）。
pub fn flush_disk_scoped_save_to_engine<P: SyncProvider>(
    engine: &SyncEngine<P>,
    core_save_dir: &Path,
    platform: &str,
    rom_path: &Path,
    container_hint: Option<&str>,
    game_id: &str,
    core_id: &str,
) -> Result<bool, ScopedSaveError> {
    let Some(disk_art) = snapshot_scoped_save_dir(
        core_save_dir,
        platform,
        rom_path,
        container_hint,
        game_id,
        core_id,
    )?
    else {
        return Ok(false);
    };
    let marker = read_marker(core_save_dir, game_id);
    let existing = engine.load_local(game_id, NATIVE_SAVE_SLOT)?;
    let existing_hash = existing.as_ref().map(|a| a.content_hash.as_str());
    let disk_dirty = marker.as_deref() != Some(disk_art.content_hash.as_str()) || existing.is_none();
    if disk_dirty && existing_hash != Some(disk_art.content_hash.as_str()) {
        engine.save_local(&disk_art)?;
        write_marker(core_save_dir, game_id, &disk_art.content_hash)?;
        return Ok(true);
    }
    if marker.as_deref() != Some(&disk_art.content_hash) {
        write_marker(core_save_dir, game_id, &disk_art.content_hash)?;
    }
    Ok(false)
}

/// 启动 PSV / Wii U 核心前同步：将更新后的 `NATIVE_SAVE_SLOT` 工件（如刚从云端拉取/还原备份）恢复到磁盘。
pub fn prepare_scoped_save_before_launch<P: SyncProvider>(
    engine: &SyncEngine<P>,
    core_save_dir: &Path,
    platform: &str,
    rom_path: &Path,
    container_hint: Option<&str>,
    game_id: &str,
    core_id: &str,
) -> Result<bool, ScopedSaveError> {
    if !uses_scoped_save_dir(platform) {
        return Ok(false);
    }
    let Some(stored) = engine.load_local(game_id, NATIVE_SAVE_SLOT)? else {
        return Ok(false);
    };
    let disk_hash = snapshot_scoped_save_dir(
        core_save_dir,
        platform,
        rom_path,
        container_hint,
        game_id,
        core_id,
    )?
    .map(|a| a.content_hash);
    if disk_hash.as_deref() == Some(stored.content_hash.as_str()) {
        write_marker(core_save_dir, game_id, &stored.content_hash)?;
        return Ok(false);
    }
    if stored.platform != platform || stored.core_id != core_id {
        return Err(ScopedSaveError::InvalidArchive(
            "wrong native platform or core",
        ));
    }
    if let Some(hash) = disk_hash {
        if read_marker(core_save_dir, game_id).as_deref() != Some(&hash) {
            return Err(ScopedSaveError::InvalidArchive("unsaved native progress"));
        }
    }
    restore_scoped_save_dir(core_save_dir, rom_path, container_hint, &stored)?;
    Ok(true)
}

/// 核心退出并完成落盘后，将本游戏作用域目录的新变更快照入库。
pub fn capture_scoped_save_after_exit<P: SyncProvider>(
    engine: &SyncEngine<P>,
    core_save_dir: &Path,
    platform: &str,
    rom_path: &Path,
    container_hint: Option<&str>,
    game_id: &str,
    core_id: &str,
) -> Result<bool, ScopedSaveError> {
    if !uses_scoped_save_dir(platform) {
        return Ok(false);
    }
    let Some(disk_art) = snapshot_scoped_save_dir(
        core_save_dir,
        platform,
        rom_path,
        container_hint,
        game_id,
        core_id,
    )?
    else {
        return Ok(false);
    };
    let existing = engine.load_local(game_id, NATIVE_SAVE_SLOT)?;
    if existing.as_ref().map(|a| a.content_hash.as_str()) == Some(disk_art.content_hash.as_str()) {
        write_marker(core_save_dir, game_id, &disk_art.content_hash)?;
        return Ok(false);
    }
    engine.save_local(&disk_art)?;
    write_marker(core_save_dir, game_id, &disk_art.content_hash)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_sync::sync::{ConflictChoice, LocalFolderProvider, SyncStatus};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-scoped-{tag}-{}-{}",
            std::process::id(),
            STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn empty_native_snapshot_cannot_clear_a_valid_title() {
        let root = temp_dir("empty-native");
        let title = "PCSA00017";
        let dir = scoped_save_dir(&root, "psv", title).unwrap();
        fs::create_dir_all(&dir).unwrap();
        let slot = dir.join("progress.bin");
        fs::write(&slot, b"keep").unwrap();
        let empty = SaveArtifact::new(
            "game", "psv", "vita3k", NATIVE_SAVE_SLOT, b"RBDS\x01\0\0\0\0\0".to_vec(),
        );
        assert!(decode_scoped_dir(&empty.bytes).unwrap().is_empty());
        assert!(restore_scoped_save_dir(&root, &root, Some(title), &empty).is_err());
        assert_eq!(fs::read(slot).unwrap(), b"keep");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_marker_failure_restores_previous_directory_then_retries() {
        for (platform, title, core) in [
            ("psv", "PCSA00017", "vita3k"),
            ("wiiu", "0005000010123400", "cemu"),
        ] {
            let root = temp_dir("marker-failure");
            let dir = scoped_save_dir(&root, platform, title).unwrap();
            let rom = root.join("game");
            fs::create_dir_all(&dir).unwrap();
            let slot = dir.join("progress.bin");
            fs::write(&slot, b"new").unwrap();
            let artifact = snapshot_scoped_save_dir(&root, platform, &rom, Some(title), "game", core)
                .unwrap().unwrap();
            fs::write(&slot, b"old").unwrap();
            let original = dir.join("extra.bin");
            fs::write(&original, b"keep").unwrap();
            // A directory at the marker path makes the final rename fail on all three OSes.
            let marker = marker_path(&root, "game");
            fs::create_dir_all(&marker).unwrap();
            let restore = || restore_scoped_save_dir(&root, &rom, Some(title), &artifact);
            assert!(matches!(restore(), Err(ScopedSaveError::Io(_))));
            assert_eq!(fs::read(&slot).unwrap(), b"old");
            assert_eq!(fs::read(&original).unwrap(), b"keep");
            fs::remove_dir(&marker).unwrap();
            assert_eq!(restore().unwrap(), 1);
            assert_eq!(fs::read(&slot).unwrap(), b"new");
            assert_eq!(read_marker(&root, "game"), Some(artifact.content_hash));
            fs::remove_dir_all(root).unwrap();
        }
    }

    fn fake_sfo_with_title_id(title_id: &str, title: &str) -> Vec<u8> {
        let mut keys = Vec::new();
        let k0 = keys.len() as u16;
        keys.extend_from_slice(b"TITLE\0");
        let k1 = keys.len() as u16;
        keys.extend_from_slice(b"TITLE_ID\0");
        while keys.len() % 4 != 0 {
            keys.push(0);
        }
        let mut data = Vec::new();
        let d0_off = data.len() as u32;
        data.extend_from_slice(title.as_bytes());
        data.push(0);
        let d0_len = title.len() as u32 + 1;
        let d1_off = data.len() as u32;
        data.extend_from_slice(title_id.as_bytes());
        data.push(0);
        let d1_len = title_id.len() as u32 + 1;

        let key_table_start = 20 + 2 * 16;
        let data_table_start = key_table_start + keys.len();
        let mut out = Vec::new();
        out.extend_from_slice(b"\0PSF");
        out.extend_from_slice(&0x0101u32.to_le_bytes());
        out.extend_from_slice(&(key_table_start as u32).to_le_bytes());
        out.extend_from_slice(&(data_table_start as u32).to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        for (ko, dl, doff) in [(k0, d0_len, d0_off), (k1, d1_len, d1_off)] {
            out.extend_from_slice(&ko.to_le_bytes());
            out.extend_from_slice(&0x0404u16.to_le_bytes());
            out.extend_from_slice(&dl.to_le_bytes());
            out.extend_from_slice(&dl.to_le_bytes());
            out.extend_from_slice(&doff.to_le_bytes());
        }
        out.extend_from_slice(&keys);
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn resolves_psv_and_wiiu_title_ids_and_isolates_only_target_save_dirs() {
        let root = temp_dir("resolve");
        let psv_game = root.join("roms/Game [Unknown]/eboot.bin");
        fs::create_dir_all(root.join("roms/Game [Unknown]/sce_sys")).unwrap();
        fs::write(&psv_game, b"vita").unwrap();
        fs::write(
            root.join("roms/Game [Unknown]/sce_sys/param.sfo"),
            fake_sfo_with_title_id("pcsa00017", "Persona 4 Golden"),
        )
        .unwrap();
        assert_eq!(
            resolve_scoped_title_id("psv", &psv_game, None).as_deref(),
            Some("PCSA00017")
        );

        let wiiu_rpx = root.join("roms/ZELDA/code/U-King.rpx");
        fs::create_dir_all(root.join("roms/ZELDA/code")).unwrap();
        fs::create_dir_all(root.join("roms/ZELDA/meta")).unwrap();
        fs::write(&wiiu_rpx, b"RPX").unwrap();
        fs::write(
            root.join("roms/ZELDA/meta/meta.xml"),
            "<menu><title_id type=\"hexBinary\" length=\"8\">00050000101C9400</title_id></menu>",
        )
        .unwrap();
        assert_eq!(
            resolve_scoped_title_id("wiiu", &wiiu_rpx, None).as_deref(),
            Some("00050000101c9400")
        );

        // WUP/NUS title.tmd 明文头直读 Title ID（即使目录名不带 [00050000...] 也可准确隔离）
        let wiiu_tmd = root.join("roms/风之杖汉化版/title.tmd");
        fs::create_dir_all(wiiu_tmd.parent().unwrap()).unwrap();
        let mut tmd_bytes = vec![0u8; 0x200];
        tmd_bytes[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
        tmd_bytes[0x18C..0x194].copy_from_slice(&0x0005_0000_1014_3400u64.to_be_bytes());
        fs::write(&wiiu_tmd, &tmd_bytes).unwrap();
        assert_eq!(
            resolve_scoped_title_id("wiiu", &wiiu_tmd, None).as_deref(),
            Some("0005000010143400")
        );

        let wiiu_saves = root.join("core-saves/wiiu");
        let target_save = scoped_save_dir(&wiiu_saves, "wiiu", "00050000101c9400").unwrap();
        fs::create_dir_all(target_save.join("user/80000001")).unwrap();
        fs::write(target_save.join("user/80000001/game_data.sav"), b"BOTW-SAVE-1").unwrap();
        // Should be excluded: shaderCache, .tmp, DLC/title updates, and unrelated title saves
        fs::create_dir_all(target_save.join("shaderCache")).unwrap();
        fs::write(target_save.join("shaderCache/cache.bin"), b"BIGCACHE").unwrap();
        fs::write(target_save.join("user/80000001/write.tmp"), b"TEMP").unwrap();
        fs::create_dir_all(wiiu_saves.join("Cemu/mlc01/usr/title/00050000/101c9400/content"))
            .unwrap();
        fs::write(
            wiiu_saves.join("Cemu/mlc01/usr/title/00050000/101c9400/content/huge.pak"),
            b"HUGE-UPDATE",
        )
        .unwrap();
        fs::create_dir_all(wiiu_saves.join("Cemu/mlc01/usr/save/00050000/deadbeef/user")).unwrap();
        fs::write(
            wiiu_saves.join("Cemu/mlc01/usr/save/00050000/deadbeef/user/other.sav"),
            b"OTHER",
        )
        .unwrap();

        let art = snapshot_scoped_save_dir(
            &wiiu_saves,
            "wiiu",
            &wiiu_rpx,
            None,
            "wiiu-zelda",
            "cemu",
        )
        .unwrap()
        .expect("snapshot produced");
        assert_eq!(art.slot, NATIVE_SAVE_SLOT);
        let decoded = decode_scoped_dir(&art.bytes).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].0, "user/80000001/game_data.sav");
        assert_eq!(decoded[0].1, b"BOTW-SAVE-1");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn decode_scoped_dir_rejects_path_traversal_and_duplicates() {
        let mut bad = Vec::new();
        bad.extend_from_slice(RBDS_MAGIC);
        bad.extend_from_slice(&1u16.to_le_bytes());
        bad.extend_from_slice(&1u32.to_le_bytes());
        let p = b"../../etc/passwd";
        bad.extend_from_slice(&(p.len() as u16).to_le_bytes());
        bad.extend_from_slice(p);
        bad.extend_from_slice(&1u32.to_le_bytes());
        bad.push(0x41);
        assert!(matches!(
            decode_scoped_dir(&bad),
            Err(ScopedSaveError::InvalidArchive(_))
        ));
    }

    #[test]
    fn scoped_sync_roundtrip_and_conflict_resolution_sync_both_sides() {
        let root = temp_dir("sync");
        let dev_a_saves = root.join("dev-a/core-saves/psv");
        let dev_b_saves = root.join("dev-b/core-saves/psv");
        let sync_a = SyncEngine::new(LocalFolderProvider::new(root.join("sync-a")).unwrap());
        let mut sync_b = SyncEngine::new(LocalFolderProvider::new(root.join("sync-b")).unwrap());
        let prov_cloud = LocalFolderProvider::new(root.join("cloud")).unwrap();
        let _ = &mut sync_b;

        let psv_rom = root.join("roms/P4G/eboot.bin");
        fs::create_dir_all(root.join("roms/P4G/sce_sys")).unwrap();
        fs::write(&psv_rom, b"vita").unwrap();
        fs::write(
            root.join("roms/P4G/sce_sys/param.sfo"),
            fake_sfo_with_title_id("PCSA00017", "P4G"),
        )
        .unwrap();

        // Device A creates a Vita save on exit and pushes to shared remote
        let dir_a = scoped_save_dir(&dev_a_saves, "psv", "PCSA00017").unwrap();
        fs::create_dir_all(&dir_a).unwrap();
        fs::write(dir_a.join("data0000.bin"), b"A-SLOT0").unwrap();
        fs::write(dir_a.join("stale.bin"), b"WILL-BE-DELETED-ON-REMOTE").unwrap();
        assert!(capture_scoped_save_after_exit(
            &sync_a,
            &dev_a_saves,
            "psv",
            &psv_rom,
            None,
            "psv-p4g",
            "vita3k"
        )
        .unwrap());
        // Second identical capture returns Ok(false) without duplicating backup churn
        assert!(!capture_scoped_save_after_exit(
            &sync_a,
            &dev_a_saves,
            "psv",
            &psv_rom,
            None,
            "psv-p4g",
            "vita3k"
        )
        .unwrap());

        let art_a = sync_a
            .load_local("psv-p4g", NATIVE_SAVE_SLOT)
            .unwrap()
            .unwrap();
        prov_cloud.write_remote(&art_a).unwrap();

        // Device B pulls from remote before launch -> extracts into core-saves/psv/vita3k/ux0/user/00/savedata/PCSA00017
        let cloud_eng_b = SyncEngine::new(prov_cloud.clone());
        assert_eq!(
            cloud_eng_b.sync("psv-p4g", NATIVE_SAVE_SLOT, None).unwrap(),
            SyncStatus::Synced
        );
        let art_cloud = cloud_eng_b
            .load_local("psv-p4g", NATIVE_SAVE_SLOT)
            .unwrap()
            .unwrap();
        sync_b.save_local(&art_cloud).unwrap();
        assert!(prepare_scoped_save_before_launch(
            &sync_b,
            &dev_b_saves,
            "psv",
            &psv_rom,
            None,
            "psv-p4g",
            "vita3k"
        )
        .unwrap());
        let dir_b = scoped_save_dir(&dev_b_saves, "psv", "PCSA00017").unwrap();
        assert_eq!(fs::read(dir_b.join("data0000.bin")).unwrap(), b"A-SLOT0");

        // Now Device A edits locally (creating conflict against cloud), then chooses UseRemote:
        // stale.bin returns cleanly while local edit gets replaced atomically!
        fs::remove_file(dir_a.join("stale.bin")).unwrap();
        fs::write(dir_a.join("data0000.bin"), b"A-LOCAL-EDIT").unwrap();
        let eng_conflict = SyncEngine::new(LocalFolderProvider::new(root.join("cloud")).unwrap());
        assert!(flush_disk_scoped_save_to_engine(
            &eng_conflict,
            &dev_a_saves,
            "psv",
            &psv_rom,
            None,
            "psv-p4g",
            "vita3k"
        )
        .unwrap());
        assert_eq!(
            eng_conflict
                .sync("psv-p4g", NATIVE_SAVE_SLOT, None)
                .unwrap(),
            SyncStatus::Conflict
        );
        assert_eq!(
            eng_conflict
                .sync("psv-p4g", NATIVE_SAVE_SLOT, Some(ConflictChoice::UseRemote))
                .unwrap(),
            SyncStatus::Synced
        );
        assert!(prepare_scoped_save_before_launch(
            &eng_conflict,
            &dev_a_saves,
            "psv",
            &psv_rom,
            None,
            "psv-p4g",
            "vita3k"
        )
        .unwrap());
        assert_eq!(fs::read(dir_a.join("data0000.bin")).unwrap(), b"A-SLOT0");
        assert!(dir_a.join("stale.bin").exists());

        let _ = fs::remove_dir_all(root);
    }
}
