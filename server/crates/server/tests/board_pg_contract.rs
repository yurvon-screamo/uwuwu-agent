#![allow(dead_code)]
//! PG-контракт доски задач (#1531 С2): CRUD поверх портов на живом
//! PostgreSQL (docker pgvector через ops/pg-test.sh). Модули зеркалятся
//! по #[path] — крейт бинарный, как у вики-тестов #2216.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use uwuwu_domain::{Depth, Slot, Status};
use uwuwu_usecase::{CommentChannel, GoalsRepo, IssueFieldStore, IssueIndexSource, TaskBoardRepo};

use board::{cleanup, pg_board, pg_board_at};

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

/// Пин wakeup (#2348 С5): каждая мутация доски после Ok оставляет готовый
/// TickWait::Woken на общем TickWakeup; plain-коммиты целей и мутации под
/// актором tick — Timeout (сигнал не поставлен). Clean-контур
/// (remove_row/restore_row) снесён кат-овером #2349 — его сайтов здесь нет.
#[tokio::test]
async fn board_mutations_wake_tick_but_goals_and_tick_actor_do_not() {
    let Some((board, pool, dbname, admin)) = pg_board("wakeup").await else {
        return;
    };
    use board::inner::wakeup::{TickWait, TickWakeup};
    use std::time::Duration;
    let wake = TickWakeup::new();
    let board = board.with_wakeup(wake.clone());
    let zero = Duration::ZERO;
    assert_eq!(wake.wait(zero).await, TickWait::Timeout, "свежая доска");

    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Задача wakeup",
            "## Постановка\n\nТело.",
            None,
        )
        .await
        .expect("create");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "create_issue");

    board
        .set_status("Задачи uwuwu", n, Status::InProgress)
        .await
        .expect("set_status");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "set_status");

    board
        .set_session("Задачи uwuwu", n, Slot::Dev, "ses_wake0001")
        .await
        .expect("set_session");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "set_session");

    board
        .clear_session("Задачи uwuwu", n, Slot::Dev)
        .await
        .expect("clear_session");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "clear_session");

    board
        .set_board_cells("Задачи uwuwu", n, Some("high"), None, None, None, None)
        .await
        .expect("set_board_cells");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "set_board_cells");

    board
        .store_impl(n, &[("Сессия dev", Some("ses_wake0002".to_string()))])
        .await
        .expect("store_impl");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "store_impl");

    board
        .post_comment(n, "Комментарий wakeup")
        .await
        .expect("comment");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "post_comment");

    let branch = uwuwu_domain::BranchName::parse("feat/wake").expect("branch");
    board
        .set_branch("Задачи uwuwu", n, &branch)
        .await
        .expect("set_branch");
    assert_eq!(
        wake.wait(zero).await,
        TickWait::Woken,
        "set_branch (update_col)"
    );

    board
        .replace_body(n, "## Постановка\n\nНовое тело.")
        .await
        .expect("replace_body");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "replace_body");

    board
        .create_goal("uwuwu", "Цель wakeup", "", "open")
        .await
        .expect("goal");
    assert_eq!(
        wake.wait(zero).await,
        TickWait::Timeout,
        "цели: plain commit без сигнала"
    );

    board::inner::scoped_actor("tick", board.set_status("Задачи uwuwu", n, Status::Todo))
        .await
        .expect("tick set_status");
    assert_eq!(
        wake.wait(zero).await,
        TickWait::Timeout,
        "своя мутация тика не будит"
    );

    board.close_issue_ext(n, false).await.expect("close");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "close_issue_ext");

    board
        .override_status(n, Status::InProgress, "owner")
        .await
        .expect("override");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "override_status");

    board.soft_delete(n, "owner").await.expect("soft_delete");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "soft_delete");

    board
        .restore_row_repair(n, "owner")
        .await
        .expect("restore_row_repair");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "restore_row_repair");

    // Подготовка reopen_row: строка снова Done (сайт close запинен выше,
    // вызов — только установка состояния, не покрытие).
    board.close_issue_ext(n, false).await.expect("close 2");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "close_issue_ext 2");
    board.reopen_row(n, "owner").await.expect("reopen_row");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "reopen_row");

    board
        .post_comment_as(n, "Комментарий владельца", "owner", None)
        .await
        .expect("post_comment_as");
    assert_eq!(wake.wait(zero).await, TickWait::Woken, "post_comment_as");

    cleanup(pool, dbname, admin).await;
}

