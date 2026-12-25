use super::{
    compute_clipped_blit, egui_image_to_rgba_premul, inspector_clear_color, InspectorFrameParams,
    RenderFrameParams, RigTextureSetId,
};
use crate::player::BackgroundMode;
use crate::textures::DecodedPage;
use p2l_runtime::ffi;
use p2l_runtime::gpu::{GpuDevice, GpuRenderTarget};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::ffi::{c_char, CStr};
use std::mem::{size_of, ManuallyDrop};
use std::ptr;
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
#[cfg(not(p2l_player_precompiled_shaders))]
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
#[cfg(not(p2l_player_precompiled_shaders))]
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP,
    D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows_core::{Interface, PCSTR};
use winit::window::Window;

const FRAME_COUNT: u32 = 3;
const INSPECTOR_FRAME_COUNT: u32 = 3;
const MAX_CACHED_TILE_TARGETS: usize = 220;
const HARD_MAX_TILE_TARGETS: usize = 240;
const MAX_TILE_GPU_DRAWS_PER_FRAME: usize = 3;

struct CachedD3d11Tile {
    target: *mut GpuRenderTarget,
    cached_tex_ptr: u64,
    /// Owned texture for Vulkan/Software readback modes (`None` in zero-copy D3D11 mode).
    owned_tex: Option<ID3D11Texture2D>,
    owned_size: (u32, u32),
    srv: Option<ID3D11ShaderResourceView>,
    rendered_w: u32,
    rendered_h: u32,
    rendered_pose_gen: u64,
    u_max: f32,
    v_max: f32,
    last_used_frame: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum D3d11HostMode {
    /// Zero-copy same-device `p2l_gpu_create_d3d11(device, context)`.
    D3d11ZeroCopy,
    /// Hardware Vulkan rig rendering via `p2l_gpu_create_vulkan` presented onto DirectComposition.
    Vulkan,
    /// CPU reference rendering via `p2l_gpu_create_software` presented onto DirectComposition.
    Software,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UiVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [u8; 4],
}

struct EguiTex {
    texture: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
}

struct Pipelines {
    vs_ui: ID3D11VertexShader,
    ps_ui: ID3D11PixelShader,
    vs_quad: ID3D11VertexShader,
    ps_blit: ID3D11PixelShader,
    ps_checker: ID3D11PixelShader,
    ui_layout: ID3D11InputLayout,
    cb_params: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    blend_premul: ID3D11BlendState,
    blend_opaque: ID3D11BlendState,
}

/// Window-independent Direct3D 11 host device, precompiled shaders, DirectComposition device,
/// and `p2l_gpu` context created on a background thread during cold startup.
pub struct D3d11Core {
    mode: D3d11HostMode,
    factory: IDXGIFactory2,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    dcomp_device: IDCompositionDevice,
    dcomp_visual: IDCompositionVisual,
    pipes: Pipelines,
    p2l_gpu: *mut GpuDevice,
    p2l_target: *mut GpuRenderTarget,
    adapter_label: String,
}

// Safety: `D3d11Core` is created exclusively on one worker thread and transferred once to the main
// render thread before swapchain attachment or rendering.
unsafe impl Send for D3d11Core {}

impl D3d11Core {
    #[allow(dead_code)]
    pub fn new(mode: D3d11HostMode) -> Result<Self, String> {
        Self::new_with_gpu(mode, None)
    }

    pub fn new_with_gpu(
        mode: D3d11HostMode,
        preferred_gpu_luid: Option<u64>,
    ) -> Result<Self, String> {
        let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }
            .map_err(|e| format!("CreateDXGIFactory2 failed: {e}"))?;

        let t_dev = std::time::Instant::now();
        let (device, context, host_adapter) = create_d3d11_device(&factory, preferred_gpu_luid)?;
        crate::prof::span_ms("d3d11:create_device", t_dev);

        let dcomp_device: IDCompositionDevice = unsafe {
            let dxgi_dev: Option<IDXGIDevice> = device.cast().ok();
            match dxgi_dev {
                Some(ref d) => DCompositionCreateDevice(d).or_else(|_| DCompositionCreateDevice(None)),
                None => DCompositionCreateDevice(None),
            }
        }
        .map_err(|e| format!("DCompositionCreateDevice failed: {e}"))?;
        let dcomp_visual = unsafe { dcomp_device.CreateVisual() }
            .map_err(|e| format!("CreateVisual failed: {e}"))?;

        let t_pipe = std::time::Instant::now();
        let pipes = create_pipelines(&device)?;
        crate::prof::span_ms("d3d11:host_pipelines", t_pipe);

        let t_p2l = std::time::Instant::now();
        let mut err_buf = vec![0u8; 256];
        let (p2l_gpu, prefix) = match mode {
            D3d11HostMode::D3d11ZeroCopy => {
                let gpu = unsafe {
                    ffi::p2l_gpu_create_d3d11(
                        device.as_raw() as u64,
                        context.as_raw() as u64,
                        err_buf.as_mut_ptr() as *mut c_char,
                        err_buf.len(),
                    )
                };
                if gpu.is_null() {
                    let msg = c_buf_to_string(&err_buf);
                    return Err(format!("p2l_gpu_create_d3d11 failed: {msg}"));
                }
                (gpu, "D3D11")
            }
            D3d11HostMode::Vulkan => {
                let gpu = unsafe {
                    ffi::p2l_gpu_create_vulkan(
                        ptr::null(),
                        err_buf.as_mut_ptr() as *mut c_char,
                        err_buf.len(),
                    )
                };
                if gpu.is_null() {
                    let msg = c_buf_to_string(&err_buf);
                    return Err(format!("p2l_gpu_create_vulkan failed: {msg}"));
                }
                (gpu, "Vulkan")
            }
            D3d11HostMode::Software => {
                let gpu = unsafe { ffi::p2l_gpu_create_software() };
                if gpu.is_null() {
                    return Err("p2l_gpu_create_software failed".to_string());
                }
                (gpu, "Software")
            }
        };
        crate::prof::span_ms("d3d11:p2l_gpu_create", t_p2l);

        let p2l_target = unsafe { ffi::p2l_gpu_target_create(p2l_gpu) };
        if p2l_target.is_null() {
            unsafe { ffi::p2l_gpu_destroy(p2l_gpu) };
            return Err("p2l_gpu_target_create failed".to_string());
        }

        let gpu_label = unsafe {
            let p = ffi::p2l_gpu_adapter_name(p2l_gpu);
            if p.is_null() {
                host_adapter
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        };

        crate::prof::mark("d3d11:core_ready");
        Ok(Self {
            mode,
            factory,
            device,
            context,
            dcomp_device,
            dcomp_visual,
            pipes,
            p2l_gpu,
            p2l_target,
            adapter_label: format!("{prefix} · {gpu_label}"),
        })
    }
}

struct D3d11InspectorSurface {
    swap_chain: IDXGISwapChain1,
    backbuffer_rtv: Option<ID3D11RenderTargetView>,
    egui_textures: HashMap<egui::TextureId, EguiTex>,
    width: u32,
    height: u32,
}

pub struct D3d11Renderer {
    mode: D3d11HostMode,
    factory: IDXGIFactory2,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    _dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    backbuffer_rtv: Option<ID3D11RenderTargetView>,

    pipes: Pipelines,
    ui_vb: Option<ID3D11Buffer>,
    ui_vb_cap: usize,
    ui_ib: Option<ID3D11Buffer>,
    ui_ib_cap: usize,

    // p2l-runtime GPU backend (zero-copy D3D11, standalone Vulkan, or CPU software)
    p2l_gpu: *mut GpuDevice,
    p2l_target: *mut GpuRenderTarget,
    p2l_grid_target: *mut GpuRenderTarget,
    tile_cache: HashMap<RigTextureSetId, CachedD3d11Tile>,
    free_tile_pool: Vec<CachedD3d11Tile>,
    render_frame_seq: u64,
    texture_sets: HashMap<RigTextureSetId, Vec<u32>>,
    next_tex_set_id: u64,

