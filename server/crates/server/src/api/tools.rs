//! Реестр MCP-инструментов: дескрипторы + диспетчер. Тонкие обёртки
//! юзкейсов (views) — никакой бизнес-логики в presentation.

use super::docs_export;
use super::session_compact::compact_export;
use super::text_input::{blob_key_given, resolve_text, text_source_error};
use super::verbatim_gate;
use base64::Engine as _;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_usecase::docs_delete::{
    guard as delete_guard, DeleteReceipt, DeleteRequest, DocsDeleteUseCase,
};
use uwuwu_usecase::{
    cron_journal, fm_guard, jst_stamp, sanitize_slug, slug_guard, BlobPlace, BlobUseCase, Clock,
    DocsGrepUseCase, DocsView, DocsWriteError, DocsWriteUseCase, DuplicateWorsening, ExpectedSha,
    GrepRequest, IdClass, PersonView, PostCheck, SectionWrite, TaskView, TaskWriteUseCase,
    TaskWriter, UsecaseError, WriteRequest,
};

pub struct ToolHub {
    pub tasks: Arc<TaskView>,
    pub docs: Arc<DocsView>,
    /// Точный литеральный поиск по содержимому вики (#2053, NFT-1).
    pub grep: Arc<DocsGrepUseCase>,
    pub person: Arc<PersonView>,
    pub writer: Arc<TaskWriteUseCase>,
    pub wiki: Arc<dyn uwuwu_usecase::WikiRepo>,
    /// Роутер «проект → executor»: session_export веером по исполнителям.
    pub sessions: Arc<uwuwu_usecase::SessionRouter>,
    pub search: Arc<uwuwu_usecase::SearchUseCase>,
    pub crons: Arc<uwuwu_usecase::CronUseCase>,
    /// Blob-канал (#1292): вложения к задачам/докам через приватный S3.
    pub blobs: Arc<BlobUseCase>,
    /// Нативные вложения (#2374): тот же бакет, метаданные в PostgreSQL,
    /// вечные серверные URL вместо presigned-подписей.
    pub attachments: Arc<uwuwu_usecase::AttachmentUseCase>,
    /// Хранилище секретов (#1892): redb на volume, бакет на проект.
    pub secrets: Arc<uwuwu_usecase::SecretsUseCase>,
    /// Реестр целей проекта (#1216): milestones hub, префикс [проект] в тайтле.
    pub goals: Arc<uwuwu_usecase::GoalsView>,
    /// Вопросы агентов роли задачи (#2007): адресация «строка × роль».
    pub questions: Arc<uwuwu_usecase::QuestionsUseCase>,
    /// Шлюз проб PR с кэшем (#2439): тот же инстанс, что у тика
    /// автомержа; `None` — хаб без PR-поверхности (тестовые сборки),
    /// `pr_status` тогда отказывает громко.
    pub prs: Option<Arc<uwuwu_usecase::CachedPrGateway>>,
    /// Карта «проект → repo» из `[[project]].repo` конфига (#2439):
    /// проекты без repo в карту не попадают, `pr_status` по ним
    /// отказывает громко с подсказкой fallback.
    pub project_repos: std::collections::HashMap<String, String>,
}

/// Дефолтный проект для инструментов без явного project — `[api] default_project` config.toml.
pub fn default_project() -> String {
    uwuwu_usecase::runtime_values::default_project()
}

/// Мутационные тулы: имена — семантический факт «тул мутирует носитель»
/// (в дескрипторах не кодируется). Новый мутационный тул — добавь имя
/// сюда; ключи гард возьмёт из дескриптора сам. Тул из списка без
/// дескриптора гардится громко (всё чужое) — дескриптор обязателен.
const MUTATION_TOOLS: &[&str] = &[
    "task_create",
    "task_edit",
    "task_claim",
    "task_comment",
    "task_close",
    "task_ask",
    "task_answer",
    "task_body",
    "task_body_section",
    "blob_put",
    "attachment_put",
    "attachment_confirm",
    "secret_put",
    "secret_confirm",
    "secret_delete",
    "docs_write",
    "docs_append",
    "docs_edit",
    "docs_insert_row",
    "docs_delete",
    "cron_create",
    "cron_edit",
    "cron_delete",
];

/// Ключи диспетчера: легальны на любом мутационном туле. Семантика
/// честная (ревью #1572 Low): диспетчер читает project на каждом вызове
/// (дефолт uwuwu, канон «проект — канал вызова»); на тулах без
/// маршрутизации доски ключ принимается и не влияет на поведение —
/// канон предписывает агентам передавать project всюду. В текст отказа
/// «the tool knows» не входят — рекламировать надо только ключи схемы.
const DISPATCHER_KEYS: &[&str] = &["project"];

/// Тулы, адресующие строку доски по номеру (#1812). Guard стоит в
/// диспетчере — единая точка для чтения и мутаций, включая task_comment,
/// чей хендлер не принимает project. blob_put сюда не входит: его number —
/// ключ ведра, а не адрес issue.
pub(crate) const NUMBER_ADDRESSED_TOOLS: &[&str] = &[
    "task_get",
    "task_edit",
    "task_claim",
    "task_comment",
    "task_close",
    "task_ask",
    "task_answer",
    "task_body",
    "task_body_section",
    "attachment_put",
    "pr_status",
];

/// Читающие тулы: явное дополнение MUTATION_TOOLS до каталога
/// (ревью #1572, Common). Пин catalog_partition_... держит разбиение
/// «мутационные ∪ читающие = каталог»: новый тул без записи в один из
/// списков валит тест — тихий пропуск гарда исключён.
/// Тест-носитель: в рантайме гард не нужен.
#[cfg(test)]
const READ_TOOLS: &[&str] = &[
    "task_list",
    "task_get",
    "docs_ls",
    "docs_read",
    "docs_grep",
    "docs_export_fences",
    "person_show",
    "role_prompt",
    "goal_list",
    "projects",
    "cron_list",
    "cron_get",
    "search",
    "session_export",
    "blob_get",
    "attachment_get",
    "secret_get",
    "secret_list",
    "pr_status",
];

/// Legacy-ключи: читаются хендлерами, в схему не рекламируются —
/// осознанное решение #1232 («legacy-ключ не рекламится (но читается)»,
/// пин descriptors_expose_automerge). Единственное исключение из
/// дескриптор-вывода, перечислено явно: (тул, ключ).
const LEGACY_KEYS: &[(&str, &str)] = &[("task_create", "autodone")];

/// Выведенные ключи мутаций (#2163): не «неизвестны», а заменены — отказ
/// обязан назвать замену, иначе живая сессия, заспавненная до деплоя,
/// получает общий «unknown argument» без рецепта (прецедент #1619).
/// (тул, ключ, рецепт замены).
const RETIRED_KEYS: &[(&str, &str, &str)] = &[
    (
        "task_create",
        "fact_track",
        "depth: \"fast\" (no Design, no tester) or depth: \"lite\"/\"full\"",
    ),
    (
        "task_edit",
        "fact_track",
        "depth: \"fast\" (no Design, no tester) or depth: \"lite\"/\"full\"",
    ),
];

/// Разрешённые ключи мутационного тула: legal — что принимает хендлер
/// (inputSchema дескриптора + LEGACY_KEYS), advertised — что отказ
/// рекламирует в «the tool knows» (только схема: legacy-ключи и
/// диспетчерский project легальны молча — пин решения #1232 «legacy-ключ
/// не рекламится (но читается)», ревью #1572 дельта-раунд 3). Some(пусто)
/// — тул из списка без дескриптора: гардится громко; None — не
/// мутационный (читающий: принадлежность проверена пином
/// catalog_partition_mutation_or_read_is_total — каждый тул каталога
/// заявлен ровно в одном списке).
fn mutation_keys(name: &str) -> Option<(Vec<String>, Vec<String>)> {
    if !MUTATION_TOOLS.contains(&name) {
        return None;
    }
    let list = tool_descriptors();
    let props = list
        .as_array()?
        .iter()
        .find(|t| t["name"].as_str() == Some(name))
        .map(|t| &t["inputSchema"]["properties"]);
    let Some(props) = props else {
        return Some((Vec::new(), Vec::new()));
    };
    let schema: Vec<String> = props
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let mut legal = schema.clone();
    for (tool, key) in LEGACY_KEYS {
        if *tool == name {
            legal.push((*key).to_string());
        }
    }
    Some((legal, schema))
}

/// Гард чужих ключей мутационной поверхности (#1572, сценарий 2): вызов
/// с ключами вне схемы — громкий отказ до мутации; носитель не трогается,
/// контент не передан. Отказ вместо тихого strip (ADR-065: «стрип
/// маскировал бы ошибку навсегда»); история деградации — вторым
/// предложением (ревью #1572 Low: прошедшее время читалось как «прошло»).
fn refuse_unknown_args(name: &str, args: &Value) -> Result<(), String> {
    let Some((legal, advertised)) = mutation_keys(name) else {
        return Ok(());
    };
    let mut unknown: Vec<&str> = Vec::new();
    if let Some(map) = args.as_object() {
        for key in map.keys() {
            if DISPATCHER_KEYS.contains(&key.as_str()) || legal.iter().any(|a| a == key) {
                continue;
            }
            if let Some((_, _, recipe)) = RETIRED_KEYS
                .iter()
                .find(|(tool, key_name, _)| *tool == name && *key_name == key.as_str())
            {
                return Err(format!(
                    "argument «{key}» is retired for {name} (#2163): use {recipe} — the write is REFUSED, the carrier is untouched"
                ));
            }
            unknown.push(key.as_str());
        }
    }
    if unknown.is_empty() {
        return Ok(());
    }
    Err(format!(
        "unknown argument(s) {} for {name} — the write is REFUSED, the carrier is untouched \
         (no content was passed); the tool knows: {} — re-send with the schema keys (unknown \
         keys used to be silently ignored and degraded the call to a partial write, \
         bug #1572)",
        unknown.join(", "),
        advertised.join(", ")
    ))
}

impl ToolHub {
    pub fn descriptors(&self) -> Value {
        tool_descriptors()
    }
}

