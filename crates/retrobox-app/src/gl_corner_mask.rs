//! 无边框圆角窗口在 OpenGL 渲染完成后的四角圆角透明度裁剪（AfterRendering 轻量通道）。
//!
//! 背景：FemtoVG 对带 `border-radius > 0` 的 `clip: true` 容器会分配整窗离屏 FBO 并在每一帧
//! 拷贝全部子节点。游玩页（及全站 OpenGL 窗口）改为仅在 `AfterRendering` 对四个
//! `14px` 逻辑圆角小方块执行一次 SDF `GL_ZERO, GL_ONE_MINUS_SRC_ALPHA` 擦除，
//! 既完全消除全屏离屏 FBO 开销，又确保游戏画面、底色与浮层不会覆盖窗口四角圆角。
//! 软件渲染器或非 OpenGL 后端保持 `gl-corner-mask-active = false`，自动回退 Slint `clip`。

use std::ffi::{c_char, c_void, CStr};

/// 主窗口无边框逻辑圆角半径（与 `Theme.radius-window` = `14px` 保持一致）。
pub const WINDOW_CORNER_RADIUS_LOGICAL: f32 = 14.0;

type GlBoolean = u8;
type GlEnum = u32;
type GlInt = i32;
type GlSizei = i32;
type GlSizeiptr = isize;
type GlUint = u32;
type GlFloat = f32;

const GL_ZERO: GlEnum = 0;
const GL_ONE_MINUS_SRC_ALPHA: GlEnum = 0x0303;
const GL_TRIANGLES: GlEnum = 0x0004;
const GL_FLOAT: GlEnum = 0x1406;
const GL_BLEND: GlEnum = 0x0BE2;
const GL_CULL_FACE: GlEnum = 0x0B44;
const GL_DEPTH_TEST: GlEnum = 0x0B71;
const GL_SCISSOR_TEST: GlEnum = 0x0C11;
const GL_STENCIL_TEST: GlEnum = 0x0B90;
const GL_VIEWPORT: GlEnum = 0x0BA2;
const GL_COLOR_WRITEMASK: GlEnum = 0x0C23;
const GL_VERSION: GlEnum = 0x1F02;
const GL_FUNC_ADD: GlEnum = 0x8006;
const GL_BLEND_EQUATION_RGB: GlEnum = 0x8009;
const GL_BLEND_EQUATION_ALPHA: GlEnum = 0x883D;
const GL_BLEND_DST_RGB: GlEnum = 0x80C8;
const GL_BLEND_SRC_RGB: GlEnum = 0x80C9;
const GL_BLEND_DST_ALPHA: GlEnum = 0x80CA;
const GL_BLEND_SRC_ALPHA: GlEnum = 0x80CB;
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

type GlGetStringFn = unsafe extern "system" fn(GlEnum) -> *const u8;
type GlGetErrorFn = unsafe extern "system" fn() -> GlEnum;
type GlGetIntegervFn = unsafe extern "system" fn(GlEnum, *mut GlInt);
type GlGetBooleanvFn = unsafe extern "system" fn(GlEnum, *mut GlBoolean);
type GlIsEnabledFn = unsafe extern "system" fn(GlEnum) -> GlBoolean;
type GlEnableFn = unsafe extern "system" fn(GlEnum);
type GlDisableFn = unsafe extern "system" fn(GlEnum);
type GlViewportFn = unsafe extern "system" fn(GlInt, GlInt, GlSizei, GlSizei);
type GlColorMaskFn = unsafe extern "system" fn(GlBoolean, GlBoolean, GlBoolean, GlBoolean);
type GlBlendFuncFn = unsafe extern "system" fn(GlEnum, GlEnum);
type GlBlendFuncSeparateFn = unsafe extern "system" fn(GlEnum, GlEnum, GlEnum, GlEnum);
type GlBlendEquationFn = unsafe extern "system" fn(GlEnum);
type GlBlendEquationSeparateFn = unsafe extern "system" fn(GlEnum, GlEnum);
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
type GlUniform1fFn = unsafe extern "system" fn(GlInt, GlFloat);
type GlUniform2fFn = unsafe extern "system" fn(GlInt, GlFloat, GlFloat);
type GlGenBuffersFn = unsafe extern "system" fn(GlSizei, *mut GlUint);
type GlBindBufferFn = unsafe extern "system" fn(GlEnum, GlUint);
type GlBufferDataFn = unsafe extern "system" fn(GlEnum, GlSizeiptr, *const c_void, GlEnum);
type GlDeleteBuffersFn = unsafe extern "system" fn(GlSizei, *const GlUint);
type GlEnableVertexAttribArrayFn = unsafe extern "system" fn(GlUint);
type GlDisableVertexAttribArrayFn = unsafe extern "system" fn(GlUint);
type GlGetVertexAttribivFn = unsafe extern "system" fn(GlUint, GlEnum, *mut GlInt);
type GlVertexAttribPointerFn =
    unsafe extern "system" fn(GlUint, GlInt, GlEnum, GlBoolean, GlSizei, *const c_void);
