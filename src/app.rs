use crate::gfx::{PreinitGpu, RenderFrameParams, Renderer, RequestedBackend, RigDrawItem};
use crate::grid::{GridLoaderPool, GridTileLoadMsg};
use crate::i18n;
use crate::player::{self, LoadedRig, PlayerState, ViewMode};
use crate::scanner::{self, ModelEntry, ScanSummary};
use crate::ui;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Icon, Window, WindowAttributes, WindowId, WindowLevel};

const WINDOW_ICON_PNG: &[u8] = include_bytes!("../assets/icons/p2l-player-64.png");

fn load_window_icon() -> Option<Icon> {
    let decoded = p2l_runtime::png::decode(WINDOW_ICON_PNG)?;
    Icon::from_rgba(decoded.rgba, decoded.width, decoded.height).ok()
}

#[derive(Clone, Debug)]
pub struct LaunchConfig {
    pub initial_model: Option<PathBuf>,
    pub start_grid: bool,
    pub start_transparent: bool,
    pub start_topmost: bool,
    pub backend: RequestedBackend,
}

pub enum AppEvent {
    CubismReady(u32),
    RigLoaded(PathBuf, Result<LoadedRig, String>),
    CjkFontLoaded(Vec<u8>),
    ScanBatch { scan_gen: u64, batch: Vec<ModelEntry> },
    ScanFinished { scan_gen: u64, summary: ScanSummary, auto_single: bool },
    GridTileLoaded(GridTileLoadMsg),
}

#[derive(Default)]
struct EarlyStartupSlot {
    cubism_ver: Option<u32>,
    finished_rig: Option<(PathBuf, Result<LoadedRig, String>)>,
    proxy: Option<EventLoopProxy<AppEvent>>,
}

pub struct EarlyStartupHandle {
    slot: Arc<Mutex<EarlyStartupSlot>>,
}

/// Spawns Cubism Core discovery and (if given) initial model loading immediately at process start,
/// overlapping disk I/O + PNG decoding with `EventLoop::build()`, window creation, and D3D12 init.
pub fn start_early_startup(initial_model: Option<PathBuf>) -> EarlyStartupHandle {
    let slot = Arc::new(Mutex::new(EarlyStartupSlot::default()));
    let worker_slot = slot.clone();
    std::thread::spawn(move || {
        let t_cubism = Instant::now();
        let ver = player::init_cubism_core_auto();
        crate::prof::span_ms("early:init_cubism_core", t_cubism);

        {
            let mut guard = worker_slot.lock().unwrap();
            if let Some(proxy) = guard.proxy.as_ref() {
                let _ = proxy.send_event(AppEvent::CubismReady(ver));
            } else {
                guard.cubism_ver = Some(ver);
            }
        }

        if let Some(path) = initial_model {
            let res = LoadedRig::load_from_path(&path);
            let mut guard = worker_slot.lock().unwrap();
            if let Some(proxy) = guard.proxy.as_ref() {
                let _ = proxy.send_event(AppEvent::RigLoaded(path, res));
            } else {
                guard.finished_rig = Some((path, res));
            }
        }
    });
    EarlyStartupHandle { slot }
}

pub struct PlayerApp {
    early: Option<EarlyStartupHandle>,
    preinit_gpu: Option<PreinitGpu>,
    requested_backend: RequestedBackend,
    initial_grid_dir: Option<PathBuf>,
    proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    grid_loader: Option<GridLoaderPool>,
    pending_grid_uploads: Vec<(u64, usize, u32, LoadedRig)>,
    pending_grid_upload_indices: HashSet<usize>,
    ctrl_held: bool,
    egui_ctx: egui::Context,
    egui_winit: Option<egui_winit::State>,
    state: PlayerState,
    pending_cjk_font: Option<Vec<u8>>,
    prewarm_egui_delta: Option<egui::TexturesDelta>,
    first_frame_presented: bool,

    last_frame: Instant,
    last_click_time: Instant,
    cursor_phys: Option<(f32, f32)>,
    press_origin: Option<(f32, f32)>,
    dragging_canvas: bool,
    panning_canvas: bool,
    window_drag_started: bool,
    needs_redraw: bool,
}

