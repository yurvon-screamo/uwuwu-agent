//! Контракт адресации строки при коллизии номеров (#1812): две строки с
//! одним номером — хаб-эпик и issue репозитория проекта. Номер адресует
//! issue только в хаб-репозитории; чужая строка отклоняет number-вызовы.

use super::mcp::McpState;
use super::test_support::{blob_usecase, call_tool_wire, StubCronState, StubWiki};
use super::tools::{tool_descriptors, ToolHub, NUMBER_ADDRESSED_TOOLS};
use crate::mockhub::MemoryHub;
use axum::http::StatusCode;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_domain::Status;
use uwuwu_usecase::{RowRef, TaskBoardRepo};

const HUB_REPO: &str = "acme/hub";
const FOREIGN_REPO: &str = "yurvon-screamo/demo-project";
const DEMO_PROJECT_BOARD: &str = "Задачи demo-project";
const FOREIGN_TITLE: &str = "Удалить АДР и прочие артефакты, дублирующие роль увуву вики";

struct Fixture {
    app: axum::Router,
    tools: Arc<ToolHub>,
    memory: Arc<MemoryHub>,
    token: String,
    _oauth_dir: crate::api::oauth::support::TmpDir,
}

fn row(number: u64, title: &str, status: Status, item_id: &str, repo: &str) -> RowRef {
    RowRef {
        item_id: item_id.to_string(),
        number,
        title: title.to_string(),
        status,
        repo: repo.to_string(),
    }
}

async fn build_tools(memory: Arc<MemoryHub>) -> Fixture {
    // Две доски стенда — общей фабрикой test_support: тёзки инстанса стоят
    // на доске проекта, дефолтная для номера пуста.
    let boards = vec![
        ("uwuwu".to_string(), "Задачи uwuwu".to_string()),
        (
            "demo-project".to_string(),
            "Задачи demo-project".to_string(),
        ),
    ];
    let (tools, _aux) = super::test_support::tool_hub_on_boards(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
        memory.clone(),
        memory.clone(),
        boards,
    );
    let (gate, token, dir) = super::test_support::oauth_gate_and_token().await;
    let app = crate::api::mcp_router(Arc::new(McpState {
        tools: tools.clone(),
        oauth: Some(gate),
    }));
    Fixture {
        app,
        tools,
        memory,
        token,
        _oauth_dir: dir,
    }
}

/// Топология инстанса: обе строки 1028 стоят на доске проекта, дефолтная
/// доска для номера пуста. Вызов без `project` обязан отклоняться так же,
/// как вызов с ним.
async fn fixture_instance_topology() -> Fixture {
    let memory = Arc::new(MemoryHub::with_seed_on_board(
        DEMO_PROJECT_BOARD,
        1028,
        Status::Wait,
    ));
    memory.inject_row_identity_on_board(
        row(
            1028,
            "мок-цикл конвейера",
            Status::Wait,
            "PVTI_hub",
            HUB_REPO,
        ),
        Some(DEMO_PROJECT_BOARD),
    );
    memory.inject_collision_row_on_board(
        1028,
        FOREIGN_TITLE,
        Status::ReviewResult,
        Some(DEMO_PROJECT_BOARD),
    );
    memory.inject_row_identity_on_board(
        row(
            1028,
            FOREIGN_TITLE,
            Status::ReviewResult,
            "PVTI_repo",
            FOREIGN_REPO,
        ),
        Some(DEMO_PROJECT_BOARD),
    );
    build_tools(memory).await
}

/// Одиночная строка чужого репозитория на доске проекта.
async fn fixture_single_foreign() -> Fixture {
    let memory = Arc::new(MemoryHub::with_seed_on_board(
        DEMO_PROJECT_BOARD,
        1029,
        Status::Wait,
    ));
    memory.inject_row_identity_on_board(
        row(
            1029,
            "мок-цикл конвейера",
            Status::Wait,
            "PVTI_repo",
            FOREIGN_REPO,
        ),
        Some(DEMO_PROJECT_BOARD),
    );
    build_tools(memory).await
}

async fn fixture() -> Fixture {
    fixture_instance_topology().await
}

async fn call(f: &Fixture, name: &str, args: Value) -> (StatusCode, Value) {
    call_tool_wire(&f.app, name, args, &f.token).await
}