type GlDrawArraysFn = unsafe extern "system" fn(GlEnum, GlInt, GlSizei);
type GlGenVertexArraysFn = unsafe extern "system" fn(GlSizei, *mut GlUint);
type GlBindVertexArrayFn = unsafe extern "system" fn(GlUint);
type GlDeleteVertexArraysFn = unsafe extern "system" fn(GlSizei, *const GlUint);

#[derive(Clone, Copy)]
struct GlProcs {
    get_string: GlGetStringFn,
    get_error: Option<GlGetErrorFn>,
    get_integer_v: GlGetIntegervFn,
    get_boolean_v: GlGetBooleanvFn,
    is_enabled: GlIsEnabledFn,
    enable: GlEnableFn,
    disable: GlDisableFn,
    viewport: GlViewportFn,
    color_mask: GlColorMaskFn,
    blend_func: GlBlendFuncFn,
    blend_func_separate: Option<GlBlendFuncSeparateFn>,
    blend_equation: Option<GlBlendEquationFn>,
    blend_equation_separate: Option<GlBlendEquationSeparateFn>,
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
    uniform_1f: GlUniform1fFn,
    uniform_2f: GlUniform2fFn,
    gen_buffers: GlGenBuffersFn,
    bind_buffer: GlBindBufferFn,
    buffer_data: GlBufferDataFn,
    delete_buffers: GlDeleteBuffersFn,
    enable_vertex_attrib_array: GlEnableVertexAttribArrayFn,
    disable_vertex_attrib_array: GlDisableVertexAttribArrayFn,
    get_vertex_attrib_iv: Option<GlGetVertexAttribivFn>,
    vertex_attrib_pointer: GlVertexAttribPointerFn,
    draw_arrays: GlDrawArraysFn,
    gen_vertex_arrays: Option<GlGenVertexArraysFn>,
    bind_vertex_array: Option<GlBindVertexArrayFn>,
    delete_vertex_arrays: Option<GlDeleteVertexArraysFn>,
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

impl GlProcs {
    fn load(get_proc: &dyn Fn(&CStr) -> *const c_void) -> Option<Self> {
        unsafe {
            Some(Self {
                get_string: load_sym(get_proc, c"glGetString")?,
                get_error: load_sym(get_proc, c"glGetError"),
                get_integer_v: load_sym(get_proc, c"glGetIntegerv")?,
                get_boolean_v: load_sym(get_proc, c"glGetBooleanv")?,
                is_enabled: load_sym(get_proc, c"glIsEnabled")?,
                enable: load_sym(get_proc, c"glEnable")?,
                disable: load_sym(get_proc, c"glDisable")?,
                viewport: load_sym(get_proc, c"glViewport")?,
                color_mask: load_sym(get_proc, c"glColorMask")?,
                blend_func: load_sym(get_proc, c"glBlendFunc")?,
                blend_func_separate: load_sym(get_proc, c"glBlendFuncSeparate"),
                blend_equation: load_sym(get_proc, c"glBlendEquation"),
                blend_equation_separate: load_sym(get_proc, c"glBlendEquationSeparate"),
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
                uniform_1f: load_sym(get_proc, c"glUniform1f")?,
                uniform_2f: load_sym(get_proc, c"glUniform2f")?,
                gen_buffers: load_sym(get_proc, c"glGenBuffers")?,
                bind_buffer: load_sym(get_proc, c"glBindBuffer")?,
                buffer_data: load_sym(get_proc, c"glBufferData")?,
                delete_buffers: load_sym(get_proc, c"glDeleteBuffers")?,
                enable_vertex_attrib_array: load_sym(get_proc, c"glEnableVertexAttribArray")?,
                disable_vertex_attrib_array: load_sym(get_proc, c"glDisableVertexAttribArray")?,
                get_vertex_attrib_iv: load_sym(get_proc, c"glGetVertexAttribiv"),
                vertex_attrib_pointer: load_sym(get_proc, c"glVertexAttribPointer")?,
                draw_arrays: load_sym(get_proc, c"glDrawArrays")?,
                gen_vertex_arrays: load_sym(get_proc, c"glGenVertexArrays"),
                bind_vertex_array: load_sym(get_proc, c"glBindVertexArray"),
                delete_vertex_arrays: load_sym(get_proc, c"glDeleteVertexArrays"),
            })
        }
    }
}

/// 四个窗口角落的小方块顶点（每顶点 `(anchor_x, anchor_y, dir_x, dir_y)`，共 24 顶点 = 4×2 三角形）。
const CORNER_QUAD_VERTICES: [f32; 24 * 4] = [
    // 左下角 [0, pad] × [0, pad]
    0.0, 0.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0,
    0.0, 0.0, 1.0, 1.0,
    0.0, 0.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 1.0,
    0.0, 0.0, 0.0, 1.0,
    // 右下角 [W - pad, W] × [0, pad]
    1.0, 0.0, -1.0, 0.0,
    1.0, 0.0, 0.0, 0.0,
    1.0, 0.0, 0.0, 1.0,
    1.0, 0.0, -1.0, 0.0,
    1.0, 0.0, 0.0, 1.0,
    1.0, 0.0, -1.0, 1.0,
    // 左上角 [0, pad] × [H - pad, H]
    0.0, 1.0, 0.0, -1.0,
    0.0, 1.0, 1.0, -1.0,
    0.0, 1.0, 1.0, 0.0,
    0.0, 1.0, 0.0, -1.0,
    0.0, 1.0, 1.0, 0.0,
    0.0, 1.0, 0.0, 0.0,
    // 右上角 [W - pad, W] × [H - pad, H]
    1.0, 1.0, -1.0, -1.0,
    1.0, 1.0, 0.0, -1.0,
    1.0, 1.0, 0.0, 0.0,
    1.0, 1.0, -1.0, -1.0,
    1.0, 1.0, 0.0, 0.0,
    1.0, 1.0, -1.0, 0.0,
];

/// 可选的 GLSL 着色器方言，按目标上下文兼容性从高到低依次尝试。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShaderVariant {
    Glsl150,
    Glsl120,
    Glsl100,
}

