//! Мобильный overflow глобальной шапки с пунктом «Опыт» (#2414):
//! на ширине 390 пункт «Опыт» и кнопка «Выйти» обязаны целиком
//! лежать внутри вьюпорта и не накладываться друг на друга —
//! снимок experience-mobile срезал их правым краем, projects-mobile
//! рендерил «Опыт» поверх «Выйти». Образец класса — schedule_overflow.
mod common;

use common::UiTest;
use egui_kittest::kittest::Queryable;
use uwuwu_ui::api::ProjectRow;

const MOBILE_390: egui::Vec2 = egui::vec2(390.0, 844.0);
const NAV_LABELS: [&str; 5] = [
    "Проекты",
    "Устройства",
    "OAuth клиенты",
    "Навигация: Опыт",
    "Выйти",
];

/// Прямоугольник узла шапки по имени: узел-кнопка, если он есть —
/// заголовок страницы «Проекты» носит то же имя, что пункт навигации,
/// и запрос по одному имени находил бы двух; «Выйти» рисуется пейнтером
/// без роли кнопки — берётся по имени.
fn nav_rect(ui: &UiTest, label: &str) -> egui::Rect {
    ui.harness
        .query_by_role_and_label(egui::accesskit::Role::Button, label)
        .map_or_else(|| ui.rect_label(label), |node| node.rect())
}

fn assert_nav_inside(ui: &UiTest, viewport: egui::Vec2, context: &str) {
    for label in NAV_LABELS {
        let rect = nav_rect(ui, label);
        assert!(
            rect.left() >= -1.0 && rect.right() <= viewport.x + 1.0,
            "{context}: пункт шапки «{label}» срезан краем вьюпорта \
             {viewport:?}: {rect:?}"
        );
    }
    let experience = nav_rect(ui, "Навигация: Опыт");
    let exit = nav_rect(ui, "Выйти");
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
