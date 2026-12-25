pub mod icons;
pub mod theme;
pub mod widgets;

use crate::grid::{
    compute_anchor_scroll_y, compute_grid_metrics, ideal_grid_tex_dim, GridLoadFilter, GridSlot,
    GridSortBy, VisibleTilePlacement, KIND_BIT_MOC3, KIND_BIT_MODEL3, KIND_BIT_P2LRT,
    KIND_BIT_QDP, MAX_GRID_COLS, MIN_GRID_COLS,
};
use crate::i18n::{self, Language};
use crate::player::{
    format_bytes, format_unix_timestamp, BackgroundMode, DrawerTab, FrameRateLimit,
    GpuAdapterOption, ModelFileInfoSnapshot, PlayerState, ViewMode,
};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Margin, Order, Pos2, Rect, RichText,
    Sense, Stroke, StrokeKind, Vec2,
};
use icons::Icon;
use std::path::PathBuf;

const BOTTOM_DOCK_CLEARANCE: f32 = 42.0;
const GRID_TOP_BAR_HEIGHT: f32 = 34.0;

/// Actions requested by the UI during a frame, handled by the application shell.
#[derive(Default)]
pub struct UiActions {
    pub open_model_dialog: bool,
    pub open_folder_dialog: bool,
    pub toggle_grid_view: bool,
    pub open_grid_model: Option<PathBuf>,
    /// Open the target model in a new independent player window (default action from Grid & Info).
    pub open_in_new_window: Option<PathBuf>,
    pub open_cubism_dialog: bool,
    pub select_background: Option<BackgroundMode>,
    pub toggle_transparent_desktop: bool,
    pub toggle_always_on_top: bool,
    pub theme_changed: bool,
    pub reset_camera: bool,
    /// Open containing folder & select file in OS file manager (bridged by `app.rs` -> `security::reveal_in_file_manager`).
    pub reveal_path: Option<PathBuf>,
    /// Copy file path or model name to OS clipboard.
    pub copy_text: Option<String>,
    /// Open Independent Inspector Window focused on this model's Info tab.
    pub inspect_model: Option<PathBuf>,
    /// Reload a specific grid model tile by entry index.
    pub reload_grid_entry: Option<usize>,
    /// Reload the currently loaded single-view model.
    pub reload_current_model: bool,
    /// Outer `Some` when user selected a GPU adapter (`None` inner = Auto / High Performance).
    pub select_gpu_luid: Option<Option<u64>>,
    /// Set when user selected a render backend id (`"auto"`, `"d3d12"`, `"d3d11"`, `"metal"`, `"opengl"`, `"vulkan"`, `"software"`).
    pub select_backend_id: Option<String>,
}

fn bg_icon(mode: BackgroundMode) -> Icon {
    match mode {
        BackgroundMode::Dark => Icon::BgSolidDark,
        BackgroundMode::Light => Icon::BgSolidLight,
        BackgroundMode::Checker => Icon::BgChecker,
        BackgroundMode::Transparent => Icon::BgTransparent,
    }
}

pub fn build_ui(ctx: &egui::Context, state: &mut PlayerState) -> UiActions {
    let mut actions = UiActions::default();

    // Draw foreground chrome (bottom dock & grid top bar) first so their exact rects are known
    // on the same frame before grid hit-testing, while `Order::Foreground` keeps them painted
    // cleanly above all grid tiles.
    draw_unified_bottom_dock(ctx, state, &mut actions);

    if state.view_mode == ViewMode::Grid {
        state.single_context_menu_pos = None;
        draw_grid_top_bar(ctx, state, &mut actions);
        draw_grid_viewport(ctx, state, &mut actions);
    } else {
        state.grid_context_menu = None;
        ctx.data_mut(|d| d.remove::<Rect>(Id::new("grid_top_bar_rect")));
        state.grid.visible_placements.clear();
        state.grid.prefetch_indices.clear();

        if state.rig.is_none() && state.loading_path.is_none() {
            draw_empty_card(ctx, state, &mut actions);
        } else if let Some(ref p) = state.loading_path {
            let s = i18n::tr(state.language);
            let name = p
                .file_name()
                .map(|x| x.to_string_lossy().into_owned())
                .unwrap_or_default();
            draw_toast(ctx, state.dark_theme, &format!("{} {}...", s.loading_prefix, name));
        }

        if state.show_fps {
            draw_fps_pill(ctx, state);
        }
    }

    // Context menus float on `Order::Tooltip` above all HUD layers (dock & top bar).
    if state.view_mode == ViewMode::Grid && state.grid_context_menu.is_some() {
        draw_grid_context_menu(ctx, state, &mut actions);
    } else if state.view_mode == ViewMode::Single && state.single_context_menu_pos.is_some() {
        draw_single_context_menu(ctx, state, &mut actions);
    }

    if let Some(ref msg) = state.status_message {
        draw_toast(ctx, state.dark_theme, msg);
    } else if let Some((ref label, _)) = state.last_hit_label {
        draw_toast(ctx, state.dark_theme, label);
    }

    actions
}

/// Full-window UI for the independent OS Inspector Window (driven by `app.rs` with its own `egui::Context`).
pub fn build_inspector_ui(ctx: &egui::Context, state: &mut PlayerState) -> UiActions {
    let mut actions = UiActions::default();
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);

    let panel_frame = egui::Frame::new()
        .fill(p.panel_bg)
        .inner_margin(Margin::same(6));

    egui::CentralPanel::default()
        .frame(panel_frame)
        .show(ctx, |ui| {
            let inner_w = ui.available_width().max(220.0);

            // Top gliding 4-segment tab bar: Info | Params | Motion | Options
            let sel = match state.drawer_tab {
                DrawerTab::Info => 0,
                DrawerTab::Parameters => 1,
                DrawerTab::Motion => 2,
                DrawerTab::Settings => 3,
            };
            if let Some(next) = widgets::gliding_segmented_tabs(
                ui,
                dark,
                Id::new("inspector_tabs"),
                &[s.tab_info, s.tab_params, s.tab_motion, s.tab_options],
                sel,
            ) {
                state.drawer_tab = match next {
                    0 => DrawerTab::Info,
                    1 => DrawerTab::Parameters,
                    2 => DrawerTab::Motion,
                    _ => DrawerTab::Settings,
                };
            }

            ui.add_space(5.0);

            match state.drawer_tab {
                DrawerTab::Info => draw_info_tab(ui, state, &mut actions),
                DrawerTab::Parameters => draw_params_tab(ui, state, inner_w),
                DrawerTab::Motion => draw_motion_tab(ui, state),
                DrawerTab::Settings => draw_options_tab(ui, state, &mut actions),
            }
        });

    actions
}

/// Unified bottom-centered dock merging file, playback, timeline, view, and window actions.
///
/// Every slot keeps a constant width and constant presence across all states and languages so
/// clicking any button never causes siblings to shift or jump.
fn draw_unified_bottom_dock(ctx: &egui::Context, state: &mut PlayerState, actions: &mut UiActions) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);
    let screen_w = ctx.screen_rect().width();

    let (clips_snapshot, has_rig, model_tooltip) = match state.rig.as_ref() {
        Some(rig) => {
            let clips: Vec<(i32, String, f32)> = rig
                .meta
                .clips
                .iter()
                .map(|c| {
                    let label = if c.group.is_empty() {
                        c.name.clone()
                    } else {
                        format!("{} / {}", c.group, c.name)
                    };
                    (c.index as i32, label, c.duration)
                })
                .collect();
            let tip = format!(
                "{}\n{} ({})",
                s.open_tip, rig.meta.display_name, rig.meta.model_kind_label
            );
            (clips, true, tip)
        }
        None => (Vec::new(), false, s.open_tip.to_string()),
    };

    let has_clips = !clips_snapshot.is_empty();
    let active_idx = state.active_clip;
    let active_duration = clips_snapshot
        .iter()
        .find(|(idx, _, _)| *idx == active_idx)
        .map(|(_, _, d)| *d)
        .unwrap_or(0.0);
    let mut current_time = state.clip_time();
    let active_label = clips_snapshot
        .iter()
        .find(|(idx, _, _)| *idx == active_idx)
        .map(|(_, l, _)| l.as_str())
        .unwrap_or(s.none);

    // Responsive fixed widths determined strictly by window width (never by button clicks).
    let compact = screen_w < 640.0;
    let combo_w = if compact { 96.0 } else { 132.0 };
    let scrub_w = if compact { 76.0 } else { 116.0 };
    let time_w = 82.0;

    let lift_id = Id::new("unified_dock_lift");
    let was_hovered = ctx.data(|d| d.get_temp::<bool>(lift_id).unwrap_or(false));
    let lift_t = ctx.animate_bool_with_time(lift_id.with("t"), was_hovered, widgets::MOTION_QUICK);

    let area_resp = egui::Area::new(Id::new("unified_bottom_dock"))
        .order(Order::Foreground)
        .interactable(true)
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, 0.0))
        .show(ctx, |ui| {
            theme::floating_bar_frame_lifted(dark, lift_t).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;

                    // 1. Open Model & Batch Grid Browse (fixed 26x26 each)
                    if widgets::icon_button(ui, dark, "dock_open", Icon::FolderOpen, false, 26.0)
                        .on_hover_text(model_tooltip)
                        .clicked()
                    {
                        actions.open_model_dialog = true;
                    }

                    let grid_active = state.view_mode == ViewMode::Grid;
                    let grid_tip = if state.grid.root_dir.is_some() {
                        s.toggle_grid_tip
                    } else {
                        s.browse_folder_tip
                    };
                    let grid_resp = widgets::icon_button(ui, dark, "dock_grid", Icon::Grid, grid_active, 26.0)
                        .on_hover_text(grid_tip);
                    if grid_resp.clicked() {
                        if state.grid.root_dir.is_some() {
                            actions.toggle_grid_view = true;
                        } else {
                            actions.open_folder_dialog = true;
                        }
                    } else if grid_resp.secondary_clicked() {
                        actions.open_folder_dialog = true;
                    }

                    widgets::bar_divider(ui, dark);

                    // 2. Playback & Timeline (always present at fixed widths)
                    let play_enabled = has_clips || state.view_mode == ViewMode::Grid;
                    let play_is_running = if state.view_mode == ViewMode::Grid {
                        state.playing
                    } else {
                        state.playing && has_clips && active_idx >= 0
                    };
                    let play_icon = if play_is_running {
                        Icon::Pause
                    } else {
                        Icon::Play
                    };
                    if widgets::icon_button_ex(
                        ui,
                        dark,
                        "dock_play",
                        play_icon,
                        !state.playing && play_enabled,
                        play_enabled,
                        26.0,
                    )
                    .on_hover_text(s.play_pause_tip)
                    .clicked()
                    {
                        state.playing = !state.playing;
                    }

                    ui.add_enabled_ui(has_clips, |ui| {
                        egui::ComboBox::from_id_salt("dock_motion_combo")
                            .width(combo_w)
                            .selected_text(RichText::new(active_label).size(11.5))
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(active_idx < 0, s.none).clicked() {
                                    state.play_clip(-1);
                                }
                                for (idx, label, dur) in &clips_snapshot {
                                    let text = format!("{label} ({dur:.1}s)");
                                    if ui.selectable_label(active_idx == *idx, text).clicked() {
                                        state.play_clip(*idx);
                                    }
                                }
                            });
                    });

                    if widgets::dcc_timeline_scrubber(
                        ui,
                        dark,
                        Id::new("dock_timeline"),
                        &mut current_time,
                        active_duration,
                        scrub_w,
                    )
                    .changed()
                    {
                        state.seek_clip(current_time);
                    }

                    // Fixed-width tabular timestamp slot (never resizes)
                    let time_str = if active_duration > 0.001 {
                        format!("{current_time:05.2}/{active_duration:05.2}s")
                    } else {
                        "--.--/--.--s".to_string()
                    };
                    let (t_rect, _) = ui.allocate_exact_size(Vec2::new(time_w, 20.0), Sense::hover());
                    ui.painter().text(
                        Pos2::new(t_rect.right() - 2.0, t_rect.center().y),
                        Align2::RIGHT_CENTER,
                        time_str,
                        egui::FontId::monospace(10.5),
                        if active_duration > 0.001 {
                            p.text_muted
                        } else {
                            widgets::with_alpha(p.text_muted, 110)
                        },
                    );

                    // Fixed-width speed chip (`38px`)
                    let speeds = [0.5f32, 1.0, 1.5, 2.0];
                    let speed_label = format!("{:.1}x", state.playback_speed);
                    if widgets::fixed_mono_chip(
                        ui,
                        dark,
                        "dock_speed",
                        &speed_label,
                        (state.playback_speed - 1.0).abs() > 0.05,
                        has_rig || state.view_mode == ViewMode::Grid,
                        38.0,
                        26.0,
                    )
                    .on_hover_text(s.speed_tip)
                    .clicked()
                    {
                        let next = speeds
                            .iter()
                            .copied()
                            .find(|&sp| sp > state.playback_speed + 0.05)
                            .unwrap_or(speeds[0]);
                        state.playback_speed = next;
                    }

                    widgets::bar_divider(ui, dark);

                    // 3. View & Window controls (fixed 26x26 icon buttons with rich hover tooltips)
                    let bg_popup_id = Id::new("bg_dropdown_popup");
                    let bg_open = ui.memory(|m| m.is_popup_open(bg_popup_id));
                    let bg_tip = format!("{} ({})", s.bg_tip, state.background.label(state.language));
                    let bg_resp = widgets::icon_button(
                        ui,
                        dark,
                        "dock_bg",
                        bg_icon(state.background),
                        bg_open || state.transparent_desktop,
                        26.0,
                    )
                    .on_hover_text(bg_tip);
                    if bg_resp.clicked() {
                        ui.memory_mut(|m| m.toggle_popup(bg_popup_id));
                    }

                    egui::popup::popup_above_or_below_widget(
                        ui,
                        bg_popup_id,
                        &bg_resp,
                        egui::AboveOrBelow::Above,
                        egui::PopupCloseBehavior::CloseOnClickOutside,
                        |ui| {
                            ui.set_min_width(156.0);
                            ui.set_max_width(172.0);
                            ui.label(
                                RichText::new(s.bg_menu_header)
                                    .size(10.5)
                                    .color(p.text_muted)
                                    .strong(),
                            );
                            ui.add_space(3.0);
                            for mode in BackgroundMode::ALL {
                                let checked = state.background == mode;
                                if widgets::dcc_menu_item(
                                    ui,
                                    dark,
                                    ("bg_item", mode as u8),
                                    bg_icon(mode),
                                    mode.label(state.language),
                                    checked,
                                )
                                .clicked()
                                {
                                    actions.select_background = Some(mode);
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        },
                    );

                    if widgets::icon_button_ex(ui, dark, "dock_fit", Icon::Fit, false, has_rig, 26.0)
                        .on_hover_text(s.fit_tip)
                        .clicked()
                    {
                        actions.reset_camera = true;
                    }

                    if widgets::icon_button(
                        ui,
                        dark,
                        "dock_pin",
                        Icon::Pin(state.always_on_top),
                        state.always_on_top,
                        26.0,
                    )
                    .on_hover_text(s.topmost_tip)
                    .clicked()
                    {
                        actions.toggle_always_on_top = true;
                    }

                    widgets::bar_divider(ui, dark);

                    if widgets::icon_button(
                        ui,
                        dark,
                        "dock_panel",
                        Icon::Sliders,
                        state.drawer_open,
                        26.0,
                    )
                    .on_hover_text(s.panel_tip)
                    .clicked()
                    {
                        state.drawer_open = !state.drawer_open;
                    }
                });
            });
        });

    let dock_rect = area_resp.response.rect;
    let hovered = ctx
        .pointer_hover_pos()
        .is_some_and(|pos| dock_rect.contains(pos));
    ctx.data_mut(|d| {
        d.insert_temp(lift_id, hovered);
        d.insert_temp(Id::new("unified_bottom_dock_rect"), dock_rect);
    });
}

