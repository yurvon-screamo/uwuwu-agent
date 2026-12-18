//! Пины тестера #2682 (High-1 ревью тестов): смешанный хвост с ролевым
//! штампом держателя — свой user-пост не глушит чужой вопрос владельца и
//! не попадает в тело доставки; оба порядка в хвосте и окно после хода.

use super::*;

const OWN: &str = "вопрос владельца от держателя";
const OWNER: &str = "ответ владельца по существу";

fn seen() -> CommentRef {
    comment_ref(
        "seen",
        "",
        crate::ports::CommentChannel::System,
        1000,
        "старое",
    )
}

fn own_post(ms: u64) -> CommentRef {
    comment_ref(
        "own-user",
        "developer",
        crate::ports::CommentChannel::User,
        ms,
        OWN,
    )
}

fn owner_q(ms: u64) -> CommentRef {
    comment_ref(
        "owner-q",
        "owner",
        crate::ports::CommentChannel::User,
        ms,
        OWNER,
    )
}

async fn run_mixed(
    number: u64,
    comments: Vec<CommentRef>,
    activity: Option<u64>,
) -> (usize, String, Option<String>) {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_spawn("B", number, Slot::Dev, 500);
    state.set_last_comment_id_for("B", number, Slot::Dev, "ses_dev_2682", "seen");
    let (u, sessions, state) = wake_usecase(
        vec![dev_task(number, "ses_dev_2682")],
        comments,
        activity,
        true,
        state,
    );
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    let sent = sessions.prompts.lock().unwrap().join("\n");
    (out.wakeups, sent, state.last_seen_id())
}

#[tokio::test]
async fn mixed_tail_own_then_owner_delivers_foreign_in_fresh_window_2682() {
    // fresh-окно: свой пост 3000, чужой вопрос владельца 4000, активность 2000.
    let (wakeups, sent, cursor) = run_mixed(
        2688,
        vec![seen(), own_post(3000), owner_q(4000)],
        Some(2000),
    )
    .await;
    assert_eq!(
        wakeups, 1,
        "чужой вопрос владельца за своим постом доставляется"
    );
    assert!(sent.contains(OWNER), "текст вопроса в промпте: {sent}");
    assert!(
        !sent.contains(OWN),
        "свой пост не едет в теле доставки: {sent}"
    );
    assert_eq!(
        cursor.as_deref(),
        Some("owner-q"),
        "курсор на фактическом последнем"
    );
}

#[tokio::test]
async fn mixed_tail_owner_then_own_delivers_foreign_in_fresh_window_2682() {
    // fresh-окно: чужой вопрос владельца 3000, свой пост последним 4000.
    let (wakeups, sent, cursor) = run_mixed(
        2689,
        vec![seen(), owner_q(3000), own_post(4000)],
        Some(2000),
    )
    .await;
    assert_eq!(
        wakeups, 1,
        "свой последний пост не глушит чужой вопрос владельца"
    );
    assert!(sent.contains(OWNER), "текст вопроса в промпте: {sent}");
    assert!(
        !sent.contains(OWN),
        "свой пост не едет в теле доставки: {sent}"
    );
    assert_eq!(
        cursor.as_deref(),
        Some("own-user"),
        "курсор на фактическом последнем"
    );
}

#[tokio::test]
async fn mixed_tail_owner_then_own_delivers_after_turn_2682() {
    // после хода: активность 5000 новее обоих комментов → idle-ветка.
    let (wakeups, sent, cursor) = run_mixed(
        2690,
        vec![seen(), owner_q(3000), own_post(4000)],
        Some(5000),
    )
    .await;
    assert_eq!(
        wakeups, 1,
        "после хода свой последний пост не глушит чужой вопрос владельца"
    );
    assert!(sent.contains(OWNER), "текст вопроса в промпте: {sent}");
    assert!(
        !sent.contains(OWN),
        "свой пост не едет в теле доставки: {sent}"
    );
    assert_eq!(
        cursor.as_deref(),
        Some("own-user"),
        "курсор на фактическом последнем"
    );
}
