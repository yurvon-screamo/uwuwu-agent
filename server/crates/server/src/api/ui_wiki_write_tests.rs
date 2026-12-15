//! Пробы записи/перемещения/удаления вики-UI (#2414) поверх
//! MemoryWiki из `ui_wiki_tests`: гонки sha, fm, создание.

use crate::api::ui_wiki::ui_wiki_tests::{call, stand};
use crate::api::ui_wiki_testwiki_tests::MemoryWiki;
use axum::http::StatusCode;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn wiki_save_edit_conflict_and_fm_preserved() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let app = stand(wiki.clone());
    let (st, v) = call(
        &app,
        "PUT",
        "/api/wiki/docs/Projects/uwuwu/Guide",
        Some(json!({"title":"Новое","body":"# Т\n","expected_sha":"stale"})),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    let (st, v) = call(
        &app,
        "PUT",
        "/api/wiki/docs/Projects/uwuwu/Guide",
        Some(json!({"title":"Новое","body":"# Т\n","expected_sha":"sha-1"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let content = wiki.get("Projects/uwuwu/Guide").expect("doc").0;
    assert!(content.contains("title: Новое"), "{content}");
    assert!(content.contains("custom: keep"), "{content}");
    assert!(!content.contains("lastmod: L\n"), "{content}");
    let (st, _) = call(
        &app,
        "PUT",
        "/api/wiki/docs/Projects/uwuwu/Guide",
        Some(json!({"title":"  ","body":"x","expected_sha":"sha-1"})),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn wiki_create_move_delete() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let app = stand(wiki.clone());
    let (st, v) = call(
        &app,
        "PUT",
        "/api/wiki/docs/Projects/uwuwu/New",
        Some(json!({"title":"Создан","body":"текст\n"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let created = wiki.get("Projects/uwuwu/New").expect("new").0;
    assert!(created.contains("title: Создан"), "{created}");
    // Перемещение Guide -> Guide2 с fm исходника.
    let (st, v) = call(&app, "PUT", "/api/wiki/docs/Projects/uwuwu/Guide2", Some(json!({"title":"Переехал","body":"# Т\n","expected_sha":"sha-1","move_from":"Projects/uwuwu/Guide"}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(wiki.get("Projects/uwuwu/Guide").is_none(), "старый снесён");
    let moved = wiki.get("Projects/uwuwu/Guide2").expect("moved").0;
    assert!(moved.contains("custom: keep"), "{moved}");
    assert!(moved.contains("title: Переехал"), "{moved}");
    // Удаление с чужим sha — конфликт; со своим — документ исчезает.
    let sha = wiki.get("Projects/uwuwu/Guide2").expect("moved").1;
    let (st, _) = call(
        &app,
        "DELETE",
        "/api/wiki/docs/Projects/uwuwu/Guide2",
        Some(json!({"expected_sha":"bogus"})),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, v) = call(
        &app,
        "DELETE",
        "/api/wiki/docs/Projects/uwuwu/Guide2",
        Some(json!({"expected_sha":sha})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(wiki.get("Projects/uwuwu/Guide2").is_none());
}

/// #2414 ревью Low-2: перемещение без expected_sha источника
/// отказывается до записи (422), а не превращается молча в копию.
#[tokio::test]
async fn wiki_move_without_expected_sha_refused_422() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let app = stand(wiki.clone());
    let (st, v) = call(
        &app,
        "PUT",
        "/api/wiki/docs/Projects/uwuwu/Guide2",
        Some(json!({"title":"Переехал","body":"# Т\n","move_from":"Projects/uwuwu/Guide"})),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(
        wiki.get("Projects/uwuwu/Guide2").is_none(),
        "записи не было"
    );
    assert!(wiki.get("Projects/uwuwu/Guide").is_some(), "источник цел");
}

/// #2614 (тестер): UI-сохранение вики наследует дифф-гард дублей через
/// DocsWriteUseCase; ветка DuplicateId в write_error — 422
/// duplicate-id, документ не создаётся.
#[tokio::test]
async fn wiki_ui_create_with_duplicate_ids_refused_422() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let app = stand(wiki.clone());
    let (st, v) = call(
        &app,
        "PUT",
        "/api/wiki/docs/Projects/uwuwu/SpecDup",
        Some(json!({
            "title": "Спека",
            "body": "# Спека\n\n| UC-1 | а |\n| UC-1 | дубль |\n"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(
        v.to_string().contains("duplicate-id"),
        "ветка гарда в UI-ответе: {v}"
    );
    assert!(
        wiki.get("Projects/uwuwu/SpecDup").is_none(),
        "записи не было"
    );
}