/// Реестр инструментов MCP (сверка канона: «чего нет в списке — того нет»).
pub fn tool_descriptors() -> Value {
    json!([
        tool(
            "task_list",
            "Returns a JSON array: rows with number, status, priority, type, \
             title, body_first_edit_at; empty cells are null; OPEN rows only \
             by default — Done and Deleted are excluded; pass \
             include_closed=true for the full history list. \
             body_first_edit_at (#2637): RFC3339 UTC stamp of the earliest \
             recorded body revision («(earliest recorded)» of task_get \
             history:true — row creation counts as the first revision), or \
             null when the row has no recorded body revisions at all. \
             Filter/aggregate further in script — \
             the full list may exceed the model-facing output window",
            object(json!({
                "project": string("project name; default uwuwu"),
                "include_closed": json!({"type":"boolean","description":"include closed rows (Done/Deleted) too; default false — open rows only"})
            }))
        ),
        tool(
            "task_get",
            "Returns a string: markdown task card — title line, fm fields \
             (incl. body_bytes), issue body, latest comments (shown/total \
             declared). It is not an object: do not use Object.keys or \
             JSON.stringify on the card; cut the body after the body_bytes \
             line and before the comments marker. A number addresses an \
             issue only in the hub repo: a board row from another repo with \
             the same number makes the call REFUSED as ambiguous, with or \
             without an explicit project. Comments window (#2331): \
             comments_offset skips that many newest comments and \
             comments_limit caps the shown window — the next window \
             reaches older comments (with database_id) without \
             duplicates and without leaving MCP; without the new \
             arguments the card is unchanged. With history: true an extra \
             «--- body history ---» block is appended after the comments tail \
             (slicing of the body is unchanged): shown X of Y header plus \
             per-edit UTC time, editor login and a line-by-line diff between \
             successive body images",
            object(json!({ "number": integer("task number (row-id)"),
                         "project": string("project; default uwuwu"),
                         "history": json!({"type":"boolean","description":"true — append the body-edit history block (#2270); default false"}),
                         "after": string("RFC3339 editedAt boundary, exclusive (strictly later edits); only with history: true; empty — whole history"),
                         "limit": json!({"type":"integer","description":"max shown edits, newest window; default 20, range 1..=50 (outside — refused)"}),
                         "comments_offset": json!({"type":"integer","description":"comments window (#2331): skip that many newest comments before the shown window; default 0, >= 0 (outside — refused)"}),
                         "comments_limit": json!({"type":"integer","description":"comments window (#2331): max shown comments; default card_comments from config, range 1..=50; offset+limit <= 500 (outside — refused loudly, the feed is never silently truncated)"}),
                         "comments_channel": string(&format!("comments channel filter (#2399): {}; offset/limit count within the channel; absent — whole feed", uwuwu_usecase::channel_enum_list())) }))
        ),
        tool(
            "docs_ls",
            "Returns a string: newline-joined slugs. List wiki .md docs under \
             prefix (slugs without docs/ and .md); on file/dir collision the row \
             reads «X (ambiguous: file … + folder …)» — slug for docs_read up to \
             « (ambiguous»",
            object(json!({ "path": string("prefix: project/folder; empty — whole wiki") }))
        ),
        tool(
            "docs_read",
            "Returns a string: doc markdown by slug (without docs/ and .md)",
            object(json!({ "slug": string("slug: Projects/uwuwu/README, Experience/...") }))
        ),
        tool(
            "docs_export_fences",
            "Returns a string: receipt with the source doc_hash and one line per \
             file (name, bytes, hash); not the doc. Writes every fenced block of \
             the wiki doc whose info string starts with `lang` into `dir` on disk, \
             byte for byte from the server's read — the model never retypes the \
             fence body (NFT-1). File name: the first identifier of the fence body \
             (a line starting `specification {` gives specification.c4); on a repeat — \
             <identifier>-<n>.<lang> (model, model-2), when absent — fence-<n>.<lang>. \
             An existing file is overwritten; a refusal mid-way names the files \
             already written and left on disk. \
             `dir` is an absolute path of two or more components, created when \
             missing. Zero fences is not an error: the receipt says so and writes nothing",
            object(json!({
                "slug": string("doc slug (without docs/ and .md); sanitized like docs_read"),
                "lang": string("fence language: first token of the info string, case-insensitive (c4, toml, rust)"),
                "dir": string("absolute target directory for the files (created when missing)")
            }))
        ),
        tool(
            "docs_grep",
            "Returns a string: tab-separated lines with a summary header; not an object. \
             Exact literal substring search across all wiki docs (case-sensitive, no regex): \
             the header carries the 40-hex snapshot fingerprint, exact match count, line count, shown, \
             truncated, docs_seen and optional ws_normalized; each following line is \
             slug<TAB>line<TAB>column<TAB>fragment. Column is a Unicode-scalar offset, not bytes; \
             line numbers start at 1; the fragment window is 160 scalars on each side of the \
             needle. The needle must be a single line: a newline or carriage return is refused. \
             Counts are exact even when output is capped at top hits (default 50, max 200); with \
             truncated: yes, shown is the first top hits in slug order, not a \
             sample. \
             docs_seen is the number of docs named by path: 0 means the prefix matched no doc \
             (check for a typo), while matches: 0 with docs_seen > 0 is an honest absence. \
             Tabs/newlines in slugs and fragments become <WS> and add ws_normalized to the \
             header. An empty archive or a broken/capped read is a loud refusal, never a false \
             empty result. One snapshot of the wiki store is read per call",
            object(json!({
                "pattern": string("literal substring (case-sensitive; regex is not supported)"),
                "path": string("optional slug prefix, e.g. Projects/uwuwu; empty — whole wiki"),
                "top": json!({"type":"integer","description":"max shown occurrences; default 50, max 200"})
            }))
        ),
        tool(
            "person_show",
            "Returns a string: owner persona markdown (language/style/grains) — \
             agents read it at the start of work",
            object(json!({}))
        ),
        tool(
            "role_prompt",
            "Returns a string: role definition markdown, verbatim — the system prompt a \
             factory agent of that role is loaded with; unknown role is a refusal listing \
             available roles",
            object(json!({ "role": string("role name, e.g. analyst") }))
        ),
        tool(
            "goal_list",
            "Returns a string: markdown list of open hub-repo milestones \
             (the title prefixed with [project]). Project long-term goal registry: \
             read before working on a task; work against an open goal is flagged to \
             the owner",
            object(json!({ "project": string("project name; default uwuwu") }))
        ),
        tool(
            "projects",
            "Returns a string: newline-joined names of pipeline projects \
             (boards in the server config)",
            object(json!({}))
        ),
        tool(
            "task_create",
            "Returns a JSON object: {number, status, project, url, kind, text} \
             — number is the row id field, no regex over text; text carries \
             the human receipt «task #N created …» and task_get verifies the row. \
             In Code Mode the result is an object: a bare `return r` prints \
             `[object Object]` — that is NOT a failed call and the row IS created; \
             never retry task_create after it (the retry birthed duplicates, #3089). \
             Read it as `return JSON.stringify(r)` or `r.number` (the MCP JSON \
             envelope). An existing title is refused with the number of the row \
             that holds it (ADR-009). Create a task on the project board (Analys by default; draft — a Draft \
             row outside the pipeline until the owner promotes it; title unique; \
             direct — straight to In Progress; an owner order «here and now»/«сделай \
             сейчас» is a direct task — set direct, unsure → ask before create: a \
             direct order born without the flag silently runs the full pipeline. \
             An attachment claim in the body without an http(s) URL next to it is \
             refused: attachment_put → put its eternal URL in the body (blob_put → \
             GET-check remains the legacy fallback), or say \
             «снимок не сохранён». Exactly one of body/body_blob: both are refused. \
             For a large body, body_blob names a blob_put object with the UTF-8 \
             markdown — the server reads it; an empty or whitespace-only blob \
             object is refused and no row is created)",
            object(json!({
                "title": string("title (unique on the board)"),
                "project": string("project; default uwuwu"),
                "body": string("markdown body (problem statement); a copied task_get header and comments tail are stripped; legacy composed input — split into statement/result by section; exactly one of body/body_blob"),
                "body_blob": string("blob key holding the full body as UTF-8 bytes (uploaded via blob_put; the server reads it — no manual escaping); exactly one of body/body_blob; an empty or whitespace-only blob object is refused before the row is created"),
                "statement": string("explicit statement field (#2373): wins over the body split; omit to split body"),
                "result": string("explicit result field (#2373): wins over the body split; omit to split body"),
                "type": string(&type_enum_list()),
                "priority": string("high|medium|low; default medium"),
                "complexity": string("regular|high|low; default regular; shifts the model tier by 0/+1/-1"),
                "automerge": json!({"type":"boolean","description":"automerge: merge the PR on entering Review, the row stays in Review; default true (direct — false)"}),
                "direct": json!({"type":"boolean","description":"direct task (#1357): row goes straight to In Progress, the agent finalizes to Review itself bypassing factory stages. Set true when the owner's order is «here and now»/«сделай сейчас» — execution outside the full pipeline; unsure whether the order is direct → ask the owner BEFORE create: with the default false a direct order silently lands in Analys and runs the full pipeline. Only on the owner's direct order — verbatim quote of the order in the body; default false"}),
                "depth": string("full|lite|fast (Полный|Упрощённый|Быстрый): pipeline depth (#2163). full — Design + dev + testing; lite — Design + dev, no testing; fast — dev only (In Progress → Result review → Review, no Design). Empty — the Depth cell is left untouched (reads as full). A non-full depth is mutually exclusive with direct and draft"),
                "draft": json!({"type":"boolean","description":"agent draft (#1922): row is created in Draft outside the pipeline — no session, no analyst wave, no watchdog, no CUP slot. The owner promotes it to Analys on task_edit (or parks it in Wait). Closing/deleting a draft keeps the existing contours (task_close or the Draft → Deleted edge) — no owner-word gate. Mutually exclusive with direct and a non-full depth; default false"})
            }))
        ),
        tool(
            "task_edit",
            "Returns a string: receipt with the task number and the status \
             confirmed on the carrier (or just «updated» for cell-only edits); \
             no field list — verify cells with task_get. Edit task cells: \
             status/branch/PR/priority/title/type/complexity/automerge/depth/direct",
            object(json!({
                "number": integer("task number"),
                "project": string("project; default uwuwu"),
                "status": string("transition matrix #2608 — canon status: Draft/Analys/Todo/Design/Plan review/In Progress/Result review/Testing/Testing review/Review/Needs attention/Wait"),
                "branch": string("branch name"),
                "pr": string("PR URL"),
                "priority": string("high|medium|low"),
                "complexity": string("regular|high|low; empty — leave untouched"),
                "title": string("new title"),
                "type": string(&(type_enum_list() + "; empty — leave untouched")),
                "automerge": json!({"type":"boolean","description":"automerge on/off (back-tagging old rows)"}),
                "depth": string("full|lite|fast: pipeline depth on an existing row (#2163, replaces fact_track): switch full/lite/fast in one edit, no recreation, number/body/thread stay. Refused: a non-full value on a Draft row, on a row with Direct on, and inside Testing/Testing review; fast on a row in Design/Plan review (move it in one call with status: \"In Progress\"). In a combined depth+status edit both the pair and the transition are checked against the NEW values (patch value wins over the carrier)"),
                "direct": json!({"type":"boolean","description":"direct on/off on an existing row: switch the direct pipe without recreating the row — number/body/thread stay. Refused on a Draft row and on a row whose depth is not full (classes are mutually exclusive). In a combined flag+status edit the transition is checked against the NEW flag (patch value wins over the carrier)"}),
                "owner_answer": string("verbatim owner reply; required when clearing Needs attention to the source stage and when promoting a Draft row into the pipeline (Analys/Todo/In Progress); fix the reply in the body. When the transition actually uses owner_answer, the server itself posts the reply verbatim as the owner's comment in the user channel (stamped owner_answer, #2733; echo-suppressed for the caller, restart included) — do not post your own copy; if the receipt reports NOT relayed, post the owner word yourself. Ignored with a note when no owner word is needed (not relayed — if the owner word is not in the feed yet, record it yourself); a relay failure warns in the receipt without rolling the transition back. Factory-client calls carrying owner_answer MUST pass a valid `session` in the same call (#2789): without it the edit is refused before writing; external clients relay under their transport identity and ignore this argument."),
                "session": string("your session id (ses_…): required when a factory-client call carries owner_answer (#2789) — the relayed owner comment is marked as your session's own echo; from the shell `echo $OPENCODE_SESSION_ID`. Ignored without owner_answer; external clients relay under their transport identity, this argument is not read for them"),
                "verdict": string("reviewer's structured verdict on the status transition (#1837): approve | request_changes; requires status in the same call — one call = transition + verdict; approve resets the round streak, request_changes and verdict-less transitions count into the round cap")
            }))
        ),
        tool(
            "task_claim",
            "Returns a string: receipt naming the claimed dev slot. Claim your \
             session into the dev slot (the factory will not spawn a duplicate)",
            object(json!({
                "number": integer("task number"),
                "session": string("your session id (ses_…)")
            }))
        ),
        tool(
            "task_comment",
            "Returns a string: receipt with the task number, byte count, \
             comment_id (database_id for reply_to) and the comment URL; \
             not the posted comment object. Comment on a task \
             (question/report to the owner; wakes agents). Structure is \
             mandatory beyond a few lines: paragraphs separated by a blank \
             line, enumerations as a markdown list, a question to the \
             owner as numbered items with options — never post a wall of \
             text as one paragraph. Short text — \
             inline via text. Large text (a report of tens of KB) — via text_blob: upload the \
             file to the blob channel with blob_put (omit data_base64 for the presigned PUT, \
             then send the bytes from the shell with curl -X PUT -H 'Content-Type: <receipt \
             content-type>' --data-binary @file '<put_url>') and pass the receipt key; the \
             server reads the object as UTF-8 and posts it verbatim — no JSON/JS escaping \
             in the agent session. Exactly one of text/text_blob: both or neither is refused. \
             A missing object, non-UTF-8 bytes, an empty/whitespace-only object or an oversized \
             object is refused without posting. An attachment claim without an http(s) URL \
             next to it is refused as well: attachment_put → eternal URL near the claim \
             (blob_put → GET-check remains the legacy fallback), or \
             «снимок не сохранён»",
            object(json!({
                "number": integer("task number"),
                "text": string("comment text (inline; for large reports use text_blob)"),
                "text_blob": string("blob key holding the comment text as UTF-8 bytes \
                                     (uploaded via blob_put; the server reads it — no manual \
                                     escaping)"),
                "reply_to": string("quote anchor for thread reply (optional): a numeric database_id from a comment receipt or task_get card resolves server-side to that comment's quote; a non-numeric value is quoted literally; an unknown numeric id is refused"),
                "channel": string(&format!("comment channel (#2399): {}; verdicts go to your stage pair channel, owner questions to user; default — reply target's channel, else your session slot's pair channel, else user; system is refused", uwuwu_usecase::channel_enum_list())),
                "session": string("your session id (ses_…): resolves the default channel from your slot role on this task and stamps your role as the comment author (slot, wave master role or dreamer, #2605); required for factory OAuth clients (#2682): a direct post from a factory client without a valid ses_… session is refused before writing (resolvability is not checked)")
            }))
        ),
        tool(
            "task_ask",
            "Returns a string: receipt with the question id (q-<n>) and the resolved \
             addressee — «target ses_… (live); delivery on a live tick; rounds left k» \
             or «no session on #N» (then answer it yourself with a fresh read). Ask a \
             ROLE of THIS task a factual question the report/code cannot answer: the \
             question is posted as a comment addressed to that role and delivered into \
             the role's session by the pipeline; the answer arrives as a wakeup. Roles: \
             author | plan-reviewer | code-reviewer | tester | test-reviewer. Decisions \
             (product/scope) are not questions for a role — they go to the owner via \
             Needs attention. Cap: the `questions_round_cap` key of the server config per (row × \
             role) per stage round (committed: 3). \
             Your session id is required: in Code Mode process.env is unavailable — \
             take it from the shell `echo $OPENCODE_SESSION_ID`",
            object(json!({
                "number": integer("task number"),
                "project": string("project; default uwuwu"),
                "role": string("addressed role: author | plan-reviewer | code-reviewer | tester | test-reviewer"),
                "text": string("question text (inline; large — text_blob)"),
                "text_blob": string("blob key holding the question text as UTF-8 bytes"),
                "session": string("your session id (ses_…): from the shell `echo $OPENCODE_SESSION_ID`")
            }))
        ),
        tool(
            "task_answer",
            "Returns a string: receipt «answer to q-<n> on #N posted …». Answer a \
             question from the task feed: by=\"role\" (default) is accepted only from \
             the addressed role session; by=\"fresh-read\" only from the asker who found \
             the fact itself (then no wakeup is sent — the question is closed). The \
             answer is posted as a comment quoting the question and returned to the \
             asker as a wakeup",
            object(json!({
                "number": integer("task number"),
                "project": string("project; default uwuwu"),
                "qid": string("question id q-<n> from the task feed"),
                "text": string("answer text (inline; large — text_blob)"),
                "text_blob": string("blob key holding the answer text as UTF-8 bytes"),
                "session": string("your session id (ses_…): from the shell `echo $OPENCODE_SESSION_ID`"),
                "by": string("role (default) | fresh-read — who closes the question")
            }))
        ),
        tool(
            "task_close",
            "Returns a string: receipt with the task number. Close the task \
             (Done; reason not_planned for rejections)",
            object(json!({
                "number": integer("task number"),
                "not_planned": json!({"type":"boolean","description":"true — rejected/duplicate, false — done"})
            }))
        ),
        tool(
            "docs_append",
            "Returns a string: receipt with the slug, the resulting line \
             count and the fm branch; not the doc. Append a block to the end of an \
             EXISTING wiki doc (experience articles, doc appendices; versioned append). \
             The `line` value may be a multiline block: it is written verbatim, \
             inner newlines (including fence contents) are kept as passed, and the \
             blank-line separator acts only at the junction with the previous doc \
             line (a leading ATX heading is separated by one blank line, the rest \
             stays adjacent). One trailing newline is always added after the \
             block: a block ending with a newline leaves a trailing blank line. \
             An empty or whitespace-only block is refused append-empty without \
             writing. The fm `lastmod` is refreshed at append when the header is \
             readable; without fm the header is not invented, and an unreadable \
             fm block is reported without blocking the block. Never creates a \
             file: a missing doc is refused append-nonexistent with suffix \
             candidates and possibly-migrated candidates, plus the docs_write hint. \
             Verbatim-form gate (NFT-1, uwuwu#3145): the block is refused \
             verbatim-form when «дословно» stands next to a comment source \
             («комментарий», «коммент», «по записи») outside code — a record from a \
             task body or comment carries «по записи» with its address; text about \
             the rule itself passes with confirm_verbatim: true and the receipt names it",
            object(json!({
                "slug": string("doc slug (without docs/ and .md); sanitized like docs_read"),
                "line": string("the block to append (markdown; may be multiline — \
                               inner newlines kept verbatim)"),
                "line_blob": string("blob key holding the block as UTF-8 bytes (uploaded via \
                                     blob_put; the server reads it — no manual escaping). \
                                     Exactly one of line/line_blob; an empty or \
                                     whitespace-only blob object is refused before the write"),
                "confirm_verbatim": confirm_verbatim_prop(),
                "message": string("revision message; default append")
            }))
        ),
        tool(
            "docs_write",
            "Returns a string: receipt with the fm verdict and any degradation \
             note; not the doc. Write doc by slug (full replace); fm header survives: \
             carried over with fresh lastmod, canonical one created when absent, fm in \
             the payload kept verbatim. Slug is sanitized like docs_read. New docs are \
             refused (nothing written) when outside the wiki root (root-prefix: \
             Experience, Projects, cron, person), under a live file that is not a \
             folder (parent-collision), or colliding with a live doc by path suffix \
             (suffix-collision) — each refusal names the branch and candidates. When \
             the tree read fails, collision checks are skipped; the receipt names the \
             degradation and the server logs a warning. \
             Verbatim-form gate (NFT-1, uwuwu#3145): the content is refused \
             verbatim-form when «дословно» stands next to a comment source \
             («комментарий», «коммент», «по записи») outside code — a record from a \
             task body or comment carries «по записи» with its address; text about \
             the rule itself passes with confirm_verbatim: true and the receipt names it. \
             base_hash is REQUIRED (uwuwu#3149, owner's word 27.12.2026): the doc_hash40 \
             (first 40 hex of sha256) of the snapshot you built this write from — a mismatch \
             refuses without a write and names the current doc_hash; empty string expects \
             an absent doc (creation). The receipt names doc_hash before→after",
            object(json!({
                "slug": string("doc slug (without docs/ and .md); sanitized like docs_read"),
                "content": string("full markdown"),
                "base_hash": string("required: doc_hash40 of the snapshot this write is built from \
                                      (first 40 hex of sha256 of the read content); empty string expects an absent doc"),
                "content_blob": string("blob key holding the full doc as UTF-8 bytes (uploaded \
                                       via blob_put; the server reads it — no manual escaping). \
                                       Exactly one of content/content_blob; an empty or \
                                       whitespace-only blob object is refused before the write"),
                "confirm_verbatim": confirm_verbatim_prop(),
                "message": string("revision message; default write")
            }))
        ),
        tool(
            "docs_edit",
            "Returns a string: receipt with slug, replacement count, bytes and lines \
             before→after and doc_hash before→after; not the doc. Point edit of an \
             EXISTING wiki doc by literal fragment: the server reads the snapshot \
             itself and writes through the checked path — a snapshot race is a loud \
             refusal without a write. `old` not found — refused with the current \
             doc_hash; more than one occurrence without replace_all — refused with \
             the count and line numbers; old == new — refused as no-op. Empty `new` \
             deletes the fragment deliberately. The fm `lastmod` is refreshed at \
             edit when the header is readable; without fm the header is not \
             invented, and an unreadable fm block is reported without blocking \
             the edit. Verbatim-form gate (NFT-1, uwuwu#3145): the written text is \
             refused verbatim-form when «дословно» stands next to a comment source \
             («комментарий», «коммент», «по записи») outside code — a record from a \
             task body or comment carries «по записи» with its address; text about \
             the rule itself passes with confirm_verbatim: true and the receipt names it. \
             Slug is sanitized like docs_read; \
             a missing doc is refused with suffix and possibly-migrated candidates",
            object(json!({
                "slug": string("doc slug (without docs/ and .md); sanitized like docs_read"),
                "old": string("literal fragment to replace (non-empty; a part of the doc, not the whole doc contract)"),
                "new": string("replacement fragment; required argument, empty string deletes the fragment deliberately"),
                "new_blob": string("blob key holding the replacement fragment as UTF-8 bytes \
                                   (uploaded via blob_put; the server reads it — no manual \
                                   escaping). Exactly one of new/new_blob; an empty or \
                                   whitespace-only blob object is refused before the write"),
                "confirm_verbatim": confirm_verbatim_prop(),
                "replace_all": json!({"type":"boolean","description":"true — replace every occurrence; default false (a multiple anchor without it is refused with line numbers)"}),
                "message": string("revision message; default edit")
            }))
        ),
        tool(
            "docs_insert_row",
            "Returns a string: receipt with the issued global ID, anchor line, \
             bytes and lines before→after and doc_hash before→after; not the doc. \
             Atomic insert of a table row into an EXISTING wiki doc with a \
             server-issued global ID (#2614): in one transaction under the doc \
             row lock the server reads the fresh doc, takes max over the first \
             cells of the given class (US|UC|NFT) and inserts your row template \
             right after the anchor line — parallel transfers get different IDs \
             with no renumbering. The template carries exactly one {id} \
             placeholder inside the first cell; a literal number is refused \
             (id-placeholder) — the caller never picks the number. Anchor must \
             occur exactly once (anchor-not-found carries the current doc_hash, \
             anchor-multi the line numbers). The staff path: anchor = the \
             actual last row of the class, re-read right before the call, so \
             rows stay in order; two concurrent calls after the same anchor \
             get sequential IDs, physical order may invert. Generic writes \
             (docs_write/docs_edit/docs_append) refuse a write that worsens a \
             duplicated global ID (duplicate-id). Slug is sanitized like \
             docs_read",
            object(json!({
                "slug": string("doc slug (without docs/ and .md); sanitized like docs_read"),
                "anchor": string("literal fragment occurring exactly once; the row is inserted after the line containing its end"),
                "id_class": string("US | UC | NFT — class of the global ID to issue next"),
                "row": string("single-line table-row template with exactly one {id} placeholder in the first cell, e.g. | {id} | text | source |"),
                "message": string("revision message; default insert-row: <slug>")
            }))
        ),
        tool(
            "docs_delete",
            "Returns a string: receipt with the branch, backup key and post-check; \
             not the doc. Delete a wiki doc by full slug. A verbatim backup is stored \
             in the private blob bucket BEFORE the versioned delete; the receipt names the \
             branch (deleted, absent, refused), the backup key and the post-check. \
             Refuses slugs outside the wiki roots; a longer suffix twin is reported as \
             information, not a refusal. When the live read fails, the delete is refused \
             before mutation: the error names the degradation; the snapshot is checked \
             against the current version",
            object(json!({
                "slug": string("doc slug (without docs/ and .md); sanitized like docs_read"),
                "message": string("revision message; default delete")
            }))
        ),
        tool(
            "cron_list",
            "Returns a string: Cron inventory (masters under [pipeline] cron_dir: schedule + machine accounting — last fire, fail counter, last fail/last miss with reason and JST stamp)",
            object(json!({
                "project": string("filter by project (master fm project); without it — all crons")
            }))
        ),
        tool(
            "cron_create",
            "Returns a string: receipt with the created cron master slug.              Creates a factory cron master (cron/<name>/README: schedule + project + agent + body prompt)              with the same validation and roundtrip as the UI (#3254).              Refused before any write: invalid schedule/name, fm newline, name already taken",
            object(json!({
                "name": string("cron name: one slug segment, no slash (e.g. night-audit-origa)"),
                "schedule": string("schedule text: cron expr `m h dom mon dow`, interval `5m|2h|1d`, daily `HH:MM` or once `HH:MM DD.MM` (JST)"),
                "project": string("fm project: [[project]] name the run routes to (executor + checkout)"),
                "title": string("optional title; omitted = the name"),
                "agent": string("optional run agent: pipeline role name or `default`; omitted = developer"),
                "body": string("run prompt body (the master instruction); exactly one of body/body_blob"),
                "body_blob": string("blob key holding the body (blob_put) instead of inline body")
            }))
        ),
        tool(
            "cron_edit",
            "Returns a string: receipt with the updated cron master slug.              Patch semantics (#3254): omitted fields keep the current master values              (including absent agent/title fm lines); the merged master is roundtrip-verified,              a failed verify rolls the old master back. Refused: unknown cron, invalid schedule, fm newline",
            object(json!({
                "name": string("cron name to edit"),
                "schedule": string("optional new schedule text (same grammar as cron_create)"),
                "project": string("optional new fm project"),
                "title": string("optional new title"),
                "agent": string("optional new run agent (pipeline role name or `default`)"),
                "body": string("optional new run prompt body; exactly one of body/body_blob; omitted = keep"),
                "body_blob": string("blob key holding the new body instead of inline body")
            }))
        ),
        tool(
            "cron_delete",
            "Returns a string: receipt with the deleted cron master slug.              Deletes the master doc cron/<name>/README (#3254); an unknown name is refused loud",
            object(json!({
                "name": string("cron name to delete")
            }))
        ),
        tool(
            "cron_get",
            "Returns a string: one cron master in full — name, title, project, agent, schedule,              slug, machine accounting (last fire, fails, last fail/miss) and the run prompt body              verbatim (#3254). Unknown name is refused loud",
            object(json!({
                "name": string("cron name to read")
            }))
        ),
        tool(
            "search",
            "Returns a string: sections [fulltext] and [semantic] joined by \
             newlines, not {items}. Hybrid wiki search: full-text + semantic (if \
             the index is alive)",
            object(json!({
                "query": string("search query (AND tokens + vector)"),
                "top": json!({"type":"integer","description":"hits per section; default 5"})
            }))
        ),
        tool(
            "session_export",
            "Returns a JSON object: {info, messages} — no data envelope, do not \
             look for a .data field. Export an opencode \
             session (content for the dreamer/audit); current secret values \
             are replaced with <redacted> before delivery (#1892). If every \
             executor answers not-found and the session is known to a task \
             (task_sessions journal), returns instead a verdict object \
             {verdict: \"session_gone\", session, requested, task, slot, \
             claimed_at, cleared_at, snapshot: null, executors_404} (#2496) \
             — the session is gone, no dump snapshot exists; cleared_at is \
             the slot-clear fact, NOT the deletion time. An id unknown to \
             every task keeps the loud not-found refusal. Any other error \
             text (executor transport, empty listing page, prefix scan \
             incomplete) means the session may be alive and a transport, a \
             listing page or an executor failed (#3019): it is NOT \
             session_gone — retry the call, do not probe executors by hand",
            object(json!({
                "session": string("session id (ses_…) or unique prefix (ses_ + at least 8 chars after ses_): an ambiguous prefix is refused with the candidate id list"),
                "compact": json!({"type":"boolean","description":"true — compact projection (#2270): reasoning parts dropped, tool outputs (state.output and state.content[] text) and long tool-argument strings truncated at 2000 chars with a [truncated: showing 2000 of <N> chars] marker; file and inline-image bodies (data: URLs) replaced by an [omitted in compact: <mime> <name>, <bytes> bytes] marker; info, roles, user/assistant texts and tool names preserved. Default false — the full dump verbatim"})
            }))
        ),
        tool(
            "task_body",
            "Returns a string: receipt with body_hash and byte count; not the \
             new body — verify with task_get. Full replacement of the task body \
             (fm is not written into the body — fields are \
             native; a copied task_get header and comments tail are stripped on write; a card \
             copied into the body middle is refused — put quotes in a code fence; edit large \
             bodies sectionally via task_body_section). Write, not read: without body \
             or body_blob — loud refusal; explicit empty string clears the body. \
             A radical shrink (new body under 70% of the current one) refuses — \
             deliberate shrink repeats with confirm: true. A body that drops \
             requirement record IDs present in the current one (US-n/UC-n/NFT-n) \
             refuses listing them (#3112) — carry the records table over, or \
             confirm: true once the records are in the Design Spec. For a large \
             body, body_blob names a blob_put object with the UTF-8 markdown: the server reads \
             it, so the agent never escapes a large literal (same channel as task_comment's \
             text_blob). Exactly one of body/body_blob: both are refused. An empty or \
             whitespace-only blob object is refused — it must never clear the body (only an \
             explicit body: \"\" clears deliberately). An attachment claim without an http(s) URL next to it is \
             refused: attachment_put → eternal URL in the body (blob_put → GET-check \
             remains the legacy fallback), or «снимок не сохранён»",
            object(json!({
                "number": integer("task number"),
                "project": string("project; default uwuwu"),
                "body": string("full markdown body (no fm); a copied task_get header and \
                              comments tail are stripped on write; a card inside the body is \
                              refused (wrap quotes in a code fence); ABSENT parameter is a loud \
                              refusal (read via task_get); empty or whitespace-only string — \
                              clear deliberately; fm/task_get-header-only input or a comments \
                              tail without body is refused (no effective content)"),
                "body_blob": string("blob key holding the full body as UTF-8 bytes (uploaded \
                                    via blob_put; the server reads it — no manual escaping)"),
                "confirm": json!({"type":"boolean","description":"true — deliberately \
                                  re-run a write refused by the shrink guard"})
            }))
        ),
        tool(
            "task_body_section",
            "Returns a string: section receipt with body_hash and byte count; \
             not the new section — verify with task_get. Sectional edit of the task \
             body: a section delta instead of the full body \
             (large bodies — this path only; large section content via content_blob \
             — a blob_put key, same channel as task_body's body_blob); freshness — base_hash; radical shrink (a third \
             of the carrier or a big section cut) refuses — deliberate shrink repeats with \
             confirm: true; dropping requirement record IDs (US-n/UC-n/NFT-n) present in the \
             body refuses listing them (#3112) — carry them over or confirm: true; a card copied into the content is refused — wrap \
             quotes in a code fence",
            object(json!({
                "number": integer("task number"),
                "project": string("project; default uwuwu"),
                "section": string("section heading; ATX prefix pins the level \
                                  («### X» — h3), bare/«## X» — default h2"),
                "content": string("new section content without the heading; a leading copy \
                                  of that same heading (a block copied from task_get) is \
                                  stripped before the write and named in the receipt, but \
                                  content consisting only of that copy is refused — no silent \
                                  clearing; a leading heading with the section name at a \
                                  different level is refused as a rename — renaming goes \
                                  through a full task_body; code fences must be paired — an \
                                  unclosed ``` makes headings below unaddressable by \
                                  task_body_section and is refused before writing; an ATX \
                                  heading at the section level or above (level ≤ the pin) \
                                  outside a code fence is refused with the heading line and a \
                                  fix: cut the slice before the nearest such heading, edit the \
                                  neighbouring section in a separate call or replace the whole \
                                  body; subheadings below the pin, including in the leading \
                                  position, and headings inside code fences stay legal; a \
                                  copied task_get comments tail is stripped after the body is \
                                  assembled only when it carries no heading at the section \
                                  level or above; a card inside the content is refused (wrap \
                                  quotes in a code fence); ABSENT parameter is a loud refusal \
                                  (write, not read); empty string — clear the section deliberately"),
                "content_blob": string("blob key holding the new section content as UTF-8 \
                                       bytes (uploaded via blob_put; the server reads it — no \
                                       manual escaping). Exactly one of content/content_blob; \
                                       an empty or whitespace-only blob object is refused and \
                                       never clears the section (only an explicit content: \"\" \
                                       clears deliberately)"),
                "base_hash": string("body_hash of the body at read time (fm block of \
                                    task_get or a prior receipt); required"),
                "confirm": json!({"type":"boolean","description":"true — deliberately \
                                  re-run a write refused by the shrink guard"})
            }))
        ),
        tool(
            "blob_put",
            "Returns a string: receipt with key and URL; data mode adds \
             content-type and size, reserve mode has no size until upload; \
             not an object. Attach a file to a task/doc in the private bucket \
             (Tigris). Give \
             data_base64 for a small file. Omit data_base64 for a presigned PUT \
             URL: upload the bytes with curl from the shell, then use the key \
             and the GET URL from the same receipt. For an image, embed the \
             GET URL on its own line as ![alt](<URL>) with the actual GET URL \
             in place of <URL>; a bare link only when the image itself is not \
             needed. A presigned URL with a TTL is never evidence for an \
             image — evidence is an eternal attachment URL (attachment_put) \
             or a repo-committed snapshot, also as a block embed. For \
             non-images, the key and link text path stays unchanged",
            object(json!({
                "filename": string("file name with extension — content-type \
                                   is derived from it"),
                "data_base64": string("file content base64 (limit 20 MiB); omit \
                                      to reserve a key and get a presigned PUT \
                                      URL with a 5-minute TTL"),
                "number": integer("task number: key blobs/<project>/<number>/…; \
                                  without it — misc segment"),
                "project": string("project; default uwuwu")
            }))
        ),
        tool(
            "attachment_put",
            "Returns a string: receipt with attachment id and its eternal \
             server URL (no presigned TTL — the server serves the bytes at \
             /attachments/<id> forever); data mode adds content-type and \
             size, reserve mode has no size until attachment_confirm. \
             Native attachment for tasks/comments (#2374): give data_base64 \
             for a file within the MCP body limit; omit data_base64 to \
             reserve: upload the bytes with curl to the presigned PUT URL, \
             then call attachment_confirm. For an image, embed the eternal \
             URL on its own line as ![alt](<URL>) with the actual eternal \
             URL in place of <URL> — the attachment guard accepts it \
             directly; a bare link only when the image itself is not needed, \
             never a bare presigned link with its key as a wall of text. \
             For non-images the key/URL text path stays: the eternal URL \
             goes into the body/comment text as text",
            object(json!({
                "filename": string("file name with extension — content-type \
                                   is derived from it"),
                "data_base64": string("file content base64 (MCP body limit \
                                      32 MiB bounds this mode to ~24 MiB of \
                                      file; larger files — reserve mode)"),
                "number": integer("task number: the attachment is born linked \
                                  to the task; without it — hanging (link by \
                                  the UI submit side)"),
                "size": integer("reserve mode only: declared byte size; over \
                                [blob] attachment_max_bytes (100 MiB) is \
                                refused before any reservation"),
                "project": string("project; default uwuwu")
            }))
        ),
        tool(
            "attachment_confirm",
            "Returns a string: the same receipt as attachment_put, now \
             state=ready. Confirms a reserved attachment after the bytes \
             were PUT to its presigned URL: the server checks the object \
             size against the 100 MiB cap first (oversize objects are \
             deleted and refused), then hashes the bytes. Until confirm \
             the eternal URL answers 404. For an image, embed its eternal \
             URL on its own line as ![alt](<URL>) with the actual eternal \
             URL in place of <URL>; a bare link only when the image itself \
             is not needed",
            object(json!({
                "id": string("attachment id from the attachment_put reserve receipt"),
                "project": string("project; default uwuwu")
            }))
        ),
        tool(
            "attachment_get",
            "Returns a string: attachment metadata plus its eternal URL. \
             Download the file from the agent machine with a plain GET on \
             that URL (no signature, no cookie). For an image, embed that \
             eternal URL on its own line as ![alt](<URL>) with the actual \
             eternal URL in place of <URL>; a bare link only when the image \
             itself is not needed",
            object(json!({
                "id": string("attachment id (uuid)"),
                "project": string("project; default uwuwu")
            }))
        ),
        tool(
            "blob_get",
            "Returns a string: receipt with a fresh URL for the key; not an \
             object. Fresh presigned URL for a blob by key — re-signs an expired one; \
             object existence is not checked. Keys: the blob_put canon \
             (blobs/…) or a legacy assets/… key — attachments migrated from the \
             hub repo into the bucket (#1365). For an image, embed the \
             fresh URL on its own line as ![alt](<URL>) with the actual \
             URL in place of <URL>; a bare link only when the image itself \
             is not needed",
            object(json!({ "key": string("key from blob_put (blobs/…) or \
                             a legacy key of a migrated attachment (assets/<path>)") }))
        ),
        tool(
            "secret_put",
            "Returns a string: receipt with the secret reference (secret:<project>:<key>); created/overwritten, never the value. Project bucket (redb, #1892): project required, no default — omitted refused, never routed to a default bucket. Key: 1-128 chars, no / : space ` | #. File mode (#2621): omit value to reserve — receipt carries reservation id and a presigned PUT URL (short TTL); PUT the file bytes with curl from the shell (value never enters the model context), then secret_confirm with id, project and key",
            object(json!({
                "project": string("project name (required, no default)"),
                "key": string("secret key (1-128 chars, no / : space ` | #)"),
                "value": string("secret value; non-empty, no length limit; omit for reserve (file) mode — empty string refused"),
                "description": string("optional description shown in the UI secrets list (#2593); omitted = keep existing")
            }))
        ),
        tool(
            "secret_confirm",
            "Returns a string: receipt with secret reference and stored size in bytes, never the value. Confirms a reserved secret upload (#2621) after PUT to the presigned URL: server checks reservation (id/project/key/TTL, one-time) and object (present, non-empty, within [blob] max_bytes, UTF-8), stores it and deletes the staged object. Project required, no default",
            object(json!({
                "id": string("reservation id from the secret_put reserve receipt"),
                "project": string("project name (required, no default); must match the reservation"),
                "key": string("secret key; must match the reservation")
            }))
        ),
        tool(
            "secret_get",
            "Returns a string: the secret value — to the caller only; \
             nothing else is returned. Resolution of a wiki reference \
             secret:<project>:<key>: read the project and key out of the \
             reference and call with exactly those. project is required \
             and has no default. A missing key is refused with the \
             reference in the error text",
            object(json!({
                "project": string("project name (required, no default)"),
                "key": string("secret key")
            }))
        ),
        tool(
            "secret_delete",
            "Returns a string: receipt saying whether the key existed and \
             was deleted, or was already absent. project is required and \
             has no default",
            object(json!({
                "project": string("project name (required, no default)"),
                "key": string("secret key")
            }))
        ),
        tool(
            "secret_list",
            "Returns a string: newline-joined secret keys of the project \
             bucket, without values; an empty bucket answers so explicitly. \
             project is required and has no default",
            object(json!({
                "project": string("project name (required, no default)")
            }))
        ),
        tool(
            "pr_status",
            "Returns a string: compact one-line JSON PR/CI state for the \
             row (number) from the server probe — no per-session gh \
             watchers (#2439). Fields: number, project, pr_url, \
             head_sha (PR head sha as probed, always present: string, \
             or null when the probe carries no head — deferred, \
             missing, foreign, or a body without sha; the final-head \
             cross-check #2667 compares it against local HEAD, #2673), \
             state (pending|open|merged|closed|missing|foreign|deferred), \
             vendor (github|gitea|foreign|none), cached, probed_at \
             (epoch secs), wait_exhausted; open adds mergeable, \
             ci_green (verified green only, #2619), ci_verified, \
             base_fresh; deferred adds reset_epoch, \
             retry_after_secs, reset_text and is NOT a verdict — the \
             GitHub quota is exhausted, the state is unknown until \
             reset. ci_verified=false means the CI verdict is unknown \
             — on gitea (ADR-112) the forge holds the required \
             checks and the factory did not read them, on GitHub \
             (#2725) the head's contexts were not read (empty rollup) \
             or the green verdict sits on a conflicting head — \
             ci_green=false then, NOT a green verdict and NOT a \
             verified red; re-ask after probed_at + 60s; \
             pending checks read from the head give state=pending \
             with no ci_green. wait_secs \
             (integer 0..=300, default 0 = snapshot): re-probe within \
             the budget; deferred with reset beyond the budget returns \
             immediately without wait_exhausted. The first probe of a \
             call with wait_secs > 0 skips the cache (#3128: a push \
             seconds ago must not get the previous head's verdict); \
             later probes sit behind a per-state server cache (pending \
             5s, terminal 60s) and the shared quota defer gate, so \
             re-asking is cheap and quota-aware",
            object(json!({
                "number": integer("task number (row-id)"),
                "project": string("project; default uwuwu"),
                "wait_secs": json!({"type":"integer","description":"optional wait budget 0..=300 secs, default 0 (snapshot — one probe, return immediately); outside — refused"})
            }))
        ),
    ])
}

