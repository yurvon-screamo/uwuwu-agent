//! CI-пины job `ui` (#2371, UC-5, образ — wasm_gate_tests foilcap)
//! и шага «Install qlty» job `qlty` (#2726):
//! тест читает живой `.github/workflows/ci.yml` и пинит триггеры,
//! точные команды, таргет wasm до clippy, область `server/ui/*`
//! в changes и вход `ui` в needs агрегатора `CI`. Существующий пин
//! protoc (`dependency_pins.rs` серверных тестов) не дублируется.
use std::path::PathBuf;

fn workflow() -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read_to_string(root.join(".github/workflows/ci.yml"))
        .expect("ci.yml читается от корня репозитория")
}

fn ui_file(name: &str) -> String {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(manifest.join(name))
        .unwrap_or_else(|_| panic!("{name} читается из server/ui"))
}

/// Текст job по имени: от `  <name>:` до следующего job того же уровня.
fn job_block<'a>(yaml: &'a str, name: &str) -> &'a str {
    let start = yaml
        .find(&format!("\n  {name}:\n"))
        .unwrap_or_else(|| panic!("job {name} не найден в ci.yml"));
    let rest = &yaml[start + 1..];
    // Следующий job — заголовок ровно в два пробела (не вложенные строки).
    let mut offset = 1;
    while let Some(rel) = rest[offset..].find("\n  ") {
        let at = offset + rel;
        let after = rest[at + 3..].chars().next();
        if after.is_some_and(|c| c != ' ') {
            return &rest[..at + 1];
        }
        offset = at + 1;
    }
    rest
}

