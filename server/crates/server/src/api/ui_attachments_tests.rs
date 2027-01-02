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
        oauth: None,
        analys_queue: None,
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

/// Пин ревью тестов (#2484, Low): роут обязан брать Content-Length
/// из declared живого стрима, а не из меты. Сидовка напрямую в
/// `MemAttachmentRepo`: мета говорит 999, объект по ключу — 5 байт.
#[tokio::test]
async fn serve_content_length_uses_declared_over_meta_size() {
    use crate::api::test_support::{blob_limits, MemAttachmentRepo};
    use uwuwu_usecase::AttachmentRepo as _;
    let repo = Arc::new(MemAttachmentRepo::default());
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let att = Arc::new(AttachmentUseCase::ready(
        store.clone(),
        repo.clone(),
        blob_limits(),
        "https://example.test".into(),
    ));
    let id =
        uwuwu_domain::AttachmentId::parse("3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a79").expect("uuid");
    let meta = uwuwu_usecase::AttachmentMeta {
        id: id.clone(),
        blob_key: format!("blobs/uwuwu/misc/{}-x.png", id.as_str()),
        project: "uwuwu".into(),
        task_number: None,
        comment_id: None,
        filename: "x.png".into(),
        content_type: "image/png".into(),
        size: Some(999),
        sha256: None,
        state: AttachmentState::Ready,
        created_by: "test".into(),
        created_ms: Some(1),
    };
    repo.insert(&meta).await.expect("insert");
    let key = uwuwu_domain::BlobKey::parse_read(&meta.blob_key).expect("key");
    store.put(&key, "image/png", b"12345").await.expect("put");
    let app = app_with(att);
    let res = get(&app, &format!("/attachments/{}", id.as_str())).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()[header::CONTENT_LENGTH],
        "5",
        "Content-Length роута — declared стрима, не meta.size"
    );
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), b"12345");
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
async fn pdf_is_served_inline() {
    // Отдача (#2374): pdf — inline без Content-Disposition.
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let att = attachments_usecase(store);
    let pdf = att
        .place("d.pdf", b"%PDF", "uwuwu", None, "t")
        .await
        .expect("pdf");
    let app = app_with(att);
    let res = get(&app, &format!("/attachments/{}", pdf.id.as_str())).await;
    assert_eq!(res.headers()["content-type"], "application/pdf");
    assert!(res.headers().get(header::CONTENT_DISPOSITION).is_none());
}

