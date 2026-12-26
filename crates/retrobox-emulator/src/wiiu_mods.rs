//! Wii U 汉化包 / Mod 按需发现、冲突检测与零拷贝暂存挂载。
//!
//! 支持以下 4 种常见目录/归档形态：
//! - 标准 Cemu Graphic Pack / BCML 包（含 `rules.txt`）
//! - SDCafiine 目录（`sdcafiine/<16位TID>/[子Mod]/content|aoc|code`）
//! - 裸覆盖目录（游戏合集目录内含 `content/` 或 `aoc/` 的汉化/Mod 目录）
//! - 包含上述结构的 `.zip` 归档（启动时按需缓存解压）
//!
//! 设计原则：永不修改用户原始游戏镜像或 Mod 源文件；启动时仅针对本次启用的
//! Mod 生成轻量 `rules.txt` + 符号链接目录，通过 `RETROBOX_WIIU_MOD_PATHS` 透传给
//! `cemu_libretro`（`cemu-libretro-06-runtime-mods.patch`）在本次会话内自动激活。

use retrobox_domain::platform as platforms;
use retrobox_domain::save::{extract_title_id_hint, normalize_wiiu_title_id, wiiu_base_title_id};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

/// 传递给 `cemu_libretro` 核心子进程的运行时 Mod 路径列表环境变量（每行一个含 `rules.txt` 的目录）。
pub const ENV_WIIU_MOD_PATHS: &str = "RETROBOX_WIIU_MOD_PATHS";

/// Mod/汉化包识别形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WiiuModFormat {
    /// 标准 Cemu Graphic Pack（自带 `rules.txt`）。
    GraphicPack,
    /// SDCafiine 目录结构（`sdcafiine/<tid>/...`）。
    Sdcafiine,
    /// 裸覆盖目录（直接包含 `content/`、`aoc/` 或 `code/`）。
    BareOverride,
    /// 包含上述任一形态的 `.zip` 归档。
    ZipArchive,
}

impl WiiuModFormat {
    pub fn badge(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::GraphicPack, _) => "GraphicPack",
            (Self::Sdcafiine, _) => "SDCafiine",
            (Self::BareOverride, true) => "Override",
            (Self::BareOverride, false) => "覆盖包",
            (Self::ZipArchive, _) => "ZIP",
        }
    }
}

/// 单个被发现的 Wii U 汉化包 / Mod 条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WiiuModEntry {
    /// 稳定标识（用于 `AppPrefs` 持久化与排序）。
    pub id: String,
    /// 面向用户展示的名称。
    pub name: String,
    /// 源路径（Mod 目录或 `.zip` 文件）。
    pub source_path: PathBuf,
    /// 形态分类。
    pub format: WiiuModFormat,
    /// 是否由用户手动添加到 `extra_paths`。
    pub external: bool,
    /// 包内显式声明的 16 位小写基础 Title ID（若来自 `sdcafiine/<tid>` 或 `rules.txt`）。
    pub declared_title_id: Option<String>,
    /// 覆盖文件总数（`content/`、`aoc/`、`code/` 下的常规文件数）。
    pub file_count: usize,
    /// 规范化后的相对覆盖路径列表（如 `content/Pack/Bootup_JPja.pack`），用于冲突检测。
    pub override_files: Vec<String>,
    /// 简短内容摘要（如 `content · 4 files`）。
    pub summary: String,
    /// 是否覆盖了日版语言资源（如 `Bootup_JPja.pack` / `Font_jp.sbfarc`）。
    pub touches_jpja: bool,
}

/// 同名覆盖文件冲突项（排在后面的 Mod 拥有更高 `fsPriority`，将覆盖前者）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WiiuModConflict {
    pub relative_path: String,
    pub winner_name: String,
    pub shadowed_names: Vec<String>,
    pub shadowed_ids: Vec<String>,
}

/// 启动期暂存结果（包含传递给 Cemu 的目录列表与可清理的临时根目录）。
#[derive(Clone, Debug, Default)]
pub struct StagedWiiuMods {
    pub mount_paths: Vec<PathBuf>,
    pub stage_root: Option<PathBuf>,
}

impl StagedWiiuMods {
    pub fn cleanup(&self) {
        if let Some(root) = &self.stage_root {
            let _ = fs::remove_dir_all(root);
        }
    }
}

const SKIP_DIR_NAMES: &[&str] = &[
    "mlc01",
    "graphicpacks",
    "customgraphicpacks",
    "shadercache",
    "dump",
    "logs",
    "__macosx",
    ".git",
];

const GENERIC_FOLDER_NAMES: &[&str] = &[
    "sdcafiine",
    "release",
    "patch",
    "patches",
    "mod",
    "mods",
    "files",
    "override",
    "content",
    "aoc",
    "code",
];

/// 解析 Wii U 游戏 ROM 对应的 16 位小写基础 Title ID（`00050000xxxxxxxx`）。
pub fn resolve_game_base_title_id(path: &Path) -> Option<String> {
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
    {
        if let (Some(tid), _) = platforms::resolve_wiiu_nus_info(path) {
            if let Some(base) = wiiu_base_title_id(&tid) {
                return Some(base);
            }
        }
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext == "rpx"
        && path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("code"))
    {
        if let Some(root) = path.parent().and_then(|p| p.parent()) {
            if let (Some(tid), _) = platforms::resolve_wiiu_loadiine_info(root) {
                if let Some(base) = wiiu_base_title_id(&tid) {
                    return Some(base);
                }
            }
        }
    } else if ext == "wua" {
        let titles = platforms::list_wua_titles(path);
        if let Some((tid, _)) = titles
            .iter()
            .find(|(tid, _)| tid.starts_with("00050000"))
            .or_else(|| titles.first())
        {
            if let Some(base) = wiiu_base_title_id(tid) {
                return Some(base);
            }
        }
    }
    for name in std::iter::once(path.file_name())
        .chain((0..3).scan(path.parent(), |cur, _| {
            let next = (*cur)?;
            *cur = next.parent();
            Some(next.file_name())
        }))
        .flatten()
        .filter_map(|s| s.to_str())
    {
        if let Some(tid) = extract_title_id_hint("wiiu", name).and_then(|t| wiiu_base_title_id(&t))
        {
            return Some(tid);
        }
    }
    None
}

