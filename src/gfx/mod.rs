use crate::player::{BackgroundMode, LoadedRig};
use crate::textures::DecodedPage;
use winit::window::Window;

#[cfg(target_os = "windows")]
mod d3d11;
#[cfg(target_os = "windows")]
mod d3d12;
#[cfg(target_os = "macos")]
mod metal;
#[cfg(all(unix, not(target_os = "macos")))]
mod gl;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RequestedBackend {
    #[default]
    Auto,
    D3d12,
    D3d11,
    Metal,
    OpenGl,
    Vulkan,
    Software,
}

impl RequestedBackend {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "d3d12" | "dx12" => Ok(Self::D3d12),
            "d3d11" | "dx11" => Ok(Self::D3d11),
            "metal" | "mtl" => Ok(Self::Metal),
            "opengl" | "gl" => Ok(Self::OpenGl),
            "vulkan" | "vk" => Ok(Self::Vulkan),
            "software" | "sw" | "cpu" => Ok(Self::Software),
            other => Err(format!(
                "Invalid --backend value '{other}' (expected one of: auto, d3d12, d3d11, metal, opengl, vulkan, software)"
            )),
        }
    }

    #[allow(dead_code)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::D3d12 => "d3d12",
            Self::D3d11 => "d3d11",
            Self::Metal => "metal",
            Self::OpenGl => "opengl",
            Self::Vulkan => "vulkan",
            Self::Software => "software",
        }
    }
}

/// Opaque handle to an uploaded set of `p2l_gpu` texture pages owned by [`Renderer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RigTextureSetId(pub u64);

/// One Live2D model draw request for the current frame (1 fullscreen item in single view,
/// or N visible tile items in tiled grid view).
pub struct RigDrawItem<'a> {
    pub rig: &'a LoadedRig,
    pub texture_set: RigTextureSetId,
    /// Monotonic pose revision for this rig. Persistent tile render caches skip calling
    /// `p2l_gpu_draw_rig` when `(pose_gen, dst_w, dst_h)` already matches the cached GPU texture!
    pub pose_gen: u64,
    /// Unclipped destination rect on the window backbuffer in physical pixels `[x, y, w, h]`.
    pub dst_rect: [f32; 4],
    /// Hardware clip rect in physical pixels `[left, top, right, bottom]`.
    pub clip_rect: [i32; 4],
    pub draw_scale: f32,
    pub draw_offset_x: f32,
    pub draw_offset_y: f32,
    pub msaa_samples: u32,
}

pub struct RenderFrameParams<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels_per_point: f32,
    pub background: BackgroundMode,
    pub dark_theme: bool,
    pub rig_draws: &'a [RigDrawItem<'a>],
    pub egui_textures_delta: &'a egui::TexturesDelta,
    pub egui_primitives: &'a [egui::ClippedPrimitive],
}

/// Computes a strictly in-bounds physical viewport `[vx, vy, vw, vh]` and corresponding `ps_blit`
/// UV parameters `[u_span, v_span, u_origin, v_origin]` for a possibly partially-scrolled tile.
pub(crate) fn compute_clipped_blit(
    dst_rect: [f32; 4],
    clip_rect: [i32; 4],
    screen_w: u32,
    screen_h: u32,
    u_max: f32,
    v_max: f32,
) -> Option<([f32; 4], [f32; 4])> {
    let [dx, dy, dw, dh] = dst_rect;
    if dw <= 0.5 || dh <= 0.5 || screen_w == 0 || screen_h == 0 {
        return None;
    }
    let x0 = (dx.floor() as i32).max(clip_rect[0]).max(0);
    let y0 = (dy.floor() as i32).max(clip_rect[1]).max(0);
    let x1 = ((dx + dw).ceil() as i32)
        .min(clip_rect[2])
        .min(screen_w as i32);
    let y1 = ((dy + dh).ceil() as i32)
        .min(clip_rect[3])
        .min(screen_h as i32);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let vx = x0 as f32;
    let vy = y0 as f32;
    let vw = (x1 - x0) as f32;
    let vh = (y1 - y0) as f32;

    let u0 = ((vx - dx) / dw) * u_max;
    let v0 = ((vy - dy) / dh) * v_max;
    let u_span = (vw / dw) * u_max;
    let v_span = (vh / dh) * v_max;
    Some(([vx, vy, vw, vh], [u_span, v_span, u0, v0]))
}

