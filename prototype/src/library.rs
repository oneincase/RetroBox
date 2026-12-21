use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameEntry {
    pub id: String,
    pub title: String,
    pub platform: String,
    pub path: PathBuf,
    pub sha256: String,
    pub size: u64,
    pub modified_at: u64,
    pub cover_path: Option<PathBuf>,
    pub favorite: bool,
    pub last_played_at: u64,
}

pub struct GameLibrary {
    index_path: PathBuf,
    entries: Vec<GameEntry>,
}

impl GameLibrary {
    pub fn open(index_path: impl Into<PathBuf>) -> io::Result<Self> {
        let index_path = index_path.into();
        let mut entries = Vec::new();
        if index_path.exists() {
            for line in fs::read_to_string(&index_path)?.lines() {
                let fields: Vec<_> = line.split('\t').collect();
                if fields.len() >= 7 {
                    entries.push(GameEntry {
                        id: fields[0].to_owned(),
                        title: fields[1].to_owned(),
                        platform: fields[2].to_owned(),
                        path: PathBuf::from(unescape(fields[3])),
                        sha256: fields[4].to_owned(),
                        size: fields[5].parse().unwrap_or(0),
                        modified_at: fields[6].parse().unwrap_or(0),
                        cover_path: fields
                            .get(7)
                            .filter(|value| !value.is_empty())
                            .map(|value| PathBuf::from(unescape(value))),
                        favorite: fields.get(8).is_some_and(|value| *value == "1"),
                        last_played_at: fields
                            .get(9)
                            .and_then(|value| value.parse().ok())
                            .unwrap_or(0),
                    });
                }
            }
        }
        Ok(Self {
            index_path,
            entries,
        })
    }

    pub fn entries(&self) -> &[GameEntry] {
        &self.entries
    }

    #[allow(dead_code)]
    pub fn search(&self, query: &str) -> Vec<GameEntry> {
        self.filter(query, None, false, false)
    }

    pub fn filter(
        &self,
        query: &str,
        platform: Option<&str>,
        favorites_only: bool,
        recent_first: bool,
    ) -> Vec<GameEntry> {
        let query = query.trim().to_ascii_lowercase();
        let mut entries: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| {
                let query_match = query.split_whitespace().all(|part| {
                    entry.title.to_ascii_lowercase().contains(part)
                        || entry.platform.contains(part)
                        || entry.id.contains(part)
                });
                query_match
                    && platform.is_none_or(|value| value == "all" || entry.platform == value)
                    && (!favorites_only || entry.favorite)
            })
            .cloned()
            .collect();
        if recent_first {
            entries.sort_by(|a, b| {
                b.last_played_at
                    .cmp(&a.last_played_at)
                    .then_with(|| a.title.cmp(&b.title))
            });
        } else {
            entries.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        }
        entries
    }

    pub fn toggle_favorite(&mut self, game_id: &str) -> io::Result<bool> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == game_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "game not found"))?;
        entry.favorite = !entry.favorite;
        let favorite = entry.favorite;
        self.save()?;
        Ok(favorite)
    }

    pub fn mark_played(&mut self, game_id: &str) -> io::Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == game_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "game not found"))?;
        entry.last_played_at = now_seconds();
        self.save()
    }

    #[allow(dead_code)]
    pub fn apply_metadata(
        &mut self,
        game_id: &str,
        title: Option<String>,
        platform: Option<String>,
        cover_path: Option<PathBuf>,
    ) -> io::Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == game_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "game not found"))?;
        if let Some(title) = title.filter(|value| !value.trim().is_empty()) {
            entry.title = title;
        }
        if let Some(platform) = platform.filter(|value| !value.trim().is_empty()) {
            entry.platform = platform.to_ascii_lowercase();
        }
        if cover_path.is_some() {
            entry.cover_path = cover_path;
        }
        self.save()
    }

    pub fn scan_and_upsert(&mut self, root: impl AsRef<Path>) -> io::Result<usize> {
        let mut files = Vec::new();
        collect_roms(root.as_ref(), &mut files)?;
        let mut added = 0;
        for path in files {
            let bytes = fs::read(&path)?;
            let platform = platform_for(&path);
            if platform == "nes" && (bytes.len() < 16 || &bytes[..4] != b"NES\x1a") {
                continue;
            }
            let sha256 = hash_bytes(&bytes);
            let id = format!("{platform}-{:.16}", sha256);
            let metadata = fs::metadata(&path)?;
            let modified_at = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            let previous = self.entries.iter().find(|item| item.id == id);
            let cover_path =
                find_cover(&path).and_then(|source| self.cache_cover(&source, &sha256).ok());
            let entry = GameEntry {
                id: id.clone(),
                title: previous.map(|e| e.title.clone()).unwrap_or_else(|| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Game")
                        .to_owned()
                }),
                platform: platform.into(),
                path: path.clone(),
                sha256,
                size: metadata.len(),
                modified_at,
                cover_path: cover_path.or_else(|| previous.and_then(|e| e.cover_path.clone())),
                favorite: previous.is_some_and(|item| item.favorite),
                last_played_at: previous.map_or(0, |item| item.last_played_at),
            };
            if let Some(existing) = self.entries.iter_mut().find(|item| item.id == id) {
                *existing = entry;
            } else {
                self.entries.push(entry);
                added += 1;
            }
        }
        self.save()?;
        Ok(added)
    }

    pub fn save(&self) -> io::Result<()> {
        if let Some(parent) = self.index_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut text = String::new();
        for entry in &self.entries {
            text.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                entry.id,
                escape(&entry.title),
                entry.platform,
                escape(&entry.path.to_string_lossy()),
                entry.sha256,
                entry.size,
                entry.modified_at,
                entry
                    .cover_path
                    .as_ref()
                    .map(|path| escape(&path.to_string_lossy()))
                    .unwrap_or_default(),
                if entry.favorite { "1" } else { "0" },
                entry.last_played_at
            ));
        }
        let temp = self.index_path.with_extension("tmp");
        fs::write(&temp, text)?;
        fs::rename(temp, &self.index_path)?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn hash_file(path: impl AsRef<Path>) -> io::Result<String> {
        Ok(hash_bytes(&fs::read(path)?))
    }

    fn cache_cover(&self, source: &Path, hash: &str) -> io::Result<PathBuf> {
        let extension = source
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("img");
        let cache_dir = self
            .index_path
            .parent()
            .unwrap_or(Path::new("."))
            .join("cover-cache");
        fs::create_dir_all(&cache_dir)?;
        let cached = cache_dir.join(format!("{hash}.{extension}"));
        if !cached.exists() {
            fs::copy(source, &cached)?;
        }
        Ok(cached)
    }
}

