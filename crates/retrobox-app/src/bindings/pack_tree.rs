//! Build the visible Cemu tree from this title's registered switches and presets.
use super::*;
use retrobox_emulator::libretro::CoreOptionEntry;
use retrobox_emulator::wiiu_packs::build_pack_tree_rows;
use std::collections::HashMap;

pub(super) fn rows(
    entries: Vec<CoreOptionEntry>,
    paths: &HashMap<String, String>,
    expanded: &[SharedString],
    query: &str,
    en: bool,
) -> Vec<CoreOptionItem> {
    let expanded_strs: Vec<String> = expanded.iter().map(|s| s.to_string()).collect();
    build_pack_tree_rows(entries, paths, &expanded_strs, query, en)
        .into_iter()
        .map(|row| CoreOptionItem {
            key: row.key.into(),
            desc: row.desc.into(),
            info: row.info.into(),
            current_value: row.current_value.into(),
            current_label: row.current_label.into(),
            choices_text: Default::default(),
        })
        .collect()
}

#[test]
fn folders_collapse_independently_and_search_reveals_presets() {
    let make = || {
        vec![
            CoreOptionEntry {
                key: "cemu_zgp_0000000000000001".into(),
                desc: "Graphics".into(),
                desc_zh: String::new(),
                info: String::new(),
                info_zh: String::new(),
                values: vec![
                    ("disabled".into(), "Disabled".into()),
                    ("enabled".into(), "Enabled".into()),
                ],
                values_zh: vec![],
                default_value: "disabled".into(),
                current_value: "disabled".into(),
            },
            CoreOptionEntry {
                key: "cemu_zgp_0000000000000003".into(),
                desc: "FPS++".into(),
                desc_zh: String::new(),
                info: String::new(),
                info_zh: String::new(),
                values: vec![
                    ("disabled".into(), "Disabled".into()),
                    ("enabled".into(), "Enabled".into()),
                ],
                values_zh: vec![],
                default_value: "disabled".into(),
                current_value: "enabled".into(),
            },
            CoreOptionEntry {
                key: "cemu_zgp_0000000000000002".into(),
                desc: "FPS++: FPS Limit".into(),
                desc_zh: String::new(),
                info: String::new(),
                info_zh: String::new(),
                values: vec![("60".into(), "60FPS".into())],
                values_zh: vec![],
                default_value: "60".into(),
                current_value: "60".into(),
            },
        ]
    };
    let mut paths = HashMap::new();
    paths.insert("cemu_zgp_0000000000000001".into(), "Graphics".into());
    paths.insert("cemu_zgp_0000000000000003".into(), "Mods/FPS++".into());
    let collapsed = build_pack_tree_rows(make(), &paths, &[], "", false);
    assert_eq!(collapsed.len(), 2);
    assert_eq!(collapsed[0].key, "pack-group/Graphics");
    assert_eq!(collapsed[1].key, "pack-group/Mods");
    let opened = build_pack_tree_rows(
        make(),
        &paths,
        &["pack-group/Mods".into(), "pack-group/Mods/FPS++".into()],
        "",
        true,
    );
    assert_eq!(opened.len(), 5);
    assert_eq!(opened[4].key, "cemu_zgp_0000000000000002");
    let searched = build_pack_tree_rows(make(), &paths, &[], "fps", false);
    assert_eq!(searched.len(), 4);
}
