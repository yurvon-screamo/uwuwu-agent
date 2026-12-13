//! Пробы эндпоинтов вики-UI (#2414) на in-memory WikiRepo: allowlist,
//! DTO чтения, гонки по sha, создание, перемещение, удаление.
//! PostgreSQL-пул — ленивый dummy: вики-хендлеры доску не читают.

use super::*;
use crate::api::test_support::{blob_limits, blob_usecase, models_fixture, StubCronState, StubSessions, StubState};
use crate::api::ui::UiState;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;
use uwuwu_usecase::{
    AppendOutcome, Clock, CronUseCase, DocSnapshot, SessionRouter, TaskWriteUseCase, UsecaseResult,
    WikiRepo,
};

struct MemoryWiki {
    docs: Mutex<HashMap<String, (String, String)>>,
    seq: Mutex<u64>,
}

impl MemoryWiki {
    fn seeded() -> Self {
        let mut docs = HashMap::new();
        docs.insert(
            "Projects/uwuwu/Guide".into(),
            ("---\ntitle: Старое\ncustom: keep\nlastmod: L\n---\n\n# Тело\n".into(), "sha-1".into()),
        );
        docs.insert(
            "Experience/Note".into(),
            ("---\ntitle: Заметка\nlastmod: L2\n---\n\nтекст\n".into(), "sha-9".into()),
        );
        Self { docs: Mutex::new(docs), seq: Mutex::new(1) }
    }
    fn get(&self, slug: &str) -> Option<(String, String)> {
        self.docs.lock().expect("docs").get(slug).cloned()
    }
}

#[async_trait::async_trait]
impl WikiRepo for MemoryWiki {
    async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>> {
        Ok(self.get(slug).map(|d| d.0))
    }
    async fn read_doc_snapshot(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        Ok(self.get(slug).map(|(content, blob_sha)| DocSnapshot { content, blob_sha }))
    }
    async fn read_doc_with_sha(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        self.read_doc_snapshot(slug).await
    }
    async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>> {
        Ok(self.docs.lock().expect("docs").keys()
            .filter(|s| prefix.is_empty() || s.as_str() == prefix || s.starts_with(&format!("{prefix}/")))
            .cloned().collect())
    }
    async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>> {
        Ok(self.docs.lock().expect("docs").iter().map(|(s, d)| (s.clone(), d.1.clone())).collect())
    }
    async fn write_doc_checked(&self, slug: &str, content: &str, _m: &str, expected: Option<&str>) -> UsecaseResult<()> {
        let mut seq = self.seq.lock().expect("seq");
        *seq += 1;
        let sha = format!("sha-{seq}");
        let _ = expected;
        self.docs.lock().expect("docs").insert(slug.into(), (content.into(), sha));
        Ok(())
    }
    async fn write_doc(&self, slug: &str, content: &str, m: &str) -> UsecaseResult<()> {
        self.write_doc_checked(slug, content, m, None).await
    }
    async fn append_doc(&self, _s: &str, _l: &str, _m: &str, _n: &str) -> UsecaseResult<AppendOutcome> {
        Ok(AppendOutcome { lines: 0, fm: fm_guard::AppendFm::NoHeader })
    }
    async fn delete_doc(&self, slug: &str, _sha: &str, _m: &str) -> UsecaseResult<uwuwu_usecase::DocDeleteCommit> {
        self.docs.lock().expect("docs").remove(slug);
        Ok(uwuwu_usecase::DocDeleteCommit { commit_sha: "c1".into(), post_check: uwuwu_usecase::PostCheck::ConfirmedAbsent })
    }
}

