//! Интеграционные пробы секционного write-path (#1152) на MemoryHub:
//! поверхность MCP (дескриптор + диспетчер) против живого юзкейса —
//! happy-path, freshness-отказ, append, твин-гард, пин-h3 (кейс #1046),
//! квитанция полного task_body. Мок-hub — в памяти, без GitHub.

use super::test_support::{
    blob_usecase, blob_usecase_missing, fm_hash, models_fixture, needs_attention_task as na_task,
    receipt_number, recording_hub, relay_mark, tool_hub, tool_hub_on_board, StubCronState,
    StubSessions, StubState, StubWiki,
};
use super::tools::{tool_descriptors, ToolHub};
use crate::clock::SystemClock;
use crate::mockhub::MemoryHub;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_usecase::WikiRepo;
use uwuwu_usecase::{
    DocsView, PersonView, SearchUseCase, TaskBoardRepo, TaskView, TaskWriteUseCase,
};

/// Фикстура поверхности: ToolHub фабрики test_support (StubWiki-вики,
/// memory-blob) — тело читается напрямую через вернувшийся MemoryHub.
fn hub() -> (Arc<ToolHub>, Arc<MemoryHub>) {
    tool_hub(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    )
}

/// Срез тела карточки task_get: заявленный body_bytes и начало тела
/// (после fm-блока — последняя fm-строка result_bytes, рендер #2373,
/// затем пустая строка). Единая точка идиомы для проб срезов тела.
fn declared_body_start(card: &str) -> (usize, usize) {
    let start = card.find("body_bytes: ").expect("fm несёт body_bytes") + "body_bytes: ".len();
    let line_end = start + card[start..].find('\n').expect("конец строки body_bytes");
    let declared: usize = card[start..line_end].parse().expect("body_bytes — целое");
    let last = card.find("result_bytes: ").expect("fm несёт result_bytes") + "result_bytes: ".len();
    let fm_end = last + card[last..].find('\n').expect("конец строки result_bytes");
    (declared, fm_end + 2)
}

async fn call(tools: &ToolHub, name: &str, args: Value) -> Result<String, String> {
    let msg = json!({ "params": { "name": name, "arguments": args } });
    match tools.call(&msg).await {
        Ok(v) => Ok(v[0]["text"].as_str().unwrap_or_default().to_string()),
        Err(e) => Err(e),
    }
}

/// Номер из квитанции create с префиксом класса («direct task #N …»,
/// «task #N … (depth fast)», «draft task #N …»).
fn class_receipt_number(receipt: &str) -> u64 {
    receipt
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в квитанции")
}

/// Большое тело кейса #1046: канон-структура с H3-нутром отчёта и
/// наполнителем для массы (секционный путь бессилен только на пустых).
fn big_body() -> String {
    let mut filler = String::new();
    for i in 0..120 {
        filler.push_str(&format!(
            "строка наполнителя {i}: дельта секции вместо полного тела\n"
        ));
    }
    format!(
        "## Постановка\n\nНаблюдение: тело задачи 38КБ, каждая актуализация гонит полный body \
         через контекст модели.\n\n## План\n\nКонтракт секционного пути: ATX-таблица, гард \
         тёзки, freshness по body_hash.\n\n## Отчёт инженера\n\n### Суть изменений\n\nСерверный \
         write-path: агент передаёт дельту, сервер собирает тело сам.\n\n### Проверки\n\n| \
         Проверка | Статус |\n| --- | --- |\n| Tests | ✅ |\n\n{filler}\n## Смежное\n\nADR-048, \
         ADR-053.\n"
    )
}

async fn create_task(tools: &ToolHub, title: &str, body: &str) -> (u64, String) {
    let text = call(
        tools,
        "task_create",
        json!({ "title": title, "body": body }),
    )
    .await
    .expect("create");
    let number = receipt_number(&text);
    let get = call(tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    (number, fm_hash(&get))
}

#[tokio::test]
async fn section_edit_replaces_h2_and_receipt_carries_fresh_hash() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: happy", &big_body()).await;

    let text = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "Постановка",
            "content": "Новое наблюдение: дельта секции вместо полного тела.\n",
            "base_hash": hash,
        }),
    )
    .await
    .expect("section edit");
    assert!(text.contains("replaced"), "квитанция: {text}");
    assert!(text.contains("body_hash: "), "хэш в квитанции: {text}");

    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        stored.contains("Новое наблюдение: дельта секции"),
        "новый контент в теле"
    );
    assert!(
        !stored.contains("гонит полный body"),
        "старый контент заменён"
    );
    assert!(stored.contains("## Отчёт инженера"), "соседние секции живы");
    // квитанция честна: хэш и размер — ровно по телу как записано
    assert!(
        text.contains(&uwuwu_usecase::body_hash(&stored)),
        "хэш квитанции = хэш записанного тела: {text}"
    );
    assert!(
        text.contains(&format!("{} bytes", stored.len())),
        "размер: {text}"
    );
}

#[tokio::test]
async fn section_edit_rejects_stale_base_hash_without_write() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: stale", &big_body()).await;
    // чужая правка между чтением и секционной записью
    call(
        &tools,
        "task_body",
        json!({ "number": number, "body": "## Постановка\n\nТело подменили.\n", "confirm": true }),
    )
    .await
    .expect("full replace");

    let err = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "Постановка",
            "content": "поздняя дельта\n",
            "base_hash": hash,
        }),
    )
    .await
    .expect_err("freshness-отказ");
    assert!(err.contains("stale base_hash"), "отказ по свежести: {err}");
    assert!(
        err.contains("current body_hash: "),
        "актуальный хэш в отказе: {err}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .unwrap()
        .body;
    assert!(
        stored.contains("Тело подменили"),
        "записи секционной правки нет"
    );
    assert!(!stored.contains("поздняя дельта"), "тело не тронуто");
}

#[tokio::test]
async fn section_edit_appends_missing_h2() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: append", "## А\nтело\n").await;
    let text = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "Новая секция",
            "content": "контент новой\n",
            "base_hash": hash,
        }),
    )
    .await
    .expect("append");
    assert!(
        text.contains("appended at the end"),
        "квитанция append: {text}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .unwrap()
        .body;
    assert!(
        stored.contains("## Новая секция\nконтент новой"),
        "append в тело: {stored}"
    );
    assert!(stored.contains("## А\nтело"), "старое тело не тронуто");
}

#[tokio::test]
async fn section_edit_guards_twin_of_other_level() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: twin", &big_body()).await;
    let err = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "Суть изменений",
            "content": "не должно попасть в тело\n",
            "base_hash": hash,
        }),
    )
    .await
    .expect_err("твин-гард");
    assert!(err.contains("namesake exists at h3"), "гард: {err}");
    assert!(
        err.contains("pinned `### Суть изменений`"),
        "подсказка пина: {err}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .unwrap()
        .body;
    assert!(!stored.contains("не должно попасть"), "записи нет");
}

#[tokio::test]
async fn pinned_h3_edits_report_inner_section_case_1046() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: 1046", &big_body()).await;
    // одна дельта H3-нутра «Отчёта инженера» за вызов — кейс #1046
    let text = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "### Суть изменений",
            "content": "Кейс #1046: актуализация большого тела одной дельтой секции.\n",
            "base_hash": hash,
        }),
    )
    .await
    .expect("pin-h3");
    assert!(text.contains("replaced"), "квитанция: {text}");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .unwrap()
        .body;
    assert!(
        stored.contains("### Суть изменений\nКейс #1046"),
        "h3-нутро заменено: {}",
        &stored[..400.min(stored.len())]
    );
    assert!(
        !stored.contains("агент передаёт дельту, сервер собирает тело сам."),
        "старый контент h3 удалён"
    );
    assert!(stored.contains("### Проверки"), "соседняя h3 жива");
    assert!(stored.contains("## Отчёт инженера"), "родительская h2 жива");
    assert!(stored.contains("строка наполнителя 119"), "наполнитель жив");
}

#[tokio::test]
async fn clear_of_absent_section_refuses_at_surface() {
    // находка дельта-ревью #1152: очистка отсутствующей секции — громкий
    // отказ на границе тула, пустая секция не создаётся
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: clear-miss", "## А\nтело\n").await;
    let err = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "Новая",
            "content": "",
            "base_hash": hash,
        }),
    )
    .await
    .expect_err("очищать нечего");
    assert!(err.contains("nothing to clear"), "{err}");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .unwrap()
        .body;
    assert!(
        stored.contains("## А\nтело"),
        "исходное тело живо: {stored:?}"
    );
    assert!(
        !stored.contains("Новая"),
        "пустая секция не создана: {stored:?}"
    );
}

#[tokio::test]
async fn task_body_receipt_keeps_leading_hashes() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: full", "## Постановка\n\nЧерновик.\n").await;
    let text = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": "## Постановка\n\nПерезапись целиком.\n" }),
    )
    .await
    .expect("full body");
    assert!(text.contains("body_hash: "), "квитанция с хэшем: {text}");
    assert!(text.contains("bytes"), "размер в квитанции: {text}");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .unwrap()
        .body;
    assert!(
        stored.starts_with("## Постановка"),
        "хэши первого заголовка живы (fm-сборка с mangeling-trim снесена): {stored}"
    );
}

/// Проба #397 (16.11) дословно: полный task_body съедал титульную H1-секцию
/// с контентом до следующего H1 (mangeling-trim диспетчера). Пин сценария:
/// H1-старт — raw-тело на носителе ≡ отправленному (все секции и хвост).
#[tokio::test]
async fn full_body_replace_keeps_h1_title_section_verbatim() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: h1", "## Постановка\n\nЧерновик.\n").await;
    let sent = "# Заголовок задачи\n\nТитульная секция с контентом до следующего H1.\n\n## Постановка\n\nТело после H1-тайтла.\n\n## Хвост\n\nХвостовая секция.\n";
    call(
        &tools,
        "task_body",
        json!({ "number": number, "body": sent }),
    )
    .await
    .expect("full body");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(
        stored, sent,
        "raw-тело ≡ отправленному — H1-тайтл, секции и хвост на месте"
    );
}

/// Проба #397 (16.11) дословно: секционная замена дублировала хвост тела
/// после правимой секции (байт-повтор секций, две «Комменты» по несколько КБ).
/// Пин BDD-сценария: замена на месте, каждая секция хвоста — ровно один раз.
#[tokio::test]
async fn section_edit_replaces_in_place_without_tail_duplication() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: tail", &big_body()).await;
    call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "План",
            "content": "Замена секции на месте; хвост не дублируется.\n",
            "base_hash": hash,
        }),
    )
    .await
    .expect("section edit");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        stored.contains("Замена секции на месте"),
        "новый контент секции на месте: {stored}"
    );
    assert!(
        !stored.contains("Контракт секционного пути"),
        "старый контент секции «План» удалён, не дописан: {stored}"
    );
    for marker in [
        "## План",
        "## Постановка",
        "## Отчёт инженера",
        "## Смежное",
    ] {
        assert_eq!(
            stored.matches(marker).count(),
            1,
            "«{marker}» встречается ровно один раз — заголовки и хвост не задублированы"
        );
    }
}

/// Профилактика #1256 (класс «чтение врёт после записи», ADR-093): запись
/// тела → немедленное чтение того же номера возвращает записанное целиком,
/// fm body_hash сходится с квитанцией. Граница покрытия: пин — серверная
/// сторона (MemoryHub-носитель); GitHub-консистентность REST-чтений
/// закрывает живая проба против прода.
#[tokio::test]
async fn immediate_read_after_body_write_returns_written_body() {
    let (tools, _) = hub();
    let (number, _) = create_task(&tools, "t: rar", "## Постановка\n\nЧерновик.\n").await;
    let sent =
        "# Тайтл записи\n\nКонтент записи: immediate read-after-write.\n\n## Хвост\n\nодин раз\n";
    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": sent }),
    )
    .await
    .expect("write");
    let get = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("read");
    assert!(
        get.contains(sent),
        "немедленное чтение возвращает записанное целиком: {get}"
    );
    let receipt_hash = receipt
        .split("body_hash: ")
        .nth(1)
        .unwrap_or_default()
        .trim();
    assert!(
        !receipt_hash.is_empty(),
        "квитанция несёт body_hash: {receipt}"
    );
    assert_eq!(
        fm_hash(&get),
        receipt_hash,
        "fm body_hash немедленного чтения ≡ квитанции записи"
    );
}

#[tokio::test]
async fn section_edit_requires_section_and_base_hash() {
    let (tools, _) = hub();
    let (number, _) = create_task(&tools, "t: args", "## А\nтело\n").await;
    let err = call(
        &tools,
        "task_body_section",
        json!({ "number": number, "section": "А", "content": "x", "base_hash": "" }),
    )
    .await
    .expect_err("base_hash обязателен");
    assert!(err.contains("base_hash is required"), "{err}");
    let err = call(
        &tools,
        "task_body_section",
        json!({ "number": number, "section": "", "content": "x", "base_hash": "ab" }),
    )
    .await
    .expect_err("section обязателен");
    assert!(err.contains("section is required"), "{err}");
}

#[test]
fn descriptors_expose_task_body_section() {
    let list = tool_descriptors();
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"task_body_section"),
        "секционный путь на поверхности: {names:?}"
    );
}

// ===== Аналитика #1135: create-дефолт, пайп-рёбра, круги волн на mockhub =====

#[tokio::test]
async fn task_create_defaults_to_analys() {
    let (tools, memory) = hub();
    let n = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "заявка агента", "body": "## Постановка\n\nХ" }),
    )
    .await
    .expect("create ок");
    let number: u64 = n
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    assert!(n.contains("(Analys)"), "дефолт create: {n}");
    let rows = memory.read_board("Задачи uwuwu").await.unwrap();
    let row = rows.iter().find(|t| t.number() == number).unwrap();
    assert_eq!(row.status(), uwuwu_domain::Status::Analys);
    // idea/analys — неизвестные типы: громкий отказ create
    let err = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "старый тип", "type": "idea" }),
    )
    .await
    .expect_err("idea выведен");
    assert!(err.contains("unknown type"), "{err}");
}

#[tokio::test]
async fn task_create_draft_lands_outside_pipeline() {
    let (tools, memory) = hub();
    let n = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "черновик агента", "draft": true }),
    )
    .await
    .expect("draft create ок");
    let number: u64 = n
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    assert!(n.contains("(Draft)"), "draft create: {n}");
    let rows = memory.read_board("Задачи uwuwu").await.unwrap();
    let row = rows.iter().find(|t| t.number() == number).unwrap();
    assert_eq!(row.status(), uwuwu_domain::Status::Draft);
}

#[tokio::test]
async fn task_create_draft_mutually_exclusive_with_direct_and_depth() {
    let (tools, _) = hub();
    for (title, extra) in [
        ("draft+direct", json!({ "direct": true })),
        ("draft+fast", json!({ "depth": "fast" })),
    ] {
        let mut args = json!({ "project": "uwuwu", "title": title, "draft": true });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let err = call(&tools, "task_create", args)
            .await
            .expect_err("смешанный класс create отклонён");
        assert!(
            err.contains("draft"),
            "отказ называет conflicting flag: {err}"
        );
    }
}

#[tokio::test]
async fn analysis_pipeline_edges_on_mcp_surface() {
    let (tools, memory) = hub();
    let n = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "круг волн" }),
    )
    .await
    .unwrap();
    let number: u64 = n
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .unwrap();
    // гейт полноты #1280: разбор заполняет поля явно до выхода из Analys
    // (Automerge create пишет сам, Приоритет — решение аналитика)
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": number, "priority": "medium" }),
    )
    .await
    .expect("заполнение Приоритета решением разбора");
    // волна аналитика завершает разбор сразу в Todo (#2968: этап ревью
    // аналитики удалён, ребро Analys → Todo — выход аналитика)
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": number, "status": "Todo" }),
    )
    .await
    .expect("ребро Analys → Todo");
    // владелец поставил на паузу и вернул в аналитику (#2608):
    // Todo → Wait → Analys — легальные рёбра базы.
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": number, "status": "Wait" }),
    )
    .await
    .expect("ребро Todo → Wait");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": number, "status": "Analys" }),
    )
    .await
    .expect("ребро Wait → Analys");
    // fast-track Analys → In Progress отменён (#2608): прямого хода нет.
    let err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": number, "status": "In Progress" }),
    )
    .await
    .expect_err("Analys → In Progress вне канона (#2608)");
    assert!(err.contains("outside the pipeline canon"), "{err}");
    // запреты канона: сид In Progress фикстурой, назад в Todo нельзя
    memory
        .set_status("Задачи uwuwu", number, uwuwu_domain::Status::InProgress)
        .await
        .expect("seed in progress");
    let err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": number, "status": "Todo" }),
    )
    .await
    .expect_err("In Progress → Todo вне канона");
    assert!(err.contains("outside the pipeline canon"), "{err}");
}

/// Гейт полноты полей на MCP-поверхности (#1280): выход из Analys с пустым
/// Приоритетом — отказ с перечнем; дозаполнение → переход проходит.
#[tokio::test]
async fn analys_exit_gate_on_mcp_surface() {
    let (tools, _memory) = hub();
    let n = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "гейт полноты" }),
    )
    .await
    .unwrap();
    let number: u64 = n
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .unwrap();
    // create пишет Automerge сам — пуст только Приоритет: перечень
    // называет его и не зовёт заполненное
    let err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": number, "status": "Todo" }),
    )
    .await
    .expect_err("пустой Приоритет не выпускает строку из Analys");
    assert!(err.contains("Priority"), "перечень без Приоритета: {err}");
    assert!(
        !err.contains("Automerge"),
        "заполненное поле в перечне: {err}"
    );
    // дозаполнение одним вызовом с переходом тоже легально —
    // здесь раздельно: сначала решение, потом выход
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": number, "priority": "high" }),
    )
    .await
    .expect("дозаполнение Приоритета");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": number, "status": "Todo" }),
    )
    .await
    .expect("после дозаполнения переход проходит");
}

#[tokio::test]
async fn todo_in_progress_only_for_fast_or_direct() {
    // Draft → In Progress напрямую по слову владельца (#1922: черновик
    // не поднимается агентом без owner_answer; ребро для владельца живо)
    let memory = Arc::new(MemoryHub::with_seed(Some((1, uwuwu_domain::Status::Draft))));
    let board: Arc<dyn uwuwu_usecase::TaskBoardRepo> = memory.clone();
    let fields: Arc<dyn uwuwu_usecase::IssueFieldStore> = memory.clone();
    let wiki: Arc<dyn uwuwu_usecase::WikiRepo> = Arc::new(StubWiki);
    let sessions: Arc<dyn uwuwu_usecase::AgentSessionGateway> = Arc::new(StubSessions);
    let boards = vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())];
    let sessions_router = Arc::new(uwuwu_usecase::SessionRouter::uniform(sessions));
    let tick_state: Arc<dyn uwuwu_usecase::TickStateStore> = Arc::new(StubState::default());
    let writer = Arc::new(TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: boards.clone(),
        clock: Arc::new(SystemClock),
        state: tick_state.clone(),
    });
    let tools = Arc::new(ToolHub {
        tasks: Arc::new(TaskView::new(
            board.clone(),
            boards.clone(),
            "acme/hub".to_string(),
        )),
        goals: Arc::new(uwuwu_usecase::GoalsView::new(
            memory.clone(),
            vec!["uwuwu".to_string()],
            "https://github.com/acme/hub/milestones".into(),
        )),
        docs: Arc::new(DocsView::new(wiki.clone())),
        grep: Arc::new(uwuwu_usecase::DocsGrepUseCase { wiki: wiki.clone() }),
        person: Arc::new(PersonView::new(wiki.clone())),
        writer: writer.clone(),
        questions: Arc::new(uwuwu_usecase::QuestionsUseCase {
            board: board.clone(),
            boards: boards.clone(),
            sessions: sessions_router.clone(),
            state: tick_state,
            clock: Arc::new(SystemClock),
            writer,
        }),
        prs: None,
        project_repos: std::collections::HashMap::new(),
        wiki,
        sessions: sessions_router,
        search: Arc::new(SearchUseCase { semantic: None }),
        blobs: blob_usecase(),
        attachments: super::test_support::attachments_usecase(Arc::new(
            crate::s3::MemoryBlobStore::default(),
        )),
        secrets: super::test_support::secrets_usecase(),
        crons: Arc::new(uwuwu_usecase::CronUseCase::new(
            Arc::new(StubWiki),
            Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
                StubSessions,
            ))),
            Arc::new(SystemClock),
            Arc::new(models_fixture()),
            Default::default(),
            7,
            Arc::new(StubCronState::default()),
        )),
    });
    // #2608: Draft → In Progress запрещён при любом ответе; подъём
    // драфта — только в Analys, и это база без слова владельца.
    let err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": 1, "status": "In Progress", "owner_answer": "владелец: в работу" }),
    )
    .await
    .expect_err("Draft → In Progress запрещён (#2608)");
    assert!(err.contains("outside the pipeline canon"), "{err}");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": 1, "status": "Analys" }),
    )
    .await
    .expect("Draft → Analys без слова владельца");
    // Todo → In Progress — только Fast/Direct (#2608): обычная строка
    // получает отказ, fast-глубина открывает ребро.
    memory
        .set_status("Задачи uwuwu", 1, uwuwu_domain::Status::Todo)
        .await
        .unwrap();
    let err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": 1, "status": "In Progress" }),
    )
    .await
    .expect_err("Todo → In Progress обычной строке закрыт (#2608)");
    assert!(err.contains("outside the pipeline canon"), "{err}");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": 1, "depth": "fast" }),
    )
    .await
    .expect("быстрая глубина на Todo");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": 1, "status": "In Progress" }),
    )
    .await
    .expect("Todo → In Progress быстрой строке легален");
}

// ===== Автомерж #1232: MCP-поверхность (schema, legacy-ключ, edit-патч) =====

#[test]
fn descriptors_expose_automerge() {
    let list = tool_descriptors();
    let find = |name: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} на поверхности"))["inputSchema"]["properties"]
            .clone()
    };
    let create = find("task_create");
    assert!(
        create.get("automerge").is_some(),
        "create рекламит automerge: {create:?}"
    );
    assert!(
        create.get("autodone").is_none(),
        "legacy-ключ не рекламится (но читается)"
    );
    let edit = find("task_edit");
    assert!(
        edit.get("automerge").is_some(),
        "edit рекламит automerge (до-пометка старых строк): {edit:?}"
    );
}

/// Глубина пайпа на MCP-поверхности (#2163): ключ `depth` рекламуют и
/// create, и task_edit; выведенный `fact_track` не рекламируется нигде.
#[test]
fn descriptors_expose_depth_on_create_and_edit() {
    let list = tool_descriptors();
    let find = |name: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} на поверхности"))["inputSchema"]["properties"]
            .clone()
    };
    let create = find("task_create");
    assert!(
        create.get("depth").is_some(),
        "create рекламит depth: {create:?}"
    );
    assert!(
        create.get("fact_track").is_none(),
        "create не рекламит выведенный fact_track: {create:?}"
    );
    let edit = find("task_edit");
    assert!(
        edit.get("depth").is_some(),
        "edit рекламит depth (правка на живой строке): {edit:?}"
    );
    assert!(
        edit.get("fact_track").is_none(),
        "edit не рекламит выведенный fact_track: {edit:?}"
    );
}

/// #2163 (UC-1): маршрут по глубине заявлен в описаниях `depth` обоих
/// дескрипторов — это второй носитель правила после канона (серверного
/// гарда на вход в Design нет, в In Progress строку переводит рука
/// владельца). Правка фразы в дескрипторе краснит пин.
#[test]
fn descriptor_depth_route_phrase_is_pinned() {
    let list = tool_descriptors();
    let depth_of = |name: &str| {
        let tool = list
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} на поверхности"));
        tool["inputSchema"]["properties"]["depth"]["description"]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: у depth есть описание"))
            .to_string()
    };
    let create = depth_of("task_create");
    for clause in [
        "full — Design + dev + testing",
        "lite — Design + dev, no testing",
        "fast — dev only (In Progress → Result review → Review, no Design)",
        "A non-full depth is mutually exclusive with direct and draft",
    ] {
        assert!(
            create.contains(clause),
            "дескриптор task_create: фраза «{clause}» потеряна: {create}"
        );
    }
    let edit = depth_of("task_edit");
    for clause in [
        "full|lite|fast: pipeline depth on an existing row",
        "fast on a row in Design/Plan review",
        "In a combined depth+status edit both the pair and the transition are checked against the NEW values",
    ] {
        assert!(
            edit.contains(clause),
            "дескриптор task_edit: фраза «{clause}» потеряна: {edit}"
        );
    }
}

/// #1922: draft — create-only флаг: create рекламит ключ,
/// task_edit — нет (подъём драфта идёт через owner_answer).
#[test]
fn descriptors_expose_draft_create_only() {
    let list = tool_descriptors();
    let find = |name: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} на поверхности"))["inputSchema"]["properties"]
            .clone()
    };
    let create = find("task_create");
    assert!(
        create.get("draft").is_some(),
        "create рекламит draft: {create:?}"
    );
    let edit = find("task_edit");
    assert!(
        edit.get("draft").is_none(),
        "edit не рекламит draft (create-only): {edit:?}"
    );
    assert!(
        edit.get("owner_answer").is_some(),
        "подъём драфта требует owner_answer на edit: {edit:?}"
    );
}

#[tokio::test]
async fn draft_promotion_requires_owner_word_on_mcp_surface() {
    // #2608: подъём Draft → Analys — база без слова владельца;
    // Draft → Todo/In Progress закрыты при любом ответе. Пара
    // owner_answer без статуса по-прежнему требует переход.
    let memory = Arc::new(MemoryHub::with_seed(Some((1, uwuwu_domain::Status::Draft))));
    let board: Arc<dyn uwuwu_usecase::TaskBoardRepo> = memory.clone();
    let (tools, _) = tool_hub_on_board(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
        board,
        memory.clone(),
    );
    let pair_err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": 1, "owner_answer": "владелец: подними" }),
    )
    .await
    .expect_err("owner_answer без статуса — громкий отказ");
    assert!(
        pair_err.contains("reason window"),
        "парность называет окна причины: {pair_err}"
    );
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": 1, "status": "Analys" }),
    )
    .await
    .expect("Draft → Analys без слова владельца (#2608)");
    let rows = memory.read_board("Задачи uwuwu").await.unwrap();
    assert_eq!(
        rows.iter().find(|t| t.number() == 1).unwrap().status(),
        uwuwu_domain::Status::Analys
    );
    memory
        .set_status("Задачи uwuwu", 1, uwuwu_domain::Status::Draft)
        .await
        .expect("seed draft");
    let err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": 1, "status": "Todo", "owner_answer": "владелец: в пайп" }),
    )
    .await
    .expect_err("Draft → Todo запрещён при любом ответе (#2608)");
    assert!(err.contains("outside the pipeline canon"), "{err}");
}

/// #1689: сложность advertised на create/edit, но не на list — list читает
/// только снапшот и не видит неприлинкованное issue-поле.
#[test]
fn descriptors_expose_complexity_except_on_task_list() {
    let list = tool_descriptors();
    let find = |name: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} на поверхности"))["inputSchema"]["properties"]
            .clone()
    };
    assert!(find("task_create").get("complexity").is_some());
    assert!(find("task_edit").get("complexity").is_some());
    assert!(find("task_list").get("complexity").is_none());
    let edit = list
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"].as_str() == Some("task_edit"))
        .expect("task_edit на поверхности");
    assert!(
        edit["description"]
            .as_str()
            .unwrap_or_default()
            .contains("complexity"),
        "сводка task_edit обязана объявлять новый ключ"
    );
}

/// #1619: ключ ответа владельца объявлен на task_edit — гард #1572
/// принимает его как легальный, агент видит аргумент в tools/list.
#[test]
fn descriptor_exposes_owner_answer_on_task_edit() {
    let list = tool_descriptors();
    let edit = list
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"].as_str() == Some("task_edit"))
        .expect("task_edit на поверхности")["inputSchema"]["properties"]
        .clone();
    assert!(
        edit.get("owner_answer").is_some(),
        "edit рекламит owner_answer: {edit:?}"
    );
}

/// Legacy-ключ `autodone` читается как automerge (back-compat MCP-клиентов
/// 14.11); выключенный automerge создаёт строку без ошибок.
#[tokio::test]
async fn task_create_accepts_automerge_and_legacy_key() {
    let (tools, _memory) = hub();
    call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "auto on (новый ключ)", "body": "б", "automerge": true }),
    )
    .await
    .expect("новый ключ accepted");
    call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "auto on (legacy ключ)", "body": "б", "autodone": true }),
    )
    .await
    .expect("legacy autodone читается как automerge");
    call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "auto off", "body": "б", "automerge": false }),
    )
    .await
    .expect("выключенный automerge accepted");
}

