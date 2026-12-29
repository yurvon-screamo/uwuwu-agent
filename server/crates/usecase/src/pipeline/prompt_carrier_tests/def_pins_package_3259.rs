//! uwuwu#3259: клаузы пакета правок инструкций в дефах агентов. Потеря
//! или переформулировка — красный пин до мержа.

use super::{agent_doc, assert_clauses, repo_file};

#[test]
fn developer_def_pins_package_3259() {
    let dev = agent_doc("developer");
    assert_clauses(
        &dev,
        "developer",
        &[
            "Shared stash (uwuwu#3099)",
            "rename the row title in the same turn",
            "A passenger fix is an item of the host row's plan, not a separate pipeline row",
            "the developer on Design renames its own row in the same move that files the carrier",
            "The «Итог» section is written by a full `task_body` after a fresh read",
            "`ulimit -v` is not set on runs that spawn a browser (Playwright, chromedriver, CDP smokes)",
            "the resolution is pushed at once, the proof round goes as the next commit",
            "Removing a rule (a guard, a status, a config key, a restriction) is planned as a list of layers, not of files",
            "Waiting for an owner action (install a package, give sudo, press a button) in the chat is not a waiting point of the turn",
        ],
    );
}

#[test]
fn reviewer_and_tester_defs_pins_package_3259() {
    for name in [
        "code-quality-reviewer",
        "plan-reviewer",
        "tester",
        "test-reviewer",
    ] {
        let doc = agent_doc(name);
        assert_clauses(&doc, name, &["Shared stash (uwuwu#3099)"]);
        for name in ["code-quality-reviewer", "tester"] {
            assert_clauses(
                &agent_doc(name),
                name,
                &["or on the JS/Wasm runtime (Node, bun, `wasm-pack test`)"],
            );
        }
    }
    let plan = agent_doc("plan-reviewer");
    assert_clauses(
        &plan,
        "plan-reviewer",
        &[
            "**Delta rounds (uwuwu#3000, uwuwu#3039).**",
            "From the second round on, `request_changes` only for High/Common",
            "plan review of a spike is capped at 3 rounds",
            "`ulimit -v` is not set on runs that spawn",
        ],
    );
    let tester = agent_doc("tester");
    assert_clauses(
        &tester,
        "tester",
        &[
            "runs only in a copy of the tree",
            "the branch's working tree is not mutated and stays clean",
        ],
    );
    assert_clauses(
        &agent_doc("test-reviewer"),
        "test-reviewer",
        &["the tester's mutations ran in a copy of"],
    );
    assert_clauses(
        &agent_doc("code-quality-reviewer"),
        "code-quality-reviewer",
        &["`Projects/uwuwu/Code Mode: отчёт комментом"],
    );
}

#[test]
fn dreamer_and_analyst_defs_pins_package_3259() {
    let dreamer = agent_doc("dreamer");
    assert_clauses(
        &dreamer,
        "dreamer",
        &[
            "argument names are never guessed",
            "the same route as `text_blob` (uwuwu#3180)",
            "The carrier is the wiki doc `person/README`",
            "The first `session_export` call already extracts the content",
        ],
    );
    let analyst = agent_doc("analyst");
    assert_clauses(
        &analyst,
        "analyst",
        &[
            "**Registration rows (uwuwu#3341).**",
            "close the row Done (`task_close`) without Needs attention",
            "by `public_id`",
            "Take the project name from `projects()`",
            "`include_closed: true` per board and `search` over tasks and the wiki",
        ],
    );
    assert!(!analyst.contains("uwuwu_projects"), "мёртвое имя тула");
    assert!(
        !analyst.contains("per wave"),
        "волна аналитика снесена (uwuwu#3269)"
    );
    let agents_md = repo_file("AGENTS.md");
    assert_clauses(
        &agents_md,
        "AGENTS.md",
        &[
            "`pr_status` is an object too",
            "`content_blob` / `line_blob` / `new_blob`",
            "A negative conclusion by one tool is «not confirmed», not «no»",
            "the text is written without the scan and the report names it",
            "Done (close) for registration rows",
            "`bash ~/uwuwu-agent/server/ops/task-env.sh <N>`",
            "«В проде не действует до <действие>»",
            "the factory spawns no analyst after create",
        ],
    );
    assert_clauses(
        &repo_file("TASK-TEMPLATE.md"),
        "TASK-TEMPLATE.md",
        &[
            "«В проде не действует до <действие>»",
            "names the switch-on row",
            "uwuwu#3321",
        ],
    );
}
