//! Проводные пробы хранилища секретов (#1892): CRUD поверх диспетчера,
//! обязательность project, изоляция бакетов, отсутствие значения
//! в квитанциях и текстах ошибок.

use super::test_support::{
    blob_limits, blob_usecase, secrets_usecase, tool_hub, BlobHttpFake, ExportStubSessions,
    HttpBlobStore, StubCronState, StubWiki,
};
use super::tools::ToolHub;
use serde_json::{json, Value};
use std::sync::Arc;

const TRAP: &str = "ловушка-значение-1892";

fn hub() -> Arc<ToolHub> {
    let (tools, _mem) = tool_hub(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    tools
}

pub(crate) fn hub_with_secrets(secrets: Arc<uwuwu_usecase::SecretsUseCase>) -> Arc<ToolHub> {
    let base = hub();
    Arc::new(ToolHub {
        tasks: base.tasks.clone(),
        docs: base.docs.clone(),
        person: base.person.clone(),
        writer: base.writer.clone(),
        wiki: base.wiki.clone(),
        sessions: base.sessions.clone(),
        search: base.search.clone(),
        crons: base.crons.clone(),
        blobs: base.blobs.clone(),
        attachments: base.attachments.clone(),
        secrets,
        goals: base.goals.clone(),
        questions: base.questions.clone(),
        grep: base.grep.clone(),
        prs: base.prs.clone(),
        project_repos: base.project_repos.clone(),
    })
}

pub(crate) async fn call(tools: &ToolHub, name: &str, args: Value) -> Result<String, String> {
    let msg = json!({ "params": { "name": name, "arguments": args } });
    match tools.call(&msg).await {
        Ok(v) => Ok(v[0]["text"].as_str().unwrap_or_default().to_string()),
        Err(e) => Err(e),
    }
}

#[tokio::test]
async fn secret_crud_receipts_never_carry_value() {
    let tools = hub();
    let created = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token", "value": TRAP }),
    )
    .await
    .expect("создание проходит");
    assert_eq!(created, "secret created: secret:origa:api_token");
    assert!(!created.contains(TRAP));

    let overwritten = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token", "value": "второе-значение" }),
    )
    .await
    .expect("перезапись проходит");
    assert_eq!(overwritten, "secret overwritten: secret:origa:api_token");
    assert!(!overwritten.contains("второе-значение"));

    let got = call(
        &tools,
        "secret_get",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("чтение проходит");
    assert_eq!(got, "второе-значение");

    let list = call(&tools, "secret_list", json!({ "project": "origa" }))
        .await
        .expect("список проходит");
    assert_eq!(list, "api_token");
    assert!(!list.contains("второе-значение"));

    let deleted = call(
        &tools,
        "secret_delete",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("удаление проходит");
    assert_eq!(deleted, "secret deleted: secret:origa:api_token");

    let absent = call(
        &tools,
        "secret_delete",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("повторное удаление — честный квитанция отсутствия");
    assert_eq!(absent, "secret was absent: secret:origa:api_token");

    let missing = call(
        &tools,
        "secret_get",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("чтение отсутствующего ключа обязано отказать");
    assert_eq!(missing, "ключ не найден: secret:origa:api_token");
    assert!(!missing.contains("второе-значение"));
}

#[tokio::test]
async fn secret_project_is_required_no_default_bucket() {
    let tools = hub();
    let err = call(
        &tools,
        "secret_put",
        json!({ "key": "api_token", "value": TRAP }),
    )
    .await
    .expect_err("без project — отказ, не дефолт uwuwu");
    assert!(err.contains("project is required"), "{err}");
    assert!(!err.contains(TRAP));
    // Значение не уехало молча в дефолтный бакет uwuwu.
    let list = call(&tools, "secret_list", json!({ "project": "uwuwu" }))
        .await
        .expect("список uwuwu");
    assert_eq!(list, "no secrets in project uwuwu");
}

#[tokio::test]
async fn secret_unknown_project_and_bad_key_refuse_without_value() {
    let tools = hub();
    let err = call(
        &tools,
        "secret_put",
        json!({ "project": "no-such", "key": "api_token", "value": TRAP }),
    )
    .await
    .expect_err("неизвестный проект обязан отказать");
    assert!(err.contains("no-such"), "{err}");
    assert!(!err.contains(TRAP));

    let err = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "плохой ключ", "value": TRAP }),
    )
    .await
    .expect_err("плохой ключ обязан отказать");
    assert!(err.contains("bad key"), "{err}");
    assert!(!err.contains(TRAP));
}

