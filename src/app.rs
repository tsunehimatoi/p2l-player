use crate::gfx::{RenderFrameParams, Renderer};
use crate::i18n;
use crate::player::{LoadedRig, PlayerState};
use crate::ui;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowAttributes, WindowId, WindowLevel};

#[derive(Clone, Debug)]
pub struct LaunchConfig {
    pub initial_model: Option<PathBuf>,
    pub start_transparent: bool,
    pub start_topmost: bool,
}

pub enum AppEvent {
    RigLoaded(PathBuf, Result<LoadedRig, String>),
    CjkFontLoaded(Vec<u8>),
}

pub struct PlayerApp {
    config: LaunchConfig,
    proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    egui_ctx: egui::Context,
    egui_winit: Option<egui_winit::State>,
    state: PlayerState,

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
    pub fn new(config: LaunchConfig, proxy: EventLoopProxy<AppEvent>) -> Self {
        let mut state = PlayerState::default();
        let _ = state.init_cubism_core(None);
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
            config,
            proxy,
            window: None,
            renderer: None,
            egui_ctx,
            egui_winit: None,
            state,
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

    fn spawn_load_model(&mut self, path: PathBuf) {
        self.state.loading_path = Some(path.clone());
        self.state.status_message = None;
        self.needs_redraw = true;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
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

        let telemetry = self.state.step(dt);

        let Some(window) = self.window.clone() else { return };
        let Some(egui_winit) = self.egui_winit.as_mut() else { return };

        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }

        let raw_input = egui_winit.take_egui_input(&window);
        let mut actions = ui::UiActions::default();
        let full_output = self.egui_ctx.run(raw_input, |ctx| {
            actions = ui::build_ui(ctx, &mut self.state);
        });

        egui_winit.handle_platform_output(&window, full_output.platform_output);

        let ppp = full_output.pixels_per_point;
        let primitives = self.egui_ctx.tessellate(full_output.shapes, ppp);

        let (cw, ch) = self.state.canvas_size();
        let margin = self.state.viewport_margin();
        let (draw_scale, draw_offset_x, draw_offset_y) = self.state.camera.draw_transform(
            cw,
            ch,
            size.width as f32,
            size.height as f32,
            margin,
        );

        if let Some(renderer) = self.renderer.as_mut() {
            let params = RenderFrameParams {
                width: size.width,
                height: size.height,
                pixels_per_point: ppp,
                background: self.state.background,
                dark_theme: self.state.dark_theme,
                rig: self.state.rig.as_ref(),
                draw_scale,
                draw_offset_x,
                draw_offset_y,
                egui_textures_delta: &full_output.textures_delta,
                egui_primitives: &primitives,
            };
            if let Err(err) = renderer.render(params) {
                self.state.status_message = Some(format!("Render error: {err}"));
            }
        }

        // Apply deferred UI actions outside egui pass.
        if actions.open_model_dialog {
            self.open_model_dialog();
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
            event_loop.set_control_flow(ControlFlow::WaitUntil(now + Duration::from_millis(8)));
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

        let mut attrs = WindowAttributes::default()
            .with_title("p2l-player")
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
                .with_no_redirection_bitmap(true);
        }
        #[cfg(not(target_os = "windows"))]
        {
            attrs = attrs.with_transparent(true);
        }

        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("Failed to create window: {e}");
                event_loop.exit();
                return;
            }
        };

        sync_native_titlebar_theme(&window, self.state.dark_theme);

        let size = window.inner_size();
        match Renderer::new(&window, size.width, size.height) {
            Ok(r) => {
                self.state.backend_label = r.backend_name();
                self.renderer = Some(r);
            }
            Err(e) => {
                eprintln!("Failed to initialize GPU renderer: {e}");
                event_loop.exit();
                return;
            }
        }

        let egui_winit = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        self.egui_winit = Some(egui_winit);
        self.window = Some(window.clone());

        if let Some(path) = self.config.initial_model.take() {
            self.spawn_load_model(path);
        }
        window.request_redraw();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::CjkFontLoaded(bytes) => {
                ui::theme::attach_cjk_font(&self.egui_ctx, bytes);
                self.needs_redraw = true;
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            AppEvent::RigLoaded(path, result) => match result {
                Ok(mut rig) => {
                    if let Some(renderer) = self.renderer.as_mut() {
                        let pages = std::mem::take(&mut rig.pending_pages);
                        renderer.upload_rig_pages(&pages);
                    }
                    if let Some(window) = self.window.as_ref() {
                        window.set_title(&format!("p2l-player — {}", rig.meta.display_name));
                    }
                    self.state.install_rig(rig);
                    self.needs_redraw = true;
                    if let Some(w) = self.window.as_ref() {
                        w.request_redraw();
                    }
                }
                Err(err) => {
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
            },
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
            WindowEvent::DroppedFile(path) => {
                self.spawn_load_model(path);
                window.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let px = position.x as f32;
                let py = position.y as f32;
                let prev = self.cursor_phys;
                self.cursor_phys = Some((px, py));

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
                if egui_consumed {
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
                if egui_consumed {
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
                        if self.state.hide_ui {
                            self.state.hide_ui = false;
                            self.needs_redraw = true;
                        } else if self.state.transparent_desktop {
                            self.state.set_transparent_desktop(false);
                            self.apply_window_mode();
                        } else if self.state.drawer_open {
                            self.state.drawer_open = false;
                            self.needs_redraw = true;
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
                        "h" => {
                            self.state.hide_ui = !self.state.hide_ui;
                            self.needs_redraw = true;
                        }
                        "r" => {
                            self.state.camera.reset();
                            self.needs_redraw = true;
                        }
                        "o" => {
                            self.open_model_dialog();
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
