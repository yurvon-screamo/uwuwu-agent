#![allow(dead_code)]
//! Пин #2385: `w_patch_cells` — ошибка записи PR пробрасывается вызывающему
//! симметрично записи ветки; молчаливый Ok при пустой PR-ячейке запрещён.
//! Модули зеркалятся по #[path] — крейт бинарный, как у board_pg_contract.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use board::{cleanup, pg_board};
use uwuwu_usecase::TaskBoardRepo;

const PR: &str = "https://github.com/o/r/pull/9";

#[tokio::test]
async fn patch_cells_pr_without_branch_returns_error_and_pr_stays_empty() {
    // Arrange
    let Some((board, pool, dbname, admin)) = pg_board("patchpr-nobranch").await else {
        return;
    };
    let n = board
        .create_issue("Задачи uwuwu", "uwuwu", "PR без ветки", "Тело.", None)
        .await
        .expect("create");

    // Act: mutate ставит только PR, ветки в БД нет — w_set_pr падает на гарде.
    let result = board
        .patch_cells(
            n,
            Box::new(|m| {
                m.insert("pr".to_string(), PR.to_string());
            }),
        )
        .await;

    // Assert: отказ проброшен, ячейки пусты — не молчаливый успех.
    assert!(
        result.is_err(),
        "patch_cells с PR при отсутствующей ветке обязан возвращать Err, получил {result:?}"
    );
    let fields = board.issue_fields(n).await.expect("fields");
    assert!(fields.pr().is_none(), "PR-ячейка осталась пустой");
    assert!(fields.branch().is_none(), "ветка не появилась");

    cleanup(pool, dbname, admin).await;
}

#[tokio::test]
async fn patch_cells_branch_and_pr_together_are_written() {
    // Arrange
    let Some((board, pool, dbname, admin)) = pg_board("patchpr-both").await else {
        return;
    };
    let n = board
        .create_issue("Задачи uwuwu", "uwuwu", "Ветка и PR", "Тело.", None)
        .await
        .expect("create");

    // Act: тот же mutate ставит ветку и PR — ветка пишется раньше PR.
    board
        .patch_cells(
            n,
            Box::new(|m| {
                m.insert("branch".to_string(), "work/task-2385".to_string());
                m.insert("pr".to_string(), PR.to_string());
            }),
        )
        .await
        .expect("patch_cells branch+pr");

    // Assert: обе ячейки записаны как прежде.
    let fields = board.issue_fields(n).await.expect("fields");
    assert_eq!(fields.branch().map(|b| b.as_str()), Some("work/task-2385"));
    assert_eq!(fields.pr().map(|p| p.as_str()), Some(PR));

    cleanup(pool, dbname, admin).await;
}

#[tokio::test]
async fn patch_cells_pr_with_existing_branch_succeeds_on_repeat() {
    // Arrange: ветка уже лежит в БД отдельной записью.
    let Some((board, pool, dbname, admin)) = pg_board("patchpr-existing").await else {
        return;
    };
    let n = board
        .create_issue(
            "Задачи uwuwu",
            "uwuwu",
            "PR при готовой ветке",
            "Тело.",
            None,
        )
        .await
        .expect("create");
    board
        .patch_cells(
            n,
            Box::new(|m| {
                m.insert("branch".to_string(), "work/task-2385".to_string());
            }),
        )
        .await
        .expect("patch_cells branch only");

    // Act: PR отдельным mutate поверх существующей ветки, затем тот же PR повторно.
    for _ in 0..2 {
        board
            .patch_cells(
                n,
                Box::new(|m| {
                    m.insert("pr".to_string(), PR.to_string());
                }),
            )
            .await
            .expect("patch_cells pr only при существующей ветке");
    }

    // Assert: обе ячейки на месте, повтор не повредил состояние.
    let fields = board.issue_fields(n).await.expect("fields");
    assert_eq!(fields.branch().map(|b| b.as_str()), Some("work/task-2385"));
    assert_eq!(fields.pr().map(|p| p.as_str()), Some(PR));

    cleanup(pool, dbname, admin).await;
}

#[tokio::test]
async fn patch_cells_failed_pr_then_branch_then_pr_heals() {
    // Arrange
    let Some((board, pool, dbname, admin)) = pg_board("patchpr-heals").await else {
        return;
    };
    let n = board
        .create_issue("Задачи uwuwu", "uwuwu", "PR после ошибки", "Тело.", None)
        .await
        .expect("create");

    // Act: PR без ветки отклонён, затем сначала ветка, потом тот же PR.
    let failed = board
        .patch_cells(
            n,
            Box::new(|m| {
                m.insert("pr".to_string(), PR.to_string());
            }),
        )
        .await;
    assert!(
        failed.is_err(),
        "PR без ветки обязан падать, получил {failed:?}"
    );
    board
        .patch_cells(
            n,
            Box::new(|m| {
                m.insert("branch".to_string(), "work/task-2385".to_string());
            }),
        )
        .await
        .expect("patch_cells branch only после отказа PR");
    board
        .patch_cells(
            n,
            Box::new(|m| {
                m.insert("pr".to_string(), PR.to_string());
            }),
        )
        .await
        .expect("patch_cells pr only после ветки");

    // Assert: повторное прохождение лечит состояние после Err.
    let fields = board.issue_fields(n).await.expect("fields");
    assert_eq!(fields.branch().map(|b| b.as_str()), Some("work/task-2385"));
    assert_eq!(fields.pr().map(|p| p.as_str()), Some(PR));

    cleanup(pool, dbname, admin).await;
}

#[tokio::test]
async fn patch_cells_pr_on_missing_row_returns_error() {
    // Arrange: строка с таким номером в свежей БД отсутствует.
    let Some((board, pool, dbname, admin)) = pg_board("patchpr-missing").await else {
        return;
    };
    let missing: u64 = 999_999_999;

    // Act: PR-only mutate по отсутствующей строке.
    let result = board
        .patch_cells(
            missing,
            Box::new(|m| {
                m.insert("pr".to_string(), PR.to_string());
            }),
        )
        .await;

    // Assert: отказ проброшен вызывающему, молчаливого Ok нет.
    assert!(
        result.is_err(),
        "patch_cells с PR по отсутствующей строке обязан возвращать Err, получил {result:?}"
    );

    cleanup(pool, dbname, admin).await;
}
