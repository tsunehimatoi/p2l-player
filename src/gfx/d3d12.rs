use super::{
    compute_clipped_blit, egui_image_to_rgba_premul, inspector_clear_color, GpuAdapterInfo,
    InspectorFrameParams, RenderFrameParams, RigTextureSetId,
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
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT};
#[cfg(not(p2l_player_precompiled_shaders))]
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
use windows_core::{Interface, PCSTR};
use winit::window::Window;

const FRAME_COUNT: usize = 3;
const INSPECTOR_FRAME_COUNT: usize = 3;
const MAX_SRV_SLOTS: u32 = 1024;
const INSPECTOR_SRV_SLOTS: u32 = 64;
const MAX_CACHED_TILE_TARGETS: usize = 220;
const HARD_MAX_TILE_TARGETS: usize = 240;
const MAX_TILE_GPU_DRAWS_PER_FRAME: usize = 3;

struct CachedTileTarget {
    target: *mut GpuRenderTarget,
    srv_slot: u32,
    cached_tex_ptr: u64,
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
    resource: ID3D12Resource,
    width: u32,
    height: u32,
    srv_slot: u32,
    cpu_rgba: Vec<u8>,
}

struct FrameCtx {
    allocator: ID3D12CommandAllocator,
    fence_value: u64,
    upload_buf: ID3D12Resource,
    upload_ptr: *mut u8,
    upload_cap: usize,
    upload_used: usize,
    retired: Vec<ID3D12Resource>,
}

impl FrameCtx {
    fn reset_upload(&mut self, device: &ID3D12Device) {
        self.upload_used = 0;
        self.retired.clear();
        // Shrink any temporary oversized UI upload buffer (> 4 MiB) once its fence has completed.
        if self.upload_cap > 4 * 1024 * 1024 {
            let target = 256 * 1024;
            if let Ok(fresh) = create_upload_buffer(device, target) {
                if let Ok(ptr) = map_buffer(&fresh) {
                    self.upload_buf = fresh;
                    self.upload_ptr = ptr;
                    self.upload_cap = target;
                }
            }
        }
    }

    fn alloc_upload(&mut self, device: &ID3D12Device, size: usize, align: usize) -> Result<(u64, *mut u8, u64), String> {
        let align = align.max(1);
        let offset = (self.upload_used + align - 1) & !(align - 1);
        if offset + size > self.upload_cap {
            let new_cap = ((offset + size).max(self.upload_cap * 2)).next_power_of_two().max(512 * 1024);
            let old = std::mem::replace(&mut self.upload_buf, create_upload_buffer(device, new_cap)?);
            self.retired.push(old);
            self.upload_ptr = map_buffer(&self.upload_buf)?;
            self.upload_cap = new_cap;
            self.upload_used = size;
            let gpu_va = unsafe { self.upload_buf.GetGPUVirtualAddress() };
            return Ok((0, self.upload_ptr, gpu_va));
        }
        self.upload_used = offset + size;
        let gpu_va = unsafe { self.upload_buf.GetGPUVirtualAddress() } + offset as u64;
        let cpu = unsafe { self.upload_ptr.add(offset) };
        Ok((offset as u64, cpu, gpu_va))
    }
}

/// Window-independent D3D12 device, pipelines, DirectComposition device, and `p2l_gpu` context.
/// Created on a background thread at process start while `EventLoop::build()` and `create_window()` run.
pub struct D3d12Core {
    factory: IDXGIFactory4,
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    dcomp_device: IDCompositionDevice,
    dcomp_visual: IDCompositionVisual,
    rtv_heap: ID3D12DescriptorHeap,
    rtv_stride: u32,
    srv_heap: ID3D12DescriptorHeap,
    srv_stride: u32,
    cmd_list: ID3D12GraphicsCommandList,
    frames: [FrameCtx; FRAME_COUNT],
    fence: ID3D12Fence,
    fence_event: HANDLE,
    root_sig: ID3D12RootSignature,
    pso_ui: ID3D12PipelineState,
    pso_blit: ID3D12PipelineState,
    pso_checker: ID3D12PipelineState,
    p2l_gpu: *mut GpuDevice,
    p2l_target: *mut GpuRenderTarget,
    adapter_label: String,
}

// Safety: `D3d12Core` is constructed exclusively on one worker thread and transferred once to the
// main render thread before any rendering or swapchain attachment occurs.
unsafe impl Send for D3d12Core {}

impl D3d12Core {
    #[allow(dead_code)]
    pub fn new() -> Result<Self, String> {
        Self::new_with_gpu(None)
    }

    pub fn new_with_gpu(preferred_gpu_luid: Option<u64>) -> Result<Self, String> {
        let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }
            .map_err(|e| format!("CreateDXGIFactory2 failed: {e}"))?;

        let t_dev = std::time::Instant::now();
        let (device, adapter_label) = create_device(&factory, preferred_gpu_luid)?;
        crate::prof::span_ms("d3d12:create_device", t_dev);

        let queue_desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            Priority: D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0,
            Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
            NodeMask: 0,
        };
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&queue_desc) }
            .map_err(|e| format!("CreateCommandQueue failed: {e}"))?;

        let dcomp_device: IDCompositionDevice = unsafe { DCompositionCreateDevice(None) }
            .map_err(|e| format!("DCompositionCreateDevice failed: {e}"))?;
        let dcomp_visual = unsafe { dcomp_device.CreateVisual() }
            .map_err(|e| format!("CreateVisual failed: {e}"))?;

        let rtv_heap: ID3D12DescriptorHeap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: FRAME_COUNT as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                NodeMask: 0,
            })
        }
        .map_err(|e| format!("Create RTV heap failed: {e}"))?;
        let rtv_stride = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) };

        let srv_heap: ID3D12DescriptorHeap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: MAX_SRV_SLOTS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        }
        .map_err(|e| format!("Create SRV heap failed: {e}"))?;
        let srv_stride = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };

        let frame0 = create_frame_ctx(&device)?;
        let frame1 = create_frame_ctx(&device)?;
        let frame2 = create_frame_ctx(&device)?;
        let cmd_list: ID3D12GraphicsCommandList = unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &frame0.allocator, None)
        }
        .map_err(|e| format!("CreateCommandList failed: {e}"))?;
        unsafe { cmd_list.Close() }.map_err(|e| format!("Close cmd_list failed: {e}"))?;

        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }
            .map_err(|e| format!("CreateFence failed: {e}"))?;
        let fence_event = unsafe { CreateEventW(None, false, false, None) }
            .map_err(|e| format!("CreateEventW failed: {e}"))?;

        let t_pipe = std::time::Instant::now();
        let (root_sig, pso_ui, pso_blit, pso_checker) = create_pipelines(&device)?;
        crate::prof::span_ms("d3d12:host_pipelines", t_pipe);

        // Hook `p2l_gpu` directly onto our exact same ID3D12Device + ID3D12CommandQueue (zero copy!).
        let t_p2l = std::time::Instant::now();
        let mut err_buf = vec![0u8; 256];
        let p2l_gpu = unsafe {
            ffi::p2l_gpu_create_d3d12(
                device.as_raw() as u64,
                queue.as_raw() as u64,
                err_buf.as_mut_ptr() as *mut c_char,
                err_buf.len(),
            )
        };
        crate::prof::span_ms("d3d12:p2l_gpu_create_d3d12", t_p2l);
        if p2l_gpu.is_null() {
            let end = err_buf.iter().position(|&b| b == 0).unwrap_or(err_buf.len());
            let msg = String::from_utf8_lossy(&err_buf[..end]);
            unsafe { let _ = CloseHandle(fence_event); }
            return Err(format!("p2l_gpu_create_d3d12 failed: {msg}"));
        }
        let p2l_target = unsafe { ffi::p2l_gpu_target_create(p2l_gpu) };
        if p2l_target.is_null() {
            unsafe {
                ffi::p2l_gpu_destroy(p2l_gpu);
                let _ = CloseHandle(fence_event);
            }
            return Err("p2l_gpu_target_create failed".to_string());
        }

        let gpu_label = unsafe {
            let p = ffi::p2l_gpu_adapter_name(p2l_gpu);
            if p.is_null() {
                adapter_label
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        };

        crate::prof::mark("d3d12:core_ready");
        Ok(Self {
            factory,
            device,
            queue,
            dcomp_device,
            dcomp_visual,
            rtv_heap,
            rtv_stride,
            srv_heap,
            srv_stride,
            cmd_list,
            frames: [frame0, frame1, frame2],
            fence,
            fence_event,
            root_sig,
            pso_ui,
            pso_blit,
            pso_checker,
            p2l_gpu,
            p2l_target,
            adapter_label: format!("D3D12 · {gpu_label}"),
        })
    }
}