#[cfg(target_os = "windows")]
enum InnerRenderer {
    D3d12(d3d12::D3d12Renderer),
    D3d11(d3d11::D3d11Renderer),
}

#[cfg(target_os = "macos")]
type InnerRenderer = metal::MetalRenderer;
#[cfg(all(unix, not(target_os = "macos")))]
type InnerRenderer = gl::GlRenderer;

#[cfg(target_os = "windows")]
enum WinPreinitHandle {
    D3d12(std::thread::JoinHandle<Result<d3d12::D3d12Core, String>>),
    D3d11(std::thread::JoinHandle<Result<d3d11::D3d11Core, String>>),
}

pub struct PreinitGpu {
    #[cfg(target_os = "windows")]
    handle: Option<WinPreinitHandle>,
    #[cfg(target_os = "macos")]
    handle: Option<std::thread::JoinHandle<Result<metal::MetalCore, String>>>,
}

impl PreinitGpu {
    /// Starts window-independent GPU device, pipeline, and `p2l_gpu` initialization on a
    /// background thread at process start so it overlaps with event loop & window creation.
    pub fn start(requested: RequestedBackend) -> Self {
        #[cfg(target_os = "windows")]
        {
            let handle = match requested {
                RequestedBackend::Auto | RequestedBackend::D3d12 => {
                    Some(WinPreinitHandle::D3d12(std::thread::spawn(d3d12::D3d12Core::new)))
                }
                RequestedBackend::D3d11 => Some(WinPreinitHandle::D3d11(std::thread::spawn(|| {
                    d3d11::D3d11Core::new(d3d11::D3d11HostMode::D3d11ZeroCopy)
                }))),
                RequestedBackend::Vulkan => Some(WinPreinitHandle::D3d11(std::thread::spawn(|| {
                    d3d11::D3d11Core::new(d3d11::D3d11HostMode::Vulkan)
                }))),
                RequestedBackend::Software => {
                    Some(WinPreinitHandle::D3d11(std::thread::spawn(|| {
                        d3d11::D3d11Core::new(d3d11::D3d11HostMode::Software)
                    })))
                }
                RequestedBackend::Metal | RequestedBackend::OpenGl => None,
            };
            Self { handle }
        }
        #[cfg(target_os = "macos")]
        {
            let handle = match requested {
                RequestedBackend::Auto | RequestedBackend::Metal => {
                    Some(std::thread::spawn(metal::MetalCore::new))
                }
                _ => None,
            };
            Self { handle }
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let _ = requested;
            Self {}
        }
    }
}

pub struct Renderer {
    inner: InnerRenderer,
}

