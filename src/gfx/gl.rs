use super::RenderFrameParams;
use crate::player::BackgroundMode;
use crate::textures::DecodedPage;
use glow::HasContext;
use glutin::config::{ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextAttributesBuilder, NotCurrentGlContext, PossiblyCurrentContext};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use p2l_runtime::ffi;
use p2l_runtime::gpu::{GpuDevice, GpuRenderTarget};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::ffi::CString;
use std::num::NonZeroU32;
use std::ptr;
use std::sync::Arc;
use winit::window::Window;

const BLIT_VS: &str = r#"#version 330 core
out vec2 v_uv;
void main() {
    vec2 p = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? -3.0 : 1.0);
    v_uv = vec2((gl_VertexID == 1) ? 2.0 : 0.0, (gl_VertexID == 2) ? 2.0 : 0.0);
    gl_Position = vec4(p, 0.0, 1.0);
}
"#;

const BLIT_FS: &str = r#"#version 330 core
in vec2 v_uv;
uniform sampler2D u_tex;
out vec4 o_color;
void main() {
    vec4 c = clamp(texture(u_tex, v_uv), 0.0, 1.0);
    c.a = max(c.a, max(c.r, max(c.g, c.b)));
    o_color = c;
}
"#;

const CHECKER_FS: &str = r#"#version 330 core
uniform int u_dark;
out vec4 o_color;
void main() {
    vec2 cell = floor(gl_FragCoord.xy / 16.0);
    float parity = mod(cell.x + cell.y, 2.0);
    vec3 a = (u_dark != 0) ? vec3(0.1882, 0.1961, 0.2118) : vec3(0.8706, 0.8824, 0.9020);
    vec3 b = (u_dark != 0) ? vec3(0.2275, 0.2392, 0.2588) : vec3(0.9255, 0.9333, 0.9451);
    o_color = vec4(mix(a, b, parity), 1.0);
}
"#;

pub struct GlRenderer {
    gl: Arc<glow::Context>,
    context: PossiblyCurrentContext,
    surface: Surface<WindowSurface>,
    egui_painter: egui_glow::Painter,

    vao: glow::VertexArray,
    prog_blit: glow::Program,
    prog_checker: glow::Program,
    rig_tex: glow::Texture,
    rig_tex_size: (u32, u32),
    rig_pixels: Vec<u8>,

    p2l_gpu: *mut GpuDevice,
    p2l_target: *mut GpuRenderTarget,
    p2l_pages: Vec<u32>,

    width: u32,
    height: u32,
    adapter_label: String,
    first_present_done: bool,
}

impl GlRenderer {
    pub fn new(window: &Window, width: u32, height: u32) -> Result<Self, String> {
        let raw_display = window
            .display_handle()
            .map_err(|e| format!("display_handle failed: {e}"))?
            .as_raw();
        let raw_window = window
            .window_handle()
            .map_err(|e| format!("window_handle failed: {e}"))?
            .as_raw();

        let display = unsafe {
            glutin::display::Display::new(raw_display, glutin::display::DisplayApiPreference::EglThenGlx)
                .map_err(|e| format!("glutin Display::new failed: {e}"))?
        };
        let template = ConfigTemplateBuilder::new()
            .with_alpha_size(8)
            .with_transparency(true)
            .build();
        // Prefer the lowest-MSAA transparent config since GlRenderer only composites a fullscreen
        // quad + egui UI (avoiding costly 8x/16x MSAA swapchain creation and resolves).
        let config = unsafe {
            display
                .find_configs(template)
                .map_err(|e| format!("find_configs failed: {e}"))?
                .reduce(|acc, c| if c.num_samples() < acc.num_samples() { c } else { acc })
                .ok_or_else(|| "No transparent OpenGL config found".to_string())?
        };

        let w = width.max(1);
        let h = height.max(1);
        let surf_attrs = SurfaceAttributesBuilder::<WindowSurface>::new().build(
            raw_window,
            NonZeroU32::new(w).unwrap(),
            NonZeroU32::new(h).unwrap(),
        );
        let surface = unsafe {
            display
                .create_window_surface(&config, &surf_attrs)
                .map_err(|e| format!("create_window_surface failed: {e}"))?
        };

        let ctx_attrs = ContextAttributesBuilder::new().build(Some(raw_window));
        let not_current = unsafe {
            display
                .create_context(&config, &ctx_attrs)
                .map_err(|e| format!("create_context failed: {e}"))?
        };
        let context = not_current
            .make_current(&surface)
            .map_err(|e| format!("make_current failed: {e}"))?;
        // Present the first frame immediately without VSync stall; switch to VSync after frame 1.
        let _ = surface.set_swap_interval(&context, SwapInterval::DontWait);

        let gl = Arc::new(unsafe {
            glow::Context::from_loader_function(|sym| {
                let c = CString::new(sym).unwrap();
                display.get_proc_address(&c)
            })
        });

        let egui_painter = egui_glow::Painter::new(gl.clone(), "", None, false)
            .map_err(|e| format!("egui_glow::Painter::new failed: {e}"))?;

        let (vao, prog_blit, prog_checker, rig_tex) = unsafe {
            let vao = gl.create_vertex_array().map_err(|e| e.to_string())?;
            let prog_blit = compile_program(&gl, BLIT_VS, BLIT_FS)?;
            let prog_checker = compile_program(&gl, BLIT_VS, CHECKER_FS)?;
            let rig_tex = gl.create_texture().map_err(|e| e.to_string())?;
            gl.bind_texture(glow::TEXTURE_2D, Some(rig_tex));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            (vao, prog_blit, prog_checker, rig_tex)
        };

        let p2l_gpu = unsafe { ffi::p2l_gpu_create_software() };
        let p2l_target = unsafe { ffi::p2l_gpu_target_create(p2l_gpu) };
        let renderer_str = unsafe { gl.get_parameter_string(glow::RENDERER) };

        Ok(Self {
            gl,
            context,
            surface,
            egui_painter,
            vao,
            prog_blit,
            prog_checker,
            rig_tex,
            rig_tex_size: (0, 0),
            rig_pixels: Vec::new(),
            p2l_gpu,
            p2l_target,
            p2l_pages: Vec::new(),
            width: w,
            height: h,
            adapter_label: format!("OpenGL · {renderer_str}"),
            first_present_done: false,
        })
    }

