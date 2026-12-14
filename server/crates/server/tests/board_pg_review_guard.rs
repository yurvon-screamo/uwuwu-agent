#![allow(dead_code)]
//! Пины предохранителя Review на прямых записях PG-адаптера (#2482):
//! override_status и restore_row_repair судят тот же предикат, что
//! usecase-гард #2352/#2422 на пути task_edit. Портовая w_set_status
//! умышленно не судится: составной вызов task_edit (статус + PR/
//! automerge одним вызовом) проходит usecase-гард по effective-
//! значениям, а адаптер видит только носитель до полевой фазы.
//! Модули зеркалятся по #[path] — крейт бинарный, как у board_pg_contract.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use board::{cleanup, pg_board};
use uwuwu_domain::Status;
use uwuwu_usecase::TaskBoardRepo;

const WIKI: &str = "https://agent.example.com/wiki/a";

#[tokio::test]
async fn review_guard_covers_override_restore_and_port_write() {
    let Some((board, pool, dbname, admin)) = pg_board("reviewguard").await else {
        return;
    };
    let client = pool.get().await.expect("client");
    let n = board
        .create_issue("Задачи uwuwu", "uwuwu", "Гард Review", "Тело.", None)
        .await
        .expect("create");
    // automerge on, PR-ячейка пуста: override в Review отказывается, статус цел.
    client
        .execute(
            "UPDATE tasks SET automerge = true, pr_url = NULL WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange automerge/no-pr");
    let err = board
        .override_status(n, Status::UserReview, "owner")
        .await
        .expect_err("override в Review без PR под automerge отказывается");
    assert!(err.to_string().contains("#2482"), "рецепт назван: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Analys),
        "отказ до UPDATE — статус не сменён"
    );
    // Заполненная ячейка (wiki-URL docs-only) проходит.
    client
        .execute(
            "UPDATE tasks SET pr_url = $2 WHERE number = $1",
            &[&(n as i64), &WIKI],
        )
        .await
        .expect("arrange wiki pr");
    assert_eq!(
        board
            .override_status(n, Status::UserReview, "owner")
            .await
            .expect("override с PR проходит"),
        board::inner::Repair::Done
    );
    // Портовая запись не судится адаптером (#2482 раунд 2): её единственный
    // Review-вызывающий — usecase edit под гардом с effective-значениями
    // составного патча; здесь пин именно отсутствия адаптер-гарда.
    client
        .execute(
            "UPDATE tasks SET status = 'Testing', pr_url = NULL WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange testing/no-pr");
    board
        .set_status("Задачи uwuwu", n, Status::UserReview)
        .await
        .expect("портовая запись адаптером не судится — гард живёт в usecase");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::UserReview)
    );
    client
        .execute(
            "UPDATE tasks SET status = 'Testing' WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange testing снова");
    // automerge off — прежний путь: override в Review проходит.
    client
        .execute(
            "UPDATE tasks SET automerge = false WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange automerge off");
    assert_eq!(
        board
            .override_status(n, Status::UserReview, "owner")
            .await
            .expect("override без automerge проходит"),
        board::inner::Repair::Done
    );
    // Restore: Deleted с prev=Review при automerge без PR — отказ, строка
    // остаётся Deleted; automerge off открывает прежнее восстановление.
    client
        .execute(
            "UPDATE tasks SET status = 'Deleted', prev_status = 'Review', automerge = true, pr_url = NULL WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange deleted/review");
    let err = board
        .restore_row_repair(n, "owner")
        .await
        .expect_err("restore в Review без PR под automerge отказывается");
    assert!(err.to_string().contains("#2482"), "рецепт назван: {err}");
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::Deleted),
        "отказ до UPDATE — строка осталась удалённой"
    );
    // Restore с заполненной ячейкой (wiki-URL) при automerge on проходит.
    client
        .execute(
            "UPDATE tasks SET pr_url = $2 WHERE number = $1",
            &[&(n as i64), &WIKI],
        )
        .await
        .expect("arrange wiki pr");
    assert_eq!(
        board
            .restore_row_repair(n, "owner")
            .await
            .expect("restore с заполненной ячейкой проходит"),
        board::inner::Repair::Done
    );
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::UserReview)
    );
    // И restore с automerge off при пустой ячейке — прежний путь.
    client
        .execute(
            "UPDATE tasks SET status = 'Deleted', prev_status = 'Review', automerge = false, pr_url = NULL WHERE number = $1",
            &[&(n as i64)],
        )
        .await
        .expect("arrange deleted/review automerge off");
    assert_eq!(
        board
            .restore_row_repair(n, "owner")
            .await
            .expect("restore без automerge проходит"),
        board::inner::Repair::Done
    );
    assert_eq!(
        board.row_status("Задачи uwuwu", n).await.expect("status"),
        Some(Status::UserReview)
    );
    drop(client);
    cleanup(pool, dbname, admin).await;
}