const DESKTOP_CANDIDATES: [ShaderVariant; 3] = [
    ShaderVariant::Glsl150,
    ShaderVariant::Glsl120,
    ShaderVariant::Glsl100,
];
const GLES_CANDIDATES: [ShaderVariant; 1] = [ShaderVariant::Glsl100];

/// 返回当前 OpenGL 类型（Desktop GL vs OpenGL ES）应尝试的 GLSL 版本序列。
#[doc(hidden)]
pub fn shader_candidates(is_gles: bool) -> &'static [ShaderVariant] {
    if is_gles {
        &GLES_CANDIDATES
    } else {
        &DESKTOP_CANDIDATES
    }
}

/// 根据 `GL_VERSION` 字符串判断是否具备标准 `glGenVertexArrays` / `GL_VERTEX_ARRAY_BINDING` 支持（GL 3.0+ 或 GLES 3.0+）。
#[doc(hidden)]
pub fn gl_supports_core_vao(version: &str) -> bool {
    let trimmed = version.trim();
    let num_part = trimmed
        .strip_prefix("OpenGL ES-CM ")
        .or_else(|| trimmed.strip_prefix("OpenGL ES-CL "))
        .or_else(|| trimmed.strip_prefix("OpenGL ES "))
        .unwrap_or(trimmed);
    let major = num_part
        .split('.')
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    major >= 3
}

fn shader_sources(variant: ShaderVariant) -> (&'static str, &'static str) {
    match variant {
        ShaderVariant::Glsl150 => (
            "#version 150\n\
             in vec4 aCorner;\n\
             uniform vec2 uScreenSize;\n\
             uniform float uPad;\n\
             void main() {\n\
                 vec2 px = aCorner.xy * uScreenSize + aCorner.zw * uPad;\n\
                 vec2 ndc = (px / uScreenSize) * 2.0 - 1.0;\n\
                 gl_Position = vec4(ndc, 0.0, 1.0);\n\
             }\n",
            "#version 150\n\
             uniform vec2 uScreenSize;\n\
             uniform float uRadius;\n\
             out vec4 fragColor;\n\
             void main() {\n\
                 vec2 halfSize = uScreenSize * 0.5;\n\
                 vec2 q = abs(gl_FragCoord.xy - halfSize) - (halfSize - vec2(uRadius));\n\
                 float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - uRadius;\n\
                 float maskOut = clamp(d + 0.5, 0.0, 1.0);\n\
                 fragColor = vec4(0.0, 0.0, 0.0, maskOut);\n\
             }\n",
        ),
        ShaderVariant::Glsl120 => (
            "#version 120\n\
             attribute vec4 aCorner;\n\
             uniform vec2 uScreenSize;\n\
             uniform float uPad;\n\
             void main() {\n\
                 vec2 px = aCorner.xy * uScreenSize + aCorner.zw * uPad;\n\
                 vec2 ndc = (px / uScreenSize) * 2.0 - 1.0;\n\
                 gl_Position = vec4(ndc, 0.0, 1.0);\n\
             }\n",
            "#version 120\n\
             uniform vec2 uScreenSize;\n\
             uniform float uRadius;\n\
             void main() {\n\
                 vec2 halfSize = uScreenSize * 0.5;\n\
                 vec2 q = abs(gl_FragCoord.xy - halfSize) - (halfSize - vec2(uRadius));\n\
                 float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - uRadius;\n\
                 float maskOut = clamp(d + 0.5, 0.0, 1.0);\n\
                 gl_FragColor = vec4(0.0, 0.0, 0.0, maskOut);\n\
             }\n",
        ),
        ShaderVariant::Glsl100 => (
            "#version 100\n\
             attribute vec4 aCorner;\n\
             uniform vec2 uScreenSize;\n\
             uniform float uPad;\n\
             void main() {\n\
                 vec2 px = aCorner.xy * uScreenSize + aCorner.zw * uPad;\n\
                 vec2 ndc = (px / uScreenSize) * 2.0 - 1.0;\n\
                 gl_Position = vec4(ndc, 0.0, 1.0);\n\
             }\n",
            "#version 100\n\
             #ifdef GL_ES\n\
             #ifdef GL_FRAGMENT_PRECISION_HIGH\n\
             precision highp float;\n\
             #else\n\
             precision mediump float;\n\
             #endif\n\
             #endif\n\
             uniform vec2 uScreenSize;\n\
             uniform float uRadius;\n\
             void main() {\n\
                 vec2 halfSize = uScreenSize * 0.5;\n\
                 vec2 q = abs(gl_FragCoord.xy - halfSize) - (halfSize - vec2(uRadius));\n\
                 float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - uRadius;\n\
                 float maskOut = clamp(d + 0.5, 0.0, 1.0);\n\
                 gl_FragColor = vec4(0.0, 0.0, 0.0, maskOut);\n\
             }\n",
        ),
    }
}

