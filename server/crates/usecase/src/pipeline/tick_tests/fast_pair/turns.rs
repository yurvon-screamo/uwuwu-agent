//! Ходы пары (uwuwu#3258): затихание девелопера, Needs attention и
//! закрытие батча после мержа.

use super::*;

#[tokio::test]
async fn idle_rounds_park_only_in_progress_rows_on_third_empty_turn() {
    let (u, board, sessions, state, plan) = setup(vec![
        fast(11, Status::InProgress),
        fast(12, Status::ReviewResult),
    ]);
    for _ in 0..3 {
        u.run(&plan).await.unwrap();
    }
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER),
        3,
        "три доставленных промпта"
    );
    assert_eq!(batch(&state).unwrap().dev_idle_rounds, 2);
    assert!(
        !log(&board).iter().any(|l| l.contains("NeedsAttention")),
        "до порога без парковки"
    );
    u.run(&plan).await.unwrap();
    let l = log(&board);
    assert!(
        l.contains(&"status#11=NeedsAttention".to_string()),
        "третий пустой ход подряд — парковка"
    );
    assert!(
        !l.contains(&"status#12=NeedsAttention".to_string()),
        "строка в Result review не тронута"
    );
    assert!(
        l.iter().any(|c| c.starts_with("comment#11=мастер-пара")),
        "один комментарий владельцу на anchor"
    );
    assert_eq!(batch(&state).unwrap().dev_idle_rounds, 0);
}

#[tokio::test]
async fn needs_attention_row_leaves_work_and_merged_batch_closes() {
    let rows = vec![
        fast(11, Status::InProgress),
        fast_with_pr(12, Status::InProgress),
    ];
    let (u, board, sessions, state, plan) = setup_pr(rows, PrState::Merged);
    u.run(&plan).await.unwrap();
    status(&board, 11, Status::NeedsAttention);
    u.run(&plan).await.unwrap();
    let text = sessions.prompts.lock().unwrap().last().unwrap().clone();
    assert!(
        text.contains("Parked by the owner's attention"),
        "запаркованная строка — контекст, не работа"
    );
    assert_eq!(
        batch(&state).unwrap().tasks,
        vec![11, 12],
        "строка остаётся в батче"
    );
    status(&board, 12, Status::UserReview);
    // носитель: ветка строки переписана на ветку батча при приёме
    {
        let mut rows = board.rows.lock().unwrap();
        let mut moved = std::mem::replace(&mut rows[1], fast(0, Status::Todo));
        carrier(&mut moved, 11, true);
        moved.set_depth(Depth::Fast);
        moved.set_status_from_carrier(Status::UserReview);
        rows[1] = moved;
    }
    u.run(&plan).await.unwrap();
    assert!(
        batch(&state).is_none(),
        "PR смёржен (PrState::Merged), строк в работе нет — батч закрыт"
    );
}

#[tokio::test]
async fn reviewer_waits_for_work_and_merge_is_gated_by_batch() {
    let (u, board, sessions, state, plan) = setup(vec![
        fast(11, Status::InProgress),
        fast(12, Status::ReviewResult),
    ]);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_REVIEW_MARKER),
        0,
        "пока есть In Progress — ревьювер спит"
    );
    status(&board, 11, Status::ReviewResult);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_REVIEW_MARKER),
        1,
        "все ушли из работы — один промпт ревью"
    );
    let reviewer = state
        .master_binding("code-quality-reviewer", "p")
        .unwrap()
        .0;
    assert!(
        sessions.compacted.lock().unwrap().contains(&reviewer),
        "компакт перед промптом ревью"
    );
    assert!(
        !batch(&state).unwrap().merge_ready,
        "строки в Result review держат мерж"
    );
    status(&board, 11, Status::UserReview);
    u.run(&plan).await.unwrap();
    assert!(
        !batch(&state).unwrap().merge_ready,
        "одна строка ещё в ревью — мерж держится"
    );
    status(&board, 12, Status::UserReview);
    u.run(&plan).await.unwrap();
    assert!(batch(&state).unwrap().merge_ready);
}
