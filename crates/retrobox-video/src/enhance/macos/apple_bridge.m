// macOS 画质增强原生桥接：MetalFX Spatial Scaler + Metal Compute 2D超分/光流插帧 + 刷新率与热状态探测。
// 遵循无阻塞设计：所有初始化与命令提交均可在专用增强工作线程安全执行；MetalFX 通过 dlopen 动态加载，
// 并结合 @available 保护，确保在任意 macOS 部署目标下零编译警告与安全降级。

#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <MetalFX/MetalFX.h>
#import <CoreGraphics/CoreGraphics.h>
#import <AppKit/AppKit.h>
#import <objc/message.h>
#include <dlfcn.h>
#include <stdint.h>
#include <stdbool.h>
#include <string.h>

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
"    int2 base = int2(floor(xy - 0.5f));\n"
"    float2 f = fract(xy - 0.5f);\n"
"    int max_y = int(p.src.y) - 1;\n"
"\n"
"    float3 c00 = fetch_rgba(in_tex, base, 0, max_y, p.src).rgb;\n"
"    float3 c10 = fetch_rgba(in_tex, base + int2(1, 0), 0, max_y, p.src).rgb;\n"
"    float3 c01 = fetch_rgba(in_tex, base + int2(0, 1), 0, max_y, p.src).rgb;\n"
"    float3 c11 = fetch_rgba(in_tex, base + int2(1, 1), 0, max_y, p.src).rgb;\n"
"    float3 min4 = min(min(c00, c10), min(c01, c11));\n"
"    float3 max4 = max(max(c00, c10), max(c01, c11));\n"
"\n"
"    float gx = (luma3(c10) - luma3(c00)) + (luma3(c11) - luma3(c01));\n"
"    float gy = (luma3(c01) - luma3(c00)) + (luma3(c11) - luma3(c10));\n"
"    float glen = sqrt(gx * gx + gy * gy) + 1e-4f;\n"
"    float2 dir = float2(-gy / glen, gx / glen);\n"
"    float2 perp_dir = float2(-dir.y, dir.x);\n"
"    float stretch = 1.0f + clamp(glen * 1.8f, 0.0f, 1.0f) * 0.65f;\n"
"\n"
"    float3 acc = float3(0.0f);\n"
"    float wsum = 0.0f;\n"
"    for (int oy = -1; oy <= 2; ++oy) {\n"
"        for (int ox = -1; ox <= 2; ++ox) {\n"
"            if ((ox == -1 || ox == 2) && (oy == -1 || oy == 2)) continue;\n"
"            float2 dp = float2(float(ox) - f.x, float(oy) - f.y);\n"
"            float proj = dot(dp, dir) / stretch;\n"
"            float perp = dot(dp, perp_dir) * stretch;\n"
"            float w = max(0.0f, 1.0f - (proj * proj + perp * perp) * 0.42f);\n"
"            float wt = w * w;\n"
"            acc += fetch_rgba(in_tex, base + int2(ox, oy), 0, max_y, p.src).rgb * wt;\n"
"            wsum += wt;\n"
"        }\n"
"    }\n"
"    float3 out = clamp(acc / max(wsum, 1e-5f), min4, max4);\n"
"\n"
"    float sharp = float(p.sharpness) * 0.0085f;\n"
"    if (sharp > 0.001f) {\n"
"        int2 ip = int2(floor(xy));\n"
"        float3 n = fetch_rgba(in_tex, ip + int2(0, -1), 0, max_y, p.src).rgb;\n"
"        float3 s = fetch_rgba(in_tex, ip + int2(0, 1), 0, max_y, p.src).rgb;\n"
"        float3 w = fetch_rgba(in_tex, ip + int2(-1, 0), 0, max_y, p.src).rgb;\n"
"        float3 e = fetch_rgba(in_tex, ip + int2(1, 0), 0, max_y, p.src).rgb;\n"
"        float3 blur = (n + s + w + e) * 0.25f;\n"
"        out = clamp(out + (out - blur) * sharp, min4, max4);\n"
"    }\n"
"    out_tex.write(float4(clamp(out, 0.0f, 1.0f), 1.0f), gid);\n"
"}\n"
"\n"
"kernel void rcas_sharpen(\n"
"    texture2d<float, access::read> in_tex [[texture(0)]],\n"
"    texture2d<float, access::write> out_tex [[texture(1)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.dst.x || gid.y >= p.dst.y) return;\n"
"    int2 ip = int2(gid);\n"
"    int max_y = int(p.dst.y) - 1;\n"
"    float3 c = fetch_rgba(in_tex, ip, 0, max_y, p.dst).rgb;\n"
"    float sharp = float(p.sharpness) * 0.0085f;\n"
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
"    out_tex.write(float4(clamp(c, 0.0f, 1.0f), 1.0f), gid);\n"
"}\n"
"\n"
"kernel void mcfi_optical_flow(\n"
"    texture2d<float, access::read> prev_tex [[texture(0)]],\n"
"    texture2d<float, access::read> curr_tex [[texture(1)]],\n"
"    texture2d<float, access::write> out_tex [[texture(2)]],\n"
"    constant EnhanceParams &p [[buffer(0)]],\n"
"    uint2 gid [[thread_position_in_grid]])\n"
"{\n"
"    if (gid.x >= p.src.x || gid.y >= p.src.y) return;\n"
"    int2 ip = int2(gid);\n"
"    bool split_on = p.split_y_px > 0u;\n"
"    int min_y = (split_on && gid.y >= p.split_y_px) ? int(p.split_y_px) : 0;\n"
"    int max_y = (split_on && gid.y < p.split_y_px) ? int(p.split_y_px) - 1 : int(p.src.y) - 1;\n"
"\n"
"    float zero_sad = 0.0f;\n"
"    for (int sy = -1; sy <= 1; ++sy) {\n"
"        for (int sx = -1; sx <= 1; ++sx) {\n"
"            float3 a = fetch_rgba(prev_tex, ip + int2(sx, sy), min_y, max_y, p.src).rgb;\n"
"            float3 b = fetch_rgba(curr_tex, ip + int2(sx, sy), min_y, max_y, p.src).rgb;\n"
"            zero_sad += fabs(luma3(a) - luma3(b));\n"
"        }\n"
"    }\n"
"\n"
"    int2 best_v = int2(0, 0);\n"
"    float best_sad = zero_sad;\n"
"    int step = (p.src.x > 640u) ? 2 : 1;\n"
"    if (zero_sad > 0.04f) {\n"
"        for (int vy = -5; vy <= 5; ++vy) {\n"
"            for (int vx = -5; vx <= 5; ++vx) {\n"
"                if (vx == 0 && vy == 0) continue;\n"
"                int2 dv = int2(vx * step, vy * step);\n"
"                float sad = 0.008f * float(abs(vx) + abs(vy));\n"
"                for (int sy = -1; sy <= 1; ++sy) {\n"
"                    for (int sx = -1; sx <= 1; ++sx) {\n"
"                        int2 p0 = ip + int2(sx, sy) - int2(round(float2(dv) * p.alpha));\n"
"                        int2 p1 = ip + int2(sx, sy) + int2(round(float2(dv) * (1.0f - p.alpha)));\n"
"                        float3 a = fetch_rgba(prev_tex, p0, min_y, max_y, p.src).rgb;\n"
"                        float3 b = fetch_rgba(curr_tex, p1, min_y, max_y, p.src).rgb;\n"
"                        sad += fabs(luma3(a) - luma3(b));\n"
"                    }\n"
"                }\n"
"                if (sad < best_sad) {\n"
"                    best_sad = sad;\n"
"                    best_v = dv;\n"
"                }\n"
"            }\n"
"        }\n"
"    }\n"
"\n"
"    int2 p0 = ip - int2(round(float2(best_v) * p.alpha));\n"
"    int2 p1 = ip + int2(round(float2(best_v) * (1.0f - p.alpha)));\n"
"    float3 c0 = fetch_rgba(prev_tex, p0, min_y, max_y, p.src).rgb;\n"
"    float3 c1 = fetch_rgba(curr_tex, p1, min_y, max_y, p.src).rgb;\n"
"    float3 warped = mix(c0, c1, p.alpha);\n"
"\n"
"    float conf = 1.0f - smoothstep(0.35f, 1.45f, best_sad / 9.0f);\n"
"    float3 fallback = mix(\n"
"        fetch_rgba(prev_tex, ip, min_y, max_y, p.src).rgb,\n"
"        fetch_rgba(curr_tex, ip, min_y, max_y, p.src).rgb,\n"
"        p.alpha\n"
"    );\n"
"    float3 final_rgb = mix(fallback, warped, conf);\n"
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
} RbMetalParams;

