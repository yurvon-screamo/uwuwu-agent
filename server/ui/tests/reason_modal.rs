//! Тексты модалки причин уходят на провод как данные владельца (#2395):
//! удаление — полем reason в DELETE, выход из Needs attention —
//! owner_answer в PATCH. Сервер записывает их комментарием владельца.
mod common;

use common::{task_card, UiTest, DESKTOP};

#[test]
fn delete_modal_sends_reason_text() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_card(task_card(2395, "Задача на удаление"));
        app.debug_open_reason("delete", 2395, "причина удаления — дубль");
    });
    ui.settle();
    // E4 #2425: кнопка удаления — красная «Удалить задачу», не «Подтвердить».
    ui.click_label("Удалить задачу");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "DELETE")
        .expect("DELETE ушёл на провод");
    assert_eq!(req.path, "/api/tasks/2395");
    assert_eq!(req.body["reason"], "причина удаления — дубль");
}

#[test]
fn needs_attention_modal_sends_owner_answer() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        let mut card = task_card(2395, "Задача в вопросе");
        card.status = "Needs attention".into();
        card.prev_status = Some("Testing".into());
        app.debug_seed_card(card);
        app.debug_open_reason("status:Testing", 2395, "владелец: продолжай");
    });
    ui.settle();
    ui.click_label("Подтвердить выход");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PATCH")
        .expect("PATCH ушёл на провод");
    assert_eq!(req.body["status"], "Testing");
    assert_eq!(req.body["owner_answer"], "владелец: продолжай");
}

/// #2412: переход из Analys добивает отображаемые priority/automerge в
/// PATCH — гейт Analys exit не бьёт владельца отказом при «Среднем» в UI.
#[test]
fn analys_exit_patch_carries_displayed_priority() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        let mut card = task_card(2408, "Задача из аналитики");
        card.status = "Analys".into();
        card.priority = String::new();
        card.automerge = false;
        app.debug_seed_card(card);
    });
    ui.settle();
    ui.click_label("Ревью аналитики");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PATCH")
        .expect("PATCH ушёл на провод");
    assert_eq!(req.body["status"], "Review Analys");
    assert_eq!(
        req.body["priority"], "medium",
        "пустой приоритет — отображаемый medium: {}",
        req.body
    );
    assert_eq!(req.body["automerge"], false);
}

/// #2587: пустая pre-dev строка из Wait кнопкой «Закрыть» уходит в
/// модалку причины (иначе гард #2497 отказывает молчаливому Done) —
/// POST /close уходит только после ввода причины, с ней в теле.
#[test]
fn close_empty_row_opens_reason_modal_then_posts_reason() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        let mut card = task_card(2587, "Пустая строка из Wait");
        card.status = "Wait".into();
        app.debug_seed_card(card);
    });
    ui.settle();
    ui.click_label("Закрыть");
    ui.settle();
    assert!(
        ui.requests()
            .iter()
            .all(|r| r.path != "/api/tasks/2587/close"),
        "без причины POST /close не уходит: {:?}",
        ui.requests()
    );
    ui.type_into("Причина", "передумал — не делаю");
    ui.click_label("Закрыть задачу");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.path == "/api/tasks/2587/close")
        .expect("POST /close ушёл после причины");
    assert_eq!(req.body["reason"], "передумал — не делаю");
}

/// #2587 обратная сторона: строка с результатом закрывается сразу,
/// без модалки (прежнее поведение #2373).
#[test]
fn close_row_with_result_posts_immediately_without_modal() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        let mut card = task_card(2587, "Строка с итогом");
        card.status = "Wait".into();
        card.result = "Итог есть.".into();
        app.debug_seed_card(card);
    });
    ui.settle();
    ui.click_label("Закрыть");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.path == "/api/tasks/2587/close")
        .expect("POST /close ушёл сразу");
    assert_eq!(req.body["reason"], "");
}
