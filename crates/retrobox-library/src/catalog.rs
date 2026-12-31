use retrobox_domain::find_ci_child;
use retrobox_domain::platform as platforms;
pub use retrobox_domain::save::hash_bytes;
use retrobox_domain::save::{
    classify_wiiu_title_id, extract_title_id_hint, hash_file as domain_hash_file,
    parse_tmd_info, parse_wiiu_app_xml, parse_wiiu_meta_xml, wiiu_base_title_id, WiiuTitleKind,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WiiuAddonEntry {
    pub base_title_id: String,
    pub addon_title_id: String,
    pub kind: String,
    pub version: u16,
    pub path: PathBuf,
}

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

/// 子串匹配打分：标题开头（前缀）0，其它位置 1；不匹配 None。
pub fn substring_match_score(needle: &str, haystack: &str) -> Option<u32> {
    haystack
        .find(needle)
        .map(|pos| if pos == 0 { 0 } else { 1 })
}

fn is_word_start(haystack: &str, idx: usize) -> bool {
    haystack[..idx]
        .chars()
        .next_back()
        .is_none_or(|p| !p.is_alphanumeric())
}

/// 模糊匹配：needle 的字符按顺序出现在 haystack 中（子序列）。
/// 返回相关性分（越低越好）：0 = 标题开头子串；1 = 任意位置子串；
/// 2 = 词边界开头（每个字符落在词首）；3 = 普通子序列。
pub fn fuzzy_match_score(needle: &str, haystack: &str) -> Option<u32> {
    if needle.is_empty() {
        return Some(0);
    }
    if let Some(pos) = haystack.find(needle) {
        return Some(if pos == 0 { 0 } else { 1 });
    }
    // 子序列：needle 的每个字符按顺序在 haystack 中出现。
    // 为降低噪声，要求 needle 的第一个字符必须是「词首」（标题开头，或前一
    // 字符是空格/标点），否则 "ysiv" 会匹配到 "...Joystick..." 之类。
    // 遍历所有词首候选位置取最优分，避免前面出现同首字母干扰词时漏掉后面的命中。
    let first = needle.chars().next()?;
    let max_span = needle.len() * 3 + 6;
    let mut best: Option<u32> = None;
    for (start_idx, ch) in haystack.char_indices() {
        if ch != first || !is_word_start(haystack, start_idx) {
            continue;
        }
        let mut cursor = start_idx;
        let mut all_word_start = true;
        let mut matched = true;
        for c in needle.chars() {
            let Some(rel) = haystack[cursor..].find(c) else {
                matched = false;
                break;
            };
            let abs = cursor + rel;
            if !is_word_start(haystack, abs) {
                all_word_start = false;
            }
            let next_cursor = abs + c.len_utf8();
            if next_cursor - start_idx > max_span {
                matched = false;
                break;
            }
            cursor = next_cursor;
        }
        if matched {
            // 每个字符都落在词首（"dead or alive" 的 d-o-a）比普通子序列更相关。
            let score = if all_word_start { 2 } else { 3 };
            best = Some(best.map_or(score, |prev| prev.min(score)));
            if best == Some(2) {
                break;
            }
        }
    }
    best
}

#[derive(Clone, Debug, Default)]
pub struct ReconcilePlan {
    pub remove_ids: Vec<String>,
    pub remove_missing_meta: Vec<(String, String, bool, u64)>,
    pub remove_wiiu_addon_meta: Vec<(String, bool, u64)>,
    pub update_entries: Vec<(String, GameEntry)>,
    pub prune_addon_roots: Vec<PathBuf>,
}

impl ReconcilePlan {
    /// 纯文件 IO 校验已有条目（可在不持有 `Mutex<GameLibrary>` 时于后台线程执行）：
    /// - 清理 BIOS 误扫项
    /// - 对当前已挂载的目录 `mounted_roots`（`folder.is_dir()`）清理已从磁盘删除的文件条目
    /// - 对仍存在于磁盘的条目重新核验平台（移除如 `primrag2.chd`、Wii U 更新档/DLC 等不再识别的误收项，迁移跨平台条目）
    /// - 对同一基础 Title ID 的重复 Wii U 游戏去重（仅保留优先级最高的一项并合并收藏/游玩时间/封面）
    pub fn compute(entries: &[GameEntry], mounted_roots: &[PathBuf]) -> Self {
        use std::collections::{HashMap, HashSet};
        let active_roots: Vec<&PathBuf> = mounted_roots.iter().filter(|r| r.is_dir()).collect();
        let mut live_by_path: HashMap<&Path, &GameEntry> = HashMap::new();
        for entry in entries {
            if entry.path.exists() {
                live_by_path.insert(entry.path.as_path(), entry);
            }
        }

        let mut plan = Self::default();
        plan.prune_addon_roots = active_roots.iter().map(|p| (*p).clone()).collect();
        let mut surviving: Vec<GameEntry> = Vec::with_capacity(entries.len());
        let mut removed_ids: HashSet<String> = HashSet::new();

        for entry in entries {
            if is_bios_file(&entry.path) {
                removed_ids.insert(entry.id.clone());
                plan.remove_ids.push(entry.id.clone());
                continue;
            }
            let in_mounted_root = active_roots.iter().any(|root| entry.path.starts_with(root));
            if !entry.path.exists() {
                if in_mounted_root {
                    removed_ids.insert(entry.id.clone());
                    plan.remove_ids.push(entry.id.clone());
                    plan.remove_missing_meta.push((
                        entry.platform.clone(),
                        entry.title.clone(),
                        entry.favorite,
                        entry.last_played_at,
                    ));
                } else {
                    surviving.push(entry.clone());
                }
                continue;
            }
            if is_wiiu_addon_only_zip(&entry.path) {
                if let Some(base_tid) = resolve_wiiu_base_title_id_any(&entry.path) {
                    if entry.favorite || entry.last_played_at > 0 {
                        plan.remove_wiiu_addon_meta.push((
                            base_tid,
                            entry.favorite,
                            entry.last_played_at,
                        ));
                    }
                }
                removed_ids.insert(entry.id.clone());
                plan.remove_ids.push(entry.id.clone());
                continue;
            }
            match platforms::profile_for_path(&entry.path) {
                None => {
                    if entry.platform == "wiiu" && (entry.favorite || entry.last_played_at > 0) {
                        if let Some(base_tid) = resolve_wiiu_base_title_id_any(&entry.path) {
                            plan.remove_wiiu_addon_meta.push((
                                base_tid,
                                entry.favorite,
                                entry.last_played_at,
                            ));
                        }
                    }
                    removed_ids.insert(entry.id.clone());
                    plan.remove_ids.push(entry.id.clone());
                }
                Some(new_prof) if new_prof.id != entry.platform => {
                    let mut updated = entry.clone();
                    let short_hash = &entry.sha256[..entry.sha256.len().min(16)];
                    updated.id = format!("{}-{short_hash}", new_prof.id);
                    updated.platform = new_prof.id.to_owned();
                    if updated.title == default_title(&updated.path) {
                        if let Some(better_title) = match new_prof.id {
                            "psv" => psv_title(&updated.path),
                            "wiiu" => wiiu_title(&updated.path),
                            _ => None,
                        } {
                            updated.title = better_title;
                        }
                    }
                    if live_by_path
                        .get(entry.path.as_path())
                        .is_some_and(|live| live.id == updated.id)
                    {
                        removed_ids.insert(entry.id.clone());
                        plan.remove_ids.push(entry.id.clone());
                    } else {
                        plan.update_entries.push((entry.id.clone(), updated.clone()));
                        surviving.push(updated);
                    }
                }
                Some(_) => {
                    surviving.push(entry.clone());
                }
            }
        }

        // 对同一基础 Title ID 的重复 Wii U 条目去重：保留最优先条目并继承其余条目状态。
        let mut wiiu_groups: HashMap<String, Vec<GameEntry>> = HashMap::new();
        for entry in surviving {
            if entry.platform != "wiiu" {
                continue;
            }
            if let Some(base_tid) = resolve_wiiu_base_title_id(&entry.path) {
                wiiu_groups.entry(base_tid).or_default().push(entry);
            }
        }
        for (_tid, mut group) in wiiu_groups {
            if group.len() <= 1 {
                continue;
            }
            group.sort_by(|a, b| {
                let ka = (!a.path.exists(), platforms::wiiu_entry_priority(&a.path), &a.id);
                let kb = (!b.path.exists(), platforms::wiiu_entry_priority(&b.path), &b.id);
                ka.cmp(&kb)
            });
            let mut winner = group.remove(0);
            let orig_winner = winner.clone();
            for loser in group {
                if !removed_ids.contains(&loser.id) {
                    removed_ids.insert(loser.id.clone());
                    plan.remove_ids.push(loser.id.clone());
                }
                merge_loser_into_winner(&mut winner, &loser);
            }
            if winner != orig_winner {
                if let Some((_, existing_upd)) = plan
                    .update_entries
                    .iter_mut()
                    .find(|(_, u)| u.id == winner.id)
                {
                    *existing_upd = winner;
                } else {
                    plan.update_entries.push((winner.id.clone(), winner));
                }
            }
        }
        plan
    }

    pub fn is_empty(&self) -> bool {
        self.remove_ids.is_empty()
            && self.update_entries.is_empty()
            && self.remove_wiiu_addon_meta.is_empty()
            && self.prune_addon_roots.is_empty()
    }
}

#[derive(Clone)]
pub struct GameLibrary {
    removed_covers: std::collections::HashSet<String>,
    index_path: PathBuf,
    entries: Vec<GameEntry>,
    wiiu_addons: Vec<WiiuAddonEntry>,
}

impl GameLibrary {
    fn addons_path_for(index_path: &Path) -> PathBuf {
        index_path.with_file_name("wiiu-addons.tsv")
    }

    pub fn open(index_path: impl Into<PathBuf>) -> io::Result<Self> {
        let index_path = index_path.into();
        let mut removed_covers = std::collections::HashSet::new();
        let mut entries = Vec::new();
        if index_path.exists() {
            for line in fs::read_to_string(&index_path)?.lines() {
                let fields: Vec<_> = line.split('\t').collect();
                if fields.len() >= 7 {
                    if fields.get(10) == Some(&"1") {
                        removed_covers.insert(fields[0].to_owned());
                    }
                    entries.push(GameEntry {
                        id: fields[0].to_owned(),
                        title: unescape(fields[1]),
                        platform: fields[2].to_owned(),
                        path: unescape_tsv_path(fields[3]),
                        sha256: fields[4].to_owned(),
                        size: fields[5].parse().unwrap_or(0),
                        modified_at: fields[6].parse().unwrap_or(0),
                        cover_path: fields
                            .get(7)
                            .filter(|value| !value.is_empty())
                            .map(|value| unescape_tsv_path(value)),
                        favorite: fields.get(8).is_some_and(|value| *value == "1"),
                        last_played_at: fields
                            .get(9)
                            .and_then(|value| value.parse().ok())
                            .unwrap_or(0),
                    });
                }
            }
        }
        let mut wiiu_addons = Vec::new();
        let addons_path = Self::addons_path_for(&index_path);
        if addons_path.exists() {
            if let Ok(text) = fs::read_to_string(&addons_path) {
                for line in text.lines() {
                    let fields: Vec<_> = line.split('\t').collect();
                    if fields.len() >= 5 {
                        if let (Some(base), Some(addon), Ok(version)) = (
                            retrobox_domain::save::normalize_wiiu_title_id(fields[0]),
                            retrobox_domain::save::normalize_wiiu_title_id(fields[1]),
                            fields[3].parse::<u16>(),
                        ) {
                            wiiu_addons.push(WiiuAddonEntry {
                                base_title_id: base,
                                addon_title_id: addon,
                                kind: fields[2].to_owned(),
                                version,
                                path: unescape_tsv_path(fields[4]),
                            });
                        }
                    }
                }
            }
        }
        Ok(Self {
            removed_covers,
            index_path,
            entries,
            wiiu_addons,
        })
    }

    pub fn entries(&self) -> &[GameEntry] {
        &self.entries
    }

    /// 与无筛选的最近游玩排序一致，只克隆首页实际需要的条目。
    pub fn recent_entries(&self, limit: usize) -> Vec<GameEntry> {
        use std::{cmp::Reverse, collections::BinaryHeap};
        if limit == 0 {
            return Vec::new();
        }
        let mut best = BinaryHeap::with_capacity(limit.min(self.entries.len()));
        for (index, entry) in self.entries.iter().enumerate() {
            let key = (Reverse(entry.last_played_at), entry.title.as_str(), index);
            if best.len() < limit {
                best.push(key);
            } else if let Some(mut last) = best.peek_mut() {
                if key < *last {
                    *last = key;
                }
            }
        }
        best.into_sorted_vec()
            .into_iter()
            .map(|(_, _, index)| self.entries[index].clone())
            .collect()
    }

    /// 返回主页「最近游玩」列表：同平台同一游戏仅保留最新条目，并限制最多 `limit` 条。
    pub fn home_recent_entries(&self, limit: usize) -> Vec<GameEntry> {
        retrobox_domain::recent::select_home_recent_indices(&self.entries, limit, |entry| {
            retrobox_domain::recent::HomeRecentMeta {
                platform: &entry.platform,
                title: &entry.title,
                last_played: u128::from(entry.last_played_at),
                updated_at: entry.modified_at,
                unique_hint: &entry.id,
                numbered_duplicate: is_numbered_duplicate(&entry.path),
            }
        })
        .into_iter()
        .map(|i| self.entries[i].clone())
        .collect()
    }

    pub fn wiiu_addons(&self) -> &[WiiuAddonEntry] {
        &self.wiiu_addons
    }

    /// 返回指定 Wii U 游戏路径所属基础 Title ID 已索引的所有更新档与 DLC 候选路径。
    pub fn wiiu_addons_for_game(&self, rom_path: &Path) -> Vec<PathBuf> {
        let Some(base_tid) = resolve_wiiu_base_title_id(rom_path) else {
            return Vec::new();
        };
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for addon in &self.wiiu_addons {
            if addon.base_title_id == base_tid
                && addon.path.exists()
                && seen.insert(addon.path.clone())
            {
                out.push(addon.path.clone());
            }
        }
        out
    }

    /// 用本轮扫描目录 `root` 发现的 Wii U 更新档/DLC 替换该目录下原有索引，保留其他目录与未挂载盘的记录。
    pub fn replace_wiiu_addons_under(&mut self, root: &Path, addons: Vec<WiiuAddonEntry>) {
        if root.is_dir() {
            self.wiiu_addons.retain(|a| !a.path.starts_with(root));
        }
        for addon in addons {
            if !self
                .wiiu_addons
                .iter()
                .any(|existing| existing.addon_title_id == addon.addon_title_id && existing.path == addon.path)
            {
                self.wiiu_addons.push(addon);
            }
        }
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
        let parts: Vec<&str> = query.split_whitespace().collect();

        // 逐条打分（越小的 score 越相关）；未命中的条目直接排除。
        // 模糊匹配 = 按顺序的子序列匹配（如 "ysiv" 命中 "Ys IV …"）。
        // 两阶段：先只用「子串」匹配；如果没有任何子串命中，再放宽到子序列
        // 模糊匹配（否则 "ysiv" 的子序列会匹配一堆无关标题，噪声太大）。
        let collect = |fuzzy: bool| -> Vec<(u32, &GameEntry)> {
            let mut scored: Vec<(u32, &GameEntry)> = Vec::new();
            for entry in &self.entries {
                if !platform.is_none_or(|value| value == "all" || entry.platform == value) {
                    continue;
                }
                if favorites_only && !entry.favorite {
                    continue;
                }
                if parts.is_empty() {
                    scored.push((0, entry));
                    continue;
                }
                let title_lower = entry.title.to_ascii_lowercase();
                let mut total: u32 = 0;
                let mut ok = true;
                for part in &parts {
                    let score = if fuzzy {
                        fuzzy_match_score(part, &title_lower)
                            .or_else(|| fuzzy_match_score(part, &entry.platform))
                            .or_else(|| fuzzy_match_score(part, &entry.id))
                    } else {
                        substring_match_score(part, &title_lower)
                            .or_else(|| substring_match_score(part, &entry.platform))
                            .or_else(|| substring_match_score(part, &entry.id))
                    };
                    match score {
                        Some(score) => total += score,
                        None => { ok = false; break; }
                    }
                }
                if ok {
                    scored.push((total, entry));
                }
            }
            scored
        };
        let mut scored = collect(false);
        if scored.is_empty() && !parts.is_empty() {
            scored = collect(true);
        }
        if recent_first {
            // 最近游玩优先：先按 last_played_at 降序，同分再按相关度和标题。
            scored.sort_by(|(sa, a), (sb, b)| {
                b.last_played_at
                    .cmp(&a.last_played_at)
                    .then_with(|| sa.cmp(sb))
                    .then_with(|| a.title.cmp(&b.title))
            });
        } else {
            // 相关度优先（精确子串 → 前缀 → 子序列），同分按标题。
            // 用小写副本作 key，避免每次比较都重新分配字符串。
            let mut keyed: Vec<(u32, String, &GameEntry)> = scored
                .into_iter()
                .map(|(s, e)| (s, e.title.to_lowercase(), e))
                .collect();
            keyed.sort_by(|(sa, ta, _), (sb, tb, _)| sa.cmp(sb).then_with(|| ta.cmp(tb)));
            return keyed.into_iter().map(|(_, _, e)| e.clone()).collect();
        }
        scored.into_iter().map(|(_, e)| e.clone()).collect()
    }

    pub fn toggle_favorite(&mut self, game_id: &str) -> io::Result<bool> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == game_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "game not found"))?;
        entry.favorite = !entry.favorite;
        let favorite = entry.favorite;
        if let Err(err) = self.save() {
            if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == game_id) {
                entry.favorite = !favorite;
            }
            return Err(err);
        }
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

    /// 应用在线元数据（不落盘；调用方批量 save，避免 UI 线程高频写文件）。
    /// 返回是否有实际变更。
    #[allow(dead_code)]
    pub fn apply_metadata(
        &mut self,
        game_id: &str,
        title: Option<String>,
        platform: Option<String>,
        cover_path: Option<PathBuf>,
    ) -> bool {
        if self.cover_removed(game_id) {
            return false;
        }
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == game_id) else {
            return false;
        };
        let mut changed = false;
        if let Some(title) = title.filter(|value| !value.trim().is_empty()) {
            if entry.title != title {
                entry.title = title;
                changed = true;
            }
        }
        if let Some(platform) = platform.filter(|value| !value.trim().is_empty()) {
            let normalized = platform.to_ascii_lowercase();
            if entry.platform != normalized {
                entry.platform = normalized;
                changed = true;
            }
        }
        if cover_path.is_some() && entry.cover_path != cover_path {
            entry.cover_path = cover_path;
            changed = true;
        }
        changed
    }

    pub fn scan_and_upsert(&mut self, root: impl AsRef<Path>) -> io::Result<usize> {
        let root_ref = root.as_ref();
        let (files, addons) = Self::collect_rom_paths_with_wiiu_addons(root_ref);
        let mut added = 0;
        for path in files {
            if let Some(entry) = Self::build_entry(&path) {
                if self.upsert_entry(entry) {
                    added += 1;
                }
            }
        }
        self.replace_wiiu_addons_under(root_ref, addons);
        if root_ref.is_dir() {
            let plan = ReconcilePlan::compute(&self.entries, &[root_ref.to_path_buf()]);
            self.apply_reconcile_plan(plan);
        } else {
            self.prune_bios_entries();
        }
        self.save()?;
        Ok(added)
    }

    /// 清理挂载目录下的失效/误分类条目并继承其收藏与最近游玩记录，返回实际变更条数。
    pub fn apply_reconcile_plan(&mut self, plan: ReconcilePlan) -> usize {
        use std::collections::HashSet;
        let remove_set: HashSet<&str> = plan.remove_ids.iter().map(String::as_str).collect();
        let mut changed = 0usize;

        if !remove_set.is_empty() {
            let before = self.entries.len();
            self.entries
                .retain(|entry| !remove_set.contains(entry.id.as_str()));
            changed += before - self.entries.len();
        }

        // 若旧路径文件（如删除前的 title.tmd）与仍存在的同游戏条目（如 .zip）同平台同标题，
        // 顺手保留原有收藏与最近游玩时间，防止重扫或清理后丢失游玩状态。
        for (platform, title, fav, last_played) in plan.remove_missing_meta {
            if (!fav && last_played == 0) || title.is_empty() {
                continue;
            }
            if let Some(live) = self
                .entries
                .iter_mut()
                .find(|e| e.platform == platform && e.title == title)
            {
                live.favorite |= fav;
                live.last_played_at = live.last_played_at.max(last_played);
            }
        }

        // 若历史版本曾将更新档/DLC 作为独立条目收录且用户收藏或游玩过，清理时将其状态转给同基础 Title ID 的游戏本体。
        for (base_tid, fav, last_played) in plan.remove_wiiu_addon_meta {
            if !fav && last_played == 0 {
                continue;
            }
            if let Some(live) = self.entries.iter_mut().find(|e| {
                e.platform == "wiiu"
                    && resolve_wiiu_base_title_id(&e.path).as_deref() == Some(base_tid.as_str())
            }) {
                live.favorite |= fav;
                live.last_played_at = live.last_played_at.max(last_played);
            }
        }

        let cache_dir = self.cache_dir();
        for (old_id, mut updated) in plan.update_entries {
            // A background plan may predate a user clearing the library.
            let before = self.entries.len();
            self.entries.retain(|e| e.id != old_id);
            if self.entries.len() == before {
                continue;
            }
            if self.removed_covers.remove(&old_id) {
                self.removed_covers.insert(updated.id.clone());
            }
            if let Some(existing) = self.entries.iter_mut().find(|e| e.id == updated.id) {
                existing.favorite |= updated.favorite;
                existing.last_played_at = existing.last_played_at.max(updated.last_played_at);
                if self.removed_covers.contains(&existing.id) {
                    existing.cover_path = None;
                    changed += 1;
                    continue;
                }
                if existing.cover_path.is_none()
                    || (updated
                        .cover_path
                        .as_ref()
                        .is_some_and(|p| p.to_string_lossy().contains(".custom.") && p.exists())
                        && !existing
                            .cover_path
                            .as_ref()
                            .is_some_and(|p| p.to_string_lossy().contains(".custom.") && p.exists()))
                {
                    existing.cover_path = updated.cover_path.take();
                }
                if existing.cover_path.as_ref().is_none_or(|p| !p.exists()) {
                    existing.cover_path = Self::extract_embedded_cover_to_cache(
                        &cache_dir,
                        &existing.platform,
                        &existing.path,
                        &existing.sha256,
                    );
                }
            } else {
                if self.cover_removed(&updated.id) {
                    updated.cover_path = None;
                } else if updated.cover_path.as_ref().is_none_or(|p| !p.exists()) {
                    updated.cover_path = Self::extract_embedded_cover_to_cache(
                        &cache_dir,
                        &updated.platform,
                        &updated.path,
                        &updated.sha256,
                    );
                }
                self.entries.push(updated);
            }
            changed += 1;
        }

        if !plan.prune_addon_roots.is_empty() && !self.wiiu_addons.is_empty() {
            let before_addons = self.wiiu_addons.len();
            self.wiiu_addons.retain(|addon| {
                let under_mounted = plan
                    .prune_addon_roots
                    .iter()
                    .any(|root| addon.path.starts_with(root));
                !under_mounted || addon.path.exists()
            });
            if self.wiiu_addons.len() < before_addons {
                changed += before_addons - self.wiiu_addons.len();
            }
        }
        changed
    }

    /// 清理指定目录下已不存在于磁盘的条目（用于重扫/启动自检而不影响未挂载盘中的条目）。
    pub fn prune_missing_under(&mut self, root: &Path) -> usize {
        if !root.is_dir() {
            return 0;
        }
        let plan = ReconcilePlan::compute(&self.entries, &[root.to_path_buf()]);
        self.apply_reconcile_plan(plan)
    }

    /// 清理失效条目：ROM 文件已不存在的记录被移除，返回清理数量。
    /// 用于外部盘换文件/卸载后的库维护；重新扫描会重新收录有效文件。
    pub fn prune_missing(&mut self) -> usize {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.path.exists());
        self.wiiu_addons.retain(|addon| addon.path.exists());
        before - self.entries.len()
    }

    /// 清理被误扫描进库的 BIOS 条目（[BIOS] 前缀 / syscard3 / bios 目录）。
    /// v0.5.83 起 build_entry 已拒绝 BIOS；此方法清旧库里的遗留。
    pub fn prune_bios_entries(&mut self) -> usize {
        let before = self.entries.len();
        self.entries.retain(|entry| !is_bios_file(&entry.path));
        before - self.entries.len()
    }

    /// Only commit the new catalog in memory after the atomic index replacement.
    pub fn remove_all_games(&mut self) -> io::Result<usize> {
        let old = std::mem::take(&mut self.entries);
        if let Err(err) = self.save_index() {
            self.entries = old;
            return Err(err);
        }
        self.removed_covers.clear();
        Ok(old.len())
    }

    pub fn cover_removed(&self, id: &str) -> bool {
        self.removed_covers.contains(id)
    }

    pub fn metadata_candidates(&self) -> impl Iterator<Item = &GameEntry> {
        self.entries.iter().filter(|e| !self.cover_removed(&e.id))
    }

    pub fn resume_cover_fetch(&mut self) -> io::Result<()> {
        if self.removed_covers.is_empty() {
            return Ok(());
        }
        let old = std::mem::take(&mut self.removed_covers);
        if let Err(err) = self.save_index() {
            self.removed_covers = old;
            return Err(err);
        }
        Ok(())
    }

    /// Persist the opt-out first. Never unlink arbitrary paths read from the TSV.
    pub fn remove_all_covers(&mut self) -> io::Result<usize> {
        let mut staged = self.clone();
        let mut count = 0;
        for entry in &mut staged.entries {
            count += usize::from(entry.cover_path.take().is_some());
            staged.removed_covers.insert(entry.id.clone());
        }
        staged.save_index()?;
        *self = staged;
        Ok(count)
    }

    /// Only flat image files generated by our cache writers, including orphaned copies.
    pub fn clear_cover_files(&self) -> io::Result<()> {
        let dir = self.cache_dir();
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
            Ok(meta) if !meta.is_dir() => return Err(io::Error::other("Invalid cover cache")),
            _ => {}
        }
        for file in fs::read_dir(dir)? {
            let file = file?;
            let name = file.file_name().to_string_lossy().to_ascii_lowercase();
            let Some((hash, suffix)) = name.split_once('.') else {
                continue;
            };
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let ext = match suffix.split_once('.') {
                Some(("custom" | "online" | "embedded", ext)) => ext,
                None => suffix,
                _ => continue,
            };
            if matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "img")
                && file.file_type()?.is_file()
            {
                fs::remove_file(file.path())?;
            }
        }
        Ok(())
    }

    /// 从游戏库中移除单条记录（不删除磁盘上的 ROM 文件）。
    pub fn remove_entry(&mut self, game_id: &str) -> bool {
        self.removed_covers.remove(game_id);
        let before = self.entries.len();
        self.entries.retain(|entry| entry.id != game_id);
        self.entries.len() < before
    }

    /// 重命名单条记录标题并持久化索引。
    pub fn rename_entry(&mut self, game_id: &str, new_title: &str) -> io::Result<bool> {
        let trimmed = new_title.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let Some(entry) = self.entries.iter_mut().find(|e| e.id == game_id) else {
            return Ok(false);
        };
        if entry.title == trimmed {
            return Ok(false);
        }
        entry.title = trimmed.to_owned();
        self.save()?;
        Ok(true)
    }

    fn custom_cover_target(&self, sha: &str, ext: &str) -> io::Result<PathBuf> {
        let clean_ext = ext.trim().trim_start_matches('.');
        let ext = if clean_ext.is_empty() { "img" } else { clean_ext };
        let cache_dir = self
            .index_path
            .parent()
            .unwrap_or(Path::new("."))
            .join("cover-cache");
        fs::create_dir_all(&cache_dir)?;
        Ok(cache_dir.join(format!("{sha}.custom.{ext}")))
    }

    /// 为单款游戏设置自定义封面（复制到 cover-cache 并持久化），传 None 则清除封面。
    pub fn set_custom_cover(
        &mut self,
        game_id: &str,
        cover_source: Option<&Path>,
    ) -> io::Result<Option<PathBuf>> {
        let Some(idx) = self.entries.iter().position(|e| e.id == game_id) else {
            return Ok(None);
        };
        let cached = match cover_source {
            Some(source) => {
                let sha = self.entries[idx].sha256.clone();
                let ext = source
                    .extension()
                    .and_then(|v| v.to_str())
                    .unwrap_or("img");
                let target = self.custom_cover_target(&sha, ext)?;
                let tmp = target.with_extension("tmp");
                fs::copy(source, &tmp)?;
                if let Err(err) = fs::rename(&tmp, &target) {
                    let _ = fs::remove_file(&tmp);
                    return Err(err);
                }
                Some(target)
            }
            None => None,
        };
        self.removed_covers.remove(game_id);
        self.entries[idx].cover_path = cached.clone();
        self.save()?;
        Ok(cached)
    }

    /// 将编码好的封面字节流原子写入 cover-cache 并持久化为游戏自定义封面。
    pub fn set_custom_cover_bytes(
        &mut self,
        game_id: &str,
        ext: &str,
        bytes: &[u8],
    ) -> io::Result<Option<PathBuf>> {
        let Some(idx) = self.entries.iter().position(|e| e.id == game_id) else {
            return Ok(None);
        };
        let sha = self.entries[idx].sha256.clone();
        let target = self.custom_cover_target(&sha, ext)?;
        let tmp = target.with_extension("tmp");
        if let Err(err) = fs::write(&tmp, bytes) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        if let Err(err) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        self.removed_covers.remove(game_id);
        self.entries[idx].cover_path = Some(target.clone());
        self.save()?;
        Ok(Some(target))
    }

    /// 递归收集目录下所有受支持平台的 ROM 路径（纯文件系统遍历，无库状态）。
    pub fn try_collect_rom_paths(root: &Path) -> io::Result<Vec<PathBuf>> {
        let (files, _) = Self::try_collect_rom_paths_with_wiiu_addons(root)?;
        Ok(files)
    }

    /// 递归收集目录下所有受支持平台的 ROM 路径，并同步收集 Wii U 更新档/DLC 目录索引。
    pub fn try_collect_rom_paths_with_wiiu_addons(
        root: &Path,
    ) -> io::Result<(Vec<PathBuf>, Vec<WiiuAddonEntry>)> {
        fs::metadata(root)?;
        let mut files = Vec::new();
        let mut addons = Vec::new();
        collect_roms_and_addons(root, &mut files, &mut addons)?;
        Ok((files, addons))
    }

    pub fn collect_rom_paths(root: impl AsRef<Path>) -> Vec<PathBuf> {
        let (files, _) = Self::collect_rom_paths_with_wiiu_addons(root);
        files
    }

    pub fn collect_rom_paths_with_wiiu_addons(
        root: impl AsRef<Path>,
    ) -> (Vec<PathBuf>, Vec<WiiuAddonEntry>) {
        let mut files = Vec::new();
        let mut addons = Vec::new();
        let _ = collect_roms_and_addons(root.as_ref(), &mut files, &mut addons);
        (files, addons)
    }

    /// 读取单个 ROM 并生成库条目。耗时 IO 与 SHA-256 都在这里，不含库状态，
    /// 可在后台线程调用；无效 ROM 返回 None。封面字段是同目录旁路文件的
    /// 原始路径，由 [`GameLibrary::upsert_entry`] 缓存。
    /// 超过 [`platforms::LAZY_ROM_LIMIT`] 的大镜像（PSP/PS1/3DS 可达数 GB）只读
    /// 校验头并流式哈希，不再整读进内存。
    pub fn build_entry(path: &Path) -> Option<GameEntry> {
        if is_bios_file(path) {
            return None;
        }
        let profile = platforms::profile_for_path(path)?;
        if profile.id == "wiiu" && is_wiiu_addon_only_zip(path) {
            return None;
        }
        let size = fs::metadata(path).ok()?.len();
        let is_zip = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        let lazy = size > platforms::LAZY_ROM_LIMIT;
        let head = if lazy {
            rom_head(path).ok()?
        } else {
            fs::read(path).ok()?
        };
        let valid = if lazy || is_zip {
            platforms::valid_lazy_rom_path(profile, path, &head)
        } else {
            (profile.validator)(&head)
        };
        if !valid {
            return None;
        }
        let sha256 = if lazy {
            domain_hash_file(path).ok()?
        } else {
            hash_bytes(&head)
        };
        Self::entry_from_parts(path, profile, sha256)
    }

    pub fn entry_from_bytes(path: &Path, bytes: &[u8]) -> Option<GameEntry> {
        let profile = platforms::profile_for_path(path)?;
        if !(profile.validator)(bytes) {
            return None;
        }
        Self::entry_from_parts(path, profile, hash_bytes(bytes))
    }

    fn entry_from_parts(
        path: &Path,
        profile: &platforms::PlatformProfile,
        sha256: String,
    ) -> Option<GameEntry> {
        let id = format!("{}-{:.16}", profile.id, sha256);
        let metadata = fs::metadata(path).ok()?;
        let modified_at = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let title = match profile.id {
            "psv" => psv_title(path).unwrap_or_else(|| default_title(path)),
            "wiiu" => wiiu_title(path).unwrap_or_else(|| default_title(path)),
            _ => default_title(path),
        };
        Some(GameEntry {
            id,
            title,
            platform: profile.id.to_owned(),
            path: path.to_path_buf(),
            sha256,
            size: metadata.len(),
            modified_at,
            cover_path: find_cover(path),
            favorite: false,
            last_played_at: 0,
        })
    }

    /// 合并条目进库（保留已有标题、收藏和最近游玩状态；封面优先用已有缓存，
    /// 其次缓存同目录新出现的旁路文件），返回是否为新游戏。
    /// 调用方负责在扫描结束后调用 [`GameLibrary::save`]。
    pub fn upsert_entry(&mut self, mut entry: GameEntry) -> bool {
        let previous = self
            .entries
            .iter()
            .find(|item| item.id == entry.id)
            .or_else(|| self.entries.iter().find(|item| item.path == entry.path))
            .cloned();
        let migrated = previous
            .as_ref()
            .is_some_and(|item| item.id != entry.id);
        if let Some(old) = previous.as_ref().filter(|_| migrated) {
            if self.removed_covers.remove(&old.id) {
                self.removed_covers.insert(entry.id.clone());
            }
        }
        if self.cover_removed(&entry.id) {
            entry.cover_path = None;
        }
        match previous {
            Some(previous) => {
                // 仅在平台未变或用户曾改名（旧标题并非默认文件名 stem）时保留旧标题；
                // 若此前被误判为 arcade（如 `WIIUCH050.zip` -> `"WIIUCH050"`），迁移平台时采用新提取的可读标题。
                let keep_previous_title = previous.platform == entry.platform
                    || previous.title != default_title(&entry.path);
                if keep_previous_title {
                    entry.title = previous.title;
                }
                entry.favorite = previous.favorite;
                entry.last_played_at = previous.last_played_at;
                // 旧路径文件已不存在时视同无封面（再走内嵌提取找回）。
                let previous_cover = previous.cover_path.filter(|p| p.exists());
                entry.cover_path = previous_cover.or_else(|| {
                    entry
                        .cover_path
                        .take()
                        .and_then(|source| self.cache_cover(&source, &entry.sha256).ok())
                });
            }
            None => {
                if let Some(source) = entry.cover_path.take() {
                    entry.cover_path = self.cache_cover(&source, &entry.sha256).ok();
                }
            }
        }
        // 没有任何封面（旁路文件/在线缓存都没有）时，尝试从 ROM 内嵌资源
        // 提取（NDS banner icon / 3DS SMDH / PSP ICON0.PNG / Java icon.png）。
        if entry.cover_path.is_none() && !self.cover_removed(&entry.id) {
            entry.cover_path = self.extract_embedded_cover(&entry.platform, &entry.path, &entry.sha256);
        }
        // A platform detector update can change the ID while the ROM path stays
        // the same. Remove the stale classification before writing the new one.
        self.entries
            .retain(|item| item.path != entry.path || item.id == entry.id);

        // 对同一基础 Title ID 的重复 Wii U 游戏（例如 .wua 与 NUS/Loadiine/.zip 并存）自动去重，仅保留最优先条目。
        if entry.platform == "wiiu" {
            if let Some(base_tid) = resolve_wiiu_base_title_id(&entry.path) {
                let mut dup_indices: Vec<usize> = self
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        item.platform == "wiiu"
                            && item.id != entry.id
                            && resolve_wiiu_base_title_id(&item.path).as_deref()
                                == Some(base_tid.as_str())
                    })
                    .map(|(i, _)| i)
                    .collect();
                if !dup_indices.is_empty() {
                    dup_indices.sort_by(|&ia, &ib| {
                        let a = &self.entries[ia];
                        let b = &self.entries[ib];
                        (
                            !a.path.exists(),
                            platforms::wiiu_entry_priority(&a.path),
                            &a.id,
                        )
                            .cmp(&(
                                !b.path.exists(),
                                platforms::wiiu_entry_priority(&b.path),
                                &b.id,
                            ))
                    });
                    let best_existing_idx = dup_indices[0];
                    let best_existing_key = (
                        !self.entries[best_existing_idx].path.exists(),
                        platforms::wiiu_entry_priority(&self.entries[best_existing_idx].path),
                    );
                    let incoming_key = (
                        !entry.path.exists(),
                        platforms::wiiu_entry_priority(&entry.path),
                    );
                    if best_existing_key <= incoming_key {
                        // 先把其他旧重复条目合并进 best_existing，再合并 incoming
                        let mut winner = self.entries[best_existing_idx].clone();
                        for &idx in dup_indices.iter().skip(1) {
                            merge_loser_into_winner(&mut winner, &self.entries[idx]);
                        }
                        merge_loser_into_winner(&mut winner, &entry);
                        let remove_set: std::collections::HashSet<String> = dup_indices
                            .iter()
                            .skip(1)
                            .map(|&i| self.entries[i].id.clone())
                            .collect();
                        self.entries[best_existing_idx] = winner;
                        self.entries.retain(|e| !remove_set.contains(&e.id));
                        return migrated;
                    } else {
                        let remove_set: std::collections::HashSet<String> = dup_indices
                            .iter()
                            .map(|&i| self.entries[i].id.clone())
                            .collect();
                        for &idx in &dup_indices {
                            merge_loser_into_winner(&mut entry, &self.entries[idx]);
                        }
                        self.entries.retain(|e| !remove_set.contains(&e.id));
                    }
                }
            }
        }

        if let Some(existing) = self.entries.iter_mut().find(|item| item.id == entry.id) {
            // 重复文件（同 sha 同 id，如 X.cue 与 X(1).cue 同内容）：优先保留
            // 文件名不带 " (1)" 后缀的那条（v0.5.83：之前随机留下带 (1) 的）。
            if is_numbered_duplicate(&entry.path) && !is_numbered_duplicate(&existing.path) {
                if let Some(clean_stem) = existing.path.file_stem().and_then(|s| s.to_str()) {
                    if is_numbered_title_of(&existing.title, clean_stem) {
                        existing.title = clean_stem.to_owned();
                    }
                }
                return migrated;
            }
            // 旧路径是带 (1) 的重复名而这次是好名 → 用新 stem 当 title（别沿用旧 (1) 名）。
            if is_numbered_duplicate(&existing.path) && !is_numbered_duplicate(&entry.path) {
                entry.title = entry
                    .path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&entry.title)
                    .to_owned();
            } else if let Some(stem) = entry.path.file_stem().and_then(|s| s.to_str()) {
                // 若现存 title 只是当前 path stem 的 "(1)" 变体（历史去重留下的），
                // 改回干净 stem（改在 entry.title 上以免被下面的 *existing = entry 覆写）。
                if is_numbered_title_of(&entry.title, stem) {
                    entry.title = stem.to_owned();
                }
            }
            *existing = entry;
            migrated
        } else {
            self.entries.push(entry);
            true
        }
    }

    fn save_index(&self) -> io::Result<()> {
        if let Some(parent) = self.index_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut text = String::new();
        for entry in &self.entries {
            text.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}{}\n",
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
                entry.last_played_at,
                if self.cover_removed(&entry.id) { "\t1" } else { "" }
            ));
        }
        let temp = self.index_path.with_extension("tmp");
        fs::write(&temp, text)?;
        fs::rename(temp, &self.index_path)
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_index()?;
        let addons_path = Self::addons_path_for(&self.index_path);
        if !self.wiiu_addons.is_empty() || addons_path.exists() {
            let mut addons_text = String::new();
            for addon in &self.wiiu_addons {
                addons_text.push_str(&format!(
                    "{}\t{}\t{}\t{}\t{}\n",
                    addon.base_title_id,
                    addon.addon_title_id,
                    addon.kind,
                    addon.version,
                    escape(&addon.path.to_string_lossy()),
                ));
            }
            let tmp_addons = addons_path.with_extension("tmp");
            fs::write(&tmp_addons, addons_text)?;
            fs::rename(tmp_addons, &addons_path)?;
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn hash_file(path: impl AsRef<Path>) -> io::Result<String> {
        domain_hash_file(path.as_ref())
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.index_path
            .parent()
            .unwrap_or(Path::new("."))
            .join("cover-cache")
    }

    /// 无锁提取内嵌封面到 `<cache_dir>/<sha>.embedded.png`（供启动/补全后台批量回填）。
    pub fn extract_embedded_cover_to_cache(
        cache_dir: &Path,
        platform: &str,
        rom: &Path,
        hash: &str,
    ) -> Option<PathBuf> {
        let cached = cache_dir.join(format!("{hash}.embedded.png"));
        if cached.exists() {
            return Some(cached);
        }
        let png = crate::cover_extract::extract_cover(platform, rom)?;
        fs::create_dir_all(cache_dir).ok()?;
        let temp = cached.with_extension("png.tmp");
        fs::write(&temp, &png).ok()?;
        fs::rename(&temp, &cached).ok()?;
        Some(cached)
    }

    /// 将后台回填的内置封面写回缺封面条目（不覆盖已有有效封面）。
    pub fn apply_backfilled_covers(&mut self, updates: &[(String, PathBuf)]) -> usize {
        use std::collections::HashMap;
        if updates.is_empty() {
            return 0;
        }
        let map: HashMap<&str, &PathBuf> = updates.iter().map(|(id, p)| (id.as_str(), p)).collect();
        let mut applied = 0usize;
        for entry in &mut self.entries {
            if self.removed_covers.contains(&entry.id) {
                continue;
            }
            if entry.cover_path.as_ref().is_none_or(|p| !p.exists()) {
                if let Some(&cover) = map.get(entry.id.as_str()) {
                    entry.cover_path = Some(cover.clone());
                    applied += 1;
                }
            }
        }
        applied
    }

    /// 从 ROM 内嵌资源提取封面（见 [`crate::cover_extract`]），写入
    /// `<root>/cover-cache/<sha>.embedded.png` 并返回该路径。
    /// 已存在时直接复用（扫描幂等）。非支持平台/提取失败返回 None。
    fn extract_embedded_cover(&self, platform: &str, rom: &Path, hash: &str) -> Option<PathBuf> {
        Self::extract_embedded_cover_to_cache(&self.cache_dir(), platform, rom, hash)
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

fn collect_roms_and_addons(
    root: &Path,
    output: &mut Vec<PathBuf>,
    addons: &mut Vec<WiiuAddonEntry>,
) -> io::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    if root.is_file() {
        collect_file_entry(root, output, addons);
        return Ok(());
    }
    if root.is_dir() && platforms::is_vita_title_dir(root) {
        if let Some(eboot) = find_ci_child(root, "eboot.bin").filter(|p| p.is_file()) {
            if platforms::profile_for_path(&eboot).is_some() && !is_bios_file(&eboot) {
                output.push(eboot);
            }
        }
        return Ok(());
    }
    if root.is_dir() {
        if let Some(rpx) = platforms::is_wiiu_loadiine_dir(root) {
            if let (Some(tid), ver) = platforms::resolve_wiiu_loadiine_info(root) {
                if let Some(addon) = make_wiiu_addon_entry(&tid, ver, root) {
                    addons.push(addon);
                    return Ok(());
                }
            }
            if platforms::profile_for_path(&rpx).is_some() && !is_bios_file(&rpx) {
                output.push(rpx);
            }
            return Ok(());
        }
        if let Some(addon_dir) = platforms::is_wiiu_loadiine_addon_dir(root) {
            if let (Some(tid), ver) = platforms::resolve_wiiu_loadiine_info(&addon_dir) {
                if let Some(addon) = make_wiiu_addon_entry(&tid, ver, &addon_dir) {
                    addons.push(addon);
                }
            }
            return Ok(());
        }
        if let Some(tmd) = platforms::is_wiiu_nus_dir(root) {
            if let (Some(tid), ver) = platforms::resolve_wiiu_nus_info(&tmd) {
                if let Some(addon) = make_wiiu_addon_entry(&tid, ver, &tmd) {
                    addons.push(addon);
                    return Ok(());
                }
            }
            if platforms::profile_for_path(&tmd).is_some() && !is_bios_file(&tmd) {
                output.push(tmd);
            }
            return Ok(());
        }
    }
    for item in fs::read_dir(root)? {
        let item = item?;
        let path = item.path();
        if item.file_type()?.is_dir() {
            if path.file_name().is_some_and(|n| {
                matches!(
                    n.to_string_lossy().to_ascii_lowercase().as_str(),
                    "bios"
                        | "vita3k"
                        | "ux0"
                        | "uma0"
                        | "gro0"
                        | "grw0"
                        | "mlc01"
                        | "graphicpacks"
                        | "customgraphicpacks"
                        | "shadercache"
                        | "sysdata"
                )
            }) {
                continue; // BIOS 与核心内置虚拟存储目录不是游戏
            }
            collect_roms_and_addons(&path, output, addons)?;
        } else {
            collect_file_entry(&path, output, addons);
        }
    }
    Ok(())
}

fn collect_file_entry(path: &Path, output: &mut Vec<PathBuf>, addons: &mut Vec<WiiuAddonEntry>) {
    if is_bios_file(path) {
        return;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext == "zip" && platforms::sniff_zip_platform(path) == Some("wiiu") {
        if let Some(summary) = inspect_wiiu_zip(path) {
            for t in &summary.titles {
                if let Some(tid) = t.title_id.as_deref() {
                    if let Some(addon) = make_wiiu_addon_entry(tid, t.version, path) {
                        addons.push(addon);
                    }
                }
            }
            if !summary.is_addon_only() {
                output.push(path.to_owned());
            }
            return;
        }
    } else if ext == "wua" {
        for (tid, ver) in platforms::list_wua_titles(path) {
            if let Some(addon) = make_wiiu_addon_entry(&tid, ver, path) {
                addons.push(addon);
            }
        }
    }
    if platforms::profile_for_path(path).is_some() {
        output.push(path.to_owned());
    }
}

fn make_wiiu_addon_entry(tid: &str, version: u16, path: &Path) -> Option<WiiuAddonEntry> {
    let kind = match classify_wiiu_title_id(tid) {
        WiiuTitleKind::Update => "update",
        WiiuTitleKind::Dlc => "dlc",
        _ => return None,
    };
    let base_title_id = wiiu_base_title_id(tid)?;
    let addon_title_id = retrobox_domain::save::normalize_wiiu_title_id(tid)?;
    Some(WiiuAddonEntry {
        base_title_id,
        addon_title_id,
        kind: kind.to_owned(),
        version,
        path: path.to_path_buf(),
    })
}

/// 若名称以 Windows 复制生成的重复序号后缀（如 " (1)" 或 "(1)"，1~2 位数字）结尾，
/// 返回去掉后缀与分隔空格后的基名。
fn strip_numbered_duplicate(s: &str) -> Option<&str> {
    let inner = s.strip_suffix(')')?;
    let (base, digits) = inner.rsplit_once('(')?;
    if (1..=2).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit()) {
        Some(base.trim_end_matches(' '))
    } else {
        None
    }
}

fn is_numbered_title_of(title: &str, stem: &str) -> bool {
    let mut cur = title;
    while let Some(base) = strip_numbered_duplicate(cur) {
        if base == stem {
            return true;
        }
        cur = base;
    }
    false
}

/// 文件名是否带 " (1)" 之类的重复后缀（Windows 复制产物）。
fn is_numbered_duplicate(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|stem| strip_numbered_duplicate(stem).is_some())
}