fn draw_empty_card(ctx: &egui::Context, state: &PlayerState, actions: &mut UiActions) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);

    egui::Area::new(Id::new("empty_welcome_card"))
        .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, -18.0))
        .show(ctx, |ui| {
            theme::panel_card_frame(dark)
                .inner_margin(Margin::symmetric(28, 22))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.set_min_width(300.0);
                        ui.label(
                            RichText::new(s.app_title)
                                .color(p.text_primary)
                                .size(15.5)
                                .strong(),
                        );
                        ui.add_space(5.0);
                        ui.label(RichText::new(s.drop_hint).color(p.text_muted).size(12.0));
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if widgets::accent_button(
                                ui,
                                dark,
                                "empty_open_btn",
                                Some(Icon::FolderOpen),
                                s.open_model,
                                134.0,
                            )
                            .clicked()
                            {
                                actions.open_model_dialog = true;
                            }
                            if widgets::bar_chip(
                                ui,
                                dark,
                                "empty_browse_btn",
                                Some(Icon::Grid),
                                s.browse_folder,
                                false,
                            )
                            .on_hover_text(s.browse_folder_tip)
                            .clicked()
                            {
                                actions.open_folder_dialog = true;
                            }
                        });
                        ui.add_space(12.0);
                        let core_text = if state.cubism_core_version != 0 {
                            let v = state.cubism_core_version;
                            format!(
                                "{} {}.{}.{}",
                                s.cubism_ready_prefix,
                                (v >> 24) & 0xff,
                                (v >> 16) & 0xff,
                                v & 0xffff
                            )
                        } else {
                            s.cubism_optional_hint.to_string()
                        };
                        ui.label(RichText::new(core_text).color(p.text_muted).size(10.5));
                    });
                });
        });
}

/// Compactly formats texture dimensions, collapsing repeated identical resolutions
/// (e.g. `[(2048, 2048), (2048, 2048)]` -> `"2× 2048×2048"`).
fn format_texture_dimensions(dims: &[(u32, u32)]) -> String {
    if dims.is_empty() {
        return String::new();
    }
    let first = dims[0];
    if dims.len() > 1 && dims.iter().all(|&d| d == first) {
        return format!("{}× {}×{}", dims.len(), first.0, first.1);
    }
    let mut parts = Vec::with_capacity(dims.len().min(4));
    for &(w, h) in dims.iter().take(4) {
        parts.push(format!("{w}×{h}"));
    }
    if dims.len() > 4 {
        parts.push(format!("+{}", dims.len() - 4));
    }
    parts.join(", ")
}

/// Builds a fallback snapshot from the currently loaded single-view rig when `inspected_file_info`
/// has not yet been populated by `app.rs`.
fn resolve_info_snapshot(state: &PlayerState) -> Option<ModelFileInfoSnapshot> {
    if let Some(snap) = state.inspected_file_info.clone() {
        return Some(snap);
    }
    let rig = state.rig.as_ref()?;
    let file_path = state.current_model_path.clone().unwrap_or_default();
    let folder_path = file_path
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default();
    let file_name = file_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| rig.meta.display_name.clone());
    Some(ModelFileInfoSnapshot {
        file_name,
        file_path,
        folder_path,
        format_label: rig.meta.model_kind_label.clone(),
        file_size_bytes: 0,
        modified_unix_secs: 0,
        folder_file_count: 0,
        folder_total_bytes: 0,
        canvas_size: Some((rig.meta.canvas_width, rig.meta.canvas_height)),
        texture_count: rig.meta.texture_count,
        texture_dimensions: rig.meta.texture_dimensions.clone(),
        mesh_count: rig.meta.mesh_count,
        param_count: rig.meta.params.len(),
        clip_count: rig.meta.clips.len(),
        expression_count: rig.meta.expressions.len(),
        hit_area_count: rig.meta.hit_areas.len(),
        moc_version: rig.meta.moc_version,
        gpu_vram_bytes: rig.meta.gpu_vram_bytes,
    })
}

fn draw_info_tab(ui: &mut egui::Ui, state: &mut PlayerState, actions: &mut UiActions) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);

    let Some(info) = resolve_info_snapshot(state) else {
        theme::section_box_frame(dark).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(14.0);
                let (ic_rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                icons::paint_icon(ui.painter(), ic_rect, Icon::Info, p.text_muted);
                ui.add_space(8.0);
                ui.label(RichText::new(s.info_no_selection).color(p.text_muted).size(11.5));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if widgets::accent_button(
                        ui,
                        dark,
                        "info_empty_open",
                        Some(Icon::FolderOpen),
                        s.open_model,
                        116.0,
                    )
                    .clicked()
                    {
                        actions.open_model_dialog = true;
                    }
                    if widgets::bar_chip(
                        ui,
                        dark,
                        "info_empty_browse",
                        Some(Icon::Grid),
                        s.browse_folder,
                        false,
                    )
                    .clicked()
                    {
                        actions.open_folder_dialog = true;
                    }
                });
                ui.add_space(10.0);
            });
        });
        return;
    };

    let has_path = !info.file_path.as_os_str().is_empty();
    let is_current_single = has_path
        && state
            .current_model_path
            .as_ref()
            .is_some_and(|cur| cur == &info.file_path);
    let inspecting_other_model = has_path && (!is_current_single || state.view_mode == ViewMode::Grid);

    let display_title = if !info.file_name.is_empty() {
        info.file_name.clone()
    } else {
        info.file_path
            .file_name()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Model".to_string())
    };

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());

            // 1. Model Overview section
            theme::section_box_frame(dark).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(s.info_section_overview)
                            .color(p.text_muted)
                            .size(11.0)
                            .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !info.format_label.is_empty() {
                            egui::Frame::new()
                                .fill(p.selection)
                                .stroke(Stroke::new(1.0_f32, p.border))
                                .corner_radius(CornerRadius::ZERO)
                                .inner_margin(Margin::symmetric(6, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&info.format_label)
                                            .monospace()
                                            .size(10.0)
                                            .color(p.selection_text),
                                    )
                                    .on_hover_text(s.info_format);
                                });
                        }
                        if inspecting_other_model && !is_current_single {
                            egui::Frame::new()
                                .fill(p.input_bg)
                                .stroke(Stroke::new(1.0_f32, p.divider))
                                .corner_radius(CornerRadius::ZERO)
                                .inner_margin(Margin::symmetric(5, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(s.info_inspecting_grid_badge)
                                            .size(9.5)
                                            .color(p.text_muted),
                                    );
                                });
                        }
                    });
                });

                ui.add_space(5.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(&display_title)
                            .size(13.0)
                            .strong()
                            .color(p.text_primary),
                    )
                    .wrap(),
                )
                .on_hover_text(s.info_model_name);
                ui.add_space(5.0);

                if info.moc_version > 0 {
                    widgets::info_kv_row(
                        ui,
                        dark,
                        s.info_moc_version,
                        &format!("v{}", info.moc_version),
                        true,
                    );
                }
                if let Some((cw, ch)) = info.canvas_size {
                    widgets::info_kv_row(
                        ui,
                        dark,
                        s.info_canvas_size,
                        &format!("{} × {} px", cw.round() as i32, ch.round() as i32),
                        true,
                    );
                }
                if info.texture_count > 0 || !info.texture_dimensions.is_empty() {
                    let count = info.texture_count.max(info.texture_dimensions.len());
                    let dims_str = format_texture_dimensions(&info.texture_dimensions);
                    let tex_val = if dims_str.is_empty() {
                        format!("{count}")
                    } else {
                        format!("{count} ({dims_str})")
                    };
                    widgets::info_kv_row(ui, dark, s.info_textures, &tex_val, true);
                }
                if info.mesh_count > 0 {
                    widgets::info_kv_row(
                        ui,
                        dark,
                        s.info_meshes,
                        &info.mesh_count.to_string(),
                        true,
                    );
                }
                if info.param_count > 0 {
                    widgets::info_kv_row(
                        ui,
                        dark,
                        s.info_params_count,
                        &info.param_count.to_string(),
                        true,
                    );
                }
                if info.clip_count > 0 {
                    widgets::info_kv_row(
                        ui,
                        dark,
                        s.info_clips_count,
                        &info.clip_count.to_string(),
                        true,
                    );
                }
                if info.expression_count > 0 {
                    widgets::info_kv_row(
                        ui,
                        dark,
                        s.info_expressions_count,
                        &info.expression_count.to_string(),
                        true,
                    );
                }
                if info.hit_area_count > 0 {
                    widgets::info_kv_row(
                        ui,
                        dark,
                        s.info_hit_areas_count,
                        &info.hit_area_count.to_string(),
                        true,
                    );
                }
                if info.gpu_vram_bytes > 0 {
                    widgets::info_kv_row(
                        ui,
                        dark,
                        s.info_vram_est,
                        &format!("~{}", format_bytes(info.gpu_vram_bytes as u64)),
                        true,
                    );
                }
            });

            ui.add_space(6.0);

            // 2. File Information section
            theme::section_box_frame(dark).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new(s.info_section_file)
                        .color(p.text_muted)
                        .size(11.0)
                        .strong(),
                );
                ui.add_space(5.0);

                if !info.file_name.is_empty() {
                    widgets::info_kv_row(ui, dark, s.info_file_name, &info.file_name, false);
                }
                if info.file_size_bytes > 0 {
                    widgets::info_kv_row(
                        ui,
                        dark,
                        s.info_file_size,
                        &format_bytes(info.file_size_bytes),
                        true,
                    );
                }
                if info.modified_unix_secs > 0 {
                    widgets::info_kv_row(
                        ui,
                        dark,
                        s.info_modified_time,
                        &format_unix_timestamp(info.modified_unix_secs),
                        true,
                    );
                }
                if info.folder_file_count > 0 {
                    let summary = format!(
                        "{} {} · {}",
                        info.folder_file_count,
                        s.info_files_unit,
                        format_bytes(info.folder_total_bytes)
                    );
                    widgets::info_kv_row(ui, dark, s.info_folder_summary, &summary, true);
                }

                if has_path {
                    let full_path_str = info.file_path.display().to_string();
                    ui.add_space(5.0);
                    ui.label(RichText::new(s.info_file_path).size(10.5).color(p.text_muted));
                    ui.add_space(2.0);
                    if widgets::info_path_box(
                        ui,
                        dark,
                        "info_copy_full_path",
                        &full_path_str,
                        s.ctx_copy_path,
                    ) {
                        actions.copy_text = Some(full_path_str);
                    }
                }

                if !info.folder_path.as_os_str().is_empty() {
                    let dir_str = info.folder_path.display().to_string();
                    ui.add_space(5.0);
                    ui.label(RichText::new(s.info_parent_dir).size(10.5).color(p.text_muted));
                    ui.add_space(2.0);
                    if widgets::info_path_box(
                        ui,
                        dark,
                        "info_copy_parent_dir",
                        &dir_str,
                        s.ctx_copy_path,
                    ) {
                        actions.copy_text = Some(dir_str);
                    }
                }
            });

            ui.add_space(6.0);

            // 3. Quick Actions section
            theme::section_box_frame(dark).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new(s.info_section_actions)
                        .color(p.text_muted)
                        .size(11.0)
                        .strong(),
                );
                ui.add_space(6.0);

                if has_path {
                    if widgets::accent_button(
                        ui,
                        dark,
                        "info_open_new_win_btn",
                        Some(Icon::NewWindow),
                        s.info_open_new_window,
                        ui.available_width().max(140.0),
                    )
                    .clicked()
                    {
                        actions.open_in_new_window = Some(info.file_path.clone());
                    }
                    ui.add_space(6.0);
                }

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                    if inspecting_other_model {
                        if widgets::bar_chip(
                            ui,
                            dark,
                            "info_open_cur_btn",
                            Some(Icon::Eye),
                            s.info_open_in_current,
                            false,
                        )
                        .clicked()
                        {
                            actions.open_grid_model = Some(info.file_path.clone());
                        }
                    }
                    if has_path {
                        if widgets::bar_chip(
                            ui,
                            dark,
                            "info_reveal_folder",
                            Some(Icon::ExternalFolder),
                            s.ctx_reveal_in_folder,
                            false,
                        )
                        .clicked()
                        {
                            actions.reveal_path = Some(info.file_path.clone());
                        }
                        if widgets::bar_chip(
                            ui,
                            dark,
                            "info_copy_path_btn",
                            Some(Icon::Copy),
                            s.ctx_copy_path,
                            false,
                        )
                        .clicked()
                        {
                            actions.copy_text = Some(info.file_path.to_string_lossy().into_owned());
                        }
                    }
                    if widgets::bar_chip(
                        ui,
                        dark,
                        "info_copy_name_btn",
                        Some(Icon::Copy),
                        s.ctx_copy_name,
                        false,
                    )
                    .clicked()
                    {
                        actions.copy_text = Some(display_title.clone());
                    }
                    if is_current_single {
                        if widgets::bar_chip(
                            ui,
                            dark,
                            "info_reload_cur_btn",
                            Some(Icon::Reload),
                            s.ctx_reload_model,
                            false,
                        )
                        .clicked()
                        {
                            actions.reload_current_model = true;
                        }
                    }
                });
            });
        });
}