/// Токенное присутствие needle: следующий символ обязан быть
/// границей токена, иначе префикс (connections внутри connections_v2,
/// `--retry 12` внутри `--retry 123`) маскирует потерю значения
/// (Low-ревью PR #767, #2714).
fn has_token(line: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(rel) = line[from..].find(needle) {
        let after = from + rel + needle.len();
        let boundary = line[after..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'));
        if boundary {
            return true;
        }
        from = after;
    }
    false
}

/// Токенное присутствие `--test <stem>` через has_token.
fn has_test_token(line: &str, stem: &str) -> bool {
    has_token(line, &format!("--test {stem}"))
}

/// Токенное присутствие флага со значением (`--retry 12`) через has_token.
fn has_flag_token(line: &str, flag: &str) -> bool {
    has_token(line, flag)
}

/// Имена объявленных [[test]]-таргетов из Cargo.toml: разбор по блокам
/// без вложенного перебора (qlty nested-control-flow).
fn declared_test_targets(cargo_toml: &str) -> Vec<String> {
    let mut in_test_block = false;
    let mut declared = Vec::new();
    for line in cargo_toml.lines() {
        let trimmed = line.trim();
        if trimmed == "[[test]]" {
            in_test_block = true;
            continue;
        }
        if trimmed.starts_with('[') {
            in_test_block = false;
            continue;
        }
        if !in_test_block {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("name") else {
            continue;
        };
        let Some(value) = rest.split('=').nth(1) else {
            continue;
        };
        let name = value.trim().trim_matches('"');
        if !name.is_empty() {
            declared.push(name.to_string());
        }
    }
    declared
}

fn assert_binary_lists_complete(ui: &str) {
    // Полнота списков бинарей (#2470): каждый stem tests/*.rs обязан
    // встречаться ровно в своём шаге — снимковые (snapshot_*, кроме
    // snapshot_step_contract) в снимковом шаге через snapshot-retry,
    // прочие в основном контуре; documentation и --lib — тоже там.
    // Новый снимковый бинарь (напр. snapshot_wiki у #2414) без строки
    // в снимковом шаге красит этот пин при любом порядке мержа.
    let main_line = ui
        .lines()
        .find(|l| l.contains("cargo test --lib"))
        .expect("основной контур ui не найден");
    let snapshot_line = ui
        .lines()
        .find(|l| l.contains("bash snapshot-retry.sh cargo test"))
        .expect("снимковый шаг ui не найден");
    assert!(
        has_test_token(main_line, "documentation"),
        "documentation потерян из основного контура ui"
    );
    // Объявленные [[test]]-таргеты вне tests/*.rs (documentation —
    // harness=false в Cargo.toml) тем же токенным пином: новый
    // объявленный бинарь без строки в контуре не теряется молча.
    let declared = declared_test_targets(&ui_file("Cargo.toml"));
    // Граница токена доказана на паре-префиксе: подстрока без границы
    // не считается присутствием.
    assert!(!has_test_token("--test connections_v2", "connections"));
    assert!(has_test_token("--test connections_v2", "connections_v2"));
    assert!(has_test_token("--test connections --test x", "connections"));

    for name in &declared {
        assert!(
            has_test_token(main_line, name),
            "объявленный [[test]] {name} потерян из основного контура ui"
        );
        assert!(
            !has_test_token(snapshot_line, name),
            "объявленный [[test]] {name} лишний в снимковом шаге"
        );
    }
    let tests_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut stems: Vec<String> = std::fs::read_dir(&tests_dir)
        .expect("каталог tests читается")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .filter_map(|p| p.file_stem()?.to_str().map(str::to_string))
        .collect();
    stems.sort();
    assert!(!stems.is_empty(), "stems тестов найдены");
    for stem in &stems {
        if stem.starts_with("snapshot_") && stem != "snapshot_step_contract" {
            assert!(
                has_test_token(snapshot_line, stem),
                "снимковый бинарь {stem} потерян из снимкового шага"
            );
            assert!(
                !has_test_token(main_line, stem),
                "снимковый бинарь {stem} дублируется в основном контуре"
            );
        } else {
            assert!(
                has_test_token(main_line, stem),
                "тест {stem} потерян из основного контура ui"
            );
            assert!(
                !has_test_token(snapshot_line, stem),
                "тест {stem} лишний в снимковом шаге"
            );
        }
    }
}

/// Блок одного шага job: от `      - name: <name>` до следующего шага
/// того же уровня (шаги job ui лежат в шесть пробелов).
fn step_block<'a>(job: &'a str, name: &str) -> &'a str {
    let marker = format!("\n      - name: {name}\n");
    let start = job
        .find(&marker)
        .unwrap_or_else(|| panic!("шаг {name} не найден в job ui"));
    let rest = &job[start + 1..];
    match rest[1..].find("\n      - ") {
        Some(rel) => &rest[..rel + 2],
        None => rest,
    }
}

