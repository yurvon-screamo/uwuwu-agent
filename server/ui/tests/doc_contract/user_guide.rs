//! Контракт основного проводника документации для пользователя
//! (#2428): функциональные группы и их задачные разделы присутствуют
//! в `tests/documentation/user-guide.md`, сценарных заготовок и
//! QA-языка в пользовательском тексте нет, сквозные BDD-эпизоды
//! по группам существуют, каждая картинка-ссылка проводника
//! резолвится в существующий файл. Полноту снимков и привязок
//! эталонов здесь не повторяем — это дело инвентаря и модуля
//! `references`.

use std::path::PathBuf;

fn guide_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/documentation/user-guide.md")
}

fn guide_text() -> String {
    let path = guide_path();
    std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("проводник существует: {path:?}"))
}

fn journey_path(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/documentation/features")
        .join(file)
}

#[test]
fn user_guide_groups_and_tasks() {
    let text = guide_text();
    for heading in [
        "## Вход и доступ",
        "## Задачи",
        "## Цели",
        "## Расписание",
        "### Как войти в первый раз",
        "### Как выйти",
        "### Как понять, что происходит в проекте",
        "### Как принять решение по задаче",
        "### Как исправить параметры существующей задачи",
        "### Как принять готовую работу",
        "### Как найти конкретную задачу",
        "### Как закрыть задачу",
        "### Как удалить задачу",
        "### Как восстановить удалённую задачу",
        "### Как вернуть готовую задачу в работу",
        "### Как создать задачу",
        "### Как понять, движется ли проект к целям",
        "### Как завести цель",
        "### Как поправить или убрать цель",
        "### Как проверить, какие расписания настроены",
        "### Как завести расписание",
        "### Как поправить или убрать расписание",
    ] {
        assert!(
            text.contains(heading),
            "проводник без группы или задачи: {heading}"
        );
    }
    for artifact in [
        "Конец сценария",
        "предстоит снять",
        "будет снят браузером",
        "Сценарий Задачи-",
        "Сценарий Вход-",
        "Группа 0",
        "board-long-token",
        "Подтверждаете исход ветки",
        "## Частые вопросы",
    ] {
        assert!(
            !text.contains(artifact),
            "проводник не пользовательский текст, найден артефакт: {artifact}"
        );
    }
}

#[test]
fn user_guide_journeys_and_images() {
    for file in [
        "journey-tasks.feature",
        "journey-goals.feature",
        "journey-schedule.feature",
    ] {
        let path = journey_path(file);
        assert!(path.is_file(), "сквозной эпизод существует: {path:?}");
    }
    let text = guide_text();
    let guide_dir = guide_path()
        .parent()
        .expect("каталог проводника")
        .to_path_buf();
    let mut rest = text.as_str();
    let mut images = 0_usize;
    while let Some(open) = rest.find("](") {
        let after = &rest[open + 2..];
        let Some(close) = after.find(')') else {
            panic!("проводник: незакрытая ссылка-картинка");
        };
        let target = &after[..close];
        if !target.starts_with("http") && !target.starts_with('#') {
            let resolved = guide_dir.join(target);
            assert!(
                resolved.is_file(),
                "проводник: картинка {target} не резолвится из documentation/"
            );
            images += 1;
        }
        rest = &after[close + 1..];
    }
    assert!(
        images >= 8,
        "проводник: снимков-доказательств не меньше восьми, нашлось {images}"
    );
}