    // Zero-copy cached SRV for D3D11 single target
    cached_rig_tex_ptr: u64,
    cached_rig_srv: Option<ID3D11ShaderResourceView>,

    // Blit staging texture for readback modes (Vulkan / Software on Windows)
    cpu_rig_tex: Option<ID3D11Texture2D>,
    cpu_rig_srv: Option<ID3D11ShaderResourceView>,
    cpu_rig_size: (u32, u32),
    cpu_rig_pixels: Vec<u8>,

    // egui texture atlas
    egui_textures: HashMap<egui::TextureId, EguiTex>,

    // Optional lightweight secondary OS inspector window sharing device/context/UI shaders.
    inspector: Option<D3d11InspectorSurface>,

    width: u32,
    height: u32,
    adapter_label: String,
    first_present_done: bool,
    fast_exit: bool,
}

impl D3d11Renderer {
    pub fn from_core(
        core: D3d11Core,
        window: &Window,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let t_sc = std::time::Instant::now();
        let hwnd = match extract_hwnd(window) {
            Ok(h) => h,
            Err(e) => {
                destroy_p2l_handles(core.p2l_gpu, core.p2l_target);
                return Err(e);
            }
        };
        let w = width.max(1);
        let h = height.max(1);

        // DirectComposition swap chain with premultiplied alpha for identical transparent desktop
        // support as `D3d12Renderer`.
        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: FRAME_COUNT,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };
        let attach_res: Result<(IDXGISwapChain1, IDCompositionTarget, ID3D11RenderTargetView), String> = (|| {
            let swap_chain: IDXGISwapChain1 = unsafe {
                core.factory
                    .CreateSwapChainForComposition(&core.device, &sc_desc, None)
            }
            .map_err(|e| format!("D3D11 CreateSwapChainForComposition failed: {e}"))?;

            let dcomp_target = unsafe { core.dcomp_device.CreateTargetForHwnd(hwnd, true) }
                .map_err(|e| format!("CreateTargetForHwnd failed: {e}"))?;
            unsafe {
                core.dcomp_visual
                    .SetContent(&swap_chain)
                    .map_err(|e| format!("SetContent failed: {e}"))?;
                dcomp_target
                    .SetRoot(&core.dcomp_visual)
                    .map_err(|e| format!("SetRoot failed: {e}"))?;
                core.dcomp_device
                    .Commit()
                    .map_err(|e| format!("DComp Commit failed: {e}"))?;
            }

            let backbuffer_rtv = create_backbuffer_rtv(&core.device, &swap_chain)?;
            Ok((swap_chain, dcomp_target, backbuffer_rtv))
        })();
        let (swap_chain, dcomp_target, backbuffer_rtv) = match attach_res {
            Ok(v) => v,
            Err(e) => {
                destroy_p2l_handles(core.p2l_gpu, core.p2l_target);
                return Err(e);
            }
        };
        crate::prof::span_ms("d3d11:swapchain_attach", t_sc);

        Ok(Self {
            mode: core.mode,
            factory: core.factory,
            device: core.device,
            context: core.context,
            swap_chain,
            _dcomp_device: core.dcomp_device,
            _dcomp_target: dcomp_target,
            _dcomp_visual: core.dcomp_visual,
            backbuffer_rtv: Some(backbuffer_rtv),
            pipes: core.pipes,
            ui_vb: None,
            ui_vb_cap: 0,
            ui_ib: None,
            ui_ib_cap: 0,
            p2l_gpu: core.p2l_gpu,
            p2l_target: core.p2l_target,
            p2l_grid_target: ptr::null_mut(),
            tile_cache: HashMap::new(),
            free_tile_pool: Vec::new(),
            render_frame_seq: 0,
            texture_sets: HashMap::new(),
            next_tex_set_id: 1,
            cached_rig_tex_ptr: 0,
            cached_rig_srv: None,
            cpu_rig_tex: None,
            cpu_rig_srv: None,
            cpu_rig_size: (0, 0),
            cpu_rig_pixels: Vec::new(),
            egui_textures: HashMap::new(),
            inspector: None,
            width: w,
            height: h,
            adapter_label: core.adapter_label,
            first_present_done: false,
            fast_exit: false,
        })
    }

    pub fn backend_name(&self) -> String {
        self.adapter_label.clone()
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w == self.width && h == self.height {
            return;
        }
        unsafe {
            self.context.OMSetRenderTargets(None, None);
        }
        self.backbuffer_rtv = None;
        unsafe {
            self.context.Flush();
        }
        let ok = unsafe {
            self.swap_chain.ResizeBuffers(
                FRAME_COUNT,
                w,
                h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )
        };
        if ok.is_ok() {
            if let Ok(rtv) = create_backbuffer_rtv(&self.device, &self.swap_chain) {
                self.backbuffer_rtv = Some(rtv);
                self.width = w;
                self.height = h;
                let _ = unsafe { self._dcomp_device.Commit() };
            }
        }
    }

