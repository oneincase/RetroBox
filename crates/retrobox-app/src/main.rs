#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(warnings)]

fn main() -> Result<(), slint::PlatformError> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--verify-release-build")) {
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
    retrobox_app::run_desktop()
}
