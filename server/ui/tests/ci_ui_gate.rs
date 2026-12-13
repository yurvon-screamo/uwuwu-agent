//! CI-пины job `ui` (#2371, UC-5, образ — wasm_gate_tests foilcap):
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
        main_line.contains("--test documentation"),
        "documentation потерян из основного контура ui"
    );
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
        let needle = format!("--test {stem}");
        if stem.starts_with("snapshot_") && stem != "snapshot_step_contract" {
            assert!(
                snapshot_line.contains(&needle),
                "снимковый бинарь {stem} потерян из снимкового шага"
            );
            assert!(
                !main_line.contains(&needle),
                "снимковый бинарь {stem} дублируется в основном контуре"
            );
        } else {
            assert!(
                main_line.contains(&needle),
                "тест {stem} потерян из основного контура ui"
            );
            assert!(
                !snapshot_line.contains(&needle),
                "тест {stem} лишний в снимковом шаге"
            );
        }
    }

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

    // Область изменений: правки server/ui включают job ui.
    let changes = job_block(&yaml, "changes");
    assert!(
        changes.contains("server/ui/*|server/Dockerfile) ui=true"),
        "область server/ui/* потеряна в changes"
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
        ci.contains("needs: [changes, fmt, rust, plugins, stand-shell, stand-prepare, stand-e2e, scripts-shell, ui, qlty]"),
        "ui выпал из needs агрегатора CI"
    );
}