/// Пин источника pending-комментариев (uwuwu#2367): только без слага
/// в search_meta, новейшие первыми, limit соблюдён, поля шапки мапятся.
#[tokio::test]
async fn pending_issue_comments_only_unindexed_newest_first() {
    let Some((board, pool, dbname, admin)) = pg_board("pending-comments").await else {
        return;
    };
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Задача для pending",
            "Тело.",
            Some("Feature"),
        )
        .await
        .expect("create");
    let first = board.post_comment(n, "Первый").await.expect("c1");
    let second = board.post_comment(n, "Второй").await.expect("c2");
    let (id1, id2) = (
        first.database_id.expect("id1") as i64,
        second.database_id.expect("id2") as i64,
    );

    let pending = board.pending_issue_comments(10).await.expect("pending all");
    let ids: Vec<i64> = pending.iter().map(|c| c.comment_id).collect();
    assert_eq!(ids, vec![id2, id1], "новейшие первыми");
    assert_eq!(pending[0].number, n);
    assert_eq!(pending[0].actor_kind, "agent");
    assert_eq!(pending[0].actor_ref, None);
    assert!(!pending[0].created_day.is_empty(), "день UTC заполнен");
    // Формат дня пинится точно (Low ревью кода): YYYY-MM-DD из UTC-конверсии.
    let client = pool.get().await.expect("client");
    let day: String = client
        .query_one(
            "SELECT to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') FROM task_comments WHERE id = $1",
            &[&id2],
        )
        .await
        .expect("sql day")
        .get(0);
    assert_eq!(
        pending[0].created_day, day,
        "created_day == SQL to_char в UTC"
    );
    assert_eq!(day.len(), 10, "шаблон YYYY-MM-DD: {day}");
    assert!(
        day.as_bytes()[4] == b'-' && day.as_bytes()[7] == b'-',
        "разделители: {day}"
    );

    let one = board
        .pending_issue_comments(1)
        .await
        .expect("pending limit");
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].comment_id, id2);

    // Слаг новейшего в search_meta — он выпадает из pending.
    let client = pool.get().await.expect("client");
    client
        .execute(
            "INSERT INTO search_meta (slug, doc_hash) VALUES ($1, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')",
            &[&format!("task-{n}-c{id2}")],
        )
        .await
        .expect("meta");
    let rest = board
        .pending_issue_comments(10)
        .await
        .expect("pending rest");
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].comment_id, id1);

    cleanup(pool, dbname, admin).await;
}

#[tokio::test]
async fn body_split_into_postanovka_and_itog_columns() {
    let Some((board, pool, dbname, admin)) = pg_board("split").await else {
        return;
    };
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Сплит тела",
            "## Итог\n\nГотовый результат.\n\n## Постановка\n\nВходной текст.\n",
            None,
        )
        .await
        .expect("create");
    let client = pool.get().await.expect("client");
    let row = client
        .query_one(
            "SELECT statement, result FROM tasks WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("row");
    let statement: String = row.get("statement");
    let result: String = row.get("result");
    assert_eq!(result.trim(), "Готовый результат.");
    assert!(
        statement.contains("Входной текст.") && !statement.contains("## Итог"),
        "statement={statement:?}"
    );
    let view = board.read_issue("Задачи uwuwu", n).await.expect("view");
    assert_eq!(view.result.trim(), "Готовый результат.");
    assert!(view.statement.contains("Входной текст."));
    assert!(
        view.body.starts_with("## Итог"),
        "composed body: {}",
        view.body
    );

    board
        .replace_body(
            n,
            "## Постановка\n\nНовый вход.\n\n## Итог\n\nНовый результат.\n",
        )
        .await
        .expect("replace");
    let view = board.read_issue("Задачи uwuwu", n).await.expect("view2");
    assert_eq!(view.result.trim(), "Новый результат.");
    assert!(view.statement.contains("Новый вход."));

    cleanup(pool, dbname, admin).await;
}

