// macOS 桌面外壳原生桥接：设置 Dock / Cmd+Tab 图标、支持无边框窗口原生最小化。
#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#include <stdint.h>
#include <string.h>

void retrobox_macos_set_dock_icon(const uint8_t *rgba_premul, uint32_t width, uint32_t height) {
    if (!rgba_premul || width == 0 || height == 0) {
        return;
    }
    NSBitmapImageRep *rep = [[NSBitmapImageRep alloc]
        initWithBitmapDataPlanes:NULL
                      pixelsWide:(NSInteger)width
                      pixelsHigh:(NSInteger)height
                   bitsPerSample:8
                 samplesPerPixel:4
                        hasAlpha:YES
                        isPlanar:NO
                  colorSpaceName:NSCalibratedRGBColorSpace
                     bytesPerRow:(NSInteger)(width * 4)
                    bitsPerPixel:32];
    if (!rep || ![rep bitmapData]) {
        return;
    }
    memcpy([rep bitmapData], rgba_premul, (size_t)width * (size_t)height * 4u);
    NSImage *image = [[NSImage alloc] initWithSize:NSMakeSize((CGFloat)width, (CGFloat)height)];
    [image addRepresentation:rep];

    void (^apply)(void) = ^{
        [[NSApplication sharedApplication] setApplicationIconImage:image];
    };
    if ([NSThread isMainThread]) {
        apply();
    } else {
        dispatch_async(dispatch_get_main_queue(), apply);
    }
}

void retrobox_macos_minimize_key_window(void) {
    void (^minimize)(void) = ^{
        NSApplication *app = [NSApplication sharedApplication];
        NSWindow *win = [app keyWindow];
        if (!win) {
            win = [[app orderedWindows] firstObject];
        }
        if (!win) {
            return;
        }
        NSWindowStyleMask mask = [win styleMask];
        if ((mask & NSWindowStyleMaskMiniaturizable) == 0) {
            [win setStyleMask:(mask | NSWindowStyleMaskMiniaturizable)];
        }
        [win miniaturize:nil];
    };
    if ([NSThread isMainThread]) {
        minimize();
    } else {
        dispatch_async(dispatch_get_main_queue(), minimize);
    }
}
