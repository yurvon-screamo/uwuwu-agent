//! Регрессионные пины тестера по аудиту #2443 (33 снимка):
//! кликабельное раскрытие «+N» узких пилюль (Low ревью раунда 1),
//! статическая подсказка открытия inline-картинки и выбор стадии
//! в пикере выхода из Needs attention (раньше список выглядел
//! статичным текстом). Снапшоты покрывают вид; здесь — поведение.
mod common;

use common::{seed_for_screen, UiTest};

/// Узкая колонка доски: «+N» — не ховер-текст, а кликабельный узел;
/// клик раскрывает скрытые свойства (доступно с тача и клавиатуры).
#[test]
fn narrow_board_plus_n_click_expands_hidden_pills() {
    let mut ui = UiTest::new(egui::vec2(1200.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "board-narrow-long-titles"));
    ui.settle();
    assert!(
        ui.has_label_contains("Ещё свойства"),
        "в узкой колонке скрытая пилюля обязана иметь узел «Ещё свойства…»"
    );
    ui.click_label_contains("Ещё свойства");
    assert!(
        !ui.has_label_contains("Ещё свойства"),
        "после клика «+N» узел сворачивания обязан исчезнуть (все свойства показаны)"
    );
}

/// Inline-картинка в постановке: рамка с доступным именем и
/// статическая подсказка «открывается по клику» без ховера.
#[test]
fn inline_image_has_accessible_name_and_static_open_hint() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "card-inline-image"));
    ui.settle();
    // Имя файла в доступном дереве рвётся ZWSP (soft-breaks длинного
    // токена), поэтому ассерт — по префиксу и хвосту подсказки.
    assert!(
        ui.has_label_contains("Изображение: inline"),
        "у картинки в постановке обязано быть доступное имя с именем файла"
    );
    assert!(
        ui.has_label_contains("открывается по клику"),
        "статическая подсказка открытия обязана читаться без ховера"
    );
}

/// Пикер NA без prev_status: клик по стадии списка выбирает её,
/// «Подтвердить» уводит PATCH с выбранной стадией и причиной.
#[test]
fn na_picker_stage_click_sends_patch_with_stage() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "card-na-picker"));
    ui.settle();
    ui.click_label("Дизайн");
    ui.type_into("Причина", "передумал владелец");
    ui.click_label("Подтвердить");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PATCH")
        .expect("PATCH выбора стадии ушёл на провод");
    assert_eq!(req.path, "/api/tasks/2359");
    assert_eq!(req.body["status"], "Design");
    assert_eq!(req.body["owner_answer"], "передумал владелец");
}