#[test]
fn ui_job_triggers_and_commands_are_pinned() {
    let yaml = workflow();

    // Триггеры workflow целиком (#2371): PR, push в master, ручной запуск.
    for needle in [
        "on:\n  pull_request:",
        "push:\n    branches:\n      - master",
        "workflow_dispatch:",
    ] {
        assert!(yaml.contains(needle), "триггер потерян: {needle:?}");
    }

    let ui = job_block(&yaml, "ui");
    for needle in [
        "needs: changes",
        "if: needs.changes.outputs.ui == 'true'",
        "targets: wasm32-unknown-unknown",
        "run: cd server/ui && cargo fmt --check",
        "run: cd server/ui && cargo clippy --all-targets -- -D warnings",
        "run: cd server/ui && cargo clippy --target wasm32-unknown-unknown --lib -- -D warnings",
        "mesa-vulkan-drivers vulkan-tools",
        "vulkaninfo --summary",
        "run: cd server/ui && cargo test --lib --test audit_2443_regressions",
        "run: bash server/ui/snapshot-retry.test.sh",
        "run: cd server/ui && bash snapshot-retry.sh cargo test --test snapshot_board --test snapshot_screens -- --test-threads=1",
    ] {
        assert!(ui.contains(needle), "job ui потерял: {needle:?}");
    }

    // Таргет wasm объявлен строго до wasm-clippy шага.
    let target_at = ui.find("targets: wasm32-unknown-unknown").unwrap();
    let clippy_wasm_at = ui
        .find("cargo clippy --target wasm32-unknown-unknown --lib")
        .unwrap();
    assert!(target_at < clippy_wasm_at, "targets раньше clippy wasm");

    assert_binary_lists_complete(ui);

    // Сигнатура повтора (#2470): скрипт и стенд держат дословную строку
    // живого CI-лога; пин читает оба файла, расход формы ловится здесь,
    // а не молчанием повтора в реальном CI.
    let script = ui_file("snapshot-retry.sh");
    assert!(
        script.contains("signal: 11, SIGSEGV"),
        "snapshot-retry.sh потерял сигнатуру SIGSEGV"
    );
    let stand = ui_file("snapshot-retry.test.sh");
    assert!(
        stand.contains("(signal: 11, SIGSEGV: invalid memory reference)"),
        "snapshot-retry.test.sh потерял verbatim-фикстуру сигнатуры"
    );

    // Область изменений: правки server/ui включают job ui. С #2651 ui-ветка
    // расщеплена: server/ui/* — только ui; server/Dockerfile отдельно
    // ui+plugins (dockerfile-cache-mounts читает его lib-пинами).
    let changes = job_block(&yaml, "changes");
    assert!(
        changes.contains("server/ui/*) ui=true"),
        "область server/ui/* потеряна в changes"
    );
    assert!(
        changes.contains("server/Dockerfile) ui=true; plugins=true"),
        "область server/Dockerfile потеряна в changes"
    );
    assert!(
        changes.contains("ui: ${{ steps.areas.outputs.ui }}"),
        "output ui потерян в changes"
    );

    // Стендовая джоба (#2391, S3): матрица из e2e-matrix.txt, PR — smoke,
    // stand-e2e в needs агрегатора, гард до прогона.
    let prepare = job_block(&yaml, "stand-prepare");
    assert!(
        prepare.contains("server/ops/stand/e2e-matrix.txt"),
        "stand-prepare потерял файл матрицы"
    );
    let stand_e2e = job_block(&yaml, "stand-e2e");
    for needle in [
        "UWUWU_E2E=1 timeout 600 cargo test --test '${{ matrix.stem }}'",
        "bash server/ops/stand/tests/check_stand_matrix.sh",
        "timeout-minutes: 30",
    ] {
        assert!(
            stand_e2e.contains(needle),
            "job stand-e2e потерял: {needle:?}"
        );
    }

    // Агрегатор CI принимает job ui в needs (required-контекст).
    let ci = job_block(&yaml, "CI");
    assert!(
        ci.contains("needs: [changes, fmt, rust, plugins, stand-shell, stand-prepare, stand-e2e, scripts-shell, design-sync, ui, qlty, migration-number-gate, sweep-merged-branches-test]"),
        "ui выпал из needs агрегатора CI"
    );
}