impl ToolHub {
    /// Диспетчер MCP-вызовов: разбор конверта + таблица «имя → хендлер».
    /// Логика каждого тула живёт в одноимённом хендлере ниже.
    pub async fn call(&self, msg: &Value) -> Result<Value, String> {
        let name = msg["params"]["name"].as_str().unwrap_or_default();
        let args = &msg["params"]["arguments"];
        // чужие ключи мутаций — отказ до разбора и до носителя (#1572)
        refuse_unknown_args(name, args)?;
        let project = {
            let p = arg_str(args, "project");
            if p.is_empty() {
                default_project()
            } else {
                p
            }
        };
        // Адресация строки доходит до любого number-адресуемого тула до
        // чтения/записи носителя (#1812): номер адресует issue только в
        // хаб-репозитории. Опасность — число глобальное, поэтому скан идёт
        // по всем доскам независимо от значения `project`: явный проект
        // на доске без строки (включая дефолт и опечатку) гард не
        // отключает. Чужая строка на любой доске — громкий отказ.
        if NUMBER_ADDRESSED_TOOLS.contains(&name) {
            if let Some(number) = optional_number(args)? {
                match self.tasks.address_any(number).await {
                    Ok(_) => {}
                    // Отсутствие строки — не задача гарда: хендлеры сами
                    // отвечают за форму отказа (пустой патч, base_hash и т.п.)
                    // и их ошибки не должны подменяться раньше времени.
                    Err(uwuwu_usecase::ViewError::NotFound(_)) => {}
                    Err(e) => return Err(view_err(e)),
                }
            }
        }
        match name {
            "projects" => self.projects().await,
            "task_list" => self.task_list(&project, args).await,
            "task_get" => self.task_get(&project, args).await,
            "docs_ls" => self.docs_ls(args).await,
            "docs_read" => self.docs_read(args).await,
            "docs_grep" => self.docs_grep(args).await,
            "docs_export_fences" => docs_export::export(args, &self.docs)
                .await
                .and_then(ok_text),
            "person_show" => self.person_show().await,
            "role_prompt" => self.role_prompt(args).await,
            "goal_list" => self.goal_list(&project).await,
            "docs_append" => self.docs_append(args).await,
            "docs_write" => self.docs_write(args).await,
            "docs_edit" => self.docs_edit(args).await,
            "docs_insert_row" => self.docs_insert_row(args).await,
            "docs_delete" => self.docs_delete(&project, args).await,
            "cron_list" => self.cron_list(args).await,
            "cron_create" => self.cron_create(args).await,
            "cron_edit" => self.cron_edit(args).await,
            "cron_delete" => self.cron_delete(args).await,
            "cron_get" => self.cron_get(args).await,
            "search" => self.search(args).await,
            "pr_status" => self.pr_status(&project, args).await,
            "session_export" => self.session_export(args).await,
            "task_create" => self.task_create(&project, args).await,
            "task_edit" => self.task_edit(&project, args).await,
            "task_claim" => self.task_claim(args).await,
            "task_comment" => self.task_comment(args).await,
            "task_ask" => self.task_ask(&project, args).await,
            "task_answer" => self.task_answer(&project, args).await,
            "task_close" => self.task_close(args).await,
            "task_body" => self.task_body(&project, args).await,
            "task_body_section" => self.task_body_section(&project, args).await,
            "blob_put" => self.blob_put(&project, args).await,
            "blob_get" => self.blob_get(args).await,
            "attachment_put" => self.attachment_put(&project, args).await,
            "attachment_confirm" => self.attachment_confirm(args).await,
            "attachment_get" => self.attachment_get(args).await,
            "secret_put" => self.secret_put(args).await,
            "secret_confirm" => self.secret_confirm(args).await,
            "secret_get" => self.secret_get(args).await,
            "secret_delete" => self.secret_delete(args).await,
            "secret_list" => self.secret_list(args).await,
            other => Err(format!("unknown tool: {other}")),
        }
    }

    async fn projects(&self) -> Result<Value, String> {
        ok_text(self.tasks.projects().join("\n"))
    }

    async fn task_list(&self, project: &str, args: &Value) -> Result<Value, String> {
        let include_closed = args
            .get("include_closed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let rows = self
            .tasks
            .list_with_first_edit(project, include_closed)
            .await
            .map_err(view_err)?;
        let rows: Vec<Value> = rows
            .iter()
            .map(|(t, first_edit_ms)| {
                json!({
                    "number": t.number(),
                    "status": status_cell(t.status()),
                    "priority": priority_cell(t.priority()),
                    "type": t.kind().map(uwuwu_usecase::task_type_name),
                    "title": t.title(),
                    "body_first_edit_at": first_edit_ms.map(iso_utc_stamp),
                })
            })
            .collect();
        // Компактный JSON: машина-потребитель Code Mode получает объект
        // (транспорт авто-парсит текст с «[»); pretty сразу съедает окно
        // показа финального результата (#1604, Common-1)
        let out =
            serde_json::to_string(&rows).map_err(|e| format!("task_list: rows serialise: {e}"))?;
        ok_text(out)
    }

    /// Состояние PR/CI строки серверной пробой (#2439): snapshot по
    /// умолчанию; `wait_secs` — опциональный бюджет перепроб (канон
    /// его не предписывает до подтверждения клиентского таймаута MCP).
    /// `Deferred` с reset за бюджетом возвращается немедленно без
    /// пометки исчерпания; `Pending` переспрашивается по pending TTL кэша (#2623).
    async fn pr_status(&self, project: &str, args: &Value) -> Result<Value, String> {
        use uwuwu_usecase::PrState;
        let number = need_number(args)?;
        let wait_secs = parse_wait_secs(args)?;
        let Some(repo) = self.project_repos.get(project).cloned() else {
            return Err(format!(
                "pr_status: project «{project}» has no repo in the server config — \
                 PR state is unavailable on this surface; use the gh/gt fallback from the canon"
            ));
        };
        let Some(prs) = self.prs.clone() else {
            return Err("pr_status: PR gateway is not wired in this hub".to_string());
        };
        let card = self.tasks.card(project, number).await.map_err(view_err)?;
        let task = &card.issue.task;
        let pr_url = task.pr().map(|u| u.as_str());
        let branch = task.branch().map(|b| b.as_str());
        let has_branch = branch.is_some();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(wait_secs);
        let mut wait_exhausted = false;
        // Первая проба с бюджетом — мимо кэша (#3128): после пуша новая
        // голова не должна получать свежий вердикт прежней.
        let mut first = wait_secs > 0;
        let (probe, cached, probed_at) = loop {
            let (result, was_cached, at) = if first {
                first = false;
                prs.probe_fresh_meta(&repo, pr_url, branch).await
            } else {
                prs.probe_meta(&repo, pr_url, branch).await
            };
            let probe = result.map_err(|e| {
                if e.is_pr_transient() {
                    format!("pr_status: probe unavailable (transient): {e}")
                } else {
                    format!("pr_status: probe refused (definitive): {e}")
                }
            })?;
            let Some(sleep_for) =
                deferred_or_pending_wait(probe.state.clone(), wait_secs, prs.pending_ttl())
            else {
                break (probe, was_cached, at);
            };
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                wait_exhausted = matches!(probe.state, PrState::Pending);
                break (probe, was_cached, at);
            }
            if sleep_for > remaining {
                // Ревью-раунд 1 Low-2: финальный частичный сон не
                // употребляется на пользу (перепроба после него всё
                // равно упирается в дедлайн, а `probed_at` ответа
                // стареет на время сна) — возвращаем сразу с честным
                // `wait_exhausted`; Deferred за бюджетом — без пометки.
                if matches!(probe.state, PrState::Pending) {
                    wait_exhausted = true;
                }
                break (probe, was_cached, at);
            }
            tokio::time::sleep(sleep_for).await;
        };
        let vendor = pr_vendor(pr_url, probe.url.as_deref(), has_branch);
        ok_text(render_pr_status(
            number,
            project,
            &probe,
            vendor,
            PrStatusMeta {
                cached,
                probed_at,
                wait_exhausted,
            },
        ))
    }

    async fn task_get(&self, project: &str, args: &Value) -> Result<Value, String> {
        let number = need_number(args)?;
        let (history, after_ms, limit) = parse_history_args(args)?;
        let (comments_offset, comments_limit, comments_channel) = parse_comments_args(args)?;
        let card = self
            .tasks
            .card_window_channel(
                project,
                number,
                comments_offset,
                comments_limit,
                comments_channel,
            )
            .await
            .map_err(view_err)?;
        let view = card.issue;
        let mut out = format!(
            "#{} {} — {}\n\n--- fm ---\nbranch: {}\npr: {}\nautomerge: {}\ndirect: {}\ndepth: {}\ncomplexity: {}\ntype: {}\nbody_hash: {}\nbody_bytes: {}\nstatement_bytes: {}\nresult_bytes: {}\n\n",
            view.task.number(),
            view.task.title(),
            uwuwu_usecase::status_name(view.task.status()),
            view.task.branch().map(|b| b.as_str()).unwrap_or("—"),
            view.task.pr().map(|u| u.as_str()).unwrap_or("—"),
            view.task.automerge(),
            view.task.direct(),
            uwuwu_usecase::depth_name(view.task.depth()),
            uwuwu_usecase::complexity_name(view.task.complexity()),
            // канонное имя (словарь MCP-поверхности); None — «—» как
            // branch/pr (native-null хвост, дефолт Task; #1271)
            view.task
                .kind()
                .map(uwuwu_usecase::task_type_name)
                .unwrap_or("—"),
            uwuwu_usecase::body_hash(&view.body),
            // состав вывода заявлен (#1604): тело отдельно от хвоста
            // комментов; потребитель сверяет TextEncoder'ом — байты UTF-8,
            // те же единицы, что в квитанциях write-path
            view.body.len(),
            view.statement.len(),
            view.result.len(),
        );
        out.push_str(&view.body);
        if !view.comments.is_empty() || card.comments_total > 0 {
            // Заголовок окна (#2331): дефолтное окно — прежний
            // «latest shown of total» с честным total носителя; сдвинутое
            // окно называет offset, пустое окно за концом ленты —
            // «shown 0 of total», а не молчаливое отсутствие секции.
            let channel_note = card
                .comments_channel
                .map(|c| format!("; channel {}", uwuwu_usecase::channel_name(c)))
                .unwrap_or_default();
            if card.comments_offset == 0 {
                out.push_str(&format!(
                    "\n\n--- comments (latest {} of {}{}) ---\n",
                    view.comments.len(),
                    card.comments_total,
                    channel_note
                ));
            } else {
                out.push_str(&format!(
                    "\n\n--- comments (shown {} of {}{}; offset {}) ---\n",
                    view.comments.len(),
                    card.comments_total,
                    channel_note,
                    card.comments_offset
                ));
            }
            for c in &view.comments {
                // database_id рядом с датой (#2270): reply_to по номеру
                // цитирует этот комментарий без обхода хаба. Канал и
                // актор (#2399) — в той же штамп-строке.
                let mut stamp = iso_utc_stamp(c.created_ms);
                if let Some(id) = c.database_id {
                    stamp.push_str(&format!("  comment_id: {id}"));
                }
                stamp.push_str(&format!(
                    "  channel: {}",
                    uwuwu_usecase::channel_name(c.channel)
                ));
                if !c.actor_kind.is_empty() {
                    // #2605: снимок автора рядом с kind — та же форма,
                    // что у поискового дайджеста (kind[/ref]).
                    stamp.push_str(&format!("  actor: {}", c.actor_kind));
                    if let Some(r) = c.actor_ref.as_deref().filter(|r| !r.is_empty()) {
                        stamp.push_str(&format!("/{r}"));
                    }
                }
                out.push_str(&format!("---\n{stamp}\n{}\n", c.body));
            }
        }
        // Дельта тела (#2270): блок истории — после карточки целиком
        // (тела и ленты), нарезка тела между body_bytes и маркером
        // комментариев не ломается.
        if history {
            let block = self
                .tasks
                .body_history(number, after_ms, limit)
                .await
                .map_err(view_err)?;
            out.push_str("\n\n--- body history ---\n");
            out.push_str(&block);
        }
        ok_text(out)
    }

