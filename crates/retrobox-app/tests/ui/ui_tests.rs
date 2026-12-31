use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
use retrobox_app::app_context::load_platform_core;
use retrobox_app::cover_cache::{backdrop, decode_cover_buffer};
use retrobox_app::library_presenter::{bind_grid, rebuild_grid, update_game, GRID_INDEX};
use retrobox_app::view_model::show_load_error;
use retrobox_app::{
    bindings, graphics, library_presenter, macos_shell, ui_io, window_shell,
};
#[cfg(unix)]
use retrobox_app::Engine;
use retrobox_domain::platform::{self as platforms, PROFILES};
#[cfg(unix)]
use retrobox_domain::save::AUTO_SLOT;
use retrobox_emulator::runtime::Runtime;
use retrobox_library::catalog::GameLibrary;
use retrobox_ui::*;
use slint::platform::{Key, WindowEvent};
use slint::{Model, ModelRc, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::env;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
                ..Default::default()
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
                ..Default::default()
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
    assert_eq!(ui.get_manual_slot_count() as usize, retrobox_save::MANUAL_SLOTS.len());
    for expected in (2..10).chain([0]) {
        press(Key::RightArrow.into());
        assert_eq!(ui.get_slot(), expected);
    }
    press(Key::LeftArrow.into());
    assert_eq!(ui.get_slot(), 9);
    ui.set_slot(1);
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
    click(78., 174.);
    assert_eq!(clicked.borrow().as_slice(), &["id-0"]);
    click(249., 372.);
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
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    )));
    ui.set_platform_chips(ModelRc::new(VecModel::from(
        PROFILES
            .iter()
            .map(|p| PlatformChip {
                id: p.id.into(),
                label: p.display_name.into(),
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    )));
    rebuild_grid(&ui);
    snapshot(&ui, "preview-home");
    ui.set_current_page("library".into());
    ui.set_library_platform("arcade".into());
    snapshot(&ui, "preview-library");
    assert_eq!(ui.get_grid_cols(), 5);
    assert!((ui.get_grid_step() - 264.).abs() < 2.);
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
    let rt = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let provider = retrobox_sync::sync::LocalFolderProvider::new(&root).unwrap();
    let session = ui_io::Session {
        io: ui_io::UiIo::new(&ui, rt.clone()),
        engine: Arc::new(Mutex::new(Engine::new(Box::new(provider)))),
        library: Arc::new(Mutex::new(GameLibrary::open(root.join("library.tsv")).unwrap())),
        sram_dir: root.join("sram"),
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
                ..Default::default()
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
    let rt = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let io = ui_io::UiIo::new(&ui, rt.clone());
    let path = std::env::temp_dir().join(format!("retrobox-{}.json", rand::random::<u64>()));
    let _display = graphics::bind(&ui, &io, rt.clone(), path.clone());
    ui.set_gfx_open(true);
    ui.invoke_graphics(10, 0);
    for _ in 0..=PROFILES.len() {
        if ui.get_gfx_values().row_count() == 18 { break; }
        ui.invoke_graphics(0, 1);
    }
    assert_eq!(ui.get_gfx_values().row_count(), 18);
    for (index, expected) in [(8, "8x"), (9, "2x"), (10, "x2")] {
        ui.set_gfx_index(index);
        ui.invoke_ui_action(if index == 8 { "left" } else { "right" }.into());
        assert!(ui.get_gfx_open());
        assert_eq!(ui.get_gfx_values().row_data(index as usize).unwrap(), expected);
    }
    snapshot(&ui, "psp-quality");
    ui.invoke_graphics(12, 0);
    assert!(!ui.get_gfx_open());
    assert!(rt.borrow().display_profiles.entries.is_empty());
    assert!(!path.exists());
}

#[test]
fn all_platforms_start_without_a_display_filter() {
    let profiles = retrobox_video::graphics::Profiles::default();
    for platform in PROFILES.iter() {
        let scope = format!("game/{}/test/default", platform.id);
        assert_eq!(profiles.effective(&scope, platform.id).effect, 0, "{}", platform.id);
    }
}

#[test]
fn shader_panel_cycles_previews_cancels_and_saves() {
    use slint::Model;
    let ui = window();
    let rt = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let io = ui_io::UiIo::new(&ui, rt.clone());
    let path = std::env::temp_dir().join(format!("retrobox-shader-{}.json", rand::random::<u64>()));
    let _display = graphics::bind(&ui, &io, rt.clone(), path.clone());
    ui.set_gfx_open(true);
    ui.invoke_graphics(10, 0);
    ui.set_gfx_index(1);
    for label in ["扫描线", "CRT 显像管", "LCD 网格", "GB 四色", "琥珀单色", "街机荫罩", "掌机 RGB 点阵", "柔光 CRT", "复合视频", "曲面显像管", "慢响应 LCD", "荧光余辉", "模拟录像带", "清晰像素"] {
        ui.invoke_ui_action("right".into());
        assert_eq!(ui.get_gfx_values().row_data(1).unwrap(), label);
    }
    ui.invoke_graphics(12, 0);
    assert!(rt.borrow().display_profiles.entries.is_empty());
    ui.set_gfx_open(true);
    ui.invoke_graphics(10, 0);
    ui.set_gfx_index(1);
    ui.invoke_ui_action("left".into());
    ui.invoke_ui_action("left".into());
    for index in [2, 3, 4, 5, 6] {
        ui.set_gfx_index(index);
        ui.invoke_ui_action("right".into());
        assert_eq!(ui.get_gfx_values().row_data(1).unwrap(), "模拟录像带");
    }
    ui.invoke_graphics(11, 0);
    assert_eq!(rt.borrow().display_profiles.effective("*", "nes").effect, 13);
    std::fs::remove_file(path).ok();
}

#[test]
fn enhance_panel_controls_super_res_sharpness_and_frame_gen() {
    use retrobox_video::enhance::{FrameGenMode, SuperResMode};
    use slint::Model;
    let ui = window();
    let rt = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let io = ui_io::UiIo::new(&ui, rt.clone());
    let path = std::env::temp_dir().join(format!("retrobox-enh-{}.json", rand::random::<u64>()));
    let _display = graphics::bind(&ui, &io, rt.clone(), path.clone());
    ui.set_gfx_open(true);
    ui.invoke_graphics(10, 0);
    assert_eq!(ui.get_gfx_values().row_count(), 15);

    // 9: Super Res (Auto -> PixelArt), 10: Sharpness (20% -> 25%), 11: Frame Gen (Off -> 2x)
    ui.set_gfx_index(8);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_gfx_values().row_data(8).unwrap(), "像素边缘");
    ui.set_gfx_index(9);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_gfx_values().row_data(9).unwrap(), "25%");
    ui.set_gfx_index(10);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_gfx_values().row_data(10).unwrap(), "2× 插帧");
    for index in 11..=13 {
        ui.set_gfx_index(index);
        ui.invoke_ui_action("right".into());
    }

    ui.invoke_graphics(11, 0);
    assert!(!ui.get_gfx_open());
    let effective = rt.borrow().display_profiles.effective("*", "nes");
    assert_eq!(effective.enhance.super_res, SuperResMode::PixelArt);
    assert_eq!(effective.enhance.sharpness, 25);
    assert_eq!(effective.color.labels(), ["105%", "105%", "1.05"]);
    assert_eq!(effective.enhance.frame_gen, FrameGenMode::Fixed2x);
    std::fs::remove_file(path).ok();
}

#[test]
fn frameless_header_double_click_maximize_top_left_traffic_lights_and_exit_confirm() {
    use slint::platform::PointerEventButton;
    let ui = window();
    let requested = Rc::new(std::cell::Cell::new(0));
    let minimized = Rc::new(std::cell::Cell::new(0));
    let confirmed = Rc::new(RefCell::new(Vec::new()));
    let cancelled = Rc::new(std::cell::Cell::new(0));
    ui.on_request_app_exit({
        let ui_weak = ui.as_weak();
        let requested = requested.clone();
        move || {
            requested.set(requested.get() + 1);
            let ui = ui_weak.unwrap();
            ui.set_app_exit_has_game(true);
            ui.set_app_exit_can_save(true);
            ui.set_app_exit_focus(2);
            ui.set_app_exit_confirm_open(true);
        }
    });
    ui.on_minimize_window({
        let minimized = minimized.clone();
        move || minimized.set(minimized.get() + 1)
    });
    ui.on_confirm_app_exit({
        let confirmed = confirmed.clone();
        let ui_weak = ui.as_weak();
        move |save_first| {
            confirmed.borrow_mut().push(save_first);
            ui_weak.unwrap().set_app_exit_confirm_open(false);
        }
    });
    ui.on_cancel_app_exit({
        let cancelled = cancelled.clone();
        let ui_weak = ui.as_weak();
        move || {
            cancelled.set(cancelled.get() + 1);
            ui_weak.unwrap().set_app_exit_confirm_open(false);
        }
    });

    let hover = |x, y| {
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(x, y),
        });
        settle();
    };
    let click = |x, y| {
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
    };
    // 右上角已移除最大化与关闭按钮：点击原右上角位置不触发最大化或退出
    click(1205., 32.);
    assert!(!ui.window().is_maximized());
    click(1249., 32.);
    assert_eq!(requested.get(), 0);

    // 双击顶栏空白区仍可切换最大化
    click(340., 32.);
    click(340., 32.);
    assert!(ui.window().is_maximized());

    // 左上角默认隐藏，未悬浮时点击不触发；悬浮左上角后显示 macOS 三大键
    hover(500., 32.);
    hover(28., 32.);
    snapshot(&ui, "traffic-lights-hover");
    // 点击绿键 (71, 32) 切换独占全屏
    assert!(!ui.window().is_fullscreen());
    click(71., 32.);
    assert!(ui.window().is_fullscreen());
    hover(28., 32.);
    click(71., 32.);
    assert!(!ui.window().is_fullscreen());
    // 点击黄键 (51, 32) 触发最小化
    hover(28., 32.);
    click(51., 32.);
    assert_eq!(minimized.get(), 1);

    // 点击红键 (31, 32) 打开确认退出弹框，支持手柄/键盘选焦、取消与自动存档退出
    hover(28., 32.);
    click(31., 32.);
    assert_eq!(requested.get(), 1);
    assert!(ui.get_app_exit_confirm_open());
    assert_eq!(ui.get_app_exit_focus(), 2);
    ui.invoke_ui_action("left".into());
    assert_eq!(ui.get_app_exit_focus(), 1);
    ui.invoke_ui_action("back".into());
    assert_eq!(cancelled.get(), 1);
    assert!(!ui.get_app_exit_confirm_open());

    hover(28., 32.);
    click(31., 32.);
    assert!(ui.get_app_exit_confirm_open());
    ui.invoke_ui_action("confirm".into());
    assert_eq!(*confirmed.borrow(), vec![true]);
}

#[test]
fn p0_focus_fixes_cover_conflict_drawer_bios_and_manual_pairing() {
    let ui = window();
    let choices = Rc::new(RefCell::new(Vec::new()));
    ui.on_resolve_conflict({
        let choices = choices.clone();
        let weak = ui.as_weak();
        move |choice| {
            choices.borrow_mut().push(choice.to_string());
            weak.unwrap().set_sync_status("synced".into());
        }
    });
    // 1) 冲突弹窗完全可用方向键与确认/返回控制
    ui.set_sync_status("conflict".into());
    settle();
    assert_eq!(ui.get_conflict_focus(), 0);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_conflict_focus(), 1);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(*choices.borrow(), vec!["remote"]);
    assert_eq!(ui.get_sync_status(), "synced");

    // 2) 抽屉末项为局域网联机，上移到关于与开源许可，关闭后恢复原焦点。
    ui.set_current_page("home".into());
    ui.set_recent_games(games(3));
    ui.set_ui_zone(1);
    ui.set_ui_index(2);
    ui.invoke_ui_action("menu".into());
    assert!(ui.get_drawer_open());
    for _ in 0..10 {
        ui.invoke_ui_action("down".into());
    }
    assert_eq!(ui.get_ui_index(), 5, "focus stops at LAN Netplay");
    ui.invoke_ui_action("up".into());
    assert_eq!(ui.get_ui_index(), 4);
    ui.invoke_ui_action("confirm".into());
    assert!(!ui.get_drawer_open());
    assert!(ui.get_about_open());
    assert_eq!((ui.get_ui_zone(), ui.get_ui_index()), (1, 2));
    ui.invoke_ui_action("back".into());
    assert!(!ui.get_about_open());

    // 3) 设置页 BIOS 列表支持上下焦点与滚动，且顶部按上可回到返回栏
    let bios: Vec<BiosFileInfo> = (0..18)
        .map(|i| BiosFileInfo {
            name: format!("bios_{i}.bin").into(),
            detail: "ok".into(),
            ok: true,
            platform: "PS1".into(),
            required: false,
        })
        .collect();
    ui.set_bios_files(ModelRc::new(VecModel::from(bios)));
    ui.set_current_page("settings".into());
    ui.set_settings_category(4);
    settle();
    ui.invoke_ui_action("up".into());
    ui.invoke_ui_action("up".into());
    ui.invoke_ui_action("up".into());
    ui.invoke_ui_action("up".into());
    ui.invoke_ui_action("up".into());
    assert_eq!((ui.get_ui_zone(), ui.get_ui_index()), (0, 0));
    ui.invoke_ui_action("down".into());
    ui.invoke_ui_action("confirm".into());
    assert_eq!((ui.get_ui_zone(), ui.get_ui_index()), (2, 0));
    for _ in 0..24 {
        ui.invoke_ui_action("down".into());
    }
    assert_eq!(ui.get_ui_index(), 20);
    assert_eq!(ui.get_ui_zone(), 2);

    // 4) 手动 IP 配对展开后焦点可步进到 IP、PIN 与 配对按钮
    ui.set_settings_category(3);
    ui.set_ui_zone(2);
    ui.set_ui_index(1);
    ui.invoke_ui_action("confirm".into());
    assert!(ui.get_manual_open());
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_ui_index(), 2);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_ui_index(), 3);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_ui_index(), 4);
}

#[test]
fn p1_search_chips_sort_coexist_and_detail_slot_tools() {
    let ui = window();
    ui.set_library_games(games(12));
    ui.set_platform_chips(ModelRc::new(VecModel::from(vec![
        PlatformChip {
            id: "gba".into(),
            label: "GBA".into(),
            ..Default::default()
        },
        PlatformChip {
            id: "nes".into(),
            label: "NES".into(),
            ..Default::default()
        },
    ])));
    rebuild_grid(&ui);
    ui.set_current_page("library".into());
    ui.set_library_query("星".into());
    settle();

    let sorted = Rc::new(std::cell::Cell::new(0));
    ui.on_sort_library({
        let weak = ui.as_weak();
        let sorted = sorted.clone();
        move || {
            let ui = weak.unwrap();
            ui.set_sort_mode((ui.get_sort_mode() + 1) % 3);
            sorted.set(sorted.get() + 1);
        }
    });
    // 点击搜索状态下的排序按钮（平台筛选条与排序按钮不被搜索框遮挡）
    let click_sort = slint::LogicalPosition::new(1165., 93.);
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: click_sort,
        button: slint::platform::PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: click_sort,
        button: slint::platform::PointerEventButton::Left,
    });
    settle();
    assert_eq!(sorted.get(), 1);
    assert_eq!(ui.get_sort_mode(), 1);

    // 焦点快捷键切换排序也正常生效
    ui.set_ui_zone(1);
    ui.invoke_ui_action("secondary".into());
    assert_eq!(sorted.get(), 2);
    assert_eq!(ui.get_sort_mode(), 2);
    ui.set_library_query("".into());

    // 详情弹层：槽位元数据读取 + 删除槽位 + 改名回调
    let inspected = Rc::new(RefCell::new(Vec::new()));
    let deleted = Rc::new(std::cell::Cell::new(0));
    let renamed = Rc::new(RefCell::new(String::new()));
    ui.on_inspect_slots_for({
        let inspected = inspected.clone();
        move |id| inspected.borrow_mut().push(id.to_string())
    });
    ui.on_delete_selected_slot({
        let deleted = deleted.clone();
        move || deleted.set(deleted.get() + 1)
    });
    ui.on_rename_game_prompt({
        let renamed = renamed.clone();
        move |name| *renamed.borrow_mut() = name.to_string()
    });
    ui.set_save_slots(ModelRc::new(VecModel::from(vec![
        SaveSlotInfo {
            slot: 0,
            label: "Slot 01".into(),
            exists: true,
            detail: "12-23 18:00 · 64 KB · fceumm".into(),
            core_id: "fceumm".into(),
        },
    ])));
    ui.set_ui_zone(2);
    ui.set_ui_index(0);
    ui.invoke_ui_action("secondary".into());
    assert!(ui.get_detail_open());
    assert_eq!(*inspected.borrow(), vec!["id-0"]);
    ui.invoke_delete_selected_slot();
    ui.invoke_rename_game_prompt("新标题".into());
    assert_eq!(deleted.get(), 1);
    assert_eq!(*renamed.borrow(), "新标题");
}

#[test]
fn p2_playing_hud_virtual_pad_and_core_options_navigation() {
    use retrobox_ui::CoreOptionItem;
    let ui = window();
    ui.set_current_page("playing".into());
    ui.set_current_game_title("Chrono Trigger".into());
    ui.set_current_game_platform("SNES".into());
    ui.set_touch_controls(true);
    settle();

    let vpad_events = Rc::new(RefCell::new(Vec::new()));
    let speed_cycles = Rc::new(std::cell::Cell::new(0));
    let shots = Rc::new(std::cell::Cell::new(0));
    ui.on_virtual_input({
        let vpad_events = vpad_events.clone();
        move |bit, down| vpad_events.borrow_mut().push((bit, down))
    });
    ui.on_cycle_speed({
        let weak = ui.as_weak();
        let speed_cycles = speed_cycles.clone();
        move || {
            speed_cycles.set(speed_cycles.get() + 1);
            let ui = weak.unwrap();
            ui.set_fast_forward(if ui.get_fast_forward() == 1 { 2 } else { 1 });
        }
    });
    ui.on_take_screenshot({
        let shots = shots.clone();
        move || shots.set(shots.get() + 1)
    });

    ui.invoke_virtual_input(8, true);
    ui.invoke_virtual_input(8, false);
    ui.invoke_cycle_speed();
    ui.invoke_take_screenshot();
    assert_eq!(*vpad_events.borrow(), vec![(8, true), (8, false)]);
    assert_eq!(speed_cycles.get(), 1);
    assert_eq!(ui.get_fast_forward(), 2);
    assert_eq!(shots.get(), 1);

    // 核心选项浮层键盘导航与步进回调
    let stepped = Rc::new(RefCell::new(Vec::new()));
    let reset_calls = Rc::new(std::cell::Cell::new(0));
    ui.on_step_core_option({
        let stepped = stepped.clone();
        move |key, delta| stepped.borrow_mut().push((key.to_string(), delta))
    });
    ui.on_reset_core_options({
        let reset_calls = reset_calls.clone();
        move || reset_calls.set(reset_calls.get() + 1)
    });
    ui.set_core_options(ModelRc::new(VecModel::from(vec![
        CoreOptionItem {
            key: "snes_region".into(),
            desc: "Region".into(),
            info: "Console region".into(),
            current_value: "auto".into(),
            current_label: "Auto".into(),
            choices_text: "Auto / NTSC / PAL".into(),
        },
        CoreOptionItem {
            key: "snes_blend".into(),
            desc: "Color Blend".into(),
            info: "".into(),
            current_value: "enabled".into(),
            current_label: "Enabled".into(),
            choices_text: "Enabled / Disabled".into(),
        },
    ])));
    ui.set_core_options_index(0);
    ui.set_core_options_open(true);
    settle();

    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_core_options_index(), 1);
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("secondary".into());
    assert_eq!(*stepped.borrow(), vec![("snes_blend".to_owned(), 1)]);
    assert!(ui.get_confirm_dialog_open(), "reset core options must ask confirmation");
    assert_eq!(ui.get_confirm_dialog_kind(), "reset-core-options");
    assert_eq!(reset_calls.get(), 0, "must not reset before confirmation");
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    assert_eq!(reset_calls.get(), 1);
    assert!(!ui.get_confirm_dialog_open());
    ui.invoke_ui_action("back".into());
    assert!(!ui.get_core_options_open());
}

#[test]
fn perf_hud_and_localized_core_options_visual_snapshot() {
    use retrobox_emulator::libretro::CoreOptionEntry;
    use retrobox_ui::{CoreOptionItem, PerfSample};
    let ui = window();
    ui.set_current_page("playing".into());
    ui.set_current_game_title("Mario Kart: Double Dash!!".into());
    ui.set_current_game_platform("GameCube".into());
    ui.set_display_w(960.0);
    ui.set_display_h(720.0);
    let mut frame = vec![0u8; 320 * 240 * 4];
    for y in 0..240usize {
        for x in 0..320usize {
            let i = (y * 320 + x) * 4;
            frame[i] = ((x * 2) % 180 + 30) as u8;
            frame[i + 1] = ((y * 2) % 160 + 50) as u8;
            frame[i + 2] = 140;
            frame[i + 3] = 255;
        }
    }
    let mut pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(320, 240);
    pixels.make_mut_bytes().copy_from_slice(&frame);
    ui.set_game_frame(slint::Image::from_rgba8(pixels));

    assert_eq!(ui.get_perf_position(), "top-right");
    ui.set_perf_enabled(true);
    ui.set_perf_fg_active(true);
    ui.set_perf_fps_tone(1);
    ui.set_perf_fps_value("59.9".into());
    ui.set_perf_fps_meta("16.7 ms · 100%".into());
    ui.set_perf_interp_value("119.8".into());
    ui.set_perf_interp_meta("2× 插帧 · 120Hz".into());
    ui.set_perf_render_res("1280×1056 (2×)".into());
    ui.set_perf_upscale_res("2560×1920".into());
    ui.set_perf_sr_badge("MetalFX".into());
    ui.set_perf_sr_active(true);
    ui.set_perf_cpu_text("CPU 21%".into());
    ui.set_perf_speed_badge("1×".into());
    ui.set_perf_renderer_badge("Vulkan".into());
    ui.set_perf_chart_summary("最低 58 · 均 60 · 最高 60".into());
    ui.set_perf_target_ratio(0.45);
    let samples: Vec<PerfSample> = (0..32)
        .map(|i| PerfSample {
            ratio: if i == 18 { 0.36 } else { 0.44 + (i % 4) as f32 * 0.01 },
            interp_ratio: 0.88 - (i % 3) as f32 * 0.02,
            tone: if i == 18 { 2 } else { 1 },
        })
        .collect();
    ui.set_perf_history(ModelRc::new(VecModel::from(samples)));
    settle();
    snapshot(&ui, "preview-perf-hud");

    for corner in ["bottom-right", "bottom-left", "top-left", "top-right"] {
        ui.set_perf_position(corner.into());
        settle();
        assert_eq!(ui.get_perf_position(), corner);
    }

    let sample_entries = [
        CoreOptionEntry {
            key: "dolphin_efb_scale".into(),
            desc: "Graphics > Settings > Internal Resolution".into(),
            desc_zh: "图形 > 设置 > 3D 内部分辨率".into(),
            info: "Internal scale".into(),
            info_zh: "设置 GameCube/Wii 的内部渲染分辨率倍率".into(),
            values: vec![("4".into(), "4x Native".into())],
            values_zh: vec!["4× 原生 (2560×2112 · 适合 1440p)".into()],
            default_value: "1".into(),
            current_value: "4".into(),
        },
        CoreOptionEntry {
            key: "ppsspp_internal_resolution".into(),
            desc: "Rendering Resolution".into(),
            desc_zh: "3D 内部分辨率倍率".into(),
            info: "".into(),
            info_zh: "把 PSP 画面从原生 480×272 放大至最高 10× 4K 超清画质".into(),
            values: vec![("4".into(), "4x".into())],
            values_zh: vec!["4× (1920×1088)".into()],
            default_value: "2".into(),
            current_value: "4".into(),
        },
        CoreOptionEntry {
            key: "snes9x_mode7_hires".into(),
            desc: "HD Mode 7 Scale".into(),
            desc_zh: "高清 Mode 7 透视画质倍率".into(),
            info: "".into(),
            info_zh: "用核心直接把斜角地面超采样至高清画质".into(),
            values: vec![("4x".into(), "4x".into())],
            values_zh: vec!["4×".into()],
            default_value: "1x".into(),
            current_value: "4x".into(),
        },
    ];
    let rows: Vec<CoreOptionItem> = sample_entries
        .iter()
        .map(|e| CoreOptionItem {
            key: e.key.clone().into(),
            desc: e.display_desc(false).into(),
            info: e.display_info(false).into(),
            current_value: e.current_value.clone().into(),
            current_label: e.display_value_label(&e.current_value, false).into(),
            choices_text: e.display_choices(false).join(" / ").into(),
        })
        .collect();
    ui.set_core_options(ModelRc::new(VecModel::from(rows)));
    ui.set_core_options_index(0);
    ui.set_core_options_open(true);
    settle();
    snapshot(&ui, "preview-core-options-zh");
}