/// Повтор PPA-выборок шага lavapipe (#2714): транзиентный 503 внешнего
/// PPA красил required CI на master (run 49826401214 на 3cc4166).
/// Ровно два curl шага ходят на ppa.launchpadcontent.net, и каждый
/// обязан нести повторы; громкий отказ без фолбэка на стоковую mesa
/// (сообщение шага) сохраняется. Бюджет повтора выведен из окна
/// инцидента: два master-рана падали на PPA с 503 в 14:54:37Z и
/// 14:59:57Z — разнос 320 с; 12 попыток с задержкой 30 с дают 360 с
/// ожидания на выборку, дольше наблюдавшегося окна (Common-ревью).
#[test]
fn lavapipe_ppa_fetches_retry_transient_errors() {
    let yaml = workflow();
    let ui = job_block(&yaml, "ui");
    let step = step_block(ui, "lavapipe (софтверный Vulkan)");
    let fetches: Vec<&str> = step
        .lines()
        .filter(|l| l.contains("curl") && l.contains("ppa.launchpadcontent.net"))
        .collect();
    assert_eq!(
        fetches.len(),
        2,
        "шаг lavapipe качает PPA не ровно двумя curl: {}",
        fetches.len()
    );
    // Граница токена доказана на паре-префиксе: подстрока без границы
    // не считается присутствием флага.
    assert!(!has_flag_token("curl --retry 123 -fsSL", "--retry 12"));
    assert!(has_flag_token("curl --retry 12 -fsSL", "--retry 12"));
    for line in &fetches {
        for flag in [
            "--retry 12",
            "--retry-delay 30",
            "--retry-all-errors",
            "--connect-timeout 10",
        ] {
            assert!(
                has_flag_token(line, flag),
                "PPA-выборка потеряла {flag}: {line:?}"
            );
        }
    }
    // Зависшая попытка обязана умирать по --max-time и доходить до повтора
    // (#2792): у индекса бюджет мал, у дебов — по живому замеру размера.
    assert!(!has_flag_token(
        "curl --max-time 100 -fsSL",
        "--max-time 10"
    ));
    assert!(!has_flag_token(
        "curl --connect-timeout 100 -fsSL",
        "--connect-timeout 10"
    ));
    let packages = fetches
        .iter()
        .find(|l| l.contains("kisak-packages.gz"))
        .expect("строка Packages.gz найдена");
    let deb = fetches
        .iter()
        .find(|l| l.contains("ubuntu/$fn"))
        .expect("строка дебов найдена");
    assert!(
        has_flag_token(packages, "--max-time 10"),
        "индекс Packages.gz без --max-time 10: {packages:?}"
    );
    assert!(
        has_flag_token(deb, "--max-time 60"),
        "дебы PPA без --max-time 60: {deb:?}"
    );
    assert!(
        step.contains("падаем громко, не молча на стоковой mesa"),
        "громкий отказ шага lavapipe потерян"
    );
}