/// BIOS 文件（不是游戏）：不扫描进游戏库。
/// 判据：文件名以 `[BIOS]` 开头（英文）、stem 是 sycard/syscard3 之类的
/// PCE CD 系统卡；或位于名为 `bios` 的目录下。
pub fn is_bios_file(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .trim();
    let lower = stem.to_ascii_lowercase();
    if lower.starts_with("[bios]") || (lower.starts_with("bios") && lower.contains("system")) {
        return true;
    }
    if lower == "syscard3" || lower == "syscard2" || lower == "syscard1" || lower == "syscard" {
        return true;
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pup"))
    {
        return true;
    }
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("keys.txt"))
    {
        return true;
    }
    // 位于 bios / 核心虚拟存储目录下（任何层级，Windows 路径可能混用 `/` 与 `\`；注意保留用户 `roms/cemu/` 目录）
    path.parent().map(|p| p.to_string_lossy().to_ascii_lowercase()).is_some_and(|p| {
        p.split(['/', '\\']).any(|seg| {
            matches!(
                seg,
                "bios"
                    | "vita3k"
                    | "ux0"
                    | "uma0"
                    | "gro0"
                    | "grw0"
                    | "mlc01"
                    | "graphicpacks"
                    | "customgraphicpacks"
                    | "shadercache"
                    | "sysdata"
            )
        })
    })
}

