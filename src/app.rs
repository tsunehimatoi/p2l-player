use crate::gfx::{
    self, InspectorFrameParams, PreinitGpu, RenderFrameParams, Renderer, RequestedBackend,
    RigDrawItem,
};
use crate::grid::{GridLoaderPool, GridTileLoadMsg};
use crate::i18n;
use crate::player::{
    self, DrawerTab, FrameRateLimit, GpuAdapterOption, LoadedRig, ModelFileInfoSnapshot,
    PlayerState, ViewMode,
};
use crate::scanner::{self, ModelEntry, ScanSummary};
use crate::security;
use crate::ui;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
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
    pub gpu_luid: Option<u64>,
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
            let (out_path, res) = match security::validate_open_path(&path) {
                Ok(safe_path) => {
                    let clean = security::clean_display_path(&safe_path);
                    let loaded = LoadedRig::load_from_path(&clean);
                    (clean, loaded)
                }
                Err(err) => (security::clean_display_path(&path), Err(err)),
            };
            let mut guard = worker_slot.lock().unwrap();
            if let Some(proxy) = guard.proxy.as_ref() {
                let _ = proxy.send_event(AppEvent::RigLoaded(out_path, res));
            } else {
                guard.finished_rig = Some((out_path, res));
            }
        }
    });
    EarlyStartupHandle { slot }
}

pub struct PlayerApp {
    early: Option<EarlyStartupHandle>,
    preinit_gpu: Option<PreinitGpu>,
    requested_backend: RequestedBackend,
    active_gpu_luid: Option<u64>,
    initial_grid_dir: Option<PathBuf>,
    proxy: EventLoopProxy<AppEvent>,
    window_icon: Option<Icon>,
    window: Option<Arc<Window>>,
    inspector_window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    grid_loader: Option<GridLoaderPool>,
    pending_grid_uploads: Vec<(u64, usize, u32, LoadedRig)>,
    pending_grid_upload_indices: HashSet<usize>,
    ctrl_held: bool,
    egui_ctx: egui::Context,
    egui_winit: Option<egui_winit::State>,
    inspector_egui_ctx: egui::Context,
    inspector_egui_winit: Option<egui_winit::State>,
    inspector_needs_redraw: bool,
    inspector_last_title: String,
    inspector_cjk_attached: bool,
    state: PlayerState,
    cjk_font_bytes: Option<Vec<u8>>,
    pending_cjk_font: Option<Vec<u8>>,
    prewarm_egui_delta: Option<egui::TexturesDelta>,
    first_frame_presented: bool,
    shutting_down: bool,

