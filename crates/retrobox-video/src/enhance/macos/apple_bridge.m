// macOS 画质增强原生桥接：MetalFX Spatial Scaler + 分级金字塔光流插帧 + GPU 复古掩膜 + IOSurface 零拷贝环 + 刷新率/热状态探测。
// 遵循无阻塞设计：所有初始化与命令提交均可在专用增强工作线程安全执行；MetalFX 通过 dlopen 动态加载，
// 并结合 @available 保护，确保在任意 macOS 部署目标下零编译警告与安全降级。

#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <MetalFX/MetalFX.h>
#import <CoreGraphics/CoreGraphics.h>
#import <AppKit/AppKit.h>
#import <IOSurface/IOSurface.h>
#import <objc/message.h>
#import <os/lock.h>
#include <dlfcn.h>
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <stdatomic.h>
#include <time.h>

#define RB_IOSURFACE_SLOTS 16
#define RB_TRACKED_SLOTS 64

typedef struct {
    uintptr_t surf;
    uintptr_t cmdTag;
    CFTypeRef cmdRef;
} RbTrackedSurfaceCmd;

static os_unfair_lock g_rbCmdLock = OS_UNFAIR_LOCK_INIT;
static RbTrackedSurfaceCmd g_rbTrackedCmds[RB_TRACKED_SLOTS];

static bool rb_iosurface_is_busy(uintptr_t surf) {
    if (!surf) return false;
    bool busy = false;
    os_unfair_lock_lock(&g_rbCmdLock);
    for (int i = 0; i < RB_TRACKED_SLOTS; ++i) {
        if (g_rbTrackedCmds[i].surf == surf && g_rbTrackedCmds[i].cmdRef != NULL) {
            busy = true;
            break;
        }
    }
    os_unfair_lock_unlock(&g_rbCmdLock);
    return busy;
}

static void rb_track_iosurface_cmd(uintptr_t surf, id<MTLCommandBuffer> cmd) {
    if (!surf || !cmd) return;
    CFTypeRef retained = CFBridgingRetain(cmd);
    uintptr_t tag = (uintptr_t)(__bridge void *)cmd;
    CFTypeRef replaced = NULL;
    os_unfair_lock_lock(&g_rbCmdLock);
    int freeIdx = -1;
    for (int i = 0; i < RB_TRACKED_SLOTS; ++i) {
        if (g_rbTrackedCmds[i].surf == surf) {
            replaced = g_rbTrackedCmds[i].cmdRef;
            g_rbTrackedCmds[i].cmdTag = tag;
            g_rbTrackedCmds[i].cmdRef = retained;
            freeIdx = -2;
            break;
        }
        if (freeIdx == -1 && g_rbTrackedCmds[i].surf == 0) {
            freeIdx = i;
        }
    }
    if (freeIdx >= 0) {
        g_rbTrackedCmds[freeIdx].surf = surf;
        g_rbTrackedCmds[freeIdx].cmdTag = tag;
        g_rbTrackedCmds[freeIdx].cmdRef = retained;
    } else if (freeIdx == -1) {
        replaced = g_rbTrackedCmds[0].cmdRef;
        g_rbTrackedCmds[0].surf = surf;
        g_rbTrackedCmds[0].cmdTag = tag;
        g_rbTrackedCmds[0].cmdRef = retained;
    }
    os_unfair_lock_unlock(&g_rbCmdLock);
    if (replaced != NULL) {
        id<MTLCommandBuffer> oldCmd = CFBridgingRelease(replaced);
        [oldCmd waitUntilCompleted];
    }
}

static void rb_untrack_iosurface_cmd(uintptr_t surf, uintptr_t tag) {
    if (!surf || !tag) return;
    CFTypeRef toRelease = NULL;
    os_unfair_lock_lock(&g_rbCmdLock);
    for (int i = 0; i < RB_TRACKED_SLOTS; ++i) {
        if (g_rbTrackedCmds[i].surf == surf && g_rbTrackedCmds[i].cmdTag == tag) {
            toRelease = g_rbTrackedCmds[i].cmdRef;
            g_rbTrackedCmds[i].surf = 0;
            g_rbTrackedCmds[i].cmdTag = 0;
            g_rbTrackedCmds[i].cmdRef = NULL;
            break;
        }
    }
    os_unfair_lock_unlock(&g_rbCmdLock);
    if (toRelease != NULL) {
        CFRelease(toRelease);
    }
}

bool rb_macos_iosurface_wait_ready(uintptr_t io_surface_ptr) {
    if (!io_surface_ptr) return true;
    CFTypeRef toWait = NULL;
    os_unfair_lock_lock(&g_rbCmdLock);
    for (int i = 0; i < RB_TRACKED_SLOTS; ++i) {
        if (g_rbTrackedCmds[i].surf == io_surface_ptr) {
            toWait = g_rbTrackedCmds[i].cmdRef;
            g_rbTrackedCmds[i].surf = 0;
            g_rbTrackedCmds[i].cmdTag = 0;
            g_rbTrackedCmds[i].cmdRef = NULL;
            break;
        }
    }
    os_unfair_lock_unlock(&g_rbCmdLock);
    if (toWait != NULL) {
        id<MTLCommandBuffer> cmd = CFBridgingRelease(toWait);
        if (cmd.status < MTLCommandBufferStatusCompleted) {
            [cmd waitUntilCompleted];
        }
        return cmd.status == MTLCommandBufferStatusCompleted;
    }
    return true;
}

