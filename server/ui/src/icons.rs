//! Пейтер-иконки макета (#2425): карандаш/корзина тонкими штрихами —
//! шрифтовые пиктограммы в egui не гарантированы. Выделено из widgets
//! ревью кода #2425: единственные вызывающие иконок строк — списки
//! целей и расписания (app_views).

use crate::theme;
use egui::{Align2, Color32, CornerRadius, Pos2, Sense, Stroke};

/// Иконочная кнопка строки макета (F1 #2421). Доступное имя —
/// подпись вызывающего (тесты кликают по нему).
pub fn icon_button(ui: &mut egui::Ui, delete: bool, name: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(24.0, 20.0), Sense::click());
    let resp = resp.accessible_name(name);
    let hovered = resp.hovered();
    let clicked = resp.clicked();
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    // Удаление при наведении — error (тихая кнопка макета #2415),
    // прочие иконки — mint.
    let color = if hovered {
        if delete {
            theme::ERROR
        } else {
            theme::MINT
        }
    } else {
        theme::TEXT_DIM
    };
    let stroke = Stroke::new(1.2, color);
    let p = ui.painter();
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x, rect.top() + y);
    if delete {
        // Корзина: ручка, крышка, корпус трапецией, две внутренние линии.
        p.line_segment([at(9.0, 3.0), at(15.0, 3.0)], stroke);
        p.line_segment([at(4.0, 6.0), at(20.0, 6.0)], stroke);
        p.line_segment([at(6.5, 6.0), at(8.0, 17.0)], stroke);
        p.line_segment([at(17.5, 6.0), at(16.0, 17.0)], stroke);
        p.line_segment([at(8.0, 17.0), at(16.0, 17.0)], stroke);
        p.line_segment([at(10.5, 9.0), at(11.0, 14.0)], stroke);
        p.line_segment([at(13.5, 9.0), at(13.0, 14.0)], stroke);
    } else {
        // Карандаш: корпус по диагонали, кончик, резинка на срезе.
        p.line_segment([at(7.0, 13.0), at(16.0, 4.0)], stroke);
        p.line_segment([at(9.0, 15.0), at(18.0, 6.0)], stroke);
        p.line_segment([at(16.0, 4.0), at(18.0, 6.0)], stroke);
        p.line_segment([at(7.0, 13.0), at(9.0, 15.0)], stroke);
        p.line_segment([at(7.0, 13.0), at(5.0, 17.0)], stroke);
        p.line_segment([at(9.0, 15.0), at(5.0, 17.0)], stroke);
    }
    clicked
}

/// Глаз поля пароля экрана входа (S3 #2508): миндаль + зрачок,
/// скрытое состояние — диагональ. Клик переключает показ.
pub fn eye_button(ui: &mut egui::Ui, shown: bool) -> bool {
    eye_button_named(ui, shown, "Показать или скрыть пароль")
}

/// Тот же глаз с доступным именем вызывающего (#2551 S6: глаз
/// внутри поля «Значение» модалки секрета).
pub fn eye_button_named(ui: &mut egui::Ui, shown: bool, name: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 22.0), Sense::click());
    let resp = resp.accessible_name(name);
    resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if resp.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    eye_glyph(ui.painter(), rect, shown, color);
    resp.clicked()
}

/// Рисунок глаза-миндаля в прямоугольнике (eye_button и
/// reveal_toggle_button делят одну форму, #2551 S6).
fn eye_glyph(p: &egui::Painter, rect: egui::Rect, shown: bool, color: Color32) {
    let stroke = Stroke::new(1.3, color);
    let c = rect.center();
    let w = 9.0;
    let h = 5.5;
    p.line_segment(
        [Pos2::new(c.x - w, c.y), Pos2::new(c.x - w * 0.4, c.y - h)],
        stroke,
    );
    p.line_segment(
        [
            Pos2::new(c.x - w * 0.4, c.y - h),
            Pos2::new(c.x + w * 0.4, c.y - h),
        ],
        stroke,
    );
    p.line_segment(
        [Pos2::new(c.x + w * 0.4, c.y - h), Pos2::new(c.x + w, c.y)],
        stroke,
    );
    p.line_segment(
        [Pos2::new(c.x + w, c.y), Pos2::new(c.x + w * 0.4, c.y + h)],
        stroke,
    );
    p.line_segment(
        [
            Pos2::new(c.x + w * 0.4, c.y + h),
            Pos2::new(c.x - w * 0.4, c.y + h),
        ],
        stroke,
    );
    p.line_segment(
        [Pos2::new(c.x - w * 0.4, c.y + h), Pos2::new(c.x - w, c.y)],
        stroke,
    );
    p.circle_stroke(c, 2.6, stroke);
    if !shown {
        p.line_segment(
            [
                Pos2::new(c.x - w - 1.0, c.y + h + 1.0),
                Pos2::new(c.x + w + 1.0, c.y - h - 1.0),
            ],
            stroke,
        );
    }
}

