//! Android Slint OpenGL ES (FemtoVG) 零中间副本呈现与 GPU 着色器管线。
//!
//! 职责：
//! 1. 在无色彩/滤镜/裁剪或有裁剪 (`source-clip-*`) 的常规路径下，直接双纹理轮转 `glTexSubImage2D`
//!    并通过 `BorrowedOpenGLTextureBuilder` 零 `SharedPixelBuffer` 拷贝直接呈递给 FemtoVG；
//! 2. 启用复古着色器 (`0..=13`) 或 SDR 色彩调节 (`saturation/contrast/gamma`) 时，在离屏 FBO 内
//!    以 `#version 100` 着色器一次性完成裁剪 UV、邻域/双线性采样、14 种复古滤镜与色彩调节；
//! 3. 所有 GL 对象仅存在于 Slint `RenderingSetup` 与 `RenderingTeardown` 之间，切换帧/退后台时自动失效。

use retrobox_video::graphics::{color::Color, effects, Options};

#[cfg(target_os = "android")]
use retrobox_video::enhance::NativeSurfaceLease;

#[cfg(target_os = "android")]
use std::{
    cell::RefCell,
    ffi::{c_char, c_int, c_uint, c_void, CStr},
    num::NonZeroU32,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};

const MAX_GPU_SHADER_PIXELS: u64 = 1_440_000;

