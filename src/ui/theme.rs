//! Exact PSD2Live editor design tokens (`CompactTheme.kt`, `Shapes.kt`, `AtlasToolbar.kt`).
//!
//! - Dark & Light palettes match `ToolColors.Dark` and `ToolColors.Light` verbatim.
//! - Corner radii: `CORNER_CONTROL = 4` (buttons/chips/inputs), `CORNER_PANEL = 6` (bars/panels).
//! - Spacing: `GAP = 4`, `MARGIN = 6`.
//! - No decorative dots or left vertical indicator bars.

use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke,
    Style, TextStyle, Visuals,
};
use std::path::Path;
use std::sync::Arc;

pub const CORNER_CONTROL: u8 = 4;
pub const CORNER_PANEL: u8 = 6;
pub const SPACING_GAP: f32 = 4.0;
pub const SPACING_MARGIN: f32 = 6.0;

#[derive(Clone, Copy, Debug)]
pub struct ToolPalette {
    pub panel_bg: Color32,
    pub panel_elevated: Color32,
    pub input_bg: Color32,
    pub control_bg: Color32,
    pub control_hover: Color32,
    pub control_active: Color32,
    pub border: Color32,
    pub border_hover: Color32,
    pub divider: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_text: Color32,
    pub selection: Color32,
    pub selection_text: Color32,
    pub highlight: Color32,
    pub text_primary: Color32,
    pub text_muted: Color32,
    pub checker_dark: [f32; 3],
    pub clear_window: [f32; 4],
}

pub const DARK_PALETTE: ToolPalette = ToolPalette {
    panel_bg: Color32::from_rgb(0x2B, 0x2D, 0x30),
    panel_elevated: Color32::from_rgb(0x32, 0x34, 0x38),
    input_bg: Color32::from_rgb(0x1E, 0x1F, 0x22),
    control_bg: Color32::from_rgb(0x39, 0x3B, 0x40),
    control_hover: Color32::from_rgb(0x45, 0x48, 0x4F),
    control_active: Color32::from_rgb(0x4E, 0x51, 0x58),
    border: Color32::from_rgb(0x3E, 0x41, 0x47),
    border_hover: Color32::from_rgb(0x5E, 0x62, 0x6B),
    divider: Color32::from_rgb(0x36, 0x38, 0x3D),
    accent: Color32::from_rgb(0x4B, 0x7E, 0xE8),
    accent_hover: Color32::from_rgb(0x5C, 0x8F, 0xF0),
    accent_text: Color32::WHITE,
    selection: Color32::from_rgb(0x2E, 0x43, 0x6E),
    selection_text: Color32::from_rgb(0xA8, 0xC7, 0xFA),
    highlight: Color32::from_rgb(0x4E, 0xC9, 0xB0),
    text_primary: Color32::from_rgb(0xDF, 0xE1, 0xE5),
    text_muted: Color32::from_rgb(0x86, 0x8A, 0x91),
    checker_dark: [0x30 as f32 / 255.0, 0x32 as f32 / 255.0, 0x36 as f32 / 255.0],
    clear_window: [0x1E as f32 / 255.0, 0x1F as f32 / 255.0, 0x22 as f32 / 255.0, 1.0],
};

pub const LIGHT_PALETTE: ToolPalette = ToolPalette {
    panel_bg: Color32::from_rgb(0xF7, 0xF8, 0xFA),
    panel_elevated: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    input_bg: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    control_bg: Color32::from_rgb(0xE6, 0xE8, 0xEC),
    control_hover: Color32::from_rgb(0xDD, 0xE0, 0xE5),
    control_active: Color32::from_rgb(0xD0, 0xD4, 0xDA),
    border: Color32::from_rgb(0xD3, 0xD6, 0xDB),
    border_hover: Color32::from_rgb(0xB6, 0xBB, 0xC4),
    divider: Color32::from_rgb(0xE2, 0xE4, 0xE8),
    accent: Color32::from_rgb(0x35, 0x74, 0xF0),
    accent_hover: Color32::from_rgb(0x4B, 0x86, 0xF5),
    accent_text: Color32::WHITE,
    selection: Color32::from_rgb(0xD4, 0xE2, 0xFF),
    selection_text: Color32::from_rgb(0x17, 0x4E, 0xA6),
    highlight: Color32::from_rgb(0x1F, 0x7A, 0x66),
    text_primary: Color32::from_rgb(0x1F, 0x23, 0x28),
    text_muted: Color32::from_rgb(0x6E, 0x73, 0x80),
    checker_dark: [0xDE as f32 / 255.0, 0xE1 as f32 / 255.0, 0xE6 as f32 / 255.0],
    clear_window: [0xE8 as f32 / 255.0, 0xEA as f32 / 255.0, 0xED as f32 / 255.0, 1.0],
};

pub fn palette(dark: bool) -> &'static ToolPalette {
    if dark {
        &DARK_PALETTE
    } else {
        &LIGHT_PALETTE
    }
}

fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