/// Clamps a context menu anchor position inside `screen` so the popup never overflows off-screen.
fn clamp_menu_pos(anchor: [f32; 2], menu_size: Vec2, screen: Rect) -> Pos2 {
    let pad = 6.0;
    let max_x = (screen.right() - menu_size.x - pad).max(screen.left() + pad);
    let max_y = (screen.bottom() - menu_size.y - pad).max(screen.top() + pad);
    Pos2::new(
        anchor[0].clamp(screen.left() + pad, max_x),
        anchor[1].clamp(screen.top() + pad, max_y),
    )
}

/// Returns true if the user pressed Escape or clicked outside `menu_rect` to dismiss the menu.
fn should_dismiss_context_menu(ctx: &egui::Context, menu_rect: Rect) -> bool {
    ctx.input(|i| {
        if i.key_pressed(egui::Key::Escape) {
            return true;
        }
        let pressed_any = i.pointer.primary_pressed()
            || i.pointer.secondary_pressed()
            || i.pointer.button_pressed(egui::PointerButton::Middle);
        if pressed_any {
            if let Some(pos) = i.pointer.interact_pos().or_else(|| i.pointer.hover_pos()) {
                return !menu_rect.contains(pos);
            }
            return true;
        }
        false
    })
}

fn draw_grid_context_menu(ctx: &egui::Context, state: &mut PlayerState, actions: &mut UiActions) {
    let Some((entry_idx, anchor)) = state.grid_context_menu else {
        return;
    };
    let Some(entry) = state.grid.entries.get(entry_idx).cloned() else {
        state.grid_context_menu = None;
        return;
    };

    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);
    let screen = ctx.screen_rect();

    let menu_id = Id::new("grid_tile_context_menu");
    let last_size = ctx.data(|d| {
        d.get_temp::<Vec2>(menu_id.with("sz"))
            .unwrap_or(Vec2::new(220.0, 232.0))
    });
    let pos = clamp_menu_pos(anchor, last_size, screen);

    let mut close_menu = false;
    let area_resp = egui::Area::new(menu_id)
        .order(Order::Tooltip)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            theme::panel_card_frame(dark)
                .inner_margin(Margin::same(5))
                .show(ui, |ui| {
                    ui.set_min_width(214.0);
                    ui.set_max_width(250.0);

                    // Subtle model header inside menu
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        let title = elide_label(&entry.display_name, 152.0, 10.5);
                        ui.label(
                            RichText::new(title.as_ref())
                                .size(10.5)
                                .strong()
                                .color(p.text_muted),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(entry.kind.badge())
                                    .monospace()
                                    .size(9.5)
                                    .color(p.text_muted),
                            );
                        });
                    });
                    widgets::dcc_menu_separator(ui, dark);

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "gctx_open_new_win",
                        Some(Icon::NewWindow),
                        s.ctx_open_new_window,
                        "",
                        false,
                        true,
                    )
                    .clicked()
                    {
                        actions.open_in_new_window = Some(entry.path.clone());
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "gctx_open_cur",
                        Some(Icon::Eye),
                        s.ctx_open_in_current,
                        "",
                        false,
                        true,
                    )
                    .clicked()
                    {
                        actions.open_grid_model = Some(entry.path.clone());
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "gctx_info",
                        Some(Icon::Info),
                        s.ctx_show_details,
                        "",
                        false,
                        true,
                    )
                    .clicked()
                    {
                        state.drawer_tab = DrawerTab::Info;
                        state.drawer_open = true;
                        state.inspected_model_path = Some(entry.path.clone());
                        actions.inspect_model = Some(entry.path.clone());
                        close_menu = true;
                    }

                    widgets::dcc_menu_separator(ui, dark);

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "gctx_reveal",
                        Some(Icon::ExternalFolder),
                        s.ctx_reveal_in_folder,
                        "",
                        false,
                        true,
                    )
                    .clicked()
                    {
                        actions.reveal_path = Some(entry.path.clone());
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "gctx_copy_path",
                        Some(Icon::Copy),
                        s.ctx_copy_path,
                        "",
                        false,
                        true,
                    )
                    .clicked()
                    {
                        actions.copy_text = Some(entry.path.to_string_lossy().into_owned());
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "gctx_copy_name",
                        Some(Icon::Copy),
                        s.ctx_copy_name,
                        "",
                        false,
                        true,
                    )
                    .clicked()
                    {
                        actions.copy_text = Some(entry.display_name.clone());
                        close_menu = true;
                    }

                    widgets::dcc_menu_separator(ui, dark);

                    if !entry.top_folder.is_empty() {
                        let already_filtered = state.grid.folder_filter.as_deref()
                            == Some(entry.top_folder.as_str());
                        if widgets::dcc_context_menu_item(
                            ui,
                            dark,
                            "gctx_filter_folder",
                            Some(Icon::Filter),
                            s.ctx_filter_this_folder,
                            "",
                            already_filtered,
                            true,
                        )
                        .on_hover_text(&entry.top_folder)
                        .clicked()
                        {
                            state
                                .grid
                                .set_folder_filter(Some(entry.top_folder.clone()));
                            close_menu = true;
                        }
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "gctx_reload",
                        Some(Icon::Reload),
                        s.ctx_reload_model,
                        "",
                        false,
                        true,
                    )
                    .clicked()
                    {
                        actions.reload_grid_entry = Some(entry_idx);
                        close_menu = true;
                    }
                });
        });

    let rect = area_resp.response.rect;
    ctx.data_mut(|d| d.insert_temp(menu_id.with("sz"), rect.size()));
    if close_menu {
        state.grid_context_menu = None;
    } else if should_dismiss_context_menu(ctx, rect) {
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.data_mut(|d| d.insert_temp(Id::new("grid_ctx_suppress_click"), true));
        }
        state.grid_context_menu = None;
    }
}

fn draw_single_context_menu(ctx: &egui::Context, state: &mut PlayerState, actions: &mut UiActions) {
    let Some(anchor) = state.single_context_menu_pos else {
        return;
    };

    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);
    let screen = ctx.screen_rect();

    let has_rig = state.rig.is_some();
    let has_path = state.current_model_path.is_some();
    let has_grid_dir = state.grid.root_dir.is_some();

    let menu_id = Id::new("single_canvas_context_menu");
    let last_size = ctx.data(|d| {
        d.get_temp::<Vec2>(menu_id.with("sz"))
            .unwrap_or(Vec2::new(236.0, 420.0))
    });
    let pos = clamp_menu_pos(anchor, last_size, screen);

    let mut close_menu = false;
    let area_resp = egui::Area::new(menu_id)
        .order(Order::Tooltip)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            theme::panel_card_frame(dark)
                .inner_margin(Margin::same(5))
                .show(ui, |ui| {
                    ui.set_min_width(226.0);
                    ui.set_max_width(256.0);

                    // Model file & inspector actions
                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_reveal",
                        Some(Icon::ExternalFolder),
                        s.ctx_reveal_in_folder,
                        "",
                        false,
                        has_path,
                    )
                    .clicked()
                    {
                        actions.reveal_path = state.current_model_path.clone();
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_copy_path",
                        Some(Icon::Copy),
                        s.ctx_copy_path,
                        "",
                        false,
                        has_path,
                    )
                    .clicked()
                    {
                        if let Some(ref mp) = state.current_model_path {
                            actions.copy_text = Some(mp.to_string_lossy().into_owned());
                        }
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_inspector",
                        Some(Icon::Info),
                        s.ctx_details_window,
                        "Tab",
                        state.drawer_open,
                        true,
                    )
                    .clicked()
                    {
                        state.drawer_open = !state.drawer_open;
                        if state.drawer_open {
                            if let Some(ref mp) = state.current_model_path {
                                state.drawer_tab = DrawerTab::Info;
                                state.inspected_model_path = Some(mp.clone());
                                actions.inspect_model = Some(mp.clone());
                            }
                        }
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_reload",
                        Some(Icon::Reload),
                        s.ctx_reload_model,
                        "",
                        false,
                        has_path,
                    )
                    .clicked()
                    {
                        actions.reload_current_model = true;
                        close_menu = true;
                    }

                    widgets::dcc_menu_separator(ui, dark);

                    // Open / browse / view switch
                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_open_model",
                        Some(Icon::FolderOpen),
                        s.open_model,
                        "O",
                        false,
                        true,
                    )
                    .clicked()
                    {
                        actions.open_model_dialog = true;
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_browse_folder",
                        Some(Icon::Grid),
                        s.browse_folder,
                        "B",
                        false,
                        true,
                    )
                    .clicked()
                    {
                        actions.open_folder_dialog = true;
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_toggle_grid",
                        Some(Icon::Grid),
                        s.ctx_toggle_grid,
                        "G",
                        false,
                        has_grid_dir,
                    )
                    .clicked()
                    {
                        actions.toggle_grid_view = true;
                        close_menu = true;
                    }

                    widgets::dcc_menu_separator(ui, dark);

                    // Playback & viewport reset
                    let play_label = if state.playing { s.ctx_pause } else { s.ctx_play };
                    let play_ic = if state.playing { Icon::Pause } else { Icon::Play };
                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_play_pause",
                        Some(play_ic),
                        play_label,
                        "Space",
                        false,
                        has_rig,
                    )
                    .clicked()
                    {
                        state.playing = !state.playing;
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_reset_view",
                        Some(Icon::Fit),
                        s.ctx_reset_view,
                        "R",
                        false,
                        has_rig,
                    )
                    .clicked()
                    {
                        actions.reset_camera = true;
                        close_menu = true;
                    }

                    widgets::dcc_menu_separator(ui, dark);

                    // Background mode inline items
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(s.ctx_background)
                                .size(10.0)
                                .color(p.text_muted)
                                .strong(),
                        );
                    });
                    for mode in BackgroundMode::ALL {
                        let checked = state.background == mode;
                        let sc = if mode == BackgroundMode::Transparent {
                            "D"
                        } else {
                            ""
                        };
                        if widgets::dcc_context_menu_item(
                            ui,
                            dark,
                            ("sctx_bg", mode as u8),
                            Some(bg_icon(mode)),
                            mode.label(state.language),
                            sc,
                            checked,
                            true,
                        )
                        .clicked()
                        {
                            actions.select_background = Some(mode);
                            close_menu = true;
                        }
                    }

                    widgets::dcc_menu_separator(ui, dark);

                    // Window & HUD toggles
                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_topmost",
                        Some(Icon::Pin(state.always_on_top)),
                        s.ctx_topmost,
                        "T",
                        state.always_on_top,
                        true,
                    )
                    .clicked()
                    {
                        actions.toggle_always_on_top = true;
                        close_menu = true;
                    }

                    if widgets::dcc_context_menu_item(
                        ui,
                        dark,
                        "sctx_fps",
                        Some(Icon::Eye),
                        s.ctx_show_fps,
                        "F",
                        state.show_fps,
                        true,
                    )
                    .clicked()
                    {
                        state.show_fps = !state.show_fps;
                        close_menu = true;
                    }
                });
        });

    let rect = area_resp.response.rect;
    ctx.data_mut(|d| d.insert_temp(menu_id.with("sz"), rect.size()));
    if close_menu || should_dismiss_context_menu(ctx, rect) {
        state.single_context_menu_pos = None;
    }
}

fn draw_params_tab(ui: &mut egui::Ui, state: &mut PlayerState, inner_w: f32) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);

    if state.rig.is_none() {
        ui.add_space(12.0);
        ui.label(RichText::new(s.no_model).color(p.text_muted));
        return;
    }

    // Search + Reset All row (pixel-aligned, zero layout shift)
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let search_w = (inner_w - 30.0).max(120.0);
        widgets::dcc_search_box(
            ui,
            dark,
            &mut state.param_search,
            s.search_params,
            s.clear_search_tip,
            search_w,
        );
        if widgets::icon_button(ui, dark, "params_reset_all", Icon::Reset, false, 24.0)
            .on_hover_text(s.reset_all_tip)
            .clicked()
        {
            state.reset_all_parameters();
        }
    });
    ui.add_space(6.0);

    let filter = state.param_search.trim().to_ascii_lowercase();
    let (params, gui_nodes) = {
        let rig = state.rig.as_ref().unwrap();
        (rig.meta.params.clone(), rig.meta.gui_nodes.clone())
    };

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if !filter.is_empty() || gui_nodes.is_empty() {
                for pm in &params {
                    if !filter.is_empty()
                        && !pm.name.to_ascii_lowercase().contains(&filter)
                        && !pm.id.to_ascii_lowercase().contains(&filter)
                    {
                        continue;
                    }
                    draw_param_row(ui, state, pm);
                }
            } else {
                let mut cursor = 0usize;
                while cursor < gui_nodes.len() {
                    draw_gui_subtree(ui, state, &params, &gui_nodes, &mut cursor);
                }
            }
        });
}

