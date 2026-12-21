//! Верхний экшен-блок карточки (#2937): поле комментария — носитель
//! причины статус-действий без модалки. Тексты уходят на провод
//! данными владельца: удаление — reason в DELETE, выход из Needs
//! attention — owner_answer в PATCH, пустая строка — reason в POST
//! /close; пустая причина запроса не шлёт, обычный переход
//! текст поля не тратит, занятость не двоит запрос.

mod common;

use common::{comment_row, task_card, UiTest, DESKTOP};
use egui_kittest::kittest::Queryable;
use uwuwu_ui::api::TaskCard;

fn seeded(card: TaskCard) -> UiTest {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| app.debug_seed_card(card));
    ui.settle();
    ui
}

fn first_rect(ui: &UiTest, needle: &str) -> egui::Rect {
    ui.harness
        .query_all_by_label_contains(needle)
        .next()
        .unwrap_or_else(|| panic!("узел «{needle}» не найден"))
        .rect()
}

fn na_card() -> TaskCard {
    let mut card = task_card(2937, "Задача в вопросе");
    card.status = "Needs attention".into();
    card.prev_status = Some("Testing".into());
    card
}

#[test]
fn delete_arms_then_sends_reason_from_field() {
    let mut ui = seeded(task_card(2395, "Задача на удаление"));
    ui.type_into("Новый комментарий", "причина удаления — дубль");
    ui.click_label("Удалить");
    ui.settle();
    assert!(
        ui.requests().iter().all(|r| r.method != "DELETE"),
        "первый клик только вооружает, DELETE нет: {:?}",
        ui.request_paths()
    );
    ui.click_label("Подтвердить удаление");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "DELETE")
        .expect("DELETE ушёл на провод");
    assert_eq!(req.path, "/api/tasks/2395");
    assert_eq!(req.body["reason"], "причина удаления — дубль");
}

#[test]
fn delete_with_empty_field_sends_no_request_and_shows_hint() {
    let mut ui = seeded(task_card(2395, "Задача на удаление"));
    ui.click_label("Удалить");
    ui.click_label("Подтвердить удаление");
    ui.settle();
    assert!(
        ui.requests().iter().all(|r| r.method != "DELETE"),
        "пустая причина: DELETE не уходит: {:?}",
        ui.request_paths()
    );
    assert!(
        ui.has_label_contains("Напишите причину в поле выше"),
        "подсказка пустой причины видна"
    );
}

#[test]
fn needs_attention_exit_sends_owner_answer_from_field() {
    let mut ui = seeded(na_card());
    ui.type_into("Новый комментарий", "владелец: продолжай");
    ui.click_label("Тестирование");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PATCH")
        .expect("PATCH ушёл на провод");
    assert_eq!(req.body["status"], "Testing");
    assert_eq!(req.body["owner_answer"], "владелец: продолжай");
}

#[test]
fn empty_reason_sends_no_request_and_shows_hint() {
    let mut ui = seeded(na_card());
    ui.click_label("Тестирование");
    ui.settle();
    assert!(
        ui.requests().iter().all(|r| r.method != "PATCH"),
        "пустая причина: PATCH не уходит: {:?}",
        ui.request_paths()
    );
    assert!(
        ui.has_label_contains("Напишите причину в поле выше"),
        "подсказка пустой причины видна"
    );
}

#[test]
fn busy_pending_does_not_duplicate_reason_submit() {
    let mut ui = seeded(na_card());
    ui.type_into("Новый комментарий", "владелец: продолжай");
    ui.click_label("Тестирование");
    ui.click_label("Тестирование");
    let n = ui
        .requests()
        .iter()
        .filter(|r| r.method == "PATCH")
        .count();
    assert_eq!(n, 1, "занятость не двоит запрос: {:?}", ui.request_paths());
}

/// #2587: пустая pre-dev строка из Wait кнопкой «Закрыть» уходит с
/// причиной из поля блока — POST /close с ней в теле, без окна.
#[test]
fn close_empty_row_posts_reason_from_field() {
    let mut card = task_card(2587, "Пустая строка из Wait");
    card.status = "Wait".into();
    let mut ui = seeded(card);
    ui.type_into("Новый комментарий", "передумал — не делаю");
    ui.click_label("Закрыть");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.path == "/api/tasks/2587/close")
        .expect("POST /close ушёл с причиной из поля");
    assert_eq!(req.body["reason"], "передумал — не делаю");
}

