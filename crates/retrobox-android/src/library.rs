//! One committed directory per content hash. The directory itself is the index entry.
//! No URI, provider path or user-supplied name ever becomes a filesystem component.
use retrobox_domain::platform::{profile_for, LAZY_ROM_LIMIT};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, PartialEq, Eq)]
pub struct Game {
    pub hash: String,
    pub title: String,
    pub bytes: u64,
    pub played: u128,
    pub favorite: bool,
}

fn stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

pub fn rom(root: &Path, hash: &str) -> PathBuf {
    assert!(valid_hash(hash));
    root.join("nes").join(hash).join("game.nes")
}

fn metadata(dir: &Path, hash: String) -> io::Result<Game> {
    let title = fs::read_to_string(dir.join("title"))?;
    let bytes = fs::metadata(dir.join("game.nes"))?.len();
    let played = fs::read_to_string(dir.join("played"))
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    Ok(Game {
        hash,
        title,
        bytes,
        played,
        favorite: dir.join("favorite").is_file(),
    })
}

pub fn scan(root: &Path) -> io::Result<Vec<Game>> {
    let base = root.join("nes");
    fs::create_dir_all(&base)?;
    let mut entries = Vec::new();
    for dir in fs::read_dir(base)? {
        let dir = dir?;
        let hash = dir.file_name().to_string_lossy().into_owned();
        if !dir.file_type()?.is_dir() {
            continue;
        }
        if hash.starts_with(".import-") || hash.starts_with(".removed-") {
            fs::remove_dir_all(dir.path())?;
        } else if valid_hash(&hash) {
            if let Ok(game) = metadata(&dir.path(), hash) {
                entries.push(game);
            }
        }
    }
    entries.sort_by(|a, b| {
        b.played
            .cmp(&a.played)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.hash.cmp(&b.hash))
    });
    Ok(entries)
}

pub fn rename(root: &Path, hash: &str, title: &str) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 80 || title.chars().any(char::is_control) {
        return Err("游戏名称应为 1–80 个可见字符".into());
    }
    atomic_write(&rom(root, hash).with_file_name("title"), title.as_bytes()).map_err(disk)?;
    Ok(title.to_owned())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

pub fn preferences(root: &Path) -> [u8; 4] {
    match fs::read(root.join("ui-v1")).as_deref() {
        Ok(&[a @ 0..=2, b @ 0..=2, c @ 0..=2, d @ 0..=1]) => [a, b, c, d],
        _ => [1, 0, 1, 0],
    }
}

pub fn save_preferences(root: &Path, values: [u8; 4]) -> io::Result<()> {
    atomic_write(&root.join("ui-v1"), &values)
}

pub fn matches_search(title: &str, hash: &str, query: &str) -> bool {
    query
        .split_whitespace()
        .all(|word| title.contains(word) || "nes".contains(word) || hash.starts_with(word))
}

pub fn favorite(root: &Path, hash: &str, value: bool) -> io::Result<()> {
    let path = rom(root, hash).with_file_name("favorite");
    if value {
        File::create(path)?.sync_all()
    } else {
        fs::remove_file(path)
    }
}

pub const COVER_W: u32 = 288;
pub const COVER_H: u32 = 192;
pub fn cover(root: &Path, hash: &str) -> Option<Vec<u8>> {
    let path = rom(root, hash).with_file_name("cover.rgb");
    let size = (COVER_W * COVER_H * 3) as usize;
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(size as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() == size).then_some(bytes)
}