#[tokio::test]
async fn secret_buckets_are_isolated_including_bucket_only_project() {
    let tools = hub();
    call(
        &tools,
        "secret_put",
        json!({ "project": "uwuwu", "key": "token", "value": "значение-uwuwu" }),
    )
    .await
    .unwrap();
    call(
        &tools,
        "secret_put",
        json!({ "project": "ckii", "key": "token", "value": "значение-ckii" }),
    )
    .await
    .unwrap();
    let a = call(
        &tools,
        "secret_get",
        json!({ "project": "uwuwu", "key": "token" }),
    )
    .await
    .unwrap();
    let b = call(
        &tools,
        "secret_get",
        json!({ "project": "ckii", "key": "token" }),
    )
    .await
    .unwrap();
    assert_eq!(a, "значение-uwuwu");
    assert_eq!(b, "значение-ckii");
}

/// Контур неутечки #1892 (§5): хендлер session_export реально применяет
/// редакцию — значение из кражи-экспорта замазано, остальной текст цел.
#[tokio::test]
async fn session_export_redacts_current_secret_values_on_wire_path() {
    let base = hub();
    let export_text = format!("лог агента: токен = {TRAP} и обычный текст");
    let tools = Arc::new(ToolHub {
        tasks: base.tasks.clone(),
        docs: base.docs.clone(),
        person: base.person.clone(),
        writer: base.writer.clone(),
        wiki: base.wiki.clone(),
        sessions: Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
            ExportStubSessions { text: export_text },
        ))),
        search: base.search.clone(),
        crons: base.crons.clone(),
        blobs: base.blobs.clone(),
        attachments: base.attachments.clone(),
        secrets: base.secrets.clone(),
        goals: base.goals.clone(),
        questions: base.questions.clone(),
        grep: base.grep.clone(),
        prs: base.prs.clone(),
        project_repos: base.project_repos.clone(),
    });
    call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token", "value": TRAP }),
    )
    .await
    .expect("значение в сторе");
    let exported = call(&tools, "session_export", json!({ "session": "ses_stub" }))
        .await
        .expect("экспорт проходит");
    assert!(!exported.contains(TRAP), "значение замазано: {exported}");
    assert!(
        exported.contains("<redacted>"),
        "метка редакции: {exported}"
    );
    assert!(exported.contains("обычный текст"), "текст цел: {exported}");
}

#[tokio::test]
async fn secret_unconfigured_usecase_refuses_loudly() {
    // Missing-бэкенд: секции [secrets] нет — юзкейс отказывает громко,
    // фолбэка на env/доки нет (контракт проводного слоя покрыт выше).
    let unconfigured = uwuwu_usecase::SecretsUseCase::missing(vec!["uwuwu".to_string()]);
    let err = unconfigured
        .get("uwuwu", &uwuwu_domain::SecretKey::parse("token").unwrap())
        .await
        .expect_err("missing обязан отказать");
    assert!(err.to_string().contains("not configured"), "{err}");
    assert!(unconfigured.values_snapshot().await.is_empty());
    let _ = secrets_usecase();
}