fn collect_roms(root: &Path, output: &mut Vec<PathBuf>) -> io::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    if root.is_file() {
        if matches!(platform_for(root), "nes" | "nds") {
            output.push(root.to_owned());
        }
        return Ok(());
    }
    for item in fs::read_dir(root)? {
        let path = item?.path();
        if path.is_dir() {
            collect_roms(&path, output)?;
        } else if matches!(
            path.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .as_deref(),
            Some("nes" | "fds" | "unf" | "unif" | "nds")
        ) {
            output.push(path);
        }
    }
    Ok(())
}

fn find_cover(rom: &Path) -> Option<PathBuf> {
    let stem = rom.file_stem()?.to_str()?;
    for extension in ["png", "jpg", "jpeg", "webp"] {
        let candidate = rom.with_file_name(format!("{stem}.{extension}"));
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn platform_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("nes" | "fds" | "unf" | "unif") => "nes",
        Some("nds") => "nds",
        Some("gb" | "gbc") => "gb",
        Some("gba") => "gba",
        Some("smc" | "sfc") => "snes",
        Some("md" | "gen" | "bin") => "megadrive",
        _ => "unknown",
    }
}

fn hash_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}
fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
}
fn unescape(value: &str) -> String {
    value
        .replace("\\n", "\n")
        .replace("\\t", "\t")
        .replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "retrobox-library-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
    #[test]
    fn scans_valid_nes_and_persists_index() {
        let root = temp_dir();
        fs::create_dir_all(&root).unwrap();
        let mut rom = b"NES\x1a".to_vec();
        rom.resize(16 + 16 * 1024, 0);
        fs::write(root.join("合法游戏.nes"), rom).unwrap();
        fs::write(root.join("合法游戏.png"), b"cover").unwrap();
        let mut second_rom = b"NES\x1a".to_vec();
        second_rom.resize(16 + 16 * 1024, 1);
        fs::write(root.join("Another Game.nes"), second_rom).unwrap();
        fs::write(root.join("bad.nes"), b"bad").unwrap();
        let index = root.join("library.tsv");
        let mut library = GameLibrary::open(&index).unwrap();
        assert_eq!(library.scan_and_upsert(&root).unwrap(), 2);
        assert_eq!(library.entries().len(), 2);
        assert!(library
            .entries()
            .iter()
            .find(|entry| entry.title == "合法游戏")
            .unwrap()
            .cover_path
            .as_ref()
            .unwrap()
            .exists());
        let original = library.entries()[0].clone();
        library
            .apply_metadata(&original.id, None, None, None)
            .unwrap();
        assert_eq!(library.entries()[0].cover_path, original.cover_path);
        assert_eq!(library.entries()[0].title, original.title);
        let favorite_id = library.entries()[0].id.clone();
        library.toggle_favorite(&favorite_id).unwrap();
        library.entries[0].last_played_at = 10;
        library.entries[1].last_played_at = 20;
        library.save().unwrap();
        assert_eq!(
            library.filter("game", Some("nes"), false, true)[0].title,
            "Another Game"
        );
        assert_eq!(library.filter("", None, true, false).len(), 1);
        let reloaded = GameLibrary::open(index).unwrap();
        assert_eq!(reloaded.entries().len(), 2);
        assert_eq!(reloaded.search("合法").len(), 1);
        assert!(reloaded.entries().iter().any(|entry| entry.favorite));
        let _ = fs::remove_dir_all(root);
    }
}
