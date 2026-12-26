/*
 * Libretro 核心日志 shim：GET_LOG_INTERFACE 要求前端提供一个 C 可变参数
 * 函数指针（retro_log_printf_t），Rust 无法定义可变参数 extern 函数，
 * 因此由 build.rs 把本文件编译进二进制。
 */
#include <stdio.h>
#include <stdarg.h>

/* libretro.rs 的日志回调：用于检测 device lost 等致命日志并置核心失效标记，同时保留 ERROR 日志供界面展示。 */
extern void retrobox_note_core_log(unsigned level, const char *text);

/* 对应 retro_log_level：0=DEBUG 1=INFO 2=WARN 3=ERROR */
void retrobox_log_shim(unsigned level, const char *fmt, ...)
{
    static const char *names[] = {"DEBUG", "INFO", "WARN", "ERROR"};
    char buf[4096];
    va_list args;
    va_start(args, fmt);
    vsnprintf(buf, sizeof(buf), fmt, args);
    va_end(args);
    fprintf(stderr, "[core/%s] %s\n", names[level & 3u], buf);
    retrobox_note_core_log(level, buf);
}
