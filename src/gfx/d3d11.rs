use super::{egui_image_to_rgba_premul, RenderFrameParams};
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
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows_core::{Interface, PCSTR};
use winit::window::Window;

const FRAME_COUNT: u32 = 2;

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
    pub fn new(mode: D3d11HostMode) -> Result<Self, String> {
        let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }
            .map_err(|e| format!("CreateDXGIFactory2 failed: {e}"))?;

        let t_dev = std::time::Instant::now();
        let (device, context, host_adapter) = create_d3d11_device()?;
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

pub struct D3d11Renderer {
    mode: D3d11HostMode,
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
    p2l_pages: Vec<u32>,

    // Zero-copy cached SRV for D3D11 target
    cached_rig_tex_ptr: u64,
    cached_rig_srv: Option<ID3D11ShaderResourceView>,

    // Blit staging texture for readback modes (Vulkan / Software on Windows)
    cpu_rig_tex: Option<ID3D11Texture2D>,
    cpu_rig_srv: Option<ID3D11ShaderResourceView>,
    cpu_rig_size: (u32, u32),
    cpu_rig_pixels: Vec<u8>,

    // egui texture atlas
    egui_textures: HashMap<egui::TextureId, EguiTex>,

    width: u32,
    height: u32,
    adapter_label: String,
    first_present_done: bool,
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
            p2l_pages: Vec::new(),
            cached_rig_tex_ptr: 0,
            cached_rig_srv: None,
            cpu_rig_tex: None,
            cpu_rig_srv: None,
            cpu_rig_size: (0, 0),
            cpu_rig_pixels: Vec::new(),
            egui_textures: HashMap::new(),
            width: w,
            height: h,
            adapter_label: core.adapter_label,
            first_present_done: false,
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

    pub fn clear_rig_pages(&mut self) {
        for tid in self.p2l_pages.drain(..) {
            if tid != 0 {
                unsafe { ffi::p2l_gpu_free_texture(self.p2l_gpu, tid) };
            }
        }
    }

