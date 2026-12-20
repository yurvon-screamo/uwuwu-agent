//! Граничные пины возврата мёртвого хода (#2793): отказ публикации
//! коммента возврата и гвард liveness на эскалации.

use super::stall::{board_comment, dead_probe, dead_turn_rig};
use super::*;

#[tokio::test]
async fn failed_return_comment_keeps_bound_untouched() {
    // #2793 план п.3: отказ публикации коммента возврата — Err наружу,
    // граница не двигается и раунд сталла не сброшен. Следующий тик
    // снова отдаёт первый возврат (не второй): доставка = 1.
    let (u, board, _sess, state) = dead_turn_rig(64, true, Some(dead_probe(1000)));
    board.comment_fails.store(true, Ordering::SeqCst);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 0, "отказ публикации — возврата нет");
    assert_eq!(out.actions_failed, 1, "отказ учтён как сбой действия");
    assert!(
        u.turn_returns
            .lock()
            .unwrap()
            .values()
            .all(|r| r.count == 0 && r.handled_death_created_ms.is_none()),
        "граница эпизода не подвинута при отказе публикации"
    );
    assert_eq!(state.0.lock().unwrap().stalls.len(), 2, "раунд не сброшен");
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("comment#64=")),
        "коммент-причина не опубликован"
    );
    board.comment_fails.store(false, Ordering::SeqCst);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.turn_returned, 1, "повторная доставка — первый возврат");
    let comment = board_comment(&board, 64);
    assert!(
        comment.contains("automatic turn return 1 of 2"),
        "граница стартует с единицы, а не с двойки: {comment}"
    );
    assert!(
        state.0.lock().unwrap().stalls.is_empty(),
        "успешный возврат сбрасывает раунд"
    );
}

#[tokio::test]
async fn liveness_unknown_or_dead_skips_turn_probe() {
    // #2793 гвард: проба хода живёт только после liveness=Alive.
    // Unknown — ProbeFailed без вызова пробы; Dead — None без вызова
    // пробы, без парковки и без возврата.
    let (u, board, sess, _state) = dead_turn_rig(64, true, Some(dead_probe(1000)));
    sess.unknown_sessions
        .lock()
        .unwrap()
        .push("ses_dev_64".to_string());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.probe_failed, 1, "Unknown — эскалация отложена");
    assert_eq!(
        sess.turn_probe_calls.load(Ordering::SeqCst),
        0,
        "проба хода при Unknown не ходит"
    );
    assert!(u.turn_returns.lock().unwrap().is_empty());
    let log = board.log.lock().unwrap().clone();
    assert!(
        !log.iter()
            .any(|l| l.contains("NeedsAttention") || l.starts_with("comment#64=")),
        "Unknown: ни статуса, ни коммента: {log:?}"
    );

    sess.unknown_sessions.lock().unwrap().clear();
    sess.dead_sessions
        .lock()
        .unwrap()
        .push("ses_dev_64".to_string());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.stall_flagged, 0, "Dead — парковки нет");
    assert_eq!(out.turn_returned, 0, "Dead — возврата нет");
    assert_eq!(
        sess.turn_probe_calls.load(Ordering::SeqCst),
        0,
        "проба хода при Dead не ходит"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("NeedsAttention")),
        "Dead: статус не тронут"
    );
}
