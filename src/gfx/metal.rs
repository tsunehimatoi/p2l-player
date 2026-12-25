use super::{
    compute_clipped_blit, egui_image_to_rgba_premul, inspector_clear_color, GpuAdapterInfo,
    InspectorFrameParams, RenderFrameParams, RigTextureSetId,
};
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

const FRAME_COUNT: usize = 3;
const INSPECTOR_FRAME_COUNT: usize = 3;
const MAX_CACHED_TILE_TARGETS: usize = 220;
const HARD_MAX_TILE_TARGETS: usize = 240;
const MAX_TILE_GPU_DRAWS_PER_FRAME: usize = 3;

struct UiRingBuf {
    vb: Option<Retained<ProtocolObject<dyn MTLBuffer>>>,
    vb_cap: usize,
    ib: Option<Retained<ProtocolObject<dyn MTLBuffer>>>,
    ib_cap: usize,
}

impl UiRingBuf {
    fn new() -> Self {
        Self {
            vb: None,
            vb_cap: 0,
            ib: None,
            ib_cap: 0,
        }
    }

    fn ensure(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        vb_bytes: usize,
        ib_bytes: usize,
    ) -> bool {
        if vb_bytes > self.vb_cap {
            let cap = vb_bytes.next_power_of_two().max(64 * 1024);
            self.vb = device.newBufferWithLength_options(cap, MTLResourceOptions::StorageModeShared);
            self.vb_cap = if self.vb.is_some() { cap } else { 0 };
        }
        if ib_bytes > self.ib_cap {
            let cap = ib_bytes.next_power_of_two().max(32 * 1024);
            self.ib = device.newBufferWithLength_options(cap, MTLResourceOptions::StorageModeShared);
            self.ib_cap = if self.ib.is_some() { cap } else { 0 };
        }
        self.vb.is_some() && self.ib.is_some()
    }
}

struct CachedMetalTile {
    target: *mut GpuRenderTarget,
    native_tex: u64,
    rendered_w: u32,
    rendered_h: u32,
    rendered_pose_gen: u64,
    u_max: f32,
    v_max: f32,
    last_used_frame: u64,
}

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

fn list_metal_devices() -> Vec<Retained<ProtocolObject<dyn MTLDevice>>> {
    extern "C" {
        fn MTLCopyAllDevices() -> *mut objc2::runtime::AnyObject;
    }
    let mut devices = Vec::new();
    unsafe {
        let arr = MTLCopyAllDevices();
        if !arr.is_null() {
            let count: usize = objc2::msg_send![arr, count];
            for i in 0..count {
                let dev: Option<Retained<ProtocolObject<dyn MTLDevice>>> =
                    objc2::msg_send![arr, objectAtIndex: i];
                if let Some(d) = dev {
                    devices.push(d);
                }
            }
            let _: () = objc2::msg_send![arr, release];
        }
    }
    if devices.is_empty() {
        if let Some(d) = MTLCreateSystemDefaultDevice() {
            devices.push(d);
        }
    }
    // Prefer discrete / non-low-power GPUs and largest working set first.
    devices.sort_by(|a, b| {
        let a_lp: bool = unsafe { objc2::msg_send![&**a, isLowPower] };
        let b_lp: bool = unsafe { objc2::msg_send![&**b, isLowPower] };
        let a_vram: u64 = unsafe { objc2::msg_send![&**a, recommendedMaxWorkingSetSize] };
        let b_vram: u64 = unsafe { objc2::msg_send![&**b, recommendedMaxWorkingSetSize] };
        a_lp.cmp(&b_lp).then_with(|| b_vram.cmp(&a_vram))
    });
    devices
}

