//! Пин линковки вложений в repair-обработчиках (#2374 ревью Low-1):
//! DELETE с причиной и attachment_ids линкует вложение к удалённой
//! задаче и её комментарию-причине. Живой PostgreSQL из
//! TEST_DATABASE_URL (как board_pg тесты); без него — скип вне CI.

use crate::api::test_support::{
    blob_limits, models_fixture, StubCronState, StubSessions, StubState, StubWiki,
};
use crate::api::ui::UiState;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use std::sync::Arc;
use tower::ServiceExt;
use uwuwu_usecase::{TaskBoardRepo, TaskPatch, TaskWriteUseCase, TaskWriter};

fn stand_env() -> Option<String> {
    match std::env::var("TEST_DATABASE_URL") {
        Ok(v) if !v.trim().is_empty() => Some(v),
        _ => {
            if std::env::var_os("CI").is_some() {
                panic!("TEST_DATABASE_URL обязателен под CI (PG-тесты #2374)");
            }
            None
        }
    }
}

#[tokio::test]
async fn delete_with_attachment_links_to_task_and_reason_comment() {
    let Some(url) = stand_env() else {
        return;
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dbname = format!("uwuwu_del_{}_{nanos}", std::process::id());
    let admin = crate::db::open_pool(&url).expect("admin pool");
    {
        let client = admin.get().await.expect("admin client");
        client
            .execute(&format!("CREATE DATABASE \"{dbname}\""), &[])
            .await
            .expect("create test database");
    }
    admin.close();
    let test_url = {
        let (base, query) = match url.find('?') {
            Some(i) => (&url[..i], &url[i..]),
            None => (&url[..], ""),
        };
        format!(
            "{}/{dbname}{query}",
            &base[..base.rfind('/').expect("db path")]
        )
    };
    crate::db::migrations::migrate(&test_url)
        .await
        .expect("миграции");
    let pool = crate::db::open_pool(&test_url).expect("test pool");
    let pg = Arc::new(crate::board::PostgresBoard::new(
        pool.clone(),
        vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
    ));

    async {
        let task = pg
            .create_issue(
                "Задачи uwuwu",
                "uwuwu",
                "Удаление с вложением",
                "## Постановка\n\nТело.",
                Some("Feature"),
            )
            .await
            .expect("create task");
        let store: Arc<dyn uwuwu_usecase::BlobStore> =
            Arc::new(crate::s3::MemoryBlobStore::default());
        let att = Arc::new(uwuwu_usecase::AttachmentUseCase::ready(
            store,
            pg.clone(),
            blob_limits(),
            "https://example.test".to_string(),
        ));
        let placed = att
            .place("shot.png", b"\x89PNG-del", "uwuwu", None, "owner")
            .await
            .expect("place hanging");
        let sessions = Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
            StubSessions,
        )));
        let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(crate::clock::SystemClock);
        let writer = Arc::new(TaskWriteUseCase {
            board: pg.clone(),
            fields: pg.clone(),
            boards: vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
            clock: clock.clone(),
            state: Arc::new(StubState::default()),
        });
        let crons = Arc::new(uwuwu_usecase::CronUseCase::new(
            Arc::new(StubWiki),
            sessions.clone(),
            clock.clone(),
            Arc::new(models_fixture()),
            Default::default(),
            7,
            Arc::new(StubCronState::default()),
        ));
        let ui_state = Arc::new(UiState {
            pg: pg.clone(),
            writer,
            sessions,
            wiki: Arc::new(StubWiki),
            crons,
            attachments: att.clone(),
            blobs: crate::api::test_support::blob_usecase(),
            secrets: crate::api::test_support::secrets_usecase(),
            boards: vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
        });
        let state = Arc::new(crate::api::http::AppState {
            mode: "test",
            wiki_db: None,
            gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
            login_password: None,
            web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(
                10,
                900_000,
                Arc::new(crate::clock::SystemClock),
            )),
            ui: Some(ui_state),
            attachments: Some(att.clone()),
            oauth: None,
            analys_queue: None,
        });
        let app = crate::api::http::router(state);
        let url_text = att.public_url(&placed.id).expect("url");
        let payload = json!({
            "reason": format!("![shot.png]({url_text})"),
            "attachment_ids": [placed.id.as_str()],
        });
        let res = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/tasks/{task}"))
                    .header("cookie", "oc_gate=test-hash")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .expect("delete service");
        assert_eq!(res.status(), StatusCode::OK, "delete с вложением");
        let linked = att.list_for_task(task as i64).await.expect("list");
        assert_eq!(linked.len(), 1, "вложение связано с удалённой задачей");
        assert_eq!(linked[0].id, placed.id);
        assert!(
            linked[0].comment_id.is_some(),
            "линковка к комментарию-причине"
        );
    }
    .await;
    if let Ok(admin) = crate::db::open_pool(&url) {
        if let Ok(client) = admin.get().await {
            let _ = client
                .execute(
                    &format!("DROP DATABASE IF EXISTS \"{dbname}\" WITH (FORCE)"),
                    &[],
                )
                .await;
        }
    }
}

