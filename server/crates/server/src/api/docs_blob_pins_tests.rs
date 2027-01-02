//! #2982: blob-канал пишущих тулов вики (`docs_write.content_blob`,
//! `docs_append.line_blob`, `docs_edit.new_blob`) — симметрия
//! `task_body`/`task_comment`. Текст читает сервер (`resolve_text`),
//! модель файл не перенабирает. Пины — через живой диспетчер на
//! memory-вики и memory-blob: байт-в-байт, ровно один источник, пустой и
//! отсутствующий объект отказывают до записи, дескрипторы объявляют ключ.

use super::test_support::{blob_limits, tool_hub, StubCronState};
use super::tools::{tool_descriptors, ToolHub};
use crate::s3::MemoryBlobStore;
use serde_json::{json, Value};
use std::sync::Arc;
use uwuwu_usecase::BlobStore;

/// Эталон: кириллица, бэктики и пара инстанса foilcap#2891.
const TEXT: &str = "Персона: устаревшая, не `усталевшая`.\n\n```rust\nlet x = \"ё\";\n```\n";

fn hub() -> (Arc<ToolHub>, Arc<MemoryBlobStore>) {
    let store = Arc::new(MemoryBlobStore::default());
    let (tools, _memory) = tool_hub(
        Arc::new(crate::mockhub::MemoryHub::from_env()),
        Arc::new(uwuwu_usecase::BlobUseCase::ready(
            store.clone(),
            blob_limits(),
        )),
        Arc::new(StubCronState::default()),
    );
    (tools, store)
}