#[test]
fn p3_settings_key_capture_and_preferences_wiring() {
    let ui = window();
    ui.set_current_page("settings".into());
    ui.set_settings_category(0);
    settle();
    ui.set_ui_zone(2);

    let pos_steps = Rc::new(RefCell::new(Vec::new()));
    let vol_steps = Rc::new(RefCell::new(Vec::new()));
    let motion_toggles = Rc::new(std::cell::Cell::new(0));
    let prompt_steps = Rc::new(RefCell::new(Vec::new()));
    let captured = Rc::new(RefCell::new(Vec::new()));
    ui.on_cycle_perf_position({
        let pos_steps = pos_steps.clone();
        move |d| pos_steps.borrow_mut().push(d)
    });
    ui.on_step_volume({
        let vol_steps = vol_steps.clone();
        move |d| vol_steps.borrow_mut().push(d)
    });
    ui.on_toggle_reduce_motion({
        let weak = ui.as_weak();
        let motion_toggles = motion_toggles.clone();
        move || {
            motion_toggles.set(motion_toggles.get() + 1);
            let ui = weak.unwrap();
            ui.set_reduce_motion(!ui.get_reduce_motion());
        }
    });
    ui.on_cycle_prompt_style({
        let prompt_steps = prompt_steps.clone();
        move |d| prompt_steps.borrow_mut().push(d)
    });
    ui.on_capture_key({
        let weak = ui.as_weak();
        let captured = captured.clone();
        move |raw| {
            let ui = weak.unwrap();
            let action = ui.get_capturing_action().to_string();
            ui.set_capturing_action("".into());
            if let Some(mapped) = bindings::normalize_slint_key_name(raw.as_str()) {
                captured.borrow_mut().push((action, mapped));
            }
        }
    });

    // 常规与音频：监控位置切换 + 减弱动效 + 主音量 ←/→
    ui.set_ui_index(2);
    ui.invoke_ui_action("left".into());
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    assert_eq!(*pos_steps.borrow(), vec![-1, 1, 1]);
    ui.set_perf_enabled(true);
    ui.set_perf_position("top-right".into());
    settle();
    snapshot(&ui, "settings-general-perf");

    ui.set_ui_index(3);
    ui.invoke_ui_action("confirm".into());
    settle();
    assert_eq!(motion_toggles.get(), 1);
    assert!(ui.get_reduce_motion());
    assert!(ui.global::<retrobox_ui::Theme>().get_reduce_motion());

    ui.set_ui_index(4);
    ui.invoke_ui_action("left".into());
    ui.invoke_ui_action("right".into());
    assert_eq!(*vol_steps.borrow(), vec![-10, 10]);

    // 更新通道切换（←/→）与软件更新动作触发（移除重复关于行后 ui-index 6..7）
    let upd_channel_steps = Rc::new(RefCell::new(Vec::new()));
    let upd_triggers = Rc::new(std::cell::Cell::new(0));
    ui.on_cycle_update_channel({
        let steps = upd_channel_steps.clone();
        let weak = ui.as_weak();
        move |d| {
            steps.borrow_mut().push(d);
            let ui = weak.unwrap();
            let next = if ui.get_update_channel() == "beta" {
                "stable"
            } else {
                "beta"
            };
            ui.set_update_channel(next.into());
        }
    });
    ui.on_check_or_apply_update({
        let weak = ui.as_weak();
        let triggers = upd_triggers.clone();
        move || {
            triggers.set(triggers.get() + 1);
            let ui = weak.unwrap();
            ui.set_update_state("downloading".into());
            ui.set_update_progress(64);
            ui.set_update_latest_version("0.2.5".into());
        }
    });
    ui.set_ui_index(6);
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("left".into());
    assert_eq!(*upd_channel_steps.borrow(), vec![1, -1]);
    ui.set_ui_index(7);
    ui.invoke_ui_action("confirm".into());
    settle();
    assert_eq!(upd_triggers.get(), 1);
    assert_eq!(ui.get_update_state(), "downloading");
    assert_eq!(ui.get_update_progress(), 64);

    // 手柄与按键：按键提示风格切换（位于舞台下方 3 + key_bindings.len()）+ 改键捕获拦截下一个按键
    ui.set_settings_category(5);
    ui.set_ui_zone(2);
    ui.set_ui_index(3);
    ui.invoke_ui_action("right".into());
    assert_eq!(*prompt_steps.borrow(), vec![1]);

    ui.set_capturing_action("a".into());
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "z".into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "z".into() });
    settle();
    assert_eq!(ui.get_capturing_action(), "");
    assert_eq!(*captured.borrow(), vec![("a".to_owned(), "z".to_owned())]);

    // 视觉手柄与机械键盘视图交互渲染与直接点击自定义键位
    let bindings_rows: Vec<KeyBindingItem> = retrobox_emulator::keymap::ACTION_DEFAULTS
        .iter()
        .map(|(act, _, def)| KeyBindingItem {
            action: (*act).into(),
            label: (*act).into(),
            key_name: def.to_ascii_uppercase().into(),
            hint: "".into(),
        })
        .collect();
    ui.set_key_bindings(ModelRc::new(VecModel::from(bindings_rows)));
    ui.set_gamepad_connected(true);
    ui.set_gamepad_name("DualSense Wireless Controller".into());
    settle();
    snapshot(&ui, "settings-controller-gamepad");

    // 点击模式胶囊切换到「键盘视图」(x ~ 1052, y ~ 156) 并点击按键改键
    let click_at = |x: f32, y: f32| {
        let position = slint::LogicalPosition::new(x, y);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position,
            button: slint::platform::PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position,
            button: slint::platform::PointerEventButton::Left,
        });
        settle();
    };
    click_at(1080., 156.);
    snapshot(&ui, "settings-controller-keyboard");
    ui.set_capturing_action("a".into());
    ui.invoke_capture_key("SPACE".into());
    assert_eq!(
        *captured.borrow(),
        vec![("a".to_owned(), "z".to_owned()), ("a".to_owned(), "space".into())]
    );
}

#[test]
fn settings_focus_navigation_covers_updater_webdav_cores_and_mapper() {
    let ui = window();
    ui.set_current_page("settings".into());

    // 1) Category 0: updater auto-check toggle (9), mirror URL save (10), cancel/skip (11)
    ui.set_settings_category(0);
    ui.set_ui_zone(2);
    ui.set_update_auto_check(true);
    let auto_toggles = Rc::new(Cell::new(0));
    let saved_mirrors = Rc::new(RefCell::new(Vec::new()));
    let cancels = Rc::new(Cell::new(0));
    let skips = Rc::new(Cell::new(0));
    ui.on_toggle_auto_check_updates({
        let weak = ui.as_weak();
        let auto_toggles = auto_toggles.clone();
        move || {
            auto_toggles.set(auto_toggles.get() + 1);
            let ui = weak.unwrap();
            ui.set_update_auto_check(!ui.get_update_auto_check());
        }
    });
    ui.on_save_update_mirror({
        let saved_mirrors = saved_mirrors.clone();
        move |u| saved_mirrors.borrow_mut().push(u.to_string())
    });
    ui.on_cancel_update_download({
        let cancels = cancels.clone();
        move || cancels.set(cancels.get() + 1)
    });
    ui.on_skip_update_version({
        let skips = skips.clone();
        move || skips.set(skips.get() + 1)
    });

    ui.set_ui_index(8);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(auto_toggles.get(), 1);
    assert!(!ui.get_update_auto_check());

    ui.set_update_mirror_url("https://mirror.example.com/release-v1.json".into());
    ui.set_ui_index(9);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(
        *saved_mirrors.borrow(),
        vec!["https://mirror.example.com/release-v1.json"]
    );

    ui.set_update_state("downloading".into());
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_ui_index(), 10);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(cancels.get(), 1);

    ui.set_update_state("available".into());
    ui.invoke_ui_action("confirm".into());
    assert_eq!(skips.get(), 1);

    // 2) Category 2: WebDAV mode exposes Test (2) and Save (3) before Sync All (4)
    ui.set_settings_category(2);
    ui.set_sync_mode("webdav".into());
    ui.set_ui_zone(2);
    let tested = Rc::new(Cell::new(0));
    let saved_dav = Rc::new(Cell::new(0));
    let synced_all = Rc::new(Cell::new(0));
    ui.on_test_webdav({
        let tested = tested.clone();
        move || tested.set(tested.get() + 1)
    });
    ui.on_save_webdav_config({
        let saved_dav = saved_dav.clone();
        move |_, _, _, _| saved_dav.set(saved_dav.get() + 1)
    });
    ui.on_sync_all_saves({
        let synced_all = synced_all.clone();
        move || synced_all.set(synced_all.get() + 1)
    });
    ui.set_ui_index(2);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(tested.get(), 1);
    assert_eq!(saved_dav.get(), 0, "test connection must not persist credentials");
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_ui_index(), 3);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(saved_dav.get(), 1);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_ui_index(), 4);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(synced_all.get(), 1);

    // 3) Category 4: switch BIOS -> Cores via X/secondary and navigate full Core list
    let cores: Vec<CoreFileInfo> = (0..10)
        .map(|i| CoreFileInfo {
            platform: "nes".into(),
            display_name: format!("Platform {i}").into(),
            filename: format!("core_{i}.dylib").into(),
            env_var: format!("RETROBOX_CORE_{i}").into(),
            ok: i % 2 == 0,
        })
        .collect();
    ui.set_core_files(ModelRc::new(VecModel::from(cores)));
    ui.set_settings_category(4);
    ui.set_settings_show_cores(false);
    ui.set_ui_zone(2);
    ui.set_ui_index(0);
    ui.invoke_ui_action("secondary".into());
    assert!(ui.get_settings_show_cores());
    assert_eq!(ui.get_ui_index(), 0);
    for _ in 0..16 {
        ui.invoke_ui_action("down".into());
    }
    assert_eq!(ui.get_ui_index(), 12);
    ui.set_ui_index(2);
    ui.invoke_ui_action("confirm".into());
    assert!(!ui.get_settings_show_cores());

    // 4) Category 5 (top-to-bottom): Pad/Keys toggle (0), Reset (1), Scope (2), bindings (3..18), bottom cards (19..23)
    let bindings_rows: Vec<KeyBindingItem> = retrobox_emulator::keymap::ACTION_DEFAULTS
        .iter()
        .map(|(act, _, def)| KeyBindingItem {
            action: (*act).into(),
            label: (*act).into(),
            key_name: def.to_ascii_uppercase().into(),
            hint: "".into(),
        })
        .collect();
    ui.set_key_bindings(ModelRc::new(VecModel::from(bindings_rows.clone())));
    ui.set_pad_bindings(ModelRc::new(VecModel::from(bindings_rows)));
    ui.set_settings_category(5);
    ui.set_controller_mapper_view(0);
    ui.set_ui_zone(2);

    let pad_caps = Rc::new(RefCell::new(Vec::new()));
    let key_caps = Rc::new(RefCell::new(Vec::new()));
    let plat_steps = Rc::new(RefCell::new(Vec::new()));
    ui.on_start_pad_capture({
        let pad_caps = pad_caps.clone();
        move |a| pad_caps.borrow_mut().push(a.to_string())
    });
    ui.on_start_key_capture({
        let key_caps = key_caps.clone();
        move |a| key_caps.borrow_mut().push(a.to_string())
    });
    ui.on_cycle_input_platform({
        let plat_steps = plat_steps.clone();
        move |d| plat_steps.borrow_mut().push(d)
    });

    ui.set_ui_index(3);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(*pad_caps.borrow(), vec!["up"]);

    ui.set_ui_index(0);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_controller_mapper_view(), 1);
    ui.set_ui_index(3);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(*key_caps.borrow(), vec!["up"]);

    ui.set_ui_index(2);
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("left".into());
    assert_eq!(*plat_steps.borrow(), vec![1, -1]);
}

#[test]
fn app_icon_svg_rasterizes_and_exports_png() {
    let img = slint::Image::load_from_svg_data(retrobox_ui::APP_ICON_SVG.as_bytes()).unwrap();
    let buf = img.to_rgba8().unwrap();
    assert_eq!((buf.width(), buf.height()), (1024, 1024));
    // Outer corners stay transparent for macOS squircle padding; center tile is opaque.
    let bytes = buf.as_bytes();
    assert_eq!(bytes[3], 0, "top-left outer corner must stay transparent");
    let center_idx = (512 * 1024 + 512) * 4;
    assert!(bytes[center_idx + 3] > 200, "center icon body must be opaque");

    let out = std::env::temp_dir().join(format!("retrobox-icon-{}.png", std::process::id()));
    macos_shell::export_icon_png(&out).unwrap();
    assert!(std::fs::metadata(&out).unwrap().len() > 10_000);
    let _ = std::fs::remove_file(out);
}

#[test]
fn custom_key_binding_swaps_conflicting_primary_action() {
    use retrobox_emulator::keymap::resolve_bit;
    let mut keys = std::collections::BTreeMap::new();
    // "a" defaults to "j" (bit 8); "b" defaults to "k" (bit 0).
    let swapped = bindings::apply_custom_key_binding(&mut keys, "a", "k");
    assert_eq!(swapped.as_deref(), Some("b"));
    assert_eq!(keys.get("a").map(String::as_str), Some("k"));
    assert_eq!(keys.get("b").map(String::as_str), Some("j"));
    assert_eq!(resolve_bit("nes", "k", &keys), Some(8));
    assert_eq!(resolve_bit("nes", "j", &keys), Some(0));

    // Normalizing Slint special keys (space / tab / arrow / backspace) works consistently.
    assert_eq!(bindings::normalize_slint_key_name("SPACE").as_deref(), Some("space"));
    assert_eq!(bindings::normalize_slint_key_name("\t").as_deref(), Some("tab"));
    assert_eq!(bindings::normalize_slint_key_name("\u{007f}").as_deref(), Some("backspace"));
}

#[test]
fn top_bar_drag_and_playing_save_exit_controls() {
    use slint::LogicalPosition;
    use std::cell::{Cell, RefCell};

    // 1) Pure drag math: OS global cursor (immune to feedback) and synthetic fallback.
    let mut used_os = false;
    let mut last_delta = None;
    assert_eq!(
        bindings::compute_drag_target_logical(
            (100.0, 80.0),
            Some((300.0, 120.0)),
            Some((345.0, 150.0)),
            &mut used_os,
            &mut last_delta,
            (100.0, 80.0),
            0.0,
            0.0,
        ),
        Some((145.0, 110.0))
    );
    assert!(used_os);
    // Returning OS cursor back to start snaps cleanly to original window position.
    assert_eq!(
        bindings::compute_drag_target_logical(
            (100.0, 80.0),
            Some((300.0, 120.0)),
            Some((300.0, 120.0)),
            &mut used_os,
            &mut last_delta,
            (145.0, 110.0),
            0.0,
            0.0,
        ),
        Some((100.0, 80.0))
    );
    // Headless synthetic fallback when OS cursor did not move.
    let mut used_fallback = false;
    let mut fallback_delta = None;
    assert_eq!(
        bindings::compute_drag_target_logical(
            (100.0, 80.0),
            None,
            None,
            &mut used_fallback,
            &mut fallback_delta,
            (100.0, 80.0),
            20.0,
            12.0,
        ),
        Some((120.0, 92.0))
    );

    // 2) Top-bar TouchArea drag callbacks & double-click threshold on Home + PlayingPage.
    let ui = window();
    let begins = Rc::new(Cell::new(0u32));
    let ends = Rc::new(Cell::new(0u32));
    let steps = Rc::new(RefCell::new(Vec::<(f32, f32)>::new()));
    ui.on_begin_window_drag({
        let begins = Rc::clone(&begins);
        move || begins.set(begins.get() + 1)
    });
    ui.on_step_window_drag({
        let steps = Rc::clone(&steps);
        move |dx, dy| steps.borrow_mut().push((dx, dy))
    });
    ui.on_end_window_drag({
        let ends = Rc::clone(&ends);
        move || ends.set(ends.get() + 1)
    });

    let move_drag = |from: (f32, f32), to: (f32, f32)| {
        let p0 = LogicalPosition::new(from.0, from.1);
        let p1 = LogicalPosition::new(to.0, to.1);
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: p0,
            button: slint::platform::PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: p1 });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: p1,
            button: slint::platform::PointerEventButton::Left,
        });
        settle();
    };

    // Movement <= 3px does NOT trigger drag steps, preserving double-click maximize.
    move_drag((340.0, 32.0), (341.5, 33.0));
    assert_eq!(begins.get(), 1);
    assert!(steps.borrow().is_empty());
    assert_eq!(ends.get(), 1);

    // Movement > 3px on Home header drags cleanly.
    move_drag((340.0, 32.0), (370.0, 48.0));
    assert_eq!(begins.get(), 2);
    assert_eq!(*steps.borrow(), vec![(30.0, 16.0)]);
    assert_eq!(ends.get(), 2);

    // Switching to PlayingPage: top 32px strip drags cleanly & Save+Exit button saves when supported.
    ui.set_current_page("playing".into());
    ui.set_current_can_save_state(true);
    settle();
    steps.borrow_mut().clear();
    move_drag((420.0, 16.0), (448.0, 26.0));
    assert_eq!(begins.get(), 3);
    assert_eq!(*steps.borrow(), vec![(28.0, 10.0)]);
    assert_eq!(ends.get(), 3);

    let exits = Rc::new(RefCell::new(Vec::<bool>::new()));
    ui.on_exit_game({
        let exits = Rc::clone(&exits);
        move |skip_save| exits.borrow_mut().push(skip_save)
    });
    // Hover top strip so save-exit button becomes visible, then click Save & Exit icon (x ~ 1249, y ~ 22).
    let strip_hover = LogicalPosition::new(500.0, 16.0);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position: strip_hover });
    settle();
    snapshot(&ui, "playing-top-strip");
    let save_exit_pos = LogicalPosition::new(1249.0, 22.0);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position: save_exit_pos });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: save_exit_pos,
        button: slint::platform::PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: save_exit_pos,
        button: slint::platform::PointerEventButton::Left,
    });
    settle();
    ui.set_current_can_save_state(false);
    settle();
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: save_exit_pos,
        button: slint::platform::PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: save_exit_pos,
        button: slint::platform::PointerEventButton::Left,
    });
    settle();
    assert_eq!(*exits.borrow(), vec![false, true]);
}

#[test]
fn display_skips_duplicate_frame_jobs_and_reuploads_until_frame_or_option_changes() {
    let ui = window();
    let rt_rc = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let io = ui_io::UiIo::new(&ui, rt_rc.clone());
    let path = std::env::temp_dir().join(format!("retrobox-dedup-{}.json", rand::random::<u64>()));
    let display = graphics::bind(&ui, &io, rt_rc.clone(), path.clone());

    let mut rt = rt_rc.borrow_mut();
    rt.platform = "nes".into();
    rt.active_game_id = Some("nes-dedup".into());
    rt.display_aspect = 1.306;
    ui.set_current_page("playing".into());
    settle();

    macro_rules! poll_until {
        ($limit:expr, $cond:expr) => {
            for _ in 0..$limit {
                display.borrow_mut().update(&ui, &mut rt);
                if $cond {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
    }

    let frame_a = std::sync::Arc::new(vec![42u8; 256 * 224 * 4]);
    rt.pending_picture = Some((frame_a.clone(), 256, 224));
    display.borrow_mut().update(&ui, &mut rt);
    let gen_after_first = display.borrow().generation_for_test();
    assert!(gen_after_first >= 1);

    // 首次冷启动可能包含 Windows WARP/DX12 或 Mesa lavapipe 适配与着色器编译，并发测试下放宽上限（就绪即跳出）
    poll_until!(2000, ui.get_game_frame().size().width > 0);
    assert!(ui.get_game_frame().size().width > 0);
    let first_img_w = ui.get_game_frame().size().width;

    // 连续投递完全相同的帧：不应再提升 generation（不重复送 GPU/增强线程）
    for _ in 0..5 {
        rt.pending_picture = Some((frame_a.clone(), 256, 224));
        display.borrow_mut().update(&ui, &mut rt);
    }
    assert_eq!(display.borrow().generation_for_test(), gen_after_first);
    assert_eq!(ui.get_game_frame().size().width, first_img_w);

    // 哪怕只改 1 个像素，也必须立即重新提交渲染任务
    let mut frame_b = (*frame_a).clone();
    frame_b[128 * 4] = 250;
    let frame_b = std::sync::Arc::new(frame_b);
    rt.pending_picture = Some((frame_b.clone(), 256, 224));
    poll_until!(1000, display.borrow().generation_for_test() > gen_after_first);
    assert_eq!(display.borrow().generation_for_test(), gen_after_first + 1);

    // 切开原图对比后再切回（无新帧到达时直接复用已缓存的增强帧，不重跑任务）
    ui.set_gfx_original(true);
    display.borrow_mut().update(&ui, &mut rt);
    assert_eq!(ui.get_game_frame().size().width, 256);
    ui.set_gfx_original(false);
    poll_until!(1000, ui.get_game_frame().size().width == first_img_w);
    assert_eq!(ui.get_game_frame().size().width, first_img_w);

    // 若在原图对比开启期间收到新帧（bypass_enhance=true），切回时必须立即重新提交增强任务
    ui.set_gfx_original(true);
    let mut frame_c = (*frame_b).clone();
    frame_c[200 * 4] = 99;
    rt.pending_picture = Some((std::sync::Arc::new(frame_c), 256, 224));
    poll_until!(1000, display.borrow().generation_for_test() > gen_after_first + 1);
    let gen_while_original = display.borrow().generation_for_test();
    assert_eq!(gen_while_original, gen_after_first + 2);
    ui.set_gfx_original(false);
    poll_until!(1000, display.borrow().generation_for_test() > gen_while_original);
    assert_eq!(display.borrow().generation_for_test(), gen_while_original + 1);
    std::fs::remove_file(path).ok();
}

#[test]
fn playing_and_settings_top_left_traffic_lights_do_not_fight_controls() {
    use slint::platform::PointerEventButton;
    use std::cell::Cell;

    let pixel_at = |ui: &AppWindow, x: u32, y: u32| -> [u8; 4] {
        settle();
        let snap = ui.window().take_snapshot().unwrap();
        let w = snap.width();
        let idx = ((y * w + x) * 4) as usize;
        let bytes = snap.as_bytes();
        [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
    };

    let ui = window();
    let pauses = Rc::new(Cell::new(0u32));
    let mutes = Rc::new(Cell::new(0u32));
    ui.on_toggle_pause({
        let pauses = Rc::clone(&pauses);
        move || pauses.set(pauses.get() + 1)
    });
    ui.on_toggle_mute({
        let mutes = Rc::clone(&mutes);
        move || mutes.set(mutes.get() + 1)
    });

    let hover = |x: f32, y: f32| {
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(x, y),
        });
        settle();
    };
    let click = |x: f32, y: f32| {
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
    };

    for reduce_motion in [false, true] {
        hover(640., 360.);
        ui.window().set_fullscreen(false);
        pauses.set(0);
        mutes.set(0);
        ui.set_reduce_motion(reduce_motion);
        ui.set_current_page("playing".into());
        ui.set_current_can_save_state(true);
        settle();

        // 1) Strip hidden initially: pressing while unhovered (or before 120ms fade-in) does nothing.
        if !reduce_motion {
            click(71., 22.);
            assert!(!ui.window().is_fullscreen());
            assert_eq!(pauses.get(), 0);
        } else {
            let pos = slint::LogicalPosition::new(71., 22.);
            ui.window().dispatch_event(WindowEvent::PointerPressed {
                position: pos,
                button: PointerEventButton::Left,
            });
            ui.window().dispatch_event(WindowEvent::PointerReleased {
                position: pos,
                button: PointerEventButton::Left,
            });
            settle();
            assert!(!ui.window().is_fullscreen());
            assert_eq!(pauses.get(), 0);
        }

        // 2) Hover top strip anywhere reveals BOTH MacTrafficLights (14..88px) and || 菜单 (98px+)
        // with clean 10px gutter at x=92px and zero oscillation across the 98..104px boundary.
        hover(500., 16.);
        for x in [12., 31., 51., 71., 88., 92., 98., 102., 115., 130.] {
            hover(x, 22.);
            let green = pixel_at(&ui, 71, 22);
            assert!(
                green[1] > green[0].saturating_add(40) && green[1] > 120,
                "reduce_motion={reduce_motion} at x={x}: green traffic light disappeared: {green:?}"
            );
            let gap = pixel_at(&ui, 92, 22);
            assert!(
                gap[0] < 30 && gap[1] < 40 && gap[2] < 55,
                "reduce_motion={reduce_motion} at x={x}: || 菜单 collided into gap x=92: {gap:?}"
            );
        }
        assert_eq!(pauses.get(), 0);
        assert_eq!(mutes.get(), 0);

        // 3) Clicking || 菜单 left edge (102, 22) and interior (130, 22) directly triggers pause
        // without stealing/sliding leftward into Mute.
        click(102., 22.);
        click(130., 22.);
        assert_eq!(pauses.get(), 2);
        assert_eq!(mutes.get(), 0);

        // 4) Moving from || 菜单 directly onto green traffic light toggles fullscreen cleanly.
        hover(71., 22.);
        click(71., 22.);
        assert!(ui.window().is_fullscreen());
        hover(71., 22.);
        click(71., 22.);
        assert!(!ui.window().is_fullscreen());
        assert_eq!(pauses.get(), 2);
    }

    // 5) Settings page: hovering top-left reveals MacTrafficLights and shifts "< 设置 [RETROBOX]"
    // to 104px; moving onto "< 设置" holds position instead of fleeing back to gutter (53px).
    hover(640., 360.);
    ui.set_reduce_motion(false);
    ui.set_current_page("home".into());
    ui.invoke_navigate("settings".into());
    settle();

    hover(28., 32.);
    for x in [95., 104., 106., 120., 270.] {
        hover(x, 32.);
        let green = pixel_at(&ui, 71, 32);
        assert!(
            green[1] > green[0].saturating_add(40) && green[1] > 120,
            "Settings at x={x}: traffic lights collapsed prematurely: {green:?}"
        );
    }
    // x=270px only remains inside the back button when it holds at 104px instead of snapping to 53px.
    click(270., 32.);
    assert_eq!(ui.get_current_page(), "home");
}

#[test]
fn perf_hud_incremental_set_row_data_updates_bars_visibly() {
    use retrobox_ui::PerfSample;
    let ui = window();
    let samples = Rc::new(VecModel::from(vec![
        PerfSample {
            ratio: 0.0,
            interp_ratio: 0.0,
            tone: 0,
        };
        32
    ]));
    ui.set_perf_history(ModelRc::from(samples.clone()));
    ui.set_current_page("playing".into());
    ui.set_perf_enabled(true);
    ui.set_perf_position("top-right".into());
    ui.set_perf_fps_value("59.9".into());
    ui.set_perf_render_res("256×240".into());
    ui.set_perf_upscale_res("1280×720".into());
    settle();

    for idx in 0..32usize {
        samples.set_row_data(
            idx,
            PerfSample {
                ratio: 0.80,
                interp_ratio: 0.0,
                tone: if idx % 3 == 0 { 2 } else { 1 },
            },
        );
    }
    settle();

    let buf = ui.window().take_snapshot().unwrap();
    let (w, h) = (buf.width(), buf.height());
    let slice = buf.as_slice();
    // top-right PerfHud 位于 x ∈ [958, 1264], y ∈ [14, 232]；
    // 趋势图柱区位于内部 x ∈ [976, 1246], y ∈ [134, 166]。
    let mut green_bars = 0usize;
    let mut amber_bars = 0usize;
    for py in 134..166.min(h) {
        for px in 976..1246.min(w) {
            let p = slice[(py * w + px) as usize];
            if p.g > 170 && p.r < 90 && p.b > 110 && p.b < 180 {
                green_bars += 1;
            }
            if p.r > 210 && p.g > 155 && p.b < 90 {
                amber_bars += 1;
            }
        }
    }
    assert!(
        green_bars > 80 && amber_bars > 40,
        "PerfHud bars stayed unrendered after VecModel::set_row_data (green={green_bars}, amber={amber_bars})"
    );
}

#[test]
fn ui_io_core_lane_does_not_block_local_lane() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::Instant;
    i_slint_backend_testing::init_integration_test_with_system_time();
    let ui = AppWindow::new().unwrap();
    let rt = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let io = ui_io::UiIo::new(&ui, rt);
    let release_core = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&release_core);
    let core_done = Arc::new(AtomicBool::new(false));
    let core_done_w = Arc::clone(&core_done);
    io.run_core(
        move || {
            while !gate.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
        },
        move |_, _, ()| core_done_w.store(true, Ordering::Release),
    );
    let local_started = Instant::now();
    let local_done = Arc::new(AtomicBool::new(false));
    let local_done_w = Arc::clone(&local_done);
    io.run(
        || 42u32,
        move |_, _, val| {
            assert_eq!(val, 42);
            local_done_w.store(true, Ordering::Release);
            let _ = slint::quit_event_loop();
        },
    );
    let timer = slint::Timer::default();
    let fail_guard = Instant::now();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(10), move || {
        assert!(
            fail_guard.elapsed() < Duration::from_secs(2),
            "UiIo local lane starved while core lane was busy"
        );
    });
    slint::run_event_loop().unwrap();
    assert!(local_done.load(Ordering::Acquire));
    assert!(!core_done.load(Ordering::Acquire));
    assert!(local_started.elapsed() < Duration::from_secs(1));
    release_core.store(true, Ordering::Release);
}

