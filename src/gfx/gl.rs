use super::{RenderFrameParams, RequestedBackend};
use crate::player::BackgroundMode;
use crate::textures::DecodedPage;
use glow::HasContext;
use glutin::config::{ConfigTemplateBuilder, GlConfig};
use glutin::context::{
    ContextApi, ContextAttributesBuilder, NotCurrentGlContext, PossiblyCurrentContext, Version,
};
use glutin::display::GlDisplay;
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use p2l_runtime::ffi;
use p2l_runtime::gpu::{GpuDevice, GpuRenderTarget};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::ffi::{c_char, c_void, CStr, CString};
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
uniform vec2 u_uv_scale;
out vec4 o_color;
void main() {
    vec4 c = clamp(texture(u_tex, v_uv * u_uv_scale), 0.0, 1.0);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GlRigMode {
    /// Zero-copy same-context `p2l_gpu_create_opengl` FBO texture compositing (4x MSAA).
    OpenGlZeroCopy,
    /// Standalone Vulkan rig rendering via `p2l_gpu_create_vulkan` + GL texture blit.
    VulkanReadback,
    /// CPU reference fallback via `p2l_gpu_create_software` + GL texture blit.
    SoftwareReadback,
}

unsafe extern "C" fn glutin_get_proc_address(
    symbol: *const c_char,
    user: *mut c_void,
) -> *const c_void {
    if symbol.is_null() || user.is_null() {
        return ptr::null();
    }
    let display = &*(user as *const glutin::display::Display);
    let cstr = CStr::from_ptr(symbol);
    display.get_proc_address(cstr)
}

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

    rig_mode: GlRigMode,
    p2l_gpu: *mut GpuDevice,
    p2l_target: *mut GpuRenderTarget,
    p2l_pages: Vec<u32>,

    width: u32,
    height: u32,
    adapter_label: String,
    first_present_done: bool,
}