@interface RbMacosCtx : NSObject
@property (nonatomic, strong) id<MTLDevice> device;
@property (nonatomic, strong) id<MTLCommandQueue> queue;
@property (nonatomic, strong) id<MTLLibrary> library;
@property (nonatomic, strong) id<MTLComputePipelineState> psoPixelArt;
@property (nonatomic, strong) id<MTLComputePipelineState> psoEasu;
@property (nonatomic, strong) id<MTLComputePipelineState> psoRcas;
@property (nonatomic, strong) id<MTLComputePipelineState> psoMcfi;

@property (nonatomic, assign) BOOL hasMetalFxSpatial;
@property (nonatomic, assign) BOOL hasMetalFxFrameInterp;

// Super-Resolution 缓存池
@property (nonatomic, assign) uint32_t srInW;
@property (nonatomic, assign) uint32_t srInH;
@property (nonatomic, assign) uint32_t srOutW;
@property (nonatomic, assign) uint32_t srOutH;
@property (nonatomic, strong) id<NSObject> spatialScalerObj;
@property (nonatomic, strong) id<MTLTexture> srInTex;
@property (nonatomic, strong) id<MTLTexture> srOutTex;
@property (nonatomic, strong) id<MTLTexture> srSharpTex;
@property (nonatomic, strong) id<MTLBuffer> srUploadBuf;
@property (nonatomic, strong) id<MTLBuffer> srReadbackBuf;

