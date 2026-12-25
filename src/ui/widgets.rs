//! Precision DCC widgets modeled after PSD2Live's `CompactWidgets.kt`, `AtlasToolbar.kt`, and `Motion.kt`.
//!
//! Motion timings follow `Motion.kt`:
//! - `MOTION_INSTANT` = 0.08s (hover tints, button feedback, exits)
//! - `MOTION_QUICK`   = 0.10s (gliding tab highlight, toggle slide, chevron turn, drawer slide)
//! - Pure ease-out / ease-in curves (no spring bounce).

use super::icons::{icon_rect_centered, paint_icon, Icon};
use super::theme::{self, ToolPalette};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

pub const MOTION_INSTANT: f32 = 0.08;
pub const MOTION_QUICK: f32 = 0.10;

#[inline]
pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
    Color32::from_rgba_premultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

#[inline]
pub fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

/// Smoothly animated toolbar/panel chip with optional vector icon + text label.
pub fn bar_chip(
    ui: &mut Ui,
    dark: bool,
    id_salt: &str,
    icon: Option<Icon>,
    label: &str,
    active: bool,
) -> Response {
    let p = theme::palette(dark);
    let font = FontId::proportional(11.5);
    let galley = if !label.is_empty() {
        Some(ui.painter().layout_no_wrap(label.to_owned(), font, Color32::WHITE))
    } else {
        None
    };

    let icon_sz = 13.0;
    let pad_x = if galley.is_some() { 7.0 } else { 5.0 };
    let gap = if icon.is_some() && galley.is_some() { 4.5 } else { 0.0 };
    let content_w = (if icon.is_some() { icon_sz } else { 0.0 })
        + gap
        + galley.as_ref().map_or(0.0, |g| g.size().x);
    let desired = Vec2::new((content_w + pad_x * 2.0).max(24.0), 24.0);

    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let base_id = ui.make_persistent_id(id_salt);
        let hover_t = ui.ctx().animate_bool_with_time(base_id.with("h"), resp.hovered(), MOTION_INSTANT);
        let active_t = ui.ctx().animate_bool_with_time(base_id.with("a"), active, MOTION_INSTANT);
        let press_t = if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 };

        let idle_bg = Color32::TRANSPARENT;
        let hover_bg = p.control_hover;
        let sel_bg = p.selection;
        let mut bg = lerp_color(idle_bg, hover_bg, hover_t);
        bg = lerp_color(bg, sel_bg, active_t);
        if press_t > 0.0 {
            bg = lerp_color(bg, p.control_active, 0.45);
        }

        let border_col = lerp_color(
            lerp_color(Color32::TRANSPARENT, p.border_hover, hover_t * 0.65),
            p.accent,
            active_t,
        );
        let fg = lerp_color(
            lerp_color(p.text_primary, Color32::WHITE, if dark { hover_t * 0.35 } else { 0.0 }),
            p.selection_text,
            active_t,
        );

        let r = CornerRadius::same(theme::CORNER_CONTROL);
        ui.painter().rect_filled(rect, r, bg);
        if border_col.a() > 0 {
            ui.painter()
                .rect_stroke(rect, r, Stroke::new(1.0_f32, border_col), StrokeKind::Inside);
        }

        let mut x = rect.left() + pad_x;
        if let Some(ic) = icon {
            let ic_rect = icon_rect_centered(Pos2::new(x + icon_sz * 0.5, rect.center().y), icon_sz);
            paint_icon(ui.painter(), ic_rect, ic, fg);
            x += icon_sz + gap;
        }
        if let Some(g) = galley {
            let pos = Pos2::new(x, rect.center().y - g.size().y * 0.5);
            ui.painter().galley(pos, g, fg);
        }
    }

    resp
}

