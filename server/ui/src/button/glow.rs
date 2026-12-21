//! Свечение primary-кнопки (#2551 S1, вынесено из button.rs под
//! размерный канон, #2654 S9).

use crate::theme;
use egui::{CornerRadius, Stroke};

/// Свечение primary-кнопки (#2551 S1, #2937 S1): тень эталона
/// `0 0 20px rgba(143,209,181,0.28)` только на hover; геометрия —
/// общая таблица `halo_bands` (пик 71 ≈ 0.28·255), прежняя таблица
/// трёх перекрывающихся слоёв заменена ею.
pub(super) fn primary_hover_glow(ui: &egui::Ui, resp: &egui::Response) {
    if !resp.hovered() {
        return;
    }
    for (expand, width, alpha) in crate::widgets::halo_bands(71) {
        ui.painter().rect_stroke(
            resp.rect.expand(expand),
            CornerRadius::same(theme::RADIUS_CONTAINER + 5),
            Stroke::new(width, theme::alpha(theme::MINT, alpha)),
            egui::StrokeKind::Inside,
        );
    }
}
