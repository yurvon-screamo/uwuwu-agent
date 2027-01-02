//! uwuwu#3003: тул `docs_export_fences` пишет фенсы дока байт-в-байт.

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

/// Каталог прогона под /tmp/opencode: две компоненты, уникален по pid.
fn scratch_dir(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir()
        .join("opencode")
        .join(format!("uwuwu-3003-{}-{}", std::process::id(), tag))
}

const C4_DOC: &str = "# Модель\n\n```c4\nspecification {\n  element a\n}\n```\n\ntекст\n\n```c4\nmodel {\n}\n```\n\n```toml\nx = 1\n```\n";

#[tokio::test]
async fn export_fences_writes_bodies_byte_for_byte() {
    let tools = hub();
    let slug = "Projects/uwuwu/Fences fixture 3003";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": C4_DOC }),
    )
    .await
    .expect("seed");
    let dir = scratch_dir("ok");
    let out = call(
        &tools,
        "docs_export_fences",
        json!({ "slug": slug, "lang": "C4", "dir": dir.to_str().unwrap() }),
    )
    .await
    .expect("export");
    assert!(
        out.starts_with("exported 2 fence(s) of «Projects/uwuwu/Fences fixture 3003»"),
        "{out}"
    );
    assert!(out.contains(&format!("to {}", dir.display())), "{out}");
    assert!(
        out.contains("specification.c4 30 ") && out.contains("model.c4 10 "),
        "{out}"
    );
    let spec = std::fs::read_to_string(dir.join("specification.c4")).expect("spec file");
    let model = std::fs::read_to_string(dir.join("model.c4")).expect("model file");
    // тела — байт-в-байт срез того, что вернул docs_read, между фенсами
    let md = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(spec, "specification {\n  element a\n}\n");
    assert_eq!(model, "model {\n}\n");
    assert!(
        md.contains(&spec) && md.contains(&model),
        "срез — часть дока"
    );
    assert!(!dir.join("x.toml").exists(), "чужой язык не выгружается");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn export_fences_midway_refusal_names_files_left_on_disk() {
    let tools = hub();
    let slug = "Projects/uwuwu/Fences fixture 3003";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": C4_DOC }),
    )
    .await
    .expect("seed");
    let dir = scratch_dir("mid");
    std::fs::create_dir_all(dir.join("model.c4")).expect("каталог на месте второго файла");
    let err = call(
        &tools,
        "docs_export_fences",
        json!({ "slug": slug, "lang": "c4", "dir": dir.to_str().unwrap() }),
    )
    .await
    .expect_err("второй файл — каталог");
    assert!(err.contains("target is a directory"), "{err}");
    assert!(
        err.contains("files already written and left on disk: specification.c4"),
        "{err}"
    );
    assert!(dir.join("specification.c4").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn export_fences_zero_fences_and_refusals_write_nothing() {
    let tools = hub();
    let slug = "Projects/uwuwu/Fences empty 3003";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "# T\n\nнет фенсов\n" }),
    )
    .await
    .expect("seed");
    let dir = scratch_dir("zero");
    let out = call(
        &tools,
        "docs_export_fences",
        json!({ "slug": slug, "lang": "c4", "dir": dir.to_str().unwrap() }),
    )
    .await
    .expect("zero is not a refusal");
    assert!(out.starts_with("exported 0 fence(s)"), "{out}");
    assert!(!dir.exists(), "ноль фенсов — каталог не создаётся");

    let rel = call(
        &tools,
        "docs_export_fences",
        json!({ "slug": slug, "lang": "c4", "dir": "relative/dir" }),
    )
    .await
    .expect_err("relative dir");
    assert!(
        rel.starts_with("refused: dir — «relative/dir» must be an absolute path"),
        "{rel}"
    );
    let root = call(
        &tools,
        "docs_export_fences",
        json!({ "slug": slug, "lang": "c4", "dir": "/" }),
    )
    .await
    .expect_err("root dir");
    assert!(
        rel.contains("nothing was written") && root.starts_with("refused: dir"),
        "{root}"
    );
    let lang = call(
        &tools,
        "docs_export_fences",
        json!({ "slug": slug, "lang": "c4 x", "dir": dir.to_str().unwrap() }),
    )
    .await
    .expect_err("bad lang");
    assert!(lang.starts_with("refused: lang — «c4 x»"), "{lang}");
    let missing = call(
        &tools,
        "docs_export_fences",
        json!({ "slug": "Projects/uwuwu/Нет такого 3003", "lang": "c4", "dir": dir.to_str().unwrap() }),
    )
    .await
    .expect_err("missing doc");
    assert!(!missing.is_empty() && !dir.exists());
}