/// Установщик qlty скачивается отдельно от исполнения и с повторами
/// (#2726): тот же класс, что PPA в #2714, — транзиентный 503/обрыв
/// внешней выборки `qlty.sh` красит required-джобу `qlty (delta)` и
/// агрегатор `CI` с первого сбоя. Пайп `curl | sh` недопустим: частичная выборка не
/// должна исполняться — сначала файл и проверка успеха загрузки
/// (`curl -f` с повторами; шаг идёт под `bash -e`, упавший curl не
/// доходит до `sh`), затем `sh` скачанного файла. Бюджет 12×30 с —
/// финальный бюджет #2714 из окна инцидента (два master-рана с 503
/// разнесены на 320 с; 360 с ожидания длиннее окна) и влезает в
/// `timeout-minutes: 10` джобы с запасом на установку и проверку.
#[test]
fn qlty_installer_fetches_with_retry_and_executes_downloaded_file() {
    let yaml = workflow();
    let qlty = job_block(&yaml, "qlty");
    let step = step_block(qlty, "Install qlty");
    // Пайп запрещён на самой строке выборки — классом, а не чёрным списком
    // написаний (`| sh`, `|  sh`, `| sudo sh`): в строке curl не должно
    // быть ни одного `|`.
    assert!(
        !step
            .lines()
            .filter(|l| l.contains("curl") && l.contains("https://qlty.sh"))
            .any(|l| l.contains('|')),
        "строка выборки qlty.sh снова пайпит в интерпретатор: {step:?}"
    );
    let fetches: Vec<&str> = step
        .lines()
        .filter(|l| l.contains("curl") && l.contains("https://qlty.sh"))
        .collect();
    assert_eq!(
        fetches.len(),
        1,
        "шаг Install qlty качает установщик не ровно одним curl: {}",
        fetches.len()
    );
    let fetch = fetches[0];
    // Граница токена та же, что у пина PPA: `--retry 12` в `--retry 123`
    // не считается присутствием флага.
    assert!(!has_flag_token("curl --retry 123 -fsSL", "--retry 12"));
    assert!(has_flag_token("curl --retry 12 -fsSL", "--retry 12"));
    for flag in [
        "--retry 12",
        "--retry-delay 30",
        "--retry-all-errors",
        "--connect-timeout 10",
        "--max-time 10",
    ] {
        assert!(
            has_flag_token(fetch, flag),
            "выборка qlty.sh потеряла {flag}: {fetch:?}"
        );
    }
    // Граница токена на max-time: значение 100 не засчитывается за 10 (#2792).
    assert!(!has_flag_token(
        "curl --max-time 100 -fsSL",
        "--max-time 10"
    ));
    let fetch_tokens: Vec<&str> = fetch.split_whitespace().collect();
    let out_at = fetch_tokens
        .iter()
        .position(|t| *t == "-o")
        .unwrap_or_else(|| panic!("выборка qlty.sh не пишет файл (-o): {fetch:?}"));
    let downloaded = fetch_tokens
        .get(out_at + 1)
        .unwrap_or_else(|| panic!("у -o нет пути файла: {fetch:?}"));
    // `-f` живёт в bundled коротких флагах (`-fsSL`) — токенная проверка
    // одиночного `-f` его не видит, поэтому смотрим состав короткого токена.
    let has_short_f = fetch
        .split_whitespace()
        .any(|t| t.starts_with('-') && !t.starts_with("--") && t.contains('f'));
    assert!(
        has_short_f,
        "выборка qlty.sh потеряла -f (HTTP-ошибка обязана валить шаг): {fetch:?}"
    );
    // Исполняется именно скачанный файл — токен после `-o` обязан совпасть
    // с аргументом `sh`, — и строго после его загрузки.
    let exec_line = step
        .lines()
        .find(|l| l.trim_start().starts_with("sh "))
        .expect("шаг Install qlty не исполняет скачанный файл строкой sh");
    let executed = exec_line.trim_start().strip_prefix("sh ").map(str::trim);
    assert_eq!(
        executed,
        Some(*downloaded),
        "исполняется не скачанный файл: -o {downloaded}, исполнение {exec_line:?}"
    );
    let exec_at = step
        .find(exec_line)
        .expect("строка исполнения найдена выше");
    let fetch_at = step
        .find(fetch)
        .expect("строка загрузки qlty.sh найдена выше");
    assert!(
        fetch_at < exec_at,
        "исполнение установщика стоит раньше его загрузки"
    );
    // Бюджет повторов обязан влезать в таймаут джобы, иначе защита от
    // транзиентного 503 сама красит required CI по таймауту. Ключ сверяется
    // целиком по строке (`timeout-minutes: 10` без отступов-обёртки): поиск
    // подстрокой по блоку удовлетворялся комментарием шага с тем же текстом
    // и не краснел при снижении настоящего ключа (Common ревью #2726).
    assert!(
        qlty.lines().any(|l| l.trim() == "timeout-minutes: 10"),
        "таймаут джобы qlty уехал от 10 минут — бюджет 12×30 с пересчитать"
    );
}

/// Исходник без комментариев: построчные `//` и вложенные `/* */`.
/// Строковые литералы не интерпретируются — пину достаточно: атрибут
/// обязан стоять первым элементом файла, литерал первым элементом быть
/// не может.
fn skip_line_comment(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i] != '\n' {
        i += 1;
    }
    i
}

fn skip_block_comment(chars: &[char], mut i: usize) -> usize {
    let mut depth = 1;
    i += 2;
    while i < chars.len() && depth > 0 {
        if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
            depth += 1;
            i += 2;
        } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
            depth -= 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    i
}

