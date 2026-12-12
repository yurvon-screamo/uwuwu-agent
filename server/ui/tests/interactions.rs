//! Интеракции кликами по доступным именам (#2371, UC-2). Только
//! логический режим: без рендера и снапшота тесты гоняются в CI.
mod common;
use common::{board_rows, seed_for_screen, task_card, UiTest, DESKTOP};
use uwuwu_ui::api::Msg;

#[test]
fn number_click_opens_card() {
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_seed_board(board_rows()));
    t.settle();
    t.click_label("#2371");
    assert_eq!(
        t.request_paths(),
        vec!["GET /api/tasks/2371".to_string()],
        "клик по номеру — ровно один запрос карточки"
    );

    let mut card = task_card(2371, "Тестовая экосистема веб-UI");
    card.statement = "Постановка из ответа сервера".into();
    card.result = "Итог из ответа сервера".into();
    t.inject(Msg::Card(Box::new(card)));
    t.settle();

    assert!(t.has_label_contains("К доске"), "есть выход к доске");
    assert!(
        t.has_label_contains("Тестовая экосистема веб-UI"),
        "заголовок карточки виден"
    );
    assert!(
        t.has_label_contains("Постановка из ответа сервера"),
        "постановка из Msg::Card видна"
    );
    assert!(t.has_label_contains("Параметры"), "параметры видны");
}

#[test]
fn expand_button_reveals_status_subcolumns() {
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_seed_board(board_rows()));
    t.settle();
    assert!(!t.has_label_contains("Plan review ·"));

    t.click_label("Развернуть");
    assert!(t.has_label_contains("Design ·"), "подколонка Design видна");
    assert!(
        t.has_label_contains("Plan review ·"),
        "подколонка Plan review видна"
    );
    assert!(
        t.has_label_contains("In Progress ·"),
        "подколонка In Progress видна"
    );

    t.click_label("Свернуть");
    assert!(
        !t.has_label_contains("Plan review ·"),
        "сворачивание возвращает групповой вид"
    );
    assert!(
        t.has_label_contains("В работе ·"),
        "группа «В работе» снова видна"
    );
}

#[test]
fn tabs_switch_screens_by_click() {
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_seed_board(board_rows()));
    t.settle();
    assert!(t.has_label_contains("Черновики ·"));

    t.click_label("Цели");
    assert!(t.has_label("＋ Цель"), "экран целей: кнопка новой цели");
    assert!(
        !t.has_label_contains("Черновики ·"),
        "доска скрыта на вкладке целей"
    );

    t.click_label("Расписание");
    assert!(t.has_label("＋ Расписание"), "экран расписания");
    assert!(!t.has_label("＋ Цель"), "цели скрыты на вкладке расписания");

    t.click_label("Доска");
    assert!(t.has_label_contains("Черновики ·"), "доска вернулась");
}

#[test]
fn modal_save_closes_only_on_success() {
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_open_new_task("Название новой задачи"));
    t.settle();
    assert!(t.has_label("Создать"), "модалка открыта сидом");

    t.click_label("Создать");
    let requests = t.requests();
    let post = requests
        .iter()
        .find(|r| r.method == "POST" && r.path == "/api/projects/uwuwu/tasks")
        .expect("POST создания задачи записан моком");
    assert_eq!(post.body["title"], "Название новой задачи");

    t.inject(Msg::Done(Err("сервер недоступен".into())));
    t.settle();
    assert!(t.has_label("Создать"), "ошибка оставляет модалку открытой");
    assert!(
        t.has_label_contains("сервер недоступен"),
        "статус ошибки виден"
    );

    // Реальный флоу после ошибки: Done(Err) сбрасывает ожидание
    // сохранения в poll — пользователь жмёт «Создать» повторно.
    t.click_label("Создать");
    t.inject(Msg::Done(Ok(serde_json::json!({}))));
    t.settle();
    assert!(!t.has_label("Создать"), "успех закрывает модалку");
    let paths = t.request_paths();
    for expected in [
        "GET /api/projects/uwuwu/board",
        "GET /api/projects/uwuwu/goals",
        "GET /api/crons",
    ] {
        assert!(
            paths.iter().any(|p| p == expected),
            "после успеха перечитывание {expected}; записано: {paths:?}"
        );
    }
}

#[test]
fn close_button_sends_without_reason_modal() {
    // Статус Todo: шапка показывает «Закрыть» только для части статусов
    // (status-scoped действия, мастер #2373 после обновления базы ветки).
    let mut card = task_card(2371, "Тестовая экосистема веб-UI");
    card.status = "Todo".into();
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_seed_card(card));
    t.settle();
    t.clear_requests();

    t.click_label("Закрыть");
    let requests = t.requests();
    let post = requests
        .iter()
        .find(|r| r.method == "POST" && r.path == "/api/tasks/2371/close")
        .expect("POST закрытия записан моком");
    assert_eq!(post.body["reason"], "", "причина пустая, модалки нет");
    assert!(!t.has_label("Причина"), "поле причины не появилось");
    assert!(
        !t.has_label_contains("Причина возврата"),
        "окно причины не открывалось"
    );
}