/// План §1: обязательность project распространяется на все четыре тула,
/// а не только на запись — чтение и удаление без project не должны
/// молча ходить в дефолтный бакет диспетчера.
#[tokio::test]
async fn secret_read_tools_require_project_no_default_bucket() {
    let tools = hub();
    call(
        &tools,
        "secret_put",
        json!({ "project": "uwuwu", "key": "token", "value": TRAP }),
    )
    .await
    .expect("значение в дефолтном проекте");

    for (name, args) in [
        ("secret_get", json!({ "key": "token" })),
        ("secret_delete", json!({ "key": "token" })),
        ("secret_list", json!({})),
        ("secret_get", json!({ "project": "", "key": "token" })),
        ("secret_get", json!({ "project": "  ", "key": "token" })),
        ("secret_list", json!({ "project": "" })),
    ] {
        let err = call(&tools, name, args)
            .await
            .expect_err("без project тул обязан отказать");
        assert!(err.contains("project is required"), "{name}: {err}");
        assert!(!err.contains(TRAP), "{name} утёк значение: {err}");
    }

    // Состояние не повреждено: секрет на месте, удаление без project его не снесло.
    let got = call(
        &tools,
        "secret_get",
        json!({ "project": "uwuwu", "key": "token" }),
    )
    .await
    .expect("чтение с явным проектом");
    assert_eq!(got, TRAP);
}

/// Пустое значение — отказ записи; отсутствующее (#2621) — это
/// reserve-режим, а без стадии загрузки он отказывает громко.
/// Ключ в бакете не появляется ни в одном случае.
#[tokio::test]
async fn secret_put_refuses_empty_value_and_missing_key_and_writes_nothing() {
    let tools = hub();
    for args in [
        json!({ "project": "origa", "key": "api_token", "value": "" }),
        json!({ "project": "origa", "value": TRAP }),
    ] {
        let err = call(&tools, "secret_put", args)
            .await
            .expect_err("неполная запись обязана отказать");
        assert!(!err.contains(TRAP), "ошибка записи утекла значение: {err}");
    }
    // Без value — reserve: фикстура без blob-стадии отказывает, не пишет.
    let err = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("reserve без стадии загрузки обязан отказать");
    assert!(err.contains("not configured"), "{err}");
    assert!(!err.contains(TRAP), "{err}");
    let list = call(&tools, "secret_list", json!({ "project": "origa" }))
        .await
        .expect("список после отказов");
    assert_eq!(list, "no secrets in project origa");
}

/// Битый файл стора: сервер жив, все четыре тула отказывают громко,
/// значение в отказ не попадает (плановый гард единственной копии §1).
#[tokio::test]
async fn secret_broken_backend_refuses_on_wire_without_value() {
    let broken = Arc::new(uwuwu_usecase::SecretsUseCase::broken(
        "redb open: не redb вовсе".to_string(),
        vec!["origa".to_string()],
    ));
    let tools = hub_with_secrets(broken);
    for (name, args) in [
        (
            "secret_put",
            json!({ "project": "origa", "key": "api_token", "value": TRAP }),
        ),
        (
            "secret_get",
            json!({ "project": "origa", "key": "api_token" }),
        ),
        (
            "secret_delete",
            json!({ "project": "origa", "key": "api_token" }),
        ),
        ("secret_list", json!({ "project": "origa" })),
    ] {
        let err = call(&tools, name, args)
            .await
            .expect_err("битый стор обязан отказать на проводе");
        assert!(err.contains("store unavailable"), "{name}: {err}");
        assert!(!err.contains(TRAP), "{name} утёк значение: {err}");
    }
}