#[test]
fn non_macos_frameless_caption_controls_and_playing_strip_work() {
    use slint::platform::PointerEventButton;
    let ui = window();
    ui.set_use_mac_traffic_lights(false);
    ui.set_current_page("home".into());
    settle();

    let hover = |x: f32, y: f32| {
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(x, y),
        });
        settle();
    };
    let click = |x: f32, y: f32| {
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
    };

    let min_clicks = Rc::new(std::cell::Cell::new(0));
    let exit_clicks = Rc::new(std::cell::Cell::new(0));
    ui.on_minimize_window({
        let c = min_clicks.clone();
        move || c.set(c.get() + 1)
    });
    ui.on_request_app_exit({
        let weak = ui.as_weak();
        let c = exit_clicks.clone();
        move || {
            c.set(c.get() + 1);
            weak.unwrap().set_app_exit_confirm_open(true);
        }
    });

    // 非 macOS 右上角紧凑三键（顶栏右侧 x 1162..1262）：[最小化 @1177] [最大化 @1211] [关闭 @1246]
    click(1177.0, 32.0);
    assert_eq!(min_clicks.get(), 1);

    let was_max = ui.window().is_maximized();
    click(1211.0, 32.0);
    assert_ne!(ui.window().is_maximized(), was_max);

    click(1246.0, 32.0);
    assert_eq!(exit_clicks.get(), 1);
    assert!(ui.get_app_exit_confirm_open());

    ui.set_app_exit_confirm_open(false);
    ui.set_current_page("playing".into());
    hover(400.0, 10.0);
    click(1180.0, 22.0);
    assert_eq!(min_clicks.get(), 2);

    // 最大化后移出顶栏，caption-hovered 必须清零且顶部播放条收起，不再遮挡画面
    ui.window().set_maximized(false);
    settle();
    hover(1211.0, 22.0);
    settle();
    click(1211.0, 22.0);
    assert!(ui.window().is_maximized());
    hover(640.0, 360.0);
    settle();
    let buf = ui.window().take_snapshot().unwrap();
    let top_center = buf.as_slice()[(22 * buf.width() + 640) as usize];
    assert!(
        top_center.r == 0 && top_center.g == 0 && top_center.b == 0,
        "playing top strip remained visible after maximize + pointer leave: {top_center:?}"
    );
}

#[test]
fn pause_overlay_set_cover_button_works() {
    use slint::platform::PointerEventButton;
    let ui = window();
    ui.set_current_page("playing".into());
    ui.set_current_game_title("Chrono Trigger".into());
    ui.set_current_game_platform("SNES".into());
    ui.set_pause_open(true);
    settle();

    let cover_clicks = Rc::new(std::cell::Cell::new(0));
    ui.on_capture_frame_as_cover({
        let weak = ui.as_weak();
        let c = cover_clicks.clone();
        move || {
            c.set(c.get() + 1);
            weak.unwrap().set_state_message("cover-updated".into());
        }
    });

    let position = slint::LogicalPosition::new(1214.0, 604.0);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
    settle();
    assert_eq!(cover_clicks.get(), 1);
    assert_eq!(ui.get_state_message(), "cover-updated");
}

#[test]
fn capture_frame_as_cover_updates_catalog_and_models() {
    let root = env::temp_dir().join(format!(
        "retrobox-pause-cover-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let rom_path = root.join("demo.nes");
    let mut rom = b"NES\x1a".to_vec();
    rom.resize(16 + 16 * 1024, 9);
    std::fs::write(&rom_path, &rom).unwrap();
    let entry = GameLibrary::entry_from_bytes(&rom_path, &rom).unwrap();
    let gid = entry.id.clone();
    let mut catalog = GameLibrary::open(root.join("index.tsv")).unwrap();
    catalog.upsert_entry(entry);
    let library = Arc::new(Mutex::new(catalog));

    let ui = window();
    let rt = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let io = ui_io::UiIo::new(&ui, Rc::clone(&rt));

    let item = retrobox_ui::LibraryGame {
        game_id: gid.clone().into(),
        title: "Demo".into(),
        platform: "NES".into(),
        ..Default::default()
    };
    let recent_model = Rc::new(VecModel::from(vec![item.clone()]));
    let lib_model = Rc::new(VecModel::from(vec![item]));
    ui.set_recent_games(ModelRc::from(recent_model.clone()));
    ui.set_library_games(ModelRc::from(lib_model.clone()));
    GRID_INDEX.replace(std::iter::once((gid.clone(), 0)).collect());

    // 1) 无帧 / 无游戏 ID 时提前返回对应状态码，不触发后台 IO
    let mut display = graphics::Display::new();
    display.capture_frame_as_cover(Some(&gid), &io, &library, &ui);
    assert_eq!(ui.get_state_message(), "no-frame");

    let mut rgba = vec![0u8; 4 * 4 * 4];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[24, 180, 96, 255]);
    }
    display.set_test_frame(rgba.clone(), 4, 4);
    display.capture_frame_as_cover(None, &io, &library, &ui);
    assert_eq!(ui.get_state_message(), "no-game");

    // 2) 有帧时编码 PNG 写入封面缓存并更新 library_games / recent_games / state-message
    let res = graphics::Display::encode_and_store_cover(&gid, &rgba, 4, 4, &library);
    graphics::Display::apply_capture_cover_result(&ui, res);

    assert_eq!(ui.get_state_message(), "cover-updated");
    assert!(ui.get_fallback_background().size().width > 0);
    assert!(lib_model.row_data(0).unwrap().cover.size().width > 0);
    assert!(recent_model.row_data(0).unwrap().cover.size().width > 0);
    let saved_path = library.lock().unwrap().entries()[0]
        .cover_path
        .clone()
        .expect("saved custom cover path");
    assert!(saved_path.exists());
    let decoded = image::open(&saved_path).unwrap().to_rgba8();
    assert_eq!(decoded.dimensions(), (4, 4));
    assert_eq!(decoded.get_pixel(0, 0).0, [24, 180, 96, 255]);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn window_shell_helpers_clamp_work_area_and_strip_caption_bits() {
    let ((px, py), (sw, sh)) =
        window_shell::compute_work_area_minmax((0, 0, 1920, 1032), (0, 0, 1920, 1080));
    assert_eq!((px, py), (0, 0));
    assert_eq!((sw, sh), (1920, 1032));

    let ((px2, py2), (sw2, sh2)) = window_shell::compute_work_area_minmax(
        (1980, 0, 3840, 1080),
        (1920, 0, 3840, 1080),
    );
    assert_eq!((px2, py2), (60, 0));
    assert_eq!((sw2, sh2), (1860, 1080));

    let style_with_caption = 0x16CF_0000usize;
    let stripped = window_shell::strip_caption_style_bits(style_with_caption, 0x00C0_0000);
    assert_eq!(stripped & 0x00C0_0000, 0);
    assert_ne!(stripped & 0x0004_0000, 0); // WS_THICKFRAME preserved

    assert_eq!(window_shell::motif_frameless_hints_payload(), [2, 0, 0, 0, 0]);
}

#[test]
fn settings_bulk_removal_requires_explicit_confirmation() {
    let ui = window();
    ui.set_current_page("settings".into());
    ui.set_settings_category(1);
    settle();
    ui.set_ui_zone(2);
    ui.set_rom_folders(ModelRc::new(VecModel::from(vec![RomFolderItem {
        name: "Test".into(),
        path: "/test".into(),
    }])));
    ui.set_ui_index(5);
    settle();
    let calls = Rc::new(Cell::new(0));
    let games = calls.clone();
    ui.on_remove_all_games(move || games.set(games.get() + 1));
    let covers = calls.clone();
    ui.on_remove_all_covers(move || covers.set(covers.get() + 10));
    let scan = calls.clone();
    ui.on_rescan_rom_folder(move |path| {
        assert_eq!(path, "/test");
        scan.set(scan.get() + 100);
    });
    for (kind, before, after) in [("remove-all-games", 0, 1), ("remove-all-covers", 1, 11)] {
        ui.invoke_ui_action("confirm".into());
        assert_eq!(ui.get_confirm_dialog_kind(), kind);
        ui.invoke_ui_action("confirm".into());
        assert!(!ui.get_confirm_dialog_open());
        assert_eq!(calls.get(), before);
        ui.invoke_ui_action("confirm".into());
        ui.invoke_ui_action("right".into());
        ui.invoke_ui_action("confirm".into());
        assert_eq!(calls.get(), after);
        ui.invoke_ui_action("down".into());
    }
    assert_eq!(ui.get_ui_index(), 7);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(calls.get(), 111);
    snapshot(&ui, "library-bulk");
}

#[test]
fn settings_esc_and_gamepad_b_return_to_main_page() {
    let ui = window();
    ui.set_before_settings("home".into());
    ui.set_current_page("settings".into());
    ui.set_settings_category(1);
    ui.set_ui_zone(2);
    ui.set_ui_index(0);
    settle();

    // 1) 在右侧面板捕获键位时，先取消捕获而不退出设置页
    ui.set_capturing_action("a".into());
    ui.invoke_ui_action("back".into());
    assert_eq!(ui.get_capturing_action(), "");
    assert_eq!(ui.get_current_page(), "settings");

    // 2) 手柄 B (back) 在设置页内直接返回主页面
    ui.invoke_ui_action("back".into());
    assert_eq!(ui.get_current_page(), "home");

    // 3) 键盘 Esc 返回主页面（不论焦点在侧边栏还是详情栏）
    ui.set_before_settings("library".into());
    ui.set_current_page("settings".into());
    ui.set_settings_category(5);
    ui.set_ui_zone(1);
    ui.set_ui_index(5);
    settle();
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Escape.into(),
    });
    settle();
    assert_eq!(ui.get_current_page(), "library");
}

#[test]
fn settings_about_tab_and_start_shortcut_jump_work() {
    let ui = window();
    ui.set_current_page("settings".into());
    ui.set_settings_category(0);
    ui.set_ui_zone(2);
    ui.set_ui_index(1);
    settle();

    // 1) 设置页按手柄 Start ("menu") 直接跳转到「关于与说明」分类 (7)，不弹出全局抽屉
    ui.invoke_ui_action("menu".into());
    settle();
    assert!(!ui.get_drawer_open());
    assert_eq!(ui.get_settings_category(), 7);
    assert_eq!((ui.get_ui_zone(), ui.get_ui_index()), (1, 7));

    // 2) 进入关于内容按确认可打开完整第三方许可弹窗，再按 back 关闭弹窗
    ui.invoke_ui_action("confirm".into());
    assert_eq!((ui.get_ui_zone(), ui.get_ui_index()), (2, 0));
    ui.invoke_ui_action("confirm".into());
    assert!(ui.get_about_open());
    ui.invoke_ui_action("back".into());
    assert!(!ui.get_about_open());

    // 3) 切换到其他分类后按键盘 M ("menu") 同样快捷跳转到分类 7
    ui.set_settings_category(2);
    ui.set_ui_zone(1);
    ui.set_ui_index(2);
    settle();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "m".into() });
    settle();
    assert_eq!(ui.get_settings_category(), 7);
    assert_eq!((ui.get_ui_zone(), ui.get_ui_index()), (1, 7));
}

#[test]
fn controller_mapper_supports_per_platform_gamepad_and_key_callbacks() {
    let ui = window();
    ui.set_current_page("settings".into());
    ui.set_settings_category(5);
    ui.set_input_platform("all".into());
    ui.set_input_platform_label("全局".into());
    settle();

    let cycled = Rc::new(RefCell::new(Vec::new()));
    let selected = Rc::new(RefCell::new(Vec::new()));
    let pad_started = Rc::new(RefCell::new(Vec::new()));
    let pad_captured = Rc::new(RefCell::new(Vec::new()));
    ui.on_cycle_input_platform({
        let weak = ui.as_weak();
        let cycled = cycled.clone();
        move |d| {
            cycled.borrow_mut().push(d);
            let ui = weak.unwrap();
            ui.set_input_platform("nes".into());
            ui.set_input_platform_label("NES".into());
            ui.set_input_platform_customized(true);
        }
    });
    ui.on_select_input_platform({
        let weak = ui.as_weak();
        let selected = selected.clone();
        move |id| {
            selected.borrow_mut().push(id.to_string());
            let ui = weak.unwrap();
            ui.set_input_platform(id);
            ui.set_input_platform_customized(false);
        }
    });
    ui.on_start_pad_capture({
        let weak = ui.as_weak();
        let pad_started = pad_started.clone();
        move |act| {
            pad_started.borrow_mut().push(act.to_string());
            let ui = weak.unwrap();
            ui.set_capturing_target("pad".into());
            ui.set_capturing_action(act);
        }
    });
    ui.on_capture_pad_button({
        let weak = ui.as_weak();
        let pad_captured = pad_captured.clone();
        move |btn| {
            let ui = weak.unwrap();
            let act = ui.get_capturing_action().to_string();
            pad_captured.borrow_mut().push((act, btn.to_string()));
            ui.set_capturing_action("".into());
        }
    });

    ui.invoke_cycle_input_platform(1);
    assert_eq!(*cycled.borrow(), vec![1]);
    assert_eq!(ui.get_input_platform(), "nes");
    assert!(ui.get_input_platform_customized());

    ui.invoke_start_pad_capture("a".into());
    assert_eq!(ui.get_capturing_target(), "pad");
    assert_eq!(ui.get_capturing_action(), "a");
    // 在手柄捕获期间按普通键盘字符键不应误触发键盘改键
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "z".into() });
    assert_eq!(ui.get_capturing_action(), "a");

    ui.invoke_capture_pad_button("east".into());
    settle();
    assert_eq!(*pad_started.borrow(), vec!["a"]);
    assert_eq!(*pad_captured.borrow(), vec![("a".to_owned(), "east".to_owned())]);
    assert_eq!(ui.get_capturing_action(), "");
    assert_eq!(ui.get_capturing_target(), "");

    ui.invoke_select_input_platform("all".into());
    assert_eq!(*selected.borrow(), vec!["all"]);
    assert_eq!(ui.get_input_platform(), "all");

    // 手柄键位冲突自动互换逻辑测试
    let mut pad_map = std::collections::BTreeMap::new();
    let swapped = bindings::apply_custom_gamepad_binding(&mut pad_map, "a", "east");
    assert_eq!(swapped.as_deref(), Some("b"));
    assert_eq!(pad_map.get("a").map(String::as_str), Some("east"));
    assert_eq!(pad_map.get("b").map(String::as_str), Some("south"));
}

#[test]
fn playing_touch_platforms_route_mouse_and_touch_clicks_to_stylus() {
    use slint::platform::PointerEventButton;
    let ui = window();
    ui.set_current_page("playing".into());
    ui.set_current_game_title("Touch Demo".into());
    ui.set_display_w(640.0);
    ui.set_display_h(480.0);
    settle();

    let events = Rc::new(RefCell::new(Vec::<(f32, f32, bool)>::new()));
    ui.on_stylus({
        let events = events.clone();
        move |x, y, down| {
            events.borrow_mut().push((x, y, down));
        }
    });

    let click_at = |x: f32, y: f32| {
        let position = slint::LogicalPosition::new(x, y);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        });
        settle();
    };

    // 1) NDS/3DS/Flash/Java 全部支持在全画面范围点击与触控（不限于 NDS 下半屏）
    for platform in ["NDS", "3DS", "FLASH", "JAVA"] {
        ui.set_current_game_platform(platform.into());
        ui.set_current_game_touch(false);
        settle();
        events.borrow_mut().clear();

        // 画面上半区域 (480, 240) 与中心 (640, 360) 均可响应点击和抬起
        click_at(480.0, 240.0);
        assert!(
            events.borrow().iter().any(|&(nx, ny, down)| {
                down && (nx - 0.25).abs() < 0.02 && (ny - 0.25).abs() < 0.02
            }),
            "{platform} upper screen click not routed: {:?}",
            events.borrow()
        );
        assert!(
            events.borrow().iter().any(|&(nx, ny, down)| {
                !down && (nx - 0.25).abs() < 0.02 && (ny - 0.25).abs() < 0.02
            }),
            "{platform} release position missing: {:?}",
            events.borrow()
        );

        click_at(800.0, 480.0);
        assert!(
            events.borrow().iter().any(|&(nx, ny, down)| {
                down && (nx - 0.75).abs() < 0.02 && (ny - 0.75).abs() < 0.02
            }),
            "{platform} lower screen click not routed: {:?}",
            events.borrow()
        );
    }

    // 2) 移出画面区域自动发送越界坐标 (-1, -1, false) 释放悬停指针
    events.borrow_mut().clear();
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(50.0, 360.0),
    });
    settle();
    assert!(
        events
            .borrow()
            .iter()
            .any(|&(nx, ny, down)| !down && nx < 0.0 && ny < 0.0),
        "leaving picture should emit out-of-bounds release: {:?}",
        events.borrow()
    );

    // 3) 开启虚拟手柄时，顶层按钮不应透传触控点击；非触屏平台不应触发 stylus
    let vpad_clicks = Rc::new(std::cell::Cell::new(0));
    ui.on_virtual_input({
        let c = vpad_clicks.clone();
        move |_, down| {
            if down {
                c.set(c.get() + 1);
            }
        }
    });
    ui.set_touch_controls(true);
    settle();
    events.borrow_mut().clear();
    click_at(582.0, 680.0); // SELECT 虚拟按钮位于底部中央 (x≈582, y≈680)，位于 640x480 画面以外/边界上
    click_at(78.0, 578.0); // 方向键左/上位于左下角
    assert!(vpad_clicks.get() >= 1);

    ui.set_touch_controls(false);
    ui.set_pause_open(true);
    settle();
    events.borrow_mut().clear();
    click_at(640.0, 360.0);
    assert!(events.borrow().is_empty(), "pause overlay should block stylus");

    ui.set_pause_open(false);
    ui.set_current_game_platform("SNES".into());
    ui.set_current_game_touch(false);
    settle();
    events.borrow_mut().clear();
    click_at(640.0, 360.0);
    assert!(
        events.borrow().is_empty(),
        "non-touch platform SNES should not emit stylus: {:?}",
        events.borrow()
    );
}

#[test]
fn missing_core_and_bios_prompts_and_non_overlapping_error_banner() {
    use slint::platform::{PointerEventButton, WindowEvent};

    // 1) 空 BIOS 目录应标记所有含 required BIOS 的平台（如 NDS/PS2），但不误报仅有可选 BIOS 的 NES
    let empty_bios = env::temp_dir().join(format!(
        "retrobox-empty-bios-{}",
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&empty_bios).unwrap();
    let report = retrobox_platform::bios::BiosReport::inspect(&empty_bios);
    crate::library_presenter::update_bios_missing(&report);
    assert!(crate::library_presenter::is_platform_bios_missing("nds"));
    assert!(crate::library_presenter::is_platform_bios_missing("ps2"));
    assert!(!crate::library_presenter::is_platform_bios_missing("nes"));
    let _ = std::fs::remove_dir_all(&empty_bios);

    // 2) CoreFileReport -> update_core_missing 同步更新缺失核心集合
    let fake_cores = vec![retrobox_platform::cores::CoreFileReport {
        platform: "nes",
        display_name: "NES",
        filename: "fceumm_libretro.dll".into(),
        env_var: "RETROBOX_NES_CORE",
        path: None,
        available: false,
    }];
    crate::library_presenter::update_core_missing(&fake_cores);
    assert!(crate::library_presenter::is_platform_core_missing("nes"));
    assert!(!crate::library_presenter::is_platform_core_missing("snes"));

    // 3) Library 页显示 load-error 横幅时，不得遮挡顶部平台筛选条（点击筛选芯片须仍可命中）
    let ui = window();
    let nes_msg = retrobox_platform::cores::missing_core_message(
        retrobox_domain::platform::profile_for("nes").unwrap(),
        "windows",
    );
    ui.set_platform_chips(ModelRc::new(VecModel::from(vec![
        PlatformChip {
            id: "nes".into(),
            label: "NES".into(),
            core_missing: true,
            bios_missing: false,
        },
        PlatformChip {
            id: "nds".into(),
            label: "NDS".into(),
            core_missing: false,
            bios_missing: true,
        },
    ])));
    ui.set_platform_cards(ModelRc::new(VecModel::from(vec![
        PlatformCard {
            id: "nes".into(),
            label: "NES".into(),
            count: 5,
            core_missing: true,
            bios_missing: false,
        },
        PlatformCard {
            id: "nds".into(),
            label: "NDS".into(),
            count: 3,
            core_missing: false,
            bios_missing: true,
        },
    ])));
    ui.set_library_games(ModelRc::new(VecModel::from(vec![LibraryGame {
        game_id: "g-nes".into(),
        title: "Contra".into(),
        platform: "NES".into(),
        core_missing: true,
        ..Default::default()
    }])));
    ui.set_recent_games(ui.get_library_games());
    ui.set_cores_complete(false);
    ui.set_core_ok_count(25);
    ui.set_core_total(PROFILES.len() as i32);
    ui.set_core_dir_hint(r"cores\".into());
    ui.set_core_files(ModelRc::new(VecModel::from(vec![
        CoreFileInfo {
            platform: "nes".into(),
            display_name: "NES".into(),
            filename: "fceumm_libretro.dll".into(),
            env_var: "RETROBOX_NES_CORE".into(),
            ok: false,
        },
        CoreFileInfo {
            platform: "snes".into(),
            display_name: "SNES".into(),
            filename: "snes9x_libretro.dll".into(),
            env_var: "RETROBOX_SNES_CORE".into(),
            ok: true,
        },
    ])));
    ui.set_current_page("library".into());
    ui.set_library_platform("nes".into());
    rebuild_grid(&ui);

    show_load_error(&ui, "Missing ROM");
    assert!(!ui.get_load_error_needs_setup());
    show_load_error(&ui, &nes_msg);
    assert!(ui.get_load_error_needs_setup());
    settle();
    snapshot(&ui, "library-missing-core-banner");

    let selected_plat = Rc::new(RefCell::new(Vec::new()));
    ui.on_set_library_platform({
        let s = selected_plat.clone();
        move |p| s.borrow_mut().push(p.to_string())
    });

    // 顶部筛选条 y 位于 header(64) + 8..50 -> 中心 y ≈ 93px（必须不被错误横幅拦截）
    let click = |x: f32, y: f32| {
        let pos = slint::LogicalPosition::new(x, y);
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position: pos });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: pos,
            button: PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: pos,
            button: PointerEventButton::Left,
        });
        settle();
    };
    click(140.0, 93.0);
    assert!(
        !selected_plat.borrow().is_empty(),
        "top platform filter strip should stay clickable when load-error banner is visible"
    );

    // 点击底部错误横幅的「配置核心/BIOS」快捷按钮 -> 清空错误并直达设置核心页签
    click(1135.0, 631.0);
    assert_eq!(ui.get_load_error(), "");
    assert!(!ui.get_load_error_needs_setup());
    assert_eq!(ui.get_current_page(), "settings");
    assert_eq!(ui.get_settings_category(), 4);
    assert!(ui.get_settings_show_cores());
    snapshot(&ui, "settings-cores-checklist");
}

