//! Defect-batch (#2371, UC-3): по поведенческому пину на каждую жалобу
//! серии 2026-12-12. Геометрия — только rect доступных нод (High-1/C4
//! раунда ревью плана): левый край заголовка следующей колонки, край
//! вьюпорта, порядок top заголовков. Логический режим, без рендера.
mod common;
use common::{goal_row, seed_for_screen, task_card, task_row, UiTest, DESKTOP, MOBILE};
use egui_kittest::kittest::Queryable;
use uwuwu_ui::api::Msg;

const LONG_TITLE: &str = "env-gc: окружения закрытых строк с untracked-грязью молча копятся \
до ENOSPC хоста (инстанс #2355) — эскалация DIRTY/FOREIGN-остатков и страж диска";

/// Жалоба «justify-растяжка»: заголовок длинной карточки не уезжает
/// за левый край заголовка следующей колонки (для последней колонки —
/// за правый край вьюпорта); на мобильной ширине карточки во вьюпорте.
#[test]
fn long_card_title_stays_inside_its_column() {
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| {
        app.debug_seed_board(vec![
            task_row(2359, LONG_TITLE, "Analys"),
            task_row(2400, LONG_TITLE, "Done"),
        ])
    });
    t.settle();

    // Длинный заголовок встречается дважды (две колонки) — проверяем
    // каждую ноду query_all-ом по очереди через rect заголовков колонок.
    let titles: Vec<egui::Rect> = t
        .harness
        .query_all_by_label_contains("окружения закрытых строк")
        .map(|n| n.rect())
        .collect();
    assert_eq!(titles.len(), 2, "обе длинные карточки в дереве");
    let next_header_left = t.rect_label("На паузе · 0").left();
    let first = titles
        .iter()
        .min_by(|a, b| a.left().total_cmp(&b.left()))
        .unwrap();
    assert!(
        first.right() <= next_header_left + 1.0,
        "заголовок не правее следующей колонки: right={} next_left={}",
        first.right(),
        next_header_left
    );
    let last = titles
        .iter()
        .max_by(|a, b| a.left().total_cmp(&b.left()))
        .unwrap();
    assert!(
        last.right() <= DESKTOP.x + 1.0,
        "последняя колонка внутри вьюпорта: right={}",
        last.right()
    );
    let _ = LONG_TITLE;
}

#[test]
fn mobile_cards_stay_inside_viewport_width() {
    let mut t = UiTest::new(MOBILE);
    t.seed(|app| seed_for_screen(app, "board-mobile"));
    t.settle();
    for needle in [
        "Будильник фабрики",
        "Постмержная проба",
        "env-gc: окружения",
    ] {
        let rect = t.rect_contains(needle);
        assert!(
            rect.right() <= MOBILE.x + 1.0,
            "карточка {needle} внутри вьюпорта: right={} width={}",
            rect.right(),
            MOBILE.x
        );
    }
}

/// Жалоба «мобильный стек»: заголовки семи групп упорядочены по top.
#[test]
fn mobile_groups_stack_top_down() {
    let mut t = UiTest::new(MOBILE);
    t.seed(|app| app.debug_seed_board(common::board_rows()));
    t.settle();
    let headers = [
        "Черновики · 1",
        "Аналитика · 1",
        "На паузе · 1",
        "К выполнению · 1",
        "В работе · 1",
        "Требуется внимания · 1",
        "Готово · 1",
    ];
    let tops: Vec<f32> = headers.iter().map(|h| t.rect_label(h).top()).collect();
    for w in tops.windows(2) {
        assert!(w[1] > w[0], "заголовки групп идут сверху вниз: {tops:?}");
    }
}

/// Жалоба «поле поиска по номеру»: поля нет, клик по номеру — из С4.
#[test]
fn board_has_no_number_search_field() {
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_seed_board(common::board_rows()));
    t.settle();
    assert!(
        !t.has_role(egui::accesskit::Role::TextInput),
        "текстового ввода на доске нет (поле поиска по номеру удалено)"
    );
}

/// Жалоба «дефолты в параметрах»: пустые поля показывают человеческие
/// дефолты создания (#2373-подписи), а не сырой пустой enum.
#[test]
fn card_params_show_creation_defaults() {
    let mut card = task_card(2371, "Карточка с пустыми параметрами");
    card.kind = None;
    card.priority = String::new();
    card.complexity = String::new();
    card.depth = String::new();
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_seed_card(card));
    t.settle();
    for default in ["Функция", "Средний", "Обычная", "Полный"] {
        assert!(
            t.has_value(default),
            "дефолт создания «{default}» виден значением поля"
        );
    }
}

/// Жалоба «скрытые закрытые цели»: закрытая цель видна рядом с открытой.
#[test]
fn closed_goals_are_visible() {
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| {
        app.debug_seed_goals(vec![
            goal_row(1, "Открытая цель контура", "open"),
            goal_row(2, "Закрытая цель контура", "closed"),
        ])
    });
    t.settle();
    assert!(t.has_label_contains("Открытая цель контура"));
    assert!(t.has_label_contains("Закрытая цель контура"));
    assert!(t.has_label_contains("Достигнута"), "метка закрытой цели");
    assert!(t.has_label_contains("В работе"), "метка открытой цели");
}

/// Жалоба «сохранения без обновления»: честный пин на прямой инжект
/// Done(Ok) в poll (кликовых PATCH в скоупе нет, NOTICED плана) —
/// после успеха перечитываются доска, цели, кроны и карточка.
#[test]
fn done_ok_refreshes_all_lists_and_card() {
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| seed_for_screen(app, "card"));
    t.settle();
    t.clear_requests();

    t.inject(Msg::Done(Ok(serde_json::json!({}))));
    t.settle();
    assert_eq!(
        t.request_paths(),
        vec![
            "GET /api/projects/uwuwu/board".to_string(),
            "GET /api/projects/uwuwu/goals".to_string(),
            "GET /api/crons".to_string(),
            "GET /api/tasks/2371".to_string(),
        ]
    );
}

/// Жалоба «пустота в карточке»: заполненные statement/result/комментарии
/// рендерятся; пустая карточка не паникует и показывает заглушки.
#[test]
fn card_renders_statement_result_and_comments() {
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| seed_for_screen(app, "card"));
    t.settle();
    assert!(
        t.has_label_contains("Собрать контур UI-тестов"),
        "постановка"
    );
    assert!(t.has_label_contains("Контур собран и зелёный"), "итог");
    assert!(
        t.has_label_contains("Первый комментарий в карточке"),
        "комментарий"
    );
}

#[test]
fn empty_card_does_not_panic_and_shows_placeholders() {
    let mut t = UiTest::new(DESKTOP);
    t.seed(|app| app.debug_seed_card(task_card(42, "Пустая карточка")));
    t.settle();
    assert!(t.has_label_contains("Итога ещё нет"), "заглушка итога");
    assert!(t.has_label_contains("Комментарии"), "секция комментариев");
}
