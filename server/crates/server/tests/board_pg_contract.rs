#![allow(dead_code)]
//! PG-контракт доски задач (#1531 С2): CRUD поверх портов на живом
//! PostgreSQL (docker pgvector через ops/pg-test.sh). Модули зеркалятся
//! по #[path] — крейт бинарный, как у вики-тестов #2216.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use board::inner::PostgresBoard;
use uwuwu_domain::{Depth, Slot, Status};
use uwuwu_usecase::{CleanBoardRepo, GoalsRepo, IssueFieldStore, TaskBoardRepo};

async fn pg_board(label: &str) -> Option<(PostgresBoard, deadpool_postgres::Pool, String, String)> {
    let url = match std::env::var("TEST_DATABASE_URL") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            if std::env::var_os("CI").is_some() {
                panic!("TEST_DATABASE_URL обязателен под CI (PG-тесты #1531)");
            }
            eprintln!("SKIP: TEST_DATABASE_URL не задан — тест доски «{label}» пропущен");
            return None;
        }
    };
    assert!(
        url.contains("localhost") || url.contains("127.0.0.1"),
        "TEST_DATABASE_URL обязан быть локальным"
    );
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dbname = format!("uwuwu_b_{label}_{}_{nanos}", std::process::id());
    let admin = db::open_pool(&url).expect("admin pool");
    {
        let client = admin.get().await.expect("admin client");
        client
            .execute(&format!("CREATE DATABASE \"{dbname}\""), &[])
            .await
            .expect("create test database");
    }
    admin.close();
    let test_url = replace_dbname(&url, &dbname);
    db::migrations::migrate(&test_url).await.expect("миграции");
    let pool = db::open_pool(&test_url).expect("test pool");
    let board = PostgresBoard::new(
        pool.clone(),
        vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
    );
    Some((board, pool, dbname, url))
}

fn replace_dbname(url: &str, dbname: &str) -> String {
    let (base, query) = match url.find('?') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    match base.rfind('/') {
        Some(i) => format!("{}/{dbname}{query}", &base[..i]),
        None => url.to_string(),
    }
}

async fn cleanup(pool: deadpool_postgres::Pool, dbname: String, admin_url: String) {
    pool.close();
    if let Ok(admin) = db::open_pool(&admin_url) {
        if let Ok(client) = admin.get().await {
            let _ = client
                .execute(
                    &format!("DROP DATABASE IF EXISTS \"{dbname}\" WITH (FORCE)"),
                    &[],
                )
                .await;
        }
        admin.close();
    }
}

#[tokio::test]
async fn board_crud_sessions_comments_body_goals() {
    let Some((board, pool, dbname, admin)) = pg_board("crud").await else {
        return;
    };
    let client = pool.get().await.expect("client");

    // create: глобальный номер, статус Analys, дубль тайтла запрещён
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Первая задача",
            "## Постановка\n\nТело.",
            Some("Feature"),
        )
        .await
        .expect("create");
    assert!(n > 0);
    assert!(board
        .create_issue("Задачи uwuwu", "uwuwu", "Первая задача", "x", None)
        .await
        .is_err());
    let rows = board.read_board("Задачи uwuwu").await.expect("board");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status(), Status::Analys);
    assert_eq!(rows[0].kind(), Some(uwuwu_domain::TaskType::Feature));

    // статус: подтверждён транзакцией, свежее чтение видит сразу
    let d = board
        .set_status("Задачи uwuwu", n, Status::InProgress)
        .await
        .expect("set_status");
    assert!(matches!(d, uwuwu_usecase::StatusDelivery::Confirmed { .. }));
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::InProgress)
    );

    // сессия dev видна и в Design-слоте (семья #1237)
    board
        .set_session("Задачи uwuwu", n, Slot::Dev, "ses_dev0001")
        .await
        .expect("claim");
    let f = board.issue_fields(n).await.expect("fields");
    assert_eq!(
        f.session(Slot::Dev).map(|s| s.as_str()),
        Some("ses_dev0001")
    );
    assert_eq!(
        f.session(Slot::Design).map(|s| s.as_str()),
        Some("ses_dev0001")
    );
    board
        .clear_session("Задачи uwuwu", n, Slot::Dev)
        .await
        .expect("clear");
    assert!(board
        .issue_fields(n)
        .await
        .expect("fields")
        .session(Slot::Dev)
        .is_none());

    // поля строки: приоритет/глубина round-trip через IssueFieldStore
    board
        .store(
            n,
            &[
                (uwuwu_usecase::F_PRIORITY, Some("high".into())),
                (uwuwu_usecase::F_DEPTH, Some("lite".into())),
            ],
        )
        .await
        .expect("store");
    let loaded = board.load(n).await.expect("load");
    assert_eq!(
        loaded.get(uwuwu_usecase::F_PRIORITY).map(|s| s.as_str()),
        Some("high")
    );
    assert_eq!(
        loaded.get(uwuwu_usecase::F_DEPTH).map(|s| s.as_str()),
        Some("lite")
    );
    assert_eq!(
        board.issue_fields(n).await.expect("fields").depth(),
        Depth::Lite
    );

    // комментарий: database_id и node_id, тело истории
    let posted = board
        .post_comment(n, "Первый комментарий")
        .await
        .expect("comment");
    assert!(posted.database_id.is_some() && !posted.node_id.is_empty());
    let card = board.read_issue("Задачи uwuwu", n).await.expect("card");
    assert_eq!(card.comments.len(), 1);
    assert_eq!(card.comments[0].body, "Первый комментарий");

    // тело: замена пишет ревизию, история видит после-образы
    board
        .replace_body(n, "## Постановка\n\nНовое тело.")
        .await
        .expect("body");
    let hist = board.body_edits(n, 0, 10).await.expect("history");
    assert_eq!(hist.total, 2, "create + replace");
    assert_eq!(hist.edits[0].after_body, "## Постановка\n\nНовое тело.");

    // закрытие: терминальная резолюция row_status и closed урок
    board.close_issue_ext(n, false).await.expect("close");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Done)
    );

    // clean: soft-delete сохраняет prev_status, restore возвращает
    let idx = board.fresh_index("Задачи uwuwu").await.expect("index");
    assert!(idx.contains_key(&n));
    board
        .remove_row("Задачи uwuwu", n, n)
        .await
        .expect("remove");
    board
        .restore_row("Задачи uwuwu", n, None)
        .await
        .expect("restore");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Done),
        "restore в prev_status"
    );

    // цели: открытая видна, закрытая — нет
    client
        .execute(
            "INSERT INTO goals (id, project, title, body, status) VALUES (42, 'uwuwu', 'Цель А', 'Суть цели.\nПодробности.', 'open'), (43, 'uwuwu', 'Цель Б', '', 'closed')",
            &[],
        )
        .await
        .expect("seed goals");
    let goals = board.open_goals("uwuwu").await.expect("goals");
    assert_eq!(goals.len(), 1);
    assert_eq!(goals[0].number, 42);
    assert_eq!(goals[0].gist, "Суть цели.");

    // журнал событий пишется мутациями
    let row = client
        .query_one(
            "SELECT count(*) FROM task_events WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("events");
    assert!(row.get::<_, i64>(0) >= 5);

    drop(client);
    cleanup(pool, dbname, admin).await;
}
