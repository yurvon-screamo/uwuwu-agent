//! Пины гейтов канона: кросс-дефовые гейты спавна и пины корневого
//! канона (AGENTS.md). Удаление или переформулировка любой клаузы
//! должна сделать пин красным.

use super::{agent_doc, assert_clauses, repo_file};
use uwuwu_domain::Status;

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
                "Scope growth from a point fix to a rewrite without the owner's verbatim sanction is High. A `lite`/`fast` row whose scope grew into a structural rewrite goes to the owner as a question before approval (the grown-scope decision is the owner's word — `AGENTS.md:60` gives the analyst the right to change any field except `status`, including `depth` of a live row, regardless of status, within the server-side class gate).",
                "A UI plan with manual geometry is High (the class “violations of the project's architecture”).",
                "ulimit -v",
            ],
        ),
        (
            "code-quality-reviewer",
            &[
                "For a fix by mechanism, check all occurrences of the mechanism. Deliver either a class fix or an explicit exception list with reasons.",
                "Growing file-complexity in a touched file between tasks is Common at minimum. A note in the file header does not close it.",
                "Blind-catalog rule",
                "`opencode api get /api/mcp` decides",
                "2 minutes for the catalog-change",
                "Never hand-roll raw MCP clients",
                "`gh api` against the hub is not a fallback.",
                "First step of a repeat round: one `task_get` call with `history: true`",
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
    assert!(
        !agent_doc("plan-reviewer").contains("the depth of a live row is the owner's word"),
        "plan-reviewer: старая формула про `depth` живой строки не должна жить (#2756)"
    );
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

/// uwuwu#2600: каталогов в вики нет — канон `AGENTS.md` запрещает
/// пересоздание `*-индекс` / `_index` (отмена правила #2317 словом владельца).
#[test]
fn no_wiki_catalogs_clause_is_present_in_agents_md_2600() {
    let canon = repo_file("AGENTS.md");
    assert_clauses(
        &canon,
        "AGENTS.md",
        &["**No wiki catalogs (uwuwu#2600)**: the domain catalogs (`*-индекс` / `Experience/_index`, formerly uwuwu#2317) are deleted by the owner's order of 2026-12-15 — agents navigate by search and `docs_ls`, humans by the UI sidebar. Do not recreate `*-индекс` / `_index` docs and do not maintain catalog rows."],
    );
}

/// #2163 (UC-1): маршрут по глубине — канон `AGENTS.md` держит его в четырёх
/// точках: буллет Fast-track (глубина правится `task_edit`, route lite/fast,
/// закрытый тест-контур), строка таблицы ролей (approve ревьюера результата),
/// клауза владельца полей живой строки и `task_edit(depth: …)`. Без пина
/// «`lite` — Design + dev, no tester» теряется зелёным прогоном — сервер
/// Design не гардит, в In Progress строку переводит рука владельца.
#[test]
fn depth_route_clauses_are_pinned_in_agents_md() {
    let canon = repo_file("AGENTS.md");
    assert_clauses(
        &canon,
        "AGENTS.md",
        &[
            // строка ролей: approve ревьювера результата по глубине
            "| Result reviewer | In Progress (request_changes, Low-only approve), Testing (clean approve), Review (lite/fast approve) |",
            // буллет Fast-track: точка правки глубины и пара с direct/draft
            "Pipeline depth (`depth` on `task_create` or `task_edit(depth: …)` — no recreation; a non-full depth is mutually exclusive with draft only; a direct row keeps whatever depth it carries — depth does not affect the direct pipe, #3158)",
            // route lite/fast — «Design остаётся» и «Design нет»
            "sets the route: `full` — Design + dev + testing; `lite` — Design + dev, no tester; `fast` — In Progress → Result review → Review, no Design and no tester.",
            // закрытый тест-контур укороченной глубины
            "A `lite`/`fast` row has the test contour closed: a clean approve → Review, Testing refused.",
            // владелец полей живой строки (#2756): аналитик меняет поля,
            // кроме статуса, на любой стадии — в пределах классового гейта
            "`complexity`, `priority`, `depth` и остальные поля живой строки, кроме статуса, меняют владелец и аналитик независимо от статуса строки — в пределах серверного классового гейта на результирующую пару «значение поля × стадия»",
        ],
    );
    assert!(
        !canon.contains("меняют владелец и аналитик на триаже"),
        "AGENTS.md: старая формулировка «на триаже» о праве на поля потеряна не должна (#2756)"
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
/// клауза свёрена дословно, а имена определений сверяются множеством с
/// каноном `TASK_TYPES` (не только числом): переименованный тип, тип без
/// определения и лишнее определение краснят пин.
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
    let canon = repo_file("AGENTS.md");
    for (kind, definition) in expected {
        let clause = format!("{kind} — {definition}");
        assert!(
            canon.contains(&clause),
            "AGENTS.md: определение типа «{kind}» потеряно или переписано"
        );
    }
    // Имена — из текста канона, а не из списка ожиданий: набор обязан
    // совпасть с `TASK_TYPES` (как в пине матрицы у аналитика).
    let definitions = definitions_segment(&canon);
    let mut names = definition_names(definitions);
    names.sort_unstable();
    let mut canon_names: Vec<String> = crate::naming::TASK_TYPES
        .iter()
        .map(|t| crate::naming::task_type_name(*t).to_string())
        .collect();
    canon_names.sort_unstable();
    assert_eq!(
        names, canon_names,
        "AGENTS.md: определения покрывают ровно канон типов — без пропусков и без чужих"
    );
    // UC-2: матрица — рекомендация триажа, не запрет
    assert_clauses(
        &canon,
        "AGENTS.md",
        &["Depth matrix type → depth — `agents/analyst.md` (Contract): the recommendation for triage, not a ban; a deviation is fixed with a reason in the body."],
    );
}

/// Куски строки Type-колонки: «Definitions: …» до клаузы матрицы.
fn definitions_segment(canon: &str) -> &str {
    let line = canon
        .lines()
        .find(|l| l.starts_with("- Type column"))
        .expect("AGENTS.md: строка Type-колонки на месте");
    let start = line
        .find("Definitions: ")
        .expect("AGENTS.md: перечень определений на месте")
        + "Definitions: ".len();
    let end = line
        .find(". Depth matrix type → depth")
        .expect("AGENTS.md: клауза матрицы на месте");
    &line[start..end + 1]
}

/// Имена определений из сегмента: имя — всё до первого « — » в куске
/// после «; ». Кусок без « — » пропускается (например, продолжение
/// определения `bug`: «no reproduction → ask)»); фильтр по строчным
/// буквам не нужен и вреден — он молча пропускал бы чужое определение
/// с именем вне строчных букв (`DevOps`, `data-eng`).
fn definition_names(segment: &str) -> Vec<String> {
    segment
        .split("; ")
        .filter_map(|chunk| {
            chunk
                .split_once(" — ")
                .map(|(name, _)| name.trim().to_string())
        })
        .filter(|name| !name.is_empty())
        .collect()
}

/// #1959 пп. 2 и 4: мутационные пробы — в копии дерева со своим target,
/// никогда в ворктри (общий target перетирает бинарь ворктри).
#[test]
fn probe_in_copy_clauses_are_present_1959() {
    let cases: &[(&str, &[&str])] = &[
        (
            "code-quality-reviewer",
            &[
                "Probes in a copy of the tree, never in the worktree",
                "a target shared with the worktree is forbidden",
            ],
        ),
        (
            "test-reviewer",
            &["with its own target", "CARGO_TARGET_DIR=<probe>/target"],
        ),
    ];
    for (agent, clauses) in cases {
        let doc = agent_doc(agent);
        assert_clauses(&doc, agent, clauses);
    }
}

/// #2220 п. 3: репо без `.qlty/` — `qlty_review` не зовётся, строка отчёта
/// — `qlty: n/a …` (скилл — носитель в корне репо, не в `agents/`).
#[test]
fn qlty_not_initialised_clauses_are_present_2220() {
    let doc = agent_doc("code-quality-reviewer");
    assert_clauses(
        &doc,
        "code-quality-reviewer",
        &["If the repository has no `.qlty/` (qlty not initialised here) — do not call `qlty_review`"],
    );
    let skill = repo_file("skills/rules-qlty/SKILL.md");
    assert_clauses(
        &skill,
        "skills/rules-qlty/SKILL.md",
        &["qlty: n/a — repo not initialised; lint:"],
    );
}

/// #2180: эвристика естественного языка — открытый класс; док фиксирует
/// фактическое поведение и принятые исключения, не универсальное обещание.
#[test]
fn natural_language_heuristic_clauses_are_present_2180() {
    let doc = agent_doc("developer");
    assert_clauses(
        &doc,
        "developer",
        &[
            "A natural-language heuristic is an open class",
            "never a universal promise",
            "there is no third class fix",
        ],
    );
}

/// #2219 (NFT-1): та же клауза слова владельца из чата — в дефе
/// plan-reviewer (кросс-дефовый гейт, семейство этого файла).
#[test]
fn chat_owner_word_clause_is_pinned_in_plan_reviewer_def() {
    let doc = agent_doc("plan-reviewer");
    assert_clauses(
        &doc,
        "plan-reviewer",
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

/// #2287: вход директом на живой строке — канон `AGENTS.md`, подпункт
/// «Direct tasks»: `task_edit(direct: true)` на строке не в Draft с
/// полной глубиной; флаг поставить нельзя — вопрос владельцу.
#[test]
fn direct_entry_on_live_row_clause_is_present_in_agents_md() {
    let canon = repo_file("AGENTS.md");
    assert_clauses(
        &canon,
        "AGENTS.md",
        &[
            "Entering direct on a live row: `task_edit(direct: true)` on a row not in Draft (any depth — depth does not affect the direct pipe, #3158), then `task_claim` and the direct-row finish (Review + PR cell) — from Todo and Analys as well: the edges Todo → Review and Analys → Review are open for a direct row (uwuwu#3267); the flag cannot be set — a question to the owner before the first factory status.",
        ],
    );
}

/// #2318 S0/S2: tracked `opencode.json` — сервер uwuwu в OAuth-режиме:
/// нет `oauth: false` (иначе `opencode mcp auth` флоу не запускает), нет
/// заголовка Authorization со статичным токеном (после сноса bearer
/// каждый запрос ловил бы 401), URL канонический — переезд на railway-
/// домен ронял бинарь сверкой покрытия resource.
#[test]
fn opencode_json_uwuwu_server_is_oauth_mode_2318() {
    let config = repo_file("opencode.json");
    let v: serde_json::Value =
        serde_json::from_str(&config).expect("opencode.json — валидный JSON");
    let srv = &v["mcp"]["servers"]["uwuwu"];
    assert_eq!(srv["url"], "https://mcp.agent.uwuwu.net/mcp", "{srv}");
    assert_ne!(
        srv.get("oauth"),
        Some(&serde_json::Value::Bool(false)),
        "oauth: false отключает OAuth-флоу клиента: {srv}"
    );
    // Поиск ключа без учёта регистра: HTTP-заголовок регистронезависим,
    // строчный `authorization` пина обязан ловить так же, как канон.
    let auth_header = srv.get("headers").and_then(|h| {
        h.as_object().and_then(|m| {
            m.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("Authorization"))
        })
    });
    assert!(
        auth_header.is_none(),
        "статичный Authorization в tracked-конфиге мёртв после #2318: {srv}"
    );
}

/// #2519 (NFT-1): фейл-фаст клауза при недоступном uwuwu MCP — канон
/// `AGENTS.md` держит её целиком; без пина удаление клаузы зелёно, а
/// сессия мимо префлайта спавна снова уходит диагностировать
/// внутренности (инстанс origa#975).
#[test]
fn mcp_unavailable_fail_fast_clause_is_present_in_agents_md_2519() {
    let canon = repo_file("AGENTS.md");
    assert_clauses(
        &canon,
        "AGENTS.md",
        &[
            "**MCP unavailable = infra blocker, fail fast (#2519, NFT-1)**",
            "Save the plan and any result as a local file in the task worktree, finish the turn stating the blocker, and let respawn/escalation handle it.",
            "Read-only fallbacks (e.g. `gh issue view`) are allowed; transactional writes are not.",
            "Forbidden: diagnosing the server's OAuth gate sources, credential tables or `opencode.db`, and hand-rolling an MCP client",
        ],
    );
}

/// #2749: носители методичек называют статусы контрактными метками из
/// `Status::names()` (`task_edit` разбирает имя только по ним; слово-
/// идентификатор варианта уходит в `Empty` и отказ канона). Идентификатор
/// добавляют не списком, а выводом из домена: каждый вариант `Status::ALL`,
/// чьё Debug-имя не равно `name()`, запрещён в `AGENTS.md`,
/// `TASK-TEMPLATE.md` и всех `agents/*.md` (перечисление каталога).
/// `Empty` в `ALL` нет — легитимная проза про Empty не задевается.
#[test]
fn status_variant_identifiers_are_absent_from_methodology_carriers_2749() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut carriers: Vec<(String, std::path::PathBuf)> = [
        ("AGENTS.md".to_string(), root.join("AGENTS.md")),
        (
            "TASK-TEMPLATE.md".to_string(),
            root.join("TASK-TEMPLATE.md"),
        ),
    ]
    .into_iter()
    .collect();
    let agents_dir = root.join("agents");
    let mut agent_files: Vec<_> = std::fs::read_dir(&agents_dir)
        .unwrap_or_else(|e| panic!("{} unreadable: {e}", agents_dir.display()))
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".md"))
        .collect();
    agent_files.sort();
    assert!(
        !agent_files.is_empty(),
        "каталог agents/ пуст: {}",
        agents_dir.display()
    );
    carriers.extend(
        agent_files
            .iter()
            .map(|name| (format!("agents/{name}"), agents_dir.join(name))),
    );
    for status in Status::ALL {
        let word = format!("{status:?}");
        if word == status.name() {
            continue;
        }
        for (label, path) in &carriers {
            let text =
                std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{label} unreadable: {e}"));
            assert!(
                !text.contains(&word),
                "{label}: слово `{word}` — идентификатор варианта, а не контрактная метка из names()"
            );
        }
    }
}

/// #2178: шаблон `/fast` в `opencode.json` — сначала person/search, креды
/// только из access-дока вики, дока нет — спросить владельца.
#[test]
fn fast_command_clauses_are_present_2178() {
    let config = repo_file("opencode.json");
    assert_clauses(
        &config,
        "opencode.json",
        &[
            "uwuwu_person_show and uwuwu_search",
            "come only from the project's access doc in the wiki",
            "If the wiki has no access doc, ask the owner",
        ],
    );
}