    pub fn upload_rig_texture_set(&mut self, pages: &[Option<DecodedPage>]) -> RigTextureSetId {
        let mut tids = Vec::with_capacity(pages.len());
        let (mipmaps, filtering) = match self.mode {
            D3d11HostMode::D3d11ZeroCopy | D3d11HostMode::Vulkan => {
                (true, p2l_runtime::gpu::FILTER_ANISO_4X)
            }
            D3d11HostMode::Software => (false, p2l_runtime::gpu::FILTER_BILINEAR),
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
        for (_, mut slot) in self.tile_cache.drain() {
            slot.srv = None;
            if !slot.target.is_null() {
                unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, slot.target) };
            }
        }
        for mut slot in self.free_tile_pool.drain(..) {
            slot.srv = None;
            if !slot.target.is_null() {
                unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, slot.target) };
            }
        }
        if !self.p2l_grid_target.is_null() {
            unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, self.p2l_grid_target) };
            self.p2l_grid_target = ptr::null_mut();
        }
    }

    fn acquire_tile_slot(&mut self, key: RigTextureSetId, cur_frame: u64, min_cap: usize) -> Option<&mut CachedD3d11Tile> {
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
                let target = if self.mode == D3d11HostMode::D3d11ZeroCopy {
                    let t = unsafe { ffi::p2l_gpu_target_create(self.p2l_gpu) };
                    if t.is_null() {
                        return None;
                    }
                    t
                } else {
                    ptr::null_mut()
                };
                CachedD3d11Tile {
                    target,
                    cached_tex_ptr: 0,
                    owned_tex: None,
                    owned_size: (0, 0),
                    srv: None,
                    rendered_w: 0,
                    rendered_h: 0,
                    rendered_pose_gen: 0,
                    u_max: 1.0,
                    v_max: 1.0,
                    last_used_frame: cur_frame,
                }
            }
        } else {
            let target = if self.mode == D3d11HostMode::D3d11ZeroCopy {
                let t = unsafe { ffi::p2l_gpu_target_create(self.p2l_gpu) };
                if t.is_null() {
                    return None;
                }
                t
            } else {
                ptr::null_mut()
            };
            CachedD3d11Tile {
                target,
                cached_tex_ptr: 0,
                owned_tex: None,
                owned_size: (0, 0),
                srv: None,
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

    fn update_params_cb(&self, params: [f32; 4]) -> Result<(), String> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(
                    &self.pipes.cb_params,
                    0,
                    D3D11_MAP_WRITE_DISCARD,
                    0,
                    Some(&mut mapped),
                )
                .map_err(|e| format!("D3D11 Map constant buffer failed: {e}"))?;
            ptr::copy_nonoverlapping(params.as_ptr(), mapped.pData as *mut f32, 4);
            self.context.Unmap(&self.pipes.cb_params, 0);
        }
        Ok(())
    }

    fn upload_egui_textures(&mut self, delta: &egui::TexturesDelta) -> Result<(), String> {
        upload_egui_textures_into(&self.device, &self.context, &mut self.egui_textures, delta)
    }

    fn ensure_cpu_rig_tex(&mut self, w: u32, h: u32) -> Result<(), String> {
        if self.cpu_rig_size == (w, h) && self.cpu_rig_tex.is_some() && self.cpu_rig_srv.is_some() {
            return Ok(());
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
        };
        let mut tex: Option<ID3D11Texture2D> = None;
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .map_err(|e| format!("D3D11 CreateTexture2D(rig blit) failed: {e}"))?;
        }
        let tex = tex.unwrap();
        let mut srv: Option<ID3D11ShaderResourceView> = None;
        unsafe {
            self.device
                .CreateShaderResourceView(&tex, None, Some(&mut srv))
                .map_err(|e| format!("D3D11 CreateShaderResourceView(rig blit) failed: {e}"))?;
        }
        self.cpu_rig_tex = Some(tex);
        self.cpu_rig_srv = srv;
        self.cpu_rig_size = (w, h);
        Ok(())
    }

    fn ensure_ui_buffers(&mut self, vb_bytes: usize, ib_bytes: usize) -> Result<(), String> {
        if vb_bytes > self.ui_vb_cap {
            let cap = vb_bytes.next_power_of_two().max(64 * 1024);
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: cap as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            let mut buf: Option<ID3D11Buffer> = None;
            unsafe {
                self.device
                    .CreateBuffer(&desc, None, Some(&mut buf))
                    .map_err(|e| format!("D3D11 CreateBuffer(ui vb) failed: {e}"))?;
            }
            self.ui_vb = buf;
            self.ui_vb_cap = cap;
        }
        if ib_bytes > self.ui_ib_cap {
            let cap = ib_bytes.next_power_of_two().max(32 * 1024);
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: cap as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_INDEX_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            let mut buf: Option<ID3D11Buffer> = None;
            unsafe {
                self.device
                    .CreateBuffer(&desc, None, Some(&mut buf))
                    .map_err(|e| format!("D3D11 CreateBuffer(ui ib) failed: {e}"))?;
            }
            self.ui_ib = buf;
            self.ui_ib_cap = cap;
        }
        Ok(())
    }

    pub fn render(&mut self, params: RenderFrameParams<'_>) -> Result<bool, String> {
        let w = params.width.max(1);
        let h = params.height.max(1);
        if w != self.width || h != self.height {
            self.resize(w, h);
        }

        // 1. Upload any new/updated egui textures and clear backbuffer + optional checker.
        self.upload_egui_textures(params.egui_textures_delta)?;

        let rtv = self
            .backbuffer_rtv
            .clone()
            .ok_or_else(|| "Missing D3D11 swapchain backbuffer RTV".to_string())?;

        let pal = crate::ui::theme::palette(params.dark_theme);
        let clear = match params.background {
            BackgroundMode::Transparent => [0.0f32, 0.0, 0.0, 0.0],
            BackgroundMode::Dark => crate::ui::theme::DARK_PALETTE.clear_window,
            BackgroundMode::Light => crate::ui::theme::LIGHT_PALETTE.clear_window,
            BackgroundMode::Checker => {
                [pal.checker_dark[0], pal.checker_dark[1], pal.checker_dark[2], 1.0]
            }
        };

        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: self.width as f32,
            Height: self.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let full_sc = RECT {
            left: 0,
            top: 0,
            right: self.width as i32,
            bottom: self.height as i32,
        };

        let bind_host_state = |ctx: &ID3D11DeviceContext, pipes: &Pipelines, rtv: &ID3D11RenderTargetView| unsafe {
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.RSSetState(&pipes.raster);
            ctx.OMSetDepthStencilState(None, 0);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetConstantBuffers(0, Some(&[Some(pipes.cb_params.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(pipes.cb_params.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(pipes.sampler.clone())]));
        };

        bind_host_state(&self.context, &self.pipes, &rtv);
        unsafe {
            self.context.ClearRenderTargetView(&rtv, &clear);
            self.context.RSSetViewports(Some(&[vp]));
            self.context.RSSetScissorRects(Some(&[full_sc]));
        }

        // 2. Optional procedural checkerboard background.
        if params.background == BackgroundMode::Checker {
            self.update_params_cb([
                self.width as f32,
                self.height as f32,
                16.0,
                if params.dark_theme { 1.0 } else { 0.0 },
            ])?;
            unsafe {
                self.context.OMSetBlendState(&self.pipes.blend_opaque, None, u32::MAX);
                self.context.IASetInputLayout(None);
                self.context.VSSetShader(&self.pipes.vs_quad, None);
                self.context.PSSetShader(&self.pipes.ps_checker, None);
                self.context.Draw(3, 0);
            }
        }

        // 3. Render dirty/new tiles (<= 3 per frame across ALL modes: D3D11ZeroCopy, Vulkan, AND
        //    Software!), then hoist host pipeline state ONCE and blit ALL visible cached tiles!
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

            // Pass 3a: Update at most MAX_TILE_GPU_DRAWS_PER_FRAME dirty/new tiles.
            let mut gpu_draws_this_frame = 0usize;
            for item in params.rig_draws {
                let tw = item.dst_rect[2].round().max(1.0) as u32;
                let th = item.dst_rect[3].round().max(1.0) as u32;
                let needs_update = match self.tile_cache.get(&item.texture_set) {
                    None => true,
                    Some(s) if s.rendered_pose_gen == 0 || s.srv.is_none() => true,
                    Some(s) => {
                        s.rendered_pose_gen != item.pose_gen
                            || s.rendered_w != tw
                            || s.rendered_h != th
                    }
                };
                if !needs_update {
                    continue;
                }
                if gpu_draws_this_frame >= MAX_TILE_GPU_DRAWS_PER_FRAME {
                    has_pending_tile_rerender = true;
                    continue;
                }

                let target = if self.mode == D3d11HostMode::D3d11ZeroCopy {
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

                unsafe {
                    self.context.PSSetShaderResources(0, Some(&[None]));
                }
                let samples = match self.mode {
                    D3d11HostMode::D3d11ZeroCopy | D3d11HostMode::Vulkan => item.msaa_samples.max(1),
                    D3d11HostMode::Software => 1,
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

                match self.mode {
                    D3d11HostMode::D3d11ZeroCopy => {
                        if native_tex != 0 && cap_w > 0 && cap_h > 0 {
                            let prev_tex = self
                                .tile_cache
                                .get(&item.texture_set)
                                .map_or(0, |s| s.cached_tex_ptr);
                            let mut new_srv: Option<ID3D11ShaderResourceView> = None;
                            if native_tex != prev_tex {
                                let borrowed: ManuallyDrop<ID3D11Texture2D> = unsafe {
                                    ManuallyDrop::new(ID3D11Texture2D::from_raw(native_tex as *mut _))
                                };
                                let _ = unsafe {
                                    self.device.CreateShaderResourceView(
                                        &*borrowed,
                                        None,
                                        Some(&mut new_srv),
                                    )
                                };
                            }
                            if let Some(slot) = self.tile_cache.get_mut(&item.texture_set) {
                                if native_tex != prev_tex {
                                    slot.srv = new_srv;
                                    slot.cached_tex_ptr = native_tex;
                                }
                                slot.rendered_w = tw;
                                slot.rendered_h = th;
                                slot.rendered_pose_gen = item.pose_gen;
                                slot.u_max = tw as f32 / cap_w as f32;
                                slot.v_max = th as f32 / cap_h as f32;
                                gpu_draws_this_frame += 1;
                            }
                        }
                    }
                    D3d11HostMode::Vulkan | D3d11HostMode::Software => {
                        let byte_len = (tw as usize) * (th as usize) * 4;
                        self.cpu_rig_pixels.resize(byte_len, 0);
                        let read_ok = unsafe {
                            ffi::p2l_gpu_target_read_pixels(
                                self.p2l_gpu,
                                target,
                                tw,
                                th,
                                self.cpu_rig_pixels.as_mut_ptr(),
                            )
                        };
                        if read_ok {
                            let need_alloc = self
                                .tile_cache
                                .get(&item.texture_set)
                                .is_some_and(|s| s.owned_size != (tw, th) || s.owned_tex.is_none());
                            if need_alloc {
                                let desc = D3D11_TEXTURE2D_DESC {
                                    Width: tw,
                                    Height: th,
                                    MipLevels: 1,
                                    ArraySize: 1,
                                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                                    Usage: D3D11_USAGE_DYNAMIC,
                                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                                    MiscFlags: 0,
                                };
                                let mut tex: Option<ID3D11Texture2D> = None;
                                let mut srv: Option<ID3D11ShaderResourceView> = None;
                                if unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex)) }.is_ok() {
                                    if let Some(t) = tex.as_ref() {
                                        let _ = unsafe {
                                            self.device.CreateShaderResourceView(t, None, Some(&mut srv))
                                        };
                                    }
                                }
                                if let Some(slot) = self.tile_cache.get_mut(&item.texture_set) {
                                    slot.owned_tex = tex;
                                    slot.srv = srv;
                                    slot.owned_size = (tw, th);
                                }
                            }
                            if let Some(slot) = self.tile_cache.get_mut(&item.texture_set) {
                                if let Some(tex) = slot.owned_tex.as_ref() {
                                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                                    if unsafe {
                                        self.context.Map(
                                            tex,
                                            0,
                                            D3D11_MAP_WRITE_DISCARD,
                                            0,
                                            Some(&mut mapped),
                                        )
                                    }
                                    .is_ok()
                                    {
                                        let row_bytes = (tw as usize) * 4;
                                        let dst_pitch = mapped.RowPitch as usize;
                                        let dst_base = mapped.pData as *mut u8;
                                        unsafe {
                                            for y in 0..th as usize {
                                                ptr::copy_nonoverlapping(
                                                    self.cpu_rig_pixels.as_ptr().add(y * row_bytes),
                                                    dst_base.add(y * dst_pitch),
                                                    row_bytes,
                                                );
                                            }
                                            self.context.Unmap(tex, 0);
                                        }
                                        slot.rendered_w = tw;
                                        slot.rendered_h = th;
                                        slot.rendered_pose_gen = item.pose_gen;
                                        slot.u_max = 1.0;
                                        slot.v_max = 1.0;
                                        gpu_draws_this_frame += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Pass 3b: Hoist host pipeline state ONCE and blit ALL visible cached tiles tightly!
            bind_host_state(&self.context, &self.pipes, &rtv);
            unsafe {
                self.context
                    .OMSetBlendState(&self.pipes.blend_premul, None, u32::MAX);
                self.context.IASetInputLayout(None);
                self.context.VSSetShader(&self.pipes.vs_quad, None);
                self.context.PSSetShader(&self.pipes.ps_blit, None);
            }
            for item in params.rig_draws {
                let Some(slot) = self.tile_cache.get(&item.texture_set) else {
                    continue;
                };
                if slot.rendered_pose_gen == 0 {
                    continue;
                }
                let Some(rig_srv) = slot.srv.clone() else {
                    continue;
                };
                if let Some((tile_vp_f, uv_params)) = compute_clipped_blit(
                    item.dst_rect,
                    item.clip_rect,
                    self.width,
                    self.height,
                    slot.u_max,
                    slot.v_max,
                ) {
                    self.update_params_cb(uv_params)?;
                    let tile_vp = D3D11_VIEWPORT {
                        TopLeftX: tile_vp_f[0],
                        TopLeftY: tile_vp_f[1],
                        Width: tile_vp_f[2],
                        Height: tile_vp_f[3],
                        MinDepth: 0.0,
                        MaxDepth: 1.0,
                    };
                    let tile_sc = RECT {
                        left: tile_vp_f[0] as i32,
                        top: tile_vp_f[1] as i32,
                        right: (tile_vp_f[0] + tile_vp_f[2]) as i32,
                        bottom: (tile_vp_f[1] + tile_vp_f[3]) as i32,
                    };
                    unsafe {
                        self.context.RSSetViewports(Some(&[tile_vp]));
                        self.context.RSSetScissorRects(Some(&[tile_sc]));
                        self.context.PSSetShaderResources(0, Some(&[Some(rig_srv)]));
                        self.context.Draw(3, 0);
                    }
                }
            }
            unsafe {
                self.context.PSSetShaderResources(0, Some(&[None]));
            }
        } else {
            for item in params.rig_draws {
                let tw = item.dst_rect[2].round().max(1.0) as u32;
                let th = item.dst_rect[3].round().max(1.0) as u32;
                let samples = match self.mode {
                    D3d11HostMode::D3d11ZeroCopy | D3d11HostMode::Vulkan => item.msaa_samples.max(1),
                    D3d11HostMode::Software => 1,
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

                unsafe {
                    self.context.PSSetShaderResources(0, Some(&[None]));
                }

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

                let rig_blit_uv: Option<(f32, f32, ID3D11ShaderResourceView)> = match self.mode {
                    D3d11HostMode::D3d11ZeroCopy => {
                        if native_tex != 0 && cap_w > 0 && cap_h > 0 {
                            if native_tex != self.cached_rig_tex_ptr {
                                self.cached_rig_srv = None;
                                self.cached_rig_tex_ptr = 0;
                                let borrowed: ManuallyDrop<ID3D11Texture2D> = unsafe {
                                    ManuallyDrop::new(ID3D11Texture2D::from_raw(native_tex as *mut _))
                                };
                                let mut srv: Option<ID3D11ShaderResourceView> = None;
                                let hr = unsafe {
                                    self.device
                                        .CreateShaderResourceView(&*borrowed, None, Some(&mut srv))
                                };
                                if hr.is_ok() {
                                    self.cached_rig_srv = srv;
                                    self.cached_rig_tex_ptr = native_tex;
                                }
                            }
                            self.cached_rig_srv
                                .clone()
                                .map(|srv| (tw as f32 / cap_w as f32, th as f32 / cap_h as f32, srv))
                        } else {
                            None
                        }
                    }
                    D3d11HostMode::Vulkan | D3d11HostMode::Software => {
                        let byte_len = (tw as usize) * (th as usize) * 4;
                        self.cpu_rig_pixels.resize(byte_len, 0);
                        let read_ok = unsafe {
                            ffi::p2l_gpu_target_read_pixels(
                                self.p2l_gpu,
                                target,
                                tw,
                                th,
                                self.cpu_rig_pixels.as_mut_ptr(),
                            )
                        };
                        if read_ok {
                            self.ensure_cpu_rig_tex(tw, th)?;
                            if let (Some(tex), Some(srv)) =
                                (self.cpu_rig_tex.as_ref(), self.cpu_rig_srv.clone())
                            {
                                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                                unsafe {
                                    self.context
                                        .Map(
                                            tex,
                                            0,
                                            D3D11_MAP_WRITE_DISCARD,
                                            0,
                                            Some(&mut mapped),
                                        )
                                        .map_err(|e| format!("D3D11 Map(rig blit) failed: {e}"))?;
                                    let row_bytes = (tw as usize) * 4;
                                    let dst_pitch = mapped.RowPitch as usize;
                                    let dst_base = mapped.pData as *mut u8;
                                    for y in 0..th as usize {
                                        ptr::copy_nonoverlapping(
                                            self.cpu_rig_pixels.as_ptr().add(y * row_bytes),
                                            dst_base.add(y * dst_pitch),
                                            row_bytes,
                                        );
                                    }
                                    self.context.Unmap(tex, 0);
                                }
                                Some((1.0, 1.0, srv))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                };

                if let Some((u_max, v_max, rig_srv)) = rig_blit_uv {
                    if let Some((tile_vp_f, uv_params)) = compute_clipped_blit(
                        item.dst_rect,
                        item.clip_rect,
                        self.width,
                        self.height,
                        u_max,
                        v_max,
                    ) {
                        bind_host_state(&self.context, &self.pipes, &rtv);
                        self.update_params_cb(uv_params)?;
                        let tile_vp = D3D11_VIEWPORT {
                            TopLeftX: tile_vp_f[0],
                            TopLeftY: tile_vp_f[1],
                            Width: tile_vp_f[2],
                            Height: tile_vp_f[3],
                            MinDepth: 0.0,
                            MaxDepth: 1.0,
                        };
                        let tile_sc = RECT {
                            left: tile_vp_f[0] as i32,
                            top: tile_vp_f[1] as i32,
                            right: (tile_vp_f[0] + tile_vp_f[2]) as i32,
                            bottom: (tile_vp_f[1] + tile_vp_f[3]) as i32,
                        };
                        unsafe {
                            self.context.RSSetViewports(Some(&[tile_vp]));
                            self.context.RSSetScissorRects(Some(&[tile_sc]));
                            self.context.OMSetBlendState(&self.pipes.blend_premul, None, u32::MAX);
                            self.context.IASetInputLayout(None);
                            self.context.VSSetShader(&self.pipes.vs_quad, None);
                            self.context.PSSetShader(&self.pipes.ps_blit, None);
                            self.context.PSSetShaderResources(0, Some(&[Some(rig_srv)]));
                            self.context.Draw(3, 0);
                            self.context.PSSetShaderResources(0, Some(&[None]));
                        }
                    }
                }
            }
        }

        // Restore full viewport & host pipeline state before egui pass.
        bind_host_state(&self.context, &self.pipes, &rtv);
        unsafe {
            self.context.RSSetViewports(Some(&[vp]));
            self.context.RSSetScissorRects(Some(&[full_sc]));
        }

        // 5. Render egui HUD & panels on top.
        if !params.egui_primitives.is_empty() {
            let mut total_verts = 0usize;
            let mut total_indices = 0usize;
            for prim in params.egui_primitives {
                if let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive {
                    total_verts += mesh.vertices.len();
                    total_indices += mesh.indices.len();
                }
            }
            if total_verts > 0 && total_indices > 0 {
                let vb_bytes = total_verts * size_of::<UiVertex>();
                let ib_bytes = total_indices * size_of::<u32>();
                self.ensure_ui_buffers(vb_bytes, ib_bytes)?;

                let vb = self.ui_vb.as_ref().unwrap().clone();
                let ib = self.ui_ib.as_ref().unwrap().clone();

                let mut mapped_vb = D3D11_MAPPED_SUBRESOURCE::default();
                let mut mapped_ib = D3D11_MAPPED_SUBRESOURCE::default();
                unsafe {
                    self.context
                        .Map(&vb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped_vb))
                        .map_err(|e| format!("D3D11 Map(ui vb) failed: {e}"))?;
                    self.context
                        .Map(&ib, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped_ib))
                        .map_err(|e| format!("D3D11 Map(ui ib) failed: {e}"))?;
                }

                struct DrawCmd {
                    scissor: RECT,
                    tex_id: egui::TextureId,
                    index_count: u32,
                    start_index: u32,
                    base_vertex: i32,
                }
                let mut draws = Vec::with_capacity(params.egui_primitives.len());
                let mut v_cursor = 0usize;
                let mut i_cursor = 0usize;
                let v_dst = mapped_vb.pData as *mut UiVertex;
                let i_dst = mapped_ib.pData as *mut u32;

                for prim in params.egui_primitives {
                    let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive else {
                        continue;
                    };
                    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                        continue;
                    }
                    let min_x = (prim.clip_rect.min.x * params.pixels_per_point).floor() as i32;
                    let min_y = (prim.clip_rect.min.y * params.pixels_per_point).floor() as i32;
                    let max_x = (prim.clip_rect.max.x * params.pixels_per_point).ceil() as i32;
                    let max_y = (prim.clip_rect.max.y * params.pixels_per_point).ceil() as i32;
                    let sc = RECT {
                        left: min_x.clamp(0, self.width as i32),
                        top: min_y.clamp(0, self.height as i32),
                        right: max_x.clamp(0, self.width as i32),
                        bottom: max_y.clamp(0, self.height as i32),
                    };
                    if sc.right <= sc.left || sc.bottom <= sc.top {
                        continue;
                    }
                    unsafe {
                        for (k, v) in mesh.vertices.iter().enumerate() {
                            v_dst.add(v_cursor + k).write(UiVertex {
                                pos: [v.pos.x, v.pos.y],
                                uv: [v.uv.x, v.uv.y],
                                color: v.color.to_array(),
                            });
                        }
                        ptr::copy_nonoverlapping(
                            mesh.indices.as_ptr(),
                            i_dst.add(i_cursor),
                            mesh.indices.len(),
                        );
                    }
                    draws.push(DrawCmd {
                        scissor: sc,
                        tex_id: mesh.texture_id,
                        index_count: mesh.indices.len() as u32,
                        start_index: i_cursor as u32,
                        base_vertex: v_cursor as i32,
                    });
                    v_cursor += mesh.vertices.len();
                    i_cursor += mesh.indices.len();
                }

                unsafe {
                    self.context.Unmap(&vb, 0);
                    self.context.Unmap(&ib, 0);
                }

                if !draws.is_empty() {
                    let screen_w_pts = self.width as f32 / params.pixels_per_point.max(0.5);
                    let screen_h_pts = self.height as f32 / params.pixels_per_point.max(0.5);
                    self.update_params_cb([screen_w_pts, screen_h_pts, 0.0, 0.0])?;

                    let stride = size_of::<UiVertex>() as u32;
                    let offset = 0u32;
                    let vbs = [Some(vb)];
                    unsafe {
                        self.context.OMSetBlendState(&self.pipes.blend_premul, None, u32::MAX);
                        self.context.IASetInputLayout(&self.pipes.ui_layout);
                        self.context.IASetVertexBuffers(
                            0,
                            1,
                            Some(vbs.as_ptr()),
                            Some(&stride),
                            Some(&offset),
                        );
                        self.context.IASetIndexBuffer(Some(&ib), DXGI_FORMAT_R32_UINT, 0);
                        self.context.VSSetShader(&self.pipes.vs_ui, None);
                        self.context.PSSetShader(&self.pipes.ps_ui, None);
                    }

                    for cmd in draws {
                        let Some(tex) = self.egui_textures.get(&cmd.tex_id) else {
                            continue;
                        };
                        unsafe {
                            self.context.RSSetScissorRects(Some(&[cmd.scissor]));
                            self.context
                                .PSSetShaderResources(0, Some(&[Some(tex.srv.clone())]));
                            self.context.DrawIndexed(
                                cmd.index_count,
                                cmd.start_index,
                                cmd.base_vertex,
                            );
                        }
                    }
                    unsafe {
                        self.context.PSSetShaderResources(0, Some(&[None]));
                    }
                }
            }
        }

        // 6. Present swapchain tear-free via DirectComposition (sync_interval=1 when VSync enabled).
        self.first_present_done = true;
        let sync_interval = if params.vsync { 1 } else { 0 };
        unsafe {
            let _ = self.swap_chain.Present(sync_interval, DXGI_PRESENT(0));
        }

        for id in &params.egui_textures_delta.free {
            self.egui_textures.remove(id);
        }

        Ok(has_pending_tile_rerender)
    }

    pub fn attach_inspector_window(
        &mut self,
        window: &Window,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        self.detach_inspector_window();
        let hwnd = extract_hwnd(window)?;
        let w = width.max(1);
        let h = height.max(1);

        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: INSPECTOR_FRAME_COUNT,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
            Flags: 0,
        };
        let swap_chain: IDXGISwapChain1 = unsafe {
            self.factory
                .CreateSwapChainForHwnd(&self.device, hwnd, &sc_desc, None, None)
        }
        .or_else(|_| {
            let mut fb = sc_desc;
            fb.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;
            unsafe {
                self.factory
                    .CreateSwapChainForHwnd(&self.device, hwnd, &fb, None, None)
            }
        })
        .map_err(|e| format!("D3D11 Inspector CreateSwapChainForHwnd failed: {e}"))?;
        let _ = unsafe { self.factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER) };
        let rtv = create_backbuffer_rtv(&self.device, &swap_chain)?;

        self.inspector = Some(D3d11InspectorSurface {
            swap_chain,
            backbuffer_rtv: Some(rtv),
            egui_textures: HashMap::new(),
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
        if width == insp.width && height == insp.height {
            return;
        }
        unsafe {
            self.context.OMSetRenderTargets(None, None);
        }
        insp.backbuffer_rtv = None;
        unsafe {
            self.context.Flush();
        }
        let ok = unsafe {
            insp.swap_chain.ResizeBuffers(
                INSPECTOR_FRAME_COUNT,
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )
        };
        if ok.is_ok() {
            if let Ok(rtv) = create_backbuffer_rtv(&self.device, &insp.swap_chain) {
                insp.backbuffer_rtv = Some(rtv);
                insp.width = width;
                insp.height = height;
            }
        }
    }

    pub fn render_inspector(&mut self, params: InspectorFrameParams<'_>) -> Result<(), String> {
        if params.width == 0 || params.height == 0 || self.inspector.is_none() {
            return Ok(());
        }
        let needs_resize = self
            .inspector
            .as_ref()
            .is_some_and(|i| i.width != params.width || i.height != params.height);
        if needs_resize {
            self.resize_inspector(params.width, params.height);
        }

        let (rtv, swap_chain, insp_w, insp_h) = {
            let insp = self.inspector.as_mut().unwrap();
            upload_egui_textures_into(
                &self.device,
                &self.context,
                &mut insp.egui_textures,
                params.egui_textures_delta,
            )?;
            let rtv = insp
                .backbuffer_rtv
                .clone()
                .ok_or_else(|| "Missing D3D11 inspector backbuffer RTV".to_string())?;
            (rtv, insp.swap_chain.clone(), insp.width, insp.height)
        };

        let clear = inspector_clear_color(params.dark_theme);
        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: insp_w as f32,
            Height: insp_h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let full_sc = RECT {
            left: 0,
            top: 0,
            right: insp_w as i32,
            bottom: insp_h as i32,
        };

        unsafe {
            self.context
                .OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            self.context.RSSetState(&self.pipes.raster);
            self.context.OMSetDepthStencilState(None, 0);
            self.context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context
                .VSSetConstantBuffers(0, Some(&[Some(self.pipes.cb_params.clone())]));
            self.context
                .PSSetConstantBuffers(0, Some(&[Some(self.pipes.cb_params.clone())]));
            self.context
                .PSSetSamplers(0, Some(&[Some(self.pipes.sampler.clone())]));
            self.context.ClearRenderTargetView(&rtv, &clear);
            self.context.RSSetViewports(Some(&[vp]));
            self.context.RSSetScissorRects(Some(&[full_sc]));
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
            if total_verts > 0 && total_indices > 0 {
                let vb_bytes = total_verts * size_of::<UiVertex>();
                let ib_bytes = total_indices * size_of::<u32>();
                self.ensure_ui_buffers(vb_bytes, ib_bytes)?;

                let vb = self.ui_vb.as_ref().unwrap().clone();
                let ib = self.ui_ib.as_ref().unwrap().clone();

                let mut mapped_vb = D3D11_MAPPED_SUBRESOURCE::default();
                let mut mapped_ib = D3D11_MAPPED_SUBRESOURCE::default();
                unsafe {
                    self.context
                        .Map(&vb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped_vb))
                        .map_err(|e| format!("D3D11 Map(inspector ui vb) failed: {e}"))?;
                    self.context
                        .Map(&ib, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped_ib))
                        .map_err(|e| format!("D3D11 Map(inspector ui ib) failed: {e}"))?;
                }

                struct DrawCmd {
                    scissor: RECT,
                    tex_id: egui::TextureId,
                    index_count: u32,
                    start_index: u32,
                    base_vertex: i32,
                }
                let mut draws = Vec::with_capacity(params.egui_primitives.len());
                let mut v_cursor = 0usize;
                let mut i_cursor = 0usize;
                let v_dst = mapped_vb.pData as *mut UiVertex;
                let i_dst = mapped_ib.pData as *mut u32;

                for prim in params.egui_primitives {
                    let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive else {
                        continue;
                    };
                    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                        continue;
                    }
                    let min_x = (prim.clip_rect.min.x * params.pixels_per_point).floor() as i32;
                    let min_y = (prim.clip_rect.min.y * params.pixels_per_point).floor() as i32;
                    let max_x = (prim.clip_rect.max.x * params.pixels_per_point).ceil() as i32;
                    let max_y = (prim.clip_rect.max.y * params.pixels_per_point).ceil() as i32;
                    let sc = RECT {
                        left: min_x.clamp(0, insp_w as i32),
                        top: min_y.clamp(0, insp_h as i32),
                        right: max_x.clamp(0, insp_w as i32),
                        bottom: max_y.clamp(0, insp_h as i32),
                    };
                    if sc.right <= sc.left || sc.bottom <= sc.top {
                        continue;
                    }
                    unsafe {
                        for (k, v) in mesh.vertices.iter().enumerate() {
                            v_dst.add(v_cursor + k).write(UiVertex {
                                pos: [v.pos.x, v.pos.y],
                                uv: [v.uv.x, v.uv.y],
                                color: v.color.to_array(),
                            });
                        }
                        ptr::copy_nonoverlapping(
                            mesh.indices.as_ptr(),
                            i_dst.add(i_cursor),
                            mesh.indices.len(),
                        );
                    }
                    draws.push(DrawCmd {
                        scissor: sc,
                        tex_id: mesh.texture_id,
                        index_count: mesh.indices.len() as u32,
                        start_index: i_cursor as u32,
                        base_vertex: v_cursor as i32,
                    });
                    v_cursor += mesh.vertices.len();
                    i_cursor += mesh.indices.len();
                }

                unsafe {
                    self.context.Unmap(&vb, 0);
                    self.context.Unmap(&ib, 0);
                }

                if !draws.is_empty() {
                    let screen_w_pts = insp_w as f32 / params.pixels_per_point.max(0.5);
                    let screen_h_pts = insp_h as f32 / params.pixels_per_point.max(0.5);
                    self.update_params_cb([screen_w_pts, screen_h_pts, 0.0, 0.0])?;

                    let stride = size_of::<UiVertex>() as u32;
                    let offset = 0u32;
                    let vbs = [Some(vb)];
                    unsafe {
                        self.context
                            .OMSetBlendState(&self.pipes.blend_premul, None, u32::MAX);
                        self.context.IASetInputLayout(&self.pipes.ui_layout);
                        self.context.IASetVertexBuffers(
                            0,
                            1,
                            Some(vbs.as_ptr()),
                            Some(&stride),
                            Some(&offset),
                        );
                        self.context
                            .IASetIndexBuffer(Some(&ib), DXGI_FORMAT_R32_UINT, 0);
                        self.context.VSSetShader(&self.pipes.vs_ui, None);
                        self.context.PSSetShader(&self.pipes.ps_ui, None);
                    }

                    let insp = self.inspector.as_ref().unwrap();
                    for cmd in draws {
                        let Some(tex) = insp.egui_textures.get(&cmd.tex_id) else {
                            continue;
                        };
                        unsafe {
                            self.context.RSSetScissorRects(Some(&[cmd.scissor]));
                            self.context
                                .PSSetShaderResources(0, Some(&[Some(tex.srv.clone())]));
                            self.context.DrawIndexed(
                                cmd.index_count,
                                cmd.start_index,
                                cmd.base_vertex,
                            );
                        }
                    }
                    unsafe {
                        self.context.PSSetShaderResources(0, Some(&[None]));
                    }
                }
            }
        }

        unsafe {
            self.context.OMSetRenderTargets(None, None);
            let _ = swap_chain.Present(0, DXGI_PRESENT(0));
        }

        if let Some(insp) = self.inspector.as_mut() {
            for id in &params.egui_textures_delta.free {
                insp.egui_textures.remove(id);
            }
        }
        Ok(())
    }

    pub fn detach_inspector_window(&mut self) {
        if self.inspector.is_none() {
            return;
        }
        unsafe {
            self.context.PSSetShaderResources(0, Some(&[None]));
            self.context.OMSetRenderTargets(None, None);
        }
        self.inspector = None;
        if !self.fast_exit {
            unsafe {
                self.context.Flush();
            }
        }
    }

    pub fn prepare_fast_exit(&mut self) {
        self.fast_exit = true;
    }
}

impl Drop for D3d11Renderer {
    fn drop(&mut self) {
        if self.fast_exit {
            self.inspector = None;
            self.cached_rig_srv = None;
            self.cached_rig_tex_ptr = 0;
            self.p2l_grid_target = ptr::null_mut();
            self.p2l_target = ptr::null_mut();
            self.p2l_gpu = ptr::null_mut();
            return;
        }
        self.detach_inspector_window();
        unsafe {
            self.context.PSSetShaderResources(0, Some(&[None]));
            self.context.OMSetRenderTargets(None, None);
        }
        // Release cached SRV references to `p2l_gpu` targets BEFORE destroying targets.
        self.cached_rig_srv = None;
        self.cached_rig_tex_ptr = 0;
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

fn upload_egui_textures_into(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    egui_textures: &mut HashMap<egui::TextureId, EguiTex>,
    delta: &egui::TexturesDelta,
) -> Result<(), String> {
    for (id, img_delta) in &delta.set {
        let (pw, ph, rgba) = egui_image_to_rgba_premul(&img_delta.image);
        if pw == 0 || ph == 0 {
            continue;
        }

        if let Some([ox, oy]) = img_delta.pos {
            if let Some(existing) = egui_textures.get(id) {
                let ox = ox as u32;
                let oy = oy as u32;
                let copy_w = pw.min(existing.width.saturating_sub(ox));
                let copy_h = ph.min(existing.height.saturating_sub(oy));
                if copy_w > 0 && copy_h > 0 {
                    let dst_box = D3D11_BOX {
                        left: ox,
                        top: oy,
                        front: 0,
                        right: ox + copy_w,
                        bottom: oy + copy_h,
                        back: 1,
                    };
                    unsafe {
                        context.UpdateSubresource(
                            &existing.texture,
                            0,
                            Some(&dst_box as *const _),
                            rgba.as_ptr() as *const _,
                            pw * 4,
                            0,
                        );
                    }
                }
                continue;
            }
        }

        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: pw,
            Height: ph,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: rgba.as_ptr() as *const _,
            SysMemPitch: pw * 4,
            SysMemSlicePitch: 0,
        };
        let mut texture: Option<ID3D11Texture2D> = None;
        unsafe {
            device
                .CreateTexture2D(&tex_desc, Some(&init), Some(&mut texture))
                .map_err(|e| format!("D3D11 CreateTexture2D(egui) failed: {e}"))?;
        }
        let texture = texture.unwrap();
        let mut srv: Option<ID3D11ShaderResourceView> = None;
        unsafe {
            device
                .CreateShaderResourceView(&texture, None, Some(&mut srv))
                .map_err(|e| format!("D3D11 CreateShaderResourceView(egui) failed: {e}"))?;
        }
        egui_textures.insert(
            *id,
            EguiTex {
                texture,
                srv: srv.unwrap(),
                width: pw,
                height: ph,
            },
        );
    }
    Ok(())
}

fn destroy_p2l_handles(gpu: *mut GpuDevice, target: *mut GpuRenderTarget) {
    if !target.is_null() {
        unsafe { ffi::p2l_gpu_target_destroy(gpu, target) };
    }
    if !gpu.is_null() {
        unsafe { ffi::p2l_gpu_destroy(gpu) };
    }
}

fn c_buf_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

fn extract_hwnd(window: &Window) -> Result<HWND, String> {
    let wh = window
        .window_handle()
        .map_err(|e| format!("window_handle failed: {e}"))?;
    match wh.as_raw() {
        RawWindowHandle::Win32(h) => Ok(HWND(h.hwnd.get() as *mut _)),
        _ => Err("Expected Win32 window handle".to_string()),
    }
}

fn create_d3d11_device(
    factory: &IDXGIFactory2,
    preferred_gpu_luid: Option<u64>,
) -> Result<(ID3D11Device, ID3D11DeviceContext, String), String> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];

    let mut candidates: Vec<(IDXGIAdapter1, u64, u64, bool)> = Vec::new();
    let mut idx = 0u32;
    loop {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(idx) }) else {
            break;
        };
        idx += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        let luid = super::d3d12::luid_to_u64(desc.AdapterLuid);
        let is_software = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
        let vram_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
        candidates.push((adapter, luid, vram_mb, is_software));
    }
    candidates.sort_by(|a, b| {
        let a_pref = preferred_gpu_luid == Some(a.1);
        let b_pref = preferred_gpu_luid == Some(b.1);
        b_pref
            .cmp(&a_pref)
            .then_with(|| a.3.cmp(&b.3))
            .then_with(|| b.2.cmp(&a.2))
    });

    for (adapter1, luid, _, is_software) in candidates {
        if is_software && preferred_gpu_luid != Some(luid) {
            continue;
        }
        let Ok(adapter_base) = adapter1.cast::<IDXGIAdapter>() else {
            continue;
        };
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let hr = unsafe {
            D3D11CreateDevice(
                &adapter_base,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        if hr.is_ok() {
            if let (Some(device), Some(context)) = (device, context) {
                let adapter_name =
                    query_adapter_name(&device).unwrap_or_else(|| "Direct3D 11".to_string());
                return Ok((device, context, adapter_name));
            }
        }
    }

    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;

    let hr = unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    };
    if hr.is_err() || device.is_none() || context.is_none() {
        device = None;
        context = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(|e| format!("D3D11CreateDevice (HW & WARP) failed: {e}"))?;
    }

    let device = device.unwrap();
    let context = context.unwrap();
    let adapter_name = query_adapter_name(&device).unwrap_or_else(|| "Direct3D 11".to_string());
    Ok((device, context, adapter_name))
}

fn query_adapter_name(device: &ID3D11Device) -> Option<String> {
    let dxgi_dev: IDXGIDevice = device.cast().ok()?;
    let adapter: IDXGIAdapter = unsafe { dxgi_dev.GetAdapter() }.ok()?;
    let desc = unsafe { adapter.GetDesc() }.ok()?;
    let end = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    Some(String::from_utf16_lossy(&desc.Description[..end]))
}

fn create_backbuffer_rtv(
    device: &ID3D11Device,
    swap_chain: &IDXGISwapChain1,
) -> Result<ID3D11RenderTargetView, String> {
    let bb: ID3D11Texture2D = unsafe { swap_chain.GetBuffer(0) }
        .map_err(|e| format!("D3D11 GetBuffer(0) failed: {e}"))?;
    let mut rtv: Option<ID3D11RenderTargetView> = None;
    unsafe {
        device
            .CreateRenderTargetView(&bb, None, Some(&mut rtv))
            .map_err(|e| format!("D3D11 CreateRenderTargetView failed: {e}"))?;
    }
    Ok(rtv.unwrap())
}

#[cfg(not(p2l_player_precompiled_shaders))]
const SHADERS_HLSL: &str = include_str!("shaders.hlsl");

#[cfg(not(p2l_player_precompiled_shaders))]
fn compile_hlsl(source: &str, entry: &str, target: &str) -> Result<Vec<u8>, String> {
    let entry_c = std::ffi::CString::new(entry).unwrap();
    let target_c = std::ffi::CString::new(target).unwrap();
    let mut code: Option<ID3DBlob> = None;
    let mut err: Option<ID3DBlob> = None;
    let res = unsafe {
        D3DCompile(
            source.as_ptr() as *const _,
            source.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry_c.as_ptr() as *const u8),
            PCSTR(target_c.as_ptr() as *const u8),
            0,
            0,
            &mut code,
            Some(&mut err),
        )
    };
    if res.is_err() {
        let msg = err
            .map(|b| unsafe {
                let s = std::slice::from_raw_parts(
                    b.GetBufferPointer() as *const u8,
                    b.GetBufferSize(),
                );
                String::from_utf8_lossy(s).into_owned()
            })
            .unwrap_or_else(|| format!("{res:?}"));
        return Err(format!("HLSL compile ({entry}/{target}) failed: {msg}"));
    }
    let blob = code.unwrap();
    let bytes = unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize())
            .to_vec()
    };
    Ok(bytes)
}

