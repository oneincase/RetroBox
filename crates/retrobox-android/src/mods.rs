//! Android Wii U per-game mod & Chinese localization management.
//! Shares discovery, conflict detection, and staging with `retrobox_emulator::wiiu_mods`,
//! and persists per-title enable/order state in `<root>/wiiu-mods-v1.json`.

use retrobox_emulator::wiiu_mods::{
    detect_mod_conflicts, discover_wiiu_mods, encode_mod_paths_env, prune_stale_stage_dirs,
    resolve_effective_enabled, resolve_game_base_title_id, stage_wiiu_mods, StagedWiiuMods,
    WiiuModConflict, WiiuModEntry, ENV_WIIU_MOD_PATHS,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

pub const WIIU_MODS_FILE: &str = "wiiu-mods-v1.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WiiuModPrefs {
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
    pub extra_paths: Vec<PathBuf>,
    pub seeded_defaults: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WiiuModsConfig {
    pub games: BTreeMap<String, WiiuModPrefs>,
}

#[derive(Clone, Debug)]
pub struct WiiuModScanResult {
    pub storage_key: String,
    pub discovered: Vec<WiiuModEntry>,
    pub enabled_ids: Vec<String>,
    pub conflicts: Vec<WiiuModConflict>,
}

#[derive(Clone, Debug)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub struct WiiuModUiRow {
    pub id: String,
    pub name: String,
    pub format_badge: String,
    pub summary: String,
    pub path_hint: String,
    pub enabled: bool,
    pub external: bool,
    pub active_now: bool,
    pub priority_label: String,
    pub conflict_note: String,
}

/// Guards process-level `RETROBOX_WIIU_MOD_PATHS` and staged symlink temp directories
/// for the lifetime of an active Wii U emulation session.
pub struct MountedWiiuModsGuard {
    prev_env: Option<OsString>,
    had_env: bool,
    staged: StagedWiiuMods,
}

impl Drop for MountedWiiuModsGuard {
    fn drop(&mut self) {
        unsafe {
            if self.had_env {
                if let Some(prev) = &self.prev_env {
                    std::env::set_var(ENV_WIIU_MOD_PATHS, prev);
                }
            } else {
                std::env::remove_var(ENV_WIIU_MOD_PATHS);
            }
        }
        self.staged.cleanup();
    }
}

pub fn mods_storage_key(rom_path: &Path, fallback_hash: &str) -> String {
    resolve_game_base_title_id(rom_path).unwrap_or_else(|| fallback_hash.to_owned())
}

