#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(warnings)]

fn main() -> Result<(), slint::PlatformError> {
    retrobox_app::run_desktop()
}
