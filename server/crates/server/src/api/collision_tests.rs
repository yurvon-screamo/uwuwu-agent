//! Контракт адресации строки при коллизии номеров (#1812): две строки с
//! одним номером — хаб-эпик и issue репозитория проекта. Номер не уникален
//! между issue-пространствами, поэтому number-only мутация обязана
//! отказаться громко, а не попасть в чужую строку.

use super::mcp::McpState;
use super::test_support::{blob_usecase, call_tool_wire, StubCronState, StubWiki};
use super::tools::tool_descriptors;
use axum::http::StatusCode;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_domain::Status;
use uwuwu_usecase::TaskView;

const BEARER: &str = "collision-probe";

struct Fixture {
    app: axum::Router,
    tools: Arc<crate::api::tools::ToolHub>,
}

fn fixture(number: u64) -> Fixture {
    let memory = Arc::new(MemoryHub::with_seed(Some((number, Status::Wait))));
    memory.inject_collision_row(
        number,
        "Удалить АДР и прочие артефакты, дублирующие роль увуву вики",
        Status::ReviewResult,
    );
    let (tools, _aux) = super::test_support::tool_hub_on_board(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
        memory.clone(),
        memory,
    );
    let app = crate::api::mcp_router(Arc::new(McpState {
        bearer: Arc::new(BEARER.to_string()),
        tools: tools.clone(),
    }));
    Fixture { app, tools }
}

use crate::mockhub::MemoryHub;

async fn call(f: &Fixture, name: &str, args: Value) -> (StatusCode, Value) {
    call_tool_wire(&f.app, name, args, BEARER).await
}

fn text(response: &Value) -> String {
    response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn task_get_refuses_a_number_shared_by_two_rows_and_names_both() {
    let f = fixture(1028);
    let (status, response) = call(&f, "task_get", json!({ "number": 1028 })).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["result"]["isError"], json!(true), "{response}");
    let err = text(&response);
    assert!(err.to_lowercase().contains("ambiguous"), "{err}");
    assert!(err.contains("1028"), "{err}");
}

#[tokio::test]
async fn edit_comment_and_body_do_not_touch_either_row_on_collision() {
    let f = fixture(1028);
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
    ] {
        let (status, response) = call(&f, name, args).await;
        assert_eq!(status, StatusCode::OK, "{name}: {response}");
        assert_eq!(
            response["result"]["isError"],
            json!(true),
            "{name}: {response}"
        );
        let err = text(&response);
        assert!(err.to_lowercase().contains("ambiguous"), "{name}: {err}");
    }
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
fn task_get_descriptor_states_number_is_unique_only_within_one_issue_space() {
    let list = tool_descriptors();
    let description = list
        .as_array()
        .and_then(|items| items.iter().find(|t| t["name"] == "task_get"))
        .and_then(|t| t["description"].as_str())
        .unwrap_or_default();
    assert!(
        description.contains("ambiguous") || description.contains("collision"),
        "{description}"
    );
}

#[allow(dead_code)]
fn task_view_is_built_from_port(board: Arc<dyn uwuwu_usecase::TaskBoardRepo>) -> TaskView {
    TaskView::new(board, vec![("uwuwu".into(), "Задачи uwuwu".into())])
}