/// 计算在原始画面上应用 `crop` 与竖直智能铺满裁切 `extra_cut_y` 后的像素窗口与归一化 UV。
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) struct CropUvRect {
    pub x0: u32,
    pub y0: u32,
    pub vis_w: u32,
    pub vis_h: u32,
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn compute_crop_uv_rect(
    src_w: u32,
    src_h: u32,
    crop: u32,
    extra_cut_y: u32,
) -> CropUvRect {
    let w = src_w.max(1);
    let h = src_h.max(1);
    let has_xy_crop = crop > 0 && w > 2 * crop && h > 2 * crop;
    let vw = if has_xy_crop { w - 2 * crop } else { w };
    let vh0 = if has_xy_crop { h - 2 * crop } else { h };
    let has_vert = extra_cut_y >= 2 && vh0 > extra_cut_y + 4;
    let x0 = if has_xy_crop { crop } else { 0 };
    let y0 = (if has_xy_crop { crop } else { 0 })
        + if has_vert { extra_cut_y / 2 } else { 0 };
    let vh = if has_vert { vh0 - extra_cut_y } else { vh0 };
    CropUvRect {
        x0,
        y0,
        vis_w: vw,
        vis_h: vh,
        u0: x0 as f32 / w as f32,
        v0: y0 as f32 / h as f32,
        u1: (x0 + vw) as f32 / w as f32,
        v1: (y0 + vh) as f32 / h as f32,
    }
}

/// 根据可见分辨率、显示视口和当前滤镜/倍速状态，推导 GPU 着色器 FBO 目标尺寸与启用标志。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn gpu_target_dims(
    vis_w: u32,
    vis_h: u32,
    disp_w: u32,
    disp_h: u32,
    opts: Options,
    speed: u32,
) -> (u32, u32, bool) {
    let vw = vis_w.max(1);
    let vh = vis_h.max(1);
    let dw = disp_w.max(1);
    let dh = disp_h.max(1);
    let temporal_disabled = effects::temporal(opts.effect) && speed > 1;
    if opts.effect == 0 || opts.strength == 0 || temporal_disabled {
        return (vw, vh, false);
    }
    let max_scale = if vw <= 320 && vh <= 280 {
        3
    } else if vw <= 640 {
        (dw / vw).clamp(2, 3)
    } else {
        1
    };
    let mut rw = (vw * max_scale).min(dw.max(vw)).max(1);
    let mut rh = (vh * max_scale).min(dh.max(vh)).max(1);
    let pixels = u64::from(rw) * u64::from(rh);
    if pixels > MAX_GPU_SHADER_PIXELS {
        let ratio = (MAX_GPU_SHADER_PIXELS as f64 / pixels as f64).sqrt();
        rw = ((rw as f64 * ratio).round() as u32).max(vw.min(dw)).max(1);
        rh = ((rh as f64 * ratio).round() as u32).max(vh.min(dh)).max(1);
    }
    if !effects::active(opts.effect, opts.strength, [vw, vh], [rw, rh]) {
        return (vw, vh, false);
    }
    (rw, rh, true)
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn needs_shader_fbo(
    opts: Options,
    shader_active: bool,
    has_crop: bool,
    force_fbo: bool,
) -> bool {
    force_fbo || shader_active || opts.color.normalized() != Color::default() || has_crop
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const VERT_SRC: &str = "#version 100\n\
attribute vec2 aPos;\n\
varying vec2 vUv01;\n\
void main() {\n\
    vUv01 = aPos * 0.5 + 0.5;\n\
    gl_Position = vec4(aPos, 0.0, 1.0);\n\
}\n";

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn build_frag_src(external_oes: bool) -> String {
    let ext = if external_oes {
        "#extension GL_OES_EGL_image_external : require\n"
    } else {
        ""
    };
    let sampler = if external_oes {
        "samplerExternalOES"
    } else {
        "sampler2D"
    };
    format!(
        "#version 100\n{ext}#ifdef GL_FRAGMENT_PRECISION_HIGH\nprecision highp float;\n#else\nprecision mediump float;\n#endif\nvarying vec2 vUv01;\nuniform {sampler} uTex;\nuniform sampler2D uHistory;\n{FRAG_BODY}"
    )
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const FRAG_BODY: &str = r#"uniform vec2 uSrcSize;
uniform vec2 uInvSrcSize;
uniform vec2 uDstSize;
uniform vec2 uVisSize;
uniform vec4 uCropMinMax; // (x0, y0, x0 + vw - 1, y0 + vh - 1) in source texels
uniform vec2 uCropOrigin; // (x0, y0)
uniform int uMode;
uniform float uStrength;
uniform int uLinear;
uniform float uStepUs;
uniform float uPhaseFrame;
uniform int uHasHistory;
uniform int uColorActive;
uniform vec3 uColorControls; // (saturation, contrast, inv_gamma)

float luma(vec3 c) {
    return dot(c, vec3(0.299, 0.587, 0.114));
}

float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

vec3 fetch_clamped(vec2 pos) {
    vec2 q = clamp(floor(pos), uCropMinMax.xy, uCropMinMax.zw);
    return texture2D(uTex, (q + 0.5) * uInvSrcSize).rgb;
}

vec3 sample_src(vec2 uv_vis, int linear) {
    vec2 xy = uv_vis * uVisSize + uCropOrigin;
    if (linear == 0) {
        return fetch_clamped(xy);
    }
    vec2 base = floor(xy - 0.5);
    vec2 f = fract(xy - 0.5);
    vec3 c00 = fetch_clamped(base);
    vec3 c10 = fetch_clamped(base + vec2(1.0, 0.0));
    vec3 c01 = fetch_clamped(base + vec2(0.0, 1.0));
    vec3 c11 = fetch_clamped(base + vec2(1.0, 1.0));
    return mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
}

vec3 display_effect(vec3 rgb, vec2 px_xy) {
    float a = uStrength * 0.01;
    if (uMode == 4 || uMode == 5) {
        vec3 c = floor(clamp(rgb, 0.0, 1.0) * 255.0 + 0.5);
        float y = dot(c, vec3(299.0, 587.0, 114.0));
        vec3 tint = vec3(1.0, 0.72, 0.30) * (y * 0.001);
        if (uMode == 4) {
            if (y >= 191250.0) {
                tint = vec3(155.0, 188.0, 15.0);
            } else if (y >= 127500.0) {
                tint = vec3(139.0, 172.0, 15.0);
            } else if (y >= 63750.0) {
                tint = vec3(48.0, 98.0, 48.0);
            } else {
                tint = vec3(15.0, 56.0, 15.0);
            }
        }
        return mix(rgb, tint / 255.0, a);
    }
    vec2 scale = uDstSize / max(uVisSize, vec2(1.0));
    float amount = a * smoothstep(2.0, 3.0, min(scale.x, scale.y));
    float px_x = floor(px_xy.x);
    float px_y = floor(px_xy.y);
    float ch = mod(px_x + mod(px_y, 2.0), 3.0);
    float gap = 0.0;
    if (uMode == 7) {
        float cell = floor((2.0 * px_x + 1.0) * uVisSize.x * 3.0 / max(2.0 * uDstSize.x, 1.0) + 0.0001);
        ch = mod(cell, 3.0);
        float fy = fract((px_y + 0.5) * uVisSize.y / max(uDstSize.y, 1.0));
        gap = smoothstep(0.65, 1.0, fy);
    }
    vec3 mask = vec3(
        ch < 0.5 ? 0.0 : 0.55,
        (ch >= 0.5 && ch < 1.5) ? 0.0 : 0.55,
        ch >= 1.5 ? 0.0 : 0.55
    );
    return rgb * (1.0 - amount * (mask + 0.35 * gap));
}

void main() {
    vec2 uv_vis = clamp(vUv01, 0.0, 1.0);
    vec2 dst_inv = 1.0 / max(uDstSize, vec2(1.0));
    vec2 px_xy = floor(gl_FragCoord.xy);
    vec2 xy = uv_vis * uVisSize + uCropOrigin;
    vec3 c = sample_src(uv_vis, uLinear);
    vec3 out_rgb = c;
    float a = clamp(uStrength, 0.0, 100.0) * 0.01;
    vec2 scale = uDstSize / max(uVisSize, vec2(1.0));

    if (uMode == 1) {
        float amount = a * smoothstep(1.0, 2.0, scale.y);
        out_rgb = c * (1.0 - amount * smoothstep(0.48, 1.0, fract(xy.y)));
    } else if (uMode == 2) {
        float amount = a * smoothstep(1.0, 2.0, scale.y);
        float beam = 0.5 + 0.5 * cos(6.2831853 * xy.y);
        vec2 centered = uv_vis - 0.5;
        float corner = dot(centered, centered);
        vec3 mask = 0.5 + 0.5 * cos(2.094395 * (vec3(px_xy.x) - vec3(0.0, 1.0, 2.0)));
        out_rgb = c * (1.0 - amount * (0.55 * beam + 0.45 * corner)) * (1.0 - 0.20 * amount * (1.0 - mask));
    } else if (uMode == 3) {
        float amount = a * smoothstep(1.0, 2.0, scale.y);
        vec2 edge = abs(fract(xy) * 2.0 - 1.0);
        out_rgb = c * (1.0 - amount * smoothstep(0.55, 1.0, max(edge.x, edge.y)) * smoothstep(1.5, 3.0, min(scale.x, scale.y)));
    } else if (uMode >= 4 && uMode <= 7) {
        out_rgb = display_effect(c, px_xy);
    } else if (uMode == 8) {
        vec3 glow = vec3(0.0);
        for (int j = -1; j <= 1; j++) {
            for (int i = -1; i <= 1; i++) {
                vec3 v = sample_src(clamp(uv_vis + vec2(float(i), float(j)) * dst_inv, 0.0, 1.0), uLinear);
                float fi = abs(float(i));
                float fj = abs(float(j));
                float w = (2.0 - fi) * (2.0 - fj) / 16.0;
                glow += w * v * smoothstep(0.45, 0.9, luma(v));
            }
        }
        float gate = smoothstep(1.0, 2.0, uDstSize.y / max(uVisSize.y, 1.0));
        float scan = gate * smoothstep(0.45, 1.0, fract(uv_vis.y * uVisSize.y));
        out_rgb = c * (1.0 - 0.36 * a * scan) + (1.0 - c) * glow * (0.95 * a);
    } else if (uMode == 9) {
        vec3 chroma = vec3(0.0);
        for (int i = -2; i <= 2; i++) {
            float fi = float(i);
            vec3 v = sample_src(clamp(uv_vis + vec2(fi, 0.0) * dst_inv, 0.0, 1.0), uLinear);
            float w = (3.0 - abs(fi) - min(fi, 0.0)) / 12.0;
            chroma += w * (v - luma(v));
        }
        out_rgb = mix(c, vec3(luma(c)) + chroma, a);
    } else if (uMode == 10) {
        vec2 q = uv_vis * 2.0 - 1.0;
        float r2 = dot(q, q);
        vec2 warped = 0.5 + q * (0.5 + 0.045 * a * r2);
        if (warped.x < 0.0 || warped.y < 0.0 || warped.x > 1.0 || warped.y > 1.0) {
            out_rgb = vec3(0.0);
        } else {
            out_rgb = sample_src(warped, 1) * (1.0 - 0.2 * a * r2);
        }
    } else if (uMode == 11 || uMode == 12) {
        if (uHasHistory != 0 && uStepUs > 0.0) {
            vec3 h = texture2D(uHistory, uv_vis).rgb;
            if (uStepUs <= 1.0) {
                out_rgb = h;
            } else {
                float dt = (uStepUs - 1.0) / max(a, 0.001);
                if (uMode == 11) {
                    vec3 tau = vec3(
                        c.r < h.r ? 92000.0 : 48000.0,
                        c.g < h.g ? 92000.0 : 48000.0,
                        c.b < h.b ? 92000.0 : 48000.0
                    );
                    vec3 diff = abs(c - h);
                    vec3 step_v = min(diff, max(vec3(1.0 / 255.0), diff * (1.0 - exp(-dt / tau))));
                    vec3 sgn = vec3(
                        c.r > h.r ? 1.0 : (c.r < h.r ? -1.0 : 0.0),
                        c.g > h.g ? 1.0 : (c.g < h.g ? -1.0 : 0.0),
                        c.b > h.b ? 1.0 : (c.b < h.b ? -1.0 : 0.0)
                    );
                    out_rgb = h + sgn * step_v;
                } else {
                    vec3 decay = exp(-dt / vec3(75000.0, 115000.0, 55000.0));
                    out_rgb = max(c, min(h * decay, h - vec3(1.0 / 255.0)));
                }
            }
        }
    } else if (uMode == 13) {
        float row_band = floor(px_xy.y / 3.0);
        float band_rnd = hash12(vec2(uPhaseFrame, row_band));
        float shift = floor(band_rnd * 5.0) - 2.0;
        float grain = (hash12(px_xy + vec2(uPhaseFrame * 17.0, row_band * 3.0)) - 0.5) * (0.16 / 255.0);
        vec2 q = uv_vis + vec2(shift, 0.0) * dst_inv;
        float r = sample_src(clamp(q - vec2(1.0, 0.0) * dst_inv, 0.0, 1.0), uLinear).r;
        float g = sample_src(clamp(q, 0.0, 1.0), uLinear).g;
        float b = sample_src(clamp(q + vec2(1.0, 0.0) * dst_inv, 0.0, 1.0), uLinear).b;
        out_rgb = mix(c, vec3(r, g, b) + grain, a);
    }

    if (uColorActive != 0) {
        float cy = dot(out_rgb, vec3(0.2126, 0.7152, 0.0722));
        vec3 col = mix(vec3(cy), out_rgb, uColorControls.x);
        col = pow(clamp((col - 0.5) * uColorControls.y + 0.5, 0.0, 1.0), vec3(uColorControls.z));
        out_rgb = col;
    }

    gl_FragColor = vec4(clamp(out_rgb, 0.0, 1.0), 1.0);
}
"#;

#[cfg(target_os = "android")]
mod imp {
    use super::*;

    type GlBoolean = u8;
    type GlEnum = u32;
    type GlInt = i32;
    type GlSizei = i32;
    type GlSizeiptr = isize;
    type GlUint = u32;
    type GlFloat = f32;

    const GL_TEXTURE_2D: GlEnum = 0x0DE1;
    const GL_TEXTURE_EXTERNAL_OES: GlEnum = 0x8D65;
    const GL_TEXTURE_BINDING_EXTERNAL_OES: GlEnum = 0x8D67;
    const GL_RGBA: GlEnum = 0x1908;
    const GL_UNSIGNED_BYTE: GlEnum = 0x1401;
    const GL_TEXTURE_MIN_FILTER: GlEnum = 0x2801;
    const GL_TEXTURE_MAG_FILTER: GlEnum = 0x2800;
    const GL_TEXTURE_WRAP_S: GlEnum = 0x2802;
    const GL_TEXTURE_WRAP_T: GlEnum = 0x2803;
    const GL_NEAREST: GlEnum = 0x2600;
    const GL_LINEAR: GlEnum = 0x2601;
    const GL_CLAMP_TO_EDGE: GlEnum = 0x812F;
    const GL_TEXTURE0: GlEnum = 0x84C0;
    const GL_TEXTURE1: GlEnum = 0x84C1;
    const GL_ACTIVE_TEXTURE: GlEnum = 0x84E0;
    const GL_TEXTURE_BINDING_2D: GlEnum = 0x8069;
    const GL_FRAMEBUFFER: GlEnum = 0x8D40;
    const GL_FRAMEBUFFER_BINDING: GlEnum = 0x8CA6;
    const GL_COLOR_ATTACHMENT0: GlEnum = 0x8CE0;
    const GL_TRIANGLES: GlEnum = 0x0004;
    const GL_FLOAT: GlEnum = 0x1406;
    const GL_ARRAY_BUFFER: GlEnum = 0x8892;
    const GL_ARRAY_BUFFER_BINDING: GlEnum = 0x8894;
    const GL_STATIC_DRAW: GlEnum = 0x88E4;
    const GL_VERTEX_ARRAY_BINDING: GlEnum = 0x85B5;
    const GL_VERTEX_ATTRIB_ARRAY_ENABLED: GlEnum = 0x8622;
    const GL_FRAGMENT_SHADER: GlEnum = 0x8B30;
    const GL_VERTEX_SHADER: GlEnum = 0x8B31;
    const GL_COMPILE_STATUS: GlEnum = 0x8B81;
    const GL_LINK_STATUS: GlEnum = 0x8B82;
    const GL_CURRENT_PROGRAM: GlEnum = 0x8B8D;
    const GL_VERSION: GlEnum = 0x1F02;
    const GL_EXTENSIONS: GlEnum = 0x1F03;
    const GL_VIEWPORT: GlEnum = 0x0BA2;
    const GL_COLOR_WRITEMASK: GlEnum = 0x0C23;
    const GL_BLEND: GlEnum = 0x0BE2;
    const GL_CULL_FACE: GlEnum = 0x0B44;
    const GL_DEPTH_TEST: GlEnum = 0x0B71;
    const GL_SCISSOR_TEST: GlEnum = 0x0C11;
    const GL_STENCIL_TEST: GlEnum = 0x0B90;
    const GL_DITHER: GlEnum = 0x0BD0;
    const GL_UNPACK_ALIGNMENT: GlEnum = 0x0CF5;
    const GL_UNPACK_ROW_LENGTH: GlEnum = 0x0CF2;
    const GL_UNPACK_SKIP_ROWS: GlEnum = 0x0CF3;
    const GL_UNPACK_SKIP_PIXELS: GlEnum = 0x0CF4;
    const GL_PACK_ALIGNMENT: GlEnum = 0x0D05;
    const GL_PACK_ROW_LENGTH: GlEnum = 0x0D02;
    const GL_PACK_SKIP_ROWS: GlEnum = 0x0D03;
    const GL_PACK_SKIP_PIXELS: GlEnum = 0x0D04;
    const GL_PIXEL_PACK_BUFFER: GlEnum = 0x88EB;
    const GL_PIXEL_PACK_BUFFER_BINDING: GlEnum = 0x88ED;
    const GL_PIXEL_UNPACK_BUFFER: GlEnum = 0x88EC;
    const GL_PIXEL_UNPACK_BUFFER_BINDING: GlEnum = 0x88EF;

    const EGL_NATIVE_BUFFER_ANDROID: c_uint = 0x3140;
    const EGL_IMAGE_PRESERVED_KHR: c_int = 0x30D2;
    const EGL_TRUE: c_int = 1;
    const EGL_NONE: c_int = 0x3038;

    #[rustfmt::skip]
    const QUAD_VERTS: [f32; 12] = [
        -1.0, -1.0,
         1.0, -1.0,
        -1.0,  1.0,
        -1.0,  1.0,
         1.0, -1.0,
         1.0,  1.0,
    ];

    type GlGetStringFn = unsafe extern "system" fn(GlEnum) -> *const u8;
    type GlGetIntegervFn = unsafe extern "system" fn(GlEnum, *mut GlInt);
    type GlGetBooleanvFn = unsafe extern "system" fn(GlEnum, *mut GlBoolean);
    type GlIsEnabledFn = unsafe extern "system" fn(GlEnum) -> GlBoolean;
    type GlEnableFn = unsafe extern "system" fn(GlEnum);
    type GlDisableFn = unsafe extern "system" fn(GlEnum);
    type GlViewportFn = unsafe extern "system" fn(GlInt, GlInt, GlSizei, GlSizei);
    type GlColorMaskFn = unsafe extern "system" fn(GlBoolean, GlBoolean, GlBoolean, GlBoolean);
    type GlActiveTextureFn = unsafe extern "system" fn(GlEnum);
    type GlGenTexturesFn = unsafe extern "system" fn(GlSizei, *mut GlUint);
    type GlDeleteTexturesFn = unsafe extern "system" fn(GlSizei, *const GlUint);
    type GlBindTextureFn = unsafe extern "system" fn(GlEnum, GlUint);
    type GlTexParameteriFn = unsafe extern "system" fn(GlEnum, GlEnum, GlInt);
    type GlTexImage2dFn = unsafe extern "system" fn(
        GlEnum,
        GlInt,
        GlInt,
        GlSizei,
        GlSizei,
        GlInt,
        GlEnum,
        GlEnum,
        *const c_void,
    );
    type GlTexSubImage2dFn = unsafe extern "system" fn(
        GlEnum,
        GlInt,
        GlInt,
        GlInt,
        GlSizei,
        GlSizei,
        GlEnum,
        GlEnum,
        *const c_void,
    );
    type GlPixelStoreiFn = unsafe extern "system" fn(GlEnum, GlInt);
    type GlGenFramebuffersFn = unsafe extern "system" fn(GlSizei, *mut GlUint);
    type GlDeleteFramebuffersFn = unsafe extern "system" fn(GlSizei, *const GlUint);
    type GlBindFramebufferFn = unsafe extern "system" fn(GlEnum, GlUint);
    type GlFramebufferTexture2dFn =
        unsafe extern "system" fn(GlEnum, GlEnum, GlEnum, GlUint, GlInt);
    type GlCreateShaderFn = unsafe extern "system" fn(GlEnum) -> GlUint;
    type GlShaderSourceFn =
        unsafe extern "system" fn(GlUint, GlSizei, *const *const c_char, *const GlInt);
    type GlCompileShaderFn = unsafe extern "system" fn(GlUint);
    type GlGetShaderivFn = unsafe extern "system" fn(GlUint, GlEnum, *mut GlInt);
    type GlDeleteShaderFn = unsafe extern "system" fn(GlUint);
    type GlCreateProgramFn = unsafe extern "system" fn() -> GlUint;
    type GlAttachShaderFn = unsafe extern "system" fn(GlUint, GlUint);
    type GlBindAttribLocationFn = unsafe extern "system" fn(GlUint, GlUint, *const c_char);
    type GlLinkProgramFn = unsafe extern "system" fn(GlUint);
    type GlGetProgramivFn = unsafe extern "system" fn(GlUint, GlEnum, *mut GlInt);
    type GlDeleteProgramFn = unsafe extern "system" fn(GlUint);
    type GlUseProgramFn = unsafe extern "system" fn(GlUint);
    type GlGetUniformLocationFn = unsafe extern "system" fn(GlUint, *const c_char) -> GlInt;
    type GlUniform1iFn = unsafe extern "system" fn(GlInt, GlInt);
    type GlUniform1fFn = unsafe extern "system" fn(GlInt, GlFloat);
    type GlUniform2fFn = unsafe extern "system" fn(GlInt, GlFloat, GlFloat);
    type GlUniform3fFn = unsafe extern "system" fn(GlInt, GlFloat, GlFloat, GlFloat);
    type GlUniform4fFn = unsafe extern "system" fn(GlInt, GlFloat, GlFloat, GlFloat, GlFloat);
    type GlGenBuffersFn = unsafe extern "system" fn(GlSizei, *mut GlUint);
    type GlDeleteBuffersFn = unsafe extern "system" fn(GlSizei, *const GlUint);
    type GlBindBufferFn = unsafe extern "system" fn(GlEnum, GlUint);
    type GlBufferDataFn = unsafe extern "system" fn(GlEnum, GlSizeiptr, *const c_void, GlEnum);
    type GlEnableVertexAttribArrayFn = unsafe extern "system" fn(GlUint);
    type GlDisableVertexAttribArrayFn = unsafe extern "system" fn(GlUint);
    type GlGetVertexAttribivFn = unsafe extern "system" fn(GlUint, GlEnum, *mut GlInt);
    type GlVertexAttribPointerFn =
        unsafe extern "system" fn(GlUint, GlInt, GlEnum, GlBoolean, GlSizei, *const c_void);
    type GlDrawArraysFn = unsafe extern "system" fn(GlEnum, GlInt, GlSizei);
    type GlReadPixelsFn = unsafe extern "system" fn(
        GlInt,
        GlInt,
        GlSizei,
        GlSizei,
        GlEnum,
        GlEnum,
        *mut c_void,
    );
    type GlGenVertexArraysFn = unsafe extern "system" fn(GlSizei, *mut GlUint);
    type GlDeleteVertexArraysFn = unsafe extern "system" fn(GlSizei, *const GlUint);
    type GlBindVertexArrayFn = unsafe extern "system" fn(GlUint);

    #[derive(Clone, Copy)]
    struct EglAhbProcs {
        get_current_display: unsafe extern "C" fn() -> *mut c_void,
        get_native_client_buffer: unsafe extern "C" fn(*const c_void) -> *mut c_void,
        create_image_khr: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            c_uint,
            *mut c_void,
            *const c_int,
        ) -> *mut c_void,
        destroy_image_khr: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint,
        egl_image_target_tex_2d: unsafe extern "system" fn(GlEnum, *mut c_void),
    }

    struct Procs {
        is_gles3: bool,
        has_external_oes: bool,
        egl_ahb: Option<EglAhbProcs>,
        read_pixels: Option<GlReadPixelsFn>,
        get_integer_v: GlGetIntegervFn,
        get_boolean_v: GlGetBooleanvFn,
        is_enabled: GlIsEnabledFn,
        enable: GlEnableFn,
        disable: GlDisableFn,
        viewport: GlViewportFn,
        color_mask: GlColorMaskFn,
        active_texture: GlActiveTextureFn,
        gen_textures: GlGenTexturesFn,
        delete_textures: GlDeleteTexturesFn,
        bind_texture: GlBindTextureFn,
        tex_parameter_i: GlTexParameteriFn,
        tex_image_2d: GlTexImage2dFn,
        tex_sub_image_2d: GlTexSubImage2dFn,
        pixel_store_i: GlPixelStoreiFn,
        gen_framebuffers: GlGenFramebuffersFn,
        delete_framebuffers: GlDeleteFramebuffersFn,
        bind_framebuffer: GlBindFramebufferFn,
        framebuffer_texture_2d: GlFramebufferTexture2dFn,
        create_shader: GlCreateShaderFn,
        shader_source: GlShaderSourceFn,
        compile_shader: GlCompileShaderFn,
        get_shader_iv: GlGetShaderivFn,
        delete_shader: GlDeleteShaderFn,
        create_program: GlCreateProgramFn,
        attach_shader: GlAttachShaderFn,
        bind_attrib_location: GlBindAttribLocationFn,
        link_program: GlLinkProgramFn,
        get_program_iv: GlGetProgramivFn,
        delete_program: GlDeleteProgramFn,
        use_program: GlUseProgramFn,
        get_uniform_location: GlGetUniformLocationFn,
        uniform_1i: GlUniform1iFn,
        uniform_1f: GlUniform1fFn,
        uniform_2f: GlUniform2fFn,
        uniform_3f: GlUniform3fFn,
        uniform_4f: GlUniform4fFn,
        gen_buffers: GlGenBuffersFn,
        delete_buffers: GlDeleteBuffersFn,
        bind_buffer: GlBindBufferFn,
        buffer_data: GlBufferDataFn,
        enable_vertex_attrib_array: GlEnableVertexAttribArrayFn,
        disable_vertex_attrib_array: GlDisableVertexAttribArrayFn,
        get_vertex_attrib_iv: Option<GlGetVertexAttribivFn>,
        vertex_attrib_pointer: GlVertexAttribPointerFn,
        draw_arrays: GlDrawArraysFn,
        gen_vertex_arrays: Option<GlGenVertexArraysFn>,
        delete_vertex_arrays: Option<GlDeleteVertexArraysFn>,
        bind_vertex_array: Option<GlBindVertexArrayFn>,
    }

    unsafe fn load_sym<T: Copy>(
        get_proc: &dyn Fn(&CStr) -> *const c_void,
        name: &CStr,
    ) -> Option<T> {
        let ptr = get_proc(name);
        if ptr.is_null() {
            None
        } else {
            Some(unsafe { std::mem::transmute_copy(&ptr) })
        }
    }

    impl Procs {
        fn load(get_proc: &dyn Fn(&CStr) -> *const c_void) -> Option<Self> {
            unsafe {
                let get_string: GlGetStringFn = load_sym(get_proc, c"glGetString")?;
                let ver_ptr = get_string(GL_VERSION);
                let ver = if ver_ptr.is_null() {
                    ""
                } else {
                    CStr::from_ptr(ver_ptr.cast::<c_char>())
                        .to_str()
                        .unwrap_or("")
                };
                let is_gles3 = ver.contains("OpenGL ES 3.");
                let exts_ptr = get_string(GL_EXTENSIONS);
                let exts = if exts_ptr.is_null() {
                    ""
                } else {
                    CStr::from_ptr(exts_ptr.cast::<c_char>())
                        .to_str()
                        .unwrap_or("")
                };
                let has_external_oes = exts.split_whitespace().any(|e| e == "GL_OES_EGL_image_external");
                let egl_ahb = if has_external_oes {
                    load_egl_ahb_procs(get_proc)
                } else {
                    None
                };
                Some(Self {
                    is_gles3,
                    has_external_oes,
                    egl_ahb,
                    read_pixels: load_sym(get_proc, c"glReadPixels"),
                    get_integer_v: load_sym(get_proc, c"glGetIntegerv")?,
                    get_boolean_v: load_sym(get_proc, c"glGetBooleanv")?,
                    is_enabled: load_sym(get_proc, c"glIsEnabled")?,
                    enable: load_sym(get_proc, c"glEnable")?,
                    disable: load_sym(get_proc, c"glDisable")?,
                    viewport: load_sym(get_proc, c"glViewport")?,
                    color_mask: load_sym(get_proc, c"glColorMask")?,
                    active_texture: load_sym(get_proc, c"glActiveTexture")?,
                    gen_textures: load_sym(get_proc, c"glGenTextures")?,
                    delete_textures: load_sym(get_proc, c"glDeleteTextures")?,
                    bind_texture: load_sym(get_proc, c"glBindTexture")?,
                    tex_parameter_i: load_sym(get_proc, c"glTexParameteri")?,
                    tex_image_2d: load_sym(get_proc, c"glTexImage2D")?,
                    tex_sub_image_2d: load_sym(get_proc, c"glTexSubImage2D")?,
                    pixel_store_i: load_sym(get_proc, c"glPixelStorei")?,
                    gen_framebuffers: load_sym(get_proc, c"glGenFramebuffers")?,
                    delete_framebuffers: load_sym(get_proc, c"glDeleteFramebuffers")?,
                    bind_framebuffer: load_sym(get_proc, c"glBindFramebuffer")?,
                    framebuffer_texture_2d: load_sym(get_proc, c"glFramebufferTexture2D")?,
                    create_shader: load_sym(get_proc, c"glCreateShader")?,
                    shader_source: load_sym(get_proc, c"glShaderSource")?,
                    compile_shader: load_sym(get_proc, c"glCompileShader")?,
                    get_shader_iv: load_sym(get_proc, c"glGetShaderiv")?,
                    delete_shader: load_sym(get_proc, c"glDeleteShader")?,
                    create_program: load_sym(get_proc, c"glCreateProgram")?,
                    attach_shader: load_sym(get_proc, c"glAttachShader")?,
                    bind_attrib_location: load_sym(get_proc, c"glBindAttribLocation")?,
                    link_program: load_sym(get_proc, c"glLinkProgram")?,
                    get_program_iv: load_sym(get_proc, c"glGetProgramiv")?,
                    delete_program: load_sym(get_proc, c"glDeleteProgram")?,
                    use_program: load_sym(get_proc, c"glUseProgram")?,
                    get_uniform_location: load_sym(get_proc, c"glGetUniformLocation")?,
                    uniform_1i: load_sym(get_proc, c"glUniform1i")?,
                    uniform_1f: load_sym(get_proc, c"glUniform1f")?,
                    uniform_2f: load_sym(get_proc, c"glUniform2f")?,
                    uniform_3f: load_sym(get_proc, c"glUniform3f")?,
                    uniform_4f: load_sym(get_proc, c"glUniform4f")?,
                    gen_buffers: load_sym(get_proc, c"glGenBuffers")?,
                    delete_buffers: load_sym(get_proc, c"glDeleteBuffers")?,
                    bind_buffer: load_sym(get_proc, c"glBindBuffer")?,
                    buffer_data: load_sym(get_proc, c"glBufferData")?,
                    enable_vertex_attrib_array: load_sym(get_proc, c"glEnableVertexAttribArray")?,
                    disable_vertex_attrib_array: load_sym(get_proc, c"glDisableVertexAttribArray")?,
                    get_vertex_attrib_iv: load_sym(get_proc, c"glGetVertexAttribiv"),
                    vertex_attrib_pointer: load_sym(get_proc, c"glVertexAttribPointer")?,
                    draw_arrays: load_sym(get_proc, c"glDrawArrays")?,
                    gen_vertex_arrays: if is_gles3 {
                        load_sym(get_proc, c"glGenVertexArrays")
                    } else {
                        None
                    },
                    delete_vertex_arrays: if is_gles3 {
                        load_sym(get_proc, c"glDeleteVertexArrays")
                    } else {
                        None
                    },
                    bind_vertex_array: if is_gles3 {
                        load_sym(get_proc, c"glBindVertexArray")
                    } else {
                        None
                    },
                })
            }
        }
    }

    unsafe fn load_egl_ahb_procs(
        get_proc: &dyn Fn(&CStr) -> *const c_void,
    ) -> Option<EglAhbProcs> {
        let lib = libc::dlopen(c"libEGL.so".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
        let egl_get_proc: Option<unsafe extern "C" fn(*const c_char) -> *mut c_void> = if lib.is_null() {
            None
        } else {
            let p = libc::dlsym(lib, c"eglGetProcAddress".as_ptr());
            (!p.is_null()).then(|| std::mem::transmute(p))
        };
        let resolve = |name: &CStr| -> *const c_void {
            let mut ptr = get_proc(name);
            if ptr.is_null() && !lib.is_null() {
                ptr = libc::dlsym(lib, name.as_ptr());
            }
            if ptr.is_null() {
                if let Some(f) = egl_get_proc {
                    ptr = f(name.as_ptr());
                }
            }
            ptr
        };
        unsafe fn sym<T: Copy>(resolve: &dyn Fn(&CStr) -> *const c_void, name: &CStr) -> Option<T> {
            let ptr = resolve(name);
            (!ptr.is_null()).then(|| std::mem::transmute_copy(&ptr))
        }
        Some(EglAhbProcs {
            get_current_display: sym(&resolve, c"eglGetCurrentDisplay")?,
            get_native_client_buffer: sym(&resolve, c"eglGetNativeClientBufferANDROID")?,
            create_image_khr: sym(&resolve, c"eglCreateImageKHR")?,
            destroy_image_khr: sym(&resolve, c"eglDestroyImageKHR")?,
            egl_image_target_tex_2d: sym(&resolve, c"glEGLImageTargetTexture2DOES")?,
        })
    }

    unsafe fn compile_shader(p: &Procs, kind: GlEnum, src: &str) -> Option<GlUint> {
        let s = (p.create_shader)(kind);
        if s == 0 {
            return None;
        }
        let ptr = src.as_ptr().cast::<c_char>();
        let len = src.len() as GlInt;
        (p.shader_source)(s, 1, &ptr, &len);
        (p.compile_shader)(s);
        let mut ok: GlInt = 0;
        (p.get_shader_iv)(s, GL_COMPILE_STATUS, &mut ok);
        if ok == 0 {
            (p.delete_shader)(s);
            return None;
        }
        Some(s)
    }

    struct DirectJob {
        src: Arc<Vec<u8>>,
        dims: [i32; 2],
        linear: bool,
    }

    enum ShaderSource {
        Rgba(Arc<Vec<u8>>),
        Ahb {
            ptr: usize,
            _lease: Arc<NativeSurfaceLease>,
        },
    }

    struct ShaderJob {
        source: ShaderSource,
        src_dims: [i32; 2],
        dst_dims: [i32; 2],
        crop: CropUvRect,
        mode: u32,
        strength: u32,
        linear: bool,
        color: Color,
        step_us: u64,
        phase_frame: f32,
    }

    enum PendingJob {
        Direct(DirectJob),
        Shader(ShaderJob),
    }

    #[derive(Clone, Copy)]
    struct Uniforms {
        tex: GlInt,
        history: GlInt,
        src_size: GlInt,
        inv_src_size: GlInt,
        dst_size: GlInt,
        vis_size: GlInt,
        crop_min_max: GlInt,
        crop_origin: GlInt,
        mode: GlInt,
        strength: GlInt,
        linear: GlInt,
        step_us: GlInt,
        phase_frame: GlInt,
        has_history: GlInt,
        color_active: GlInt,
        color_controls: GlInt,
    }

    impl Uniforms {
        unsafe fn resolve(p: &Procs, program: GlUint) -> Self {
            Self {
                tex: (p.get_uniform_location)(program, c"uTex".as_ptr()),
                history: (p.get_uniform_location)(program, c"uHistory".as_ptr()),
                src_size: (p.get_uniform_location)(program, c"uSrcSize".as_ptr()),
                inv_src_size: (p.get_uniform_location)(program, c"uInvSrcSize".as_ptr()),
                dst_size: (p.get_uniform_location)(program, c"uDstSize".as_ptr()),
                vis_size: (p.get_uniform_location)(program, c"uVisSize".as_ptr()),
                crop_min_max: (p.get_uniform_location)(program, c"uCropMinMax".as_ptr()),
                crop_origin: (p.get_uniform_location)(program, c"uCropOrigin".as_ptr()),
                mode: (p.get_uniform_location)(program, c"uMode".as_ptr()),
                strength: (p.get_uniform_location)(program, c"uStrength".as_ptr()),
                linear: (p.get_uniform_location)(program, c"uLinear".as_ptr()),
                step_us: (p.get_uniform_location)(program, c"uStepUs".as_ptr()),
                phase_frame: (p.get_uniform_location)(program, c"uPhaseFrame".as_ptr()),
                has_history: (p.get_uniform_location)(program, c"uHasHistory".as_ptr()),
                color_active: (p.get_uniform_location)(program, c"uColorActive".as_ptr()),
                color_controls: (p.get_uniform_location)(program, c"uColorControls".as_ptr()),
            }
        }
    }

    unsafe fn link_shader_program(p: &Procs, external_oes: bool) -> Option<GlUint> {
        let frag_src = build_frag_src(external_oes);
        let vs = compile_shader(p, GL_VERTEX_SHADER, VERT_SRC)?;
        let fs = match compile_shader(p, GL_FRAGMENT_SHADER, &frag_src) {
            Some(fs) => fs,
            None => {
                (p.delete_shader)(vs);
                return None;
            }
        };
        let program = (p.create_program)();
        if program == 0 {
            (p.delete_shader)(vs);
            (p.delete_shader)(fs);
            return None;
        }
        (p.attach_shader)(program, vs);
        (p.attach_shader)(program, fs);
        (p.bind_attrib_location)(program, 0, c"aPos".as_ptr());
        (p.link_program)(program);
        (p.delete_shader)(vs);
        (p.delete_shader)(fs);
        let mut linked: GlInt = 0;
        (p.get_program_iv)(program, GL_LINK_STATUS, &mut linked);
        if linked == 0 {
            (p.delete_program)(program);
            return None;
        }
        Some(program)
    }

    struct Pass {
        p: Procs,
        program: GlUint,
        program_oes: GlUint,
        vbo: GlUint,
        vao: GlUint,
        fbo: GlUint,
        upload: GlUint,
        upload_dims: [i32; 2],
        ext_tex: GlUint,
        output: [GlUint; 2],
        output_dims: [[i32; 2]; 2],
        output_linear: [bool; 2],
        output_idx: usize,
        history: [GlUint; 2],
        history_dims: [[i32; 2]; 2],
        history_idx: usize,
        prev_history_tex: GlUint,
        prev_history_dims: [i32; 2],
        last_temporal_mode: u32,
        phase_counter: u64,
        direct: [GlUint; 2],
        direct_dims: [[i32; 2]; 2],
        direct_linear: [bool; 2],
        direct_idx: usize,
        last_used_fbo: bool,
        last_frame_epoch: u64,
        u: Uniforms,
        u_oes: Option<Uniforms>,
        pending: Option<PendingJob>,
    }

    impl Pass {
        unsafe fn new(p: Procs) -> Option<Self> {
            let program = link_shader_program(&p, false)?;
            let mut program_oes = 0;
            let mut u_oes = None;
            if p.has_external_oes && p.egl_ahb.is_some() {
                if let Some(oes_prog) = link_shader_program(&p, true) {
                    u_oes = Some(Uniforms::resolve(&p, oes_prog));
                    program_oes = oes_prog;
                }
            }

            let mut vbo = 0;
            (p.gen_buffers)(1, &mut vbo);
            if vbo == 0 {
                (p.delete_program)(program);
                return None;
            }
            let mut prev_ab = 0;
            (p.get_integer_v)(GL_ARRAY_BUFFER_BINDING, &mut prev_ab);
            (p.bind_buffer)(GL_ARRAY_BUFFER, vbo);
            (p.buffer_data)(
                GL_ARRAY_BUFFER,
                std::mem::size_of_val(&QUAD_VERTS) as GlSizeiptr,
                QUAD_VERTS.as_ptr().cast(),
                GL_STATIC_DRAW,
            );

            let mut vao = 0;
            if let (Some(gen_vao), Some(bind_vao)) = (p.gen_vertex_arrays, p.bind_vertex_array) {
                let mut prev_vao = 0;
                (p.get_integer_v)(GL_VERTEX_ARRAY_BINDING, &mut prev_vao);
                gen_vao(1, &mut vao);
                if vao != 0 {
                    bind_vao(vao);
                    (p.bind_buffer)(GL_ARRAY_BUFFER, vbo);
                    (p.enable_vertex_attrib_array)(0);
                    (p.vertex_attrib_pointer)(0, 2, GL_FLOAT, 0, 8, std::ptr::null());
                }
                bind_vao(prev_vao as GlUint);
            }
            (p.bind_buffer)(GL_ARRAY_BUFFER, prev_ab as GlUint);

            let mut fbo = 0;
            (p.gen_framebuffers)(1, &mut fbo);
            let mut textures = [0 as GlUint; 8];
            (p.gen_textures)(8, textures.as_mut_ptr());
            if fbo == 0 || textures.contains(&0) {
                if vao != 0 {
                    if let Some(del_vao) = p.delete_vertex_arrays {
                        del_vao(1, &vao);
                    }
                }
                (p.delete_buffers)(1, &vbo);
                if fbo != 0 {
                    (p.delete_framebuffers)(1, &fbo);
                }
                (p.delete_textures)(8, textures.as_ptr());
                if program_oes != 0 {
                    (p.delete_program)(program_oes);
                }
                (p.delete_program)(program);
                return None;
            }

            let u = Uniforms::resolve(&p, program);

            Some(Self {
                p,
                program,
                program_oes,
                vbo,
                vao,
                fbo,
                upload: textures[0],
                upload_dims: [0; 2],
                ext_tex: textures[7],
                output: [textures[1], textures[2]],
                output_dims: [[0; 2]; 2],
                output_linear: [false; 2],
                output_idx: 0,
                history: [textures[3], textures[4]],
                history_dims: [[0; 2]; 2],
                history_idx: 0,
                prev_history_tex: 0,
                prev_history_dims: [0; 2],
                last_temporal_mode: 0,
                phase_counter: 0,
                direct: [textures[5], textures[6]],
                direct_dims: [[0; 2]; 2],
                direct_linear: [false; 2],
                direct_idx: 0,
                last_used_fbo: false,
                last_frame_epoch: 0,
                u,
                u_oes,
                pending: None,
            })
        }

        unsafe fn set_tex_params_for(&self, target: GlEnum, filter: GlEnum) {
            (self.p.tex_parameter_i)(target, GL_TEXTURE_MIN_FILTER, filter as GlInt);
            (self.p.tex_parameter_i)(target, GL_TEXTURE_MAG_FILTER, filter as GlInt);
            (self.p.tex_parameter_i)(target, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE as GlInt);
            (self.p.tex_parameter_i)(target, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE as GlInt);
        }

        unsafe fn set_tex_params(&self, filter: GlEnum) {
            self.set_tex_params_for(GL_TEXTURE_2D, filter);
        }

        unsafe fn draw_direct(&mut self, job: DirectJob) {
            let p = &self.p;
            let mut active = 0;
            let mut old2 = 0;
            let mut old_pbo = 0;
            let mut old_align = 4;
            let mut old_row_len = 0;
            let mut old_skip_px = 0;
            let mut old_skip_rows = 0;

            (p.get_integer_v)(GL_ACTIVE_TEXTURE, &mut active);
            (p.active_texture)(GL_TEXTURE0);
            (p.get_integer_v)(GL_TEXTURE_BINDING_2D, &mut old2);
            (p.get_integer_v)(GL_UNPACK_ALIGNMENT, &mut old_align);
            (p.pixel_store_i)(GL_UNPACK_ALIGNMENT, 1);
            if p.is_gles3 {
                (p.get_integer_v)(GL_PIXEL_UNPACK_BUFFER_BINDING, &mut old_pbo);
                (p.bind_buffer)(GL_PIXEL_UNPACK_BUFFER, 0);
                (p.get_integer_v)(GL_UNPACK_ROW_LENGTH, &mut old_row_len);
                (p.get_integer_v)(GL_UNPACK_SKIP_PIXELS, &mut old_skip_px);
                (p.get_integer_v)(GL_UNPACK_SKIP_ROWS, &mut old_skip_rows);
                (p.pixel_store_i)(GL_UNPACK_ROW_LENGTH, 0);
                (p.pixel_store_i)(GL_UNPACK_SKIP_PIXELS, 0);
                (p.pixel_store_i)(GL_UNPACK_SKIP_ROWS, 0);
            }

            self.direct_idx = 1 - self.direct_idx;
            let slot = self.direct_idx;
            let dst = self.direct[slot];
            let [w, h] = job.dims;
            (p.bind_texture)(GL_TEXTURE_2D, dst);
            if self.direct_dims[slot] != job.dims || self.direct_linear[slot] != job.linear {
                self.set_tex_params(if job.linear { GL_LINEAR } else { GL_NEAREST });
                self.direct_linear[slot] = job.linear;
            }
            if self.direct_dims[slot] == job.dims {
                (p.tex_sub_image_2d)(
                    GL_TEXTURE_2D,
                    0,
                    0,
                    0,
                    w,
                    h,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    job.src.as_ptr().cast(),
                );
            } else {
                (p.tex_image_2d)(
                    GL_TEXTURE_2D,
                    0,
                    GL_RGBA as GlInt,
                    w,
                    h,
                    0,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    job.src.as_ptr().cast(),
                );
                self.direct_dims[slot] = job.dims;
            }

            self.last_used_fbo = false;
            self.last_frame_epoch = FRAME_EPOCH.load(Ordering::Acquire);
            (p.bind_texture)(GL_TEXTURE_2D, old2 as GlUint);
            (p.active_texture)(active as GlEnum);
            (p.pixel_store_i)(GL_UNPACK_ALIGNMENT, old_align);
            if p.is_gles3 {
                (p.pixel_store_i)(GL_UNPACK_ROW_LENGTH, old_row_len);
                (p.pixel_store_i)(GL_UNPACK_SKIP_PIXELS, old_skip_px);
                (p.pixel_store_i)(GL_UNPACK_SKIP_ROWS, old_skip_rows);
                (p.bind_buffer)(GL_PIXEL_UNPACK_BUFFER, old_pbo as GlUint);
            }
        }

        unsafe fn draw_shader(&mut self, job: ShaderJob) {
            let p = &self.p;
            let mut old_fb = 0;
            let mut old_prog = 0;
            let mut old_vao = 0;
            let mut old_ab = 0;
            let mut old_attr0_enabled = 0;
            let mut old_active = 0;
            let mut old_tex0 = 0;
            let mut old_tex1 = 0;
            let mut old_pbo = 0;
            let mut old_align = 4;
            let mut old_row_len = 0;
            let mut old_skip_px = 0;
            let mut old_skip_rows = 0;
            let mut old_vp = [0; 4];
            let mut old_mask = [0 as GlBoolean; 4];
            let caps = [
                GL_BLEND,
                GL_SCISSOR_TEST,
                GL_CULL_FACE,
                GL_DEPTH_TEST,
                GL_STENCIL_TEST,
                GL_DITHER,
            ];
            let mut enabled = [0 as GlBoolean; 6];

            (p.get_integer_v)(GL_FRAMEBUFFER_BINDING, &mut old_fb);
            (p.get_integer_v)(GL_CURRENT_PROGRAM, &mut old_prog);
            (p.get_integer_v)(GL_ACTIVE_TEXTURE, &mut old_active);
            (p.get_integer_v)(GL_VIEWPORT, old_vp.as_mut_ptr());
            (p.get_boolean_v)(GL_COLOR_WRITEMASK, old_mask.as_mut_ptr());
            for (i, &cap) in caps.iter().enumerate() {
                enabled[i] = (p.is_enabled)(cap);
                (p.disable)(cap);
            }
            (p.color_mask)(1, 1, 1, 1);

            if let Some(bind_vao) = p.bind_vertex_array {
                (p.get_integer_v)(GL_VERTEX_ARRAY_BINDING, &mut old_vao);
                bind_vao(self.vao);
            } else {
                (p.get_integer_v)(GL_ARRAY_BUFFER_BINDING, &mut old_ab);
                if let Some(get_attr) = p.get_vertex_attrib_iv {
                    get_attr(0, GL_VERTEX_ATTRIB_ARRAY_ENABLED, &mut old_attr0_enabled);
                }
                (p.bind_buffer)(GL_ARRAY_BUFFER, self.vbo);
                (p.enable_vertex_attrib_array)(0);
                (p.vertex_attrib_pointer)(0, 2, GL_FLOAT, 0, 8, std::ptr::null());
            }

            (p.get_integer_v)(GL_UNPACK_ALIGNMENT, &mut old_align);
            (p.pixel_store_i)(GL_UNPACK_ALIGNMENT, 1);
            if p.is_gles3 {
                (p.get_integer_v)(GL_PIXEL_UNPACK_BUFFER_BINDING, &mut old_pbo);
                (p.bind_buffer)(GL_PIXEL_UNPACK_BUFFER, 0);
                (p.get_integer_v)(GL_UNPACK_ROW_LENGTH, &mut old_row_len);
                (p.get_integer_v)(GL_UNPACK_SKIP_PIXELS, &mut old_skip_px);
                (p.get_integer_v)(GL_UNPACK_SKIP_ROWS, &mut old_skip_rows);
                (p.pixel_store_i)(GL_UNPACK_ROW_LENGTH, 0);
                (p.pixel_store_i)(GL_UNPACK_SKIP_PIXELS, 0);
                (p.pixel_store_i)(GL_UNPACK_SKIP_ROWS, 0);
            }

            (p.active_texture)(GL_TEXTURE1);
            (p.get_integer_v)(GL_TEXTURE_BINDING_2D, &mut old_tex1);
            (p.active_texture)(GL_TEXTURE0);
            (p.get_integer_v)(GL_TEXTURE_BINDING_2D, &mut old_tex0);
            let mut old_ext0 = 0;
            if p.has_external_oes {
                (p.get_integer_v)(GL_TEXTURE_BINDING_EXTERNAL_OES, &mut old_ext0);
            }

            let [sw, sh] = job.src_dims;
            let mut egl_cleanup: Option<(EglAhbProcs, *mut c_void, *mut c_void)> = None;
            let (prog, uniforms, use_ext) = match &job.source {
                ShaderSource::Rgba(src) => {
                    (p.bind_texture)(GL_TEXTURE_2D, self.upload);
                    if self.upload_dims == job.src_dims {
                        (p.tex_sub_image_2d)(
                            GL_TEXTURE_2D,
                            0,
                            0,
                            0,
                            sw,
                            sh,
                            GL_RGBA,
                            GL_UNSIGNED_BYTE,
                            src.as_ptr().cast(),
                        );
                    } else {
                        self.set_tex_params(GL_NEAREST);
                        (p.tex_image_2d)(
                            GL_TEXTURE_2D,
                            0,
                            GL_RGBA as GlInt,
                            sw,
                            sh,
                            0,
                            GL_RGBA,
                            GL_UNSIGNED_BYTE,
                            src.as_ptr().cast(),
                        );
                        self.upload_dims = job.src_dims;
                    }
                    (self.program, self.u, false)
                }
                ShaderSource::Ahb { ptr, .. } => {
                    let Some(egl) = p.egl_ahb else {
                        return;
                    };
                    let Some(u_oes) = self.u_oes else {
                        return;
                    };
                    if self.program_oes == 0 {
                        return;
                    }
                    let dpy = (egl.get_current_display)();
                    let client_buf = (egl.get_native_client_buffer)(*ptr as *const c_void);
                    let attribs = [EGL_IMAGE_PRESERVED_KHR, EGL_TRUE, EGL_NONE];
                    let img = if dpy.is_null() || client_buf.is_null() {
                        std::ptr::null_mut()
                    } else {
                        (egl.create_image_khr)(
                            dpy,
                            std::ptr::null_mut(),
                            EGL_NATIVE_BUFFER_ANDROID,
                            client_buf,
                            attribs.as_ptr(),
                        )
                    };
                    if img.is_null() {
                        return;
                    }
                    (p.bind_texture)(GL_TEXTURE_EXTERNAL_OES, self.ext_tex);
                    (egl.egl_image_target_tex_2d)(GL_TEXTURE_EXTERNAL_OES, img);
                    self.set_tex_params_for(GL_TEXTURE_EXTERNAL_OES, GL_NEAREST);
                    egl_cleanup = Some((egl, dpy, img));
                    (self.program_oes, u_oes, true)
                }
            };

            let [dw, dh] = job.dst_dims;
            let color_norm = job.color.normalized();
            let color_active = color_norm != Color::default();
            let temporal_mode = effects::temporal(job.mode) && job.mode != 13;

            let history_valid = self.prev_history_tex != 0
                && self.last_temporal_mode == job.mode
                && self.prev_history_dims == job.dst_dims;
            if !temporal_mode {
                self.prev_history_tex = 0;
                self.last_temporal_mode = 0;
            }

            // Prepare destination output texture (borrowed by Slint FemtoVG)
            self.output_idx = 1 - self.output_idx;
            let out_slot = self.output_idx;
            let dst_tex = self.output[out_slot];
            (p.bind_texture)(GL_TEXTURE_2D, dst_tex);
            if self.output_dims[out_slot] != job.dst_dims || self.output_linear[out_slot] != job.linear
            {
                self.set_tex_params(if job.linear { GL_LINEAR } else { GL_NEAREST });
                self.output_linear[out_slot] = job.linear;
            }
            if self.output_dims[out_slot] != job.dst_dims {
                (p.tex_image_2d)(
                    GL_TEXTURE_2D,
                    0,
                    GL_RGBA as GlInt,
                    dw,
                    dh,
                    0,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    std::ptr::null(),
                );
                self.output_dims[out_slot] = job.dst_dims;
            }

            let needs_history_split = temporal_mode && color_active;
            let render_tex = if needs_history_split {
                self.history_idx = 1 - self.history_idx;
                let h_slot = self.history_idx;
                let h_tex = self.history[h_slot];
                (p.bind_texture)(GL_TEXTURE_2D, h_tex);
                if self.history_dims[h_slot] != job.dst_dims {
                    self.set_tex_params(GL_NEAREST);
                    (p.tex_image_2d)(
                        GL_TEXTURE_2D,
                        0,
                        GL_RGBA as GlInt,
                        dw,
                        dh,
                        0,
                        GL_RGBA,
                        GL_UNSIGNED_BYTE,
                        std::ptr::null(),
                    );
                    self.history_dims[h_slot] = job.dst_dims;
                }
                h_tex
            } else {
                dst_tex
            };

            let hist_tex = if history_valid {
                self.prev_history_tex
            } else {
                dst_tex
            };
            (p.active_texture)(GL_TEXTURE1);
            (p.bind_texture)(GL_TEXTURE_2D, hist_tex);
            (p.active_texture)(GL_TEXTURE0);

            if use_ext {
                (p.bind_texture)(GL_TEXTURE_EXTERNAL_OES, self.ext_tex);
            } else {
                (p.bind_texture)(GL_TEXTURE_2D, self.upload);
            }
            (p.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
            (p.framebuffer_texture_2d)(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                render_tex,
                0,
            );

            (p.use_program)(prog);
            (p.viewport)(0, 0, dw, dh);
            (p.uniform_1i)(uniforms.tex, 0);
            (p.uniform_1i)(uniforms.history, 1);
            (p.uniform_2f)(uniforms.src_size, sw as f32, sh as f32);
            (p.uniform_2f)(uniforms.inv_src_size, 1.0 / sw.max(1) as f32, 1.0 / sh.max(1) as f32);
            (p.uniform_2f)(uniforms.dst_size, dw as f32, dh as f32);
            (p.uniform_2f)(uniforms.vis_size, job.crop.vis_w as f32, job.crop.vis_h as f32);
            (p.uniform_4f)(
                uniforms.crop_min_max,
                job.crop.x0 as f32,
                job.crop.y0 as f32,
                (job.crop.x0 + job.crop.vis_w.saturating_sub(1)) as f32,
                (job.crop.y0 + job.crop.vis_h.saturating_sub(1)) as f32,
            );
            (p.uniform_2f)(uniforms.crop_origin, job.crop.x0 as f32, job.crop.y0 as f32);
            (p.uniform_1i)(uniforms.mode, job.mode as GlInt);
            (p.uniform_1f)(uniforms.strength, job.strength as f32);
            (p.uniform_1i)(uniforms.linear, i32::from(job.linear && job.mode != 0));
            (p.uniform_1f)(uniforms.step_us, job.step_us.min(1_000_000) as f32);
            (p.uniform_1f)(uniforms.phase_frame, job.phase_frame);
            (p.uniform_1i)(uniforms.has_history, i32::from(history_valid));
            (p.uniform_1i)(
                uniforms.color_active,
                if needs_history_split { 0 } else { i32::from(color_active) },
            );
            (p.uniform_3f)(
                uniforms.color_controls,
                color_norm.saturation as f32 * 0.01,
                color_norm.contrast as f32 * 0.01,
                100.0 / color_norm.gamma as f32,
            );
            (p.draw_arrays)(GL_TRIANGLES, 0, 6);

            if needs_history_split {
                // Second fast color-only pass from clean history tex (GL_TEXTURE_2D) -> Slint output tex.
                (p.framebuffer_texture_2d)(
                    GL_FRAMEBUFFER,
                    GL_COLOR_ATTACHMENT0,
                    GL_TEXTURE_2D,
                    dst_tex,
                    0,
                );
                (p.use_program)(self.program);
                (p.uniform_1i)(self.u.tex, 0);
                (p.uniform_1i)(self.u.history, 1);
                (p.bind_texture)(GL_TEXTURE_2D, render_tex);
                (p.uniform_2f)(self.u.src_size, dw as f32, dh as f32);
                (p.uniform_2f)(self.u.inv_src_size, 1.0 / dw.max(1) as f32, 1.0 / dh.max(1) as f32);
                (p.uniform_2f)(self.u.dst_size, dw as f32, dh as f32);
                (p.uniform_2f)(self.u.vis_size, dw as f32, dh as f32);
                (p.uniform_4f)(
                    self.u.crop_min_max,
                    0.0,
                    0.0,
                    (dw - 1).max(0) as f32,
                    (dh - 1).max(0) as f32,
                );
                (p.uniform_2f)(self.u.crop_origin, 0.0, 0.0);
                (p.uniform_1i)(self.u.mode, 0);
                (p.uniform_1i)(self.u.linear, 0);
                (p.uniform_1i)(self.u.has_history, 0);
                (p.uniform_1i)(self.u.color_active, 1);
                (p.uniform_3f)(
                    self.u.color_controls,
                    color_norm.saturation as f32 * 0.01,
                    color_norm.contrast as f32 * 0.01,
                    100.0 / color_norm.gamma as f32,
                );
                (p.draw_arrays)(GL_TRIANGLES, 0, 6);
            }

            self.last_used_fbo = true;
            self.last_frame_epoch = FRAME_EPOCH.load(Ordering::Acquire);

            if temporal_mode {
                self.prev_history_tex = render_tex;
                self.prev_history_dims = job.dst_dims;
                self.last_temporal_mode = job.mode;
            }

            // Restore full FemtoVG GL state
            (p.bind_framebuffer)(GL_FRAMEBUFFER, old_fb as GlUint);
            if let Some(bind_vao) = p.bind_vertex_array {
                bind_vao(old_vao as GlUint);
            } else {
                if old_attr0_enabled == 0 {
                    (p.disable_vertex_attrib_array)(0);
                }
                (p.bind_buffer)(GL_ARRAY_BUFFER, old_ab as GlUint);
            }
            (p.use_program)(old_prog as GlUint);
            (p.active_texture)(GL_TEXTURE1);
            (p.bind_texture)(GL_TEXTURE_2D, old_tex1 as GlUint);
            (p.active_texture)(GL_TEXTURE0);
            if p.has_external_oes {
                (p.bind_texture)(GL_TEXTURE_EXTERNAL_OES, old_ext0 as GlUint);
            }
            if let Some((egl, dpy, img)) = egl_cleanup {
                (egl.destroy_image_khr)(dpy, img);
            }
            (p.bind_texture)(GL_TEXTURE_2D, old_tex0 as GlUint);
            (p.active_texture)(old_active as GlEnum);
            (p.pixel_store_i)(GL_UNPACK_ALIGNMENT, old_align);
            if p.is_gles3 {
                (p.pixel_store_i)(GL_UNPACK_ROW_LENGTH, old_row_len);
                (p.pixel_store_i)(GL_UNPACK_SKIP_PIXELS, old_skip_px);
                (p.pixel_store_i)(GL_UNPACK_SKIP_ROWS, old_skip_rows);
                (p.bind_buffer)(GL_PIXEL_UNPACK_BUFFER, old_pbo as GlUint);
            }
            (p.viewport)(old_vp[0], old_vp[1], old_vp[2], old_vp[3]);
            (p.color_mask)(old_mask[0], old_mask[1], old_mask[2], old_mask[3]);
            for (i, &cap) in caps.iter().enumerate() {
                if enabled[i] != 0 {
                    (p.enable)(cap);
                }
            }
        }

        unsafe fn capture_snapshot(&self) {
            if self.last_frame_epoch != FRAME_EPOCH.load(Ordering::Acquire) {
                return;
            }
            let p = &self.p;
            let Some(read_pixels) = p.read_pixels else {
                return;
            };
            let (tex, [w, h]) = if self.last_used_fbo {
                (self.output[self.output_idx], self.output_dims[self.output_idx])
            } else {
                (self.direct[self.direct_idx], self.direct_dims[self.direct_idx])
            };
            if tex == 0 || w <= 0 || h <= 0 {
                return;
            }
            let len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
            if len == 0 {
                return;
            }
            let mut old_fb = 0;
            let mut old_pack_align = 4;
            let mut old_pack_row_len = 0;
            let mut old_pack_skip_px = 0;
            let mut old_pack_skip_rows = 0;
            let mut old_pack_pbo = 0;
            (p.get_integer_v)(GL_FRAMEBUFFER_BINDING, &mut old_fb);
            (p.get_integer_v)(GL_PACK_ALIGNMENT, &mut old_pack_align);
            (p.pixel_store_i)(GL_PACK_ALIGNMENT, 1);
            if p.is_gles3 {
                (p.get_integer_v)(GL_PIXEL_PACK_BUFFER_BINDING, &mut old_pack_pbo);
                (p.bind_buffer)(GL_PIXEL_PACK_BUFFER, 0);
                (p.get_integer_v)(GL_PACK_ROW_LENGTH, &mut old_pack_row_len);
                (p.get_integer_v)(GL_PACK_SKIP_PIXELS, &mut old_pack_skip_px);
                (p.get_integer_v)(GL_PACK_SKIP_ROWS, &mut old_pack_skip_rows);
                (p.pixel_store_i)(GL_PACK_ROW_LENGTH, 0);
                (p.pixel_store_i)(GL_PACK_SKIP_PIXELS, 0);
                (p.pixel_store_i)(GL_PACK_SKIP_ROWS, 0);
            }
            (p.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
            (p.framebuffer_texture_2d)(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                tex,
                0,
            );
            let mut snap = vec![0u8; len];
            read_pixels(0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, snap.as_mut_ptr().cast());
            (p.bind_framebuffer)(GL_FRAMEBUFFER, old_fb as GlUint);
            (p.pixel_store_i)(GL_PACK_ALIGNMENT, old_pack_align);
            if p.is_gles3 {
                (p.pixel_store_i)(GL_PACK_ROW_LENGTH, old_pack_row_len);
                (p.pixel_store_i)(GL_PACK_SKIP_PIXELS, old_pack_skip_px);
                (p.pixel_store_i)(GL_PACK_SKIP_ROWS, old_pack_skip_rows);
                (p.bind_buffer)(GL_PIXEL_PACK_BUFFER, old_pack_pbo as GlUint);
            }
            if let Ok(mut g) = SNAPSHOT_BUF.lock() {
                *g = Some((w as u32, h as u32, Arc::new(snap)));
            }
        }
    }

    impl Drop for Pass {
        fn drop(&mut self) {
            unsafe {
                let p = &self.p;
                let textures = [
                    self.upload,
                    self.output[0],
                    self.output[1],
                    self.history[0],
                    self.history[1],
                    self.direct[0],
                    self.direct[1],
                    self.ext_tex,
                ];
                (p.delete_textures)(textures.len() as GlSizei, textures.as_ptr());
                (p.delete_framebuffers)(1, &self.fbo);
                (p.delete_buffers)(1, &self.vbo);
                if self.vao != 0 {
                    if let Some(del_vao) = p.delete_vertex_arrays {
                        del_vao(1, &self.vao);
                    }
                }
                if self.program_oes != 0 {
                    (p.delete_program)(self.program_oes);
                }
                (p.delete_program)(self.program);
            }
        }
    }

    thread_local! {
        static PASS: RefCell<Option<Pass>> = const { RefCell::new(None) };
    }
    static AVAILABLE: AtomicBool = AtomicBool::new(false);
    static AHB_READY: AtomicBool = AtomicBool::new(false);
    static CONTEXT_GEN: AtomicU64 = AtomicU64::new(0);
    static FRAME_EPOCH: AtomicU64 = AtomicU64::new(1);
    static SNAPSHOT_REQ: AtomicBool = AtomicBool::new(false);
    static SNAPSHOT_BUF: Mutex<Option<(u32, u32, Arc<Vec<u8>>)>> = Mutex::new(None);

    pub(crate) fn setup(get_proc: &dyn Fn(&CStr) -> *const c_void) {
        teardown();
        let Some(procs) = Procs::load(get_proc) else {
            eprintln!("RetroBox GLES presenter unavailable: failed to load core GLES symbols");
            return;
        };
        let is_gles3 = procs.is_gles3;
        let has_oes = procs.has_external_oes;
        let has_egl = procs.egl_ahb.is_some();
        let pass = unsafe { Pass::new(procs) };
        if let Some(pass) = pass {
            let ahb_ok = pass.program_oes != 0 && pass.u_oes.is_some();
            PASS.with(|cell| *cell.borrow_mut() = Some(pass));
            AVAILABLE.store(true, Ordering::Release);
            AHB_READY.store(ahb_ok, Ordering::Release);
            retrobox_video::vulkan_frontend::set_ahb_presentation_ready(ahb_ok);
            CONTEXT_GEN.fetch_add(1, Ordering::AcqRel);
            println!(
                "RetroBox GLES presenter ready gles3={is_gles3} oes={has_oes} egl_ahb={has_egl} ahb_ready={ahb_ok}"
            );
        } else {
            eprintln!("RetroBox GLES presenter setup failed gles3={is_gles3} oes={has_oes}");
        }
    }

    pub(crate) fn teardown() {
        retrobox_video::vulkan_frontend::set_ahb_presentation_ready(false);
        AHB_READY.store(false, Ordering::Release);
        AVAILABLE.store(false, Ordering::Release);
        SNAPSHOT_REQ.store(false, Ordering::Release);
        if let Ok(mut g) = SNAPSHOT_BUF.lock() {
            g.take();
        }
        PASS.with(|cell| {
            cell.borrow_mut().take();
        });
    }

    pub(crate) fn available() -> bool {
        AVAILABLE.load(Ordering::Acquire)
    }

    pub(crate) fn ahb_import_available() -> bool {
        AHB_READY.load(Ordering::Acquire)
    }

    pub(crate) fn request_snapshot() {
        SNAPSHOT_REQ.store(true, Ordering::Release);
    }

    pub(crate) fn take_snapshot() -> Option<(u32, u32, Arc<Vec<u8>>)> {
        SNAPSHOT_BUF.lock().ok()?.take()
    }

    pub(crate) fn reset_session() {
        FRAME_EPOCH.fetch_add(1, Ordering::AcqRel);
        SNAPSHOT_REQ.store(false, Ordering::Release);
        if let Ok(mut g) = SNAPSHOT_BUF.lock() {
            g.take();
        }
        PASS.with(|cell| {
            if let Some(pass) = cell.borrow_mut().as_mut() {
                pass.pending = None;
                pass.prev_history_tex = 0;
                pass.last_temporal_mode = 0;
            }
        });
    }

    pub(crate) fn context_gen() -> u64 {
        CONTEXT_GEN.load(Ordering::Acquire)
    }

    pub(crate) fn flush() {
        PASS.with(|cell| {
            if let Some(pass) = cell.borrow_mut().as_mut() {
                if let Some(job) = pass.pending.take() {
                    unsafe {
                        match job {
                            PendingJob::Direct(d) => pass.draw_direct(d),
                            PendingJob::Shader(s) => pass.draw_shader(s),
                        }
                    }
                }
                if SNAPSHOT_REQ.swap(false, Ordering::AcqRel) {
                    unsafe {
                        pass.capture_snapshot();
                    }
                }
            }
        });
    }

    /// UI 线程调用：将一帧 RGBA 像素挂入 GLES 上传/着色器队列，返回 Slint `Image` 与 `source-clip` 矩形。
    pub(crate) fn stage_rgba(
        data: &Arc<Vec<u8>>,
        src_dims: [u32; 2],
        disp_dims: [u32; 2],
        opts: Options,
        speed: u32,
        extra_cut_y: u32,
        step_us: u64,
    ) -> Option<(slint::Image, [i32; 4])> {
        let [sw, sh] = src_dims;
        if sw == 0 || sh == 0 || sw > i32::MAX as u32 || sh > i32::MAX as u32 {
            return None;
        }
        let expected = (sw as usize).checked_mul(sh as usize)?.checked_mul(4)?;
        if data.len() < expected {
            return None;
        }
        let crop = compute_crop_uv_rect(sw, sh, opts.crop, extra_cut_y);
        let (rw, rh, shader_active) =
            gpu_target_dims(crop.vis_w, crop.vis_h, disp_dims[0], disp_dims[1], opts, speed);
        let has_crop = (crop.x0, crop.y0, crop.vis_w, crop.vis_h) != (0, 0, sw, sh);
        PASS.with(|cell| {
            let mut guard = cell.borrow_mut();
            let pass = guard.as_mut()?;
            if !needs_shader_fbo(opts, shader_active, false, false) {
                pass.prev_history_tex = 0;
                pass.last_temporal_mode = 0;
                pass.pending = Some(PendingJob::Direct(DirectJob {
                    src: Arc::clone(data),
                    dims: [sw as i32, sh as i32],
                    linear: opts.linear,
                }));
                let next_slot = 1 - pass.direct_idx;
                let tex = NonZeroU32::new(pass.direct[next_slot])?;
                let img = unsafe {
                    slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(tex, [sw, sh].into())
                }
                .origin(slint::BorrowedOpenGLTextureOrigin::TopLeft)
                .build();
                let clip = if has_crop {
                    [
                        crop.x0 as i32,
                        crop.y0 as i32,
                        crop.vis_w as i32,
                        crop.vis_h as i32,
                    ]
                } else {
                    [0, 0, 0, 0]
                };
                Some((img, clip))
            } else {
                pass.phase_counter = pass.phase_counter.wrapping_add(1);
                let mode = if shader_active { opts.effect } else { 0 };
                let step = if step_us == 0 { 0 } else { step_us.saturating_add(1) };
                pass.pending = Some(PendingJob::Shader(ShaderJob {
                    source: ShaderSource::Rgba(Arc::clone(data)),
                    src_dims: [sw as i32, sh as i32],
                    dst_dims: [rw as i32, rh as i32],
                    crop,
                    mode,
                    strength: opts.strength.min(100),
                    linear: opts.linear,
                    color: opts.color,
                    step_us: step,
                    phase_frame: (pass.phase_counter % 4096) as f32,
                }));
                let next_slot = 1 - pass.output_idx;
                let tex = NonZeroU32::new(pass.output[next_slot])?;
                let img = unsafe {
                    slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(tex, [rw, rh].into())
                }
                .origin(slint::BorrowedOpenGLTextureOrigin::TopLeft)
                .build();
                Some((img, [0, 0, 0, 0]))
            }
        })
    }

    /// UI 线程调用：直接将 Vulkan 端产出的 `AHardwareBuffer` 通过 `EGLImageKHR + GL_TEXTURE_EXTERNAL_OES`
    /// 送入单一 GPU FBO 着色/裁剪/色彩管线，全程零 CPU 拷贝与零 `glTexSubImage2D`。
    pub(crate) fn stage_ahb(
        ahb_ptr: usize,
        lease: Arc<NativeSurfaceLease>,
        src_dims: [u32; 2],
        disp_dims: [u32; 2],
        opts: Options,
        speed: u32,
        extra_cut_y: u32,
        step_us: u64,
    ) -> Option<slint::Image> {
        let [sw, sh] = src_dims;
        if ahb_ptr == 0 || sw == 0 || sh == 0 || sw > i32::MAX as u32 || sh > i32::MAX as u32 {
            return None;
        }
        let crop = compute_crop_uv_rect(sw, sh, opts.crop, extra_cut_y);
        let (rw, rh, shader_active) =
            gpu_target_dims(crop.vis_w, crop.vis_h, disp_dims[0], disp_dims[1], opts, speed);
        let _ = needs_shader_fbo(opts, shader_active, false, true);

        PASS.with(|cell| {
            let mut guard = cell.borrow_mut();
            let pass = guard.as_mut()?;
            if pass.program_oes == 0 || pass.u_oes.is_none() {
                return None;
            }
            pass.phase_counter = pass.phase_counter.wrapping_add(1);
            let mode = if shader_active { opts.effect } else { 0 };
            let step = if step_us == 0 { 0 } else { step_us.saturating_add(1) };
            pass.pending = Some(PendingJob::Shader(ShaderJob {
                source: ShaderSource::Ahb { ptr: ahb_ptr, _lease: lease },
                src_dims: [sw as i32, sh as i32],
                dst_dims: [rw as i32, rh as i32],
                crop,
                mode,
                strength: opts.strength.min(100),
                linear: opts.linear,
                color: opts.color,
                step_us: step,
                phase_frame: (pass.phase_counter % 4096) as f32,
            }));
            let next_slot = 1 - pass.output_idx;
            let tex = NonZeroU32::new(pass.output[next_slot])?;
            Some(
                unsafe {
                    slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(tex, [rw, rh].into())
                }
                .origin(slint::BorrowedOpenGLTextureOrigin::TopLeft)
                .build(),
            )
        })
    }
}

#[cfg(target_os = "android")]
pub(crate) use imp::{
    ahb_import_available, available, context_gen, flush, request_snapshot, reset_session, setup,
    stage_ahb, stage_rgba, take_snapshot, teardown,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_uv_rect_matches_xy_and_vertical_cut_bounds() {
        let full = compute_crop_uv_rect(256, 240, 0, 0);
        assert_eq!((full.x0, full.y0, full.vis_w, full.vis_h), (0, 0, 256, 240));
        assert!((full.u0 - 0.0).abs() < 1e-6 && (full.u1 - 1.0).abs() < 1e-6);

        let cropped = compute_crop_uv_rect(256, 240, 8, 12);
        // x0=8, vw=240; vh0=224 -> extra 12 cuts y0=8+6=14, vh=212
        assert_eq!((cropped.x0, cropped.y0, cropped.vis_w, cropped.vis_h), (8, 14, 240, 212));
        assert!((cropped.u0 - 8.0 / 256.0).abs() < 1e-6);
        assert!((cropped.v0 - 14.0 / 240.0).abs() < 1e-6);
        assert!((cropped.u1 - 248.0 / 256.0).abs() < 1e-6);
        assert!((cropped.v1 - 226.0 / 240.0).abs() < 1e-6);
    }

    #[test]
    fn gpu_target_dims_respects_pixel_budget_and_temporal_speed_gate() {
        let off = Options::default();
        assert_eq!(gpu_target_dims(256, 224, 1920, 1080, off, 1), (256, 224, false));

        let crt = Options {
            effect: 2,
            strength: 60,
            ..Default::default()
        };
        assert_eq!(gpu_target_dims(256, 224, 1920, 1080, crt, 1), (768, 672, true));

        // High-res frame is bounded under MAX_GPU_SHADER_PIXELS
        let (rw, rh, active) = gpu_target_dims(1920, 1080, 1920, 1080, crt, 1);
        assert!(!active); // crt needs dst[1] > vis[1], 1080 is already > max budget scale 1
        assert_eq!((rw, rh), (1920, 1080));

        // Temporal mode disables on fast-forward speed > 1
        let phosphor = Options {
            effect: 12,
            strength: 70,
            ..Default::default()
        };
        assert_eq!(gpu_target_dims(256, 224, 1024, 896, phosphor, 1).2, true);
        assert_eq!(gpu_target_dims(256, 224, 1024, 896, phosphor, 2), (256, 224, false));
    }

    #[test]
    fn shader_sources_have_gles_100_compatibility() {
        assert!(VERT_SRC.starts_with("#version 100"));
        for external in [false, true] {
            let frag = build_frag_src(external);
            assert!(frag.starts_with("#version 100"));
            assert!(!frag.contains("texelFetch"));
            assert!(!frag.contains("gl_VertexID"));
            assert!(!frag.contains("texture("));
            if external {
                assert!(frag.contains("#extension GL_OES_EGL_image_external : require"));
                assert!(frag.contains("uniform samplerExternalOES uTex;"));
            } else {
                assert!(frag.contains("uniform sampler2D uTex;"));
            }
        }
    }
}