#[tokio::test]
async fn prev_status_tracks_needs_attention_source() {
    let Some((board, pool, dbname, admin)) = pg_board("prevsrc").await else {
        return;
    };
    let n = board
        .create_issue("Задачи uwuwu", "uwuwu", "Источник NA", "текст", None)
        .await
        .expect("create");
    board
        .set_status("Задачи uwuwu", n, Status::Testing)
        .await
        .expect("to testing");
    board
        .set_status("Задачи uwuwu", n, Status::NeedsAttention)
        .await
        .expect("to na");
    let client = pool.get().await.expect("client");
    let prev: Option<String> = client
        .query_one(
            "SELECT prev_status FROM tasks WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("row")
        .get("prev_status");
    assert_eq!(
        prev.as_deref(),
        Some("Testing"),
        "вход в NA запоминает источник"
    );
    board
        .set_status("Задачи uwuwu", n, Status::Testing)
        .await
        .expect("back to testing");
    let client = pool.get().await.expect("client");
    let prev: Option<String> = client
        .query_one(
            "SELECT prev_status FROM tasks WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("row")
        .get("prev_status");
    assert_eq!(prev, None, "выход из NA сжигает источник");
    cleanup(pool, dbname, admin).await;
}

/// #2410: обычный переход статуса синхронизирует closed_at — уход из
/// Done чистит дату, иначе w_row_status читает строку как Done и гард
/// режет любой выход (репро расхождения status/closed_at).
#[tokio::test]
async fn closed_at_tracks_done_transitions() {
    let Some((board, pool, dbname, admin)) = pg_board("closedat").await else {
        return;
    };
    async fn has_closed(pool: &deadpool_postgres::Pool, n: u64) -> bool {
        let client = pool.get().await.expect("client");
        client
            .query_one(
                "SELECT (closed_at IS NOT NULL) AS h FROM tasks WHERE number = $1",
                &[&(n as i64)],
            )
            .await
            .expect("row")
            .get("h")
    }
    let n = board
        .create_issue("Задачи uwuwu", "uwuwu", "Закрытие и NA", "текст", None)
        .await
        .expect("create");
    board
        .set_status("Задачи uwuwu", n, Status::Done)
        .await
        .expect("to done");
    assert!(has_closed(&pool, n).await, "вход в Done ставит closed_at");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Done)
    );

    board
        .set_status("Задачи uwuwu", n, Status::NeedsAttention)
        .await
        .expect("to na");
    assert!(
        !has_closed(&pool, n).await,
        "уход из Done чистит closed_at (инвариант #2410)"
    );
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::NeedsAttention),
        "гард-чтение видит NA, а не форсит Done по старой дате"
    );

    // Restore из Deleted в Done сохраняет дату (prev=Done).
    board
        .set_status("Задачи uwuwu", n, Status::Done)
        .await
        .expect("done again");
    board.soft_delete(n, "owner").await.expect("soft delete");
    assert!(
        !has_closed(&pool, n).await,
        "soft_delete Done → Deleted чистит closed_at (инвариант #2495)"
    );
    board.restore_row_repair(n, "owner").await.expect("restore");
    assert!(
        has_closed(&pool, n).await,
        "restore в Done держит closed_at"
    );
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Done)
    );
    cleanup(pool, dbname, admin).await;
}