#[tokio::test]
async fn unknown_type_downloads_with_filename() {
    // Отдача (#2374): неизвестный тип — octet-stream скачиванием с именем.
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let att = attachments_usecase(store);
    let bin = att
        .place("arc.bin", b"xx", "uwuwu", None, "t")
        .await
        .expect("bin");
    let app = app_with(att);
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

/// Фикстура роут-капа upload (#2374 ревью Common): UiState с капом
/// вложений 64 при текстовом капе 16 — обе границы роута видны на
/// малых телах. PG-борда не запрашивается (project без task), пул ленив.
fn upload_app() -> axum::Router {
    use crate::api::test_support::{
        blob_limits, models_fixture, MemAttachmentRepo, StubCronState, StubSessions, StubState,
        StubWiki,
    };
    use crate::api::ui::UiState;
    use std::sync::Arc as StdArc;
    use uwuwu_usecase::{CronUseCase, TaskWriteUseCase};
    let pool = crate::db::open_pool("postgres://postgres:postgres@127.0.0.1:1/uwuwu_test")
        .expect("ленивый пул");
    let pg = StdArc::new(crate::board::PostgresBoard::new(
        pool,
        vec![("uwuwu".to_string(), "board".to_string())],
    ));
    let store: StdArc<dyn uwuwu_usecase::BlobStore> =
        StdArc::new(crate::s3::MemoryBlobStore::default());
    let limits = uwuwu_usecase::BlobLimits {
        max_bytes: 16,
        attachment_max_bytes: 64,
        ..blob_limits()
    };
    let att = StdArc::new(uwuwu_usecase::AttachmentUseCase::ready(
        store,
        StdArc::new(MemAttachmentRepo::default()),
        limits,
        "https://example.test".to_string(),
    ));
    let sessions = StdArc::new(uwuwu_usecase::SessionRouter::uniform(StdArc::new(
        StubSessions,
    )));
    let clock: StdArc<dyn uwuwu_usecase::Clock> = StdArc::new(crate::clock::SystemClock);
    let writer = StdArc::new(TaskWriteUseCase {
        board: pg.clone(),
        fields: pg.clone(),
        boards: vec![("uwuwu".to_string(), "board".to_string())],
        clock: clock.clone(),
        state: StdArc::new(StubState::default()),
    });
    let crons = StdArc::new(CronUseCase::new(
        StdArc::new(StubWiki),
        sessions.clone(),
        clock.clone(),
        Arc::new(models_fixture()),
        Default::default(),
        7,
        StdArc::new(StubCronState::default()),
    ));
    let ui_state = StdArc::new(UiState {
        pg: pg.clone(),
        writer,
        sessions,
        wiki: StdArc::new(StubWiki),
        crons,
        attachments: att.clone(),
        blobs: crate::api::test_support::blob_usecase(),
        secrets: crate::api::test_support::secrets_usecase(),
        boards: vec![("uwuwu".to_string(), "board".to_string())],
    });
    let state = StdArc::new(AppState {
        mode: "test",
        wiki_db: None,
        gate_cookie: Some(StdArc::new("oc_gate=test-hash".into())),
        login_password: None,
        web_login_limiter: StdArc::new(crate::api::oauth::IpLimiter::new(
            10,
            900_000,
            StdArc::new(crate::clock::SystemClock),
        )),
        ui: Some(ui_state),
        attachments: Some(att),
        oauth: None,
        analys_queue: None,
    });
    super::super::http::router(state)
}

async fn upload_status(app: &axum::Router, body: Vec<u8>) -> StatusCode {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/attachments?filename=x.bin&project=uwuwu")
                .header("cookie", "oc_gate=test-hash")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn ui_upload_at_exact_route_cap_passes() {
    // Граница роута снизу (#2374): тело ровно в роут-капе (и поверх
    // текстового 16) проходит роут и обработчик — 200. Мутации капа
    // роута минус один и капа из текстового поля краснят этот тест.
    let app = upload_app();
    assert_eq!(upload_status(&app, vec![7u8; 64]).await, StatusCode::OK);
}

#[tokio::test]
async fn ui_upload_over_route_cap_is_413() {
    // Граница роута сверху (#2374): кап плюс один — 413 до обработчика.
    let app = upload_app();
    assert_eq!(
        upload_status(&app, vec![7u8; 65]).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
}

/// Хранилище, чей стрим отдаёт ошибку первой порцией (инстанс #3183:
/// InvalidAccessKeyId внутри потока под статусом 200).
struct FailingStreamStore(Arc<crate::s3::MemoryBlobStore>);

#[async_trait::async_trait]
impl uwuwu_usecase::BlobStore for FailingStreamStore {
    async fn put(
        &self,
        key: &uwuwu_domain::BlobKey,
        content_type: &str,
        bytes: &[u8],
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.0.put(key, content_type, bytes).await
    }
    async fn get(&self, key: &uwuwu_domain::BlobKey) -> uwuwu_usecase::UsecaseResult<Vec<u8>> {
        self.0.get(key).await
    }
    async fn open_stream(
        &self,
        _key: &uwuwu_domain::BlobKey,
        _max: usize,
    ) -> uwuwu_usecase::UsecaseResult<(Option<u64>, uwuwu_usecase::BlobStream)> {
        let err =
            uwuwu_usecase::UsecaseError::Blob("get blobs/x.png: InvalidAccessKeyId <xml/>".into());
        Ok((None, Box::pin(futures::stream::iter([Err(err)]))))
    }
    async fn head(&self, key: &uwuwu_domain::BlobKey) -> uwuwu_usecase::UsecaseResult<Option<u64>> {
        self.0.head(key).await
    }
    async fn delete(&self, key: &uwuwu_domain::BlobKey) -> uwuwu_usecase::UsecaseResult<()> {
        self.0.delete(key).await
    }
    fn presign_get_url(&self, key: &uwuwu_domain::BlobKey) -> String {
        self.0.presign_get_url(key)
    }
    fn presign_put_url(&self, key: &uwuwu_domain::BlobKey, content_type: &str) -> String {
        self.0.presign_put_url(key, content_type)
    }
}

#[tokio::test]
async fn stream_error_first_chunk_answers_503_without_storage_xml_3183() {
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(FailingStreamStore(Arc::new(
        crate::s3::MemoryBlobStore::default(),
    )));
    let att = attachments_usecase(store);
    let receipt = att
        .place("shot.png", b"\x89PNG-3183", "uwuwu", None, "test")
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
    assert_eq!(
        res.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "ошибка хранилища в потоке — 503 сервера, не 200 с XML"
    );
    let text = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&text);
    assert!(
        !text.contains("InvalidAccessKeyId"),
        "XML хранилища не уходит клиенту: {text}"
    );
    assert!(text.contains("attachment storage unavailable"), "{text}");
}
