//! Build the visible Cemu tree from this title's registered switches and presets.
use super::*;
use retrobox_emulator::libretro::CoreOptionEntry;
use std::collections::HashMap;

#[derive(Default)]
struct Folder {
    children: std::collections::BTreeMap<String, Folder>,
    rows: Vec<CoreOptionItem>,
    count: usize,
}

fn title(name: &str, en: bool) -> &str {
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
    fn push(&mut self, path: &str, row: CoreOptionItem) {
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
        expanded: &[SharedString],
        searching: bool,
        en: bool,
        out: &mut Vec<CoreOptionItem>,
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
            let open = searching || expanded.iter().any(|v| v.as_str() == key);
            let label = title(&name, en);
            out.push(CoreOptionItem {
                key: key.clone().into(),
                desc: format!(
                    "{}{}  {label}",
                    "    ".repeat(depth),
                    if open { "▾" } else { "▸" }
                )
                .into(),
                info: if en {
                    format!("{} options", folder.count)
                } else {
                    format!("{} 项设置", folder.count)
                }
                .into(),
                current_label: match (searching, open, en) {
                    (true, _, _) => "",
                    (_, true, true) => "Collapse",
                    (_, false, true) => "Expand",
                    (_, true, false) => "收起",
                    (_, false, false) => "展开",
                }
                .into(),
                ..Default::default()
            });
            if open {
                folder.flatten(&key, depth + 1, expanded, searching, en, out);
            }
        }
    }
}

pub(super) fn rows(
    entries: Vec<CoreOptionEntry>,
    paths: &HashMap<String, String>,
    expanded: &[SharedString],
    query: &str,
    en: bool,
) -> Vec<CoreOptionItem> {
    let mut root = Folder::default();
    let mut path = String::new();
    let mut name = String::new();
    for e in entries
        .into_iter()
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
                .any(|part| title(part, en).to_ascii_lowercase().contains(query))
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
            CoreOptionItem {
                key: e.key.into(),
                desc: format!("      {desc}").into(),
                info: hint.into(),
                current_value: e.current_value.into(),
                current_label: label.into(),
                choices_text: Default::default(),
            },
        );
    }
    let mut out = Vec::new();
    root.flatten("pack-group", 0, expanded, !query.is_empty(), en, &mut out);
    out
}

#[test]
fn folders_collapse_independently_and_search_reveals_presets() {
    let make = || {
        let mut root = Folder::default();
        root.push(
            "Mods/FPS++",
            CoreOptionItem {
                key: "limit".into(),
                ..Default::default()
            },
        );
        root.push(
            "Graphics",
            CoreOptionItem {
                key: "resolution".into(),
                ..Default::default()
            },
        );
        root
    };
    let mut rows = vec![];
    make().flatten("pack-group", 0, &[], false, false, &mut rows);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].key, "pack-group/Graphics");
    rows.clear();
    make().flatten(
        "pack-group",
        0,
        &["pack-group/Mods".into(), "pack-group/Mods/FPS++".into()],
        false,
        true,
        &mut rows,
    );
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[3].key, "limit");
    rows.clear();
    make().flatten("pack-group", 0, &[], true, false, &mut rows);
    assert_eq!(rows.len(), 5);
}