/// 单帧圆角遮罩物理像素几何参数。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CornerMaskParams {
    pub fb_width: u32,
    pub fb_height: u32,
    pub radius_px: f32,
    pub pad_px: f32,
}

/// 判断当前窗口状态是否需要应用无边框圆角遮罩。
#[doc(hidden)]
pub fn should_apply_corner_mask(maximized: bool, full_screen: bool, native_frame: bool) -> bool {
    !maximized && !full_screen && !native_frame
}

/// 根据物理帧缓冲尺寸、缩放倍率与逻辑圆角半径计算四角遮罩像素参数。
#[doc(hidden)]
pub fn compute_corner_mask_params(
    fb_width: u32,
    fb_height: u32,
    scale_factor: f32,
    radius_logical: f32,
) -> Option<CornerMaskParams> {
    if fb_width == 0 || fb_height == 0 || !scale_factor.is_finite() || !radius_logical.is_finite()
    {
        return None;
    }
    if scale_factor <= 0.0 || radius_logical <= 0.0 {
        return None;
    }
    let w = fb_width as f32;
    let h = fb_height as f32;
    let radius_px = (radius_logical * scale_factor).min(0.5 * w).min(0.5 * h);
    if radius_px <= 0.0 {
        return None;
    }
    let pad_px = (radius_px.ceil() + 2.0).min(0.5 * w).min(0.5 * h);
    Some(CornerMaskParams {
        fb_width,
        fb_height,
        radius_px,
        pad_px,
    })
}

/// 与片元着色器完全一致的圆角矩形外侧擦除系数（`0.0` = 完全保留，`1.0` = 完全擦除为透明）。
#[doc(hidden)]
pub fn corner_mask_out(
    frag_x: f32,
    frag_y: f32,
    fb_width: f32,
    fb_height: f32,
    radius_px: f32,
) -> f32 {
    let half_w = fb_width * 0.5;
    let half_h = fb_height * 0.5;
    let qx = (frag_x - half_w).abs() - (half_w - radius_px);
    let qy = (frag_y - half_h).abs() - (half_h - radius_px);
    let out_len = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let in_dist = qx.max(qy).min(0.0);
    let d = out_len + in_dist - radius_px;
    (d + 0.5).clamp(0.0, 1.0)
}

unsafe fn compile_shader(procs: &GlProcs, kind: GlEnum, src: &str) -> Option<GlUint> {
    unsafe {
        let shader = (procs.create_shader)(kind);
        if shader == 0 {
            return None;
        }
        let ptr = src.as_ptr().cast::<c_char>();
        let len = src.len() as GlInt;
        (procs.shader_source)(shader, 1, &ptr, &len);
        (procs.compile_shader)(shader);
        let mut status: GlInt = 0;
        (procs.get_shader_iv)(shader, GL_COMPILE_STATUS, &mut status);
        if status == 0 {
            (procs.delete_shader)(shader);
            return None;
        }
        Some(shader)
    }
}

