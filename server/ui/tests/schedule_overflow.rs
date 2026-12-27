//! Мобильный overflow вкладки «Расписание» на 390 (#2420): шапка
//! страницы и строки крона целиком внутри вьюпорта, кнопка удаления
//! достижима кликом. До фикса ряды жили в одном `ui.horizontal` без
//! переноса — egui срезал правый край за вьюпортом. Действие шапки на
//! телефоне лежит под заголовком, от планшета — в его строке.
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
        rect.left() >= -1.0
            && rect.right() <= viewport.x + 1.0
            && rect.top() >= -1.0
            && rect.bottom() <= viewport.y + 1.0,
        "«{label}» срезано краем вьюпорта {viewport:?}: {rect:?}"
    );
}

#[test]
fn mobile_390_schedule_header_and_cron_row_inside_delete_clickable() {
    let mut ui = schedule_ui(MOBILE_390, vec![seeded_cron()]);
    // Сегменты меты — один виджет «лейбл: значение» (#2654 S9):
    // лейбл и значение не рвутся при переносе по отдельности.
    for label in [
        "＋ Расписание",
        "Прошлый: 01.12 08:45",
        "Следующий: 02.12 03:00",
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
        !title_rect.intersects(ui.rect_label(&edit)) && !title_rect.intersects(ui.rect_label(&del)),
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

/// Порог переноса действия шапки — брейк мобильной шапки: ниже него
/// кнопка лежит под заголовком, выше — в его строке (`Sides`). Пинятся
/// обе стороны ±2px: выбор больше не зависит от замера ширины текста
/// (пороги 385/252 прежнего ручного переноса ушли вместе с ним), но
/// кнопка и счётчик обязаны не пересекаться на обеих сторонах.
fn assert_header_branch(ui: &UiTest, width: f32, btn: &str, chip: &str, same_row: bool) {
    let viewport = egui::vec2(width, 900.0);
    assert_inside(ui, viewport, btn);
    let btn_rect = ui.rect_label(btn);
    let chip_rect = ui.rect_label(chip);
    assert!(
        !btn_rect.intersects(chip_rect),
        "кнопка шапки пересекает счётчик на ширине {width}: кнопка {btn_rect:?}, счётчик {chip_rect:?}"
    );
    if same_row {
        assert!(
            (btn_rect.top() - chip_rect.top()).abs() < 20.0,
            "ширина {width} — сторона «влезает»: кнопка обязана быть в строке заголовка"
        );
    } else {
        assert!(
            btn_rect.top() > chip_rect.bottom(),
            "ширина {width} — сторона «перенос»: кнопка обязана лежать целиком ниже заголовка"
        );
    }
}

#[test]
fn schedule_header_button_threshold_both_sides() {
    let bp = uwuwu_ui::page::BP_MOBILE;
    for (width, same_row) in [(bp - 2.0, false), (bp + 2.0, true)] {
        let ui = schedule_ui(egui::vec2(width, 900.0), vec![seeded_cron()]);
        assert_header_branch(&ui, width, "＋ Расписание", "1 задача", same_row);
    }
}

#[test]
fn goals_header_button_threshold_both_sides() {
    // #2654 S5: кнопка целей в строке заголовка на любой ширине
    // эталона goals_mobile (inline_action_mobile) — порога
    // «перенос под заголовок» больше нет, обе стороны BP_MOBILE
    // держат одну строку.
    let bp = uwuwu_ui::page::BP_MOBILE;
    for (width, same_row) in [(bp - 2.0, true), (bp + 2.0, true)] {
        let mut ui = UiTest::new(egui::vec2(width, 900.0));
        ui.seed(|app| app.debug_seed_goals(vec![goal_row(1, "Цель-", "open")]));
        ui.settle();
        assert_header_branch(&ui, width, "＋ Цель", "1 цель", same_row);
    }
}

/// Постановка #2420: срезана была правая часть строк, включая
/// кнопку «Удалить» второй строки. Пин на одну строку этого не
/// ловит: вторая строка обязана держать свои иконки, мету и
/// клик удаления внутри 390 так же, как первая.
#[test]
fn mobile_390_second_cron_row_icons_meta_inside_delete_clickable() {
    // Arrange
    let mut second = cron_row(
        "hourly-sync",
        "Часовой синк и дедупликация вложений персоны",
        "0 * * * *",
    );
    second.last_fire_ms = Some(1_795_941_900_000); // LAST_MS - 2 дня: 29.11 08:45
    second.next_fire_ms = Some(1_796_266_800_000); // NEXT_MS + 1 день: 03.12 03:00
    let mut ui = schedule_ui(MOBILE_390, vec![seeded_cron(), second]);

    // Assert: иконки и мета второй строки целиком во вьюпорте,
    // заголовок не уходит под иконки.
    let edit = "Редактировать расписание: Часовой синк и дедупликация вложений персоны";
    let del = "Удалить расписание: Часовой синк и дедупликация вложений персоны";
    for label in [edit, del, "Прошлый: 29.11 08:45", "Следующий: 03.12 03:00"] {
        assert_inside(&ui, MOBILE_390, label);
    }
    let title_rect = ui.rect_label("Часовой синк и дедупликация вложений персоны");
    assert!(
        !title_rect.intersects(ui.rect_label(edit)) && !title_rect.intersects(ui.rect_label(del)),
        "иконки второй строки перекрывают её заголовок: {title_rect:?}"
    );

    // Act + Assert: клик удаления второй строки уходит в DELETE.
    ui.click_label(del);
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "DELETE /api/crons/hourly-sync"),
        "DELETE второй строки не ушёл: {:?}",
        ui.request_paths()
    );
}

