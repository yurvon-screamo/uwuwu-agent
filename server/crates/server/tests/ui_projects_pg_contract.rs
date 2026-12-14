#![allow(dead_code)]
//! PG-пин SQL метрик карточек проектов (#2508 S4, контракт К4):
//! `project_metrics` (прод-модуль зеркалится по #[path]) на живом
//! PostgreSQL — needs_attention по статусу «Needs attention»,
//! in_work по группе Design..Testing review, total без Deleted
//! (включая Done), last_activity_ms = max(updated_at) без Deleted.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
#[path = "../src/api/ui_projects.rs"]
mod ui_projects;

use board::{cleanup, pg_board, PostgresBoard};
use uwuwu_domain::Status;
use uwuwu_usecase::TaskBoardRepo;

const BASE_EPOCH_SEC: i64 = 1_800_000_000;

struct Seed {
    board_name: &'static str,
    project: &'static str,
    title: &'static str,
    status: Status,
    updated_offset_sec: i64,
}

/// Сид: задача проекта в заданном статусе с заданным updated_at.
async fn seed(board: &PostgresBoard, client: &deadpool_postgres::Client, spec: Seed) -> i64 {
    let n_u64 = board
        .create_issue(
            spec.board_name,
            spec.project,
            spec.title,
            "## Постановка\n\nТело.",
            None,
        )
        .await
        .expect("create_issue");
    let n = i64::try_from(n_u64).expect("номер помещается в i64");
    if spec.status != Status::Analys {
        board
            .set_status(spec.board_name, n_u64, spec.status)
            .await
            .expect("set_status");
    }
    client
        .execute(
            "UPDATE tasks SET updated_at = to_timestamp($1) WHERE number = $2",
            &[&((BASE_EPOCH_SEC + spec.updated_offset_sec) as f64), &n],
        )
        .await
        .expect("set updated_at");
    n
}

fn seed_spec(
    project: &'static str,
    title: &'static str,
    status: Status,
    updated_offset_sec: i64,
) -> Seed {
    Seed {
        board_name: if project == "uwuwu" {
            "Задачи uwuwu"
        } else {
            "Задачи folio"
        },
        project,
        title,
        status,
        updated_offset_sec,
    }
}

#[tokio::test]
async fn project_metrics_counts_status_groups_and_excludes_deleted() {
    let Some((_board, pool, dbname, admin)) = pg_board("uiproj").await else {
        return;
    };
    let board = PostgresBoard::new(
        pool.clone(),
        vec![
            ("uwuwu".to_string(), "Задачи uwuwu".to_string()),
            ("folio".to_string(), "Задачи folio".to_string()),
        ],
    );
    let client = pool.get().await.expect("client");

    // uwuwu: «Требует внимания» ×2 (вторая — самая свежая не-Deleted), вся
    // группа «В работе» по одному статусу, Done, Analys. Deleted получает
    // самый поздний updated_at — исключён из total и из last_activity.
    seed(
        &board,
        &client,
        seed_spec("uwuwu", "NA-старая", Status::NeedsAttention, 10),
    )
    .await;
    seed(
        &board,
        &client,
        seed_spec("uwuwu", "NA-свежая", Status::NeedsAttention, 500),
    )
    .await;
    for (title, status) in [
        ("design", Status::Design),
        ("plan-review", Status::ReviewPlan),
        ("in-progress", Status::InProgress),
        ("result-review", Status::ReviewResult),
        ("testing", Status::Testing),
        ("testing-review", Status::ReviewTesting),
    ] {
        seed(&board, &client, seed_spec("uwuwu", title, status, 20)).await;
    }
    seed(
        &board,
        &client,
        seed_spec("uwuwu", "done", Status::Done, 30),
    )
    .await;
    seed(
        &board,
        &client,
        seed_spec("uwuwu", "analys", Status::Analys, 40),
    )
    .await;
    let deleted = seed(
        &board,
        &client,
        seed_spec("uwuwu", "deleted", Status::Analys, 900),
    )
    .await;
    client
        .execute(
            "UPDATE tasks SET status = 'Deleted' WHERE number = $1",
            &[&deleted],
        )
        .await
        .expect("mark deleted");
    // folio: по одной задаче в «Требует внимания» и «В работе».
    seed(
        &board,
        &client,
        seed_spec("folio", "f-na", Status::NeedsAttention, 60),
    )
    .await;
    seed(
        &board,
        &client,
        seed_spec("folio", "f-ip", Status::InProgress, 70),
    )
    .await;

    let metrics = ui_projects::project_metrics(&board)
        .await
        .expect("project_metrics");

    let uw = metrics.get("uwuwu").expect("метрики uwuwu");
    assert_eq!(uw.needs_attention, 2, "Needs attention ×2");
    assert_eq!(uw.in_work, 6, "группа «В работе» Design..Testing review");
    assert_eq!(uw.total, 10, "все не-Deleted, включая Done");
    assert_eq!(
        uw.last_activity_ms,
        Some((BASE_EPOCH_SEC + 500) * 1000),
        "max(updated_at) без Deleted (у Deleted время позднее всех)"
    );

    let fo = metrics.get("folio").expect("метрики folio");
    assert_eq!(fo.needs_attention, 1);
    assert_eq!(fo.in_work, 1);
    assert_eq!(fo.total, 2);
    assert_eq!(fo.last_activity_ms, Some((BASE_EPOCH_SEC + 70) * 1000));

    cleanup(pool, dbname, admin).await;
}
