//! Мобильный overflow вкладки «Расписание» на 390 (#2420): шапка
//! страницы и строки крона целиком внутри вьюпорта, кнопка удаления
//! достижима кликом. До фикса ряды жили в одном `ui.horizontal` без
//! переноса — egui срезал правый край за вьюпортом. Десктопный ряд,
//! влезающий в одну строку, обязан остаться одной строкой.
mod common;

use common::{cron_row, goal_row, UiTest, DESKTOP};

/// Длинный заголовок эталона дизайна и самое широкое реальное
/// значение даты формата `fmt_dt_short` (план #2420, срез 0).
const TITLE: &str = "Еженедельная чистка и компактизация персоны владельца";
const NAME: &str = "weekly-cleanup";
const LAST_MS: i64 = 1_796_114_700_000; // 01.12 08:45
const NEXT_MS: i64 = 1_796_180_400_000; // 02.12 03:00
const MOBILE_390: egui::Vec2 = egui::vec2(390.0, 1173.0);

fn seeded_cron() -> uwuwu_ui::api::CronRow {
    let mut c = cron_row(NAME, TITLE, "0 12 1 * *");
    c.last_fire_ms = Some(LAST_MS);
    c.next_fire_ms = Some(NEXT_MS);
    c
}

fn schedule_ui(size: egui::Vec2, crons: Vec<uwuwu_ui::api::CronRow>) -> UiTest {
    let mut ui = UiTest::new(size);
    ui.seed(move |app| app.debug_seed_crons(crons));
    ui.settle();
    ui
}

fn assert_inside(ui: &UiTest, viewport: egui::Vec2, label: &str) {
    let rect = ui.rect_label(label);
    assert!(
        rect.left() >= -1.0 && rect.right() <= viewport.x + 1.0,
        "«{label}» срезано краем вьюпорта: left={} right={} width={}",
        rect.left(),
        rect.right(),
        viewport.x
    );
    assert!(
        rect.top() >= -1.0 && rect.bottom() <= viewport.y + 1.0,
        "«{label}» вне вьюпорта по вертикали: top={} bottom={}",
        rect.top(),
        rect.bottom()
    );
}

#[test]
fn mobile_390_schedule_header_and_cron_row_inside_delete_clickable() {
    let mut ui = schedule_ui(MOBILE_390, vec![seeded_cron()]);
    for label in [
        "＋ Расписание",
        "Прошлый:",
        "01.12 08:45",
        "Следующий:",
        "02.12 03:00",
    ] {
        assert_inside(&ui, MOBILE_390, label);
    }
    let edit = format!("Редактировать расписание: {TITLE}");
    let del = format!("Удалить расписание: {TITLE}");
    assert_inside(&ui, MOBILE_390, &edit);
    assert_inside(&ui, MOBILE_390, &del);
    // Длинный заголовок не должен уходить под иконки строки.
    let title_rect = ui.rect_label(TITLE);
    assert!(
        !title_rect.intersects(ui.rect_label(&edit))
            && !title_rect.intersects(ui.rect_label(&del)),
        "иконки строки перекрывают заголовок крона: заголовок {title_rect:?}"
    );
    // Достижимость, не только видимость: клик уходит в DELETE.
    ui.click_label(&del);
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == &format!("DELETE /api/crons/{NAME}")),
        "DELETE-крона не ушёл: {:?}",
        ui.request_paths()
    );
}

#[test]
fn mobile_390_schedule_empty_header_button_inside() {
    let ui = schedule_ui(MOBILE_390, vec![]);
    assert_inside(&ui, MOBILE_390, "＋ Расписание");
}

#[test]
fn mobile_390_goals_header_button_inside() {
    let mut ui = UiTest::new(MOBILE_390);
    ui.seed(|app| app.debug_seed_goals(vec![goal_row(1, "Цель-", "open")]));
    ui.settle();
    assert_inside(&ui, MOBILE_390, "＋ Цель");
}

#[test]
fn desktop_schedule_header_and_meta_row_stay_one_line() {
    let ui = schedule_ui(DESKTOP, vec![seeded_cron()]);
    assert_inside(&ui, DESKTOP, "＋ Расписание");
    // Верхушку строки шапки даёт счётчик: лейбл «Расписание» дублируется
    // кнопкой вкладки в сайдбаре, однозначного узла у заголовка нет.
    let chip_top = ui.rect_label("1 задача").top();
    assert!(
        (ui.rect_label("＋ Расписание").top() - chip_top).abs() < 20.0,
        "на десктопе кнопка шапки обязана остаться в строке заголовка"
    );
    assert_eq!(
        ui.rect_label("Следующий:").top(),
        ui.rect_label("Прошлый:").top(),
        "на десктопе мета-ряд крона обязан остаться одной строкой"
    );
}