struct D3d12InspectorSurface {
    swap_chain: IDXGISwapChain3,
    rtv_heap: ID3D12DescriptorHeap,
    rtv_stride: u32,
    backbuffers: [Option<ID3D12Resource>; INSPECTOR_FRAME_COUNT],

    srv_heap: ID3D12DescriptorHeap,
    srv_stride: u32,
    next_srv_slot: u32,
    free_srv_slots: Vec<u32>,

    cmd_list: ID3D12GraphicsCommandList,
    frames: [FrameCtx; INSPECTOR_FRAME_COUNT],
    fence: ID3D12Fence,
    fence_event: HANDLE,
    fence_counter: u64,

    egui_textures: HashMap<egui::TextureId, EguiTex>,
    width: u32,
    height: u32,
}

impl D3d12InspectorSurface {
    fn new(
        factory: &IDXGIFactory4,
        device: &ID3D12Device,
        queue: &ID3D12CommandQueue,
        window: &Window,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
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
            BufferCount: INSPECTOR_FRAME_COUNT as u32,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
            Flags: 0,
        };
        let sc1: IDXGISwapChain1 = unsafe {
            factory.CreateSwapChainForHwnd(queue, hwnd, &sc_desc, None, None)
        }
        .map_err(|e| format!("Inspector CreateSwapChainForHwnd failed: {e}"))?;
        let _ = unsafe { factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER) };
        let swap_chain: IDXGISwapChain3 = sc1
            .cast()
            .map_err(|e| format!("Inspector IDXGISwapChain3 cast failed: {e}"))?;

        let rtv_heap: ID3D12DescriptorHeap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: INSPECTOR_FRAME_COUNT as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                NodeMask: 0,
            })
        }
        .map_err(|e| format!("Inspector Create RTV heap failed: {e}"))?;
        let rtv_stride =
            unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) };

        let srv_heap: ID3D12DescriptorHeap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: INSPECTOR_SRV_SLOTS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        }
        .map_err(|e| format!("Inspector Create SRV heap failed: {e}"))?;
        let srv_stride = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };

        let mut backbuffers: [Option<ID3D12Resource>; INSPECTOR_FRAME_COUNT] = [None, None, None];
        create_backbuffer_rtvs(device, &swap_chain, &rtv_heap, rtv_stride, &mut backbuffers)?;

        let frame0 = create_frame_ctx_with_cap(device, 64 * 1024)?;
        let frame1 = create_frame_ctx_with_cap(device, 64 * 1024)?;
        let frame2 = create_frame_ctx_with_cap(device, 64 * 1024)?;
        let cmd_list: ID3D12GraphicsCommandList = unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &frame0.allocator, None)
        }
        .map_err(|e| format!("Inspector CreateCommandList failed: {e}"))?;
        unsafe { cmd_list.Close() }
            .map_err(|e| format!("Inspector Close cmd_list failed: {e}"))?;

        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }
            .map_err(|e| format!("Inspector CreateFence failed: {e}"))?;
        let fence_event = unsafe { CreateEventW(None, false, false, None) }
            .map_err(|e| format!("Inspector CreateEventW failed: {e}"))?;

        Ok(Self {
            swap_chain,
            rtv_heap,
            rtv_stride,
            backbuffers,
            srv_heap,
            srv_stride,
            next_srv_slot: 0,
            free_srv_slots: Vec::new(),
            cmd_list,
            frames: [frame0, frame1, frame2],
            fence,
            fence_event,
            fence_counter: 0,
            egui_textures: HashMap::new(),
            width: w,
            height: h,
        })
    }

    fn wait_gpu_idle(&mut self, queue: &ID3D12CommandQueue) {
        self.fence_counter += 1;
        let val = self.fence_counter;
        unsafe {
            let _ = queue.Signal(&self.fence, val);
            if self.fence.GetCompletedValue() < val {
                let _ = self.fence.SetEventOnCompletion(val, self.fence_event);
                WaitForSingleObject(self.fence_event, INFINITE);
            }
        }
    }

    fn wait_fence(&self, val: u64) {
        if val == 0 {
            return;
        }
        unsafe {
            if self.fence.GetCompletedValue() < val {
                let _ = self.fence.SetEventOnCompletion(val, self.fence_event);
                WaitForSingleObject(self.fence_event, INFINITE);
            }
        }
    }

    fn alloc_srv_slot(&mut self) -> Result<u32, String> {
        if let Some(slot) = self.free_srv_slots.pop() {
            return Ok(slot);
        }
        if self.next_srv_slot >= INSPECTOR_SRV_SLOTS {
            return Err("Inspector SRV descriptor heap exhausted".to_string());
        }
        let slot = self.next_srv_slot;
        self.next_srv_slot += 1;
        Ok(slot)
    }

    fn srv_cpu_handle(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let mut h = unsafe { self.srv_heap.GetCPUDescriptorHandleForHeapStart() };
        h.ptr += (slot * self.srv_stride) as usize;
        h
    }

    fn srv_gpu_handle(&self, slot: u32) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        let mut h = unsafe { self.srv_heap.GetGPUDescriptorHandleForHeapStart() };
        h.ptr += (slot * self.srv_stride) as u64;
        h
    }

    fn rtv_handle(&self, index: usize) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let mut h = unsafe { self.rtv_heap.GetCPUDescriptorHandleForHeapStart() };
        h.ptr += (index as u32 * self.rtv_stride) as usize;
        h
    }

    fn resize(&mut self, device: &ID3D12Device, queue: &ID3D12CommandQueue, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        if width == self.width && height == self.height {
            return;
        }
        self.wait_gpu_idle(queue);
        for bb in &mut self.backbuffers {
            *bb = None;
        }
        let ok = unsafe {
            self.swap_chain.ResizeBuffers(
                INSPECTOR_FRAME_COUNT as u32,
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )
        };
        if ok.is_ok() {
            let _ = create_backbuffer_rtvs(
                device,
                &self.swap_chain,
                &self.rtv_heap,
                self.rtv_stride,
                &mut self.backbuffers,
            );
            self.width = width;
            self.height = height;
        }
    }

    fn upload_egui_textures(
        &mut self,
        device: &ID3D12Device,
        frame_idx: usize,
        delta: &egui::TexturesDelta,
    ) -> Result<(), String> {
        for (id, img_delta) in &delta.set {
            let (pw, ph, rgba) = egui_image_to_rgba_premul(&img_delta.image);
            if pw == 0 || ph == 0 {
                continue;
            }
            if let Some([ox, oy]) = img_delta.pos {
                if let Some(existing) = self.egui_textures.get_mut(id) {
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
                    let res = existing.resource.clone();
                    let tw = existing.width;
                    let th = existing.height;
                    let full_pixels = existing.cpu_rgba.clone();
                    record_texture_upload(
                        device,
                        &self.cmd_list,
                        &mut self.frames[frame_idx],
                        &res,
                        tw,
                        th,
                        &full_pixels,
                        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                    )?;
                    continue;
                }
            }

            let slot = if let Some(old) = self.egui_textures.remove(id) {
                self.frames[frame_idx].retired.push(old.resource);
                old.srv_slot
            } else {
                self.alloc_srv_slot()?
            };

            let res = create_default_tex2d(device, pw, ph, DXGI_FORMAT_R8G8B8A8_UNORM)?;
            create_srv_for_tex(device, &res, self.srv_cpu_handle(slot));
            record_texture_upload(
                device,
                &self.cmd_list,
                &mut self.frames[frame_idx],
                &res,
                pw,
                ph,
                &rgba,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )?;

            self.egui_textures.insert(
                *id,
                EguiTex {
                    resource: res,
                    width: pw,
                    height: ph,
                    srv_slot: slot,
                    cpu_rgba: rgba,
                },
            );
        }
        Ok(())
    }

    fn render(
        &mut self,
        device: &ID3D12Device,
        queue: &ID3D12CommandQueue,
        root_sig: &ID3D12RootSignature,
        pso_ui: &ID3D12PipelineState,
        params: InspectorFrameParams<'_>,
    ) -> Result<(), String> {
        if params.width == 0 || params.height == 0 {
            return Ok(());
        }
        if params.width != self.width || params.height != self.height {
            self.resize(device, queue, params.width, params.height);
        }

        let bb_idx = unsafe { self.swap_chain.GetCurrentBackBufferIndex() } as usize;
        let frame_val = self.frames[bb_idx].fence_value;
        self.wait_fence(frame_val);
        self.frames[bb_idx].reset_upload(device);

        unsafe {
            self.frames[bb_idx]
                .allocator
                .Reset()
                .map_err(|e| format!("Inspector CommandAllocator Reset failed: {e}"))?;
            self.cmd_list
                .Reset(&self.frames[bb_idx].allocator, None)
                .map_err(|e| format!("Inspector CommandList Reset failed: {e}"))?;
        }

        self.upload_egui_textures(device, bb_idx, params.egui_textures_delta)?;

        let backbuffer = self.backbuffers[bb_idx]
            .as_ref()
            .ok_or_else(|| "Missing inspector swapchain backbuffer".to_string())?
            .clone();

        transition_barrier(
            &self.cmd_list,
            &backbuffer,
            D3D12_RESOURCE_STATE_PRESENT,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        );

        let rtv = self.rtv_handle(bb_idx);
        let clear = inspector_clear_color(params.dark_theme);
        let vp = D3D12_VIEWPORT {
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

        unsafe {
            self.cmd_list.OMSetRenderTargets(1, Some(&rtv), false, None);
            self.cmd_list.ClearRenderTargetView(rtv, &clear, None);
            self.cmd_list.RSSetViewports(&[vp]);
            self.cmd_list.RSSetScissorRects(&[full_sc]);
            self.cmd_list.SetGraphicsRootSignature(root_sig);
            self.cmd_list.SetDescriptorHeaps(&[Some(self.srv_heap.clone())]);
            self.cmd_list
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        }

        if !params.egui_primitives.is_empty() {
            let screen_w_pts = self.width as f32 / params.pixels_per_point.max(0.5);
            let screen_h_pts = self.height as f32 / params.pixels_per_point.max(0.5);
            let ui_constants = [screen_w_pts, screen_h_pts, 0.0f32, 0.0f32];

            unsafe {
                self.cmd_list.SetPipelineState(pso_ui);
                self.cmd_list.SetGraphicsRoot32BitConstants(
                    0,
                    4,
                    ui_constants.as_ptr() as *const _,
                    0,
                );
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

                let vb_bytes = mesh.vertices.len() * size_of::<UiVertex>();
                let ib_bytes = mesh.indices.len() * size_of::<u32>();
                let (_, vb_cpu, vb_gpu) =
                    self.frames[bb_idx].alloc_upload(device, vb_bytes, 16)?;
                let (_, ib_cpu, ib_gpu) =
                    self.frames[bb_idx].alloc_upload(device, ib_bytes, 16)?;

                unsafe {
                    let vdst = vb_cpu as *mut UiVertex;
                    for (i, v) in mesh.vertices.iter().enumerate() {
                        vdst.add(i).write(UiVertex {
                            pos: [v.pos.x, v.pos.y],
                            uv: [v.uv.x, v.uv.y],
                            color: v.color.to_array(),
                        });
                    }
                    ptr::copy_nonoverlapping(
                        mesh.indices.as_ptr() as *const u8,
                        ib_cpu,
                        ib_bytes,
                    );
                }

                let vbv = D3D12_VERTEX_BUFFER_VIEW {
                    BufferLocation: vb_gpu,
                    SizeInBytes: vb_bytes as u32,
                    StrideInBytes: size_of::<UiVertex>() as u32,
                };
                let ibv = D3D12_INDEX_BUFFER_VIEW {
                    BufferLocation: ib_gpu,
                    SizeInBytes: ib_bytes as u32,
                    Format: DXGI_FORMAT_R32_UINT,
                };
                let srv_gpu = self.srv_gpu_handle(tex.srv_slot);
                unsafe {
                    self.cmd_list.RSSetScissorRects(&[sc]);
                    self.cmd_list.SetGraphicsRootDescriptorTable(1, srv_gpu);
                    self.cmd_list.IASetVertexBuffers(0, Some(&[vbv]));
                    self.cmd_list.IASetIndexBuffer(Some(&ibv));
                    self.cmd_list
                        .DrawIndexedInstanced(mesh.indices.len() as u32, 1, 0, 0, 0);
                }
            }
        }

        transition_barrier(
            &self.cmd_list,
            &backbuffer,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_PRESENT,
        );
        unsafe {
            self.cmd_list
                .Close()
                .map_err(|e| format!("Inspector CommandList Close failed: {e}"))?;
            let list: ID3D12CommandList = self.cmd_list.cast().map_err(|e| e.to_string())?;
            queue.ExecuteCommandLists(&[Some(list)]);
            let _ = self.swap_chain.Present(0, DXGI_PRESENT(0));
            self.fence_counter += 1;
            let fv = self.fence_counter;
            let _ = queue.Signal(&self.fence, fv);
            self.frames[bb_idx].fence_value = fv;
        }

        for id in &params.egui_textures_delta.free {
            if let Some(old) = self.egui_textures.remove(id) {
                self.free_srv_slots.push(old.srv_slot);
                self.frames[bb_idx].retired.push(old.resource);
            }
        }
        Ok(())
    }
}