/// Compact square icon-only button (`26×26px`) with 80ms ease-out hover & active tint
/// and fixed geometry (supports `enabled = false` in-place so disabling never shifts layout).
pub fn icon_button_ex(
    ui: &mut Ui,
    dark: bool,
    id_salt: &str,
    icon: Icon,
    active: bool,
    enabled: bool,
    size: f32,
) -> Response {
    let p = theme::palette(dark);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), sense);
    let resp = if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    };

    if ui.is_rect_visible(rect) {
        let base_id = ui.make_persistent_id(id_salt);
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(base_id.with("h"), enabled && resp.hovered(), MOTION_INSTANT);
        let active_t = ui
            .ctx()
            .animate_bool_with_time(base_id.with("a"), enabled && active, MOTION_INSTANT);

        let mut bg = lerp_color(Color32::TRANSPARENT, p.control_hover, hover_t);
        bg = lerp_color(bg, p.selection, active_t);
        if enabled && resp.is_pointer_button_down_on() {
            bg = lerp_color(bg, p.control_active, 0.5);
        }
        let border_col = lerp_color(Color32::TRANSPARENT, p.accent, active_t);
        let fg = if !enabled {
            with_alpha(p.text_muted, 110)
        } else {
            lerp_color(p.text_primary, p.selection_text, active_t)
        };

        let r = CornerRadius::same(theme::CORNER_CONTROL);
        if bg.a() > 0 {
            ui.painter().rect_filled(rect, r, bg);
        }
        if border_col.a() > 0 {
            ui.painter()
                .rect_stroke(rect, r, Stroke::new(1.0_f32, border_col), StrokeKind::Inside);
        }
        paint_icon(ui.painter(), icon_rect_centered(rect.center(), size * 0.56), icon, fg);
    }
    resp
}

pub fn icon_button(
    ui: &mut Ui,
    dark: bool,
    id_salt: &str,
    icon: Icon,
    active: bool,
    size: f32,
) -> Response {
    icon_button_ex(ui, dark, id_salt, icon, active, true, size)
}

/// Fixed-width centered monospace chip (e.g. `1.0x` playback speed) that never changes width on click.
pub fn fixed_mono_chip(
    ui: &mut Ui,
    dark: bool,
    id_salt: &str,
    text: &str,
    active: bool,
    enabled: bool,
    width: f32,
    height: f32,
) -> Response {
    let p = theme::palette(dark);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    let resp = if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    };

    if ui.is_rect_visible(rect) {
        let base_id = ui.make_persistent_id(id_salt);
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(base_id.with("h"), enabled && resp.hovered(), MOTION_INSTANT);
        let active_t = ui
            .ctx()
            .animate_bool_with_time(base_id.with("a"), enabled && active, MOTION_INSTANT);

        let mut bg = lerp_color(Color32::TRANSPARENT, p.control_hover, hover_t);
        bg = lerp_color(bg, p.selection, active_t);
        if enabled && resp.is_pointer_button_down_on() {
            bg = lerp_color(bg, p.control_active, 0.5);
        }
        let border_col = lerp_color(Color32::TRANSPARENT, p.accent, active_t);
        let fg = if !enabled {
            with_alpha(p.text_muted, 110)
        } else {
            lerp_color(p.text_primary, p.selection_text, active_t)
        };

        let r = CornerRadius::same(theme::CORNER_CONTROL);
        if bg.a() > 0 {
            ui.painter().rect_filled(rect, r, bg);
        }
        if border_col.a() > 0 {
            ui.painter()
                .rect_stroke(rect, r, Stroke::new(1.0_f32, border_col), StrokeKind::Inside);
        }
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::monospace(11.0),
            fg,
        );
    }
    resp
}

/// Accent primary button (`accent` -> `accentHover` over 80ms).
pub fn accent_button(ui: &mut Ui, dark: bool, id_salt: &str, icon: Option<Icon>, label: &str, min_w: f32) -> Response {
    let p = theme::palette(dark);
    let font = FontId::proportional(12.0);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, p.accent_text);
    let icon_sz = 13.5;
    let gap = if icon.is_some() { 5.0 } else { 0.0 };
    let content_w = (if icon.is_some() { icon_sz } else { 0.0 }) + gap + galley.size().x;
    let desired = Vec2::new((content_w + 22.0).max(min_w), 28.0);

    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(ui.make_persistent_id(id_salt), resp.hovered(), MOTION_INSTANT);
        let mut bg = lerp_color(p.accent, p.accent_hover, hover_t);
        if resp.is_pointer_button_down_on() {
            bg = lerp_color(bg, Color32::BLACK, 0.14);
        }
        ui.painter()
            .rect_filled(rect, CornerRadius::same(theme::CORNER_CONTROL), bg);

        let mut x = rect.center().x - content_w * 0.5;
        if let Some(ic) = icon {
            paint_icon(
                ui.painter(),
                icon_rect_centered(Pos2::new(x + icon_sz * 0.5, rect.center().y), icon_sz),
                ic,
                p.accent_text,
            );
            x += icon_sz + gap;
        }
        ui.painter().galley(
            Pos2::new(x, rect.center().y - galley.size().y * 0.5),
            galley,
            p.accent_text,
        );
    }
    resp
}