/// #2593: MCP secret_put с description пишет мету, которую UI показывает
/// второй строкой списка; повторный put без description мету сохраняет.
#[tokio::test]
async fn secret_put_with_description_lands_in_entries() {
    let secrets = Arc::new(uwuwu_usecase::SecretsUseCase::ready(
        Arc::new(uwuwu_usecase::MemSecretStore::default()),
        vec!["origa".to_string()],
    ));
    let tools = hub_with_secrets(secrets.clone());
    call(
        &tools,
        "secret_put",
        json!({
            "project": "origa",
            "key": "api_token",
            "value": TRAP,
            "description": "Токен стенда"
        }),
    )
    .await
    .expect("put с описанием проходит");
    let entries = secrets.list_entries("origa").await.expect("список");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].key.as_str(), "api_token");
    assert_eq!(entries[0].description.as_deref(), Some("Токен стенда"));

    call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token", "value": "второе" }),
    )
    .await
    .expect("перезапись без описания проходит");
    let entries = secrets.list_entries("origa").await.expect("список");
    assert_eq!(
        entries[0].description.as_deref(),
        Some("Токен стенда"),
        "put без description не сносит мету"
    );
}

/// Файловый режим (#2621): хаб, у которого стадия загрузки секретов —
/// HTTP-фейк бакета; агентский PUT идёт по URL из квитанции резерва.
async fn file_mode_hub(
    limits: uwuwu_usecase::BlobLimits,
) -> (Arc<ToolHub>, super::test_support::BlobObjects) {
    let fake = BlobHttpFake::start().await;
    let objects = fake.objects.clone();
    let store = Arc::new(HttpBlobStore { fake });
    let secrets = Arc::new(uwuwu_usecase::SecretsUseCase::ready(
        Arc::new(uwuwu_usecase::MemSecretStore::default()),
        vec!["origa".to_string()],
    ));
    secrets.attach_blob_store(store.clone(), limits);
    (hub_with_secrets(secrets), objects)
}

pub(crate) fn parse_reserve(receipt: &str) -> (String, String, String) {
    let id = receipt
        .lines()
        .find_map(|l| l.strip_prefix("id: "))
        .expect("id резерва в квитанции")
        .to_string();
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
    (id, put_url, content_type)
}

pub(crate) async fn agent_put(put_url: &str, content_type: &str, bytes: &[u8]) {
    let status = reqwest::Client::new()
        .put(put_url)
        .header("content-type", content_type)
        .body(bytes.to_vec())
        .send()
        .await
        .expect("PUT by presigned URL")
        .status();
    assert_eq!(status, axum::http::StatusCode::OK, "заливка через пресайн");
}

