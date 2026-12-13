//! Геометрия панели «Параметры» карточки (#2425, D1): план задачи прямо
//! назначал стадии Testing замер прямоугольников комбо в снимке
//! card-desktop — шаг строк макета ~26px не пинился автотестом.
//! Здесь же пинятся найденные тестировщиком налезания компактного
//! шага: кнопка «Автомерж» выше своего слота строки, а многострочная
//! ветка залазит на строку PR (сид board-card; на мастере строки
//! Ветка/PR разнесены).

mod common;

use common::{seed_for_screen, UiTest};

fn seeded_card(screen: &str) -> UiTest {
    let mut t = UiTest::new(egui::vec2(1440.0, 900.0));
    t.seed(|app| seed_for_screen(app, screen));
    t.harness.run_steps(30);
    t.settle();
    t
}

/// Шаг комбо-строк Параметров — ~26px макета, высота комбо не выше шага.
#[test]
fn param_combo_rows_step_about_26px() {
    let t = seeded_card("card");

    let labels = ["Тип", "Глубина", "Приоритет", "Сложность"];
    let rects: Vec<egui::Rect> = labels.iter().map(|l| t.rect_label(l)).collect();
    for w in rects.windows(2) {
        let step = w[1].top() - w[0].top();
        assert!(
            (22.0..=30.0).contains(&step),
            "шаг строк Параметров вне ~26px: {step} ({:?} -> {:?})",
            w[0],
            w[1]
        );
    }
    for (label, r) in labels.iter().zip(&rects) {
        assert!(
            r.height() <= 26.0,
            "комбо «{label}» выше шага строки: {r:?}"
        );
    }
}

/// Кнопка-пилюля «Автомерж» обязана помещаться в свой слот строки
/// (~26px), иначе налезает на соседние строки Прямая/Ветка.
#[test]
fn automerge_pill_fits_its_param_row() {
    let t = seeded_card("card");

    let automerge = t.rect_label("Автомерж");
    assert!(
        automerge.height() <= 28.0,
        "кнопка «Автомерж» выше слота строки: {automerge:?}"
    );
    let branch_label = t.rect_label("Ветка");
    assert!(
        automerge.bottom() <= branch_label.top() + 4.0,
        "кнопка «Автомерж» залезает на строку «Ветка»: {automerge:?} vs {branch_label:?}"
    );
}

/// Длинная ветка в сиде board-card переносится на две строки:
/// строка PR обязана начаться не раньше второй строки значения
/// ветки (~2 строки текста), иначе тексты налезают друг на друга.
/// Тот же класс для PR→«Факт-трек»: значение PR в сиде после
/// сокращения подписи (#2443: декод + обрезка с многоточием) — около
/// двух строк, следующая строка обязана идти после них (замер 40px,
/// порог 34 — прежний URL-текст давал ~5 строк и порог 90).
#[test]
fn multiline_branch_and_pr_rows_do_not_overlap_next_rows() {
    let t = seeded_card("board-card");

    let branch = t.rect_label("Ветка");
    let pr = t.rect_label("PR");
    let step = pr.top() - branch.top();
    assert!(
        step >= 34.0,
        "строка PR налезает на многострочную ветку: шаг {step} ({branch:?} -> {pr:?})"
    );

    let fact_track = t.rect_label("Факт-трек");
    let step_after_pr = fact_track.top() - pr.top();
    assert!(
        step_after_pr >= 34.0,
        "строка «Факт-трек» налезает на многострочный PR: шаг {step_after_pr} ({pr:?} -> {fact_track:?})"
    );
}