    pub fn backend_name(&self) -> String {
        self.adapter_label.clone()
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
        self.surface.resize(
            &self.context,
            NonZeroU32::new(self.width).unwrap(),
            NonZeroU32::new(self.height).unwrap(),
        );
    }

    pub fn clear_rig_pages(&mut self) {
        for tid in self.p2l_pages.drain(..) {
            if tid != 0 {
                unsafe { ffi::p2l_gpu_free_texture(self.p2l_gpu, tid) };
            }
        }
    }

    pub fn upload_rig_pages(&mut self, pages: &[Option<DecodedPage>]) {
        self.clear_rig_pages();
        for page in pages {
            let tid = match page {
                Some(p) if p.width > 0 && p.height > 0 => unsafe {
                    ffi::p2l_gpu_upload_texture(
                        self.p2l_gpu,
                        p.bgra_premul.as_ptr(),
                        p.width,
                        p.height,
                        p2l_runtime::gpu::PIXEL_BGRA8_PREMUL,
                        false,
                        p2l_runtime::gpu::FILTER_BILINEAR,
                    )
                },
                _ => 0,
            };
            self.p2l_pages.push(tid);
        }
    }

    pub fn render(&mut self, params: RenderFrameParams<'_>) -> Result<(), String> {
        let w = params.width.max(1);
        let h = params.height.max(1);
        if w != self.width || h != self.height {
            self.resize(w, h);
        }

        unsafe {
            self.gl.viewport(0, 0, self.width as i32, self.height as i32);
            self.gl.disable(glow::SCISSOR_TEST);
            let pal = crate::ui::theme::palette(params.dark_theme);
            let clear = match params.background {
                BackgroundMode::Transparent => [0.0f32, 0.0, 0.0, 0.0],
                BackgroundMode::Dark => crate::ui::theme::DARK_PALETTE.clear_window,
                BackgroundMode::Light => crate::ui::theme::LIGHT_PALETTE.clear_window,
                BackgroundMode::Checker => [pal.checker_dark[0], pal.checker_dark[1], pal.checker_dark[2], 1.0],
            };
            self.gl.clear_color(clear[0], clear[1], clear[2], clear[3]);
            self.gl.clear(glow::COLOR_BUFFER_BIT);

            if params.background == BackgroundMode::Checker {
                self.gl.disable(glow::BLEND);
                self.gl.use_program(Some(self.prog_checker));
                if let Some(loc) = self.gl.get_uniform_location(self.prog_checker, "u_dark") {
                    self.gl.uniform_1_i32(Some(&loc), if params.dark_theme { 1 } else { 0 });
                }
                self.gl.bind_vertex_array(Some(self.vao));
                self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }

            if let Some(rig) = params.rig {
                let mut native_tex = 0u64;
                let mut cap_w = 0u32;
                let mut cap_h = 0u32;
                let mut fmt = 0i32;
                if ffi::p2l_gpu_target_ensure(
                    self.p2l_gpu,
                    self.p2l_target,
                    self.width,
                    self.height,
                    1,
                    1,
                    &mut native_tex,
                    &mut cap_w,
                    &mut cap_h,
                    &mut fmt,
                ) && ffi::p2l_gpu_draw_rig(
                    self.p2l_gpu,
                    self.p2l_target,
                    rig.raw(),
                    self.p2l_pages.as_ptr(),
                    self.p2l_pages.len() as u32,
                    self.width,
                    self.height,
                    params.draw_scale,
                    params.draw_offset_x,
                    params.draw_offset_y,
                ) {
                    let byte_len = (self.width as usize) * (self.height as usize) * 4;
                    self.rig_pixels.resize(byte_len, 0);
                    if ffi::p2l_gpu_target_read_pixels(
                        self.p2l_gpu,
                        self.p2l_target,
                        self.width,
                        self.height,
                        self.rig_pixels.as_mut_ptr(),
                    ) {
                        self.gl.active_texture(glow::TEXTURE0);
                        self.gl.bind_texture(glow::TEXTURE_2D, Some(self.rig_tex));
                        if self.rig_tex_size != (self.width, self.height) {
                            self.gl.tex_image_2d(
                                glow::TEXTURE_2D,
                                0,
                                glow::RGBA8 as i32,
                                self.width as i32,
                                self.height as i32,
                                0,
                                glow::RGBA,
                                glow::UNSIGNED_BYTE,
                                glow::PixelUnpackData::Slice(Some(&self.rig_pixels)),
                            );
                            self.rig_tex_size = (self.width, self.height);
                        } else {
                            self.gl.tex_sub_image_2d(
                                glow::TEXTURE_2D,
                                0,
                                0,
                                0,
                                self.width as i32,
                                self.height as i32,
                                glow::RGBA,
                                glow::UNSIGNED_BYTE,
                                glow::PixelUnpackData::Slice(Some(&self.rig_pixels)),
                            );
                        }
                        self.gl.enable(glow::BLEND);
                        self.gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                        self.gl.use_program(Some(self.prog_blit));
                        self.gl.bind_vertex_array(Some(self.vao));
                        self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
                    }
                }
            }
        }

        self.egui_painter.paint_and_update_textures(
            [self.width, self.height],
            params.pixels_per_point,
            params.egui_primitives,
            params.egui_textures_delta,
        );
        self.surface
            .swap_buffers(&self.context)
            .map_err(|e| format!("swap_buffers failed: {e}"))?;
        if !self.first_present_done {
            self.first_present_done = true;
            let _ = self
                .surface
                .set_swap_interval(&self.context, SwapInterval::Wait(NonZeroU32::new(1).unwrap()));
        }
        Ok(())
    }
}

