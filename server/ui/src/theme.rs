//! Токены «uwuwu Precision Dark» (DESIGN.md v2.3.0) в тему egui.

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

pub const BG: Color32 = Color32::from_rgb(0x0b, 0x0d, 0x0e);
pub const SURFACE_LOW: Color32 = Color32::from_rgb(0x11, 0x14, 0x16);
pub const SURFACE: Color32 = Color32::from_rgb(0x16, 0x1a, 0x1d);
pub const SURFACE_HIGH: Color32 = Color32::from_rgb(0x1e, 0x23, 0x27);
pub const SURFACE_HIGHEST: Color32 = Color32::from_rgb(0x26, 0x2c, 0x31);
pub const BORDER: Color32 = Color32::from_rgb(0x26, 0x2b, 0x30);
pub const TEXT: Color32 = Color32::from_rgb(0xed, 0xf0, 0xf3);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x9c, 0xa5, 0xaf);
pub const MINT: Color32 = Color32::from_rgb(0x8f, 0xd1, 0xb5);
pub const SKY: Color32 = Color32::from_rgb(0x7e, 0xb6, 0xf7);
pub const LAVENDER: Color32 = Color32::from_rgb(0xc4, 0xa5, 0xf5);
pub const ERROR: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "Inter".into(),
        FontData::from_static(include_bytes!("../Inter.ttf")).into(),
    );
    fonts.font_data.insert(
        "GeistMono".into(),
        FontData::from_static(include_bytes!("../GeistMono.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "Inter".into());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "GeistMono".into());
    ctx.set_fonts(fonts);

    let mut v = Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.faint_bg_color = SURFACE_LOW;
    v.extreme_bg_color = SURFACE_HIGHEST;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = MINT;
    v.selection.stroke = Stroke::new(1.0, Color32::from_rgb(0x08, 0x24, 0x19));
    v.widgets.noninteractive.bg_fill = SURFACE_LOW;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.inactive.bg_fill = SURFACE;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.inactive.corner_radius = CornerRadius::ZERO;
    v.widgets.hovered.bg_fill = SURFACE_HIGH;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, MINT);
    v.widgets.hovered.corner_radius = CornerRadius::ZERO;
    v.widgets.active.bg_fill = SURFACE_HIGHEST;
    v.widgets.active.bg_stroke = Stroke::new(1.0, MINT);
    v.widgets.active.corner_radius = CornerRadius::ZERO;
    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    ctx.set_visuals(v);
}
