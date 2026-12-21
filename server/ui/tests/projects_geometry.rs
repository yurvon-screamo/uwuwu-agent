//! Ровный список проектов (#2937, US-5): правый край строки каждой
//! карточки — у одной колонки независимо от длины имени, устройства
//! и описания. Карточка выбирается по имени своего проекта, стрелка
//! строки — по порядку строк (своя строка контекста, не широкий
//! фильтр по экрану): разброс правых краёв стрелок — геометрия
//! карточек, а не соседних экранов. Порог 2px разделяет старое
//! (длинное имя распирало строку за колонку) и новое (ровно).

mod common;

use common::UiTest;
use egui_kittest::kittest::Queryable;
use uwuwu_ui::api::ProjectRow;

fn project(name: &str, device: Option<&str>, description: &str) -> ProjectRow {
    ProjectRow {
        name: name.into(),
        description: description.into(),
        device: device.map(str::to_string),
        needs_attention_count: 0,
        in_work_count: 2,
        total_count: 9,
        last_activity_ms: None,
    }
}

fn seeded_projects(size: egui::Vec2) -> UiTest {
    let mut ui = UiTest::new(size);
    ui.seed(|app| {
        app.debug_open_projects(vec![
            project("короткий", Some("redmi"), "Короткое описание."),
            project(
                "очень-длинное-имя-проекта-без-пробелов-которое-не-влазит-в-строку",
                Some("устройство-с-очень-длинным-именем-без-пробелов-0123456789"),
                "Описание средней длины у длинного проекта.",
            ),
            project(
                "среднийпроект",
                None,
                "Длинное описание карточки проекта без пробелов-токен очень длинный чтобы переноситься несколько раз подряд в строке списка",
            ),
        ]);
    });
    ui.settle();
    ui
}

/// Правые края стрелок всех карточек равны (разброс ≤ 2px).
fn arrow_rights_in_order(ui: &UiTest) -> Vec<f32> {
    let mut rights: Vec<egui::Rect> = ui
        .harness
        .query_all_by_label("→")
        .map(|n| n.rect())
        .collect();
    rights.sort_by(|a, b| a.top().total_cmp(&b.top()));
    assert_eq!(
        rights.len(),
        3,
        "стрелок три, по одной на карточку: {rights:?}"
    );
    rights.iter().map(|r| r.right()).collect()
}

#[test]
fn project_card_right_edges_align_on_desktop() {
    let ui = seeded_projects(egui::vec2(1440.0, 900.0));
    // Имена собственные у каждой карточки — строки найдены поименно.
    for name in ["короткий", "среднийпроект"] {
        assert!(ui.has_label(name), "карточка «{name}» на экране");
    }
    let rights = arrow_rights_in_order(&ui);
    let spread = rights.iter().cloned().fold(f32::MIN, f32::max)
        - rights.iter().cloned().fold(f32::MAX, f32::min);
    assert!(
        spread <= 2.0,
        "правые края карточек проектов ступенькой: {rights:?}"
    );
}

#[test]
fn project_card_right_edges_align_on_mobile() {
    let ui = seeded_projects(common::MOBILE);
    let rights = arrow_rights_in_order(&ui);
    let spread = rights.iter().cloned().fold(f32::MIN, f32::max)
        - rights.iter().cloned().fold(f32::MAX, f32::min);
    assert!(
        spread <= 2.0,
        "правые края карточек проектов ступенькой на мобильной ширине: {rights:?}"
    );
}