/// Кнопка «глаз + текст» строки секрета (#2551 S6): один виджет —
/// иконка эталона и подпись «Показать»/«Скрыть» с одним доступным
/// именем вызывающего (два соседних виджета плодили дубли в дереве).
pub fn reveal_toggle_button(ui: &mut egui::Ui, shown: bool, text: &str, name: &str) -> bool {
    let font_id = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .ctx()
        .fonts_mut(|f| f.layout_no_wrap(text.to_string(), font_id.clone(), Color32::WHITE));
    let icon_w = 24.0;
    let gap = 5.0;
    let size = egui::vec2(icon_w + gap + galley.size().x, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.accessible_name(name);
    resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if resp.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    let icon_rect = egui::Rect::from_min_size(rect.min, egui::vec2(icon_w, 22.0));
    eye_glyph(ui.painter(), icon_rect, shown, color);
    ui.painter().text(
        egui::pos2(rect.left() + icon_w + gap, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font_id,
        color,
    );
    resp.clicked()
}

/// Кнопка «копия + текст» строки секрета (#2551 S6): один виджет с
/// доступным именем вызывающего.
pub fn copy_text_button(ui: &mut egui::Ui, text: &str, name: &str) -> bool {
    let font_id = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .ctx()
        .fonts_mut(|f| f.layout_no_wrap(text.to_string(), font_id.clone(), Color32::WHITE));
    let icon_w = 16.0;
    let gap = 5.0;
    let size = egui::vec2(icon_w + gap + galley.size().x, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.accessible_name(name);
    resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if resp.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 2.0, rect.center().y - 8.0),
        egui::vec2(16.0, 16.0),
    );
    copy_glyph(ui.painter(), icon_rect, color);
    ui.painter().text(
        egui::pos2(rect.left() + icon_w + gap, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font_id,
        color,
    );
    resp.clicked()
}

/// Рисунок копии (два прямоугольника) в прямоугольнике.
fn copy_glyph(p: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.2, color);
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x, rect.top() + y);
    p.rect_stroke(
        egui::Rect::from_min_max(at(5.0, 5.0), at(14.0, 14.0)),
        CornerRadius::same(theme::RADIUS_HAIR),
        stroke,
        egui::StrokeKind::Inside,
    );
    p.line_segment([at(5.0, 9.0), at(3.0, 9.0)], stroke);
    p.line_segment([at(3.0, 3.0), at(11.0, 3.0)], stroke);
    p.line_segment([at(11.0, 3.0), at(11.0, 9.0)], stroke);
}

/// Кнопка выхода эталона (#2508 S2, геометрия #2598): иконка logout
/// пейтером (дверь + стрелка наружу) и, на широкой шапке, текст
/// «Выйти» кеглем 12; поля 10/8, высота 26, hover — заливка
/// surface-container-high эталона. Компактная форма — только иконка
/// (мобильная первая строка).
pub fn logout_button(ui: &mut egui::Ui, compact: bool) -> bool {
    let font = egui::FontId::proportional(theme::TEXT_12);
    // Ширина подписи замеряется шрифтом (паттерн reveal_toggle_button):
    // прежняя константа 44 под кегль 14 давала чужой запас под 12.
    let text_w = if compact {
        0.0
    } else {
        ui.ctx()
            .fonts_mut(|f| f.layout_no_wrap("Выйти".to_string(), font.clone(), Color32::WHITE))
            .size()
            .x
    };
    let pad_x = if compact { 8.0 } else { 10.0 };
    let icon_w = 16.0;
    let gap = 6.0;
    let w = pad_x * 2.0 + icon_w + if compact { 0.0 } else { gap + text_w };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 26.0), Sense::click());
    let resp = resp.accessible_name("Выйти");
    resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_CONTAINER),
            theme::SURFACE_HIGH,
        );
    }
    let color = if resp.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    logout_glyph(
        p,
        egui::Rect::from_min_size(
            Pos2::new(rect.left() + pad_x, rect.center().y - 10.0),
            egui::vec2(icon_w, 20.0),
        ),
        color,
    );
    if !compact {
        p.text(
            Pos2::new(rect.left() + pad_x + icon_w + gap, rect.center().y),
            Align2::LEFT_CENTER,
            "Выйти",
            font,
            color,
        );
    }
    resp.clicked()
}