static NSString *const kRetroBoxMetalMsl =
@"#include <metal_stdlib>\n"
"using namespace metal;\n"
"\n"
"struct EnhanceParams {\n"
"    uint2 src;\n"
"    uint2 dst;\n"
"    uint mode;\n"
"    uint sharpness;\n"
"    float alpha;\n"
"    uint split_y_px;\n"
"    uint retro_effect;\n"
"    uint retro_strength;\n"
"    uint2 retro_vis;\n"
"    uint2 flow_dims;\n"
"    uint2 pad;\n"
"};\n"
"\n"
"inline float luma3(float3 c) {\n"
"    return dot(c, float3(0.299f, 0.587f, 0.114f));\n"
"}\n"
"\n"
"inline float color_dist3(float3 a, float3 b) {\n"
"    float3 d = fabs(a - b);\n"
"    return max(d.r, max(d.g, d.b));\n"
"}\n"
"\n"
"inline float4 fetch_rgba(texture2d<float, access::read> tex, int2 pos, int min_y, int max_y, uint2 dims) {\n"
"    int2 q = int2(clamp(pos.x, 0, int(dims.x) - 1), clamp(pos.y, min_y, max_y));\n"
"    return tex.read(uint2(q));\n"
"}\n"
"\n"
"inline float3 apply_retro_mask_msl(float3 rgb, uint2 gid, uint2 dst, uint effect, uint strength, uint2 vis) {\n"
"    if (effect == 0u || strength == 0u || vis.x == 0u || vis.y == 0u || dst.x == 0u || dst.y == 0u) {\n"
"        return rgb;\n"
"    }\n"
"    float2 scale = float2(dst) / float2(vis);\n"
"    float a = float(min(strength, 100u)) * 0.01f;\n"
"    if (effect == 4u || effect == 5u) {\n"
"        float3 c = floor(saturate(rgb) * 255.0f + 0.5f);\n"
"        float y = dot(c, float3(299.0f, 587.0f, 114.0f));\n"
"        float3 tint = float3(1.0f, 0.72f, 0.30f) * (y / 1000.0f);\n"
"        if (effect == 4u) {\n"
"            tint = float3(15, 56, 15);\n"
"            if (y >= 191250.0f) tint = float3(155, 188, 15);\n"
"            else if (y >= 127500.0f) tint = float3(139, 172, 15);\n"
"            else if (y >= 63750.0f) tint = float3(48, 98, 48);\n"
"        }\n"
"        return mix(rgb, tint / 255.0f, a);\n"
"    }\n"
"    if (effect == 6u || effect == 7u) {\n"
"        float fade = a * smoothstep(2.0f, 3.0f, min(scale.x, scale.y));\n"
"        uint channel = (gid.x + gid.y % 2u) % 3u;\n"
"        float gap = 0.0f;\n"
"        if (effect == 7u) {\n"
"            channel = ((2u * gid.x + 1u) * vis.x * 3u / (2u * dst.x)) % 3u;\n"
"            float fy = fract((float(gid.y) + 0.5f) * float(vis.y) / float(dst.y));\n"
"            gap = smoothstep(0.65f, 1.0f, fy);\n"
"        }\n"
"        float3 mask = select(float3(0.55f), float3(0.0f), uint3(channel) == uint3(0u, 1u, 2u));\n"
"        return rgb * (1.0f - fade * (mask + 0.35f * gap));\n"
"    }\n"
"    float amount = float(min(strength, 100u)) * 0.01f * smoothstep(1.0f, 2.0f, scale.y);\n"
"    if (amount <= 0.0001f) {\n"
"        return rgb;\n"
"    }\n"
"    float2 uv = (float2(gid) + 0.5f) / float2(dst);\n"
"    float2 xy = uv * float2(vis);\n"
"    if (effect == 1u) {\n"
"        float f = 1.0f - amount * smoothstep(0.48f, 1.0f, fract(xy.y));\n"
"        return rgb * f;\n"
"    } else if (effect == 2u) {\n"
"        float beam = 0.5f + 0.5f * cos(6.2831853f * xy.y);\n"
"        float2 duv = uv - 0.5f;\n"
"        float corner = dot(duv, duv);\n"
"        float3 mask = 0.5f + 0.5f * cos(2.094395f * (float3(float(gid.x)) - float3(0.0f, 1.0f, 2.0f)));\n"
"        return rgb * (1.0f - amount * (0.55f * beam + 0.45f * corner)) * (1.0f - 0.20f * amount * (1.0f - mask));\n"
"    } else if (effect == 3u) {\n"
"        float2 edge = fabs(fract(xy) * 2.0f - 1.0f);\n"
"        float gate = smoothstep(1.5f, 3.0f, min(scale.x, scale.y));\n"
"        float f = 1.0f - amount * smoothstep(0.55f, 1.0f, max(edge.x, edge.y)) * gate;\n"
"        return rgb * f;\n"
"    }\n"
"    return rgb;\n"
"}\n"
"\n"
"inline uint tape_hash(uint n) {\n"
"    uint a = (n ^ (n >> 16u)) * 0x7feb352du;\n"
"    uint b = (a ^ (a >> 15u)) * 0x846ca68bu;\n"
"    return b ^ (b >> 16u);\n"
"}\n"
"kernel void spatial_display(\n"
"    texture2d<float, access::sample> src [[texture(0)]],\n"
"    texture2d<float, access::write> dst [[texture(1)]],\n"
"    constant uint4 *rects [[buffer(2)]],\n"
"    device uchar4 *history [[buffer(1)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]]) {\n"
"    if (any(gid >= p.dst)) return;\n"
"    constexpr sampler linearSampler(coord::normalized, address::clamp_to_edge, filter::linear);\n"
"    float2 uv = (float2(gid) + 0.5f) / float2(p.dst);\n"
"    float a = float(min(p.retro_strength,100u)) * 0.01f;\n"
"    float3 c = src.read(gid).rgb;\n"
"    uint4 rect = uint4(0);\n"
"    for (int i=0;i<3;i++) {\n"
"        if (all(gid>=rects[i].xy) && all(gid<rects[i].zw)) {rect=rects[i]; break;}\n"
"    }\n"
"    if (rect.z==0) {dst.write(float4(c,1.0f),gid); return;}\n"
"    int2 lo=int2(rect.xy), hi=int2(rect.zw)-1;\n"
"    bool behind=any(rect!=rects[0]);\n"
"    float3 result = c;\n"
"    if (p.retro_effect == 13u) {\n"
"        uint seed = tape_hash((p.pad.y / 16667u) ^ ((gid.y/3u)*131u));\n"
"        int shift = int(seed%5u)-2;\n"
"        float grain = (float(tape_hash(seed ^ gid.x ^ (gid.y*719u)) & 255u)-127.5f)*(0.16f/255.0f);\n"
"        float3 tape;\n"
"        for (int k=0;k<3;k++) {\n"
"            int sx=clamp(int(gid.x)+shift+k-1,lo.x,hi.x);\n"
"            if (behind && all(uint2(sx,gid.y)>=rects[0].xy) && all(uint2(sx,gid.y)<rects[0].zw)) sx=gid.x;\n"
"            tape[k]=src.read(uint2(sx,gid.y))[k];\n"
"        }\n"
"        result = mix(c,tape+grain,a);\n"
"    } else if (p.retro_effect==11u || p.retro_effect==12u) {\n"
"        uint index = gid.y*p.dst.x+gid.x;\n"
"        if (p.pad.x>0u) {\n"
"            float3 h=float3(history[index].rgb)/255.0f;\n"
"            float dt=float(p.pad.x-1u)/a;\n"
"            if (p.pad.x==1u) {\n"
"                result=h;\n"
"            } else if (p.retro_effect==11u) {\n"
"                float3 tau=select(float3(48000.0f),float3(92000.0f),c<h);\n"
"                float3 diff=fabs(c-h);\n"
"                result=h+sign(c-h)*min(diff,max(float3(1.0f/255.0f),diff*(1.0f-exp(-dt/tau))));\n"
"            } else {\n"
"                float3 decay=exp(-dt/float3(75000.0f,115000.0f,55000.0f));\n"
"                result=max(c,min(h*decay,h-1.0f/255.0f));\n"
"            }\n"
"        }\n"
"        history[index]=uchar4(uchar3(round(saturate(result)*255.0f)),255);\n"
"    } else if (p.retro_effect == 8u) {\n"
"        float3 glow = 0.0f;\n"
"        for (int j=-1; j<=1; ++j) {\n"
"            for (int i=-1; i<=1; ++i) {\n"
"                uint2 q = uint2(clamp(int2(gid)+int2(i,j), lo, hi));\n"
"                if (behind && all(q>=rects[0].xy) && all(q<rects[0].zw)) q=gid;\n"
"            float3 v = src.read(q).rgb;\n"
"                float weight = float((2-abs(i))*(2-abs(j))) / 16.0f;\n"
"                glow += weight * v * smoothstep(0.45f, 0.9f, luma3(v));\n"
"            }\n"
"        }\n"
"        float gate = smoothstep(1.0f,2.0f,float(p.dst.y)/float(p.retro_vis.y));\n"
"        float scan = gate * smoothstep(0.45f,1.0f,fract(uv.y * float(p.retro_vis.y)));\n"
"        result = c * (1.0f - 0.36f*a*scan) + (1.0f-c)*glow*(0.95f*a);\n"
"    } else if (p.retro_effect == 9u) {\n"
"        float3 chroma = 0.0f;\n"
"        for (int i=-2; i<=2; ++i) {\n"
"            uint2 q = uint2(clamp(int(gid.x)+i, lo.x, hi.x), gid.y);\n"
"            if (behind && all(q>=rects[0].xy) && all(q<rects[0].zw)) q=gid;\n"
"            float3 v = src.read(q).rgb;\n"
"            float weight = float(3-int(abs(i))-min(i,0)) / 12.0f;\n"
"            chroma += weight * (v-luma3(v));\n"
"        }\n"
"        result = mix(c, luma3(c)+chroma, a);\n"
"    } else {\n"
"        float2 extent=float2(rect.zw-rect.xy);\n"
"        float2 q = (float2(gid-rect.xy)+0.5f)/extent*2.0f-1.0f;\n"
"        float r2 = dot(q,q);\n"
"        float2 warped = 0.5f + q*(0.5f+0.045f*a*r2);\n"
"        float2 xy=clamp(float2(rect.xy)+warped*extent,float2(lo)+0.5f,float2(hi)+0.5f);\n"
"        if (behind && all(xy>float2(rects[0].xy)-0.5f) && all(xy<float2(rects[0].zw)+0.5f)) xy=float2(gid)+0.5f;\n"
"        result = any(warped < 0.0f) || any(warped > 1.0f) ? float3(0.0f)\n"
"            : src.sample(linearSampler,xy/float2(p.dst)).rgb*(1.0f-0.2f*a*r2);\n"
"    }\n"
"    dst.write(float4(result,1.0f),gid);\n"
"}\n"
"kernel void baseline_scale_sr(\n"
"    texture2d<float, access::sample> in_tex [[texture(0)]],\n"
"    texture2d<float, access::write> out_tex [[texture(1)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.dst.x || gid.y >= p.dst.y) return;\n"
"    constexpr sampler lin(coord::normalized, address::clamp_to_edge, filter::linear);\n"
"    float2 uv = (float2(gid) + 0.5f) / float2(p.dst);\n"
"    float3 c = in_tex.sample(lin, uv).rgb;\n"
"    c = apply_retro_mask_msl(c, gid, p.dst, p.retro_effect, p.retro_strength, p.retro_vis);\n"
"    out_tex.write(float4(clamp(c, 0.0f, 1.0f), 1.0f), gid);\n"
"}\n"
"\n"
"kernel void pixel_art_sr(\n"
"    texture2d<float, access::read> in_tex [[texture(0)]],\n"
"    texture2d<float, access::write> out_tex [[texture(1)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.dst.x || gid.y >= p.dst.y) return;\n"
"    float2 uv = (float2(gid) + 0.5f) / float2(p.dst);\n"
"    float2 xy = uv * float2(p.src);\n"
"    int2 ip = int2(floor(xy));\n"
"    float2 f = fract(xy);\n"
"    int max_y = int(p.src.y) - 1;\n"
"\n"
"    float3 c = fetch_rgba(in_tex, ip, 0, max_y, p.src).rgb;\n"
"    float3 n = fetch_rgba(in_tex, ip + int2(0, -1), 0, max_y, p.src).rgb;\n"
"    float3 s = fetch_rgba(in_tex, ip + int2(0, 1), 0, max_y, p.src).rgb;\n"
"    float3 w = fetch_rgba(in_tex, ip + int2(-1, 0), 0, max_y, p.src).rgb;\n"
"    float3 e = fetch_rgba(in_tex, ip + int2(1, 0), 0, max_y, p.src).rgb;\n"
"\n"
"    float3 out = c;\n"
"    if (p.dst.x > p.src.x || p.dst.y > p.src.y) {\n"
"        const float same_eps = 0.08f;\n"
"        const float diff_eps = 0.12f;\n"
"        bool ns_diff = color_dist3(n, s) > diff_eps;\n"
"        bool we_diff = color_dist3(w, e) > diff_eps;\n"
"        if (ns_diff && we_diff) {\n"
"            if (f.x < 0.5f && f.y < 0.5f && color_dist3(n, w) < same_eps && color_dist3(n, c) > diff_eps) {\n"
"                out = mix(c, (n + w) * 0.5f, clamp((1.0f - (f.x + f.y)) * 0.5f, 0.0f, 0.5f));\n"
"            } else if (f.x >= 0.5f && f.y < 0.5f && color_dist3(n, e) < same_eps && color_dist3(n, c) > diff_eps) {\n"
"                out = mix(c, (n + e) * 0.5f, clamp(((f.x - 0.5f) + (0.5f - f.y)) * 0.5f, 0.0f, 0.5f));\n"
"            } else if (f.x < 0.5f && f.y >= 0.5f && color_dist3(s, w) < same_eps && color_dist3(s, c) > diff_eps) {\n"
"                out = mix(c, (s + w) * 0.5f, clamp(((0.5f - f.x) + (f.y - 0.5f)) * 0.5f, 0.0f, 0.5f));\n"
"            } else if (f.x >= 0.5f && f.y >= 0.5f && color_dist3(s, e) < same_eps && color_dist3(s, c) > diff_eps) {\n"
"                out = mix(c, (s + e) * 0.5f, clamp(((f.x - 0.5f) + (f.y - 0.5f)) * 0.5f, 0.0f, 0.5f));\n"
"            }\n"
"        }\n"
"    }\n"
"\n"
"    float sharp = float(p.sharpness) * 0.0042f;\n"
"    if (sharp > 0.001f) {\n"
"        float3 mn = min(out, min(min(n, s), min(w, e)));\n"
"        float3 mx = max(out, max(max(n, s), max(w, e)));\n"
"        float3 blur = (n + s + w + e) * 0.25f;\n"
"        out = clamp(out + (out - blur) * sharp, mn, mx);\n"
"    }\n"
"    out = apply_retro_mask_msl(out, gid, p.dst, p.retro_effect, p.retro_strength, p.retro_vis);\n"
"    out_tex.write(float4(clamp(out, 0.0f, 1.0f), 1.0f), gid);\n"
"}\n"
"\n"
"kernel void easu_spatial_sr(\n"
"    texture2d<float, access::read> in_tex [[texture(0)]],\n"
"    texture2d<float, access::write> out_tex [[texture(1)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.dst.x || gid.y >= p.dst.y) return;\n"
"    float2 uv = (float2(gid) + 0.5f) / float2(p.dst);\n"
"    float2 xy = uv * float2(p.src);\n"
"    int max_y = int(p.src.y) - 1;\n"
"    float3 out;\n"
"\n"
"    // 缩小场景使用 3x3 盒状超采样抗混叠，避免高内渲染倍率缩小至小窗口时闪烁。\n"
"    if (p.dst.x < p.src.x || p.dst.y < p.src.y) {\n"
"        float2 footprint = float2(p.src) / float2(p.dst);\n"
"        float3 sum = float3(0.0f);\n"
"        float wsum = 0.0f;\n"
"        for (int sy = -1; sy <= 1; ++sy) {\n"
"            for (int sx = -1; sx <= 1; ++sx) {\n"
"                int2 sp = int2(floor(xy + float2(sx, sy) * (footprint * 0.35f)));\n"
"                sum += fetch_rgba(in_tex, sp, 0, max_y, p.src).rgb;\n"
"                wsum += 1.0f;\n"
"            }\n"
"        }\n"
"        out = sum / wsum;\n"
"    } else {\n"
"        int2 base = int2(floor(xy - 0.5f));\n"
"        float2 f = fract(xy - 0.5f);\n"
"        float3 c00 = fetch_rgba(in_tex, base, 0, max_y, p.src).rgb;\n"
"        float3 c10 = fetch_rgba(in_tex, base + int2(1, 0), 0, max_y, p.src).rgb;\n"
"        float3 c01 = fetch_rgba(in_tex, base + int2(0, 1), 0, max_y, p.src).rgb;\n"
"        float3 c11 = fetch_rgba(in_tex, base + int2(1, 1), 0, max_y, p.src).rgb;\n"
"        float3 min4 = min(min(c00, c10), min(c01, c11));\n"
"        float3 max4 = max(max(c00, c10), max(c01, c11));\n"
"\n"
"        float gx = (luma3(c10) - luma3(c00)) + (luma3(c11) - luma3(c01));\n"
"        float gy = (luma3(c01) - luma3(c00)) + (luma3(c11) - luma3(c10));\n"
"        float glen = sqrt(gx * gx + gy * gy) + 1e-4f;\n"
"        float2 dir = float2(-gy / glen, gx / glen);\n"
"        float2 perp_dir = float2(-dir.y, dir.x);\n"
"        float stretch = 1.0f + clamp(glen * 1.8f, 0.0f, 1.0f) * (p.mode == 3u ? 0.85f : 0.65f);\n"
"\n"
"        float3 acc = float3(0.0f);\n"
"        float wsum = 0.0f;\n"
"        for (int oy = -1; oy <= 2; ++oy) {\n"
"            for (int ox = -1; ox <= 2; ++ox) {\n"
"                if ((ox == -1 || ox == 2) && (oy == -1 || oy == 2) && p.mode != 3u) continue;\n"
"                float2 dp = float2(float(ox) - f.x, float(oy) - f.y);\n"
"                float proj = dot(dp, dir) / stretch;\n"
"                float perp = dot(dp, perp_dir) * stretch;\n"
"                float w = max(0.0f, 1.0f - (proj * proj + perp * perp) * 0.42f);\n"
"                float wt = w * w;\n"
"                acc += fetch_rgba(in_tex, base + int2(ox, oy), 0, max_y, p.src).rgb * wt;\n"
"                wsum += wt;\n"
"            }\n"
"        }\n"
"        out = clamp(acc / max(wsum, 1e-5f), min4, max4);\n"
"    }\n"
"\n"
"    float sharp = float(p.sharpness) * (p.mode == 3u ? 0.0105f : 0.0085f);\n"
"    if (sharp > 0.001f) {\n"
"        int2 ip = int2(floor(xy));\n"
"        float3 n = fetch_rgba(in_tex, ip + int2(0, -1), 0, max_y, p.src).rgb;\n"
"        float3 s = fetch_rgba(in_tex, ip + int2(0, 1), 0, max_y, p.src).rgb;\n"
"        float3 w = fetch_rgba(in_tex, ip + int2(-1, 0), 0, max_y, p.src).rgb;\n"
"        float3 e = fetch_rgba(in_tex, ip + int2(1, 0), 0, max_y, p.src).rgb;\n"
"        float3 mn = min(out, min(min(n, s), min(w, e)));\n"
"        float3 mx = max(out, max(max(n, s), max(w, e)));\n"
"        float3 blur = (n + s + w + e) * 0.25f;\n"
"        out = clamp(out + (out - blur) * sharp, mn, mx);\n"
"    }\n"
"    out = apply_retro_mask_msl(out, gid, p.dst, p.retro_effect, p.retro_strength, p.retro_vis);\n"
"    out_tex.write(float4(clamp(out, 0.0f, 1.0f), 1.0f), gid);\n"
"}\n"
"\n"
"kernel void rcas_and_retro(\n"
"    texture2d<float, access::read> in_tex [[texture(0)]],\n"
"    texture2d<float, access::write> out_tex [[texture(1)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.dst.x || gid.y >= p.dst.y) return;\n"
"    int2 ip = int2(gid);\n"
"    int max_y = int(p.dst.y) - 1;\n"
"    float3 c = fetch_rgba(in_tex, ip, 0, max_y, p.dst).rgb;\n"
"    float sharp = float(p.sharpness) * (p.mode == 3u ? 0.0105f : 0.0085f);\n"
"    if (sharp > 0.001f) {\n"
"        float3 n = fetch_rgba(in_tex, ip + int2(0, -1), 0, max_y, p.dst).rgb;\n"
"        float3 s = fetch_rgba(in_tex, ip + int2(0, 1), 0, max_y, p.dst).rgb;\n"
"        float3 w = fetch_rgba(in_tex, ip + int2(-1, 0), 0, max_y, p.dst).rgb;\n"
"        float3 e = fetch_rgba(in_tex, ip + int2(1, 0), 0, max_y, p.dst).rgb;\n"
"        float3 mn = min(c, min(min(n, s), min(w, e)));\n"
"        float3 mx = max(c, max(max(n, s), max(w, e)));\n"
"        float3 blur = (n + s + w + e) * 0.25f;\n"
"        c = clamp(c + (c - blur) * sharp, mn, mx);\n"
"    }\n"
"    c = apply_retro_mask_msl(c, gid, p.dst, p.retro_effect, p.retro_strength, p.retro_vis);\n"
"    out_tex.write(float4(clamp(c, 0.0f, 1.0f), 1.0f), gid);\n"
"}\n"
"\n"
"inline float opp_chroma3(float3 c) {\n"
"    return 0.5f * (c.r - c.b) + 0.25f * (c.g - 0.5f * (c.r + c.b));\n"
"}\n"
"\n"
"inline float4 sample_lc(texture2d<float, access::sample> tex, float2 uv, float min_v, float max_v) {\n"
"    constexpr sampler lin(coord::normalized, address::clamp_to_edge, filter::linear);\n"
"    float2 q = float2(clamp(uv.x, 0.0f, 1.0f), clamp(uv.y, min_v, max_v));\n"
"    return tex.sample(lin, q);\n"
"}\n"
"\n"
"inline float lc_sad_3x3(\n"
"    texture2d<float, access::sample> tex,\n"
"    float2 uv,\n"
"    float2 v_texel,\n"
"    float2 inv_dst,\n"
"    float min_v,\n"
"    float max_v)\n"
"{\n"
"    float2 p_center = uv - 0.5f * v_texel * inv_dst;\n"
"    float2 c_center = uv + 0.5f * v_texel * inv_dst;\n"
"    float sad = 0.0f;\n"
"    for (int sy = -1; sy <= 1; ++sy) {\n"
"        for (int sx = -1; sx <= 1; ++sx) {\n"
"            float2 off = float2(float(sx), float(sy)) * inv_dst;\n"
"            float4 a = sample_lc(tex, p_center + off, min_v, max_v);\n"
"            float4 b = sample_lc(tex, c_center + off, min_v, max_v);\n"
"            sad += fabs(a.x - b.y) + 0.5f * fabs(a.z - b.w);\n"
"        }\n"
"    }\n"
"    return sad;\n"
"}\n"
"\n"
"kernel void fi_downsample_luma(\n"
"    texture2d<float, access::sample> prev_tex [[texture(0)]],\n"
"    texture2d<float, access::sample> curr_tex [[texture(1)]],\n"
"    texture2d<float, access::write> luma_out [[texture(2)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.dst.x || gid.y >= p.dst.y) return;\n"
"    constexpr sampler lin(coord::normalized, address::clamp_to_edge, filter::linear);\n"
"    float2 inv = 1.0f / float2(p.dst);\n"
"    float2 uv = (float2(gid) + 0.5f) * inv;\n"
"    float2 d = 0.25f * inv;\n"
"    float3 p0 = prev_tex.sample(lin, uv + float2(-d.x, -d.y)).rgb;\n"
"    float3 p1 = prev_tex.sample(lin, uv + float2( d.x, -d.y)).rgb;\n"
"    float3 p2 = prev_tex.sample(lin, uv + float2(-d.x,  d.y)).rgb;\n"
"    float3 p3 = prev_tex.sample(lin, uv + float2( d.x,  d.y)).rgb;\n"
"    float3 pavg = 0.25f * (p0 + p1 + p2 + p3);\n"
"    float3 c0 = curr_tex.sample(lin, uv + float2(-d.x, -d.y)).rgb;\n"
"    float3 c1 = curr_tex.sample(lin, uv + float2( d.x, -d.y)).rgb;\n"
"    float3 c2 = curr_tex.sample(lin, uv + float2(-d.x,  d.y)).rgb;\n"
"    float3 c3 = curr_tex.sample(lin, uv + float2( d.x,  d.y)).rgb;\n"
"    float3 cavg = 0.25f * (c0 + c1 + c2 + c3);\n"
"    luma_out.write(float4(luma3(pavg), luma3(cavg), opp_chroma3(pavg), opp_chroma3(cavg)), gid);\n"
"}\n"
"\n"
"kernel void fi_downsample_mip(\n"
"    texture2d<float, access::sample> src_luma [[texture(0)]],\n"
"    texture2d<float, access::write> dst_luma [[texture(1)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.dst.x || gid.y >= p.dst.y) return;\n"
"    constexpr sampler lin(coord::normalized, address::clamp_to_edge, filter::linear);\n"
"    float2 inv = 1.0f / float2(p.dst);\n"
"    float2 uv = (float2(gid) + 0.5f) * inv;\n"
"    float2 d = 0.25f * inv;\n"
"    float4 s = 0.25f * (\n"
"        src_luma.sample(lin, uv + float2(-d.x, -d.y)) +\n"
"        src_luma.sample(lin, uv + float2( d.x, -d.y)) +\n"
"        src_luma.sample(lin, uv + float2(-d.x,  d.y)) +\n"
"        src_luma.sample(lin, uv + float2( d.x,  d.y))\n"
"    );\n"
"    dst_luma.write(s, gid);\n"
"}\n"
"\n"
"kernel void fi_flow_coarse(\n"
"    texture2d<float, access::sample> luma0 [[texture(0)]],\n"
"    texture2d<float, access::write> flow0 [[texture(1)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.dst.x || gid.y >= p.dst.y) return;\n"
"    bool split_on = p.split_y_px > 0u;\n"
"    int min_y = (split_on && gid.y >= p.split_y_px) ? int(p.split_y_px) : 0;\n"
"    int max_y = (split_on && gid.y < p.split_y_px) ? int(p.split_y_px) - 1 : int(p.dst.y) - 1;\n"
"    float2 inv_dst = 1.0f / float2(p.dst);\n"
"    float2 uv = (float2(gid) + 0.5f) * inv_dst;\n"
"    float min_v = (float(min_y) + 0.5f) * inv_dst.y;\n"
"    float max_v = (float(max_y) + 0.5f) * inv_dst.y;\n"
"\n"
"    float zero_sad = lc_sad_3x3(luma0, uv, float2(0.0f), inv_dst, min_v, max_v);\n"
"    if (zero_sad <= 0.008f) {\n"
"        flow0.write(float4(0.0f, 0.0f, zero_sad / 9.0f, zero_sad), gid);\n"
"        return;\n"
"    }\n"
"\n"
"    int2 best_v = int2(0, 0);\n"
"    float best_sad = max(0.0f, zero_sad * 0.94f - 0.004f);\n"
"    for (int vy = -10; vy <= 10; vy += 2) {\n"
"        for (int vx = -10; vx <= 10; vx += 2) {\n"
"            if (vx == 0 && vy == 0) continue;\n"
"            float2 fv = float2(float(vx), float(vy));\n"
"            float sad = lc_sad_3x3(luma0, uv, fv, inv_dst, min_v, max_v)\n"
"                + 0.00012f * float(abs(vx) + abs(vy));\n"
"            if (sad < best_sad) {\n"
"                best_sad = sad;\n"
"                best_v = int2(vx, vy);\n"
"            }\n"
"        }\n"
"    }\n"
"\n"
"    if (best_v.x != 0 || best_v.y != 0) {\n"
"        int2 seed = best_v;\n"
"        for (int dy = -1; dy <= 1; ++dy) {\n"
"            for (int dx = -1; dx <= 1; ++dx) {\n"
"                if (dx == 0 && dy == 0) continue;\n"
"                int2 cand = seed + int2(dx, dy);\n"
"                float2 fv = float2(cand);\n"
"                float sad = lc_sad_3x3(luma0, uv, fv, inv_dst, min_v, max_v)\n"
"                    + 0.00012f * float(abs(cand.x) + abs(cand.y));\n"
"                if (sad < best_sad) {\n"
"                    best_sad = sad;\n"
"                    best_v = cand;\n"
"                }\n"
"            }\n"
"        }\n"
"    }\n"
"\n"
"    float2 scale_full = float2(p.src) / float2(p.dst);\n"
"    float2 full_v = float2(best_v) * scale_full;\n"
"    flow0.write(float4(full_v.x, full_v.y, best_sad / 9.0f, zero_sad), gid);\n"
"}\n"
"\n"
"kernel void fi_flow_refine(\n"
"    texture2d<float, access::sample> luma1 [[texture(0)]],\n"
"    texture2d<float, access::read> flow0 [[texture(1)]],\n"
"    texture2d<float, access::write> flow1 [[texture(2)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.dst.x || gid.y >= p.dst.y) return;\n"
"    bool split_on = p.split_y_px > 0u;\n"
"    int min_y = (split_on && gid.y >= p.split_y_px) ? int(p.split_y_px) : 0;\n"
"    int max_y = (split_on && gid.y < p.split_y_px) ? int(p.split_y_px) - 1 : int(p.dst.y) - 1;\n"
"    float2 inv_dst = 1.0f / float2(p.dst);\n"
"    float2 uv = (float2(gid) + 0.5f) * inv_dst;\n"
"    float min_v = (float(min_y) + 0.5f) * inv_dst.y;\n"
"    float max_v = (float(max_y) + 0.5f) * inv_dst.y;\n"
"\n"
"    float zero_sad = lc_sad_3x3(luma1, uv, float2(0.0f), inv_dst, min_v, max_v);\n"
"    if (zero_sad <= 0.008f) {\n"
"        flow1.write(float4(0.0f, 0.0f, zero_sad / 9.0f, zero_sad), gid);\n"
"        return;\n"
"    }\n"
"\n"
"    float2 full_to_l1 = float2(p.dst) / float2(p.src);\n"
"    float2 l1_to_full = float2(p.src) / float2(p.dst);\n"
"    int split_py = split_on ? int(round(float(p.split_y_px) * (float(p.flow_dims.y) / float(p.dst.y)))) : 0;\n"
"    if (split_on) split_py = clamp(split_py, 1, int(p.flow_dims.y) - 1);\n"
"    int min_py = (split_on && gid.y >= p.split_y_px) ? split_py : 0;\n"
"    int max_py = (split_on && gid.y < p.split_y_px) ? (split_py - 1) : (int(p.flow_dims.y) - 1);\n"
"    int2 lo_p = int2(0, min_py);\n"
"    int2 hi_p = int2(int(p.flow_dims.x) - 1, max_py);\n"
"    int2 c_pos = clamp(int2((float2(gid) + 0.5f) * (float2(p.flow_dims) * inv_dst)), lo_p, hi_p);\n"
"\n"
"    float2 cands[6];\n"
"    cands[0] = flow0.read(uint2(c_pos)).xy * full_to_l1;\n"
"    cands[1] = flow0.read(uint2(clamp(c_pos + int2(-1,  0), lo_p, hi_p))).xy * full_to_l1;\n"
"    cands[2] = flow0.read(uint2(clamp(c_pos + int2( 1,  0), lo_p, hi_p))).xy * full_to_l1;\n"
"    cands[3] = flow0.read(uint2(clamp(c_pos + int2( 0, -1), lo_p, hi_p))).xy * full_to_l1;\n"
"    cands[4] = flow0.read(uint2(clamp(c_pos + int2( 0,  1), lo_p, hi_p))).xy * full_to_l1;\n"
"    cands[5] = float2(0.0f);\n"
"\n"
"    float2 best_seed = cands[0];\n"
"    float best_sad = 1e9f;\n"
"    for (int i = 0; i < 6; ++i) {\n"
"        bool dup = false;\n"
"        for (int j = 0; j < i; ++j) {\n"
"            float2 diff = cands[i] - cands[j];\n"
"            if (dot(diff, diff) < 0.09f) { dup = true; break; }\n"
"        }\n"
"        if (dup) continue;\n"
"        float sad = lc_sad_3x3(luma1, uv, cands[i], inv_dst, min_v, max_v)\n"
"            + 0.0001f * (fabs(cands[i].x) + fabs(cands[i].y));\n"
"        if (sad < best_sad) {\n"
"            best_sad = sad;\n"
"            best_seed = cands[i];\n"
"        }\n"
"    }\n"
"\n"
"    int2 base_v = int2(round(best_seed));\n"
"    int2 best_v = base_v;\n"
"    float sad_grid[3][3];\n"
"    int best_dx = 0;\n"
"    int best_dy = 0;\n"
"    float best_local_sad = 1e9f;\n"
"    for (int dy = -1; dy <= 1; ++dy) {\n"
"        for (int dx = -1; dx <= 1; ++dx) {\n"
"            int2 dv = base_v + int2(dx, dy);\n"
"            float2 fdv = float2(dv);\n"
"            float sad = lc_sad_3x3(luma1, uv, fdv, inv_dst, min_v, max_v)\n"
"                + 0.0001f * float(abs(dv.x) + abs(dv.y));\n"
"            sad_grid[dy + 1][dx + 1] = sad;\n"
"            if (sad < best_local_sad) {\n"
"                best_local_sad = sad;\n"
"                best_v = dv;\n"
"                best_dx = dx;\n"
"                best_dy = dy;\n"
"            }\n"
"        }\n"
"    }\n"
"\n"
"    float sub_x = 0.0f;\n"
"    float sub_y = 0.0f;\n"
"    if (p.mode != 0u) {\n"
"        if (best_dx == 0) {\n"
"            float sxm = sad_grid[best_dy + 1][0];\n"
"            float sc  = sad_grid[best_dy + 1][1];\n"
"            float sxp = sad_grid[best_dy + 1][2];\n"
"            float denom = sxm - 2.0f * sc + sxp;\n"
"            if (denom > 1e-4f && sc <= sxm && sc <= sxp) {\n"
"                sub_x = clamp(0.5f * (sxm - sxp) / denom, -0.49f, 0.49f);\n"
"            }\n"
"        }\n"
"        if (best_dy == 0) {\n"
"            float sym = sad_grid[0][best_dx + 1];\n"
"            float sc  = sad_grid[1][best_dx + 1];\n"
"            float syp = sad_grid[2][best_dx + 1];\n"
"            float denom = sym - 2.0f * sc + syp;\n"
"            if (denom > 1e-4f && sc <= sym && sc <= syp) {\n"
"                sub_y = clamp(0.5f * (sym - syp) / denom, -0.49f, 0.49f);\n"
"            }\n"
"        }\n"
"    }\n"
"\n"
"    float2 out_v_lvl = float2(best_v) + float2(sub_x, sub_y);\n"
"    if (best_sad < best_local_sad && dot(best_seed, best_seed) < 0.09f) {\n"
"        out_v_lvl = float2(0.0f);\n"
"        best_local_sad = zero_sad;\n"
"    }\n"
"    float2 out_full = out_v_lvl * l1_to_full;\n"
"    flow1.write(float4(out_full.x, out_full.y, best_local_sad / 9.0f, zero_sad), gid);\n"
"}\n"
"\n"
"kernel void fi_flow_smooth(\n"
"    texture2d<float, access::read> flow_in [[texture(0)]],\n"
"    texture2d<float, access::read> luma_guide [[texture(1)]],\n"
"    texture2d<float, access::write> flow_out [[texture(2)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.dst.x || gid.y >= p.dst.y) return;\n"
"    int2 ip = int2(gid);\n"
"    bool split_on = p.split_y_px > 0u;\n"
"    int min_y = (split_on && gid.y >= p.split_y_px) ? int(p.split_y_px) : 0;\n"
"    int max_y = (split_on && gid.y < p.split_y_px) ? int(p.split_y_px) - 1 : int(p.dst.y) - 1;\n"
"\n"
"    float4 center = fetch_rgba(flow_in, ip, min_y, max_y, p.dst);\n"
"    float4 lcenter = fetch_rgba(luma_guide, ip, min_y, max_y, p.dst);\n"
"    float2 nbr_v[8];\n"
"    float nbr_sad[8];\n"
"    float nbr_w[8];\n"
"    float2 avg_v = float2(0.0f);\n"
"    float avg_sad = 0.0f;\n"
"    float w_nbr = 0.0f;\n"
"    int k = 0;\n"
"    for (int oy = -1; oy <= 1; ++oy) {\n"
"        for (int ox = -1; ox <= 1; ++ox) {\n"
"            if (ox == 0 && oy == 0) continue;\n"
"            int2 nip = ip + int2(ox, oy);\n"
"            float4 nb = fetch_rgba(flow_in, nip, min_y, max_y, p.dst);\n"
"            float4 lnb = fetch_rgba(luma_guide, nip, min_y, max_y, p.dst);\n"
"            float d_luma = fabs(lcenter.x - lnb.x) + fabs(lcenter.y - lnb.y);\n"
"            float d_chroma = fabs(lcenter.z - lnb.z) + fabs(lcenter.w - lnb.w);\n"
"            float d_col = d_luma + 0.5f * d_chroma;\n"
"            float w = exp(-d_col * d_col * 18.0f) / (1.0f + nb.z * 14.0f);\n"
"            nbr_v[k] = nb.xy;\n"
"            nbr_sad[k] = nb.z;\n"
"            nbr_w[k] = w;\n"
"            avg_v += nb.xy * w;\n"
"            avg_sad += nb.z * w;\n"
"            w_nbr += w;\n"
"            k++;\n"
"        }\n"
"    }\n"
"    float inv_wn = 1.0f / max(w_nbr, 1e-4f);\n"
"    float2 consensus_v = avg_v * inv_wn;\n"
"    float consensus_sad = avg_sad * inv_wn;\n"
"    bool outlier = (w_nbr > 0.2f) && (length(center.xy - consensus_v) > 3.0f) && (center.z >= consensus_sad * 0.85f);\n"
"    float w_c = outlier ? 0.0f : (2.2f / (1.0f + center.z * 14.0f));\n"
"    float2 sum_v = center.xy * w_c;\n"
"    float sum_sad = center.z * w_c;\n"
"    float w_sum = w_c;\n"
"    for (int i = 0; i < 8; ++i) {\n"
"        float2 dv = nbr_v[i] - consensus_v;\n"
"        float w = nbr_w[i] * exp(-dot(dv, dv) * 0.015f);\n"
"        sum_v += nbr_v[i] * w;\n"
"        sum_sad += nbr_sad[i] * w;\n"
"        w_sum += w;\n"
"    }\n"
"    flow_out.write(float4(sum_v / max(w_sum, 1e-4f), sum_sad / max(w_sum, 1e-4f), center.w), gid);\n"
"}\n"
"\n"
"kernel void probe_frame_64x64(\n"
"    texture2d<float, access::read> in_tex [[texture(0)]],\n"
"    device uint *out_pixels [[buffer(0)]],\n"
"    device uchar *out_luma [[buffer(1)]],\n"
"    constant EnhanceParams &p [[buffer(2)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= 64u || gid.y >= 64u || p.src.x == 0u || p.src.y == 0u) return;\n"
"    uint y = min(((gid.y * 2u + 1u) * p.src.y) / 128u, p.src.y - 1u);\n"
"    uint row_jitter = (gid.y * 13u) % 7u;\n"
"    uint x = min((((gid.x * 2u + 1u) * p.src.x) / 128u) + row_jitter, p.src.x - 1u);\n"
"    float4 c = clamp(in_tex.read(uint2(x, y)), 0.0f, 1.0f);\n"
"    uint4 u = uint4(c * 255.0f + 0.5f);\n"
"    out_pixels[gid.y * 64u + gid.x] = u.r | (u.g << 8u) | (u.b << 16u) | (u.a << 24u);\n"
"    if (gid.x < 16u && gid.y < 16u) {\n"
"        uint ly = min(((gid.y * 2u + 1u) * p.src.y) / 32u, p.src.y - 1u);\n"
"        uint lx = min(((gid.x * 2u + 1u) * p.src.x) / 32u, p.src.x - 1u);\n"
"        float3 lc = clamp(in_tex.read(uint2(lx, ly)).rgb, 0.0f, 1.0f);\n"
"        uint r = uint(lc.r * 255.0f + 0.5f);\n"
"        uint g = uint(lc.g * 255.0f + 0.5f);\n"
"        uint b = uint(lc.b * 255.0f + 0.5f);\n"
"        uint luma = (r * 77u + g * 150u + b * 29u) >> 8u;\n"
"        out_luma[gid.y * 16u + gid.x] = uchar(min(luma, 255u));\n"
"    }\n"
"}\n"
"\n"
"inline float3 crisp_clamp_fast(\n"
"    texture2d<float, access::sample> tex,\n"
"    float2 uv,\n"
"    float3 c,\n"
"    float2 inv_src,\n"
"    float min_v,\n"
"    float max_v,\n"
"    float sharp_k)\n"
"{\n"
"    if (sharp_k <= 0.001f) return c;\n"
"    constexpr sampler lin(coord::normalized, address::clamp_to_edge, filter::linear);\n"
"    float2 q = float2(clamp(uv.x, 0.0f, 1.0f), clamp(uv.y, min_v, max_v));\n"
"    float3 n = tex.sample(lin, float2(q.x, clamp(q.y - inv_src.y, min_v, max_v))).rgb;\n"
"    float3 s = tex.sample(lin, float2(q.x, clamp(q.y + inv_src.y, min_v, max_v))).rgb;\n"
"    float3 w = tex.sample(lin, float2(clamp(q.x - inv_src.x, 0.0f, 1.0f), q.y)).rgb;\n"
"    float3 e = tex.sample(lin, float2(clamp(q.x + inv_src.x, 0.0f, 1.0f), q.y)).rgb;\n"
"    float3 mn = min(c, min(min(n, s), min(w, e)));\n"
"    float3 mx = max(c, max(max(n, s), max(w, e)));\n"
"    float3 pad = (mx - mn) * 0.30f;\n"
"    float3 blur = 0.25f * (n + s + w + e);\n"
"    return clamp(c + (c - blur) * sharp_k, max(float3(0.0f), mn - pad), min(float3(1.0f), mx + pad));\n"
"}\n"
"\n"
"kernel void fi_warp_and_present(\n"
"    texture2d<float, access::sample> prev_tex [[texture(0)]],\n"
"    texture2d<float, access::sample> curr_tex [[texture(1)]],\n"
"    texture2d<float, access::sample> flow_tex [[texture(2)]],\n"
"    texture2d<float, access::write> out_tex [[texture(3)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.src.x || gid.y >= p.src.y) return;\n"
"    constexpr sampler lin(coord::normalized, address::clamp_to_edge, filter::linear);\n"
"    constexpr sampler flowNear(coord::normalized, address::clamp_to_edge, filter::nearest);\n"
"    float2 inv_src = 1.0f / float2(p.src);\n"
"    float2 uv = (float2(gid) + 0.5f) * inv_src;\n"
"    float crt_vignette = 1.0f;\n"
"    if (p.mode == 4u) {\n"
"        float2 q = uv * 2.0f - 1.0f;\n"
"        float r2 = dot(q, q);\n"
"        float a = float(min(p.retro_strength, 100u)) * 0.01f;\n"
"        float2 warped = 0.5f + q * (0.5f + 0.045f * a * r2);\n"
"        if (any(warped < 0.0f) || any(warped > 1.0f)) {\n"
"            out_tex.write(float4(0.0f, 0.0f, 0.0f, 1.0f), gid);\n"
"            return;\n"
"        }\n"
"        uv = clamp(warped, 0.5f * inv_src, 1.0f - 0.5f * inv_src);\n"
"        crt_vignette = 1.0f - 0.2f * a * r2;\n"
"    }\n"
"\n"
"    if (p.alpha >= 0.999f) {\n"
"        float3 c = curr_tex.sample(lin, uv).rgb * crt_vignette;\n"
"        c = apply_retro_mask_msl(c, gid, p.src, p.retro_effect, p.retro_strength, p.retro_vis);\n"
"        out_tex.write(float4(clamp(c, 0.0f, 1.0f), 1.0f), gid);\n"
"        return;\n"
"    }\n"
"\n"
"    bool split_on = p.split_y_px > 0u;\n"
"    float min_v = (split_on && gid.y >= p.split_y_px) ? (float(p.split_y_px) + 0.5f) * inv_src.y : 0.0f;\n"
"    float max_v = (split_on && gid.y < p.split_y_px) ? (float(p.split_y_px) - 0.5f) * inv_src.y : 1.0f;\n"
"\n"
"    float4 mv_c = flow_tex.sample(lin, uv);\n"
"    float2 uv0 = clamp(uv - (mv_c.xy * p.alpha) * inv_src, float2(0.0f, min_v), float2(1.0f, max_v));\n"
"    float2 uv1 = clamp(uv + (mv_c.xy * (1.0f - p.alpha)) * inv_src, float2(0.0f, min_v), float2(1.0f, max_v));\n"
"    float3 best_c0 = prev_tex.sample(lin, uv0).rgb;\n"
"    float3 best_c1 = curr_tex.sample(lin, uv1).rgb;\n"
"    float2 best_v = mv_c.xy;\n"
"    float best_occ = length(best_c0 - best_c1);\n"
"\n"
"    if (best_occ >= 0.06f) {\n"
"        float3 s0 = prev_tex.sample(lin, uv).rgb;\n"
"        float3 s1 = curr_tex.sample(lin, uv).rgb;\n"
"        float err_0 = length(s0 - s1);\n"
"        if (err_0 < 0.055f && best_occ > err_0 * 2.5f + 0.10f) {\n"
"            float3 stat_rgb = mix(s0, s1, p.alpha) * crt_vignette;\n"
"            stat_rgb = apply_retro_mask_msl(stat_rgb, gid, p.src, p.retro_effect, p.retro_strength, p.retro_vis);\n"
"            out_tex.write(float4(clamp(stat_rgb, 0.0f, 1.0f), 1.0f), gid);\n"
"            return;\n"
"        }\n"
"        if (best_occ >= 0.08f || mv_c.z >= 0.08f) {\n"
"            float2 fstep_n = 2.0f / float2(max(p.flow_dims, uint2(1u)));\n"
"            float2 mv_l = flow_tex.sample(flowNear, float2(clamp(uv.x - fstep_n.x, 0.0f, 1.0f), clamp(uv.y, min_v, max_v))).xy;\n"
"            float2 mv_r = flow_tex.sample(flowNear, float2(clamp(uv.x + fstep_n.x, 0.0f, 1.0f), clamp(uv.y, min_v, max_v))).xy;\n"
"            float2 mv_u = flow_tex.sample(flowNear, float2(uv.x, clamp(uv.y - fstep_n.y, min_v, max_v))).xy;\n"
"            float2 mv_d = flow_tex.sample(flowNear, float2(uv.x, clamp(uv.y + fstep_n.y, min_v, max_v))).xy;\n"
"            float mv_edge = max(max(length(mv_l - mv_c.xy), length(mv_r - mv_c.xy)),\n"
"                                max(length(mv_u - mv_c.xy), length(mv_d - mv_c.xy)));\n"
"            if (mv_edge >= 2.5f) {\n"
"                float2 cands[4] = { mv_l, mv_r, mv_u, mv_d };\n"
"                float err_orig = best_occ;\n"
"                float best_score = best_occ;\n"
"                for (int i = 0; i < 4; ++i) {\n"
"                    float2 dv = cands[i] - best_v;\n"
"                    if (dot(dv, dv) < 0.25f) continue;\n"
"                    float2 u0 = clamp(uv - (cands[i] * p.alpha) * inv_src, float2(0.0f, min_v), float2(1.0f, max_v));\n"
"                    float2 u1 = clamp(uv + (cands[i] * (1.0f - p.alpha)) * inv_src, float2(0.0f, min_v), float2(1.0f, max_v));\n"
"                    float3 t0 = prev_tex.sample(lin, u0).rgb;\n"
"                    float3 t1 = curr_tex.sample(lin, u1).rgb;\n"
"                    float raw_occ = length(t0 - t1);\n"
"                    float score = raw_occ + 0.0015f * length(cands[i] - mv_c.xy);\n"
"                    if (raw_occ < 0.16f && score < err_orig * 0.80f && score < best_score) {\n"
"                        best_score = score;\n"
"                        best_occ = raw_occ;\n"
"                        best_v = cands[i];\n"
"                        uv0 = u0;\n"
"                        uv1 = u1;\n"
"                        best_c0 = t0;\n"
"                        best_c1 = t1;\n"
"                    }\n"
"                }\n"
"            }\n"
"        }\n"
"    }\n"
"\n"
"    float mid = 2.0f * min(p.alpha, 1.0f - p.alpha);\n"
"    float motion_gate = smoothstep(0.8f, 3.0f, length(best_v));\n"
"    float dom_target = (p.alpha <= 0.49f) ? 0.06f : 0.94f;\n"
"    float blend_w = mix(p.alpha, dom_target, mid * motion_gate);\n"
"\n"
"    if (best_occ > 0.11f) {\n"
"        float occ_strength = smoothstep(0.11f, 0.28f, best_occ);\n"
"        float d0 = length(flow_tex.sample(lin, uv0).xy - best_v);\n"
"        float d1 = length(flow_tex.sample(lin, uv1).xy - best_v);\n"
"        float d_bias = d0 - d1;\n"
"\n"
"        float2 fstep6 = 6.0f / float2(max(p.flow_dims, uint2(1u)));\n"
"        float2 mv_l6 = flow_tex.sample(flowNear, float2(clamp(uv.x - fstep6.x, 0.0f, 1.0f), clamp(uv.y, min_v, max_v))).xy;\n"
"        float2 mv_r6 = flow_tex.sample(flowNear, float2(clamp(uv.x + fstep6.x, 0.0f, 1.0f), clamp(uv.y, min_v, max_v))).xy;\n"
"        float2 mv_u6 = flow_tex.sample(flowNear, float2(uv.x, clamp(uv.y - fstep6.y, min_v, max_v))).xy;\n"
"        float2 mv_d6 = flow_tex.sample(flowNear, float2(uv.x, clamp(uv.y + fstep6.y, min_v, max_v))).xy;\n"
"        float div_wide = (mv_r6.x - mv_l6.x) + (mv_d6.y - mv_u6.y);\n"
"\n"
"        if (d_bias > 1.25f) {\n"
"            float w = occ_strength * smoothstep(1.25f, 4.5f, d_bias);\n"
"            blend_w = mix(blend_w, 1.0f, w);\n"
"        } else if (d_bias < -1.25f) {\n"
"            float w = occ_strength * smoothstep(1.25f, 4.5f, -d_bias);\n"
"            blend_w = mix(blend_w, 0.0f, w);\n"
"        } else if (div_wide > 1.2f) {\n"
"            float w = occ_strength * smoothstep(1.2f, 4.5f, div_wide);\n"
"            blend_w = mix(blend_w, 1.0f, w);\n"
"        } else if (div_wide < -1.2f) {\n"
"            float w = occ_strength * smoothstep(1.2f, 4.5f, -div_wide);\n"
"            blend_w = mix(blend_w, 0.0f, w);\n"
"        }\n"
"    }\n"
"\n"
"    float sharp_k = mix(0.28f, 0.46f, mid * motion_gate);\n"
"    if (blend_w >= 0.5f) {\n"
"        best_c1 = crisp_clamp_fast(curr_tex, uv1, best_c1, inv_src, min_v, max_v, sharp_k);\n"
"    } else {\n"
"        best_c0 = crisp_clamp_fast(prev_tex, uv0, best_c0, inv_src, min_v, max_v, sharp_k);\n"
"    }\n"
"    float3 final_rgb = mix(best_c0, best_c1, blend_w) * crt_vignette;\n"
"    final_rgb = apply_retro_mask_msl(final_rgb, gid, p.src, p.retro_effect, p.retro_strength, p.retro_vis);\n"
"    out_tex.write(float4(clamp(final_rgb, 0.0f, 1.0f), 1.0f), gid);\n"
"}\n";

