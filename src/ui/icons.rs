//! Crisp 18x18-grid vector icons modeled after PSD2Live's `IconPen` system,
//! rendered directly with `egui::Painter` at any HiDPI scale factor.

use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, Vec2};

#[derive(Clone, Copy, Debug)]
pub enum Icon {
    FolderOpen,
    Grid,
    Play,
    Pause,
    Reset,
    Fit,
    Pin(bool),
    BgSolidDark,
    BgSolidLight,
    BgChecker,
    BgTransparent,
    Check,
    Sliders,
    Search,
    Sun,
    Moon,
    Close,
    Chevron(f32), // 0.0 = right, 1.0 = down
    Info,
    Copy,
    ExternalFolder,
    Reload,
    Eye,
    Filter,
    SortAsc,
    SortDesc,
    NewWindow,
}

/// Paints `icon` centered inside `rect` using the 18-unit virtual grid.
pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, tint: Color32) {
    let side = rect.width().min(rect.height());
    let origin = Pos2::new(rect.center().x - side * 0.5, rect.center().y - side * 0.5);
    let s = side / 18.0;
    let pt = |x: f32, y: f32| Pos2::new(origin.x + x * s, origin.y + y * s);
    let stroke = Stroke::new((1.45 * s).max(1.15), tint);
    let fine = Stroke::new((1.15 * s).max(1.0), tint);

    match icon {
        Icon::FolderOpen => {
            let outline = vec![
                pt(2.2, 5.2),
                pt(2.2, 14.2),
                pt(15.8, 14.2),
                pt(15.8, 6.6),
                pt(9.2, 6.6),
                pt(7.6, 4.4),
                pt(2.8, 4.4),
                pt(2.2, 5.2),
            ];
            painter.add(Shape::closed_line(outline, stroke));
            painter.line_segment([pt(2.2, 8.2), pt(15.8, 8.2)], fine);
        }
        Icon::Grid => {
            let r = CornerRadius::same((1.2 * s).round().max(1.0) as u8);
            for (x0, y0) in [(2.8, 2.8), (10.2, 2.8), (2.8, 10.2), (10.2, 10.2)] {
                let cell = Rect::from_min_max(pt(x0, y0), pt(x0 + 5.0, y0 + 5.0));
                painter.rect_stroke(cell, r, stroke, egui::StrokeKind::Inside);
            }
        }
        Icon::Play => {
            let tri = vec![pt(5.4, 3.6), pt(14.8, 9.0), pt(5.4, 14.4)];
            painter.add(Shape::convex_polygon(tri, tint, Stroke::NONE));
        }
        Icon::Pause => {
            let r = CornerRadius::same((1.2 * s).round().max(1.0) as u8);
            painter.rect_filled(Rect::from_min_max(pt(4.6, 3.8), pt(7.8, 14.2)), r, tint);
            painter.rect_filled(Rect::from_min_max(pt(10.2, 3.8), pt(13.4, 14.2)), r, tint);
        }
        Icon::Reset => {
            // 250-degree arc + arrowhead
            let center = pt(9.0, 9.2);
            let rad = 5.4 * s;
            let segs = 18;
            let mut pts = Vec::with_capacity(segs + 1);
            let start = -140.0f32.to_radians();
            let sweep = 265.0f32.to_radians();
            for i in 0..=segs {
                let a = start + sweep * (i as f32 / segs as f32);
                pts.push(Pos2::new(center.x + a.cos() * rad, center.y + a.sin() * rad));
            }
            painter.add(Shape::line(pts, stroke));
            // Arrowhead at start
            let tip = Pos2::new(center.x + start.cos() * rad, center.y + start.sin() * rad);
            painter.line_segment([tip, Pos2::new(tip.x + 3.4 * s, tip.y - 0.6 * s)], stroke);
            painter.line_segment([tip, Pos2::new(tip.x + 0.5 * s, tip.y + 3.4 * s)], stroke);
        }
        Icon::Fit => {
            // 4 crisp corner brackets
            let corners = [
                (pt(3.0, 6.4), pt(3.0, 3.0), pt(6.4, 3.0)),
                (pt(11.6, 3.0), pt(15.0, 3.0), pt(15.0, 6.4)),
                (pt(15.0, 11.6), pt(15.0, 15.0), pt(11.6, 15.0)),
                (pt(6.4, 15.0), pt(3.0, 15.0), pt(3.0, 11.6)),
            ];
            for (a, b, c) in corners {
                painter.add(Shape::line(vec![a, b, c], stroke));
            }
        }
        Icon::Pin(pinned) => {
            // Classic upright pushpin (图钉): flat cap, tapered barrel, wide flange, crisp needle.
            let body = vec![
                pt(5.4, 2.8),
                pt(12.6, 2.8),
                pt(11.4, 4.5),
                pt(12.0, 9.4),
                pt(14.0, 10.6),
                pt(4.0, 10.6),
                pt(6.0, 9.4),
                pt(6.6, 4.5),
            ];
            if pinned {
                painter.add(Shape::convex_polygon(
                    vec![pt(5.4, 2.8), pt(12.6, 2.8), pt(11.6, 4.6), pt(6.4, 4.6)],
                    tint,
                    Stroke::NONE,
                ));
                painter.add(Shape::convex_polygon(
                    vec![pt(6.6, 4.4), pt(11.4, 4.4), pt(12.2, 9.6), pt(5.8, 9.6)],
                    tint,
                    Stroke::NONE,
                ));
                painter.rect_filled(
                    Rect::from_min_max(pt(3.8, 9.2), pt(14.2, 11.0)),
                    CornerRadius::same(1),
                    tint,
                );
            } else {
                painter.add(Shape::closed_line(body, stroke));
            }
            // Crisp vertical needle tip
            painter.line_segment([pt(9.0, 10.6), pt(9.0, 15.8)], stroke);
        }
        Icon::BgSolidDark => {
            let box_r = Rect::from_min_max(pt(2.6, 2.6), pt(15.4, 15.4));
            painter.rect_filled(box_r, CornerRadius::same(2), Color32::from_rgb(0x1E, 0x1F, 0x22));
            painter.rect_stroke(box_r, CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
        }
        Icon::BgSolidLight => {
            let box_r = Rect::from_min_max(pt(2.6, 2.6), pt(15.4, 15.4));
            painter.rect_filled(box_r, CornerRadius::same(2), Color32::from_rgb(0xE8, 0xEA, 0xED));
            painter.rect_stroke(box_r, CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
        }
        Icon::BgChecker => {
            let box_r = Rect::from_min_max(pt(2.6, 2.6), pt(15.4, 15.4));
            let soft = Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 155);
            painter.rect_filled(Rect::from_min_max(pt(3.4, 3.4), pt(9.0, 9.0)), 0.0, soft);
            painter.rect_filled(Rect::from_min_max(pt(9.0, 9.0), pt(14.6, 14.6)), 0.0, soft);
            painter.rect_stroke(box_r, CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
        }
        Icon::BgTransparent => {
            // Empty outline box with subtle diagonal slash — matches CanvasBackgroundKind.TRANSPARENT
            let box_r = Rect::from_min_max(pt(2.6, 2.6), pt(15.4, 15.4));
            painter.rect_stroke(box_r, CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
            let soft = Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 130);
            painter.line_segment([pt(4.2, 13.8), pt(13.8, 4.2)], Stroke::new(fine.width, soft));
        }
        Icon::Check => {
            painter.add(Shape::line(
                vec![pt(3.6, 9.4), pt(7.4, 13.2), pt(14.6, 5.0)],
                stroke,
            ));
        }
        Icon::Sliders => {
            // 3 horizontal slider tracks with offset knobs
            for (y, kx) in [(4.8, 11.4), (9.0, 6.6), (13.2, 11.8)] {
                painter.line_segment([pt(2.6, y), pt(15.4, y)], fine);
                painter.circle_filled(pt(kx, y), 1.9 * s, tint);
            }
        }
        Icon::Search => {
            painter.circle_stroke(pt(7.8, 7.8), 4.6 * s, stroke);
            painter.line_segment([pt(11.3, 11.3), pt(15.2, 15.2)], Stroke::new((1.75 * s).max(1.3), tint));
        }
        Icon::Sun => {
            painter.circle_stroke(pt(9.0, 9.0), 3.2 * s, stroke);
            for k in 0..8 {
                let a = (k as f32) * std::f32::consts::FRAC_PI_4;
                let c = pt(9.0, 9.0);
                let p0 = Pos2::new(c.x + a.cos() * 5.2 * s, c.y + a.sin() * 5.2 * s);
                let p1 = Pos2::new(c.x + a.cos() * 6.8 * s, c.y + a.sin() * 6.8 * s);
                painter.line_segment([p0, p1], fine);
            }
        }
        Icon::Moon => {
            let center = pt(9.4, 9.0);
            let rad = 5.4 * s;
            let mut pts = Vec::new();
            for i in 0..=16 {
                let a = (-55.0 + 250.0 * (i as f32 / 16.0)).to_radians();
                pts.push(Pos2::new(center.x + a.cos() * rad, center.y + a.sin() * rad));
            }
            painter.add(Shape::line(pts, stroke));
            let c2 = pt(11.8, 7.6);
            let mut inner = Vec::new();
            for i in 0..=10 {
                let a = (115.0 + 130.0 * (i as f32 / 10.0)).to_radians();
                inner.push(Pos2::new(c2.x + a.cos() * (3.6 * s), c2.y + a.sin() * (3.6 * s)));
            }
            painter.add(Shape::line(inner, fine));
        }
        Icon::Close => {
            painter.line_segment([pt(4.6, 4.6), pt(13.4, 13.4)], stroke);
            painter.line_segment([pt(13.4, 4.6), pt(4.6, 13.4)], stroke);
        }
        Icon::Chevron(open_t) => {
            let angle = open_t.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
            let (sin_a, cos_a) = angle.sin_cos();
            let c = pt(9.0, 9.0);
            let rot = |dx: f32, dy: f32| {
                let rx = dx * cos_a - dy * sin_a;
                let ry = dx * sin_a + dy * cos_a;
                Pos2::new(c.x + rx * s, c.y + ry * s)
            };
            painter.add(Shape::line(
                vec![rot(-2.0, -3.8), rot(2.4, 0.0), rot(-2.0, 3.8)],
                stroke,
            ));
        }
        Icon::Info => {
            painter.circle_stroke(pt(9.0, 9.0), 6.2 * s, stroke);
            painter.circle_filled(pt(9.0, 5.8), 1.05 * s, tint);
            painter.line_segment([pt(9.0, 8.2), pt(9.0, 12.6)], stroke);
        }
        Icon::Copy => {
            let r = CornerRadius::same((1.4 * s).round().max(1.0) as u8);
            // Back rectangle (top-left L-frame so it doesn't bleed inside front rect)
            painter.add(Shape::line(
                vec![
                    pt(5.8, 12.4),
                    pt(3.6, 12.4),
                    pt(3.6, 3.6),
                    pt(11.6, 3.6),
                    pt(11.6, 5.8),
                ],
                fine,
            ));
            let front = Rect::from_min_max(pt(6.2, 6.2), pt(14.4, 14.4));
            painter.rect_stroke(front, r, stroke, egui::StrokeKind::Inside);
        }
        Icon::ExternalFolder => {
            // Compact open box + diagonal up-right arrow
            painter.add(Shape::line(
                vec![
                    pt(9.4, 4.2),
                    pt(3.8, 4.2),
                    pt(3.8, 14.2),
                    pt(13.8, 14.2),
                    pt(13.8, 8.6),
                ],
                stroke,
            ));
            painter.line_segment([pt(8.6, 9.4), pt(14.6, 3.4)], stroke);
            painter.add(Shape::line(
                vec![pt(10.6, 3.4), pt(14.6, 3.4), pt(14.6, 7.4)],
                stroke,
            ));
        }
        Icon::Reload => {
            // Clockwise 265-degree arc + arrowhead at top-right
            let center = pt(9.0, 9.0);
            let rad = 5.4 * s;
            let segs = 18;
            let mut pts = Vec::with_capacity(segs + 1);
            let start = -40.0f32.to_radians();
            let sweep = -265.0f32.to_radians();
            for i in 0..=segs {
                let a = start + sweep * (i as f32 / segs as f32);
                pts.push(Pos2::new(center.x + a.cos() * rad, center.y + a.sin() * rad));
            }
            painter.add(Shape::line(pts, stroke));
            let tip = Pos2::new(center.x + start.cos() * rad, center.y + start.sin() * rad);
            painter.line_segment([tip, Pos2::new(tip.x - 3.3 * s, tip.y - 0.6 * s)], stroke);
            painter.line_segment([tip, Pos2::new(tip.x - 0.5 * s, tip.y - 3.4 * s)], stroke);
        }
        Icon::Eye => {
            let segs = 12;
            let mut top = Vec::with_capacity(segs + 1);
            let mut bot = Vec::with_capacity(segs + 1);
            for i in 0..=segs {
                let t = i as f32 / segs as f32;
                let x = 2.4 + 13.2 * t;
                let arch = (t * std::f32::consts::PI).sin() * 4.4;
                top.push(pt(x, 9.0 - arch));
                bot.push(pt(x, 9.0 + arch));
            }
            painter.add(Shape::line(top, stroke));
            painter.add(Shape::line(bot, stroke));
            painter.circle_filled(pt(9.0, 9.0), 2.0 * s, tint);
        }
        Icon::Filter => {
            let funnel = vec![
                pt(2.8, 3.8),
                pt(15.2, 3.8),
                pt(10.6, 9.2),
                pt(10.6, 14.4),
                pt(7.4, 13.0),
                pt(7.4, 9.2),
            ];
            painter.add(Shape::closed_line(funnel, stroke));
        }
        Icon::SortAsc => {
            // 3 progressive-width bars (short -> long top to bottom) + crisp upward arrow
            painter.line_segment([pt(2.6, 4.8), pt(6.6, 4.8)], stroke);
            painter.line_segment([pt(2.6, 9.0), pt(8.4, 9.0)], stroke);
            painter.line_segment([pt(2.6, 13.2), pt(10.2, 13.2)], stroke);
            painter.line_segment([pt(13.6, 3.8), pt(13.6, 14.2)], stroke);
            painter.add(Shape::line(
                vec![pt(11.1, 6.4), pt(13.6, 3.8), pt(16.1, 6.4)],
                stroke,
            ));
        }
        Icon::SortDesc => {
            // 3 progressive-width bars (long -> short top to bottom) + crisp downward arrow
            painter.line_segment([pt(2.6, 4.8), pt(10.2, 4.8)], stroke);
            painter.line_segment([pt(2.6, 9.0), pt(8.4, 9.0)], stroke);
            painter.line_segment([pt(2.6, 13.2), pt(6.6, 13.2)], stroke);
            painter.line_segment([pt(13.6, 3.8), pt(13.6, 14.2)], stroke);
            painter.add(Shape::line(
                vec![pt(11.1, 11.6), pt(13.6, 14.2), pt(16.1, 11.6)],
                stroke,
            ));
        }
        Icon::NewWindow => {
            // Window frame with subtle header bar + crisp up-right launch arrow
            painter.add(Shape::line(
                vec![
                    pt(9.2, 3.8),
                    pt(3.4, 3.8),
                    pt(3.4, 14.4),
                    pt(14.4, 14.4),
                    pt(14.4, 8.8),
                ],
                stroke,
            ));
            painter.line_segment([pt(3.4, 6.8), pt(8.8, 6.8)], fine);
            painter.line_segment([pt(8.8, 9.2), pt(14.8, 3.2)], stroke);
            painter.add(Shape::line(
                vec![pt(10.8, 3.2), pt(14.8, 3.2), pt(14.8, 7.2)],
                stroke,
            ));
        }
    }
}

pub fn icon_rect_centered(center: Pos2, size: f32) -> Rect {
    Rect::from_center_size(center, Vec2::splat(size))
}