/// Рисунок входа/выхода (дверь + стрелка) в прямоугольнике 18×22
/// (logout_button и login_primary_button, #2551 S7).
fn logout_glyph(p: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.3, color);
    let x = rect.left() + 2.0;
    let y = rect.top() + 4.0;
    // Дверной проём: левая стойка и верх/низ короче стены справа.
    p.line_segment([Pos2::new(x, y), Pos2::new(x, y + 14.0)], stroke);
    p.line_segment([Pos2::new(x, y), Pos2::new(x + 9.0, y)], stroke);
    p.line_segment(
        [Pos2::new(x, y + 14.0), Pos2::new(x + 9.0, y + 14.0)],
        stroke,
    );
    // Стрелка наружу: древко и наконечник.
    p.line_segment(
        [Pos2::new(x + 5.0, y + 7.0), Pos2::new(x + 16.0, y + 7.0)],
        stroke,
    );
    p.line_segment(
        [Pos2::new(x + 12.0, y + 3.0), Pos2::new(x + 16.0, y + 7.0)],
        stroke,
    );
    p.line_segment(
        [Pos2::new(x + 12.0, y + 11.0), Pos2::new(x + 16.0, y + 7.0)],
        stroke,
    );
}

/// Лупа поиска эталона (#2551 S7): круг и ручка пейтером.
pub fn search_icon(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let stroke = Stroke::new(1.5 * unit.max(0.6), color);
    let p = ui.painter();
    p.circle_stroke(
        Pos2::new(rect.left() + 10.5 * unit, rect.top() + 10.5 * unit),
        6.5 * unit,
        stroke,
    );
    p.line_segment(
        [
            Pos2::new(rect.left() + 15.5 * unit, rect.top() + 15.5 * unit),
            Pos2::new(rect.left() + 21.0 * unit, rect.top() + 21.0 * unit),
        ],
        stroke,
    );
}

/// Mint-кнопка «Войти» публичной шапки (#2551 S7): иконка входа
/// слева от текста, hover-тень primary только на hover (S1).
pub fn login_primary_button(ui: &mut egui::Ui, text: &str, name: &str) -> bool {
    let font_id = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .ctx()
        .fonts_mut(|f| f.layout_no_wrap(text.to_string(), font_id.clone(), Color32::WHITE));
    let pad = 12.0;
    let icon_w = 18.0;
    let gap = 6.0;
    let size = egui::vec2(pad + icon_w + gap + galley.size().x + pad, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.accessible_name(name);
    resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(theme::RADIUS_CONTAINER),
        theme::MINT,
    );
    logout_glyph(
        p,
        egui::Rect::from_min_size(
            egui::pos2(rect.left() + pad, rect.center().y - 11.0),
            egui::vec2(icon_w, 22.0),
        ),
        theme::ON_MINT,
    );
    p.text(
        egui::pos2(rect.left() + pad + icon_w + gap, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font_id,
        theme::ON_MINT,
    );
    if resp.hovered() {
        p.rect_stroke(
            rect.expand(2.5),
            CornerRadius::same(theme::RADIUS_CONTAINER + 2),
            Stroke::new(4.0, theme::alpha(theme::MINT, 108)),
            egui::StrokeKind::Inside,
        );
    }
    resp.clicked()
}

/// Шеврон дерева вики (S9 #2508): глифы ▸/▾ в UI-шрифте отсутствуют
/// (тофу на снимке) — две линии пейтером, клик — Sense::click.
pub fn chevron_button(ui: &mut egui::Ui, expanded: bool, name: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(14.0, 16.0), Sense::click());
    let resp = resp.accessible_name(name);
    resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    let stroke = Stroke::new(1.3, theme::TEXT_DIM);
    let p = ui.painter();
    let c = rect.center();
    if expanded {
        p.line_segment(
            [Pos2::new(c.x - 4.0, c.y - 2.0), Pos2::new(c.x, c.y + 2.5)],
            stroke,
        );
        p.line_segment(
            [Pos2::new(c.x, c.y + 2.5), Pos2::new(c.x + 4.0, c.y - 2.0)],
            stroke,
        );
    } else {
        p.line_segment(
            [Pos2::new(c.x - 2.0, c.y - 4.0), Pos2::new(c.x + 2.5, c.y)],
            stroke,
        );
        p.line_segment(
            [Pos2::new(c.x + 2.5, c.y), Pos2::new(c.x - 2.0, c.y + 4.0)],
            stroke,
        );
    }
    resp.clicked()
}