typedef struct {
    uint32_t src_w;
    uint32_t src_h;
    uint32_t dst_w;
    uint32_t dst_h;
    uint32_t mode;
    uint32_t sharpness;
    float alpha;
    uint32_t split_y_px;
    uint32_t retro_effect;
    uint32_t retro_strength;
    uint32_t retro_vis_w;
    uint32_t retro_vis_h;
    uint32_t flow_w;
    uint32_t flow_h;
    uint32_t pad0;
    uint32_t pad1;
} RbMetalParams;

@interface RbMacosCtx : NSObject
@property (nonatomic, strong) id<MTLDevice> device;
@property (nonatomic, strong) id<MTLCommandQueue> queue;
@property (nonatomic, strong) id<MTLLibrary> library;
@property (nonatomic, strong) id<MTLComputePipelineState> psoBaseline;
@property (nonatomic, strong) id<MTLComputePipelineState> psoSpatialDisplay;
@property (nonatomic, strong) id<MTLTexture> fiSpatialTex;
@property (nonatomic, strong) id<MTLBuffer> displayHistory;
@property (nonatomic, strong) id<MTLComputePipelineState> psoPixelArt;
@property (nonatomic, strong) id<MTLComputePipelineState> psoEasu;
@property (nonatomic, strong) id<MTLComputePipelineState> psoRcasRetro;
@property (nonatomic, strong) id<MTLComputePipelineState> psoDownLuma;
@property (nonatomic, strong) id<MTLComputePipelineState> psoDownMip;
@property (nonatomic, strong) id<MTLComputePipelineState> psoFlowCoarse;
@property (nonatomic, strong) id<MTLComputePipelineState> psoFlowRefine;
@property (nonatomic, strong) id<MTLComputePipelineState> psoFlowSmooth;
@property (nonatomic, strong) id<MTLComputePipelineState> psoWarpPresent;
@property (nonatomic, strong) id<MTLComputePipelineState> psoProbe64;
@property (nonatomic, strong) id<MTLBuffer> probePixelBuf;
@property (nonatomic, strong) id<MTLBuffer> probeLumaBuf;

