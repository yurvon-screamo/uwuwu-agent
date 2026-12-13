//! Пины HTTP-контура вложений (#2374 С2): вечный GET без куки,
//! pending/неизвестный id — 404, svg скачиванием, upload за гейтом.

use super::super::test_support::attachments_usecase;
use super::*;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use tower::ServiceExt;

fn app_with(att: Arc<AttachmentUseCase>) -> axum::Router {
    let state = Arc::new(AppState {
        mode: "observe",
        wiki_db: None,
        gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
        login_password: None,
        web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(
            10,
            900_000,
            Arc::new(crate::clock::SystemClock),
        )),
        ui: None,
        attachments: Some(att),
    });
    super::super::http::router(state)
}

async fn get(app: &axum::Router, uri: &str) -> axum::response::Response {
    app.clone()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn eternal_get_without_cookie_serves_same_bytes() {
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let att = attachments_usecase(store);
    let receipt = att
        .place("shot.png", b"\x89PNG-2374", "uwuwu", None, "test")
        .await
        .expect("place");
    let app = app_with(att);
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/attachments/{}", receipt.id.as_str()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK, "публичная отдача без куки");
    let headers = res.headers().clone();
    assert_eq!(headers["content-type"], "image/png");
    assert!(headers.get(header::CONTENT_DISPOSITION).is_none(), "inline");
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(
        headers[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), b"\x89PNG-2374");
}

#[tokio::test]
async fn unknown_and_pending_ids_answer_404() {
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let att = attachments_usecase(store);
    let reserved = att
        .reserve("doc.pdf", "uwuwu", None, None, "test")
        .await
        .expect("reserve");
    let app = app_with(att);
    for uri in [
        "/attachments/3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b".to_string(),
        format!("/attachments/{}", reserved.id.as_str()),
        "/attachments/not-a-uuid".to_string(),
    ] {
        let res = app
            .clone()
            .oneshot(Request::builder().uri(&uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{uri}");
    }
}

#[tokio::test]
async fn pending_with_object_is_404_until_confirm_then_serves_bytes() {
    // Пин #2374: объект есть, confirm нет — 404; после confirm — байты.
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let att = attachments_usecase(store.clone());
    let r = att
        .reserve("d.pdf", "uwuwu", None, Some(4), "t")
        .await
        .expect("reserve");
    let meta = att.meta(&r.id).await.expect("meta");
    let key = uwuwu_domain::BlobKey::parse_read(&meta.blob_key).expect("key");
    store
        .put(&key, "application/pdf", b"%PDF")
        .await
        .expect("put");
    let app = app_with(att.clone());
    let uri = format!("/attachments/{}", r.id.as_str());
    assert_eq!(get(&app, &uri).await.status(), StatusCode::NOT_FOUND);
    att.confirm(&r.id).await.expect("confirm");
    let res = get(&app, &uri).await;
    assert_eq!(res.status(), StatusCode::OK);
    let b = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(b.as_ref(), b"%PDF");
}

#[tokio::test]
async fn pdf_inline_and_unknown_type_downloads_with_filename() {
    // Отдача (#2374): pdf inline; неизвестный тип — скачивание с именем.
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let att = attachments_usecase(store);
    let pdf = att
        .place("d.pdf", b"%PDF", "uwuwu", None, "t")
        .await
        .expect("pdf");
    let bin = att
        .place("arc.bin", b"xx", "uwuwu", None, "t")
        .await
        .expect("bin");
    let app = app_with(att);
    let res = get(&app, &format!("/attachments/{}", pdf.id.as_str())).await;
    assert_eq!(res.headers()["content-type"], "application/pdf");
    assert!(res.headers().get(header::CONTENT_DISPOSITION).is_none());
    let res = get(&app, &format!("/attachments/{}", bin.id.as_str())).await;
    assert_eq!(res.headers()["content-type"], "application/octet-stream");
    let d = res.headers()[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert!(d.starts_with("attachment;") && d.contains("arc.bin"), "{d}");
}

#[tokio::test]
async fn svg_is_served_as_download_not_inline() {
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let att = attachments_usecase(store);
    let receipt = att
        .place("pic.svg", b"<svg/>", "uwuwu", None, "test")
        .await
        .expect("place");
    let app = app_with(att);
    let res = app
        .oneshot(
            Request::builder()
                .uri(format!("/attachments/{}", receipt.id.as_str()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let disposition = res.headers()[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert!(disposition.starts_with("attachment;"), "{disposition}");
    assert!(disposition.contains("pic.svg"), "{disposition}");
}

#[tokio::test]
async fn upload_without_cookie_is_401() {
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let app = app_with(attachments_usecase(store));
    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/attachments?filename=shot.png")
                .body(Body::from(vec![1u8, 2, 3]))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn upload_with_cookie_in_memory_mode_is_404() {
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let app = app_with(attachments_usecase(store));
    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/attachments?filename=shot.png&project=uwuwu")
                .header("cookie", "oc_gate=test-hash")
                .body(Body::from(vec![1u8, 2, 3]))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        res.status(),
        StatusCode::NOT_FOUND,
        "нет UiState — честный 404"
    );
}
