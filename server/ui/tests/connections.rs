//! Экран «OAuth клиенты» (#2375, глобальный с #2476): вход из общей
//! шапки грузит список, регистрация уходит постом и показывает
//! секрет один раз, открытая модалка блокирует автоопрос.
mod common;

use common::{connection_row, UiTest, DESKTOP};
use uwuwu_ui::api::Msg;

#[test]
fn global_nav_click_loads_connections_then_list_shows() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| app.debug_seed_board(vec![]));
    ui.settle();
    // Вкладки в workspace больше нет (#2476): путь — Проекты (общая
    // шапка) → OAuth клиенты, как у Устройств (#2415).
    ui.click_label("Проекты");
    ui.settle();
    ui.click_label("OAuth клиенты");
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "GET /api/oauth-clients"),
        "клик по пункту шапки читает список: {:?}",
        ui.request_paths()
    );
    ui.inject(Msg::Connections(vec![connection_row(
        "client-alpha",
        "Основной клиент",
        true,
    )]));
    ui.settle();
    assert!(ui.has_label_contains("Основной клиент"), "строка видна");
    assert!(ui.has_label_contains("активен"), "статус authorized виден");
}

#[test]
fn register_shows_secret_once_and_close_clears() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_connections(vec![]);
        app.debug_open_connection_register();
    });
    ui.settle();
    ui.click_label("Зарегистрировать");
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "POST /api/oauth-clients"),
        "регистрация уходит постом: {:?}",
        ui.request_paths()
    );
    ui.inject(Msg::Registered {
        client_id: "client-new".into(),
        client_secret: "test-secret-value".into(),
    });
    ui.settle();
    // Секрет рендерится soft_breaks-цитатой (ZWSP после дефисов) —
    // ищем середину токена.
    assert!(
        ui.has_label_contains("secret"),
        "секрет показан на экране успеха"
    );
    ui.click_label("Я скопировал и сохранил секрет клиента");
    ui.click_label("Готово");
    assert!(
        !ui.has_label_contains("secret"),
        "закрытие модалки очищает секрет"
    );
}

/// Ревью #2375 (Common): закрытие формы во время полёта POST не
/// должно терять единственный показ секрета — приход Registered
/// открывает экран секрета обратно.
#[test]
fn registered_reopens_modal_after_close_in_flight() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_connections(vec![]);
        app.debug_open_connection_register();
    });
    ui.settle();
    ui.click_label("Зарегистрировать");
    // POST в полёте (мок молчит) — владелец закрывает форму.
    ui.click_label("Отмена");
    ui.inject(Msg::Registered {
        client_id: "client-new".into(),
        client_secret: "test-secret-value".into(),
    });
    ui.settle();
    assert!(
        ui.has_label_contains("secret"),
        "секрет показан, хотя форму закрыли в полёте"
    );
}

/// Удаление с подтверждением (#2375): первичная кнопка модалки
/// уходит DELETE по client_id; Done(Ok) закрывает подтверждение
/// и перечитывает список.
#[test]
fn delete_confirm_sends_delete_and_done_closes() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_connections(vec![connection_row(
            "client-alpha",
            "Основной клиент",
            true,
        )]);
        app.debug_open_connection_delete("client-alpha", "Основной клиент");
    });
    ui.settle();
    // Заголовок модалки и первичная кнопка носят один текст;
    // кнопка — в футере, ниже заголовка (accesskit-роли Node не отдаёт).
    {
        use egui_kittest::kittest::Queryable;
        let node = ui
            .harness
            .query_all_by_label("Отозвать")
            .max_by(|a, b| a.rect().min.y.partial_cmp(&b.rect().min.y).unwrap())
            .expect("кнопка подтверждения удаления");
        node.click();
    }
    ui.settle();
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "DELETE /api/oauth-clients/client-alpha"),
        "подтверждение уходит DELETE: {:?}",
        ui.request_paths()
    );
    ui.inject(Msg::Done(Ok(serde_json::json!({ "ok": true }))));
    ui.settle();
    assert!(
        !ui.has_label_contains("токены будут аннулированы"),
        "Done(Ok) закрыл подтверждение удаления"
    );
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "GET /api/oauth-clients"),
        "после удаления список перечитывается: {:?}",
        ui.request_paths()
    );
}

