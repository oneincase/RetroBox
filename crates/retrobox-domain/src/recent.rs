//! 主页「最近游玩」筛选、去重与数量上限纯领域逻辑（桌面端与 Android 共用）。

use std::collections::HashMap;

/// 主页「最近游玩」轮播展示上限。
pub const HOME_RECENT_LIMIT: usize = 20;

/// 用于比较同一游戏不同副本新旧程度及排序的轻量视图。
#[derive(Clone, Copy, Debug)]
pub struct HomeRecentMeta<'a> {
    pub platform: &'a str,
    pub title: &'a str,
    pub last_played: u128,
    pub updated_at: u64,
    pub unique_hint: &'a str,
    pub numbered_duplicate: bool,
}

// Only known suffixes are metadata. Keep subtitles, chapters and unknown groups.
fn is_metadata(raw: &str) -> bool {
    let tag = raw.trim().to_ascii_lowercase();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let version = |s: &str| s.split('.').all(digits);
    if tag.len() <= 2 && digits(&tag) && tag != "0" {
        return true;
    }
    if ["rev ", "version ", "ver ", "v"]
        .iter()
        .any(|prefix| tag.strip_prefix(prefix).is_some_and(version))
    {
        return true;
    }
    if let Some((name, n)) = tag.split_once(' ') {
        if matches!(name, "disc" | "disk" | "cd" | "side") && is_disc_index_token(n) {
            return true;
        }
    }
    is_combined_disc_token(&tag)
        || tag.split([',', '/']).all(|part| {
            matches!(
                part.trim(),
                "usa"
                    | "us"
                    | "europe"
                    | "eu"
                    | "japan"
                    | "jp"
                    | "world"
                    | "china"
                    | "cn"
                    | "korea"
                    | "kr"
                    | "asia"
                    | "taiwan"
                    | "tw"
                    | "uk"
                    | "australia"
                    | "en"
                    | "ja"
                    | "zh"
                    | "fr"
                    | "de"
                    | "es"
                    | "it"
                    | "ko"
                    | "pt"
                    | "ru"
                    | "中文版"
                    | "中文"
                    | "汉化"
                    | "汉化版"
                    | "简体中文"
                    | "繁体中文"
                    | "日版"
                    | "美版"
                    | "欧版"
            )
        })
}

fn strip_metadata_suffixes(mut title: &str) -> &str {
    loop {
        title = title.trim_end();
        let Some((open, close)) = [
            ('(', ')'),
            ('[', ']'),
            ('{', '}'),
            ('（', '）'),
            ('【', '】'),
        ]
        .into_iter()
        .find(|&(_, close)| title.ends_with(close)) else {
            return title;
        };
        let Some((base, tag)) = title.strip_suffix(close).unwrap().rsplit_once(open) else {
            return title;
        };
        if base.trim().is_empty() || !is_metadata(tag) {
            return title;
        }
        title = base;
    }
}

fn normalize_tokens(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn is_disc_index_token(token: &str) -> bool {
    (token.len() <= 2 && token.bytes().all(|b| b.is_ascii_digit()))
        || matches!(token, "a" | "b" | "c" | "d")
}

fn is_combined_disc_token(token: &str) -> bool {
    for prefix in ["disc", "disk", "cd"] {
        if let Some(rest) = token.strip_prefix(prefix) {
            if !rest.is_empty() && rest.len() <= 2 && rest.bytes().all(|b| b.is_ascii_digit()) {
                return true;
            }
        }
    }
    false
}

fn strip_trailing_disc_tokens(tokens: &mut Vec<String>) {
    loop {
        if tokens.len() >= 3
            && matches!(
                tokens[tokens.len() - 2].as_str(),
                "disc" | "disk" | "cd" | "side"
            )
            && is_disc_index_token(&tokens[tokens.len() - 1])
        {
            tokens.truncate(tokens.len() - 2);
            continue;
        }
        if tokens.len() >= 2 && is_combined_disc_token(&tokens[tokens.len() - 1]) {
            tokens.pop();
            continue;
        }
        break;
    }
}

/// 生成用于主页同游戏去重的规范化标题键（保留数字续作差异，忽略括号版本/地区/分盘后缀）。
pub fn canonical_game_title(title: &str) -> String {
    let stripped = strip_metadata_suffixes(title);
    let mut tokens = normalize_tokens(stripped);
    strip_trailing_disc_tokens(&mut tokens);
    if tokens.is_empty() {
        tokens = normalize_tokens(title);
        strip_trailing_disc_tokens(&mut tokens);
    }
    if tokens.is_empty() {
        title.trim().to_ascii_lowercase()
    } else {
        tokens.join(" ")
    }
}

/// 返回同游戏去重键 `(platform_lowercase, canonical_title)`。
pub fn canonical_game_key(platform: &str, title: &str) -> (String, String) {
    (
        platform.trim().to_ascii_lowercase(),
        canonical_game_title(title),
    )
}

/// 判断标题是否带有下载重复后缀（如 `"Title (1)"`）。
pub fn has_numbered_duplicate_title(title: &str) -> bool {
    let trimmed = title.trim_end();
    let Some(before_paren) = trimmed.strip_suffix(')') else {
        return false;
    };
    let Some((prefix, digits)) = before_paren.rsplit_once('(') else {
        return false;
    };
    !prefix.trim_end().is_empty()
        && !digits.is_empty()
        && digits.len() <= 2
        && digits.chars().all(|c| c.is_ascii_digit())
        && digits.parse::<u32>().is_ok_and(|n| n >= 1)
}

struct Candidate<'a> {
    index: usize,
    meta: HomeRecentMeta<'a>,
    title_lower: String,
}

