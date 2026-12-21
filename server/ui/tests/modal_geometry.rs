//! Регрессия высоты модалки на коротких viewport (ревью раундов 2–4, #2370):
//! пользовательский инвариант — открыл модалку, и шапка с футером
//! («Отмена», «Создать») целиком внутри экрана без единого взаимодействия
//! (без скролла и без AccessKit ScrollIntoView): тело скроллится,
//! футер закреплён вне скролла.

mod common;

use common::{seed_for_screen, UiTest};
use egui_kittest::kittest::Queryable;

fn assert_inside(t: &UiTest, viewport: egui::Vec2, label: &str) {
    let node = t
        .harness
        .query_all_by_label_contains(label)
        .next()
        .unwrap_or_else(|| panic!("нет узла «{label}»"));
    let r = node.rect();
    assert!(
        r.top() >= 0.0 && r.bottom() <= viewport.y && r.left() >= 0.0 && r.right() <= viewport.x,
        "«{label}» вне экрана {viewport:?}: {r:?}"
    );
}

#[test]
fn new_task_modal_header_footer_visible_without_interaction() {
    for viewport in [egui::vec2(390.0, 667.0), egui::vec2(1024.0, 640.0)] {
        let mut t = UiTest::new(viewport);
        t.seed(|app| seed_for_screen(app, "new-task"));
        t.harness.run_steps(30);
        t.settle();

        assert_inside(&t, viewport, "Новая задача");
        assert_inside(&t, viewport, "Отмена");
        assert_inside(&t, viewport, "Создать");
    }
}

/// Экстремальные короткие viewport той же модалки: футер по-прежнему
/// закреплён в экране без взаимодействия (пробы ревью раунда 5).
#[test]
fn new_task_modal_footer_visible_on_extreme_short_viewports() {
    for viewport in [egui::vec2(320.0, 568.0), egui::vec2(1024.0, 360.0)] {
        let mut t = UiTest::new(viewport);
        t.seed(|app| seed_for_screen(app, "new-task"));
        t.harness.run_steps(30);
        t.settle();

        assert_inside(&t, viewport, "Новая задача");
        assert_inside(&t, viewport, "Отмена");
        assert_inside(&t, viewport, "Создать");
    }
}

/// Единый хром модалок — общий механизм, но футер каждой модалки задаётся
/// своим замыканием: на коротком viewport шапка и первичное действие
/// каждой из остальных трёх модалок видны сразу после открытия.
#[test]
fn other_modals_header_footer_visible_on_short_viewport() {
    // Короткий viewport: тела модалок выше экрана, футер держит
    // именно закрепление вне скролла, а не случайное влезание контента.
    let viewport = egui::vec2(390.0, 480.0);

    // Цель: открытие кликом по первичной кнопке экрана целей.
    let mut t = UiTest::new(viewport);
    t.seed(|app| seed_for_screen(app, "goals"));
    t.harness.run_steps(10);
    t.settle();
    t.click_label("＋ Цель");
    t.harness.run_steps(30);
    t.settle();
    assert_inside(&t, viewport, "Новая цель");
    assert_inside(&t, viewport, "Отмена");
    assert_inside(&t, viewport, "Сохранить");

    // Расписание: открытие кликом по первичной кнопке экрана расписания.
    let mut t = UiTest::new(viewport);
    t.seed(|app| seed_for_screen(app, "schedule"));
    t.harness.run_steps(10);
    t.settle();
    t.click_label("＋ Расписание");
    t.harness.run_steps(30);
    t.settle();
    assert_inside(&t, viewport, "Новая задача расписания");
    assert_inside(&t, viewport, "Отмена");
    assert_inside(&t, viewport, "Сохранить");

    // Экшен-блок карточки (#2937 вместо окна причины): поле и
    // статус-кнопка наверху, видны без взаимодействия на коротком
    // viewport (карточка Done: «Вернуть в работу» — причина из поля).
    let mut t = UiTest::new(viewport);
    t.seed(|app| {
        let mut card = common::task_card(2370, "Задача для геометрии блока");
        card.status = "Done".into();
        app.debug_seed_card(card);
    });
    t.harness.run_steps(30);
    t.settle();
    assert_inside(&t, viewport, "Вернуть в работу");
    assert_inside(&t, viewport, "Новый комментарий");
}