impl Drop for D3d12InspectorSurface {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.fence_event);
        }
    }
}

pub struct D3d12Renderer {
    factory: IDXGIFactory4,
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    swap_chain: IDXGISwapChain3,
    _dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,

    rtv_heap: ID3D12DescriptorHeap,
    rtv_stride: u32,
    backbuffers: [Option<ID3D12Resource>; FRAME_COUNT],

    srv_heap: ID3D12DescriptorHeap,
    srv_stride: u32,
    next_srv_slot: u32,
    free_srv_slots: Vec<u32>,

    cmd_list: ID3D12GraphicsCommandList,
    frames: [FrameCtx; FRAME_COUNT],
    fence: ID3D12Fence,
    fence_event: HANDLE,
    fence_counter: u64,

    // Pipelines
    root_sig: ID3D12RootSignature,
    pso_ui: ID3D12PipelineState,
    pso_blit: ID3D12PipelineState,
    pso_checker: ID3D12PipelineState,

    // p2l-runtime zero-copy D3D12 GPU renderer
    p2l_gpu: *mut GpuDevice,
    p2l_target: *mut GpuRenderTarget,
    tile_cache: HashMap<RigTextureSetId, CachedTileTarget>,
    free_tile_pool: Vec<CachedTileTarget>,
    render_frame_seq: u64,
    texture_sets: HashMap<RigTextureSetId, Vec<u32>>,
    next_tex_set_id: u64,
    cached_rig_tex_ptr: u64,

    // Reusable barrier scratch buffers (zero per-frame heap allocs & zero COM refcount churn).
    barriers_to_srv: Vec<D3D12_RESOURCE_BARRIER>,
    barriers_to_common: Vec<D3D12_RESOURCE_BARRIER>,

    // egui texture atlas
    egui_textures: HashMap<egui::TextureId, EguiTex>,

    // Optional lightweight secondary OS inspector window sharing device/queue/pso_ui.
    inspector: Option<D3d12InspectorSurface>,

    width: u32,
    height: u32,
    adapter_label: String,
    first_present_done: bool,
    fast_exit: bool,
}