    async fn docs_ls(&self, args: &Value) -> Result<Value, String> {
        let list = self
            .docs
            .list(&arg_str(args, "path"))
            .await
            .map_err(view_err)?;
        ok_text(list.join("\n"))
    }

    async fn docs_read(&self, args: &Value) -> Result<Value, String> {
        let md = self
            .docs
            .read(&arg_str(args, "slug"))
            .await
            .map_err(view_err)?;
        ok_text(md)
    }

    async fn docs_grep(&self, args: &Value) -> Result<Value, String> {
        // Здесь только разбор типов аргументов; инварианты (пустая,
        // многострочная и слишком длинная игла, top) держит юзкейс — его
        // сообщения и уходят наружу через `e.to_string()`.
        let pattern = arg_str(args, "pattern");
        let top = match args.get("top") {
            None => Some(uwuwu_usecase::docs_grep::DEFAULT_TOP as i64),
            Some(v) => v.as_i64(),
        };
        let report = self
            .grep
            .run(&GrepRequest {
                pattern,
                prefix: arg_str(args, "path"),
                top,
            })
            .await
            .map_err(|e| e.to_string())?;
        ok_text(uwuwu_usecase::docs_grep::format_report(&report))
    }

    async fn role_prompt(&self, args: &Value) -> Result<Value, String> {
        let role = args.get("role").and_then(Value::as_str).unwrap_or_default();
        ok_text(crate::role_prompt::role_prompt(role)?.to_string())
    }

    async fn person_show(&self) -> Result<Value, String> {
        let md = self.person.show().await.map_err(view_err)?;
        ok_text(md)
    }

    async fn goal_list(&self, project: &str) -> Result<Value, String> {
        // Реестр целей проекта: open milestones hub-репо (тайтл с
        // префиксом [проект]; пишет владелец в UI, агент читает перед
        // работой над задачей) — #1216
        let md = self.goals.list(project).await.map_err(view_err)?;
        ok_text(md)
    }

    async fn docs_append(&self, args: &Value) -> Result<Value, String> {
        // #2332: require_args не годится для `line` — пустая строка обязана
        // получить доменный отказ append-empty ниже, а не «required».
        // Требуем присутствие ключей прежним текстом отказа.
        // #2982: blob-канал (`line_blob`) — тот же приём, что у task_comment;
        // без обоих источников отказ прежним текстом.
        let has_line_blob = blob_key_given(args, "line_blob");
        if args.get("slug").and_then(Value::as_str).is_none()
            || (args.get("line").and_then(Value::as_str).is_none() && !has_line_blob)
            || (args.get("line").is_some_and(|v| !v.is_string()))
        {
            return Err("slug and line are required".to_string());
        }
        let slug = sanitize_slug(&arg_str(args, "slug"));
        if slug.is_empty() {
            return Err(empty_slug_error());
        }
        // #2332: пустой или пробельный блок — отказ после проверки slug,
        // до писателя и до cron-гарда (порядок с проверкой существования
        // пинит тест: пустой блок по отсутствующему slug получает
        // append-empty, а не append-nonexistent). Образец — отказ пустых
        // blob-объектов. Пустой/пробельный blob отказывает в read_text.
        let line = resolve_text(&self.blobs, args, "line", "line_blob")
            .await?
            .unwrap_or_default();
        if line.trim().is_empty() {
            return Err(
                "refused: append-empty — line is empty or whitespace-only; nothing was written"
                    .to_string(),
            );
        }
        let verbatim_confirmed = verbatim_gate::check(args, &line)?;
        // #1576: create-on-missing (#1353) не должен воскрешать снесённый
        // журнал крона — отказ до записи, без мутации носителя. Нормализация
        // слага обязана предшествовать проверке (#1613, пин тестера).
        cron_journal::refuse(&slug)?;
        let message = message_or(args, format!("append: {slug}"));
        // #2154: третья ветка записи дока — штамп момента записи и честная
        // квитанция о fm (освежён / шапки нет / fm нечитаем).
        let now = jst_stamp(crate::clock::SystemClock.now_ms());
        // append не создаёт (#1613, развилка Б): несуществующий таргет —
        // доменный отказ писателя; кандидаты суффикса — best-effort из
        // дерева (сбой дерева → отказ без кандидатов, факт от дерева
        // не зависит: писатель читает авторитетно)
        match self.wiki.append_doc(&slug, &line, &message, &now).await {
            Ok(outcome) => {
                let mut fact = format!(
                    "appended to «{slug}» — lines in the doc: {}; {} bytes appended",
                    outcome.lines,
                    line.len()
                );
                match outcome.fm {
                    fm_guard::AppendFm::Refreshed => fact.push_str("; lastmod refreshed"),
                    fm_guard::AppendFm::NoHeader => {
                        fact.push_str("; no fm header — lastmod not refreshed")
                    }
                    fm_guard::AppendFm::Unreadable => {
                        fact.push_str("; lastmod not refreshed — fm block unreadable")
                    }
                }
                if verbatim_confirmed {
                    fact.push_str("; verbatim-form hits confirmed");
                }
                ok_text(fact)
            }
            Err(UsecaseError::AppendMissing(_)) => {
                let (suffix, migrated) =
                    missing_candidates_best_effort(self.wiki.as_ref(), &slug, "docs_append").await;
                Err(append_missing_error(&slug, &suffix, &migrated))
            }
            Err(e) => Err(e.to_string()),
        }
    }

    async fn docs_write(&self, args: &Value) -> Result<Value, String> {
        // #2982: blob-канал (`content_blob`); без обоих источников и при
        // пустом inline — прежний отказ require_args.
        if arg_str(args, "slug").is_empty()
            || (arg_str(args, "content").is_empty() && !blob_key_given(args, "content_blob"))
        {
            return Err("slug and content are required".to_string());
        }
        let content = resolve_text(&self.blobs, args, "content", "content_blob")
            .await?
            .unwrap_or_default();
        let bytes = content.len();
        let verbatim_confirmed = verbatim_gate::check(args, &content)?;
        // Общий проверяемый путь (#2414): санитизация, журнальный и
        // слаг-гарды, fm-гвард и проверяемая запись живут в
        // `DocsWriteUseCase`; здесь — только форматирование квитанции
        // и прежние тексты отказов.
        let slug = sanitize_slug(&arg_str(args, "slug"));
        // Обязательное предусловие снимка (#3149, слово владельца 27.12.2026):
        // без base_hash запись не идёт; отказ называет текущий живой хеш.
        let Some(base_hash) = args.get("base_hash").and_then(Value::as_str) else {
            let live = self
                .wiki
                .read_doc_snapshot(&slug)
                .await
                .ok()
                .flatten()
                .map(|d| d.blob_sha)
                .filter(|h| !h.is_empty());
            return Err(format!(
                "refused: base-hash-required — docs_write requires base_hash (doc_hash40 of the \
                 snapshot this write is built from; empty string expects an absent doc); \
                 current doc_hash: {}; nothing was written",
                live.as_deref().unwrap_or("absent")
            ));
        };
        let expected = if base_hash.is_empty() {
            ExpectedSha::Absent
        } else {
            ExpectedSha::Sha(base_hash.to_string())
        };
        let request = WriteRequest {
            slug: slug.clone(),
            content,
            message: message_or(args, format!("write: {slug}")),
            expected,
        };
        let now = jst_stamp(crate::clock::SystemClock.now_ms());
        let usecase = DocsWriteUseCase::new(self.wiki.clone());
        let outcome = usecase.write(request, &now).await.map_err(|e| match e {
            DocsWriteError::EmptySlug => empty_slug_error(),
            DocsWriteError::JournalRefused(text) => text,
            DocsWriteError::ReadFailed(text) => text,
            DocsWriteError::RootPrefix { slug, candidates } => {
                root_prefix_error(&slug, &candidates)
            }
            DocsWriteError::ParentCollision { parent } => parent_collision_error(&parent),
            DocsWriteError::SuffixCollision { slug, candidates } => {
                suffix_collision_error(&slug, &candidates)
            }
            DocsWriteError::Conflict { slug, current } => format!(
                "refused: conflict — «{slug}» changed since base_hash {}; current doc_hash: {}; \
                 nothing was written — re-read, rebuild, retry (#3149)",
                if base_hash.is_empty() {
                    "(absent expected)"
                } else {
                    base_hash
                },
                current.as_deref().unwrap_or("absent")
            ),
            DocsWriteError::DuplicateId {
                slug,
                id,
                before,
                after,
            } => uwuwu_usecase::docs_insert::duplicate_message(
                &slug,
                &DuplicateWorsening { id, before, after },
            ),
            DocsWriteError::Wiki(e) => write_refusal_error(&e),
        })?;
        let mut fact = match outcome.verdict {
            fm_guard::FmGuard::Verbatim => {
                format!("doc «{slug}» written — fm header from payload kept verbatim")
            }
            fm_guard::FmGuard::Carried => {
                format!("doc «{slug}» written — fm header carried over, lastmod refreshed")
            }
            fm_guard::FmGuard::Created => {
                format!("doc «{slug}» written — canonical fm header created (title/date/lastmod)")
            }
        };
        fact.push_str(&degraded_clause(outcome.degraded));
        fact.push_str(&format!(
            "; {bytes} bytes written; doc_hash {}→{}",
            outcome.hash_before.as_deref().unwrap_or("absent"),
            outcome.hash_after
        ));
        if verbatim_confirmed {
            fact.push_str("; verbatim-form hits confirmed");
        }
        ok_text(fact)
    }

    /// Точечная правка дока по якорю (#2270, п. 4): сервер читает снимок
    /// сам и пишет через checked-путь с токеном того же чтения — агентского
    /// base нет. Исходы: нет якоря / множественный якорь / no-op — отказ
    /// без записи (NFT-1: неприменившаяся замена не отчитывается успехом).
    async fn docs_edit(&self, args: &Value) -> Result<Value, String> {
        let (slug, old, new, replace_all, snapshot, message) = self.prepare_docs_edit(args).await?;
        let verbatim_confirmed = verbatim_gate::check(args, &new)?;
        let content = &snapshot.content;
        let hits: Vec<usize> = content.match_indices(&old).map(|(at, _)| at).collect();
        let hash_before = crate::db::doc_hash(content);
        if hits.is_empty() {
            return Err(format!(
                "refused: anchor-not-found — «{slug}» has no occurrence of the fragment; \
                 current doc_hash: {hash_before}; nothing was written"
            ));
        }
        if hits.len() > 1 && !replace_all {
            let lines: Vec<String> = hits
                .iter()
                .map(|at| (1 + content[..*at].matches('\n').count()).to_string())
                .collect();
            return Err(format!(
                "refused: anchor-multi — «{slug}» has {} occurrences of the fragment \
                 (lines {}); pass replace_all: true to replace every occurrence, or \
                 widen the fragment; nothing was written",
                hits.len(),
                lines.join(", ")
            ));
        }
        let next = if replace_all {
            content.replace(&old, &new)
        } else {
            content.replacen(&old, &new, 1)
        };
        // Дифф-гард дублей #2614 (S5): после сборки следующего контента,
        // до checked-записи; предсуществующий дубль без ухудшения проходит.
        if let Some(d) = uwuwu_usecase::docs_insert::duplicate_worsening(content, &next) {
            return Err(uwuwu_usecase::docs_insert::duplicate_message(&slug, &d));
        }
        // #2839: точечная правка освежает fm `lastmod` моментом записи —
        // тот же контракт, что у `docs_append` (#2154): штамп до записи,
        // квитанция называет ветку; шапка не изобретается.
        let now = jst_stamp(crate::clock::SystemClock.now_ms());
        let (stamped, fm) = fm_guard::stamp_lastmod(&next, &now);
        let expected_sha = (!snapshot.blob_sha.is_empty()).then_some(snapshot.blob_sha.as_str());
        self.wiki
            .write_doc_checked(&slug, &stamped, &message, expected_sha)
            .await
            .map_err(|e| write_refusal_error(&e))?;
        let hash_after = crate::db::doc_hash(&stamped);
        let mut fact = format!(
            "edited «{slug}» — replacements: {}; bytes {}→{}; lines {}→{}; \
             doc_hash {}→{}",
            hits.len(),
            content.len(),
            stamped.len(),
            doc_lines(content),
            doc_lines(&stamped),
            hash_before,
            hash_after
        );
        match fm {
            fm_guard::AppendFm::Refreshed => fact.push_str("; lastmod refreshed"),
            fm_guard::AppendFm::NoHeader => fact.push_str("; no fm header — lastmod not refreshed"),
            fm_guard::AppendFm::Unreadable => {
                fact.push_str("; lastmod not refreshed — fm block unreadable")
            }
        }
        if verbatim_confirmed {
            fact.push_str("; verbatim-form hits confirmed");
        }
        ok_text(fact)
    }

    /// Атомарная вставка строки с серверной выдачей ID (#2614): тонкий
    /// хендлер — санитизация, строгий класс и журнальный гард до чтения;
    /// чтение+max+вставка в одной транзакции адаптера порта.
    async fn docs_insert_row(&self, args: &Value) -> Result<Value, String> {
        require_args(args, &["slug", "anchor", "id_class", "row"])?;
        let slug = sanitize_slug(&arg_str(args, "slug"));
        if slug.is_empty() {
            return Err(empty_slug_error());
        }
        let class_raw = arg_str(args, "id_class");
        let class = IdClass::parse(&class_raw).ok_or_else(|| {
            format!(
                "refused: id-class — «{class_raw}» is not one of US|UC|NFT; nothing was written"
            )
        })?;
        cron_journal::refuse(&slug)?;
        let message = message_or(args, format!("insert-row: {slug}"));
        let now = jst_stamp(crate::clock::SystemClock.now_ms());
        let out = self
            .wiki
            .insert_numbered_row(
                &slug,
                &arg_str(args, "anchor"),
                class,
                &arg_str(args, "row"),
                &message,
                &now,
            )
            .await
            .map_err(|e| e.to_string())?;
        let mut fact = format!(
            "inserted {} into «{slug}» after line {}; bytes {}→{}; lines {}→{}; \
             doc_hash {}→{}",
            out.issued_id,
            out.anchor_line,
            out.bytes_before,
            out.bytes_after,
            out.lines_before,
            out.lines_after,
            out.hash_before,
            out.hash_after
        );
        match out.fm {
            fm_guard::AppendFm::Refreshed => fact.push_str("; lastmod refreshed"),
            fm_guard::AppendFm::NoHeader => fact.push_str("; no fm header — lastmod not refreshed"),
            fm_guard::AppendFm::Unreadable => {
                fact.push_str("; lastmod not refreshed — fm block unreadable")
            }
        }
        ok_text(fact)
    }

    /// Валидация и снимок docs_edit: гарды, no-op, отсутствующий док.
    /// (slug, old, new, replace_all, snapshot, message)
    async fn prepare_docs_edit(
        &self,
        args: &Value,
    ) -> Result<
        (
            String,
            String,
            String,
            bool,
            uwuwu_usecase::DocSnapshot,
            String,
        ),
        String,
    > {
        let slug = sanitize_slug(&arg_str(args, "slug"));
        let slug = (!slug.is_empty())
            .then_some(slug)
            .ok_or_else(empty_slug_error)?;
        cron_journal::refuse(&slug)?;
        let old = arg_str(args, "old");
        let old = (!old.is_empty()).then_some(old).ok_or_else(|| {
            "old is required and must be non-empty (the literal fragment to replace)".to_string()
        })?;
        // new: обязательный аргумент; пустая строка — осознанное удаление.
        // #2982: blob-канал (`new_blob`) — пустой blob отказывает в
        // read_text и никогда не удаляет фрагмент.
        let new = resolve_text(&self.blobs, args, "new", "new_blob")
            .await?
            .ok_or_else(|| {
                "new is required (pass an explicit empty string to delete the fragment)".to_string()
            })?;
        if old == new {
            return Err(format!(
                "refused: no-op — old and new are identical for «{slug}»; nothing was written"
            ));
        }
        let replace_all = match args.get("replace_all") {
            Some(Value::Bool(b)) => *b,
            Some(Value::Null) | None => false,
            Some(other) => {
                return Err(format!(
                    "replace_all: expecting boolean, got {other} — the flag is never interpreted silently"
                ));
            }
        };
        let snapshot = match self.wiki.read_doc_snapshot(&slug).await {
            Ok(Some(doc)) => doc,
            Ok(None) => {
                let (suffix, migrated) =
                    missing_candidates_best_effort(self.wiki.as_ref(), &slug, "docs_edit").await;
                return Err(edit_missing_error(&slug, &suffix, &migrated));
            }
            Err(e) => return Err(e.to_string()),
        };
        let message = message_or(args, format!("edit: {slug}"));
        Ok((slug, old, new, replace_all, snapshot, message))
    }

    /// #1658: удаление дока — слаг-гард → живое чтение → бэкап → снос.
    async fn docs_delete(&self, project: &str, args: &Value) -> Result<Value, String> {
        require_args(args, &["slug"])?;
        let slug = sanitize_slug(&arg_str(args, "slug"));
        if slug.is_empty() {
            return Err(empty_slug_error());
        }
        let (live, degraded) = match self.wiki.list_docs("").await {
            Ok(live) => (live, None),
            Err(e) => {
                log_slug_guard_degraded("docs_delete", &slug, "tree unavailable", &e);
                (Vec::new(), Some("tree unavailable"))
            }
        };
        let verdict = delete_guard(&slug, &live);
        if let Some(refusal) = verdict.refusal {
            return Err(match refusal {
                uwuwu_usecase::docs_delete::DeleteRefusal::RootPrefix(candidates) => {
                    root_prefix_error(&slug, &candidates)
                }
                uwuwu_usecase::docs_delete::DeleteRefusal::ParentCollision(parent) => {
                    parent_collision_error(&parent)
                }
            });
        }
        let usecase = DocsDeleteUseCase::new(self.wiki.clone(), self.blobs.clone());
        let request = DeleteRequest {
            slug: slug.clone(),
            project: project.to_string(),
            message: message_or(args, format!("delete: {slug}")),
            twins: verdict.twins.clone(),
            expected_sha: None,
        };
        match usecase.delete(request).await {
            Ok(receipt) => ok_text(delete_receipt_text(
                &receipt,
                degraded,
                self.blobs.presign_ttl_secs(),
            )),
            Err(UsecaseError::DocAbsent(_)) => Err(delete_absent_error(&slug, &verdict.twins)),
            Err(e) => {
                let mut text = delete_refusal_error(&e);
                if let Some(reason) = degraded {
                    text.push_str(&format!(
                        "\nslug-guard degraded: collision checks skipped ({reason})"
                    ));
                }
                Err(text)
            }
        }
    }

    async fn cron_list(&self, args: &Value) -> Result<Value, String> {
        // Инвентарь /cron (#1214): project — опциональный фильтр по fm,
        // без него — все кроны; учёт ранов — машинный, из state (#1480)
        let filter = arg_str(args, "project");
        let filter = (!filter.is_empty()).then_some(filter.as_str());
        let masters = self
            .crons
            .masters(filter)
            .await
            .map_err(|e| e.to_string())?;
        let mut out = String::new();
        for m in &masters {
            let row = self.crons.state.cron_row(uwuwu_usecase::cron_name(&m.slug));
            // Имя крона в строке (#3254): без него мастер не адреовать
            // (тайтл — не ключ; раньше печатался только он).
            out.push_str(&format!(
                "{} `{}` [{}] — `{}` · {}\n",
                m.title,
                uwuwu_usecase::cron_name(&m.slug),
                m.project,
                uwuwu_usecase::schedule_label(&m.schedule),
                cron_accounting(&row)
            ));
        }
        ok_text(if out.is_empty() {
            match filter {
                Some(p) => format!("no crons for project {p}"),
                None => "no crons found".to_string(),
            }
        } else {
            out
        })
    }

