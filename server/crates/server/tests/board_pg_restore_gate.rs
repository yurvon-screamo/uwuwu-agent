#![allow(dead_code)]
//! Пины гейта доставки на restore (#2610, S3): restore удалённой
//! Done-строки при Undelivered/Unknown отказывает и оставляет
//! строку Deleted; restore в не-Done пробу не оплачивает.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use board::{cleanup, pg_board, ProbeStub};
use uwuwu_domain::Status;
use uwuwu_usecase::{BranchDelivery, TaskBoardRepo};

type Board = board::PostgresBoard;

async fn sql(client: &deadpool_postgres::Client, query: &str, n: u64) {
    client
        .execute(query, &[&(n as i64)])
        .await
        .expect("arrange sql");
}

async fn st(board: &Board, n: u64) -> Option<Status> {
    board.row_status("Задачи uwuwu", n).await.expect("status")
}

/// Фикстура #2208 на PG: ветка + не-PR PR-ячейка (ран дашборда).
async fn gated_row(board: &Board, client: &deadpool_postgres::Client, title: &str) -> u64 {
    let n = board
        .create_issue("Задачи uwuwu", "uwuwu", title, "Тело.", None)
        .await
        .expect("create gated row");
    sql(
        client,
        "UPDATE tasks SET branch = 'work/task-2208', \
         pr_url = 'https://dash.example/run/1' WHERE number = $1",
        n,
    )
    .await;
    n
}

/// #2610 (контракт раунда 2): restore в Done при Undelivered и при
/// Unknown отказывает, строка остаётся Deleted; Delivered проводит.
#[tokio::test]
async fn delivery_gate_refuses_restore_to_done() {
    let Some((board, pool, dbname, admin)) = pg_board("deliveryrestore").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let stub = ProbeStub::new(board::undelivered_probe());
    board.set_delivery_probe(stub.clone());
    let n = gated_row(&board, &client, "Гейт доставки restore").await;
    sql(
        &client,
        "UPDATE tasks SET status = 'Done', closed_at = now() WHERE number = $1",
        n,
    )
    .await;
    assert_eq!(
        board.soft_delete(n, "owner").await.expect("soft delete"),
        board::inner::Repair::Done
    );
    let err = board
        .restore_row_repair(n, "owner")
        .await
        .expect_err("restore в Done с недоставленной веткой отказывается")
        .to_string();
    assert!(err.contains("#2610"), "маркер гейта: {err}");
    assert!(err.contains("ahead=1"), "ahead назван: {err}");
    assert_eq!(
        st(&board, n).await,
        Some(Status::Deleted),
        "остаётся Deleted"
    );
    stub.set(BranchDelivery::Unknown {
        reason: "fetch".to_string(),
    });
    let err = board
        .restore_row_repair(n, "owner")
        .await
        .expect_err("restore в Done с Unknown-пробой отказывается")
        .to_string();
    assert!(err.contains("#2610"), "маркер гейта: {err}");
    assert!(err.contains("fetch"), "причина пробы названа: {err}");
    assert_eq!(
        st(&board, n).await,
        Some(Status::Deleted),
        "остаётся Deleted"
    );
    stub.set(BranchDelivery::Delivered);
    assert_eq!(
        board
            .restore_row_repair(n, "owner")
            .await
            .expect("Delivered проводит restore в Done"),
        board::inner::Repair::Done
    );
    assert_eq!(st(&board, n).await, Some(Status::Done));
    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// #2610: restore в не-Done гейт не зовёт (проба не оплачивается).
#[tokio::test]
async fn delivery_gate_restore_to_todo_skips_probe() {
    let Some((board, pool, dbname, admin)) = pg_board("deliverytod").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let stub = ProbeStub::new(board::undelivered_probe());
    board.set_delivery_probe(stub.clone());
    let n = gated_row(&board, &client, "Гейт доставки restore todo").await;
    sql(
        &client,
        "UPDATE tasks SET status = 'Todo' WHERE number = $1",
        n,
    )
    .await;
    board.soft_delete(n, "owner").await.expect("soft delete");
    assert_eq!(
        board
            .restore_row_repair(n, "owner")
            .await
            .expect("restore в Todo проходит"),
        board::inner::Repair::Done
    );
    assert!(
        stub.calls().is_empty(),
        "проба не звалась на restore в Todo"
    );
    drop(client);
    cleanup(pool, dbname, admin).await;
}
