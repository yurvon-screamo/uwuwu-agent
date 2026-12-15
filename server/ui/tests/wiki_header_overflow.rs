//! Мобильный overflow глобальной шапки с пунктом «Опыт» (#2414):
//! на ширине 390 пункт «Опыт» и кнопка «Выйти» обязаны целиком
//! лежать внутри вьюпорта и не накладываться друг на друга —
//! снимок experience-mobile срезал их правым краем, projects-mobile
//! рендерил «Опыт» поверх «Выйти». Образец класса — schedule_overflow.
mod common;

use common::UiTest;
use uwuwu_ui::api::ProjectRow;

const MOBILE_390: egui::Vec2 = egui::vec2(390.0, 844.0);
const NAV_LABELS: [&str; 5] = [
    "Проекты",
    "Устройства",
    "OAuth клиенты",
    "Навигация: Опыт",
    "Выйти",
];

fn assert_nav_inside(ui: &UiTest, viewport: egui::Vec2, context: &str) {
    for label in NAV_LABELS {
        let rect = ui.rect_label(label);
        assert!(
            rect.left() >= -1.0 && rect.right() <= viewport.x + 1.0,
            "{context}: пункт шапки «{label}» срезан краем вьюпорта \
             {viewport:?}: {rect:?}"
        );
    }
    let experience = ui.rect_label("Навигация: Опыт");
    let exit = ui.rect_label("Выйти");
    assert!(
        !experience.intersects(exit),
        "{context}: «Опыт» {experience:?} накладывается на «Выйти» {exit:?}"
    );
}

#[test]
fn mobile_390_experience_header_nav_inside_viewport() {
    let mut ui = UiTest::new(MOBILE_390);
    ui.seed(|app| app.debug_open_experience());
    ui.settle();
    assert_nav_inside(&ui, MOBILE_390, "экран Опыта");
}

#[test]
fn mobile_390_projects_header_nav_inside_viewport() {
    let mut ui = UiTest::new(MOBILE_390);
    ui.seed(|app| app.debug_seed_projects(vec![ProjectRow::new("uwuwu")]));
    ui.settle();
    assert_nav_inside(&ui, MOBILE_390, "экран проектов");
}

#[test]
fn desktop_experience_header_nav_inside_viewport() {
    let mut ui = UiTest::new(common::DESKTOP);
    ui.seed(|app| app.debug_open_experience());
    ui.settle();
    assert_nav_inside(&ui, common::DESKTOP, "экран Опыта (десктоп)");
}