impl D3d12Renderer {
    pub fn from_core(core: D3d12Core, window: &Window, width: u32, height: u32) -> Result<Self, String> {
        let t_sc = std::time::Instant::now();
        let w = width.max(1);
        let h = height.max(1);

        let attach_res: Result<(IDXGISwapChain3, IDCompositionTarget, [Option<ID3D12Resource>; FRAME_COUNT]), String> = (|| {
            let hwnd = extract_hwnd(window)?;

            // DirectComposition swap chain for true per-pixel alpha transparency on Windows 10/11.
            let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: FRAME_COUNT as u32,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let sc1: IDXGISwapChain1 = unsafe { core.factory.CreateSwapChainForComposition(&core.queue, &sc_desc, None) }
                .map_err(|e| format!("CreateSwapChainForComposition failed: {e}"))?;
            let swap_chain: IDXGISwapChain3 = sc1
                .cast()
                .map_err(|e| format!("IDXGISwapChain3 cast failed: {e}"))?;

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

            let mut backbuffers: [Option<ID3D12Resource>; FRAME_COUNT] = [None, None, None];
            create_backbuffer_rtvs(&core.device, &swap_chain, &core.rtv_heap, core.rtv_stride, &mut backbuffers)?;
            Ok((swap_chain, dcomp_target, backbuffers))
        })();

        let (swap_chain, dcomp_target, backbuffers) = match attach_res {
            Ok(v) => v,
            Err(e) => {
                unsafe {
                    if !core.p2l_target.is_null() {
                        ffi::p2l_gpu_target_destroy(core.p2l_gpu, core.p2l_target);
                    }
                    if !core.p2l_gpu.is_null() {
                        ffi::p2l_gpu_destroy(core.p2l_gpu);
                    }
                    let _ = CloseHandle(core.fence_event);
                }
                return Err(e);
            }
        };
        crate::prof::span_ms("d3d12:swapchain_attach", t_sc);

        Ok(Self {
            factory: core.factory,
            device: core.device,
            queue: core.queue,
            swap_chain,
            _dcomp_device: core.dcomp_device,
            _dcomp_target: dcomp_target,
            _dcomp_visual: core.dcomp_visual,
            rtv_heap: core.rtv_heap,
            rtv_stride: core.rtv_stride,
            backbuffers,
            srv_heap: core.srv_heap,
            srv_stride: core.srv_stride,
            next_srv_slot: 1,
            free_srv_slots: Vec::new(),
            cmd_list: core.cmd_list,
            frames: core.frames,
            fence: core.fence,
            fence_event: core.fence_event,
            fence_counter: 0,
            root_sig: core.root_sig,
            pso_ui: core.pso_ui,
            pso_blit: core.pso_blit,
            pso_checker: core.pso_checker,
            p2l_gpu: core.p2l_gpu,
            p2l_target: core.p2l_target,
            tile_cache: HashMap::new(),
            free_tile_pool: Vec::new(),
            render_frame_seq: 0,
            texture_sets: HashMap::new(),
            next_tex_set_id: 1,
            cached_rig_tex_ptr: 0,
            barriers_to_srv: Vec::new(),
            barriers_to_common: Vec::new(),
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

    fn wait_gpu_idle(&mut self) {
        self.fence_counter += 1;
        let val = self.fence_counter;
        unsafe {
            let _ = self.queue.Signal(&self.fence, val);
            if self.fence.GetCompletedValue() < val {
                let _ = self.fence.SetEventOnCompletion(val, self.fence_event);
                WaitForSingleObject(self.fence_event, INFINITE);
            }
        }
    }

    fn wait_fence(&self, val: u64) {
        if val == 0 {
            return;
        }
        unsafe {
            if self.fence.GetCompletedValue() < val {
                let _ = self.fence.SetEventOnCompletion(val, self.fence_event);
                WaitForSingleObject(self.fence_event, INFINITE);
            }
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w == self.width && h == self.height {
            return;
        }
        self.wait_gpu_idle();
        for bb in &mut self.backbuffers {
            *bb = None;
        }
        let ok = unsafe {
            self.swap_chain
                .ResizeBuffers(FRAME_COUNT as u32, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0))
        };
        if ok.is_ok() {
            let _ = create_backbuffer_rtvs(
                &self.device,
                &self.swap_chain,
                &self.rtv_heap,
                self.rtv_stride,
                &mut self.backbuffers,
            );
            self.width = w;
            self.height = h;
            let _ = unsafe { self._dcomp_device.Commit() };
        }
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
                    // `p2l_gpu` D3D12 backend retires textures at the pending GPU fence safely
                    // without requiring a synchronous `wait_gpu_idle` stall.
                    unsafe { ffi::p2l_gpu_free_texture(self.p2l_gpu, tid) };
                }
            }
        }
    }

