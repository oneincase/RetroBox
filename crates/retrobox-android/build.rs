fn main() {
    println!("cargo:rerun-if-env-changed=RETROBOX_ANDROID_VERSION_NAME");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // Reject unresolved Skia/NDK symbols at link time, before APK installation.
        println!("cargo:rustc-cdylib-link-arg=-Wl,--no-undefined");
        // 显式锁定 16 KiB ELF LOAD 页对齐，避免 Android 15+ 大页设备回归。
        println!("cargo:rustc-cdylib-link-arg=-Wl,-z,max-page-size=16384");
    }
}