fn draw_gui_subtree(
    ui: &mut egui::Ui,
    state: &mut PlayerState,
    params: &[crate::player::ParamMeta],
    nodes: &[crate::player::GuiNode],
    cursor: &mut usize,
) {
    if *cursor >= nodes.len() {
        return;
    }
    let idx = *cursor;
    let node = &nodes[idx];
    *cursor += 1;

    if let Some(p_idx) = node.parameter {
        if let Some(pm) = params.get(p_idx as usize) {
            draw_param_row(ui, state, pm);
        }
    } else {
        let s = i18n::tr(state.language);
        let dark = state.dark_theme;
        let child_count = node.children as usize;
        let end_of_group = compute_subtree_end(nodes, idx);
        let group_title = if node.name.is_empty() {
            s.group_default
        } else {
            &node.name
        };

        let grp_id = ui.make_persistent_id(("param_grp", idx));
        let mut is_open = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(grp_id).unwrap_or(node.open));
        let open_t = widgets::dcc_group_header(ui, dark, grp_id, group_title, Some(child_count), &mut is_open);
        ui.ctx().data_mut(|d| d.insert_temp(grp_id, is_open));

        if open_t > 0.05 {
            ui.indent(grp_id.with("body"), |ui| {
                ui.add_space(2.0);
                let mut child_cursor = idx + 1;
                for _ in 0..child_count {
                    if child_cursor >= end_of_group {
                        break;
                    }
                    draw_gui_subtree(ui, state, params, nodes, &mut child_cursor);
                }
                ui.add_space(3.0);
            });
        }
        *cursor = end_of_group;
    }
}

fn compute_subtree_end(nodes: &[crate::player::GuiNode], idx: usize) -> usize {
    let mut cur = idx + 1;
    let count = nodes.get(idx).map_or(0, |n| n.children as usize);
    for _ in 0..count {
        if cur >= nodes.len() {
            break;
        }
        cur = compute_subtree_end(nodes, cur);
    }
    cur
}

fn draw_param_row(ui: &mut egui::Ui, state: &mut PlayerState, pm: &crate::player::ParamMeta) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);
    let mut val = state.parameter_value(pm.index);
    let cur = state.parameter_current(pm.index);
    let overridden = state.is_parameter_overridden(pm.index);
    let key_points = pm.key_points();
    let shown_val = if overridden { val } else { cur };

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.horizontal(|ui| {
            let label_w = (ui.available_width() - 50.0).max(60.0);
            let lbl = ui
                .allocate_ui_with_layout(
                    Vec2::new(label_w, 16.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&pm.name)
                                    .size(11.5)
                                    .color(if overridden { p.selection_text } else { p.text_primary }),
                            )
                            .truncate()
                            .sense(Sense::click()),
                        )
                    },
                )
                .inner;
            if lbl.double_clicked() {
                state.release_parameter(pm.index);
                val = pm.default;
            }
            lbl.context_menu(|ui| {
                for &kv in &key_points {
                    let text = crate::player::format_param_value(kv);
                    let at_pt = (shown_val - kv).abs() <= ((pm.max - pm.min).abs() * 0.005).max(1e-4);
                    if ui.selectable_label(at_pt, text).clicked() {
                        state.set_parameter(pm.index, kv);
                        ui.close_menu();
                    }
                }
                ui.separator();
                if ui.button(s.release_override).clicked() {
                    state.release_parameter(pm.index);
                    ui.close_menu();
                }
            });
            lbl.on_hover_text(format!(
                "{}\n{} · {}",
                pm.id, s.double_click_reset_tip, s.right_click_key_tip
            ));

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let formatted = crate::player::format_param_value(shown_val);
                widgets::paint_value_pill(ui, p, &formatted, overridden);
            });
        });

        let slider_act = widgets::dcc_param_slider(
            ui,
            dark,
            Id::new(("param_slider", pm.index)),
            &mut val,
            cur,
            overridden,
            pm.min,
            pm.max,
            pm.default,
            &key_points,
        );
        if slider_act.reset_requested {
            state.release_parameter(pm.index);
        } else if slider_act.value_changed {
            state.set_parameter(pm.index, val);
        }
        let _ = slider_act.response;
    });
    ui.add_space(4.0);
}

fn draw_motion_tab(ui: &mut egui::Ui, state: &mut PlayerState) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);

    let Some(rig) = state.rig.as_ref() else {
        ui.add_space(12.0);
        ui.label(RichText::new(s.no_model).color(p.text_muted));
        return;
    };

    let expressions = rig.meta.expressions.clone();
    let clips = rig.meta.clips.clone();

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if !expressions.is_empty() {
                theme::section_box_frame(dark).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        RichText::new(s.expressions)
                            .color(p.text_muted)
                            .size(11.0)
                            .strong(),
                    );
                    ui.add_space(5.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                        if widgets::bar_chip(ui, dark, "expr_default", None, s.default_expr, state.active_expression < 0)
                            .clicked()
                        {
                            state.set_expression(-1);
                        }
                        for expr in &expressions {
                            let active = state.active_expression == expr.index as i32;
                            if widgets::bar_chip(
                                ui,
                                dark,
                                &format!("expr_{}", expr.index),
                                None,
                                &expr.name,
                                active,
                            )
                            .clicked()
                            {
                                state.set_expression(if active { -1 } else { expr.index as i32 });
                            }
                        }
                    });
                });
                ui.add_space(6.0);
            }

            theme::section_box_frame(dark).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new(s.motion_clips)
                        .color(p.text_muted)
                        .size(11.0)
                        .strong(),
                );
                ui.add_space(4.0);

                if clips.is_empty() {
                    ui.label(RichText::new(s.no_clips).color(p.text_muted).size(11.5));
                } else {
                    if widgets::dcc_list_row(ui, dark, "clip_none", s.stop_rest_pose, "", state.active_clip < 0)
                        .clicked()
                    {
                        state.play_clip(-1);
                    }
                    for clip in &clips {
                        let active = state.active_clip == clip.index as i32;
                        let title = if clip.group.is_empty() {
                            clip.name.clone()
                        } else {
                            format!("[{}] {}", clip.group, clip.name)
                        };
                        let meta_str = if clip.looping {
                            format!("{:.1}s · {}", clip.duration, s.loop_tag)
                        } else {
                            format!("{:.1}s", clip.duration)
                        };
                        if widgets::dcc_list_row(ui, dark, ("clip", clip.index), &title, &meta_str, active)
                            .clicked()
                        {
                            state.play_clip(clip.index as i32);
                        }
                    }
                }
            });
        });
}

fn format_gpu_option_label(gpu: &GpuAdapterOption) -> String {
    let base = if gpu.vram_mb >= 1024 {
        format!("{} ({:.1} GB)", gpu.name, gpu.vram_mb as f64 / 1024.0)
    } else if gpu.vram_mb > 0 {
        format!("{} ({} MB)", gpu.name, gpu.vram_mb)
    } else {
        gpu.name.clone()
    };
    if gpu.is_software && !gpu.name.to_ascii_lowercase().contains("software") {
        format!("{base} [SW]")
    } else {
        base
    }
}

fn platform_backend_choices(s: &i18n::Strings) -> Vec<(&'static str, &'static str)> {
    #[cfg(target_os = "windows")]
    {
        vec![
            ("auto", s.backend_auto),
            ("d3d12", "Direct3D 12"),
            ("d3d11", "Direct3D 11"),
            ("vulkan", "Vulkan"),
            ("software", s.backend_software),
        ]
    }
    #[cfg(target_os = "macos")]
    {
        vec![
            ("auto", s.backend_auto),
            ("metal", "Metal"),
            ("software", s.backend_software),
        ]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        vec![
            ("auto", s.backend_auto),
            ("opengl", "OpenGL"),
            ("vulkan", "Vulkan"),
            ("software", s.backend_software),
        ]
    }
}

fn draw_options_tab(ui: &mut egui::Ui, state: &mut PlayerState, actions: &mut UiActions) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Simulation section
            theme::section_box_frame(dark).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(s.section_simulation).color(p.text_muted).size(11.0).strong());
                ui.add_space(3.0);

                widgets::dcc_toggle_row(ui, dark, "opt_phys", s.physics, &mut state.physics_enabled);
                let mut behavior_changed = false;
                behavior_changed |= widgets::dcc_toggle_row(ui, dark, "opt_blink", s.auto_blink, &mut state.blink_enabled);
                behavior_changed |= widgets::dcc_toggle_row(ui, dark, "opt_breath", s.breathing, &mut state.breath_enabled);
                behavior_changed |= widgets::dcc_toggle_row(ui, dark, "opt_gaze", s.cursor_gaze, &mut state.gaze_enabled);
                if behavior_changed {
                    state.apply_behavior_flags();
                }

                if state.rig.as_ref().is_some_and(|r| r.meta.advanced_available != 0) {
                    let mut adv = state.advanced_enabled;
                    if widgets::dcc_toggle_row(ui, dark, "opt_adv", s.advanced_sim, &mut adv) {
                        state.set_advanced(adv);
                    }
                }

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(s.opacity).color(p.text_primary).size(11.5));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let pct = (state.model_opacity * 100.0).round() as i32;
                        widgets::paint_value_pill(ui, p, &format!("{pct}%"), state.model_opacity < 0.99);
                    });
                });
                let mut op = state.model_opacity;
                let live_op = op;
                let op_act = widgets::dcc_param_slider(
                    ui,
                    dark,
                    Id::new("opt_opacity_slider"),
                    &mut op,
                    live_op,
                    true,
                    0.1,
                    1.0,
                    1.0,
                    &[0.1, 0.5, 1.0],
                );
                if op_act.reset_requested || op_act.value_changed {
                    state.model_opacity = op;
                    state.apply_opacity();
                }
            });

            ui.add_space(6.0);

            // Appearance & Language section
            theme::section_box_frame(dark).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(s.section_appearance).color(p.text_muted).size(11.0).strong());
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new(s.theme_label).color(p.text_primary).size(11.5));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::bar_chip(ui, dark, "theme_light", Some(Icon::Sun), s.theme_light, !state.dark_theme)
                            .clicked()
                            && state.dark_theme
                        {
                            state.set_dark_theme(false);
                            actions.theme_changed = true;
                        }
                        if widgets::bar_chip(ui, dark, "theme_dark", Some(Icon::Moon), s.theme_dark, state.dark_theme)
                            .clicked()
                            && !state.dark_theme
                        {
                            state.set_dark_theme(true);
                            actions.theme_changed = true;
                        }
                    });
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(s.language_label).color(p.text_primary).size(11.5));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::ComboBox::from_id_salt("lang_combo")
                            .width(128.0)
                            .selected_text(state.language.native_name())
                            .show_ui(ui, |ui| {
                                for lang in Language::ALL {
                                    if ui
                                        .selectable_label(state.language == lang, lang.native_name())
                                        .clicked()
                                    {
                                        state.language = lang;
                                    }
                                }
                            });
                    });
                });
                ui.add_space(4.0);
                widgets::dcc_toggle_row(ui, dark, "opt_fps", s.show_fps_opt, &mut state.show_fps);
            });

            ui.add_space(6.0);

            // Transparent Desktop & Window section
            theme::section_box_frame(dark).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(s.section_window).color(p.text_muted).size(11.0).strong());
                ui.add_space(3.0);

                let mut trans = state.transparent_desktop;
                if widgets::dcc_toggle_row(ui, dark, "opt_trans", s.transparent_window_opt, &mut trans) {
                    actions.toggle_transparent_desktop = true;
                }
                let mut top = state.always_on_top;
                if widgets::dcc_toggle_row(ui, dark, "opt_top", s.topmost_opt, &mut top) {
                    actions.toggle_always_on_top = true;
                }
                ui.add_space(3.0);
                ui.label(RichText::new(s.drag_hint_transparent).size(10.5).color(p.text_muted));
            });

            ui.add_space(6.0);

            // Graphics & Runtime section
            theme::section_box_frame(dark).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(s.section_runtime).color(p.text_muted).size(11.0).strong());
                ui.add_space(5.0);

                // Graphics Adapter (GPU) selector
                ui.label(RichText::new(s.gpu_adapter_label).color(p.text_primary).size(11.0));
                ui.add_space(2.0);
                let combo_w = (ui.available_width() - 4.0).max(160.0);
                let selected_gpu_text = match state.selected_gpu_luid {
                    None => s.gpu_auto_high_perf.to_string(),
                    Some(luid) => state
                        .available_gpus
                        .iter()
                        .find(|g| g.luid == luid)
                        .map(format_gpu_option_label)
                        .unwrap_or_else(|| format!("GPU 0x{luid:X}")),
                };
                let gpus_snapshot = state.available_gpus.clone();
                let mut next_gpu_luid = state.selected_gpu_luid;
                egui::ComboBox::from_id_salt("opt_gpu_adapter_combo")
                    .width(combo_w)
                    .selected_text(RichText::new(selected_gpu_text).size(11.0))
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(next_gpu_luid.is_none(), s.gpu_auto_high_perf)
                            .clicked()
                        {
                            next_gpu_luid = None;
                        }
                        for gpu in &gpus_snapshot {
                            let lbl = format_gpu_option_label(gpu);
                            if ui
                                .selectable_label(next_gpu_luid == Some(gpu.luid), lbl)
                                .clicked()
                            {
                                next_gpu_luid = Some(gpu.luid);
                            }
                        }
                    });
                if next_gpu_luid != state.selected_gpu_luid {
                    state.selected_gpu_luid = next_gpu_luid;
                    actions.select_gpu_luid = Some(next_gpu_luid);
                }

                ui.add_space(6.0);

                // Render Backend selector
                ui.label(RichText::new(s.render_backend_label).color(p.text_primary).size(11.0));
                ui.add_space(2.0);
                let backend_choices = platform_backend_choices(s);
                let current_backend_label = backend_choices
                    .iter()
                    .find(|(id, _)| id.eq_ignore_ascii_case(&state.selected_backend_id))
                    .map(|(_, lbl)| *lbl)
                    .unwrap_or(s.backend_auto);
                let mut next_backend: Option<String> = None;
                egui::ComboBox::from_id_salt("opt_render_backend_combo")
                    .width(combo_w)
                    .selected_text(RichText::new(current_backend_label).size(11.0))
                    .show_ui(ui, |ui| {
                        for &(id, lbl) in &backend_choices {
                            let active = state.selected_backend_id.eq_ignore_ascii_case(id);
                            if ui.selectable_label(active, lbl).clicked() && !active {
                                next_backend = Some(id.to_string());
                            }
                        }
                    });
                if let Some(nb) = next_backend {
                    state.selected_backend_id = nb.clone();
                    actions.select_backend_id = Some(nb);
                }

                ui.add_space(6.0);

                // Frame Rate / VSync selector
                ui.label(RichText::new(s.fps_limit_label).color(p.text_primary).size(11.0));
                ui.add_space(2.0);
                egui::ComboBox::from_id_salt("opt_fps_limit_combo")
                    .width(combo_w)
                    .selected_text(
                        RichText::new(state.frame_rate_limit.label(state.language)).size(11.0),
                    )
                    .show_ui(ui, |ui| {
                        for mode in FrameRateLimit::ALL {
                            let active = state.frame_rate_limit == mode;
                            if ui
                                .selectable_label(active, mode.label(state.language))
                                .clicked()
                            {
                                state.frame_rate_limit = mode;
                            }
                        }
                    });

                if !state.backend_label.is_empty() {
                    ui.add_space(5.0);
                    egui::Frame::new()
                        .fill(p.input_bg)
                        .stroke(Stroke::new(1.0_f32, p.divider))
                        .corner_radius(CornerRadius::ZERO)
                        .inner_margin(Margin::symmetric(6, 3))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(s.active_renderer_label)
                                        .size(10.0)
                                        .color(p.text_muted),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&state.backend_label)
                                            .monospace()
                                            .size(10.0)
                                            .color(p.highlight),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                if let Some(rig) = state.rig.as_ref() {
                    ui.label(
                        RichText::new(format!("{} · {}", rig.meta.display_name, rig.meta.model_kind_label))
                            .size(11.0)
                            .color(p.text_primary),
                    );
                }
                let core_str = if state.cubism_core_version != 0 {
                    let v = state.cubism_core_version;
                    format!(
                        "{} {}.{}.{}",
                        s.cubism_ready_prefix,
                        (v >> 24) & 0xff,
                        (v >> 16) & 0xff,
                        v & 0xffff
                    )
                } else {
                    s.cubism_not_configured.to_string()
                };
                ui.label(RichText::new(core_str).size(10.5).color(p.text_muted));
                ui.add_space(4.0);
                if widgets::bar_chip(ui, dark, "opt_locate_core", Some(Icon::FolderOpen), s.locate_cubism, false)
                    .clicked()
                {
                    actions.open_cubism_dialog = true;
                }
            });

            ui.add_space(6.0);

            // Shortcuts section (clean two-column alignment)
            theme::section_box_frame(dark).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(s.section_shortcuts).color(p.text_muted).size(11.0).strong());
                ui.add_space(3.0);
                for (k, d) in [
                    ("O", s.sc_open),
                    ("B", s.sc_browse_folder),
                    ("G", s.sc_toggle_grid),
                    ("F", s.sc_fps),
                    ("Space", s.sc_play),
                    ("Tab", s.sc_panel),
                    ("D", s.sc_transparent),
                    ("T", s.sc_topmost),
                    ("R", s.sc_reset),
                    ("Esc", s.sc_esc),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(d).size(11.0).color(p.text_muted));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            egui::Frame::new()
                                .fill(p.input_bg)
                                .stroke(egui::Stroke::new(1.0_f32, p.divider))
                                .corner_radius(CornerRadius::ZERO)
                                .inner_margin(Margin::symmetric(5, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(k)
                                            .monospace()
                                            .size(10.0)
                                            .color(p.selection_text),
                                    );
                                });
                        });
                    });
                }
            });
        });
}