/// Иконка ключа OAuth-клиента (S11 #2508): кольцо и стержень с
/// бородкой тонкими штрихами; неактивный клиент — серая (S8 #2531).
pub fn key_icon(ui: &mut egui::Ui, size: f32) {
    key_icon_colored(ui, size, theme::MINT);
}

pub fn key_icon_colored(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.5 * unit.max(0.6), color);
    let p = ui.painter();
    // Ключ горизонтальный эталона (#2551 S6): кольцо слева, вал
    // вправо, зубья вниз у конца.
    p.circle_stroke(at(7.0, 12.0), 4.5 * unit, stroke);
    p.line_segment([at(11.0, 12.0), at(21.5, 12.0)], stroke);
    p.line_segment([at(17.0, 12.0), at(17.0, 16.5)], stroke);
    p.line_segment([at(20.5, 12.0), at(20.5, 15.5)], stroke);
}

/// Шеврон пейтером без клика (L4 раунда 2): декоративная стрелка
/// рядом с кнопкой; глифы шевронов в пропорциональном шрифте — тофу.
pub fn chevron_icon(ui: &mut egui::Ui, size: f32, up: bool) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.6 * unit.max(0.6), theme::TEXT_DIM);
    let p = ui.painter();
    if up {
        p.line_segment([at(5.0, 14.0), at(12.0, 8.0)], stroke);
        p.line_segment([at(12.0, 8.0), at(19.0, 14.0)], stroke);
    } else {
        p.line_segment([at(5.0, 10.0), at(12.0, 16.0)], stroke);
        p.line_segment([at(12.0, 16.0), at(19.0, 10.0)], stroke);
    }
}

/// Иконка папки дерева вики (S9 #2508): корпус с язычком сверху
/// тонкими штрихами, как остальные пейтер-иконки макета.
pub fn folder_icon(ui: &mut egui::Ui, size: f32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.4 * unit.max(0.6), theme::SKY);
    let p = ui.painter();
    p.line_segment([at(3.0, 11.0), at(21.0, 11.0)], stroke);
    p.line_segment([at(3.0, 8.0), at(10.0, 8.0)], stroke);
    p.line_segment([at(10.0, 8.0), at(12.0, 11.0)], stroke);
    p.line_segment([at(3.0, 8.0), at(3.0, 19.0)], stroke);
    p.line_segment([at(21.0, 11.0), at(21.0, 19.0)], stroke);
    p.line_segment([at(3.0, 19.0), at(21.0, 19.0)], stroke);
}

/// Иконка файла документа дерева вики (S9 #2508): лист с загнутым
/// уголком тонкими штрихами.
pub fn file_icon(ui: &mut egui::Ui, size: f32) {
    file_icon_colored(ui, size, theme::TEXT_DIM);
}

/// Та же иконка файла заданным цветом (синяя у вложений, #2551 S4).
pub fn file_icon_colored(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.4 * unit.max(0.6), color);
    let p = ui.painter();
    p.line_segment([at(6.0, 3.0), at(15.0, 3.0)], stroke);
    p.line_segment([at(15.0, 3.0), at(18.0, 6.0)], stroke);
    p.line_segment([at(18.0, 6.0), at(18.0, 21.0)], stroke);
    p.line_segment([at(18.0, 21.0), at(6.0, 21.0)], stroke);
    p.line_segment([at(6.0, 21.0), at(6.0, 3.0)], stroke);
    p.line_segment([at(15.0, 3.0), at(15.0, 6.0)], stroke);
    p.line_segment([at(15.0, 6.0), at(18.0, 6.0)], stroke);
}

/// Галочка активного пункта (S4 #2508): глифа ✓ в UI-шрифте нет —
/// два штриха пейтером, как остальные пиктограммы макета.
pub fn check_icon(ui: &mut egui::Ui, size: f32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.8 * unit.max(0.6), theme::MINT);
    let p = ui.painter();
    p.line_segment([at(4.0, 13.0), at(10.0, 19.0)], stroke);
    p.line_segment([at(10.0, 19.0), at(20.0, 5.0)], stroke);
}

/// Иконка монитора узла проекта (S4 #2508): экран с подставкой
/// тонкими штрихами у названия проекта вместо синей пилюли.
pub fn monitor_icon(ui: &mut egui::Ui, size: f32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.4 * unit.max(0.6), theme::TEXT_DIM);
    let p = ui.painter();
    p.rect_stroke(
        egui::Rect::from_min_max(at(3.0, 4.0), at(21.0, 16.0)),
        egui::CornerRadius::same(theme::RADIUS_HAIR),
        stroke,
        egui::StrokeKind::Inside,
    );
    p.line_segment([at(12.0, 16.0), at(12.0, 20.0)], stroke);
    p.line_segment([at(8.0, 20.0), at(16.0, 20.0)], stroke);
}