    /// Создать мастера крона (#3254): запись — usecase-путём с roundtrip;
    /// здесь только разбор аргументов и квитанция.
    async fn cron_create(&self, args: &Value) -> Result<Value, String> {
        let name = arg_str(args, "name");
        let schedule = arg_str(args, "schedule");
        let project = arg_str(args, "project");
        for (key, v) in [
            ("name", &name),
            ("schedule", &schedule),
            ("project", &project),
        ] {
            if v.trim().is_empty() {
                return Err(format!(
                    "{key} is required — the write is refused, the carrier is untouched"
                ));
            }
        }
        let body = resolve_text(&self.blobs, args, "body", "body_blob").await?;
        let w = uwuwu_usecase::CronMasterWrite {
            title: args
                .get("title")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            schedule: schedule.clone(),
            project: project.clone(),
            agent: args
                .get("agent")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            body,
        };
        let slug = self
            .crons
            .create_master(&name, &w)
            .await
            .map_err(|e| e.to_string())?;
        ok_text(format!(
            "cron created: {name} (slug {slug}, project {project}, schedule {schedule})"
        ))
    }

    /// Патч мастера крона (#3254): отсутствующие поля не трогаются.
    async fn cron_edit(&self, args: &Value) -> Result<Value, String> {
        let name = arg_str(args, "name");
        if name.trim().is_empty() {
            return Err("name is required — the write is refused, the carrier is untouched".into());
        }
        let get = |k: &str| args.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let body = resolve_text(&self.blobs, args, "body", "body_blob").await?;
        let patch = uwuwu_usecase::CronMasterPatch {
            title: get("title"),
            schedule: get("schedule"),
            project: get("project"),
            agent: get("agent"),
            body,
        };
        if patch == uwuwu_usecase::CronMasterPatch::default() {
            return Err(
                "cron_edit: no fields to change (title/schedule/project/agent/body) — nothing passed; refused"
                    .into(),
            );
        }
        let slug = self
            .crons
            .edit_master(&name, &patch)
            .await
            .map_err(|e| e.to_string())?;
        ok_text(format!("cron updated: {name} (slug {slug})"))
    }

    /// Удалить мастера крона (#3254).
    async fn cron_delete(&self, args: &Value) -> Result<Value, String> {
        let name = arg_str(args, "name");
        if name.trim().is_empty() {
            return Err("name is required — the write is refused, the carrier is untouched".into());
        }
        let slug = self
            .crons
            .delete_master(&name)
            .await
            .map_err(|e| e.to_string())?;
        ok_text(format!("cron deleted: {name} (slug {slug})"))
    }

    /// Полный мастер крона с телом и учётом (#3254): `cron_list` — инвентарь
    /// с одной строкой, тело мастера отдаёт только этот тул.
    async fn cron_get(&self, args: &Value) -> Result<Value, String> {
        let name = arg_str(args, "name");
        if name.trim().is_empty() {
            return Err("name is required — nothing read".into());
        }
        let m = self
            .crons
            .master_by_name(&name)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("cron «{name}» not found — nothing read"))?;
        let agent = match &m.agent {
            uwuwu_domain::AgentSlot::Default => "default".to_string(),
            uwuwu_domain::AgentSlot::Role(a) => uwuwu_usecase::agent_name(*a).to_string(),
        };
        let row = self.crons.state.cron_row(uwuwu_usecase::cron_name(&m.slug));
        ok_text(format!(
            "{title} `{name}` [{project}]\nagent: {agent}\nschedule: {schedule}\nslug: {slug}\n{accounting}\nbody:\n{body}",
            title = m.title,
            project = m.project,
            schedule = uwuwu_usecase::schedule_label(&m.schedule),
            slug = m.slug,
            accounting = cron_accounting(&row),
            body = m.body,
        ))
    }

    async fn search(&self, args: &Value) -> Result<Value, String> {
        let query = arg_str(args, "query");
        if query.is_empty() {
            return Err("query is required".into());
        }
        let top = args.get("top").and_then(|v| v.as_u64()).unwrap_or(5) as usize;
        let hits = self
            .search
            .search(&query, top)
            .await
            .map_err(|e| e.to_string())?;
        let out = hits
            .iter()
            .map(|h| format!("[{}] {} {}", h.section, h.slug, h.score))
            .collect::<Vec<_>>()
            .join("\n");
        ok_text(out)
    }

    async fn session_export(&self, args: &Value) -> Result<Value, String> {
        let session = arg_str(args, "session");
        if !session.starts_with("ses_") {
            return Err("session must be ses_…".into());
        }
        let compact = match args.get("compact") {
            Some(Value::Bool(b)) => *b,
            Some(Value::Null) | None => false,
            Some(other) => {
                return Err(format!(
                    "compact: expecting boolean, got {other} — the mode is never interpreted silently"
                ));
            }
        };
        let (result, executors_404) = self.sessions.export_session_any_tracked(&session).await;
        let export = match result {
            Ok(text) => text,
            // #2496: весь веер ответил not-found классом — источник
            // различения в task_sessions: известна задаче = вердикт
            // session_gone успешным JSON (Err провоцировал бы пробы
            // дримера по исполнителям), неизвестна = прежний отказ.
            // executors_404 — имена снимка именно этого веера (Low
            // ревью-раунда: повторный снимок после lookup мог бы назвать
            // непробованного исполнителя при refresh реестра).
            Err(e) if matches!(e, UsecaseError::SessionNotFound(_)) => {
                return self
                    .session_gone_verdict(&session, &executors_404)
                    .await
                    .map_or_else(Err, |verdict| {
                        verdict.map_or_else(|| Err(e.to_string()), ok_text)
                    });
            }
            Err(e) => return Err(e.to_string()),
        };
        // Контур неутечки (#1892 §5): экспорт сессий уходит дримеру —
        // текущие значения стора редактируются до отдачи.
        let snapshot = self.secrets.values_snapshot().await;
        let export = uwuwu_usecase::redact_values(&export, &snapshot);
        // Компакт-проекция (#2270) — только API-слой, после редакции:
        // портовый экспорт для кронов остаётся полным дословно.
        ok_text(if compact {
            compact_export(&export)
        } else {
            export
        })
    }

    /// Вердикт «сессия снесена» (#2496 срез 3): lookup в task_sessions
    /// после all-not-found веера. Ok(Some) — JSON-вердикт; Ok(None) —
    /// неизвестна задаче или lookup недоступен (вызывающий отдаёт
    /// прежний loud Err, вердикт не выдумывается); Err — неоднозначный
    /// префикс в журнале (громкий отказ со списком кандидатов, зеркало
    /// #2429). Точный матч или уникальный префиксный session_id →
    /// новейшая строка (порт отдаёт id DESC; Low-2 резюме плана).
    async fn session_gone_verdict(
        &self,
        requested: &str,
        executors_404: &[String],
    ) -> Result<Option<String>, String> {
        let owners = match self.tasks.session_owner_by_id_or_prefix(requested).await {
            Ok(owners) => owners,
            // Деградация источника видна в логах (Low ревью-раунда):
            // вердикт не выдумывается, исходный отказ уходит пользователю,
            // но поломка журнала не маскируется под «неизвестна задаче».
            Err(e) => {
                tracing::warn!(
                    event = "session_export.owner_lookup_failed",
                    session = %requested,
                    error = %e,
                    "lookup владельца сессии в task_sessions отказал — вердикт не строится"
                );
                return Ok(None);
            }
        };
        let owner = match owners.iter().find(|o| o.session_id == requested) {
            Some(exact) => exact,
            None => {
                let mut distinct: Vec<&str> = Vec::new();
                for o in &owners {
                    if !distinct.contains(&o.session_id.as_str()) {
                        distinct.push(o.session_id.as_str());
                    }
                }
                match distinct.len() {
                    0 => return Ok(None),
                    1 => &owners[0],
                    _ => {
                        return Err(format!(
                            "export_session {requested}: ambiguous prefix in task_sessions \
                             — candidates: {}",
                            distinct.join(", ")
                        ));
                    }
                }
            }
        };
        Ok(Some(
            json!({
                "verdict": "session_gone",
                "session": owner.session_id.clone(),
                "requested": requested,
                "task": owner.number,
                "slot": owner.slot.clone(),
                "claimed_at": owner.claimed_at.clone(),
                "cleared_at": owner.cleared_at.clone(),
                "snapshot": Value::Null,
                "executors_404": executors_404,
            })
            .to_string(),
        ))
    }

    async fn task_create(&self, project: &str, args: &Value) -> Result<Value, String> {
        let kind = parse_type_arg(&arg_str(args, "type"))?;
        let direct = args
            .get("direct")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        // Глубина пайпа (#2163): заменила булев fact_track. На create —
        // начальное состояние (None — ячейка не пишется, читается как
        // Полный), позже правится task_edit; с direct/draft не-Полная
        // несовместима — отказ ниже, в юзкейсе.
        let depth = parse_depth_arg(args)?;
        // draft-класс (#1922): агентский черновик вне пайплайна; подъём —
        // только по слову владельца (owner_answer на task_edit). Взаимоисключён
        // с direct/не-Полной глубиной — отказ ниже, в юзкейсе.
        let draft = args.get("draft").and_then(|v| v.as_bool()).unwrap_or(false);
        // direct-строке дефолт off (план #1357, развилка 5): мерж только по
        // явному мандату владельца (automerge: true в create-вызове), не по
        // умолчанию конвейера. Не-boolean значение (null не считается —
        // клиенты шлют его как «не задано») — громкий отказ: молчаливая
        // интерпретация мусора как on-мандата противоречит инварианту
        // «on — только явным мандатом» (ревью #1357 круг 1→2, Low)
        let automerge_arg = args.get("automerge").or_else(|| args.get("autodone"));
        let automerge = match automerge_arg {
            Some(v) if v.is_boolean() => v.as_bool().unwrap_or(true),
            Some(v) if !v.is_null() => {
                return Err(format!(
                    "automerge: expecting boolean, got {v} — an on-mandate is never interpreted silently"
                ));
            }
            _ => !direct,
        };
        let body_text = resolve_text(&self.blobs, args, "body", "body_blob")
            .await?
            .unwrap_or_default();
        let (split_statement, split_result) = uwuwu_domain::split_body(&body_text);
        let spec = uwuwu_usecase::NewTask {
            title: arg_str(args, "title"),
            statement: if args.get("statement").is_some() {
                arg_str(args, "statement")
            } else {
                split_statement
            },
            result: if args.get("result").is_some() {
                arg_str(args, "result")
            } else {
                split_result
            },
            kind,
            priority: arg_str(args, "priority"),
            complexity: parse_complexity_arg(args)?.unwrap_or_default(),
            automerge,
            direct,
            depth,
            draft,
        };
        let receipt = self
            .writer
            .create(project, spec)
            .await
            .map_err(|e| e.to_string())?;
        let n = receipt.number;
        let depth_note = match depth {
            Some(d) if d != uwuwu_domain::Depth::Full => {
                format!(", depth {}", uwuwu_usecase::depth_name(d))
            }
            _ => String::new(),
        };
        // Машинная квитанция (#2270, форма A): number/status/project/url/kind
        // полями, прежняя человекочитаемая строка — text. Тот же приём,
        // что у task_list: JSON текстом внутри text-блока.
        let text = if draft {
            format!("draft task #{n} created (Draft) on the {project} board — outside the pipeline until the owner promotes it")
        } else if direct {
            format!("direct task #{n} created (In Progress) on the {project} board")
        } else {
            format!("task #{n} created (Analys) on the {project} board{depth_note}")
        };
        let kind = if draft {
            "draft".to_string()
        } else if direct {
            "direct".to_string()
        } else {
            uwuwu_usecase::depth_name(depth.unwrap_or_default()).to_string()
        };
        ok_text(
            json!({
                "number": n,
                "status": uwuwu_usecase::status_name(receipt.status),
                "project": project,
                "url": receipt.url.unwrap_or_default(),
                "kind": kind,
                "text": text,
            })
            .to_string(),
        )
    }

    async fn task_edit(&self, project: &str, args: &Value) -> Result<Value, String> {
        let number = need_number(args)?;
        let kind = parse_type_arg(&arg_str(args, "type"))?;
        let owner_answer = args
            .get("owner_answer")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let status = str_arg(args, "status");
        if owner_answer.is_some() && status.is_none() {
            return Err("owner_answer requires a status transition (reason window: Needs attention → source stage, Review → In Progress, or Deleted)".into());
        }
        // #2789: гейт и идентичность релея — по классу клиента (#2605/#2682).
        let relay_identity = edit_relay_identity(
            number,
            owner_answer.is_some(),
            str_arg(args, "session").as_deref(),
        )?;
        // глубина на существующей строке (#2163, было fact_track #1989):
        // значение меняется правкой, без пересоздания (строгость разбора —
        // в parse_depth_arg).
        let depth = parse_depth_arg(args)?;
        // direct на существующей строке: тот же контракт-strict разбор,
        // что и у глубины — класс конвейера не переключается по опечатке.
        let direct = parse_class_flag_arg(args, "direct")?;
        // Парность вердикта (#1837): вердикт описывает переход — легален
        // только в одном вызове со status, иначе громкий отказ (прецедент
        // owner_answer). Значение — из фиксированного набора; не-стринговый
        // мусор (true/1/{}) не читается молча как «нет вердикта» — громкий
        // отказ (прецедент automerge: последствия ключа не интерпретируются
        // по умолчанию); null — «не задано» (конвенция строк).
        let verdict_arg = args.get("verdict");
        let verdict = match verdict_arg {
            Some(v) if v.is_string() => match uwuwu_domain::ReviewVerdict::parse(
                v.as_str().expect("string checked above"),
            ) {
                Some(v) if status.is_some() => Some(v),
                Some(_) => {
                    return Err(
                        "verdict requires a status in the same edit — one call = transition + verdict"
                            .into(),
                    )
                }
                None => {
                    return Err(format!(
                        "unknown verdict «{}» — fixed set: approve | request_changes",
                        v.as_str().expect("string checked above")
                    ))
                }
            },
            Some(v) if !v.is_null() => {
                return Err(format!(
                    "verdict: expecting string, got {v} — a verdict-bearing transition is never interpreted silently"
                ))
            }
            _ => None,
        };
        // Текст ответа до мутации: после подтверждённого `edit` сервер
        // постит использованный ответ комментарием владельца (#2733).
        let answer_text = owner_answer.clone();
        let patch = uwuwu_usecase::TaskPatch {
            status: status.map(|s| uwuwu_usecase::parse_status(&s)),
            kind,
            branch: str_arg(args, "branch"),
            pr: str_arg(args, "pr"),
            priority: str_arg(args, "priority"),
            complexity: parse_complexity_arg(args)?,
            title: str_arg(args, "title"),
            automerge: args.get("automerge").and_then(|v| v.as_bool()),
            depth,
            direct,
            owner_answer,
            verdict,
        };
        if patch.is_empty() {
            return Err("empty patch: set at least one field".into());
        }
        // Честная квитанция статусной записи (#1437): confirmed — носитель
        // подтвердил свежим чтением; unverified — GitHub принял, применения
        // свежие чтения не показали (лаг листа / rate limit): success не
        // заявляется, агенту предписано контрольное чтение НОСИТЕЛЯ.
        let receipt = self
            .writer
            .edit(project, number, patch)
            .await
            .map_err(|e| e.to_string())?;
        let mut text = edit_receipt_text(number, &receipt);
        // #2733: использованный ответ — в ленту комментарием владельца
        // (гейт тот же, что у UI-пути #2395: любой Ok + не ignored +
        // непустой текст; повтор идемпотентен — used=false).
        if !receipt.owner_answer_ignored {
            if let Some(answer) = answer_text.as_deref().filter(|t| !t.trim().is_empty()) {
                text.push_str(
                    &self
                        .relay_owner_answer(number, answer, relay_identity.as_deref())
                        .await,
                );
            }
        }
        ok_text(text)
    }

    /// Релей использованного `owner_answer` в user-ленту (#2733):
    /// пост под актором `owner` (журнал `task_events` — актор владельца),
    /// сам хвост квитанции возвращает вызывающему; провал поста —
    /// предупреждение, не откат перехода (UC-58, fail-open).
    async fn relay_owner_answer(&self, number: u64, text: &str, identity: Option<&str>) -> String {
        match crate::board::scoped_actor(
            "owner",
            self.writer
                .post_owner_answer_comment(number, text, identity),
        )
        .await
        {
            Ok(posted) => {
                let id = posted
                    .database_id
                    .map(|id| format!("#{id} "))
                    .unwrap_or_default();
                format!(
                    "; owner_answer relayed to the feed as owner comment {id}(channel: {})",
                    uwuwu_usecase::channel_name(posted.channel)
                )
            }
            Err(e) => format!(
                "; warning: owner_answer was NOT relayed to the feed as a comment ({e}) \
                 — the status transition stands; post the owner word yourself"
            ),
        }
    }

    async fn task_claim(&self, args: &Value) -> Result<Value, String> {
        let number = need_number(args)?;
        let session = arg_str(args, "session");
        // валидация — в домене (SessionRef): мусорный id не заявка
        if uwuwu_domain::SessionRef::parse(&session).is_none() {
            return Err("session must be ses_… (a valid opencode id)".into());
        }
        self.writer
            .claim(number, &session, None)
            .await
            .map_err(|e| e.to_string())?;
        ok_text(format!("task #{number}: dev slot claimed by {session}"))
    }

    async fn task_comment(&self, args: &Value) -> Result<Value, String> {
        let number = need_number(args)?;
        let text = resolve_text(&self.blobs, args, "text", "text_blob")
            .await?
            .ok_or_else(|| text_source_error("text", "text_blob"))?;
        let reply = str_arg(args, "reply_to");
        let size = text.len();
        // Канал (#2399 UC-4): явный — строго; сессия — вывод по роли слота.
        let channel = match args.get("channel") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw)) if raw.trim().is_empty() => None,
            Some(Value::String(raw)) => Some(
                uwuwu_usecase::parse_channel_strict(raw).map_err(|e| format!("channel: {e}"))?,
            ),
            Some(v) => {
                return Err(format!(
                    "channel: expecting a channel name ({}), got {v}",
                    uwuwu_usecase::channel_enum_list()
                ))
            }
        };
        let session = arg_str(args, "session");
        let posted = self
            .writer
            .comment_in_channel(
                number,
                &text,
                reply.as_deref(),
                channel,
                if session.is_empty() {
                    None
                } else {
                    Some(session.as_str())
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        // Квитанция несёт database_id для reply_to и html_url (#2270);
        // node_id — верификация доставки внутри юзкейса, в текст не идёт.
        // Квитанция называет эффективный канал всегда (#2399 ревью):
        // вывелся ли он из сессии, цели ответа или дефолта.
        let mut receipt = format!("comment posted to #{number} ({size} bytes)");
        receipt.push_str(&format!(
            "; channel: {}",
            uwuwu_usecase::channel_name(posted.channel)
        ));
        match posted.database_id {
            Some(id) => receipt.push_str(&format!("; comment_id: {id}")),
            None => receipt.push_str("; comment_id: unavailable"),
        }
        if !posted.html_url.is_empty() {
            receipt.push_str(&format!("; url: {}", posted.html_url));
        }
        ok_text(receipt)
    }

    async fn task_ask(&self, project: &str, args: &Value) -> Result<Value, String> {
        let number = need_number(args)?;
        let text = resolve_text(&self.blobs, args, "text", "text_blob")
            .await?
            .ok_or_else(|| text_source_error("text", "text_blob"))?;
        let receipt = self
            .questions
            .ask(uwuwu_usecase::AskRequest {
                project,
                number,
                role: &arg_str(args, "role"),
                text: &text,
                session: &arg_str(args, "session"),
            })
            .await
            .map_err(|e| e.to_string())?;
        ok_text(receipt)
    }

    async fn task_answer(&self, project: &str, args: &Value) -> Result<Value, String> {
        let number = need_number(args)?;
        let text = resolve_text(&self.blobs, args, "text", "text_blob")
            .await?
            .ok_or_else(|| text_source_error("text", "text_blob"))?;
        let by = args.get("by").and_then(|v| v.as_str());
        let receipt = self
            .questions
            .answer(uwuwu_usecase::AnswerRequest {
                project,
                number,
                qid: &arg_str(args, "qid"),
                text: &text,
                session: &arg_str(args, "session"),
                by,
            })
            .await
            .map_err(|e| e.to_string())?;
        ok_text(receipt)
    }

    async fn task_close(&self, args: &Value) -> Result<Value, String> {
        let number = need_number(args)?;
        let np = args
            .get("not_planned")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        self.writer
            .close(number, np)
            .await
            .map_err(|e| e.to_string())?;
        ok_text(format!("task #{number} closed"))
    }

    async fn task_body(&self, project: &str, args: &Value) -> Result<Value, String> {
        let number = need_number(args)?;
        // «параметр отсутствует» ≠ «явно пустая строка» (#1572): Option-разбор
        // на границе; отказ с длиной носителя и рецептом строит юзкейс
        let body = resolve_text(&self.blobs, args, "body", "body_blob").await?;
        // confirm (#2624): осознанное проведение радикального сжатия
        // мимо гарда; без него гард отвечает отказом с длинами было/стало
        let confirm = args
            .get("confirm")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let receipt = self
            .writer
            .set_body(
                project,
                number,
                uwuwu_usecase::BodyWrite {
                    body: body.as_deref(),
                    confirm,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        // явная очистка названа актом (ревью #1572 Low): секционный путь
        // тот же акт зовёт «cleared»
        let mut msg = if receipt.body_size == 0 {
            format!(
                "body of #{number} cleared; 0 bytes; body_hash: {}",
                receipt.body_hash
            )
        } else {
            format!(
                "body of #{number} replaced; {} bytes; body_hash: {}",
                receipt.body_size, receipt.body_hash
            )
        };
        if !receipt.verified {
            msg.push_str(delivery_unverified_marker());
        }
        if receipt.confirmed {
            msg.push_str("; shrink passed with confirm: true");
        }
        ok_text(msg)
    }

    async fn task_body_section(&self, project: &str, args: &Value) -> Result<Value, String> {
        let number = need_number(args)?;
        let section = arg_str(args, "section");
        // Канал блоба (#2270, п. 7): ровно один источник, как у task_body.
        // Пустой inline очищает секцию осознанно; пустой/пробельный или
        // не-UTF-8 блоб отказывается в read_text до записи.
        let content = resolve_text(&self.blobs, args, "content", "content_blob").await?;
        let base_hash = arg_str(args, "base_hash");
        // confirm (#1409): осознанное проведение радикального сжатия мимо
        // гарда; без него гард отвечает отказом с длинами было/стало
        let confirm = args
            .get("confirm")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if section.trim().is_empty() {
            return Err("section is required (the section heading)".into());
        }
        if base_hash.trim().is_empty() {
            return Err("base_hash is required (body_hash from the fm of task_get)".into());
        }
        let report = self
            .writer
            .set_body_section(
                project,
                number,
                SectionWrite {
                    section: &section,
                    content: content.as_deref(),
                    base_hash: &base_hash,
                    confirm,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        ok_text(render_section_report(&section, &report))
    }

    async fn blob_put(&self, project: &str, args: &Value) -> Result<Value, String> {
        require_args(args, &["filename"])?;
        let number = optional_number(args)?;
        let target = BlobPlace {
            project: project.to_string(),
            task: number,
            filename: arg_str(args, "filename"),
        };
        let data_base64 = match args.get("data_base64") {
            None | Some(Value::Null) => return self.blob_put_reserve(&target),
            Some(Value::String(raw)) if !raw.trim().is_empty() => raw.trim(),
            Some(Value::String(_)) => {
                return Err("data_base64 is empty; omit it for the presigned PUT mode".into())
            }
            Some(_) => return Err("data_base64 must be a base64 string".into()),
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data_base64)
            .map_err(|e| format!("data_base64 does not decode: {e}"))?;
        let receipt = self
            .blobs
            .place(&target, &bytes)
            .await
            .map_err(|e| e.to_string())?;
        ok_text(format!(
            "key: {}\nURL (TTL {} s): {}\n{}; {} bytes",
            receipt.key,
            self.blobs.presign_ttl_secs(),
            receipt.url,
            receipt.content_type,
            receipt.size
        ))
    }

    fn blob_put_reserve(&self, target: &BlobPlace) -> Result<Value, String> {
        let receipt = self.blobs.reserve(target).map_err(|e| e.to_string())?;
        ok_text(format!(
            "key: {}\nPUT URL (TTL {} s; send Content-Type: {}): {}\n\
             URL (TTL {} s): {}\n\
             upload the bytes with curl from the shell; verify the GET URL before \
             writing the link, and reuse the key from this receipt",
            receipt.key,
            receipt.put_ttl_secs,
            receipt.content_type,
            receipt.put_url,
            self.blobs.presign_ttl_secs(),
            receipt.url
        ))
    }

    async fn blob_get(&self, args: &Value) -> Result<Value, String> {
        let raw = arg_str(args, "key");
        if raw.trim().is_empty() {
            return Err("key is required".into());
        }
        let key = uwuwu_domain::BlobKey::parse_read(raw.trim()).ok_or(
            "key must look like blobs/<project>/<task|misc>/<id>-<name> \
             or assets/<path of a migrated attachment>",
        )?;
        let url = self.blobs.fresh_url(&key).map_err(|e| e.to_string())?;
        ok_text(format!(
            "URL (TTL {} s): {url}\n(object existence is not checked — \
             the signature is local; replace the URL in the carrier with text tools)",
            self.blobs.presign_ttl_secs()
        ))
    }

    /// Квитанция готового вложения (#2374): id + вечный абсолютный URL.
    fn attachment_receipt_text(
        &self,
        id: &uwuwu_domain::AttachmentId,
        filename: &str,
        content_type: &str,
        size: Option<u64>,
    ) -> Result<Value, String> {
        let url = self.attachments.public_url(id).map_err(|e| e.to_string())?;
        let size_part = match size {
            Some(n) => format!("; {n} bytes"),
            None => String::new(),
        };
        ok_text(format!(
            "id: {}\nURL: {}\n{}; {}{}",
            id.as_str(),
            url,
            filename,
            content_type,
            size_part
        ))
    }

    fn attachment_id_arg(args: &Value) -> Result<uwuwu_domain::AttachmentId, String> {
        let raw = arg_str(args, "id");
        uwuwu_domain::AttachmentId::parse(raw.trim())
            .ok_or_else(|| format!("id «{raw}» is not an attachment uuid"))
    }

    async fn attachment_put(&self, project: &str, args: &Value) -> Result<Value, String> {
        require_args(args, &["filename"])?;
        // Номер задачи: проект резолвится по доске ДО записи байтов
        // (#2374 ревью Common-4): несуществующая задача или чужой проект —
        // отказ без объекта в бакете и строки под неверным проектом.
        if let Some(number) = optional_number(args)? {
            match self.tasks.card(project, number).await {
                Ok(_) => {}
                // MemoryHub и PG расходятся в виде отсутствия (NotFound vs
                // Board «нет»): оба — отказ ДО upload, объект не пишется.
                Err(e) => {
                    return Err(format!(
                        "task #{number} not found on board {project} or unreadable ({e}): attachment_put refused before upload (no object was written)"
                    ));
                }
            }
        }
        // Без публичной базы вечного URL нет: отказ до записи байтов.
        let probe = uwuwu_domain::AttachmentId::parse("3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b")
            .expect("static probe id");
        self.attachments
            .public_url(&probe)
            .map_err(|e| e.to_string())?;
        let number = optional_number(args)?;
        let filename = arg_str(args, "filename");
        let data_base64 = match args.get("data_base64") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw)) if !raw.trim().is_empty() => Some(raw.trim().to_string()),
            Some(Value::String(_)) => {
                return Err("data_base64 is empty; omit it for the reserve mode".into())
            }
            Some(_) => return Err("data_base64 must be a base64 string".into()),
        };
        match data_base64 {
            Some(raw) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&raw)
                    .map_err(|e| format!("data_base64 does not decode: {e}"))?;
                let receipt = self
                    .attachments
                    .place(&filename, &bytes, project, number, "agent")
                    .await
                    .map_err(|e| e.to_string())?;
                self.attachment_receipt_text(
                    &receipt.id,
                    &receipt.filename,
                    &receipt.content_type,
                    Some(receipt.size),
                )
            }
            None => {
                let size_hint = match args.get("size") {
                    None | Some(Value::Null) => Ok(None),
                    Some(v) => v
                        .as_u64()
                        .map(Some)
                        .ok_or("size must be a non-negative integer"),
                }?;
                let receipt = self
                    .attachments
                    .reserve(&filename, project, number, size_hint, "agent")
                    .await
                    .map_err(|e| e.to_string())?;
                let url = self
                    .attachments
                    .public_url(&receipt.id)
                    .map_err(|e| e.to_string())?;
                ok_text(format!(
                    "id: {}\nPUT URL (TTL {} s; send Content-Type: {}): {}\n\
                     URL: {}\n\
                     upload the bytes with curl from the shell, then call \
                     attachment_confirm with this id; the eternal URL answers \
                     404 until confirm succeeds",
                    receipt.id.as_str(),
                    receipt.put_ttl_secs,
                    receipt.content_type,
                    receipt.put_url,
                    url
                ))
            }
        }
    }

    async fn attachment_confirm(&self, args: &Value) -> Result<Value, String> {
        let id = Self::attachment_id_arg(args)?;
        let meta = self
            .attachments
            .confirm(&id)
            .await
            .map_err(|e| e.to_string())?;
        self.attachment_receipt_text(&meta.id, &meta.filename, &meta.content_type, meta.size)
    }

    async fn attachment_get(&self, args: &Value) -> Result<Value, String> {
        let id = Self::attachment_id_arg(args)?;
        let meta = self
            .attachments
            .meta(&id)
            .await
            .map_err(|e| e.to_string())?;
        let url = self
            .attachments
            .public_url(&id)
            .map_err(|e| e.to_string())?;
        let size_part = match meta.size {
            Some(n) => format!("; {n} bytes"),
            None => "; size unknown (not confirmed)".to_string(),
        };
        ok_text(format!(
            "id: {}\nURL: {}\n{}; {}{}\nstate: {}\nproject: {}\ntask: {}\ncomment: {}",
            meta.id.as_str(),
            url,
            meta.filename,
            meta.content_type,
            size_part,
            meta.state.as_str(),
            meta.project,
            meta.task_number.map_or("-".into(), |n| n.to_string()),
            meta.comment_id.map_or("-".into(), |n| n.to_string())
        ))
    }

    /// Секретный тул: project из аргумента обязателен, дефолт диспетчера
    /// ([api] default_project) не применяется — иначе запись молча уходит
    /// в бакет uwuwu (#1892 §1). Возвращает (project, key).
    fn secret_target(&self, args: &Value) -> Result<(String, uwuwu_domain::SecretKey), String> {
        let project = arg_str(args, "project").trim().to_string();
        if project.is_empty() {
            return Err("secret: project is required (no default)".into());
        }
        let raw_key = arg_str(args, "key");
        let key = uwuwu_usecase::SecretsUseCase::parse_key(&raw_key).map_err(|e| e.to_string())?;
        Ok((project, key))
    }

    /// Описание секрета из аргументов (#2593): отсутствует — None,
    /// строка — Some, прочее — громкий отказ до любой записи/резерва.
    fn secret_description(args: &Value) -> Result<Option<String>, String> {
        match args.get("description") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(desc)) => Ok(Some(desc.clone())),
            Some(other) => Err(format!(
                "secret_put: description expecting a string, got {other}"
            )),
        }
    }

    async fn secret_put(&self, args: &Value) -> Result<Value, String> {
        let (project, key) = self.secret_target(args)?;
        // #2621: нет value — файловый режим: резерв + presigned PUT,
        // байты уйдут curl'ом из shell мимо контекста модели.
        let raw_value = match args.get("value") {
            None | Some(Value::Null) => {
                let description = Self::secret_description(args)?;
                let receipt = self
                    .secrets
                    .reserve_upload(&project, &key, description)
                    .await
                    .map_err(|e| e.to_string())?;
                return ok_text(format!(
                    "id: {}\nPUT URL (TTL {} s; send Content-Type: {}): {}\n\
                     upload the bytes with curl from the shell, then call \
                     secret_confirm with this id, project and key; the \
                     reservation is one-time and expires with the URL TTL",
                    receipt.id, receipt.put_ttl_secs, receipt.content_type, receipt.put_url
                ));
            }
            Some(Value::String(raw)) => raw.as_str(),
            Some(_) => {
                return Err(
                    "secret_put: value must be a string, or omitted for the reserve mode".into(),
                )
            }
        };
        if raw_value.is_empty() {
            return Err("secret_put: value is empty (omit value for the reserve mode)".into());
        }
        let value = uwuwu_domain::SecretValue::new(raw_value.to_string());
        // #2593: без описания прежний put (описание не трогаем),
        // с ним — put_entry с метой.
        let description = Self::secret_description(args)?;
        let overwritten = match &description {
            None => self
                .secrets
                .put(&project, &key, &value)
                .await
                .map_err(|e| e.to_string())?,
            Some(desc) => {
                self.secrets
                    .put_entry(&project, &key, Some(&value), Some(desc))
                    .await
                    .map_err(|e| e.to_string())?
                    .0
            }
        };
        let reference = uwuwu_domain::secret_ref(&project, &key);
        if overwritten {
            ok_text(format!("secret overwritten: {reference}"))
        } else {
            ok_text(format!("secret created: {reference}"))
        }
    }

    /// Файловый режим, шаг 2 (#2621): project обязателен как везде в
    /// секретах; id и ключ обязаны совпасть с резервом (проверка —
    /// в юзкейсе). В квитанции — ссылка и размер, не значение.
    async fn secret_confirm(&self, args: &Value) -> Result<Value, String> {
        let (project, key) = self.secret_target(args)?;
        let id = arg_str(args, "id").trim().to_string();
        if id.is_empty() {
            return Err("secret_confirm: id is required (reservation id from \
                        the secret_put reserve receipt)"
                .into());
        }
        let receipt = self
            .secrets
            .confirm_upload(&project, &key, &id)
            .await
            .map_err(|e| e.to_string())?;
        let reference = uwuwu_domain::secret_ref(&project, &key);
        if receipt.overwritten {
            ok_text(format!(
                "secret overwritten: {reference} ({} bytes)",
                receipt.size
            ))
        } else {
            ok_text(format!(
                "secret created: {reference} ({} bytes)",
                receipt.size
            ))
        }
    }

    async fn secret_get(&self, args: &Value) -> Result<Value, String> {
        let (project, key) = self.secret_target(args)?;
        let found = self
            .secrets
            .get(&project, &key)
            .await
            .map_err(|e| e.to_string())?;
        match found {
            Some(value) => ok_text(value.as_str().to_string()),
            None => Err(format!(
                "ключ не найден: {}",
                uwuwu_domain::secret_ref(&project, &key)
            )),
        }
    }

    async fn secret_delete(&self, args: &Value) -> Result<Value, String> {
        let (project, key) = self.secret_target(args)?;
        let removed = self
            .secrets
            .delete(&project, &key)
            .await
            .map_err(|e| e.to_string())?;
        let reference = uwuwu_domain::secret_ref(&project, &key);
        if removed {
            ok_text(format!("secret deleted: {reference}"))
        } else {
            ok_text(format!("secret was absent: {reference}"))
        }
    }

    async fn secret_list(&self, args: &Value) -> Result<Value, String> {
        let project = arg_str(args, "project").trim().to_string();
        if project.is_empty() {
            return Err("secret: project is required (no default)".into());
        }
        let keys = self
            .secrets
            .list_keys(&project)
            .await
            .map_err(|e| e.to_string())?;
        if keys.is_empty() {
            return ok_text(format!("no secrets in project {project}"));
        }
        ok_text(
            keys.iter()
                .map(|k| k.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }
}

/// Текст квитанции `task_edit`: подтверждение носителя честно, а
/// вердикт без смены статуса не выдаётся за переход (#1967).
fn edit_receipt_text(number: u64, receipt: &uwuwu_usecase::EditReceipt) -> String {
    let mut text = if receipt.verdict_without_transition {
        format!("task #{number}: status did not change — a verdict needs a status transition")
    } else {
        match &receipt.status {
            Some(uwuwu_usecase::StatusDelivery::Confirmed { actual }) => {
                format!("task #{number} updated, carrier confirms: \"{actual}\"")
            }
            Some(uwuwu_usecase::StatusDelivery::Unverified { reason }) => format!(
                "task #{number}: status accepted by GitHub, carrier read did NOT confirm \
                 ({reason}) — verify the CARRIER (gh, board) yourself, do not retry blindly"
            ),
            None => format!("task #{number} updated"),
        }
    };
    if receipt.owner_answer_ignored {
        text.push_str("; owner_answer ignored: no owner-word transition was made (not Needs attention → source stage, not Review → In Progress, not Deleted); not relayed — if the owner word is not in the feed yet, record it yourself");
    }
    text
}

fn view_err(e: uwuwu_usecase::ViewError) -> String {
    e.to_string()
}

/// Перечень типов канона для дескрипторов и текстов отказов: один
/// источник с валидацией (пин enum-паритета — зеркало #1298).
fn type_enum_list() -> String {
    uwuwu_usecase::TASK_TYPES
        .iter()
        .map(|t| uwuwu_usecase::task_type_name(*t))
        .collect::<Vec<_>>()
        .join("|")
}

/// Разбор аргумента `type` (create/edit, #1271): пусто — None, мусор —
/// громкий отказ с канонным перечнем до мутаций доски. Слитый тип
/// `legacy` (#2163) получает рецепт замены, а не общий «unknown».
fn parse_type_arg(raw: &str) -> Result<Option<uwuwu_domain::TaskType>, String> {
    if raw.is_empty() {
        return Ok(None);
    }
    uwuwu_usecase::parse_task_type(raw).map(Some).ok_or_else(|| {
        if raw.trim().eq_ignore_ascii_case("legacy") {
            "type «legacy» is retired (#2163) — merged into refactoring: send type: \"refactoring\" (sunset/removal of legacy code is a refactoring)".to_string()
        } else {
            format!("unknown type «{raw}»: {}", type_enum_list())
        }
    })
}

/// Разбор аргумента `depth` (create/edit, #2163): отсутствие/null — None
/// (ячейка не трогается), не-строка и неканоническая строка — громкий
/// отказ до мутаций доски. Русские формы принимает тот же strict-парсер.
fn parse_depth_arg(args: &Value) -> Result<Option<uwuwu_domain::Depth>, String> {
    let raw = match args.get("depth") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(raw)) => raw,
        Some(other) => {
            return Err(format!(
                "depth: expecting string (full|lite|fast), got {other} — no silent default"
            ))
        }
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    uwuwu_usecase::parse_depth_strict(raw)
        .map(Some)
        .map_err(|error| format!("depth: {error}"))
}