fn draw_toast(ctx: &egui::Context, dark: bool, text: &str) {
    let p = theme::palette(dark);
    egui::Area::new(Id::new("status_toast"))
        .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 12.0))
        .interactable(false)
        .show(ctx, |ui| {
            theme::floating_bar_frame(dark).show(ui, |ui| {
                ui.label(RichText::new(text).color(p.text_primary).size(11.5));
            });
        });
}

fn fps_badge_text_and_color(state: &PlayerState) -> (String, Color32) {
    let p = theme::palette(state.dark_theme);
    if state.fps.is_idle() {
        ("IDLE".to_string(), p.text_muted)
    } else {
        let fps = state.fps.fps().round() as u32;
        let color = if fps >= 50 {
            p.highlight
        } else if fps >= 30 {
            p.text_primary
        } else {
            Color32::from_rgb(0xE8, 0xA8, 0x4B)
        };
        (format!("{fps:>3} FPS"), color)
    }
}

fn draw_fps_pill(ctx: &egui::Context, state: &PlayerState) {
    let (text, color) = fps_badge_text_and_color(state);
    egui::Area::new(Id::new("fps_hud_pill"))
        .anchor(Align2::LEFT_TOP, Vec2::new(0.0, 0.0))
        .interactable(false)
        .show(ctx, |ui| {
            theme::floating_bar_frame(state.dark_theme)
                .inner_margin(Margin::symmetric(7, 3))
                .show(ui, |ui| {
                    ui.label(RichText::new(text).monospace().size(11.0).color(color));
                });
        });
}

fn sort_by_label(sort: GridSortBy, s: &i18n::Strings) -> &'static str {
    match sort {
        GridSortBy::Name => s.grid_sort_name,
        GridSortBy::Path => s.grid_sort_path,
        GridSortBy::Kind => s.grid_sort_kind,
        GridSortBy::Modified => s.grid_sort_modified,
        GridSortBy::Size => s.grid_sort_size,
    }
}

fn load_filter_label(lf: GridLoadFilter, s: &i18n::Strings) -> &'static str {
    match lf {
        GridLoadFilter::All => s.grid_status_all,
        GridLoadFilter::LoadedOnly => s.grid_status_loaded,
        GridLoadFilter::FailedOnly => s.grid_status_failed,
    }
}

fn draw_grid_top_bar(ctx: &egui::Context, state: &mut PlayerState, actions: &mut UiActions) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);
    let screen = ctx.screen_rect();
    let bar_w = screen.width().max(260.0);

    let bar_frame = egui::Frame::new()
        .fill(widgets::with_alpha(p.panel_bg, if dark { 244 } else { 248 }))
        .stroke(Stroke::new(1.0_f32, p.divider))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(8, 4));

    let area_resp = egui::Area::new(Id::new("grid_top_bar"))
        .order(Order::Foreground)
        .interactable(true)
        .fixed_pos(Pos2::new(0.0, 0.0))
        .show(ctx, |ui| {
            bar_frame.show(ui, |ui| {
                    ui.set_min_size(Vec2::new((bar_w - 16.0).max(200.0), GRID_TOP_BAR_HEIGHT - 8.0));
                    ui.set_max_size(Vec2::new((bar_w - 16.0).max(200.0), GRID_TOP_BAR_HEIGHT - 8.0));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;

                        if widgets::bar_chip(
                            ui,
                            dark,
                            "grid_pick_dir",
                            Some(Icon::FolderOpen),
                            s.grid_choose_folder,
                            false,
                        )
                        .on_hover_text(
                            state
                                .grid
                                .root_dir
                                .as_ref()
                                .map(|d| d.display().to_string())
                                .unwrap_or_else(|| s.browse_folder_tip.to_string()),
                        )
                        .clicked()
                        {
                            actions.open_folder_dialog = true;
                        }

                        if state.rig.is_some() {
                            if widgets::bar_chip(
                                ui,
                                dark,
                                "grid_back_single",
                                None,
                                s.grid_back_single,
                                false,
                            )
                            .on_hover_text(s.toggle_grid_tip)
                            .clicked()
                            {
                                actions.toggle_grid_view = true;
                            }
                        }

                        // Compact scan engine & count pill
                        let count = state.grid.filtered.len();
                        let total = state.grid.entries.len();
                        let status_text = if state.grid.scanning {
                            format!("{}… {total}", s.grid_scanning)
                        } else {
                            let eng = state
                                .grid
                                .scan_engine
                                .map(|e| format!("{} · ", e.label()))
                                .unwrap_or_default();
                            if count == total {
                                format!("{eng}{total} {}", s.grid_models_unit)
                            } else {
                                format!("{eng}{count}/{total} {}", s.grid_models_unit)
                            }
                        };
                        ui.label(
                            RichText::new(status_text)
                                .monospace()
                                .size(10.5)
                                .color(if state.grid.scanning { p.accent } else { p.text_muted }),
                        );

                        // Right-aligned controls: FPS, 4-20 Columns dropdown, Sort, Filter popover, Search
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;

                            if state.show_fps {
                                let (fps_text, fps_col) = fps_badge_text_and_color(state);
                                let vis = state.grid.visible_count();
                                let res = state.grid.ready_count();
                                let combined = format!("{fps_text} · {vis}/{res}");
                                ui.label(
                                    RichText::new(combined)
                                        .monospace()
                                        .size(10.5)
                                        .color(fps_col),
                                );
                                widgets::bar_divider(ui, dark);
                            }

                            // 4–20 Columns selector dropdown (keeps exact model-order scroll position)
                            let cols_text = format!("{} {}", state.grid.columns, s.grid_cols_unit);
                            egui::ComboBox::from_id_salt("grid_cols_combo")
                                .width(66.0)
                                .selected_text(RichText::new(cols_text).monospace().size(11.0))
                                .show_ui(ui, |ui| {
                                    for c in MIN_GRID_COLS..=MAX_GRID_COLS {
                                        let lbl = format!("{c} {}", s.grid_cols_unit);
                                        if ui.selectable_label(state.grid.columns == c, lbl).clicked() {
                                            state.grid.set_columns(c);
                                        }
                                    }
                                })
                                .response
                                .on_hover_text(s.grid_cols_tip);

                            // Sort direction toggle (crisp vector SortAsc / SortDesc icon)
                            let dir_icon = if state.grid.sort_desc {
                                Icon::SortDesc
                            } else {
                                Icon::SortAsc
                            };
                            let dir_tip = if state.grid.sort_desc {
                                s.grid_sort_desc_tip
                            } else {
                                s.grid_sort_asc_tip
                            };
                            if widgets::icon_button(
                                ui,
                                dark,
                                "grid_sort_dir",
                                dir_icon,
                                state.grid.sort_desc,
                                22.0,
                            )
                            .on_hover_text(dir_tip)
                            .clicked()
                            {
                                state.grid.toggle_sort_dir();
                            }

                            // Sort-by selector dropdown
                            egui::ComboBox::from_id_salt("grid_sort_combo")
                                .width(74.0)
                                .selected_text(
                                    RichText::new(sort_by_label(state.grid.sort_by, s)).size(11.0),
                                )
                                .show_ui(ui, |ui| {
                                    for sb in GridSortBy::ALL {
                                        if ui
                                            .selectable_label(
                                                state.grid.sort_by == sb,
                                                sort_by_label(sb, s),
                                            )
                                            .clicked()
                                        {
                                            state.grid.set_sort(sb);
                                        }
                                    }
                                });

                            // Detailed Filter Popover button (Format + Subfolder + Load Status)
                            let filter_popup_id = Id::new("grid_filter_popup");
                            let filter_open = ui.memory(|m| m.is_popup_open(filter_popup_id));
                            let active_filters = state.grid.active_filter_count();
                            let filter_label = if active_filters > 0 {
                                format!("{} ({active_filters})", s.grid_filter)
                            } else {
                                s.grid_filter.to_string()
                            };
                            let filter_resp = widgets::bar_chip(
                                ui,
                                dark,
                                "grid_filter_btn",
                                Some(Icon::Sliders),
                                &filter_label,
                                filter_open || active_filters > 0,
                            );
                            if filter_resp.clicked() {
                                ui.memory_mut(|m| m.toggle_popup(filter_popup_id));
                            }

                            egui::popup::popup_above_or_below_widget(
                                ui,
                                filter_popup_id,
                                &filter_resp,
                                egui::AboveOrBelow::Below,
                                egui::PopupCloseBehavior::CloseOnClickOutside,
                                |ui| {
                                    ui.set_min_width(248.0);
                                    ui.set_max_width(280.0);

                                    // 1. Format multi-select chips
                                    ui.label(
                                        RichText::new(s.grid_filter_format)
                                            .size(10.5)
                                            .color(p.text_muted)
                                            .strong(),
                                    );
                                    ui.add_space(3.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                        let kind_specs = [
                                            ("p2lrt", KIND_BIT_P2LRT, state.grid.kind_counts[0]),
                                            ("model3", KIND_BIT_MODEL3, state.grid.kind_counts[1]),
                                            ("moc3", KIND_BIT_MOC3, state.grid.kind_counts[2]),
                                            ("qdp", KIND_BIT_QDP, state.grid.kind_counts[3]),
                                        ];
                                        for (label, bit, cnt) in kind_specs {
                                            let on = (state.grid.kind_mask & bit) != 0;
                                            let chip_lbl = format!("{label} ({cnt})");
                                            if widgets::bar_chip(
                                                ui,
                                                dark,
                                                &format!("flt_kind_{label}"),
                                                None,
                                                &chip_lbl,
                                                on,
                                            )
                                            .clicked()
                                            {
                                                state.grid.toggle_kind_bit(bit);
                                            }
                                        }
                                    });

                                    // 2. Subfolder filter dropdown
                                    if !state.grid.top_folders.is_empty() {
                                        ui.add_space(7.0);
                                        ui.label(
                                            RichText::new(s.grid_filter_folder)
                                                .size(10.5)
                                                .color(p.text_muted)
                                                .strong(),
                                        );
                                        ui.add_space(3.0);
                                        let selected_folder_text = state
                                            .grid
                                            .folder_filter
                                            .as_deref()
                                            .unwrap_or(s.grid_filter_all_folders);
                                        let folders_snapshot = state.grid.top_folders.clone();
                                        let mut next_folder = state.grid.folder_filter.clone();
                                        egui::ComboBox::from_id_salt("grid_folder_filter_combo")
                                            .width(236.0)
                                            .selected_text(
                                                RichText::new(selected_folder_text).size(11.0),
                                            )
                                            .show_ui(ui, |ui| {
                                                if ui
                                                    .selectable_label(
                                                        next_folder.is_none(),
                                                        s.grid_filter_all_folders,
                                                    )
                                                    .clicked()
                                                {
                                                    next_folder = None;
                                                }
                                                for (folder, cnt) in &folders_snapshot {
                                                    let active = next_folder.as_deref()
                                                        == Some(folder.as_str());
                                                    let lbl = format!("{folder} ({cnt})");
                                                    if ui.selectable_label(active, lbl).clicked() {
                                                        next_folder = Some(folder.clone());
                                                    }
                                                }
                                            });
                                        if next_folder != state.grid.folder_filter {
                                            state.grid.set_folder_filter(next_folder);
                                        }
                                    }

                                    // 3. Load status filter
                                    ui.add_space(7.0);
                                    ui.label(
                                        RichText::new(s.grid_filter_status)
                                            .size(10.5)
                                            .color(p.text_muted)
                                            .strong(),
                                    );
                                    ui.add_space(3.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        for lf in GridLoadFilter::ALL {
                                            let active = state.grid.load_filter == lf;
                                            if widgets::bar_chip(
                                                ui,
                                                dark,
                                                match lf {
                                                    GridLoadFilter::All => "flt_st_all",
                                                    GridLoadFilter::LoadedOnly => "flt_st_ok",
                                                    GridLoadFilter::FailedOnly => "flt_st_err",
                                                },
                                                None,
                                                load_filter_label(lf, s),
                                                active,
                                            )
                                            .clicked()
                                            {
                                                state.grid.set_load_filter(lf);
                                            }
                                        }
                                    });

                                    ui.add_space(7.0);
                                    ui.separator();
                                    ui.add_space(3.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(s.grid_search_syntax_hint)
                                                .size(10.0)
                                                .color(p.text_muted),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if widgets::bar_chip(
                                                    ui,
                                                    dark,
                                                    "flt_reset_all",
                                                    Some(Icon::Reset),
                                                    s.grid_filter_reset,
                                                    false,
                                                )
                                                .clicked()
                                                {
                                                    state.grid.reset_filters();
                                                }
                                            },
                                        );
                                    });
                                },
                            );

                            let search_w = (ui.available_width() - 8.0).clamp(96.0, 210.0);
                            widgets::dcc_search_box(
                                ui,
                                dark,
                                &mut state.grid.search_query,
                                s.grid_search_hint,
                                s.clear_search_tip,
                                search_w,
                            );
                        });
                    });
            });
        });
    ctx.data_mut(|d| d.insert_temp(Id::new("grid_top_bar_rect"), area_resp.response.rect));
}