/// Hairline vertical divider inside a floating bar (`AtlasToolbar.kt` `BarDivider`).
pub fn bar_divider(ui: &mut Ui, dark: bool) {
    let p = theme::palette(dark);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(6.0, 14.0), Sense::hover());
    let x = rect.center().x.round() + 0.5;
    ui.painter().line_segment(
        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
        Stroke::new(1.0_f32, with_alpha(p.border, 180)),
    );
}

/// Gliding segmented tab bar (`MenuGlide` style): ONE single highlight pill smoothly slides
/// horizontally (`100ms` ease-out) behind the active tab.
pub fn gliding_segmented_tabs(
    ui: &mut Ui,
    dark: bool,
    id: Id,
    labels: &[&str],
    selected: usize,
) -> Option<usize> {
    let p = theme::palette(dark);
    let count = labels.len().max(1);
    let total_w = ui.available_width().max(120.0);
    let height = 26.0;
    let (outer, _) = ui.allocate_exact_size(Vec2::new(total_w, height), Sense::hover());

    // Recessed track container
    let r_outer = CornerRadius::same(theme::CORNER_CONTROL + 1);
    ui.painter().rect_filled(outer, r_outer, p.input_bg);
    ui.painter()
        .rect_stroke(outer, r_outer, Stroke::new(1.0_f32, p.divider), StrokeKind::Inside);

    let pad = 2.0;
    let inner = outer.shrink(pad);
    let seg_w = inner.width() / count as f32;

    // Animate indicator position smoothly over MOTION_QUICK (100ms).
    let anim_idx = ui
        .ctx()
        .animate_value_with_time(id.with("glide"), selected as f32, MOTION_QUICK);
    let pill_rect = Rect::from_min_size(
        Pos2::new(inner.left() + anim_idx * seg_w, inner.top()),
        Vec2::new(seg_w, inner.height()),
    );
    let r_pill = CornerRadius::same(theme::CORNER_CONTROL);
    ui.painter().rect_filled(pill_rect, r_pill, p.selection);
    ui.painter()
        .rect_stroke(pill_rect, r_pill, Stroke::new(1.0_f32, p.accent), StrokeKind::Inside);

    let mut clicked = None;
    let font = FontId::proportional(11.5);
    for (i, &lbl) in labels.iter().enumerate() {
        let seg_rect = Rect::from_min_size(
            Pos2::new(inner.left() + i as f32 * seg_w, inner.top()),
            Vec2::new(seg_w, inner.height()),
        );
        let seg_resp = ui
            .interact(seg_rect, id.with(("seg", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if seg_resp.clicked() {
            clicked = Some(i);
        }
        let is_sel = i == selected;
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(id.with(("h", i)), seg_resp.hovered() && !is_sel, MOTION_INSTANT);
        if hover_t > 0.01 {
            ui.painter().rect_filled(
                seg_rect,
                r_pill,
                with_alpha(p.control_hover, (hover_t * 140.0) as u8),
            );
        }
        let fg = if is_sel {
            p.selection_text
        } else {
            lerp_color(p.text_muted, p.text_primary, hover_t)
        };
        ui.painter()
            .text(seg_rect.center(), Align2::CENTER_CENTER, lbl, font.clone(), fg);
    }

    clicked
}

/// Precision PSD2Live-style `CompactSlider`:
/// - Recessed 3.5px track with default-origin bipolar fill
/// - Keyform snap ticks + default notch
/// - Live animated value marker when motion/physics drives the parameter
/// - Smoothly expanding circular thumb with accent hover halo
/// - `Shift`-drag for 5x fine control; double-click anywhere to reset to default
#[allow(clippy::too_many_arguments)]
pub fn dcc_param_slider(
    ui: &mut Ui,
    dark: bool,
    id: Id,
    value: &mut f32,
    live_value: f32,
    min: f32,
    max: f32,
    default_val: f32,
    snaps: &[f32],
) -> Response {
    let p = theme::palette(dark);
    let span = (max - min).max(1e-5);
    let width = ui.available_width().max(60.0);
    let height = 18.0;

    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
    resp = resp.on_hover_cursor(CursorIcon::PointingHand);

    let thumb_pad = 6.0;
    let track_left = rect.left() + thumb_pad;
    let track_right = (rect.right() - thumb_pad).max(track_left + 1.0);
    let track_w = track_right - track_left;
    let cy = rect.center().y;

    let val_to_x = |v: f32| -> f32 { track_left + ((v - min) / span).clamp(0.0, 1.0) * track_w };

    if resp.double_clicked() {
        *value = default_val.clamp(min, max);
        resp.mark_changed();
    } else if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let fine = ui.input(|i| i.modifiers.shift);
            if fine && resp.dragged() {
                let dx = ui.input(|i| i.pointer.delta().x);
                let delta_v = (dx / track_w) * span * 0.2;
                *value = (*value + delta_v).clamp(min, max);
            } else {
                let t = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
                *value = (min + t * span).clamp(min, max);
            }
            resp.mark_changed();
        }
    }

    if ui.is_rect_visible(rect) {
        let active = resp.hovered() || resp.dragged();
        let hover_t = ui.ctx().animate_bool_with_time(id.with("h"), active, MOTION_INSTANT);
        let drag_t = ui.ctx().animate_bool_with_time(id.with("d"), resp.dragged(), MOTION_INSTANT);

        // Recessed track
        let track_h = 3.5;
        let track_rect = Rect::from_min_max(
            Pos2::new(track_left, cy - track_h * 0.5),
            Pos2::new(track_right, cy + track_h * 0.5),
        );
        ui.painter().rect_filled(track_rect, CornerRadius::same(2), p.input_bg);
        ui.painter().rect_stroke(
            track_rect,
            CornerRadius::same(2),
            Stroke::new(1.0_f32, with_alpha(p.border, 150)),
            StrokeKind::Outside,
        );

        // Snap ticks & default notch
        let tick_col = with_alpha(p.text_muted, 130);
        for &sv in snaps {
            if sv >= min && sv <= max {
                let sx = val_to_x(sv).round() + 0.5;
                ui.painter().line_segment(
                    [Pos2::new(sx, cy - 4.0), Pos2::new(sx, cy + 4.0)],
                    Stroke::new(1.0_f32, tick_col),
                );
            }
        }
        let def_x = val_to_x(default_val).round() + 0.5;
        ui.painter().line_segment(
            [Pos2::new(def_x, cy - 5.0), Pos2::new(def_x, cy + 5.0)],
            Stroke::new(1.0_f32, with_alpha(p.text_muted, 190)),
        );

        // Active fill bar (originates from default value for bipolar clarity!)
        let cur_x = val_to_x(*value);
        let fill_x0 = cur_x.min(def_x);
        let fill_x1 = cur_x.max(def_x);
        if fill_x1 - fill_x0 > 0.5 {
            let fill_col = lerp_color(p.accent, p.accent_hover, hover_t);
            let fill_rect = Rect::from_min_max(
                Pos2::new(fill_x0, cy - track_h * 0.5),
                Pos2::new(fill_x1, cy + track_h * 0.5),
            );
            ui.painter()
                .rect_filled(fill_rect, CornerRadius::same(2), fill_col);
        }

        // Live animated parameter indicator (when motion/physics overrides base value)
        if (live_value - *value).abs() > span * 0.008 {
            let live_x = val_to_x(live_value);
            ui.painter().rect_filled(
                Rect::from_center_size(Pos2::new(live_x, cy), Vec2::new(2.5, 9.0)),
                CornerRadius::same(1),
                p.highlight,
            );
        }

        // Crisp circular thumb with soft hover/drag halo
        let thumb_center = Pos2::new(cur_x, cy);
        let thumb_r = 4.2 + hover_t * 0.9 + drag_t * 0.5;
        if hover_t > 0.01 {
            ui.painter().circle_filled(
                thumb_center,
                thumb_r + 3.0 * hover_t,
                with_alpha(p.accent, (hover_t * 54.0) as u8),
            );
        }
        let thumb_fill = if dark {
            Color32::from_rgb(0xE0, 0xE6, 0xED)
        } else {
            Color32::WHITE
        };
        ui.painter().circle_filled(thumb_center, thumb_r, thumb_fill);
        let thumb_stroke = lerp_color(p.border_hover, p.accent, hover_t.max(drag_t));
        ui.painter()
            .circle_stroke(thumb_center, thumb_r, Stroke::new(1.1_f32, thumb_stroke));
    }

    resp
}

/// Precision motion timeline scrubber with hover cursor preview and glowing playhead.
/// Keeps fixed width even when `duration <= 0.0` (renders an inactive track instead of collapsing).
pub fn dcc_timeline_scrubber(
    ui: &mut Ui,
    dark: bool,
    id: Id,
    time: &mut f32,
    duration: f32,
    width: f32,
) -> Response {
    let p = theme::palette(dark);
    let enabled = duration > 1e-4;
    let dur = duration.max(1e-4);
    let sense = if enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(width, 20.0), sense);
    if enabled {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }

    let pad = 6.0;
    let left = rect.left() + pad;
    let right = (rect.right() - pad).max(left + 1.0);
    let w = right - left;
    let cy = rect.center().y;

    if enabled && (resp.dragged() || resp.clicked()) {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - left) / w).clamp(0.0, 1.0);
            *time = t * dur;
            resp.mark_changed();
        }
    }

    if ui.is_rect_visible(rect) {
        let active = enabled && (resp.hovered() || resp.dragged());
        let hover_t = ui.ctx().animate_bool_with_time(id.with("h"), active, MOTION_INSTANT);

        let track_h = 3.5 + hover_t * 1.0;
        let track = Rect::from_min_max(
            Pos2::new(left, cy - track_h * 0.5),
            Pos2::new(right, cy + track_h * 0.5),
        );
        ui.painter().rect_filled(track, CornerRadius::same(2), p.input_bg);
        ui.painter().rect_stroke(
            track,
            CornerRadius::same(2),
            Stroke::new(1.0_f32, with_alpha(p.border, if enabled { 255 } else { 130 })),
            StrokeKind::Outside,
        );

        if enabled {
            let frac = (*time / dur).clamp(0.0, 1.0);
            let head_x = left + frac * w;
            let fill = Rect::from_min_max(
                Pos2::new(left, cy - track_h * 0.5),
                Pos2::new(head_x, cy + track_h * 0.5),
            );
            let fill_col = lerp_color(p.accent, p.accent_hover, hover_t);
            ui.painter().rect_filled(fill, CornerRadius::same(2), fill_col);

            if resp.hovered() && !resp.dragged() {
                if let Some(hp) = resp.hover_pos() {
                    let hx = hp.x.clamp(left, right);
                    ui.painter().line_segment(
                        [Pos2::new(hx, cy - 6.0), Pos2::new(hx, cy + 6.0)],
                        Stroke::new(1.0_f32, with_alpha(p.text_primary, 135)),
                    );
                }
            }

            let cap_r = 4.2 + hover_t * 1.2;
            if hover_t > 0.01 {
                ui.painter().circle_filled(
                    Pos2::new(head_x, cy),
                    cap_r + 3.0 * hover_t,
                    with_alpha(p.accent, (hover_t * 60.0) as u8),
                );
            }
            ui.painter().circle_filled(
                Pos2::new(head_x, cy),
                cap_r,
                if dark { Color32::from_rgb(0xE0, 0xE6, 0xED) } else { Color32::WHITE },
            );
            ui.painter()
                .circle_stroke(Pos2::new(head_x, cy), cap_r, Stroke::new(1.2_f32, fill_col));
        }
    }

    resp
}