/// Иконка устройства макета (#2415): стек серверных блоков тонкими
/// штрихами (аналог dns в макете); размер — вызывающий (строка/пустое
/// состояние). Пейтер, а не шрифтовая пиктограмма (гарантии глифа нет).
pub fn device_icon(ui: &mut egui::Ui, size: f32) {
    device_icon_colored(ui, size, theme::TEXT_DIM);
}

/// Онлайн-устройство красится мятным (#2531 S8, эталон devices).
pub fn device_icon_colored(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let stroke = Stroke::new(1.2, color);
    let p = ui.painter();
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    // Без субпиксельных кружков-точек: они растеризуются по-разному
    // между GPU и lavapipe CI (#2415 ревью раунда: дифф снимка
    // devices-mobile только на точках иконки).
    // Две секции стойки эталона (#2551 S6).
    for top in [4.0, 13.0] {
        p.rect_stroke(
            egui::Rect::from_min_max(at(3.0, top), at(21.0, top + 6.0)),
            egui::CornerRadius::same(theme::RADIUS_HAIR),
            stroke,
            egui::StrokeKind::Inside,
        );
    }
}

/// Warning-иконка подтверждения отключения (#2415, макет
/// `devices_disconnect_confirm`): треугольник с восклицательным
/// знаком токеном error. Пейтер, а не шрифтовый глиф (гарантии нет).
pub fn warning_icon(ui: &mut egui::Ui, size: f32) {
    warning_icon_colored(ui, size, theme::ERROR);
}

pub fn warning_icon_colored(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.4 * unit.max(0.6), color);
    let p = ui.painter();
    let top = at(12.0, 3.0);
    let left = at(3.0, 20.0);
    let right = at(21.0, 20.0);
    p.line_segment([top, left], stroke);
    p.line_segment([left, right], stroke);
    p.line_segment([right, top], stroke);
    let bang = Stroke::new(1.6 * unit.max(0.6), color);
    p.line_segment([at(12.0, 10.0), at(12.0, 15.5)], bang);
    p.circle_filled(at(12.0, 18.0), 0.9 * unit.max(0.6), color);
}

/// Круглая иконка ошибки входа (#2551 S2): круг + «!» пейтером
/// вместо текстового «(!)» эталона login_error.
pub fn error_circle_icon(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.4 * unit.max(0.6), color);
    let p = ui.painter();
    p.circle_stroke(rect.center(), 9.0 * unit, stroke);
    p.line_segment([at(12.0, 7.5), at(12.0, 13.5)], stroke);
    p.circle_filled(at(12.0, 16.5), 1.1 * unit.max(0.6), color);
}

/// Искорка статуса цели — заполненная четырёхконечная звезда
/// эталона (#2551-ревью Low): сужающиеся лучи полигоном, не плюс
/// и не 8-лучевая звёздочка прежней версии.
pub fn spark_icon(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let c = rect.center();
    let r = size / 2.0;
    let inner = r * 0.25;
    let pts = vec![
        Pos2::new(c.x, c.y - r),
        Pos2::new(c.x + inner, c.y - inner),
        Pos2::new(c.x + r, c.y),
        Pos2::new(c.x + inner, c.y + inner),
        Pos2::new(c.x, c.y + r),
        Pos2::new(c.x - inner, c.y + inner),
        Pos2::new(c.x - r, c.y),
        Pos2::new(c.x - inner, c.y - inner),
    ];
    ui.painter().add(egui::Shape::convex_polygon(
        pts,
        color,
        Stroke::new(1.0, color),
    ));
}

/// Контурный ромб статуса закрытой цели (#2531 S6): ◈ пейтером.
pub fn diamond_icon(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let c = rect.center();
    let r = size / 2.0 - 1.0;
    let stroke = Stroke::new(1.3, color);
    let p = ui.painter();
    let pts = [
        Pos2::new(c.x, c.y - r),
        Pos2::new(c.x + r, c.y),
        Pos2::new(c.x, c.y + r),
        Pos2::new(c.x - r, c.y),
    ];
    for w in pts.windows(2) {
        p.line_segment([w[0], w[1]], stroke);
    }
    p.line_segment([pts[3], pts[0]], stroke);
    p.circle_filled(c, 1.2, color);
}