impl Renderer {
    pub fn new(
        window: &Window,
        width: u32,
        height: u32,
        requested: RequestedBackend,
        preinit: Option<PreinitGpu>,
    ) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        let inner = {
            let handle = preinit.and_then(|mut p| p.handle.take());
            match requested {
                RequestedBackend::Auto => {
                    // 1. Try pre-initialized D3D12 (zero cold-start regression).
                    let d3d12_res = match handle {
                        Some(WinPreinitHandle::D3d12(h)) => h
                            .join()
                            .map_err(|_| "D3D12 pre-init thread panicked".to_string())
                            .and_then(|r| r),
                        _ => d3d12::D3d12Core::new(),
                    }
                    .and_then(|core| d3d12::D3d12Renderer::from_core(core, window, width, height));

                    match d3d12_res {
                        Ok(r) => InnerRenderer::D3d12(r),
                        Err(d3d12_err) => {
                            // 2. Automatic hardware fallback to Direct3D 11 + DirectComposition.
                            let d3d11_res = d3d11::D3d11Core::new(d3d11::D3d11HostMode::D3d11ZeroCopy)
                                .and_then(|core| {
                                    d3d11::D3d11Renderer::from_core(core, window, width, height)
                                });
                            match d3d11_res {
                                Ok(r) => InnerRenderer::D3d11(r),
                                Err(d3d11_err) => {
                                    // 3. Final fallback to CPU Software renderer on DirectComposition.
                                    let sw_core = d3d11::D3d11Core::new(d3d11::D3d11HostMode::Software)
                                        .map_err(|sw_err| {
                                            format!(
                                                "All Windows backends failed — D3D12: {d3d12_err}; D3D11: {d3d11_err}; Software: {sw_err}"
                                            )
                                        })?;
                                    InnerRenderer::D3d11(d3d11::D3d11Renderer::from_core(
                                        sw_core, window, width, height,
                                    )?)
                                }
                            }
                        }
                    }
                }
                RequestedBackend::D3d12 => {
                    let core = match handle {
                        Some(WinPreinitHandle::D3d12(h)) => h
                            .join()
                            .map_err(|_| "D3D12 pre-init thread panicked".to_string())??,
                        _ => d3d12::D3d12Core::new()?,
                    };
                    InnerRenderer::D3d12(d3d12::D3d12Renderer::from_core(core, window, width, height)?)
                }
                RequestedBackend::D3d11 => {
                    let core = match handle {
                        Some(WinPreinitHandle::D3d11(h)) => h
                            .join()
                            .map_err(|_| "D3D11 pre-init thread panicked".to_string())??,
                        _ => d3d11::D3d11Core::new(d3d11::D3d11HostMode::D3d11ZeroCopy)?,
                    };
                    InnerRenderer::D3d11(d3d11::D3d11Renderer::from_core(core, window, width, height)?)
                }
                RequestedBackend::Vulkan => {
                    let core = match handle {
                        Some(WinPreinitHandle::D3d11(h)) => h
                            .join()
                            .map_err(|_| "Vulkan pre-init thread panicked".to_string())??,
                        _ => d3d11::D3d11Core::new(d3d11::D3d11HostMode::Vulkan)?,
                    };
                    InnerRenderer::D3d11(d3d11::D3d11Renderer::from_core(core, window, width, height)?)
                }
                RequestedBackend::Software => {
                    let core = match handle {
                        Some(WinPreinitHandle::D3d11(h)) => h
                            .join()
                            .map_err(|_| "Software pre-init thread panicked".to_string())??,
                        _ => d3d11::D3d11Core::new(d3d11::D3d11HostMode::Software)?,
                    };
                    InnerRenderer::D3d11(d3d11::D3d11Renderer::from_core(core, window, width, height)?)
                }
                RequestedBackend::Metal => {
                    return Err("Backend 'metal' is only available on macOS/iOS".to_string());
                }
                RequestedBackend::OpenGl => {
                    return Err(
                        "Backend 'opengl' is only available on Linux/Unix in p2l-player; use --backend=d3d12, d3d11, vulkan, or software on Windows"
                            .to_string(),
                    );
                }
            }
        };
        #[cfg(target_os = "macos")]
        let inner = {
            match requested {
                RequestedBackend::Auto | RequestedBackend::Metal => {
                    let core = match preinit.and_then(|mut p| p.handle.take()) {
                        Some(h) => h
                            .join()
                            .map_err(|_| "GPU pre-init thread panicked".to_string())??,
                        None => metal::MetalCore::new()?,
                    };
                    metal::MetalRenderer::from_core(core, window, width, height)?
                }
                other => {
                    return Err(format!(
                        "Backend '{}' is not supported on macOS in p2l-player (use --backend=auto or --backend=metal)",
                        other.as_str()
                    ));
                }
            }
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        let inner = {
            let _ = preinit;
            gl::GlRenderer::new(window, width, height, requested)?
        };
        Ok(Self { inner })
    }

    pub fn backend_name(&self) -> String {
        #[cfg(target_os = "windows")]
        match &self.inner {
            InnerRenderer::D3d12(r) => r.backend_name(),
            InnerRenderer::D3d11(r) => r.backend_name(),
        }
        #[cfg(not(target_os = "windows"))]
        self.inner.backend_name()
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        #[cfg(target_os = "windows")]
        match &mut self.inner {
            InnerRenderer::D3d12(r) => r.resize(width, height),
            InnerRenderer::D3d11(r) => r.resize(width, height),
        }
        #[cfg(not(target_os = "windows"))]
        self.inner.resize(width, height);
    }

