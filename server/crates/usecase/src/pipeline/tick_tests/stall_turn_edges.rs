//! Граничные пины возврата мёртвого хода (#2793): отказ публикации
//! коммента возврата, гвард liveness, адресация прунинга и суффикс
//! парковки при пустом kind.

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
async fn liveness_unknown_skips_turn_probe() {
    // #2793 гвард: проба хода живёт только после liveness=Alive.
    // Unknown — ProbeFailed без вызова пробы, без записи границы.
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
}

#[tokio::test]
async fn dead_session_goes_wakeup_respawn_without_escalation() {
    // #2793 (ревью High): мёртвая сессия стадии в наблюдаемом тике
    // уходит в wakeup-респавн (ADR-107) до stall_action — до ветки
    // пробы хода дело не доходит. Строка уже наблюдена в этом статусе
    // (last_seen_status), поэтому тик идёт в Observe, а не в
    // transition-clear-spawn. Пин держит фактический маршрут: респавн
    // есть, эффектов эскалации нет, проба хода не вызывается.
    let (u, board, sess, state) = dead_turn_rig(64, true, Some(dead_probe(1000)));
    sess.dead_sessions
        .lock()
        .unwrap()
        .push("ses_dev_64".to_string());
    state
        .0
        .lock()
        .unwrap()
        .statuses
        .push((64, Status::InProgress));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.spawns_done, 1, "dead-сессию респавнит wakeup-путь");
    assert_eq!(out.stall_flagged, 0, "парковки нет");
    assert_eq!(out.turn_returned, 0, "возврата нет");
    assert_eq!(
        sess.turn_probe_calls.load(Ordering::SeqCst),
        0,
        "проба хода на dead-маршруте не вызывается"
    );
    assert!(
        !board
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("NeedsAttention")),
        "dead-маршрут: статус не тронут"
    );
}

#[test]
fn prune_turn_returns_keeps_board_identity() {
    // #2793 ревью Low: граница «доска» в прунинге обязательна — запись
    // другой доски с тем же номером строки снимается, своя остаётся.
    use crate::pipeline::stall_gates::{TurnBoundKey, TurnReturnRecord};
    use crate::pipeline::tick::prune_turn_returns;
    use std::collections::HashMap;

    let plan = board_plan();
    let boards = vec![(&plan, vec![dev_task(64, "ses_dev_64")])];
    let rec = TurnReturnRecord {
        handled_death_created_ms: Some(1),
        count: 1,
        episode_entry_ms: 0,
    };
    let key = |board: &str, n: u64| -> TurnBoundKey {
        (
            board.to_string(),
            n,
            "dev".to_string(),
            "In Progress".to_string(),
        )
    };
    let mut map: HashMap<TurnBoundKey, TurnReturnRecord> = [
        (key("B", 64), rec),
        (key("B", 65), rec),
        (key("OTHER", 64), rec),
    ]
    .into_iter()
    .collect();
    prune_turn_returns(&mut map, &boards, &[]);
    assert!(map.contains_key(&key("B", 64)), "строка снапшота остаётся");
    assert!(!map.contains_key(&key("B", 65)), "ушедшая строка снята");
    assert!(
        !map.contains_key(&key("OTHER", 64)),
        "та же номерная строка чужой доски снята — доска в ключе"
    );
}

#[tokio::test]
async fn park_signature_uses_normalized_kind_label() {
    // #2793 ревью Low-2: подпись парковки печатает класс через kind_label
    // (пустой kind нормализован в unknown), а не сырой пустой kind.
    let empty_kind_park = crate::ports::TurnProbe {
        error: Some(crate::ports::TurnError {
            kind: String::new(),
            status: Some(400),
            message: "bad request".into(),
        }),
        idle_outcome: Some("failed".into()),
        superseded: false,
        death_created_ms: Some(777),
    };
    let (u, board, _sess, _state) = dead_turn_rig(64, true, Some(empty_kind_park));
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.stall_flagged, 1, "неклассовая ошибка паркуется");
    assert_eq!(out.turn_returned, 0);
    let comment = board_comment(&board, 64);
    assert!(
        comment.contains("Last turn error: unknown."),
        "подпись нормализует пустой kind в unknown: {comment}"
    );
    assert!(
        !comment.contains("Last turn error: ."),
        "пустой kind не печатается сырьём: {comment}"
    );
}
