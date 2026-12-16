//! Свечение primary-кнопки (#2551 S1, вынесено из button.rs под
//! размерный канон, #2654 S9).

use crate::theme;
use egui::{CornerRadius, Stroke};

/// Слои свечения primary-кнопки (#2551 S1): тень эталона только на
/// hover; три полупрозрачные обводки приближают CSS box-shadow.
pub fn primary_glow_layers(hovered: bool) -> [(f32, f32, u8); 3] {
    if !hovered {
        return [(0.0, 0.0, 0); 3];
    }
    [(8.0, 6.0, 39), (5.0, 5.0, 66), (2.5, 4.0, 108)]
}

pub(super) fn primary_hover_glow(ui: &egui::Ui, resp: &egui::Response) {
    if !resp.hovered() {
        return;
    }
    for (expand, width, alpha) in primary_glow_layers(true) {
        ui.painter().rect_stroke(
            resp.rect.expand(expand),
            CornerRadius::same(theme::RADIUS_CONTAINER + 5),
            Stroke::new(width, theme::alpha(theme::MINT, alpha)),
            egui::StrokeKind::Inside,
        );
    }
}