pub fn apply_theme(ctx: &egui::Context, dark: bool) {
    let p = palette(dark);

    let mut style = Style::default();
    style.interaction.tooltip_delay = 0.25;
    style.interaction.show_tooltips_only_when_still = false;
    style.spacing.item_spacing = egui::vec2(SPACING_GAP, SPACING_GAP);
    style.spacing.button_padding = egui::vec2(7.0, 3.0);
    style.spacing.slider_width = 128.0;
    style.spacing.interact_size = egui::vec2(28.0, 22.0);
    style.spacing.window_margin = Margin::same(8);
    style.spacing.scroll = egui::style::ScrollStyle::thin();

    style.text_styles = [
        (TextStyle::Heading, FontId::new(13.5, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(12.5, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(11.5, FontFamily::Monospace)),
        (TextStyle::Button, FontId::new(11.5, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(10.5, FontFamily::Proportional)),
    ]
    .into();

    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.panel_bg;
    v.window_fill = p.panel_bg;
    v.window_corner_radius = CornerRadius::same(CORNER_PANEL);
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.window_shadow = Shadow {
        offset: [0, 3],
        blur: 10,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 88 } else { 36 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 3],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 100 } else { 42 }),
    };
    v.extreme_bg_color = p.input_bg;
    v.faint_bg_color = p.panel_elevated;
    v.selection.bg_fill = p.selection;
    v.selection.stroke = Stroke::new(1.0_f32, p.accent);
    v.override_text_color = Some(p.text_primary);

    let r_ctrl = CornerRadius::same(CORNER_CONTROL);
    v.widgets.noninteractive.bg_fill = Color32::TRANSPARENT;
    v.widgets.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.divider);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_muted);
    v.widgets.noninteractive.corner_radius = r_ctrl;

    v.widgets.inactive.bg_fill = p.control_bg;
    v.widgets.inactive.weak_bg_fill = p.control_bg;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    v.widgets.inactive.corner_radius = r_ctrl;

    v.widgets.hovered.bg_fill = p.control_hover;
    v.widgets.hovered.weak_bg_fill = p.control_hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_hover);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    v.widgets.hovered.corner_radius = r_ctrl;

    v.widgets.active.bg_fill = p.control_active;
    v.widgets.active.weak_bg_fill = p.control_active;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    v.widgets.active.corner_radius = r_ctrl;

    v.widgets.open.bg_fill = p.control_hover;
    v.widgets.open.weak_bg_fill = p.control_hover;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.accent);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    v.widgets.open.corner_radius = r_ctrl;

    style.visuals = v;
    ctx.set_style(style);
}

/// `FloatingBar` chrome matching `AtlasToolbar.kt`: frosted surface that smoothly lifts
/// (`alpha` 0.80 -> 0.92 and border contrast) over `100ms` when hovered.
pub fn floating_bar_frame_lifted(dark: bool, lift_t: f32) -> egui::Frame {
    let p = palette(dark);
    let t = lift_t.clamp(0.0, 1.0);
    let alpha = if dark {
        (206.0 + 30.0 * t).round() as u8
    } else {
        (224.0 + 24.0 * t).round() as u8
    };
    let border = super::widgets::lerp_color(p.border, p.border_hover, t * 0.75);
    let blur = (6.0 + 6.0 * t).round() as u8;
    let shadow_a = if dark {
        (64.0 + 36.0 * t).round() as u8
    } else {
        (22.0 + 18.0 * t).round() as u8
    };
    egui::Frame::new()
        .fill(with_alpha(p.panel_bg, alpha))
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(CORNER_PANEL))
        .inner_margin(Margin::symmetric(5, 4))
        .shadow(Shadow {
            offset: [0, (2.0 + 2.0 * t).round() as i8],
            blur,
            spread: 0,
            color: Color32::from_black_alpha(shadow_a),
        })
}

pub fn floating_bar_frame(dark: bool) -> egui::Frame {
    floating_bar_frame_lifted(dark, 0.0)
}

/// Inspector / Card chrome matching `PanelChrome.kt`: `panelBackground`, 6px radius, 1px `border`.
pub fn panel_card_frame(dark: bool) -> egui::Frame {
    let p = palette(dark);
    egui::Frame::new()
        .fill(with_alpha(p.panel_bg, if dark { 240 } else { 246 }))
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(CORNER_PANEL))
        .inner_margin(Margin::same(8))
        .shadow(Shadow {
            offset: [0, 3],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(if dark { 88 } else { 32 }),
        })
}

/// `InspectorSectionBox` surface: subtle elevated card inside a panel.
pub fn section_box_frame(dark: bool) -> egui::Frame {
    let p = palette(dark);
    egui::Frame::new()
        .fill(p.panel_elevated)
        .stroke(Stroke::new(1.0_f32, p.divider))
        .corner_radius(CornerRadius::same(CORNER_CONTROL))
        .inner_margin(Margin::symmetric(8, 6))
}

/// Reads a single system CJK font on a background thread so cold start does zero disk I/O
/// on the main thread.
pub fn load_system_cjk_font_bytes() -> Option<Vec<u8>> {
    #[cfg(target_os = "windows")]
    let candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\YuGothM.ttc",
        r"C:\Windows\Fonts\malgun.ttf",
    ];
    #[cfg(target_os = "macos")]
    let candidates = [
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
    ];
    #[cfg(all(unix, not(target_os = "macos")))]
    let candidates = [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    ];

    for path_str in candidates {
        if let Ok(bytes) = std::fs::read(Path::new(path_str)) {
            return Some(bytes);
        }
    }
    None
}

pub fn attach_cjk_font(ctx: &egui::Context, bytes: Vec<u8>) {
    let mut defs = FontDefinitions::default();
    defs.font_data
        .insert("sys_cjk".to_owned(), Arc::new(FontData::from_owned(bytes)));
    if let Some(fam) = defs.families.get_mut(&FontFamily::Proportional) {
        fam.push("sys_cjk".to_owned());
    }
    if let Some(fam) = defs.families.get_mut(&FontFamily::Monospace) {
        fam.push("sys_cjk".to_owned());
    }
    ctx.set_fonts(defs);
}