/// 计算游戏所属的合集根目录以及是否允许把同级裸 `content/` 目录归属给当前游戏。
fn game_wrapper_root(rom_path: &Path) -> (Option<PathBuf>, bool) {
    let title_root = if rom_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("rpx"))
        && rom_path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("code"))
    {
        rom_path.parent().and_then(|p| p.parent())
    } else if rom_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
    {
        rom_path.parent()
    } else {
        None
    };

    if let Some(tr) = title_root {
        let wrapper = tr.parent().map(Path::to_path_buf);
        let dedicated = wrapper
            .as_deref()
            .is_some_and(|w| !dir_has_multiple_base_games(w));
        (wrapper, dedicated)
    } else {
        let wrapper = rom_path.parent().map(Path::to_path_buf);
        let dedicated = wrapper
            .as_deref()
            .is_some_and(|w| !dir_has_multiple_base_games(w));
        (wrapper, dedicated)
    }
}

/// 检测目录一层内是否并排存放了多个不同的 Wii U 基础游戏（若是平铺目录则避免裸 `content/` 误归属）。
fn dir_has_multiple_base_games(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    let mut base_tids: HashSet<String> = HashSet::new();
    let mut rom_file_count = 0usize;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if matches!(ext.as_str(), "wua" | "wud" | "wux" | "iso") {
                rom_file_count += 1;
                if let Some(tid) = resolve_game_base_title_id(&path) {
                    base_tids.insert(tid);
                }
            }
        } else if path.is_dir() {
            let tmd = path.join("title.tmd");
            if tmd.is_file() {
                if let (Some(tid), _) = platforms::resolve_wiiu_nus_info(&tmd) {
                    if tid.starts_with("00050000") {
                        base_tids.insert(tid);
                    }
                }
            } else if is_loadiine_title_dir(&path) {
                if let (Some(tid), _) = platforms::resolve_wiiu_loadiine_info(&path) {
                    if tid.starts_with("00050000") {
                        base_tids.insert(tid);
                    }
                }
            }
        }
        if base_tids.len() > 1 || rom_file_count > 1 {
            return true;
        }
    }
    false
}

