//! Регрессионные пины тестера по аудиту #2443 (33 снимка):
//! статическая подсказка открытия inline-картинки и выбор стадии
//! в пикере выхода из Needs attention. Пин «+N»-пилюль заменён
//! пином таблицы свойств S5 #2508 (пилюли и схлопывание удалены
//! эталоном). Снапшоты покрывают вид; здесь — поведение.
mod common;

use common::{seed_for_screen, UiTest};
use egui_kittest::kittest::{NodeT, Queryable};

/// Узкая колонка доски (S5 #2508): карточка показывает строку этапа
/// и нижнюю таблицу «Приоритет/Сложность» сразу — узла «Ещё свойства»
/// (+N-схлопывание пилюль) больше нет.
#[test]
fn narrow_board_card_shows_property_table_without_expander() {
    let mut ui = UiTest::new(egui::vec2(1200.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "board-narrow-long-titles"));
    ui.settle();
    assert!(
        !ui.has_label_contains("Ещё свойства"),
        "«+N»-схлопывания пилюль в эталоне нет — узла быть не должно"
    );
    assert!(
        ui.has_label_contains("Разработка"),
        "строка этапа карточки #2265 обязана быть видна без раскрытия"
    );
    assert!(
        ui.has_label_contains("Приоритет:"),
        "таблица свойств карточки обязана быть видна сразу"
    );
    assert!(
        ui.has_label_contains("Сложность:"),
        "таблица свойств карточки обязана быть видна сразу"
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
    // токена); ассерт с тем же ZWSP различает картинку постановки
    // (inline-photo.jpg) и гифку комментария (inline-anim.gif).
    assert!(
        ui.has_label_contains("inline-\u{200b}photo.jpg"),
        "у картинки в постановке обязано быть доступное имя с именем файла"
    );
    assert!(
        ui.has_label_contains("открывается по клику"),
        "статическая подсказка открытия обязана читаться без ховера"
    );
}

/// Пикер NA без prev_status (S7 #2508): стадия выбирается компактным
/// комбобоксом «Стадия-источник», «В работу» уводит PATCH с выбранной
/// стадией и причиной.
#[test]
fn na_picker_stage_click_sends_patch_with_stage() {
    let mut ui = UiTest::new(egui::vec2(1440.0, 900.0));
    ui.seed(|app| seed_for_screen(app, "card-na-picker"));
    ui.settle();
    ui.click_label("СТАДИЯ-ИСТОЧНИК");
    ui.settle();
    ui.click_label("Дизайн");
    ui.settle();
    ui.type_into("Причина", "передумал владелец");
    ui.settle();
    // Подтверждение модалки — «Подтвердить выход» (доступное имя
    // отличается от кнопки шапки «В работу», S7 #2508).
    ui.click_label("Подтвердить выход");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PATCH")
        .expect("PATCH выбора стадии ушёл на провод");
    assert_eq!(req.path, "/api/tasks/2359");
    assert_eq!(req.body["status"], "Design");
    assert_eq!(req.body["owner_answer"], "передумал владелец");
}
