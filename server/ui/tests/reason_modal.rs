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
    ui.click_label("Подтвердить");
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
    ui.click_label("Подтвердить");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PATCH")
        .expect("PATCH ушёл на провод");
    assert_eq!(req.body["status"], "Testing");
    assert_eq!(req.body["owner_answer"], "владелец: продолжай");
}