/// 发现指定 Wii U 游戏的所有可用汉化包 / Mod（含游戏同级自动发现 + 用户外部路径）。
///
/// 建议在后台线程调用；对同一路径做去重，并按稳定顺序排序。
pub fn discover_wiiu_mods(rom_path: &Path, extra_paths: &[PathBuf]) -> Vec<WiiuModEntry> {
    let want_base_tid = resolve_game_base_title_id(rom_path);
    let (wrapper_root, allow_bare_in_wrapper) = game_wrapper_root(rom_path);

    let mut found: Vec<WiiuModEntry> = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut zip_budget = 24usize;

    if let Some(wrapper) = wrapper_root.as_deref() {
        scan_dir_for_mods(
            wrapper,
            wrapper,
            0,
            6,
            want_base_tid.as_deref(),
            allow_bare_in_wrapper,
            false,
            &mut zip_budget,
            &mut seen_paths,
            &mut found,
        );
    }

    for extra in extra_paths {
        if !extra.exists() {
            continue;
        }
        if extra.is_file() {
            if is_zip_file(extra) {
                if let Some(entry) =
                    inspect_zip_mod(extra, extra.parent(), want_base_tid.as_deref(), true, true)
                {
                    push_unique_mod(entry, &mut seen_paths, &mut found);
                }
            }
        } else if extra.is_dir() {
            // 用户显式指定的外部目录：若本身就是单个 Mod 目录则直接识别，否则向下扫描。
            if let Some(entry) = inspect_direct_mod_dir(
                extra,
                extra.parent().unwrap_or(extra),
                want_base_tid.as_deref(),
                true,
                true,
            ) {
                push_unique_mod(entry, &mut seen_paths, &mut found);
            } else {
                scan_dir_for_mods(
                    extra,
                    extra,
                    0,
                    5,
                    want_base_tid.as_deref(),
                    true,
                    true,
                    &mut zip_budget,
                    &mut seen_paths,
                    &mut found,
                );
            }
        }
    }

    found.sort_by(|a, b| {
        a.external
            .cmp(&b.external)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    found
}

/// 按用户持久化配置（或首次默认规则）计算当前游戏应启用的 Mod ID 列表（有序，靠后优先级更高）。
///
/// 规则：
/// - `saved_enabled == Some(list)`：严格遵循用户配置，过滤掉磁盘上已不存在的 ID；
/// - `saved_enabled == None`（首次尚未配置过）：若发现**唯一 1 个**汉化包/Mod，默认开启；否则默认关闭。
pub fn resolve_effective_enabled(
    discovered: &[WiiuModEntry],
    saved_enabled: Option<&[String]>,
) -> Vec<String> {
    if let Some(saved) = saved_enabled {
        let valid: HashSet<&str> = discovered.iter().map(|m| m.id.as_str()).collect();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for id in saved {
            if valid.contains(id.as_str()) && seen.insert(id.as_str()) {
                out.push(id.clone());
            }
        }
        return out;
    }
    if discovered.len() == 1 {
        return vec![discovered[0].id.clone()];
    }
    Vec::new()
}

/// 检测当前已启用 Mod 列表中的同名覆盖文件冲突。
///
/// `enabled_ids` 按生效顺序排列（索引越大 `fsPriority` 越高，最终生效）。
pub fn detect_mod_conflicts(
    discovered: &[WiiuModEntry],
    enabled_ids: &[String],
) -> Vec<WiiuModConflict> {
    let by_id: BTreeMap<&str, &WiiuModEntry> =
        discovered.iter().map(|m| (m.id.as_str(), m)).collect();
    let mut owners: BTreeMap<String, (&str, Vec<&WiiuModEntry>)> = BTreeMap::new();
    for id in enabled_ids {
        let Some(entry) = by_id.get(id.as_str()) else {
            continue;
        };
        for rel in &entry.override_files {
            let key = rel.to_ascii_lowercase();
            let entries = &mut owners.entry(key).or_insert_with(|| (rel, Vec::new())).1;
            if entries.last().is_none_or(|last| last.id != entry.id) {
                entries.push(entry);
            }
        }
    }

    let mut conflicts = Vec::new();
    for (_, (display_rel, mut names)) in owners {
        if names.len() >= 2 {
            let winner_name = names.pop().unwrap().name.clone();
            conflicts.push(WiiuModConflict {
                relative_path: display_rel.to_owned(),
                winner_name,
                shadowed_ids: names.iter().map(|m| m.id.clone()).collect(),
                shadowed_names: names.iter().map(|m| m.name.clone()).collect(),
            });
        }
    }
    conflicts
}

/// 将本次启用的 Mod 列表暂存为 Cemu `GraphicPack2::LoadGraphicPack` 可直接加载的目录列表。
///
/// - 标准 `GraphicPack` 目录直接透传，不复制不建软链；
/// - `Sdcafiine` / `BareOverride` 在 `stage_root` 下生成轻量 `rules.txt` + 指向 `content/`、`aoc/`、`code/` 的符号链接；
/// - `ZipArchive` 按需解压至持久化缓存目录（路径+大小+mtime 哈希去重），再按内容类型透传或生成 `rules.txt` + 软链。
pub fn stage_wiiu_mods(
    base_title_id: &str,
    enabled_mods: &[WiiuModEntry],
    cache_root: &Path,
) -> Result<StagedWiiuMods, String> {
    if enabled_mods.is_empty() {
        return Ok(StagedWiiuMods::default());
    }
    let tid_upper = normalize_wiiu_title_id(base_title_id)
        .unwrap_or_else(|| base_title_id.to_owned())
        .to_ascii_uppercase();

    let needs_stage_dir = enabled_mods
        .iter()
        .any(|m| m.format != WiiuModFormat::GraphicPack);
    let stage_root = if needs_stage_dir {
        let base = cache_root.join("wiiu-mods-stage");
        fs::create_dir_all(&base).map_err(|e| format!("create mod stage dir: {e}"))?;
        Some(
            tempfile::Builder::new()
                .prefix("s-")
                .tempdir_in(base)
                .map_err(|e| format!("create private mod stage: {e}"))?,
        )
    } else {
        None
    };

    let mut mount_paths = Vec::with_capacity(enabled_mods.len());
    for (idx, entry) in enabled_mods.iter().enumerate() {
        let fs_priority = 200 + (idx as i32) * 10;
        match entry.format {
            WiiuModFormat::GraphicPack => {
                if entry.source_path.join("rules.txt").is_file() {
                    mount_paths.push(entry.source_path.clone());
                } else {
                    return Err(format!(
                        "missing rules.txt in {}",
                        entry.source_path.display()
                    ));
                }
            }
            WiiuModFormat::Sdcafiine | WiiuModFormat::BareOverride => {
                let root = stage_root.as_ref().expect("stage_root created").path();
                let staged = stage_override_dir(
                    root,
                    idx,
                    &tid_upper,
                    &entry.name,
                    &entry.source_path,
                    fs_priority,
                )?;
                mount_paths.push(staged);
            }
            WiiuModFormat::ZipArchive => {
                let extracted_root =
                    extract_zip_mod_cached(&entry.source_path, cache_root, &tid_upper)?;
                if extracted_root.join("rules.txt").is_file() {
                    mount_paths.push(extracted_root);
                } else {
                    let root = stage_root.as_ref().expect("stage_root created").path();
                    let staged = stage_override_dir(
                        root,
                        idx,
                        &tid_upper,
                        &entry.name,
                        &extracted_root,
                        fs_priority,
                    )?;
                    mount_paths.push(staged);
                }
            }
        }
    }

    if mount_paths
        .iter()
        .any(|p| p.to_str().is_none_or(|name| name.contains(['\r', '\n'])))
    {
        return Err("mod path cannot be encoded for Cemu".to_owned());
    }
    Ok(StagedWiiuMods {
        mount_paths,
        stage_root: stage_root.map(tempfile::TempDir::keep),
    })
}

/// 清理上次异常退出可能遗留的过期临时暂存目录。
pub fn prune_stale_stage_dirs(cache_root: &Path) {
    let base = cache_root.join("wiiu-mods-stage");
    let Ok(rd) = fs::read_dir(&base) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in rd.flatten() {
        let p = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let age = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .unwrap_or_default();
        if age.as_secs() > 3600 {
            let _ = fs::remove_dir_all(&p);
        }
    }
}

/// 构造 `RETROBOX_WIIU_MOD_PATHS` 环境变量值。
pub fn encode_mod_paths_env(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n")
}

fn stage_override_dir(
    stage_root: &Path,
    idx: usize,
    tid_upper: &str,
    mod_name: &str,
    source_dir: &Path,
    fs_priority: i32,
) -> Result<PathBuf, String> {
    let hash = fnv1a_64(source_dir.to_string_lossy().as_bytes());
    let pack_dir = stage_root.join(format!("{idx:02}_{hash:016x}"));
    fs::create_dir_all(&pack_dir).map_err(|e| format!("create pack stage dir: {e}"))?;

    let safe_name = sanitize_ini_value(mod_name);
    let rules = format!(
        "[Definition]\n\
         titleIds = {tid_upper}\n\
         name = {safe_name}\n\
         path = \"RetroBox/Mods/{safe_name}\"\n\
         description = RetroBox on-demand Wii U mod\n\
         fsPriority = {fs_priority}\n\
         version = 7\n"
    );
    fs::write(pack_dir.join("rules.txt"), rules)
        .map_err(|e| format!("write staged rules.txt: {e}"))?;

    for sub in ["content", "aoc", "code"] {
        if let Some(src_sub) = find_child_dir_ci(source_dir, sub) {
            let dst_sub = pack_dir.join(sub);
            link_or_copy_dir(&src_sub, &dst_sub)
                .map_err(|e| format!("link mod subdir {sub}: {e}"))?;
        }
    }

    Ok(pack_dir)
}

fn sanitize_ini_value(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '\r' | '\n' | '"' | '/' | '\\' => ' ',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Wii U Mod".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(unix)]
fn link_or_copy_dir(src: &Path, dst: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(src, dst)
}

#[cfg(windows)]
fn link_or_copy_dir(src: &Path, dst: &Path) -> io::Result<()> {
    if std::os::windows::fs::symlink_dir(src, dst).is_ok() {
        return Ok(());
    }
    copy_dir_recursive(src, dst)
}

#[cfg(not(any(unix, windows)))]
fn link_or_copy_dir(src: &Path, dst: &Path) -> io::Result<()> {
    copy_dir_recursive(src, dst)
}

#[allow(dead_code)]
fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if is_ignored_file_name(&name.to_string_lossy()) {
            continue;
        }
        let src_p = entry.path();
        let dst_p = dst.join(&name);
        if src_p.is_symlink() {
            continue;
        }
        if src_p.is_dir() {
            copy_dir_recursive(&src_p, &dst_p)?;
        } else if src_p.is_file() {
            if fs::hard_link(&src_p, &dst_p).is_err() {
                fs::copy(&src_p, &dst_p)?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn scan_dir_for_mods(
    dir: &Path,
    anchor_root: &Path,
    depth: usize,
    max_depth: usize,
    want_base_tid: Option<&str>,
    allow_bare: bool,
    external: bool,
    zip_budget: &mut usize,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<WiiuModEntry>,
) {
    if depth > max_depth {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();

    for path in entries {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') || path.is_symlink() {
            continue;
        }
        if path.is_file() {
            if is_zip_file(&path) && *zip_budget > 0 {
                *zip_budget -= 1;
                if let Some(entry) = inspect_zip_mod(
                    &path,
                    Some(anchor_root),
                    want_base_tid,
                    allow_bare,
                    external,
                ) {
                    push_unique_mod(entry, seen_paths, out);
                }
            }
            continue;
        }
        if !path.is_dir() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if SKIP_DIR_NAMES.contains(&lower.as_str()) {
            continue;
        }
        // 跳过 WUP 加密游戏/升级/DLC 目录与 Loadiine 本体目录
        if is_wup_title_dir(&path) || is_loadiine_title_dir(&path) {
            continue;
        }
        // 1. SDCafiine 根目录
        if lower == "sdcafiine" {
            scan_sdcafiine_root(&path, anchor_root, want_base_tid, external, seen_paths, out);
            continue;
        }
        // 2. 标准 Cemu Graphic Pack（含 rules.txt）
        if path.join("rules.txt").is_file() {
            if let Some(entry) =
                inspect_graphic_pack_dir(&path, anchor_root, want_base_tid, external)
            {
                push_unique_mod(entry, seen_paths, out);
            }
            continue;
        }
        // 3. 裸覆盖目录（直接包含 content/ 或 aoc/，且非游戏本体）
        if allow_bare && has_override_subdir(&path) {
            if let Some(entry) = inspect_bare_override_dir(&path, anchor_root, external) {
                push_unique_mod(entry, seen_paths, out);
                continue;
            }
        }
        // 继续向下递归
        scan_dir_for_mods(
            &path,
            anchor_root,
            depth + 1,
            max_depth,
            want_base_tid,
            allow_bare,
            external,
            zip_budget,
            seen_paths,
            out,
        );
    }
}

fn inspect_direct_mod_dir(
    dir: &Path,
    anchor_root: &Path,
    want_base_tid: Option<&str>,
    allow_bare: bool,
    external: bool,
) -> Option<WiiuModEntry> {
    if is_wup_title_dir(dir) || is_loadiine_title_dir(dir) {
        return None;
    }
    if dir.join("rules.txt").is_file() {
        return inspect_graphic_pack_dir(dir, anchor_root, want_base_tid, external);
    }
    if allow_bare && has_override_subdir(dir) {
        return inspect_bare_override_dir(dir, anchor_root, external);
    }
    None
}

fn scan_sdcafiine_root(
    sdcafiine_dir: &Path,
    anchor_root: &Path,
    want_base_tid: Option<&str>,
    external: bool,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<WiiuModEntry>,
) {
    let Ok(rd) = fs::read_dir(sdcafiine_dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    children.sort();

    for tid_dir in children {
        if !tid_dir.is_dir() {
            continue;
        }
        let Some(tid_name) = tid_dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(norm_tid) = normalize_wiiu_title_id(tid_name) else {
            continue;
        };
        let Some(base_tid) = wiiu_base_title_id(&norm_tid) else {
            continue;
        };
        if let Some(want) = want_base_tid {
            if base_tid != want {
                continue;
            }
        }

        if has_override_subdir(&tid_dir) {
            // SDCafiine 单包布局：sdcafiine/<tid>/content/...
            let (files, sections) = collect_override_files(&tid_dir);
            if files.is_empty() {
                continue;
            }
            let name = derive_display_name(&tid_dir, anchor_root);
            let touches_jpja = files_touch_jpja(&files);
            let summary = format_summary(&sections, files.len(), false);
            push_unique_mod(
                WiiuModEntry {
                    id: stable_mod_id(&tid_dir, anchor_root, external),
                    name,
                    source_path: tid_dir,
                    format: WiiuModFormat::Sdcafiine,
                    external,
                    declared_title_id: Some(base_tid),
                    file_count: files.len(),
                    override_files: files,
                    summary,
                    touches_jpja,
                },
                seen_paths,
                out,
            );
        } else {
            // SDCafiine v1.4 多包布局：sdcafiine/<tid>/<modpack>/content/...
            let Ok(sub_rd) = fs::read_dir(&tid_dir) else {
                continue;
            };
            let mut sub_dirs: Vec<PathBuf> = sub_rd.flatten().map(|e| e.path()).collect();
            sub_dirs.sort();
            for sub in sub_dirs {
                if !sub.is_dir() || !has_override_subdir(&sub) {
                    continue;
                }
                let (files, sections) = collect_override_files(&sub);
                if files.is_empty() {
                    continue;
                }
                let name = sub
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| derive_display_name(&sub, anchor_root));
                let touches_jpja = files_touch_jpja(&files);
                let summary = format_summary(&sections, files.len(), false);
                push_unique_mod(
                    WiiuModEntry {
                        id: stable_mod_id(&sub, anchor_root, external),
                        name,
                        source_path: sub,
                        format: WiiuModFormat::Sdcafiine,
                        external,
                        declared_title_id: Some(base_tid.clone()),
                        file_count: files.len(),
                        override_files: files,
                        summary,
                        touches_jpja,
                    },
                    seen_paths,
                    out,
                );
            }
        }
    }
}

const MAX_RULES_BYTES: u64 = 1024 * 1024;
const MAX_ZIP_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ZIP_FILES: usize = 65_536;

fn read_rules(reader: impl Read) -> Option<String> {
    let mut text = String::new();
    reader
        .take(MAX_RULES_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_RULES_BYTES).then_some(text)
}

fn inspect_graphic_pack_dir(
    dir: &Path,
    anchor_root: &Path,
    want_base_tid: Option<&str>,
    external: bool,
) -> Option<WiiuModEntry> {
    let rules_text = read_rules(fs::File::open(dir.join("rules.txt")).ok()?)?;
    let meta = parse_rules_txt_definition(&rules_text);

    if let Some(want) = want_base_tid {
        if !meta.base_title_ids.is_empty() && !meta.base_title_ids.iter().any(|t| t == want) {
            return None;
        }
    }

    let (files, sections) = collect_override_files(dir);
    let name = meta
        .name
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| derive_display_name(dir, anchor_root));
    let touches_jpja = files_touch_jpja(&files);
    let summary = format_summary(&sections, files.len(), true);
    let declared_title_id = want_base_tid
        .and_then(|w| {
            meta.base_title_ids
                .iter()
                .find(|t| t.as_str() == w)
                .cloned()
        })
        .or_else(|| meta.base_title_ids.first().cloned());

    Some(WiiuModEntry {
        id: stable_mod_id(dir, anchor_root, external),
        name,
        source_path: dir.to_path_buf(),
        format: WiiuModFormat::GraphicPack,
        external,
        declared_title_id,
        file_count: files.len(),
        override_files: files,
        summary,
        touches_jpja,
    })
}

fn inspect_bare_override_dir(
    dir: &Path,
    anchor_root: &Path,
    external: bool,
) -> Option<WiiuModEntry> {
    let (files, sections) = collect_override_files(dir);
    if files.is_empty() {
        return None;
    }
    let name = derive_display_name(dir, anchor_root);
    let touches_jpja = files_touch_jpja(&files);
    let summary = format_summary(&sections, files.len(), false);

    Some(WiiuModEntry {
        id: stable_mod_id(dir, anchor_root, external),
        name,
        source_path: dir.to_path_buf(),
        format: WiiuModFormat::BareOverride,
        external,
        declared_title_id: None,
        file_count: files.len(),
        override_files: files,
        summary,
        touches_jpja,
    })
}

struct RulesMeta {
    name: Option<String>,
    base_title_ids: Vec<String>,
}

fn parse_rules_txt_definition(text: &str) -> RulesMeta {
    let mut in_def = false;
    let mut name = None;
    let mut base_title_ids = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let sec = line[1..line.len() - 1].trim();
            if sec.eq_ignore_ascii_case("Definition") {
                in_def = true;
            } else if in_def {
                break;
            }
            continue;
        }
        if !in_def {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim().trim_matches('"');
        if key.eq_ignore_ascii_case("name") {
            name = Some(val.to_owned());
        } else if key.eq_ignore_ascii_case("titleIds") {
            for token in val.split([',', ';', ' ']) {
                let cleaned: String = token.chars().filter(|c| c.is_ascii_hexdigit()).collect();
                if let Some(base) =
                    normalize_wiiu_title_id(&cleaned).and_then(|n| wiiu_base_title_id(&n))
                {
                    if !base_title_ids.contains(&base) {
                        base_title_ids.push(base);
                    }
                }
            }
        }
    }
    RulesMeta {
        name,
        base_title_ids,
    }
}

fn inspect_zip_mod(
    zip_path: &Path,
    anchor_root: Option<&Path>,
    want_base_tid: Option<&str>,
    allow_bare: bool,
    external: bool,
) -> Option<WiiuModEntry> {
    // 跳过大于 512 MiB 的压缩包（大概率为整盘镜像而非汉化/Mod 包）
    let file_len = fs::metadata(zip_path).ok()?.len();
    if file_len == 0 || file_len > 512 * 1024 * 1024 {
        return None;
    }
    let file = fs::File::open(zip_path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;

    let mut has_tmd = false;
    let mut has_rpx = false;
    let mut rules_entry_name: Option<String> = None;
    let mut sdcafiine_tid: Option<String> = None;
    let mut override_files: Vec<String> = Vec::new();
    let mut sections: BTreeSet<&'static str> = BTreeSet::new();

    if archive.len() > MAX_ZIP_FILES {
        return None;
    }
    let count = archive.len();
    let mut budget = MAX_ZIP_BYTES;
    for i in 0..count {
        let Ok(entry) = archive.by_index_raw(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        budget = budget.checked_sub(entry.size())?;
        let raw_name = entry.name().replace('\\', "/");
        let parts: Vec<&str> = raw_name
            .split('/')
            .filter(|p| !p.is_empty() && *p != ".")
            .collect();
        if parts.is_empty()
            || parts
                .iter()
                .any(|p| p.eq_ignore_ascii_case("__MACOSX") || p.starts_with('.'))
        {
            continue;
        }
        let fname = parts[parts.len() - 1];
        if fname.eq_ignore_ascii_case("title.tmd") {
            has_tmd = true;
            break;
        }
        if fname.to_ascii_lowercase().ends_with(".rpx")
            && parts.len() >= 2
            && parts[parts.len() - 2].eq_ignore_ascii_case("code")
        {
            has_rpx = true;
            break;
        }
        if fname.eq_ignore_ascii_case("rules.txt") && rules_entry_name.is_none() {
            rules_entry_name = Some(entry.name().to_owned());
        }
        // 查找 sdcafiine/<tid>/
        for w in parts.windows(2) {
            if w[0].eq_ignore_ascii_case("sdcafiine") {
                if let Some(base) =
                    normalize_wiiu_title_id(w[1]).and_then(|n| wiiu_base_title_id(&n))
                {
                    sdcafiine_tid = Some(base);
                }
            }
        }
        // 记录 content/ / aoc/ / code/ 相对路径
        if let Some(idx) = parts.iter().position(|p| {
            p.eq_ignore_ascii_case("content")
                || p.eq_ignore_ascii_case("aoc")
                || p.eq_ignore_ascii_case("code")
        }) {
            let sec = if parts[idx].eq_ignore_ascii_case("content") {
                "content"
            } else if parts[idx].eq_ignore_ascii_case("aoc") {
                "aoc"
            } else {
                "code"
            };
            sections.insert(sec);
            let rel = format!("{}/{}", sec, parts[idx + 1..].join("/"));
            override_files.push(rel);
        }
    }

    if has_tmd || has_rpx {
        return None;
    }

    let mut display_name = zip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Wii U Mod")
        .to_owned();
    let mut declared_tid = sdcafiine_tid.clone();
    let has_rules = rules_entry_name.is_some();

    if let Some(rules_name) = rules_entry_name {
        {
            let buf = read_rules(archive.by_name(&rules_name).ok()?)?;
            let meta = parse_rules_txt_definition(&buf);
            if let Some(want) = want_base_tid {
                if !meta.base_title_ids.is_empty() && !meta.base_title_ids.iter().any(|t| t == want)
                {
                    return None;
                }
            }
            if let Some(n) = meta.name.filter(|s| !s.is_empty()) {
                display_name = n;
            }
            if declared_tid.is_none() {
                declared_tid = want_base_tid
                    .and_then(|w| {
                        meta.base_title_ids
                            .iter()
                            .find(|t| t.as_str() == w)
                            .cloned()
                    })
                    .or_else(|| meta.base_title_ids.first().cloned());
            }
        }
    } else if let Some(tid) = &sdcafiine_tid {
        if let Some(want) = want_base_tid {
            if tid != want {
                return None;
            }
        }
    } else if !allow_bare || override_files.is_empty() {
        return None;
    }

    if !has_rules && override_files.is_empty() {
        return None;
    }

    override_files.sort();
    override_files.dedup();
    let touches_jpja = files_touch_jpja(&override_files);
    let sec_vec: Vec<&'static str> = sections.into_iter().collect();
    let summary = format_summary(&sec_vec, override_files.len(), has_rules);
    let anchor = anchor_root.unwrap_or_else(|| zip_path.parent().unwrap_or(zip_path));

    Some(WiiuModEntry {
        id: stable_mod_id(zip_path, anchor, external),
        name: display_name,
        source_path: zip_path.to_path_buf(),
        format: WiiuModFormat::ZipArchive,
        external,
        declared_title_id: declared_tid,
        file_count: override_files.len(),
        override_files,
        summary,
        touches_jpja,
    })
}

fn extract_zip_mod_cached(
    zip_path: &Path,
    cache_root: &Path,
    want_tid_upper: &str,
) -> Result<PathBuf, String> {
    let meta = fs::metadata(zip_path).map_err(|e| format!("stat zip mod: {e}"))?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key_str = format!("{}|{}|{}", zip_path.to_string_lossy(), meta.len(), mtime);
    let hash = fnv1a_64(key_str.as_bytes());
    let dest = cache_root
        .join("wiiu-mod-zips")
        .join(format!("{hash:016x}"));
    let marker = dest.join(".retrobox-ready");

    if !marker.is_file() {
        // Only publish a complete extraction. Two launches can race without
        // either deleting files already in use by the other Cemu process.
        let base = cache_root.join("wiiu-mod-zips");
        fs::create_dir_all(&base).map_err(|e| format!("create zip mod cache: {e}"))?;
        let temp =
            tempfile::tempdir_in(&base).map_err(|e| format!("create private mod cache: {e}"))?;
        let file = fs::File::open(zip_path).map_err(|e| format!("open zip mod: {e}"))?;
        let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("read zip mod: {e}"))?;
        if archive.len() > MAX_ZIP_FILES {
            return Err("too many mod files".into());
        }
        let mut budget = MAX_ZIP_BYTES;
        for i in 0..archive.len() {
            let entry = archive.by_index(i).map_err(|e| format!("zip entry: {e}"))?;
            let Some(rel) = safe_zip_rel_path(entry.name()) else {
                continue;
            };
            if rel.components().any(|c| {
                c.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case("__MACOSX")
            }) {
                continue;
            }
            if rel
                .components()
                .next()
                .is_some_and(|c| c.as_os_str().eq_ignore_ascii_case(".retrobox-ready"))
            {
                return Err("reserved mod cache path".into());
            }
            let out_path = temp.path().join(&rel);
            if entry.is_dir() {
                fs::create_dir_all(&out_path).map_err(|e| format!("mkdir zip entry: {e}"))?;
            } else {
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent).map_err(|e| format!("mkdir zip parent: {e}"))?;
                }
                let mut out_file =
                    fs::File::create_new(&out_path).map_err(|e| format!("create zip file: {e}"))?;
                let size = entry.size();
                budget = budget
                    .checked_sub(size)
                    .ok_or("mod archive exceeds extraction limit")?;
                let copied = io::copy(&mut entry.take(size + 1), &mut out_file)
                    .map_err(|e| format!("extract zip file: {e}"))?;
                if copied != size {
                    return Err("invalid mod file size".into());
                }
            }
        }
        fs::write(temp.path().join(".retrobox-ready"), b"ok")
            .map_err(|e| format!("write zip marker: {e}"))?;
        if let Err(error) = fs::rename(temp.path(), &dest) {
            if !marker.is_file() {
                return Err(format!("publish mod cache: {error}"));
            }
        }
    }

    let want_lower = want_tid_upper.to_ascii_lowercase();
    find_extracted_mod_root(&dest, &want_lower)
        .ok_or_else(|| format!("no valid Wii U mod layout inside {}", zip_path.display()))
}

fn find_extracted_mod_root(dir: &Path, want_tid_lower: &str) -> Option<PathBuf> {
    if dir.join("rules.txt").is_file() {
        return Some(dir.to_path_buf());
    }
    if has_override_subdir(dir) {
        return Some(dir.to_path_buf());
    }
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut fallback_override: Option<PathBuf> = None;
    while let Some((cur, depth)) = stack.pop() {
        if depth > 6 {
            continue;
        }
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        children.sort();
        for p in children {
            if !p.is_dir() {
                continue;
            }
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') || name.eq_ignore_ascii_case("__MACOSX") {
                continue;
            }
            if p.join("rules.txt").is_file() {
                return Some(p);
            }
            if normalize_wiiu_title_id(name)
                .and_then(|n| wiiu_base_title_id(&n))
                .is_some_and(|b| b == want_tid_lower)
                && has_override_subdir(&p)
            {
                return Some(p);
            }
            if has_override_subdir(&p) && fallback_override.is_none() {
                fallback_override = Some(p.clone());
            }
            stack.push((p, depth + 1));
        }
    }
    fallback_override
}

fn safe_zip_rel_path(name: &str) -> Option<PathBuf> {
    let cleaned = name.replace('\\', "/");
    let mut out = PathBuf::new();
    for comp in Path::new(&cleaned).components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn is_zip_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

fn is_wup_title_dir(dir: &Path) -> bool {
    dir.join("title.tmd").is_file()
}

fn is_loadiine_title_dir(dir: &Path) -> bool {
    let code = dir.join("code");
    let Ok(rd) = fs::read_dir(&code) else {
        return false;
    };
    rd.flatten().any(|e| {
        e.path()
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| x.eq_ignore_ascii_case("rpx"))
    })
}

fn has_override_subdir(dir: &Path) -> bool {
    find_child_dir_ci(dir, "content").is_some()
        || find_child_dir_ci(dir, "aoc").is_some()
        || (find_child_dir_ci(dir, "code").is_some() && !is_loadiine_title_dir(dir))
}

fn find_child_dir_ci(parent: &Path, want: &str) -> Option<PathBuf> {
    let exact = parent.join(want);
    if exact.is_dir() {
        return Some(exact);
    }
    let Ok(rd) = fs::read_dir(parent) else {
        return None;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir()
            && entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(want))
        {
            return Some(p);
        }
    }
    None
}

