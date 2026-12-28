//! Гейт мержа батча через боевое плечо automerge (uwuwu#3258, приёмка 7)
//! и приём строк в Result review со своей веткой.

use super::*;
use crate::ports::PrState;
use std::sync::atomic::Ordering;

fn open_green() -> PrState {
    PrState::Open {
        mergeable: true,
        ci_green: true,
        ci_verified: true,
        base_fresh: true,
    }
}

fn review_row(n: u64) -> Task {
    let mut t = fast_with_pr(n, Status::ReviewResult);
    t.set_status_from_carrier(Status::UserReview);
    t
}

#[tokio::test]
async fn automerge_runs_only_when_batch_has_no_rows_in_work() {
    let rows = vec![review_row(11), fast(12, Status::ReviewResult)];
    let ((u, board, _s, _state, plan), prs) = setup_raw(rows, open_green());
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/11".into());
    u.run(&plan).await.unwrap();
    assert!(
        prs.merges.lock().unwrap().is_empty(),
        "строка в Result review держит демона"
    );
    assert!(
        prs.probes.lock().unwrap().is_empty(),
        "и пробу PR не делает"
    );
    status(&board, 12, Status::UserReview);
    u.run(&plan).await.unwrap();
    assert_eq!(
        prs.merges.lock().unwrap().len(),
        1,
        "все строки в Review — демон пущен на PR батча ровно раз"
    );
}

#[tokio::test]
async fn late_in_progress_row_holds_automerge_until_reviewed() {
    let rows = vec![
        fast_with_pr(11, Status::ReviewResult),
        fast_with_pr(12, Status::ReviewResult),
    ];
    let ((u, board, _s, state, plan), prs) = setup_raw(rows, open_green());
    *prs.url.lock().unwrap() = Some("https://github.com/a/c/pull/11".into());
    u.run(&plan).await.unwrap();
    status(&board, 11, Status::UserReview);
    status(&board, 12, Status::UserReview);
    u.run(&plan).await.unwrap();
    assert!(
        batch(&state).unwrap().merge_ready,
        "все строки в Review — мерж открыт до прихода поздней строки",
    );
    let merged = prs.merges.lock().unwrap().len();
    assert!(merged > 0, "демон пущен на PR батча");
    // владелец накидывает строку во время открытого мержа
    board
        .rows
        .lock()
        .unwrap()
        .push(fast(13, Status::InProgress));
    u.run(&plan).await.unwrap();
    assert!(
        !batch(&state).unwrap().merge_ready,
        "поздняя строка в In Progress закрывает мерж"
    );
    assert_eq!(
        prs.merges.lock().unwrap().len(),
        merged,
        "поздняя строка в In Progress держит демона"
    );
    status(&board, 13, Status::UserReview);
    u.run(&plan).await.unwrap();
    assert!(
        prs.merges.lock().unwrap().len() > merged,
        "поздняя строка досмотрена — мерж батча снова открыт"
    );
}

#[tokio::test]
async fn result_review_row_with_own_branch_keeps_cells_and_is_named_in_review() {
    let mut own = fast(11, Status::ReviewResult);
    carrier(&mut own, 77, true);
    own.set_depth(Depth::Fast);
    let rows = vec![own, fast(12, Status::InProgress)];
    let (u, board, sessions, state, plan) = setup(rows);
    u.run(&plan).await.unwrap();
    assert_eq!(batch(&state).unwrap().anchor, 11);
    let l = log(&board);
    assert!(
        l.contains(&"branch#12=work/task-11".to_string()),
        "рабочая строка — на ветке батча"
    );
    assert!(
        !l.contains(&"branch#11=work/task-11".to_string()),
        "свою ветку не переписываем"
    );
    status(&board, 12, Status::ReviewResult);
    u.run(&plan).await.unwrap();
    let text = sessions.prompts.lock().unwrap().last().unwrap().clone();
    assert!(
        text.contains("rows on their own branch with their own PR"),
        "группа своих веток в промпте"
    );
    assert!(
        text.split("own branch with their own PR")
            .nth(1)
            .unwrap()
            .contains("- #11 «t11»"),
        "строка своей ветки названа в промпте отдельной группой"
    );
}

#[tokio::test]
async fn enrich_failed_row_stays_in_batch() {
    let (u, board, _s, state, plan) = setup(vec![fast(11, Status::InProgress)]);
    u.run(&plan).await.unwrap();
    board.fields_fails.store(true, Ordering::SeqCst);
    u.run(&plan).await.unwrap();
    let b = batch(&state).expect("батч не закрыт по отказу enrichment");
    assert_eq!(b.tasks, vec![11]);
    assert_eq!(b.anchor, 11, "счётчики и anchor не сброшены");
}

#[tokio::test]
async fn batch_close_probe_ignores_pr_of_rows_on_their_own_branch() {
    // строка 11 со своей веткой и PR идёт первой; проба даёт Merged, но это
    // не PR батча — у строк ветки батча PR ещё нет, батч не закрывается
    let mut own = fast(11, Status::ReviewResult);
    carrier(&mut own, 77, true);
    own.set_depth(Depth::Fast);
    let rows = vec![own, fast(12, Status::InProgress)];
    let (u, board, _s, state, plan) = setup_pr(rows, PrState::Merged);
    u.run(&plan).await.unwrap();
    status(&board, 11, Status::UserReview);
    status(&board, 12, Status::UserReview);
    u.run(&plan).await.unwrap();
    assert!(
        batch(&state).is_some(),
        "чужой смёрженный PR не закрывает батч"
    );
}