#[test]
fn batch1_pairing_button_and_detail_rename_guards_work() {
    use slint::platform::PointerEventButton;
    let ui = window();
    let paired_calls = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
    ui.on_accept_pairing({
        let paired_calls = Rc::clone(&paired_calls);
        move |host, pin| paired_calls.borrow_mut().push((host.to_string(), pin.to_string()))
    });

    // 1) Cat 3 manual pairing: clicking Pair invokes accept_pairing and preserves manual_open
    ui.set_current_page("settings".into());
    ui.set_settings_category(3);
    settle();
    ui.set_manual_open(true);
    ui.set_pairing_host("192.168.1.42".into());
    ui.set_pairing_pin("123456".into());
    settle();
    let snap = ui.window().take_snapshot().unwrap();
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for y in 0..snap.height() {
        for x in 0..snap.width() {
            let p = snap.as_slice()[(y * snap.width() + x) as usize];
            if p.r > 220 && p.g < 105 && p.b > 65 && p.b < 130 {
                xs.push(x);
                ys.push(y);
            }
        }
    }
    assert!(
        !xs.is_empty(),
        "Pair accent button must render when manual_open is true (size={}x{})",
        snap.width(),
        snap.height()
    );
    let px = (xs.iter().sum::<u32>() / xs.len() as u32) as f32;
    let py = (ys.iter().sum::<u32>() / ys.len() as u32) as f32;
    let pair_pos = slint::LogicalPosition::new(px, py);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: pair_pos });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: pair_pos,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: pair_pos,
        button: PointerEventButton::Left,
    });
    settle();
    assert_eq!(
        *paired_calls.borrow(),
        vec![("192.168.1.42".to_string(), "123456".to_string())],
        "clicking Pair must call accept_pairing instead of collapsing drawer"
    );
    assert!(ui.get_manual_open());

    // 2) Detail on WIIU disables savestate hint and rename sets text_edit_active + Esc exits edit cleanly
    let wiiu_item = LibraryGame {
        game_id: "wiiu-test".into(),
        title: "Breath of the Wild".into(),
        platform: "WIIU".into(),
        art_color: slint::Color::from_rgb_u8(40, 80, 120),
        cover: slint::Image::default(),
        backdrop: slint::Image::default(),
        favorite: false,
        last_played_at: 0,
        save_count: 0,
        has_auto: false,
        bios_missing: false,
        lan_supported: false,
        core_missing: false,
    };
    ui.set_library_games(ModelRc::new(VecModel::from(vec![wiiu_item])));
    ui.set_current_page("library".into());
    ui.set_ui_zone(2);
    ui.set_ui_index(0);
    settle();
    ui.invoke_ui_action("secondary".into());
    settle();
    let _ = ui.window().take_snapshot();
    assert!(ui.get_detail_open());
    assert!(!ui.get_current_can_save_state());

    // Click Rename -> enters text edit mode; Esc restores keyboard focus without closing Detail
    let rename_pos = slint::LogicalPosition::new(1180.0, 604.0);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: rename_pos });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: rename_pos,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: rename_pos,
        button: PointerEventButton::Left,
    });
    settle();
    assert!(ui.get_text_edit_active());
    ui.invoke_ui_action("back".into());
    settle();
    assert!(!ui.get_text_edit_active());
    assert!(ui.get_detail_open());
}

#[test]
#[ignore = "manual README showcase generator; set RETROBOX_SHOWCASE_DIR=docs/screenshots"]
fn generate_readme_showcase_screenshots() {
    use retrobox_ui::{CoreOptionItem, PerfSample};

    let out_dir = match env::var_os("RETROBOX_SHOWCASE_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/screenshots"),
    };
    std::fs::create_dir_all(&out_dir).unwrap();

    let save_showcase = |ui: &AppWindow, name: &str| {
        settle();
        let pixels = ui.window().take_snapshot().unwrap();
        image::save_buffer(
            out_dir.join(format!("{name}.png")),
            pixels.as_bytes(),
            pixels.width(),
            pixels.height(),
            image::ColorType::Rgba8,
        )
        .unwrap();
    };

    fn put_px(grid: &mut [[u8; 3]], gw: usize, gh: usize, x: i32, y: i32, c: [u8; 3]) {
        if x >= 0 && y >= 0 && (x as usize) < gw && (y as usize) < gh {
            grid[y as usize * gw + x as usize] = c;
        }
    }
    fn fill_rect(
        grid: &mut [[u8; 3]],
        gw: usize,
        gh: usize,
        x0: i32,
        y0: i32,
        w: i32,
        h: i32,
        c: [u8; 3],
    ) {
        for yy in y0..y0 + h {
            for xx in x0..x0 + w {
                put_px(grid, gw, gh, xx, yy, c);
            }
        }
    }
    fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
        [
            (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t) as u8,
            (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t) as u8,
            (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t) as u8,
        ]
    }

    // 绘制 240x180 原创复古像素/合成波封面图（零外部版权依赖，60x45 像素网格 4x 最近邻放大）。
    let make_cover = |variant: usize| -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
        const GW: usize = 60;
        const GH: usize = 45;
        const SCALE: usize = 4;
        let mut grid = vec![[16u8, 22u8, 42u8]; GW * GH];

        let palettes: [([u8; 3], [u8; 3], [u8; 3], [u8; 3]); 10] = [
            ([12, 18, 54], [64, 42, 118], [56, 220, 255], [255, 196, 86]),   // Starbound Pulse (GBA)
            ([26, 12, 52], [186, 48, 124], [34, 240, 232], [255, 116, 178]), // Neon Drift DX (PSP)
            ([16, 38, 86], [88, 146, 226], [255, 224, 130], [238, 246, 255]),// Sky Citadel (NDS)
            ([12, 34, 44], [34, 112, 128], [96, 244, 196], [255, 210, 112]), // Chrono Vanguard (PS1)
            ([38, 14, 24], [148, 26, 46], [255, 88, 96], [255, 230, 170]),   // Pixel Ronin (ARCADE)
            ([16, 44, 34], [52, 124, 88], [136, 238, 148], [255, 218, 108]), // Emerald Ruins (SNES)
            ([14, 16, 46], [56, 54, 134], [164, 132, 255], [84, 234, 255]),  // Orbit Striker (N64)
            ([24, 26, 62], [86, 64, 154], [255, 142, 214], [108, 242, 248]), // Prism Tactica (GC)
            ([18, 14, 32], [68, 34, 86], [192, 112, 255], [255, 158, 72]),   // Shadow Labyrinth (MD)
            ([44, 24, 18], [186, 86, 42], [255, 206, 92], [88, 224, 255]),   // Solar Racer 99 (DC)
        ];
        let (top, bot, accent1, accent2) = palettes[variant % palettes.len()];
        for y in 0..GH {
            let t = y as f32 / (GH - 1) as f32;
            let row_c = lerp_rgb(top, bot, t);
            for x in 0..GW {
                grid[y * GW + x] = row_c;
            }
        }
        // 星点缀
        for s in 0..18 {
            let sx = ((s * 37 + variant * 13) % 56) + 2;
            let sy = ((s * 19 + variant * 7) % 20) + 2;
            put_px(&mut grid, GW, GH, sx as i32, sy as i32, [235, 244, 255]);
        }

        match variant % 10 {
            0 => {
                // 星际战机 + 发光星球
                for dy in -7i32..=7 {
                    for dx in -7i32..=7 {
                        if dx * dx + dy * dy <= 49 {
                            let c = if dx + dy < -2 { accent2 } else { [220, 140, 72] };
                            put_px(&mut grid, GW, GH, 45 + dx, 13 + dy, c);
                        }
                    }
                }
                for dx in -11i32..=11 {
                    put_px(&mut grid, GW, GH, 45 + dx, 14 + dx / 4, accent1);
                }
                fill_rect(&mut grid, GW, GH, 10, 26, 18, 4, [224, 236, 252]);
                fill_rect(&mut grid, GW, GH, 28, 27, 6, 2, accent2);
                fill_rect(&mut grid, GW, GH, 14, 22, 6, 4, accent1);
                fill_rect(&mut grid, GW, GH, 14, 30, 8, 3, [146, 178, 214]);
                fill_rect(&mut grid, GW, GH, 4, 27, 6, 2, accent1);
                fill_rect(&mut grid, GW, GH, 1, 27, 3, 2, [255, 255, 255]);
            }
            1 => {
                // 合成波夕阳 + 赛博网格 + 超跑尾灯
                for dy in -9i32..=9 {
                    for dx in -9i32..=9 {
                        if dx * dx + dy * dy <= 81 && dy < 4 {
                            let band = (dy + 9) / 3;
                            let c = if band % 2 == 0 { [255, 198, 92] } else { [255, 84, 144] };
                            put_px(&mut grid, GW, GH, 30 + dx, 18 + dy, c);
                        }
                    }
                }
                fill_rect(&mut grid, GW, GH, 0, 24, 60, 21, [20, 10, 38]);
                for gy in [27, 31, 36, 42] {
                    fill_rect(&mut grid, GW, GH, 0, gy, 60, 1, accent1);
                }
                for gx in (-24..=84).step_by(8) {
                    for row in 24..45 {
                        let px = 30 + (gx - 30) * (row - 21) / 14;
                        put_px(&mut grid, GW, GH, px, row, [160, 62, 196]);
                    }
                }
                fill_rect(&mut grid, GW, GH, 18, 32, 24, 6, [34, 38, 64]);
                fill_rect(&mut grid, GW, GH, 21, 29, 18, 3, [68, 86, 128]);
                fill_rect(&mut grid, GW, GH, 20, 34, 5, 2, [255, 64, 96]);
                fill_rect(&mut grid, GW, GH, 35, 34, 5, 2, [255, 64, 96]);
            }
            2 => {
                // 浮空像素城堡 + 云海
                fill_rect(&mut grid, GW, GH, 10, 31, 40, 5, [224, 236, 252]);
                fill_rect(&mut grid, GW, GH, 14, 36, 32, 4, [176, 198, 228]);
                fill_rect(&mut grid, GW, GH, 18, 20, 24, 11, [48, 58, 92]);
                fill_rect(&mut grid, GW, GH, 16, 14, 6, 17, [62, 74, 112]);
                fill_rect(&mut grid, GW, GH, 38, 14, 6, 17, [62, 74, 112]);
                fill_rect(&mut grid, GW, GH, 26, 10, 8, 21, [74, 88, 132]);
                fill_rect(&mut grid, GW, GH, 17, 11, 4, 3, accent1);
                fill_rect(&mut grid, GW, GH, 39, 11, 4, 3, accent1);
                fill_rect(&mut grid, GW, GH, 27, 6, 6, 4, [255, 96, 112]);
                fill_rect(&mut grid, GW, GH, 29, 23, 3, 8, accent2);
                fill_rect(&mut grid, GW, GH, 18, 22, 2, 3, accent2);
                fill_rect(&mut grid, GW, GH, 40, 22, 2, 3, accent2);
            }
            3 => {
                // 机甲剪影 + 能量弧光
                fill_rect(&mut grid, GW, GH, 18, 10, 24, 22, [24, 42, 62]);
                fill_rect(&mut grid, GW, GH, 21, 13, 18, 14, [42, 78, 104]);
                fill_rect(&mut grid, GW, GH, 23, 17, 14, 3, accent1);
                fill_rect(&mut grid, GW, GH, 25, 18, 10, 1, [255, 255, 255]);
                fill_rect(&mut grid, GW, GH, 12, 22, 8, 14, accent2);
                fill_rect(&mut grid, GW, GH, 40, 22, 8, 14, accent2);
                fill_rect(&mut grid, GW, GH, 20, 31, 20, 10, [36, 60, 86]);
                for k in 0..26 {
                    put_px(&mut grid, GW, GH, 8 + k * 2, 38 - k, accent1);
                    put_px(&mut grid, GW, GH, 8 + k * 2 + 1, 38 - k, [255, 255, 255]);
                }
            }
            4 => {
                // 苍穹残月 + 鸟居武士
                for dy in -8i32..=8 {
                    for dx in -8i32..=8 {
                        if dx * dx + dy * dy <= 64 {
                            put_px(&mut grid, GW, GH, 42 + dx, 14 + dy, accent1);
                        }
                    }
                }
                fill_rect(&mut grid, GW, GH, 0, 30, 60, 15, [14, 18, 30]);
                fill_rect(&mut grid, GW, GH, 12, 22, 36, 3, accent2);
                fill_rect(&mut grid, GW, GH, 15, 20, 30, 2, [255, 240, 210]);
                fill_rect(&mut grid, GW, GH, 18, 25, 4, 12, [28, 34, 52]);
                fill_rect(&mut grid, GW, GH, 38, 25, 4, 12, [28, 34, 52]);
                fill_rect(&mut grid, GW, GH, 26, 29, 8, 11, [22, 26, 40]);
                fill_rect(&mut grid, GW, GH, 28, 25, 4, 4, [242, 198, 152]);
                fill_rect(&mut grid, GW, GH, 25, 24, 10, 2, accent1);
            }
            5 => {
                // 翡翠遗迹瀑布神殿
                fill_rect(&mut grid, GW, GH, 0, 32, 60, 13, [20, 56, 48]);
                fill_rect(&mut grid, GW, GH, 12, 12, 36, 22, [34, 84, 62]);
                fill_rect(&mut grid, GW, GH, 15, 16, 6, 18, [64, 134, 96]);
                fill_rect(&mut grid, GW, GH, 39, 16, 6, 18, [64, 134, 96]);
                fill_rect(&mut grid, GW, GH, 24, 18, 12, 24, [82, 212, 232]);
                fill_rect(&mut grid, GW, GH, 27, 18, 6, 24, [172, 246, 255]);
                fill_rect(&mut grid, GW, GH, 22, 9, 16, 5, accent2);
                fill_rect(&mut grid, GW, GH, 27, 10, 6, 3, accent1);
            }
            6 => {
                // 轨道激光棱环空间站
                for dy in -12i32..=12 {
                    for dx in -12i32..=12 {
                        let d2 = dx * dx + dy * dy;
                        if (90..=144).contains(&d2) {
                            put_px(&mut grid, GW, GH, 30 + dx, 22 + dy, accent1);
                        }
                    }
                }
                fill_rect(&mut grid, GW, GH, 25, 14, 10, 16, [218, 228, 252]);
                fill_rect(&mut grid, GW, GH, 12, 20, 36, 4, accent2);
                fill_rect(&mut grid, GW, GH, 28, 18, 4, 8, [62, 242, 255]);
            }
            7 => {
                // 等距战棋水晶棱镜方格
                for row in 0..4 {
                    for col in 0..4 {
                        let tx = 14 + col * 8 + (row % 2) * 4;
                        let ty = 26 + row * 4;
                        let c = if (row + col) % 2 == 0 { [58, 72, 134] } else { [92, 114, 188] };
                        fill_rect(&mut grid, GW, GH, tx, ty, 6, 3, c);
                    }
                }
                fill_rect(&mut grid, GW, GH, 26, 8, 8, 16, accent2);
                fill_rect(&mut grid, GW, GH, 28, 5, 4, 22, [232, 252, 255]);
                fill_rect(&mut grid, GW, GH, 24, 12, 12, 8, accent1);
            }
            8 => {
                // 哥特暗影迷宫火把拱门
                fill_rect(&mut grid, GW, GH, 0, 34, 60, 11, [26, 18, 38]);
                fill_rect(&mut grid, GW, GH, 16, 12, 28, 24, [44, 30, 62]);
                fill_rect(&mut grid, GW, GH, 22, 16, 16, 20, [14, 10, 26]);
                fill_rect(&mut grid, GW, GH, 25, 19, 10, 15, accent1);
                fill_rect(&mut grid, GW, GH, 27, 21, 6, 11, [236, 196, 255]);
                fill_rect(&mut grid, GW, GH, 12, 18, 2, 10, [120, 80, 48]);
                fill_rect(&mut grid, GW, GH, 46, 18, 2, 10, [120, 80, 48]);
                fill_rect(&mut grid, GW, GH, 11, 14, 4, 4, accent2);
                fill_rect(&mut grid, GW, GH, 45, 14, 4, 4, accent2);
            }
            _ => {
                // 烈日峡谷悬浮竞速艇
                for dy in -8i32..=8 {
                    for dx in -8i32..=8 {
                        if dx * dx + dy * dy <= 64 {
                            put_px(&mut grid, GW, GH, 20 + dx, 14 + dy, accent1);
                        }
                    }
                }
                fill_rect(&mut grid, GW, GH, 0, 27, 60, 18, [132, 54, 28]);
                fill_rect(&mut grid, GW, GH, 0, 31, 60, 14, [82, 34, 22]);
                fill_rect(&mut grid, GW, GH, 16, 27, 28, 4, [232, 240, 252]);
                fill_rect(&mut grid, GW, GH, 24, 24, 12, 3, accent2);
                fill_rect(&mut grid, GW, GH, 10, 29, 8, 2, accent2);
                fill_rect(&mut grid, GW, GH, 42, 29, 6, 2, [255, 86, 68]);
            }
        }
        // 外框微光暗角
        for x in 0..GW {
            let top_edge = lerp_rgb(grid[x], [255, 255, 255], 0.14);
            put_px(&mut grid, GW, GH, x as i32, 0, top_edge);
            put_px(&mut grid, GW, GH, x as i32, (GH - 1) as i32, [10, 14, 24]);
        }

        let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(
            (GW * SCALE) as u32,
            (GH * SCALE) as u32,
        );
        let bytes = buf.make_mut_bytes();
        for py in 0..GH * SCALE {
            let gy = py / SCALE;
            for px in 0..GW * SCALE {
                let gx = px / SCALE;
                let c = grid[gy * GW + gx];
                let idx = (py * GW * SCALE + px) * 4;
                bytes[idx] = c[0];
                bytes[idx + 1] = c[1];
                bytes[idx + 2] = c[2];
                bytes[idx + 3] = 255;
            }
        }
        buf
    };

    // 绘制 640x480 实机像素游戏画面（160x120 4x 锐利像素放大）：星空、城堡、湖面、勇者与经典 HUD。
    let make_gameplay_frame = || -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
        const GW: usize = 160;
        const GH: usize = 120;
        const SCALE: usize = 4;
        let mut grid = vec![[14u8, 18u8, 42u8]; GW * GH];

        // 1. 渐变夜空（y: 0..76）
        for y in 0..76 {
            let t = y as f32 / 75.0;
            let c = if t < 0.55 {
                lerp_rgb([11, 16, 44], [32, 42, 92], t / 0.55)
            } else {
                lerp_rgb([32, 42, 92], [86, 56, 114], (t - 0.55) / 0.45)
            };
            for x in 0..GW {
                grid[y * GW + x] = c;
            }
        }
        // 闪烁星空
        for i in 0..42 {
            let sx = (i * 41 + 17) % 156 + 2;
            let sy = (i * 23 + 9) % 52 + 4;
            let bright = if i % 4 == 0 { [255, 244, 196] } else { [210, 228, 255] };
            put_px(&mut grid, GW, GH, sx as i32, sy as i32, bright);
        }
        // 圆月（避让右上角 PerfHud 位置，置中偏左）
        for dy in -11i32..=11 {
            for dx in -11i32..=11 {
                if dx * dx + dy * dy <= 121 {
                    let c = if dx * dx + dy * dy > 95 { [255, 240, 178] } else { [255, 248, 214] };
                    put_px(&mut grid, GW, GH, 96 + dx, 24 + dy, c);
                }
            }
        }

        // 2. 远山剪影
        for x in 0..GW as i32 {
            let h1 = 62 - ((x * 3 / 7) % 14 - 7).abs() * 2 - ((x / 19) % 3) * 3;
            for y in h1..76 {
                put_px(&mut grid, GW, GH, x, y, [28, 34, 68]);
            }
            let h2 = 68 - ((x * 5 / 9 + 4) % 12 - 6).abs() * 2;
            for y in h2..78 {
                put_px(&mut grid, GW, GH, x, y, [20, 26, 52]);
            }
        }

        // 3. 远景城堡与发光窗户（居中偏左，避免被右上 PerfHud 遮挡）
        fill_rect(&mut grid, GW, GH, 64, 44, 34, 28, [34, 38, 66]);
        fill_rect(&mut grid, GW, GH, 60, 34, 10, 38, [42, 46, 78]);
        fill_rect(&mut grid, GW, GH, 92, 36, 10, 36, [42, 46, 78]);
        fill_rect(&mut grid, GW, GH, 76, 26, 12, 46, [52, 56, 94]);
        for i in 0..6 {
            fill_rect(&mut grid, GW, GH, 60 + i / 2, 33 - i, 10 - i, 1, [164, 54, 78]);
            fill_rect(&mut grid, GW, GH, 92 + i / 2, 35 - i, 10 - i, 1, [164, 54, 78]);
            fill_rect(&mut grid, GW, GH, 76 + i / 2, 25 - i, 12 - i, 1, [204, 64, 88]);
        }
        for wy in [34, 42, 52] {
            fill_rect(&mut grid, GW, GH, 80, wy, 4, 5, [255, 206, 92]);
        }
        fill_rect(&mut grid, GW, GH, 63, 42, 3, 4, [255, 206, 92]);
        fill_rect(&mut grid, GW, GH, 95, 44, 3, 4, [255, 206, 92]);

        // 4. 湖面与倒影（y: 76..92）
        for y in 76..92 {
            let t = (y - 76) as f32 / 15.0;
            let c = lerp_rgb([24, 44, 88], [16, 28, 62], t);
            for x in 0..GW {
                grid[y * GW + x] = c;
            }
            if y % 2 == 0 {
                let yi = y as i32;
                fill_rect(&mut grid, GW, GH, 82 + (yi % 4), yi, 16, 1, [74, 124, 186]);
                fill_rect(&mut grid, GW, GH, 79, yi, 6, 1, [238, 198, 108]);
            }
        }

        // 5. 前景草地石砖平台与桥（y: 90..120）
        fill_rect(&mut grid, GW, GH, 0, 90, 160, 4, [56, 168, 92]);
        fill_rect(&mut grid, GW, GH, 0, 94, 160, 2, [38, 118, 68]);
        fill_rect(&mut grid, GW, GH, 0, 96, 160, 24, [44, 36, 48]);
        for by in (96..120).step_by(6) {
            for bx in (0..160).step_by(12) {
                let off = if (by / 6) % 2 == 0 { 0 } else { 6 };
                fill_rect(&mut grid, GW, GH, bx + off, by, 10, 5, [62, 52, 68]);
                fill_rect(&mut grid, GW, GH, bx + off, by, 10, 1, [88, 76, 98]);
            }
        }

        // 火把
        for tx in [22, 68, 142] {
            fill_rect(&mut grid, GW, GH, tx, 80, 2, 10, [118, 78, 44]);
            fill_rect(&mut grid, GW, GH, tx - 1, 76, 4, 4, [255, 144, 44]);
            fill_rect(&mut grid, GW, GH, tx, 75, 2, 3, [255, 236, 120]);
        }

        // 6. 像素勇者角色（左侧 x=38, y=73..90）
        fill_rect(&mut grid, GW, GH, 36, 79, 4, 8, [224, 52, 68]);
        fill_rect(&mut grid, GW, GH, 40, 74, 6, 5, [248, 206, 168]);
        fill_rect(&mut grid, GW, GH, 39, 72, 8, 2, [68, 144, 242]);
        fill_rect(&mut grid, GW, GH, 40, 79, 6, 6, [68, 144, 242]);
        fill_rect(&mut grid, GW, GH, 40, 85, 2, 5, [48, 56, 78]);
        fill_rect(&mut grid, GW, GH, 44, 85, 2, 5, [48, 56, 78]);
        fill_rect(&mut grid, GW, GH, 46, 79, 2, 4, [220, 232, 248]);
        fill_rect(&mut grid, GW, GH, 48, 75, 7, 2, [218, 236, 255]);
        fill_rect(&mut grid, GW, GH, 47, 74, 1, 4, [255, 206, 92]);

        // 7. 发光悬浮水晶与史莱姆守卫（右侧）
        fill_rect(&mut grid, GW, GH, 82, 74, 4, 8, [72, 238, 255]);
        fill_rect(&mut grid, GW, GH, 83, 72, 2, 12, [210, 252, 255]);
        fill_rect(&mut grid, GW, GH, 80, 76, 8, 4, [72, 238, 255]);
        fill_rect(&mut grid, GW, GH, 114, 82, 12, 8, [168, 72, 232]);
        fill_rect(&mut grid, GW, GH, 116, 80, 8, 2, [196, 114, 252]);
        fill_rect(&mut grid, GW, GH, 117, 84, 2, 2, [255, 255, 255]);
        fill_rect(&mut grid, GW, GH, 121, 84, 2, 2, [255, 255, 255]);

        // 8. 复古顶部 HUD（血量心形 + 能量条）
        fill_rect(&mut grid, GW, GH, 5, 5, 62, 12, [10, 14, 28]);
        for h in 0..3 {
            let hx = 8 + h * 10;
            fill_rect(&mut grid, GW, GH, hx, 8, 3, 3, [255, 68, 92]);
            fill_rect(&mut grid, GW, GH, hx + 4, 8, 3, 3, [255, 68, 92]);
            fill_rect(&mut grid, GW, GH, hx + 1, 10, 5, 3, [255, 68, 92]);
            fill_rect(&mut grid, GW, GH, hx + 2, 13, 3, 1, [255, 68, 92]);
        }
        fill_rect(&mut grid, GW, GH, 40, 9, 23, 4, [32, 46, 74]);
        fill_rect(&mut grid, GW, GH, 41, 10, 18, 2, [68, 224, 255]);

        let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(
            (GW * SCALE) as u32,
            (GH * SCALE) as u32,
        );
        let bytes = buf.make_mut_bytes();
        for py in 0..GH * SCALE {
            let gy = py / SCALE;
            for px in 0..GW * SCALE {
                let gx = px / SCALE;
                let c = grid[gy * GW + gx];
                let idx = (py * GW * SCALE + px) * 4;
                bytes[idx] = c[0];
                bytes[idx + 1] = c[1];
                bytes[idx + 2] = c[2];
                bytes[idx + 3] = 255;
            }
        }
        buf
    };

    let showcase_specs = [
        ("gba-1", "星海脉冲 DX", "GBA", true, 1680, true, 3),
        ("psp-2", "霓虹疾风", "PSP", true, 1420, true, 2),
        ("nds-3", "苍穹城塞", "NDS", false, 1180, true, 1),
        ("ps1-4", "时空先锋", "PS1", true, 900, false, 2),
        ("arc-5", "赤月浪人", "ARCADE", false, 600, false, 1),
        ("snes-6", "翡翠遗迹", "SNES", true, 300, true, 2),
        ("n64-7", "星环突击", "N64", false, 0, false, 0),
        ("gc-8", "棱镜战记", "GC", true, 0, false, 1),
        ("md-9", "暗影迷宫", "MD", false, 0, false, 0),
        ("dc-10", "烈日极速 99", "DC", false, 0, false, 0),
        ("nes-11", "像素勇者", "NES", true, 0, false, 1),
        ("ps2-12", "苍蓝机甲", "PS2", false, 0, false, 0),
        ("3ds-13", "星界幻想", "3DS", false, 0, false, 0),
        ("sat-14", "银翼编年史", "SATURN", false, 0, false, 0),
        ("pce-15", "炎龙传说", "PCE", false, 0, false, 0),
    ];

    let items = Rc::new(VecModel::default());
    for (idx, &(id, title, plat, fav, played, has_auto, saves)) in showcase_specs.iter().enumerate() {
        let cov = make_cover(idx);
        let back = backdrop(&cov);
        items.push(LibraryGame {
            game_id: id.into(),
            title: title.into(),
            platform: plat.into(),
            art_color: slint::Color::from_rgb_u8(48, 72, 112),
            cover: slint::Image::from_rgba8(cov),
            backdrop: slint::Image::from_rgba8(back),
            favorite: fav,
            last_played_at: played,
            has_auto,
            save_count: saves,
            bios_missing: false,
            lan_supported: false,
            core_missing: false,
        });
    }
    let recent = Rc::new(VecModel::default());
    for i in 0..6 {
        recent.push(items.row_data(i).unwrap());
    }

    let ui = window();
    ui.set_now_unix(1900);
    ui.set_pad_input(true);
    ui.set_sync_status("synced".into());
    ui.set_gamepad_connected(true);
    ui.set_gamepad_name("DualSense Wireless Controller".into());
    ui.set_cores_complete(true);
    ui.set_core_ok_count(PROFILES.len() as i32);
    ui.set_core_total(PROFILES.len() as i32);
    ui.set_bios_bootable(true);
    ui.set_bios_complete(true);
    ui.set_bios_ok_count(16);
    ui.set_bios_total(16);
    ui.set_core_dir_hint("RetroBox.app/Contents/Resources/".into());
    ui.set_library_games(ModelRc::from(items.clone()));
    ui.set_recent_games(ModelRc::from(recent));
    ui.set_platform_cards(ModelRc::new(VecModel::from(
        [
            ("arcade", "ARCADE", 48),
            ("gba", "GBA", 36),
            ("snes", "SNES", 32),
            ("nds", "NDS", 28),
            ("psp", "PSP", 18),
            ("ps1", "PS1", 24),
            ("n64", "N64", 16),
            ("gc", "GC", 12),
        ]
        .iter()
        .map(|&(id, label, count)| PlatformCard {
            id: id.into(),
            label: label.into(),
            count,
            bios_missing: false,
            core_missing: false,
        })
        .collect::<Vec<_>>(),
    )));
    ui.set_platform_chips(ModelRc::new(VecModel::from(
        PROFILES
            .iter()
            .map(|p| PlatformChip {
                id: p.id.into(),
                label: p.display_name.into(),
                bios_missing: false,
                core_missing: false,
            })
            .collect::<Vec<_>>(),
    )));

    // 1. 首页
    ui.set_current_page("home".into());
    ui.set_hero_index(0);
    ui.set_ui_zone(1);
    ui.set_ui_index(0);
    rebuild_grid(&ui);
    save_showcase(&ui, "home");

    // 2. 游戏库（全部平台 5 列封面墙）
    ui.set_current_page("library".into());
    ui.set_library_platform("all".into());
    ui.set_ui_zone(2);
    ui.set_ui_index(0);
    rebuild_grid(&ui);
    save_showcase(&ui, "library");

    // 3. 游戏详情与多槽位存档面板
    let detail_game = items.row_data(0).unwrap();
    ui.set_detail(detail_game);
    ui.set_slot(0);
    ui.set_save_slots(ModelRc::new(VecModel::from(vec![
        SaveSlotInfo {
            slot: 0,
            label: "槽位 01".into(),
            exists: true,
            detail: "今天 21:40 · mGBA".into(),
            core_id: "mgba".into(),
        },
        SaveSlotInfo {
            slot: 1,
            label: "槽位 02".into(),
            exists: true,
            detail: "昨天 23:12 · mGBA".into(),
            core_id: "mgba".into(),
        },
        SaveSlotInfo {
            slot: 2,
            label: "槽位 03".into(),
            exists: false,
            detail: "".into(),
            core_id: "".into(),
        },
    ])));
    ui.set_detail_open(true);
    save_showcase(&ui, "detail-saves");
    ui.set_detail_open(false);

    // 4. 游玩界面 + PerfHud 性能监控浮层
    let gp_frame = make_gameplay_frame();
    ui.set_game_frame(slint::Image::from_rgba8(gp_frame));
    ui.set_current_page("playing".into());
    ui.set_current_game_title("翡翠遗迹".into());
    ui.set_current_game_platform("GC".into());
    ui.set_display_w(960.0);
    ui.set_display_h(720.0);
    ui.set_gfx_nearest(true);
    ui.set_perf_enabled(true);
    ui.set_perf_position("top-right".into());
    ui.set_perf_fg_active(true);
    ui.set_perf_fps_tone(1);
    ui.set_perf_fps_value("59.9".into());
    ui.set_perf_fps_meta("16.7 ms · 100%".into());
    ui.set_perf_interp_value("119.8".into());
    ui.set_perf_interp_meta("2× 插帧 · 120Hz".into());
    ui.set_perf_render_res("1280×1056 (2×)".into());
    ui.set_perf_upscale_res("2560×1920".into());
    ui.set_perf_sr_badge("MetalFX".into());
    ui.set_perf_sr_active(true);
    ui.set_perf_cpu_text("CPU 21%".into());
    ui.set_perf_speed_badge("1×".into());
    ui.set_perf_renderer_badge("Vulkan".into());
    ui.set_perf_chart_summary("最低 58 · 均 60 · 最高 60".into());
    ui.set_perf_target_ratio(0.45);
    let samples: Vec<PerfSample> = (0..32)
        .map(|i| PerfSample {
            ratio: if i == 19 { 0.37 } else { 0.44 + (i % 4) as f32 * 0.01 },
            interp_ratio: 0.89 - (i % 3) as f32 * 0.02,
            tone: if i == 19 { 2 } else { 1 },
        })
        .collect();
    ui.set_perf_history(ModelRc::new(VecModel::from(samples)));
    save_showcase(&ui, "playing-hud");

    // 5. 画面与着色器配置浮层（MetalFX / wgpu 超分 + 插帧 + CRT）
    ui.set_display_w(680.0);
    ui.set_display_h(510.0);
    ui.set_gfx_info("MetalFX 空间超分 + 光流 2× 插帧已启用 · GameCube (Vulkan)".into());
    ui.set_gfx_values(ModelRc::new(VecModel::from(
        [
            "单游戏",
            "像素锐利",
            "原生比例",
            "适应窗口",
            "最近邻",
            "CRT-Lite",
            "55%",
            "0 px",
            "2× (1280×1056) · 核心",
            "空间超分",
            "45%",
            "2× 插帧",
            "100%", "100%", "1.00",
            "重置此层",
        ]
        .iter()
        .map(|s| SharedString::from(*s))
        .collect::<Vec<_>>(),
    )));
    ui.set_gfx_index(9);
    ui.set_gfx_open(true);
    save_showcase(&ui, "gfx-shaders");
    ui.set_gfx_open(false);

    // 6. 790+ 双语核心高级选项弹窗
    let core_opt_rows = vec![
        CoreOptionItem {
            key: "dolphin_efb_scale".into(),
            desc: "图形 > 设置 > 3D 内部分辨率".into(),
            info: "设置 GameCube/Wii 的内部渲染分辨率倍率".into(),
            current_value: "4".into(),
            current_label: "4× 原生 (2560×2112 · 适合 1440p)".into(),
            choices_text: "".into(),
        },
        CoreOptionItem {
            key: "ppsspp_internal_resolution".into(),
            desc: "3D 内部分辨率倍率".into(),
            info: "把 PSP 画面从原生 480×272 放大至最高 10× 4K 超清画质".into(),
            current_value: "4".into(),
            current_label: "4× (1920×1088)".into(),
            choices_text: "".into(),
        },
        CoreOptionItem {
            key: "mupen64plus-parallel-rdp-upscaling".into(),
            desc: "ParaLLEl-RDP 硬件内部分辨率倍增".into(),
            info: "使用 Vulkan Compute 对 N64 多边形进行亚像素超采样渲染".into(),
            current_value: "4x".into(),
            current_label: "4×".into(),
            choices_text: "".into(),
        },
        CoreOptionItem {
            key: "snes9x_mode7_hires".into(),
            desc: "高清 Mode 7 透视画质倍率".into(),
            info: "用核心直接把斜角地面超采样至高清画质".into(),
            current_value: "4x".into(),
            current_label: "4×".into(),
            choices_text: "".into(),
        },
        CoreOptionItem {
            key: "pcsx2_renderer".into(),
            desc: "图形渲染后端".into(),
            info: "按宿主系统能力自动选择 Vulkan / paraLLEl-GS / OpenGL / Software".into(),
            current_value: "Vulkan".into(),
            current_label: "Vulkan（硬件加速）".into(),
            choices_text: "".into(),
        },
    ];
    ui.set_core_options(ModelRc::new(VecModel::from(core_opt_rows)));
    ui.set_core_options_index(0);
    ui.set_core_options_open(true);
    save_showcase(&ui, "core-options");
    ui.set_core_options_open(false);
    ui.set_perf_enabled(false);

    // 7. 设置页：交互式 Pro 手柄蓝图与 65% 机械键盘键帽映射
    ui.set_current_page("settings".into());
    ui.set_settings_category(5);
    ui.set_ui_zone(2);
    ui.set_ui_index(0);
    let bindings_rows: Vec<KeyBindingItem> = retrobox_emulator::keymap::ACTION_DEFAULTS
        .iter()
        .map(|(act, _, def)| KeyBindingItem {
            action: (*act).into(),
            label: (*act).into(),
            key_name: def.to_ascii_uppercase().into(),
            hint: "".into(),
        })
        .collect();
    ui.set_key_bindings(ModelRc::new(VecModel::from(bindings_rows)));
    save_showcase(&ui, "controller-gamepad");

    let pos = slint::LogicalPosition::new(1080., 156.);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: pos });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: pos,
        button: slint::platform::PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: pos,
        button: slint::platform::PointerEventButton::Left,
    });
    save_showcase(&ui, "controller-keyboard");

    // 8. 设置页：28 平台（26 核心）与 BIOS 就绪巡检
    let core_rows: Vec<CoreFileInfo> = PROFILES
        .iter()
        .take(12)
        .map(|p| CoreFileInfo {
            platform: p.id.into(),
            display_name: p.display_name.into(),
            filename: format!("{}.dylib", p.default_core_stem).into(),
            env_var: p.core_env_var.into(),
            ok: true,
        })
        .collect();
    ui.set_core_files(ModelRc::new(VecModel::from(core_rows)));
    ui.set_settings_category(4);
    ui.set_settings_show_cores(true);
    ui.set_ui_zone(1);
    ui.set_ui_index(4);
    save_showcase(&ui, "settings-cores-bios");
}

