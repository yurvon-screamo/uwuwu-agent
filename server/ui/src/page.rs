//! Базовый лэйаут страницы: направляющие, общие всем экранам.
//!
//! Один источник геометрии страницы — брейки ширины, поля, ширина
//! колонки, страничный скролл и шапка страницы (заголовок, счётчик,
//! действие, разделитель). Экран вызывает [`page_scroll`] и
//! [`page_header`] и не считает отступы сам: своя арифметика
//! `add_space` в экранах расходилась направляющими при переключении.
//!
//! Все числа — логические точки эталонных макетов Stitch
//! (`design/tailwind.config.js`, контейнер `max-w-5xl mx-auto px-4
//! sm:px-6 py-8`, шапка страницы `gap-4 mb-6 pb-4 border-b`, заголовок
//! `headline-lg`).

use crate::theme;
use crate::widgets;
use egui::RichText;

/// Ультра-узкий экран (board-300, #2531 S3): поля уже телефонных.
pub const BP_TINY: f32 = 340.0;
/// Телефон ↔ планшет: ниже — шапки в две строки, действие страницы
/// под заголовком.
pub const BP_MOBILE: f32 = 620.0;

/// Поля страницы: px-4 на телефоне, sm:px-6 от планшета.
pub const GUTTER_MOBILE: f32 = 16.0;
pub const GUTTER: f32 = 24.0;

/// Воздух от шапки приложения до заголовка страницы (py-8).
pub const PAD_TOP: f32 = 32.0;

/// Кегль заголовка страницы (headline-lg).
pub const TITLE_SIZE: f32 = 24.0;

/// Шапка приложения h-12 эталона и высота ряда её контролов.
pub const TOP_BAR_H: f32 = 48.0;
pub const TOP_BAR_ROW_H: f32 = 34.0;

/// Телефонная ширина: ниже [`BP_MOBILE`] шапки страниц и приложения
/// перестраиваются в две строки.
pub fn is_mobile(avail: f32) -> bool {
    avail < BP_MOBILE
}

/// Боковое поле страницы и шапки приложения: px-4 на телефоне,
/// sm:px-6 от планшета; на ультра-узком экране уже — иначе ряд вкладок
/// шапки не влезает (board-300, #2443).
pub fn gutter(avail: f32) -> f32 {
    if avail < BP_TINY {
        8.0
    } else if is_mobile(avail) {
        GUTTER_MOBILE
    } else {
        GUTTER
    }
}

/// Ширина контентной колонки под экран (#2400, скрин владельца: на
/// широком экране контент был островом 1024px по центру): кап растёт
/// с окном — 1024 на обычных ширинах, ~72% окна на широких, потолок
/// 1150 (D7 #2425, эталон wide), чтобы строки не становились длиннее.
pub fn content_width(avail: f32) -> f32 {
    let cap = (avail * 0.72).clamp(1024.0, 1150.0);
    avail.min(cap)
}

/// Центрированная колонка страниц «Цели»/«Расписание»/карточки внутри
/// единого страничного скролла (#2397-3, слово владельца: нужен только
/// общий скролл у края окна, а не локальный у колонки макета): сам
/// ScrollArea занимает всю ширину панели, его полоса — у края окна;
/// центрирование делается внутри скролла, ширина — [`content_width`].
pub fn page_scroll(ui: &mut egui::Ui, salt: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical()
        .id_salt(salt.to_string())
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let w = content_width(ui.available_width());
            // Боковые поля макета (#2531 S2): мобильные px-4 (16),
            // планшетные margin-tablet (24) — заголовки не липнут
            // к краям (было px-0 на projects/goals/schedule/docs).
            let avail = ui.available_width();
            let pad: f32 = if avail < 620.0 {
                16.0
            } else if avail < 1024.0 {
                24.0
            } else {
                0.0
            };
            let inner_w = (w - 2.0 * pad).max(120.0);
            let side = (((avail - w) / 2.0).max(0.0) + pad).max(0.0);
            ui.horizontal_top(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(inner_w);
                    // Зазор между карточками списков макета — 12px (S2 #2508).
                    ui.spacing_mut().item_spacing.y = 12.0;
                    add(ui);
                });
            });
        });
}

/// Шапка страницы списка: заголовок + серый счётчик plain-текстом
/// без синего бокса и eyebrow-ромбов (S2/S8 #2508), первичная кнопка.
pub struct PageHead<'a> {
    pub title: &'a str,
    pub count_text: String,
    pub button_text: &'a str,
    pub button_name: &'a str,
    /// Eyebrow мобильной шапки макета (глиф, текст); None — без него.
    pub eyebrow: Option<(&'a str, &'a str)>,
}

pub fn page_header(ui: &mut egui::Ui, h: PageHead) -> bool {
    let mut clicked = false;
    // Верхний воздух заголовка страницы эталона (#2551 S2): без него
    // заголовок десктопа лип к топбару.
    ui.add_space(16.0);
    // Мобильный eyebrow эталона (goals/schedule, #2531 S6): только
    // на узкой ширине, десктопные эталоны его не имеют.
    if ui.available_width() < 620.0 {
        if let Some((glyph, text)) = h.eyebrow {
            widgets::eyebrow(ui, glyph, text);
            ui.add_space(6.0);
        }
    }
    // Переносимый ряд (#2420, приём #2393): RTL-блок сам не
    // переносится — когда остаток строки уже кнопки, она наползает
    // на счётчик. Ширина кнопки меряется видимым button_text тем же
    // шрифтом, что рисует primary_button_named (fallback Button у
    // egui::Button), не доступным именем и не стилем Body. Константа
    // 4.0 в need — допуск на рамку кнопки; то же соглашение в
    // card.rs (card_header), здесь сверху добавлен item_spacing.x,
    // потому что кнопку здесь отделяет от счётчика именно он.
    let title_size = if ui.available_width() < 620.0 {
        24.0
    } else {
        26.0
    };
    ui.horizontal_wrapped(|ui| {
        widgets::glitch_title(ui, h.title, title_size, theme::TEXT);
        ui.label(RichText::new(&h.count_text).color(theme::TEXT_DIM));
        let font = egui::TextStyle::Button.resolve(ui.style());
        let text_w = ui.ctx().fonts_mut(|f| {
            f.layout_no_wrap(h.button_text.to_string(), font, egui::Color32::WHITE)
                .size()
                .x
        });
        let need = text_w + ui.spacing().button_padding.x * 2.0 + 4.0 + ui.spacing().item_spacing.x;
        // Остаток — от курсора: available_width внутри wrapped
        // ширину строки не даёт (урок #2393).
        let remaining = ui.max_rect().right() - ui.cursor().min.x;
        if remaining >= need {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                clicked = widgets::primary_button_named(ui, h.button_text, h.button_name);
            });
        } else {
            clicked = widgets::primary_button_named(ui, h.button_text, h.button_name);
        }
    });
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(4.0);
    clicked
}

#[cfg(test)]
mod tests {
    use super::content_width;

    #[test]
    fn content_width_adapts_to_screen() {
        // Мобильная и обычная ширины: контент на всю доступную.
        assert_eq!(content_width(390.0), 390.0);
        assert_eq!(content_width(1024.0), 1024.0);
        // 1440: кап 1036.8 — близко к прежнему макетному 1024.
        assert!((content_width(1440.0) - 1036.8).abs() < 0.1);
        // Широкие экраны: потолок макета (D7 #2421) — контент не
        // растягивается на весь 2560, колонка capped ~1150.
        assert_eq!(content_width(2560.0), 1150.0);
        assert_eq!(content_width(5120.0), 1150.0);
    }
}
