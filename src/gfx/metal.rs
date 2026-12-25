use super::{egui_image_to_rgba_premul, RenderFrameParams};
use crate::player::BackgroundMode;
use crate::textures::DecodedPage;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSColor, NSView};
use objc2_foundation::{NSSize as CGSize, NSString};
use objc2_metal::*;
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use p2l_runtime::ffi;
use p2l_runtime::gpu::{GpuDevice, GpuRenderTarget};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::ptr::{self, NonNull};
use winit::window::Window;

#[repr(C)]
#[derive(Clone, Copy)]
struct UiVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [u8; 4],
}

struct EguiTex {
    texture: Retained<ProtocolObject<dyn MTLTexture>>,
    width: u32,
    height: u32,
    cpu_rgba: Vec<u8>,
}

const SHADERS_MSL: &str = include_str!("shaders.metal");

#[cfg(p2l_player_precompiled_metal_shaders)]
fn load_precompiled_library(
    device: &ProtocolObject<dyn MTLDevice>,
) -> Option<Retained<ProtocolObject<dyn MTLLibrary>>> {
    extern "C" {
        fn dispatch_data_create(
            buffer: *const c_void,
            size: usize,
            queue: *mut c_void,
            destructor: *const c_void,
        ) -> *mut c_void;
        fn dispatch_release(object: *mut c_void);
    }
    const METALLIB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/shaders.metallib"));
    unsafe {
        let data = dispatch_data_create(
            METALLIB.as_ptr() as *const c_void,
            METALLIB.len(),
            ptr::null_mut(),
            ptr::null(),
        );
        if data.is_null() {
            return None;
        }
        let mut err: *mut objc2_foundation::NSError = ptr::null_mut();
        let lib: Option<Retained<ProtocolObject<dyn MTLLibrary>>> =
            objc2::msg_send![device, newLibraryWithData: data, error: &mut err];
        dispatch_release(data);
        lib
    }
}

/// Window-independent Metal device, precompiled shaders/PSOs, and `p2l_gpu` context created on a
/// background thread at process start while `EventLoop::build()` and `create_window()` run.
pub struct MetalCore {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    pso_ui: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    pso_blit: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    pso_checker: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    sampler: Retained<ProtocolObject<dyn MTLSamplerState>>,
    p2l_gpu: *mut GpuDevice,
    p2l_target: *mut GpuRenderTarget,
    adapter_label: String,
}

// Safety: `MetalCore` is constructed exclusively on one worker thread and moved once to the main
// thread before attaching a `CAMetalLayer` and rendering.
unsafe impl Send for MetalCore {}