/// #2621: полная цепочка без значения в контексте — reserve → PUT из
/// shell → confirm → get совпал байт-в-байт; временный объект удалён,
/// резерв одноразовый, квитанции значения не несут.
#[tokio::test]
async fn secret_file_mode_reserve_put_confirm_roundtrip() {
    let (tools, objects) = file_mode_hub(blob_limits()).await;
    let value = "файловый-секрет-2621\n";
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token", "description": "стенд" }),
    )
    .await
    .expect("reserve проходит");
    assert!(
        !receipt.contains(value),
        "квитанция резерва утекла значение"
    );
    let (id, put_url, content_type) = parse_reserve(&receipt);
    assert_eq!(content_type, "application/octet-stream", "{receipt}");

    // Confirm до заливки — громкий отказ, резерв не сгорает.
    let early = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("confirm без байтов обязан отказать");
    assert!(early.contains("no uploaded object"), "{early}");

    agent_put(&put_url, &content_type, value.as_bytes()).await;

    // До confirm секрет ещё не в бакете.
    let not_yet = call(
        &tools,
        "secret_get",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("до confirm значение не записано");
    assert!(not_yet.contains("не найден"), "{not_yet}");

    let done = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("confirm проходит");
    assert_eq!(
        done,
        format!(
            "secret created: secret:origa:api_token ({} bytes)",
            value.len()
        )
    );
    assert!(!done.contains(value), "квитанция confirm утекла значение");
    assert!(
        objects.lock().expect("lock").is_empty(),
        "временный объект обязан исчезнуть из бакета"
    );

    let got = call(
        &tools,
        "secret_get",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("чтение после confirm");
    assert_eq!(
        got, value,
        "байт-в-байт, включая завершающий перевод строки"
    );

    // Повторный confirm тем же резервом — громкий отказ без записи.
    let reuse = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("повторное использование резерва обязано отказать");
    assert!(reuse.contains("already"), "{reuse}");
    assert!(!reuse.contains(value), "{reuse}");
    let still = call(
        &tools,
        "secret_get",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("значение цело после отказа");
    assert_eq!(still, value);
}

/// #2621: истёкший резерв — громкий отказ без записи; временный
/// объект с байтами удалён при confirm после TTL.
#[tokio::test]
async fn secret_file_mode_expired_reserve_refused_without_write() {
    let mut limits = blob_limits();
    limits.presign_put_ttl_secs = 0;
    let (tools, objects) = file_mode_hub(limits).await;
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("reserve проходит");
    let (id, put_url, content_type) = parse_reserve(&receipt);
    agent_put(&put_url, &content_type, "просроченный-секрет".as_bytes()).await;
    let err = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("confirm истёкшего резерва обязан отказать");
    assert!(err.contains("expired"), "{err}");
    assert!(!err.contains("просроченный-секрет"), "{err}");
    assert!(
        objects.lock().expect("lock").is_empty(),
        "объект истёкшего резерва обязан исчезнуть из бакета"
    );
    let list = call(&tools, "secret_list", json!({ "project": "origa" }))
        .await
        .expect("список после отказа");
    assert_eq!(list, "no secrets in project origa");
}

/// #2621: несоответствие ключ/id резерва, пустой и не-UTF-8 объекты —
/// громкие отказы без записи; mismatch резерв не сжигает.
#[tokio::test]
async fn secret_file_mode_mismatch_empty_and_nonutf8_refused() {
    let (tools, objects) = file_mode_hub(blob_limits()).await;
    // Mismatch по ключу.
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("reserve");
    let (id, put_url, content_type) = parse_reserve(&receipt);
    agent_put(&put_url, &content_type, "значение-2621".as_bytes()).await;
    let err = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "other_key" }),
    )
    .await
    .expect_err("confirm чужим ключом обязан отказать");
    assert!(err.contains("was issued for"), "{err}");
    assert!(!err.contains("значение-2621"), "{err}");
    call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("верный confirm после mismatch проходит");

    // Несуществующий id.
    let err = call(
        &tools,
        "secret_confirm",
        json!({ "id": "no-such-id", "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("confirm неизвестного id обязан отказать");
    assert!(err.contains("not found"), "{err}");

    // Пустой объект.
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "empty_key" }),
    )
    .await
    .expect("reserve");
    let (id, put_url, content_type) = parse_reserve(&receipt);
    agent_put(&put_url, &content_type, b"").await;
    let err = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "empty_key" }),
    )
    .await
    .expect_err("confirm пустого объекта обязан отказать");
    assert!(err.contains("empty"), "{err}");

    // Не-UTF-8 объект.
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "bin_key" }),
    )
    .await
    .expect("reserve");
    let (id, put_url, content_type) = parse_reserve(&receipt);
    agent_put(&put_url, &content_type, &[0xff, 0xfe, 0x00]).await;
    let err = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "bin_key" }),
    )
    .await
    .expect_err("confirm не-UTF-8 объекта обязан отказать");
    assert!(err.contains("UTF-8"), "{err}");

    assert!(
        objects.lock().expect("lock").is_empty(),
        "все временные объекты обязаны исчезнуть"
    );
    let list = call(&tools, "secret_list", json!({ "project": "origa" }))
        .await
        .expect("список");
    assert_eq!(list, "api_token");
}

