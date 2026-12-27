//! Пины промптов ролей (uwuwu#3250): зеркала байт-в-байт равны
//! `agents/<role>.md`, перечень зеркал равен перечню источников.

use super::{role_prompt, ROLES};
use std::sync::Arc;

fn repo_root() -> &'static str {
    env!("CARGO_MANIFEST_DIR")
        .strip_suffix("/server/crates/server")
        .unwrap()
}

/// Каждое зеркало байт-в-байт равно своему `agents/<role>.md` — дрейф
/// краснит CI на правку методички без правки зеркала.
#[test]
fn mirrors_are_byte_equal_to_agents_sources() {
    for role in ROLES {
        let mirror = role_prompt(role).unwrap_or_else(|e| panic!("{role}: {e}"));
        let source = std::fs::read_to_string(format!("{}/agents/{role}.md", repo_root()))
            .unwrap_or_else(|e| panic!("{role}: {e}"));
        assert_eq!(
            mirror, source,
            "зеркало roles/{role}.md разошлось с agents/{role}.md"
        );
    }
}

/// Список ролей — это список файлов `agents/*.md`: новая методичка без
/// зеркала и тул-арма краснит пин.
#[test]
fn roles_list_equals_agents_dir() {
    let dir = format!("{}/agents", repo_root());
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .expect("agents/")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".md"))
        .map(|n| n.trim_end_matches(".md").to_string())
        .collect();
    files.sort();
    assert_eq!(files, ROLES);
}

/// Известная роль — текст дословно; неизвестная и пустая — отказ со списком.
#[test]
fn known_role_returns_text_unknown_role_refuses_with_list() {
    let analyst = role_prompt("analyst").expect("analyst");
    assert!(
        analyst.contains("Analys"),
        "методичка аналитика: {analyst:.0}"
    );
    assert!(analyst.len() > 1000);
    for bad in ["no-such-role", ""] {
        let err = role_prompt(bad).expect_err("отказ");
        assert!(
            err.starts_with(&format!("unknown role «{bad}»; available: analyst, ")),
            "{err}"
        );
    }
}

/// По проводу MCP: тул `role_prompt` отдаёт текст роли дословно, отказ —
/// строкой ошибки с перечнем ролей.
#[tokio::test]
async fn wire_returns_role_text_and_refusal() {
    use crate::api::test_support::{blob_usecase, hub_call, tool_hub, StubCronState, StubWiki};
    let (tools, _guard) = tool_hub(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let text = hub_call(
        &tools,
        "role_prompt",
        serde_json::json!({ "role": "analyst" }),
    )
    .await
    .expect("analyst");
    assert_eq!(text, role_prompt("analyst").unwrap());
    let err = hub_call(&tools, "role_prompt", serde_json::json!({ "role": "?" }))
        .await
        .expect_err("отказ");
    assert!(
        err.starts_with("unknown role «?»; available: analyst"),
        "{err}"
    );
}