#[test]
fn batch3a_responsive_760x480_pages_and_modals_render_cleanly() {
    use retrobox_ui::CoreOptionItem;
    let ui = window();
    ui.window().set_size(slint::LogicalSize::new(760.0, 480.0));
    settle();

    ui.set_current_page("home".into());
    settle();
    let buf = ui.window().take_snapshot().unwrap();
    assert_eq!(buf.width(), 760);
    assert_eq!(buf.height(), 480);

    ui.set_current_page("library".into());
    ui.set_library_platform("wiiu".into());
    settle();

    ui.set_current_page("settings".into());
    ui.set_settings_category(3);
    ui.set_manual_open(true);
    settle();
    ui.set_settings_category(4);
    settle();
    ui.set_settings_category(7);
    settle();

    ui.set_current_page("playing".into());
    ui.set_current_game_platform("PSV".into());
    ui.set_pause_open(true);
    settle();

    ui.set_gfx_values(ModelRc::new(VecModel::from(vec![
        SharedString::from("Global");
        13
    ])));
    ui.set_gfx_open(true);
    settle();
    ui.set_gfx_open(false);

    ui.set_core_options(ModelRc::new(VecModel::from(vec![CoreOptionItem {
        key: "vita3k_internal_res".into(),
        desc: "Internal Resolution".into(),
        info: "PS Vita native resolution multiplier".into(),
        current_value: "2x".into(),
        current_label: "2x".into(),
        choices_text: "1x / 2x".into(),
    }])));
    ui.set_core_options_open(true);
    settle();
    ui.set_core_options_open(false);

    ui.set_about_open(true);
    settle();
    ui.set_about_open(false);
    ui.set_pause_open(false);
    assert!(ui.window().take_snapshot().is_ok());
}

#[test]
fn batch3a_core_options_filter_and_psv_wiiu_quick_actions_work() {
    use slint::platform::PointerEventButton;
    use std::cell::Cell;

    let ui = window();
    let filter_calls = Rc::new(Cell::new(0u32));
    ui.on_filter_core_options({
        let c = filter_calls.clone();
        move || c.set(c.get() + 1)
    });
    let rear_toggles = Rc::new(Cell::new(0u32));
    ui.on_toggle_psv_rear_touch({
        let weak = ui.as_weak();
        let c = rear_toggles.clone();
        move || {
            c.set(c.get() + 1);
            if let Some(ui) = weak.upgrade() {
                ui.set_psv_rear_touch(!ui.get_psv_rear_touch());
            }
        }
    });
    let screen_toggles = Rc::new(Cell::new(0u32));
    ui.on_toggle_screen_view({
        let c = screen_toggles.clone();
        move || c.set(c.get() + 1)
    });

    // CoreOptionsOverlay 筛选分类芯片点击 + 文本编辑守卫验证
    ui.set_core_options_open(true);
    ui.set_core_options_total(4);
    settle();
    // 720px 弹窗居中，最右边距 24px，中文分类按钮宽 48px，间距 8px。
    let right = ui.window().size().width as f32 / 2.0 + 360.0 - 24.0;
    let audio_chip = slint::LogicalPosition::new(right - 2.0 * (48.0 + 8.0) - 24.0, 159.0);
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: audio_chip,
    });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: audio_chip,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: audio_chip,
        button: PointerEventButton::Left,
    });
    settle();
    assert_eq!(filter_calls.get(), 1);
    assert_eq!(ui.get_core_options_category(), "audio");
    ui.set_core_options_open(false);

    // PSV VirtualPad 背部触控锁存与 Wii U 暂停快捷视图切换
    ui.set_current_page("playing".into());
    ui.set_current_game_platform("PSV".into());
    ui.set_touch_controls(true);
    ui.set_pause_open(false);
    settle();
    let rear_btn = slint::LogicalPosition::new(70.0, 122.0);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: rear_btn });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: rear_btn,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: rear_btn,
        button: PointerEventButton::Left,
    });
    settle();
    assert_eq!(rear_toggles.get(), 1);
    assert!(ui.get_psv_rear_touch());

    ui.set_current_game_platform("WIIU".into());
    ui.set_screen_view_mode("Split".into());
    ui.set_pause_open(true);
    settle();
    // Wii U Pause 快捷栏顶部居中（y ≈ 562）点击 TV/GamePad 切换
    let wiiu_btn = slint::LogicalPosition::new(1080.0, 562.0);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: wiiu_btn });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: wiiu_btn,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: wiiu_btn,
        button: PointerEventButton::Left,
    });
    settle();
    assert_eq!(screen_toggles.get(), 1);

    // 3DS Pause 快捷栏与顶部游玩条同样支持主/副屏切换
    ui.set_current_game_platform("3DS".into());
    ui.set_screen_view_mode("上下双屏".into());
    ui.set_pause_open(true);
    settle();
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: wiiu_btn });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: wiiu_btn,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: wiiu_btn,
        button: PointerEventButton::Left,
    });
    settle();
    assert_eq!(screen_toggles.get(), 2);

    // 3DS 游玩态顶栏悬停条：先悬停顶边唤出控制带，再点击主/副屏切换胶囊
    ui.set_pause_open(false);
    ui.set_use_mac_traffic_lights(true);
    settle();
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(362.0, 6.0),
    });
    settle();
    // 菜单和分屏按钮分别至少 72、76px，避免无中文字体时点击落在按钮之外。
    let top_3ds_btn = slint::LogicalPosition::new(362.0, 22.0);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: top_3ds_btn });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: top_3ds_btn,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: top_3ds_btn,
        button: PointerEventButton::Left,
    });
    settle();
    assert_eq!(screen_toggles.get(), 3);

    ui.set_current_game_platform("NDS".into());
    ui.set_screen_view_mode("主屏 (上)".into());
    let click_screen = |position| {
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        settle();
    };
    settle();
    click_screen(top_3ds_btn);
    assert_eq!(screen_toggles.get(), 4, "NDS playing strip");
    ui.set_pause_open(true);
    settle();
    click_screen(wiiu_btn);
    assert_eq!(screen_toggles.get(), 5, "NDS pause shortcut");
    ui.set_menu_index(8);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 10);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(screen_toggles.get(), 6, "NDS keyboard / pad confirm");
    assert!(ui.get_pause_open());
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 11);
    ui.invoke_ui_action("up".into());
    assert_eq!(ui.get_menu_index(), 10);
}

#[test]
fn batch4a_p0_pairing_escape_gfx_conflict_zorder_and_toast_fixes() {
    use slint::platform::PointerEventButton;
    use std::cell::Cell;

    let ui = window();

    // 1) P0-1: Cat 3 collapsed Rotate (2) and Unpair (3) trigger callbacks instead of focusing hidden inputs
    let rotated = Rc::new(Cell::new(0u32));
    let unpaired = Rc::new(Cell::new(0u32));
    ui.on_rotate_pairing_key({
        let c = rotated.clone();
        move || c.set(c.get() + 1)
    });
    ui.on_unpair_device({
        let c = unpaired.clone();
        move || c.set(c.get() + 1)
    });
    ui.set_current_page("settings".into());
    ui.set_settings_category(3);
    ui.set_manual_open(false);
    settle();
    ui.set_ui_zone(2);
    ui.set_ui_index(2);
    ui.invoke_ui_action("confirm".into());
    settle();
    assert!(ui.get_confirm_dialog_open(), "collapsed index 2 must open rotate-key confirm dialog");
    assert_eq!(ui.get_confirm_dialog_kind(), "rotate-key");
    assert_eq!(rotated.get(), 0);
    assert!(!ui.get_text_edit_active(), "hidden host-input must not steal focus");
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    settle();
    assert_eq!(rotated.get(), 1, "confirming dialog must trigger rotate_pairing_key");
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_ui_index(), 3, "right on collapsed Rotate moves to Unpair");
    ui.invoke_ui_action("confirm".into());
    settle();
    assert!(ui.get_confirm_dialog_open(), "collapsed index 3 must open unpair confirm dialog");
    assert_eq!(ui.get_confirm_dialog_kind(), "unpair");
    assert!(!ui.get_text_edit_active(), "hidden pin-input must not steal focus");
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    settle();
    assert_eq!(unpaired.get(), 1, "confirming dialog must trigger unpair_device");
    ui.invoke_ui_action("left".into());
    assert_eq!(ui.get_ui_index(), 2);
    ui.invoke_ui_action("left".into());
    assert_eq!(ui.get_ui_zone(), 1, "left from Rotate returns to settings sidebar");

    // 2) P0-2: Settings Cat 2 WebDAV TextInput escapes cleanly on Key.Escape
    ui.set_settings_category(2);
    ui.set_sync_mode("webdav".into());
    settle();
    // Click WebDAV URL input field (card x ≈ 350..1220, WebDAV box top input around x=480, y=315)
    let click_at = |x: f32, y: f32| {
        let pos = slint::LogicalPosition::new(x, y);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: pos });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: pos,
            button: PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: pos,
            button: PointerEventButton::Left,
        });
        settle();
    };
    click_at(500.0, 315.0);
    assert!(ui.get_text_edit_active(), "clicking WebDAV URL input enters text edit mode");
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Escape.into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Escape.into() });
    settle();
    assert!(!ui.get_text_edit_active(), "Escape must exit WebDAV TextInput cleanly");

    // 3) P0-3: Detail Display targets per-game/platform scope, previews edited scope, Reset row Enter resets without closing
    let rt = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let io = ui_io::UiIo::new(&ui, Rc::clone(&rt));
    let path = env::temp_dir().join(format!("retrobox-4a-gfx-{}.json", rand::random::<u64>()));
    let display = graphics::bind(&ui, &io, Rc::clone(&rt), path.clone());
    ui.set_gfx_open(true);
    display.borrow_mut().open_for_detail(&ui, &rt.borrow(), "PSP", "psp-test-1");
    settle();
    assert_eq!(ui.get_gfx_values().row_count(), 18, "PSP detail Display must show 18 PSP rows");
    assert_eq!(ui.get_gfx_values().row_data(0).unwrap(), "当前游戏");
    assert_eq!(ui.get_gfx_scope_platform(), "PSP");
    // Modify Preset on per-game scope, then confirm on Reset row -> resets layer without closing GfxOverlay
    ui.set_gfx_index(1);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_gfx_values().row_data(17).unwrap(), "重置此层");
    ui.set_gfx_index(17);
    ui.invoke_ui_action("confirm".into());
    settle();
    assert!(ui.get_gfx_open(), "confirm on Reset row must NOT close GfxOverlay");
    assert_eq!(ui.get_gfx_values().row_data(17).unwrap(), "已继承默认");
    // First preset step from Soft goes to Pixel, the next wraps to VHS.
    ui.set_gfx_index(1);
    click_at(1006.0, 88.0);
    assert_eq!(ui.get_gfx_values().row_data(1).unwrap(), "清晰像素");
    click_at(1006.0, 88.0);
    assert_eq!(ui.get_gfx_values().row_data(1).unwrap(), "模拟录像带");
    ui.invoke_graphics(12, 0);
    assert!(!ui.get_gfx_open());
    let _ = std::fs::remove_file(path);

    // 4) P0-4: Dismissing conflict invokes dismiss_conflict callback (clears pending launch)
    let dismissed = Rc::new(Cell::new(0u32));
    ui.on_dismiss_conflict({
        let c = dismissed.clone();
        move || c.set(c.get() + 1)
    });
    ui.set_sync_status("conflict".into());
    settle();
    ui.invoke_ui_action("back".into());
    assert_eq!(ui.get_sync_status(), "idle");
    assert_eq!(dismissed.get(), 1);

    // 5) P0-6: ExitConfirmOverlay takes priority over CoreOptionsOverlay and AboutOverlay in nav()
    let exit_cancelled = Rc::new(Cell::new(0u32));
    ui.on_cancel_app_exit({
        let weak = ui.as_weak();
        let c = exit_cancelled.clone();
        move || {
            c.set(c.get() + 1);
            weak.unwrap().set_app_exit_confirm_open(false);
        }
    });
    ui.set_core_options_open(true);
    ui.set_about_open(true);
    ui.set_app_exit_confirm_open(true);
    settle();
    ui.invoke_ui_action("back".into());
    assert_eq!(exit_cancelled.get(), 1, "Esc/B must close topmost ExitConfirmOverlay first");
    assert!(!ui.get_app_exit_confirm_open());
    assert!(ui.get_about_open(), "underlying AboutOverlay must stay open");
    ui.set_about_open(false);
    ui.set_core_options_open(false);

    // 6) P0-7: Toast remains rendered when PauseOverlay is open
    ui.set_current_page("playing".into());
    ui.set_pause_open(true);
    ui.set_toast("Saved screenshot: demo-123456.png".into());
    settle();
    let snap = ui.window().take_snapshot().unwrap();
    // Toast is centered in left 880px region (x ≈ 440, y ≈ 612..656), background #1B2D45 (b > 50)
    let px = snap.as_slice()[(630 * snap.width() + 440) as usize];
    assert!(
        px.b > 45 && px.g > 30,
        "Toast must be visibly rendered during pause_open (pixel={px:?})"
    );
    ui.set_toast("".into());
    ui.set_pause_open(false);
}

