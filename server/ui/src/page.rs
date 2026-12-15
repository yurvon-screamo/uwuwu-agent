//! Базовый лэйаут страницы: направляющие, общие всем экранам.
//!
//! Один источник геометрии страницы — брейки ширины, поля, ширина
//! колонки, страничный скролл; шапка страницы (заголовок, счётчик,
//! действие, разделитель) и шапка приложения — в `page_frame` и
//! перепроданы отсюда. Экран вызывает [`page_scroll`], [`page_header`]
//! и [`top_bar`] и не считает отступы сам: своя арифметика `add_space` в экранах расходила направляющие
//! при переключении — колонка липла к краю окна на 1024, верх
//! заголовка гулял, у каждой шапки была своя высота и вторая линия.
//!
//! Все числа — логические точки эталонных макетов Stitch
//! (`design/tailwind.config.js`, контейнер `max-w-5xl mx-auto px-4
//! sm:px-6 py-8`, шапка страницы `gap-4 mb-6 pb-4 border-b`, заголовок
//! `headline-lg`, шапка приложения `h-12`) и шкалы `design/DESIGN.md`
//! (gutter 16/24, space-md 16, space-lg 24, space-xl 32).

/// Ультра-узкий экран (board-300, #2531 S3): поля уже телефонных —
/// ряд вкладок шапки иначе не влезает.
pub const BP_TINY: f32 = 340.0;
/// Телефон ↔ планшет: ниже шапки перестраиваются в две строки, действие
/// страницы уходит под заголовок.
pub const BP_MOBILE: f32 = 620.0;
/// Доска: две колонки сеткой на планшете, ниже — карусель колонок.
pub const BP_BOARD: f32 = 560.0;
/// Планшет: топбар карточки задачи в одну строку, вкладки шапки
/// компактные — ряд действий влезает по ширине.
pub const BP_TABLET: f32 = 700.0;
/// Десктоп: широкая раскладка экрана входа и колонки доски в ряд.
pub const BP_DESKTOP: f32 = 900.0;
/// Широкий экран: карточка задачи в две колонки «Ответы | Параметры».
pub const BP_WIDE: f32 = 1000.0;

/// Минимальная ширина колонки пилюль: уже — компактный кегль и кап в
/// два ряда.
pub const MIN_PILL_ROW: f32 = 170.0;
/// Минимальная ширина зоны виджета (не вьюпорт): карточки режима в
/// модалке идут в ряд, уже — стеком.
pub const MIN_MODAL_ROW: f32 = 400.0;
/// Минимальная ширина композера комментария: кнопка отправки в ряду
/// поля, уже — под ним.
pub const MIN_COMPOSER_ROW: f32 = 460.0;

/// Боковые поля (px-4 / sm:px-6) — общие для колонки страницы и шапок;
/// значения — ступени шкалы `theme::scale`.
pub const GUTTER_TINY: f32 = crate::theme::SPACE_8;
pub const GUTTER_MOBILE: f32 = crate::theme::SPACE_16;
pub const GUTTER: f32 = crate::theme::SPACE_24;

/// Воздух от шапки приложения до заголовка страницы (py-8).
pub const PAD_TOP: f32 = crate::theme::SPACE_32;

/// Кегль заголовка страницы (headline-lg).
pub const TITLE_SIZE: f32 = crate::theme::TEXT_24;

/// Зазор между блоками колонки — карточками списков (gap-3).
pub const BLOCK_GAP: f32 = crate::theme::SPACE_12;

pub use crate::page_frame::{
    card_frame, page_header, page_title, top_bar, top_bar_row, PageHead, ROW_H, TOP_BAR_H,
    TOP_BAR_NAV_PAD, TOP_BAR_ROW_PAD,
};

pub fn is_mobile(avail: f32) -> bool {
    avail < BP_MOBILE
}

/// Боковое поле страницы и шапки по ширине окна.
pub fn gutter(avail: f32) -> f32 {
    if avail < BP_TINY {
        GUTTER_TINY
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

/// Колонка с гарантированными полями: не уже полей и не шире капа —
/// на границе капа (окно 1024) прежняя колонка вставала впритык к краю.
pub fn column_width(avail: f32) -> f32 {
    (avail - 2.0 * gutter(avail))
        .max(0.0)
        .min(content_width(avail))
}

/// Центрированная колонка страницы: ширина [`column_width`], по центру
/// доступной ширины (раскладка по центру + `set_width`), содержимое —
/// от левого края колонки; между блоками — [`BLOCK_GAP`].
pub fn column<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let w = column_width(ui.available_width());
    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
        ui.set_width(w);
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = BLOCK_GAP;
            add(ui)
        })
        .inner
    })
    .inner
}

/// Страничный скролл у края окна с колонкой внутри (#2397-3, слово
/// владельца: общий скролл у края окна, не локальный у колонки).
pub fn page_scroll(ui: &mut egui::Ui, salt: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical()
        .id_salt(salt.to_string())
        .auto_shrink([false, false])
        .show(ui, |ui| column(ui, add));
}

#[cfg(test)]
mod tests {
    use super::{column_width, content_width, gutter};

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

    /// Колонка держит поля на любой ширине: на границе капа (окно
    /// 1024–1100) не липнет к краю, на широком окне равна капу.
    #[test]
    fn column_never_touches_window_edges() {
        let mut w = 280.0;
        while w <= 2600.0 {
            let col = column_width(w);
            assert!(
                col + 2.0 * gutter(w) <= w + 0.01,
                "ширина {w}: колонка {col} шире окна"
            );
            assert!(
                col <= content_width(w) + 0.01,
                "ширина {w}: колонка {col} шире капа"
            );
            w += 13.0;
        }
        assert_eq!(column_width(1024.0), 1024.0 - 2.0 * gutter(1024.0));
        assert_eq!(column_width(1920.0), 1150.0);
    }
}
