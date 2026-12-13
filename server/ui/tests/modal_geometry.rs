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