fn default_title(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Game")
        .to_owned()
}

fn parse_meta_xml_title(xml: &str) -> Option<String> {
    retrobox_domain::save::parse_meta_xml_tag(
        xml,
        &["longname_en", "shortname_en", "longname_ja", "shortname_ja"],
    )
}

fn wiiu_title(path: &Path) -> Option<String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ext == "rpx" {
        let in_loadiine_code_dir = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("code"));
        if in_loadiine_code_dir {
            if let Some(title_root) = path.parent().and_then(|p| p.parent()) {
                if let Some(meta_dir) = find_ci_child(title_root, "meta").filter(|p| p.is_dir()) {
                    if let Some(meta_xml) =
                        find_ci_child(&meta_dir, "meta.xml").filter(|p| p.is_file())
                    {
                        if let Ok(xml) = fs::read_to_string(&meta_xml) {
                            if let Some(t) = parse_meta_xml_title(&xml) {
                                return Some(t);
                            }
                        }
                    }
                }
                if let Some(dir_name) = title_root.file_name().and_then(|n| n.to_str()) {
                    return Some(dir_name.to_owned());
                }
            }
        }
    } else if ext == "tmd" {
        if let Some(dir_name) = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
            return Some(dir_name.to_owned());
        }
    } else if ext == "zip" {
        return wiiu_title_from_zip(path);
    }
    None
}

