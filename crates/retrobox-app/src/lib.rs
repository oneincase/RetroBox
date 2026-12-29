#![deny(warnings)]

//! RetroBox 应用组合根与桌面应用入口。
//!
//! 职责（见仓库改造计划）：组装各服务（library / save / sync / emulator /
//! platform / video / ui）并承载桌面 UI 绑定与会话编排（Phase 5 已收口至此）。

pub mod app_context;
mod background;
#[doc(hidden)]
pub mod bindings;
#[doc(hidden)]
pub mod cover_cache;
#[doc(hidden)]
pub mod gl_corner_mask;
#[doc(hidden)]
pub mod graphics;
#[doc(hidden)]
pub mod library_presenter;
#[doc(hidden)]
pub mod macos_shell;
#[doc(hidden)]
mod netplay_lobby;
mod lan_accept;
pub mod netplay_probe;
#[doc(hidden)]
pub mod netplay_qr;
#[doc(hidden)]
pub mod netplay_session;
#[doc(hidden)]
pub mod prefs;
#[doc(hidden)]
pub mod ui_io;
#[doc(hidden)]
pub mod updater;
#[doc(hidden)]
pub mod view_model;
#[doc(hidden)]
pub mod window_shell;

pub use app_context::{AppContext, Engine};

use cover_cache::*;
use library_presenter::*;
use retrobox_domain::platform::{self as platforms, PROFILES};
use retrobox_domain::save::AUTO_SLOT;
use retrobox_emulator::libretro::set_system_directory;
use retrobox_emulator::runtime::{self, Runtime};
use retrobox_library::catalog::{self as library, GameLibrary};
use retrobox_library::metadata::{MetadataQueue, MetadataResult};
use retrobox_platform::bios::{self, BiosReport};
use retrobox_platform::credentials::{self, CredentialStore};
use retrobox_sync::pairing;
use retrobox_sync::sync::SyncStatus;
use retrobox_ui::*;
use retrobox_video::vulkan_frontend;
use slint::{Color, Model, ModelRc, SharedString, VecModel};
use std::{
    cell::RefCell,
    env,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};
use view_model::*;

/// 发生未捕获 panic 时写入诊断摘要到 `<data_dir>/logs/last-panic.log`（保留默认 stderr 输出）。
fn install_panic_log_hook() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let log_dir = app_context::resolve_data_root().join("logs");
            if std::fs::create_dir_all(&log_dir).is_ok() {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let thread = std::thread::current()
                    .name()
                    .unwrap_or("unnamed")
                    .to_owned();
                let entry = format!("[{ts}] thread={thread} {info}\n");
                let _ = std::fs::write(log_dir.join("last-panic.log"), entry.as_bytes());
            }
            prev(info);
        }));
    });
}

/// Windows 未显式设置 `SLINT_BACKEND` 时先探测 `WGL_ARB_create_context`：
/// 默认 3.3 Core 可用则沿用硬件 `femtovg`；若仅支持 4.1 Core 则显式请求 4.1；
/// 若均不可用（如 CrossOver/Wine macOS 驱动或虚拟机/RDP 基础显卡）则回退 `software` 渲染器，
/// 避免延迟到事件循环 `resumed()` 阶段才因 `Cannot create OpenGL context` 失败退出。
fn configure_platform_ui_backend() {
    #[cfg(target_os = "windows")]
    {
        if env::var_os("SLINT_BACKEND").is_some() {
            return;
        }
        if retrobox_video::gl_frontend::probe_modern_wgl_context(true, 3, 3) {
            return;
        }
        let selector = if retrobox_video::gl_frontend::probe_modern_wgl_context(true, 4, 1) {
            eprintln!("[ui] WGL OpenGL 3.3 Core 不可用，改用 OpenGL 4.1 Core");
            slint::BackendSelector::new().require_opengl_with_version(4, 1)
        } else {
            eprintln!("[ui] 现代 WGL OpenGL 上下文不可用，回退到 Slint software 渲染器");
            slint::BackendSelector::new().renderer_name("software".to_owned())
        };
        if let Err(err) = selector.select() {
            eprintln!("[ui] 切换 Slint 回退渲染器失败：{err}");
        }
    }
}

/// 桌面应用完整启动入口（CLI worker/--export-icon-png 拦截、GUI 初始化、服务装配与主循环）。
pub fn run_desktop() -> Result<(), slint::PlatformError> {
    runtime::core_process::raise_nofile_limit();
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(runtime::core_process::FLAG)) {
        let code = match runtime::core_process::worker() {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("core worker: {error}");
                1
            }
        };
        runtime::core_process::exit_worker(code);
    }
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--export-icon-png")) {
        let Some(dest) = env::args_os().nth(2).map(PathBuf::from) else {
            eprintln!("usage: retrobox --export-icon-png <output.png>");
            std::process::exit(2);
        };
        if let Err(err) = macos_shell::export_icon_png(&dest) {
            eprintln!("export icon failed: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--lan-accept")) {
        std::process::exit(lan_accept::run());
    }
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--netplay-probe")) {
        let args: Vec<std::ffi::OsString> = env::args_os().skip(2).collect();
        std::process::exit(netplay_probe::run_cli(&args));
    }
    // Probe the actual desktop backend before opening preferences, sync or save stores.
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--update-ui-probe")) {
        use slint::ComponentHandle;
        if env::args().nth(2).as_deref() != Some(updater::CURRENT_APP_VERSION) {
            std::process::exit(1);
        }
        configure_platform_ui_backend();
        let ui = AppWindow::new()?;
        ui.show()?;
        slint::Timer::single_shot(Duration::from_millis(300), || std::process::exit(42));
        slint::run_event_loop()?;
        std::process::exit(1);
    }
    install_panic_log_hook();
    configure_platform_ui_backend();
    let ui = AppWindow::new()?;
    macos_shell::apply_dock_icon();
    // 后台预探 Vulkan loader / instance / 物理设备：不阻塞首窗口呈现，真正进入游戏前已完成预热。
    let _ = std::thread::Builder::new()
        .name("retrobox-vk-startup-probe".to_owned())
        .spawn(|| {
            let _ = vulkan_frontend::startup_probe();
        });
    bindings::run(ui)
}
