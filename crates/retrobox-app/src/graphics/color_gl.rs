//! Final presentation pass shared by uploaded RGBA and the IOSurface bridge.
//! GL objects live only between RenderingSetup and RenderingTeardown.
use super::display_color::{Cube, EDGE};
use glow::{self as gl, HasContext};
use retrobox_video::graphics::color::Color;
use std::{
    cell::RefCell,
    ffi::{c_void, CStr},
    num::NonZeroU32,
    sync::Arc,
};

const VERT: &str = r#"#version 150
void main(){
    vec2 pos=vec2((gl_VertexID<<1)&2,gl_VertexID&2);
    gl_Position=vec4(pos*2.-1.,0.,1.);
}"#;
const FRAG: &str = r#"#version 150
uniform sampler2D source;
uniform sampler3D profile;
uniform vec3 controls;
uniform float edge;
out vec4 result;
void main(){
    vec4 p=texelFetch(source,ivec2(gl_FragCoord.xy),0);
    float y=dot(p.rgb,vec3(0.2126,0.7152,0.0722));
    vec3 c=mix(vec3(y),p.rgb,controls.x);
    c=pow(clamp((c-0.5)*controls.y+0.5,0.,1.),vec3(controls.z));
    if(edge>0.) c=texture(profile,(c*(edge-1.)+0.5)/edge).rgb;
    result=vec4(c,p.a);
}"#;

enum Source {
    Upload(Arc<Vec<u8>>),
    Native(gl::NativeTexture),
}
struct DirectJob {
    src: Arc<Vec<u8>>,
    dims: [i32; 2],
    linear: bool,
}
struct Job {
    src: Source,
    dims: [i32; 2],
    controls: Color,
    cube: Option<Cube>,
}
struct Pass {
    g: gl::Context,
    program: gl::NativeProgram,
    vao: gl::NativeVertexArray,
    fbo: gl::NativeFramebuffer,
    upload: gl::NativeTexture,
    upload_dims: [i32; 2],
    controls: Option<gl::NativeUniformLocation>,
    edge: Option<gl::NativeUniformLocation>,
    lut: gl::NativeTexture,
    output: [gl::NativeTexture; 2],
    dims: [[i32; 2]; 2],
    current: usize,
    cached: Option<Cube>,
    pending: Option<Job>,
    direct: [gl::NativeTexture; 2],
    direct_dims: [[i32; 2]; 2],
    direct_linear: [bool; 2],
    direct_idx: usize,
    pending_direct: Option<DirectJob>,
}
thread_local! { static PASS:RefCell<Option<Pass>>=const{RefCell::new(None)}; }

pub(crate) fn setup(load: &dyn Fn(&CStr) -> *const c_void) {
    PASS.with(|p| {
        let pass = unsafe { Pass::new(gl::Context::from_loader_function_cstr(load)) };
        match pass {
            Ok(pass) => *p.borrow_mut() = Some(pass),
            Err(err) => eprintln!("Display color shader unavailable: {err}"),
        }
    });
}
pub(crate) fn teardown() {
    PASS.with(|p| {
        p.borrow_mut().take();
    });
}
pub(super) fn available() -> bool {
    PASS.with(|p| p.borrow().is_some())
}

pub(crate) fn flush() {
    PASS.with(|p| {
        if let Some(pass) = p.borrow_mut().as_mut() {
            if let Some(djob) = pass.pending_direct.take() {
                unsafe { pass.draw_direct(djob) }
            }
            if let Some(job) = pass.pending.take() {
                unsafe { pass.draw(job) }
            }
        }
    });
}