fn text(response: &Value) -> String {
    response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn refused(response: &Value, name: &str) -> String {
    assert_eq!(
        response["result"]["isError"],
        json!(true),
        "{name}: {response}"
    );
    let err = text(response);
    assert!(err.to_lowercase().contains("ambiguous"), "{name}: {err}");
    err
}

#[tokio::test]
async fn task_get_refuses_a_number_shared_by_two_rows_and_names_both() {
    let f = fixture().await;
    let (status, response) = call(
        &f,
        "task_get",
        json!({ "number": 1028, "project": "demo-project" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let err = refused(&response, "task_get");
    assert!(err.contains("1028"), "{err}");
    assert!(err.contains("PVTI_hub"), "{err}");
    assert!(err.contains("PVTI_repo"), "{err}");
    assert!(err.contains(FOREIGN_REPO), "{err}");
    assert!(err.contains(FOREIGN_TITLE), "{err}");
}

#[tokio::test]
async fn calls_without_project_are_refused_by_any_board_scan() {
    // Топология инстанса: тёзки на доске проекта, дефолтная пуста.
    // Гард сканирует все доски — иначе пять мутаций молча уходили бы в
    // хаб-эпик.
    let f = fixture_instance_topology().await;
    for (name, args) in [
        ("task_get", json!({ "number": 1028 })),
        (
            "task_edit",
            json!({ "number": 1028, "status": "In Progress" }),
        ),
        ("task_comment", json!({ "number": 1028, "text": "вердикт" })),
        (
            "task_claim",
            json!({ "number": 1028, "session": "ses_test0123456789" }),
        ),
        ("task_close", json!({ "number": 1028 })),
    ] {
        let (status, response) = call(&f, name, args).await;
        assert_eq!(status, StatusCode::OK, "{name}: {response}");
        let err = refused(&response, name);
        assert!(err.contains(FOREIGN_REPO), "{name}: {err}");
    }
}

#[tokio::test]
async fn explicit_project_on_a_board_without_the_row_is_refused_too() {
    // Отказ не зависит от значения `project`: явный проект на доске без
    // строки (дефолт "uwuwu" в топологии инстанса) гард не отключает.
    let f = fixture_instance_topology().await;
    for (name, args) in [
        ("task_get", json!({ "number": 1028, "project": "uwuwu" })),
        (
            "task_edit",
            json!({ "number": 1028, "status": "In Progress", "project": "uwuwu" }),
        ),
        (
            "task_comment",
            json!({ "number": 1028, "text": "вердикт", "project": "uwuwu" }),
        ),
        (
            "task_claim",
            json!({ "number": 1028, "session": "ses_test0123456789", "project": "uwuwu" }),
        ),
        ("task_close", json!({ "number": 1028, "project": "uwuwu" })),
    ] {
        let (status, response) = call(&f, name, args).await;
        assert_eq!(status, StatusCode::OK, "{name}: {response}");
        let err = refused(&response, name);
        assert!(err.contains(FOREIGN_REPO), "{name}: {err}");
    }
}

#[tokio::test]
async fn a_single_row_of_a_foreign_repo_is_refused_too() {
    let f = fixture_single_foreign().await;
    let (status, response) = call(
        &f,
        "task_get",
        json!({ "number": 1029, "project": "demo-project" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let err = refused(&response, "task_get");
    assert!(err.contains(FOREIGN_REPO), "{err}");
    assert!(err.contains(HUB_REPO), "{err}");
}

#[tokio::test]
async fn every_number_addressed_tool_refuses_without_touching_either_row() {
    let f = fixture().await;
    let before = f.memory.read_issue("", 1028).await.expect("before");
    let before_body = before.body.clone();
    for (name, args) in [
        (
            "task_edit",
            json!({ "number": 1028, "status": "In Progress", "project": "demo-project" }),
        ),
        (
            "task_comment",
            json!({ "number": 1028, "text": "вердикт", "project": "demo-project" }),
        ),
        (
            "task_body",
            json!({ "number": 1028, "body": "## Итог\n\nтест", "project": "demo-project" }),
        ),
        (
            "task_body_section",
            json!({ "number": 1028, "section": "## Итог", "content": "тест", "base_hash": "x", "project": "demo-project" }),
        ),
        (
            "task_claim",
            json!({ "number": 1028, "session": "ses_test0123456789" }),
        ),
        ("task_close", json!({ "number": 1028 })),
    ] {
        let (status, response) = call(&f, name, args).await;
        assert_eq!(status, StatusCode::OK, "{name}: {response}");
        refused(&response, name);
    }

    // «Не трогает» закреплено на носителе: статус, тело и лента комментов
    // сид-строки остались прежними после всех шести вызовов с отказом.
    let after = f.memory.read_issue("", 1028).await.expect("after");
    assert_eq!(after.task.status(), Status::Wait);
    assert_eq!(after.body, before_body);
    assert!(after.comments.is_empty(), "{:?}", after.comments);
}

#[tokio::test]
async fn unique_number_still_addresses_the_row_as_before() {
    let f = fixture().await;
    let created = f
        .tools
        .call(&json!({
            "params": {
                "name": "task_create",
                "arguments": { "title": "unique row", "body": "## Постановка\n\nтест" }
            }
        }))
        .await
        .expect("create");
    let created = created[0]["text"].as_str().expect("receipt");
    let number = created
        .split('#')
        .nth(1)
        .and_then(|tail| tail.split_whitespace().next())
        .and_then(|raw| raw.parse::<u64>().ok())
        .expect("number");
    let (status, response) = call(&f, "task_get", json!({ "number": number })).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["result"]["isError"], json!(false), "{response}");
}

#[test]
fn number_addressed_tool_list_covers_the_whole_catalog() {
    // Новый тул с number в схеме не должен молча миновать гард (#1812).
    let mut from_catalog: Vec<String> = tool_descriptors()
        .as_array()
        .expect("catalog array")
        .iter()
        .filter_map(|tool| {
            let name = tool["name"].as_str().expect("tool name");
            let has_number = tool["inputSchema"]["properties"].get("number").is_some();
            if NUMBER_ADDRESSED_TOOLS.contains(&name) {
                assert!(has_number, "{name}: в списке гарда, но без number в схеме");
            }
            (has_number && name != "blob_put").then(|| name.to_string())
        })
        .collect();
    from_catalog.sort();
    let mut guarded: Vec<String> = NUMBER_ADDRESSED_TOOLS
        .iter()
        .map(|s| s.to_string())
        .collect();
    guarded.sort();
    assert_eq!(from_catalog, guarded);
}

#[test]
fn task_get_descriptor_states_number_is_unique_only_within_one_issue_space() {
    let list = tool_descriptors();
    let description = list
        .as_array()
        .and_then(|items| items.iter().find(|t| t["name"] == "task_get"))
        .and_then(|t| t["description"].as_str())
        .unwrap_or_default();
    assert!(
        description.contains("A number addresses an issue only in the hub repo"),
        "{description}"
    );
}
