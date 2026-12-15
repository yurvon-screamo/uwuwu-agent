//! Пин условий и абзацев матрицы переходов (#2604, срез V2):
//! тройки пина #2608 («Из статуса | В статус | Кто ставит»)
//! колонку «Условие» и абзацы «Окна причины» / «Залитая кнопка»
//! не сверяют — они остались только человеческим чек-листом.
//! Здесь доменные предикаты перебираются по всем глубинам и
//! direct, а текст гайда обязан назвать те же условия: правка
//! домена красит доменную половину, правка гайда — текстовую.

use std::path::PathBuf;
use uwuwu_domain::{Depth, PrimaryAction, Status as S};

const COMBOS: [(bool, Depth); 5] = [
    (false, Depth::Full),
    (false, Depth::Lite),
    (false, Depth::Fast),
    (true, Depth::Full),
    (true, Depth::Lite),
];

fn guide_text() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/documentation/user-guide.md");
    std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("проводник: {path:?}"))
}

fn condition(text: &str, from: &str, to: &str) -> String {
    for line in text.lines() {
        let cells: Vec<&str> = line.split('|').map(|c| c.trim()).collect();
        if cells.len() >= 5 && cells[1] == from && cells[2] == to {
            return cells[4].to_string();
        }
    }
    panic!("в гайде нет строки матрицы: {from} → {to}");
}

fn paragraph(text: &str, anchor: &str) -> String {
    let start = text
        .find(anchor)
        .unwrap_or_else(|| panic!("в гайде нет абзаца: {anchor}"));
    text[start..]
        .lines()
        .take_while(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn user_guide_matrix_depth_conditions_match_domain() {
    // Arrange + Act + Assert: домен по всем классам, затем гайд.
    for (direct, depth) in COMBOS {
        let short = depth.is_short();
        let at = |what: &str| format!("{what} direct={direct} depth={depth:?}");
        assert_eq!(
            S::can_transition_with(S::Todo, S::InProgress, direct, depth),
            direct || depth == Depth::Fast,
            "{}",
            at("К выполнению → В работе")
        );
        let design_open = !(direct || depth == Depth::Fast);
        for (from, to) in [
            (S::Todo, S::Design),
            (S::Design, S::ReviewPlan),
            (S::ReviewPlan, S::Design),
        ] {
            assert_eq!(
                S::can_transition_with(from, to, direct, depth),
                design_open,
                "{}",
                at(&format!("{from:?} → {to:?}"))
            );
        }
        for from in [S::InProgress, S::ReviewResult] {
            assert_eq!(
                S::can_transition_with(from, S::UserReview, direct, depth),
                direct || short,
                "{}",
                at(&format!("{from:?} → Проверка владельцем"))
            );
            assert_eq!(
                S::can_transition_with(from, S::Testing, direct, depth),
                !short && S::can_transition(from, S::Testing),
                "{}",
                at(&format!("{from:?} → Тестирование"))
            );
        }
    }

    let text = guide_text();
    let rows: [(&str, &str, &[&str]); 8] = [
        (
            "К выполнению",
            "В работе",
            &["только глубина «Быстрый»", "прямая задача"],
        ),
        (
            "К выполнению",
            "Дизайн",
            &["не для прямой задачи", "не для глубины «Быстрый»"],
        ),
        (
            "Дизайн",
            "Ревью плана",
            &["не для прямой задачи", "не для глубины «Быстрый»"],
        ),
        (
            "Ревью плана",
            "Дизайн",
            &["не для прямой задачи", "не для глубины «Быстрый»"],
        ),
        (
            "В работе",
            "Тестирование",
            &["не для глубины «Упрощённый» и «Быстрый»"],
        ),
        (
            "Ревью кода",
            "Тестирование",
            &["не для глубины «Упрощённый» и «Быстрый»"],
        ),
        (
            "В работе",
            "Проверка владельцем",
            &["прямая задача", "«Упрощённый»/«Быстрый»"],
        ),
        (
            "Ревью кода",
            "Проверка владельцем",
            &["«Упрощённый»/«Быстрый»", "прямая задача"],
        ),
    ];
    for (from, to, needles) in rows {
        let cell = condition(&text, from, to);
        for needle in needles {
            assert!(
                cell.contains(needle),
                "условие {from} → {to} без «{needle}»: {cell}"
            );
        }
    }
}

#[test]
fn user_guide_reason_windows_paragraph_matches_domain() {
    // Arrange: пять обязательных групп канона #2604 против домена.
    assert!(S::reason_required(
        S::NeedsAttention,
        S::Testing,
        Some(S::Testing)
    ));
    assert!(S::reason_required(S::UserReview, S::InProgress, None));
    assert!(!S::reason_required(
        S::NeedsAttention,
        S::UserReview,
        Some(S::Testing)
    ));
    assert!(!S::reason_required(S::InProgress, S::ReviewResult, None));
    assert!(!S::reason_required(S::Draft, S::Analys, None));
    for from in S::ALL {
        assert_eq!(
            S::can_delete(from, true),
            from != S::Deleted,
            "Удалить: {from:?}"
        );
        assert!(!S::can_delete(from, false), "Удалить без причины: {from:?}");
    }
    assert!(S::can_reopen(S::Done, true));
    assert!(!S::can_reopen(S::Done, false));

    // Assert: абзац гайда называет ровно те же пять групп.
    let windows = paragraph(&guide_text(), "**Окна причины.**");
    for needle in [
        "выход из «Требует внимания» в стадию-источник",
        "«Проверка владельцем» → «В работе»",
        "«Удалить»",
        "«Вернуть в работу» из «Готово»",
        "«Закрыть» для пустой строки",
        "Все прочие переходы окон не имеют",
    ] {
        assert!(windows.contains(needle), "абзац окон без «{needle}»");
    }
}

#[test]
fn user_guide_primary_button_paragraph_matches_domain() {
    // Arrange: залитая кнопка — следующему шагу, в Ревью кода её нет.
    for depth in [Depth::Full, Depth::Lite, Depth::Fast] {
        assert_eq!(
            S::primary_action(S::ReviewResult, false, depth, None),
            None,
            "залитая кнопка в Ревью кода при {depth:?}"
        );
    }
    assert_eq!(
        S::primary_action(S::Draft, false, Depth::Full, None),
        Some(PrimaryAction::GoTo(S::Analys))
    );
    assert_eq!(
        S::primary_action(S::UserReview, false, Depth::Full, None),
        Some(PrimaryAction::Close)
    );
    assert_eq!(S::primary_action(S::Done, false, Depth::Full, None), None);
    assert_eq!(
        S::primary_action(S::Deleted, false, Depth::Full, None),
        None
    );

    // Assert: абзац гайда говорит то же словами.
    let primary = paragraph(&guide_text(), "**Залитая кнопка.**");
    for needle in [
        "не больше одной",
        "на черновике залита «Аналитика»",
        "в «Проверке владельцем» залита «Закрыть»",
        "В «Ревью кода» залитых кнопок нет",
    ] {
        assert!(
            primary.contains(needle),
            "абзац залитой кнопки без «{needle}»"
        );
    }
}