impl PlayerApp {
    pub fn new(
        config: LaunchConfig,
        proxy: EventLoopProxy<AppEvent>,
        early: EarlyStartupHandle,
        preinit_gpu: PreinitGpu,
    ) -> Self {
        let mut state = PlayerState::default();
        let initial_grid_dir = if config.start_grid {
            config.initial_model.clone().filter(|p| p.is_dir())
        } else {
            None
        };
        if initial_grid_dir.is_none() {
            state.loading_path = config.initial_model;
        }
        if config.start_topmost {
            state.always_on_top = true;
        }
        if config.start_transparent {
            state.set_transparent_desktop(true);
        }

        let egui_ctx = egui::Context::default();
        ui::theme::apply_theme(&egui_ctx, state.dark_theme);

        // Load system CJK fallback font off the cold-start critical path.
        let font_proxy = proxy.clone();
        std::thread::spawn(move || {
            if let Some(bytes) = ui::theme::load_system_cjk_font_bytes() {
                let _ = font_proxy.send_event(AppEvent::CjkFontLoaded(bytes));
            }
        });

        Self {
            early: Some(early),
            preinit_gpu: Some(preinit_gpu),
            requested_backend: config.backend,
            initial_grid_dir,
            proxy,
            window: None,
            renderer: None,
            grid_loader: None,
            pending_grid_uploads: Vec::new(),
            pending_grid_upload_indices: HashSet::new(),
            ctrl_held: false,
            egui_ctx,
            egui_winit: None,
            state,
            pending_cjk_font: None,
            prewarm_egui_delta: None,
            first_frame_presented: false,
            last_frame: Instant::now(),
            last_click_time: Instant::now() - Duration::from_secs(5),
            cursor_phys: None,
            press_origin: None,
            dragging_canvas: false,
            panning_canvas: false,
            window_drag_started: false,
            needs_redraw: true,
        }
    }

    fn handle_rig_loaded(&mut self, path: PathBuf, result: Result<LoadedRig, String>) {
        match result {
            Ok(mut rig) => {
                let t_up = Instant::now();
                if let Some(renderer) = self.renderer.as_mut() {
                    if let Some(old_tex) = self.state.single_tex_set.take() {
                        renderer.free_rig_texture_set(old_tex);
                    }
                    let pages = std::mem::take(&mut rig.pending_pages);
                    self.state.single_tex_set = Some(renderer.upload_rig_texture_set(&pages));
                }
                crate::prof::span_ms("rig_loaded:upload_rig_pages", t_up);
                if let Some(window) = self.window.as_ref() {
                    window.set_title(&format!("p2l-player — {}", rig.meta.display_name));
                }
                self.state.install_rig(rig);
                self.state.view_mode = ViewMode::Single;
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.release_grid_targets();
                }
                self.needs_redraw = true;
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            Err(err) => {
                if path.is_dir() {
                    self.state.loading_path = None;
                    self.start_folder_scan(path, false);
                    return;
                }
                let s = i18n::tr(self.state.language);
                self.state.loading_path = None;
                self.state.status_message = Some(format!(
                    "{} {}: {err}",
                    s.load_failed_prefix,
                    path.file_name()
                        .map(|x| x.to_string_lossy().into_owned())
                        .unwrap_or_default()
                ));
                self.needs_redraw = true;
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
        }
    }

    fn ensure_grid_loader(&mut self) {
        if self.grid_loader.is_some() {
            return;
        }
        let proxy = self.proxy.clone();
        self.grid_loader = Some(GridLoaderPool::new(move |msg| {
            let _ = proxy.send_event(AppEvent::GridTileLoaded(msg));
        }));
    }

    fn start_folder_scan(&mut self, dir: PathBuf, auto_single_if_one: bool) {
        self.ensure_grid_loader();
        if let Some(loader) = self.grid_loader.as_ref() {
            loader.clear();
        }
        self.pending_grid_uploads.clear();
        self.pending_grid_upload_indices.clear();
        let (scan_gen, cancel) = self.state.grid.begin_scan(dir.clone());
        self.flush_evicted_grid_textures();
        self.state.view_mode = ViewMode::Grid;
        self.state.status_message = None;
        if let Some(window) = self.window.as_ref() {
            let name = dir
                .file_name()
                .map(|x| x.to_string_lossy().into_owned())
                .unwrap_or_else(|| dir.display().to_string());
            window.set_title(&format!("p2l-player — {name}"));
        }

        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let batch_proxy = proxy.clone();
            let summary = scanner::scan_models_recursive(&dir, &cancel, move |batch| {
                let _ = batch_proxy.send_event(AppEvent::ScanBatch { scan_gen, batch });
            });
            let _ = proxy.send_event(AppEvent::ScanFinished {
                scan_gen,
                summary,
                auto_single: auto_single_if_one,
            });
        });