/// 桌面 Windows / Linux / 软解路径共用的持久化双纹理 GL 直呈，消除逐帧 `SharedPixelBuffer` 拷贝与纹理重建。
pub(super) fn present_rgba(
    data: &Arc<Vec<u8>>,
    dims: [u32; 2],
    linear: bool,
) -> Option<slint::Image> {
    let [w, h] = dims;
    if w == 0 || h == 0 || w > i32::MAX as u32 || h > i32::MAX as u32 {
        return None;
    }
    if data.len() < (w as usize).checked_mul(h as usize)?.checked_mul(4)? {
        return None;
    }
    PASS.with(|p| {
        let mut state = p.borrow_mut();
        let pass = state.as_mut()?;
        pass.pending = None;
        pass.pending_direct = Some(DirectJob {
            src: Arc::clone(data),
            dims: [w as i32, h as i32],
            linear,
        });
        let tex = pass.direct[1 - pass.direct_idx];
        Some(
            unsafe {
                slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(tex.0, dims.into())
            }
            .origin(slint::BorrowedOpenGLTextureOrigin::TopLeft)
            .build(),
        )
    })
}

pub(super) fn image(
    data: &Arc<Vec<u8>>,
    native: Option<NonZeroU32>,
    dims: [u32; 2],
    controls: Color,
    cube: Option<Cube>,
) -> Option<slint::Image> {
    if cube.is_none() && controls == Color::default() {
        return None;
    }
    let [w, h] = dims;
    if w == 0 || h == 0 || w > i32::MAX as u32 || h > i32::MAX as u32 {
        return None;
    }
    let src = if let Some(tex) = native {
        Source::Native(gl::NativeTexture(tex))
    } else {
        if data.len() < (w as usize).checked_mul(h as usize)?.checked_mul(4)? {
            return None;
        }
        Source::Upload(data.clone())
    };
    PASS.with(|p| {
        let mut state = p.borrow_mut();
        let pass = state.as_mut()?;
        pass.pending_direct = None;
        pass.pending = Some(Job {
            src,
            dims: [w as i32, h as i32],
            controls,
            cube,
        });
        let tex = pass.output[1 - pass.current];
        Some(
            unsafe {
                slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(tex.0, dims.into())
            }
            .origin(slint::BorrowedOpenGLTextureOrigin::TopLeft)
            .build(),
        )
    })
}

impl Pass {
    unsafe fn new(g: gl::Context) -> Result<Self, String> {
        let program = g.create_program()?;
        for (kind, source) in [(gl::VERTEX_SHADER, VERT), (gl::FRAGMENT_SHADER, FRAG)] {
            let s = g.create_shader(kind)?;
            g.shader_source(s, source);
            g.compile_shader(s);
            if !g.get_shader_compile_status(s) {
                let msg = g.get_shader_info_log(s);
                g.delete_shader(s);
                g.delete_program(program);
                return Err(msg);
            }
            g.attach_shader(program, s);
            g.delete_shader(s);
        }
        g.link_program(program);
        if !g.get_program_link_status(program) {
            let msg = g.get_program_info_log(program);
            g.delete_program(program);
            return Err(msg);
        }
        let prev =
            NonZeroU32::new(g.get_parameter_i32(gl::CURRENT_PROGRAM) as u32).map(gl::NativeProgram);
        g.use_program(Some(program));
        for (name, unit) in [("source", 0), ("profile", 1)] {
            g.uniform_1_i32(g.get_uniform_location(program, name).as_ref(), unit);
        }
        g.use_program(prev);
        Ok(Self {
            controls: g.get_uniform_location(program, "controls"),
            edge: g.get_uniform_location(program, "edge"),
            upload_dims: [0; 2],
            program,
            vao: g.create_vertex_array()?,
            fbo: g.create_framebuffer()?,
            upload: g.create_texture()?,
            lut: g.create_texture()?,
            output: [g.create_texture()?, g.create_texture()?],
            direct: [g.create_texture()?, g.create_texture()?],
            direct_dims: [[0; 2]; 2],
            direct_linear: [false, false],
            direct_idx: 0,
            pending_direct: None,
            g,
            dims: [[0; 2]; 2],
            current: 0,
            cached: None,
            pending: None,
        })
    }