/// Truncates `text` to fit within `max_px` using fast display-width units (CJK = 2, ASCII = 1),
/// avoiding per-tile `with_clip_rect` scissor splits so all 200+ grid cards batch into 1–2 draw calls!
fn elide_label(text: &str, max_px: f32, font_sz: f32) -> std::borrow::Cow<'_, str> {
    let char_w = (font_sz * 0.56).max(4.5);
    let max_units = (max_px / char_w).floor().max(2.0) as usize;
    let mut units = 0usize;
    let mut cut_byte = text.len();
    let mut overflow = false;
    for (byte_idx, ch) in text.char_indices() {
        let w = if ch.is_ascii() { 1 } else { 2 };
        if units + w > max_units {
            overflow = true;
            break;
        }
        units += w;
        if units + 1 <= max_units {
            cut_byte = byte_idx + ch.len_utf8();
        }
    }
    if !overflow {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(cut_byte + 3);
    out.push_str(&text[..cut_byte]);
    out.push('…');
    std::borrow::Cow::Owned(out)
}

/// Truncates `text` to at most 2 neat wrapped lines (using fast display-width units: CJK = 2,
/// ASCII = 1) with an ellipsis if it exceeds the budget.
fn truncate_two_lines(text: &str, max_units_total: usize) -> std::borrow::Cow<'_, str> {
    let mut units = 0usize;
    let mut cut_byte = text.len();
    let mut overflow = false;
    for (byte_idx, ch) in text.char_indices() {
        let w = if ch.is_ascii() { 1 } else { 2 };
        if units + w > max_units_total {
            overflow = true;
            break;
        }
        units += w;
        if units + 1 <= max_units_total {
            cut_byte = byte_idx + ch.len_utf8();
        }
    }
    if !overflow {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(cut_byte + 3);
    out.push_str(&text[..cut_byte]);
    out.push('…');
    std::borrow::Cow::Owned(out)
}

/// Returns `true` when pointer hover/clicks over the Grid viewport are occluded by a foreground
/// HUD bar (bottom dock, top bar), another egui layer, a context menu, or an open popup.
fn is_grid_pointer_blocked(
    pointer_pos: Option<Pos2>,
    dock_rect: Option<Rect>,
    top_bar_rect: Option<Rect>,
    top_layer_at_pointer: Option<egui::LayerId>,
    grid_layer_id: egui::LayerId,
    context_menu_open: bool,
    any_popup_open: bool,
) -> bool {
    if context_menu_open || any_popup_open {
        return true;
    }
    if let Some(pt) = pointer_pos {
        if dock_rect.is_some_and(|r| r.contains(pt)) {
            return true;
        }
        if top_bar_rect.is_some_and(|r| r.contains(pt)) {
            return true;
        }
        if top_layer_at_pointer.is_some_and(|lid| lid != grid_layer_id) {
            return true;
        }
    }
    false
}

/// Computes a clamped top-left position for the translucent hover info card near `cursor`,
/// strictly inside `screen` and strictly above `bottom_limit` (above the bottom dock).
fn compute_hover_card_pos(
    cursor: Pos2,
    card_size: Vec2,
    screen: Rect,
    top_limit: f32,
    bottom_limit: f32,
) -> Pos2 {
    let pad = 8.0;
    let offset_x = 14.0;
    let offset_y = 16.0;

    let mut x = cursor.x + offset_x;
    if x + card_size.x > screen.right() - pad {
        x = cursor.x - card_size.x - offset_x;
    }
    let max_x = (screen.right() - card_size.x - pad).max(screen.left() + pad);
    x = x.clamp(screen.left() + pad, max_x);

    let mut y = cursor.y + offset_y;
    if y + card_size.y > bottom_limit {
        y = cursor.y - card_size.y - 12.0;
    }
    let min_y = top_limit.max(screen.top() + pad);
    let max_y = (bottom_limit - card_size.y).max(min_y);
    y = y.clamp(min_y, max_y);

    Pos2::new(x, y)
}

/// Renders a refined semi-transparent frosted-glass info floating card for the hovered Grid tile.
fn draw_grid_hover_card(
    ctx: &egui::Context,
    state: &PlayerState,
    entry_idx: usize,
    cursor: Pos2,
    dock_rect: Option<Rect>,
) {
    let Some(entry) = state.grid.entries.get(entry_idx) else {
        return;
    };
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);
    let screen = ctx.screen_rect();

    let card_id = Id::new("grid_hover_info_card");
    let last_size = ctx.data(|d| {
        d.get_temp::<Vec2>(card_id.with("sz"))
            .unwrap_or(Vec2::new(286.0, 96.0))
    });
    let top_limit = GRID_TOP_BAR_HEIGHT + 6.0;
    let bottom_limit = dock_rect
        .map_or(screen.bottom() - BOTTOM_DOCK_CLEARANCE, |r| r.top())
        - 8.0;
    let pos = compute_hover_card_pos(cursor, last_size, screen, top_limit, bottom_limit);

    let (glass_fill, outer_border, specular_top, hairline_col, shadow_col) = if dark {
        (
            Color32::from_rgba_unmultiplied(18, 20, 26, 214),
            Color32::from_white_alpha(34),
            Color32::from_white_alpha(26),
            Color32::from_white_alpha(20),
            Color32::from_black_alpha(96),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(248, 249, 252, 224),
            Color32::from_black_alpha(32),
            Color32::from_white_alpha(180),
            Color32::from_black_alpha(18),
            Color32::from_black_alpha(30),
        )
    };

    let err_msg = match state.grid.slot_state(entry_idx) {
        Some(GridSlot::Failed(err)) => Some(err.as_str()),
        _ => None,
    };

    let card_frame = egui::Frame::new()
        .fill(glass_fill)
        .stroke(Stroke::new(1.0_f32, outer_border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(10, 9))
        .shadow(egui::Shadow {
            offset: [0, if dark { 4 } else { 3 }],
            blur: if dark { 14 } else { 12 },
            spread: 0,
            color: shadow_col,
        });

    let area_resp = egui::Area::new(card_id)
        .order(Order::Tooltip)
        .interactable(false)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            let inner_resp = card_frame.show(ui, |ui| {
                let inner_w = 276.0;
                ui.set_min_width(inner_w);
                ui.set_max_width(300.0);

                // Header row: bold elided display name + format badge + optional file size
                let size_str = (entry.file_size > 0).then(|| format_bytes(entry.file_size));
                let badge = entry.kind.badge();
                let meta_w = (badge.len() as f32 * 6.0 + 14.0)
                    + size_str
                        .as_ref()
                        .map_or(0.0, |st| st.len() as f32 * 6.0 + 10.0);
                let title_max_px = (inner_w - meta_w - 8.0).max(80.0);
                let title = elide_label(&entry.display_name, title_max_px, 12.0);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(
                        RichText::new(title.as_ref())
                            .size(12.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if let Some(ref sz) = size_str {
                            ui.label(
                                RichText::new(sz)
                                    .monospace()
                                    .size(10.0)
                                    .color(p.text_muted),
                            );
                        }
                        egui::Frame::new()
                            .fill(if dark {
                                Color32::from_white_alpha(12)
                            } else {
                                Color32::from_black_alpha(10)
                            })
                            .stroke(Stroke::new(1.0_f32, hairline_col))
                            .corner_radius(CornerRadius::ZERO)
                            .inner_margin(Margin::symmetric(5, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(badge)
                                        .monospace()
                                        .size(9.5)
                                        .color(p.selection_text),
                                );
                            });
                    });
                });

                // Compact path row (neatly clamped to <= 2 lines)
                if !entry.rel_dir.is_empty() {
                    ui.add_space(4.0);
                    let path_clean = truncate_two_lines(&entry.rel_dir, 82);
                    ui.add(
                        egui::Label::new(
                            RichText::new(path_clean.as_ref())
                                .size(10.5)
                                .color(p.text_muted),
                        )
                        .wrap(),
                    );
                }

                // Optional failure detail
                if let Some(err) = err_msg {
                    ui.add_space(4.0);
                    let err_summary = truncate_two_lines(err, 82);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{}: {}", s.grid_tile_failed, err_summary))
                                .size(10.5)
                                .color(Color32::from_rgb(0xE0, 0x6C, 0x75)),
                        )
                        .wrap(),
                    );
                }

                // Subtle 1px hairline divider
                ui.add_space(6.0);
                let (div_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width().max(inner_w), 1.0), Sense::hover());
                ui.painter().line_segment(
                    [
                        Pos2::new(div_rect.left(), div_rect.center().y),
                        Pos2::new(div_rect.right(), div_rect.center().y),
                    ],
                    Stroke::new(1.0_f32, hairline_col),
                );
                ui.add_space(5.0);

                // Compact single-line footer hints
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(
                        RichText::new(s.grid_hint_lmb)
                            .size(10.0)
                            .strong()
                            .color(p.selection_text),
                    );
                    ui.label(
                        RichText::new(s.grid_hint_open_new)
                            .size(10.0)
                            .color(p.text_muted),
                    );
                    ui.label(RichText::new("·").size(10.0).color(p.text_muted));
                    ui.label(
                        RichText::new(s.grid_hint_rmb)
                            .size(10.0)
                            .strong()
                            .color(p.selection_text),
                    );
                    ui.label(
                        RichText::new(s.grid_hint_menu)
                            .size(10.0)
                            .color(p.text_muted),
                    );
                });
            });

            // Crisp 1px inner specular top highlight along the glass card edge
            let r = inner_resp.response.rect;
            ui.painter().line_segment(
                [
                    Pos2::new(r.left() + 1.0, r.top() + 1.0),
                    Pos2::new(r.right() - 1.0, r.top() + 1.0),
                ],
                Stroke::new(1.0_f32, specular_top),
            );
        });

    ctx.data_mut(|d| d.insert_temp(card_id.with("sz"), area_resp.response.rect.size()));
}

