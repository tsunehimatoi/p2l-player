pub mod icons;
pub mod theme;
pub mod widgets;

use crate::grid::{
    compute_anchor_scroll_y, compute_grid_metrics, ideal_grid_tex_dim, GridLoadFilter, GridSlot,
    GridSortBy, VisibleTilePlacement, KIND_BIT_MOC3, KIND_BIT_MODEL3, KIND_BIT_P2LRT,
    KIND_BIT_QDP, MAX_GRID_COLS, MIN_GRID_COLS,
};
use crate::i18n::{self, Language};
use crate::player::{BackgroundMode, DrawerTab, PlayerState, ViewMode};
use egui::{Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use icons::Icon;
use std::path::PathBuf;

const BOTTOM_DOCK_CLEARANCE: f32 = 54.0;
const GRID_TOP_BAR_HEIGHT: f32 = 38.0;

/// Actions requested by the UI during a frame, handled by the application shell.
#[derive(Default)]
pub struct UiActions {
    pub open_model_dialog: bool,
    pub open_folder_dialog: bool,
    pub toggle_grid_view: bool,
    pub open_grid_model: Option<PathBuf>,
    pub open_cubism_dialog: bool,
    pub select_background: Option<BackgroundMode>,
    pub toggle_transparent_desktop: bool,
    pub toggle_always_on_top: bool,
    pub theme_changed: bool,
    pub reset_camera: bool,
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

    // Smooth drawer open/close transition (`Motion::Expand` = 100ms in, `Motion::Instant` = 80ms out).
    let drawer_dur = if state.drawer_open {
        widgets::MOTION_QUICK
    } else {
        widgets::MOTION_INSTANT
    };
    let drawer_t = ctx.animate_bool_with_time(Id::new("drawer_slide_t"), state.drawer_open, drawer_dur);

    if state.view_mode == ViewMode::Grid {
        draw_grid_viewport(ctx, state, &mut actions);
        draw_grid_top_bar(ctx, state, &mut actions);
    } else {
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

    // Single unified bottom-centered dock with strictly static slot widths (zero jitter on any click).
    draw_unified_bottom_dock(ctx, state, &mut actions);

    // Right inspector drawer sits cleanly above the bottom dock so opening it never shifts the dock.
    if drawer_t > 0.01 {
        draw_right_drawer(ctx, state, &mut actions, drawer_t);
    }

    if let Some(ref msg) = state.status_message {
        draw_toast(ctx, state.dark_theme, msg);
    } else if let Some((ref label, _)) = state.last_hit_label {
        draw_toast(ctx, state.dark_theme, label);
    }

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
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -10.0))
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

    let hovered = ctx
        .pointer_hover_pos()
        .is_some_and(|pos| area_resp.response.rect.contains(pos));
    ctx.data_mut(|d| d.insert_temp(lift_id, hovered));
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

fn draw_right_drawer(ctx: &egui::Context, state: &mut PlayerState, actions: &mut UiActions, drawer_t: f32) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let screen = ctx.screen_rect();
    let drawer_w = 292.0f32.min((screen.width() - 16.0).max(220.0));
    let top_y = theme::SPACING_MARGIN + 2.0;
    let drawer_h = (screen.height() - top_y - BOTTOM_DOCK_CLEARANCE).max(180.0);

    // Smooth horizontal slide-in (`Motion::Expand` = 100ms ease-out).
    let slide_offset = (1.0 - drawer_t) * (drawer_w + 16.0);
    let x = screen.right() - drawer_w - theme::SPACING_MARGIN + slide_offset;

    egui::Area::new(Id::new("right_control_drawer"))
        .fixed_pos(Pos2::new(x, top_y))
        .show(ctx, |ui| {
            ui.set_opacity(drawer_t.clamp(0.0, 1.0));
            theme::panel_card_frame(dark).show(ui, |ui| {
                let inner_w = drawer_w - 16.0;
                let inner_h = drawer_h - 16.0;
                ui.set_min_size(Vec2::new(inner_w, inner_h));
                ui.set_max_size(Vec2::new(inner_w, inner_h));

                // Header row: gliding segmented tabs + crisp square close button
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let tabs_w = (inner_w - 30.0).max(120.0);
                    ui.allocate_ui(Vec2::new(tabs_w, 26.0), |ui| {
                        let sel = match state.drawer_tab {
                            DrawerTab::Parameters => 0,
                            DrawerTab::Motion => 1,
                            DrawerTab::Settings => 2,
                        };
                        if let Some(next) = widgets::gliding_segmented_tabs(
                            ui,
                            dark,
                            Id::new("drawer_tabs"),
                            &[s.tab_params, s.tab_motion, s.tab_options],
                            sel,
                        ) {
                            state.drawer_tab = match next {
                                0 => DrawerTab::Parameters,
                                1 => DrawerTab::Motion,
                                _ => DrawerTab::Settings,
                            };
                        }
                    });

                    if widgets::icon_button(ui, dark, "drawer_close", Icon::Close, false, 24.0)
                        .on_hover_text(s.close)
                        .clicked()
                    {
                        state.drawer_open = false;
                    }
                });

                ui.add_space(6.0);

                match state.drawer_tab {
                    DrawerTab::Parameters => draw_params_tab(ui, state, inner_w),
                    DrawerTab::Motion => draw_motion_tab(ui, state),
                    DrawerTab::Settings => draw_options_tab(ui, state, actions),
                }
            });
        });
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

            // Runtime section
            theme::section_box_frame(dark).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(s.section_runtime).color(p.text_muted).size(11.0).strong());
                ui.add_space(3.0);
                if let Some(rig) = state.rig.as_ref() {
                    ui.label(
                        RichText::new(format!("{} · {}", rig.meta.display_name, rig.meta.model_kind_label))
                            .size(11.0)
                            .color(p.text_primary),
                    );
                }
                if !state.backend_label.is_empty() {
                    ui.label(RichText::new(&state.backend_label).size(10.5).color(p.text_muted));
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
                                .corner_radius(egui::CornerRadius::same(3))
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
        .anchor(Align2::LEFT_TOP, Vec2::new(10.0, 10.0))
        .interactable(false)
        .show(ctx, |ui| {
            theme::floating_bar_frame(state.dark_theme)
                .inner_margin(Margin::symmetric(8, 3))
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
    let bar_w = (screen.width() - 20.0).max(260.0);

    egui::Area::new(Id::new("grid_top_bar"))
        .fixed_pos(Pos2::new(10.0, 8.0))
        .show(ctx, |ui| {
            theme::floating_bar_frame(dark)
                .inner_margin(Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.set_min_width(bar_w - 16.0);
                    ui.set_max_width(bar_w - 16.0);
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

                            // Sort direction toggle (↑ / ↓)
                            let dir_symbol = if state.grid.sort_desc { "↓" } else { "↑" };
                            let dir_tip = if state.grid.sort_desc {
                                s.grid_sort_desc_tip
                            } else {
                                s.grid_sort_asc_tip
                            };
                            if widgets::fixed_mono_chip(
                                ui,
                                dark,
                                "grid_sort_dir",
                                dir_symbol,
                                state.grid.sort_desc,
                                true,
                                24.0,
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

fn draw_grid_viewport(ctx: &egui::Context, state: &mut PlayerState, actions: &mut UiActions) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let p = theme::palette(dark);
    let screen = ctx.screen_rect();
    let ppp = ctx.pixels_per_point().max(0.5);

    state.grid.refresh_filter(false);
    state.grid.visible_placements.clear();
    state.grid.prefetch_indices.clear();

    let top = 8.0 + GRID_TOP_BAR_HEIGHT + 8.0;
    let bottom = (screen.height() - BOTTOM_DOCK_CLEARANCE - 6.0).max(top + 80.0);
    let left = 10.0;
    let right = (screen.width() - 10.0).max(left + 120.0);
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
    // Reserve scrollbar clearance consistently BEFORE ScrollArea so column-change scroll anchors
    // calculate the exact `row_stride` and apply on the very first frame with zero bounce!
    let avail_w = (area_rect.width() - 10.0).max(120.0);
    let (cols, gap, tile_w, tile_h, total_rows) =
        compute_grid_metrics(avail_w, state.grid.columns, filtered_count);
    let row_stride = tile_h + gap;
    let total_h = (total_rows as f32 * row_stride - gap).max(0.0);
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

    egui::Area::new(Id::new("grid_scroll_viewport"))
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
                    ui.allocate_exact_size(Vec2::new(avail_w, total_h), Sense::click());

                let col_stride = tile_w + gap;
                let hit_test_grid = |pt: Pos2| -> Option<usize> {
                    if !clip_logical.contains(pt) {
                        return None;
                    }
                    let rx = pt.x - base_rect.left();
                    let ry = pt.y - base_rect.top();
                    if rx < 0.0 || ry < 0.0 {
                        return None;
                    }
                    let c = (rx / col_stride).floor() as usize;
                    let r = (ry / row_stride).floor() as usize;
                    if c >= cols || r >= total_rows {
                        return None;
                    }
                    // Reject clicks/hovers inside the gap between cards.
                    if (rx - c as f32 * col_stride) > tile_w || (ry - r as f32 * row_stride) > tile_h {
                        return None;
                    }
                    let pos = r * cols + c;
                    (pos < filtered_count).then_some(pos)
                };

                let hover_pt = base_resp.hover_pos();
                let hovered_pos = hover_pt.and_then(hit_test_grid);
                if hovered_pos.is_some() {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if base_resp.clicked() {
                    if let Some(click_pos) = base_resp.interact_pointer_pos().and_then(hit_test_grid) {
                        let entry_idx = state.grid.filtered[click_pos];
                        actions.open_grid_model = Some(state.grid.entries[entry_idx].path.clone());
                    }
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

                let r_card = CornerRadius::same(if dense_micro { 4 } else { theme::CORNER_PANEL });
                let r_caption = CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: theme::CORNER_PANEL,
                    se: theme::CORNER_PANEL,
                };
                let caption_bg = widgets::with_alpha(p.panel_bg, if dark { 212 } else { 228 });
                let divider_stroke = Stroke::new(1.0_f32, widgets::with_alpha(p.divider, 180));
                let idle_border_stroke = Stroke::new(1.0_f32, p.border);
                let hover_border_stroke = Stroke::new(1.5_f32, p.accent);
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
                        let raw_min_y = base_rect.top() + r as f32 * row_stride;
                        let tile_rect = Rect::from_min_max(
                            Pos2::new(snap_pt(raw_min_x), snap_pt(raw_min_y)),
                            Pos2::new(snap_pt(raw_min_x + tile_w), snap_pt(raw_min_y + tile_h)),
                        );
                        if !tile_rect.intersects(clip_logical) {
                            continue;
                        }

                        let hovered = hovered_pos == Some(pos);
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

                        if hovered {
                            painter.rect_filled(
                                model_rect,
                                r_card,
                                widgets::with_alpha(p.accent, 22),
                            );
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
                                painter.rect_filled(badge_rect, CornerRadius::same(3), badge_bg);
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
                                if hovered { p.selection_text } else { p.text_primary },
                            );
                        } else if hovered {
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
                            if hovered { hover_border_stroke } else { idle_border_stroke },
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

                // Tooltip ONLY for the single hovered tile (0 overhead for all other tiles).
                if let Some((h_rect, entry_idx)) = hovered_tooltip_info {
                    let entry = &state.grid.entries[entry_idx];
                    let err_msg = match state.grid.slot_state(entry_idx) {
                        Some(GridSlot::Failed(err)) => Some(err.as_str()),
                        _ => None,
                    };
                    let tip_text = match err_msg {
                        Some(err) => format!(
                            "{} [{}]\n{}\n{}: {err}",
                            entry.display_name,
                            entry.kind.badge(),
                            entry.rel_dir,
                            s.grid_tile_failed
                        ),
                        None if entry.rel_dir.is_empty() => format!(
                            "{} [{}]\n{}",
                            entry.display_name,
                            entry.kind.badge(),
                            s.grid_click_open_tip
                        ),
                        None => format!(
                            "{} [{}]\n{}\n{}",
                            entry.display_name,
                            entry.kind.badge(),
                            entry.rel_dir,
                            s.grid_click_open_tip
                        ),
                    };
                    let tip_id = Id::new(("grid_hover_tip", state.grid.scan_gen, entry_idx));
                    egui::show_tooltip_at_pointer(ctx, ui.layer_id(), tip_id, |ui| {
                        ui.label(tip_text);
                    });
                    let _ = h_rect;
                }

                state.grid.rebuild_visibility_sets();
            });
        });
}
