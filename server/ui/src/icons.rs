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

/// Четырёхконечная звезда статуса цели (#2531 S6): глифа ✦ в
/// Geist/JetBrains нет (тофу на снимке) — линии пейтером.
pub fn spark_icon(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let c = rect.center();
    let r = size / 2.0;
    let stroke = Stroke::new(1.3, color);
    let p = ui.painter();
    p.line_segment([Pos2::new(c.x, c.y - r), Pos2::new(c.x, c.y + r)], stroke);
    p.line_segment([Pos2::new(c.x - r, c.y), Pos2::new(c.x + r, c.y)], stroke);
    let d = r * 0.55;
    p.line_segment(
        [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
        stroke,
    );
    p.line_segment(
        [Pos2::new(c.x + d, c.y - d), Pos2::new(c.x - d, c.y + d)],
        stroke,
    );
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
                CornerRadius::same(3),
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

/// Скрепка пейтером в готовом прямоугольнике (иконка внутри кнопки).
pub fn clip_icon_at(p: &egui::Painter, rect: egui::Rect, size: f32, color: Color32) {
    let unit = size / 24.0;
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x * unit, rect.top() + y * unit);
    let stroke = Stroke::new(1.6 * unit.max(0.6), color);
    for i in 0..8 {
        let a0 = (i as f32 / 8.0) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32 / 8.0) * std::f32::consts::TAU;
        let pt = |a: f32| {
            Pos2::new(
                rect.left() + 8.0 * unit + 5.0 * unit * a.cos(),
                rect.top() + 14.0 * unit + 5.0 * unit * a.sin(),
            )
        };
        p.line_segment([pt(a0), pt(a1)], stroke);
    }
    p.line_segment([at(13.0, 14.0), at(13.0, 6.0)], stroke);
    p.line_segment([at(13.0, 6.0), at(16.0, 6.0)], stroke);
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
        CornerRadius::same(2),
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
    let stroke = Stroke::new(1.2, color);
    let p = ui.painter();
    let at = |x: f32, y: f32| Pos2::new(rect.left() + x, rect.top() + y);
    p.rect_stroke(
        egui::Rect::from_min_max(at(5.0, 5.0), at(14.0, 14.0)),
        CornerRadius::same(1),
        stroke,
        egui::StrokeKind::Inside,
    );
    p.line_segment([at(5.0, 9.0), at(3.0, 9.0)], stroke);
    p.line_segment([at(3.0, 3.0), at(11.0, 3.0)], stroke);
    p.line_segment([at(11.0, 3.0), at(11.0, 9.0)], stroke);
    resp.clicked()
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
