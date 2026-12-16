//! Вкладка «Секреты» (#2507): клик по вкладке грузит список без
//! значений, показ — только явным reveal, сохранение модалок ходит
//! PUT с кодировкой среза 2, удаление — только через подтверждение.
mod common;

use common::{secret_rows, UiTest, DESKTOP};
use uwuwu_ui::api::Msg;

#[test]
fn tab_click_loads_list_and_reveal_only_on_action() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| app.debug_seed_board(vec![]));
    ui.settle();
    ui.click_label("Секреты");
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "GET /api/projects/uwuwu/secrets"),
        "клик по вкладке читает список: {:?}",
        ui.request_paths()
    );
    ui.inject(Msg::Secrets(secret_rows()));
    ui.settle();
    assert!(ui.has_label_contains("SENTRY_AUTH_TOKEN"), "ключ виден");
    assert!(ui.has_label_contains("••••"), "маска видна");
    assert!(
        !ui.has_label_contains("sentryvalue2507"),
        "значения в списке нет до reveal"
    );
    ui.click_label("Показать секрет: SENTRY_AUTH_TOKEN");
    // Двойной клик до ответа: второй reveal не уходит (ревью #2507 —
    // одно событие показа в логе сервера на одно намерение).
    ui.click_label("Показать секрет: SENTRY_AUTH_TOKEN");
    let reveal_count = ui
        .request_paths()
        .iter()
        .filter(|p| p.ends_with("/reveal"))
        .count();
    assert_eq!(
        reveal_count,
        1,
        "reveal в полёте один: {:?}",
        ui.request_paths()
    );
    ui.inject(Msg::SecretRevealed {
        project: "uwuwu".into(),
        key: "SENTRY_AUTH_TOKEN".into(),
        value: Ok("sentryvalue2507".into()),
    });
    ui.settle();
    assert!(ui.has_label_contains("sentryvalue"), "значение показано");
    // Ответ reveal чужого проекта (смена переключателя во время RTT)
    // в карту текущего не кладётся (ревью #2507).
    ui.click_label("Показать секрет: OPENAI_API_KEY");
    ui.inject(Msg::SecretRevealed {
        project: "other".into(),
        key: "OPENAI_API_KEY".into(),
        value: Ok("stale-value-2507".into()),
    });
    ui.settle();
    assert!(
        !ui.has_label_contains("stale-value"),
        "значение чужого проекта отброшено"
    );
    ui.click_label("Скрыть секрет: SENTRY_AUTH_TOKEN");
    assert!(
        !ui.has_label_contains("sentryvalue"),
        "скрытие убирает значение"
    );
}

#[test]
fn create_modal_sends_put_with_value_and_description() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| app.debug_seed_secrets(secret_rows()));
    ui.settle();
    ui.click_label("Новый секрет");
    ui.type_into("Название", "NEW_KEY");
    ui.type_into("Описание", "Новое описание");
    // Показываем вводимое значение: у password-поля значение в дереве
    // доступности скрыто, type_into его не видит.
    ui.click_label("Показать значение");
    ui.type_into("Значение", "typed-value-1");
    ui.click_label("Сохранить");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .expect("PUT модалки");
    assert_eq!(req.path, "/api/projects/uwuwu/secrets/NEW_KEY");
    assert_eq!(req.body["value"], "typed-value-1");
    assert_eq!(req.body["description"], "Новое описание");
    ui.inject(Msg::Done(Ok(serde_json::json!({ "ok": true }))));
    ui.settle();
    assert!(
        !ui.has_label_contains("Название"),
        "Done(Ok) закрыл модалку создания"
    );
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "GET /api/projects/uwuwu/secrets"),
        "после сохранения список перечитался: {:?}",
        ui.request_paths()
    );
}

/// Правка только описания: пустое поле значения кодируется
/// отсутствием поля `value` в теле PUT (план, срез 2).
#[test]
fn edit_without_value_sends_no_value_field() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_secrets(secret_rows());
        app.debug_open_secret(secret_rows()[0].clone());
    });
    ui.settle();
    ui.click_label("Сохранить");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .expect("PUT модалки правки");
    assert_eq!(req.path, "/api/projects/uwuwu/secrets/SENTRY_AUTH_TOKEN");
    assert!(
        req.body.get("value").is_none(),
        "value отсутствует: {req:?}"
    );
    assert_eq!(req.body["description"], "Токен Sentry для стенда");
}

/// Удаление — только подтверждением; 404 на DELETE трактуется как
/// «уже удалён»: окно закрыто, список тихо перечитан.
#[test]
fn delete_requires_confirmation_and_404_refreshes_silently() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| app.debug_seed_secrets(secret_rows()));
    ui.settle();
    ui.click_label("Удалить секрет: SENTRY_AUTH_TOKEN");
    assert!(
        ui.has_label_contains("будет удалён из проекта"),
        "предупреждение макета видно"
    );
    assert!(
        !ui.request_paths().iter().any(|p| p.starts_with("DELETE")),
        "без подтверждения DELETE не уходит: {:?}",
        ui.request_paths()
    );
    ui.click_label("Подтвердить удаление секрета");
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "DELETE /api/projects/uwuwu/secrets/SENTRY_AUTH_TOKEN"),
        "подтверждение уходит DELETE: {:?}",
        ui.request_paths()
    );
    ui.clear_requests();
    ui.inject(Msg::Done(Err(
        "HTTP 404: {\"error\":\"секрет отсутствует\"}".into(),
    )));
    ui.settle();
    assert!(
        !ui.has_label_contains("будет удалён из проекта"),
        "404 закрыл подтверждение"
    );
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "GET /api/projects/uwuwu/secrets"),
        "список тихо перечитался: {:?}",
        ui.request_paths()
    );
}

