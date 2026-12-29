//! Per-title Cemu options. Only the isolated desktop core worker touches disk.
use crate::libretro::{self, CoreOptionEntry};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub(super) struct PackSettings {
    path: PathBuf,
    values: BTreeMap<String, String>,
}

fn valid(key: &str, value: &str) -> bool {
    key.strip_prefix("cemu_zgp_")
        .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        && !value.is_empty()
        && !value.contains(['\0', '\t', '\r', '\n'])
}

impl PackSettings {
    pub(super) fn open(root: &Path, rom: &Path) -> io::Result<Self> {
        let id = crate::wiiu_mods::resolve_game_base_title_id(rom)
            .unwrap_or_else(|| format!("{:x}", Sha256::digest(rom.as_os_str().as_encoded_bytes())));
        let path = root.join("graphic-pack-options").join(format!("{id}.tsv"));
        let text = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let values = text
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .filter(|(k, v)| valid(k, v))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        Ok(Self { path, values })
    }

    // Cemu queries the original pack while registering a custom replacement.
    pub(super) fn seed(&self) {
        for (key, value) in &self.values {
            let _ = libretro::set_core_option(key, value);
        }
    }

    pub(super) fn change(
        &mut self,
        key: &str,
        value: &str,
        entries: &[CoreOptionEntry],
    ) -> Result<(), String> {
        if !valid(key, value)
            || !entries
                .iter()
                .any(|e| e.key == key && e.values.iter().any(|(v, _)| v == value))
        {
            return Err("Unknown Cemu graphic pack option or preset".into());
        }
        let mut next = self.values.clone();
        next.insert(key.into(), value.into());
        self.write(next).map_err(|e| e.to_string())
    }

    pub(super) fn reset(&mut self) -> io::Result<()> {
        if self.values.is_empty() {
            return Ok(());
        }
        self.write(BTreeMap::new())
    }

    fn write(&mut self, next: BTreeMap<String, String>) -> io::Result<()> {
        let dir = self.path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        for (k, v) in &next {
            writeln!(tmp, "{k}\t{v}")?;
        }
        tmp.persist(&self.path)?;
        self.values = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graphic_pack_roundtrip_isolated_and_reset() {
        let root = tempfile::tempdir().unwrap();
        let open = |name: &str| PackSettings::open(root.path(), Path::new(name)).unwrap();
        let key = "cemu_zgp_deadbeef01234567";
        let entries = [CoreOptionEntry {
            key: key.into(),
            values: vec![("高清 2x".into(), String::new())],
            desc: String::new(),
            desc_zh: String::new(),
            info: String::new(),
            info_zh: String::new(),
            values_zh: vec![],
            default_value: String::new(),
            current_value: String::new(),
        }];
        let mut a = open("a.wud");
        a.change(key, "高清 2x", &entries).unwrap();
        assert!(a.change(key, "missing", &entries).is_err());
        assert!(a
            .change("cemu_audio_channels", "高清 2x", &entries)
            .is_err());
        assert_eq!(open("a.wud").values[key], "高清 2x");
        assert!(open("b.wud").values.is_empty());
        a.reset().unwrap();
        assert!(open("a.wud").values.is_empty());
    }
}

// Mirror CemuLibretro.cpp::libretro_pack_option_key. The UI path is not the
// physical folder. Match the enable option only, then associate its presets
// in the same order Cemu publishes them, without guessing from translated names.
fn switch_key(folder: &str, custom: bool, presets: bool) -> String {
    let prefix = if custom { "custom\x1f" } else { "" };
    let category = if presets { "\x1eenabled" } else { "" };
    let hash = format!("{prefix}{folder}\x1f{category}")
        .bytes()
        .fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
    format!("cemu_zgp_{hash:016x}")
}

fn definition_path(file: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = Vec::new();
    fs::File::open(file)
        .ok()?
        .take(16384)
        .read_to_end(&mut head)
        .ok()?;
    let mut definition = false;
    for line in String::from_utf8_lossy(&head)
        .trim_start_matches('\u{feff}')
        .lines()
    {
        let line = line.trim();
        if line.starts_with('[') {
            definition = line.eq_ignore_ascii_case("[Definition]");
        }
        if !definition {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("path") {
            continue;
        }
        let value = value.trim().trim_matches('"').replace('\\', "/");
        let (_, path) = value.split_once('/')?;
        let path = path.trim_matches('/');
        return (!path.is_empty()).then(|| path.to_owned());
    }
    None
}

pub(super) fn pack_paths(
    system: &Path,
    entries: &[CoreOptionEntry],
) -> std::collections::HashMap<String, String> {
    use std::collections::{HashMap, HashSet};
    let mut wanted: HashSet<_> = entries
        .iter()
        .filter(|e| {
            e.key.starts_with("cemu_zgp_")
                && e.values
                    .iter()
                    .map(|v| v.0.as_str())
                    .eq(["disabled", "enabled"])
        })
        .map(|e| e.key.as_str())
        .collect();
    let mut paths = HashMap::new();
    if wanted.is_empty() {
        return paths;
    }
    let root = if system.ends_with("Cemu") {
        system.to_owned()
    } else {
        system.join("Cemu")
    };
    for (custom, folder) in [(true, "customGraphicPacks"), (false, "graphicPacks")] {
        let base = root.join(folder);
        let mut dirs = vec![base.clone()];
        while let Some(parent) = dirs.pop() {
            let Ok(children) = fs::read_dir(parent) else {
                continue;
            };
            for item in children.flatten() {
                if !item.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let dir = item.path();
                let rel = dir
                    .strip_prefix(&base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                for presets in [false, true] {
                    let key = switch_key(&rel, custom, presets);
                    if wanted.remove(key.as_str()) {
                        if let Some(path) = definition_path(&dir.join("rules.txt")) {
                            paths.insert(key, path);
                        }
                    }
                }
                if wanted.is_empty() {
                    return paths;
                }
                dirs.push(dir);
            }
        }
    }
    paths
}

#[test]
fn cemu_path_follows_virtual_folder_and_custom_namespace() {
    assert_eq!(
        switch_key("BreathOfTheWild/Mods/FPS++", false, true),
        "cemu_zgp_61452ee91e4c9f79"
    );
    assert_ne!(
        switch_key("Graphics", true, false),
        switch_key("Graphics", false, false)
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rules.txt");
    fs::write(
        &file,
        "\u{feff}[Definition]\npath = \"Title/Mods/Nested/FPS++\"\n[Preset]\npath = bad",
    )
    .unwrap();
    assert_eq!(definition_path(&file).as_deref(), Some("Mods/Nested/FPS++"));
}
