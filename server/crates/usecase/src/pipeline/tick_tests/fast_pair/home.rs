//! Место сессии девелопера пары (uwuwu#3425): стабильный каталог
//! проекта, не env батча.

use super::*;

/// uwuwu#3425: сессия, оставшаяся в env прошлого батча (до фикса девелопер
/// переезжал в env), один раз возвращается в стабильный каталог проекта —
/// следующий проход её не трогает.
#[tokio::test]
async fn strayed_dev_returns_to_stable_dir_once() {
    let (u, board, sessions, state, plan) = setup(vec![fast(12, Status::InProgress)]);
    u.run(&plan).await.unwrap();
    let stable = plan.boards[0].checkout.clone();
    assert_ne!(stable, "/tmp/env/99/repo");
    let (session, model, _) = state.master_binding("developer", "p").unwrap();
    state.set_master_binding("developer", "p", &session, &model, "/tmp/env/99/repo");

    idle(&sessions);
    u.run(&plan).await.unwrap();
    assert_eq!(
        *sessions.moved.lock().unwrap(),
        vec![format!("{session}|{stable}")],
        "один возврат в стабильный каталог"
    );
    assert_eq!(
        state.master_binding("developer", "p").map(|b| b.2),
        Some(stable.clone())
    );

    sessions.moved.lock().unwrap().clear();
    idle(&sessions);
    u.run(&plan).await.unwrap();
    assert!(
        sessions.moved.lock().unwrap().is_empty(),
        "следующий проход без переноса: {:?}",
        sessions.moved.lock().unwrap()
    );
    let _ = board;
}
