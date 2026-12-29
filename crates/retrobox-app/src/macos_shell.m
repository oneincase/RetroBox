// macOS 桌面外壳原生桥接：设置 Dock / Cmd+Tab 图标、支持无边框窗口原生最小化、
// 以及 Metal IOSurface → Slint OpenGL 零拷贝纹理桥接。
#define GL_SILENCE_DEPRECATION
#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <IOSurface/IOSurface.h>
#import <OpenGL/CGLIOSurface.h>
#import <OpenGL/OpenGL.h>
#import <OpenGL/gl3.h>
#import <objc/runtime.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

#define RB_GL_SLOTS 32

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

static void rb_apply_frameless_fullscreen_chrome(NSWindow *win) {
    if (!win) {
        return;
    }
    win.titleVisibility = NSWindowTitleHidden;
    win.titlebarAppearsTransparent = YES;
    NSWindowStyleMask mask = [win styleMask];
    if ((mask & NSWindowStyleMaskTitled) != 0 && (mask & NSWindowStyleMaskFullSizeContentView) == 0) {
        [win setStyleMask:(mask | NSWindowStyleMaskFullSizeContentView)];
    }
    NSButton *closeBtn = [win standardWindowButton:NSWindowCloseButton];
    if (closeBtn) [closeBtn setHidden:YES];
    NSButton *minBtn = [win standardWindowButton:NSWindowMiniaturizeButton];
    if (minBtn) [minBtn setHidden:YES];
    NSButton *zoomBtn = [win standardWindowButton:NSWindowZoomButton];
    if (zoomBtn) [zoomBtn setHidden:YES];
}

static void rb_apply_game_fullscreen_presentation(BOOL inFullscreen) {
    NSApplication *app = [NSApplication sharedApplication];
    if (inFullscreen) {
        [app setPresentationOptions:(NSApplicationPresentationHideDock | NSApplicationPresentationHideMenuBar)];
    } else {
        [app setPresentationOptions:NSApplicationPresentationDefault];
    }
}

@interface RbFullscreenObserver : NSObject
@property (nonatomic, weak) NSWindow *targetWindow;
@end

@implementation RbFullscreenObserver

- (void)handleWillEnterFullScreen:(NSNotification *)note {
    (void)note;
    rb_apply_frameless_fullscreen_chrome(self.targetWindow);
    rb_apply_game_fullscreen_presentation(YES);
}

- (void)handleDidEnterFullScreen:(NSNotification *)note {
    (void)note;
    rb_apply_frameless_fullscreen_chrome(self.targetWindow);
    rb_apply_game_fullscreen_presentation(YES);
}

- (void)handleWillExitFullScreen:(NSNotification *)note {
    (void)note;
    rb_apply_game_fullscreen_presentation(NO);
    rb_apply_frameless_fullscreen_chrome(self.targetWindow);
}

- (void)handleDidExitFullScreen:(NSNotification *)note {
    (void)note;
    rb_apply_game_fullscreen_presentation(NO);
    rb_apply_frameless_fullscreen_chrome(self.targetWindow);
}

- (void)handleAppDidBecomeActive:(NSNotification *)note {
    (void)note;
    NSWindow *win = self.targetWindow;
    if (win && ([win styleMask] & NSWindowStyleMaskFullScreen) != 0) {
        rb_apply_frameless_fullscreen_chrome(win);
        rb_apply_game_fullscreen_presentation(YES);
    }
}

- (void)dealloc {
    [[NSNotificationCenter defaultCenter] removeObserver:self];
}

@end

static const void *kRbFullscreenObserverKey = &kRbFullscreenObserverKey;