    last_frame: Instant,
    last_inspector_sync: Instant,
    next_frame_deadline: Option<Instant>,
    last_click_time: Instant,
    cursor_phys: Option<(f32, f32)>,
    press_origin: Option<(f32, f32)>,
    right_press_origin: Option<(f32, f32)>,
    right_dragged: bool,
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
        state.available_gpus = gfx::enumerate_gpu_adapters()
            .into_iter()
            .map(|a| GpuAdapterOption {
                luid: a.luid,
                name: a.name,
                vram_mb: a.vram_mb,
                is_software: a.is_software,
            })
            .collect();
        state.selected_gpu_luid = config.gpu_luid;
        state.selected_backend_id = config.backend.as_str().to_string();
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
        let inspector_egui_ctx = egui::Context::default();
        ui::theme::apply_theme(&inspector_egui_ctx, state.dark_theme);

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
            active_gpu_luid: config.gpu_luid,
            initial_grid_dir,
            proxy,
            window_icon: None,
            window: None,
            inspector_window: None,
            renderer: None,
            grid_loader: None,
            pending_grid_uploads: Vec::new(),
            pending_grid_upload_indices: HashSet::new(),
            ctrl_held: false,
            egui_ctx,
            egui_winit: None,
            inspector_egui_ctx,
            inspector_egui_winit: None,
            inspector_needs_redraw: false,
            inspector_last_title: String::new(),
            inspector_cjk_attached: false,
            state,
            cjk_font_bytes: None,
            pending_cjk_font: None,
            prewarm_egui_delta: None,
            first_frame_presented: false,
            shutting_down: false,
            last_frame: Instant::now(),
            last_inspector_sync: Instant::now(),
            next_frame_deadline: None,
            last_click_time: Instant::now() - Duration::from_secs(5),
            cursor_phys: None,
            press_origin: None,
            right_press_origin: None,
            right_dragged: false,
            dragging_canvas: false,
            panning_canvas: false,
            window_drag_started: false,
            needs_redraw: true,
        }
    }

    fn begin_fast_exit(&mut self, event_loop: &ActiveEventLoop) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;

        // 1. Immediately hide both OS windows so the desktop never shows a frozen/blank frame.
        if let Some(w) = self.inspector_window.as_ref() {
            w.set_visible(false);
        }
        if let Some(w) = self.window.as_ref() {
            w.set_visible(false);
        }

        // 2. Mark GPU renderer for fast process exit and detach secondary inspector surface
        //    before dropping native windows.
        if let Some(r) = self.renderer.as_mut() {
            r.prepare_fast_exit();
            r.detach_inspector_window();
        }

        // 3. Drop the inspector window (its surface is already detached), then drop the GPU
        //    renderer BEFORE dropping the main OS window so EGL/Wayland (`gl.rs`) never destroys
        //    the native `wl_surface` prior to `eglDestroySurface`. Because `fast_exit` is set and
        //    both windows are already hidden, this completes in <1ms with zero blank flash.
        self.inspector_egui_winit = None;
        self.inspector_window = None;
        self.renderer = None;
        self.egui_winit = None;
        self.window = None;

        // 4. Abort background grid workers & directory scans without blocking the UI thread.
        if let Some(mut loader) = self.grid_loader.take() {
            loader.shutdown_now();
        }
        self.state.grid.prepare_fast_exit();

        // 5. Skip synchronously running FFI `p2l_rig_free` on queued/loaded rigs right before
        //    OS process exit reclaims process memory atomically.
        let pending = std::mem::take(&mut self.pending_grid_uploads);
        std::mem::forget(pending);
        self.pending_grid_upload_indices.clear();

        event_loop.exit();
    }

    fn close_inspector_window(&mut self) {
        if let Some(w) = self.inspector_window.as_ref() {
            w.set_visible(false);
        }
        if let Some(r) = self.renderer.as_mut() {
            r.detach_inspector_window();
        }
        self.inspector_egui_winit = None;
        self.inspector_window = None;
        self.inspector_needs_redraw = false;
        // Reset the inspector egui context so the next open emits a full font atlas TexturesDelta
        // for the newly created secondary GPU surface.
        self.inspector_egui_ctx = egui::Context::default();
        ui::theme::apply_theme(&self.inspector_egui_ctx, self.state.dark_theme);
        self.inspector_cjk_attached = false;
    }

    fn refresh_inspected_file_info(&mut self) {
        let target_path = self
            .state
            .inspected_model_path
            .clone()
            .or_else(|| self.state.current_model_path.clone());
        let Some(path) = target_path else {
            self.state.inspected_file_info = None;
            return;
        };

        let fs_info = security::collect_model_file_info(&path);
        if let Some(err) = fs_info.error {
            self.state.status_message = Some(err);
            self.needs_redraw = true;
        }
        let live_meta: Option<(&crate::player::RigMeta, usize)> = if self
            .state
            .current_model_path
            .as_deref()
            == Some(path.as_path())
            || self.state.inspected_model_path.is_none()
        {
            self.state
                .rig
                .as_ref()
                .map(|r| (&r.meta, r.meta.gpu_vram_bytes))
        } else {
            self.state
                .grid
                .find_ready_rig_by_path(&path)
                .map(|(r, vram)| (&r.meta, vram.max(r.meta.gpu_vram_bytes)))
        };

        let mut snap = ModelFileInfoSnapshot {
            file_name: fs_info.file_name,
            file_path: fs_info.canonical_path,
            folder_path: fs_info.parent_dir,
            format_label: fs_info.format_badge,
            file_size_bytes: fs_info.file_size_bytes,
            modified_unix_secs: fs_info.modified_unix_secs,
            folder_file_count: fs_info.folder_file_count,
            folder_total_bytes: fs_info.folder_total_bytes,
            canvas_size: None,
            texture_count: fs_info.sibling_texture_count,
            texture_dimensions: Vec::new(),
            mesh_count: 0,
            param_count: 0,
            clip_count: fs_info.sibling_motion_count,
            expression_count: fs_info.sibling_expression_count,
            hit_area_count: 0,
            moc_version: 0,
            gpu_vram_bytes: 0,
        };

        if let Some((meta, vram)) = live_meta {
            if !meta.model_kind_label.is_empty() {
                snap.format_label = meta.model_kind_label.clone();
            }
            snap.canvas_size = Some((meta.canvas_width, meta.canvas_height));
            snap.texture_count = meta.texture_count.max(snap.texture_count);
            snap.texture_dimensions = meta.texture_dimensions.clone();
            snap.mesh_count = meta.mesh_count;
            snap.param_count = meta.params.len();
            snap.clip_count = meta.clips.len().max(snap.clip_count);
            snap.expression_count = meta.expressions.len().max(snap.expression_count);
            snap.hit_area_count = meta.hit_areas.len();
            snap.moc_version = meta.moc_version;
            snap.gpu_vram_bytes = vram;
        }

        self.state.inspected_file_info = Some(snap);
    }

    fn sync_inspector_window(&mut self, event_loop: &ActiveEventLoop) {
        if self.shutting_down {
            return;
        }
        if !self.state.drawer_open {
            if self.inspector_window.is_some() {
                self.close_inspector_window();
            }
            return;
        }

        let title = self.state.inspector_window_title();
        if let Some(insp_win) = self.inspector_window.as_ref() {
            if self.inspector_last_title != title {
                insp_win.set_title(&title);
                self.inspector_last_title = title;
            }
            return;
        }

        if self.state.inspected_file_info.is_none() {
            self.refresh_inspected_file_info();
        }
        let title = self.state.inspector_window_title();

        let mut attrs = WindowAttributes::default()
            .with_title(title.clone())
            .with_window_icon(self.window_icon.clone())
            .with_inner_size(LogicalSize::new(360.0, 640.0))
            .with_min_inner_size(LogicalSize::new(300.0, 420.0))
            .with_resizable(true)
            .with_decorations(true)
            .with_transparent(false)
            .with_window_level(if self.state.always_on_top {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            });

        // Position neatly alongside the main window, clamped within the active monitor so
        // maximized or right-edge main windows never spawn the inspector off-screen.
        if let Some(main_win) = self.window.as_ref() {
            if let Ok(pos) = main_win.outer_position() {
                let outer = main_win.outer_size();
                let sf = main_win.scale_factor().max(1.0);
                let insp_w = (360.0 * sf).round() as i32;
                let insp_h = (640.0 * sf).round() as i32;
                let mon_bounds = main_win.current_monitor().map(|m| {
                    let mp = m.position();
                    let ms = m.size();
                    (mp.x, mp.y, ms.width as i32, ms.height as i32)
                });
                let (ix, iy) = compute_inspector_spawn_pos(
                    (pos.x, pos.y, outer.width as i32, outer.height as i32),
                    (insp_w, insp_h),
                    mon_bounds,
                );
                attrs = attrs.with_position(PhysicalPosition::new(ix, iy));
            }
        }

        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_taskbar_icon(self.window_icon.clone());
        }

        let insp_win = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.state.drawer_open = false;
                self.state.status_message = Some(format!("Inspector window failed: {e}"));
                self.needs_redraw = true;
                return;
            }
        };

        sync_native_titlebar_theme(&insp_win, self.state.dark_theme);
        apply_inspector_backdrop(&insp_win);

        let size = insp_win.inner_size();
        if let Some(renderer) = self.renderer.as_mut() {
            if let Err(e) = renderer.attach_inspector_window(&insp_win, size.width, size.height) {
                self.state.drawer_open = false;
                self.state.status_message = Some(format!("Inspector GPU attach failed: {e}"));
                self.needs_redraw = true;
                return;
            }
        } else {
            self.state.drawer_open = false;
            return;
        }

        ui::theme::apply_theme(&self.inspector_egui_ctx, self.state.dark_theme);
        if !self.inspector_cjk_attached {
            if let Some(bytes) = self.cjk_font_bytes.clone() {
                ui::theme::attach_cjk_font(&self.inspector_egui_ctx, bytes);
                self.inspector_cjk_attached = true;
            }
        }

        let ew = egui_winit::State::new(
            self.inspector_egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &insp_win,
            Some(insp_win.scale_factor() as f32),
            None,
            None,
        );
        self.inspector_egui_winit = Some(ew);
        self.inspector_last_title = title;
        self.inspector_window = Some(insp_win);
        self.inspector_needs_redraw = true;

        // Render frame 1 synchronously so the independent window appears immediately with zero flash.
        self.render_inspector_frame(event_loop);
    }

    fn render_inspector_frame(&mut self, event_loop: &ActiveEventLoop) {
        if self.shutting_down {
            return;
        }
        let Some(insp_win) = self.inspector_window.clone() else {
            return;
        };
        let Some(ew) = self.inspector_egui_winit.as_mut() else {
            return;
        };

        let size = insp_win.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }

        let raw_input = ew.take_egui_input(&insp_win);
        let mut actions = ui::UiActions::default();
        let full_output = self.inspector_egui_ctx.run(raw_input, |ctx| {
            actions = ui::build_inspector_ui(ctx, &mut self.state);
        });
        ew.handle_platform_output(&insp_win, full_output.platform_output);

        let ppp = full_output.pixels_per_point;
        let primitives = self.inspector_egui_ctx.tessellate(full_output.shapes, ppp);

        if let Some(renderer) = self.renderer.as_mut() {
            let params = InspectorFrameParams {
                width: size.width,
                height: size.height,
                pixels_per_point: ppp,
                dark_theme: self.state.dark_theme,
                egui_textures_delta: &full_output.textures_delta,
                egui_primitives: &primitives,
            };
            if let Err(err) = renderer.render_inspector(params) {
                self.state.status_message = Some(format!("Inspector render error: {err}"));
                self.needs_redraw = true;
            }
        }

        let insp_repaint = full_output
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .min()
            .unwrap_or(Duration::MAX);

        self.inspector_needs_redraw = insp_repaint <= Duration::from_millis(20);
        self.last_inspector_sync = Instant::now();
        self.apply_ui_actions(actions, event_loop, true);
        if self.inspector_needs_redraw {
            insp_win.request_redraw();
        }
    }

    fn open_model_in_new_window(&mut self, path: PathBuf) {
        let safe_path = match security::validate_open_path(&path) {
            Ok(p) => security::clean_display_path(&p),
            Err(err) => {
                self.state.status_message = Some(err);
                self.needs_redraw = true;
                return;
            }
        };
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                self.state.status_message = Some(format!("Failed to locate executable: {e}"));
                self.needs_redraw = true;
                return;
            }
        };
        let mut cmd = std::process::Command::new(exe);
        cmd.arg(&safe_path);
        if self.requested_backend != RequestedBackend::Auto {
            cmd.arg(format!("--backend={}", self.requested_backend.as_str()));
        }
        if let Some(luid) = self.active_gpu_luid {
            cmd.arg(format!("--gpu=0x{luid:x}"));
        }
        if let Err(e) = cmd.spawn() {
            self.state.status_message = Some(format!("Failed to open new window: {e}"));
            self.needs_redraw = true;
        }
    }

    fn recreate_renderer(&mut self) {
        let Some(main_win) = self.window.clone() else {
            return;
        };
        let size = main_win.inner_size();

        // Detach secondary surface and drop old renderer BEFORE creating the new one so
        // DirectComposition / DXGI / Metal / GL cleanly release the HWND targets.
        if let Some(r) = self.renderer.as_mut() {
            r.detach_inspector_window();
        }
        self.renderer = None;

        // Old texture-set handles belonged to the previous GPU device; drop them without calling
        // `free_rig_texture_set` on the new renderer.
        self.state.single_tex_set = None;
        self.state.grid.evict_all_slots();
        let _ = self.state.grid.take_pending_free_tex_sets();
        self.pending_grid_uploads.clear();
        self.pending_grid_upload_indices.clear();

        let created = Renderer::new_with_gpu(
            &main_win,
            size.width,
            size.height,
            self.requested_backend,
            self.active_gpu_luid,
            None,
        );
        let mut new_renderer = match created {
            Ok(r) => {
                self.state.status_message = None;
                r
            }
            Err(err) => {
                self.state.status_message = Some(format!("GPU/Backend switch failed: {err}"));
                self.requested_backend = RequestedBackend::Auto;
                self.state.selected_backend_id = RequestedBackend::Auto.as_str().to_string();
                self.active_gpu_luid = None;
                self.state.selected_gpu_luid = None;
                match Renderer::new_with_gpu(
                    &main_win,
                    size.width,
                    size.height,
                    RequestedBackend::Auto,
                    None,
                    None,
                ) {
                    Ok(fallback) => fallback,
                    Err(fb_err) => {
                        self.state.status_message =
                            Some(format!("Renderer fallback failed: {fb_err}"));
                        return;
                    }
                }
            }
        };

        self.state.backend_label = new_renderer.backend_name();

        // Reset both egui contexts so the fresh GPU uploads full font atlases on Frame 1.
        self.egui_ctx = egui::Context::default();
        ui::theme::apply_theme(&self.egui_ctx, self.state.dark_theme);
        if let Some(bytes) = self.cjk_font_bytes.clone() {
            ui::theme::attach_cjk_font(&self.egui_ctx, bytes);
        }
        self.egui_winit = Some(egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &main_win,
            Some(main_win.scale_factor() as f32),
            None,
            None,
        ));

        if let Some(insp_win) = self.inspector_window.clone() {
            let isize = insp_win.inner_size();
            if let Err(e) =
                new_renderer.attach_inspector_window(&insp_win, isize.width, isize.height)
            {
                self.state.status_message = Some(format!("Inspector re-attach failed: {e}"));
                self.state.drawer_open = false;
                self.inspector_egui_winit = None;
                self.inspector_window = None;
            } else {
                self.inspector_egui_ctx = egui::Context::default();
                ui::theme::apply_theme(&self.inspector_egui_ctx, self.state.dark_theme);
                self.inspector_cjk_attached = false;
                if let Some(bytes) = self.cjk_font_bytes.clone() {
                    ui::theme::attach_cjk_font(&self.inspector_egui_ctx, bytes);
                    self.inspector_cjk_attached = true;
                }
                self.inspector_egui_winit = Some(egui_winit::State::new(
                    self.inspector_egui_ctx.clone(),
                    egui::ViewportId::ROOT,
                    &insp_win,
                    Some(insp_win.scale_factor() as f32),
                    None,
                    None,
                ));
                self.inspector_needs_redraw = true;
                insp_win.request_redraw();
            }
        }

        self.renderer = Some(new_renderer);

        // Re-upload the active Single View model onto the newly selected GPU/backend (warm cache).
        if self.state.view_mode == ViewMode::Single {
            if let Some(path) = self.state.current_model_path.clone() {
                self.spawn_load_model(path);
            }
        }
        self.needs_redraw = true;
        main_win.request_redraw();
    }

    fn apply_ui_actions(
        &mut self,
        actions: ui::UiActions,
        event_loop: &ActiveEventLoop,
        from_inspector: bool,
    ) {
        if actions.open_model_dialog {
            self.open_model_dialog();
        }
        if actions.open_folder_dialog {
            self.open_folder_dialog();
        }
        if actions.toggle_grid_view {
            self.toggle_grid_view();
        }
        if let Some(model_path) = actions.open_in_new_window {
            self.open_model_in_new_window(model_path);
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
            ui::theme::apply_theme(&self.inspector_egui_ctx, self.state.dark_theme);
            if let Some(w) = self.window.as_ref() {
                sync_native_titlebar_theme(w, self.state.dark_theme);
            }
            if let Some(w) = self.inspector_window.as_ref() {
                sync_native_titlebar_theme(w, self.state.dark_theme);
            }
            self.needs_redraw = true;
            self.inspector_needs_redraw = true;
        }
        if actions.toggle_always_on_top {
            self.state.always_on_top = !self.state.always_on_top;
            self.apply_window_mode();
        }
        if let Some(bg) = actions.select_background {
            self.state.set_background_mode(bg);
            self.apply_window_mode();
        }
        if actions.toggle_transparent_desktop {
            let next = !self.state.transparent_desktop;
            self.state.set_transparent_desktop(next);
            self.apply_window_mode();
        }
        if let Some(path) = actions.reveal_path {
            if let Err(err) = security::reveal_in_file_manager(&path) {
                self.state.status_message = Some(err);
                self.needs_redraw = true;
            }
        }
        if let Some(raw_text) = actions.copy_text {
            let text = if raw_text.starts_with(r"\\?\") && !raw_text.starts_with(r"\\?\UNC\") {
                raw_text[4..].to_string()
            } else {
                raw_text
            };
            if from_inspector && self.inspector_window.is_some() {
                self.inspector_egui_ctx.copy_text(text);
                self.inspector_needs_redraw = true;
            } else {
                self.egui_ctx.copy_text(text);
                self.needs_redraw = true;
            }
        }
        if let Some(path) = actions.inspect_model {
            let clean = security::clean_display_path(&path);
            self.state.inspected_model_path = Some(clean);
            self.state.drawer_tab = DrawerTab::Info;
            self.state.drawer_open = true;
            self.refresh_inspected_file_info();
            self.sync_inspector_window(event_loop);
            if let Some(w) = self.inspector_window.as_ref() {
                let title = self.state.inspector_window_title();
                if self.inspector_last_title != title {
                    w.set_title(&title);
                    self.inspector_last_title = title;
                }
                w.focus_window();
                w.request_redraw();
            }
            self.inspector_needs_redraw = true;
            self.needs_redraw = true;
        }
        if let Some(entry_idx) = actions.reload_grid_entry {
            self.state.grid.evict_slot(entry_idx);
            self.pending_grid_upload_indices.remove(&entry_idx);
            self.flush_evicted_grid_textures();
            self.needs_redraw = true;
        }
        if actions.reload_current_model {
            if let Some(path) = self.state.current_model_path.clone() {
                self.spawn_load_model(path);
            }
        }

        let mut need_renderer_switch = false;
        if let Some(new_luid) = actions.select_gpu_luid {
            self.state.selected_gpu_luid = new_luid;
            if self.active_gpu_luid != new_luid {
                self.active_gpu_luid = new_luid;
                need_renderer_switch = true;
            }
        }
        if let Some(new_backend_id) = actions.select_backend_id {
            if let Ok(parsed) = RequestedBackend::parse(&new_backend_id) {
                self.state.selected_backend_id = parsed.as_str().to_string();
                if self.requested_backend != parsed {
                    self.requested_backend = parsed;
                    need_renderer_switch = true;
                }
            }
        }
        if need_renderer_switch {
            self.recreate_renderer();
        }

        self.sync_inspector_window(event_loop);
        if from_inspector {
            self.needs_redraw = true;
        }
        if let Some(w) = self.inspector_window.as_ref() {
            // Keep dynamic inspector title synced whenever language or active model changes.
            let title = self.state.inspector_window_title();
            if self.inspector_last_title != title {
                w.set_title(&title);
                self.inspector_last_title = title;
                self.inspector_needs_redraw = true;
            }
        }
    }

    fn handle_rig_loaded(&mut self, path: PathBuf, result: Result<LoadedRig, String>) {
        match result {
            Ok(mut rig) => {
                let t_up = Instant::now();
                let pages = std::mem::take(&mut rig.pending_pages);
                rig.meta.texture_dimensions = pages
                    .iter()
                    .filter_map(|p| p.as_ref().map(|d| (d.width, d.height)))
                    .collect();
                rig.meta.texture_count = rig
                    .meta
                    .texture_dimensions
                    .len()
                    .max(rig.meta.texture_count);
                rig.meta.gpu_vram_bytes = crate::textures::estimate_pages_vram_bytes(&pages);
                if let Some(renderer) = self.renderer.as_mut() {
                    if let Some(old_tex) = self.state.single_tex_set.take() {
                        renderer.free_rig_texture_set(old_tex);
                    }
                    self.state.single_tex_set = Some(renderer.upload_rig_texture_set(&pages));
                }
                crate::prof::span_ms("rig_loaded:upload_rig_pages", t_up);
                if let Some(window) = self.window.as_ref() {
                    window.set_title(&format!("p2l-player — {}", rig.meta.display_name));
                }
                self.state.current_model_path = Some(security::clean_display_path(&path));
                self.state.inspected_model_path = None;
                self.state.install_rig(rig);
                self.state.view_mode = ViewMode::Single;
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.release_grid_targets();
                }
                self.refresh_inspected_file_info();
                if let Some(w) = self.inspector_window.as_ref() {
                    let title = self.state.inspector_window_title();
                    if self.inspector_last_title != title {
                        w.set_title(&title);
                        self.inspector_last_title = title;
                    }
                    self.inspector_needs_redraw = true;
                }
                self.needs_redraw = true;
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            Err(err) => {
                if path.is_dir() && security::validate_open_path(&path).is_ok() {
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
        let dir = match security::validate_open_path(&dir) {
            Ok(safe_dir) if safe_dir.is_dir() => security::clean_display_path(&safe_dir),
            Ok(_) => {
                self.state.status_message = Some("Selected path is not a directory".to_string());
                self.needs_redraw = true;
                return;
            }
            Err(err) => {
                self.state.status_message = Some(err);
                self.needs_redraw = true;
                return;
            }
        };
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

        // Tight 2.5ms per-frame GPU upload budget keeps frame time <4ms (>240 FPS) while letting
        // bursts of completed large-model tiles hit the screen rapidly.
        let upload_start = Instant::now();
        let budget = Duration::from_micros(2500);
        let mut uploaded_visible = 0usize;
        let mut vis_iter = kept_visible.into_iter();
        let mut pref_iter = kept_prefetch.into_iter();

        let mut refreshed_inspected = false;
        if let Some(renderer) = self.renderer.as_mut() {
            for (gen, idx, tex_max_dim, mut rig) in vis_iter.by_ref() {
                self.pending_grid_upload_indices.remove(&idx);
                let pages = std::mem::take(&mut rig.pending_pages);
                let vram_bytes = crate::textures::estimate_pages_vram_bytes(&pages);
                rig.meta.texture_dimensions = pages
                    .iter()
                    .filter_map(|p| p.as_ref().map(|d| (d.width, d.height)))
                    .collect();
                rig.meta.texture_count = rig
                    .meta
                    .texture_dimensions
                    .len()
                    .max(rig.meta.texture_count);
                rig.meta.gpu_vram_bytes = vram_bytes;
                let tex_set = renderer.upload_rig_texture_set(&pages);
                if self.state.grid.install_loaded_tile(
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
                ) {
                    if let (Some(insp_path), Some(entry)) = (
                        self.state.inspected_model_path.as_ref(),
                        self.state.grid.entries.get(idx),
                    ) {
                        if &entry.path == insp_path {
                            refreshed_inspected = true;
                        }
                    }
                }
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
                    rig.meta.texture_dimensions = pages
                        .iter()
                        .filter_map(|p| p.as_ref().map(|d| (d.width, d.height)))
                        .collect();
                    rig.meta.texture_count = rig
                        .meta
                        .texture_dimensions
                        .len()
                        .max(rig.meta.texture_count);
                    rig.meta.gpu_vram_bytes = vram_bytes;
                    let tex_set = renderer.upload_rig_texture_set(&pages);
                    if self.state.grid.install_loaded_tile(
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
                    ) {
                        if let (Some(insp_path), Some(entry)) = (
                            self.state.inspected_model_path.as_ref(),
                            self.state.grid.entries.get(idx),
                        ) {
                            if &entry.path == insp_path {
                                refreshed_inspected = true;
                            }
                        }
                    }
                    if upload_start.elapsed() >= budget {
                        break;
                    }
                }
            }
        }
        if refreshed_inspected {
            self.refresh_inspected_file_info();
            if self.inspector_window.is_some() {
                self.inspector_needs_redraw = true;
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
        let safe_path = match security::validate_open_path(&path) {
            Ok(p) => security::clean_display_path(&p),
            Err(err) => {
                self.state.loading_path = None;
                self.state.status_message = Some(err);
                self.needs_redraw = true;
                return;
            }
        };
        if safe_path.is_dir() {
            self.start_folder_scan(safe_path, false);
            return;
        }
        self.state.loading_path = Some(safe_path.clone());
        self.state.status_message = None;
        self.needs_redraw = true;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = player::init_cubism_core_auto();
            let res = LoadedRig::load_from_path(&safe_path);
            let _ = proxy.send_event(AppEvent::RigLoaded(safe_path, res));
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
            match security::validate_open_path(&path)
                .and_then(|safe| self.state.init_cubism_core(Some(&safe)))
            {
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
            if self.inspector_window.is_some() {
                self.inspector_needs_redraw = true;
            }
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
        if let Some(insp) = self.inspector_window.as_ref() {
            insp.set_window_level(level);
            sync_native_titlebar_theme(insp, self.state.dark_theme);
        }
        self.needs_redraw = true;
    }

    fn render_frame(&mut self, event_loop: &ActiveEventLoop) {
        self.needs_redraw = false;
        self.next_frame_deadline = None;
        let now = Instant::now();
        // Clamp single-frame dt spikes (e.g. right after file dialogs, window drags, or idle wakeups)
        // to <= 1/24s so animations and physics stay silky smooth without sudden lurches.
        let dt = (now - self.last_frame)
            .as_secs_f32()
            .clamp(0.0, 1.0 / 24.0);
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
                vsync: self.state.frame_rate_limit.is_vsync(),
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
                    self.cjk_font_bytes = Some(bytes.clone());
                    ui::theme::attach_cjk_font(&self.egui_ctx, bytes.clone());
                    if self.inspector_window.is_some() && !self.inspector_cjk_attached {
                        ui::theme::attach_cjk_font(&self.inspector_egui_ctx, bytes);
                        self.inspector_cjk_attached = true;
                        self.inspector_needs_redraw = true;
                    }
                    self.needs_redraw = true;
                }
            }
        }

        // Apply deferred UI actions outside egui pass (also syncs independent inspector window).
        self.apply_ui_actions(actions, event_loop, false);

        // Keep live parameter readouts in the inspector window fresh while animating (~25 Hz)
        // without starving or stalling main animation frame pacing.
        if self.inspector_window.is_some()
            && self.state.drawer_tab == DrawerTab::Parameters
            && self.state.playing
            && !telemetry.settled
            && self.last_inspector_sync.elapsed() >= Duration::from_millis(40)
        {
            self.inspector_needs_redraw = true;
        }
        if self.inspector_needs_redraw {
            if let Some(iw) = self.inspector_window.as_ref() {
                iw.request_redraw();
            }
        }

        // Low-power residency & frame-rate pacing:
        // - Idle / empty / settled windows enter true OS Wait (~0% CPU, 0 wakeups/s).
        // - Active animations respect FrameRateLimit (VSync / 60 / 120 / 240 via WaitUntil, or
        //   Poll only when Uncapped or during a 1-frame immediate UI/upload burst).
        let egui_repaint = full_output
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .min()
            .unwrap_or(Duration::MAX);

        let frame_end = Instant::now();
        match schedule_next_frame(
            now,
            frame_end,
            self.needs_redraw,
            telemetry.settled,
            telemetry.next_wakeup_ms,
            egui_repaint,
            self.state.frame_rate_limit,
        ) {
            NextFrameSchedule::ImmediatePoll => {
                self.needs_redraw = false;
                self.next_frame_deadline = None;
                window.request_redraw();
                event_loop.set_control_flow(ControlFlow::Poll);
            }
            NextFrameSchedule::ImmediateVSync => {
                self.needs_redraw = false;
                self.next_frame_deadline = None;
                window.request_redraw();
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            NextFrameSchedule::WaitUntil(deadline) => {
                self.next_frame_deadline = Some(deadline);
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
            NextFrameSchedule::IdleSleep => {
                self.next_frame_deadline = None;
                event_loop.set_control_flow(ControlFlow::Wait);
            }
        }
    }
}

impl ApplicationHandler<AppEvent> for PlayerApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_icon = load_window_icon();
        self.window_icon = window_icon.clone();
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
        match Renderer::new_with_gpu(
            &window,
            size.width,
            size.height,
            self.requested_backend,
            self.active_gpu_luid,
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
                self.cjk_font_bytes = Some(bytes.clone());
                if !self.first_frame_presented || self.state.loading_path.is_some() {
                    self.pending_cjk_font = Some(bytes);
                } else {
                    ui::theme::attach_cjk_font(&self.egui_ctx, bytes.clone());
                    if self.inspector_window.is_some() && !self.inspector_cjk_attached {
                        ui::theme::attach_cjk_font(&self.inspector_egui_ctx, bytes);
                        self.inspector_cjk_attached = true;
                        self.inspector_needs_redraw = true;
                    }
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

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.shutting_down {
            return;
        }
        if self.needs_redraw {
            self.next_frame_deadline = None;
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
        } else if let Some(deadline) = self.next_frame_deadline {
            let now = Instant::now();
            if now >= deadline {
                self.next_frame_deadline = None;
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
        }
        if self.inspector_needs_redraw {
            if let Some(w) = self.inspector_window.as_ref() {
                w.request_redraw();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.shutting_down {
            return;
        }

        // Route events belonging to the independent OS Inspector Window.
        if self.inspector_window.as_ref().is_some_and(|w| w.id() == id) {
            let Some(insp_win) = self.inspector_window.clone() else { return };
            // Never feed `RedrawRequested` into `egui_winit::on_window_event`, which returns
            // `repaint = true` and would otherwise cause an infinite idle redraw spin.
            if !matches!(event, WindowEvent::RedrawRequested) {
                if let Some(ew) = self.inspector_egui_winit.as_mut() {
                    let resp = ew.on_window_event(&insp_win, &event);
                    if resp.repaint {
                        self.inspector_needs_redraw = true;
                    }
                }
            }
            match event {
                WindowEvent::CloseRequested => {
                    self.state.drawer_open = false;
                    self.close_inspector_window();
                    self.needs_redraw = true;
                    if let Some(w) = self.window.as_ref() {
                        w.request_redraw();
                    }
                }
                WindowEvent::Resized(new_size) => {
                    if let Some(r) = self.renderer.as_mut() {
                        r.resize_inspector(new_size.width, new_size.height);
                    }
                    self.inspector_needs_redraw = true;
                    insp_win.request_redraw();
                }
                WindowEvent::ScaleFactorChanged { .. } => {
                    self.inspector_needs_redraw = true;
                    insp_win.request_redraw();
                }
                WindowEvent::KeyboardInput { event: key_event, .. } => {
                    if key_event.state == ElementState::Pressed
                        && !key_event.repeat
                        && !self.inspector_egui_ctx.wants_keyboard_input()
                    {
                        if matches!(
                            key_event.logical_key,
                            Key::Named(NamedKey::Escape) | Key::Named(NamedKey::Tab)
                        ) {
                            self.state.drawer_open = false;
                            self.close_inspector_window();
                            self.needs_redraw = true;
                            if let Some(w) = self.window.as_ref() {
                                w.request_redraw();
                            }
                        }
                    }
                }
                WindowEvent::RedrawRequested => {
                    self.render_inspector_frame(event_loop);
                }
                WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. } => {
                    self.inspector_needs_redraw = true;
                    insp_win.request_redraw();
                }
                _ => {}
            }
            return;
        }

        let Some(window) = self.window.clone() else { return };
        if window.id() != id {
            return;
        }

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

        // Never feed `RedrawRequested` into `egui_winit::on_window_event`: in egui-winit 0.31 it
        // returns `EventResponse { repaint: true }`, which previously forced `needs_redraw = true`
        // on every frame and prevented idle/empty windows from ever sleeping.
        let egui_consumed = if !matches!(event, WindowEvent::RedrawRequested) {
            if let Some(ew) = self.egui_winit.as_mut() {
                let resp = ew.on_window_event(&window, &event);
                if resp.repaint {
                    self.needs_redraw = true;
                }
                resp.consumed
            } else {
                false
            }
        } else {
            false
        };

        match event {
            WindowEvent::CloseRequested => {
                self.begin_fast_exit(event_loop);
                return;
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
                match security::validate_open_path(&path) {
                    Ok(safe) => {
                        if safe.is_dir() {
                            self.start_folder_scan(safe, true);
                        } else {
                            self.spawn_load_model(safe);
                        }
                    }
                    Err(err) => {
                        self.state.status_message = Some(err);
                        self.needs_redraw = true;
                    }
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
                    if let Some((rx, ry)) = self.right_press_origin {
                        if !self.right_dragged {
                            let dist = ((px - rx).powi(2) + (py - ry).powi(2)).sqrt();
                            if dist > 4.0 {
                                self.right_dragged = true;
                            }
                        }
                        if self.right_dragged {
                            if let Some((lx, ly)) = prev {
                                self.state.camera.pan_x += px - lx;
                                self.state.camera.pan_y += py - ly;
                            }
                        }
                    } else if let Some((lx, ly)) = prev {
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
                                self.right_press_origin = None;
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
                        self.state.single_context_menu_pos = None;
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
                    (MouseButton::Middle, ElementState::Pressed) => {
                        self.state.single_context_menu_pos = None;
                        self.right_press_origin = None;
                        self.panning_canvas = true;
                    }
                    (MouseButton::Middle, ElementState::Released) => {
                        self.panning_canvas = false;
                    }
                    (MouseButton::Right, ElementState::Pressed) => {
                        self.state.single_context_menu_pos = None;
                        self.right_press_origin = self.cursor_phys;
                        self.right_dragged = false;
                        self.panning_canvas = true;
                    }
                    (MouseButton::Right, ElementState::Released) => {
                        let was_quick_click =
                            self.right_press_origin.is_some() && !self.right_dragged;
                        self.panning_canvas = false;
                        self.right_press_origin = None;
                        self.right_dragged = false;
                        if was_quick_click {
                            if let Some((px, py)) = self.cursor_phys {
                                let ppp = self.egui_ctx.pixels_per_point().max(0.5);
                                self.state.single_context_menu_pos = Some([px / ppp, py / ppp]);
                                self.needs_redraw = true;
                            }
                        }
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
                        self.sync_inspector_window(event_loop);
                        self.needs_redraw = true;
                    }
                    Key::Named(NamedKey::Escape) => {
                        if self.state.single_context_menu_pos.is_some()
                            || self.state.grid_context_menu.is_some()
                        {
                            self.state.single_context_menu_pos = None;
                            self.state.grid_context_menu = None;
                            self.needs_redraw = true;
                        } else if self.state.transparent_desktop {
                            self.state.set_transparent_desktop(false);
                            self.apply_window_mode();
                        } else if self.state.drawer_open {
                            self.state.drawer_open = false;
                            self.close_inspector_window();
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

/// Applies subtle native Windows 11 DWM Acrylic/Transient backdrop (`DWMWA_SYSTEMBACKDROP_TYPE`)
/// to the independent Inspector Window titlebar/frame, gracefully falling back to Mica or no-op
/// on Windows 10 while keeping the opaque client UI surface sharp and readable.
#[cfg(target_os = "windows")]
fn apply_inspector_backdrop(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMSBT_MAINWINDOW, DWMSBT_TRANSIENTWINDOW,
        DWMWA_SYSTEMBACKDROP_TYPE,
    };

    let Ok(wh) = window.window_handle() else { return };
    let RawWindowHandle::Win32(h) = wh.as_raw() else { return };
    let hwnd = HWND(h.hwnd.get() as *mut _);
    let transient = DWMSBT_TRANSIENTWINDOW.0;
    let res = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &transient as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        )
    };
    if res.is_err() {
        let main_win = DWMSBT_MAINWINDOW.0;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &main_win as *const i32 as *const _,
                std::mem::size_of::<i32>() as u32,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_inspector_backdrop(_window: &Window) {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NextFrameSchedule {
    ImmediatePoll,
    ImmediateVSync,
    WaitUntil(Instant),
    IdleSleep,
}

fn schedule_next_frame(
    frame_start: Instant,
    frame_end: Instant,
    burst_redraw: bool,
    settled: bool,
    next_wakeup_ms: u32,
    egui_repaint: Duration,
    limit: FrameRateLimit,
) -> NextFrameSchedule {
    if burst_redraw {
        return NextFrameSchedule::ImmediatePoll;
    }

    let animating = !settled || egui_repaint <= Duration::from_millis(2);
    if animating {
        return match limit {
            FrameRateLimit::Uncapped => NextFrameSchedule::ImmediatePoll,
            FrameRateLimit::VSync => NextFrameSchedule::ImmediateVSync,
            FrameRateLimit::Fps60 | FrameRateLimit::Fps120 | FrameRateLimit::Fps240 => {
                let fps = limit.target_fps().unwrap_or(240).max(1);
                let interval = Duration::from_nanos(1_000_000_000u64 / fps as u64);
                let deadline = frame_start + interval;
                if deadline <= frame_end {
                    NextFrameSchedule::ImmediateVSync
                } else {
                    NextFrameSchedule::WaitUntil(deadline)
                }
            }
        };
    }

    // Idle / settled window: sleep cleanly until the earliest finite wakeup (or indefinite OS Wait).
    let mut wake: Option<Duration> = None;
    if next_wakeup_ms < 60_000 {
        wake = Some(Duration::from_millis(next_wakeup_ms as u64));
    }
    if egui_repaint < Duration::from_secs(3600) {
        wake = Some(match wake {
            Some(w) => w.min(egui_repaint),
            None => egui_repaint,
        });
    }
    match wake {
        Some(w) => NextFrameSchedule::WaitUntil(frame_start + w),
        None => NextFrameSchedule::IdleSleep,
    }
}

/// Computes a safe physical `(x, y)` position for the independent Inspector Window:
/// prefers right of `main_rect`, falls back to left of `main_rect`, and otherwise clamps strictly
/// inside `monitor_bounds` (`(mon_x, mon_y, mon_w, mon_h)`) so maximized or edge-snapped windows
/// never spawn the inspector off-screen.
fn compute_inspector_spawn_pos(
    main_rect: (i32, i32, i32, i32),
    insp_size: (i32, i32),
    monitor_bounds: Option<(i32, i32, i32, i32)>,
) -> (i32, i32) {
    let (mx, my, mw, _mh) = main_rect;
    let (iw, ih) = (insp_size.0.max(1), insp_size.1.max(1));
    const GAP: i32 = 12;
    let right_x = mx + mw + GAP;

    let Some((mon_x, mon_y, mon_w, mon_h)) = monitor_bounds else {
        return (right_x, my);
    };
    let mon_right = mon_x + mon_w.max(1);
    let mon_bottom = mon_y + mon_h.max(1);
    let max_x = (mon_right - iw).max(mon_x);
    let max_y = (mon_bottom - ih).max(mon_y);

    let x = if right_x + iw <= mon_right {
        right_x
    } else {
        let left_x = mx - iw - GAP;
        if left_x >= mon_x {
            left_x
        } else {
            (mon_right - iw - 24).clamp(mon_x, max_x)
        }
    };
    let y = my.clamp(mon_y, max_y);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::{
        compute_inspector_spawn_pos, load_window_icon, schedule_next_frame, NextFrameSchedule,
        WINDOW_ICON_PNG,
    };
    use crate::player::FrameRateLimit;
    use std::time::{Duration, Instant};

    #[test]
    fn embedded_window_icon_decodes_to_valid_64x64_rgba() {
        let decoded = p2l_runtime::png::decode(WINDOW_ICON_PNG).expect("embedded PNG should decode");
        assert_eq!((decoded.width, decoded.height), (64, 64));
        assert_eq!(decoded.rgba.len(), 64 * 64 * 4);
        assert!(decoded.rgba.chunks_exact(4).any(|px| px[3] == 255));
        assert!(load_window_icon().is_some());
    }

    #[test]
    fn empty_idle_window_enters_true_idle_sleep_and_capped_fps_uses_wait_until() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_micros(500);
        // Empty settled window -> true OS Wait (0% CPU).
        assert_eq!(
            schedule_next_frame(t0, t1, false, true, u32::MAX, Duration::MAX, FrameRateLimit::Fps240),
            NextFrameSchedule::IdleSleep
        );
        // Active animation @ 240 FPS -> WaitUntil(~4.16ms), NOT Poll.
        assert!(matches!(
            schedule_next_frame(t0, t1, false, false, 16, Duration::MAX, FrameRateLimit::Fps240),
            NextFrameSchedule::WaitUntil(_)
        ));
        // Active animation @ VSync -> ImmediateVSync (Present(1,0) paces without Poll).
        assert_eq!(
            schedule_next_frame(t0, t1, false, false, 16, Duration::MAX, FrameRateLimit::VSync),
            NextFrameSchedule::ImmediateVSync
        );
        // Uncapped -> ImmediatePoll.
        assert_eq!(
            schedule_next_frame(t0, t1, false, false, 16, Duration::MAX, FrameRateLimit::Uncapped),
            NextFrameSchedule::ImmediatePoll
        );
    }

    #[test]
    fn inspector_spawn_pos_prefers_right_then_left_then_clamps_in_monitor() {
        let mon = Some((0, 0, 1920, 1080));
        // Centered main window -> spawns to the right.
        assert_eq!(
            compute_inspector_spawn_pos((200, 100, 720, 820), (360, 640), mon),
            (932, 100)
        );
        // Right-edge main window -> spawns to the left.
        assert_eq!(
            compute_inspector_spawn_pos((1150, 100, 720, 820), (360, 640), mon),
            (778, 100)
        );
        // Maximized main window -> clamps cleanly inside monitor bounds.
        let (x, y) = compute_inspector_spawn_pos((0, 0, 1920, 1080), (360, 640), mon);
        assert!(x >= 0 && x + 360 <= 1920);
        assert!(y >= 0 && y + 640 <= 1080);
    }
}