#[test]
fn batch4b_focus_scroll_gamepad_reachability_and_confirm_dialog_fixes() {
    use retrobox_ui::{CoreOptionItem, SyncBackupItem};
    use slint::platform::PointerEventButton;
    use std::cell::Cell;

    let ui = window();
    let click_at = |x: f32, y: f32| {
        let pos = slint::LogicalPosition::new(x, y);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: pos });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: pos,
            button: PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: pos,
            button: PointerEventButton::Left,
        });
        settle();
    };

    // 1) Detail overlay on non-savestate platform (PSV / FLASH / JAVA / WIIU):
    //    hides savestate rows 1..3, skips them in nav, reaches bottom toolbar 10..15, confirms Remove
    let removed = Rc::new(Cell::new(0u32));
    let opened_folder = Rc::new(Cell::new(0u32));
    ui.on_remove_from_library({
        let c = removed.clone();
        move || c.set(c.get() + 1)
    });
    ui.on_open_rom_folder({
        let c = opened_folder.clone();
        move || c.set(c.get() + 1)
    });
    let flash_game = LibraryGame {
        game_id: "flash-1".into(),
        title: "Alien Hominid".into(),
        platform: "FLASH".into(),
        ..Default::default()
    };
    ui.set_recent_games(ModelRc::new(VecModel::from(vec![flash_game])));
    ui.set_current_page("home".into());
    settle();
    ui.set_ui_zone(1);
    ui.set_ui_index(0);
    ui.invoke_ui_action("secondary".into());
    settle();
    assert!(ui.get_detail_open());
    assert!(!ui.get_current_can_save_state(), "FLASH must be marked non-savestate");
    assert_eq!(ui.get_menu_index(), 0);
    // Left/right on non-savestate detail must NOT jump to hidden slot row 2
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_menu_index(), 0);
    // Down skips hidden 1..3 -> 4 (Favorite) -> 5 (Close) -> 10 (Display toolbar)
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 4);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 5);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 10, "unsupported core skips LAN");
    ui.invoke_ui_action("up".into());
    assert_eq!(ui.get_menu_index(), 5);
    ui.invoke_ui_action("down".into());
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_menu_index(), 11);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_menu_index(), 12);
    // Confirm on Rename (12) enters inline text-edit mode; Esc/back leaves cleanly
    ui.invoke_ui_action("confirm".into());
    settle();
    assert!(ui.get_text_edit_active(), "confirm on Rename must start inline editing");
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Escape.into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Escape.into() });
    settle();
    assert!(!ui.get_text_edit_active());
    // Down from Rename (12) -> Remove (15), Left -> Folder (14, skipping hidden Del slot 13)
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 15);
    ui.invoke_ui_action("left".into());
    assert_eq!(ui.get_menu_index(), 14);
    ui.invoke_ui_action("left".into());
    assert_eq!(ui.get_menu_index(), 14, "hidden Del slot (13) must not be focusable");
    ui.invoke_ui_action("confirm".into());
    assert_eq!(opened_folder.get(), 1);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_menu_index(), 15);
    ui.invoke_ui_action("confirm".into());
    settle();
    assert!(ui.get_confirm_dialog_open());
    assert_eq!(ui.get_confirm_dialog_kind(), "remove-game");
    assert_eq!(removed.get(), 0, "Cancel-default dialog must not remove immediately");
    ui.invoke_ui_action("back".into());
    assert!(!ui.get_confirm_dialog_open());
    assert_eq!(removed.get(), 0);
    ui.invoke_ui_action("confirm".into());
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    assert_eq!(removed.get(), 1);
    ui.set_detail_open(false);

    // 2) Pause overlay toolbar focus navigation on Wii U at 760x480
    ui.window().set_size(slint::LogicalSize::new(760.0, 480.0));
    let screen_toggles = Rc::new(Cell::new(0u32));
    let speed_cycles = Rc::new(Cell::new(0u32));
    let core_opt_opens = Rc::new(Cell::new(0u32));
    ui.on_toggle_screen_view({
        let c = screen_toggles.clone();
        move || c.set(c.get() + 1)
    });
    ui.on_cycle_speed({
        let c = speed_cycles.clone();
        move || c.set(c.get() + 1)
    });
    ui.on_open_core_options({
        let c = core_opt_opens.clone();
        move || c.set(c.get() + 1)
    });
    ui.set_current_page("playing".into());
    ui.set_current_game_platform("WIIU".into());
    ui.set_current_can_save_state(false);
    ui.set_pause_open(true);
    settle();
    assert_eq!(ui.get_menu_index(), 0);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 5);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 6);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 8);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 10, "down from Display enters Wii U TV/GamePad quick button");
    ui.invoke_ui_action("confirm".into());
    assert_eq!(screen_toggles.get(), 1);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 11);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_menu_index(), 12);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(speed_cycles.get(), 1);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 15, "down from Speed enters Core Options");
    ui.invoke_ui_action("confirm".into());
    assert_eq!(core_opt_opens.get(), 1);
    ui.set_pause_open(false);
    settle();

    // 2b) 3DS Pause overlay toolbar keyboard/gamepad focus reaches menu-index 10 (主/副屏切换)
    ui.set_current_game_platform("3DS".into());
    ui.set_current_can_save_state(true);
    ui.set_pause_open(true);
    settle();
    assert_eq!(ui.get_menu_index(), 0);
    // 无 exit-error 时跳过 index 7：0 -> 1 -> 2 -> 3 -> 4 -> 5 -> 6 -> 8 共 7 次 down
    for _ in 0..7 {
        ui.invoke_ui_action("down".into());
    }
    assert_eq!(ui.get_menu_index(), 8);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 10, "down from Display enters 3DS Top/Bottom quick button");
    ui.invoke_ui_action("confirm".into());
    assert_eq!(screen_toggles.get(), 2);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 11);
    ui.invoke_ui_action("up".into());
    assert_eq!(ui.get_menu_index(), 10);
    ui.set_pause_open(false);

    // 3) CoreOptionsOverlay LB/RB category cycling & C search focus
    let filter_calls = Rc::new(Cell::new(0u32));
    ui.on_filter_core_options({
        let c = filter_calls.clone();
        move || c.set(c.get() + 1)
    });
    ui.set_core_options_category("all".into());
    ui.set_core_options(ModelRc::new(VecModel::from(vec![CoreOptionItem {
        key: "opt_a".into(),
        desc: "Option A".into(),
        info: "".into(),
        current_value: "1".into(),
        current_label: "1".into(),
        choices_text: "1 / 2".into(),
    }])));
    ui.set_core_options_open(true);
    settle();
    ui.invoke_ui_action("shoulder-right".into());
    assert_eq!(ui.get_core_options_category(), "video");
    assert_eq!(filter_calls.get(), 1);
    ui.invoke_ui_action("shoulder-left".into());
    assert_eq!(ui.get_core_options_category(), "all");
    assert_eq!(filter_calls.get(), 2);
    ui.set_current_game_platform("WIIU".into());
    ui.invoke_ui_action("shoulder-left".into());
    assert_eq!(ui.get_core_options_category(), "packs");
    let folder_steps = Rc::new(Cell::new(0));
    ui.on_step_core_option({
        let steps = folder_steps.clone();
        move |key, delta| {
            assert_eq!(key, "pack-group/Graphics");
            assert_eq!(delta, 0);
            steps.set(steps.get() + 1);
        }
    });
    ui.set_core_options(ModelRc::new(VecModel::from(vec![CoreOptionItem {
        key: "pack-group/Graphics".into(),
        ..Default::default()
    }])));
    ui.set_core_options_index(0);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(folder_steps.get(), 1);
    ui.invoke_ui_action("shoulder-right".into());
    assert_eq!(ui.get_core_options_category(), "all");
    ui.invoke_ui_action("search".into());
    settle();
    assert!(ui.get_text_edit_active(), "C/search must focus CoreOptions filter input");
    ui.invoke_ui_action("back".into());
    settle();
    assert!(!ui.get_text_edit_active());
    assert!(ui.get_core_options_open(), "first back leaves search input without closing modal");
    ui.set_core_options_open(false);

    // 4) Settings Cat 0: duplicate About removed, Q/E/C blocked on Settings, mouse ‹ decrements volume
    ui.window().set_size(slint::LogicalSize::new(1280.0, 720.0));
    let vol_steps = Rc::new(RefCell::new(Vec::new()));
    ui.on_step_volume({
        let v = vol_steps.clone();
        move |d| v.borrow_mut().push(d)
    });
    ui.set_current_page("settings".into());
    ui.set_settings_category(0);
    ui.set_update_state("idle".into());
    settle();
    ui.set_ui_zone(2);
    ui.set_ui_index(0);
    // Q/E/C must NOT leave Settings page
    ui.invoke_ui_action("shoulder-left".into());
    ui.invoke_ui_action("shoulder-right".into());
    ui.invoke_ui_action("search".into());
    assert_eq!(ui.get_current_page(), "settings");
    // Step down to bottom of Cat 0 (max index = 9 when idle, since duplicate row 6 was removed)
    for _ in 0..14 {
        ui.invoke_ui_action("down".into());
    }
    assert_eq!(ui.get_ui_index(), 9, "Cat 0 max idle index must be 9 after removing duplicate About row");
    // Scroll back to top and click ‹ button on Master Volume (row 4)
    ui.set_ui_index(0);
    settle();
    // Settings card: gutter=1280/24=53.3, sidebar=248, col-gap=32 -> card x=333.3, w=893.3
    // Flickable inside card: x=353.3, y=64+8+66=138, w=853.3 -> row 4 y=138 + 4*78 = 450, center y=485
    // Stepper right edge = 353.3 + 853.3 - 14 = 1192.6, width=138 -> ‹ center x = 1192.6 - 138 + 17 = 1071.6
    click_at(1072.0, 485.0);
    assert_eq!(*vol_steps.borrow(), vec![-10], "clicking ‹ on Master Volume must decrement by -10");

    // 5) Settings Cat 2: WebDAV ←/→ between Test (2) and Save (3), Restore backup asks confirmation
    let restored = Rc::new(RefCell::new(Vec::new()));
    ui.on_restore_backup({
        let r = restored.clone();
        move |f| r.borrow_mut().push(f.to_string())
    });
    ui.set_settings_category(2);
    ui.set_sync_mode("webdav".into());
    ui.set_sync_backups(ModelRc::new(VecModel::from(vec![SyncBackupItem {
        file_name: "slot-01.bak".into(),
        label: "Backup 1".into(),
        detail: "2026-01-01".into(),
    }])));
    settle();
    ui.set_ui_zone(2);
    ui.set_ui_index(2);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_ui_index(), 3, "right from WebDAV Test moves to Save");
    ui.invoke_ui_action("left".into());
    assert_eq!(ui.get_ui_index(), 2, "left from WebDAV Save returns to Test");
    ui.set_ui_index(6);
    ui.invoke_ui_action("confirm".into());
    assert!(ui.get_confirm_dialog_open());
    assert_eq!(ui.get_confirm_dialog_kind(), "restore-backup");
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    assert_eq!(*restored.borrow(), vec!["slot-01.bak"]);

    // 6) Settings Cat 5: Reset (index 1) asks confirm, unbound keycap click does NOT hijack action "a"
    let key_resets = Rc::new(Cell::new(0u32));
    let key_caps = Rc::new(RefCell::new(Vec::new()));
    ui.on_reset_key_bindings({
        let c = key_resets.clone();
        move || c.set(c.get() + 1)
    });
    ui.on_start_key_capture({
        let v = key_caps.clone();
        move |a| v.borrow_mut().push(a.to_string())
    });
    ui.set_settings_category(5);
    ui.set_controller_mapper_view(1);
    settle();
    ui.set_ui_zone(2);
    ui.set_ui_index(1);
    ui.invoke_ui_action("confirm".into());
    assert!(ui.get_confirm_dialog_open());
    assert_eq!(ui.get_confirm_dialog_kind(), "reset-keys");
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    assert_eq!(key_resets.get(), 1);
    // Click unbound keycap 'Z' in Keys view while capturing_action == "" -> must NOT start capture for "a"
    assert_eq!(ui.get_capturing_action(), "");
    click_at(560.0, 395.0);
    assert!(key_caps.borrow().is_empty(), "clicking unbound keycap outside capture must not hijack action a");

    // 7) Settings Cat 6: Reset display overrides asks confirmation
    let display_resets = Rc::new(Cell::new(0u32));
    ui.on_reset_all_display({
        let c = display_resets.clone();
        move || c.set(c.get() + 1)
    });
    ui.set_settings_category(6);
    settle();
    ui.set_ui_zone(2);
    ui.set_ui_index(1);
    ui.invoke_ui_action("confirm".into());
    assert!(ui.get_confirm_dialog_open());
    assert_eq!(ui.get_confirm_dialog_kind(), "reset-display");
    assert_eq!(display_resets.get(), 0);
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("confirm".into());
    assert_eq!(display_resets.get(), 1);

    // 8) Settings Cat 4: empty BIOS list renders cleanly + right from Open folder (1) moves to Filter (2)
    ui.set_settings_category(4);
    ui.set_settings_show_cores(false);
    ui.set_bios_filter_mode(1);
    ui.set_bios_files(ModelRc::new(VecModel::from(Vec::<BiosFileInfo>::new())));
    settle();
    ui.set_ui_zone(2);
    ui.set_ui_index(1);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_ui_index(), 2);
    assert!(ui.window().take_snapshot().is_ok());
}

#[test]
fn batch4c_responsive_anti_collision_perf_hud_and_psv_sync_fixes() {
    use retrobox_ui::{PerfSample, PlatformCard};
    use slint::platform::PointerEventButton;

    let ui = window();
    let click_at = |x: f32, y: f32| {
        let pos = slint::LogicalPosition::new(x, y);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: pos });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: pos,
            button: PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: pos,
            button: PointerEventButton::Left,
        });
        settle();
    };

    // 1) 760x480 non-macOS (Win/Linux WindowCaptionButtons) English HomePage with 4 platform cards & warning badge:
    //    header tabs & right toolbar do not collide; HomePage Play button stays above "By platform" heading;
    //    platform chevron appears when 4 cards overflow 3-column 760px width.
    ui.window().set_size(slint::LogicalSize::new(760.0, 480.0));
    ui.set_use_mac_traffic_lights(false);
    ui.set_is_english(true);
    ui.set_sync_status("error".into());
    ui.set_clock_text("20:30".into());
    ui.set_recent_games(ModelRc::new(VecModel::from(vec![LibraryGame {
        game_id: "gba-1".into(),
        title: "Metroid Fusion".into(),
        platform: "GBA".into(),
        bios_missing: true,
        save_count: 2,
        ..Default::default()
    }])));
    ui.set_platform_cards(ModelRc::new(VecModel::from(vec![
        PlatformCard { id: "gba".into(), label: "GBA".into(), count: 12, ..Default::default() },
        PlatformCard { id: "nds".into(), label: "NDS".into(), count: 8, ..Default::default() },
        PlatformCard { id: "ps1".into(), label: "PS1".into(), count: 5, ..Default::default() },
        PlatformCard { id: "n64".into(), label: "N64".into(), count: 4, ..Default::default() },
    ])));
    ui.set_current_page("home".into());
    settle();
    snapshot(&ui, "batch4c-home-760-win-en");

    // 2) Settings Cat 5 at 760x480 (Pad + Keys views) renders cleanly without chip overflow
    let bindings_rows: Vec<KeyBindingItem> = retrobox_emulator::keymap::ACTION_DEFAULTS
        .iter()
        .map(|(act, _, def)| KeyBindingItem {
            action: (*act).into(),
            label: (*act).into(),
            key_name: def.to_ascii_uppercase().into(),
            hint: "".into(),
        })
        .collect();
    ui.set_key_bindings(ModelRc::new(VecModel::from(bindings_rows.clone())));
    ui.set_pad_bindings(ModelRc::new(VecModel::from(bindings_rows)));
    ui.set_current_page("settings".into());
    ui.set_settings_category(5);
    ui.set_controller_mapper_view(0);
    settle();
    snapshot(&ui, "batch4c-mapper-pad-760");
    ui.set_controller_mapper_view(1);
    settle();
    snapshot(&ui, "batch4c-mapper-keys-760");

    // 3) PlayingPage at 760x480 with N64 + VirtualPad + PerfHud:
    //    N64 exposes L2 extra trigger (bit 12), PerfHud switches to compact top-center pill without overlapping VirtualPad.
    let v_events = Rc::new(RefCell::new(Vec::<(i32, bool)>::new()));
    ui.on_virtual_input({
        let v = v_events.clone();
        move |bit, down| v.borrow_mut().push((bit, down))
    });
    ui.set_current_page("playing".into());
    ui.set_current_game_title("Super Mario 64".into());
    ui.set_current_game_platform("N64".into());
    ui.set_touch_controls(true);
    ui.set_perf_enabled(true);
    ui.set_perf_fps_value("60.0".into());
    ui.set_perf_render_res("640×480".into());
    ui.set_perf_cpu_text("CPU 18%".into());
    ui.set_perf_history(ModelRc::new(VecModel::from(vec![PerfSample {
        ratio: 0.8,
        interp_ratio: 0.8,
        tone: 1,
    }])));
    ui.set_pause_open(false);
    settle();
    snapshot(&ui, "batch4c-playing-n64-pad-perf-760");
    // L2 button in VirtualPad is at x=102..160, y=56..98 -> click (130, 76) must emit bit 12 down & up
    click_at(130.0, 76.0);
    assert_eq!(
        *v_events.borrow(),
        vec![(12, true), (12, false)],
        "N64 must expose L2 extra trigger on VirtualPad"
    );

    // 4) Pause overlay does NOT bleed top control bar behind scrim
    ui.set_pause_open(true);
    settle();
    let snap = ui.window().take_snapshot().unwrap();
    // Top-left menu pill in PlayingPage top bar would have bright text/border around y=22, x=45 if strip were visible.
    // With strip hidden during pause_open, background is pure black + scrim (low luminance).
    let px = snap.as_slice()[(22 * snap.width() + 45) as usize];
    assert!(
        px.r < 30 && px.g < 35 && px.b < 45,
        "PlayingPage top bar must stay hidden while pause_open (pixel={px:?})"
    );
    ui.set_pause_open(false);

    // 5) 1280x720 non-macOS English top bar with "Sync failed" renders cleanly without clipping
    ui.window().set_size(slint::LogicalSize::new(1280.0, 720.0));
    ui.set_current_page("home".into());
    ui.set_sync_status("error".into());
    settle();
    snapshot(&ui, "batch4c-home-1280-win-en");
}

#[test]
fn batch4d_prompts_card_polish_home_exit_and_i18n_fixes() {
    use retrobox_sync::sync::BackupEntry;
    use slint::platform::PointerEventButton;
    use std::cell::Cell;

    let ui = window();
    let click_at = |x: f32, y: f32| {
        let pos = slint::LogicalPosition::new(x, y);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: pos });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: pos,
            button: PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: pos,
            button: PointerEventButton::Left,
        });
        settle();
    };

    // 1) Home page Esc/B ("back") triggers request_app_exit instead of jumping to library
    let exit_requests = Rc::new(Cell::new(0u32));
    ui.on_request_app_exit({
        let c = exit_requests.clone();
        move || c.set(c.get() + 1)
    });
    ui.set_current_page("home".into());
    settle();
    ui.invoke_ui_action("back".into());
    assert_eq!(exit_requests.get(), 1, "back on Home must request app exit");
    assert_eq!(ui.get_current_page(), "home", "back on Home must stay on home");

    // 2) Empty HomePage supports ←/→ between Scan folder (0) and Open single ROM (1)
    let scanned = Rc::new(Cell::new(0u32));
    let chose_rom = Rc::new(Cell::new(0u32));
    ui.on_scan_library({
        let c = scanned.clone();
        move || c.set(c.get() + 1)
    });
    ui.on_choose_rom({
        let c = chose_rom.clone();
        move || c.set(c.get() + 1)
    });
    ui.set_recent_games(ModelRc::new(VecModel::from(Vec::<LibraryGame>::new())));
    settle();
    ui.set_ui_zone(1);
    ui.set_ui_index(0);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_ui_index(), 1, "right on empty Home moves to Open single ROM");
    ui.invoke_ui_action("confirm".into());
    assert_eq!(chose_rom.get(), 1);
    ui.invoke_ui_action("left".into());
    assert_eq!(ui.get_ui_index(), 0);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(scanned.get(), 1);

    // 3) Clicking a BIOS-missing warning routes directly to BIOS view even when cores_complete == false
    ui.set_cores_complete(false);
    ui.set_recent_games(ModelRc::new(VecModel::from(vec![LibraryGame {
        game_id: "gba-bios-only".into(),
        title: "Metroid Fusion".into(),
        platform: "GBA".into(),
        bios_missing: true,
        core_missing: false,
        save_count: 1,
        ..Default::default()
    }])));
    ui.set_current_page("home".into());
    settle();
    snapshot(&ui, "batch4d-home-bios-warn-clean");
    // Hero warning badge at 1280x720: x = gutter (~53) + 40 = 93, y = header(64) + content(604)*0.592 + 12 ≈ 434
    click_at(120.0, 434.0);
    assert_eq!(ui.get_current_page(), "settings");
    assert_eq!(ui.get_settings_category(), 4);
    assert!(
        !ui.get_settings_show_cores(),
        "BIOS-only warning must open BIOS tab even when another platform core is missing"
    );

    // 4) LibraryPage search bar remains open until explicit Escape/clear (no layout jump on blur)
    ui.set_current_page("library".into());
    ui.set_library_query("".into());
    settle();
    ui.invoke_ui_action("search".into());
    settle();
    assert!(ui.get_search_bar_open());
    assert!(ui.get_text_edit_active());
    ui.invoke_focus_home();
    settle();
    assert!(!ui.get_text_edit_active());
    assert!(
        ui.get_search_bar_open(),
        "blurring empty search bar must keep search_bar_open to avoid click shift"
    );
    ui.invoke_ui_action("back".into());
    settle();
    assert!(!ui.get_search_bar_open(), "pressing back collapses empty search bar");
    assert_eq!(ui.get_current_page(), "library", "collapsing empty search bar stays on library");

    // 5) Global key-prompt-style (PS/Switch) + update badge dots + PSV exit confirm wording render cleanly
    ui.set_key_prompt_style("ps".into());
    ui.set_pad_input(true);
    ui.set_update_state("available".into());
    ui.set_update_latest_version("0.4.0".into());
    ui.set_cores_complete(true);
    ui.set_current_page("library".into());
    settle();
    snapshot(&ui, "batch4d-ps-prompts-library");
    ui.set_current_page("settings".into());
    ui.set_settings_category(0);
    settle();
    snapshot(&ui, "batch4d-update-badge-settings");

    // 6) format_backup_row_with_title maps game_id to human-readable title + localized slot label
    let native_entry = BackupEntry {
        file_name: "psv-1-100.bak".into(),
        game_id: "psv-1".into(),
        slot: retrobox_domain::save::NATIVE_SAVE_SLOT,
        updated_at: 1_700_000_000,
        size_bytes: 4096,
    };
    let zh_row = bindings::format_backup_row_with_title(&native_entry, Some("Persona 4 Golden"), false);
    assert_eq!(zh_row.label, "Persona 4 Golden · 原生存档");
    let en_row = bindings::format_backup_row_with_title(&native_entry, Some("Persona 4 Golden"), true);
    assert_eq!(en_row.label, "Persona 4 Golden · Native save");

    let slot_entry = BackupEntry {
        file_name: "nes-1-0.bak".into(),
        game_id: "nes-1".into(),
        slot: 0,
        updated_at: 1_700_000_000,
        size_bytes: 2048,
    };
    assert_eq!(
        bindings::format_backup_row_with_title(&slot_entry, Some("Super Mario Bros."), false).label,
        "Super Mario Bros. · 槽位 01"
    );
    assert_eq!(
        bindings::format_backup_row_with_title(&slot_entry, None, true).label,
        "nes-1 · Slot 01"
    );

    // 7) PSV ExitConfirmOverlay & HomePage hero render cleanly with native save wording
    ui.set_current_game_title("Persona 4 Golden".into());
    ui.set_current_game_platform("PSV".into());
    ui.set_app_exit_has_game(true);
    ui.set_app_exit_can_save(false);
    ui.set_app_exit_confirm_open(true);
    settle();
    assert!(ui.window().take_snapshot().is_ok());
    ui.set_app_exit_confirm_open(false);
}

#[test]
fn playing_page_preserves_transparent_rounded_corners_and_clears_when_fullscreen() {
    let ui = window();
    let w = 1280u32;
    let h = 720u32;
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    for px in buf.make_mut_slice() {
        *px = slint::Rgba8Pixel {
            r: 220,
            g: 180,
            b: 90,
            a: 255,
        };
    }

    ui.set_current_page("playing".into());
    ui.set_game_frame(slint::Image::from_rgba8(buf));
    ui.set_display_w(w as f32);
    ui.set_display_h(h as f32);
    ui.set_current_game_title("God of War".into());
    ui.set_current_game_platform("PSP".into());
    settle();

    let check_corners =
        |ui: &AppWindow, expect_transparent: bool, expect_bright_game: bool, label: &str| {
            settle();
            let snap = ui.window().take_snapshot().unwrap();
            let slice = snap.as_slice();
            let at = |x: u32, y: u32| slice[(y * w + x) as usize];
            for (cx, cy) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                if expect_transparent {
                    assert_eq!(
                        at(cx, cy).a,
                        0,
                        "{label}: outer corner ({cx}, {cy}) must stay transparent"
                    );
                } else {
                    assert_eq!(
                        at(cx, cy).a,
                        255,
                        "{label}: fullscreen corner ({cx}, {cy}) must be opaque"
                    );
                }
            }
            let mid = at(120, 120);
            assert_eq!(mid.a, 255, "{label}: interior pixel must be opaque");
            if expect_bright_game {
                assert!(mid.r > 50, "{label}: interior game frame must render");
            }
        };

    check_corners(&ui, true, true, "playing-windowed");
    snapshot(&ui, "playing-rounded-corners");
    assert!(ui.get_rounded_window());
    ui.window().set_maximized(true);
    assert!(ui.window().is_maximized());
    assert!(ui.get_rounded_window());
    check_corners(&ui, true, true, "playing-maximized");
    snapshot(&ui, "playing-maximized");
    ui.set_native_frame(true);
    assert!(!ui.get_rounded_window());
    ui.set_native_frame(false);

    ui.set_pause_open(true);
    check_corners(&ui, true, false, "playing-pause-open");
    ui.set_pause_open(false);

    ui.set_gfx_open(true);
    check_corners(&ui, true, false, "playing-gfx-open");
    ui.set_gfx_open(false);

    ui.window().set_fullscreen(true);
    assert!(!ui.get_rounded_window());
    check_corners(&ui, false, true, "playing-fullscreen");
    snapshot(&ui, "playing-fullscreen");
    ui.window().set_fullscreen(false);
    assert!(ui.get_rounded_window());
    check_corners(&ui, true, true, "playing-restored-maximized");
    ui.window().set_maximized(false);
    check_corners(&ui, true, true, "playing-restored-windowed");

    ui.set_current_game_title("Crazy Taxi".into());
    ui.set_current_game_platform("DC".into());
    check_corners(&ui, true, true, "playing-dc-windowed");
}