// Frame Interpolation 缓存池
@property (nonatomic, assign) uint32_t fiW;
@property (nonatomic, assign) uint32_t fiH;
@property (nonatomic, assign) uint32_t fiSlot;
@property (nonatomic, strong) id<MTLTexture> fiPrevTex;
@property (nonatomic, strong) id<MTLTexture> fiCurrTex;
@property (nonatomic, strong) id<MTLTexture> fiOutTex;
@property (nonatomic, strong) id<MTLBuffer> fiUploadBuf0;
@property (nonatomic, strong) id<MTLBuffer> fiUploadBuf1;
@property (nonatomic, strong) id<MTLCommandBuffer> fiPendingCmd0;
@property (nonatomic, strong) id<MTLCommandBuffer> fiPendingCmd1;
@property (nonatomic, strong) id<MTLBuffer> fiReadbackBuf;
@end

@implementation RbMacosCtx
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

static id<MTLTexture> rb_make_private_tex(id<MTLDevice> dev, uint32_t w, uint32_t h, MTLTextureUsage usage) {
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
                                                                                    width:w
                                                                                   height:h
                                                                                mipmapped:NO];
    desc.storageMode = MTLStorageModePrivate;
    desc.usage = usage;
    return [dev newTextureWithDescriptor:desc];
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