        self.needs_redraw = true;
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
    }

    fn drain_pending_grid_uploads(&mut self) {
        if self.pending_grid_uploads.is_empty() {
            return;
        }
        let cur_gen = self.state.grid.scan_gen;
        let mut kept_visible = Vec::new();
        let mut kept_prefetch = Vec::new();
        for (gen, idx, tex_max_dim, rig) in self.pending_grid_uploads.drain(..) {
            if gen != cur_gen {
                self.pending_grid_upload_indices.remove(&idx);
                continue;
            }
            if self.state.grid.is_entry_visible(idx) {
                kept_visible.push((gen, idx, tex_max_dim, rig));
            } else if self.state.grid.is_entry_wanted(idx) {
                kept_prefetch.push((gen, idx, tex_max_dim, rig));
            } else {
                // Scrolled far past before upload started: drop without touching GPU.
                self.pending_grid_upload_indices.remove(&idx);
            }
        }

        // Tight 2.5ms per-frame GPU upload budget keeps frame time <4ms (>240 FPS) even while
        // streaming 200 brand-new tiles at 20 columns (uploading 1–8 compact tiles per frame).
        let upload_start = Instant::now();
        let budget = Duration::from_micros(2500);
        let mut uploaded_visible = 0usize;
        let mut vis_iter = kept_visible.into_iter();
        let mut pref_iter = kept_prefetch.into_iter();

        if let Some(renderer) = self.renderer.as_mut() {
            for (gen, idx, tex_max_dim, mut rig) in vis_iter.by_ref() {
                self.pending_grid_upload_indices.remove(&idx);
                let pages = std::mem::take(&mut rig.pending_pages);
                let vram_bytes = crate::textures::estimate_pages_vram_bytes(&pages);
                let tex_set = renderer.upload_rig_texture_set(&pages);
                self.state.grid.install_loaded_tile(
                    gen,
                    idx,
                    rig,
                    tex_set,
                    tex_max_dim,
                    vram_bytes,
                    self.state.blink_enabled,
                    self.state.breath_enabled,
                    self.state.gaze_enabled,
                    self.state.model_opacity,
                );
                uploaded_visible += 1;
                if uploaded_visible >= 1 && upload_start.elapsed() >= budget {
                    break;
                }
            }
            if upload_start.elapsed() < budget {
                for (gen, idx, tex_max_dim, mut rig) in pref_iter.by_ref() {
                    self.pending_grid_upload_indices.remove(&idx);
                    let pages = std::mem::take(&mut rig.pending_pages);
                    let vram_bytes = crate::textures::estimate_pages_vram_bytes(&pages);
                    let tex_set = renderer.upload_rig_texture_set(&pages);
                    self.state.grid.install_loaded_tile(
                        gen,
                        idx,
                        rig,
                        tex_set,
                        tex_max_dim,
                        vram_bytes,
                        self.state.blink_enabled,
                        self.state.breath_enabled,
                        self.state.gaze_enabled,
                        self.state.model_opacity,
                    );
                    if upload_start.elapsed() >= budget {
                        break;
                    }
                }
            }
        }

        self.pending_grid_uploads.extend(vis_iter);
        self.pending_grid_uploads.extend(pref_iter);
        if !self.pending_grid_uploads.is_empty() {
            self.needs_redraw = true;
        }
    }

    fn flush_evicted_grid_textures(&mut self) {
        let to_free = self.state.grid.take_pending_free_tex_sets();
        if to_free.is_empty() {
            return;
        }
        if let Some(renderer) = self.renderer.as_mut() {
            for id in to_free {
                renderer.free_rig_texture_set(id);
            }
        }
    }

    fn open_folder_dialog(&mut self) {
        let s = i18n::tr(self.state.language);
        let picked = rfd::FileDialog::new()
            .set_title(s.browse_folder_dialog_title)
            .pick_folder();
        if let Some(dir) = picked {
            self.start_folder_scan(dir, false);
        }
    }

    fn toggle_grid_view(&mut self) {
        match self.state.view_mode {
            ViewMode::Grid => {
                self.state.view_mode = ViewMode::Single;
                if let Some(loader) = self.grid_loader.as_ref() {
                    loader.clear();
                }
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.release_grid_targets();
                }
                if let Some(window) = self.window.as_ref() {
                    if let Some(rig) = self.state.rig.as_ref() {
                        window.set_title(&format!("p2l-player — {}", rig.meta.display_name));
                    } else {
                        window.set_title("p2l-player");
                    }
                }
            }
            ViewMode::Single => {
                if self.state.grid.root_dir.is_some() {
                    self.state.view_mode = ViewMode::Grid;
                    if let (Some(window), Some(dir)) =
                        (self.window.as_ref(), self.state.grid.root_dir.as_ref())
                    {
                        let name = dir
                            .file_name()
                            .map(|x| x.to_string_lossy().into_owned())
                            .unwrap_or_else(|| dir.display().to_string());
                        window.set_title(&format!("p2l-player — {name}"));
                    }
                } else {
                    self.open_folder_dialog();
                }
            }
        }
        self.needs_redraw = true;
    }

    fn attach_early_startup(&mut self) {
        let Some(early) = self.early.take() else { return };
        let (cubism_ver, finished_rig) = {
            let mut guard = early.slot.lock().unwrap();
            guard.proxy = Some(self.proxy.clone());
            (guard.cubism_ver.take(), guard.finished_rig.take())
        };
        if let Some(ver) = cubism_ver {
            self.state.cubism_core_version = ver;
        }
        if let Some((path, res)) = finished_rig {
            self.handle_rig_loaded(path, res);
        }
    }

    fn spawn_load_model(&mut self, path: PathBuf) {
        self.state.loading_path = Some(path.clone());
        self.state.status_message = None;
        self.needs_redraw = true;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = player::init_cubism_core_auto();
            let res = LoadedRig::load_from_path(&path);
            let _ = proxy.send_event(AppEvent::RigLoaded(path, res));
        });
    }

    fn open_model_dialog(&mut self) {
        let s = i18n::tr(self.state.language);
        let picked = rfd::FileDialog::new()
            .set_title(s.open_dialog_title)
            .add_filter(
                "Live2D / p2lrt Models",
                &["p2lrt", "json", "moc3", "zip", "qdpreview"],
            )
            .pick_file();
        if let Some(path) = picked {
            self.spawn_load_model(path);
        }
    }

    fn open_cubism_core_dialog(&mut self) {
        let s = i18n::tr(self.state.language);
        #[cfg(target_os = "windows")]
        let exts = &["dll"];
        #[cfg(target_os = "macos")]
        let exts = &["dylib"];
        #[cfg(all(unix, not(target_os = "macos")))]
        let exts = &["so"];

        let picked = rfd::FileDialog::new()
            .set_title(s.open_cubism_dialog_title)
            .add_filter("Cubism Core", exts)
            .pick_file();
        if let Some(path) = picked {
            match self.state.init_cubism_core(Some(&path)) {
                Ok(ver) => {
                    self.state.grid.clear_failed_slots();
                    self.state.status_message = Some(format!(
                        "{} {}.{}.{} {}",
                        s.cubism_ready_prefix,
                        (ver >> 24) & 0xff,
                        (ver >> 16) & 0xff,
                        ver & 0xffff,
                        s.cubism_loaded_suffix,
                    ));
                }
                Err(e) => {
                    self.state.status_message = Some(e);
                }
            }
            self.needs_redraw = true;
        }
    }

    fn apply_window_mode(&mut self) {
        let Some(window) = self.window.as_ref() else { return };
        window.set_decorations(!self.state.transparent_desktop);
        let level = if self.state.always_on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        };
        window.set_window_level(level);
        sync_native_titlebar_theme(window, self.state.dark_theme);
        self.needs_redraw = true;
    }

    fn render_frame(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32();
        self.last_frame = now;

        let mut telemetry = if self.state.view_mode == ViewMode::Single {
            self.state.step(dt)
        } else {
            crate::player::FrameTelemetry {
                settled: true,
                next_wakeup_ms: 16,
            }
        };

        let Some(window) = self.window.clone() else { return };
        let Some(egui_winit) = self.egui_winit.as_mut() else { return };

        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }

        let t_egui = Instant::now();
        let raw_input = egui_winit.take_egui_input(&window);
        let mut actions = ui::UiActions::default();
        let mut full_output = self.egui_ctx.run(raw_input, |ctx| {
            actions = ui::build_ui(ctx, &mut self.state);
        });
        if let Some(mut prewarm) = self.prewarm_egui_delta.take() {
            prewarm.append(full_output.textures_delta);
            full_output.textures_delta = prewarm;
        }

        egui_winit.handle_platform_output(&window, full_output.platform_output);

        let ppp = full_output.pixels_per_point;
        let primitives = self.egui_ctx.tessellate(full_output.shapes, ppp);
        if !self.first_frame_presented {
            crate::prof::span_ms("frame1:egui_run_tess", t_egui);
        }

        // In Grid view:
        // 1) Drain time-sliced decoded uploads prioritizing currently-visible tiles FIRST.
        // 2) Step ONLY visible tiles (exact same-frame pixel-snapped rects -> zero scroll lag).
        // 3) Sync multi-core worker pool with visible + predictive lookahead rows and evict LRU.
        if self.state.view_mode == ViewMode::Grid {
            self.drain_pending_grid_uploads();
            let (grid_settled, to_load) = self.state.grid.tick_visible_and_evict(
                self.state.playing,
                self.state.playback_speed,
                self.state.physics_enabled,
                self.state.gaze_enabled,
                &self.pending_grid_upload_indices,
            );
            if let Some(to_load) = to_load {
                if let Some(loader) = self.grid_loader.as_ref() {
                    loader.sync_requests(self.state.grid.scan_gen, &to_load);
                }
            }
            self.flush_evicted_grid_textures();
            telemetry.settled = grid_settled && self.pending_grid_uploads.is_empty();
            telemetry.next_wakeup_ms = if telemetry.settled { 500 } else { 16 };
        }

        if let Some(renderer) = self.renderer.as_mut() {
            let rig_draws: Vec<RigDrawItem<'_>> = match self.state.view_mode {
                ViewMode::Single => {
                    if let (Some(rig), Some(tex_set)) =
                        (self.state.rig.as_ref(), self.state.single_tex_set)
                    {
                        let (cw, ch) = self.state.canvas_size();
                        let margin = self.state.viewport_margin();
                        let (draw_scale, draw_offset_x, draw_offset_y) =
                            self.state.camera.draw_transform(
                                cw,
                                ch,
                                size.width as f32,
                                size.height as f32,
                                margin,
                            );
                        vec![RigDrawItem {
                            rig,
                            texture_set: tex_set,
                            pose_gen: 1,
                            dst_rect: [0.0, 0.0, size.width as f32, size.height as f32],
                            clip_rect: [0, 0, size.width as i32, size.height as i32],
                            draw_scale,
                            draw_offset_x,
                            draw_offset_y,
                            msaa_samples: 4,
                        }]
                    } else {
                        Vec::new()
                    }
                }
                ViewMode::Grid => self.state.grid.collect_draw_items(),
            };

            let params = RenderFrameParams {
                width: size.width,
                height: size.height,
                pixels_per_point: ppp,
                background: self.state.background,
                dark_theme: self.state.dark_theme,
                rig_draws: &rig_draws,
                egui_textures_delta: &full_output.textures_delta,
                egui_primitives: &primitives,
            };
            match renderer.render(params) {
                Ok(has_pending_rerenders) => {
                    if has_pending_rerenders {
                        self.needs_redraw = true;
                        telemetry.settled = false;
                    }
                }
                Err(err) => {
                    self.state.status_message = Some(format!("Render error: {err}"));
                }
            }
            self.state.fps.record_frame();
            self.state.fps.mark_settled(telemetry.settled);

            if crate::prof::enabled() {
                static FIRST_EMPTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                static FIRST_RIG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if !FIRST_EMPTY.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    crate::prof::mark("frame:first_present");
                    crate::prof::flush();
                }
                if self.state.rig.is_some() && !FIRST_RIG.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    crate::prof::mark("frame:first_rig_present");
                    crate::prof::flush();
                }
            }
            self.first_frame_presented = true;
            if self.state.loading_path.is_none() {
                if let Some(bytes) = self.pending_cjk_font.take() {
                    ui::theme::attach_cjk_font(&self.egui_ctx, bytes);
                    self.needs_redraw = true;
                }
            }
        }

        // Apply deferred UI actions outside egui pass.
        if actions.open_model_dialog {
            self.open_model_dialog();
        }
        if actions.open_folder_dialog {
            self.open_folder_dialog();
        }
        if actions.toggle_grid_view {
            self.toggle_grid_view();
        }
        if let Some(model_path) = actions.open_grid_model {
            self.spawn_load_model(model_path);
        }
        if actions.open_cubism_dialog {
            self.open_cubism_core_dialog();
        }
        if actions.reset_camera {
            self.state.camera.reset();
            self.needs_redraw = true;
        }
        if actions.theme_changed {
            ui::theme::apply_theme(&self.egui_ctx, self.state.dark_theme);
            if let Some(w) = self.window.as_ref() {
                sync_native_titlebar_theme(w, self.state.dark_theme);
            }
            self.needs_redraw = true;
        }
        if actions.toggle_always_on_top {
            self.state.always_on_top = !self.state.always_on_top;
            self.apply_window_mode();
        }
        if actions.select_background.is_some() {
            if let Some(bg) = actions.select_background {
                self.state.set_background_mode(bg);
                self.apply_window_mode();
            }
        }
        if actions.toggle_transparent_desktop {
            let next = !self.state.transparent_desktop;
            self.state.set_transparent_desktop(next);
            self.apply_window_mode();
        }

        // Low-power residency scheduling.
        let egui_repaint = full_output
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .min()
            .unwrap_or(Duration::MAX);

        if self.needs_redraw || !telemetry.settled || egui_repaint <= Duration::from_millis(2) {
            self.needs_redraw = false;
            window.request_redraw();
            event_loop.set_control_flow(ControlFlow::Poll);
        } else {
            let mut wait = Duration::from_millis(telemetry.next_wakeup_ms.min(5000) as u64);
            if egui_repaint < wait {
                wait = egui_repaint;
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(now + wait));
        }
    }
}

