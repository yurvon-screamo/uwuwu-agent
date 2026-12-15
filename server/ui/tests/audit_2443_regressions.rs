//! Регрессионные пины тестера по аудиту #2443 (33 снимка):
//! статическая подсказка открытия inline-картинки и выбор стадии
//! в пикере выхода из Needs attention. Пин «+N»-пилюль заменён
//! пином таблицы свойств S5 #2508 (пилюли и схлопывание удалены
//! эталоном). Снапшоты покрывают вид; здесь — поведение.
mod common;

use common::{seed_for_screen, UiTest};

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
    // Подписи таблицы — без двоеточий (#2531 S3, эталон justify-between);
    // прежний пин с «Приоритет:» переписан осознанно по матрице S0.
    assert!(
        ui.has_label_contains("Приоритет"),
        "таблица свойств карточки обязана быть видна сразу"
    );
    assert!(
        !ui.has_label_contains("Приоритет:"),
        "двоеточие в подписи эталоном не предусмотрено"
    );
    assert!(
        ui.has_label_contains("Сложность"),
        "таблица свойств карточки обязана быть видна сразу"
    );
}

/// Inline-картинка в постановке: рамка с доступным именем и футер
/// эталона «имя файла слева — разрешение справа — кнопка ×»
/// (#2531 S4; прежняя статическая подсказка «открывается по клику»
/// переписана осознанно по матрице S0 — эталона у неё нет).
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
        !ui.has_label_contains("открывается по клику"),
        "подсказка «открывается по клику» эталоном #2531 снята"
    );
    assert!(
        ui.has_label_contains("Открыть изображение:"),
        "кнопка × футера открывает оригинал"
    );
}

/// Пикер NA без prev_status (S7 #2508): стадия выбирается компактным
/// комбобоксом «СТАДИЯ-ИСТОЧНИК», «В работу» уводит PATCH с выбранной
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