/// Ветка переноса кнопки шапки (ширина уже порога): кнопка обязана
/// не только лежать целиком ниже заголовка, но и открывать модалку
/// — иначе перенос превращает действие в мёртвый пиксель.
#[test]
fn wrapped_schedule_header_button_below_threshold_opens_cron_modal() {
    // Arrange: 325px — сторона «перенос» (уже телефона, см. порог выше).
    let mut ui = schedule_ui(egui::vec2(325.0, 900.0), vec![seeded_cron()]);

    // Act
    ui.click_label("＋ Расписание");
    ui.harness.run_steps(30);
    ui.settle();

    // Assert
    assert!(
        ui.has_label("Новая задача расписания"),
        "перенесённая кнопка шапки «Расписание» не открыла модалку крона"
    );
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
        ui.rect_contains("Следующий:").top(),
        ui.rect_contains("Прошлый:").top(),
        "на десктопе мета-ряд крона обязан остаться одной строкой"
    );
}

/// #3237 (скриншот владельца): вкладка «Расписание» проекта показывает
/// только кроны своего проекта — крон другого проекта в выборке не рисуется,
/// даже если загружен общий список.
#[test]
fn schedule_shows_only_current_project_crons_3237() {
    let mut own = cron_row("own-cron", "Свой крон проекта", "0 2 * * *");
    own.project = "uwuwu".into();
    let mut foreign = cron_row("foreign-cron", "Чужой крон проекта", "0 3 * * *");
    foreign.project = "origa".into();
    let mut ui = schedule_ui(DESKTOP, vec![own, foreign]);
    assert!(
        ui.has_label("Свой крон проекта"),
        "свой крон не показан: {:?}",
        ui.request_paths()
    );
    assert!(
        !ui.has_label("Чужой крон проекта"),
        "чужой крон попал в расписание проекта"
    );
    // Визуальный страж: снимок расписания со смешанной выборкой
    // (фикстура вне инвентарного каталога, как rowh3176wide).
    let _serial = common::snapshot_serial_lock();
    let options = egui_kittest::SnapshotOptions::new().output_path("tests/fixtures3176");
    ui.harness
        .try_snapshot_options("sched3237", &options)
        .unwrap_or_else(|e| panic!("sched3237 snapshot failed: {e}"));
}
