use crate::player::{BackgroundMode, LoadedRig};
use crate::textures::DecodedPage;
use winit::window::Window;

#[cfg(target_os = "windows")]
mod d3d12;
#[cfg(target_os = "macos")]
mod metal;
#[cfg(all(unix, not(target_os = "macos")))]
mod gl;

pub struct RenderFrameParams<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels_per_point: f32,
    pub background: BackgroundMode,
    pub dark_theme: bool,
    pub rig: Option<&'a LoadedRig>,
    pub draw_scale: f32,
    pub draw_offset_x: f32,
    pub draw_offset_y: f32,
    pub egui_textures_delta: &'a egui::TexturesDelta,
    pub egui_primitives: &'a [egui::ClippedPrimitive],
}

#[cfg(target_os = "windows")]
type InnerRenderer = d3d12::D3d12Renderer;
#[cfg(target_os = "macos")]
type InnerRenderer = metal::MetalRenderer;
#[cfg(all(unix, not(target_os = "macos")))]
type InnerRenderer = gl::GlRenderer;

pub struct PreinitGpu {
    #[cfg(target_os = "windows")]
    handle: Option<std::thread::JoinHandle<Result<d3d12::D3d12Core, String>>>,
    #[cfg(target_os = "macos")]
    handle: Option<std::thread::JoinHandle<Result<metal::MetalCore, String>>>,
}

impl PreinitGpu {
    /// Starts window-independent GPU device, pipeline, and `p2l_gpu` initialization on a
    /// background thread at process start so it overlaps with event loop & window creation.
    pub fn start() -> Self {
        #[cfg(target_os = "windows")]
        {
            let handle = std::thread::spawn(d3d12::D3d12Core::new);
            Self {
                handle: Some(handle),
            }
        }
        #[cfg(target_os = "macos")]
        {
            let handle = std::thread::spawn(metal::MetalCore::new);
            Self {
                handle: Some(handle),
            }
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            Self {}
        }
    }
}

pub struct Renderer {
    inner: InnerRenderer,
}

impl Renderer {
    pub fn new(window: &Window, width: u32, height: u32, preinit: Option<PreinitGpu>) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        let inner = {
            let core = match preinit.and_then(|mut p| p.handle.take()) {
                Some(h) => h
                    .join()
                    .map_err(|_| "GPU pre-init thread panicked".to_string())??,
                None => d3d12::D3d12Core::new()?,
            };
            d3d12::D3d12Renderer::from_core(core, window, width, height)?
        };
        #[cfg(target_os = "macos")]
        let inner = {
            let core = match preinit.and_then(|mut p| p.handle.take()) {
                Some(h) => h
                    .join()
                    .map_err(|_| "GPU pre-init thread panicked".to_string())??,
                None => metal::MetalCore::new()?,
            };
            metal::MetalRenderer::from_core(core, window, width, height)?
        };
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let inner = {
            let _ = preinit;
            InnerRenderer::new(window, width, height)?
        };
        Ok(Self { inner })
    }

    pub fn backend_name(&self) -> String {
        self.inner.backend_name()
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.inner.resize(width, height);
    }

    pub fn upload_rig_pages(&mut self, pages: &[Option<DecodedPage>]) {
        self.inner.upload_rig_pages(pages);
    }

    pub fn render(&mut self, params: RenderFrameParams<'_>) -> Result<(), String> {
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