static bool rb_ensure_sr_resources(RbMacosCtx *ctx, uint32_t inW, uint32_t inH, uint32_t outW, uint32_t outH) {
    if (ctx.srInW == inW && ctx.srInH == inH && ctx.srOutW == outW && ctx.srOutH == outH && ctx.srOutTex != nil) {
        return true;
    }

    ctx.spatialScalerObj = nil;
    MTLTextureUsage inUsage = MTLTextureUsageShaderRead;
    MTLTextureUsage outUsage = MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite | MTLTextureUsageRenderTarget;

    if (@available(macOS 13.0, *)) {
        Class cls = NSClassFromString(@"MTLFXSpatialScalerDescriptor");
        if (ctx.hasMetalFxSpatial && cls != Nil) {
            MTLFXSpatialScalerDescriptor *desc = [[cls alloc] init];
            desc.colorTextureFormat = MTLPixelFormatRGBA8Unorm;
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
                ctx.spatialScalerObj = scaler;
            }
        }
    }

    id<MTLTexture> inTex = rb_make_private_tex(ctx.device, inW, inH, inUsage);
    id<MTLTexture> outTex = rb_make_private_tex(ctx.device, outW, outH, outUsage);
    id<MTLTexture> sharpTex = rb_make_private_tex(ctx.device, outW, outH, MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite);
    size_t inBytes = (size_t)inW * (size_t)inH * 4;
    size_t outBytes = (size_t)outW * (size_t)outH * 4;
    id<MTLBuffer> upBuf = [ctx.device newBufferWithLength:inBytes options:MTLResourceStorageModeShared];
    id<MTLBuffer> rdBuf = [ctx.device newBufferWithLength:outBytes options:MTLResourceStorageModeShared];
    if (!inTex || !outTex || !sharpTex || !upBuf || !rdBuf) {
        return false;
    }

    ctx.srInW = inW;
    ctx.srInH = inH;
    ctx.srOutW = outW;
    ctx.srOutH = outH;
    ctx.srInTex = inTex;
    ctx.srOutTex = outTex;
    ctx.srSharpTex = sharpTex;
    ctx.srUploadBuf = upBuf;
    ctx.srReadbackBuf = rdBuf;
    return true;
}

