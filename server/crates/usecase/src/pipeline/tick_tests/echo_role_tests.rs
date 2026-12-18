//! Пины тестера #2682 (главный сценарий заявки): пост держателя с
//! ролевым штампом не порождает wakeup ему самому — ни в fresh-окне
//! тика, ни после хода — и доставляется чужой сессии строки; чужие
//! роли будят как прежде. Штамп берётся из фальшивого носителя как
//! есть (на проводе его ставит api-пин mcp_factory_role_tests).

use super::*;

pub(super) fn comment(
    id: &str,
    actor_kind: &str,
    channel: crate::ports::CommentChannel,
    created_ms: u64,
    body: &str,
) -> CommentRef {
    CommentRef {
        actor_kind: actor_kind.into(),
        actor_ref: None,
        channel,
        id: id.into(),
        database_id: None,
        created_ms,
        body: body.into(),
    }
}

/// Держатель-дев постит с session в user-канале (вопрос владельцу /
/// отчёт): в fresh-окне и после закрытия хода его текст не возвращается
/// ему wakeup'ом, курсор не съедает хвост следующему держателю. Чужой
/// ролевой пост в той же геометрии будит держателя как прежде.
#[tokio::test]
async fn dev_role_user_channel_post_sliced_in_fresh_and_idle_windows_2682() {
    let own = vec![
        comment(
            "seen",
            "",
            crate::ports::CommentChannel::System,
            1000,
            "старое",
        ),
        comment(
            "own-user",
            "developer",
            crate::ports::CommentChannel::User,
            3000,
            "вопрос владельца от держателя",
        ),
    ];
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("B", 2682, Slot::Dev, 500);
    state.set_last_comment_id_for("B", 2682, Slot::Dev, "ses_dev_2682", "seen");

    // fresh-окно: активность (2000) старше поста (3000), реестр молчит.
    let (u1, sessions1, state) = wake_usecase(
        vec![dev_task(2682, "ses_dev_2682")],
        own.clone(),
        Some(2000),
        true,
        state,
    );
    let out1 = u1.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out1.wakeups, 0,
        "ролевой пост держателя в user-канале не будит его в fresh-окне"
    );
    assert!(
        sessions1.prompts.lock().unwrap().is_empty(),
        "свой текст не возвращается держателю"
    );
    assert_eq!(
        state.last_seen_id().as_deref(),
        Some("seen"),
        "курсор не съедает хвост следующему держателю (#1533)"
    );

    // после хода: активность (5000) новее поста (3000) → idle-ветка.
    let (u2, sessions2, state) = wake_usecase(
        vec![dev_task(2682, "ses_dev_2682")],
        own,
        Some(5000),
        true,
        state,
    );
    let out2 = u2.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out2.wakeups, 0, "ролевой пост не будит автора и после хода");
    assert!(sessions2.prompts.lock().unwrap().is_empty());
    assert_eq!(state.last_seen_id().as_deref(), Some("seen"));

    // Контроль: чужой ролевой пост в user-канале будит того же держателя.
    let foreign = vec![
        comment(
            "seen",
            "",
            crate::ports::CommentChannel::System,
            1000,
            "старое",
        ),
        comment(
            "foreign-user",
            "plan-reviewer",
            crate::ports::CommentChannel::User,
            3000,
            "чужой ролевой пост",
        ),
    ];
    let control = Arc::new(MemState(Mutex::default()));
    control.mark_spawn("B", 2682, Slot::Dev, 500);
    control.set_last_comment_id_for("B", 2682, Slot::Dev, "ses_dev_2682", "seen");
    let (u3, sessions3, _) = wake_usecase(
        vec![dev_task(2682, "ses_dev_2682")],
        foreign,
        Some(2000),
        true,
        control,
    );
    let out3 = u3.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out3.wakeups, 1, "чужая роль будит держателя как прежде");
    let sent = sessions3.prompts.lock().unwrap().join("\n");
    assert!(
        sent.contains("чужой ролевой пост"),
        "чужой пост доставлен: {sent}"
    );
    assert!(
        !sent.contains("вопрос владельца от держателя"),
        "своего текста в чужой доставке нет: {sent}"
    );
}