/// Compact right-aligned pill toggle switch (`28×15px`, 100ms smooth slide).
pub fn dcc_toggle_row(ui: &mut Ui, dark: bool, id_salt: &str, label: &str, value: &mut bool) -> bool {
    let p = theme::palette(dark);
    let width = ui.available_width().max(120.0);
    let height = 24.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

    let mut changed = false;
    if resp.clicked() {
        *value = !*value;
        changed = true;
    }

    if ui.is_rect_visible(rect) {
        let id = ui.make_persistent_id(id_salt);
        let hover_t = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), MOTION_INSTANT);
        let on_t = ui.ctx().animate_bool_with_time(id.with("on"), *value, MOTION_QUICK);

        if hover_t > 0.01 {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(theme::CORNER_CONTROL),
                with_alpha(p.control_hover, (hover_t * 115.0) as u8),
            );
        }

        ui.painter().text(
            Pos2::new(rect.left() + 4.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(11.5),
            p.text_primary,
        );

        let sw_w = 28.0;
        let sw_h = 15.0;
        let sw_rect = Rect::from_min_size(
            Pos2::new(rect.right() - sw_w - 4.0, rect.center().y - sw_h * 0.5),
            Vec2::new(sw_w, sw_h),
        );
        let track_col = lerp_color(p.control_bg, p.accent, on_t);
        let track_stroke = lerp_color(p.border, p.accent_hover, on_t.max(hover_t * 0.5));
        let r_pill = CornerRadius::same(8);
        ui.painter().rect_filled(sw_rect, r_pill, track_col);
        ui.painter()
            .rect_stroke(sw_rect, r_pill, Stroke::new(1.0_f32, track_stroke), StrokeKind::Inside);

        let knob_r = 5.2;
        let kx0 = sw_rect.left() + sw_h * 0.5;
        let kx1 = sw_rect.right() - sw_h * 0.5;
        let knob_center = Pos2::new(kx0 + (kx1 - kx0) * on_t, sw_rect.center().y);
        let knob_col = lerp_color(
            if dark { Color32::from_rgb(0xC2, 0xC7, 0xD0) } else { Color32::WHITE },
            Color32::WHITE,
            on_t,
        );
        ui.painter().circle_filled(knob_center, knob_r, knob_col);
    }

    changed
}

