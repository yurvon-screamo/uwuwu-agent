//! uwuwu#3145: гейт формы записи на тулах docs_append/docs_write/docs_edit.

use super::test_support::{blob_usecase, tool_hub, StubCronState};
use super::tools::ToolHub;
use serde_json::{json, Value};
use std::sync::Arc;

fn hub() -> Arc<ToolHub> {
    let (tools, _memory) = tool_hub(
        Arc::new(crate::mockhub::MemoryHub::from_env()),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    tools
}

async fn call(tools: &ToolHub, name: &str, args: Value) -> Result<String, String> {
    let mut args = args;
    if name == "docs_write" {
        if let Some(obj) = args.as_object_mut() {
            obj.entry("base_hash".to_string())
                .or_insert_with(|| Value::String(String::new()));
        }
    }
    let msg = json!({ "params": { "name": name, "arguments": args } });
    match tools.call(&msg).await {
        Ok(v) => Ok(v[0]["text"].as_str().unwrap_or_default().to_string()),
        Err(e) => Err(e),
    }
}

const HIT: &str = "- Слово владельца (дословно, комментарий 10664 задачи #3007): «сделай»\n";
const CARD_RECORD: &str = "- Слово владельца (по записи: uwuwu#3007, коммент 10664): «сделай»\n";
const DUMP: &str = "- Слово (дословно, дамп ses_x, 2026-12-27T15:14Z): «сделай»\n";
const ABOUT_RULE: &str = "Правило: «дословно» не ставится рядом с «по записи».\n";

#[tokio::test]
async fn verbatim_gate_refuses_marker_near_comment_source_on_all_three_tools() {
    let tools = hub();
    let slug = "Projects/uwuwu/Verbatim gate 3003";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "# T\n\nисход\n" }),
    )
    .await
    .expect("seed");
    for (name, args) in [
        ("docs_append", json!({ "slug": slug, "line": HIT })),
        (
            "docs_write",
            json!({ "slug": slug, "content": format!("# T\n\n{HIT}") }),
        ),
        (
            "docs_edit",
            json!({ "slug": slug, "old": "исход", "new": HIT.trim_end() }),
        ),
    ] {
        let err = call(&tools, name, args).await.expect_err(name);
        assert!(
            err.starts_with("refused: verbatim-form — «дословно» next to a comment source"),
            "{name}: {err}"
        );
        assert!(
            err.contains("confirm_verbatim: true") && err.contains("nothing was written"),
            "{name}: {err}"
        );
    }
    let md = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert!(
        md.contains("исход") && !md.contains("дословно"),
        "носитель чист: {md}"
    );
}

#[tokio::test]
async fn verbatim_gate_passes_records_dumps_code_and_confirmed_text() {
    let tools = hub();
    let slug = "Projects/uwuwu/Verbatim pass 3003";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "# T\n\nисход\n" }),
    )
    .await
    .expect("seed");
    for line in [
        CARD_RECORD,
        DUMP,
        "    дословно (коммент) — код\n",
        "пример `дословно (коммент)` в спане\n",
    ] {
        let out = call(&tools, "docs_append", json!({ "slug": slug, "line": line }))
            .await
            .unwrap_or_else(|e| panic!("{line:?}: {e}"));
        assert!(!out.contains("verbatim-form"), "{out}");
    }
    let confirmed = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": ABOUT_RULE, "confirm_verbatim": true }),
    )
    .await
    .expect("text about the rule passes with confirmation");
    assert!(
        confirmed.contains("; verbatim-form hits confirmed"),
        "{confirmed}"
    );
    let edited = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "исход", "new": ABOUT_RULE.trim_end(), "confirm_verbatim": true }),
    )
    .await
    .expect("edit about the rule");
    assert!(edited.contains("verbatim-form hits confirmed"), "{edited}");
    let unconfirmed_edit = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "# T", "new": "# T\n\nдословно, комментарий 1" }),
    )
    .await;
    assert!(
        unconfirmed_edit.is_err(),
        "подтверждение одного вызова не переносится на другой"
    );
}