/// #2399 UC-4 (tester, дельта тест-ревью): PG-порт канального окна —
/// offset/limit считаются внутри канала прямым SQL носителя, total —
/// честное число канала. Несимметричные offset/limit ловят подмену
/// пары в SQL (LIMIT/OFFSET перепутаны — строки и счёт не сойдутся).
#[tokio::test]
async fn channel_window_on_pg_counts_offset_within_channel() {
    let Some((board, pool, dbname, admin)) = pg_board("channel-window").await else {
        return;
    };
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Канальные окна",
            "## Постановка\n\nТело.",
            Some("Feature"),
        )
        .await
        .expect("create");
    // Чередование каналов: dev1, test1, dev2, test2, dev3.
    for (body, channel) in [
        ("dev1", CommentChannel::Dev),
        ("test1", CommentChannel::Test),
        ("dev2", CommentChannel::Dev),
        ("test2", CommentChannel::Test),
        ("dev3", CommentChannel::Dev),
    ] {
        board
            .post_comment_in_channel(n, body, channel)
            .await
            .expect("коммент в канал");
    }
    // offset 1, limit 2 внутри dev: новейший dev3 сдвинут, окно по
    // возрастанию — dev1..dev2, total 3.
    let window = board
        .comments_window_channel(n, 1, 2, CommentChannel::Dev)
        .await
        .expect("окно канала");
    assert_eq!(window.total, 3, "честный total канала, не ленты");
    let bodies: Vec<&str> = window.comments.iter().map(|c| c.body.as_str()).collect();
    assert_eq!(
        bodies,
        ["dev1", "dev2"],
        "окно внутри канала по возрастанию"
    );
    assert!(
        window
            .comments
            .iter()
            .all(|c| c.channel == CommentChannel::Dev),
        "чужих каналов в окне нет: {:?}",
        window.comments
    );
    // offset за концом канала: пусто при честном total канала.
    let beyond = board
        .comments_window_channel(n, 3, 2, CommentChannel::Dev)
        .await
        .expect("окно за концом канала");
    assert_eq!(beyond.total, 3);
    assert!(
        beyond.comments.is_empty(),
        "окно за концом пусто: {:?}",
        beyond.comments
    );
    // Соседний канал не зависит от dev-окна: у test свои две строки.
    let test_window = board
        .comments_window_channel(n, 0, 1, CommentChannel::Test)
        .await
        .expect("окно test");
    assert_eq!(test_window.total, 2);
    assert_eq!(test_window.comments.len(), 1);
    assert_eq!(test_window.comments[0].body, "test2");
    cleanup(pool, dbname, admin).await;
}

/// #2399 (tester, дельта merges с вложениями): резолв канала
/// владельческого PG-порта post_comment_as_channel — явный канал
/// старше канала цели ответа, ответ без явного наследует цель,
/// без явного и ответа — вывод по актору (owner → user).
#[tokio::test]
async fn owner_comment_channel_resolution_on_pg() {
    let Some((board, pool, dbname, admin)) = pg_board("owner-channel").await else {
        return;
    };
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Канал владельца",
            "## Постановка\n\nТело.",
            Some("Feature"),
        )
        .await
        .expect("create");
    let dev = board
        .post_comment_in_channel(n, "цель dev", CommentChannel::Dev)
        .await
        .expect("dev-цель");
    let dev_id = dev.database_id.expect("id dev-цели") as i64;
    // Без явного канала и ответа: владелец — пользовательский.
    let plain = board
        .post_comment_as_channel(n, "без канала", "owner", None, None)
        .await
        .expect("owner без канала");
    assert_eq!(plain.channel, CommentChannel::User);
    // Ответ без явного канала наследует канал цели.
    let inherited = board
        .post_comment_as_channel(n, "ответ в тред", "owner", Some(dev_id), None)
        .await
        .expect("owner ответ");
    assert_eq!(inherited.channel, CommentChannel::Dev);
    // Явный канал старше канала цели ответа.
    let explicit = board
        .post_comment_as_channel(
            n,
            "явный test поверх dev-цели",
            "owner",
            Some(dev_id),
            Some(CommentChannel::Test),
        )
        .await
        .expect("owner явный");
    assert_eq!(explicit.channel, CommentChannel::Test);
    // Носитель подтверждает: строка лежит именно в явном канале.
    let win = board
        .comments_window_channel(n, 0, 5, CommentChannel::Test)
        .await
        .expect("окно test");
    assert_eq!(win.total, 1);
    assert_eq!(win.comments[0].body, "явный test поверх dev-цели");
    cleanup(pool, dbname, admin).await;
}

