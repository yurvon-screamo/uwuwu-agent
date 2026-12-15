//! Строки списка секретов (#2507, пересборка #2551 S6): карточка во
//! всю ширину колонки; первая строка — имя + пилюля значения +
//! действия справа, вторая — описание. Узкая форма эталона
//! (secrets_mobile) — та же двухстрочная структура компактно:
//! действия только иконками.

use super::app::App;
use crate::api::SecretRow;
use crate::theme;
use crate::widgets;
use egui::RichText;

/// Кегли строк секрета (#2551 S6) — дробные, подогнаны под строку
/// эталона; вне шкалы кеглей.
const KEY_SIZE: f32 = 13.5;
const KEY_SIZE_NARROW: f32 = 12.5;
const SECRET_META_SIZE: f32 = 11.5;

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
                    .fill(theme::SURFACE_LOW)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                    .inner_margin(theme::inset_all(theme::SPACE_14))
                    .show(ui, |ui| {
                        // Карточка во всю ширину (#2551 S6): без явной
                        // ширины Frame сжимался по контенту (~60% на
                        // мобильной ширине) — дефект аудита.
                        ui.set_width(ui.available_width());
                        self.secret_row_body(ui, row, &mut action);
                    });
            },
        );
        action
    }

    fn secret_row_body(&self, ui: &mut egui::Ui, row: &SecretRow, action: &mut SecretAction) {
        let narrow = ui.available_width() < 620.0;
        self.secret_first_row(ui, row, action, narrow);
        if let Some(desc) = &row.description {
            if !desc.is_empty() {
                ui.add_space(theme::SPACE_4);
                if narrow {
                    ui.add(
                        egui::Label::new(
                            RichText::new(widgets::soft_breaks(desc)).color(theme::TEXT_DIM),
                        )
                        .truncate(),
                    );
                } else {
                    widgets::wrap_label(
                        ui,
                        RichText::new(widgets::soft_breaks(desc)).color(theme::TEXT_DIM),
                    );
                }
            }
        }
    }

    /// Первая строка эталона: имя bold моноширинно, пилюля значения
    /// в рамке следом, действия прижаты вправо.
    fn secret_first_row(
        &self,
        ui: &mut egui::Ui,
        row: &SecretRow,
        action: &mut SecretAction,
        narrow: bool,
    ) {
        ui.horizontal(|ui| {
            if narrow {
                // Узкая строка (#2551 S6): имя обрезается, иначе
                // ряд действий переполнял пилюлю значения.
                ui.spacing_mut().item_spacing.x = theme::SPACE_4;
                ui.add(
                    egui::Label::new(
                        RichText::new(widgets::soft_breaks(&row.key))
                            .monospace()
                            .size(KEY_SIZE_NARROW)
                            .strong()
                            .color(theme::TEXT),
                    )
                    .truncate(),
                );
            } else {
                ui.label(
                    RichText::new(widgets::soft_breaks(&row.key))
                        .monospace()
                        .size(KEY_SIZE)
                        .strong()
                        .color(theme::TEXT),
                );
            }
            self.secret_value_pill(ui, row, narrow);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if narrow {
                    self.secret_actions_icons(ui, row, action);
                } else {
                    self.secret_actions_wide(ui, row, action);
                }
            });
        });
    }

    /// Пилюля значения в рамке рядом с именем (маска точками или
    /// показанное значение, одна строка с обрезкой; на узкой
    /// строке маска короче — ряд действий не переполняется).
    fn secret_value_pill(&self, ui: &mut egui::Ui, row: &SecretRow, narrow: bool) {
        let text = match self.revealed.get(&row.key) {
            Some(v) => widgets::soft_breaks(v),
            None => {
                if narrow {
                    "••••••••".to_string()
                } else {
                    "••••••••••••".to_string()
                }
            }
        };
        egui::Frame::new()
            .fill(theme::FIELD_BG)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG))
            .inner_margin(theme::inset(theme::SPACE_8, theme::SPACE_2))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(text)
                            .monospace()
                            .size(SECRET_META_SIZE)
                            .color(theme::TEXT_DIM),
                    )
                    .truncate(),
                );
            });
    }

    /// Действия широкой строки эталона: глаз+Показать/Скрыть,
    /// копия+Копировать, разделитель, карандаш, корзина. Порядок
    /// добавления — справа налево (layout right_to_left).
    fn secret_actions_wide(&self, ui: &mut egui::Ui, row: &SecretRow, action: &mut SecretAction) {
        let shown = self.revealed.contains_key(&row.key);
        if crate::icons::icon_button(ui, true, &format!("Удалить секрет: {}", row.key))
        {
            *action = SecretAction::Delete;
        }
        if crate::icons::icon_button(ui, false, &format!("Редактировать секрет: {}", row.key))
        {
            *action = SecretAction::Edit;
        }
        // Вертикальный разделитель перед правкой/удалением.
        let (sep_rect, _) = ui.allocate_exact_size(egui::vec2(1.0, 14.0), egui::Sense::hover());
        ui.painter().line_segment(
            [
                sep_rect.center_top(),
                egui::pos2(sep_rect.center().x, sep_rect.bottom()),
            ],
            egui::Stroke::new(1.0, theme::BORDER),
        );
        ui.add_space(theme::SPACE_4);
        // Копировать и Показать/Скрыть — единые виджеты «иконка+текст»
        // с одним доступным именем (#2551 S6).
        if crate::icons::copy_text_button(
            ui,
            "Копировать",
            &format!("Копировать секрет: {}", row.key),
        ) {
            *action = SecretAction::Copy;
        }
        if shown {
            if crate::icons::reveal_toggle_button(
                ui,
                true,
                "Скрыть",
                &format!("Скрыть секрет: {}", row.key),
            ) {
                *action = SecretAction::Hide;
            }
        } else if crate::icons::reveal_toggle_button(
            ui,
            false,
            "Показать",
            &format!("Показать секрет: {}", row.key),
        ) {
            *action = SecretAction::Reveal;
        }
    }

    /// Действия узкой строки эталона (secrets_mobile): только
    /// иконки — глаз, копия, карандаш, корзина.
    fn secret_actions_icons(&self, ui: &mut egui::Ui, row: &SecretRow, action: &mut SecretAction) {
        ui.spacing_mut().item_spacing.x = theme::SPACE_2;
        let shown = self.revealed.contains_key(&row.key);
        if crate::icons::icon_button(ui, true, &format!("Удалить секрет: {}", row.key))
        {
            *action = SecretAction::Delete;
        }
        if crate::icons::icon_button(ui, false, &format!("Редактировать секрет: {}", row.key))
        {
            *action = SecretAction::Edit;
        }
        if crate::icons::copy_icon_button(ui, &format!("Копировать секрет: {}", row.key))
        {
            *action = SecretAction::Copy;
        }
        if shown {
            if crate::icons::eye_button_named(ui, true, &format!("Скрыть секрет: {}", row.key))
            {
                *action = SecretAction::Hide;
            }
        } else if crate::icons::eye_button_named(
            ui,
            false,
            &format!("Показать секрет: {}", row.key),
        ) {
            *action = SecretAction::Reveal;
        }
    }
}