/// Не-boolean automerge (мусор против boolean-схемы) — громкий отказ:
/// on-мандат не интерпретируется молча (ревью #1357 Low, круг 1→2).
/// Явный null — «не задано» (клиенты шлют), дефолт по классу строки:
/// обычная → on, direct → off.
#[tokio::test]
async fn task_create_non_boolean_automerge_is_loud_not_on_mandate() {
    let (tools, _memory) = hub();
    let garbage = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "мусор вместо automerge", "body": "б", "direct": true, "automerge": "on" }),
    )
    .await;
    assert!(
        garbage.is_err(),
        "строка-мусор не превращается в on-мандат молча"
    );
    let rejected = garbage.unwrap_err();
    assert!(
        rejected.contains("boolean"),
        "отказ называет ожидаемый тип: {rejected}"
    );
    // legacy-ключ с мусором — тот же отказ (читается как automerge)
    let legacy = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "мусор в legacy", "body": "б", "autodone": 1 }),
    )
    .await;
    assert!(legacy.is_err(), "legacy-ключ — та же честность");
    // явный null — «не задано»: обычная строка получает дефолт on
    let null_on = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "null как не задано", "body": "б", "automerge": null }),
    )
    .await
    .expect("null — не мусор, дефолт конвейера");
    assert!(null_on.contains("(Analys)"), "{null_on}");
    // direct + явный null — дефолт класса off, не мандат
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "direct с null", "body": "б", "direct": true, "automerge": null }),
    )
    .await
    .expect("null для direct — off без отказа");
    let n: u64 = created
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    let card = call(
        &tools,
        "task_get",
        json!({ "project": "uwuwu", "number": n }),
    )
    .await
    .expect("task_get ок");
    assert!(card.contains("automerge: false"), "null не мандат: {card}");
    // direct + явный true — мандат владельца, on пишется
    let mandate = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "direct с явным мандатом", "body": "цитата поручения с мандатом", "direct": true, "automerge": true }),
    )
    .await
    .expect("явный boolean мандат accepted");
    let n: u64 = mandate
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    let card = call(
        &tools,
        "task_get",
        json!({ "project": "uwuwu", "number": n }),
    )
    .await
    .expect("task_get ок");
    assert!(card.contains("automerge: true"), "мандат жив: {card}");
}

/// #1689: сложность проезжает create → task_get → edit и отклоняется
/// на неканоническом значении до мутаций носителя.
#[tokio::test]
async fn task_complexity_create_get_edit_roundtrip() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "сложная строка", "body": "тело", "complexity": "high" }),
    )
    .await
    .expect("create со сложностью принят");
    let n: u64 = created
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    let card = call(
        &tools,
        "task_get",
        json!({ "project": "uwuwu", "number": n }),
    )
    .await
    .expect("task_get ок");
    assert!(card.contains("complexity: high"), "fm: {card}");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "complexity": "low" }),
    )
    .await
    .expect("edit сложности принят");
    let card = call(
        &tools,
        "task_get",
        json!({ "project": "uwuwu", "number": n }),
    )
    .await
    .expect("task_get ок");
    assert!(card.contains("complexity: low"), "fm после edit: {card}");
    let rejected = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "complexity": "мусор" }),
    )
    .await;
    assert!(rejected.is_err(), "неканон отклонён: {rejected:?}");
    assert!(
        rejected
            .err()
            .unwrap_or_default()
            .contains("regular|high|low"),
        "отказ несёт перечень канона"
    );
    let after_reject = call(
        &tools,
        "task_get",
        json!({ "project": "uwuwu", "number": n }),
    )
    .await
    .expect("task_get после отказа");
    assert!(
        after_reject.contains("complexity: low"),
        "отказ не мутировал носитель: {after_reject}"
    );
    let wrong_type = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "complexity": 42 }),
    )
    .await;
    assert!(wrong_type.is_err(), "не-строка не подменяется молча");
    assert!(
        wrong_type
            .err()
            .unwrap_or_default()
            .contains("expecting string"),
        "отказ объясняет форму аргумента"
    );
}

/// direct-круг (#1357) на MemoryHub-носителе: create(direct) рождает
/// строку в In Progress (fm несёт direct: true), агент сам финализирует
/// In Progress → Review; обычной строке то же ребро закрыто.
#[tokio::test]
async fn task_create_direct_is_in_progress_and_finishes_to_review() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "direct: сделать в моменте", "body": "цитата поручения", "direct": true }),
    )
    .await
    .expect("direct-create accepted");
    assert!(
        created.contains("In Progress"),
        "ответ тула честен: {created}"
    );
    let n: u64 = created
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    let card = call(
        &tools,
        "task_get",
        json!({ "project": "uwuwu", "number": n }),
    )
    .await
    .expect("task_get ок");
    assert!(card.contains("— In Progress"), "статус в fm: {card}");
    assert!(card.contains("direct: true"), "fm direct: {card}");
    assert!(
        card.contains("automerge: false"),
        "direct-дефолт automerge off: {card}"
    );
    // агент финализирует сам
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Review" }),
    )
    .await
    .expect("direct-ребро In Progress → Review открыто");
}

/// Обычная строка не может прыгнуть In Progress → Review (#1357-регресс:
/// канон финализации через ревью-конвейер не ослаблен).
#[tokio::test]
async fn task_edit_in_progress_to_review_rejected_without_direct() {
    let (tools, memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "обычная строка", "body": "б" }),
    )
    .await
    .expect("create ок");
    let n: u64 = created
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    // #2608: Analys → In Progress отменён — сид фикстурой, затем
    // прыжок в Review обычной строке закрыт.
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "priority": "medium", "automerge": true }),
    )
    .await
    .expect("поля разбора заполнены (гейт Analys)");
    memory
        .set_status("Задачи uwuwu", n, uwuwu_domain::Status::InProgress)
        .await
        .expect("seed in progress");
    let res = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Review" }),
    )
    .await;
    assert!(res.is_err(), "без direct-флага ребро закрыто каноном");
}

/// fast-круг (#2163, было fact_track #1631) на MemoryHub-носителе:
/// create(depth fast) рождает обычную строку в Analys (fm несёт depth: fast), вход —
/// рукой через fast-track, дальше укороченный пайп: ReviewResult →
/// Review открыто, а оба входа в Testing закрыты.
#[tokio::test]
async fn task_create_fast_depth_short_pipe() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "fact_track: очевидное", "body": "б", "depth": "fast" }),
    )
    .await
    .expect("fact_track-create accepted");
    assert!(created.contains("(Analys)"), "ответ тула честен: {created}");
    let n: u64 = created
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    let card = call(
        &tools,
        "task_get",
        json!({ "project": "uwuwu", "number": n }),
    )
    .await
    .expect("task_get ок");
    assert!(card.contains("depth: fast"), "fm depth: {card}");
    // вход рукой легальной цепочкой быстрой глубины (#2608):
    // Analys → Todo → In Progress (Fast) → Result review
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "priority": "medium", "automerge": true }),
    )
    .await
    .expect("поля разбора заполнены (гейт Analys)");
    for to in ["Todo", "In Progress", "Result review"] {
        call(
            &tools,
            "task_edit",
            json!({ "project": "uwuwu", "number": n, "status": to }),
        )
        .await
        .expect("ход {to} легален");
    }
    // вердикт approve — сразу Review, мимо Testing (#2279: вердикт в том же вызове)
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Review", "pr": "https://github.com/a/c/pull/1", "verdict": "approve" }),
    )
    .await
    .expect("fact_track-ребро ReviewResult → Review открыто");
}

/// Тестер (#2319): вердиктный гейт #2279 на границе MCP — task_edit
/// fast-строки из «Ревью результата» в Review без verdict отклоняется
/// с рецептом, статус на носителе не меняется; тот же вызов с
/// verdict approve проходит (позитив — соседний тест выше).
#[tokio::test]
async fn task_edit_fast_row_review_without_verdict_is_refused() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "гейт без вердикта: очевидное", "body": "б", "depth": "fast" }),
    )
    .await
    .expect("fast-create accepted");
    let n: u64 = created
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "priority": "medium", "automerge": true }),
    )
    .await
    .expect("поля разбора заполнены (гейт Analys)");
    for to in ["Todo", "In Progress", "Result review"] {
        call(
            &tools,
            "task_edit",
            json!({ "project": "uwuwu", "number": n, "status": to }),
        )
        .await
        .expect("ход {to} легален");
    }
    let err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Review" }),
    )
    .await
    .expect_err("без verdict ребро ReviewResult → Review закрыто гейтом (#2279)");
    assert!(
        err.contains("requires verdict: approve"),
        "отказ называет рецепт: {err}"
    );
    let card = call(
        &tools,
        "task_get",
        json!({ "project": "uwuwu", "number": n }),
    )
    .await
    .expect("task_get ок");
    assert!(
        card.contains("Result review"),
        "статус не мутировал, строка в «Ревью результата»: {card}"
    );
}

/// #2163, сценарий 1 приёмки: строка «Упрощённый» (русская форма аргумента)
/// идёт с Design и без тест-контура — обе ветки входа в Testing закрыты,
/// выход из ревью результата только в Review; спавн тестера на живой тик
/// держит пин стенда `depth_route_stand_e2e`.
#[tokio::test]
async fn task_create_lite_depth_accepts_russian_form_and_keeps_design() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "глубина по-русски", "body": "б", "depth": "Упрощённый" }),
    )
    .await
    .expect("русская форма глубины — легальный аргумент границы MCP");
    assert!(
        created.contains("depth lite"),
        "квитанция называет глубину: {created}"
    );
    let n = receipt_number(&created);
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(card.contains("depth: lite"), "fm несёт глубину: {card}");

    // выход из Analys (гейт полей) и маршрут до Design: lite Design не теряет
    call(
        &tools,
        "task_edit",
        json!({ "number": n, "priority": "medium", "automerge": true }),
    )
    .await
    .expect("поля разбора заполнены (гейт Analys)");
    for to in ["Todo", "Design"] {
        call(&tools, "task_edit", json!({ "number": n, "status": to }))
            .await
            .unwrap_or_else(|e| panic!("ход в {to} легален: {e}"));
    }
    // тест-контур закрыт: оба входа в Testing запрещены, выход — в Review
    call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "In Progress" }),
    )
    .await
    .expect("Design → In Progress легален");
    let busy = call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "Testing" }),
    )
    .await
    .expect_err("In Progress → Testing закрыт укороченной глубине");
    assert!(busy.contains("test contour is closed"), "{busy}");
    call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "Result review" }),
    )
    .await
    .expect("In Progress → Result review легален");
    let verdict = call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "Testing" }),
    )
    .await
    .expect_err("Result review → Testing закрыт укороченной глубине");
    assert!(
        verdict.contains("clean approve goes to Review"),
        "{verdict}"
    );
    call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "Review", "pr": "https://github.com/a/c/pull/1", "verdict": "approve" }),
    )
    .await
    .expect("Result review → Review открыт (#2279: с вердиктом в том же вызове)");
}

/// #2163: пустая строка глубины — «не задано»: ячейка не трогается, строка
/// сохраняет свою глубину. Проба на строке «Упрощённый», а не на пустой:
/// пустая читается Полной, и разница «не тронута»/«записана Полная» видна
/// только на укороченном значении (ревью тестов, раунд 1).
#[tokio::test]
async fn empty_depth_argument_leaves_the_cell_untouched() {
    let (tools, memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "пустая глубина", "body": "б", "depth": "lite" }),
    )
    .await
    .expect("create строки «Упрощённый» принят");
    let n = receipt_number(&created);
    call(
        &tools,
        "task_edit",
        json!({ "number": n, "depth": "", "priority": "medium", "automerge": true }),
    )
    .await
    .expect("пустая глубина не мешает непустому патчу");
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(
        card.contains("depth: lite"),
        "пустое значение не сбрасывает глубину: {card}"
    );
    // следствие: тест-контур по-прежнему закрыт (сид IP фикстурой:
    // Analys → In Progress отменён, lite Todo → In Progress закрыт)
    memory
        .set_status("Задачи uwuwu", n, uwuwu_domain::Status::InProgress)
        .await
        .expect("seed in progress");
    let refused = call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "Testing" }),
    )
    .await
    .expect_err("тест-контур укороченной строки закрыт");
    assert!(refused.contains("test contour is closed"), "{refused}");
}

/// #2163, сценарий 3 приёмки: смена глубины на живой строке с вопросом
/// владельцу (Needs attention) — ячейка пишется, номер, тело и тред целы.
/// Клауза сценария «после возврата в In Progress тест-контур закрыт» —
/// пин `task_edit_turns_an_existing_row_into_fast_depth` там же.
#[tokio::test]
async fn task_edit_depth_on_needs_attention_row_keeps_number_body_and_thread() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "глубина на строке с вопросом", "body": "## Постановка\n\nтело на месте", "priority": "medium" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    call(
        &tools,
        "task_comment",
        json!({ "number": n, "text": "тред остаётся на месте" }),
    )
    .await
    .expect("коммент поставлен");
    call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "Needs attention" }),
    )
    .await
    .expect("Analys → Needs attention легален");
    let before = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get до правки");
    call(&tools, "task_edit", json!({ "number": n, "depth": "fast" }))
        .await
        .expect("укороченная глубина на Needs attention проходит");
    let after = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get после правки");
    let fm = |card: &str, key: &str| {
        card.lines()
            .find_map(|l| l.strip_prefix(&format!("{key}: ")).map(|v| v.to_string()))
            .unwrap_or_else(|| panic!("fm-ключ {key} в карточке: {card}"))
    };
    assert!(after.contains("depth: fast"), "глубина записана: {after}");
    assert!(
        after.lines().next() == before.lines().next(),
        "номер, тайтл и статус не сдвинулись"
    );
    assert!(after.contains("Needs attention"), "стадия та же: {after}");
    assert_eq!(
        fm(&after, "body_hash"),
        fm(&before, "body_hash"),
        "тело цело"
    );
    assert_eq!(fm(&after, "body_bytes"), fm(&before, "body_bytes"));
    assert!(
        after.contains("тред остаётся на месте"),
        "тред не тронут: {after}"
    );
}

/// #2163 (ранее #1989): глубина ставится на существующей строке одной
/// правкой — без пересоздания и смены номера.
#[tokio::test]
async fn task_edit_turns_an_existing_row_into_fast_depth() {
    let (tools, memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "обычная строка → быстрая глубина", "body": "б", "priority": "medium" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(card.contains("depth: full"), "ordinary row: {card}");

    // та же строка уходит в Needs attention — сценарий владельца из #1933
    // (#2608: сид IP фикстурой — Analys → In Progress отменён)
    memory
        .set_status("Задачи uwuwu", n, uwuwu_domain::Status::InProgress)
        .await
        .expect("seed in progress");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Needs attention" }),
    )
    .await
    .expect("ход в Needs attention легален");

    // дефект: этот вызов отклоняется как чужой ключ
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "fast" }),
    )
    .await
    .expect("fact_track на существующей строке");

    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(card.contains("depth: fast"), "depth on carrier: {card}");

    // возврат в работу и укороченный контур с текущей стадии;
    // выход из NA — только в стадию-источник (In Progress) и с ответом
    // владельца (#2373)
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "In Progress", "owner_answer": "владелец: возврат в работу" }),
    )
    .await
    .expect("выход из NA в стадию-источник с ответом");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Result review" }),
    )
    .await
    .expect("phase Result review считает флаг с носителя");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Review", "pr": "https://github.com/a/c/pull/1", "verdict": "approve" }),
    )
    .await
    .expect("phase Review считает флаг с носителя (#2279: с вердиктом)");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "In Progress", "owner_answer": "владелец: доработай" }),
    )
    .await
    .expect("возврат из Review в In Progress с причиной (#2608)");
    let res = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Testing" }),
    )
    .await;
    assert!(res.is_err(), "тест-контур закрыт после правки флага");
}

/// fast-строке вход в тест-контур закрыт (#2163, было #1631).
#[tokio::test]
async fn task_edit_fast_depth_cannot_enter_testing() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "fact_track: без тестов", "body": "б", "depth": "fast" }),
    )
    .await
    .expect("create ок");
    let n: u64 = created
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "priority": "medium", "automerge": true }),
    )
    .await
    .expect("поля разбора заполнены (гейт Analys)");
    for to in ["Todo", "In Progress"] {
        call(
            &tools,
            "task_edit",
            json!({ "project": "uwuwu", "number": n, "status": to }),
        )
        .await
        .expect("ход {to} легален");
    }
    let res = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Testing" }),
    )
    .await;
    assert!(res.is_err(), "прямая отправка на тест закрыта флагом");
}

/// #3158 (слово владельца): direct + быстрая глубина легальны —
/// глубина direct-трубу не маршрутизирует; ячейка пишется.
#[tokio::test]
async fn task_edit_fast_depth_on_direct_row_passes_3158() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "direct-строка", "body": "б", "direct": true }),
    )
    .await
    .expect("direct create ок");
    let n = class_receipt_number(&created);
    let res = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "fast" }),
    )
    .await
    .expect("direct + fast правка проходит (#3158)");
    assert!(
        res.contains("updated"),
        "receipt подтверждает правку: {res:?}"
    );
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(
        card.contains("depth: fast"),
        "ячейка глубины записана: {card}"
    );
}

/// #2163: draft — вне пайплайна, укороченная глубина с ним несовместима.
#[tokio::test]
async fn task_edit_fast_depth_refused_on_draft_row() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "draft-строка", "body": "б", "draft": true }),
    )
    .await
    .expect("draft create ок");
    let n = class_receipt_number(&created);
    let res = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "fast" }),
    )
    .await;
    assert!(res.is_err(), "draft + fact_track: {res:?}");
    assert!(
        res.as_ref().err().is_some_and(|e| e.contains("Draft row")),
        "отказ называет причину: {res:?}"
    );
}

/// #2163: мусор в ключе глубины не молча игнорируется — строгий отказ.
#[tokio::test]
async fn task_edit_depth_rejects_garbage() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "strictly boolean", "body": "б" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    let res = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "true" }),
    )
    .await;
    assert!(
        res.as_ref()
            .err()
            .is_some_and(|e| e.contains("неизвестная глубина")),
        "отказ строгого разбора, а не прежний unknown-argument: {res:?}"
    );
}

/// #2163: составная правка «глубина fast + статус Testing» не ведёт
/// строку в тест-контур — гард пары судит по результирующим значениям.
#[tokio::test]
async fn task_edit_fast_depth_with_testing_status_is_refused() {
    let (tools, memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "S2 on+testing", "body": "б", "priority": "medium" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    memory
        .set_status("Задачи uwuwu", n, uwuwu_domain::Status::InProgress)
        .await
        .expect("seed in progress");
    let res = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "fast", "status": "Testing" }),
    )
    .await;
    assert!(
        res.as_ref()
            .err()
            .is_some_and(|e| e.contains("testing contour")),
        "результирующая укороченная глубина закрыла Testing: {res:?}"
    );
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(
        card.contains("depth: full"),
        "ячейка глубины не записана: {card}"
    );
    assert!(
        card.lines()
            .next()
            .is_some_and(|l| l.contains("In Progress")),
        "статус не сдвинут: {card}"
    );
}

/// #2163: обратное направление — «глубина full + статус Testing»
/// проходит: результирующая глубина полная, отказа нет.
#[tokio::test]
async fn task_edit_full_depth_with_testing_status_is_allowed() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "S4 off+testing", "body": "б", "priority": "medium", "depth": "fast" }),
    )
    .await
    .expect("create ок");
    let n = class_receipt_number(&created);
    for to in ["Todo", "In Progress"] {
        call(
            &tools,
            "task_edit",
            json!({ "project": "uwuwu", "number": n, "status": to }),
        )
        .await
        .expect("ход {to} легален");
    }
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "full", "status": "Testing" }),
    )
    .await
    .expect("снятие флага открывает тест-контур");
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(card.contains("depth: full"), "глубина сброшена: {card}");
    assert!(
        card.lines().next().is_some_and(|l| l.contains("Testing")),
        "статус Testing: {card}"
    );
}

/// #2163: не-Полную глубину нельзя поставить на строке, уже стоящей в
/// Testing или Testing review — тест-контур закрывается только выходом.
#[tokio::test]
async fn task_edit_fast_depth_cannot_be_set_inside_testing_contour() {
    let (tools, memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "S3/S5 inside testing", "body": "б", "priority": "medium" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    memory
        .set_status("Задачи uwuwu", n, uwuwu_domain::Status::InProgress)
        .await
        .expect("seed in progress");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Testing" }),
    )
    .await
    .expect("ход в Testing легален");
    for status in ["Testing", "Testing review"] {
        let res = call(
            &tools,
            "task_edit",
            json!({ "project": "uwuwu", "number": n, "depth": "fast" }),
        )
        .await;
        assert!(
            res.as_ref()
                .err()
                .is_some_and(|e| e.contains("testing contour")),
            "флаг в тест-контуре ({status}) отклонён: {res:?}"
        );
        if status == "Testing" {
            call(
                &tools,
                "task_edit",
                json!({ "project": "uwuwu", "number": n, "status": "Testing review" }),
            )
            .await
            .expect("Testing → Testing review");
        }
    }
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(card.contains("depth: full"), "глубина не проникла: {card}");
}

/// #2163: составная правка считает переход по новому значению —
/// ReviewResult → Review открывается в том же вызове, что и глубина.
#[tokio::test]
async fn task_edit_fast_depth_with_review_status_uses_new_value() {
    let (tools, memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "S6 on+review", "body": "б", "priority": "medium" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    memory
        .set_status("Задачи uwuwu", n, uwuwu_domain::Status::InProgress)
        .await
        .expect("seed in progress");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Result review" }),
    )
    .await
    .expect("ход в Result review легален");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "fast", "status": "Review", "pr": "https://github.com/a/c/pull/1", "verdict": "approve" }),
    )
    .await
    .expect("новый флаг открыл ReviewResult → Review");
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(card.contains("depth: fast"), "глубина записана: {card}");
    assert!(
        card.lines().next().is_some_and(|l| l.contains("Review")),
        "статус Review: {card}"
    );
}

/// #2163: глубина возвращается в full той же правкой — тест-контур снова открыт.
#[tokio::test]
async fn task_edit_resets_depth_to_full_and_reopens_testing() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "флаг снимается", "body": "б", "depth": "fast", "priority": "medium" }),
    )
    .await
    .expect("create ок");
    let n = class_receipt_number(&created);
    for to in ["Todo", "In Progress"] {
        call(
            &tools,
            "task_edit",
            json!({ "project": "uwuwu", "number": n, "status": to }),
        )
        .await
        .expect("ход {to} легален");
    }
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "full" }),
    )
    .await
    .expect("флаг снят правкой");
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(
        card.contains("depth: full"),
        "глубина сброшена на носителе: {card}"
    );
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Testing" }),
    )
    .await
    .expect("обычный контур снова открыт");
}

/// #2163: fast-глубину не поставить на строке в Design/Plan review —
/// отказ называет рецепт одной правки; та же правка вместе со статусом
/// In Progress проходит (результирующая стадия судит, патч сильнее).
#[tokio::test]
async fn task_edit_fast_depth_refused_on_design_row() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "fast на Design", "body": "б", "priority": "medium" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    for status in ["Todo", "Design"] {
        call(
            &tools,
            "task_edit",
            json!({ "project": "uwuwu", "number": n, "status": status }),
        )
        .await
        .expect("канонный ход в Design");
    }

    let err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "fast" }),
    )
    .await
    .expect_err("fast на строке в Design отклонён");
    assert!(
        err.contains("has no Design"),
        "отказ называет причину: {err}"
    );
    assert!(
        err.contains("task_edit(depth: \"fast\", status: \"In Progress\")"),
        "отказ называет рецепт одной правки: {err}"
    );
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(card.contains("depth: full"), "ячейка не записана: {card}");
    assert!(
        card.lines().next().is_some_and(|l| l.contains("Design")),
        "статус не сдвинут: {card}"
    );

    // рецепт исполним: та же правка вместе со статусом проходит
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "fast", "status": "In Progress" }),
    )
    .await
    .expect("depth fast + In Progress — результирующая стадия вне Design");
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(card.contains("depth: fast"), "глубина записана: {card}");
    assert!(
        card.lines()
            .next()
            .is_some_and(|l| l.contains("In Progress")),
        "статус In Progress: {card}"
    );
}

/// #2163: выведенный ключ fact_track отклоняется с рецептом depth, а не
/// общим «unknown argument» (живые сессии до деплоя).
#[tokio::test]
async fn task_edit_retired_fact_track_names_depth_recipe() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "retired key", "body": "б" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    let err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "fact_track": true }),
    )
    .await
    .expect_err("выведенный ключ — отказ");
    assert!(err.contains("retired"), "{err}");
    assert!(err.contains("depth: \"fast\""), "рецепт замены: {err}");
}

/// #2163: `fast` на строке в `Plan review` — тот же отказ, что в Design
/// (стадия Design закрыта словом владельца, `Plan review` — её продолжение).
#[tokio::test]
async fn task_edit_fast_depth_refused_on_plan_review_row() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "fast на Plan review", "body": "б", "priority": "medium" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    for status in ["Todo", "Design", "Plan review"] {
        call(
            &tools,
            "task_edit",
            json!({ "project": "uwuwu", "number": n, "status": status }),
        )
        .await
        .expect("канонный ход");
    }
    let err = call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "fast" }),
    )
    .await
    .expect_err("fast на Plan review отклонён");
    assert!(err.contains("Plan review"), "стадия названа: {err}");
    // рецепт исполним и здесь: та же правка со статусом In Progress
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "fast", "status": "In Progress" }),
    )
    .await
    .expect("depth fast + In Progress проходит");
}

/// #2163: правка глубины и статуса одной рукой — `Testing → Review` с
/// `depth: lite` проходит: результирующая стадия вне тест-контура, пара
/// классов не противоречит.
#[tokio::test]
async fn task_edit_lite_depth_with_review_status_in_one_call() {
    let (tools, memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "lite + Review одной рукой", "body": "б", "priority": "medium" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    memory
        .set_status("Задачи uwuwu", n, uwuwu_domain::Status::InProgress)
        .await
        .expect("seed in progress");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "status": "Testing" }),
    )
    .await
    .expect("ход в Testing легален");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "depth": "lite", "status": "Review", "pr": "https://github.com/a/c/pull/1" }),
    )
    .await
    .expect("результирующая стадия вне тест-контура — правка проходит");
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(card.contains("depth: lite"), "глубина записана: {card}");
    assert!(
        card.lines().next().is_some_and(|l| l.contains("Review")),
        "статус Review: {card}"
    );
}

/// #2163: выведенный `fact_track` на create тоже получает рецепт depth.
#[tokio::test]
async fn task_create_retired_fact_track_names_depth_recipe() {
    let (tools, _memory) = hub();
    let err = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "retired create", "body": "б", "fact_track": true }),
    )
    .await
    .expect_err("выведенный ключ — отказ");
    assert!(
        err.contains("retired") && err.contains("depth: \"fast\""),
        "{err}"
    );
}

/// #2163: выведенный тип `legacy` на границе MCP — громкий отказ с рецептом
/// `refactoring`, а не тихий алиас на записи (юнит `parse_task_type` держит
/// только парсер; граничный пин — здесь).
#[tokio::test]
async fn task_create_retired_legacy_type_names_refactoring_recipe() {
    let (tools, _memory) = hub();
    let err = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "legacy create", "body": "б", "type": "legacy" }),
    )
    .await
    .expect_err("выведенный тип — отказ");
    assert!(
        err.contains("is retired (#2163) — merged into refactoring"),
        "{err}"
    );
    assert!(err.contains("send type: \"refactoring\""), "{err}");
}

/// #2163: тот же отказ на правке — ячейка типа строки не меняется.
#[tokio::test]
async fn task_edit_retired_legacy_type_keeps_carrier() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "legacy edit", "body": "б" }),
    )
    .await
    .expect("create ок");
    let n = receipt_number(&created);
    let err = call(
        &tools,
        "task_edit",
        json!({ "number": n, "type": "legacy" }),
    )
    .await
    .expect_err("выведенный тип — отказ");
    assert!(
        err.contains("is retired (#2163) — merged into refactoring"),
        "{err}"
    );
    assert!(err.contains("send type: \"refactoring\""), "{err}");
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("task_get ок");
    assert!(
        card.contains("type: feature"),
        "ячейка типа не тронута: {card}"
    );
}

