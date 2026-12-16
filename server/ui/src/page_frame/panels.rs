//! Панели и шапка приложения (#2654 S9: вынесено из page_frame.rs
//! под размерный канон 200 строк; реэкспорт — из page_frame).

use super::{ROW_H, ROW_WRAP_GAP, TOP_BAR_ROW_PAD};
use crate::page::{gutter, TITLE_SIZE};
use crate::theme;
use crate::widgets;

/// Заголовок страницы: [`TITLE_SIZE`], глитч-подпись либо обычный
/// заголовок эталона (secrets, public_docs — без `data-text`). Обычный
/// заголовок переносится явно: имя задачи бывает длинным, а в ряду
/// шапки (горизонтальная раскладка) метки egui сами не переносятся.
pub fn page_title(ui: &mut egui::Ui, text: &str, glitch: bool) {
    if glitch {
        widgets::glitch_title(ui, text, TITLE_SIZE, theme::TEXT);
    } else {
        widgets::wrap_label(ui, theme::heading(text, TITLE_SIZE, theme::TEXT));
    }
}

/// Карточка-оболочка экрана: поверхность, волосная рамка и радиус
/// контейнера — в одной точке (прежние panel_frame, wiki_card и
/// public_card были побайтно одинаковы). Поля по умолчанию — 16;
/// карточке с другим ритмом их задаёт сам экран поверх.
pub fn card_frame(fill: egui::Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
        .inner_margin(theme::inset_all(theme::SPACE_16))
}

/// Шапка приложения (h-12): непрозрачная поверхность, поле [`gutter`],
/// линия низа — штатный разделитель панели на её краю (свои линии
/// экранов давали вторую линию над краем). В одну строку — ряд
/// [`ROW_H`] в полях [`TOP_BAR_ROW_PAD`]; `stacked` (телефон, шапка
/// карточки) — ряды раскладывает сам контур через [`top_bar_row`].
pub fn top_bar<R>(
    ui: &mut egui::Ui,
    salt: &'static str,
    stacked: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let avail = ui.available_width();
    let pad_y = if stacked { 0.0 } else { TOP_BAR_ROW_PAD };
    egui::Panel::top(salt)
        .frame(
            egui::Frame::new()
                .fill(theme::SURFACE_LOW)
                .inner_margin(egui::Margin::symmetric(gutter(avail) as i8, pad_y as i8)),
        )
        .show(ui, |ui| {
            // Зазоры между рядами — явные поля [`top_bar_row`]: поток
            // панели (штатный item_spacing) ничего не добавляет.
            ui.spacing_mut().item_spacing.y = 0.0;
            if stacked {
                add(ui)
            } else {
                top_bar_row(ui, 0.0, add)
            }
        })
        .inner
}

/// Ряд контролов шапки: поле `pad_y`, строка [`ROW_H`] по центру высоты.
pub fn top_bar_row<R>(ui: &mut egui::Ui, pad_y: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(pad_y);
    let w = ui.available_width();
    let row = ui.scope(|ui| {
        // Перенос строк внутри ряда — с зазором (поток панели обнулён).
        ui.spacing_mut().item_spacing.y = ROW_WRAP_GAP;
        ui.allocate_ui_with_layout(
            egui::vec2(w, ROW_H),
            egui::Layout::left_to_right(egui::Align::Center),
            add,
        )
    });
    ui.add_space(pad_y);
    row.inner.inner
}