/// Пин матрицы переходов (#2608, срез 6): размеченная таблица гайда
/// («Из статуса | В статус | Кто ставит | Условие») сверяется с
/// доменом — каждое ребро базы и overlay присутствует ровно один раз
/// со своим контуром, лишних строк нет, ремонтные строки — ровно
/// доменные предикаты. Удаление строки из гайда красит тест.
#[test]
fn user_guide_transition_matrix_matches_domain() {
    use std::collections::HashSet;
    use uwuwu_domain::{Depth, Status};

    fn label(s: Status) -> &'static str {
        match s {
            Status::Draft => "Черновик",
            Status::Analys => "Аналитика",
            Status::ReviewAnalys => "Ревью аналитики",
            Status::Todo => "К выполнению",
            Status::Design => "Дизайн",
            Status::ReviewPlan => "Ревью плана",
            Status::InProgress => "В работе",
            Status::ReviewResult => "Ревью кода",
            Status::Testing => "Тестирование",
            Status::ReviewTesting => "Ревью тестов",
            Status::UserReview => "Проверка владельцем",
            Status::Done => "Готово",
            Status::NeedsAttention => "Требует внимания",
            Status::Wait => "Пауза",
            Status::Deleted => "Удалена",
            Status::Empty => "",
        }
    }
    const BUTTON: &str = "кнопка в карточке";
    const AGENT: &str = "агент или система (кнопки нет)";
    const REPAIR: &str = "ремонтное действие в карточке";

    let text = guide_text();
    let start = text
        .find("#### Куда можно перейти из каждого статуса")
        .expect("раздел матрицы в гайде");
    let mut rows: Vec<(String, String, String)> = Vec::new();
    for line in text[start..].lines().skip(1) {
        let line = line.trim();
        if !line.starts_with('|') {
            if rows.is_empty() {
                continue;
            }
            break;
        }
        let cells: Vec<&str> = line.split('|').map(|c| c.trim()).collect();
        if cells.len() < 5 || cells[1] == "Из статуса" || cells[1].starts_with("---") {
            continue;
        }
        rows.push((
            cells[1].to_string(),
            cells[2].to_string(),
            cells[3].to_string(),
        ));
    }
    assert!(!rows.is_empty(), "таблица матрицы не разобрана");

    let mut expected: HashSet<(String, String, String)> = HashSet::new();
    for from in Status::ALL {
        for to in Status::ALL {
            if from == to {
                continue;
            }
            if Status::can_transition_with(from, to, false, Depth::Full) {
                let contour = if to == Status::NeedsAttention {
                    AGENT
                } else {
                    BUTTON
                };
                expected.insert((label(from).into(), label(to).into(), contour.into()));
            }
        }
    }
    for (from, to) in [
        (Status::Todo, Status::InProgress),
        (Status::InProgress, Status::UserReview),
        (Status::ReviewResult, Status::UserReview),
    ] {
        assert!(Status::can_transition_with(from, to, true, Depth::Full));
        expected.insert((label(from).into(), label(to).into(), BUTTON.into()));
    }
    let mut specials: HashSet<(String, String, String)> = HashSet::new();
    let repair = |from: &str, to: &str, set: &mut HashSet<(String, String, String)>| {
        set.insert((from.into(), to.into(), REPAIR.into()));
    };
    specials.insert((
        label(Status::NeedsAttention).into(),
        "Стадия-источник".into(),
        BUTTON.into(),
    ));
    repair(
        "Любой статус, кроме «Удалена»",
        label(Status::Deleted),
        &mut specials,
    );
    for from in Status::ALL {
        if Status::can_close(from) {
            repair(label(from), label(Status::Done), &mut specials);
        }
    }
    repair(
        label(Status::Done),
        label(Status::InProgress),
        &mut specials,
    );
    repair(label(Status::Deleted), "Прежний статус", &mut specials);
    repair(label(Status::Deleted), label(Status::Todo), &mut specials);
    assert!(Status::can_reopen(Status::Done, true));
    assert!(Status::can_restore(Status::Deleted, Status::Todo, None));

    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    for row in &rows {
        assert!(
            expected.contains(row) || specials.contains(row),
            "строка гайда вне доменной матрицы: {row:?}"
        );
        assert!(seen.insert(row.clone()), "дубль строки матрицы: {row:?}");
    }
    for want in expected.iter().chain(specials.iter()) {
        assert!(seen.contains(want), "в гайде нет строки матрицы: {want:?}");
    }
}