@property (nonatomic, assign) BOOL hasMetalFxSpatial;
@property (nonatomic, assign) BOOL hasMetalFxFrameInterp;

// Super-Resolution 缓存池
@property (nonatomic, assign) uint32_t srInW;
@property (nonatomic, assign) uint32_t srInH;
@property (nonatomic, assign) uint32_t srOutW;
@property (nonatomic, assign) uint32_t srOutH;
@property (nonatomic, assign) MTLPixelFormat srInFmt;
@property (nonatomic, strong) id<NSObject> spatialScalerObj;
@property (nonatomic, strong) id<NSObject> spatialScalerBgraObj;
@property (nonatomic, strong) id<MTLTexture> srInTex;
@property (nonatomic, strong) id<MTLTexture> srOutTex;
@property (nonatomic, strong) id<MTLTexture> srPostTex;
@property (nonatomic, strong) id<MTLBuffer> srUploadBuf;
@property (nonatomic, strong) id<MTLBuffer> srReadbackBuf;

// Frame Interpolation 分级金字塔与环槽缓存
@property (nonatomic, assign) uint32_t fiW;
@property (nonatomic, assign) uint32_t fiH;
@property (nonatomic, assign) uint32_t fiL2W;
@property (nonatomic, assign) uint32_t fiL2H;
@property (nonatomic, assign) uint32_t fiL1W;
@property (nonatomic, assign) uint32_t fiL1H;
@property (nonatomic, assign) uint32_t fiL0W;
@property (nonatomic, assign) uint32_t fiL0H;
@property (nonatomic, assign) uint32_t fiSlot;
@property (nonatomic, strong) id<MTLTexture> fiPrevTex;
@property (nonatomic, strong) id<MTLTexture> fiCurrTex;
@property (nonatomic, strong) id<MTLTexture> fiLumaTex0;
@property (nonatomic, strong) id<MTLTexture> fiLumaTex1;
@property (nonatomic, strong) id<MTLTexture> fiLumaTex2;
@property (nonatomic, strong) id<MTLTexture> fiFlowTex0;
@property (nonatomic, strong) id<MTLTexture> fiFlowSmooth0Tex;
@property (nonatomic, strong) id<MTLTexture> fiFlowTex1;
@property (nonatomic, strong) id<MTLTexture> fiFlowSmooth1Tex;
@property (nonatomic, strong) id<MTLTexture> fiFlowTex2;
@property (nonatomic, strong) id<MTLTexture> fiFlowSmoothTex;
@property (nonatomic, strong) id<MTLTexture> fiOutTex;
@property (nonatomic, strong) id<MTLBuffer> fiUploadBuf0;
@property (nonatomic, strong) id<MTLBuffer> fiUploadBuf1;
@property (nonatomic, strong) id<MTLCommandBuffer> fiPendingCmd0;
@property (nonatomic, strong) id<MTLCommandBuffer> fiPendingCmd1;
@property (nonatomic, strong) id<MTLBuffer> fiReadbackBuf;
@property (nonatomic, assign) BOOL fiFlowDirty;

// IOSurface 零拷贝呈现环形池 (8 槽位)
@property (nonatomic, assign) uint32_t ioW;
@property (nonatomic, assign) uint32_t ioH;
@property (nonatomic, assign) uint32_t ioCursor;
@property (nonatomic, strong) NSMutableArray<id<MTLTexture>> *ioTextures;
@end