static bool rb_ensure_fi_resources(RbMacosCtx *ctx, uint32_t w, uint32_t h) {
    if (ctx.fiW == w && ctx.fiH == h && ctx.fiCurrTex != nil && ctx.fiPrevTex != nil) {
        return true;
    }
    id<MTLTexture> t0 = rb_make_private_tex(ctx.device, w, h, MTLTextureUsageShaderRead);
    id<MTLTexture> t1 = rb_make_private_tex(ctx.device, w, h, MTLTextureUsageShaderRead);
    id<MTLTexture> outTex = rb_make_private_tex(ctx.device, w, h, MTLTextureUsageShaderWrite);
    size_t bytes = (size_t)w * (size_t)h * 4;
    id<MTLBuffer> u0 = [ctx.device newBufferWithLength:bytes options:MTLResourceStorageModeShared];
    id<MTLBuffer> u1 = [ctx.device newBufferWithLength:bytes options:MTLResourceStorageModeShared];
    id<MTLBuffer> rd = [ctx.device newBufferWithLength:bytes options:MTLResourceStorageModeShared];
    if (!t0 || !t1 || !outTex || !u0 || !u1 || !rd) {
        return false;
    }
    ctx.fiW = w;
    ctx.fiH = h;
    ctx.fiSlot = 0;
    ctx.fiPrevTex = t0;
    ctx.fiCurrTex = t1;
    ctx.fiOutTex = outTex;
    ctx.fiUploadBuf0 = u0;
    ctx.fiUploadBuf1 = u1;
    ctx.fiPendingCmd0 = nil;
    ctx.fiPendingCmd1 = nil;
    ctx.fiReadbackBuf = rd;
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
        ctx.psoPixelArt = rb_make_pso(device, lib, @"pixel_art_sr");
        ctx.psoEasu = rb_make_pso(device, lib, @"easu_spatial_sr");
        ctx.psoRcas = rb_make_pso(device, lib, @"rcas_sharpen");
        ctx.psoMcfi = rb_make_pso(device, lib, @"mcfi_optical_flow");
        if (!ctx.psoPixelArt || !ctx.psoEasu || !ctx.psoRcas || !ctx.psoMcfi) {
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
        ctx.spatialScalerObj = nil;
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

// mode: 0 = spatial (MetalFX 优先，不可用时回退 EASU), 1 = pixel_art
bool rb_macos_upscale(
    void *raw,
    const uint8_t *in_rgba,
    uint32_t in_w,
    uint32_t in_h,
    uint32_t out_w,
    uint32_t out_h,
    uint32_t mode,
    uint32_t sharpness,
    uint8_t *out_rgba,
    bool *out_used_metalfx
) {
    if (!raw || !in_rgba || !out_rgba || in_w == 0 || in_h == 0 || out_w == 0 || out_h == 0) {
        return false;
    }
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        if (!rb_ensure_sr_resources(ctx, in_w, in_h, out_w, out_h)) {
            return false;
        }

        id<MTLCommandBuffer> cmd = [ctx.queue commandBuffer];
        if (!cmd) return false;
        rb_upload_rgba_to_tex(cmd, ctx.srUploadBuf, in_rgba, in_w, in_h, ctx.srInTex);

        RbMetalParams params = {
            .src_w = in_w,
            .src_h = in_h,
            .dst_w = out_w,
            .dst_h = out_h,
            .mode = mode,
            .sharpness = sharpness,
            .alpha = 0.0f,
            .split_y_px = 0,
        };

        bool usedMetalFx = false;
        id<MTLTexture> finalTex = ctx.srOutTex;

        if (mode != 1 && ctx.spatialScalerObj != nil) {
            if (@available(macOS 13.0, *)) {
                id<MTLFXSpatialScaler> scaler = (id<MTLFXSpatialScaler>)ctx.spatialScalerObj;
                scaler.colorTexture = ctx.srInTex;
                scaler.inputContentWidth = in_w;
                scaler.inputContentHeight = in_h;
                scaler.outputTexture = ctx.srOutTex;
                [scaler encodeToCommandBuffer:cmd];
                usedMetalFx = true;

                if (sharpness > 0) {
                    id<MTLComputeCommandEncoder> comp = [cmd computeCommandEncoder];
                    [comp setComputePipelineState:ctx.psoRcas];
                    [comp setTexture:ctx.srOutTex atIndex:0];
                    [comp setTexture:ctx.srSharpTex atIndex:1];
                    [comp setBytes:&params length:sizeof(params) atIndex:0];
                    [comp dispatchThreadgroups:MTLSizeMake((out_w + 7) / 8, (out_h + 7) / 8, 1)
                         threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                    [comp endEncoding];
                    finalTex = ctx.srSharpTex;
                }
            }
        }

        if (!usedMetalFx) {
            id<MTLComputeCommandEncoder> comp = [cmd computeCommandEncoder];
            [comp setComputePipelineState:(mode == 1 ? ctx.psoPixelArt : ctx.psoEasu)];
            [comp setTexture:ctx.srInTex atIndex:0];
            [comp setTexture:ctx.srOutTex atIndex:1];
            [comp setBytes:&params length:sizeof(params) atIndex:0];
            [comp dispatchThreadgroups:MTLSizeMake((out_w + 7) / 8, (out_h + 7) / 8, 1)
                 threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
            [comp endEncoding];
            finalTex = ctx.srOutTex;
        }

        rb_readback_tex(cmd, finalTex, ctx.srReadbackBuf, out_w, out_h);
        [cmd commit];
        [cmd waitUntilCompleted];
        if (cmd.status != MTLCommandBufferStatusCompleted) {
            return false;
        }

        memcpy(out_rgba, [ctx.srReadbackBuf contents], (size_t)out_w * (size_t)out_h * 4);
        if (out_used_metalfx) *out_used_metalfx = usedMetalFx;
        return true;
    }
}

bool rb_macos_fi_push(void *raw, const uint8_t *rgba, uint32_t w, uint32_t h) {
    if (!raw || !rgba || w == 0 || h == 0) return false;
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        if (!rb_ensure_fi_resources(ctx, w, h)) return false;

        // O(1) 交换前后关键帧纹理引用，随后把新帧异步写入新 currTex
        id<MTLTexture> oldPrev = ctx.fiPrevTex;
        ctx.fiPrevTex = ctx.fiCurrTex;
        ctx.fiCurrTex = oldPrev;

        uint32_t slot = ctx.fiSlot & 1u;
        ctx.fiSlot ^= 1u;
        id<MTLBuffer> upBuf = (slot == 0) ? ctx.fiUploadBuf0 : ctx.fiUploadBuf1;
        id<MTLCommandBuffer> pending = (slot == 0) ? ctx.fiPendingCmd0 : ctx.fiPendingCmd1;
        if (pending) {
            [pending waitUntilCompleted];
        }

        id<MTLCommandBuffer> cmd = [ctx.queue commandBuffer];
        if (!cmd) return false;
        rb_upload_rgba_to_tex(cmd, upBuf, rgba, w, h, ctx.fiCurrTex);
        [cmd commit];
        if (slot == 0) {
            ctx.fiPendingCmd0 = cmd;
        } else {
            ctx.fiPendingCmd1 = cmd;
        }
        return true;
    }
}

bool rb_macos_fi_interp(
    void *raw,
    uint32_t w,
    uint32_t h,
    float alpha,
    uint32_t split_y_px,
    uint8_t *out_rgba
) {
    if (!raw || !out_rgba || w == 0 || h == 0) return false;
    @autoreleasepool {
        RbMacosCtx *ctx = (__bridge RbMacosCtx *)raw;
        if (ctx.fiW != w || ctx.fiH != h || !ctx.fiPrevTex || !ctx.fiCurrTex) {
            return false;
        }

        id<MTLCommandBuffer> cmd = [ctx.queue commandBuffer];
        if (!cmd) return false;

        RbMetalParams params = {
            .src_w = w,
            .src_h = h,
            .dst_w = w,
            .dst_h = h,
            .mode = 3,
            .sharpness = 0,
            .alpha = alpha,
            .split_y_px = split_y_px,
        };

        id<MTLComputeCommandEncoder> comp = [cmd computeCommandEncoder];
        [comp setComputePipelineState:ctx.psoMcfi];
        [comp setTexture:ctx.fiPrevTex atIndex:0];
        [comp setTexture:ctx.fiCurrTex atIndex:1];
        [comp setTexture:ctx.fiOutTex atIndex:2];
        [comp setBytes:&params length:sizeof(params) atIndex:0];
        [comp dispatchThreadgroups:MTLSizeMake((w + 7) / 8, (h + 7) / 8, 1)
             threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
        [comp endEncoding];

        rb_readback_tex(cmd, ctx.fiOutTex, ctx.fiReadbackBuf, w, h);
        [cmd commit];
        [cmd waitUntilCompleted];
        if (cmd.status != MTLCommandBufferStatusCompleted) {
            return false;
        }
        memcpy(out_rgba, [ctx.fiReadbackBuf contents], (size_t)w * (size_t)h * 4);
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
    }
}

double rb_macos_display_max_fps(void) {
    @autoreleasepool {
        double maxHz = 0.0;
        CGDirectDisplayID display = CGMainDisplayID();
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
        if (maxHz < 1.0 && [NSThread isMainThread]) {
            for (NSScreen *screen in [NSScreen screens]) {
                if (@available(macOS 12.0, *)) {
                    double r = (double)[screen maximumFramesPerSecond];
                    if (r > maxHz) maxHz = r;
                }
            }
        }
        return (maxHz >= 24.0 && maxHz <= 360.0) ? maxHz : 60.0;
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
