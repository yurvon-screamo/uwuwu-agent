//! Контракт достижимости шага снимка в cucumber-сценариях (#2391, тестовая
//! фаза): шаг «с сделан снимок» зарегистрирован как Then
//! (`#[cucumber::then]` в documentation/steps.rs), поэтому его
//! эффективное ключевое слово в сценарии обязано быть «Тогда» —
//! прямое «Тогда» либо «И», наследующее тип предыдущего шага.
//! «И сделан снимок» сразу после «Дано» наследует Given: cucumber
//! определения не находит, шаг помечается skipped, сценарий
//! останавливается до захвата, а процесс при этом остаётся зелёным —
//! ровно класс молчаливого пропуска бага-фикса #4616 (board-card).
//! Текстовый doc_contract синтаксис ключевых слов не проверяет.

fn manifest_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Keyword {
    Given,
    When,
    Then,
}

#[test]
fn snapshot_step_effective_keyword_is_then_in_every_scenario() {
    let features_dir = manifest_dir().join("tests/documentation/features");
    // Arrange: все feature-файлы каталога сценариев.
    let mut files: Vec<_> = std::fs::read_dir(&features_dir)
        .expect("каталог feature существует")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "feature"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "feature-файлы найдены");

    let mut snapshots_checked = 0usize;
    for path in &files {
        let text = std::fs::read_to_string(path).expect("feature читается");
        let mut effective: Option<Keyword> = None;
        // Act/Assert: идём по строкам, «И» наследует тип предыдущего
        // шага, заголовок «Сценарий:» сбрасывает наследование.
        for (lineno, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.starts_with("Сценарий:") {
                effective = None;
                continue;
            }
            let keyword = if let Some(rest) = line.strip_prefix("Дано ") {
                effective = Some(Keyword::Given);
                Some((Keyword::Given, rest))
            } else if let Some(rest) = line.strip_prefix("Когда ") {
                effective = Some(Keyword::When);
                Some((Keyword::When, rest))
            } else if let Some(rest) = line.strip_prefix("Тогда ") {
                effective = Some(Keyword::Then);
                Some((Keyword::Then, rest))
            } else if let Some(rest) = line.strip_prefix("И ") {
                let inherited = effective.unwrap_or_else(|| {
                    panic!(
                        "{}:{}: шаг «И» первым в сценарии — наследовать нечего",
                        path.display(),
                        lineno + 1
                    )
                });
                Some((inherited, rest))
            } else {
                None
            };
            if let Some((kw, rest)) = keyword {
                if rest.starts_with("сделан снимок") {
                    snapshots_checked += 1;
                    assert_eq!(
                        kw,
                        Keyword::Then,
                        "{}:{}: шаг снимка с эффективным ключевым словом не-Then \
                         будет молча пропущен: {}",
                        path.display(),
                        lineno + 1,
                        line
                    );
                }
            }
        }
    }
    assert!(
        snapshots_checked > 0,
        "шаги снимка нашлись: контракт не должен быть пустым"
    );
    eprintln!("snapshot_step_contract: проверено шагов снимка: {snapshots_checked}");
}
