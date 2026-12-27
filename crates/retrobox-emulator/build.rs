fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    compile_log_shim();
    compile_run_guard();
}

/// 通过 `cc` crate 编译 `src/run_guard.cpp` 的 C++ 异常守卫（`retrobox_run_guarded`），
/// 自动适配 MSVC（Windows）、GCC/Clang（Linux/macOS）与对应 C++ 运行时库。
/// 不能就地 `extern` 调核心的 `retro_run`：Citra 的 `vk::DeviceLostError` 是 C++
/// 异常，跨 FFI 未被捕获会直接 terminate 整个进程；必须由 C++ 侧 try/catch。
fn compile_run_guard() {
    println!("cargo:rerun-if-changed=src/run_guard.cpp");
    let mut build = cc::Build::new();
    build.cpp(true).file("src/run_guard.cpp");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // Match Skia and Oboe. The APK does not ship a shared C++ runtime.
        build.cpp_link_stdlib("c++_static");
    }
    if build.get_compiler().is_like_msvc() {
        build.flag("/std:c++17");
    } else {
        build.flag("-std=c++17");
    }
    build.compile("retroboxrunguard");
}

/// 编译 `src/log_shim.c`：`GET_LOG_INTERFACE` 需要提供 C 可变参数函数指针
/// （`retro_log_printf_t`），Rust 无法直接定义。
fn compile_log_shim() {
    println!("cargo:rerun-if-changed=src/log_shim.c");
    cc::Build::new()
        .file("src/log_shim.c")
        .compile("retroboxlog");
}