    pub fn release_grid_targets(&mut self) {
        if self.tile_cache.is_empty() && self.free_tile_pool.is_empty() {
            return;
        }
        self.wait_gpu_idle();
        for (_, slot) in self.tile_cache.drain() {
            if !slot.target.is_null() {
                unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, slot.target) };
            }
            self.free_srv_slots.push(slot.srv_slot);
        }
        for slot in self.free_tile_pool.drain(..) {
            if !slot.target.is_null() {
                unsafe { ffi::p2l_gpu_target_destroy(self.p2l_gpu, slot.target) };
            }
            self.free_srv_slots.push(slot.srv_slot);
        }
    }

    fn acquire_tile_slot(&mut self, key: RigTextureSetId, cur_frame: u64, min_cap: usize) -> Option<&mut CachedTileTarget> {
        if self.tile_cache.contains_key(&key) {
            let slot = self.tile_cache.get_mut(&key).unwrap();
            slot.last_used_frame = cur_frame;
            return Some(slot);
        }
        let max_slots = min_cap.max(MAX_CACHED_TILE_TARGETS).min(HARD_MAX_TILE_TARGETS);
        let mut slot = if let Some(s) = self.free_tile_pool.pop() {
            s
        } else if self.tile_cache.len() >= max_slots {
            // Recycle the least-recently-used off-screen GPU target with ZERO allocations or stalls.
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
                let srv_slot = self.alloc_srv_slot().ok()?;
                let target = unsafe { ffi::p2l_gpu_target_create(self.p2l_gpu) };
                if target.is_null() {
                    self.free_srv_slots.push(srv_slot);
                    return None;
                }
                CachedTileTarget {
                    target,
                    srv_slot,
                    cached_tex_ptr: 0,
                    rendered_w: 0,
                    rendered_h: 0,
                    rendered_pose_gen: 0,
                    u_max: 1.0,
                    v_max: 1.0,
                    last_used_frame: cur_frame,
                }
            }
        } else {
            let srv_slot = self.alloc_srv_slot().ok()?;
            let target = unsafe { ffi::p2l_gpu_target_create(self.p2l_gpu) };
            if target.is_null() {
                self.free_srv_slots.push(srv_slot);
                return None;
            }
            CachedTileTarget {
                target,
                srv_slot,
                cached_tex_ptr: 0,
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

    fn alloc_srv_slot(&mut self) -> Result<u32, String> {
        if let Some(slot) = self.free_srv_slots.pop() {
            return Ok(slot);
        }
        if self.next_srv_slot >= MAX_SRV_SLOTS {
            return Err("SRV descriptor heap exhausted".to_string());
        }
        let slot = self.next_srv_slot;
        self.next_srv_slot += 1;
        Ok(slot)
    }

    fn srv_cpu_handle(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let mut h = unsafe { self.srv_heap.GetCPUDescriptorHandleForHeapStart() };
        h.ptr += (slot * self.srv_stride) as usize;
        h
    }

    fn srv_gpu_handle(&self, slot: u32) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        let mut h = unsafe { self.srv_heap.GetGPUDescriptorHandleForHeapStart() };
        h.ptr += (slot * self.srv_stride) as u64;
        h
    }

    fn rtv_handle(&self, index: usize) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let mut h = unsafe { self.rtv_heap.GetCPUDescriptorHandleForHeapStart() };
        h.ptr += (index as u32 * self.rtv_stride) as usize;
        h
    }

    fn create_srv_for_resource(&self, resource: &ID3D12Resource, slot: u32) {
        create_srv_for_tex(&self.device, resource, self.srv_cpu_handle(slot));
    }

    fn upload_egui_textures(
        &mut self,
        frame_idx: usize,
        delta: &egui::TexturesDelta,
    ) -> Result<(), String> {
        for (id, img_delta) in &delta.set {
            let (pw, ph, rgba) = egui_image_to_rgba_premul(&img_delta.image);
            if pw == 0 || ph == 0 {
                continue;
            }

            let is_partial = img_delta.pos.is_some();
            if is_partial {
                if let Some(existing) = self.egui_textures.get_mut(id) {
                    let [ox, oy] = img_delta.pos.unwrap();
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
                    let res = existing.resource.clone();
                    let tw = existing.width;
                    let th = existing.height;
                    let full_pixels = existing.cpu_rgba.clone();
                    record_texture_upload(
                        &self.device,
                        &self.cmd_list,
                        &mut self.frames[frame_idx],
                        &res,
                        tw,
                        th,
                        &full_pixels,
                        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                    )?;
                    continue;
                }
            }

            // Full texture creation / replacement.
            let slot = if let Some(old) = self.egui_textures.remove(id) {
                self.frames[frame_idx].retired.push(old.resource);
                old.srv_slot
            } else {
                self.alloc_srv_slot()?
            };

            let res = create_default_tex2d(&self.device, pw, ph, DXGI_FORMAT_R8G8B8A8_UNORM)?;
            self.create_srv_for_resource(&res, slot);
            record_texture_upload(
                &self.device,
                &self.cmd_list,
                &mut self.frames[frame_idx],
                &res,
                pw,
                ph,
                &rgba,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )?;

            self.egui_textures.insert(
                *id,
                EguiTex {
                    resource: res,
                    width: pw,
                    height: ph,
                    srv_slot: slot,
                    cpu_rgba: rgba,
                },
            );
        }
        Ok(())
    }

    pub fn render(&mut self, params: RenderFrameParams<'_>) -> Result<bool, String> {
        let w = params.width.max(1);
        let h = params.height.max(1);
        if w != self.width || h != self.height {
            self.resize(w, h);
        }

        // 1. Render dirty/new rigs via `p2l_gpu` into zero-copy persistent D3D12 targets.
        //    Unchanged visible grid tiles skip `p2l_gpu_draw_rig` completely and blit directly
        //    from their cached 4× MSAA GPU texture -> zero fence stalls, 300-600+ FPS!
        struct BlitJob {
            srv_slot: u32,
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
            let ensured = unsafe {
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
            if ensured && native_tex != 0 && cap_w > 0 && cap_h > 0 {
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
                    if native_tex != self.cached_rig_tex_ptr {
                        let borrowed: ManuallyDrop<ID3D12Resource> =
                            unsafe { ManuallyDrop::new(ID3D12Resource::from_raw(native_tex as *mut _)) };
                        self.create_srv_for_resource(&borrowed, 0);
                        self.cached_rig_tex_ptr = native_tex;
                    }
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
                            srv_slot: 0,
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

            // Touch all visible cached targets first so none can be stolen by another visible tile.
            for item in params.rig_draws {
                if let Some(slot) = self.tile_cache.get_mut(&item.texture_set) {
                    slot.last_used_frame = cur_frame;
                }
            }

            let mut gpu_draws_this_frame = 0usize;
            for item in params.rig_draws {
                let tw = item.dst_rect[2].round().max(1.0) as u32;
                let th = item.dst_rect[3].round().max(1.0) as u32;

                let (needs_first_render, needs_update) = match self.tile_cache.get(&item.texture_set) {
                    None => (true, true),
                    Some(s) if s.rendered_pose_gen == 0 || s.cached_tex_ptr == 0 => (true, true),
                    Some(s) => (
                        false,
                        s.rendered_pose_gen != item.pose_gen
                            || s.rendered_w != tw
                            || s.rendered_h != th,
                    ),
                };

                let do_gpu_draw = if needs_update && gpu_draws_this_frame < MAX_TILE_GPU_DRAWS_PER_FRAME {
                    true
                } else {
                    if needs_update {
                        has_pending_tile_rerender = true;
                    }
                    false
                };

                if do_gpu_draw {
                    let Some(slot_ref) = self.acquire_tile_slot(item.texture_set, cur_frame, min_cap) else {
                        continue;
                    };
                    let target = slot_ref.target;
                    let srv_slot = slot_ref.srv_slot;
                    let prev_tex_ptr = slot_ref.cached_tex_ptr;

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
                            item.msaa_samples.max(1),
                            1,
                            &mut native_tex,
                            &mut cap_w,
                            &mut cap_h,
                            &mut fmt,
                        )
                    };
                    if ensured && native_tex != 0 && cap_w > 0 && cap_h > 0 {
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
                            gpu_draws_this_frame += 1;
                            if native_tex != prev_tex_ptr {
                                let borrowed: ManuallyDrop<ID3D12Resource> = unsafe {
                                    ManuallyDrop::new(ID3D12Resource::from_raw(native_tex as *mut _))
                                };
                                self.create_srv_for_resource(&borrowed, srv_slot);
                            }
                            if let Some(slot) = self.tile_cache.get_mut(&item.texture_set) {
                                slot.cached_tex_ptr = native_tex;
                                slot.rendered_w = tw;
                                slot.rendered_h = th;
                                slot.rendered_pose_gen = item.pose_gen;
                                slot.u_max = tw as f32 / cap_w as f32;
                                slot.v_max = th as f32 / cap_h as f32;
                            }
                        }
                    }
                } else if needs_first_render {
                    continue;
                }

                // Blit the persistent cached GPU texture (zero `p2l_gpu_draw_rig` cost on cache hit!).
                if let Some(slot) = self.tile_cache.get(&item.texture_set) {
                    if slot.cached_tex_ptr != 0 && slot.rendered_pose_gen != 0 {
                        if let Some((viewport, uv_params)) = compute_clipped_blit(
                            item.dst_rect,
                            item.clip_rect,
                            self.width,
                            self.height,
                            slot.u_max,
                            slot.v_max,
                        ) {
                            blit_jobs.push(BlitJob {
                                srv_slot: slot.srv_slot,
                                native_tex: slot.cached_tex_ptr,
                                viewport,
                                uv_params,
                            });
                        }
                    }
                }
            }
        }

        // 2. Prepare host frame command list on the SAME queue.
        let bb_idx = unsafe { self.swap_chain.GetCurrentBackBufferIndex() } as usize;
        let frame_val = self.frames[bb_idx].fence_value;
        self.wait_fence(frame_val);
        self.frames[bb_idx].reset_upload(&self.device);

        unsafe {
            self.frames[bb_idx]
                .allocator
                .Reset()
                .map_err(|e| format!("CommandAllocator Reset failed: {e}"))?;
            self.cmd_list
                .Reset(&self.frames[bb_idx].allocator, None)
                .map_err(|e| format!("CommandList Reset failed: {e}"))?;
        }

        // Upload any new/updated egui font & UI textures.
        self.upload_egui_textures(bb_idx, params.egui_textures_delta)?;

        let backbuffer = self.backbuffers[bb_idx]
            .as_ref()
            .ok_or_else(|| "Missing swapchain backbuffer".to_string())?
            .clone();

        // Transition backbuffer PRESENT -> RENDER_TARGET.
        transition_barrier(
            &self.cmd_list,
            &backbuffer,
            D3D12_RESOURCE_STATE_PRESENT,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        );

        let rtv = self.rtv_handle(bb_idx);
        let pal = crate::ui::theme::palette(params.dark_theme);
        let clear = match params.background {
            BackgroundMode::Transparent => [0.0f32, 0.0, 0.0, 0.0],
            BackgroundMode::Dark => crate::ui::theme::DARK_PALETTE.clear_window,
            BackgroundMode::Light => crate::ui::theme::LIGHT_PALETTE.clear_window,
            BackgroundMode::Checker => [pal.checker_dark[0], pal.checker_dark[1], pal.checker_dark[2], 1.0],
        };

        let vp = D3D12_VIEWPORT {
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

        unsafe {
            self.cmd_list.OMSetRenderTargets(1, Some(&rtv), false, None);
            self.cmd_list.ClearRenderTargetView(rtv, &clear, None);
            self.cmd_list.RSSetViewports(&[vp]);
            self.cmd_list.RSSetScissorRects(&[full_sc]);
            self.cmd_list.SetGraphicsRootSignature(&self.root_sig);
            self.cmd_list.SetDescriptorHeaps(&[Some(self.srv_heap.clone())]);
            self.cmd_list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        }

        // 3. Optional procedural checkerboard background matching main editor tokens.
        if params.background == BackgroundMode::Checker {
            let constants = [
                self.width as f32,
                self.height as f32,
                16.0f32,
                if params.dark_theme { 1.0f32 } else { 0.0f32 },
            ];
            unsafe {
                self.cmd_list.SetPipelineState(&self.pso_checker);
                self.cmd_list.SetGraphicsRoot32BitConstants(
                    0,
                    4,
                    constants.as_ptr() as *const _,
                    0,
                );
                self.cmd_list.DrawInstanced(3, 1, 0, 0);
            }
        }

        // 4. Composite zero-copy p2l_gpu rig target(s) onto backbuffer with zero-alloc batched barriers.
        if !blit_jobs.is_empty() {
            self.barriers_to_srv.clear();
            self.barriers_to_common.clear();
            for job in &blit_jobs {
                // Safety: every `job.native_tex` is owned by `self.p2l_target` or `self.tile_cache`
                // and remains alive for the full duration of this command list. Storing inside
                // `ManuallyDrop` avoids 400+ COM AddRef/Release atomics per frame at 20 columns.
                let res_srv: ID3D12Resource = unsafe { ID3D12Resource::from_raw(job.native_tex as *mut _) };
                let res_common: ID3D12Resource = unsafe { ID3D12Resource::from_raw(job.native_tex as *mut _) };
                self.barriers_to_srv.push(D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                            pResource: ManuallyDrop::new(Some(res_srv)),
                            Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                            StateBefore: D3D12_RESOURCE_STATE_COMMON,
                            StateAfter: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                        }),
                    },
                });
                self.barriers_to_common.push(D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                            pResource: ManuallyDrop::new(Some(res_common)),
                            Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                            StateBefore: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                            StateAfter: D3D12_RESOURCE_STATE_COMMON,
                        }),
                    },
                });
            }

            unsafe {
                self.cmd_list.ResourceBarrier(&self.barriers_to_srv);
                self.cmd_list.SetPipelineState(&self.pso_blit);
                for job in &blit_jobs {
                    let tile_vp = D3D12_VIEWPORT {
                        TopLeftX: job.viewport[0],
                        TopLeftY: job.viewport[1],
                        Width: job.viewport[2],
                        Height: job.viewport[3],
                        MinDepth: 0.0,
                        MaxDepth: 1.0,
                    };
                    let tile_sc = RECT {
                        left: job.viewport[0] as i32,
                        top: job.viewport[1] as i32,
                        right: (job.viewport[0] + job.viewport[2]) as i32,
                        bottom: (job.viewport[1] + job.viewport[3]) as i32,
                    };
                    self.cmd_list.RSSetViewports(&[tile_vp]);
                    self.cmd_list.RSSetScissorRects(&[tile_sc]);
                    self.cmd_list.SetGraphicsRoot32BitConstants(
                        0,
                        4,
                        job.uv_params.as_ptr() as *const _,
                        0,
                    );
                    self.cmd_list
                        .SetGraphicsRootDescriptorTable(1, self.srv_gpu_handle(job.srv_slot));
                    self.cmd_list.DrawInstanced(3, 1, 0, 0);
                }
                self.cmd_list.ResourceBarrier(&self.barriers_to_common);
                self.cmd_list.RSSetViewports(&[vp]);
                self.cmd_list.RSSetScissorRects(&[full_sc]);
            }

            // `ManuallyDrop` entries do not release the borrowed COM pointers on `clear()`.
            self.barriers_to_srv.clear();
            self.barriers_to_common.clear();
        }

        // 5. Render egui HUD & panels on top.
        if !params.egui_primitives.is_empty() {
            let screen_w_pts = self.width as f32 / params.pixels_per_point.max(0.5);
            let screen_h_pts = self.height as f32 / params.pixels_per_point.max(0.5);
            let ui_constants = [screen_w_pts, screen_h_pts, 0.0f32, 0.0f32];

            unsafe {
                self.cmd_list.SetPipelineState(&self.pso_ui);
                self.cmd_list.SetGraphicsRoot32BitConstants(
                    0,
                    4,
                    ui_constants.as_ptr() as *const _,
                    0,
                );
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

                let vb_bytes = mesh.vertices.len() * size_of::<UiVertex>();
                let ib_bytes = mesh.indices.len() * size_of::<u32>();
                let (_, vb_cpu, vb_gpu) = self.frames[bb_idx].alloc_upload(&self.device, vb_bytes, 16)?;
                let (_, ib_cpu, ib_gpu) = self.frames[bb_idx].alloc_upload(&self.device, ib_bytes, 16)?;

                unsafe {
                    let vdst = vb_cpu as *mut UiVertex;
                    for (i, v) in mesh.vertices.iter().enumerate() {
                        vdst.add(i).write(UiVertex {
                            pos: [v.pos.x, v.pos.y],
                            uv: [v.uv.x, v.uv.y],
                            color: v.color.to_array(),
                        });
                    }
                    ptr::copy_nonoverlapping(
                        mesh.indices.as_ptr() as *const u8,
                        ib_cpu,
                        ib_bytes,
                    );
                }

                let vbv = D3D12_VERTEX_BUFFER_VIEW {
                    BufferLocation: vb_gpu,
                    SizeInBytes: vb_bytes as u32,
                    StrideInBytes: size_of::<UiVertex>() as u32,
                };
                let ibv = D3D12_INDEX_BUFFER_VIEW {
                    BufferLocation: ib_gpu,
                    SizeInBytes: ib_bytes as u32,
                    Format: DXGI_FORMAT_R32_UINT,
                };

                let srv_gpu = self.srv_gpu_handle(tex.srv_slot);
                unsafe {
                    self.cmd_list.RSSetScissorRects(&[sc]);
                    self.cmd_list.SetGraphicsRootDescriptorTable(1, srv_gpu);
                    self.cmd_list.IASetVertexBuffers(0, Some(&[vbv]));
                    self.cmd_list.IASetIndexBuffer(Some(&ibv));
                    self.cmd_list.DrawIndexedInstanced(mesh.indices.len() as u32, 1, 0, 0, 0);
                }
            }
        }

        // 6. Transition backbuffer RENDER_TARGET -> PRESENT, submit & present.
        transition_barrier(
            &self.cmd_list,
            &backbuffer,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_PRESENT,
        );
        unsafe {
            self.cmd_list
                .Close()
                .map_err(|e| format!("CommandList Close failed: {e}"))?;
            let list: ID3D12CommandList = self.cmd_list.cast().map_err(|e| e.to_string())?;
            self.queue.ExecuteCommandLists(&[Some(list)]);
            // DirectComposition flip-model swapchains present tear-free via DWM at sync_interval=0
            // for low-latency / high-refresh pacing, or sync_interval=1 when VSync is selected.
            self.first_present_done = true;
            let sync_interval = if params.vsync { 1 } else { 0 };
            let _ = self.swap_chain.Present(sync_interval, DXGI_PRESENT(0));
            self.fence_counter += 1;
            let fv = self.fence_counter;
            let _ = self.queue.Signal(&self.fence, fv);
            self.frames[bb_idx].fence_value = fv;
        }

        // Retire freed egui textures once this frame's fence passes.
        for id in &params.egui_textures_delta.free {
            if let Some(old) = self.egui_textures.remove(id) {
                self.free_srv_slots.push(old.srv_slot);
                self.frames[bb_idx].retired.push(old.resource);
            }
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
        let surf = D3d12InspectorSurface::new(
            &self.factory,
            &self.device,
            &self.queue,
            window,
            width,
            height,
        )?;
        self.inspector = Some(surf);
        Ok(())
    }

    pub fn has_inspector_window(&self) -> bool {
        self.inspector.is_some()
    }

    pub fn resize_inspector(&mut self, width: u32, height: u32) {
        if let Some(insp) = self.inspector.as_mut() {
            insp.resize(&self.device, &self.queue, width, height);
        }
    }

    pub fn render_inspector(&mut self, params: InspectorFrameParams<'_>) -> Result<(), String> {
        let Some(insp) = self.inspector.as_mut() else {
            return Ok(());
        };
        insp.render(&self.device, &self.queue, &self.root_sig, &self.pso_ui, params)
    }

    pub fn detach_inspector_window(&mut self) {
        if let Some(mut insp) = self.inspector.take() {
            if !self.fast_exit {
                insp.wait_gpu_idle(&self.queue);
            }
            drop(insp);
        }
    }

    pub fn prepare_fast_exit(&mut self) {
        self.fast_exit = true;
    }
}

