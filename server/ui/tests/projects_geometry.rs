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
/// Прямоугольники стрелок по одной на карточку, сверху вниз.
fn arrow_rects(ui: &UiTest) -> Vec<egui::Rect> {
    let mut rects: Vec<egui::Rect> = ui
        .harness
        .query_all_by_label("→")
        .map(|n| n.rect())
        .collect();
    rects.sort_by(|a, b| a.top().total_cmp(&b.top()));
    assert_eq!(
        rects.len(),
        3,
        "стрелок три, по одной на карточку: {rects:?}"
    );
    rects
}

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

/// Правый край рамки карточки — правый край колонки страницы
/// (#2937 ревью Common-1): ширина берётся от самой колонки,
/// поэтому равенство держится в kittest и в продакшене одинаково.
/// Рамка меряется по отрендеренной вертикальной обводке первой
/// карточки (своя строка по центру её стрелки), колонка — канон
/// `page::column_width` плюс центрирующее поле.
#[test]
fn project_card_right_edge_matches_column_right() {
    for w in [461.0, 1440.0, 2560.0] {
        let mut ui = seeded_projects(egui::vec2(w, 900.0));
        let col = uwuwu_ui::page::column_width(w);
        let expected = (w - col) / 2.0 + col;
        let cy = arrow_rects(&ui)[0].center().y as i32;
        let img = ui
            .harness
            .render()
            .unwrap_or_else(|e| panic!("рендер списка проектов: {e}"));
        let (mut best_x, mut best_n) = (0i32, 0usize);
        for x in (expected - 80.0) as i32..=(expected + 80.0) as i32 {
            if x < 0 || x as u32 >= img.width() {
                continue;
            }
            let n = (cy - 40..=cy + 40)
                .filter(|y| {
                    let p = img.get_pixel(x as u32, *y as u32);
                    (33..=46).contains(&p[0]) && (38..=50).contains(&p[1])
                })
                .count();
            if n > best_n {
                best_x = x;
                best_n = n;
            }
        }
        assert!(
            best_n > 60,
            "ширина {w}: вертикальная обводка не найдена (лучший столбец {best_x}, пикселей {best_n})"
        );
        assert!(
            ((best_x + 1) as f32 - expected).abs() <= 2.0,
            "ширина {w}: рамка до {}, колонка до {expected}",
            best_x + 1
        );
    }
}