/// Разбор аргумента `complexity` (create/edit, #1689): отсутствие/null —
/// None, не-строка и неканоническая строка — громкий отказ до мутаций доски.
fn parse_complexity_arg(args: &Value) -> Result<Option<String>, String> {
    let raw = match args.get("complexity") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(raw)) => raw,
        Some(other) => {
            return Err(format!(
                "complexity: expecting string (regular|high|low), got {other} — no silent default"
            ))
        }
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    uwuwu_usecase::parse_complexity_strict(raw)
        .map(|c| Some(uwuwu_usecase::complexity_name(c).to_string()))
        .map_err(|error| format!("complexity: {error}"))
}

/// Разбор флага класса на task_edit (direct #1357): отсутствие/null —
/// None, boolean — новое состояние класса, мусор — громкий отказ до
/// мутаций (класс конвейера не переключается по опечатке).
fn parse_class_flag_arg(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(v)) => Ok(Some(*v)),
        Some(other) => Err(format!(
            "{key}: expecting boolean, got {other} — a class change is never interpreted silently"
        )),
    }
}

/// Значение строкового аргумента: отсутствующий или не-строковый — пустая строка.
/// Учёт ранов одной строкой для `cron_list`/`cron_get` (#2828, #3254):
/// last fire + fails; причина последнего отказа и потерянная плановая
/// минута — отдельными слотами, видны дольше периодических причин.
fn cron_accounting(row: &uwuwu_usecase::CronRow) -> String {
    let fire = row
        .last_fire_ms
        .map(uwuwu_usecase::jst_stamp)
        .unwrap_or_else(|| "never".into());
    let last_fail = match (&row.last_fail_ms, &row.last_fail_reason) {
        (Some(ms), Some(reason)) => {
            format!(" · last fail {} ({reason})", uwuwu_usecase::jst_stamp(*ms))
        }
        (Some(ms), None) => format!(" · last fail {}", uwuwu_usecase::jst_stamp(*ms)),
        _ => String::new(),
    };
    let last_miss = match (&row.last_miss_ms, &row.last_miss_reason) {
        (Some(ms), Some(reason)) => {
            format!(" · last miss {} ({reason})", uwuwu_usecase::jst_stamp(*ms))
        }
        (Some(ms), None) => format!(" · last miss {}", uwuwu_usecase::jst_stamp(*ms)),
        _ => String::new(),
    };
    format!(
        "last fire {fire} · fails {}{last_fail}{last_miss}",
        row.fails
    )
}