fn candidate_is_newer_for_same_game(cand: &Candidate<'_>, cur: &Candidate<'_>) -> bool {
    if cand.meta.last_played != cur.meta.last_played {
        return cand.meta.last_played > cur.meta.last_played;
    }
    if cand.meta.updated_at != cur.meta.updated_at {
        return cand.meta.updated_at > cur.meta.updated_at;
    }
    if cand.meta.numbered_duplicate != cur.meta.numbered_duplicate {
        return !cand.meta.numbered_duplicate;
    }
    (
        cand.title_lower.as_str(),
        cand.meta.title,
        cand.meta.unique_hint,
        cand.index,
    ) < (
        cur.title_lower.as_str(),
        cur.meta.title,
        cur.meta.unique_hint,
        cur.index,
    )
}

/// 选出主页「最近游玩」应显示的原切片下标：
/// 1) 同一游戏（同平台同规范化标题）只保留最新条目（优先最近游玩时间戳，其次更新时间与非重复后缀）；
/// 2) 按 `last_played` 降序、标题升序稳定排序；
/// 3) 最多返回 `limit` 条。
pub fn select_home_recent_indices<T>(
    items: &[T],
    limit: usize,
    mut meta_fn: impl FnMut(&T) -> HomeRecentMeta<'_>,
) -> Vec<usize> {
    if limit == 0 || items.is_empty() {
        return Vec::new();
    }
    let mut best_by_game: HashMap<(String, String), Candidate<'_>> =
        HashMap::with_capacity(items.len().min(256));
    for (index, item) in items.iter().enumerate() {
        let meta = meta_fn(item);
        let key = canonical_game_key(meta.platform, meta.title);
        let cand = Candidate {
            index,
            meta,
            title_lower: meta.title.to_lowercase(),
        };
        match best_by_game.get_mut(&key) {
            Some(existing) => {
                if candidate_is_newer_for_same_game(&cand, existing) {
                    *existing = cand;
                }
            }
            None => {
                best_by_game.insert(key, cand);
            }
        }
    }
    let mut winners: Vec<Candidate<'_>> = best_by_game.into_values().collect();
    let order = |a: &Candidate, b: &Candidate| {
        b.meta
            .last_played
            .cmp(&a.meta.last_played)
            .then_with(|| a.title_lower.cmp(&b.title_lower))
            .then_with(|| a.meta.title.cmp(b.meta.title))
            .then_with(|| a.meta.unique_hint.cmp(b.meta.unique_hint))
            .then_with(|| a.index.cmp(&b.index))
    };
    if winners.len() > limit {
        winners.select_nth_unstable_by(limit, order);
        winners.truncate(limit);
    }
    winners.sort_unstable_by(order);
    winners.into_iter().map(|c| c.index).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Item {
        id: String,
        platform: String,
        title: String,
        last_played: u128,
        updated_at: u64,
        dup: bool,
    }

    impl Item {
        fn meta(&self) -> HomeRecentMeta<'_> {
            HomeRecentMeta {
                platform: &self.platform,
                title: &self.title,
                last_played: self.last_played,
                updated_at: self.updated_at,
                unique_hint: &self.id,
                numbered_duplicate: self.dup,
            }
        }
    }

    #[test]
    fn canonical_title_collapses_variants_and_preserves_sequels() {
        assert_eq!(
            canonical_game_title("Super Mario World (USA) (Rev 1)"),
            canonical_game_title("Super Mario World [CN]")
        );
        assert_eq!(
            canonical_game_title("超级马里奥（中文版）[v1.2]"),
            canonical_game_title("超级马里奥")
        );
        assert_eq!(
            canonical_game_title("Final Fantasy VII (USA) (Disc 1)"),
            canonical_game_title("Final Fantasy VII Disc 2")
        );
        assert_eq!(
            canonical_game_title("Nova the Squirrel (1)"),
            canonical_game_title("Nova the Squirrel")
        );
        assert_ne!(
            canonical_game_title("Mega Man"),
            canonical_game_title("Mega Man 2")
        );
        assert_ne!(
            canonical_game_title("Metal Slug"),
            canonical_game_title("Metal Slug X")
        );
        assert_ne!(
            canonical_game_title("(Alpha)"),
            canonical_game_title("(Beta)")
        );
    }

    #[test]
    fn select_home_recent_caps_at_limit_and_keeps_latest_per_game() {
        let mut items = vec![
            Item {
                id: "mario-old".into(),
                platform: "nes".into(),
                title: "Super Mario Bros. (USA)".into(),
                last_played: 100,
                updated_at: 50,
                dup: false,
            },
            Item {
                id: "mario-new".into(),
                platform: "nes".into(),
                title: "Super Mario Bros. (CN) [v1.1]".into(),
                last_played: 300,
                updated_at: 40,
                dup: false,
            },
            Item {
                id: "mario-gb".into(),
                platform: "gb".into(),
                title: "Super Mario Bros.".into(),
                last_played: 250,
                updated_at: 40,
                dup: false,
            },
            Item {
                id: "zelda-unplayed-old".into(),
                platform: "gba".into(),
                title: "Zelda (1)".into(),
                last_played: 0,
                updated_at: 10,
                dup: true,
            },
            Item {
                id: "zelda-unplayed-new".into(),
                platform: "gba".into(),
                title: "Zelda".into(),
                last_played: 0,
                updated_at: 20,
                dup: false,
            },
        ];
        for i in 0..30 {
            items.push(Item {
                id: format!("other-{i:02}"),
                platform: "nes".into(),
                title: format!("Other Game {i:02}"),
                last_played: 1000 + i as u128,
                updated_at: 1,
                dup: false,
            });
        }
        let picked = select_home_recent_indices(&items, HOME_RECENT_LIMIT, Item::meta);
        assert_eq!(picked.len(), HOME_RECENT_LIMIT);
        let picked_ids: Vec<_> = picked.iter().map(|&i| items[i].id.as_str()).collect();
        assert_eq!(picked_ids[0], "other-29");
        assert!(!picked_ids.contains(&"mario-old"));

        let small_picked = select_home_recent_indices(&items[..5], HOME_RECENT_LIMIT, Item::meta);
        let small_ids: Vec<_> = small_picked.iter().map(|&i| items[i].id.as_str()).collect();
        assert_eq!(
            small_ids,
            vec!["mario-new", "mario-gb", "zelda-unplayed-new"]
        );
    }

    #[test]
    fn preserve_subtitles_and_only_strip_known_suffixes() {
        for (a, b) in [
            ("Game (Part I)", "Game (Part II)"),
            ("Game [DLC]", "Game"),
            ("Game（外传）", "Game"),
            ("Game (USA) Story", "Game Story"),
        ] {
            assert_ne!(canonical_game_title(a), canonical_game_title(b));
        }
        assert_eq!(
            canonical_game_title("Game (Part I) (USA) [v1.2] (Disc 2)"),
            "game part i"
        );
        assert_eq!(canonical_game_title("Game (En,Fr)（汉化） (1)"), "game");
    }

    #[test]
    fn numbered_duplicate_title_detection() {
        assert!(has_numbered_duplicate_title("Nova (1)"));
        assert!(has_numbered_duplicate_title("Nova (12)"));
        assert!(!has_numbered_duplicate_title("Nova (1998)"));
        assert!(!has_numbered_duplicate_title("(1)"));
        assert!(!has_numbered_duplicate_title("Nova"));
    }
}
