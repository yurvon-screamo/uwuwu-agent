//! Ряд действий шапки карточки целиком внутри вьюпорта (#2393):
//! до фикса ряд жил в одном `ui.horizontal` и на мобильной ширине
//! срезался краем экрана (набор кнопки зависит от статуса, поэтому
//! красные случаи браны от проб по всем статусам: Wait уводил
//! «Закрыть»/«Удалить» за 461px, а на 390/470px не переносился
//! RTL-блок «Удалить»). Десктопный набор, влезающий в одну
//! строку, обязан остаться одной строкой без изменений.
mod common;

use common::{task_card, UiTest, DESKTOP, MOBILE};

fn card_ui(size: egui::Vec2, status: &str) -> UiTest {
    let mut ui = UiTest::new(size);
    ui.seed(|app| {
        let mut card = task_card(2371, "Тестовая экосистема веб-UI по образцу foilcap");
        card.status = status.into();
        card.statement = "Собрать контур UI-тестов.".into();
        card.result = "Контур собран и зелёный в CI.".into();
        app.debug_seed_card(card);
    });
    ui.settle();
    ui
}

fn assert_buttons_inside(ui: &UiTest, viewport: egui::Vec2, labels: &[&str]) {
    for label in labels {
        let rect = ui.rect_label(label);
        assert!(
            rect.left() >= -1.0 && rect.right() <= viewport.x + 1.0,
            "кнопка «{label}» срезана краем вьюпорта: left={} right={} width={}",
            rect.left(),
            rect.right(),
            viewport.x
        );
        assert!(
            rect.top() >= -1.0 && rect.bottom() <= viewport.y + 1.0,
            "кнопка «{label}» вне вьюпорта по вертикали: top={} bottom={}",
            rect.top(),
            rect.bottom()
        );
    }
}

#[test]
fn mobile_in_progress_header_buttons_inside_and_extreme_clickable() {
    let mut ui = card_ui(MOBILE, "In Progress");
    assert_buttons_inside(
        &ui,
        MOBILE,
        &[
            "Ревью плана",
            "Ревью кода",
            "Тестирование",
            "Пауза",
            "Удалить",
        ],
    );
    // Крайняя кнопка ряда — «Удалить»: клик открывает модалку причины.
    ui.click_label("Удалить");
    assert!(
        ui.has_label_contains("Причина"),
        "клик по крайней кнопке шапки не дошёл: модалки причины нет"
    );
}

#[test]
fn mobile_wait_header_buttons_inside() {
    let ui = card_ui(MOBILE, "Wait");
    assert_buttons_inside(
        &ui,
        MOBILE,
        &[
            "Аналитика",
            "К выполнению",
            "Дизайн",
            "В работе",
            "Закрыть",
            "Удалить",
        ],
    );
}

#[test]
fn mobile_needs_attention_without_prev_header_buttons_inside() {
    // После #2409 (мастер при мерже): NA без prev — одна кнопка
    // «В работу» (выбор стадии в модалке причины), resume-ряда в
    // шапке нет; пин класса тот же — все кнопки шапки целиком
    // внутри вьюпорта.
    let ui = card_ui(MOBILE, "Needs attention");
    assert_buttons_inside(&ui, MOBILE, &["В работу", "Закрыть", "Удалить"]);
}

/// Стандартная мобильная ширина 390px (#2393, тест-круг тестера):
/// на `8404667b` ряд In Progress здесь не влезал одной строкой, а
/// вложенный RTL-блок «Удалить» не переносился — кнопка наползала на
/// «Паузу» и выходила за правый край (right=394.4 при ширине 390),
/// на снимке тестера тексты обеих кнопок перекрыты у края. Фикс
/// обязан держать любую ширину, не только 461.
#[test]
fn mobile_390_in_progress_header_buttons_inside_and_not_overlapping() {
    let ui = card_ui(egui::vec2(390.0, 844.0), "In Progress");
    let viewport = egui::vec2(390.0, 844.0);
    assert_buttons_inside(
        &ui,
        viewport,
        &[
            "Ревью плана",
            "Ревью кода",
            "Тестирование",
            "Пауза",
            "Удалить",
        ],
    );
    let pause = ui.rect_label("Пауза");
    let delete = ui.rect_label("Удалить");
    assert!(
        !pause.intersects(delete),
        "кнопки «Пауза» и «Удалить» перекрываются: Пауза {pause:?}, Удалить {delete:?}"
    );
}

/// Тот же класс на ширине 470px для набора Wait (#2393, тест-круг
/// тестера): «Удалить» right=475.4 при ширине 470 на `8404667b` —
/// RTL-блок снова остался на первой строке вместо переноса.
#[test]
fn width_470_wait_header_buttons_inside() {
    let ui = card_ui(egui::vec2(470.0, 900.0), "Wait");
    assert_buttons_inside(
        &ui,
        egui::vec2(470.0, 900.0),
        &[
            "Аналитика",
            "К выполнению",
            "Дизайн",
            "В работе",
            "Закрыть",
            "Удалить",
        ],
    );
}

/// Ветка Deleted (#2393, Low ревью второго круга): единственная
/// широкая подпись кнопки удаления — оценка её ширины в `card_header`
/// идёт по этой строке; на 390px «Восстановить» обязана лежать
/// целиком внутри вьюпорта, а клик шлёт restore-POST.
#[test]
fn mobile_390_deleted_restore_button_inside_and_clickable() {
    let viewport = egui::vec2(390.0, 844.0);
    let mut ui = card_ui(viewport, "Deleted");
    assert_buttons_inside(&ui, viewport, &["Восстановить"]);
    ui.click_label("Восстановить");
    assert!(
        ui.request_paths()
            .iter()
            .any(|p| p == "POST /api/tasks/2371/restore"),
        "restore-POST не ушёл: {:?}",
        ui.request_paths()
    );
}

#[test]
fn desktop_in_progress_header_stays_one_row() {
    let ui = card_ui(DESKTOP, "In Progress");
    assert_buttons_inside(
        &ui,
        DESKTOP,
        &[
            "Ревью плана",
            "Ревью кода",
            "Тестирование",
            "Пауза",
            "Удалить",
        ],
    );
    let first_top = ui.rect_label("Ревью плана").top();
    let delete = ui.rect_label("Удалить");
    assert_eq!(
        delete.top(),
        first_top,
        "на десктопе влезающий ряд обязан остаться одной строкой"
    );
}
