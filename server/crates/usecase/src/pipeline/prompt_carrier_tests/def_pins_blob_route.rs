//! Пины блоб-маршрута длинного отчёта (uwuwu#2796, остаток #2238):
//! клауза живёт в корневом каноне `AGENTS.md` для всех отчётных ролей
//! (слово владельца, комм. 9049 — вариант 1), повтор/ссылка — в дефах
//! план-ревьюера и остальных отчётных ролей. Отдельный носитель, а не
//! рост `def_pins.rs`: тот файл уже за лимитом канона размеров, новый пин
//! не должен двигать baseline без нужды. Снос клаузы или потеря
//! `text_blob` из любого носителя краснит пин до мержа.

use super::{agent_doc, assert_clauses, repo_file};

/// #2796: общая клауза в `AGENTS.md` — черновик файлом, скан того же
/// файла, `blob_put` без данных, `curl -X PUT`, `task_comment` с
/// `text_blob`; base64/JS-литерал/перенабор — не маршрут.
#[test]
fn agents_md_pins_blob_route_for_long_reports_2796() {
    let agents_md = repo_file("AGENTS.md");
    assert_clauses(
        &agents_md,
        "AGENTS.md",
        &[
            "tens-of-KB report text does not go through the context: draft it as a file in `<env>/scratch`, scan that same file, `blob_put` without data,",
            "`curl -X PUT --data-binary @file '<put_url>'`, then `uwuwu_task_comment({number, project, text_blob: key, session: <your session id>})`",
            "verify with `uwuwu_task_get`",
            "Base64 through the context, a JS template literal and retyping are not routes for the report (#2796)",
            "the scanned file is the file sent as `text_blob`, after the scan the literal is not retyped",
        ],
    );
}

/// #2796: повтор в дефе план-ревьюера (инстанс #2756) и короткие ссылки
/// в остальных отчётных дефах — маршрут назван каждой роли, пишущей
/// длинные комментарии.
#[test]
fn reporting_defs_pin_blob_route_2796() {
    let plan_reviewer = agent_doc("plan-reviewer");
    assert_clauses(
        &plan_reviewer,
        "plan-reviewer",
        &[
            "Tens-of-KB report text follows the general blob route in `AGENTS.md` (#2796):",
            "`blob_put` without data",
            "text_blob: key",
            "the scanned file is the file sent as `text_blob`",
            "after the scan the literal is not retyped",
        ],
    );

    let tester = agent_doc("tester");
    assert_clauses(
        &tester,
        "tester",
        &[
            "A long report follows the general blob route in `AGENTS.md` (#2796): draft it as a",
            "`blob_put` without data",
            "text_blob: key",
            "after the scan the literal is not retyped",
        ],
    );

    let test_reviewer = agent_doc("test-reviewer");
    assert_clauses(
        &test_reviewer,
        "test-reviewer",
        &[
            "A long report follows the general blob route in `AGENTS.md` (#2796):",
            "`blob_put` without data",
            "text_blob: key",
            "after the scan the literal is not retyped",
        ],
    );

    let analyst = agent_doc("analyst");
    assert_clauses(
        &analyst,
        "analyst",
        &[
            "A long comment follows the general blob route in `AGENTS.md`",
            "`blob_put` without data",
            "text_blob: key",
            "after the scan the literal is not retyped",
        ],
    );

    let analyst_reviewer = agent_doc("analyst-reviewer");
    assert_clauses(
        &analyst_reviewer,
        "analyst-reviewer",
        &[
            "A long comment follows the general blob route in `AGENTS.md` (#2796):",
            "`blob_put` without data",
            "text_blob: key",
            "after the scan the literal is not retyped",
        ],
    );
}
