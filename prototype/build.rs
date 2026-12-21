fn main() {
    slint_build::compile("ui/app.slint").expect("failed to compile Slint UI");
    compile_log_shim();
}

/// 把 src/log_shim.c 编译进二进制：GET_LOG_INTERFACE 需要提供 C 可变参数
/// 函数指针（retro_log_printf_t），Rust 无法定义。交叉编译到 Android 等
/// 目标时需要对应平台的 cc/ar（链接阶段才会实际触发）。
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