/// Аватар актора комментария (#2531 S4): линейные иконки по ролям
/// вместо шрифтовых глифов (`◆`/`☒`-тофу и примитивов). Владелец —
/// человек (голова+плечи), боты — квадратная голова с глазами-чертой,
/// система — восклицательный знак.
pub fn actor_icon(ui: &mut egui::Ui, kind: &str, size: f32, tint: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.5 * unit.max(0.6), tint);
    let p = ui.painter();
    match kind {
        "owner" => {
            p.circle_stroke(at(12.0, 8.0), 3.4 * unit, stroke);
            // Плечи дугой из сегментов.
            for i in 0..7 {
                let a0 = std::f32::consts::PI + (i as f32 / 7.0) * std::f32::consts::PI;
                let a1 = std::f32::consts::PI + ((i + 1) as f32 / 7.0) * std::f32::consts::PI;
                p.line_segment(
                    [
                        Pos2::new(
                            12.0 * unit + rect.left() + 6.2 * unit * a0.cos(),
                            16.5 * unit + rect.top() + 5.2 * unit * a0.sin(),
                        ),
                        Pos2::new(
                            12.0 * unit + rect.left() + 6.2 * unit * a1.cos(),
                            16.5 * unit + rect.top() + 5.2 * unit * a1.sin(),
                        ),
                    ],
                    stroke,
                );
            }
        }
        "system" => {
            p.line_segment([at(12.0, 5.0), at(12.0, 14.0)], stroke);
            p.line_segment([at(12.0, 17.5), at(12.0, 19.0)], stroke);
        }
        _ => {
            p.rect_stroke(
                egui::Rect::from_min_max(at(4.0, 6.0), at(20.0, 20.0)),
                CornerRadius::same(theme::RADIUS_TAG),
                stroke,
                egui::StrokeKind::Inside,
            );
            // Антенна и глаза-черты/рот (без субпиксельных точек).
            p.line_segment([at(12.0, 6.0), at(12.0, 3.0)], stroke);
            p.line_segment([at(9.0, 3.0), at(15.0, 3.0)], stroke);
            p.line_segment([at(8.5, 12.0), at(10.5, 12.0)], stroke);
            p.line_segment([at(13.5, 12.0), at(15.5, 12.0)], stroke);
            p.line_segment([at(9.5, 16.5), at(14.5, 16.5)], stroke);
        }
    }
}

/// Скрепка вложений (#2531 S4/S7): кнопка прикрепления эталона.
pub fn clip_icon(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    clip_icon_at(ui.painter(), rect, size, color);
}

/// Точки скрепки в координатах 24×24 (#2551 S1): ломаная lucide-
/// paperclip эталона (M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49
/// l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83
/// l8.49-8.48), дуги разрежены промежуточными точками. Прежняя
/// версия (круг + хвост вверх) читалась как глиф «Марс» ♂.
pub fn paperclip_points() -> [(f32, f32); 19] {
    [
        (21.4, 11.0),
        (17.0, 15.5),
        (13.5, 19.0),
        (10.0, 20.6),
        (6.6, 19.2),
        (4.2, 15.8),
        (4.4, 11.8),
        (7.8, 7.8),
        (12.3, 3.3),
        (15.2, 3.4),
        (17.6, 5.6),
        (18.2, 8.8),
        (14.8, 12.9),
        (11.2, 16.9),
        (8.8, 17.7),
        (6.8, 15.8),
        (6.9, 12.8),
        (9.9, 9.8),
        (15.0, 6.2),
    ]
}

/// Скрепка пейтером в готовом прямоугольнике (иконка внутри кнопки).
pub fn clip_icon_at(p: &egui::Painter, rect: egui::Rect, size: f32, color: Color32) {
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.6 * unit.max(0.6), color);
    let pts = paperclip_points();
    for w in pts.windows(2) {
        p.line_segment([at(w[0].0, w[0].1), at(w[1].0, w[1].1)], stroke);
    }
}

/// Иконка картинки вложений/дерева (#2531 S7): рамка, гора и солнце
/// тонкими штрихами (мятная — картинка, как в эталоне).
pub fn image_icon(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.4 * unit.max(0.6), color);
    let p = ui.painter();
    p.rect_stroke(
        egui::Rect::from_min_max(at(3.0, 4.0), at(21.0, 20.0)),
        CornerRadius::same(theme::RADIUS_MARK),
        stroke,
        egui::StrokeKind::Inside,
    );
    p.line_segment([at(3.0, 16.0), at(9.0, 10.0)], stroke);
    p.line_segment([at(9.0, 10.0), at(13.0, 14.0)], stroke);
    p.line_segment([at(13.0, 14.0), at(16.0, 11.0)], stroke);
    p.line_segment([at(16.0, 11.0), at(21.0, 17.0)], stroke);
    p.line_segment([at(15.5, 7.5), at(17.5, 7.5)], stroke);
}