void retrobox_macos_configure_frameless_window(void *ns_view_ptr) {
    if (!ns_view_ptr) {
        return;
    }
    NSView *view = (__bridge NSView *)ns_view_ptr;
    NSWindow *win = [view window];
    if (!win) {
        return;
    }
    void (^setup)(void) = ^{
        win.collectionBehavior |= NSWindowCollectionBehaviorFullScreenPrimary;
        if (!objc_getAssociatedObject(win, kRbFullscreenObserverKey)) {
            RbFullscreenObserver *obs = [[RbFullscreenObserver alloc] init];
            obs.targetWindow = win;
            NSNotificationCenter *nc = [NSNotificationCenter defaultCenter];
            [nc addObserver:obs selector:@selector(handleWillEnterFullScreen:) name:NSWindowWillEnterFullScreenNotification object:win];
            [nc addObserver:obs selector:@selector(handleDidEnterFullScreen:) name:NSWindowDidEnterFullScreenNotification object:win];
            [nc addObserver:obs selector:@selector(handleWillExitFullScreen:) name:NSWindowWillExitFullScreenNotification object:win];
            [nc addObserver:obs selector:@selector(handleDidExitFullScreen:) name:NSWindowDidExitFullScreenNotification object:win];
            [nc addObserver:obs selector:@selector(handleAppDidBecomeActive:) name:NSApplicationDidBecomeActiveNotification object:[NSApplication sharedApplication]];
            objc_setAssociatedObject(win, kRbFullscreenObserverKey, obs, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        }
        rb_apply_frameless_fullscreen_chrome(win);
    };
    if ([NSThread isMainThread]) {
        setup();
    } else {
        dispatch_async(dispatch_get_main_queue(), setup);
    }
}

typedef struct {
    bool initialized;
    CGLContextObj ownerCtx;
    GLuint rectTex;
    GLuint readFbo;
    GLuint drawFbo;
    GLuint tex2d[RB_GL_SLOTS];
    uint32_t texW[RB_GL_SLOTS];
    uint32_t texH[RB_GL_SLOTS];
    bool slotVerified[RB_GL_SLOTS];
} RbGlIosurfaceState;

static RbGlIosurfaceState g_gl_state = {0};

bool rb_gl_iosurface_init(void) {
    CGLContextObj cgl = CGLGetCurrentContext();
    if (!cgl) {
        return false;
    }
    if (g_gl_state.initialized && g_gl_state.ownerCtx == cgl) {
        return true;
    }
    if (g_gl_state.initialized && g_gl_state.ownerCtx != cgl) {
        memset(&g_gl_state, 0, sizeof(g_gl_state));
    }

    GLint prevActive = 0;
    GLint prev2d = 0;
    glGetIntegerv(GL_ACTIVE_TEXTURE, &prevActive);
    glActiveTexture(GL_TEXTURE0);
    glGetIntegerv(GL_TEXTURE_BINDING_2D, &prev2d);

    glGenTextures(1, &g_gl_state.rectTex);
    glGenTextures(RB_GL_SLOTS, g_gl_state.tex2d);
    glGenFramebuffers(1, &g_gl_state.readFbo);
    glGenFramebuffers(1, &g_gl_state.drawFbo);

    bool ok = g_gl_state.rectTex != 0 && g_gl_state.readFbo != 0 && g_gl_state.drawFbo != 0;
    for (int i = 0; i < RB_GL_SLOTS; ++i) {
        if (g_gl_state.tex2d[i] == 0) {
            ok = false;
            break;
        }
        glBindTexture(GL_TEXTURE_2D, g_gl_state.tex2d[i]);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_BASE_LEVEL, 0);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAX_LEVEL, 0);
    }

    glBindTexture(GL_TEXTURE_2D, (GLuint)prev2d);
    glActiveTexture((GLenum)prevActive);

    if (!ok) {
        return false;
    }
    g_gl_state.ownerCtx = cgl;
    g_gl_state.initialized = true;
    return true;
}

uint32_t rb_gl_iosurface_tex_id(uint32_t slot) {
    if (!g_gl_state.initialized || slot >= RB_GL_SLOTS) {
        return 0;
    }
    return (uint32_t)g_gl_state.tex2d[slot];
}

bool rb_gl_iosurface_context_ready(void) {
    CGLContextObj cgl = CGLGetCurrentContext();
    return g_gl_state.initialized && cgl != NULL && cgl == g_gl_state.ownerCtx;
}

