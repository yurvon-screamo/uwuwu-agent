//! Контракт достижимости шага снимка в cucumber-сценариях (#2391, тестовая
//! фаза; дельта по ревью тестов): шаг «сделан снимок» зарегистрирован как
//! Then (`#[cucumber::then]` в documentation/steps.rs), поэтому его
//! эффективное ключевое слово в сценарии обязано быть «Тогда» —
//! прямое Then-ключевое слово либо наследующееся («И», «Но», …) после
//! шага типа Then. Наследующее слово после «Дано» даёт типу шага Given:
//! cucumber определения не находит, шаг помечается skipped, сценарий
//! останавливается до захвата, а процесс при этом остаётся зелёным —
//! ровно класс молчаливого пропуска бага-фикса #4616 (board-card).
//! Текстовый doc_contract синтаксис ключевых слов не проверяет.
//!
//! Таблица ключевых слов — русская локаль gherkin 0.16 (транзитивно
//! через cucumber): given — «Дано», «Пусть», «Допустим»; when — «Когда»,
//! «Если»; then — «Тогда», «То», «Затем»; and — «И», «Также», «К тому
//! же»; but — «Но», «А», «Иначе». «*» настоящим парсером всегда даёт
//! Given (альтернатива given из списка локали пробуется первой), а не
//! наследование — классификатор повторяет парсер, не интуицию.
//! Наследование сбрасывается на каждом заголовке сценария, структуры
//! сценария и предыстории локали, как у настоящего парсера.
//! Сверка счётчиков: число проверенных шагов снимка обязано равняться
//! числу строк фич с текстом «сделан снимок» — строка с нераспознанным
//! ключевым словом не уходит молча в None, а красит контракт.
//! Скоуп пина — только шаги снимка; прочие Then-шаги этим контрактом
//! не покрываются (их достижимость сегодня показывает прогон cucumber).

fn manifest_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Keyword {
    Given,
    When,
    Then,
}

/// Тип шага по его начальной строке: заданный тип либо наследование
/// предыдущего (and/but семейства локали; «*» — Given, см. таблицу).
#[derive(Clone, Copy, Debug, PartialEq)]
enum StepClass {
    Given,
    When,
    Then,
    Inherit,
}

const KEYWORDS: &[(&str, StepClass)] = &[
    ("Тогда ", StepClass::Then),
    ("Затем ", StepClass::Then),
    ("То ", StepClass::Then),
    ("Когда ", StepClass::When),
    ("Если ", StepClass::When),
    ("Допустим ", StepClass::Given),
    ("Пусть ", StepClass::Given),
    ("Дано ", StepClass::Given),
    ("К тому же ", StepClass::Inherit),
    ("Также ", StepClass::Inherit),
    ("Иначе ", StepClass::Inherit),
    ("И ", StepClass::Inherit),
    ("Но ", StepClass::Inherit),
    ("А ", StepClass::Inherit),
    // «*» есть во всех списках локали; парсер пробует given первым,
    // поэтому шаг с «*» всегда получает тип Given (проба ревью).
    ("* ", StepClass::Given),
];

/// Заголовки, сбрасывающие наследование типа шага: сценарии, структуры
/// сценария и предыстории русской локали gherkin 0.16.
const RESET_HEADERS: &[&str] = &[
    "Сценарий:",
    "Пример:",
    "Структура сценария:",
    "Шаблон сценария:",
    "Предыстория:",
    "Контекст:",
];

fn classify(line: &str) -> Option<(StepClass, &str)> {
    KEYWORDS
        .iter()
        .find_map(|(word, class)| line.strip_prefix(word).map(|rest| (*class, rest)))
}

/// Проход по одному feature-файлу: возвращает (проверено шагов снимка,
/// строк снимка). Паникует на первом недостижимом шаге снимка.
fn scan_feature(path: &std::path::Path) -> (usize, usize) {
    let text = std::fs::read_to_string(path).expect("feature читается");
    let mut effective: Option<Keyword> = None;
    let (mut checked, mut lines) = (0usize, 0usize);
    // Идём по строкам; заголовок сценария/структуры/предыстории
    // сбрасывает наследование ключевого слова (как настоящий парсер).
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if RESET_HEADERS.iter().any(|h| line.starts_with(h)) {
            effective = None;
            continue;
        }
        if line.contains("сделан снимок") {
            lines += 1;
            assert!(
                classify(line).is_some(),
                "{}:{}: строка снимка с нераспознанным ключевым словом: {}",
                path.display(),
                lineno + 1,
                line
            );
        }
        let Some((class, rest)) = classify(line) else {
            continue;
        };
        let kw = match class {
            StepClass::Given => Keyword::Given,
            StepClass::When => Keyword::When,
            StepClass::Then => Keyword::Then,
            StepClass::Inherit => effective.unwrap_or_else(|| {
                panic!(
                    "{}:{}: наследующее ключевое слово первым в сценарии — \
                     наследовать нечего: {}",
                    path.display(),
                    lineno + 1,
                    line
                )
            }),
        };
        effective = Some(kw);
        if rest.starts_with("сделан снимок") {
            checked += 1;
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
    (checked, lines)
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

    // Act: проход по каждому файлу.
    let (mut checked, mut lines) = (0usize, 0usize);
    for path in &files {
        let (c, l) = scan_feature(path);
        checked += c;
        lines += l;
    }

    // Assert: сверка счётчиков — ни одна строка снимка не потеряна
    // классификатором; контракт непустой.
    assert_eq!(
        checked, lines,
        "проверено шагов снимка {checked}, строк снимка в фичах {lines}"
    );
    assert!(checked > 0, "шаги снимка нашлись: контракт не пустой");
    eprintln!("snapshot_step_contract: проверено шагов снимка: {checked}");
}
