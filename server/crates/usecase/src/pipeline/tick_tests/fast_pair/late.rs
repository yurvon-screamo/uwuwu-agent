//! Поздняя строка батча (uwuwu#3258, приёмка 3): строка, пришедшая во
//! время ревью, входит в тот же батч; следующий раунд ревью покрывает её
//! вместе с остальными; ответ без вердикта растит счётчик затихания.

use super::*;

/// Батч 11+12 дошёл до ревью: промпт ревью доставлен один раз.
async fn batch_under_review() -> (TickUseCase, Arc<FakeBoard>, Arc<FakeSessions>, TickPlan) {
    let (u, board, sessions, _state, plan) = setup(vec![
        fast(11, Status::InProgress),
        fast(12, Status::InProgress),
    ]);
    u.run(&plan).await.unwrap();
    status(&board, 11, Status::ReviewResult);
    status(&board, 12, Status::ReviewResult);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_REVIEW_MARKER),
        1,
        "ревью батча 11+12 доставлено один раз"
    );
    (u, board, sessions, plan)
}

#[tokio::test]
async fn late_row_joins_open_batch_and_gets_batch_branch() {
    let (u, board, sessions, state, plan) = setup(vec![
        fast(11, Status::InProgress),
        fast(12, Status::InProgress),
    ]);
    u.run(&plan).await.unwrap();
    board
        .rows
        .lock()
        .unwrap()
        .push(fast(13, Status::InProgress));
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER),
        2,
        "поздняя строка ушла девелоперу того же батча"
    );
    assert_eq!(batch(&state).unwrap().anchor, 11, "второй батч не открыт");
    assert_eq!(batch(&state).unwrap().tasks, vec![11, 12, 13]);
    assert!(
        log(&board).contains(&"branch#13=work/task-11".to_string()),
        "поздняя строка встала на ветку батча"
    );
}

#[tokio::test]
async fn next_review_round_covers_late_row_with_rest() {
    let (u, board, sessions, plan) = batch_under_review().await;
    board
        .rows
        .lock()
        .unwrap()
        .push(fast(13, Status::InProgress));
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_REVIEW_MARKER),
        1,
        "пока поздняя строка в работе — ревьювер не будится"
    );
    status(&board, 13, Status::ReviewResult);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_REVIEW_MARKER),
        2,
        "следующий раунд ревью после изменения множества"
    );
    let text = sessions.prompts.lock().unwrap().last().unwrap().clone();
    assert!(
        text.contains("- #11 «t11»")
            && text.contains("- #12 «t12»")
            && text.contains("- #13 «t13»"),
        "промпт ревью покрывает позднюю строку вместе с остальными"
    );
}

#[tokio::test]
async fn reviewer_reprompt_without_verdict_grows_idle_rounds() {
    let (u, board, sessions, plan) = batch_under_review().await;
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_REVIEW_MARKER),
        2,
        "без вердикта ревьювер переспрашивается тем же множеством"
    );
    assert!(
        !log(&board).iter().any(|l| l.contains("NeedsAttention")),
        "до порога строки не запаркованы"
    );
}