#[test]
fn gfx_overlay_supports_ps2_internal_and_live_ps2_psv_anisotropy() {
    let ui = window();
    let rt = Rc::new(RefCell::new(Runtime::new_headless(load_platform_core)));
    let dir = env::temp_dir().join(format!("retrobox-gfx-ps2-psv-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir).unwrap();
    let io = ui_io::UiIo::new(&ui, Rc::clone(&rt));
    let _display = graphics::bind(&ui, &io, Rc::clone(&rt), dir.join("display.json"));

    let mut frame = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(320, 240);
    for px in frame.make_mut_slice() {
        *px = slint::Rgba8Pixel { r: 20, g: 40, b: 80, a: 255 };
    }
    ui.set_game_frame(slint::Image::from_rgba8(frame));
    ui.set_display_w(640.0);
    ui.set_display_h(480.0);

    for (plat_id, disp_name, expect_internal) in [
        ("ps2", "PS2", "1× Native · 核心"),
        ("psv", "PSV", "1× (960×544) · 核心"),
    ] {
        {
            let mut r = rt.borrow_mut();
            r.platform = plat_id.into();
            r.active_game_id = Some("game-1".into());
        }
        ui.set_current_game_platform(disp_name.into());
        ui.set_gfx_open(true);
        ui.invoke_graphics(10, 0);
        settle();

        assert_eq!(ui.get_gfx_values().row_count(), 16, "{disp_name} Display must show 16 rows");
        assert_eq!(ui.get_gfx_values().row_data(7).unwrap(), expect_internal);
        assert_eq!(ui.get_gfx_values().row_data(8).unwrap(), "关闭");
        assert_eq!(ui.get_gfx_values().row_data(15).unwrap(), "已继承默认");

        // 行 9 = 各向异性过滤（经 app.slint adjust-graphics 映射至 row 13），切换为 2x 并应用：不弹重开提示
        ui.set_gfx_index(8);
        ui.set_toast("".into());
        ui.invoke_ui_action("right".into());
        settle();
        assert_eq!(ui.get_gfx_values().row_data(8).unwrap(), "2x");
        ui.invoke_graphics(11, 0);
        settle();
        assert!(ui.get_toast().is_empty(), "{disp_name} live AF change must not require reopen");

        // 验证重新打开后已持久化，且行 10..12 仍对应超分/锐化/插帧、调整行 8 才提示重开
        ui.set_gfx_open(true);
        ui.invoke_graphics(10, 0);
        settle();
        assert_eq!(ui.get_gfx_values().row_data(8).unwrap(), "2x");
        ui.set_gfx_index(7);
        ui.invoke_ui_action("right".into());
        settle();
        ui.invoke_graphics(11, 0);
        settle();
        assert!(
            ui.get_toast().contains("重新打开游戏"),
            "{disp_name} internal change should prompt reopen: {:?}",
            ui.get_toast()
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn launch_and_exit_transition_overlay_renders_cleanly_without_cancel() {
    let ui = window();
    let mut sq = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(96, 96);
    for px in sq.make_mut_slice() {
        *px = slint::Rgba8Pixel::new(0x40, 0x90, 0xE0, 0xFF);
    }
    let cover = slint::Image::from_rgba8(sq.clone());
    let bg = slint::Image::from_rgba8(sq);

    // 1) Launch overlay step 1 with archive extraction percentage
    ui.set_transition_mode("launching".into());
    ui.set_transition_step(1);
    ui.set_transition_progress(42);
    ui.set_transition_title("The Legend of Zelda: Breath of the Wild".into());
    ui.set_transition_platform("WIIU".into());
    ui.set_transition_core_name("Cemu".into());
    ui.set_transition_phase("正在解压游戏档案…".into());
    ui.set_transition_detail("00050000-101C9400/content/U-King.rpx".into());
    ui.set_transition_cover(cover.clone());
    ui.set_transition_backdrop(bg.clone());
    ui.set_busy(true);
    settle();
    snapshot(&ui, "launch-overlay-extracting");
    assert_eq!(ui.get_transition_mode(), "launching");
    assert_eq!(ui.get_transition_progress(), 42);

    // 2) Step 2 (core init) & Step 3 (reduce-motion mode)
    ui.set_transition_step(2);
    ui.set_transition_progress(86);
    ui.set_transition_phase("正在初始化 Cemu 核心与着色器…".into());
    settle();
    ui.set_reduce_motion(true);
    ui.set_transition_mode("exiting".into());
    ui.set_transition_step(2);
    ui.set_transition_progress(68);
    ui.set_transition_phase("正在保存游戏进度与 SRAM…".into());
    settle();
    snapshot(&ui, "exit-overlay-saving");
    assert_eq!(ui.get_transition_mode(), "exiting");

    ui.set_transition_mode("".into());
    ui.set_busy(false);
    settle();
}

#[test]
fn square_wiiu_and_psv_icon_covers_render_with_soft_backdrop() {
    let ui = window();
    let mut sq = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(128, 128);
    for (i, px) in sq.make_mut_slice().iter_mut().enumerate() {
        let wave = ((i % 128) * 2) as u8;
        *px = slint::Rgba8Pixel::new(0x20, wave, 0xD8, 0xFF);
    }
    let bg_img = slint::Image::from_rgba8(backdrop(&sq));
    let square_img = slint::Image::from_rgba8(sq);

    let items = vec![
        LibraryGame {
            game_id: "wiiu-botw".into(),
            title: "Zelda: Breath of the Wild".into(),
            platform: "WIIU".into(),
            art_color: slint::Color::from_rgb_u8(0x2A, 0x56, 0x8A),
            cover: square_img.clone(),
            backdrop: bg_img.clone(),
            favorite: true,
            last_played_at: 1_700_000_000,
            has_auto: true,
            save_count: 1,
            bios_missing: false,
            lan_supported: false,
            core_missing: false,
        },
        LibraryGame {
            game_id: "psv-p4g".into(),
            title: "Persona 4 Golden".into(),
            platform: "PSV".into(),
            art_color: slint::Color::from_rgb_u8(0xB8, 0x86, 0x0B),
            cover: square_img,
            backdrop: bg_img,
            favorite: false,
            last_played_at: 0,
            has_auto: false,
            save_count: 0,
            bios_missing: false,
            lan_supported: false,
            core_missing: false,
        },
    ];
    ui.set_recent_games(ModelRc::new(VecModel::from(items.clone())));
    ui.set_library_games(ModelRc::new(VecModel::from(items.clone())));
    ui.set_current_page("home".into());
    settle();
    snapshot(&ui, "home-square-wiiu-psv-covers");

    ui.set_detail(items[0].clone());
    ui.set_detail_open(true);
    settle();
    snapshot(&ui, "detail-square-wiiu-cover");
    ui.set_detail_open(false);
}

#[test]
fn per_core_input_pause_entry_multipads_motion_and_custom_ui_keys_work() {
    use retrobox_emulator::keymap::{core_profile, SCOPE_UI};
    let ui = window();

    // 1) Verify UI scope + per-core bespoke non-inherited key_bindings on ControllerMapper
    let ui_prof = core_profile(SCOPE_UI);
    let ui_rows: Vec<KeyBindingItem> = ui_prof
        .actions
        .iter()
        .map(|s| KeyBindingItem {
            action: s.action.into(),
            label: s.label_zh.into(),
            key_name: s.default_key.to_ascii_uppercase().into(),
            hint: "".into(),
        })
        .collect();
    ui.set_input_platform("ui".into());
    ui.set_input_platform_label("前端界面".into());
    ui.set_key_bindings(ModelRc::new(VecModel::from(ui_rows.clone())));
    ui.set_pad_bindings(ModelRc::new(VecModel::from(ui_rows)));
    ui.set_connected_pads(ModelRc::new(VecModel::from(vec![
        ConnectedPadItem {
            uuid_key: "dualsense#1".into(),
            name: "DualSense Wireless Controller".into(),
            supports_rumble: true,
            assigned_port: 0,
        },
        ConnectedPadItem {
            uuid_key: "xbox#1".into(),
            name: "Xbox Wireless Controller".into(),
            supports_rumble: true,
            assigned_port: 1,
        },
    ])));
    ui.set_port0_device_options(ModelRc::new(VecModel::from(vec![
        PortDeviceOption { id: 1, label: "Wii U GamePad".into() },
        PortDeviceOption { id: 257, label: "Wii U Pro Controller".into() },
    ])));
    ui.set_port0_device_label("Wii U GamePad".into());
    ui.set_scope_supports_motion(true);
    ui.set_settings_category(5);
    ui.set_current_page("settings".into());
    settle();
    snapshot(&ui, "settings-multipad-ui-scope");

    // 2) Verify NES sparse 8-action scope leaves unused pad buttons gracefully dimmed
    let nes_prof = core_profile("nes");
    let nes_rows: Vec<KeyBindingItem> = nes_prof
        .actions
        .iter()
        .map(|s| KeyBindingItem {
            action: s.action.into(),
            label: s.label_zh.into(),
            key_name: s.default_key.to_ascii_uppercase().into(),
            hint: "".into(),
        })
        .collect();
    ui.set_input_platform("nes".into());
    ui.set_input_platform_label("NES".into());
    ui.set_key_bindings(ModelRc::new(VecModel::from(nes_rows.clone())));
    ui.set_pad_bindings(ModelRc::new(VecModel::from(nes_rows)));
    ui.set_scope_supports_motion(false);
    settle();
    assert_eq!(ui.get_key_bindings().row_count(), 8);

    // 3) Verify Pause overlay reaches Controls (menu-index 18) and opens PauseInputModal
    let opened_pause_input = Rc::new(Cell::new(0u32));
    let closed_pause_input = Rc::new(Cell::new(0u32));
    let swapped = Rc::new(Cell::new(0u32));
    let assigned = Rc::new(RefCell::new(Vec::<(String, i32)>::new()));
    let motion_modes = Rc::new(RefCell::new(Vec::<i32>::new()));
    let shakes = Rc::new(Cell::new(0u32));
    let r_tilts = Rc::new(Cell::new(0u32));
    ui.on_open_pause_input({
        let weak = ui.as_weak();
        let c = opened_pause_input.clone();
        move || {
            c.set(c.get() + 1);
            let ui = weak.unwrap();
            ui.set_input_platform("wiiu".into());
            ui.set_input_platform_label("WIIU".into());
            ui.set_scope_supports_motion(true);
            ui.set_pause_input_open(true);
        }
    });
    ui.on_close_pause_input({
        let weak = ui.as_weak();
        let c = closed_pause_input.clone();
        move || {
            c.set(c.get() + 1);
            weak.unwrap().set_pause_input_open(false);
        }
    });
    ui.on_swap_p1_p2({
        let c = swapped.clone();
        move || c.set(c.get() + 1)
    });
    ui.on_assign_pad_port({
        let a = assigned.clone();
        move |u, p| a.borrow_mut().push((u.to_string(), p))
    });
    ui.on_cycle_motion_mode({
        let m = motion_modes.clone();
        move |d| m.borrow_mut().push(d)
    });
    ui.on_trigger_motion_shake({
        let s = shakes.clone();
        move || s.set(s.get() + 1)
    });
    ui.on_toggle_right_stick_tilt({
        let r = r_tilts.clone();
        move || r.set(r.get() + 1)
    });

    ui.set_current_game_platform("WIIU".into());
    ui.set_current_can_save_state(true);
    ui.set_current_page("playing".into());
    ui.set_pause_open(true);
    settle();

    ui.set_menu_index(15);
    ui.invoke_ui_action("right".into());
    assert_eq!(ui.get_menu_index(), 18, "right from Core Options focuses Controls");
    ui.invoke_ui_action("confirm".into());
    settle();
    assert_eq!(opened_pause_input.get(), 1);
    assert!(ui.get_pause_input_open());
    snapshot(&ui, "pause-controls-modal");

    ui.invoke_swap_p1_p2();
    ui.invoke_assign_pad_port("xbox#1".into(), 0);
    ui.invoke_cycle_motion_mode(1);
    ui.invoke_trigger_motion_shake();
    ui.invoke_toggle_right_stick_tilt();
    assert_eq!(swapped.get(), 1);
    assert_eq!(*assigned.borrow(), vec![("xbox#1".to_owned(), 0)]);
    assert_eq!(*motion_modes.borrow(), vec![1]);
    assert_eq!(shakes.get(), 1);
    assert_eq!(r_tilts.get(), 1);

    // Esc / Back while PauseInputModal is open returns directly to Pause Menu
    ui.invoke_ui_action("back".into());
    settle();
    assert_eq!(closed_pause_input.get(), 1);
    assert!(!ui.get_pause_input_open());
    assert!(ui.get_pause_open());

    // 4) Custom UI keyboard navigation keys work dynamically without affecting core layouts
    ui.set_pause_open(false);
    ui.set_current_page("home".into());
    ui.set_ui_key_start("p".into());
    ui.set_drawer_open(false);
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: "p".into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: "p".into() });
    settle();
    assert!(ui.get_drawer_open(), "remapped UI start key ('p') must open menu drawer");
}

#[test]
fn remapped_navigation_repeats_only_direction_actions() {
    let ui = window();
    ui.set_current_page("playing".into());
    ui.set_pause_open(true);
    ui.set_ui_key_right("d".into());
    ui.set_ui_key_a("right".into());
    settle();
    ui.invoke_ui_action("down".into());
    ui.window().dispatch_event(WindowEvent::KeyPressRepeated { text: "d".into() });
    settle();
    assert_eq!(ui.get_slot(), 1);
    ui.window().dispatch_event(WindowEvent::KeyPressRepeated { text: Key::RightArrow.into() });
    settle();
    assert_eq!(ui.get_pending_action(), -1);
    assert!(ui.get_pause_open());
}

#[test]
fn mapper_picker_and_paused_controls_are_navigable_without_mouse() {
    use retrobox_emulator::keymap::{all_scope_ids, scope_actions};
    let ui = window();
    let scopes = all_scope_ids();
    ui.set_input_scopes(ModelRc::new(VecModel::from(
        scopes
            .iter()
            .map(|id| PlatformChip {
                id: (*id).into(),
                label: platforms::display_for(id).into(),
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    )));
    let rows = |pad: bool| {
        ModelRc::new(VecModel::from(
            scope_actions("nes")
                .iter()
                .map(|s| KeyBindingItem {
                    action: s.action.into(),
                    label: s.label_zh.into(),
                    key_name: (if pad { s.default_pad } else { s.default_key })
                        .to_ascii_uppercase()
                        .into(),
                    hint: "".into(),
                })
                .collect::<Vec<_>>(),
        ))
    };
    ui.set_key_bindings(rows(false));
    ui.set_pad_bindings(rows(true));
    ui.set_input_platform_label("NES".into());
    ui.set_input_platform("nes".into());
    ui.set_input_scope_index(1);
    ui.on_select_input_platform({
        let weak = ui.as_weak();
        move |id| weak.unwrap().set_input_platform(id)
    });
    ui.on_start_key_capture({
        let weak = ui.as_weak();
        move |action| weak.unwrap().set_capturing_action(action)
    });
    ui.on_start_pad_capture({
        let weak = ui.as_weak();
        move |action| weak.unwrap().set_capturing_action(action)
    });
    ui.set_current_page("settings".into());
    ui.set_settings_category(5);
    settle();
    ui.set_ui_zone(2);
    ui.set_ui_index(2);
    let nav = |action: &str| {
        ui.invoke_ui_action(action.into());
        settle();
    };
    nav("confirm");
    assert_eq!(ui.get_picker_index(), 1);
    nav("down");
    assert_eq!(ui.get_picker_index(), 6);
    snapshot(&ui, "mapper-picker");
    nav("back");
    assert_eq!(ui.get_input_platform(), "nes");
    nav("confirm");
    nav("right");
    nav("confirm");
    assert_eq!(ui.get_input_platform(), scopes[2]);
    assert_eq!(ui.get_picker_index(), -1);
    ui.set_input_platform("nes".into());
    ui.set_ui_index(7);
    nav("right");
    assert_eq!(ui.get_controller_mapper_view(), 1);
    nav("confirm");
    assert_eq!(ui.get_capturing_action(), "a");
    snapshot(&ui, "mapper-keys");
    ui.set_controller_mapper_view(0);
    settle();
    assert_eq!(ui.get_capturing_action(), "");
    assert_eq!(ui.get_capturing_target(), "");
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(780., 350.),
        delta_x: 0.,
        delta_y: -540.,
    });
    snapshot(&ui, "mapper-table");
    let position = slint::LogicalPosition::new(1140., 444.);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: slint::platform::PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: slint::platform::PointerEventButton::Left,
    });
    settle();
    assert_eq!(ui.get_controller_mapper_view(), 1);
    assert_eq!(ui.get_capturing_action(), "a");
    assert_eq!(ui.get_capturing_target(), "key");
    nav("back");
    ui.set_controller_mapper_view(0);
    ui.window().set_size(slint::PhysicalSize::new(1000, 620));
    ui.set_current_page("playing".into());
    ui.set_pause_open(true);
    settle();
    ui.set_pause_input_open(true);
    settle();
    nav("down");
    nav("down");
    assert_eq!(ui.get_pause_input_index(), 3);
    nav("confirm");
    assert_eq!(ui.get_capturing_action(), "up");
    assert_eq!(ui.get_capturing_target(), "pad");
    snapshot(&ui, "mapper-paused");
    nav("back");
    assert!(ui.get_pause_input_open());
    nav("right");
    nav("confirm");
    assert_eq!(ui.get_capturing_target(), "key");
    nav("back");
    nav("up");
    assert_eq!(ui.get_pause_input_index(), 1);
    nav("confirm");
    assert_eq!(ui.get_confirm_dialog_kind(), "reset-keys");
    assert!(ui.get_confirm_dialog_body().contains("键盘"));
    nav("back");
    assert_eq!(ui.get_input_platform(), "nes");
}

#[test]
fn wiiu_keyboard_moves_and_looks_without_sending_dpad_down() {
    use retrobox_emulator::keymap::scope_actions;
    let ui = window();
    let rt = Rc::new(RefCell::new(Runtime::new_headless(|_| unreachable!())));
    rt.borrow_mut().platform = "wiiu".into();
    ui.on_keyboard_input({
        let rt = rt.clone();
        move |text, pressed| rt.borrow_mut().set_keyboard_key(text.as_str(), pressed)
    });
    ui.set_current_page("playing".into());
    ui.set_current_game_platform("WIIU".into());
    settle();
    let keys: [SharedString; 2] = ["w".into(), Key::DownArrow.into()];
    for text in &keys {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    }
    let port = rt.borrow_mut().input.poll_ports("wiiu")[0];
    assert_eq!((port.buttons, port.ly, port.ry), (0, -32767, 32767));
    for text in keys {
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    }
    assert_eq!(
        rt.borrow_mut().input.poll_ports("wiiu")[0],
        Default::default()
    );
    let rows = |pad: bool| {
        ModelRc::new(VecModel::from(
            scope_actions("wiiu")
                .iter()
                .filter(|s| !pad || !s.default_pad.is_empty())
                .map(|s| KeyBindingItem {
                    action: s.action.into(),
                    label: s.label_zh.into(),
                    key_name: (if pad { s.default_pad } else { s.default_key })
                        .to_ascii_uppercase()
                        .into(),
                    hint: "".into(),
                })
                .collect::<Vec<_>>(),
        ))
    };
    ui.set_key_bindings(rows(false));
    ui.set_pad_bindings(rows(true));
    ui.set_input_platform("wiiu".into());
    ui.set_input_platform_label("Wii U".into());
    ui.set_current_page("settings".into());
    ui.set_settings_category(5);
    ui.set_controller_mapper_view(1);
    settle();
    snapshot(&ui, "wiiu-keyboard");
    let weak = ui.as_weak();
    ui.on_start_key_capture(move |a| weak.unwrap().set_capturing_action(a));
    ui.set_ui_zone(2);
    ui.set_ui_index(3 + 21);
    ui.invoke_ui_action("left".into());
    ui.invoke_ui_action("confirm".into());
    settle();
    assert_eq!(ui.get_capturing_action(), "rs_down");
    assert_eq!(ui.get_capturing_target(), "key");
    assert_eq!(ui.get_controller_mapper_view(), 1);
}

#[test]
fn wiiu_warmup_shows_progress_and_yields_to_pause() {
    let ui = window();
    ui.set_current_page("playing".into());
    ui.set_current_game_platform("WIIU".into());
    ui.set_current_game_title("塞尔达传说 旷野之息".into());
    ui.set_warmup_stage(0);
    assert!(ui.get_warmup_visible());
    snapshot(&ui, "wiiu-waiting");
    ui.set_warmup_stage(2);
    ui.set_warmup_percent(65);
    ui.set_warmup_detail("6500 / 10000    ·    10:32".into());
    snapshot(&ui, "wiiu-warmup");
    ui.set_pause_open(true);
    assert!(!ui.get_warmup_visible());
    ui.set_pause_open(false);
    assert!(ui.get_warmup_visible());
    ui.set_warmup_stage(-1);
    assert!(!ui.get_warmup_visible());
}

#[test]
fn wiiu_mods_loading_blocks_stale_actions_but_allows_back() {
    let ui = window();
    ui.set_wiiu_mods_open(true);
    ui.set_wiiu_mods_loading(true);
    ui.set_wiiu_mods(ModelRc::new(VecModel::from(vec![WiiuModItem {
        id: "test-pack".into(),
        name: "测试包".into(),
        ..Default::default()
    }])));
    let toggles = Rc::new(Cell::new(0));
    let events = toggles.clone();
    ui.on_toggle_wiiu_mod(move |_| events.set(events.get() + 1));
    ui.invoke_ui_action("confirm".into());
    assert_eq!(toggles.get(), 0);
    ui.invoke_ui_action("back".into());
    assert!(!ui.get_wiiu_mods_open());
    ui.set_wiiu_mods_open(true);
    ui.set_wiiu_mods_loading(false);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(toggles.get(), 1);
}

#[test]
fn netplay_drawer_detail_and_room_hud_overlays_cover_host_guest_and_pause_flows() {
    let ui = window();

    // 1) 从快捷菜单第 6 项（索引 5）进入局域网联机大厅
    let join_calls = Rc::new(Cell::new(0));
    let jc = join_calls.clone();
    ui.on_open_netplay_join(move || jc.set(jc.get() + 1));
    ui.invoke_ui_action("menu".into());
    assert!(ui.get_drawer_open());
    for _ in 0..5 {
        ui.invoke_ui_action("down".into());
    }
    assert_eq!(ui.get_ui_index(), 5);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(join_calls.get(), 1);
    assert!(!ui.get_drawer_open());

    // 2) 游戏详情页索引 16 可触发开启房主联机面板
    let detail_calls = Rc::new(Cell::new(0));
    let dc = detail_calls.clone();
    ui.on_open_netplay_for_detail(move || dc.set(dc.get() + 1));
    ui.set_detail(LibraryGame {
        game_id: "nes-test".into(),
        title: "TwinBee 2P".into(),
        lan_supported: true,
        platform: "NES".into(),
        ..Default::default()
    });
    ui.set_detail_open(true);
    ui.set_menu_index(5);
    ui.invoke_ui_action("down".into());
    assert_eq!(ui.get_menu_index(), 16);
    ui.invoke_ui_action("confirm".into());
    assert_eq!(detail_calls.get(), 1);
    assert!(!ui.get_detail_open());

    // 3) NetplayRoomOverlay 支持角色切换、文本输入焦点防误触、SAS 待审展示与座位 render
    ui.set_netplay_open(true);
    ui.set_netplay_role("host".into());
    ui.set_netplay_active(true);
    ui.set_netplay_phase("lobby".into());
    ui.set_netplay_compat_checked(true);
    ui.set_netplay_compat_ok(true);
    ui.set_netplay_seats(ModelRc::new(VecModel::from(vec![
        NetplaySeatInfo {
            seat: 0,
            occupied: true,
            is_host: true,
            display_name: "HostMac".into(),
            input_hint: "Local Keyboard".into(),
            ready: true,
        },
        NetplaySeatInfo {
            seat: 1,
            occupied: true,
            is_host: false,
            display_name: "GuestMac".into(),
            input_hint: "Remote Peer (QUIC)".into(),
            ready: true,
        },
    ])));
    ui.set_netplay_pending_requests(ModelRc::new(VecModel::from(vec![NetplayRequestItem {
        conn_id: 3,
        guest_name: "Visitor".into(),
        sas_code: "314159".into(),
    }])));
    ui.set_netplay_can_ready(true);
    ui.set_netplay_can_start(true);
    settle();
    snapshot(&ui, "netplay-room-host-lobby");

    // 文本输入中按 back/Esc 仅清焦点而不关闭弹窗
    ui.set_text_edit_active(true);
    ui.invoke_ui_action("back".into());
    assert!(ui.get_netplay_open());
    ui.set_text_edit_active(false);
    ui.set_netplay_active(false);
    ui.invoke_ui_action("back".into());
    assert!(!ui.get_netplay_open());

    // 4) 局中 HUD 暂停与失步覆盖层完整渲染
    ui.set_current_page("playing".into());
    ui.set_netplay_in_match(true);
    ui.set_current_can_save_state(false);
    ui.set_netplay_role("host".into());
    ui.set_netplay_phase("paused".into());
    ui.set_netplay_verified_frame(59);
    ui.set_netplay_executed_frame(80);
    settle();
    snapshot(&ui, "netplay-hud-paused");

    ui.set_netplay_phase("desynced".into());
    ui.set_netplay_desynced(true);
    ui.set_netplay_desync_frame(119);
    ui.set_netplay_has_trace(true);
    settle();
    snapshot(&ui, "netplay-hud-desynced");
}

#[test]
fn netplay_guest_path_b_compat_diff_and_in_match_pause_strip_flows() {
    let ui = window();

    // 1) Guest 角色切换（Path A <-> Path B）、单机冲突条与兼容差异摘要渲染
    ui.set_netplay_open(true);
    ui.set_netplay_role("guest".into());
    ui.set_netplay_join_mode("manual".into());
    ui.set_netplay_in_single_player(true);
    ui.set_netplay_game_supported(true);
    ui.set_netplay_game(LibraryGame {
        game_id: "nes-superc".into(),
        title: "Super C (USA)".into(),
        platform: "NES".into(),
        ..Default::default()
    });
    ui.set_netplay_rom_sha_short("a1b2c3d4e5f6".into());
    ui.set_netplay_join_addr_input("192.168.1.44:52345".into());
    ui.set_netplay_join_fp_input("0011:2233:4455:6677".into());
    ui.set_netplay_active(true);
    ui.set_netplay_phase("authenticating".into());
    ui.set_netplay_sas_code("654321".into());
    ui.set_netplay_compat_checked(true);
    ui.set_netplay_compat_ok(false);
    ui.set_netplay_compat_diffs("ROM SHA-256 mismatch · mapper differs".into());
    settle();
    snapshot(&ui, "netplay-room-guest-path-b");

    // 2) Host 审批 Path B 待审连接（通过 / 拒绝回调路由）
    let approved = Rc::new(Cell::new(0i32));
    let rejected = Rc::new(Cell::new(0i32));
    let ap = approved.clone();
    let rj = rejected.clone();
    ui.on_netplay_approve_request(move |cid| ap.set(cid));
    ui.on_netplay_reject_request(move |cid| rj.set(cid));
    ui.invoke_netplay_approve_request(7);
    ui.invoke_netplay_reject_request(9);
    assert_eq!(approved.get(), 7);
    assert_eq!(rejected.get(), 9);

    // 3) 联机局中 Pause 浮层控制条渲染并路由请求全局暂停与开房查看
    ui.set_netplay_open(false);
    ui.set_current_page("playing".into());
    ui.set_netplay_in_match(true);
    ui.set_netplay_role("host".into());
    ui.set_netplay_phase("running".into());
    ui.set_netplay_hud_summary("LAN P1 | RTT 8ms | delay 1f".into());
    ui.set_pause_open(true);
    let sync_pause_calls = Rc::new(Cell::new(0));
    let spc = sync_pause_calls.clone();
    ui.on_netplay_request_pause(move || spc.set(spc.get() + 1));
    let open_room_calls = Rc::new(Cell::new(0));
    let orc = open_room_calls.clone();
    ui.on_netplay_open_room(move || orc.set(orc.get() + 1));
    settle();
    snapshot(&ui, "netplay-in-match-pause-overlay");
    ui.invoke_netplay_request_pause();
    assert_eq!(sync_pause_calls.get(), 1);
    // DetailPauseOverlay clicks "Room Info" -> closes pause-open before triggering netplay-open-room (<= 1 modal layer)
    let pos = slint::LogicalPosition::new(980.0, 570.0);
    let btn = slint::platform::PointerEventButton::Left;
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: pos });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position: pos, button: btn });
    ui.window().dispatch_event(WindowEvent::PointerReleased { position: pos, button: btn });
    settle();
    assert_eq!(open_room_calls.get(), 1);
    assert!(!ui.get_pause_open());
}