fn stand(wiki: Arc<MemoryWiki>) -> axum::Router {
    let pool = crate::db::open_pool("postgres://127.0.0.1:1/wiki_ui_tests").expect("lazy pool");
    let pg = Arc::new(crate::board::PostgresBoard::new(pool, vec![("uwuwu".into(), "Задачи uwuwu".into())]));
    let clock: Arc<dyn Clock> = Arc::new(crate::clock::SystemClock);
    let sessions = Arc::new(SessionRouter::uniform(Arc::new(StubSessions)));
    let writer = Arc::new(TaskWriteUseCase {
        board: pg.clone(), fields: pg.clone(),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: clock.clone(), state: Arc::new(StubState),
    });
    let crons = Arc::new(CronUseCase::new(wiki.clone(), sessions.clone(), clock, Arc::new(models_fixture()), Default::default(), 7, Arc::new(StubCronState::default())));
    let store: Arc<dyn uwuwu_usecase::BlobStore> = Arc::new(crate::s3::MemoryBlobStore::default());
    let att = Arc::new(uwuwu_usecase::AttachmentUseCase::ready(store, pg.clone(), blob_limits(), "https://example.test".into()));
    let ui_state = Arc::new(UiState {
        pg, writer, sessions, wiki, crons, attachments: att.clone(),
        blobs: blob_usecase(),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
    });
    let state = Arc::new(crate::api::http::AppState {
        mode: "test", wiki_db: None,
        gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
        login_password: None,
        web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(10, 900_000, Arc::new(crate::clock::SystemClock))),
        ui: Some(ui_state), attachments: Some(att),
    });
    crate::api::http::router(state)
}

async fn call(app: &axum::Router, method: &str, uri: &str, body: Option<serde_json::Value>) -> (StatusCode, serde_json::Value) {
    let mut req = Request::builder().method(method).uri(uri).header("cookie", "oc_gate=test-hash");
    if body.is_some() { req = req.header("content-type", "application/json"); }
    let res = app.clone().oneshot(req.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.expect("service");
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.expect("body");
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
}

#[tokio::test]
async fn wiki_read_allowlist_and_dto() {
    let app = stand(Arc::new(MemoryWiki::seeded()));
    let (st, v) = call(&app, "GET", "/api/wiki/docs/Projects/uwuwu/Guide", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["title"], "Старое");
    assert_eq!(v["blob_sha"], "sha-1");
    assert_eq!(v["updated"], "L");
    assert!(v["body"].as_str().expect("body").starts_with("# Тело"), "{v}");
    let (st, _) = call(&app, "GET", "/api/wiki/docs/Projects/unknown/X", None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = call(&app, "GET", "/api/wiki/docs/person/README", None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = call(&app, "GET", "/api/wiki/docs?prefix=Experience", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = call(&app, "GET", "/api/wiki/docs?prefix=person", None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn wiki_save_edit_conflict_and_fm_preserved() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let app = stand(wiki.clone());
    let (st, v) = call(&app, "PUT", "/api/wiki/docs/Projects/uwuwu/Guide", Some(json!({"title":"Новое","body":"# Т\n","expected_sha":"stale"}))).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    let (st, v) = call(&app, "PUT", "/api/wiki/docs/Projects/uwuwu/Guide", Some(json!({"title":"Новое","body":"# Т\n","expected_sha":"sha-1"}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let content = wiki.get("Projects/uwuwu/Guide").expect("doc").0;
    assert!(content.contains("title: Новое"), "{content}");
    assert!(content.contains("custom: keep"), "{content}");
    assert!(!content.contains("lastmod: L\n"), "{content}");
    let (st, _) = call(&app, "PUT", "/api/wiki/docs/Projects/uwuwu/Guide", Some(json!({"title":"  ","body":"x","expected_sha":"sha-1"}))).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn wiki_create_move_delete() {
    let wiki = Arc::new(MemoryWiki::seeded());
    let app = stand(wiki.clone());
    let (st, v) = call(&app, "PUT", "/api/wiki/docs/Projects/uwuwu/New", Some(json!({"title":"Создан","body":"текст\n"}))).await;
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
    let (st, _) = call(&app, "DELETE", "/api/wiki/docs/Projects/uwuwu/Guide2", Some(json!({"expected_sha":"bogus"}))).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, v) = call(&app, "DELETE", "/api/wiki/docs/Projects/uwuwu/Guide2", Some(json!({"expected_sha":sha}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(wiki.get("Projects/uwuwu/Guide2").is_none());
}