pub fn load_config(root: &Path) -> WiiuModsConfig {
    let path = root.join(WIIU_MODS_FILE);
    let Ok(bytes) = fs::read(path) else {
        return WiiuModsConfig::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn save_config(root: &Path, cfg: &WiiuModsConfig) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let tmp = root.join(format!("{WIIU_MODS_FILE}.tmp"));
    let json = serde_json::to_vec_pretty(cfg).map_err(io::Error::other)?;
    fs::write(&tmp, json)?;
    fs::rename(tmp, root.join(WIIU_MODS_FILE))
}

fn is_botw_base_tid(key: &str) -> bool {
    matches!(
        key.trim().to_ascii_lowercase().as_str(),
        "00050000101c9300" | "00050000101c9400" | "00050000101c9500"
    )
}

fn botw_default_sort_rank(entry: &WiiuModEntry) -> (u8, String) {
    let id_l = entry.id.to_ascii_lowercase();
    let name_l = entry.name.to_ascii_lowercase();
    let is_translation = entry.name.contains("汉化")
        || entry.id.contains("汉化")
        || name_l.contains("chs")
        || name_l.contains("cht")
        || name_l.contains("translation")
        || entry
            .override_files
            .iter()
            .any(|p| {
                let low = p.to_ascii_lowercase();
                low.ends_with("bootup_jpja.pack") || low.ends_with("font_jp.sbfarc")
            });
    if is_translation {
        return (0, name_l);
    }
    let is_optional = entry.id.contains("可选")
        || entry.id.contains("扩展")
        || entry.name.contains("可选")
        || entry.name.contains("扩展")
        || id_l.contains("option");
    if is_optional {
        return (1, name_l);
    }
    let is_core_character = entry.id.contains("主体")
        || entry.name.contains("主体")
        || name_l.contains("linkle")
        || entry.name.contains("林可儿");
    if is_core_character {
        return (2, name_l);
    }
    (3, name_l)
}

fn sync_enabled_ids(
    cfg: &mut WiiuModsConfig,
    storage_key: &str,
    discovered: &[WiiuModEntry],
) -> (Vec<String>, bool) {
    let entry = cfg.games.entry(storage_key.to_owned()).or_default();
    let valid_ids: HashSet<&str> = discovered.iter().map(|m| m.id.as_str()).collect();
    let disabled_set: HashSet<&str> = entry.disabled.iter().map(String::as_str).collect();
    let mut dirty = false;

    if !entry.seeded_defaults
        && entry.enabled.is_empty()
        && entry.disabled.is_empty()
        && !discovered.is_empty()
    {
        if is_botw_base_tid(storage_key) {
            let mut ordered: Vec<&WiiuModEntry> = discovered.iter().collect();
            ordered.sort_by_key(|m| botw_default_sort_rank(m));
            entry.enabled = ordered.into_iter().map(|m| m.id.clone()).collect();
        } else {
            entry.enabled = resolve_effective_enabled(discovered, None);
        }
        entry.seeded_defaults = true;
        dirty = true;
    }

    let enabled_ids = if entry.seeded_defaults || !entry.enabled.is_empty() || !entry.disabled.is_empty()
    {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for id in &entry.enabled {
            if valid_ids.contains(id.as_str())
                && !disabled_set.contains(id.as_str())
                && seen.insert(id.as_str())
            {
                out.push(id.clone());
            }
        }
        // Auto-enable newly dropped-in BOTW mods unless the user previously disabled them.
        if is_botw_base_tid(storage_key) && entry.seeded_defaults {
            let mut extras: Vec<&WiiuModEntry> = discovered
                .iter()
                .filter(|m| !seen.contains(m.id.as_str()) && !disabled_set.contains(m.id.as_str()))
                .collect();
            if !extras.is_empty() {
                extras.sort_by_key(|m| botw_default_sort_rank(m));
                for m in extras {
                    out.push(m.id.clone());
                }
                entry.enabled = out.clone();
                dirty = true;
            }
        }
        out
    } else {
        resolve_effective_enabled(discovered, None)
    };
    (enabled_ids, dirty)
}

pub fn scan_mods_for_game(
    root: &Path,
    rom_path: &Path,
    fallback_hash: &str,
) -> WiiuModScanResult {
    let storage_key = mods_storage_key(rom_path, fallback_hash);
    let mut cfg = load_config(root);
    let extra_paths = cfg
        .games
        .get(&storage_key)
        .map(|g| g.extra_paths.clone())
        .unwrap_or_default();
    let discovered = discover_wiiu_mods(rom_path, &extra_paths);
    let (enabled_ids, dirty) = sync_enabled_ids(&mut cfg, &storage_key, &discovered);
    if dirty {
        let _ = save_config(root, &cfg);
    }
    let conflicts = detect_mod_conflicts(&discovered, &enabled_ids);
    WiiuModScanResult {
        storage_key,
        discovered,
        enabled_ids,
        conflicts,
    }
}

pub fn toggle_mod(
    root: &Path,
    rom_path: &Path,
    fallback_hash: &str,
    mod_id: &str,
) -> WiiuModScanResult {
    let mut scan = scan_mods_for_game(root, rom_path, fallback_hash);
    let mut cfg = load_config(root);
    let entry = cfg.games.entry(scan.storage_key.clone()).or_default();
    entry.seeded_defaults = true;
    let mut next_enabled = scan.enabled_ids.clone();
    if let Some(pos) = next_enabled.iter().position(|id| id == mod_id) {
        next_enabled.remove(pos);
        if !entry.disabled.iter().any(|id| id == mod_id) {
            entry.disabled.push(mod_id.to_owned());
        }
    } else {
        entry.disabled.retain(|id| id != mod_id);
        if scan.discovered.iter().any(|m| m.id == mod_id)
            && !next_enabled.iter().any(|id| id == mod_id)
        {
            next_enabled.push(mod_id.to_owned());
        }
    }
    entry.enabled = next_enabled.clone();
    let _ = save_config(root, &cfg);
    scan.conflicts = detect_mod_conflicts(&scan.discovered, &next_enabled);
    scan.enabled_ids = next_enabled;
    scan
}

pub fn move_mod(
    root: &Path,
    rom_path: &Path,
    fallback_hash: &str,
    mod_id: &str,
    delta: i32,
) -> WiiuModScanResult {
    let mut scan = scan_mods_for_game(root, rom_path, fallback_hash);
    let mut cfg = load_config(root);
    let entry = cfg.games.entry(scan.storage_key.clone()).or_default();
    let mut next_enabled = scan.enabled_ids.clone();
    if let Some(pos) = next_enabled.iter().position(|id| id == mod_id) {
        let target = if delta < 0 {
            pos.saturating_sub(1)
        } else {
            (pos + 1).min(next_enabled.len().saturating_sub(1))
        };
        if target != pos {
            next_enabled.swap(pos, target);
            entry.seeded_defaults = true;
            entry.enabled = next_enabled.clone();
            let _ = save_config(root, &cfg);
            scan.conflicts = detect_mod_conflicts(&scan.discovered, &next_enabled);
            scan.enabled_ids = next_enabled;
        }
    }
    scan
}

pub fn stage_and_arm_for_launch(
    root: &Path,
    rom_path: &Path,
    fallback_hash: &str,
    cache_root: &Path,
) -> Result<(MountedWiiuModsGuard, Vec<String>), String> {
    prune_stale_stage_dirs(cache_root);
    let scan = scan_mods_for_game(root, rom_path, fallback_hash);
    let by_id: BTreeMap<&str, &WiiuModEntry> =
        scan.discovered.iter().map(|m| (m.id.as_str(), m)).collect();
    let enabled_entries: Vec<WiiuModEntry> = scan
        .enabled_ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied().cloned())
        .collect();
    if enabled_entries.is_empty() {
        return Ok((
            MountedWiiuModsGuard {
                prev_env: std::env::var_os(ENV_WIIU_MOD_PATHS),
                had_env: std::env::var_os(ENV_WIIU_MOD_PATHS).is_some(),
                staged: StagedWiiuMods::default(),
            },
            Vec::new(),
        ));
    }
    let staged = stage_wiiu_mods(&scan.storage_key, &enabled_entries, cache_root)?;
    let encoded = encode_mod_paths_env(&staged.mount_paths);
    let prev_env = std::env::var_os(ENV_WIIU_MOD_PATHS);
    let had_env = prev_env.is_some();
    unsafe {
        if encoded.is_empty() {
            std::env::remove_var(ENV_WIIU_MOD_PATHS);
        } else {
            std::env::set_var(ENV_WIIU_MOD_PATHS, &encoded);
        }
    }
    let guard = MountedWiiuModsGuard {
        prev_env,
        had_env,
        staged,
    };
    Ok((guard, scan.enabled_ids))
}