fn arg_str(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

/// Громкий отказ, если хоть один из перечисленных строковых аргументов пуст.
fn require_args(args: &Value, keys: &[&str]) -> Result<(), String> {
    let all_filled = keys.iter().all(|k| !arg_str(args, k).is_empty());
    if all_filled {
        return Ok(());
    }
    let verb = if keys.len() == 1 { "is" } else { "are" };
    Err(format!("{} {} required", keys.join(" and "), verb))
}

/// message из аргументов или дефолт (например, «append: слаг»).
fn message_or(args: &Value, fallback: String) -> String {
    let given = arg_str(args, "message");
    if given.is_empty() {
        fallback
    } else {
        given
    }
}

/// Единое событие деградации слаг-гарда (#1697): имя стабильно, причина —
/// поле. Ошибка связывается, а не глушится.
fn log_slug_guard_degraded(tool: &str, slug: &str, reason: &str, error: &impl std::fmt::Display) {
    tracing::warn!(
        event = "slug_guard.degraded",
        tool,
        slug,
        reason,
        error = %error,
        "collision checks skipped"
    );
}

/// Приписка квитанции: причина деградации — та, что действительно сработала.
fn degraded_clause(degraded: Option<&'static str>) -> String {
    match degraded {
        Some(reason) => format!(" — slug-guard degraded: collision checks skipped ({reason})"),
        None => String::new(),
    }
}

/// Слаг-гард (#1613): слаг, вырожденный после санитайза, — отказ входа.
fn empty_slug_error() -> String {
    "slug is required (nothing left after sanitization)".into()
}

/// Кандидаты отказа по отсутствующему доку: суффиксные плюс redirect
/// по последнему сегменту (#2722, смена префикса при мигрировавшем
/// имени), без дублей между списками. Дерево best-effort — сбой
/// деградирует отказ к форме без кандидатов, не к записи.
async fn missing_candidates_best_effort(
    wiki: &dyn uwuwu_usecase::WikiRepo,
    slug: &str,
    tool: &str,
) -> (Vec<String>, Vec<String>) {
    match wiki.list_docs("").await {
        Ok(live) => {
            let suffix = slug_guard::suffix_candidates(slug, &live);
            let migrated = slug_guard::last_segment_candidates(slug, &live)
                .into_iter()
                .filter(|c| !suffix.contains(c))
                .collect();
            (suffix, migrated)
        }
        Err(e) => {
            log_slug_guard_degraded(tool, slug, "tree unavailable", &e);
            (Vec::new(), Vec::new())
        }
    }
}

/// Строка-кандидаты отказов по отсутствующему доку (#2722).
fn missing_candidates_clause(suffix: &[String], migrated: &[String]) -> String {
    let mut out = String::new();
    if !suffix.is_empty() {
        out.push_str(&format!("; suffix candidates: {}", suffix.join(", ")));
    }
    if !migrated.is_empty() {
        out.push_str(&format!("; possibly migrated: {}", migrated.join(", ")));
    }
    out
}

/// Число строк дока для квитанции (#2270): пустой док — 0 строк.
fn doc_lines(content: &str) -> usize {
    if content.is_empty() {
        0
    } else {
        content.lines().count()
    }
}

/// Отказ docs_edit по отсутствующему доку: по образцу docs_append
/// (имя ветки + кандидаты суффикса и миграции), создание — только docs_write.
fn edit_missing_error(slug: &str, suffix: &[String], migrated: &[String]) -> String {
    format!(
        "refused: edit-nonexistent — doc «{slug}» does not exist; create it via docs_write{}",
        missing_candidates_clause(suffix, migrated)
    )
}

/// Отказ append-nonexistent (#1613, развилка Б): имя ветки + строка-
/// лекарство (детерминированный мост: создание — только docs_write)
/// + кандидаты суффикса и миграции (#2722), если нашлись.
fn append_missing_error(slug: &str, suffix: &[String], migrated: &[String]) -> String {
    format!(
        "refused: append-nonexistent — doc «{slug}» does not exist; create it via docs_write{}",
        missing_candidates_clause(suffix, migrated)
    )
}

/// Отказ root-prefix (#1613): имя ветки + факт ветки (для одно-сегментного
/// таргета — файл в корне вики, корень держит только папки; для
/// много-сегментного — вне канонического набора) + кандидаты суффикса.
fn root_prefix_error(slug: &str, candidates: &[String]) -> String {
    let roots = slug_guard::root_folders().join(", ");
    let fact = if slug.contains('/') {
        format!("refused: root-prefix — «{slug}» is outside the wiki root ({roots})")
    } else {
        format!(
            "refused: root-prefix — «{slug}» would be a file in the wiki root; the root holds folders only ({roots})"
        )
    };
    if candidates.is_empty() {
        fact
    } else {
        format!("{fact}; suffix candidates: {}", candidates.join(", "))
    }
}

/// Отказ parent-collision (#1613): живой файл без детей на пути таргета.
fn parent_collision_error(parent: &str) -> String {
    format!(
        "refused: parent-collision — «{parent}» is a live doc (file, not a folder); pick another slug"
    )
}

/// Отказ suffix-collision (#1613): живой док с совпавшим путём-хвостом.
fn suffix_collision_error(slug: &str, candidates: &[String]) -> String {
    format!(
        "refused: suffix-collision — «{slug}» collides with live docs: {}; write with the full slug or a distinct name",
        candidates.join(", ")
    )
}

/// Квитанция удаления (#1658): ветка, бэкап, пост-проверка, тёзки.
fn delete_receipt_text(
    receipt: &DeleteReceipt,
    degraded: Option<&'static str>,
    ttl_secs: u64,
) -> String {
    let mut out = format!(
        "deleted: «{}» (path {}, version {}, revision {})",
        receipt.slug, receipt.path, receipt.old_blob_sha, receipt.commit_sha
    );
    out.push_str(&format!(
        "\nbackup: {} (presigned GET: {}, TTL {} s)",
        receipt.backup_key, receipt.backup_url, ttl_secs
    ));
    let check = match &receipt.post_check {
        PostCheck::ConfirmedAbsent => format!("absent at revision {}", receipt.commit_sha),
        PostCheck::Disagreement(reason) => {
            format!("⚠ disagreement — {reason}; verify before retry")
        }
        PostCheck::Unverified(reason) => format!("⚠ unverified — {reason}; verify before retry"),
    };
    out.push_str(&format!("\npost-check: {check}"));
    if !receipt.suffix_twins.is_empty() {
        out.push_str(&format!(
            "\nsuffix twins: {}",
            receipt.suffix_twins.join(", ")
        ));
    }
    if let Some(reason) = degraded {
        out.push_str(&format!(
            "\nslug-guard degraded: collision checks skipped ({reason})"
        ));
    }
    out
}

/// Отсутствующий док: честная ветка `absent`, без мутации и бэкапа.
fn delete_absent_error(slug: &str, candidates: &[String]) -> String {
    let mut out = format!("absent: doc «{slug}» does not exist (no backup, no mutation)");
    if !candidates.is_empty() {
        out.push_str(&format!("; suffix candidates: {}", candidates.join(", ")));
    }
    out
}

/// #2789: идентичность вызывающего для релея `owner_answer` — источник
/// по классу клиента, как различает транспорт (#2682/#2605): фабрика
/// предъявляет аргумент `session` (форма `SessionRef::parse`; при
/// наличном `owner_answer` без валидной — громкий отказ ДО мутации,
/// гейт по наличию); внешний клиент — снимок транспорта
/// (`oauth:<имя>`), аргумент не читается; без обоих источников —
/// идентичности нет.
fn edit_relay_identity(
    number: u64,
    has_owner_answer: bool,
    session_arg: Option<&str>,
) -> Result<Option<String>, String> {
    if uwuwu_usecase::comment_factory_client() {
        let valid = session_arg
            .and_then(uwuwu_domain::SessionRef::parse)
            .map(|r| r.as_str().to_string());
        if has_owner_answer && valid.is_none() {
            tracing::warn!(
                event = "edit.session_required",
                number,
                "task_edit фабричного клиента с owner_answer без валидной session отклонён (#2789)"
            );
            return Err(format!(
                "task_edit #{number}: `session` is required for factory-client edits \
                 carrying `owner_answer` (#2789): pass the literal session id from your \
                 spawn prompt or take it from the shell `echo $OPENCODE_SESSION_ID` — \
                 the edit was refused before writing"
            ));
        }
        Ok(valid)
    } else {
        Ok(uwuwu_usecase::comment_oauth_author()
            .filter(|name| !name.trim().is_empty())
            .map(|name| format!("oauth:{name}")))
    }
}

/// Отказы записи: имя ветки и причина — без ретрая и без тихого успеха.
fn write_refusal_error(error: &UsecaseError) -> String {
    match error {
        UsecaseError::RaceRef(reason) => format!(
            "refused: race-ref — {reason}; the write was NOT retried, verify before repeating"
        ),
        UsecaseError::PrecheckUnavailable(reason) => {
            format!("refused: precheck-unavailable — {reason}; no write was committed")
        }
        other => other.to_string(),
    }
}

/// Отказы удаления: имя ветки и причина, без повторной мутации.
fn delete_refusal_error(error: &UsecaseError) -> String {
    match error {
        UsecaseError::DocReadFailed(reason) => format!("refused: read-failed — {reason}"),
        UsecaseError::BackupFailed(reason) => format!("refused: backup-failed — {reason}"),
        UsecaseError::RaceRef(reason) => format!(
            "refused: race-ref — {reason}; the delete was NOT retried, verify before repeating; any backup is for the read version only"
        ),
        UsecaseError::DocAbsentAtRef(reason) => format!("absent-at-ref: {reason}"),
        UsecaseError::PrecheckUnavailable(reason) => format!(
            "refused: precheck-unavailable — {reason}; no delete was committed; the backup, if any, is for the read version only"
        ),
        UsecaseError::DocAbsent(reason) => {
            format!("absent: doc «{reason}» does not exist (no backup, no mutation)")
        }
        other => other.to_string(),
    }
}

fn str_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

fn need_number(args: &Value) -> Result<u64, String> {
    args.get("number")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .ok_or("number is required (an integer)".to_string())
}

/// Опциональный number: отсутствует/null → None, мусор — громкий отказ.
fn optional_number(args: &Value) -> Result<Option<u64>, String> {
    match args.get("number") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            .map(Some)
            .ok_or("number must be an integer".to_string()),
    }
}

/// Бюджет ожидания `pr_status` (#2439): целое 0..=300, дефолт 0
/// (snapshot); вне диапазона или не целое — громкий отказ.
fn parse_wait_secs(args: &Value) -> Result<u64, String> {
    match args.get("wait_secs") {
        None | Some(Value::Null) => Ok(0),
        Some(v) => v
            .as_u64()
            .filter(|w| *w <= 300)
            .ok_or_else(|| "wait_secs must be an integer in 0..=300".to_string()),
    }
}

/// Сколько спать до перепробы внутри бюджета `pr_status` (#2439):
/// Pending — pending TTL кэша (#2623); Deferred с reset — до reset; Deferred с
/// retry-after — эти секунды. Snapshot (wait_secs=0) — никогда.
fn deferred_or_pending_wait(
    state: uwuwu_usecase::PrState,
    wait_secs: u64,
    ttl: std::time::Duration,
) -> Option<std::time::Duration> {
    use uwuwu_usecase::PrState;
    if wait_secs == 0 {
        return None;
    }
    match state {
        PrState::Pending => Some(ttl),
        PrState::Deferred {
            reset_epoch: Some(epoch),
            ..
        } => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            let remain = epoch - now;
            (remain > 0).then(|| std::time::Duration::from_secs(remain as u64))
        }
        PrState::Deferred {
            retry_after_secs: Some(secs),
            ..
        } => Some(std::time::Duration::from_secs(secs)),
        _ => None,
    }
}

/// Вендор ответа `pr_status` (#2439): строгий парс probe.url/ячейки
/// теми же функциями роутера; веточная проба без URL — github,
/// отсутствие PR — none.
fn pr_vendor(cell_url: Option<&str>, probe_url: Option<&str>, has_branch: bool) -> &'static str {
    let url = probe_url.or(cell_url).filter(|u| !u.is_empty());
    if let Some(u) = url {
        if crate::gitea::parse_gitea_pr_url(u).is_some() {
            return "gitea";
        }
        if crate::github::parse_pr_url(u).is_some() {
            return "github";
        }
        if uwuwu_domain::PrUrl::parse(u).is_some_and(|x| x.is_pull()) {
            return "foreign";
        }
    }
    if has_branch {
        "github"
    } else {
        "none"
    }
}

/// Метаданные пробы для рендера `pr_status` (#2439).
struct PrStatusMeta {
    cached: bool,
    probed_at: i64,
    wait_exhausted: bool,
}

/// Рендер ответа `pr_status` (#2439): компактный JSON одной строкой.
/// Матрица полей Deferred — по классам отказа; пустой обоих полей
/// вариант деградирует в текст, а не падает.
fn render_pr_status(
    number: u64,
    project: &str,
    probe: &uwuwu_usecase::PrProbe,
    vendor: &str,
    meta: PrStatusMeta,
) -> String {
    let PrStatusMeta {
        cached,
        probed_at,
        wait_exhausted,
    } = meta;
    use uwuwu_usecase::PrState;
    let state_name = match &probe.state {
        PrState::Missing => "missing",
        PrState::Foreign => "foreign",
        PrState::Pending => "pending",
        PrState::Deferred { .. } => "deferred",
        PrState::Open { .. } => "open",
        PrState::Merged => "merged",
        PrState::Closed { .. } => "closed",
    };
    let mut out = json!({
        "number": number,
        "project": project,
        "pr_url": probe.url,
        // #2673: голова PR как в пробе (string) или null, когда проба её
        // не несёт; поле присутствует всегда — финальная сверка #2667
        // идёт через снимок, не через shell gh/gt.
        "head_sha": probe.head_sha,
        "state": state_name,
        "vendor": vendor,
        "cached": cached,
        "probed_at": probed_at,
        "wait_exhausted": wait_exhausted,
    });
    let obj = out.as_object_mut().expect("object");
    match &probe.state {
        PrState::Open {
            mergeable,
            ci_green,
            ci_verified,
            base_fresh,
        } => {
            obj.insert("mergeable".into(), json!(mergeable));
            // #2619: проводной ci_green — только верифицированный
            // зелёный; неверифицированный вердикт (ci_verified=false:
            // Gitea/ADR-112 либо GitHub #2725) зелёным не отдаётся,
            // иначе pending-кеш читался как успех.
            obj.insert("ci_green".into(), json!(*ci_green && *ci_verified));
            obj.insert("ci_verified".into(), json!(ci_verified));
            obj.insert("base_fresh".into(), json!(base_fresh));
        }
        PrState::Deferred {
            reset_epoch,
            retry_after_secs,
        } => {
            obj.insert("reset_epoch".into(), json!(reset_epoch));
            obj.insert("retry_after_secs".into(), json!(retry_after_secs));
            let text = match (*reset_epoch, *retry_after_secs) {
                (Some(epoch), _) => crate::gherr::format_reset(epoch, chrono::Utc::now()),
                (None, Some(secs)) => format!(
                    "retry after {secs}s ({})",
                    uwuwu_usecase::humanize_retry_secs(secs)
                ),
                (None, None) => "deferred, reset unknown".to_string(),
            };
            obj.insert("reset_text".into(), json!(text));
        }
        _ => {}
    }
    serde_json::to_string(&out).unwrap_or_default()
}

/// Квитанция секционной правки для агента: исход + длины было/стало по
/// телу и по секции (#1409: сверка без второго GET) + новое тело
/// (хэш/размер). Компактно — полное тело не возвращается (сознательное
/// сужение #1152: возврат больших тел убивал бы экономию секционного пути).
fn render_section_report(section: &str, report: &uwuwu_usecase::SectionEditReport) -> String {
    use uwuwu_usecase::SectionAction;
    let mut verdict = match (report.action, report.cleared) {
        (SectionAction::Replaced, true) => format!("section «{section}» cleared"),
        (SectionAction::Replaced, false) => format!("section «{section}» replaced"),
        (SectionAction::Appended, _) => format!("section «{section}» appended at the end"),
    };
    if report.duplicates_removed > 0 {
        verdict.push_str(&format!(
            " (×{} duplicates removed)",
            report.duplicates_removed
        ));
    }
    // Две разные величины: дубли старого тела и ведущая копия заголовка
    // из переданного content (фасттрек #2157) — числа не смешиваются.
    if report.leading_headings_stripped > 0 {
        verdict.push_str(&format!(
            " (leading heading stripped ×{})",
            report.leading_headings_stripped
        ));
    }
    let mut out = format!(
        "{verdict}; body {} bytes (was {}); section {} bytes (was {}); body_hash: {}{}",
        report.body_size,
        report.body_was,
        report.section_now,
        report.section_was,
        report.body_hash,
        if report.verified {
            String::new()
        } else {
            delivery_unverified_marker().to_string()
        }
    );
    if report.confirmed {
        out.push_str("; shrink passed with confirm: true");
    }
    out
}

/// Разбор history-аргументов task_get (#2270): history выключена по
/// умолчанию; after — RFC3339-метка editedAt, граница исключительная;
/// limit 1..=50 (дефолт 20). Валидация только при history: true.
fn parse_history_args(args: &Value) -> Result<(bool, u64, usize), String> {
    let history = match args.get("history") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) | None => false,
        Some(other) => {
            return Err(format!(
                "history: expecting boolean, got {other} — the mode is never interpreted silently"
            ));
        }
    };
    if !history {
        return Ok((false, 0, 20));
    }
    let after_raw = arg_str(args, "after");
    let after_ms = if after_raw.is_empty() {
        0
    } else {
        chrono::DateTime::parse_from_rfc3339(&after_raw)
            .map(|t| t.timestamp_millis().max(0) as u64)
            .map_err(|e| {
                format!("after: expected an RFC3339 editedAt timestamp, got «{after_raw}»: {e}")
            })?
    };
    let limit = match args.get("limit") {
        None | Some(Value::Null) => 20,
        Some(v) => {
            let raw = v
                .as_i64()
                .ok_or_else(|| format!("limit: expecting integer 1..=50, got {v}"))?;
            if !(1..=50).contains(&raw) {
                return Err(format!(
                    "limit: {raw} is outside 1..=50 — the cap bounds the GraphQL quota per call"
                ));
            }
            raw as usize
        }
    };
    Ok((true, after_ms, limit))
}

/// Разбор окна комментариев task_get (#2331): comments_offset —
/// сколько новейших пропустить от свежего края (дефолт 0);
/// comments_limit — размер показанного окна (дефолт card_comments,
/// диапазон 1..=50 по образцу окна истории). Конец окна
/// (offset+limit) глубже COMMENTS_WINDOW_CAP — громкий отказ с
/// границами: молчаливая обрезка ленты запрещена (NFT-1).
fn parse_comments_args(
    args: &Value,
) -> Result<(usize, usize, Option<uwuwu_usecase::CommentChannel>), String> {
    // Фильтр канала (#2399 UC-4): строгое имя; пусто — вся лента.
    let channel = match args.get("comments_channel") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) if raw.trim().is_empty() => None,
        Some(Value::String(raw)) => Some(
            uwuwu_usecase::parse_channel_strict(raw)
                .map_err(|e| format!("comments_channel: {e}"))?,
        ),
        Some(v) => {
            return Err(format!(
                "comments_channel: expecting a channel name ({}), got {v}",
                uwuwu_usecase::channel_enum_list()
            ))
        }
    };
    let offset = match args.get("comments_offset") {
        None | Some(Value::Null) => 0usize,
        Some(v) => {
            let raw = v
                .as_i64()
                .ok_or_else(|| format!("comments_offset: expecting integer >= 0, got {v}"))?;
            if raw < 0 {
                return Err(format!(
                    "comments_offset: {raw} is outside >= 0 — the window counts \
                     newest-first from the fresh edge"
                ));
            }
            raw as usize
        }
    };
    let limit = match args.get("comments_limit") {
        None | Some(Value::Null) => uwuwu_usecase::runtime_values::card_comments(),
        Some(v) => {
            let raw = v.as_i64().ok_or_else(|| {
                format!(
                    "comments_limit: expecting integer 1..={}, got {v}",
                    uwuwu_usecase::COMMENTS_LIMIT_MAX
                )
            })?;
            if !(1..=uwuwu_usecase::COMMENTS_LIMIT_MAX as i64).contains(&raw) {
                return Err(format!(
                    "comments_limit: {raw} is outside 1..={} — page the window in steps \
                     of at most {} comments",
                    uwuwu_usecase::COMMENTS_LIMIT_MAX,
                    uwuwu_usecase::COMMENTS_LIMIT_MAX
                ));
            }
            raw as usize
        }
    };
    let end = offset.saturating_add(limit);
    if end > uwuwu_usecase::COMMENTS_WINDOW_CAP {
        return Err(format!(
            "comments window end {end} (comments_offset {offset} + comments_limit \
             {limit}) is outside the scan cap {} — page in steps keeping \
             offset+limit <= {}; older comments beyond the cap are refused \
             loudly, never silently truncated",
            uwuwu_usecase::COMMENTS_WINDOW_CAP,
            uwuwu_usecase::COMMENTS_WINDOW_CAP
        ));
    }
    Ok((offset, limit, channel))
}

/// Маркер деградированной квитанции (#1331): контрольное чтение носителя
/// не состоялось — hash/размер от отправленного, ретрай мутации запрещён.
/// Единая точка текста для task_body и секционного отчёта.
fn delivery_unverified_marker() -> &'static str {
    "; ⚠ delivery not confirmed by a control read (carrier not read) — \
     retrying the mutation is forbidden, verify via task_get"
}

fn ok_text(text: String) -> Result<Value, String> {
    Ok(json!([{ "type": "text", "text": text }]))
}

/// null = «нет значения» в JSON-rows task_list (#1604): Empty-варианты
/// статуса и приоритета — null, а не пустая строка/мусорное имя
/// (канон native-null хвоста #1271; поля присутствуют всегда).
/// Имена — из словаря MCP-поверхности (naming), не из Debug-формы:
/// переименование варианта энума не меняет wire-значение.
fn status_cell(status: uwuwu_domain::Status) -> Value {
    match status {
        uwuwu_domain::Status::Empty => Value::Null,
        known => json!(uwuwu_usecase::status_name(known)),
    }
}

