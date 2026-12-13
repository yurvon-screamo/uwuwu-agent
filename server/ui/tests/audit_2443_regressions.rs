//! Регрессионные пины тестера по аудиту #2443 (33 снимка):
//! кликабельное раскрытие «+N» узких пилюль (Low ревью раунда 1),
//! статическая подсказка открытия inline-картинки и выбор стадии
//! в пикере выхода из Needs attention (раньше список выглядел
//! статичным текстом). Снапшоты покрывают вид; здесь — поведение.
mod common;

use common::{seed_for_screen, UiTest};
use egui_kittest::kittest::{NodeT, Queryable};

/// Видна ли пилюля свойства с доступным именем `name`: поиск по узлам
/// с «Разработка» в значении, сверка — по accesskit-метке узла
/// (заголовок колонки «Разработка» той же подписью не является).
fn pill_visible(ui: &UiTest) -> bool {
    ui.harness
        .query_all_by_label_contains("Разработка")
        .any(|n| {
            n.accesskit_node()
                .label()
                .map(|l| l == "Свойство: Разработка")
                .unwrap_or(false)
        })
}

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
    // Четвёртая пилюля карточки #2265 («Разработка») до клика свёрнута
    // в «+1»: узла свойства с этим доступным именем быть не должно.
    assert!(
        !pill_visible(&ui),
        "до клика пилюля «Разработка» обязана быть скрыта за «+N»"
    );
    ui.click_label_contains("Ещё свойства");
    assert!(
        !ui.has_label_contains("Ещё свойства"),
        "после клика «+N» узел сворачивания обязан исчезнуть (все свойства показаны)"
    );
    // Позитивный исход клика (Common ревью тестов): скрытая пилюля
    // именно появляется, а не только уходит экспандер.
    assert!(
        pill_visible(&ui),
        "после клика «+N» скрытая пилюля «Разработка» обязана быть видна"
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
