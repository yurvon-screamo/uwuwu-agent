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
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 22.0), Sense::click());
    let resp = resp.accessible_name("Показать или скрыть пароль");
    resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if resp.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    let stroke = Stroke::new(1.3, color);
    let p = ui.painter();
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
    resp.clicked()
}

/// Кнопка выхода эталона (#2508 S2): иконка logout пейтером
/// (дверь + стрелка наружу) и, на широкой шапке, текст «Выйти»;
/// компактная форма — только иконка (мобильная первая строка).
pub fn logout_button(ui: &mut egui::Ui, compact: bool) -> bool {
    // Ширина подписи 14pt ≈ 44px; точный замер шрифта в egui 0.37
    // требует mutable-доступ к Fonts, которого у Ui нет.
    let text_w = if compact { 0.0 } else { 44.0 };
    let w = 18.0 + if compact { 0.0 } else { 6.0 + text_w };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 22.0), Sense::click());
    let resp = resp.accessible_name("Выйти");
    resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if resp.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    let stroke = Stroke::new(1.3, color);
    let p = ui.painter();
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
    if !compact {
        p.text(
            Pos2::new(x + 22.0, rect.center().y),
            Align2::LEFT_CENTER,
            "Выйти",
            egui::FontId::proportional(14.0),
            color,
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
/// бородкой тонкими штрихами.
pub fn key_icon(ui: &mut egui::Ui, size: f32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.5 * unit.max(0.6), theme::MINT);
    let p = ui.painter();
    p.circle_stroke(at(7.5, 7.5), 4.2 * unit, stroke);
    p.line_segment([at(10.5, 10.5), at(20.0, 20.0)], stroke);
    p.line_segment([at(16.5, 16.5), at(19.5, 13.5)], stroke);
    p.line_segment([at(18.5, 18.5), at(21.0, 16.0)], stroke);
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
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.4 * unit.max(0.6), theme::TEXT_DIM);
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
        egui::CornerRadius::same(1),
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
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let color = theme::TEXT_DIM;
    let stroke = Stroke::new(1.2, color);
    let p = ui.painter();
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    // Без субпиксельных кружков-точек: они растеризуются по-разному
    // между GPU и lavapipe CI (#2415 ревью раунда: дифф снимка
    // devices-mobile только на точках иконки).
    for top in [4.0, 10.0, 16.0] {
        p.rect_stroke(
            egui::Rect::from_min_max(at(3.0, top), at(21.0, top + 4.0)),
            egui::CornerRadius::same(1),
            stroke,
            egui::StrokeKind::Inside,
        );
    }
}

/// Warning-иконка подтверждения отключения (#2415, макет
/// `devices_disconnect_confirm`): треугольник с восклицательным
/// знаком токеном error. Пейтер, а не шрифтовый глиф (гарантии нет).
pub fn warning_icon(ui: &mut egui::Ui, size: f32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.4 * unit.max(0.6), theme::ERROR);
    let p = ui.painter();
    let top = at(12.0, 3.0);
    let left = at(3.0, 20.0);
    let right = at(21.0, 20.0);
    p.line_segment([top, left], stroke);
    p.line_segment([left, right], stroke);
    p.line_segment([right, top], stroke);
    let bang = Stroke::new(1.6 * unit.max(0.6), theme::ERROR);
    p.line_segment([at(12.0, 10.0), at(12.0, 15.5)], bang);
    p.circle_filled(at(12.0, 18.0), 0.9 * unit.max(0.6), theme::ERROR);
}

/// Опасная кнопка футера модалки («Удалить…») видна только когда есть
/// что удалять (редактируемая запись): вызовы в футерах целей/крона.
pub fn danger_delete_button(ui: &mut egui::Ui, visible: bool, label: &str) -> bool {
    visible && crate::widgets::danger_button(ui, label, None)
}

/// Красная первичная кнопка удаления (E4 #2425): иконка корзины тонкими
/// штрихами слева от текста, как в эталоне task_delete_confirm; пейтер,
/// а не шрифтовая пиктограмма (гарантии глифа в egui нет, в этом же модуле).
pub fn danger_primary_button(ui: &mut egui::Ui, text: &str, name: &str, enabled: bool) -> bool {
    // Кастомный виджет, а не Button с наложенной иконкой: центрированный
    // текст стандартной кнопки не оставляет места иконке слева.
    let font_id = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .ctx()
        .fonts_mut(|f| f.layout_no_wrap(text.to_string(), font_id.clone(), Color32::WHITE));
    let (icon_w, gap, pad) = (14.0, 8.0, 12.0);
    let size = egui::vec2(pad + icon_w + gap + galley.size().x + pad, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let resp = resp.accessible_name(name);
    // Disabled (#2443): приглушённая палитра вместо красного — иначе
    // неактивная опасная кнопка выглядит доступной.
    let (fg, fill, border_c) = if enabled {
        (
            theme::ERROR,
            theme::alpha(theme::ERROR, 24),
            theme::alpha(theme::ERROR, 180),
        )
    } else {
        (
            theme::TEXT_DIM,
            theme::alpha(theme::SURFACE_HIGHEST, 160),
            theme::BORDER,
        )
    };
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(4),
        fill,
        Stroke::new(1.0, border_c),
        egui::StrokeKind::Inside,
    );
    p.text(
        Pos2::new(rect.left() + pad + icon_w + gap, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font_id,
        fg,
    );
    let (left, top) = (rect.left() + pad, rect.center().y - 7.0);
    let at = |x: f32, y: f32| Pos2::new(left + x, top + y);
    let stroke = Stroke::new(1.2, fg);
    p.line_segment([at(4.0, 0.0), at(10.0, 0.0)], stroke);
    p.line_segment([at(0.0, 3.0), at(14.0, 3.0)], stroke);
    p.line_segment([at(2.0, 3.0), at(3.0, 14.0)], stroke);
    p.line_segment([at(12.0, 3.0), at(11.0, 14.0)], stroke);
    p.line_segment([at(3.0, 14.0), at(11.0, 14.0)], stroke);
    p.line_segment([at(5.5, 6.0), at(6.0, 11.0)], stroke);
    p.line_segment([at(8.5, 6.0), at(8.0, 11.0)], stroke);
    let clicked = enabled && resp.clicked();
    // Disabled не выглядит кликабельной (#2443 ревью L4).
    resp.on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::Default
    });
    clicked
}