#[test]
fn startup_confirm_guard_blocks_initial_confirm_and_disarms_on_navigation() {
    let ui = window();
    assert!(!ui.get_startup_confirm_guard());

    let scan_calls = Rc::new(Cell::new(0usize));
    let sc = scan_calls.clone();
    ui.on_scan_library(move || sc.set(sc.get() + 1));

    ui.set_current_page("home".into());
    ui.set_ui_zone(1);
    ui.set_ui_index(0);
    ui.set_startup_confirm_guard(true);
    settle();

    // 冷启动防误触生效期间，连续 confirm 不会触发扫描文件夹弹窗
    ui.invoke_ui_action("confirm".into());
    ui.invoke_ui_action("confirm".into());
    settle();
    assert_eq!(scan_calls.get(), 0);
    assert!(ui.get_startup_confirm_guard());

    // 任意有效导航操作会解除防误触，随后确认可正常打开扫描
    ui.invoke_ui_action("right".into());
    settle();
    assert!(!ui.get_startup_confirm_guard());

    ui.set_ui_zone(1);
    ui.set_ui_index(0);
    settle();
    ui.invoke_ui_action("confirm".into());
    settle();
    assert_eq!(scan_calls.get(), 1);
}

#[test]
fn netplay_lobby_discovery_and_manual_game_fallback() {
    let ui = window();
    // 1) 主导航新增第 3 页签「联机」（home -> library -> netplay -> favorites）且零弹窗叠加
    let navigated = Rc::new(RefCell::new(Vec::<String>::new()));
    let nav_log = navigated.clone();
    let ui_weak = ui.as_weak();
    ui.on_navigate(move |page| {
        nav_log.borrow_mut().push(page.to_string());
        ui_weak.unwrap().set_current_page(page);
    });
    let enter_calls = Rc::new(Cell::new(0usize));
    let ec = enter_calls.clone();
    ui.on_netplay_enter_tab(move || ec.set(ec.get() + 1));
    ui.set_current_page("library".into());
    ui.invoke_ui_action("shoulder-right".into());
    settle();
    assert_eq!(ui.get_current_page(), "netplay");
    assert!(!ui.get_netplay_open(), "lobby uses inline NetplayPage (0 modal layers)");
    assert!(enter_calls.get() >= 1);
    ui.invoke_ui_action("shoulder-right".into());
    settle();
    assert_eq!(ui.get_current_page(), "favorites");
    ui.invoke_ui_action("shoulder-left".into());
    settle();
    assert_eq!(ui.get_current_page(), "netplay");

    // 2) 联机大厅发现公开房间卡片与一键快速加入路由
    assert!(!ui.get_netplay_public());
    assert!(!ui.get_netplay_game_supported());
    ui.set_netplay_subview("hub".into());
    ui.set_netplay_nearby(ModelRc::new(VecModel::<NetplayRoomCard>::default()));
    settle();
    snapshot(&ui, "lobby-empty");

    let qj = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
    let qj_ref = qj.clone();
    ui.on_netplay_quick_join(move |ep, fp| {
        qj_ref.borrow_mut().push((ep.to_string(), fp.to_string()));
    });
    ui.set_netplay_nearby(ModelRc::new(VecModel::from(vec![
        NetplayRoomCard {
            room_id: "rb-1".into(),
            endpoint: "192.168.1.17:45233".into(),
            host_name: "MacHost".into(),
            game_title: "Super Contra".into(),
            platform: "NES".into(),
            core_label: "FCEUmm".into(),
            fingerprint: "1122:3344:5566:7788:99AA:BBCC:DDEE:FF00:1122:3344:5566:7788:99AA:BBCC:DDEE:FF00".into(),
            fp_short: "1122:3344".into(),
        },
        NetplayRoomCard {
            room_id: "rb-2".into(),
            endpoint: "192.168.1.20:51230".into(),
            host_name: "Xiaomi15".into(),
            game_title: "King of Fighters '97".into(),
            platform: "ARCADE".into(),
            core_label: "FBNeo · kof97".into(),
            fingerprint: String::new().into(),
            fp_short: String::new().into(),
        },
    ])));
    settle();
    snapshot(&ui, "lobby-nearby");

    // 3) 创建房间下钻页：推荐可联机游戏列表 + 单独指定 ROM
    ui.set_netplay_subview("create".into());
    ui.set_netplay_role("host".into());
    ui.set_netplay_public(true);
    ui.set_netplay_recommended(ModelRc::new(VecModel::from(vec![NetplayRecommendGame {
        game_id: "rec-nes-1".into(),
        library_index: 0,
        title: "Contra (USA)".into(),
        platform: "NES".into(),
        badge: "NES".into(),
        core_label: "FCEUmm".into(),
        art_color: slint::Color::from_rgb_u8(42, 68, 102),
        cover: Default::default(),
    }])));
    settle();
    snapshot(&ui, "netplay-create-recommended");

    // 4) 兼容旧浮层（游玩中单层查房 & 客机缺卡补选提示）仍可渲染与切换平台
    ui.set_netplay_open(true);
    ui.set_netplay_role("guest".into());
    ui.set_netplay_active(true);
    ui.set_netplay_phase("checking".into());
    ui.set_netplay_needs_game(true);
    ui.set_netplay_required_platform("SNES".into());
    ui.set_netplay_rom_sha_short("abcdef012345".into());
    snapshot(&ui, "lobby-missing-game");
    ui.set_netplay_active(false);
    ui.set_netplay_needs_game(false);
    ui.set_netplay_phase("idle".into());
    ui.set_netplay_role("host".into());
    ui.set_netplay_public(true);
    ui.set_netplay_rom_sha_short("".into());
    ui.set_netplay_required_platform("".into());
    snapshot(&ui, "lobby-host");
    ui.set_netplay_game_supported(true);
    for platform in ["SNES", "MD", "PCE", "2600", "ARCADE"] {
        ui.set_netplay_game(LibraryGame {
            game_id: "local".into(),
            title: "Two Player Test".into(),
            platform: platform.into(),
            ..Default::default()
        });
        snapshot(&ui, &format!("lobby-host-{platform}"));
        if platform == "ARCADE" {
            for set in ["kof97", "snowbros"] {
                ui.set_netplay_arcade_label(retrobox_domain::netplay::arcade_label(set).into());
                snapshot(&ui, &format!("lobby-host-{set}"));
            }
        }
    }
}

#[test]
fn small_pack_list_reaches_last_row_and_reclaims_space_on_collapse() {
    use slint::platform::PointerEventButton;
    let ui = window();
    ui.window().set_size(slint::PhysicalSize::new(760, 480));
    ui.set_current_game_platform("WIIU".into());
    ui.set_core_options_category("packs".into());
    ui.set_core_options_open(true);
    let rows = |n: usize| ModelRc::new(VecModel::from(
        (0..n).map(|i| CoreOptionItem {
            key: format!("pack-group/{i}").into(),
            desc: format!("▸  分组 {i}").into(),
            info: "2 项设置".into(),
            current_label: "展开".into(),
            ..Default::default()
        }).collect::<Vec<_>>()
    ));
    let hit = Rc::new(RefCell::new(String::new()));
    ui.on_step_core_option({
        let hit = hit.clone();
        move |key, delta| {
            assert_eq!(delta, 0);
            *hit.borrow_mut() = key.to_string();
        }
    });
    let click = |y| {
        let position = slint::LogicalPosition::new(170., y);
        let button = PointerEventButton::Left;
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
    };
    ui.set_core_options(rows(24));
    settle();
    for _ in 1..24 {
        ui.invoke_ui_action("down".into());
        settle();
    }
    snapshot(&ui, "pack-list-bottom");
    click(352.);
    assert_eq!(*hit.borrow(), "pack-group/23");
    ui.set_core_options_index(2);
    ui.set_core_options(rows(3));
    snapshot(&ui, "pack-list-collapsed");
    click(164.);
    assert_eq!(*hit.borrow(), "pack-group/0");
}

#[test]
fn flash_direct_keyboard_passthrough_routes_full_pc_keys_and_strip_toggle() {
    let ui = window();
    let keys = Rc::new(RefCell::new(Vec::<(String, bool)>::new()));
    ui.on_keyboard_input({
        let keys = keys.clone();
        move |k, down| keys.borrow_mut().push((k.to_string(), down))
    });
    let shakes = Rc::new(Cell::new(0u32));
    ui.on_trigger_motion_shake({
        let shakes = shakes.clone();
        move || shakes.set(shakes.get() + 1)
    });
    let kb_toggles = Rc::new(Cell::new(0u32));
    ui.on_toggle_keyboard_passthrough({
        let weak = ui.as_weak();
        let c = kb_toggles.clone();
        move || {
            c.set(c.get() + 1);
            let ui = weak.unwrap();
            ui.set_keyboard_passthrough(!ui.get_keyboard_passthrough());
        }
    });

    ui.set_current_page("playing".into());
    ui.set_current_game_title("Alien Hominid (Flash)".into());
    ui.set_current_game_platform("FLASH".into());
    ui.set_scope_supports_kb_callback(true);
    ui.set_keyboard_passthrough(true);
    ui.set_core_has_motion(true);
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(500.0, 16.0),
    });
    settle();
    snapshot(&ui, "playing-flash-direct-kb-strip");

    let send_key = |k: SharedString| {
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: k.clone() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text: k });
    };
    send_key(Key::Shift.into());
    send_key(Key::Control.into());
    send_key(Key::Alt.into());
    send_key(Key::Delete.into());
    send_key(Key::Home.into());
    send_key(Key::End.into());
    send_key(Key::PageUp.into());
    send_key(Key::PageDown.into());
    send_key(Key::F1.into());
    send_key(Key::F7.into());
    send_key(Key::F12.into());
    settle();

    let pressed: Vec<String> = keys
        .borrow()
        .iter()
        .filter(|(_, down)| *down)
        .map(|(k, _)| k.clone())
        .collect();
    assert_eq!(
        pressed,
        vec![
            "shift", "ctrl", "alt", "delete", "home", "end", "pageup", "pagedown", "f1", "f7",
            "f12"
        ],
        "PlayingPage must forward full PC keys verbatim and skip F7 motion hijack in direct KB mode"
    );
    assert_eq!(
        shakes.get(),
        0,
        "F7 must not hijack Flash keyboard passthrough for motion shake"
    );

    // Toggling Direct KB from playing state updates state cleanly
    ui.invoke_toggle_keyboard_passthrough();
    assert_eq!(kb_toggles.get(), 1);
    assert!(!ui.get_keyboard_passthrough());

    // Narrow playing window hides center title cleanly without overlapping controls
    ui.window().set_size(slint::PhysicalSize::new(760, 480));
    settle();
    snapshot(&ui, "playing-flash-direct-kb-narrow");
}

#[test]
fn ui_defect_fixes_single_layer_modal_occlusion_navigation_and_responsive_layouts() {
    let ui = window();

    // 1) 单层弹框验证：Pause 内联二次确认不叠第二层蒙版，高层 ConfirmDialog 遮蔽底层抽屉
    let white = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        &vec![255u8; 64 * 64 * 4],
        64,
        64,
    );
    ui.set_game_frame(slint::Image::from_rgba8(white));
    ui.set_display_w(1280.0);
    ui.set_display_h(720.0);
    ui.set_current_page("playing".into());
    ui.set_current_game_title("Super Metroid".into());
    ui.set_current_game_platform("SNES".into());
    ui.set_pause_open(true);
    ui.set_pending_action(-1);
    settle();
    let base_snap = ui.window().take_snapshot().unwrap();
    let base_canvas_px = base_snap.as_slice()[360 * 1280 + 400];

    ui.set_pending_action(2);
    settle();
    let confirm_snap = ui.window().take_snapshot().unwrap();
    let confirm_canvas_px = confirm_snap.as_slice()[360 * 1280 + 400];
    assert_eq!(
        base_canvas_px, confirm_canvas_px,
        "Inline pause confirmation drill-down must not paint a nested second scrim or center modal"
    );
    snapshot(&ui, "pause-inline-confirm-drilldown");

    // Higher-priority ConfirmDialog visually occludes DetailPauseOverlay drawer while preserving pause_open
    ui.set_pending_action(-1);
    ui.set_confirm_dialog_title("Reset?".into());
    ui.set_confirm_dialog_body("Reset controls for this core to defaults.\nSecond line details.".into());
    ui.set_confirm_dialog_open(true);
    settle();
    let occluded_snap = ui.window().take_snapshot().unwrap();
    let left_scrim_px = occluded_snap.as_slice()[100 * 1280 + 200];
    let right_drawer_area_px = occluded_snap.as_slice()[100 * 1280 + 1100];
    assert_eq!(
        left_scrim_px, right_drawer_area_px,
        "Lower pause drawer must be completely occluded when ConfirmDialog is open"
    );
    assert!(ui.get_pause_open());
    ui.set_confirm_dialog_open(false);
    ui.set_pause_open(false);
    settle();

    // 2) Favorites 顶部按 Up 应跳至第 3 号页签（Favorites）而非第 2 号（Netplay）
    ui.set_current_page("favorites".into());
    ui.set_library_games(ModelRc::new(VecModel::from(vec![LibraryGame {
        game_id: "fav-1".into(),
        title: "Chrono Trigger".into(),
        platform: "SNES".into(),
        favorite: true,
        ..Default::default()
    }])));
    ui.set_ui_zone(2);
    ui.set_ui_index(0);
    settle();
    ui.invoke_ui_action("up".into());
    settle();
    assert_eq!(ui.get_ui_zone(), 0);
    assert_eq!(
        ui.get_ui_index(),
        3,
        "Up from top row in Favorites must focus tab index 3 (Favorites), not 2 (Netplay)"
    );

    // 3) Netplay 页默认焦点落到顶栏联机页签，create 子视图按 Back 先回 hub 再回首页
    let refreshes = Rc::new(Cell::new(0u32));
    ui.on_netplay_refresh_rooms({
        let r = refreshes.clone();
        move || r.set(r.get() + 1)
    });
    ui.set_current_page("netplay".into());
    settle();
    assert_eq!(ui.get_ui_zone(), 0);
    assert_eq!(ui.get_ui_index(), 2);
    ui.set_netplay_subview("create".into());
    ui.set_netplay_active(false);
    ui.invoke_ui_action("back".into());
    settle();
    assert_eq!(ui.get_current_page(), "netplay");
    assert_eq!(ui.get_netplay_subview(), "hub");
    assert_eq!(refreshes.get(), 1);
    ui.invoke_ui_action("back".into());
    settle();
    assert_eq!(ui.get_current_page(), "home");

    // 4) 默认 ui_key_b == "escape" 时 Backspace 触发返回导航
    ui.set_current_page("library".into());
    settle();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: Key::Backspace.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: Key::Backspace.into() });
    settle();
    assert_eq!(ui.get_current_page(), "home");

    // 5) 窄窗顶栏焦点跳过被隐藏的 Pad 按钮（index 6 在 <1080px 隐藏）
    ui.window().set_size(slint::PhysicalSize::new(900, 560));
    ui.set_current_page("home".into());
    ui.set_ui_zone(0);
    ui.set_ui_index(5);
    settle();
    ui.invoke_ui_action("right".into());
    settle();
    assert_eq!(
        ui.get_ui_index(),
        7,
        "Narrow header right-step from sync pill (5) must skip hidden pad icon (6) to settings (7)"
    );
    ui.invoke_ui_action("left".into());
    settle();
    assert_eq!(
        ui.get_ui_index(),
        5,
        "Narrow header left-step from settings (7) must skip hidden pad icon (6) back to sync (5)"
    );

    // 6) HomePage 多卡片滚动（含左右箭标）与中等/紧凑窗口无碰撞渲染，以及 Flash Mapper 直连提示条
    let recents: Vec<LibraryGame> = (0..6)
        .map(|i| LibraryGame {
            game_id: format!("g-{i}").into(),
            title: format!("Classic Game {i}").into(),
            platform: "SNES".into(),
            art_color: slint::Color::from_rgb_u8(36 + i as u8 * 14, 72, 118),
            ..Default::default()
        })
        .collect();
    ui.set_recent_games(ModelRc::new(VecModel::from(recents)));
    ui.set_platform_cards(ModelRc::new(VecModel::from(vec![
        PlatformCard {
            id: "snes".into(),
            label: "SNES".into(),
            count: 6,
            ..Default::default()
        },
        PlatformCard {
            id: "flash".into(),
            label: "FLASH".into(),
            count: 2,
            ..Default::default()
        },
    ])));
    ui.window().set_size(slint::PhysicalSize::new(1024, 560));
    settle();
    snapshot(&ui, "home-medium-560h-carousel");

    ui.set_current_page("settings".into());
    ui.set_settings_category(5);
    ui.set_input_platform("flash".into());
    ui.set_input_platform_label("Flash".into());
    ui.set_scope_supports_kb_callback(true);
    ui.set_keyboard_passthrough(true);
    let flash_rows: Vec<KeyBindingItem> = retrobox_emulator::keymap::core_profile("flash")
        .actions
        .iter()
        .map(|a| KeyBindingItem {
            action: a.action.into(),
            label: a.label_zh.into(),
            hint: "".into(),
            key_name: a.default_key.to_ascii_uppercase().into(),
        })
        .collect();
    ui.set_key_bindings(ModelRc::new(VecModel::from(flash_rows)));
    ui.set_controller_mapper_view(1);
    ui.window().set_size(slint::PhysicalSize::new(760, 480));
    settle();
    snapshot(&ui, "mapper-flash-direct-kb-760x480");
}

#[test]
fn pairing_category_supports_nic_switching_and_refresh() {
    let ui = window();
    let cycles = Rc::new(RefCell::new(Vec::<i32>::new()));
    let refreshed = Rc::new(Cell::new(0u32));
    ui.on_cycle_pairing_iface({
        let c = Rc::clone(&cycles);
        move |d| c.borrow_mut().push(d)
    });
    ui.on_refresh_pairing_interfaces({
        let r = Rc::clone(&refreshed);
        move || r.set(r.get() + 1)
    });

    ui.set_current_page("settings".into());
    ui.set_settings_category(3);
    settle();
    assert!(refreshed.get() >= 1, "entering settings cat 3 should trigger NIC refresh");

    ui.set_pairing_interfaces(ModelRc::new(VecModel::from(vec![
        SharedString::from("en0 · 192.168.1.24"),
        SharedString::from("en7 · 10.0.0.8"),
        SharedString::from("Loopback · 127.0.0.1"),
    ])));
    ui.set_pairing_iface_index(1);
    settle();
    snapshot(&ui, "settings-pairing-nic");

    // Keyboard stepper row (collapsed index 4)
    ui.set_ui_zone(2);
    ui.set_ui_index(4);
    ui.invoke_ui_action("right".into());
    ui.invoke_ui_action("left".into());
    ui.invoke_ui_action("confirm".into());
    assert_eq!(*cycles.borrow(), vec![1, -1, 1]);

    // Expanded manual_open stepper row (index 7) also steps NIC without breaking 2..=6
    ui.set_manual_open(true);
    ui.set_ui_index(7);
    ui.invoke_ui_action("left".into());
    assert_eq!(*cycles.borrow(), vec![1, -1, 1, -1]);
    snapshot(&ui, "settings-pairing-nic-manual");
}

#[test]
fn pairing_category_lists_paired_devices_selects_and_removes_individually() {
    let ui = window();
    let refreshed = Rc::new(Cell::new(0u32));
    let removed = Rc::new(RefCell::new(Vec::<String>::new()));
    ui.on_refresh_pairing_interfaces(|| {});
    ui.on_refresh_paired_devices({
        let r = Rc::clone(&refreshed);
        move || r.set(r.get() + 1)
    });
    ui.on_remove_paired_device({
        let rem = Rc::clone(&removed);
        move |id| rem.borrow_mut().push(id.to_string())
    });

    ui.set_current_page("settings".into());
    ui.set_settings_category(3);
    settle();
    assert!(refreshed.get() >= 1, "entering pairing settings refreshes paired devices");

    ui.set_paired_devices(ModelRc::new(VecModel::from(vec![
        PairedDeviceItem {
            device_id: "dev-phone-1".into(),
            device_name: "Pixel 9 Pro".into(),
            platform: "Android".into(),
            last_ip: "192.168.1.48".into(),
            role: "peer".into(),
            status_text: "在线 · 4 ms".into(),
            detail_text: "192.168.1.48 · 活跃 刚刚".into(),
            online: true,
            rtt_ms: 4,
        },
        PairedDeviceItem {
            device_id: "dev-mac-2".into(),
            device_name: "Mac mini".into(),
            platform: "macOS".into(),
            last_ip: "192.168.1.19".into(),
            role: "peer".into(),
            status_text: "离线".into(),
            detail_text: "192.168.1.19 · 活跃 2 小时前".into(),
            online: false,
            rtt_ms: -1,
        },
    ])));
    ui.set_selected_paired_device_id("dev-phone-1".into());
    ui.window()
        .dispatch_event(WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(820.0, 460.0),
            delta_x: 0.0,
            delta_y: -300.0,
        });
    settle();
    snapshot(&ui, "settings-pairing-devices");

    ui.invoke_remove_paired_device("dev-phone-1".into());
    assert_eq!(&*removed.borrow(), &["dev-phone-1".to_string()]);
}

#[test]
fn perf_hud_displays_netplay_rtt_ms_and_compact_layout() {
    let ui = window();
    ui.set_current_page("playing".into());
    ui.set_perf_enabled(true);
    ui.set_perf_fps_value("60.0".into());
    ui.set_perf_fps_meta("16.7 ms".into());
    ui.set_perf_render_res("512×448".into());
    ui.set_perf_upscale_res("1920×1080".into());
    ui.set_perf_cpu_text("CPU 8%".into());
    ui.set_perf_renderer_badge("Vulkan".into());
    ui.set_perf_speed_badge("1×".into());
    ui.set_perf_netplay_rtt_ms(14);
    settle();
    snapshot(&ui, "playing-perf-hud-netplay-rtt");

    // Compact small-window / touch layout also includes only `14 ms` badge
    ui.window().set_size(slint::PhysicalSize::new(780, 480));
    settle();
    snapshot(&ui, "playing-perf-hud-compact-rtt");
}

#[test]
fn launch_exit_overlay_and_translucent_card_render_cleanly() {
    let ui = window();
    let mut pix = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(120, 160);
    for (idx, p) in pix.make_mut_slice().iter_mut().enumerate() {
        let y = (idx / 120) as u8;
        let x = (idx % 120) as u8;
        *p = slint::Rgb8Pixel::new(
            40u8.saturating_add(x.saturating_mul(2)).min(245),
            70u8.saturating_add(y).min(230),
            180u8.saturating_sub(y / 2),
        );
    }
    let game = LibraryGame {
        game_id: "gba-aria".into(),
        title: "Castlevania: Aria of Sorrow".into(),
        platform: "GBA".into(),
        cover: slint::Image::from_rgb8(pix),
        art_color: slint::Color::from_rgb_u8(56, 62, 116),
        ..Default::default()
    };
    ui.set_library_games(ModelRc::new(VecModel::from(vec![game.clone()])));
    ui.set_grid_cols(4);
    ui.set_grid_window_rows(ModelRc::new(VecModel::from(vec![LibraryGameRow {
        row_index: 0,
        games: ModelRc::new(VecModel::from(vec![game])),
    }])));
    ui.set_touch_controls(true);
    ui.set_current_page("library".into());
    settle();
    snapshot(&ui, "library-translucent-card-title");

    // Compact short viewport (modeling landscape phone height) with LaunchExitOverlay active
    ui.window().set_size(slint::PhysicalSize::new(800, 380));
    ui.set_transition_title("The Legend of Zelda: Breath of the Wild".into());
    ui.set_transition_platform("WIIU".into());
    ui.set_transition_core_name("Cemu".into());
    ui.set_transition_phase("正在预热着色器".into());
    ui.set_transition_detail("412 / 781".into());
    ui.set_transition_step(1);
    ui.set_transition_progress(52);
    ui.set_transition_mode("warmup".into());
    settle();
    snapshot(&ui, "launch-exit-overlay-compact");

    ui.set_transition_mode("exiting".into());
    ui.set_transition_step(2);
    ui.set_transition_progress(85);
    ui.set_transition_phase("正在安全释放核心与音频…".into());
    ui.set_transition_detail("".into());
    settle();
    snapshot(&ui, "launch-exit-overlay-exiting");
}