/// Отмена подтверждения удаления: DELETE не уходит, окно закрыто,
/// строка секрета на месте — владелец передумал, ничего не потеряно.
#[test]
fn delete_cancel_sends_no_delete_and_keeps_row() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| app.debug_seed_secrets(secret_rows()));
    ui.settle();
    ui.click_label("Удалить секрет: SENTRY_AUTH_TOKEN");
    assert!(ui.has_label_contains("будет удалён из проекта"));
    ui.click_label("Отмена");
    ui.settle();
    assert!(
        !ui.has_label_contains("будет удалён из проекта"),
        "отмена закрыла подтверждение"
    );
    assert!(
        !ui.request_paths().iter().any(|p| p.starts_with("DELETE")),
        "DELETE не ушёл: {:?}",
        ui.request_paths()
    );
    assert!(
        ui.has_label_contains("SENTRY_AUTH_TOKEN"),
        "секрет остался в списке"
    );
}

/// Ошибка reveal: значение не показано, а in-flight сброшен —
/// повторный клик владельца уходит вторым запросом, а не молча
/// тонет в guard первого клика.
#[test]
fn reveal_failure_clears_in_flight_so_retry_sends_again() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| app.debug_seed_secrets(secret_rows()));
    ui.settle();
    ui.click_label("Показать секрет: SENTRY_AUTH_TOKEN");
    ui.inject(Msg::SecretRevealed {
        project: "uwuwu".into(),
        key: "SENTRY_AUTH_TOKEN".into(),
        value: Err("HTTP 500: {\"error\":\"store unavailable\"}".into()),
    });
    ui.settle();
    assert!(
        !ui.has_label_contains("sentryvalue2507"),
        "значение после ошибки не показано"
    );
    ui.click_label("Показать секрет: SENTRY_AUTH_TOKEN");
    let reveal_count = ui
        .request_paths()
        .iter()
        .filter(|p| p.ends_with("/reveal"))
        .count();
    assert_eq!(
        reveal_count,
        2,
        "повторный показ после ошибки: {:?}",
        ui.request_paths()
    );
}

/// Отказ сохранения: модалка остаётся открытой, ввод цел, текст
/// ошибки сервера виден внутри окна.
#[test]
fn create_failure_keeps_modal_and_input() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_secrets(secret_rows());
        app.debug_open_new_secret();
    });
    ui.settle();
    ui.type_into("Название", "BAD_KEY");
    ui.click_label("Показать значение");
    ui.type_into("Значение", "typed-value-2");
    ui.click_label("Сохранить");
    ui.inject(Msg::Done(Err(
        "HTTP 400: {\"error\":\"плохой ключ\"}".into()
    )));
    ui.settle();
    assert!(ui.has_label_contains("плохой ключ"), "ошибка в модалке");
    assert!(ui.has_value("typed-value-2"), "ввод значения цел");
    // Подписи модалки — mono uppercase эталона (#2654 S8 по HTML
    // secrets_modal_create; прежний plain-регистр #2551 S6 снят).
    assert!(ui.has_label_contains("НАЗВАНИЕ"), "модалка открыта");
}

/// #2595: правка без тоггла «Заменить значение» поле значения не
/// показывает и value на провод не шлёт; с тогглом — шлёт введённое.
#[test]
fn edit_value_only_via_replace_toggle() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_secrets(secret_rows());
        app.debug_open_secret(secret_rows()[0].clone());
    });
    ui.settle();
    assert!(
        ui.has_label_contains("не изменится"),
        "подсказка неизменности видна"
    );
    ui.click_label("Сохранить");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .expect("PUT правки без значения");
    assert!(req.body.get("value").is_none(), "value не ушёл: {req:?}");

    // Первое сохранение завершается Done(Ok) (модалка закрыта, pending
    // снят) — правку открываем заново и только теперь включаем замену.
    ui.inject(Msg::Done(Ok(serde_json::json!({ "ok": true }))));
    ui.settle();
    ui.clear_requests();
    ui.seed(|app| app.debug_open_secret(secret_rows()[0].clone()));
    ui.settle();
    ui.click_label("Заменить значение");
    ui.settle();
    assert!(
        ui.has_label_contains("перезапишет его новым"),
        "предупреждение перезаписи видно"
    );
    ui.click_label("Показать значение");
    ui.type_into("Значение", "brand-new-value");
    ui.click_label("Сохранить");
    let req = ui
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .expect("PUT замены значения");
    assert_eq!(req.body["value"], "brand-new-value");
}