fn draw_grid_viewport(ctx: &egui::Context, state: &mut PlayerState, actions: &mut UiActions) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);
    let screen = ctx.screen_rect();
    let ppp = ctx.pixels_per_point().max(0.5);

    state.grid.refresh_filter(false);
    state.grid.visible_placements.clear();
    state.grid.prefetch_indices.clear();

    let top = GRID_TOP_BAR_HEIGHT;
    let bottom = screen.height().max(top + 80.0);
    let left = 0.0;
    let right = screen.width().max(120.0);
    let area_rect = Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, bottom));

    if state.grid.filtered.is_empty() {
        state.grid.rebuild_visibility_sets();
        egui::Area::new(Id::new("grid_empty_notice"))
            .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, -8.0))
            .interactable(false)
            .show(ctx, |ui| {
                theme::floating_bar_frame(dark)
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        let msg = if state.grid.scanning {
                            format!("{}…", s.grid_scanning)
                        } else {
                            s.grid_empty_dir.to_string()
                        };
                        ui.label(RichText::new(msg).color(p.text_muted).size(12.0));
                    });
            });
        return;
    }

    let filtered_count = state.grid.filtered.len();
    // Flush full-bleed edge-to-edge width (zero outer margins/gutters).
    let avail_w = area_rect.width().max(120.0);
    let (cols, gap, tile_w, tile_h, total_rows) =
        compute_grid_metrics(avail_w, state.grid.columns, filtered_count);
    let row_stride = tile_h + gap;
    let total_h = (total_rows as f32 * row_stride - gap).max(0.0);
    let scroll_content_h = total_h + BOTTOM_DOCK_CLEARANCE;
    state.grid.last_row_stride = row_stride;
    state.grid.current_tex_dim = ideal_grid_tex_dim(tile_w * ppp);

    // Dense micro-grid (`cols >= 14`): full-bleed tiles with zero per-tile caption shaping overhead
    // (name & metadata appear cleanly on hover!), keeping 20-column layouts silky at 240+ FPS.
    let dense_micro = cols >= 14;
    let caption_h = if dense_micro {
        0.0
    } else if tile_w >= 115.0 {
        26.0
    } else {
        20.0
    };
    let show_badge = !dense_micro && tile_w >= 115.0;
    let title_font_sz = if tile_w >= 115.0 { 11.5 } else { 10.5 };

    let dock_rect = ctx.data(|d| d.get_temp::<Rect>(Id::new("unified_bottom_dock_rect")));
    let top_bar_rect = ctx.data(|d| d.get_temp::<Rect>(Id::new("grid_top_bar_rect")));
    let any_popup_open = ctx.memory(|m| m.any_popup_open());
    let mut hovered_card_target: Option<(usize, Pos2)> = None;

    egui::Area::new(Id::new("grid_scroll_viewport"))
        .order(Order::Middle)
        .fixed_pos(area_rect.min)
        .show(ctx, |ui| {
            ui.set_min_size(area_rect.size());
            ui.set_max_size(area_rect.size());

            let mut scroll = egui::ScrollArea::vertical()
                .id_salt("model_grid_scroll")
                .auto_shrink([false, false]);
            if let Some((anchor_idx, row_frac)) = state.grid.pending_scroll_anchor.take() {
                let target_y = compute_anchor_scroll_y(
                    anchor_idx,
                    row_frac,
                    cols,
                    row_stride,
                    total_h,
                    area_rect.height(),
                );
                scroll = scroll.vertical_scroll_offset(target_y);
                state.grid.last_scroll_y = target_y;
            }

            scroll.show_viewport(ui, |ui, viewport| {
                let clip_logical = ui.clip_rect().intersect(area_rect);
                let clip_rect_phys = [
                    (clip_logical.min.x * ppp).floor() as i32,
                    (clip_logical.min.y * ppp).floor() as i32,
                    (clip_logical.max.x * ppp).ceil() as i32,
                    (clip_logical.max.y * ppp).ceil() as i32,
                ];

                // Track scroll direction for predictive directional multi-row lookahead.
                let scroll_delta = viewport.min.y - state.grid.last_scroll_y;
                if scroll_delta > 2.0 {
                    state.grid.scroll_dir = 1;
                } else if scroll_delta < -2.0 {
                    state.grid.scroll_dir = -1;
                }
                state.grid.last_scroll_y = viewport.min.y;

                // Single grid-wide interaction rect -> O(1) arithmetic hit-testing instead of
                // 200+ per-tile `ui.interact` & `animate_bool` calls every frame!
                let (base_rect, base_resp) =
                    ui.allocate_exact_size(Vec2::new(avail_w, scroll_content_h), Sense::click());

                let seamless = gap <= 0.01;
                let col_stride = tile_w + gap;
                let hit_test_grid = |pt: Pos2| -> Option<usize> {
                    if !clip_logical.contains(pt) {
                        return None;
                    }
                    let rx = pt.x - base_rect.left();
                    let ry = pt.y - base_rect.top();
                    if rx < 0.0 || ry < 0.0 || rx >= avail_w {
                        return None;
                    }
                    let c = if seamless {
                        ((rx / col_stride).floor() as usize).min(cols - 1)
                    } else {
                        (rx / col_stride).floor() as usize
                    };
                    let r = (ry / row_stride).floor() as usize;
                    if c >= cols || r >= total_rows {
                        return None;
                    }
                    // Reject clicks/hovers inside the gap between cards (when non-seamless).
                    if !seamless
                        && ((rx - c as f32 * col_stride) > tile_w
                            || (ry - r as f32 * row_stride) > tile_h)
                    {
                        return None;
                    }
                    let pos = r * cols + c;
                    (pos < filtered_count).then_some(pos)
                };

                let menu_open = state.grid_context_menu.is_some();
                let suppress_click_id = Id::new("grid_ctx_suppress_click");
                let suppress_click = ctx.data(|d| d.get_temp::<bool>(suppress_click_id).unwrap_or(false));
                let grid_layer_id = ui.layer_id();

                let raw_hover_pt = base_resp.hover_pos();
                let hover_blocked = is_grid_pointer_blocked(
                    raw_hover_pt,
                    dock_rect,
                    top_bar_rect,
                    raw_hover_pt.and_then(|pt| ctx.layer_id_at(pt)),
                    grid_layer_id,
                    menu_open,
                    any_popup_open,
                );
                let hover_pt = if hover_blocked { None } else { raw_hover_pt };
                let hovered_pos = hover_pt.and_then(hit_test_grid);
                if hovered_pos.is_some() {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }

                let interact_pt = base_resp.interact_pointer_pos();
                let click_blocked = is_grid_pointer_blocked(
                    interact_pt,
                    dock_rect,
                    top_bar_rect,
                    interact_pt.and_then(|pt| ctx.layer_id_at(pt)),
                    grid_layer_id,
                    menu_open,
                    any_popup_open,
                );
                if !click_blocked && base_resp.secondary_clicked() {
                    if let Some(pt) = interact_pt {
                        if let Some(click_pos) = hit_test_grid(pt) {
                            let entry_idx = state.grid.filtered[click_pos];
                            state.grid_context_menu = Some((entry_idx, [pt.x, pt.y]));
                        } else {
                            state.grid_context_menu = None;
                        }
                    }
                } else if !click_blocked && base_resp.clicked() && !suppress_click {
                    if let Some(click_pos) = interact_pt.and_then(hit_test_grid) {
                        let entry_idx = state.grid.filtered[click_pos];
                        actions.open_in_new_window = Some(state.grid.entries[entry_idx].path.clone());
                    }
                }
                if suppress_click && !ctx.input(|i| i.pointer.primary_down()) {
                    ctx.data_mut(|d| d.insert_temp(suppress_click_id, false));
                }

                let first_row = ((viewport.min.y / row_stride).floor().max(0.0) as usize)
                    .min(total_rows);
                let end_row = (((viewport.max.y / row_stride).ceil().max(0.0) as usize) + 1)
                    .min(total_rows);

                // Predictive directional lookahead scaled inversely with column density.
                let (ahead_rows, behind_rows) = if cols >= 14 {
                    (2usize, 1usize)
                } else if cols >= 10 {
                    (3usize, 1usize)
                } else if state.grid.has_prefetch_headroom() {
                    (5usize, 2usize)
                } else {
                    (3usize, 1usize)
                };
                let push_row = |r: usize, dst: &mut Vec<usize>| {
                    if r >= total_rows {
                        return;
                    }
                    for c in 0..cols {
                        let pos = r * cols + c;
                        if pos >= filtered_count {
                            break;
                        }
                        dst.push(state.grid.filtered[pos]);
                    }
                };
                if state.grid.scroll_dir >= 0 {
                    for step in 0..ahead_rows {
                        push_row(end_row + step, &mut state.grid.prefetch_indices);
                    }
                    for step in 1..=behind_rows {
                        if first_row >= step {
                            push_row(first_row - step, &mut state.grid.prefetch_indices);
                        }
                    }
                } else {
                    for step in 1..=ahead_rows {
                        if first_row >= step {
                            push_row(first_row - step, &mut state.grid.prefetch_indices);
                        }
                    }
                    for step in 0..behind_rows {
                        push_row(end_row + step, &mut state.grid.prefetch_indices);
                    }
                }

                let r_card = CornerRadius::ZERO;
                let r_caption = CornerRadius::ZERO;
                let caption_bg = widgets::with_alpha(p.panel_bg, if dark { 216 } else { 232 });
                let divider_stroke = Stroke::new(
                    1.0_f32,
                    if dark {
                        Color32::from_white_alpha(13)
                    } else {
                        Color32::from_black_alpha(15)
                    },
                );
                let idle_border_stroke = Stroke::new(
                    1.0_f32,
                    if dark {
                        Color32::from_white_alpha(13)
                    } else {
                        Color32::from_black_alpha(15)
                    },
                );
                let hover_veil = if dark {
                    Color32::from_white_alpha(12)
                } else {
                    Color32::from_black_alpha(10)
                };
                let hover_border_stroke = Stroke::new(
                    1.0_f32,
                    if dark {
                        Color32::from_white_alpha(48)
                    } else {
                        Color32::from_black_alpha(44)
                    },
                );
                let badge_bg = widgets::with_alpha(p.input_bg, 190);
                let title_font = FontId::proportional(title_font_sz);
                let badge_font = FontId::monospace(9.5);
                let status_font = FontId::proportional(if dense_micro { 9.5 } else { 11.0 });
                let err_color = Color32::from_rgb(0xE0, 0x6C, 0x75);
                let painter = ui.painter();

                let snap_pt = |v: f32| (v * ppp).round() / ppp;
                let mut hovered_tooltip_info: Option<(Rect, usize)> = None;

                for r in first_row..end_row {
                    for c in 0..cols {
                        let pos = r * cols + c;
                        if pos >= filtered_count {
                            break;
                        }
                        let entry_idx = state.grid.filtered[pos];
                        let raw_min_x = base_rect.left() + c as f32 * col_stride;
                        let raw_max_x = if seamless && c + 1 == cols {
                            base_rect.right()
                        } else if seamless {
                            base_rect.left() + (c + 1) as f32 * col_stride
                        } else {
                            raw_min_x + tile_w
                        };
                        let raw_min_y = base_rect.top() + r as f32 * row_stride;
                        let raw_max_y = if seamless {
                            base_rect.top() + (r + 1) as f32 * row_stride
                        } else {
                            raw_min_y + tile_h
                        };
                        let tile_rect = Rect::from_min_max(
                            Pos2::new(snap_pt(raw_min_x), snap_pt(raw_min_y)),
                            Pos2::new(snap_pt(raw_max_x), snap_pt(raw_max_y)),
                        );
                        if !tile_rect.intersects(clip_logical) {
                            continue;
                        }

                        let hovered = hovered_pos == Some(pos);
                        let ctx_selected = state
                            .grid_context_menu
                            .is_some_and(|(idx, _)| idx == entry_idx);
                        let highlighted = hovered || ctx_selected;
                        let (model_rect, caption_rect) = if dense_micro {
                            (tile_rect, Rect::NOTHING)
                        } else {
                            let split_y = snap_pt(
                                (tile_rect.bottom() - caption_h).max(tile_rect.top() + 16.0),
                            );
                            (
                                Rect::from_min_max(tile_rect.min, Pos2::new(tile_rect.right(), split_y)),
                                Rect::from_min_max(Pos2::new(tile_rect.left(), split_y), tile_rect.max),
                            )
                        };

                        if highlighted {
                            painter.rect_filled(model_rect, r_card, hover_veil);
                        }
                        if hovered {
                            hovered_tooltip_info = Some((tile_rect, entry_idx));
                        }

                        // Loading or failure state overlay inside model rect (zero heap allocs)
                        match state.grid.slot_state(entry_idx) {
                            Some(GridSlot::Ready { .. }) => {}
                            Some(GridSlot::Failed(_)) => {
                                painter.text(
                                    model_rect.center(),
                                    Align2::CENTER_CENTER,
                                    if dense_micro { "!" } else { s.grid_tile_failed },
                                    status_font.clone(),
                                    err_color,
                                );
                            }
                            None => {
                                painter.text(
                                    model_rect.center(),
                                    Align2::CENTER_CENTER,
                                    if dense_micro { "…" } else { s.grid_tile_loading },
                                    status_font.clone(),
                                    p.text_muted,
                                );
                            }
                        }

                        // Batched caption footer with ZERO per-tile `with_clip_rect` scissor splits!
                        if !dense_micro {
                            painter.rect_filled(caption_rect, r_caption, caption_bg);
                            painter.line_segment(
                                [
                                    Pos2::new(caption_rect.left() + 1.0, caption_rect.top()),
                                    Pos2::new(caption_rect.right() - 1.0, caption_rect.top()),
                                ],
                                divider_stroke,
                            );

                            let entry = &state.grid.entries[entry_idx];
                            let title_right = if show_badge {
                                let badge = entry.kind.badge();
                                let badge_w = (badge.len() as f32 * 5.8 + 8.0).max(28.0);
                                let badge_rect = Rect::from_min_size(
                                    Pos2::new(
                                        caption_rect.right() - badge_w - 6.0,
                                        caption_rect.center().y - 7.5,
                                    ),
                                    Vec2::new(badge_w, 15.0),
                                );
                                painter.rect_filled(badge_rect, CornerRadius::ZERO, badge_bg);
                                painter.text(
                                    badge_rect.center(),
                                    Align2::CENTER_CENTER,
                                    badge,
                                    badge_font.clone(),
                                    p.text_muted,
                                );
                                (badge_rect.left() - 5.0).max(caption_rect.left() + 18.0)
                            } else {
                                (caption_rect.right() - 4.0).max(caption_rect.left() + 14.0)
                            };

                            let title_pad_x = if show_badge { 7.0 } else { 4.0 };
                            let max_title_px = (title_right - (caption_rect.left() + title_pad_x)).max(12.0);
                            let elided = elide_label(&entry.display_name, max_title_px, title_font_sz);
                            painter.text(
                                Pos2::new(caption_rect.left() + title_pad_x, caption_rect.center().y),
                                Align2::LEFT_CENTER,
                                elided.as_ref(),
                                title_font.clone(),
                                if highlighted { p.selection_text } else { p.text_primary },
                            );
                        } else if highlighted {
                            // Micro-grid hover overlay pill at bottom of the hovered tile only.
                            let entry = &state.grid.entries[entry_idx];
                            let pill_h = 16.0f32.min(tile_rect.height() * 0.4);
                            let pill_rect = Rect::from_min_max(
                                Pos2::new(tile_rect.left(), tile_rect.bottom() - pill_h),
                                tile_rect.max,
                            );
                            painter.rect_filled(pill_rect, r_caption, caption_bg);
                            let elided = elide_label(&entry.display_name, tile_rect.width() - 6.0, 9.5);
                            painter.text(
                                pill_rect.center(),
                                Align2::CENTER_CENTER,
                                elided.as_ref(),
                                FontId::proportional(9.5),
                                p.selection_text,
                            );
                        }

                        // Crisp card border (batched on the same painter!)
                        painter.rect_stroke(
                            tile_rect,
                            r_card,
                            if highlighted { hover_border_stroke } else { idle_border_stroke },
                            StrokeKind::Inside,
                        );

                        let hover_gaze = if hovered {
                            hover_pt.map(|hp| {
                                let gx = ((hp.x - model_rect.center().x)
                                    / (model_rect.width() * 0.5).max(1.0))
                                .clamp(-1.0, 1.0);
                                let gy = -((hp.y - model_rect.center().y)
                                    / (model_rect.height() * 0.5).max(1.0))
                                .clamp(-1.0, 1.0);
                                (gx, gy)
                            })
                        } else {
                            None
                        };

                        // Record exact integer physical pixels for 1:1 HiDPI crisp GPU rendering.
                        let px0 = (model_rect.min.x * ppp).round();
                        let py0 = (model_rect.min.y * ppp).round();
                        let px1 = (model_rect.max.x * ppp).round();
                        let py1 = (model_rect.max.y * ppp).round();
                        let phys_w = (px1 - px0).max(1.0);
                        let phys_h = (py1 - py0).max(1.0);
                        let model_clip_phys = [
                            clip_rect_phys[0].max(px0 as i32),
                            clip_rect_phys[1].max(py0 as i32),
                            clip_rect_phys[2].min(px1 as i32),
                            clip_rect_phys[3].min(py1 as i32),
                        ];
                        state.grid.visible_placements.push(VisibleTilePlacement {
                            entry_idx,
                            dst_rect_phys: [px0, py0, phys_w, phys_h],
                            clip_rect_phys: model_clip_phys,
                            hover_gaze,
                        });
                    }
                }

                // Defer frosted-glass hover info card outside the grid scroll area on `Order::Tooltip`.
                if let (Some((_h_rect, entry_idx)), Some(hp)) = (hovered_tooltip_info, hover_pt) {
                    hovered_card_target = Some((entry_idx, hp));
                }

                state.grid.rebuild_visibility_sets();
            });
        });

    if let Some((entry_idx, cursor)) = hovered_card_target {
        draw_grid_hover_card(ctx, state, entry_idx, cursor, dock_rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::{ModelEntry, ModelFileKind};

    #[test]
    fn texture_dimension_formatting_collapses_uniform_pages() {
        assert_eq!(format_texture_dimensions(&[]), "");
        assert_eq!(format_texture_dimensions(&[(2048, 2048)]), "2048×2048");
        assert_eq!(
            format_texture_dimensions(&[(2048, 2048), (2048, 2048)]),
            "2× 2048×2048"
        );
        assert_eq!(
            format_texture_dimensions(&[(2048, 2048), (1024, 1024)]),
            "2048×2048, 1024×1024"
        );
        assert_eq!(
            format_texture_dimensions(&[(1, 1), (2, 2), (3, 3), (4, 4), (5, 5)]),
            "1×1, 2×2, 3×3, 4×4, +1"
        );
    }

    #[test]
    fn context_menu_pos_clamps_inside_viewport() {
        let screen = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(800.0, 600.0));
        let p = clamp_menu_pos([790.0, 580.0], Vec2::new(220.0, 200.0), screen);
        assert!(p.x <= 800.0 - 220.0 - 5.9);
        assert!(p.y <= 600.0 - 200.0 - 5.9);
        let p2 = clamp_menu_pos([-50.0, -20.0], Vec2::new(220.0, 200.0), screen);
        assert!(p2.x >= 6.0 && p2.y >= 6.0);
    }

    #[test]
    fn headless_inspector_and_context_menus_render_without_panic() {
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx, true);

        let mut state = PlayerState::default();
        state.backend_label = "Direct3D 12 · NVIDIA GeForce RTX 5080".into();
        state.available_gpus = vec![
            GpuAdapterOption {
                luid: 0x1001,
                name: "NVIDIA GeForce RTX 5080".into(),
                vram_mb: 16384,
                is_software: false,
            },
            GpuAdapterOption {
                luid: 0x2002,
                name: "Intel(R) Graphics".into(),
                vram_mb: 128,
                is_software: false,
            },
        ];
        assert_eq!(
            format_gpu_option_label(&state.available_gpus[0]),
            "NVIDIA GeForce RTX 5080 (16.0 GB)"
        );
        assert_eq!(
            format_gpu_option_label(&state.available_gpus[1]),
            "Intel(R) Graphics (128 MB)"
        );
        state.inspected_file_info = Some(ModelFileInfoSnapshot {
            file_name: "haru.model3.json".into(),
            file_path: PathBuf::from("C:/models/haru/haru.model3.json"),
            folder_path: PathBuf::from("C:/models/haru"),
            format_label: "moc3 v4".into(),
            file_size_bytes: 14_320,
            modified_unix_secs: 1_798_212_573,
            folder_file_count: 18,
            folder_total_bytes: 12_500_000,
            canvas_size: Some((2048.0, 2048.0)),
            texture_count: 2,
            texture_dimensions: vec![(2048, 2048), (2048, 2048)],
            mesh_count: 128,
            param_count: 42,
            clip_count: 8,
            expression_count: 6,
            hit_area_count: 2,
            moc_version: 4,
            gpu_vram_bytes: 44_739_242,
        });

        // Render all 4 inspector tabs in both dark & light themes.
        for dark in [true, false] {
            state.dark_theme = dark;
            for tab in [
                DrawerTab::Info,
                DrawerTab::Parameters,
                DrawerTab::Motion,
                DrawerTab::Settings,
            ] {
                state.drawer_tab = tab;
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    let _ = build_inspector_ui(ctx, &mut state);
                });
            }
        }

        // Single view + right-click context menu.
        state.view_mode = ViewMode::Single;
        state.current_model_path = Some(PathBuf::from("C:/models/haru/haru.model3.json"));
        state.single_context_menu_pos = Some([200.0, 180.0]);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let _ = build_ui(ctx, &mut state);
        });

        // Grid view + right-click context menu on a tile.
        state.view_mode = ViewMode::Grid;
        state.grid.entries.push(ModelEntry {
            path: PathBuf::from("C:/models/haru/haru.model3.json"),
            display_name: "haru".into(),
            rel_dir: "haru".into(),
            top_folder: "haru".into(),
            kind: ModelFileKind::Model3Json,
            file_size: 14_320,
            modified_secs: 1_798_212_573,
        });
        state.grid.refresh_filter(true);
        state.grid_context_menu = Some((0, [150.0, 150.0]));
        for desc in [false, true] {
            state.grid.sort_desc = desc;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                let _ = build_ui(ctx, &mut state);
            });
        }
    }

    #[test]
    fn grid_overlay_blocking_prevents_dock_and_top_bar_click_through() {
        let grid_layer = egui::LayerId::new(Order::Middle, Id::new("grid_scroll_viewport"));
        let dock_layer = egui::LayerId::new(Order::Foreground, Id::new("unified_bottom_dock"));
        let dock_rect = Rect::from_min_max(Pos2::new(180.0, 560.0), Pos2::new(620.0, 600.0));
        let top_bar_rect = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(800.0, 34.0));

        // Pointer over dock rect -> blocked even if layer info is missing.
        assert!(is_grid_pointer_blocked(
            Some(Pos2::new(300.0, 580.0)),
            Some(dock_rect),
            Some(top_bar_rect),
            Some(grid_layer),
            grid_layer,
            false,
            false,
        ));
        // Pointer over top bar -> blocked.
        assert!(is_grid_pointer_blocked(
            Some(Pos2::new(100.0, 16.0)),
            Some(dock_rect),
            Some(top_bar_rect),
            Some(grid_layer),
            grid_layer,
            false,
            false,
        ));
        // Pointer over another foreground layer -> blocked.
        assert!(is_grid_pointer_blocked(
            Some(Pos2::new(250.0, 300.0)),
            Some(dock_rect),
            Some(top_bar_rect),
            Some(dock_layer),
            grid_layer,
            false,
            false,
        ));
        // Open context menu or popup -> blocked.
        assert!(is_grid_pointer_blocked(
            Some(Pos2::new(250.0, 300.0)),
            Some(dock_rect),
            Some(top_bar_rect),
            Some(grid_layer),
            grid_layer,
            true,
            false,
        ));
        assert!(is_grid_pointer_blocked(
            Some(Pos2::new(250.0, 300.0)),
            Some(dock_rect),
            Some(top_bar_rect),
            Some(grid_layer),
            grid_layer,
            false,
            true,
        ));
        // Bare grid tile -> allowed.
        assert!(!is_grid_pointer_blocked(
            Some(Pos2::new(250.0, 300.0)),
            Some(dock_rect),
            Some(top_bar_rect),
            Some(grid_layer),
            grid_layer,
            false,
            false,
        ));

        // Hover card clamps strictly above bottom dock.
        let screen = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(800.0, 600.0));
        let card_sz = Vec2::new(286.0, 96.0);
        let bottom_limit = dock_rect.top() - 8.0;
        let pos = compute_hover_card_pos(
            Pos2::new(760.0, 540.0),
            card_sz,
            screen,
            GRID_TOP_BAR_HEIGHT + 6.0,
            bottom_limit,
        );
        assert!(pos.y + card_sz.y <= bottom_limit + 0.01);
        assert!(pos.x + card_sz.x <= screen.right() - 7.9);
        assert!(pos.x >= 8.0 && pos.y >= GRID_TOP_BAR_HEIGHT + 6.0);
    }

    #[test]
    fn headless_click_on_bottom_dock_never_triggers_underlying_grid_tile() {
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx, true);

        let mut state = PlayerState::default();
        state.view_mode = ViewMode::Grid;
        for i in 0..32 {
            state.grid.entries.push(ModelEntry {
                path: PathBuf::from(format!("C:/models/m{i}/m{i}.model3.json")),
                display_name: format!("model{i}"),
                rel_dir: format!("creator/pack/model{i}"),
                top_folder: "creator".into(),
                kind: ModelFileKind::Model3Json,
                file_size: 42_000,
                modified_secs: 1_798_212_573,
            });
        }
        state.grid.refresh_filter(true);

        let screen = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(900.0, 600.0));
        let make_input = |events: Vec<egui::Event>| egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };

        // Frames 1..=2: lay out dock & grid so anchored CENTER_BOTTOM dock rect stabilizes.
        for _ in 0..2 {
            let _ = ctx.run(make_input(Vec::new()), |ctx| {
                let _ = build_ui(ctx, &mut state);
            });
        }
        let dock_rect = ctx
            .data(|d| d.get_temp::<Rect>(Id::new("unified_bottom_dock_rect")))
            .expect("dock rect recorded");
        assert!(dock_rect.height() > 20.0);
        assert!(
            (dock_rect.center().x - screen.center().x).abs() < 2.0,
            "dock should be horizontally centered: {dock_rect:?}"
        );

        // Frame 2 + 3: left-click dead-center on the bottom dock (over grid tiles underneath).
        let click_pt = dock_rect.center();
        let _ = ctx.run(
            make_input(vec![
                egui::Event::PointerMoved(click_pt),
                egui::Event::PointerButton {
                    pos: click_pt,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]),
            |ctx| {
                let actions = build_ui(ctx, &mut state);
                assert!(actions.open_in_new_window.is_none());
            },
        );
        let _ = ctx.run(
            make_input(vec![
                egui::Event::PointerMoved(click_pt),
                egui::Event::PointerButton {
                    pos: click_pt,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]),
            |ctx| {
                let actions = build_ui(ctx, &mut state);
                assert!(
                    actions.open_in_new_window.is_none(),
                    "click on bottom dock must never leak into underlying grid tile"
                );
            },
        );

        // Frame 4 + 5: click the rightmost button on the bottom dock (Inspector toggle) and
        // confirm the dock button still responds while underlying grid tiles remain untouched.
        let panel_btn_pt = Pos2::new(dock_rect.right() - 16.0, dock_rect.center().y);
        assert!(!state.drawer_open);
        let _ = ctx.run(
            make_input(vec![
                egui::Event::PointerMoved(panel_btn_pt),
                egui::Event::PointerButton {
                    pos: panel_btn_pt,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]),
            |ctx| {
                let actions = build_ui(ctx, &mut state);
                assert!(actions.open_in_new_window.is_none());
            },
        );
        let _ = ctx.run(
            make_input(vec![
                egui::Event::PointerMoved(panel_btn_pt),
                egui::Event::PointerButton {
                    pos: panel_btn_pt,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]),
            |ctx| {
                let actions = build_ui(ctx, &mut state);
                assert!(actions.open_in_new_window.is_none());
            },
        );
        assert!(
            state.drawer_open,
            "clicking dock inspector button must still toggle drawer_open"
        );

        // Frame 6: hover an uncovered tile and verify frosted hover card renders cleanly.
        let _ = ctx.run(
            make_input(vec![egui::Event::PointerMoved(Pos2::new(120.0, 120.0))]),
            |ctx| {
                let _ = build_ui(ctx, &mut state);
            },
        );
    }

    #[test]
    fn empty_idle_ui_settles_without_continuous_repaints() {
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx, true);

        let mut state = PlayerState::default();
        let screen = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(720.0, 820.0));
        let mut last_delay = std::time::Duration::ZERO;
        for frame in 0..10 {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(frame as f64 * 0.016),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                let _ = build_ui(ctx, &mut state);
            });
            last_delay = out
                .viewport_output
                .values()
                .map(|v| v.repaint_delay)
                .min()
                .unwrap_or(std::time::Duration::MAX);
        }
        assert!(
            last_delay >= std::time::Duration::from_secs(60),
            "empty idle UI must not request continuous repaints (got repaint_delay={last_delay:?})"
        );
    }
}
