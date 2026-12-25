use super::{
    compute_clipped_blit, inspector_clear_color, GpuAdapterInfo, InspectorFrameParams,
    RenderFrameParams, RequestedBackend, RigTextureSetId,
};
use crate::player::BackgroundMode;
use crate::textures::DecodedPage;
use glow::HasContext;
use glutin::config::{ConfigTemplateBuilder, GlConfig};
use glutin::context::{
    ContextApi, ContextAttributesBuilder, NotCurrentGlContext, PossiblyCurrentContext,
    PossiblyCurrentGlContext, Version,
};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use p2l_runtime::ffi;
use p2l_runtime::gpu::{GpuDevice, GpuRenderTarget};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::collections::HashMap;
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
uniform vec2 u_uv_offset;
out vec4 o_color;
void main() {
    vec4 c = clamp(texture(u_tex, u_uv_offset + v_uv * u_uv_scale), 0.0, 1.0);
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

const MAX_CACHED_TILE_TARGETS: usize = 220;
const HARD_MAX_TILE_TARGETS: usize = 240;
const MAX_TILE_GPU_DRAWS_PER_FRAME: usize = 3;

struct CachedGlTile {
    target: *mut GpuRenderTarget,
    native_tex: u32,
    /// Owned GL texture for Vulkan/Software readback modes (`None` in zero-copy OpenGL mode).
    owned_tex: Option<glow::Texture>,
    owned_size: (u32, u32),
    rendered_w: u32,
    rendered_h: u32,
    rendered_pose_gen: u64,
    u_max: f32,
    v_max: f32,
    last_used_frame: u64,
}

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

pub fn enumerate_gl_adapters() -> Vec<GpuAdapterInfo> {
    Vec::new()
}

struct GlInspectorSurface {
    surface: Surface<WindowSurface>,
    egui_painter: egui_glow::Painter,
    width: u32,
    height: u32,
}

pub struct GlRenderer {
    gl: Arc<glow::Context>,
    config: glutin::config::Config,
    context: PossiblyCurrentContext,
    surface: Surface<WindowSurface>,
    egui_painter: egui_glow::Painter,
    inspector: Option<GlInspectorSurface>,

    vao: glow::VertexArray,
    prog_blit: glow::Program,
    prog_checker: glow::Program,
    loc_blit_tex: Option<glow::UniformLocation>,
    loc_blit_uv_scale: Option<glow::UniformLocation>,
    loc_blit_uv_offset: Option<glow::UniformLocation>,
    loc_checker_dark: Option<glow::UniformLocation>,
    rig_tex: glow::Texture,
    rig_tex_size: (u32, u32),
    rig_pixels: Vec<u8>,

    rig_mode: GlRigMode,
    p2l_gpu: *mut GpuDevice,
    p2l_target: *mut GpuRenderTarget,
    p2l_grid_target: *mut GpuRenderTarget,
    tile_cache: HashMap<RigTextureSetId, CachedGlTile>,
    free_tile_pool: Vec<CachedGlTile>,
    render_frame_seq: u64,
    texture_sets: HashMap<RigTextureSetId, Vec<u32>>,
    next_tex_set_id: u64,

    width: u32,
    height: u32,
    adapter_label: String,
    first_present_done: bool,
    vsync_enabled: bool,
    fast_exit: bool,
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

        let (vao, prog_blit, prog_checker, loc_blit_tex, loc_blit_uv_scale, loc_blit_uv_offset, loc_checker_dark, rig_tex) = unsafe {
            let vao = gl.create_vertex_array().map_err(|e| e.to_string())?;
            let prog_blit = compile_program(&gl, BLIT_VS, BLIT_FS)?;
            let prog_checker = compile_program(&gl, BLIT_VS, CHECKER_FS)?;
            let loc_blit_tex = gl.get_uniform_location(prog_blit, "u_tex");
            let loc_blit_uv_scale = gl.get_uniform_location(prog_blit, "u_uv_scale");
            let loc_blit_uv_offset = gl.get_uniform_location(prog_blit, "u_uv_offset");
            let loc_checker_dark = gl.get_uniform_location(prog_checker, "u_dark");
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
            (
                vao,
                prog_blit,
                prog_checker,
                loc_blit_tex,
                loc_blit_uv_scale,
                loc_blit_uv_offset,
                loc_checker_dark,
                rig_tex,
            )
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
            config,
            context,
            surface,
            egui_painter,
            inspector: None,
            vao,
            prog_blit,
            prog_checker,
            loc_blit_tex,
            loc_blit_uv_scale,
            loc_blit_uv_offset,
            loc_checker_dark,
            rig_tex,
            rig_tex_size: (0, 0),
            rig_pixels: Vec::new(),
            rig_mode,
            p2l_gpu,
            p2l_target,
            p2l_grid_target: ptr::null_mut(),
            tile_cache: HashMap::new(),
            free_tile_pool: Vec::new(),
            render_frame_seq: 0,
            texture_sets: HashMap::new(),
            next_tex_set_id: 1,
            width: w,
            height: h,
            adapter_label: format!("{prefix} · {gpu_label}"),
            first_present_done: false,
            vsync_enabled: false,
            fast_exit: false,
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

    pub fn upload_rig_texture_set(&mut self, pages: &[Option<DecodedPage>]) -> RigTextureSetId {
        let mut tids = Vec::with_capacity(pages.len());
        let (mipmaps, filtering) = match self.rig_mode {
            GlRigMode::OpenGlZeroCopy | GlRigMode::VulkanReadback => {
                (true, p2l_runtime::gpu::FILTER_ANISO_4X)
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
            tids.push(tid);
        }
        let id = RigTextureSetId(self.next_tex_set_id);
        self.next_tex_set_id = self.next_tex_set_id.wrapping_add(1).max(1);
        self.texture_sets.insert(id, tids);
        id
    }

    pub fn free_rig_texture_set(&mut self, id: RigTextureSetId) {
        if let Some(mut slot) = self.tile_cache.remove(&id) {
            slot.rendered_pose_gen = 0;
            slot.rendered_w = 0;
            slot.rendered_h = 0;
            self.free_tile_pool.push(slot);
        }
        if let Some(tids) = self.texture_sets.remove(&id) {
            for tid in tids {
                if tid != 0 {
                    unsafe { ffi::p2l_gpu_free_texture(self.p2l_gpu, tid) };
                }
            }
        }
    }

    pub fn release_grid_targets(&mut self) {
        for (_, slot) in self.tile_cache.drain() {
            if let Some(tex) = slot.owned_tex {
                unsafe { self.gl.delete_texture(tex) };
            }
            if !slot.target.is_null() {
                unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, slot.target) };
            }
        }
        for slot in self.free_tile_pool.drain(..) {
            if let Some(tex) = slot.owned_tex {
                unsafe { self.gl.delete_texture(tex) };
            }
            if !slot.target.is_null() {
                unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, slot.target) };
            }
        }
        if !self.p2l_grid_target.is_null() {
            unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, self.p2l_grid_target) };
            self.p2l_grid_target = ptr::null_mut();
        }
    }

    fn acquire_tile_slot(&mut self, key: RigTextureSetId, cur_frame: u64, min_cap: usize) -> Option<&mut CachedGlTile> {
        if self.tile_cache.contains_key(&key) {
            let slot = self.tile_cache.get_mut(&key).unwrap();
            slot.last_used_frame = cur_frame;
            return Some(slot);
        }
        let max_slots = min_cap.max(MAX_CACHED_TILE_TARGETS).min(HARD_MAX_TILE_TARGETS);
        let mut slot = if let Some(s) = self.free_tile_pool.pop() {
            s
        } else if self.tile_cache.len() >= max_slots {
            let victim = self
                .tile_cache
                .iter()
                .filter(|(_, s)| s.last_used_frame < cur_frame)
                .min_by_key(|(_, s)| s.last_used_frame)
                .map(|(&k, _)| k);
            if let Some(vk) = victim {
                let mut s = self.tile_cache.remove(&vk).unwrap();
                s.rendered_pose_gen = 0;
                s.rendered_w = 0;
                s.rendered_h = 0;
                s
            } else {
                let target = if self.rig_mode == GlRigMode::OpenGlZeroCopy {
                    let t = unsafe { ffi::p2l_gpu_target_create(self.p2l_gpu) };
                    if t.is_null() {
                        return None;
                    }
                    t
                } else {
                    ptr::null_mut()
                };
                CachedGlTile {
                    target,
                    native_tex: 0,
                    owned_tex: None,
                    owned_size: (0, 0),
                    rendered_w: 0,
                    rendered_h: 0,
                    rendered_pose_gen: 0,
                    u_max: 1.0,
                    v_max: 1.0,
                    last_used_frame: cur_frame,
                }
            }
        } else {
            let target = if self.rig_mode == GlRigMode::OpenGlZeroCopy {
                let t = unsafe { ffi::p2l_gpu_target_create(self.p2l_gpu) };
                if t.is_null() {
                    return None;
                }
                t
            } else {
                ptr::null_mut()
            };
            CachedGlTile {
                target,
                native_tex: 0,
                owned_tex: None,
                owned_size: (0, 0),
                rendered_w: 0,
                rendered_h: 0,
                rendered_pose_gen: 0,
                u_max: 1.0,
                v_max: 1.0,
                last_used_frame: cur_frame,
            }
        };
        slot.last_used_frame = cur_frame;
        self.tile_cache.insert(key, slot);
        self.tile_cache.get_mut(&key)
    }

    pub fn render(&mut self, params: RenderFrameParams<'_>) -> Result<bool, String> {
        if params.vsync != self.vsync_enabled {
            let interval = if params.vsync {
                SwapInterval::Wait(NonZeroU32::new(1).unwrap())
            } else {
                SwapInterval::DontWait
            };
            let _ = self.surface.set_swap_interval(&self.context, interval);
            self.vsync_enabled = params.vsync;
        }
        let w = params.width.max(1);
        let h = params.height.max(1);
        if w != self.width || h != self.height {
            self.resize(w, h);
        }

        // 1. Clear default window framebuffer & draw optional checkerboard background.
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
                if let Some(loc) = self.loc_checker_dark.as_ref() {
                    self.gl
                        .uniform_1_i32(Some(loc), if params.dark_theme { 1 } else { 0 });
                }
                self.gl.bind_vertex_array(Some(self.vao));
                self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }
        }

        // 2. Render dirty/new tiles (<= 3/frame across OpenGLZeroCopy, VulkanReadback, AND
        //    SoftwareReadback!), then hoist GL blit state ONCE and blit ALL visible cached tiles!
        let mut has_pending_tile_rerender = false;
        let is_single_fullscreen = params.rig_draws.len() == 1
            && params.rig_draws[0].dst_rect[0] == 0.0
            && params.rig_draws[0].dst_rect[1] == 0.0
            && (params.rig_draws[0].dst_rect[2] - self.width as f32).abs() < 0.5
            && (params.rig_draws[0].dst_rect[3] - self.height as f32).abs() < 0.5;

        if !is_single_fullscreen && !params.rig_draws.is_empty() {
            self.render_frame_seq = self.render_frame_seq.wrapping_add(1);
            let cur_frame = self.render_frame_seq;
            let min_cap = params.rig_draws.len() + 16;
            for item in params.rig_draws {
                if let Some(slot) = self.tile_cache.get_mut(&item.texture_set) {
                    slot.last_used_frame = cur_frame;
                }
            }

            // Pass 2a: Re-render at most MAX_TILE_GPU_DRAWS_PER_FRAME dirty/new tiles.
            let mut gpu_draws = 0usize;
            for item in params.rig_draws {
                let tw = item.dst_rect[2].round().max(1.0) as u32;
                let th = item.dst_rect[3].round().max(1.0) as u32;
                let needs_update = match self.tile_cache.get(&item.texture_set) {
                    None => true,
                    Some(s)
                        if s.rendered_pose_gen == 0
                            || (self.rig_mode == GlRigMode::OpenGlZeroCopy && s.native_tex == 0)
                            || (self.rig_mode != GlRigMode::OpenGlZeroCopy
                                && s.owned_tex.is_none()) =>
                    {
                        true
                    }
                    Some(s) => {
                        s.rendered_pose_gen != item.pose_gen
                            || s.rendered_w != tw
                            || s.rendered_h != th
                    }
                };
                if !needs_update {
                    continue;
                }
                if gpu_draws >= MAX_TILE_GPU_DRAWS_PER_FRAME {
                    has_pending_tile_rerender = true;
                    continue;
                }

                let target = if self.rig_mode == GlRigMode::OpenGlZeroCopy {
                    let Some(slot_ref) = self.acquire_tile_slot(item.texture_set, cur_frame, min_cap) else {
                        continue;
                    };
                    slot_ref.target
                } else {
                    if self.p2l_grid_target.is_null() {
                        self.p2l_grid_target = unsafe { ffi::p2l_gpu_target_create(self.p2l_gpu) };
                    }
                    if self.p2l_grid_target.is_null() {
                        continue;
                    }
                    if self.acquire_tile_slot(item.texture_set, cur_frame, min_cap).is_none() {
                        continue;
                    }
                    self.p2l_grid_target
                };

                let samples = match self.rig_mode {
                    GlRigMode::OpenGlZeroCopy | GlRigMode::VulkanReadback => item.msaa_samples.max(1),
                    GlRigMode::SoftwareReadback => 1,
                };
                let pages = self
                    .texture_sets
                    .get(&item.texture_set)
                    .map_or(&[][..], |v| v.as_slice());
                let mut native_tex = 0u64;
                let mut cap_w = 0u32;
                let mut cap_h = 0u32;
                let mut fmt = 0i32;
                let ensured = unsafe {
                    ffi::p2l_gpu_target_ensure(
                        self.p2l_gpu,
                        target,
                        tw,
                        th,
                        samples,
                        1,
                        &mut native_tex,
                        &mut cap_w,
                        &mut cap_h,
                        &mut fmt,
                    )
                };
                if !ensured {
                    continue;
                }
                let drawn = unsafe {
                    ffi::p2l_gpu_draw_rig(
                        self.p2l_gpu,
                        target,
                        item.rig.raw(),
                        pages.as_ptr(),
                        pages.len() as u32,
                        tw,
                        th,
                        item.draw_scale,
                        item.draw_offset_x,
                        item.draw_offset_y,
                    )
                };
                if !drawn {
                    continue;
                }

                match self.rig_mode {
                    GlRigMode::OpenGlZeroCopy => {
                        if native_tex != 0 && cap_w > 0 && cap_h > 0 {
                            if let Some(slot) = self.tile_cache.get_mut(&item.texture_set) {
                                slot.native_tex = native_tex as u32;
                                slot.rendered_w = tw;
                                slot.rendered_h = th;
                                slot.rendered_pose_gen = item.pose_gen;
                                slot.u_max = tw as f32 / cap_w as f32;
                                slot.v_max = th as f32 / cap_h as f32;
                                gpu_draws += 1;
                            }
                        }
                    }
                    GlRigMode::VulkanReadback | GlRigMode::SoftwareReadback => {
                        let byte_len = (tw as usize) * (th as usize) * 4;
                        self.rig_pixels.resize(byte_len, 0);
                        let read_ok = unsafe {
                            ffi::p2l_gpu_target_read_pixels(
                                self.p2l_gpu,
                                target,
                                tw,
                                th,
                                self.rig_pixels.as_mut_ptr(),
                            )
                        };
                        if read_ok {
                            if let Some(slot) = self.tile_cache.get_mut(&item.texture_set) {
                                if slot.owned_tex.is_none() {
                                    if let Ok(tex) = unsafe { self.gl.create_texture() } {
                                        unsafe {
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
                                            self.gl.tex_parameter_i32(
                                                glow::TEXTURE_2D,
                                                glow::TEXTURE_WRAP_S,
                                                glow::CLAMP_TO_EDGE as i32,
                                            );
                                            self.gl.tex_parameter_i32(
                                                glow::TEXTURE_2D,
                                                glow::TEXTURE_WRAP_T,
                                                glow::CLAMP_TO_EDGE as i32,
                                            );
                                        }
                                        slot.owned_tex = Some(tex);
                                    }
                                }
                                if let Some(tex) = slot.owned_tex {
                                    unsafe {
                                        self.gl.active_texture(glow::TEXTURE0);
                                        self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                                        if slot.owned_size != (tw, th) {
                                            self.gl.tex_image_2d(
                                                glow::TEXTURE_2D,
                                                0,
                                                glow::RGBA8 as i32,
                                                tw as i32,
                                                th as i32,
                                                0,
                                                glow::RGBA,
                                                glow::UNSIGNED_BYTE,
                                                glow::PixelUnpackData::Slice(Some(&self.rig_pixels)),
                                            );
                                            slot.owned_size = (tw, th);
                                        } else {
                                            self.gl.tex_sub_image_2d(
                                                glow::TEXTURE_2D,
                                                0,
                                                0,
                                                0,
                                                tw as i32,
                                                th as i32,
                                                glow::RGBA,
                                                glow::UNSIGNED_BYTE,
                                                glow::PixelUnpackData::Slice(Some(&self.rig_pixels)),
                                            );
                                        }
                                    }
                                    slot.rendered_w = tw;
                                    slot.rendered_h = th;
                                    slot.rendered_pose_gen = item.pose_gen;
                                    slot.u_max = 1.0;
                                    slot.v_max = 1.0;
                                    gpu_draws += 1;
                                }
                            }
                        }
                    }
                }
            }

            // Pass 2b: Hoist ALL GL blit state ONCE and blit every visible cached tile cleanly!
            unsafe {
                self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                self.gl.disable(glow::SCISSOR_TEST);
                self.gl.enable(glow::BLEND);
                self.gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                self.gl.use_program(Some(self.prog_blit));
                self.gl.bind_vertex_array(Some(self.vao));
                self.gl.active_texture(glow::TEXTURE0);
                if let Some(loc) = self.loc_blit_tex.as_ref() {
                    self.gl.uniform_1_i32(Some(loc), 0);
                }
            }
            for item in params.rig_draws {
                let Some(slot) = self.tile_cache.get(&item.texture_set) else {
                    continue;
                };
                if slot.rendered_pose_gen == 0 {
                    continue;
                }
                let tex = match self.rig_mode {
                    GlRigMode::OpenGlZeroCopy => NonZeroU32::new(slot.native_tex).map(glow::NativeTexture),
                    GlRigMode::VulkanReadback | GlRigMode::SoftwareReadback => slot.owned_tex,
                };
                let Some(tex) = tex else { continue };
                if let Some((vp_f, uv_params)) = compute_clipped_blit(
                    item.dst_rect,
                    item.clip_rect,
                    self.width,
                    self.height,
                    slot.u_max,
                    slot.v_max,
                ) {
                    let vx = vp_f[0] as i32;
                    let vw = vp_f[2] as i32;
                    let vh = vp_f[3] as i32;
                    let gl_y = self.height as i32 - (vp_f[1] as i32 + vh);
                    unsafe {
                        self.gl.viewport(vx, gl_y, vw, vh);
                        self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                        if self.rig_mode == GlRigMode::OpenGlZeroCopy {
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
                        }
                        if let Some(loc) = self.loc_blit_uv_scale.as_ref() {
                            self.gl.uniform_2_f32(Some(loc), uv_params[0], uv_params[1]);
                        }
                        if let Some(loc) = self.loc_blit_uv_offset.as_ref() {
                            self.gl.uniform_2_f32(Some(loc), uv_params[2], uv_params[3]);
                        }
                        self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
                    }
                }
            }
            unsafe {
                self.gl.bind_texture(glow::TEXTURE_2D, None);
            }
        } else {
            for item in params.rig_draws {
                let tw = item.dst_rect[2].round().max(1.0) as u32;
                let th = item.dst_rect[3].round().max(1.0) as u32;
                let samples = match self.rig_mode {
                    GlRigMode::OpenGlZeroCopy | GlRigMode::VulkanReadback => item.msaa_samples.max(1),
                    GlRigMode::SoftwareReadback => 1,
                };
                let target = if is_single_fullscreen {
                    self.p2l_target
                } else {
                    if self.p2l_grid_target.is_null() {
                        self.p2l_grid_target = unsafe { ffi::p2l_gpu_target_create(self.p2l_gpu) };
                    }
                    if self.p2l_grid_target.is_null() {
                        continue;
                    }
                    self.p2l_grid_target
                };
                let pages = self
                    .texture_sets
                    .get(&item.texture_set)
                    .map_or(&[][..], |v| v.as_slice());

                let mut native_tex = 0u64;
                let mut cap_w = 0u32;
                let mut cap_h = 0u32;
                let mut fmt = 0i32;
                let ensured = unsafe {
                    ffi::p2l_gpu_target_ensure(
                        self.p2l_gpu,
                        target,
                        tw,
                        th,
                        samples,
                        1,
                        &mut native_tex,
                        &mut cap_w,
                        &mut cap_h,
                        &mut fmt,
                    )
                };
                if !ensured {
                    continue;
                }
                let drawn = unsafe {
                    ffi::p2l_gpu_draw_rig(
                        self.p2l_gpu,
                        target,
                        item.rig.raw(),
                        pages.as_ptr(),
                        pages.len() as u32,
                        tw,
                        th,
                        item.draw_scale,
                        item.draw_offset_x,
                        item.draw_offset_y,
                    )
                };
                if !drawn {
                    continue;
                }

                let blit_target: Option<(glow::Texture, f32, f32)> = match self.rig_mode {
                    GlRigMode::OpenGlZeroCopy => NonZeroU32::new(native_tex as u32).and_then(|nz| {
                        if cap_w > 0 && cap_h > 0 {
                            Some((
                                glow::NativeTexture(nz),
                                tw as f32 / cap_w as f32,
                                th as f32 / cap_h as f32,
                            ))
                        } else {
                            None
                        }
                    }),
                    GlRigMode::VulkanReadback | GlRigMode::SoftwareReadback => {
                        let byte_len = (tw as usize) * (th as usize) * 4;
                        self.rig_pixels.resize(byte_len, 0);
                        let read_ok = unsafe {
                            ffi::p2l_gpu_target_read_pixels(
                                self.p2l_gpu,
                                target,
                                tw,
                                th,
                                self.rig_pixels.as_mut_ptr(),
                            )
                        };
                        if read_ok {
                            unsafe {
                                self.gl.active_texture(glow::TEXTURE0);
                                self.gl.bind_texture(glow::TEXTURE_2D, Some(self.rig_tex));
                                if self.rig_tex_size != (tw, th) {
                                    self.gl.tex_image_2d(
                                        glow::TEXTURE_2D,
                                        0,
                                        glow::RGBA8 as i32,
                                        tw as i32,
                                        th as i32,
                                        0,
                                        glow::RGBA,
                                        glow::UNSIGNED_BYTE,
                                        glow::PixelUnpackData::Slice(Some(&self.rig_pixels)),
                                    );
                                    self.rig_tex_size = (tw, th);
                                } else {
                                    self.gl.tex_sub_image_2d(
                                        glow::TEXTURE_2D,
                                        0,
                                        0,
                                        0,
                                        tw as i32,
                                        th as i32,
                                        glow::RGBA,
                                        glow::UNSIGNED_BYTE,
                                        glow::PixelUnpackData::Slice(Some(&self.rig_pixels)),
                                    );
                                }
                            }
                            Some((self.rig_tex, 1.0, 1.0))
                        } else {
                            None
                        }
                    }
                };

                if let Some((tex, u_max, v_max)) = blit_target {
                    if let Some((vp_f, uv_params)) = compute_clipped_blit(
                        item.dst_rect,
                        item.clip_rect,
                        self.width,
                        self.height,
                        u_max,
                        v_max,
                    ) {
                        let vx = vp_f[0] as i32;
                        let vw = vp_f[2] as i32;
                        let vh = vp_f[3] as i32;
                        let gl_y = self.height as i32 - (vp_f[1] as i32 + vh);
                        unsafe {
                            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                            self.gl.disable(glow::SCISSOR_TEST);
                            self.gl.viewport(vx, gl_y, vw, vh);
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
                                self.gl.uniform_2_f32(Some(&loc), uv_params[0], uv_params[1]);
                            }
                            if let Some(loc) = self.gl.get_uniform_location(self.prog_blit, "u_uv_offset") {
                                self.gl.uniform_2_f32(Some(&loc), uv_params[2], uv_params[3]);
                            }
                            self.gl.bind_vertex_array(Some(self.vao));
                            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
                            self.gl.bind_texture(glow::TEXTURE_2D, None);
                        }
                    }
                }
            }
        }

        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.gl.viewport(0, 0, self.width as i32, self.height as i32);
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
        self.first_present_done = true;
        Ok(has_pending_tile_rerender)
    }

    pub fn attach_inspector_window(
        &mut self,
        window: &Window,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        self.detach_inspector_window();
        let raw_window = window
            .window_handle()
            .map_err(|e| format!("inspector window_handle failed: {e}"))?
            .as_raw();
        let w = width.max(1);
        let h = height.max(1);
        let surf_attrs = SurfaceAttributesBuilder::<WindowSurface>::new().build(
            raw_window,
            NonZeroU32::new(w).unwrap(),
            NonZeroU32::new(h).unwrap(),
        );
        let surface = unsafe {
            self.config
                .display()
                .create_window_surface(&self.config, &surf_attrs)
                .map_err(|e| format!("inspector create_window_surface failed: {e}"))?
        };
        let _ = self.context.make_current(&surface);
        let _ = surface.set_swap_interval(&self.context, SwapInterval::DontWait);
        let egui_painter_res = egui_glow::Painter::new(self.gl.clone(), "", None, false)
            .map_err(|e| format!("inspector egui_glow::Painter::new failed: {e}"));
        let _ = self.context.make_current(&self.surface);
        let egui_painter = egui_painter_res?;

        self.inspector = Some(GlInspectorSurface {
            surface,
            egui_painter,
            width: w,
            height: h,
        });
        Ok(())
    }

    pub fn has_inspector_window(&self) -> bool {
        self.inspector.is_some()
    }

    pub fn resize_inspector(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let Some(insp) = self.inspector.as_mut() else {
            return;
        };
        if insp.width == width && insp.height == height {
            return;
        }
        insp.width = width;
        insp.height = height;
        if self.context.make_current(&insp.surface).is_ok() {
            insp.surface.resize(
                &self.context,
                NonZeroU32::new(width).unwrap(),
                NonZeroU32::new(height).unwrap(),
            );
            let _ = self.context.make_current(&self.surface);
        }
    }

    pub fn render_inspector(&mut self, params: InspectorFrameParams<'_>) -> Result<(), String> {
        if params.width == 0 || params.height == 0 {
            return Ok(());
        }
        let Some(insp) = self.inspector.as_mut() else {
            return Ok(());
        };
        self.context
            .make_current(&insp.surface)
            .map_err(|e| format!("inspector make_current failed: {e}"))?;

        if insp.width != params.width || insp.height != params.height {
            insp.width = params.width;
            insp.height = params.height;
            insp.surface.resize(
                &self.context,
                NonZeroU32::new(insp.width).unwrap(),
                NonZeroU32::new(insp.height).unwrap(),
            );
        }

        let clear = inspector_clear_color(params.dark_theme);
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.gl
                .viewport(0, 0, insp.width as i32, insp.height as i32);
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.clear_color(clear[0], clear[1], clear[2], clear[3]);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
        }

        insp.egui_painter.paint_and_update_textures(
            [insp.width, insp.height],
            params.pixels_per_point,
            params.egui_primitives,
            params.egui_textures_delta,
        );
        let swap_res = insp
            .surface
            .swap_buffers(&self.context)
            .map_err(|e| format!("inspector swap_buffers failed: {e}"));
        let _ = self.context.make_current(&self.surface);
        swap_res
    }

    pub fn detach_inspector_window(&mut self) {
        if let Some(mut insp) = self.inspector.take() {
            if !self.fast_exit {
                let _ = self.context.make_current(&self.surface);
                insp.egui_painter.destroy();
            }
        }
    }

    pub fn prepare_fast_exit(&mut self) {
        self.fast_exit = true;
    }
}

impl Drop for GlRenderer {
    fn drop(&mut self) {
        if self.fast_exit {
            self.inspector = None;
            self.p2l_grid_target = ptr::null_mut();
            self.p2l_target = ptr::null_mut();
            self.p2l_gpu = ptr::null_mut();
            return;
        }
        self.detach_inspector_window();
        let _ = self.context.make_current(&self.surface);
        self.egui_painter.destroy();
        self.release_grid_targets();
        for (_, tids) in self.texture_sets.drain() {
            for tid in tids {
                if tid != 0 {
                    unsafe { ffi::p2l_gpu_free_texture(self.p2l_gpu, tid) };
                }
            }
        }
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