unsafe fn build_program(procs: &GlProcs, is_gles: bool) -> Option<GlUint> {
    for &variant in shader_candidates(is_gles) {
        let (vs_src, fs_src) = shader_sources(variant);
        unsafe {
            let Some(vs) = compile_shader(procs, GL_VERTEX_SHADER, vs_src) else {
                continue;
            };
            let Some(fs) = compile_shader(procs, GL_FRAGMENT_SHADER, fs_src) else {
                (procs.delete_shader)(vs);
                continue;
            };
            let program = (procs.create_program)();
            if program == 0 {
                (procs.delete_shader)(vs);
                (procs.delete_shader)(fs);
                continue;
            }
            (procs.attach_shader)(program, vs);
            (procs.attach_shader)(program, fs);
            (procs.bind_attrib_location)(program, 0, c"aCorner".as_ptr());
            (procs.link_program)(program);
            (procs.delete_shader)(vs);
            (procs.delete_shader)(fs);
            let mut linked: GlInt = 0;
            (procs.get_program_iv)(program, GL_LINK_STATUS, &mut linked);
            if linked != 0 {
                return Some(program);
            }
            (procs.delete_program)(program);
        }
    }
    None
}

/// 持有 OpenGL 四角圆角擦除着色器、静态顶点缓冲与可选 VAO 的状态对象。
pub(crate) struct GlCornerMask {
    procs: GlProcs,
    program: GlUint,
    vbo: GlUint,
    vao: GlUint,
    loc_screen_size: GlInt,
    loc_radius: GlInt,
    loc_pad: GlInt,
}

impl GlCornerMask {
    /// 在 Slint `RenderingSetup` 阶段加载 OpenGL 入口并编译四角圆角遮罩管线。
    pub(crate) fn setup(get_proc: &dyn Fn(&CStr) -> *const c_void) -> Option<Self> {
        let procs = GlProcs::load(get_proc)?;
        unsafe {
            let ver_ptr = (procs.get_string)(GL_VERSION);
            let ver_str = if ver_ptr.is_null() {
                ""
            } else {
                CStr::from_ptr(ver_ptr.cast::<c_char>())
                    .to_str()
                    .unwrap_or("")
            };
            let is_gles = ver_str.starts_with("OpenGL ES");
            let use_vao = gl_supports_core_vao(ver_str);

            let program = build_program(&procs, is_gles)?;
            let loc_screen_size = (procs.get_uniform_location)(program, c"uScreenSize".as_ptr());
            let loc_radius = (procs.get_uniform_location)(program, c"uRadius".as_ptr());
            let loc_pad = (procs.get_uniform_location)(program, c"uPad".as_ptr());
            if loc_screen_size < 0 || loc_radius < 0 || loc_pad < 0 {
                (procs.delete_program)(program);
                return None;
            }

            let mut prev_array_buf: GlInt = 0;
            (procs.get_integer_v)(GL_ARRAY_BUFFER_BINDING, &mut prev_array_buf);

            let mut vbo: GlUint = 0;
            (procs.gen_buffers)(1, &mut vbo);
            if vbo == 0 {
                (procs.delete_program)(program);
                return None;
            }
            (procs.bind_buffer)(GL_ARRAY_BUFFER, vbo);
            (procs.buffer_data)(
                GL_ARRAY_BUFFER,
                std::mem::size_of_val(&CORNER_QUAD_VERTICES) as GlSizeiptr,
                CORNER_QUAD_VERTICES.as_ptr().cast::<c_void>(),
                GL_STATIC_DRAW,
            );

            let mut vao: GlUint = 0;
            if use_vao {
                if let (Some(gen_vaos), Some(bind_vao), Some(_del_vaos)) = (
                    procs.gen_vertex_arrays,
                    procs.bind_vertex_array,
                    procs.delete_vertex_arrays,
                ) {
                    if let Some(get_err) = procs.get_error {
                        while get_err() != 0 {}
                    }
                    let mut prev_vao: GlInt = 0;
                    (procs.get_integer_v)(GL_VERTEX_ARRAY_BINDING, &mut prev_vao);
                    let mut candidate_vao: GlUint = 0;
                    gen_vaos(1, &mut candidate_vao);
                    let gen_ok = procs.get_error.is_none_or(|f| f() == 0);
                    if candidate_vao != 0 && gen_ok {
                        bind_vao(candidate_vao);
                        let bind_ok = procs.get_error.is_none_or(|f| f() == 0);
                        if bind_ok {
                            (procs.bind_buffer)(GL_ARRAY_BUFFER, vbo);
                            (procs.enable_vertex_attrib_array)(0);
                            (procs.vertex_attrib_pointer)(
                                0,
                                4,
                                GL_FLOAT,
                                0,
                                (4 * std::mem::size_of::<f32>()) as GlSizei,
                                std::ptr::null(),
                            );
                            vao = candidate_vao;
                        }
                        bind_vao(prev_vao as GlUint);
                    }
                    if vao == 0 && candidate_vao != 0 {
                        if let Some(del_vaos) = procs.delete_vertex_arrays {
                            del_vaos(1, &candidate_vao);
                        }
                    }
                    if let Some(get_err) = procs.get_error {
                        while get_err() != 0 {}
                    }
                }
            }

            (procs.bind_buffer)(GL_ARRAY_BUFFER, prev_array_buf as GlUint);

            Some(Self {
                procs,
                program,
                vbo,
                vao,
                loc_screen_size,
                loc_radius,
                loc_pad,
            })
        }
    }