fn strip_rust_comments(src: &str) -> String {
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '/' && chars.get(i + 1) == Some(&'/') {
            i = skip_line_comment(&chars, i);
        } else if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
            i = skip_block_comment(&chars, i);
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Гейт std-часов под wasm (#2516, UC-1): дословное значение env шага,
/// его резолв в существующий конфиг с пятью путями, deny-атрибут строкой
/// кода и env строго внутри wasm-шага — иначе гейт молча зелёный, а CI
/// думает, что он есть (слепые зоны foilcap #1929).
#[test]
fn wasm_clock_gate_is_pinned() {
    let yaml = workflow();
    let ui = job_block(&yaml, "ui");

    let wasm_step = step_block(ui, "cargo clippy (ui wasm)");
    let native_step = step_block(ui, "cargo clippy (ui native)");
    assert_eq!(
        ui.matches("CLIPPY_CONF_DIR").count(),
        1,
        "CLIPPY_CONF_DIR встречается не ровно один раз в job ui"
    );
    assert!(
        !native_step.contains("CLIPPY_CONF_DIR"),
        "CLIPPY_CONF_DIR уехал на нативный шаг"
    );
    let value_line = wasm_step
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("CLIPPY_CONF_DIR:"))
        .expect("CLIPPY_CONF_DIR отсутствует в блоке wasm-шага");
    let value = value_line
        .strip_prefix("CLIPPY_CONF_DIR:")
        .expect("строка значения CLIPPY_CONF_DIR")
        .trim()
        .trim_matches('"');
    assert_eq!(
        value, "clippy-wasm",
        "значение CLIPPY_CONF_DIR уехало от пробной формы"
    );

    // Резолв значения (шаг идёт из server/ui) — существующий конфиг.
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let config_path = manifest.join(value).join("clippy.toml");
    let config = std::fs::read_to_string(&config_path)
        .unwrap_or_else(|_| panic!("конфиг по CLIPPY_CONF_DIR не читается: {config_path:?}"));
    // Reason проверяется на самих записях путей, а не по файлу целиком:
    // заголовок-комментарий конфига тоже содержит crate::api::now_ms и
    // маскировал бы потерю reason из записей (Low ревью #2516).
    let config_code: Vec<&str> = config
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect();
    for path in [
        "std::time::Instant",
        "std::time::SystemTime",
        "std::time::Instant::now",
        "std::time::SystemTime::now",
        "std::time::SystemTime::elapsed",
    ] {
        let needle = format!("path = \"{path}\"");
        assert!(
            config_code
                .iter()
                .any(|l| l.contains(&needle) && l.contains("crate::api::now_ms")),
            "запись {path} потеряла путь или reason про единый механизм времени"
        );
    }

    // deny-атрибут — первый элемент файла кодом, а не комментарий:
    // счищаем // и вложенные /* */ перед склейкой без пробелов (rustfmt
    // раскладывает атрибут на строки), затем требуем атрибут в начале —
    // блочный комментарий и строковый литерал с его текстом не проходят
    // (Low ревью #2516).
    let lib_rs = ui_file("src/lib.rs");
    let code_only: String = strip_rust_comments(&lib_rs)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        code_only.starts_with(
            "#![cfg_attr(target_arch=\"wasm32\",deny(clippy::disallowed_types,clippy::disallowed_methods))]"
        ),
        "deny-атрибут wasm-часов потерян из начала lib.rs"
    );
}

/// Скоуп гейта точен (#2516, UC-1): ровно пять записей контракта —
/// лишняя запись (например запрет законного `Duration`) молча
/// сузила бы гейт сверх плана; конфиг в корне пакета применился бы
/// и к нативному шагу с тестами (грабля foilcap #1929).
#[test]
fn wasm_clock_gate_scope_is_exact() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let config = std::fs::read_to_string(manifest.join("clippy-wasm/clippy.toml"))
        .expect("конфиг гейта читается из clippy-wasm");
    // Подсчёт по нормализованному тексту (без пробелов и строк-комментариев):
    // дословная подстрока path = " не видела однокавычную и безпробельную
    // формы записи (Low тест-ревьюера #2516) — обе формы легальны в TOML.
    let code: String = config
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let path_count = code.matches("path=").count();
    assert_eq!(
        path_count, 5,
        "скоуп гейта уехал от пяти записей контракта: path= встречается {path_count} раз"
    );
    for banned in ["\"std::time::Duration", "'std::time::Duration"] {
        assert!(
            !code.contains(banned),
            "Duration попал под запрет — он законен на обоих таргетах"
        );
    }
    assert!(
        !manifest.join("clippy.toml").exists(),
        "clippy.toml в корне пакета применится к нативному шагу и тестам"
    );
}
