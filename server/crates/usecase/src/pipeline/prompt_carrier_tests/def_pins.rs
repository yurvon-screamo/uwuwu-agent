//! Пины дефов: клауза мигрировала в конкретный деф `agents/*.md` —
//! удаление клаузы из дефа должно сделать пин красным.

use super::{agent_doc, assert_clauses};

#[test]
fn analyst_def_pins_clauses_migrated_from_rust_prompts() {
    let analyst = agent_doc("analyst");
    assert_clauses(
        &analyst,
        "analyst",
        &[
            "`task_get` each — the request body in full",
            "A requirement enters the statement **only from a source**",
            "Invented content is marked",
            "The elaboration artifact — **the reworked task body**",
            "per the `~/uwuwu-agent/TASK-TEMPLATE.md` skeleton",
            "Proportionality of frames by type",
            "US/UC/NFT: local ID · frame · source",
            "a reproduction frame (you do not diagnose causes, no records)",
            "«what counts as the answer»",
            "Verdicts: elaborated",
            "into **Review Analys**",
            "duplicate/garbage →",
            "a real blocker →",
            "a fork the owner must decide →",
            "You do not implement the task",
            "do not write into the project's Design Spec",
            "**Split only real glue**",
        ],
    );
}

/// uwuwu#1887/#2163: клауза активации глубины у аналитика, не перенос из
/// Rust-промптов. Отдельный тест: чистка семейства «мигрировавших» пинов
/// не заденет её.
#[test]
fn analyst_def_pins_depth_activation_clause() {
    let analyst = agent_doc("analyst");
    assert_clauses(
        &analyst,
        "analyst",
        &[
            "pass `depth` from the matrix to `task_create` for every new row",
            "`fast` rows enter In Progress only from the owner's hand",
            "a non-full depth is mutually exclusive with direct and draft",
        ],
    );
}

/// uwuwu#1932: шаг сверки принадлежности — новый шаг, не перенос из
/// Rust-промптов. Отдельный тест: снос шага из дефа краснит пин до мержа.
/// Пин держит клаузу целиком (прецедент #1828): продолжения bullets
/// свёртываются, чтобы правка любой смысловой части краснила тест.
#[test]
fn analyst_def_pins_belonging_check_step() {
    let analyst = agent_doc("analyst");
    let flat = analyst.replace("\n  ", " ");
    assert_clauses(
        &flat,
        "analyst",
        &["Belonging: decide the target board by the repository of the result, not the source of the incident. Take the project name from `uwuwu_projects`; a repository name is not a project name. If the result belongs to another board, `task_create` there: title = old + «(перенос с <доска> #N)», where <доска> is the source board; body = the ready statement. Close the source with `task_close(not_planned: true)` (перенесено = дубль) and one comment «перенесено в <проект> #M — <url>». Gate: an owner decision or a resolved fork that lives only in the thread blocks the move — **Needs attention** with the thread linked. A review-verdict comment is not such history: carry its result into the body and move."],
    );
}

#[test]
fn analyst_reviewer_def_pins_clauses_migrated_from_rust_prompts() {
    let reviewer = agent_doc("analyst-reviewer");
    assert_clauses(
        &reviewer,
        "analyst-reviewer",
        &[
            "**Sources of requirements**",
            "An invented requirement",
            "**Frame by type**",
            "**Filled fields**",
            "**Title**",
            "`task_get` — the reworked body; verify against the request's sources",
            "Verdicts: approve",
            "into **Todo**",
            "request_changes →",
            "**Needs attention**",
            "The report — one comment per row",
            "no separate wave summary posts",
        ],
    );
}

#[test]
fn dreamer_def_pins_clauses_migrated_from_rust_prompts() {
    let dreamer = agent_doc("dreamer");
    assert_clauses(
        &dreamer,
        "dreamer",
        &[
            "Per-session run: the dump in full — the command from the prompt",
            "### 4. Project documentation hygiene",
            "Read the project docs **live**",
            "### 5. Experience (always)",
            "- ADR: if the session shows an accepted architectural decision",
            "Extract transferable knowledge",
            "**mandatory dedup**",
            "A close article exists —",
            "none — create one",
            "Nothing to take — a normal",
        ],
    );
}

#[test]
fn developer_def_maps_both_stage_markers_to_phases() {
    // Arrange
    let developer = agent_doc("developer");

    // Act — позиции клауз и обоих заголовков фаз.
    let planning = developer.find("# PHASE: PLANNING").unwrap();
    let implementation = developer.find("# PHASE: IMPLEMENTATION").unwrap();
    let design = developer.find("stage=developer/design").unwrap();
    let dev = developer.find("stage=developer/dev").unwrap();

    // Assert — перестановка маркеров между фазами ломает пин.
    assert!(planning < design && design < implementation);
    assert!(implementation < dev);
}

