#![deny(warnings)]

mod bindings;
mod cover_cache;
mod graphics;
mod library_presenter;
mod macos_shell;
mod prefs;
mod ui_io;
mod view_model;

use cover_cache::*;
use library_presenter::*;
use retrobox_app::{AppContext, Engine};
use retrobox_domain::platform::{self as platforms, PROFILES, SUPPORTED_EXTENSIONS};
use retrobox_domain::save::AUTO_SLOT;
use retrobox_emulator::libretro::set_system_directory;
use retrobox_emulator::runtime::{self, Runtime};
use retrobox_library::catalog::{self as library, GameLibrary};
use retrobox_library::metadata::{MetadataQueue, MetadataResult};
use retrobox_platform::bios::{self, BiosReport};
use retrobox_platform::credentials::{self, CredentialStore};
use retrobox_sync::pairing;
use retrobox_sync::sync::{self, SyncStatus};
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

/// ROM 文件选择对话框（应用交互关切；rfd 不进入运行时 crate，阶段 D/ARC-003）。
fn choose_rom() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Supported ROM", SUPPORTED_EXTENSIONS)
        .pick_file()
}

fn main() -> Result<(), slint::PlatformError> {
    #[cfg(unix)]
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
    let ui = AppWindow::new()?;
    macos_shell::apply_dock_icon();
    // 阶段 1：启动时探测 Vulkan loader / instance / 物理设备并写诊断日志。
    let _vulkan_status = vulkan_frontend::startup_probe();
    // 服务装配（数据目录/BIOS/凭据/引擎/库/元数据队列/运行时）统一由组合根完成。
    let ctx = AppContext::assemble();
    bindings::run(ui, ctx)
}

#[cfg(test)]
mod ui_tests;