/// direct + не-Полная глубина взаимоисключающи (#2163): create с обоими —
/// громкий отказ, строка не рождается.
#[tokio::test]
async fn task_create_direct_and_fast_depth_passes_3158() {
    let (tools, _memory) = hub();
    let res = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "оба флага", "body": "б", "direct": true, "depth": "fast" }),
    )
    .await
    .expect("direct + fast create проходит (#3158)");
    assert!(res.contains("direct"), "receipt direct-строки: {res:?}");
}

/// task_edit с одним automerge — непустой патч: до фикса edit не нёс
/// automerge и патч падал «пустой патч» (инструмент до-пометки старых строк).
#[tokio::test]
async fn task_edit_automerge_patch_is_not_empty_at_surface() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "под automerge-патч", "body": "б" }),
    )
    .await
    .expect("create ок");
    let n: u64 = created
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    call(
        &tools,
        "task_edit",
        json!({ "project": "uwuwu", "number": n, "automerge": true }),
    )
    .await
    .expect("automerge-only патч не «пустой»");
}

/// #1166: фабрика записала Branch при спавне — `task edit --pr` без
/// сопутствующего `--branch` остаётся видимым на карточке (рид гейтится
/// веткой; инцидент #1152 — «pr: —» при живом URL).
#[tokio::test]
async fn task_get_renders_pr_after_factory_branch_without_manual_branch_edit() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: branch at spawn", "## Постановка\n\nx.\n").await;

    // Фабрика: task-env создал env → Branch-ячейка от имени ветки ворктри.
    let branch = uwuwu_domain::BranchName::parse("work/task-8").unwrap();
    memory
        .set_branch("Задачи uwuwu", number, &branch)
        .await
        .expect("set_branch");

    // Агент финализирует PR одной командой без --branch.
    call(
        &tools,
        "task_edit",
        json!({ "number": number, "pr": "https://github.com/o/r/pull/9" }),
    )
    .await
    .expect("pr edit");

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    assert!(card.contains("branch: work/task-8"), "{card}");
    assert!(card.contains("pr: https://github.com/o/r/pull/9"), "{card}");
}

/// #1155: docs-only ячейка (вики-артефакт без ветки кода) рендерится в fm —
/// `pr: <URL>`, `branch: —` (инцидент #1153: два раунда ревью на «pr: —»
/// при живом в носителе значении).
#[tokio::test]
async fn task_get_renders_branchless_pr_cell() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: docs-only artifact", "## Постановка\n\nx.\n").await;

    // Агент финализирует docs-only задачу: PR-ячейка = URL вики-артефакта,
    // ветки кода нет и не будет (канон AGENTS.md).
    call(
        &tools,
        "task_edit",
        json!({
            "number": number,
            "pr": "https://github.com/yurvon-screamo/uwuwu-hub/blob/main/docs/Projects/uwuwu/Design%20Spec.md"
        }),
    )
    .await
    .expect("pr edit");

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    assert!(
        card.contains(
            "pr: https://github.com/yurvon-screamo/uwuwu-hub/blob/main/docs/Projects/uwuwu/Design%20Spec.md"
        ),
        "{card}"
    );
    assert!(card.contains("branch: —"), "{card}");
}

/// #1155/saas-project#379: чужовендорный pull-URL на безветочной строке
/// (env:false-проекты) — тот же рендер без вендор-гейта.
#[tokio::test]
async fn task_get_renders_foreign_vendor_pull_url() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: forgejo pull", "## Постановка\n\nx.\n").await;

    call(
        &tools,
        "task_edit",
        json!({
            "number": number,
            "pr": "https://git.saas.example/saas-project/deploy/pulls/9"
        }),
    )
    .await
    .expect("pr edit");

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    assert!(
        card.contains("pr: https://git.saas.example/saas-project/deploy/pulls/9"),
        "{card}"
    );
    assert!(card.contains("branch: —"), "{card}");
}

/// #1604 (срез 1): task_list отдаёт машиночитаемые JSON rows — массив
/// объектов number/status/priority/type/title; двухсловный статус
/// («Needs attention») выживает сериализацию целым полем, канонные имена
/// из словаря MCP-поверхности. Факт до фикса: ответ — текстовая таблица,
/// ручной колоночный парс рвал «Needs attention» на две колонки.
#[tokio::test]
async fn task_list_returns_json_rows_with_two_word_status_intact() {
    let (tools, _memory) = hub();
    // direct-create → In Progress: ребро In Progress → Needs attention
    // легально без аналитик-гейта (тот требует Priority на выходе из Analys)
    let created = call(
        &tools,
        "task_create",
        json!({
            "project": "uwuwu",
            "title": "t: json rows",
            "body": "## Постановка\n\nx.\n",
            "direct": true
        }),
    )
    .await
    .expect("direct create");
    let number: u64 = created
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    call(
        &tools,
        "task_edit",
        json!({ "number": number, "status": "Needs attention" }),
    )
    .await
    .expect("needs attention edit");

    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("list");
    let rows: Value = serde_json::from_str(&list)
        .unwrap_or_else(|e| panic!("ответ не JSON-массив rows: {e}: {list}"));
    let arr = rows.as_array().expect("rows — JSON-массив");
    let row = arr
        .iter()
        .find(|r| r["title"] == "t: json rows")
        .expect("строка в списке");
    assert_eq!(row["number"], json!(number), "номер строки: {row}");
    assert_eq!(
        row["status"],
        json!("Needs attention"),
        "двухсловный статус целым полем: {row}"
    );
    assert_eq!(
        row["priority"],
        json!("medium"),
        "create-дефолт priority канонным именем: {row}"
    );
    assert_eq!(
        row["type"],
        json!("feature"),
        "create-дефолт типа канонным именем (#1271): {row}"
    );
}

/// #2637: поле body_first_edit_at в строках task_list равно метке
/// «(earliest recorded)» полной истории той же строки; строка только
/// с созданием несёт метку создания; строка без записанных ревизий —
/// null. Создание входит как первая ревизия обоих носителей.
#[tokio::test]
async fn task_list_body_first_edit_at_matches_earliest_recorded() {
    let (tools, memory) = hub();
    let create = |title: &'static str, body: &'static str| {
        let tools = tools.clone();
        async move {
            let created = call(
                &tools,
                "task_create",
                json!({ "project": "uwuwu", "title": title, "body": body, "direct": true }),
            )
            .await
            .expect("create");
            class_receipt_number(&created)
        }
    };
    let edited = create("t: first edit stamp", "первая версия").await;
    // Тела растут от версии к версии: shrink-гард мастера (#2624)
    // отказывает радикальной усадке коротких замен.
    for body in [
        "первая версия\n\nвторая версия\n\nстрока продолжения объёма тела строки\n",
        "первая версия\n\nвторая версия\n\nстрока продолжения объёма тела строки\n\nтретья версия и ещё одна строка продолжения объёма\n",
    ] {
        call(
            &tools,
            "task_body",
            json!({ "project": "uwuwu", "number": edited, "body": body }),
        )
        .await
        .expect("replace body");
    }
    let fresh = create("t: create only stamp", "единственная версия").await;
    let bare = create("t: no revisions stamp", "без ревизий").await;
    memory.clear_body_history_for_test(bare);

    let earliest_stamp = |number: u64| {
        let tools = tools.clone();
        async move {
            let card = call(
                &tools,
                "task_get",
                json!({ "project": "uwuwu", "number": number, "history": true }),
            )
            .await
            .expect("card with history");
            let line = card
                .lines()
                .find(|l| l.contains("(earliest recorded)"))
                .unwrap_or_else(|| panic!("метка earliest recorded в истории: {card}"));
            line.split_whitespace()
                .next()
                .expect("метка — первый токен")
                .to_string()
        }
    };
    let edited_stamp = earliest_stamp(edited).await;
    let fresh_stamp = earliest_stamp(fresh).await;

    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("list");
    let rows: Value = serde_json::from_str(&list).expect("ответ — JSON-массив");
    let by_number = |n: u64| {
        rows.as_array()
            .expect("массив")
            .iter()
            .find(|r| r["number"] == json!(n))
            .unwrap_or_else(|| panic!("строка #{n} в списке: {rows}"))
            .clone()
    };
    assert_eq!(
        by_number(edited)["body_first_edit_at"],
        json!(edited_stamp),
        "поле равно метке «(earliest recorded)» той же строки"
    );
    assert_eq!(
        by_number(fresh)["body_first_edit_at"],
        json!(fresh_stamp),
        "только создание — метка создания (первой ревизии), не null"
    );
    assert_eq!(
        by_number(bare)["body_first_edit_at"],
        Value::Null,
        "нет записанных ревизий — null по контракту дескриптора"
    );
}

/// #1604 (срез 1): «доска пуста» программно отличима от «ответ не читается» —
/// пустая доска отдаёт JSON `[]`; отказ чтения идёт isError-конвертом и
/// бросается в скрипте (вне этой поверхности).
#[tokio::test]
async fn task_list_empty_board_reads_as_empty_json_array() {
    let (tools, _memory) = hub();
    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("list");
    let rows: Value = serde_json::from_str(&list).expect("пустая доска — JSON, не таблица");
    assert_eq!(rows, json!([]), "пустая доска — пустой JSON-массив: {list}");
}

/// #2411: task_list по умолчанию — только открытые строки (Done и
/// Deleted отсечены); include_closed=true возвращает все три класса.
#[tokio::test]
async fn task_list_excludes_closed_unless_include_closed() {
    let (tools, memory) = hub();
    let create = |title: &'static str, direct: bool| {
        let tools = &tools;
        async move {
            let created = call(
                tools,
                "task_create",
                json!({ "project": "uwuwu", "title": title, "body": "x", "direct": direct }),
            )
            .await
            .expect("create");
            created
                .trim()
                .split('#')
                .nth(1)
                .and_then(|s| s.split(' ').next())
                .and_then(|s| s.parse::<u64>().ok())
                .expect("номер в ответе")
        }
    };
    let open_n = create("t: open row", true).await;
    let closed_n = create("t: closed row", true).await;
    // Фикстура закрывает завершённую строку: результат (секция
    // «Итог») обязателен — молчаливое Done пустой строки гард
    // #2497 отказывает законно.
    call(
        &tools,
        "task_body",
        json!({ "project": "uwuwu", "number": closed_n, "body": "## Итог\n\nготово" }),
    )
    .await
    .expect("result");
    memory
        .set_status("Задачи uwuwu", closed_n, uwuwu_domain::Status::Todo)
        .await
        .expect("seed todo for close");
    call(
        &tools,
        "task_close",
        json!({ "number": closed_n, "not_planned": false }),
    )
    .await
    .expect("close");
    let deleted_n = create("t: deleted row", false).await;
    call(
        &tools,
        "task_edit",
        json!({ "number": deleted_n, "status": "Deleted", "owner_answer": "дубль" }),
    )
    .await
    .expect("delete с причиной (#2608)");
    // #2733: причина удаления тем же механизмом уходит в ленту
    // комментарием владельца со штампом релея (симметрия ui_repair).
    let deleted_feed = memory
        .latest_comments(deleted_n)
        .await
        .expect("лента удалённой строки");
    let reason = deleted_feed
        .iter()
        .find(|c| c.body == "дубль")
        .expect("причина удаления в ленте");
    assert_eq!(reason.actor_kind, "owner", "актор строки — владелец");
    assert_eq!(
        reason.actor_ref.as_deref(),
        Some("owner_answer"),
        "штамп релея тот же"
    );
    assert_eq!(
        reason.channel,
        uwuwu_usecase::CommentChannel::User,
        "канал — user"
    );

    async fn titles(tools: &ToolHub, args: Value) -> Vec<String> {
        let list = call(tools, "task_list", args).await.expect("list");
        let rows: Value = serde_json::from_str(&list).expect("JSON-массив");
        rows.as_array()
            .expect("rows")
            .iter()
            .filter_map(|r| r["title"].as_str().map(str::to_string))
            .collect()
    }
    let open_only = titles(&tools, json!({ "project": "uwuwu" })).await;
    assert!(
        open_only.iter().any(|t| t == "t: open row"),
        "{open_only:?}"
    );
    assert!(
        !open_only
            .iter()
            .any(|t| t == "t: closed row" || t == "t: deleted row"),
        "закрытые отсечены по умолчанию: {open_only:?}"
    );
    let all = titles(
        &tools,
        json!({ "project": "uwuwu", "include_closed": true }),
    )
    .await;
    for t in ["t: open row", "t: closed row", "t: deleted row"] {
        assert!(all.iter().any(|x| x == t), "{t} в полном списке: {all:?}");
    }
    let _ = open_n;
}

/// #2497 UC-1 (пин tester): главный пользовательский вход — MCP
/// `task_close` — молчаливое Done пустой pre-dev строки отклоняет
/// громко с маркером #2497 и рецептом, строка остаётся открытой;
/// явное отклонение `not_planned=true` закрывает прежним путём.
#[tokio::test]
async fn task_close_silent_done_of_empty_row_refused_via_mcp_2497() {
    let (tools, memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "t: silent close row 2497", "body": "Тело без итога.", "direct": true }),
    )
    .await
    .expect("create");
    let n = class_receipt_number(&created);
    // #2608: закрытие без результата — только can_close-статусы;
    // фикстура ставит Todo прямым сидом носителя.
    memory
        .set_status("Задачи uwuwu", n, uwuwu_domain::Status::Todo)
        .await
        .expect("seed todo");

    // Act: молчаливое закрытие пустой строки через MCP.
    let err = call(
        &tools,
        "task_close",
        json!({ "number": n, "not_planned": false }),
    )
    .await
    .expect_err("молчаливое Done пустой строки отказывается");
    assert!(err.contains("#2497"), "отказ назван маркером: {err}");
    assert!(
        err.contains("not_planned"),
        "рецепт называет явное отклонение: {err}"
    );

    // Assert: строка не закрыта — видна в открытом списке.
    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("list");
    assert!(
        list.contains("t: silent close row 2497"),
        "строка осталась открытой после отказа: {list}"
    );

    // Явное отклонение проводит прежним путём и прячет строку.
    call(
        &tools,
        "task_close",
        json!({ "number": n, "not_planned": true }),
    )
    .await
    .expect("not_planned закрывает");
    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("list after");
    assert!(
        !list.contains("t: silent close row 2497"),
        "строка закрыта явным отклонением: {list}"
    );
}

/// #2422: вход в Review на automerge-строке без явного PR запрещён;
/// тот же переход с PR в патче проходит.
#[tokio::test]
async fn review_entry_automerge_without_pr_refused_with_pr_ok() {
    let (tools, _memory) = hub();
    let created = call(
        &tools,
        "task_create",
        json!({
            "project": "uwuwu",
            "title": "t: review pr gate",
            "body": "x",
            "direct": true,
            "automerge": true
        }),
    )
    .await
    .expect("direct+automerge create");
    let number: u64 = created
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");

    let refused = call(
        &tools,
        "task_edit",
        json!({ "number": number, "status": "Review" }),
    )
    .await
    .expect_err("automerge без PR в Review не пускает");
    assert!(
        refused.contains("PR cell"),
        "отказ называет недостающий PR: {refused}"
    );

    call(
        &tools,
        "task_edit",
        json!({
            "number": number,
            "status": "Review",
            "pr": "https://github.com/a/c/pull/1"
        }),
    )
    .await
    .expect("с явным PR переход проходит");
}

/// #1604 (срез 2): состав вывода task_get заявлен — body_bytes (точный
/// размер тела в UTF-8; потребитель Code Mode сверяет через TextEncoder)
/// и граница хвоста комментов «latest показано of всего». Инстанс 21.11:
/// ложный сплит тела по заголовку-двойнику «## Комменты» стал бы виден
/// сверкой (размер не сойдётся).
#[tokio::test]
async fn task_get_declares_body_bytes_and_comments_window_on_overflow() {
    let (tools, _memory) = hub();
    let body =
        "## Постановка\n\nтело состава вывода.\n\n## Комменты\n\nзаголовок-двойник внутри тела.\n";
    let (number, _) = create_task(&tools, "t: состав вывода", body).await;
    for i in 0..12 {
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": format!("коммент {i}") }),
        )
        .await
        .expect("comment");
    }

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    // Граница хвоста — [api] card_comments, не литерал (uwuwu#1726).
    let window = uwuwu_usecase::runtime_values::card_comments();

    // Потребительская сверка (аналог TextEncoder в Code Mode): заявленное
    // body_bytes == байтам UTF-8 среза тела между fm-блоком и заголовком
    // комментов. Носитель нормализует хвостовой перенос — входную строку
    // не считаем, сверяем то, что реально в выводе.
    let (declared, body_at) = declared_body_start(&card);
    let boundary = format!("\n\n--- comments (latest {window} of 12) ---");
    let body_end = card.find(&boundary).expect("граница хвоста коментов");
    assert_eq!(
        card[body_at..body_end].len(),
        declared,
        "срез тела == заявленному body_bytes: {card}"
    );
    assert!(
        card.contains(&format!("--- comments (latest {window} of 12) ---")),
        "граница хвоста комментов заявлена показано/всего: {card}"
    );
}

/// #1604 (срез 2): в пределах окна состав заявлен без ложной
/// усечённости — «latest N of N».
#[tokio::test]
async fn task_get_comments_window_full_when_within_limit() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: окно целиком", "## П\n\nx.\n").await;
    for i in 0..2 {
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": format!("к {i}") }),
        )
        .await
        .expect("comment");
    }

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    assert!(
        card.contains("--- comments (latest 2 of 2) ---"),
        "полное окно — без «усечённости»: {card}"
    );
}

/// #1604 (тест-ревью Common-1): слово «latest» в заголовке хвоста —
/// обещание состава и порядка: при переполнении окна под ним лежат
/// именно последние N комментов в хронологическом порядке, старейшие
/// остаются за границей.
#[tokio::test]
async fn task_get_comments_tail_carries_latest_window_in_chronological_order() {
    let window = uwuwu_usecase::runtime_values::card_comments();
    let total = window + 2;
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: хвост latest", "## П\n\nx.\n").await;
    for i in 0..total {
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": format!("коммент {i} из {total}") }),
        )
        .await
        .expect("comment");
    }

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let boundary = format!("--- comments (latest {window} of {total}) ---");
    let tail_at = card.find(&boundary).expect("граница хвоста заявлена");
    let tail = &card[tail_at..];
    // Старейшие за границей окна: в хвосте их нет.
    for i in 0..total - window {
        assert!(
            !tail.contains(&format!("коммент {i} из {total}")),
            "старейший {i} за границей окна: {tail}"
        );
    }
    // Оставшиеся идут в хронологическом порядке.
    let mut at = 0;
    for i in total - window..total {
        let marker = format!("коммент {i} из {total}");
        let found = tail[at..]
            .find(&marker)
            .unwrap_or_else(|| panic!("{marker} в хвосте после предыдущего: {}", &tail[at..]));
        at += found;
    }
}
/// #2331: следующее окно ленты — старые комментарии через MCP без
/// дублей с первым окном, с database_id каждого; заголовок называет
/// shown/total и offset.
#[tokio::test]
async fn task_get_comments_next_window_without_duplicates() {
    let window = uwuwu_usecase::runtime_values::card_comments();
    let total = window + 2;
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: окно ленты", "## П\n\nx.\n").await;
    for i in 0..total {
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": format!("коммент {i} из {total}") }),
        )
        .await
        .expect("comment");
    }

    let first = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("первое окно");
    let second = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_offset": window, "comments_limit": window }),
    )
    .await
    .expect("второе окно");

    // Первое окно: свежие, старейших нет.
    assert!(
        first.contains(&format!("коммент {} из {total}", total - 1)),
        "первое окно несёт новейший: {first}"
    );
    assert!(
        !first.contains(&format!("коммент 0 из {total}")),
        "первое окно не несёт старейший: {first}"
    );
    // Второе окно: ровно старейшие за первым, без дублей, по возрастанию,
    // каждый с comment_id.
    let boundary = format!("\n\n--- comments (shown 2 of {total}; offset {window}) ---");
    let tail_at = second.find(&boundary).expect("заголовок второго окна");
    let tail = &second[tail_at..];
    assert!(tail.contains(&format!("коммент 0 из {total}")), "{tail}");
    assert!(tail.contains(&format!("коммент 1 из {total}")), "{tail}");
    assert!(
        !tail.contains(&format!("коммент 2 из {total}")),
        "дубля первого окна нет: {tail}"
    );
    assert_eq!(
        tail.matches("comment_id:").count(),
        2,
        "database_id у каждого: {tail}"
    );
    // Тело режется как прежде: body_bytes сходится со срезом до маркера.
    let (declared, body_at) = declared_body_start(&second);
    assert_eq!(second[body_at..tail_at].len(), declared, "тело: {second}");
}

/// #2331 (ревью, Low): мок-порт окна на ленте больше сотни — прямой
/// пин адресации от свежего края за первой «страницей» носителя.
#[tokio::test]
async fn mock_comments_window_beyond_first_hundred() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: порт окна за сотню", "## П\n\nx.\n").await;
    for i in 0..120 {
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": format!("коммент {i} из 120") }),
        )
        .await
        .expect("comment");
    }
    let window = memory
        .comments_window(number, 105, 5)
        .await
        .expect("окно порта");
    assert_eq!(window.total, 120);
    let bodies: Vec<&str> = window.comments.iter().map(|c| c.body.as_str()).collect();
    assert_eq!(
        bodies,
        vec![
            "коммент 10 из 120",
            "коммент 11 из 120",
            "коммент 12 из 120",
            "коммент 13 из 120",
            "коммент 14 из 120"
        ],
        "окно за сотней по возрастанию: {bodies:?}"
    );
    assert!(
        window.comments.iter().all(|c| c.database_id.is_some()),
        "database_id у каждого"
    );
}

/// #2546: коммент с сессией в dev-слоте штампуется actor_kind роли
/// слота («developer»), а не абстрактным «agent» — из этого штампа
/// UI рисует подпись роли автора.
#[tokio::test]
async fn task_comment_with_session_stamps_slot_actor() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: actor stamp", "## П\n\nx.\n").await;
    let session = "ses_actor2546";
    call(
        &tools,
        "task_claim",
        json!({ "number": number, "session": session }),
    )
    .await
    .expect("заявка dev-слота");
    call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "по сессии слота", "session": session }),
    )
    .await
    .expect("коммент с сессией");
    let card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_channel": "dev" }),
    )
    .await
    .expect("карточка dev");
    assert!(card.contains("по сессии слота"), "{card}");
    assert!(
        card.contains("actor: developer"),
        "штамп роли слота: {card}"
    );
}

/// #2399 UC-4: каналы комментариев сквозь MCP — явный канал пишется,
/// ответ наследует канал цели, без канала — пользовательский,
/// фильтр task_get режет ленту по каналу, мусор/system/чужой парный
/// при известной сессии отклоняются до записи.
#[tokio::test]
async fn task_comment_channels_filter_and_defaults() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: каналы", "## П\n\nx.\n").await;
    let dev_receipt = call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "вердикт пары", "channel": "dev" }),
    )
    .await
    .expect("коммент в канале dev");
    assert!(dev_receipt.contains("channel: dev"), "{dev_receipt}");
    let dev_id = dev_receipt
        .split("comment_id: ")
        .nth(1)
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
        .expect("comment_id в квитанции");
    call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "принято, смотрю" }),
    )
    .await
    .expect("коммент в пользовательском канале по умолчанию");
    call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "ответ в треде", "reply_to": dev_id }),
    )
    .await
    .expect("ответ наследует канал цели");
    let dev_card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_channel": "dev" }),
    )
    .await
    .expect("карточка канала dev");
    assert!(dev_card.contains("channel dev"), "{dev_card}");
    assert!(dev_card.contains("вердикт пары"), "{dev_card}");
    assert!(dev_card.contains("ответ в треде"), "{dev_card}");
    assert!(!dev_card.contains("принято, смотрю"), "{dev_card}");
    let user_card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_channel": "user" }),
    )
    .await
    .expect("карточка канала user");
    assert!(user_card.contains("принято, смотрю"), "{user_card}");
    assert!(!user_card.contains("вердикт пары"), "{user_card}");
    assert!(
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": "x", "channel": "bogus" }),
        )
        .await
        .is_err(),
        "мусорный канал обязан отказать"
    );
    assert!(
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": "x", "channel": "system" }),
        )
        .await
        .is_err(),
        "системный канал агенту запрещён"
    );
    // Сессия в dev-слоте: чужой парный канал отклоняется, свой — нет.
    let session = "ses_testdev2399";
    call(
        &tools,
        "task_claim",
        json!({ "number": number, "session": session }),
    )
    .await
    .expect("заявка dev-слота");
    assert!(
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": "x", "channel": "test", "session": session }),
        )
        .await
        .is_err(),
        "чужой парный канал отклоняется"
    );
    call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "по сессии", "session": session }),
    )
    .await
    .expect("канал по роли сессии");
    let dev_card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_channel": "dev" }),
    )
    .await
    .expect("карточка dev после сессии");
    assert!(dev_card.contains("по сессии"), "{dev_card}");
    assert!(
        call(
            &tools,
            "task_get",
            json!({ "number": number, "comments_channel": "bogus" }),
        )
        .await
        .is_err(),
        "мусорный фильтр канала отклоняется"
    );
    // Гард канала един для наследования (#2399 ревью): ответ числовым
    // reply_to не увозит пост в чужой парный или системный канал.
    let foreign = _memory
        .post_comment_in_channel(
            number,
            "чужой парный коммент",
            uwuwu_usecase::CommentChannel::Test,
            None,
        )
        .await
        .expect("чужой коммент напрямую в носитель");
    let sys = _memory
        .post_comment(number, "служебный коммент конвейера")
        .await
        .expect("системный коммент напрямую в носитель");
    assert!(
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": "x", "reply_to": foreign.database_id.unwrap().to_string(), "session": session }),
        )
        .await
        .is_err(),
        "наследование чужого парного канала при известной сессии отклоняется"
    );
    assert!(
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": "x", "reply_to": sys.database_id.unwrap().to_string(), "session": session }),
        )
        .await
        .is_err(),
        "наследование системного канала отклоняется"
    );
    assert!(
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": "x", "reply_to": sys.database_id.unwrap().to_string() }),
        )
        .await
        .is_err(),
        "системный канал запрещён и без сессии"
    );
}

/// #2399 UC-4 (tester): offset/limit окна считаются ВНУТРИ канала —
/// фильтр применяется до сдвига, total заголовка — честное число
/// канала, окно за концом канала называет его границы, а не молчит
/// и не показывает чужой канал.
#[tokio::test]
async fn task_get_channel_window_counts_offset_within_channel() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: окно канала", "## П\n\nx.\n").await;
    // Чередование каналов: dev1, user1, dev2, user2, dev3.
    for (text, channel) in [
        ("dev1", Some("dev")),
        ("user1", None),
        ("dev2", Some("dev")),
        ("user2", None),
        ("dev3", Some("dev")),
    ] {
        let mut args = json!({ "number": number, "text": text });
        if let Some(ch) = channel {
            args["channel"] = json!(ch);
        }
        call(&tools, "task_comment", args)
            .await
            .expect("коммент канала");
    }
    // offset 1 внутри dev: новейшие dev пропущены, виден dev2, не dev3.
    let card = call(
        &tools,
        "task_get",
        json!({
            "number": number,
            "comments_channel": "dev",
            "comments_offset": 1,
            "comments_limit": 1,
        }),
    )
    .await
    .expect("окно канала со сдвигом");
    assert!(
        card.contains("--- comments (shown 1 of 3; channel dev; offset 1) ---"),
        "заголовок называет канал и его total: {card}"
    );
    assert!(card.contains("dev2"), "в окне второй свежий dev: {card}");
    assert!(
        !card.contains("dev3"),
        "новейший dev сдвинут offset: {card}"
    );
    assert!(!card.contains("user1") && !card.contains("user2"), "{card}");
    // offset за концом канала: shown 0 of 3, секция не исчезает.
    let beyond = call(
        &tools,
        "task_get",
        json!({
            "number": number,
            "comments_channel": "dev",
            "comments_offset": 3,
            "comments_limit": 2,
        }),
    )
    .await
    .expect("окно за концом канала");
    assert!(
        beyond.contains("--- comments (shown 0 of 3; channel dev; offset 3) ---"),
        "пустое канальное окно называет границы: {beyond}"
    );
}

