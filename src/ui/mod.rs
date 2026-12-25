pub mod icons;
pub mod theme;
pub mod widgets;

use crate::i18n::{self, Language};
use crate::player::{DrawerTab, PlayerState};
use egui::{Align2, Id, Margin, Pos2, RichText, Sense, Vec2};
use icons::Icon;

const BOTTOM_DOCK_CLEARANCE: f32 = 54.0;

/// Actions requested by the UI during a frame, handled by the application shell.
#[derive(Default)]
pub struct UiActions {
    pub open_model_dialog: bool,
    pub open_cubism_dialog: bool,
    pub toggle_transparent_desktop: bool,
    pub toggle_always_on_top: bool,
    pub theme_changed: bool,
    pub reset_camera: bool,
}

pub fn build_ui(ctx: &egui::Context, state: &mut PlayerState) -> UiActions {
    let mut actions = UiActions::default();

    // Minimal restore icon button anchored in the same bottom-center spot when UI is hidden (H).
    if state.hide_ui {
        draw_hidden_ui_chip(ctx, state);
        return actions;
    }

    // Smooth drawer open/close transition (`Motion::Expand` = 100ms in, `Motion::Instant` = 80ms out).
    let drawer_dur = if state.drawer_open {
        widgets::MOTION_QUICK
    } else {
        widgets::MOTION_INSTANT
    };
    let drawer_t = ctx.animate_bool_with_time(Id::new("drawer_slide_t"), state.drawer_open, drawer_dur);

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

fn draw_hidden_ui_chip(ctx: &egui::Context, state: &mut PlayerState) {
    let s = i18n::tr(state.language);
    let dark = state.dark_theme;
    let hover_id = Id::new("restore_bar_lift");
    let last_hover = ctx.data(|d| d.get_temp::<bool>(hover_id).unwrap_or(false));
    let lift_t = ctx.animate_bool_with_time(hover_id.with("t"), last_hover, widgets::MOTION_QUICK);

    let resp = egui::Area::new(Id::new("restore_ui_chip"))
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -10.0))
        .show(ctx, |ui| {
            theme::floating_bar_frame_lifted(dark, lift_t).show(ui, |ui| {
                if widgets::icon_button(ui, dark, "restore_ui_btn", Icon::Eye, false, 26.0)
                    .on_hover_text(s.hide_ui_tip)
                    .clicked()
                {
                    state.hide_ui = false;
                }
            });
        });
    let hovered = ctx.pointer_hover_pos().is_some_and(|p| resp.response.rect.contains(p));
    ctx.data_mut(|d| d.insert_temp(hover_id, hovered));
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

                    // 1. Open Model (fixed 26x26)
                    if widgets::icon_button(ui, dark, "dock_open", Icon::FolderOpen, false, 26.0)
                        .on_hover_text(model_tooltip)
                        .clicked()
                    {
                        actions.open_model_dialog = true;
                    }

                    widgets::bar_divider(ui, dark);

                    // 2. Playback & Timeline (always present at fixed widths)
                    let play_icon = if state.playing && has_clips && active_idx >= 0 {
                        Icon::Pause
                    } else {
                        Icon::Play
                    };
                    if widgets::icon_button_ex(
                        ui,
                        dark,
                        "dock_play",
                        play_icon,
                        !state.playing && has_clips && active_idx >= 0,
                        has_clips,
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
                        has_rig,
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

                    // 3. View & Window controls (all fixed 26x26 icon buttons, always present in exact order)
                    let bg_tip = format!("{} ({})", s.bg_tip, state.background.label(state.language));
                    if widgets::icon_button_ex(
                        ui,
                        dark,
                        "dock_bg",
                        Icon::Backdrop,
                        false,
                        !state.transparent_desktop,
                        26.0,
                    )
                    .on_hover_text(bg_tip)
                    .clicked()
                    {
                        state.background = state.background.next_opaque();
                    }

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

                    let trans_tip = if state.transparent_desktop {
                        format!("{} (D)", s.exit_transparent)
                    } else {
                        s.transparent_desktop_tip.to_string()
                    };
                    if widgets::icon_button(
                        ui,
                        dark,
                        "dock_trans",
                        Icon::Transparent,
                        state.transparent_desktop,
                        26.0,
                    )
                    .on_hover_text(trans_tip)
                    .clicked()
                    {
                        actions.toggle_transparent_desktop = true;
                    }

                    if widgets::icon_button(ui, dark, "dock_hide", Icon::EyeOff, false, 26.0)
                        .on_hover_text(s.hide_ui_tip)
                        .clicked()
                    {
                        state.hide_ui = true;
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
                        if widgets::accent_button(
                            ui,
                            dark,
                            "empty_open_btn",
                            Some(Icon::FolderOpen),
                            s.open_model,
                            148.0,
                        )
                        .clicked()
                        {
                            actions.open_model_dialog = true;
                        }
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
        widgets::dcc_search_box(ui, dark, &mut state.param_search, s.search_params, search_w);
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
                    ("Space", s.sc_play),
                    ("Tab", s.sc_panel),
                    ("D", s.sc_transparent),
                    ("T", s.sc_topmost),
                    ("H", s.sc_hide_ui),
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
