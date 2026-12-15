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
use std::sync::{Arc, Mutex};
use uwuwu_domain::Status;
use uwuwu_usecase::{BranchDelivery, TaskBoardRepo};

/// Фейковая проба доставки (#2610): исход переключается между
/// arrange-шагами теста, вызовы пишутся для пинов «проба не звалась».
struct ProbeStub {
    outcome: Arc<Mutex<BranchDelivery>>,
    calls: Arc<Mutex<Vec<(String, String)>>>,
}

impl ProbeStub {
    fn new(outcome: BranchDelivery) -> Arc<Self> {
        Arc::new(Self {
            outcome: Arc::new(Mutex::new(outcome)),
            calls: Arc::new(Mutex::new(Vec::new())),
        })
    }
    fn set(&self, outcome: BranchDelivery) {
        *self.outcome.lock().expect("outcome") = outcome;
    }
    fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().expect("calls").clone()
    }
}

#[async_trait::async_trait]
impl uwuwu_usecase::BranchDeliveryProbe for ProbeStub {
    async fn probe(&self, board: &str, branch: &str) -> BranchDelivery {
        self.calls
            .lock()
            .expect("calls")
            .push((board.to_string(), branch.to_string()));
        self.outcome.lock().expect("outcome").clone()
    }
}

fn undelivered() -> BranchDelivery {
    BranchDelivery::Undelivered {
        ahead: 1,
        form: "remote".to_string(),
        main: "master".to_string(),
    }
}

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
    board.set_delivery_probe(ProbeStub::new(BranchDelivery::Delivered));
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

// ===== Гейт доставки ветки на PG-зеркале (#2610, S3) =====

/// Фикстура #2208 на PG: ветка + не-PR PR-ячейка (ран дашборда).
async fn gated_row(
    board: &board::inner::PostgresBoard,
    client: &deadpool_postgres::Client,
    title: &str,
) -> u64 {
    let n = board
        .create_issue("Задачи uwuwu", "uwuwu", title, "Тело.", None)
        .await
        .expect("create gated row");
    client
        .execute(
            "UPDATE tasks SET branch = 'work/task-2208', \
             pr_url = 'https://dash.example/run/1' WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange branch + artifact pr");
    n
}

/// #2610 UC-1 на override: недоставленная ветка отказывается с
/// маркером до UPDATE; Delivered проводит; Unknown (включая
/// «проба не подключена») — fail-closed с причиной.
#[tokio::test]
async fn delivery_gate_refuses_override_done_undelivered() {
    let Some((board, pool, dbname, admin)) = pg_board("deliverygate").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let stub = ProbeStub::new(undelivered());
    board.set_delivery_probe(stub.clone());
    let n = gated_row(&board, &client, "Гейт доставки override").await;

    let err = board
        .override_status(n, Status::Done, "owner")
        .await
        .expect_err("override в Done недоставленной ветки отказывается");
    let err = err.to_string();
    assert!(err.contains("#2610"), "маркер гейта: {err}");
    assert!(err.contains("ahead=1"), "ahead назван: {err}");
    assert!(err.contains("work/task-2208"), "ветка названа: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Analys),
        "отказ до UPDATE — статус цел"
    );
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

    // Unknown-проба — отказ с названной причиной.
    let m = gated_row(&board, &client, "Гейт доставки override unknown").await;
    stub.set(BranchDelivery::Unknown {
        reason: "fetch".to_string(),
    });
    let err = board
        .override_status(m, Status::Done, "owner")
        .await
        .expect_err("Unknown-проба отказывает fail-closed");
    let err = err.to_string();
    assert!(err.contains("#2610"), "маркер гейта: {err}");
    assert!(err.contains("fetch"), "причина пробы названа: {err}");
    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// #2610: PR-форма ячейки проходит без пробы даже при Undelivered
/// исходе стаба (проба не оплачивается никогда).
#[tokio::test]
async fn delivery_gate_pull_form_skips_probe_on_override() {
    let Some((board, pool, dbname, admin)) = pg_board("deliverypull").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let stub = ProbeStub::new(undelivered());
    board.set_delivery_probe(stub.clone());
    let n = gated_row(&board, &client, "Гейт доставки PR-форма").await;
    client
        .execute(
            "UPDATE tasks SET pr_url = 'https://github.com/o/r/pull/7' WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange pull form");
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

/// #2610: проба не подключена к доске вовсе — Unknown fail-closed
/// (отсутствие проводки не маскируется «доставлено»).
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
        .expect_err("без подключённой пробы override отказывается");
    let err = err.to_string();
    assert!(err.contains("#2610"), "маркер гейта: {err}");
    assert!(err.contains("not wired"), "причина названа: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Analys),
        "строка не закрыта"
    );
    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// #2610 (явный контракт раунда 2): restore в Done с недоставленной
/// веткой отказывает, строка остаётся Deleted; restore в Done с
/// Unknown-пробой — тот же отказ с причиной (объяснённого обхода у
/// restore нет).
#[tokio::test]
async fn delivery_gate_refuses_restore_to_done() {
    let Some((board, pool, dbname, admin)) = pg_board("deliveryrestore").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let stub = ProbeStub::new(undelivered());
    board.set_delivery_probe(stub.clone());
    let n = gated_row(&board, &client, "Гейт доставки restore").await;
    client
        .execute(
            "UPDATE tasks SET status = 'Done', closed_at = now() WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange done");
    assert_eq!(
        board.soft_delete(n, "owner").await.expect("soft delete"),
        board::inner::Repair::Done
    );

    let err = board
        .restore_row_repair(n, "owner")
        .await
        .expect_err("restore в Done с недоставленной веткой отказывается");
    let err = err.to_string();
    assert!(err.contains("#2610"), "маркер гейта: {err}");
    assert!(err.contains("ahead=1"), "ahead назван: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Deleted),
        "строка остаётся Deleted"
    );

    stub.set(BranchDelivery::Unknown {
        reason: "fetch".to_string(),
    });
    let err = board
        .restore_row_repair(n, "owner")
        .await
        .expect_err("restore в Done с Unknown-пробой отказывается");
    let err = err.to_string();
    assert!(err.contains("#2610"), "маркер гейта: {err}");
    assert!(err.contains("fetch"), "причина пробы названа: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Deleted),
        "строка остаётся Deleted и при Unknown"
    );

    stub.set(BranchDelivery::Delivered);
    assert_eq!(
        board
            .restore_row_repair(n, "owner")
            .await
            .expect("Delivered проводит restore в Done"),
        board::inner::Repair::Done
    );
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Done)
    );
    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// #2610: restore в не-Done статус гейт не зовёт (проба не
/// оплачивается, Undelivered исход игнорируется).
#[tokio::test]
async fn delivery_gate_restore_to_todo_skips_probe() {
    let Some((board, pool, dbname, admin)) = pg_board("deliverytod").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let stub = ProbeStub::new(undelivered());
    board.set_delivery_probe(stub.clone());
    let n = gated_row(&board, &client, "Гейт доставки restore todo").await;
    client
        .execute(
            "UPDATE tasks SET status = 'Todo' WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange todo");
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
