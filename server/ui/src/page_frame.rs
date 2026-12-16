//! Рамка страницы: шапка страницы (заголовок, счётчик, действие,
//! разделитель) и шапка приложения. Числа — из [`crate::page`]
//! (брейки, поля, [`crate::page::PAD_TOP`], [`crate::page::TITLE_SIZE`]),
//! здесь — только зазоры самих шапок.

use crate::button::Btn;
use crate::page::{gutter, is_mobile, PAD_TOP, TITLE_SIZE};
use crate::theme;
use crate::widgets;
use egui::RichText;

/// Высота контролов шапки (первичная кнопка, interact_size темы) и
/// ряд под них.
pub const ROW_H: f32 = theme::CONTROL_H;

/// Шапка приложения h-12 эталона: ряд контролов в полях 7 (= h-12 −
/// ряд 34) / 2; телефонная вторая строка (вкладки, навигация) — ряд в
/// полях 3, итого 88 (pt-[88px] эталонов mobile).
pub const TOP_BAR_H: f32 = 48.0;
pub const TOP_BAR_ROW_PAD: f32 = 7.0;
pub const TOP_BAR_NAV_PAD: f32 = 3.0;
/// Зазор переносимых строк внутри ряда шапки.
const ROW_WRAP_GAP: f32 = theme::SPACE_4;

/// Заголовок ↔ счётчик (gap-3).
const TITLE_GAP: f32 = theme::SPACE_12;
/// Группа заголовка ↔ действие (gap-4).
const ACTION_GAP: f32 = theme::SPACE_16;
/// Строка заголовка ↔ разделитель (pb-4) и разделитель ↔ содержимое (mb-6).
const HEADER_PAD_BOTTOM: f32 = theme::SPACE_16;
const HEADER_GAP: f32 = theme::SPACE_24;
/// Мобильный eyebrow живёт в верхнем воздухе: минимум воздуха над ним,
/// строка + gap-1 до заголовка.
const EYEBROW_TOP: f32 = theme::SPACE_8;
const EYEBROW_GAP: f32 = theme::SPACE_4;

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

/// Шапка страницы: заголовок, счётчик, первичное действие и разделитель.
pub struct PageHead<'a> {
    pub title: &'a str,
    pub glitch: bool,
    /// Счётчик рядом с заголовком; `None` — пока нет данных.
    pub count_text: Option<String>,
    /// Счётчик нулевого списка — тёмной плашкой эталона пустых
    /// экранов (projects/devices/connections-empty: `px-2.5 py-0.5
    /// rounded bg-surface-container border`); ненулевой счётчик и
    /// экраны goals/schedule/secrets эталон держит plain-текстом.
    pub count_chip_zero: bool,
    /// Первичное действие (видимый текст, доступное имя).
    pub action: Option<(&'a str, &'a str)>,
    /// Мобильный eyebrow (глиф, текст) — только у экранов эталона
    /// с ним (goals_mobile, schedule_mobile); вносит воздух сверху,
    /// а не сдвиг заголовка.
    pub eyebrow: Option<(&'a str, &'a str)>,
    /// Разделитель под шапкой; у заголовка задачи эталон линии
    /// не имеет (#2654 S4).
    pub separator: bool,
    /// Действие шапки в одну строку с заголовком и на мобильной
    /// ширине (goals_mobile эталона: кнопка справа от «Цели»);
    /// прочие экраны на мобильной держат действие под заголовком.
    pub inline_action_mobile: bool,
    /// Действие шапки скрыто на мобильной ширине (кнопка живёт
    /// в мобильном топбаре приложения, #2654 S8).
    pub action_mobile_hidden: bool,
}

/// Рисует [`PageHead`]; возвращает клик по действию. На планшете и
/// десктопе действие прижато к правому краю колонки (`Sides`), на
/// телефоне стоит под заголовком у левого края (эталоны mobile).
pub fn page_header(ui: &mut egui::Ui, head: PageHead) -> bool {
    let flow_gap = ui.spacing().item_spacing.y;
    // Зазоры шапки — явные: между её блоками никакого потока.
    ui.spacing_mut().item_spacing.y = 0.0;
    let clicked = header_body(ui, head);
    ui.spacing_mut().item_spacing.y = flow_gap;
    clicked
}

