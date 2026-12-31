#![allow(dead_code)]
//! Пины гарда молчаливого Done на законном close-пути (#2497, #2608):
//! usecase `close` судит доменные can_close и silent_close_refused;
//! override_status удалён — прямого писателя в Done мимо судей нет.
//! Сид прямым UPDATE — только подготовка фикстуры.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use board::{cleanup, pg_board};
use std::sync::Arc;
use uwuwu_domain::{Status, UtcMinute};
use uwuwu_usecase::{Clock, TaskBoardRepo, TaskWriteUseCase, TaskWriter};

struct FixedClock;

impl Clock for FixedClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        1_700_000_000_000
    }
}

fn writer(board: &board::PostgresBoard) -> TaskWriteUseCase {
    let shared = Arc::new(same_pool_board(board));
    // #2610: фикстура гарда #2497 едет с доставленной веткой —
    // без подключённой пробы ветка-строка fail-closed в Unknown,
    // и пин «заполненная ветка проводит» краснел бы о гейте, а не о #2497.
    shared.set_delivery_probe(board::ProbeStub::new(
        uwuwu_usecase::BranchDelivery::Delivered,
    ));
    TaskWriteUseCase {
        board: shared.clone(),
        fields: shared,
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(FixedClock),
        state: Arc::new(board::tick_state_stub::NoopTickState),
    }
}

// Writer строится на втором инстансе того же пула (PostgresBoard
// не Clone; pool() публичен, boards-конфиг фиксирован pg_board).
fn same_pool_board(board: &board::PostgresBoard) -> board::PostgresBoard {
    board::PostgresBoard::new(
        board.pool().clone(),
        vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
    )
}

#[tokio::test]
async fn close_guard_covers_override_done() {
    let Some((board, pool, dbname, admin)) = pg_board("closeguard").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let w = writer(&board);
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
    // #2608: Analys закрытию не подлежит (can_close) — отказ до гарда.
    let err = w
        .close(n, false)
        .await
        .expect_err("Analys не в списке can_close");
    assert!(err.to_string().contains("#2608"), "рецепт назван: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Analys),
        "отказ до UPDATE — статус не сменён"
    );
    // #3089 (слово владельца 27.12.2026): явное отклонение дубля из
    // Analys закрывает строку одним действием — без объезда через Todo.
    w.close(n, true)
        .await
        .expect("not_planned закрывает строку из Analys");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Done)
    );
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "Гард молчаливого Done: сид Todo",
            "Тело.",
            None,
        )
        .await
        .expect("create");
    // Закрываемый статус (Todo) с пустой тройкой: молчаливое Done
    // отказывается гардом #2497 с маркером, статус цел.
    client
        .execute(
            "UPDATE tasks SET status = 'Todo' WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange todo");
    let err = w
        .close(n, false)
        .await
        .expect_err("молчаливое Done пустой строки отказывается");
    assert!(err.to_string().contains("#2497"), "рецепт назван: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Todo),
        "отказ до UPDATE — статус не сменён"
    );
    // Заполненный результат проводит close законным путём.
    client
        .execute(
            "UPDATE tasks SET result = 'готово' WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange result");
    w.close(n, false)
        .await
        .expect("close с результатом проходит");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Done)
    );
    // Идемпотентное Done поверх Done не судится даже при пустой тройке.
    client
        .execute(
            "UPDATE tasks SET result = '' WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange empty result on done");
    w.close(n, false)
        .await
        .expect("повторное close в Done не судится");
    // Заполненная ветка проводит закрытие без результата (#2497);
    // гейт доставки (#2610) ветку пропускает по Delivered-пробе
    // фикстуры writer() (без пробы — fail-closed Unknown).
    let m = board
        .create_issue("Задачи uwuwu", "uwuwu", "Гард Done ветка", "Тело.", None)
        .await
        .expect("create 2");
    client
        .execute(
            "UPDATE tasks SET status = 'Todo', branch = 'work/task-x' WHERE number = $1",
            &[&(m as i64)],
        )
        .await
        .expect("arrange branch");
    w.close(m, false).await.expect("close с веткой проходит");
    // Флаг отклонения виден в журнале close (#2497).
    let k = board
        .create_issue("Задачи uwuwu", "uwuwu", "Гард Done событие", "Тело.", None)
        .await
        .expect("create 3");
    client
        .execute(
            "UPDATE tasks SET status = 'Todo' WHERE number = $1",
            &[&(k as i64)],
        )
        .await
        .expect("arrange todo for not_planned close");
    w.close(k, true).await.expect("close с отклонением");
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

/// Мусорные ячейки — пустая тройка (пин tester #2497): непарсящие
/// PR-ячейка и Branch закрытие не узаконивают; валидная PR-ячейка
/// проводит close.
#[tokio::test]
async fn close_guard_refuses_override_done_with_garbage_cells() {
    let Some((board, pool, dbname, admin)) = pg_board("closegarbage").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let w = writer(&board);
    let g = board
        .create_issue("Задачи uwuwu", "uwuwu", "Гард Done мусор", "Тело.", None)
        .await
        .expect("create garbage");
    client
        .execute(
            "UPDATE tasks SET status = 'Todo', pr_url = 'не ссылка', branch = 'bad branch' WHERE number = $1",
            &[&(g as i64)],
        )
        .await
        .expect("arrange garbage cells");
    let err = w
        .close(g, false)
        .await
        .expect_err("close с мусорными ячейками отказывается");
    assert!(err.to_string().contains("#2497"), "рецепт назван: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", g).await.expect("status"),
        Some(Status::Todo),
        "отказ до UPDATE — статус не сменён"
    );
    // Валидная PR-ячейка при снятой мусорной ветке: fields_of читает
    // пару (branch, pr_url) — мусорная ветка с валидным PR даёт Local.
    client
        .execute(
            "UPDATE tasks SET pr_url = 'https://github.com/yurvon-screamo/uwuwu-agent/pull/1', branch = NULL WHERE number = $1",
            &[&(g as i64)],
        )
        .await
        .expect("arrange valid pr");
    w.close(g, false)
        .await
        .expect("close с валидной PR-ячейкой проходит");
    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// Пробельный результат — пустой результат (Low тест-ревью #2497).
#[tokio::test]
async fn close_guard_refuses_override_done_with_whitespace_result() {
    let Some((board, pool, dbname, admin)) = pg_board("closewsresult").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let w = writer(&board);
    let dw = board
        .create_issue("Задачи uwuwu", "uwuwu", "Гард Done пробелы", "Тело.", None)
        .await
        .expect("create whitespace");
    client
        .execute(
            "UPDATE tasks SET status = 'Todo', result = '  \t ' WHERE number = $1",
            &[&(dw as i64)],
        )
        .await
        .expect("arrange whitespace result");
    let err = w
        .close(dw, false)
        .await
        .expect_err("close с пробельным результатом отказывается");
    assert!(err.to_string().contains("#2497"), "рецепт назван: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", dw).await.expect("status"),
        Some(Status::Todo),
        "отказ до UPDATE — статус не сменён"
    );
    drop(client);
    cleanup(pool, dbname, admin).await;
}
