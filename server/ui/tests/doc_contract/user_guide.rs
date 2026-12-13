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