/// Фикстура расщеплённой строки (#2495): колонка — Needs attention с
/// resume-валидным источником, closed_at заполнен мимо писателей.
async fn seed_split_row(client: &deadpool_postgres::Object, number: i64, node: &str) {
    client
        .execute(
            "INSERT INTO tasks (number, project, title, status, prev_status, closed_at, statement, result) \
             VALUES ($1, 'uwuwu', $2, 'Needs attention', 'In Progress', now(), 'Тело фантомной строки', '')",
            &[&number, &format!("Фантом {number}")],
        )
        .await
        .expect("seed расщеплённой строки");
    client
        .execute(
            "INSERT INTO task_comments (node_id, number, actor_kind, body) VALUES ($1, $2, 'agent', 'Комментарий фантома')",
            &[&node, &number],
        )
        .await
        .expect("seed комментария");
}

/// Дорожка (а) #2495 на схеме V13: список и гард читают одну правду —
/// колонку status. До фикса w_row_status видел Done по дате и тест
/// краснел на row_status.
#[tokio::test]
async fn split_row_on_v13_board_and_guard_read_the_column() {
    let Some((board, pool, dbname, admin)) = pg_board_at("split-v13", Some(13)).await else {
        return;
    };
    let client = pool.get().await.expect("client");
    seed_split_row(&client, 2495101, "split-v13-c1").await;

    let rows = board.read_board("Задачи uwuwu").await.expect("board");
    assert_eq!(
        rows[0].status(),
        Status::NeedsAttention,
        "список показывает колонку"
    );
    assert_eq!(
        board
            .row_status("Задачи uwuwu", 2495101)
            .await
            .expect("guard read"),
        Some(Status::NeedsAttention),
        "гард читает ту же колонку, а не Done по дате"
    );

    cleanup(pool, dbname, admin).await;
}

/// Дорожка (б) #2495 на свежей V14: та же вставка отклоняется CHECK
/// по имени constraint — расщепление невозможно конструкцией носителя.
#[tokio::test]
async fn split_row_insert_is_rejected_by_check_on_fresh_v14() {
    let Some((_, pool, dbname, admin)) = pg_board("split-v14").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let err = client
        .execute(
            "INSERT INTO tasks (number, project, title, status, prev_status, closed_at, statement, result) \
             VALUES (2495102, 'uwuwu', 'Фантом 2495102', 'Needs attention', 'In Progress', now(), 'Тело', '')",
            &[],
        )
        .await
        .expect_err("CHECK обязан отклонить расщеплённую вставку");
    let message = err
        .as_db_error()
        .map(|e| e.message().to_string())
        .unwrap_or_else(|| err.to_string());
    assert!(
        message.contains("tasks_done_closed_at_invariant"),
        "отказ называет constraint: {message}"
    );

    cleanup(pool, dbname, admin).await;
}

/// No-op состояние тика для писателя канона на PG-доске (дорожка в):
/// гарду выхода из NA нужен только факт owner_answer, не стор.
struct NoopTickState;