#[derive(Clone, Debug)]
struct WiiuZipTitle {
    dir_name: String,
    title_id: Option<String>,
    kind: WiiuTitleKind,
    version: u16,
    meta_title: Option<String>,
    is_loadiine: bool,
    has_tik: bool,
}

#[derive(Default)]
struct WiiuZipSummary {
    has_single_image: bool,
    single_image_stem: Option<String>,
    titles: Vec<WiiuZipTitle>,
}

impl WiiuZipSummary {
    fn is_addon_only(&self) -> bool {
        !self.has_single_image
            && !self.titles.is_empty()
            && self
                .titles
                .iter()
                .all(|t| matches!(t.kind, WiiuTitleKind::Update | WiiuTitleKind::Dlc | WiiuTitleKind::System))
    }

    fn primary_base_title(&self) -> Option<&WiiuZipTitle> {
        self.titles
            .iter()
            .filter(|t| !matches!(t.kind, WiiuTitleKind::Update | WiiuTitleKind::Dlc | WiiuTitleKind::System))
            .min_by_key(|t| {
                let kind_rank = match t.kind {
                    WiiuTitleKind::Base => 0u8,
                    WiiuTitleKind::Demo => 1,
                    WiiuTitleKind::Homebrew => 2,
                    _ => 3,
                };
                let fmt_rank = if t.is_loadiine {
                    0u8
                } else if t.has_tik {
                    1
                } else {
                    2
                };
                (kind_rank, fmt_rank, std::cmp::Reverse(t.version), t.dir_name.clone())
            })
    }
}