fn collect_override_files(root: &Path) -> (Vec<String>, Vec<&'static str>) {
    let mut files = Vec::new();
    let mut sections = Vec::new();
    for sec in ["content", "aoc", "code"] {
        if let Some(sub) = find_child_dir_ci(root, sec) {
            let before = files.len();
            walk_files(&sub, sec, &mut files);
            if files.len() > before {
                sections.push(sec);
            }
        }
    }
    files.sort();
    (files, sections)
}

fn walk_files(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_ignored_file_name(name) || p.is_symlink() {
            continue;
        }
        let rel = format!("{prefix}/{name}");
        if p.is_dir() {
            walk_files(&p, &rel, out);
        } else if p.is_file() {
            out.push(rel);
        }
    }
}

fn is_ignored_file_name(name: &str) -> bool {
    name.starts_with('.')
        || name.eq_ignore_ascii_case("thumbs.db")
        || name.eq_ignore_ascii_case("desktop.ini")
}

fn files_touch_jpja(files: &[String]) -> bool {
    files.iter().any(|f| {
        let lower = f.to_ascii_lowercase();
        lower.contains("_jpja") || lower.contains("font_jp")
    })
}

fn format_summary(sections: &[&'static str], file_count: usize, has_rules: bool) -> String {
    let mut parts: Vec<String> = sections.iter().map(|s| (*s).to_owned()).collect();
    if parts.is_empty() && has_rules {
        parts.push("rules.txt".to_owned());
    }
    if file_count > 0 {
        parts.push(format!("{file_count} files"));
    }
    parts.join(" · ")
}

/// 从路径推导可读名称：跳过 `sdcafiine`、`00050000...`、`release` 等通用占位目录名。
fn derive_display_name(mod_dir: &Path, anchor_root: &Path) -> String {
    let mut cur = Some(mod_dir);
    while let Some(p) = cur {
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            let lower = name.to_ascii_lowercase();
            let is_tid = normalize_wiiu_title_id(name).is_some();
            if !is_tid && !GENERIC_FOLDER_NAMES.contains(&lower.as_str()) {
                return name.to_owned();
            }
        }
        if p == anchor_root {
            break;
        }
        cur = p.parent();
    }
    mod_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Wii U Mod")
        .to_owned()
}

