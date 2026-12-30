//! QA-003 使用合成索引和真实异步刷新链路，避免 CI 依赖游戏文件与平台凭据。
use super::*;
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
use retrobox_sync::sync::LocalFolderProvider;
use std::time::Instant;

fn wait_until_ready(ui: &AppWindow) {
    let guard = slint::Timer::default();
    let weak = ui.as_weak();
    let start = Instant::now();
    guard.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(1),
        move || {
            if !weak.unwrap().get_library_loading() || start.elapsed() > Duration::from_secs(30) {
                slint::quit_event_loop().unwrap();
            }
        },
    );
    slint::run_event_loop().unwrap();
    guard.stop();
    assert!(!ui.get_library_loading(), "refresh timed out");
    assert!(!REFRESH_IN_FLIGHT.load(Ordering::SeqCst));
}

#[test]
fn library_scale_refresh_and_search() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: false,
        threading: true,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let root = std::env::temp_dir().join(format!(
        "retrobox-qa-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    let engine = Arc::new(Mutex::new(Engine::new(Box::new(
        LocalFolderProvider::new(&root).unwrap(),
    ))));
    let ui = AppWindow::new().unwrap();
    bind_grid(&ui);
    ui.set_current_page("library".into());
    ui.set_reduce_motion(true);
    ui.show().unwrap();
    ui.window().set_size(slint::PhysicalSize::new(1280, 720));
    for count in [0usize, 1000, 10_000] {
        let index = root.join("library.tsv");
        let output_index = index.clone();
        let (library, open) = std::thread::spawn(move || {
            use std::fmt::Write;
            let mut text = String::new();
            for n in 0..count {
                writeln!(
                    text,
                    "id-{n:05}\tGame {n:05}\tnes\tvirtual/{n}.nes\t{n:064x}\t1\t1\t\t0\t{n}"
                )
                .unwrap();
            }
            std::fs::write(&index, text).unwrap();
            let started = Instant::now();
            let library = GameLibrary::open(&index).unwrap();
            (Arc::new(Mutex::new(library)), started.elapsed())
        })
        .join()
        .unwrap();
        ui.set_library_query("".into());
        let start = Instant::now();
        refresh_library(&ui, &library, &engine, "");
        wait_until_ready(&ui);
        assert_eq!(ui.get_library_games().row_count(), count);
        assert_eq!(
            ui.get_recent_games().row_count(),
            count.min(retrobox_domain::recent::HOME_RECENT_LIMIT)
        );
        let ready = start.elapsed();
        let frame = ui.window().take_snapshot().unwrap();
        assert_eq!(frame.width(), 1280);
        let first_frame = start.elapsed();
        let rows = ui.get_grid_total_rows();
        let mut windows = Vec::new();
        for i in 0..100 {
            let row = rows.saturating_sub(1).max(0) * i / 99;
            let now = Instant::now();
            ui.invoke_grid_focus_row(row);
            windows.push(now.elapsed());
            assert!(ui.get_grid_window_rows().row_count() <= GRID_WINDOW_ROWS);
        }
        windows.sort();
        if count > 0 {
            let last = ui.get_grid_window_rows();
            assert_eq!(
                last.row_data(last.row_count() - 1).unwrap().row_index,
                rows - 1
            );
        }
        // 在同一事件循环迭代中连续发起搜索，旧结果不得覆盖最终输入。
        let start = Instant::now();
        for query in ["Ga", "Game 0", "Game 00", "Game 00042"] {
            ui.set_library_query(query.into());
            refresh_library(&ui, &library, &engine, query);
        }
        wait_until_ready(&ui);
        let search = start.elapsed();
        let games = ui.get_library_games();
        assert_eq!(games.row_count(), usize::from(count > 0));
        if count > 0 {
            assert_eq!(games.row_data(0).unwrap().game_id, "id-00042");
        }
        let save = std::thread::spawn(move || {
            let now = Instant::now();
            library.lock().unwrap().save().unwrap();
            let elapsed = now.elapsed();
            assert_eq!(
                GameLibrary::open(output_index).unwrap().entries().len(),
                count
            );
            elapsed
        })
        .join()
        .unwrap();
        eprintln!("[qa-scale] rows={count} open_us={} refresh_us={} frame_us={} focus_p95_us={} search_us={} save_us={}",
            open.as_micros(),ready.as_micros(),first_frame.as_micros(),windows[94].as_micros(),search.as_micros(),save.as_micros());
    }
    ui.hide().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