/// #2621: объект свыше капа `[blob] max_bytes` — отказ, объект
/// удалён, запись не состоялась.
#[tokio::test]
async fn secret_file_mode_oversize_refused_and_staged_deleted() {
    let mut limits = blob_limits();
    limits.max_bytes = 8;
    let (tools, objects) = file_mode_hub(limits).await;
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("reserve");
    let (id, put_url, content_type) = parse_reserve(&receipt);
    agent_put(&put_url, &content_type, b"123456789").await;
    let err = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("confirm объекта свыше капа обязан отказать");
    assert!(err.contains("over the 8 limit"), "{err}");
    assert!(
        objects.lock().expect("lock").is_empty(),
        "oversize-объект обязан исчезнуть из бакета"
    );
    let list = call(&tools, "secret_list", json!({ "project": "origa" }))
        .await
        .expect("список после отказа");
    assert_eq!(list, "no secrets in project origa");
}

/// Транзиентный отказ записи в носитель секретов (#2621, ревью раунд 2):
/// первый `put` падает, дальше делегирует памяти.
struct FlakyPutStore {
    inner: uwuwu_usecase::MemSecretStore,
    fail_first: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl uwuwu_usecase::SecretStore for FlakyPutStore {
    async fn put(
        &self,
        project: &str,
        key: &uwuwu_domain::SecretKey,
        value: &uwuwu_domain::SecretValue,
    ) -> uwuwu_usecase::UsecaseResult<bool> {
        if self
            .fail_first
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(uwuwu_usecase::UsecaseError::SecretIo(
                "transient put failure".into(),
            ));
        }
        self.inner.put(project, key, value).await
    }
    async fn get(
        &self,
        project: &str,
        key: &uwuwu_domain::SecretKey,
    ) -> uwuwu_usecase::UsecaseResult<Option<uwuwu_domain::SecretValue>> {
        self.inner.get(project, key).await
    }
    async fn delete(
        &self,
        project: &str,
        key: &uwuwu_domain::SecretKey,
    ) -> uwuwu_usecase::UsecaseResult<bool> {
        self.inner.delete(project, key).await
    }
    async fn list_keys(
        &self,
        project: &str,
    ) -> uwuwu_usecase::UsecaseResult<Vec<uwuwu_domain::SecretKey>> {
        self.inner.list_keys(project).await
    }
    async fn list_entries(
        &self,
        project: &str,
    ) -> uwuwu_usecase::UsecaseResult<Vec<uwuwu_domain::SecretEntry>> {
        self.inner.list_entries(project).await
    }
    async fn put_entry(
        &self,
        project: &str,
        key: &uwuwu_domain::SecretKey,
        value: Option<&uwuwu_domain::SecretValue>,
        description: Option<&str>,
    ) -> uwuwu_usecase::UsecaseResult<(bool, Option<String>)> {
        self.inner.put_entry(project, key, value, description).await
    }
    async fn values_snapshot(
        &self,
    ) -> uwuwu_usecase::UsecaseResult<Vec<uwuwu_domain::SecretValue>> {
        self.inner.values_snapshot().await
    }
}

/// Транзиентный отказ чтения стадии: первый `head` падает, дальше делегирует.
struct FlakyHeadStore {
    inner: HttpBlobStore,
    fail_first: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl uwuwu_usecase::BlobStore for FlakyHeadStore {
    async fn put(
        &self,
        key: &uwuwu_domain::BlobKey,
        content_type: &str,
        bytes: &[u8],
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.put(key, content_type, bytes).await
    }
    async fn get(&self, key: &uwuwu_domain::BlobKey) -> uwuwu_usecase::UsecaseResult<Vec<u8>> {
        self.inner.get(key).await
    }
    async fn head(&self, key: &uwuwu_domain::BlobKey) -> uwuwu_usecase::UsecaseResult<Option<u64>> {
        if self
            .fail_first
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(uwuwu_usecase::UsecaseError::Blob(
                "transient head failure".into(),
            ));
        }
        self.inner.head(key).await
    }
    async fn delete(&self, key: &uwuwu_domain::BlobKey) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.delete(key).await
    }
    fn presign_get_url(&self, key: &uwuwu_domain::BlobKey) -> String {
        self.inner.presign_get_url(key)
    }
    fn presign_put_url(&self, key: &uwuwu_domain::BlobKey, content_type: &str) -> String {
        self.inner.presign_put_url(key, content_type)
    }
}

