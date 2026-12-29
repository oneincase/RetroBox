#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(warnings)]

fn main() -> Result<(), slint::PlatformError> {
    let mut args = std::env::args_os().skip(1);
    let flag = args.next();
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if flag.as_deref() == Some(std::ffi::OsStr::new("--restore-update")) {
        let (Some(current), Some(recovery), None) = (args.next(), args.next(), args.next()) else {
            eprintln!(
                "usage: retrobox --restore-update ABSOLUTE_INSTALL ABSOLUTE_ROLLBACK_DIRECTORY"
            );
            std::process::exit(2);
        };
        if let Err(error) =
            retrobox_app::updater::restore_update(current.as_ref(), recovery.as_ref())
        {
            eprintln!("Recovery failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if flag.as_deref() == Some(std::ffi::OsStr::new("--migrate-rc1-data")) {
        let (Some(source), Some(destination), None) = (args.next(), args.next(), args.next())
        else {
            eprintln!(
                "usage: retrobox --migrate-rc1-data ABSOLUTE_SOURCE ABSOLUTE_NEW_DESTINATION"
            );
            std::process::exit(2);
        };
        if let Err(error) =
            retrobox_app::updater::migrate_rc1_data(source.as_ref(), destination.as_ref())
        {
            eprintln!("RC1 migration failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if flag.as_deref() == Some(std::ffi::OsStr::new("--verify-release-build")) {
        let version = args.next().unwrap_or_default();
        let key = args.next().unwrap_or_default();
        if !retrobox_app::updater::verify_release_build(
            &version.to_string_lossy(),
            &key.to_string_lossy(),
        ) {
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(windows)]
    if flag.as_deref() != Some(std::ffi::OsStr::new("--update-ui-probe"))
        && std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join(".retrobox-pending-v1")))
            .is_some_and(|marker| marker.try_exists().unwrap_or(true))
    {
        rfd::MessageDialog::new().set_title("RetroBox")
            .set_description("升级中断。请重新运行同一安装包，便携版请使用原更新包的 install-helper.exe recover 恢复。\nUpdate interrupted. Rerun the same installer or use install-helper.exe recover from the portable update.")
            .set_level(rfd::MessageLevel::Error).show();
        std::process::exit(1);
    }
    retrobox_app::run_desktop()
}
