//! Верхний экшен-блок карточки (#2937): поле комментария — носитель
//! причины статус-действий без модалки. Тексты уходят на провод
//! данными владельца: удаление — reason в DELETE, выход из Needs
//! attention — owner_answer в PATCH, пустая строка — reason в POST
//! /close; пустая причина запроса не шлёт, обычный переход
//! текст поля не тратит, занятость не двоит запрос.

mod common;

use common::{comment_row, task_card, UiTest, DESKTOP};
use egui_kittest::kittest::Queryable;
use uwuwu_ui::api::{Msg, TaskCard};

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
    let n = ui.requests().iter().filter(|r| r.method == "PATCH").count();
    assert_eq!(n, 1, "занятость не двоит запрос: {:?}", ui.request_paths());
}

/// #2587: пустая pre-dev строка из Wait кнопкой «Закрыть» уходит с
/// причиной из поля блока — POST /close с ней в теле, без окна.
#[test]
fn close_empty_row_posts_reason_from_field() {
    let mut card = task_card(2587, "Пустая строка из Wait");
    card.status = "Wait".into();
    card.close_needs_reason = true;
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
    ui.click_label("К выполнению");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PATCH")
        .expect("PATCH ушёл на провод");
    assert_eq!(req.body["status"], "Todo");
    assert_eq!(
        req.body["priority"], "medium",
        "пустой приоритет — medium: {}",
        req.body
    );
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

/// NA без prev и без выбранной стадии: кнопка недоступна, запрос
/// не уходит, подсказка называет причину (ревью Common-2).
#[test]
fn na_without_target_no_request_and_hint() {
    let mut card = task_card(2937, "NA без источника");
    card.status = "Needs attention".into();
    card.prev_status = None;
    let mut ui = seeded(card);
    ui.type_into("Новый комментарий", "слово владельца");
    ui.click_label("В работу");
    ui.settle();
    assert!(
        ui.requests().iter().all(|r| r.method != "PATCH"),
        "без стадии PATCH не уходит: {:?}",
        ui.request_paths()
    );
    assert!(
        ui.has_label_contains("Сначала выберите стадию"),
        "подсказка выбора стадии видна"
    );
}

/// Вооружение удаления не переживает смену карточки (ревью Common-3).
#[test]
fn delete_arm_resets_on_card_switch() {
    let mut ui = seeded(task_card(101, "Первая задача"));
    ui.click_label("Удалить");
    ui.settle();
    assert!(ui.has_label("Подтвердить удаление"), "удаление вооружено");
    ui.seed(|app| app.debug_seed_card(task_card(202, "Вторая задача")));
    ui.settle();
    ui.seed(|app| app.debug_seed_card(task_card(101, "Первая задача")));
    ui.settle();
    assert!(
        !ui.has_label("Подтвердить удаление"),
        "возврат на карточку: вооружение сброшено"
    );
    assert!(ui.has_label("Удалить"), "кнопка снова первичная");
}

/// Reopen пустой строки с пустым полем: запроса нет, подсказка есть.
#[test]
fn reopen_empty_field_no_request_and_hint() {
    let mut card = task_card(2937, "Готовая задача");
    card.status = "Done".into();
    let mut ui = seeded(card);
    ui.click_label_contains("Вернуть в работу");
    ui.settle();
    assert!(
        ui.requests()
            .iter()
            .all(|r| !(r.method == "POST" && r.path.ends_with("/reopen"))),
        "пустая причина: reopen не уходит: {:?}",
        ui.request_paths()
    );
    assert!(ui.has_label_contains("Напишите причину в поле выше"));
}

/// Close пустой строки с пустым полем: запроса нет, подсказка есть.
#[test]
fn close_empty_row_empty_field_no_request_and_hint() {
    let mut card = task_card(2587, "Пустая строка из Wait");
    card.status = "Wait".into();
    card.close_needs_reason = true;
    let mut ui = seeded(card);
    ui.click_label("Закрыть");
    ui.settle();
    assert!(
        ui.requests()
            .iter()
            .all(|r| !(r.method == "POST" && r.path.ends_with("/close"))),
        "пустая причина: close не уходит: {:?}",
        ui.request_paths()
    );
    assert!(ui.has_label_contains("Напишите причину в поле выше"));
}

/// uwuwu#3572: директ-строку в «Проверке владельцем» без ветки, PR и
/// «Итога» владелец закрывает сам — кнопка сразу шлёт close без причины,
/// подсказки нет. Не-директ строка в том же статусе причину требует.
#[test]
fn direct_row_in_review_closes_without_reason_3572() {
    let mut card = task_card(3572, "Директ-строка на приёмке");
    card.status = "Review".into();
    card.direct = true;
    let mut ui = seeded(card);
    ui.click_label("Закрыть");
    ui.settle();
    assert!(
        ui.requests()
            .iter()
            .any(|r| r.method == "POST" && r.path.ends_with("/close")),
        "close ушёл без причины: {:?}",
        ui.request_paths()
    );
    assert!(!ui.has_label_contains("Напишите причину в поле выше"));

    let mut plain = task_card(3573, "Фабричная строка на приёмке");
    plain.status = "Review".into();
    plain.direct = false;
    plain.close_needs_reason = true;
    let mut ui = seeded(plain);
    ui.click_label("Закрыть");
    ui.settle();
    assert!(
        !ui.requests()
            .iter()
            .any(|r| r.method == "POST" && r.path.ends_with("/close")),
        "не-директ пустая строка: close не уходит: {:?}",
        ui.request_paths()
    );
    assert!(ui.has_label_contains("Напишите причину в поле выше"));
}

/// Причина из одних пробелов запрос не отправляет (#2608).
#[test]
fn spaces_only_reason_no_request() {
    let mut ui = seeded(na_card());
    ui.type_into("Новый комментарий", "   ");
    ui.click_label("Тестирование");
    ui.settle();
    assert!(
        ui.requests().iter().all(|r| r.method != "PATCH"),
        "пробелы — не причина: {:?}",
        ui.request_paths()
    );
    assert!(ui.has_label_contains("Напишите причину в поле выше"));
}

/// Комментарий в полёте блокирует следом идущее действие причиной:
/// тот же текст не уходит дважды (POST комментария + PATCH).
#[test]
fn comment_in_flight_blocks_reason_action() {
    let mut ui = seeded(na_card());
    ui.type_into("Новый комментарий", "владелец: продолжай");
    ui.click_label("Отправить");
    ui.click_label("Тестирование");
    let patches = ui.requests().iter().filter(|r| r.method == "PATCH").count();
    let posts = ui
        .requests()
        .iter()
        .filter(|r| r.method == "POST" && r.path.ends_with("/comments"))
        .count();
    assert_eq!(
        posts,
        1,
        "комментарий ушёл один раз: {:?}",
        ui.request_paths()
    );
    assert_eq!(
        patches,
        0,
        "PATCH следом не двоит текст: {:?}",
        ui.request_paths()
    );
}

/// Подсказка пустой причины не переживает уход на другую карточку
/// и возврат (ревью Low): сброс в экшен-блоке по чужому номеру.
#[test]
fn reason_hint_resets_on_card_switch() {
    let mut ui = seeded(na_card());
    ui.click_label("Тестирование");
    ui.settle();
    assert!(
        ui.has_label_contains("Напишите причину в поле выше"),
        "подсказка видна"
    );
    ui.seed(|app| app.debug_seed_card(task_card(202, "Другая задача")));
    ui.settle();
    ui.seed(|app| app.debug_seed_card(na_card()));
    ui.settle();
    assert!(
        !ui.has_label_contains("Напишите причину в поле выше"),
        "возврат на карточку: подсказка сброшена"
    );
}

/// После успешного действия с причиной подсказка ответа не висит
/// над очищенным полем: reply_to сброшен в on_done_ok.
#[test]
fn reply_to_cleared_after_reason_action() {
    let mut card = na_card();
    card.comments = vec![comment_row(5, "owner", "Комментарий для ответа")];
    let mut ui = seeded(card);
    ui.click_label("Ответить");
    ui.settle();
    assert!(
        ui.has_label_contains("Ответ на комментарий #5"),
        "подсказка ответа видна до действия"
    );
    ui.type_into("Новый комментарий", "владелец: продолжай");
    ui.click_label("Тестирование");
    // Сервер принял сохранение: Done(Ok) чистит поле и reply_to.
    ui.inject(Msg::Done(Ok(serde_json::json!({ "ok": true }))));
    ui.settle();
    assert!(
        !ui.has_label_contains("Ответ на комментарий #5"),
        "после действия причины подсказка снята"
    );
}

/// Уход с карточки на доску сбрасывает вооружение удаления:
/// возврат на ту же карточку не воскрешает «Подтвердить удаление».
#[test]
fn delete_arm_resets_on_board_return() {
    let mut ui = seeded(task_card(101, "Первая задача"));
    ui.click_label("Удалить");
    ui.settle();
    assert!(ui.has_label("Подтвердить удаление"), "вооружено");
    ui.click_label("К доске");
    ui.settle();
    ui.seed(|app| app.debug_seed_card(task_card(101, "Первая задача")));
    ui.settle();
    assert!(
        !ui.has_label("Подтвердить удаление"),
        "после доски вооружение сброшено"
    );
}
