//! Пины тестера #2682 (главный сценарий): собственный ролевой user-пост
//! держателя не будит его ни в fresh-окне тика, ни после закрытия хода;
//! курсор не съедает хвост следующему держателю. Чужой ролевой пост в
//! той же геометрии будит как прежде. Штамп берётся из фальшивого
//! носителя как есть (на проводе его ставит api-пин mcp_factory_role_tests).

use super::*;

fn dev_state(number: u64) -> Arc<MemState> {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("B", number, Slot::Dev, 500);
    state.set_last_comment_id_for("B", number, Slot::Dev, "ses_dev_2682", "seen");
    state
}

fn dev_own_tail() -> Vec<CommentRef> {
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
            "developer",
            crate::ports::CommentChannel::User,
            3000,
            "вопрос владельца от держателя",
        ),
    ]
}

#[tokio::test]
async fn dev_role_own_user_post_sliced_in_fresh_window_2682() {
    // fresh-окно: активность (2000) старше поста (3000), реестр молчит.
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(2682, "ses_dev_2682")],
        dev_own_tail(),
        Some(2000),
        true,
        dev_state(2682),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.wakeups, 0,
        "ролевой пост держателя в user-канале не будит его в fresh-окне"
    );
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "свой текст не возвращается держателю"
    );
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("seen"),
        "курсор не съедает хвост следующему держателю (#1533)"
    );
}

#[tokio::test]
async fn dev_role_own_user_post_sliced_after_turn_2682() {
    // после хода: активность (5000) новее поста (3000) → idle-ветка.
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(2682, "ses_dev_2682")],
        dev_own_tail(),
        Some(5000),
        true,
        dev_state(2682),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 0, "ролевой пост не будит автора и после хода");
    assert!(
        sessions.prompts.lock().unwrap().is_empty(),
        "свой текст не возвращается держателю после хода"
    );
    assert_eq!(state.last_seen_id().as_deref(), Some("seen"));
}

#[tokio::test]
async fn foreign_role_user_post_wakes_holder_2682() {
    let (u, sessions, _) = wake_usecase(
        vec![dev_task(2682, "ses_dev_2682")],
        vec![
            comment_ref(
                "seen",
                "",
                crate::ports::CommentChannel::System,
                1000,
                "старое",
            ),
            comment_ref(
                "foreign-user",
                "plan-reviewer",
                crate::ports::CommentChannel::User,
                3000,
                "чужой ролевой пост",
            ),
        ],
        Some(2000),
        true,
        dev_state(2682),
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.wakeups, 1, "чужая роль будит держателя как прежде");
    let sent = sessions.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("чужой ролевой пост"),
        "чужой пост доставлен: {sent}"
    );
}