/// Щит с галочкой модалки секрета (#2531 S8, эталон oauth_client_secret).
pub fn shield_check_icon(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.5 * unit.max(0.6), color);
    let p = ui.painter();
    let outline = [
        at(12.0, 3.0),
        at(19.0, 5.5),
        at(19.0, 11.0),
        at(17.0, 17.0),
        at(12.0, 21.0),
        at(7.0, 17.0),
        at(5.0, 11.0),
        at(5.0, 5.5),
    ];
    for w in outline.windows(2) {
        p.line_segment([w[0], w[1]], stroke);
    }
    p.line_segment([outline[7], outline[0]], stroke);
    p.line_segment([at(8.5, 12.0), at(11.0, 15.0)], stroke);
    p.line_segment([at(11.0, 15.0), at(16.0, 8.5)], stroke);
}

/// Кнопка паузы/возобновления OAuth-клиента (#2531 S8): две черты
/// или треугольник, доступное имя — вызывающего.
pub fn pause_button(ui: &mut egui::Ui, paused: bool, name: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(24.0, 20.0), Sense::click());
    let resp = resp.accessible_name(name);
    resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if resp.hovered() {
        theme::MINT
    } else {
        theme::TEXT_DIM
    };
    let stroke = Stroke::new(1.3, color);
    let p = ui.painter();
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x, rect.top() + y);
    // Круглая рамка эталона: pause-circle / play-circle.
    p.circle_stroke(rect.center(), 7.5, stroke);
    // Иконка — действие: активный клиент показывает паузу, пауза — ▶.
    if !paused {
        p.line_segment([at(9.5, 6.5), at(9.5, 13.5)], stroke);
        p.line_segment([at(14.5, 6.5), at(14.5, 13.5)], stroke);
    } else {
        p.line_segment([at(10.0, 6.5), at(10.0, 13.5)], stroke);
        p.line_segment([at(10.0, 6.5), at(15.5, 10.0)], stroke);
        p.line_segment([at(15.5, 10.0), at(10.0, 13.5)], stroke);
    }
    resp.clicked()
}

/// Иконка копирования чипа client_id (#2531 S8): два перекрывающихся
/// прямоугольника пейтером, клик — в буфер (вызывающий).
pub fn copy_icon_button(ui: &mut egui::Ui, name: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::click());
    let resp = resp.accessible_name(name);
    resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if resp.hovered() {
        theme::MINT
    } else {
        theme::TEXT_DIM
    };
    copy_glyph(ui.painter(), rect, color);
    resp.clicked()
}

/// Primary-кнопка с самолётиком (#2551 S4): «Отправить» формы
/// комментария эталона — mint-плашка с бумажным самолётиком слева
/// от текста. Disabled — приглушённая палитра primary-кнопок.
pub fn send_primary_button(ui: &mut egui::Ui, text: &str, name: &str, enabled: bool) -> bool {
    let font_id = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .ctx()
        .fonts_mut(|f| f.layout_no_wrap(text.to_string(), font_id.clone(), Color32::WHITE));
    let pad = 14.0;
    let icon_w = 15.0;
    let gap = 6.0;
    let size = egui::vec2(pad + icon_w + gap + galley.size().x + pad, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.accessible_name(name);
    let (fg, fill, border_c) = if enabled {
        (theme::ON_MINT, theme::MINT, theme::MINT)
    } else {
        (theme::TEXT_DIM, theme::SURFACE_HIGHEST, theme::BORDER)
    };
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(theme::RADIUS_CONTAINER),
        fill,
        Stroke::new(1.0, border_c),
        egui::StrokeKind::Inside,
    );
    // Самолётик lucide-send: контур конверта-стрелки + складка.
    let s = icon_w / 24.0;
    let ox = rect.left() + pad;
    let oy = rect.center().y - 12.0 * s;
    let at = |x: f32, y: f32| Pos2::new(ox + x * s, oy + y * s);
    let stroke = Stroke::new(1.7 * s.max(0.6), fg);
    p.line_segment([at(22.0, 2.0), at(11.0, 13.0)], stroke);
    p.line_segment([at(22.0, 2.0), at(15.0, 22.0)], stroke);
    p.line_segment([at(15.0, 22.0), at(11.0, 13.0)], stroke);
    p.line_segment([at(11.0, 13.0), at(3.0, 10.0)], stroke);
    p.line_segment([at(3.0, 10.0), at(22.0, 2.0)], stroke);
    p.text(
        egui::pos2(rect.left() + pad + icon_w + gap, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font_id,
        fg,
    );
    if enabled && resp.hovered() {
        // Hover-тень primary эталона — только на hover (#2551 S1):
        // та же мятная обводка, что у primary-кнопок.
        p.rect_stroke(
            rect.expand(2.5),
            CornerRadius::same(theme::RADIUS_CONTAINER + 2),
            Stroke::new(4.0, theme::alpha(theme::MINT, 108)),
            egui::StrokeKind::Inside,
        );
    }
    let clicked = enabled && resp.clicked();
    resp.on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::Default
    });
    clicked
}