impl ApplicationHandler<AppEvent> for PlayerApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_icon = load_window_icon();
        let mut attrs = WindowAttributes::default()
            .with_title("p2l-player")
            .with_window_icon(window_icon.clone())
            .with_inner_size(LogicalSize::new(720.0, 820.0))
            .with_decorations(!self.state.transparent_desktop)
            .with_window_level(if self.state.always_on_top {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            });

        // CRITICAL Windows fix: DirectComposition (`CreateSwapChainForComposition`) requires
        // `WS_EX_NOREDIRECTIONBITMAP` and must NOT use winit's legacy `DwmEnableBlurBehindWindow`
        // (`with_transparent(true)` without `no_redirection_bitmap`), which corrupts the desktop
        // pixels behind transparent windows on Windows 10/11.
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs
                .with_transparent(false)
                .with_no_redirection_bitmap(true)
                .with_taskbar_icon(window_icon);
        }
        #[cfg(not(target_os = "windows"))]
        {
            attrs = attrs.with_transparent(true);
        }

        let t_win = Instant::now();
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("Failed to create window: {e}");
                event_loop.exit();
                return;
            }
        };
        crate::prof::span_ms("resumed:create_window", t_win);

        sync_native_titlebar_theme(&window, self.state.dark_theme);

        // Pre-warm egui's embedded font atlas & egui_winit state while `PreinitGpu` is still
        // finishing D3D12 device initialization on its background thread (free dead-time overlap!).
        let t_pw = Instant::now();
        let mut egui_winit = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        let warm_input = egui_winit.take_egui_input(&window);
        let warm_out = self.egui_ctx.run(warm_input, |_| {});
        self.prewarm_egui_delta = Some(warm_out.textures_delta);
        crate::prof::span_ms("resumed:egui_prewarm", t_pw);

        let size = window.inner_size();
        let t_ren = Instant::now();
        match Renderer::new(
            &window,
            size.width,
            size.height,
            self.requested_backend,
            self.preinit_gpu.take(),
        ) {
            Ok(r) => {
                crate::prof::span_ms("resumed:renderer_new", t_ren);
                self.state.backend_label = r.backend_name();
                self.renderer = Some(r);
            }
            Err(e) => {
                eprintln!("Failed to initialize GPU renderer: {e}");
                event_loop.exit();
                return;
            }
        }

        self.egui_winit = Some(egui_winit);
        self.window = Some(window.clone());

        self.attach_early_startup();
        if let Some(dir) = self.initial_grid_dir.take() {
            self.start_folder_scan(dir, false);
        }
        // Render and present the first frame synchronously inside `resumed()` instead of waiting
        // ~12 ms for a deferred Win32 `WM_PAINT` / `RedrawRequested` round-trip.
        self.render_frame(event_loop);
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::CubismReady(ver) => {
                if ver != 0 {
                    self.state.cubism_core_version = ver;
                    self.state.grid.clear_failed_slots();
                }
            }
            AppEvent::CjkFontLoaded(bytes) => {
                if !self.first_frame_presented || self.state.loading_path.is_some() {
                    self.pending_cjk_font = Some(bytes);
                } else {
                    ui::theme::attach_cjk_font(&self.egui_ctx, bytes);
                    self.needs_redraw = true;
                    if let Some(w) = self.window.as_ref() {
                        w.request_redraw();
                    }
                }
            }
            AppEvent::RigLoaded(path, result) => {
                self.handle_rig_loaded(path, result);
            }
            AppEvent::ScanBatch { scan_gen, batch } => {
                if self.state.grid.append_scan_batch(scan_gen, batch) {
                    self.needs_redraw = true;
                    if let Some(w) = self.window.as_ref() {
                        w.request_redraw();
                    }
                }
            }
            AppEvent::ScanFinished {
                scan_gen,
                summary,
                auto_single,
            } => {
                if self.state.grid.finish_scan(scan_gen, summary) {
                    if auto_single && self.state.grid.entries.len() == 1 {
                        let only = self.state.grid.entries[0].path.clone();
                        self.spawn_load_model(only);
                    }
                    self.needs_redraw = true;
                    if let Some(w) = self.window.as_ref() {
                        w.request_redraw();
                    }
                }
            }
            AppEvent::GridTileLoaded(msg) => {
                match msg.result {
                    Ok(rig) => {
                        if msg.scan_gen == self.state.grid.scan_gen {
                            if self.pending_grid_upload_indices.insert(msg.entry_idx) {
                                self.pending_grid_uploads.push((
                                    msg.scan_gen,
                                    msg.entry_idx,
                                    msg.tex_max_dim,
                                    rig,
                                ));
                            }
                        }
                    }
                    Err(err) => {
                        self.state.grid.mark_tile_failed(msg.scan_gen, msg.entry_idx, err);
                    }
                }
                self.needs_redraw = true;
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if self.needs_redraw {
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.clone() else { return };

        if let WindowEvent::ModifiersChanged(mods) = &event {
            self.ctrl_held = mods.state().control_key() || mods.state().super_key();
        }
        // Ctrl + Wheel in Grid view steps columns (4–20) while keeping the exact same top model
        // anchored in view, with ZERO model reload.
        if self.state.view_mode == ViewMode::Grid && self.ctrl_held {
            if let WindowEvent::MouseWheel { delta, .. } = &event {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => *y,
                    MouseScrollDelta::PixelDelta(p) => (p.y as f32) / 40.0,
                };
                if lines.abs() > 1e-4 {
                    let delta_cols = if lines > 0.0 { -1 } else { 1 };
                    self.state.grid.step_columns(delta_cols);
                    self.needs_redraw = true;
                    window.request_redraw();
                    return;
                }
            }
        }

        let egui_consumed = if let Some(ew) = self.egui_winit.as_mut() {
            let resp = ew.on_window_event(&window, &event);
            if resp.repaint {
                self.needs_redraw = true;
            }
            resp.consumed
        } else {
            false
        };

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::Resized(new_size) => {
                if let Some(r) = self.renderer.as_mut() {
                    r.resize(new_size.width, new_size.height);
                }
                self.needs_redraw = true;
                window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                // Live DPI scaling: re-render all visible models at exact new physical pixels with zero reload.
                self.needs_redraw = true;
                window.request_redraw();
            }
            WindowEvent::DroppedFile(path) => {
                if path.is_dir() {
                    self.start_folder_scan(path, true);
                } else {
                    self.spawn_load_model(path);
                }
                window.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let px = position.x as f32;
                let py = position.y as f32;
                let prev = self.cursor_phys;
                self.cursor_phys = Some((px, py));

                if self.state.view_mode == ViewMode::Grid {
                    self.needs_redraw = true;
                    return;
                }

                let size = window.inner_size();
                let vw = size.width.max(1) as f32;
                let vh = size.height.max(1) as f32;

                if self.state.gaze_enabled {
                    let nx = ((px - vw * 0.5) / (vw * 0.55)).clamp(-1.0, 1.0);
                    let ny = -((py - vh * 0.45) / (vh * 0.55)).clamp(-1.0, 1.0);
                    self.state.set_look_at(nx, ny);
                }

                if self.panning_canvas {
                    if let Some((lx, ly)) = prev {
                        self.state.camera.pan_x += px - lx;
                        self.state.camera.pan_y += py - ly;
                    }
                } else if self.dragging_canvas && !self.window_drag_started {
                    if let Some((ox, oy)) = self.press_origin {
                        let dist = ((px - ox).powi(2) + (py - oy).powi(2)).sqrt();
                        if dist > 4.0 {
                            if self.state.transparent_desktop {
                                // Frameless transparent desktop: left-drag moves the window smoothly.
                                self.window_drag_started = true;
                                self.dragging_canvas = false;
                                let _ = window.drag_window();
                            } else {
                                self.panning_canvas = true;
                                if let Some((lx, ly)) = prev {
                                    self.state.camera.pan_x += px - lx;
                                    self.state.camera.pan_y += py - ly;
                                }
                            }
                        }
                    }
                }
                self.needs_redraw = true;
            }
            WindowEvent::MouseInput { state: btn_state, button, .. } => {
                if egui_consumed || self.state.view_mode == ViewMode::Grid {
                    return;
                }
                match (button, btn_state) {
                    (MouseButton::Left, ElementState::Pressed) => {
                        let now = Instant::now();
                        let is_double = now.duration_since(self.last_click_time) < Duration::from_millis(320);
                        self.last_click_time = now;

                        if is_double {
                            self.state.camera.reset();
                            self.dragging_canvas = false;
                        } else {
                            self.press_origin = self.cursor_phys;
                            self.dragging_canvas = true;
                            self.window_drag_started = false;
                        }
                        self.needs_redraw = true;
                    }
                    (MouseButton::Left, ElementState::Released) => {
                        let was_click = self.dragging_canvas && !self.panning_canvas && !self.window_drag_started;
                        self.dragging_canvas = false;
                        self.panning_canvas = false;
                        self.window_drag_started = false;
                        self.press_origin = None;

                        if was_click {
                            if let Some((px, py)) = self.cursor_phys {
                                let size = window.inner_size();
                                let (cw, ch) = self.state.canvas_size();
                                let margin = self.state.viewport_margin();
                                let (cx, cy) = self.state.camera.screen_to_canvas(
                                    px,
                                    py,
                                    cw,
                                    ch,
                                    size.width as f32,
                                    size.height as f32,
                                    margin,
                                );
                                let hit = self.state.rig.as_ref().and_then(|r| r.hit_test_area(cx, cy));
                                if let Some(area_idx) = hit {
                                    self.state.trigger_hit_area(area_idx);
                                }
                            }
                        }
                        self.needs_redraw = true;
                    }
                    (MouseButton::Middle | MouseButton::Right, ElementState::Pressed) => {
                        self.panning_canvas = true;
                    }
                    (MouseButton::Middle | MouseButton::Right, ElementState::Released) => {
                        self.panning_canvas = false;
                    }
                    _ => {}
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if egui_consumed || self.state.view_mode == ViewMode::Grid {
                    return;
                }
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => (p.y as f32) / 40.0,
                };
                if lines.abs() > 1e-4 {
                    let factor = (1.12f32).powf(lines);
                    let size = window.inner_size();
                    let vw = size.width.max(1) as f32;
                    let vh = size.height.max(1) as f32;
                    let (sx, sy) = self.cursor_phys.unwrap_or((vw * 0.5, vh * 0.5));
                    let (cw, ch) = self.state.canvas_size();
                    let margin = self.state.viewport_margin();
                    self.state.camera.zoom_at(factor, sx, sy, cw, ch, vw, vh, margin);
                    self.needs_redraw = true;
                }
            }
            WindowEvent::KeyboardInput { event: key_event, .. } => {
                if key_event.state != ElementState::Pressed || key_event.repeat {
                    return;
                }
                if self.egui_ctx.wants_keyboard_input() {
                    return;
                }
                match &key_event.logical_key {
                    Key::Named(NamedKey::Space) => {
                        self.state.playing = !self.state.playing;
                        self.needs_redraw = true;
                    }
                    Key::Named(NamedKey::Tab) => {
                        self.state.drawer_open = !self.state.drawer_open;
                        self.needs_redraw = true;
                    }
                    Key::Named(NamedKey::Escape) => {
                        if self.state.transparent_desktop {
                            self.state.set_transparent_desktop(false);
                            self.apply_window_mode();
                        } else if self.state.drawer_open {
                            self.state.drawer_open = false;
                            self.needs_redraw = true;
                        } else if self.state.view_mode == ViewMode::Grid && self.state.rig.is_some() {
                            self.toggle_grid_view();
                        }
                    }
                    Key::Character(c) => match c.to_ascii_lowercase().as_str() {
                        "d" => {
                            let next = !self.state.transparent_desktop;
                            self.state.set_transparent_desktop(next);
                            self.apply_window_mode();
                        }
                        "t" => {
                            self.state.always_on_top = !self.state.always_on_top;
                            self.apply_window_mode();
                        }
                        "r" => {
                            self.state.camera.reset();
                            self.needs_redraw = true;
                        }
                        "o" => {
                            self.open_model_dialog();
                        }
                        "b" => {
                            self.open_folder_dialog();
                        }
                        "g" => {
                            self.toggle_grid_view();
                        }
                        "f" => {
                            self.state.show_fps = !self.state.show_fps;
                            self.needs_redraw = true;
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame(event_loop);
            }
            _ => {}
        }
    }
}

/// Syncs Windows 10/11 native titlebar dark/light chrome with the active editor palette.
#[cfg(target_os = "windows")]
fn sync_native_titlebar_theme(window: &Window, dark: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{BOOL, HWND};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};

    let Ok(wh) = window.window_handle() else { return };
    let RawWindowHandle::Win32(h) = wh.as_raw() else { return };
    let hwnd = HWND(h.hwnd.get() as *mut _);
    let val = BOOL::from(dark);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &val as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn sync_native_titlebar_theme(_window: &Window, _dark: bool) {}

#[cfg(test)]
mod tests {
    use super::{load_window_icon, WINDOW_ICON_PNG};

    #[test]
    fn embedded_window_icon_decodes_to_valid_64x64_rgba() {
        let decoded = p2l_runtime::png::decode(WINDOW_ICON_PNG).expect("embedded PNG should decode");
        assert_eq!((decoded.width, decoded.height), (64, 64));
        assert_eq!(decoded.rgba.len(), 64 * 64 * 4);
        assert!(decoded.rgba.chunks_exact(4).any(|px| px[3] == 255));
        assert!(load_window_icon().is_some());
    }
}