/// Байты прямо в blob-хранилище (пустой объект через `blob_put` не
/// положить — он требует данные), ключ — в сегменте задачи.
async fn seed_blob(store: &MemoryBlobStore, text: &str) -> String {
    let key =
        uwuwu_domain::BlobKey::parse(&format!("blobs/uwuwu/2982/{}.md", text.len())).expect("ключ");
    store
        .put(&key, "text/plain", text.as_bytes())
        .await
        .expect("seed blob");
    key.as_str().to_string()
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

/// Кладёт текст в blob через живой `blob_put` и возвращает ключ.
async fn put_blob(tools: &ToolHub, text: &str) -> String {
    use base64::Engine as _;
    let put = call(
        tools,
        "blob_put",
        json!({
            "filename": "doc.md",
            "number": 2982,
            "data_base64": base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
        }),
    )
    .await
    .expect("blob_put");
    put.lines()
        .next()
        .and_then(|l| l.strip_prefix("key: "))
        .expect("ключ блоба")
        .to_string()
}

fn blob_property(name: &str, key: &str) -> String {
    tool_descriptors()
        .as_array()
        .expect("каталог — массив")
        .iter()
        .find(|t| t["name"] == name)
        .unwrap_or_else(|| panic!("тул {name} в каталоге"))["inputSchema"]["properties"][key]
        ["description"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn descriptors_declare_blob_keys() {
    for (name, key, inline) in [
        ("docs_write", "content_blob", "content"),
        ("docs_append", "line_blob", "line"),
        ("docs_edit", "new_blob", "new"),
    ] {
        let text = blob_property(name, key);
        assert!(text.contains("blob_put"), "{name}.{key}: {text}");
        assert!(
            text.contains(&format!("Exactly one of {inline}/{key}")),
            "{name}.{key}: {text}"
        );
        assert!(
            text.contains("refused before the write"),
            "{name}.{key}: {text}"
        );
    }
    let old = blob_property("docs_edit", "old");
    assert!(!old.contains("blob"), "old остаётся литералом: {old}");
}

/// Тело дока без fm-шапки (title несёт слаг): с `---\n\n` до конца.
async fn body(tools: &ToolHub, slug: &str) -> String {
    let doc = call(tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    let at = doc[3..]
        .find("\n---\n")
        .map(|i| i + 3 + 5)
        .expect("fm-шапка");
    doc[at..].to_string()
}

/// Результат blob-пути байт-в-байт равен результату литерального пути
/// (носитель памяти нормализует хвост — общий для обоих путей), файл
/// читается целиком, квитанция называет число байт текста.
#[tokio::test]
async fn blob_path_equals_literal_path_byte_for_byte() {
    let (tools, _) = hub();
    let key = put_blob(&tools, TEXT).await;
    for (name, inline, blob, receipt_tail, seed) in [
        (
            "docs_write",
            "content",
            "content_blob",
            "; N bytes written",
            None,
        ),
        (
            "docs_append",
            "line",
            "line_blob",
            "; N bytes appended",
            Some("основа\n"),
        ),
        (
            "docs_edit",
            "new",
            "new_blob",
            "",
            Some("начало\nЯКОРЬ\nконец\n"),
        ),
    ] {
        let via = format!("Experience/platform/Blob2982-{name}");
        let lit = format!("{via}-literal");
        if let Some(seed) = seed {
            for slug in [&via, &lit] {
                call(
                    &tools,
                    "docs_write",
                    json!({ "slug": slug, "content": seed }),
                )
                .await
                .expect("seed");
            }
        }
        let mut args_lit = json!({ "slug": lit, inline: TEXT });
        let mut args_blob = json!({ "slug": via, blob: key });
        if name == "docs_edit" {
            args_lit["old"] = json!("ЯКОРЬ");
            args_blob["old"] = json!("ЯКОРЬ");
        }
        let r_lit = call(&tools, name, args_lit)
            .await
            .expect("литеральный путь");
        let r_blob = call(&tools, name, args_blob).await.expect("blob-путь");
        if !receipt_tail.is_empty() {
            assert!(
                r_blob.contains(&receipt_tail.replace('N', &TEXT.len().to_string()))
                    && r_lit.contains(&receipt_tail.replace('N', &TEXT.len().to_string())),
                "число байт в квитанции: blob {r_blob:?}, literal {r_lit:?}"
            );
        }
        assert!(
            r_blob.contains(&via) && r_lit.contains(&lit),
            "квитанция называет слаг: {r_blob:?}"
        );
        let (d_blob, d_lit) = (body(&tools, &via).await, body(&tools, &lit).await);
        assert_eq!(d_blob, d_lit, "{name}: blob и literal разошлись");
        assert!(
            d_blob.contains("устаревшая, не `усталевшая`")
                && d_blob.contains("```rust\nlet x = \"ё\";\n```"),
            "{name}: файл прочитан целиком: {d_blob:?}"
        );
    }
}

/// NFT-1: оба источника, пустой и пробельный blob, отсутствующий объект —
/// отказ до записи, док не изменён.
#[tokio::test]
async fn refusals_leave_the_doc_untouched() {
    let (tools, store) = hub();
    let slug = "Experience/platform/Blob2982-refusals";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "тело\n" }),
    )
    .await
    .expect("seed");
    let good = put_blob(&tools, TEXT).await;
    let empty = seed_blob(&store, "").await;
    let blank = seed_blob(&store, " \n\t\n").await;
    let missing = "blobs/uwuwu/2982/absent.md";
    let missing_needle = "no such object";

    let cases: [(&str, Value, &str); 12] = [
        (
            "docs_write",
            json!({ "slug": slug, "content": "x", "content_blob": good }),
            "not both",
        ),
        (
            "docs_write",
            json!({ "slug": slug, "content_blob": empty }),
            "empty or whitespace-only",
        ),
        (
            "docs_write",
            json!({ "slug": slug, "content_blob": blank }),
            "empty or whitespace-only",
        ),
        (
            "docs_write",
            json!({ "slug": slug, "content_blob": missing }),
            missing_needle,
        ),
        (
            "docs_append",
            json!({ "slug": slug, "line": "x", "line_blob": good }),
            "not both",
        ),
        (
            "docs_append",
            json!({ "slug": slug, "line_blob": empty }),
            "empty or whitespace-only",
        ),
        (
            "docs_append",
            json!({ "slug": slug, "line_blob": blank }),
            "empty or whitespace-only",
        ),
        (
            "docs_append",
            json!({ "slug": slug, "line_blob": missing }),
            missing_needle,
        ),
        (
            "docs_edit",
            json!({ "slug": slug, "old": "тело", "new": "x", "new_blob": good }),
            "not both",
        ),
        (
            "docs_edit",
            json!({ "slug": slug, "old": "тело", "new_blob": empty }),
            "empty or whitespace-only",
        ),
        (
            "docs_edit",
            json!({ "slug": slug, "old": "тело", "new_blob": blank }),
            "empty or whitespace-only",
        ),
        (
            "docs_edit",
            json!({ "slug": slug, "old": "тело", "new_blob": missing }),
            missing_needle,
        ),
    ];
    for (name, args, needle) in cases {
        let err = call(&tools, name, args).await.expect_err("отказ");
        assert!(err.contains(needle), "{name}: {err}");
    }
    let doc = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert!(doc.ends_with("тело\n"), "отказы не пишут: {doc}");
}

/// Ни одного источника — прежние тексты отказа литерального пути.
#[tokio::test]
async fn no_source_keeps_the_literal_refusal_texts() {
    let (tools, _) = hub();
    let cases = [
        (
            "docs_write",
            json!({ "slug": "a/b" }),
            "slug and content are required",
        ),
        (
            "docs_append",
            json!({ "slug": "a/b" }),
            "slug and line are required",
        ),
        (
            "docs_edit",
            json!({ "slug": "a/b", "old": "x" }),
            "new is required (pass an explicit empty string to delete the fragment)",
        ),
    ];
    for (name, args, expected) in cases {
        let err = call(&tools, name, args).await.expect_err("отказ");
        assert!(err.contains(expected), "{name}: {err}");
    }
}
