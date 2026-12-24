//! Приём текста для task_comment/task_body/docs_* (#1915, #2982): инлайн-строка или
//! blob-ключ. Вынесено из tools.rs — тот же прецедент, что
//! gate_timeout_pin_tests: инлайновый рост file-complexity тронутого
//! файла — Common (ревью раунд 1).

use serde_json::Value;
use uwuwu_usecase::BlobUseCase;

/// Ровно один источник текста: обе формы одновременно не принимаются,
/// чтобы молча не потерять большой текст из-за опечатки в аргументе.
/// `None` означает «ни одного ключа» — хендлер решает, как отказать.
pub(crate) async fn resolve_text(
    blobs: &BlobUseCase,
    args: &Value,
    inline_key: &str,
    blob_key: &str,
) -> Result<Option<String>, String> {
    let inline = args.get(inline_key).and_then(|v| v.as_str());
    let blob = args
        .get(blob_key)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .trim();
    if inline.is_some() && !blob.is_empty() {
        return Err(format!(
            "use either {inline_key} or {blob_key}, not both — the write is refused, the carrier is untouched"
        ));
    }
    if !blob.is_empty() {
        let text = blobs.read_text(blob).await.map_err(|e| e.to_string())?;
        return Ok(Some(text));
    }
    Ok(inline.map(str::to_string))
}

/// Отказ при отсутствии обоих форм текста: имена легальных ключей —
/// #2982: ключ blob-канала передан непустой строкой (пробелы не в счёт).
/// Нужен тулам, которые проверяют «обязательные ключи» до приёма текста.
pub(crate) fn blob_key_given(args: &Value, key: &str) -> bool {
    args.get(key)
        .and_then(Value::as_str)
        .is_some_and(|v| !v.trim().is_empty())
}

/// в тексте ошибки, чтобы опечатка не превращалась в пустую мутацию.
pub(crate) fn text_source_error(inline_key: &str, blob_key: &str) -> String {
    format!(
        "{inline_key} or {blob_key} is required (no content was passed); the write is REFUSED, the carrier is untouched"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::s3::MemoryBlobStore;
    use serde_json::json;
    use std::sync::Arc;
    use uwuwu_usecase::BlobStore;

    fn blobs() -> BlobUseCase {
        BlobUseCase::ready(
            Arc::new(MemoryBlobStore::default()),
            crate::api::test_support::blob_limits(),
        )
    }

    #[tokio::test]
    async fn inline_text_passes_through_without_a_blob() {
        let case = blobs();
        let got = resolve_text(&case, &json!({ "text": "инлайн" }), "text", "text_blob")
            .await
            .expect("inline");
        assert_eq!(got.as_deref(), Some("инлайн"));
    }

    #[tokio::test]
    async fn both_sources_are_refused_and_neither_yields_none() {
        let case = blobs();
        let err = resolve_text(
            &case,
            &json!({ "text": "a", "text_blob": "blobs/uwuwu/misc/x-a.md" }),
            "text",
            "text_blob",
        )
        .await
        .expect_err("обе формы — отказ");
        assert!(err.contains("not both"), "{err}");
        let none = resolve_text(&case, &json!({}), "text", "text_blob")
            .await
            .expect("ни одного");
        assert_eq!(none, None);
    }

    #[tokio::test]
    async fn blob_key_resolves_the_uploaded_text() {
        let store = Arc::new(MemoryBlobStore::default());
        let case = BlobUseCase::ready(store.clone(), crate::api::test_support::blob_limits());
        let key = uwuwu_domain::BlobKey::parse("blobs/uwuwu/misc/x-a.md").expect("ключ");
        store
            .put(&key, "text/plain", "из блоба".as_bytes())
            .await
            .expect("put");
        let got = resolve_text(
            &case,
            &json!({ "text_blob": key.as_str() }),
            "text",
            "text_blob",
        )
        .await
        .expect("blob");
        assert_eq!(got.as_deref(), Some("из блоба"));
    }

    #[test]
    fn refusal_names_both_keys() {
        let err = text_source_error("body", "body_blob");
        assert!(err.contains("body") && err.contains("body_blob"), "{err}");
    }
}