/// Отмена подтверждения (#2375): DELETE не уходит, модалка
/// закрывается, строка остаётся.
#[test]
fn delete_cancel_sends_nothing() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_connections(vec![connection_row(
            "client-alpha",
            "Основной клиент",
            true,
        )]);
        app.debug_open_connection_delete("client-alpha", "Основной клиент");
    });
    ui.settle();
    ui.click_label("Отмена");
    assert!(
        !ui.request_paths().iter().any(|p| p.starts_with("DELETE")),
        "отмена не удаляет: {:?}",
        ui.request_paths()
    );
    assert!(
        !ui.has_label_contains("токены будут аннулированы"),
        "модалка закрыта после отмены"
    );
    assert!(
        ui.has_label_contains("Основной клиент"),
        "строка подключения осталась в списке"
    );
}

/// Отказ регистрации (#2375, табличный сценарий): Done(Err)
/// держит модалку открытой, ввод цел, текст ошибки сервера
/// виден внутри модалки.
#[test]
fn register_failure_keeps_modal_and_input() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_connections(vec![]);
        app.debug_open_connection_register();
    });
    ui.settle();
    ui.click_label("Зарегистрировать");
    ui.inject(Msg::Done(Err(
        "HTTP 400: {\"error\":\"Адрес переадресации не проходит политику сервера\"}".to_string(),
    )));
    ui.settle();
    assert!(
        ui.has_label_contains("политику сервера"),
        "текст отказа виден в модалке"
    );
    assert!(
        !ui.has_label_contains("HTTP 400"),
        "сырой статус не протекает в статус-строку: ошибка живёт в модалке"
    );
    assert!(
        ui.has_label_contains("Зарегистрировать"),
        "модалка осталась открытой после отказа"
    );
    assert!(ui.has_value("Тестовый клиент"), "введённое имя не потеряно");
    assert!(
        ui.has_value("https://example.com/callback"),
        "redirect URI — предмет отказа по политике — не потерян"
    );
}

/// C3 #2508: load-ошибка идёт баннером под топбаром, а не заменой
/// страницы красным текстом: шапка и содержимое остаются, баннер
/// несёт текст, «Повторить» и крестик.
#[test]
fn load_error_banner_keeps_content_and_retries() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_open_connections_error("Контур OAuth на этом сервере недоступен.");
    });
    ui.settle();
    assert!(
        ui.has_label_contains("недоступен"),
        "текст ошибки виден в баннере"
    );
    assert!(
        ui.has_label_contains("OAuth клиенты"),
        "шапка экрана поверх баннера не стёрта"
    );
    assert!(ui.has_label_contains("(!)"), "баннер несёт иконку «(!)»");
    ui.clear_requests();
    ui.click_label("Повторить");
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "GET /api/oauth-clients"),
        "повтор из баннера читает список заново: {:?}",
        ui.request_paths()
    );
    // C1 раунд 2: повтор падает тем же текстом — баннер обязан
    // показаться снова (отклонение сброшено повтором), а не молчать
    // на пустом экране.
    ui.inject(Msg::ConnectionsFailed(
        "HTTP 404: oauth unavailable".to_string(),
    ));
    ui.settle();
    assert!(
        ui.has_label_contains("недоступен"),
        "после повторного падения тем же текстом баннер виден снова"
    );
    assert!(
        ui.has_label_contains("OAuth клиенты"),
        "шапка экрана на месте и после второго падения"
    );
}

/// Экран ошибки загрузки (#2375): «Повторить» заново читает список.
#[test]
fn failed_list_retry_reloads() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_open_connections_error("Контур OAuth на этом сервере недоступен.");
    });
    ui.settle();
    assert!(
        ui.has_label_contains("недоступен"),
        "текст ошибки виден до повтора"
    );
    ui.click_label("Повторить");
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "GET /api/oauth-clients"),
        "повтор читает список заново: {:?}",
        ui.request_paths()
    );
}

#[test]
fn open_register_modal_blocks_poll() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| {
        app.debug_seed_connections(vec![]);
        app.debug_open_connection_register();
        app.debug_expire_poll();
    });
    ui.settle();
    assert!(
        !ui.request_paths()
            .iter()
            .any(|p| p == "GET /api/oauth-clients"),
        "модалка регистрации блокирует автоопрос: {:?}",
        ui.request_paths()
    );
}
