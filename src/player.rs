use crate::fps::FpsCounter;
use crate::gfx::RigTextureSetId;
use crate::grid::GridBrowser;
use crate::i18n::{self, Language};
use crate::textures::{decode_rig_textures_capped, decode_rig_textures_ex, DecodedPage};
use p2l_runtime::ffi;
use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundMode {
    Dark,
    Light,
    Checker,
    Transparent,
}

impl BackgroundMode {
    pub const ALL: [BackgroundMode; 4] = [
        BackgroundMode::Dark,
        BackgroundMode::Light,
        BackgroundMode::Checker,
        BackgroundMode::Transparent,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        let s = i18n::tr(lang);
        match self {
            Self::Dark => s.bg_dark,
            Self::Light => s.bg_light,
            Self::Checker => s.bg_checker,
            Self::Transparent => s.bg_clear,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ParamMeta {
    pub index: u32,
    pub id: String,
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub snaps: Vec<f32>,
}

impl ParamMeta {
    /// Returns sorted, deduplicated key-point values on `[min, max]` for track dots & right-click snapping.
    pub fn key_points(&self) -> Vec<f32> {
        let eps = ((self.max - self.min).abs() * 1e-4).max(1e-4);
        let mut pts: Vec<f32> = if !self.snaps.is_empty() {
            self.snaps
                .iter()
                .copied()
                .filter(|&v| v.is_finite() && v >= self.min - eps && v <= self.max + eps)
                .map(|v| v.clamp(self.min, self.max))
                .collect()
        } else {
            vec![self.min, self.default.clamp(self.min, self.max), self.max]
        };
        let def = self.default.clamp(self.min, self.max);
        if !pts.iter().any(|&v| (v - def).abs() <= eps) {
            pts.push(def);
        }
        pts.sort_by(|a, b| a.total_cmp(b));
        let mut deduped: Vec<f32> = Vec::with_capacity(pts.len());
        for v in pts {
            if deduped.last().map_or(true, |&prev| (v - prev).abs() > eps) {
                deduped.push(v);
            }
        }
        deduped
    }
}

/// Formats parameter values identically to PSD2Live's `formatParamValue`.
pub fn format_param_value(value: f32) -> String {
    let clean = if value.abs() < 0.004 { 0.0 } else { value };
    if clean.abs() >= 10.0 {
        format!("{clean:.1}")
    } else {
        format!("{clean:.2}")
    }
}

#[derive(Clone, Debug)]
pub struct GuiNode {
    pub name: String,
    /// `Some(param_index)` for a leaf parameter, `None` for a group folder.
    pub parameter: Option<u32>,
    pub children: u32,
    pub open: bool,
}

#[derive(Clone, Debug)]
pub struct ClipMeta {
    pub index: u32,
    pub name: String,
    pub group: String,
    pub duration: f32,
    pub looping: bool,
}

#[derive(Clone, Debug)]
pub struct ExprMeta {
    pub index: u32,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct HitAreaMeta {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct RigMeta {
    pub display_name: String,
    pub model_kind_label: String,
    pub canvas_width: f32,
    pub canvas_height: f32,
    pub params: Vec<ParamMeta>,
    pub gui_nodes: Vec<GuiNode>,
    pub clips: Vec<ClipMeta>,
    pub expressions: Vec<ExprMeta>,
    pub hit_areas: Vec<HitAreaMeta>,
    pub advanced_available: u32,
}

/// Owns a `p2l-runtime` rig handle plus decoded texture payloads ready to upload on the render thread.
pub struct LoadedRig {
    handle: *mut ffi::Handle,
    pub meta: RigMeta,
    pub pending_pages: Vec<Option<DecodedPage>>,
}

// Safety: `p2l_runtime::ffi::Handle` is exclusively owned by `LoadedRig` and moved once from the
// background loader thread to the render thread.
unsafe impl Send for LoadedRig {}

impl Drop for LoadedRig {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { ffi::p2l_rig_free(self.handle) };
            self.handle = ptr::null_mut();
        }
    }
}

impl LoadedRig {
    pub fn raw(&self) -> *const ffi::Handle {
        self.handle
    }

    pub fn raw_mut(&mut self) -> *mut ffi::Handle {
        self.handle
    }

    /// Fast grid-mode loader: skips unused parameter/GUI/expression/hit-area FFI inspection and
    /// checks `still_needed()` before & during PNG decoding so fast scrolling aborts stale loads
    /// in sub-millisecond time. Returns `Ok(None)` when cancelled.
    pub fn load_for_grid(
        path: &Path,
        max_tex_dim: Option<u32>,
        parallel_pages: bool,
        still_needed: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Self>, String> {
        if !still_needed() {
            return Ok(None);
        }
        let path_str = path
            .to_str()
            .ok_or_else(|| "Model path is not valid UTF-8".to_string())?;
        let c_path = CString::new(path_str).map_err(|_| "Model path contains interior NUL".to_string())?;

        let mut err_buf = vec![0u8; 512];
        let handle = unsafe {
            ffi::p2l_rig_load_file(
                c_path.as_ptr(),
                0,
                err_buf.as_mut_ptr() as *mut c_char,
                err_buf.len(),
            )
        };
        if handle.is_null() {
            let msg = c_buf_to_string(&err_buf);
            return Err(if msg.is_empty() {
                format!("Failed to load {}", path.display())
            } else {
                msg
            });
        }

        if !still_needed() {
            unsafe { ffi::p2l_rig_free(handle) };
            return Ok(None);
        }

        let base_dir = if path.is_dir() {
            Some(path)
        } else {
            path.parent()
        };
        let Some(pending_pages) =
            decode_rig_textures_ex(handle, base_dir, max_tex_dim, parallel_pages, still_needed)
        else {
            unsafe { ffi::p2l_rig_free(handle) };
            return Ok(None);
        };

        unsafe { ffi::p2l_evaluate(handle) };
        let meta = inspect_rig_meta_light(handle, path);
        Ok(Some(Self {
            handle,
            meta,
            pending_pages,
        }))
    }

    /// Loads a `.p2lrt`, `.model3.json`, `.moc3`, `.zip`, `QDPREVIEW`, or model directory on a
    /// background worker thread and decodes all texture pages in parallel at full resolution.
    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        Self::load_from_path_capped(path, None)
    }

    /// Loads a rig and optionally caps each decoded texture page edge to `max_tex_dim` pixels
    /// (used in tiled grid view for up to 64× lower VRAM usage).
    pub fn load_from_path_capped(path: &Path, max_tex_dim: Option<u32>) -> Result<Self, String> {
        let path_str = path
            .to_str()
            .ok_or_else(|| "Model path is not valid UTF-8".to_string())?;
        let c_path = CString::new(path_str).map_err(|_| "Model path contains interior NUL".to_string())?;

        let t_load = std::time::Instant::now();
        let mut err_buf = vec![0u8; 512];
        let handle = unsafe {
            ffi::p2l_rig_load_file(
                c_path.as_ptr(),
                0,
                err_buf.as_mut_ptr() as *mut c_char,
                err_buf.len(),
            )
        };
        crate::prof::span_ms("worker:p2l_rig_load_file", t_load);
        if handle.is_null() {
            let msg = c_buf_to_string(&err_buf);
            return Err(if msg.is_empty() {
                format!("Failed to load {}", path.display())
            } else {
                msg
            });
        }

        unsafe { ffi::p2l_evaluate(handle) };

        let base_dir = if path.is_dir() {
            Some(path)
        } else {
            path.parent()
        };
        let t_tex = std::time::Instant::now();
        let pending_pages = decode_rig_textures_capped(handle, base_dir, max_tex_dim);
        crate::prof::span_ms("worker:decode_rig_textures", t_tex);
        let meta = inspect_rig_meta(handle, path);

        Ok(Self {
            handle,
            meta,
            pending_pages,
        })
    }

    /// Tests named hit areas (e.g. `HitAreaHead`, `HitAreaBody`) at canvas coords.
    pub fn hit_test_area(&self, cx: f32, cy: f32) -> Option<usize> {
        if self.handle.is_null() {
            return None;
        }
        let mut area = -1i32;
        let hit = unsafe {
            ffi::p2l_hit_test_ex(
                self.handle,
                cx,
                cy,
                1 | 2, // P2L_HIT_ALPHA_MASK | P2L_HIT_OCCLUDERS
                &mut area,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if hit && area >= 0 {
            Some(area as usize)
        } else {
            None
        }
    }
}

/// Camera state in viewport physical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }
}

impl Camera {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Computes `(scale, offset_x, offset_y)` for `p2l_gpu_draw_rig` in physical pixels.
    pub fn draw_transform(
        &self,
        canvas_w: f32,
        canvas_h: f32,
        viewport_w: f32,
        viewport_h: f32,
        margin: f32,
    ) -> (f32, f32, f32) {
        let cw = canvas_w.max(1.0);
        let ch = canvas_h.max(1.0);
        let vw = viewport_w.max(1.0);
        let vh = viewport_h.max(1.0);

        let fit = ((vw * (1.0 - margin * 2.0)) / cw).min((vh * (1.0 - margin * 2.0)) / ch);
        let scale = (fit * self.zoom).max(0.01);
        let offset_x = (vw - cw * scale) * 0.5 + self.pan_x;
        let offset_y = (vh - ch * scale) * 0.5 + self.pan_y;
        (scale, offset_x, offset_y)
    }

    pub fn zoom_at(
        &mut self,
        factor: f32,
        cursor_x: f32,
        cursor_y: f32,
        canvas_w: f32,
        canvas_h: f32,
        viewport_w: f32,
        viewport_h: f32,
        margin: f32,
    ) {
        let (old_scale, old_ox, old_oy) =
            self.draw_transform(canvas_w, canvas_h, viewport_w, viewport_h, margin);
        let cx = (cursor_x - old_ox) / old_scale;
        let cy = (cursor_y - old_oy) / old_scale;

        self.zoom = (self.zoom * factor).clamp(0.15, 12.0);
        let (new_scale, base_ox, base_oy) = Camera {
            zoom: self.zoom,
            pan_x: 0.0,
            pan_y: 0.0,
        }
        .draw_transform(canvas_w, canvas_h, viewport_w, viewport_h, margin);

        self.pan_x = cursor_x - cx * new_scale - base_ox;
        self.pan_y = cursor_y - cy * new_scale - base_oy;
    }

    pub fn screen_to_canvas(
        &self,
        sx: f32,
        sy: f32,
        canvas_w: f32,
        canvas_h: f32,
        viewport_w: f32,
        viewport_h: f32,
        margin: f32,
    ) -> (f32, f32) {
        let (scale, ox, oy) = self.draw_transform(canvas_w, canvas_h, viewport_w, viewport_h, margin);
        ((sx - ox) / scale, (sy - oy) / scale)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FrameTelemetry {
    pub settled: bool,
    pub next_wakeup_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawerTab {
    Parameters,
    Motion,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    Single,
    Grid,
}

/// Core player state shared between the event loop, renderer, and UI.
pub struct PlayerState {
    pub view_mode: ViewMode,
    pub rig: Option<LoadedRig>,
    pub single_tex_set: Option<RigTextureSetId>,
    pub grid: GridBrowser,
    pub camera: Camera,
    pub background: BackgroundMode,
    pub pre_transparent_bg: BackgroundMode,

    // Appearance & i18n
    pub dark_theme: bool,
    pub language: Language,
    pub show_fps: bool,
    pub fps: FpsCounter,

    // Window & Transparent Desktop mode
    pub transparent_desktop: bool,
    pub always_on_top: bool,
    pub model_opacity: f32,

    // Playback & simulation toggles
    pub playing: bool,
    pub playback_speed: f32,
    pub physics_enabled: bool,
    pub blink_enabled: bool,
    pub breath_enabled: bool,
    pub gaze_enabled: bool,
    pub advanced_enabled: bool,
    pub active_clip: i32,
    pub active_expression: i32,

    // UI state
    pub drawer_open: bool,
    pub drawer_tab: DrawerTab,
    pub param_search: String,
    /// Per-parameter flag indicating the user manually adjusted it (overrides playing motion/behaviors).
    pub param_overrides: Vec<bool>,
    pub status_message: Option<String>,
    pub loading_path: Option<PathBuf>,
    pub cubism_core_version: u32,
    pub backend_label: String,
    pub last_hit_label: Option<(String, f32)>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            view_mode: ViewMode::Single,
            rig: None,
            single_tex_set: None,
            grid: GridBrowser::default(),
            camera: Camera::default(),
            background: BackgroundMode::Dark,
            pre_transparent_bg: BackgroundMode::Dark,
            dark_theme: true,
            language: Language::detect_system(),
            show_fps: true,
            fps: FpsCounter::new(),
            transparent_desktop: false,
            always_on_top: false,
            model_opacity: 1.0,
            playing: true,
            playback_speed: 1.0,
            physics_enabled: true,
            blink_enabled: true,
            breath_enabled: true,
            gaze_enabled: true,
            advanced_enabled: false,
            active_clip: -1,
            active_expression: -1,
            drawer_open: false,
            drawer_tab: DrawerTab::Parameters,
            param_search: String::new(),
            param_overrides: Vec::new(),
            status_message: None,
            loading_path: None,
            cubism_core_version: 0,
            backend_label: String::new(),
            last_hit_label: None,
        }
    }
}

/// Initializes the default Cubism Core search once off the main thread during cold startup.
pub fn init_cubism_core_auto() -> u32 {
    static AUTO_INIT: std::sync::Once = std::sync::Once::new();
    AUTO_INIT.call_once(|| {
        let mut err_buf = [0u8; 128];
        unsafe {
            let _ = ffi::p2l_set_cubism_core(
                ptr::null(),
                err_buf.as_mut_ptr() as *mut c_char,
                err_buf.len(),
            );
        }
    });
    ffi::p2l_cubism_core_version()
}

impl PlayerState {
    pub fn init_cubism_core(&mut self, custom_path: Option<&Path>) -> Result<u32, String> {
        let mut err_buf = vec![0u8; 256];
        let ok = unsafe {
            match custom_path {
                Some(p) => {
                    let c = CString::new(p.to_string_lossy().as_ref())
                        .map_err(|_| "Invalid Cubism Core path".to_string())?;
                    ffi::p2l_set_cubism_core(c.as_ptr(), err_buf.as_mut_ptr() as *mut c_char, err_buf.len())
                }
                None => ffi::p2l_set_cubism_core(ptr::null(), err_buf.as_mut_ptr() as *mut c_char, err_buf.len()),
            }
        };
        let ver = ffi::p2l_cubism_core_version();
        self.cubism_core_version = ver;
        if ok && ver != 0 {
            Ok(ver)
        } else {
            let msg = c_buf_to_string(&err_buf);
            Err(if msg.is_empty() {
                i18n::tr(self.language).cubism_not_configured.to_string()
            } else {
                msg
            })
        }
    }

    pub fn install_rig(&mut self, mut rig: LoadedRig) {
        self.camera.reset();
        self.active_clip = -1;
        self.active_expression = -1;
        self.param_overrides = vec![false; rig.meta.params.len()];
        self.status_message = None;
        self.loading_path = None;

        let idle_idx = rig
            .meta
            .clips
            .iter()
            .find(|c| c.group.eq_ignore_ascii_case("idle") || c.name.to_ascii_lowercase().contains("idle"))
            .map(|c| c.index as i32);

        if let Some(idx) = idle_idx {
            unsafe { ffi::p2l_play(rig.raw_mut(), idx) };
            self.active_clip = idx;
        }

        let avail_adv = rig.meta.advanced_available;
        if avail_adv != 0 && self.advanced_enabled {
            unsafe { ffi::p2l_set_advanced(rig.raw_mut(), avail_adv) };
        }
        self.rig = Some(rig);
        self.apply_behavior_flags();
        self.apply_opacity();
    }

    pub fn apply_behavior_flags(&mut self) {
        let mut flags = 0u32;
        if self.blink_enabled {
            flags |= 1;
        }
        if self.breath_enabled {
            flags |= 2;
        }
        if self.gaze_enabled {
            flags |= 4;
        }
        if let Some(rig) = self.rig.as_mut() {
            unsafe { ffi::p2l_behaviors(rig.raw_mut(), flags) };
        }
        self.grid.apply_settings_to_resident(
            self.blink_enabled,
            self.breath_enabled,
            self.gaze_enabled,
            self.model_opacity,
        );
    }

    pub fn apply_opacity(&mut self) {
        let op = self.model_opacity.clamp(0.05, 1.0);
        if let Some(rig) = self.rig.as_mut() {
            unsafe { ffi::p2l_set_opacity(rig.raw_mut(), op) };
        }
        self.grid.apply_settings_to_resident(
            self.blink_enabled,
            self.breath_enabled,
            self.gaze_enabled,
            op,
        );
    }

    pub fn set_advanced(&mut self, enabled: bool) {
        self.advanced_enabled = enabled;
        if let Some(rig) = self.rig.as_mut() {
            let mask = if enabled { rig.meta.advanced_available } else { 0 };
            unsafe { ffi::p2l_set_advanced(rig.raw_mut(), mask) };
        }
    }

    pub fn play_clip(&mut self, index: i32) {
        self.active_clip = index;
        if let Some(rig) = self.rig.as_mut() {
            unsafe { ffi::p2l_play(rig.raw_mut(), index) };
            if index >= 0 {
                self.playing = true;
            }
        }
    }

    pub fn seek_clip(&mut self, time: f32) {
        let stages = self.update_stages_mask();
        if let Some(rig) = self.rig.as_mut() {
            unsafe {
                ffi::p2l_clip_seek(rig.raw_mut(), time.max(0.0));
                ffi::p2l_update_stages(rig.raw_mut(), 0.0, stages);
            }
        }
    }

    pub fn clip_time(&self) -> f32 {
        self.rig
            .as_ref()
            .map_or(0.0, |r| unsafe { ffi::p2l_clip_time(r.raw()) })
    }

    pub fn set_expression(&mut self, index: i32) {
        self.active_expression = index;
        if let Some(rig) = self.rig.as_mut() {
            unsafe { ffi::p2l_expression(rig.raw_mut(), index) };
        }
    }

    /// Applies a user-driven parameter change that overrides active clips, expressions, and behaviors
    /// while still feeding into downstream physics.
    pub fn set_parameter(&mut self, index: u32, value: f32) {
        if let Some(rig) = self.rig.as_mut() {
            unsafe {
                ffi::p2l_set_parameter(rig.raw_mut(), index, value);
                ffi::p2l_set_parameter_override(rig.raw_mut(), index, value, 1.0);
            }
            if let Some(slot) = self.param_overrides.get_mut(index as usize) {
                *slot = true;
            }
        }
    }

    /// Resets a single parameter to its default and releases its manual override so active clips
    /// and behaviors resume driving it.
    pub fn release_parameter(&mut self, index: u32) {
        let Some(rig) = self.rig.as_mut() else { return };
        let default_val = rig
            .meta
            .params
            .get(index as usize)
            .map_or(0.0, |p| p.default);
        unsafe {
            ffi::p2l_set_parameter(rig.raw_mut(), index, default_val);
            ffi::p2l_set_parameter_override(rig.raw_mut(), index, default_val, 0.0);
        }
        if let Some(slot) = self.param_overrides.get_mut(index as usize) {
            *slot = false;
        }
    }

    pub fn is_parameter_overridden(&self, index: u32) -> bool {
        self.param_overrides.get(index as usize).copied().unwrap_or(false)
    }

    pub fn reset_all_parameters(&mut self) {
        let Some(rig) = self.rig.as_mut() else { return };
        let defaults: Vec<(u32, f32)> = rig.meta.params.iter().map(|p| (p.index, p.default)).collect();
        for (idx, val) in defaults {
            unsafe { ffi::p2l_set_parameter(rig.raw_mut(), idx, val) };
        }
        unsafe {
            ffi::p2l_clear_parameter_overrides(rig.raw_mut());
            ffi::p2l_physics_stabilize(rig.raw_mut());
        }
        self.param_overrides.fill(false);
    }

    pub fn parameter_value(&self, index: u32) -> f32 {
        let Some(rig) = self.rig.as_ref() else { return 0.0 };
        if (index as usize) >= rig.meta.params.len() {
            return 0.0;
        }
        let ptr = unsafe { ffi::p2l_parameter_values(rig.raw() as *mut ffi::Handle) };
        if ptr.is_null() {
            return 0.0;
        }
        unsafe { *ptr.add(index as usize) }
    }

    pub fn parameter_current(&self, index: u32) -> f32 {
        let Some(rig) = self.rig.as_ref() else { return 0.0 };
        if (index as usize) >= rig.meta.params.len() {
            return 0.0;
        }
        let ptr = unsafe { ffi::p2l_parameter_current(rig.raw()) };
        if ptr.is_null() {
            return 0.0;
        }
        unsafe { *ptr.add(index as usize) }
    }

    pub fn set_look_at(&mut self, x: f32, y: f32) {
        if !self.gaze_enabled {
            return;
        }
        if let Some(rig) = self.rig.as_mut() {
            unsafe { ffi::p2l_look_at(rig.raw_mut(), x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0)) };
        }
    }

    pub fn trigger_hit_area(&mut self, area_idx: usize) {
        let Some(rig) = self.rig.as_ref() else { return };
        let Some(area) = rig.meta.hit_areas.get(area_idx) else { return };
        let label = if area.name.is_empty() {
            area.id.clone()
        } else {
            area.name.clone()
        };
        let area_key = label.to_ascii_lowercase();
        self.last_hit_label = Some((label, 1.6));

        let matched = rig
            .meta
            .clips
            .iter()
            .find(|c| {
                let g = c.group.to_ascii_lowercase();
                let n = c.name.to_ascii_lowercase();
                (area_key.contains("head") && (g.contains("head") || n.contains("head")))
                    || (area_key.contains("body") && (g.contains("body") || n.contains("body")))
                    || g.contains("tap")
            })
            .map(|c| c.index as i32);

        if let Some(clip_idx) = matched {
            self.play_clip(clip_idx);
        }
    }

    fn update_stages_mask(&self) -> u32 {
        let mut stages = ffi::STAGE_CLIPS
            | ffi::STAGE_EXPRESSIONS
            | ffi::STAGE_BEHAVIORS
            | ffi::STAGE_POSES
            | ffi::STAGE_GRAPH;
        if self.physics_enabled {
            stages |= ffi::STAGE_PHYSICS | ffi::STAGE_SIM;
        }
        stages
    }

    pub fn step(&mut self, dt: f32) -> FrameTelemetry {
        if let Some((_, ttl)) = &mut self.last_hit_label {
            *ttl -= dt;
            if *ttl <= 0.0 {
                self.last_hit_label = None;
            }
        }

        let stages = self.update_stages_mask();
        // When paused, step with dt = 0.0 while keeping STAGE_CLIPS so the paused frame stays frozen
        // and user parameter overrides still apply immediately on top of it.
        let clamped_dt = if self.playing {
            dt.clamp(0.0, 0.1) * self.playback_speed.clamp(0.05, 4.0)
        } else {
            0.0
        };
        let Some(rig) = self.rig.as_mut() else {
            return FrameTelemetry {
                settled: true,
                next_wakeup_ms: u32::MAX,
            };
        };

        unsafe { ffi::p2l_update_stages(rig.raw_mut(), clamped_dt, stages) };

        let mut settled = false;
        let mut wakeup_ms = 16u32;
        unsafe {
            ffi::p2l_frame_telemetry(
                rig.raw(),
                &mut settled,
                &mut wakeup_ms,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
        }

        let playing_idx = unsafe { ffi::p2l_clip_playing(rig.raw()) };
        if playing_idx != self.active_clip && playing_idx >= 0 {
            self.active_clip = playing_idx;
        }

        FrameTelemetry {
            settled: settled && self.last_hit_label.is_none(),
            next_wakeup_ms: wakeup_ms,
        }
    }

    pub fn set_background_mode(&mut self, mode: BackgroundMode) {
        if mode == BackgroundMode::Transparent {
            self.set_transparent_desktop(true);
        } else {
            self.pre_transparent_bg = mode;
            self.transparent_desktop = false;
            self.background = mode;
        }
    }

    pub fn set_transparent_desktop(&mut self, enabled: bool) {
        if self.transparent_desktop == enabled {
            return;
        }
        self.transparent_desktop = enabled;
        if enabled {
            if self.background != BackgroundMode::Transparent {
                self.pre_transparent_bg = self.background;
            }
            self.background = BackgroundMode::Transparent;
        } else {
            self.background = if self.pre_transparent_bg == BackgroundMode::Transparent {
                if self.dark_theme {
                    BackgroundMode::Dark
                } else {
                    BackgroundMode::Light
                }
            } else {
                self.pre_transparent_bg
            };
        }
    }

    pub fn set_dark_theme(&mut self, dark: bool) {
        self.dark_theme = dark;
        if !self.transparent_desktop {
            match self.background {
                BackgroundMode::Dark if !dark => self.background = BackgroundMode::Light,
                BackgroundMode::Light if dark => self.background = BackgroundMode::Dark,
                _ => {}
            }
        }
    }

    pub fn viewport_margin(&self) -> f32 {
        if self.transparent_desktop {
            0.03
        } else {
            0.06
        }
    }

    pub fn canvas_size(&self) -> (f32, f32) {
        self.rig
            .as_ref()
            .map_or((1000.0, 1000.0), |r| (r.meta.canvas_width, r.meta.canvas_height))
    }
}

fn c_buf_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

fn c_ptr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

fn inspect_rig_meta_light(handle: *const ffi::Handle, path: &Path) -> RigMeta {
    let mut cw = 0.0f32;
    let mut ch = 0.0f32;
    unsafe { ffi::p2l_canvas(handle, &mut cw, &mut ch) };
    if cw <= 0.0 || ch <= 0.0 {
        cw = 1000.0;
        ch = 1000.0;
    }
    let display_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Model".to_string());

    // Only locate the first idle clip (avoid allocating metadata for every param/motion/expression).
    let mut clips = Vec::new();
    let clip_count = unsafe { ffi::p2l_clip_count(handle) };
    for i in 0..clip_count {
        let group = c_ptr_to_string(unsafe { ffi::p2l_clip_group(handle, i) });
        let name = c_ptr_to_string(unsafe { ffi::p2l_clip_name(handle, i) });
        if group.eq_ignore_ascii_case("idle") || name.to_ascii_lowercase().contains("idle") {
            clips.push(ClipMeta {
                index: i,
                name,
                group,
                duration: 0.0,
                looping: true,
            });
            break;
        }
    }

    RigMeta {
        display_name,
        model_kind_label: String::new(),
        canvas_width: cw,
        canvas_height: ch,
        params: Vec::new(),
        gui_nodes: Vec::new(),
        clips,
        expressions: Vec::new(),
        hit_areas: Vec::new(),
        advanced_available: 0,
    }
}

fn inspect_rig_meta(handle: *const ffi::Handle, path: &Path) -> RigMeta {
    let mut cw = 0.0f32;
    let mut ch = 0.0f32;
    unsafe { ffi::p2l_canvas(handle, &mut cw, &mut ch) };
    if cw <= 0.0 || ch <= 0.0 {
        cw = 1000.0;
        ch = 1000.0;
    }

    let kind = unsafe { ffi::p2l_model_kind(handle) };
    let moc_ver = unsafe { ffi::p2l_moc_version(handle) };
    let model_kind_label = match kind {
        ffi::MODEL_P2LRT => "p2lrt".to_string(),
        ffi::MODEL_CUBISM => {
            if moc_ver > 0 {
                format!("moc3 v{moc_ver}")
            } else {
                "Cubism".to_string()
            }
        }
        _ => "Model".to_string(),
    };

    let display_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Model".to_string());

    let param_count = unsafe { ffi::p2l_parameter_count(handle) };
    let mut params = Vec::with_capacity(param_count as usize);
    for i in 0..param_count {
        let id = c_ptr_to_string(unsafe { ffi::p2l_parameter_id(handle, i) });
        let raw_name = c_ptr_to_string(unsafe { ffi::p2l_parameter_name(handle, i) });
        let name = if raw_name.is_empty() { id.clone() } else { raw_name };
        let (mut min, mut max, mut default) = (-1.0f32, 1.0f32, 0.0f32);
        unsafe { ffi::p2l_parameter_range(handle, i, &mut min, &mut max, &mut default) };
        let snap_count = unsafe { ffi::p2l_parameter_snaps(handle, i, ptr::null_mut(), 0) };
        let mut snaps = if snap_count > 0 && snap_count <= 32 {
            let mut buf = vec![0.0f32; snap_count as usize];
            let got = unsafe { ffi::p2l_parameter_snaps(handle, i, buf.as_mut_ptr(), snap_count) };
            buf.truncate(got as usize);
            buf
        } else {
            Vec::new()
        };
        snaps.retain(|v| v.is_finite());
        params.push(ParamMeta {
            index: i,
            id,
            name,
            min,
            max,
            default,
            snaps,
        });
    }

    let gui_count = unsafe { ffi::p2l_gui_node_count(handle) };
    let mut gui_nodes = Vec::with_capacity(gui_count as usize);
    for i in 0..gui_count {
        let mut param = -1i32;
        let mut children = 0u32;
        let mut open = true;
        if unsafe { ffi::p2l_gui_node(handle, i, &mut param, &mut children, &mut open) } {
            let name = c_ptr_to_string(unsafe { ffi::p2l_gui_node_name(handle, i) });
            gui_nodes.push(GuiNode {
                name,
                parameter: if param >= 0 { Some(param as u32) } else { None },
                children,
                open,
            });
        }
    }

    let clip_count = unsafe { ffi::p2l_clip_count(handle) };
    let mut clips = Vec::with_capacity(clip_count as usize);
    for i in 0..clip_count {
        let id = c_ptr_to_string(unsafe { ffi::p2l_clip_id(handle, i) });
        let raw_name = c_ptr_to_string(unsafe { ffi::p2l_clip_name(handle, i) });
        let name = if raw_name.is_empty() { id } else { raw_name };
        let group = c_ptr_to_string(unsafe { ffi::p2l_clip_group(handle, i) });
        let (mut duration, mut fps, mut looping, mut fade_in, mut fade_out) =
            (0.0f32, 30.0f32, false, 0.5f32, 0.5f32);
        unsafe {
            ffi::p2l_clip_info(
                handle,
                i,
                &mut duration,
                &mut fps,
                &mut looping,
                &mut fade_in,
                &mut fade_out,
            );
        }
        clips.push(ClipMeta {
            index: i,
            name,
            group,
            duration,
            looping,
        });
    }

    let expr_count = unsafe { ffi::p2l_expression_count(handle) };
    let mut expressions = Vec::with_capacity(expr_count as usize);
    for i in 0..expr_count {
        let id = c_ptr_to_string(unsafe { ffi::p2l_expression_id(handle, i) });
        let raw_name = c_ptr_to_string(unsafe { ffi::p2l_expression_name(handle, i) });
        let name = if raw_name.is_empty() { id } else { raw_name };
        expressions.push(ExprMeta { index: i, name });
    }

    let hit_count = unsafe { ffi::p2l_hit_area_count(handle) };
    let mut hit_areas = Vec::with_capacity(hit_count as usize);
    for i in 0..hit_count {
        let id = c_ptr_to_string(unsafe { ffi::p2l_hit_area_id(handle, i) });
        let name = c_ptr_to_string(unsafe { ffi::p2l_hit_area_name(handle, i) });
        hit_areas.push(HitAreaMeta { id, name });
    }

    let advanced_available = unsafe { ffi::p2l_advanced_available(handle) };

    RigMeta {
        display_name,
        model_kind_label,
        canvas_width: cw,
        canvas_height: ch,
        params,
        gui_nodes,
        clips,
        expressions,
        hit_areas,
        advanced_available,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_round_trip_and_zoom_anchor() {
        let mut cam = Camera::default();
        let (cw, ch, vw, vh, m) = (1000.0, 1200.0, 800.0, 900.0, 0.06);
        let (sx, sy) = (320.0, 410.0);
        let (cx0, cy0) = cam.screen_to_canvas(sx, sy, cw, ch, vw, vh, m);
        cam.zoom_at(1.75, sx, sy, cw, ch, vw, vh, m);
        let (cx1, cy1) = cam.screen_to_canvas(sx, sy, cw, ch, vw, vh, m);
        assert!((cx0 - cx1).abs() < 1e-3, "cx drift: {cx0} vs {cx1}");
        assert!((cy0 - cy1).abs() < 1e-3, "cy drift: {cy0} vs {cy1}");
    }

    #[test]
    fn param_key_points_and_formatting_match_editor() {
        let pm = ParamMeta {
            index: 0,
            id: "ParamAngleX".into(),
            name: "Angle X".into(),
            min: -30.0,
            max: 30.0,
            default: 0.0,
            snaps: vec![30.0, -30.0, 0.0, 0.0],
        };
        assert_eq!(pm.key_points(), vec![-30.0, 0.0, 30.0]);
        assert_eq!(format_param_value(-30.0), "-30.0");
        assert_eq!(format_param_value(0.001), "0.00");
        assert_eq!(format_param_value(1.25), "1.25");
    }
}