impl MetalCore {
    pub fn new() -> Result<Self, String> {
        let t_dev = std::time::Instant::now();
        let device = MTLCreateSystemDefaultDevice().ok_or_else(|| "No Metal GPU device available".to_string())?;
        let queue = device
            .newCommandQueue()
            .ok_or_else(|| "Failed to create Metal command queue".to_string())?;
        crate::prof::span_ms("metal:create_device", t_dev);

        let t_pipe = std::time::Instant::now();
        #[cfg(p2l_player_precompiled_metal_shaders)]
        let library = match load_precompiled_library(&device) {
            Some(lib) => lib,
            None => {
                let src = NSString::from_str(SHADERS_MSL);
                device
                    .newLibraryWithSource_options_error(&src, None)
                    .map_err(|e| format!("Metal shader compile failed: {e:?}"))?
            }
        };
        #[cfg(not(p2l_player_precompiled_metal_shaders))]
        let library = {
            let src = NSString::from_str(SHADERS_MSL);
            device
                .newLibraryWithSource_options_error(&src, None)
                .map_err(|e| format!("Metal shader compile failed: {e:?}"))?
        };
        let (pso_ui, pso_blit, pso_checker) = create_pipelines(&device, &library)?;
        crate::prof::span_ms("metal:host_pipelines", t_pipe);

        let samp_desc = MTLSamplerDescriptor::new();
        samp_desc.setMinFilter(MTLSamplerMinMagFilter::Linear);
        samp_desc.setMagFilter(MTLSamplerMinMagFilter::Linear);
        samp_desc.setSAddressMode(MTLSamplerAddressMode::ClampToEdge);
        samp_desc.setTAddressMode(MTLSamplerAddressMode::ClampToEdge);
        let sampler = device
            .newSamplerStateWithDescriptor(&samp_desc)
            .ok_or_else(|| "Failed to create Metal sampler".to_string())?;

        // Hook `p2l_gpu` directly onto our exact same MTLDevice + MTLCommandQueue (zero copy!).
        let t_p2l = std::time::Instant::now();
        let dev_ptr = Retained::as_ptr(&device) as u64;
        let queue_ptr = Retained::as_ptr(&queue) as u64;
        let mut err_buf = vec![0u8; 256];
        let p2l_gpu = unsafe {
            ffi::p2l_gpu_create_metal(dev_ptr, queue_ptr, err_buf.as_mut_ptr() as *mut c_char, err_buf.len())
        };
        crate::prof::span_ms("metal:p2l_gpu_create_metal", t_p2l);
        if p2l_gpu.is_null() {
            let end = err_buf.iter().position(|&b| b == 0).unwrap_or(err_buf.len());
            return Err(format!("p2l_gpu_create_metal failed: {}", String::from_utf8_lossy(&err_buf[..end])));
        }
        let p2l_target = unsafe { ffi::p2l_gpu_target_create(p2l_gpu) };
        if p2l_target.is_null() {
            unsafe { ffi::p2l_gpu_destroy(p2l_gpu) };
            return Err("p2l_gpu_target_create failed".to_string());
        }

        let gpu_label = unsafe {
            let p = ffi::p2l_gpu_adapter_name(p2l_gpu);
            if p.is_null() {
                "Apple GPU".to_string()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        };
        crate::prof::mark("metal:core_ready");

        Ok(Self {
            device,
            queue,
            pso_ui,
            pso_blit,
            pso_checker,
            sampler,
            p2l_gpu,
            p2l_target,
            adapter_label: format!("Metal · {gpu_label}"),
        })
    }
}

pub struct MetalRenderer {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    layer: Retained<CAMetalLayer>,
    pso_ui: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    pso_blit: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    pso_checker: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    sampler: Retained<ProtocolObject<dyn MTLSamplerState>>,

    p2l_gpu: *mut GpuDevice,
    p2l_target: *mut GpuRenderTarget,
    p2l_pages: Vec<u32>,
    egui_textures: HashMap<egui::TextureId, EguiTex>,

    width: u32,
    height: u32,
    adapter_label: String,
}

impl MetalRenderer {
    pub fn from_core(core: MetalCore, window: &Window, width: u32, height: u32) -> Result<Self, String> {
        let t_layer = std::time::Instant::now();
        let layer = CAMetalLayer::new();
        layer.setDevice(Some(&core.device));
        layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        layer.setOpaque(false);
        layer.setFramebufferOnly(true);
        let w = width.max(1);
        let h = height.max(1);
        layer.setDrawableSize(CGSize::new(w as f64, h as f64));

        // Attach transparent CAMetalLayer to winit NSView & clear NSWindow background.
        let wh = window.window_handle().map_err(|e| format!("window_handle failed: {e}"))?;
        let RawWindowHandle::AppKit(appkit) = wh.as_raw() else {
            return Err("Expected AppKit window handle".to_string());
        };
        unsafe {
            let ns_view: &NSView = &*(appkit.ns_view.as_ptr() as *const NSView);
            ns_view.setWantsLayer(true);
            ns_view.setLayer(Some(&layer));
            if let Some(ns_win) = ns_view.window() {
                ns_win.setOpaque(false);
                ns_win.setBackgroundColor(Some(&NSColor::clearColor()));
            }
        }
        crate::prof::span_ms("metal:layer_attach", t_layer);

        Ok(Self {
            device: core.device,
            queue: core.queue,
            layer,
            pso_ui: core.pso_ui,
            pso_blit: core.pso_blit,
            pso_checker: core.pso_checker,
            sampler: core.sampler,
            p2l_gpu: core.p2l_gpu,
            p2l_target: core.p2l_target,
            p2l_pages: Vec::new(),
            egui_textures: HashMap::new(),
            width: w,
            height: h,
            adapter_label: core.adapter_label,
        })
    }

