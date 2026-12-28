//! Жизнь сессий пары и удержания (uwuwu#3258): claim, выключенная доска,
//! Dead/Unknown, usage-лимит, hung, автокомпакт по токенам.

use super::super::*;
use super::*;
use crate::ports::{TurnError, TurnProbe};

#[tokio::test]
async fn claimed_fast_row_stays_in_per_row_contour() {
    let mut rows = vec![fast(11, Status::InProgress)];
    rows[0]
        .claim(
            Slot::Dev,
            uwuwu_domain::SessionRef::parse("ses_owner").unwrap(),
        )
        .unwrap();
    let (u, board, sessions, state, plan) = setup(rows);
    u.run(&plan).await.unwrap();
    assert!(
        batch(&state).is_none(),
        "строка с живым claim паре не принадлежит"
    );
    assert!(
        !log(&board).iter().any(|l| l.starts_with("branch#11")),
        "ячейка Branch пара не пишет"
    );
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "парная сессия не создана"
    );
}

#[tokio::test]
async fn disabled_board_keeps_per_row_contour() {
    let (u, _board, sessions, state, mut plan) = setup(vec![fast(11, Status::InProgress)]);
    plan.boards[0].fast_pair = false;
    u.run(&plan).await.unwrap();
    assert!(batch(&state).is_none());
    assert_eq!(pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER), 0);
    assert!(
        !sessions.spawned.lock().unwrap().is_empty(),
        "построчный спавн девелопера идёт как раньше"
    );
}

#[tokio::test]
async fn dead_session_is_recreated_and_batch_survives() {
    let (u, _board, sessions, state, plan) = setup(vec![fast(11, Status::InProgress)]);
    u.run(&plan).await.unwrap();
    let dead = state.master_binding("developer", "p").unwrap().0;
    sessions.dead_sessions.lock().unwrap().push(dead.clone());
    u.run(&plan).await.unwrap();
    let alive = state.master_binding("developer", "p").unwrap().0;
    assert_ne!(alive, dead, "мёртвая сессия пересоздана");
    assert_eq!(
        batch(&state).unwrap().tasks,
        vec![11],
        "батч сохранён (UC-9)"
    );
}

#[tokio::test]
async fn usage_limit_and_unknown_liveness_hold_without_counting() {
    let (u, _board, sessions, state, plan) = setup(vec![fast(11, Status::InProgress)]);
    u.run(&plan).await.unwrap();
    let dev = state.master_binding("developer", "p").unwrap().0;
    *sessions.turn_probe.lock().unwrap() = Some(TurnProbe {
        error: Some(TurnError {
            kind: "provider.rate-limit".into(),
            status: None,
            message: "rate_limit_error: Usage limit reached for 5 hour".into(),
        }),
        idle_outcome: None,
        superseded: false,
        death_created_ms: Some(1000),
    });
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER),
        1,
        "usage-лимит: промпт не идёт"
    );
    assert_eq!(
        batch(&state).unwrap().dev_idle_rounds,
        0,
        "счётчик затихания стоит"
    );
    *sessions.turn_probe.lock().unwrap() = None;
    sessions.unknown_sessions.lock().unwrap().push(dev.clone());
    u.run(&plan).await.unwrap();
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER),
        1,
        "Unknown — проход отложен, сессия не тронута"
    );
    assert_eq!(
        state.master_binding("developer", "p").unwrap().0,
        dev,
        "привязка не снята"
    );
}

#[tokio::test]
async fn hung_session_is_aborted_without_delete() {
    let values = crate::runtime_values::RuntimeValues {
        stall_soft_silence_ms: 500,
        ..crate::runtime_values::test_values()
    };
    let _guard = crate::runtime_values::override_for_test(values);
    let (u, _board, sessions, state, plan) = setup(vec![fast(11, Status::InProgress)]);
    u.run(&plan).await.unwrap();
    let dev = state.master_binding("developer", "p").unwrap().0;
    sessions.busy_ids.lock().unwrap().push(dev.clone());
    u.run(&plan).await.unwrap();
    assert!(
        sessions.aborted.lock().unwrap().contains(&dev),
        "hung → abort"
    );
    assert!(
        !sessions.deleted.lock().unwrap().contains(&dev),
        "без delete"
    );
}

#[tokio::test]
async fn dev_compacts_by_token_threshold_before_prompt() {
    let (mut u, _board, sessions, state, plan) = setup(vec![fast(11, Status::InProgress)]);
    u.fast_pair_policy.as_mut().unwrap().compact_cooldown_ms = 1_500;
    u.run(&plan).await.unwrap();
    let dev = state.master_binding("developer", "p").unwrap().0;
    let before = pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER);
    sessions
        .tokens_by_session
        .lock()
        .unwrap()
        .insert(dev.clone(), 600_000);
    u.run(&plan).await.unwrap();
    assert!(
        sessions.compacted.lock().unwrap().contains(&dev),
        "≥ 500k токенов — нативный compact"
    );
    assert!(
        state.master_compact_ms("developer", "p") > 0,
        "метка до POST"
    );
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER),
        before,
        "промпт ждёт следующего тика"
    );
    let compacts = sessions.compacted.lock().unwrap().len();
    u.run(&plan).await.unwrap();
    assert_eq!(
        sessions.compacted.lock().unwrap().len(),
        compacts,
        "кулдаун держит повторную адмиссию"
    );
    assert_eq!(
        pair_prompts(&sessions, crate::FAST_PAIR_DEV_MARKER),
        before + 1,
        "после компакта промпт доставлен"
    );
}
