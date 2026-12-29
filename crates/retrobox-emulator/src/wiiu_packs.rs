//! Per-title Cemu graphic pack options, path index, and collapsible folder tree builder.

use crate::libretro::{self, CoreOptionEntry};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub struct PackSettings {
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
    pub fn open(root: &Path, rom: &Path) -> io::Result<Self> {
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
    pub fn seed(&self) {
        for (key, value) in &self.values {
            let _ = libretro::set_core_option(key, value);
        }
    }

    pub fn change(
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

    pub fn reset(&mut self) -> io::Result<()> {
        if self.values.is_empty() {
            return Ok(());
        }
        self.write(BTreeMap::new())
    }

    /// Stage an updated key/value in memory and return a serialized snapshot for background saving.
    pub fn stage_change(
        &mut self,
        key: &str,
        value: &str,
        entries: &[CoreOptionEntry],
    ) -> Result<(PathBuf, BTreeMap<String, String>), String> {
        if !valid(key, value)
            || !entries
                .iter()
                .any(|e| e.key == key && e.values.iter().any(|(v, _)| v == value))
        {
            return Err("Unknown Cemu graphic pack option or preset".into());
        }
        self.values.insert(key.into(), value.into());
        Ok((self.path.clone(), self.values.clone()))
    }

    pub fn stage_reset(&mut self) -> Option<(PathBuf, BTreeMap<String, String>)> {
        if self.values.is_empty() {
            return None;
        }
        self.values.clear();
        Some((self.path.clone(), self.values.clone()))
    }

    pub fn write_snapshot(path: &Path, values: &BTreeMap<String, String>) -> io::Result<()> {
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        for (k, v) in values {
            writeln!(tmp, "{k}\t{v}")?;
        }
        tmp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    fn write(&mut self, next: BTreeMap<String, String>) -> io::Result<()> {
        Self::write_snapshot(&self.path, &next)?;
        self.values = next;
        Ok(())
    }
}

fn key_for_pack(folder: &str, custom: bool, category: &str) -> String {
    let prefix = if custom { "custom\x1f" } else { "" };
    let hash = format!("{prefix}{folder}\x1f{category}")
        .bytes()
        .fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
    format!("cemu_zgp_{hash:016x}")
}

// Mirror CemuLibretro.cpp::libretro_pack_option_key. The UI path is not the
// physical folder. Match the enable option only, then associate its presets
// in the same order Cemu publishes them, without guessing from translated names.
fn switch_key(folder: &str, custom: bool, presets: bool) -> String {
    key_for_pack(folder, custom, if presets { "\x1eenabled" } else { "" })
}

impl PackSettings {
    /// Seeds balanced mobile performance graphic packs for BOTW on first launch without overriding user edits.
    pub fn seed_android_botw_defaults_if_missing(&mut self, rom: &Path) -> io::Result<bool> {
        if self.path.exists() || !self.values.is_empty() {
            return Ok(false);
        }
        let Some(tid) = crate::wiiu_mods::resolve_game_base_title_id(rom) else {
            return Ok(false);
        };
        if !matches!(
            tid.as_str(),
            "00050000101c9300" | "00050000101c9400" | "00050000101c9500"
        ) {
            return Ok(false);
        }
        let next = BTreeMap::from([
            (switch_key("BreathOfTheWild/Mods/FPS++", false, true), "enabled".to_owned()),
            (
                key_for_pack("BreathOfTheWild/Mods/FPS++", false, "FPS Limit"),
                "60FPS Limit (Default)".to_owned(),
            ),
            (switch_key("BreathOfTheWild/Graphics", false, true), "enabled".to_owned()),
            (
                key_for_pack("BreathOfTheWild/Graphics", false, "Shadows"),
                "Low (50%)".to_owned(),
            ),
            (
                key_for_pack("BreathOfTheWild/Graphics", false, "Anti-Aliasing"),
                "None".to_owned(),
            ),
        ]);
        self.write(next)?;
        Ok(true)
    }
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

pub fn pack_paths(system: &Path, entries: &[CoreOptionEntry]) -> HashMap<String, String> {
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackTreeRow {
    pub key: String,
    pub desc: String,
    pub info: String,
    pub current_value: String,
    pub current_label: String,
}

#[derive(Default)]
struct Folder {
    children: BTreeMap<String, Folder>,
    rows: Vec<PackTreeRow>,
    count: usize,
}

fn folder_title(name: &str, en: bool) -> &str {
    match (name, en) {
        ("Graphics", false) => "画面 · Graphics",
        ("Mods", false) => "模组 · Mods",
        ("Enhancements", false) => "增强 · Enhancements",
        ("Workarounds", false) => "兼容性修复 · Workarounds",
        ("Cheats", false) => "金手指 · Cheats",
        ("Other", false) => "其他",
        _ => name,
    }
}

impl Folder {
    fn push(&mut self, path: &str, row: PackTreeRow) {
        let mut node = self;
        for part in path.split('/').filter(|s| !s.is_empty()).take(16) {
            node = node.children.entry(part.to_owned()).or_default();
            node.count += 1;
        }
        node.rows.push(row);
    }

    fn flatten(
        self,
        prefix: &str,
        depth: usize,
        expanded: &[String],
        searching: bool,
        en: bool,
        out: &mut Vec<PackTreeRow>,
    ) {
        out.extend(self.rows);
        let mut children: Vec<_> = self.children.into_iter().collect();
        children.sort_by_key(|(name, _)| match name.as_str() {
            "Graphics" => 0,
            "Enhancements" => 1,
            "Mods" => 2,
            "Workarounds" => 3,
            "Cheats" => 5,
            _ => 4,
        });
        for (name, folder) in children {
            let key = format!("{prefix}/{name}");
            let open = searching || expanded.iter().any(|v| v == &key);
            let label = folder_title(&name, en);
            out.push(PackTreeRow {
                key: key.clone(),
                desc: format!(
                    "{}{}  {label}",
                    "    ".repeat(depth),
                    if open { "▾" } else { "▸" }
                ),
                info: if en {
                    format!("{} options", folder.count)
                } else {
                    format!("{} 项设置", folder.count)
                },
                current_value: String::new(),
                current_label: match (searching, open, en) {
                    (true, _, _) => "",
                    (_, true, true) => "Collapse",
                    (_, false, true) => "Expand",
                    (_, true, false) => "收起",
                    (_, false, false) => "展开",
                }
                .to_owned(),
            });
            if open {
                folder.flatten(&key, depth + 1, expanded, searching, en, out);
            }
        }
    }
}

pub fn build_pack_tree_rows(
    entries: Vec<CoreOptionEntry>,
    paths: &HashMap<String, String>,
    expanded: &[String],
    query: &str,
    en: bool,
) -> Vec<PackTreeRow> {
    let mut root = Folder::default();
    let mut path = String::new();
    let mut name = String::new();
    for e in entries
        .into_iter()
        .filter(|e| !e.values.is_empty())
        .filter(|e| e.key.starts_with("cemu_zgp_"))
    {
        let switch = e
            .values
            .iter()
            .map(|v| v.0.as_str())
            .eq(["disabled", "enabled"]);
        if switch || path.is_empty() {
            name = e.desc.clone();
            path = paths
                .get(&e.key)
                .cloned()
                .unwrap_or_else(|| format!("Other/{name}"));
        }
        let desc = e.display_desc(en);
        let info = e.info.split('|').next().unwrap_or("").trim();
        if !query.is_empty()
            && ![&path, &desc, info, &e.key, &name]
                .iter()
                .any(|s| s.to_ascii_lowercase().contains(query))
            && !path
                .split('/')
                .any(|part| folder_title(part, en).to_ascii_lowercase().contains(query))
        {
            continue;
        }
        let label = e.display_value_label(&e.current_value, en);
        let desc = if switch {
            if en {
                "Enable pack"
            } else {
                "启用图形包"
            }
        } else {
            desc.strip_prefix(&name)
                .and_then(|v| v.strip_prefix(": "))
                .unwrap_or(&desc)
        };
        let hint = if !switch && desc == "Resolution" {
            if en {
                "Overrides the general internal resolution"
            } else {
                "启用后优先于「画面与着色器」的内部倍率"
            }
        } else if !switch && name == "FPS++" && desc == "FPS Limit" {
            if en {
                "Normal Settings"
            } else {
                "适用于普通模式（Normal Settings）"
            }
        } else if switch && !info.is_empty() {
            info
        } else {
            &name
        };
        root.push(
            &path,
            PackTreeRow {
                key: e.key,
                desc: format!("      {desc}"),
                info: hint.to_owned(),
                current_value: e.current_value,
                current_label: label,
            },
        );
    }
    let mut out = Vec::new();
    root.flatten("pack-group", 0, expanded, !query.is_empty(), en, &mut out);
    out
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

    #[test]
    fn pack_tree_folds_and_expands_consistently() {
        let mut root = Folder::default();
        root.push(
            "Mods/FPS++",
            PackTreeRow {
                key: "limit".into(),
                ..Default::default()
            },
        );
        root.push(
            "Graphics",
            PackTreeRow {
                key: "resolution".into(),
                ..Default::default()
            },
        );
        let mut rows = vec![];
        root.flatten("pack-group", 0, &[], false, false, &mut rows);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].key, "pack-group/Graphics");
    }

    #[test]
    fn android_botw_defaults_seed_only_when_tsv_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        let game_dir = dir.path().join("00050000101C9300");
        fs::create_dir_all(&game_dir).unwrap();
        let rom = game_dir.join("BOTW.rpx");
        fs::write(&rom, b"").unwrap();
        let mut settings = PackSettings::open(dir.path(), &game_dir.join("title [00050000101c9300].rpx")).unwrap();
        assert!(settings.seed_android_botw_defaults_if_missing(&game_dir.join("00050000101c9300.wud")).unwrap());
        assert_eq!(
            settings.values.get("cemu_zgp_61452ee91e4c9f79").map(String::as_str),
            Some("enabled")
        );
        assert_eq!(
            settings.values.get("cemu_zgp_20d62a3dadbfe686").map(String::as_str),
            Some("60FPS Limit (Default)")
        );
        assert_eq!(
            settings.values.get("cemu_zgp_a9416f72fe6628e5").map(String::as_str),
            Some("Low (50%)")
        );
        assert!(!settings.seed_android_botw_defaults_if_missing(&game_dir.join("00050000101c9300.wud")).unwrap());
    }
}