fn inspect_wiiu_zip(path: &Path) -> Option<WiiuZipSummary> {
    use std::collections::{HashMap, HashSet};
    use std::io::Read;
    const MAX_META_XML_BYTES: u64 = 2 * 1024 * 1024;

    let file = fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut summary = WiiuZipSummary::default();

    let mut nus_tmd: HashMap<String, (String, Vec<u8>)> = HashMap::new();
    let mut nus_payload: HashSet<String> = HashSet::new();
    let mut nus_tik: HashSet<String> = HashSet::new();
    let mut loadiine_code_roots: HashMap<String, String> = HashMap::new();
    let mut loadiine_aux_roots: HashSet<String> = HashSet::new();
    let mut app_xml_by_root: HashMap<String, String> = HashMap::new();
    let mut meta_xml_by_root: HashMap<String, String> = HashMap::new();

    for idx in 0..archive.len() {
        let Ok(entry) = archive.by_index(idx) else {
            continue;
        };
        if !entry.is_file() {
            continue;
        }
        let raw_norm = entry.name().replace('\\', "/");
        let trimmed = raw_norm.trim_start_matches("./").trim_end_matches('/');
        if trimmed.is_empty() || trimmed.split('/').any(|s| s == "__MACOSX" || s == "..") {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let (parent_lower, file_lower) = match lower.rsplit_once('/') {
            Some((p, f)) => (p, f),
            None => ("", lower.as_str()),
        };
        let parent_orig = match trimmed.rsplit_once('/') {
            Some((p, _)) => p,
            None => "",
        };

        if [".wua", ".wud", ".wux"]
            .iter()
            .any(|ext| file_lower.ends_with(ext))
        {
            summary.has_single_image = true;
            if summary.single_image_stem.is_none() {
                let file_part = trimmed.rsplit('/').next().unwrap_or(trimmed);
                if let Some((stem, _)) = file_part.rsplit_once('.') {
                    let stem = stem.trim();
                    if !stem.is_empty() {
                        summary.single_image_stem = Some(stem.to_owned());
                    }
                }
            }
        }

        if file_lower == "title.tmd" {
            let mut buf = Vec::new();
            if entry.take(4096).read_to_end(&mut buf).is_ok() {
                let dir_name = parent_orig
                    .rsplit('/')
                    .next()
                    .unwrap_or(parent_orig)
                    .trim()
                    .to_owned();
                nus_tmd
                    .entry(parent_lower.to_owned())
                    .or_insert((dir_name, buf));
            }
        } else if file_lower == "title.tik" {
            nus_payload.insert(parent_lower.to_owned());
            nus_tik.insert(parent_lower.to_owned());
        } else if file_lower.ends_with(".app") {
            nus_payload.insert(parent_lower.to_owned());
        } else if file_lower.ends_with(".rpx") || file_lower == "app.xml" {
            let root_lower = if let Some((r, d)) = parent_lower.rsplit_once('/') {
                (d == "code").then_some(r.to_owned())
            } else {
                (parent_lower == "code").then(String::new)
            };
            if let Some(root_l) = root_lower {
                let root_orig = parent_orig
                    .rsplit_once('/')
                    .map(|(r, _)| r.rsplit('/').next().unwrap_or(r))
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                loadiine_code_roots.entry(root_l.clone()).or_insert(root_orig);
                if file_lower == "app.xml" {
                    let mut xml = String::new();
                    if entry.take(64 * 1024).read_to_string(&mut xml).is_ok() {
                        app_xml_by_root.insert(root_l, xml);
                    }
                }
            }
        } else if file_lower == "meta.xml" {
            let root_lower = if let Some((r, d)) = parent_lower.rsplit_once('/') {
                (d == "meta").then_some(r.to_owned())
            } else {
                (parent_lower == "meta").then(String::new)
            };
            if let Some(root_l) = root_lower {
                loadiine_aux_roots.insert(root_l.clone());
                let mut xml = String::new();
                if entry.take(MAX_META_XML_BYTES).read_to_string(&mut xml).is_ok() {
                    meta_xml_by_root.insert(root_l, xml);
                }
            }
        }

        if let Some(root) = lower.strip_suffix("/content") {
            loadiine_aux_roots.insert(root.to_owned());
        } else if lower == "content" {
            loadiine_aux_roots.insert(String::new());
        } else if let Some((root, _)) = lower.split_once("/content/") {
            loadiine_aux_roots.insert(root.to_owned());
        } else if lower.starts_with("content/") {
            loadiine_aux_roots.insert(String::new());
        }
    }

    let zip_stem_hint = path
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| extract_title_id_hint("wiiu", s));

    for (root_l, dir_name) in loadiine_code_roots {
        if !loadiine_aux_roots.contains(&root_l) {
            continue;
        }
        let app_info = app_xml_by_root
            .get(&root_l)
            .map(|xml| parse_wiiu_app_xml(xml))
            .unwrap_or((None, None));
        let meta_info = meta_xml_by_root
            .get(&root_l)
            .map(|xml| parse_wiiu_meta_xml(xml))
            .unwrap_or((None, None));
        let meta_title = meta_xml_by_root
            .get(&root_l)
            .and_then(|xml| parse_meta_xml_title(xml));
        let tid = app_info
            .0
            .or(meta_info.0)
            .or_else(|| extract_title_id_hint("wiiu", &dir_name))
            .or_else(|| {
                if root_l.is_empty() {
                    zip_stem_hint.clone()
                } else {
                    None
                }
            });
        let ver = app_info.1.or(meta_info.1).unwrap_or(0);
        let kind = tid
            .as_deref()
            .map(classify_wiiu_title_id)
            .unwrap_or(WiiuTitleKind::Unknown);
        summary.titles.push(WiiuZipTitle {
            dir_name,
            title_id: tid,
            kind,
            version: ver,
            meta_title,
            is_loadiine: true,
            has_tik: true,
        });
    }

    for (dir_l, (dir_name, tmd_buf)) in nus_tmd {
        if !nus_payload.contains(&dir_l) {
            continue;
        }
        let (tid, ver) = match parse_tmd_info(&tmd_buf) {
            Some((t, v)) => (Some(t), v),
            None => (
                extract_title_id_hint("wiiu", &dir_name).or_else(|| {
                    if dir_l.is_empty() {
                        zip_stem_hint.clone()
                    } else {
                        None
                    }
                }),
                0,
            ),
        };
        let kind = tid
            .as_deref()
            .map(classify_wiiu_title_id)
            .unwrap_or(WiiuTitleKind::Unknown);
        summary.titles.push(WiiuZipTitle {
            dir_name,
            title_id: tid,
            kind,
            version: ver,
            meta_title: None,
            is_loadiine: false,
            has_tik: nus_tik.contains(&dir_l),
        });
    }

    Some(summary)
}

fn is_wiiu_addon_only_zip(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        && platforms::sniff_zip_platform(path) == Some("wiiu")
        && inspect_wiiu_zip(path).is_some_and(|s| s.is_addon_only())
}

fn wiiu_title_from_zip(path: &Path) -> Option<String> {
    let summary = inspect_wiiu_zip(path)?;
    if let Some(base) = summary.primary_base_title() {
        if let Some(t) = &base.meta_title {
            return Some(t.clone());
        }
        if !base.dir_name.is_empty() {
            return Some(base.dir_name.clone());
        }
    }
    summary.single_image_stem
}

fn read_wiiu_title_id_from_zip(path: &Path) -> Option<String> {
    let summary = inspect_wiiu_zip(path)?;
    summary
        .primary_base_title()
        .and_then(|t| t.title_id.clone())
        .or_else(|| {
            summary
                .titles
                .iter()
                .find_map(|t| t.title_id.clone())
        })
}

fn resolve_wiiu_raw_title_id(path: &Path) -> Option<String> {
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
    {
        if let (Some(tid), _) = platforms::resolve_wiiu_nus_info(path) {
            return Some(tid);
        }
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext == "rpx" {
        if path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("code"))
        {
            if let Some(root) = path.parent().and_then(|p| p.parent()) {
                if let (Some(tid), _) = platforms::resolve_wiiu_loadiine_info(root) {
                    return Some(tid);
                }
            }
        }
    } else if ext == "zip" {
        if let Some(tid) = read_wiiu_title_id_from_zip(path) {
            return Some(tid);
        }
    } else if ext == "wua" {
        if let Some(tid) = crate::cover_extract::extract_wua_title_id(path) {
            return Some(tid);
        }
    }
    extract_path_wiiu_title_id_hint(path)
}

fn extract_path_wiiu_title_id_hint(path: &Path) -> Option<String> {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if let Some(tid) = extract_title_id_hint("wiiu", name) {
            return Some(tid);
        }
    }
    let mut cur = path.parent();
    for _ in 0..3 {
        let Some(dir) = cur else { break };
        if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
            if let Some(tid) = extract_title_id_hint("wiiu", name) {
                return Some(tid);
            }
        }
        cur = dir.parent();
    }
    None
}

fn resolve_wiiu_base_title_id(path: &Path) -> Option<String> {
    resolve_wiiu_raw_title_id(path).and_then(|tid| wiiu_base_title_id(&tid))
}

fn resolve_wiiu_base_title_id_any(path: &Path) -> Option<String> {
    if let Some(tid) = resolve_wiiu_base_title_id(path) {
        return Some(tid);
    }
    extract_path_wiiu_title_id_hint(path).and_then(|tid| wiiu_base_title_id(&tid))
}

fn merge_loser_into_winner(winner: &mut GameEntry, loser: &GameEntry) {
    winner.favorite |= loser.favorite;
    winner.last_played_at = winner.last_played_at.max(loser.last_played_at);
    let loser_custom = loser
        .cover_path
        .as_ref()
        .is_some_and(|p| p.to_string_lossy().contains(".custom.") && p.exists());
    let winner_custom = winner
        .cover_path
        .as_ref()
        .is_some_and(|p| p.to_string_lossy().contains(".custom.") && p.exists());
    let winner_has_cover = winner.cover_path.as_ref().is_some_and(|p| p.exists());
    if (loser_custom && !winner_custom)
        || (!winner_has_cover && loser.cover_path.as_ref().is_some_and(|p| p.exists()))
    {
        winner.cover_path = loser.cover_path.clone();
    }
    let loser_auto_title = wiiu_title(&loser.path).unwrap_or_else(|| default_title(&loser.path));
    let winner_auto_title = wiiu_title(&winner.path).unwrap_or_else(|| default_title(&winner.path));
    if loser.title != default_title(&loser.path)
        && loser.title != loser_auto_title
        && (winner.title == default_title(&winner.path) || winner.title == winner_auto_title)
    {
        winner.title = loser.title.clone();
    }
}

/// 从 Sony `\0PSF` (`param.sfo`) 二进制解析游戏标题（优先 `TITLE`，其次 `STITLE`）。
fn parse_sfo_title(bytes: &[u8]) -> Option<String> {
    retrobox_domain::save::parse_param_sfo_field(bytes, &["TITLE", "STITLE"])
}

fn read_sfo_from_zip(path: &Path) -> Option<Vec<u8>> {
    const MAX_SFO_BYTES: u64 = 2 * 1024 * 1024;
    let file = fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    for idx in 0..archive.len() {
        let Ok(entry) = archive.by_index(idx) else {
            continue;
        };
        if !entry.is_file() {
            continue;
        }
        let norm = entry.name().replace('\\', "/").to_ascii_lowercase();
        if norm != "sce_sys/param.sfo" && !norm.ends_with("/sce_sys/param.sfo") {
            continue;
        }
        use std::io::Read;
        let mut sfo = Vec::new();
        if entry.take(MAX_SFO_BYTES).read_to_end(&mut sfo).is_ok() {
            return Some(sfo);
        }
    }
    None
}

/// 从容器归档（`.vpk`/`.zip` 的 `param.sfo`、`.wua` ZArchive、NUS `title.tmd` 或 Wii U `.zip`）提取 PSV/Wii U 标题编号。
pub fn extract_scoped_title_id(path: &Path, platform: &str) -> Option<String> {
    match platform {
        "psv" => read_sfo_from_zip(path)
            .and_then(|sfo| retrobox_domain::save::parse_param_sfo_field(&sfo, &["TITLE_ID"]))
            .and_then(|raw| retrobox_domain::save::normalize_psv_title_id(&raw)),
        "wiiu" => {
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
            {
                use std::io::Read;
                let mut buf = Vec::new();
                if let Ok(file) = fs::File::open(path) {
                    if file.take(4096).read_to_end(&mut buf).is_ok() {
                        if let Some(tid) = retrobox_domain::save::parse_tmd_title_id(&buf) {
                            return Some(tid);
                        }
                    }
                }
            }
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            {
                return read_wiiu_title_id_from_zip(path);
            }
            crate::cover_extract::extract_wua_title_id(path)
        }
        _ => None,
    }
}

fn psv_title(path: &Path) -> Option<String> {
    const MAX_SFO_BYTES: u64 = 2 * 1024 * 1024;
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("eboot.bin"))
    {
        if let Some(dir) = path.parent() {
            if let Some(sce_sys) = find_ci_child(dir, "sce_sys").filter(|p| p.is_dir()) {
                if let Some(sfo_path) =
                    find_ci_child(&sce_sys, "param.sfo").filter(|p| p.is_file())
                {
                    if let Ok(file) = fs::File::open(&sfo_path) {
                        use std::io::Read;
                        let mut sfo = Vec::new();
                        if file.take(MAX_SFO_BYTES).read_to_end(&mut sfo).is_ok() {
                            if let Some(title) = parse_sfo_title(&sfo) {
                                return Some(title);
                            }
                        }
                    }
                }
            }
            if let Some(dir_name) = dir.file_name().and_then(|n| n.to_str()) {
                return Some(dir_name.to_owned());
            }
        }
        return None;
    }

    read_sfo_from_zip(path).and_then(|sfo| parse_sfo_title(&sfo))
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