/// Опасная кнопка футера модалки («Удалить…») видна только когда есть
/// что удалять (редактируемая запись): вызовы в футерах целей/крона.
pub fn danger_delete_button(ui: &mut egui::Ui, visible: bool, label: &str) -> bool {
    visible && crate::widgets::danger_button(ui, label, None)
}

/// Красная первичная кнопка подтверждения (#2531 S1/S8): сплошная
/// заливка bg-error с тёмным текстом без иконок — как деструктивные
/// подтверждения эталонов (Отозвать/Отключить/Удалить задачу).
pub fn danger_primary_button(ui: &mut egui::Ui, text: &str, name: &str, enabled: bool) -> bool {
    let font_id = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .ctx()
        .fonts_mut(|f| f.layout_no_wrap(text.to_string(), font_id.clone(), Color32::WHITE));
    let pad = 12.0;
    let size = egui::vec2(pad + galley.size().x + pad, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let resp = resp.accessible_name(name);
    // Disabled (#2443): приглушённая палитра вместо красного — иначе
    // неактивная опасная кнопка выглядит доступной.
    let (fg, fill, border_c) = if enabled {
        (theme::ON_ERROR, theme::ERROR, theme::ERROR)
    } else {
        (theme::TEXT_DIM, theme::SURFACE_HIGHEST, theme::BORDER)
    };
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(theme::RADIUS_CONTAINER),
        fill,
        Stroke::new(1.0, border_c),
        egui::StrokeKind::Inside,
    );
    p.text(rect.center(), Align2::CENTER_CENTER, text, font_id, fg);
    let clicked = enabled && resp.clicked();
    // Disabled не выглядит кликабельной (#2443 ревью L4).
    resp.on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::Default
    });
    clicked
}

/// Опасная кнопка подтверждения удаления эталона (#2551 S4/S6):
/// тёмная подложка `bg-error/15`, рамка `border-error/50`, красный
/// текст и иконка корзины — НЕ сплошная заливка (сплошная в эталоне
/// только у «Отозвать»/«Отключить»). Токены — из HTML task/
/// secrets delete-confirm.
pub fn danger_outline_button(ui: &mut egui::Ui, text: &str, name: &str, enabled: bool) -> bool {
    let font_id = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .ctx()
        .fonts_mut(|f| f.layout_no_wrap(text.to_string(), font_id.clone(), Color32::WHITE));
    let pad = 12.0;
    let icon_w = 16.0;
    let gap = 6.0;
    let size = egui::vec2(pad + icon_w + gap + galley.size().x + pad, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let resp = resp.accessible_name(name);
    let (fg, fill, border_c) = if enabled {
        (
            theme::ERROR,
            theme::alpha(theme::ERROR, 64),
            theme::alpha(theme::ERROR, 190),
        )
    } else {
        (theme::TEXT_DIM, theme::SURFACE_HIGHEST, theme::BORDER)
    };
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(theme::RADIUS_CONTAINER),
        fill,
        Stroke::new(1.0, border_c),
        egui::StrokeKind::Inside,
    );
    // Корзина слева от текста (координаты icon_button, масштаб 16/24).
    let s = icon_w / 24.0;
    let ox = rect.left() + pad;
    let oy = rect.center().y - 8.0;
    let at = |x: f32, y: f32| Pos2::new(ox + x * s * 1.5, oy + y * s * 1.5);
    let stroke = Stroke::new(1.2, fg);
    p.line_segment([at(9.0, 3.0), at(15.0, 3.0)], stroke);
    p.line_segment([at(4.0, 6.0), at(20.0, 6.0)], stroke);
    p.line_segment([at(6.5, 6.0), at(8.0, 17.0)], stroke);
    p.line_segment([at(17.5, 6.0), at(16.0, 17.0)], stroke);
    p.line_segment([at(8.0, 17.0), at(16.0, 17.0)], stroke);
    p.line_segment([at(10.5, 9.0), at(11.0, 14.0)], stroke);
    p.line_segment([at(13.5, 9.0), at(13.0, 14.0)], stroke);
    p.text(
        egui::pos2(rect.left() + pad + icon_w + gap, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font_id,
        fg,
    );
    let clicked = enabled && resp.clicked();
    resp.on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::Default
    });
    clicked
}