    unsafe fn draw_direct(&mut self, job: DirectJob) {
        let g = &self.g;
        let get = |key| NonZeroU32::new(g.get_parameter_i32(key) as u32);
        let active = g.get_parameter_i32(gl::ACTIVE_TEXTURE) as u32;
        g.active_texture(gl::TEXTURE0);
        let old2 = get(gl::TEXTURE_BINDING_2D).map(gl::NativeTexture);
        let pbo = get(gl::PIXEL_UNPACK_BUFFER_BINDING).map(gl::NativeBuffer);
        g.bind_buffer(gl::PIXEL_UNPACK_BUFFER, None);
        let unpack = [
            gl::UNPACK_ALIGNMENT,
            gl::UNPACK_ROW_LENGTH,
            gl::UNPACK_SKIP_PIXELS,
            gl::UNPACK_SKIP_ROWS,
            gl::UNPACK_IMAGE_HEIGHT,
            gl::UNPACK_SKIP_IMAGES,
        ];
        let previous = unpack.map(|param| g.get_parameter_i32(param));
        for key in unpack {
            g.pixel_store_i32(key, if key == gl::UNPACK_ALIGNMENT { 1 } else { 0 })
        }

        self.direct_idx = 1 - self.direct_idx;
        let slot = self.direct_idx;
        let dst = self.direct[slot];
        let [w, h] = job.dims;
        g.bind_texture(gl::TEXTURE_2D, Some(dst));
        if self.direct_dims[slot] != job.dims || self.direct_linear[slot] != job.linear {
            let filter = if job.linear { gl::LINEAR } else { gl::NEAREST } as i32;
            g.tex_parameter_i32(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, filter);
            g.tex_parameter_i32(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, filter);
            g.tex_parameter_i32(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            g.tex_parameter_i32(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
            self.direct_linear[slot] = job.linear;
        }
        if self.direct_dims[slot] == job.dims {
            g.tex_sub_image_2d(
                gl::TEXTURE_2D,
                0,
                0,
                0,
                w,
                h,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                gl::PixelUnpackData::Slice(&job.src),
            );
        } else {
            g.tex_image_2d(
                gl::TEXTURE_2D,
                0,
                gl::RGBA8 as i32,
                w,
                h,
                0,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                Some(&job.src),
            );
            self.direct_dims[slot] = job.dims;
        }
        g.bind_texture(gl::TEXTURE_2D, old2);
        g.active_texture(active);
        g.bind_buffer(gl::PIXEL_UNPACK_BUFFER, pbo);
        for (key, v) in unpack.into_iter().zip(previous) {
            g.pixel_store_i32(key, v);
        }
    }

    unsafe fn draw(&mut self, job: Job) {
        let g = &self.g;
        let get = |key| NonZeroU32::new(g.get_parameter_i32(key) as u32);
        let fb = get(gl::DRAW_FRAMEBUFFER_BINDING).map(gl::NativeFramebuffer);
        let program = get(gl::CURRENT_PROGRAM).map(gl::NativeProgram);
        let vao = get(gl::VERTEX_ARRAY_BINDING).map(gl::NativeVertexArray);
        let active = g.get_parameter_i32(gl::ACTIVE_TEXTURE) as u32;
        let mut viewport = [0; 4];
        g.get_parameter_i32_slice(gl::VIEWPORT, &mut viewport);
        let mut mask = [0; 4];
        g.get_parameter_i32_slice(gl::COLOR_WRITEMASK, &mut mask);
        g.color_mask(true, true, true, true);
        let caps = [
            gl::BLEND,
            gl::SCISSOR_TEST,
            gl::CULL_FACE,
            gl::DEPTH_TEST,
            gl::STENCIL_TEST,
            gl::DITHER,
        ];
        let enabled = caps.map(|cap| g.is_enabled(cap));
        for cap in caps {
            g.disable(cap)
        }
        let unpack = [
            gl::UNPACK_ALIGNMENT,
            gl::UNPACK_ROW_LENGTH,
            gl::UNPACK_SKIP_PIXELS,
            gl::UNPACK_SKIP_ROWS,
            gl::UNPACK_IMAGE_HEIGHT,
            gl::UNPACK_SKIP_IMAGES,
        ];
        let previous = unpack.map(|param| g.get_parameter_i32(param));
        for key in unpack {
            g.pixel_store_i32(key, if key == gl::UNPACK_ALIGNMENT { 1 } else { 0 })
        }
        let pbo = get(gl::PIXEL_UNPACK_BUFFER_BINDING).map(gl::NativeBuffer);
        g.bind_buffer(gl::PIXEL_UNPACK_BUFFER, None);
        let params = |target| {
            for key in [gl::TEXTURE_MIN_FILTER, gl::TEXTURE_MAG_FILTER] {
                g.tex_parameter_i32(target, key, gl::LINEAR as i32)
            }
            for key in [gl::TEXTURE_WRAP_S, gl::TEXTURE_WRAP_T, gl::TEXTURE_WRAP_R] {
                g.tex_parameter_i32(target, key, gl::CLAMP_TO_EDGE as i32)
            }
        };
        g.active_texture(gl::TEXTURE1);
        let old3 = get(gl::TEXTURE_BINDING_3D).map(gl::NativeTexture);
        g.bind_texture(gl::TEXTURE_3D, Some(self.lut));
        if let Some(cube) = &job.cube {
            if !self.cached.as_ref().is_some_and(|v| Arc::ptr_eq(v, cube)) {
                params(gl::TEXTURE_3D);
                let n = EDGE as i32;
                g.tex_image_3d(
                    gl::TEXTURE_3D,
                    0,
                    gl::RGBA8 as i32,
                    n,
                    n,
                    n,
                    0,
                    gl::RGBA,
                    gl::UNSIGNED_BYTE,
                    Some(cube),
                );
                self.cached = Some(cube.clone());
            }
        }
        g.active_texture(gl::TEXTURE0);
        let old2 = get(gl::TEXTURE_BINDING_2D).map(gl::NativeTexture);
        self.current = 1 - self.current;
        let dst = self.output[self.current];
        let [w, h] = job.dims;
        g.bind_texture(gl::TEXTURE_2D, Some(dst));
        if self.dims[self.current] != job.dims {
            params(gl::TEXTURE_2D);
            g.tex_image_2d(
                gl::TEXTURE_2D,
                0,
                gl::RGBA8 as i32,
                w,
                h,
                0,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                None,
            );
            self.dims[self.current] = job.dims;
        }
        g.bind_framebuffer(gl::DRAW_FRAMEBUFFER, Some(self.fbo));
        g.framebuffer_texture_2d(
            gl::DRAW_FRAMEBUFFER,
            gl::COLOR_ATTACHMENT0,
            gl::TEXTURE_2D,
            Some(dst),
            0,
        );
        match job.src {
            Source::Native(t) => g.bind_texture(gl::TEXTURE_2D, Some(t)),
            Source::Upload(bytes) => {
                g.bind_texture(gl::TEXTURE_2D, Some(self.upload));
                if self.upload_dims == job.dims {
                    g.tex_sub_image_2d(
                        gl::TEXTURE_2D,
                        0,
                        0,
                        0,
                        w,
                        h,
                        gl::RGBA,
                        gl::UNSIGNED_BYTE,
                        gl::PixelUnpackData::Slice(&bytes),
                    );
                } else {
                    params(gl::TEXTURE_2D);
                    g.tex_image_2d(
                        gl::TEXTURE_2D,
                        0,
                        gl::RGBA8 as i32,
                        w,
                        h,
                        0,
                        gl::RGBA,
                        gl::UNSIGNED_BYTE,
                        Some(&bytes),
                    );
                    self.upload_dims = job.dims;
                }
            }
        }
        g.use_program(Some(self.program));
        g.bind_vertex_array(Some(self.vao));
        g.viewport(0, 0, w, h);
        g.uniform_1_f32(
            self.edge.as_ref(),
            if job.cube.is_some() { EDGE as f32 } else { 0. },
        );
        let c = job.controls.normalized();
        g.uniform_3_f32(
            self.controls.as_ref(),
            c.saturation as f32 / 100.,
            c.contrast as f32 / 100.,
            100. / c.gamma as f32,
        );
        g.draw_arrays(gl::TRIANGLES, 0, 3);
        g.bind_framebuffer(gl::DRAW_FRAMEBUFFER, fb);
        g.bind_vertex_array(vao);
        g.use_program(program);
        g.bind_texture(gl::TEXTURE_2D, old2);
        g.active_texture(gl::TEXTURE1);
        g.bind_texture(gl::TEXTURE_3D, old3);
        g.active_texture(active);
        g.bind_buffer(gl::PIXEL_UNPACK_BUFFER, pbo);
        for (key, v) in unpack.into_iter().zip(previous) {
            g.pixel_store_i32(key, v)
        }
        g.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
        g.color_mask(mask[0] != 0, mask[1] != 0, mask[2] != 0, mask[3] != 0);
        for (cap, on) in caps.into_iter().zip(enabled) {
            if on {
                g.enable(cap)
            }
        }
    }
}
impl Drop for Pass {
    fn drop(&mut self) {
        unsafe {
            for t in [
                self.lut,
                self.upload,
                self.output[0],
                self.output[1],
                self.direct[0],
                self.direct[1],
            ] {
                self.g.delete_texture(t)
            }
            self.g.delete_framebuffer(self.fbo);
            self.g.delete_vertex_array(self.vao);
            self.g.delete_program(self.program);
        }
    }
}

#[cfg(test)]
#[test]
fn gl_color_upload_and_native_texture_match() {
    use retrobox_video::gl_frontend;
    let _guard = crate::gl_corner_mask::GL_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Ok(context) = gl_frontend::create(true, false, false, 3, 2) else {
        return;
    };
    gl_frontend::install(context);
    gl_frontend::make_current();
    let load = |name: &CStr| gl_frontend::get_proc_address(name.as_ptr()).cast_const();
    unsafe {
        let mut pass = Pass::new(gl::Context::from_loader_function_cstr(load)).unwrap();
        let data = Arc::new([200u8, 80, 60, 255].repeat(4));
        let mut cube = Vec::new();
        for i in 0..EDGE.pow(3) {
            let channel = |j: usize| ((j % EDGE * 255 + 16) / (EDGE - 1)) as u8;
            cube.extend([channel(i / EDGE / EDGE), channel(i / EDGE), channel(i), 255]);
        }
        let cube = Arc::new(cube);
        let read = |pass: &Pass| {
            let g = &pass.g;
            g.bind_framebuffer(gl::READ_FRAMEBUFFER, Some(pass.fbo));
            let mut px = [0u8; 4];
            g.read_pixels(
                0,
                0,
                1,
                1,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                gl::PixelPackData::Slice(&mut px),
            );
            g.bind_framebuffer(gl::READ_FRAMEBUFFER, None);
            assert_eq!(g.get_error(), gl::NO_ERROR);
            px
        };
        for native in [false, true, false] {
            let src = if native {
                Source::Native(pass.upload)
            } else {
                Source::Upload(data.clone())
            };
            pass.draw(Job {
                src,
                dims: [2, 2],
                cube: Some(cube.clone()),
                controls: Color::default(),
            });
            let actual = read(&pass);
            for (a, b) in actual.into_iter().zip([60, 80, 200, 255]) {
                assert!(a.abs_diff(b) <= 1, "{actual:?}");
            }
        }
        pass.draw(Job {
            src: Source::Upload(data),
            dims: [2, 2],
            cube: None,
            controls: Color {
                saturation: 0,
                ..Default::default()
            },
        });
        let gray = read(&pass);
        assert_eq!(gray[0], gray[1]);
        assert_eq!(gray[1], gray[2]);
        assert_eq!(gray[3], 255);

        let raw = Arc::new(vec![11u8, 22, 33, 255, 44, 55, 66, 255, 77, 88, 99, 255, 110, 120, 130, 255]);
        pass.draw_direct(DirectJob {
            src: raw.clone(),
            dims: [2, 2],
            linear: false,
        });
        pass.draw_direct(DirectJob {
            src: raw,
            dims: [2, 2],
            linear: true,
        });
        assert_eq!(pass.g.get_error(), gl::NO_ERROR);
    }
    gl_frontend::take_frontend_and_teardown();
}
