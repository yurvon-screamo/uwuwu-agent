//! Пин условий и абзацев матрицы переходов (#2604, срез V2):
//! тройки пина #2608 («Из статуса | В статус | Кто ставит»)
//! колонку «Условие» и абзацы «Причина в поле экшен-блока» / «Залитая кнопка»
//! не сверяют — они остались только человеческим чек-листом.
//! Здесь доменные предикаты перебираются по всем глубинам и
//! direct, а текст гайда обязан назвать те же условия: правка
//! домена красит доменную половину, правка гайда — текстовую.

use std::path::PathBuf;
use uwuwu_domain::{Depth, PrimaryAction, SilentCloseProbe, Status as S};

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
    // Только табличная секция под заголовком матрицы (как у соседа
    // в user_guide.rs): дубль строки выше раздела ячейку не подменит.
    let start = text
        .find("#### Куда можно перейти из каждого статуса")
        .expect("раздел матрицы в гайде");
    let mut in_table = false;
    for line in text[start..].lines() {
        let line = line.trim();
        if !line.starts_with('|') {
            if in_table {
                break;
            }
            continue;
        }
        in_table = true;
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

    // Дверь NA: источник в дизайн-стадии у прямой и «Быстрый» не
    // предлагается — залита дверь в «Проверка владельцем»; без
    // известного источника — пикер ResumePicker.
    assert_eq!(
        S::primary_action(S::NeedsAttention, true, Depth::Full, Some(S::Design)),
        Some(PrimaryAction::GoTo(S::UserReview)),
        "дверь NA: прямая, источник Дизайн"
    );
    assert_eq!(
        S::primary_action(S::NeedsAttention, false, Depth::Fast, Some(S::ReviewPlan)),
        Some(PrimaryAction::GoTo(S::UserReview)),
        "дверь NA: Быстрый, источник Ревью плана"
    );
    assert_eq!(
        S::primary_action(S::NeedsAttention, false, Depth::Full, Some(S::Design)),
        Some(PrimaryAction::GoTo(S::Design)),
        "NA: полная глубина, источник Дизайн — без двери"
    );
    assert_eq!(
        S::primary_action(S::NeedsAttention, false, Depth::Full, None),
        Some(PrimaryAction::ResumePicker),
        "NA без источника — пикер стадии"
    );

    // Ячейки условий короткие и канонические: точное равенство,
    // чтобы аддитивный дрейф («или глубина Упрощённый» хвостом)
    // тоже красил тест, а не только удаление.
    let text = guide_text();
    let rows: [(&str, &str, &str); 9] = [
        (
            "К выполнению",
            "В работе",
            "только глубина «Быстрый» или прямая задача",
        ),
        (
            "К выполнению",
            "Дизайн",
            "не для прямой задачи и не для глубины «Быстрый»",
        ),
        (
            "Дизайн",
            "Ревью плана",
            "не для прямой задачи и не для глубины «Быстрый»",
        ),
        (
            "Ревью плана",
            "Дизайн",
            "не для прямой задачи и не для глубины «Быстрый»",
        ),
        (
            "В работе",
            "Тестирование",
            "не для глубины «Упрощённый» и «Быстрый»",
        ),
        (
            "Ревью кода",
            "Тестирование",
            "не для глубины «Упрощённый» и «Быстрый»",
        ),
        (
            "В работе",
            "Проверка владельцем",
            "только прямая задача или глубина «Упрощённый»/«Быстрый»",
        ),
        (
            "Ревью кода",
            "Проверка владельцем",
            "только глубина «Упрощённый»/«Быстрый» или прямая задача",
        ),
        (
            "Требует внимания",
            "Стадия-источник",
            "только с причиной в поле экшен-блока — причина обязательна; если стадия-источник неизвестна, выберите её в пикере экшен-блока; источник «Дизайн»/«Ревью плана» у прямой задачи и глубины «Быстрый» не предлагается — вместо него доступна дверь в «Проверка владельцем»",
        ),
    ];
    for (from, to, want) in rows {
        assert_eq!(
            condition(&text, from, to),
            want,
            "условие {from} → {to} разошлось с каноном"
        );
    }
}

#[test]
fn user_guide_reason_field_paragraph_matches_domain() {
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
    // Пятая группа — «Закрыть» для пустой строки: прямая проба
    // гарда молчаливого закрытия, не опосредованная чужим сьютом.
    assert!(S::can_close(S::Todo));
    let empty_row = SilentCloseProbe {
        not_planned: false,
        reason_present: false,
        current: S::Todo,
        has_pr: false,
        has_branch: false,
        result_empty: true,
    };
    assert!(
        S::silent_close_refused(empty_row),
        "пустая строка без причины не закрывается молча"
    );
    let with_reason = SilentCloseProbe {
        reason_present: true,
        ..empty_row
    };
    assert!(
        !S::silent_close_refused(with_reason),
        "пустая строка с причиной закрывается"
    );

    // Assert: абзац гайда называет ровно те же пять групп.
    let windows = paragraph(&guide_text(), "**Причина в поле экшен-блока.**");
    for needle in [
        "выход из «Требует внимания» в стадию-источник",
        "«Проверка владельцем» → «В работе»",
        "«Удалить»",
        "«Вернуть в работу» из «Готово»",
        "«Закрыть» для пустой строки",
        "Все прочие переходы причину не требуют",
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