/// #2399 UC-4 (tester): явный канал старше канала цели ответа —
/// пост с reply_to на dev-коммент и явным user падает в user
/// (и наоборот), тред не переезжает молча.
#[tokio::test]
async fn task_comment_explicit_channel_overrides_reply_target() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: приоритет канала", "## П\n\nx.\n").await;
    let dev_receipt = call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "цель dev", "channel": "dev" }),
    )
    .await
    .expect("dev-цель");
    let dev_id = dev_receipt
        .split("comment_id: ")
        .nth(1)
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
        .expect("comment_id в квитанции")
        .to_string();
    let receipt = call(
        &tools,
        "task_comment",
        json!({
            "number": number,
            "text": "явный user поверх dev-цели",
            "reply_to": dev_id,
            "channel": "user",
        }),
    )
    .await
    .expect("явный канал принят");
    assert!(receipt.contains("channel: user"), "{receipt}");
    let user_card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_channel": "user" }),
    )
    .await
    .expect("карточка user");
    assert!(
        user_card.contains("явный user поверх dev-цели"),
        "{user_card}"
    );
    let dev_card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_channel": "dev" }),
    )
    .await
    .expect("карточка dev");
    assert!(
        !dev_card.contains("явный user поверх dev-цели"),
        "{dev_card}"
    );
    // Обратное направление: явный dev поверх цели в user-канале.
    let user_receipt = call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "цель user" }),
    )
    .await
    .expect("user-цель по умолчанию");
    let user_id = user_receipt
        .split("comment_id: ")
        .nth(1)
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
        .expect("comment_id в квитанции")
        .to_string();
    let receipt = call(
        &tools,
        "task_comment",
        json!({
            "number": number,
            "text": "явный dev поверх user-цели",
            "reply_to": user_id,
            "channel": "dev",
        }),
    )
    .await
    .expect("обратный явный канал принят");
    assert!(receipt.contains("channel: dev"), "{receipt}");
    let dev_card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_channel": "dev" }),
    )
    .await
    .expect("карточка dev после обратного");
    assert!(
        dev_card.contains("явный dev поверх user-цели"),
        "{dev_card}"
    );
    let user_card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_channel": "user" }),
    )
    .await
    .expect("карточка user после обратного");
    assert!(
        !user_card.contains("явный dev поверх user-цели"),
        "{user_card}"
    );
}

/// #2331: кастомный comments_limit без offset — укороченное свежее окно;
/// offset за концом ленты — заголовок «shown 0 of total», а не тишина.
#[tokio::test]
async fn task_get_comments_limit_and_beyond_end_window() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: предел окна", "## П\n\nx.\n").await;
    for i in 0..5 {
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": format!("коммент {i} из 5") }),
        )
        .await
        .expect("comment");
    }
    let card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_limit": 3 }),
    )
    .await
    .expect("окно из трёх");
    assert!(
        card.contains("--- comments (latest 3 of 5) ---"),
        "заголовок кастомного окна: {card}"
    );
    assert!(card.contains("коммент 4 из 5"), "{card}");
    assert!(!card.contains("коммент 1 из 5"), "старше окна нет: {card}");

    let beyond = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_offset": 5, "comments_limit": 3 }),
    )
    .await
    .expect("окно за концом");
    assert!(
        beyond.contains("--- comments (shown 0 of 5; offset 5) ---"),
        "пустое окно называет границы: {beyond}"
    );
}

/// #2331 (NFT-1): кап объёма — громкий отказ с границами, не обрезка;
/// вне-диапазонные и нецелые значения окна тоже отказ.
#[tokio::test]
async fn task_get_comments_window_cap_refuses_loudly() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: кап окна", "## П\n\nx.\n").await;
    for (args, needle) in [
        (
            json!({ "comments_offset": 491, "comments_limit": 10 }),
            "500",
        ),
        (json!({ "comments_limit": 51 }), "1..=50"),
        (json!({ "comments_limit": 0 }), "1..=50"),
        (json!({ "comments_offset": -1 }), ">= 0"),
    ] {
        let mut full = json!({ "number": number });
        full.as_object_mut()
            .expect("object")
            .extend(args.as_object().expect("object").clone());
        let err = call(&tools, "task_get", full)
            .await
            .expect_err("громкий отказ");
        assert!(
            err.contains(needle),
            "отказ называет границу {needle}: {err}"
        );
    }
    let err = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_offset": "десять" }),
    )
    .await
    .expect_err("нецелый offset — отказ");
    assert!(err.contains("comments_offset"), "{err}");
}

/// #2331: дескриптор task_get рекламирует аргументы окна комментариев.
#[test]
fn task_get_descriptor_advertises_comments_window_args() {
    let list = tool_descriptors();
    let get = list
        .as_array()
        .expect("каталог")
        .iter()
        .find(|t| t["name"].as_str() == Some("task_get"))
        .expect("task_get в каталоге");
    let props = &get["inputSchema"]["properties"];
    for key in ["comments_offset", "comments_limit"] {
        assert!(props.get(key).is_some(), "{key} в схеме: {props}");
    }
}

/// #1604 (тест-ревью Common-2): сериализация компактная — одна строка;
/// pretty парсится так же и тесты проходят, но на большой доске съедает
/// окно показа финального результата.
#[tokio::test]
async fn task_list_json_is_single_line_compact() {
    let (tools, _memory) = hub();
    create_task(&tools, "t: компакт", "## П\n\nx.\n").await;

    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("list");
    assert!(
        !list.contains('\n'),
        "компактный JSON — одна строка: {list}"
    );
    let rows: Value = serde_json::from_str(&list).expect("одна строка — валидный JSON");
    assert!(
        rows.as_array()
            .expect("массив rows")
            .iter()
            .any(|r| r["title"] == "t: компакт"),
        "строка в списке: {list}"
    );
}

/// #1604 (тест-ревью Common-3): опечатка в проекте — громкий отказ
/// с именем проекта для обоих тулов чтения, не тихий пустой список
/// (симптом #1548) и не карточка чужой доски с тем же номером.
#[tokio::test]
async fn unknown_project_is_a_loud_error_for_list_and_get() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: опечатка в проекте", "## П\n\nx.\n").await;

    let list_err = call(&tools, "task_list", json!({ "project": "опечатка" }))
        .await
        .expect_err("неизвестный проект — отказ");
    assert!(
        list_err.contains("опечатка"),
        "имя проекта в отказе: {list_err}"
    );
    let get_err = call(
        &tools,
        "task_get",
        json!({ "number": number, "project": "опечатка" }),
    )
    .await
    .expect_err("неизвестный проект — отказ");
    assert!(
        get_err.contains("опечатка"),
        "имя проекта в отказе: {get_err}"
    );
}

/// #1604 (срез 2): body_bytes — байты UTF-8, а не символы. Проба несёт
/// астральный эмодзи: только он разводит все три единицы — байты (4),
/// chars (1) и UTF-16-единицы JS `.length` (2); без астральности третья
/// единица совпадает с chars и проверка слепа.
#[tokio::test]
async fn task_get_body_bytes_counts_utf8_bytes_not_chars_on_astral_emoji() {
    let (tools, _memory) = hub();
    // Носитель нормализует хвостовой перенос — входную строку create не
    // считаем; сверяем срез тела как он реально лежит в выводе.
    let (number, _) = create_task(
        &tools,
        "t: байты, не символы",
        "## Постановка\n\nзапуск 🚀 ок.\n",
    )
    .await;

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    // Комментов у карточки нет — секции хвоста нет и срез тела идёт до
    // конца вывода; иначе в срез попал бы чужой контент.
    assert!(
        !card.contains("--- comments"),
        "секции хвоста нет, срез до конца вывода: {card}"
    );
    let (declared, body_at) = declared_body_start(&card);
    let slice = &card[body_at..];
    assert_ne!(
        slice.chars().count(),
        slice.len(),
        "проба обязана разводить символы и байты: {slice}"
    );
    assert_eq!(
        declared,
        slice.len(),
        "заявлены байты UTF-8, не chars: {card}"
    );
    assert_ne!(
        slice.encode_utf16().count(),
        slice.chars().count(),
        "эмодзи астральный: единицы UTF-16 и chars расходятся"
    );
}

/// #1604 (срез 2): карточка без комментов не несёт секцию хвоста —
/// заголовок «latest 0 of 0» вводил бы в заблуждение так же, как
/// молчаливый сброс сверх 10 до среза 2.
#[tokio::test]
async fn task_get_without_comments_carries_no_comments_section() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: без комментов", "## Постановка\n\nтихо.\n").await;

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    assert!(
        !card.contains("--- comments"),
        "секции хвоста нет, а не «latest 0 of 0»: {card}"
    );
    assert!(
        card.contains("body_bytes: "),
        "состав заявлен и без хвоста: {card}"
    );
}

/// #1632+#1604: зеркало шапки (strip_task_get_header в фазе записи)
/// собрано из РЕАЛЬНОГО рендера task_get, не из рукописной шапки, и от
/// card[0..] — тайтл-строка включительно, ровно то, что агент копирует
/// из карточки (старт от fm_start не ловит дрейф «новая первая
/// строка»): копия вывода карточки в task_body срезает шапку целиком
/// (все наборы ключей, включая body_bytes), тело на носителе чистое
/// (ADR-105); шапка без тела — отказ «нет эффективного контента»
/// (#1572) с хвостовым переносом и без него (терминатор #1604),
/// носитель цел.
#[tokio::test]
async fn task_body_strips_the_real_render_header_and_refuses_header_only() {
    let (tools, memory) = hub();
    let body = "## Постановка\n\nчистое тело носителя.\n";
    let (number, _) = create_task(&tools, "t: зеркало шапки", body).await;

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let body_at = card.find(body).expect("тело в выводе карточки");
    let copied = &card[..body_at + body.len()];

    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": copied }),
    )
    .await
    .expect("task_body ок");
    assert!(receipt.contains("replaced"), "квитанция: {receipt}");

    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored, body, "тело без шапки: {stored}");

    let header_only = &card[..body_at];
    let err = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": header_only }),
    )
    .await
    .expect_err("шапка без тела — отказ");
    assert!(
        err.contains("effective content"),
        "отказ называет отсутствие эффективного контента: {err}"
    );
    let err2 = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": header_only.trim_end() }),
    )
    .await
    .expect_err("шапка без переноса — тоже отказ");
    assert!(
        err2.contains("effective content"),
        "отказ без хвостового переноса: {err2}"
    );
    let intact = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(intact, body, "оба отказа не трогают носитель");
}

/// #1637: CRLF-копия реальной карточки task_get срезается на границе
/// task_body; байты тела остаются CRLF — сервер не нормализует контент.
#[tokio::test]
async fn task_body_strips_crlf_real_render_header() {
    let (tools, memory) = hub();
    let body = "## Постановка\n\nчистое тело носителя.\n";
    let (number, _) = create_task(&tools, "t: CRLF-зеркало", body).await;

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let body_at = card.find(body).expect("тело в выводе карточки");
    let copied = &card[..body_at + body.len()];
    let crlf = copied.replace('\n', "\r\n");

    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": &crlf }),
    )
    .await
    .expect("task_body ок");
    assert!(receipt.contains("replaced"), "квитанция: {receipt}");

    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(
        stored,
        body.replace('\n', "\r\n"),
        "тело без шапки: {stored}"
    );
}

/// #1637: CRLF-шапка без тела упирается в отказ #1572 и не трогает носитель.
#[tokio::test]
async fn task_body_refuses_crlf_header_only() {
    let (tools, memory) = hub();
    let body = "## Постановка\n\nчистое тело.\n";
    let (number, _) = create_task(&tools, "t: CRLF-шапка без тела", body).await;

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let body_at = card.find(body).expect("тело в выводе карточки");
    let crlf_header = card[..body_at].replace('\n', "\r\n");
    let before = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;

    let err = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": &crlf_header }),
    )
    .await
    .expect_err("CRLF-шапка без тела — отказ");
    assert!(
        err.contains("effective content"),
        "отказ называет пустой эффективный контент: {err}"
    );
    let intact = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(intact, before, "носитель цел: {intact}");
}

/// #1637: task_create получает CRLF-копию карточки — новая строка несёт
/// чистое тело без тайтл-строки рендера и fm-блока.
#[tokio::test]
async fn task_create_strips_crlf_card_header() {
    let (tools, memory) = hub();
    let body = "## Постановка\n\nчистое тело носителя.\n";
    let (number, _) = create_task(&tools, "t: источник CRLF", body).await;
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let body_at = card.find(body).expect("тело в выводе карточки");
    let crlf_card = format!(
        "{}{}",
        card[..body_at].replace('\n', "\r\n"),
        body.replace('\n', "\r\n")
    );

    let text = call(
        &tools,
        "task_create",
        json!({ "title": "t: CRLF create", "body": &crlf_card }),
    )
    .await
    .expect("create ок");
    let created = memory
        .read_issue("Задачи uwuwu", receipt_number(&text))
        .await
        .expect("read")
        .body;
    assert!(!created.contains("--- fm ---"), "fm вырезан: {created}");
    assert!(
        !created.contains("t: источник CRLF"),
        "тайтл-строка вырезана: {created}"
    );
    assert!(
        created.contains("чистое тело носителя."),
        "тело доставлено: {created}"
    );
}

/// Тестер #1637 (Low код-ревью): точный оракул на связке MCP — create из
/// CRLF-копии карточки даёт те же байты, что create из чистого CRLF-тела.
/// Прежний пин проверял только `contains` и пропустил бы обрезку тела.
#[tokio::test]
async fn task_create_strips_crlf_card_header_byte_exact() {
    let (tools, memory) = hub();
    let body = "## Постановка\r\n\r\nчистое тело.\r\n";
    let (number, _) = create_task(&tools, "t: CRLF-источник точного оракула", body).await;
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let body_at = card.find(body).expect("тело в выводе карточки");
    let crlf_card = format!("{}{}", card[..body_at].replace('\n', "\r\n"), body);

    let (control, _) = create_task(&tools, "t: контроль CRLF create", body).await;
    let control_stored = memory
        .read_issue("Задачи uwuwu", control)
        .await
        .expect("read control")
        .body;

    let text = call(
        &tools,
        "task_create",
        json!({ "title": "t: CRLF create точный оракул", "body": &crlf_card }),
    )
    .await
    .expect("task_create");
    let created = memory
        .read_issue("Задачи uwuwu", receipt_number(&text))
        .await
        .expect("read created")
        .body;
    assert_eq!(
        created, control_stored,
        "create из CRLF-копии = create из чистого тела, байт-в-байт: {created}"
    );
    assert!(
        !created.contains("t: CRLF-источник точного оракула"),
        "тайтл-строка рендера не легла: {created}"
    );
    assert!(!created.contains("--- fm ---"), "fm-блок не лёг: {created}");
}

/// #1664: голый CRLF-легаси-fm (без карточки task_get) проходит второй
/// стриппер границы; носитель несёт чистое тело, квитанция честная.
#[tokio::test]
async fn task_body_strips_crlf_legacy_fm() {
    let (tools, memory) = hub();
    let body = "## Постановка\n\nчистое тело.\n";
    let (number, _) = create_task(&tools, "t: CRLF-fm", body).await;
    let crlf_body = body.replace('\n', "\r\n");
    let with_fm = format!("---\r\ntitle: legacy\r\nstatus: Draft\r\n---\r\n\r\n{crlf_body}");

    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": &with_fm }),
    )
    .await
    .expect("task_body ок");
    assert!(receipt.contains("replaced"), "квитанция: {receipt}");

    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored, crlf_body, "тело без fm: {stored}");
    assert!(
        receipt.contains(&uwuwu_usecase::body_hash(&stored)),
        "хэш квитанции = хэш записанного тела: {receipt}"
    );
}

/// #1664: один CRLF-fm без эффективного контента упирается в отказ #1572.
#[tokio::test]
async fn task_body_refuses_crlf_fm_only() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: CRLF-fm-only", &big_body()).await;
    let before = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;

    let err = call(
        &tools,
        "task_body",
        json!({
            "number": number,
            "body": "---\r\ntitle: x\r\nstatus: Draft\r\n---\r\n\r\n"
        }),
    )
    .await
    .expect_err("CRLF-fm без тела — отказ");
    assert!(
        err.contains("effective content"),
        "отказ называет пустой эффективный контент: {err}"
    );
    let intact = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(intact, before, "носитель цел");
}

/// #1664: task_create с CRLF-легаси-fm даёт те же байты, что create из
/// чистого CRLF-тела.
#[tokio::test]
async fn task_create_strips_crlf_legacy_fm_byte_exact() {
    let (tools, memory) = hub();
    let body = "## Постановка\r\n\r\nчистое тело.\r\n";
    let (control, _) = create_task(&tools, "t: контроль CRLF-create", body).await;
    let control_stored = memory
        .read_issue("Задачи uwuwu", control)
        .await
        .expect("read control")
        .body;
    let with_fm = format!("---\r\ntitle: legacy\r\nstatus: Draft\r\n---\r\n\r\n{body}");

    let text = call(
        &tools,
        "task_create",
        json!({ "title": "t: CRLF-fm create", "body": &with_fm }),
    )
    .await
    .expect("task_create ок");
    let created = memory
        .read_issue("Задачи uwuwu", receipt_number(&text))
        .await
        .expect("read created")
        .body;
    assert_eq!(created, control_stored, "байт-в-байт: {created}");
    assert!(!created.contains("status: Draft"), "fm не лёг: {created}");
}

/// #1664 (tester): acceptance — декларированная «task_body → контрольное
/// task_get → чистое тело» плюс идемпотентность квитанции. Живая проба ветки
/// делала то же через MCP-вызовы: fm-маркер в носителе не появляется, тело
/// байт-в-байт, повтор записи того же входа даёт те же байты и body_hash.
#[tokio::test]
async fn task_body_crlf_fm_readback_is_clean_and_idempotent() {
    let (tools, memory) = hub();
    let body = "## Постановка\r\n\r\nчистое тело.\r\n";
    let (number, _) = create_task(&tools, "t: CRLF-fm readback", &body.replace("\r\n", "\n")).await;
    let with_fm = format!("---\r\ntitle: legacy\r\nstatus: Draft\r\n---\r\n\r\n{body}");

    let first = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": &with_fm }),
    )
    .await
    .expect("task_body ок");

    // контрольное task_get: записанное тело читается, fm-маркер не появляется
    let get = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("task_get ок");
    assert!(get.contains("чистое тело."), "тело в task_get: {get}");
    assert!(!get.contains("title: legacy"), "fm ушёл в task_get: {get}");

    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored, body, "носитель байт-в-байт: {stored}");

    // повтор той же записи — те же байты и та же хэш-квитанция
    let second = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": &with_fm }),
    )
    .await
    .expect("task_body повтор ок");
    let stored_again = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored_again, body, "идемпотентность байт: {stored_again}");
    // каждую квитанцию сверяем с хэшом записанного тела: если body_hash
    // пропал хотя бы из одной, обе стороны Option были бы None и сравнение
    // двух Options прошло бы зелёным (Low-1 тест-ревью)
    let first_hash = first
        .split("body_hash: ")
        .nth(1)
        .map(str::trim)
        .expect("первая квитанция несёт body_hash");
    let second_hash = second
        .split("body_hash: ")
        .nth(1)
        .map(str::trim)
        .expect("повторная квитанция несёт body_hash");
    let expected_hash = uwuwu_usecase::body_hash(body);
    assert_eq!(
        first_hash,
        expected_hash.as_str(),
        "хэш первой квитанции честный: {first}"
    );
    assert_eq!(
        second_hash,
        expected_hash.as_str(),
        "хэш второй квитанции честный: {second}"
    );
}

/// Дословная ветка предиката на MCP-поверхности (#2706): MemoryHub
/// отдаёт тело как записано — «## Итог» в середине тела пишется
/// байт-в-байт и подтверждается, квитанция — хэш отправленного.
#[tokio::test]
async fn task_body_itog_in_middle_verbatim_on_memory_hub() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: итог в середине", "## Постановка\n\nтекст.\n").await;
    let body = "## Постановка\n\nтекст постановки\n\n## Итог\n\nтекст итога\n\n## Проверка\n\nтекст проверки\n";
    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": body }),
    )
    .await
    .expect("task_body ок на дословном носителе");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored, body, "носитель байт-в-байт: {stored}");
    let hash = receipt
        .split("body_hash: ")
        .nth(1)
        .map(str::trim)
        .expect("квитанция несёт body_hash");
    assert_eq!(
        hash,
        uwuwu_usecase::body_hash(body).as_str(),
        "квитанция: {receipt}"
    );
}

/// #1604 (ревью раунда 5, Low-2) + #2149: строгость зеркала держится и на
/// актуальной 8-ключевой форме (fact_track + body_bytes после слива
/// #1631) — чужая строка между type и body_hash ломает срез, и копия
/// карточки не срезается. Гард #2149 её отклоняет: мусор в тело не пишется.
/// Пин самой срезки живёт в юните `task_get_header_partial_or_foreign_is_kept`.
#[tokio::test]
async fn task_body_refuses_real_render_header_with_foreign_line() {
    let (tools, memory) = hub();
    let (number, _) = create_task(
        &tools,
        "t: чужая строка в шапке",
        "## Постановка\n\nчистое тело.\n",
    )
    .await;
    let body = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let fm_start = card.find("--- fm ---").expect("fm-блок");
    let body_at = card.find(&body).expect("тело в выводе карточки");
    let header = &card[fm_start..body_at];

    let at = header.find("body_hash: ").expect("body_hash в шапке");
    let poisoned = format!("{}чужой ключ: x\n{}", &header[..at], &header[at..]);
    let payload = format!("{poisoned}{body}");

    let err = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": &payload }),
    )
    .await
    .expect_err("скопированная карточка отклоняется");
    assert!(err.contains("embedded"), "причина отказа: {err}");
    assert!(err.contains("line"), "строка находки: {err}");

    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(
        stored, body,
        "чужой ключ ломает срез — но гард не даёт мусору лечь в тело: {stored}"
    );
}

/// #1604 (ревью Low): null-хвост закреплён через хендлер task_list, не
/// только юнит-тестом хелпера — сид-строка с Status::Empty,
/// Priority::Empty и без типа даёт все три null-ячейки разом.
#[tokio::test]
async fn task_list_renders_null_cells_for_empty_status_priority_and_type() {
    let memory = Arc::new(MemoryHub::with_seed(Some((7, uwuwu_domain::Status::Empty))));
    let board: Arc<dyn uwuwu_usecase::TaskBoardRepo> = memory.clone();
    let (tools, _aux) = tool_hub_on_board(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
        board,
        memory,
    );

    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("list");
    let rows: Value = serde_json::from_str(&list).expect("rows — JSON");
    let row = rows
        .as_array()
        .expect("массив rows")
        .iter()
        .find(|r| r["number"] == json!(7))
        .expect("сид-строка в списке");
    assert_eq!(row["status"], Value::Null, "Status::Empty → null: {row}");
    assert_eq!(
        row["priority"],
        Value::Null,
        "Priority::Empty → null: {row}"
    );
    assert_eq!(row["type"], Value::Null, "тип отсутствует → null: {row}");
}

/// #1155 (поручение владельца): автомерж-ячейка живёт на mock-носителе —
/// create пишет дефолт on, edit переключает, fm рендерит фактическое
/// состояние (без хранения на носителе fm и тик стенда врали «false»).
/// Приёмочный путь MCP-клиента (#1298): tools/list поверх протокола
/// (POST /mcp) отдаёт схему task_create.type, совпадающую с валидацией —
/// выпиленные #1135 idea/analys в списке не обещаются, а вызов с ними
/// громко отвергается до мутаций доски.
#[tokio::test]
async fn mcp_tools_list_serves_canonical_task_types_only() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (tools, _memory) = hub();
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let state = Arc::new(super::McpState {
        tools: tools.clone(),
        oauth: Some(gate),
    });
    let app = super::mcp_router(state);

    let post = |body: Value| {
        Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };

    // tools/list: в схеме type только канон 9 типов.
    let res = app
        .clone()
        .oneshot(post(
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap();
    let schema_type = json["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "task_create")
        .expect("task_create в tools/list")["inputSchema"]["properties"]["type"]["description"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        !schema_type.contains("idea") && !schema_type.contains("analys"),
        "схема обещает выпиленное: {schema_type}"
    );
    for canonical in [
        "bug",
        "spike",
        "docs",
        "other",
        "feature",
        "refactoring",
        "qa",
        "infrastructure",
    ] {
        assert!(
            schema_type.split('|').any(|t| t.trim() == canonical),
            "«{canonical}» нет в схеме: {schema_type}"
        );
    }
    assert!(
        !schema_type.contains("legacy"),
        "слитый тип не рекламируется (#2163): {schema_type}"
    );

    // tools/call с выпиленным типом — громкий отказ, доска не мутируется.
    let res = app
        .oneshot(post(json!({
            "jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{"name":"task_create","arguments":{
                "project":"uwuwu","title":"т: idea не по схеме","type":"idea"
            }}
        })))
        .await
        .unwrap();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["result"]["isError"], Value::Bool(true));
    let text = json["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(text.contains("unknown type"), "{text}");
    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("list");
    assert!(
        !list.contains("т: idea не по схеме"),
        "отказ валидации создал строку: {list}"
    );
}

/// Статусная строка схемы task_edit несёт весь канон статусов доски
/// (#1413): агент конвейера ставит статусы по методичке — дрейф
/// «статус есть в каноне, нет в схеме тула» ловится здесь, а не в
/// рантайме (семейство пина типов #1298).
#[tokio::test]
async fn mcp_task_edit_schema_lists_canonical_statuses() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (tools, _memory) = hub();
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let state = Arc::new(super::McpState {
        tools: tools.clone(),
        oauth: Some(gate),
    });
    let app = super::mcp_router(state);

    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap();
    let schema_status = json["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "task_edit")
        .expect("task_edit в tools/list")["inputSchema"]["properties"]["status"]["description"]
        .as_str()
        .unwrap()
        .to_string();
    let list = schema_status
        .split_once("canon status:")
        .map(|(_, rest)| rest)
        .unwrap_or(&schema_status);
    for canonical in [
        "Draft",
        "Analys",
        "Todo",
        "Design",
        "Plan review",
        "In Progress",
        "Result review",
        "Testing",
        "Testing review",
        "Review",
        "Needs attention",
        "Wait",
    ] {
        assert!(
            list.split('/').any(|s| s.trim() == canonical),
            "«{canonical}» нет в схеме task_edit: {schema_status}"
        );
    }
}

#[tokio::test]
async fn automerge_cell_roundtrips_on_mock_carrier() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: automerge roundtrip", "## Постановка\n\nx.\n").await;

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    assert!(
        card.contains("automerge: true"),
        "create-дефолт on рендерится: {card}"
    );

    call(
        &tools,
        "task_edit",
        json!({ "number": number, "automerge": false }),
    )
    .await
    .expect("automerge edit");

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    assert!(
        card.contains("automerge: false"),
        "edit off рендерится: {card}"
    );
}

// ——— blob-канал (#1292) — полный туловой контур поверх memory-стора ———