/// #2587 обратная сторона: строка с результатом закрывается сразу
/// с пустой причиной, текст поля не тратится.
#[test]
fn close_row_with_result_posts_empty_reason_immediately() {
    let mut card = task_card(2587, "Строка с итогом");
    card.status = "Wait".into();
    card.result = "Итог есть.".into();
    let mut ui = seeded(card);
    ui.type_into("Новый комментарий", "черновик комментария");
    ui.click_label("Закрыть");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.path == "/api/tasks/2587/close")
        .expect("POST /close ушёл сразу");
    assert_eq!(req.body["reason"], "");
    assert!(
        ui.has_value("черновик комментария"),
        "текст поля закрытием не потрачен"
    );
}

#[test]
fn reopen_sends_reason_from_field() {
    let mut card = task_card(2937, "Готовая задача");
    card.status = "Done".into();
    let mut ui = seeded(card);
    ui.type_into("Новый комментарий", "передумал, вернуть в работу");
    ui.click_label_contains("Вернуть в работу");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.path.ends_with("/reopen"))
        .expect("POST /reopen ушёл на провод");
    assert_eq!(req.body["reason"], "передумал, вернуть в работу");
}

/// Граница 4 владельца: переход без причины текст поля не тратит —
/// он остаётся черновиком комментария для «Отправить».
#[test]
fn normal_transition_keeps_field_text_for_comment() {
    let mut ui = seeded(task_card(2937, "Задача в работе"));
    ui.type_into("Новый комментарий", "заметка на потом");
    ui.click_label("Тестирование");
    let patch = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PATCH")
        .expect("PATCH перехода ушёл");
    assert_eq!(patch.body["status"], "Testing");
    assert!(
        patch.body.get("owner_answer").is_none(),
        "обычный переход причину не шлёт: {}",
        patch.body
    );
    ui.click_label("Отправить");
    let post = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.path.ends_with("/comments"))
        .expect("комментарий ушёл после перехода");
    assert_eq!(post.body["text"], "заметка на потом");
}

/// #2412: переход из Analys добивает отображаемые priority/automerge.
#[test]
fn analys_exit_patch_carries_displayed_priority() {
    let mut card = task_card(2408, "Задача из аналитики");
    card.status = "Analys".into();
    card.priority = String::new();
    card.automerge = false;
    let mut ui = seeded(card);
    ui.click_label("Ревью аналитики");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PATCH")
        .expect("PATCH ушёл на провод");
    assert_eq!(req.body["status"], "Review Analys");
    assert_eq!(req.body["priority"], "medium", "пустой приоритет — medium: {}", req.body);
    assert_eq!(req.body["automerge"], false);
}

#[test]
fn newest_comment_is_above_oldest_and_field_above_feed() {
    let mut card = task_card(2937, "Задача с комментариями");
    card.comments = vec![
        comment_row(1, "owner", "Старый комментарий маркер"),
        comment_row(2, "owner", "Новый комментарий маркер"),
    ];
    let ui = seeded(card);
    let old = first_rect(&ui, "Старый комментарий маркер");
    let new = first_rect(&ui, "Новый комментарий маркер");
    assert!(
        new.top() < old.top(),
        "новый комментарий выше старого: {new:?} vs {old:?}"
    );
    let field = ui.rect_label("Новый комментарий");
    assert!(
        field.top() < new.top(),
        "поле ответа над лентой: поле {field:?}, новый {new:?}"
    );
}

#[test]
fn result_block_is_on_top_when_present() {
    let mut card = task_card(2937, "Задача с итогом");
    card.result = "Итог маркер текста.".into();
    card.comments = vec![comment_row(1, "owner", "Комментарий маркер")];
    let ui = seeded(card);
    let itog = first_rect(&ui, "ИТОГ");
    let field = ui.rect_label("Новый комментарий");
    assert!(
        itog.top() < field.top(),
        "блок «Итог» выше экшен-блока: {itog:?} vs {field:?}"
    );
}

#[test]
fn result_block_hidden_when_result_empty() {
    let ui = seeded(task_card(2937, "Новая задача"));
    assert!(!ui.has_label("ИТОГ"), "пустой итог: блока «Итог» нет");
    assert!(
        !ui.has_label_contains("Итога ещё нет"),
        "пустой итог: заглушки нет"
    );
}