pub fn set_cover(root: &Path, hash: &str, source: impl Read) -> Result<Vec<u8>, String> {
    const MAX: u64 = 12 * 1024 * 1024;
    let mut bytes = Vec::new();
    source.take(MAX + 1).read_to_end(&mut bytes).map_err(disk)?;
    if bytes.len() as u64 > MAX {
        return Err("封面不能超过 12 MiB".into());
    }
    let mut reader = image::ImageReader::new(io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(disk)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let img = reader
        .decode()
        .map_err(|_| "请选择 4096 像素以内的 PNG 或 JPEG 封面")?;
    // Crop before downsampling to bound allocations even on extreme aspect ratios.
    let w = img.width().min((img.height() * 3 / 2).max(1));
    let h = img.height().min((img.width() * 2 / 3).max(1));
    let rgb = img
        .crop_imm((img.width() - w) / 2, (img.height() - h) / 2, w, h)
        .resize_exact(COVER_W, COVER_H, image::imageops::FilterType::Triangle)
        .into_rgb8()
        .into_raw();
    let path = rom(root, hash).with_file_name("cover.rgb");
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(disk)?;
    file.write_all(&rgb).map_err(disk)?;
    file.as_file().sync_all().map_err(disk)?;
    file.persist(path).map_err(|e| disk(e.error))?;
    Ok(rgb)
}

pub fn mark_played(root: &Path, hash: &str) -> io::Result<()> {
    let path = rom(root, hash).with_file_name("played");
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    write!(file, "{}", stamp())?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

pub fn remove(root: &Path, hash: &str) -> io::Result<()> {
    let path = rom(root, hash);
    let tombstone = root.join("nes").join(format!(".removed-{hash}"));
    fs::rename(path.parent().unwrap(), &tombstone)?;
    // A crash after the rename leaves no visible entry. The next scan retries cleanup.
    let _ = fs::remove_dir_all(tombstone);
    Ok(())
}

fn bank_bytes(low: u8, high: u8, unit: u64) -> Option<u64> {
    if high == 15 {
        (1_u64 << (low >> 2)).checked_mul(u64::from(2 * (low & 3) + 1))
    } else {
        Some((u64::from(high) * 256 + u64::from(low)) * unit)
    }
}

fn validate(header: &[u8; 16], size: u64) -> bool {
    if !(profile_for("nes").unwrap().validator)(header) {
        return false;
    }
    let extra = if header[7] & 12 == 8 { header[9] } else { 0 };
    let Some(prg) = bank_bytes(header[4], extra & 15, 16384) else {
        return false;
    };
    let Some(chr) = bank_bytes(header[5], extra >> 4, 8192) else {
        return false;
    };
    let prefix = 16 + if header[6] & 4 != 0 { 512 } else { 0 };
    prg > 0 && prg.saturating_add(chr).saturating_add(prefix) <= size
}

fn disk(e: io::Error) -> String {
    if e.kind() == io::ErrorKind::StorageFull {
        "存储空间不足，请清理后重试"
    } else {
        "无法保存游戏，请检查可用空间"
    }
    .to_owned()
}

pub fn import(
    root: &Path,
    name: &str,
    source: impl Read,
    cancelled: impl Fn() -> bool,
) -> Result<(Game, bool), String> {
    import_checked(root, name, source, cancelled, LAZY_ROM_LIMIT, |f, bytes| {
        f.write_all(bytes)
    })
}

fn import_checked(
    root: &Path,
    name: &str,
    mut source: impl Read,
    cancelled: impl Fn() -> bool,
    limit: u64,
    mut write_chunk: impl FnMut(&mut File, &[u8]) -> io::Result<()>,
) -> Result<(Game, bool), String> {
    let (stem, ext) = name.rsplit_once('.').ok_or("请选择 .nes 文件")?;
    if !ext.eq_ignore_ascii_case("nes") || stem.trim().is_empty() {
        return Err("仅支持未压缩的 .nes 文件".into());
    }
    let title: String = stem
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    let base = root.join("nes");
    fs::create_dir_all(&base).map_err(disk)?;
    let staging = tempfile::Builder::new()
        .prefix(".import-")
        .tempdir_in(&base)
        .map_err(disk)?;
    let mut out = File::create(staging.path().join("game.nes")).map_err(disk)?;
    let mut digest = Sha256::new();
    let mut header = [0; 16];
    let mut bytes = 0_u64;
    let mut buffer = vec![0; 65536];
    loop {
        if cancelled() {
            return Err("已取消导入".into());
        }
        let n = source
            .read(&mut buffer)
            .map_err(|_| "读取失败，请重新选择文件")?;
        if n == 0 {
            break;
        }
        if bytes + n as u64 > limit {
            return Err("文件超过 128 MiB 上限".into());
        }
        if bytes < 16 {
            let pos = bytes as usize;
            let take = n.min(16 - pos);
            header[pos..pos + take].copy_from_slice(&buffer[..take]);
        }
        write_chunk(&mut out, &buffer[..n]).map_err(disk)?;
        digest.update(&buffer[..n]);
        bytes += n as u64;
    }
    if !validate(&header, bytes) {
        return Err("不是有效的 NES 文件，或文件不完整".into());
    }
    let hash = format!("{:x}", digest.finalize());
    let dest = base.join(&hash);
    if dest.exists() {
        return metadata(&dest, hash).map(|g| (g, false)).map_err(disk);
    }
    out.sync_all().map_err(disk)?;
    let mut label = File::create(staging.path().join("title")).map_err(disk)?;
    label.write_all(title.as_bytes()).map_err(disk)?;
    label.sync_all().map_err(disk)?;
    if cancelled() {
        return Err("已取消导入".into());
    }
    fs::rename(staging.path(), dest).map_err(disk)?;
    Ok((
        Game {
            hash,
            title,
            bytes,
            played: 0,
            favorite: false,
        },
        true,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    fn sample() -> Vec<u8> {
        let mut data = vec![0; 16400];
        data[..5].copy_from_slice(b"NES\x1a\x01");
        data
    }

    #[test]
    fn library_search_rename_and_settings_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let g = import(root, "star.nes", &sample()[..], || false).unwrap().0;
        assert!(rename(root, &g.hash, "  ").is_err());
        assert!(rename(root, &g.hash, "bad\nname").is_err());
        rename(root, &g.hash, "  光明 DX  ").unwrap();
        let game = scan(root).unwrap().pop().unwrap();
        assert_eq!(game.title, "光明 DX");
        assert_eq!(game.hash, g.hash);
        assert!(matches_search(
            &game.title.to_lowercase(),
            &game.hash,
            "nes  光明 dx"
        ));
        assert!(matches_search("title", &game.hash, &g.hash[..8]));
        assert!(!matches_search("title", &game.hash, "nes xyz"));
        assert_eq!(preferences(root), [1, 0, 1, 0]);
        save_preferences(root, [2, 1, 0, 1]).unwrap();
        assert_eq!(preferences(root), [2, 1, 0, 1]);
        fs::write(root.join("ui-v1"), [3, 1, 2, 1]).unwrap();
        assert_eq!(preferences(root), [1, 0, 1, 0]);
    }

    #[test]
    fn artwork_and_favorite_survive_restart_and_invalid_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let g = import(root, "star.nes", &sample()[..], || false).unwrap().0;
        favorite(root, &g.hash, true).unwrap();
        assert!(scan(root).unwrap()[0].favorite);
        let mut png = io::Cursor::new(Vec::new());
        image::RgbImage::new(32, 24)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let pixels = set_cover(root, &g.hash, png.get_ref().as_slice()).unwrap();
        assert!(set_cover(root, &g.hash, &b"invalid"[..]).is_err());
        assert_eq!(cover(root, &g.hash), Some(pixels));
        favorite(root, &g.hash, false).unwrap();
        assert!(!scan(root).unwrap()[0].favorite);
    }

    #[test]
    fn content_identity_recents_and_removal_survive_rescan() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bytes = sample();
        let add = |name, data| import(root, name, data, || false).unwrap();
        let (first, new) = add("same.NES", &bytes[..]);
        assert!(new);
        assert_eq!(first.hash, retrobox_domain::save::hash_bytes(&bytes));
        assert!(!add("renamed.nes", &bytes[..]).1);
        let mut other = bytes.clone();
        other[42] = 42;
        let second = add("same.NES", &other[..]).0;
        assert_eq!(fs::read(rom(root, &first.hash)).unwrap(), sample());
        mark_played(root, &second.hash).unwrap();
        let games = scan(root).unwrap();
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].hash, second.hash);
        assert!(games[0].played > 0);
        fs::write(root.join("save"), b"keep").unwrap();
        remove(root, &second.hash).unwrap();
        assert_eq!(scan(root).unwrap(), vec![first]);
        assert_eq!(fs::read(root.join("save")).unwrap(), b"keep");
    }

    #[test]
    fn rejects_spoofs_truncation_and_oversized_streams() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut data = sample();
        assert!(import(root, "x.zip", &data[..], || false).is_err());
        assert!(import(root, "x.nes", &data[..16384], || false).is_err());
        assert!(import_checked(root, "x.nes", &data[..], || false, 16384, |_, _| Ok(())).is_err());
        data[0] = 0;
        assert!(import(root, "x.nes", &data[..], || false).is_err());
        assert_eq!(fs::read_dir(root.join("nes")).unwrap().count(), 0);
    }

    #[test]
    fn cancellation_full_disk_and_crash_leave_no_partial_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let data = sample();
        let calls = Cell::new(false);
        assert!(import(root, "x.nes", &data[..], || calls.replace(true)).is_err());
        let failure = import_checked(
            root,
            "x.nes",
            &data[..],
            || false,
            LAZY_ROM_LIMIT,
            |file, b| {
                file.write_all(&b[..8])?;
                Err(io::ErrorKind::StorageFull.into())
            },
        )
        .unwrap_err();
        assert!(failure.contains("空间不足"));
        assert_eq!(fs::read_dir(root.join("nes")).unwrap().count(), 0);
        fs::create_dir(root.join("nes/.import-crash")).unwrap();
        assert!(scan(root).unwrap().is_empty());
        assert_eq!(fs::read_dir(root.join("nes")).unwrap().count(), 0);
    }

    #[test]
    fn trainer_and_nes2_bank_sizes_are_checked() {
        let mut h = [0; 16];
        h[..5].copy_from_slice(b"NES\x1a\x01");
        h[6] = 4;
        assert!(!validate(&h, 16400));
        assert!(validate(&h, 16912));
        h[7] = 8;
        h[9] = 15;
        h[4] = 14 << 2;
        assert!(validate(&h, 16912));
        h[4] = 255;
        assert!(!validate(&h, LAZY_ROM_LIMIT));
    }
}