pub fn build_ui_presentation(
    scan: &WiiuModScanResult,
    active_ids: &[String],
    english: bool,
) -> (Vec<WiiuModUiRow>, String, String, String) {
    let active_set: BTreeSet<&str> = active_ids.iter().map(String::as_str).collect();
    let enabled_pos: BTreeMap<&str, usize> = scan
        .enabled_ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i + 1))
        .collect();
    let mut shadowed_by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for conflict in &scan.conflicts {
        for sid in &conflict.shadowed_ids {
            shadowed_by
                .entry(sid.as_str())
                .or_default()
                .push(conflict.winner_name.as_str());
        }
    }

    let mut ordered: Vec<&WiiuModEntry> = Vec::with_capacity(scan.discovered.len());
    for id in &scan.enabled_ids {
        if let Some(m) = scan.discovered.iter().find(|d| d.id == *id) {
            ordered.push(m);
        }
    }
    for m in &scan.discovered {
        if !enabled_pos.contains_key(m.id.as_str()) {
            ordered.push(m);
        }
    }

    let rows = ordered
        .into_iter()
        .map(|m| {
            let pos = enabled_pos.get(m.id.as_str()).copied();
            let conflict_note = match shadowed_by.get(m.id.as_str()) {
                Some(winners) => {
                    let mut uniq: Vec<&str> = Vec::new();
                    for w in winners {
                        if !uniq.contains(w) {
                            uniq.push(w);
                        }
                    }
                    if english {
                        format!("Overridden on shared files by {}", uniq.join(", "))
                    } else {
                        format!("部分同名文件将被「{}」覆盖", uniq.join("、"))
                    }
                }
                None => String::new(),
            };
            WiiuModUiRow {
                id: m.id.clone(),
                name: m.name.clone(),
                format_badge: m.format.badge(english).to_owned(),
                summary: m.summary.clone(),
                path_hint: m
                    .source_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_owned(),
                enabled: pos.is_some(),
                external: m.external,
                active_now: active_set.contains(m.id.as_str()),
                priority_label: pos
                    .map(|p| {
                        if english {
                            format!("#{p}")
                        } else {
                            format!("第{p}位")
                        }
                    })
                    .unwrap_or_default(),
                conflict_note,
            }
        })
        .collect();

    let session_summary = if active_ids.is_empty() {
        String::new()
    } else if english {
        format!(
            "{} mod(s) mounted this session · Changes apply on restart",
            active_ids.len()
        )
    } else {
        format!(
            "当前会话已挂载 {} 个 Mod · 调整将于重启游戏后生效",
            active_ids.len()
        )
    };

    let conflict_summary = if let Some(first) = scan.conflicts.first() {
        if english {
            format!(
                "{} shared file(s) conflict (e.g. {} -> {} wins)",
                scan.conflicts.len(),
                first.relative_path,
                first.winner_name
            )
        } else {
            format!(
                "检测到 {} 处同名覆盖冲突（如 {} 将以「{}」为准）",
                scan.conflicts.len(),
                first.relative_path,
                first.winner_name
            )
        }
    } else {
        String::new()
    };

    let has_jpja = scan.discovered.iter().any(|m| {
        m.override_files
            .iter()
            .any(|p| p.to_ascii_lowercase().ends_with("bootup_jpja.pack"))
    });
    let jpja_hint = if has_jpja {
        if english {
            "JP-to-CN pack detected (Bootup_JPja.pack); works best when Console Language is Japanese"
        } else {
            "检测到日版汉化包（Bootup_JPja.pack），推荐系统语言保持 Japanese 以正常显示中文"
        }
        .to_owned()
    } else {
        String::new()
    };

    (rows, session_summary, conflict_summary, jpja_hint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn make_botw_fixture(dir: &Path) -> PathBuf {
        let bundle = dir.join("bundle");
        let code = bundle.join("code");
        let meta = bundle.join("meta");
        fs::create_dir_all(&code).unwrap();
        fs::create_dir_all(&meta).unwrap();
        fs::write(code.join("U-King.rpx"), b"RPX").unwrap();
        fs::write(
            meta.join("meta.xml"),
            "<menu><title_id type=\"hexBinary\" length=\"8\">00050000101C9300</title_id></menu>",
        )
        .unwrap();

        let mods = dir.join("mods");
        let chs = mods.join("汉化包/sdcafiine/00050000101c9300/content/Pack");
        fs::create_dir_all(&chs).unwrap();
        fs::write(chs.join("Bootup.pack"), b"chs-bootup").unwrap();
        fs::write(chs.join("Bootup_JPja.pack"), b"chs-jpja").unwrap();

        let opt = mods.join("Linkle 可选扩展/Crossbow (十字弩)/content/Model");
        fs::create_dir_all(&opt).unwrap();
        fs::write(opt.join("Bow.sbfres"), b"bow").unwrap();

        let linkle = mods.join("Linkle Mod (林可儿主体)/content/Pack");
        fs::create_dir_all(&linkle).unwrap();
        fs::write(linkle.join("Bootup.pack"), b"linkle-bootup").unwrap();

        code.join("U-King.rpx")
    }

    #[test]
    fn botw_defaults_order_translation_then_optional_then_core_and_persist_toggles() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app-root");
        let game = tmp.path().join("wiiu/gamehash");
        let rom = make_botw_fixture(&game);

        let scan = scan_mods_for_game(&root, &rom, "gamehash");
        assert_eq!(scan.storage_key, "00050000101c9300");
        assert_eq!(scan.discovered.len(), 3);
        assert_eq!(scan.enabled_ids.len(), 3);
        assert!(scan.enabled_ids[0].contains("汉化包"));
        assert!(scan.enabled_ids[1].contains("Linkle 可选扩展"));
        assert!(scan.enabled_ids[2].contains("Linkle Mod"));
        assert_eq!(scan.conflicts.len(), 1);
        assert_eq!(scan.conflicts[0].winner_name, "Linkle Mod (林可儿主体)");

        // Disabling a mod keeps it off across subsequent scans
        let opt_id = scan.enabled_ids[1].clone();
        let after_toggle = toggle_mod(&root, &rom, "gamehash", &opt_id);
        assert_eq!(after_toggle.enabled_ids.len(), 2);
        let rescan = scan_mods_for_game(&root, &rom, "gamehash");
        assert_eq!(rescan.enabled_ids, after_toggle.enabled_ids);

        // Moving 汉化包 after Linkle Mod flips Bootup.pack winner cleanly
        let chs_id = rescan.enabled_ids[0].clone();
        let moved = move_mod(&root, &rom, "gamehash", &chs_id, 1);
        assert_eq!(moved.conflicts[0].winner_name, "汉化包");

        let (rows, session_summary, conflict_summary, jpja_hint) =
            build_ui_presentation(&moved, &moved.enabled_ids, false);
        assert_eq!(rows.len(), 3);
        assert!(session_summary.contains("2"));
        assert!(!conflict_summary.is_empty());
        assert!(!jpja_hint.is_empty());
        assert!(rows.iter().filter(|r| r.enabled).all(|r| r.active_now));
        let linkle_row = rows
            .iter()
            .find(|r| r.name == "Linkle Mod (林可儿主体)")
            .unwrap();
        assert!(!linkle_row.id.is_empty());
        assert!(!linkle_row.format_badge.is_empty());
        assert!(!linkle_row.summary.is_empty());
        assert_eq!(linkle_row.path_hint, "Linkle Mod (林可儿主体)");
        assert!(!linkle_row.external);
        assert!(!linkle_row.priority_label.is_empty());
        assert!(!linkle_row.conflict_note.is_empty());
    }

    #[test]
    fn launch_staging_arms_env_and_cleans_up_on_drop() {
        let _lock = ENV_TEST_LOCK.lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app-root");
        let cache = tmp.path().join("cache");
        let game = tmp.path().join("wiiu/gamehash");
        let rom = make_botw_fixture(&game);

        let stage_base = cache.join("wiiu-mods-stage");
        let (guard, active) = stage_and_arm_for_launch(&root, &rom, "gamehash", &cache).unwrap();
        assert_eq!(active.len(), 3);
        let env_val = std::env::var(ENV_WIIU_MOD_PATHS).unwrap();
        let lines: Vec<&str> = env_val.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(fs::read_dir(&stage_base).unwrap().count(), 1);

        drop(guard);
        assert!(std::env::var_os(ENV_WIIU_MOD_PATHS).is_none());
        assert_eq!(fs::read_dir(&stage_base).unwrap().count(), 0);
    }
}