/// Recessed search box with crisp vector Search icon and inline clear button.
pub fn dcc_search_box(ui: &mut Ui, dark: bool, text: &mut String, placeholder: &str, width: f32) {
    let p = theme::palette(dark);
    let frame = egui::Frame::new()
        .fill(p.input_bg)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(theme::CORNER_CONTROL))
        .inner_margin(egui::Margin::symmetric(6, 2));

    frame.show(ui, |ui| {
        ui.set_min_width((width - 14.0).max(80.0));
        ui.set_max_width((width - 14.0).max(80.0));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (ic_rect, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
            paint_icon(ui.painter(), ic_rect, Icon::Search, p.text_muted);

            // Always reserve the 16px clear-button slot so typing never shifts layout.
            let edit_w = (ui.available_width() - 20.0).max(40.0);
            ui.add_sized(
                [edit_w, 18.0],
                egui::TextEdit::singleline(text)
                    .frame(false)
                    .hint_text(placeholder),
            );
            if !text.is_empty() {
                if icon_button(ui, dark, "search_clear", Icon::Close, false, 16.0).clicked() {
                    text.clear();
                }
            } else {
                ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
            }
        });
    });
}

/// Right-aligned fixed-width tabular numeric readout pill for parameter values.
pub fn paint_value_pill(ui: &mut Ui, p: &ToolPalette, text: &str, modified: bool) {
    let desired = Vec2::new(44.0, 16.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    if ui.is_rect_visible(rect) {
        let bg = if modified {
            with_alpha(p.selection, 170)
        } else {
            with_alpha(p.input_bg, 180)
        };
        let fg = if modified { p.selection_text } else { p.text_muted };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(3), bg);
        ui.painter().text(
            Pos2::new(rect.right() - 4.0, rect.center().y),
            Align2::RIGHT_CENTER,
            text,
            FontId::monospace(10.5),
            fg,
        );
    }
}

