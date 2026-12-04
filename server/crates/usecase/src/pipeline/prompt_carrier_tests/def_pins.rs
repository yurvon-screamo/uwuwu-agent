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
            "per the TASK-TEMPLATE skeleton",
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

/// uwuwu#1887: новая клауза активации fact_track, не перенос из Rust-промптов.
/// Отдельный тест: чистка семейства «мигрировавших» пинов не заденет её.
#[test]
fn analyst_def_pins_fact_track_activation_clause() {
    let analyst = agent_doc("analyst");
    assert_clauses(
        &analyst,
        "analyst",
        &[
            "pass `fact_track: true` to `task_create` for every new row that needs no Design and no tester",
            "Fast-track rows enter In Progress only from the owner's hand",
        ],
    );
}

/// uwuwu#1932: шаг сверки принадлежности — новый шаг, не перенос из
/// Rust-промптов. Отдельный тест: снос шага из дефа краснит пин до мержа.
#[test]
fn analyst_def_pins_belonging_check_step() {
    let analyst = agent_doc("analyst");
    assert_clauses(
        &analyst,
        "analyst",
        &[
            "decide the target board by the repository of the result, not the source of the incident",
            "title = old + «(перенос с uwuwu #N)»",
            "close the source with `task_close(not_planned: true)`",
            "one comment «перенесено в <проект> #M — <url>»",
            "A transfer that drops accumulated history — **Needs attention**",
        ],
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
/// скоуп триггера, среда против прода, цена правила, право на пересчёт).
#[test]
fn developer_def_pins_numeric_grounding_clause() {
    let developer = agent_doc("developer");
    assert_clauses(
        &developer,
        "developer",
        &["a numeric measurement a plan's premise or an acceptance criterion stands on names its environment state checked against production, and a rule the plan introduces names its full affected-case list derived from the data — missing either, the reviewer may demand a recount"],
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