    /// 在 Slint `AfterRendering` 阶段将当前帧缓冲四个圆角外侧像素透明化。
    pub(crate) fn apply(&self, params: CornerMaskParams) {
        let p = &self.procs;
        unsafe {
            let mut prev_program: GlInt = 0;
            let mut prev_array_buf: GlInt = 0;
            let mut prev_vao: GlInt = 0;
            let mut prev_attrib0_enabled: GlInt = 0;
            let mut prev_viewport: [GlInt; 4] = [0; 4];
            let mut prev_blend_src_rgb: GlInt = 0;
            let mut prev_blend_dst_rgb: GlInt = 0;
            let mut prev_blend_src_alpha: GlInt = 0;
            let mut prev_blend_dst_alpha: GlInt = 0;
            let mut prev_blend_eq_rgb: GlInt = 0;
            let mut prev_blend_eq_alpha: GlInt = 0;
            let mut prev_color_mask: [GlBoolean; 4] = [1; 4];

            (p.get_integer_v)(GL_CURRENT_PROGRAM, &mut prev_program);
            (p.get_integer_v)(GL_ARRAY_BUFFER_BINDING, &mut prev_array_buf);
            if self.vao != 0 {
                (p.get_integer_v)(GL_VERTEX_ARRAY_BINDING, &mut prev_vao);
            } else if let Some(get_attr) = p.get_vertex_attrib_iv {
                get_attr(0, GL_VERTEX_ATTRIB_ARRAY_ENABLED, &mut prev_attrib0_enabled);
            }
            (p.get_integer_v)(GL_VIEWPORT, prev_viewport.as_mut_ptr());
            (p.get_integer_v)(GL_BLEND_SRC_RGB, &mut prev_blend_src_rgb);
            (p.get_integer_v)(GL_BLEND_DST_RGB, &mut prev_blend_dst_rgb);
            (p.get_integer_v)(GL_BLEND_SRC_ALPHA, &mut prev_blend_src_alpha);
            (p.get_integer_v)(GL_BLEND_DST_ALPHA, &mut prev_blend_dst_alpha);
            (p.get_integer_v)(GL_BLEND_EQUATION_RGB, &mut prev_blend_eq_rgb);
            (p.get_integer_v)(GL_BLEND_EQUATION_ALPHA, &mut prev_blend_eq_alpha);
            (p.get_boolean_v)(GL_COLOR_WRITEMASK, prev_color_mask.as_mut_ptr());

            let prev_blend = (p.is_enabled)(GL_BLEND) != 0;
            let prev_scissor = (p.is_enabled)(GL_SCISSOR_TEST) != 0;
            let prev_depth = (p.is_enabled)(GL_DEPTH_TEST) != 0;
            let prev_stencil = (p.is_enabled)(GL_STENCIL_TEST) != 0;
            let prev_cull = (p.is_enabled)(GL_CULL_FACE) != 0;

            (p.viewport)(0, 0, params.fb_width as GlSizei, params.fb_height as GlSizei);
            (p.disable)(GL_SCISSOR_TEST);
            (p.disable)(GL_DEPTH_TEST);
            (p.disable)(GL_STENCIL_TEST);
            (p.disable)(GL_CULL_FACE);
            (p.color_mask)(1, 1, 1, 1);
            (p.enable)(GL_BLEND);
            if let Some(eq_sep) = p.blend_equation_separate {
                eq_sep(GL_FUNC_ADD, GL_FUNC_ADD);
            } else if let Some(eq) = p.blend_equation {
                eq(GL_FUNC_ADD);
            }
            if let Some(func_sep) = p.blend_func_separate {
                func_sep(
                    GL_ZERO,
                    GL_ONE_MINUS_SRC_ALPHA,
                    GL_ZERO,
                    GL_ONE_MINUS_SRC_ALPHA,
                );
            } else {
                (p.blend_func)(GL_ZERO, GL_ONE_MINUS_SRC_ALPHA);
            }

            (p.use_program)(self.program);
            (p.uniform_2f)(
                self.loc_screen_size,
                params.fb_width as f32,
                params.fb_height as f32,
            );
            (p.uniform_1f)(self.loc_radius, params.radius_px);
            (p.uniform_1f)(self.loc_pad, params.pad_px);

            if self.vao != 0 {
                if let Some(bind_vao) = p.bind_vertex_array {
                    bind_vao(self.vao);
                }
            } else {
                (p.bind_buffer)(GL_ARRAY_BUFFER, self.vbo);
                (p.enable_vertex_attrib_array)(0);
                (p.vertex_attrib_pointer)(
                    0,
                    4,
                    GL_FLOAT,
                    0,
                    (4 * std::mem::size_of::<f32>()) as GlSizei,
                    std::ptr::null(),
                );
            }

            (p.draw_arrays)(GL_TRIANGLES, 0, 24);

            if self.vao != 0 {
                if let Some(bind_vao) = p.bind_vertex_array {
                    bind_vao(prev_vao as GlUint);
                }
            } else {
                if prev_attrib0_enabled == 0 {
                    (p.disable_vertex_attrib_array)(0);
                }
                (p.bind_buffer)(GL_ARRAY_BUFFER, prev_array_buf as GlUint);
            }
            (p.use_program)(prev_program as GlUint);

            if let Some(func_sep) = p.blend_func_separate {
                func_sep(
                    prev_blend_src_rgb as GlEnum,
                    prev_blend_dst_rgb as GlEnum,
                    prev_blend_src_alpha as GlEnum,
                    prev_blend_dst_alpha as GlEnum,
                );
            } else {
                (p.blend_func)(prev_blend_src_rgb as GlEnum, prev_blend_dst_rgb as GlEnum);
            }
            if let Some(eq_sep) = p.blend_equation_separate {
                eq_sep(prev_blend_eq_rgb as GlEnum, prev_blend_eq_alpha as GlEnum);
            } else if let Some(eq) = p.blend_equation {
                eq(prev_blend_eq_rgb as GlEnum);
            }

            (p.color_mask)(
                prev_color_mask[0],
                prev_color_mask[1],
                prev_color_mask[2],
                prev_color_mask[3],
            );
            (p.viewport)(
                prev_viewport[0],
                prev_viewport[1],
                prev_viewport[2],
                prev_viewport[3],
            );
            if !prev_blend {
                (p.disable)(GL_BLEND);
            }
            if prev_scissor {
                (p.enable)(GL_SCISSOR_TEST);
            }
            if prev_depth {
                (p.enable)(GL_DEPTH_TEST);
            }
            if prev_stencil {
                (p.enable)(GL_STENCIL_TEST);
            }
            if prev_cull {
                (p.enable)(GL_CULL_FACE);
            }
        }
    }