    pub fn backend_name(&self) -> String {
        self.adapter_label.clone()
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
        self.layer
            .setDrawableSize(CGSize::new(self.width as f64, self.height as f64));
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
                        true,
                        p2l_runtime::gpu::FILTER_TRILINEAR,
                    )
                },
                _ => 0,
            };
            self.p2l_pages.push(tid);
        }
    }

    fn sync_egui_textures(&mut self, delta: &egui::TexturesDelta) {
        for (id, img_delta) in &delta.set {
            let (pw, ph, rgba) = egui_image_to_rgba_premul(&img_delta.image);
            if pw == 0 || ph == 0 {
                continue;
            }
            if let (Some([ox, oy]), Some(existing)) = (img_delta.pos, self.egui_textures.get_mut(id)) {
                let ox = ox as u32;
                let oy = oy as u32;
                for row in 0..ph {
                    let dst_y = oy + row;
                    if dst_y >= existing.height {
                        break;
                    }
                    let copy_w = pw.min(existing.width.saturating_sub(ox)) as usize;
                    let src_off = (row * pw) as usize * 4;
                    let dst_off = (dst_y * existing.width + ox) as usize * 4;
                    existing.cpu_rgba[dst_off..dst_off + copy_w * 4]
                        .copy_from_slice(&rgba[src_off..src_off + copy_w * 4]);
                }
                let region = MTLRegion {
                    origin: MTLOrigin { x: 0, y: 0, z: 0 },
                    size: MTLSize {
                        width: existing.width as usize,
                        height: existing.height as usize,
                        depth: 1,
                    },
                };
                unsafe {
                    existing.texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                        region,
                        0,
                        NonNull::new_unchecked(existing.cpu_rgba.as_ptr() as *mut c_void),
                        (existing.width * 4) as usize,
                    );
                }
                continue;
            }

            let desc = unsafe {
                MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                    MTLPixelFormat::RGBA8Unorm,
                    pw as usize,
                    ph as usize,
                    false,
                )
            };
            desc.setUsage(MTLTextureUsage::ShaderRead);
            let Some(texture) = self.device.newTextureWithDescriptor(&desc) else {
                continue;
            };
            let region = MTLRegion {
                origin: MTLOrigin { x: 0, y: 0, z: 0 },
                size: MTLSize {
                    width: pw as usize,
                    height: ph as usize,
                    depth: 1,
                },
            };
            unsafe {
                texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                    region,
                    0,
                    NonNull::new_unchecked(rgba.as_ptr() as *mut c_void),
                    (pw * 4) as usize,
                );
            }
            self.egui_textures.insert(
                *id,
                EguiTex {
                    texture,
                    width: pw,
                    height: ph,
                    cpu_rgba: rgba,
                },
            );
        }
        for id in &delta.free {
            self.egui_textures.remove(id);
        }
    }

    pub fn render(&mut self, params: RenderFrameParams<'_>) -> Result<(), String> {
        let w = params.width.max(1);
        let h = params.height.max(1);
        if w != self.width || h != self.height {
            self.resize(w, h);
        }

        self.sync_egui_textures(params.egui_textures_delta);

        // 1. Render rig via p2l_gpu into its own zero-copy Metal texture.
        let mut rig_quad: Option<(f32, f32, u64)> = None;
        if let Some(rig) = params.rig {
            let mut native_tex = 0u64;
            let mut cap_w = 0u32;
            let mut cap_h = 0u32;
            let mut fmt = 0i32;
            let ok = unsafe {
                ffi::p2l_gpu_target_ensure(
                    self.p2l_gpu,
                    self.p2l_target,
                    self.width,
                    self.height,
                    4,
                    1,
                    &mut native_tex,
                    &mut cap_w,
                    &mut cap_h,
                    &mut fmt,
                )
            };
            if ok && native_tex != 0 && cap_w > 0 && cap_h > 0 {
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
                    rig_quad = Some((
                        self.width as f32 / cap_w as f32,
                        self.height as f32 / cap_h as f32,
                        native_tex,
                    ));
                }
            }
        }

        // 2. Acquire next transparent CAMetalDrawable & encode composite + egui pass.
        let Some(drawable) = self.layer.nextDrawable() else {
            return Ok(());
        };
        let Some(cmd_buf) = self.queue.commandBuffer() else {
            return Ok(());
        };

        let pal = crate::ui::theme::palette(params.dark_theme);
        let clear = match params.background {
            BackgroundMode::Transparent => MTLClearColor { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.0 },
            BackgroundMode::Dark => {
                let c = crate::ui::theme::DARK_PALETTE.clear_window;
                MTLClearColor { red: c[0] as f64, green: c[1] as f64, blue: c[2] as f64, alpha: 1.0 }
            }
            BackgroundMode::Light => {
                let c = crate::ui::theme::LIGHT_PALETTE.clear_window;
                MTLClearColor { red: c[0] as f64, green: c[1] as f64, blue: c[2] as f64, alpha: 1.0 }
            }
            BackgroundMode::Checker => MTLClearColor {
                red: pal.checker_dark[0] as f64,
                green: pal.checker_dark[1] as f64,
                blue: pal.checker_dark[2] as f64,
                alpha: 1.0,
            },
        };

        let pass = MTLRenderPassDescriptor::new();
        let color0 = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
        color0.setTexture(Some(&drawable.texture()));
        color0.setLoadAction(MTLLoadAction::Clear);
        color0.setStoreAction(MTLStoreAction::Store);
        color0.setClearColor(clear);

        let Some(enc) = cmd_buf.renderCommandEncoderWithDescriptor(&pass) else {
            return Ok(());
        };
        enc.setViewport(MTLViewport {
            originX: 0.0,
            originY: 0.0,
            width: self.width as f64,
            height: self.height as f64,
            znear: 0.0,
            zfar: 1.0,
        });

        if params.background == BackgroundMode::Checker {
            let u = [
                self.width as f32,
                self.height as f32,
                16.0f32,
                if params.dark_theme { 1.0f32 } else { 0.0f32 },
            ];
            enc.setRenderPipelineState(&self.pso_checker);
            unsafe {
                enc.setFragmentBytes_length_atIndex(
                    NonNull::new_unchecked(u.as_ptr() as *mut c_void),
                    16,
                    0,
                );
                enc.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
            }
        }

        if let Some((u_max, v_max, native_tex)) = rig_quad {
            let u = [u_max, v_max, 0.0f32, 0.0f32];
            let tex_ref: &ProtocolObject<dyn MTLTexture> =
                unsafe { &*(native_tex as *const ProtocolObject<dyn MTLTexture>) };
            enc.setRenderPipelineState(&self.pso_blit);
            unsafe {
                enc.setFragmentBytes_length_atIndex(
                    NonNull::new_unchecked(u.as_ptr() as *mut c_void),
                    16,
                    0,
                );
                enc.setFragmentTexture_atIndex(Some(tex_ref), 0);
                enc.setFragmentSamplerState_atIndex(Some(&self.sampler), 0);
                enc.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
            }
        }

        if !params.egui_primitives.is_empty() {
            let screen_w_pts = self.width as f32 / params.pixels_per_point.max(0.5);
            let screen_h_pts = self.height as f32 / params.pixels_per_point.max(0.5);
            let u = [screen_w_pts, screen_h_pts, 0.0f32, 0.0f32];
            enc.setRenderPipelineState(&self.pso_ui);
            unsafe {
                enc.setVertexBytes_length_atIndex(
                    NonNull::new_unchecked(u.as_ptr() as *mut c_void),
                    16,
                    1,
                );
                enc.setFragmentSamplerState_atIndex(Some(&self.sampler), 0);
            }

            for prim in params.egui_primitives {
                let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive else {
                    continue;
                };
                if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                    continue;
                }
                let Some(tex) = self.egui_textures.get(&mesh.texture_id) else {
                    continue;
                };
                let min_x = (prim.clip_rect.min.x * params.pixels_per_point).floor().clamp(0.0, self.width as f32) as usize;
                let min_y = (prim.clip_rect.min.y * params.pixels_per_point).floor().clamp(0.0, self.height as f32) as usize;
                let max_x = (prim.clip_rect.max.x * params.pixels_per_point).ceil().clamp(0.0, self.width as f32) as usize;
                let max_y = (prim.clip_rect.max.y * params.pixels_per_point).ceil().clamp(0.0, self.height as f32) as usize;
                if max_x <= min_x || max_y <= min_y {
                    continue;
                }
                enc.setScissorRect(MTLScissorRect {
                    x: min_x,
                    y: min_y,
                    width: max_x - min_x,
                    height: max_y - min_y,
                });

                let verts: Vec<UiVertex> = mesh
                    .vertices
                    .iter()
                    .map(|v| UiVertex {
                        pos: [v.pos.x, v.pos.y],
                        uv: [v.uv.x, v.uv.y],
                        color: v.color.to_array(),
                    })
                    .collect();
                let vb_bytes = verts.len() * std::mem::size_of::<UiVertex>();
                let ib_bytes = mesh.indices.len() * std::mem::size_of::<u32>();
                let Some(vb) = (unsafe {
                    self.device.newBufferWithBytes_length_options(
                        NonNull::new_unchecked(verts.as_ptr() as *mut c_void),
                        vb_bytes,
                        MTLResourceOptions::StorageModeShared,
                    )
                }) else {
                    continue;
                };
                let Some(ib) = (unsafe {
                    self.device.newBufferWithBytes_length_options(
                        NonNull::new_unchecked(mesh.indices.as_ptr() as *mut c_void),
                        ib_bytes,
                        MTLResourceOptions::StorageModeShared,
                    )
                }) else {
                    continue;
                };

                unsafe {
                    enc.setVertexBuffer_offset_atIndex(Some(&vb), 0, 0);
                    enc.setFragmentTexture_atIndex(Some(&tex.texture), 0);
                    enc.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset(
                        MTLPrimitiveType::Triangle,
                        mesh.indices.len(),
                        MTLIndexType::UInt32,
                        &ib,
                        0,
                    );
                }
            }
        }

        enc.endEncoding();
        cmd_buf.presentDrawable(ProtocolObject::from_ref(&*drawable));
        cmd_buf.commit();
        Ok(())
    }
}

