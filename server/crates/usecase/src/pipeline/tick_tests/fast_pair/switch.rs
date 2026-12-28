//! Переключение `[fast_pair]` при открытом батче, удержание гейтом и
//! возврат строки после мержа (uwuwu#3258, приёмки 11 и 13, приёмка 4).

use super::*;

#[tokio::test]
async fn disabling_board_with_open_batch_returns_rows_to_per_row_contour() {
    let (u, _board, sessions, state, mut plan) = setup(vec![
        fast(11, Status::InProgress),
        fast(12, Status::InProgress),
    ]);
    u.run(&plan).await.unwrap();
    assert_eq!(batch(&state).unwrap().tasks, vec![11, 12]);
    plan.boards[0].fast_pair = false;
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER),
        1,
        "выключенная доска — пара больше не промптит"
    );
    let l = log(&_board);
    assert!(
        l.contains(&"session#11=ses_".to_string())
            || l.iter().any(|x| x.starts_with("session#11=")),
        "строка 11 получила построчную сессию: {l:?}"
    );
    let saved = batch(&state).expect("состояние пары сохранено");
    assert_eq!(saved.tasks, vec![11, 12]);
    assert_eq!(saved.anchor, 11);
}

#[tokio::test]
async fn gate_hold_does_not_move_dev_idle_counter() {
    let (u, _board, sessions, state, mut plan) = setup(vec![fast(11, Status::InProgress)]);
    u.run(&plan).await.unwrap();
    // CUP-кап 0: промпт девелоперу удержан, работа не выполнена
    plan.policy.cup = 0;
    for _ in 0..4 {
        u.run(&plan).await.unwrap();
    }
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER),
        1,
        "под удержанием промпт не доставляется"
    );
    assert_eq!(
        batch(&state).unwrap().dev_idle_rounds,
        0,
        "тики под удержанием гейтом счётчик не двигают"
    );
    assert!(
        !log(&_board).iter().any(|l| l.contains("NeedsAttention")),
        "батч не запаркован под удержанием"
    );
}

#[tokio::test]
async fn peak_window_hold_does_not_move_reviewer_idle_counter() {
    let (mut u, _board, sessions, state, plan) = setup(vec![fast(11, Status::InProgress)]);
    u.clock = Arc::new(PeakClock);
    let mut plan = plan;
    plan.policy.peak = PeakWindow {
        enabled: true,
        start_min: 360,
        end_min: 600,
    };
    u.run(&plan).await.unwrap();
    status(&_board, 11, Status::ReviewResult);
    for _ in 0..4 {
        u.run(&plan).await.unwrap();
    }
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_REVIEW_MARKER),
        0,
        "пик-окно: ревьювер ждёт конца пика"
    );
    assert_eq!(batch(&state).unwrap().review_idle_rounds, 0);
}

#[tokio::test]
async fn row_returned_after_merge_opens_new_batch_with_fresh_branch() {
    let rows = vec![
        fast(11, Status::InProgress),
        fast_with_pr(12, Status::InProgress),
    ];
    let (u, board, _s, state, plan) = setup_pr(rows, PrState::Merged);
    u.run(&plan).await.unwrap();
    status(&board, 11, Status::NeedsAttention);
    status(&board, 12, Status::UserReview);
    {
        let mut rows = board.rows.lock().unwrap();
        let mut moved = std::mem::replace(&mut rows[1], fast(0, Status::Todo));
        carrier(&mut moved, 11, true);
        moved.set_depth(Depth::Fast);
        moved.set_status_from_carrier(Status::UserReview);
        rows[1] = moved;
    }
    u.run(&plan).await.unwrap();
    assert!(batch(&state).is_none(), "батч закрыт мержем");
    status(&board, 11, Status::InProgress);
    let l_before = log(&board).len();
    u.run(&plan).await.unwrap();
    let b = batch(&state).expect("возврат после мержа открывает новый батч");
    assert_eq!(b.anchor, 11, "anchor нового батча — вернувшаяся строка");
    assert!(
        log(&board)[l_before..].contains(&"branch#11=work/task-11".to_string()),
        "ячейка Branch перезаписана на ветку нового батча"
    );
}