/// #2621 ревью раунд 2 (Common): транзиентный отказ записи в redb после
/// claim не сиротит staged-объект и не сжигает резерв — повторный
/// confirm проходит, объект удалён после успешной записи.
#[tokio::test]
async fn secret_file_mode_transient_store_write_returns_reservation() {
    let fake = BlobHttpFake::start().await;
    let objects = fake.objects.clone();
    let store = Arc::new(HttpBlobStore { fake });
    let secrets = Arc::new(uwuwu_usecase::SecretsUseCase::ready(
        Arc::new(FlakyPutStore {
            inner: uwuwu_usecase::MemSecretStore::default(),
            fail_first: std::sync::atomic::AtomicBool::new(true),
        }),
        vec!["origa".to_string()],
    ));
    secrets.attach_blob_store(store, blob_limits());
    let tools = hub_with_secrets(secrets);
    let value = "транзиент-секрет-2621";
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("reserve");
    let (id, put_url, content_type) = parse_reserve(&receipt);
    agent_put(&put_url, &content_type, value.as_bytes()).await;

    let err = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("транзиентный отказ записи обязан отказать confirm");
    assert!(err.contains("transient put failure"), "{err}");
    assert_eq!(
        objects.lock().expect("lock").len(),
        1,
        "staged-объект обязан остаться под повторный confirm"
    );
    let not_yet = call(
        &tools,
        "secret_get",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("значение не записано при транзиентном отказе");
    assert!(not_yet.contains("не найден"), "{not_yet}");

    let done = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("повторный confirm после транзиентного отказа проходит");
    assert!(
        done.contains("secret created: secret:origa:api_token"),
        "{done}"
    );
    assert!(
        objects.lock().expect("lock").is_empty(),
        "staged-объект удалён после успеха"
    );
}

/// #2621 ревью раунд 2 (Common): транзиентный отказ head стадии после
/// claim не сиротит объект и не сжигает резерв.
#[tokio::test]
async fn secret_file_mode_transient_head_returns_reservation() {
    let fake = BlobHttpFake::start().await;
    let objects = fake.objects.clone();
    let store = Arc::new(FlakyHeadStore {
        inner: HttpBlobStore { fake },
        fail_first: std::sync::atomic::AtomicBool::new(true),
    });
    let secrets = Arc::new(uwuwu_usecase::SecretsUseCase::ready(
        Arc::new(uwuwu_usecase::MemSecretStore::default()),
        vec!["origa".to_string()],
    ));
    secrets.attach_blob_store(store, blob_limits());
    let tools = hub_with_secrets(secrets);
    let value = "head-секрет-2621";
    let receipt = call(
        &tools,
        "secret_put",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("reserve");
    let (id, put_url, content_type) = parse_reserve(&receipt);
    agent_put(&put_url, &content_type, value.as_bytes()).await;

    let err = call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect_err("транзиентный отказ head обязан отказать confirm");
    assert!(err.contains("transient head failure"), "{err}");
    assert_eq!(
        objects.lock().expect("lock").len(),
        1,
        "staged-объект обязан остаться под повторный confirm"
    );

    call(
        &tools,
        "secret_confirm",
        json!({ "id": id, "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("повторный confirm после транзиентного head проходит");
    assert!(
        objects.lock().expect("lock").is_empty(),
        "staged-объект удалён после успеха"
    );
    let got = call(
        &tools,
        "secret_get",
        json!({ "project": "origa", "key": "api_token" }),
    )
    .await
    .expect("чтение после confirm");
    assert_eq!(got, value);
}