/// #2399 (tester, дельта merges с вложениями): REST-обработчик
/// комментария владельца в мастерском ui_comment.rs — явный канал
/// system владельцу запрещён (400, записи нет), валидный канал
/// пишется в носитель как есть.
#[tokio::test]
async fn owner_comment_channel_system_refused_valid_written() {
    let Some(url) = stand_env() else {
        return;
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dbname = format!("uwuwu_ownchan_{}_{nanos}", std::process::id());
    let admin = crate::db::open_pool(&url).expect("admin pool");
    {
        let client = admin.get().await.expect("admin client");
        client
            .execute(&format!("CREATE DATABASE \"{dbname}\""), &[])
            .await
            .expect("create test database");
    }
    admin.close();
    let test_url = {
        let (base, query) = match url.find('?') {
            Some(i) => (&url[..i], &url[i..]),
            None => (&url[..], ""),
        };
        format!(
            "{}/{dbname}{query}",
            &base[..base.rfind('/').expect("db path")]
        )
    };
    crate::db::migrations::migrate(&test_url)
        .await
        .expect("миграции");
    let pool = crate::db::open_pool(&test_url).expect("test pool");
    let pg = Arc::new(crate::board::PostgresBoard::new(
        pool.clone(),
        vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
    ));
    async {
        let task = pg
            .create_issue(
                "Задачи uwuwu",
                "uwuwu",
                "Канал владельца REST",
                "## Постановка\n\nТело.",
                Some("Feature"),
            )
            .await
            .expect("create task");
        let store: Arc<dyn uwuwu_usecase::BlobStore> =
            Arc::new(crate::s3::MemoryBlobStore::default());
        let att = Arc::new(uwuwu_usecase::AttachmentUseCase::ready(
            store,
            pg.clone(),
            blob_limits(),
            "https://example.test".to_string(),
        ));
        let sessions = Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
            StubSessions,
        )));
        let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(crate::clock::SystemClock);
        let writer = Arc::new(TaskWriteUseCase {
            board: pg.clone(),
            fields: pg.clone(),
            boards: vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
            clock: clock.clone(),
            state: Arc::new(StubState::default()),
        });
        let crons = Arc::new(uwuwu_usecase::CronUseCase::new(
            Arc::new(StubWiki),
            sessions.clone(),
            clock.clone(),
            Arc::new(models_fixture()),
            Default::default(),
            7,
            Arc::new(StubCronState::default()),
        ));
        let ui_state = Arc::new(UiState {
            pg: pg.clone(),
            writer,
            sessions,
            wiki: Arc::new(StubWiki),
            crons,
            attachments: att.clone(),
            blobs: crate::api::test_support::blob_usecase(),
            secrets: crate::api::test_support::secrets_usecase(),
            boards: vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
        });
        let state = Arc::new(crate::api::http::AppState {
            mode: "test",
            wiki_db: None,
            gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
            login_password: None,
            web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(
                10,
                900_000,
                Arc::new(crate::clock::SystemClock),
            )),
            ui: Some(ui_state),
            attachments: Some(att),
            oauth: None,
            analys_queue: None,
        });
        let app = crate::api::http::router(state);
        let post = |payload: serde_json::Value| {
            app.clone().oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/tasks/{task}/comments"))
                    .header("cookie", "oc_gate=test-hash")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
        };
        // System владельцу запрещён до записи.
        let res = post(json!({ "text": "в system", "channel": "system" }))
            .await
            .expect("post system");
        assert_eq!(
            res.status(),
            StatusCode::BAD_REQUEST,
            "system владельцу — 400"
        );
        assert!(
            pg.latest_comments(task).await.expect("лента").is_empty(),
            "отказ до записи: комментария нет"
        );
        // Валидный явный канал пишется как есть.
        let res = post(json!({ "text": "в dev", "channel": "dev" }))
            .await
            .expect("post dev");
        assert_eq!(res.status(), StatusCode::OK, "валидный канал — 200");
        let win = pg
            .comments_window_channel(task, 0, 5, uwuwu_usecase::CommentChannel::Dev)
            .await
            .expect("окно dev");
        assert_eq!(win.total, 1);
        assert_eq!(win.comments[0].body, "в dev");
    }
    .await;
    if let Ok(admin) = crate::db::open_pool(&url) {
        if let Ok(client) = admin.get().await {
            let _ = client
                .execute(
                    &format!("DROP DATABASE IF EXISTS \"{dbname}\" WITH (FORCE)"),
                    &[],
                )
                .await;
        }
    }
}

