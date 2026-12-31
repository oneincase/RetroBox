//! Library metadata only. Never read Slint rows or copy covers to rank the home carousel.
use crate::library::Game;
use retrobox_domain::recent::{self, HomeRecentMeta};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

pub(crate) fn is_lan_eligible_ext(platform: &str, ext: &str) -> bool {
    match platform {
        "nes" => matches!(ext, "nes" | "unf" | "unif"),
        "snes" => matches!(ext, "sfc" | "smc"),
        "megadrive" => matches!(ext, "md" | "gen"),
        "pce" => ext == "pce",
        "atari2600" => ext == "a26",
        "arcade" => matches!(ext, "zip" | "7z"),
        _ => false,
    }
}

pub(crate) struct HomeUpdate {
    pub recent: Vec<i32>,
    pub recommended: Vec<usize>,
    pub counts: Option<HashMap<String, i32>>,
}

struct Entry {
    platform: String,
    hash: String,
    title: String,
    played: u128,
    favorite: bool,
    lan: bool,
}

#[derive(Default)]
pub(crate) struct HomeIndex {
    rows: Vec<Entry>,
    known: HashSet<(String, String)>,
    dirty: bool,
    counts_dirty: bool,
}

impl HomeIndex {
    pub fn append(&mut self, game: &Game) -> bool {
        if !self
            .known
            .insert((game.platform.clone(), game.hash.clone()))
        {
            return false;
        }
        self.rows.push(Entry {
            platform: game.platform.clone(),
            hash: game.hash.clone(),
            title: game.title.clone(),
            played: game.played,
            favorite: game.favorite,
            lan: is_lan_eligible_ext(&game.platform, &game.ext.to_ascii_lowercase())
                && retrobox_domain::netplay::netplay_profile_for(&game.platform).is_some(),
        });
        self.counts_dirty = true;
        self.dirty = true;
        true
    }

    pub fn reset(&mut self) {
        *self = Self {
            dirty: true,
            counts_dirty: true,
            ..Self::default()
        };
    }

    pub fn rename(&mut self, i: usize, title: &str) {
        if let Some(row) = self.rows.get_mut(i) {
            title.clone_into(&mut row.title);
            self.dirty = true;
        }
    }

    pub fn favorite(&mut self, i: usize, favorite: bool) {
        if let Some(row) = self.rows.get_mut(i) {
            row.favorite = favorite;
            self.dirty = true;
        }
    }

    pub fn remove(&mut self, i: usize) {
        let row = self.rows.remove(i);
        self.counts_dirty = true;
        self.known.remove(&(row.platform, row.hash));
        self.dirty = true;
    }

    pub fn played(&mut self, i: usize, stamp: u128) {
        let mut row = self.rows.remove(i);
        row.played = stamp;
        self.rows.insert(0, row);
        self.dirty = true;
    }

    // Flush once at the command boundary, including partial/cancelled folder imports.
    pub fn flush(&mut self) -> Option<HomeUpdate> {
        if !std::mem::take(&mut self.dirty) {
            return None;
        }
        let indices =
            recent::select_home_recent_indices(&self.rows, recent::HOME_RECENT_LIMIT, |g| {
                HomeRecentMeta {
                    platform: &g.platform,
                    title: &g.title,
                    last_played: g.played,
                    updated_at: 0,
                    unique_hint: &g.hash,
                    numbered_duplicate: recent::has_numbered_duplicate_title(&g.title),
                }
            });
        let counts = std::mem::take(&mut self.counts_dirty).then(|| {
            let mut counts = HashMap::new();
            for row in &self.rows {
                *counts.entry(row.platform.clone()).or_insert(0) += 1;
            }
            counts
        });
        let mut candidates: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, g)| g.lan)
            .map(|(i, g)| {
                (
                    Reverse(g.played),
                    Reverse(g.favorite),
                    g.title.to_lowercase(),
                    i,
                )
            })
            .collect();
        if candidates.len() > 36 {
            candidates.select_nth_unstable(36);
            candidates.truncate(36);
        }
        candidates.sort_unstable();
        Some(HomeUpdate {
            recent: indices.into_iter().map(|i| i as i32).collect(),
            recommended: candidates.into_iter().map(|c| c.3).collect(),
            counts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_coalesces_and_indices_follow_ui_mutations() {
        let mut index = HomeIndex::default();
        let game = |i| Game {
            platform: "nes".into(),
            hash: format!("{i}"),
            title: format!("Game {i}"),
            played: i,
            favorite: false,
            bytes: 1,
            ext: "nes".into(),
        };
        for i in 0..2000 {
            assert!(index.append(&game(i)));
        }
        let batch = index.flush().unwrap();
        assert_eq!(batch.counts.unwrap()["nes"], 2000);
        assert_eq!(batch.recommended, (1964..2000).rev().collect::<Vec<_>>());
        assert_eq!(batch.recent, (1980..2000).rev().collect::<Vec<i32>>());
        assert!(!index.append(&game(1)));
        assert!(index.flush().is_none());
        index.rename(1999, "Game 1998 (USA)");
        assert_eq!(&index.flush().unwrap().recent[..2], &[1999, 1997]);
        index.played(1998, 3000);
        assert_eq!(&index.flush().unwrap().recent[..2], &[0, 1998]);
        index.remove(0);
        assert_eq!(&index.flush().unwrap().recent[..2], &[1998, 1997]);
        assert!(index.append(&game(1998)));
        index.reset();
        let empty = index.flush().unwrap();
        assert!(
            empty.recent.is_empty()
                && empty.recommended.is_empty()
                && empty.counts.unwrap().is_empty()
        );
        for i in 0..3 {
            let mut g = game(i);
            g.played = 0;
            if i == 2 {
                g.ext = "invalid".into();
            }
            assert!(index.append(&g));
        }
        assert_eq!(index.flush().unwrap().recommended, vec![0, 1]);
        index.favorite(1, true);
        let update = index.flush().unwrap();
        assert_eq!(update.recommended, vec![1, 0]);
        assert!(update.counts.is_none());
    }
}
