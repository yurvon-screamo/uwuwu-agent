//! Контракт основного проводника документации по болям (#2428):
//! функциональные группы и их сценарии присутствуют в
//! `tests/documentation/user-guide.md`, сквозные BDD-эпизоды по
//! группам на месте, каждая картинка-ссылка проводника резолвится
//! в существующий файл. Полноту снимков и привязок эталонов здесь
//! не повторяем — это дело инвентаря и модуля `references`.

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
fn user_guide_groups_scenarios_and_journeys() {
    let text = guide_text();
    for heading in [
        "## Группа 0. Вход и доступ",
        "## Группа «Задачи»",
        "## Группа «Цели»",
        "## Группа «Расписание»",
        "### Сценарий Вход-1.",
        "### Сценарий Задачи-1.",
        "### Сценарий Задачи-2.",
        "### Сценарий Задачи-3.",
        "### Сценарий Цели-1.",
        "### Сценарий Расписание-1.",
    ] {
        assert!(
            text.contains(heading),
            "проводник без группы или сценария: {heading}"
        );
    }
    for file in [
        "journey-tasks.feature",
        "journey-goals.feature",
        "journey-schedule.feature",
    ] {
        assert!(
            text.contains(file),
            "проводник не называет сквозной эпизод {file}"
        );
        let path = journey_path(file);
        assert!(path.is_file(), "сквозной эпизод существует: {path:?}");
    }
}

#[test]
fn user_guide_images_resolve() {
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
        if !target.starts_with("http") {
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
        images >= 10,
        "проводник: снимков-доказательств не меньше десяти, нашлось {images}"
    );
}