@implementation RbMacosCtx {
    IOSurfaceRef _ioSurfaces[RB_IOSURFACE_SLOTS];
}

- (void)releaseIoSurfaces {
    for (int i = 0; i < RB_IOSURFACE_SLOTS; ++i) {
        if (_ioSurfaces[i] != NULL) {
            CFRelease(_ioSurfaces[i]);
            _ioSurfaces[i] = NULL;
        }
    }
    self.ioTextures = nil;
    self.ioW = 0;
    self.ioH = 0;
    self.ioCursor = 0;
}

- (void)setIoSurface:(IOSurfaceRef)surf atSlot:(int)slot {
    if (_ioSurfaces[slot] != NULL) {
        CFRelease(_ioSurfaces[slot]);
    }
    _ioSurfaces[slot] = surf;
}

- (IOSurfaceRef)ioSurfaceAtSlot:(int)slot {
    return _ioSurfaces[slot];
}

- (void)dealloc {
    [self releaseIoSurfaces];
}
@end

static id<MTLComputePipelineState> rb_make_pso(id<MTLDevice> dev, id<MTLLibrary> lib, NSString *name) {
    NSError *err = nil;
    id<MTLFunction> fn = [lib newFunctionWithName:name];
    if (!fn) return nil;
    id<MTLComputePipelineState> pso = [dev newComputePipelineStateWithFunction:fn error:&err];
    if (err != nil) return nil;
    return pso;
}

static void rb_ensure_metalfx_loaded(void) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        dlopen("/System/Library/Frameworks/MetalFX.framework/MetalFX", RTLD_LAZY | RTLD_GLOBAL);
    });
}

static id<MTLTexture> rb_make_private_tex_fmt(id<MTLDevice> dev, MTLPixelFormat fmt, uint32_t w, uint32_t h, MTLTextureUsage usage) {
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:fmt
                                                                                    width:w
                                                                                   height:h
                                                                                mipmapped:NO];
    desc.storageMode = MTLStorageModePrivate;
    desc.usage = usage;
    return [dev newTextureWithDescriptor:desc];
}

static id<MTLTexture> rb_make_private_tex(id<MTLDevice> dev, uint32_t w, uint32_t h, MTLTextureUsage usage) {
    return rb_make_private_tex_fmt(dev, MTLPixelFormatRGBA8Unorm, w, h, usage);
}

static void rb_upload_rgba_to_tex(
    id<MTLCommandBuffer> cmd,
    id<MTLBuffer> staging,
    const uint8_t *rgba,
    uint32_t w,
    uint32_t h,
    id<MTLTexture> dstTex
) {
    size_t rowBytes = (size_t)w * 4;
    size_t totalBytes = rowBytes * (size_t)h;
    memcpy([staging contents], rgba, totalBytes);
    id<MTLBlitCommandEncoder> blit = [cmd blitCommandEncoder];
    [blit copyFromBuffer:staging
            sourceOffset:0
       sourceBytesPerRow:rowBytes
     sourceBytesPerImage:totalBytes
              sourceSize:MTLSizeMake(w, h, 1)
               toTexture:dstTex
        destinationSlice:0
        destinationLevel:0
       destinationOrigin:MTLOriginMake(0, 0, 0)];
    [blit endEncoding];
}

static void rb_readback_tex(
    id<MTLCommandBuffer> cmd,
    id<MTLTexture> srcTex,
    id<MTLBuffer> readbackBuf,
    uint32_t w,
    uint32_t h
) {
    size_t rowBytes = (size_t)w * 4;
    size_t totalBytes = rowBytes * (size_t)h;
    id<MTLBlitCommandEncoder> blit = [cmd blitCommandEncoder];
    [blit copyFromTexture:srcTex
              sourceSlice:0
              sourceLevel:0
             sourceOrigin:MTLOriginMake(0, 0, 0)
               sourceSize:MTLSizeMake(w, h, 1)
                 toBuffer:readbackBuf
        destinationOffset:0
   destinationBytesPerRow:rowBytes
 destinationBytesPerImage:totalBytes];
    [blit endEncoding];
}

static BOOL rb_class_supports_device(NSString *className, id<MTLDevice> device) {
    Class cls = NSClassFromString(className);
    SEL sel = @selector(supportsDevice:);
    if (cls == Nil || ![cls respondsToSelector:sel]) {
        return NO;
    }
    return ((BOOL (*)(Class, SEL, id<MTLDevice>))objc_msgSend)(cls, sel, device);
}

static bool rb_ensure_io_ring(RbMacosCtx *ctx, uint32_t w, uint32_t h) {
    if (ctx.ioW == w && ctx.ioH == h && ctx.ioTextures != nil && ctx.ioTextures.count == RB_IOSURFACE_SLOTS) {
        return true;
    }
    [ctx releaseIoSurfaces];
    NSMutableArray<id<MTLTexture>> *arr = [NSMutableArray arrayWithCapacity:RB_IOSURFACE_SLOTS];
    size_t bytesPerRow = IOSurfaceAlignProperty(kIOSurfaceBytesPerRow, (size_t)w * 4);
    size_t allocSize = IOSurfaceAlignProperty(kIOSurfaceAllocSize, bytesPerRow * (size_t)h);

    NSDictionary *props = @{
        (id)kIOSurfaceWidth: @(w),
        (id)kIOSurfaceHeight: @(h),
        (id)kIOSurfaceBytesPerElement: @4,
        (id)kIOSurfaceBytesPerRow: @(bytesPerRow),
        (id)kIOSurfaceAllocSize: @(allocSize),
        (id)kIOSurfacePixelFormat: @((uint32_t)'BGRA'),
    };
    MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                                                                  width:w
                                                                                 height:h
                                                                              mipmapped:NO];
    td.storageMode = ctx.device.hasUnifiedMemory ? MTLStorageModeShared : MTLStorageModeManaged;
    td.usage = MTLTextureUsageShaderWrite | MTLTextureUsageShaderRead | MTLTextureUsageRenderTarget;

    for (int i = 0; i < RB_IOSURFACE_SLOTS; ++i) {
        IOSurfaceRef surf = IOSurfaceCreate((__bridge CFDictionaryRef)props);
        if (!surf) {
            [ctx releaseIoSurfaces];
            return false;
        }
        id<MTLTexture> tex = [ctx.device newTextureWithDescriptor:td iosurface:surf plane:0];
        if (!tex) {
            td.usage = MTLTextureUsageShaderWrite | MTLTextureUsageShaderRead;
            tex = [ctx.device newTextureWithDescriptor:td iosurface:surf plane:0];
        }
        if (!tex) {
            CFRelease(surf);
            [ctx releaseIoSurfaces];
            return false;
        }
        [ctx setIoSurface:surf atSlot:i];
        [arr addObject:tex];
    }
    ctx.ioTextures = arr;
    ctx.ioW = w;
    ctx.ioH = h;
    ctx.ioCursor = 0;
    return true;
}

static bool rb_acquire_io_slot(RbMacosCtx *ctx, uint32_t w, uint32_t h, int *outSlot, id<MTLTexture> *outTex, IOSurfaceRef *outSurf) {
    if (!rb_ensure_io_ring(ctx, w, h)) {
        return false;
    }
    int slot = -1;
    for (uint32_t probe = 0; probe < RB_IOSURFACE_SLOTS; ++probe) {
        int cand = (int)((ctx.ioCursor + probe) % RB_IOSURFACE_SLOTS);
        IOSurfaceRef s = [ctx ioSurfaceAtSlot:cand];
        if (s != NULL && CFGetRetainCount(s) <= 1 && !rb_iosurface_is_busy((uintptr_t)s)) {
            slot = cand;
            break;
        }
    }
    if (slot < 0) {
        slot = (int)(ctx.ioCursor % RB_IOSURFACE_SLOTS);
        for (uint32_t probe = 0; probe < RB_IOSURFACE_SLOTS; ++probe) {
            int cand = (int)((ctx.ioCursor + probe) % RB_IOSURFACE_SLOTS);
            IOSurfaceRef s = [ctx ioSurfaceAtSlot:cand];
            if (s != NULL && CFGetRetainCount(s) <= 1) {
                slot = cand;
                break;
            }
        }
    }
    ctx.ioCursor = (uint32_t)((slot + 1) % RB_IOSURFACE_SLOTS);
    *outSlot = slot;
    *outTex = ctx.ioTextures[slot];
    *outSurf = [ctx ioSurfaceAtSlot:slot];
    if (*outSurf != NULL) {
        rb_macos_iosurface_wait_ready((uintptr_t)*outSurf);
    }
    return (*outTex != nil && *outSurf != NULL);
}

static bool rb_ensure_sr_resources(
    RbMacosCtx *ctx,
    uint32_t inW,
    uint32_t inH,
    uint32_t outW,
    uint32_t outH,
    MTLPixelFormat inFmt
) {
    if (ctx.srInW == inW && ctx.srInH == inH && ctx.srOutW == outW && ctx.srOutH == outH
        && ctx.srInFmt == inFmt && ctx.srOutTex != nil
        && (inFmt != MTLPixelFormatRGBA8Unorm || (ctx.srInTex != nil && ctx.srUploadBuf != nil))) {
        return true;
    }

    MTLTextureUsage inUsage = MTLTextureUsageShaderRead;
    MTLTextureUsage outUsage =
        MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite | MTLTextureUsageRenderTarget;
    id<MTLFXSpatialScaler> pendingScaler = nil;
    id<MTLFXSpatialScaler> pendingBgraScaler = nil;
    if (@available(macOS 13.0, *)) {
        Class cls = NSClassFromString(@"MTLFXSpatialScalerDescriptor");
        if (ctx.hasMetalFxSpatial && cls != Nil && outW >= inW && outH >= inH) {
            MTLFXSpatialScalerDescriptor *desc = [[cls alloc] init];
            desc.colorTextureFormat = inFmt;
            desc.outputTextureFormat = MTLPixelFormatRGBA8Unorm;
            desc.inputWidth = inW;
            desc.inputHeight = inH;
            desc.outputWidth = outW;
            desc.outputHeight = outH;
            desc.colorProcessingMode = MTLFXSpatialScalerColorProcessingModePerceptual;
            id<MTLFXSpatialScaler> scaler = [desc newSpatialScalerWithDevice:ctx.device];
            if (scaler != nil) {
                inUsage |= scaler.colorTextureUsage;
                outUsage |= scaler.outputTextureUsage;
                pendingScaler = scaler;
            }
            // 直出 BGRA IOSurface 缩放器：当锐化与复古滤镜均关闭时跳过额外的 rcas_and_retro 全屏拷贝 pass。
            desc.outputTextureFormat = MTLPixelFormatBGRA8Unorm;
            id<MTLFXSpatialScaler> bgraScaler = [desc newSpatialScalerWithDevice:ctx.device];
            if (bgraScaler != nil) {
                inUsage |= bgraScaler.colorTextureUsage;
                pendingBgraScaler = bgraScaler;
            }
        }
    }

    id<MTLTexture> inTex = nil;
    id<MTLBuffer> upBuf = nil;
    if (inFmt == MTLPixelFormatRGBA8Unorm) {
        inTex = rb_make_private_tex(ctx.device, inW, inH, inUsage);
        size_t inBytes = (size_t)inW * (size_t)inH * 4;
        upBuf = [ctx.device newBufferWithLength:inBytes options:MTLResourceStorageModeShared];
        if (!inTex || !upBuf) {
            return false;
        }
    }
    id<MTLTexture> outTex = rb_make_private_tex(ctx.device, outW, outH, outUsage);
    id<MTLTexture> postTex = rb_make_private_tex(ctx.device, outW, outH, MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite);
    size_t outBytes = (size_t)outW * (size_t)outH * 4;
    id<MTLBuffer> rdBuf = [ctx.device newBufferWithLength:outBytes options:MTLResourceStorageModeShared];
    if (!outTex || !postTex || !rdBuf) {
        return false;
    }

    ctx.spatialScalerObj = pendingScaler;
    ctx.spatialScalerBgraObj = pendingBgraScaler;
    ctx.srInW = inW;
    ctx.srInH = inH;
    ctx.srOutW = outW;
    ctx.srOutH = outH;
    ctx.srInFmt = inFmt;
    ctx.srInTex = inTex;
    ctx.srOutTex = outTex;
    ctx.srPostTex = postTex;
    ctx.srUploadBuf = upBuf;
    ctx.srReadbackBuf = rdBuf;
    return true;
}

static id<MTLTexture> rb_wrap_iosurface_bgra_read(
    id<MTLDevice> dev,
    IOSurfaceRef surf,
    uint32_t w,
    uint32_t h
) {
    if (!dev || !surf || w == 0 || h == 0) return nil;
    if (IOSurfaceGetWidth(surf) < w || IOSurfaceGetHeight(surf) < h) return nil;
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                                                                    width:w
                                                                                   height:h
                                                                                mipmapped:NO];
    desc.storageMode = dev.hasUnifiedMemory ? MTLStorageModeShared : MTLStorageModeManaged;
    desc.usage = MTLTextureUsageShaderRead;
    return [dev newTextureWithDescriptor:desc iosurface:surf plane:0];
}

static uint32_t rb_clamp_u32(uint32_t v, uint32_t lo, uint32_t hi) {
    return (v < lo) ? lo : (v > hi ? hi : v);
}

static void rb_compute_pyramid_dims(uint32_t w, uint32_t h, uint32_t *outL2W, uint32_t *outL2H, uint32_t *outL1W, uint32_t *outL1H, uint32_t *outL0W, uint32_t *outL0H) {
    uint32_t l2W, l2H;
    if (w >= 1920u || h >= 1200u) {
        l2W = rb_clamp_u32((w + 2u) / 3u, 16u, 960u);
        l2H = rb_clamp_u32((h + 2u) / 3u, 16u, 540u);
    } else if (w > 640u || h > 400u) {
        l2W = rb_clamp_u32((w + 1u) / 2u, 16u, 960u);
        l2H = rb_clamp_u32((h + 1u) / 2u, 16u, 540u);
    } else {
        l2W = rb_clamp_u32(w, 16u, 960u);
        l2H = rb_clamp_u32(h, 16u, 540u);
    }
    uint32_t l1W = rb_clamp_u32((l2W + 1u) / 2u, 16u, 480u);
    uint32_t l1H = rb_clamp_u32((l2H + 1u) / 2u, 16u, 270u);
    uint32_t l0W = rb_clamp_u32((l1W + 1u) / 2u, 8u, 240u);
    uint32_t l0H = rb_clamp_u32((l1H + 1u) / 2u, 8u, 135u);
    *outL2W = l2W;
    *outL2H = l2H;
    *outL1W = l1W;
    *outL1H = l1H;
    *outL0W = l0W;
    *outL0H = l0H;
}

