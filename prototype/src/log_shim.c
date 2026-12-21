/*
 * Libretro 核心日志 shim：GET_LOG_INTERFACE 要求前端提供一个 C 可变参数
 * 函数指针（retro_log_printf_t），Rust 无法定义可变参数 extern 函数，
 * 因此由 build.rs 把本文件编译进二进制。
 */
#include <stdio.h>
#include <stdarg.h>

/* 对应 retro_log_level：0=DEBUG 1=INFO 2=WARN 3=ERROR */
void retrobox_log_shim(unsigned level, const char *fmt, ...)
{
    static const char *names[] = {"DEBUG", "INFO", "WARN", "ERROR"};
    va_list args;
    fprintf(stderr, "[core/%s] ", names[level & 3u]);
    va_start(args, fmt);
    vfprintf(stderr, fmt, args);
    va_end(args);
    fputc('\n', stderr);
}
