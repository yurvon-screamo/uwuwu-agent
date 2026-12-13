//! Вкладка «Подключения» (#2375): клик грузит список, регистрация
//! уходит постом и показывает секрет один раз, открытая модалка
//! блокирует автоопрос.
mod common;

use common::{connection_row, UiTest, DESKTOP};
use uwuwu_ui::api::Msg;

#[test]
fn tab_click_loads_connections_then_list_shows() {
    let mut ui = UiTest::new(DESKTOP);
    ui.seed(|app| app.debug_seed_board(vec![]));
    ui.settle();
    ui.click_label("Подключения");
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "GET /api/oauth-clients"),
        "клик по вкладке читает список: {:?}",
        ui.request_paths()
    );
    ui.inject(Msg::Connections(vec![connection_row(
        "client-alpha",
        "Основной клиент",
        true,
    )]));
    ui.settle();
    assert!(ui.has_label_contains("Основной клиент"), "строка видна");
    assert!(
        ui.has_label_contains("Подключено"),
        "бейдж authorized виден"
    );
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