fn header_body(ui: &mut egui::Ui, head: PageHead) -> bool {
    // Брейк — по ширине окна, как у полей и шапок: ширина колонки уже
    // меньше окна на два поля, и в полосе 620–668 решение разошлось бы.
    let mobile = is_mobile(ui.ctx().viewport_rect().width());
    if let Some((glyph, text)) = head.eyebrow.filter(|_| mobile) {
        // Строка eyebrow живёт в верхнем воздухе: высота меряется по
        // факту рендера, остаток воздуха добирается до неё — заголовок
        // всех экранов стоит на одной высоте.
        ui.add_space(EYEBROW_TOP);
        // Слот eyebrow точной высоты бюджета (20pt): живой ряд
        // выше (23–34pt по interact_size) сдвигал заголовок против
        // остальных экранов (#2654 S9, пин page_guides).
        const EYEBROW_H: f32 = 28.0;
        let slot_top = ui.cursor().min.y;
        let (eyebrow_rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), EYEBROW_H),
            egui::Sense::hover(),
        );
        let builder = egui::UiBuilder::new()
            .max_rect(eyebrow_rect)
            .layout(egui::Layout::top_down(egui::Align::Min));
        ui.scope_builder(builder, |ui| widgets::eyebrow(ui, glyph, text));
        // Остаток воздуха — по фактическому потреблению слота
        // (курсор до/после, #2654 S9): аллокация сжимается до
        // контента, и фикс-высота бюджета заголовок не держит.
        let consumed = ui.cursor().min.y - slot_top;
        let rest = PAD_TOP - EYEBROW_TOP - consumed - EYEBROW_GAP;
        ui.add_space(EYEBROW_GAP + rest.max(0.0));
    } else {
        ui.add_space(PAD_TOP);
    }
    let title_row = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.x = TITLE_GAP;
        page_title(ui, head.title, head.glitch);
        if let Some(count) = &head.count_text {
            if head.count_chip_zero && count.starts_with("0 ") {
                // Плашка счётчика пустого состояния (#2654 S1,
                // разворот plain #2607 по HTML *_empty эталонов).
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                    .inner_margin(theme::inset(theme::SPACE_10, theme::SPACE_2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(count)
                                .monospace()
                                .size(theme::TEXT_11)
                                .color(theme::TEXT_DIM),
                        );
                    });
            } else {
                // Счётчик эталона — font-label label-md mono (#2654 S1).
                ui.label(
                    RichText::new(count)
                        .monospace()
                        .size(theme::TEXT_11)
                        .color(theme::TEXT_DIM),
                );
            }
        }
    };
    let clicked = match head.action {
        Some((text, name)) if mobile && head.inline_action_mobile => {
            // Мобильная inline-ветка (#2654 S5): та же аллокация
            // ROW_H, что у стековой раскладки (верх заголовка не
            // сдвигается — пин page_guides), действие — у правого
            // края той же строки вместо строки под заголовком.
            let w = ui.available_width();
            ui.allocate_ui_with_layout(
                egui::vec2(w, ROW_H),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    title_row(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        Btn::new(text).name(name).show(ui)
                    })
                    .inner
                },
            )
            .inner
        }
        Some((text, name)) if !mobile => {
            egui::Sides::new()
                .height(ROW_H)
                .spacing(ACTION_GAP)
                .show(ui, title_row, |ui| Btn::new(text).name(name).show(ui))
                .1
        }
        _ => {
            let w = ui.available_width();
            ui.allocate_ui_with_layout(
                egui::vec2(w, ROW_H),
                egui::Layout::left_to_right(egui::Align::Center),
                title_row,
            );
            match head.action {
                Some((text, name)) if !head.action_mobile_hidden => {
                    ui.add_space(ACTION_GAP);
                    Btn::new(text).name(name).show(ui)
                }
                _ => false,
            }
        }
    };
    ui.add_space(HEADER_PAD_BOTTOM);
    if head.separator {
        ui.add(egui::Separator::default().spacing(1.0));
    }
    ui.add_space(HEADER_GAP);
    clicked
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