bool rb_gl_iosurface_blit(uintptr_t io_surface_ptr, uint32_t width, uint32_t height, uint32_t slot) {
    if (!g_gl_state.initialized || io_surface_ptr == 0 || width == 0 || height == 0 || slot >= RB_GL_SLOTS) {
        return false;
    }
    CGLContextObj cgl = CGLGetCurrentContext();
    if (!cgl || cgl != g_gl_state.ownerCtx) {
        return false;
    }
    IOSurfaceRef surf = (IOSurfaceRef)(void *)io_surface_ptr;
    if (IOSurfaceGetWidth(surf) < width || IOSurfaceGetHeight(surf) < height) {
        return false;
    }

    GLint prevReadFbo = 0;
    GLint prevDrawFbo = 0;
    GLint prevActive = 0;
    GLint prev2d = 0;
    GLint prevRect = 0;
    GLboolean prevScissor = glIsEnabled(GL_SCISSOR_TEST);

    glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING, &prevReadFbo);
    glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING, &prevDrawFbo);
    glGetIntegerv(GL_ACTIVE_TEXTURE, &prevActive);
    glActiveTexture(GL_TEXTURE0);
    glGetIntegerv(GL_TEXTURE_BINDING_2D, &prev2d);
    glGetIntegerv(GL_TEXTURE_BINDING_RECTANGLE, &prevRect);

    if (prevScissor) {
        glDisable(GL_SCISSOR_TEST);
    }

    glBindTexture(GL_TEXTURE_RECTANGLE, g_gl_state.rectTex);
    glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    CGLError cglErr = CGLTexImageIOSurface2D(
        cgl,
        GL_TEXTURE_RECTANGLE,
        GL_RGBA8,
        (GLsizei)width,
        (GLsizei)height,
        GL_BGRA,
        GL_UNSIGNED_INT_8_8_8_8_REV,
        surf,
        0
    );

    bool ok = (cglErr == kCGLNoError);
    if (ok) {
        glBindTexture(GL_TEXTURE_2D, g_gl_state.tex2d[slot]);
        bool resized = (g_gl_state.texW[slot] != width || g_gl_state.texH[slot] != height);
        if (resized) {
            glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8,
                (GLsizei)width,
                (GLsizei)height,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                NULL
            );
            g_gl_state.texW[slot] = width;
            g_gl_state.texH[slot] = height;
            g_gl_state.slotVerified[slot] = false;
        }

        glBindFramebuffer(GL_READ_FRAMEBUFFER, g_gl_state.readFbo);
        glFramebufferTexture2D(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_RECTANGLE, g_gl_state.rectTex, 0);
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, g_gl_state.drawFbo);
        glFramebufferTexture2D(GL_DRAW_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, g_gl_state.tex2d[slot], 0);

        // 仅在首次绑定或尺寸变化时校验 FBO 完整性，避免每帧两次 glCheckFramebufferStatus 触发 CGL 驱动刷新。
        if (!g_gl_state.slotVerified[slot]) {
            if (glCheckFramebufferStatus(GL_READ_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE &&
                glCheckFramebufferStatus(GL_DRAW_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE) {
                g_gl_state.slotVerified[slot] = true;
            } else {
                ok = false;
            }
        }
        if (ok) {
            glBlitFramebuffer(
                0, 0, (GLint)width, (GLint)height,
                0, 0, (GLint)width, (GLint)height,
                GL_COLOR_BUFFER_BIT,
                GL_NEAREST
            );
        }
    }

    glBindTexture(GL_TEXTURE_RECTANGLE, (GLuint)prevRect);
    glBindTexture(GL_TEXTURE_2D, (GLuint)prev2d);
    glActiveTexture((GLenum)prevActive);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, (GLuint)prevReadFbo);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, (GLuint)prevDrawFbo);
    if (prevScissor) {
        glEnable(GL_SCISSOR_TEST);
    }
    return ok;
}

void rb_gl_iosurface_teardown(void) {
    if (!g_gl_state.initialized) {
        return;
    }
    CGLContextObj cgl = CGLGetCurrentContext();
    if (cgl && cgl == g_gl_state.ownerCtx) {
        if (g_gl_state.rectTex) glDeleteTextures(1, &g_gl_state.rectTex);
        glDeleteTextures(RB_GL_SLOTS, g_gl_state.tex2d);
        if (g_gl_state.readFbo) glDeleteFramebuffers(1, &g_gl_state.readFbo);
        if (g_gl_state.drawFbo) glDeleteFramebuffers(1, &g_gl_state.drawFbo);
    }
    memset(&g_gl_state, 0, sizeof(g_gl_state));
}

// The OpenGL backing layer presents device RGB. Use the window's actual display,
// including when a user moves the game to an external monitor.
uint32_t rb_window_display(void *view) {
    NSWindow *window = ((__bridge NSView *)view).window;
    return [window.screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
}

// Called only by the profile worker. A one-row image preserves cube ordering.
bool rb_display_cube(uint32_t display, const uint8_t *input, uint8_t *output, size_t count) {
    CGColorSpaceRef dst = CGDisplayCopyColorSpace(display);
    if (!dst) return false;
    CGColorSpaceRef src = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    bool ok = false;
    if (src && CGColorSpaceGetModel(dst) == kCGColorSpaceModelRGB && !CFEqual(src, dst)) {
        CGBitmapInfo flags = (CGBitmapInfo)kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big;
        CGDataProviderRef data = CGDataProviderCreateWithData(NULL, input, 4 * count, NULL);
        CGImageRef img = data ? CGImageCreate(count, 1, 8, 32, count * 4, src, flags, data,
                                               NULL, false, kCGRenderingIntentRelativeColorimetric) : NULL;
        CGContextRef ctx = CGBitmapContextCreate(output, count, 1, 8, count * 4, dst, flags);
        if (img && ctx) {
            CGContextSetRenderingIntent(ctx, kCGRenderingIntentRelativeColorimetric);
            CGContextSetBlendMode(ctx, kCGBlendModeCopy);
            CGContextDrawImage(ctx, CGRectMake(0, 0, count, 1), img);
            ok = true;
        }
        if (ctx) CGContextRelease(ctx);
        if (img) CGImageRelease(img);
        if (data) CGDataProviderRelease(data);
    }
    if (src) CGColorSpaceRelease(src);
    CGColorSpaceRelease(dst);
    return ok;
}