impl Drop for D3d12Renderer {
    fn drop(&mut self) {
        if self.fast_exit {
            self.inspector = None;
            self.p2l_target = ptr::null_mut();
            self.p2l_gpu = ptr::null_mut();
            unsafe {
                let _ = CloseHandle(self.fence_event);
            }
            return;
        }
        self.detach_inspector_window();
        self.wait_gpu_idle();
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
            let _ = CloseHandle(self.fence_event);
        }
    }
}

fn create_srv_for_tex(
    device: &ID3D12Device,
    resource: &ID3D12Resource,
    cpu_handle: D3D12_CPU_DESCRIPTOR_HANDLE,
) {
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    };
    unsafe {
        device.CreateShaderResourceView(resource, Some(&desc), cpu_handle);
    }
}

fn extract_hwnd(window: &Window) -> Result<HWND, String> {
    let wh = window.window_handle().map_err(|e| format!("window_handle failed: {e}"))?;
    match wh.as_raw() {
        RawWindowHandle::Win32(h) => Ok(HWND(h.hwnd.get() as *mut _)),
        _ => Err("Expected Win32 window handle".to_string()),
    }
}

#[inline]
pub(crate) fn luid_to_u64(luid: windows::Win32::Foundation::LUID) -> u64 {
    ((luid.HighPart as u32 as u64) << 32) | (luid.LowPart as u64)
}

