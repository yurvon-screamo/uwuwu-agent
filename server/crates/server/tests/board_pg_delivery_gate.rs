#![allow(dead_code)]
//! Пины гейта доставки ветки на PG-зеркале (#2610, S3): override в
//! Done и restore в Done с недоставленной веткой / Unknown-пробой
//! отказывают с маркером #2610 до UPDATE; PR-форма и не-Done цели
//! пробу не оплачивают. Основной путь судит usecase-пины.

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

/// #2610 UC-1 на override: Undelivered отказывает до UPDATE,
/// Delivered проводит, Unknown — fail-closed с причиной.
#[tokio::test]
async fn delivery_gate_refuses_override_done_undelivered() {
    let Some((board, pool, dbname, admin)) = pg_board("deliverygate").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let stub = ProbeStub::new(board::undelivered_probe());
    board.set_delivery_probe(stub.clone());
    let n = gated_row(&board, &client, "Гейт доставки override").await;
    let err = board
        .override_status(n, Status::Done, "owner")
        .await
        .expect_err("override в Done недоставленной ветки отказывается")
        .to_string();
    assert!(err.contains("#2610"), "маркер гейта: {err}");
    assert!(err.contains("ahead=1"), "ahead назван: {err}");
    assert!(err.contains("work/task-2208"), "ветка названа: {err}");
    assert_eq!(st(&board, n).await, Some(Status::Analys), "отказ до UPDATE");
    assert_eq!(
        stub.calls(),
        vec![("Задачи uwuwu".to_string(), "work/task-2208".to_string())],
        "проба ровно одна с доской из маппинга проекта"
    );
    stub.set(BranchDelivery::Delivered);
    assert_eq!(
        board
            .override_status(n, Status::Done, "owner")
            .await
            .expect("Delivered проводит override в Done"),
        board::inner::Repair::Done
    );
    let m = gated_row(&board, &client, "Гейт доставки override unknown").await;
    stub.set(BranchDelivery::Unknown {
        reason: "fetch".to_string(),
    });
    let err = board
        .override_status(m, Status::Done, "owner")
        .await
        .expect_err("Unknown-проба отказывает fail-closed")
        .to_string();
    assert!(err.contains("#2610"), "маркер гейта: {err}");
    assert!(err.contains("fetch"), "причина пробы названа: {err}");
    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// #2610: PR-форма проходит без пробы даже при Undelivered стабе.
#[tokio::test]
async fn delivery_gate_pull_form_skips_probe_on_override() {
    let Some((board, pool, dbname, admin)) = pg_board("deliverypull").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let stub = ProbeStub::new(board::undelivered_probe());
    board.set_delivery_probe(stub.clone());
    let n = gated_row(&board, &client, "Гейт доставки PR-форма").await;
    sql(
        &client,
        "UPDATE tasks SET pr_url = 'https://github.com/o/r/pull/7' WHERE number = $1",
        n,
    )
    .await;
    assert_eq!(
        board
            .override_status(n, Status::Done, "owner")
            .await
            .expect("PR-форма проходит без пробы"),
        board::inner::Repair::Done
    );
    assert!(stub.calls().is_empty(), "проба не звалась на PR-форме");
    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// #2610: проба не подключена — Unknown fail-closed с причиной.
#[tokio::test]
async fn delivery_gate_unwired_probe_refuses_override() {
    let Some((board, pool, dbname, admin)) = pg_board("deliveryunwired").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let n = gated_row(&board, &client, "Гейт доставки без пробы").await;
    let err = board
        .override_status(n, Status::Done, "owner")
        .await
        .expect_err("без подключённой пробы override отказывается")
        .to_string();
    assert!(err.contains("#2610"), "маркер гейта: {err}");
    assert!(err.contains("not wired"), "причина названа: {err}");
    assert_eq!(
        st(&board, n).await,
        Some(Status::Analys),
        "строка не закрыта"
    );
    drop(client);
    cleanup(pool, dbname, admin).await;
}
