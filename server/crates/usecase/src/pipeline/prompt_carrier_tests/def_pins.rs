//! Пины дефов: клауза мигрировала в конкретный деф `agents/*.md` —
//! удаление клаузы из дефа должно сделать пин красным.

use super::{agent_doc, assert_clauses, repo_file};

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
            "The analyst may change any task field except `status`, including `depth` of a live row (`task_edit(depth: …)`), regardless of the row's status; the server-side class gate still refuses a value that conflicts with the resulting stage",
            "`fast` rows enter In Progress only from the owner's hand",
            "a non-full depth is mutually exclusive with direct and draft",
        ],
    );
    assert!(
        !analyst.contains("Change the depth of a live row only by the owner's word"),
        "analyst: старая формулировка «only by the owner's word» про смену глубины не должна жить (#2756)"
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

/// uwuwu#2837: клауза названного носителя — правило не называется каноном,
/// пока носитель (файл, раздел, док) не открыт в этой сессии; ревьюер
/// без живого открытия — request_changes. Инстансы класса: #2352,
/// origa#2800 (правило «кадра» приписано `end2end/AGENTS.md`, где его нет).
#[test]
fn analyst_sourcing_named_carrier_clause_2837() {
    let analyst = agent_doc("analyst");
    assert_clauses(
        &analyst,
        "analyst",
        &[
            "A named carrier of a rule (file, section, doc) is opened in this session",
            "a rule absent from the named carrier is not called canon",
            "a number or link is not evidence",
        ],
    );
    let reviewer = agent_doc("analyst-reviewer");
    assert_clauses(
        &reviewer,
        "analyst-reviewer",
        &["named carrier opened live"],
    );
}

/// uwuwu#2829: форма ответа мутирующего тула проверяется по схеме из
/// `search(namespace:"uwuwu")` или на тестовом контуре — не боевым
/// вызовом на живую доску (дример #2738 создал `test-should-not-create`
/// ради формы `task_create`).
#[test]
fn mutating_tool_shape_probe_clause_2829() {
    let agents = repo_file("AGENTS.md");
    assert_clauses(
        &agents,
        "AGENTS.md",
        &[
            "search(namespace:",
            "on a test contour",
            "never by a live call on a live board",
        ],
    );
    let dreamer = agent_doc("dreamer");
    assert_clauses(
        &dreamer,
        "dreamer",
        &["never probed by a live call on a live board"],
    );
}

/// uwuwu#2795: Live-run gate девелопера покрывает механизм на внешней
/// границе — живая проба фактического ответа границы до Result review
/// (инстансы foilcap#2764, #2786: контракт принят по симуляции).
#[test]
fn developer_live_run_gate_external_boundary_2795() {
    let dev = agent_doc("developer");
    assert_clauses(
        &dev,
        "developer",
        &[
            "external boundary",
            "actual boundary response",
            "sticky-retry",
        ],
    );
}

/// uwuwu#2825: аргумент `task-env` — числовой номер строки; slug-каталоги
/// и ручной `git worktree add` в обход `task-env` запрещены (env-имена
/// `livepeak`/`peakabort` не сопоставлялись строке и не старели).
#[test]
fn task_env_numeric_row_clause_2825() {
    let agents = repo_file("AGENTS.md");
    assert_clauses(
        &agents,
        "AGENTS.md",
        &[
            "The `task-env` argument is the numeric row number",
            "bypassing `task-env` are forbidden",
        ],
    );
    let dev = agent_doc("developer");
    assert_clauses(&dev, "developer", &["numeric row number"]);
}

/// uwuwu#2794: тяжёлые прогоны под `ulimit -v` + `timeout` — дочерние
/// процессы делят cgroup с opencode-serve, безлимитный ушедший в разнос
/// прогон кладёт serve со всеми сессиями машины OOM-киллом.
#[test]
fn heavy_runs_resource_limits_clause_2794() {
    for agent in ["developer", "tester", "code-quality-reviewer"] {
        let doc = agent_doc(agent);
        assert_clauses(&doc, agent, &["ulimit -v", "OOM-kills opencode-serve"]);
    }
}

/// uwuwu#2600: у аналитика каталогов нет — клауза запрета пересоздания
/// доменных каталогов вместо строки каталога #2317.
#[test]
fn analyst_def_pins_no_catalog_clause_2600() {
    let analyst = agent_doc("analyst");
    assert_clauses(
        &analyst,
        "analyst",
        &["the wiki has no domain catalogs since 2026-12-15 (uwuwu#2600) — do not create `*-индекс` docs or catalog rows"],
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
            "Per-session run: the compact dump from the prompt",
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

/// uwuwu#2600: у дримера каталогов нет (разделы 4 и 5) — запрет
/// пересоздания вместо строки каталога и процедуры резолва #2317.
#[test]
fn dreamer_def_pins_no_catalog_clause_2600() {
    let dreamer = agent_doc("dreamer");
    assert_clauses(
        &dreamer,
        "dreamer",
        &[
            "**no wiki catalogs (uwuwu#2600)** — the domain catalogs (`*-индекс` / `Experience/_index`) were deleted by the owner's order of 2026-12-15; a doc needs no catalog row: agents find docs by search and `docs_ls`, humans by the UI sidebar. Do not recreate catalogs;",
            "A newly created article needs no catalog row — the wiki catalogs were deleted 2026-12-15 (uwuwu#2600).",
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
        &["final formatting of a large body — one full rewrite from a fresh read with a snapshot in `/tmp/opencode/<task>/` (`## Итог` first, `## План` → `## Решение`) and an H2-list check against the expected layout after the rewrite; the sectional path — for edits along the way"],
    );
}

#[test]
fn code_reviewer_def_pins_low_only_fix_owner() {
    let reviewer = agent_doc("code-quality-reviewer");
    assert_clauses(
        &reviewer,
        "code-quality-reviewer",
        &[
            "`lite`/`fast` row the developer then fixes the Low items and sets `Review` themselves from `In Progress` — no confirm round",
            "`lite`/`fast`-строки — после фикса и self-check разработчик сам ставит `Review` ребром In Progress → Review (сценарий Low-раунда #2608; confirm-раунда нет, верификатор фикса — владелец в Review)",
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
        &[
            "`lite`/`fast` rows — after the fix and self-check you set **Review** yourself from In Progress",
            "Never set Review from In Progress on the first pass of a `lite`/`fast` row before Result review",
        ],
    );
}

/// uwuwu#2600: у дева для docs-only финиша каталогов нет — правки вики
/// перечисляются в отчёте по слагам, каталоги не трогаются.
#[test]
fn developer_def_pins_no_catalog_clause_2600() {
    let developer = agent_doc("developer");
    assert_clauses(
        &developer,
        "developer",
        &["Wiki docs have no domain-catalog rows since 2026-12-15 (uwuwu#2600): a docs-only finish does not touch any `*-индекс` catalog and lists the edited wiki slugs in the report."],
    );
}

/// #2756: право аналитика менять поля живой строки (слово владельца
/// 17.12.2026) — поля карточки, кроме статуса, на любой стадии, в пределах
/// серверного классового гейта на результирующую стадию. Пин держит клаузу
/// целиком (перенос строки свёрнут, прецедент #1828): правка любой смысловой
/// части краснит тест.
#[test]
fn analyst_reviewer_def_pins_depth_ownership() {
    let reviewer = agent_doc("analyst-reviewer").replace("\n  ", " ");
    assert_clauses(
        &reviewer,
        "analyst-reviewer",
        &[
            "The analyst may change any task field except `status`, including `depth` of a live row, regardless of the row's status; the server-side class gate still refuses a value that conflicts with the resulting stage",
            "`fast` is for a row without a tester and without Design",
        ],
    );
    assert!(
        !reviewer.contains("changing the depth of a live row is the owner's `task_edit`"),
        "analyst-reviewer: старая формулировка «the owner's `task_edit`» про смену глубины не должна жить (#2756)"
    );
}

/// #2163 (UC-2): матрица «тип → глубина» у аналитика — второй предмет
/// задачи, а не украшение дефа. Пин держит каждую строку (тип, глубина,
/// причина) и покрытие: тип канона без строки матрицы или чужая строка —
/// красный. Правка одной клетки (docs → `full`) краснит пин.
#[test]
fn analyst_def_pins_depth_matrix_rows() {
    // Ожидание — значения из утверждённой матрицы; состав типов — из
    // канона (`TASK_TYPES`), чтобы строка и тип не разъезжались.
    let expected: &[(&str, &str, &str)] = &[
        (
            "bug",
            "`full`",
            "the red test and the test contour are the fix",
        ),
        (
            "feature",
            "`full`",
            "the plan and the tests are part of the work",
        ),
        (
            "refactoring",
            "`full`",
            "tests prove the behavior did not change",
        ),
        (
            "infrastructure",
            "`full`",
            "the price of an error on the live contour",
        ),
        (
            "spike",
            "`lite`",
            "the plan of hypotheses matters, there is nothing to test",
        ),
        ("qa", "`lite`", "the test author is not a separate tester"),
        ("docs", "`fast`", "no plan and no test contour"),
        ("other", "`fast`", "the pipe is rare and short"),
    ];
    let analyst = agent_doc("analyst");
    let rows = depth_matrix_rows(&analyst);
    assert!(
        !rows.is_empty(),
        "analyst: таблица «Type | Depth | Why» не найдена в дефе"
    );
    for (kind, depth, why) in expected {
        assert!(
            rows.iter()
                .any(|(t, d, w)| t == kind && d == depth && w == why),
            "analyst: строка матрицы «{kind} | {depth} | {why}» потеряна или изменена"
        );
    }
    let mut matrix_types: Vec<&str> = rows.iter().map(|(t, _, _)| t.as_str()).collect();
    matrix_types.sort_unstable();
    let mut canon_types: Vec<&str> = crate::naming::TASK_TYPES
        .iter()
        .map(|t| crate::naming::task_type_name(*t))
        .collect();
    canon_types.sort_unstable();
    assert_eq!(
        matrix_types, canon_types,
        "analyst: матрица покрывает ровно канон типов — без чужих и без пропусков"
    );
    assert_clauses(
        &analyst,
        "analyst",
        &[
            "The matrix is a recommendation for triage, not a ban: a deviation is legal, fix the reason in the body",
        ],
    );
}

/// Строки таблицы «Type | Depth | Why» дефа аналитика: (тип, глубина,
/// причина). Разделитель шапки и чужие таблицы не попадают.
fn depth_matrix_rows(doc: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in doc.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("| Type | Depth | Why |") {
            inside = true;
            continue;
        }
        if !inside {
            continue;
        }
        if !trimmed.starts_with('|') {
            break;
        }
        let cells: Vec<&str> = trimmed
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() != 3 {
            continue;
        }
        if cells
            .iter()
            .all(|c| c.chars().all(|ch| ch == '-' || ch == ':'))
        {
            continue; // разделитель шапки
        }
        out.push((
            cells[0].to_string(),
            cells[1].to_string(),
            cells[2].to_string(),
        ));
    }
    out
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

/// #2219 (NFT-1): слово владельца из чата сессии доезжает до задачи
/// дословным комментарием в том же ходе — клауза дословно в стадийных
/// дефах; снос строки из любого дефа краснит пин до мержа.
#[test]
fn chat_owner_word_clause_is_pinned_in_stage_defs() {
    for agent in ["developer", "code-quality-reviewer", "tester"] {
        let doc = agent_doc(agent);
        assert_clauses(
            &doc,
            agent,
            &[
                "The owner's word from this session's chat lands in the same turn as a verbatim task comment: quote, date, time; the task body references that comment.",
                // #2788: продолжение канона — релей сервера, ветки (б)/(в).
                "the server itself posts the reply verbatim as the owner's comment",
                "post no copy of your own",
                "If the receipt reports NOT relayed",
                "you record yourself as before",
                // #2789: клауза session в том же вызове, что и owner_answer.
                "a factory call with `owner_answer` but no valid `session` is refused before writing (#2789)",
            ],
        );
    }
}

/// #2287: вход директом на живой строке, «свои PR» и стоп на пустой
/// дельте перед мержем — канон живёт в дефе разработчика.
#[test]
fn developer_def_pins_direct_entry_and_delta_stop_clauses() {
    let developer = agent_doc("developer");
    assert_clauses(
        &developer,
        "developer",
        &[
            "Entering direct on a live row: `task_edit(direct: true)` on a row not in Draft with full depth",
            "other rows' PRs under the shared account — ask the owner with a «PR → строка → статус» list",
            "zeros in `gh pr view --json additions,deletions,changedFiles` or an empty `git diff --cached origin/master`",
            "дельта снята — закрыть PR или восстановить?",
            "`git checkout origin/master -- .` in a conflict merge is forbidden",
        ],
    );
}

#[test]
fn tester_def_pins_coverage_pin_red_proof() {
    // #2283: пин покрытия без красного доказательства пином не является —
    // тестер обобщал мутации проверенных групп на все. Мутации канон-доков
    // гоняются в detached ворктри, иначе правка уходит в живые инструкции сессии.
    let tester = agent_doc("tester");
    assert_clauses(
        &tester,
        "tester",
        &[
            "A coverage pin goes to push only after it was seen red",
            "Mutate canon docs in a detached worktree, not the live one",
        ],
    );
}

/// uwuwu#2436: закрытие замечаний после ревью аналитики — поименованный
/// список в комментарии закрытия, якорь ровно один раз в поименованном
/// разделе; до-правковая подстрока якорем не считается.
#[test]
fn analyst_def_pins_closed_remarks_named_list_2436() {
    let analyst = agent_doc("analyst");
    assert_clauses(
        &analyst,
        "analyst",
        &[
            "Closing remarks after analytics review (uwuwu#2436): a claim «замечания закрыты» is invalid without a named list in the closing comment (channel analys, the same comment as the verdict), not in the body.",
            "Each line: remark (verbatim excerpt or ID) → body section → anchor.",
            "The anchor is a verbatim substring of the inserted text occurring **exactly once** in the body and inside the named section; a substring already present before the edit (a quote in the statement, a generic phrasing) does not count — extend the candidate with context until it occurs once.",
            "After writing the body, re-read it live via `task_get`, save it to a temp file and count each anchor (`grep -o` on the file: exactly 1) and its section (the anchor after the named section heading); the comment line carries «вхождений: 1, раздел: X».",
            "An eyes-only check without an anchor and a paraphrase of the remark do not count.",
        ],
    );
}

/// uwuwu#2436: встречная проверка ревьюера аналитики по тем же якорям —
/// тот же подсчёт по живому телу, список не заменяет встречный поиск.
#[test]
fn analyst_reviewer_def_pins_closed_remarks_2436() {
    let reviewer = agent_doc("analyst-reviewer");
    assert_clauses(
        &reviewer,
        "analyst-reviewer",
        &[
            "**Closed remarks** (uwuwu#2436) — the closing comment has no named list (remark → body section → anchor); or an anchor occurs not exactly once in the live body, sits outside the named section, is a paraphrase, or was already present before the edit — repeat the same count on the live body (`task_get` → temp file → `grep -o`: exactly 1, and the anchor after the named section heading) — request_changes.",
            "The list replaces a full re-read, not the counter-check.",
        ],
    );
}

/// uwuwu#2436: перезамер чисел прозы тела после слияния с мастером —
/// три части доказательства в секции «Отчёт инженера» тела, grep старого
/// значения с контекстным якорем метрики пуст до заявления.
#[test]
fn developer_def_pins_body_number_remeasurement_2436() {
    let developer = agent_doc("developer");
    assert_clauses(
        &developer,
        "developer",
        &[
            "Body-number re-measurement (uwuwu#2436): on trigger B — after a merge/rebase with master bringing new source data, or on a «сверено построчно / пересчитано» claim — the body's «## Отчёт инженера» section (not the PR comment, which only links to it) carries three parts:",
            "(1) the recount command verbatim from the source;",
            "(2) its output for each prose number (bullets and paragraphs outside generated tables; generated tables are covered by the command output as a whole, not per-cell)",
            "(3) the shifted list «metric · was · became · body places» — or an explicit «сдвинувшихся нет» with the command and its output.",
            "Before the claim, grep the old value in the live body (body from `task_get` into a temp file) with the metric's context anchor — it must be empty; a bare number without context does not count.",
        ],
    );
}

/// uwuwu#2436: независимый пересчёт чисел прозы тестером по той же
/// команде; доказательство читается из секции «Отчёт инженера» тела.
#[test]
fn tester_def_pins_body_number_recount_2436() {
    let tester = agent_doc("tester");
    assert_clauses(
        &tester,
        "tester",
        &[
            "For qa rows with prose numbers in the body (uwuwu#2436): independently recount the prose numbers (bullets and paragraphs outside generated tables) on the main scenario with the same command, and read the evidence from the body's «Отчёт инженера» section — the recount command verbatim, its output per prose number, and the shifted list «metric · was · became · body places»; a mismatch is a fail under the non-reproducible-verification clause below. Do not rewrite the body.",
            "The body's prose numbers do not reproduce from the source recount, or the «Отчёт инженера» recount evidence (command, output, shifted list) is missing (uwuwu#2436).",
        ],
    );
}

/// uwuwu#2751: скан открытых PR на триаже для строк из симптомного класса
/// (симптом поименован вместе с конкретным файлом, любой тип) — дубль под
/// уже идущий фикс не рождается на входе (инстанс foilcap#2704).
#[test]
fn analyst_def_pins_open_pr_scan_clause_2751() {
    let analyst = agent_doc("analyst");
    assert_clauses(
        &analyst,
        "analyst",
        &[
            "**Open-PR scan for symptom rows** (uwuwu#2751)",
            "for a row whose symptom is named together with a concrete file (an error, debt, or gate in file X) — any row type — before the verdict, scan the result repository's open PRs for the named file",
            "GitHub — `gh pr list --state open` plus the candidate branch diff (the full file list of a PR — `gh api repos/<owner>/<repo>/pulls/N/files --paginate`; the `files` field of `gh pr list` silently truncates at 100), Forgejo/Gitea — `gt pr list --host <url> --repo <owner>/<repo> --state open` plus the diff",
            "plus active rows of the same pain via `task_list`. The source actually used (gh, gt, or git probes) is named in the analysis comment.",
            "The same fix already sits in an open PR of a neighbour row — the row is not elaborated as a duplicate: a neighbour in Todo/Wait is absorbed per the merge rule; a neighbour in Analys, Review Analys, or already in work — a question to the owner (**Needs attention** with the PR link); a neighbour in Draft — a question to the owner (triage does not promote Draft). A silent second pass is forbidden.",
            "Rows without a named file, and rows where the file is only an implementation target without a symptom in it, are outside this scan (the owner's word, comment 8842) — board dedup still runs.",
        ],
    );
}

/// uwuwu#2751: зеркало у ревьюера аналитики — дубль против открытого PR
/// репозитория результата и отсутствие следа скана у симптомной строки.
#[test]
fn analyst_reviewer_def_pins_duplicates_open_pr_2751() {
    let reviewer = agent_doc("analyst-reviewer");
    assert_clauses(
        &reviewer,
        "analyst-reviewer",
        &[
            "A duplicate against an open PR of the result repository is also request_changes with the PR link; for a symptom-row (the symptom named together with a concrete file, any type) a missing scan trace (source and result) in the elaboration — request_changes.",
            "Rows outside the class keep this checklist item unchanged.",
        ],
    );
}

/// uwuwu#2751: тот же скан разработчику перед стартом — отдельным
/// предложением рядом с факт-проверкой строк без Design, середина
/// запиненного предложения факт-проверки не тронута.
#[test]
fn developer_def_pins_pre_start_pr_scan_2751() {
    let developer = agent_doc("developer");
    assert_clauses(
        &developer,
        "developer",
        &[
            "Before the first edit, a symptom-row (the symptom named together with a concrete file, any type, including rows with Design) gets the same open-PR scan as the analyst's",
            "and a check that the fix is not merged into master and the symptom still reproduces; the same fix already in an open PR — stop and ask the owner (**Needs attention**) before any edit.",
        ],
    );
}

/// uwuwu#2751: рецепт закрытия своего PR как дубликата — флаг automerge
/// гасится на шаге Result review до любого перехода, независимо от глубины.
#[test]
fn developer_def_pins_duplicate_close_automerge_off_2751() {
    let developer = agent_doc("developer");
    assert_clauses(
        &developer,
        "developer",
        &[
            "**Closing your own PR as a duplicate** (uwuwu#2751): when your own PR is closed on the owner's verbatim word as a duplicate and the fix is already in master, turn `automerge` off (`task_edit` automerge false) at the Result review step before any status transition you or the reviewer set from your delta — regardless of depth.",
            "A `full` row enters Review later from Testing already with the flag off; a `lite`/`fast` row turns the flag off in the same move as your own transition to Review.",
            "Without this, the tick bounces the row back to In Progress with «PR closed without a merge» (own closed PR — variant B, #2613) — the instance foilcap#2704, 16 seconds after the transition.",
            "A closed PR for another reason (cancelled, superseded) is not this recipe: the bounce there is correct.",
        ],
    );
}

/// uwuwu#2751: оговорка код-ревьюера — при включённом флаге и закрытом
/// как дубликат PR ревьюер гасит флаг сам в том же ходе, до перехода.
#[test]
fn code_reviewer_def_pins_duplicate_close_automerge_caveat_2751() {
    let reviewer = agent_doc("code-quality-reviewer");
    assert_clauses(
        &reviewer,
        "code-quality-reviewer",
        &[
            "If at the verdict the row's PR is closed as a duplicate on the owner's word and the fix is already in master while `automerge` is still on (the developer missed the step) — turn the flag off yourself (`task_edit` automerge false) in the same turn, before the verdict status transition; returning the row to the developer over the flag alone is not needed.",
        ],
    );
}

/// uwuwu#2751: guard-клауза тестера перед переходом pass без коммитов
/// в Review — третья точка выхода из поддубликата с включённым флагом.
#[test]
fn tester_def_pins_duplicate_guard_before_review_2751() {
    let tester = agent_doc("tester");
    assert_clauses(
        &tester,
        "tester",
        &[
            "Before the `Review` transition on this branch: if the row's PR is closed as a duplicate on the owner's word (the fix in master) and `automerge` is still on — the developer's and the reviewer's points were missed — turn the flag off yourself (`task_edit` automerge false) in the same turn, only then set `Review`.",
            "The test-reviewer route (pass with commits) is deliberately not covered by this guard: by that point the flag must already be off at the two upstream points.",
        ],
    );
}