/// Selectable motion/list row with smooth 80ms hover tint & right-aligned metadata tag.
pub fn dcc_list_row(
    ui: &mut Ui,
    dark: bool,
    id_salt: impl std::hash::Hash,
    title: &str,
    meta: &str,
    active: bool,
) -> Response {
    let p = theme::palette(dark);
    let width = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let id = ui.make_persistent_id(id_salt);
        let hover_t = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), MOTION_INSTANT);
        let active_t = ui.ctx().animate_bool_with_time(id.with("a"), active, MOTION_INSTANT);

        let bg = lerp_color(
            lerp_color(Color32::TRANSPARENT, p.control_hover, hover_t),
            p.selection,
            active_t,
        );
        let r = CornerRadius::same(theme::CORNER_CONTROL);
        if bg.a() > 0 {
            ui.painter().rect_filled(rect, r, bg);
        }
        if active_t > 0.05 {
            ui.painter().rect_stroke(
                rect,
                r,
                Stroke::new(1.0_f32, with_alpha(p.accent, (active_t * 210.0) as u8)),
                StrokeKind::Inside,
            );
        }

        let title_col = lerp_color(p.text_primary, p.selection_text, active_t);
        let meta_col = lerp_color(p.text_muted, p.selection_text, active_t * 0.65);

        let meta_galley = if !meta.is_empty() {
            Some(ui.painter().layout_no_wrap(meta.to_owned(), FontId::monospace(10.0), meta_col))
        } else {
            None
        };
        let meta_w = meta_galley.as_ref().map_or(0.0, |g| g.size().x + 10.0);
        let max_title_w = (rect.width() - 14.0 - meta_w).max(32.0);

        let title_clip = Rect::from_min_max(
            Pos2::new(rect.left() + 7.0, rect.top()),
            Pos2::new(rect.left() + 7.0 + max_title_w, rect.bottom()),
        );
        let painter = ui.painter().with_clip_rect(title_clip);
        painter.text(
            Pos2::new(rect.left() + 7.0, rect.center().y),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(11.5),
            title_col,
        );

        if let Some(mg) = meta_galley {
            ui.painter().galley(
                Pos2::new(rect.right() - 7.0 - mg.size().x, rect.center().y - mg.size().y * 0.5),
                mg,
                meta_col,
            );
        }
    }
    resp
}

