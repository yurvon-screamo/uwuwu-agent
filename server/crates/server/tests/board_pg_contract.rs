#![allow(dead_code)]
//! PG-контракт доски задач (#1531 С2): CRUD поверх портов на живом
//! PostgreSQL (docker pgvector через ops/pg-test.sh). Модули зеркалятся
//! по #[path] — крейт бинарный, как у вики-тестов #2216.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use uwuwu_domain::{Depth, Slot, Status};
use uwuwu_usecase::{CleanBoardRepo, GoalsRepo, IssueFieldStore, TaskBoardRepo};

use board::{cleanup, pg_board};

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

    // Ремонтный набор (ревью раунд 2): override синхронизирует closed_at,
    // двойное удаление и restore живой строки — громкие гарды, журнал с актором.
    let st = board
        .override_status(n, Status::InProgress, "owner")
        .await
        .expect("override reopen");
    assert_eq!(st, board::inner::Repair::Done);
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::InProgress),
        "closed_at сброшен override: row_status больше не врёт Done"
    );
    let del1 = board.soft_delete(n, "owner").await.expect("soft delete");
    assert_eq!(del1, board::inner::Repair::Done);
    let del2 = board.soft_delete(n, "owner").await.expect("second delete");
    assert_eq!(del2, board::inner::Repair::AlreadyDeleted);
    let prev: Option<String> = client
        .query_one(
            "SELECT prev_status FROM tasks WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("prev row")
        .get(0);
    assert_eq!(
        prev.as_deref(),
        Some("In Progress"),
        "prev_status не затёрт"
    );
    let wrong = board
        .restore_row_repair(424242, "owner")
        .await
        .expect("restore missing");
    assert_eq!(wrong, board::inner::Repair::NotFound);

    // post_comment_as: актор владельца в строке комментария и журнале;
    // reply_to чужой задачи — громкий отказ.
    let posted2 = board
        .post_comment_as(n, "Комментарий владельца", "owner", None)
        .await
        .expect("owner comment");
    let actor_row = client
        .query_one(
            "SELECT actor_kind FROM task_comments WHERE id = $1",
            &[&(posted2.database_id.unwrap() as i64)],
        )
        .await
        .expect("comment row");
    assert_eq!(actor_row.get::<_, String>(0), "owner");
    assert!(board
        .post_comment_as(n, "x", "owner", Some(999_999_999))
        .await
        .is_err());

    // Цели: последовательность не сталкивает проекты (Common-4).
    let g1 = board
        .create_goal("uwuwu", "Цель UI", "", "open")
        .await
        .expect("goal1");
    let g2 = board
        .create_goal("demo", "Цель demo", "", "open")
        .await
        .expect("goal2");
    assert_ne!(g1, g2);
    assert!(!board
        .edit_goal(987654321, Some("x"), None, None)
        .await
        .expect("edit missing"));
    assert!(!board.delete_goal(987654321).await.expect("delete missing"));

    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// Пин тестера (#1531, ревью тестов): пустой и пробельный комментарий не
/// принимаются ни одним входом адаптера — ни `post_comment_as` (REST-путь
/// владельца), ни `post_comment` (MCP-путь). Отклонение обязано быть до
/// вставки: счётчики комментариев и событий задачи не меняются. Красный
/// до фикса валидации в адаптере; фикс только в REST-обработчике пин не пройдёт.
#[tokio::test]
async fn empty_comment_rejected_by_both_adapter_entries() {
    let Some((board, pool, dbname, admin)) = pg_board("empty-comment").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Задача для пустых комментариев",
            "Тело.",
            None,
        )
        .await
        .expect("create");

    async fn counts(client: &deadpool_postgres::Object, n: u64) -> (i64, i64) {
        let comments = client
            .query_one(
                "SELECT count(*) FROM task_comments WHERE number = $1",
                &[&(n as i64)],
            )
            .await
            .expect("comments count")
            .get::<_, i64>(0);
        let events = client
            .query_one(
                "SELECT count(*) FROM task_events WHERE number = $1",
                &[&(n as i64)],
            )
            .await
            .expect("events count")
            .get::<_, i64>(0);
        (comments, events)
    }

    let before = counts(&client, n).await;
    assert!(
        board.post_comment_as(n, "", "owner", None).await.is_err(),
        "post_comment_as: пустой комментарий обязан отклоняться"
    );
    assert!(
        board
            .post_comment_as(n, "   ", "owner", None)
            .await
            .is_err(),
        "post_comment_as: пробельный комментарий обязан отклоняться"
    );
    assert!(
        board.post_comment(n, "").await.is_err(),
        "post_comment: пустой комментарий обязан отклоняться"
    );
    assert!(
        board.post_comment(n, "   ").await.is_err(),
        "post_comment: пробельный комментарий обязан отклоняться"
    );
    assert_eq!(
        counts(&client, n).await,
        before,
        "отклонённые комментарии не должны писать ни строку комментария, ни событие журнала"
    );

    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// Пин тестера (#1531 delta): импорт закрытой задачи с комментарием —
/// обе параметрические ветки импорта (момент закрытия и метка комментария)
/// обязаны писаться без ошибки типов. Красный до фикса типов в import_task
/// (WrongType Float8, живой прогон тестера раунда fail-цикла).
#[tokio::test]
async fn import_closed_task_with_comment_writes_closed_at() {
    let Some((board, pool, dbname, admin)) = pg_board("import-closed").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Импортируемая закрытая задача",
            "Тело импорта.",
            Some("Feature"),
        )
        .await
        .expect("create");
    board
        .post_comment_as(n, "Исторический комментарий", "agent", None)
        .await
        .expect("seed comment");

    let mut task =
        uwuwu_domain::Task::new(n, "Импортируемая закрытая задача".to_string(), Status::Done);
    task.set_closed_at(1_797_000_000_000);
    let (mut rt, mut rc, mut rs) = (0usize, 0usize, 0usize);
    board::inner::import_task::import_task(
        &pool,
        &board,
        "uwuwu",
        "Задачи uwuwu",
        &task,
        false,
        &mut rt,
        &mut rc,
        &mut rs,
    )
    .await
    .expect("import closed task");

    let row = client
        .query_one(
            "SELECT closed_at IS NOT NULL FROM tasks WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("task row");
    assert!(
        row.get::<_, bool>(0),
        "closed_at обязан записаться импортом"
    );
    let comments = client
        .query_one(
            "SELECT count(*) FROM task_comments WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("comments")
        .get::<_, i64>(0);
    assert!(comments >= 1, "комментарий задачи обязан импортироваться");

    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// Пин тестера (#1531, второй fail-цикл): импорт режет нулевой байт из
/// текстов до вставки в PostgreSQL. До фикса импорт падал целиком на живых
/// данных хаба (E22021). Швы: сама санитизация и заголовок задачи через
/// настоящий import_task (заголовок идёт из объекта Task, не из PG).
#[tokio::test]
async fn import_sanitizes_nul_from_texts() {
    use board::inner::import_task::pg_text;
    assert_eq!(pg_text("a\0b\0c"), "abc");
    assert_eq!(pg_text("обычный текст"), "обычный текст");
    assert_eq!(pg_text(""), "");

    let Some((board, pool, dbname, admin)) = pg_board("import-nul").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Чистое имя для сида",
            "Тело.",
            Some("Feature"),
        )
        .await
        .expect("create");

    let mut task = uwuwu_domain::Task::new(n, "Заголовок\0с нулём".to_string(), Status::Done);
    task.set_closed_at(1_797_000_000_000);
    let (mut rt, mut rc, mut rs) = (0usize, 0usize, 0usize);
    board::inner::import_task::import_task(
        &pool,
        &board,
        "uwuwu",
        "Задачи uwuwu",
        &task,
        false,
        &mut rt,
        &mut rc,
        &mut rs,
    )
    .await
    .expect("import task with NUL title");

    let row = client
        .query_one("SELECT title FROM tasks WHERE number = $1", &[&(n as i64)])
        .await
        .expect("task row");
    let title = row.get::<_, String>(0);
    assert!(!title.contains('\0'), "NUL обязан быть вырезан до вставки");
    assert_eq!(title, "Заголовокс нулём");

    drop(client);
    cleanup(pool, dbname, admin).await;
}