impl Drop for MetalRenderer {
    fn drop(&mut self) {
        self.clear_rig_pages();
        if !self.p2l_target.is_null() {
            unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, self.p2l_target) };
            self.p2l_target = ptr::null_mut();
        }
        if !self.p2l_gpu.is_null() {
            unsafe { ffi::p2l_gpu_destroy(self.p2l_gpu) };
            self.p2l_gpu = ptr::null_mut();
        }
    }
}

fn create_pipelines(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
) -> Result<
    (
        Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
        Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
        Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    ),
    String,
> {
    let vs_ui = library.newFunctionWithName(&NSString::from_str("vs_ui")).ok_or("missing vs_ui")?;
    let ps_ui = library.newFunctionWithName(&NSString::from_str("ps_ui")).ok_or("missing ps_ui")?;
    let vs_quad = library.newFunctionWithName(&NSString::from_str("vs_quad")).ok_or("missing vs_quad")?;
    let ps_blit = library.newFunctionWithName(&NSString::from_str("ps_blit")).ok_or("missing ps_blit")?;
    let ps_checker = library
        .newFunctionWithName(&NSString::from_str("ps_checker"))
        .ok_or("missing ps_checker")?;

    let vd = MTLVertexDescriptor::new();
    unsafe {
        let a0 = vd.attributes().objectAtIndexedSubscript(0);
        a0.setFormat(MTLVertexFormat::Float2);
        a0.setOffset(0);
        a0.setBufferIndex(0);
        let a1 = vd.attributes().objectAtIndexedSubscript(1);
        a1.setFormat(MTLVertexFormat::Float2);
        a1.setOffset(8);
        a1.setBufferIndex(0);
        let a2 = vd.attributes().objectAtIndexedSubscript(2);
        a2.setFormat(MTLVertexFormat::UChar4);
        a2.setOffset(16);
        a2.setBufferIndex(0);
        let l0 = vd.layouts().objectAtIndexedSubscript(0);
        l0.setStride(20);
    }

    let make_pso = |vs: &ProtocolObject<dyn MTLFunction>,
                    fs: &ProtocolObject<dyn MTLFunction>,
                    vdesc: Option<&MTLVertexDescriptor>,
                    blend: bool|
     -> Result<Retained<ProtocolObject<dyn MTLRenderPipelineState>>, String> {
        let desc = MTLRenderPipelineDescriptor::new();
        desc.setVertexFunction(Some(vs));
        desc.setFragmentFunction(Some(fs));
        if let Some(v) = vdesc {
            desc.setVertexDescriptor(Some(v));
        }
        let att = unsafe { desc.colorAttachments().objectAtIndexedSubscript(0) };
        att.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        att.setBlendingEnabled(blend);
        if blend {
            att.setSourceRGBBlendFactor(MTLBlendFactor::One);
            att.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
            att.setSourceAlphaBlendFactor(MTLBlendFactor::One);
            att.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        }
        device
            .newRenderPipelineStateWithDescriptor_error(&desc)
            .map_err(|e| format!("Metal PSO creation failed: {e:?}"))
    };

    Ok((
        make_pso(&vs_ui, &ps_ui, Some(&vd), true)?,
        make_pso(&vs_quad, &ps_blit, None, true)?,
        make_pso(&vs_quad, &ps_checker, None, false)?,
    ))
}
