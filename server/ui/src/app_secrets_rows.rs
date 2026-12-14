//! Строки списка секретов (#2507): карточка строки во всю ширину
//! колонки, действия справа (широкая форма) или под значением
//! (узкая форма макета).

use super::app::App;
use crate::api::SecretRow;
use crate::theme;
use crate::widgets;
use egui::RichText;

pub(crate) enum SecretAction {
    None,
    Reveal,
    Hide,
    Copy,
    Edit,
    Delete,
}

impl App {
    pub(crate) fn secret_row(&self, ui: &mut egui::Ui, row: &SecretRow) -> SecretAction {
        let mut action = SecretAction::None;
        let w = ui.available_width();
        ui.allocate_ui_with_layout(
            egui::vec2(w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                egui::Frame::new()
                    .fill(theme::alpha(theme::SURFACE_LOW, 175))
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        self.secret_row_body(ui, row, &mut action);
                    });
            },
        );
        ui.add_space(10.0);
        action
    }

    fn secret_row_body(&self, ui: &mut egui::Ui, row: &SecretRow, action: &mut SecretAction) {
        if ui.available_width() < 620.0 {
            self.secret_row_narrow(ui, row, action);
        } else {
            self.secret_row_wide(ui, row, action);
        }
    }

    fn secret_row_wide(&self, ui: &mut egui::Ui, row: &SecretRow, action: &mut SecretAction) {
        ui.horizontal(|ui| {
            crate::icons::key_icon(ui, 24.0);
            ui.add_space(6.0);
            self.secret_key_label(ui, row);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.secret_actions(ui, row, action);
            });
        });
        ui.add_space(4.0);
        self.secret_desc_and_value(ui, row);
    }

    fn secret_row_narrow(&self, ui: &mut egui::Ui, row: &SecretRow, action: &mut SecretAction) {
        ui.horizontal(|ui| {
            crate::icons::key_icon(ui, 24.0);
            ui.add_space(6.0);
            self.secret_key_label(ui, row);
        });
        ui.add_space(4.0);
        self.secret_desc_and_value(ui, row);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| self.secret_actions(ui, row, action));
    }

    fn secret_key_label(&self, ui: &mut egui::Ui, row: &SecretRow) {
        widgets::wrap_label(
            ui,
            RichText::new(widgets::soft_breaks(&row.key))
                .monospace()
                .size(16.0)
                .strong()
                .color(theme::TEXT),
        );
    }

    fn secret_desc_and_value(&self, ui: &mut egui::Ui, row: &SecretRow) {
        if let Some(desc) = &row.description {
            if !desc.is_empty() {
                widgets::wrap_label(
                    ui,
                    RichText::new(widgets::soft_breaks(desc)).color(theme::TEXT_DIM),
                );
                ui.add_space(4.0);
            }
        }
        match self.revealed.get(&row.key) {
            Some(value) => {
                widgets::wrap_label(
                    ui,
                    RichText::new(widgets::soft_breaks(value))
                        .monospace()
                        .color(theme::TEXT),
                );
            }
            None => {
                ui.label(RichText::new("••••••••").color(theme::TEXT_DIM));
            }
        }
    }

    fn secret_actions(&self, ui: &mut egui::Ui, row: &SecretRow, action: &mut SecretAction) {
        let shown = self.revealed.contains_key(&row.key);
        if crate::icons::icon_button(ui, true, &format!("Удалить секрет: {}", row.key))
        {
            *action = SecretAction::Delete;
        }
        if crate::icons::icon_button(ui, false, &format!("Редактировать секрет: {}", row.key))
        {
            *action = SecretAction::Edit;
        }
        if shown {
            if widgets::text_button_named(
                ui,
                RichText::new("Копировать").color(theme::MINT),
                &format!("Копировать секрет: {}", row.key),
            ) {
                *action = SecretAction::Copy;
            }
            if widgets::text_button_named(
                ui,
                RichText::new("Скрыть").color(theme::TEXT),
                &format!("Скрыть секрет: {}", row.key),
            ) {
                *action = SecretAction::Hide;
            }
        } else if widgets::text_button_named(
            ui,
            RichText::new("Показать").color(theme::TEXT),
            &format!("Показать секрет: {}", row.key),
        ) {
            *action = SecretAction::Reveal;
        }
    }
}