impl GlRenderer {
    pub fn new(
        window: &Window,
        width: u32,
        height: u32,
        requested: RequestedBackend,
    ) -> Result<Self, String> {
        match requested {
            RequestedBackend::Auto
            | RequestedBackend::OpenGl
            | RequestedBackend::Vulkan
            | RequestedBackend::Software => {}
            RequestedBackend::D3d12 | RequestedBackend::D3d11 => {
                return Err(format!(
                    "Backend '{}' is only available on Windows",
                    requested.as_str()
                ));
            }
            RequestedBackend::Metal => {
                return Err("Backend 'metal' is only available on macOS/iOS".to_string());
            }
        }

        let raw_display = window
            .display_handle()
            .map_err(|e| format!("display_handle failed: {e}"))?
            .as_raw();
        let raw_window = window
            .window_handle()
            .map_err(|e| format!("window_handle failed: {e}"))?
            .as_raw();

        let display = unsafe {
            glutin::display::Display::new(
                raw_display,
                glutin::display::DisplayApiPreference::EglThenGlx(Box::new(
                    winit::platform::x11::register_xlib_error_hook,
                )),
            )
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

        // Request an OpenGL 3.3 Core context first for `p2l_gpu_create_opengl`, falling back to
        // default attributes if the platform driver prefers another profile.
        let core_attrs = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
            .build(Some(raw_window));
        let not_current = unsafe {
            display.create_context(&config, &core_attrs).or_else(|_| {
                let fallback_attrs = ContextAttributesBuilder::new().build(Some(raw_window));
                display.create_context(&config, &fallback_attrs)
            })
        }
        .map_err(|e| format!("create_context failed: {e}"))?;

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
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            (vao, prog_blit, prog_checker, rig_tex)
        };

        let renderer_str = unsafe { gl.get_parameter_string(glow::RENDERER) };
        let mut err_buf = vec![0u8; 256];

        let (p2l_gpu, rig_mode, prefix) = match requested {
            RequestedBackend::Auto => {
                let gl_gpu = unsafe {
                    ffi::p2l_gpu_create_opengl(
                        Some(glutin_get_proc_address),
                        &display as *const _ as *mut c_void,
                        false,
                        err_buf.as_mut_ptr() as *mut c_char,
                        err_buf.len(),
                    )
                };
                if !gl_gpu.is_null() {
                    (gl_gpu, GlRigMode::OpenGlZeroCopy, "OpenGL")
                } else {
                    let sw = unsafe { ffi::p2l_gpu_create_software() };
                    if sw.is_null() {
                        return Err("Both OpenGL and Software p2l_gpu initialization failed".into());
                    }
                    (sw, GlRigMode::SoftwareReadback, "Software")
                }
            }
            RequestedBackend::OpenGl => {
                let gl_gpu = unsafe {
                    ffi::p2l_gpu_create_opengl(
                        Some(glutin_get_proc_address),
                        &display as *const _ as *mut c_void,
                        false,
                        err_buf.as_mut_ptr() as *mut c_char,
                        err_buf.len(),
                    )
                };
                if gl_gpu.is_null() {
                    let msg = c_buf_to_string(&err_buf);
                    return Err(format!("p2l_gpu_create_opengl failed: {msg}"));
                }
                (gl_gpu, GlRigMode::OpenGlZeroCopy, "OpenGL")
            }
            RequestedBackend::Vulkan => {
                let vk_gpu = unsafe {
                    ffi::p2l_gpu_create_vulkan(
                        ptr::null(),
                        err_buf.as_mut_ptr() as *mut c_char,
                        err_buf.len(),
                    )
                };
                if vk_gpu.is_null() {
                    let msg = c_buf_to_string(&err_buf);
                    return Err(format!("p2l_gpu_create_vulkan failed: {msg}"));
                }
                (vk_gpu, GlRigMode::VulkanReadback, "Vulkan")
            }
            RequestedBackend::Software => {
                let sw = unsafe { ffi::p2l_gpu_create_software() };
                if sw.is_null() {
                    return Err("p2l_gpu_create_software failed".into());
                }
                (sw, GlRigMode::SoftwareReadback, "Software")
            }
            _ => unreachable!(),
        };

        let p2l_target = unsafe { ffi::p2l_gpu_target_create(p2l_gpu) };
        if p2l_target.is_null() {
            unsafe { ffi::p2l_gpu_destroy(p2l_gpu) };
            return Err("p2l_gpu_target_create failed".to_string());
        }

        let gpu_label = unsafe {
            let p = ffi::p2l_gpu_adapter_name(p2l_gpu);
            if p.is_null() {
                renderer_str
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        };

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
            rig_mode,
            p2l_gpu,
            p2l_target,
            p2l_pages: Vec::new(),
            width: w,
            height: h,
            adapter_label: format!("{prefix} · {gpu_label}"),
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
        let (mipmaps, filtering) = match self.rig_mode {
            GlRigMode::OpenGlZeroCopy | GlRigMode::VulkanReadback => {
                (true, p2l_runtime::gpu::FILTER_TRILINEAR)
            }
            GlRigMode::SoftwareReadback => (false, p2l_runtime::gpu::FILTER_BILINEAR),
        };
        for page in pages {
            let tid = match page {
                Some(p) if p.width > 0 && p.height > 0 => unsafe {
                    ffi::p2l_gpu_upload_texture(
                        self.p2l_gpu,
                        p.bgra_premul.as_ptr(),
                        p.width,
                        p.height,
                        p2l_runtime::gpu::PIXEL_BGRA8_PREMUL,
                        mipmaps,
                        filtering,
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

        // 1. Render rig first so any offscreen OpenGL FBO rendering completes before we draw to
        //    the default window framebuffer.
        let mut blit_target: Option<(glow::Texture, f32, f32)> = None;
        if let Some(rig) = params.rig {
            let samples = match self.rig_mode {
                GlRigMode::OpenGlZeroCopy | GlRigMode::VulkanReadback => 4,
                GlRigMode::SoftwareReadback => 1,
            };
            let mut native_tex = 0u64;
            let mut cap_w = 0u32;
            let mut cap_h = 0u32;
            let mut fmt = 0i32;
            let ensured = unsafe {
                ffi::p2l_gpu_target_ensure(
                    self.p2l_gpu,
                    self.p2l_target,
                    self.width,
                    self.height,
                    samples,
                    1,
                    &mut native_tex,
                    &mut cap_w,
                    &mut cap_h,
                    &mut fmt,
                )
            };
            if ensured {
                let drawn = unsafe {
                    ffi::p2l_gpu_draw_rig(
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
                    )
                };
                if drawn {
                    match self.rig_mode {
                        GlRigMode::OpenGlZeroCopy => {
                            if let Some(nz) = NonZeroU32::new(native_tex as u32) {
                                if cap_w > 0 && cap_h > 0 {
                                    let tex = glow::NativeTexture(nz);
                                    blit_target = Some((
                                        tex,
                                        self.width as f32 / cap_w as f32,
                                        self.height as f32 / cap_h as f32,
                                    ));
                                }
                            }
                        }
                        GlRigMode::VulkanReadback | GlRigMode::SoftwareReadback => {
                            let byte_len = (self.width as usize) * (self.height as usize) * 4;
                            self.rig_pixels.resize(byte_len, 0);
                            let read_ok = unsafe {
                                ffi::p2l_gpu_target_read_pixels(
                                    self.p2l_gpu,
                                    self.p2l_target,
                                    self.width,
                                    self.height,
                                    self.rig_pixels.as_mut_ptr(),
                                )
                            };
                            if read_ok {
                                unsafe {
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
                                }
                                blit_target = Some((self.rig_tex, 1.0, 1.0));
                            }
                        }
                    }
                }
            }
        }

        // 2. Composite background & rig onto default window framebuffer.
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.gl.viewport(0, 0, self.width as i32, self.height as i32);
            self.gl.disable(glow::SCISSOR_TEST);
            let pal = crate::ui::theme::palette(params.dark_theme);
            let clear = match params.background {
                BackgroundMode::Transparent => [0.0f32, 0.0, 0.0, 0.0],
                BackgroundMode::Dark => crate::ui::theme::DARK_PALETTE.clear_window,
                BackgroundMode::Light => crate::ui::theme::LIGHT_PALETTE.clear_window,
                BackgroundMode::Checker => {
                    [pal.checker_dark[0], pal.checker_dark[1], pal.checker_dark[2], 1.0]
                }
            };
            self.gl.clear_color(clear[0], clear[1], clear[2], clear[3]);
            self.gl.clear(glow::COLOR_BUFFER_BIT);

            if params.background == BackgroundMode::Checker {
                self.gl.disable(glow::BLEND);
                self.gl.use_program(Some(self.prog_checker));
                if let Some(loc) = self.gl.get_uniform_location(self.prog_checker, "u_dark") {
                    self.gl
                        .uniform_1_i32(Some(&loc), if params.dark_theme { 1 } else { 0 });
                }
                self.gl.bind_vertex_array(Some(self.vao));
                self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }

            if let Some((tex, u_scale, v_scale)) = blit_target {
                self.gl.active_texture(glow::TEXTURE0);
                self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                self.gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_MIN_FILTER,
                    glow::LINEAR as i32,
                );
                self.gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_MAG_FILTER,
                    glow::LINEAR as i32,
                );
                self.gl.enable(glow::BLEND);
                self.gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                self.gl.use_program(Some(self.prog_blit));
                if let Some(loc) = self.gl.get_uniform_location(self.prog_blit, "u_tex") {
                    self.gl.uniform_1_i32(Some(&loc), 0);
                }
                if let Some(loc) = self.gl.get_uniform_location(self.prog_blit, "u_uv_scale") {
                    self.gl.uniform_2_f32(Some(&loc), u_scale, v_scale);
                }
                self.gl.bind_vertex_array(Some(self.vao));
                self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
                self.gl.bind_texture(glow::TEXTURE_2D, None);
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

fn c_buf_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

unsafe fn compile_program(
    gl: &glow::Context,
    vs_src: &str,
    fs_src: &str,
) -> Result<glow::Program, String> {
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
