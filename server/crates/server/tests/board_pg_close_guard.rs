#![allow(dead_code)]
//! Пины гарда молчаливого Done на прямой записи PG-адаптера (#2497):
//! override_status в Done пустой pre-dev строки отказывается до
//! UPDATE; основной путь (usecase `close`) судят unit-пины usecase.
//! Портовая `w_close_issue_ext` адаптером не судится: её единственный
//! прод-вызывающий — usecase `close` под гардом, а флаг отклонения
//! адаптер записывает в событие close (видимость отклонения).

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use board::{cleanup, pg_board};
use uwuwu_domain::Status;
use uwuwu_usecase::TaskBoardRepo;

#[tokio::test]
async fn close_guard_covers_override_done() {
    let Some((board, pool, dbname, admin)) = pg_board("closeguard").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Гард молчаливого Done",
            "Тело.",
            None,
        )
        .await
        .expect("create");
    // Пустая тройка (нет PR/Branch/результата): override в Done —
    // отказ с маркером, статус цел.
    let err = board
        .override_status(n, Status::Done, "owner")
        .await
        .expect_err("override в Done пустой строки отказывается");
    assert!(err.to_string().contains("#2497"), "рецепт назван: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Analys),
        "отказ до UPDATE — статус не сменён"
    );
    // Заполненный результат проводит прежним путём.
    client
        .execute(
            "UPDATE tasks SET result = 'готово' WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange result");
    assert_eq!(
        board
            .override_status(n, Status::Done, "owner")
            .await
            .expect("override с результатом проходит"),
        board::inner::Repair::Done
    );
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Done)
    );
    // Идемпотентный Done поверх Done не судится даже при пустой тройке.
    client
        .execute(
            "UPDATE tasks SET result = '' WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange empty result on done");
    assert_eq!(
        board
            .override_status(n, Status::Done, "owner")
            .await
            .expect("повторный override в Done не судится"),
        board::inner::Repair::Done
    );
    // Заполненная ветка проводит закрытие без результата (#2497);
    // с гейтом #2610 это — ветка с Delivered-пробой (без подключённой
    // пробы ветка-строка fail-closed в Unknown, пины ниже).
    board.set_delivery_probe(board::ProbeStub::new(
        uwuwu_usecase::BranchDelivery::Delivered,
    ));
    let m = board
        .create_issue("Задачи uwuwu", "uwuwu", "Гард Done ветка", "Тело.", None)
        .await
        .expect("create 2");
    client
        .execute(
            "UPDATE tasks SET branch = 'work/task-x' WHERE number = $1",
            &[&(m as i64)],
        )
        .await
        .expect("arrange branch");
    assert_eq!(
        board
            .override_status(m, Status::Done, "owner")
            .await
            .expect("override с веткой проходит"),
        board::inner::Repair::Done
    );
    // Флаг отклонения виден в журнале close (#2497).
    let k = board
        .create_issue("Задачи uwuwu", "uwuwu", "Гард Done событие", "Тело.", None)
        .await
        .expect("create 3");
    board
        .close_issue_ext(k, true)
        .await
        .expect("порт close с отклонением");
    let row = client
        .query_one(
            "SELECT payload::text AS p FROM task_events WHERE number = $1 AND op = 'close' ORDER BY id DESC LIMIT 1",
            &[&(k as i64)],
        )
        .await
        .expect("event row");
    let payload: String = row.get("p");
    assert!(
        payload.contains("\"not_planned\": true"),
        "отклонение записано в событие: {payload}"
    );
    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// Мусорные ячейки — пустая тройка (пин tester #2497, Low тест-ревью:
/// отдельный тест со своим именем): непарсящие PR-ячейка и Branch
/// закрытие не узаконивают; валидная PR-ячейка проводит прежним путём.
#[tokio::test]
async fn close_guard_refuses_override_done_with_garbage_cells() {
    let Some((board, pool, dbname, admin)) = pg_board("closegarbage").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let g = board
        .create_issue("Задачи uwuwu", "uwuwu", "Гард Done мусор", "Тело.", None)
        .await
        .expect("create garbage");
    client
        .execute(
            "UPDATE tasks SET pr_url = 'не ссылка', branch = 'bad branch' WHERE number = $1",
            &[&(g as i64)],
        )
        .await
        .expect("arrange garbage cells");
    let err = board
        .override_status(g, Status::Done, "owner")
        .await
        .expect_err("override с мусорными ячейками отказывается");
    assert!(err.to_string().contains("#2497"), "рецепт назван: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", g).await.expect("status"),
        Some(Status::Analys),
        "отказ до UPDATE — статус не сменён"
    );
    client
        .execute(
            "UPDATE tasks SET pr_url = 'https://github.com/yurvon-screamo/uwuwu-agent/pull/1' WHERE number = $1",
            &[&(g as i64)],
        )
        .await
        .expect("arrange valid pr");
    assert_eq!(
        board
            .override_status(g, Status::Done, "owner")
            .await
            .expect("override с валидной PR-ячейкой проходит"),
        board::inner::Repair::Done
    );
    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// Пробельный результат — пустой результат (Low тест-ревью #2497):
/// trim результата на адаптере ничем не защищён — снятие trim
/// молча пропустит пробельный результат; этот кейс краснеет.
#[tokio::test]
async fn close_guard_refuses_override_done_with_whitespace_result() {
    let Some((board, pool, dbname, admin)) = pg_board("closewsresult").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let w = board
        .create_issue("Задачи uwuwu", "uwuwu", "Гард Done пробелы", "Тело.", None)
        .await
        .expect("create whitespace");
    client
        .execute(
            "UPDATE tasks SET result = '  \t ' WHERE number = $1",
            &[&(w as i64)],
        )
        .await
        .expect("arrange whitespace result");
    let err = board
        .override_status(w, Status::Done, "owner")
        .await
        .expect_err("override с пробельным результатом отказывается");
    assert!(err.to_string().contains("#2497"), "рецепт назван: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", w).await.expect("status"),
        Some(Status::Analys),
        "отказ до UPDATE — статус не сменён"
    );
    drop(client);
    cleanup(pool, dbname, admin).await;
}