/// Enumerates DXGI adapters sorted with discrete / highest-VRAM hardware GPUs first.
pub fn enumerate_dxgi_adapters() -> Vec<GpuAdapterInfo> {
    let Ok(factory) = (unsafe { CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0)) })
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen_luids = std::collections::HashSet::new();
    let mut idx = 0u32;
    loop {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(idx) }) else {
            break;
        };
        idx += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        let luid = luid_to_u64(desc.AdapterLuid);
        if !seen_luids.insert(luid) {
            continue;
        }
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end])
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let is_software = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
        let vram_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
        out.push(GpuAdapterInfo {
            luid,
            name,
            vram_mb,
            is_software,
        });
    }
    out.sort_by(|a, b| {
        a.is_software
            .cmp(&b.is_software)
            .then_with(|| b.vram_mb.cmp(&a.vram_mb))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

fn create_device(
    factory: &IDXGIFactory4,
    preferred_gpu_luid: Option<u64>,
) -> Result<(ID3D12Device, String), String> {
    let mut candidates: Vec<(IDXGIAdapter1, u64, String, u64, bool)> = Vec::new();
    let mut idx = 0u32;
    loop {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(idx) }) else {
            break;
        };
        idx += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        let luid = luid_to_u64(desc.AdapterLuid);
        let is_software = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
        let vram_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end])
            .trim()
            .to_string();
        candidates.push((adapter, luid, name, vram_mb, is_software));
    }

    // Prefer exact user-selected LUID first; otherwise discrete / highest-VRAM hardware GPU first.
    candidates.sort_by(|a, b| {
        let a_pref = preferred_gpu_luid == Some(a.1);
        let b_pref = preferred_gpu_luid == Some(b.1);
        b_pref
            .cmp(&a_pref)
            .then_with(|| a.4.cmp(&b.4))
            .then_with(|| b.3.cmp(&a.3))
    });

    for (adapter, luid, name, _, is_software) in candidates {
        if is_software && preferred_gpu_luid != Some(luid) {
            continue;
        }
        let mut dev: Option<ID3D12Device> = None;
        if unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut dev) }.is_ok() {
            if let Some(d) = dev {
                return Ok((d, name));
            }
        }
    }
    // Fallback to WARP software adapter.
    let warp: IDXGIAdapter1 = unsafe { factory.EnumWarpAdapter() }
        .map_err(|e| format!("EnumWarpAdapter failed: {e}"))?;
    let mut dev: Option<ID3D12Device> = None;
    unsafe { D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut dev) }
        .map_err(|e| format!("D3D12CreateDevice WARP failed: {e}"))?;
    Ok((dev.unwrap(), "WARP".to_string()))
}

fn create_backbuffer_rtvs(
    device: &ID3D12Device,
    swap_chain: &IDXGISwapChain3,
    rtv_heap: &ID3D12DescriptorHeap,
    rtv_stride: u32,
    out: &mut [Option<ID3D12Resource>],
) -> Result<(), String> {
    let base = unsafe { rtv_heap.GetCPUDescriptorHandleForHeapStart() };
    for (i, slot) in out.iter_mut().enumerate() {
        let bb: ID3D12Resource = unsafe { swap_chain.GetBuffer(i as u32) }
            .map_err(|e| format!("GetBuffer({i}) failed: {e}"))?;
        let handle = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: base.ptr + (i as u32 * rtv_stride) as usize,
        };
        unsafe { device.CreateRenderTargetView(&bb, None, handle) };
        *slot = Some(bb);
    }
    Ok(())
}

fn create_frame_ctx(device: &ID3D12Device) -> Result<FrameCtx, String> {
    create_frame_ctx_with_cap(device, 256 * 1024)
}

fn create_frame_ctx_with_cap(device: &ID3D12Device, cap: usize) -> Result<FrameCtx, String> {
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }
            .map_err(|e| format!("CreateCommandAllocator failed: {e}"))?;
    let upload_buf = create_upload_buffer(device, cap)?;
    let upload_ptr = map_buffer(&upload_buf)?;
    Ok(FrameCtx {
        allocator,
        fence_value: 0,
        upload_buf,
        upload_ptr,
        upload_cap: cap,
        upload_used: 0,
        retired: Vec::new(),
    })
}

fn create_upload_buffer(device: &ID3D12Device, size: usize) -> Result<ID3D12Resource, String> {
    let hp = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_UPLOAD,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(256) as u64,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_NONE,
        ..Default::default()
    };
    let mut res: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &hp,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            &mut res,
        )
    }
    .map_err(|e| format!("Create upload buffer failed: {e}"))?;
    Ok(res.unwrap())
}

fn map_buffer(buf: &ID3D12Resource) -> Result<*mut u8, String> {
    let mut ptr_out: *mut std::ffi::c_void = ptr::null_mut();
    let range = D3D12_RANGE { Begin: 0, End: 0 };
    unsafe { buf.Map(0, Some(&range), Some(&mut ptr_out)) }
        .map_err(|e| format!("Map upload buffer failed: {e}"))?;
    Ok(ptr_out as *mut u8)
}

fn create_default_tex2d(
    device: &ID3D12Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> Result<ID3D12Resource, String> {
    let hp = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: width.max(1) as u64,
        Height: height.max(1),
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_NONE,
        ..Default::default()
    };
    let mut res: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &hp,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut res,
        )
    }
    .map_err(|e| format!("Create tex2d failed: {e}"))?;
    Ok(res.unwrap())
}

#[allow(clippy::too_many_arguments)]
fn record_texture_upload(
    device: &ID3D12Device,
    cmd_list: &ID3D12GraphicsCommandList,
    frame: &mut FrameCtx,
    dst_tex: &ID3D12Resource,
    width: u32,
    height: u32,
    rgba: &[u8],
    current_state: D3D12_RESOURCE_STATES,
) -> Result<(), String> {
    if current_state != D3D12_RESOURCE_STATE_COPY_DEST {
        transition_barrier(cmd_list, dst_tex, current_state, D3D12_RESOURCE_STATE_COPY_DEST);
    }

    let row_bytes = (width as usize) * 4;
    let aligned_pitch = (row_bytes + D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize - 1)
        & !(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize - 1);
    let total = aligned_pitch * (height as usize);
    let (offset, cpu_ptr, _) = frame.alloc_upload(device, total, D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize)?;

    unsafe {
        for y in 0..height as usize {
            ptr::copy_nonoverlapping(
                rgba.as_ptr().add(y * row_bytes),
                cpu_ptr.add(y * aligned_pitch),
                row_bytes,
            );
        }
    }

    let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(dst_tex.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    let src_loc = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(frame.upload_buf.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: offset,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    Width: width,
                    Height: height,
                    Depth: 1,
                    RowPitch: aligned_pitch as u32,
                },
            },
        },
    };
    unsafe {
        cmd_list.CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, None);
        drop(ManuallyDrop::into_inner(dst_loc.pResource));
        drop(ManuallyDrop::into_inner(src_loc.pResource));
    }

    transition_barrier(
        cmd_list,
        dst_tex,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    );
    Ok(())
}

