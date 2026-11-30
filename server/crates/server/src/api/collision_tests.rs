//! Контракт адресации строки при коллизии номеров (#1812): две строки с
//! одним номером — хаб-эпик и issue репозитория проекта. Номер не уникален
//! между issue-пространствами, и даже одиночная строка чужого
//! репозитория не адресуема по номеру в MCP (ревью раунда 1).

use super::mcp::McpState;
use super::test_support::{blob_usecase, call_tool_wire, StubCronState, StubWiki};
use super::tools::{tool_descriptors, ToolHub, NUMBER_ADDRESSED_TOOLS};
use crate::mockhub::MemoryHub;
use axum::http::StatusCode;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_domain::Status;
use uwuwu_usecase::{RowRef, TaskBoardRepo};

const BEARER: &str = "collision-probe";
const HUB_REPO: &str = "acme/hub";
const FOREIGN_REPO: &str = "yurvon-screamo/origa";
const FOREIGN_TITLE: &str = "Удалить АДР и прочие артефакты, дублирующие роль увуву вики";

struct Fixture {
    app: axum::Router,
    tools: Arc<ToolHub>,
    memory: Arc<MemoryHub>,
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

fn build(number: u64, with_twin: bool, row_repo: &str) -> Fixture {
    let memory = Arc::new(MemoryHub::with_seed(Some((number, Status::Wait))));
    if with_twin || row_repo == HUB_REPO {
        memory.inject_row_identity(row(
            number,
            "мок-цикл конвейера",
            Status::Wait,
            "PVTI_hub",
            HUB_REPO,
        ));
    }
    if with_twin {
        memory.inject_collision_row(number, FOREIGN_TITLE, Status::ReviewResult);
        memory.inject_row_identity(row(
            number,
            FOREIGN_TITLE,
            Status::ReviewResult,
            "PVTI_repo",
            row_repo,
        ));
    } else {
        // Одна строка, но репозиторий issue — не хаб: гард обязан ловить
        // это даже без тёзки (High-1 ревью раунда 1).
        memory.inject_row_identity(row(
            number,
            "мок-цикл конвейера",
            Status::Wait,
            "PVTI_repo",
            row_repo,
        ));
    }
    let (tools, _aux) = super::test_support::tool_hub_on_board(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
        memory.clone(),
        memory.clone(),
    );
    let app = crate::api::mcp_router(Arc::new(McpState {
        bearer: Arc::new(BEARER.to_string()),
        tools: tools.clone(),
    }));
    Fixture { app, tools, memory }
}

fn fixture(number: u64) -> Fixture {
    build(number, true, FOREIGN_REPO)
}

async fn call(f: &Fixture, name: &str, args: Value) -> (StatusCode, Value) {
    call_tool_wire(&f.app, name, args, BEARER).await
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
    let f = fixture(1028);
    let (status, response) = call(&f, "task_get", json!({ "number": 1028 })).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let err = refused(&response, "task_get");
    assert!(err.contains("1028"), "{err}");
    assert!(err.contains("PVTI_hub"), "{err}");
    assert!(err.contains("PVTI_repo"), "{err}");
    assert!(err.contains(FOREIGN_REPO), "{err}");
    assert!(err.contains(FOREIGN_TITLE), "{err}");
}

#[tokio::test]
async fn a_single_row_of_a_foreign_repo_is_refused_too() {
    // High-1: условие опасности — носитель строки, а не число тёзок.
    let f = build(1029, false, FOREIGN_REPO);
    let (status, response) = call(&f, "task_get", json!({ "number": 1029 })).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let err = refused(&response, "task_get");
    assert!(err.contains(FOREIGN_REPO), "{err}");
    assert!(err.contains(HUB_REPO), "{err}");
}

#[tokio::test]
async fn every_number_addressed_tool_refuses_without_touching_either_row() {
    let f = fixture(1028);
    let before = f.memory.read_issue("", 1028).await.expect("before");
    let before_body = before.body.clone();
    for (name, args) in [
        (
            "task_edit",
            json!({ "number": 1028, "status": "In Progress" }),
        ),
        ("task_comment", json!({ "number": 1028, "text": "вердикт" })),
        (
            "task_body",
            json!({ "number": 1028, "body": "## Итог\n\nтест" }),
        ),
        (
            "task_body_section",
            json!({ "number": 1028, "section": "## Итог", "content": "тест", "base_hash": "x" }),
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
    let f = fixture(1028);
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
        description.contains("A number is unique only within one issue space"),
        "{description}"
    );
}