fn base64_of(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[tokio::test]
async fn blob_put_returns_key_and_url_get_resigns_by_key() {
    let (tools, _memory) = hub();
    let png = b"\x89PNG-fake-screenshot-bytes";

    let put = call(
        &tools,
        "blob_put",
        json!({
            "filename": "скрин от МПНЧ.png",
            "data_base64": base64_of(png),
            "number": 1292
        }),
    )
    .await
    .expect("put ok");
    let key = put
        .lines()
        .find_map(|l| l.strip_prefix("key: "))
        .expect("key in the receipt");
    assert!(key.starts_with("blobs/uwuwu/1292/"), "{put}");
    assert!(key.ends_with("скрин от МПНЧ.png"), "имя сохранено: {put}");
    assert!(
        put.contains(&format!(
            "URL (TTL {} s): memory://",
            crate::api::test_support::PRESIGN_TTL_SECS
        )),
        "{put}"
    );
    assert!(put.contains("image/png"), "{put}");

    let get = call(&tools, "blob_get", json!({ "key": key }))
        .await
        .expect("get ok");
    assert!(
        get.contains(&format!(
            "URL (TTL {} s): memory://{key}",
            crate::api::test_support::PRESIGN_TTL_SECS
        )),
        "{get}"
    );
    assert!(
        get.contains("object existence is not checked"),
        "семантика L-1 в ответе: {get}"
    );
}

#[tokio::test]
async fn blob_put_presign_mode_returns_both_urls_without_bytes() {
    let (tools, _memory) = hub();
    let put = call(
        &tools,
        "blob_put",
        json!({ "filename": "скрин от МПНЧ.png", "number": 1537 }),
    )
    .await
    .expect("reserve ok");
    let key = put
        .lines()
        .find_map(|l| l.strip_prefix("key: "))
        .expect("key in the receipt");
    assert!(key.starts_with("blobs/uwuwu/1537/"), "{put}");
    assert!(put.contains("PUT URL (TTL 300 s"), "{put}");
    assert!(put.contains("memory-put://"), "{put}");
    assert!(
        put.contains(&format!(
            "URL (TTL {} s): memory://",
            crate::api::test_support::PRESIGN_TTL_SECS
        )),
        "{put}"
    );
    assert!(put.contains("image/png"), "{put}");

    let get = call(&tools, "blob_get", json!({ "key": key }))
        .await
        .expect("get ok");
    assert!(get.contains(&format!("memory://{key}")), "{get}");
}

#[tokio::test]
async fn blob_put_empty_data_base64_is_loud_instead_of_silent_reserve() {
    let (tools, _memory) = hub();
    let err = call(
        &tools,
        "blob_put",
        json!({ "filename": "a.png", "data_base64": "   " }),
    )
    .await
    .expect_err("громкий отказ");
    assert!(err.contains("data_base64 is empty"), "{err}");
}

#[tokio::test]
async fn blob_put_null_data_base64_reserves_and_wrong_type_is_loud() {
    let (tools, _memory) = hub();
    let reserved = call(
        &tools,
        "blob_put",
        json!({ "filename": "a.png", "data_base64": null }),
    )
    .await
    .expect("null — отсутствие значения, как в optional_number");
    assert!(reserved.contains("PUT URL"), "{reserved}");

    let err = call(
        &tools,
        "blob_put",
        json!({ "filename": "a.png", "data_base64": 42 }),
    )
    .await
    .expect_err("громкий отказ на не-строку");
    assert!(err.contains("data_base64 must be a base64 string"), "{err}");
}

#[tokio::test]
async fn blob_put_without_number_goes_to_misc_segment() {
    let (tools, _memory) = hub();
    let put = call(
        &tools,
        "blob_put",
        json!({ "filename": "runbook.svg", "data_base64": base64_of(b"<svg/>") }),
    )
    .await
    .expect("put ok");
    assert!(put.contains("key: blobs/uwuwu/misc/"), "{put}");
    assert!(put.contains("image/svg+xml"), "{put}");
}

#[tokio::test]
async fn blob_put_rejects_bad_base64_loudly() {
    let (tools, _memory) = hub();
    let err = call(
        &tools,
        "blob_put",
        json!({ "filename": "a.png", "data_base64": "не-база64!!!" }),
    )
    .await
    .expect_err("громкий отказ");
    assert!(err.contains("data_base64"), "{err}");
}

#[tokio::test]
async fn blob_get_resigns_legacy_assets_key() {
    let (tools, _memory) = hub();
    let get = call(
        &tools,
        "blob_get",
        json!({ "key": "assets/task-1325/dash-cam-buttons.png" }),
    )
    .await
    .expect("legacy-ключ чтения легален");
    assert!(
        get.contains("memory://assets/task-1325/dash-cam-buttons.png"),
        "{get}"
    );
}

#[tokio::test]
async fn blob_get_rejects_malformed_key() {
    let (tools, _memory) = hub();
    for key in [
        "etc/passwd",
        "blobs//x",
        "blobs/a/../../x",
        "assets/../etc",
        "assets/",
    ] {
        let err = call(&tools, "blob_get", json!({ "key": key }))
            .await
            .expect_err("громкий отказ");
        assert!(err.contains("blobs/"), "{key}: {err}");
    }
}

#[tokio::test]
async fn blob_tools_fail_loud_without_env() {
    // Отдельный hub с несконфигурированным каналом: отказ — перечень env,
    // не тихая слепота (ADR-010). Фабрика с missing-бэкендом.
    let (tools, _memory) = tool_hub(
        Arc::new(StubWiki),
        blob_usecase_missing(&["UWUWU_S3_ENDPOINT", "UWUWU_S3_BUCKET"]),
        Arc::new(StubCronState::default()),
    );
    for args in [
        json!({ "filename": "a.png", "data_base64": base64_of(b"x") }),
        json!({ "filename": "a.png" }),
    ] {
        let err = call(&tools, "blob_put", args)
            .await
            .expect_err("громкий отказ");
        assert!(err.contains("blob is not configured"), "{err}");
        assert!(
            err.contains("UWUWU_S3_ENDPOINT") && err.contains("UWUWU_S3_BUCKET"),
            "{err}"
        );
    }
}

#[tokio::test]
async fn blob_put_over_limit_is_loud_through_dispatcher() {
    // Лимит 20 MiB через живой диспетчер: base64-конверт декодируется на
    // границе, отказ юзкейса доходит агенту как текст ошибки (тестировщик
    // #1292 — диспетчерский слой поверх юзкейс-теста place()).
    let (tools, _memory) = hub();
    let big = vec![b'a'; crate::api::test_support::blob_limits().max_bytes + 1];
    let err = call(
        &tools,
        "blob_put",
        json!({
            "project": "uwuwu",
            "number": 1292,
            "filename": "big.bin",
            "data_base64": base64_of(&big),
        }),
    )
    .await
    .expect_err("громкий отказ по лимиту");
    assert!(err.contains("blob too big"), "{err}");
    assert!(err.contains("[blob] max_bytes"), "{err}");
}

// ===== Батч-снос #1158: поверхность MCP (dry-run/confirm/ack/undo) =====

// ——— goal_list (#1216): MCP-поверхность — склейка диспетчера с вьюхой ———
// Носитель в фикстуре — MemoryHub (целей нет): проверяется маршрутизация
// тула и подсказка носителя; живые данные — hub.rs::goals_live_tests
// (UWUWU_E2E=1).
#[tokio::test]
async fn goal_list_on_mcp_surface_carrier_hint_on_empty() {
    let (tools, _) = hub();
    let out = call(&tools, "goal_list", json!({}))
        .await
        .expect("дефолт-проект uwuwu читается без arguments");
    assert!(out.contains("no goals set for the project"), "{out}");
    assert!(out.contains("hub-repo milestones"), "{out}");
    assert!(
        out.contains("https://github.com/acme/hub/milestones"),
        "URL реестра из фикс.туры потерян: {out}"
    );
}

#[tokio::test]
async fn goal_list_on_mcp_surface_unknown_project_is_honest() {
    let (tools, _) = hub();
    let err = call(&tools, "goal_list", json!({ "project": "demo-project" }))
        .await
        .expect_err("проект вне конфига фикстуры — честный NotFound");
    assert!(err.contains("is not in the pipeline config"), "{err}");
}

// ——— Носитель типа — нативный issue Type (#1271): главный сценарий ———
// Сквозной круг на MCP-поверхности против MemoryHub: create(type) кладёт
// нативный тип в носитель, edit(type) меняет, чтения (task_get fm-шапка,
// task_list колонка) показывают канонное имя из носителя; мусорный type —
// громкий отказ до мутаций.
#[tokio::test]
async fn task_type_native_carrier_roundtrip_on_mcp_surface() {
    let (tools, memory) = hub();
    let n = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "носитель типа", "type": "bug", "body": "## П" }),
    )
    .await
    .expect("create ок");
    let number: u64 = n
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");

    // create(type=bug) → нативный Bug на агрегате носителя
    let rows = memory.read_board("Задачи uwuwu").await.unwrap();
    let row = rows.iter().find(|t| t.number() == number).unwrap();
    assert_eq!(row.kind(), Some(uwuwu_domain::TaskType::Bug));

    // edit(type=docs) → тип заменён в носителе
    call(
        &tools,
        "task_edit",
        json!({ "number": number, "project": "uwuwu", "type": "docs" }),
    )
    .await
    .expect("edit type ок");
    let rows = memory.read_board("Задачи uwuwu").await.unwrap();
    let row = rows.iter().find(|t| t.number() == number).unwrap();
    assert_eq!(row.kind(), Some(uwuwu_domain::TaskType::Docs));

    // task_get: fm-шапка несёт канонное имя из носителя
    let get = call(
        &tools,
        "task_get",
        json!({ "number": number, "project": "uwuwu" }),
    )
    .await
    .expect("task_get ок");
    assert!(get.contains("type: docs"), "fm-шапка с типом: {get}");

    // task_list: тип канонным именем из носителя (#1604 — JSON rows)
    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("task_list ок");
    let list_rows: Value = serde_json::from_str(&list).expect("rows — JSON");
    let list_row = list_rows
        .as_array()
        .expect("массив rows")
        .iter()
        .find(|r| r["title"] == "носитель типа")
        .expect("строка в списке");
    assert_eq!(list_row["type"], json!("docs"), "тип в rows: {list_row}");

    // мусорный type в edit — громкий отказ, носитель не тронут
    let err = call(
        &tools,
        "task_edit",
        json!({ "number": number, "project": "uwuwu", "type": "blabla" }),
    )
    .await
    .expect_err("мусорный тип отвергнут");
    assert!(err.contains("unknown type"), "{err}");
    let rows = memory.read_board("Задачи uwuwu").await.unwrap();
    let row = rows.iter().find(|t| t.number() == number).unwrap();
    assert_eq!(row.kind(), Some(uwuwu_domain::TaskType::Docs));
}

/// create без type — дефолт Feature канона на носителе (#1271): fm-шапка
/// и колонка списка показывают feature; нативный дефолт Task и null-хвост
/// рендера пустого типа пинятся на уровне разбора (parse_page) и naming.
#[tokio::test]
async fn task_type_create_default_feature_renders_on_mcp_surface() {
    let (tools, memory) = hub();
    let n = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "native-null строка", "body": "## П" }),
    )
    .await
    .expect("create ок");
    let number: u64 = n
        .trim()
        .split('#')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("номер в ответе");
    let get = call(
        &tools,
        "task_get",
        json!({ "number": number, "project": "uwuwu" }),
    )
    .await
    .expect("task_get ок");
    assert!(get.contains("type: feature"), "дефолт feature: {get}");
    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("task_list ок");
    let list_rows: Value = serde_json::from_str(&list).expect("rows — JSON");
    let list_row = list_rows
        .as_array()
        .expect("массив rows")
        .iter()
        .find(|r| r["title"] == "native-null строка")
        .expect("строка в списке");
    assert_eq!(
        list_row["type"],
        json!("feature"),
        "дефолт типа в rows (#1604): {list_row}"
    );
    let rows = memory.read_board("Задачи uwuwu").await.unwrap();
    let row = rows.iter().find(|t| t.number() == number).unwrap();
    assert_eq!(row.kind(), Some(uwuwu_domain::TaskType::Feature));
}

#[tokio::test]
async fn cron_list_renders_machine_accounting() {
    // Рендер-путь cron_list (#1480): расписание + машинный учёт из state
    // (last fire JST-штампом, счётчик отказов); пустое состояние — «never».
    let wiki = Arc::new(crate::mockhub::MemoryHub::from_env());
    wiki.write_doc(
        "cron/тест/README",
        "---\ntitle: Тест\nschedule: 5m\nproject: uwuwu\n---\nТело",
        "test master",
    )
    .await
    .unwrap();
    // #2289: второй мастер с cron-expr — инвентарь обязан показать выражение
    wiki.write_doc(
        "cron/кронтест/README",
        "---\ntitle: КронТест\nschedule: 30 8 * * *\nproject: uwuwu\n---\nТело",
        "test cron master",
    )
    .await
    .unwrap();
    let seeded = StubCronState::default().with_row(
        "тест",
        uwuwu_usecase::CronRow {
            last_fire_ms: Some(((20771u64 * 86400) + 17 * 3600 + 29 * 60) * 1000),
            anchor_ms: None,
            deferred_since_ms: None,
            run: None,
            fails: 2,
            last_fail_ms: Some(((20771u64 * 86400) + 16 * 3600 + 30 * 60) * 1000),
            last_fail_reason: Some("спавн крон-рана не удался".into()),
            last_miss_ms: Some(((20771u64 * 86400) + 22 * 3600 + 31 * 60) * 1000),
            last_miss_reason: Some("файр пропущен: плановая минута вытеснена".into()),
            ..uwuwu_usecase::CronRow::default()
        },
    );
    let (tools, _memory) = tool_hub(wiki.clone(), blob_usecase(), Arc::new(seeded));
    let out = call(&tools, "cron_list", json!({})).await.unwrap();
    assert!(out.contains("Тест `тест` [uwuwu]"), "{out}");
    assert!(out.contains("`every 5 min`"), "{out}");
    assert!(out.contains("last fire 2026-11-15T02:29:00+09:00"), "{out}");
    assert!(out.contains("fails 2"), "{out}");
    // Причина последнего отказа (#2828): время + текст в той же строке.
    assert!(
        out.contains("last fail 2026-11-15T01:30:00+09:00 (спавн крон-рана не удался)"),
        "{out}"
    );
    // Потерянная минута — отдельным сегментом (#2828, ревью раунд 1).
    assert!(
        out.contains(
            "last miss 2026-11-15T07:31:00+09:00 (файр пропущен: плановая минута вытеснена)"
        ),
        "{out}"
    );
    assert!(out.contains("`30 8 * * * (JST)`"), "{out}");
    assert!(!out.contains("cron-expr (JST)"), "{out}");
    // Пустое состояние: «never», отказов нет
    let (tools, _memory) = tool_hub(wiki, blob_usecase(), Arc::new(StubCronState::default()));
    let out = call(&tools, "cron_list", json!({})).await.unwrap();
    assert!(out.contains("last fire never"), "{out}");
    assert!(out.contains("fails 0"), "{out}");
}

/// #3254: MCP-управление кронами сквозняком — create виден в list/get,
/// edit-патч меняет расписание и сохраняет тело, delete сносит мастера;
/// дубликат и невалидное расписание отказаны до записи.
#[tokio::test]
async fn cron_mcp_create_get_edit_delete_roundtrip_3254() {
    let wiki = Arc::new(crate::mockhub::MemoryHub::from_env());
    let (tools, _memory) = tool_hub(wiki, blob_usecase(), Arc::new(StubCronState::default()));

    let receipt = call(
        &tools,
        "cron_create",
        json!({"name": "ночной", "schedule": "0 2 * * *", "project": "uwuwu", "title": "Ночной", "body": "Тело рана"}),
    )
    .await
    .unwrap();
    assert!(receipt.contains("cron created: ночной"), "{receipt}");
    assert!(receipt.contains("cron/ночной/README"), "{receipt}");

    let dup = call(
        &tools,
        "cron_create",
        json!({"name": "ночной", "schedule": "0 2 * * *", "project": "uwuwu"}),
    )
    .await
    .unwrap_err();
    assert!(dup.contains("уже существует"), "{dup}");

    let bad = call(
        &tools,
        "cron_create",
        json!({"name": "битый", "schedule": "не расписание", "project": "uwuwu"}),
    )
    .await
    .unwrap_err();
    assert!(bad.contains("невалидное расписание"), "{bad}");

    let list = call(&tools, "cron_list", json!({})).await.unwrap();
    assert!(list.contains("Ночной `ночной` [uwuwu]"), "{list}");

    let got = call(&tools, "cron_get", json!({"name": "ночной"}))
        .await
        .unwrap();
    assert!(got.contains("agent: developer"), "{got}");
    assert!(got.contains("body:\nТело рана"), "{got}");

    let receipt = call(
        &tools,
        "cron_edit",
        json!({"name": "ночной", "schedule": "0 3 * * *"}),
    )
    .await
    .unwrap();
    assert!(receipt.contains("cron updated: ночной"), "{receipt}");
    let got = call(&tools, "cron_get", json!({"name": "ночной"}))
        .await
        .unwrap();
    assert!(
        got.contains("`0 3 * * * (JST)`") || got.contains("0 3 * * *"),
        "{got}"
    );
    assert!(
        got.contains("body:\nТело рана"),
        "тело сохранено патчем: {got}"
    );

    let receipt = call(&tools, "cron_delete", json!({"name": "ночной"}))
        .await
        .unwrap();
    assert!(receipt.contains("cron deleted: ночной"), "{receipt}");
    let gone = call(&tools, "cron_get", json!({"name": "ночной"}))
        .await
        .unwrap_err();
    assert!(gone.contains("not found"), "{gone}");
    let list = call(&tools, "cron_list", json!({})).await.unwrap();
    assert!(list.contains("no crons found"), "{list}");
}

#[tokio::test]
async fn cron_list_renders_canonical_range_expression_in_all_fields() {
    // #2289 (tester): диапазоны во всех полях проходят fm → парсер →
    // подпись инвентаря; в выдаче каноническая форма (диапазоны
    // развёрнуты в явные значения), плейсхолдера нет ни у одной строки.
    let wiki = Arc::new(crate::mockhub::MemoryHub::from_env());
    wiki.write_doc(
        "cron/диапазон/README",
        "---\ntitle: Диапазон\nschedule: 0-5 9 1 6 1-5\nproject: uwuwu\n---\nТело",
        "test range master",
    )
    .await
    .unwrap();
    let (tools, _memory) = tool_hub(wiki, blob_usecase(), Arc::new(StubCronState::default()));
    let out = call(&tools, "cron_list", json!({})).await.unwrap();
    assert!(out.contains("Диапазон `диапазон` [uwuwu]"), "{out}");
    assert!(out.contains("`0,1,2,3,4,5 9 1 6 1,2,3,4,5 (JST)`"), "{out}");
    assert!(!out.contains("cron-expr (JST)"), "{out}");
}

#[tokio::test]
async fn cron_list_renders_canonical_step_expression() {
    // #2342: шаги `*/n` и `A-B/n` проходят fm → парсер → подпись
    // инвентаря; в выдаче каноническая форма (шаги развёрнуты в явные
    // значения), плейсхолдера нет ни у одной строки.
    let wiki = Arc::new(crate::mockhub::MemoryHub::from_env());
    wiki.write_doc(
        "cron/шаг/README",
        "---\ntitle: Шаг\nschedule: */5 0-20/5 * * *\nproject: uwuwu\n---\nТело",
        "test step master",
    )
    .await
    .unwrap();
    let (tools, _memory) = tool_hub(wiki, blob_usecase(), Arc::new(StubCronState::default()));
    let out = call(&tools, "cron_list", json!({})).await.unwrap();
    assert!(out.contains("Шаг `шаг` [uwuwu]"), "{out}");
    assert!(
        out.contains("`0,5,10,15,20,25,30,35,40,45,50,55 0,5,10,15,20 * * * (JST)`"),
        "{out}"
    );
    assert!(!out.contains("cron-expr (JST)"), "{out}");
}

// ==== #1572: гард пустой записи и чужих параметров на write-path тел ====

/// Тело с крупной секцией в ещё более крупном теле — дыра гарда сжатия
/// (#1572 срез 3): доля сжатия тела мала, ошибочный короткий контент
/// стирает большую секцию мимо телесного гарда (класс #1277).
fn body_with_fat_tail_section() -> String {
    let mut tail = String::new();
    for i in 0..25 {
        tail.push_str(&format!(
            "строка отчёта хвоста {i}: содержимое, которое теряется\n"
        ));
    }
    let mut filler = String::new();
    for i in 0..300 {
        filler.push_str(&format!(
            "строка наполнителя тела {i}: большая секция в ещё большем теле\n"
        ));
    }
    format!("## Постановка\n\nДержатель массы тела.\n\n## Хвост\n\n{tail}\n## Прочее\n\n{filler}")
}

/// Сценарий 1 (#1572, BDD): task_body без body — громкий отказ с длиной
/// текущего тела и рецептом следующего хода; носитель цел. Босый
/// «empty body» (гард #406) дважды прочитан знающим агентом как успех
/// (инстансы tool-project #31, 22–23.11) — отказ обязан сам объяснять ход.
#[tokio::test]
async fn task_body_without_body_refuses_with_carrier_size_and_recipe() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: no-body", &big_body()).await;
    let err = call(&tools, "task_body", json!({ "number": number }))
        .await
        .expect_err("запись без body отказывает громко");
    assert!(
        err.contains("REPLACES"),
        "отказ называет природу вызова (запись, не чтение): {err}"
    );
    assert!(err.contains("task_get"), "рецепт чтения в отказе: {err}");
    assert!(
        err.contains("body: \"\""),
        "рецепт осознанной очистки в отказе: {err}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        err.contains(&format!("{} bytes", stored.len())),
        "длина текущего тела в отказе — агент сверяет, что ничего не стёрто: {err}"
    );
    assert!(
        stored.contains("строка наполнителя 119"),
        "носитель цел: {stored}"
    );
}

/// Сценарий 1-бис (ревью #1572 Common-1): вход из одного fm-блока непуст
/// как строка, но в носитель уходит нормализованное — strip срезает fm в
/// пустоту, и запись без эффективного контента стирала носитель под
/// квитанцию «replaced; 0 bytes» (тот же класс, прецедент копирования fm
/// в тело #1151/#1331). Гард обязан судить по эффективному контенту.
#[tokio::test]
async fn task_body_with_fm_only_body_refuses_without_write() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: fm-only", &big_body()).await;
    for fm_only in [
        "---\nbranch: work/task-1\n---\n",
        "---\ntitle: x\nstatus: Done\n---\n",
        "--- fm ---\nbranch: work/task-1\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: —\nbody_hash: abc\n",
    ] {
        let err = call(
            &tools,
            "task_body",
            json!({ "number": number, "body": fm_only }),
        )
        .await
        .expect_err("запись без эффективного контента отказывает");
        assert!(
            err.contains("effective content"),
            "отказ называет отсутствие эффективного контента: {err}"
        );
        assert!(
            err.contains("body: \"\""),
            "рецепт осознанной очистки в отказе: {err}"
        );
    }
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        stored.contains("строка наполнителя 119"),
        "носитель цел — fm-only вход не стирает тело: {stored}"
    );
}

/// Сценарий 1, развилка А (#1572): явный `body: ""` — осознанная очистка
/// без confirm-параметра: пустая строка — уже явный акт, стоп-кран поверх
/// явного действия не заводится (гран ADR-037). Транспорт доносит пустую
/// строку как присутствующее значение (живая проба 24.11: task_clean
/// ack: "" → «garbage token „"“»).
#[tokio::test]
async fn task_body_with_explicit_empty_string_clears_carrier() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: clear", "## Постановка\n\nЧерновик.\n").await;
    let receipt = call(&tools, "task_body", json!({ "number": number, "body": "" }))
        .await
        .expect("явная пустая строка — осознанная очистка");
    assert!(
        receipt.contains("cleared"),
        "квитанция очистки называет акт: {receipt}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(stored.trim().is_empty(), "носитель очищен явно: {stored:?}");
}

/// Полный путь до запинки (#2624, профиль #2522): task_body телом
/// в разы меньше текущего носителя без confirm — отказ с цифрами
/// было→стало, носитель цел; с confirm: true проходит и помечен.
#[tokio::test]
async fn task_body_radical_shrink_refuses_without_confirm_and_passes_with_it() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: full-shrink", &big_body()).await;
    let was = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body
        .len();
    let cut = "## Постановка\n\nсрезанный обрубок\n";
    let err = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": cut }),
    )
    .await
    .expect_err("радикальный срез полной записью отказывает");
    assert!(err.contains("radical shrink"), "природа отказа: {err}");
    assert!(
        err.contains(&format!("{was} → {} bytes", cut.len())),
        "длины было→стало: {err}"
    );
    assert!(err.contains("confirm: true"), "рецепт: {err}");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored.len(), was, "носитель цел после отказа");
    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": cut, "confirm": true }),
    )
    .await
    .expect("осознанное сокращение с confirm проходит");
    assert!(
        receipt.contains("shrink passed with confirm: true"),
        "квитанция помечает confirm: {receipt}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored, cut, "осознанное сокращение приземлилось");
}

/// Blob-канал под тем же гардом (#2624, шаг плана 4): судится clean
/// после резолва блоба — источник не важен. Срезанный blob без
/// confirm отказывает, носитель цел; с confirm проходит и помечен.
#[tokio::test]
async fn task_body_blob_shrink_refuses_without_confirm_and_passes_with_it_2624() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: blob-shrink", &big_body()).await;
    let was = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body
        .len();
    let cut = "## Постановка\n\nобрубок из блоба\n";
    let key = put_text_blob(&tools, number, cut).await;
    let err = call(
        &tools,
        "task_body",
        json!({ "number": number, "body_blob": key, "project": "uwuwu" }),
    )
    .await
    .expect_err("радикальный срез из блоба отказывает");
    assert!(err.contains("radical shrink"), "природа отказа: {err}");
    assert!(
        err.contains(&format!("{was} → {} bytes", cut.len())),
        "длины было→стало по резолвленному clean: {err}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored.len(), was, "носитель цел после отказа");
    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": number, "body_blob": key, "confirm": true, "project": "uwuwu" }),
    )
    .await
    .expect("осознанный срез из блоба с confirm проходит");
    assert!(
        receipt.contains("shrink passed with confirm: true"),
        "квитанция помечает confirm: {receipt}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored, cut, "осознанный срез из блоба приземлился");
}

/// Нестрогий confirm не превращается в молчаливый confirm (#2624):
/// строка/число вместо boolean в хендлере — тот же путь без
/// подтверждения: отказ гарда, носитель цел.
#[tokio::test]
async fn task_body_non_boolean_confirm_does_not_bypass_shrink_guard_2624() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: confirm-type", &big_body()).await;
    let was = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body
        .len();
    let cut = "## Постановка\n\nобрубок без confirm\n";
    for bad in [json!("true"), json!(1), json!("yes")] {
        let err = call(
            &tools,
            "task_body",
            json!({ "number": number, "body": cut, "confirm": bad }),
        )
        .await
        .expect_err("нестрогий confirm гард не обходит");
        assert!(
            err.contains("radical shrink"),
            "нестрогий confirm={bad} — отказ гарда: {err}"
        );
    }
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored.len(), was, "носитель цел после всех попыток");
}

/// Сценарий 2 (#1572, инстансы 23–24.11 дословно): task_body_section с
/// контентом в чужих параметрах find/replace (в схеме их нет) — громкий
/// отказ с перечнем чужих ключей; секция цела. Факт-механика: чужие ключи
/// молча strip'ились, вызов деградировал до очистки секции (квитанции
/// «cleared», каждый обход — полная перезапись тела).
#[tokio::test]
async fn task_body_section_with_foreign_find_replace_arguments_refuses_loud() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: find-replace", &big_body()).await;
    let err = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "Постановка",
            "find": "Наблюдение",
            "replace": "Новое наблюдение",
            "base_hash": hash,
        }),
    )
    .await
    .expect_err("чужие параметры — громкий отказ до мутации");
    assert!(err.contains("find"), "чужой ключ назван: {err}");
    assert!(err.contains("replace"), "чужой ключ назван: {err}");
    assert!(
        err.contains("content"),
        "отказ раскрывает известные ключи (контент не передан): {err}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        stored.contains("Наблюдение: тело задачи"),
        "секция цела — деградации до очистки нет: {stored}"
    );
    assert!(!stored.contains("Новое наблюдение"), "замены нет: {stored}");
}

/// Сценарий 2, обобщение (#1572): чужой ключ на мутационном туле —
/// громкий отказ до мутации, не тихий strip (task_body с лишним «text»).
#[tokio::test]
async fn unknown_argument_on_task_body_refuses_loud() {
    let (tools, memory) = hub();
    let (number, _) = create_task(&tools, "t: stray", "## А\nтело\n").await;
    let err = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": "## А\nновое тело\n", "text": "лишний" }),
    )
    .await
    .expect_err("чужой ключ — громкий отказ");
    assert!(err.contains("text"), "чужой ключ назван: {err}");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        stored.contains("тело") && !stored.contains("новое тело"),
        "записи нет: {stored:?}"
    );
}

/// Легально потребляемый лишний ключ жив: legacy autodone на task_create
/// («the legacy autodone field is read» — канон) не отвергается чужим-гардом.
#[tokio::test]
async fn legacy_autodone_argument_passes_unknown_guard() {
    let (tools, _) = hub();
    let receipt = call(
        &tools,
        "task_create",
        json!({ "title": "легаси autodone жив", "body": "б", "autodone": true }),
    )
    .await
    .expect("legacy-ключ проходит чужой-гард");
    assert!(receipt.contains("created"), "{receipt}");
}

/// Сценарий 3 (#1572): task_body_section без content — громкий отказ с
/// длиной текущей секции и рецептом; секция цела (тихая деградация до
/// очистки закрыта). «Параметр отсутствует» ≠ «явно пустая строка».
#[tokio::test]
async fn task_body_section_without_content_refuses_with_section_size_and_recipe() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: no-content", &big_body()).await;
    let err = call(
        &tools,
        "task_body_section",
        json!({ "number": number, "section": "План", "base_hash": hash }),
    )
    .await
    .expect_err("запись без content отказывает громко");
    assert!(
        err.contains("REPLACES"),
        "отказ называет природу вызова (запись, не чтение): {err}"
    );
    assert!(err.contains("task_get"), "рецепт чтения в отказе: {err}");
    assert!(
        err.contains("content: \"\""),
        "рецепт осознанной очистки в отказе: {err}"
    );
    assert!(
        err.contains("bytes"),
        "длина текущей секции в отказе: {err}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        stored.contains("Контракт секционного пути"),
        "секция «План» цела — деградации до очистки нет: {stored}"
    );
}