static bool rb_ensure_fi_resources(RbMacosCtx *ctx, uint32_t w, uint32_t h) {
    if (ctx.fiW == w && ctx.fiH == h && ctx.fiCurrTex != nil && ctx.fiPrevTex != nil && ctx.fiFlowSmoothTex != nil && ctx.fiLumaTex2 != nil) {
        return true;
    }
    uint32_t l2W = 0, l2H = 0, l1W = 0, l1H = 0, l0W = 0, l0H = 0;
    rb_compute_pyramid_dims(w, h, &l2W, &l2H, &l1W, &l1H, &l0W, &l0H);

    MTLTextureUsage rw = MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite;
    id<MTLTexture> t0 = rb_make_private_tex(ctx.device, w, h, rw);
    id<MTLTexture> t1 = rb_make_private_tex(ctx.device, w, h, rw);
    id<MTLTexture> luma0 = rb_make_private_tex_fmt(ctx.device, MTLPixelFormatRGBA16Float, l0W, l0H, rw);
    id<MTLTexture> luma1 = rb_make_private_tex_fmt(ctx.device, MTLPixelFormatRGBA16Float, l1W, l1H, rw);
    id<MTLTexture> luma2 = rb_make_private_tex_fmt(ctx.device, MTLPixelFormatRGBA16Float, l2W, l2H, rw);
    id<MTLTexture> flow0 = rb_make_private_tex_fmt(ctx.device, MTLPixelFormatRGBA16Float, l0W, l0H, rw);
    id<MTLTexture> flowS0 = rb_make_private_tex_fmt(ctx.device, MTLPixelFormatRGBA16Float, l0W, l0H, rw);
    id<MTLTexture> flow1 = rb_make_private_tex_fmt(ctx.device, MTLPixelFormatRGBA16Float, l1W, l1H, rw);
    id<MTLTexture> flowS1 = rb_make_private_tex_fmt(ctx.device, MTLPixelFormatRGBA16Float, l1W, l1H, rw);
    id<MTLTexture> flow2 = rb_make_private_tex_fmt(ctx.device, MTLPixelFormatRGBA16Float, l2W, l2H, rw);
    id<MTLTexture> flowS = rb_make_private_tex_fmt(ctx.device, MTLPixelFormatRGBA16Float, l2W, l2H, rw);
    id<MTLTexture> outTex = rb_make_private_tex(ctx.device, w, h, rw);

    size_t bytes = (size_t)w * (size_t)h * 4;
    id<MTLBuffer> u0 = [ctx.device newBufferWithLength:bytes options:MTLResourceStorageModeShared];
    id<MTLBuffer> u1 = [ctx.device newBufferWithLength:bytes options:MTLResourceStorageModeShared];
    id<MTLBuffer> rd = [ctx.device newBufferWithLength:bytes options:MTLResourceStorageModeShared];
    if (!t0 || !t1 || !luma0 || !luma1 || !luma2 || !flow0 || !flowS0 || !flow1 || !flowS1 || !flow2 || !flowS || !outTex || !u0 || !u1 || !rd) {
        return false;
    }
    ctx.fiW = w;
    ctx.fiH = h;
    ctx.fiL2W = l2W;
    ctx.fiL2H = l2H;
    ctx.fiL1W = l1W;
    ctx.fiL1H = l1H;
    ctx.fiL0W = l0W;
    ctx.fiL0H = l0H;
    ctx.fiSlot = 0;
    ctx.fiPrevTex = t0;
    ctx.fiCurrTex = t1;
    ctx.fiLumaTex0 = luma0;
    ctx.fiLumaTex1 = luma1;
    ctx.fiLumaTex2 = luma2;
    ctx.fiFlowTex0 = flow0;
    ctx.fiFlowSmooth0Tex = flowS0;
    ctx.fiFlowTex1 = flow1;
    ctx.fiFlowSmooth1Tex = flowS1;
    ctx.fiFlowTex2 = flow2;
    ctx.fiFlowSmoothTex = flowS;
    ctx.fiOutTex = outTex;
    ctx.fiSpatialTex = nil;
    ctx.fiUploadBuf0 = u0;
    ctx.fiUploadBuf1 = u1;
    ctx.fiPendingCmd0 = nil;
    ctx.fiPendingCmd1 = nil;
    ctx.fiReadbackBuf = rd;
    ctx.fiFlowDirty = YES;
    return true;
}

void *rb_macos_ctx_create(void) {
    @autoreleasepool {
        rb_ensure_metalfx_loaded();
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) return NULL;
        id<MTLCommandQueue> queue = [device newCommandQueue];
        if (!queue) return NULL;

        NSError *err = nil;
        id<MTLLibrary> lib = [device newLibraryWithSource:kRetroBoxMetalMsl options:nil error:&err];
        if (!lib) return NULL;

        RbMacosCtx *ctx = [[RbMacosCtx alloc] init];
        ctx.device = device;
        ctx.queue = queue;
        ctx.library = lib;
        ctx.psoSpatialDisplay = rb_make_pso(device, lib, @"spatial_display");
        ctx.psoBaseline = rb_make_pso(device, lib, @"baseline_scale_sr");
        ctx.psoPixelArt = rb_make_pso(device, lib, @"pixel_art_sr");
        ctx.psoEasu = rb_make_pso(device, lib, @"easu_spatial_sr");
        ctx.psoRcasRetro = rb_make_pso(device, lib, @"rcas_and_retro");
        ctx.psoDownLuma = rb_make_pso(device, lib, @"fi_downsample_luma");
        ctx.psoDownMip = rb_make_pso(device, lib, @"fi_downsample_mip");
        ctx.psoFlowCoarse = rb_make_pso(device, lib, @"fi_flow_coarse");
        ctx.psoFlowRefine = rb_make_pso(device, lib, @"fi_flow_refine");
        ctx.psoFlowSmooth = rb_make_pso(device, lib, @"fi_flow_smooth");
        ctx.psoWarpPresent = rb_make_pso(device, lib, @"fi_warp_and_present");
        ctx.psoProbe64 = rb_make_pso(device, lib, @"probe_frame_64x64");
        if (!ctx.psoBaseline || !ctx.psoPixelArt || !ctx.psoEasu || !ctx.psoRcasRetro ||
            !ctx.psoDownLuma || !ctx.psoDownMip || !ctx.psoFlowCoarse || !ctx.psoFlowRefine ||
            !ctx.psoFlowSmooth || !ctx.psoWarpPresent || !ctx.psoProbe64) {
            return NULL;
        }

        ctx.hasMetalFxSpatial = rb_class_supports_device(@"MTLFXSpatialScalerDescriptor", device);
        ctx.hasMetalFxFrameInterp = rb_class_supports_device(@"MTLFXFrameInterpolatorDescriptor", device);
        return (__bridge_retained void *)ctx;
    }
}

void rb_macos_ctx_destroy(void *raw) {
    if (!raw) return;
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge_transfer RbMacosCtx *)raw;
        if (ctx.fiPendingCmd0) [ctx.fiPendingCmd0 waitUntilCompleted];
        if (ctx.fiPendingCmd1) [ctx.fiPendingCmd1 waitUntilCompleted];
        for (int i = 0; i < RB_IOSURFACE_SLOTS; ++i) {
            IOSurfaceRef s = [ctx ioSurfaceAtSlot:i];
            if (s != NULL) {
                rb_macos_iosurface_wait_ready((uintptr_t)s);
            }
        }
        [ctx releaseIoSurfaces];
        ctx.spatialScalerObj = nil;
        ctx.spatialScalerBgraObj = nil;
        ctx.probePixelBuf = nil;
        ctx.probeLumaBuf = nil;
        ctx.queue = nil;
        ctx.device = nil;
    }
}

void rb_macos_ctx_caps(void *raw, bool *out_metalfx_spatial, bool *out_metalfx_fi, uint32_t *out_max_dim) {
    if (!raw) {
        if (out_metalfx_spatial) *out_metalfx_spatial = false;
        if (out_metalfx_fi) *out_metalfx_fi = false;
        if (out_max_dim) *out_max_dim = 4096;
        return;
    }
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        if (out_metalfx_spatial) *out_metalfx_spatial = ctx.hasMetalFxSpatial;
        if (out_metalfx_fi) *out_metalfx_fi = ctx.hasMetalFxFrameInterp;
        if (out_max_dim) *out_max_dim = 8192;
    }
}

bool rb_macos_device_available(void) {
    @autoreleasepool {
        id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
        return dev != nil;
    }
}

uintptr_t rb_macos_lookup_iosurface_id(uint32_t io_surface_id) {
    if (io_surface_id == 0) {
        return 0;
    }
    IOSurfaceRef surf = IOSurfaceLookup(io_surface_id);
    return (uintptr_t)surf;
}

uintptr_t rb_macos_create_global_iosurface_bgra(
    uint32_t w,
    uint32_t h,
    const uint8_t *rgba,
    uint32_t *out_sid
) {
    if (w == 0 || h == 0 || !rgba || !out_sid) {
        return 0;
    }
    @autoreleasepool {
        size_t bytesPerRow = IOSurfaceAlignProperty(kIOSurfaceBytesPerRow, (size_t)w * 4);
        size_t allocSize = IOSurfaceAlignProperty(kIOSurfaceAllocSize, bytesPerRow * (size_t)h);
        NSDictionary *props = @{
            (id)kIOSurfaceWidth: @(w),
            (id)kIOSurfaceHeight: @(h),
            (id)kIOSurfaceBytesPerElement: @4,
            (id)kIOSurfaceBytesPerRow: @(bytesPerRow),
            (id)kIOSurfaceAllocSize: @(allocSize),
            (id)kIOSurfacePixelFormat: @((uint32_t)'BGRA'),
            @"IOSurfaceIsGlobal": @YES,
        };
        IOSurfaceRef surf = IOSurfaceCreate((__bridge CFDictionaryRef)props);
        if (!surf) {
            return 0;
        }
        if (IOSurfaceLock(surf, 0, NULL) != kIOReturnSuccess) {
            CFRelease(surf);
            return 0;
        }
        uint8_t *base = (uint8_t *)IOSurfaceGetBaseAddress(surf);
        size_t dstStride = IOSurfaceGetBytesPerRow(surf);
        if (!base || dstStride < (size_t)w * 4) {
            IOSurfaceUnlock(surf, 0, NULL);
            CFRelease(surf);
            return 0;
        }
        for (uint32_t y = 0; y < h; ++y) {
            const uint32_t *srow = (const uint32_t *)(rgba + (size_t)y * (size_t)w * 4);
            uint32_t *drow = (uint32_t *)(base + (size_t)y * dstStride);
            for (uint32_t x = 0; x < w; ++x) {
                uint32_t px = srow[x];
                drow[x] = (px & 0xFF00FF00u) | ((px & 0x00FF0000u) >> 16) | ((px & 0x000000FFu) << 16);
            }
        }
        IOSurfaceUnlock(surf, 0, NULL);
        *out_sid = IOSurfaceGetID(surf);
        return (uintptr_t)surf;
    }
}

void rb_macos_iosurface_release(uintptr_t ptr) {
    if (ptr != 0) {
        rb_macos_iosurface_wait_ready(ptr);
        CFRelease((IOSurfaceRef)(void *)ptr);
    }
}

bool rb_macos_iosurface_readback(uintptr_t ptr, uint32_t w, uint32_t h, uint8_t *out_rgba) {
    if (ptr == 0 || !out_rgba || w == 0 || h == 0) {
        return false;
    }
    rb_macos_iosurface_wait_ready(ptr);
    IOSurfaceRef surf = (IOSurfaceRef)(void *)ptr;
    if (IOSurfaceGetWidth(surf) < w || IOSurfaceGetHeight(surf) < h) {
        return false;
    }
    if (IOSurfaceLock(surf, kIOSurfaceLockReadOnly, NULL) != kIOReturnSuccess) {
        return false;
    }
    const uint8_t *base = (const uint8_t *)IOSurfaceGetBaseAddress(surf);
    size_t srcStride = IOSurfaceGetBytesPerRow(surf);
    size_t allocSize = IOSurfaceGetAllocSize(surf);
    if (!base || srcStride < (size_t)w * 4 || allocSize < (size_t)h * srcStride) {
        IOSurfaceUnlock(surf, kIOSurfaceLockReadOnly, NULL);
        return false;
    }
    for (uint32_t y = 0; y < h; ++y) {
        const uint32_t *srow = (const uint32_t *)(base + (size_t)y * srcStride);
        uint32_t *drow = (uint32_t *)(out_rgba + (size_t)y * (size_t)w * 4);
        for (uint32_t x = 0; x < w; ++x) {
            uint32_t px = srow[x];
            drow[x] = (px & 0x0000FF00u) | ((px & 0x00FF0000u) >> 16) | ((px & 0x000000FFu) << 16) | 0xFF000000u;
        }
    }
    IOSurfaceUnlock(surf, kIOSurfaceLockReadOnly, NULL);
    return true;
}

static bool rb_spatial_display(RbMacosCtx *ctx, id<MTLCommandBuffer> cmd,
                               id<MTLTexture> src, id<MTLTexture> dst, const RbMetalParams *params, const uint32_t *regions) {
    if (!ctx.psoSpatialDisplay || !src || !dst || src == dst) return false;
    id<MTLComputeCommandEncoder> comp = [cmd computeCommandEncoder];
    bool persistence = params->retro_effect == 11 || params->retro_effect == 12;
    NSUInteger bytes = persistence ? (NSUInteger)params->dst_w * params->dst_h * 4 : 16;
    RbMetalParams timed = *params;
    if (!ctx.displayHistory || ctx.displayHistory.length < bytes) {
        ctx.displayHistory = [ctx.device newBufferWithLength:bytes options:MTLResourceStorageModePrivate];
        if (!ctx.displayHistory) { [comp endEncoding]; return false; }
        timed.pad0 = 0;
    }
    [comp setBuffer:ctx.displayHistory offset:0 atIndex:1];
    [comp setComputePipelineState:ctx.psoSpatialDisplay];
    [comp setTexture:src atIndex:0];
    [comp setTexture:dst atIndex:1];
    [comp setBytes:regions length:12*sizeof(uint32_t) atIndex:2];
    [comp setBytes:&timed length:sizeof(timed) atIndex:0];
    [comp dispatchThreadgroups:MTLSizeMake((params->dst_w+7)/8, (params->dst_h+7)/8, 1)
         threadsPerThreadgroup:MTLSizeMake(8,8,1)];
    [comp endEncoding];
    return true;
}

