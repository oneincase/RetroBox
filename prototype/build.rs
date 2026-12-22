fn main() {
    slint_build::compile("ui/app.slint").expect("failed to compile Slint UI");
}

// libretro 日志垫片（log_shim.c）已随 libretro.rs 迁至 retrobox-emulator
// 的 build.rs（阶段 C 拆分），链接指令经依赖链向本二进制传播。