/// #2482 раунд ревью (Common + Low): составной `task_edit` на живом
/// PG-адаптере — `{status: Review, pr}` и `{status: Review,
/// automerge: false}` одним вызовом проходят usecase-гард по
/// effective-значениям (портовая запись адаптером не судится);
/// REST-отказ предохранителя в override/restore — 400 с маркером
/// `#2482` в теле, а не 500.
#[tokio::test]
async fn review_composite_edit_and_rest_refusal_on_pg() {
    let Some(url) = stand_env() else {
        return;
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dbname = format!("uwuwu_rev2482_{}_{nanos}", std::process::id());
    let admin = crate::db::open_pool(&url).expect("admin pool");
    {
        let client = admin.get().await.expect("admin client");
        client
            .execute(&format!("CREATE DATABASE \"{dbname}\""), &[])
            .await
            .expect("create test database");
    }
    admin.close();
    let test_url = {
        let (base, query) = match url.find('?') {
            Some(i) => (&url[..i], &url[i..]),
            None => (&url[..], ""),
        };
        format!(
            "{}/{dbname}{query}",
            &base[..base.rfind('/').expect("db path")]
        )
    };
    crate::db::migrations::migrate(&test_url)
        .await
        .expect("миграции");
    let pool = crate::db::open_pool(&test_url).expect("test pool");
    let pg = Arc::new(crate::board::PostgresBoard::new(
        pool.clone(),
        vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
    ));
    async {
        let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(crate::clock::SystemClock);
        let writer = Arc::new(TaskWriteUseCase {
            board: pg.clone(),
            fields: pg.clone(),
            boards: vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
            clock: clock.clone(),
            state: Arc::new(StubState::default()),
        });
        let sessions = Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
            StubSessions,
        )));
        let crons = Arc::new(uwuwu_usecase::CronUseCase::new(
            Arc::new(StubWiki),
            sessions.clone(),
            clock.clone(),
            Arc::new(models_fixture()),
            Default::default(),
            7,
            Arc::new(StubCronState::default()),
        ));
        let store: Arc<dyn uwuwu_usecase::BlobStore> =
            Arc::new(crate::s3::MemoryBlobStore::default());
        let att = Arc::new(uwuwu_usecase::AttachmentUseCase::ready(
            store,
            pg.clone(),
            blob_limits(),
            "https://example.test".to_string(),
        ));
        let ui_state = Arc::new(UiState {
            pg: pg.clone(),
            writer: writer.clone(),
            sessions,
            wiki: Arc::new(StubWiki),
            crons,
            attachments: att.clone(),
            blobs: crate::api::test_support::blob_usecase(),
            secrets: crate::api::test_support::secrets_usecase(),
            boards: vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
        });
        let state = Arc::new(crate::api::http::AppState {
            mode: "test",
            wiki_db: None,
            gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
            login_password: None,
            web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(
                10,
                900_000,
                Arc::new(crate::clock::SystemClock),
            )),
            ui: Some(ui_state),
            attachments: Some(att),
            oauth: None,
            analys_queue: None,
        });
        let app = crate::api::http::router(state);
        let client = pool.get().await.expect("client");
        let mk = |title: &'static str| {
            let pg = pg.clone();
            async move {
                let n = pg
                    .create_issue("Задачи uwuwu", "uwuwu", title, "Тело.", None)
                    .await
                    .expect("create task");
                n
            }
        };
        // Составной вызов с PR одним task_edit — легален на живом адаптере.
        let a = mk("Составной PR #2482").await;
        client
            .execute(
                "UPDATE tasks SET status = 'Testing', automerge = true, pr_url = NULL WHERE number = $1",
                &[&(a as i64)],
            )
            .await
            .expect("arrange a");
        writer
            .edit(
                "uwuwu",
                a,
                TaskPatch {
                    status: Some(uwuwu_domain::Status::UserReview),
                    pr: Some("https://agent.example.com/wiki/a".to_string()),
                    ..Default::default()
                },
            )
            .await
            .expect("составной вызов с PR проходит на PG");
        assert_eq!(
            pg.row_status("Задачи uwuwu", a).await.expect("status a"),
            Some(uwuwu_domain::Status::UserReview)
        );
        // Составной вызов с automerge:false одним task_edit — тоже легален.
        let b = mk("Составной automerge #2482").await;
        client
            .execute(
                "UPDATE tasks SET status = 'Testing', automerge = true, pr_url = NULL WHERE number = $1",
                &[&(b as i64)],
            )
            .await
            .expect("arrange b");
        writer
            .edit(
                "uwuwu",
                b,
                TaskPatch {
                    status: Some(uwuwu_domain::Status::UserReview),
                    automerge: Some(false),
                    ..Default::default()
                },
            )
            .await
            .expect("составной вызов с automerge off проходит на PG");
        assert_eq!(
            pg.row_status("Задачи uwuwu", b).await.expect("status b"),
            Some(uwuwu_domain::Status::UserReview)
        );
        // REST PATCH в Review без PR под automerge — канон-отказ 400 (#2608:
        // override_status удалён, флаг игнорируется, судить PATCH может
        // только канон-путь; маркер предохранителя здесь не возникает).
        let c = mk("REST override #2482").await;
        client
            .execute(
                "UPDATE tasks SET automerge = true, pr_url = NULL WHERE number = $1",
                &[&(c as i64)],
            )
            .await
            .expect("arrange c");
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/tasks/{c}"))
                    .header("cookie", "oc_gate=test-hash")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"status": "Review", "override_status": true}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .expect("patch с игнорируемым override-флагом");
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "канон-отказ — 400");
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .expect("body override");
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            text.contains("outside the pipeline canon"),
            "тело несёт канон-отказ, не override: {text}"
        );
        assert_eq!(
            pg.row_status("Задачи uwuwu", c).await.expect("status c"),
            Some(uwuwu_domain::Status::Analys),
            "отказ до записи: статус не сменён"
        );
        // REST restore в Review без PR под automerge — тоже 400 с маркером.
        client
            .execute(
                "UPDATE tasks SET status = 'Deleted', prev_status = 'Review', automerge = true, pr_url = NULL WHERE number = $1",
                &[&(b as i64)],
            )
            .await
            .expect("arrange b deleted");
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/tasks/{b}/restore"))
                    .header("cookie", "oc_gate=test-hash")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("restore");
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "restore-отказ — 400");
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .expect("body restore");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("#2482"), "тело несёт маркер рецепта: {text}");
        assert_eq!(
            pg.row_status("Задачи uwuwu", b).await.expect("status b"),
            Some(uwuwu_domain::Status::Deleted),
            "отказ до записи: строка осталась удалённой"
        );
    }
    .await;
    if let Ok(admin) = crate::db::open_pool(&url) {
        if let Ok(client) = admin.get().await {
            let _ = client
                .execute(
                    &format!("DROP DATABASE IF EXISTS \"{dbname}\" WITH (FORCE)"),
                    &[],
                )
                .await;
        }
    }
}