fn stable_mod_id(source_path: &Path, anchor_root: &Path, external: bool) -> String {
    if !external {
        if let Ok(rel) = source_path.strip_prefix(anchor_root) {
            let s = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if !s.is_empty() {
                return format!("rel:{s}");
            }
        }
    }
    let canon = fs::canonicalize(source_path).unwrap_or_else(|_| source_path.to_path_buf());
    format!("abs:{}", canon.to_string_lossy())
}

fn push_unique_mod(
    entry: WiiuModEntry,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<WiiuModEntry>,
) {
    let key = fs::canonicalize(&entry.source_path).unwrap_or_else(|_| entry.source_path.clone());
    if seen_paths.insert(key) {
        out.push(entry);
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "retrobox_wiiu_mods_{label}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovers_sdcafiine_mod_and_auto_enables_when_unique() {
        let root = temp_dir("sdcafiine");
        let base_dir = root.join("BOTW JPN [00050000101C9300]");
        fs::create_dir_all(&base_dir).unwrap();
        let rom_tmd = base_dir.join("title.tmd");
        fs::write(&rom_tmd, b"dummy").unwrap();

        let patch_tid_dir = root
            .join("汉化包[91Wii][简中]")
            .join("sdcafiine")
            .join("00050000101c9300");
        fs::create_dir_all(patch_tid_dir.join("content/Pack")).unwrap();
        fs::create_dir_all(patch_tid_dir.join("content/Font")).unwrap();
        fs::write(patch_tid_dir.join("content/Pack/Bootup_JPja.pack"), b"jp").unwrap();
        fs::write(patch_tid_dir.join("content/Font/Font_jp.sbfarc"), b"font").unwrap();
        // 其他游戏 ID 的 sdcafiine 包不应误匹配
        let other_dir = root
            .join("汉化包[91Wii][简中]")
            .join("sdcafiine")
            .join("0005000010143400/content");
        fs::create_dir_all(&other_dir).unwrap();
        fs::write(other_dir.join("x.bin"), b"1").unwrap();

        let mods = discover_wiiu_mods(&rom_tmd, &[]);
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].format, WiiuModFormat::Sdcafiine);
        assert_eq!(mods[0].name, "汉化包[91Wii][简中]");
        assert_eq!(mods[0].file_count, 2);
        assert!(mods[0].touches_jpja);

        // 首次扫描且唯一 1 个汉化包 -> 默认开启
        let eff_default = resolve_effective_enabled(&mods, None);
        assert_eq!(eff_default, vec![mods[0].id.clone()]);

        // 用户显式清空保存后 -> 不再自动开启
        let eff_off = resolve_effective_enabled(&mods, Some(&[]));
        assert!(eff_off.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discovers_bare_override_and_skips_exe_patchers() {
        let root = temp_dir("bare");
        let base_dir = root.join("Wind Waker HD [0005000010143400]");
        fs::create_dir_all(&base_dir).unwrap();
        let rom_tmd = base_dir.join("title.tmd");
        fs::write(&rom_tmd, b"dummy").unwrap();

        let rel_content = root.join("汉化包v1.01/release/content/Common/Pack");
        fs::create_dir_all(&rel_content).unwrap();
        fs::write(rel_content.join("msg.arc"), b"cn").unwrap();

        let exe_dir = root.join("汉化补丁v2");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::write(exe_dir.join("patcher.exe"), b"MZ").unwrap();

        let mods = discover_wiiu_mods(&rom_tmd, &[]);
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].format, WiiuModFormat::BareOverride);
        assert_eq!(mods[0].name, "汉化包v1.01");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_conflicts_and_stages_rules_with_priority() {
        let root = temp_dir("stage");
        let base_dir = root.join("BOTW [00050000101C9300]");
        fs::create_dir_all(&base_dir).unwrap();
        let rom_tmd = base_dir.join("title.tmd");
        fs::write(&rom_tmd, b"dummy").unwrap();

        let cn_s = root.join("sdcafiine/00050000101c9300/简中/content/Pack");
        let cn_t = root.join("sdcafiine/00050000101c9300/繁中/content/Pack");
        fs::create_dir_all(&cn_s).unwrap();
        fs::create_dir_all(&cn_t).unwrap();
        fs::write(cn_s.join("Bootup_JPja.pack"), b"chs").unwrap();
        fs::write(cn_t.join("Bootup_JPja.pack"), b"cht").unwrap();

        let mods = discover_wiiu_mods(&rom_tmd, &[]);
        assert_eq!(mods.len(), 2);
        // 超过 1 个包时首次默认不自动开启，避免冲突
        assert!(resolve_effective_enabled(&mods, None).is_empty());

        let enabled = vec![mods[0].id.clone(), mods[1].id.clone()];
        let conflicts = detect_mod_conflicts(&mods, &enabled);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].winner_name, mods[1].name);
        assert_eq!(conflicts[0].shadowed_names, vec![mods[0].name.clone()]);
        assert_eq!(conflicts[0].shadowed_ids, vec![mods[0].id.clone()]);

        let cache = root.join("cache");
        let staged = stage_wiiu_mods("00050000101c9300", &mods, &cache).unwrap();
        assert_eq!(staged.mount_paths.len(), 2);
        let r0 = fs::read_to_string(staged.mount_paths[0].join("rules.txt")).unwrap();
        let r1 = fs::read_to_string(staged.mount_paths[1].join("rules.txt")).unwrap();
        assert!(r0.contains("titleIds = 00050000101C9300"));
        assert!(r0.contains("fsPriority = 200"));
        assert!(r1.contains("fsPriority = 210"));
        assert!(staged.mount_paths[0]
            .join("content/Pack/Bootup_JPja.pack")
            .is_file());

        staged.cleanup();
        assert!(!staged.stage_root.as_ref().unwrap().exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn partial_zip_never_publishes_a_cache_or_leaks_staging() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("partial.zip");
        let mut writer = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for name in ["content/ok", ".retrobox-ready"] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"partial").unwrap();
        }
        writer.finish().unwrap();
        let entry = inspect_zip_mod(&path, None, None, true, true).unwrap();
        assert!(stage_wiiu_mods("00050000101c9300", &[entry], root.path()).is_err());
        for subdir in ["wiiu-mod-zips", "wiiu-mods-stage"] {
            assert_eq!(fs::read_dir(root.path().join(subdir)).unwrap().count(), 0);
        }
        assert!(read_rules(vec![b'x'; MAX_RULES_BYTES as usize + 1].as_slice()).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn scanning_does_not_follow_symlink_cycles() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("content");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("file"), b"x").unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("loop")).unwrap();
        assert_eq!(collect_override_files(root.path()).0, ["content/file"]);
    }

    #[test]
    fn discovers_and_stages_zip_mod() {
        let root = temp_dir("zipmod");
        let base_dir = root.join("BOTW [00050000101C9300]");
        fs::create_dir_all(&base_dir).unwrap();
        let rom_tmd = base_dir.join("title.tmd");
        fs::write(&rom_tmd, b"dummy").unwrap();

        let zip_path = root.join("botw-chs-pack.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file(
                "sdcafiine/00050000101c9300/content/Pack/Bootup_JPja.pack",
                opts,
            )
            .unwrap();
            zw.write_all(b"zip-chs").unwrap();
            zw.finish().unwrap();
        }

        let mods = discover_wiiu_mods(&rom_tmd, &[]);
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].format, WiiuModFormat::ZipArchive);
        assert!(mods[0].touches_jpja);

        let cache = root.join("cache");
        let staged = stage_wiiu_mods("00050000101c9300", &mods, &cache).unwrap();
        assert_eq!(staged.mount_paths.len(), 1);
        assert!(staged.mount_paths[0].join("rules.txt").is_file());
        assert_eq!(
            fs::read(staged.mount_paths[0].join("content/Pack/Bootup_JPja.pack")).unwrap(),
            b"zip-chs"
        );

        staged.cleanup();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discovers_standard_graphic_pack_and_passes_directly() {
        let root = temp_dir("gp");
        let base_dir = root.join("BOTW [00050000101C9300]");
        fs::create_dir_all(&base_dir).unwrap();
        let rom_tmd = base_dir.join("title.tmd");
        fs::write(&rom_tmd, b"dummy").unwrap();

        let gp_dir = root.join("MyModPack");
        fs::create_dir_all(gp_dir.join("content")).unwrap();
        fs::write(
            gp_dir.join("rules.txt"),
            "[Definition]\ntitleIds = 00050000101C9300\nname = FPS++ Custom\npath = \"BOTW/Mods/FPS++\"\nversion = 7\n",
        )
        .unwrap();
        fs::write(gp_dir.join("content/test.bin"), b"ok").unwrap();

        let mods = discover_wiiu_mods(&rom_tmd, &[]);
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].format, WiiuModFormat::GraphicPack);
        assert_eq!(mods[0].name, "FPS++ Custom");

        let cache = root.join("cache");
        let staged = stage_wiiu_mods("00050000101c9300", &mods, &cache).unwrap();
        assert_eq!(staged.mount_paths, vec![gp_dir.clone()]);
        assert!(staged.stage_root.is_none());

        let _ = fs::remove_dir_all(&root);
    }
}