impl Drop for GlRenderer {
    fn drop(&mut self) {
        self.egui_painter.destroy();
        self.clear_rig_pages();
        if !self.p2l_target.is_null() {
            unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, self.p2l_target) };
            self.p2l_target = ptr::null_mut();
        }
        if !self.p2l_gpu.is_null() {
            unsafe { ffi::p2l_gpu_destroy(self.p2l_gpu) };
            self.p2l_gpu = ptr::null_mut();
        }
        unsafe {
            self.gl.delete_texture(self.rig_tex);
            self.gl.delete_program(self.prog_blit);
            self.gl.delete_program(self.prog_checker);
            self.gl.delete_vertex_array(self.vao);
        }
    }
}

unsafe fn compile_program(gl: &glow::Context, vs_src: &str, fs_src: &str) -> Result<glow::Program, String> {
    let vs = gl.create_shader(glow::VERTEX_SHADER).map_err(|e| e.to_string())?;
    gl.shader_source(vs, vs_src);
    gl.compile_shader(vs);
    if !gl.get_shader_compile_status(vs) {
        return Err(gl.get_shader_info_log(vs));
    }
    let fs = gl.create_shader(glow::FRAGMENT_SHADER).map_err(|e| e.to_string())?;
    gl.shader_source(fs, fs_src);
    gl.compile_shader(fs);
    if !gl.get_shader_compile_status(fs) {
        return Err(gl.get_shader_info_log(fs));
    }
    let prog = gl.create_program().map_err(|e| e.to_string())?;
    gl.attach_shader(prog, vs);
    gl.attach_shader(prog, fs);
    gl.link_program(prog);
    gl.delete_shader(vs);
    gl.delete_shader(fs);
    if !gl.get_program_link_status(prog) {
        return Err(gl.get_program_info_log(prog));
    }
    Ok(prog)
}