fn priority_cell(priority: uwuwu_domain::Priority) -> Value {
    match priority {
        uwuwu_domain::Priority::Empty => Value::Null,
        known => json!(uwuwu_usecase::priority_name(known)),
    }
}

/// Метка коммента в выводе task_get (#1432): created_ms → ISO 8601 UTC
/// (формат-контракт для тайминг-разборов агентов). ms вне часов chrono
/// (в т.ч. > i64::MAX — до приведения типов) — «—» по конвенции пустых ячеек.
fn iso_utc_stamp(ms: u64) -> String {
    if ms > i64::MAX as u64 {
        return "—".into();
    }
    chrono::DateTime::from_timestamp_millis(ms as i64)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| "—".into())
}

/// Ключ подтверждения гейта формы записи (uwuwu#3145): текст о самом
/// правиле NFT-1 вне кода проходит только с ним.
fn confirm_verbatim_prop() -> Value {
    string(
        "true — the text is about the verbatim rule itself: verbatim-form hits are \
            confirmed and the receipt names it; default false (a hit is refused)",
    )
}

fn tool(name: &str, description: &str, input_schema: Value) -> Value {
    json!({ "name": name, "description": description, "inputSchema": input_schema })
}

fn object(props: Value) -> Value {
    json!({ "type": "object", "properties": props, "required": [] })
}

fn string(desc: &str) -> Value {
    json!({ "type": "string", "description": desc })
}

fn integer(desc: &str) -> Value {
    json!({ "type": "integer", "description": desc })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_and_priority_cells_map_empty_to_null() {
        assert_eq!(status_cell(uwuwu_domain::Status::Empty), Value::Null);
        assert_eq!(
            status_cell(uwuwu_domain::Status::NeedsAttention),
            json!("Needs attention")
        );
        assert_eq!(priority_cell(uwuwu_domain::Priority::Empty), Value::Null);
        assert_eq!(priority_cell(uwuwu_domain::Priority::High), json!("high"));
        assert_eq!(
            priority_cell(uwuwu_domain::Priority::Medium),
            json!("medium")
        );
    }

    #[test]
    fn iso_utc_stamp_renders_iso8601_utc() {
        // Типичный created_ms: ровно YYYY-MM-DDTHH:MM:SSZ (контракт
        // тайминг-разборов дримера, #1432).
        assert_eq!(iso_utc_stamp(1_795_171_645_570), "2026-11-20T10:47:25Z");
        // Нижняя граница эпохи — валидная метка, не «—».
        assert_eq!(iso_utc_stamp(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn iso_utc_stamp_degrades_to_dash_outside_chrono_hours() {
        // Гард стоит ДО приведения типов: значения > i64::MAX не
        // заворачиваются в отрицательные (валидно-выглядящая 1969-метка),
        // а честно дают пустую ячейку. Чувствительное значение — верхний
        // край u64: без гарда `u64::MAX as i64 = -1` → 1969-12-31T23:59:59Z.
        assert_eq!(iso_utc_stamp(u64::MAX), "—");
        assert_eq!(iso_utc_stamp(i64::MAX as u64 + 1), "—");
        // i64::MAX мс — вне часов chrono (from_timestamp_millis → None).
        assert_eq!(iso_utc_stamp(i64::MAX as u64), "—");
    }

    #[test]
    fn section_receipt_names_stripped_leading_heading_separately_from_duplicates() {
        let report = uwuwu_usecase::SectionEditReport {
            action: uwuwu_usecase::SectionAction::Replaced,
            duplicates_removed: 1,
            leading_headings_stripped: 2,
            cleared: false,
            body_was: 100,
            body_size: 90,
            section_was: 50,
            section_now: 40,
            confirmed: false,
            body_hash: "0123456789abcdef".into(),
            verified: true,
        };
        let text = render_section_report("### Срезы", &report);
        assert!(text.contains("(×1 duplicates removed)"), "{text}");
        assert!(text.contains("(leading heading stripped ×2)"), "{text}");
    }

    #[test]
    fn descriptors_are_the_real_surface() {
        let list = tool_descriptors();
        let names: Vec<&str> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        for expected in [
            "task_list",
            "task_get",
            "task_claim",
            "task_create",
            "task_edit",
            "task_comment",
            "task_ask",
            "task_answer",
            "task_close",
            "task_body",
            "task_body_section",
            "blob_put",
            "blob_get",
            "docs_ls",
            "docs_read",
            "docs_grep",
            "docs_export_fences",
            "docs_write",
            "docs_append",
            "docs_delete",
            "person_show",
            "goal_list",
            "projects",
            "search",
            "cron_list",
            "session_export",
        ] {
            assert!(names.contains(&expected), "нет инструмента {expected}");
        }
        assert_eq!(names.len(), 42, "контракт поверхности: {names:?}");
        // Кросс-пин синхронизации со стенд-тестом каталога (#2643):
        // mcp_2270_stand_e2e в e2e-matrix.txt — tier full, на PR
        // бегают только smoke, поэтому пина счётчика на проводе
        // PR-CI не видит: добавление secret_confirm (#2621) подняло
        // каталог до 36 и красный всплыл только на master-push;
        // cron-тулы (#3254) подняли до 40, role_prompt (#3250) — до 41.
        // Юнит-пин обязан держать значение стенда равным поверхности.
        // Берём последнее вхождение литерала: assert — последний
        // носитель, комментарии о пине обычно раньше него (Low #2643).
        let stand_path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mcp_2270_stand_e2e.rs");
        let stand_src = std::fs::read_to_string(stand_path)
            .unwrap_or_else(|e| panic!("стенд-тест каталога читается ({stand_path}): {e}"));
        let pin_tail = stand_src
            .rsplit("tools.len(), ")
            .next()
            .expect("пин счётчика каталога в стенде");
        let stand_len: usize = pin_tail
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse()
            .expect("пин счётчика стенда — число");
        assert_eq!(
            stand_len,
            names.len(),
            "пин каталога в mcp_2270_stand_e2e.rs отстаёт от поверхности"
        );
    }

    /// Пин консистентности Common-2 (ревью #1572): allow-list гарда
    /// выводится из дескрипторов — единый носитель контракта. Тест ловит
    /// дрейф ключей («ключ в схеме, гард отвергает» и «чужой ключ гард
    /// пропускает») и требует от каждого мутационного тула дескриптора
    /// (тул из списка без дескриптора гардится громко, не молча); дрейф
    /// членства «мутирующие ∕ читающие» держит соседний пин
    /// catalog_partition_mutation_or_read_is_total.
    #[test]
    fn mutation_guard_keys_match_descriptors() {
        let list = tool_descriptors();
        for name in MUTATION_TOOLS {
            let tool = list
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"].as_str() == Some(name))
                .unwrap_or_else(|| panic!("мутационный тул {name} вне каталога дескрипторов"));
            let keys: Vec<&str> = tool["inputSchema"]["properties"]
                .as_object()
                .expect("inputSchema.properties")
                .keys()
                .map(String::as_str)
                .chain(
                    LEGACY_KEYS
                        .iter()
                        .filter(|(t, _)| *t == *name)
                        .map(|(_, k)| *k),
                )
                .collect();
            assert!(!keys.is_empty(), "{name}: дескриптор без ключей");
            // схема-ключи + диспетчерский project легальны
            let mut args = serde_json::Map::new();
            for k in &keys {
                args.insert((*k).to_string(), json!("x"));
            }
            args.insert("project".to_string(), json!("uwuwu"));
            assert!(
                refuse_unknown_args(name, &Value::Object(args.clone())).is_ok(),
                "{name}: схема-ключи + project легальны"
            );
            // мусорный ключ — громкий отказ с перечнем известных
            args.insert("__find__".to_string(), json!("x"));
            let err = refuse_unknown_args(name, &Value::Object(args))
                .expect_err("чужой ключ отвергается");
            assert!(err.contains("__find__"), "{name}: чужой ключ назван: {err}");
            // внесхемные легальные ключи не рекламируются в «the tool
            // knows» (ревью #1572 дельта-раунд 3): project — канал
            // диспетчера, legacy autodone — решение #1232
            for legacy in LEGACY_KEYS
                .iter()
                .filter(|(t, _)| *t == *name)
                .map(|(_, k)| *k)
            {
                assert!(
                    !err.contains(legacy),
                    "{name}: legacy-ключ {legacy} легален молча, в отказе его нет: {err}"
                );
            }
        }
        // диспетчерский project не рекламируется в «the tool knows» —
        // только ключи схемы (мёртвых ключей в отказе нет)
        let err = refuse_unknown_args("task_comment", &json!({ "find": "x" })).expect_err("отказ");
        assert!(
            !err.contains("project"),
            "project — канал диспетчера, не ключ схемы: {err}"
        );
        // project легален на любом мутационном туле, даже не объявленном
        assert!(refuse_unknown_args(
            "task_comment",
            &json!({ "number": 1, "text": "т", "project": "uwuwu" })
        )
        .is_ok());
        // depth правится на существующей строке (#2163): ключ в схеме
        // task_edit — гард #1572 его больше не режет
        assert!(
            refuse_unknown_args("task_edit", &json!({ "number": 1, "depth": "fast" })).is_ok(),
            "depth — легальный ключ task_edit"
        );
        // выведенный fact_track получает рецепт замены, а не общий unknown
        let retired = refuse_unknown_args("task_edit", &json!({ "number": 1, "fact_track": true }))
            .expect_err("fact_track выведен");
        assert!(retired.contains("depth: \"fast\""), "{retired}");
        assert!(
            refuse_unknown_args("task_edit", &json!({ "number": 1, "direct": true })).is_ok(),
            "direct — легальный ключ task_edit на существующей строке"
        );
    }

    /// Пин разбиения поверхности (ревью #1572, Common): каждый тул
    /// каталога — либо мутационный (MUTATION_TOOLS), либо
    /// явно заявленный читающий (READ_TOOLS); третий статус красный.
    /// Направление дрейфа «новый мутационный тул с дескриптором, но без
    /// записи в списке» ловится: имя без принадлежности валит тест, а
    /// мёртвые имена в списках — тоже.
    #[test]
    fn catalog_partition_mutation_or_read_is_total() {
        let list = tool_descriptors();
        let names: Vec<&str> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names.len(), 42, "контракт поверхности: {names:?}");
        for name in &names {
            let is_mutation = MUTATION_TOOLS.contains(name);
            let is_read = READ_TOOLS.contains(name);
            assert!(
                is_mutation ^ is_read,
                "тул {name} обязан быть заявлен ровно в одном списке (мутационные ∪ читающие)"
            );
        }
        for name in MUTATION_TOOLS.iter().chain(READ_TOOLS.iter()) {
            assert!(
                names.contains(name),
                "имя {name} из списков вне каталога дескрипторов"
            );
        }
    }

    fn meta(cached: bool, wait_exhausted: bool) -> PrStatusMeta {
        PrStatusMeta {
            cached,
            probed_at: 1_700_000_000,
            wait_exhausted,
        }
    }

    #[test]
    fn pr_status_render_carries_deferred_matrix_and_gitea_vendor() {
        // #2439: Deferred с reset — epoch в поле и абсолют в тексте;
        // Deferred с retry — секунды и humanize-форма; пустой вариант
        // деградирует в текст, а не падает. Open на Gitea-URL несёт
        // vendor=gitea; forge-held без ci_verified проводной ci_green
        // зелёным не отдаёт (#2619, ADR-112).
        use uwuwu_usecase::{PrProbe, PrState};
        let reset = PrProbe {
            state: PrState::Deferred {
                reset_epoch: Some(1_800_000_000),
                retry_after_secs: None,
            },
            url: Some("https://github.com/o/r/pull/5".into()),
            head_sha: None,
        };
        let text = render_pr_status(5, "uwuwu", &reset, "github", meta(false, false));
        let v: Value = serde_json::from_str(&text).expect("компактный JSON");
        assert_eq!(v["state"], "deferred");
        assert_eq!(v["reset_epoch"], json!(1_800_000_000));
        assert!(v["retry_after_secs"].is_null(), "{text}");
        assert!(v["reset_text"].as_str().unwrap().contains("UTC"), "{text}");
        assert_eq!(v["vendor"], "github");

        let retry = PrProbe {
            state: PrState::Deferred {
                reset_epoch: None,
                retry_after_secs: Some(7200),
            },
            url: None,
            head_sha: None,
        };
        let text = render_pr_status(5, "uwuwu", &retry, "github", meta(false, false));
        let v: Value = serde_json::from_str(&text).expect("компактный JSON");
        assert!(v["reset_epoch"].is_null(), "{text}");
        assert_eq!(v["retry_after_secs"], json!(7200));
        assert!(
            v["reset_text"]
                .as_str()
                .unwrap()
                .contains("retry after 7200s"),
            "{text}"
        );

        let empty = PrProbe {
            state: PrState::Deferred {
                reset_epoch: None,
                retry_after_secs: None,
            },
            url: None,
            head_sha: None,
        };
        let text = render_pr_status(5, "uwuwu", &empty, "none", meta(true, true));
        let v: Value = serde_json::from_str(&text).expect("компактный JSON");
        assert_eq!(v["reset_text"], "deferred, reset unknown");
        assert_eq!(v["cached"], json!(true));
        assert_eq!(v["wait_exhausted"], json!(true));

        let gitea = PrProbe {
            state: PrState::Open {
                mergeable: true,
                ci_green: true,
                ci_verified: false,
                base_fresh: true,
            },
            url: Some("https://git.example.invalid/o/r/pulls/7".into()),
            head_sha: None,
        };
        let vendor = pr_vendor(gitea.url.as_deref(), gitea.url.as_deref(), true);
        assert_eq!(vendor, "gitea");
        let text = render_pr_status(7, "p", &gitea, vendor, meta(false, false));
        let v: Value = serde_json::from_str(&text).expect("компактный JSON");
        assert_eq!(v["vendor"], "gitea");
        // #2619: forge-held (ADR-112) — проводной ci_green НЕ зелёный
        assert_eq!(v["ci_green"], json!(false), "{text}");
        assert_eq!(v["ci_verified"], json!(false), "{text}");
        assert_eq!(v["mergeable"], json!(true));
        // #2673 (Low-2 ревью плана): живое Open без sha в пробе — null,
        // поле присутствует всегда (contains_key, не только is_null:
        // отсутствующий ключ serde_json тоже читает как Null) и не
        // выдумывается.
        assert!(v.as_object().unwrap().contains_key("head_sha"), "{text}");
        assert!(v["head_sha"].is_null(), "{text}");

        // Верифицированный зелёный (прочитан combined status) — единственная
        // форма, в которой проводной ci_green=true вообще бывает.
        let verified = PrProbe {
            state: PrState::Open {
                mergeable: true,
                ci_green: true,
                ci_verified: true,
                base_fresh: true,
            },
            url: Some("https://git.example.invalid/o/r/pulls/7".into()),
            head_sha: Some("deadbeefcafe".into()),
        };
        let text = render_pr_status(7, "p", &verified, vendor, meta(false, false));
        let v: Value = serde_json::from_str(&text).expect("компактный JSON");
        assert_eq!(v["ci_green"], json!(true), "{text}");
        assert_eq!(v["ci_verified"], json!(true), "{text}");
        assert_eq!(v["head_sha"], json!("deadbeefcafe"), "{text}");

        // Верифицированный красный — ci_green=false при ci_verified=true:
        // различим с forge-held именно полем ci_verified.
        let red = PrProbe {
            state: PrState::Open {
                mergeable: true,
                ci_green: false,
                ci_verified: true,
                base_fresh: true,
            },
            url: verified.url.clone(),
            head_sha: None,
        };
        let text = render_pr_status(7, "p", &red, vendor, meta(false, false));
        let v: Value = serde_json::from_str(&text).expect("компактный JSON");
        assert_eq!(v["ci_green"], json!(false), "{text}");
        assert_eq!(v["ci_verified"], json!(true), "{text}");

        // #2673: head_sha — всегда в базовом объекте, значение пробы как
        // есть в любом состоянии; None — null (Deferred/Missing/Foreign).
        let sha = Some("0123456789abcdef".to_string());
        for (state, expect) in [
            (PrState::Pending, json!("0123456789abcdef")),
            (PrState::Merged, json!("0123456789abcdef")),
            (
                PrState::Closed { head_ref: None },
                json!("0123456789abcdef"),
            ),
            (PrState::Missing, Value::Null),
            (PrState::Foreign, Value::Null),
            (
                PrState::Deferred {
                    reset_epoch: None,
                    retry_after_secs: None,
                },
                Value::Null,
            ),
        ] {
            let head = if expect.is_null() { None } else { sha.clone() };
            let probe = PrProbe {
                state,
                url: None,
                head_sha: head,
            };
            let text = render_pr_status(7, "p", &probe, "github", meta(false, false));
            let v: Value = serde_json::from_str(&text).expect("компактный JSON");
            assert!(v.as_object().unwrap().contains_key("head_sha"), "{text}");
            assert_eq!(v["head_sha"], expect, "{text}");
        }

        // #2673/NFT-1: дескриптор в том же коммите обещает поле.
        let list = tool_descriptors();
        let desc = list
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "pr_status")
            .expect("pr_status в каталоге")["description"]
            .as_str()
            .expect("description pr_status");
        assert!(desc.contains("head_sha (PR head sha as probed"), "{desc}");
        assert!(desc.contains("always present"), "{desc}");
        assert!(
            desc.contains("or null when the probe carries no head"),
            "{desc}"
        );
    }

    #[test]
    fn pr_status_wait_secs_range_and_vendor_fallbacks() {
        // #2439: wait_secs 0..=300 дефолт 0; вендор веточной пробы без
        // URL — github, без PR и ветки — none, чужая PR-форма — foreign.
        assert_eq!(parse_wait_secs(&json!({})).unwrap(), 0);
        assert_eq!(parse_wait_secs(&json!({ "wait_secs": 300 })).unwrap(), 300);
        assert!(parse_wait_secs(&json!({ "wait_secs": 301 })).is_err());
        assert!(parse_wait_secs(&json!({ "wait_secs": -1 })).is_err());
        assert!(parse_wait_secs(&json!({ "wait_secs": "32" })).is_err());
        assert_eq!(pr_vendor(None, None, true), "github");
        assert_eq!(pr_vendor(None, None, false), "none");
        assert_eq!(
            pr_vendor(Some("https://ghe.example.com/o/r/pull/5"), None, false),
            "foreign"
        );
        assert_eq!(
            pr_vendor(None, Some("https://github.com/o/r/pull/5"), false),
            "github"
        );
    }

    #[test]
    fn verdict_without_transition_receipt_is_honest() {
        let receipt = uwuwu_usecase::EditReceipt {
            status: Some(uwuwu_usecase::StatusDelivery::Confirmed {
                actual: "In Progress".into(),
            }),
            owner_answer_ignored: true,
            verdict_without_transition: true,
        };
        let text = edit_receipt_text(42, &receipt);
        assert!(text.contains("status did not change"), "{text}");
        assert!(!text.contains("updated"), "{text}");
        assert!(text.contains("owner_answer ignored"), "{text}");
        // #2788: инструкция ignored условна (повтор после релея — без копии).
        assert!(
            text.contains("if the owner word is not in the feed yet, record it yourself"),
            "{text}"
        );
    }

    #[test]
    fn confirmed_transition_receipt_keeps_the_confirmation() {
        let receipt = uwuwu_usecase::EditReceipt {
            status: Some(uwuwu_usecase::StatusDelivery::Confirmed {
                actual: "Review".into(),
            }),
            owner_answer_ignored: false,
            verdict_without_transition: false,
        };
        let text = edit_receipt_text(42, &receipt);
        assert!(text.contains("updated, carrier confirms"), "{text}");
        assert!(!text.contains("status did not change"), "{text}");
    }

    #[test]
    fn task_create_type_schema_matches_validation_canon() {
        // Инвариант enum-паритета дескрипторов (#1298; #1271 добавил
        // task_edit.type): перечень типов в описании поля type (сплит по
        // '|', аннотация после "; " срезается) — полный матч с каноном
        // валидации: каждый токен парсится и ни один тип канона не потерян.
        // (tester #1383: пин восстановлен из master — ребейз унёс до-#1271
        // версию с одним task_create, и потеря task_edit.type в схеме
        // перестала ловиться.)
        let list = tool_descriptors();
        let schema_types = ["task_create", "task_edit"]
            .iter()
            .map(|tool_name| {
                let description = list
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|t| t["name"] == *tool_name)
                    .expect("тул в дескрипторах")["inputSchema"]["properties"]["type"]
                    ["description"]
                    .as_str()
                    .expect("description поля type");
                let enums = description.split_once("; ").map_or(description, |(e, _)| e);
                enums.split('|').map(str::trim).collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut canon_types: Vec<&str> = uwuwu_usecase::TASK_TYPES
            .iter()
            .map(|t| uwuwu_usecase::task_type_name(*t))
            .collect();
        canon_types.sort_unstable();
        for tokens in &schema_types {
            for token in tokens {
                assert!(
                    uwuwu_usecase::parse_task_type(token).is_some(),
                    "схема обещает тип, отвергаемый валидацией: «{token}»"
                );
            }
            let mut sorted = tokens.clone();
            sorted.sort_unstable();
            assert_eq!(
                sorted, canon_types,
                "перечень type дескриптора != канон валидации"
            );
        }
    }
}
