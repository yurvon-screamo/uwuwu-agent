//! Пины гейтов канона: кросс-дефовые гейты спавна и пины корневого
//! канона (AGENTS.md). Удаление или переформулировка любой клаузы
//! должна сделать пин красным.

use super::{agent_doc, assert_clauses};

/// Док в корне репо (AGENTS.md читается оттуда, не из `agents/`).
fn repo_file(rel: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(rel);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("repo doc {} unreadable: {e}", path.display()))
}

/// #1734: каждый гейт обязан спрашивать про архитектуру UI — клауза живёт
/// в методичке агента, которую спавн-карьера отдаёт по указателю выше.
/// Удаление или переформулировка любой клаузы должна сделать пин красным.
#[test]
fn ui_architecture_gate_clauses_are_present_in_agent_defs() {
    let cases: &[(&str, &[&str])] = &[
        (
            "developer",
            &[
                "A UI slice must name the layout mechanism (the built-in primitives of the stack). Manual geometry is forbidden!",
                "When you fix a named root cause, grep the whole repository for that mechanism. Put unhandled occurrences into the report with a reason.",
                "A UI change that alters layout needs a matrix of width in points × DPR. For a webview, check the fresh build, not only the headless rig.",
            ],
        ),
        (
            "plan-reviewer",
            &[
                "Scope growth from a point fix to a rewrite without the owner's verbatim sanction is High. A `lite`/`fast` row whose scope grew into a structural rewrite goes to the owner as a question before approval (the depth of a live row is the owner's word).",
                "A UI plan with manual geometry is High (the class “violations of the project's architecture”).",
            ],
        ),
        (
            "code-quality-reviewer",
            &[
                "For a fix by mechanism, check all occurrences of the mechanism. Deliver either a class fix or an explicit exception list with reasons.",
                "Growing file-complexity in a touched file between tasks is Common at minimum. A note in the file header does not close it.",
                "Transport self-check and blind-catalog rule",
                "`~/uwuwu-agent/scripts/uwu-mcp-call.sh check`",
                "`opencode api get /api/mcp` decides",
                "2 minutes for the catalog-change",
                "Never hand-roll raw MCP clients",
                "`gh api` against the hub is not a fallback.",
            ],
        ),
        (
            "tester",
            &["Zoom is a required state next to empty, loading, and error states. Run the matrix from the plan, not a single size."],
        ),
        (
            "dreamer",
            &["For a task with a UI delta, find decisions nobody made explicitly (custom mechanisms, manual geometry). If there is no ADR or record, flag it to the owner."],
        ),
    ];

    for (agent, clauses) in cases {
        let doc = agent_doc(agent);
        assert_clauses(&doc, agent, clauses);
    }
}

/// #1734/#2163: точка остановки укороченной глубины при выросшем скопе —
/// в general-каноне.
#[test]
fn short_depth_scope_growth_clause_is_present_in_agents_md() {
    let canon = repo_file("AGENTS.md");
    assert_clauses(
        &canon,
        "AGENTS.md",
        &["The scope of a `lite`/`fast` row grown into a rework stops at Needs attention with a question about switching the depth to `full` (or promoting the row to Design)."],
    );
}

/// #2163: пересмотренный список типов (8 значений, `legacy` слит в
/// `refactoring`) — канон AGENTS.md и скелет TASK-TEMPLATE.md. Клауза
/// перечня идёт до `| infrastructure. Definitions`, поэтому дописанный в
/// конец `| legacy` тоже краснит пин; определения типов держит соседний
/// `type_definitions_are_pinned_in_agents_md`.
#[test]
fn type_lists_drop_legacy_in_canon_docs() {
    let canon = repo_file("AGENTS.md");
    assert_clauses(
        &canon,
        "AGENTS.md",
        &["bug | spike | docs | other | feature | refactoring | qa | infrastructure. Definitions:"],
    );
    let template = repo_file("TASK-TEMPLATE.md");
    assert_clauses(
        &template,
        "TASK-TEMPLATE.md",
        &[
            "**feature** and every type of its pipeline (docs, other, refactoring, qa, infrastructure):",
            "docs/other/refactoring/qa/infrastructure — records only when the task carries a new or",
        ],
    );
}

/// #2163 (NFT-1): определения восьми типов в general-каноне — каждая
/// клауза свёрена дословно, состав типов — из канона `TASK_TYPES`: тип без
/// определения или переписанное определение краснит пин.
#[test]
fn type_definitions_are_pinned_in_agents_md() {
    let expected: &[(&str, &str)] = &[
        (
            "bug",
            "behavior diverging from the expected, a repro needed (strict TDD, red first; no reproduction → ask)",
        ),
        ("feature", "new or changed behavior"),
        (
            "refactoring",
            "code shape without new functionality, including removal of dead and legacy code (`legacy` is merged here)",
        ),
        (
            "infrastructure",
            "the live contour: deploy, configs, creds, CI, daemons, data migrations",
        ),
        (
            "spike",
            "research, the answer is a conclusion, not code (no code, body report → Needs attention)",
        ),
        ("qa", "tests and check contours, no production code"),
        ("docs", "text: wiki, README, task bodies"),
        (
            "other",
            "a question, a summary, a one-off order without a repository artifact",
        ),
    ];
    assert_eq!(
        expected.len(),
        crate::naming::TASK_TYPES.len(),
        "определения покрывают ровно канон типов"
    );
    let canon = repo_file("AGENTS.md");
    for (kind, definition) in expected {
        let clause = format!("{kind} — {definition}");
        assert!(
            canon.contains(&clause),
            "AGENTS.md: определение типа «{kind}» потеряно или переписано"
        );
    }
    // UC-2: матрица — рекомендация триажа, не запрет
    assert_clauses(
        &canon,
        "AGENTS.md",
        &["Depth matrix type → depth — `agents/analyst.md` (Contract): the recommendation for triage, not a ban; a deviation is fixed with a reason in the body."],
    );
}