static bool rb_run_sr_command(
    RbMacosCtx *ctx,
    id<MTLCommandBuffer> cmd,
    id<MTLTexture> inputTex,
    uint32_t in_w,
    uint32_t in_h,
    uint32_t out_w,
    uint32_t out_h,
    uint32_t mode,
    uint32_t sharpness,
    uint32_t retro_effect,
    uint32_t retro_strength,
    uint32_t retro_vis_w,
    uint32_t retro_vis_h,
    uint32_t step_us,
    uint32_t phase_us,
    const uint32_t *regions,
    bool prefer_native,
    uint8_t *out_rgba,
    bool *out_used_metalfx,
    uintptr_t *out_io_surface,
    uint32_t *out_io_slot
) {
    id<MTLTexture> ioTex = nil;
    IOSurfaceRef ioSurf = NULL;
    int ioSlot = 0;
    if (prefer_native) {
        if (!rb_acquire_io_slot(ctx, out_w, out_h, &ioSlot, &ioTex, &ioSurf)) {
            return false;
        }
    }

    RbMetalParams params = {
        .src_w = in_w,
        .src_h = in_h,
        .dst_w = out_w,
        .dst_h = out_h,
        .mode = mode,
        .sharpness = sharpness,
        .alpha = 0.0f,
        .split_y_px = 0,
        .retro_effect = retro_effect,
        .retro_strength = retro_strength,
        .retro_vis_w = retro_vis_w,
        .retro_vis_h = retro_vis_h,
        .flow_w = 0,
        .flow_h = 0,
        .pad0 = step_us,
        .pad1 = phase_us,
    };

    bool usedMetalFx = false;
    bool spatial = retro_effect >= 8 && retro_effect <= 13 && retro_strength > 0;
    id<MTLTexture> finalTex = prefer_native && !spatial ? ioTex : ctx.srOutTex;

    if ((mode == 0 || mode == 3) && ctx.spatialScalerObj != nil && out_w >= in_w && out_h >= in_h) {
        if (@available(macOS 13.0, *)) {
            if (prefer_native && sharpness == 0 && retro_effect == 0 && ctx.spatialScalerBgraObj != nil) {
                id<MTLFXSpatialScaler> bgraScaler = (id<MTLFXSpatialScaler>)ctx.spatialScalerBgraObj;
                if ((ioTex.usage & bgraScaler.outputTextureUsage) == bgraScaler.outputTextureUsage) {
                    bgraScaler.colorTexture = inputTex;
                    bgraScaler.inputContentWidth = in_w;
                    bgraScaler.inputContentHeight = in_h;
                    bgraScaler.outputTexture = ioTex;
                    [bgraScaler encodeToCommandBuffer:cmd];
                    usedMetalFx = true;
                    finalTex = ioTex;
                }
            }
            if (!usedMetalFx) {
                id<MTLFXSpatialScaler> scaler = (id<MTLFXSpatialScaler>)ctx.spatialScalerObj;
                scaler.colorTexture = inputTex;
                scaler.inputContentWidth = in_w;
                scaler.inputContentHeight = in_h;
                scaler.outputTexture = ctx.srOutTex;
                [scaler encodeToCommandBuffer:cmd];
                usedMetalFx = true;

                if (sharpness > 0 || retro_effect > 0 || prefer_native) {
                    id<MTLTexture> dst = prefer_native && !spatial ? ioTex : ctx.srPostTex;
                    id<MTLComputeCommandEncoder> comp = [cmd computeCommandEncoder];
                    [comp setComputePipelineState:ctx.psoRcasRetro];
                    [comp setTexture:ctx.srOutTex atIndex:0];
                    [comp setTexture:dst atIndex:1];
                    [comp setBytes:&params length:sizeof(params) atIndex:0];
                    [comp dispatchThreadgroups:MTLSizeMake((out_w + 7) / 8, (out_h + 7) / 8, 1)
                         threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                    [comp endEncoding];
                    finalTex = dst;
                }
            }
        }
    }

    if (!usedMetalFx) {
        id<MTLComputePipelineState> pso = ctx.psoEasu;
        if (mode == 1) {
            pso = ctx.psoPixelArt;
        } else if (mode == 2) {
            pso = ctx.psoBaseline;
        }
        id<MTLComputeCommandEncoder> comp = [cmd computeCommandEncoder];
        [comp setComputePipelineState:pso];
        [comp setTexture:inputTex atIndex:0];
        [comp setTexture:finalTex atIndex:1];
        [comp setBytes:&params length:sizeof(params) atIndex:0];
        [comp dispatchThreadgroups:MTLSizeMake((out_w + 7) / 8, (out_h + 7) / 8, 1)
             threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
        [comp endEncoding];
    }

    if (spatial) {
        id<MTLTexture> dest = prefer_native ? ioTex : (finalTex == ctx.srOutTex ? ctx.srPostTex : ctx.srOutTex);
        if (!rb_spatial_display(ctx, cmd, finalTex, dest, &params, regions)) return false;
        finalTex = dest;
    }
    if (!prefer_native) {
        rb_readback_tex(cmd, finalTex, ctx.srReadbackBuf, out_w, out_h);
        [cmd commit];
        [cmd waitUntilCompleted];
        if (cmd.status != MTLCommandBufferStatusCompleted) {
            return false;
        }
        memcpy(out_rgba, [ctx.srReadbackBuf contents], (size_t)out_w * (size_t)out_h * 4);
        if (out_io_surface) *out_io_surface = 0;
        if (out_io_slot) *out_io_slot = 0;
    } else {
        if (!ctx.device.hasUnifiedMemory) {
            id<MTLBlitCommandEncoder> blit = [cmd blitCommandEncoder];
            [blit synchronizeResource:ioTex];
            [blit endEncoding];
        }
        uintptr_t trackedSurf = (uintptr_t)ioSurf;
        uintptr_t cmdTag = (uintptr_t)(__bridge void *)cmd;
        rb_track_iosurface_cmd(trackedSurf, cmd);
        [cmd addCompletedHandler:^(__unused id<MTLCommandBuffer> done) {
            rb_untrack_iosurface_cmd(trackedSurf, cmdTag);
        }];
        [cmd commit];
        CFRetain(ioSurf);
        if (out_io_surface) *out_io_surface = (uintptr_t)ioSurf;
        if (out_io_slot) *out_io_slot = (uint32_t)ioSlot;
    }
    if (out_used_metalfx) *out_used_metalfx = usedMetalFx;
    return true;
}

// mode: 0 = spatial, 1 = pixel_art, 2 = baseline_bilinear (SuperRes Off), 3 = quality
bool rb_macos_upscale(
    void *raw,
    const uint8_t *in_rgba,
    uint32_t in_w,
    uint32_t in_h,
    uint32_t out_w,
    uint32_t out_h,
    uint32_t mode,
    uint32_t sharpness,
    uint32_t retro_effect,
    uint32_t retro_strength,
    uint32_t retro_vis_w,
    uint32_t retro_vis_h,
    uint32_t step_us,
    uint32_t phase_us,
    const uint32_t *regions,
    bool prefer_native,
    uint8_t *out_rgba,
    bool *out_used_metalfx,
    uintptr_t *out_io_surface,
    uint32_t *out_io_slot
) {
    if (!raw || !in_rgba || in_w == 0 || in_h == 0 || out_w == 0 || out_h == 0) {
        return false;
    }
    if (!prefer_native && !out_rgba) {
        return false;
    }
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        if (!rb_ensure_sr_resources(ctx, in_w, in_h, out_w, out_h, MTLPixelFormatRGBA8Unorm)) {
            return false;
        }
        id<MTLCommandBuffer> cmd = [ctx.queue commandBuffer];
        if (!cmd) return false;
        rb_upload_rgba_to_tex(cmd, ctx.srUploadBuf, in_rgba, in_w, in_h, ctx.srInTex);
        return rb_run_sr_command(
            ctx, cmd, ctx.srInTex, in_w, in_h, out_w, out_h,
            mode, sharpness, retro_effect, retro_strength, retro_vis_w, retro_vis_h, step_us, phase_us, regions,
            prefer_native, out_rgba, out_used_metalfx, out_io_surface, out_io_slot);
    }
}

bool rb_macos_upscale_iosurface(
    void *raw,
    uintptr_t in_surf_ptr,
    uint32_t in_w,
    uint32_t in_h,
    uint32_t out_w,
    uint32_t out_h,
    uint32_t mode,
    uint32_t sharpness,
    uint32_t retro_effect,
    uint32_t retro_strength,
    uint32_t retro_vis_w,
    uint32_t retro_vis_h,
    uint32_t step_us,
    uint32_t phase_us,
    const uint32_t *regions,
    bool prefer_native,
    uint8_t *out_rgba,
    bool *out_used_metalfx,
    uintptr_t *out_io_surface,
    uint32_t *out_io_slot
) {
    if (!raw || in_surf_ptr == 0 || in_w == 0 || in_h == 0 || out_w == 0 || out_h == 0) {
        return false;
    }
    if (!prefer_native && !out_rgba) {
        return false;
    }
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        IOSurfaceRef inSurf = (IOSurfaceRef)(void *)in_surf_ptr;
        if (!rb_ensure_sr_resources(ctx, in_w, in_h, out_w, out_h, MTLPixelFormatBGRA8Unorm)) {
            return false;
        }
        id<MTLTexture> inTex = rb_wrap_iosurface_bgra_read(ctx.device, inSurf, in_w, in_h);
        if (!inTex) {
            return false;
        }
        id<MTLCommandBuffer> cmd = [ctx.queue commandBuffer];
        if (!cmd) return false;
        return rb_run_sr_command(
            ctx, cmd, inTex, in_w, in_h, out_w, out_h,
            mode, sharpness, retro_effect, retro_strength, retro_vis_w, retro_vis_h, step_us, phase_us, regions,
            prefer_native, out_rgba, out_used_metalfx, out_io_surface, out_io_slot);
    }
}

bool rb_macos_fi_push(void *raw, const uint8_t *rgba, uint32_t w, uint32_t h) {
    if (!raw || !rgba || w == 0 || h == 0) return false;
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        if (!rb_ensure_fi_resources(ctx, w, h)) return false;

        uint32_t slot = ctx.fiSlot & 1u;
        id<MTLBuffer> upBuf = (slot == 0) ? ctx.fiUploadBuf0 : ctx.fiUploadBuf1;
        id<MTLCommandBuffer> pending = (slot == 0) ? ctx.fiPendingCmd0 : ctx.fiPendingCmd1;
        if (pending) {
            [pending waitUntilCompleted];
        }

        id<MTLTexture> targetCurr = ctx.fiPrevTex;
        id<MTLCommandBuffer> cmd = [ctx.queue commandBuffer];
        if (!cmd) return false;
        rb_upload_rgba_to_tex(cmd, upBuf, rgba, w, h, targetCurr);
        [cmd commit];

        ctx.fiPrevTex = ctx.fiCurrTex;
        ctx.fiCurrTex = targetCurr;
        ctx.fiSlot ^= 1u;
        if (slot == 0) {
            ctx.fiPendingCmd0 = cmd;
        } else {
            ctx.fiPendingCmd1 = cmd;
        }
        ctx.fiFlowDirty = YES;
        return true;
    }
}

bool rb_macos_fi_push_iosurface(void *raw, uintptr_t in_surf_ptr, uint32_t w, uint32_t h) {
    if (!raw || in_surf_ptr == 0 || w == 0 || h == 0) return false;
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        if (!rb_ensure_fi_resources(ctx, w, h)) return false;

        uint32_t slot = ctx.fiSlot & 1u;
        id<MTLCommandBuffer> pending = (slot == 0) ? ctx.fiPendingCmd0 : ctx.fiPendingCmd1;
        if (pending) {
            [pending waitUntilCompleted];
        }

        IOSurfaceRef inSurf = (IOSurfaceRef)(void *)in_surf_ptr;
        id<MTLTexture> inTex = rb_wrap_iosurface_bgra_read(ctx.device, inSurf, w, h);
        if (!inTex) return false;

        id<MTLTexture> targetCurr = ctx.fiPrevTex;
        id<MTLCommandBuffer> cmd = [ctx.queue commandBuffer];
        if (!cmd) return false;

        RbMetalParams p = {
            .src_w = w,
            .src_h = h,
            .dst_w = w,
            .dst_h = h,
            .mode = 2,
            .sharpness = 0,
            .alpha = 0.0f,
            .split_y_px = 0,
            .retro_effect = 0,
            .retro_strength = 0,
            .retro_vis_w = 0,
            .retro_vis_h = 0,
            .flow_w = 0,
            .flow_h = 0,
            .pad0 = 0,
            .pad1 = 0,
        };
        id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
        [c setComputePipelineState:ctx.psoBaseline];
        [c setTexture:inTex atIndex:0];
        [c setTexture:targetCurr atIndex:1];
        [c setBytes:&p length:sizeof(p) atIndex:0];
        [c dispatchThreadgroups:MTLSizeMake((w + 7) / 8, (h + 7) / 8, 1)
             threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
        [c endEncoding];
        [cmd commit];

        ctx.fiPrevTex = ctx.fiCurrTex;
        ctx.fiCurrTex = targetCurr;
        ctx.fiSlot ^= 1u;
        if (slot == 0) {
            ctx.fiPendingCmd0 = cmd;
        } else {
            ctx.fiPendingCmd1 = cmd;
        }
        ctx.fiFlowDirty = YES;
        return true;
    }
}

static uint32_t rb_scale_split_y(uint32_t split_y_px, uint32_t full_h, uint32_t level_h) {
    if (split_y_px == 0 || full_h == 0 || level_h == 0) return 0;
    uint32_t scaled = (uint32_t)(((uint64_t)split_y_px * level_h + full_h / 2) / full_h);
    if (scaled == 0) scaled = 1;
    if (scaled >= level_h) scaled = level_h - 1;
    return scaled;
}

