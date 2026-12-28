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
