//! Пины тестера #2682 (слоты ревью/тестов и обратная доставка): тождество
//! роли режет свой user-пост в fresh-окне не только у дев-семьи, а чужой
//! ролевой пост доезжает до следующего держателя.

use super::*;

async fn assert_own_role_sliced(
    number: u64,
    status: Status,
    slot: Slot,
    session: &str,
    stamp: &str,
) {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("B", number, slot, 500);
    state.set_last_seen_status("B", number, status);
    state.set_last_comment_id_for("B", number, slot, session, "seen");
    let (row, _) = staged_row(number, status, slot, session);
    let (u, sessions, _) = wake_usecase(
        vec![row],
        vec![
            comment_ref(
                "seen",
                "",
                crate::ports::CommentChannel::System,
                1000,
                "старое",
            ),
            comment_ref(
                "own-user",
                stamp,
                crate::ports::CommentChannel::User,
                3000,
                "свой user-пост слота",
            ),
        ],
        Some(2000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "{slot:?} срезает свой штамп {stamp}");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "{slot:?}: эхо своего user-поста не доставлено"
    );
}

#[tokio::test]
async fn plan_review_holder_slices_own_user_post_2682() {
    assert_own_role_sliced(
        2683,
        Status::ReviewPlan,
        Slot::PlanReview,
        "ses_plan_rev_2682",
        "plan-reviewer",
    )
    .await;
}

#[tokio::test]
async fn result_review_holder_slices_own_user_post_2682() {
    assert_own_role_sliced(
        2684,
        Status::ReviewResult,
        Slot::ResultReview,
        "ses_res_rev_2682",
        "code-quality-reviewer",
    )
    .await;
}

#[tokio::test]
async fn tester_holder_slices_own_user_post_2682() {
    assert_own_role_sliced(
        2685,
        Status::Testing,
        Slot::Test,
        "ses_tester_2682",
        "tester",
    )
    .await;
}

#[tokio::test]
async fn test_review_holder_slices_own_user_post_2682() {
    assert_own_role_sliced(
        2686,
        Status::ReviewTesting,
        Slot::TestReview,
        "ses_trev_2682",
        "test-reviewer",
    )
    .await;
}

/// Обратная сторона заявки: ролевой user-пост другой сессии строки
/// доставляется следующему держателю (ResultReview получает ответ дева).
#[tokio::test]
async fn foreign_role_user_post_reaches_review_holder_2682() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("B", 2687, Slot::ResultReview, 500);
    state.set_last_seen_status("B", 2687, Status::ReviewResult);
    state.set_last_comment_id_for("B", 2687, Slot::ResultReview, "ses_res_rev_2687", "seen");
    let (row, _) = staged_row(
        2687,
        Status::ReviewResult,
        Slot::ResultReview,
        "ses_res_rev_2687",
    );
    let (u, sessions, _) = wake_usecase(
        vec![row],
        vec![
            comment_ref(
                "seen",
                "",
                crate::ports::CommentChannel::System,
                1000,
                "старое",
            ),
            comment_ref(
                "dev-reply",
                "developer",
                crate::ports::CommentChannel::User,
                3000,
                "ответ дева владельцу",
            ),
        ],
        Some(1000),
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "ответ другой сессии будит ревьюера");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("ответ дева владельцу"),
        "текст доставлен: {sent}"
    );
}