/// Развилка А на секциях (#1572, пин сохранённой семантики): явный
/// `content: ""` — осознанная очистка секции; гард сжатия явную очистку
/// не трогает — рецепт отказа полного task_body на неё опирается.
#[tokio::test]
async fn explicit_empty_content_still_clears_existing_section() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: clear-sec", "## А\nтело\n").await;
    let receipt = call(
        &tools,
        "task_body_section",
        json!({ "number": number, "section": "А", "content": "", "base_hash": hash }),
    )
    .await
    .expect("явная очистка проходит");
    assert!(receipt.contains("cleared"), "квитанция: {receipt}");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        stored.contains("## А") && !stored.contains("тело"),
        "контент секции снят, заголовок жив: {stored:?}"
    );
}

/// Сценарий 4 (#1572, класс #1277): ошибочный короткий контент на большой
/// секции — громкий отказ с длинами было/стало по телу и секции; носитель
/// цел (срез 3: секция в крупном теле — мимо телесной доли сжатия).
#[tokio::test]
async fn radical_section_shrink_refuses_with_lengths_without_write() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: shrink", &body_with_fat_tail_section()).await;
    let err = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "Хвост",
            "content": "короткий хвост\n",
            "base_hash": hash,
        }),
    )
    .await
    .expect_err("радикальное сжатие секции — громкий отказ");
    assert!(err.contains("radical shrink"), "природа отказа: {err}");
    assert!(
        err.contains("a 1 KiB+ section was cut by 70%+"),
        "секционное плечо называет своё правило (тело не срезано за треть): {err}"
    );
    assert!(
        err.contains("→"),
        "длины было→стало по телу и секции в отказе: {err}"
    );
    assert!(err.contains("bytes"), "длины в байтах: {err}");
    assert!(
        err.contains("confirm: true"),
        "рецепт осознанного преодоления: {err}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        stored.contains("строка отчёта хвоста 24"),
        "секция цела — записи нет: {stored}"
    );
}

/// Осознанное сжатие: confirm: true проводит запись; квитанция несёт
/// было/стало по телу и по секции + отметку confirm (контракт #1409).
#[tokio::test]
async fn radical_shrink_with_confirm_writes_and_receipt_carries_lengths() {
    let (tools, memory) = hub();
    let (number, hash) = create_task(&tools, "t: confirm", &body_with_fat_tail_section()).await;
    // первый вызов без confirm — отказ (гард), записи нет
    call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "Хвост",
            "content": "короткий хвост\n",
            "base_hash": hash,
        }),
    )
    .await
    .expect_err("гард отказывает без confirm");
    // повтор с confirm той же свежести — запись проходит
    let receipt = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "Хвост",
            "content": "короткий хвост\n",
            "base_hash": hash,
            "confirm": true,
        }),
    )
    .await
    .expect("confirm-запись проходит");
    assert!(
        receipt.contains("confirm"),
        "квитанция помечает confirm: {receipt}"
    );
    assert!(
        receipt.contains("(was"),
        "было/стало по телу и секции: {receipt}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        stored.contains("короткий хвост"),
        "контент записан: {stored}"
    );
}

/// Приёмка пресайн-режима на проводе (#1537): тот же вызов, что делает
/// агент (JSON-RPC `tools/call` через MCP-роутер), затем заливка байтов
/// `reqwest::put` по URL из квитанции и чтение по GET-пресайну из неё же.
/// Носитель — локальный HTTP-фейк: тест воспроизводим изолированно, не
/// опирается на прод-бакет и не закрепляет протухшие пресайны.
#[tokio::test]
async fn blob_put_presign_mode_e2e_over_mcp_wire_with_local_http_store() {
    use super::test_support::{call_tool_wire, BlobHttpFake, BlobObjects, HttpBlobStore};
    use crate::api::McpState;
    use axum::http::StatusCode;

    /// Пейлоад загрузки: та же строка служит иглой для оракула «байты не
    /// едут в контекст» и телом PUT — иначе ассерт не может упасть.
    const AGENT_BYTES: &[u8] = b"E2E-1537-agent-bytes";

    /// Общий `tools/call` по проводу; эта приёмка ждёт успешный текст
    /// квитанции, а не голый JSON-RPC.
    async fn wire_call(app: &axum::Router, token: &str, name: &str, args: Value) -> String {
        let (status, msg) = call_tool_wire(app, name, args, token).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(msg["result"]["isError"], json!(false), "{msg}");
        msg["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    let fake = BlobHttpFake::start().await;
    let objects: BlobObjects = fake.objects.clone();
    let store = Arc::new(HttpBlobStore { fake });
    let (tools, _memory) = tool_hub(
        Arc::new(StubWiki),
        Arc::new(uwuwu_usecase::BlobUseCase::ready(
            store,
            crate::api::test_support::blob_limits(),
        )),
        Arc::new(StubCronState::default()),
    );
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let mcp = crate::api::mcp_router(Arc::new(McpState {
        tools,
        oauth: Some(gate),
    }));

    // Шаг 1 агента: резервирование без байтов — квитанция несёт только
    // ключ и две ссылки (никакого payload в dehydrated-ответе).
    let receipt = wire_call(
        &mcp,
        &token,
        "blob_put",
        json!({ "filename": "скрин 1537.png", "number": 1537 }),
    )
    .await;
    let put_line = receipt
        .lines()
        .find(|l| l.starts_with("PUT URL "))
        .expect("PUT URL в квитанции");
    let put_url = put_line.rsplit(": ").next().expect("put url").to_string();
    let content_type = put_line
        .split("send Content-Type: ")
        .nth(1)
        .expect("content-type в подписи")
        .split("):")
        .next()
        .expect("content-type value")
        .to_string();
    let get_url = receipt
        .lines()
        .find(|l| {
            l.starts_with(&format!(
                "URL (TTL {} s): ",
                crate::api::test_support::PRESIGN_TTL_SECS
            ))
        })
        .expect("GET URL в квитанции")
        .rsplit(": ")
        .next()
        .expect("get url")
        .to_string();
    let key = receipt
        .lines()
        .find_map(|l| l.strip_prefix("key: "))
        .expect("key в квитанции")
        .to_string();
    assert!(key.starts_with("blobs/uwuwu/1537/"), "{receipt}");
    assert!(
        put_url.contains(&key),
        "PUT подписан на тот же ключ: {receipt}"
    );
    assert!(
        get_url.contains(&key),
        "GET подписан на тот же ключ: {receipt}"
    );
    assert_eq!(content_type, "image/png");
    // Оракул НФТ: в dehydrated-ответе — ключ и ссылки, не байты. Потолок
    // размера ловит даже скрытый base64-пакет (мутация +450 КБ → красный),
    // а игла — дословный пейлоад загрузки, а не похожая фраза.
    assert!(
        receipt.len() < 4096,
        "квитанция несёт только ключ и URL, а не байты: {} байт",
        receipt.len()
    );
    assert!(
        !receipt.contains(std::str::from_utf8(AGENT_BYTES).expect("utf8 payload")),
        "байты загрузки едут в квитанции"
    );

    // Шаг 2: байты идут из shell мимо контекста — здесь HTTP-клиент на URL
    // из квитанции с Content-Type из неё же. Саму подпись Content-Type
    // держат пин адаптера в s3.rs и живой прогон Tigris; этот тест проверяет,
    // что тип из квитанции доходит до носителя.
    let status = reqwest::Client::new()
        .put(&put_url)
        .header("content-type", &content_type)
        .body(AGENT_BYTES.to_vec())
        .send()
        .await
        .expect("PUT by presigned URL")
        .status();
    assert_eq!(status, StatusCode::OK, "заливка через пресайн");
    assert!(
        objects
            .lock()
            .expect("lock")
            .get(&key)
            .is_some_and(|(b, ct)| b.as_slice() == AGENT_BYTES && ct == &content_type),
        "байты и тип из квитанции дошли до носителя"
    );

    // Шаг 3: GET-пресайн из той же квитанции открывается и возвращает
    // залитые байты; blob_get по ключу переподписывает GET и отдаёт их же.
    let from_receipt = reqwest::get(&get_url)
        .await
        .expect("GET by presigned URL")
        .error_for_status()
        .expect("пресайн GET из квитанции")
        .bytes()
        .await
        .expect("body");
    assert_eq!(
        from_receipt.as_ref(),
        AGENT_BYTES,
        "пресайн GET из квитанции вернул залитые байты"
    );
    let resign = wire_call(&mcp, &token, "blob_get", json!({ "key": key })).await;
    let resign_url = resign
        .lines()
        .next()
        .expect("url line")
        .rsplit(": ")
        .next()
        .expect("resigned url")
        .to_string();
    let got = reqwest::get(&resign_url)
        .await
        .expect("GET by resigned URL")
        .bytes()
        .await
        .expect("body");
    assert_eq!(got.as_ref(), AGENT_BYTES, "blob_get вернул залитые байты");
}

/// #1915 на проводе: тот же путь, что у агента — резервирование `.md`,
/// заливка байтов из shell по пресайну, затем коммент по короткому ключу.
/// Ни на одном шаге большой текст не едет в аргументах MCP-вызова.
#[tokio::test]
async fn task_comment_by_blob_key_e2e_over_mcp_wire() {
    use super::test_support::{call_tool_wire, BlobHttpFake, HttpBlobStore};
    use crate::api::McpState;
    use axum::http::StatusCode;

    const REPORT: &str = "## Итог\n\nкавычки \" ' ` и \\ / — кириллица 🎯\nхвост-1915\n";

    async fn wire_call(app: &axum::Router, token: &str, name: &str, args: Value) -> String {
        let (status, msg) = call_tool_wire(app, name, args, token).await;
        assert_eq!(status, StatusCode::OK, "{msg}");
        assert_eq!(msg["result"]["isError"], json!(false), "{msg}");
        msg["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    let fake = BlobHttpFake::start().await;
    let (tools, _memory) = tool_hub(
        Arc::new(StubWiki),
        Arc::new(uwuwu_usecase::BlobUseCase::ready(
            Arc::new(HttpBlobStore { fake }),
            crate::api::test_support::blob_limits(),
        )),
        Arc::new(StubCronState::default()),
    );
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let mcp = crate::api::mcp_router(Arc::new(McpState {
        tools,
        oauth: Some(gate),
    }));

    let created = wire_call(
        &mcp,
        &token,
        "task_create",
        json!({ "title": "t: wire blob comment", "body": "## П\n\nдо.\n" }),
    )
    .await;
    let number = receipt_number(&created);

    let reserved = wire_call(
        &mcp,
        &token,
        "blob_put",
        json!({ "filename": "report.md", "number": number }),
    )
    .await;
    let put_line = reserved
        .lines()
        .find(|l| l.starts_with("PUT URL "))
        .expect("PUT URL");
    let put_url = put_line.rsplit(": ").next().expect("url").to_string();
    let content_type = put_line
        .split("send Content-Type: ")
        .nth(1)
        .expect("content type")
        .split("):")
        .next()
        .expect("type")
        .to_string();
    let key = reserved
        .lines()
        .find_map(|l| l.strip_prefix("key: "))
        .expect("key")
        .to_string();
    assert_eq!(content_type, "text/plain", "{reserved}");

    let status = reqwest::Client::new()
        .put(&put_url)
        .header("content-type", &content_type)
        .body(REPORT.as_bytes().to_vec())
        .send()
        .await
        .expect("PUT report")
        .status();
    assert_eq!(status, StatusCode::OK, "отчёт залит из shell");

    let posted = wire_call(
        &mcp,
        &token,
        "task_comment",
        json!({ "number": number, "text_blob": key }),
    )
    .await;
    assert!(
        posted.contains(&format!("{} bytes", REPORT.len())),
        "{posted}"
    );
    let card = wire_call(&mcp, &token, "task_get", json!({ "number": number })).await;
    assert!(card.contains("хвост-1915"), "коммент на месте: {card}");
    assert!(
        card.contains("кавычки \" ' ` и \\ /"),
        "текст не искажён: {card}"
    );
}

/// Строка в Needs attention для проб #1619: вопрос ушёл из Design
/// (фикстура — в test_support, #2789 тест-ревью).
async fn needs_attention_task(tools: &ToolHub) -> u64 {
    na_task(tools, "ответ через чат").await
}

/// Та же фикстура с явным тайтлом: в одном тесте строк несколько, а
/// дубли тайтлов на доске запрещены.
async fn needs_attention_named(tools: &ToolHub, title: &str) -> u64 {
    na_task(tools, title).await
}

/// #1619, красный тест: агент держит дословный ответ владельца и не может
/// вернуть строку в стадию-источник — гард отказывает ребро
/// Needs attention → Design (инцидент #1607).
#[tokio::test]
async fn task_edit_owner_answer_reopens_needs_attention() {
    let (tools, _memory) = hub();
    let n = needs_attention_task(&tools).await;
    let receipt = call(
        &tools,
        "task_edit",
        json!({
            "number": n,
            "status": "In Progress",
            "owner_answer": "владелец: делай так, как в чате",
        }),
    )
    .await
    .expect("ответ владельца открывает возврат в стадию-источник");
    assert!(
        receipt.contains("In Progress"),
        "квитанция подтверждает возврат: {receipt}"
    );
}

/// #2733 (вариант А): использованный на MCP-пути `owner_answer` сервер
/// постит комментарием владельца в канал user — дословно, со штампом
/// релея `owner_answer` (boot-загрузка реестра «своих» поднимает метку
/// после рестарта), и называет пост в квитанции. До фикса на MCP-пути
/// пост отсутствовал: слово было видно только записи поля вызова.
#[tokio::test]
async fn task_edit_used_owner_answer_posts_owner_comment_2733() {
    let (tools, memory) = hub();
    let n = needs_attention_task(&tools).await;
    let answer = "владелец: делай так, как в чате";
    let receipt = call(
        &tools,
        "task_edit",
        json!({
            "number": n,
            "status": "In Progress",
            "owner_answer": answer,
        }),
    )
    .await
    .expect("ответ владельца открывает возврат в стадию-источник");
    assert!(
        receipt.contains("relayed to the feed as owner comment"),
        "квитанция называет пост релея: {receipt}"
    );
    let feed = memory.latest_comments(n).await.expect("лента носителя");
    let relay = feed
        .iter()
        .find(|c| c.body == answer)
        .expect("релейный комментарий в ленте");
    assert_eq!(relay.actor_kind, "owner", "актор строки — владелец");
    assert_eq!(
        relay.actor_ref.as_deref(),
        Some("owner_answer"),
        "штамп релея — метка переживает рестарт serve"
    );
    assert_eq!(
        relay.channel,
        uwuwu_usecase::CommentChannel::User,
        "канал — user"
    );
}

/// #2733 Low-2 ревью кода: звено «адаптер зовёт порт под
/// `scoped_actor("owner")`» держит автотест — снятие обёртки в
/// `relay_owner_answer` оставило бы строку `owner`, но актор журнала
/// `task_events` стал бы `agent`. Мок записывает скоуп-актор поста;
/// журнальную сторону под тем же скоупом пинит `owner_answer_relay_post_on_pg`.
#[tokio::test]
async fn task_edit_owner_answer_relay_posts_under_owner_actor_scope_2733() {
    let (tools, memory) = hub();
    let n = needs_attention_task(&tools).await;
    call(
        &tools,
        "task_edit",
        json!({
            "number": n,
            "status": "In Progress",
            "owner_answer": "владелец: делай так",
        }),
    )
    .await
    .expect("ответ владельца открывает возврат в стадию-источник");
    assert_eq!(
        memory.last_comment_post_actor().as_deref(),
        Some("owner"),
        "пост релея выполнен под скоупом актора owner"
    );
}

/// #2733 UC-58 (fail-open): падающий пост релея не откатывает переход —
/// квитанция несёт предупреждение, статус стоит.
#[tokio::test]
async fn task_edit_owner_answer_relay_failure_warns_transition_stands_2733() {
    let (tools, memory) = hub();
    let n = needs_attention_task(&tools).await;
    memory.set_fail_comment_posts(true);
    let receipt = call(
        &tools,
        "task_edit",
        json!({
            "number": n,
            "status": "In Progress",
            "owner_answer": "владелец: делай так",
        }),
    )
    .await
    .expect("провал поста не откатывает переход (fail-open)");
    assert!(
        receipt.contains("NOT relayed"),
        "квитанция честно называет провал релея: {receipt}"
    );
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("card после перехода");
    assert!(
        card.contains("— In Progress"),
        "переход состоялся несмотря на провал поста: {card}"
    );
    let feed = memory.latest_comments(n).await.expect("лента носителя");
    assert!(
        !feed
            .iter()
            .any(|c| c.actor_kind == "owner" && c.body == "владелец: делай так"),
        "поста нет — мок уронил запись: {feed:?}"
    );
}

/// #2789: фабричный `task_edit` с `owner_answer` без валидной
/// `session` отклоняется ДО мутации (событие `edit.session_required`):
/// статус не сдвинулся, релейного поста нет. Гейт — по наличию
/// `owner_answer`: та же сцена с невалидной формой `session` и с
/// валидной в том же скоупе — отказ и проход соответственно.
#[tokio::test]
async fn factory_edit_with_owner_answer_requires_session_2789() {
    let (tools, memory, marks) = recording_hub();
    let n = needs_attention_task(&tools).await;
    for session in [None, Some("garbage")] {
        let mut args = json!({
            "number": n,
            "status": "In Progress",
            "owner_answer": "владелец: делай так",
        });
        if let Some(s) = session {
            args["session"] = json!(s);
        }
        let refused = uwuwu_usecase::scoped_comment_transport(
            "factory",
            true,
            call(&tools, "task_edit", args),
        )
        .await
        .expect_err("фабричный вызов без валидной session отклонён до мутации");
        assert!(
            refused.contains("`session` is required"),
            "отказ называет session: {refused}"
        );
        let card = call(&tools, "task_get", json!({ "number": n }))
            .await
            .expect("card после отказа");
        assert!(
            card.contains("Needs attention"),
            "статус не тронут отказом гейта: {card}"
        );
    }
    let feed = memory.latest_comments(n).await.expect("лента носителя");
    assert!(
        !feed
            .iter()
            .any(|c| c.actor_kind == "owner" && c.body == "владелец: делай так"),
        "релея нет — мутации не было: {feed:?}"
    );
    // Та же сцена с валидной session в фабричном скоупе проходит.
    let receipt = uwuwu_usecase::scoped_comment_transport(
        "factory",
        true,
        call(
            &tools,
            "task_edit",
            json!({
                "number": n,
                "status": "In Progress",
                "owner_answer": "владелец: делай так",
                "session": "ses_gate2789",
            }),
        ),
    )
    .await
    .expect("фабричный вызов с валидной session проходит");
    assert!(
        receipt.contains("relayed to the feed as owner comment"),
        "квитанция называет релей: {receipt}"
    );
    // #2789 (мутации M8): живая метка релея несёт переданную session —
    // связка аргумент → живая идентичность на production dispatch.
    let feed = memory.latest_comments(n).await.expect("лента носителя");
    assert!(
        relay_mark(&marks, &feed, Some("ses_gate2789")),
        "метка релея — переданная session вызывающего: {:?}",
        marks.lock().expect("marks lock")
    );
}

/// #2789: внешний клиент (скоуп транспорта, не фабрика) тот же
/// переход проходит БЕЗ `session` — идентичность релея даёт снимок
/// транспорта, аргумент не читается; сообщение об ошибке session
/// здесь означало бы сломанный источник идентичности.
#[tokio::test]
async fn external_edit_with_owner_answer_relays_without_session_2789() {
    let (tools, memory, marks) = recording_hub();
    let n = needs_attention_task(&tools).await;
    let receipt = uwuwu_usecase::scoped_comment_transport(
        "Claude",
        false,
        call(
            &tools,
            "task_edit",
            json!({
                "number": n,
                "status": "In Progress",
                "owner_answer": "владелец: делай так",
            }),
        ),
    )
    .await
    .expect("внешний клиент снимает Needs attention без session");
    assert!(
        receipt.contains("relayed to the feed as owner comment"),
        "квитанция называет релей внешнего клиента: {receipt}"
    );
    let feed = memory.latest_comments(n).await.expect("лента носителя");
    assert!(
        feed.iter()
            .any(|c| c.actor_kind == "owner" && c.body == "владелец: делай так"),
        "релейный пост внешнего клиента в ленте: {feed:?}"
    );
    // #2789 (мутации M7/M8): метка релея несёт снимок транспорта
    // `oauth:Claude` — внешний исполнитель не эхо фабрики по построению.
    assert!(
        relay_mark(&marks, &feed, Some("oauth:Claude")),
        "метка релея внешнего клиента — oauth:Claude: {:?}",
        marks.lock().expect("marks lock")
    );
}

/// Без факта ответа снятие Needs attention остаётся запрещено; отказ
/// называет ключ — самообучающий текст доходит до живого агента (#1619).
#[tokio::test]
async fn task_edit_needs_attention_without_answer_still_refused() {
    let (tools, _memory) = hub();
    let n = needs_attention_task(&tools).await;
    for answer in [None, Some("   ")] {
        let mut args = json!({ "number": n, "status": "Design" });
        if let Some(text) = answer {
            args["owner_answer"] = json!(text);
        }
        let err = call(&tools, "task_edit", args)
            .await
            .expect_err("нет ответа — отказ");
        assert!(err.contains("owner_answer"), "отказ учит ключу: {err}");
    }
}

/// Ключ без смены статуса — не мутация и не generic «empty patch» (#1619).
#[tokio::test]
async fn task_edit_owner_answer_requires_status() {
    let (tools, _memory) = hub();
    let n = needs_attention_task(&tools).await;
    let err = call(
        &tools,
        "task_edit",
        json!({ "number": n, "owner_answer": "владелец: ок" }),
    )
    .await
    .expect_err("ключ без статуса — громкий отказ");
    assert!(
        err.contains("requires a status transition"),
        "отказ объясняет причину: {err}"
    );
}

/// Повтор после успешной записи — идемпотентная квитанция, а не ложный
/// «переход запрещён»; ключ на обычном ходе вне NA — с припиской (#1619/#1437).
#[tokio::test]
async fn task_edit_owner_answer_retry_outside_needs_attention_is_noted() {
    let (tools, memory) = hub();
    let n = needs_attention_task(&tools).await;
    call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "In Progress", "owner_answer": "владелец: ок" }),
    )
    .await
    .expect("первый вызов принят");
    // current == target: идемпотентная переустановка с тем же ключом.
    let retry = call(
        &tools,
        "task_edit",
        json!({ "number": n, "status": "In Progress", "owner_answer": "владелец: ок" }),
    )
    .await
    .expect("повтор после успеха не лжёт");
    assert!(
        retry.contains("carrier confirms"),
        "повтор не лжёт о статусе: {retry}"
    );
    // #2788 (Low-3): та же условная инструкция — на повторе после релея
    // слово уже в ленте, своей копии не писать.
    assert!(
        retry.contains("if the owner word is not in the feed yet, record it yourself"),
        "квитанция повтора несёт условную инструкцию: {retry}"
    );
    // #2733: повтор идемпотентен и по посту — релей ровно один.
    let feed = memory.latest_comments(n).await.expect("лента носителя");
    let relays = feed
        .iter()
        .filter(|c| c.actor_kind == "owner" && c.body == "владелец: ок")
        .count();
    assert_eq!(relays, 1, "релей поста после повтора один: {feed:?}");
    // Обычный ход на строке, которая никогда не была в NA, — канон не
    // меняется, ключ помечен как проигнорированный.
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "обычный ход с ключом", "body": "б" }),
    )
    .await
    .expect("create ок");
    let other = receipt_number(&created);
    call(
        &tools,
        "task_edit",
        json!({ "number": other, "priority": "medium", "automerge": true }),
    )
    .await
    .expect("поля разбора заполнены");
    // #2608: сид IP фикстурой; обычный ход с ключом вне окон причины
    // помечается ignored (квитанция называет окна).
    memory
        .set_status("Задачи uwuwu", other, uwuwu_domain::Status::InProgress)
        .await
        .expect("seed in progress");
    let next = call(
        &tools,
        "task_edit",
        json!({ "number": other, "status": "Result review", "owner_answer": "владелец: ок" }),
    )
    .await
    .expect("обычный ход легален");
    assert!(
        next.contains("owner_answer ignored"),
        "приписка вне NA: {next}"
    );
    assert!(
        next.contains("not Review → In Progress"),
        "квитанция называет окна ключа: {next}"
    );
    // #2788: инструкция ignored условна — на обычном ходе с ключом вне
    // NA слова в ленте нет, вызывающий его записывает сам; на повторе
    // после релея (ассерт выше) слова в ленте уже достаточно.
    assert!(
        next.contains("if the owner word is not in the feed yet, record it yourself"),
        "квитанция ignored несёт условную инструкцию: {next}"
    );
    // #2733: неиспользованный ключ комментария не пишет.
    let feed_other = memory
        .latest_comments(other)
        .await
        .expect("лента другой строки");
    assert!(
        !feed_other
            .iter()
            .any(|c| c.actor_kind == "owner" && c.body == "владелец: ок"),
        "игнорированный ключ в ленту не попадает: {feed_other:?}"
    );
}

/// #1619 (тестер): ответ владельца не открывает произвольные стадии —
/// белый список источников вопроса остаётся гейтом, носитель не тронут.
#[tokio::test]
async fn task_edit_owner_answer_keeps_whitelist_closed() {
    let (tools, memory) = hub();
    let n = needs_attention_task(&tools).await;
    for target in ["Done", "Todo"] {
        let err = call(
            &tools,
            "task_edit",
            json!({
                "number": n,
                "status": target,
                "owner_answer": "владелец: ответил, но не про это",
            }),
        )
        .await
        .expect_err("ответ не открывает стадию вне списка");
        assert!(
            err.contains("outside the pipeline canon"),
            "отказ по канону, а не по ключу: {err}"
        );
    }
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("card после отказов");
    assert!(
        card.lines()
            .next()
            .is_some_and(|l| l.ends_with("Needs attention")),
        "отказ не сдвинул строку: {card}"
    );
    let board = memory.read_board("Задачи uwuwu").await.expect("борд");
    let row = board
        .iter()
        .find(|t| t.number() == n)
        .expect("строка в борде");
    assert_eq!(
        row.status(),
        uwuwu_domain::Status::NeedsAttention,
        "носитель не тронут отказом"
    );
}

/// #1619 (тестер): ключ не сужает прежние рёбра и возврат реально
/// приземляется в носителе — квитанция «carrier confirms» обязана
/// подтверждаться task_get, а не только событием гарда.
#[tokio::test]
async fn task_edit_owner_answer_lands_on_carrier() {
    let (tools, memory) = hub();
    let n = needs_attention_task(&tools).await;
    let receipt = call(
        &tools,
        "task_edit",
        json!({
            "number": n,
            "status": "In Progress",
            "owner_answer": "владелец: возвращайся в работу",
        }),
    )
    .await
    .expect("ответ открывает возврат");
    assert!(receipt.contains("carrier confirms"), "{receipt}");
    let card = call(&tools, "task_get", json!({ "number": n }))
        .await
        .expect("card после записи");
    assert!(
        card.lines()
            .next()
            .is_some_and(|l| l.ends_with("In Progress")),
        "task_get видит записанный возврат: {card}"
    );
    let board = memory.read_board("Задачи uwuwu").await.expect("борд");
    let row = board
        .iter()
        .find(|t| t.number() == n)
        .expect("строка в борде");
    assert_eq!(
        row.status(),
        uwuwu_domain::Status::InProgress,
        "носитель зафиксировал возврат"
    );
    // Без ответа выход из NA закрыт вовсе (#2373): прежнее базовое ребро
    // NA → InProgress без ключа больше не пропускается.
    let other = needs_attention_named(&tools, "ребро без ключа закрыто").await;
    let err = call(
        &tools,
        "task_edit",
        json!({ "number": other, "status": "In Progress" }),
    )
    .await
    .expect_err("без ответа NA не открывается");
    assert!(err.contains("owner_answer"), "отказ учит ключу: {err}");
}

