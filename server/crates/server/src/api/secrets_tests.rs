//! Проводные пробы хранилища секретов (#1892): CRUD поверх диспетчера,
//! обязательность project, изоляция бакетов, отсутствие значения
//! в квитанциях и текстах ошибок.

use super::test_support::{
    blob_usecase, secrets_usecase, tool_hub, ExportStubSessions, StubCronState, StubWiki,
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

fn hub_with_secrets(secrets: Arc<uwuwu_usecase::SecretsUseCase>) -> Arc<ToolHub> {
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

async fn call(tools: &ToolHub, name: &str, args: Value) -> Result<String, String> {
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

/// Пустое или отсутствующее значение — отказ записи, ключ в бакете не появляется.
#[tokio::test]
async fn secret_put_refuses_missing_or_empty_value_and_writes_nothing() {
    let tools = hub();
    for args in [
        json!({ "project": "origa", "key": "api_token" }),
        json!({ "project": "origa", "key": "api_token", "value": "" }),
        json!({ "project": "origa", "value": TRAP }),
    ] {
        let err = call(&tools, "secret_put", args)
            .await
            .expect_err("неполная запись обязана отказать");
        assert!(!err.contains(TRAP), "ошибка записи утекла значение: {err}");
    }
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