    /// 在 Slint `RenderingTeardown` 阶段（上下文仍为 current）释放 GPU 资源。
    pub(crate) fn teardown(self) {
        let p = &self.procs;
        unsafe {
            if self.vao != 0 {
                if let Some(del_vaos) = p.delete_vertex_arrays {
                    del_vaos(1, &self.vao);
                }
            }
            if self.vbo != 0 {
                (p.delete_buffers)(1, &self.vbo);
            }
            if self.program != 0 {
                (p.delete_program)(self.program);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_mask_params_handle_retina_and_degenerate_sizes() {
        assert_eq!(compute_corner_mask_params(0, 720, 2.0, 14.0), None);
        assert_eq!(compute_corner_mask_params(1280, 0, 2.0, 14.0), None);
        assert_eq!(compute_corner_mask_params(1280, 720, 0.0, 14.0), None);

        let p = compute_corner_mask_params(2560, 1440, 2.0, 14.0).unwrap();
        assert_eq!(p.radius_px, 28.0);
        assert_eq!(p.pad_px, 30.0);

        let tiny = compute_corner_mask_params(20, 20, 2.0, 14.0).unwrap();
        assert_eq!(tiny.radius_px, 10.0);
        assert_eq!(tiny.pad_px, 10.0);
    }

    #[test]
    fn corner_sdf_erases_all_four_outer_corners_and_preserves_interior_and_quad_edges() {
        let w = 2560.0;
        let h = 1440.0;
        let r = 28.0;
        let pad = 30.0;

        // 四个极端外角（像素中心 0.5）必须被完全抹除
        assert_eq!(corner_mask_out(0.5, 0.5, w, h, r), 1.0);
        assert_eq!(corner_mask_out(w - 0.5, 0.5, w, h, r), 1.0);
        assert_eq!(corner_mask_out(0.5, h - 0.5, w, h, r), 1.0);
        assert_eq!(corner_mask_out(w - 0.5, h - 0.5, w, h, r), 1.0);

        // 圆角内侧边缘及方框内接边必须完全保留，不产生接缝
        assert_eq!(corner_mask_out(r, r, w, h, r), 0.0);
        assert_eq!(corner_mask_out(pad - 0.5, 0.5, w, h, r), 0.0);
        assert_eq!(corner_mask_out(0.5, pad - 0.5, w, h, r), 0.0);
        assert_eq!(corner_mask_out(pad - 0.5, pad - 0.5, w, h, r), 0.0);
        assert_eq!(corner_mask_out(w - pad + 0.5, h - pad + 0.5, w, h, r), 0.0);

        // 圆弧正上方（x = r - d_arc, y = r - d_arc）介于 0 和 1 之间（抗锯齿过渡）
        let arc_pt = r - r / std::f32::consts::SQRT_2;
        let mid = corner_mask_out(arc_pt, arc_pt, w, h, r);
        assert!(mid > 0.1 && mid < 0.9, "arc AA sample was {mid}");
    }

    #[test]
    fn shader_candidates_and_state_gates_are_consistent() {
        assert_eq!(
            shader_candidates(false),
            &[ShaderVariant::Glsl150, ShaderVariant::Glsl120, ShaderVariant::Glsl100]
        );
        assert_eq!(shader_candidates(true), &[ShaderVariant::Glsl100]);

        assert!(should_apply_corner_mask(false, false, false));
        assert!(!should_apply_corner_mask(true, false, false));
        assert!(!should_apply_corner_mask(false, true, false));
        assert!(!should_apply_corner_mask(false, false, true));

        assert!(!gl_supports_core_vao("2.1 Metal - 89.4"));
        assert!(gl_supports_core_vao("3.2 Metal - 89.4"));
        assert!(gl_supports_core_vao("4.1 INTEL-22.5.11"));
        assert!(!gl_supports_core_vao("OpenGL ES 2.0 ANGLE"));
        assert!(gl_supports_core_vao("OpenGL ES 3.0 Mesa 24.0"));
    }

    #[test]
    fn real_opengl_corner_mask_clears_four_corners_and_preserves_interior() {
        use retrobox_video::gl_frontend;
        use std::sync::Mutex;

        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());

        for (core_profile, major, minor) in [(true, 3, 2), (false, 2, 1)] {
            let Ok(frontend) = gl_frontend::create(core_profile, true, false, major, minor) else {
                continue;
            };
            gl_frontend::install(frontend);
            gl_frontend::make_current();
            let (w, h) = (128u32, 96u32);
            gl_frontend::request_fbo_size(w, h, false, false);

            let get_proc = |name: &CStr| -> *const c_void {
                gl_frontend::get_proc_address(name.as_ptr()).cast_const()
            };

            let get_err: unsafe extern "system" fn() -> u32 =
                unsafe { load_sym(&get_proc, c"glGetError") }.expect("glGetError");
            while unsafe { get_err() } != 0 {}

            unsafe {
                let clear_color: unsafe extern "system" fn(f32, f32, f32, f32) =
                    load_sym(&get_proc, c"glClearColor").expect("glClearColor");
                let clear: unsafe extern "system" fn(u32) =
                    load_sym(&get_proc, c"glClear").expect("glClear");
                let bind_fbo: unsafe extern "system" fn(u32, u32) =
                    load_sym(&get_proc, c"glBindFramebuffer").expect("glBindFramebuffer");
                let fbo = gl_frontend::current_framebuffer();
                bind_fbo(0x8D40, fbo);
                clear_color(1.0, 0.25, 0.125, 1.0);
                clear(0x0000_4000);
            }
            assert_eq!(unsafe { get_err() }, 0, "before setup (core={core_profile})");

            let mask = GlCornerMask::setup(&get_proc).expect("GlCornerMask::setup should succeed");
            assert_eq!(unsafe { get_err() }, 0, "after setup (core={core_profile}, vao={})", mask.vao);
            let params = compute_corner_mask_params(w, h, 1.0, WINDOW_CORNER_RADIUS_LOGICAL)
                .expect("valid params");
            mask.apply(params);

            assert_eq!(unsafe { get_err() }, 0, "GL error after mask.apply (core={core_profile}, vao={})", mask.vao);
            mask.teardown();

            let pixels = gl_frontend::read_pixels(0, w, h).expect("read_pixels");
            gl_frontend::take_frontend_and_teardown();

            let px = |x: u32, y: u32| -> [u8; 4] {
                let idx = ((y * w + x) * 4) as usize;
                [
                    pixels[idx],
                    pixels[idx + 1],
                    pixels[idx + 2],
                    pixels[idx + 3],
                ]
            };

            // 四角极点被彻底擦除为透明 (0,0,0,0)
            for (cx, cy) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                assert_eq!(
                    px(cx, cy),
                    [0, 0, 0, 0],
                    "corner ({cx}, {cy}) should be transparent (core={core_profile})"
                );
            }

            // 中心及角区边界内侧保持原实色完全不变
            for (ix, iy) in [(w / 2, h / 2), (w / 2, 0), (0, h / 2), (16, 16), (w - 17, h - 17)] {
                assert_eq!(
                    px(ix, iy),
                    [255, 64, 32, 255],
                    "interior ({ix}, {iy}) should stay intact (core={core_profile})"
                );
            }
        }
    }
}