/// #1648: копия живого вывода task_get с хвостом комментов не несёт ленту
/// на носитель. Оракул — body_bytes из того же вывода: носитель байт-в-байт
/// равен телу, а не композитному рендеру.
#[tokio::test]
async fn task_body_strips_comments_tail_of_the_real_render() {
    let (tools, memory) = hub();
    let body = "## Постановка\n\nчистое тело карточки.\n";
    let (number, _) = create_task(&tools, "t: хвост в task_body", body).await;
    for i in 0..2 {
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": format!("коммент {i}") }),
        )
        .await
        .expect("comment");
    }
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    assert!(card.contains("--- comments (latest 2 of 2) ---"), "{card}");
    // create добавляет хвостовой перевод строки: оракул — срез тела из
    // рендера, а не строка, переданная в create.
    let body_at = card.find(body).expect("body in card");
    let body_end = card
        .find("\n\n--- comments (latest")
        .expect("tail boundary");
    let rendered_body = &card[body_at..body_end];
    let copied = &card[card.find("--- fm ---").expect("fm")..];

    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": copied }),
    )
    .await
    .expect("task_body ok");
    assert!(receipt.contains("replaced"), "квитанция: {receipt}");

    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored, rendered_body, "тело без ленты: {stored}");
    let declared_at = card.find("body_bytes: ").expect("fm") + "body_bytes: ".len();
    let declared_end = declared_at + card[declared_at..].find('\n').expect("end");
    let declared: usize = card[declared_at..declared_end].parse().expect("integer");
    assert_eq!(stored.len(), declared, "размер = body_bytes из копии");
}

/// #1648: та же копия в task_create рождает строку без ленты комментов.
#[tokio::test]
async fn task_create_strips_comments_tail_of_the_real_render() {
    let (tools, memory) = hub();
    let body = "## Постановка\n\nтело для копии.\n";
    let (number, _) = create_task(&tools, "t: источник для create", body).await;
    call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "коммент источника" }),
    )
    .await
    .expect("comment");
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let copied = &card[card.find("--- fm ---").expect("fm")..];

    let receipt = call(
        &tools,
        "task_create",
        json!({ "title": "t: копия с лентой", "body": copied }),
    )
    .await
    .expect("create ok");
    let created = receipt_number(&receipt);
    let stored = memory
        .read_issue("Задачи uwuwu", created)
        .await
        .expect("read")
        .body;
    assert!(
        !stored.contains("--- comments (latest"),
        "ленты нет: {stored}"
    );
    assert!(
        !stored.contains("коммент источника"),
        "коммента нет: {stored}"
    );
    assert!(stored.contains("тело для копии"), "тело на месте: {stored}");
}

async fn hash_of(tools: &ToolHub, number: u64) -> String {
    let card = call(tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    fm_hash(&card)
}

fn dumped_body(clean: &str) -> String {
    format!(
        "{clean}\n\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nстарый коммент\n"
    )
}

/// #1648: дамп засевается прямо в носитель (create его уже срезал бы).
/// Секционная правка грязного носителя даёт байт-в-байт то же тело, что
/// правка чистого: оракул — контрольная строка чистого носителя.
#[tokio::test]
async fn task_body_section_on_carrier_with_dump_matches_clean_carrier() {
    let (tools, memory) = hub();
    let seed = "## Постановка\n\nтело до дампа.\n";
    let (clean_no, _) = create_task(&tools, "t: чистое плечо", seed).await;
    let (dirty_no, _) = create_task(&tools, "t: грязное плечо", seed).await;
    let clean_body = memory
        .read_issue("Задачи uwuwu", clean_no)
        .await
        .expect("read")
        .body;
    let polluted = dumped_body(&clean_body);
    memory
        .replace_body(dirty_no, &polluted)
        .await
        .expect("seed dump");
    let seeded = memory
        .read_issue("Задачи uwuwu", dirty_no)
        .await
        .expect("read")
        .body;
    assert_eq!(seeded, polluted, "дамп реально лежит до правки");

    for (number, hash) in [
        (clean_no, hash_of(&tools, clean_no).await),
        (dirty_no, hash_of(&tools, dirty_no).await),
    ] {
        let receipt = call(
            &tools,
            "task_body_section",
            json!({
                "number": number,
                "section": "План",
                "content": "новая секция",
                "base_hash": hash,
            }),
        )
        .await
        .expect("section edit");
        assert!(receipt.contains("appended"), "квитанция: {receipt}");
    }

    let clean_stored = memory
        .read_issue("Задачи uwuwu", clean_no)
        .await
        .expect("read")
        .body;
    let dirty_stored = memory
        .read_issue("Задачи uwuwu", dirty_no)
        .await
        .expect("read")
        .body;
    assert_eq!(
        dirty_stored, clean_stored,
        "грязное против чистого плеча: {dirty_stored}"
    );
    assert!(!dirty_stored.contains("старый коммент"), "дамп снят");
    assert!(!dirty_stored.contains("--- comments"), "маркер снят");
}

/// #1648: дамп вне редактируемой секции снимается молча — гард сжатия
/// судит по собранному телу до среза и не требует `confirm: true`.
#[tokio::test]
async fn task_body_section_silent_when_dump_is_outside_edited_section() {
    let (tools, memory) = hub();
    let (number, _) = create_task(
        &tools,
        "t: дамп в другой секции",
        "## Постановка\n\nтело\n\n## Смежное\n\nссылка\n",
    )
    .await;
    let clean_body = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    memory
        .replace_body(number, &dumped_body(&clean_body))
        .await
        .expect("seed dump");
    let hash = hash_of(&tools, number).await;

    let receipt = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "Постановка",
            "content": "новое тело",
            "base_hash": hash,
        }),
    )
    .await
    .expect("section edit");
    assert!(receipt.contains("replaced"), "квитанция: {receipt}");
    assert!(!receipt.contains("confirm"), "гард молчит: {receipt}");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(stored.contains("новое тело"), "секция правлена: {stored}");
    assert!(!stored.contains("--- comments"), "дамп снят: {stored}");
}

/// #1648: шапка + хвост без тела — отказ «no effective content», носитель цел.
#[tokio::test]
async fn task_body_refuses_header_and_tail_without_body() {
    let (tools, memory) = hub();
    let body = "## Постановка\n\nтело остаётся.\n";
    let (number, _) = create_task(&tools, "t: отказ по хвосту", body).await;
    call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "коммент" }),
    )
    .await
    .expect("comment");
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let fm_start = card.find("--- fm ---").expect("fm");
    let body_start = card.find(body).expect("body in card");
    let header_and_tail = format!(
        "{}{}",
        &card[fm_start..body_start],
        "\n\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nкоммент\n"
    );
    let err = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": header_and_tail }),
    )
    .await
    .expect_err("отказ");
    assert!(err.contains("effective content"), "причина отказа: {err}");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(stored.contains("тело остаётся"), "носитель цел: {stored}");
}

/// #1648 + #2149 + #2166: копия карточки в `content` секции несёт чужие H2 и
/// fm-шапку — отказ до записи, носитель цел (лента комментов не легла).
#[tokio::test]
async fn task_body_section_refuses_copied_card_in_content() {
    let (tools, memory) = hub();
    let original_body = "## Постановка\n\nтело.\n\n## План\n\nстарое.\n";
    let (number, _) = create_task(&tools, "t: копия в content", original_body).await;
    let source = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read source")
        .body;
    call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "лента источника" }),
    )
    .await
    .expect("comment");
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let copied = &card[card.find("--- fm ---").expect("fm")..];
    let err = call(
        &tools,
        "task_body_section",
        json!({
            "number": number,
            "section": "План",
            "content": copied,
            "base_hash": hash_of(&tools, number).await,
        }),
    )
    .await
    .expect_err("скопированная карточка в content отклоняется");
    assert!(
        err.contains("foreign heading") || err.contains("embedded"),
        "причина отказа: {err}"
    );
    assert!(err.contains("section «План»"), "секция в отказе: {err}");
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(!stored.contains("--- fm ---"), "шапка не легла: {stored}");
    assert!(!stored.contains("--- comments"), "маркер не лёг: {stored}");
    assert!(
        !stored.contains("лента источника"),
        "лента не легла: {stored}"
    );
    assert_eq!(stored, source, "носитель цел: {stored}");

    // Плечо плана: лента в `content`, после неё дописан H2-хвост — отказ,
    // хвост источника не затирается (записи не было).
    let tail_body = "## Постановка\n\nтело.\n";
    let (tail_no, _) = create_task(&tools, "t: хвост после копии", tail_body).await;
    let tail_source = memory
        .read_issue("Задачи uwuwu", tail_no)
        .await
        .expect("read tail source")
        .body;
    let tail_card = call(&tools, "task_get", json!({ "number": tail_no }))
        .await
        .expect("get tail");
    let copied_with_tail = format!(
        "{}\n\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nлента источника\n\n## Хвост\n\nсохранённый хвост\n",
        &tail_card[tail_card.find("--- fm ---").expect("fm")..]
    );
    let err = call(
        &tools,
        "task_body_section",
        json!({
            "number": tail_no,
            "section": "Смежное",
            "content": copied_with_tail,
            "base_hash": hash_of(&tools, tail_no).await,
        }),
    )
    .await
    .expect_err("H2-хвост в content отклоняется");
    assert!(
        err.contains("foreign heading") && err.contains("## Постановка"),
        "первый чужой заголовок по порядку: {err}"
    );
    let stored_tail = memory
        .read_issue("Задачи uwuwu", tail_no)
        .await
        .expect("read tail")
        .body;
    assert_eq!(stored_tail, tail_source, "носитель цел: {stored_tail}");
    assert!(
        !stored_tail.contains("лента источника"),
        "лента не легла: {stored_tail}"
    );
}

// ---- tester #1648: приёмочный прогон главного сценария на MCP-поверхности ----

fn tester_fm_value(card: &str, key: &str) -> String {
    let prefix = format!("{key}: ");
    card.lines()
        .find_map(|l| l.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("fm-ключ {key:?} отсутствует: {card}"))
        .trim()
        .to_string()
}

/// Полный путь живого пользователя: прочитать карточку с комментами →
/// скопировать вывод от `--- fm ---` → записать копию через `task_body` и
/// через `task_create`. Оракул пути `task_body` — `body_hash`/`body_bytes`
/// из той же копии: носитель несёт тело источника байт-в-байт. Оракул пути
/// `task_create` — строка, рождённая из чистого тела источника (create
/// добавляет перевод строки): точное сравнение двух носителей.
#[tokio::test]
async fn tester_copy_of_card_with_comments_is_clean_on_both_write_paths() {
    let (tools, memory) = hub();
    let src_body = "## Постановка\n\nтело для копии.\n";
    let (src, _) = create_task(&tools, "t: источник с лентой", src_body).await;
    call(
        &tools,
        "task_comment",
        json!({ "number": src, "text": "первый коммент источника" }),
    )
    .await
    .expect("comment 1");
    call(
        &tools,
        "task_comment",
        json!({ "number": src, "text": "второй коммент источника" }),
    )
    .await
    .expect("comment 2");

    let card = call(&tools, "task_get", json!({ "number": src }))
        .await
        .expect("get source");
    assert!(
        card.contains("--- comments (latest 2 of 2) ---"),
        "лента есть: {card}"
    );
    let oracle_hash = tester_fm_value(&card, "body_hash");
    let oracle_bytes: usize = tester_fm_value(&card, "body_bytes")
        .parse()
        .expect("body_bytes");
    let copied = &card[card.find("--- fm ---").expect("fm")..];

    // Путь 1: task_body на существующей строке.
    let (target, _) = create_task(&tools, "t: цель task_body", "## Постановка\n\nстарое.\n").await;
    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": target, "body": copied }),
    )
    .await
    .expect("task_body");
    assert!(
        receipt.contains(&format!("; {oracle_bytes} bytes;")),
        "квитанция несёт точный размер тела источника: {receipt}"
    );
    assert!(
        receipt.contains(&format!("body_hash: {oracle_hash}")),
        "квитанция несёт точный хэш: {receipt}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", target)
        .await
        .expect("read target")
        .body;
    // task_create добавляет хвостовой перевод строки к телу источника —
    // оракул — body_bytes из прочитанной копии, а не строка, поданная в create.
    assert_eq!(stored.len(), oracle_bytes, "размер = oracle body_bytes");
    assert_eq!(
        stored,
        format!("{src_body}\n"),
        "носитель = тело источника байт-в-байт"
    );
    assert!(!stored.contains("--- comments"), "маркер не лёг: {stored}");
    assert!(
        !stored.contains("коммент источника"),
        "лента не легла: {stored}"
    );

    // Путь 2: та же копия в task_create рождает строку без ленты.
    // Оракул — строка, рождённая из ЧИСТОГО тела источника (create добавляет
    // свой перевод строки): сравнение точных байт, а не вхождений.
    let clean_source_body = memory
        .read_issue("Задачи uwuwu", src)
        .await
        .expect("read source")
        .body;
    let (control, _) = create_task(&tools, "t: контроль create", &clean_source_body).await;
    let control_stored = memory
        .read_issue("Задачи uwuwu", control)
        .await
        .expect("read control")
        .body;
    let receipt = call(
        &tools,
        "task_create",
        json!({ "title": "t: цель task_create", "body": copied }),
    )
    .await
    .expect("task_create");
    let created = receipt_number(&receipt);
    let stored_new = memory
        .read_issue("Задачи uwuwu", created)
        .await
        .expect("read created")
        .body;
    assert_eq!(
        stored_new, control_stored,
        "create из копии = create из чистого тела, байт-в-байт"
    );
    assert!(
        !stored_new.contains("--- comments"),
        "маркер не лёг: {stored_new}"
    );
    assert!(
        !stored_new.contains("коммент источника"),
        "лента не легла: {stored_new}"
    );
}

/// Регресс-пин «не перерезать»: чистое тело и копия без ленты проходят
/// границу байт-в-байт; срез не должен трогать текст без сигнатуры записи.
#[tokio::test]
async fn tester_clean_body_copy_is_not_overstripped() {
    let (tools, memory) = hub();
    let body = "## Постановка\n\nчистое тело.\n\n## План\n\nбез ленты.\n";
    let (number, _) = create_task(&tools, "t: чистая копия", body).await;
    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": number, "body": body }),
    )
    .await
    .expect("task_body");
    assert!(
        receipt.contains(&format!("; {} bytes;", body.len())),
        "квитанция несёт точный размер неизменённого тела: {receipt}"
    );
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert_eq!(stored, body, "чистое тело не тронуто");
}

/// Дельтовый пин Low-фикса (#1537): `data_base64: null` на проводе —
/// резервирование (как отсутствие аргумента), не-строка — громкий отказ.
/// Дев запинает диспетчер; здесь тот же контракт проверяется через
/// JSON-RPC-роутер — тем вызовом, который делает агент.
#[tokio::test]
async fn blob_put_null_data_base64_reserves_over_wire_and_wrong_type_refuses() {
    use super::test_support::call_tool_wire;
    use crate::api::McpState;

    let (tools, _memory) = hub();
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let mcp = crate::api::mcp_router(Arc::new(McpState {
        tools,
        oauth: Some(gate),
    }));

    let (status, msg) = call_tool_wire(
        &mcp,
        "blob_put",
        json!({ "filename": "null.png", "number": 1537, "data_base64": null }),
        &token,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(msg["result"]["isError"], json!(false), "{msg}");
    let receipt = msg["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(receipt.starts_with("key: blobs/uwuwu/1537/"), "{receipt}");
    assert!(receipt.contains("PUT URL (TTL 300 s"), "{receipt}");
    assert!(
        receipt.contains(&format!(
            "URL (TTL {} s): memory://",
            crate::api::test_support::PRESIGN_TTL_SECS
        )),
        "{receipt}"
    );

    let (_, wrong) = call_tool_wire(
        &mcp,
        "blob_put",
        json!({ "filename": "a.png", "number": 1537, "data_base64": 42 }),
        &token,
    )
    .await;
    assert_eq!(wrong["result"]["isError"], json!(true), "{wrong}");
    assert!(
        wrong["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("data_base64 must be a base64 string"),
        "{wrong}"
    );
}

/// Приём текста по blob-ключу (#1915): агент грузит байты в blob-канал,
/// в arguments уходит короткий ключ — большой литерал не экранируется.
async fn put_text_blob(tools: &ToolHub, number: u64, text: &str) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    let receipt = call(
        tools,
        "blob_put",
        json!({
            "filename": "report.md",
            "data_base64": encoded,
            "number": number,
            "project": "uwuwu"
        }),
    )
    .await
    .expect("blob_put");
    receipt
        .lines()
        .find_map(|line| line.strip_prefix("key: "))
        .expect("key in the blob_put receipt")
        .to_string()
}

#[tokio::test]
async fn task_comment_takes_large_text_from_blob_key_verbatim() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: blob comment", "## П\n\nдо.\n").await;
    let mut text = String::new();
    for i in 0..240 {
        text.push_str(&format!(
            "строка {i}: кавычки \" ' ` и \\ / — кириллица 🎯\n"
        ));
    }
    let marker = "хвост-контроль-1915";
    text.push_str(marker);
    assert!(
        text.len() > 10_000,
        "текст порядка десятка КБ: {}",
        text.len()
    );
    let key = put_text_blob(&tools, number, &text).await;

    let receipt = call(
        &tools,
        "task_comment",
        json!({ "number": number, "text_blob": key }),
    )
    .await
    .expect("comment by key");
    assert!(
        receipt.contains(&format!("{} bytes", text.len())),
        "{receipt}"
    );

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("control read");
    assert!(card.contains(marker), "хвост большого текста доехал");
    assert!(
        card.contains("кавычки \" ' ` и \\ /"),
        "кавычки и слеши не искажены экранированием"
    );
}

#[tokio::test]
async fn task_comment_refuses_ambiguous_absent_and_wrong_text_sources() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: отказы текста", "## П\n\nдо.\n").await;
    let key = put_text_blob(&tools, number, "из блоба").await;

    let both = call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "инлайн", "text_blob": key }),
    )
    .await
    .expect_err("обе формы — отказ");
    assert!(both.contains("not both"), "{both}");

    let absent = call(&tools, "task_comment", json!({ "number": number }))
        .await
        .expect_err("нет текста — отказ");
    assert!(absent.contains("text_blob"), "{absent}");

    let wrong = call(
        &tools,
        "task_comment",
        json!({ "number": number, "body": "опечатка" }),
    )
    .await
    .expect_err("body — чужой ключ");
    assert!(wrong.contains("text_blob"), "{wrong}");
    assert!(wrong.contains("the tool knows"), "{wrong}");

    let bad_key = call(
        &tools,
        "task_comment",
        json!({ "number": number, "text_blob": "../etc/passwd" }),
    )
    .await
    .expect_err("ключ вне гарда — отказ");
    assert!(bad_key.contains("guard"), "{bad_key}");

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("control read");
    assert!(
        !card.contains("из блоба"),
        "ни один коммент не ушёл: {card}"
    );
    assert!(!card.contains("инлайн"), "ни один коммент не ушёл: {card}");
}

#[tokio::test]
async fn task_body_takes_full_body_from_blob_key() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: body blob", "## П\n\nстарое тело.\n").await;
    let mut body = String::from("## Итог\n\nновое тело из блоба\n\n");
    for i in 0..180 {
        body.push_str(&format!("строка {i}: \"кавычки\" и \\ слеши\n"));
    }
    let key = put_text_blob(&tools, number, &body).await;

    let receipt = call(
        &tools,
        "task_body",
        json!({ "number": number, "project": "uwuwu", "body_blob": key }),
    )
    .await
    .expect("body by key");
    assert!(receipt.contains("body of #"), "{receipt}");

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("control read");
    assert!(
        card.contains("новое тело из блоба") && card.contains("строка 179:"),
        "контрольное чтение: {card}"
    );
    assert!(!card.contains("старое тело."), "старое тело ушло: {card}");
}

/// High-находка ревью: пустой объект — это промах заливки, а не акт
/// «очистить тело». Пустой/whitespace blob обязан отказать, носитель
/// остаётся прежним; инлайн `body: ""` по-прежнему очищает осознанно.
#[tokio::test]
async fn empty_blob_never_clears_the_task_body() {
    use uwuwu_usecase::BlobStore as _;

    // blob_put с data_base64 сам отказывает пустой payload — объект
    // кладём напрямую в носитель: ровно то, что остаётся после
    // промашной заливки пресайном (потерянный --data-binary).
    let store = Arc::new(crate::s3::MemoryBlobStore::default());
    let blobs = Arc::new(uwuwu_usecase::BlobUseCase::ready(
        store.clone(),
        crate::api::test_support::blob_limits(),
    ));
    let (tools, _memory) = tool_hub(
        Arc::new(StubWiki),
        blobs,
        Arc::new(StubCronState::default()),
    );
    let original = "## П\n\nтело, которое нельзя терять.\n";
    let (number, _) = create_task(&tools, "t: пустой блоб", original).await;
    for (index, content) in ["", " \n\t "].into_iter().enumerate() {
        let key = uwuwu_domain::BlobKey::parse(&format!("blobs/uwuwu/{number}/e{index}-empty.md"))
            .expect("ключ пробы");
        store
            .put(&key, "text/plain", content.as_bytes())
            .await
            .expect("empty object in the store");
        let key = key.as_str().to_string();
        let err = call(
            &tools,
            "task_body",
            json!({ "number": number, "project": "uwuwu", "body_blob": key }),
        )
        .await
        .expect_err("пустой блоб — отказ");
        assert!(err.contains("empty"), "{err}");
        let card = call(&tools, "task_get", json!({ "number": number }))
            .await
            .expect("control read");
        assert!(
            card.contains("тело, которое нельзя терять."),
            "тело сохранено: {card}"
        );
    }
}

#[tokio::test]
async fn task_body_refuses_both_text_sources() {
    let (tools, _memory) = hub();
    let (number, _) = create_task(&tools, "t: обе формы тела", "## П\n\nдо.\n").await;
    let key = put_text_blob(&tools, number, "из блоба").await;
    let err = call(
        &tools,
        "task_body",
        json!({
            "number": number,
            "project": "uwuwu",
            "body": "инлайн",
            "body_blob": key
        }),
    )
    .await
    .expect_err("обе формы — отказ");
    assert!(err.contains("not both"), "{err}");
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("control read");
    assert!(!card.contains("из блоба"), "{card}");
}

/// Blob-объект без ещё не существующей строки (#2644): misc-сегмент
/// ключа, как пресайнин PUT до создания строки в живом канале.
async fn put_misc_text_blob(tools: &ToolHub, text: &str) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    let receipt = call(
        tools,
        "blob_put",
        json!({
            "filename": "create-body.md",
            "data_base64": encoded,
            "project": "uwuwu"
        }),
    )
    .await
    .expect("blob_put без номера");
    receipt
        .lines()
        .find_map(|line| line.strip_prefix("key: "))
        .expect("key in the blob_put receipt")
        .to_string()
}

