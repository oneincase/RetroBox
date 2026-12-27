fn main() {
    println!("cargo:rerun-if-env-changed=RETROBOX_ANDROID_VERSION_NAME");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // Reject unresolved Skia/NDK symbols at link time, before APK installation.
        println!("cargo:rustc-cdylib-link-arg=-Wl,--no-undefined");
    }
}
