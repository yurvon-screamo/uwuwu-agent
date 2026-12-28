//! Поздняя строка батча (uwuwu#3258, приёмка 3): строка, пришедшая во
//! время ревью, входит в тот же батч; следующий раунд ревью покрывает её
//! вместе с остальными; ответ без вердикта растит счётчик затихания ревьювера.

use super::*;

#[tokio::test]
async fn late_row_joins_open_batch_and_next_review_covers_it_with_rest() {
    let (u, board, sessions, state, plan) = setup(vec![
        fast(11, Status::InProgress),
        fast(12, Status::InProgress),
    ]);
    u.run(&plan).await.unwrap();
    assert_eq!(pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER), 1);

    // девелопер завершил обе строки — ревьювер получил батч один раз
    status(&board, 11, Status::ReviewResult);
    status(&board, 12, Status::ReviewResult);
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_REVIEW_MARKER),
        1,
        "ревью батча 11+12 доставлено один раз"
    );

    // владелец накидывает строку из Todo во время ревью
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
    assert_eq!(pair_prompts(&sessions, crate::FAST_PAIR_REVIEW_MARKER), 1);
    assert_eq!(batch(&state).unwrap().anchor, 11, "второй батч не открыт");
    assert_eq!(batch(&state).unwrap().tasks, vec![11, 12, 13]);
    assert!(
        log(&board).contains(&"branch#13=work/task-11".to_string()),
        "поздняя строка встала на ветку батча"
    );
    assert!(
        !batch(&state).unwrap().merge_ready,
        "строка в работе держит мерж"
    );

    // девелопер завершил позднюю строку — новый раунд ревью со всеми тремя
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

    // вердикта нет: повторный промпт тем же строкам растит счётчик затихания
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_REVIEW_MARKER),
        3,
        "без вердикта ревьювер переспрашивается тем же множеством"
    );
    assert_eq!(batch(&state).unwrap().review_idle_rounds, 1);
    assert!(
        !log(&board)
            .iter()
            .any(|l| l.contains("status#13=NeedsAttention")),
        "до порога строка не запаркована"
    );
}