fn create_pipelines(device: &ID3D11Device) -> Result<Pipelines, String> {
    #[cfg(p2l_player_precompiled_shaders)]
    let (bc_vs_ui, bc_ps_ui, bc_vs_quad, bc_ps_blit, bc_ps_checker): (
        &[u8],
        &[u8],
        &[u8],
        &[u8],
        &[u8],
    ) = (
        include_bytes!(concat!(env!("OUT_DIR"), "/vs_ui.dxbc")),
        include_bytes!(concat!(env!("OUT_DIR"), "/ps_ui.dxbc")),
        include_bytes!(concat!(env!("OUT_DIR"), "/vs_quad.dxbc")),
        include_bytes!(concat!(env!("OUT_DIR"), "/ps_blit.dxbc")),
        include_bytes!(concat!(env!("OUT_DIR"), "/ps_checker.dxbc")),
    );

    #[cfg(not(p2l_player_precompiled_shaders))]
    let (vs_ui_v, ps_ui_v, vs_quad_v, ps_blit_v, ps_checker_v) = (
        compile_hlsl(SHADERS_HLSL, "vs_ui", "vs_5_0")?,
        compile_hlsl(SHADERS_HLSL, "ps_ui", "ps_5_0")?,
        compile_hlsl(SHADERS_HLSL, "vs_quad", "vs_5_0")?,
        compile_hlsl(SHADERS_HLSL, "ps_blit", "ps_5_0")?,
        compile_hlsl(SHADERS_HLSL, "ps_checker", "ps_5_0")?,
    );
    #[cfg(not(p2l_player_precompiled_shaders))]
    let (bc_vs_ui, bc_ps_ui, bc_vs_quad, bc_ps_blit, bc_ps_checker) = (
        vs_ui_v.as_slice(),
        ps_ui_v.as_slice(),
        vs_quad_v.as_slice(),
        ps_blit_v.as_slice(),
        ps_checker_v.as_slice(),
    );

    let mut vs_ui = None;
    let mut ps_ui = None;
    let mut vs_quad = None;
    let mut ps_blit = None;
    let mut ps_checker = None;
    unsafe {
        device
            .CreateVertexShader(bc_vs_ui, None, Some(&mut vs_ui))
            .map_err(|e| format!("CreateVertexShader(vs_ui) failed: {e}"))?;
        device
            .CreatePixelShader(bc_ps_ui, None, Some(&mut ps_ui))
            .map_err(|e| format!("CreatePixelShader(ps_ui) failed: {e}"))?;
        device
            .CreateVertexShader(bc_vs_quad, None, Some(&mut vs_quad))
            .map_err(|e| format!("CreateVertexShader(vs_quad) failed: {e}"))?;
        device
            .CreatePixelShader(bc_ps_blit, None, Some(&mut ps_blit))
            .map_err(|e| format!("CreatePixelShader(ps_blit) failed: {e}"))?;
        device
            .CreatePixelShader(bc_ps_checker, None, Some(&mut ps_checker))
            .map_err(|e| format!("CreatePixelShader(ps_checker) failed: {e}"))?;
    }

    let pos_sem = std::ffi::CString::new("POSITION").unwrap();
    let uv_sem = std::ffi::CString::new("TEXCOORD").unwrap();
    let col_sem = std::ffi::CString::new("COLOR").unwrap();
    let input_elems = [
        D3D11_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(pos_sem.as_ptr() as *const u8),
            SemanticIndex: 0,
            Format: DXGI_FORMAT_R32G32_FLOAT,
            InputSlot: 0,
            AlignedByteOffset: 0,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        },
        D3D11_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(uv_sem.as_ptr() as *const u8),
            SemanticIndex: 0,
            Format: DXGI_FORMAT_R32G32_FLOAT,
            InputSlot: 0,
            AlignedByteOffset: 8,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        },
        D3D11_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(col_sem.as_ptr() as *const u8),
            SemanticIndex: 0,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            InputSlot: 0,
            AlignedByteOffset: 16,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        },
    ];
    let mut ui_layout = None;
    unsafe {
        device
            .CreateInputLayout(&input_elems, bc_vs_ui, Some(&mut ui_layout))
            .map_err(|e| format!("CreateInputLayout(ui) failed: {e}"))?;
    }

    let cb_desc = D3D11_BUFFER_DESC {
        ByteWidth: 16,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: 0,
        StructureByteStride: 0,
    };
    let mut cb_params = None;
    unsafe {
        device
            .CreateBuffer(&cb_desc, None, Some(&mut cb_params))
            .map_err(|e| format!("CreateBuffer(cb_params) failed: {e}"))?;
    }

    let samp_desc = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        MipLODBias: 0.0,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D11_COMPARISON_NEVER,
        BorderColor: [0.0; 4],
        MinLOD: 0.0,
        MaxLOD: D3D11_FLOAT32_MAX,
    };
    let mut sampler = None;
    unsafe {
        device
            .CreateSamplerState(&samp_desc, Some(&mut sampler))
            .map_err(|e| format!("CreateSamplerState failed: {e}"))?;
    }

    let rast_desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        FrontCounterClockwise: false.into(),
        DepthBias: 0,
        DepthBiasClamp: 0.0,
        SlopeScaledDepthBias: 0.0,
        DepthClipEnable: false.into(),
        ScissorEnable: true.into(),
        MultisampleEnable: false.into(),
        AntialiasedLineEnable: false.into(),
    };
    let mut raster = None;
    unsafe {
        device
            .CreateRasterizerState(&rast_desc, Some(&mut raster))
            .map_err(|e| format!("CreateRasterizerState failed: {e}"))?;
    }

    let mut premul_desc = D3D11_BLEND_DESC::default();
    premul_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: D3D11_BLEND_ONE,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut blend_premul = None;
    unsafe {
        device
            .CreateBlendState(&premul_desc, Some(&mut blend_premul))
            .map_err(|e| format!("CreateBlendState(premul) failed: {e}"))?;
    }

    let mut opaque_desc = D3D11_BLEND_DESC::default();
    opaque_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: false.into(),
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        ..Default::default()
    };
    let mut blend_opaque = None;
    unsafe {
        device
            .CreateBlendState(&opaque_desc, Some(&mut blend_opaque))
            .map_err(|e| format!("CreateBlendState(opaque) failed: {e}"))?;
    }

    Ok(Pipelines {
        vs_ui: vs_ui.unwrap(),
        ps_ui: ps_ui.unwrap(),
        vs_quad: vs_quad.unwrap(),
        ps_blit: ps_blit.unwrap(),
        ps_checker: ps_checker.unwrap(),
        ui_layout: ui_layout.unwrap(),
        cb_params: cb_params.unwrap(),
        sampler: sampler.unwrap(),
        raster: raster.unwrap(),
        blend_premul: blend_premul.unwrap(),
        blend_opaque: blend_opaque.unwrap(),
    })
}
