//! Финиш батча (uwuwu#3398): одобренные строки возвращаются девелоперу
//! (финиш-промпт), плечо automerge демона строки пары не мержит; приём
//! строк в Result review со своей веткой.

use super::*;
use crate::ports::PrState;
use std::sync::atomic::Ordering;

pub(super) fn open_green() -> PrState {
    PrState::Open {
        mergeable: true,
        ci_green: true,
        ci_verified: true,
        base_fresh: true,
    }
}

/// Строка, принятая в батч в In Progress (ветка батча на приёме), затем
/// ушедшая в статус `to`.
pub(super) fn batch_row(n: u64, to: Status) -> Task {
    let mut t = fast_with_pr(n, Status::InProgress);
    t.set_status_from_carrier(to);
    t
}

#[tokio::test]
async fn daemon_never_merges_pair_rows_finish_goes_to_dev() {
    // uwuwu#3398/#3459: approve ревьювера возвращает строки девелоперу —
    // финиш-промпт (мерж PR; строки остаются в Review владельца), плечо
    // automerge демона не работает.
    // на приёме ветка строки 12 переписана на ветку батча work/task-11
    let mut moved = fast_with_pr(12, Status::InProgress);
    carrier(&mut moved, 11, true);
    moved.set_depth(Depth::Fast);
    let rows = vec![batch_row(11, Status::InProgress), moved];
    let ((u, board, sessions, state, plan), prs) = setup_raw(rows, open_green());
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER),
        0,
        "есть In Progress — финиш не едет"
    );
    status(&board, 11, Status::UserReview);
    status(&board, 12, Status::ReviewResult);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER),
        0,
        "строка в Result review — финиш не едет"
    );
    status(&board, 12, Status::UserReview);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER),
        1,
        "все строки в Review — финиш-промпт девелоперу"
    );
    assert!(
        prs.merges.lock().unwrap().is_empty(),
        "демон PR батча пары не мержит"
    );
    assert!(
        !sessions.prompts.lock().unwrap().is_empty() && batch(&state).is_some(),
        "батч открыт, пока девелопер не смержил и не оставил строки в Review"
    );
    let text = sessions.prompts.lock().unwrap().last().unwrap().clone();
    assert!(
        text.contains("- #11 «t11»") && text.contains("- #12 «t12»"),
        "одобренные строки в промпте финиша"
    );
    assert!(
        text.contains("Batch PR: https://github.com/a/c/pull/11")
            && text.contains("automerge: false")
            && !text.contains("task_close({number"),
        "PR батча и рецепт «оставить в Review» в промпте финиша (#3459)"
    );
    assert!(
        !log(&board).iter().any(|l| l.starts_with("status#")),
        "сервер сам статусы не ставит — это ход девелопера"
    );
}

#[tokio::test]
async fn late_in_progress_row_holds_finish_until_reviewed() {
    let rows = vec![
        batch_row(11, Status::ReviewResult),
        batch_row(12, Status::ReviewResult),
    ];
    let ((u, board, sessions, state, plan), prs) = setup_raw(rows, open_green());
    u.run(&plan).await.unwrap();
    status(&board, 11, Status::UserReview);
    status(&board, 12, Status::UserReview);
    u.run(&plan).await.unwrap();
    assert!(
        batch(&state).unwrap().merge_ready,
        "все строки в Review — строк в работе нет",
    );
    let finish = pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER);
    assert_eq!(finish, 1, "финиш-промпт девелоперу доставлен");
    assert!(
        prs.merges.lock().unwrap().is_empty(),
        "демон не мержит даже при открытом батче без работы"
    );
    // владелец накидывает строку во время финиша
    board
        .rows
        .lock()
        .unwrap()
        .push(fast(13, Status::InProgress));
    u.run(&plan).await.unwrap();
    assert!(
        !batch(&state).unwrap().merge_ready,
        "поздняя строка в In Progress — батч снова в работе"
    );
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER),
        finish,
        "поздняя строка держит финиш: работа раньше"
    );
    status(&board, 13, Status::UserReview);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_FINISH_MARKER),
        finish + 1,
        "поздняя строка досмотрена — финиш снова едет"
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
        "чужой смёрженный PR не закрывает батч: у строк ветки батча PR нет"
    );
}
