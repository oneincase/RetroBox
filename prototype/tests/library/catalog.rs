#[path = "../../src/library.rs"]
mod library;
#[path = "../../src/platforms.rs"]
mod platforms;

use library::GameLibrary;
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

fn temp_dir() -> PathBuf {
    // 纳秒时间戳在 macOS 上可能同刻起跑撞名（与 sync 测试同款缺陷），
    // 追加分内递增序号保证唯一。
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "retrobox-catalog-integration-{}-{seq}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn catalog_caches_cover_and_filters_favorites_by_recency() {
    let root = temp_dir();
    fs::create_dir_all(&root).unwrap();
    for (name, fill) in [("Alpha.nes", 1u8), ("Beta.nes", 2u8)] {
        let mut rom = b"NES\x1a".to_vec();
        rom.resize(16 + 16 * 1024, fill);
        fs::write(root.join(name), rom).unwrap();
    }
    fs::write(root.join("Alpha.png"), b"cover-bytes").unwrap();
    let index = root.join("library.tsv");
    let mut catalog = GameLibrary::open(&index).unwrap();
    assert_eq!(catalog.scan_and_upsert(&root).unwrap(), 2);
    let alpha = catalog
        .entries()
        .iter()
        .find(|entry| entry.title == "Alpha")
        .unwrap()
        .clone();
    assert!(alpha
        .cover_path
        .as_ref()
        .unwrap()
        .starts_with(root.join("cover-cache")));
    catalog.toggle_favorite(&alpha.id).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(1));
    let beta_id = catalog
        .entries()
        .iter()
        .find(|entry| entry.title == "Beta")
        .unwrap()
        .id
        .clone();
    catalog.mark_played(&beta_id).unwrap();
    assert_eq!(catalog.filter("", Some("nes"), true, false).len(), 1);
    assert_eq!(catalog.filter("beta", None, false, true)[0].title, "Beta");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn nds_single_open_and_folder_scan_share_id() {
    let root = temp_dir();
    fs::create_dir_all(&root).unwrap();
    let first = root.join("测试.NDS");
    fs::write(&first, vec![1; 512]).unwrap();
    fs::write(root.join("second.nds"), vec![2; 512]).unwrap();
    let index = root.join("library.tsv");
    let mut lib = GameLibrary::open(&index).unwrap();
    assert_eq!(lib.scan_and_upsert(&first).unwrap(), 1);
    let id = format!("nds-{:.16}", GameLibrary::hash_file(&first).unwrap());
    lib.mark_played(&id).unwrap();
    assert_eq!(lib.scan_and_upsert(&root).unwrap(), 1);
    let lib = GameLibrary::open(&index).unwrap();
    assert_eq!(lib.filter("", Some("nds"), false, true)[0].id, id);
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "maintenance: scan real rom folder and prune stale entries"]
fn maintenance_refresh_real_library() {
    let home = std::env::var("HOME").unwrap();
    let data_dir = std::path::PathBuf::from(home).join("Library/Application Support/RetroBox");
    let mut library = GameLibrary::open(data_dir.join("library.tsv")).unwrap();
    let before = library.entries().len();
    let scanned = library
        .scan_and_upsert("/Volumes/bit2t/oldgame/gba")
        .unwrap();
    let pruned = library.prune_missing();
    library.save().unwrap();
    println!("before={before} scanned_new={scanned} pruned_missing={pruned} after={}", library.entries().len());
    for entry in library.entries() {
        println!("  {} | {} | {}", entry.platform, entry.title, entry.path.display());
    }
}