    pub fn upload_rig_texture_set(&mut self, pages: &[Option<DecodedPage>]) -> RigTextureSetId {
        #[cfg(target_os = "windows")]
        match &mut self.inner {
            InnerRenderer::D3d12(r) => r.upload_rig_texture_set(pages),
            InnerRenderer::D3d11(r) => r.upload_rig_texture_set(pages),
        }
        #[cfg(not(target_os = "windows"))]
        self.inner.upload_rig_texture_set(pages)
    }

    pub fn free_rig_texture_set(&mut self, id: RigTextureSetId) {
        #[cfg(target_os = "windows")]
        match &mut self.inner {
            InnerRenderer::D3d12(r) => r.free_rig_texture_set(id),
            InnerRenderer::D3d11(r) => r.free_rig_texture_set(id),
        }
        #[cfg(not(target_os = "windows"))]
        self.inner.free_rig_texture_set(id);
    }

    pub fn release_grid_targets(&mut self) {
        #[cfg(target_os = "windows")]
        match &mut self.inner {
            InnerRenderer::D3d12(r) => r.release_grid_targets(),
            InnerRenderer::D3d11(r) => r.release_grid_targets(),
        }
        #[cfg(not(target_os = "windows"))]
        self.inner.release_grid_targets();
    }

    pub fn render(&mut self, params: RenderFrameParams<'_>) -> Result<bool, String> {
        #[cfg(target_os = "windows")]
        match &mut self.inner {
            InnerRenderer::D3d12(r) => r.render(params),
            InnerRenderer::D3d11(r) => r.render(params),
        }
        #[cfg(not(target_os = "windows"))]
        self.inner.render(params)
    }
}

/// Converts an `egui::ImageData` into premultiplied RGBA8 bytes.
#[allow(dead_code)]
pub(crate) fn egui_image_to_rgba_premul(image: &egui::ImageData) -> (u32, u32, Vec<u8>) {
    match image {
        egui::ImageData::Color(c) => {
            let w = c.size[0] as u32;
            let h = c.size[1] as u32;
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for p in &c.pixels {
                out.extend_from_slice(&p.to_array());
            }
            (w, h, out)
        }
        egui::ImageData::Font(f) => {
            let w = f.size[0] as u32;
            let h = f.size[1] as u32;
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for p in f.srgba_pixels(None) {
                out.extend_from_slice(&p.to_array());
            }
            (w, h, out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{compute_clipped_blit, RequestedBackend};

    #[test]
    fn requested_backend_parses_all_variants_case_insensitively() {
        assert_eq!(RequestedBackend::parse("auto").unwrap(), RequestedBackend::Auto);
        assert_eq!(RequestedBackend::parse("D3D12").unwrap(), RequestedBackend::D3d12);
        assert_eq!(RequestedBackend::parse("d3d11").unwrap(), RequestedBackend::D3d11);
        assert_eq!(RequestedBackend::parse("Metal").unwrap(), RequestedBackend::Metal);
        assert_eq!(RequestedBackend::parse("opengl").unwrap(), RequestedBackend::OpenGl);
        assert_eq!(RequestedBackend::parse("vulkan").unwrap(), RequestedBackend::Vulkan);
        assert_eq!(RequestedBackend::parse("software").unwrap(), RequestedBackend::Software);
        assert!(RequestedBackend::parse("bogus").is_err());
    }

    #[test]
    fn compute_clipped_blit_handles_partial_scroll_and_culling() {
        // Tile shifted above top clip boundary by half its height.
        let (vp, uv) = compute_clipped_blit(
            [100.0, -50.0, 200.0, 200.0],
            [0, 50, 800, 600],
            800,
            600,
            0.8,
            0.8,
        )
        .unwrap();
        assert_eq!(vp, [100.0, 50.0, 200.0, 100.0]);
        assert!((uv[0] - 0.8).abs() < 1e-5);
        assert!((uv[1] - 0.4).abs() < 1e-5);
        assert!((uv[2] - 0.0).abs() < 1e-5);
        assert!((uv[3] - 0.4).abs() < 1e-5);

        // Fully clipped tile returns None.
        assert!(compute_clipped_blit(
            [100.0, -300.0, 200.0, 200.0],
            [0, 50, 800, 600],
            800,
            600,
            1.0,
            1.0,
        )
        .is_none());
    }
}
