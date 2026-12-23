use super::*;
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
use retrobox_app::app_context::load_platform_core;
use slint::platform::{Key, WindowEvent};
use retrobox_sync::sync::LocalFolderProvider;

fn window() -> AppWindow {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let ui = AppWindow::new().unwrap();
    bind_grid(&ui);
    ui.set_clock_text("12:08".into());
    ui.show().unwrap();
    ui.window().set_size(slint::PhysicalSize::new(1280, 720));
    ui.on_navigate({
        let weak = ui.as_weak();
        move |page| weak.unwrap().set_current_page(page)
    });
    ui
}

fn settle() {
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(250));
    slint::platform::update_timers_and_animations();
}

fn snapshot(ui: &AppWindow, name: &str) {
    settle();
    let pixels = ui.window().take_snapshot().unwrap();
    assert_eq!(pixels.width(), ui.window().size().width);
    if let Some(dir) = env::var_os("RETROBOX_TEST_SNAPSHOTS") {
        image::save_buffer(
            PathBuf::from(dir).join(format!("{name}.png")),
            pixels.as_bytes(),
            pixels.width(),
            pixels.height(),
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

fn games(n: usize) -> ModelRc<LibraryGame> {
    ModelRc::new(VecModel::from(
        (0..n)
            .map(|i| LibraryGame {
                game_id: format!("id-{i}").into(),
                title: format!("星际列车 {i:02}").into(),
                platform: ["GBA", "NES", "NDS"][i % 3].into(),
                favorite: i == 1,
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    ))
}

#[test]
fn grid_and_detail_actions_target_visible_game() {
    let ui = window();
    snapshot(&ui, "empty");
    GRID_INDEX.replace((0..103).map(|i| (format!("id-{i}"), i)).collect());
    ui.set_library_games(games(103));
    ui.set_recent_games(games(6));
    ui.set_platform_chips(ModelRc::new(VecModel::from(
        PROFILES
            .iter()
            .map(|p| PlatformChip {
                id: p.id.into(),
                label: p.display_name.into(),
            })
            .collect::<Vec<_>>(),
    )));
    ui.set_platform_cards(ModelRc::new(VecModel::from(
        PROFILES
            .iter()
            .map(|p| PlatformCard {
                id: p.id.into(),
                label: p.display_name.into(),
                count: 12,
            })
            .collect::<Vec<_>>(),
    )));
    let nav = |a: &str| {
        ui.invoke_ui_action(a.into());
        settle();
    };
    let started = Rc::new(RefCell::new(Vec::new()));
    ui.on_start_game({
        let started = started.clone();
        move |id, slot| started.borrow_mut().push((id.to_string(), slot))
    });
    nav("right");
    nav("down");
    nav("confirm");
    assert_eq!(started.borrow()[0], ("id-1".to_owned(), 99));
    snapshot(&ui, "home");
    nav("right");
    nav("confirm");
    assert_eq!(ui.get_detail().game_id, "id-1");
    nav("back");
    ui.set_current_page("library".into());
    rebuild_grid(&ui);
    settle();
    assert_eq!(ui.get_ui_zone(), 2);
    nav("right");
    nav("down");
    assert_eq!(ui.get_ui_index(), 6);
    nav("up");
    snapshot(&ui, "library");
    nav("secondary");
    assert!(ui.get_detail_open());
    snapshot(&ui, "details");
    nav("right");
    nav("down");
    nav("confirm");
    assert_eq!(started.borrow()[1], ("id-1".to_owned(), 1));
    nav("back");
    ui.set_current_page("favorites".into());
    settle();
    nav("down");
    nav("confirm");
    assert_eq!(started.borrow()[2], ("id-6".to_owned(), 99));
    for _ in 0..30 {
        nav("down");
    }
    assert_eq!(ui.get_grid_index(), 101);
    assert!(ui.get_grid_content_y() < 0.);
    assert!(ui.get_grid_window_start() > 0);
    update_game(&ui, "id-101", |item| item.favorite = true);
    let last = ui.get_grid_window_rows().iter().last().unwrap();
    assert!(last.games.row_data(1).unwrap().favorite);
    assert!(ui.get_library_games().row_data(101).unwrap().favorite);
    ui.window().set_size(slint::PhysicalSize::new(1000, 620));
    settle();
    assert_eq!(ui.get_grid_cols(), 4);
    snapshot(&ui, "narrow");
    let pixels = ui.window().take_snapshot().unwrap();
    let middle = &pixels.as_slice()[280_000..480_000];
    assert!(
        middle.iter().any(|p| p.r > 180),
        "focused last row should be visible"
    );
    assert_eq!(
        ui.get_grid_window_rows()
            .iter()
            .last()
            .unwrap()
            .games
            .row_count(),
        3
    );
}

#[test]
fn keyboard_routes_game_keys_and_pause_has_confirmation() {
    let ui = window();
    let keys = Rc::new(RefCell::new(Vec::new()));
    ui.on_keyboard_input({
        let keys = keys.clone();
        move |text, down| keys.borrow_mut().push((text.to_string(), down))
    });
    let press = |text: SharedString| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
        settle();
    };
    ui.set_current_page("playing".into());
    settle();
    for key in [Key::Return.into(), "q".into(), "e".into(), "x".into()] {
        press(key);
    }
    assert_eq!(
        *keys.borrow(),
        ["enter", "q", "e", "x"]
            .into_iter()
            .flat_map(|k| [(k.to_owned(), true), (k.to_owned(), false)])
            .collect::<Vec<_>>()
    );
    ui.set_pause_open(true);
    settle();
    press(Key::DownArrow.into());
    press(Key::RightArrow.into());
    assert_eq!(ui.get_slot(), 1);
    press(Key::DownArrow.into());
    snapshot(&ui, "pause");
    press(Key::Return.into());
    assert_eq!(ui.get_pending_action(), 2);
    snapshot(&ui, "confirm");
    press(Key::Escape.into());
    assert_eq!(ui.get_pending_action(), -1);
    assert!(ui.get_pause_open());
    let saved = Rc::new(std::cell::Cell::new(0));
    ui.on_save_state({
        let saved = saved.clone();
        move || saved.set(saved.get() + 1)
    });
    press(Key::Return.into());
    assert_eq!(saved.get(), 0);
    press(Key::Return.into());
    assert_eq!(saved.get(), 1);
    ui.set_pause_open(false);
    ui.set_current_page("home".into());
    settle();
    press("c".into());
    press("a".into());
    assert_eq!(ui.get_library_query(), "a");
    press(Key::Escape.into());
    assert!(!ui.get_text_edit_active());
    show_load_error(&ui, "Missing ROM");
    assert_eq!(ui.get_load_error(), "Missing ROM");
}

#[test]
fn pointer_targets_do_not_fall_through_to_launch() {
    use slint::platform::PointerEventButton;
    let ui = window();
    let clicked = Rc::new(RefCell::new(Vec::new()));
    ui.on_toggle_library_favorite({
        let clicked = clicked.clone();
        move |id| clicked.borrow_mut().push(id.to_string())
    });
    ui.on_start_game({
        let clicked = clicked.clone();
        move |_, _| clicked.borrow_mut().push("launched".into())
    });
    ui.set_current_page("library".into());
    ui.set_library_games(games(2));
    rebuild_grid(&ui);
    settle();
    let click = |x, y| {
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
    };
    click(78., 205.);
    assert_eq!(clicked.borrow().as_slice(), &["id-0"]);
    click(249., 387.);
    assert!(ui.get_detail_open());
    assert_eq!(ui.get_detail().game_id, "id-0");
    click(140., 200.);
    assert!(!ui.get_detail_open());
    click(160., 230.);
    assert_eq!(clicked.borrow().as_slice(), &["id-0", "launched"]);
}

/// GFX-001/002/004 验收：处理结果经 game-frame 显示路径可见（截图断言），
/// 无滤镜基线与关闭后恢复原图一致，扫描线在 2× 下逐行压暗。
#[test]
fn picture_pipeline_shows_baseline_inversion_and_scanline() {
    let ui = window();
    ui.set_current_page("playing".into());
    settle();
    let (w, h) = (32u32, 32u32);
    let source: std::sync::Arc<Vec<u8>> = std::sync::Arc::new(
        (0..w * h)
            .flat_map(|i| {
                let v = (i % w) as u8 * 7;
                [v, 255 - v, (v / 2) + 40, 255]
            })
            .collect(),
    );
    let show = |ui: &AppWindow, rgba: &[u8], bw: u32, bh: u32, dw: u32, dh: u32, nearest: bool| {
        let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(bw, bh);
        buf.make_mut_bytes().copy_from_slice(rgba);
        ui.set_game_frame(slint::Image::from_rgba8(buf));
        ui.set_display_w(dw as f32);
        ui.set_display_h(dh as f32);
        ui.set_gfx_nearest(nearest);
        settle();
    };
    // 显示矩形：沉浸式下内容区即整窗 (0,0,w,h) 内居中；测试后端 scale = 1
    let rect = |ui: &AppWindow, dw: f32, dh: f32| {
        let size = ui.window().size();
        let x = (size.width as f32 - dw) / 2.;
        let y = (size.height as f32 - dh) / 2.;
        (x as usize, y as usize)
    };
    show(&ui, &source, w, h, w, h, true);
    let baseline = ui.window().take_snapshot().unwrap();
    let pw = baseline.width() as usize;
    let (bx, by) = rect(&ui, w as f32, h as f32);
    let sample = |px: &slint::SharedPixelBuffer<slint::Rgba8Pixel>, x: usize, y: usize| {
        let p = px.as_slice()[y * pw + x];
        (p.r, p.g, p.b)
    };
    // 无滤镜基线：1:1 最近邻逐像素等于源
    for (i, j) in [(2usize, 3usize), (17, 9), (30, 31)] {
        let s = (i as u32 * w + j as u32) as usize * 4;
        assert_eq!(sample(&baseline, bx + j, by + i), (source[s], source[s + 1], source[s + 2]));
    }
    // 着色器反色（GFX-001 验收：窗口截图可见反色）
    let inverted = graphics::render_for_test(source.clone(), [w, h, w, h, 99, 100, 0, 0]).unwrap();
    show(&ui, &inverted, w, h, w, h, true);
    let snapshot = ui.window().take_snapshot().unwrap();
    for (i, j) in [(2usize, 3usize), (17, 9)] {
        let s = (i as u32 * w + j as u32) as usize * 4;
        assert_eq!(
            sample(&snapshot, bx + j, by + i),
            (255 - source[s], 255 - source[s + 1], 255 - source[s + 2]),
            "截图应显示反色"
        );
    }
    // 关闭后恢复原图：整帧像素与基线一致
    show(&ui, &source, w, h, w, h, true);
    let restored = ui.window().take_snapshot().unwrap();
    assert_eq!(restored.as_bytes(), baseline.as_bytes());
    // 扫描线 2×：同一源行块内，暗行严格亮于… 亮行严格暗于原色
    let (dw, dh) = (64u32, 64u32);
    let scanline = graphics::render_for_test(source.clone(), [w, h, dw, dh, 1, 100, 0, 0]).unwrap();
    show(&ui, &scanline, dw, dh, dw, dh, true);
    let scanned = ui.window().take_snapshot().unwrap();
    let (sx, sy) = rect(&ui, dw as f32, dh as f32);
    let column = 16usize; // 显示列 16 → 2× 后对应源列 8 → r = 56
    let bright = sample(&scanned, sx + column, sy + 0).0;
    let dark = sample(&scanned, sx + column, sy + 1).0;
    assert_eq!(bright, 56, "2× 下首行应保持源色");
    assert!(dark < bright, "扫描线应压暗块内第二行（{dark} < {bright}）");
}

// 可选的本地预览。只读指定的索引与缓存，绝不打开 ROM 或联网。
#[test]
fn desktop_reference_screens() {
    let ui = window();
    let items = games(12);
    if let Some(index) = env::var_os("RETROBOX_PREVIEW_INDEX") {
        let catalog = GameLibrary::open(index).unwrap();
        for (i, stem) in [
            "1943", "burningf", "dorunrun", "1942", "mslug", "sf2", "dino", "punisher", "aa",
            "1944", "kof97", "mslug2",
        ]
        .iter()
        .enumerate()
        {
            if let Some(e) = catalog
                .entries()
                .iter()
                .find(|e| e.path.file_stem().and_then(|s| s.to_str()) == Some(*stem))
            {
                let mut game = items.row_data(i).unwrap();
                game.title = (*stem).into();
                game.platform = platforms::display_for(&e.platform).into();
                game.favorite = false;
                if let Some(buffer) = decode_cover_buffer(e.cover_path.as_deref()) {
                    game.backdrop = slint::Image::from_rgba8(backdrop(&buffer));
                    game.cover = slint::Image::from_rgba8(buffer);
                }
                items.set_row_data(i, game);
            }
        }
    }
    // 模拟已有游玩记录的手柄会话，不读取用户存档。
    ui.set_pad_input(true);
    ui.set_now_unix(1800);
    let mut selected = items.row_data(0).unwrap();
    selected.last_played_at = 1200;
    selected.has_auto = true;
    selected.save_count = 2;
    items.set_row_data(0, selected);
    ui.set_library_games(items.clone());
    ui.set_recent_games(items);
    ui.set_platform_cards(ModelRc::new(VecModel::from(
        ["ARCADE", "GBA", "SNES", "NDS"]
            .iter()
            .map(|s| PlatformCard {
                label: (*s).into(),
                id: s.to_lowercase().into(),
                count: 12,
            })
            .collect::<Vec<_>>(),
    )));
    ui.set_platform_chips(ModelRc::new(VecModel::from(
        PROFILES
            .iter()
            .map(|p| PlatformChip {
                id: p.id.into(),
                label: p.display_name.into(),
            })
            .collect::<Vec<_>>(),
    )));
    rebuild_grid(&ui);
    snapshot(&ui, "preview-home");
    ui.set_current_page("library".into());
    ui.set_library_platform("arcade".into());
    snapshot(&ui, "preview-library");
    assert_eq!(ui.get_grid_cols(), 5);
    assert!((ui.get_grid_step() - 248.).abs() < 2.);
    ui.set_current_page("settings".into());
    ui.set_settings_category(3);
    settle();
    assert_eq!(ui.get_ui_index(), 3);
    ui.invoke_ui_action("confirm".into());
    assert_eq!((ui.get_ui_zone(), ui.get_ui_index()), (2, 0));
    snapshot(&ui, "preview-settings");
    ui.window().set_size(slint::PhysicalSize::new(1000, 620));
    ui.set_is_english(true);
    snapshot(&ui, "preview-settings-small");
    ui.invoke_ui_action("down".into());
    ui.invoke_ui_action("confirm".into());
    assert!(ui.get_manual_open());
    snapshot(&ui, "manual");
    ui.invoke_ui_action("back".into());
    assert!(!ui.get_manual_open());
    ui.set_current_page("library".into());
    snapshot(&ui, "preview-library-small");
    assert_eq!(ui.get_grid_cols(), 4);
    ui.invoke_ui_action("search".into());
    settle();
    assert!(ui.get_text_edit_active());
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "z".into() });
    assert_eq!(ui.get_library_query(), "z");
}

#[cfg(unix)]
#[test]
#[ignore = "standalone Slint event loop, RETROBOX_TEST_BINARY, temporary BIOS and two NDS ROMs"]
fn nds_save_exit_switch_and_resume() {
    i_slint_backend_testing::init_integration_test_with_system_time();
    let ui = AppWindow::new().unwrap();
    let bios = PathBuf::from(env::var_os("RETROBOX_BIOS_DIR").unwrap());
    let root = bios.join(format!("test-session-{}", rand::random::<u64>()));
    let a = PathBuf::from(env::var_os("RETROBOX_NDS_ROM").unwrap());
    let b = PathBuf::from(env::var_os("RETROBOX_NDS_SECOND").unwrap());
    ui.set_bios_path(bios.to_string_lossy().into_owned().into());
    ui.set_bios_bootable(true);
    ui.set_current_page("library".into());
    ui.show().unwrap();
    let rt = Rc::new(RefCell::new(Runtime::new(load_platform_core)));
    let provider = LocalFolderProvider::new(&root).unwrap();
    let session = ui_io::Session {
        io: ui_io::UiIo::new(&ui, rt.clone()),
        engine: Arc::new(Mutex::new(Engine::new(Box::new(provider)))),
        library: Arc::new(Mutex::new(GameLibrary::open(root.join("library.tsv")).unwrap())),
    };
    let settle = || {
        let timer = slint::Timer::default();
        let ui = ui.clone_strong();
        let clock = std::time::Instant::now();
        let rt = rt.clone();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(10), move || {
            assert!(clock.elapsed() < Duration::from_secs(20));
            if !ui.get_busy() && !rt.borrow().frame_pending && !ui.get_library_loading() {
                slint::quit_event_loop().unwrap();
            }
        });
        slint::run_event_loop().unwrap();
    };
    for (i, path) in [a.clone(), b, a].into_iter().enumerate() {
        session.launch(&ui, &rt.borrow(), ui_io::LaunchSource::File(path), AUTO_SLOT as i32);
        settle();
        assert_eq!(ui.get_current_page(), "playing", "{}", ui.get_load_error());
        if i == 2 {
            assert_eq!(ui.get_state_message(), "auto-loaded");
        }
        session.remote_frame(&mut rt.borrow_mut());
        settle();
        assert!(rt.borrow().remote.is_some());
        ui.set_pause_open(true);
        if i == 0 {
            // 用普通文件挡住测试存档目录，确保失败不会关闭核心。
            let dir = root.join("local");
            std::fs::remove_dir(&dir).unwrap();
            std::fs::write(&dir, b"blocked").unwrap();
            session.save(&ui, &rt.borrow(), true);
            settle();
            assert_eq!(ui.get_state_message(), "exit-error");
            assert!(ui.get_pause_open() && rt.borrow().remote.is_some());
            std::fs::remove_file(&dir).unwrap();
            std::fs::create_dir(&dir).unwrap();
        }
        session.save(&ui, &rt.borrow(), true);
        settle();
        assert_eq!(ui.get_current_page(), "library");
        assert!(rt.borrow().remote.is_none() && !rt.borrow().has_game());
        assert_eq!(ui.get_state_message(), "auto-saved");
    }
}


#[test]
fn platform_strip_reveals_focused_and_selected_chip() {
    let ui = window();
    ui.set_library_games(games(12));
    ui.set_platform_chips(ModelRc::new(VecModel::from(
        PROFILES
            .iter()
            .map(|p| PlatformChip {
                id: p.id.into(),
                label: p.display_name.into(),
            })
            .collect::<Vec<_>>(),
    )));
    rebuild_grid(&ui);
    ui.set_current_page("library".into());
    settle();
    assert_eq!((ui.get_ui_zone(), ui.get_chip_index()), (2, 0));
    // 从网格向上进入平台条后，方向键沿平台移动。
    ui.invoke_ui_action("up".into());
    settle();
    snapshot(&ui, "platform-strip-start");
    assert_eq!((ui.get_ui_zone(), ui.get_ui_index()), (1, 0));

    for _ in 0..10 {
        ui.invoke_ui_action("right".into());
        settle();
    }
    assert_eq!(
        (ui.get_ui_zone(), ui.get_ui_index(), ui.get_chip_index()),
        (1, 10, 10)
    );
    snapshot(&ui, "platform-strip-middle");

    // 末尾平台保持选中后离开再进入游戏库：重新创建的筛选条也要定位到该标签。
    ui.set_library_platform("java".into());
    ui.set_chip_index(PROFILES.len() as i32);
    ui.invoke_ui_action("back".into());
    settle();
    ui.set_current_page("library".into());
    settle();
    snapshot(&ui, "platform-strip-return");

    // 窄窗口英文界面：最长的平台名不得被省略号截断。
    ui.set_library_platform("nes".into());
    ui.set_chip_index(1);
    ui.invoke_ui_action("up".into());
    settle();
    assert_eq!((ui.get_ui_zone(), ui.get_ui_index()), (1, 1));
    ui.set_is_english(true);
    ui.window().set_size(slint::PhysicalSize::new(1000, 620));
    settle();
    snapshot(&ui, "platform-strip-english-small");
}

#[test]
fn psp_quality_panel_routes_controls_and_cancel_discards_draft() {
    use slint::Model;
    let ui = window();
    let rt = Rc::new(RefCell::new(Runtime::new(load_platform_core)));
    let io = ui_io::UiIo::new(&ui, rt.clone());
    let path = std::env::temp_dir().join(format!("retrobox-{}.json", rand::random::<u64>()));
    let _display = graphics::bind(&ui, &io, rt.clone(), path.clone());
    ui.set_gfx_open(true);
    ui.invoke_graphics(10, 0);
    for _ in 0..=PROFILES.len() {
        if ui.get_gfx_values().row_count() == 13 { break; }
        ui.invoke_graphics(0, 1);
    }
    assert_eq!(ui.get_gfx_values().row_count(), 13);
    for (index, expected) in [(9, "8x"), (10, "2x"), (11, "x2")] {
        ui.set_gfx_index(index);
        ui.invoke_ui_action(if index == 9 { "left" } else { "right" }.into());
        assert!(ui.get_gfx_open());
        assert_eq!(ui.get_gfx_values().row_data(index as usize).unwrap(), expected);
    }
    snapshot(&ui, "psp-quality");
    ui.invoke_graphics(12, 0);
    assert!(!ui.get_gfx_open());
    assert!(rt.borrow().display_profiles.entries.is_empty());
    assert!(!path.exists());
}
