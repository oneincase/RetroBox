//! 构建脚本：在 macOS 上编译轻量 AppKit 桥接静态库（Dock 图标与无边框窗口原生最小化）。

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" {
        compile_macos_shell();
    }
}

fn compile_macos_shell() {
    use std::env;
    use std::process::Command;

    let src = "src/macos_shell.m";
    println!("cargo:rerun-if-changed={src}");

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR not set");
    let obj = format!("{out_dir}/macos_shell.o");
    let lib = format!("{out_dir}/libretrobox_macos_shell.a");

    let cc = env::var("CC").unwrap_or_else(|_| "clang".to_owned());
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "aarch64".to_owned());
    let default_min = if arch == "aarch64" { "12.0" } else { "10.15" };
    let min_ver = env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| default_min.to_owned());
    let min_flag = format!("-mmacosx-version-min={min_ver}");

    let status = Command::new(&cc)
        .args([
            "-fobjc-arc",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            &min_flag,
            "-c",
            src,
            "-o",
            &obj,
        ])
        .status()
        .expect("run clang for macOS shell bridge");
    if !status.success() {
        panic!("compiling {src} failed");
    }

    let ar = env::var("AR").unwrap_or_else(|_| "ar".to_owned());
    let ar_status = Command::new(&ar)
        .args(["rcs", &lib, &obj])
        .status()
        .expect("run ar for macOS shell bridge");
    if !ar_status.success() {
        panic!("archiving {lib} failed");
    }

    println!("cargo:rustc-link-search=native={out_dir}");
    println!("cargo:rustc-link-lib=static=retrobox_macos_shell");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
