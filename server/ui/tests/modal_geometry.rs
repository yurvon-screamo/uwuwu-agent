//! Регрессия высоты модалки на коротком viewport (ревью раунда 3, #2370):
//! окно и футер («Создать») обязаны оставаться внутри экрана 390x667 —
//! тело модалки скроллится, футер доводится скроллом до видимости.

mod common;

use common::{seed_for_screen, UiTest};
use egui_kittest::kittest::Queryable;

#[test]
fn new_task_modal_fits_short_viewport() {
    let viewport = egui::vec2(390.0, 667.0);
    let mut t = UiTest::new(viewport);
    t.seed(|app| seed_for_screen(app, "new-task"));
    t.harness.run_steps(30);

    // Шапка модалки в экране с первого положения.
    let close = t
        .harness
        .query_all_by_label_contains("Новая задача")
        .next()
        .expect("заголовок модалки в дереве");
    let r = close.rect();
    assert!(
        r.top() >= 0.0 && r.bottom() <= viewport.y,
        "шапка модалки вне экрана: {r:?}"
    );

    // Футер доводим скроллом тела до видимости и проверяем геометрию.
    let create = t
        .harness
        .query_all_by_label_contains("Создать")
        .next()
        .expect("кнопка создания в дереве");
    create.scroll_to_me();
    t.harness.run_steps(60);
    t.settle();

    let create = t
        .harness
        .query_all_by_label_contains("Создать")
        .next()
        .expect("кнопка создания в дереве после скролла");
    let r = create.rect();
    assert!(
        r.top() >= 0.0 && r.bottom() <= viewport.y && r.left() >= 0.0 && r.right() <= viewport.x,
        "футер модалки вне экрана 390x667 после скролла: {r:?}"
    );
}
