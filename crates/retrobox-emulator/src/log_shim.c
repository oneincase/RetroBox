/*
 * Libretro 核心日志 shim：GET_LOG_INTERFACE 要求前端提供一个 C 可变参数
 * 函数指针（retro_log_printf_t），Rust 无法定义可变参数 extern 函数，
 * 因此由 build.rs 把本文件编译进二进制。
 */
#include <stdio.h>
#include <stdarg.h>
#include <string.h>
#include <stdlib.h>

/* libretro.rs 的日志回调：用于检测 device lost 等致命日志并置核心失效标记，同时保留 ERROR 日志供界面展示。 */
extern void retrobox_note_core_log(unsigned level, const char *text);

static void sanitize_utf8_in_place(char *s)
{
    unsigned char *p = (unsigned char *)s;
    while (*p != '\0') {
        unsigned char b0 = p[0];
        if (b0 < 0x80u) {
            if (b0 < 0x20u && b0 != '\t' && b0 != '\n') {
                *p = (b0 == '\r') ? ' ' : '?';
            }
            p += 1;
            continue;
        }
        if (b0 >= 0xC2u && b0 <= 0xDFu) {
            unsigned char b1 = p[1];
            if ((b1 & 0xC0u) == 0x80u) {
                p += 2;
                continue;
            }
        } else if (b0 >= 0xE0u && b0 <= 0xEFu) {
            unsigned char b1 = p[1];
            unsigned char b2 = (b1 != '\0') ? p[2] : 0u;
            int valid_b1 = (b0 == 0xE0u) ? (b1 >= 0xA0u && b1 <= 0xBFu)
                         : (b0 == 0xEDu) ? (b1 >= 0x80u && b1 <= 0x9Fu)
                                         : ((b1 & 0xC0u) == 0x80u);
            if (valid_b1 && (b2 & 0xC0u) == 0x80u) {
                p += 3;
                continue;
            }
        } else if (b0 >= 0xF0u && b0 <= 0xF4u) {
            unsigned char b1 = p[1];
            unsigned char b2 = (b1 != '\0') ? p[2] : 0u;
            unsigned char b3 = (b2 != '\0') ? p[3] : 0u;
            int valid_b1 = (b0 == 0xF0u) ? (b1 >= 0x90u && b1 <= 0xBFu)
                         : (b0 == 0xF4u) ? (b1 >= 0x80u && b1 <= 0x8Fu)
                                         : ((b1 & 0xC0u) == 0x80u);
            if (valid_b1 && (b2 & 0xC0u) == 0x80u && (b3 & 0xC0u) == 0x80u) {
                p += 4;
                continue;
            }
        }
        /* 非法或截断字节（常见于老旧汉化卡带 ROM 头的 GBK/Shift-JIS 字符）统一替换为 '?'，避免下游 UTF-8 日志管道断管 */
        *p = '?';
        p += 1;
    }
}

/* 对应 retro_log_level：0=DEBUG 1=INFO 2=WARN 3=ERROR */
void retrobox_log_shim(unsigned level, const char *fmt, ...)
{
    static const char *names[] = {"DEBUG", "INFO", "WARN", "ERROR"};
    char buf[4096];
    va_list args;
    va_start(args, fmt);
    vsnprintf(buf, sizeof(buf), fmt, args);
    va_end(args);
    buf[sizeof(buf) - 1] = '\0';
    sanitize_utf8_in_place(buf);
    /* MAME lists every memory region at each checkpoint. Keep warnings and errors. */
    if (level == 0 && strncmp(buf, "[MAME 2003+]", 12) == 0 &&
        getenv("RETROBOX_NETPLAY_ISOLATED") != NULL) return;
    fprintf(stderr, "[core/%s] %s\n", names[level & 3u], buf);
    retrobox_note_core_log(level, buf);
}
