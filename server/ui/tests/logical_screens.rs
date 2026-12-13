//! Логические пины экранов и путей, которые до #2371-тестера были
//! покрыты только снапшотами (в CI без GPU снапшотный режим скипается,
//! логический — нет): возврат из карточки к доске, содержимое вкладок
//! «Цели»/«Расписание» кликом пользователя, геометрия карточки на
//! мобильной ширине, пустое название в модалке новой задачи и клик по
//! номеру в детальном виде «В работе».
mod common;
use common::{board_rows, cron_row, goal_row, task_card, UiTest, DESKTOP, MOBILE};

#[test]
fn back_button_returns_from_card_to_board() {
    // Arrange
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_seed_card(task_card(2371, "Карточка для возврата к доске")));
    t.settle();
    assert!(t.has_label_contains("Карточка для возврата к доске"));

    // Act
    t.click_label_contains("К доске");

    // Assert
    assert!(
        !t.has_label_contains("Карточка для возврата к доске"),
        "карточка закрыта"
    );
    assert!(
        t.has_label_contains("В работе ·"),
        "группы доски снова видны"
    );
}

#[test]
fn goals_tab_click_shows_closed_goal_content() {
    // Arrange: данные целей и доски на месте, пользователь на доске
    // (сид целей ставит вкладку сам — уводим кликом на «Доску»).
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| {
        app.debug_seed_goals(vec![
            goal_row(1, "Открытая цель контура", "open"),
            goal_row(2, "Закрытая цель контура", "closed"),
        ]);
        app.debug_seed_board(board_rows());
    });
    t.settle();
    t.click_label("Доска");
    assert!(!t.has_label_contains("Закрытая цель контура"));

    // Act
    t.click_label("Цели");

    // Assert
    assert!(t.has_label_contains("Открытая цель контура"));
    assert!(
        t.has_label_contains("Закрытая цель контура"),
        "закрытая цель видна после клика по вкладке"
    );
    assert!(t.has_label_contains("Достигнута"), "метка закрытой цели");
}

#[test]
fn schedule_tab_click_shows_cron_rows() {
    // Arrange
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| {
        app.debug_seed_crons(vec![
            cron_row("night-check", "Ночная проверка", "daily 03:00"),
            cron_row("hourly-sync", "Часовой синк", "60m"),
        ]);
        app.debug_seed_board(board_rows());
    });
    t.settle();
    t.click_label("Доска");
    assert!(!t.has_label_contains("Ночная проверка"));

    // Act
    t.click_label("Расписание");

    // Assert
    assert!(
        t.has_label_contains("Ночная проверка"),
        "первый крон виден после клика по вкладке"
    );
    assert!(t.has_label_contains("Часовой синк"), "второй крон виден");
    assert!(!t.has_label_contains("Черновики ·"), "доска скрыта");
}

#[test]
fn mobile_card_title_and_statement_stay_inside_viewport() {
    // Arrange
    let mut card = task_card(
        2371,
        "Тестовая экосистема веб-UI по образцу foilcap на мобильной ширине экрана",
    );
    card.statement = "Постановка карточки на мобильной ширине — длинная строка текста.".into();
    let mut t = UiTest::new(MOBILE);
    t.seed(|app| app.debug_seed_card(card));
    t.settle();

    // Assert
    for needle in ["Тестовая экосистема веб-UI", "Постановка карточки"]
    {
        let rect = t.rect_contains(needle);
        assert!(
            rect.right() <= MOBILE.x + 1.0,
            "«{needle}» внутри вьюпорта: right={} width={}",
            rect.right(),
            MOBILE.x
        );
    }
}

#[test]
fn empty_title_create_sends_nothing_and_keeps_modal_open() {
    // Arrange: пустая строка заголовка — кнопка «Создать» недоступна
    // (контракт у сида debug_open_new_task, пина не было).
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_open_new_task(""));
    t.settle();
    assert!(t.has_label("Создать"), "модалка открыта");

    // Act
    t.click_label("Создать");

    // Assert
    assert!(
        t.request_paths().is_empty(),
        "пустое название не уходит на сервер: {:?}",
        t.request_paths()
    );
    assert!(t.has_label("Создать"), "модалка остаётся открытой");
}

#[test]
fn detail_subcolumn_number_click_requests_card() {
    // Arrange: детальный вид «В работе» подколонками по статусам.
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_seed_detail(board_rows(), true));
    t.settle();
    assert!(t.has_label_contains("In Progress ·"));

    // Act
    t.click_label("#2371");

    // Assert
    assert_eq!(
        t.request_paths(),
        vec!["GET /api/tasks/2371".to_string()],
        "клик по номеру в подколонке запрашивает карточку"
    );
}