/// Число открытых строк доски — счётчик «строка не создана» для
/// негативных проб create.
async fn board_row_count(tools: &ToolHub) -> usize {
    let list = call(tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("list");
    let rows: Value = serde_json::from_str(&list).expect("rows — JSON-массив");
    rows.as_array().expect("массив строк").len()
}

#[tokio::test]
async fn task_create_takes_body_from_blob_key() {
    let (tools, memory) = hub();
    let mut body = String::from(
        "## Постановка\n\nblob-тело при создании строки.\n\n## Итог\n\nрезультат из блоба\n\n",
    );
    for i in 0..240 {
        body.push_str(&format!(
            "строка {i}: \"кавычки\" и \\ слеши — маркер 2644\n"
        ));
    }
    assert!(
        body.len() > 10_000,
        "тело порядка десятка КБ: {}",
        body.len()
    );
    let key = put_misc_text_blob(&tools, &body).await;
    assert!(key.contains("/misc/"), "объект до строки — misc: {key}");

    let receipt = call(
        &tools,
        "task_create",
        json!({ "title": "t: тело из блоба", "body_blob": key }),
    )
    .await
    .expect("create by blob key");
    let number = receipt_number(&receipt);
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;

    // Тот же текст инлайн рождает байт-в-байт то же тело: blob-текст
    // проходит ровно тот же split_body/рендер, что инлайн-body.
    let (inline_number, _) = create_task(&tools, "t: тело инлайн", &body).await;
    let stored_inline = memory
        .read_issue("Задачи uwuwu", inline_number)
        .await
        .expect("read inline twin")
        .body;
    assert_eq!(stored, stored_inline, "blob-тело равно инлайн-близнецу");
    assert!(
        stored.contains("результат из блоба") && stored.contains("строка 239:"),
        "хвост и итог доехали: {} …",
        &stored[..stored.len().min(120)]
    );

    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("control read");
    assert!(
        card.contains(&format!("body_bytes: {}", stored.len())),
        "заявленный размер равен записанному телу: {card}"
    );
}

#[tokio::test]
async fn task_create_explicit_fields_win_over_blob_body() {
    let (tools, memory) = hub();
    let key = put_misc_text_blob(
        &tools,
        "## Постановка\n\nblob-only-marker\n\n## Итог\n\nblob-result-marker\n",
    )
    .await;
    let receipt = call(
        &tools,
        "task_create",
        json!({
            "title": "t: явные поля поверх блоба",
            "body_blob": key,
            "statement": "explicit-statement-marker",
            "result": "explicit-result-marker"
        }),
    )
    .await
    .expect("create with explicit fields");
    let number = receipt_number(&receipt);
    let stored = memory
        .read_issue("Задачи uwuwu", number)
        .await
        .expect("read")
        .body;
    assert!(
        stored.contains("explicit-statement-marker") && stored.contains("explicit-result-marker"),
        "явные поля записаны: {stored}"
    );
    assert!(
        !stored.contains("blob-only-marker") && !stored.contains("blob-result-marker"),
        "сплит blob-тела отброшен явными полями: {stored}"
    );
}

/// Негативы #2644: оба источника, пустой/пробельный объект,
/// отсутствующий объект и чужой ключ — все отказы до создания
/// строки (счётчик доски не двигается); без обоих ключей тела
/// прежнее создание с пустым телом сохраняется.
#[tokio::test]
async fn task_create_refuses_bad_blob_sources_without_creating_a_row() {
    use uwuwu_usecase::BlobStore as _;

    let store = Arc::new(crate::s3::MemoryBlobStore::default());
    let blobs = Arc::new(uwuwu_usecase::BlobUseCase::ready(
        store.clone(),
        crate::api::test_support::blob_limits(),
    ));
    let (tools, _memory) = tool_hub(
        Arc::new(StubWiki),
        blobs,
        Arc::new(StubCronState::default()),
    );
    let before = board_row_count(&tools).await;

    let both = call(
        &tools,
        "task_create",
        json!({
            "title": "t: оба тела",
            "body": "инлайн",
            "body_blob": "blobs/uwuwu/misc/x-a.md"
        }),
    )
    .await
    .expect_err("обе формы — отказ");
    assert!(both.contains("not both"), "{both}");

    for (index, content) in ["", " \n\t "].into_iter().enumerate() {
        let blob = uwuwu_domain::BlobKey::parse(&format!("blobs/uwuwu/misc/e{index}-empty.md"))
            .expect("ключ пробы");
        store
            .put(&blob, "text/plain", content.as_bytes())
            .await
            .expect("empty object in the store");
        let err = call(
            &tools,
            "task_create",
            json!({
                "title": "t: пустой блоб",
                "body_blob": blob.as_str().to_string()
            }),
        )
        .await
        .expect_err("пустой блоб — отказ");
        assert!(err.contains("empty"), "{err}");
    }

    let missing = call(
        &tools,
        "task_create",
        json!({
            "title": "t: нет объекта",
            "body_blob": "blobs/uwuwu/misc/absent-2644.md"
        }),
    )
    .await
    .expect_err("отсутствующий объект — отказ");
    assert!(missing.contains("no such object"), "{missing}");

    let wrong = call(
        &tools,
        "task_create",
        json!({ "title": "t: чужой ключ", "nope": 1 }),
    )
    .await
    .expect_err("чужой ключ — отказ");
    assert!(wrong.contains("body_blob"), "{wrong}");
    assert!(wrong.contains("the tool knows"), "{wrong}");

    assert_eq!(
        board_row_count(&tools).await,
        before,
        "ни один отказ не создал строку"
    );

    // Легаси: ни одного ключа тела — строка создаётся как прежде.
    let created = call(&tools, "task_create", json!({ "title": "t: без тела" }))
        .await
        .expect("create without body keys");
    let number = receipt_number(&created);
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("control read");
    assert!(
        card.contains("## Постановка\n\nt: без тела"),
        "легаси-рендер пустого тела: {card}"
    );
}

/// Частичные явные поля (#2644, tester): заданное поле выигрывает,
/// незаданное добирается сплитом blob-тела.
#[tokio::test]
async fn task_create_partial_explicit_fields_take_rest_from_blob() {
    let (tools, memory) = hub();
    let key = put_misc_text_blob(
        &tools,
        "## Постановка\n\nblob-statement-marker\n\n## Итог\n\nblob-result-marker\n",
    )
    .await;

    let receipt = call(
        &tools,
        "task_create",
        json!({
            "title": "t: явный statement поверх блоба",
            "body_blob": key,
            "statement": "explicit-only-statement"
        }),
    )
    .await
    .expect("create: explicit statement + blob");
    let stored = memory
        .read_issue("Задачи uwuwu", receipt_number(&receipt))
        .await
        .expect("read")
        .body;
    assert!(stored.contains("explicit-only-statement"), "{stored}");
    assert!(stored.contains("blob-result-marker"), "{stored}");
    assert!(!stored.contains("blob-statement-marker"), "{stored}");

    let receipt = call(
        &tools,
        "task_create",
        json!({
            "title": "t: явный result поверх блоба",
            "body_blob": key,
            "result": "explicit-only-result"
        }),
    )
    .await
    .expect("create: explicit result + blob");
    let stored = memory
        .read_issue("Задачи uwuwu", receipt_number(&receipt))
        .await
        .expect("read")
        .body;
    assert!(stored.contains("explicit-only-result"), "{stored}");
    assert!(stored.contains("blob-statement-marker"), "{stored}");
    assert!(!stored.contains("blob-result-marker"), "{stored}");
}

/// Плохой blob-ключ отказывает даже при обоих явных полях (#2644,
/// tester): тело читается и валидируется до сплита, плохой ключ не
/// игнорируется молча; строка не создаётся.
#[tokio::test]
async fn task_create_bad_blob_refused_even_when_explicit_fields_win() {
    let (tools, _memory) = hub();
    let before = board_row_count(&tools).await;
    let err = call(
        &tools,
        "task_create",
        json!({
            "title": "t: явные поля и битый блоб",
            "body_blob": "blobs/uwuwu/misc/absent-2644-explicit.md",
            "statement": "explicit-statement-marker",
            "result": "explicit-result-marker"
        }),
    )
    .await
    .expect_err("битый блоб при явных полях — отказ");
    assert!(err.contains("no such object"), "{err}");
    assert_eq!(board_row_count(&tools).await, before, "строка не создана");
}

/// Пустая строка ключа body_blob — «не задан» (#2644, tester):
/// легаси-создание без тела, как при отсутствии обоих ключей.
#[tokio::test]
async fn task_create_empty_blob_key_means_absent() {
    let (tools, _memory) = hub();
    let receipt = call(
        &tools,
        "task_create",
        json!({ "title": "t: пустой ключ блоба", "body_blob": "  " }),
    )
    .await
    .expect("create with empty blob key");
    let card = call(
        &tools,
        "task_get",
        json!({ "number": receipt_number(&receipt) }),
    )
    .await
    .expect("control read");
    assert!(
        card.contains("## Постановка\n\nt: пустой ключ блоба"),
        "легаси-рендер пустого тела: {card}"
    );
}

#[test]
fn descriptors_advertise_blob_text_channels() {
    let list = tool_descriptors();
    let comment = list
        .as_array()
        .expect("catalog")
        .iter()
        .find(|t| t["name"] == "task_comment")
        .expect("task_comment in catalog");
    let props = comment["inputSchema"]["properties"]
        .as_object()
        .expect("props");
    assert!(
        props.contains_key("text") && props.contains_key("text_blob"),
        "обе формы текста в схеме: {props:?}"
    );
    let description = comment["description"].as_str().expect("description");
    assert!(
        description.contains("blob_put") && description.contains("UTF-8"),
        "контракт приёма в описании: {description}"
    );

    let body = list
        .as_array()
        .expect("catalog")
        .iter()
        .find(|t| t["name"] == "task_body")
        .expect("task_body in catalog");
    let props = body["inputSchema"]["properties"]
        .as_object()
        .expect("props");
    assert!(
        props.contains_key("body") && props.contains_key("body_blob"),
        "обе формы тела в схеме: {props:?}"
    );

    let create = list
        .as_array()
        .expect("catalog")
        .iter()
        .find(|t| t["name"] == "task_create")
        .expect("task_create in catalog");
    let props = create["inputSchema"]["properties"]
        .as_object()
        .expect("props");
    assert!(
        props.contains_key("body") && props.contains_key("body_blob"),
        "обе формы тела create в схеме: {props:?}"
    );
    let description = create["description"].as_str().expect("description");
    assert!(
        description.contains("body_blob")
            && description.contains("blob_put")
            && description.contains("UTF-8"),
        "контракт blob-канала create в описании: {description}"
    );

    let section = list
        .as_array()
        .expect("catalog")
        .iter()
        .find(|t| t["name"] == "task_body_section")
        .expect("task_body_section in catalog");
    let props = section["inputSchema"]["properties"]
        .as_object()
        .expect("props");
    assert!(
        props.contains_key("content") && props.contains_key("content_blob"),
        "обе формы секции в схеме: {props:?}"
    );
    let description = section["description"].as_str().expect("description");
    assert!(
        description.contains("content_blob") && description.contains("blob_put"),
        "контракт блоба секции в описании: {description}"
    );
}

/// uwuwu#2010 (tester): главный путь каталога — форма возврата доходит
/// до агента в ответе MCP tools/list, а не только во внутреннем дескрипторе.
/// Повторяет живую пробу тестера: POST /mcp → result.tools → description.
#[tokio::test]
async fn mcp_tools_list_declares_return_form_of_every_tool() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    // Arrange
    let (tools, _memory) = hub();
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let state = Arc::new(super::McpState {
        tools,
        oauth: Some(gate),
    });
    let app = super::mcp_router(state);

    // Act — тот же вызов, что делает агент при запросе каталога.
    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&bytes).unwrap();

    // Assert
    let catalog = json["result"]["tools"]
        .as_array()
        .expect("tools/list отдаёт массив дескрипторов");
    assert!(!catalog.is_empty(), "каталог tools/list пуст");
    let mut array_forms = 0;
    for tool in catalog {
        let name = tool["name"].as_str().unwrap_or_default();
        let description = tool["description"].as_str().unwrap_or_default();
        if name == "task_list" {
            assert!(
                description.starts_with("Returns a JSON array:"),
                "task_list: форма не объявлена: {description}"
            );
            array_forms += 1;
        } else if matches!(name, "task_create" | "session_export") {
            // Исключения формы A (#2270): JSON-объект вместо строки.
            assert!(
                description.starts_with("Returns a JSON object:"),
                "{name}: форма не объявлена: {description}"
            );
        } else {
            assert!(
                description.starts_with("Returns a string:"),
                "{name}: форма не объявлена: {description}"
            );
        }
    }
    assert_eq!(
        array_forms, 1,
        "только task_list вправе объявлять JSON-массив"
    );
}

/// uwuwu#2010 (tester): объявленная форма против факта tools/call на
/// представителях task_list/task_get/task_create: у task_list сверяется и
/// объявление, и разбор вывода; у task_get и task_create — фактическая форма
/// ответа. Дрейф хендлеров остальных тулов проба не ловит — остаток среза.
#[tokio::test]
async fn declared_return_form_matches_tool_call_reality() {
    let (tools, _memory) = hub();

    // task_list: объявлен массив — и текст разбирается в массив.
    let catalog = tools.descriptors();
    let list_desc = catalog
        .as_array()
        .expect("каталог — массив")
        .iter()
        .find(|t| t["name"] == "task_list")
        .expect("task_list в каталоге")["description"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        list_desc.starts_with("Returns a JSON array:"),
        "task_list: {list_desc}"
    );
    let list_text = call(&tools, "task_list", json!({}))
        .await
        .expect("task_list отвечает");
    let parsed: Value = serde_json::from_str(&list_text).expect("task_list: не JSON-текст");
    assert!(
        parsed.is_array(),
        "task_list объявил массив, а отдал: {list_text}"
    );

    // task_get: объявлена строка — карточка markdown, не объект с полями.
    let (number, _) = create_task(&tools, "t: form match", "## Постановка\n\nТело.\n").await;
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("task_get отвечает");
    assert!(
        card.starts_with('#'),
        "карточка — markdown-строка, не объект: {card}"
    );

    // task_create: подсказка обещает номер после # — квитанция его несёт.
    let receipt = call(&tools, "task_create", json!({ "title": "t: form match 2" }))
        .await
        .expect("task_create отвечает");
    assert!(
        receipt_number(&receipt) > 0,
        "квитанция без номера: {receipt}"
    );
}

/// Фейк пробы для пина ожидания `pr_status`: всегда Pending
/// (ревью-раунд 1 Low-2).
struct PendingPrs {
    calls: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl uwuwu_usecase::PrGateway for PendingPrs {
    async fn probe(
        &self,
        _repo: &str,
        _pr: Option<&str>,
        _branch: Option<&str>,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::PrProbe> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(uwuwu_usecase::PrProbe {
            state: uwuwu_usecase::PrState::Pending,
            url: None,
            head_sha: None,
        })
    }

    async fn merge(&self, _repo: &str, _pr: &str) -> uwuwu_usecase::UsecaseResult<()> {
        Ok(())
    }
}

#[tokio::test]
async fn pr_status_pending_wait_exhausts_without_final_sleep() {
    // Ревью-раунд 1 Low-2: wait_secs=1 меньше pending TTL кэша (5 с, #2623) —
    // следующий сон в бюджет не влезает: возврат немедленный с
    // wait_exhausted=true, а не сон до дедлайна с протухшим
    // probed_at. Старая форма спала остаток (~1 с) перед возвратом.
    let (base, _mem) = hub();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let tools = Arc::new(ToolHub {
        tasks: base.tasks.clone(),
        docs: base.docs.clone(),
        grep: base.grep.clone(),
        person: base.person.clone(),
        writer: base.writer.clone(),
        wiki: base.wiki.clone(),
        sessions: base.sessions.clone(),
        search: base.search.clone(),
        crons: base.crons.clone(),
        blobs: base.blobs.clone(),
        attachments: base.attachments.clone(),
        secrets: base.secrets.clone(),
        goals: base.goals.clone(),
        questions: base.questions.clone(),
        prs: Some(Arc::new(uwuwu_usecase::CachedPrGateway::new(Arc::new(
            PendingPrs {
                calls: calls.clone(),
            },
        )))),
        project_repos: [("uwuwu".to_string(), "o/r".to_string())]
            .into_iter()
            .collect(),
    });
    let receipt = call(
        &tools,
        "task_create",
        json!({ "title": "t: pr_status wait pin", "project": "uwuwu" }),
    )
    .await
    .expect("task_create отвечает");
    let number = receipt_number(&receipt);
    let started = std::time::Instant::now();
    let text = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu", "wait_secs": 1 }),
    )
    .await
    .expect("pr_status отвечает");
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(900),
        "финального сна до дедлайна быть не должно: {elapsed:?}"
    );
    assert!(text.contains("\"state\":\"pending\""), "{text}");
    assert!(text.contains("\"wait_exhausted\":true"), "{text}");
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
}

/// #2623 срез 1: wait-цикл спит pending TTL, а не терминальный —
/// с pending TTL 50 мс и бюджетом 1 с Pending-проба обязана
/// перепробить внутри бюджета; возврат сна на ttl() (60 с) краснит пин.
#[tokio::test]
async fn pr_status_pending_wait_reprobes_on_pending_ttl() {
    let (base, _mem) = hub();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let tools = Arc::new(ToolHub {
        tasks: base.tasks.clone(),
        docs: base.docs.clone(),
        grep: base.grep.clone(),
        person: base.person.clone(),
        writer: base.writer.clone(),
        wiki: base.wiki.clone(),
        sessions: base.sessions.clone(),
        search: base.search.clone(),
        crons: base.crons.clone(),
        blobs: base.blobs.clone(),
        attachments: base.attachments.clone(),
        secrets: base.secrets.clone(),
        goals: base.goals.clone(),
        questions: base.questions.clone(),
        prs: Some(Arc::new(uwuwu_usecase::CachedPrGateway::with_ttls(
            Arc::new(PendingPrs {
                calls: calls.clone(),
            }),
            std::time::Duration::from_secs(60),
            std::time::Duration::from_millis(50),
        ))),
        project_repos: [("uwuwu".to_string(), "o/r".to_string())]
            .into_iter()
            .collect(),
    });
    let receipt = call(
        &tools,
        "task_create",
        json!({ "title": "t: pr_status pending ttl wait pin", "project": "uwuwu" }),
    )
    .await
    .expect("task_create отвечает");
    let number = receipt_number(&receipt);
    let text = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu", "wait_secs": 1 }),
    )
    .await
    .expect("pr_status отвечает");
    assert!(text.contains("\"state\":\"pending\""), "{text}");
    assert!(
        calls.load(std::sync::atomic::Ordering::Relaxed) >= 2,
        "wait-цикл перепробил внутри бюджета на pending TTL"
    );
}

/// Фейк пробы с отказом для пинов класса отказа `pr_status` (#2623 срез 2).
struct FailingPrs {
    err: uwuwu_usecase::UsecaseError,
}

#[async_trait::async_trait]
impl uwuwu_usecase::PrGateway for FailingPrs {
    async fn probe(
        &self,
        _repo: &str,
        _pr: Option<&str>,
        _branch: Option<&str>,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::PrProbe> {
        Err(self.err.clone())
    }

    async fn merge(&self, _repo: &str, _pr: &str) -> uwuwu_usecase::UsecaseResult<()> {
        Ok(())
    }
}

async fn hub_with_failing_prs(err: uwuwu_usecase::UsecaseError) -> (Arc<ToolHub>, u64) {
    let (base, _mem) = hub();
    let tools = Arc::new(ToolHub {
        tasks: base.tasks.clone(),
        docs: base.docs.clone(),
        grep: base.grep.clone(),
        person: base.person.clone(),
        writer: base.writer.clone(),
        wiki: base.wiki.clone(),
        sessions: base.sessions.clone(),
        search: base.search.clone(),
        crons: base.crons.clone(),
        blobs: base.blobs.clone(),
        attachments: base.attachments.clone(),
        secrets: base.secrets.clone(),
        goals: base.goals.clone(),
        questions: base.questions.clone(),
        prs: Some(Arc::new(uwuwu_usecase::CachedPrGateway::new(Arc::new(
            FailingPrs { err },
        )))),
        project_repos: [("uwuwu".to_string(), "o/r".to_string())]
            .into_iter()
            .collect(),
    });
    let receipt = call(
        &tools,
        "task_create",
        json!({ "title": "t: pr_status err class pin", "project": "uwuwu" }),
    )
    .await
    .expect("task_create отвечает");
    (tools, receipt_number(&receipt))
}

#[tokio::test]
async fn pr_status_transient_probe_error_carries_class() {
    // #2623 срез 2 (NFT-1): transient-отказ несёт точную подстроку
    // класса и текст источника; JSON-вердикта состояния нет.
    let (tools, number) = hub_with_failing_prs(uwuwu_usecase::UsecaseError::PrTransient(
        "gh pr view: HTTP 502".into(),
    ))
    .await;
    let err = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu" }),
    )
    .await
    .expect_err("отказ пробы — громкий отказ, не вердикт");
    assert!(err.contains("probe unavailable (transient)"), "{err}");
    assert!(err.contains("HTTP 502"), "{err}");
    assert!(!err.contains("\"state\""), "{err}");
}

#[tokio::test]
async fn pr_status_definitive_probe_error_carries_class() {
    // #2623 срез 2 (NFT-1): definitive-отказ несёт точную подстроку
    // класса и текст источника.
    let (tools, number) =
        hub_with_failing_prs(uwuwu_usecase::UsecaseError::Pr("no such PR".into())).await;
    let err = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu" }),
    )
    .await
    .expect_err("отказ пробы — громкий отказ, не вердикт");
    assert!(err.contains("probe refused (definitive)"), "{err}");
    assert!(err.contains("no such PR"), "{err}");
}

#[tokio::test]
async fn pr_status_without_project_repo_is_loud_refusal() {
    // #2439: проект без repo в карте хаба — громкий отказ с подсказкой
    // fallback, не тихая пустота; отказ проверяется до чтения карточки.
    let (tools, _mem) = hub();
    let err = call(
        &tools,
        "pr_status",
        json!({ "number": 424242, "project": "uwuwu" }),
    )
    .await
    .expect_err("без repo в карте — отказ");
    assert!(err.contains("has no repo"), "{err}");
    assert!(err.contains("fallback"), "{err}");
}

/// Фейк пробы для пинов ожидания `pr_status` (#2439, раунд тестера):
/// очередь исходов по порядку вызовов + счётчик внутренних проб.
struct ScriptedPrs {
    calls: Arc<std::sync::atomic::AtomicUsize>,
    outcomes: std::sync::Mutex<std::collections::VecDeque<uwuwu_usecase::PrProbe>>,
}

impl ScriptedPrs {
    fn new(outcomes: Vec<uwuwu_usecase::PrProbe>) -> Self {
        Self {
            calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            outcomes: std::sync::Mutex::new(outcomes.into()),
        }
    }
}

#[async_trait::async_trait]
impl uwuwu_usecase::PrGateway for ScriptedPrs {
    async fn probe(
        &self,
        _repo: &str,
        _pr: Option<&str>,
        _branch: Option<&str>,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::PrProbe> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut outcomes = self.outcomes.lock().unwrap();
        Ok(outcomes.pop_front().unwrap_or(uwuwu_usecase::PrProbe {
            state: uwuwu_usecase::PrState::Pending,
            url: None,
            head_sha: None,
        }))
    }

    async fn merge(&self, _repo: &str, _pr: &str) -> uwuwu_usecase::UsecaseResult<()> {
        Ok(())
    }
}

fn pr_probe_open() -> uwuwu_usecase::PrProbe {
    uwuwu_usecase::PrProbe {
        state: uwuwu_usecase::PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: true,
            base_fresh: true,
        },
        url: Some("https://github.com/o/r/pull/5".into()),
        head_sha: None,
    }
}

fn epoch_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// ToolHub с фейковой пробой и строкой проекта uwuwu (repo в карте) —
/// точка входа пинов ожидания `pr_status` ниже.
async fn hub_with_scripted_prs(
    fake: ScriptedPrs,
) -> (Arc<ToolHub>, u64, Arc<std::sync::atomic::AtomicUsize>) {
    // Arrange
    let calls = fake.calls.clone();
    let (base, _mem) = hub();
    let tools = Arc::new(ToolHub {
        tasks: base.tasks.clone(),
        docs: base.docs.clone(),
        grep: base.grep.clone(),
        person: base.person.clone(),
        writer: base.writer.clone(),
        wiki: base.wiki.clone(),
        sessions: base.sessions.clone(),
        search: base.search.clone(),
        crons: base.crons.clone(),
        blobs: base.blobs.clone(),
        attachments: base.attachments.clone(),
        secrets: base.secrets.clone(),
        goals: base.goals.clone(),
        questions: base.questions.clone(),
        prs: Some(Arc::new(uwuwu_usecase::CachedPrGateway::new(Arc::new(
            fake,
        )))),
        project_repos: [("uwuwu".to_string(), "o/r".to_string())]
            .into_iter()
            .collect(),
    });
    let receipt = call(
        &tools,
        "task_create",
        json!({ "title": "t: pr_status deferred wait pin", "project": "uwuwu" }),
    )
    .await
    .expect("task_create отвечает");
    (tools, receipt_number(&receipt), calls)
}

#[tokio::test]
async fn pr_status_deferred_reset_beyond_budget_returns_immediately() {
    // #2439 (тестер): Deferred с reset за бюджетом wait_secs —
    // немедленный возврат deferred без сжигания бюджета и без
    // пометки wait_exhausted; сеть повторно не трогается.
    // Arrange
    let reset = epoch_now() + 3600;
    let fake = ScriptedPrs::new(vec![uwuwu_usecase::PrProbe {
        state: uwuwu_usecase::PrState::Deferred {
            reset_epoch: Some(reset),
            retry_after_secs: None,
        },
        url: None,
        head_sha: None,
    }]);
    let (tools, number, calls) = hub_with_scripted_prs(fake).await;

    // Act
    let started = std::time::Instant::now();
    let text = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu", "wait_secs": 10 }),
    )
    .await
    .expect("pr_status отвечает");
    let elapsed = started.elapsed();

    // Assert
    assert!(text.contains("\"state\":\"deferred\""), "{text}");
    assert!(
        text.contains("\"wait_exhausted\":false"),
        "reset за бюджетом — не исчерпание: {text}"
    );
    assert!(text.contains(&format!("\"reset_epoch\":{reset}")), "{text}");
    assert!(
        elapsed < std::time::Duration::from_millis(900),
        "возврат немедленный, сон до reset не сжигается: {elapsed:?}"
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[tokio::test]
async fn pr_status_deferred_reset_within_budget_sleeps_and_reprobes() {
    // #2439 (тестер): Deferred с reset внутри бюджета — сон до
    // reset и одна перепроба; вердикт отдаётся по свежей пробе.
    // Arrange
    let fake = ScriptedPrs::new(vec![
        uwuwu_usecase::PrProbe {
            state: uwuwu_usecase::PrState::Deferred {
                reset_epoch: Some(epoch_now() + 2),
                retry_after_secs: None,
            },
            url: None,
            head_sha: None,
        },
        pr_probe_open(),
    ]);
    let (tools, number, calls) = hub_with_scripted_prs(fake).await;

    // Act
    let started = std::time::Instant::now();
    let text = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu", "wait_secs": 30 }),
    )
    .await
    .expect("pr_status отвечает");
    let elapsed = started.elapsed();

    // Assert
    assert!(text.contains("\"state\":\"open\""), "{text}");
    assert!(text.contains("\"wait_exhausted\":false"), "{text}");
    assert!(
        elapsed >= std::time::Duration::from_millis(900),
        "тул спал до reset перед перепробой: {elapsed:?}"
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
}

#[tokio::test]
async fn pr_status_deferred_retry_after_within_budget_sleeps_and_reprobes() {
    // #2439 (тестер): Deferred с retry_after внутри бюджета — сон
    // заданные секунды и одна перепроба, как у reset-ветки.
    // Arrange
    let fake = ScriptedPrs::new(vec![
        uwuwu_usecase::PrProbe {
            state: uwuwu_usecase::PrState::Deferred {
                reset_epoch: None,
                retry_after_secs: Some(1),
            },
            url: None,
            head_sha: None,
        },
        pr_probe_open(),
    ]);
    let (tools, number, calls) = hub_with_scripted_prs(fake).await;

    // Act
    let started = std::time::Instant::now();
    let text = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu", "wait_secs": 30 }),
    )
    .await
    .expect("pr_status отвечает");
    let elapsed = started.elapsed();

    // Assert
    assert!(text.contains("\"state\":\"open\""), "{text}");
    assert!(text.contains("\"wait_exhausted\":false"), "{text}");
    assert!(
        elapsed >= std::time::Duration::from_millis(900),
        "тул спал retry_after перед перепробой: {elapsed:?}"
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
}

#[tokio::test]
async fn pr_status_snapshot_pending_default_returns_without_wait_exhaustion() {
    // #2439 (тестер): wait_secs по умолчанию 0 — snapshot: Pending
    // возвращается сразу, одной пробой, без пометки исчерпания.
    // Arrange
    let fake = ScriptedPrs::new(vec![uwuwu_usecase::PrProbe {
        state: uwuwu_usecase::PrState::Pending,
        url: None,
        head_sha: None,
    }]);
    let (tools, number, calls) = hub_with_scripted_prs(fake).await;

    // Act
    let started = std::time::Instant::now();
    let text = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu" }),
    )
    .await
    .expect("pr_status отвечает");
    let elapsed = started.elapsed();

    // Assert
    assert!(text.contains("\"state\":\"pending\""), "{text}");
    assert!(
        text.contains("\"wait_exhausted\":false"),
        "snapshot без бюджета — не исчерпание: {text}"
    );
    assert!(
        elapsed < std::time::Duration::from_millis(900),
        "snapshot не спит: {elapsed:?}"
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[tokio::test]
async fn task_create_duplicate_title_names_row_and_analys_reject_closes_3089() {
    let (tools, _memory) = hub();
    let first = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "t: dup title 3089", "body": "Тело." }),
    )
    .await
    .expect("первая строка создана в Analys");
    let n = class_receipt_number(&first);
    // ADR-009: одноимённый create отказан явно, с номером существующей строки.
    let err = call(
        &tools,
        "task_create",
        json!({ "project": "uwuwu", "title": "t: dup title 3089", "body": "Тело." }),
    )
    .await
    .expect_err("одноимённый create отказан");
    assert!(err.contains("ADR-009"), "{err}");
    assert!(
        err.contains(&format!("#{n}")),
        "отказ называет номер строки: {err}"
    );
    assert!(err.contains("do not retry"), "{err}");
    let list = call(&tools, "task_list", json!({ "project": "uwuwu" }))
        .await
        .expect("list");
    assert_eq!(
        list.matches("t: dup title 3089").count(),
        1,
        "дубля нет: {list}"
    );
    // Слово владельца 27.12.2026: дубль из Analys закрывается not_planned
    // одним действием; молчаливое закрытие из Analys по-прежнему отказано.
    let err = call(
        &tools,
        "task_close",
        json!({ "number": n, "not_planned": false }),
    )
    .await
    .expect_err("молчаливый Done из Analys отказан");
    assert!(err.contains("#2608") && err.contains("#3089"), "{err}");
    call(
        &tools,
        "task_close",
        json!({ "number": n, "not_planned": true }),
    )
    .await
    .expect("not_planned закрывает из Analys");
}

#[tokio::test]
async fn task_body_losing_requirement_records_refuses_without_confirm_3112() {
    let (tools, _memory) = hub();
    let with_records =
        "## Постановка\n\n| ID | Рамка |\n| --- | --- |\n| US-1 | a |\n| UC-2 | b |\n\nТекст.";
    let n = class_receipt_number(
        &call(
            &tools,
            "task_create",
            json!({ "project": "uwuwu", "title": "t: records lost 3112", "body": with_records, "direct": true }),
        )
        .await
        .expect("create"),
    );
    let grown = format!(
        "## План\n\n{}\n\n## Итог\n\nМного текста.",
        "строка\n".repeat(200)
    );
    // Тело растёт: shrink-гард молчит, записи теряются — отказ по ID.
    let err = call(&tools, "task_body", json!({ "number": n, "body": grown }))
        .await
        .expect_err("потеря записей отказана");
    assert!(err.contains("#3112"), "{err}");
    assert!(
        err.contains("UC-2, US-1"),
        "потерянные ID перечислены: {err}"
    );
    let kept = call(
        &tools,
        "task_get",
        json!({ "number": n, "project": "uwuwu" }),
    )
    .await
    .expect("get");
    assert!(kept.contains("| UC-2 |"), "старое тело на месте: {kept}");
    // Записи перенесены в новое тело — правка проходит без confirm.
    call(
        &tools,
        "task_body",
        json!({ "number": n, "body": format!("{grown}\n\n{with_records}") }),
    )
    .await
    .expect("записи на месте — правка прошла");

    // Явная очистка полного тела (ревью раунд 2): записи в «Постановке» —
    // пустое тело отказано тем же гардом; с confirm — очищает.
    let err = call(&tools, "task_body", json!({ "number": n, "body": "" }))
        .await
        .expect_err("очистка тела с записями отказана");
    assert!(err.contains("#3112") && err.contains("UC-2, US-1"), "{err}");
    // Осознанное снятие — confirm: true.
    call(
        &tools,
        "task_body",
        json!({ "number": n, "body": grown, "confirm": true }),
    )
    .await
    .expect("confirm снимает гард");

    // Секционный путь: очистка «Постановки» с записями отказывает тем же гардом.
    let with_records = format!("## Постановка\n\n{with_records}\n\n## Итог\n\nOk.");
    call(
        &tools,
        "task_body",
        json!({ "number": n, "body": with_records, "confirm": true }),
    )
    .await
    .expect("тело с записями в «Постановке»");
    let card = call(
        &tools,
        "task_get",
        json!({ "number": n, "project": "uwuwu" }),
    )
    .await
    .expect("get");
    let hash = card
        .lines()
        .find_map(|l| l.strip_prefix("body_hash: "))
        .expect("fm несёт body_hash")
        .trim()
        .to_string();
    let err = call(
        &tools,
        "task_body_section",
        json!({ "number": n, "project": "uwuwu", "section": "## Постановка", "content": "", "base_hash": hash }),
    )
    .await
    .expect_err("очистка секции с записями отказана");
    assert!(err.contains("#3112") && err.contains("UC-2, US-1"), "{err}");
}
