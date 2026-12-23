fn main() {
    compile_log_shim();
    compile_run_guard();
}

/// 编译 src/run_guard.cpp 的 C++ 异常守卫（retrobox_run_guarded）。
/// 不能就地 `extern` 调核心的 retro_run：Citra 的 vk::DeviceLostError 是 C++
/// 异常，跨 FFI 未被捕获会直接 terminate 整个进程；必须由 C++ 侧 try/catch。
fn compile_run_guard() {
    use std::env;
    use std::process::Command;

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR not set");
    let obj = format!("{out_dir}/retrobox_run_guard.o");
    let lib = format!("{out_dir}/libretroboxrunguard.a");
    let cxx = env::var("CXX").unwrap_or_else(|_| "c++".to_owned());
    let cc = Command::new(&cxx)
        .args(["-std=c++17", "-O2", "-c", "src/run_guard.cpp", "-o", &obj])
        .status()
        .expect("run c++ for run guard");
    if !cc.success() {
        panic!("compiling run guard failed");
    }
    let ar = Command::new("ar")
        .args(["rcs", &lib, &obj])
        .status()
        .expect("run ar for run guard");
    if !ar.success() {
        panic!("archiving run guard failed");
    }
    println!("cargo:rustc-link-search=native={out_dir}");
    println!("cargo:rustc-link-lib=static=retroboxrunguard");
    // C++ 异常运行时（__cxa_begin_catch / __gxx_personality_v0 …）
    #[cfg(target_os = "macos")]
    println!("cargo:rustc-link-lib=dylib=c++");
    println!("cargo:rerun-if-changed=src/run_guard.cpp");
}

/// 把 src/log_shim.c 编译进二进制：GET_LOG_INTERFACE 需要提供 C 可变参数
/// 函数指针（retro_log_printf_t），Rust 无法定义。libretro.rs 迁入本 crate
/// 后（阶段 C 拆分），该垫片随迁至此，链接指令向下游消费者传播。
/// 交叉编译到 Android 等目标时需要对应平台的 cc/ar（链接阶段才会实际触发）。
fn compile_log_shim() {
    use std::env;
    use std::process::Command;

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR not set");
    let obj = format!("{out_dir}/retrobox_log_shim.o");
    let lib = format!("{out_dir}/libretroboxlog.a");

    let cc = Command::new("cc")
        .args(["-O2", "-c", "src/log_shim.c", "-o", &obj])
        .status()
        .expect("run cc for log shim");
    if !cc.success() {
        panic!("compiling log shim failed");
    }
    let ar = Command::new("ar")
        .args(["rcs", &lib, &obj])
        .status()
        .expect("run ar for log shim");
    if !ar.success() {
        panic!("archiving log shim failed");
    }
    println!("cargo:rustc-link-search=native={out_dir}");
    println!("cargo:rustc-link-lib=static=retroboxlog");
}