fn transition_barrier(
    cmd_list: &ID3D12GraphicsCommandList,
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) {
    if before == after {
        return;
    }
    let barriers = [D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(Some(resource.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }];
    unsafe {
        cmd_list.ResourceBarrier(&barriers);
        let [b] = barriers;
        let trans = ManuallyDrop::into_inner(b.Anonymous.Transition);
        drop(ManuallyDrop::into_inner(trans.pResource));
    }
}

#[cfg(not(p2l_player_precompiled_shaders))]
fn compile_hlsl(source: &str, entry: &str, target: &str) -> Result<ID3DBlob, String> {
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
                let s = std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
                String::from_utf8_lossy(s).into_owned()
            })
            .unwrap_or_else(|| format!("{res:?}"));
        return Err(format!("HLSL compile ({entry}/{target}) failed: {msg}"));
    }
    Ok(code.unwrap())
}

#[cfg(not(p2l_player_precompiled_shaders))]
fn blob_bytecode(blob: &ID3DBlob) -> D3D12_SHADER_BYTECODE {
    unsafe {
        D3D12_SHADER_BYTECODE {
            pShaderBytecode: blob.GetBufferPointer(),
            BytecodeLength: blob.GetBufferSize(),
        }
    }
}

#[cfg(p2l_player_precompiled_shaders)]
fn slice_bytecode(bytes: &'static [u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE {
        pShaderBytecode: bytes.as_ptr() as *const _,
        BytecodeLength: bytes.len(),
    }
}

#[cfg(not(p2l_player_precompiled_shaders))]
const SHADERS_HLSL: &str = include_str!("shaders.hlsl");

fn create_pipelines(
    device: &ID3D12Device,
) -> Result<(ID3D12RootSignature, ID3D12PipelineState, ID3D12PipelineState, ID3D12PipelineState), String> {
    let srv_range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let root_params = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                    Num32BitValues: 4,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 1,
                    pDescriptorRanges: &srv_range,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
    ];
    let static_sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MipLODBias: 0.0,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        BorderColor: D3D12_STATIC_BORDER_COLOR_TRANSPARENT_BLACK,
        MinLOD: 0.0,
        MaxLOD: D3D12_FLOAT32_MAX,
        ShaderRegister: 0,
        RegisterSpace: 0,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
    };
    let rs_desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: root_params.len() as u32,
        pParameters: root_params.as_ptr(),
        NumStaticSamplers: 1,
        pStaticSamplers: &static_sampler,
        Flags: D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
    };

    let mut sig_blob: Option<ID3DBlob> = None;
    let mut err_blob: Option<ID3DBlob> = None;
    unsafe { D3D12SerializeRootSignature(&rs_desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut sig_blob, Some(&mut err_blob)) }
        .map_err(|e| format!("SerializeRootSignature failed: {e}"))?;
    let sig_blob = sig_blob.unwrap();
    let root_sig: ID3D12RootSignature = unsafe {
        let slice = std::slice::from_raw_parts(sig_blob.GetBufferPointer() as *const u8, sig_blob.GetBufferSize());
        device.CreateRootSignature(0, slice)
    }
    .map_err(|e| format!("CreateRootSignature failed: {e}"))?;

    #[cfg(not(p2l_player_precompiled_shaders))]
    let (vs_ui_b, ps_ui_b, vs_quad_b, ps_blit_b, ps_checker_b) = (
        compile_hlsl(SHADERS_HLSL, "vs_ui", "vs_5_0")?,
        compile_hlsl(SHADERS_HLSL, "ps_ui", "ps_5_0")?,
        compile_hlsl(SHADERS_HLSL, "vs_quad", "vs_5_0")?,
        compile_hlsl(SHADERS_HLSL, "ps_blit", "ps_5_0")?,
        compile_hlsl(SHADERS_HLSL, "ps_checker", "ps_5_0")?,
    );
    #[cfg(not(p2l_player_precompiled_shaders))]
    let (bc_vs_ui, bc_ps_ui, bc_vs_quad, bc_ps_blit, bc_ps_checker) = (
        blob_bytecode(&vs_ui_b),
        blob_bytecode(&ps_ui_b),
        blob_bytecode(&vs_quad_b),
        blob_bytecode(&ps_blit_b),
        blob_bytecode(&ps_checker_b),
    );
    #[cfg(p2l_player_precompiled_shaders)]
    let (bc_vs_ui, bc_ps_ui, bc_vs_quad, bc_ps_blit, bc_ps_checker) = (
        slice_bytecode(include_bytes!(concat!(env!("OUT_DIR"), "/vs_ui.dxbc"))),
        slice_bytecode(include_bytes!(concat!(env!("OUT_DIR"), "/ps_ui.dxbc"))),
        slice_bytecode(include_bytes!(concat!(env!("OUT_DIR"), "/vs_quad.dxbc"))),
        slice_bytecode(include_bytes!(concat!(env!("OUT_DIR"), "/ps_blit.dxbc"))),
        slice_bytecode(include_bytes!(concat!(env!("OUT_DIR"), "/ps_checker.dxbc"))),
    );

    let premul_blend = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        LogicOpEnable: false.into(),
        SrcBlend: D3D12_BLEND_ONE,
        DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ONE,
        DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let opaque_blend = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: false.into(),
        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
        ..Default::default()
    };

    let mut raster = D3D12_RASTERIZER_DESC {
        FillMode: D3D12_FILL_MODE_SOLID,
        CullMode: D3D12_CULL_MODE_NONE,
        DepthClipEnable: false.into(),
        ..Default::default()
    };
    raster.FrontCounterClockwise = false.into();

    let pos_sem = std::ffi::CString::new("POSITION").unwrap();
    let uv_sem = std::ffi::CString::new("TEXCOORD").unwrap();
    let col_sem = std::ffi::CString::new("COLOR").unwrap();
    let input_elems = [
        D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(pos_sem.as_ptr() as *const u8),
            SemanticIndex: 0,
            Format: DXGI_FORMAT_R32G32_FLOAT,
            InputSlot: 0,
            AlignedByteOffset: 0,
            InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        },
        D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(uv_sem.as_ptr() as *const u8),
            SemanticIndex: 0,
            Format: DXGI_FORMAT_R32G32_FLOAT,
            InputSlot: 0,
            AlignedByteOffset: 8,
            InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        },
        D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(col_sem.as_ptr() as *const u8),
            SemanticIndex: 0,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            InputSlot: 0,
            AlignedByteOffset: 16,
            InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        },
    ];

    let mut rtv_formats = [DXGI_FORMAT_UNKNOWN; 8];
    rtv_formats[0] = DXGI_FORMAT_B8G8R8A8_UNORM;

    let mut ui_blend = D3D12_BLEND_DESC::default();
    ui_blend.RenderTarget[0] = premul_blend;

    let ui_desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root_sig.clone())),
        VS: bc_vs_ui,
        PS: bc_ps_ui,
        BlendState: ui_blend,
        SampleMask: u32::MAX,
        RasterizerState: raster,
        InputLayout: D3D12_INPUT_LAYOUT_DESC {
            pInputElementDescs: input_elems.as_ptr(),
            NumElements: input_elems.len() as u32,
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: rtv_formats,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let pso_ui: ID3D12PipelineState = unsafe { device.CreateGraphicsPipelineState(&ui_desc) }
        .map_err(|e| format!("CreateGraphicsPipelineState(ui) failed: {e}"))?;
    drop(ManuallyDrop::into_inner(ui_desc.pRootSignature));

    let blit_desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root_sig.clone())),
        VS: bc_vs_quad,
        PS: bc_ps_blit,
        BlendState: ui_blend,
        SampleMask: u32::MAX,
        RasterizerState: raster,
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: rtv_formats,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let pso_blit: ID3D12PipelineState = unsafe { device.CreateGraphicsPipelineState(&blit_desc) }
        .map_err(|e| format!("CreateGraphicsPipelineState(blit) failed: {e}"))?;
    drop(ManuallyDrop::into_inner(blit_desc.pRootSignature));

    let mut checker_blend = D3D12_BLEND_DESC::default();
    checker_blend.RenderTarget[0] = opaque_blend;
    let checker_desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root_sig.clone())),
        VS: bc_vs_quad,
        PS: bc_ps_checker,
        BlendState: checker_blend,
        SampleMask: u32::MAX,
        RasterizerState: raster,
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: rtv_formats,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let pso_checker: ID3D12PipelineState = unsafe { device.CreateGraphicsPipelineState(&checker_desc) }
        .map_err(|e| format!("CreateGraphicsPipelineState(checker) failed: {e}"))?;
    drop(ManuallyDrop::into_inner(checker_desc.pRootSignature));

    Ok((root_sig, pso_ui, pso_blit, pso_checker))
}