impl uwuwu_usecase::TickStateStore for NoopTickState {
    fn last_comment_id_for(&self, _: &str, _: u64, _: Slot, _: &str) -> Option<String> {
        None
    }
    fn set_last_comment_id_for(&self, _: &str, _: u64, _: Slot, _: &str, _: &str) {}
    fn last_seen_status(&self, _: &str, _: u64) -> Option<Status> {
        None
    }
    fn set_last_seen_status(&self, _: &str, _: u64, _: Status) {}
    fn dreamer_mark(&self, _: &str) -> Option<uwuwu_usecase::DreamerMark> {
        None
    }
    fn mark_dreamer(&self, _: &str, _: uwuwu_usecase::DreamerMark) {}
    fn dreamer_session(&self, _: &str) -> Option<String> {
        None
    }
    fn link_dreamer_session(&self, _: &str, _: &str) {}
    fn prune_dreamer(&self, _: &std::collections::HashSet<String>, _: u64) {}
    fn last_spawn_ms(&self, _: &str, _: u64, _: Slot) -> Option<u64> {
        None
    }
    fn mark_spawn(&self, _: &str, _: u64, _: Slot, _: u64) {}
    fn clear_spawn_ms(&self, _: &str, _: u64, _: Slot) {}
    fn stall_ping(&self, _: &str, _: u64) -> Option<(Status, u64, u32)> {
        None
    }
    fn mark_stall_ping(&self, _: &str, _: u64, _: Status, _: u64) {}
    fn clear_stall(&self, _: &str, _: u64) {}
    fn lost_session(&self, _: &str, _: u64) -> Option<(Status, u32)> {
        None
    }
    fn mark_lost_session(&self, _: &str, _: u64, _: Status) {}
    fn clear_lost_session(&self, _: &str, _: u64) {}
    fn class_conflict_explained(&self, _: &str, _: u64) -> bool {
        false
    }
    fn set_class_conflict_explained(&self, _: &str, _: u64, _: bool) {}
    fn round_reentry_pending(&self, _: &str, _: u64) -> bool {
        false
    }
    fn set_round_reentry_pending(&self, _: &str, _: u64) {}
    fn clear_round_reentry_pending(&self, _: &str, _: u64) {}
    fn dev_boundary(&self, _: &str, _: u64) -> Option<(u32, bool)> {
        None
    }
    fn set_dev_boundary(&self, _: &str, _: u64, _: Option<(u32, bool)>) {}
    fn dev_resume(&self, _: &str, _: u64) -> Option<u32> {
        None
    }
    fn set_dev_resume(&self, _: &str, _: u64, _: Option<u32>) {}
    fn last_analys_ms(&self, _: &str, _: u64) -> Option<u64> {
        None
    }
    fn mark_analys_spawn(&self, _: &str, _: u64, _: u64) {}
    fn last_analys_review_ms(&self, _: &str, _: u64) -> Option<u64> {
        None
    }
    fn mark_analys_review_spawn(&self, _: &str, _: u64, _: u64) {}
    fn analys_loop(&self, _: &str, _: u64) -> Option<(Status, u32)> {
        None
    }
    fn set_analys_loop(&self, _: &str, _: u64, _: Status, _: u32) {}
    fn clear_analys_loop(&self, _: &str, _: u64) {}
    fn analys_review_loop(&self, _: &str, _: u64) -> Option<(Status, u32)> {
        None
    }
    fn set_analys_review_loop(&self, _: &str, _: u64, _: Status, _: u32) {}
    fn clear_analys_review_loop(&self, _: &str, _: u64) {}
    fn prune_analys_guards(&self, _: &std::collections::HashSet<String>) {}
    fn spawn_loop(&self, _: &str, _: u64, _: Slot) -> Option<(Status, u32)> {
        None
    }
    fn set_spawn_loop(&self, _: &str, _: u64, _: Slot, _: Status, _: u32) {}
    fn clear_spawn_loop(&self, _: &str, _: u64, _: Slot) {}
    fn reset_stale_spawn_loops(&self, _: &str, _: u64, _: Status) {}
    fn review_rounds(&self, _: &str, _: u64) -> u32 {
        0
    }
    fn set_review_rounds(&self, _: &str, _: u64, _: u32) {}
    fn review_verdict(&self, _: &str, _: u64) -> Option<uwuwu_domain::ReviewVerdict> {
        None
    }
    fn set_review_verdict(&self, _: &str, _: u64, _: Option<uwuwu_domain::ReviewVerdict>) {}
    fn own_comment(&self, _: &str) -> bool {
        false
    }
    fn mark_own_comment(&self, _: &str, _: u64) {}
    fn master_binding(&self, _: &str, _: &str) -> Option<(String, String, String)> {
        None
    }
    fn set_master_binding(&self, _: &str, _: &str, _: &str, _: &str, _: &str) {}
    fn master_compact_ms(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn set_master_compact_ms(&self, _: &str, _: &str, _: u64) {}
    fn prune_master_role(&self, _: &str, _: &std::collections::HashSet<String>) -> bool {
        false
    }
    fn save(&self) -> uwuwu_usecase::UsecaseResult<()> {
        Ok(())
    }
}

/// Фиксированные часы писателя канона: минуты эпохи достаточно гарду.
struct FixedClock;

impl uwuwu_usecase::Clock for FixedClock {
    fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
        uwuwu_domain::UtcMinute {
            minute_of_day: 0,
            weekday: 1,
        }
    }
    fn now_ms(&self) -> u64 {
        0
    }
}

