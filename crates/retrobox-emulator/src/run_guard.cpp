// 核心 retro_run 的 C++ 异常守卫。
//
// Citra Vulkan 在 GPU device lost 时会从 retro_run 里抛 vk::DeviceLostError；
// 该异常跨过 FFI 边界未被捕获 → std::terminate → SIGABRT，整个 App 闪退
// （2026-12-23《死或生 多重维度》运行约 162s 实测）。Rust 的 catch_unwind
// 抓不到外来 C++ 异常，所以在 C++ 侧 try/catch(...) 后返回 0，由调用方把
// 核心标记为失效并暂停提示，而不是崩掉进程。
//
// 返回 1 = 正常执行完；0 = 捕获到 C++ 异常（核心已不可用）。
extern "C" int retrobox_run_guarded(void (*run)()) {
    try {
        run();
        return 1;
    } catch (...) {
        return 0;
    }
}