/// Animated collapsible group header with smoothly rotating vector chevron (`100ms`).
pub fn dcc_group_header(
    ui: &mut Ui,
    dark: bool,
    id: Id,
    title: &str,
    count: Option<usize>,
    open: &mut bool,
) -> f32 {
    let p = theme::palette(dark);
    let width = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 23.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if resp.clicked() {
        *open = !*open;
    }

    let open_t = ui.ctx().animate_bool_with_time(id.with("open"), *open, MOTION_QUICK);
    let hover_t = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), MOTION_INSTANT);

    if ui.is_rect_visible(rect) {
        if hover_t > 0.01 {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(theme::CORNER_CONTROL),
                with_alpha(p.control_hover, (hover_t * 125.0) as u8),
            );
        }
        let chev_rect = icon_rect_centered(Pos2::new(rect.left() + 10.0, rect.center().y), 11.0);
        paint_icon(
            ui.painter(),
            chev_rect,
            Icon::Chevron(open_t),
            lerp_color(p.text_muted, p.text_primary, hover_t),
        );
        ui.painter().text(
            Pos2::new(rect.left() + 21.0, rect.center().y),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(11.5),
            lerp_color(p.text_muted, p.text_primary, 0.35 + hover_t * 0.65),
        );
        if let Some(n) = count {
            ui.painter().text(
                Pos2::new(rect.right() - 6.0, rect.center().y),
                Align2::RIGHT_CENTER,
                format!("{n}"),
                FontId::monospace(10.0),
                p.text_muted,
            );
        }
    }
    open_t
}