/// Дорожка (в) #2495: заполненный апгрейд V13 → голова свипает
/// расщеплённую строку в колонку, выход из NA по owner_answer
/// проходит, тело и комментарии целы (NFT-1 без пересоздания).
#[tokio::test]
async fn filled_upgrade_to_v14_sweeps_split_row_and_owner_answer_exits() {
    let Some((board, pool, dbname, admin)) = pg_board_at("split-upgrade", Some(13)).await else {
        return;
    };
    let number = 2495103u64;
    {
        let client = pool.get().await.expect("client");
        seed_split_row(&client, number as i64, "split-upgrade-c1").await;
    }
    let test_url = board::replace_dbname(&admin, &dbname);
    db::migrations::migrate(&test_url)
        .await
        .expect("апгрейд до головы");

    let client = pool.get().await.expect("client");
    let row = client
        .query_one(
            "SELECT status, prev_status, (closed_at IS NOT NULL) AS h, statement FROM tasks WHERE number = $1",
            &[&(number as i64)],
        )
        .await
        .expect("строка после свипа");
    assert_eq!(row.get::<_, String>("status"), "Needs attention");
    assert_eq!(
        row.get::<_, Option<String>>("prev_status").as_deref(),
        Some("In Progress")
    );
    assert!(!row.get::<_, bool>("h"), "свип чистит дату у не-Done");
    assert_eq!(row.get::<_, String>("statement"), "Тело фантомной строки");
    let comments: i64 = client
        .query_one(
            "SELECT count(*) FROM task_comments WHERE number = $1",
            &[&(number as i64)],
        )
        .await
        .expect("комментарии")
        .get(0);
    assert_eq!(comments, 1, "комментарии целы");
    drop(client);

    let writer = uwuwu_usecase::TaskWriteUseCase {
        board: std::sync::Arc::new(board) as std::sync::Arc<dyn TaskBoardRepo>,
        fields: std::sync::Arc::new(board::inner::PostgresBoard::new(
            pool.clone(),
            vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
        )) as std::sync::Arc<dyn IssueFieldStore>,
        boards: vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
        clock: std::sync::Arc::new(FixedClock),
        state: std::sync::Arc::new(NoopTickState),
    };
    use uwuwu_usecase::TaskWriter;
    writer
        .edit(
            "uwuwu",
            number,
            uwuwu_usecase::TaskPatch {
                status: Some(Status::InProgress),
                owner_answer: Some("слово владельца: продолжать".into()),
                ..Default::default()
            },
        )
        .await
        .expect("выход из NA по owner_answer проходит");
    let client = pool.get().await.expect("client");
    let status: String = client
        .query_one(
            "SELECT status FROM tasks WHERE number = $1",
            &[&(number as i64)],
        )
        .await
        .expect("статус после выхода")
        .get(0);
    assert_eq!(status, "In Progress");

    cleanup(pool, dbname, admin).await;
}
