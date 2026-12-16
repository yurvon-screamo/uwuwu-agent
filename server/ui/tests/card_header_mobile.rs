//! Действия карточки живут внизу «ПАРАМЕТРОВ» (#2654 S4, эталон
//! task-actions-bar; прежняя шапка ADR-143 развёрнута по HTML +
//! слову владельца «1 в 1»): кнопки целиком внутри вьюпорта по
//! горизонтали на любой ширине, не перекрываются и кликабельны;
//! в топбаре действий нет (только «← Доска» | `#N`).
mod common;

use common::{task_card, UiTest, DESKTOP, MOBILE};
use egui_kittest::kittest::Queryable;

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

/// Кнопки действий: по горизонтали внутри вьюпорта, ниже топбара
/// (панель параметров — страничный скролл, вертикаль не пинится).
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
            rect.top() > 48.0,
            "кнопка «{label}» в топбаре карточки (top={}): действия живут в «ПАРАМЕТРАХ»",
            rect.top()
        );
    }
}

#[test]
fn mobile_in_progress_params_actions_inside_and_extreme_clickable() {
    let mut ui = card_ui(MOBILE, "In Progress");
    assert_buttons_inside(&ui, MOBILE, &["Ревью кода", "Тестирование", "Удалить"]);
    // Крайняя кнопка ряда — «Удалить»: клик открывает модалку причины.
    // (#2608: In Progress → Ревью плана и Пауза удалены из матрицы.)
    ui.click_label("Удалить");
    assert!(
        ui.has_label_contains("Причина"),
        "клик по крайней кнопке действий не дошёл: модалки причины нет"
    );
}

#[test]
fn mobile_wait_params_actions_inside() {
    let ui = card_ui(MOBILE, "Wait");
    assert_buttons_inside(
        &ui,
        MOBILE,
        &["Аналитика", "К выполнению", "Закрыть", "Удалить"],
    );
}

#[test]
fn mobile_needs_attention_without_prev_params_actions_inside() {
    let ui = card_ui(MOBILE, "Needs attention");
    assert_buttons_inside(&ui, MOBILE, &["В работу", "Закрыть", "Удалить"]);
}

#[test]
fn mobile_390_in_progress_params_actions_not_overlapping() {
    let ui = card_ui(egui::vec2(390.0, 844.0), "In Progress");
    let viewport = egui::vec2(390.0, 844.0);
    assert_buttons_inside(&ui, viewport, &["Ревью кода", "Тестирование", "Удалить"]);
    let testing = ui.rect_label("Тестирование");
    let delete = ui.rect_label("Удалить");
    assert!(
        !testing.intersects(delete),
        "кнопки «Тестирование» и «Удалить» перекрываются: {testing:?} / {delete:?}"
    );
}

#[test]
fn width_470_wait_params_actions_inside() {
    let ui = card_ui(egui::vec2(470.0, 900.0), "Wait");
    assert_buttons_inside(
        &ui,
        egui::vec2(470.0, 900.0),
        &["Аналитика", "К выполнению", "Закрыть", "Удалить"],
    );
}

#[test]
fn mobile_390_deleted_restore_button_inside_and_clickable() {
    let viewport = egui::vec2(390.0, 844.0);
    let mut ui = card_ui(viewport, "Deleted");
    assert_buttons_inside(&ui, viewport, &["Восстановить"]);
    // Панель параметров ниже фолда мобильной страницы (страничный
    // скролл): прокручиваем к кнопке, как пользователь.
    ui.harness
        .query_all_by_label("Восстановить")
        .next()
        .expect("кнопка «Восстановить» не найдена")
        .scroll_to_me();
    ui.harness.run_steps(60);
    ui.settle();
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
fn desktop_in_progress_params_actions_below_topbar_no_overlap() {
    let ui = card_ui(DESKTOP, "In Progress");
    let labels = ["Ревью кода", "Тестирование", "Удалить"];
    assert_buttons_inside(&ui, DESKTOP, &labels);
    // Панель параметров 35% колонки: ряд действий переносится
    // (flex-wrap эталона) — кнопки не должны перекрываться.
    let rects: Vec<egui::Rect> = labels.iter().map(|l| ui.rect_label(l)).collect();
    for (i, a) in rects.iter().enumerate() {
        for b in &rects[i + 1..] {
            assert!(
                !a.intersects(*b),
                "кнопки действий перекрываются: {a:?} vs {b:?}"
            );
        }
    }
    let first_top = ui.rect_label("Ревью кода").top();
    let delete = ui.rect_label("Удалить");
    assert_eq!(
        delete.top(),
        first_top,
        "на десктопе влезающий ряд обязан остаться одной строкой"
    );
}

/// #2608: кнопки черновика появляются из базы домена (Аналитика —
/// залитая по primary_action, Пауза — обычная); ряд целиком внутри
/// вьюпорта на мобильной ширине.
#[test]
fn mobile_draft_params_buttons_inside() {
    let ui = card_ui(MOBILE, "Draft");
    assert_buttons_inside(&ui, MOBILE, &["Аналитика", "Пауза", "Удалить"]);
}