/// uwuwu#1828: клауза заземления числовых замеров в чек-листе плана —
/// удаление или переформулировка должна сделать пин красным. Пин держит
/// клаузу целиком (одно непрерывное предложение — все смысловые части:
/// скоуп триггера, среда против прода, полнота класса, цена правила, право на пересчёт).
#[test]
fn developer_def_pins_numeric_grounding_clause() {
    let developer = agent_doc("developer");
    assert_clauses(
        &developer,
        "developer",
        &["a numeric measurement a plan's premise or an acceptance criterion stands on names its environment state checked against production, and a rule the plan introduces names its full affected-case list derived from the data and the cases with the same symptom it leaves outside the class — missing any, the reviewer may demand a recount"],
    );
}

/// uwuwu#1978: клауза факт-сверки для строк без Design — новая клауза, не
/// перенос из Rust-промптов. Отдельный тест: чистка семейства мигрировавших
/// пинов не заденет её. Пин держит клаузу целиком (прецедент #1828/#1932):
/// правка любой смысловой части краснит тест до мержа.
#[test]
fn developer_def_pins_no_design_fact_check_clause() {
    let developer = agent_doc("developer");
    assert_clauses(
        &developer,
        "developer",
        &["On a row without Design, verify the statement's fact claims against live code before the first edit, record a fact matrix in the body under «Проверка» with axes drawn from the claim, write the gate from that matrix and not from reading the statement, and raise any discrepancy with the code as a question to the owner before edits"],
    );
}

/// #2142: финальное оформление большого тела — одна полная перезапись;
/// секционный путь не умеет ни переименовать заголовок, ни вставить секцию
/// в начало. Пин держит клаузу целиком (прецедент #1828/#1978).
#[test]
fn developer_def_pins_final_full_rewrite_clause() {
    let developer = agent_doc("developer");
    assert_clauses(
        &developer,
        "developer",
        &["final formatting of a large body — one full rewrite from a fresh read with a snapshot in scratch (`## Итог` first, `## План` → `## Решение`) and an H2-list check against the expected layout after the rewrite; the sectional path — for edits along the way"],
    );
}

#[test]
fn code_reviewer_def_pins_low_only_fix_owner() {
    let reviewer = agent_doc("code-quality-reviewer");
    assert_clauses(
        &reviewer,
        "code-quality-reviewer",
        &[
            "`lite`/`fast` rows return to `Result review` with the fix mark — the developer makes this move after pushing the fix",
            "`lite`/`fast`-строки — обратно в `Result review` с пометкой о фиксе: это ход разработчика после пуша",
        ],
    );
}

#[test]
fn tester_def_pins_environment_error_search_rule() {
    let tester = agent_doc("tester");
    assert_clauses(
        &tester,
        "tester",
        &["Before the live run, run `uwuwu_search` by the stand and task topic. On every environment error, run `uwuwu_search` by symptom. A missing project doc — `uwuwu_docs_ls Projects/<project>`, not a silent skip."],
    );
}

#[test]
fn code_reviewer_def_pins_short_depth_approve_route() {
    // #1933/#2163: у строки с укороченной глубиной тест-контур закрыт —
    // чистый approve уходит в Review. Без клаузы ревьювер пробует Testing,
    // получает отказ гарда и парковку вместо вердикта.
    let reviewer = agent_doc("code-quality-reviewer");
    assert_clauses(
        &reviewer,
        "code-quality-reviewer",
        &["a `lite`/`fast` row — `Review`: its test contour is closed, the guard refuses `Testing`"],
    );
}

/// #2163: маршрут dev после Low-only у укороченной глубины — отдельный
/// пин (до #2163 строка дева не была запинена, снос клаузы молчал).
#[test]
fn developer_def_pins_low_only_short_depth_route() {
    let developer = agent_doc("developer");
    assert_clauses(
        &developer,
        "developer",
        &["`lite`/`fast` rows — back to **Result review** with the fix mark"],
    );
}

/// #2163: граница владения глубиной в ревью аналитики — аналитик ставит
/// глубину при создании, живую строку меняет слово владельца. Пин держит
/// клаузу целиком (перенос строки свёрнут, прецедент #1828): правка любой
/// смысловой части краснит тест.
#[test]
fn analyst_reviewer_def_pins_depth_ownership() {
    let reviewer = agent_doc("analyst-reviewer").replace("\n  ", " ");
    assert_clauses(
        &reviewer,
        "analyst-reviewer",
        &[
            "The analyst sets `depth` when creating a row; changing the depth of a live row is the owner's `task_edit`",
            "`fast` is for a row without a tester and without Design",
        ],
    );
}

#[test]
fn tester_def_pins_reentry_delta_mode() {
    let tester = agent_doc("tester");
    assert_clauses(
        &tester,
        "tester",
        &["**Delta mode (a re-entry after the bug loop)**"],
    );
}
