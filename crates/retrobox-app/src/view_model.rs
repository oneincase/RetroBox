//! UI 可见状态的纯 helpers（阶段 D 拆分）：文案、状态名、存档计数、
//! 网格窗口数学与时间格式化。不承载回调装配与磁盘 IO（封面/网格模型
//! 更新仍在 bindings 侧）。

use super::*;

pub fn is_core_or_bios_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    text.contains("核心")
        || text.contains("固件")
        || lower.contains("bios")
        || lower.contains("core")
}

pub fn show_load_error(ui: &AppWindow, text: &str) {
    ui.set_load_error(text.into());
    ui.set_load_error_needs_setup(is_core_or_bios_error(text));
}

/// 基于 `io::ErrorKind` 与界面语言生成跨平台启动可读错误文案。
pub fn launch_io_error_localized(error: &std::io::Error, en: bool) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => {
            if en {
                "ROM file not found — it may have been moved, deleted, or on an unmounted drive"
            } else {
                "ROM 文件不存在，可能已被移动、删除或所在磁盘未挂载"
            }
            .to_owned()
        }
        std::io::ErrorKind::PermissionDenied => {
            if en {
                "Permission denied while reading ROM — check system file privacy permissions"
            } else {
                "没有权限读取该 ROM 文件，请检查系统隐私与文件权限"
            }
            .to_owned()
        }
        std::io::ErrorKind::TimedOut => {
            if en {
                "Timed out reading ROM — check external drive or network share connection"
            } else {
                "读取 ROM 超时，请检查外部磁盘或网络挂载连接"
            }
            .to_owned()
        }
        _ => {
            if en {
                format!("Failed to read ROM: {error}")
            } else {
                format!("ROM 读取失败：{error}")
            }
        }
    }
}

/// 基于 `io::ErrorKind` 生成跨平台中文默认错误文案（兼容既有调用）。
#[allow(dead_code)]
pub fn launch_io_error(error: &std::io::Error) -> String {
    launch_io_error_localized(error, false)
}

/// 兼容字符串错误的简化可读文案转换。
#[allow(dead_code)]
pub fn launch_error_text(error: &str) -> String {
    error.to_owned()
}

pub fn status_name(status: SyncStatus) -> SharedString {
    status.as_str().into()
}

pub fn display_game_title(path: impl AsRef<std::path::Path>) -> String {
    path.as_ref()
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("Unknown Game")
        .to_owned()
}

pub fn recent_save_counts(
    engine: &Arc<Mutex<Engine>>,
    entries: &[library::GameEntry],
) -> std::collections::HashMap<String, (i32, bool)> {
    // 底层通过 `has_local`（只 stat 文件）探测槽位，避免读文件与 SHA-256 校验开销。
    let guard = engine.lock().unwrap();
    retrobox_save::collect_save_counts(&guard, entries.iter().take(8).map(|e| e.id.as_str()))
        .into_iter()
        .map(|(id, avail)| (id, (avail.count, avail.has_auto)))
        .collect()
}

pub const GRID_WINDOW_ROWS: usize = 14;

/// 计算可见行窗口起点：把焦点行保持在窗口中部偏上，参数边界安全（可单测）。
pub fn grid_window_start(total: i32, focus_row: i32) -> usize {
    if total <= GRID_WINDOW_ROWS as i32 {
        return 0;
    }
    let max_start = total - GRID_WINDOW_ROWS as i32;
    (focus_row - 2).clamp(0, max_start) as usize
}

pub fn now_hhmm() -> String {
    use chrono::Timelike;
    let now = chrono::Local::now();
    format!("{:02}:{:02}", now.hour(), now.minute())
}

pub fn now_unix() -> i32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i32)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_domain::save::SaveArtifact;
    use retrobox_sync::sync::{LocalFolderProvider, SyncEngine, SyncProvider};

    #[test]
    fn core_and_bios_error_detection_is_accurate() {
        assert!(is_core_or_bios_error("缺少 NES 核心（fceumm_libretro.dll）"));
        assert!(is_core_or_bios_error("Missing core library: pcsx2_libretro.so"));
        assert!(is_core_or_bios_error("请在设置中配置 BIOS / Configure BIOS in Settings"));
        assert!(!is_core_or_bios_error("ROM 文件不存在，请重新扫描"));
        assert!(!is_core_or_bios_error("Unable to connect to WebDAV server"));
    }

    #[test]
    fn launch_io_error_localizes_en_and_zh() {
        let nf = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        assert!(launch_io_error_localized(&nf, true).contains("ROM file not found"));
        assert!(launch_io_error_localized(&nf, false).contains("ROM 文件不存在"));
        let pd = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert!(launch_io_error_localized(&pd, true).contains("Permission denied"));
        assert!(launch_io_error_localized(&pd, false).contains("没有权限"));
    }

    #[test]
    fn grid_window_start_is_always_in_bounds() {
        // 0 行 / 少于窗口 / 恰好一屏 / 超长列表 + 焦点越界，全部不得 panic 且界内
        for total in [0i32, 1, 3, 14, 15, 16, 522] {
            for focus in [-5i32, 0, 1, 2, 3, 10, 50, 1000] {
                let start = grid_window_start(total, focus);
                assert!(start <= (total - GRID_WINDOW_ROWS as i32).max(0) as usize);
            }
        }
        assert_eq!(grid_window_start(0, 0), 0);
        assert_eq!(grid_window_start(3, 2), 0);
        assert_eq!(grid_window_start(15, 0), 0);
        assert_eq!(grid_window_start(15, 14), 1);
        assert_eq!(grid_window_start(522, 0), 0);
        assert_eq!(grid_window_start(522, 100), 98);
    }

    #[test]
    fn recent_save_counts_detects_slots_via_boxed_engine() {
        let root = std::env::temp_dir().join(format!(
            "retrobox-vm-test-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let provider: Box<dyn SyncProvider + Send + Sync> =
            Box::new(LocalFolderProvider::new(&root).unwrap());
        let engine = Arc::new(Mutex::new(SyncEngine::new(provider)));
        engine
            .lock()
            .unwrap()
            .save_local(&SaveArtifact::new("g1", "nes", "fceumm", 0, vec![1]))
            .unwrap();
        engine
            .lock()
            .unwrap()
            .save_local(&SaveArtifact::new("g1", "nes", "fceumm", AUTO_SLOT, vec![2]))
            .unwrap();
        let entries = vec![
            library::GameEntry {
                id: "g1".into(),
                title: "Game 1".into(),
                platform: "nes".into(),
                path: std::path::PathBuf::from("g1.nes"),
                sha256: "0000".into(),
                size: 0,
                modified_at: 0,
                cover_path: None,
                favorite: false,
                last_played_at: 10,
            },
            library::GameEntry {
                id: "g2".into(),
                title: "Game 2".into(),
                platform: "nes".into(),
                path: std::path::PathBuf::from("g2.nes"),
                sha256: "0000".into(),
                size: 0,
                modified_at: 0,
                cover_path: None,
                favorite: false,
                last_played_at: 5,
            },
        ];
        let counts = recent_save_counts(&engine, &entries);
        assert_eq!(counts.get("g1"), Some(&(2, true)));
        assert_eq!(counts.get("g2"), Some(&(0, false)));
        let _ = std::fs::remove_dir_all(root);
    }
}