pub fn enumerate_metal_adapters() -> Vec<GpuAdapterInfo> {
    list_metal_devices()
        .into_iter()
        .map(|dev| {
            let luid: u64 = unsafe { objc2::msg_send![&*dev, registryID] };
            let vram_bytes: u64 =
                unsafe { objc2::msg_send![&*dev, recommendedMaxWorkingSetSize] };
            let name = dev.name().to_string();
            GpuAdapterInfo {
                luid,
                name,
                vram_mb: vram_bytes / (1024 * 1024),
                is_software: false,
            }
        })
        .collect()
}

impl MetalCore {
    #[allow(dead_code)]
    pub fn new() -> Result<Self, String> {
        Self::new_with_gpu(None)
    }

    pub fn new_with_gpu(preferred_gpu_luid: Option<u64>) -> Result<Self, String> {
        let t_dev = std::time::Instant::now();
        let devices = list_metal_devices();
        let device = if let Some(target_luid) = preferred_gpu_luid {
            devices
                .iter()
                .find(|d| {
                    let id: u64 = unsafe { objc2::msg_send![&***d, registryID] };
                    id == target_luid
                })
                .cloned()
                .or_else(|| devices.into_iter().next())
        } else {
            devices.into_iter().next()
        }
        .or_else(MTLCreateSystemDefaultDevice)
        .ok_or_else(|| "No Metal GPU device available".to_string())?;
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

struct MetalInspectorSurface {
    layer: Retained<CAMetalLayer>,
    egui_textures: HashMap<egui::TextureId, EguiTex>,
    ui_rings: [UiRingBuf; INSPECTOR_FRAME_COUNT],
    ui_ring_idx: usize,
    width: u32,
    height: u32,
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
    tile_cache: HashMap<RigTextureSetId, CachedMetalTile>,
    free_tile_pool: Vec<CachedMetalTile>,
    render_frame_seq: u64,
    texture_sets: HashMap<RigTextureSetId, Vec<u32>>,
    next_tex_set_id: u64,
    egui_textures: HashMap<egui::TextureId, EguiTex>,
    ui_rings: [UiRingBuf; FRAME_COUNT],
    ui_ring_idx: usize,
    inspector: Option<MetalInspectorSurface>,

    width: u32,
    height: u32,
    adapter_label: String,
    vsync_enabled: bool,
    fast_exit: bool,
}

impl MetalRenderer {
    pub fn from_core(core: MetalCore, window: &Window, width: u32, height: u32) -> Result<Self, String> {
        let t_layer = std::time::Instant::now();
        let w = width.max(1);
        let h = height.max(1);

        let attach_res: Result<Retained<CAMetalLayer>, String> = (|| {
            let layer = CAMetalLayer::new();
            layer.setDevice(Some(&core.device));
            layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
            layer.setOpaque(false);
            layer.setFramebufferOnly(true);
            // Unlock tear-free >240 FPS + triple buffering on macOS CAMetalLayer.
            unsafe {
                let _: () = objc2::msg_send![&*layer, setDisplaySyncEnabled: false];
                let _: () = objc2::msg_send![&*layer, setMaximumDrawableCount: FRAME_COUNT];
            }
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
            Ok(layer)
        })();
        let layer = match attach_res {
            Ok(l) => l,
            Err(e) => {
                unsafe {
                    if !core.p2l_target.is_null() {
                        ffi::p2l_gpu_target_destroy(core.p2l_gpu, core.p2l_target);
                    }
                    if !core.p2l_gpu.is_null() {
                        ffi::p2l_gpu_destroy(core.p2l_gpu);
                    }
                }
                return Err(e);
            }
        };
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
            tile_cache: HashMap::new(),
            free_tile_pool: Vec::new(),
            render_frame_seq: 0,
            texture_sets: HashMap::new(),
            next_tex_set_id: 1,
            egui_textures: HashMap::new(),
            ui_rings: [UiRingBuf::new(), UiRingBuf::new(), UiRingBuf::new()],
            ui_ring_idx: 0,
            inspector: None,
            width: w,
            height: h,
            adapter_label: core.adapter_label,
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
        self.layer
            .setDrawableSize(CGSize::new(self.width as f64, self.height as f64));
    }

    pub fn upload_rig_texture_set(&mut self, pages: &[Option<DecodedPage>]) -> RigTextureSetId {
        let mut tids = Vec::with_capacity(pages.len());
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
                        p2l_runtime::gpu::FILTER_ANISO_4X,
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
            if !slot.target.is_null() {
                unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, slot.target) };
            }
        }
        for slot in self.free_tile_pool.drain(..) {
            if !slot.target.is_null() {
                unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, slot.target) };
            }
        }
    }

    fn acquire_tile_slot(&mut self, key: RigTextureSetId, cur_frame: u64, min_cap: usize) -> Option<&mut CachedMetalTile> {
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
                let target = unsafe { ffi::p2l_gpu_target_create(self.p2l_gpu) };
                if target.is_null() {
                    return None;
                }
                CachedMetalTile {
                    target,
                    native_tex: 0,
                    rendered_w: 0,
                    rendered_h: 0,
                    rendered_pose_gen: 0,
                    u_max: 1.0,
                    v_max: 1.0,
                    last_used_frame: cur_frame,
                }
            }
        } else {
            let target = unsafe { ffi::p2l_gpu_target_create(self.p2l_gpu) };
            if target.is_null() {
                return None;
            }
            CachedMetalTile {
                target,
                native_tex: 0,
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

    fn sync_egui_textures(&mut self, delta: &egui::TexturesDelta) {
        sync_egui_textures_into(&self.device, &mut self.egui_textures, delta);
    }

    pub fn render(&mut self, params: RenderFrameParams<'_>) -> Result<bool, String> {
        if params.vsync != self.vsync_enabled {
            unsafe {
                let _: () = objc2::msg_send![&*self.layer, setDisplaySyncEnabled: params.vsync];
            }
            self.vsync_enabled = params.vsync;
        }
        let w = params.width.max(1);
        let h = params.height.max(1);
        if w != self.width || h != self.height {
            self.resize(w, h);
        }

        self.sync_egui_textures(params.egui_textures_delta);

        // 1. Render dirty/new rig(s) via p2l_gpu into persistent cached zero-copy Metal targets.
        struct BlitJob {
            native_tex: u64,
            viewport: [f32; 4],
            uv_params: [f32; 4],
        }
        let mut blit_jobs: Vec<BlitJob> = Vec::with_capacity(params.rig_draws.len());
        let mut has_pending_tile_rerender = false;
        let is_single_fullscreen = params.rig_draws.len() == 1
            && params.rig_draws[0].dst_rect[0] == 0.0
            && params.rig_draws[0].dst_rect[1] == 0.0
            && (params.rig_draws[0].dst_rect[2] - self.width as f32).abs() < 0.5
            && (params.rig_draws[0].dst_rect[3] - self.height as f32).abs() < 0.5;

        if is_single_fullscreen {
            let item = &params.rig_draws[0];
            let pages = self
                .texture_sets
                .get(&item.texture_set)
                .map_or(&[][..], |v| v.as_slice());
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
                    item.msaa_samples.max(1),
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
                        item.rig.raw(),
                        pages.as_ptr(),
                        pages.len() as u32,
                        self.width,
                        self.height,
                        item.draw_scale,
                        item.draw_offset_x,
                        item.draw_offset_y,
                    )
                };
                if drawn {
                    let u_max = self.width as f32 / cap_w as f32;
                    let v_max = self.height as f32 / cap_h as f32;
                    if let Some((viewport, uv_params)) = compute_clipped_blit(
                        item.dst_rect,
                        item.clip_rect,
                        self.width,
                        self.height,
                        u_max,
                        v_max,
                    ) {
                        blit_jobs.push(BlitJob {
                            native_tex,
                            viewport,
                            uv_params,
                        });
                    }
                }
            }
        } else if !params.rig_draws.is_empty() {
            self.render_frame_seq = self.render_frame_seq.wrapping_add(1);
            let cur_frame = self.render_frame_seq;
            let min_cap = params.rig_draws.len() + 16;
            for item in params.rig_draws {
                if let Some(slot) = self.tile_cache.get_mut(&item.texture_set) {
                    slot.last_used_frame = cur_frame;
                }
            }
            let mut gpu_draws = 0usize;
            for item in params.rig_draws {
                let tw = item.dst_rect[2].round().max(1.0) as u32;
                let th = item.dst_rect[3].round().max(1.0) as u32;
                let (needs_first, needs_update) = match self.tile_cache.get(&item.texture_set) {
                    None => (true, true),
                    Some(s) if s.rendered_pose_gen == 0 || s.native_tex == 0 => (true, true),
                    Some(s) => (
                        false,
                        s.rendered_pose_gen != item.pose_gen
                            || s.rendered_w != tw
                            || s.rendered_h != th,
                    ),
                };
                let do_draw = if needs_update && gpu_draws < MAX_TILE_GPU_DRAWS_PER_FRAME {
                    true
                } else {
                    if needs_update {
                        has_pending_tile_rerender = true;
                    }
                    false
                };
                if do_draw {
                    let Some(slot_ref) = self.acquire_tile_slot(item.texture_set, cur_frame, min_cap) else {
                        continue;
                    };
                    let target = slot_ref.target;
                    let pages = self
                        .texture_sets
                        .get(&item.texture_set)
                        .map_or(&[][..], |v| v.as_slice());
                    let mut native_tex = 0u64;
                    let mut cap_w = 0u32;
                    let mut cap_h = 0u32;
                    let mut fmt = 0i32;
                    let ok = unsafe {
                        ffi::p2l_gpu_target_ensure(
                            self.p2l_gpu,
                            target,
                            tw,
                            th,
                            item.msaa_samples.max(1),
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
                        if drawn {
                            gpu_draws += 1;
                            if let Some(slot) = self.tile_cache.get_mut(&item.texture_set) {
                                slot.native_tex = native_tex;
                                slot.rendered_w = tw;
                                slot.rendered_h = th;
                                slot.rendered_pose_gen = item.pose_gen;
                                slot.u_max = tw as f32 / cap_w as f32;
                                slot.v_max = th as f32 / cap_h as f32;
                            }
                        }
                    }
                } else if needs_first {
                    continue;
                }

                if let Some(slot) = self.tile_cache.get(&item.texture_set) {
                    if slot.native_tex != 0 && slot.rendered_pose_gen != 0 {
                        if let Some((viewport, uv_params)) = compute_clipped_blit(
                            item.dst_rect,
                            item.clip_rect,
                            self.width,
                            self.height,
                            slot.u_max,
                            slot.v_max,
                        ) {
                            blit_jobs.push(BlitJob {
                                native_tex: slot.native_tex,
                                viewport,
                                uv_params,
                            });
                        }
                    }
                }
            }
        }

        // 2. Acquire next transparent CAMetalDrawable & encode composite + egui pass.
        let Some(drawable) = self.layer.nextDrawable() else {
            return Ok(has_pending_tile_rerender);
        };
        let Some(cmd_buf) = self.queue.commandBuffer() else {
            return Ok(has_pending_tile_rerender);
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
            return Ok(has_pending_tile_rerender);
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

        if !blit_jobs.is_empty() {
            enc.setRenderPipelineState(&self.pso_blit);
            unsafe {
                enc.setFragmentSamplerState_atIndex(Some(&self.sampler), 0);
            }
            for job in &blit_jobs {
                enc.setViewport(MTLViewport {
                    originX: job.viewport[0] as f64,
                    originY: job.viewport[1] as f64,
                    width: job.viewport[2] as f64,
                    height: job.viewport[3] as f64,
                    znear: 0.0,
                    zfar: 1.0,
                });
                let tex_ref: &ProtocolObject<dyn MTLTexture> =
                    unsafe { &*(job.native_tex as *const ProtocolObject<dyn MTLTexture>) };
                unsafe {
                    enc.setFragmentBytes_length_atIndex(
                        NonNull::new_unchecked(job.uv_params.as_ptr() as *mut c_void),
                        16,
                        0,
                    );
                    enc.setFragmentTexture_atIndex(Some(tex_ref), 0);
                    enc.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
                }
            }
            enc.setViewport(MTLViewport {
                originX: 0.0,
                originY: 0.0,
                width: self.width as f64,
                height: self.height as f64,
                znear: 0.0,
                zfar: 1.0,
            });
        }

        if !params.egui_primitives.is_empty() {
            let mut total_verts = 0usize;
            let mut total_indices = 0usize;
            for prim in params.egui_primitives {
                if let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive {
                    total_verts += mesh.vertices.len();
                    total_indices += mesh.indices.len();
                }
            }
            let vb_bytes = total_verts * std::mem::size_of::<UiVertex>();
            let ib_bytes = total_indices * std::mem::size_of::<u32>();
            let ring_idx = self.ui_ring_idx;
            self.ui_ring_idx = (self.ui_ring_idx + 1) % FRAME_COUNT;

            if total_verts > 0
                && total_indices > 0
                && self.ui_rings[ring_idx].ensure(&self.device, vb_bytes, ib_bytes)
            {
                let vb = self.ui_rings[ring_idx].vb.as_ref().unwrap().clone();
                let ib = self.ui_rings[ring_idx].ib.as_ref().unwrap().clone();
                let v_base = vb.contents().as_ptr() as *mut UiVertex;
                let i_base = ib.contents().as_ptr() as *mut u32;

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

                let mut v_cursor = 0usize;
                let mut i_cursor = 0usize;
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
                    let min_x = (prim.clip_rect.min.x * params.pixels_per_point)
                        .floor()
                        .clamp(0.0, self.width as f32) as usize;
                    let min_y = (prim.clip_rect.min.y * params.pixels_per_point)
                        .floor()
                        .clamp(0.0, self.height as f32) as usize;
                    let max_x = (prim.clip_rect.max.x * params.pixels_per_point)
                        .ceil()
                        .clamp(0.0, self.width as f32) as usize;
                    let max_y = (prim.clip_rect.max.y * params.pixels_per_point)
                        .ceil()
                        .clamp(0.0, self.height as f32) as usize;
                    if max_x <= min_x || max_y <= min_y {
                        continue;
                    }
                    let v_off_bytes = v_cursor * std::mem::size_of::<UiVertex>();
                    let i_off_bytes = i_cursor * std::mem::size_of::<u32>();
                    unsafe {
                        for (k, v) in mesh.vertices.iter().enumerate() {
                            v_base.add(v_cursor + k).write(UiVertex {
                                pos: [v.pos.x, v.pos.y],
                                uv: [v.uv.x, v.uv.y],
                                color: v.color.to_array(),
                            });
                        }
                        ptr::copy_nonoverlapping(
                            mesh.indices.as_ptr(),
                            i_base.add(i_cursor),
                            mesh.indices.len(),
                        );
                    }
                    enc.setScissorRect(MTLScissorRect {
                        x: min_x,
                        y: min_y,
                        width: max_x - min_x,
                        height: max_y - min_y,
                    });
                    unsafe {
                        enc.setVertexBuffer_offset_atIndex(Some(&vb), v_off_bytes, 0);
                        enc.setFragmentTexture_atIndex(Some(&tex.texture), 0);
                        enc.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset(
                            MTLPrimitiveType::Triangle,
                            mesh.indices.len(),
                            MTLIndexType::UInt32,
                            &ib,
                            i_off_bytes,
                        );
                    }
                    v_cursor += mesh.vertices.len();
                    i_cursor += mesh.indices.len();
                }
            }
        }

        enc.endEncoding();
        cmd_buf.presentDrawable(ProtocolObject::from_ref(&*drawable));
        cmd_buf.commit();
        Ok(has_pending_tile_rerender)
    }

    pub fn attach_inspector_window(
        &mut self,
        window: &Window,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        self.detach_inspector_window();
        let w = width.max(1);
        let h = height.max(1);
        let layer = CAMetalLayer::new();
        layer.setDevice(Some(&self.device));
        layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        layer.setOpaque(true);
        layer.setFramebufferOnly(true);
        unsafe {
            let _: () = objc2::msg_send![&*layer, setDisplaySyncEnabled: false];
            let _: () = objc2::msg_send![&*layer, setMaximumDrawableCount: INSPECTOR_FRAME_COUNT];
        }
        layer.setDrawableSize(CGSize::new(w as f64, h as f64));

        let wh = window
            .window_handle()
            .map_err(|e| format!("inspector window_handle failed: {e}"))?;
        let RawWindowHandle::AppKit(appkit) = wh.as_raw() else {
            return Err("Expected AppKit window handle for inspector".to_string());
        };
        unsafe {
            let ns_view: &NSView = &*(appkit.ns_view.as_ptr() as *const NSView);
            ns_view.setWantsLayer(true);
            ns_view.setLayer(Some(&layer));
        }

        self.inspector = Some(MetalInspectorSurface {
            layer,
            egui_textures: HashMap::new(),
            ui_rings: [UiRingBuf::new(), UiRingBuf::new(), UiRingBuf::new()],
            ui_ring_idx: 0,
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
        if let Some(insp) = self.inspector.as_mut() {
            if insp.width == width && insp.height == height {
                return;
            }
            insp.width = width;
            insp.height = height;
            insp.layer
                .setDrawableSize(CGSize::new(width as f64, height as f64));
        }
    }

    pub fn render_inspector(&mut self, params: InspectorFrameParams<'_>) -> Result<(), String> {
        if params.width == 0 || params.height == 0 {
            return Ok(());
        }
        let Some(insp) = self.inspector.as_mut() else {
            return Ok(());
        };
        if insp.width != params.width || insp.height != params.height {
            insp.width = params.width;
            insp.height = params.height;
            insp.layer
                .setDrawableSize(CGSize::new(params.width as f64, params.height as f64));
        }

        sync_egui_textures_into(
            &self.device,
            &mut insp.egui_textures,
            params.egui_textures_delta,
        );

        let Some(drawable) = insp.layer.nextDrawable() else {
            return Ok(());
        };
        let Some(cmd_buf) = self.queue.commandBuffer() else {
            return Ok(());
        };

        let c = inspector_clear_color(params.dark_theme);
        let clear = MTLClearColor {
            red: c[0] as f64,
            green: c[1] as f64,
            blue: c[2] as f64,
            alpha: 1.0,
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
            width: insp.width as f64,
            height: insp.height as f64,
            znear: 0.0,
            zfar: 1.0,
        });

        if !params.egui_primitives.is_empty() {
            let mut total_verts = 0usize;
            let mut total_indices = 0usize;
            for prim in params.egui_primitives {
                if let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive {
                    total_verts += mesh.vertices.len();
                    total_indices += mesh.indices.len();
                }
            }
            let vb_bytes = total_verts * std::mem::size_of::<UiVertex>();
            let ib_bytes = total_indices * std::mem::size_of::<u32>();
            let ring_idx = insp.ui_ring_idx;
            insp.ui_ring_idx = (insp.ui_ring_idx + 1) % INSPECTOR_FRAME_COUNT;

            if total_verts > 0
                && total_indices > 0
                && insp.ui_rings[ring_idx].ensure(&self.device, vb_bytes, ib_bytes)
            {
                let vb = insp.ui_rings[ring_idx].vb.as_ref().unwrap().clone();
                let ib = insp.ui_rings[ring_idx].ib.as_ref().unwrap().clone();
                let v_base = vb.contents().as_ptr() as *mut UiVertex;
                let i_base = ib.contents().as_ptr() as *mut u32;

                let screen_w_pts = insp.width as f32 / params.pixels_per_point.max(0.5);
                let screen_h_pts = insp.height as f32 / params.pixels_per_point.max(0.5);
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

                let mut v_cursor = 0usize;
                let mut i_cursor = 0usize;
                for prim in params.egui_primitives {
                    let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive else {
                        continue;
                    };
                    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                        continue;
                    }
                    let Some(tex) = insp.egui_textures.get(&mesh.texture_id) else {
                        continue;
                    };
                    let min_x = (prim.clip_rect.min.x * params.pixels_per_point)
                        .floor()
                        .clamp(0.0, insp.width as f32) as usize;
                    let min_y = (prim.clip_rect.min.y * params.pixels_per_point)
                        .floor()
                        .clamp(0.0, insp.height as f32) as usize;
                    let max_x = (prim.clip_rect.max.x * params.pixels_per_point)
                        .ceil()
                        .clamp(0.0, insp.width as f32) as usize;
                    let max_y = (prim.clip_rect.max.y * params.pixels_per_point)
                        .ceil()
                        .clamp(0.0, insp.height as f32) as usize;
                    if max_x <= min_x || max_y <= min_y {
                        continue;
                    }
                    let v_off_bytes = v_cursor * std::mem::size_of::<UiVertex>();
                    let i_off_bytes = i_cursor * std::mem::size_of::<u32>();
                    unsafe {
                        for (k, v) in mesh.vertices.iter().enumerate() {
                            v_base.add(v_cursor + k).write(UiVertex {
                                pos: [v.pos.x, v.pos.y],
                                uv: [v.uv.x, v.uv.y],
                                color: v.color.to_array(),
                            });
                        }
                        ptr::copy_nonoverlapping(
                            mesh.indices.as_ptr(),
                            i_base.add(i_cursor),
                            mesh.indices.len(),
                        );
                    }
                    enc.setScissorRect(MTLScissorRect {
                        x: min_x,
                        y: min_y,
                        width: max_x - min_x,
                        height: max_y - min_y,
                    });
                    unsafe {
                        enc.setVertexBuffer_offset_atIndex(Some(&vb), v_off_bytes, 0);
                        enc.setFragmentTexture_atIndex(Some(&tex.texture), 0);
                        enc.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset(
                            MTLPrimitiveType::Triangle,
                            mesh.indices.len(),
                            MTLIndexType::UInt32,
                            &ib,
                            i_off_bytes,
                        );
                    }
                    v_cursor += mesh.vertices.len();
                    i_cursor += mesh.indices.len();
                }
            }
        }

        enc.endEncoding();
        cmd_buf.presentDrawable(ProtocolObject::from_ref(&*drawable));
        cmd_buf.commit();
        Ok(())
    }

    pub fn detach_inspector_window(&mut self) {
        self.inspector = None;
    }

    pub fn prepare_fast_exit(&mut self) {
        self.fast_exit = true;
    }
}

impl Drop for MetalRenderer {
    fn drop(&mut self) {
        if self.fast_exit {
            self.inspector = None;
            self.p2l_target = ptr::null_mut();
            self.p2l_gpu = ptr::null_mut();
            return;
        }
        self.detach_inspector_window();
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
    }
}

fn sync_egui_textures_into(
    device: &ProtocolObject<dyn MTLDevice>,
    egui_textures: &mut HashMap<egui::TextureId, EguiTex>,
    delta: &egui::TexturesDelta,
) {
    for (id, img_delta) in &delta.set {
        let (pw, ph, rgba) = egui_image_to_rgba_premul(&img_delta.image);
        if pw == 0 || ph == 0 {
            continue;
        }
        if let (Some([ox, oy]), Some(existing)) = (img_delta.pos, egui_textures.get_mut(id)) {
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
        let Some(texture) = device.newTextureWithDescriptor(&desc) else {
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
        egui_textures.insert(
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
        egui_textures.remove(id);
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