bool rb_macos_fi_interp(
    void *raw,
    uint32_t w,
    uint32_t h,
    float alpha,
    uint32_t split_y_px,
    uint32_t retro_effect,
    uint32_t retro_strength,
    uint32_t retro_vis_w,
    uint32_t retro_vis_h,
    uint32_t step_us,
    uint32_t phase_us,
    const uint32_t *regions,
    bool prefer_native,
    uint8_t *out_rgba,
    uintptr_t *out_io_surface,
    uint32_t *out_io_slot
) {
    if (!raw || w == 0 || h == 0) return false;
    if (!prefer_native && !out_rgba) return false;
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        if (ctx.fiW != w || ctx.fiH != h || !ctx.fiPrevTex || !ctx.fiCurrTex) {
            return false;
        }

        id<MTLTexture> ioTex = nil;
        IOSurfaceRef ioSurf = NULL;
        int ioSlot = 0;
        if (prefer_native) {
            if (!rb_acquire_io_slot(ctx, w, h, &ioSlot, &ioTex, &ioSurf)) {
                return false;
            }
        }

        id<MTLCommandBuffer> cmd = [ctx.queue commandBuffer];
        if (!cmd) return false;

        // 仅当关键帧对更新且相位不是直出关键帧 (alpha >= 0.999) 时重算三级分层光流金字塔，同一帧对出多相位复用同一平滑光流场。
        bool didEncodeFlow = false;
        if (ctx.fiFlowDirty && alpha < 0.999f) {
            didEncodeFlow = true;
            // 1a) Full -> L2 (Luma + Opponent Chroma)
            {
                RbMetalParams p = { .src_w = w, .src_h = h, .dst_w = ctx.fiL2W, .dst_h = ctx.fiL2H };
                id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
                [c setComputePipelineState:ctx.psoDownLuma];
                [c setTexture:ctx.fiPrevTex atIndex:0];
                [c setTexture:ctx.fiCurrTex atIndex:1];
                [c setTexture:ctx.fiLumaTex2 atIndex:2];
                [c setBytes:&p length:sizeof(p) atIndex:0];
                [c dispatchThreadgroups:MTLSizeMake((ctx.fiL2W + 7) / 8, (ctx.fiL2H + 7) / 8, 1)
                     threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                [c endEncoding];
            }
            // 1b) L2 -> L1 hierarchical mip
            {
                RbMetalParams p = { .src_w = ctx.fiL2W, .src_h = ctx.fiL2H, .dst_w = ctx.fiL1W, .dst_h = ctx.fiL1H };
                id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
                [c setComputePipelineState:ctx.psoDownMip];
                [c setTexture:ctx.fiLumaTex2 atIndex:0];
                [c setTexture:ctx.fiLumaTex1 atIndex:1];
                [c setBytes:&p length:sizeof(p) atIndex:0];
                [c dispatchThreadgroups:MTLSizeMake((ctx.fiL1W + 7) / 8, (ctx.fiL1H + 7) / 8, 1)
                     threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                [c endEncoding];
            }
            // 1c) L1 -> L0 hierarchical mip
            {
                RbMetalParams p = { .src_w = ctx.fiL1W, .src_h = ctx.fiL1H, .dst_w = ctx.fiL0W, .dst_h = ctx.fiL0H };
                id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
                [c setComputePipelineState:ctx.psoDownMip];
                [c setTexture:ctx.fiLumaTex1 atIndex:0];
                [c setTexture:ctx.fiLumaTex0 atIndex:1];
                [c setBytes:&p length:sizeof(p) atIndex:0];
                [c dispatchThreadgroups:MTLSizeMake((ctx.fiL0W + 7) / 8, (ctx.fiL0H + 7) / 8, 1)
                     threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                [c endEncoding];
            }
            // 2a) L0 Wide Coarse Flow
            {
                RbMetalParams p = {
                    .src_w = w,
                    .src_h = h,
                    .dst_w = ctx.fiL0W,
                    .dst_h = ctx.fiL0H,
                    .split_y_px = rb_scale_split_y(split_y_px, h, ctx.fiL0H),
                };
                id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
                [c setComputePipelineState:ctx.psoFlowCoarse];
                [c setTexture:ctx.fiLumaTex0 atIndex:0];
                [c setTexture:ctx.fiFlowTex0 atIndex:1];
                [c setBytes:&p length:sizeof(p) atIndex:0];
                [c dispatchThreadgroups:MTLSizeMake((ctx.fiL0W + 7) / 8, (ctx.fiL0H + 7) / 8, 1)
                     threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                [c endEncoding];
            }
            // 2b) L0 Cross-Bilateral Smooth
            {
                RbMetalParams p = {
                    .src_w = w,
                    .src_h = h,
                    .dst_w = ctx.fiL0W,
                    .dst_h = ctx.fiL0H,
                    .split_y_px = rb_scale_split_y(split_y_px, h, ctx.fiL0H),
                };
                id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
                [c setComputePipelineState:ctx.psoFlowSmooth];
                [c setTexture:ctx.fiFlowTex0 atIndex:0];
                [c setTexture:ctx.fiLumaTex0 atIndex:1];
                [c setTexture:ctx.fiFlowSmooth0Tex atIndex:2];
                [c setBytes:&p length:sizeof(p) atIndex:0];
                [c dispatchThreadgroups:MTLSizeMake((ctx.fiL0W + 7) / 8, (ctx.fiL0H + 7) / 8, 1)
                     threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                [c endEncoding];
            }
            // 3a) L1 Multi-Candidate Refine
            {
                RbMetalParams p = {
                    .src_w = w,
                    .src_h = h,
                    .dst_w = ctx.fiL1W,
                    .dst_h = ctx.fiL1H,
                    .mode = 0u,
                    .split_y_px = rb_scale_split_y(split_y_px, h, ctx.fiL1H),
                    .flow_w = ctx.fiL0W,
                    .flow_h = ctx.fiL0H,
                };
                id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
                [c setComputePipelineState:ctx.psoFlowRefine];
                [c setTexture:ctx.fiLumaTex1 atIndex:0];
                [c setTexture:ctx.fiFlowSmooth0Tex atIndex:1];
                [c setTexture:ctx.fiFlowTex1 atIndex:2];
                [c setBytes:&p length:sizeof(p) atIndex:0];
                [c dispatchThreadgroups:MTLSizeMake((ctx.fiL1W + 7) / 8, (ctx.fiL1H + 7) / 8, 1)
                     threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                [c endEncoding];
            }
            // 3b) L1 Cross-Bilateral Smooth
            {
                RbMetalParams p = {
                    .src_w = w,
                    .src_h = h,
                    .dst_w = ctx.fiL1W,
                    .dst_h = ctx.fiL1H,
                    .split_y_px = rb_scale_split_y(split_y_px, h, ctx.fiL1H),
                };
                id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
                [c setComputePipelineState:ctx.psoFlowSmooth];
                [c setTexture:ctx.fiFlowTex1 atIndex:0];
                [c setTexture:ctx.fiLumaTex1 atIndex:1];
                [c setTexture:ctx.fiFlowSmooth1Tex atIndex:2];
                [c setBytes:&p length:sizeof(p) atIndex:0];
                [c dispatchThreadgroups:MTLSizeMake((ctx.fiL1W + 7) / 8, (ctx.fiL1H + 7) / 8, 1)
                     threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                [c endEncoding];
            }
            // 4a) L2 Sub-pixel Parabolic Refine (1/2 full res)
            {
                RbMetalParams p = {
                    .src_w = w,
                    .src_h = h,
                    .dst_w = ctx.fiL2W,
                    .dst_h = ctx.fiL2H,
                    .mode = 1u,
                    .split_y_px = rb_scale_split_y(split_y_px, h, ctx.fiL2H),
                    .flow_w = ctx.fiL1W,
                    .flow_h = ctx.fiL1H,
                };
                id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
                [c setComputePipelineState:ctx.psoFlowRefine];
                [c setTexture:ctx.fiLumaTex2 atIndex:0];
                [c setTexture:ctx.fiFlowSmooth1Tex atIndex:1];
                [c setTexture:ctx.fiFlowTex2 atIndex:2];
                [c setBytes:&p length:sizeof(p) atIndex:0];
                [c dispatchThreadgroups:MTLSizeMake((ctx.fiL2W + 7) / 8, (ctx.fiL2H + 7) / 8, 1)
                     threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                [c endEncoding];
            }
            // 4b) L2 Edge-Preserving Consensus Smooth (single fast pass)
            {
                RbMetalParams p = {
                    .src_w = w,
                    .src_h = h,
                    .dst_w = ctx.fiL2W,
                    .dst_h = ctx.fiL2H,
                    .split_y_px = rb_scale_split_y(split_y_px, h, ctx.fiL2H),
                };
                id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
                [c setComputePipelineState:ctx.psoFlowSmooth];
                [c setTexture:ctx.fiFlowTex2 atIndex:0];
                [c setTexture:ctx.fiLumaTex2 atIndex:1];
                [c setTexture:ctx.fiFlowSmoothTex atIndex:2];
                [c setBytes:&p length:sizeof(p) atIndex:0];
                [c dispatchThreadgroups:MTLSizeMake((ctx.fiL2W + 7) / 8, (ctx.fiL2H + 7) / 8, 1)
                     threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                [c endEncoding];
            }
        }

        bool spatial = retro_effect >= 8 && retro_effect <= 13 && retro_strength > 0;
        bool single_crt_inline = (w >= 640u && h >= 400u && retro_effect == 10u && retro_strength > 0u
            && split_y_px == 0u && regions != NULL && regions[0] == 0u && regions[1] == 0u
            && regions[2] == w && regions[3] == h && regions[6] == 0u && regions[10] == 0u);
        bool post_spatial = spatial && !single_crt_inline;
        id<MTLTexture> dstTex = prefer_native && !post_spatial ? ioTex : ctx.fiOutTex;
        {
            RbMetalParams params = {
                .src_w = w,
                .src_h = h,
                .dst_w = w,
                .dst_h = h,
                .mode = single_crt_inline ? 4u : 3u,
                .sharpness = 0,
                .alpha = alpha,
                .split_y_px = split_y_px,
                .retro_effect = retro_effect,
                .retro_strength = retro_strength,
                .retro_vis_w = retro_vis_w,
                .retro_vis_h = retro_vis_h,
                .flow_w = ctx.fiL2W,
                .flow_h = ctx.fiL2H,
                .pad0 = step_us,
                .pad1 = phase_us,
            };
            if (alpha >= 0.999f && post_spatial) {
                id<MTLTexture> dest = prefer_native ? ioTex : (ctx.fiSpatialTex ?: (ctx.fiSpatialTex = rb_make_private_tex(ctx.device, w, h, MTLTextureUsageShaderWrite)));
                if (!rb_spatial_display(ctx, cmd, ctx.fiCurrTex, dest, &params, regions)) return false;
                dstTex = dest;
            } else {
                id<MTLComputeCommandEncoder> comp = [cmd computeCommandEncoder];
                [comp setComputePipelineState:ctx.psoWarpPresent];
                [comp setTexture:ctx.fiPrevTex atIndex:0];
                [comp setTexture:ctx.fiCurrTex atIndex:1];
                [comp setTexture:ctx.fiFlowSmoothTex atIndex:2];
                [comp setTexture:dstTex atIndex:3];
                [comp setBytes:&params length:sizeof(params) atIndex:0];
                [comp dispatchThreadgroups:MTLSizeMake((w + 7) / 8, (h + 7) / 8, 1)
                     threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                [comp endEncoding];
                if (post_spatial) {
                    if (!prefer_native && !ctx.fiSpatialTex) {
                        ctx.fiSpatialTex = rb_make_private_tex(ctx.device, w, h, MTLTextureUsageShaderWrite);
                    }
                    id<MTLTexture> dest = prefer_native ? ioTex : ctx.fiSpatialTex;
                    if (!rb_spatial_display(ctx, cmd, dstTex, dest, &params, regions)) return false;
                    dstTex = dest;
                }
            }
        }

        if (!prefer_native) {
            rb_readback_tex(cmd, dstTex, ctx.fiReadbackBuf, w, h);
            [cmd commit];
            [cmd waitUntilCompleted];
            if (cmd.status != MTLCommandBufferStatusCompleted) {
                return false;
            }
            if (didEncodeFlow) {
                ctx.fiFlowDirty = NO;
            }
            memcpy(out_rgba, [ctx.fiReadbackBuf contents], (size_t)w * (size_t)h * 4);
            if (out_io_surface) *out_io_surface = 0;
            if (out_io_slot) *out_io_slot = 0;
        } else {
            if (!ctx.device.hasUnifiedMemory) {
                id<MTLBlitCommandEncoder> blit = [cmd blitCommandEncoder];
                [blit synchronizeResource:ioTex];
                [blit endEncoding];
            }
            uintptr_t trackedSurf = (uintptr_t)ioSurf;
            uintptr_t cmdTag = (uintptr_t)(__bridge void *)cmd;
            rb_track_iosurface_cmd(trackedSurf, cmd);
            [cmd addCompletedHandler:^(__unused id<MTLCommandBuffer> done) {
                rb_untrack_iosurface_cmd(trackedSurf, cmdTag);
            }];
            [cmd commit];
            if (didEncodeFlow) {
                ctx.fiFlowDirty = NO;
            }
            CFRetain(ioSurf);
            if (out_io_surface) *out_io_surface = (uintptr_t)ioSurf;
            if (out_io_slot) *out_io_slot = (uint32_t)ioSlot;
        }
        return true;
    }
}

void rb_macos_fi_reset(void *raw) {
    if (!raw) return;
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        if (ctx.fiPendingCmd0) {
            [ctx.fiPendingCmd0 waitUntilCompleted];
            ctx.fiPendingCmd0 = nil;
        }
        if (ctx.fiPendingCmd1) {
            [ctx.fiPendingCmd1 waitUntilCompleted];
            ctx.fiPendingCmd1 = nil;
        }
        ctx.fiFlowDirty = YES;
    }
}

bool rb_macos_iosurface_probe_64x64(
    void *raw,
    uintptr_t io_surface_ptr,
    uint32_t w,
    uint32_t h,
    uint32_t *out_pixels_4096,
    uint8_t *out_luma_256
) {
    if (!raw || !io_surface_ptr || w == 0 || h == 0 || !out_pixels_4096 || !out_luma_256) {
        return false;
    }
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        if (!ctx.psoProbe64) return false;
        if (!ctx.probePixelBuf) {
            ctx.probePixelBuf = [ctx.device newBufferWithLength:4096u * sizeof(uint32_t)
                                                       options:MTLResourceStorageModeShared];
        }
        if (!ctx.probeLumaBuf) {
            ctx.probeLumaBuf = [ctx.device newBufferWithLength:256u
                                                      options:MTLResourceStorageModeShared];
        }
        if (!ctx.probePixelBuf || !ctx.probeLumaBuf) return false;

        IOSurfaceRef surf = (IOSurfaceRef)io_surface_ptr;
        rb_macos_iosurface_wait_ready(io_surface_ptr);
        id<MTLTexture> inTex = rb_wrap_iosurface_bgra_read(ctx.device, surf, w, h);
        if (!inTex) return false;

        RbMetalParams p = {0};
        p.src_w = w;
        p.src_h = h;
        id<MTLCommandBuffer> cmd = [ctx.queue commandBuffer];
        if (!cmd) return false;
        id<MTLComputeCommandEncoder> c = [cmd computeCommandEncoder];
        [c setComputePipelineState:ctx.psoProbe64];
        [c setTexture:inTex atIndex:0];
        [c setBuffer:ctx.probePixelBuf offset:0 atIndex:0];
        [c setBuffer:ctx.probeLumaBuf offset:0 atIndex:1];
        [c setBytes:&p length:sizeof(p) atIndex:2];
        [c dispatchThreadgroups:MTLSizeMake(8, 8, 1) threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
        [c endEncoding];
        [cmd commit];
        [cmd waitUntilCompleted];
        if (cmd.status == MTLCommandBufferStatusError) {
            return false;
        }
        memcpy(out_pixels_4096, ctx.probePixelBuf.contents, 4096u * sizeof(uint32_t));
        memcpy(out_luma_256, ctx.probeLumaBuf.contents, 256u);
        return true;
    }
}

static _Atomic double g_cached_nsscreen_max_hz = 0.0;
static _Atomic bool g_nsscreen_refresh_scheduled = false;
static _Atomic uint64_t g_display_max_fps_ts_ns = 0;
static _Atomic double g_display_max_fps_cached = 0.0;

static void rb_schedule_main_screen_probe(void) {
    if (atomic_exchange(&g_nsscreen_refresh_scheduled, true)) {
        return;
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            double maxHz = 0.0;
            for (NSScreen *screen in [NSScreen screens]) {
                if (@available(macOS 12.0, *)) {
                    double r = (double)[screen maximumFramesPerSecond];
                    if (r > maxHz) maxHz = r;
                }
            }
            if (maxHz >= 24.0 && maxHz <= 360.0) {
                atomic_store(&g_cached_nsscreen_max_hz, maxHz);
            }
            atomic_store(&g_nsscreen_refresh_scheduled, false);
        }
    });
}

double rb_macos_display_max_fps(void) {
    uint64_t now_ns = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    uint64_t prev_ns = atomic_load(&g_display_max_fps_ts_ns);
    double cached = atomic_load(&g_display_max_fps_cached);
    if (cached >= 24.0 && prev_ns > 0 && now_ns >= prev_ns && (now_ns - prev_ns) < 2000000000ULL) {
        return cached;
    }
    @autoreleasepool {
        double maxHz = atomic_load(&g_cached_nsscreen_max_hz);

        // 查询全部活跃显示器，避免主屏是 60Hz 而外接游戏屏是 120/144/240Hz 时误判。
        CGDirectDisplayID displays[16];
        uint32_t displayCount = 0;
        if (CGGetActiveDisplayList(16, displays, &displayCount) != kCGErrorSuccess || displayCount == 0) {
            displays[0] = CGMainDisplayID();
            displayCount = 1;
        }
        for (uint32_t d = 0; d < displayCount; ++d) {
            CGDirectDisplayID display = displays[d];
            CGDisplayModeRef currentMode = CGDisplayCopyDisplayMode(display);
            if (currentMode) {
                double r = CGDisplayModeGetRefreshRate(currentMode);
                if (r > maxHz) maxHz = r;
                size_t curW = CGDisplayModeGetPixelWidth(currentMode);
                size_t curH = CGDisplayModeGetPixelHeight(currentMode);
                CFArrayRef allModes = CGDisplayCopyAllDisplayModes(display, NULL);
                if (allModes) {
                    CFIndex count = CFArrayGetCount(allModes);
                    for (CFIndex i = 0; i < count; ++i) {
                        CGDisplayModeRef mode = (CGDisplayModeRef)CFArrayGetValueAtIndex(allModes, i);
                        if (CGDisplayModeGetPixelWidth(mode) == curW && CGDisplayModeGetPixelHeight(mode) == curH) {
                            double mr = CGDisplayModeGetRefreshRate(mode);
                            if (mr > maxHz) maxHz = mr;
                        }
                    }
                    CFRelease(allModes);
                }
                CGDisplayModeRelease(currentMode);
            }
        }

        if ([NSThread isMainThread]) {
            for (NSScreen *screen in [NSScreen screens]) {
                if (@available(macOS 12.0, *)) {
                    double r = (double)[screen maximumFramesPerSecond];
                    if (r > maxHz) maxHz = r;
                }
            }
            if (maxHz >= 24.0 && maxHz <= 360.0) {
                atomic_store(&g_cached_nsscreen_max_hz, maxHz);
            }
        } else {
            rb_schedule_main_screen_probe();
        }
        double finalHz = (maxHz >= 24.0 && maxHz <= 360.0) ? maxHz : 60.0;
        atomic_store(&g_display_max_fps_cached, finalHz);
        atomic_store(&g_display_max_fps_ts_ns, now_ns);
        return finalHz;
    }
}

uint32_t rb_macos_thermal_state(void) {
    @autoreleasepool {
        switch ([[NSProcessInfo processInfo] thermalState]) {
            case NSProcessInfoThermalStateNominal: return 0;
            case NSProcessInfoThermalStateFair: return 1;
            case NSProcessInfoThermalStateSerious: return 2;
            case NSProcessInfoThermalStateCritical: return 3;
            default: return 0;
        }
    }
}

bool rb_macos_low_power_mode(void) {
    @autoreleasepool {
        if (@available(macOS 12.0, *)) {
            return [[NSProcessInfo processInfo] isLowPowerModeEnabled];
        }
        return false;
    }
}