/// 只读文件前 1 MiB（校验头用途；各平台魔数均位于文件头部）。
fn rom_head(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let file = fs::File::open(path)?;
    let mut head = Vec::new();
    file.take(platforms::ROM_HEAD_BYTES).read_to_end(&mut head)?;
    Ok(head)
}
fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// 解码 TSV 路径字段，并自愈旧版多轮 `.replace` 转义 bug 导致的反斜杠后控制字符损坏
/// （如 `Z:\oldgame\<LF>64`、`Z:\oldgame\<TAB>g16` 等自动还原为 `\n64`、`\tg16`）。
fn unescape_tsv_path(value: &str) -> PathBuf {
    let decoded = unescape(value);
    if !decoded.contains('\\')
        || (!decoded.contains('\n') && !decoded.contains('\t') && !decoded.contains('\r'))
    {
        return PathBuf::from(decoded);
    }
    let mut healed = String::with_capacity(decoded.len());
    let mut prev_backslash = false;
    for ch in decoded.chars() {
        if prev_backslash {
            match ch {
                '\n' => {
                    healed.push('n');
                    prev_backslash = false;
                    continue;
                }
                '\t' => {
                    healed.push('t');
                    prev_backslash = false;
                    continue;
                }
                '\r' => {
                    healed.push('r');
                    prev_backslash = false;
                    continue;
                }
                _ => {}
            }
        }
        healed.push(ch);
        prev_backslash = ch == '\\';
    }
    PathBuf::from(healed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fuzzy_subsequence_matches_when_substring_misses() {
        assert_eq!(fuzzy_match_score("ysiv", "ys iv the dawn of ys"), Some(3));
        assert_eq!(fuzzy_match_score("ysiv", "cabal joystick"), None); // 首字符不在词首
        assert_eq!(fuzzy_match_score("doa", "dead or alive ++"), Some(2)); // 词首子序列
        assert_eq!(substring_match_score("ys", "ys iv"), Some(0));
        assert_eq!(substring_match_score("iv", "ys iv"), Some(1));
        assert_eq!(substring_match_score("zz", "ys iv"), None);
        // 前面有同首字母干扰词时仍应找到后面的词首命中 / 更优词首命中
        assert_eq!(
            fuzzy_match_score("ysiv", "yakuza zero special: ys iv"),
            Some(3)
        );
        assert_eq!(
            fuzzy_match_score("doa", "doomsday: dead or alive"),
            Some(2)
        );
    }

    #[test]
    fn filter_falls_back_to_fuzzy_only_without_substring_hits() {
        let mut lib = GameLibrary {
            removed_covers: Default::default(),
            index_path: PathBuf::from("/tmp/none"),
            entries: vec![],
            wiiu_addons: vec![],
        };
        let mk = |t: &str| GameEntry {
            id: format!("id-{t}"), title: t.to_owned(), platform: "pce".into(),
            path: PathBuf::from(t), sha256: String::new(), size: 0, modified_at: 0,
            cover_path: None, favorite: false, last_played_at: 0,
        };
        lib.entries.push(mk("Ys IV The Dawn of Ys CN"));
        lib.entries.push(mk("Dead Or Alive ++"));
        lib.entries.push(mk("Cabal Joystick"));
        assert_eq!(lib.filter("ysiv", None, false, false).len(), 1);
        assert_eq!(lib.filter("ysiv", None, false, false)[0].title, "Ys IV The Dawn of Ys CN");
        // 有子串命中时不出 fuzzy 噪声
        assert_eq!(lib.filter("dead", None, false, false).len(), 1);
    }

    #[test]
    fn limited_recent_matches_stable_order_including_ties() {
        let library = GameLibrary {
            removed_covers: Default::default(),
            index_path: PathBuf::new(),
            entries: (0..100).map(|i| GameEntry {
                id: i.to_string(),
                title: format!("Game {}", i % 3),
                platform: "nes".into(),
                path: PathBuf::new(),
                sha256: String::new(),
                size: 0,
                modified_at: 0,
                cover_path: None,
                favorite: false,
                last_played_at: i % 5,
            }).collect(),
            wiiu_addons: Vec::new(),
        };
        let sorted = library.filter("", None, false, true);
        for limit in [0, 1, 6, 18, 100, usize::MAX] {
            assert_eq!(library.recent_entries(limit), sorted[..limit.min(sorted.len())]);
        }
    }

    #[test]
    fn home_recent_deduplicates_same_game_and_caps_at_limit() {
        let mut entries = vec![
            GameEntry {
                id: "nes-old".into(),
                title: "Nova the Squirrel (USA)".into(),
                platform: "nes".into(),
                path: PathBuf::from("/roms/Nova (USA).nes"),
                sha256: "aa".into(),
                size: 1,
                modified_at: 200,
                cover_path: None,
                favorite: false,
                last_played_at: 100,
            },
            GameEntry {
                id: "nes-new".into(),
                title: "Nova the Squirrel (CN)".into(),
                platform: "nes".into(),
                path: PathBuf::from("/roms/Nova (CN).nes"),
                sha256: "bb".into(),
                size: 1,
                modified_at: 150,
                cover_path: None,
                favorite: false,
                last_played_at: 500,
            },
            GameEntry {
                id: "nes-dup-unplayed".into(),
                title: "Contra (1)".into(),
                platform: "nes".into(),
                path: PathBuf::from("/roms/Contra (1).nes"),
                sha256: "cc".into(),
                size: 1,
                modified_at: 10,
                cover_path: None,
                favorite: false,
                last_played_at: 0,
            },
            GameEntry {
                id: "nes-clean-unplayed".into(),
                title: "Contra".into(),
                platform: "nes".into(),
                path: PathBuf::from("/roms/Contra.nes"),
                sha256: "dd".into(),
                size: 1,
                modified_at: 10,
                cover_path: None,
                favorite: false,
                last_played_at: 0,
            },
        ];
        for i in 0..25 {
            entries.push(GameEntry {
                id: format!("g-{i:02}"),
                title: format!("Unique Game {i:02}"),
                platform: "gba".into(),
                path: PathBuf::from(format!("/roms/u{i:02}.gba")),
                sha256: format!("{i:064x}"),
                size: 1,
                modified_at: i as u64,
                cover_path: None,
                favorite: false,
                last_played_at: 1000 + i as u64,
            });
        }
        let lib = GameLibrary {
            removed_covers: Default::default(),
            index_path: PathBuf::new(),
            entries,
            wiiu_addons: Vec::new(),
        };
        let home = lib.home_recent_entries(retrobox_domain::recent::HOME_RECENT_LIMIT);
        assert_eq!(home.len(), 20);
        assert!(home.iter().all(|e| e.id != "nes-old"));
        assert!(home.iter().all(|e| e.id != "nes-dup-unplayed"));

        let small = GameLibrary {
            removed_covers: Default::default(),
            index_path: PathBuf::new(),
            entries: lib.entries[..4].to_vec(),
            wiiu_addons: Vec::new(),
        }
        .home_recent_entries(retrobox_domain::recent::HOME_RECENT_LIMIT);
        let ids: Vec<_> = small.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["nes-new", "nes-clean-unplayed"]);
    }

    #[test]
    fn bios_files_are_not_scanned_as_games() {
        assert!(is_bios_file(Path::new("/x/[BIOS]Super CD-ROM System (CN) (3.0_v2).pce")));
        assert!(is_bios_file(Path::new("/x/syscard3.pce")));
        assert!(is_bios_file(Path::new("/x/bios/scph5500.bin")));
        #[cfg(windows)]
        assert!(is_bios_file(Path::new(r"C:\x\BIOS\scph5500.bin")));
        assert!(!is_bios_file(Path::new("/x/Ys IV The Dawn of Ys CN.cue")));
    }

    #[test]
    fn numbered_duplicate_prefers_the_clean_name() {
        assert!(is_numbered_duplicate(Path::new("/x/Ys IV The Dawn of Ys CN(1).cue")));
        assert!(is_numbered_duplicate(Path::new("/x/foo (1).png")));
        assert!(!is_numbered_duplicate(Path::new("/x/Ys IV The Dawn of Ys CN.cue")));
        assert!(is_numbered_duplicate(Path::new("/x/foo (1) (2).cue")));
        assert!(!is_numbered_duplicate(Path::new("/x/Game ().cue")));
        assert!(!is_numbered_duplicate(Path::new("/x/Doom (1993).cue")));
    }

    #[test]
    fn upsert_entry_cleans_legacy_numbered_title_even_with_clean_path() {
        let mut catalog = GameLibrary::open(temp_dir().join("index.tsv")).unwrap();
        let clean = |title: &str, path: &str| GameEntry {
            id: "pce-same".into(),
            title: title.into(),
            platform: "pce".into(),
            path: PathBuf::from(path),
            sha256: "abc123".into(),
            size: 0,
            modified_at: 0,
            cover_path: None,
            favorite: false,
            last_played_at: 0,
        };
        // 既有条目路径已干净但 title 仍带 (1)
        catalog.upsert_entry(clean("Ys IV(1)", "/x/Ys IV.cue"));
        // 再次扫描干净路径不应被 *existing = entry 覆写回 "Ys IV(1)"
        catalog.upsert_entry(clean("Ys IV", "/x/Ys IV.cue"));
        assert_eq!(catalog.entries()[0].title, "Ys IV");

        // 即使再次扫到 X(1).cue，干净条目上的旧 (1) 标题也应顺便清理且路径保持干净
        catalog.entries[0].title = "Ys IV (1)".into();
        catalog.upsert_entry(clean("Ys IV (1)", "/x/Ys IV (1).cue"));
        assert_eq!(catalog.entries()[0].path, PathBuf::from("/x/Ys IV.cue"));
        assert_eq!(catalog.entries()[0].title, "Ys IV");

        // 非 "(1)" 形态的合法标题（如续作数字）不应被误改
        catalog.entries[0].title = "Ys IV 2".into();
        catalog.upsert_entry(clean("Ys IV", "/x/Ys IV.cue"));
        assert_eq!(catalog.entries()[0].title, "Ys IV 2");
    }

    #[test]
    fn prune_bios_entries_removes_only_bios() {
        let mut catalog = GameLibrary::open(temp_dir().join("index.tsv")).unwrap();
        let mk = |path: &str| GameEntry {
            id: format!("id-{}", path.len()),
            title: path.to_owned(),
            platform: "pce".into(),
            path: PathBuf::from(path),
            sha256: String::new(),
            size: 0,
            modified_at: 0,
            cover_path: None,
            favorite: false,
            last_played_at: 0,
        };
        catalog.upsert_entry(mk("/x/[BIOS]Super CD-ROM System.pce"));
        catalog.upsert_entry(mk("/x/Ys IV The Dawn of Ys CN.cue"));
        assert_eq!(catalog.prune_bios_entries(), 1);
        assert_eq!(catalog.entries().len(), 1);
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "retrobox-library-{}-{}",
            std::process::id(),
            rand::random::<u128>()
        ))
    }
    #[test]
    fn bulk_removal_preserves_sources_and_survives_reopen() {
        let root = temp_dir();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("test.nes");
        let mut bytes = b"NES\x1a".to_vec();
        bytes.resize(16 + 16 * 1024, 0);
        fs::write(&path, &bytes).unwrap();
        let original = root.join("test.png");
        fs::write(&original, b"cover").unwrap();
        let index = root.join("index.tsv");
        let mut lib = GameLibrary::open(&index).unwrap();
        let entry = GameLibrary::build_entry(&path).unwrap();
        lib.upsert_entry(entry.clone());
        lib.toggle_favorite(&entry.id).unwrap();
        let cached = lib.set_custom_cover(&entry.id, Some(&original)).unwrap().unwrap();
        let other = lib.cache_dir().join("keep.png");
        fs::write(&other, b"other").unwrap();
        let tmp = index.with_extension("tmp");
        fs::create_dir(&tmp).unwrap();
        assert!(lib.remove_all_covers().is_err());
        assert!(lib.remove_all_games().is_err());
        assert_eq!(lib.entries()[0].cover_path.as_ref(), Some(&cached));
        assert!(cached.exists());
        fs::remove_dir(tmp).unwrap();
        assert_eq!(lib.remove_all_covers().unwrap(), 1);
        lib.clear_cover_files().unwrap();
        assert!(!cached.exists() && other.exists() && original.exists());
        let mut lib = GameLibrary::open(&index).unwrap();
        assert!(lib.entries()[0].favorite);
        assert!(!lib.apply_metadata(&entry.id, None, None, Some(original.clone())));
        assert_eq!(lib.apply_backfilled_covers(&[(entry.id.clone(), original.clone())]), 0);
        lib.upsert_entry(entry.clone());
        assert!(lib.entries()[0].cover_path.is_none());
        lib.resume_cover_fetch().unwrap();
        let mut lib = GameLibrary::open(&index).unwrap();
        assert_eq!(lib.apply_backfilled_covers(&[(entry.id, original.clone())]), 1);
        assert_eq!(lib.remove_all_games().unwrap(), 1);
        assert!(GameLibrary::open(&index).unwrap().entries().is_empty());
        assert!(original.exists() && path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_scan_root_and_failed_favorite_write_are_recoverable() {
        let root = temp_dir();
        assert!(GameLibrary::try_collect_rom_paths(&root).is_err());
        fs::create_dir_all(&root).unwrap();
        let path = root.join("test.nes");
        let mut bytes = b"NES\x1a".to_vec();
        bytes.resize(16 + 16 * 1024, 0);
        fs::write(&path, &bytes).unwrap();
        let entry = GameLibrary::entry_from_bytes(&path, &bytes).unwrap();
        assert_eq!(GameLibrary::build_entry(&path).unwrap(), entry);
        let mut catalog = GameLibrary::open(root.join("index.tsv")).unwrap();
        catalog.upsert_entry(entry.clone());
        fs::create_dir(root.join("index.tsv")).unwrap();
        assert!(catalog.toggle_favorite(&entry.id).is_err());
        assert!(!catalog.entries()[0].favorite);
        fs::remove_dir_all(root).unwrap();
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
        assert!(!library.apply_metadata(&original.id, None, None, None));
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

    #[test]
    fn rescanning_same_path_migrates_changed_platform_id() {
        let root = temp_dir();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("zelda.iso");
        let mut bytes = vec![0u8; 0x20];
        bytes[0x1C..0x20].copy_from_slice(&[0xC2, 0x33, 0x9F, 0x3D]);
        bytes.resize(8192, 0);
        fs::write(&path, &bytes).unwrap();

        let gc = GameLibrary::entry_from_bytes(&path, &bytes).unwrap();
        assert_eq!(gc.platform, "gc");
        let mut old = gc.clone();
        old.id = format!("psp-{:.16}", gc.sha256);
        old.platform = "psp".to_owned();
        old.title = "保留标题".to_owned();
        old.favorite = true;

        let mut catalog = GameLibrary::open(root.join("index.tsv")).unwrap();
        assert!(catalog.upsert_entry(old));
        assert!(catalog.upsert_entry(gc.clone()));
        assert_eq!(catalog.entries().len(), 1);
        assert_eq!(catalog.entries()[0].id, gc.id);
        assert_eq!(catalog.entries()[0].platform, "gc");
        assert_eq!(catalog.entries()[0].title, "保留标题");
        assert!(catalog.entries()[0].favorite);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn set_custom_cover_bytes_writes_and_persists() {
        let root = temp_dir();
        fs::create_dir_all(&root).unwrap();
        let rom_path = root.join("mario.nes");
        let mut rom = b"NES\x1a".to_vec();
        rom.resize(16 + 16 * 1024, 2);
        fs::write(&rom_path, &rom).unwrap();
        let entry = GameLibrary::entry_from_bytes(&rom_path, &rom).unwrap();
        let game_id = entry.id.clone();

        let index = root.join("index.tsv");
        let mut catalog = GameLibrary::open(&index).unwrap();
        catalog.upsert_entry(entry);

        let png_v1 = b"\x89PNG\r\n\x1a\ncover-v1";
        let path1 = catalog
            .set_custom_cover_bytes(&game_id, ".png", png_v1)
            .unwrap()
            .expect("cover path");
        assert!(path1.to_string_lossy().ends_with(".custom.png"));
        assert_eq!(fs::read(&path1).unwrap(), png_v1);
        assert!(!path1.with_extension("tmp").exists());

        let png_v2 = b"\x89PNG\r\n\x1a\ncover-v2";
        let path2 = catalog
            .set_custom_cover_bytes(&game_id, "png", png_v2)
            .unwrap()
            .expect("overwritten cover path");
        assert_eq!(path1, path2);
        assert_eq!(fs::read(&path2).unwrap(), png_v2);
        assert_eq!(
            catalog.entries()[0].cover_path.as_deref(),
            Some(path2.as_path())
        );

        let missing = catalog
            .set_custom_cover_bytes("non-existent-id", "png", png_v2)
            .unwrap();
        assert!(missing.is_none());

        let reloaded = GameLibrary::open(&index).unwrap();
        assert_eq!(
            reloaded.entries()[0].cover_path.as_deref(),
            Some(path2.as_path())
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn windows_paths_with_n_r_t_subfolders_roundtrip_and_heal_legacy_tsv() {
        let root = temp_dir();
        fs::create_dir_all(&root).unwrap();
        let index = root.join("library.tsv");

        let n64 = r"Z:\Volumes\bit2t\oldgame\n64\test.z64";
        let ngc = r"Z:\Volumes\bit2t\oldgame\ngc\wind.iso";
        let tg16 = r"Z:\Volumes\bit2t\oldgame\tg16\bonk.pce";
        let rom_dir = r"C:\roms\retro\game.nes";
        for p in [n64, ngc, tg16, rom_dir] {
            let escaped = escape(p);
            assert_eq!(unescape_tsv_path(&escaped), PathBuf::from(p));
        }

        // 旧版在写入曾损坏过的库时会在 TSV 中产出 `\\\n` / `\\\t` / `\\\r`（例如 `\\oldgame\\\n64`）
        let corrupted_tsv = concat!(
            "n64-1\tN64 Title\tn64\tZ:\\\\Volumes\\\\bit2t\\\\oldgame\\\\\\n64\\\\test.z64\tabcd\t10\t1\t\t0\t0\n",
            "gc-1\tGC Title\tgc\tZ:\\\\Volumes\\\\bit2t\\\\oldgame\\\\\\ngc\\\\wind.iso\tabcd\t10\t1\t\t0\t0\n",
            "pce-1\tTG16 Title\tpce\tZ:\\\\Volumes\\\\bit2t\\\\oldgame\\\\\\tg16\\\\bonk.pce\tabcd\t10\t1\t\t0\t0\n",
            "nes-1\tRetro\tnes\tC:\\\\roms\\\\\\retro\\\\game.nes\tabcd\t10\t1\t\t0\t0\n",
        );
        fs::write(&index, corrupted_tsv).unwrap();

        let library = GameLibrary::open(&index).unwrap();
        assert_eq!(library.entries()[0].path.to_str(), Some(n64));
        assert_eq!(library.entries()[1].path.to_str(), Some(ngc));
        assert_eq!(library.entries()[2].path.to_str(), Some(tg16));
        assert_eq!(library.entries()[3].path.to_str(), Some(rom_dir));

        library.save().unwrap();
        let reloaded = GameLibrary::open(&index).unwrap();
        assert_eq!(reloaded.entries()[0].path.to_str(), Some(n64));
        assert_eq!(reloaded.entries()[1].path.to_str(), Some(ngc));
        let _ = fs::remove_dir_all(root);
    }

    fn fake_param_sfo(title: &str) -> Vec<u8> {
        let mut sfo = Vec::new();
        let key_table = b"TITLE\0";
        let mut data = title.as_bytes().to_vec();
        data.push(0);
        let key_table_start = 20u32 + 16u32;
        let data_table_start = key_table_start + key_table.len() as u32;

        sfo.extend_from_slice(b"\0PSF");
        sfo.extend_from_slice(&0x00000101u32.to_le_bytes());
        sfo.extend_from_slice(&key_table_start.to_le_bytes());
        sfo.extend_from_slice(&data_table_start.to_le_bytes());
        sfo.extend_from_slice(&1u32.to_le_bytes());

        // 16-byte index entry for TITLE (UTF-8 = 0x0204)
        sfo.extend_from_slice(&0u16.to_le_bytes());
        sfo.extend_from_slice(&0x0204u16.to_le_bytes());
        sfo.extend_from_slice(&(data.len() as u32).to_le_bytes());
        sfo.extend_from_slice(&(data.len() as u32).to_le_bytes());
        sfo.extend_from_slice(&0u32.to_le_bytes());

        sfo.extend_from_slice(key_table);
        sfo.extend_from_slice(&data);
        sfo
    }

    #[test]
    fn psv_scan_reads_sfo_title_extracts_icon0_and_skips_firmware_dirs() {
        use std::io::Write;
        let root = temp_dir();
        let index = root.join("library.tsv");

        // 1. Unlocked NoNpDrm title folder
        let nonpdrm = root.join("roms/PCSA00017");
        fs::create_dir_all(nonpdrm.join("sce_sys")).unwrap();
        let mut dummy_eboot = b"SCE\0dummy_eboot".to_vec();
        dummy_eboot.resize(128, 0xAA);
        fs::write(nonpdrm.join("eboot.bin"), &dummy_eboot).unwrap();
        fs::write(nonpdrm.join("sce_sys/param.sfo"), fake_param_sfo("Persona 4\nGolden")).unwrap();
        let icon_png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRvita_icon0";
        fs::write(nonpdrm.join("sce_sys/icon0.png"), icon_png).unwrap();
        // Nested zip/bin inside title dir must not be scanned as separate games
        fs::write(nonpdrm.join("sce_sys/inner.bin"), vec![0u8; 64]).unwrap();

        // 2. Standalone .vpk archive
        let vpk = root.join("roms/homebrew.vpk");
        {
            let f = fs::File::create(&vpk).unwrap();
            let mut z = zip::ZipWriter::new(f);
            z.start_file("eboot.bin", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(&vec![0u8; 300]).unwrap();
            z.start_file("sce_sys/param.sfo", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(&fake_param_sfo("VitaShell")).unwrap();
            z.start_file("sce_sys/icon0.png", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(icon_png).unwrap();
            z.finish().unwrap();
        }

        // 3. Nested NoNpDrm zip + mixed-case EBOOT.BIN/Sce_Sys folder
        let nested_zip = root.join("roms/gravity_rush.zip");
        {
            let f = fs::File::create(&nested_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            z.start_file("app/PCSA00011/eboot.bin", zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(&vec![0u8; 300]).unwrap();
            z.start_file(
                "app/PCSA00011/Sce_Sys/Param.Sfo",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            z.write_all(&fake_param_sfo("Gravity Rush")).unwrap();
            z.start_file(
                "app/PCSA00011/Sce_Sys/Icon0.Png",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            z.write_all(icon_png).unwrap();
            z.finish().unwrap();
        }
        let mixed_dir = root.join("roms/PCSA00099");
        fs::create_dir_all(mixed_dir.join("Sce_Sys")).unwrap();
        let mut mixed_eboot = b"SCE\0tearaway_eboot".to_vec();
        mixed_eboot.resize(128, 0xBB);
        fs::write(mixed_dir.join("EBOOT.BIN"), &mixed_eboot).unwrap();
        fs::write(mixed_dir.join("Sce_Sys/Param.Sfo"), fake_param_sfo("Tearaway")).unwrap();
        fs::write(mixed_dir.join("Sce_Sys/Icon0.Png"), icon_png).unwrap();

        // 4. Firmware .pup and vita3k/ux0 dirs must be ignored
        let fw_dir = root.join("roms/vita3k/ux0/app/NPXS10001/sce_sys");
        fs::create_dir_all(&fw_dir).unwrap();
        fs::write(fw_dir.parent().unwrap().join("eboot.bin"), b"SCE\0internal_sys_app").unwrap();
        fs::write(fw_dir.join("param.sfo"), fake_param_sfo("System Settings")).unwrap();
        fs::write(root.join("roms/PSP2UPDAT.PUP"), b"SCEUF\0\0\0firmware").unwrap();
        assert!(is_bios_file(&root.join("roms/PSP2UPDAT.PUP")));

        let mut lib = GameLibrary::open(&index).unwrap();
        let added = lib.scan_and_upsert(&root.join("roms")).unwrap();
        assert_eq!(added, 4);
        let titles: Vec<&str> = lib.entries().iter().map(|e| e.title.as_str()).collect();
        assert!(titles.contains(&"Persona 4 Golden"), "got {titles:?}");
        assert!(titles.contains(&"VitaShell"), "got {titles:?}");
        assert!(titles.contains(&"Gravity Rush"), "got {titles:?}");
        assert!(titles.contains(&"Tearaway"), "got {titles:?}");
        for entry in lib.entries() {
            assert_eq!(entry.platform, "psv");
            assert!(
                entry.cover_path.as_ref().is_some_and(|p| p.exists()),
                "expected extracted icon0 cover for {}",
                entry.title
            );
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn wiiu_scan_loadiine_nus_and_skips_mlc01() {
        let root = temp_dir();
        let index = root.join("library.tsv");

        // 1. Loadiine directory inside user's `roms/cemu/` folder (must scan)
        let loadiine = root.join("roms/cemu/Zelda_BOTW");
        fs::create_dir_all(loadiine.join("code")).unwrap();
        fs::create_dir_all(loadiine.join("content")).unwrap();
        fs::create_dir_all(loadiine.join("meta")).unwrap();
        let mut rpx = vec![0u8; 64];
        rpx[..9].copy_from_slice(&[0x7F, b'E', b'L', b'F', 1, 2, 1, 0xCA, 0xFE]);
        rpx[18..20].copy_from_slice(&0x0014u16.to_be_bytes());
        fs::write(loadiine.join("code/U-King.rpx"), &rpx).unwrap();
        fs::write(
            loadiine.join("meta/meta.xml"),
            "<menu><longname_en type=\"string\">The Legend of Zelda:\nBreath &amp; Wild</longname_en></menu>",
        )
        .unwrap();

        // 2. NUS unpacked directory (`title.tmd` + `.app`)
        let nus = root.join("roms/cemu/Mario Kart 8 [USA]");
        fs::create_dir_all(&nus).unwrap();
        let mut tmd = vec![0u8; 512];
        tmd[..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x04]);
        fs::write(nus.join("title.tmd"), &tmd).unwrap();
        fs::write(nus.join("00000001.app"), [0u8; 32]).unwrap();

        // 3. Standalone .rpx must use file stem rather than grandparent directory (`roms`)
        let mut standalone_rpx = rpx.clone();
        standalone_rpx.push(0x42);
        fs::write(root.join("roms/cemu/FastRacingNEO.rpx"), &standalone_rpx).unwrap();

        // 4. `mlc01` / `keys.txt` must be ignored
        let mlc_rpx = root.join("roms/cemu/mlc01/usr/title/00050000/1010ec00/code");
        fs::create_dir_all(&mlc_rpx).unwrap();
        fs::write(mlc_rpx.join("menu.rpx"), &rpx).unwrap();
        fs::write(root.join("roms/keys.txt"), b"abcd").unwrap();
        assert!(is_bios_file(&root.join("roms/keys.txt")));

        let mut lib = GameLibrary::open(&index).unwrap();
        let added = lib.scan_and_upsert(&root.join("roms")).unwrap();
        assert_eq!(added, 3);
        let titles: Vec<&str> = lib.entries().iter().map(|e| e.title.as_str()).collect();
        assert!(titles.contains(&"The Legend of Zelda: Breath & Wild"), "got {titles:?}");
        assert!(titles.contains(&"Mario Kart 8 [USA]"), "got {titles:?}");
        assert!(titles.contains(&"FastRacingNEO"), "got {titles:?}");
        for entry in lib.entries() {
            assert_eq!(entry.platform, "wiiu");
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn wiiu_zip_nus_and_loadiine_scan_title_id_and_migrate_from_arcade() {
        use std::io::Write;
        let root = temp_dir();
        let index = root.join("library.tsv");
        fs::create_dir_all(root.join("roms")).unwrap();

        // 1. WUP/NUS zip (like WIIUCH050.zip)
        let nus_zip = root.join("roms/WIIUCH050.zip");
        {
            let f = fs::File::create(&nus_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let mut tmd = vec![0u8; 0x200];
            tmd[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
            tmd[0x18C..0x194].copy_from_slice(&0x0005_0000_1014_3400u64.to_be_bytes());
            z.start_file(
                "WIIUCH050/Wind Waker HD [0005000010143400]/title.tmd",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            z.write_all(&tmd).unwrap();
            z.start_file(
                "WIIUCH050/Wind Waker HD [0005000010143400]/00000000.app",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            z.write_all(&[0u8; 64]).unwrap();
            z.finish().unwrap();
        }

        // 2. Loadiine zip with meta.xml + iconTex.png
        let loadiine_zip = root.join("roms/BOTW_pack.zip");
        {
            let f = fs::File::create(&loadiine_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let mut rpx = vec![0u8; 64];
            rpx[..9].copy_from_slice(&[0x7F, b'E', b'L', b'F', 1, 2, 1, 0xCA, 0xFE]);
            z.start_file("BOTW/code/U-King.rpx", zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(&rpx).unwrap();
            z.start_file("BOTW/meta/meta.xml", zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(
                b"<menu><title_id>00050000101C9400</title_id><longname_en>Breath of the Wild</longname_en></menu>",
            )
            .unwrap();
            z.start_file(
                "BOTW/meta/iconTex.png",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            z.write_all(b"\x89PNG\r\n\x1a\nfake_wiiu_icon").unwrap();
            z.finish().unwrap();
        }

        // Seed an old misclassified arcade entry for WIIUCH050.zip to verify migration upgrades title & platform
        let mut lib = GameLibrary::open(&index).unwrap();
        lib.upsert_entry(GameEntry {
            id: "arcade-old".into(),
            title: "WIIUCH050".into(),
            platform: "arcade".into(),
            path: nus_zip.clone(),
            sha256: "old".into(),
            size: 100,
            modified_at: 1,
            cover_path: None,
            favorite: true,
            last_played_at: 42,
        });

        let added = lib.scan_and_upsert(&root.join("roms")).unwrap();
        assert_eq!(added, 2);
        assert_eq!(lib.entries().len(), 2);

        let ww = lib.entries().iter().find(|e| e.path == nus_zip).unwrap();
        assert_eq!(ww.platform, "wiiu");
        assert_eq!(ww.title, "Wind Waker HD [0005000010143400]");
        assert!(ww.favorite);
        assert_eq!(ww.last_played_at, 42);
        assert_eq!(
            extract_scoped_title_id(&nus_zip, "wiiu").as_deref(),
            Some("0005000010143400")
        );

        let botw = lib
            .entries()
            .iter()
            .find(|e| e.path == loadiine_zip)
            .unwrap();
        assert_eq!(botw.platform, "wiiu");
        assert_eq!(botw.title, "Breath of the Wild");
        assert!(botw.cover_path.as_ref().is_some_and(|p| p.exists()));
        assert_eq!(
            extract_scoped_title_id(&loadiine_zip, "wiiu").as_deref(),
            Some("00050000101c9400")
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rescan_and_reconcile_prune_deleted_wiiu_duplicates_preserve_unmounted_and_drop_arcade_chd() {
        use std::io::Write;
        let root = temp_dir();
        let index = root.join("library.tsv");
        let mounted = root.join("mounted");
        let unmounted = root.join("unmounted_drive_not_present");
        fs::create_dir_all(mounted.join("wiiu")).unwrap();
        fs::create_dir_all(mounted.join("arcade/primrag2")).unwrap();

        // 1. Live Wii U zip
        let zip_path = mounted.join("wiiu/Wind Waker HD.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let mut tmd = vec![0u8; 0x200];
            tmd[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
            z.start_file(
                "WW/Wind Waker HD [0005000010143400]/title.tmd",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            z.write_all(&tmd).unwrap();
            z.start_file(
                "WW/Wind Waker HD [0005000010143400]/00000000.app",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            z.write_all(&[0u8; 64]).unwrap();
            z.finish().unwrap();
        }

        // 2. Existing arcade HDD CHD previously misclassified as PS1
        let chd_path = mounted.join("arcade/primrag2/primrag2.chd");
        let mut hdd_chd = vec![0u8; 124 + 16 + 32];
        hdd_chd[0..8].copy_from_slice(b"MComprHD");
        hdd_chd[8..12].copy_from_slice(&124u32.to_be_bytes());
        hdd_chd[12..16].copy_from_slice(&5u32.to_be_bytes());
        hdd_chd[48..56].copy_from_slice(&124u64.to_be_bytes());
        hdd_chd[60..64].copy_from_slice(&512u32.to_be_bytes());
        hdd_chd[124..128].copy_from_slice(b"GDDD");
        hdd_chd[128..132].copy_from_slice(&32u32.to_be_bytes());
        fs::write(&chd_path, &hdd_chd).unwrap();

        let mut lib = GameLibrary::open(&index).unwrap();
        // Deleted title.tmd entry in mounted folder (with favorite + last_played_at)
        lib.upsert_entry(GameEntry {
            id: "wiiu-deleted-tmd".into(),
            title: "Wind Waker HD [0005000010143400]".into(),
            platform: "wiiu".into(),
            path: mounted.join("wiiu/OldFolder/title.tmd"),
            sha256: "dead1".into(),
            size: 100,
            modified_at: 1,
            cover_path: None,
            favorite: true,
            last_played_at: 999,
        });
        // Missing entry in an UNMOUNTED folder (must NOT be removed!)
        lib.upsert_entry(GameEntry {
            id: "nes-unmounted".into(),
            title: "Mario (Unmounted)".into(),
            platform: "nes".into(),
            path: unmounted.join("mario.nes"),
            sha256: "unm1".into(),
            size: 100,
            modified_at: 1,
            cover_path: None,
            favorite: false,
            last_played_at: 50,
        });
        // Misclassified PS1 entry for primrag2.chd
        lib.upsert_entry(GameEntry {
            id: "ps1-primrag2".into(),
            title: "primrag2".into(),
            platform: "ps1".into(),
            path: chd_path.clone(),
            sha256: "chd1".into(),
            size: hdd_chd.len() as u64,
            modified_at: 1,
            cover_path: None,
            favorite: false,
            last_played_at: 0,
        });

        let added = lib.scan_and_upsert(&mounted).unwrap();
        assert_eq!(added, 1);
        assert_eq!(lib.entries().len(), 2);

        // Live Wii U entry inherited favorite + last_played_at from deleted title.tmd, and no ghost duplicate remains
        let wiiu_entries: Vec<&GameEntry> =
            lib.entries().iter().filter(|e| e.platform == "wiiu").collect();
        assert_eq!(wiiu_entries.len(), 1);
        assert_eq!(wiiu_entries[0].path, zip_path);
        assert!(wiiu_entries[0].favorite);
        assert_eq!(wiiu_entries[0].last_played_at, 999);

        // Non-optical arcade CHD was neither added nor kept in PS1
        assert!(!lib.entries().iter().any(|e| e.path == chd_path));
        // Unmounted drive entry was safely preserved
        assert!(lib.entries().iter().any(|e| e.id == "nes-unmounted"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn wiiu_scan_ignores_updates_dlc_deduplicates_base_and_indexes_addons() {
        use std::io::Write;
        let root = temp_dir();
        let index = root.join("library.tsv");
        let wiiu_dir = root.join("roms/wiiu");
        let botw_wrap = wiiu_dir.join("塞尔达传说 荒野之息[v208][DLC]");

        let mk_tmd = |tid: u64, ver: u16| -> Vec<u8> {
            let mut tmd = vec![0u8; 0x200];
            tmd[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
            tmd[0x18C..0x194].copy_from_slice(&tid.to_be_bytes());
            tmd[0x1DC..0x1DE].copy_from_slice(&ver.to_be_bytes());
            tmd
        };

        // 1. BOTW wrapper containing Base (00050000), Update v208 (0005000E), DLC (0005000C)
        let base_dir = botw_wrap.join("THE LEGEND OF ZELDA [00050000101C9300]");
        let upd_dir = botw_wrap.join("THE LEGEND OF ZELDA 0005000E101C9300 Update v208");
        let dlc_dir = botw_wrap.join("THE LEGEND OF ZELDA [0005000C101C9300]");
        for d in [&base_dir, &upd_dir, &dlc_dir] {
            fs::create_dir_all(d).unwrap();
            fs::write(d.join("title.tik"), [0u8; 0x240]).unwrap();
            fs::write(d.join("00000000.app"), [0u8; 32]).unwrap();
        }
        fs::write(base_dir.join("title.tmd"), mk_tmd(0x0005_0000_101C_9300, 0)).unwrap();
        fs::write(upd_dir.join("title.tmd"), mk_tmd(0x0005_000E_101C_9300, 208)).unwrap();
        fs::write(dlc_dir.join("title.tmd"), mk_tmd(0x0005_000C_101C_9300, 80)).unwrap();

        // 2. Duplicate BOTW copy in a .zip (with Update sorting alphabetically BEFORE Base!)
        let botw_zip = wiiu_dir.join("BOTW_copy.zip");
        {
            let f = fs::File::create(&botw_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("000_Update/title.tmd", opts).unwrap();
            z.write_all(&mk_tmd(0x0005_000E_101C_9300, 192)).unwrap();
            z.start_file("000_Update/00000000.app", opts).unwrap();
            z.write_all(&[0u8; 16]).unwrap();
            z.start_file("ZZZ_Base/title.tmd", opts).unwrap();
            z.write_all(&mk_tmd(0x0005_0000_101C_9300, 0)).unwrap();
            z.start_file("ZZZ_Base/00000000.app", opts).unwrap();
            z.write_all(&[0u8; 16]).unwrap();
            z.finish().unwrap();
        }

        // 3. Standalone Update-only .zip (must NOT appear as arcade or wiiu game!)
        let upd_only_zip = wiiu_dir.join("mk8_patch_only.zip");
        {
            let f = fs::File::create(&upd_only_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("Patch/title.tmd", opts).unwrap();
            z.write_all(&mk_tmd(0x0005_000E_1010_EC00, 64)).unwrap();
            z.start_file("Patch/00000000.app", opts).unwrap();
            z.write_all(&[0u8; 16]).unwrap();
            z.finish().unwrap();
        }

        // Seed legacy library with bogus Update & DLC entries from before the fix (one favorited!)
        let mut lib = GameLibrary::open(&index).unwrap();
        lib.upsert_entry(GameEntry {
            id: "wiiu-legacy-upd".into(),
            title: "BOTW Update v208".into(),
            platform: "wiiu".into(),
            path: upd_dir.join("title.tmd"),
            sha256: "upd".into(),
            size: 512,
            modified_at: 1,
            cover_path: None,
            favorite: true,
            last_played_at: 777,
        });
        lib.upsert_entry(GameEntry {
            id: "wiiu-legacy-dlc".into(),
            title: "BOTW DLC".into(),
            platform: "wiiu".into(),
            path: dlc_dir.join("title.tmd"),
            sha256: "dlc".into(),
            size: 512,
            modified_at: 1,
            cover_path: None,
            favorite: false,
            last_played_at: 0,
        });

        let _ = lib.scan_and_upsert(&wiiu_dir).unwrap();
        // Exactly ONE game entry (unpacked NUS Base beat .zip duplicate; Update & DLC excluded; Update-only zip excluded)
        assert_eq!(lib.entries().len(), 1, "entries: {:?}", lib.entries());
        let winner = &lib.entries()[0];
        assert_eq!(winner.platform, "wiiu");
        assert_eq!(winner.path, base_dir.join("title.tmd"));
        assert!(winner.favorite, "favorite transferred from removed legacy addon");
        assert_eq!(winner.last_played_at, 777);

        // Indexed addons persisted & reloaded cleanly
        let addons = lib.wiiu_addons_for_game(&winner.path);
        assert!(addons.contains(&upd_dir.join("title.tmd")));
        assert!(addons.contains(&dlc_dir.join("title.tmd")));
        let reloaded = GameLibrary::open(&index).unwrap();
        assert_eq!(reloaded.entries().len(), 1);
        assert!(reloaded
            .wiiu_addons_for_game(&winner.path)
            .contains(&upd_dir.join("title.tmd")));

        // Verify multi-title zip title/title_id picks Base instead of alphabetically-first Update
        assert_eq!(
            wiiu_title(&botw_zip).as_deref(),
            Some("ZZZ_Base")
        );
        assert_eq!(
            extract_scoped_title_id(&botw_zip, "wiiu").as_deref(),
            Some("00050000101c9300")
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn apply_backfilled_covers_updates_missing_only_and_preserves_custom() {
        let root = std::env::temp_dir().join(format!(
            "retrobox_cover_backfill_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let existing_cover = root.join("existing.custom.png");
        fs::write(&existing_cover, b"\x89PNG\r\n\x1a\n").unwrap();
        let extracted_cover = root.join("extracted.embedded.png");
        fs::write(&extracted_cover, b"\x89PNG\r\n\x1a\n").unwrap();

        let index = root.join("library.tsv");
        let mut lib = GameLibrary::open(&index).unwrap();
        lib.upsert_entry(GameEntry {
            id: "psv-1".into(),
            title: "Vita Missing".into(),
            platform: "psv".into(),
            path: root.join("a.vpk"),
            sha256: "1111".into(),
            size: 10,
            modified_at: 1,
            cover_path: None,
            favorite: false,
            last_played_at: 0,
        });
        lib.upsert_entry(GameEntry {
            id: "wiiu-2".into(),
            title: "WiiU Custom".into(),
            platform: "wiiu".into(),
            path: root.join("b.wua"),
            sha256: "2222".into(),
            size: 10,
            modified_at: 1,
            cover_path: Some(existing_cover.clone()),
            favorite: false,
            last_played_at: 0,
        });
        let existing_cached = lib
            .entries()
            .iter()
            .find(|e| e.id == "wiiu-2")
            .unwrap()
            .cover_path
            .clone()
            .unwrap();
        let changed = lib.apply_backfilled_covers(&[
            ("psv-1".into(), extracted_cover.clone()),
            ("wiiu-2".into(), extracted_cover.clone()),
        ]);
        assert_eq!(changed, 1);
        assert_eq!(
            lib.entries().iter().find(|e| e.id == "psv-1").unwrap().cover_path.as_ref(),
            Some(&extracted_cover)
        );
        assert_eq!(
            lib.entries().iter().find(|e| e.id == "wiiu-2").unwrap().cover_path.as_ref(),
            Some(&existing_cached)
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cue_companion_iso_never_enters_psp_and_reconcile_prunes_legacy_entries() {
        let root = temp_dir();
        let scd_dir = root.join("segacd/BadApple");
        fs::create_dir_all(&scd_dir).unwrap();
        let iso_path = scd_dir.join("BADAPPLE.ISO");
        let mut scd_bytes = vec![0u8; 0x9000];
        scd_bytes[..14].copy_from_slice(b"SEGADISCSYSTEM");
        scd_bytes[0x8000] = 1;
        scd_bytes[0x8001..0x8006].copy_from_slice(b"CD001");
        scd_bytes[0x8008..0x8015].copy_from_slice(b"SEGA_CD      ");
        fs::write(&iso_path, &scd_bytes).unwrap();
        let cue_path = scd_dir.join("BADAPPLE.cue");
        fs::write(
            &cue_path,
            "FILE \"BADAPPLE.ISO\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n",
        )
        .unwrap();

        let mut lib = GameLibrary::open(root.join("index.tsv")).unwrap();
        // 模拟历史库中残留的误归类 PSP 条目
        lib.upsert_entry(GameEntry {
            id: "psp-1fe57e79ef8fabe6".into(),
            title: "BADAPPLE".into(),
            platform: "psp".into(),
            path: iso_path.clone(),
            sha256: "1fe57e79ef8fabe60000".into(),
            size: scd_bytes.len() as u64,
            modified_at: 1,
            cover_path: None,
            favorite: false,
            last_played_at: 0,
        });
        let added = lib.scan_and_upsert(&root).unwrap();
        assert_eq!(added, 1);
        assert_eq!(lib.entries().len(), 1);
        assert_eq!(lib.entries()[0].platform, "segacd");
        assert_eq!(lib.entries()[0].path, cue_path);
        let _ = fs::remove_dir_all(root);
    }
}