/// #2497 Low ревью-раунда 1: проводка `close_with_reason` в REST-
/// хендлере UI-закрытия — пустая строка с причиной модалки
/// закрывается, без причины получает отказ гарда (#2497 в теле, не
/// 500) и статус остаётся целым. Регрессия хендлера к `close` без
/// передачи `reason` ловится именно здесь.
#[tokio::test]
async fn close_with_reason_rest_passes_and_without_reason_refused() {
    let Some(url) = stand_env() else {
        return;
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dbname = format!("uwuwu_close2497_{}_{nanos}", std::process::id());
    let admin = crate::db::open_pool(&url).expect("admin pool");
    {
        let client = admin.get().await.expect("admin client");
        client
            .execute(&format!("CREATE DATABASE \"{dbname}\""), &[])
            .await
            .expect("create test database");
    }
    admin.close();
    let test_url = {
        let (base, query) = match url.find('?') {
            Some(i) => (&url[..i], &url[i..]),
            None => (&url[..], ""),
        };
        format!(
            "{}/{dbname}{query}",
            &base[..base.rfind('/').expect("db path")]
        )
    };
    crate::db::migrations::migrate(&test_url)
        .await
        .expect("миграции");
    let pool = crate::db::open_pool(&test_url).expect("test pool");
    let pg = Arc::new(crate::board::PostgresBoard::new(
        pool.clone(),
        vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
    ));
    async {
        let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(crate::clock::SystemClock);
        let writer = Arc::new(TaskWriteUseCase {
            board: pg.clone(),
            fields: pg.clone(),
            boards: vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
            clock: clock.clone(),
            state: Arc::new(StubState::default()),
        });
        let sessions = Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
            StubSessions,
        )));
        let crons = Arc::new(uwuwu_usecase::CronUseCase::new(
            Arc::new(StubWiki),
            sessions.clone(),
            clock.clone(),
            Arc::new(models_fixture()),
            Default::default(),
            7,
            Arc::new(StubCronState::default()),
        ));
        let store: Arc<dyn uwuwu_usecase::BlobStore> =
            Arc::new(crate::s3::MemoryBlobStore::default());
        let att = Arc::new(uwuwu_usecase::AttachmentUseCase::ready(
            store,
            pg.clone(),
            blob_limits(),
            "https://example.test".to_string(),
        ));
        let ui_state = Arc::new(UiState {
            pg: pg.clone(),
            writer: writer.clone(),
            sessions,
            wiki: Arc::new(StubWiki),
            crons,
            attachments: att.clone(),
            blobs: crate::api::test_support::blob_usecase(),
            secrets: crate::api::test_support::secrets_usecase(),
            boards: vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
        });
        let state = Arc::new(crate::api::http::AppState {
            mode: "test",
            wiki_db: None,
            gate_cookie: Some(Arc::new("oc_gate=test-hash".into())),
            login_password: None,
            web_login_limiter: Arc::new(crate::api::oauth::IpLimiter::new(
                10,
                900_000,
                Arc::new(crate::clock::SystemClock),
            )),
            ui: Some(ui_state),
            attachments: Some(att),
            oauth: None,
            analys_queue: None,
        });
        let app = crate::api::http::router(state);
        let mk = |title: &'static str| {
            let pg = pg.clone();
            async move {
                pg.create_issue("Задачи uwuwu", "uwuwu", title, "Тело.", None)
                    .await
                    .expect("create task")
            }
        };
        let post_close = |n: u64, body: serde_json::Value| {
            let app = app.clone();
            async move {
                app.oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/tasks/{n}/close"))
                        .header("cookie", "oc_gate=test-hash")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .expect("close service")
            }
        };
        // Без причины: отказ гарда молчаливого Done, статус цел.
        // #2608: can_close пускает только Todo/Wait/NA/Review — сид Todo.
        let bare = mk("Закрытие без причины #2497").await;
        pg.pool()
            .get()
            .await
            .expect("client")
            .execute(
                "UPDATE tasks SET status = 'Todo' WHERE number = $1",
                &[&(bare as i64)],
            )
            .await
            .expect("seed todo bare");
        let res = post_close(bare, json!({})).await;
        assert_eq!(
            res.status(),
            StatusCode::BAD_REQUEST,
            "close без причины — 400"
        );
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .expect("body close");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("#2497"), "тело несёт маркер рецепта: {text}");
        assert_eq!(
            pg.row_status("Задачи uwuwu", bare)
                .await
                .expect("status bare"),
            Some(uwuwu_domain::Status::Todo),
            "отказ до записи: строка осталась в Todo"
        );
        // С причиной модалки: явное отклонение проходит, причина
        // записана комментарием владельца.
        let reasoned = mk("Закрытие с причиной #2497").await;
        pg.pool()
            .get()
            .await
            .expect("client")
            .execute(
                "UPDATE tasks SET status = 'Todo' WHERE number = $1",
                &[&(reasoned as i64)],
            )
            .await
            .expect("seed todo reasoned");
        let res = post_close(reasoned, json!({ "reason": "дубль волны, причина #2497" })).await;
        assert_eq!(res.status(), StatusCode::OK, "close с причиной проходит");
        assert_eq!(
            pg.row_status("Задачи uwuwu", reasoned)
                .await
                .expect("status reasoned"),
            Some(uwuwu_domain::Status::Done)
        );
        let view = pg
            .read_issue("Задачи uwuwu", reasoned)
            .await
            .expect("read_issue reasoned");
        assert!(
            view.comments
                .iter()
                .any(|c| c.body.contains("причина #2497")),
            "причина модалки записана комментарием: {:?}",
            view.comments.iter().map(|c| &c.body).collect::<Vec<_>>()
        );
    }
    .await;
    if let Ok(admin) = crate::db::open_pool(&url) {
        if let Ok(client) = admin.get().await {
            let _ = client
                .execute(
                    &format!("DROP DATABASE IF EXISTS \"{dbname}\" WITH (FORCE)"),
                    &[],
                )
                .await;
        }
    }
}