    pub fn upload_rig_pages(&mut self, pages: &[Option<DecodedPage>]) {
        self.clear_rig_pages();
        self.p2l_pages.reserve(pages.len());
        let (mipmaps, filtering) = match self.mode {
            D3d11HostMode::D3d11ZeroCopy | D3d11HostMode::Vulkan => {
                (true, p2l_runtime::gpu::FILTER_TRILINEAR)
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
            self.p2l_pages.push(tid);
        }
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
        for (id, img_delta) in &delta.set {
            let (pw, ph, rgba) = egui_image_to_rgba_premul(&img_delta.image);
            if pw == 0 || ph == 0 {
                continue;
            }

            if let Some([ox, oy]) = img_delta.pos {
                if let Some(existing) = self.egui_textures.get(id) {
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
                            self.context.UpdateSubresource(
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
                self.device
                    .CreateTexture2D(&tex_desc, Some(&init), Some(&mut texture))
                    .map_err(|e| format!("D3D11 CreateTexture2D(egui) failed: {e}"))?;
            }
            let texture = texture.unwrap();
            let mut srv: Option<ID3D11ShaderResourceView> = None;
            unsafe {
                self.device
                    .CreateShaderResourceView(&texture, None, Some(&mut srv))
                    .map_err(|e| format!("D3D11 CreateShaderResourceView(egui) failed: {e}"))?;
            }
            self.egui_textures.insert(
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

    pub fn render(&mut self, params: RenderFrameParams<'_>) -> Result<(), String> {
        let w = params.width.max(1);
        let h = params.height.max(1);
        if w != self.width || h != self.height {
            self.resize(w, h);
        }

        // Unbind SRV slot 0 before `p2l_gpu` potentially writes to its target texture on our
        // shared D3D11 context (prevents D3D11 RTV/SRV hazard warnings).
        unsafe {
            self.context.PSSetShaderResources(0, Some(&[None]));
        }

        // 1. Render rig via `p2l_gpu`.
        let mut rig_blit_uv: Option<(f32, f32, ID3D11ShaderResourceView)> = None;
        if let Some(rig) = params.rig {
            let samples = match self.mode {
                D3d11HostMode::D3d11ZeroCopy | D3d11HostMode::Vulkan => 4,
                D3d11HostMode::Software => 1,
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
                    match self.mode {
                        D3d11HostMode::D3d11ZeroCopy => {
                            if native_tex != 0 && cap_w > 0 && cap_h > 0 {
                                if native_tex != self.cached_rig_tex_ptr {
                                    self.cached_rig_srv = None;
                                    self.cached_rig_tex_ptr = 0;
                                    let borrowed: ManuallyDrop<ID3D11Texture2D> = unsafe {
                                        ManuallyDrop::new(ID3D11Texture2D::from_raw(
                                            native_tex as *mut _,
                                        ))
                                    };
                                    let mut srv: Option<ID3D11ShaderResourceView> = None;
                                    let hr = unsafe {
                                        self.device.CreateShaderResourceView(
                                            &*borrowed,
                                            None,
                                            Some(&mut srv),
                                        )
                                    };
                                    if hr.is_ok() {
                                        self.cached_rig_srv = srv;
                                        self.cached_rig_tex_ptr = native_tex;
                                    }
                                }
                                if let Some(srv) = self.cached_rig_srv.clone() {
                                    rig_blit_uv = Some((
                                        self.width as f32 / cap_w as f32,
                                        self.height as f32 / cap_h as f32,
                                        srv,
                                    ));
                                }
                            }
                        }
                        D3d11HostMode::Vulkan | D3d11HostMode::Software => {
                            let byte_len = (self.width as usize) * (self.height as usize) * 4;
                            self.cpu_rig_pixels.resize(byte_len, 0);
                            let read_ok = unsafe {
                                ffi::p2l_gpu_target_read_pixels(
                                    self.p2l_gpu,
                                    self.p2l_target,
                                    self.width,
                                    self.height,
                                    self.cpu_rig_pixels.as_mut_ptr(),
                                )
                            };
                            if read_ok {
                                self.ensure_cpu_rig_tex(self.width, self.height)?;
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
                                        let row_bytes = (self.width as usize) * 4;
                                        let dst_pitch = mapped.RowPitch as usize;
                                        let dst_base = mapped.pData as *mut u8;
                                        for y in 0..self.height as usize {
                                            ptr::copy_nonoverlapping(
                                                self.cpu_rig_pixels.as_ptr().add(y * row_bytes),
                                                dst_base.add(y * dst_pitch),
                                                row_bytes,
                                            );
                                        }
                                        self.context.Unmap(tex, 0);
                                    }
                                    rig_blit_uv = Some((1.0, 1.0, srv));
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Upload any new/updated egui textures.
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

        // Re-establish complete host pipeline state (shared D3D11 context may have been mutated
        // by `p2l_gpu_draw_rig`).
        unsafe {
            self.context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            self.context.ClearRenderTargetView(&rtv, &clear);
            self.context.RSSetViewports(Some(&[vp]));
            self.context.RSSetScissorRects(Some(&[full_sc]));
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
        }

        // 3. Optional procedural checkerboard background.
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

        // 4. Composite rig target onto backbuffer with premultiplied alpha clamping.
        if let Some((u_max, v_max, rig_srv)) = rig_blit_uv {
            self.update_params_cb([u_max, v_max, 0.0, 0.0])?;
            unsafe {
                self.context.OMSetBlendState(&self.pipes.blend_premul, None, u32::MAX);
                self.context.IASetInputLayout(None);
                self.context.VSSetShader(&self.pipes.vs_quad, None);
                self.context.PSSetShader(&self.pipes.ps_blit, None);
                self.context.PSSetShaderResources(0, Some(&[Some(rig_srv)]));
                self.context.Draw(3, 0);
                // Immediately unbind the rig SRV so next frame's `p2l_gpu` pass has no hazard.
                self.context.PSSetShaderResources(0, Some(&[None]));
            }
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

        // 6. Present swapchain (skip VSync wait on first frame for instant startup).
        let sync_interval = if self.first_present_done { 1 } else { 0 };
        self.first_present_done = true;
        unsafe {
            let _ = self.swap_chain.Present(sync_interval, DXGI_PRESENT(0));
        }

        for id in &params.egui_textures_delta.free {
            self.egui_textures.remove(id);
        }

        Ok(())
    }
}

impl Drop for D3d11Renderer {
    fn drop(&mut self) {
        unsafe {
            self.context.PSSetShaderResources(0, Some(&[None]));
            self.context.OMSetRenderTargets(None, None);
        }
        // Release our cached SRV reference to `p2l_gpu`'s native target BEFORE destroying target.
        self.cached_rig_srv = None;
        self.cached_rig_tex_ptr = 0;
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

fn create_d3d11_device() -> Result<(ID3D11Device, ID3D11DeviceContext, String), String> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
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
